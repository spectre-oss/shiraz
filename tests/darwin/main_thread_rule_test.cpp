// SPDX-License-Identifier: GPL-3.0-only
#if !defined(__APPLE__)
#error "tests/darwin/main_thread_rule_test.cpp is macOS-only"
#endif

#include "shiraz/presentation.hpp"

#include <CoreFoundation/CoreFoundation.h>
#include <dlfcn.h>
#include <jni.h>
#include <pthread.h>

#include <atomic>
#include <cassert>
#include <cstdlib>
#include <iostream>
#include <string>
#include <thread>
#include <vector>

extern "C" {
JNIEXPORT jintArray JNICALL Java_shiraz_runtime_NativeSurface_prepareDisplayNative(JNIEnv*, jclass,
                                                                                   jint, jint);
JNIEXPORT void JNICALL Java_shiraz_runtime_NativeSurface_discardPreparedDisplay(JNIEnv*, jclass);
}

namespace {

struct TimerState {
    std::atomic<bool> fired{false};
    std::atomic<int> mainThread{0};
};

void timerCallback(CFRunLoopTimerRef, void* info) {
    auto* state = static_cast<TimerState*>(info);
    state->mainThread.store(pthread_main_np());
    state->fired.store(true);
}

std::string throwableMessage(JNIEnv* env, jthrowable exc) {
    if (!exc)
        return {};
    jclass cls = env->GetObjectClass(exc);
    jmethodID getMsg = env->GetMethodID(cls, "getMessage", "()Ljava/lang/String;");
    auto msg = static_cast<jstring>(env->CallObjectMethod(exc, getMsg));
    std::string out;
    if (msg) {
        const char* chars = env->GetStringUTFChars(msg, nullptr);
        if (chars) {
            out = chars;
            env->ReleaseStringUTFChars(msg, chars);
        }
        env->DeleteLocalRef(msg);
    }
    env->DeleteLocalRef(cls);
    return out;
}

} // namespace

int main(int argc, char* argv[]) {
    if (argc < 7) {
        std::cerr << "Usage: " << argv[0]
                  << " <libart.so> <bootclasspath> <framework.jar> <android_root> <android_data> "
                     "<java_library_path>\n";
        return 2;
    }

    assert(pthread_main_np() == 1);
    setenv("SDL_VIDEODRIVER", "dummy", 1);
    setenv("SHIRAZ_RENDERER", "software", 1);
    setenv("ANDROID_ROOT", argv[4], 1);
    setenv("ANDROID_DATA", argv[5], 1);
    setenv("BOOTCLASSPATH", argv[2], 1);

    // 1. Verify shiraz::present pumps CFRunLoopGetMain on thread 0 during presentation.
    TimerState timerState;
    CFRunLoopTimerContext timerCtx{0, &timerState, nullptr, nullptr, nullptr};
    CFRunLoopTimerRef timer =
        CFRunLoopTimerCreate(kCFAllocatorDefault, CFAbsoluteTimeGetCurrent() + 0.005, 0.0, 0, 0,
                             timerCallback, &timerCtx);
    assert(timer != nullptr);
    CFRunLoopAddTimer(CFRunLoopGetMain(), timer, kCFRunLoopDefaultMode);

    shiraz::Surface surface(64, 64, 0xff112233u);
    shiraz::present(surface, "MainThreadRuleTest", 16);

    CFRunLoopTimerInvalidate(timer);
    CFRelease(timer);
    assert(timerState.fired.load() && "CFRunLoopTimer did not fire during presentation");
    assert(timerState.mainThread.load() == 1 && "CFRunLoopTimer must run on main thread");

    // 2. Verify ART + NativeSurface.prepareDisplayNative main-thread enforcement on thread 0 vs
    // worker thread.
    void* libart = dlopen(argv[1], RTLD_NOW | RTLD_NODELETE);
    if (!libart) {
        std::cerr << "dlopen(libart) failed: " << (dlerror() ? dlerror() : "unknown") << "\n";
        return 1;
    }
    using CreateJavaVmFn = jint (*)(JavaVM**, JNIEnv**, void*);
    auto createJavaVm = reinterpret_cast<CreateJavaVmFn>(dlsym(libart, "JNI_CreateJavaVM"));
    assert(createJavaVm != nullptr);

    std::vector<std::string> optStrings = {
        std::string("-Xbootclasspath:") + argv[2],
        "-Xnoimage-dex2oat",
        "-Xint",
        "-Xusejit:false",
        "-Xcheck:jni",
        std::string("-Djava.class.path=") + argv[3],
        std::string("-Djava.library.path=") + argv[6],
    };
    std::vector<JavaVMOption> opts;
    for (const std::string& s : optStrings) {
        JavaVMOption o{};
        o.optionString = const_cast<char*>(s.c_str());
        o.extraInfo = nullptr;
        opts.push_back(o);
    }
    JavaVMInitArgs vmArgs{};
    vmArgs.version = JNI_VERSION_1_6;
    vmArgs.nOptions = static_cast<jint>(opts.size());
    vmArgs.options = opts.data();
    vmArgs.ignoreUnrecognized = JNI_FALSE;

    JavaVM* vm = nullptr;
    JNIEnv* env = nullptr;
    assert(createJavaVm(&vm, &env, &vmArgs) == JNI_OK && vm && env);

    jclass nativeSurfaceCls = env->FindClass("shiraz/runtime/NativeSurface");
    assert(nativeSurfaceCls != nullptr);
    auto globalCls = static_cast<jclass>(env->NewGlobalRef(nativeSurfaceCls));
    env->DeleteLocalRef(nativeSurfaceCls);

    // 2a. Worker thread (pthread_main_np == 0) must throw IllegalStateException before display.
    std::atomic<bool> workerRejected{false};
    std::thread worker([&]() {
        assert(pthread_main_np() == 0);
        void* rawEnv = nullptr;
        assert(vm->AttachCurrentThread(&rawEnv, nullptr) == JNI_OK && rawEnv != nullptr);
        auto* wenv = static_cast<JNIEnv*>(rawEnv);
        jintArray arr =
            Java_shiraz_runtime_NativeSurface_prepareDisplayNative(wenv, globalCls, 128, 128);
        assert(arr == nullptr);
        assert(wenv->ExceptionCheck() == JNI_TRUE);
        jthrowable exc = wenv->ExceptionOccurred();
        wenv->ExceptionClear();
        jclass illegalCls = wenv->FindClass("java/lang/IllegalStateException");
        assert(illegalCls && wenv->IsInstanceOf(exc, illegalCls) == JNI_TRUE);
        std::string msg = throwableMessage(wenv, exc);
        assert(msg.find("SDL video requires the process main thread") != std::string::npos);
        wenv->DeleteLocalRef(exc);
        wenv->DeleteLocalRef(illegalCls);
        workerRejected.store(true);
        assert(vm->DetachCurrentThread() == JNI_OK);
    });
    worker.join();
    assert(workerRejected.load());

    // 2b. Main thread (pthread_main_np == 1) must succeed cleanly.
    jintArray ok = Java_shiraz_runtime_NativeSurface_prepareDisplayNative(env, globalCls, 128, 128);
    assert(ok != nullptr);
    assert(env->ExceptionCheck() == JNI_FALSE);
    assert(env->GetArrayLength(ok) == 3);
    jint dims[3] = {};
    env->GetIntArrayRegion(ok, 0, 3, dims);
    assert(env->ExceptionCheck() == JNI_FALSE);
    assert(dims[0] == 128 && dims[1] == 128 && dims[2] > 0);
    env->DeleteLocalRef(ok);
    Java_shiraz_runtime_NativeSurface_discardPreparedDisplay(env, globalCls);
    assert(env->ExceptionCheck() == JNI_FALSE);

    env->DeleteGlobalRef(globalCls);
    vm->DestroyJavaVM();
    std::cout << "MAIN_THREAD_RULE_PASS\n";
    return 0;
}

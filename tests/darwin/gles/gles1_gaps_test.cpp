// SPDX-License-Identifier: GPL-3.0-only
// Verifies that unsupported GLES 1 capabilities under ANGLE Metal log
// SHIRAZ_UNSUPPORTED gles1-* once per capability via HostGL10.glEnable.
#include <EGL/egl.h>
#include <GLES/gl.h>
#include <jni.h>

#include <cassert>
#include <cstdio>
#include <cstring>
#include <dlfcn.h>
#include <fcntl.h>
#include <iostream>
#include <string>
#include <unistd.h>

namespace {

size_t countOccurrences(const std::string& haystack, const std::string& needle) {
    size_t count = 0;
    size_t pos = 0;
    while ((pos = haystack.find(needle, pos)) != std::string::npos) {
        ++count;
        pos += needle.size();
    }
    return count;
}

} // namespace

int main(int argc, char** argv) {
    const char* gles1LibPath = argc >= 2 ? argv[1] : "@rpath/libshiraz-gles1.so";
    void* handle = dlopen(gles1LibPath, RTLD_NOW | RTLD_LOCAL);
    assert(handle != nullptr);
    using GlEnableFn = void(JNICALL*)(JNIEnv*, jobject, jint);
    auto jniGlEnable =
        reinterpret_cast<GlEnableFn>(dlsym(handle, "Java_shiraz_runtime_HostGL10_glEnable"));
    assert(jniGlEnable != nullptr);

    EGLDisplay display = eglGetDisplay(EGL_DEFAULT_DISPLAY);
    assert(display != EGL_NO_DISPLAY);
    assert(eglInitialize(display, nullptr, nullptr) == EGL_TRUE);
    assert(eglBindAPI(EGL_OPENGL_ES_API) == EGL_TRUE);

    const EGLint configAttrs[] = {EGL_SURFACE_TYPE,
                                  EGL_PBUFFER_BIT,
                                  EGL_RENDERABLE_TYPE,
                                  EGL_OPENGL_ES_BIT,
                                  EGL_RED_SIZE,
                                  8,
                                  EGL_GREEN_SIZE,
                                  8,
                                  EGL_BLUE_SIZE,
                                  8,
                                  EGL_ALPHA_SIZE,
                                  8,
                                  EGL_NONE};
    EGLConfig config = nullptr;
    EGLint numConfigs = 0;
    assert(eglChooseConfig(display, configAttrs, &config, 1, &numConfigs) == EGL_TRUE);
    assert(numConfigs >= 1 && config != nullptr);

    const EGLint pbufferAttrs[] = {EGL_WIDTH, 16, EGL_HEIGHT, 16, EGL_NONE};
    EGLSurface surface = eglCreatePbufferSurface(display, config, pbufferAttrs);
    assert(surface != EGL_NO_SURFACE);

    const EGLint contextAttrs[] = {EGL_CONTEXT_CLIENT_VERSION, 1, EGL_NONE};
    EGLContext context = eglCreateContext(display, config, EGL_NO_CONTEXT, contextAttrs);
    assert(context != EGL_NO_CONTEXT);
    assert(eglMakeCurrent(display, surface, surface, context) == EGL_TRUE);

    int pipeFds[2] = {-1, -1};
    assert(pipe(pipeFds) == 0);
    const int savedStderr = dup(STDERR_FILENO);
    assert(savedStderr >= 0);
    std::fflush(stderr);
    assert(dup2(pipeFds[1], STDERR_FILENO) >= 0);
    close(pipeFds[1]);

    // Invoke each unsupported GLES1 capability twice plus a supported capability.
    const jint unsupportedCaps[] = {0x0BF2, 0x0B20, 0x0B52, 0x8840};
    for (int round = 0; round < 2; ++round) {
        for (jint cap : unsupportedCaps)
            jniGlEnable(nullptr, nullptr, cap);
    }
    jniGlEnable(nullptr, nullptr, GL_BLEND);

    std::fflush(stderr);
    assert(dup2(savedStderr, STDERR_FILENO) >= 0);
    close(savedStderr);

    std::string captured;
    char buf[512];
    ssize_t n = 0;
    while ((n = read(pipeFds[0], buf, sizeof(buf))) > 0)
        captured.append(buf, static_cast<size_t>(n));
    close(pipeFds[0]);
    std::cerr << captured;

    assert(countOccurrences(captured, "SHIRAZ_UNSUPPORTED gles1-") == 4);
    assert(countOccurrences(captured, "SHIRAZ_UNSUPPORTED gles1-color-logic-op") == 1);
    assert(countOccurrences(captured, "SHIRAZ_UNSUPPORTED gles1-line-smooth") == 1);
    assert(countOccurrences(captured, "SHIRAZ_UNSUPPORTED gles1-light-model-two-side") == 1);
    assert(countOccurrences(captured, "SHIRAZ_UNSUPPORTED gles1-matrix-palette-oes") == 1);

    eglMakeCurrent(display, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT);
    eglDestroyContext(display, context);
    eglDestroySurface(display, surface);
    dlclose(handle);

    std::cout << "GLES1_GAPS_PASS\n";
    return 0;
}

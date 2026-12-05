// SPDX-License-Identifier: GPL-3.0-only
#include "shiraz/darwin/guest/aaudio.hpp"
#include "shiraz/darwin/guest/admission_domain.hpp"
#include "shiraz/darwin/guest/call.hpp"
#include "shiraz/darwin/guest/elf.hpp"
#include "shiraz/darwin/guest/tls.hpp"
#include "shiraz/ndk/aaudio.h"
#include <atomic>
#include <cstdint>
#include <dlfcn.h>
#include <map>
#include <memory>
#include <mutex>
#include <string>
#include <time.h>
#include <vector>

namespace shiraz::guest {
namespace {

static_assert(sizeof(clockid_t) == sizeof(int32_t) && sizeof(aaudio_result_t) == 4 &&
                  sizeof(aaudio_stream_state_t) == 4 && sizeof(aaudio_data_callback_result_t) == 4,
              "guest libaaudio.so requires audited arm64 scalar ABI");

struct BuilderCallbacks {
    void* data_callback = nullptr;
    void* data_user_data = nullptr;
    bool invalid_data_callback = false;
    void* error_callback = nullptr;
    void* error_user_data = nullptr;
    bool invalid_error_callback = false;
};

struct StreamHook {
    std::atomic<AAudioStream*> stream{nullptr};
    void* data_callback = nullptr;
    void* data_user_data = nullptr;
    void* error_callback = nullptr;
    void* error_user_data = nullptr;
    std::shared_ptr<AdmissionDomain> domain;
    std::shared_ptr<Lifecycle> lifecycle;
};

struct AAudioRuntime {
    std::mutex mutex;
    std::map<std::string, void*> handles;
    CodeValidator validator;
    std::shared_ptr<Lifecycle> lifecycle;
    bool closing = false;
    std::map<AAudioStreamBuilder*, BuilderCallbacks> builders;
    std::map<AAudioStream*, std::shared_ptr<StreamHook>> streams;

    void (*builder_set_data_cb)(AAudioStreamBuilder*, AAudioStream_dataCallback, void*) = nullptr;
    void (*builder_set_error_cb)(AAudioStreamBuilder*, AAudioStream_errorCallback, void*) = nullptr;
    aaudio_result_t (*builder_open_stream)(AAudioStreamBuilder*, AAudioStream**) = nullptr;
    aaudio_result_t (*builder_delete)(AAudioStreamBuilder*) = nullptr;
    aaudio_result_t (*stream_request_stop)(AAudioStream*) = nullptr;
    aaudio_result_t (*stream_close)(AAudioStream*) = nullptr;
    aaudio_result_t (*stream_release)(AAudioStream*) = nullptr;
    aaudio_result_t (*stream_get_timestamp)(AAudioStream*, clockid_t, int64_t*, int64_t*) = nullptr;
};

AAudioRuntime& aaudio_runtime() {
    static auto* runtime = new AAudioRuntime();
    return *runtime;
}

void* retain_aaudio_library(const std::filesystem::path& library_path) {
    if (!library_path.is_absolute())
        throw ElfError("guest libaaudio requires an absolute path");
    const auto resolved = std::filesystem::canonical(library_path);
    if (resolved.filename() != "libaaudio.so")
        throw ElfError("guest libaaudio requires libaaudio.so");
    auto& rt = aaudio_runtime();
    std::lock_guard<std::mutex> lock(rt.mutex);
    const std::string key = resolved.string();
    auto it = rt.handles.find(key);
    if (it != rt.handles.end())
        return it->second;
    void* handle = ::dlopen(key.c_str(), RTLD_NOW | RTLD_LOCAL);
    if (!handle)
        throw ElfError("cannot load configured Darwin libaaudio.so");
    rt.handles.emplace(key, handle);
    return handle;
}

bool callback_valid(const void* fn) {
    auto& rt = aaudio_runtime();
    std::lock_guard<std::mutex> lock(rt.mutex);
    return !rt.validator || rt.validator(fn);
}

aaudio_data_callback_result_t host_data_trampoline(AAudioStream* stream, void* user_data,
                                                   void* audio_data, int32_t num_frames) {
    auto* hook = static_cast<StreamHook*>(user_data);
    if (!hook || !hook->data_callback)
        return AAUDIO_CALLBACK_RESULT_STOP;
    std::shared_ptr<void> thread_token;
    {
        auto& rt = aaudio_runtime();
        std::lock_guard<std::mutex> lock(rt.mutex);
        if (rt.closing)
            return AAUDIO_CALLBACK_RESULT_STOP;
        if (hook->lifecycle) {
            thread_token = hook->lifecycle->retain_thread_callback();
            if (!thread_token)
                return AAUDIO_CALLBACK_RESULT_STOP;
        }
    }

    try {
        GuestTlsCleanupScope tls_scope;
        prepare_guest_tls();
        AAudioStream* guest_stream = hook->stream.load(std::memory_order_acquire);
        if (!guest_stream)
            guest_stream = stream;
        std::vector<Argument> args{
            Argument::integer(static_cast<int64_t>(reinterpret_cast<uintptr_t>(guest_stream)),
                              ArgumentType::Int64),
            Argument::integer(
                static_cast<int64_t>(reinterpret_cast<uintptr_t>(hook->data_user_data)),
                ArgumentType::Int64),
            Argument::integer(static_cast<int64_t>(reinterpret_cast<uintptr_t>(audio_data)),
                              ArgumentType::Int64),
            Argument::integer(static_cast<int64_t>(num_frames), ArgumentType::Int32),
        };
        CallFrame frame = hook->domain ? invoke_admitted(hook->domain, hook->data_callback, args)
                                       : invoke(hook->data_callback, args);
        return static_cast<aaudio_data_callback_result_t>(frame.result_integers[0]);
    } catch (...) {
        return AAUDIO_CALLBACK_RESULT_STOP;
    }
}

void host_error_trampoline(AAudioStream* stream, void* user_data, aaudio_result_t error) {
    auto* hook = static_cast<StreamHook*>(user_data);
    if (!hook || !hook->error_callback)
        return;
    std::shared_ptr<void> thread_token;
    {
        auto& rt = aaudio_runtime();
        std::lock_guard<std::mutex> lock(rt.mutex);
        if (rt.closing)
            return;
        if (hook->lifecycle) {
            thread_token = hook->lifecycle->retain_thread_callback();
            if (!thread_token)
                return;
        }
    }

    try {
        GuestTlsCleanupScope tls_scope;
        prepare_guest_tls();
        AAudioStream* guest_stream = hook->stream.load(std::memory_order_acquire);
        if (!guest_stream)
            guest_stream = stream;
        std::vector<Argument> args{
            Argument::integer(static_cast<int64_t>(reinterpret_cast<uintptr_t>(guest_stream)),
                              ArgumentType::Int64),
            Argument::integer(
                static_cast<int64_t>(reinterpret_cast<uintptr_t>(hook->error_user_data)),
                ArgumentType::Int64),
            Argument::integer(static_cast<int64_t>(error), ArgumentType::Int32),
        };
        if (hook->domain)
            invoke_admitted(hook->domain, hook->error_callback, args);
        else
            invoke(hook->error_callback, args);
    } catch (...) {
    }
}

void guest_builder_set_data_callback(AAudioStreamBuilder* b, AAudioStream_dataCallback callback,
                                     void* user_data) {
    if (!b)
        return;
    const bool valid = !callback || callback_valid(reinterpret_cast<const void*>(callback));
    auto& rt = aaudio_runtime();
    std::lock_guard<std::mutex> lock(rt.mutex);
    auto& state = rt.builders[b];
    if (!valid) {
        state.data_callback = nullptr;
        state.data_user_data = nullptr;
        state.invalid_data_callback = true;
        return;
    }
    state.data_callback = reinterpret_cast<void*>(callback);
    state.data_user_data = user_data;
    state.invalid_data_callback = false;
}

void guest_builder_set_error_callback(AAudioStreamBuilder* b, AAudioStream_errorCallback callback,
                                      void* user_data) {
    if (!b)
        return;
    const bool valid = !callback || callback_valid(reinterpret_cast<const void*>(callback));
    auto& rt = aaudio_runtime();
    std::lock_guard<std::mutex> lock(rt.mutex);
    auto& state = rt.builders[b];
    if (!valid) {
        state.error_callback = nullptr;
        state.error_user_data = nullptr;
        state.invalid_error_callback = true;
        return;
    }
    state.error_callback = reinterpret_cast<void*>(callback);
    state.error_user_data = user_data;
    state.invalid_error_callback = false;
}

aaudio_result_t guest_builder_open_stream(AAudioStreamBuilder* b, AAudioStream** out_stream) {
    if (!b || !out_stream)
        return AAUDIO_ERROR_NULL;
    auto& rt = aaudio_runtime();
    BuilderCallbacks cb;
    std::shared_ptr<Lifecycle> lifecycle;
    {
        std::lock_guard<std::mutex> lock(rt.mutex);
        if (rt.closing)
            return AAUDIO_ERROR_INVALID_STATE;
        auto it = rt.builders.find(b);
        if (it != rt.builders.end())
            cb = it->second;
        lifecycle = rt.lifecycle;
    }
    if (cb.invalid_data_callback || cb.invalid_error_callback)
        return AAUDIO_ERROR_ILLEGAL_ARGUMENT;

    auto hook = std::make_shared<StreamHook>();
    hook->data_callback = cb.data_callback;
    hook->data_user_data = cb.data_user_data;
    hook->error_callback = cb.error_callback;
    hook->error_user_data = cb.error_user_data;
    hook->domain = AdmissionDomain::current_invocation();
    hook->lifecycle = std::move(lifecycle);

    if (rt.builder_set_data_cb)
        rt.builder_set_data_cb(b, hook->data_callback ? &host_data_trampoline : nullptr,
                               hook.get());
    if (rt.builder_set_error_cb)
        rt.builder_set_error_cb(b, hook->error_callback ? &host_error_trampoline : nullptr,
                                hook.get());

    const aaudio_result_t rc = rt.builder_open_stream(b, out_stream);
    if (rt.builder_set_data_cb)
        rt.builder_set_data_cb(b, nullptr, nullptr);
    if (rt.builder_set_error_cb)
        rt.builder_set_error_cb(b, nullptr, nullptr);
    if (rc != AAUDIO_OK || !*out_stream)
        return rc;

    hook->stream.store(*out_stream, std::memory_order_release);
    std::lock_guard<std::mutex> lock(rt.mutex);
    rt.streams.emplace(*out_stream, std::move(hook));
    return rc;
}

aaudio_result_t guest_builder_delete(AAudioStreamBuilder* b) {
    auto& rt = aaudio_runtime();
    if (b) {
        std::lock_guard<std::mutex> lock(rt.mutex);
        rt.builders.erase(b);
    }
    return rt.builder_delete(b);
}

aaudio_result_t guest_stream_release(AAudioStream* s) {
    return aaudio_runtime().stream_release(s);
}

aaudio_result_t guest_stream_close(AAudioStream* s) {
    auto& rt = aaudio_runtime();
    std::shared_ptr<StreamHook> keep_alive;
    {
        std::lock_guard<std::mutex> lock(rt.mutex);
        auto it = rt.streams.find(s);
        if (it != rt.streams.end()) {
            keep_alive = std::move(it->second);
            rt.streams.erase(it);
        }
    }
    // Host AAudioStream_close joins the worker thread before keep_alive goes out of scope.
    return rt.stream_close(s);
}

aaudio_result_t guest_stream_get_timestamp(AAudioStream* s, clockid_t guest_clockid,
                                           int64_t* frame_position, int64_t* time_nanoseconds) {
    // Linux AArch64 clock IDs: CLOCK_REALTIME=0, CLOCK_MONOTONIC=1, CLOCK_BOOTTIME=7.
    const int32_t raw = static_cast<int32_t>(guest_clockid);
    clockid_t host_clock;
    if (raw == 0)
        host_clock = CLOCK_REALTIME;
    else if (raw == 1 || raw == 7)
        host_clock = CLOCK_MONOTONIC;
    else
        return AAUDIO_ERROR_ILLEGAL_ARGUMENT;
    return aaudio_runtime().stream_get_timestamp(s, host_clock, frame_position, time_nanoseconds);
}

} // namespace

Provider guest_aaudio_provider(const std::filesystem::path& library_path, CodeValidator validate,
                               std::function<void()>& shutdown,
                               std::shared_ptr<Lifecycle> lifecycle) {
    void* library = retain_aaudio_library(library_path);
    auto& rt = aaudio_runtime();
    {
        std::lock_guard<std::mutex> lock(rt.mutex);
        if (!rt.streams.empty() || !rt.builders.empty())
            throw ElfError("AAudio guest runtime already active");
        rt.validator = std::move(validate);
        rt.lifecycle = std::move(lifecycle);
        rt.closing = false;
    }

    Provider provider{"libaaudio.so", {}, {}, false};
    auto add = [&](const char* name, auto fn) {
        if (!fn)
            throw ElfError(std::string("configured libaaudio.so lacks ") + name);
        provider.exports.push_back(fixed_export(name, "", fn));
    };

#define GUEST_AAUDIO(NAME) add(#NAME, reinterpret_cast<decltype(&::NAME)>(::dlsym(library, #NAME)))
#define RESOLVE_HOST_AAUDIO(FIELD, NAME)                                                           \
    do {                                                                                           \
        auto* resolved = reinterpret_cast<decltype(&::NAME)>(::dlsym(library, #NAME));             \
        if (!resolved)                                                                             \
            throw ElfError(std::string("configured libaaudio.so lacks ") + #NAME);                 \
        rt.FIELD = resolved;                                                                       \
    } while (0)

    GUEST_AAUDIO(AAudio_convertResultToText);
    GUEST_AAUDIO(AAudio_convertStreamStateToText);
    GUEST_AAUDIO(AAudio_createStreamBuilder);

    GUEST_AAUDIO(AAudioStream_getAllowedCapturePolicy);
    GUEST_AAUDIO(AAudioStream_getBufferCapacityInFrames);
    GUEST_AAUDIO(AAudioStream_getBufferSizeInFrames);
    GUEST_AAUDIO(AAudioStream_getChannelCount);
    GUEST_AAUDIO(AAudioStream_getChannelMask);
    GUEST_AAUDIO(AAudioStream_getContentType);
    GUEST_AAUDIO(AAudioStream_getDeviceId);
    GUEST_AAUDIO(AAudioStream_getDirection);
    GUEST_AAUDIO(AAudioStream_getFormat);
    GUEST_AAUDIO(AAudioStream_getFramesPerBurst);
    GUEST_AAUDIO(AAudioStream_getFramesPerDataCallback);
    GUEST_AAUDIO(AAudioStream_getFramesRead);
    GUEST_AAUDIO(AAudioStream_getFramesWritten);
    GUEST_AAUDIO(AAudioStream_getHardwareChannelCount);
    GUEST_AAUDIO(AAudioStream_getHardwareFormat);
    GUEST_AAUDIO(AAudioStream_getHardwareSampleRate);
    GUEST_AAUDIO(AAudioStream_getInputPreset);
    GUEST_AAUDIO(AAudioStream_getPerformanceMode);
    GUEST_AAUDIO(AAudioStream_getSampleRate);
    GUEST_AAUDIO(AAudioStream_getSessionId);
    GUEST_AAUDIO(AAudioStream_getSharingMode);
    GUEST_AAUDIO(AAudioStream_getSpatializationBehavior);
    GUEST_AAUDIO(AAudioStream_getState);
    GUEST_AAUDIO(AAudioStream_getUsage);
    GUEST_AAUDIO(AAudioStream_getXRunCount);
    GUEST_AAUDIO(AAudioStream_isContentSpatialized);
    GUEST_AAUDIO(AAudioStream_isPrivacySensitive);
    GUEST_AAUDIO(AAudioStream_read);
    GUEST_AAUDIO(AAudioStream_requestFlush);
    GUEST_AAUDIO(AAudioStream_requestPause);
    GUEST_AAUDIO(AAudioStream_requestStart);
    GUEST_AAUDIO(AAudioStream_requestStop);
    GUEST_AAUDIO(AAudioStream_setBufferSizeInFrames);
    GUEST_AAUDIO(AAudioStream_waitForStateChange);
    GUEST_AAUDIO(AAudioStream_write);

    RESOLVE_HOST_AAUDIO(stream_get_timestamp, AAudioStream_getTimestamp);
    add("AAudioStream_getTimestamp", &guest_stream_get_timestamp);

    RESOLVE_HOST_AAUDIO(stream_release, AAudioStream_release);
    add("AAudioStream_release", &guest_stream_release);

    RESOLVE_HOST_AAUDIO(stream_close, AAudioStream_close);
    add("AAudioStream_close", &guest_stream_close);

    RESOLVE_HOST_AAUDIO(stream_request_stop, AAudioStream_requestStop);
    RESOLVE_HOST_AAUDIO(builder_set_data_cb, AAudioStreamBuilder_setDataCallback);
    RESOLVE_HOST_AAUDIO(builder_set_error_cb, AAudioStreamBuilder_setErrorCallback);
    RESOLVE_HOST_AAUDIO(builder_open_stream, AAudioStreamBuilder_openStream);
    RESOLVE_HOST_AAUDIO(builder_delete, AAudioStreamBuilder_delete);

    add("AAudioStreamBuilder_setDataCallback", &guest_builder_set_data_callback);
    add("AAudioStreamBuilder_setErrorCallback", &guest_builder_set_error_callback);
    add("AAudioStreamBuilder_openStream", &guest_builder_open_stream);
    add("AAudioStreamBuilder_delete", &guest_builder_delete);

    GUEST_AAUDIO(AAudioStreamBuilder_setAllowedCapturePolicy);
    GUEST_AAUDIO(AAudioStreamBuilder_setAttributionTag);
    GUEST_AAUDIO(AAudioStreamBuilder_setBufferCapacityInFrames);
    GUEST_AAUDIO(AAudioStreamBuilder_setChannelCount);
    GUEST_AAUDIO(AAudioStreamBuilder_setChannelMask);
    GUEST_AAUDIO(AAudioStreamBuilder_setContentType);
    GUEST_AAUDIO(AAudioStreamBuilder_setDeviceId);
    GUEST_AAUDIO(AAudioStreamBuilder_setDirection);
    GUEST_AAUDIO(AAudioStreamBuilder_setFormat);
    GUEST_AAUDIO(AAudioStreamBuilder_setFramesPerDataCallback);
    GUEST_AAUDIO(AAudioStreamBuilder_setInputPreset);
    GUEST_AAUDIO(AAudioStreamBuilder_setIsContentSpatialized);
    GUEST_AAUDIO(AAudioStreamBuilder_setPackageName);
    GUEST_AAUDIO(AAudioStreamBuilder_setPerformanceMode);
    GUEST_AAUDIO(AAudioStreamBuilder_setPrivacySensitive);
    GUEST_AAUDIO(AAudioStreamBuilder_setSampleRate);
    GUEST_AAUDIO(AAudioStreamBuilder_setSessionId);
    GUEST_AAUDIO(AAudioStreamBuilder_setSharingMode);
    GUEST_AAUDIO(AAudioStreamBuilder_setSpatializationBehavior);
    GUEST_AAUDIO(AAudioStreamBuilder_setUsage);

#undef RESOLVE_HOST_AAUDIO
#undef GUEST_AAUDIO

    shutdown = [] {
        auto& r = aaudio_runtime();
        std::vector<std::pair<AAudioStream*, std::shared_ptr<StreamHook>>> to_close;
        std::vector<AAudioStreamBuilder*> builders_left;
        {
            std::lock_guard<std::mutex> lock(r.mutex);
            r.closing = true;
            for (auto& kv : r.streams)
                to_close.emplace_back(kv.first, std::move(kv.second));
            r.streams.clear();
            for (const auto& kv : r.builders)
                builders_left.push_back(kv.first);
            r.builders.clear();
        }
        for (auto& item : to_close) {
            if (r.stream_request_stop)
                r.stream_request_stop(item.first);
            if (r.stream_close)
                r.stream_close(item.first);
        }
        for (AAudioStreamBuilder* b : builders_left) {
            if (r.builder_delete)
                r.builder_delete(b);
        }
    };

    return provider;
}

} // namespace shiraz::guest

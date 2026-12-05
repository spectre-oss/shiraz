// SPDX-License-Identifier: GPL-3.0-only
#include "pipewire_capture.hpp"

#include <atomic>
#include <chrono>
#include <condition_variable>
#include <cstring>
#include <dlfcn.h>
#include <memory>
#include <mutex>
#include <string>
#include <unistd.h>
#include <vector>

namespace shiraz::audio_capture {
namespace {

struct PwThreadLoop;
struct PwLoop;
struct PwProperties;
struct PwStream;

struct SpaChunk {
    std::uint32_t offset;
    std::uint32_t size;
    std::int32_t stride;
    std::int32_t flags;
};

struct SpaData {
    std::uint32_t type;
    std::uint32_t flags;
    std::int64_t fd;
    std::uint32_t mapoffset;
    std::uint32_t maxsize;
    void* data;
    SpaChunk* chunk;
};

struct SpaBuffer {
    std::uint32_t n_metas;
    std::uint32_t n_datas;
    void* metas;
    SpaData* datas;
};

struct PwBuffer {
    SpaBuffer* buffer;
    void* user_data;
    std::uint64_t size;
    std::uint64_t requested;
};

struct PwStreamEvents {
    std::uint32_t version;
    void (*destroy)(void* data);
    void (*state_changed)(void* data, int oldState, int state, const char* error);
    void (*control_info)(void* data, std::uint32_t id, const void* control);
    void (*io_changed)(void* data, std::uint32_t id, void* area, std::uint32_t size);
    void (*param_changed)(void* data, std::uint32_t id, const void* param);
    void (*add_buffer)(void* data, PwBuffer* buffer);
    void (*remove_buffer)(void* data, PwBuffer* buffer);
    void (*process)(void* data);
    void (*drained)(void* data);
    void (*command)(void* data, const void* command);
    void (*trigger_done)(void* data);
};

struct PwApi {
    void* lib = dlopen("libpipewire-0.3.so.0", RTLD_NOW | RTLD_LOCAL);

    void (*init)(int*, char***) = lib ? reinterpret_cast<decltype(init)>(dlsym(lib, "pw_init"))
                                      : nullptr;
    PwThreadLoop* (*threadLoopNew)(const char*, const void*) =
        lib ? reinterpret_cast<decltype(threadLoopNew)>(dlsym(lib, "pw_thread_loop_new")) : nullptr;
    void (*threadLoopDestroy)(PwThreadLoop*) =
        lib ? reinterpret_cast<decltype(threadLoopDestroy)>(dlsym(lib, "pw_thread_loop_destroy"))
            : nullptr;
    int (*threadLoopStart)(PwThreadLoop*) =
        lib ? reinterpret_cast<decltype(threadLoopStart)>(dlsym(lib, "pw_thread_loop_start"))
            : nullptr;
    void (*threadLoopStop)(PwThreadLoop*) =
        lib ? reinterpret_cast<decltype(threadLoopStop)>(dlsym(lib, "pw_thread_loop_stop"))
            : nullptr;
    void (*threadLoopLock)(PwThreadLoop*) =
        lib ? reinterpret_cast<decltype(threadLoopLock)>(dlsym(lib, "pw_thread_loop_lock"))
            : nullptr;
    void (*threadLoopUnlock)(PwThreadLoop*) =
        lib ? reinterpret_cast<decltype(threadLoopUnlock)>(dlsym(lib, "pw_thread_loop_unlock"))
            : nullptr;
    PwLoop* (*threadLoopGetLoop)(PwThreadLoop*) =
        lib ? reinterpret_cast<decltype(threadLoopGetLoop)>(dlsym(lib, "pw_thread_loop_get_loop"))
            : nullptr;
    PwProperties* (*propertiesNew)(const char*, ...) =
        lib ? reinterpret_cast<decltype(propertiesNew)>(dlsym(lib, "pw_properties_new")) : nullptr;
    PwStream* (*streamNewSimple)(PwLoop*, const char*, PwProperties*, const PwStreamEvents*,
                                 void*) =
        lib ? reinterpret_cast<decltype(streamNewSimple)>(dlsym(lib, "pw_stream_new_simple"))
            : nullptr;
    void (*streamDestroy)(PwStream*) =
        lib ? reinterpret_cast<decltype(streamDestroy)>(dlsym(lib, "pw_stream_destroy")) : nullptr;
    int (*streamConnect)(PwStream*, int, std::uint32_t, int, const void**, std::uint32_t) =
        lib ? reinterpret_cast<decltype(streamConnect)>(dlsym(lib, "pw_stream_connect")) : nullptr;
    int (*streamDisconnect)(PwStream*) =
        lib ? reinterpret_cast<decltype(streamDisconnect)>(dlsym(lib, "pw_stream_disconnect"))
            : nullptr;
    PwBuffer* (*streamDequeueBuffer)(PwStream*) =
        lib ? reinterpret_cast<decltype(streamDequeueBuffer)>(dlsym(lib,
                                                                    "pw_stream_dequeue_buffer"))
            : nullptr;
    int (*streamQueueBuffer)(PwStream*, PwBuffer*) =
        lib ? reinterpret_cast<decltype(streamQueueBuffer)>(dlsym(lib, "pw_stream_queue_buffer"))
            : nullptr;

    bool ready() const {
        return init && threadLoopNew && threadLoopDestroy && threadLoopStart && threadLoopStop &&
               threadLoopLock && threadLoopUnlock && threadLoopGetLoop && propertiesNew &&
               streamNewSimple && streamDestroy && streamConnect && streamDisconnect &&
               streamDequeueBuffer && streamQueueBuffer;
    }
};

PwApi& pwApi() {
    static PwApi instance;
    return instance;
}

constexpr int kPwDirectionInput = 0;
constexpr int kPwStreamFlagAutoconnect = 1 << 0;
constexpr int kPwStreamFlagMapBuffers = 1 << 2;
constexpr int kPwStreamStateError = -1;
constexpr int kPwStreamStateStreaming = 3;

} // namespace

struct PipeWireCaptureStream::Impl {
    PwThreadLoop* loop = nullptr;
    PwStream* stream = nullptr;
    PwStreamEvents events{};
    int rate = 48000;
    int channels = 1;
    std::string deviceLabel = "pipewire:default";

    std::mutex mutex;
    std::condition_variable cv;
    std::vector<std::uint8_t> ring;
    std::size_t readPos = 0;
    std::size_t writePos = 0;
    std::size_t buffered = 0;
    bool stopped = false;
    bool streamError = false;
    bool streaming = false;

    static void onStateChanged(void* data, int, int state, const char*) {
        auto* self = static_cast<Impl*>(data);
        std::lock_guard<std::mutex> lock(self->mutex);
        if (state == kPwStreamStateStreaming)
            self->streaming = true;
        else if (state == kPwStreamStateError)
            self->streamError = true;
        self->cv.notify_all();
    }

    static void onProcess(void* data) {
        auto* self = static_cast<Impl*>(data);
        PwBuffer* b = pwApi().streamDequeueBuffer(self->stream);
        if (!b)
            return;
        SpaBuffer* buf = b->buffer;
        if (buf && buf->n_datas > 0 && buf->datas && buf->datas[0].data && buf->datas[0].chunk) {
            const auto* chunk = buf->datas[0].chunk;
            const std::uint32_t maxsize = buf->datas[0].maxsize;
            const std::uint32_t off = maxsize > 0 ? (chunk->offset % maxsize) : 0;
            const std::uint32_t avail = std::min(chunk->size, maxsize - off);
            const auto* src = static_cast<const std::uint8_t*>(buf->datas[0].data) + off;
            if (avail > 0) {
                std::lock_guard<std::mutex> lock(self->mutex);
                if (!self->stopped && !self->ring.empty()) {
                    const std::size_t cap = self->ring.size();
                    const std::size_t frameAlign = static_cast<std::size_t>(self->channels * 2);
                    std::size_t toCopy = avail - (avail % frameAlign);
                    if (toCopy > cap) {
                        src += (toCopy - cap);
                        toCopy = cap;
                    }
                    if (self->buffered + toCopy > cap) {
                        const std::size_t drop = (self->buffered + toCopy) - cap;
                        self->readPos = (self->readPos + drop) % cap;
                        self->buffered -= drop;
                    }
                    const std::size_t first = std::min(toCopy, cap - self->writePos);
                    std::memcpy(self->ring.data() + self->writePos, src, first);
                    if (toCopy > first)
                        std::memcpy(self->ring.data(), src + first, toCopy - first);
                    self->writePos = (self->writePos + toCopy) % cap;
                    self->buffered += toCopy;
                    self->cv.notify_all();
                }
            }
        }
        pwApi().streamQueueBuffer(self->stream, b);
    }

    void teardown() {
        {
            std::lock_guard<std::mutex> lock(mutex);
            if (stopped)
                return;
            stopped = true;
            cv.notify_all();
        }
        if (loop) {
            pwApi().threadLoopLock(loop);
            if (stream) {
                pwApi().streamDisconnect(stream);
                pwApi().streamDestroy(stream);
                stream = nullptr;
            }
            pwApi().threadLoopUnlock(loop);
            pwApi().threadLoopStop(loop);
            pwApi().threadLoopDestroy(loop);
            loop = nullptr;
        }
    }

    ~Impl() {
        teardown();
    }
};

PipeWireCaptureStream::~PipeWireCaptureStream() {
    delete impl_;
}

bool PipeWireCaptureStream::shouldPreferPipeWire() {
    const char* forceAlsa = std::getenv("SHIRAZ_FORCE_ALSA_CAPTURE");
    if (forceAlsa && std::strcmp(forceAlsa, "1") == 0)
        return false;
    const char* dev = std::getenv("SHIRAZ_CAPTURE_AUDIO_DEVICE");
    if (dev && *dev && std::strcmp(dev, "default") != 0)
        return false;
    const char* pwRt = std::getenv("PIPEWIRE_RUNTIME_DIR");
    const char* rt = (pwRt && *pwRt) ? pwRt : std::getenv("XDG_RUNTIME_DIR");
    if (!rt || !*rt)
        return false;
    const std::string pwSock = std::string(rt) + "/pipewire-0";
    if (::access(pwSock.c_str(), F_OK) != 0)
        return false;
    return pwApi().ready();
}

bool PipeWireCaptureStream::open(int sampleRate, int channels, const std::string& targetNode) {
    if (!pwApi().ready())
        return false;

    static std::once_flag initOnce;
    std::call_once(initOnce, []() { pwApi().init(nullptr, nullptr); });

    auto impl = std::make_unique<Impl>();
    impl->rate = sampleRate;
    impl->channels = channels;
    // ~2 seconds ring buffer of S16LE frames
    impl->ring.resize(static_cast<std::size_t>(sampleRate) * static_cast<std::size_t>(channels) *
                      4);

    impl->loop = pwApi().threadLoopNew("shiraz-pw-cap", nullptr);
    if (!impl->loop)
        return false;

    const char* envTarget = std::getenv("SHIRAZ_PIPEWIRE_MIC_TARGET");
    const char* resolvedTarget = !targetNode.empty()         ? targetNode.c_str()
                                 : (envTarget && *envTarget) ? envTarget
                                                             : nullptr;

    PwProperties* props =
        resolvedTarget
            ? pwApi().propertiesNew("media.type", "Audio", "media.category", "Capture",
                                    "media.role", "Communication", "node.name", "shiraz-capture",
                                    "target.object", resolvedTarget, nullptr)
            : pwApi().propertiesNew("media.type", "Audio", "media.category", "Capture",
                                    "media.role", "Communication", "node.name", "shiraz-capture",
                                    nullptr);

    if (resolvedTarget)
        impl->deviceLabel = std::string("pipewire:") + resolvedTarget;

    impl->events.version = 2;
    impl->events.state_changed = &Impl::onStateChanged;
    impl->events.process = &Impl::onProcess;

    pwApi().threadLoopLock(impl->loop);
    impl->stream = pwApi().streamNewSimple(pwApi().threadLoopGetLoop(impl->loop), "shiraz-mic",
                                           props, &impl->events, impl.get());
    if (!impl->stream) {
        pwApi().threadLoopUnlock(impl->loop);
        return false;
    }

    // SPA_PARAM_EnumFormat (3) Audio/Raw S16_LE POD object (34 x uint32_t = 136 bytes)
    const std::uint32_t podWords[34] = {
        128u, 15u,    262147u,
        3u,   1u,     0u,
        4u,   3u,     1u,
        0u,   2u,     0u,
        4u,   3u,     1u,
        0u,   65537u, 0u,
        4u,   3u,     259u,
        0u,   65539u, 0u,
        4u,   4u,     static_cast<std::uint32_t>(sampleRate),
        0u,   65540u, 0u,
        4u,   4u,     static_cast<std::uint32_t>(channels),
        0u,
    };
    const void* params[1] = {podWords};
    const int flags = kPwStreamFlagAutoconnect | kPwStreamFlagMapBuffers;
    if (pwApi().streamConnect(impl->stream, kPwDirectionInput, 0xffffffffu, flags, params, 1) < 0) {
        pwApi().streamDestroy(impl->stream);
        impl->stream = nullptr;
        pwApi().threadLoopUnlock(impl->loop);
        return false;
    }
    pwApi().threadLoopUnlock(impl->loop);

    if (pwApi().threadLoopStart(impl->loop) < 0)
        return false;

    // Wait briefly (up to 1500 ms) for PipeWire graph to link or report error.
    {
        std::unique_lock<std::mutex> lock(impl->mutex);
        impl->cv.wait_for(lock, std::chrono::milliseconds(1500), [&]() {
            return impl->stopped || impl->streamError || impl->streaming || impl->buffered > 0;
        });
        if (impl->streamError || impl->stopped)
            return false;
        if (!impl->streaming && impl->buffered == 0)
            return false;
    }

    impl_ = impl.release();
    return true;
}

int PipeWireCaptureStream::readPcm16(std::uint8_t* dst, std::size_t maxBytes, int timeoutMs) {
    if (!impl_ || !dst || maxBytes == 0)
        return -3;
    const std::size_t frameAlign = static_cast<std::size_t>(impl_->channels * 2);
    const std::size_t alignedMax = maxBytes - (maxBytes % frameAlign);
    if (alignedMax == 0)
        return 0;

    std::unique_lock<std::mutex> lock(impl_->mutex);
    if (impl_->buffered == 0 && !impl_->stopped && !impl_->streamError) {
        impl_->cv.wait_for(lock, std::chrono::milliseconds(timeoutMs), [&]() {
            return impl_->stopped || impl_->streamError || impl_->buffered > 0;
        });
    }
    if (impl_->stopped)
        return -3;
    if (impl_->streamError && impl_->buffered == 0)
        return -6;
    if (impl_->buffered == 0)
        return 0;

    const std::size_t cap = impl_->ring.size();
    std::size_t toRead = std::min(alignedMax, impl_->buffered);
    toRead -= (toRead % frameAlign);
    const std::size_t first = std::min(toRead, cap - impl_->readPos);
    std::memcpy(dst, impl_->ring.data() + impl_->readPos, first);
    if (toRead > first)
        std::memcpy(dst + first, impl_->ring.data(), toRead - first);
    impl_->readPos = (impl_->readPos + toRead) % cap;
    impl_->buffered -= toRead;
    return static_cast<int>(toRead);
}

void PipeWireCaptureStream::stop() {
    if (impl_)
        impl_->teardown();
}

std::string PipeWireCaptureStream::deviceLabel() const {
    return impl_ ? impl_->deviceLabel : std::string("pipewire:default");
}

} // namespace shiraz::audio_capture

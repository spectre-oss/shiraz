// SPDX-License-Identifier: GPL-3.0-only
#include "pipewire_camera.hpp"
#include "shiraz/pipewire_socket.hpp"

#ifdef SHIRAZ_HAVE_PIPEWIRE
#include <pipewire/extensions/metadata.h>
#include <pipewire/pipewire.h>
#include <spa/param/video/format-utils.h>
#include <spa/pod/builder.h>

#include <algorithm>
#include <chrono>
#include <condition_variable>
#include <cstdlib>
#include <cstring>
#include <mutex>
#include <stdexcept>
#include <string>
#include <unistd.h>
#include <vector>

namespace shiraz::video_capture {
namespace {
using namespace std::chrono_literals;
using Clock = std::chrono::steady_clock;
using Format = CameraFrame::Format;

bool initialize(bool connected = false) {
    if (!connected && !shiraz::hasPipeWireSocket())
        return false;
    static std::once_flag once;
    std::call_once(once, [] { pw_init(nullptr, nullptr); });
    return true;
}

// Enumerating the registry is metadata-only. In particular, never open a
// stream just because an app asked PackageManager about available hardware.
struct Sources {
    int sequence = -1;
    bool done = false;
    uint32_t metadataId = PW_ID_ANY;
    std::vector<std::pair<std::string, std::string>> names;
    long priority = 0;
    char serial[32]{};

    static void global(void* data, uint32_t id, uint32_t permissions, const char* type,
                       uint32_t version, const spa_dict* props) {
        if (!props)
            return;
        auto& self = *static_cast<Sources*>(data);
        if (!std::strcmp(type, PW_TYPE_INTERFACE_Metadata)) {
            const char* key = spa_dict_lookup(props, PW_KEY_METADATA_NAME);
            if (key && !std::strcmp(key, "default") && (permissions & PW_PERM_R) &&
                version >= PW_VERSION_METADATA)
                self.metadataId = id;
            return;
        }
        if (std::strcmp(type, PW_TYPE_INTERFACE_Node) != 0)
            return;
        const char* media = spa_dict_lookup(props, PW_KEY_MEDIA_CLASS);
        const char* role = spa_dict_lookup(props, PW_KEY_MEDIA_ROLE);
        if (!media ||
            (std::strcmp(media, "Video/Source") != 0 &&
             std::strcmp(media, "Video/Source/Virtual") != 0) ||
            (role && (!std::strcmp(role, "Screen") || !std::strcmp(role, "ScreenCast"))))
            return;
        const char* number = spa_dict_lookup(props, PW_KEY_OBJECT_SERIAL);
        const char* name = spa_dict_lookup(props, PW_KEY_NODE_NAME);
        const char* requested = std::getenv("SHIRAZ_PIPEWIRE_CAMERA_TARGET");
        if (!number || !*number || std::strlen(number) >= sizeof(self.serial) ||
            std::strspn(number, "0123456789") != std::strlen(number))
            return;
        if (requested && *requested && std::strcmp(requested, number) != 0 &&
            (!name || std::strcmp(requested, name) != 0))
            return;
        if (name && *name && (!requested || !*requested))
            self.names.emplace_back(name, number);
        // Session priority is the fallback when the desktop has no preference.
        const char* priority = spa_dict_lookup(props, PW_KEY_PRIORITY_SESSION);
        const long rank = priority ? std::strtol(priority, nullptr, 10) : 0;
        if (self.serial[0] && rank <= self.priority)
            return;
        self.priority = rank;
        std::memcpy(self.serial, number, std::strlen(number) + 1);
    }

    static int property(void* data, uint32_t subject, const char* key, const char*,
                        const char* value) {
        if (subject != PW_ID_CORE || !key || !value || std::strcmp(key, "default.video.source"))
            return 0;
        auto& self = *static_cast<Sources*>(data);
        if (auto* props = pw_properties_new_string(value)) {
            // Only match cameras already visible on this connection. The value
            // can be stale or refer to a screen or a device outside a portal.
            if (const char* chosen = pw_properties_get(props, "name")) {
                for (const auto& [name, number] : self.names)
                    if (name == chosen) {
                        std::memcpy(self.serial, number.c_str(), number.size() + 1);
                        break;
                    }
            }
            pw_properties_free(props);
        }
        return 0;
    }

    static void synced(void* data, uint32_t id, int seq) {
        auto& self = *static_cast<Sources*>(data);
        if (id == PW_ID_CORE && seq == self.sequence)
            self.done = true;
    }

    bool query(pw_loop* loop, pw_core* core) {
        pw_registry* registry = core ? pw_core_get_registry(core, PW_VERSION_REGISTRY, 0) : nullptr;
        if (registry) {
            pw_core_events coreEvents{};
            coreEvents.version = PW_VERSION_CORE_EVENTS;
            coreEvents.done = synced;
            pw_registry_events registryEvents{};
            registryEvents.version = PW_VERSION_REGISTRY_EVENTS;
            registryEvents.global = global;
            spa_hook syncHook{}, registryHook{};
            pw_core_add_listener(core, &syncHook, &coreEvents, this);
            pw_registry_add_listener(registry, &registryHook, &registryEvents, this);
            const auto deadline = Clock::now() + 200ms;
            const auto roundtrip = [&] {
                done = false;
                sequence = pw_core_sync(core, PW_ID_CORE, 0);
                while (sequence >= 0 && !done && Clock::now() < deadline)
                    if (pw_loop_iterate(loop, 20) < 0)
                        break;
            };
            pw_loop_enter(loop);
            roundtrip();
            spa_hook_remove(&registryHook);
            if (done && names.size() > 1 && metadataId != PW_ID_ANY) {
                auto* metadata = static_cast<pw_metadata*>(pw_registry_bind(
                    registry, metadataId, PW_TYPE_INTERFACE_Metadata, PW_VERSION_METADATA, 0));
                if (metadata) {
                    spa_hook hook{};
                    pw_metadata_events events{};
                    events.version = PW_VERSION_METADATA_EVENTS;
                    events.property = property;
                    if (pw_metadata_add_listener(metadata, &hook, &events, this) >= 0) {
                        roundtrip();
                        spa_hook_remove(&hook);
                    }
                    pw_proxy_destroy(reinterpret_cast<pw_proxy*>(metadata));
                }
            }
            pw_loop_leave(loop);
            spa_hook_remove(&syncHook);
            pw_proxy_destroy(reinterpret_cast<pw_proxy*>(registry));
        }
        return serial[0] != 0;
    }
};

bool parseFormat(const spa_pod* param, CameraFrame& frame) {
    spa_video_info video{};
    if (spa_format_video_parse(param, &video) < 0 || video.media_type != SPA_MEDIA_TYPE_video)
        return false;
    spa_rectangle size{};
    if (video.media_subtype == SPA_MEDIA_SUBTYPE_mjpg) {
        frame.format = Format::Jpeg;
        size = video.info.mjpg.size;
    } else if (video.media_subtype == SPA_MEDIA_SUBTYPE_raw) {
        size = video.info.raw.size;
        switch (video.info.raw.format) {
        case SPA_VIDEO_FORMAT_RGB:
            frame.format = Format::Rgb;
            break;
        case SPA_VIDEO_FORMAT_BGR:
            frame.format = Format::Bgr;
            break;
        case SPA_VIDEO_FORMAT_RGBx:
        case SPA_VIDEO_FORMAT_RGBA:
            frame.format = Format::Rgbx;
            break;
        case SPA_VIDEO_FORMAT_BGRx:
        case SPA_VIDEO_FORMAT_BGRA:
            frame.format = Format::Bgrx;
            break;
        case SPA_VIDEO_FORMAT_YUY2:
            frame.format = Format::Yuyv;
            break;
        case SPA_VIDEO_FORMAT_UYVY:
            frame.format = Format::Uyvy;
            break;
        case SPA_VIDEO_FORMAT_NV12:
            frame.format = Format::Nv12;
            break;
        case SPA_VIDEO_FORMAT_I420:
            frame.format = Format::I420;
            break;
        default:
            return false;
        }
    } else {
        return false;
    }
    if (!size.width || !size.height || size.width > 1920 || size.height > 1080)
        return false;
    frame.width = int(size.width);
    frame.height = int(size.height);
    return true;
}

uint32_t buildFormats(spa_pod_builder& builder, const spa_pod** params) {
    const spa_rectangle preferred{640, 480}, min{1, 1}, max{1920, 1080};
    const spa_fraction rate{30, 1}, low{1, 1}, high{60, 1};
    params[0] = static_cast<spa_pod*>(spa_pod_builder_add_object(
        &builder, SPA_TYPE_OBJECT_Format, SPA_PARAM_EnumFormat, SPA_FORMAT_mediaType,
        SPA_POD_Id(SPA_MEDIA_TYPE_video), SPA_FORMAT_mediaSubtype,
        SPA_POD_Id(SPA_MEDIA_SUBTYPE_raw), SPA_FORMAT_VIDEO_format,
        SPA_POD_CHOICE_ENUM_Id(11, SPA_VIDEO_FORMAT_RGB, SPA_VIDEO_FORMAT_RGB, SPA_VIDEO_FORMAT_BGR,
                               SPA_VIDEO_FORMAT_RGBx, SPA_VIDEO_FORMAT_BGRx, SPA_VIDEO_FORMAT_RGBA,
                               SPA_VIDEO_FORMAT_BGRA, SPA_VIDEO_FORMAT_YUY2, SPA_VIDEO_FORMAT_UYVY,
                               SPA_VIDEO_FORMAT_NV12, SPA_VIDEO_FORMAT_I420),
        SPA_FORMAT_VIDEO_size, SPA_POD_CHOICE_RANGE_Rectangle(&preferred, &min, &max),
        SPA_FORMAT_VIDEO_framerate, SPA_POD_CHOICE_RANGE_Fraction(&rate, &low, &high)));
    params[1] = static_cast<spa_pod*>(spa_pod_builder_add_object(
        &builder, SPA_TYPE_OBJECT_Format, SPA_PARAM_EnumFormat, SPA_FORMAT_mediaType,
        SPA_POD_Id(SPA_MEDIA_TYPE_video), SPA_FORMAT_mediaSubtype,
        SPA_POD_Id(SPA_MEDIA_SUBTYPE_mjpg), SPA_FORMAT_VIDEO_size,
        SPA_POD_CHOICE_RANGE_Rectangle(&preferred, &min, &max), SPA_FORMAT_VIDEO_framerate,
        SPA_POD_CHOICE_RANGE_Fraction(&rate, &low, &high)));
    return params[0] && params[1] ? 2 : 0;
}
} // namespace

struct PipeWireCamera::Impl {
    pw_thread_loop* loop = nullptr;
    pw_context* context = nullptr;
    pw_core* core = nullptr;
    spa_hook streamHook{};
    pw_stream* stream = nullptr;
    pw_stream_events events{};
    std::mutex mutex;
    std::condition_variable cv;
    CameraFrame latest;
    bool running = false, failed = false, ready = false;
    int width = 0, height = 0;

    static void state(void* data, pw_stream_state oldState, pw_stream_state state, const char*) {
        if (state == PW_STREAM_STATE_ERROR ||
            (state == PW_STREAM_STATE_UNCONNECTED && oldState != PW_STREAM_STATE_UNCONNECTED)) {
            auto& self = *static_cast<Impl*>(data);
            std::lock_guard<std::mutex> guard(self.mutex);
            self.failed = true;
            self.cv.notify_all();
        }
    }

    static void format(void* data, uint32_t id, const spa_pod* param) {
        if (id != SPA_PARAM_Format || !param)
            return;
        auto& self = *static_cast<Impl*>(data);
        std::lock_guard<std::mutex> guard(self.mutex);
        self.ready = false;
        if (!parseFormat(param, self.latest)) {
            self.failed = true;
            self.cv.notify_all();
        }
    }

    void receive(const spa_buffer* buffer) {
        if (!buffer || !buffer->datas || !buffer->n_datas || buffer->n_datas > 3)
            return;
        CameraPlane planes[3]{};
        for (uint32_t i = 0; i < buffer->n_datas; ++i) {
            const auto& plane = buffer->datas[i];
            if (!plane.data || !plane.chunk || !plane.maxsize || !plane.chunk->size ||
                (plane.chunk->flags & (SPA_CHUNK_FLAG_CORRUPTED | SPA_CHUNK_FLAG_EMPTY)))
                return;
            const uint32_t offset = plane.chunk->offset % plane.maxsize;
            if (plane.chunk->size > plane.maxsize - offset)
                return;
            planes[i] = {static_cast<const uint8_t*>(plane.data) + offset, plane.chunk->size,
                         plane.chunk->stride};
        }
        std::lock_guard<std::mutex> guard(mutex);
        if (failed || !copyPlanes(latest, planes, buffer->n_datas))
            return;
        ready = true;
        cv.notify_one();
    }
    static void process(void* data) {
        auto& self = *static_cast<Impl*>(data);
        pw_buffer* buffer = pw_stream_dequeue_buffer(self.stream);
        if (!buffer)
            return;
        try {
            self.receive(buffer->buffer);
        } catch (...) {
            std::lock_guard<std::mutex> guard(self.mutex);
            self.failed = true;
            self.cv.notify_all();
        }
        pw_stream_queue_buffer(self.stream, buffer);
    }

    bool connect(Sources& sources, int remote) {
        if (!initialize(remote >= 0))
            return false;
        loop = pw_thread_loop_new("shiraz-camera", nullptr);
        if (loop)
            context = pw_context_new(pw_thread_loop_get_loop(loop), nullptr, 0);
        if (!context) {
            if (remote >= 0)
                close(remote);
            return false;
        }
        // The PipeWire connection takes ownership, even on failure. Keep it
        // for the stream because the portal grants access to this remote only.
        core = remote >= 0 ? pw_context_connect_fd(context, remote, nullptr, 0)
                           : pw_context_connect(context, nullptr, 0);
        if (!core)
            return false;
        // The thread-loop poll hooks drop and reacquire this lock around
        // each wait, including synchronous discovery before the thread starts.
        pw_thread_loop_lock(loop);
        const bool available = sources.query(pw_thread_loop_get_loop(loop), core);
        pw_thread_loop_unlock(loop);
        return available;
    }

    bool start(int remote) {
        // Bind to the exact camera enumerated through the same remote.
        Sources sources;
        if (!connect(sources, remote))
            return false;
        events.version = PW_VERSION_STREAM_EVENTS;
        events.state_changed = state;
        events.param_changed = format;
        events.process = process;
        pw_properties* props = pw_properties_new(
            PW_KEY_MEDIA_TYPE, "Video", PW_KEY_MEDIA_CATEGORY, "Capture", PW_KEY_MEDIA_ROLE,
            "Camera", PW_KEY_NODE_NAME, "shiraz-camera", PW_KEY_NODE_DONT_RECONNECT, "true",
            PW_KEY_TARGET_OBJECT, sources.serial, "node.dont-fallback", "true", nullptr);
        if (!props)
            return false;
        stream = pw_stream_new(core, "Shiraz camera", props);
        if (!stream)
            return false;
        pw_stream_add_listener(stream, &streamHook, &events, this);
        alignas(8) uint8_t storage[1024];
        spa_pod_builder builder = SPA_POD_BUILDER_INIT(storage, sizeof(storage));
        const spa_pod* params[2]{};
        const uint32_t count = buildFormats(builder, params);
        const auto flags = pw_stream_flags(PW_STREAM_FLAG_AUTOCONNECT | PW_STREAM_FLAG_MAP_BUFFERS);
        if (!count ||
            pw_stream_connect(stream, PW_DIRECTION_INPUT, PW_ID_ANY, flags, params, count) < 0 ||
            pw_thread_loop_start(loop) < 0)
            return false;
        running = true;
        std::unique_lock<std::mutex> lock(mutex);
        cv.wait_for(lock, 2s, [&] { return failed || ready; });
        if (failed || !ready)
            return false;
        width = latest.width;
        height = latest.height;
        return true;
    }

    ~Impl() {
        if (running)
            pw_thread_loop_stop(loop);
        if (stream) {
            spa_hook_remove(&streamHook);
            pw_stream_destroy(stream);
        }
        if (core)
            pw_core_disconnect(core);
        if (context)
            pw_context_destroy(context);
        if (loop)
            pw_thread_loop_destroy(loop);
    }
};

PipeWireCamera::PipeWireCamera() : impl_(std::make_unique<Impl>()) {}
PipeWireCamera::~PipeWireCamera() = default;

bool PipeWireCamera::available() {
    Sources sources;
    Impl probe;
    return probe.connect(sources, -1);
}

std::unique_ptr<PipeWireCamera> PipeWireCamera::open(int remote) {
    auto camera = std::unique_ptr<PipeWireCamera>(new PipeWireCamera);
    if (!camera->impl_->start(remote))
        return {};
    return camera;
}

int PipeWireCamera::width() const {
    return impl_->width;
}

int PipeWireCamera::height() const {
    return impl_->height;
}

bool PipeWireCamera::read(CameraFrame& frame) {
    std::unique_lock<std::mutex> lock(impl_->mutex);
    impl_->cv.wait_for(lock, 200ms, [&] { return impl_->failed || impl_->ready; });
    if (impl_->failed)
        throw std::runtime_error("PipeWire camera disconnected");
    if (!impl_->ready)
        return false;
    frame.format = impl_->latest.format;
    frame.width = impl_->latest.width;
    frame.height = impl_->latest.height;
    frame.stride = impl_->latest.stride;
    frame.bytes.swap(impl_->latest.bytes);
    impl_->ready = false;
    return true;
}
} // namespace shiraz::video_capture
#endif

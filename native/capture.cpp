// SPDX-License-Identifier: GPL-3.0-only
#include "backends/common/amr_encoder.hpp"
#include "backends/common/ogg_opus_muxer.hpp"
#include "backends/common/ogg_vorbis_muxer.hpp"
#include "backends/common/resource_lease.hpp"
#include "backends/common/webm_opus_muxer.hpp"
#include "backends/linux_common/pipewire_capture.hpp"
#include "backends/linux_common/microphone_channel.hpp"
#include "backends/linux_common/pipewire_camera.hpp"
#include "backends/linux_common/camera_channel.hpp"
#include "backends/linux_common/v4l2_camera.hpp"

#include <jni.h>
#include <alsa/asoundlib.h>
#include <sys/stat.h>
#include <fcntl.h>
#include <unistd.h>
#include <atomic>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <cerrno>
extern "C" {
#include <vo-aacenc/voAAC.h>
#include <vo-aacenc/cmnMemory.h>
}
#include <memory>
#include <mutex>
#include <unordered_map>
#include <vector>
#include <stdexcept>
#include <chrono>
#include <thread>

namespace {
using shiraz::video_capture::CameraFrame;
using shiraz::video_capture::cameraPixels;
struct Capture {
    std::mutex mutex;
    snd_pcm_t* pcm = nullptr;
    shiraz::audio_capture::MicrophoneChannel desktop;
    std::shared_ptr<shiraz::audio_capture::PipeWireCaptureStream> pw;
#ifdef SHIRAZ_HAVE_PIPEWIRE
    std::unique_ptr<shiraz::video_capture::PipeWireCamera> camera;
    CameraFrame frame;
#endif
    int rate = 44100;
    int channels = 1;
    std::unique_ptr<shiraz::video_capture::V4l2Camera> webcam;
    int width = 0;
    int height = 0;
    bool closed = false;
    std::uint64_t leaseSlot = 0;
    std::shared_ptr<std::atomic<bool>> revoked;
    std::chrono::steady_clock::time_point nextRead = std::chrono::steady_clock::now();
    VO_AUDIO_CODECAPI codec{};
    VO_HANDLE encoder = nullptr;
    VO_MEM_OPERATOR memory{};
    std::unique_ptr<shiraz::media::OggOpusEncoder> opusEncoder;
    std::unique_ptr<shiraz::media::OggVorbisEncoder> vorbisEncoder;
    std::unique_ptr<shiraz::media::WebmOpusEncoder> webmEncoder;
    std::unique_ptr<shiraz::media::AmrNbEncoder> amrNbEncoder;

    void dispose() {
        if (closed)
            return;
        closed = true;
#ifdef SHIRAZ_HAVE_PIPEWIRE
        camera.reset();
#endif
        desktop.stop();
        if (pw) {
            pw->stop();
            pw.reset();
        }
        if (pcm) {
            snd_pcm_drop(pcm);
            snd_pcm_close(pcm);
            pcm = nullptr;
        }
        webcam.reset();
        if (encoder) {
            codec.Uninit(encoder);
            encoder = nullptr;
        }
        opusEncoder.reset();
        vorbisEncoder.reset();
        webmEncoder.reset();
        amrNbEncoder.reset();
    }

    ~Capture() {
        dispose();
        if (leaseSlot != 0) {
            shiraz::resources::ResourceLeaseClient::instance().release(leaseSlot);
            leaseSlot = 0;
        }
    }
};

std::mutex registryMutex;
std::unordered_map<jlong, std::shared_ptr<Capture>> registry;
jlong nextId = 1;

void error(JNIEnv* env, const char* type, const char* message) {
    if (env->ExceptionCheck())
        return;
    jclass c = env->FindClass(type);
    if (c) {
        env->ThrowNew(c, message);
        env->DeleteLocalRef(c);
    }
}

bool allowed(JNIEnv* env, const char* permission) {
    jclass c = env->FindClass("shiraz/runtime/CapturePermissions");
    if (!c)
        return false;
    jmethodID m = env->GetStaticMethodID(c, "authorize", "(Ljava/lang/String;)V");
    if (!m) {
        env->DeleteLocalRef(c);
        return false;
    }
    jstring p = env->NewStringUTF(permission);
    env->CallStaticVoidMethod(c, m, p);
    env->DeleteLocalRef(p);
    env->DeleteLocalRef(c);
    return !env->ExceptionCheck();
}

jlong add(const std::shared_ptr<Capture>& c) {
    std::lock_guard<std::mutex> lock(registryMutex);
    if (registry.size() >= 16)
        throw std::runtime_error("Capture handle limit");
    jlong id = nextId++;
    registry.emplace(id, c);
    return id;
}

std::shared_ptr<Capture> get(jlong id) {
    std::lock_guard<std::mutex> lock(registryMutex);
    auto found = registry.find(id);
    if (found == registry.end())
        throw std::runtime_error("Capture is closed");
    return found->second;
}

template <class F> auto checked(JNIEnv* env, F f) -> decltype(f()) {
    try {
        return f();
    } catch (const std::exception& e) {
        error(env, "java/lang/IllegalStateException", e.what());
        return {};
    }
}

jintArray cameraArray(JNIEnv* env, const std::vector<jint>& pixels) {
    jintArray result = env->NewIntArray(jsize(pixels.size()));
    if (result)
        env->SetIntArrayRegion(result, 0, jsize(pixels.size()), pixels.data());
    return result;
}

jlong registerCamera(const std::shared_ptr<Capture>& c, const char* label) {
    std::weak_ptr<Capture> weak = c;
    c->leaseSlot = shiraz::resources::ResourceLeaseClient::instance().acquire(
        "camera", shiraz::resources::defaultBackendName(), label, "NativeCapture",
        [weak]() {
            if (auto live = weak.lock()) {
                std::lock_guard<std::mutex> lock(live->mutex);
                live->dispose();
            }
        },
        &c->revoked);
    return add(c);
}
} // namespace

extern "C" JNIEXPORT jlong JNICALL Java_shiraz_runtime_NativeCapture_microphoneOpen(JNIEnv* env,
                                                                                    jclass,
                                                                                    jint rate,
                                                                                    jint channels) {
    if (!allowed(env, "android.permission.RECORD_AUDIO"))
        return 0;
    return checked(env, [&]() -> jlong {
        if (rate < 8000 || rate > 96000 || channels < 1 || channels > 2)
            throw std::invalid_argument("PCM configuration");
        auto c = std::make_shared<Capture>();
        c->channels = channels;
        c->rate = rate;

        std::string deviceLabel;
        // The desktop server can route a default source even when a native
        // PipeWire stream has no session manager to connect it. The launcher
        // withholds this channel when a different input was explicitly selected.
        if (c->desktop.open(rate, channels)) {
            deviceLabel = "pulse:default";
        } else if (shiraz::audio_capture::PipeWireCaptureStream::shouldPreferPipeWire()) {
            auto pw = std::make_shared<shiraz::audio_capture::PipeWireCaptureStream>();
            if (pw->open(rate, channels)) {
                deviceLabel = pw->deviceLabel();
                c->pw = std::move(pw);
            }
        }

        if (!c->pw && !c->desktop.active()) {
            const char* target = std::getenv("SHIRAZ_PIPEWIRE_MIC_TARGET");
            if (target && *target)
                throw std::runtime_error("Requested PipeWire microphone is unavailable");
            const char* device = std::getenv("SHIRAZ_CAPTURE_AUDIO_DEVICE");
            if (device && std::strcmp(device, "pulse") == 0 && std::getenv("SHIRAZ_MICROPHONE_FD"))
                throw std::runtime_error("Desktop microphone is unavailable");
            if (!device || !*device)
                device = "default";
            deviceLabel = std::string("alsa:") + device;
            int r = snd_pcm_open(&c->pcm, device, SND_PCM_STREAM_CAPTURE, SND_PCM_NONBLOCK);
            if (r >= 0)
                r = snd_pcm_set_params(c->pcm, SND_PCM_FORMAT_S16_LE, SND_PCM_ACCESS_RW_INTERLEAVED,
                                       channels, rate, 1, 100000);
            if (r < 0)
                throw std::runtime_error("Microphone is unavailable");
        }

        std::weak_ptr<Capture> weakC = c;
        c->leaseSlot = shiraz::resources::ResourceLeaseClient::instance().acquire(
            "microphone", shiraz::resources::defaultBackendName(), deviceLabel, "NativeCapture",
            [weakC]() {
                if (auto live = weakC.lock()) {
                    std::shared_ptr<shiraz::audio_capture::PipeWireCaptureStream> pwToStop;
                    {
                        std::lock_guard<std::mutex> lock(live->mutex);
                        pwToStop = live->pw;
                    }
                    if (pwToStop)
                        pwToStop->stop();
                    std::lock_guard<std::mutex> lock(live->mutex);
                    live->dispose();
                }
            },
            &c->revoked);

        return add(c);
    });
}

extern "C" JNIEXPORT jint JNICALL Java_shiraz_runtime_NativeCapture_microphoneRead(
    JNIEnv* env, jclass, jlong id, jbyteArray array, jint offset, jint length) {
    if (!allowed(env, "android.permission.RECORD_AUDIO"))
        return -3;
    return checked(env, [&]() -> jint {
        if (!array || offset < 0 || length < 0 || length > 4 * 1024 * 1024 ||
            jlong(offset) + length > env->GetArrayLength(array))
            throw std::invalid_argument("PCM destination");
        auto c = get(id);
        if (c->revoked && c->revoked->load(std::memory_order_acquire))
            return -3;
        std::shared_ptr<shiraz::audio_capture::PipeWireCaptureStream> pw;
        {
            std::lock_guard<std::mutex> lock(c->mutex);
            if (c->closed || (c->revoked && c->revoked->load(std::memory_order_acquire)))
                return -3;
            pw = c->pw;
        }
        if (pw) {
            std::vector<jbyte> bytes(static_cast<size_t>(length), 0);
            int got = pw->readPcm16(reinterpret_cast<std::uint8_t*>(bytes.data()),
                                    static_cast<size_t>(length), 200);
            if (c->revoked && c->revoked->load(std::memory_order_acquire))
                return -3;
            if (got > 0)
                env->SetByteArrayRegion(array, offset, got, bytes.data());
            return got;
        }
        std::lock_guard<std::mutex> lock(c->mutex);
        if (c->closed || (c->revoked && c->revoked->load(std::memory_order_acquire)))
            return -3;
        std::vector<jbyte> bytes(static_cast<size_t>(length), 0);
        if (c->desktop.active()) {
            int got =
                c->desktop.read(reinterpret_cast<std::uint8_t*>(bytes.data()), bytes.size(), 150);
            if (c->revoked && c->revoked->load(std::memory_order_acquire))
                return -3;
            if (got > 0)
                env->SetByteArrayRegion(array, offset, got, bytes.data());
            return got;
        }
        if (!c->pcm)
            return -3;
        snd_pcm_sframes_t n = 0;
        for (int attempt = 0; attempt < 10; attempt++) {
            if (c->revoked && c->revoked->load(std::memory_order_acquire))
                return -3;
            n = snd_pcm_readi(c->pcm, bytes.data(),
                              std::min(length / (c->channels * 2), c->rate / 5));
            if (n == -EAGAIN) {
                snd_pcm_wait(c->pcm, 20);
                continue;
            }
            if (n < 0) {
                if (snd_pcm_recover(c->pcm, int(n), 1) < 0)
                    return -6;
                continue;
            }
            break;
        }
        if (n < 0)
            return 0;
        int count = int(n) * c->channels * 2;
        c->nextRead += std::chrono::microseconds(n * 1000000 / c->rate);
        auto now = std::chrono::steady_clock::now();
        if (c->nextRead > now)
            std::this_thread::sleep_until(c->nextRead);
        else
            c->nextRead = now;
        env->SetByteArrayRegion(array, offset, count, bytes.data());
        return count;
    });
}

extern "C" JNIEXPORT jlong JNICALL Java_shiraz_runtime_NativeCapture_cameraOpen(JNIEnv* env,
                                                                                jclass) {
    if (!allowed(env, "android.permission.CAMERA"))
        return 0;
    return checked(env, [&]() -> jlong {
        shiraz::video_capture::CameraChannel channel;
        const bool selected = channel.configured() && std::getenv("SHIRAZ_CAMERA_DEVICE_ONLY");
#ifdef SHIRAZ_HAVE_PIPEWIRE
        // A shared PipeWire source also works when raw device writes are denied.
        // Only a permission-checked open creates a stream.
        if (!selected) {
            auto c = std::make_shared<Capture>();
            c->camera = shiraz::video_capture::PipeWireCamera::open();
            if (c->camera) {
                c->width = c->camera->width();
                c->height = c->camera->height();
                return registerCamera(c, "pipewire:camera");
            }
            if (const char* target = std::getenv("SHIRAZ_PIPEWIRE_CAMERA_TARGET");
                target && *target)
                throw std::runtime_error("Requested PipeWire camera is unavailable");
        }
#endif
        for (int index = 0; index < 64; index++) {
            auto c = std::make_shared<Capture>();
            char path[32];
            int device = -1;
            if (channel.configured()) {
                if (selected && index != 0)
                    break;
                bool portal = false;
                int fd = channel.open(index, portal);
                if (fd < 0)
                    break;
                if (portal) {
#ifdef SHIRAZ_HAVE_PIPEWIRE
                    c->camera = shiraz::video_capture::PipeWireCamera::open(fd);
                    if (!c->camera)
                        throw std::runtime_error("Cannot start the portal camera stream");
                    c->width = c->camera->width();
                    c->height = c->camera->height();
                    return registerCamera(c, "pipewire:portal");
#else
                    close(fd);
                    throw std::runtime_error("This build lacks portal camera support");
#endif
                }
                device = fd;
            }
            std::snprintf(path, sizeof(path), "/dev/video%d", index);
            if (!channel.configured()) {
                device = open(path, O_RDWR | O_NONBLOCK | O_CLOEXEC | O_NOFOLLOW);
                if (device < 0 && (errno == EACCES || errno == EPERM))
                    device = open(path, O_RDONLY | O_NONBLOCK | O_CLOEXEC | O_NOFOLLOW);
            }
            if (device < 0)
                continue;
            c->webcam = shiraz::video_capture::V4l2Camera::open(device);
            if (!c->webcam)
                continue;
            c->width = c->webcam->width();
            c->height = c->webcam->height();
            return registerCamera(c, path);
        }
        throw std::runtime_error("No usable camera is connected");
    });
}

extern "C" JNIEXPORT jintArray JNICALL Java_shiraz_runtime_NativeCapture_cameraFrame(JNIEnv* env,
                                                                                     jclass,
                                                                                     jlong id) {
    if (!allowed(env, "android.permission.CAMERA"))
        return nullptr;
    return checked(env, [&]() -> jintArray {
        auto c = get(id);
        if (c->revoked && c->revoked->load(std::memory_order_acquire))
            return nullptr;
        std::lock_guard<std::mutex> lock(c->mutex);
        if (c->closed)
            return nullptr;
#ifdef SHIRAZ_HAVE_PIPEWIRE
        if (c->camera) {
            CameraFrame& frame = c->frame;
            if (!c->camera->read(frame) ||
                (c->revoked && c->revoked->load(std::memory_order_acquire)))
                return nullptr;
            return cameraArray(env,
                               cameraPixels(frame.format, frame.bytes.data(), frame.bytes.size(),
                                            frame.width, frame.height, frame.stride));
        }
#endif
        if (!c->webcam)
            return nullptr;
        const auto pixels = c->webcam->read();
        if (pixels.empty() || (c->revoked && c->revoked->load(std::memory_order_acquire)))
            return nullptr;
        return cameraArray(env, pixels);
    });
}

extern "C" JNIEXPORT jlong JNICALL Java_shiraz_runtime_NativeCapture_aacOpen(JNIEnv* env, jclass,
                                                                             jint rate,
                                                                             jint channels,
                                                                             jint bitrate) {
    return checked(env, [&]() -> jlong {
        if (rate < 8000 || rate > 96000 || channels < 1 || channels > 2 || bitrate < 8000 ||
            bitrate > 320000)
            throw std::invalid_argument("AAC configuration");
        auto c = std::make_shared<Capture>();
        c->channels = channels;
        voGetAACEncAPI(&c->codec);
        c->memory.Alloc = cmnMemAlloc;
        c->memory.Copy = cmnMemCopy;
        c->memory.Free = cmnMemFree;
        c->memory.Set = cmnMemSet;
        c->memory.Check = cmnMemCheck;
        VO_CODEC_INIT_USERDATA user{};
        user.memflag = VO_IMF_USERMEMOPERATOR;
        user.memData = &c->memory;
        if (c->codec.Init(&c->encoder, VO_AUDIO_CodingAAC, &user) != VO_ERR_NONE)
            throw std::runtime_error("AAC encoder initialization failed");
        AACENC_PARAM parameters{};
        parameters.sampleRate = rate;
        parameters.nChannels = channels;
        parameters.bitRate = bitrate;
        parameters.adtsUsed = 0;
        if (c->codec.SetParam(c->encoder, VO_PID_AAC_ENCPARAM, &parameters) != VO_ERR_NONE)
            throw std::runtime_error("Unsupported AAC parameters");
        return add(c);
    });
}

extern "C" JNIEXPORT jbyteArray JNICALL
Java_shiraz_runtime_NativeCapture_aacEncode(JNIEnv* env, jclass, jlong id, jbyteArray input) {
    return checked(env, [&]() -> jbyteArray {
        auto c = get(id);
        std::lock_guard<std::mutex> lock(c->mutex);
        if (c->closed || !c->encoder || !input ||
            env->GetArrayLength(input) != 1024 * c->channels * 2)
            throw std::invalid_argument("AAC requires one PCM16 frame");
        std::vector<jbyte> pcm(size_t(1024 * c->channels * 2));
        env->GetByteArrayRegion(input, 0, jsize(pcm.size()), pcm.data());
        VO_CODECBUFFER in{}, out{};
        VO_AUDIO_OUTPUTINFO info{};
        in.Buffer = reinterpret_cast<VO_PBYTE>(pcm.data());
        in.Length = VO_U32(pcm.size());
        unsigned char encoded[8192];
        out.Buffer = encoded;
        out.Length = sizeof(encoded);
        if (c->codec.SetInputData(c->encoder, &in) != VO_ERR_NONE ||
            c->codec.GetOutputData(c->encoder, &out, &info) != VO_ERR_NONE ||
            out.Length > sizeof(encoded))
            throw std::runtime_error("AAC encoding failed");
        jbyteArray result = env->NewByteArray(jsize(out.Length));
        if (result)
            env->SetByteArrayRegion(result, 0, jsize(out.Length),
                                    reinterpret_cast<jbyte*>(encoded));
        return result;
    });
}

extern "C" JNIEXPORT jboolean JNICALL Java_shiraz_runtime_NativeCapture_opusEncAvailable(JNIEnv*,
                                                                                         jclass) {
    return shiraz::media::OggOpusEncoder::isAvailable() ? JNI_TRUE : JNI_FALSE;
}

extern "C" JNIEXPORT jlong JNICALL Java_shiraz_runtime_NativeCapture_opusEncOpen(JNIEnv* env,
                                                                                 jclass, jint rate,
                                                                                 jint channels,
                                                                                 jint bitrate) {
    return checked(env, [&]() -> jlong {
        auto c = std::make_shared<Capture>();
        c->rate = rate;
        c->channels = channels;
        c->opusEncoder = std::make_unique<shiraz::media::OggOpusEncoder>(rate, channels, bitrate);
        return add(c);
    });
}

extern "C" JNIEXPORT jbyteArray JNICALL Java_shiraz_runtime_NativeCapture_opusEncStart(JNIEnv* env,
                                                                                       jclass,
                                                                                       jlong id) {
    return checked(env, [&]() -> jbyteArray {
        auto c = get(id);
        std::lock_guard<std::mutex> lock(c->mutex);
        if (c->closed || !c->opusEncoder)
            throw std::runtime_error("Opus encoder is closed");
        auto bytes = c->opusEncoder->startStream();
        jbyteArray out = env->NewByteArray(jsize(bytes.size()));
        if (out && !bytes.empty())
            env->SetByteArrayRegion(out, 0, jsize(bytes.size()),
                                    reinterpret_cast<const jbyte*>(bytes.data()));
        return out;
    });
}

extern "C" JNIEXPORT jbyteArray JNICALL Java_shiraz_runtime_NativeCapture_opusEncEncode(
    JNIEnv* env, jclass, jlong id, jbyteArray pcmBytes, jint length) {
    return checked(env, [&]() -> jbyteArray {
        auto c = get(id);
        std::lock_guard<std::mutex> lock(c->mutex);
        if (c->closed || !c->opusEncoder || !pcmBytes || length < 0 ||
            length > env->GetArrayLength(pcmBytes))
            throw std::invalid_argument("Opus PCM input bounds");
        const std::size_t frameAlign = static_cast<std::size_t>(c->channels * 2);
        const std::size_t aligned =
            static_cast<std::size_t>(length) - (static_cast<std::size_t>(length) % frameAlign);
        std::vector<std::int16_t> samples(aligned / 2);
        if (aligned > 0)
            env->GetByteArrayRegion(pcmBytes, 0, jsize(aligned),
                                    reinterpret_cast<jbyte*>(samples.data()));
        auto encoded = c->opusEncoder->encodePcm16(samples.data(), aligned / frameAlign);
        jbyteArray out = env->NewByteArray(jsize(encoded.size()));
        if (out && !encoded.empty())
            env->SetByteArrayRegion(out, 0, jsize(encoded.size()),
                                    reinterpret_cast<const jbyte*>(encoded.data()));
        return out;
    });
}

extern "C" JNIEXPORT jbyteArray JNICALL Java_shiraz_runtime_NativeCapture_opusEncFinish(JNIEnv* env,
                                                                                        jclass,
                                                                                        jlong id) {
    return checked(env, [&]() -> jbyteArray {
        auto c = get(id);
        std::lock_guard<std::mutex> lock(c->mutex);
        if (c->closed || !c->opusEncoder)
            return env->NewByteArray(0);
        auto encoded = c->opusEncoder->finishStream();
        jbyteArray out = env->NewByteArray(jsize(encoded.size()));
        if (out && !encoded.empty())
            env->SetByteArrayRegion(out, 0, jsize(encoded.size()),
                                    reinterpret_cast<const jbyte*>(encoded.data()));
        return out;
    });
}

extern "C" JNIEXPORT jboolean JNICALL Java_shiraz_runtime_NativeCapture_vorbisEncAvailable(JNIEnv*,
                                                                                           jclass) {
    return shiraz::media::OggVorbisEncoder::isAvailable() ? JNI_TRUE : JNI_FALSE;
}

extern "C" JNIEXPORT jlong JNICALL Java_shiraz_runtime_NativeCapture_vorbisEncOpen(
    JNIEnv* env, jclass, jint rate, jint channels, jint bitrate) {
    return checked(env, [&]() -> jlong {
        auto c = std::make_shared<Capture>();
        c->rate = rate;
        c->channels = channels;
        c->vorbisEncoder =
            std::make_unique<shiraz::media::OggVorbisEncoder>(rate, channels, bitrate);
        return add(c);
    });
}

extern "C" JNIEXPORT jbyteArray JNICALL
Java_shiraz_runtime_NativeCapture_vorbisEncStart(JNIEnv* env, jclass, jlong id) {
    return checked(env, [&]() -> jbyteArray {
        auto c = get(id);
        std::lock_guard<std::mutex> lock(c->mutex);
        if (c->closed || !c->vorbisEncoder)
            throw std::runtime_error("Vorbis encoder is closed");
        auto bytes = c->vorbisEncoder->startStream();
        jbyteArray out = env->NewByteArray(jsize(bytes.size()));
        if (out && !bytes.empty())
            env->SetByteArrayRegion(out, 0, jsize(bytes.size()),
                                    reinterpret_cast<const jbyte*>(bytes.data()));
        return out;
    });
}

extern "C" JNIEXPORT jbyteArray JNICALL Java_shiraz_runtime_NativeCapture_vorbisEncEncode(
    JNIEnv* env, jclass, jlong id, jbyteArray pcmBytes, jint length) {
    return checked(env, [&]() -> jbyteArray {
        auto c = get(id);
        std::lock_guard<std::mutex> lock(c->mutex);
        if (c->closed || !c->vorbisEncoder || !pcmBytes || length < 0 ||
            length > env->GetArrayLength(pcmBytes))
            throw std::invalid_argument("Vorbis PCM input bounds");
        const std::size_t frameAlign = static_cast<std::size_t>(c->channels * 2);
        const std::size_t aligned =
            static_cast<std::size_t>(length) - (static_cast<std::size_t>(length) % frameAlign);
        std::vector<std::int16_t> samples(aligned / 2);
        if (aligned > 0)
            env->GetByteArrayRegion(pcmBytes, 0, jsize(aligned),
                                    reinterpret_cast<jbyte*>(samples.data()));
        auto encoded = c->vorbisEncoder->encodePcm16(samples.data(), aligned / frameAlign);
        jbyteArray out = env->NewByteArray(jsize(encoded.size()));
        if (out && !encoded.empty())
            env->SetByteArrayRegion(out, 0, jsize(encoded.size()),
                                    reinterpret_cast<const jbyte*>(encoded.data()));
        return out;
    });
}

extern "C" JNIEXPORT jbyteArray JNICALL
Java_shiraz_runtime_NativeCapture_vorbisEncFinish(JNIEnv* env, jclass, jlong id) {
    return checked(env, [&]() -> jbyteArray {
        auto c = get(id);
        std::lock_guard<std::mutex> lock(c->mutex);
        if (c->closed || !c->vorbisEncoder)
            return env->NewByteArray(0);
        auto encoded = c->vorbisEncoder->finishStream();
        jbyteArray out = env->NewByteArray(jsize(encoded.size()));
        if (out && !encoded.empty())
            env->SetByteArrayRegion(out, 0, jsize(encoded.size()),
                                    reinterpret_cast<const jbyte*>(encoded.data()));
        return out;
    });
}

extern "C" JNIEXPORT jboolean JNICALL
Java_shiraz_runtime_NativeCapture_webmOpusEncAvailable(JNIEnv*, jclass) {
    return shiraz::media::WebmOpusEncoder::isAvailable() ? JNI_TRUE : JNI_FALSE;
}

extern "C" JNIEXPORT jlong JNICALL Java_shiraz_runtime_NativeCapture_webmOpusEncOpen(
    JNIEnv* env, jclass, jint rate, jint channels, jint bitrate) {
    return checked(env, [&]() -> jlong {
        auto c = std::make_shared<Capture>();
        c->rate = rate;
        c->channels = channels;
        c->webmEncoder = std::make_unique<shiraz::media::WebmOpusEncoder>(rate, channels, bitrate);
        return add(c);
    });
}

extern "C" JNIEXPORT jbyteArray JNICALL
Java_shiraz_runtime_NativeCapture_webmOpusEncStart(JNIEnv* env, jclass, jlong id) {
    return checked(env, [&]() -> jbyteArray {
        auto c = get(id);
        std::lock_guard<std::mutex> lock(c->mutex);
        if (c->closed || !c->webmEncoder)
            throw std::runtime_error("WebM Opus encoder is closed");
        auto bytes = c->webmEncoder->startStream();
        jbyteArray out = env->NewByteArray(jsize(bytes.size()));
        if (out && !bytes.empty())
            env->SetByteArrayRegion(out, 0, jsize(bytes.size()),
                                    reinterpret_cast<const jbyte*>(bytes.data()));
        return out;
    });
}

extern "C" JNIEXPORT jbyteArray JNICALL Java_shiraz_runtime_NativeCapture_webmOpusEncEncode(
    JNIEnv* env, jclass, jlong id, jbyteArray pcmBytes, jint length) {
    return checked(env, [&]() -> jbyteArray {
        auto c = get(id);
        std::lock_guard<std::mutex> lock(c->mutex);
        if (c->closed || !c->webmEncoder || !pcmBytes || length < 0 ||
            length > env->GetArrayLength(pcmBytes))
            throw std::invalid_argument("WebM Opus PCM input bounds");
        const std::size_t frameAlign = static_cast<std::size_t>(c->channels * 2);
        const std::size_t aligned =
            static_cast<std::size_t>(length) - (static_cast<std::size_t>(length) % frameAlign);
        std::vector<std::int16_t> samples(aligned / 2);
        if (aligned > 0)
            env->GetByteArrayRegion(pcmBytes, 0, jsize(aligned),
                                    reinterpret_cast<jbyte*>(samples.data()));
        auto encoded = c->webmEncoder->encodePcm16(samples.data(), aligned / frameAlign);
        jbyteArray out = env->NewByteArray(jsize(encoded.size()));
        if (out && !encoded.empty())
            env->SetByteArrayRegion(out, 0, jsize(encoded.size()),
                                    reinterpret_cast<const jbyte*>(encoded.data()));
        return out;
    });
}

extern "C" JNIEXPORT jbyteArray JNICALL
Java_shiraz_runtime_NativeCapture_webmOpusEncFinish(JNIEnv* env, jclass, jlong id) {
    return checked(env, [&]() -> jbyteArray {
        auto c = get(id);
        std::lock_guard<std::mutex> lock(c->mutex);
        if (c->closed || !c->webmEncoder)
            return env->NewByteArray(0);
        auto encoded = c->webmEncoder->finishStream();
        jbyteArray out = env->NewByteArray(jsize(encoded.size()));
        if (out && !encoded.empty())
            env->SetByteArrayRegion(out, 0, jsize(encoded.size()),
                                    reinterpret_cast<const jbyte*>(encoded.data()));
        return out;
    });
}

extern "C" JNIEXPORT jboolean JNICALL Java_shiraz_runtime_NativeCapture_amrNbEncAvailable(JNIEnv*,
                                                                                          jclass) {
    return shiraz::media::AmrNbEncoder::isAvailable() ? JNI_TRUE : JNI_FALSE;
}

extern "C" JNIEXPORT jboolean JNICALL Java_shiraz_runtime_NativeCapture_amrWbEncAvailable(JNIEnv*,
                                                                                          jclass) {
    return shiraz::media::AmrNbEncoder::isWbAvailable() ? JNI_TRUE : JNI_FALSE;
}

extern "C" JNIEXPORT jlong JNICALL Java_shiraz_runtime_NativeCapture_amrNbEncOpen(JNIEnv* env,
                                                                                  jclass, jint rate,
                                                                                  jint channels,
                                                                                  jint bitrate) {
    return checked(env, [&]() -> jlong {
        auto c = std::make_shared<Capture>();
        c->rate = rate;
        c->channels = channels;
        c->amrNbEncoder = std::make_unique<shiraz::media::AmrNbEncoder>(rate, channels, bitrate);
        return add(c);
    });
}

extern "C" JNIEXPORT jbyteArray JNICALL Java_shiraz_runtime_NativeCapture_amrNbEncStart(JNIEnv* env,
                                                                                        jclass,
                                                                                        jlong id) {
    return checked(env, [&]() -> jbyteArray {
        auto c = get(id);
        std::lock_guard<std::mutex> lock(c->mutex);
        if (c->closed || !c->amrNbEncoder)
            throw std::runtime_error("AMR-NB encoder is closed");
        auto bytes = c->amrNbEncoder->startStream();
        jbyteArray out = env->NewByteArray(jsize(bytes.size()));
        if (out && !bytes.empty())
            env->SetByteArrayRegion(out, 0, jsize(bytes.size()),
                                    reinterpret_cast<const jbyte*>(bytes.data()));
        return out;
    });
}

extern "C" JNIEXPORT jbyteArray JNICALL Java_shiraz_runtime_NativeCapture_amrNbEncEncode(
    JNIEnv* env, jclass, jlong id, jbyteArray pcmBytes, jint length) {
    return checked(env, [&]() -> jbyteArray {
        auto c = get(id);
        std::lock_guard<std::mutex> lock(c->mutex);
        if (c->closed || !c->amrNbEncoder || !pcmBytes || length < 0 ||
            length > env->GetArrayLength(pcmBytes))
            throw std::invalid_argument("AMR-NB PCM input bounds");
        const std::size_t frameAlign = static_cast<std::size_t>(c->channels * 2);
        const std::size_t aligned =
            static_cast<std::size_t>(length) - (static_cast<std::size_t>(length) % frameAlign);
        std::vector<std::int16_t> samples(aligned / 2);
        if (aligned > 0)
            env->GetByteArrayRegion(pcmBytes, 0, jsize(aligned),
                                    reinterpret_cast<jbyte*>(samples.data()));
        auto encoded = c->amrNbEncoder->encodePcm16(samples.data(), aligned / frameAlign);
        jbyteArray out = env->NewByteArray(jsize(encoded.size()));
        if (out && !encoded.empty())
            env->SetByteArrayRegion(out, 0, jsize(encoded.size()),
                                    reinterpret_cast<const jbyte*>(encoded.data()));
        return out;
    });
}

extern "C" JNIEXPORT jbyteArray JNICALL
Java_shiraz_runtime_NativeCapture_amrNbEncFinish(JNIEnv* env, jclass, jlong id) {
    return checked(env, [&]() -> jbyteArray {
        auto c = get(id);
        std::lock_guard<std::mutex> lock(c->mutex);
        if (c->closed || !c->amrNbEncoder)
            return env->NewByteArray(0);
        auto encoded = c->amrNbEncoder->finishStream();
        jbyteArray out = env->NewByteArray(jsize(encoded.size()));
        if (out && !encoded.empty())
            env->SetByteArrayRegion(out, 0, jsize(encoded.size()),
                                    reinterpret_cast<const jbyte*>(encoded.data()));
        return out;
    });
}

extern "C" JNIEXPORT jboolean JNICALL Java_shiraz_runtime_NativeCapture_isRevoked(JNIEnv*, jclass,
                                                                                  jlong id) {
    std::shared_ptr<Capture> c;
    {
        std::lock_guard<std::mutex> lock(registryMutex);
        auto found = registry.find(id);
        if (found == registry.end())
            return JNI_TRUE;
        c = found->second;
    }
    if (c->revoked && c->revoked->load(std::memory_order_acquire))
        return JNI_TRUE;
    return c->closed ? JNI_TRUE : JNI_FALSE;
}

extern "C" JNIEXPORT void JNICALL Java_shiraz_runtime_NativeCapture_close(JNIEnv* env, jclass,
                                                                          jlong id) {
    checked(env, [&]() -> int {
        std::shared_ptr<Capture> c;
        {
            std::lock_guard<std::mutex> lock(registryMutex);
            auto found = registry.find(id);
            if (found == registry.end())
                return 0;
            c = found->second;
            registry.erase(found);
        }
        std::shared_ptr<shiraz::audio_capture::PipeWireCaptureStream> pwToStop;
        {
            std::lock_guard<std::mutex> lock(c->mutex);
            pwToStop = c->pw;
        }
        if (pwToStop)
            pwToStop->stop();
        std::uint64_t slot = 0;
        {
            std::lock_guard<std::mutex> lock(c->mutex);
            c->dispose();
            slot = c->leaseSlot;
            c->leaseSlot = 0;
        }
        if (slot != 0)
            shiraz::resources::ResourceLeaseClient::instance().release(slot);
        return 0;
    });
}

extern "C" JNIEXPORT jintArray JNICALL Java_shiraz_runtime_NativeCapture_cameraSize(JNIEnv* env,
                                                                                    jclass,
                                                                                    jlong id) {
    if (!allowed(env, "android.permission.CAMERA"))
        return nullptr;
    return checked(env, [&]() -> jintArray {
        auto c = get(id);
        std::lock_guard<std::mutex> lock(c->mutex);
        if (c->closed || c->width <= 0 || c->height <= 0)
            throw std::runtime_error("Camera closed");
        jint size[2] = {c->width, c->height};
        jintArray out = env->NewIntArray(2);
        if (out)
            env->SetIntArrayRegion(out, 0, 2, size);
        return out;
    });
}

extern "C" JNIEXPORT jint JNICALL Java_shiraz_runtime_NativeCapture_cameraCount(JNIEnv*, jclass,
                                                                                jboolean approve) {
    shiraz::video_capture::CameraChannel channel;
    if (channel.configured() && std::getenv("SHIRAZ_CAMERA_DEVICE_ONLY"))
        return channel.status(approve);
#ifdef SHIRAZ_HAVE_PIPEWIRE
    if (shiraz::video_capture::PipeWireCamera::available())
        return 1;
    if (const char* target = std::getenv("SHIRAZ_PIPEWIRE_CAMERA_TARGET"); target && *target)
        return 0;
#endif
    if (channel.configured())
        return channel.status(approve);
    for (int i = 0; i < 64; i++) {
        char path[32];
        std::snprintf(path, sizeof(path), "/dev/video%d", i);
        if (::access(path, F_OK) == 0)
            return 1;
    }
    return 0;
}

// This ALSA/PipeWire bridge does not negotiate monotonic hardware timestamp mode.
extern "C" JNIEXPORT jlongArray JNICALL
Java_shiraz_runtime_NativeCapture_microphoneTimestamp(JNIEnv*, jclass, jlong) {
    return nullptr;
}

extern "C" JNIEXPORT jintArray JNICALL
Java_shiraz_runtime_NativeCapture_cameraSnapshot(JNIEnv* env, jclass type, jlong handle) {
    return Java_shiraz_runtime_NativeCapture_cameraFrame(env, type, handle);
}

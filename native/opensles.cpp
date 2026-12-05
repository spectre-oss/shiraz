// SPDX-License-Identifier: GPL-3.0-only
#include <SLES/OpenSLES_Android.h>
static const SLInterfaceID_ iid_ENGINE = {
    0x8d97c260, 0xddd4, 0x11db, 0x958f, {0x00, 0x02, 0xa5, 0xd5, 0xc5, 0x1b}};
extern "C" const SLInterfaceID SL_IID_ENGINE = &iid_ENGINE;
static const SLInterfaceID_ iid_PLAY = {
    0xef0bd9c0, 0xddd7, 0x11db, 0xbf49, {0x00, 0x02, 0xa5, 0xd5, 0xc5, 0x1b}};
extern "C" const SLInterfaceID SL_IID_PLAY = &iid_PLAY;
static const SLInterfaceID_ iid_VOLUME = {
    0x09e8ede0, 0xddde, 0x11db, 0xb4f6, {0x00, 0x02, 0xa5, 0xd5, 0xc5, 0x1b}};
extern "C" const SLInterfaceID SL_IID_VOLUME = &iid_VOLUME;
static const SLInterfaceID_ iid_BUFFERQUEUE = {
    0x2bc99cc0, 0xddd4, 0x11db, 0x8d99, {0x00, 0x02, 0xa5, 0xd5, 0xc5, 0x1b}};
extern "C" const SLInterfaceID SL_IID_BUFFERQUEUE = &iid_BUFFERQUEUE;
static const SLInterfaceID_ iid_ANDROIDSIMPLEBUFFERQUEUE = {
    0x198e4940, 0xc5d7, 0x11dd, 0xad8b, {0x00, 0x02, 0xa5, 0xd5, 0xc5, 0x1b}};
extern "C" const SLInterfaceID SL_IID_ANDROIDSIMPLEBUFFERQUEUE = &iid_ANDROIDSIMPLEBUFFERQUEUE;
static const SLInterfaceID_ iid_ANDROIDCONFIGURATION = {
    0x89f6a7e0, 0xbeac, 0x11df, 0x8b5c, {0x00, 0x02, 0xa5, 0xd5, 0xc5, 0x1b}};
extern "C" const SLInterfaceID SL_IID_ANDROIDCONFIGURATION = &iid_ANDROIDCONFIGURATION;
static const SLInterfaceID_ iid_OUTPUTMIX = {
    0x97750f60, 0xddd7, 0x11db, 0x92b1, {0x00, 0x02, 0xa5, 0xd5, 0xc5, 0x1b}};
extern "C" const SLInterfaceID SL_IID_OUTPUTMIX = &iid_OUTPUTMIX;
static const SLInterfaceID_ iid_RECORD = {
    0xc5657aa0, 0xdddb, 0x11db, 0x82f7, {0x00, 0x02, 0xa5, 0xd5, 0xc5, 0x1b}};
extern "C" const SLInterfaceID SL_IID_RECORD = &iid_RECORD;
#if defined(__APPLE__)
static const SLInterfaceID_ iid_ENVIRONMENTALREVERB = {
    0xc2e5d5f0, 0x94bd, 0x4763, 0x9cac, {0x4e, 0x23, 0x4d, 0x06, 0x83, 0x9e}};
extern "C" const SLInterfaceID SL_IID_ENVIRONMENTALREVERB = &iid_ENVIRONMENTALREVERB;
static const SLInterfaceID_ iid_EFFECTSEND = {
    0x56e7d200, 0xddd4, 0x11db, 0xaefb, {0x00, 0x02, 0xa5, 0xd5, 0xc5, 0x1b}};
extern "C" const SLInterfaceID SL_IID_EFFECTSEND = &iid_EFFECTSEND;
static const SLInterfaceID_ iid_BASSBOOST = {
    0x0634f220, 0xddd4, 0x11db, 0xa0fc, {0x00, 0x02, 0xa5, 0xd5, 0xc5, 0x1b}};
extern "C" const SLInterfaceID SL_IID_BASSBOOST = &iid_BASSBOOST;
#endif
#if defined(__APPLE__)
#include <AudioToolbox/AudioToolbox.h>
#include <algorithm>
#elif defined(_WIN32)
#include <algorithm>
#include <cstddef>
#include <cstdint>
struct ShirazWin32AudioStream;
extern "C" {
ShirazWin32AudioStream* shiraz_win32_audio_open(std::uint32_t sampleRate, std::uint16_t channels);
int shiraz_win32_audio_write(ShirazWin32AudioStream* s, const std::int16_t* pcm,
                             std::size_t frames);
void shiraz_win32_audio_close(ShirazWin32AudioStream* s);
}
#else
#include <alsa/asoundlib.h>
#endif
#include <condition_variable>
#include <chrono>
#include <mutex>
#include <thread>
#include <deque>
#include <vector>
#include <atomic>
#include <cmath>
#include <cstring>
#include <cstdlib>
#include <cstdio>
#include <type_traits>
#include <new>
namespace {
#if !defined(SHIRAZ_OPENSL_GUEST)
template <class T> T guest_table(T value) {
    return value;
}
#endif
template <class R, class... A> auto unsupported(R (*)(A...)) -> R (*)(A...) {
    return [](A...) -> R {
        if constexpr (!std::is_void<R>::value)
            return SL_RESULT_FEATURE_UNSUPPORTED;
    };
}
static SLObjectItf_ defaults_SLObjectItf_() {
    SLObjectItf_ t{};
    t.Realize = unsupported(t.Realize);
    t.Resume = unsupported(t.Resume);
    t.GetState = unsupported(t.GetState);
    t.GetInterface = unsupported(t.GetInterface);
    t.RegisterCallback = unsupported(t.RegisterCallback);
    t.AbortAsyncOperation = unsupported(t.AbortAsyncOperation);
    t.Destroy = unsupported(t.Destroy);
    t.SetPriority = unsupported(t.SetPriority);
    t.GetPriority = unsupported(t.GetPriority);
    t.SetLossOfControlInterfaces = unsupported(t.SetLossOfControlInterfaces);
    return t;
}
static SLEngineItf_ defaults_SLEngineItf_() {
    SLEngineItf_ t{};
    t.CreateLEDDevice = unsupported(t.CreateLEDDevice);
    t.CreateVibraDevice = unsupported(t.CreateVibraDevice);
    t.CreateAudioPlayer = unsupported(t.CreateAudioPlayer);
    t.CreateAudioRecorder = unsupported(t.CreateAudioRecorder);
    t.CreateMidiPlayer = unsupported(t.CreateMidiPlayer);
    t.CreateListener = unsupported(t.CreateListener);
    t.Create3DGroup = unsupported(t.Create3DGroup);
    t.CreateOutputMix = unsupported(t.CreateOutputMix);
    t.CreateMetadataExtractor = unsupported(t.CreateMetadataExtractor);
    t.CreateExtensionObject = unsupported(t.CreateExtensionObject);
    t.QueryNumSupportedInterfaces = unsupported(t.QueryNumSupportedInterfaces);
    t.QuerySupportedInterfaces = unsupported(t.QuerySupportedInterfaces);
    t.QueryNumSupportedExtensions = unsupported(t.QueryNumSupportedExtensions);
    t.QuerySupportedExtension = unsupported(t.QuerySupportedExtension);
    t.IsExtensionSupported = unsupported(t.IsExtensionSupported);
    return t;
}
static SLPlayItf_ defaults_SLPlayItf_() {
    SLPlayItf_ t{};
    t.SetPlayState = unsupported(t.SetPlayState);
    t.GetPlayState = unsupported(t.GetPlayState);
    t.GetDuration = unsupported(t.GetDuration);
    t.GetPosition = unsupported(t.GetPosition);
    t.RegisterCallback = unsupported(t.RegisterCallback);
    t.SetCallbackEventsMask = unsupported(t.SetCallbackEventsMask);
    t.GetCallbackEventsMask = unsupported(t.GetCallbackEventsMask);
    t.SetMarkerPosition = unsupported(t.SetMarkerPosition);
    t.ClearMarkerPosition = unsupported(t.ClearMarkerPosition);
    t.GetMarkerPosition = unsupported(t.GetMarkerPosition);
    t.SetPositionUpdatePeriod = unsupported(t.SetPositionUpdatePeriod);
    t.GetPositionUpdatePeriod = unsupported(t.GetPositionUpdatePeriod);
    return t;
}
static SLVolumeItf_ defaults_SLVolumeItf_() {
    SLVolumeItf_ t{};
    t.SetVolumeLevel = unsupported(t.SetVolumeLevel);
    t.GetVolumeLevel = unsupported(t.GetVolumeLevel);
    t.GetMaxVolumeLevel = unsupported(t.GetMaxVolumeLevel);
    t.SetMute = unsupported(t.SetMute);
    t.GetMute = unsupported(t.GetMute);
    t.EnableStereoPosition = unsupported(t.EnableStereoPosition);
    t.IsEnabledStereoPosition = unsupported(t.IsEnabledStereoPosition);
    t.SetStereoPosition = unsupported(t.SetStereoPosition);
    t.GetStereoPosition = unsupported(t.GetStereoPosition);
    return t;
}
static SLAndroidSimpleBufferQueueItf_ defaults_SLAndroidSimpleBufferQueueItf_() {
    SLAndroidSimpleBufferQueueItf_ t{};
    t.Enqueue = unsupported(t.Enqueue);
    t.Clear = unsupported(t.Clear);
    t.GetState = unsupported(t.GetState);
    t.RegisterCallback = unsupported(t.RegisterCallback);
    return t;
}
static SLAndroidConfigurationItf_ defaults_SLAndroidConfigurationItf_() {
    SLAndroidConfigurationItf_ t{};
    t.SetConfiguration = unsupported(t.SetConfiguration);
    t.GetConfiguration = unsupported(t.GetConfiguration);
    t.AcquireJavaProxy = unsupported(t.AcquireJavaProxy);
    t.ReleaseJavaProxy = unsupported(t.ReleaseJavaProxy);
    return t;
}
#if defined(__APPLE__)
static SLRecordItf_ defaults_SLRecordItf_() {
    SLRecordItf_ t{};
    t.SetRecordState = unsupported(t.SetRecordState);
    t.GetRecordState = unsupported(t.GetRecordState);
    t.SetDurationLimit = unsupported(t.SetDurationLimit);
    t.GetPosition = unsupported(t.GetPosition);
    t.RegisterCallback = unsupported(t.RegisterCallback);
    t.SetCallbackEventsMask = unsupported(t.SetCallbackEventsMask);
    t.GetCallbackEventsMask = unsupported(t.GetCallbackEventsMask);
    t.SetMarkerPosition = unsupported(t.SetMarkerPosition);
    t.ClearMarkerPosition = unsupported(t.ClearMarkerPosition);
    t.GetMarkerPosition = unsupported(t.GetMarkerPosition);
    t.SetPositionUpdatePeriod = unsupported(t.SetPositionUpdatePeriod);
    t.GetPositionUpdatePeriod = unsupported(t.GetPositionUpdatePeriod);
    return t;
}
static SLBassBoostItf_ defaults_SLBassBoostItf_() {
    SLBassBoostItf_ t{};
    t.SetEnabled = unsupported(t.SetEnabled);
    t.IsEnabled = unsupported(t.IsEnabled);
    t.SetStrength = unsupported(t.SetStrength);
    t.GetRoundedStrength = unsupported(t.GetRoundedStrength);
    t.IsStrengthSupported = unsupported(t.IsStrengthSupported);
    return t;
}
static SLEnvironmentalReverbItf_ defaults_SLEnvironmentalReverbItf_() {
    SLEnvironmentalReverbItf_ t{};
    t.SetRoomLevel = unsupported(t.SetRoomLevel);
    t.GetRoomLevel = unsupported(t.GetRoomLevel);
    t.SetRoomHFLevel = unsupported(t.SetRoomHFLevel);
    t.GetRoomHFLevel = unsupported(t.GetRoomHFLevel);
    t.SetDecayTime = unsupported(t.SetDecayTime);
    t.GetDecayTime = unsupported(t.GetDecayTime);
    t.SetDecayHFRatio = unsupported(t.SetDecayHFRatio);
    t.GetDecayHFRatio = unsupported(t.GetDecayHFRatio);
    t.SetReflectionsLevel = unsupported(t.SetReflectionsLevel);
    t.GetReflectionsLevel = unsupported(t.GetReflectionsLevel);
    t.SetReflectionsDelay = unsupported(t.SetReflectionsDelay);
    t.GetReflectionsDelay = unsupported(t.GetReflectionsDelay);
    t.SetReverbLevel = unsupported(t.SetReverbLevel);
    t.GetReverbLevel = unsupported(t.GetReverbLevel);
    t.SetReverbDelay = unsupported(t.SetReverbDelay);
    t.GetReverbDelay = unsupported(t.GetReverbDelay);
    t.SetDiffusion = unsupported(t.SetDiffusion);
    t.GetDiffusion = unsupported(t.GetDiffusion);
    t.SetDensity = unsupported(t.SetDensity);
    t.GetDensity = unsupported(t.GetDensity);
    t.SetEnvironmentalReverbProperties = unsupported(t.SetEnvironmentalReverbProperties);
    t.GetEnvironmentalReverbProperties = unsupported(t.GetEnvironmentalReverbProperties);
    return t;
}
static SLEffectSendItf_ defaults_SLEffectSendItf_() {
    SLEffectSendItf_ t{};
    t.EnableEffectSend = unsupported(t.EnableEffectSend);
    t.IsEnabled = unsupported(t.IsEnabled);
    t.SetDirectLevel = unsupported(t.SetDirectLevel);
    t.GetDirectLevel = unsupported(t.GetDirectLevel);
    t.SetSendLevel = unsupported(t.SetSendLevel);
    t.GetSendLevel = unsupported(t.GetSendLevel);
    return t;
}
struct AuxSendState {
    const void* auxEffect = nullptr;
    bool enabled = false;
    SLmillibel sendLevel = SL_MILLIBEL_MIN;
};
struct CaptureSlot {
    unsigned char* data = nullptr;
    size_t size = 0;
};
#endif
struct Object;
template <class Table> struct Interface {
    const Table* table;
    Object* owner;
};
struct Object {
    Interface<SLOutputMixItf_> mix;
    Interface<SLObjectItf_> object;
    Interface<SLEngineItf_> engine;
    Interface<SLPlayItf_> play;
    Interface<SLVolumeItf_> volume;
    Interface<SLAndroidSimpleBufferQueueItf_> queue;
    Interface<SLAndroidConfigurationItf_> config;
#if defined(__APPLE__)
    Interface<SLRecordItf_> record;
    Interface<SLBassBoostItf_> bassBoost;
    Interface<SLEnvironmentalReverbItf_> reverb;
    Interface<SLEffectSendItf_> effectSend;
#endif
    int kind;
    SLuint32 state = SL_OBJECT_STATE_UNREALIZED, playState = SL_PLAYSTATE_STOPPED;
    unsigned rate = 48000, channels = 2, bits = 16, capacity = 4, generation = 0, completed = 0;
    uint64_t frames = 0;
    bool floating = false, done = false, muted = false, selfDelete = false;
    SLmillibel gain = 0;
    std::mutex mutex;
    std::condition_variable changed;
    std::thread worker;
    std::deque<std::vector<unsigned char>> buffers;
#if defined(__APPLE__)
    AudioQueueRef pcm = nullptr;
    AudioQueueRef captureQueue = nullptr;
    SLuint32 recordState = SL_RECORDSTATE_STOPPED;
    SLmillisecond durationLimit = SL_TIME_UNKNOWN;
    SLmillisecond recordMarker = SL_TIME_UNKNOWN;
    SLmillisecond recordUpdatePeriod = 1000;
    SLuint32 recordEventMask = 0;
    bool recordMarkerFired = false;
    bool recordLimitFired = false;
    bool nullCapture = false;
    slRecordCallback recordCallback = nullptr;
    void* recordContext = nullptr;
#if defined(SHIRAZ_OPENSL_GUEST)
    OpenSLDomain recordCallbackDomain;
#endif
    std::deque<CaptureSlot> captureSlots;
    std::deque<unsigned char> capturedBytes;
    bool bassBoostEnabled = false;
    SLpermille bassBoostStrength = 0;
    SLEnvironmentalReverbSettings reverbSettings = SL_I3DL2_ENVIRONMENT_PRESET_DEFAULT;
    SLmillibel directLevel = 0;
    std::vector<AuxSendState> auxSends;
#elif defined(_WIN32)
    ShirazWin32AudioStream* pcm = nullptr;
#else
    snd_pcm_t* pcm = nullptr;
#endif
    slAndroidSimpleBufferQueueCallback callback = nullptr;
    void* callbackContext = nullptr;
    slPlayCallback playCallback = nullptr;
    void* playContext = nullptr;
    SLuint32 eventMask = 0;
    SLmillisecond marker = SL_TIME_UNKNOWN;
    bool markerFired = false;
#if defined(SHIRAZ_OPENSL_GUEST)
    bool workerFinished = false;
    OpenSLDomain callbackDomain, playCallbackDomain;
#endif
    explicit Object(int type);
    ~Object() {
#if defined(__APPLE__)
        if (pcm)
            AudioQueueDispose(pcm, true);
        if (captureQueue)
            AudioQueueDispose(captureQueue, true);
#elif defined(_WIN32)
        if (pcm)
            shiraz_win32_audio_close(pcm);
#else
        if (pcm)
            snd_pcm_close(pcm);
#endif
#if defined(SHIRAZ_OPENSL_GUEST)
        shiraz_opensl_track(this, false);
#endif
    }
};
template <class Table> Object* owner(const Table* const* self) {
    return reinterpret_cast<const Interface<Table>*>(self)->owner;
}
bool same(SLInterfaceID a, SLInterfaceID b) {
    return a && b && !std::memcmp(a, b, sizeof(SLInterfaceID_));
}
#if defined(__APPLE__)
SLresult getInterface(SLObjectItf self, SLInterfaceID id, void* out) {
    if (!out)
        return SL_RESULT_PARAMETER_INVALID;
    Object* o = owner(self);
    void* value = nullptr;
    if (o->kind == 1) {
        if (same(id, SL_IID_OUTPUTMIX))
            value = &o->mix;
        else if (same(id, SL_IID_BASSBOOST))
            value = &o->bassBoost;
        else if (same(id, SL_IID_ENVIRONMENTALREVERB))
            value = &o->reverb;
    }
    if (same(id, SL_IID_ENGINE) && o->kind == 0)
        value = &o->engine;
    if (o->kind == 2) {
        if (same(id, SL_IID_PLAY))
            value = &o->play;
        else if (same(id, SL_IID_VOLUME))
            value = &o->volume;
        else if (same(id, SL_IID_BUFFERQUEUE) || same(id, SL_IID_ANDROIDSIMPLEBUFFERQUEUE))
            value = &o->queue;
        else if (same(id, SL_IID_ANDROIDCONFIGURATION))
            value = &o->config;
        else if (same(id, SL_IID_EFFECTSEND))
            value = &o->effectSend;
    }
    if (o->kind == 3) {
        if (same(id, SL_IID_RECORD))
            value = &o->record;
        else if (same(id, SL_IID_BUFFERQUEUE) || same(id, SL_IID_ANDROIDSIMPLEBUFFERQUEUE))
            value = &o->queue;
        else if (same(id, SL_IID_ANDROIDCONFIGURATION))
            value = &o->config;
    }
    *static_cast<void**>(out) = value;
    return value ? SL_RESULT_SUCCESS : SL_RESULT_FEATURE_UNSUPPORTED;
}
#else
SLresult getInterface(SLObjectItf self, SLInterfaceID id, void* out) {
    if (!out)
        return SL_RESULT_PARAMETER_INVALID;
    Object* o = owner(self);
    void* value = nullptr;
    if (same(id, SL_IID_OUTPUTMIX) && o->kind == 1)
        value = &o->mix;
    if (same(id, SL_IID_ENGINE) && o->kind == 0)
        value = &o->engine;
    if (o->kind == 2) {
        if (same(id, SL_IID_PLAY))
            value = &o->play;
        else if (same(id, SL_IID_VOLUME))
            value = &o->volume;
        else if (same(id, SL_IID_BUFFERQUEUE) || same(id, SL_IID_ANDROIDSIMPLEBUFFERQUEUE))
            value = &o->queue;
        else if (same(id, SL_IID_ANDROIDCONFIGURATION))
            value = &o->config;
    }
    *static_cast<void**>(out) = value;
    return value ? SL_RESULT_SUCCESS : SL_RESULT_FEATURE_UNSUPPORTED;
}
#endif
void run(Object* o) {
    for (;;) {
        std::vector<unsigned char> bytes;
        unsigned generation;
        float gain;
        {
            std::unique_lock<std::mutex> lock(o->mutex);
            o->changed.wait(lock, [&] {
                return o->done || (o->playState == SL_PLAYSTATE_PLAYING && !o->buffers.empty());
            });
            if (o->done)
                return;
            bytes = std::move(o->buffers.front());
            generation = o->generation;
#if defined(__APPLE__)
            gain = o->muted ? 0.f : std::pow(10.f, float(o->gain + o->directLevel) / 2000.f);
#else
            gain = o->muted ? 0.f : std::pow(10.f, float(o->gain) / 2000.f);
#endif
        }
        const auto started = std::chrono::steady_clock::now();
        if (gain != 1.f) {
            if (o->floating) {
                auto* p = reinterpret_cast<float*>(bytes.data());
                for (size_t i = 0; i < bytes.size() / 4; i++)
                    p[i] *= gain;
            } else {
                auto* p = reinterpret_cast<int16_t*>(bytes.data());
                for (size_t i = 0; i < bytes.size() / 2; i++)
                    p[i] = int16_t(p[i] * gain);
            }
        }
        size_t count = bytes.size() / (o->channels * (o->bits / 8)), written = 0;
#if defined(__APPLE__)
        AudioQueueBufferRef buffer = nullptr;
        if (!AudioQueueAllocateBuffer(o->pcm, UInt32(bytes.size()), &buffer)) {
            std::memcpy(buffer->mAudioData, bytes.data(), bytes.size());
            buffer->mAudioDataByteSize = UInt32(bytes.size());
            if (!AudioQueueEnqueueBuffer(o->pcm, buffer, 0, nullptr))
                written = count;
            else
                AudioQueueFreeBuffer(o->pcm, buffer);
        }
#elif defined(_WIN32)
        if (o->pcm && count > 0) {
            if (o->floating) {
                const auto* src = reinterpret_cast<const float*>(bytes.data());
                const size_t samples = count * o->channels;
                std::vector<std::int16_t> pcm16(samples, 0);
                for (size_t i = 0; i < samples; ++i)
                    pcm16[i] =
                        static_cast<std::int16_t>(std::clamp(src[i], -1.0f, 1.0f) * 32767.0f);
                shiraz_win32_audio_write(o->pcm, pcm16.data(), count);
            } else {
                shiraz_win32_audio_write(
                    o->pcm, reinterpret_cast<const std::int16_t*>(bytes.data()), count);
            }
        }
        written = count;
#else
        while (written < count) {
            auto n = snd_pcm_writei(o->pcm, bytes.data() + written * o->channels * (o->bits / 8),
                                    count - written);
            if (n < 0) {
                if (snd_pcm_recover(o->pcm, int(n), 1) < 0)
                    break;
            } else if (n == 0)
                break;
            else
                written += size_t(n);
        }
#endif
        slAndroidSimpleBufferQueueCallback callback = nullptr;
        void* context = nullptr;
#if defined(SHIRAZ_OPENSL_GUEST)
        OpenSLDomain callbackDomain;
#endif
        {
            std::unique_lock<std::mutex> lock(o->mutex);
            // A null/file PCM accepts writes immediately. Do not turn its completion
            // callbacks into a busy loop; time already spent in a hardware write counts.
            const auto deadline =
                started + std::chrono::nanoseconds(uint64_t(written) * 1000000000 / o->rate);
            o->changed.wait_until(lock, deadline,
                                  [&] { return o->done || o->generation != generation; });
            if (o->done)
                return;
            if (o->generation == generation) {
                if (!o->buffers.empty())
                    o->buffers.pop_front();
                o->frames += written;
                ++o->completed;
                callback = o->callback;
                context = o->callbackContext;
#if defined(SHIRAZ_OPENSL_GUEST)
                callbackDomain = o->callbackDomain;
#endif
            }
        }
        if (callback) {
#if defined(SHIRAZ_OPENSL_GUEST)
            shiraz_opensl_callback(reinterpret_cast<void*>(callback), &o->queue, context, 0, false,
                                   std::move(callbackDomain));
#else
            callback(reinterpret_cast<SLAndroidSimpleBufferQueueItf>(&o->queue), context);
#endif
        }
        slPlayCallback end = nullptr;
        void* endContext = nullptr;
        SLuint32 events = 0;
#if defined(SHIRAZ_OPENSL_GUEST)
        OpenSLDomain endDomain;
#endif
        {
            std::lock_guard<std::mutex> lock(o->mutex);
            if (!o->done) {
                if (o->buffers.empty())
                    events |= o->eventMask & SL_PLAYEVENT_HEADATEND;
                if (!o->markerFired && o->marker != SL_TIME_UNKNOWN &&
                    o->frames * 1000 / o->rate >= o->marker) {
                    events |= o->eventMask & SL_PLAYEVENT_HEADATMARKER;
                    o->markerFired = true;
                }
                if (events) {
                    end = o->playCallback;
                    endContext = o->playContext;
#if defined(SHIRAZ_OPENSL_GUEST)
                    endDomain = o->playCallbackDomain;
#endif
                }
            }
        }
        if (end) {
#if defined(SHIRAZ_OPENSL_GUEST)
            shiraz_opensl_callback(reinterpret_cast<void*>(end), &o->play, endContext, events, true,
                                   std::move(endDomain));
#else
            end(reinterpret_cast<SLPlayItf>(&o->play), endContext, events);
#endif
        }
    }
}
#if defined(__APPLE__)
void captureInputReady(void* context, AudioQueueRef queue, AudioQueueBufferRef buffer,
                       const AudioTimeStamp*, UInt32, const AudioStreamPacketDescription*) {
    auto* o = static_cast<Object*>(context);
    if (!o || !buffer)
        return;
    {
        std::lock_guard<std::mutex> lock(o->mutex);
        if (!o->done && o->recordState == SL_RECORDSTATE_RECORDING && buffer->mAudioData &&
            buffer->mAudioDataByteSize > 0) {
            constexpr size_t kMaxCapturedBytes = 4u * 1024u * 1024u;
            const auto* src = static_cast<const unsigned char*>(buffer->mAudioData);
            size_t take =
                std::min(static_cast<size_t>(buffer->mAudioDataByteSize),
                         kMaxCapturedBytes - std::min(o->capturedBytes.size(), kMaxCapturedBytes));
            if (take > 0)
                o->capturedBytes.insert(o->capturedBytes.end(), src, src + take);
            o->changed.notify_all();
        }
        if (o->done)
            return;
    }
    AudioQueueEnqueueBuffer(queue, buffer, 0, nullptr);
}
void runRecorder(Object* o) {
    for (;;) {
        CaptureSlot slot{};
        unsigned generation = 0;
        {
            std::unique_lock<std::mutex> lock(o->mutex);
            o->changed.wait(lock, [&] {
                return o->done ||
                       (o->recordState == SL_RECORDSTATE_RECORDING && !o->captureSlots.empty());
            });
            if (o->done)
                return;
            slot = o->captureSlots.front();
            generation = o->generation;
        }
        const size_t frameBytes = o->channels * (o->bits / 8);
        const size_t count = frameBytes ? (slot.size / frameBytes) : 0;
        const auto started = std::chrono::steady_clock::now();
        const auto deadline =
            started + std::chrono::nanoseconds(uint64_t(count) * 1000000000 / o->rate);
        bool delivered = false;
        slAndroidSimpleBufferQueueCallback callback = nullptr;
        void* context = nullptr;
        slRecordCallback recCallback = nullptr;
        void* recContext = nullptr;
        SLuint32 recEvents = 0;
#if defined(SHIRAZ_OPENSL_GUEST)
        OpenSLDomain callbackDomain;
        OpenSLDomain recDomain;
#endif
        {
            std::unique_lock<std::mutex> lock(o->mutex);
            if (o->nullCapture) {
                o->changed.wait_until(lock, deadline, [&] {
                    return o->done || o->generation != generation ||
                           o->recordState != SL_RECORDSTATE_RECORDING;
                });
            } else {
                o->changed.wait_until(lock, deadline, [&] {
                    return o->done || o->generation != generation ||
                           o->recordState != SL_RECORDSTATE_RECORDING ||
                           o->capturedBytes.size() >= slot.size;
                });
            }
            if (o->done)
                return;
            if (o->generation == generation && o->recordState == SL_RECORDSTATE_RECORDING &&
                !o->captureSlots.empty() && o->captureSlots.front().data == slot.data &&
                o->captureSlots.front().size == slot.size) {
                o->captureSlots.pop_front();
                size_t copied = 0;
                if (!o->nullCapture) {
                    copied = std::min(slot.size, o->capturedBytes.size());
                    for (size_t i = 0; i < copied; ++i) {
                        slot.data[i] = o->capturedBytes.front();
                        o->capturedBytes.pop_front();
                    }
                }
                if (copied < slot.size)
                    std::memset(slot.data + copied, 0, slot.size - copied);
                o->frames += count;
                ++o->completed;
                delivered = true;
                callback = o->callback;
                context = o->callbackContext;
#if defined(SHIRAZ_OPENSL_GUEST)
                callbackDomain = o->callbackDomain;
#endif
                SLmillisecond posMs = static_cast<SLmillisecond>(o->frames * 1000 / o->rate);
                if (!o->recordMarkerFired && o->recordMarker != SL_TIME_UNKNOWN &&
                    posMs >= o->recordMarker) {
                    o->recordMarkerFired = true;
                    recEvents |= o->recordEventMask & SL_RECORDEVENT_HEADATMARKER;
                }
                if (!o->recordLimitFired && o->durationLimit != SL_TIME_UNKNOWN &&
                    posMs >= o->durationLimit) {
                    o->recordLimitFired = true;
                    o->recordState = SL_RECORDSTATE_STOPPED;
                    recEvents |= o->recordEventMask & SL_RECORDEVENT_HEADATLIMIT;
                }
                if (recEvents) {
                    recCallback = o->recordCallback;
                    recContext = o->recordContext;
#if defined(SHIRAZ_OPENSL_GUEST)
                    recDomain = o->recordCallbackDomain;
#endif
                }
            }
        }
        if (delivered && callback) {
#if defined(SHIRAZ_OPENSL_GUEST)
            shiraz_opensl_callback(reinterpret_cast<void*>(callback), &o->queue, context, 0, false,
                                   std::move(callbackDomain));
#else
            callback(reinterpret_cast<SLAndroidSimpleBufferQueueItf>(&o->queue), context);
#endif
        }
        if (recEvents && recCallback) {
#if defined(SHIRAZ_OPENSL_GUEST)
            shiraz_opensl_callback(reinterpret_cast<void*>(recCallback), &o->record, recContext,
                                   recEvents, true, std::move(recDomain));
#else
            recCallback(reinterpret_cast<SLRecordItf>(&o->record), recContext, recEvents);
#endif
        }
    }
}
SLresult realize(SLObjectItf self, SLboolean async) {
    if (async)
        return SL_RESULT_FEATURE_UNSUPPORTED;
    Object* o = owner(self);
    std::lock_guard<std::mutex> lock(o->mutex);
    if (o->state == SL_OBJECT_STATE_REALIZED)
        return SL_RESULT_PRECONDITIONS_VIOLATED;
    if (o->kind == 2) {
        AudioStreamBasicDescription format{};
        format.mSampleRate = o->rate;
        format.mFormatID = kAudioFormatLinearPCM;
        format.mFormatFlags =
            kAudioFormatFlagIsPacked |
            (o->floating ? kAudioFormatFlagIsFloat : kAudioFormatFlagIsSignedInteger);
        format.mBytesPerPacket = format.mBytesPerFrame = o->channels * (o->bits / 8);
        format.mFramesPerPacket = 1;
        format.mChannelsPerFrame = o->channels;
        format.mBitsPerChannel = o->bits;
        if (AudioQueueNewOutput(
                &format,
                [](void*, AudioQueueRef queue, AudioQueueBufferRef buffer) {
                    AudioQueueFreeBuffer(queue, buffer);
                },
                nullptr, nullptr, nullptr, 0, &o->pcm))
            return SL_RESULT_RESOURCE_ERROR;
        if (AudioQueueStart(o->pcm, nullptr)) {
            AudioQueueDispose(o->pcm, true);
            o->pcm = nullptr;
            return SL_RESULT_RESOURCE_ERROR;
        }
        try {
            o->worker = std::thread([o] {
                run(o);
#if defined(SHIRAZ_OPENSL_GUEST)
                {
                    std::lock_guard<std::mutex> lock(o->mutex);
                    o->workerFinished = true;
                    o->changed.notify_all();
                }
#else
                if (o->selfDelete)
                    delete o;
#endif
            });
        } catch (const std::exception&) {
            AudioQueueDispose(o->pcm, true);
            o->pcm = nullptr;
            return SL_RESULT_RESOURCE_ERROR;
        }
        std::fprintf(stderr, "SHIRAZ_OPENSL_OUTPUT rate=%u channels=%u bits=%u\n", o->rate,
                     o->channels, o->bits);
    } else if (o->kind == 3) {
        const char* backend = std::getenv("SHIRAZ_AUDIO_BACKEND");
        const char* device = std::getenv("SHIRAZ_AUDIO_DEVICE");
        o->nullCapture = (backend && std::strcmp(backend, "null") == 0) ||
                         (device && std::strcmp(device, "null") == 0);
        if (!o->nullCapture) {
            AudioStreamBasicDescription format{};
            format.mSampleRate = o->rate;
            format.mFormatID = kAudioFormatLinearPCM;
            format.mFormatFlags =
                kAudioFormatFlagIsPacked |
                (o->floating ? kAudioFormatFlagIsFloat : kAudioFormatFlagIsSignedInteger);
            format.mBytesPerPacket = format.mBytesPerFrame = o->channels * (o->bits / 8);
            format.mFramesPerPacket = 1;
            format.mChannelsPerFrame = o->channels;
            format.mBitsPerChannel = o->bits;
            if (AudioQueueNewInput(&format, captureInputReady, o, nullptr, nullptr, 0,
                                   &o->captureQueue))
                return SL_RESULT_RESOURCE_ERROR;
            const UInt32 bufBytes =
                std::max<UInt32>(format.mBytesPerFrame, (o->rate / 50) * format.mBytesPerFrame);
            for (int i = 0; i < 3; ++i) {
                AudioQueueBufferRef buffer = nullptr;
                if (AudioQueueAllocateBuffer(o->captureQueue, bufBytes, &buffer) ||
                    AudioQueueEnqueueBuffer(o->captureQueue, buffer, 0, nullptr)) {
                    AudioQueueDispose(o->captureQueue, true);
                    o->captureQueue = nullptr;
                    return SL_RESULT_RESOURCE_ERROR;
                }
            }
            if (AudioQueueStart(o->captureQueue, nullptr)) {
                AudioQueueDispose(o->captureQueue, true);
                o->captureQueue = nullptr;
                return SL_RESULT_RESOURCE_ERROR;
            }
        }
        try {
            o->worker = std::thread([o] {
                runRecorder(o);
#if defined(SHIRAZ_OPENSL_GUEST)
                {
                    std::lock_guard<std::mutex> lock(o->mutex);
                    o->workerFinished = true;
                    o->changed.notify_all();
                }
#else
                if (o->selfDelete)
                    delete o;
#endif
            });
        } catch (const std::exception&) {
            if (o->captureQueue) {
                AudioQueueStop(o->captureQueue, true);
                AudioQueueDispose(o->captureQueue, true);
                o->captureQueue = nullptr;
            }
            return SL_RESULT_RESOURCE_ERROR;
        }
        std::fprintf(stderr, "SHIRAZ_OPENSL_INPUT rate=%u channels=%u bits=%u null=%d\n", o->rate,
                     o->channels, o->bits, int(o->nullCapture));
    }
    o->state = SL_OBJECT_STATE_REALIZED;
    return SL_RESULT_SUCCESS;
}
void destroy(SLObjectItf self) {
    Object* o = owner(self);
    AudioQueueRef capture = nullptr;
    {
        std::lock_guard<std::mutex> lock(o->mutex);
        o->done = true;
        capture = o->captureQueue;
        o->captureQueue = nullptr;
        o->changed.notify_all();
    }
    if (capture) {
        AudioQueueStop(capture, true);
        AudioQueueDispose(capture, true);
    }
    if (o->worker.joinable()) {
        if (o->worker.get_id() == std::this_thread::get_id()) {
            o->selfDelete = true;
            o->worker.detach();
            return;
        }
        o->worker.join();
    }
#if defined(SHIRAZ_OPENSL_GUEST)
    if (o->selfDelete) {
        std::unique_lock<std::mutex> lock(o->mutex);
        o->changed.wait(lock, [&] { return o->workerFinished; });
    }
#endif
    delete o;
}
#else
SLresult realize(SLObjectItf self, SLboolean async) {
    if (async)
        return SL_RESULT_FEATURE_UNSUPPORTED;
    Object* o = owner(self);
    std::lock_guard<std::mutex> lock(o->mutex);
    if (o->state == SL_OBJECT_STATE_REALIZED)
        return SL_RESULT_PRECONDITIONS_VIOLATED;
    if (o->kind == 2) {
#if defined(__APPLE__)
        AudioStreamBasicDescription format{};
        format.mSampleRate = o->rate;
        format.mFormatID = kAudioFormatLinearPCM;
        format.mFormatFlags =
            kAudioFormatFlagIsPacked |
            (o->floating ? kAudioFormatFlagIsFloat : kAudioFormatFlagIsSignedInteger);
        format.mBytesPerPacket = format.mBytesPerFrame = o->channels * (o->bits / 8);
        format.mFramesPerPacket = 1;
        format.mChannelsPerFrame = o->channels;
        format.mBitsPerChannel = o->bits;
        if (AudioQueueNewOutput(
                &format,
                [](void*, AudioQueueRef queue, AudioQueueBufferRef buffer) {
                    AudioQueueFreeBuffer(queue, buffer);
                },
                nullptr, nullptr, nullptr, 0, &o->pcm))
            return SL_RESULT_RESOURCE_ERROR;
        if (AudioQueueStart(o->pcm, nullptr)) {
            AudioQueueDispose(o->pcm, true);
            o->pcm = nullptr;
            return SL_RESULT_RESOURCE_ERROR;
        }
#elif defined(_WIN32)
        const char* device = std::getenv("SHIRAZ_AUDIO_DEVICE");
        if (!device || std::strcmp(device, "null") != 0)
            o->pcm = shiraz_win32_audio_open(o->rate, static_cast<std::uint16_t>(o->channels));
#else
        const char* device = std::getenv("SHIRAZ_AUDIO_DEVICE");
        if (!device || !*device)
            device = "default";
        if (snd_pcm_open(&o->pcm, device, SND_PCM_STREAM_PLAYBACK, 0) < 0)
            return SL_RESULT_RESOURCE_ERROR;
        if (snd_pcm_set_params(o->pcm,
                               o->floating ? SND_PCM_FORMAT_FLOAT_LE : SND_PCM_FORMAT_S16_LE,
                               SND_PCM_ACCESS_RW_INTERLEAVED, o->channels, o->rate, 1, 80000) < 0) {
            snd_pcm_close(o->pcm);
            o->pcm = nullptr;
            return SL_RESULT_CONTENT_UNSUPPORTED;
        }
#endif
        try {
            o->worker = std::thread([o] {
                run(o);
#if defined(SHIRAZ_OPENSL_GUEST)
                {
                    std::lock_guard<std::mutex> lock(o->mutex);
                    o->workerFinished = true;
                    o->changed.notify_all();
                }
#else
                if (o->selfDelete)
                    delete o;
#endif
            });
        } catch (const std::exception&) {
#if defined(__APPLE__)
            AudioQueueDispose(o->pcm, true);
#elif defined(_WIN32)
            if (o->pcm)
                shiraz_win32_audio_close(o->pcm);
#else
            snd_pcm_close(o->pcm);
#endif
            o->pcm = nullptr;
            return SL_RESULT_RESOURCE_ERROR;
        }
        std::fprintf(stderr, "SHIRAZ_OPENSL_OUTPUT rate=%u channels=%u bits=%u\n", o->rate,
                     o->channels, o->bits);
    }
    o->state = SL_OBJECT_STATE_REALIZED;
    return SL_RESULT_SUCCESS;
}
void destroy(SLObjectItf self) {
    Object* o = owner(self);
    {
        std::lock_guard<std::mutex> lock(o->mutex);
        o->done = true;
        o->changed.notify_all();
    }
    if (o->worker.joinable()) {
        if (o->worker.get_id() == std::this_thread::get_id()) {
            o->selfDelete = true;
            o->worker.detach();
            return;
        }
        o->worker.join();
    }
#if defined(SHIRAZ_OPENSL_GUEST)
    if (o->selfDelete) {
        std::unique_lock<std::mutex> lock(o->mutex);
        o->changed.wait(lock, [&] { return o->workerFinished; });
    }
#endif
    delete o;
}
#endif
SLresult setPlay(SLPlayItf self, SLuint32 state) {
    if (state < SL_PLAYSTATE_STOPPED || state > SL_PLAYSTATE_PLAYING)
        return SL_RESULT_PARAMETER_INVALID;
    Object* o = owner(self);
    std::lock_guard<std::mutex> lock(o->mutex);
    if (o->state != SL_OBJECT_STATE_REALIZED)
        return SL_RESULT_PRECONDITIONS_VIOLATED;
    o->playState = state;
    o->changed.notify_all();
    return SL_RESULT_SUCCESS;
}
SLresult enqueue(SLAndroidSimpleBufferQueueItf self, const void* data, SLuint32 size) {
    Object* o = owner(self);
    if (!data || !size || size > 4 * 1024 * 1024 || size % (o->channels * (o->bits / 8)))
        return SL_RESULT_PARAMETER_INVALID;
    std::lock_guard<std::mutex> lock(o->mutex);
#if defined(__APPLE__)
    if (o->kind == 3) {
        if (o->captureSlots.size() >= o->capacity)
            return SL_RESULT_BUFFER_INSUFFICIENT;
        o->captureSlots.push_back(
            CaptureSlot{const_cast<unsigned char*>(static_cast<const unsigned char*>(data)), size});
        o->changed.notify_all();
        return SL_RESULT_SUCCESS;
    }
#endif
    if (o->buffers.size() >= o->capacity)
        return SL_RESULT_BUFFER_INSUFFICIENT;
    try {
        o->buffers.emplace_back(static_cast<const unsigned char*>(data),
                                static_cast<const unsigned char*>(data) + size);
    } catch (const std::bad_alloc&) {
        return SL_RESULT_MEMORY_FAILURE;
    }
    o->changed.notify_all();
    return SL_RESULT_SUCCESS;
}
SLresult clear(SLAndroidSimpleBufferQueueItf self) {
    Object* o = owner(self);
    std::lock_guard<std::mutex> lock(o->mutex);
    o->buffers.clear();
#if defined(__APPLE__)
    o->captureSlots.clear();
    o->capturedBytes.clear();
#endif
    ++o->generation;
    o->completed = 0;
    o->changed.notify_all();
    return SL_RESULT_SUCCESS;
}
SLresult createPlayer(SLEngineItf, SLObjectItf* out, SLDataSource* source, SLDataSink* sink,
                      SLuint32 count, const SLInterfaceID* ids, const SLboolean* required) {
    if (!out || !source || !sink || !source->pLocator || !source->pFormat || !sink->pLocator ||
        count > 32 || (count && (!ids || !required)))
        return SL_RESULT_PARAMETER_INVALID;
    *out = nullptr;
    auto* locator = static_cast<SLDataLocator_AndroidSimpleBufferQueue*>(source->pLocator);
    auto* format = static_cast<SLDataFormat_PCM*>(source->pFormat);
    if ((locator->locatorType != SL_DATALOCATOR_ANDROIDSIMPLEBUFFERQUEUE &&
         locator->locatorType != SL_DATALOCATOR_BUFFERQUEUE) ||
        *static_cast<SLuint32*>(sink->pLocator) != SL_DATALOCATOR_OUTPUTMIX)
        return SL_RESULT_CONTENT_UNSUPPORTED;
    bool floating = format->formatType == SL_ANDROID_DATAFORMAT_PCM_EX &&
                    static_cast<SLAndroidDataFormat_PCM_EX*>(source->pFormat)->representation ==
                        SL_ANDROID_PCM_REPRESENTATION_FLOAT;
    if ((format->formatType != SL_DATAFORMAT_PCM && !floating) || format->numChannels < 1 ||
        format->numChannels > 2 || format->samplesPerSec < 8000000 ||
        format->samplesPerSec > 192000000 || format->bitsPerSample != (floating ? 32u : 16u) ||
        format->containerSize != format->bitsPerSample ||
        format->endianness != SL_BYTEORDER_LITTLEENDIAN || locator->numBuffers < 1 ||
        locator->numBuffers > 64)
        return SL_RESULT_CONTENT_UNSUPPORTED;
    Object* o = new (std::nothrow) Object(2);
    if (!o)
        return SL_RESULT_MEMORY_FAILURE;
    o->rate = format->samplesPerSec / 1000;
    o->channels = format->numChannels;
    o->bits = format->bitsPerSample;
    o->floating = floating;
    o->capacity = locator->numBuffers;
    for (unsigned i = 0; i < count; i++) {
        void* result;
        if (required[i] && getInterface(reinterpret_cast<SLObjectItf>(&o->object), ids[i],
                                        &result) != SL_RESULT_SUCCESS) {
            delete o;
            return SL_RESULT_FEATURE_UNSUPPORTED;
        }
    }
    *out = reinterpret_cast<SLObjectItf>(&o->object);
    return SL_RESULT_SUCCESS;
}
#if defined(__APPLE__)
SLresult createRecorder(SLEngineItf, SLObjectItf* out, SLDataSource* source, SLDataSink* sink,
                        SLuint32 count, const SLInterfaceID* ids, const SLboolean* required) {
    if (!out || !source || !sink || !source->pLocator || !sink->pLocator || !sink->pFormat ||
        count > 32 || (count && (!ids || !required)))
        return SL_RESULT_PARAMETER_INVALID;
    *out = nullptr;
    auto* io = static_cast<SLDataLocator_IODevice*>(source->pLocator);
    if (io->locatorType != SL_DATALOCATOR_IODEVICE || io->deviceType != SL_IODEVICE_AUDIOINPUT)
        return SL_RESULT_CONTENT_UNSUPPORTED;
    auto* locator = static_cast<SLDataLocator_AndroidSimpleBufferQueue*>(sink->pLocator);
    auto* format = static_cast<SLDataFormat_PCM*>(sink->pFormat);
    if (locator->locatorType != SL_DATALOCATOR_ANDROIDSIMPLEBUFFERQUEUE &&
        locator->locatorType != SL_DATALOCATOR_BUFFERQUEUE)
        return SL_RESULT_CONTENT_UNSUPPORTED;
    bool floating = format->formatType == SL_ANDROID_DATAFORMAT_PCM_EX &&
                    static_cast<SLAndroidDataFormat_PCM_EX*>(sink->pFormat)->representation ==
                        SL_ANDROID_PCM_REPRESENTATION_FLOAT;
    if ((format->formatType != SL_DATAFORMAT_PCM && !floating) || format->numChannels < 1 ||
        format->numChannels > 2 || format->samplesPerSec < 8000000 ||
        format->samplesPerSec > 192000000 || format->bitsPerSample != (floating ? 32u : 16u) ||
        format->containerSize != format->bitsPerSample ||
        format->endianness != SL_BYTEORDER_LITTLEENDIAN || locator->numBuffers < 1 ||
        locator->numBuffers > 64)
        return SL_RESULT_CONTENT_UNSUPPORTED;
    Object* o = new (std::nothrow) Object(3);
    if (!o)
        return SL_RESULT_MEMORY_FAILURE;
    o->rate = format->samplesPerSec / 1000;
    o->channels = format->numChannels;
    o->bits = format->bitsPerSample;
    o->floating = floating;
    o->capacity = locator->numBuffers;
    for (unsigned i = 0; i < count; i++) {
        void* result;
        if (required[i] && getInterface(reinterpret_cast<SLObjectItf>(&o->object), ids[i],
                                        &result) != SL_RESULT_SUCCESS) {
            delete o;
            return SL_RESULT_FEATURE_UNSUPPORTED;
        }
    }
    *out = reinterpret_cast<SLObjectItf>(&o->object);
    return SL_RESULT_SUCCESS;
}
#endif
SLresult registerPlayCallback(SLPlayItf self, slPlayCallback cb, void* context) {
#if defined(SHIRAZ_OPENSL_GUEST)
    OpenSLRegistration registration;
    auto status = shiraz_opensl_capture_domain(registration);
    if (status != SL_RESULT_SUCCESS)
        return status;
#endif
    auto* o = owner(self);
    std::lock_guard<std::mutex> lock(o->mutex);
    o->playCallback = cb;
    o->playContext = context;
#if defined(SHIRAZ_OPENSL_GUEST)
    o->playCallbackDomain = cb ? std::move(registration.domain) : OpenSLDomain{};
#endif
    return SL_RESULT_SUCCESS;
}
SLresult registerQueueCallback(SLAndroidSimpleBufferQueueItf self,
                               slAndroidSimpleBufferQueueCallback cb, void* context) {
#if defined(SHIRAZ_OPENSL_GUEST)
    OpenSLRegistration registration;
    auto status = shiraz_opensl_capture_domain(registration);
    if (status != SL_RESULT_SUCCESS)
        return status;
#endif
    auto* o = owner(self);
    std::lock_guard<std::mutex> lock(o->mutex);
    o->callback = cb;
    o->callbackContext = context;
#if defined(SHIRAZ_OPENSL_GUEST)
    o->callbackDomain = cb ? std::move(registration.domain) : OpenSLDomain{};
#endif
    return SL_RESULT_SUCCESS;
}
#if defined(__APPLE__)
SLresult registerRecordCallback(SLRecordItf self, slRecordCallback cb, void* context) {
#if defined(SHIRAZ_OPENSL_GUEST)
    OpenSLRegistration registration;
    auto status = shiraz_opensl_capture_domain(registration);
    if (status != SL_RESULT_SUCCESS)
        return status;
#endif
    auto* o = owner(self);
    std::lock_guard<std::mutex> lock(o->mutex);
    o->recordCallback = cb;
    o->recordContext = context;
#if defined(SHIRAZ_OPENSL_GUEST)
    o->recordCallbackDomain = cb ? std::move(registration.domain) : OpenSLDomain{};
#endif
    return SL_RESULT_SUCCESS;
}
#endif
SLObjectItf_ objectTable() {
    auto t = defaults_SLObjectItf_();
    t.Realize = realize;
    t.GetInterface = getInterface;
    t.Destroy = destroy;
    t.GetState = [](SLObjectItf self, SLuint32* state) {
        if (!state)
            return SL_RESULT_PARAMETER_INVALID;
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        *state = o->state;
        return SL_RESULT_SUCCESS;
    };
    return t;
}
#if defined(__APPLE__)
SLEngineItf_ engineTable() {
    auto t = defaults_SLEngineItf_();
    t.CreateAudioPlayer = createPlayer;
    t.CreateAudioRecorder = createRecorder;
    t.CreateOutputMix = [](SLEngineItf, SLObjectItf* out, SLuint32 count, const SLInterfaceID* ids,
                           const SLboolean* required) {
        if (!out || count > 32 || (count && (!ids || !required)))
            return SL_RESULT_PARAMETER_INVALID;
        Object* o = new (std::nothrow) Object(1);
        if (!o)
            return SL_RESULT_MEMORY_FAILURE;
        for (unsigned i = 0; i < count; i++) {
            void* ignored = nullptr;
            if (required[i] && (!ids || getInterface(reinterpret_cast<SLObjectItf>(&o->object),
                                                     ids[i], &ignored) != SL_RESULT_SUCCESS)) {
                delete o;
                return SL_RESULT_FEATURE_UNSUPPORTED;
            }
        }
        *out = reinterpret_cast<SLObjectItf>(&o->object);
        return SL_RESULT_SUCCESS;
    };
    return t;
}
#else
SLEngineItf_ engineTable() {
    auto t = defaults_SLEngineItf_();
    t.CreateAudioPlayer = createPlayer;
    t.CreateOutputMix = [](SLEngineItf, SLObjectItf* out, SLuint32 count, const SLInterfaceID* ids,
                           const SLboolean* required) {
        if (!out || count > 32 || (count && !required))
            return SL_RESULT_PARAMETER_INVALID;
        for (unsigned i = 0; i < count; i++)
            if (required[i] && (!ids || !same(ids[i], SL_IID_OUTPUTMIX)))
                return SL_RESULT_FEATURE_UNSUPPORTED;
        Object* o = new (std::nothrow) Object(1);
        if (!o)
            return SL_RESULT_MEMORY_FAILURE;
        *out = reinterpret_cast<SLObjectItf>(&o->object);
        return SL_RESULT_SUCCESS;
    };
    return t;
}
#endif
SLPlayItf_ playTable() {
    auto t = defaults_SLPlayItf_();
    t.SetMarkerPosition = [](SLPlayItf self, SLmillisecond position) {
        auto* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        o->marker = position;
        o->markerFired = false;
        return SL_RESULT_SUCCESS;
    };
    t.ClearMarkerPosition = [](SLPlayItf self) {
        auto* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        o->marker = SL_TIME_UNKNOWN;
        o->markerFired = false;
        return SL_RESULT_SUCCESS;
    };
    t.GetMarkerPosition = [](SLPlayItf self, SLmillisecond* position) {
        if (!position)
            return SL_RESULT_PARAMETER_INVALID;
        auto* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        *position = o->marker;
        return SL_RESULT_SUCCESS;
    };
    t.GetCallbackEventsMask = [](SLPlayItf self, SLuint32* flags) {
        if (!flags)
            return SL_RESULT_PARAMETER_INVALID;
        auto* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        *flags = o->eventMask;
        return SL_RESULT_SUCCESS;
    };
    t.SetPlayState = setPlay;
    t.GetPlayState = [](SLPlayItf self, SLuint32* state) {
        if (!state)
            return SL_RESULT_PARAMETER_INVALID;
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        *state = o->playState;
        return SL_RESULT_SUCCESS;
    };
    t.GetPosition = [](SLPlayItf self, SLmillisecond* position) {
        if (!position)
            return SL_RESULT_PARAMETER_INVALID;
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        *position = SLmillisecond(o->frames * 1000 / o->rate);
        return SL_RESULT_SUCCESS;
    };
    t.GetDuration = [](SLPlayItf, SLmillisecond* value) {
        if (!value)
            return SL_RESULT_PARAMETER_INVALID;
        *value = SL_TIME_UNKNOWN;
        return SL_RESULT_SUCCESS;
    };
    t.RegisterCallback = registerPlayCallback;
    t.SetCallbackEventsMask = [](SLPlayItf self, SLuint32 flags) {
        if (flags & ~(SL_PLAYEVENT_HEADATEND | SL_PLAYEVENT_HEADATMARKER))
            return SL_RESULT_FEATURE_UNSUPPORTED;
        auto* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        o->eventMask = flags;
        return SL_RESULT_SUCCESS;
    };
    return t;
}
SLAndroidSimpleBufferQueueItf_ queueTable() {
    auto t = defaults_SLAndroidSimpleBufferQueueItf_();
    t.Enqueue = enqueue;
    t.Clear = clear;
    t.GetState = [](SLAndroidSimpleBufferQueueItf self, SLAndroidSimpleBufferQueueState* state) {
        if (!state)
            return SL_RESULT_PARAMETER_INVALID;
        auto* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
#if defined(__APPLE__)
        state->count = (o->kind == 3) ? o->captureSlots.size() : o->buffers.size();
#else
        state->count = o->buffers.size();
#endif
        state->index = o->completed;
        return SL_RESULT_SUCCESS;
    };
    t.RegisterCallback = registerQueueCallback;
    return t;
}
SLVolumeItf_ volumeTable() {
    auto t = defaults_SLVolumeItf_();
    t.SetVolumeLevel = [](SLVolumeItf self, SLmillibel gain) {
        if (gain > 0 || gain < SL_MILLIBEL_MIN)
            return SL_RESULT_PARAMETER_INVALID;
        auto* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        o->gain = gain;
        return SL_RESULT_SUCCESS;
    };
    t.GetVolumeLevel = [](SLVolumeItf self, SLmillibel* gain) {
        if (!gain)
            return SL_RESULT_PARAMETER_INVALID;
        auto* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        *gain = o->gain;
        return SL_RESULT_SUCCESS;
    };
    t.GetMaxVolumeLevel = [](SLVolumeItf, SLmillibel* gain) {
        if (!gain)
            return SL_RESULT_PARAMETER_INVALID;
        *gain = 0;
        return SL_RESULT_SUCCESS;
    };
    t.SetMute = [](SLVolumeItf self, SLboolean mute) {
        auto* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        o->muted = mute;
        return SL_RESULT_SUCCESS;
    };
#if defined(__APPLE__)
    t.GetMute = [](SLVolumeItf self, SLboolean* mute) {
        if (!mute)
            return SL_RESULT_PARAMETER_INVALID;
        auto* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        *mute = o->muted ? SL_BOOLEAN_TRUE : SL_BOOLEAN_FALSE;
        return SL_RESULT_SUCCESS;
    };
#endif
    return t;
}
#if defined(__APPLE__)
SLAndroidConfigurationItf_ configTable() {
    auto t = defaults_SLAndroidConfigurationItf_();
    t.SetConfiguration = [](SLAndroidConfigurationItf self, const SLchar* key, const void* value,
                            SLuint32 size) {
        if (!key || !value || size != sizeof(SLuint32))
            return SL_RESULT_PARAMETER_INVALID;
        auto* o = owner(self);
        if (o->kind == 2 &&
            !strcmp(reinterpret_cast<const char*>(key),
                    reinterpret_cast<const char*>(SL_ANDROID_KEY_STREAM_TYPE)) &&
            *static_cast<const SLuint32*>(value) == SL_ANDROID_STREAM_MEDIA)
            return SL_RESULT_SUCCESS;
        if (o->kind == 3 && !strcmp(reinterpret_cast<const char*>(key),
                                    reinterpret_cast<const char*>(SL_ANDROID_KEY_RECORDING_PRESET)))
            return SL_RESULT_SUCCESS;
        return SL_RESULT_FEATURE_UNSUPPORTED;
    };
    return t;
}
SLRecordItf_ recordTable() {
    auto t = defaults_SLRecordItf_();
    t.SetRecordState = [](SLRecordItf self, SLuint32 state) {
        if (state < SL_RECORDSTATE_STOPPED || state > SL_RECORDSTATE_RECORDING)
            return SL_RESULT_PARAMETER_INVALID;
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        if (o->state != SL_OBJECT_STATE_REALIZED)
            return SL_RESULT_PRECONDITIONS_VIOLATED;
        if (state == SL_RECORDSTATE_RECORDING && o->recordState == SL_RECORDSTATE_STOPPED)
            o->recordLimitFired = false;
        o->recordState = state;
        o->changed.notify_all();
        return SL_RESULT_SUCCESS;
    };
    t.GetRecordState = [](SLRecordItf self, SLuint32* state) {
        if (!state)
            return SL_RESULT_PARAMETER_INVALID;
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        *state = o->recordState;
        return SL_RESULT_SUCCESS;
    };
    t.SetDurationLimit = [](SLRecordItf self, SLmillisecond msec) {
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        o->durationLimit = msec;
        o->recordLimitFired = false;
        return SL_RESULT_SUCCESS;
    };
    t.GetPosition = [](SLRecordItf self, SLmillisecond* position) {
        if (!position)
            return SL_RESULT_PARAMETER_INVALID;
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        *position = SLmillisecond(o->frames * 1000 / o->rate);
        return SL_RESULT_SUCCESS;
    };
    t.RegisterCallback = registerRecordCallback;
    t.SetCallbackEventsMask = [](SLRecordItf self, SLuint32 flags) {
        if (flags & ~(SL_RECORDEVENT_HEADATLIMIT | SL_RECORDEVENT_HEADATMARKER |
                      SL_RECORDEVENT_HEADATNEWPOS | SL_RECORDEVENT_HEADMOVING |
                      SL_RECORDEVENT_HEADSTALLED | SL_RECORDEVENT_BUFFER_FULL))
            return SL_RESULT_FEATURE_UNSUPPORTED;
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        o->recordEventMask = flags;
        return SL_RESULT_SUCCESS;
    };
    t.GetCallbackEventsMask = [](SLRecordItf self, SLuint32* flags) {
        if (!flags)
            return SL_RESULT_PARAMETER_INVALID;
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        *flags = o->recordEventMask;
        return SL_RESULT_SUCCESS;
    };
    t.SetMarkerPosition = [](SLRecordItf self, SLmillisecond position) {
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        o->recordMarker = position;
        o->recordMarkerFired = false;
        return SL_RESULT_SUCCESS;
    };
    t.ClearMarkerPosition = [](SLRecordItf self) {
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        o->recordMarker = SL_TIME_UNKNOWN;
        o->recordMarkerFired = false;
        return SL_RESULT_SUCCESS;
    };
    t.GetMarkerPosition = [](SLRecordItf self, SLmillisecond* position) {
        if (!position)
            return SL_RESULT_PARAMETER_INVALID;
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        *position = o->recordMarker;
        return SL_RESULT_SUCCESS;
    };
    t.SetPositionUpdatePeriod = [](SLRecordItf self, SLmillisecond msec) {
        if (msec == 0)
            return SL_RESULT_PARAMETER_INVALID;
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        o->recordUpdatePeriod = msec;
        return SL_RESULT_SUCCESS;
    };
    t.GetPositionUpdatePeriod = [](SLRecordItf self, SLmillisecond* msec) {
        if (!msec)
            return SL_RESULT_PARAMETER_INVALID;
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        *msec = o->recordUpdatePeriod;
        return SL_RESULT_SUCCESS;
    };
    return t;
}
SLBassBoostItf_ bassBoostTable() {
    auto t = defaults_SLBassBoostItf_();
    t.SetEnabled = [](SLBassBoostItf self, SLboolean enabled) {
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        o->bassBoostEnabled = (enabled != SL_BOOLEAN_FALSE);
        return SL_RESULT_SUCCESS;
    };
    t.IsEnabled = [](SLBassBoostItf self, SLboolean* enabled) {
        if (!enabled)
            return SL_RESULT_PARAMETER_INVALID;
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        *enabled = o->bassBoostEnabled ? SL_BOOLEAN_TRUE : SL_BOOLEAN_FALSE;
        return SL_RESULT_SUCCESS;
    };
    t.SetStrength = [](SLBassBoostItf self, SLpermille strength) {
        if (strength < 0 || strength > 1000)
            return SL_RESULT_PARAMETER_INVALID;
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        o->bassBoostStrength = strength;
        return SL_RESULT_SUCCESS;
    };
    t.GetRoundedStrength = [](SLBassBoostItf self, SLpermille* strength) {
        if (!strength)
            return SL_RESULT_PARAMETER_INVALID;
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        *strength = o->bassBoostStrength;
        return SL_RESULT_SUCCESS;
    };
    t.IsStrengthSupported = [](SLBassBoostItf, SLboolean* supported) {
        if (!supported)
            return SL_RESULT_PARAMETER_INVALID;
        *supported = SL_BOOLEAN_TRUE;
        return SL_RESULT_SUCCESS;
    };
    return t;
}
SLEnvironmentalReverbItf_ reverbTable() {
    auto t = defaults_SLEnvironmentalReverbItf_();
    t.SetRoomLevel = [](SLEnvironmentalReverbItf self, SLmillibel room) {
        if (room > 0)
            return SL_RESULT_PARAMETER_INVALID;
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        o->reverbSettings.roomLevel = room;
        return SL_RESULT_SUCCESS;
    };
    t.GetRoomLevel = [](SLEnvironmentalReverbItf self, SLmillibel* room) {
        if (!room)
            return SL_RESULT_PARAMETER_INVALID;
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        *room = o->reverbSettings.roomLevel;
        return SL_RESULT_SUCCESS;
    };
    t.SetRoomHFLevel = [](SLEnvironmentalReverbItf self, SLmillibel roomHF) {
        if (roomHF > 0)
            return SL_RESULT_PARAMETER_INVALID;
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        o->reverbSettings.roomHFLevel = roomHF;
        return SL_RESULT_SUCCESS;
    };
    t.GetRoomHFLevel = [](SLEnvironmentalReverbItf self, SLmillibel* roomHF) {
        if (!roomHF)
            return SL_RESULT_PARAMETER_INVALID;
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        *roomHF = o->reverbSettings.roomHFLevel;
        return SL_RESULT_SUCCESS;
    };
    t.SetDecayTime = [](SLEnvironmentalReverbItf self, SLmillisecond decayTime) {
        if (decayTime < 100 || decayTime > 20000)
            return SL_RESULT_PARAMETER_INVALID;
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        o->reverbSettings.decayTime = decayTime;
        return SL_RESULT_SUCCESS;
    };
    t.GetDecayTime = [](SLEnvironmentalReverbItf self, SLmillisecond* decayTime) {
        if (!decayTime)
            return SL_RESULT_PARAMETER_INVALID;
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        *decayTime = o->reverbSettings.decayTime;
        return SL_RESULT_SUCCESS;
    };
    t.SetDecayHFRatio = [](SLEnvironmentalReverbItf self, SLpermille ratio) {
        if (ratio < 100 || ratio > 2000)
            return SL_RESULT_PARAMETER_INVALID;
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        o->reverbSettings.decayHFRatio = ratio;
        return SL_RESULT_SUCCESS;
    };
    t.GetDecayHFRatio = [](SLEnvironmentalReverbItf self, SLpermille* ratio) {
        if (!ratio)
            return SL_RESULT_PARAMETER_INVALID;
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        *ratio = o->reverbSettings.decayHFRatio;
        return SL_RESULT_SUCCESS;
    };
    t.SetReflectionsLevel = [](SLEnvironmentalReverbItf self, SLmillibel level) {
        if (level > 1000)
            return SL_RESULT_PARAMETER_INVALID;
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        o->reverbSettings.reflectionsLevel = level;
        return SL_RESULT_SUCCESS;
    };
    t.GetReflectionsLevel = [](SLEnvironmentalReverbItf self, SLmillibel* level) {
        if (!level)
            return SL_RESULT_PARAMETER_INVALID;
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        *level = o->reverbSettings.reflectionsLevel;
        return SL_RESULT_SUCCESS;
    };
    t.SetReflectionsDelay = [](SLEnvironmentalReverbItf self, SLmillisecond delay) {
        if (delay > 300)
            return SL_RESULT_PARAMETER_INVALID;
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        o->reverbSettings.reflectionsDelay = delay;
        return SL_RESULT_SUCCESS;
    };
    t.GetReflectionsDelay = [](SLEnvironmentalReverbItf self, SLmillisecond* delay) {
        if (!delay)
            return SL_RESULT_PARAMETER_INVALID;
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        *delay = o->reverbSettings.reflectionsDelay;
        return SL_RESULT_SUCCESS;
    };
    t.SetReverbLevel = [](SLEnvironmentalReverbItf self, SLmillibel level) {
        if (level > 2000)
            return SL_RESULT_PARAMETER_INVALID;
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        o->reverbSettings.reverbLevel = level;
        return SL_RESULT_SUCCESS;
    };
    t.GetReverbLevel = [](SLEnvironmentalReverbItf self, SLmillibel* level) {
        if (!level)
            return SL_RESULT_PARAMETER_INVALID;
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        *level = o->reverbSettings.reverbLevel;
        return SL_RESULT_SUCCESS;
    };
    t.SetReverbDelay = [](SLEnvironmentalReverbItf self, SLmillisecond delay) {
        if (delay > 100)
            return SL_RESULT_PARAMETER_INVALID;
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        o->reverbSettings.reverbDelay = delay;
        return SL_RESULT_SUCCESS;
    };
    t.GetReverbDelay = [](SLEnvironmentalReverbItf self, SLmillisecond* delay) {
        if (!delay)
            return SL_RESULT_PARAMETER_INVALID;
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        *delay = o->reverbSettings.reverbDelay;
        return SL_RESULT_SUCCESS;
    };
    t.SetDiffusion = [](SLEnvironmentalReverbItf self, SLpermille diffusion) {
        if (diffusion < 0 || diffusion > 1000)
            return SL_RESULT_PARAMETER_INVALID;
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        o->reverbSettings.diffusion = diffusion;
        return SL_RESULT_SUCCESS;
    };
    t.GetDiffusion = [](SLEnvironmentalReverbItf self, SLpermille* diffusion) {
        if (!diffusion)
            return SL_RESULT_PARAMETER_INVALID;
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        *diffusion = o->reverbSettings.diffusion;
        return SL_RESULT_SUCCESS;
    };
    t.SetDensity = [](SLEnvironmentalReverbItf self, SLpermille density) {
        if (density < 0 || density > 1000)
            return SL_RESULT_PARAMETER_INVALID;
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        o->reverbSettings.density = density;
        return SL_RESULT_SUCCESS;
    };
    t.GetDensity = [](SLEnvironmentalReverbItf self, SLpermille* density) {
        if (!density)
            return SL_RESULT_PARAMETER_INVALID;
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        *density = o->reverbSettings.density;
        return SL_RESULT_SUCCESS;
    };
    t.SetEnvironmentalReverbProperties = [](SLEnvironmentalReverbItf self,
                                            const SLEnvironmentalReverbSettings* props) {
        if (!props || props->roomLevel > 0 || props->roomHFLevel > 0 || props->decayTime < 100 ||
            props->decayTime > 20000 || props->decayHFRatio < 100 || props->decayHFRatio > 2000 ||
            props->reflectionsLevel > 1000 || props->reflectionsDelay > 300 ||
            props->reverbLevel > 2000 || props->reverbDelay > 100 || props->diffusion < 0 ||
            props->diffusion > 1000 || props->density < 0 || props->density > 1000)
            return SL_RESULT_PARAMETER_INVALID;
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        o->reverbSettings = *props;
        return SL_RESULT_SUCCESS;
    };
    t.GetEnvironmentalReverbProperties = [](SLEnvironmentalReverbItf self,
                                            SLEnvironmentalReverbSettings* props) {
        if (!props)
            return SL_RESULT_PARAMETER_INVALID;
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        *props = o->reverbSettings;
        return SL_RESULT_SUCCESS;
    };
    return t;
}
SLEffectSendItf_ effectSendTable() {
    auto t = defaults_SLEffectSendItf_();
    t.EnableEffectSend = [](SLEffectSendItf self, const void* auxEffect, SLboolean enable,
                            SLmillibel initialLevel) {
        if (!auxEffect || initialLevel > 0)
            return SL_RESULT_PARAMETER_INVALID;
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        for (auto& entry : o->auxSends) {
            if (entry.auxEffect == auxEffect) {
                entry.enabled = (enable != SL_BOOLEAN_FALSE);
                entry.sendLevel = initialLevel;
                return SL_RESULT_SUCCESS;
            }
        }
        if (o->auxSends.size() >= 8)
            return SL_RESULT_RESOURCE_ERROR;
        o->auxSends.push_back(AuxSendState{auxEffect, enable != SL_BOOLEAN_FALSE, initialLevel});
        return SL_RESULT_SUCCESS;
    };
    t.IsEnabled = [](SLEffectSendItf self, const void* auxEffect, SLboolean* enabled) {
        if (!auxEffect || !enabled)
            return SL_RESULT_PARAMETER_INVALID;
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        *enabled = SL_BOOLEAN_FALSE;
        for (const auto& entry : o->auxSends) {
            if (entry.auxEffect == auxEffect) {
                *enabled = entry.enabled ? SL_BOOLEAN_TRUE : SL_BOOLEAN_FALSE;
                break;
            }
        }
        return SL_RESULT_SUCCESS;
    };
    t.SetDirectLevel = [](SLEffectSendItf self, SLmillibel directLevel) {
        if (directLevel > 0)
            return SL_RESULT_PARAMETER_INVALID;
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        o->directLevel = directLevel;
        return SL_RESULT_SUCCESS;
    };
    t.GetDirectLevel = [](SLEffectSendItf self, SLmillibel* directLevel) {
        if (!directLevel)
            return SL_RESULT_PARAMETER_INVALID;
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        *directLevel = o->directLevel;
        return SL_RESULT_SUCCESS;
    };
    t.SetSendLevel = [](SLEffectSendItf self, const void* auxEffect, SLmillibel sendLevel) {
        if (!auxEffect || sendLevel > 0)
            return SL_RESULT_PARAMETER_INVALID;
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        for (auto& entry : o->auxSends) {
            if (entry.auxEffect == auxEffect) {
                entry.sendLevel = sendLevel;
                return SL_RESULT_SUCCESS;
            }
        }
        return SL_RESULT_PRECONDITIONS_VIOLATED;
    };
    t.GetSendLevel = [](SLEffectSendItf self, const void* auxEffect, SLmillibel* sendLevel) {
        if (!auxEffect || !sendLevel)
            return SL_RESULT_PARAMETER_INVALID;
        Object* o = owner(self);
        std::lock_guard<std::mutex> lock(o->mutex);
        for (const auto& entry : o->auxSends) {
            if (entry.auxEffect == auxEffect) {
                *sendLevel = entry.sendLevel;
                return SL_RESULT_SUCCESS;
            }
        }
        return SL_RESULT_PRECONDITIONS_VIOLATED;
    };
    return t;
}
#else
SLAndroidConfigurationItf_ configTable() {
    auto t = defaults_SLAndroidConfigurationItf_();
    t.SetConfiguration = [](SLAndroidConfigurationItf, const SLchar* key, const void* value,
                            SLuint32 size) {
        if (!key || !value || size != sizeof(SLuint32))
            return SL_RESULT_PARAMETER_INVALID;
        if (!strcmp(reinterpret_cast<const char*>(key),
                    reinterpret_cast<const char*>(SL_ANDROID_KEY_STREAM_TYPE)) &&
            *static_cast<const SLuint32*>(value) == SL_ANDROID_STREAM_MEDIA)
            return SL_RESULT_SUCCESS;
        return SL_RESULT_FEATURE_UNSUPPORTED;
    };
    return t;
}
#endif
Object::Object(int type) : kind(type) {
    static const SLOutputMixItf_ mt = {unsupported(SLOutputMixItf_{}.GetDestinationOutputDeviceIDs),
                                       unsupported(SLOutputMixItf_{}.RegisterDeviceChangeCallback),
                                       unsupported(SLOutputMixItf_{}.ReRoute)};
    mix = {&mt, this};
    static const auto ot = guest_table(objectTable());
    static const auto et = guest_table(engineTable());
    static const auto pt = guest_table(playTable());
    static const auto vt = guest_table(volumeTable());
    static const auto qt = guest_table(queueTable());
    static const auto ct = guest_table(configTable());
#if defined(__APPLE__)
    static const auto rt = guest_table(recordTable());
    static const auto bt = guest_table(bassBoostTable());
    static const auto rvt = guest_table(reverbTable());
    static const auto est = guest_table(effectSendTable());
#endif
    object = {&ot, this};
    engine = {&et, this};
    play = {&pt, this};
    volume = {&vt, this};
    queue = {&qt, this};
    config = {&ct, this};
#if defined(__APPLE__)
    record = {&rt, this};
    bassBoost = {&bt, this};
    reverb = {&rvt, this};
    effectSend = {&est, this};
#endif
#if defined(SHIRAZ_OPENSL_GUEST)
    shiraz_opensl_track(this, true);
#endif
}
} // namespace
extern "C" SLresult slCreateEngine(SLObjectItf* out, SLuint32 options, const SLEngineOption* values,
                                   SLuint32 count, const SLInterfaceID*,
                                   const SLboolean* required) {
    if (!out || options > 16 || count > 32 || (options && !values) || (count && !required))
        return SL_RESULT_PARAMETER_INVALID;
    for (unsigned i = 0; i < options; i++)
        if (values[i].feature != SL_ENGINEOPTION_THREADSAFE)
            return SL_RESULT_FEATURE_UNSUPPORTED;
    for (unsigned i = 0; i < count; i++)
        if (required[i])
            return SL_RESULT_FEATURE_UNSUPPORTED;
    auto* o = new (std::nothrow) Object(0);
    if (!o)
        return SL_RESULT_MEMORY_FAILURE;
    *out = reinterpret_cast<SLObjectItf>(&o->object);
    return SL_RESULT_SUCCESS;
}

extern "C" SLresult slQueryNumSupportedEngineInterfaces(SLuint32* pNumSupportedInterfaces) {
    if (!pNumSupportedInterfaces)
        return SL_RESULT_PARAMETER_INVALID;
    *pNumSupportedInterfaces = 1;
    return SL_RESULT_SUCCESS;
}

extern "C" SLresult slQuerySupportedEngineInterfaces(SLuint32 index, SLInterfaceID* pInterfaceId) {
    if (!pInterfaceId || index != 0)
        return SL_RESULT_PARAMETER_INVALID;
    *pInterfaceId = SL_IID_ENGINE;
    return SL_RESULT_SUCCESS;
}

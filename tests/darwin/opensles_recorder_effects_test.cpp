// SPDX-License-Identifier: GPL-3.0-only
// Verifies macOS OpenSL ES SLRecordItf capture, SLBassBoostItf,
// SLEnvironmentalReverbItf, SLEffectSendItf, and SLVolumeItf::GetMute.

#include <SLES/OpenSLES_Android.h>
#include <atomic>
#include <chrono>
#include <cstdlib>
#include <cstring>
#include <iostream>
#include <stdexcept>
#include <string>
#include <thread>
#include <vector>

namespace {

void check(SLresult res, const char* what) {
    if (res != SL_RESULT_SUCCESS) {
        throw std::runtime_error(std::string(what) + " (SLresult=" + std::to_string(res) + ")");
    }
}

void require(bool cond, const char* msg) {
    if (!cond)
        throw std::runtime_error(msg);
}

struct RecContext {
    std::atomic<unsigned> queueCallbacks{0};
    std::atomic<unsigned> markerEvents{0};
    std::atomic<unsigned> limitEvents{0};
};

void onRecordQueue(SLAndroidSimpleBufferQueueItf, void* ctx) {
    auto* r = static_cast<RecContext*>(ctx);
    ++r->queueCallbacks;
}

void onRecordEvent(SLRecordItf, void* ctx, SLuint32 event) {
    auto* r = static_cast<RecContext*>(ctx);
    if (event & SL_RECORDEVENT_HEADATMARKER)
        ++r->markerEvents;
    if (event & SL_RECORDEVENT_HEADATLIMIT)
        ++r->limitEvents;
}

} // namespace

int main() {
    try {
        setenv("SHIRAZ_AUDIO_BACKEND", "null", 1);

        SLObjectItf engineObj = nullptr;
        SLEngineItf engine = nullptr;
        check(slCreateEngine(&engineObj, 0, nullptr, 0, nullptr, nullptr), "slCreateEngine");
        check((*engineObj)->Realize(engineObj, SL_BOOLEAN_FALSE), "engine Realize");
        check((*engineObj)->GetInterface(engineObj, SL_IID_ENGINE, &engine), "engine GetInterface");

        // 1. OutputMix with BassBoost and EnvironmentalReverb interfaces.
        SLObjectItf mixObj = nullptr;
        SLInterfaceID mixIfs[] = {SL_IID_OUTPUTMIX, SL_IID_BASSBOOST, SL_IID_ENVIRONMENTALREVERB};
        SLboolean mixReq[] = {SL_BOOLEAN_TRUE, SL_BOOLEAN_TRUE, SL_BOOLEAN_TRUE};
        check((*engine)->CreateOutputMix(engine, &mixObj, 3, mixIfs, mixReq), "CreateOutputMix");
        check((*mixObj)->Realize(mixObj, SL_BOOLEAN_FALSE), "mix Realize");

        SLBassBoostItf bass = nullptr;
        check((*mixObj)->GetInterface(mixObj, SL_IID_BASSBOOST, &bass), "GetInterface BassBoost");
        SLboolean supported = SL_BOOLEAN_FALSE;
        check((*bass)->IsStrengthSupported(bass, &supported), "BassBoost IsStrengthSupported");
        require(supported == SL_BOOLEAN_TRUE, "BassBoost strength should be supported");
        check((*bass)->SetEnabled(bass, SL_BOOLEAN_TRUE), "BassBoost SetEnabled");
        SLboolean enabled = SL_BOOLEAN_FALSE;
        check((*bass)->IsEnabled(bass, &enabled), "BassBoost IsEnabled");
        require(enabled == SL_BOOLEAN_TRUE, "BassBoost should be enabled");
        require((*bass)->SetStrength(bass, 1001) == SL_RESULT_PARAMETER_INVALID,
                "BassBoost must reject strength > 1000");
        check((*bass)->SetStrength(bass, 640), "BassBoost SetStrength");
        SLpermille strength = 0;
        check((*bass)->GetRoundedStrength(bass, &strength), "BassBoost GetRoundedStrength");
        require(strength == 640, "BassBoost strength mismatch");

        SLEnvironmentalReverbItf reverb = nullptr;
        check((*mixObj)->GetInterface(mixObj, SL_IID_ENVIRONMENTALREVERB, &reverb),
              "GetInterface EnvironmentalReverb");
        check((*reverb)->SetRoomLevel(reverb, -500), "Reverb SetRoomLevel");
        check((*reverb)->SetDecayTime(reverb, 2200), "Reverb SetDecayTime");
        check((*reverb)->SetDiffusion(reverb, 750), "Reverb SetDiffusion");
        check((*reverb)->SetDensity(reverb, 850), "Reverb SetDensity");
        SLEnvironmentalReverbSettings props{};
        check((*reverb)->GetEnvironmentalReverbProperties(reverb, &props), "Reverb GetProperties");
        require(props.roomLevel == -500 && props.decayTime == 2200 && props.diffusion == 750 &&
                    props.density == 850,
                "Reverb properties mismatch");
        props.roomHFLevel = -250;
        check((*reverb)->SetEnvironmentalReverbProperties(reverb, &props), "Reverb SetProperties");
        SLmillibel hf = 0;
        check((*reverb)->GetRoomHFLevel(reverb, &hf), "Reverb GetRoomHFLevel");
        require(hf == -250, "Reverb roomHFLevel mismatch");

        // 2. AudioPlayer with SLEffectSendItf and SLVolumeItf::GetMute.
        SLDataLocator_AndroidSimpleBufferQueue playerLoc{SL_DATALOCATOR_ANDROIDSIMPLEBUFFERQUEUE,
                                                         2};
        SLDataFormat_PCM format{SL_DATAFORMAT_PCM,           1,
                                SL_SAMPLINGRATE_48,          SL_PCMSAMPLEFORMAT_FIXED_16,
                                SL_PCMSAMPLEFORMAT_FIXED_16, SL_SPEAKER_FRONT_CENTER,
                                SL_BYTEORDER_LITTLEENDIAN};
        SLDataSource playerSrc{&playerLoc, &format};
        SLDataLocator_OutputMix mixLoc{SL_DATALOCATOR_OUTPUTMIX, mixObj};
        SLDataSink playerSink{&mixLoc, nullptr};
        SLInterfaceID pIfs[] = {SL_IID_ANDROIDSIMPLEBUFFERQUEUE, SL_IID_VOLUME, SL_IID_EFFECTSEND};
        SLboolean pReq[] = {SL_BOOLEAN_TRUE, SL_BOOLEAN_TRUE, SL_BOOLEAN_TRUE};
        SLObjectItf playerObj = nullptr;
        check((*engine)->CreateAudioPlayer(engine, &playerObj, &playerSrc, &playerSink, 3, pIfs,
                                           pReq),
              "CreateAudioPlayer");
        SLVolumeItf vol = nullptr;
        check((*playerObj)->GetInterface(playerObj, SL_IID_VOLUME, &vol), "GetInterface Volume");
        check((*vol)->SetMute(vol, SL_BOOLEAN_TRUE), "SetMute true");
        SLboolean muted = SL_BOOLEAN_FALSE;
        check((*vol)->GetMute(vol, &muted), "GetMute");
        require(muted == SL_BOOLEAN_TRUE, "GetMute should reflect SetMute");

        SLEffectSendItf effectSend = nullptr;
        check((*playerObj)->GetInterface(playerObj, SL_IID_EFFECTSEND, &effectSend),
              "GetInterface EffectSend");
        require((*effectSend)->EnableEffectSend(effectSend, nullptr, SL_BOOLEAN_TRUE, 0) ==
                    SL_RESULT_PARAMETER_INVALID,
                "EffectSend must reject null auxEffect");
        check((*effectSend)->EnableEffectSend(effectSend, reverb, SL_BOOLEAN_TRUE, -400),
              "EnableEffectSend");
        SLboolean auxEnabled = SL_BOOLEAN_FALSE;
        check((*effectSend)->IsEnabled(effectSend, reverb, &auxEnabled), "EffectSend IsEnabled");
        require(auxEnabled == SL_BOOLEAN_TRUE, "EffectSend should be enabled");
        SLmillibel sendLvl = 0;
        check((*effectSend)->GetSendLevel(effectSend, reverb, &sendLvl), "EffectSend GetSendLevel");
        require(sendLvl == -400, "EffectSend initialLevel mismatch");
        check((*effectSend)->SetDirectLevel(effectSend, -300), "SetDirectLevel");
        SLmillibel directLvl = 0;
        check((*effectSend)->GetDirectLevel(effectSend, &directLvl), "GetDirectLevel");
        require(directLvl == -300, "GetDirectLevel mismatch");

        // 3. AudioRecorder with SLRecordItf + SLAndroidConfigurationItf + buffer queue capture.
        SLDataLocator_IODevice mic{SL_DATALOCATOR_IODEVICE, SL_IODEVICE_AUDIOINPUT,
                                   SL_DEFAULTDEVICEID_AUDIOINPUT, nullptr};
        SLDataSource recSrc{&mic, nullptr};
        SLDataLocator_AndroidSimpleBufferQueue recLoc{SL_DATALOCATOR_ANDROIDSIMPLEBUFFERQUEUE, 4};
        SLDataSink recSink{&recLoc, &format};
        SLInterfaceID rIfs[] = {SL_IID_ANDROIDSIMPLEBUFFERQUEUE, SL_IID_RECORD,
                                SL_IID_ANDROIDCONFIGURATION};
        SLboolean rReq[] = {SL_BOOLEAN_TRUE, SL_BOOLEAN_TRUE, SL_BOOLEAN_TRUE};
        SLObjectItf recObj = nullptr;
        check((*engine)->CreateAudioRecorder(engine, &recObj, &recSrc, &recSink, 3, rIfs, rReq),
              "CreateAudioRecorder");
        check((*recObj)->Realize(recObj, SL_BOOLEAN_FALSE), "recorder Realize");

        SLAndroidConfigurationItf recCfg = nullptr;
        check((*recObj)->GetInterface(recObj, SL_IID_ANDROIDCONFIGURATION, &recCfg),
              "GetInterface recorder AndroidConfiguration");
        SLuint32 preset = SL_ANDROID_RECORDING_PRESET_GENERIC;
        check((*recCfg)->SetConfiguration(recCfg, SL_ANDROID_KEY_RECORDING_PRESET, &preset,
                                          sizeof(preset)),
              "SetConfiguration recording preset");

        SLRecordItf rec = nullptr;
        SLAndroidSimpleBufferQueueItf recQueue = nullptr;
        check((*recObj)->GetInterface(recObj, SL_IID_RECORD, &rec), "GetInterface Record");
        check((*recObj)->GetInterface(recObj, SL_IID_ANDROIDSIMPLEBUFFERQUEUE, &recQueue),
              "GetInterface recorder BufferQueue");

        RecContext rctx;
        check((*recQueue)->RegisterCallback(recQueue, onRecordQueue, &rctx),
              "recorder RegisterCallback");
        check((*rec)->RegisterCallback(rec, onRecordEvent, &rctx), "record RegisterCallback");
        check((*rec)->SetCallbackEventsMask(rec, SL_RECORDEVENT_HEADATMARKER |
                                                     SL_RECORDEVENT_HEADATLIMIT),
              "record SetCallbackEventsMask");
        check((*rec)->SetMarkerPosition(rec, 15), "record SetMarkerPosition");
        check((*rec)->SetDurationLimit(rec, 35), "record SetDurationLimit");

        // Enqueue four 10 ms mono PCM16 buffers filled with sentinel pattern; null capture zeroes
        // them.
        std::vector<int16_t> b0(480, 0x1234), b1(480, 0x1234), b2(480, 0x1234), b3(480, 0x1234);
        check((*recQueue)->Enqueue(recQueue, b0.data(), static_cast<SLuint32>(b0.size() * 2)),
              "recorder Enqueue 0");
        check((*recQueue)->Enqueue(recQueue, b1.data(), static_cast<SLuint32>(b1.size() * 2)),
              "recorder Enqueue 1");
        check((*recQueue)->Enqueue(recQueue, b2.data(), static_cast<SLuint32>(b2.size() * 2)),
              "recorder Enqueue 2");
        check((*recQueue)->Enqueue(recQueue, b3.data(), static_cast<SLuint32>(b3.size() * 2)),
              "recorder Enqueue 3");

        check((*rec)->SetRecordState(rec, SL_RECORDSTATE_RECORDING), "SetRecordState RECORDING");
        for (int waitMs = 0; waitMs < 1000 && rctx.limitEvents.load() == 0; waitMs += 10)
            std::this_thread::sleep_for(std::chrono::milliseconds(10));

        SLuint32 recState = 0;
        check((*rec)->GetRecordState(rec, &recState), "GetRecordState");
        SLmillisecond posMs = 0;
        check((*rec)->GetPosition(rec, &posMs), "record GetPosition");
        require(rctx.queueCallbacks.load() >= 4, "expected >= 4 capture queue callbacks");
        require(rctx.markerEvents.load() == 1, "expected 1 HEADATMARKER record event");
        require(rctx.limitEvents.load() == 1, "expected 1 HEADATLIMIT record event");
        require(recState == SL_RECORDSTATE_STOPPED, "duration limit must stop recorder cleanly");
        require(posMs >= 35, "expected recorded position >= 35 ms");
        require(b0[0] == 0 && b3[479] == 0, "null capture must zero caller buffer");

        (*recObj)->Destroy(recObj);
        (*playerObj)->Destroy(playerObj);
        (*mixObj)->Destroy(mixObj);
        (*engineObj)->Destroy(engineObj);

        std::cout << "MACOS_OPENSLES_RECORDER_EFFECTS_PASS callbacks=" << rctx.queueCallbacks.load()
                  << " pos_ms=" << posMs << "\n";
        return 0;
    } catch (const std::exception& ex) {
        std::cerr << "FAIL: " << ex.what() << "\n";
        return 1;
    }
}

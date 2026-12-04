// SPDX-License-Identifier: GPL-3.0-only
#include "shiraz/darwin/guest/opensles.hpp"
#include <SLES/OpenSLES_Android.h>
#include <iostream>
#include <stdexcept>
using namespace shiraz::guest;
static void check(bool value, const char* message) {
    if (!value)
        throw std::runtime_error(message);
}
static Argument arg(uint64_t value) {
    return Argument::integer(value, ArgumentType::Int64);
}
template <class T> static Argument ptr(T value) {
    return arg(reinterpret_cast<uintptr_t>(value));
}
static uint64_t call(void* fn, std::vector<Argument> arguments) {
    return invoke(fn, arguments).result_integers[0];
}
int main() {
    try {
        std::function<void()> shutdown;
        auto provider = opensles_provider([](const void*) { return false; }, shutdown);
        void* create = nullptr;
        for (const auto& entry : provider.exports)
            if (entry.name == "slCreateEngine")
                create = reinterpret_cast<void*>(entry.address);
        SLObjectItf engine = nullptr;
        check(call(create, {ptr(&engine), arg(0), arg(0), arg(0), arg(0), arg(0)}) ==
                      SL_RESULT_SUCCESS &&
                  engine,
              "create real OpenSL engine");
        check(call(reinterpret_cast<void*>((*engine)->Realize), {ptr(engine), arg(0)}) ==
                  SL_RESULT_SUCCESS,
              "typed engine realize");
        SLEngineItf api = nullptr;
        check(call(reinterpret_cast<void*>((*engine)->GetInterface),
                   {ptr(engine), ptr(SL_IID_ENGINE), ptr(&api)}) == SL_RESULT_SUCCESS &&
                  api,
              "typed engine interface");
#if defined(__APPLE__)
        SLInterfaceID mixIfs[] = {SL_IID_OUTPUTMIX, SL_IID_BASSBOOST, SL_IID_ENVIRONMENTALREVERB};
        SLboolean mixReq[] = {SL_BOOLEAN_TRUE, SL_BOOLEAN_TRUE, SL_BOOLEAN_TRUE};
        SLObjectItf mix = nullptr;
        check(call(reinterpret_cast<void*>((*api)->CreateOutputMix),
                   {ptr(api), ptr(&mix), arg(3), ptr(mixIfs), ptr(mixReq)}) == SL_RESULT_SUCCESS &&
                  mix,
              "typed output mix");
        check(call(reinterpret_cast<void*>((*mix)->Realize), {ptr(mix), arg(0)}) ==
                  SL_RESULT_SUCCESS,
              "typed mix realize");
        SLBassBoostItf bassBoost = nullptr;
        check(call(reinterpret_cast<void*>((*mix)->GetInterface),
                   {ptr(mix), ptr(SL_IID_BASSBOOST), ptr(&bassBoost)}) == SL_RESULT_SUCCESS &&
                  bassBoost,
              "typed bass boost interface");
        check(call(reinterpret_cast<void*>((*bassBoost)->SetEnabled),
                   {ptr(bassBoost), arg(SL_BOOLEAN_TRUE)}) == SL_RESULT_SUCCESS &&
                  call(reinterpret_cast<void*>((*bassBoost)->SetStrength),
                       {ptr(bassBoost), arg(750)}) == SL_RESULT_SUCCESS,
              "typed bass boost controls");
        SLpermille strength = 0;
        check(call(reinterpret_cast<void*>((*bassBoost)->GetRoundedStrength),
                   {ptr(bassBoost), ptr(&strength)}) == SL_RESULT_SUCCESS &&
                  strength == 750,
              "typed bass boost strength readback");

        SLEnvironmentalReverbItf reverb = nullptr;
        check(call(reinterpret_cast<void*>((*mix)->GetInterface),
                   {ptr(mix), ptr(SL_IID_ENVIRONMENTALREVERB), ptr(&reverb)}) ==
                      SL_RESULT_SUCCESS &&
                  reverb,
              "typed reverb interface");
        check(call(reinterpret_cast<void*>((*reverb)->SetDecayTime), {ptr(reverb), arg(2500)}) ==
                  SL_RESULT_SUCCESS,
              "typed reverb decay setter");
        SLmillisecond decay = 0;
        check(call(reinterpret_cast<void*>((*reverb)->GetDecayTime), {ptr(reverb), ptr(&decay)}) ==
                      SL_RESULT_SUCCESS &&
                  decay == 2500,
              "typed reverb decay getter");

        SLDataLocator_AndroidSimpleBufferQueue queue{SL_DATALOCATOR_ANDROIDSIMPLEBUFFERQUEUE, 2};
        SLDataFormat_PCM pcm{
            SL_DATAFORMAT_PCM,           2,
            SL_SAMPLINGRATE_48,          SL_PCMSAMPLEFORMAT_FIXED_16,
            SL_PCMSAMPLEFORMAT_FIXED_16, SL_SPEAKER_FRONT_LEFT | SL_SPEAKER_FRONT_RIGHT,
            SL_BYTEORDER_LITTLEENDIAN};
        SLDataSource source{&queue, &pcm};
        SLDataLocator_OutputMix destination{SL_DATALOCATOR_OUTPUTMIX, mix};
        SLDataSink sink{&destination, nullptr};
        SLInterfaceID playerIfs[] = {SL_IID_ANDROIDSIMPLEBUFFERQUEUE, SL_IID_EFFECTSEND};
        SLboolean playerReq[] = {SL_BOOLEAN_TRUE, SL_BOOLEAN_TRUE};
        SLObjectItf player = nullptr;
        check(call(reinterpret_cast<void*>((*api)->CreateAudioPlayer),
                   {ptr(api), ptr(&player), ptr(&source), ptr(&sink), arg(2), ptr(playerIfs),
                    ptr(playerReq)}) == SL_RESULT_SUCCESS &&
                  player,
              "typed PCM player creation");
        SLEffectSendItf effectSend = nullptr;
        check(call(reinterpret_cast<void*>((*player)->GetInterface),
                   {ptr(player), ptr(SL_IID_EFFECTSEND), ptr(&effectSend)}) == SL_RESULT_SUCCESS &&
                  effectSend,
              "typed effect send interface");
        check(call(reinterpret_cast<void*>((*effectSend)->EnableEffectSend),
                   {ptr(effectSend), ptr(reverb), arg(SL_BOOLEAN_TRUE),
                    arg(static_cast<uint64_t>(int64_t(-200)))}) == SL_RESULT_SUCCESS,
              "typed enable effect send");
        SLAndroidSimpleBufferQueueItf buffers = nullptr;
        check(call(reinterpret_cast<void*>((*player)->GetInterface),
                   {ptr(player), ptr(SL_IID_ANDROIDSIMPLEBUFFERQUEUE), ptr(&buffers)}) ==
                      SL_RESULT_SUCCESS &&
                  buffers,
              "typed buffer interface");
        int16_t silence[96]{};
        check(call(reinterpret_cast<void*>((*buffers)->Enqueue),
                   {ptr(buffers), ptr(silence), arg(sizeof(silence))}) == SL_RESULT_SUCCESS,
              "owned PCM enqueue");
        SLAndroidSimpleBufferQueueState state{};
        check(call(reinterpret_cast<void*>((*buffers)->GetState), {ptr(buffers), ptr(&state)}) ==
                      SL_RESULT_SUCCESS &&
                  state.count == 1,
              "actual queue count");
        check(call(reinterpret_cast<void*>((*buffers)->RegisterCallback),
                   {ptr(buffers), arg(0x1234), arg(0)}) == SL_RESULT_PARAMETER_INVALID,
              "unproven guest callback rejected");

        SLDataLocator_IODevice mic{SL_DATALOCATOR_IODEVICE, SL_IODEVICE_AUDIOINPUT,
                                   SL_DEFAULTDEVICEID_AUDIOINPUT, nullptr};
        SLDataSource recSource{&mic, nullptr};
        SLDataLocator_AndroidSimpleBufferQueue recQueue{SL_DATALOCATOR_ANDROIDSIMPLEBUFFERQUEUE, 2};
        SLDataSink recSink{&recQueue, &pcm};
        SLInterfaceID recIfs[] = {SL_IID_ANDROIDSIMPLEBUFFERQUEUE, SL_IID_RECORD};
        SLboolean recReq[] = {SL_BOOLEAN_TRUE, SL_BOOLEAN_TRUE};
        SLObjectItf recorder = nullptr;
        check(call(reinterpret_cast<void*>((*api)->CreateAudioRecorder),
                   {ptr(api), ptr(&recorder), ptr(&recSource), ptr(&recSink), arg(2), ptr(recIfs),
                    ptr(recReq)}) == SL_RESULT_SUCCESS &&
                  recorder,
              "typed audio recorder creation");
        SLRecordItf rec = nullptr;
        check(call(reinterpret_cast<void*>((*recorder)->GetInterface),
                   {ptr(recorder), ptr(SL_IID_RECORD), ptr(&rec)}) == SL_RESULT_SUCCESS &&
                  rec,
              "typed record interface");
        check(call(reinterpret_cast<void*>((*rec)->RegisterCallback),
                   {ptr(rec), arg(0x1234), arg(0)}) == SL_RESULT_PARAMETER_INVALID,
              "unproven guest record callback rejected");
        shutdown();
        std::cout << "M5_OPENSL_PASS typed_vtables=1 engine=1 mix=1 pcm_queue=1 recorder=1 "
                     "effects=1 callback_validation=1 teardown=1\n";
#else
        SLObjectItf mix = nullptr;
        check(call(reinterpret_cast<void*>((*api)->CreateOutputMix),
                   {ptr(api), ptr(&mix), arg(0), arg(0), arg(0)}) == SL_RESULT_SUCCESS &&
                  mix,
              "typed output mix");
        SLDataLocator_AndroidSimpleBufferQueue queue{SL_DATALOCATOR_ANDROIDSIMPLEBUFFERQUEUE, 2};
        SLDataFormat_PCM pcm{
            SL_DATAFORMAT_PCM,           2,
            SL_SAMPLINGRATE_48,          SL_PCMSAMPLEFORMAT_FIXED_16,
            SL_PCMSAMPLEFORMAT_FIXED_16, SL_SPEAKER_FRONT_LEFT | SL_SPEAKER_FRONT_RIGHT,
            SL_BYTEORDER_LITTLEENDIAN};
        SLDataSource source{&queue, &pcm};
        SLDataLocator_OutputMix destination{SL_DATALOCATOR_OUTPUTMIX, mix};
        SLDataSink sink{&destination, nullptr};
        SLObjectItf player = nullptr;
        check(call(reinterpret_cast<void*>((*api)->CreateAudioPlayer),
                   {ptr(api), ptr(&player), ptr(&source), ptr(&sink), arg(0), arg(0), arg(0)}) ==
                      SL_RESULT_SUCCESS &&
                  player,
              "typed PCM player creation");
        SLAndroidSimpleBufferQueueItf buffers = nullptr;
        check(call(reinterpret_cast<void*>((*player)->GetInterface),
                   {ptr(player), ptr(SL_IID_ANDROIDSIMPLEBUFFERQUEUE), ptr(&buffers)}) ==
                      SL_RESULT_SUCCESS &&
                  buffers,
              "typed buffer interface");
        int16_t silence[96]{};
        check(call(reinterpret_cast<void*>((*buffers)->Enqueue),
                   {ptr(buffers), ptr(silence), arg(sizeof(silence))}) == SL_RESULT_SUCCESS,
              "owned PCM enqueue");
        SLAndroidSimpleBufferQueueState state{};
        check(call(reinterpret_cast<void*>((*buffers)->GetState), {ptr(buffers), ptr(&state)}) ==
                      SL_RESULT_SUCCESS &&
                  state.count == 1,
              "actual queue count");
        check(call(reinterpret_cast<void*>((*buffers)->RegisterCallback),
                   {ptr(buffers), arg(0x1234), arg(0)}) == SL_RESULT_PARAMETER_INVALID,
              "unproven guest callback rejected");
        shutdown();
        std::cout << "M5_OPENSL_PASS typed_vtables=1 engine=1 mix=1 pcm_queue=1 "
                     "callback_validation=1 teardown=1 audio_device_execution=unverified\n";
#endif
    } catch (const std::exception& error) {
        std::cerr << "FAIL " << error.what() << '\n';
        return 1;
    }
}

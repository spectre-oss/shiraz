// SPDX-License-Identifier: GPL-3.0-only
#include "amr_encoder.hpp"

#include <dlfcn.h>
#include <algorithm>
#include <cstring>
#include <memory>
#include <stdexcept>
#include <vector>

namespace shiraz::media {
namespace {

struct AmrApi {
    void* nbLib = dlopen("libopencore-amrnb.so.0", RTLD_NOW | RTLD_LOCAL);
    void* wbEncLib = dlopen("libvo-amrwbenc.so.0", RTLD_NOW | RTLD_LOCAL);
    void* wbOpencoreLib = dlopen("libopencore-amrwb.so.0", RTLD_NOW | RTLD_LOCAL);

    void* (*nbInit)(int) = nbLib
                               ? reinterpret_cast<decltype(nbInit)>(dlsym(nbLib,
                                                                          "Encoder_Interface_init"))
                               : nullptr;
    void (*nbExit)(void*) =
        nbLib ? reinterpret_cast<decltype(nbExit)>(dlsym(nbLib, "Encoder_Interface_exit"))
              : nullptr;
    int (*nbEncode)(void*, int, const short*, unsigned char*, int) =
        nbLib ? reinterpret_cast<decltype(nbEncode)>(dlsym(nbLib, "Encoder_Interface_Encode"))
              : nullptr;

    void* (*wbInit)(void) = wbEncLib
                                ? reinterpret_cast<decltype(wbInit)>(dlsym(wbEncLib, "E_IF_init"))
                                : (wbOpencoreLib
                                       ? reinterpret_cast<decltype(wbInit)>(dlsym(wbOpencoreLib,
                                                                                  "E_IF_init"))
                                       : nullptr);
    int (*wbEncode)(void*, int, const short*, unsigned char*, int) =
        wbEncLib ? reinterpret_cast<decltype(wbEncode)>(dlsym(wbEncLib, "E_IF_encode"))
                 : (wbOpencoreLib
                        ? reinterpret_cast<decltype(wbEncode)>(dlsym(wbOpencoreLib, "E_IF_encode"))
                        : nullptr);
    void (*wbExit)(void*) = wbEncLib
                                ? reinterpret_cast<decltype(wbExit)>(dlsym(wbEncLib, "E_IF_exit"))
                                : (wbOpencoreLib
                                       ? reinterpret_cast<decltype(wbExit)>(dlsym(wbOpencoreLib,
                                                                                  "E_IF_exit"))
                                       : nullptr);

    bool nbReady() const {
        return nbInit && nbExit && nbEncode;
    }

    bool wbReady() const {
        return wbInit && wbEncode && wbExit;
    }
};

AmrApi& api() {
    static AmrApi instance;
    return instance;
}

constexpr int kAmrNbRate = 8000;
constexpr int kAmrNbFrameSamples = 160; // 20 ms at 8 kHz

int pickAmrNbMode(int bitrate) {
    if (bitrate <= 4750)
        return 0;
    if (bitrate <= 5150)
        return 1;
    if (bitrate <= 5900)
        return 2;
    if (bitrate <= 6700)
        return 3;
    if (bitrate <= 7400)
        return 4;
    if (bitrate <= 7950)
        return 5;
    if (bitrate <= 10200)
        return 6;
    return 7; // MR122 (12.2 kbps)
}

} // namespace

struct AmrNbEncoder::Impl {
    int inputRate = 8000;
    int channels = 1;
    int mode = 7;
    void* state = nullptr;
    bool headerWritten = false;
    bool finished = false;
    std::vector<std::int16_t> pending8k;
    double resamplePos = 0.0;

    ~Impl() {
        if (state)
            api().nbExit(state);
    }

    void resampleAndQueue(const std::int16_t* samples, std::size_t frameCount) {
        if (frameCount == 0 || !samples)
            return;
        auto sampleMono = [&](std::size_t idx) -> float {
            if (channels == 1)
                return static_cast<float>(samples[idx]);
            const std::size_t base = idx * static_cast<std::size_t>(channels);
            return 0.5f *
                   (static_cast<float>(samples[base]) + static_cast<float>(samples[base + 1]));
        };
        if (inputRate == kAmrNbRate) {
            for (std::size_t i = 0; i < frameCount; ++i)
                pending8k.push_back(static_cast<std::int16_t>(sampleMono(i)));
            return;
        }
        const double step = static_cast<double>(inputRate) / static_cast<double>(kAmrNbRate);
        while (resamplePos < static_cast<double>(frameCount)) {
            const std::size_t idx0 = static_cast<std::size_t>(resamplePos);
            const double frac = resamplePos - static_cast<double>(idx0);
            const float s0 = sampleMono(idx0);
            const float s1 = sampleMono(std::min(idx0 + 1, frameCount - 1));
            const int clamped = std::clamp(
                static_cast<int>(s0 + (s1 - s0) * static_cast<float>(frac)), -32768, 32767);
            pending8k.push_back(static_cast<std::int16_t>(clamped));
            resamplePos += step;
        }
        resamplePos -= static_cast<double>(frameCount);
    }

    void encodeFullFrames(std::vector<std::uint8_t>& out) {
        std::size_t offset = 0;
        unsigned char encoded[64];
        while (pending8k.size() - offset >= kAmrNbFrameSamples) {
            const int bytes = api().nbEncode(state, mode, pending8k.data() + offset, encoded, 0);
            if (bytes <= 0)
                throw std::runtime_error("AMR-NB encode failed");
            out.insert(out.end(), encoded, encoded + bytes);
            offset += kAmrNbFrameSamples;
        }
        if (offset > 0)
            pending8k.erase(pending8k.begin(),
                            pending8k.begin() + static_cast<std::ptrdiff_t>(offset));
    }
};

bool AmrNbEncoder::isAvailable() {
    return api().nbReady();
}

bool AmrNbEncoder::isWbAvailable() {
    return api().wbReady();
}

AmrNbEncoder::AmrNbEncoder(int inputRate, int channels, int bitrate) {
    if (!api().nbReady())
        throw std::runtime_error("OS libopencore-amrnb unavailable");
    if (inputRate < 8000 || inputRate > 96000 || channels < 1 || channels > 2)
        throw std::invalid_argument("Unsupported AMR-NB parameters");
    auto impl = std::make_unique<Impl>();
    impl->inputRate = inputRate;
    impl->channels = channels;
    impl->mode = pickAmrNbMode(bitrate);
    impl->state = api().nbInit(0);
    if (!impl->state)
        throw std::runtime_error("Cannot create AMR-NB encoder");
    impl_ = impl.release();
}

AmrNbEncoder::~AmrNbEncoder() {
    delete impl_;
}

std::vector<std::uint8_t> AmrNbEncoder::startStream() {
    if (!impl_ || impl_->headerWritten)
        throw std::runtime_error("AMR-NB stream already started");
    impl_->headerWritten = true;
    const char magic[] = "#!AMR\n";
    return std::vector<std::uint8_t>(magic, magic + 6);
}

std::vector<std::uint8_t> AmrNbEncoder::encodePcm16(const std::int16_t* samples,
                                                    std::size_t frameCount) {
    if (!impl_ || !impl_->headerWritten || impl_->finished)
        throw std::runtime_error("AMR-NB encoder state error");
    std::vector<std::uint8_t> out;
    impl_->resampleAndQueue(samples, frameCount);
    impl_->encodeFullFrames(out);
    return out;
}

std::vector<std::uint8_t> AmrNbEncoder::finishStream() {
    if (!impl_ || !impl_->headerWritten || impl_->finished)
        return {};
    impl_->finished = true;
    std::vector<std::uint8_t> out;
    if (!impl_->pending8k.empty()) {
        while (impl_->pending8k.size() < kAmrNbFrameSamples)
            impl_->pending8k.push_back(0);
        impl_->encodeFullFrames(out);
    }
    return out;
}

} // namespace shiraz::media

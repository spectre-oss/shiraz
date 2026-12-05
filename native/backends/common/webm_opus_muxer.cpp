// SPDX-License-Identifier: GPL-3.0-only
#include "webm_opus_muxer.hpp"

#include <dlfcn.h>
#include <opus/opus.h>
#include <algorithm>
#include <cstring>
#include <memory>
#include <stdexcept>
#include <vector>

namespace shiraz::media {
namespace {

struct WebmOpusApi {
    void* opusLib = dlopen("libopus.so.0", RTLD_NOW | RTLD_LOCAL);

    decltype(&opus_encoder_create) encoderCreate =
        opusLib ? reinterpret_cast<decltype(encoderCreate)>(dlsym(opusLib, "opus_encoder_create"))
                : nullptr;
    decltype(&opus_encode) encode =
        opusLib ? reinterpret_cast<decltype(encode)>(dlsym(opusLib, "opus_encode")) : nullptr;
    decltype(&opus_encoder_ctl) encoderCtl =
        opusLib ? reinterpret_cast<decltype(encoderCtl)>(dlsym(opusLib, "opus_encoder_ctl"))
                : nullptr;
    decltype(&opus_encoder_destroy) encoderDestroy =
        opusLib ? reinterpret_cast<decltype(encoderDestroy)>(dlsym(opusLib, "opus_encoder_destroy"))
                : nullptr;

    bool ready() const {
        return encoderCreate && encode && encoderCtl && encoderDestroy;
    }
};

WebmOpusApi& api() {
    static WebmOpusApi instance;
    return instance;
}

constexpr int kOpusRate = 48000;
constexpr int kOpusFrameSamples = 960; // 20 ms at 48 kHz
constexpr int kDefaultPreSkip = 312;

void writeU16Le(std::uint8_t* p, std::uint16_t v) {
    p[0] = static_cast<std::uint8_t>(v & 0xffu);
    p[1] = static_cast<std::uint8_t>((v >> 8) & 0xffu);
}

void writeU32Le(std::uint8_t* p, std::uint32_t v) {
    p[0] = static_cast<std::uint8_t>(v & 0xffu);
    p[1] = static_cast<std::uint8_t>((v >> 8) & 0xffu);
    p[2] = static_cast<std::uint8_t>((v >> 16) & 0xffu);
    p[3] = static_cast<std::uint8_t>((v >> 24) & 0xffu);
}

void appendId(std::vector<std::uint8_t>& dst, std::uint32_t id) {
    if (id <= 0xFFu) {
        dst.push_back(static_cast<std::uint8_t>(id));
    } else if (id <= 0xFFFFu) {
        dst.push_back(static_cast<std::uint8_t>((id >> 8) & 0xffu));
        dst.push_back(static_cast<std::uint8_t>(id & 0xffu));
    } else if (id <= 0xFFFFFFu) {
        dst.push_back(static_cast<std::uint8_t>((id >> 16) & 0xffu));
        dst.push_back(static_cast<std::uint8_t>((id >> 8) & 0xffu));
        dst.push_back(static_cast<std::uint8_t>(id & 0xffu));
    } else {
        dst.push_back(static_cast<std::uint8_t>((id >> 24) & 0xffu));
        dst.push_back(static_cast<std::uint8_t>((id >> 16) & 0xffu));
        dst.push_back(static_cast<std::uint8_t>((id >> 8) & 0xffu));
        dst.push_back(static_cast<std::uint8_t>(id & 0xffu));
    }
}

void appendSize(std::vector<std::uint8_t>& dst, std::size_t size) {
    if (size < 0x7Fu) {
        dst.push_back(static_cast<std::uint8_t>(0x80u | size));
    } else if (size < 0x3FFFu) {
        dst.push_back(static_cast<std::uint8_t>(0x40u | (size >> 8)));
        dst.push_back(static_cast<std::uint8_t>(size & 0xffu));
    } else if (size < 0x1FFFFFu) {
        dst.push_back(static_cast<std::uint8_t>(0x20u | (size >> 16)));
        dst.push_back(static_cast<std::uint8_t>((size >> 8) & 0xffu));
        dst.push_back(static_cast<std::uint8_t>(size & 0xffu));
    } else {
        dst.push_back(static_cast<std::uint8_t>(0x10u | (size >> 24)));
        dst.push_back(static_cast<std::uint8_t>((size >> 16) & 0xffu));
        dst.push_back(static_cast<std::uint8_t>((size >> 8) & 0xffu));
        dst.push_back(static_cast<std::uint8_t>(size & 0xffu));
    }
}

void appendUnknownSize(std::vector<std::uint8_t>& dst) {
    const std::uint8_t unk[8] = {0x01, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff};
    dst.insert(dst.end(), unk, unk + 8);
}

void appendUintElem(std::vector<std::uint8_t>& dst, std::uint32_t id, std::uint64_t val) {
    appendId(dst, id);
    std::uint8_t buf[8]{};
    int n = 0;
    std::uint64_t tmp = val;
    do {
        buf[7 - n] = static_cast<std::uint8_t>(tmp & 0xffu);
        tmp >>= 8;
        ++n;
    } while (tmp != 0 && n < 8);
    appendSize(dst, static_cast<std::size_t>(n));
    dst.insert(dst.end(), buf + (8 - n), buf + 8);
}

void appendStrElem(std::vector<std::uint8_t>& dst, std::uint32_t id, const char* s) {
    const std::size_t len = std::strlen(s);
    appendId(dst, id);
    appendSize(dst, len);
    dst.insert(dst.end(), reinterpret_cast<const std::uint8_t*>(s),
               reinterpret_cast<const std::uint8_t*>(s) + len);
}

void appendBytesElem(std::vector<std::uint8_t>& dst, std::uint32_t id, const std::uint8_t* data,
                     std::size_t len) {
    appendId(dst, id);
    appendSize(dst, len);
    dst.insert(dst.end(), data, data + len);
}

void appendFloat64Elem(std::vector<std::uint8_t>& dst, std::uint32_t id, double val) {
    appendId(dst, id);
    appendSize(dst, 8);
    std::uint64_t bits = 0;
    std::memcpy(&bits, &val, sizeof(bits));
    for (int i = 7; i >= 0; --i)
        dst.push_back(static_cast<std::uint8_t>((bits >> (i * 8)) & 0xffu));
}

void appendMasterElem(std::vector<std::uint8_t>& dst, std::uint32_t id,
                      const std::vector<std::uint8_t>& body) {
    appendId(dst, id);
    appendSize(dst, body.size());
    dst.insert(dst.end(), body.begin(), body.end());
}

} // namespace

struct WebmOpusEncoder::Impl {
    int inputRate = 48000;
    int channels = 1;
    int bitrate = 32000;
    int preSkip = kDefaultPreSkip;
    OpusEncoder* encoder = nullptr;
    bool headerWritten = false;
    bool finished = false;
    bool clusterOpen = false;
    std::uint64_t clusterBaseMs = 0;
    std::uint64_t totalFramesEncoded = 0;
    std::vector<std::int16_t> pending48k;
    double resamplePos = 0.0;

    ~Impl() {
        if (encoder)
            api().encoderDestroy(encoder);
    }

    void resampleAndQueue(const std::int16_t* samples, std::size_t frameCount) {
        if (frameCount == 0)
            return;
        if (inputRate == kOpusRate) {
            pending48k.insert(pending48k.end(), samples,
                              samples + frameCount * static_cast<std::size_t>(channels));
            return;
        }
        const double step = static_cast<double>(inputRate) / static_cast<double>(kOpusRate);
        while (resamplePos < static_cast<double>(frameCount)) {
            const std::size_t idx0 = static_cast<std::size_t>(resamplePos);
            const double frac = resamplePos - static_cast<double>(idx0);
            for (int c = 0; c < channels; ++c) {
                const float s0 =
                    static_cast<float>(samples[idx0 * static_cast<std::size_t>(channels) +
                                               static_cast<std::size_t>(c)]);
                const std::size_t idx1 = std::min(idx0 + 1, frameCount - 1);
                const float s1 =
                    static_cast<float>(samples[idx1 * static_cast<std::size_t>(channels) +
                                               static_cast<std::size_t>(c)]);
                const float interp = s0 + (s1 - s0) * static_cast<float>(frac);
                const int clamped = std::clamp(static_cast<int>(interp), -32768, 32767);
                pending48k.push_back(static_cast<std::int16_t>(clamped));
            }
            resamplePos += step;
        }
        resamplePos -= static_cast<double>(frameCount);
    }

    void emitSimpleBlock(std::vector<std::uint8_t>& out, const unsigned char* pktData,
                         int pktBytes) {
        const std::uint64_t ptsMs = (totalFramesEncoded * 20ULL);
        if (!clusterOpen || (ptsMs - clusterBaseMs) >= 30000ULL) {
            clusterBaseMs = ptsMs;
            clusterOpen = true;
            appendId(out, 0x1F43B675u); // Cluster
            appendUnknownSize(out);
            appendUintElem(out, 0xE7u, clusterBaseMs); // Timecode
        }
        const std::int16_t relMs = static_cast<std::int16_t>(ptsMs - clusterBaseMs);
        appendId(out, 0xA3u); // SimpleBlock
        appendSize(out, static_cast<std::size_t>(pktBytes) + 4);
        out.push_back(0x81u); // Track 1 VINT
        out.push_back(static_cast<std::uint8_t>((relMs >> 8) & 0xff));
        out.push_back(static_cast<std::uint8_t>(relMs & 0xff));
        out.push_back(0x80u); // keyframe flag
        out.insert(out.end(), pktData, pktData + pktBytes);
        totalFramesEncoded++;
    }

    void encodeFullFrames(std::vector<std::uint8_t>& out) {
        const std::size_t stride = static_cast<std::size_t>(kOpusFrameSamples * channels);
        std::size_t offset = 0;
        std::vector<unsigned char> encoded(4000);
        while (pending48k.size() - offset >= stride) {
            const int bytes = api().encode(encoder, pending48k.data() + offset, kOpusFrameSamples,
                                           encoded.data(), static_cast<opus_int32>(encoded.size()));
            if (bytes < 0)
                throw std::runtime_error("WebM Opus encode failed");
            offset += stride;
            emitSimpleBlock(out, encoded.data(), bytes);
        }
        if (offset > 0)
            pending48k.erase(pending48k.begin(),
                             pending48k.begin() + static_cast<std::ptrdiff_t>(offset));
    }
};

bool WebmOpusEncoder::isAvailable() {
    return api().ready();
}

WebmOpusEncoder::WebmOpusEncoder(int inputRate, int channels, int bitrate) {
    if (!api().ready())
        throw std::runtime_error("OS libopus unavailable");
    if (inputRate < 8000 || inputRate > 96000 || channels < 1 || channels > 2 || bitrate < 6000 ||
        bitrate > 510000)
        throw std::invalid_argument("Unsupported WebM Opus parameters");

    auto impl = std::make_unique<Impl>();
    impl->inputRate = inputRate;
    impl->channels = channels;
    impl->bitrate = bitrate;

    int err = 0;
    impl->encoder = api().encoderCreate(kOpusRate, channels, OPUS_APPLICATION_VOIP, &err);
    if (!impl->encoder || err != OPUS_OK)
        throw std::runtime_error("Cannot create Opus encoder for WebM");
    api().encoderCtl(impl->encoder, OPUS_SET_BITRATE(bitrate));
    opus_int32 lookahead = kDefaultPreSkip;
    if (api().encoderCtl(impl->encoder, OPUS_GET_LOOKAHEAD(&lookahead)) == OPUS_OK &&
        lookahead > 0 && lookahead <= 65535) {
        impl->preSkip = static_cast<int>(lookahead);
    }

    impl_ = impl.release();
}

WebmOpusEncoder::~WebmOpusEncoder() {
    delete impl_;
}

std::vector<std::uint8_t> WebmOpusEncoder::startStream() {
    if (!impl_ || impl_->headerWritten)
        throw std::runtime_error("WebM/Opus stream already started");
    std::vector<std::uint8_t> out;

    // EBML Header
    std::vector<std::uint8_t> ebml;
    appendUintElem(ebml, 0x4286u, 1);     // EBMLVersion
    appendUintElem(ebml, 0x42F7u, 1);     // EBMLReadVersion
    appendUintElem(ebml, 0x42F2u, 4);     // EBMLMaxIDLength
    appendUintElem(ebml, 0x42F3u, 8);     // EBMLMaxSizeLength
    appendStrElem(ebml, 0x4282u, "webm"); // DocType
    appendUintElem(ebml, 0x4287u, 4);     // DocTypeVersion
    appendUintElem(ebml, 0x4285u, 2);     // DocTypeReadVersion
    appendMasterElem(out, 0x1A45DFA3u, ebml);

    // Segment (unknown size for streamable writing)
    appendId(out, 0x18538067u);
    appendUnknownSize(out);

    // Info
    std::vector<std::uint8_t> info;
    appendUintElem(info, 0x2AD7B1u, 1000000ULL); // TimecodeScale = 1ms
    appendStrElem(info, 0x4D80u, "Shiraz");      // MuxingApp
    appendStrElem(info, 0x5741u, "Shiraz");      // WritingApp
    appendMasterElem(out, 0x1549A966u, info);

    // OpusHead for CodecPrivate (19 bytes)
    std::uint8_t opusHead[19]{};
    std::memcpy(opusHead, "OpusHead", 8);
    opusHead[8] = 1;
    opusHead[9] = static_cast<std::uint8_t>(impl_->channels);
    writeU16Le(opusHead + 10, static_cast<std::uint16_t>(impl_->preSkip));
    writeU32Le(opusHead + 12, static_cast<std::uint32_t>(impl_->inputRate));
    writeU16Le(opusHead + 16, 0);
    opusHead[18] = 0;

    // Audio settings
    std::vector<std::uint8_t> audio;
    appendFloat64Elem(audio, 0xB5u, static_cast<double>(kOpusRate));
    appendUintElem(audio, 0x9Fu, static_cast<std::uint64_t>(impl_->channels));
    appendUintElem(audio, 0x6264u, 16);

    // TrackEntry
    std::vector<std::uint8_t> track;
    appendUintElem(track, 0xD7u, 1);   // TrackNumber
    appendUintElem(track, 0x73C5u, 1); // TrackUID
    appendUintElem(track, 0x83u, 2);   // TrackType = audio
    appendUintElem(track, 0x9Cu, 0);   // FlagLacing = 0
    appendStrElem(track, 0x86u, "A_OPUS");
    appendBytesElem(track, 0x63A2u, opusHead, sizeof(opusHead));
    const std::uint64_t codecDelayNs =
        (static_cast<std::uint64_t>(impl_->preSkip) * 1000000000ULL) / 48000ULL;
    appendUintElem(track, 0x56AAu, codecDelayNs);
    appendUintElem(track, 0x56BBu, 80000000ULL); // SeekPreRoll = 80ms
    appendMasterElem(track, 0xE1u, audio);

    std::vector<std::uint8_t> tracks;
    appendMasterElem(tracks, 0xAEu, track);
    appendMasterElem(out, 0x1654AE6Bu, tracks);

    impl_->headerWritten = true;
    return out;
}

std::vector<std::uint8_t> WebmOpusEncoder::encodePcm16(const std::int16_t* samples,
                                                       std::size_t frameCount) {
    if (!impl_ || !impl_->headerWritten || impl_->finished)
        throw std::runtime_error("WebM/Opus encoder state error");
    std::vector<std::uint8_t> out;
    impl_->resampleAndQueue(samples, frameCount);
    impl_->encodeFullFrames(out);
    return out;
}

std::vector<std::uint8_t> WebmOpusEncoder::finishStream() {
    if (!impl_ || !impl_->headerWritten || impl_->finished)
        return {};
    impl_->finished = true;
    std::vector<std::uint8_t> out;

    const std::size_t ch = static_cast<std::size_t>(impl_->channels);
    const std::size_t stride = static_cast<std::size_t>(kOpusFrameSamples) * ch;
    impl_->pending48k.insert(impl_->pending48k.end(), static_cast<std::size_t>(impl_->preSkip) * ch,
                             0);
    while (impl_->pending48k.size() % stride != 0)
        impl_->pending48k.push_back(0);
    impl_->encodeFullFrames(out);
    return out;
}

} // namespace shiraz::media

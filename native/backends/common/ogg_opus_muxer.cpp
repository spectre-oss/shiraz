// SPDX-License-Identifier: GPL-3.0-only
#include "ogg_opus_muxer.hpp"

#include <dlfcn.h>
#include <ogg/ogg.h>
#include <opus/opus.h>
#include <unistd.h>
#include <algorithm>
#include <cstring>
#include <memory>
#include <stdexcept>
#include <vector>

namespace shiraz::media {
namespace {

struct OggOpusApi {
    void* opusLib = dlopen("libopus.so.0", RTLD_NOW | RTLD_LOCAL);
    void* oggLib = dlopen("libogg.so.0", RTLD_NOW | RTLD_LOCAL);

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

    decltype(&ogg_stream_init) streamInit =
        oggLib ? reinterpret_cast<decltype(streamInit)>(dlsym(oggLib, "ogg_stream_init")) : nullptr;
    decltype(&ogg_stream_packetin) packetIn =
        oggLib ? reinterpret_cast<decltype(packetIn)>(dlsym(oggLib, "ogg_stream_packetin"))
               : nullptr;
    decltype(&ogg_stream_pageout) pageOut =
        oggLib ? reinterpret_cast<decltype(pageOut)>(dlsym(oggLib, "ogg_stream_pageout")) : nullptr;
    decltype(&ogg_stream_flush) streamFlush =
        oggLib ? reinterpret_cast<decltype(streamFlush)>(dlsym(oggLib, "ogg_stream_flush"))
               : nullptr;
    decltype(&ogg_stream_clear) streamClear =
        oggLib ? reinterpret_cast<decltype(streamClear)>(dlsym(oggLib, "ogg_stream_clear"))
               : nullptr;

    bool ready() const {
        return encoderCreate && encode && encoderCtl && encoderDestroy && streamInit && packetIn &&
               pageOut && streamFlush && streamClear;
    }
};

OggOpusApi& api() {
    static OggOpusApi instance;
    return instance;
}

void appendPage(std::vector<std::uint8_t>& dst, const ogg_page& page) {
    if (page.header_len > 0)
        dst.insert(dst.end(), page.header, page.header + page.header_len);
    if (page.body_len > 0)
        dst.insert(dst.end(), page.body, page.body + page.body_len);
}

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

constexpr int kOpusRate = 48000;
constexpr int kOpusFrameSamples = 960; // 20 ms at 48 kHz
constexpr int kPreSkip = 312;

} // namespace

struct OggOpusEncoder::Impl {
    int inputRate = 48000;
    int channels = 1;
    int bitrate = 32000;
    int preSkip = kPreSkip;
    OpusEncoder* encoder = nullptr;
    ogg_stream_state ogg{};
    bool oggReady = false;
    bool headerWritten = false;
    bool finished = false;
    ogg_int64_t packetNo = 0;
    ogg_int64_t granulePos = 0;
    std::vector<std::int16_t> pending48k;
    double resamplePos = 0.0;
    std::vector<std::int16_t> prevSample;

    ~Impl() {
        if (oggReady)
            api().streamClear(&ogg);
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
                    static_cast<float>(idx0 == 0 && resamplePos < 0.0
                                           ? prevSample[static_cast<std::size_t>(c)]
                                           : samples[idx0 * static_cast<std::size_t>(channels) +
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
        for (int c = 0; c < channels; ++c) {
            prevSample[static_cast<std::size_t>(c)] =
                samples[(frameCount - 1) * static_cast<std::size_t>(channels) +
                        static_cast<std::size_t>(c)];
        }
    }

    void encodeFullFrames(std::vector<std::uint8_t>& out, bool eos) {
        const std::size_t stride = static_cast<std::size_t>(kOpusFrameSamples * channels);
        std::size_t offset = 0;
        std::vector<unsigned char> encoded(4000);
        while (pending48k.size() - offset >= stride) {
            const int bytes = api().encode(encoder, pending48k.data() + offset, kOpusFrameSamples,
                                           encoded.data(), static_cast<opus_int32>(encoded.size()));
            if (bytes < 0)
                throw std::runtime_error("Opus encode failed");
            offset += stride;
            const bool isLast = eos && (pending48k.size() - offset < stride);
            granulePos += kOpusFrameSamples;
            ogg_packet pkt{};
            pkt.packet = encoded.data();
            pkt.bytes = bytes;
            pkt.b_o_s = 0;
            pkt.e_o_s = isLast ? 1 : 0;
            pkt.granulepos = granulePos;
            pkt.packetno = packetNo++;
            if (api().packetIn(&ogg, &pkt) != 0)
                throw std::runtime_error("Ogg packet mux failed");
            ogg_page page{};
            while (api().pageOut(&ogg, &page) != 0)
                appendPage(out, page);
        }
        if (offset > 0)
            pending48k.erase(pending48k.begin(),
                             pending48k.begin() + static_cast<std::ptrdiff_t>(offset));
    }
};

bool OggOpusEncoder::isAvailable() {
    return api().ready();
}

OggOpusEncoder::OggOpusEncoder(int inputRate, int channels, int bitrate) {
    if (!api().ready())
        throw std::runtime_error("OS libopus/libogg unavailable");
    if (inputRate < 8000 || inputRate > 96000 || channels < 1 || channels > 2 || bitrate < 6000 ||
        bitrate > 510000)
        throw std::invalid_argument("Unsupported Opus recording parameters");

    auto impl = std::make_unique<Impl>();
    impl->inputRate = inputRate;
    impl->channels = channels;
    impl->bitrate = bitrate;
    impl->prevSample.assign(static_cast<std::size_t>(channels), 0);

    int err = 0;
    impl->encoder = api().encoderCreate(kOpusRate, channels, OPUS_APPLICATION_VOIP, &err);
    if (!impl->encoder || err != OPUS_OK)
        throw std::runtime_error("Cannot create Opus encoder");
    api().encoderCtl(impl->encoder, OPUS_SET_BITRATE(bitrate));
    opus_int32 lookahead = kPreSkip;
    if (api().encoderCtl(impl->encoder, OPUS_GET_LOOKAHEAD(&lookahead)) == OPUS_OK &&
        lookahead > 0 && lookahead <= 65535) {
        impl->preSkip = static_cast<int>(lookahead);
    }

    const int serial = static_cast<int>(::getpid() ^ 0x5348525A);
    if (api().streamInit(&impl->ogg, serial) != 0)
        throw std::runtime_error("Cannot initialize Ogg stream");
    impl->oggReady = true;
    impl_ = impl.release();
}

OggOpusEncoder::~OggOpusEncoder() {
    delete impl_;
}

std::vector<std::uint8_t> OggOpusEncoder::startStream() {
    if (!impl_ || impl_->headerWritten)
        throw std::runtime_error("Ogg/Opus stream already started");
    std::vector<std::uint8_t> out;

    // RFC 7845 OpusHead (19 bytes)
    std::uint8_t head[19]{};
    std::memcpy(head, "OpusHead", 8);
    head[8] = 1; // version
    head[9] = static_cast<std::uint8_t>(impl_->channels);
    writeU16Le(head + 10, static_cast<std::uint16_t>(impl_->preSkip));
    writeU32Le(head + 12, static_cast<std::uint32_t>(impl_->inputRate));
    writeU16Le(head + 16, 0); // output gain
    head[18] = 0;             // mapping family 0

    ogg_packet headPkt{};
    headPkt.packet = head;
    headPkt.bytes = sizeof(head);
    headPkt.b_o_s = 1;
    headPkt.e_o_s = 0;
    headPkt.granulepos = 0;
    headPkt.packetno = impl_->packetNo++;
    if (api().packetIn(&impl_->ogg, &headPkt) != 0)
        throw std::runtime_error("Cannot queue OpusHead");

    ogg_page page{};
    while (api().streamFlush(&impl_->ogg, &page) != 0)
        appendPage(out, page);

    // RFC 7845 OpusTags
    const char vendor[] = "Shiraz";
    const std::uint32_t vendorLen = sizeof(vendor) - 1;
    std::vector<std::uint8_t> tags(8 + 4 + vendorLen + 4, 0);
    std::memcpy(tags.data(), "OpusTags", 8);
    writeU32Le(tags.data() + 8, vendorLen);
    std::memcpy(tags.data() + 12, vendor, vendorLen);
    writeU32Le(tags.data() + 12 + vendorLen, 0); // 0 comments

    ogg_packet tagsPkt{};
    tagsPkt.packet = tags.data();
    tagsPkt.bytes = static_cast<long>(tags.size());
    tagsPkt.b_o_s = 0;
    tagsPkt.e_o_s = 0;
    tagsPkt.granulepos = 0;
    tagsPkt.packetno = impl_->packetNo++;
    if (api().packetIn(&impl_->ogg, &tagsPkt) != 0)
        throw std::runtime_error("Cannot queue OpusTags");

    while (api().streamFlush(&impl_->ogg, &page) != 0)
        appendPage(out, page);

    impl_->headerWritten = true;
    return out;
}

std::vector<std::uint8_t> OggOpusEncoder::encodePcm16(const std::int16_t* samples,
                                                      std::size_t frameCount) {
    if (!impl_ || !impl_->headerWritten || impl_->finished)
        throw std::runtime_error("Ogg/Opus encoder state error");
    std::vector<std::uint8_t> out;
    impl_->resampleAndQueue(samples, frameCount);
    impl_->encodeFullFrames(out, false);
    return out;
}

std::vector<std::uint8_t> OggOpusEncoder::finishStream() {
    if (!impl_ || !impl_->headerWritten || impl_->finished)
        return {};
    impl_->finished = true;
    std::vector<std::uint8_t> out;

    const std::size_t ch = static_cast<std::size_t>(impl_->channels);
    const std::size_t stride = static_cast<std::size_t>(kOpusFrameSamples) * ch;

    // Append encoder lookahead (preSkip) trailing silence frames so all real input samples are
    // flushed out of the encoder lookahead buffer and granulePos = preSkip + totalInput48k.
    impl_->pending48k.insert(impl_->pending48k.end(), static_cast<std::size_t>(impl_->preSkip) * ch,
                             0);

    std::vector<unsigned char> encoded(4000);
    std::size_t offset = 0;
    while (impl_->pending48k.size() - offset > stride) {
        const int bytes =
            api().encode(impl_->encoder, impl_->pending48k.data() + offset, kOpusFrameSamples,
                         encoded.data(), static_cast<opus_int32>(encoded.size()));
        if (bytes < 0)
            throw std::runtime_error("Opus encode failed");
        offset += stride;
        impl_->granulePos += kOpusFrameSamples;
        ogg_packet pkt{};
        pkt.packet = encoded.data();
        pkt.bytes = bytes;
        pkt.b_o_s = 0;
        pkt.e_o_s = 0;
        pkt.granulepos = impl_->granulePos;
        pkt.packetno = impl_->packetNo++;
        if (api().packetIn(&impl_->ogg, &pkt) != 0)
            throw std::runtime_error("Ogg packet mux failed");
        ogg_page page{};
        while (api().pageOut(&impl_->ogg, &page) != 0)
            appendPage(out, page);
    }
    if (offset > 0)
        impl_->pending48k.erase(impl_->pending48k.begin(),
                                impl_->pending48k.begin() + static_cast<std::ptrdiff_t>(offset));

    const std::size_t remainingValid = impl_->pending48k.size() / ch;
    while (impl_->pending48k.size() < stride)
        impl_->pending48k.push_back(0);

    const int bytes = api().encode(impl_->encoder, impl_->pending48k.data(), kOpusFrameSamples,
                                   encoded.data(), static_cast<opus_int32>(encoded.size()));
    if (bytes < 0)
        throw std::runtime_error("Opus final encode failed");
    impl_->granulePos += static_cast<ogg_int64_t>(remainingValid);
    ogg_packet pkt{};
    pkt.packet = encoded.data();
    pkt.bytes = bytes;
    pkt.b_o_s = 0;
    pkt.e_o_s = 1;
    pkt.granulepos = impl_->granulePos;
    pkt.packetno = impl_->packetNo++;
    if (api().packetIn(&impl_->ogg, &pkt) != 0)
        throw std::runtime_error("Cannot queue final Opus packet");

    ogg_page page{};
    while (api().streamFlush(&impl_->ogg, &page) != 0)
        appendPage(out, page);
    return out;
}

} // namespace shiraz::media

// SPDX-License-Identifier: GPL-3.0-only
#include "ogg_vorbis_muxer.hpp"

#include <dlfcn.h>
#include <ogg/ogg.h>
#include <unistd.h>
#include <vorbis/codec.h>
#include <vorbis/vorbisenc.h>
#include <algorithm>
#include <cstring>
#include <memory>
#include <stdexcept>
#include <vector>

namespace shiraz::media {
namespace {

struct OggVorbisApi {
    void* vorbisEncLib = dlopen("libvorbisenc.so.2", RTLD_NOW | RTLD_LOCAL);
    void* vorbisLib = dlopen("libvorbis.so.0", RTLD_NOW | RTLD_LOCAL);
    void* oggLib = dlopen("libogg.so.0", RTLD_NOW | RTLD_LOCAL);

    decltype(&vorbis_encode_init) encodeInit =
        vorbisEncLib
            ? reinterpret_cast<decltype(encodeInit)>(dlsym(vorbisEncLib, "vorbis_encode_init"))
            : nullptr;
    decltype(&vorbis_encode_init_vbr) encodeInitVbr =
        vorbisEncLib ? reinterpret_cast<decltype(encodeInitVbr)>(
                           dlsym(vorbisEncLib, "vorbis_encode_init_vbr"))
                     : nullptr;

    decltype(&vorbis_info_init) infoInit =
        vorbisLib ? reinterpret_cast<decltype(infoInit)>(dlsym(vorbisLib, "vorbis_info_init"))
                  : nullptr;
    decltype(&vorbis_info_clear) infoClear =
        vorbisLib ? reinterpret_cast<decltype(infoClear)>(dlsym(vorbisLib, "vorbis_info_clear"))
                  : nullptr;
    decltype(&vorbis_comment_init) commentInit =
        vorbisLib ? reinterpret_cast<decltype(commentInit)>(dlsym(vorbisLib, "vorbis_comment_init"))
                  : nullptr;
    decltype(&vorbis_comment_add_tag) commentAddTag =
        vorbisLib
            ? reinterpret_cast<decltype(commentAddTag)>(dlsym(vorbisLib, "vorbis_comment_add_tag"))
            : nullptr;
    decltype(&vorbis_comment_clear) commentClear =
        vorbisLib
            ? reinterpret_cast<decltype(commentClear)>(dlsym(vorbisLib, "vorbis_comment_clear"))
            : nullptr;
    decltype(&vorbis_analysis_init) analysisInit =
        vorbisLib
            ? reinterpret_cast<decltype(analysisInit)>(dlsym(vorbisLib, "vorbis_analysis_init"))
            : nullptr;
    decltype(&vorbis_block_init) blockInit =
        vorbisLib ? reinterpret_cast<decltype(blockInit)>(dlsym(vorbisLib, "vorbis_block_init"))
                  : nullptr;
    decltype(&vorbis_analysis_headerout) headerOut =
        vorbisLib
            ? reinterpret_cast<decltype(headerOut)>(dlsym(vorbisLib, "vorbis_analysis_headerout"))
            : nullptr;
    decltype(&vorbis_analysis_buffer) analysisBuffer =
        vorbisLib
            ? reinterpret_cast<decltype(analysisBuffer)>(dlsym(vorbisLib, "vorbis_analysis_buffer"))
            : nullptr;
    decltype(&vorbis_analysis_wrote) analysisWrote =
        vorbisLib
            ? reinterpret_cast<decltype(analysisWrote)>(dlsym(vorbisLib, "vorbis_analysis_wrote"))
            : nullptr;
    decltype(&vorbis_analysis_blockout) blockOut =
        vorbisLib
            ? reinterpret_cast<decltype(blockOut)>(dlsym(vorbisLib, "vorbis_analysis_blockout"))
            : nullptr;
    decltype(&vorbis_analysis) analysis =
        vorbisLib ? reinterpret_cast<decltype(analysis)>(dlsym(vorbisLib, "vorbis_analysis"))
                  : nullptr;
    decltype(&vorbis_bitrate_addblock) bitrateAddBlock =
        vorbisLib ? reinterpret_cast<decltype(bitrateAddBlock)>(
                        dlsym(vorbisLib, "vorbis_bitrate_addblock"))
                  : nullptr;
    decltype(&vorbis_bitrate_flushpacket) bitrateFlushPacket =
        vorbisLib ? reinterpret_cast<decltype(bitrateFlushPacket)>(
                        dlsym(vorbisLib, "vorbis_bitrate_flushpacket"))
                  : nullptr;
    decltype(&vorbis_block_clear) blockClear =
        vorbisLib ? reinterpret_cast<decltype(blockClear)>(dlsym(vorbisLib, "vorbis_block_clear"))
                  : nullptr;
    decltype(&vorbis_dsp_clear) dspClear =
        vorbisLib ? reinterpret_cast<decltype(dspClear)>(dlsym(vorbisLib, "vorbis_dsp_clear"))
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
        return encodeInit && encodeInitVbr && infoInit && infoClear && commentInit &&
               commentAddTag && commentClear && analysisInit && blockInit && headerOut &&
               analysisBuffer && analysisWrote && blockOut && analysis && bitrateAddBlock &&
               bitrateFlushPacket && blockClear && dspClear && streamInit && packetIn && pageOut &&
               streamFlush && streamClear;
    }
};

OggVorbisApi& api() {
    static OggVorbisApi instance;
    return instance;
}

void appendPage(std::vector<std::uint8_t>& dst, const ogg_page& page) {
    if (page.header_len > 0)
        dst.insert(dst.end(), page.header, page.header + page.header_len);
    if (page.body_len > 0)
        dst.insert(dst.end(), page.body, page.body + page.body_len);
}

} // namespace

struct OggVorbisEncoder::Impl {
    int inputRate = 44100;
    int channels = 1;
    int bitrate = 64000;
    vorbis_info vi{};
    vorbis_comment vc{};
    vorbis_dsp_state vd{};
    vorbis_block vb{};
    ogg_stream_state ogg{};
    bool infoReady = false;
    bool commentReady = false;
    bool dspReady = false;
    bool blockReady = false;
    bool oggReady = false;
    bool headerWritten = false;
    bool finished = false;

    ~Impl() {
        if (oggReady)
            api().streamClear(&ogg);
        if (blockReady)
            api().blockClear(&vb);
        if (dspReady)
            api().dspClear(&vd);
        if (commentReady)
            api().commentClear(&vc);
        if (infoReady)
            api().infoClear(&vi);
    }

    void drainBlocks(std::vector<std::uint8_t>& out, bool flushPages) {
        ogg_packet op{};
        ogg_page page{};
        while (api().blockOut(&vd, &vb) == 1) {
            api().analysis(&vb, nullptr);
            api().bitrateAddBlock(&vb);
            while (api().bitrateFlushPacket(&vd, &op) != 0) {
                if (api().packetIn(&ogg, &op) != 0)
                    throw std::runtime_error("Ogg Vorbis packet mux failed");
                while (api().pageOut(&ogg, &page) != 0)
                    appendPage(out, page);
            }
        }
        if (flushPages) {
            while (api().streamFlush(&ogg, &page) != 0)
                appendPage(out, page);
        }
    }
};

bool OggVorbisEncoder::isAvailable() {
    return api().ready();
}

OggVorbisEncoder::OggVorbisEncoder(int inputRate, int channels, int bitrate) {
    if (!api().ready())
        throw std::runtime_error("OS libvorbisenc/libvorbis/libogg unavailable");
    if (inputRate < 8000 || inputRate > 96000 || channels < 1 || channels > 2 || bitrate < 6000 ||
        bitrate > 510000)
        throw std::invalid_argument("Unsupported Vorbis recording parameters");

    auto impl = std::make_unique<Impl>();
    impl->inputRate = inputRate;
    impl->channels = channels;
    impl->bitrate = std::clamp(bitrate, 32000, 320000);

    api().infoInit(&impl->vi);
    impl->infoReady = true;
    int rc = api().encodeInit(&impl->vi, channels, inputRate, -1, impl->bitrate, -1);
    if (rc != 0)
        rc = api().encodeInitVbr(&impl->vi, channels, inputRate, 0.4f);
    if (rc != 0)
        throw std::runtime_error("Cannot initialize Vorbis encoder");

    api().commentInit(&impl->vc);
    impl->commentReady = true;
    api().commentAddTag(&impl->vc, "ENCODER", "Shiraz");

    if (api().analysisInit(&impl->vd, &impl->vi) != 0)
        throw std::runtime_error("Cannot initialize Vorbis DSP state");
    impl->dspReady = true;

    if (api().blockInit(&impl->vd, &impl->vb) != 0)
        throw std::runtime_error("Cannot initialize Vorbis block state");
    impl->blockReady = true;

    const int serial = static_cast<int>(::getpid() ^ 0x564F5242);
    if (api().streamInit(&impl->ogg, serial) != 0)
        throw std::runtime_error("Cannot initialize Ogg stream for Vorbis");
    impl->oggReady = true;

    impl_ = impl.release();
}

OggVorbisEncoder::~OggVorbisEncoder() {
    delete impl_;
}

std::vector<std::uint8_t> OggVorbisEncoder::startStream() {
    if (!impl_ || impl_->headerWritten)
        throw std::runtime_error("Ogg/Vorbis stream already started");
    ogg_packet hdr{};
    ogg_packet hdrComm{};
    ogg_packet hdrCode{};
    if (api().headerOut(&impl_->vd, &impl_->vc, &hdr, &hdrComm, &hdrCode) != 0)
        throw std::runtime_error("Cannot emit Vorbis headers");

    if (api().packetIn(&impl_->ogg, &hdr) != 0 || api().packetIn(&impl_->ogg, &hdrComm) != 0 ||
        api().packetIn(&impl_->ogg, &hdrCode) != 0)
        throw std::runtime_error("Cannot queue Vorbis headers");

    std::vector<std::uint8_t> out;
    ogg_page page{};
    while (api().streamFlush(&impl_->ogg, &page) != 0)
        appendPage(out, page);
    impl_->headerWritten = true;
    return out;
}

std::vector<std::uint8_t> OggVorbisEncoder::encodePcm16(const std::int16_t* samples,
                                                        std::size_t frameCount) {
    if (!impl_ || !impl_->headerWritten || impl_->finished)
        throw std::runtime_error("Ogg/Vorbis encoder state error");
    std::vector<std::uint8_t> out;
    if (frameCount == 0 || !samples)
        return out;

    std::size_t pos = 0;
    while (pos < frameCount) {
        const std::size_t chunk = std::min<std::size_t>(frameCount - pos, 4096);
        float** buf = api().analysisBuffer(&impl_->vd, static_cast<int>(chunk));
        if (!buf)
            throw std::runtime_error("Cannot allocate Vorbis analysis buffer");
        for (std::size_t i = 0; i < chunk; ++i) {
            for (int c = 0; c < impl_->channels; ++c) {
                const std::int16_t s =
                    samples[(pos + i) * static_cast<std::size_t>(impl_->channels) +
                            static_cast<std::size_t>(c)];
                buf[c][i] = static_cast<float>(s) / 32768.0f;
            }
        }
        if (api().analysisWrote(&impl_->vd, static_cast<int>(chunk)) != 0)
            throw std::runtime_error("Vorbis analysis_wrote failed");
        impl_->drainBlocks(out, false);
        pos += chunk;
    }
    return out;
}

std::vector<std::uint8_t> OggVorbisEncoder::finishStream() {
    if (!impl_ || !impl_->headerWritten || impl_->finished)
        return {};
    impl_->finished = true;
    std::vector<std::uint8_t> out;
    api().analysisWrote(&impl_->vd, 0);
    impl_->drainBlocks(out, true);
    return out;
}

} // namespace shiraz::media

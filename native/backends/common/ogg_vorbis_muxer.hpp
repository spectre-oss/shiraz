// SPDX-License-Identifier: GPL-3.0-only
#pragma once

#include <cstddef>
#include <cstdint>
#include <vector>

namespace shiraz::media {

class OggVorbisEncoder {
  public:
    OggVorbisEncoder(int inputRate, int channels, int bitrate);
    ~OggVorbisEncoder();

    OggVorbisEncoder(const OggVorbisEncoder&) = delete;
    OggVorbisEncoder& operator=(const OggVorbisEncoder&) = delete;

    static bool isAvailable();

    std::vector<std::uint8_t> startStream();
    std::vector<std::uint8_t> encodePcm16(const std::int16_t* samples, std::size_t frameCount);
    std::vector<std::uint8_t> finishStream();

  private:
    struct Impl;
    Impl* impl_ = nullptr;
};

} // namespace shiraz::media

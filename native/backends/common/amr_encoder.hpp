// SPDX-License-Identifier: GPL-3.0-only
#pragma once

#include <cstddef>
#include <cstdint>
#include <vector>

namespace shiraz::media {

class AmrNbEncoder {
  public:
    AmrNbEncoder(int inputRate, int channels, int bitrate);
    ~AmrNbEncoder();

    AmrNbEncoder(const AmrNbEncoder&) = delete;
    AmrNbEncoder& operator=(const AmrNbEncoder&) = delete;

    static bool isAvailable();
    static bool isWbAvailable();

    std::vector<std::uint8_t> startStream();
    std::vector<std::uint8_t> encodePcm16(const std::int16_t* samples, std::size_t frameCount);
    std::vector<std::uint8_t> finishStream();

  private:
    struct Impl;
    Impl* impl_ = nullptr;
};

} // namespace shiraz::media

// SPDX-License-Identifier: GPL-3.0-only
#pragma once

#include <cstddef>
#include <cstdint>
#include <string>

namespace shiraz::audio_capture {

class PipeWireCaptureStream {
  public:
    PipeWireCaptureStream() = default;
    ~PipeWireCaptureStream();

    PipeWireCaptureStream(const PipeWireCaptureStream&) = delete;
    PipeWireCaptureStream& operator=(const PipeWireCaptureStream&) = delete;

    static bool shouldPreferPipeWire();
    bool open(int sampleRate, int channels, const std::string& targetNode = {});
    int readPcm16(std::uint8_t* dst, std::size_t maxBytes, int timeoutMs);
    void stop();
    std::string deviceLabel() const;

  private:
    struct Impl;
    Impl* impl_ = nullptr;
};

} // namespace shiraz::audio_capture

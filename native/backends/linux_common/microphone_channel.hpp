// SPDX-License-Identifier: GPL-3.0-only
#pragma once
#include <cstddef>
#include <cstdint>

namespace shiraz::audio_capture {
// The Rust launcher sends a private PCM stream. Its desktop connection,
// device list and credentials are never transferred to the APK.
class MicrophoneChannel {
  public:
    MicrophoneChannel() = default;
    MicrophoneChannel(const MicrophoneChannel&) = delete;
    MicrophoneChannel& operator=(const MicrophoneChannel&) = delete;
    ~MicrophoneChannel();
    bool open(int rate, int channels);
    bool active() const {
        return socket_ >= 0;
    }
    int read(std::uint8_t* bytes, std::size_t capacity, int timeoutMs);
    void stop();

  private:
    int socket_ = -1;
    std::size_t frame_ = 0, pending_ = 0;
    std::uint8_t tail_[4]{};
};
} // namespace shiraz::audio_capture

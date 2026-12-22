// SPDX-License-Identifier: GPL-3.0-only
#include "microphone_channel.hpp"
#include "media_channel.hpp"
#include <mutex>

namespace shiraz::audio_capture {
namespace {
std::mutex channel;
bool disconnected = false;
bool recording = false;
} // namespace

MicrophoneChannel::~MicrophoneChannel() {
    stop();
}

bool MicrophoneChannel::open(int rate, int channels) {
    const int control = media_channel::socketFromEnv("SHIRAZ_MICROPHONE_FD");
    if (control < 0 || rate < 8000 || rate > 96000 || channels < 1 || channels > 2)
        return false;
    const unsigned char request[] = {std::uint8_t(rate), std::uint8_t(rate >> 8),
                                     std::uint8_t(rate >> 16), 0, std::uint8_t(channels)};
    std::lock_guard<std::mutex> guard(channel);
    if (disconnected || recording)
        return false;
    unsigned char result = 0;
    int fd = -1;
    const bool valid = media_channel::exchange(control, request, sizeof(request), 1800, result, fd);
    if (!valid || result != 1 || fd < 0) {
        disconnected = !valid || result != 0 || fd >= 0;
        if (fd >= 0)
            close(fd);
        return false;
    }
    socket_ = fd;
    frame_ = std::size_t(channels) * 2;
    recording = true;
    return true;
}

int MicrophoneChannel::read(std::uint8_t* bytes, std::size_t capacity, int timeoutMs) {
    if (!active())
        return -3;
    capacity -= capacity % frame_;
    if (!capacity)
        return 0;
    pollfd input{socket_, POLLIN, 0};
    int ready = poll(&input, 1, timeoutMs);
    if (!ready || (ready < 0 && errno == EINTR))
        return 0;
    if (ready < 0 || !(input.revents & POLLIN))
        return -6;
    std::memcpy(bytes, tail_, pending_);
    const ssize_t count = recv(socket_, bytes + pending_, capacity - pending_, MSG_DONTWAIT);
    if (count < 0 && (errno == EAGAIN || errno == EINTR))
        return 0;
    if (count <= 0)
        return -6;
    const std::size_t size = pending_ + std::size_t(count);
    pending_ = size % frame_;
    std::memcpy(tail_, bytes + size - pending_, pending_);
    return int(size - pending_);
}

void MicrophoneChannel::stop() {
    if (!active())
        return;
    std::lock_guard<std::mutex> guard(channel);
    close(socket_);
    socket_ = -1;
    pending_ = 0;
    recording = false;
}
} // namespace shiraz::audio_capture

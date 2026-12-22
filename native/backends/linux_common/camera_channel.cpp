// SPDX-License-Identifier: GPL-3.0-only
#include "camera_channel.hpp"

#include "media_channel.hpp"
#include <mutex>

namespace shiraz::video_capture {
namespace {
constexpr int probe = 255, approve = 254, pipeWire = 2, video = 128;
std::mutex channel;
bool disconnected = false;
} // namespace

CameraChannel::CameraChannel() {
    socket_ = media_channel::socketFromEnv("SHIRAZ_CAMERA_FD");
}

// One byte and optionally a single open descriptor. Serialize callers so an
// enumeration on a different thread can never consume an in-flight grant.
int CameraChannel::request(unsigned char command, int& fd) const {
    fd = -1;
    if (socket_ < 0)
        return 0;
    std::unique_lock<std::mutex> guard(channel, std::defer_lock);
    if (command == probe) {
        if (!guard.try_lock())
            return 0;
    } else {
        guard.lock();
    }
    if (disconnected)
        return 0;
    unsigned char result = 0;
    bool valid =
        media_channel::exchange(socket_, &command, 1, command == probe ? 1600 : 95000, result, fd);
    bool expected = command == probe || command == approve
                        ? result <= (command == probe ? 2 : 1) && fd < 0
                        : (result == 0 && fd < 0) ||
                              (fd >= 0 && ((result == pipeWire && !command) ||
                                           (result >= video + command && result < video + 64)));
    if (!valid || !expected) {
        if (fd >= 0)
            close(fd);
        fd = -1;
        disconnected = true;
        return 0;
    }
    return result;
}

int CameraChannel::status(bool ask) const {
    int fd;
    return request(ask ? approve : probe, fd);
}

int CameraChannel::open(int& index, bool& portal) const {
    if (index < 0 || index >= 64)
        return -1;
    int fd;
    int type = request(static_cast<unsigned char>(index), fd);
    portal = type == pipeWire;
    if (type >= video)
        index = type - video;
    return fd;
}
} // namespace shiraz::video_capture

// SPDX-License-Identifier: GPL-3.0-only
#include "camera_channel.hpp"

#include <cerrno>
#include <climits>
#include <cstdlib>
#include <cstring>
#include <mutex>
#include <poll.h>
#include <sys/socket.h>
#include <unistd.h>

namespace shiraz::video_capture {
namespace {
constexpr int probe = 255, approve = 254, pipeWire = 2, video = 128;
std::mutex channel;
bool disconnected = false;
} // namespace

CameraChannel::CameraChannel() {
    const char* text = std::getenv("SHIRAZ_CAMERA_FD");
    if (!text || !*text || std::strspn(text, "0123456789") != std::strlen(text))
        return;
    char* end = nullptr;
    long value = std::strtol(text, &end, 10);
    if (!*end && value >= 3 && value < INT_MAX)
        socket_ = int(value);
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
    ssize_t sent;
    do {
        sent = ::send(socket_, &command, 1, MSG_NOSIGNAL | MSG_DONTWAIT);
    } while (sent < 0 && errno == EINTR);
    if (sent != 1) {
        disconnected = true;
        return 0;
    }
    pollfd input{socket_, POLLIN, 0};
    int ready;
    do {
        ready = ::poll(&input, 1, command == probe ? 1600 : 95000);
    } while (ready < 0 && errno == EINTR);
    if (ready != 1 || !(input.revents & POLLIN)) {
        // Never reuse a channel after timing out with a response outstanding.
        disconnected = true;
        return 0;
    }

    unsigned char result = 0;
    iovec data{&result, 1};
    alignas(cmsghdr) unsigned char storage[CMSG_SPACE(sizeof(int))]{};
    msghdr message{};
    message.msg_iov = &data;
    message.msg_iovlen = 1;
    message.msg_control = storage;
    message.msg_controllen = sizeof(storage);
    ssize_t bytes;
    do {
        bytes = recvmsg(socket_, &message, MSG_CMSG_CLOEXEC | MSG_DONTWAIT);
    } while (bytes < 0 && errno == EINTR);
    if (bytes != 1) {
        disconnected = true;
        return 0;
    }
    bool valid = !(message.msg_flags & (MSG_CTRUNC | MSG_TRUNC));
    for (auto* part = CMSG_FIRSTHDR(&message); part; part = CMSG_NXTHDR(&message, part)) {
        if (part->cmsg_level != SOL_SOCKET || part->cmsg_type != SCM_RIGHTS) {
            valid = false;
            continue;
        }
        for (size_t offset = 0; CMSG_LEN(offset + sizeof(int)) <= part->cmsg_len;
             offset += sizeof(int)) {
            int value;
            std::memcpy(&value, CMSG_DATA(part) + offset, sizeof(value));
            if (fd >= 0) {
                close(value);
                valid = false;
            } else {
                fd = value;
            }
        }
    }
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

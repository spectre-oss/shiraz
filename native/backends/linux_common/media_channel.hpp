// SPDX-License-Identifier: GPL-3.0-only
#pragma once

#include <cerrno>
#include <climits>
#include <cstdlib>
#include <cstring>
#include <poll.h>
#include <sys/socket.h>
#include <unistd.h>

namespace shiraz::media_channel {
inline int socketFromEnv(const char* key) {
    const char* text = std::getenv(key);
    if (!text || !*text || std::strspn(text, "0123456789") != std::strlen(text))
        return -1;
    char* end = nullptr;
    long value = std::strtol(text, &end, 10);
    if (!*end && value >= 3 && value < INT_MAX)
        return int(value);
    return -1;
}

// The caller serializes access and retires a channel on any transport error
// so a late reply cannot be mistaken for a subsequent permission grant.
inline bool exchange(int socket, const void* request, size_t length, int timeout,
                     unsigned char& result, int& fd) {
    fd = -1;
    ssize_t sent;
    do {
        sent = ::send(socket, request, length, MSG_NOSIGNAL | MSG_DONTWAIT);
    } while (sent < 0 && errno == EINTR);
    if (sent != static_cast<ssize_t>(length)) {
        return false;
    }
    pollfd input{socket, POLLIN, 0};
    int ready;
    do {
        ready = ::poll(&input, 1, timeout);
    } while (ready < 0 && errno == EINTR);
    if (ready != 1 || !(input.revents & POLLIN)) {
        return false;
    }

    iovec data{&result, 1};
    alignas(cmsghdr) unsigned char storage[CMSG_SPACE(sizeof(int))]{};
    msghdr message{};
    message.msg_iov = &data;
    message.msg_iovlen = 1;
    message.msg_control = storage;
    message.msg_controllen = sizeof(storage);
    ssize_t bytes;
    do {
        bytes = recvmsg(socket, &message, MSG_CMSG_CLOEXEC | MSG_DONTWAIT);
    } while (bytes < 0 && errno == EINTR);
    if (bytes != 1) {
        return false;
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
    return valid;
}
} // namespace shiraz::media_channel

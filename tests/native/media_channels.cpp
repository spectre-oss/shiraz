// SPDX-License-Identifier: GPL-3.0-only
// Only the ioctl responses are simulated. The private socket, descriptor
// transfer, file mappings, stream management and pixel conversion are real.
#include "../../native/backends/linux_common/camera_channel.hpp"
#include "../../native/backends/linux_common/microphone_channel.hpp"
#include "../../native/backends/linux_common/v4l2_camera.hpp"
#include <linux/videodev2.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <sys/socket.h>
#include <fcntl.h>
#include <unistd.h>
#include <cassert>
#include <cstdarg>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <stdexcept>
#include <thread>

using namespace shiraz::video_capture;

namespace {
enum class Mode { Streaming, ReadOnly, Metadata, InvalidSize, BadBuffer, Damaged };
Mode mode;
int starts, stops, queued;
constexpr uint8_t raw[] = {16, 128, 235, 128, 235, 128, 16, 128};
int generated() {
    int fd = memfd_create("camera-pattern", MFD_CLOEXEC);
    assert(fd >= 0);
    assert(pwrite(fd, raw, sizeof(raw), 0) == sizeof(raw));
    return fd;
}

void transfer(int endpoint, unsigned char status, int fd) {
    alignas(cmsghdr) unsigned char storage[CMSG_SPACE(sizeof(int))]{};
    iovec data{&status, 1};
    msghdr m{};
    m.msg_iov = &data;
    m.msg_iovlen = 1;
    m.msg_control = storage;
    m.msg_controllen = sizeof(storage);
    auto* part = CMSG_FIRSTHDR(&m);
    part->cmsg_level = SOL_SOCKET;
    part->cmsg_type = SCM_RIGHTS;
    part->cmsg_len = CMSG_LEN(sizeof(int));
    memcpy(CMSG_DATA(part), &fd, sizeof(int));
    assert(sendmsg(endpoint, &m, MSG_NOSIGNAL) == 1);
    close(fd);
}

void pixels(const std::vector<std::int32_t>& frame) {
    assert(frame.size() == 6 && frame[0] == 2 && frame[1] == 2);
    assert(uint32_t(frame[2]) == 0xff000000 && uint32_t(frame[3]) == 0xffffffff);
    assert(frame[4] == frame[3] && frame[5] == frame[2]);
}

void microphone() {
    using shiraz::audio_capture::MicrophoneChannel;
    int control[2];
    assert(socketpair(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0, control) == 0);
    char number[24];
    snprintf(number, sizeof(number), "%d", control[1]);
    setenv("SHIRAZ_MICROPHONE_FD", number, 1);
    MicrophoneChannel mic, rival;
    assert(!mic.open(48000, 0) && !mic.open(48000, 3) && !mic.open(1, 1));
    std::uint8_t samples[12]{};
    assert(mic.read(samples, sizeof(samples), 0) == -3);
    for (unsigned char channels : {2, 1}) {
        int stream[2];
        assert(socketpair(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0, stream) == 0);
        transfer(control[0], 1, stream[1]);
        assert(mic.open(48000, channels) && mic.active());
        assert(!rival.open(48000, 1));
        unsigned char request[5]{};
        const unsigned char expected[] = {0x80, 0xbb, 0, 0, channels};
        assert(recv(control[0], request, sizeof(request), MSG_DONTWAIT) == sizeof(request));
        assert(!memcmp(request, expected, sizeof(expected)));
        assert(mic.read(samples, sizeof(samples), 0) == 0);
        // A short read can split the left or right sample mid-byte. The
        // consumer must never see a partial frame or bytes from a prior mic.
        const std::uint8_t input[] = {channels, 2, 3, 4, 5, 6, 7, 8, 99};
        assert(write(stream[0], input, 1) == 1);
        assert(mic.read(samples, sizeof(samples), 20) == 0);
        assert(write(stream[0], input + 1, 8) == 8);
        assert(mic.read(samples, sizeof(samples), 20) == 8);
        assert(!memcmp(input, samples, 8));
        mic.stop();
        mic.stop();
        assert(!mic.active() && recv(stream[0], samples, 1, MSG_DONTWAIT) == 0);
        close(stream[0]);
    }
    const unsigned char absent = 0;
    assert(write(control[0], &absent, 1) == 1);
    assert(!mic.open(44100, 1) && !mic.active());
    unsetenv("SHIRAZ_MICROPHONE_FD");
    close(control[0]);
    close(control[1]);
    std::puts("MICROPHONE_CHANNEL_OK");
}
} // namespace

extern "C" int __wrap_ioctl(int, unsigned long op, ...) {
    va_list args;
    va_start(args, op);
    void* value = va_arg(args, void*);
    va_end(args);
    switch (op) {
    case VIDIOC_QUERYCAP: {
        auto* cap = static_cast<v4l2_capability*>(value);
        cap->capabilities = V4L2_CAP_DEVICE_CAPS | V4L2_CAP_VIDEO_CAPTURE;
        cap->device_caps =
            mode == Mode::Metadata
                ? V4L2_CAP_META_CAPTURE
                : V4L2_CAP_VIDEO_CAPTURE |
                      (mode == Mode::ReadOnly ? V4L2_CAP_READWRITE : V4L2_CAP_STREAMING);
        return 0;
    }
    case VIDIOC_S_FMT:
    case VIDIOC_G_FMT: {
        if (op == VIDIOC_S_FMT && mode == Mode::ReadOnly)
            return -1;
        auto& format = static_cast<v4l2_format*>(value)->fmt.pix;
        format.width = mode == Mode::InvalidSize ? 65535 : 2;
        format.height = 2;
        format.pixelformat = V4L2_PIX_FMT_YUYV;
        format.bytesperline = 4;
        format.sizeimage = sizeof(raw);
        return 0;
    }
    case VIDIOC_REQBUFS:
        static_cast<v4l2_requestbuffers*>(value)->count = 1;
        return 0;
    case VIDIOC_QUERYBUF:
        static_cast<v4l2_buffer*>(value)->length = sizeof(raw);
        return 0;
    case VIDIOC_QBUF:
        ++queued;
        return 0;
    case VIDIOC_DQBUF: {
        auto* buffer = static_cast<v4l2_buffer*>(value);
        buffer->bytesused = mode == Mode::BadBuffer ? sizeof(raw) + 1 : sizeof(raw);
        if (mode == Mode::Damaged)
            buffer->flags = V4L2_BUF_FLAG_ERROR;
        return 0;
    }
    case VIDIOC_STREAMON:
        ++starts;
        return 0;
    case VIDIOC_STREAMOFF:
        ++stops;
        return 0;
    default:
        assert(false);
        return -1;
    }
}

int main() {
    microphone();
    int pair[2];
    assert(socketpair(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0, pair) == 0);
    char text[24];
    snprintf(text, sizeof(text), "%d", pair[1]);
    setenv("SHIRAZ_CAMERA_FD", text, 1);
    std::thread host([&] {
        unsigned char command;
        assert(read(pair[0], &command, 1) == 1 && command == 255);
        unsigned char present = 2;
        assert(write(pair[0], &present, 1) == 1);
        assert(read(pair[0], &command, 1) == 1 && command == 254);
        present = 1;
        assert(write(pair[0], &present, 1) == 1);
        assert(read(pair[0], &command, 1) == 1 && command == 0);
        transfer(pair[0], 128, generated());
        assert(read(pair[0], &command, 1) == 1 && command == 1);
        transfer(pair[0], 131, generated());
        assert(read(pair[0], &command, 1) == 1 && command == 0);
        transfer(pair[0], 2, generated());
        assert(read(pair[0], &command, 1) == 1 && command == 0);
        present = 0;
        assert(write(pair[0], &present, 1) == 1);
    });
    CameraChannel channel;
    assert(channel.configured() && channel.status(false) == 2);
    assert(channel.status(true) == 1);
    int index = 0;
    bool portal = false;
    mode = Mode::Metadata;
    int first = channel.open(index, portal);
    assert(first >= 0 && index == 0 && !portal);
    assert(!V4l2Camera::open(first));
    assert(fcntl(first, F_GETFD) < 0 && errno == EBADF);
    ++index;
    mode = Mode::Streaming;
    int fd = channel.open(index, portal);
    assert(fd >= 0 && index == 3 && !portal && (fcntl(fd, F_GETFD) & FD_CLOEXEC));
    auto camera = V4l2Camera::open(fd);
    assert(camera && starts == 1 && stops == 0 && queued == 1);
    pixels(camera->read());
    mode = Mode::Damaged;
    assert(camera->read().empty());
    mode = Mode::BadBuffer;
    try {
        camera->read();
        assert(false);
    } catch (const std::runtime_error&) {
    }
    assert(queued == 4);
    mode = Mode::Streaming;
    pixels(camera->read());
    camera.reset();
    assert(stops == 1 && fcntl(fd, F_GETFD) < 0 && errno == EBADF);

    index = 0;
    fd = channel.open(index, portal);
    assert(portal && fd >= 0);
    close(fd);
    assert(channel.open(index, portal) < 0 && !portal);
    host.join();
    close(pair[0]);
    close(pair[1]);
    mode = Mode::InvalidSize;
    assert(!V4l2Camera::open(generated()));
    mode = Mode::ReadOnly;
    camera = V4l2Camera::open(generated());
    assert(camera);
    pixels(camera->read());
    camera.reset();
    assert(starts == 1 && stops == 1);
    puts("CAMERA_CHANNEL_V4L2_OK");
}

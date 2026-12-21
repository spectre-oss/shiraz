// SPDX-License-Identifier: GPL-3.0-only
#include "v4l2_camera.hpp"
#include <linux/videodev2.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <fcntl.h>
#include <unistd.h>
#include <poll.h>
#include <cerrno>
#include <iterator>
#include <stdexcept>

namespace shiraz::video_capture {
namespace {
using CameraFormat = CameraFrame::Format;
int call(int fd, unsigned long request, void* value) {
    int r;
    do {
        r = ioctl(fd, request, value);
    } while (r < 0 && errno == EINTR);
    return r;
}

} // namespace

bool V4l2Camera::configure() {
    // A V4L2 driver can substitute a native format when the requested one
    // isn't supported. Only accept substitutions the pixel converter handles.
    static constexpr struct {
        uint32_t fourcc;
        CameraFormat format;
    } supported[] = {
        {V4L2_PIX_FMT_MJPEG, CameraFormat::Jpeg},  {V4L2_PIX_FMT_YUYV, CameraFormat::Yuyv},
        {V4L2_PIX_FMT_UYVY, CameraFormat::Uyvy},   {V4L2_PIX_FMT_NV12, CameraFormat::Nv12},
        {V4L2_PIX_FMT_YUV420, CameraFormat::I420}, {V4L2_PIX_FMT_RGB24, CameraFormat::Rgb},
        {V4L2_PIX_FMT_BGR24, CameraFormat::Bgr},   {V4L2_PIX_FMT_JPEG, CameraFormat::Jpeg},
    };
    for (size_t i = 0; i <= std::size(supported); ++i) {
        v4l2_format f{};
        f.type = V4L2_BUF_TYPE_VIDEO_CAPTURE;
        auto& pixels = f.fmt.pix;
        pixels.width = 640;
        pixels.height = 480;
        bool current = i == std::size(supported);
        if (!current)
            pixels.pixelformat = supported[i].fourcc;
        pixels.field = V4L2_FIELD_ANY;
        if (call(fd_, current ? VIDIOC_G_FMT : VIDIOC_S_FMT, &f) < 0 || !pixels.width ||
            !pixels.height || pixels.width > 1920 || pixels.height > 1080 ||
            pixels.bytesperline > maxFrameBytes || pixels.sizeimage > maxFrameBytes)
            continue;
        for (const auto& actual : supported) {
            if (actual.fourcc == pixels.pixelformat) {
                width_ = int(pixels.width);
                height_ = int(pixels.height);
                stride_ = int(pixels.bytesperline);
                format_ = actual.format;
                imageBytes_ = pixels.sizeimage;
                return true;
            }
        }
    }
    return false;
}

std::unique_ptr<V4l2Camera> V4l2Camera::open(int fd) {
    if (fd < 0)
        return {};
    auto camera = std::unique_ptr<V4l2Camera>(new V4l2Camera(fd));
    v4l2_capability cap{};
    if (call(fd, VIDIOC_QUERYCAP, &cap) < 0)
        return {};
    unsigned caps = cap.capabilities & V4L2_CAP_DEVICE_CAPS ? cap.device_caps : cap.capabilities;
    if (!(caps & V4L2_CAP_VIDEO_CAPTURE) || !(caps & (V4L2_CAP_STREAMING | V4L2_CAP_READWRITE)) ||
        !camera->configure() || !camera->start(caps))
        return {};
    return camera;
}

bool V4l2Camera::start(unsigned caps) {
    const int mode = fcntl(fd_, F_GETFL);
    if (mode < 0)
        return false;
    const int protection = (mode & O_ACCMODE) == O_RDONLY ? PROT_READ : PROT_READ | PROT_WRITE;
    v4l2_requestbuffers request{};
    request.count = 4;
    request.type = V4L2_BUF_TYPE_VIDEO_CAPTURE;
    request.memory = V4L2_MEMORY_MMAP;
    if (!(caps & V4L2_CAP_STREAMING) || call(fd_, VIDIOC_REQBUFS, &request) < 0) {
        if (!(caps & V4L2_CAP_READWRITE) || !imageBytes_)
            return false;
        bytes_.resize(imageBytes_);
        return true;
    }
    if (!request.count || request.count > 16)
        return false;
    buffers_.reserve(request.count);
    for (unsigned n = 0; n < request.count; n++) {
        v4l2_buffer b{};
        b.type = request.type;
        b.memory = request.memory;
        b.index = n;
        if (call(fd_, VIDIOC_QUERYBUF, &b) < 0 || !b.length || b.length > maxFrameBytes)
            return false;
        void* memory = mmap(nullptr, b.length, protection, MAP_SHARED, fd_, b.m.offset);
        if (memory == MAP_FAILED)
            return false;
        buffers_.push_back({memory, b.length});
        if (call(fd_, VIDIOC_QBUF, &b) < 0)
            return false;
    }
    int type = V4L2_BUF_TYPE_VIDEO_CAPTURE;
    streaming_ = call(fd_, VIDIOC_STREAMON, &type) >= 0;
    return streaming_;
}

V4l2Camera::~V4l2Camera() {
    if (streaming_) {
        int type = V4L2_BUF_TYPE_VIDEO_CAPTURE;
        call(fd_, VIDIOC_STREAMOFF, &type);
    }
    for (const auto& buffer : buffers_)
        munmap(buffer.data, buffer.size);
    ::close(fd_);
}

std::vector<std::int32_t> V4l2Camera::read() {
    pollfd waiting{fd_, POLLIN, 0};
    auto status = poll(&waiting, 1, 200);
    if (!status || (status < 0 && errno == EINTR))
        return {};
    if (status < 0 || (waiting.revents & (POLLERR | POLLHUP | POLLNVAL)))
        throw std::runtime_error("Camera disconnected");
    if (!streaming_) {
        ssize_t size = ::read(fd_, bytes_.data(), bytes_.size());
        if (size < 0 && (errno == EAGAIN || errno == EINTR))
            return {};
        if (size <= 0)
            throw std::runtime_error("Camera read failed");
        return cameraPixels(format_, bytes_.data(), size_t(size), width_, height_, stride_);
    }
    v4l2_buffer b{};
    b.type = V4L2_BUF_TYPE_VIDEO_CAPTURE;
    b.memory = V4L2_MEMORY_MMAP;
    if (call(fd_, VIDIOC_DQBUF, &b) < 0) {
        if (errno == EAGAIN || errno == EIO)
            return {};
        throw std::runtime_error("Camera dequeue failed");
    }
    if (b.index >= buffers_.size())
        throw std::runtime_error("Invalid camera buffer");
    std::vector<std::int32_t> pixels;
    try {
        if (b.bytesused > buffers_[b.index].size)
            throw std::runtime_error("Invalid camera length");
        if (b.bytesused && !(b.flags & V4L2_BUF_FLAG_ERROR)) {
            const auto* bytes = static_cast<const unsigned char*>(buffers_[b.index].data);
            pixels = cameraPixels(format_, bytes, b.bytesused, width_, height_, stride_);
        }
    } catch (...) {
        call(fd_, VIDIOC_QBUF, &b);
        throw;
    }
    if (call(fd_, VIDIOC_QBUF, &b) < 0)
        throw std::runtime_error("Cannot requeue camera buffer");
    return pixels;
}
} // namespace shiraz::video_capture

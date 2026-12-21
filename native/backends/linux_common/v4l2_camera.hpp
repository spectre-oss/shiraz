// SPDX-License-Identifier: GPL-3.0-only
#pragma once
#include "camera_frame.hpp"
#include <memory>

namespace shiraz::video_capture {
// Owns a single, already authorized capture endpoint and all its mappings.
class V4l2Camera {
  public:
    static std::unique_ptr<V4l2Camera> open(int fd);
    ~V4l2Camera();
    V4l2Camera(const V4l2Camera&) = delete;
    V4l2Camera& operator=(const V4l2Camera&) = delete;

    int width() const {
        return width_;
    }
    int height() const {
        return height_;
    }
    std::vector<std::int32_t> read();

  private:
    struct Buffer {
        void* data;
        size_t size;
    };
    explicit V4l2Camera(int fd) : fd_(fd) {}
    bool configure();
    bool start(unsigned caps);
    int fd_ = -1;
    int width_ = 0, height_ = 0, stride_ = 0;
    CameraFrame::Format format_{};
    bool streaming_ = false;
    size_t imageBytes_ = 0;
    std::vector<Buffer> buffers_;
    std::vector<std::uint8_t> bytes_;
};
} // namespace shiraz::video_capture

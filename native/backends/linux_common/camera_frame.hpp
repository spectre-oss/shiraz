// SPDX-License-Identifier: GPL-3.0-only
#pragma once
#include <cstddef>
#include <cstdint>
#include <vector>

namespace shiraz::video_capture {
inline constexpr std::size_t maxFrameBytes = 16u * 1024 * 1024;
// Packed or normalized planar raw pixels, or a single MJPEG image.
struct CameraFrame {
    enum class Format { Rgb, Bgr, Rgbx, Bgrx, Yuyv, Uyvy, Nv12, I420, Jpeg };
    Format format{};
    int width = 0, height = 0, stride = 0;
    std::vector<std::uint8_t> bytes;
};

struct CameraPlane {
    const std::uint8_t* data;
    std::size_t size;
    int stride;
};

// Copy before PipeWire recycles the buffer. Chroma may have independent padding.
bool copyPlanes(CameraFrame& frame, const CameraPlane* planes, std::size_t count);

// [width, height, ...ARGB pixels] for NativeCapture.
std::vector<std::int32_t> cameraPixels(CameraFrame::Format format, const std::uint8_t* bytes,
                                       std::size_t size, int width, int height, int stride);
} // namespace shiraz::video_capture

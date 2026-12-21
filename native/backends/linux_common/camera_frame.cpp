// SPDX-License-Identifier: GPL-3.0-only
#include "camera_frame.hpp"
#include <csetjmp>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <jpeglib.h>
#include <memory>
#include <stdexcept>

namespace shiraz::video_capture {
using CameraFormat = CameraFrame::Format;

bool copyPlanes(CameraFrame& frame, const CameraPlane* planes, size_t count) {
    if (!planes || !count || frame.width <= 0 || frame.width > 1920 || frame.height <= 0 ||
        frame.height > 1080)
        return false;
    if (count == 1) {
        const auto& plane = planes[0];
        if (!plane.data || !plane.size || plane.size > maxFrameBytes)
            return false;
        frame.bytes.assign(plane.data, plane.data + plane.size);
        frame.stride = plane.stride;
        return true;
    }
    const bool nv12 = frame.format == CameraFormat::Nv12;
    const size_t expected = nv12 ? 2 : frame.format == CameraFormat::I420 ? 3 : 0;
    if (count != expected || frame.width % 2 || frame.height % 2)
        return false;
    const size_t width = frame.width, height = frame.height;
    const size_t rowBytes[] = {width, nv12 ? width : width / 2, width / 2};
    const size_t rows[] = {height, height / 2, height / 2};
    size_t strides[3]{};
    for (size_t i = 0; i < count; ++i) {
        const auto& p = planes[i];
        if (!p.data || p.stride < 0 || p.size > maxFrameBytes)
            return false;
        strides[i] = p.stride ? size_t(p.stride) : rowBytes[i];
        if (strides[i] < rowBytes[i] || strides[i] > p.size / rows[i])
            return false;
    }
    frame.stride = int(width);
    frame.bytes.resize(width * (height + height / 2));
    auto* out = frame.bytes.data();
    for (size_t i = 0; i < count; ++i) {
        for (size_t y = 0; y < rows[i]; ++y) {
            std::memcpy(out, planes[i].data + y * strides[i], rowBytes[i]);
            out += rowBytes[i];
        }
    }
    return true;
}

namespace {
struct JpegError {
    jpeg_error_mgr base;
    jmp_buf jump;
};

void jpegError(j_common_ptr c) {
    longjmp(reinterpret_cast<JpegError*>(c->err)->jump, 1);
}

std::vector<std::int32_t> decodeJpeg(const unsigned char* bytes, size_t length) {
    jpeg_decompress_struct decoder{};
    JpegError failure{};
    decoder.err = jpeg_std_error(&failure.base);
    failure.base.error_exit = jpegError;
    // libjpeg reports malformed frames via longjmp. Keep the allocation
    // valid for cleanup even when decoding fails after several scanlines.
    unsigned char* volatile raw = nullptr;
    if (setjmp(failure.jump)) {
        std::free(raw);
        jpeg_destroy_decompress(&decoder);
        throw std::runtime_error("Invalid camera JPEG frame");
    }
    jpeg_create_decompress(&decoder);
    jpeg_mem_src(&decoder, bytes, length);
    jpeg_read_header(&decoder, TRUE);
    if (!decoder.image_width || !decoder.image_height || decoder.image_width > 1920 ||
        decoder.image_height > 1080) {
        jpeg_destroy_decompress(&decoder);
        throw std::runtime_error("Camera frame dimensions exceed limit");
    }
    decoder.out_color_space = JCS_RGB;
    jpeg_start_decompress(&decoder);
    int w = decoder.output_width, h = decoder.output_height;
    size_t stride = size_t(w) * 3;
    raw = static_cast<unsigned char*>(std::malloc(stride * h));
    if (!raw) {
        jpeg_destroy_decompress(&decoder);
        throw std::bad_alloc();
    }
    while (decoder.output_scanline < decoder.output_height) {
        JSAMPROW row = raw + decoder.output_scanline * stride;
        jpeg_read_scanlines(&decoder, &row, 1);
    }
    jpeg_finish_decompress(&decoder);
    jpeg_destroy_decompress(&decoder);
    std::unique_ptr<unsigned char, decltype(&std::free)> decoded(raw, std::free);
    std::vector<std::int32_t> out(size_t(w) * h + 2);
    out[0] = w;
    out[1] = h;
    for (int i = 0; i < w * h; i++) {
        out[size_t(i) + 2] =
            std::int32_t(0xff000000u | unsigned(decoded.get()[3 * i]) << 16 |
                         unsigned(decoded.get()[3 * i + 1]) << 8 | decoded.get()[3 * i + 2]);
    }
    return out;
}

int clamp(int n) {
    return n < 0 ? 0 : n > 255 ? 255 : n;
}

std::int32_t yuv(int y, int u, int v) {
    int c = y - 16, d = u - 128, e = v - 128;
    return std::int32_t(0xff000000u | unsigned(clamp((298 * c + 409 * e + 128) >> 8)) << 16 |
                        unsigned(clamp((298 * c - 100 * d - 208 * e + 128) >> 8)) << 8 |
                        unsigned(clamp((298 * c + 516 * d + 128) >> 8)));
}

} // namespace

std::vector<std::int32_t> cameraPixels(CameraFormat format, const uint8_t* bytes, size_t size,
                                       int width, int height, int stride) {
    if (!bytes || !size || size > maxFrameBytes || width < 1 || width > 1920 || height < 1 ||
        height > 1080)
        throw std::runtime_error("Invalid camera frame");
    if (format == CameraFormat::Jpeg)
        return decodeJpeg(bytes, size);
    const bool rgb = format == CameraFormat::Rgb || format == CameraFormat::Rgbx;
    const bool bgr = format == CameraFormat::Bgr || format == CameraFormat::Bgrx;
    const bool planar = format == CameraFormat::Nv12 || format == CameraFormat::I420;
    const int step = (format == CameraFormat::Rgbx || format == CameraFormat::Bgrx) ? 4
                     : (rgb || bgr)                                                 ? 3
                     : planar                                                       ? 1
                                                                                    : 2;
    if (!stride)
        stride = width * step;
    if (stride < width * step || size_t(stride) > size / height || (!(rgb || bgr) && width % 2) ||
        (planar && (height % 2 || stride % 2 || size_t(stride) > size / (height + height / 2))))
        throw std::runtime_error("Invalid camera frame stride or buffer size");
    std::vector<std::int32_t> pixels(size_t(width) * height + 2);
    pixels[0] = width;
    pixels[1] = height;
    for (int y = 0; y < height; ++y) {
        const uint8_t* row = bytes + size_t(y) * stride;
        auto* out = pixels.data() + 2 + size_t(y) * width;
        if (rgb || bgr) {
            for (int x = 0; x < width; ++x, row += step)
                out[x] = std::int32_t(0xff000000u | unsigned(row[bgr ? 2 : 0]) << 16 |
                                      unsigned(row[1]) << 8 | row[bgr ? 0 : 2]);
        } else if (planar) {
            const uint8_t* chroma = bytes + size_t(stride) * height;
            const bool nv12 = format == CameraFormat::Nv12;
            const uint8_t* u = chroma + size_t(y / 2) * (nv12 ? stride : stride / 2);
            const uint8_t* v = u + (nv12 ? 1 : size_t(stride / 2) * (height / 2));
            for (int x = 0; x < width; x += 2) {
                const int k = nv12 ? x : x / 2;
                out[x] = yuv(row[x], u[k], v[k]);
                out[x + 1] = yuv(row[x + 1], u[k], v[k]);
            }
        } else {
            const int luma = format == CameraFormat::Uyvy ? 1 : 0;
            for (int x = 0; x < width; x += 2, row += 4) {
                out[x] = yuv(row[luma], row[1 - luma], row[3 - luma]);
                out[x + 1] = yuv(row[2 + luma], row[1 - luma], row[3 - luma]);
            }
        }
    }
    return pixels;
}
} // namespace shiraz::video_capture

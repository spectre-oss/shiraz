// SPDX-License-Identifier: GPL-3.0-only
#include "../../native/backends/linux_common/camera_frame.hpp"
#include <cassert>
#include <cstdio>
#include <cstdlib>
#include <jpeglib.h>
#include <stdexcept>

namespace {
using namespace shiraz::video_capture;
using Format = CameraFrame::Format;

void checkRaw(Format format, const std::vector<uint8_t>& data, int stride) {
    auto pixels = cameraPixels(format, data.data(), data.size(), 2, 2, stride);
    assert(pixels.size() == 6 && pixels[0] == 2 && pixels[1] == 2);
    assert(uint32_t(pixels[2]) == 0xff000000 && uint32_t(pixels[3]) == 0xffffffff);
    assert(pixels[4] == pixels[3] && pixels[5] == pixels[2]);
}

void checkPlanes() {
    // All planes have their own stride. Padding must not become image data.
    const uint8_t y[] = {16, 235, 12, 13, 235, 16, 14, 15};
    const uint8_t u[] = {128, 128, 255};
    const uint8_t v[] = {128, 0};
    CameraPlane planes[] = {{y, sizeof(y), 4}, {u, sizeof(u), 3}, {v, sizeof(v), 2}};
    CameraFrame frame;
    frame.width = frame.height = 2;
    frame.format = Format::Nv12;
    assert(copyPlanes(frame, planes, 2));
    checkRaw(frame.format, frame.bytes, frame.stride);
    frame.format = Format::I420;
    assert(copyPlanes(frame, planes, 3));
    checkRaw(frame.format, frame.bytes, frame.stride);
    assert(!copyPlanes(frame, planes, 2));
    planes[2].size = 0;
    assert(!copyPlanes(frame, planes, 3));
    planes[2].size = 2;
    planes[1].stride = -1;
    assert(!copyPlanes(frame, planes, 3));
    assert(!copyPlanes(frame, nullptr, 1));
    CameraPlane large{y, maxFrameBytes + 1, 4};
    assert(!copyPlanes(frame, &large, 1));
}

void checkJpeg() {
    jpeg_compress_struct encoder{};
    jpeg_error_mgr errors{};
    encoder.err = jpeg_std_error(&errors);
    jpeg_create_compress(&encoder);
    unsigned char* compressed = nullptr;
    unsigned long length = 0;
    jpeg_mem_dest(&encoder, &compressed, &length);
    encoder.image_width = 2;
    encoder.image_height = 1;
    encoder.input_components = 3;
    encoder.in_color_space = JCS_RGB;
    jpeg_set_defaults(&encoder);
    jpeg_start_compress(&encoder, TRUE);
    JSAMPLE red[] = {255, 0, 0, 255, 0, 0};
    JSAMPROW row = red;
    jpeg_write_scanlines(&encoder, &row, 1);
    jpeg_finish_compress(&encoder);
    jpeg_destroy_compress(&encoder);
    auto pixels = cameraPixels(Format::Jpeg, compressed, length, 2, 1, 0);
    std::free(compressed);
    assert(pixels.size() == 4 && pixels[0] == 2 && pixels[1] == 1);
    assert((uint32_t(pixels[2]) >> 16) >= 0xfff0 && (pixels[2] & 0xffff) < 0x1010);
}

void reject(Format f, size_t size, int width, int height, int stride) {
    const uint8_t test[16] = {};
    try {
        cameraPixels(f, test, size, width, height, stride);
        assert(false);
    } catch (const std::runtime_error&) {
    }
}
} // namespace

int main() {
    checkRaw(Format::Yuyv, {16, 128, 235, 128, 235, 128, 16, 128}, 0);
    checkRaw(Format::Uyvy, {128, 16, 128, 235, 128, 235, 128, 16}, 4);
    checkRaw(Format::Rgb, {0, 0, 0, 255, 255, 255, 4, 5, 255, 255, 255, 0, 0, 0, 6, 7}, 8);
    for (auto format : {Format::Rgb, Format::Bgr, Format::Rgbx, Format::Bgrx}) {
        const uint8_t data[] = {12, 34, 56, 78};
        auto pixel = cameraPixels(format, data, sizeof(data), 1, 1, 4);
        const bool rgb = format == Format::Rgb || format == Format::Rgbx;
        assert(uint32_t(pixel[2]) == (rgb ? 0xff0c2238u : 0xff38220cu));
    }
    checkPlanes();
    checkJpeg();
    reject(Format::Jpeg, 16, 2, 2, 0);
    reject(Format::I420, 5, 2, 2, 2);
    reject(Format::Nv12, 8, 2, 3, 2);
    reject(Format::Rgb, 16, 2, 2, 5);
    reject(Format::Yuyv, 16, 3, 2, 6);
    reject(Format::Bgr, 16, 2, 2, -1);
    reject(Format::Bgr, 16, 1921, 1, 0);
    std::puts("CAMERA_FRAME_OK");
}

// SPDX-License-Identifier: GPL-3.0-only
// macOS VP8 software decoder backed by pinned in-tree libvpx, outputting
// IOSurface-backed kCVPixelFormatType_32BGRA CVPixelBuffer frames.

#include "shiraz/darwin/vp8_codec.hpp"

#include <CoreFoundation/CoreFoundation.h>
#include <algorithm>
#include <cstdio>
#include <cstring>
#include <new>
#include <vpx/vp8dx.h>
#include <vpx/vpx_decoder.h>

namespace {

constexpr int kMaxVideoDimension = 8192;
constexpr int64_t kMaxVideoPixels = 16LL * 1024 * 1024;
constexpr size_t kMaxPacketBytes = 16u * 1024u * 1024u;

struct Vp8DecoderState {
    vpx_codec_ctx_t ctx{};
    bool initialized = false;
    int width = 0;
    int height = 0;
};

void writeError(char* err, size_t err_cap, const char* msg) {
    if (!err || err_cap == 0)
        return;
    std::snprintf(err, err_cap, "%s", msg ? msg : "unknown VP8 error");
}

void writeCodecError(char* err, size_t err_cap, const char* prefix, vpx_codec_ctx_t* ctx,
                     vpx_codec_err_t code) {
    if (!err || err_cap == 0)
        return;
    const char* errStr = vpx_codec_err_to_string(code);
    const char* detail = ctx ? vpx_codec_error_detail(ctx) : nullptr;
    if (detail && *detail) {
        std::snprintf(err, err_cap, "%s: %s (%s)", prefix, errStr ? errStr : "error", detail);
    } else {
        std::snprintf(err, err_cap, "%s: %s", prefix, errStr ? errStr : "error");
    }
}

uint8_t clampByte(int value) {
    if (value < 0)
        return 0;
    if (value > 255)
        return 255;
    return static_cast<uint8_t>(value);
}

bool validDimensions(int width, int height) {
    return width >= 1 && height >= 1 && width <= kMaxVideoDimension &&
           height <= kMaxVideoDimension && int64_t(width) * height <= kMaxVideoPixels;
}

bool initCodec(Vp8DecoderState* state, char* err, size_t err_cap) {
    vpx_codec_iface_t* iface = vpx_codec_vp8_dx();
    if (!iface) {
        writeError(err, err_cap, "libvpx VP8 decoder interface unavailable");
        return false;
    }
    vpx_codec_dec_cfg_t cfg{};
    cfg.threads = 2;
    cfg.w = static_cast<unsigned int>(state->width);
    cfg.h = static_cast<unsigned int>(state->height);
    vpx_codec_err_t res = vpx_codec_dec_init(&state->ctx, iface, &cfg, 0);
    if (res != VPX_CODEC_OK) {
        writeCodecError(err, err_cap, "vpx_codec_dec_init failed", nullptr, res);
        state->initialized = false;
        return false;
    }
    state->initialized = true;
    return true;
}

CVPixelBufferRef createBgraPixelBuffer(const vpx_image_t* img, char* err, size_t err_cap) {
    if (!img) {
        writeError(err, err_cap, "Null libvpx image frame");
        return nullptr;
    }
    if (img->fmt != VPX_IMG_FMT_I420 && img->fmt != VPX_IMG_FMT_YV12) {
        writeError(err, err_cap, "Unsupported VP8 pixel format (expected I420/YV12)");
        return nullptr;
    }
    if (img->d_w == 0 || img->d_h == 0 ||
        img->d_w > static_cast<unsigned int>(kMaxVideoDimension) ||
        img->d_h > static_cast<unsigned int>(kMaxVideoDimension) ||
        int64_t(img->d_w) * int64_t(img->d_h) > kMaxVideoPixels) {
        writeError(err, err_cap, "Decoded VP8 frame dimensions exceed supported bounds");
        return nullptr;
    }

    const int w = static_cast<int>(img->d_w);
    const int h = static_cast<int>(img->d_h);

    CFDictionaryRef emptyDict =
        CFDictionaryCreate(kCFAllocatorDefault, nullptr, nullptr, 0, &kCFTypeDictionaryKeyCallBacks,
                           &kCFTypeDictionaryValueCallBacks);
    if (!emptyDict) {
        writeError(err, err_cap, "CFDictionaryCreate failed");
        return nullptr;
    }
    const void* keys[1] = {kCVPixelBufferIOSurfacePropertiesKey};
    const void* vals[1] = {emptyDict};
    CFDictionaryRef attrs =
        CFDictionaryCreate(kCFAllocatorDefault, keys, vals, 1, &kCFTypeDictionaryKeyCallBacks,
                           &kCFTypeDictionaryValueCallBacks);
    CFRelease(emptyDict);
    if (!attrs) {
        writeError(err, err_cap, "CFDictionaryCreate attrs failed");
        return nullptr;
    }

    CVPixelBufferRef buf = nullptr;
    CVReturn status =
        CVPixelBufferCreate(kCFAllocatorDefault, static_cast<size_t>(w), static_cast<size_t>(h),
                            kCVPixelFormatType_32BGRA, attrs, &buf);
    CFRelease(attrs);
    if (status != kCVReturnSuccess || !buf) {
        writeError(err, err_cap, "CVPixelBufferCreate failed");
        return nullptr;
    }
    if (!CVPixelBufferGetIOSurface(buf)) {
        CVPixelBufferRelease(buf);
        writeError(err, err_cap, "CVPixelBuffer missing IOSurface backing");
        return nullptr;
    }
    if (CVPixelBufferLockBaseAddress(buf, 0) != kCVReturnSuccess) {
        CVPixelBufferRelease(buf);
        writeError(err, err_cap, "CVPixelBufferLockBaseAddress failed");
        return nullptr;
    }

    const uint8_t* yPlane = img->planes[VPX_PLANE_Y];
    const int yStride = img->stride[VPX_PLANE_Y];
    const bool isYv12 = (img->fmt == VPX_IMG_FMT_YV12);
    const uint8_t* uPlane = img->planes[isYv12 ? VPX_PLANE_V : VPX_PLANE_U];
    const uint8_t* vPlane = img->planes[isYv12 ? VPX_PLANE_U : VPX_PLANE_V];
    const int uStride = img->stride[isYv12 ? VPX_PLANE_V : VPX_PLANE_U];
    const int vStride = img->stride[isYv12 ? VPX_PLANE_U : VPX_PLANE_V];

    auto* dstBase = static_cast<uint8_t*>(CVPixelBufferGetBaseAddress(buf));
    const size_t dstStride = CVPixelBufferGetBytesPerRow(buf);
    if (!yPlane || !uPlane || !vPlane || !dstBase || dstStride < static_cast<size_t>(w) * 4) {
        CVPixelBufferUnlockBaseAddress(buf, 0);
        CVPixelBufferRelease(buf);
        writeError(err, err_cap, "Invalid VP8 plane pointers or BGRA stride");
        return nullptr;
    }

    for (int row = 0; row < h; ++row) {
        const uint8_t* yRow = yPlane + static_cast<ptrdiff_t>(row) * yStride;
        const int uvRowIdx = row >> 1;
        const uint8_t* uRow = uPlane + static_cast<ptrdiff_t>(uvRowIdx) * uStride;
        const uint8_t* vRow = vPlane + static_cast<ptrdiff_t>(uvRowIdx) * vStride;
        uint8_t* dstRow = dstBase + static_cast<size_t>(row) * dstStride;
        for (int col = 0; col < w; ++col) {
            const int uvCol = col >> 1;
            const int c = static_cast<int>(yRow[col]) - 16;
            const int d = static_cast<int>(uRow[uvCol]) - 128;
            const int e = static_cast<int>(vRow[uvCol]) - 128;
            const uint8_t r = clampByte((298 * c + 409 * e + 128) >> 8);
            const uint8_t g = clampByte((298 * c - 100 * d - 208 * e + 128) >> 8);
            const uint8_t b = clampByte((298 * c + 516 * d + 128) >> 8);
            uint8_t* px = dstRow + static_cast<size_t>(col) * 4;
            px[0] = b;
            px[1] = g;
            px[2] = r;
            px[3] = 0xff;
        }
    }

    CVPixelBufferUnlockBaseAddress(buf, 0);
    return buf;
}

} // namespace

extern "C" bool shiraz_vp8_available() {
    return vpx_codec_vp8_dx() != nullptr;
}

extern "C" void* shiraz_vp8_open(int width, int height) {
    if (!validDimensions(width, height))
        return nullptr;
    auto* state = new (std::nothrow) Vp8DecoderState;
    if (!state)
        return nullptr;
    state->width = width;
    state->height = height;
    if (!initCodec(state, nullptr, 0)) {
        delete state;
        return nullptr;
    }
    return state;
}

extern "C" int shiraz_vp8_decode(void* handle, const uint8_t* data, size_t size,
                                 CVPixelBufferRef* out_frames, int max_frames, char* err,
                                 size_t err_cap) {
    auto* state = static_cast<Vp8DecoderState*>(handle);
    if (!state || !state->initialized) {
        writeError(err, err_cap, "Invalid VP8 decoder state");
        return -1;
    }
    if (!data || size == 0 || size > kMaxPacketBytes) {
        writeError(err, err_cap, "Invalid VP8 packet size");
        return -1;
    }
    if (!out_frames || max_frames < 1) {
        writeError(err, err_cap, "Invalid VP8 output frame array");
        return -1;
    }

    vpx_codec_err_t res =
        vpx_codec_decode(&state->ctx, data, static_cast<unsigned int>(size), nullptr, 0);
    if (res != VPX_CODEC_OK) {
        writeCodecError(err, err_cap, "libvpx VP8 decode failed", &state->ctx, res);
        return -1;
    }

    int count = 0;
    vpx_codec_iter_t iter = nullptr;
    while (const vpx_image_t* img = vpx_codec_get_frame(&state->ctx, &iter)) {
        if (count >= max_frames) {
            for (int i = 0; i < count; ++i)
                CVPixelBufferRelease(out_frames[i]);
            writeError(err, err_cap, "VP8 output frame batch exceeded capacity");
            return -1;
        }
        CVPixelBufferRef buf = createBgraPixelBuffer(img, err, err_cap);
        if (!buf) {
            for (int i = 0; i < count; ++i)
                CVPixelBufferRelease(out_frames[i]);
            return -1;
        }
        out_frames[count++] = buf;
    }
    return count;
}

extern "C" int shiraz_vp8_flush(void* handle, char* err, size_t err_cap) {
    auto* state = static_cast<Vp8DecoderState*>(handle);
    if (!state) {
        writeError(err, err_cap, "Invalid VP8 decoder handle");
        return -1;
    }
    if (state->initialized) {
        vpx_codec_destroy(&state->ctx);
        state->initialized = false;
        std::memset(&state->ctx, 0, sizeof(state->ctx));
    }
    return initCodec(state, err, err_cap) ? 0 : -1;
}

extern "C" void shiraz_vp8_close(void* handle) {
    auto* state = static_cast<Vp8DecoderState*>(handle);
    if (!state)
        return;
    if (state->initialized) {
        vpx_codec_destroy(&state->ctx);
        state->initialized = false;
    }
    delete state;
}

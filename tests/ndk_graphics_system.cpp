// SPDX-License-Identifier: GPL-3.0-only
#include "shiraz/android_bitmap.h"
#include "shiraz/hardware_buffer.h"
#include "shiraz/ndk/imagedecoder.h"
#include "shiraz/ndk/surface_control.h"
#include "shiraz/ndk/system_services.h"
#include <cassert>
#include <cmath>
#include <cstdio>
#include <cstring>
#include <limits>
#include <string>
#include <unistd.h>
#include <vector>

namespace {
bool collect_bytes(void* ctx, const void* data, size_t size) {
    auto* out = static_cast<std::vector<uint8_t>*>(ctx);
    const auto* p = static_cast<const uint8_t*>(data);
    out->insert(out->end(), p, p + size);
    return true;
}

void write_le32(std::vector<uint8_t>& v, uint32_t x) {
    v.push_back(static_cast<uint8_t>(x & 0xff));
    v.push_back(static_cast<uint8_t>((x >> 8) & 0xff));
    v.push_back(static_cast<uint8_t>((x >> 16) & 0xff));
    v.push_back(static_cast<uint8_t>((x >> 24) & 0xff));
}

void write_u16_ord(std::vector<uint8_t>& v, uint16_t x, bool little) {
    if (little) {
        v.push_back(static_cast<uint8_t>(x & 0xff));
        v.push_back(static_cast<uint8_t>((x >> 8) & 0xff));
    } else {
        v.push_back(static_cast<uint8_t>((x >> 8) & 0xff));
        v.push_back(static_cast<uint8_t>(x & 0xff));
    }
}

void write_u32_ord(std::vector<uint8_t>& v, uint32_t x, bool little) {
    if (little) {
        write_le32(v, x);
    } else {
        v.push_back(static_cast<uint8_t>((x >> 24) & 0xff));
        v.push_back(static_cast<uint8_t>((x >> 16) & 0xff));
        v.push_back(static_cast<uint8_t>((x >> 8) & 0xff));
        v.push_back(static_cast<uint8_t>(x & 0xff));
    }
}

std::vector<uint8_t> make_exif_app1(int orientation, bool little) {
    std::vector<uint8_t> tiff;
    tiff.push_back(little ? 'I' : 'M');
    tiff.push_back(little ? 'I' : 'M');
    write_u16_ord(tiff, 0x002Au, little);
    write_u32_ord(tiff, 8u, little);
    write_u16_ord(tiff, 1u, little);
    write_u16_ord(tiff, 0x0112u, little);
    write_u16_ord(tiff, 3u, little);
    write_u32_ord(tiff, 1u, little);
    write_u16_ord(tiff, static_cast<uint16_t>(orientation), little);
    write_u16_ord(tiff, 0u, little);
    write_u32_ord(tiff, 0u, little);

    std::vector<uint8_t> seg;
    seg.push_back(0xFF);
    seg.push_back(0xE1);
    uint16_t seg_len = static_cast<uint16_t>(2 + 6 + tiff.size());
    seg.push_back(static_cast<uint8_t>(seg_len >> 8));
    seg.push_back(static_cast<uint8_t>(seg_len & 0xff));
    const char hdr[] = {'E', 'x', 'i', 'f', '\0', '\0'};
    seg.insert(seg.end(), hdr, hdr + 6);
    seg.insert(seg.end(), tiff.begin(), tiff.end());
    return seg;
}

std::vector<uint8_t> inject_app1_after_soi(const std::vector<uint8_t>& jpeg,
                                           const std::vector<uint8_t>& segment) {
    assert(jpeg.size() >= 2 && jpeg[0] == 0xFF && jpeg[1] == 0xD8);
    std::vector<uint8_t> out;
    out.reserve(jpeg.size() + segment.size());
    out.insert(out.end(), jpeg.begin(), jpeg.begin() + 2);
    out.insert(out.end(), segment.begin(), segment.end());
    out.insert(out.end(), jpeg.begin() + 2, jpeg.end());
    return out;
}

std::vector<uint8_t> make_xmp_app1() {
    const char prefix[] = "http://ns.adobe.com/xap/1.0/\0<x/>";
    std::vector<uint8_t> seg;
    seg.push_back(0xFF);
    seg.push_back(0xE1);
    uint16_t seg_len = static_cast<uint16_t>(2 + sizeof(prefix) - 1);
    seg.push_back(static_cast<uint8_t>(seg_len >> 8));
    seg.push_back(static_cast<uint8_t>(seg_len & 0xff));
    seg.insert(seg.end(), prefix, prefix + sizeof(prefix) - 1);
    return seg;
}

int classify_corner(const uint8_t* px) {
    // 0: Red (255,0,0), 1: Green (0,255,0), 2: Blue (0,0,255), 3: White (255,255,255)
    bool r = px[0] > 180;
    bool g = px[1] > 180;
    bool b = px[2] > 180;
    if (r && !g && !b)
        return 0;
    if (!r && g && !b)
        return 1;
    if (!r && !g && b)
        return 2;
    if (r && g && b)
        return 3;
    return -1;
}

void test_exif_and_unpremul_imagedecoder() {
    // Asymmetric 16x8 image with distinct solid 8x4 quadrants:
    // TL=Red(0), TR=Green(1), BL=Blue(2), BR=White(3)
    constexpr int32_t W = 16, H = 8;
    std::vector<uint8_t> quad(W * H * 4, 255);
    for (int32_t y = 0; y < H; ++y) {
        for (int32_t x = 0; x < W; ++x) {
            size_t i = static_cast<size_t>(y * W + x) * 4;
            bool right = x >= W / 2;
            bool bottom = y >= H / 2;
            uint8_t r = (!bottom && !right) || (bottom && right) ? 255 : 0;
            uint8_t g = (!bottom && right) || (bottom && right) ? 255 : 0;
            uint8_t b = bottom ? 255 : 0;
            quad[i + 0] = r;
            quad[i + 1] = g;
            quad[i + 2] = b;
            quad[i + 3] = 255;
        }
    }
    AndroidBitmapInfo qinfo{W, H, W * 4, 1, 0};
    std::vector<uint8_t> base_jpg;
    assert(AndroidBitmap_compress(&qinfo, 142671872, quad.data(),
                                  ANDROID_BITMAP_COMPRESS_FORMAT_JPEG, 100, &base_jpg,
                                  collect_bytes) == 0);

    // Expected corner classes (TL, TR, BL, BR) for orientations 1..8
    const int expected_corners[9][4] = {
        {0, 0, 0, 0}, // unused 0
        {0, 1, 2, 3}, // 1: identity
        {1, 0, 3, 2}, // 2: flip H
        {3, 2, 1, 0}, // 3: rot 180
        {2, 3, 0, 1}, // 4: flip V
        {0, 2, 1, 3}, // 5: transpose
        {2, 0, 3, 1}, // 6: rot 90 CW
        {3, 1, 2, 0}, // 7: transverse
        {1, 3, 0, 2}, // 8: rot 270 CW
    };

    const auto xmp = make_xmp_app1();
    for (int endian = 0; endian < 2; ++endian) {
        bool little = (endian == 0);
        for (int ori = 1; ori <= 8; ++ori) {
            auto with_exif = inject_app1_after_soi(base_jpg, make_exif_app1(ori, little));
            auto with_xmp_first = inject_app1_after_soi(with_exif, xmp);
            AImageDecoder* dec = nullptr;
            assert(AImageDecoder_createFromBuffer(with_xmp_first.data(), with_xmp_first.size(),
                                                  &dec) == ANDROID_IMAGE_DECODER_SUCCESS);
            const auto* info = AImageDecoder_getHeaderInfo(dec);
            int32_t ew = (ori >= 5) ? H : W;
            int32_t eh = (ori >= 5) ? W : H;
            assert(AImageDecoderHeaderInfo_getWidth(info) == ew);
            assert(AImageDecoderHeaderInfo_getHeight(info) == eh);
            assert(AImageDecoder_getMinimumStride(dec) == static_cast<size_t>(ew) * 4);
            std::vector<uint8_t> out(static_cast<size_t>(ew) * static_cast<size_t>(eh) * 4, 0);
            assert(AImageDecoder_decodeImage(dec, out.data(), static_cast<size_t>(ew) * 4,
                                             out.size()) == ANDROID_IMAGE_DECODER_SUCCESS);
            const uint8_t* tl = out.data();
            const uint8_t* tr = out.data() + (ew - 1) * 4;
            const uint8_t* bl = out.data() + static_cast<size_t>(eh - 1) * ew * 4;
            const uint8_t* br = out.data() + (static_cast<size_t>(eh - 1) * ew + (ew - 1)) * 4;
            assert(classify_corner(tl) == expected_corners[ori][0]);
            assert(classify_corner(tr) == expected_corners[ori][1]);
            assert(classify_corner(bl) == expected_corners[ori][2]);
            assert(classify_corner(br) == expected_corners[ori][3]);

            if (ori == 6) {
                // Rotated dimensions are 8x16; scale to 8x16 and crop top-right (Red=0)
                assert(AImageDecoder_setTargetSize(dec, 8, 16) == ANDROID_IMAGE_DECODER_SUCCESS);
                assert(AImageDecoder_setCrop(dec, ARect{5, 1, 7, 3}) ==
                       ANDROID_IMAGE_DECODER_SUCCESS);
                std::vector<uint8_t> crop(2 * 2 * 4, 0);
                assert(AImageDecoder_decodeImage(dec, crop.data(), 8, crop.size()) ==
                       ANDROID_IMAGE_DECODER_SUCCESS);
                assert(classify_corner(crop.data()) == 0);
                assert(AImageDecoder_setCrop(dec, ARect{0, 0, 9, 16}) ==
                       ANDROID_IMAGE_DECODER_BAD_PARAMETER);
            }
            AImageDecoder_delete(dec);
        }
    }

    // Truncated APP1 marker lengths must not crash/OOB (libjpeg rejects invalid marker lengths).
    std::vector<std::vector<uint8_t>> invalid_markers = {
        {0xFF, 0xE1, 0xFF, 0xFF, 'E', 'x', 'i', 'f', 0, 0},
        {0xFF, 0xE1, 0x00, 0x01},
    };
    for (const auto& seg : invalid_markers) {
        auto bad_jpg = inject_app1_after_soi(base_jpg, seg);
        AImageDecoder* dec = nullptr;
        int rc = AImageDecoder_createFromBuffer(bad_jpg.data(), bad_jpg.size(), &dec);
        assert(rc == ANDROID_IMAGE_DECODER_SUCCESS ||
               rc == ANDROID_IMAGE_DECODER_UNSUPPORTED_FORMAT);
        AImageDecoder_delete(dec);
    }

    // Valid APP1 marker lengths with malformed TIFF / out-of-range orientation must fall back to 1.
    std::vector<std::vector<uint8_t>> malformed_tiff = {
        {0xFF, 0xE1, 0x00, 0x10, 'E', 'x', 'i', 'f', 0, 0, 'I', 'I', 0x2A, 0x00, 0xFF, 0x00, 0x00,
         0x00},
        {0xFF, 0xE1, 0x00, 0x12, 'E',  'x',  'i',  'f',  0,    0,
         'M',  'M',  0x00, 0x2A, 0x00, 0x00, 0x00, 0x08, 0xFF, 0xFF},
        make_exif_app1(9, true),
        make_exif_app1(0, false),
        xmp,
    };
    for (const auto& seg : malformed_tiff) {
        auto bad_jpg = inject_app1_after_soi(base_jpg, seg);
        AImageDecoder* dec = nullptr;
        assert(AImageDecoder_createFromBuffer(bad_jpg.data(), bad_jpg.size(), &dec) ==
               ANDROID_IMAGE_DECODER_SUCCESS);
        const auto* info = AImageDecoder_getHeaderInfo(dec);
        assert(AImageDecoderHeaderInfo_getWidth(info) == W);
        assert(AImageDecoderHeaderInfo_getHeight(info) == H);
        AImageDecoder_delete(dec);
    }

    // Unpremultiplied vs Premultiplied + ALPHA_8 + RGB_565 checks
    // AndroidBitmap_compress expects premultiplied RGBA input: {64,32,16,128} <-> straight
    // {128,64,32,128}.
    std::vector<uint8_t> alpha_px = {64, 32, 16, 128, 64, 32, 16, 128,
                                     64, 32, 16, 128, 64, 32, 16, 128};
    AndroidBitmapInfo ainfo{2, 2, 8, 1, 0};
    std::vector<uint8_t> alpha_png;
    assert(AndroidBitmap_compress(&ainfo, 142671872, alpha_px.data(),
                                  ANDROID_BITMAP_COMPRESS_FORMAT_PNG, 100, &alpha_png,
                                  collect_bytes) == 0);
    AImageDecoder* dec = nullptr;
    assert(AImageDecoder_createFromBuffer(alpha_png.data(), alpha_png.size(), &dec) ==
           ANDROID_IMAGE_DECODER_SUCCESS);
    constexpr int32_t kFormatRgb565 = 4;
    constexpr int32_t kFormatAlpha8 = 8;
    assert(AImageDecoder_setAndroidBitmapFormat(dec, kFormatRgb565) ==
           ANDROID_IMAGE_DECODER_INVALID_CONVERSION);
    std::vector<uint8_t> rgba_out(16, 0);
    assert(AImageDecoder_decodeImage(dec, rgba_out.data(), 8, rgba_out.size()) ==
           ANDROID_IMAGE_DECODER_SUCCESS);
    assert(rgba_out[0] == 64 && rgba_out[1] == 32 && rgba_out[2] == 16 && rgba_out[3] == 128);
    assert(AImageDecoder_setUnpremultipliedRequired(dec, true) == ANDROID_IMAGE_DECODER_SUCCESS);
    assert(AImageDecoder_decodeImage(dec, rgba_out.data(), 8, rgba_out.size()) ==
           ANDROID_IMAGE_DECODER_SUCCESS);
    assert(rgba_out[0] == 128 && rgba_out[1] == 64 && rgba_out[2] == 32 && rgba_out[3] == 128);
    assert(AImageDecoder_setAndroidBitmapFormat(dec, kFormatAlpha8) ==
           ANDROID_IMAGE_DECODER_SUCCESS);
    uint8_t a8_out[4] = {};
    assert(AImageDecoder_decodeImage(dec, a8_out, 2, sizeof(a8_out)) ==
           ANDROID_IMAGE_DECODER_SUCCESS);
    assert(a8_out[0] == 128 && a8_out[3] == 128);
    AImageDecoder_delete(dec);

    assert(AImageDecoder_createFromBuffer(base_jpg.data(), base_jpg.size(), &dec) ==
           ANDROID_IMAGE_DECODER_SUCCESS);
    assert(AImageDecoder_setAndroidBitmapFormat(dec, kFormatRgb565) ==
           ANDROID_IMAGE_DECODER_SUCCESS);
    std::vector<uint8_t> rgb565_out(static_cast<size_t>(W) * static_cast<size_t>(H) * 2, 0);
    assert(AImageDecoder_decodeImage(dec, rgb565_out.data(), static_cast<size_t>(W) * 2,
                                     rgb565_out.size()) == ANDROID_IMAGE_DECODER_SUCCESS);
    AImageDecoder_delete(dec);

    // Challenge 1 regression: stride * out_h size_t overflow & setTargetSize/setCrop bounds
    assert(AImageDecoder_createFromBuffer(base_jpg.data(), base_jpg.size(), &dec) ==
           ANDROID_IMAGE_DECODER_SUCCESS);
    std::vector<uint8_t> guard_buf(1024, 0x5A);
    size_t overflow_stride_8 = (std::numeric_limits<size_t>::max() / static_cast<size_t>(H)) + 64;
    assert(AImageDecoder_decodeImage(dec, guard_buf.data(), overflow_stride_8, guard_buf.size()) ==
           ANDROID_IMAGE_DECODER_BAD_PARAMETER);
    for (uint8_t b : guard_buf) {
        assert(b == 0x5A);
    }

    assert(AImageDecoder_setTargetSize(dec, 6, 4) == ANDROID_IMAGE_DECODER_SUCCESS);
    size_t overflow_stride_4 = (std::numeric_limits<size_t>::max() / 4) + 64;
    assert(AImageDecoder_decodeImage(dec, guard_buf.data(), overflow_stride_4, guard_buf.size()) ==
           ANDROID_IMAGE_DECODER_BAD_PARAMETER);
    for (uint8_t b : guard_buf) {
        assert(b == 0x5A);
    }

    size_t min_stride_6x4 = AImageDecoder_getMinimumStride(dec);
    assert(min_stride_6x4 == 24);
    assert(AImageDecoder_decodeImage(dec, guard_buf.data(), min_stride_6x4 - 1, guard_buf.size()) ==
           ANDROID_IMAGE_DECODER_BAD_PARAMETER);
    assert(
        AImageDecoder_decodeImage(dec, guard_buf.data(), min_stride_6x4, min_stride_6x4 * 4 - 1) ==
        ANDROID_IMAGE_DECODER_BAD_PARAMETER);
    std::vector<uint8_t> valid_6x4(24 * 4, 0);
    assert(AImageDecoder_decodeImage(dec, valid_6x4.data(), 24, valid_6x4.size()) ==
           ANDROID_IMAGE_DECODER_SUCCESS);

    assert(AImageDecoder_setTargetSize(nullptr, 4, 4) == ANDROID_IMAGE_DECODER_BAD_PARAMETER);
    assert(AImageDecoder_setTargetSize(dec, 0, 4) == ANDROID_IMAGE_DECODER_INVALID_SCALE);
    assert(AImageDecoder_setTargetSize(dec, 4, 0) == ANDROID_IMAGE_DECODER_INVALID_SCALE);
    assert(AImageDecoder_setTargetSize(dec, -1, 4) == ANDROID_IMAGE_DECODER_INVALID_SCALE);
    assert(AImageDecoder_setTargetSize(dec, 16385, 4) == ANDROID_IMAGE_DECODER_INVALID_SCALE);
    assert(AImageDecoder_setTargetSize(dec, 4, 16385) == ANDROID_IMAGE_DECODER_INVALID_SCALE);
    assert(AImageDecoder_setTargetSize(dec, std::numeric_limits<int32_t>::max(), 4) ==
           ANDROID_IMAGE_DECODER_INVALID_SCALE);
    assert(AImageDecoder_setTargetSize(dec, 4, std::numeric_limits<int32_t>::max()) ==
           ANDROID_IMAGE_DECODER_INVALID_SCALE);
    assert(AImageDecoder_getMinimumStride(dec) == 24);

    assert(AImageDecoder_setTargetSize(dec, 16384, 1) == ANDROID_IMAGE_DECODER_SUCCESS);
    assert(AImageDecoder_getMinimumStride(dec) == 16384u * 4u);
    assert(AImageDecoder_setCrop(dec, ARect{0, 0, 16385, 1}) ==
           ANDROID_IMAGE_DECODER_BAD_PARAMETER);
    assert(AImageDecoder_setCrop(dec, ARect{-1, 0, 2, 1}) == ANDROID_IMAGE_DECODER_BAD_PARAMETER);
    assert(AImageDecoder_setCrop(dec, ARect{2, 0, 2, 1}) == ANDROID_IMAGE_DECODER_BAD_PARAMETER);
    assert(AImageDecoder_setCrop(dec, ARect{0, 0, 0, 0}) == ANDROID_IMAGE_DECODER_SUCCESS);
    AImageDecoder_delete(dec);
}
} // namespace

int main() {
    // 1. ASurfaceControl + ASurfaceTransaction + Stats callbacks
    ASurfaceControl* root = ASurfaceControl_create(nullptr, "root");
    ASurfaceControl* child = ASurfaceControl_create(root, "child");
    assert(root && child);
    AHardwareBuffer_Desc desc{};
    desc.width = 4;
    desc.height = 4;
    desc.layers = 1;
    desc.format = 1;
    desc.usage = 0x33;
    AHardwareBuffer* hb = nullptr;
    assert(AHardwareBuffer_allocate(&desc, &hb) == 0 && hb != nullptr);

    int commit_calls = 0;
    int complete_calls = 0;
    ASurfaceTransaction* tx = ASurfaceTransaction_create();
    assert(tx);
    ASurfaceTransaction_setVisibility(tx, child, ASURFACE_TRANSACTION_VISIBILITY_SHOW);
    ASurfaceTransaction_setZOrder(tx, child, 5);
    ASurfaceTransaction_setBuffer(tx, child, hb, -1);
    ASurfaceTransaction_setPosition(tx, child, 10, 20);
    ASurfaceTransaction_setScale(tx, child, 2.0f, 2.0f);
    ASurfaceTransaction_setBufferAlpha(tx, child, 0.75);
    ASurfaceTransaction_setFrameRate(tx, child, 60.0f, 1);
    ASurfaceTransaction_setOnCommit(tx, &commit_calls,
                                    [](void* ctx, ASurfaceTransactionStats* stats) {
                                        (*static_cast<int*>(ctx))++;
                                        assert(ASurfaceTransactionStats_getLatchTime(stats) > 0);
                                    });
    ASurfaceTransaction_setOnComplete(
        tx, &complete_calls, [](void* ctx, ASurfaceTransactionStats* stats) {
            (*static_cast<int*>(ctx))++;
            ASurfaceControl** list = nullptr;
            size_t count = 0;
            ASurfaceTransactionStats_getASurfaceControls(stats, &list, &count);
            assert(count == 1 && list != nullptr);
            assert(ASurfaceTransactionStats_getAcquireTime(stats, list[0]) > 0);
            ASurfaceTransactionStats_releaseASurfaceControls(list);
        });
    ASurfaceTransaction_apply(tx);
    assert(commit_calls == 1 && complete_calls == 1);
    ASurfaceTransaction_delete(tx);
    AHardwareBuffer_release(hb);
    ASurfaceControl_release(child);
    ASurfaceControl_release(root);

    // 2. AndroidBitmap_compress (PNG, JPEG, WebP) + AImageDecoder round-trip
    constexpr uint32_t W = 8, H = 8;
    std::vector<uint8_t> src_rgba(W * H * 4);
    for (uint32_t y = 0; y < H; ++y) {
        for (uint32_t x = 0; x < W; ++x) {
            size_t idx = (y * W + x) * 4;
            src_rgba[idx + 0] = 200;
            src_rgba[idx + 1] = 80;
            src_rgba[idx + 2] = 40;
            src_rgba[idx + 3] = 255;
        }
    }
    AndroidBitmapInfo binfo{W, H, W * 4, 1, 0};

    // PNG round-trip
    std::vector<uint8_t> png_bytes;
    assert(AndroidBitmap_compress(&binfo, 142671872, src_rgba.data(),
                                  ANDROID_BITMAP_COMPRESS_FORMAT_PNG, 100, &png_bytes,
                                  collect_bytes) == 0);
    assert(png_bytes.size() > 8);
    AImageDecoder* dec = nullptr;
    assert(AImageDecoder_createFromBuffer(png_bytes.data(), png_bytes.size(), &dec) ==
               ANDROID_IMAGE_DECODER_SUCCESS &&
           dec != nullptr);
    const auto* hinfo = AImageDecoder_getHeaderInfo(dec);
    assert(AImageDecoderHeaderInfo_getWidth(hinfo) == static_cast<int32_t>(W));
    assert(AImageDecoderHeaderInfo_getHeight(hinfo) == static_cast<int32_t>(H));
    assert(std::strcmp(AImageDecoderHeaderInfo_getMimeType(hinfo), "image/png") == 0);
    std::vector<uint8_t> decoded(W * H * 4, 0);
    assert(AImageDecoder_decodeImage(dec, decoded.data(), W * 4, decoded.size()) ==
           ANDROID_IMAGE_DECODER_SUCCESS);
    assert(decoded[0] == 200 && decoded[1] == 80 && decoded[2] == 40 && decoded[3] == 255);

    // Test target size + crop
    int32_t sw = 0, sh = 0;
    assert(AImageDecoder_computeSampledSize(dec, 2, &sw, &sh) == ANDROID_IMAGE_DECODER_SUCCESS);
    assert(sw == 4 && sh == 4);
    assert(AImageDecoder_setTargetSize(dec, 4, 4) == ANDROID_IMAGE_DECODER_SUCCESS);
    assert(AImageDecoder_setCrop(dec, ARect{1, 1, 3, 3}) == ANDROID_IMAGE_DECODER_SUCCESS);
    assert(AImageDecoder_getMinimumStride(dec) == 8);
    std::vector<uint8_t> cropped(2 * 8, 0);
    assert(AImageDecoder_decodeImage(dec, cropped.data(), 8, cropped.size()) ==
           ANDROID_IMAGE_DECODER_SUCCESS);
    assert(cropped[0] == 200 && cropped[1] == 80 && cropped[2] == 40);
    AImageDecoder_delete(dec);

    // JPEG round-trip
    std::vector<uint8_t> jpg_bytes;
    assert(AndroidBitmap_compress(&binfo, 142671872, src_rgba.data(),
                                  ANDROID_BITMAP_COMPRESS_FORMAT_JPEG, 95, &jpg_bytes,
                                  collect_bytes) == 0);
    assert(AImageDecoder_createFromBuffer(jpg_bytes.data(), jpg_bytes.size(), &dec) ==
           ANDROID_IMAGE_DECODER_SUCCESS);
    assert(std::strcmp(AImageDecoderHeaderInfo_getMimeType(AImageDecoder_getHeaderInfo(dec)),
                       "image/jpeg") == 0);
    AImageDecoder_delete(dec);

    // WebP lossless round-trip
    std::vector<uint8_t> webp_bytes;
    assert(AndroidBitmap_compress(&binfo, 142671872, src_rgba.data(),
                                  ANDROID_BITMAP_COMPRESS_FORMAT_WEBP_LOSSLESS, 100, &webp_bytes,
                                  collect_bytes) == 0);
    assert(AImageDecoder_createFromBuffer(webp_bytes.data(), webp_bytes.size(), &dec) ==
           ANDROID_IMAGE_DECODER_SUCCESS);
    assert(std::strcmp(AImageDecoderHeaderInfo_getMimeType(AImageDecoder_getHeaderInfo(dec)),
                       "image/webp") == 0);
    std::fill(decoded.begin(), decoded.end(), 0);
    assert(AImageDecoder_decodeImage(dec, decoded.data(), W * 4, decoded.size()) ==
           ANDROID_IMAGE_DECODER_SUCCESS);
    assert(decoded[0] == 200 && decoded[1] == 80 && decoded[2] == 40 && decoded[3] == 255);
    AImageDecoder_delete(dec);

    // 3. APerformanceHint + AThermal + AStorageManager + AObbScanner
    APerformanceHintManager* pm = APerformanceHint_getManager();
    assert(pm && APerformanceHint_getPreferredUpdateRateNanos(pm) > 0);
    int32_t tids[1] = {1234};
    APerformanceHintSession* ps = APerformanceHint_createSession(pm, tids, 1, 16666666);
    assert(ps);
    assert(APerformanceHint_updateTargetWorkDuration(ps, 8333333) == 0);
    assert(APerformanceHint_reportActualWorkDuration(ps, 7000000) == 0);
    AWorkDuration* wd = AWorkDuration_create();
    assert(wd);
    AWorkDuration_setActualTotalDurationNanos(wd, 6500000);
    assert(APerformanceHint_reportActualWorkDuration2(ps, wd) == 0);
    AWorkDuration_release(wd);
    APerformanceHint_closeSession(ps);

    AThermalManager* tm = AThermal_acquireManager();
    assert(tm && AThermal_getCurrentThermalStatus(tm) == ATHERMAL_STATUS_NONE);
    assert(std::isfinite(AThermal_getThermalHeadroom(tm, 5)));
    const AThermalHeadroomThreshold* thresholds = nullptr;
    size_t tcount = 0;
    assert(AThermal_getThermalHeadroomThresholds(tm, &thresholds, &tcount) == 0 && tcount > 0);
    AThermal_releaseManager(tm);

    // OBB v1 binary footer parsing
    char obb_path[] = "/tmp/shiraz-obb-XXXXXX";
    int ofd = mkstemp(obb_path);
    assert(ofd >= 0);
    std::vector<uint8_t> obb_data(32, 0xAA);
    std::string pkg = "org.shiraz.ndktest";
    std::vector<uint8_t> footer;
    write_le32(footer, 1);                // sig_version
    write_le32(footer, 42);               // package_version
    write_le32(footer, AOBBINFO_OVERLAY); // flags
    write_le32(footer, static_cast<uint32_t>(pkg.size()));
    footer.insert(footer.end(), pkg.begin(), pkg.end());
    obb_data.insert(obb_data.end(), footer.begin(), footer.end());
    write_le32(obb_data, static_cast<uint32_t>(footer.size()));
    write_le32(obb_data, 0x01039983u);
    assert(write(ofd, obb_data.data(), obb_data.size()) == static_cast<ssize_t>(obb_data.size()));
    close(ofd);

    AObbInfo* obb = AObbScanner_getObbInfo(obb_path);
    assert(obb);
    assert(std::strcmp(AObbInfo_getPackageName(obb), "org.shiraz.ndktest") == 0);
    assert(AObbInfo_getVersion(obb) == 42);
    assert(AObbInfo_getFlags(obb) == AOBBINFO_OVERLAY);
    AObbInfo_delete(obb);
    std::remove(obb_path);

    AStorageManager* sm = AStorageManager_new();
    assert(sm);
    int cb_state = -1;
    AStorageManager_mountObb(
        sm, "/tmp", nullptr, [](const char*, int32_t st, void* u) { *static_cast<int*>(u) = st; },
        &cb_state);
    assert(cb_state == AOBB_STATE_MOUNTED);
    assert(AStorageManager_isObbMounted(sm, "/tmp") == 1);
    assert(std::strcmp(AStorageManager_getMountedObbPath(sm, "/tmp"), "/tmp") == 0);
    AStorageManager_unmountObb(
        sm, "/tmp", 0, [](const char*, int32_t st, void* u) { *static_cast<int*>(u) = st; },
        &cb_state);
    assert(cb_state == AOBB_STATE_UNMOUNTED);
    AStorageManager_delete(sm);
    test_exif_and_unpremul_imagedecoder();
    return 0;
}

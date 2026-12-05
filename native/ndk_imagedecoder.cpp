// SPDX-License-Identifier: GPL-3.0-only
#include "shiraz/ndk/imagedecoder.h"
#include "shiraz/ndk/asset_manager.h"
#include <algorithm>
#include <cerrno>
#include <csetjmp>
#include <cstdio>
#include <cstring>
#include <jpeglib.h>
#include <limits>
#include <new>
#include <png.h>
#include <string>
#include <sys/stat.h>
#include <unistd.h>
#include <vector>
#include <webp/decode.h>

namespace {
constexpr int32_t kFormatRgba8888 = 1;
constexpr int32_t kFormatRgb565 = 4;
constexpr int32_t kFormatAlpha8 = 8;
constexpr int32_t kAlphaOpaque = 0;
constexpr int32_t kAlphaPremul = 1;
constexpr int32_t kDataSpaceSrgb = 142671872;
constexpr int32_t kMaxDimension = 16384;
} // namespace

struct AImageDecoderHeaderInfo {
    int32_t width = 0;
    int32_t height = 0;
    std::string mime_type;
    int32_t format = kFormatRgba8888;
    int32_t alpha_flags = kAlphaPremul;
    int32_t data_space = kDataSpaceSrgb;
};

struct AImageDecoderFrameInfo {
    int64_t duration_ns = 0;
    ARect rect{0, 0, 0, 0};
    bool has_alpha = true;
    int32_t dispose_op = 1;
    int32_t blend_op = 1;
};

struct AImageDecoder {
    AImageDecoderHeaderInfo header;
    std::vector<uint8_t> straight_rgba;
    int32_t output_format = kFormatRgba8888;
    bool unpremultiplied = false;
    int32_t target_width = 0;
    int32_t target_height = 0;
    bool has_crop = false;
    ARect crop{0, 0, 0, 0};
    bool handle_dispose = true;
    int frame_index = 0;
};

namespace {

bool decode_png(const uint8_t* data, size_t len, int32_t& w, int32_t& h, bool& has_alpha,
                std::vector<uint8_t>& out) {
    if (len < 8 || png_sig_cmp(data, 0, 8) != 0)
        return false;
    png_image img{};
    img.version = PNG_IMAGE_VERSION;
    if (!png_image_begin_read_from_memory(&img, data, len))
        return false;
    has_alpha = (img.format & PNG_FORMAT_FLAG_ALPHA) != 0;
    img.format = PNG_FORMAT_RGBA;
    if (img.width == 0 || img.height == 0 || img.width > static_cast<uint32_t>(kMaxDimension) ||
        img.height > static_cast<uint32_t>(kMaxDimension)) {
        png_image_free(&img);
        return false;
    }
    w = static_cast<int32_t>(img.width);
    h = static_cast<int32_t>(img.height);
    out.resize(static_cast<size_t>(w) * static_cast<size_t>(h) * 4);
    if (!png_image_finish_read(&img, nullptr, out.data(), 0, nullptr)) {
        png_image_free(&img);
        return false;
    }
    return true;
}

struct JpegErr {
    jpeg_error_mgr pub;
    jmp_buf env;
};

void jpeg_fail(j_common_ptr cinfo) {
    auto* err = reinterpret_cast<JpegErr*>(cinfo->err);
    longjmp(err->env, 1);
}

bool decode_jpeg(const uint8_t* data, size_t len, int32_t& w, int32_t& h,
                 std::vector<uint8_t>& out) {
    if (len < 3 || data[0] != 0xFF || data[1] != 0xD8)
        return false;
    jpeg_decompress_struct cinfo{};
    JpegErr jerr{};
    cinfo.err = jpeg_std_error(&jerr.pub);
    jerr.pub.error_exit = jpeg_fail;
    if (setjmp(jerr.env)) {
        jpeg_destroy_decompress(&cinfo);
        return false;
    }
    jpeg_create_decompress(&cinfo);
    jpeg_mem_src(&cinfo, data, static_cast<unsigned long>(len));
    if (jpeg_read_header(&cinfo, TRUE) != JPEG_HEADER_OK) {
        jpeg_destroy_decompress(&cinfo);
        return false;
    }
    cinfo.out_color_space = JCS_RGB;
    jpeg_start_decompress(&cinfo);
    if (cinfo.output_width == 0 || cinfo.output_height == 0 ||
        cinfo.output_width > static_cast<unsigned int>(kMaxDimension) ||
        cinfo.output_height > static_cast<unsigned int>(kMaxDimension)) {
        jpeg_destroy_decompress(&cinfo);
        return false;
    }
    w = static_cast<int32_t>(cinfo.output_width);
    h = static_cast<int32_t>(cinfo.output_height);
    out.resize(static_cast<size_t>(w) * static_cast<size_t>(h) * 4);
    std::vector<uint8_t> row(static_cast<size_t>(w) * 3);
    while (cinfo.output_scanline < cinfo.output_height) {
        uint8_t* ptr = row.data();
        jpeg_read_scanlines(&cinfo, &ptr, 1);
        size_t y = cinfo.output_scanline - 1;
        uint8_t* dst = out.data() + y * static_cast<size_t>(w) * 4;
        for (int32_t x = 0; x < w; ++x) {
            dst[x * 4 + 0] = row[x * 3 + 0];
            dst[x * 4 + 1] = row[x * 3 + 1];
            dst[x * 4 + 2] = row[x * 3 + 2];
            dst[x * 4 + 3] = 255;
        }
    }
    jpeg_finish_decompress(&cinfo);
    jpeg_destroy_decompress(&cinfo);
    return true;
}

bool decode_webp(const uint8_t* data, size_t len, int32_t& w, int32_t& h, bool& has_alpha,
                 std::vector<uint8_t>& out) {
    WebPBitstreamFeatures features{};
    if (WebPGetFeatures(data, len, &features) != VP8_STATUS_OK)
        return false;
    w = features.width;
    h = features.height;
    has_alpha = features.has_alpha != 0;
    if (w <= 0 || h <= 0 || w > kMaxDimension || h > kMaxDimension)
        return false;
    out.resize(static_cast<size_t>(w) * static_cast<size_t>(h) * 4);
    return WebPDecodeRGBAInto(data, len, out.data(), out.size(), w * 4) != nullptr;
}

uint16_t pack_rgb565(uint8_t r, uint8_t g, uint8_t b) {
    return static_cast<uint16_t>(((r >> 3) << 11) | ((g >> 2) << 5) | (b >> 3));
}

int parse_tiff_orientation(const uint8_t* tiff, size_t len) {
    if (!tiff || len < 8)
        return 1;
    bool little = false;
    if (tiff[0] == 'I' && tiff[1] == 'I') {
        little = true;
    } else if (tiff[0] == 'M' && tiff[1] == 'M') {
        little = false;
    } else {
        return 1;
    }
    auto read_u16 = [&](size_t off, uint16_t& out) -> bool {
        if (off > len || 2 > len - off)
            return false;
        if (little) {
            out = static_cast<uint16_t>(tiff[off] | (static_cast<uint16_t>(tiff[off + 1]) << 8));
        } else {
            out = static_cast<uint16_t>((static_cast<uint16_t>(tiff[off]) << 8) | tiff[off + 1]);
        }
        return true;
    };
    auto read_u32 = [&](size_t off, uint32_t& out) -> bool {
        if (off > len || 4 > len - off)
            return false;
        if (little) {
            out = static_cast<uint32_t>(tiff[off]) | (static_cast<uint32_t>(tiff[off + 1]) << 8) |
                  (static_cast<uint32_t>(tiff[off + 2]) << 16) |
                  (static_cast<uint32_t>(tiff[off + 3]) << 24);
        } else {
            out = (static_cast<uint32_t>(tiff[off]) << 24) |
                  (static_cast<uint32_t>(tiff[off + 1]) << 16) |
                  (static_cast<uint32_t>(tiff[off + 2]) << 8) |
                  static_cast<uint32_t>(tiff[off + 3]);
        }
        return true;
    };
    uint16_t magic = 0;
    if (!read_u16(2, magic) || magic != 0x002Au)
        return 1;
    uint32_t ifd0 = 0;
    if (!read_u32(4, ifd0) || ifd0 < 8 || len < 2 || ifd0 > len - 2)
        return 1;
    uint16_t count = 0;
    if (!read_u16(ifd0, count))
        return 1;
    size_t entries_start = static_cast<size_t>(ifd0) + 2;
    for (uint16_t i = 0; i < count; ++i) {
        size_t step = static_cast<size_t>(i) * 12;
        if (step > len - entries_start || 12 > len - entries_start - step)
            break;
        size_t entry = entries_start + step;
        uint16_t tag = 0;
        if (!read_u16(entry, tag))
            break;
        if (tag == 0x0112u) {
            uint16_t type = 0;
            uint32_t cnt = 0;
            if (!read_u16(entry + 2, type) || !read_u32(entry + 4, cnt))
                return 1;
            uint32_t val = 0;
            if (type == 3 && cnt == 1) {
                uint16_t sv = 0;
                if (!read_u16(entry + 8, sv))
                    return 1;
                val = sv;
            } else if (type == 4 && cnt == 1) {
                if (!read_u32(entry + 8, val))
                    return 1;
            } else {
                return 1;
            }
            return (val >= 1 && val <= 8) ? static_cast<int>(val) : 1;
        }
    }
    return 1;
}

int parse_jpeg_exif_orientation(const uint8_t* data, size_t len) {
    if (!data || len < 4 || data[0] != 0xFF || data[1] != 0xD8)
        return 1;
    size_t pos = 2;
    while (pos < len) {
        if (data[pos] != 0xFF) {
            ++pos;
            continue;
        }
        while (pos < len && data[pos] == 0xFF)
            ++pos;
        if (pos >= len)
            break;
        uint8_t marker = data[pos++];
        if (marker == 0xD9 || marker == 0xDA)
            break;
        if (marker == 0x00 || marker == 0x01 || (marker >= 0xD0 && marker <= 0xD7))
            continue;
        if (len - pos < 2)
            break;
        uint16_t seg_len =
            static_cast<uint16_t>((static_cast<uint16_t>(data[pos]) << 8) | data[pos + 1]);
        if (seg_len < 2 || seg_len > len - pos)
            break;
        const uint8_t* payload = data + pos + 2;
        size_t payload_len = static_cast<size_t>(seg_len) - 2;
        if (marker == 0xE1 && payload_len >= 14 && std::memcmp(payload, "Exif\0\0", 6) == 0) {
            return parse_tiff_orientation(payload + 6, payload_len - 6);
        }
        pos += seg_len;
    }
    return 1;
}

int parse_png_exif_orientation(const uint8_t* data, size_t len) {
    if (!data || len < 8 || png_sig_cmp(data, 0, 8) != 0)
        return 1;
    size_t pos = 8;
    while (pos <= len && len - pos >= 12) {
        uint32_t chunk_len = (static_cast<uint32_t>(data[pos]) << 24) |
                             (static_cast<uint32_t>(data[pos + 1]) << 16) |
                             (static_cast<uint32_t>(data[pos + 2]) << 8) |
                             static_cast<uint32_t>(data[pos + 3]);
        if (chunk_len > len - pos - 12)
            break;
        if (std::memcmp(data + pos + 4, "eXIf", 4) == 0) {
            return parse_tiff_orientation(data + pos + 8, chunk_len);
        }
        if (std::memcmp(data + pos + 4, "IEND", 4) == 0)
            break;
        pos += 12 + static_cast<size_t>(chunk_len);
    }
    return 1;
}

int parse_webp_exif_orientation(const uint8_t* data, size_t len) {
    if (!data || len < 12 || std::memcmp(data, "RIFF", 4) != 0 ||
        std::memcmp(data + 8, "WEBP", 4) != 0)
        return 1;
    size_t pos = 12;
    while (pos <= len && len - pos >= 8) {
        uint32_t chunk_size = static_cast<uint32_t>(data[pos + 4]) |
                              (static_cast<uint32_t>(data[pos + 5]) << 8) |
                              (static_cast<uint32_t>(data[pos + 6]) << 16) |
                              (static_cast<uint32_t>(data[pos + 7]) << 24);
        if (chunk_size > len - pos - 8)
            break;
        if (std::memcmp(data + pos, "EXIF", 4) == 0) {
            const uint8_t* p = data + pos + 8;
            size_t plen = chunk_size;
            if (plen >= 6 && std::memcmp(p, "Exif\0\0", 6) == 0) {
                p += 6;
                plen -= 6;
            }
            return parse_tiff_orientation(p, plen);
        }
        size_t pad = chunk_size & 1u;
        size_t rem = len - pos - 8;
        if (static_cast<size_t>(chunk_size) > rem || pad > rem - static_cast<size_t>(chunk_size))
            break;
        pos += 8 + static_cast<size_t>(chunk_size) + pad;
    }
    return 1;
}

void apply_exif_orientation(int orientation, int32_t& w, int32_t& h, std::vector<uint8_t>& rgba) {
    if (orientation <= 1 || orientation > 8 || w <= 0 || h <= 0 || w > kMaxDimension ||
        h > kMaxDimension)
        return;
    if (static_cast<size_t>(w) > std::numeric_limits<size_t>::max() / 4 / static_cast<size_t>(h))
        return;
    const size_t expected = static_cast<size_t>(w) * static_cast<size_t>(h) * 4;
    if (rgba.size() != expected)
        return;
    int32_t out_w = (orientation >= 5) ? h : w;
    int32_t out_h = (orientation >= 5) ? w : h;
    std::vector<uint8_t> dst(expected);
    for (int32_t dy = 0; dy < out_h; ++dy) {
        for (int32_t dx = 0; dx < out_w; ++dx) {
            int32_t sx = dx;
            int32_t sy = dy;
            switch (orientation) {
            case 2:
                sx = w - 1 - dx;
                sy = dy;
                break;
            case 3:
                sx = w - 1 - dx;
                sy = h - 1 - dy;
                break;
            case 4:
                sx = dx;
                sy = h - 1 - dy;
                break;
            case 5:
                sx = dy;
                sy = dx;
                break;
            case 6:
                sx = dy;
                sy = h - 1 - dx;
                break;
            case 7:
                sx = w - 1 - dy;
                sy = h - 1 - dx;
                break;
            case 8:
                sx = w - 1 - dy;
                sy = dx;
                break;
            default:
                break;
            }
            const uint8_t* src_px =
                rgba.data() +
                (static_cast<size_t>(sy) * static_cast<size_t>(w) + static_cast<size_t>(sx)) * 4;
            uint8_t* dst_px = dst.data() + (static_cast<size_t>(dy) * static_cast<size_t>(out_w) +
                                            static_cast<size_t>(dx)) *
                                               4;
            std::memcpy(dst_px, src_px, 4);
        }
    }
    rgba.swap(dst);
    w = out_w;
    h = out_h;
}

int create_from_bytes(const uint8_t* bytes, size_t len, AImageDecoder** outDecoder) {
    if (!outDecoder)
        return ANDROID_IMAGE_DECODER_BAD_PARAMETER;
    *outDecoder = nullptr;
    if (!bytes || len < 4)
        return ANDROID_IMAGE_DECODER_INVALID_INPUT;
    auto* dec = new (std::nothrow) AImageDecoder();
    if (!dec)
        return ANDROID_IMAGE_DECODER_INTERNAL_ERROR;

    int32_t w = 0, h = 0;
    bool has_alpha = false;
    int orientation = 1;
    if (decode_png(bytes, len, w, h, has_alpha, dec->straight_rgba)) {
        dec->header.mime_type = "image/png";
        orientation = parse_png_exif_orientation(bytes, len);
    } else if (decode_jpeg(bytes, len, w, h, dec->straight_rgba)) {
        dec->header.mime_type = "image/jpeg";
        has_alpha = false;
        orientation = parse_jpeg_exif_orientation(bytes, len);
    } else if (decode_webp(bytes, len, w, h, has_alpha, dec->straight_rgba)) {
        dec->header.mime_type = "image/webp";
        orientation = parse_webp_exif_orientation(bytes, len);
    } else {
        delete dec;
        return ANDROID_IMAGE_DECODER_UNSUPPORTED_FORMAT;
    }

    apply_exif_orientation(orientation, w, h, dec->straight_rgba);

    dec->header.width = w;
    dec->header.height = h;
    dec->header.format = kFormatRgba8888;
    dec->header.alpha_flags = has_alpha ? kAlphaPremul : kAlphaOpaque;
    dec->header.data_space = kDataSpaceSrgb;
    dec->target_width = w;
    dec->target_height = h;
    *outDecoder = dec;
    return ANDROID_IMAGE_DECODER_SUCCESS;
}

size_t bytes_per_pixel(int32_t format) {
    if (format == kFormatRgb565)
        return 2;
    if (format == kFormatAlpha8)
        return 1;
    return 4;
}

} // namespace

extern "C" {

const char* AImageDecoder_resultToString(int result) {
    switch (result) {
    case ANDROID_IMAGE_DECODER_SUCCESS:
        return "ANDROID_IMAGE_DECODER_SUCCESS";
    case ANDROID_IMAGE_DECODER_INCOMPLETE:
        return "ANDROID_IMAGE_DECODER_INCOMPLETE";
    case ANDROID_IMAGE_DECODER_ERROR:
        return "ANDROID_IMAGE_DECODER_ERROR";
    case ANDROID_IMAGE_DECODER_INVALID_CONVERSION:
        return "ANDROID_IMAGE_DECODER_INVALID_CONVERSION";
    case ANDROID_IMAGE_DECODER_INVALID_SCALE:
        return "ANDROID_IMAGE_DECODER_INVALID_SCALE";
    case ANDROID_IMAGE_DECODER_BAD_PARAMETER:
        return "ANDROID_IMAGE_DECODER_BAD_PARAMETER";
    case ANDROID_IMAGE_DECODER_INVALID_INPUT:
        return "ANDROID_IMAGE_DECODER_INVALID_INPUT";
    case ANDROID_IMAGE_DECODER_SEEK_ERROR:
        return "ANDROID_IMAGE_DECODER_SEEK_ERROR";
    case ANDROID_IMAGE_DECODER_INTERNAL_ERROR:
        return "ANDROID_IMAGE_DECODER_INTERNAL_ERROR";
    case ANDROID_IMAGE_DECODER_UNSUPPORTED_FORMAT:
        return "ANDROID_IMAGE_DECODER_UNSUPPORTED_FORMAT";
    case ANDROID_IMAGE_DECODER_FINISHED:
        return "ANDROID_IMAGE_DECODER_FINISHED";
    case ANDROID_IMAGE_DECODER_INVALID_STATE:
        return "ANDROID_IMAGE_DECODER_INVALID_STATE";
    default:
        return "ANDROID_IMAGE_DECODER_UNKNOWN";
    }
}

int AImageDecoder_createFromBuffer(const void* buffer, size_t length, AImageDecoder** outDecoder) {
    return create_from_bytes(static_cast<const uint8_t*>(buffer), length, outDecoder);
}

int AImageDecoder_createFromAAsset(AAsset* asset, AImageDecoder** outDecoder) {
    if (!asset || !outDecoder)
        return ANDROID_IMAGE_DECODER_BAD_PARAMETER;
    const void* buf = AAsset_getBuffer(asset);
    off_t len = AAsset_getLength(asset);
    if (!buf || len <= 0)
        return ANDROID_IMAGE_DECODER_INVALID_INPUT;
    return create_from_bytes(static_cast<const uint8_t*>(buf), static_cast<size_t>(len),
                             outDecoder);
}

int AImageDecoder_createFromFd(int fd, AImageDecoder** outDecoder) {
    if (fd < 0 || !outDecoder)
        return ANDROID_IMAGE_DECODER_BAD_PARAMETER;
    off_t cur = lseek(fd, 0, SEEK_CUR);
    struct stat st{};
    if (fstat(fd, &st) != 0 || st.st_size <= 0 || st.st_size > 128 * 1024 * 1024)
        return ANDROID_IMAGE_DECODER_INVALID_INPUT;
    size_t start = cur > 0 ? static_cast<size_t>(cur) : 0;
    if (start >= static_cast<size_t>(st.st_size))
        return ANDROID_IMAGE_DECODER_INVALID_INPUT;
    std::vector<uint8_t> data(static_cast<size_t>(st.st_size) - start);
    size_t done = 0;
    while (done < data.size()) {
        ssize_t n = read(fd, data.data() + done, data.size() - done);
        if (n < 0) {
            if (errno == EINTR)
                continue;
            return ANDROID_IMAGE_DECODER_ERROR;
        }
        if (n == 0)
            break;
        done += static_cast<size_t>(n);
    }
    return create_from_bytes(data.data(), done, outDecoder);
}

void AImageDecoder_delete(AImageDecoder* decoder) {
    delete decoder;
}

const AImageDecoderHeaderInfo* AImageDecoder_getHeaderInfo(const AImageDecoder* decoder) {
    return decoder ? &decoder->header : nullptr;
}
int32_t AImageDecoderHeaderInfo_getWidth(const AImageDecoderHeaderInfo* info) {
    return info ? info->width : 0;
}
int32_t AImageDecoderHeaderInfo_getHeight(const AImageDecoderHeaderInfo* info) {
    return info ? info->height : 0;
}
const char* AImageDecoderHeaderInfo_getMimeType(const AImageDecoderHeaderInfo* info) {
    return info ? info->mime_type.c_str() : nullptr;
}
int32_t AImageDecoderHeaderInfo_getAndroidBitmapFormat(const AImageDecoderHeaderInfo* info) {
    return info ? info->format : 0;
}
int32_t AImageDecoderHeaderInfo_getAlphaFlags(const AImageDecoderHeaderInfo* info) {
    return info ? info->alpha_flags : 0;
}
int32_t AImageDecoderHeaderInfo_getDataSpace(const AImageDecoderHeaderInfo* info) {
    return info ? info->data_space : 0;
}

int AImageDecoder_setAndroidBitmapFormat(AImageDecoder* decoder, int32_t format) {
    if (!decoder)
        return ANDROID_IMAGE_DECODER_BAD_PARAMETER;
    if (format != kFormatRgba8888 && format != kFormatRgb565 && format != kFormatAlpha8)
        return ANDROID_IMAGE_DECODER_INVALID_CONVERSION;
    if (format == kFormatRgb565 && decoder->header.alpha_flags != kAlphaOpaque)
        return ANDROID_IMAGE_DECODER_INVALID_CONVERSION;
    decoder->output_format = format;
    return ANDROID_IMAGE_DECODER_SUCCESS;
}

int AImageDecoder_setUnpremultipliedRequired(AImageDecoder* decoder, bool required) {
    if (!decoder)
        return ANDROID_IMAGE_DECODER_BAD_PARAMETER;
    decoder->unpremultiplied = required;
    return ANDROID_IMAGE_DECODER_SUCCESS;
}

int AImageDecoder_setDataSpace(AImageDecoder* decoder, int32_t dataspace) {
    if (!decoder)
        return ANDROID_IMAGE_DECODER_BAD_PARAMETER;
    decoder->header.data_space = dataspace;
    return ANDROID_IMAGE_DECODER_SUCCESS;
}

int AImageDecoder_setTargetSize(AImageDecoder* decoder, int32_t width, int32_t height) {
    if (!decoder)
        return ANDROID_IMAGE_DECODER_BAD_PARAMETER;
    if (width <= 0 || height <= 0 || width > kMaxDimension || height > kMaxDimension)
        return ANDROID_IMAGE_DECODER_INVALID_SCALE;
    decoder->target_width = width;
    decoder->target_height = height;
    decoder->has_crop = false;
    decoder->crop = {0, 0, 0, 0};
    return ANDROID_IMAGE_DECODER_SUCCESS;
}

int AImageDecoder_computeSampledSize(const AImageDecoder* decoder, int sampleSize, int32_t* width,
                                     int32_t* height) {
    if (!decoder || sampleSize <= 0 || !width || !height)
        return ANDROID_IMAGE_DECODER_BAD_PARAMETER;
    *width = std::max<int32_t>(1, decoder->header.width / sampleSize);
    *height = std::max<int32_t>(1, decoder->header.height / sampleSize);
    return ANDROID_IMAGE_DECODER_SUCCESS;
}

int AImageDecoder_setCrop(AImageDecoder* decoder, ARect crop) {
    if (!decoder)
        return ANDROID_IMAGE_DECODER_BAD_PARAMETER;
    if (crop.left == 0 && crop.top == 0 && crop.right == 0 && crop.bottom == 0) {
        decoder->has_crop = false;
        decoder->crop = {0, 0, 0, 0};
        return ANDROID_IMAGE_DECODER_SUCCESS;
    }
    if (crop.left < 0 || crop.top < 0 || crop.right <= crop.left || crop.bottom <= crop.top ||
        crop.right > decoder->target_width || crop.bottom > decoder->target_height)
        return ANDROID_IMAGE_DECODER_BAD_PARAMETER;
    decoder->crop = crop;
    decoder->has_crop = true;
    return ANDROID_IMAGE_DECODER_SUCCESS;
}

size_t AImageDecoder_getMinimumStride(AImageDecoder* decoder) {
    if (!decoder)
        return 0;
    int32_t out_w =
        decoder->has_crop ? (decoder->crop.right - decoder->crop.left) : decoder->target_width;
    size_t bpp = bytes_per_pixel(decoder->output_format);
    if (out_w <= 0 || static_cast<size_t>(out_w) > std::numeric_limits<size_t>::max() / bpp)
        return 0;
    return static_cast<size_t>(out_w) * bpp;
}

int AImageDecoder_decodeImage(AImageDecoder* decoder, void* pixels, size_t stride, size_t size) {
    if (!decoder || !pixels)
        return ANDROID_IMAGE_DECODER_BAD_PARAMETER;
    if (decoder->header.width <= 0 || decoder->header.height <= 0 || decoder->target_width <= 0 ||
        decoder->target_height <= 0)
        return ANDROID_IMAGE_DECODER_BAD_PARAMETER;
    if (static_cast<size_t>(decoder->header.width) >
        std::numeric_limits<size_t>::max() / 4 / static_cast<size_t>(decoder->header.height))
        return ANDROID_IMAGE_DECODER_BAD_PARAMETER;
    const size_t src_bytes = static_cast<size_t>(decoder->header.width) *
                             static_cast<size_t>(decoder->header.height) * 4;
    if (decoder->straight_rgba.size() < src_bytes)
        return ANDROID_IMAGE_DECODER_BAD_PARAMETER;

    int32_t ox = decoder->has_crop ? decoder->crop.left : 0;
    int32_t oy = decoder->has_crop ? decoder->crop.top : 0;
    int32_t out_w =
        decoder->has_crop ? (decoder->crop.right - decoder->crop.left) : decoder->target_width;
    int32_t out_h =
        decoder->has_crop ? (decoder->crop.bottom - decoder->crop.top) : decoder->target_height;
    if (ox < 0 || oy < 0 || out_w <= 0 || out_h <= 0 || ox > decoder->target_width - out_w ||
        oy > decoder->target_height - out_h)
        return ANDROID_IMAGE_DECODER_BAD_PARAMETER;

    size_t min_stride = AImageDecoder_getMinimumStride(decoder);
    if (min_stride == 0 || stride < min_stride ||
        stride > std::numeric_limits<size_t>::max() / static_cast<size_t>(out_h) ||
        size < stride * static_cast<size_t>(out_h))
        return ANDROID_IMAGE_DECODER_BAD_PARAMETER;

    auto* dst_base = static_cast<uint8_t*>(pixels);
    for (int32_t y = 0; y < out_h; ++y) {
        size_t sy_sz = (static_cast<size_t>(oy) + static_cast<size_t>(y)) *
                       static_cast<size_t>(decoder->header.height) /
                       static_cast<size_t>(decoder->target_height);
        int32_t sy =
            static_cast<int32_t>(std::min(sy_sz, static_cast<size_t>(decoder->header.height - 1)));
        uint8_t* dst_row = dst_base + static_cast<size_t>(y) * stride;
        for (int32_t x = 0; x < out_w; ++x) {
            size_t sx_sz = (static_cast<size_t>(ox) + static_cast<size_t>(x)) *
                           static_cast<size_t>(decoder->header.width) /
                           static_cast<size_t>(decoder->target_width);
            int32_t sx = static_cast<int32_t>(
                std::min(sx_sz, static_cast<size_t>(decoder->header.width - 1)));
            const uint8_t* src =
                decoder->straight_rgba.data() +
                (static_cast<size_t>(sy) * static_cast<size_t>(decoder->header.width) +
                 static_cast<size_t>(sx)) *
                    4;
            uint8_t r = src[0], g = src[1], b = src[2], a = src[3];
            size_t dx_idx = static_cast<size_t>(x);
            if (decoder->output_format == kFormatAlpha8) {
                dst_row[dx_idx] = a;
            } else if (decoder->output_format == kFormatRgb565) {
                uint16_t v = pack_rgb565(r, g, b);
                std::memcpy(dst_row + dx_idx * 2, &v, 2);
            } else {
                if (!decoder->unpremultiplied && a < 255) {
                    r = static_cast<uint8_t>((r * a + 127) / 255);
                    g = static_cast<uint8_t>((g * a + 127) / 255);
                    b = static_cast<uint8_t>((b * a + 127) / 255);
                }
                dst_row[dx_idx * 4 + 0] = r;
                dst_row[dx_idx * 4 + 1] = g;
                dst_row[dx_idx * 4 + 2] = b;
                dst_row[dx_idx * 4 + 3] = a;
            }
        }
    }
    return ANDROID_IMAGE_DECODER_SUCCESS;
}

bool AImageDecoder_isAnimated(AImageDecoder*) {
    return false;
}
int32_t AImageDecoder_getRepeatCount(AImageDecoder*) {
    return 0;
}
int AImageDecoder_advanceFrame(AImageDecoder* decoder) {
    if (!decoder)
        return ANDROID_IMAGE_DECODER_BAD_PARAMETER;
    return ANDROID_IMAGE_DECODER_FINISHED;
}
int AImageDecoder_rewind(AImageDecoder* decoder) {
    if (!decoder)
        return ANDROID_IMAGE_DECODER_BAD_PARAMETER;
    decoder->frame_index = 0;
    return ANDROID_IMAGE_DECODER_SUCCESS;
}
int AImageDecoder_getFrameInfo(AImageDecoder* decoder, AImageDecoderFrameInfo* info) {
    if (!decoder || !info)
        return ANDROID_IMAGE_DECODER_BAD_PARAMETER;
    info->duration_ns = 0;
    info->rect = {0, 0, decoder->header.width, decoder->header.height};
    info->has_alpha = decoder->header.alpha_flags != kAlphaOpaque;
    return ANDROID_IMAGE_DECODER_SUCCESS;
}
void AImageDecoder_setInternallyHandleDisposePrevious(AImageDecoder* decoder, bool handle) {
    if (decoder)
        decoder->handle_dispose = handle;
}

AImageDecoderFrameInfo* AImageDecoderFrameInfo_create() {
    return new (std::nothrow) AImageDecoderFrameInfo();
}
void AImageDecoderFrameInfo_delete(AImageDecoderFrameInfo* info) {
    delete info;
}
int64_t AImageDecoderFrameInfo_getDuration(const AImageDecoderFrameInfo* info) {
    return info ? info->duration_ns : 0;
}
ARect AImageDecoderFrameInfo_getFrameRect(const AImageDecoderFrameInfo* info) {
    return info ? info->rect : ARect{0, 0, 0, 0};
}
bool AImageDecoderFrameInfo_hasAlphaWithinBounds(const AImageDecoderFrameInfo* info) {
    return info ? info->has_alpha : false;
}
int32_t AImageDecoderFrameInfo_getDisposeOp(const AImageDecoderFrameInfo* info) {
    return info ? info->dispose_op : 0;
}
int32_t AImageDecoderFrameInfo_getBlendOp(const AImageDecoderFrameInfo* info) {
    return info ? info->blend_op : 0;
}

} // extern "C"

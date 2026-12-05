// SPDX-License-Identifier: GPL-3.0-only
// Verifies macOS libvpx VP8 decode via shiraz_vp8_* C API and NativeVideo JNI.

#include "shiraz/darwin/vp8_codec.hpp"
#include "shiraz/native_window.h"

#include <CoreVideo/CoreVideo.h>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <dlfcn.h>
#include <iostream>
#include <jni.h>
#include <stdexcept>
#include <string>
#include <vector>
#include <vpx/vp8cx.h>
#include <vpx/vpx_encoder.h>

namespace {

void require(bool cond, const char* msg) {
    if (!cond)
        throw std::runtime_error(msg);
}

struct FakeObj {
    enum Kind { kClass, kString, kByteArray, kLongArray, kObjectArray } kind;
    std::string text;
    std::vector<uint8_t> bytes;
    std::vector<jlong> longs;
    std::vector<FakeObj*> objs;
};

struct Harness {
    JNINativeInterface_ table{};
    JNIEnv env{};
    std::vector<FakeObj*> allocs;
    std::string lastException;

    Harness() {
        env.functions = &table;
        table.FindClass = [](JNIEnv* e, const char* name) -> jclass {
            auto* o = from(e)->make(FakeObj::kClass);
            o->text = name ? name : "";
            return reinterpret_cast<jclass>(o);
        };
        table.ThrowNew = [](JNIEnv* e, jclass, const char* msg) -> jint {
            from(e)->lastException = msg ? msg : "unknown";
            return 0;
        };
        table.DeleteLocalRef = [](JNIEnv*, jobject) {};
        table.ExceptionCheck = [](JNIEnv* e) -> jboolean {
            return from(e)->lastException.empty() ? JNI_FALSE : JNI_TRUE;
        };
        table.GetStringUTFChars = [](JNIEnv*, jstring s, jboolean* isCopy) -> const char* {
            if (isCopy)
                *isCopy = JNI_FALSE;
            return reinterpret_cast<FakeObj*>(s)->text.c_str();
        };
        table.ReleaseStringUTFChars = [](JNIEnv*, jstring, const char*) {};
        table.NewStringUTF = [](JNIEnv* e, const char* s) -> jstring {
            auto* o = from(e)->make(FakeObj::kString);
            o->text = s ? s : "";
            return reinterpret_cast<jstring>(o);
        };
        table.NewObjectArray = [](JNIEnv* e, jsize len, jclass, jobject init) -> jobjectArray {
            auto* o = from(e)->make(FakeObj::kObjectArray);
            o->objs.assign(static_cast<size_t>(len), reinterpret_cast<FakeObj*>(init));
            return reinterpret_cast<jobjectArray>(o);
        };
        table.SetObjectArrayElement = [](JNIEnv*, jobjectArray arr, jsize idx, jobject val) {
            reinterpret_cast<FakeObj*>(arr)->objs[static_cast<size_t>(idx)] =
                reinterpret_cast<FakeObj*>(val);
        };
        table.GetArrayLength = [](JNIEnv*, jarray arr) -> jsize {
            auto* o = reinterpret_cast<FakeObj*>(arr);
            if (!o)
                return 0;
            if (o->kind == FakeObj::kByteArray)
                return static_cast<jsize>(o->bytes.size());
            if (o->kind == FakeObj::kLongArray)
                return static_cast<jsize>(o->longs.size());
            return static_cast<jsize>(o->objs.size());
        };
        table.GetByteArrayRegion = [](JNIEnv*, jbyteArray arr, jsize start, jsize len, jbyte* buf) {
            auto* o = reinterpret_cast<FakeObj*>(arr);
            std::memcpy(buf, o->bytes.data() + start, static_cast<size_t>(len));
        };
        table.NewLongArray = [](JNIEnv* e, jsize len) -> jlongArray {
            auto* o = from(e)->make(FakeObj::kLongArray);
            o->longs.assign(static_cast<size_t>(len), 0);
            return reinterpret_cast<jlongArray>(o);
        };
        table.SetLongArrayRegion = [](JNIEnv*, jlongArray arr, jsize start, jsize len,
                                      const jlong* buf) {
            auto* o = reinterpret_cast<FakeObj*>(arr);
            std::memcpy(o->longs.data() + start, buf, static_cast<size_t>(len) * sizeof(jlong));
        };
    }

    ~Harness() {
        for (auto* o : allocs)
            delete o;
    }

    static Harness* from(JNIEnv* e) {
        return reinterpret_cast<Harness*>(reinterpret_cast<char*>(e) - offsetof(Harness, env));
    }

    FakeObj* make(FakeObj::Kind k) {
        auto* o = new FakeObj{k, {}, {}, {}, {}};
        allocs.push_back(o);
        return o;
    }

    jstring makeString(const std::string& s) {
        auto* o = make(FakeObj::kString);
        o->text = s;
        return reinterpret_cast<jstring>(o);
    }

    jbyteArray makeBytes(const std::vector<uint8_t>& data) {
        auto* o = make(FakeObj::kByteArray);
        o->bytes.resize(data.size());
        if (!data.empty())
            std::memcpy(o->bytes.data(), data.data(), data.size());
        return reinterpret_cast<jbyteArray>(o);
    }

    void clearException() {
        lastException.clear();
    }
};

uint8_t clampByte(int value) {
    if (value < 0)
        return 0;
    if (value > 255)
        return 255;
    return static_cast<uint8_t>(value);
}

std::vector<std::vector<uint8_t>> encodeSolidVp8(int width, int height, uint8_t r, uint8_t g,
                                                 uint8_t b, int count) {
    vpx_codec_iface_t* iface = vpx_codec_vp8_cx();
    require(iface != nullptr, "vpx_codec_vp8_cx unavailable");

    vpx_codec_enc_cfg_t cfg{};
    require(vpx_codec_enc_config_default(iface, &cfg, 0) == VPX_CODEC_OK,
            "vpx_codec_enc_config_default failed");
    cfg.g_w = static_cast<unsigned int>(width);
    cfg.g_h = static_cast<unsigned int>(height);
    cfg.g_timebase.num = 1;
    cfg.g_timebase.den = 30;
    cfg.rc_target_bitrate = 256;
    cfg.g_lag_in_frames = 0;

    vpx_codec_ctx_t enc{};
    require(vpx_codec_enc_init(&enc, iface, &cfg, 0) == VPX_CODEC_OK, "vpx_codec_enc_init failed");

    vpx_image_t raw{};
    require(vpx_img_alloc(&raw, VPX_IMG_FMT_I420, static_cast<unsigned int>(width),
                          static_cast<unsigned int>(height), 16) != nullptr,
            "vpx_img_alloc failed");

    const uint8_t yVal = clampByte(((66 * r + 129 * g + 25 * b + 128) >> 8) + 16);
    const uint8_t uVal = clampByte(((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128);
    const uint8_t vVal = clampByte(((112 * r - 94 * g - 18 * b + 128) >> 8) + 128);

    for (int row = 0; row < height; ++row) {
        std::memset(raw.planes[VPX_PLANE_Y] + static_cast<ptrdiff_t>(row) * raw.stride[VPX_PLANE_Y],
                    yVal, static_cast<size_t>(width));
    }
    for (int row = 0; row < height / 2; ++row) {
        std::memset(raw.planes[VPX_PLANE_U] + static_cast<ptrdiff_t>(row) * raw.stride[VPX_PLANE_U],
                    uVal, static_cast<size_t>(width / 2));
        std::memset(raw.planes[VPX_PLANE_V] + static_cast<ptrdiff_t>(row) * raw.stride[VPX_PLANE_V],
                    vVal, static_cast<size_t>(width / 2));
    }

    std::vector<std::vector<uint8_t>> packets;
    for (int i = 0; i < count; ++i) {
        const vpx_enc_frame_flags_t flags = (i == 0) ? VPX_EFLAG_FORCE_KF : 0;
        require(vpx_codec_encode(&enc, &raw, i, 1, flags, VPX_DL_REALTIME) == VPX_CODEC_OK,
                "vpx_codec_encode failed");
        vpx_codec_iter_t iter = nullptr;
        while (const vpx_codec_cx_pkt_t* pkt = vpx_codec_get_cx_data(&enc, &iter)) {
            if (pkt->kind == VPX_CODEC_CX_FRAME_PKT) {
                const auto* ptr = static_cast<const uint8_t*>(pkt->data.frame.buf);
                packets.emplace_back(ptr, ptr + pkt->data.frame.sz);
            }
        }
    }

    vpx_img_free(&raw);
    vpx_codec_destroy(&enc);
    require(static_cast<int>(packets.size()) == count, "unexpected VP8 encoded packet count");
    return packets;
}

} // namespace

int main(int argc, char** argv) {
    try {
        require(argc >= 2, "usage: test-vp8-codec /path/to/libshiraz-video.so");

        constexpr int kW = 64, kH = 64;
        constexpr uint8_t kR = 0xd0, kG = 0x50, kB = 0x20;
        auto packets = encodeSolidVp8(kW, kH, kR, kG, kB, 3);

        // 1. Direct C API: availability, bounds validation, IOSurface backing, flush, malformed
        // pkt.
        require(shiraz_vp8_available(), "shiraz_vp8_available returned false");
        require(shiraz_vp8_open(0, kH) == nullptr, "invalid width should be rejected");
        require(shiraz_vp8_open(kW, 9000) == nullptr, "oversized height should be rejected");

        void* direct = shiraz_vp8_open(kW, kH);
        require(direct != nullptr, "shiraz_vp8_open failed");

        CVPixelBufferRef frames[4]{};
        char err[256]{};
        int decoded = shiraz_vp8_decode(direct, packets[0].data(), packets[0].size(), frames, 4,
                                        err, sizeof(err));
        require(decoded == 1 && frames[0] != nullptr, "direct shiraz_vp8_decode failed");
        require(CVPixelBufferGetIOSurface(frames[0]) != nullptr,
                "VP8 CVPixelBuffer missing IOSurface");
        require(CVPixelBufferGetPixelFormatType(frames[0]) == kCVPixelFormatType_32BGRA,
                "VP8 CVPixelBuffer expected 32BGRA");
        require(CVPixelBufferGetWidth(frames[0]) == kW && CVPixelBufferGetHeight(frames[0]) == kH,
                "VP8 direct frame dimensions mismatch");
        CVPixelBufferRelease(frames[0]);
        frames[0] = nullptr;

        require(shiraz_vp8_flush(direct, err, sizeof(err)) == 0, "shiraz_vp8_flush failed");
        decoded = shiraz_vp8_decode(direct, packets[0].data(), packets[0].size(), frames, 4, err,
                                    sizeof(err));
        require(decoded == 1 && frames[0] != nullptr, "decode after shiraz_vp8_flush failed");
        require(CVPixelBufferGetIOSurface(frames[0]) != nullptr,
                "post-flush CVPixelBuffer missing IOSurface");
        CVPixelBufferRelease(frames[0]);
        frames[0] = nullptr;

        const uint8_t bogus[4] = {0xff, 0x00, 0x13, 0x37};
        err[0] = '\0';
        decoded = shiraz_vp8_decode(direct, bogus, sizeof(bogus), frames, 4, err, sizeof(err));
        require(decoded == -1 && err[0] != '\0', "malformed VP8 packet should fail with message");
        shiraz_vp8_close(direct);

        // 2. NativeVideo JNI round-trip through libshiraz-video.so into ANativeWindow.
        void* lib = dlopen(argv[1], RTLD_NOW | RTLD_LOCAL);
        if (!lib)
            throw std::runtime_error(std::string("dlopen failed: ") + dlerror());
        auto loadSym = [&](const char* name) {
            void* p = dlsym(lib, name);
            if (!p)
                throw std::runtime_error(std::string("missing symbol: ") + name);
            return p;
        };
        auto fnCodecs = reinterpret_cast<jobjectArray (*)(JNIEnv*, jclass)>(
            loadSym("Java_shiraz_runtime_NativeVideo_nativeCodecs"));
        auto fnOpen = reinterpret_cast<jlong (*)(JNIEnv*, jclass, jstring, jint, jint, jbyteArray)>(
            loadSym("Java_shiraz_runtime_NativeVideo_open"));
        auto fnCanQueue = reinterpret_cast<jboolean (*)(JNIEnv*, jclass, jlong)>(
            loadSym("Java_shiraz_runtime_NativeVideo_canQueue"));
        auto fnQueue =
            reinterpret_cast<void (*)(JNIEnv*, jclass, jlong, jbyteArray, jlong, jboolean)>(
                loadSym("Java_shiraz_runtime_NativeVideo_queue"));
        auto fnPoll = reinterpret_cast<jlongArray (*)(JNIEnv*, jclass, jlong)>(
            loadSym("Java_shiraz_runtime_NativeVideo_poll"));
        auto fnRelease = reinterpret_cast<void (*)(JNIEnv*, jclass, jlong, jint, jlong, jboolean)>(
            loadSym("Java_shiraz_runtime_NativeVideo_releaseFrame"));
        auto fnClose = reinterpret_cast<void (*)(JNIEnv*, jclass, jlong)>(
            loadSym("Java_shiraz_runtime_NativeVideo_close"));

        Harness h;
        auto* codecsArr = reinterpret_cast<FakeObj*>(fnCodecs(&h.env, nullptr));
        require(codecsArr != nullptr, "nativeCodecs returned null");
        bool hasVp8 = false;
        for (auto* s : codecsArr->objs) {
            if (s->text == "video/x-vnd.on2.vp8")
                hasVp8 = true;
        }
        require(hasVp8, "nativeCodecs missing video/x-vnd.on2.vp8");

        jlong dec = fnOpen(&h.env, nullptr, h.makeString("video/x-vnd.on2.vp8"), kW, kH, nullptr);
        require(dec != 0 && h.lastException.empty(), "NativeVideo.open VP8 failed");
        require(fnCanQueue(&h.env, nullptr, dec) == JNI_TRUE, "canQueue VP8 should be true");

        for (size_t i = 0; i < packets.size(); ++i) {
            fnQueue(&h.env, nullptr, dec, h.makeBytes(packets[i]), static_cast<jlong>(i * 33333),
                    (i + 1 == packets.size()) ? JNI_TRUE : JNI_FALSE);
            require(h.lastException.empty(), "NativeVideo.queue VP8 threw");
        }

        ANativeWindow* win = shiraz_window_create(kW, kH);
        require(win != nullptr, "shiraz_window_create failed");
        std::vector<uint32_t> readback(kW * kH, 0);
        int framesDecoded = 0;
        bool sawEos = false;
        for (int iter = 0; iter < 16 && !sawEos; ++iter) {
            auto* info = reinterpret_cast<FakeObj*>(fnPoll(&h.env, nullptr, dec));
            require(h.lastException.empty(), "NativeVideo.poll VP8 threw");
            if (!info)
                break;
            if (info->longs[0] < 0) {
                require(info->longs[3] == 16, "VP8 EOS slot must be 16");
                sawEos = true;
                break;
            }
            require(info->longs[0] == kW && info->longs[1] == kH, "VP8 decoded dimensions");
            fnRelease(&h.env, nullptr, dec, static_cast<jint>(info->longs[3]),
                      reinterpret_cast<jlong>(win), JNI_TRUE);
            require(h.lastException.empty(), "NativeVideo.releaseFrame VP8 threw");
            require(shiraz_window_copy_argb(win, readback.data(), readback.size()) == 0,
                    "shiraz_window_copy_argb failed");
            ++framesDecoded;
        }
        require(framesDecoded == 3, "expected 3 decoded VP8 frames");
        require(sawEos, "expected VP8 EOS signal");

        uint32_t center = readback[size_t(kH / 2) * kW + (kW / 2)];
        int dr = std::abs(int((center >> 16) & 0xff) - int(kR));
        int dg = std::abs(int((center >> 8) & 0xff) - int(kG));
        int db = std::abs(int(center & 0xff) - int(kB));
        require(dr < 30 && dg < 30 && db < 30, "VP8 decoded center pixel color mismatch");
        std::cout << "MACOS_VIDEO_ROUNDTRIP mime=video/x-vnd.on2.vp8 frames=" << framesDecoded
                  << " center=0x" << std::hex << center << std::dec << "\n";

        ANativeWindow_release(win);
        fnClose(&h.env, nullptr, dec);

        // 3. JNI malformed packet rejection.
        jlong errDec =
            fnOpen(&h.env, nullptr, h.makeString("video/x-vnd.on2.vp8"), kW, kH, nullptr);
        require(errDec != 0 && h.lastException.empty(), "NativeVideo.open errDec failed");
        fnQueue(&h.env, nullptr, errDec, h.makeBytes({0xff, 0x00, 0x13, 0x37}), 0, JNI_FALSE);
        require(!h.lastException.empty(), "expected JNI exception for malformed VP8 packet");
        h.clearException();
        fnClose(&h.env, nullptr, errDec);

        std::cout << "MACOS_VP8_CODEC_PASS\n";
        return 0;
    } catch (const std::exception& ex) {
        std::cerr << "FAIL: " << ex.what() << "\n";
        return 1;
    }
}

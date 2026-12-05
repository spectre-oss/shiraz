// SPDX-License-Identifier: GPL-3.0-only
#include "shiraz/darwin/guest/mediandk.hpp"
#include "shiraz/darwin/guest/elf.hpp"
#include "shiraz/image_reader.h"
#include "shiraz/media_crypto.h"
#include "shiraz/ndk/media_container.h"
#include <cstddef>
#include <dlfcn.h>
#include <map>
#include <mutex>
#include <string>

struct AMediaCodecBufferInfo {
    int32_t offset, size;
    int64_t presentationTimeUs;
    uint32_t flags;
};

// Prototypes implemented by native/media_ndk.cpp without header declarations in media_container.h.
extern "C" {
AMediaFormat* AMediaFormat_new(void);
int AMediaFormat_delete(AMediaFormat* format);
bool AMediaFormat_getInt32(AMediaFormat* format, const char* name, int32_t* out);
bool AMediaFormat_getInt64(AMediaFormat* format, const char* name, int64_t* out);
bool AMediaFormat_getString(AMediaFormat* format, const char* name, const char** out);
bool AMediaFormat_getBuffer(AMediaFormat* format, const char* name, void** out, size_t* size);
void AMediaFormat_setInt32(AMediaFormat* format, const char* name, int32_t value);
void AMediaFormat_setInt64(AMediaFormat* format, const char* name, int64_t value);
void AMediaFormat_setString(AMediaFormat* format, const char* name, const char* value);
void AMediaFormat_setBuffer(AMediaFormat* format, const char* name, const void* data, size_t size);
bool AMediaFormat_getFloat(AMediaFormat* format, const char* name, float* out);
void AMediaFormat_setFloat(AMediaFormat* format, const char* name, float value);
const char* AMediaFormat_toString(AMediaFormat* format);
AMediaCodec* AMediaCodec_createCodecByName(const char* name);
AMediaCodec* AMediaCodec_createDecoderByType(const char* mime_type);
AMediaCodec* AMediaCodec_createEncoderByType(const char* mime_type);
int AMediaCodec_delete(AMediaCodec* codec);
int AMediaCodec_configure(AMediaCodec* codec, const AMediaFormat* format, ANativeWindow* surface,
                          AMediaCrypto* crypto, uint32_t flags);
int AMediaCodec_start(AMediaCodec* codec);
int AMediaCodec_stop(AMediaCodec* codec);
int AMediaCodec_flush(AMediaCodec* codec);
ssize_t AMediaCodec_dequeueInputBuffer(AMediaCodec* codec, int64_t timeoutUs);
ssize_t AMediaCodec_dequeueOutputBuffer(AMediaCodec* codec, AMediaCodecBufferInfo* info,
                                        int64_t timeoutUs);
uint8_t* AMediaCodec_getInputBuffer(AMediaCodec* codec, size_t idx, size_t* out_size);
uint8_t* AMediaCodec_getOutputBuffer(AMediaCodec* codec, size_t idx, size_t* out_size);
AMediaFormat* AMediaCodec_getOutputFormat(AMediaCodec* codec);
int AMediaCodec_queueInputBuffer(AMediaCodec* codec, size_t idx, size_t offset, size_t size,
                                 uint64_t time, uint32_t flags);
int AMediaCodec_queueSecureInputBuffer(AMediaCodec* codec, size_t idx, size_t offset,
                                       AMediaCodecCryptoInfo* info, uint64_t time, uint32_t flags);
int AMediaCodec_releaseOutputBuffer(AMediaCodec* codec, size_t idx, bool render);
int AMediaCodec_releaseOutputBufferAtTime(AMediaCodec* codec, size_t idx, int64_t timestampNs);
int AMediaCodec_setParameters(AMediaCodec* codec, const AMediaFormat* params);
}

namespace shiraz::guest {
namespace {

static_assert(sizeof(ssize_t) == 8 && sizeof(size_t) == 8 && sizeof(ARect) == 16 &&
                  sizeof(AMediaDrmByteArray) == 16 && sizeof(AMediaDrmKeyValue) == 16 &&
                  sizeof(AMediaCodecBufferInfo) == 24 &&
                  offsetof(AMediaCodecBufferInfo, presentationTimeUs) == 8 &&
                  offsetof(AMediaCodecBufferInfo, flags) == 16 &&
                  sizeof(AMediaCodecOnAsyncNotifyCallback) == 32,
              "guest libmediandk.so requires LP64 AAPCS64 ABI layout compatibility");

struct MediaNdkRuntime {
    std::mutex mutex;
    std::map<std::string, void*> handles;
    int (*image_reader_set_listener)(AImageReader*, AImageReader_ImageListener*) = nullptr;
    int (*drm_set_event_listener)(AMediaDrm*, AMediaDrmEventListener) = nullptr;
};

MediaNdkRuntime& mediandk_runtime() {
    static auto* runtime = new MediaNdkRuntime();
    return *runtime;
}

void* retain_mediandk_library(const std::filesystem::path& library_path) {
    if (!library_path.is_absolute())
        throw ElfError("guest libmediandk requires an absolute path");
    const auto resolved = std::filesystem::canonical(library_path);
    if (resolved.filename() != "libmediandk.so")
        throw ElfError("guest libmediandk requires libmediandk.so");
    auto& rt = mediandk_runtime();
    std::lock_guard<std::mutex> lock(rt.mutex);
    const std::string key = resolved.string();
    auto it = rt.handles.find(key);
    if (it != rt.handles.end())
        return it->second;
    void* handle = ::dlopen(key.c_str(), RTLD_NOW | RTLD_LOCAL);
    if (!handle)
        throw ElfError("cannot load configured Darwin libmediandk.so");
    rt.handles.emplace(key, handle);
    return handle;
}

// Guest asynchronous listener/callback bridges: host never invokes unbridged guest pointers.
int guest_image_reader_set_listener(AImageReader* reader, AImageReader_ImageListener* listener) {
    if (!reader)
        return AMEDIA_ERROR_INVALID_PARAMETER;
    if (listener && listener->onImageAvailable)
        return AMEDIA_ERROR_UNSUPPORTED;
    auto fn = mediandk_runtime().image_reader_set_listener;
    return fn ? fn(reader, listener) : AMEDIA_ERROR_UNSUPPORTED;
}

int guest_drm_set_on_event_listener(AMediaDrm* drm, AMediaDrmEventListener listener) {
    if (listener)
        return AMEDIA_ERROR_UNSUPPORTED;
    auto fn = mediandk_runtime().drm_set_event_listener;
    return fn ? fn(drm, nullptr) : AMEDIA_OK;
}

void guest_data_source_set_read_at(AMediaDataSource*, AMediaDataSourceReadAt) {}
void guest_data_source_set_get_size(AMediaDataSource*, AMediaDataSourceGetSize) {}
void guest_data_source_set_close(AMediaDataSource*, AMediaDataSourceClose) {}
void guest_data_source_set_get_available_size(AMediaDataSource*, AMediaDataSourceGetAvailableSize) {
}

media_status_t guest_extractor_set_data_source_custom(AMediaExtractor* ex, AMediaDataSource* src) {
    if (!ex || !src)
        return AMEDIA_ERROR_INVALID_PARAMETER;
    return AMEDIA_ERROR_UNSUPPORTED;
}

} // namespace

Provider guest_mediandk_provider(const std::filesystem::path& library_path) {
    void* library = retain_mediandk_library(library_path);
    auto& rt = mediandk_runtime();

    Provider provider{"libmediandk.so", {}, {}, false};
    auto add = [&](const char* name, auto fn) {
        if (!fn)
            throw ElfError(std::string("configured libmediandk.so lacks ") + name);
        provider.exports.push_back(fixed_export(name, "", fn));
    };

#define GUEST_MEDIANDK(NAME)                                                                       \
    add(#NAME, reinterpret_cast<decltype(&::NAME)>(::dlsym(library, #NAME)))

    // AImage / AImageReader
    GUEST_MEDIANDK(AImage_delete);
    GUEST_MEDIANDK(AImage_deleteAsync);
    GUEST_MEDIANDK(AImage_getCropRect);
    GUEST_MEDIANDK(AImage_getFormat);
    GUEST_MEDIANDK(AImage_getHardwareBuffer);
    GUEST_MEDIANDK(AImage_getHeight);
    GUEST_MEDIANDK(AImage_getNumberOfPlanes);
    GUEST_MEDIANDK(AImage_getPlaneData);
    GUEST_MEDIANDK(AImage_getPlanePixelStride);
    GUEST_MEDIANDK(AImage_getPlaneRowStride);
    GUEST_MEDIANDK(AImage_getTimestamp);
    GUEST_MEDIANDK(AImage_getWidth);
    GUEST_MEDIANDK(AImageReader_acquireLatestImage);
    GUEST_MEDIANDK(AImageReader_acquireLatestImageAsync);
    GUEST_MEDIANDK(AImageReader_acquireNextImage);
    GUEST_MEDIANDK(AImageReader_acquireNextImageAsync);
    GUEST_MEDIANDK(AImageReader_delete);
    GUEST_MEDIANDK(AImageReader_getFormat);
    GUEST_MEDIANDK(AImageReader_getHeight);
    GUEST_MEDIANDK(AImageReader_getMaxImages);
    GUEST_MEDIANDK(AImageReader_getWidth);
    GUEST_MEDIANDK(AImageReader_getWindow);
    GUEST_MEDIANDK(AImageReader_new);
    GUEST_MEDIANDK(AImageReader_newWithUsage);
    rt.image_reader_set_listener = reinterpret_cast<decltype(&::AImageReader_setImageListener)>(
        ::dlsym(library, "AImageReader_setImageListener"));
    add("AImageReader_setImageListener", &guest_image_reader_set_listener);

    // AMediaCodec
    GUEST_MEDIANDK(AMediaCodec_configure);
    GUEST_MEDIANDK(AMediaCodec_createCodecByName);
    GUEST_MEDIANDK(AMediaCodec_createDecoderByType);
    GUEST_MEDIANDK(AMediaCodec_createEncoderByType);
    GUEST_MEDIANDK(AMediaCodec_createInputSurface);
    GUEST_MEDIANDK(AMediaCodec_createPersistentInputSurface);
    GUEST_MEDIANDK(AMediaCodec_delete);
    GUEST_MEDIANDK(AMediaCodec_dequeueInputBuffer);
    GUEST_MEDIANDK(AMediaCodec_dequeueOutputBuffer);
    GUEST_MEDIANDK(AMediaCodec_flush);
    GUEST_MEDIANDK(AMediaCodec_getInputBuffer);
    GUEST_MEDIANDK(AMediaCodec_getInputFormat);
    GUEST_MEDIANDK(AMediaCodec_getName);
    GUEST_MEDIANDK(AMediaCodec_getOutputBuffer);
    GUEST_MEDIANDK(AMediaCodec_getOutputFormat);
    GUEST_MEDIANDK(AMediaCodec_queueInputBuffer);
    GUEST_MEDIANDK(AMediaCodec_queueSecureInputBuffer);
    GUEST_MEDIANDK(AMediaCodec_releaseName);
    GUEST_MEDIANDK(AMediaCodec_releaseOutputBuffer);
    GUEST_MEDIANDK(AMediaCodec_releaseOutputBufferAtTime);
    provider.exports.push_back(
        {"AMediaCodec_setAsyncNotifyCallback", "",
         reinterpret_cast<uintptr_t>(closure([](Capture& capture) {
             return_value(capture, static_cast<media_status_t>(AMEDIA_ERROR_INVALID_PARAMETER));
         })),
         SymbolKind::Function, "mediandk/async-callback-rejected", false});
    GUEST_MEDIANDK(AMediaCodec_setInputSurface);
    GUEST_MEDIANDK(AMediaCodec_setOutputSurface);
    GUEST_MEDIANDK(AMediaCodec_setParameters);
    GUEST_MEDIANDK(AMediaCodec_signalEndOfInputStream);
    GUEST_MEDIANDK(AMediaCodec_start);
    GUEST_MEDIANDK(AMediaCodec_stop);

    // AMediaCodecCryptoInfo
    GUEST_MEDIANDK(AMediaCodecCryptoInfo_delete);
    GUEST_MEDIANDK(AMediaCodecCryptoInfo_getClearBytes);
    GUEST_MEDIANDK(AMediaCodecCryptoInfo_getEncryptedBytes);
    GUEST_MEDIANDK(AMediaCodecCryptoInfo_getIV);
    GUEST_MEDIANDK(AMediaCodecCryptoInfo_getKey);
    GUEST_MEDIANDK(AMediaCodecCryptoInfo_getMode);
    GUEST_MEDIANDK(AMediaCodecCryptoInfo_getNumSubSamples);
    GUEST_MEDIANDK(AMediaCodecCryptoInfo_new);
    GUEST_MEDIANDK(AMediaCodecCryptoInfo_setPattern);

    // AMediaCrypto & AMediaDrm
    GUEST_MEDIANDK(AMediaCrypto_delete);
    GUEST_MEDIANDK(AMediaCrypto_isCryptoSchemeSupported);
    GUEST_MEDIANDK(AMediaCrypto_new);
    GUEST_MEDIANDK(AMediaCrypto_requiresSecureDecoderComponent);
    GUEST_MEDIANDK(AMediaDrm_closeSession);
    GUEST_MEDIANDK(AMediaDrm_createByUUID);
    GUEST_MEDIANDK(AMediaDrm_getKeyRequest);
    GUEST_MEDIANDK(AMediaDrm_getProvisionRequest);
    GUEST_MEDIANDK(AMediaDrm_isCryptoSchemeSupported);
    GUEST_MEDIANDK(AMediaDrm_openSession);
    GUEST_MEDIANDK(AMediaDrm_provideKeyResponse);
    GUEST_MEDIANDK(AMediaDrm_provideProvisionResponse);
    GUEST_MEDIANDK(AMediaDrm_release);
    rt.drm_set_event_listener = reinterpret_cast<decltype(&::AMediaDrm_setOnEventListener)>(
        ::dlsym(library, "AMediaDrm_setOnEventListener"));
    add("AMediaDrm_setOnEventListener", &guest_drm_set_on_event_listener);
    GUEST_MEDIANDK(AMediaDrm_setPropertyByteArray);
    GUEST_MEDIANDK(AMediaDrm_setPropertyString);

    // AMediaDataSource
    GUEST_MEDIANDK(AMediaDataSource_close);
    GUEST_MEDIANDK(AMediaDataSource_delete);
    GUEST_MEDIANDK(AMediaDataSource_new);
    add("AMediaDataSource_setClose", &guest_data_source_set_close);
    add("AMediaDataSource_setGetAvailableSize", &guest_data_source_set_get_available_size);
    add("AMediaDataSource_setGetSize", &guest_data_source_set_get_size);
    add("AMediaDataSource_setReadAt", &guest_data_source_set_read_at);
    GUEST_MEDIANDK(AMediaDataSource_setUserdata);

    // AMediaExtractor
    GUEST_MEDIANDK(AMediaExtractor_advance);
    GUEST_MEDIANDK(AMediaExtractor_delete);
    GUEST_MEDIANDK(AMediaExtractor_getCachedDuration);
    GUEST_MEDIANDK(AMediaExtractor_getFileFormat);
    GUEST_MEDIANDK(AMediaExtractor_getSampleFlags);
    GUEST_MEDIANDK(AMediaExtractor_getSampleSize);
    GUEST_MEDIANDK(AMediaExtractor_getSampleTime);
    GUEST_MEDIANDK(AMediaExtractor_getSampleTrackIndex);
    GUEST_MEDIANDK(AMediaExtractor_getTrackCount);
    GUEST_MEDIANDK(AMediaExtractor_getTrackFormat);
    GUEST_MEDIANDK(AMediaExtractor_new);
    GUEST_MEDIANDK(AMediaExtractor_readSampleData);
    GUEST_MEDIANDK(AMediaExtractor_seekTo);
    GUEST_MEDIANDK(AMediaExtractor_selectTrack);
    GUEST_MEDIANDK(AMediaExtractor_setDataSource);
    add("AMediaExtractor_setDataSourceCustom", &guest_extractor_set_data_source_custom);
    GUEST_MEDIANDK(AMediaExtractor_setDataSourceFd);
    GUEST_MEDIANDK(AMediaExtractor_unselectTrack);

    // AMediaFormat
    GUEST_MEDIANDK(AMediaFormat_clear);
    GUEST_MEDIANDK(AMediaFormat_copy);
    GUEST_MEDIANDK(AMediaFormat_delete);
    GUEST_MEDIANDK(AMediaFormat_getBuffer);
    GUEST_MEDIANDK(AMediaFormat_getDouble);
    GUEST_MEDIANDK(AMediaFormat_getFloat);
    GUEST_MEDIANDK(AMediaFormat_getInt32);
    GUEST_MEDIANDK(AMediaFormat_getInt64);
    GUEST_MEDIANDK(AMediaFormat_getRect);
    GUEST_MEDIANDK(AMediaFormat_getSize);
    GUEST_MEDIANDK(AMediaFormat_getString);
    GUEST_MEDIANDK(AMediaFormat_new);
    GUEST_MEDIANDK(AMediaFormat_setBuffer);
    GUEST_MEDIANDK(AMediaFormat_setDouble);
    GUEST_MEDIANDK(AMediaFormat_setFloat);
    GUEST_MEDIANDK(AMediaFormat_setInt32);
    GUEST_MEDIANDK(AMediaFormat_setInt64);
    GUEST_MEDIANDK(AMediaFormat_setRect);
    GUEST_MEDIANDK(AMediaFormat_setSize);
    GUEST_MEDIANDK(AMediaFormat_setString);
    GUEST_MEDIANDK(AMediaFormat_toString);

    // AMediaMuxer
    GUEST_MEDIANDK(AMediaMuxer_addTrack);
    GUEST_MEDIANDK(AMediaMuxer_delete);
    GUEST_MEDIANDK(AMediaMuxer_new);
    GUEST_MEDIANDK(AMediaMuxer_setLocation);
    GUEST_MEDIANDK(AMediaMuxer_setOrientationHint);
    GUEST_MEDIANDK(AMediaMuxer_start);
    GUEST_MEDIANDK(AMediaMuxer_stop);
    GUEST_MEDIANDK(AMediaMuxer_writeSampleData);

#undef GUEST_MEDIANDK
    return provider;
}

} // namespace shiraz::guest

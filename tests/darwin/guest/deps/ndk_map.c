// SPDX-License-Identifier: GPL-3.0-only
#define GL_GLES_PROTOTYPES 1
#define GL_GLEXT_PROTOTYPES 1
#include <EGL/egl.h>
#include <GLES/gl.h>
#include <stddef.h>
#include <stdint.h>
#include <unistd.h>

// AAudio C ABI declarations (matching include/shiraz/ndk/aaudio.h).
typedef struct AAudioStreamStruct AAudioStream;
typedef struct AAudioStreamBuilderStruct AAudioStreamBuilder;
typedef int32_t aaudio_result_t;
typedef int32_t aaudio_format_t;
typedef int32_t aaudio_direction_t;
typedef int32_t aaudio_data_callback_result_t;
typedef aaudio_data_callback_result_t (*AAudioStream_dataCallback)(AAudioStream*, void*, void*,
                                                                   int32_t);

extern aaudio_result_t AAudio_createStreamBuilder(AAudioStreamBuilder** builder);
extern const char* AAudio_convertResultToText(aaudio_result_t returnCode);
extern void AAudioStreamBuilder_setSampleRate(AAudioStreamBuilder* builder, int32_t sampleRate);
extern void AAudioStreamBuilder_setChannelCount(AAudioStreamBuilder* builder, int32_t channelCount);
extern void AAudioStreamBuilder_setFormat(AAudioStreamBuilder* builder, aaudio_format_t format);
extern void AAudioStreamBuilder_setDirection(AAudioStreamBuilder* builder,
                                             aaudio_direction_t direction);
extern void AAudioStreamBuilder_setDataCallback(AAudioStreamBuilder* builder,
                                                AAudioStream_dataCallback callback, void* userData);
extern aaudio_result_t AAudioStreamBuilder_openStream(AAudioStreamBuilder* builder,
                                                      AAudioStream** stream);
extern aaudio_result_t AAudioStreamBuilder_delete(AAudioStreamBuilder* builder);
extern int32_t AAudioStream_getSampleRate(AAudioStream* stream);
extern int32_t AAudioStream_getChannelCount(AAudioStream* stream);
extern aaudio_result_t AAudioStream_requestStart(AAudioStream* stream);
extern aaudio_result_t AAudioStream_getTimestamp(AAudioStream* stream, int32_t clockid,
                                                 int64_t* framePosition, int64_t* timeNanoseconds);
extern aaudio_result_t AAudioStream_requestStop(AAudioStream* stream);
extern aaudio_result_t AAudioStream_close(AAudioStream* stream);

// MediaNDK C ABI declarations (matching include/shiraz/ndk/media_container.h & image_reader.h).
typedef struct AMediaFormat AMediaFormat;
typedef struct AImageReader AImageReader;
typedef struct AMediaExtractor AMediaExtractor;
typedef struct AMediaCodec AMediaCodec;
typedef struct AImageReader_ImageListener {
    void* context;
    void (*onImageAvailable)(void*, AImageReader*);
} AImageReader_ImageListener;

extern AMediaFormat* AMediaFormat_new(void);
extern int AMediaFormat_delete(AMediaFormat* format);
extern void AMediaFormat_setString(AMediaFormat* format, const char* name, const char* value);
extern void AMediaFormat_setInt32(AMediaFormat* format, const char* name, int32_t value);
extern void AMediaFormat_setInt64(AMediaFormat* format, const char* name, int64_t value);
extern int AMediaFormat_getString(AMediaFormat* format, const char* name, const char** out);
extern int AMediaFormat_getInt32(AMediaFormat* format, const char* name, int32_t* out);
extern int AMediaFormat_getInt64(AMediaFormat* format, const char* name, int64_t* out);
extern int AMediaFormat_copy(AMediaFormat* to, AMediaFormat* from);
extern const char* AMediaFormat_toString(AMediaFormat* format);

extern int AImageReader_new(int32_t width, int32_t height, int32_t format, int32_t maxImages,
                            AImageReader** reader);
extern int AImageReader_getWidth(AImageReader* reader, int32_t* width);
extern int AImageReader_getHeight(AImageReader* reader, int32_t* height);
extern int AImageReader_getMaxImages(AImageReader* reader, int32_t* maxImages);
extern int AImageReader_setImageListener(AImageReader* reader,
                                         AImageReader_ImageListener* listener);
extern void AImageReader_delete(AImageReader* reader);

extern AMediaExtractor* AMediaExtractor_new(void);
extern int AMediaExtractor_delete(AMediaExtractor* ex);
extern int AMediaCrypto_isCryptoSchemeSupported(const uint8_t* uuid);
extern AMediaCodec* AMediaCodec_createDecoderByType(const char* mime);

static int str_eq(const char* a, const char* b) {
    if (!a || !b)
        return 0;
    while (*a && *b) {
        if (*a != *b)
            return 0;
        ++a;
        ++b;
    }
    return *a == '\0' && *b == '\0';
}

static int str_contains(const char* haystack, const char* needle) {
    if (!haystack || !needle)
        return 0;
    if (!*needle)
        return 1;
    for (const char* h = haystack; *h; ++h) {
        const char* p = h;
        const char* q = needle;
        while (*p && *q && *p == *q) {
            ++p;
            ++q;
        }
        if (*q == '\0')
            return 1;
    }
    return 0;
}

static aaudio_data_callback_result_t on_aaudio_data(AAudioStream* stream, void* user_data,
                                                    void* audio_data, int32_t num_frames) {
    (void)stream;
    if (!user_data || !audio_data || num_frames <= 0)
        return 1; // AAUDIO_CALLBACK_RESULT_STOP
    int32_t* calls = (int32_t*)user_data;
    int32_t prev = __atomic_load_n(calls, __ATOMIC_RELAXED);
    __atomic_store_n(calls, prev + 1, __ATOMIC_RELEASE);
    return prev >= 0 ? 0 : 1; // AAUDIO_CALLBACK_RESULT_CONTINUE
}

static void dummy_image_listener(void* context, AImageReader* reader) {
    (void)context;
    (void)reader;
}

#define LOAD_EGL(TYPE, NAME)                                                                       \
    TYPE NAME = (TYPE)eglGetProcAddress(#NAME);                                                    \
    if (!NAME)                                                                                     \
    return __LINE__

int run_ndk_map(int* out_aaudio_calls, int* out_mediandk_rejected, int* out_gles1_tested) {
    // 1. libaaudio.so: builder, guest data callback execution, Linux CLOCK_MONOTONIC timestamp.
    const char* ok_text = AAudio_convertResultToText(0);
    if (!str_eq(ok_text, "AAUDIO_OK"))
        return __LINE__;

    AAudioStreamBuilder* builder = NULL;
    if (AAudio_createStreamBuilder(&builder) != 0 || !builder)
        return __LINE__;
    AAudioStreamBuilder_setSampleRate(builder, 48000);
    AAudioStreamBuilder_setChannelCount(builder, 2);
    AAudioStreamBuilder_setFormat(builder, 1);    // AAUDIO_FORMAT_PCM_I16
    AAudioStreamBuilder_setDirection(builder, 0); // AAUDIO_DIRECTION_OUTPUT

    int32_t calls = 0;
    AAudioStreamBuilder_setDataCallback(builder, &on_aaudio_data, &calls);

    AAudioStream* stream = NULL;
    if (AAudioStreamBuilder_openStream(builder, &stream) != 0 || !stream) {
        AAudioStreamBuilder_delete(builder);
        return __LINE__;
    }
    AAudioStreamBuilder_delete(builder);

    if (AAudioStream_getSampleRate(stream) != 48000 || AAudioStream_getChannelCount(stream) != 2) {
        AAudioStream_close(stream);
        return __LINE__;
    }
    if (AAudioStream_requestStart(stream) != 0) {
        AAudioStream_close(stream);
        return __LINE__;
    }

    for (int i = 0; i < 50; ++i) {
        if (__atomic_load_n(&calls, __ATOMIC_ACQUIRE) > 0)
            break;
        usleep(10000);
    }
    int32_t observed_calls = __atomic_load_n(&calls, __ATOMIC_ACQUIRE);
    if (observed_calls <= 0) {
        AAudioStream_requestStop(stream);
        AAudioStream_close(stream);
        return __LINE__;
    }

    int64_t frame_pos = -1;
    int64_t time_ns = -1;
    // Pass Linux CLOCK_MONOTONIC (1) through guest clock translation.
    if (AAudioStream_getTimestamp(stream, 1, &frame_pos, &time_ns) != 0 || frame_pos < 0 ||
        time_ns <= 0) {
        AAudioStream_requestStop(stream);
        AAudioStream_close(stream);
        return __LINE__;
    }

    if (AAudioStream_requestStop(stream) != 0 || AAudioStream_close(stream) != 0)
        return __LINE__;
    if (out_aaudio_calls)
        *out_aaudio_calls = observed_calls;

    // 2. libmediandk.so: AMediaFormat, AImageReader, AMediaExtractor, AMediaCrypto, AMediaCodec.
    AMediaFormat* fmt = AMediaFormat_new();
    AMediaFormat* copy = AMediaFormat_new();
    if (!fmt || !copy) {
        AMediaFormat_delete(fmt);
        AMediaFormat_delete(copy);
        return __LINE__;
    }
    AMediaFormat_setString(fmt, "mime", "video/avc");
    AMediaFormat_setInt32(fmt, "width", 1920);
    AMediaFormat_setInt64(fmt, "durationUs", 5000000LL);
    if (AMediaFormat_copy(copy, fmt) != 0) {
        AMediaFormat_delete(fmt);
        AMediaFormat_delete(copy);
        return __LINE__;
    }
    const char* mime = NULL;
    int32_t width = 0;
    int64_t dur = 0;
    if (!AMediaFormat_getString(copy, "mime", &mime) || !str_eq(mime, "video/avc") ||
        !AMediaFormat_getInt32(copy, "width", &width) || width != 1920 ||
        !AMediaFormat_getInt64(copy, "durationUs", &dur) || dur != 5000000LL) {
        AMediaFormat_delete(fmt);
        AMediaFormat_delete(copy);
        return __LINE__;
    }
    const char* desc = AMediaFormat_toString(copy);
    if (!str_contains(desc, "video/avc")) {
        AMediaFormat_delete(fmt);
        AMediaFormat_delete(copy);
        return __LINE__;
    }
    AMediaFormat_delete(fmt);
    AMediaFormat_delete(copy);

    AImageReader* reader = NULL;
    if (AImageReader_new(64, 32, 1, 2, &reader) != 0 || !reader)
        return __LINE__;
    int32_t rw = 0, rh = 0, rmax = 0;
    if (AImageReader_getWidth(reader, &rw) != 0 || rw != 64 ||
        AImageReader_getHeight(reader, &rh) != 0 || rh != 32 ||
        AImageReader_getMaxImages(reader, &rmax) != 0 || rmax != 2) {
        AImageReader_delete(reader);
        return __LINE__;
    }
    AImageReader_ImageListener listener = {NULL, &dummy_image_listener};
    int listener_rc = AImageReader_setImageListener(reader, &listener);
    if (listener_rc != -10002) {
        AImageReader_delete(reader);
        return __LINE__;
    }
    if (out_mediandk_rejected)
        *out_mediandk_rejected = 1;
    AImageReader_delete(reader);

    AMediaExtractor* ex = AMediaExtractor_new();
    if (!ex || AMediaExtractor_delete(ex) != 0)
        return __LINE__;
    uint8_t zero_uuid[16] = {0};
    if (AMediaCrypto_isCryptoSchemeSupported(zero_uuid) != 0)
        return __LINE__;
    if (AMediaCodec_createDecoderByType("video/avc") != NULL)
        return __LINE__;

    // 3. libGLESv1_CM.so: real ANGLE GLES 1.1 context + fixed-function state.
    LOAD_EGL(PFNEGLGETDISPLAYPROC, eglGetDisplay);
    LOAD_EGL(PFNEGLINITIALIZEPROC, eglInitialize);
    LOAD_EGL(PFNEGLTERMINATEPROC, eglTerminate);
    LOAD_EGL(PFNEGLBINDAPIPROC, eglBindAPI);
    LOAD_EGL(PFNEGLCHOOSECONFIGPROC, eglChooseConfig);
    LOAD_EGL(PFNEGLCREATEPBUFFERSURFACEPROC, eglCreatePbufferSurface);
    LOAD_EGL(PFNEGLCREATECONTEXTPROC, eglCreateContext);
    LOAD_EGL(PFNEGLMAKECURRENTPROC, eglMakeCurrent);
    LOAD_EGL(PFNEGLDESTROYSURFACEPROC, eglDestroySurface);
    LOAD_EGL(PFNEGLDESTROYCONTEXTPROC, eglDestroyContext);

    EGLDisplay dpy = eglGetDisplay(EGL_DEFAULT_DISPLAY);
    if (dpy == EGL_NO_DISPLAY)
        return __LINE__;
    EGLint major = 0, minor = 0;
    if (eglInitialize(dpy, &major, &minor) != EGL_TRUE || major < 1)
        return __LINE__;
    int rc = 0;
    EGLSurface surf = EGL_NO_SURFACE;
    EGLContext ctx = EGL_NO_CONTEXT;
    if (eglBindAPI(EGL_OPENGL_ES_API) != EGL_TRUE) {
        rc = __LINE__;
        goto egl_done;
    }
    const EGLint cfg_attrs[] = {EGL_SURFACE_TYPE,
                                EGL_PBUFFER_BIT,
                                EGL_RENDERABLE_TYPE,
                                EGL_OPENGL_ES_BIT,
                                EGL_RED_SIZE,
                                8,
                                EGL_GREEN_SIZE,
                                8,
                                EGL_BLUE_SIZE,
                                8,
                                EGL_ALPHA_SIZE,
                                8,
                                EGL_NONE};
    EGLConfig cfg = 0;
    EGLint cfg_count = 0;
    if (eglChooseConfig(dpy, cfg_attrs, &cfg, 1, &cfg_count) != EGL_TRUE || cfg_count < 1) {
        rc = __LINE__;
        goto egl_done;
    }
    const EGLint pbuf_attrs[] = {EGL_WIDTH, 8, EGL_HEIGHT, 8, EGL_NONE};
    surf = eglCreatePbufferSurface(dpy, cfg, pbuf_attrs);
    if (surf == EGL_NO_SURFACE) {
        rc = __LINE__;
        goto egl_done;
    }
    const EGLint ctx_attrs[] = {EGL_CONTEXT_CLIENT_VERSION, 1, EGL_NONE};
    ctx = eglCreateContext(dpy, cfg, EGL_NO_CONTEXT, ctx_attrs);
    if (ctx == EGL_NO_CONTEXT) {
        rc = __LINE__;
        goto egl_done;
    }
    if (eglMakeCurrent(dpy, surf, surf, ctx) != EGL_TRUE) {
        rc = __LINE__;
        goto egl_done;
    }

    const GLubyte* ver = glGetString(GL_VERSION);
    if (!ver) {
        rc = __LINE__;
        goto egl_done;
    }
    glMatrixMode(GL_PROJECTION);
    glLoadIdentity();
    glOrthof(-1.0f, 1.0f, -1.0f, 1.0f, -1.0f, 1.0f);
    glClearColor(0.25f, 0.5f, 0.75f, 1.0f);
    glClear(GL_COLOR_BUFFER_BIT);
    GLfloat proj[16] = {0};
    glGetFloatv(GL_PROJECTION_MATRIX, proj);
    if (proj[0] < 0.99f || proj[0] > 1.01f || proj[15] < 0.99f || proj[15] > 1.01f ||
        glGetError() != GL_NO_ERROR) {
        rc = __LINE__;
        goto egl_done;
    }
    if (out_gles1_tested)
        *out_gles1_tested = 1;

egl_done:
    eglMakeCurrent(dpy, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT);
    if (ctx != EGL_NO_CONTEXT)
        eglDestroyContext(dpy, ctx);
    if (surf != EGL_NO_SURFACE)
        eglDestroySurface(dpy, surf);
    eglTerminate(dpy);
    return rc;
}

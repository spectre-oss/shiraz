// SPDX-License-Identifier: GPL-3.0-only
// Live macOS ANGLE Metal producer + consumer test for AImageReader:
// 1) Render with ANGLE Metal into AImageReader_getWindow() under SHIRAZ_EGL_ZERO_COPY=require,
// 2) Wait for AImageReader_ImageListener callback and verify AImage_getPlaneData(),
// 3) Re-import AImage_getHardwareBuffer() as EGLImageKHR (EGL_NATIVE_BUFFER_ANDROID) and sample,
// 4) Retire an AImage with an invalid fence fd to verify poll() EBADF/POLLNVAL non-spinning.
#include "shiraz/hardware_buffer.h"
#include "shiraz/image_reader.h"

#include <EGL/egl.h>
#include <EGL/eglext.h>
#include <GLES3/gl3.h>

#include <GLES2/gl2ext.h>

#include <cassert>
#include <chrono>
#include <condition_variable>
#include <cstdint>
#include <cstdio>
#include <dlfcn.h>
#include <fcntl.h>
#include <mutex>
#include <string>
#include <unistd.h>

namespace {

template <typename Fn> Fn resolve(void* lib, const char* name) {
    Fn fn = reinterpret_cast<Fn>(dlsym(lib, name));
    assert(fn != nullptr);
    return fn;
}

GLuint compileShader(GLenum type, const char* src, PFNGLCREATESHADERPROC createShader,
                     PFNGLSHADERSOURCEPROC shaderSource, PFNGLCOMPILESHADERPROC compileShaderFn,
                     PFNGLGETSHADERIVPROC getShaderiv) {
    GLuint s = createShader(type);
    assert(s != 0);
    shaderSource(s, 1, &src, nullptr);
    compileShaderFn(s);
    GLint ok = 0;
    getShaderiv(s, GL_COMPILE_STATUS, &ok);
    assert(ok == GL_TRUE);
    return s;
}

struct ListenerState {
    std::mutex mutex;
    std::condition_variable cv;
    int calls = 0;
};

void onImageAvailable(void* ctx, AImageReader*) {
    auto* state = static_cast<ListenerState*>(ctx);
    std::lock_guard<std::mutex> lock(state->mutex);
    ++state->calls;
    state->cv.notify_all();
}

} // namespace

int main(int argc, char** argv) {
    assert(argc >= 2);
    const std::string libDir = argv[1];
    void* gles = dlopen((libDir + "/libGLESv2.dylib").c_str(), RTLD_NOW | RTLD_GLOBAL);
    void* shim = dlopen((libDir + "/libEGL_shim.so").c_str(), RTLD_NOW | RTLD_LOCAL);
    assert(gles && shim);

    auto getDisplay = resolve<PFNEGLGETDISPLAYPROC>(shim, "eglGetDisplay");
    auto initialize = resolve<PFNEGLINITIALIZEPROC>(shim, "eglInitialize");
    auto bindAPI = resolve<PFNEGLBINDAPIPROC>(shim, "eglBindAPI");
    auto chooseConfig = resolve<PFNEGLCHOOSECONFIGPROC>(shim, "eglChooseConfig");
    auto createContext = resolve<PFNEGLCREATECONTEXTPROC>(shim, "eglCreateContext");
    auto createWindow = resolve<PFNEGLCREATEWINDOWSURFACEPROC>(shim, "eglCreateWindowSurface");
    auto createPbuffer = resolve<PFNEGLCREATEPBUFFERSURFACEPROC>(shim, "eglCreatePbufferSurface");
    auto makeCurrent = resolve<PFNEGLMAKECURRENTPROC>(shim, "eglMakeCurrent");
    auto swapBuffers = resolve<PFNEGLSWAPBUFFERSPROC>(shim, "eglSwapBuffers");
    auto getProc = resolve<PFNEGLGETPROCADDRESSPROC>(shim, "eglGetProcAddress");
    auto destroyContext = resolve<PFNEGLDESTROYCONTEXTPROC>(shim, "eglDestroyContext");
    auto destroySurface = resolve<PFNEGLDESTROYSURFACEPROC>(shim, "eglDestroySurface");
    auto terminate = resolve<PFNEGLTERMINATEPROC>(shim, "eglTerminate");

    auto getNativeClientBuffer = reinterpret_cast<PFNEGLGETNATIVECLIENTBUFFERANDROIDPROC>(
        getProc("eglGetNativeClientBufferANDROID"));
    auto createImage = reinterpret_cast<PFNEGLCREATEIMAGEKHRPROC>(getProc("eglCreateImageKHR"));
    auto destroyImage = reinterpret_cast<PFNEGLDESTROYIMAGEKHRPROC>(getProc("eglDestroyImageKHR"));
    auto imageTargetTex2D = reinterpret_cast<PFNGLEGLIMAGETARGETTEXTURE2DOESPROC>(
        getProc("glEGLImageTargetTexture2DOES"));
    assert(getNativeClientBuffer && createImage && destroyImage && imageTargetTex2D);

    auto clearColor = resolve<PFNGLCLEARCOLORPROC>(gles, "glClearColor");
    auto clear = resolve<PFNGLCLEARPROC>(gles, "glClear");
    auto viewport = resolve<PFNGLVIEWPORTPROC>(gles, "glViewport");
    auto genTextures = resolve<PFNGLGENTEXTURESPROC>(gles, "glGenTextures");
    auto bindTexture = resolve<PFNGLBINDTEXTUREPROC>(gles, "glBindTexture");
    auto texParameteri = resolve<PFNGLTEXPARAMETERIPROC>(gles, "glTexParameteri");
    auto deleteTextures = resolve<PFNGLDELETETEXTURESPROC>(gles, "glDeleteTextures");
    auto genFramebuffers = resolve<PFNGLGENFRAMEBUFFERSPROC>(gles, "glGenFramebuffers");
    auto bindFramebuffer = resolve<PFNGLBINDFRAMEBUFFERPROC>(gles, "glBindFramebuffer");
    auto framebufferTexture2D =
        resolve<PFNGLFRAMEBUFFERTEXTURE2DPROC>(gles, "glFramebufferTexture2D");
    auto deleteFramebuffers = resolve<PFNGLDELETEFRAMEBUFFERSPROC>(gles, "glDeleteFramebuffers");
    auto texImage2D = resolve<PFNGLTEXIMAGE2DPROC>(gles, "glTexImage2D");
    auto createShader = resolve<PFNGLCREATESHADERPROC>(gles, "glCreateShader");
    auto shaderSource = resolve<PFNGLSHADERSOURCEPROC>(gles, "glShaderSource");
    auto compileShaderFn = resolve<PFNGLCOMPILESHADERPROC>(gles, "glCompileShader");
    auto getShaderiv = resolve<PFNGLGETSHADERIVPROC>(gles, "glGetShaderiv");
    auto createProgram = resolve<PFNGLCREATEPROGRAMPROC>(gles, "glCreateProgram");
    auto attachShader = resolve<PFNGLATTACHSHADERPROC>(gles, "glAttachShader");
    auto linkProgram = resolve<PFNGLLINKPROGRAMPROC>(gles, "glLinkProgram");
    auto getProgramiv = resolve<PFNGLGETPROGRAMIVPROC>(gles, "glGetProgramiv");
    auto useProgram = resolve<PFNGLUSEPROGRAMPROC>(gles, "glUseProgram");
    auto activeTexture = resolve<PFNGLACTIVETEXTUREPROC>(gles, "glActiveTexture");
    auto getUniformLocation = resolve<PFNGLGETUNIFORMLOCATIONPROC>(gles, "glGetUniformLocation");
    auto uniform1i = resolve<PFNGLUNIFORM1IPROC>(gles, "glUniform1i");
    auto drawArrays = resolve<PFNGLDRAWARRAYSPROC>(gles, "glDrawArrays");
    auto readPixels = resolve<PFNGLREADPIXELSPROC>(gles, "glReadPixels");
    auto getGlError = resolve<PFNGLGETERRORPROC>(gles, "glGetError");

    // 1. Create AImageReader + listener.
    AImageReader* reader = nullptr;
    assert(AImageReader_newWithUsage(64, 48, 1, 0x333, 3, &reader) == 0 && reader != nullptr);
    ListenerState listenerState{};
    AImageReader_ImageListener listener{&listenerState, &onImageAvailable};
    assert(AImageReader_setImageListener(reader, &listener) == 0);

    ANativeWindow* readerWin = nullptr;
    assert(AImageReader_getWindow(reader, &readerWin) == 0 && readerWin != nullptr);

    // 2. Render RGBA=(0x22, 0x66, 0xAA, 0xFF) through ANGLE Metal into the reader's ANativeWindow.
    EGLDisplay dpy = getDisplay(EGL_DEFAULT_DISPLAY);
    assert(dpy != EGL_NO_DISPLAY);
    assert(initialize(dpy, nullptr, nullptr) == EGL_TRUE);
    assert(bindAPI(EGL_OPENGL_ES_API) == EGL_TRUE);

    const EGLint cfgAttrs[] = {EGL_SURFACE_TYPE,
                               EGL_WINDOW_BIT | EGL_PBUFFER_BIT,
                               EGL_RENDERABLE_TYPE,
                               EGL_OPENGL_ES3_BIT,
                               EGL_RED_SIZE,
                               8,
                               EGL_GREEN_SIZE,
                               8,
                               EGL_BLUE_SIZE,
                               8,
                               EGL_ALPHA_SIZE,
                               8,
                               EGL_NONE};
    EGLConfig cfg = nullptr;
    EGLint numCfg = 0;
    assert(chooseConfig(dpy, cfgAttrs, &cfg, 1, &numCfg) == EGL_TRUE && numCfg >= 1);

    const EGLint ctxAttrs[] = {EGL_CONTEXT_CLIENT_VERSION, 3, EGL_NONE};
    EGLContext producerCtx = createContext(dpy, cfg, EGL_NO_CONTEXT, ctxAttrs);
    EGLContext consumerCtx = createContext(dpy, cfg, EGL_NO_CONTEXT, ctxAttrs);
    assert(producerCtx != EGL_NO_CONTEXT && consumerCtx != EGL_NO_CONTEXT);

    EGLSurface winSurf = createWindow(dpy, cfg, readerWin, nullptr);
    assert(winSurf != EGL_NO_SURFACE);
    assert(makeCurrent(dpy, winSurf, winSurf, producerCtx) == EGL_TRUE);
    viewport(0, 0, 64, 48);
    clearColor(0x22 / 255.0f, 0x66 / 255.0f, 0xAA / 255.0f, 1.0f);
    clear(GL_COLOR_BUFFER_BIT);
    assert(swapBuffers(dpy, winSurf) == EGL_TRUE);

    // 3. Acquire image after onImageAvailable fires and verify plane pixels.
    {
        std::unique_lock<std::mutex> lock(listenerState.mutex);
        assert(listenerState.cv.wait_for(lock, std::chrono::seconds(5),
                                         [&] { return listenerState.calls >= 1; }));
    }
    AImage* image = nullptr;
    assert(AImageReader_acquireNextImage(reader, &image) == 0 && image != nullptr);

    uint8_t* planeData = nullptr;
    int planeLength = 0;
    assert(AImage_getPlaneData(image, 0, &planeData, &planeLength) == 0 && planeData != nullptr);
    assert(planeLength >= 64 * 48 * 4);
    assert(planeData[0] == 0x22 && planeData[1] == 0x66 && planeData[2] == 0xAA &&
           planeData[3] == 0xFF);

    // 4. Re-import AImage_getHardwareBuffer() as EGLImageKHR into ANGLE Metal and sample in GLES3.
    AHardwareBuffer* ahb = nullptr;
    assert(AImage_getHardwareBuffer(image, &ahb) == 0 && ahb != nullptr);
    const EGLint pbAttrs[] = {EGL_WIDTH, 16, EGL_HEIGHT, 16, EGL_NONE};
    EGLSurface pb = createPbuffer(dpy, cfg, pbAttrs);
    assert(pb != EGL_NO_SURFACE);
    assert(makeCurrent(dpy, pb, pb, consumerCtx) == EGL_TRUE);

    EGLClientBuffer clientBuf = getNativeClientBuffer(ahb);
    assert(clientBuf != nullptr);
    const EGLint imgAttribs[] = {EGL_IMAGE_PRESERVED_KHR, EGL_TRUE, EGL_NONE};
    EGLImageKHR img =
        createImage(dpy, EGL_NO_CONTEXT, EGL_NATIVE_BUFFER_ANDROID, clientBuf, imgAttribs);
    assert(img != EGL_NO_IMAGE_KHR);

    GLuint srcTex = 0;
    genTextures(1, &srcTex);
    bindTexture(GL_TEXTURE_2D, srcTex);
    texParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
    texParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
    imageTargetTex2D(GL_TEXTURE_2D, img);
    assert(getGlError() == GL_NO_ERROR);

    GLuint dstTex = 0, fbo = 0;
    genTextures(1, &dstTex);
    bindTexture(GL_TEXTURE_2D, dstTex);
    texImage2D(GL_TEXTURE_2D, 0, GL_RGBA8, 16, 16, 0, GL_RGBA, GL_UNSIGNED_BYTE, nullptr);
    genFramebuffers(1, &fbo);
    bindFramebuffer(GL_FRAMEBUFFER, fbo);
    framebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, dstTex, 0);

    const char* vsSrc = "#version 300 es\n"
                        "void main() {\n"
                        "  vec2 p[3] = vec2[3](vec2(-1.0,-1.0), vec2(3.0,-1.0), vec2(-1.0,3.0));\n"
                        "  gl_Position = vec4(p[gl_VertexID], 0.0, 1.0);\n"
                        "}\n";
    const char* fsSrc = "#version 300 es\n"
                        "precision mediump float;\n"
                        "uniform sampler2D uTex;\n"
                        "out vec4 oColor;\n"
                        "void main() { oColor = texture(uTex, vec2(0.5, 0.5)); }\n";
    GLuint vs = compileShader(GL_VERTEX_SHADER, vsSrc, createShader, shaderSource, compileShaderFn,
                              getShaderiv);
    GLuint fs = compileShader(GL_FRAGMENT_SHADER, fsSrc, createShader, shaderSource,
                              compileShaderFn, getShaderiv);
    GLuint prog = createProgram();
    attachShader(prog, vs);
    attachShader(prog, fs);
    linkProgram(prog);
    GLint linked = 0;
    getProgramiv(prog, GL_LINK_STATUS, &linked);
    assert(linked == GL_TRUE);

    useProgram(prog);
    activeTexture(GL_TEXTURE0);
    bindTexture(GL_TEXTURE_2D, srcTex);
    uniform1i(getUniformLocation(prog, "uTex"), 0);
    viewport(0, 0, 16, 16);
    drawArrays(GL_TRIANGLES, 0, 3);
    assert(getGlError() == GL_NO_ERROR);

    uint8_t sampled[4] = {};
    readPixels(8, 8, 1, 1, GL_RGBA, GL_UNSIGNED_BYTE, sampled);
    assert(sampled[0] == 0x22 && sampled[1] == 0x66 && sampled[2] == 0xAA && sampled[3] == 0xFF);

    bindFramebuffer(GL_FRAMEBUFFER, 0);
    deleteFramebuffers(1, &fbo);
    deleteTextures(1, &dstTex);
    deleteTextures(1, &srcTex);
    assert(destroyImage(dpy, img) == EGL_TRUE);

    // 5. Retire first image via a signaled async fence pipe (initializing Retirement), then retire
    // a second GPU frame with an already-closed high fd so bad fences do not collide or spin.
    int validPipe[2] = {-1, -1};
    assert(pipe(validPipe) == 0);
    assert(write(validPipe[1], "x", 1) == 1);
    close(validPipe[1]);
    AImage_deleteAsync(image, validPipe[0]);

    // Produce a second frame and retire it with an already-closed high fd.
    assert(makeCurrent(dpy, winSurf, winSurf, producerCtx) == EGL_TRUE);
    clearColor(0x11 / 255.0f, 0x44 / 255.0f, 0x88 / 255.0f, 1.0f);
    clear(GL_COLOR_BUFFER_BIT);
    assert(swapBuffers(dpy, winSurf) == EGL_TRUE);
    {
        std::unique_lock<std::mutex> lock(listenerState.mutex);
        assert(listenerState.cv.wait_for(lock, std::chrono::seconds(5),
                                         [&] { return listenerState.calls >= 2; }));
    }
    AImage* second = nullptr;
    assert(AImageReader_acquireNextImage(reader, &second) == 0 && second != nullptr);
    int badFd = fcntl(STDIN_FILENO, F_DUPFD, 64);
    assert(badFd >= 64);
    close(badFd);
    AImage_deleteAsync(second, badFd);

    makeCurrent(dpy, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT);
    destroySurface(dpy, pb);
    destroySurface(dpy, winSurf);
    destroyContext(dpy, consumerCtx);
    destroyContext(dpy, producerCtx);
    terminate(dpy);
    AImageReader_delete(reader);
    dlclose(shim);
    dlclose(gles);

    std::puts("IMAGE_READER_GPU_PRODUCER_PASS");
    return 0;
}

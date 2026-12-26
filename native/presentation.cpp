// SPDX-License-Identifier: GPL-3.0-only
#include "shiraz/presentation.hpp"
#include "shiraz/gpu.hpp"
#include <SDL.h>
#include "shiraz/sdl_keyboard.hpp"
#include <deque>
#include <vector>
#include <unordered_map>
#include <utility>
#include <atomic>
#include "shiraz/live_input.hpp"
#include "shiraz/presentation_input.hpp"
#if defined(__APPLE__)
#include "shiraz/darwin/metal_probe.hpp"
#include "shiraz/frame_export.hpp"
#include <CoreFoundation/CoreFoundation.h>
#include <SDL_syswm.h>
#include <cstdint>
#endif
#if defined(_WIN32)
#include "shiraz/win32/d3d11_probe.hpp"
#endif
#include "shiraz/window_aspect.hpp"
#include <cstring>
#include <iostream>
#include <memory>
#include <mutex>
#include <stdexcept>
#include <time.h>
#include <limits>
#include <fstream>
#include <sstream>
#include <cstdlib>
#include <algorithm>
#include <chrono>
#include <cstdio>
#if defined(__APPLE__)
#include <dlfcn.h>
#endif
#if defined(__linux__)
#include "shiraz/linux/input_boost.hpp"
#include "shiraz/linux/presentation_pacing.hpp"
#include <cerrno>
#include <thread>
#include <dlfcn.h>
#include <fcntl.h>
#include <linux/fb.h>
#include <sys/ioctl.h>
#include <sys/mman.h>
#include <unistd.h>
#include "linux/osk_dbus.inc"
#endif

namespace shiraz {
namespace {
#if defined(__linux__)
void notify_linux_choreographer_refresh(float hz) {
    using SetRateFn = void (*)(float);
    static SetRateFn fn = nullptr;
    if (!fn)
        fn = reinterpret_cast<SetRateFn>(
            dlsym(RTLD_DEFAULT, "shiraz_choreographer_set_refresh_rate"));
    if (fn && hz >= 24.0f && hz <= 480.0f)
        fn(hz);
}
void notify_linux_choreographer_vsync(float hz) {
    using NoteVsyncFn = void (*)(int64_t, int64_t);
    static NoteVsyncFn fn = nullptr;
    if (!fn)
        fn = reinterpret_cast<NoteVsyncFn>(dlsym(RTLD_DEFAULT, "shiraz_choreographer_note_vsync"));
    if (!fn)
        return;
    timespec ts{};
    if (clock_gettime(CLOCK_MONOTONIC, &ts) != 0)
        return;
    const int64_t nowNs = int64_t(ts.tv_sec) * 1000000000LL + ts.tv_nsec;
    const int64_t periodNs = (hz >= 24.0f && hz <= 480.0f)
                                 ? static_cast<int64_t>(1000000000.0 / static_cast<double>(hz))
                                 : 0;
    fn(nowNs, periodNs);
}
// Zero-copy Linux framebuffer sink (SHIRAZ_PRESENT_FB=/dev/fb0) for headless
// VM/browser hosts such as unkernel's kwfb XRGB8888 framebuffer.
struct LinuxFbSink {
    std::string path;
    int fd = -1;
    void* mapped = nullptr;
    size_t mapLen = 0;
    uint32_t stride = 0;
    int fbWidth = 0;
    int fbHeight = 0;
    int requestedWidth = 0;
    int requestedHeight = 0;
    bool enabled = false;
    bool failed = false;

    LinuxFbSink() {
        const char* configured = std::getenv("SHIRAZ_PRESENT_FB");
        if (configured && *configured) {
            path = configured;
            enabled = true;
        }
    }
    LinuxFbSink(const LinuxFbSink&) = delete;
    LinuxFbSink& operator=(const LinuxFbSink&) = delete;

    void unmap() {
        if (mapped) {
            munmap(mapped, mapLen);
            mapped = nullptr;
            mapLen = 0;
        }
        stride = 0;
        fbWidth = 0;
        fbHeight = 0;
        requestedWidth = 0;
        requestedHeight = 0;
    }

    ~LinuxFbSink() {
        unmap();
        if (fd >= 0) {
            close(fd);
            fd = -1;
        }
    }

    void disable(const char* reason) {
        std::cerr << "SHIRAZ_FB_FALLBACK path=" << path << " reason=" << reason
                  << " errno=" << errno << "\n";
        unmap();
        if (fd >= 0) {
            close(fd);
            fd = -1;
        }
        failed = true;
    }

    bool configure(int cw, int ch) {
        if (mapped && requestedWidth == cw && requestedHeight == ch)
            return true;
        // kwfb requires zero active mmaps before FBIOPUT_VSCREENINFO can resize.
        unmap();
        if (fd < 0) {
            fd = open(path.c_str(), O_RDWR | O_CLOEXEC);
            if (fd < 0) {
                disable("open");
                return false;
            }
        }
        fb_var_screeninfo vinfo{};
        if (ioctl(fd, FBIOGET_VSCREENINFO, &vinfo) != 0) {
            disable("vscreeninfo");
            return false;
        }
        if (int(vinfo.xres) != cw || int(vinfo.yres) != ch || vinfo.bits_per_pixel != 32) {
            fb_var_screeninfo desired = vinfo;
            desired.xres = static_cast<uint32_t>(cw);
            desired.yres = static_cast<uint32_t>(ch);
            desired.xres_virtual = static_cast<uint32_t>(cw);
            desired.yres_virtual = static_cast<uint32_t>(ch);
            desired.xoffset = 0;
            desired.yoffset = 0;
            desired.bits_per_pixel = 32;
            (void)ioctl(fd, FBIOPUT_VSCREENINFO, &desired);
            if (ioctl(fd, FBIOGET_VSCREENINFO, &vinfo) != 0) {
                disable("vscreeninfo-after-put");
                return false;
            }
        }
        fb_fix_screeninfo finfo{};
        if (ioctl(fd, FBIOGET_FSCREENINFO, &finfo) != 0) {
            disable("fscreeninfo");
            return false;
        }
        if (vinfo.bits_per_pixel != 32 || vinfo.xres == 0 || vinfo.yres == 0 ||
            finfo.line_length < vinfo.xres * 4 ||
            finfo.smem_len < uint64_t(finfo.line_length) * vinfo.yres) {
            errno = EINVAL;
            disable("geometry");
            return false;
        }
        void* ptr = mmap(nullptr, finfo.smem_len, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
        if (ptr == MAP_FAILED) {
            disable("mmap");
            return false;
        }
        mapped = ptr;
        mapLen = finfo.smem_len;
        stride = finfo.line_length;
        fbWidth = static_cast<int>(vinfo.xres);
        fbHeight = static_cast<int>(vinfo.yres);
        requestedWidth = cw;
        requestedHeight = ch;
        std::cerr << "SHIRAZ_FB path=" << path << " mode=" << fbWidth << "x" << fbHeight
                  << " stride=" << stride << "\n";
        return true;
    }

    bool present(SDL_Renderer* renderer) {
        if (!enabled || failed)
            return false;
        int cw = 0, ch = 0;
        if (SDL_GetRendererOutputSize(renderer, &cw, &ch) != 0 || cw <= 0 || ch <= 0 || cw > 8192 ||
            ch > 8192 || int64_t(cw) * ch > 16 * 1024 * 1024)
            return false;
        if (!configure(cw, ch))
            return false;
        // Little-endian SDL_PIXELFORMAT_ARGB8888 has identical B,G,R,A byte order to
        // Linux DRM FOURCC_XRGB8888, so SDL reads directly into the mapped framebuffer.
        if (cw == fbWidth && ch == fbHeight) {
            return SDL_RenderReadPixels(renderer, nullptr, SDL_PIXELFORMAT_ARGB8888, mapped,
                                        static_cast<int>(stride)) == 0;
        }
        const int copyW = std::min(cw, fbWidth);
        const int copyH = std::min(ch, fbHeight);
        std::memset(mapped, 0, static_cast<size_t>(fbHeight) * stride);
        SDL_Rect rect{0, 0, copyW, copyH};
        return SDL_RenderReadPixels(renderer, &rect, SDL_PIXELFORMAT_ARGB8888, mapped,
                                    static_cast<int>(stride)) == 0;
    }
};
#endif
bool mouse_as_touch() {
    const char* value = std::getenv("SHIRAZ_MOUSE_AS_TOUCH");
    if (!value || !std::strcmp(value, "0"))
        return false;
    if (!std::strcmp(value, "1"))
        return true;
    throw std::invalid_argument("SHIRAZ_MOUSE_AS_TOUCH must be 0 or 1");
}
struct ReplayEvent {
    int frame, x, y;
    std::string action;
};
std::vector<ReplayEvent> loadReplay() {
    const char* path = std::getenv("SHIRAZ_INPUT_SCRIPT");
    if (!path || !*path)
        return {};
    std::ifstream input(path, std::ios::binary);
    if (!input)
        throw std::invalid_argument("Cannot open input replay");
    std::string contents;
    char ch;
    while (input.get(ch)) {
        if (contents.size() >= 65536)
            throw std::invalid_argument("Input replay exceeds 64KiB");
        contents += ch;
    }
    if (input.bad())
        throw std::runtime_error("Cannot read input replay");
    std::istringstream lines(contents);
    std::string line;
    std::vector<ReplayEvent> result;
    while (std::getline(lines, line)) {
        if (line.find_first_not_of(" \t\r") == std::string::npos)
            continue;
        std::istringstream row(line);
        ReplayEvent event{};
        std::string extra;
        if (!(row >> event.frame >> event.action >> event.x >> event.y) || (row >> extra) ||
            event.frame < 0 || event.frame > 100000 ||
            (!result.empty() && event.frame < result.back().frame) || result.size() >= 256)
            throw std::invalid_argument("Invalid input replay row or ordering");
        if (event.action == "resize") {
            if (event.x <= 0 || event.y <= 0 || event.x > 8192 || event.y > 8192 ||
                int64_t(event.x) * event.y > 16 * 1024 * 1024)
                throw std::invalid_argument("Invalid replay resize");
        } else if ((event.action != "down" && event.action != "up" && event.action != "move") ||
                   event.x < 0 || event.y < 0 || event.x > 8192 || event.y > 8192)
            throw std::invalid_argument("Invalid replay pointer");
        result.push_back(event);
    }
    return result;
}
std::mutex presentation_mutex;
// Opt-in frame timing (SHIRAZ_FRAME_STATS=<path>): one "index frame tick_ms present_ms total_ms
// presented end_ms" line per loop iteration, with end_ms relative to the first loop, and a
// SHIRAZ_FRAME_STATS summary on stderr when the presentation ends normally.
struct FrameStats {
    std::ofstream file;
    std::vector<double> ticks, totals, intervals;
    double origin = 0, lastPresent = -1, firstPresent = -1;
    uint64_t presented = 0;
    bool enabled = false;
    FrameStats() {
        const char* path = std::getenv("SHIRAZ_FRAME_STATS");
        if (!path || !*path)
            return;
        file.open(path, std::ios::trunc);
        if (!file)
            throw std::runtime_error("Cannot write SHIRAZ_FRAME_STATS");
        enabled = true;
        origin = now();
    }
    static double now() {
        return 1000.0 * SDL_GetPerformanceCounter() / SDL_GetPerformanceFrequency();
    }
    void sample(int frame, double started, double ticked, double ended, bool shown) {
        if (!enabled)
            return;
        file << totals.size() << ' ' << frame << ' ' << ticked - started << ' ' << ended - ticked
             << ' ' << ended - started << ' ' << shown << ' ' << std::fixed << ended - origin
             << std::defaultfloat << '\n';
        ticks.push_back(ticked - started);
        totals.push_back(ended - started);
        if (shown) {
            if (lastPresent >= 0)
                intervals.push_back(ended - lastPresent);
            else
                firstPresent = ended;
            lastPresent = ended;
            ++presented;
        }
    }
    static double percentile(std::vector<double> values, double q) {
        if (values.empty())
            return 0;
        std::sort(values.begin(), values.end());
        return values[std::min(values.size() - 1, size_t(q * (values.size() - 1) + 0.5))];
    }
    ~FrameStats() {
        if (!enabled)
            return;
        const double span = presented > 1 ? lastPresent - firstPresent : 0;
        std::cerr << "SHIRAZ_FRAME_STATS frames=" << totals.size() << " presented=" << presented
                  << " present_fps=" << (span > 0 ? 1000.0 * (presented - 1) / span : 0)
                  << " tick_p50_ms=" << percentile(ticks, .5)
                  << " tick_p95_ms=" << percentile(ticks, .95)
                  << " frame_p50_ms=" << percentile(totals, .5)
                  << " frame_p95_ms=" << percentile(totals, .95)
                  << " present_interval_p50_ms=" << percentile(intervals, .5)
                  << " present_interval_p95_ms=" << percentile(intervals, .95) << "\n";
    }
};
// Low bit is visibility; every request changes the serial so a user-dismissed
// keyboard can be reopened by another showSoftInput request.
std::atomic<unsigned> text_input_request{0};
// Low bit is captured state; serial bits trigger transitions on the presentation thread.
std::atomic<unsigned> pointer_capture_request{0};
std::mutex active_controllers_mutex;
std::unordered_map<int, SDL_GameController*> active_controllers;
struct ActivePresentation;
thread_local ActivePresentation* presenting = nullptr;
thread_local SDL_Window* active_window = nullptr;
struct ActivePresentation {
    const Uint32 textEvent = SDL_RegisterEvents(1);
    std::deque<SDL_Event> pendingText;

    ActivePresentation() {
        if (textEvent == Uint32(-1))
            throw std::runtime_error("Cannot allocate live text event");
        presenting = this;
    }
    ~ActivePresentation() {
        for (const SDL_Event& event : pendingText)
            if (event.type == SDL_TEXTEDITING_EXT)
                SDL_free(event.editExt.text);
        active_window = nullptr;
        presenting = nullptr;
    }
};
struct Video {
    Video() {
        // Configure only the host SDL instance, not an Android app's SDL copy.
        if (const char* driver = std::getenv("SHIRAZ_HOST_SDL_VIDEODRIVER"))
            SDL_SetHintWithPriority("SDL_VIDEODRIVER", driver, SDL_HINT_OVERRIDE);
        if (const char* driver = std::getenv("SHIRAZ_HOST_SDL_RENDER_DRIVER"))
            SDL_SetHintWithPriority(SDL_HINT_RENDER_DRIVER, driver, SDL_HINT_OVERRIDE);
        if (SDL_InitSubSystem(SDL_INIT_VIDEO | SDL_INIT_EVENTS))
            throw std::runtime_error(SDL_GetError());
        SDL_EnableScreenSaver();
    }
    ~Video() {
        SDL_EnableScreenSaver();
        SDL_QuitSubSystem(SDL_INIT_VIDEO | SDL_INIT_EVENTS);
    }
};
#if defined(__APPLE__)
// SDL's Cocoa EGL renderer (opengles2 on ANGLE Metal): ANGLE sizes the window
// surface from its CAMetalLayer (bounds x contentsScale) while SDL sets its
// viewport from the window's backing scale. When the two disagree the frame
// fills only part of the window, and a glReadPixels of SDL's output rectangle
// (SHIRAZ_PRESENT_SNAPSHOT) still looks right (build/macos/m4/hidpi). Report
// both sizes whenever either changes so window smokes can require them equal.
struct EglSurfaceReport {
    int outputWidth = -1, outputHeight = -1, surfaceWidth = -1, surfaceHeight = -1;
    void sample(SDL_Renderer* renderer) {
        if (!SDL_GL_GetCurrentContext())
            return; // metal/software: no EGL surface
        using CurrentDisplay = void* (*)();
        using CurrentSurface = void* (*)(int);
        using Query = unsigned (*)(void*, void*, int, int*);
        auto display =
            reinterpret_cast<CurrentDisplay>(SDL_GL_GetProcAddress("eglGetCurrentDisplay"));
        auto surface =
            reinterpret_cast<CurrentSurface>(SDL_GL_GetProcAddress("eglGetCurrentSurface"));
        auto query = reinterpret_cast<Query>(SDL_GL_GetProcAddress("eglQuerySurface"));
        int ow = 0, oh = 0, sw = -1, sh = -1;
        if (SDL_GetRendererOutputSize(renderer, &ow, &oh))
            return;
        void* current = surface && display ? surface(0x3059 /*EGL_DRAW*/) : nullptr;
        if (!current || !query || !query(display(), current, 0x3057 /*EGL_WIDTH*/, &sw) ||
            !query(display(), current, 0x3056 /*EGL_HEIGHT*/, &sh))
            sw = sh = -1;
        if (ow == outputWidth && oh == outputHeight && sw == surfaceWidth && sh == surfaceHeight)
            return;
        outputWidth = ow;
        outputHeight = oh;
        surfaceWidth = sw;
        surfaceHeight = sh;
        int dw = 0, dh = 0;
        SDL_GL_GetDrawableSize(SDL_RenderGetWindow(renderer), &dw, &dh);
        std::cerr << "SHIRAZ_EGL_SURFACE output=" << ow << "x" << oh << " drawable=" << dw << "x"
                  << dh << " egl=" << sw << "x" << sh << " match=" << (ow == sw && oh == sh)
                  << "\n";
    }
};
#endif
std::unique_lock<std::mutex> acquirePresentation() {
    std::unique_lock<std::mutex> lock(presentation_mutex, std::try_to_lock);
    if (!lock.owns_lock())
        throw std::runtime_error("Another presentation is already active");
    return lock;
}
#if defined(__APPLE__)
// An embedding launcher shows the app's frames itself; the window starts hidden.
bool embed_requested() {
    const char* path = std::getenv("SHIRAZ_EMBED_FRAME");
    return path && *path;
}
#endif
struct PresentationWindow {
    std::unique_lock<std::mutex> lock;
    Video video;
    std::unique_ptr<SDL_Window, decltype(&SDL_DestroyWindow)> window{nullptr, SDL_DestroyWindow};
    PresentationWindow(int width, int height, const std::string& title)
        : lock(acquirePresentation()) {
        // SDL2 enables text input by default on video init, which causes the
        // Wayland backend to immediately send zwp_text_input_v3::enable on
        // window focus and pop up the OSK even when no text field is active.
        // Disable it before creating the window; TextInput::sync() will enable
        // it only when Android explicitly requests soft input.
        SDL_StopTextInput();
#if defined(__APPLE__)
        window.reset(SDL_CreateWindow(title.c_str(), SDL_WINDOWPOS_UNDEFINED,
                                      SDL_WINDOWPOS_UNDEFINED, width, height,
                                      SDL_WINDOW_RESIZABLE | SDL_WINDOW_ALLOW_HIGHDPI |
                                          (embed_requested() ? SDL_WINDOW_HIDDEN : 0)));
#elif defined(_WIN32)
        win32_enable_per_monitor_v2_dpi();
        const Uint32 baseFlags = SDL_WINDOW_RESIZABLE | SDL_WINDOW_ALLOW_HIGHDPI;
        const char* requested = std::getenv("SHIRAZ_RENDERER");
        const bool softwareRequested = requested && std::string(requested) == "software";
        const char* videoDriver = SDL_GetCurrentVideoDriver();
        const bool isDummy = videoDriver && std::string(videoDriver) == "dummy";
        if (!softwareRequested && !isDummy && win32_angle_d3d11_available()) {
            const char* renderDriver = std::getenv("SHIRAZ_HOST_SDL_RENDER_DRIVER");
            if (!renderDriver || !*renderDriver)
                renderDriver = std::getenv("SDL_RENDER_DRIVER");
            const bool explicitOther =
                renderDriver && *renderDriver && std::string(renderDriver) != "opengles2";
            if (!explicitOther) {
                SDL_SetHintWithPriority("SDL_OPENGL_ES_DRIVER", "1", SDL_HINT_OVERRIDE);
                SDL_SetHintWithPriority("SDL_RENDER_DRIVER", "opengles2", SDL_HINT_OVERRIDE);
                SDL_GL_SetAttribute(SDL_GL_CONTEXT_PROFILE_MASK, SDL_GL_CONTEXT_PROFILE_ES);
                SDL_GL_SetAttribute(SDL_GL_CONTEXT_MAJOR_VERSION, 2);
                SDL_GL_SetAttribute(SDL_GL_CONTEXT_MINOR_VERSION, 0);
                window.reset(SDL_CreateWindow(title.c_str(), SDL_WINDOWPOS_UNDEFINED,
                                              SDL_WINDOWPOS_UNDEFINED, width, height,
                                              baseFlags | SDL_WINDOW_OPENGL));
            }
        }
        if (!window) {
            window.reset(SDL_CreateWindow(title.c_str(), SDL_WINDOWPOS_UNDEFINED,
                                          SDL_WINDOWPOS_UNDEFINED, width, height, baseFlags));
        }
#else
        const Uint32 baseFlags = SDL_WINDOW_RESIZABLE | SDL_WINDOW_ALLOW_HIGHDPI;
        const char* requested = std::getenv("SHIRAZ_RENDERER");
        const bool softwareRequested = requested && std::string(requested) == "software";
        const char* videoDriver = SDL_GetCurrentVideoDriver();
        const bool isDummy = videoDriver && std::string(videoDriver) == "dummy";
        if (!softwareRequested && !isDummy) {
            const char* renderDriver = std::getenv("SHIRAZ_HOST_SDL_RENDER_DRIVER");
            if (!renderDriver || !*renderDriver)
                renderDriver = std::getenv("SDL_RENDER_DRIVER");
            const bool explicitDriver = renderDriver && *renderDriver;
#if defined(__aarch64__) || defined(__arm__)
            const bool preferGles2 = !explicitDriver || std::string(renderDriver) == "opengles2";
#else
            const bool preferGles2 = explicitDriver && std::string(renderDriver) == "opengles2";
#endif
            if (preferGles2) {
                SDL_SetHintWithPriority("SDL_RENDER_DRIVER", "opengles2", SDL_HINT_OVERRIDE);
                SDL_GL_SetAttribute(SDL_GL_CONTEXT_PROFILE_MASK, SDL_GL_CONTEXT_PROFILE_ES);
                SDL_GL_SetAttribute(SDL_GL_CONTEXT_MAJOR_VERSION, 2);
                SDL_GL_SetAttribute(SDL_GL_CONTEXT_MINOR_VERSION, 0);
            }
            // Create the Wayland/X11 window with OpenGL upfront so SDL_CreateRenderer
            // does not destroy and recreate the toplevel surface (saving ~100-150ms
            // and avoiding an orphaned bufferless placeholder toplevel on Wayland).
            window.reset(SDL_CreateWindow(title.c_str(), SDL_WINDOWPOS_UNDEFINED,
                                          SDL_WINDOWPOS_UNDEFINED, width, height,
                                          baseFlags | SDL_WINDOW_OPENGL));
        }
        if (!window) {
            window.reset(SDL_CreateWindow(title.c_str(), SDL_WINDOWPOS_UNDEFINED,
                                          SDL_WINDOWPOS_UNDEFINED, width, height, baseFlags));
        }
#endif
        if (!window)
            throw std::runtime_error(SDL_GetError());
    }
};
thread_local std::unique_ptr<PresentationWindow> preparedWindow;
thread_local double pixelScaleX = 1, pixelScaleY = 1;
// Correlate SDL and Android once per window. Recomputing the difference
// between two rounded clocks per event can make time go backwards when a
// touch follows a mouse cancel during the same SDL tick.
class InputClock {
    int64_t epoch_;

  public:
    InputClock() {
        timespec now{};
        if (clock_gettime(CLOCK_MONOTONIC, &now))
            throw std::runtime_error("Cannot read input clock");
        epoch_ = int64_t(now.tv_sec) * 1000 + now.tv_nsec / 1000000 - int64_t(SDL_GetTicks64());
    }
    int64_t operator()(Uint32 timestamp = 0) const {
        const auto ticks = SDL_GetTicks64();
        const int64_t millis = epoch_ + int64_t(ticks);
        const Uint32 elapsed = Uint32(ticks) - timestamp;
        // Handle 32-bit wrap. Unknown or future timestamps use delivery time.
        return timestamp && elapsed <= Uint32(std::numeric_limits<int32_t>::max()) &&
                       elapsed <= millis
                   ? millis - elapsed
                   : millis;
    }
};
void checked(int result) {
    if (result)
        throw std::runtime_error(SDL_GetError());
}
// Window aspect lock (shiraz/window_aspect.hpp): user resizes keep the app's
// long:short ratio and fit the display's usable area.
void lockAspect(SDL_Window* window, double ratio, int lastWidth, int lastHeight, int& width,
                int& height) {
    int maxWidth = 0, maxHeight = 0;
    SDL_Rect usable{};
    int index = SDL_GetWindowDisplayIndex(window);
    if (index >= 0 && SDL_GetDisplayUsableBounds(index, &usable) == 0 && usable.w > 0 &&
        usable.h > 0) {
        int top = 0, left = 0, bottom = 0, right = 0;
        SDL_GetWindowBordersSize(window, &top, &left, &bottom, &right);
        maxWidth = usable.w - left - right;
        maxHeight = usable.h - top - bottom;
    }
    shiraz::snap_window_aspect(ratio, lastWidth, lastHeight, maxWidth, maxHeight, width, height);
}
} // namespace

bool push_text_event(SDL_Event& event) {
    if (!presenting || !active_window ||
        (event.type != SDL_TEXTINPUT && event.type != SDL_TEXTEDITING &&
         event.type != SDL_TEXTEDITING_EXT))
        return false;
    // SDL2 keeps short text inline. sdl2-compat passes synthetic edits through
    // SDL3's pointer-based queue. Keep the SDL2 event here and queue only an
    // ordering marker, so neither text nor an owning pointer crosses that ABI.
    SDL_Event marker{};
    marker.type = presenting->textEvent;
    marker.user.windowID = SDL_GetWindowID(active_window);
    auto& queue = presenting->pendingText;
    queue.push_back(event);
    if (SDL_PushEvent(&marker) != 1) {
        queue.pop_back();
        return false;
    }
    if (event.type == SDL_TEXTEDITING_EXT)
        event.editExt.text = nullptr;
    return true;
}

DisplayGeometry prepare_presentation(int width, int height) {
    DisplayGeometry::from(width, height, width, height);
    if (presenting || preparedWindow)
        throw std::runtime_error("Presentation already prepared");
    auto pending = std::make_unique<PresentationWindow>(width, height, "Shiraz");
    int lw, lh, pw, ph;
    SDL_GetWindowSize(pending->window.get(), &lw, &lh);
    SDL_GetWindowSizeInPixels(pending->window.get(), &pw, &ph);
    auto geometry = DisplayGeometry::from(lw, lh, pw, ph);
    preparedWindow = std::move(pending);
    return geometry;
}
void discard_prepared_presentation() {
    preparedWindow.reset();
}
bool uses_wayland_text_input() {
    const char* driver = SDL_GetCurrentVideoDriver();
    return driver && std::string(driver) == "wayland";
}
void request_text_input(bool visible) {
    unsigned old = text_input_request.load();
    while (!text_input_request.compare_exchange_weak(old, ((old + 2) & ~1u) | unsigned(visible))) {
    }
}
void request_pointer_capture(bool captured) {
    unsigned old = pointer_capture_request.load();
    while (!pointer_capture_request.compare_exchange_weak(old,
                                                          ((old + 2) & ~1u) | unsigned(captured))) {
    }
}
bool request_gamepad_rumble(int deviceId, uint16_t lowFreq, uint16_t highFreq,
                            uint32_t durationMs) {
    if (deviceId <= 0)
        return false;
    std::lock_guard<std::mutex> lock(active_controllers_mutex);
    auto it = active_controllers.find(deviceId);
    if (it == active_controllers.end() || !it->second)
        return false;
    return SDL_GameControllerRumble(it->second, lowFreq, highFreq, durationMs) == 0;
}
bool presentation_has_touchscreen() {
    if (mouse_as_touch())
        return true; // A real virtual single-touch device, not physical hardware.
    std::unique_ptr<Video> video;
    if (!(SDL_WasInit(SDL_INIT_VIDEO) & SDL_INIT_VIDEO))
        video = std::make_unique<Video>();
    const int count = SDL_GetNumTouchDevices();
    if (count < 0)
        throw std::runtime_error(SDL_GetError());
    for (int i = 0; i < count; ++i) {
        const auto id = SDL_GetTouchDevice(i);
        if (id != SDL_MOUSE_TOUCHID && SDL_GetTouchDeviceType(id) == SDL_TOUCH_DEVICE_DIRECT)
            return true;
    }
    return false;
}
float presentation_refresh_rate() {
    // Dummy/headless backends and pre-window callers use a nominal scheduling rate.
    SDL_DisplayMode mode{};
    int index = active_window ? SDL_GetWindowDisplayIndex(active_window) : -1;
#if defined(__APPLE__)
    const char* driver = active_window ? SDL_GetCurrentVideoDriver() : nullptr;
    const bool isCocoa = driver && std::string(driver) == "cocoa";
#elif defined(_WIN32)
    const char* driver = active_window ? SDL_GetCurrentVideoDriver() : nullptr;
    const bool isWin32 = driver && std::string(driver) == "windows";
#endif
    if (index >= 0 && SDL_GetCurrentDisplayMode(index, &mode) == 0 && mode.refresh_rate > 0 &&
        mode.refresh_rate <= 1000) {
#if defined(__APPLE__)
        if (isCocoa) {
            const float darwinHz = darwin_presentation_refresh_hz();
            if (darwinHz > static_cast<float>(mode.refresh_rate))
                return darwinHz;
        }
#elif defined(_WIN32)
        if (isWin32) {
            const float win32Hz = win32_presentation_refresh_hz();
            if (win32Hz > static_cast<float>(mode.refresh_rate))
                return win32Hz;
        }
#endif
        return static_cast<float>(mode.refresh_rate);
    }
#if defined(__APPLE__)
    if (isCocoa)
        return darwin_presentation_refresh_hz();
#elif defined(_WIN32)
    if (isWin32)
        return win32_presentation_refresh_hz();
#endif
    return 60.0f;
}
namespace {
thread_local SDL_Cursor* active_cursor = nullptr;
thread_local int cursor_type = -1;
} // namespace
void request_pointer_icon(int type) {
    if (!active_window)
        throw std::runtime_error("No active presentation on this thread");
    if (type == cursor_type)
        return;
    if (type == 0) {
        SDL_ShowCursor(SDL_DISABLE);
        cursor_type = type;
        return;
    }
    SDL_SystemCursor shape = SDL_SYSTEM_CURSOR_ARROW;
    switch (type) {
    case 1002:
    case 1020:
    case 1021:
        shape = SDL_SYSTEM_CURSOR_HAND;
        break;
    case 1004:
        shape = SDL_SYSTEM_CURSOR_WAIT;
        break;
    case 1006:
    case 1007:
        shape = SDL_SYSTEM_CURSOR_CROSSHAIR;
        break;
    case 1008:
    case 1009:
        shape = SDL_SYSTEM_CURSOR_IBEAM;
        break;
    case 1012:
        shape = SDL_SYSTEM_CURSOR_NO;
        break;
    case 1013:
        shape = SDL_SYSTEM_CURSOR_SIZEALL;
        break;
    case 1014:
        shape = SDL_SYSTEM_CURSOR_SIZEWE;
        break;
    case 1015:
        shape = SDL_SYSTEM_CURSOR_SIZENS;
        break;
    case 1016:
        shape = SDL_SYSTEM_CURSOR_SIZENESW;
        break;
    case 1017:
        shape = SDL_SYSTEM_CURSOR_SIZENWSE;
        break;
    default:
        break;
    }
    SDL_Cursor* next = SDL_CreateSystemCursor(shape);
    if (!next) {
        const char* driver = SDL_GetCurrentVideoDriver();
        if (driver && (std::string(driver) == "dummy" || std::string(driver) == "offscreen")) {
            SDL_ShowCursor(SDL_ENABLE);
            cursor_type = type;
            return;
        }
        throw std::runtime_error(SDL_GetError());
    }
    SDL_SetCursor(next);
    SDL_ShowCursor(SDL_ENABLE);
    if (active_cursor)
        SDL_FreeCursor(active_cursor);
    active_cursor = next;
    cursor_type = type;
}
void request_color_pointer_icon(const uint32_t* pixels, int width, int height, int hotX, int hotY) {
    if (!active_window)
        throw std::runtime_error("No active presentation on this thread");
    if (!pixels || width < 1 || height < 1 || width > 8192 || height > 8192 ||
        int64_t(width) * height > 32 * 1024 * 1024 || hotX < 0 || hotY < 0 || hotX >= width ||
        hotY >= height)
        throw std::invalid_argument("Invalid color cursor geometry");
    SDL_Surface* bitmap = SDL_CreateRGBSurfaceWithFormatFrom(
        const_cast<uint32_t*>(pixels), width, height, 32, width * 4, SDL_PIXELFORMAT_ARGB8888);
    if (!bitmap)
        throw std::runtime_error(SDL_GetError());
    SDL_Cursor* next = SDL_CreateColorCursor(bitmap, hotX, hotY);
    SDL_FreeSurface(bitmap);
    if (!next) {
        const char* driver = SDL_GetCurrentVideoDriver();
        if (driver && (std::string(driver) == "dummy" || std::string(driver) == "offscreen")) {
            SDL_ShowCursor(SDL_ENABLE);
            cursor_type = -1;
            return;
        }
        throw std::runtime_error(SDL_GetError());
    }
    SDL_SetCursor(next);
    SDL_ShowCursor(SDL_ENABLE);
    if (active_cursor)
        SDL_FreeCursor(active_cursor);
    active_cursor = next;
    cursor_type = -1;
}
void request_screen_awake(bool awake) {
    if (!active_window)
        throw std::runtime_error("No active presentation on this thread");
    if (awake) {
        if (SDL_IsScreenSaverEnabled())
            SDL_DisableScreenSaver();
    } else if (!SDL_IsScreenSaverEnabled())
        SDL_EnableScreenSaver();
}
void request_window_title(const std::string& title) {
    if (!active_window)
        throw std::runtime_error("No active presentation on this thread");
    if (title.size() > 16448 || title.find('\0') != std::string::npos)
        throw std::invalid_argument("Invalid window title");
    SDL_SetWindowTitle(active_window, title.c_str());
}
void request_window_size(int width, int height) {
    if (!active_window)
        throw std::runtime_error("No active presentation on this thread");
    if (width < 1 || height < 1 || width > 8192 || height > 8192 ||
        uint64_t(width) * height > 16 * 1024 * 1024)
        throw std::invalid_argument("Invalid window size request");
    width = std::max(1, int(std::lround(width / pixelScaleX)));
    height = std::max(1, int(std::lround(height / pixelScaleY)));
    int oldWidth, oldHeight;
    SDL_GetWindowSize(active_window, &oldWidth, &oldHeight);
    std::cerr << "SHIRAZ_WINDOW request from=" << oldWidth << "x" << oldHeight << " to=" << width
              << "x" << height << " ms=" << SDL_GetTicks64() << "\n";
    SDL_SetWindowSize(active_window, width, height);
}
bool set_clipboard_text(const std::string& text) {
    if (!active_window || text.size() > 1024 * 1024 || text.find('\0') != std::string::npos)
        return false;
    return SDL_SetClipboardText(text.c_str()) == 0;
}
std::string get_clipboard_text(bool& available) {
    available = false;
    if (!active_window || !SDL_HasClipboardText())
        return {};
    char* raw = SDL_GetClipboardText();
    if (!raw)
        return {};
    std::string result(raw);
    SDL_free(raw);
    if (result.size() > 1024 * 1024)
        result.resize(1024 * 1024);
    available = !result.empty();
    return result;
}
void present(const Surface& initial, const std::string& title, int frames,
             const std::function<bool(Surface&)>& tick,
             const std::function<void(const PointerEvent&)>& input,
             const std::function<void(const KeyEvent&)>& keyboard,
             const std::function<void(const std::string&, int64_t)>& text,
             const std::function<void(Surface&, int, int)>& resize,
             const std::function<void(bool)>& focus, const std::function<void(bool)>& visibility,
             const std::function<void(double, double, float)>& testLocation,
             const std::function<uint64_t()>& contentRevision,
             const std::function<void(Surface&, const DisplayGeometry&)>& displayChanged,
             const std::function<void(const std::string&, int, int, int64_t)>& preedit,
             const GameInputCallbacks& gameInput) {
    LiveInput live(std::getenv("SHIRAZ_LIVE_INPUT"));
#if defined(__APPLE__)
    DarwinAppNapGuard appNapGuard;
    // Embedded: frames go to the launcher's shared file, the window stays hidden
    // until "embed 0" detaches it. Visibility follows the embedding, not the window.
    std::unique_ptr<FrameExport> exporter;
    if (embed_requested())
        exporter = std::make_unique<FrameExport>(std::getenv("SHIRAZ_EMBED_FRAME"));
    bool embedded = bool(exporter), exportPending = false;
    std::vector<uint32_t> exportPixels;
    int exportWidth = 0, exportHeight = 0;
#endif
    unsigned liveSequence = 0;
    std::deque<TestLocationCommand> pendingLocations;
    const auto replay = loadReplay();
    size_t replayIndex = 0;
    Surface image = initial;
    if (frames == 0 || frames < -1 || image.width <= 0 || image.height <= 0 ||
        image.pixels.size() != size_t(image.width) * image.height)
        throw std::invalid_argument("invalid presentation frame or dimensions");
    if (presenting)
        throw std::runtime_error("Nested presentation is not supported");
    auto owned = preparedWindow
                     ? std::move(preparedWindow)
                     : std::make_unique<PresentationWindow>(image.width, image.height, title);
    ActivePresentation active;
    auto& window = owned->window;
    SDL_SetWindowTitle(window.get(), title.c_str());
#if defined(__APPLE__)
    const Uint32 liveResizeEvent = SDL_RegisterEvents(4);
#else
    const Uint32 liveResizeEvent = SDL_RegisterEvents(2);
#endif
    if (liveResizeEvent == Uint32(-1))
        throw std::runtime_error("Cannot allocate live resize event");
    active_window = window.get();
    std::cerr << "SHIRAZ_WINDOW backend=" << SDL_GetCurrentVideoDriver()
              << " initial=" << image.width << "x" << image.height << "\n";
#if defined(__APPLE__)
    if (exporter)
        std::cerr << "SHIRAZ_EMBED frame=shared embedded=1\n";
    if (visibility)
        visibility(embedded || (SDL_GetWindowFlags(window.get()) &
                                (SDL_WINDOW_HIDDEN | SDL_WINDOW_MINIMIZED)) == 0);
#else
    if (visibility)
        visibility(
            (SDL_GetWindowFlags(window.get()) & (SDL_WINDOW_HIDDEN | SDL_WINDOW_MINIMIZED)) == 0);
#endif
    if (focus)
        focus((SDL_GetWindowFlags(window.get()) & SDL_WINDOW_INPUT_FOCUS) != 0);
    struct CursorLifetime {
        ~CursorLifetime() {
            SDL_SetCursor(SDL_GetDefaultCursor());
            SDL_ShowCursor(SDL_ENABLE);
            if (active_cursor)
                SDL_FreeCursor(active_cursor);
            active_cursor = nullptr;
            cursor_type = -1;
        }
    } cursorLifetime;
    const char* requested = std::getenv("SHIRAZ_RENDERER");
    const std::string rendererMode = requested && *requested ? requested : "auto";
    if (rendererMode != "auto" && rendererMode != "gpu" && rendererMode != "software")
        throw std::invalid_argument("SHIRAZ_RENDERER must be auto, gpu, or software");
    // Presentation and Skia Canvas negotiate their capabilities separately.
    // An accelerated SDL texture alone does not imply hardware Canvas support.
    std::unique_ptr<SDL_Renderer, decltype(&SDL_DestroyRenderer)> renderer(nullptr,
                                                                           SDL_DestroyRenderer);
    // SDL_HINT_RENDER_DRIVER takes precedence over the requested flags when
    // the index is -1. In particular, offscreen GLES can reopen llvmpipe
    // after we have already rejected it as a hardware device.
    const auto softwareRenderer = [&]() -> SDL_Renderer* {
        SDL_RendererInfo info{};
        for (int i = 0; i < SDL_GetNumRenderDrivers(); ++i) {
            if (SDL_GetRenderDriverInfo(i, &info) == 0 && (info.flags & SDL_RENDERER_SOFTWARE))
                return SDL_CreateRenderer(window.get(), i, SDL_RENDERER_SOFTWARE);
        }
        SDL_SetError("No SDL software renderer is available");
        return nullptr;
    };
    if (rendererMode != "software") {
        renderer.reset(SDL_CreateRenderer(window.get(), -1,
                                          SDL_RENDERER_ACCELERATED | SDL_RENDERER_PRESENTVSYNC));
        if (!renderer)
            renderer.reset(SDL_CreateRenderer(window.get(), -1, SDL_RENDERER_ACCELERATED));
        if (!renderer) {
            const std::string reason = SDL_GetError();
            if (rendererMode == "gpu")
                throw std::runtime_error("GPU presentation unavailable: " + reason);
            std::cerr << "SHIRAZ_RENDERER_FALLBACK requested=auto reason=" << reason << "\n";
        }
    }
    if (!renderer)
        renderer.reset(softwareRenderer());
    if (!renderer)
        throw std::runtime_error(SDL_GetError());
    SDL_RendererInfo rendererInfo{};
    checked(SDL_GetRendererInfo(renderer.get(), &rendererInfo));
    const char* rawVideoDriver = SDL_GetCurrentVideoDriver();
    const std::string currentVideoDriver = rawVideoDriver ? rawVideoDriver : "";
    std::string deviceName = "unknown", vendorName = "unknown";
    if ((rendererInfo.flags & SDL_RENDERER_ACCELERATED) && SDL_GL_GetCurrentContext()) {
        using GetString = const unsigned char* (*)(unsigned);
        auto getString = reinterpret_cast<GetString>(SDL_GL_GetProcAddress("glGetString"));
        const auto* device = getString ? getString(0x1f01) : nullptr;
        const auto* vendor = getString ? getString(0x1f00) : nullptr;
        if (device)
            deviceName = reinterpret_cast<const char*>(device);
        if (vendor)
            vendorName = reinterpret_cast<const char*>(vendor);
        std::string lower = deviceName;
        for (char& c : lower)
            if (c >= 'A' && c <= 'Z')
                c = char(c - 'A' + 'a');
        bool cpuDriver = false;
        for (const char* name :
             {"llvmpipe", "softpipe", "swrast", "software rasterizer", "swiftshader"})
            if (lower.find(name) != std::string::npos)
                cpuDriver = true;
        // Offscreen tests can exercise Ganesh on Mesa without a hardware GPU.
        const char* testGL = std::getenv("SHIRAZ_TEST_SOFTWARE_GL");
        if (cpuDriver && currentVideoDriver == "offscreen" && testGL && !std::strcmp(testGL, "1")) {
            std::cerr << "SHIRAZ_TEST_SOFTWARE_GL device=" << deviceName << "\n";
        } else if (cpuDriver) {
            if (rendererMode == "gpu")
                throw std::runtime_error("GPU presentation requested but OpenGL is software: " +
                                         deviceName);
            std::cerr << "SHIRAZ_RENDERER_FALLBACK requested=auto reason=software-opengl device="
                      << deviceName << "\n";
            renderer.reset();
            renderer.reset(softwareRenderer());
            if (!renderer)
                throw std::runtime_error(SDL_GetError());
            checked(SDL_GetRendererInfo(renderer.get(), &rendererInfo));
        }
    }
#if defined(__APPLE__)
    if ((rendererInfo.flags & SDL_RENDERER_ACCELERATED) && !SDL_GL_GetCurrentContext()) {
        char metalDevice[256] = {};
        char metalVendor[128] = {};
        if (darwin_metal_device_info(metalDevice, sizeof(metalDevice), metalVendor,
                                     sizeof(metalVendor))) {
            deviceName = metalDevice;
            vendorName = metalVendor;
        }
    }
#endif
#if defined(_WIN32)
    if ((rendererInfo.flags & SDL_RENDERER_ACCELERATED) && !SDL_GL_GetCurrentContext()) {
        char d3dDevice[256] = {};
        char d3dVendor[128] = {};
        if (win32_d3d11_device_info(d3dDevice, sizeof(d3dDevice), d3dVendor, sizeof(d3dVendor))) {
            deviceName = d3dDevice;
            vendorName = d3dVendor;
        }
    }
#endif
    if (rendererMode == "gpu" && !(rendererInfo.flags & SDL_RENDERER_ACCELERATED))
        throw std::runtime_error("GPU presentation requested but SDL selected software");
    const bool hardwareVsyncDriver = (rendererInfo.flags & SDL_RENDERER_PRESENTVSYNC) != 0 &&
                                     (rendererInfo.flags & SDL_RENDERER_ACCELERATED) != 0 &&
                                     !currentVideoDriver.empty() && currentVideoDriver != "dummy" &&
                                     currentVideoDriver != "offscreen";
    const float initialRefreshHz = presentation_refresh_rate();
#if defined(__linux__)
    notify_linux_choreographer_refresh(initialRefreshHz);
#endif
    std::cerr << "SHIRAZ_PRESENTATION renderer="
              << (rendererInfo.name ? rendererInfo.name : "unknown")
              << " accelerated=" << ((rendererInfo.flags & SDL_RENDERER_ACCELERATED) != 0)
              << " vsync=" << ((rendererInfo.flags & SDL_RENDERER_PRESENTVSYNC) != 0)
              << " requested=" << rendererMode << " refresh_hz=" << initialRefreshHz << "\n";
    if (rendererInfo.flags & SDL_RENDERER_ACCELERATED)
        std::cerr << "SHIRAZ_GPU device=" << deviceName << " vendor=" << vendorName << "\n";
#if defined(__APPLE__)
    {
        void* sdlMetalLayer = SDL_RenderGetMetalLayer(renderer.get());
        void* nsWin = nullptr;
#if defined(SDL_VIDEO_DRIVER_COCOA)
        SDL_SysWMinfo wmInfo{};
        SDL_VERSION(&wmInfo.version);
        if (SDL_GetWindowWMInfo(window.get(), &wmInfo) == SDL_TRUE &&
            wmInfo.subsystem == SDL_SYSWM_COCOA)
            nsWin = static_cast<void*>(wmInfo.info.cocoa.window);
#endif
        void* metalLayer = nullptr;
        double metalScale = 0.0;
        if (darwin_window_metal_layer_info(sdlMetalLayer, nsWin, &metalLayer, &metalScale) &&
            metalLayer) {
            std::cerr << "SHIRAZ_METAL_LAYER handle=0x" << std::hex
                      << reinterpret_cast<std::uintptr_t>(metalLayer) << std::dec
                      << " scale=" << metalScale << "\n";
        }
    }
#endif
    const bool gpuCanvas = (rendererInfo.flags & SDL_RENDERER_ACCELERATED) &&
                           SDL_GL_GetCurrentContext() && gpu_initialize(SDL_GL_GetProcAddress);
    struct GpuLifetime {
        ~GpuLifetime() {
            gpu_shutdown();
        }
    } gpuLifetime;
    const char* canvasMode = std::getenv("SHIRAZ_CANVAS");
    if (canvasMode && std::string(canvasMode) == "gpu" && !gpuCanvas)
        throw std::runtime_error("GPU Canvas requested but unavailable");
    if (!gpuCanvas)
        std::cerr << "SHIRAZ_CANVAS backend=software gpu=0\n";
#if defined(__APPLE__)
    EglSurfaceReport eglSurfaceReport;
#endif
    uint64_t gpuRevision = gpu_revision();
    std::unique_ptr<SDL_Texture, decltype(&SDL_DestroyTexture)> texture(
        SDL_CreateTexture(renderer.get(), SDL_PIXELFORMAT_ARGB8888, SDL_TEXTUREACCESS_STREAMING,
                          image.width, image.height),
        SDL_DestroyTexture);
    if (!texture)
        throw std::runtime_error(SDL_GetError());
    checked(SDL_SetTextureBlendMode(texture.get(), SDL_BLENDMODE_BLEND));
    checked(SDL_SetTextureScaleMode(texture.get(), SDL_ScaleModeLinear));
    checked(SDL_UpdateTexture(texture.get(), nullptr, image.pixels.data(),
                              image.width * sizeof(uint32_t)));
    int textureWidth = image.width, textureHeight = image.height;
    uint64_t uploadedRevision = contentRevision ? contentRevision() : 0, uploads = 1,
             skippedUploads = 0;
    bool repaint = true;
#if defined(_WIN32)
    Win32PowerGuard win32PowerGuard;
#endif
    struct LiveResizeWatch {
        SDL_Window* window;
        SDL_Renderer* renderer;
        std::unique_ptr<SDL_Texture, decltype(&SDL_DestroyTexture)>* texture;
        Surface* image;
        bool* embedded;
        bool* repaint;
        bool registered = false;
        bool active = false;
        static int SDLCALL onEvent(void* userdata, SDL_Event* event) {
            auto* self = static_cast<LiveResizeWatch*>(userdata);
            if (!self || self->active || !event || event->type != SDL_WINDOWEVENT ||
                event->window.windowID != SDL_GetWindowID(self->window))
                return 0;
            if (event->window.event != SDL_WINDOWEVENT_EXPOSED &&
                event->window.event != SDL_WINDOWEVENT_RESIZED &&
                event->window.event != SDL_WINDOWEVENT_SIZE_CHANGED)
                return 0;
            if ((self->embedded && *self->embedded) || !self->texture || !self->texture->get())
                return 0;
            self->active = true;
            int outW = 0, outH = 0;
            if (SDL_GetRendererOutputSize(self->renderer, &outW, &outH) == 0 && outW > 0 &&
                outH > 0) {
                auto v = fit(self->image->width, self->image->height, outW, outH);
                SDL_Rect rect{int(v.x), int(v.y), int(v.width), int(v.height)};
                SDL_SetRenderDrawColor(self->renderer, 16, 18, 22, 255);
                SDL_RenderClear(self->renderer);
                SDL_RenderCopy(self->renderer, self->texture->get(), nullptr, &rect);
                SDL_RenderPresent(self->renderer);
                if (self->repaint)
                    *self->repaint = true;
            }
            self->active = false;
            return 0;
        }
        LiveResizeWatch(SDL_Window* w, SDL_Renderer* r,
                        std::unique_ptr<SDL_Texture, decltype(&SDL_DestroyTexture)>* t,
                        Surface* img, bool* emb, bool* rep, bool enable)
            : window(w), renderer(r), texture(t), image(img), embedded(emb), repaint(rep),
              registered(enable) {
            if (registered)
                SDL_AddEventWatch(&LiveResizeWatch::onEvent, this);
        }
        ~LiveResizeWatch() {
            if (registered)
                SDL_DelEventWatch(&LiveResizeWatch::onEvent, this);
        }
    };
#if defined(__APPLE__)
    bool* liveResizeEmbedded = &embedded;
#else
    bool* liveResizeEmbedded = nullptr;
#endif
    LiveResizeWatch liveResizeWatch(window.get(), renderer.get(), &texture, &image,
                                    liveResizeEmbedded, &repaint,
                                    should_enable_live_resize_watch(SDL_GetCurrentVideoDriver()));
    int presentedWidth = -1, presentedHeight = -1;
#if defined(__linux__)
    PresentationPacer pacer;
#endif
    uint64_t presents = 0, skippedPresents = 0;
    auto upload = [&](bool reset = false) {
        if (image.width <= 0 || image.height <= 0 || image.width > 8192 || image.height > 8192 ||
            uint64_t(image.width) * image.height > 16 * 1024 * 1024 ||
            image.pixels.size() != size_t(image.width) * image.height)
            throw std::runtime_error("Invalid resized presentation buffer");
        const uint64_t revision = contentRevision ? contentRevision() : 0;
        const bool resized = textureWidth != image.width || textureHeight != image.height;
        if (!reset && !resized && contentRevision && revision == uploadedRevision) {
            ++skippedUploads;
            return;
        }
        if (resized || reset) {
            std::unique_ptr<SDL_Texture, decltype(&SDL_DestroyTexture)> replacement(
                SDL_CreateTexture(renderer.get(), SDL_PIXELFORMAT_ARGB8888,
                                  SDL_TEXTUREACCESS_STREAMING, image.width, image.height),
                SDL_DestroyTexture);
            if (!replacement)
                throw std::runtime_error(SDL_GetError());
            checked(SDL_SetTextureBlendMode(replacement.get(), SDL_BLENDMODE_BLEND));
            checked(SDL_SetTextureScaleMode(replacement.get(), SDL_ScaleModeLinear));
            texture.swap(replacement);
            textureWidth = image.width;
            textureHeight = image.height;
        }
        checked(SDL_UpdateTexture(texture.get(), nullptr, image.pixels.data(),
                                  image.width * sizeof(uint32_t)));
        uploadedRevision = revision;
        ++uploads;
        repaint = true;
    };
    const InputClock eventTime;
#if defined(__linux__)
    InputBoost inputBoost(std::getenv("SHIRAZ_INPUT_CPUS"));
#endif
    const bool mouseAsTouch = mouse_as_touch();
    bool mouseCaptured = false;
    PointerStream pointer([&](const PointerEvent& event) {
#if defined(__linux__)
        if (event.action == PointerAction::Down || event.action == PointerAction::Up)
            inputBoost.start();
#endif
        if (event.source == mouse_source) {
            if (event.action == PointerAction::Down)
                mouseCaptured = SDL_CaptureMouse(SDL_TRUE) == 0;
            if (event.action == PointerAction::Up || event.action == PointerAction::Cancel) {
                SDL_CaptureMouse(SDL_FALSE);
                mouseCaptured = false;
            }
        }
        if (input) {
            PointerEvent forwarded = event;
            if (mouseAsTouch && event.source == mouse_source)
                forwarded.source = touch_source;
            input(forwarded);
        } else if (event.action == PointerAction::Down || event.action == PointerAction::Up)
            std::cout << "pointer " << (event.action == PointerAction::Down ? "down " : "up ")
                      << event.point.x << ' ' << event.point.y << '\n';
    });
    struct TextInput {
        bool enabled, wayland, dummy;
        unsigned applied = ~0u;
        bool oskShown = false;
#if defined(__linux__)
        linux_osk::Session oskDbus;
#endif
        explicit TextInput(bool value)
            : enabled(value), wayland(std::string(SDL_GetCurrentVideoDriver()) == "wayland"),
              dummy(std::string(SDL_GetCurrentVideoDriver()) == "dummy") {
            sync();
        }
        void sync() {
            unsigned request = text_input_request.load();
            bool desired = enabled && (!wayland || (request & 1));
            if (applied == request)
                return;
            // A manually dismissed OSK may remain enabled at the protocol level.
            // Send a new activation edge for every explicit Android show request.
            if (desired) {
                if (wayland)
                    SDL_StopTextInput();
                SDL_StartTextInput();
            } else
                SDL_StopTextInput();
#if defined(__linux__)
            if (enabled && !dummy) {
                const bool wantOsk = (request & 1) != 0;
                if (wantOsk) {
                    oskDbus.setVisible(true);
                    oskShown = true;
                } else if (oskShown || applied != ~0u) {
                    oskDbus.setVisible(false);
                    oskShown = false;
                }
            }
#endif
            applied = request;
        }
        void hideOsk() {
#if defined(__linux__)
            if (oskShown && !dummy) {
                oskDbus.setVisible(false);
                oskShown = false;
            }
#endif
        }
        ~TextInput() {
            hideOsk();
            SDL_StopTextInput();
            text_input_request.store(0);
        }
    } textInput{bool(text)};
    KeyboardStream keys([&](const KeyEvent& event) {
#if defined(__linux__)
        inputBoost.start();
#endif
        if (keyboard)
            keyboard(event);
    });
    TouchStream touches([&](const PointerEvent& event) {
#if defined(__linux__)
        inputBoost.start();
#endif
        if (input)
            input(event);
    });
    struct GameControllerSubsystem {
        bool initialized = false;
        GameControllerSubsystem() {
            SDL_SetHintWithPriority(SDL_HINT_JOYSTICK_ALLOW_BACKGROUND_EVENTS, "0",
                                    SDL_HINT_OVERRIDE);
            if (!(SDL_WasInit(SDL_INIT_GAMECONTROLLER) & SDL_INIT_GAMECONTROLLER)) {
                if (SDL_InitSubSystem(SDL_INIT_GAMECONTROLLER) == 0)
                    initialized = true;
                else
                    std::cerr << "SHIRAZ_GAMECONTROLLER_UNAVAILABLE reason=" << SDL_GetError()
                              << "\n";
            }
            if (SDL_WasInit(SDL_INIT_GAMECONTROLLER) & SDL_INIT_GAMECONTROLLER)
                SDL_GameControllerEventState(SDL_ENABLE);
        }
        ~GameControllerSubsystem() {
            if (initialized)
                SDL_QuitSubSystem(SDL_INIT_GAMECONTROLLER);
        }
    } gameControllerSubsystem;
    GamepadTracker gamepads;
    std::unordered_map<SDL_JoystickID, std::pair<int, SDL_GameController*>> openControllers;
    struct ControllerCleanup {
        std::unordered_map<SDL_JoystickID, std::pair<int, SDL_GameController*>>& controllers;
        ~ControllerCleanup() {
            {
                std::lock_guard<std::mutex> lock(active_controllers_mutex);
                for (const auto& entry : controllers)
                    active_controllers.erase(entry.second.first);
            }
            for (const auto& entry : controllers) {
                if (entry.second.second)
                    SDL_GameControllerClose(entry.second.second);
            }
            controllers.clear();
            SDL_SetRelativeMouseMode(SDL_FALSE);
            pointer_capture_request.store(0);
        }
    } controllerCleanup{openControllers};
    auto emitGamepadButton = [&](const GamepadButtonEvent& ev) {
        if (gameInput.gamepadButton)
            gameInput.gamepadButton(ev);
    };
    auto emitGamepadMotion = [&](const GamepadMotionEvent& ev) {
        if (gameInput.gamepadMotion)
            gameInput.gamepadMotion(ev);
    };
    auto openController = [&](int deviceIndex) {
        if (!(SDL_WasInit(SDL_INIT_GAMECONTROLLER) & SDL_INIT_GAMECONTROLLER))
            return;
        if (!SDL_IsGameController(deviceIndex))
            return;
        SDL_JoystickID preId = SDL_JoystickGetDeviceInstanceID(deviceIndex);
        if (preId >= 0 && openControllers.count(preId))
            return;
        SDL_GameController* ctrl = SDL_GameControllerOpen(deviceIndex);
        if (!ctrl)
            return;
        SDL_Joystick* joy = SDL_GameControllerGetJoystick(ctrl);
        if (!joy) {
            SDL_GameControllerClose(ctrl);
            return;
        }
        SDL_JoystickID instId = SDL_JoystickInstanceID(joy);
        if (openControllers.count(instId)) {
            SDL_GameControllerClose(ctrl);
            return;
        }
        const char* rawName = SDL_GameControllerName(ctrl);
        const std::string name = rawName ? rawName : "SDL Gamepad";
        const int vendor = static_cast<int>(SDL_GameControllerGetVendor(ctrl));
        const int product = static_cast<int>(SDL_GameControllerGetProduct(ctrl));
        char guidBuf[64] = {};
        SDL_JoystickGetGUIDString(SDL_JoystickGetGUID(joy), guidBuf, sizeof(guidBuf));
#if SDL_VERSION_ATLEAST(2, 0, 18)
        const bool hasRumble = SDL_GameControllerHasRumble(ctrl) == SDL_TRUE;
#else
        const bool hasRumble = true;
#endif
        auto info = gamepads.attach(instId, vendor, product, hasRumble, name, guidBuf);
        if (!info) {
            SDL_GameControllerClose(ctrl);
            return;
        }
        openControllers.emplace(instId, std::make_pair(info->deviceId, ctrl));
        {
            std::lock_guard<std::mutex> lock(active_controllers_mutex);
            active_controllers[info->deviceId] = ctrl;
        }
        if (gameInput.gamepadDevice)
            gameInput.gamepadDevice(*info);
    };
    auto closeController = [&](SDL_JoystickID instId, int64_t time) {
        auto it = openControllers.find(instId);
        if (it == openControllers.end())
            return;
        const int devId = it->second.first;
        SDL_GameController* ctrl = it->second.second;
        {
            std::lock_guard<std::mutex> lock(active_controllers_mutex);
            active_controllers.erase(devId);
        }
        auto info = gamepads.detach(instId, time, emitGamepadButton, emitGamepadMotion);
        openControllers.erase(it);
        if (ctrl)
            SDL_GameControllerClose(ctrl);
        if (info && gameInput.gamepadDevice)
            gameInput.gamepadDevice(*info);
    };
    if (SDL_WasInit(SDL_INIT_GAMECONTROLLER) & SDL_INIT_GAMECONTROLLER) {
        const int count = SDL_NumJoysticks();
        for (int i = 0; i < count; ++i)
            openController(i);
    }
    unsigned appliedPointerCapture = 0;
    bool pointerCaptureActive = false;
    int capturedButtons = 0;
    int mouseButtonsMask = 0;
    const bool dummyVideoDriver =
        SDL_GetCurrentVideoDriver() && std::string(SDL_GetCurrentVideoDriver()) == "dummy";
    bool windowFocused =
        dummyVideoDriver || (SDL_GetWindowFlags(window.get()) & SDL_WINDOW_INPUT_FOCUS) != 0;
    // On a Wayland seat without a keyboard, SDL never emits FOCUS_GAINED. An
    // actual press in our visible window can activate it until the pointer
    // leaves. Once keyboard focus is available it is always authoritative.
    bool pointerOnlySeat = !windowFocused && SDL_GetCurrentVideoDriver() &&
                           std::string(SDL_GetCurrentVideoDriver()) == "wayland";
    bool pointerFocus = false;
    auto activatePointerWindow = [&] {
        if (pointerOnlySeat && !pointerFocus && focus &&
            !(SDL_GetWindowFlags(window.get()) & (SDL_WINDOW_HIDDEN | SDL_WINDOW_MINIMIZED))) {
            pointerFocus = true;
            focus(true);
        }
    };
    auto applyPointerCapture = [&](bool want, int64_t ts, bool notify) {
        if (want == pointerCaptureActive)
            return;
        if (want) {
            touches.cancel(ts);
            pointer.cancel(ts);
            mouseButtonsMask = 0;
            (void)SDL_SetRelativeMouseMode(SDL_TRUE);
            pointerCaptureActive = true;
        } else {
            if (capturedButtons != 0 && gameInput.capturedPointer) {
                for (int mask : {mouse_button_primary, mouse_button_secondary,
                                 mouse_button_tertiary, mouse_button_back, mouse_button_forward}) {
                    if (capturedButtons & mask) {
                        capturedButtons &= ~mask;
                        gameInput.capturedPointer({12 /*ACTION_BUTTON_RELEASE*/, 0.0f, 0.0f, 0.0f,
                                                   0.0f, capturedButtons, mask, ts});
                        if (capturedButtons == 0)
                            gameInput.capturedPointer(
                                {3 /*ACTION_CANCEL*/, 0.0f, 0.0f, 0.0f, 0.0f, 0, 0, ts});
                    }
                }
            }
            capturedButtons = 0;
            (void)SDL_SetRelativeMouseMode(SDL_FALSE);
            pointerCaptureActive = false;
        }
        if (notify && gameInput.pointerCaptureChanged)
            gameInput.pointerCaptureChanged(pointerCaptureActive);
    };
    auto syncPointerCapture = [&]() {
        unsigned req = pointer_capture_request.load();
        if (req == appliedPointerCapture)
            return;
        appliedPointerCapture = req;
        const bool want = (req & 1u) != 0;
        if (want && !windowFocused) {
            applyPointerCapture(false, eventTime(), true);
            return;
        }
        applyPointerCapture(want, eventTime(), false);
    };
    Uint32 mouse = 0;
    auto sample = [&](PointerAction action, Point point, int source, Uint32 timestamp) {
        int w, h;
        SDL_GetWindowSize(window.get(), &w, &h);
        if (w > 0 && h > 0)
            pointer.sample(action, point,
                           input_viewport(image.width, image.height, w, h, bool(displayChanged)),
                           image.width, image.height, source, eventTime(timestamp));
    };
    auto ownWindow = [&](Uint32 id) { return id == 0 || id == SDL_GetWindowID(window.get()); };
    const bool waylandWindow = currentVideoDriver == "wayland";
    DisplayGeometry lastGeometry{0, 0, 0, 0, 0};
    int unsettledGeometry = 0;
    auto syncGeometry = [&](Uint32 timestamp = 0) {
        if (!resize && !displayChanged)
            return;
        int lw, lh, pw, ph;
        SDL_GetWindowSize(window.get(), &lw, &lh);
        checked(SDL_GetRendererOutputSize(renderer.get(), &pw, &ph));
        if (lw <= 0 || lh <= 0 || pw <= 0 || ph <= 0)
            return; // minimized/suspended output
        // Cocoa full-screen and zoom transitions can report the new window size
        // before the drawable follows (seen: 360x640 points over a 5120-pixel
        // drawable), so the per-axis scales disagree. Wait for them to settle;
        // a mismatch that never settles still fails explicitly.
        if (!DisplayGeometry::consistent(lw, lh, pw, ph)) {
            if (++unsettledGeometry == 1)
                std::cerr << "SHIRAZ_DISPLAY_UNSETTLED logical=" << lw << "x" << lh
                          << " pixels=" << pw << "x" << ph << "\n";
            if (unsettledGeometry > 240)
                throw std::runtime_error(
                    "Host display geometry did not settle: " + std::to_string(lw) + "x" +
                    std::to_string(lh) + " points, " + std::to_string(pw) + "x" +
                    std::to_string(ph) + " pixels");
            return;
        }
        unsettledGeometry = 0;
        auto geometry = DisplayGeometry::from(lw, lh, pw, ph);
        if (geometry == lastGeometry)
            return;
        const int width = displayChanged ? pw : lw, height = displayChanged ? ph : lh;
        pixelScaleX = displayChanged ? double(pw) / lw : 1;
        pixelScaleY = displayChanged ? double(ph) / lh : 1;
        if (displayChanged || width != image.width || height != image.height) {
            touches.cancel(eventTime(timestamp));
            pointer.cancel(eventTime(timestamp));
            keys.cancel(eventTime(timestamp));
            if (displayChanged) {
                int windowX = 0, windowY = 0;
                SDL_GetWindowPosition(window.get(), &windowX, &windowY);
                std::cerr << "SHIRAZ_DISPLAY logical=" << lw << "x" << lh << " pixels=" << pw << "x"
                          << ph << " density=" << geometry.densityDpi
                          << " display=" << SDL_GetWindowDisplayIndex(window.get())
                          << " position=" << windowX << "," << windowY << "\n";
                displayChanged(image, geometry);
            } else
                resize(image, width, height);
            if (image.width != width || image.height != height)
                throw std::runtime_error("Display callback did not update surface geometry");
            // Wayland presents only after tick. Upload the redrawn app once,
            // skipping the empty surface allocated during a resize.
            if (!waylandWindow || !tick)
                upload();
        }
        lastGeometry = geometry;
#if defined(__linux__)
        notify_linux_choreographer_refresh(presentation_refresh_rate());
#endif
    };
    syncGeometry();
    const char* formFactor = std::getenv("SHIRAZ_FORM_FACTOR");
    const bool isMobileFormFactor =
        formFactor && (std::string(formFactor) == "phone" || std::string(formFactor) == "mobile");
    // Let Wayland compositors tile and resize the surface without a competing
    // SDL_SetWindowSize for each configure. An explicit ratio still wins.
    const char* aspectSetting = std::getenv("SHIRAZ_WINDOW_ASPECT");
    const double aspect = (isMobileFormFactor || waylandWindow) && !aspectSetting
                              ? 0.0
                              : shiraz::window_aspect(aspectSetting, image.width, image.height);
    int lockedWidth = 0, lockedHeight = 0;
    SDL_GetWindowSize(window.get(), &lockedWidth, &lockedHeight);
    int scriptedWidth = -1, scriptedHeight = -1; // replay/live resizes request exact sizes
    bool running = true;
    FrameStats frameStats;
    const char* profile = std::getenv("SHIRAZ_ANIMATION_PROFILE");
    const bool motionProfile = profile && std::strcmp(profile, "1") == 0;
    const bool measureLoop = frameStats.enabled || motionProfile;
#if defined(__linux__)
    LinuxFbSink fbSink;
#endif
    for (int frame = 0; running && (frames < 0 || frame < frames);) {
        textInput.sync();
        syncPointerCapture();
        const Uint64 frameStarted = SDL_GetPerformanceCounter();
        while (replayIndex < replay.size() && replay[replayIndex].frame == frame) {
            const auto& action = replay[replayIndex++];
            SDL_Event injected{};
            if (action.action == "resize") {
                SDL_SetWindowSize(window.get(), action.x, action.y);
                scriptedWidth = action.x;
                scriptedHeight = action.y;
                injected.type = SDL_WINDOWEVENT;
                injected.window.windowID = SDL_GetWindowID(window.get());
                injected.window.event = SDL_WINDOWEVENT_SIZE_CHANGED;
                injected.window.data1 = action.x;
                injected.window.data2 = action.y;
            } else if (action.action == "move") {
                injected.type = SDL_MOUSEMOTION;
                injected.motion.windowID = SDL_GetWindowID(window.get());
                injected.motion.x = action.x;
                injected.motion.y = action.y;
                injected.motion.state = SDL_BUTTON_LMASK;
            } else {
                injected.type = action.action == "down" ? SDL_MOUSEBUTTONDOWN : SDL_MOUSEBUTTONUP;
                injected.button.windowID = SDL_GetWindowID(window.get());
                injected.button.button = SDL_BUTTON_LEFT;
                injected.button.state = action.action == "down" ? SDL_PRESSED : SDL_RELEASED;
                injected.button.x = action.x;
                injected.button.y = action.y;
            }
            if (SDL_PushEvent(&injected) != 1)
                throw std::runtime_error("Cannot enqueue replay input");
            std::cerr << "SHIRAZ_INPUT_REPLAY " << frame << " " << action.action << " " << action.x
                      << " " << action.y << "\n";
        }
        for (const auto& line : live.poll()) {
            TestLocationCommand fix;
            if (live_location(line, fix)) {
                const char* configured = std::getenv("SHIRAZ_TEST_LOCATION");
                if (!configured || !*configured || !testLocation)
                    throw std::invalid_argument(
                        "Live location requires an explicitly configured test backend");
                pendingLocations.push_back(fix);
                SDL_Event command{};
                command.type = liveResizeEvent + 1;
                command.user.windowID = SDL_GetWindowID(window.get());
                if (SDL_PushEvent(&command) != 1)
                    throw std::runtime_error("Cannot enqueue test location");
                std::cerr << "SHIRAZ_LIVE_INPUT " << ++liveSequence << " mock_location_queued\n";
                continue;
            }
#if defined(__APPLE__)
            bool stageVisible = false;
            if (live_visibility(line, stageVisible)) {
                if (!exporter)
                    throw std::invalid_argument("Live visible requires SHIRAZ_EMBED_FRAME");
                SDL_Event command{};
                command.type = liveResizeEvent + 3;
                command.user.windowID = SDL_GetWindowID(window.get());
                command.user.code = stageVisible ? 1 : 0;
                if (SDL_PushEvent(&command) != 1)
                    throw std::runtime_error("Cannot enqueue embedded visibility");
                continue;
            }
            bool embedValue = false;
            if (live_embed(line, embedValue)) {
                if (!exporter)
                    throw std::invalid_argument("Live embed requires SHIRAZ_EMBED_FRAME");
                SDL_Event command{};
                command.type = liveResizeEvent + 2;
                command.user.windowID = SDL_GetWindowID(window.get());
                command.user.code = embedValue ? 1 : 0;
                if (SDL_PushEvent(&command) != 1)
                    throw std::runtime_error("Cannot enqueue live embed");
                std::cerr << "SHIRAZ_LIVE_INPUT " << ++liveSequence << " queued\n";
                continue;
            }
#endif
            SDL_Event command = live_event(line, SDL_GetWindowID(window.get()));
            if (command.type == SDL_WINDOWEVENT &&
                command.window.event == SDL_WINDOWEVENT_SIZE_CHANGED) {
                // Apply commands in queue order: an earlier click still belongs to
                // the old geometry, even when a resize follows in the same batch.
                int width = command.window.data1, height = command.window.data2;
                command = {};
                command.type = liveResizeEvent;
                command.user.windowID = SDL_GetWindowID(window.get());
                command.user.data1 = reinterpret_cast<void*>(intptr_t(width));
                command.user.data2 = reinterpret_cast<void*>(intptr_t(height));
            }
            if (command.type == SDL_TEXTINPUT ? !push_text_event(command)
                                              : SDL_PushEvent(&command) != 1)
                throw std::runtime_error("Cannot enqueue live input");
            std::cerr << "SHIRAZ_LIVE_INPUT " << ++liveSequence << " queued\n";
        }
#if defined(__APPLE__)
        // Pump main-thread CoreFoundation sources/timers on the SDL presentation loop.
        for (int cfIter = 0; cfIter < 16; ++cfIter) {
            if (CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.0, true) !=
                kCFRunLoopRunHandledSource) {
                break;
            }
        }
#endif
        SDL_Event event;
        bool pendingGeometry = false;
        Uint32 geometryTime = 0;
        while (SDL_PollEvent(&event)) {
            // Drain configure bursts before relayout. Flush first at any
            // input/focus boundary so coordinates use the new geometry.
            if (pendingGeometry &&
                !(event.type == SDL_WINDOWEVENT && ownWindow(event.window.windowID) &&
                  (event.window.event == SDL_WINDOWEVENT_SIZE_CHANGED ||
                   event.window.event == SDL_WINDOWEVENT_RESIZED ||
                   event.window.event == SDL_WINDOWEVENT_EXPOSED ||
                   event.window.event == SDL_WINDOWEVENT_DISPLAY_CHANGED ||
                   event.window.event == SDL_WINDOWEVENT_MOVED))) {
                syncGeometry(geometryTime);
                pendingGeometry = false;
            }
            if (event.type == SDL_WINDOWEVENT && ownWindow(event.window.windowID)) {
                switch (event.window.event) {
                case SDL_WINDOWEVENT_EXPOSED:
                case SDL_WINDOWEVENT_SIZE_CHANGED:
                case SDL_WINDOWEVENT_SHOWN:
                case SDL_WINDOWEVENT_RESTORED:
                case SDL_WINDOWEVENT_MAXIMIZED:
                    repaint = true;
                    break;
                default:
                    break;
                }
            }
            if (event.type == SDL_RENDER_TARGETS_RESET)
                repaint = true;
            if (event.type == SDL_RENDER_DEVICE_RESET)
                upload(true);
            if (event.type == liveResizeEvent + 1 && ownWindow(event.user.windowID)) {
                if (pendingLocations.empty())
                    throw std::runtime_error("Test location queue mismatch");
                auto fix = pendingLocations.front();
                pendingLocations.pop_front();
                testLocation(fix.latitude, fix.longitude, fix.accuracy);
                continue;
            }
#if defined(__APPLE__)
            if (event.type == liveResizeEvent + 3 && ownWindow(event.user.windowID)) {
                // Stale stage commands must not hide a detached native window.
                if (embedded) {
                    const bool shown = event.user.code == 1;
                    if (!shown) {
                        touches.cancel(eventTime(event.common.timestamp));
                        pointer.cancel(eventTime(event.common.timestamp));
                        keys.cancel(eventTime(event.common.timestamp));
                    }
                    if (visibility)
                        visibility(shown);
                    std::cerr << "SHIRAZ_EMBED visible=" << shown << "\n";
                }
                continue;
            }
            if (event.type == liveResizeEvent + 2 && ownWindow(event.user.windowID)) {
                const bool embed = event.user.code == 1;
                if (embed != embedded) {
                    embedded = embed;
                    exporter->setDetached(!embed);
                    exportPending = false;
                    if (embed)
                        SDL_HideWindow(window.get());
                    else {
                        SDL_ShowWindow(window.get());
                        SDL_RaiseWindow(window.get());
                    }
                    if (visibility)
                        visibility(true);
                    repaint = true;
                    std::cerr << "SHIRAZ_EMBED embedded=" << embed << "\n";
                }
                continue;
            }
#endif
            if (event.type == liveResizeEvent && ownWindow(event.user.windowID)) {
                int width = int(reinterpret_cast<intptr_t>(event.user.data1)),
                    height = int(reinterpret_cast<intptr_t>(event.user.data2));
                SDL_SetWindowSize(window.get(), width, height);
                scriptedWidth = width;
                scriptedHeight = height;
                event = {};
                event.type = SDL_WINDOWEVENT;
                event.window.windowID = SDL_GetWindowID(window.get());
                event.window.event = SDL_WINDOWEVENT_SIZE_CHANGED;
                event.window.data1 = width;
                event.window.data2 = height;
            }
            if (event.type == SDL_QUIT ||
                (event.type == SDL_WINDOWEVENT && ownWindow(event.window.windowID) &&
                 event.window.event == SDL_WINDOWEVENT_CLOSE) ||
                (event.type == SDL_KEYDOWN && ownWindow(event.key.windowID) &&
                 event.key.keysym.sym == SDLK_ESCAPE && !keyboard)) {
                touches.cancel(eventTime(event.common.timestamp));
                pointer.cancel(eventTime(event.common.timestamp));
                applyPointerCapture(false, eventTime(event.common.timestamp), false);
                gamepads.cancel_all(eventTime(event.common.timestamp), emitGamepadButton,
                                    emitGamepadMotion);
                running = false;
                break;
            }
            if (event.type == SDL_CONTROLLERDEVICEADDED) {
                openController(event.cdevice.which);
                continue;
            }
            if (event.type == SDL_CONTROLLERDEVICEREMOVED) {
                closeController(event.cdevice.which, eventTime(event.common.timestamp));
                continue;
            }
            if (event.type == SDL_CONTROLLERBUTTONDOWN || event.type == SDL_CONTROLLERBUTTONUP) {
                gamepads.button(event.cbutton.which, event.cbutton.button,
                                event.type == SDL_CONTROLLERBUTTONDOWN,
                                eventTime(event.common.timestamp), emitGamepadButton,
                                emitGamepadMotion);
                continue;
            }
            if (event.type == SDL_CONTROLLERAXISMOTION) {
                gamepads.axis(event.caxis.which, event.caxis.axis, event.caxis.value,
                              eventTime(event.common.timestamp), emitGamepadButton,
                              emitGamepadMotion);
                continue;
            }
            if ((resize || displayChanged) && event.type == SDL_WINDOWEVENT &&
                ownWindow(event.window.windowID) &&
                event.window.event == SDL_WINDOWEVENT_SIZE_CHANGED) {
                // A slow Activity recreation can leave many obsolete sizes queued.
                // Collapse only adjacent geometry/exposure events for this window;
                // input, focus and close events remain ordering barriers.
                auto validateSize = [](int w, int h) {
                    if (w > 8192 || h > 8192 ||
                        (w > 0 && h > 0 && uint64_t(w) * h > 16 * 1024 * 1024))
                        throw std::runtime_error("Window resize exceeds surface limits");
                };
                validateSize(event.window.data1, event.window.data2);
                SDL_Event next{};
                while (SDL_PeepEvents(&next, 1, SDL_PEEKEVENT, SDL_FIRSTEVENT, SDL_LASTEVENT) ==
                           1 &&
                       next.type == SDL_WINDOWEVENT && ownWindow(next.window.windowID) &&
                       (next.window.event == SDL_WINDOWEVENT_SIZE_CHANGED ||
                        next.window.event == SDL_WINDOWEVENT_RESIZED ||
                        next.window.event == SDL_WINDOWEVENT_EXPOSED)) {
                    if (SDL_PeepEvents(&next, 1, SDL_GETEVENT, SDL_FIRSTEVENT, SDL_LASTEVENT) != 1)
                        throw std::runtime_error("Cannot consume queued window geometry");
                    if (next.window.event == SDL_WINDOWEVENT_SIZE_CHANGED) {
                        validateSize(next.window.data1, next.window.data2);
                        if (next.window.data1 > 0 && next.window.data2 > 0)
                            event = next;
                    }
                }
                int width = event.window.data1, height = event.window.data2;
                int actualWidth, actualHeight;
                SDL_GetWindowSize(window.get(), &actualWidth, &actualHeight);
                if (width != actualWidth || height != actualHeight)
                    continue; // obsolete configure notification
                if (aspect > 0 && !(width == scriptedWidth && height == scriptedHeight)) {
                    int lockedW = width, lockedH = height;
                    lockAspect(window.get(), aspect, lockedWidth, lockedHeight, lockedW, lockedH);
                    if (std::abs(lockedW - width) > 1 || std::abs(lockedH - height) > 1) {
                        std::cerr << "SHIRAZ_ASPECT_LOCK " << width << "x" << height << " -> "
                                  << lockedW << "x" << lockedH << "\n";
                        SDL_SetWindowSize(window.get(), lockedW, lockedH);
                        int appliedW = 0, appliedH = 0;
                        SDL_GetWindowSize(window.get(), &appliedW, &appliedH);
                        // Applied: the snapped size event relayouts. Refused (maximized,
                        // fullscreen, tiling): lay out the size the window really has.
                        if (std::abs(appliedW - lockedW) <= 1 && std::abs(appliedH - lockedH) <= 1)
                            continue;
                        width = appliedW;
                        height = appliedH;
                    }
                }
                lockedWidth = width;
                lockedHeight = height;
                if (waylandWindow) {
                    pendingGeometry = true;
                    geometryTime = event.common.timestamp;
                } else
                    syncGeometry(event.common.timestamp);
            }
            if (event.type == SDL_WINDOWEVENT && ownWindow(event.window.windowID) &&
                event.window.event == SDL_WINDOWEVENT_DISPLAY_CHANGED && !pendingGeometry)
                syncGeometry(event.common.timestamp);
            if (event.type == SDL_WINDOWEVENT && ownWindow(event.window.windowID) &&
                event.window.event == SDL_WINDOWEVENT_FOCUS_LOST) {
#if defined(__linux__)
                inputBoost.cancel();
#endif
                pointerOnlySeat = pointerFocus = false;
                windowFocused = false;
                touches.cancel(eventTime(event.common.timestamp));
                pointer.cancel(eventTime(event.common.timestamp));
                keys.cancel(eventTime(event.common.timestamp));
                mouseButtonsMask = 0;
                applyPointerCapture(false, eventTime(event.common.timestamp), true);
                gamepads.cancel_all(eventTime(event.common.timestamp), emitGamepadButton,
                                    emitGamepadMotion);
                textInput.hideOsk();
                if (focus)
                    focus(false);
            }
            if (event.type == SDL_WINDOWEVENT && ownWindow(event.window.windowID) &&
                event.window.event == SDL_WINDOWEVENT_FOCUS_GAINED) {
#if defined(__linux__)
                inputBoost.start();
#endif
                pointerOnlySeat = pointerFocus = false;
                windowFocused = true;
                if (focus)
                    focus(true);
            }
            if (event.type == SDL_WINDOWEVENT && ownWindow(event.window.windowID) &&
                (event.window.event == SDL_WINDOWEVENT_HIDDEN ||
                 event.window.event == SDL_WINDOWEVENT_MINIMIZED)) {
                if (pointerFocus) {
                    pointerFocus = false;
                    focus(false);
                }
                windowFocused = false;
                touches.cancel(eventTime(event.common.timestamp));
                pointer.cancel(eventTime(event.common.timestamp));
                mouseButtonsMask = 0;
                applyPointerCapture(false, eventTime(event.common.timestamp), true);
                gamepads.cancel_all(eventTime(event.common.timestamp), emitGamepadButton,
                                    emitGamepadMotion);
                textInput.hideOsk();
            }
#if defined(__APPLE__)
            if (event.type == SDL_WINDOWEVENT && ownWindow(event.window.windowID) && visibility &&
                !embedded) {
#else
            if (event.type == SDL_WINDOWEVENT && ownWindow(event.window.windowID) && visibility) {
#endif
                switch (event.window.event) {
                case SDL_WINDOWEVENT_HIDDEN:
                case SDL_WINDOWEVENT_MINIMIZED:
                    visibility(false);
                    break;
                case SDL_WINDOWEVENT_SHOWN:
                case SDL_WINDOWEVENT_RESTORED:
                case SDL_WINDOWEVENT_MAXIMIZED:
                    visibility(true);
                    break;
                default:
                    break;
                }
            }
            if (keyboard && (event.type == SDL_KEYDOWN || event.type == SDL_KEYUP) &&
                ownWindow(event.key.windowID)) {
#if defined(__APPLE__)
                int meta = android_meta(macos_shortcut_modifiers(SDL_Keymod(event.key.keysym.mod)));
#else
                int meta = android_meta(SDL_Keymod(event.key.keysym.mod));
#endif
                if (event.type == SDL_KEYDOWN)
                    keys.down(event.key.keysym.scancode, android_key(event.key.keysym.sym),
                              linux_scan(event.key.keysym.scancode), meta, event.key.repeat != 0,
                              eventTime(event.key.timestamp),
                              text && (text_input_request.load() & 1) &&
                                  editor_text_key(event.key.keysym.sym,
                                                  SDL_Keymod(event.key.keysym.mod)));
                else {
                    keys.up(event.key.keysym.scancode, meta, eventTime(event.key.timestamp));
                    if (frames < 0)
                        break;
                }
            }
            if (event.type == active.textEvent && ownWindow(event.user.windowID)) {
                if (active.pendingText.empty())
                    throw std::runtime_error("Live text queue mismatch");
                const Uint32 timestamp = event.common.timestamp;
                event = active.pendingText.front();
                active.pendingText.pop_front();
                event.common.timestamp = timestamp;
            }
            if (event.type == SDL_TEXTEDITING && preedit && ownWindow(event.edit.windowID)) {
                const auto length = strnlen(event.edit.text, sizeof(event.edit.text));
                if (length == sizeof(event.edit.text))
                    throw std::runtime_error("Unterminated SDL text-editing event");
                preedit(std::string(event.edit.text, length), event.edit.start, event.edit.length,
                        eventTime(event.edit.timestamp));
            }
            if (event.type == SDL_TEXTEDITING_EXT) {
                std::unique_ptr<char, decltype(&SDL_free)> buffer(event.editExt.text, SDL_free);
                if (preedit && ownWindow(event.editExt.windowID)) {
                    std::string composing;
                    if (buffer)
                        composing.assign(buffer.get(), strnlen(buffer.get(), 65536));
                    preedit(composing, event.editExt.start, event.editExt.length,
                            eventTime(event.editExt.timestamp));
                }
            }
            if (text && event.type == SDL_TEXTINPUT && ownWindow(event.text.windowID)) {
                const auto length = strnlen(event.text.text, sizeof(event.text.text));
                if (length == sizeof(event.text.text))
                    throw std::runtime_error("Unterminated SDL text event");
                if (length)
                    text(std::string(event.text.text, length),
                         keys.textTime(eventTime(event.text.timestamp)));
            }
            if (event.type == SDL_WINDOWEVENT && ownWindow(event.window.windowID) &&
                event.window.event == SDL_WINDOWEVENT_LEAVE) {
                if (pointer.accepts(mouse_source) && !mouseCaptured)
                    pointer.cancel(eventTime(event.common.timestamp));
                if (pointerFocus) {
                    pointerFocus = false;
                    focus(false);
                }
            }
            if ((event.type == SDL_MOUSEBUTTONDOWN || event.type == SDL_MOUSEBUTTONUP) &&
                ownWindow(event.button.windowID) && event.button.which != SDL_TOUCH_MOUSEID) {
                if (pointerCaptureActive) {
                    const int androidBtn = sdl_mouse_button_to_android(event.button.button);
                    const int64_t ts = eventTime(event.common.timestamp);
                    if (event.type == SDL_MOUSEBUTTONDOWN && androidBtn != 0 &&
                        !(capturedButtons & androidBtn)) {
                        const bool firstDown = (capturedButtons == 0);
                        capturedButtons |= androidBtn;
                        if (gameInput.capturedPointer) {
                            if (firstDown)
                                gameInput.capturedPointer({0 /*ACTION_DOWN*/, 0.0f, 0.0f, 0.0f,
                                                           0.0f, capturedButtons, 0, ts});
                            gameInput.capturedPointer({11 /*ACTION_BUTTON_PRESS*/, 0.0f, 0.0f, 0.0f,
                                                       0.0f, capturedButtons, androidBtn, ts});
                        }
                    } else if (event.type == SDL_MOUSEBUTTONUP && androidBtn != 0 &&
                               (capturedButtons & androidBtn)) {
                        capturedButtons &= ~androidBtn;
                        if (gameInput.capturedPointer) {
                            gameInput.capturedPointer({12 /*ACTION_BUTTON_RELEASE*/, 0.0f, 0.0f,
                                                       0.0f, 0.0f, capturedButtons, androidBtn,
                                                       ts});
                            if (capturedButtons == 0)
                                gameInput.capturedPointer(
                                    {1 /*ACTION_UP*/, 0.0f, 0.0f, 0.0f, 0.0f, 0, 0, ts});
                        }
                    }
                    continue;
                }
                if (!touches.active() && event.button.button == SDL_BUTTON_LEFT) {
                    if (event.type == SDL_MOUSEBUTTONDOWN && !pointer.active()) {
                        activatePointerWindow();
                        mouse = event.button.which;
                        sample(PointerAction::Down,
                               {double(event.button.x), double(event.button.y)}, mouse_source,
                               event.common.timestamp);
                    } else if (event.type == SDL_MOUSEBUTTONUP && pointer.accepts(mouse_source) &&
                               event.button.which == mouse) {
                        sample(PointerAction::Up, {double(event.button.x), double(event.button.y)},
                               mouse_source, event.common.timestamp);
                        if (frames < 0)
                            break;
                    }
                } else if (!touches.active() && event.button.button != SDL_BUTTON_LEFT &&
                           gameInput.mouseButton) {
                    const int androidBtn = sdl_mouse_button_to_android(event.button.button);
                    if (androidBtn != 0) {
                        int w, h;
                        SDL_GetWindowSize(window.get(), &w, &h);
                        const auto vp =
                            input_viewport(image.width, image.height, w, h, bool(displayChanged));
                        auto mapped = map_pointer({double(event.button.x), double(event.button.y)},
                                                  vp, image.width, image.height);
                        const int64_t ts = eventTime(event.common.timestamp);
                        if (event.type == SDL_MOUSEBUTTONDOWN && mapped &&
                            !(mouseButtonsMask & androidBtn)) {
                            mouseButtonsMask |= androidBtn;
                            gameInput.mouseButton({11 /*ACTION_BUTTON_PRESS*/, float(mapped->x),
                                                   float(mapped->y), 0.0f, 0.0f, mouseButtonsMask,
                                                   androidBtn, ts});
                        } else if (event.type == SDL_MOUSEBUTTONUP &&
                                   (mouseButtonsMask & androidBtn)) {
                            mouseButtonsMask &= ~androidBtn;
                            float mx = mapped ? float(mapped->x)
                                              : (vp.width > 0 ? float((event.button.x - vp.x) *
                                                                      image.width / vp.width)
                                                              : 0.0f);
                            float my = mapped ? float(mapped->y)
                                              : (vp.height > 0 ? float((event.button.y - vp.y) *
                                                                       image.height / vp.height)
                                                               : 0.0f);
                            if (std::isfinite(mx) && std::isfinite(my))
                                gameInput.mouseButton({12 /*ACTION_BUTTON_RELEASE*/, mx, my, 0.0f,
                                                       0.0f, mouseButtonsMask, androidBtn, ts});
                        }
                    }
                }
            }
            if (event.type == SDL_MOUSEWHEEL && ownWindow(event.wheel.windowID)) {
                float dx = event.wheel.x, dy = event.wheel.y;
#if SDL_VERSION_ATLEAST(2, 0, 18)
                dx = event.wheel.preciseX;
                dy = event.wheel.preciseY;
#endif
                if (event.wheel.direction == SDL_MOUSEWHEEL_FLIPPED) {
                    dx = -dx;
                    dy = -dy;
                }
                if (pointerCaptureActive) {
                    if (gameInput.capturedPointer && std::isfinite(dx) && std::isfinite(dy))
                        gameInput.capturedPointer({8 /*ACTION_SCROLL*/, 0.0f, 0.0f, dx, dy,
                                                   capturedButtons, 0,
                                                   eventTime(event.common.timestamp)});
                    continue;
                }
                if (input && !pointer.active() && !touches.active()) {
                    int w, h;
                    SDL_GetWindowSize(window.get(), &w, &h);
                    int mx, my;
                    SDL_GetMouseState(&mx, &my);
#if SDL_VERSION_ATLEAST(2, 26, 0)
                    mx = event.wheel.mouseX;
                    my = event.wheel.mouseY;
#endif
                    auto mapped = map_pointer(
                        {double(mx), double(my)},
                        input_viewport(image.width, image.height, w, h, bool(displayChanged)),
                        image.width, image.height);
                    if (mapped && std::isfinite(dx) && std::isfinite(dy))
                        input({PointerAction::Scroll, *mapped, mouse_source,
                               eventTime(event.common.timestamp), dx, dy});
                }
            }
            if (!pointerCaptureActive && event.type == SDL_MULTIGESTURE && input &&
                !pointer.active() && !touches.active() &&
                (SDL_GetWindowFlags(window.get()) & SDL_WINDOW_INPUT_FOCUS)) {
                const float pinchDy =
                    pinch_scroll_delta(event.mgesture.numFingers, event.mgesture.dDist);
                if (pinchDy != 0.0f) {
                    int w, h;
                    SDL_GetWindowSize(window.get(), &w, &h);
                    int mx, my;
                    SDL_GetMouseState(&mx, &my);
                    auto mapped = map_pointer(
                        {double(mx), double(my)},
                        input_viewport(image.width, image.height, w, h, bool(displayChanged)),
                        image.width, image.height);
                    if (mapped)
                        input({PointerAction::Scroll, *mapped, mouse_source,
                               eventTime(event.common.timestamp), 0.0f, pinchDy});
                }
            }
            if (event.type == SDL_MOUSEMOTION && ownWindow(event.motion.windowID) &&
                event.motion.which != SDL_TOUCH_MOUSEID) {
                if (pointerCaptureActive) {
                    if (gameInput.capturedPointer &&
                        (event.motion.xrel != 0 || event.motion.yrel != 0))
                        gameInput.capturedPointer(
                            {2 /*ACTION_MOVE*/, float(event.motion.xrel), float(event.motion.yrel),
                             0.0f, 0.0f, capturedButtons, 0, eventTime(event.common.timestamp)});
                    continue;
                }
                if (!touches.active()) {
                    if (pointer.active() && event.motion.which == mouse)
                        sample(PointerAction::Move,
                               {double(event.motion.x), double(event.motion.y)}, mouse_source,
                               event.common.timestamp);
                    else if (!pointer.active() && input) {
                        int w, h;
                        SDL_GetWindowSize(window.get(), &w, &h);
                        auto mapped = map_pointer(
                            {double(event.motion.x), double(event.motion.y)},
                            input_viewport(image.width, image.height, w, h, bool(displayChanged)),
                            image.width, image.height);
                        if (mapped)
                            input({PointerAction::HoverMove, *mapped, mouse_source,
                                   eventTime(event.common.timestamp)});
                        else
                            request_pointer_icon(1000);
                    }
                }
            }
            if ((event.type == SDL_FINGERDOWN || event.type == SDL_FINGERMOTION ||
                 event.type == SDL_FINGERUP) &&
                ownWindow(event.tfinger.windowID) && event.tfinger.touchId != SDL_MOUSE_TOUCHID) {
                if (!allow_touch_device_type(int(SDL_GetTouchDeviceType(event.tfinger.touchId))))
                    continue;
                if (!pointer.active() && !pointerCaptureActive) {
                    if (event.type == SDL_FINGERDOWN)
                        activatePointerWindow();
                    int w, h;
                    SDL_GetWindowSize(window.get(), &w, &h);
                    touches.sample(
                        event.type == SDL_FINGERDOWN ? PointerAction::Down
                        : event.type == SDL_FINGERUP ? PointerAction::Up
                                                     : PointerAction::Move,
                        event.tfinger.touchId, event.tfinger.fingerId,
                        {double(event.tfinger.x) * w, double(event.tfinger.y) * h},
                        event.tfinger.pressure,
                        input_viewport(image.width, image.height, w, h, bool(displayChanged)),
                        image.width, image.height, eventTime(event.common.timestamp));
                    if (event.type == SDL_FINGERUP && frames < 0)
                        break;
                }
            }
        }
        if (!running)
            break;
        syncGeometry(pendingGeometry ? geometryTime : 0);
#if defined(__linux__)
        inputBoost.tick();
#endif
        const double tickStarted = measureLoop ? FrameStats::now() : 0;
        gpu_prepare();
        if (tick) {
            const int frameWidth = image.width, frameHeight = image.height;
            if (!tick(image))
                break;
            if (image.width != frameWidth || image.height != frameHeight)
                throw std::runtime_error("Frame callback changed presentation geometry");
            upload();
        }
        if (gpuRevision != gpu_revision()) {
            repaint = true;
            gpuRevision = gpu_revision();
        }
#if defined(__APPLE__)
        if (exportPending && embedded)
            exportPending = !exporter->publish(exportPixels.data(), exportWidth, exportHeight);
#endif
        const double ticked = measureLoop ? FrameStats::now() : 0;
        const uint64_t presentsBefore = presents;
        double presentElapsedMs = 0.0;
        double paceMs = 0.0;
        bool pacedHandoff = false;
        int w, h;
        checked(SDL_GetRendererOutputSize(renderer.get(), &w, &h));
        if (w > 0 && h > 0 && (repaint || w != presentedWidth || h != presentedHeight)) {
            // Native-resolution pixels must not be resampled. Linear filtering
            // remains useful for fixed-size diagnostic surfaces/letterboxing.
            // A live-resizable window (soft keyboard / split view) is briefly out of step with
            // the app's surface until the app lays out and redraws at the new size. Showing the
            // old frame letterbox-scaled makes the whole page jump and flicker; show it 1:1,
            // top-left anchored and cropped (what Android's adjustResize looks like) instead.
            const bool transitional =
                (resize || displayChanged) && (w != image.width || h != image.height);
            checked(SDL_SetTextureScaleMode(
                texture.get(), (transitional || (w == image.width && h == image.height))
                                   ? SDL_ScaleModeNearest
                                   : SDL_ScaleModeLinear));
            auto v = fit(image.width, image.height, w, h);
            SDL_Rect rect{int(v.x), int(v.y), int(v.width), int(v.height)};
            if (transitional)
                rect = SDL_Rect{0, 0, image.width, image.height};
            if (!gpu_present(w, h, image.pixels.data(), image.width, image.height)) {
                checked(SDL_SetRenderDrawColor(renderer.get(), 0, 0, 0, 255));
                checked(SDL_RenderClear(renderer.get()));
                checked(SDL_RenderCopy(renderer.get(), texture.get(), nullptr, &rect));
            }
            checked(SDL_RenderFlush(renderer.get()));
#if defined(__APPLE__)
            eglSurfaceReport.sample(renderer.get());
#endif
#if defined(__APPLE__)
            // Embedded: export what the renderer produced (CPU and GPU Canvas
            // layers composed), at the window's pixel size.
            if (exporter && embedded) {
                int cw = 0, ch = 0;
                checked(SDL_GetRendererOutputSize(renderer.get(), &cw, &ch));
                if (cw > 0 && ch > 0 && cw <= FrameExportLayout::maxSide &&
                    ch <= FrameExportLayout::maxSide &&
                    uint64_t(cw) * uint64_t(ch) <= FrameExportLayout::maxPixels) {
                    exportPixels.resize(size_t(cw) * size_t(ch));
                    checked(SDL_RenderReadPixels(renderer.get(), nullptr, SDL_PIXELFORMAT_ARGB8888,
                                                 exportPixels.data(), cw * 4));
                    exportWidth = cw;
                    exportHeight = ch;
                    exportPending = !exporter->publish(exportPixels.data(), cw, ch);
                }
            }
#endif
            // Direct Linux framebuffer sink (SHIRAZ_PRESENT_FB=/dev/fb0) avoids PPM
            // serialization when running inside headless VM/browser hosts.
            bool presentedToFb = false;
#if defined(__linux__)
            presentedToFb = fbSink.present(renderer.get());
#endif
            // Opt-in app-surface observation reads the actual renderer output,
            // including GPU sampling, rather than only the CPU Canvas buffer.
            const char* capture = std::getenv("SHIRAZ_PRESENT_SNAPSHOT");
            if (!presentedToFb && capture && *capture) {
                int cw = 0, ch = 0;
                checked(SDL_GetRendererOutputSize(renderer.get(), &cw, &ch));
                if (cw <= 0 || ch <= 0 || cw > 8192 || ch > 8192 ||
                    int64_t(cw) * ch > 16 * 1024 * 1024)
                    throw std::runtime_error("Presentation snapshot bounds");
                std::vector<uint32_t> output(static_cast<size_t>(cw) * ch);
                checked(SDL_RenderReadPixels(renderer.get(), nullptr, SDL_PIXELFORMAT_ARGB8888,
                                             output.data(), cw * 4));
                const std::string temporary = std::string(capture) + ".tmp";
                std::ofstream file(temporary, std::ios::binary | std::ios::trunc);
                file << "P6\n" << cw << ' ' << ch << "\n255\n";
                for (uint32_t pixel : output) {
                    const char rgb[] = {char(pixel >> 16), char(pixel >> 8), char(pixel)};
                    file.write(rgb, 3);
                }
                file.close();
                if (!file || std::rename(temporary.c_str(), capture) != 0)
                    throw std::runtime_error("Cannot write presentation snapshot");
            }
#if defined(__APPLE__)
            // M4b presenter sample sequence (DESIGN-v2 section 7.3), opt-in observation:
            // SHIRAZ_PRESENT_SAMPLES=<path>[,full_every=N] appends "seq t_ns centre tl br" per
            // present (three 1x1 reads of the renderer output at app-relative points: window
            // centre, inside the top-left 64 px block, inside the bottom-right 32x96 px block),
            // and every Nth present writes <path>-present-<seq>.ppm. Each read is an observer read.
            static const std::string samples = [] {
                const char* v = std::getenv("SHIRAZ_PRESENT_SAMPLES");
                return std::string(v ? v : "");
            }();
            if (!samples.empty()) {
                static const std::string path = samples.substr(0, samples.find(','));
                static const long fullEvery = [] {
                    auto at = samples.find(",full_every=");
                    return at == std::string::npos
                               ? 0L
                               : std::strtol(samples.c_str() + at + 12, nullptr, 10);
                }();
                static uint64_t sequence = 0;
                ++sequence;
                using Observe = void (*)(const char*, uint64_t);
                static const Observe observe =
                    reinterpret_cast<Observe>(dlsym(RTLD_DEFAULT, "shiraz_observer_reads_add"));
                const double scale = v.width / double(image.width);
                const int points[3][2] = {{int(v.x + v.width / 2), int(v.y + v.height / 2)},
                                          {int(v.x + 32 * scale), int(v.y + 32 * scale)},
                                          {int(v.x + (image.width - 16) * scale),
                                           int(v.y + (image.height - 48) * scale)}};
                const auto now = std::chrono::duration_cast<std::chrono::nanoseconds>(
                                     std::chrono::steady_clock::now().time_since_epoch())
                                     .count();
                std::ofstream file(path, std::ios::app);
                file << sequence << ' ' << now;
                for (const auto& point : points) {
                    uint32_t pixel = 0;
                    SDL_Rect one{point[0], point[1], 1, 1};
                    checked(SDL_RenderReadPixels(renderer.get(), &one, SDL_PIXELFORMAT_ARGB8888,
                                                 &pixel, 4));
                    if (observe)
                        observe("present-samples", 4);
                    char hex[8];
                    std::snprintf(hex, sizeof hex, "%06x", pixel & 0xffffff);
                    file << ' ' << hex;
                }
                file << '\n';
                if (fullEvery > 0 && sequence % uint64_t(fullEvery) == 0) {
                    int cw = 0, ch = 0;
                    checked(SDL_GetRendererOutputSize(renderer.get(), &cw, &ch));
                    if (cw > 0 && ch > 0 && cw <= 8192 && ch <= 8192) {
                        std::vector<uint32_t> output(static_cast<size_t>(cw) * ch);
                        checked(SDL_RenderReadPixels(renderer.get(), nullptr,
                                                     SDL_PIXELFORMAT_ARGB8888, output.data(),
                                                     cw * 4));
                        if (observe)
                            observe("present-samples", uint64_t(cw) * ch * 4);
                        std::ofstream ppm(path + "-present-" + std::to_string(sequence) + ".ppm",
                                          std::ios::binary | std::ios::trunc);
                        ppm << "P6\n" << cw << ' ' << ch << "\n255\n";
                        for (uint32_t pixel : output) {
                            const char rgb[] = {char(pixel >> 16), char(pixel >> 8), char(pixel)};
                            ppm.write(rgb, 3);
                        }
                    }
                }
            }
#endif
#if defined(__linux__)
            const auto period =
                std::chrono::nanoseconds(std::llround(1000000000.0 / presentation_refresh_rate()));
            const auto ready = PresentationPacer::Clock::now();
            const auto due =
                pacer.deadline(ready, period, presentedWidth != w || presentedHeight != h);
            if (ready < due)
                std::this_thread::sleep_until(due);
            const auto handoff = PresentationPacer::Clock::now();
            if (motionProfile)
                paceMs = std::chrono::duration<double, std::milli>(handoff - ready).count();
            pacedHandoff = true;
#endif
            const Uint64 presentStarted = SDL_GetPerformanceCounter();
            SDL_RenderPresent(renderer.get());
            presentElapsedMs = 1000.0 * (SDL_GetPerformanceCounter() - presentStarted) /
                               SDL_GetPerformanceFrequency();
#if defined(__linux__)
            pacer.presented(handoff, PresentationPacer::Clock::now(), hardwareVsyncDriver);
            if (rendererInfo.flags & SDL_RENDERER_PRESENTVSYNC)
                notify_linux_choreographer_vsync(presentation_refresh_rate());
#endif
            repaint = false;
            presentedWidth = w;
            presentedHeight = h;
            ++presents;
        } else {
            ++skippedPresents;
#if defined(__linux__)
            pacer.reset();
#endif
        }
        // SDL submission is distinct from compositor presentation feedback.
        // Keep idle ticks out of the motion stream. On Linux steady_clock and
        // ART's System.nanoTime share CLOCK_MONOTONIC.
        if (motionProfile && presents != presentsBefore && presents <= 20000) {
            const auto time = std::chrono::steady_clock::now().time_since_epoch();
            const auto us = std::chrono::duration_cast<std::chrono::microseconds>(time).count();
            std::fprintf(stderr,
                         "SHIRAZ_MOTION event=swap t_us=%lld seq=%llu tick_us=%.0f "
                         "pace_us=%.0f swap_us=%.0f\n",
                         static_cast<long long>(us), static_cast<unsigned long long>(presents),
                         (ticked - tickStarted) * 1000, paceMs * 1000, presentElapsedMs * 1000);
        }
        if (frameStats.enabled)
            frameStats.sample(frame, tickStarted, ticked, FrameStats::now(),
                              presents != presentsBefore);
        if (frames > 0)
            ++frame;
        // Idle ticks and hosts without pre-present pacing still need a wait
        // unless their accelerated driver already blocked on vblank.
        const double elapsed =
            1000.0 * (SDL_GetPerformanceCounter() - frameStarted) / SDL_GetPerformanceFrequency();
        const double budget = 1000.0 / presentation_refresh_rate();
        const bool vsyncPaced = presents != presentsBefore && hardwareVsyncDriver &&
                                (presentElapsedMs >= 1.0 || elapsed >= budget * 0.85) &&
                                elapsed >= budget * 0.5;
        if (!pacedHandoff && !vsyncPaced && elapsed < budget) {
            const int delayMs = static_cast<int>(budget - elapsed);
            if (delayMs > 0)
                SDL_WaitEventTimeout(nullptr, delayMs);
        }
    }
    const char* trace = std::getenv("SHIRAZ_TRACE_PRESENT");
    if (trace && std::string(trace) == "1")
        std::cerr << "SHIRAZ_TEXTURE_UPLOAD uploads=" << uploads << " unchanged=" << skippedUploads
                  << "\n";
    if (trace && std::string(trace) == "1")
        std::cerr << "SHIRAZ_WINDOW_PRESENT presents=" << presents
                  << " unchanged=" << skippedPresents << "\n";
    touches.cancel(eventTime());
    pointer.cancel(eventTime());
    keys.cancel(eventTime());
}
} // namespace shiraz

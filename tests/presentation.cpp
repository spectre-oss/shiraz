// SPDX-License-Identifier: GPL-3.0-only
#if defined(_WIN32)
#define SDL_MAIN_HANDLED
#include "shiraz/sdl_keyboard.hpp"
#include "shiraz/win32/d3d11_probe.hpp"
#endif
#include "shiraz/live_input.hpp"
#include "shiraz/presentation.hpp"
#include "shiraz/presentation_input.hpp"
#if defined(__linux__)
#include "shiraz/linux/input_boost.hpp"
#include "shiraz/linux/presentation_pacing.hpp"
#endif
#if defined(__APPLE__)
#include "shiraz/sdl_keyboard.hpp"
#endif
#include <SDL.h>
#include <atomic>
#include <cassert>
#include <cstdlib>
#include <cstring>
#include <fstream>
#include <iostream>
#include <sstream>
#include <unistd.h>

namespace {
#if defined(_WIN32)
int setenv(const char* name, const char* value, int overwrite) {
    if (!overwrite && std::getenv(name))
        return 0;
    return _putenv_s(name, value ? value : "") == 0 ? 0 : -1;
}
int unsetenv(const char* name) {
    return _putenv_s(name, "") == 0 ? 0 : -1;
}
#endif
std::atomic<bool> sent{false};
Uint32 close_window(Uint32, void*) {
    SDL_Event event{};
    event.type = SDL_QUIT;
    sent.store(true);
    if (SDL_PushEvent(&event) != 1)
        std::abort();
    return 0;
}
} // namespace
int main() {
#if defined(__linux__)
    {
        cpu_set_t mask;
        assert(!shiraz::InputBoost::parse(nullptr, mask));
        for (const char* bad : {"", "-1", "3,4,", "2,,5", "2,off", "3 4", "1,2-3", "99999999"})
            assert(!shiraz::InputBoost::parse(bad, mask));
        assert(shiraz::InputBoost::parse("1,2,2,7", mask));
        assert(CPU_COUNT(&mask) == 3 && CPU_ISSET(1, &mask) && CPU_ISSET(7, &mask));
        cpu_set_t before, after;
        if (sched_getaffinity(0, sizeof(before), &before) == 0) {
            shiraz::InputBoost boost("0");
            boost.start();
            boost.tick();
            boost.cancel();
            assert(sched_getaffinity(0, sizeof(after), &after) == 0 && CPU_EQUAL(&before, &after));
        }
    }
    {
        using namespace std::chrono_literals;
        using Pacer = shiraz::PresentationPacer;
        Pacer pacer;
        const auto start = Pacer::Clock::time_point{} + 1s;
        assert(pacer.deadline(start, 16ms, false) == start);
        pacer.presented(start, start + 1ms, false);
        assert(pacer.deadline(start + 6ms, 16ms, false) == start + 16ms);
        pacer.presented(start + 17ms, start + 18ms, true);
        assert(pacer.deadline(start + 30ms, 16ms, false) == start + 32ms);
        pacer.presented(start + 40ms, start + 41ms, false);
        assert(pacer.deadline(start + 43ms, 16ms, false) == start + 52ms);
        pacer.presented(start + 52ms, start + 65ms, true);
        assert(pacer.deadline(start + 66ms, 16ms, false) == start + 66ms);
        pacer.presented(start + 66ms, start + 67ms, false);
        assert(pacer.deadline(start + 70ms, 16ms, true) == start + 70ms);
        pacer.presented(start + 70ms, start + 71ms, false);
        assert(pacer.deadline(start + 74ms, 8ms, false) == start + 74ms);
        pacer.presented(start + 74ms, start + 75ms, false);
        assert(pacer.deadline(start + 100ms, 8ms, false) == start + 100ms);
        pacer.presented(start + 100ms, start + 101ms, false);
        pacer.reset();
        assert(pacer.deadline(start + 102ms, 8ms, false) == start + 102ms);
    }
#endif
#if defined(_WIN32)
    SDL_SetMainReady();
#endif
    const bool hostOnly = std::getenv("SHIRAZ_HOST_SDL_VIDEODRIVER") != nullptr;
    if (hostOnly)
        assert(!std::getenv("SDL_VIDEODRIVER") && !std::getenv("SDL_RENDER_DRIVER"));
    // Cross-platform touchpad pinch zoom, indirect touch filtering, and live-resize policy.
    assert(shiraz::allow_touch_device_type(-1));
    assert(shiraz::allow_touch_device_type(0));
    assert(!shiraz::allow_touch_device_type(1));
    assert(!shiraz::allow_touch_device_type(2));
    assert(shiraz::pinch_scroll_delta(1, 0.5f) == 0.0f);
    assert(shiraz::pinch_scroll_delta(3, 0.5f) == 0.0f);
    assert(shiraz::pinch_scroll_delta(2, 1e-6f) == 0.0f);
    assert(shiraz::pinch_scroll_delta(2, 0.2f) > 3.0f);
    assert(shiraz::pinch_scroll_delta(2, -0.2f) < -3.0f);
    assert(!shiraz::should_enable_live_resize_watch(nullptr));
    assert(!shiraz::should_enable_live_resize_watch("dummy"));
    assert(!shiraz::should_enable_live_resize_watch("offscreen"));
    assert(!shiraz::should_enable_live_resize_watch("wayland"));
    assert(shiraz::should_enable_live_resize_watch("x11"));
    assert(shiraz::should_enable_live_resize_watch("cocoa"));
    assert(shiraz::should_enable_live_resize_watch("windows"));
    auto hdpi = shiraz::DisplayGeometry::from(540, 1076, 1080, 2152);
    assert(hdpi.densityDpi == 320);
    auto fractional = shiraz::DisplayGeometry::from(800, 600, 1000, 750);
    assert(fractional.densityDpi == 200);
#if defined(__APPLE__)
    // Verify Retina 1.5x (240 dpi), 1.75x (280 dpi), and 2x (320 dpi) pointer/touch geometry
    // plus macOS Command-key -> Android Ctrl shortcut policy (with raw Meta opt-out).
    {
        auto scale150 = shiraz::DisplayGeometry::from(600, 800, 900, 1200);
        auto scale175 = shiraz::DisplayGeometry::from(400, 800, 700, 1400);
        assert(scale150.densityDpi == 240);
        assert(scale175.densityDpi == 280);
        auto vp150 = shiraz::input_viewport(scale150.pixelWidth, scale150.pixelHeight,
                                            scale150.logicalWidth, scale150.logicalHeight, true);
        auto pt150 =
            shiraz::map_pointer({200, 400}, vp150, scale150.pixelWidth, scale150.pixelHeight);
        assert(pt150 && pt150->x == 300 && pt150->y == 600);

        const int cmdMeta = shiraz::android_meta(shiraz::macos_shortcut_modifiers(KMOD_LGUI, true));
        assert((cmdMeta & (4096 | 8192)) == (4096 | 8192));
        assert((cmdMeta & (65536 | 131072)) == 0);
        const int cmdShiftMeta = shiraz::android_meta(
            shiraz::macos_shortcut_modifiers(SDL_Keymod(KMOD_RGUI | KMOD_LSHIFT), true));
        assert((cmdShiftMeta & (4096 | 16384 | 1 | 64)) == (4096 | 16384 | 1 | 64));
        assert((cmdShiftMeta & (65536 | 262144)) == 0);
        const int rawMeta =
            shiraz::android_meta(shiraz::macos_shortcut_modifiers(KMOD_LGUI, false));
        assert((rawMeta & (65536 | 131072)) == (65536 | 131072));
        assert((rawMeta & 4096) == 0);
        assert(!shiraz::editor_text_key(SDLK_c, KMOD_LGUI));
    }
#endif
#if defined(_WIN32)
    // Verify Windows Per-Monitor DPI scaling, Precision Touchpad pinch/filter,
    // and SDL keyboard -> Android KeyEvent/evdev scan code mapping.
    {
        assert(shiraz::win32_dpi_to_android_density(120) == 200);
        assert(shiraz::win32_dpi_to_android_density(144) == 240);
        assert(shiraz::win32_allow_touch_device_type(0));
        assert(!shiraz::win32_allow_touch_device_type(1));
        assert(shiraz::win32_pinch_scroll_delta(2, 0.2f) > 1.0f);
        assert(shiraz::android_key(SDLK_a) == 29);
        assert(shiraz::android_key(SDLK_RETURN) == 66);
        assert(shiraz::android_meta(KMOD_LCTRL) == (4096 | 8192));
        assert(shiraz::editor_text_key(SDLK_a, KMOD_NONE));
        assert(!shiraz::editor_text_key(SDLK_c, KMOD_LCTRL));
    }
#endif
    auto mapped = shiraz::map_pointer(
        {270, 538},
        shiraz::fit(hdpi.pixelWidth, hdpi.pixelHeight, hdpi.logicalWidth, hdpi.logicalHeight),
        hdpi.pixelWidth, hdpi.pixelHeight);
    assert(mapped && mapped->x == 540 && mapped->y == 1076);
    // A rounded fractional output must not create input-only letterboxing.
    auto fractionalViewport = shiraz::input_viewport(675, 859, 540, 687, true);
    auto edge = shiraz::map_pointer({0, 0}, fractionalViewport, 675, 859);
    auto center = shiraz::map_pointer({270, 343.5}, fractionalViewport, 675, 859);
    assert(edge && edge->x == 0 && edge->y == 0 && center && center->x == 337.5 &&
           center->y == 429.5);
    assert(
        !shiraz::map_pointer({0, 0}, shiraz::input_viewport(675, 859, 540, 687, false), 675, 859));
    // Full-screen transition: window points already resized, drawable not yet.
    assert(shiraz::DisplayGeometry::consistent(540, 1076, 1080, 2152));
    assert(shiraz::DisplayGeometry::consistent(800, 600, 1000, 750));
    assert(shiraz::DisplayGeometry::consistent(361, 640, 720, 1280));
    assert(!shiraz::DisplayGeometry::consistent(360, 640, 5120, 1440));
    assert(!shiraz::DisplayGeometry::consistent(1512, 945, 720, 1280));
    assert(!shiraz::DisplayGeometry::consistent(1, 1, 8192, 8192));
    bool invalidScale = false;
    try {
        shiraz::DisplayGeometry::from(1, 1, 8192, 8192);
    } catch (const std::invalid_argument&) {
        invalidScale = true;
    }
    assert(invalidScale);
    auto startup = shiraz::prepare_presentation(32, 48);
    assert(startup.pixelWidth == 32 && startup.pixelHeight == 48 && startup.densityDpi == 160);
    if (hostOnly)
        assert(!std::getenv("SDL_VIDEODRIVER") && !std::getenv("SDL_RENDER_DRIVER"));
    bool nested = false;
    try {
        shiraz::prepare_presentation(32, 48);
    } catch (const std::runtime_error&) {
        nested = true;
    }
    assert(nested);
    shiraz::discard_prepared_presentation();
    startup = shiraz::prepare_presentation(32, 48);
    int displayEvents = 0;
    shiraz::present(shiraz::Surface(startup.pixelWidth, startup.pixelHeight), "prepared display", 1,
                    {}, {}, {}, {}, {}, {}, {}, {}, {},
                    [&](shiraz::Surface& image, const shiraz::DisplayGeometry& geometry) {
                        ++displayEvents;
                        assert(geometry.pixelWidth == 32 && geometry.logicalHeight == 48);
                        image = shiraz::Surface(geometry.pixelWidth, geometry.pixelHeight);
                    });
    assert(displayEvents == 1);
    shiraz::discard_prepared_presentation(); // consumed by present, safe cleanup
    std::string replayName = std::string(std::getenv("TMPDIR") ? std::getenv("TMPDIR") : "/tmp") +
                             "/shiraz-replay-XXXXXX";
    char* replayPath = replayName.data();
    int replayFd = mkstemp(replayPath);
    assert(replayFd >= 0);
    close(replayFd);
    {
        std::ofstream file(replayPath);
        file << "1 down 1 1\n2 up 1 1\n3 resize 4 8\n4 down 3 7\n5 up 3 7\n";
    }
    setenv("SHIRAZ_INPUT_SCRIPT", replayPath, 1);
    std::vector<shiraz::PointerEvent> replayed;
    int replayResizes = 0;
    shiraz::present(
        shiraz::Surface(2, 2, 0xff000000), "replay", 7, {},
        [&](const shiraz::PointerEvent& e) { replayed.push_back(e); }, {}, {},
        [&](shiraz::Surface& surface, int w, int h) {
            surface = shiraz::Surface(w, h, 0xff000000);
            replayResizes++;
        });
    assert(replayed.size() == 4 && replayed[0].action == shiraz::PointerAction::Down &&
           replayed[1].action == shiraz::PointerAction::Up && replayed[2].point.x == 3 &&
           replayed[2].point.y == 7 && replayResizes == 1);
    setenv("SHIRAZ_MOUSE_AS_TOUCH", "1", 1);
    assert(shiraz::presentation_has_touchscreen());
    replayed.clear();
    shiraz::present(
        shiraz::Surface(2, 2, 0xff000000), "virtual touch", 7, {},
        [&](const shiraz::PointerEvent& e) { replayed.push_back(e); }, {}, {},
        [&](shiraz::Surface& surface, int w, int h) {
            surface = shiraz::Surface(w, h, 0xff000000);
        });
    assert(replayed.size() == 4 && replayed.front().source == shiraz::touch_source &&
           replayed.back().source == shiraz::touch_source && replayed.back().point.x == 3 &&
           replayed.back().point.y == 7);
    unsetenv("SHIRAZ_MOUSE_AS_TOUCH");
    for (const char* bad : {"1 down 1 1\n0 up 1 1\n", "0 unknown 0 0\n", "0 resize 8192 8192\n",
                            "0 down 1 1 trailing\n"}) {
        {
            std::ofstream file(replayPath);
            file << bad;
        }
        bool failed = false;
        try {
            shiraz::present(shiraz::Surface(2, 2, 0), "bad replay", 1);
        } catch (const std::invalid_argument&) {
            failed = true;
        }
        assert(failed);
    }
    unsetenv("SHIRAZ_INPUT_SCRIPT");
    unlink(replayPath);
    assert(shiraz::presentation_refresh_rate() == 60.0f);
    shiraz::Surface image(2, 2, 0xff123456);
    bool rejected = false;
    try {
        shiraz::present(image, "invalid frames", 0);
    } catch (const std::invalid_argument&) {
        rejected = true;
    }
    assert(rejected);
    shiraz::present(image, "bounded frame", 1);
    shiraz::present(image, "screen awake", 1, [&](shiraz::Surface&) {
        assert(shiraz::presentation_refresh_rate() > 0);
        shiraz::request_screen_awake(true);
        assert(!SDL_IsScreenSaverEnabled());
        shiraz::request_screen_awake(false);
        assert(SDL_IsScreenSaverEnabled());
        shiraz::request_screen_awake(true);
        return true;
    });
    shiraz::present(image, "screen awake reset", 1, [&](shiraz::Surface&) {
        assert(SDL_IsScreenSaverEnabled());
        return true;
    });
    // Desktop text delivery stays enabled when an Android app hides its soft IME.
    int textTicks = 0;
    std::vector<std::string> committedText;
    std::vector<std::string> preedits;
    std::vector<int> preeditStarts;
    shiraz::present(
        image, "host text requests", 4,
        [&](shiraz::Surface&) {
            assert(SDL_IsTextInputActive());
            if (textTicks == 0) {
                SDL_Event edit{};
                edit.type = SDL_TEXTEDITING;
                std::strncpy(edit.edit.text, "nihon", sizeof(edit.edit.text) - 1);
                edit.edit.start = 2;
                edit.edit.length = 3;
                assert(shiraz::push_text_event(edit));
            } else if (textTicks == 1) {
                SDL_Event editExt{};
                editExt.type = SDL_TEXTEDITING_EXT;
                editExt.editExt.text = SDL_strdup("kanji");
                editExt.editExt.start = 0;
                editExt.editExt.length = 5;
                assert(shiraz::push_text_event(editExt));
                assert(editExt.editExt.text == nullptr);
                auto input = shiraz::live_event("text \"café\"", 0);
                assert(shiraz::push_text_event(input));
            } else if (textTicks == 2) {
                SDL_Event cancel{};
                cancel.type = SDL_TEXTEDITING;
                cancel.edit.text[0] = '\0';
                cancel.edit.start = 0;
                cancel.edit.length = 0;
                assert(shiraz::push_text_event(cancel));
            }
            shiraz::request_text_input((++textTicks % 2) == 0);
            return true;
        },
        {}, {}, [&](const std::string& value, int64_t) { committedText.push_back(value); }, {}, {},
        {}, {}, {}, {},
        [&](const std::string& composing, int start, int, int64_t) {
            preedits.push_back(composing);
            preeditStarts.push_back(start);
        });
    assert(committedText == std::vector<std::string>{"café"});
    assert(preedits.size() == 3 && preedits[0] == "nihon" && preedits[1] == "kanji" &&
           preedits[2].empty());
    assert(preeditStarts.size() == 3 && preeditStarts[0] == 2 && preeditStarts[1] == 0 &&
           preeditStarts[2] == 0);
    // Clipboard round-trip through SDL host clipboard.
    shiraz::present(image, "clipboard", 1, [&](shiraz::Surface&) {
        assert(shiraz::set_clipboard_text("shiraz-clip-test"));
        bool available = false;
        assert(shiraz::get_clipboard_text(available) == "shiraz-clip-test");
        assert(available);
        return true;
    });
    int ticks = 0;
    shiraz::present(image, "dispatched frames", -1, [&](shiraz::Surface& frame) {
        frame.pixels[0] = 0xffabcdef;
        return ++ticks < 3;
    });
    assert(ticks == 3);
    bool nestedRejected = false;
    shiraz::present(image, "nested callback", 1, [&](shiraz::Surface&) {
        try {
            shiraz::present(image, "nested window", 1);
        } catch (const std::runtime_error&) {
            nestedRejected = true;
        }
        return true;
    });
    assert(nestedRejected);
    int closeTicks = 0;
    std::vector<shiraz::PointerAction> pointerActions;
    shiraz::present(
        image, "pointer window close", -1,
        [&](shiraz::Surface&) {
            if (++closeTicks == 1) {
                SDL_Event down{};
                down.type = SDL_MOUSEBUTTONDOWN;
                down.button.button = SDL_BUTTON_LEFT;
                assert(SDL_PushEvent(&down) == 1);
                SDL_Event close{};
                close.type = SDL_WINDOWEVENT;
                close.window.event = SDL_WINDOWEVENT_CLOSE;
                assert(SDL_PushEvent(&close) == 1);
            }
            return closeTicks < 3;
        },
        [&](const shiraz::PointerEvent& event) { pointerActions.push_back(event.action); });
    assert(closeTicks == 1 && pointerActions.size() == 2 &&
           pointerActions[0] == shiraz::PointerAction::Down &&
           pointerActions[1] == shiraz::PointerAction::Cancel);
    int resizeTicks = 0, resizeCount = 0;
    std::vector<shiraz::PointerEvent> resizedInput;
    shiraz::present(
        shiraz::Surface(16, 32), "resize", 5,
        [&](shiraz::Surface& frame) {
            ++resizeTicks;
            if (resizeTicks == 1 || resizeTicks == 3) {
                SDL_Window* window = nullptr;
                for (Uint32 id = 1; id <= 64 && !window; ++id)
                    window = SDL_GetWindowFromID(id);
                assert(window);
                if (resizeTicks == 1) {
                    SDL_Event down{};
                    down.type = SDL_MOUSEBUTTONDOWN;
                    down.button.button = SDL_BUTTON_LEFT;
                    down.button.x = 16;
                    down.button.y = 8;
                    assert(SDL_PushEvent(&down) == 1);
                }
                SDL_SetWindowSize(window, resizeTicks == 1 ? 32 : 16, resizeTicks == 1 ? 16 : 32);
                SDL_Event down{};
                down.type = SDL_MOUSEBUTTONDOWN;
                down.button.button = SDL_BUTTON_LEFT;
                down.button.x = resizeTicks == 1 ? 31 : 15;
                down.button.y = resizeTicks == 1 ? 15 : 31;
                assert(SDL_PushEvent(&down) == 1);
                down.type = SDL_MOUSEBUTTONUP;
                assert(SDL_PushEvent(&down) == 1);
            }
            if (resizeTicks == 2)
                assert(frame.width == 32 && frame.height == 16 && frame.pixels.size() == 512);
            if (resizeTicks == 4)
                assert(frame.width == 16 && frame.height == 32 && frame.pixels.size() == 512);
            return true;
        },
        [&](const shiraz::PointerEvent& event) { resizedInput.push_back(event); }, {}, {},
        [&](shiraz::Surface& frame, int width, int height) {
            ++resizeCount;
            frame = shiraz::Surface(width, height, 0xffabcdef);
        });
    assert(resizeCount == 2 && resizedInput.size() == 6);
    assert(resizedInput[1].action == shiraz::PointerAction::Cancel);
    assert(resizedInput[2].point.x == 31 && resizedInput[2].point.y == 15);
    assert(resizedInput[4].point.x == 15 && resizedInput[4].point.y == 31);
    // Queued drag sizes must cause one recreation, while a following click
    // must be delivered against the final geometry (not a discarded size).
    int burstTicks = 0, burstResizes = 0;
    std::vector<shiraz::PointerEvent> burstInput;
    shiraz::present(
        shiraz::Surface(16, 32), "resize burst", 3,
        [&](shiraz::Surface& frame) {
            if (++burstTicks == 1) {
                shiraz::request_window_size(40, 20);
                for (int w = 20; w <= 40; w++) {
                    SDL_Event e{};
                    e.type = SDL_WINDOWEVENT;
                    e.window.event = SDL_WINDOWEVENT_SIZE_CHANGED;
                    e.window.data1 = w;
                    e.window.data2 = 20;
                    assert(SDL_PushEvent(&e) == 1);
                    e.window.event = SDL_WINDOWEVENT_EXPOSED;
                    assert(SDL_PushEvent(&e) == 1);
                }
                SDL_Event e{};
                e.type = SDL_MOUSEBUTTONDOWN;
                e.button.button = SDL_BUTTON_LEFT;
                e.button.x = 39;
                e.button.y = 19;
                assert(SDL_PushEvent(&e) == 1);
                e.type = SDL_MOUSEBUTTONUP;
                assert(SDL_PushEvent(&e) == 1);
            } else
                assert(frame.width == 40 && frame.height == 20);
            return true;
        },
        [&](const shiraz::PointerEvent& e) { burstInput.push_back(e); }, {}, {},
        [&](shiraz::Surface& frame, int w, int h) {
            ++burstResizes;
            frame = shiraz::Surface(w, h);
        });
    assert(burstResizes == 1 && burstInput.size() == 2 && burstInput[0].point.x == 39 &&
           burstInput[0].point.y == 19);
    // Stale sizes separated by an ordering barrier must be ignored without
    // reconfiguring the desktop window back to their old sizes.
    int staleTicks = 0, staleResizes = 0;
    shiraz::present(
        shiraz::Surface(16, 32), "stale resize", 4,
        [&](shiraz::Surface& frame) {
            if (++staleTicks == 1) {
                shiraz::request_window_size(40, 20);
                SDL_FlushEvent(SDL_WINDOWEVENT);
                SDL_Event e{};
                e.type = SDL_WINDOWEVENT;
                e.window.event = SDL_WINDOWEVENT_SIZE_CHANGED;
                e.window.data1 = 20;
                e.window.data2 = 20;
                assert(SDL_PushEvent(&e) == 1);
                SDL_Event barrier{};
                barrier.type = SDL_USEREVENT;
                assert(SDL_PushEvent(&barrier) == 1);
                e.window.data1 = 40;
                assert(SDL_PushEvent(&e) == 1);
            } else
                assert(frame.width == 40 && frame.height == 20);
            return true;
        },
        {}, {}, {},
        [&](shiraz::Surface& frame, int w, int h) {
            SDL_Window* window = nullptr;
            for (Uint32 id = 1; id <= 128 && !window; ++id)
                window = SDL_GetWindowFromID(id);
            assert(window);
            int actualW, actualH;
            SDL_GetWindowSize(window, &actualW, &actualH);
            assert(actualW == 40 && actualH == 20);
            ++staleResizes;
            frame = shiraz::Surface(w, h);
        });
    assert(staleResizes == 1);
    bool propagated = false;
    try {
        shiraz::present(image, "callback failure", 1,
                        [](shiraz::Surface&) -> bool { throw std::logic_error("frame failure"); });
    } catch (const std::logic_error&) {
        propagated = true;
    }
    assert(propagated);
    shiraz::present(image, "after callback failure", 1);
    // Inspect actual presented pixels as well as upload counts: unchanged ticks
    // retain the texture, changed pixels upload, and geometry forces replacement.
    setenv("SHIRAZ_TRACE_PRESENT", "1", 1);
    std::ostringstream trace;
    auto* previous = std::cerr.rdbuf(trace.rdbuf());
    uint64_t revision = 0;
    int revisionTicks = 0;
    shiraz::present(
        image, "revision uploads", 5,
        [&](shiraz::Surface& frame) {
            ++revisionTicks;
            SDL_Window* window = nullptr;
            for (Uint32 id = 1; id <= 256 && !window; ++id)
                window = SDL_GetWindowFromID(id);
            assert(window);
            if (revisionTicks == 3 || revisionTicks == 5) {
                SDL_Rect rect{0, 0, 1, 1};
                uint32_t pixel = 0;
                assert(SDL_RenderReadPixels(SDL_GetRenderer(window), &rect,
                                            SDL_PIXELFORMAT_ARGB8888, &pixel, 4) == 0);
                assert(pixel == (revisionTicks == 3 ? 0xffff0000u : 0xff00ff00u));
            }
            if (revisionTicks == 2) {
                frame.pixels.assign(frame.pixels.size(), 0xffff0000);
                ++revision;
            }
            if (revisionTicks == 3)
                shiraz::request_window_size(4, 2);
            return true;
        },
        {}, {}, {},
        [&](shiraz::Surface& frame, int w, int h) { frame = shiraz::Surface(w, h, 0xff00ff00); },
        {}, {}, {}, [&]() { return revision; });
    std::cerr.rdbuf(previous);
    assert(trace.str().find("SHIRAZ_TEXTURE_UPLOAD uploads=3 unchanged=4") != std::string::npos);
    trace.str("");
    previous = std::cerr.rdbuf(trace.rdbuf());
    shiraz::present(image, "untracked uploads", 3, [](shiraz::Surface& frame) {
        frame.pixels[0] ^= 0x00ffffff;
        return true;
    });
    std::cerr.rdbuf(previous);
    unsetenv("SHIRAZ_TRACE_PRESENT");
    assert(trace.str().find("SHIRAZ_TEXTURE_UPLOAD uploads=4 unchanged=0") != std::string::npos);
#if defined(__linux__)
    // Invalid SHIRAZ_PRESENT_FB must log fallback cleanly and still write SHIRAZ_PRESENT_SNAPSHOT.
    {
        std::string snapName = std::string(std::getenv("TMPDIR") ? std::getenv("TMPDIR") : "/tmp") +
                               "/shiraz-fb-fallback-XXXXXX.ppm";
        int snapFd = mkstemps(snapName.data(), 4);
        assert(snapFd >= 0);
        close(snapFd);
        setenv("SHIRAZ_PRESENT_FB", "/dev/nonexistent-shiraz-fb0", 1);
        setenv("SHIRAZ_PRESENT_SNAPSHOT", snapName.c_str(), 1);
        std::ostringstream fbLog;
        auto* prevBuf = std::cerr.rdbuf(fbLog.rdbuf());
        shiraz::present(shiraz::Surface(4, 4, 0xff112233), "fb fallback", 1);
        std::cerr.rdbuf(prevBuf);
        unsetenv("SHIRAZ_PRESENT_FB");
        unsetenv("SHIRAZ_PRESENT_SNAPSHOT");
        assert(fbLog.str().find("SHIRAZ_FB_FALLBACK") != std::string::npos);
        std::ifstream snapIn(snapName, std::ios::binary);
        std::string header;
        std::getline(snapIn, header);
        assert(header == "P6");
        unlink(snapName.c_str());
    }
#endif
    assert(SDL_Init(SDL_INIT_VIDEO | SDL_INIT_EVENTS | SDL_INIT_TIMER) == 0);
    auto timer = SDL_AddTimer(50, close_window, nullptr);
    assert(timer != 0);
    shiraz::present(image, "close event", -1);
    SDL_RemoveTimer(timer);
    assert(sent.load());
    SDL_Quit();
}

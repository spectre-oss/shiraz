// SPDX-License-Identifier: GPL-3.0-only
#if defined(_WIN32)
#define SDL_MAIN_HANDLED
#endif
#include "shiraz/gamepad.hpp"
#include "shiraz/presentation.hpp"
#include <SDL.h>
#include <cassert>
#include <cmath>
#include <iostream>
#include <vector>

namespace {

bool approx(float a, float b, float eps = 1e-3f) {
    return std::fabs(a - b) <= eps;
}

void test_unit_tracker() {
    assert(shiraz::normalize_stick_axis(-32768) == -1.0f);
    assert(shiraz::normalize_stick_axis(0) == 0.0f);
    assert(shiraz::normalize_stick_axis(32767) == 1.0f);
    assert(approx(shiraz::normalize_stick_axis(16384), 16384.0f / 32767.0f, 1e-4f));

    assert(shiraz::normalize_trigger_axis(-500) == 0.0f);
    assert(shiraz::normalize_trigger_axis(0) == 0.0f);
    assert(shiraz::normalize_trigger_axis(32767) == 1.0f);

    assert(shiraz::sdl_button_to_android_keycode(0) == shiraz::keycode_button_a);
    assert(shiraz::sdl_button_to_android_keycode(1) == shiraz::keycode_button_b);
    assert(shiraz::sdl_button_to_android_keycode(2) == shiraz::keycode_button_x);
    assert(shiraz::sdl_button_to_android_keycode(3) == shiraz::keycode_button_y);
    assert(shiraz::sdl_button_to_android_keycode(4) == shiraz::keycode_button_select);
    assert(shiraz::sdl_button_to_android_keycode(5) == shiraz::keycode_button_mode);
    assert(shiraz::sdl_button_to_android_keycode(6) == shiraz::keycode_button_start);
    assert(shiraz::sdl_button_to_android_keycode(7) == shiraz::keycode_button_thumbl);
    assert(shiraz::sdl_button_to_android_keycode(8) == shiraz::keycode_button_thumbr);
    assert(shiraz::sdl_button_to_android_keycode(9) == shiraz::keycode_button_l1);
    assert(shiraz::sdl_button_to_android_keycode(10) == shiraz::keycode_button_r1);
    assert(shiraz::sdl_button_to_android_keycode(11) == shiraz::keycode_dpad_up);
    assert(shiraz::sdl_button_to_android_keycode(12) == shiraz::keycode_dpad_down);
    assert(shiraz::sdl_button_to_android_keycode(13) == shiraz::keycode_dpad_left);
    assert(shiraz::sdl_button_to_android_keycode(14) == shiraz::keycode_dpad_right);
    assert(shiraz::sdl_button_to_android_keycode(99) == 0);

    assert(shiraz::sdl_mouse_button_to_android(1) == shiraz::mouse_button_primary);
    assert(shiraz::sdl_mouse_button_to_android(3) == shiraz::mouse_button_secondary);
    assert(shiraz::sdl_mouse_button_to_android(2) == shiraz::mouse_button_tertiary);
    assert(shiraz::sdl_mouse_button_to_android(4) == shiraz::mouse_button_back);
    assert(shiraz::sdl_mouse_button_to_android(5) == shiraz::mouse_button_forward);
    assert(shiraz::sdl_mouse_button_to_android(42) == 0);

    shiraz::GamepadTracker tracker;
    auto d1 = tracker.attach(10, 0x045e, 0x02ea, true, "Controller One", "desc-1");
    assert(d1 && d1->deviceId == 1 && d1->controllerNumber == 1 && d1->hasRumble);
    assert(!tracker.attach(10, 0x045e, 0x02ea, true, "Dup", "dup"));

    auto d2 = tracker.attach(20, 0x054c, 0x0ce6, false, "Controller Two", "desc-2");
    assert(d2 && d2->deviceId == 2 && d2->controllerNumber == 2 && !d2->hasRumble);

    std::vector<shiraz::GamepadButtonEvent> buttons;
    std::vector<shiraz::GamepadMotionEvent> motions;
    auto onBtn = [&](const shiraz::GamepadButtonEvent& e) { buttons.push_back(e); };
    auto onMot = [&](const shiraz::GamepadMotionEvent& e) { motions.push_back(e); };

    auto rem1 = tracker.detach(10, 100, onBtn, onMot);
    assert(rem1 && !rem1->added && rem1->deviceId == 1);
    auto d3 = tracker.attach(30, 0x20d6, 0x0001, true, "Controller Three", "desc-3");
    assert(d3 && d3->deviceId == 3 && d3->controllerNumber == 1);

    // D-Pad press synthesizes both button and hat axis, with opposing direction cancel.
    tracker.button(30, 14, true, 200, onBtn, onMot); // DPAD_RIGHT
    tracker.button(30, 14, true, 205, onBtn, onMot); // Duplicate press ignored
    tracker.button(30, 13, true, 210, onBtn, onMot); // DPAD_LEFT
    assert(buttons.size() == 2);
    assert(buttons[0].source == (shiraz::gamepad_source | shiraz::dpad_source));
    assert(buttons[0].keyCode == shiraz::keycode_dpad_right);
    assert(motions.size() == 2);
    assert(motions[0].hatX == 1.0f && motions[1].hatX == 0.0f);

    // Trigger hysteresis: press >= 0.5, stay pressed >= 0.35, release < 0.35.
    buttons.clear();
    motions.clear();
    tracker.axis(30, 4, 16384, 300, onBtn, onMot); // ~0.500 -> L2 down
    assert(buttons.size() == 1 && buttons[0].keyCode == shiraz::keycode_button_l2 &&
           buttons[0].action == 0);
    tracker.axis(30, 4, 13000, 310, onBtn, onMot); // ~0.397 -> still held
    assert(buttons.size() == 1);
    tracker.axis(30, 4, 10000, 320, onBtn, onMot); // ~0.305 -> L2 up
    assert(buttons.size() == 2 && buttons[1].keyCode == shiraz::keycode_button_l2 &&
           buttons[1].action == 1);

    // Hold button A + deflect LEFTX and trigger R2, then cancel_all resets cleanly.
    buttons.clear();
    motions.clear();
    tracker.button(30, 0, true, 400, onBtn, onMot);
    tracker.axis(30, 0, 32767, 410, onBtn, onMot);
    tracker.axis(30, 5, 32767, 420, onBtn, onMot);
    buttons.clear();
    motions.clear();
    tracker.cancel_all(500, onBtn, onMot);
    assert(buttons.size() == 4); // A, DPAD_LEFT, DPAD_RIGHT, R2 all released with FLAG_CANCELED
    for (const auto& ev : buttons) {
        assert(ev.action == 1 && ev.flags == (8 | 32));
    }
    assert(!motions.empty());
    assert(motions.back().leftX == 0.0f && motions.back().rightTrigger == 0.0f &&
           motions.back().hatX == 0.0f && motions.back().hatY == 0.0f);

    // Detach while holding B cancels cleanly too.
    buttons.clear();
    motions.clear();
    tracker.button(20, 1, true, 600, onBtn, onMot);
    tracker.axis(20, 1, -32768, 610, onBtn, onMot);
    buttons.clear();
    motions.clear();
    auto rem2 = tracker.detach(20, 700, onBtn, onMot);
    assert(rem2 && !rem2->added);
    assert(buttons.size() == 1 && buttons[0].keyCode == shiraz::keycode_button_b &&
           buttons[0].action == 1 && buttons[0].flags == (8 | 32));
    assert(motions.size() == 1 && motions[0].leftY == 0.0f);
}

struct RumbleLog {
    int calls = 0;
    uint16_t low = 0;
    uint16_t high = 0;
};

int SDLCALL virtual_rumble(void* userdata, Uint16 low, Uint16 high) {
    auto* log = static_cast<RumbleLog*>(userdata);
    ++log->calls;
    log->low = low;
    log->high = high;
    // sdl2-compat 2.32.74 and 2.32.76 forward the virtual callback's result
    // directly to SDL3 as a bool. Native SDL2 expects a zero success code.
    SDL_version version{};
    SDL_GetVersion(&version);
    const bool forwardsBool =
        version.major == 2 && version.minor == 32 && (version.patch == 74 || version.patch == 76);
    return forwardsBool ? 1 : 0;
}

void test_live_sdl_presentation() {
    shiraz::Surface surface(120, 180);
    std::vector<shiraz::GamepadDeviceInfo> devices;
    std::vector<shiraz::GamepadButtonEvent> gpButtons;
    std::vector<shiraz::GamepadMotionEvent> gpMotions;
    std::vector<shiraz::CapturedPointerEvent> capturedEvents;
    std::vector<shiraz::CapturedPointerEvent> mouseBtnEvents;
    std::vector<bool> captureChanges;
    std::vector<shiraz::PointerEvent> pointerEvents;

    RumbleLog rumbleLog;
    int virtualIndex = -1;
    SDL_Joystick* virtualJoy = nullptr;
    int frame = 0;
    int attachedDeviceId = 0;

    shiraz::GameInputCallbacks gameInput;
    gameInput.gamepadDevice = [&](const shiraz::GamepadDeviceInfo& info) {
        devices.push_back(info);
        if (info.added)
            attachedDeviceId = info.deviceId;
    };
    gameInput.gamepadButton = [&](const shiraz::GamepadButtonEvent& e) { gpButtons.push_back(e); };
    gameInput.gamepadMotion = [&](const shiraz::GamepadMotionEvent& e) { gpMotions.push_back(e); };
    gameInput.capturedPointer = [&](const shiraz::CapturedPointerEvent& e) {
        capturedEvents.push_back(e);
    };
    gameInput.pointerCaptureChanged = [&](bool c) { captureChanges.push_back(c); };
    gameInput.mouseButton = [&](const shiraz::CapturedPointerEvent& e) {
        mouseBtnEvents.push_back(e);
    };

    auto pushRightClick = [&](int x, int y, Uint32 type) {
        SDL_Event ev{};
        ev.type = type;
        ev.button.windowID = 0;
        ev.button.button = SDL_BUTTON_RIGHT;
        ev.button.state = type == SDL_MOUSEBUTTONDOWN ? SDL_PRESSED : SDL_RELEASED;
        ev.button.x = x;
        ev.button.y = y;
        assert(SDL_PushEvent(&ev) == 1);
    };

    shiraz::present(
        surface, "Shiraz Gamepad & Pointer Capture Test", 10,
        [&](shiraz::Surface&) {
            if (frame == 0) {
                assert(devices.empty());
#if SDL_VERSION_ATLEAST(2, 24, 0)
                SDL_VirtualJoystickDesc desc{};
                desc.version = SDL_VIRTUAL_JOYSTICK_DESC_VERSION;
                desc.type = SDL_JOYSTICK_TYPE_GAMECONTROLLER;
                desc.naxes = 6;
                desc.nbuttons = 15;
                desc.nhats = 0;
                desc.vendor_id = 0x1234;
                desc.product_id = 0x5678;
                desc.button_mask = (1u << 15) - 1u;
                desc.axis_mask = (1u << 6) - 1u;
                desc.name = "Shiraz Virtual Pad";
                desc.userdata = &rumbleLog;
                desc.Rumble = virtual_rumble;
                virtualIndex = SDL_JoystickAttachVirtualEx(&desc);
#else
                virtualIndex =
                    SDL_JoystickAttachVirtual(SDL_JOYSTICK_TYPE_GAMECONTROLLER, 6, 15, 0);
#endif
                assert(virtualIndex >= 0);
            } else if (frame == 1) {
                assert(devices.size() == 1);
                assert(devices[0].added && devices[0].deviceId >= 1 &&
                       devices[0].controllerNumber == 1);
#if SDL_VERSION_ATLEAST(2, 24, 0)
                assert(devices[0].vendorId == 0x1234 && devices[0].productId == 0x5678);
                assert(devices[0].name == "Shiraz Virtual Pad");
                assert(devices[0].hasRumble);
#endif
                SDL_JoystickID jid = SDL_JoystickGetDeviceInstanceID(virtualIndex);
                virtualJoy = SDL_JoystickFromInstanceID(jid);
                assert(virtualJoy != nullptr);

                assert(SDL_JoystickSetVirtualButton(virtualJoy, SDL_CONTROLLER_BUTTON_A,
                                                    SDL_PRESSED) == 0);
                assert(SDL_JoystickSetVirtualButton(virtualJoy, SDL_CONTROLLER_BUTTON_DPAD_RIGHT,
                                                    SDL_PRESSED) == 0);
                assert(SDL_JoystickSetVirtualAxis(virtualJoy, SDL_CONTROLLER_AXIS_LEFTX, 16384) ==
                       0);
                assert(SDL_JoystickSetVirtualAxis(virtualJoy, SDL_CONTROLLER_AXIS_RIGHTY, -32768) ==
                       0);
                assert(SDL_JoystickSetVirtualAxis(virtualJoy, SDL_CONTROLLER_AXIS_TRIGGERLEFT,
                                                  32767) == 0);

#if SDL_VERSION_ATLEAST(2, 24, 0)
                assert(shiraz::request_gamepad_rumble(attachedDeviceId, 0x8000, 0xC000, 120));
                assert(rumbleLog.calls == 1 && rumbleLog.low == 0x8000 && rumbleLog.high == 0xC000);
                assert(shiraz::request_gamepad_rumble(attachedDeviceId, 0, 0, 0));
                assert(rumbleLog.calls == 2 && rumbleLog.low == 0 && rumbleLog.high == 0);
#endif
                // Uncaptured right click triggers mouseButton, not PointerEvent.
                pushRightClick(50, 60, SDL_MOUSEBUTTONDOWN);
                pushRightClick(50, 60, SDL_MOUSEBUTTONUP);
            } else if (frame == 2) {
                bool sawA = false, sawDpad = false, sawL2 = false;
                for (const auto& b : gpButtons) {
                    if (b.action == 0 && b.keyCode == shiraz::keycode_button_a &&
                        b.source == shiraz::gamepad_source)
                        sawA = true;
                    if (b.action == 0 && b.keyCode == shiraz::keycode_dpad_right &&
                        b.source == (shiraz::gamepad_source | shiraz::dpad_source))
                        sawDpad = true;
                    if (b.action == 0 && b.keyCode == shiraz::keycode_button_l2 &&
                        b.source == shiraz::gamepad_source)
                        sawL2 = true;
                }
                assert(sawA && sawDpad && sawL2);
                assert(!gpMotions.empty());
                assert(approx(gpMotions.back().leftX, 16384.0f / 32767.0f, 1e-3f));
                assert(gpMotions.back().rightY == -1.0f);
                assert(gpMotions.back().hatX == 1.0f && gpMotions.back().hatY == 0.0f);
                assert(approx(gpMotions.back().leftTrigger, 1.0f, 1e-3f));

                assert(mouseBtnEvents.size() == 2);
                assert(mouseBtnEvents[0].action == 11 &&
                       mouseBtnEvents[0].actionButton == shiraz::mouse_button_secondary &&
                       mouseBtnEvents[0].buttonState == shiraz::mouse_button_secondary);
                assert(mouseBtnEvents[1].action == 12 && mouseBtnEvents[1].buttonState == 0);
                assert(pointerEvents.empty());

                // Trigger L2 release + Dpad release, and request pointer capture for frame 3.
                assert(SDL_JoystickSetVirtualAxis(virtualJoy, SDL_CONTROLLER_AXIS_TRIGGERLEFT,
                                                  -20000) == 0);
                assert(SDL_JoystickSetVirtualButton(virtualJoy, SDL_CONTROLLER_BUTTON_DPAD_RIGHT,
                                                    SDL_RELEASED) == 0);
                shiraz::request_pointer_capture(true);
            } else if (frame == 3) {
                bool sawL2Up = false, sawDpadUp = false;
                for (const auto& b : gpButtons) {
                    if (b.action == 1 && b.keyCode == shiraz::keycode_button_l2)
                        sawL2Up = true;
                    if (b.action == 1 && b.keyCode == shiraz::keycode_dpad_right)
                        sawDpadUp = true;
                }
                assert(sawL2Up && sawDpadUp);
                assert(gpMotions.back().hatX == 0.0f);

                // Pointer capture is now active: inject relative motion, right click, and wheel.
                SDL_Event motion{};
                motion.type = SDL_MOUSEMOTION;
                motion.motion.xrel = 14;
                motion.motion.yrel = -9;
                assert(SDL_PushEvent(&motion) == 1);
                pushRightClick(30, 40, SDL_MOUSEBUTTONDOWN);
                SDL_Event wheel{};
                wheel.type = SDL_MOUSEWHEEL;
                wheel.wheel.x = 0;
                wheel.wheel.y = 2;
#if SDL_VERSION_ATLEAST(2, 0, 18)
                wheel.wheel.preciseY = 2.0f;
#endif
                assert(SDL_PushEvent(&wheel) == 1);
                pushRightClick(30, 40, SDL_MOUSEBUTTONUP);
            } else if (frame == 4) {
                assert(capturedEvents.size() == 6);
                assert(capturedEvents[0].action == 2 && capturedEvents[0].x == 14.0f &&
                       capturedEvents[0].y == -9.0f);
                assert(capturedEvents[1].action == 0 &&
                       capturedEvents[1].buttonState == shiraz::mouse_button_secondary);
                assert(capturedEvents[2].action == 11 &&
                       capturedEvents[2].actionButton == shiraz::mouse_button_secondary);
                assert(capturedEvents[3].action == 8 && capturedEvents[3].scrollY == 2.0f);
                assert(capturedEvents[4].action == 12 &&
                       capturedEvents[4].actionButton == shiraz::mouse_button_secondary);
                assert(capturedEvents[5].action == 1 && capturedEvents[5].buttonState == 0);
                assert(pointerEvents.empty());

                gpButtons.clear();
                // Re-enable pointer capture & lose focus: must cancel held button A and drop
                // capture.
                SDL_Event lost{};
                lost.type = SDL_WINDOWEVENT;
                lost.window.event = SDL_WINDOWEVENT_FOCUS_LOST;
                assert(SDL_PushEvent(&lost) == 1);
            } else if (frame == 5) {
                assert(captureChanges.size() == 1 && captureChanges[0] == false);
                bool sawCancelA = false;
                for (const auto& b : gpButtons) {
                    if (b.action == 1 && b.keyCode == shiraz::keycode_button_a &&
                        b.flags == (8 | 32))
                        sawCancelA = true;
                }
                assert(sawCancelA);
                assert(SDL_JoystickDetachVirtual(virtualIndex) == 0);
            } else if (frame == 6) {
                assert(devices.size() == 2 && !devices[1].added &&
                       devices[1].deviceId == attachedDeviceId);
                return false;
            }
            ++frame;
            return true;
        },
        [&](const shiraz::PointerEvent& pe) { pointerEvents.push_back(pe); }, {}, {}, {}, {}, {},
        {}, {}, {}, {}, gameInput);

    assert(frame == 6);
}

} // namespace

int main() {
    test_unit_tracker();
    test_live_sdl_presentation();
    std::cout << "GAMEPAD_TEST_PASS\n";
    return 0;
}

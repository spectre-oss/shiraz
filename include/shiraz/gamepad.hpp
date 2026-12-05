// SPDX-License-Identifier: GPL-3.0-only
#pragma once
#include <algorithm>
#include <array>
#include <cstdint>
#include <optional>
#include <string>
#include <type_traits>

namespace shiraz {

constexpr int gamepad_source = 0x00000401;
constexpr int dpad_source = 0x00000201;
constexpr int joystick_source = 0x01000010;
constexpr int mouse_relative_source = 0x00020004;
constexpr int gamepad_device_sources = gamepad_source | dpad_source | joystick_source;

constexpr int keycode_dpad_up = 19;
constexpr int keycode_dpad_down = 20;
constexpr int keycode_dpad_left = 21;
constexpr int keycode_dpad_right = 22;
constexpr int keycode_button_a = 96;
constexpr int keycode_button_b = 97;
constexpr int keycode_button_x = 99;
constexpr int keycode_button_y = 100;
constexpr int keycode_button_l1 = 102;
constexpr int keycode_button_r1 = 103;
constexpr int keycode_button_l2 = 104;
constexpr int keycode_button_r2 = 105;
constexpr int keycode_button_thumbl = 106;
constexpr int keycode_button_thumbr = 107;
constexpr int keycode_button_start = 108;
constexpr int keycode_button_select = 109;
constexpr int keycode_button_mode = 110;

constexpr int mouse_button_primary = 1;
constexpr int mouse_button_secondary = 2;
constexpr int mouse_button_tertiary = 4;
constexpr int mouse_button_back = 8;
constexpr int mouse_button_forward = 16;

struct GamepadDeviceInfo {
    int deviceId = 0;
    int controllerNumber = 0;
    int vendorId = 0;
    int productId = 0;
    bool hasRumble = false;
    std::string name;
    std::string descriptor;
    bool added = true;
};

struct GamepadButtonEvent {
    int deviceId = 0;
    int source = gamepad_source;
    int action = 0;
    int keyCode = 0;
    int scanCode = 0;
    int flags = 8;
    int64_t downTime = 0;
    int64_t eventTime = 0;
};

struct GamepadMotionEvent {
    int deviceId = 0;
    int source = joystick_source;
    float leftX = 0.0f;
    float leftY = 0.0f;
    float rightX = 0.0f;
    float rightY = 0.0f;
    float leftTrigger = 0.0f;
    float rightTrigger = 0.0f;
    float hatX = 0.0f;
    float hatY = 0.0f;
    int64_t time = 0;
};

struct CapturedPointerEvent {
    int action = 0;
    float x = 0.0f;
    float y = 0.0f;
    float scrollX = 0.0f;
    float scrollY = 0.0f;
    int buttonState = 0;
    int actionButton = 0;
    int64_t time = 0;
};

/** Normalize a signed 16-bit SDL thumbstick axis to [-1.0f, 1.0f]. */
inline float normalize_stick_axis(int16_t raw) {
    return raw < 0 ? std::max(-1.0f, static_cast<float>(raw) / 32768.0f)
                   : std::min(1.0f, static_cast<float>(raw) / 32767.0f);
}

/** Normalize an SDL trigger axis to [0.0f, 1.0f]. */
inline float normalize_trigger_axis(int16_t raw) {
    return raw <= 0 ? 0.0f : std::min(1.0f, static_cast<float>(raw) / 32767.0f);
}

/** Map SDL_GameControllerButton (0..14) to Android KeyEvent KEYCODE_*, or 0 if unmapped. */
inline int sdl_button_to_android_keycode(int sdlButton) {
    static constexpr std::array<int, 15> table = {
        keycode_button_a,      // 0: SDL_CONTROLLER_BUTTON_A
        keycode_button_b,      // 1: SDL_CONTROLLER_BUTTON_B
        keycode_button_x,      // 2: SDL_CONTROLLER_BUTTON_X
        keycode_button_y,      // 3: SDL_CONTROLLER_BUTTON_Y
        keycode_button_select, // 4: SDL_CONTROLLER_BUTTON_BACK
        keycode_button_mode,   // 5: SDL_CONTROLLER_BUTTON_GUIDE
        keycode_button_start,  // 6: SDL_CONTROLLER_BUTTON_START
        keycode_button_thumbl, // 7: SDL_CONTROLLER_BUTTON_LEFTSTICK
        keycode_button_thumbr, // 8: SDL_CONTROLLER_BUTTON_RIGHTSTICK
        keycode_button_l1,     // 9: SDL_CONTROLLER_BUTTON_LEFTSHOULDER
        keycode_button_r1,     // 10: SDL_CONTROLLER_BUTTON_RIGHTSHOULDER
        keycode_dpad_up,       // 11: SDL_CONTROLLER_BUTTON_DPAD_UP
        keycode_dpad_down,     // 12: SDL_CONTROLLER_BUTTON_DPAD_DOWN
        keycode_dpad_left,     // 13: SDL_CONTROLLER_BUTTON_DPAD_LEFT
        keycode_dpad_right,    // 14: SDL_CONTROLLER_BUTTON_DPAD_RIGHT
    };
    if (sdlButton < 0 || sdlButton >= static_cast<int>(table.size()))
        return 0;
    return table[static_cast<size_t>(sdlButton)];
}

/** Returns true for SDL_GameControllerButton D-Pad buttons (11..14). */
inline bool sdl_button_is_dpad(int sdlButton) {
    return sdlButton >= 11 && sdlButton <= 14;
}

/** Map SDL mouse button IDs (1..5) to Android MotionEvent.BUTTON_* masks. */
inline int sdl_mouse_button_to_android(int sdlButton) {
    switch (sdlButton) {
    case 1:
        return mouse_button_primary;
    case 3:
        return mouse_button_secondary;
    case 2:
        return mouse_button_tertiary;
    case 4:
        return mouse_button_back;
    case 5:
        return mouse_button_forward;
    default:
        return 0;
    }
}

/** Tracks attached SDL game controllers, button states, D-pad hats, and analog trigger keys. */
class GamepadTracker {
  public:
    static constexpr size_t max_controllers = 16;

    std::optional<GamepadDeviceInfo> attach(int32_t instanceId, int vendorId, int productId,
                                            bool hasRumble, const std::string& name,
                                            const std::string& descriptor) {
        if (find_slot(instanceId) >= 0)
            return std::nullopt;
        int freeIndex = -1;
        for (size_t i = 0; i < slots_.size(); ++i) {
            if (!slots_[i].active) {
                freeIndex = static_cast<int>(i);
                break;
            }
        }
        if (freeIndex < 0)
            return std::nullopt;

        int controllerNum = 1;
        while (controller_number_in_use(controllerNum))
            ++controllerNum;

        Slot& slot = slots_[static_cast<size_t>(freeIndex)];
        slot = {};
        slot.active = true;
        slot.instanceId = instanceId;
        slot.info.deviceId = nextDeviceId_++;
        slot.info.controllerNumber = controllerNum;
        slot.info.vendorId = vendorId;
        slot.info.productId = productId;
        slot.info.hasRumble = hasRumble;
        slot.info.name = name.empty() ? "SDL Gamepad" : name;
        slot.info.descriptor =
            descriptor.empty() ? ("sdl-gamepad-" + std::to_string(slot.info.deviceId)) : descriptor;
        slot.info.added = true;
        slot.motion.deviceId = slot.info.deviceId;
        slot.motion.source = joystick_source;
        return slot.info;
    }

    template <typename OnButton, typename OnMotion>
    std::optional<GamepadDeviceInfo> detach(int32_t instanceId, int64_t time, OnButton&& onButton,
                                            OnMotion&& onMotion) {
        int idx = find_slot(instanceId);
        if (idx < 0)
            return std::nullopt;
        Slot& slot = slots_[static_cast<size_t>(idx)];
        cancel_slot(slot, time, onButton, onMotion);
        GamepadDeviceInfo removed = slot.info;
        removed.added = false;
        slot = {};
        return removed;
    }

    template <typename OnButton, typename OnMotion>
    void button(int32_t instanceId, int sdlButton, bool pressed, int64_t time, OnButton&& onButton,
                OnMotion&& onMotion) {
        int idx = find_slot(instanceId);
        if (idx < 0)
            return;
        int keyCode = sdl_button_to_android_keycode(sdlButton);
        if (keyCode == 0 || sdlButton < 0 || sdlButton >= 15)
            return;

        Slot& slot = slots_[static_cast<size_t>(idx)];
        auto& btn = slot.buttons[static_cast<size_t>(sdlButton)];
        if (btn.pressed == pressed)
            return;

        btn.pressed = pressed;
        if (pressed)
            btn.downTime = time;

        const bool isDpad = sdl_button_is_dpad(sdlButton);
        const int source = isDpad ? (gamepad_source | dpad_source) : gamepad_source;
        invoke_callback(onButton,
                        GamepadButtonEvent{slot.info.deviceId, source, pressed ? 0 : 1, keyCode,
                                           sdlButton, 8 /*FLAG_FROM_SYSTEM*/, btn.downTime, time});
        if (isDpad) {
            const float newHatX =
                (slot.buttons[14].pressed ? 1.0f : 0.0f) - (slot.buttons[13].pressed ? 1.0f : 0.0f);
            const float newHatY =
                (slot.buttons[12].pressed ? 1.0f : 0.0f) - (slot.buttons[11].pressed ? 1.0f : 0.0f);
            if (newHatX != slot.motion.hatX || newHatY != slot.motion.hatY) {
                slot.motion.hatX = newHatX;
                slot.motion.hatY = newHatY;
                slot.motion.time = time;
                invoke_callback(onMotion, slot.motion);
            }
        }
    }

    template <typename OnButton, typename OnMotion>
    void axis(int32_t instanceId, int sdlAxis, int16_t rawValue, int64_t time, OnButton&& onButton,
              OnMotion&& onMotion) {
        int idx = find_slot(instanceId);
        if (idx < 0)
            return;
        Slot& slot = slots_[static_cast<size_t>(idx)];
        slot.motion.deviceId = slot.info.deviceId;
        slot.motion.source = joystick_source;

        float* target = nullptr;
        float val = 0.0f;
        switch (sdlAxis) {
        case 0: // SDL_CONTROLLER_AXIS_LEFTX
            target = &slot.motion.leftX;
            val = normalize_stick_axis(rawValue);
            break;
        case 1: // SDL_CONTROLLER_AXIS_LEFTY
            target = &slot.motion.leftY;
            val = normalize_stick_axis(rawValue);
            break;
        case 2: // SDL_CONTROLLER_AXIS_RIGHTX
            target = &slot.motion.rightX;
            val = normalize_stick_axis(rawValue);
            break;
        case 3: // SDL_CONTROLLER_AXIS_RIGHTY
            target = &slot.motion.rightY;
            val = normalize_stick_axis(rawValue);
            break;
        case 4: // SDL_CONTROLLER_AXIS_TRIGGERLEFT
            target = &slot.motion.leftTrigger;
            val = normalize_trigger_axis(rawValue);
            break;
        case 5: // SDL_CONTROLLER_AXIS_TRIGGERRIGHT
            target = &slot.motion.rightTrigger;
            val = normalize_trigger_axis(rawValue);
            break;
        default:
            return;
        }

        if (*target == val)
            return;
        *target = val;
        slot.motion.time = time;
        invoke_callback(onMotion, slot.motion);

        if (sdlAxis == 4) {
            update_trigger_key(slot, 0, keycode_button_l2, val, time, onButton);
        } else if (sdlAxis == 5) {
            update_trigger_key(slot, 1, keycode_button_r2, val, time, onButton);
        }
    }

    template <typename OnButton, typename OnMotion>
    void cancel_all(int64_t time, OnButton&& onButton, OnMotion&& onMotion) {
        for (auto& slot : slots_) {
            if (slot.active)
                cancel_slot(slot, time, onButton, onMotion);
        }
    }

    int device_id_for(int32_t instanceId) const {
        int idx = find_slot(instanceId);
        return idx >= 0 ? slots_[static_cast<size_t>(idx)].info.deviceId : 0;
    }

  private:
    struct ButtonState {
        bool pressed = false;
        int64_t downTime = 0;
    };

    struct Slot {
        bool active = false;
        int32_t instanceId = -1;
        GamepadDeviceInfo info;
        GamepadMotionEvent motion;
        std::array<ButtonState, 15> buttons{};
        std::array<ButtonState, 2> triggers{}; // 0 = L2, 1 = R2
    };

    std::array<Slot, max_controllers> slots_{};
    int nextDeviceId_ = 1;

    int find_slot(int32_t instanceId) const {
        for (size_t i = 0; i < slots_.size(); ++i) {
            if (slots_[i].active && slots_[i].instanceId == instanceId)
                return static_cast<int>(i);
        }
        return -1;
    }

    bool controller_number_in_use(int number) const {
        for (const auto& slot : slots_) {
            if (slot.active && slot.info.controllerNumber == number)
                return true;
        }
        return false;
    }

    template <typename F, typename Arg> static void invoke_callback(F&& fn, const Arg& arg) {
        if constexpr (std::is_same_v<std::decay_t<F>, std::nullptr_t>) {
            (void)arg;
        } else if constexpr (std::is_convertible_v<F, bool>) {
            if (fn)
                fn(arg);
        } else {
            fn(arg);
        }
    }

    template <typename OnButton>
    void update_trigger_key(Slot& slot, size_t idx, int keyCode, float value, int64_t time,
                            OnButton&& onButton) {
        auto& st = slot.triggers[idx];
        if (!st.pressed && value >= 0.5f) {
            st.pressed = true;
            st.downTime = time;
            invoke_callback(onButton,
                            GamepadButtonEvent{slot.info.deviceId, gamepad_source, 0, keyCode, 0,
                                               8 /*FLAG_FROM_SYSTEM*/, st.downTime, time});
        } else if (st.pressed && value < 0.35f) {
            st.pressed = false;
            invoke_callback(onButton,
                            GamepadButtonEvent{slot.info.deviceId, gamepad_source, 1, keyCode, 0,
                                               8 /*FLAG_FROM_SYSTEM*/, st.downTime, time});
        }
    }

    template <typename OnButton, typename OnMotion>
    void cancel_slot(Slot& slot, int64_t time, OnButton&& onButton, OnMotion&& onMotion) {
        for (size_t b = 0; b < slot.buttons.size(); ++b) {
            if (!slot.buttons[b].pressed)
                continue;
            slot.buttons[b].pressed = false;
            const bool isDpad = sdl_button_is_dpad(static_cast<int>(b));
            const int source = isDpad ? (gamepad_source | dpad_source) : gamepad_source;
            invoke_callback(onButton, GamepadButtonEvent{
                                          slot.info.deviceId, source, 1,
                                          sdl_button_to_android_keycode(static_cast<int>(b)),
                                          static_cast<int>(b), 8 | 32 /*FLAG_FROM_SYSTEM|CANCELED*/,
                                          slot.buttons[b].downTime, time});
        }
        for (size_t t = 0; t < slot.triggers.size(); ++t) {
            if (!slot.triggers[t].pressed)
                continue;
            slot.triggers[t].pressed = false;
            invoke_callback(onButton,
                            GamepadButtonEvent{slot.info.deviceId, gamepad_source, 1,
                                               t == 0 ? keycode_button_l2 : keycode_button_r2, 0,
                                               8 | 32, slot.triggers[t].downTime, time});
        }
        GamepadMotionEvent& m = slot.motion;
        if (m.leftX != 0.0f || m.leftY != 0.0f || m.rightX != 0.0f || m.rightY != 0.0f ||
            m.leftTrigger != 0.0f || m.rightTrigger != 0.0f || m.hatX != 0.0f || m.hatY != 0.0f) {
            m.deviceId = slot.info.deviceId;
            m.source = joystick_source;
            m.leftX = 0.0f;
            m.leftY = 0.0f;
            m.rightX = 0.0f;
            m.rightY = 0.0f;
            m.leftTrigger = 0.0f;
            m.rightTrigger = 0.0f;
            m.hatX = 0.0f;
            m.hatY = 0.0f;
            m.time = time;
            invoke_callback(onMotion, m);
        }
    }
};

} // namespace shiraz

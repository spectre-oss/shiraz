// SPDX-License-Identifier: GPL-3.0-only
import android.app.Activity;
import android.content.ContextWrapper;
import android.hardware.input.InputManager;
import android.os.Handler;
import android.os.Looper;
import android.os.VibrationEffect;
import android.os.Vibrator;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.widget.FrameLayout;

public final class GameInputSmoke {
    private static void check(boolean cond, String msg) {
        if (!cond) throw new AssertionError(msg);
    }

    public static void main(String[] args) {
        Looper.prepareMainLooper();

        // 1. MotionEvent extended joystick & relative mouse axes + PointerCoords copy/clear
        MotionEvent joy = MotionEvent.shirazJoystick(
                1000L, 1, -0.75f, 0.5f, 0.25f, -0.5f, 0.6f, 0.8f, -1.0f, 1.0f);
        check(joy.getSource() == InputDevice.SOURCE_JOYSTICK, "joystick source");
        check(joy.getDeviceId() == 1, "joystick device id");
        check(joy.getAxisValue(MotionEvent.AXIS_X) == -0.75f, "axis X");
        check(joy.getAxisValue(MotionEvent.AXIS_Y) == 0.5f, "axis Y");
        check(joy.getAxisValue(MotionEvent.AXIS_Z) == 0.25f, "axis Z");
        check(joy.getAxisValue(MotionEvent.AXIS_RZ) == -0.5f, "axis RZ");
        check(joy.getAxisValue(MotionEvent.AXIS_LTRIGGER) == 0.6f, "axis LTRIGGER");
        check(joy.getAxisValue(MotionEvent.AXIS_BRAKE) == 0.6f, "axis BRAKE");
        check(joy.getAxisValue(MotionEvent.AXIS_RTRIGGER) == 0.8f, "axis RTRIGGER");
        check(joy.getAxisValue(MotionEvent.AXIS_GAS) == 0.8f, "axis GAS");
        check(joy.getAxisValue(MotionEvent.AXIS_HAT_X) == -1.0f, "axis HAT_X");
        check(joy.getAxisValue(MotionEvent.AXIS_HAT_Y) == 1.0f, "axis HAT_Y");

        MotionEvent joyCopy = MotionEvent.obtain(joy);
        check(joyCopy.getAxisValue(MotionEvent.AXIS_Z) == 0.25f, "copied Z");
        check(joyCopy.getAxisValue(MotionEvent.AXIS_HAT_X) == -1.0f, "copied HAT_X");
        MotionEvent.PointerCoords pc = new MotionEvent.PointerCoords();
        joyCopy.getPointerCoords(0, pc);
        check(pc.getAxisValue(MotionEvent.AXIS_RZ) == -0.5f, "PointerCoords RZ");
        pc.setAxisValue(MotionEvent.AXIS_GENERIC_1, 0.42f);
        check(pc.getAxisValue(MotionEvent.AXIS_GENERIC_1) == 0.42f, "PointerCoords GENERIC_1");
        pc.clear();
        check(pc.getAxisValue(MotionEvent.AXIS_GENERIC_1) == 0f, "PointerCoords cleared");
        joyCopy.recycle();

        MotionEvent rel = MotionEvent.shirazCapturedPointer(
                2000L, 2010L, MotionEvent.ACTION_MOVE, 14.0f, -9.0f, 0.0f, 0.0f,
                MotionEvent.BUTTON_SECONDARY, 0);
        check(rel.getSource() == InputDevice.SOURCE_MOUSE_RELATIVE, "relative mouse source");
        check(rel.getAxisValue(MotionEvent.AXIS_RELATIVE_X) == 14.0f, "relative X");
        check(rel.getAxisValue(MotionEvent.AXIS_RELATIVE_Y) == -9.0f, "relative Y");
        check(rel.getButtonState() == MotionEvent.BUTTON_SECONDARY, "secondary button state");

        // 2. Dynamic InputDevice registry + InputDevice(0) preservation + controller rumble
        final int[] rumbleState = new int[4]; // calls, low, high, dur
        InputDevice.shirazClearDynamicDevices();
        InputDevice gamepad = InputDevice.shirazRegisterGamepad(
                1, 1, 0x045e, 0x02ea, true, "Test Gamepad", "guid-1",
                new InputDevice.ShirazRumbleSink() {
                    @Override public boolean rumble(int deviceId, int lowFreq, int highFreq, int durationMs) {
                        rumbleState[0]++;
                        rumbleState[1] = lowFreq;
                        rumbleState[2] = highFreq;
                        rumbleState[3] = durationMs;
                        return true;
                    }
                });
        check(gamepad != null && gamepad.getId() == 1, "gamepad registered");
        int[] ids = InputDevice.getDeviceIds();
        check(ids.length == 2 && ids[0] == 0 && ids[1] == 1, "device IDs {0, 1}");
        check(InputDevice.getDevice(0).getMotionRange(MotionEvent.AXIS_PRESSURE, InputDevice.SOURCE_TOUCHSCREEN) != null,
                "host device preserved");
        check(InputDevice.getDevice(0).getMotionRange(MotionEvent.AXIS_VSCROLL, InputDevice.SOURCE_MOUSE) == null,
                "host mouse range invariant preserved");
        check(gamepad.supportsSource(InputDevice.SOURCE_GAMEPAD), "gamepad source");
        check(gamepad.supportsSource(InputDevice.SOURCE_JOYSTICK), "joystick source");
        check(gamepad.supportsSource(InputDevice.SOURCE_DPAD), "dpad source");
        check(gamepad.getMotionRange(MotionEvent.AXIS_X, InputDevice.SOURCE_JOYSTICK) != null, "joy X range");
        check(gamepad.getMotionRange(MotionEvent.AXIS_HAT_Y, InputDevice.SOURCE_JOYSTICK) != null, "joy HAT_Y range");
        boolean[] hasKeys = gamepad.hasKeys(
                KeyEvent.KEYCODE_BUTTON_A, KeyEvent.KEYCODE_DPAD_UP, KeyEvent.KEYCODE_VOLUME_UP);
        check(hasKeys[0] && hasKeys[1] && !hasKeys[2], "gamepad hasKeys");

        Vibrator vib = gamepad.getVibrator();
        check(vib.hasVibrator() && vib.hasAmplitudeControl(), "gamepad vibrator present");
        check(gamepad.getVibratorManager().getVibratorIds().length == 1, "vibrator manager id");
        vib.vibrate(VibrationEffect.createOneShot(150L, 255));
        check(rumbleState[0] == 1 && rumbleState[1] == 65535 && rumbleState[3] == 150, "one-shot rumble");
        vib.cancel();
        check(rumbleState[0] == 2 && rumbleState[1] == 0 && rumbleState[3] == 0, "rumble cancel");

        // 3. InputManager listener notifications via Handler
        final int[] listenerEvents = new int[2]; // addedId, removedId
        InputManager im = InputManager.getInstance();
        InputManager.InputDeviceListener devListener = new InputManager.InputDeviceListener() {
            @Override public void onInputDeviceAdded(int deviceId) { listenerEvents[0] = deviceId; }
            @Override public void onInputDeviceRemoved(int deviceId) { listenerEvents[1] = deviceId; }
            @Override public void onInputDeviceChanged(int deviceId) {}
        };
        im.registerInputDeviceListener(devListener, new Handler(Looper.myLooper()));
        im.shirazNotifyDeviceAdded(1);
        InputDevice.shirazUnregisterDevice(1);
        im.shirazNotifyDeviceRemoved(1);
        Looper.myLooper().shirazDispatchDue(16);
        check(listenerEvents[0] == 1 && listenerEvents[1] == 1, "InputDeviceListener notified");
        im.unregisterInputDeviceListener(devListener);

        // 4. ViewGroup generic motion dispatch: focused joystick uncorrupted vs mouse hit-test offset
        ContextWrapper ctx = new ContextWrapper(null);
        FrameLayout root = new FrameLayout(ctx);
        final float[] joyCoords = new float[2];
        final float[] mouseCoords = new float[2];
        View child = new View(ctx) {
            @Override public boolean onGenericMotionEvent(MotionEvent e) {
                if ((e.getSource() & InputDevice.SOURCE_CLASS_POINTER) == 0) {
                    joyCoords[0] = e.getX();
                    joyCoords[1] = e.getY();
                    return true;
                }
                mouseCoords[0] = e.getX();
                mouseCoords[1] = e.getY();
                return true;
            }
        };
        child.setFocusable(true);
        root.addView(child, new FrameLayout.LayoutParams(60, 60));
        root.layout(0, 0, 200, 200);
        child.layout(50, 40, 110, 100);
        root.shirazAttachTree(android.view.ViewTreeObserver.shirazCreateWindowObserver());
        root.shirazSetWindowFocus(true);
        check(child.requestFocus(), "child focused");

        check(root.dispatchGenericMotionEvent(joy), "joystick generic motion delivered");
        check(joyCoords[0] == -0.75f && joyCoords[1] == 0.5f,
                "joystick coordinates must not be offset by child bounds");

        MotionEvent hover = MotionEvent.shirazObtain(10L, 10L, MotionEvent.ACTION_HOVER_MOVE, 65f, 55f, InputDevice.SOURCE_MOUSE);
        check(root.dispatchGenericMotionEvent(hover), "mouse generic motion delivered");
        check(mouseCoords[0] == 15f && mouseCoords[1] == 15f, "mouse coordinates offset into child");
        hover.recycle();

        // 5. Activity.dispatchGenericMotionEvent + superDispatchGenericMotionEvent + fallback
        final boolean[] activityFallback = new boolean[1];
        Activity act = new Activity() {
            { attachBaseContext(ctx); }
            @Override public boolean onGenericMotionEvent(MotionEvent ev) {
                activityFallback[0] = ev.getActionButton() == MotionEvent.BUTTON_SECONDARY;
                return true;
            }
        };
        act.getWindow().requestFeature(android.view.Window.FEATURE_NO_TITLE);
        act.getWindow().setBackgroundDrawable(new android.graphics.drawable.ColorDrawable(0));
        final boolean[] contentHandled = new boolean[1];
        View actView = new View(ctx) {
            @Override public boolean onGenericMotionEvent(MotionEvent ev) {
                contentHandled[0] = ev.getSource() == InputDevice.SOURCE_JOYSTICK;
                return contentHandled[0];
            }
        };
        actView.setFocusable(true);
        act.setContentView(actView);
        actView.requestFocus();
        check(act.dispatchGenericMotionEvent(joy) && contentHandled[0] && !activityFallback[0],
                "Activity.superDispatchGenericMotionEvent reaches focused content View first");
        MotionEvent rightBtn = MotionEvent.shirazMouseButton(10L, 10L, MotionEvent.ACTION_BUTTON_PRESS, 5f, 5f, MotionEvent.BUTTON_SECONDARY, MotionEvent.BUTTON_SECONDARY);
        check(act.dispatchGenericMotionEvent(rightBtn) && activityFallback[0],
                "Activity.onGenericMotionEvent fallback");
        rightBtn.recycle();

        // 6. Pointer capture single-owner handoff, captured event dispatch, focus-loss & detach release
        final int[] hostCalls = new int[2]; // trueCount, falseCount
        final View[] capturedTarget = new View[1];
        View.shirazSetPointerCaptureHost(new View.ShirazPointerCaptureHost() {
            @Override public void onPointerCaptureChanged(View view, boolean captured) {
                if (captured) {
                    hostCalls[0]++;
                    capturedTarget[0] = view;
                } else {
                    hostCalls[1]++;
                    if (capturedTarget[0] == view) capturedTarget[0] = null;
                }
            }
        });
        final boolean[] viewCapEvents = new boolean[2]; // capturedChange, onCapturedPointer
        View capA = new View(ctx) {
            @Override public void onPointerCaptureChange(boolean hasCapture) { viewCapEvents[0] = hasCapture; }
            @Override public boolean onCapturedPointerEvent(MotionEvent e) {
                viewCapEvents[1] = e.getAxisValue(MotionEvent.AXIS_RELATIVE_X) == 14.0f;
                return true;
            }
        };
        View capB = new View(ctx);
        root.addView(capA, new FrameLayout.LayoutParams(40, 40));
        root.addView(capB, new FrameLayout.LayoutParams(40, 40));
        capA.requestPointerCapture();
        check(capA.hasPointerCapture() && root.shirazCapturedPointerView() == capA && hostCalls[0] == 1 && viewCapEvents[0],
                "capA acquired pointer capture");
        check(root.shirazCapturedPointerView().dispatchCapturedPointerEvent(rel) && viewCapEvents[1],
                "captured pointer event delivered");

        capB.requestPointerCapture();
        check(!capA.hasPointerCapture() && capB.hasPointerCapture() && root.shirazCapturedPointerView() == capB,
                "single-owner capture handoff");

        root.shirazSetWindowFocus(false);
        check(!capB.hasPointerCapture() && root.shirazCapturedPointerView() == null,
                "focus loss released capture");

        root.shirazSetWindowFocus(true);
        capB.requestPointerCapture();
        check(capB.hasPointerCapture(), "capB reacquired capture");
        root.shirazDetachTree();
        check(!capB.hasPointerCapture(), "detach released capture");

        View.shirazSetPointerCaptureHost(null);
        joy.recycle();
        rel.recycle();
        System.out.println("GAME_INPUT_SMOKE_OK");
    }
}

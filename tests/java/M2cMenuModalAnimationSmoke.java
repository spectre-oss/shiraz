// SPDX-License-Identifier: GPL-3.0-only
import android.app.Activity;
import android.app.AlertDialog;
import android.app.Dialog;
import android.content.Context;
import android.content.ContextWrapper;
import android.content.res.Resources;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Rect;
import android.graphics.drawable.ColorDrawable;
import android.os.Looper;
import android.os.SystemClock;
import android.view.Choreographer;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.view.ViewTreeObserver;
import android.widget.BaseAdapter;
import android.widget.FrameLayout;
import android.widget.ListPopupWindow;
import android.widget.PopupMenu;
import android.widget.PopupWindow;
import android.widget.TextView;
import java.io.File;
import java.util.Properties;
import shiraz.runtime.CapturePermissions;
import shiraz.runtime.DialogOverlay;

public final class M2cMenuModalAnimationSmoke {
    private static void check(boolean ok, String why) {
        if (!ok) {
            throw new AssertionError(why);
        }
    }

    private static Context hostContext() {
        return new ContextWrapper(null) {
            private final Resources.Theme theme = Resources.getSystem().newTheme();

            @Override
            public Resources getResources() {
                return Resources.getSystem();
            }

            @Override
            public Resources.Theme getTheme() {
                return theme;
            }

            @Override
            public String getPackageName() {
                return "org.shiraz.m2c.anim";
            }
        };
    }

    private static Context themedContext(String themeName) {
        final Resources res = Resources.getSystem();
        int themeId = res.getIdentifier(themeName, "style", "android");
        check(themeId != 0, "Missing framework theme: " + themeName);
        final Resources.Theme theme = res.newTheme();
        theme.applyStyle(themeId, true);
        final android.content.pm.ApplicationInfo appInfo = new android.content.pm.ApplicationInfo();
        appInfo.packageName = "org.shiraz.m2c.anim";
        appInfo.targetSdkVersion = 27;
        return new ContextWrapper(null) {
            @Override
            public Resources getResources() {
                return res;
            }

            @Override
            public Resources.Theme getTheme() {
                return theme;
            }

            @Override
            public android.content.pm.ApplicationInfo getApplicationInfo() {
                return appInfo;
            }

            @Override
            public String getPackageName() {
                return "org.shiraz.m2c.anim";
            }
        };
    }

    private static void renderPopups(Bitmap b, int w, int h) {
        PopupWindow.shirazRevision(w, h);
        check(PopupWindow.shirazPrepare(), "PopupWindow.shirazPrepare must return true");
        b.eraseColor(Color.BLACK);
        PopupWindow.shirazDraw(new Canvas(b));
    }

    private static void testPopupMenuTopRightEntrance(Context c) {
        FrameLayout root = new FrameLayout(c);
        View anchor = new View(c);
        root.addView(anchor, new FrameLayout.LayoutParams(40, 30));
        root.shirazAttachTree(ViewTreeObserver.shirazCreateWindowObserver());
        root.layout(0, 0, 300, 300);
        anchor.layout(250, 10, 290, 40);

        PopupMenu menu = new PopupMenu(c, anchor, Gravity.END);
        menu.getMenu().add("New chat");
        menu.getMenu().add("Settings");
        menu.show();

        Bitmap frame = Bitmap.createBitmap(300, 300, Bitmap.Config.ARGB_8888);
        try {
            long r0 = PopupWindow.shirazRevision(300, 300);
            check(PopupWindow.shirazPrepare(), "PopupMenu frame 0 prepare must return true");
            frame.eraseColor(Color.BLACK);
            PopupWindow.shirazDraw(new Canvas(frame));
            check(frame.getPixel(285, 45) == Color.BLACK, "PopupMenu starts transparent on frame 0");

            Choreographer ch = Choreographer.getInstance();
            long t0 = SystemClock.uptimeMillis() * 1_000_000L;
            ch.shirazDoFrame(t0, null);

            ch.shirazDoFrame(t0 + 32_000_000L, null);
            long r1 = PopupWindow.shirazRevision(300, 300);
            check(r1 > r0, "PopupMenu revision advances at t=32ms");
            renderPopups(frame, 300, 300);
            int rightEarly = frame.getPixel(285, 45) & 255;
            int leftEarly = frame.getPixel(95, 45) & 255;
            check(rightEarly > 0 && rightEarly < 255, "PopupMenu right-pivot near edge partially faded at 32ms");
            check(leftEarly == 0, "PopupMenu far-left edge still unreached by 0.88->1 scale at 32ms");

            ch.shirazDoFrame(t0 + 80_000_000L, null);
            long r2 = PopupWindow.shirazRevision(300, 300);
            check(r2 > r1, "PopupMenu revision advances at t=80ms");
            renderPopups(frame, 300, 300);
            int rightMid = frame.getPixel(285, 45) & 255;
            check(rightMid > rightEarly && rightMid < 255, "PopupMenu opacity increases monotonically");

            ch.shirazDoFrame(t0 + 120_000_000L, null);
            long r3 = PopupWindow.shirazRevision(300, 300);
            check(r3 > r2, "PopupMenu revision advances at t=120ms");

            ch.shirazDoFrame(t0 + 210_000_000L, null);
            renderPopups(frame, 300, 300);
            check(frame.getPixel(285, 45) == Color.WHITE && frame.getPixel(95, 45) == Color.WHITE,
                    "PopupMenu settles to full bounds and opacity");
            long settledRev = PopupWindow.shirazRevision(300, 300);
            ch.shirazDoFrame(t0 + 300_000_000L, null);
            check(PopupWindow.shirazRevision(300, 300) == settledRev,
                    "PopupMenu settled animation stops bumping revision");
        } finally {
            menu.dismiss();
            root.shirazDetachTree();
            frame.recycle();
        }
    }

    private static void testPopupAboveAnchorUpdateDismissAndOptOut(Context c) {
        FrameLayout root = new FrameLayout(c);
        View anchor = new View(c);
        root.addView(anchor, new FrameLayout.LayoutParams(40, 30));
        root.shirazAttachTree(ViewTreeObserver.shirazCreateWindowObserver());
        root.layout(0, 0, 300, 300);
        anchor.layout(100, 240, 140, 270);

        View content = new View(c);
        content.setBackgroundColor(Color.RED);
        PopupWindow popup = new PopupWindow(content, 100, 80, true);
        popup.setBackgroundDrawable(new ColorDrawable(Color.RED));
        popup.setEpicenterBounds(new Rect(10, 20, 30, 40));
        Rect copy = popup.getEpicenterBounds();
        check(copy != null && copy.equals(new Rect(10, 20, 30, 40)), "Epicenter getter returns copy");
        copy.left = 999;
        check(popup.getEpicenterBounds().left == 10, "Epicenter defensive copy");
        popup.setEpicenterBounds(null);

        Bitmap frame = Bitmap.createBitmap(300, 300, Bitmap.Config.ARGB_8888);
        try {
            popup.showAsDropDown(anchor);
            renderPopups(frame, 300, 300);
            check(popup.isAboveAnchor(), "Popup flips above bottom anchor");
            check(frame.getPixel(120, 200) == Color.BLACK, "Above-anchor popup starts transparent");

            Choreographer ch = Choreographer.getInstance();
            long t0 = SystemClock.uptimeMillis() * 1_000_000L;
            ch.shirazDoFrame(t0, null);
            ch.shirazDoFrame(t0 + 40_000_000L, null);
            renderPopups(frame, 300, 300);
            int nearBottomRed = Color.red(frame.getPixel(120, 235));
            int farTopRed = Color.red(frame.getPixel(120, 161));
            check(nearBottomRed > 0 && nearBottomRed < 255, "Above-anchor near bottom edge visible at 40ms");
            check(farTopRed == 0, "Above-anchor expands upward from bottom pivot");

            popup.update(100, 80);
            renderPopups(frame, 300, 300);
            check(Color.red(frame.getPixel(120, 235)) >= nearBottomRed,
                    "PopupWindow.update must not reset entrance animation");

            // Dismiss mid-entrance cancels animator and re-show restarts cleanly.
            popup.dismiss();
            long revAfterDismiss = PopupWindow.shirazRevision(300, 300);
            ch.shirazDoFrame(t0 + 150_000_000L, null);
            check(PopupWindow.shirazRevision(300, 300) == revAfterDismiss,
                    "Dismiss mid-entrance cancels animator callbacks");

            popup.showAsDropDown(anchor);
            renderPopups(frame, 300, 300);
            check(frame.getPixel(120, 200) == Color.BLACK, "Re-show restarts entrance from alpha=0");
            ch.shirazDoFrame(t0 + 150_000_000L, null);
            ch.shirazDoFrame(t0 + 360_000_000L, null);
            renderPopups(frame, 300, 300);
            check(frame.getPixel(120, 161) == Color.RED && frame.getPixel(120, 235) == Color.RED,
                    "Above-anchor popup settles completely");
            popup.dismiss();

            // ListPopupWindow forwards epicenterBounds and animates.
            ListPopupWindow lpw = new ListPopupWindow(c);
            lpw.setAnchorView(anchor);
            lpw.setWidth(120);
            lpw.setHeight(90);
            lpw.setEpicenterBounds(new Rect(100, 200, 140, 240));
            lpw.setAdapter(new BaseAdapter() {
                private final String[] items = {"One", "Two"};

                @Override public int getCount() { return items.length; }
                @Override public Object getItem(int pos) { return items[pos]; }
                @Override public long getItemId(int pos) { return pos; }
                @Override public View getView(int pos, View convert, ViewGroup parent) {
                    TextView tv = convert instanceof TextView ? (TextView) convert : new TextView(c);
                    tv.setText(items[pos]);
                    return tv;
                }
            });
            lpw.show();
            check(lpw.isShowing(), "ListPopupWindow showing");
            lpw.dismiss();

            // Opt-out via setAnimationStyle(0) and durationScale=0.
            popup.setAnimationStyle(0);
            popup.showAsDropDown(anchor);
            renderPopups(frame, 300, 300);
            check(frame.getPixel(120, 200) == Color.RED, "setAnimationStyle(0) snaps on frame 0");
            popup.dismiss();

            popup.setAnimationStyle(-1);
            android.animation.ValueAnimator.setDurationScale(0f);
            try {
                popup.showAsDropDown(anchor);
                renderPopups(frame, 300, 300);
                check(frame.getPixel(120, 200) == Color.RED, "durationScale=0 snaps on frame 0");
                popup.dismiss();
            } finally {
                android.animation.ValueAnimator.setDurationScale(1f);
            }
        } finally {
            popup.dismiss();
            root.shirazDetachTree();
            frame.recycle();
        }
    }

    private static void testDialogAndBottomGravityModals(Context c) {
        Bitmap frame = Bitmap.createBitmap(300, 300, Bitmap.Config.ARGB_8888);
        Canvas canvas = new Canvas(frame);
        Choreographer ch = Choreographer.getInstance();
        try {
            // Plain Dialog animates by default.
            Dialog dialog = new Dialog(c);
            check(dialog.shirazAnimateEntrance(), "Plain Dialog animates entrance by default");
            View body = new View(c);
            body.setBackgroundColor(Color.RED);
            dialog.setContentView(body, new ViewGroup.LayoutParams(100, 100));
            dialog.getWindow().setDimAmount(0f);
            dialog.show();
            DialogOverlay.prepare(300, 300);
            frame.eraseColor(Color.WHITE);
            DialogOverlay.draw(canvas, 300, 300);
            check(frame.getPixel(150, 150) == Color.WHITE, "Plain Dialog starts transparent on frame 0");

            long t0 = SystemClock.uptimeMillis() * 1_000_000L;
            ch.shirazDoFrame(t0, null);
            long rev0 = DialogOverlay.revision();
            ch.shirazDoFrame(t0 + 40_000_000L, null);
            long rev1 = DialogOverlay.revision();
            check(rev1 > rev0, "Plain Dialog revision advances at 40ms");
            DialogOverlay.prepare(300, 300);
            frame.eraseColor(Color.WHITE);
            DialogOverlay.draw(canvas, 300, 300);
            int g1 = Color.green(frame.getPixel(150, 150));
            check(g1 > 0 && g1 < 255, "Plain Dialog intermediate fade at 40ms g1=" + g1);

            ch.shirazDoFrame(t0 + 90_000_000L, null);
            long rev2 = DialogOverlay.revision();
            check(rev2 > rev1, "Plain Dialog revision advances at 90ms");
            DialogOverlay.prepare(300, 300);
            frame.eraseColor(Color.WHITE);
            DialogOverlay.draw(canvas, 300, 300);
            int g2 = Color.green(frame.getPixel(150, 150));
            check(g2 < g1, "Plain Dialog opacity grows monotonically");

            ch.shirazDoFrame(t0 + 230_000_000L, null);
            DialogOverlay.prepare(300, 300);
            frame.eraseColor(Color.WHITE);
            DialogOverlay.draw(canvas, 300, 300);
            check(frame.getPixel(101, 150) == Color.RED && frame.getPixel(150, 150) == Color.RED,
                    "Plain Dialog settles to full bounds and color");
            long settledRev = DialogOverlay.revision();
            ch.shirazDoFrame(t0 + 320_000_000L, null);
            check(DialogOverlay.revision() == settledRev, "Settled Dialog stops bumping revision");
            dialog.dismiss();

            // Bottom-gravity Dialog slides upward smoothly without top-edge gap at settlement.
            Dialog sheet = new Dialog(c);
            View sheetBody = new View(c);
            sheetBody.setBackgroundColor(Color.BLUE);
            android.view.PointerIcon hand = android.view.PointerIcon.getSystemIcon(c, android.view.PointerIcon.TYPE_HAND);
            sheet.getWindow().getDecorView().setPointerIcon(hand);
            sheet.setContentView(sheetBody, new ViewGroup.LayoutParams(100, 80));
            sheet.getWindow().setGravity(Gravity.BOTTOM | Gravity.CENTER_HORIZONTAL);
            sheet.getWindow().setDimAmount(0f);
            sheet.show();
            DialogOverlay.prepare(300, 300);
            frame.eraseColor(Color.WHITE);
            DialogOverlay.draw(canvas, 300, 300);
            check(frame.getPixel(150, 260) == Color.WHITE, "Bottom modal starts transparent");

            long s0 = SystemClock.uptimeMillis() * 1_000_000L;
            ch.shirazDoFrame(s0, null);
            ch.shirazDoFrame(s0 + 50_000_000L, null);
            DialogOverlay.prepare(300, 300);
            frame.eraseColor(Color.WHITE);
            DialogOverlay.draw(canvas, 300, 300);
            check(frame.getPixel(150, 221) == Color.WHITE,
                    "Bottom modal top edge translated downward mid-entrance");
            check(Color.red(frame.getPixel(150, 295)) < 255,
                    "Bottom modal bottom portion visible and fading mid-entrance");
            check(DialogOverlay.pointerIcon(150, 295) == hand && DialogOverlay.pointerIcon(150, 221) == null,
                    "Bottom modal pointerIcon accounts for entrance translationY");

            ch.shirazDoFrame(s0 + 230_000_000L, null);
            DialogOverlay.prepare(300, 300);
            frame.eraseColor(Color.WHITE);
            DialogOverlay.draw(canvas, 300, 300);
            check(frame.getPixel(150, 221) == Color.BLUE && frame.getPixel(150, 299) == Color.BLUE,
                    "Bottom modal settles flush to bottom");
            sheet.dismiss();

            // AlertDialog defaults to animated; setWindowAnimations(0) snaps.
            AlertDialog alert = new AlertDialog.Builder(c).setTitle("Confirm").setMessage("Proceed").create();
            check(alert.shirazAnimateEntrance(), "AlertDialog animates entrance by default");
            alert.getWindow().setWindowAnimations(0);
            check(!alert.shirazAnimateEntrance(), "setWindowAnimations(0) disables modal entrance");
            alert.show();
            DialogOverlay.prepare(300, 300);
            alert.dismiss();

            // CapturePermissions prompt animates once and cleans up cleanly.
            File tmp = new File(System.getProperty("java.io.tmpdir"), "m2c-capture-perm");
            tmp.mkdirs();
            Properties meta = new Properties();
            meta.setProperty("permission.count", "1");
            meta.setProperty("permission.0", CapturePermissions.MICROPHONE);
            CapturePermissions policy = new CapturePermissions(tmp, "Delta Chat", meta);
            CapturePermissions.install(policy);
            try {
                Activity owner = new Activity() {
                    { attachBaseContext(c); }
                };
                AlertDialog perm = policy.prompt(owner, CapturePermissions.MICROPHONE, new Runnable() {
                    public void run() {}
                });
                check(perm.shirazAnimateEntrance(), "CapturePermissions prompt animates entrance");
                DialogOverlay.prepare(400, 600);
                perm.cancel();
                check(!DialogOverlay.hasVisible(), "CapturePermissions dismiss clears overlay");
            } finally {
                CapturePermissions.install(null);
            }
        } finally {
            DialogOverlay.clear();
            frame.recycle();
        }
    }

    private static void testMaterialThemeListPopupAndPopupMenuStyle(String themeName) {
        final Context materialCtx = themedContext(themeName);
        check(new Dialog(materialCtx).shirazAnimateEntrance(),
                themeName + " Dialog animates entrance by default");

        FrameLayout root = new FrameLayout(materialCtx);
        View anchor = new View(materialCtx);
        root.addView(anchor, new FrameLayout.LayoutParams(40, 30));
        root.shirazAttachTree(ViewTreeObserver.shirazCreateWindowObserver());
        root.layout(0, 0, 300, 300);
        anchor.layout(250, 10, 290, 40);

        Bitmap frame = Bitmap.createBitmap(300, 300, Bitmap.Config.ARGB_8888);
        try {
            // 1. ListPopupWindow under Material/DeviceDefault theme (popupAnimationStyle=@null,
            // popupEnterTransition=@android:transition/popup_window_enter).
            ListPopupWindow lpw = new ListPopupWindow(materialCtx);
            check(lpw.getAnimationStyle() == 0,
                    themeName + " ListPopupWindow resolves popupAnimationStyle=@null (0)");
            lpw.setAnchorView(anchor);
            lpw.setWidth(120);
            lpw.setHeight(90);
            lpw.setDropDownGravity(Gravity.END);
            lpw.setBackgroundDrawable(new ColorDrawable(Color.GREEN));
            lpw.setAdapter(new BaseAdapter() {
                private final String[] items = {"One", "Two"};

                @Override public int getCount() { return items.length; }
                @Override public Object getItem(int pos) { return items[pos]; }
                @Override public long getItemId(int pos) { return pos; }
                @Override public View getView(int pos, View convert, ViewGroup parent) {
                    TextView tv = convert instanceof TextView ? (TextView) convert : new TextView(materialCtx);
                    tv.setText(items[pos]);
                    tv.setBackgroundColor(Color.GREEN);
                    return tv;
                }
            });
            try {
                lpw.show();
                check(lpw.isShowing(), themeName + " ListPopupWindow showing");
                lpw.getListView().setScrollbarFadingEnabled(false);
                long r0 = PopupWindow.shirazRevision(300, 300);
                check(PopupWindow.shirazPrepare(),
                        themeName + " ListPopupWindow frame 0 prepare must return true");
                frame.eraseColor(Color.BLACK);
                PopupWindow.shirazDraw(new Canvas(frame));
                check(frame.getPixel(280, 44) == Color.BLACK,
                        themeName + " ListPopupWindow starts transparent on frame 0");

                Choreographer ch = Choreographer.getInstance();
                long t0 = SystemClock.uptimeMillis() * 1_000_000L;
                ch.shirazDoFrame(t0, null);

                ch.shirazDoFrame(t0 + 32_000_000L, null);
                long r1 = PopupWindow.shirazRevision(300, 300);
                check(r1 > r0, themeName + " ListPopupWindow revision advances at 32ms");
                renderPopups(frame, 300, 300);
                int nearEarly = Color.green(frame.getPixel(280, 44));
                int farEarly = Color.green(frame.getPixel(172, 44));
                check(nearEarly > 0 && nearEarly < 255,
                        themeName + " ListPopupWindow near-pivot partially faded at 32ms");
                check(farEarly == 0,
                        themeName + " ListPopupWindow far-left edge still unreached at 32ms");

                ch.shirazDoFrame(t0 + 80_000_000L, null);
                long r2 = PopupWindow.shirazRevision(300, 300);
                check(r2 > r1, themeName + " ListPopupWindow revision advances at 80ms");
                renderPopups(frame, 300, 300);
                int nearMid = Color.green(frame.getPixel(280, 44));
                check(nearMid > nearEarly && nearMid < 255,
                        themeName + " ListPopupWindow opacity increases monotonically");

                ch.shirazDoFrame(t0 + 210_000_000L, null);
                renderPopups(frame, 300, 300);
                check(frame.getPixel(280, 44) == Color.GREEN && frame.getPixel(172, 125) == Color.GREEN,
                        themeName + " ListPopupWindow settles completely opaque at t>=180ms");
                long settledRev = PopupWindow.shirazRevision(300, 300);
                ch.shirazDoFrame(t0 + 300_000_000L, null);
                check(PopupWindow.shirazRevision(300, 300) == settledRev,
                        themeName + " ListPopupWindow settled animation stops bumping revision");
            } finally {
                lpw.dismiss();
            }

            // 2. PopupMenu(materialCtx, anchor, Gravity.END) under Material/DeviceDefault theme.
            PopupMenu materialMenu = new PopupMenu(materialCtx, anchor, Gravity.END);
            materialMenu.getMenu().add("Settings");
            try {
                materialMenu.show();
                renderPopups(frame, 300, 300);
                check(frame.getPixel(285, 45) == Color.BLACK,
                        themeName + " PopupMenu starts transparent on frame 0");
                Choreographer ch = Choreographer.getInstance();
                long m0 = SystemClock.uptimeMillis() * 1_000_000L;
                ch.shirazDoFrame(m0, null);
                ch.shirazDoFrame(m0 + 40_000_000L, null);
                renderPopups(frame, 300, 300);
                int menuEarly = frame.getPixel(285, 45) & 255;
                check(menuEarly > 0 && menuEarly < 255,
                        themeName + " PopupMenu animates progressively at 40ms");
                ch.shirazDoFrame(m0 + 210_000_000L, null);
                renderPopups(frame, 300, 300);
                check(frame.getPixel(285, 45) == Color.WHITE,
                        themeName + " PopupMenu settles opaque at t>=180ms");
            } finally {
                materialMenu.dismiss();
            }

            // 3. PopupWindow(materialCtx, null, popupMenuStyle=0x01010300, 0) + setEnterTransition(null) opt-out.
            if ("Theme.Material.Light".equals(themeName)) {
                View content = new View(materialCtx);
                content.setBackgroundColor(Color.BLUE);
                PopupWindow styledPopup = new PopupWindow(materialCtx, null, 0x01010300, 0);
                check(styledPopup.getAnimationStyle() == 0 && styledPopup.getEnterTransition() == null,
                        "Material popupMenuStyle resolves animation=0 and uninflatable enterTransition=null");
                styledPopup.setContentView(content);
                styledPopup.setWidth(120);
                styledPopup.setHeight(90);
                styledPopup.setBackgroundDrawable(new ColorDrawable(Color.BLUE));
                try {
                    styledPopup.showAsDropDown(anchor, 0, 0, Gravity.END);
                    long p0 = PopupWindow.shirazRevision(300, 300);
                    check(PopupWindow.shirazPrepare(),
                            "popupMenuStyle PopupWindow frame 0 prepare must return true");
                    frame.eraseColor(Color.BLACK);
                    PopupWindow.shirazDraw(new Canvas(frame));
                    check(frame.getPixel(286, 44) == Color.BLACK,
                            "popupMenuStyle PopupWindow starts transparent on frame 0");

                    Choreographer ch = Choreographer.getInstance();
                    long t0 = SystemClock.uptimeMillis() * 1_000_000L;
                    ch.shirazDoFrame(t0, null);
                    ch.shirazDoFrame(t0 + 40_000_000L, null);
                    long p1 = PopupWindow.shirazRevision(300, 300);
                    check(p1 > p0, "popupMenuStyle PopupWindow revision advances at 40ms");
                    renderPopups(frame, 300, 300);
                    int blueEarly = Color.blue(frame.getPixel(286, 44));
                    check(blueEarly > 0 && blueEarly < 255,
                            "popupMenuStyle PopupWindow fades progressively at 40ms");
                    check(Color.blue(frame.getPixel(172, 44)) == 0,
                            "popupMenuStyle PopupWindow honors top-right pivot scale at 40ms");

                    ch.shirazDoFrame(t0 + 210_000_000L, null);
                    renderPopups(frame, 300, 300);
                    check(frame.getPixel(286, 44) == Color.BLUE && frame.getPixel(172, 125) == Color.BLUE,
                            "popupMenuStyle PopupWindow settles opaque at t>=180ms");
                    long settledStyledRev = PopupWindow.shirazRevision(300, 300);
                    ch.shirazDoFrame(t0 + 300_000_000L, null);
                    check(PopupWindow.shirazRevision(300, 300) == settledStyledRev,
                            "popupMenuStyle PopupWindow settled animation stops bumping revision");
                    styledPopup.dismiss();

                    // Explicitly calling setEnterTransition(null) on a Material PopupWindow (animation==0) snaps on frame 0.
                    styledPopup.setEnterTransition(null);
                    styledPopup.showAsDropDown(anchor, 0, 0, Gravity.END);
                    renderPopups(frame, 300, 300);
                    check(frame.getPixel(286, 44) == Color.BLUE && frame.getPixel(172, 125) == Color.BLUE,
                            "Material PopupWindow setEnterTransition(null) snaps immediately on frame 0");
                    styledPopup.dismiss();

                    // Re-enabling setEnterTransition(new Fade()) restores entrance animation.
                    styledPopup.setEnterTransition(new android.transition.Fade());
                    styledPopup.showAsDropDown(anchor, 0, 0, Gravity.END);
                    renderPopups(frame, 300, 300);
                    check(frame.getPixel(286, 44) == Color.BLACK,
                            "Material PopupWindow setEnterTransition(Fade) restores entrance animation");
                    styledPopup.dismiss();
                } finally {
                    styledPopup.dismiss();
                }
            }
        } finally {
            root.shirazDetachTree();
            frame.recycle();
        }
    }

    public static void main(String[] args) {
        String fw = System.getProperty("shiraz.frameworkResources");
        if (fw == null || fw.isEmpty()) {
            File defaultFw = new File("build/framework-res/framework-res.apk");
            if (defaultFw.isFile()) {
                System.setProperty("shiraz.frameworkResources", defaultFw.getAbsolutePath());
            }
        }
        Looper.prepareMainLooper();
        try {
            Context c = hostContext();
            Resources.shirazSetSystemDisplay(300, 300);
            testPopupMenuTopRightEntrance(c);
            testPopupAboveAnchorUpdateDismissAndOptOut(c);
            testMaterialThemeListPopupAndPopupMenuStyle("Theme.Material.Light");
            testMaterialThemeListPopupAndPopupMenuStyle("Theme.Material");
            testMaterialThemeListPopupAndPopupMenuStyle("Theme.DeviceDefault.Light");
            testDialogAndBottomGravityModals(c);
            System.out.println("M2C_MENU_MODAL_ANIMATION_SMOKE_OK");
        } finally {
            try {
                PopupWindow.shirazClear();
            } finally {
                try {
                    DialogOverlay.clear();
                } finally {
                    Looper.shirazShutdownMain();
                }
            }
        }
    }
}

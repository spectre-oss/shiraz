// SPDX-License-Identifier: GPL-3.0-only
import android.app.AlertDialog;
import android.app.Dialog;
import android.content.Context;
import android.content.ContextWrapper;
import android.content.res.ColorStateList;
import android.content.res.Resources;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.ColorMatrixColorFilter;
import android.graphics.Outline;
import android.graphics.Path;
import android.graphics.PorterDuff;
import android.graphics.Rect;
import android.graphics.RectF;
import android.graphics.drawable.ColorDrawable;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.InsetDrawable;
import android.graphics.drawable.LayerDrawable;
import android.graphics.drawable.NinePatchDrawable;
import android.graphics.drawable.RippleDrawable;
import android.os.Looper;
import android.os.SystemClock;
import android.view.Choreographer;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.view.ViewTreeObserver;
import android.view.animation.AlphaAnimation;
import android.widget.FrameLayout;
import android.widget.PopupWindow;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import shiraz.runtime.DialogOverlay;
import shiraz.runtime.NativeBitmap;
import shiraz.runtime.NativeGpu;
import shiraz.runtime.NativeSurface;

public final class M2cShadowSmoke {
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
        };
    }

    private static void checkBitmapOutlineShadowClamp() {
        int w = 60, h = 60;
        int[] pixels = new int[w * h];
        java.util.Arrays.fill(pixels, Color.WHITE);
        // Direct JNI call with radius > min(halfW, halfH) must clamp radius to 10 (no inverted SDF).
        NativeBitmap.outlineShadow(
                pixels, w, h, 0, 0, w, h, 1f, 1f, 0f, 0f, 20, 20, 40, 40, 100f, false, 4f, 4f, 1f);
        int left = pixels[34 * w + 17] & 255;
        int right = pixels[34 * w + 42] & 255;
        check(left < 255 && Math.abs(left - right) <= 1, "Clamped outlineShadow remains symmetric");
        int center = pixels[34 * w + 30] & 255;
        check(center <= left, "Clamped outlineShadow stays solid inside interior");
    }

    private static void verifyShadows(Canvas sc, Bitmap target, Context ctx) {
        sc.drawColor(Color.WHITE);
        Outline centered = new Outline();
        centered.setRoundRect(80, 80, 120, 120, 8);
        centered.setAlpha(1f);
        sc.shirazDrawOutlineShadow(centered, 12f, 1f);
        int left = target.getPixel(75, 100) & 255;
        int right = target.getPixel(124, 100) & 255;
        int top = target.getPixel(100, 75) & 255;
        int bottom = target.getPixel(100, 125) & 255;
        check(left < 255 && Math.abs(left - right) <= 2,
                "Centered shadow horizontal symmetry left=" + left + " right=" + right);
        check(bottom < top, "Directional shadow drops downward top=" + top + " bottom=" + bottom);
        check(target.getPixel(5, 5) == Color.WHITE, "Shadow bounded");

        // Off-center right-side card must remain symmetric (no {0, -450, 600} rightward skew).
        sc.drawColor(Color.WHITE);
        Outline rightCard = new Outline();
        rightCard.setRoundRect(150, 140, 190, 180, 8);
        rightCard.setAlpha(1f);
        sc.shirazDrawOutlineShadow(rightCard, 12f, 1f);
        int rLeft = target.getPixel(146, 160) & 255;
        int rRight = target.getPixel(193, 160) & 255;
        check(rLeft < 255 && Math.abs(rLeft - rRight) <= 2,
                "Off-center shadow horizontal symmetry rLeft=" + rLeft + " rRight=" + rRight);

        // Translucent card must fill interior umbra cleanly (kTransparentOccluder_ShadowFlag).
        sc.drawColor(Color.WHITE);
        sc.shirazDrawOutlineShadow(centered, 12f, 0.45f);
        check((target.getPixel(100, 100) & 255) < 255, "Translucent card shadow fills interior umbra");

        // Argument validation and edge cases on both GpuCanvas and Canvas.
        try {
            sc.shirazDrawOutlineShadow(centered, Float.NaN, 1f);
            throw new AssertionError("NaN z accepted");
        } catch (IllegalArgumentException expected) {
        }
        try {
            sc.shirazDrawOutlineShadow(centered, 10f, 1.5f);
            throw new AssertionError("Out-of-range opacity accepted");
        } catch (IllegalArgumentException expected) {
        }
        try {
            sc.shirazDrawOutlineShadow(null, 10f, 1f);
            throw new AssertionError("Null outline accepted");
        } catch (NullPointerException expected) {
        }

        sc.drawColor(Color.WHITE);
        Outline setRect = new Outline();
        setRect.setRect(80, 80, 120, 120);
        setRect.setAlpha(1f);
        sc.shirazDrawOutlineShadow(setRect, 8f, 1f);
        check((target.getPixel(77, 100) & 255) < 255, "setRect outline casts shadow");

        sc.drawColor(Color.WHITE);
        Outline setOval = new Outline();
        setOval.setOval(70, 80, 130, 120);
        setOval.setAlpha(1f);
        sc.shirazDrawOutlineShadow(setOval, 8f, 1f);
        check((target.getPixel(68, 100) & 255) < 255, "non-square setOval casts shadow");

        sc.drawColor(Color.WHITE);
        Outline pathOut = new Outline();
        Path asymPath = new Path();
        asymPath.addRoundRect(new RectF(80, 80, 120, 120), new float[]{10, 10, 10, 10, 0, 0, 0, 0}, Path.Direction.CW);
        pathOut.setPath(asymPath);
        pathOut.setAlpha(1f);
        sc.shirazDrawOutlineShadow(pathOut, 8f, 1f);
        check((target.getPixel(77, 100) & 255) < 255, "setPath outline casts shadow");

        sc.drawColor(Color.WHITE);
        Outline empty = new Outline();
        empty.setEmpty();
        sc.shirazDrawOutlineShadow(empty, 10f, 1f);
        Outline zeroAlpha = new Outline();
        zeroAlpha.setRoundRect(80, 80, 120, 120, 8);
        zeroAlpha.setAlpha(0f);
        sc.shirazDrawOutlineShadow(zeroAlpha, 10f, 1f);
        check(target.getPixel(100, 124) == Color.WHITE, "Empty/zero-alpha outlines do not draw");

        // View + tinted/filtered/translucent-stroked/asymmetric-radii GradientDrawable.
        FrameLayout root = new FrameLayout(ctx);
        root.setBackgroundColor(Color.WHITE);
        root.layout(0, 0, 220, 220);

        View tintedCard = new View(ctx);
        GradientDrawable tintedBg = new GradientDrawable();
        tintedBg.setColor(Color.WHITE);
        tintedBg.setCornerRadius(12);
        tintedBg.setStroke(2, 0x33000000);
        tintedBg.setTintList(ColorStateList.valueOf(0xff1e88e5));
        tintedCard.setBackground(tintedBg);
        tintedCard.setElevation(10f);
        root.addView(tintedCard);
        tintedCard.layout(40, 40, 80, 80);

        View asymCard = new View(ctx);
        GradientDrawable asymBg = new GradientDrawable();
        asymBg.setColor(0xff43a047);
        asymBg.setCornerRadii(new float[]{12, 12, 12, 12, 0, 0, 0, 0});
        asymBg.setColorFilter(new ColorMatrixColorFilter(new float[]{
            1, 0, 0, 0, 0,
            0, 1, 0, 0, 0,
            0, 0, 1, 0, 0,
            0, 0, 0, 0.5f, 0
        }));
        asymCard.setBackground(asymBg);
        asymCard.setElevation(10f);
        root.addView(asymCard);
        asymCard.layout(120, 40, 160, 80);

        sc.drawColor(Color.WHITE);
        root.draw(sc);
        int tl = target.getPixel(36, 60) & 255;
        int tr = target.getPixel(83, 60) & 255;
        check(tl < 255 && Math.abs(tl - tr) <= 2,
                "Tinted stroked rounded GradientDrawable view casts symmetric shadow");
        check((target.getPixel(116, 60) & 255) < 255,
                "Asymmetric radii + ColorMatrixColorFilter GradientDrawable view casts shadow");

        AlphaAnimation zeroAnim = new AlphaAnimation(0f, 0f);
        zeroAnim.setDuration(1000);
        zeroAnim.setFillAfter(true);
        tintedCard.startAnimation(zeroAnim);
        sc.drawColor(Color.WHITE);
        root.draw(sc);
        check(target.getPixel(36, 60) == Color.WHITE,
                "View animationAlpha=0 suppresses shadow");
        tintedCard.clearAnimation();

        verifyDialogAndPopupShadows(sc, target, ctx);
    }

    private static Context themedMaterialContext() {
        final Resources res = Resources.getSystem();
        final int themeId = res.getIdentifier("Theme.Material.Light", "style", "android");
        check(themeId != 0, "Missing Theme.Material.Light");
        final Resources.Theme theme = res.newTheme();
        theme.applyStyle(themeId, true);
        final android.content.pm.ApplicationInfo appInfo = new android.content.pm.ApplicationInfo();
        appInfo.packageName = "org.shiraz.m2c.shadow";
        appInfo.targetSdkVersion = 28;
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
                return "org.shiraz.m2c.shadow";
            }
        };
    }

    private static NinePatchDrawable createHaloNinePatchDrawable(Resources res) {
        int size = 12;
        Bitmap bmp = Bitmap.createBitmap(size, size, Bitmap.Config.ARGB_8888);
        int[] px = new int[size * size];
        java.util.Arrays.fill(px, 0);
        for (int y = 2; y < size - 2; y++) {
            for (int x = 2; x < size - 2; x++) {
                px[y * size + x] = Color.WHITE;
            }
        }
        bmp.setPixels(px, 0, size, 0, 0, size, size);
        byte[] chunk = new byte[52];
        ByteBuffer buf = ByteBuffer.wrap(chunk).order(ByteOrder.LITTLE_ENDIAN);
        chunk[0] = 1;
        chunk[1] = 2;
        chunk[2] = 2;
        chunk[3] = 1;
        buf.putInt(12, 2);
        buf.putInt(16, 2);
        buf.putInt(20, 2);
        buf.putInt(24, 2);
        buf.putInt(32, 4);
        buf.putInt(36, 8);
        buf.putInt(40, 4);
        buf.putInt(44, 8);
        buf.putInt(48, 1);
        return new NinePatchDrawable(res, bmp, chunk, new Rect(2, 2, 2, 2), "test.9.png");
    }

    private static void verifyDialogAndPopupShadows(Canvas sc, Bitmap target, Context ctx) {
        // 1. Dialog with explicit elevation + InsetDrawable(GradientDrawable) casts exterior shadow.
        Dialog dialog = new Dialog(ctx);
        GradientDrawable card = new GradientDrawable();
        card.setColor(Color.WHITE);
        card.setCornerRadius(6f);
        dialog.getWindow().setBackgroundDrawable(new InsetDrawable(card, 0));
        dialog.getWindow().setElevation(12f);
        dialog.getWindow().setDimAmount(0f);
        dialog.getWindow().setWindowAnimations(0);
        View body = new View(ctx);
        dialog.setContentView(body, new ViewGroup.LayoutParams(60, 60));
        try {
            dialog.show();
            DialogOverlay.prepare(220, 220);
            sc.drawColor(Color.WHITE);
            DialogOverlay.draw(sc, 220, 220);
            int dl = target.getPixel(76, 110) & 255;
            int dr = target.getPixel(143, 110) & 255;
            int db = target.getPixel(110, 144) & 255;
            check(dl < 255 && Math.abs(dl - dr) <= 2,
                    "Dialog exterior shadow symmetric dl=" + dl + " dr=" + dr);
            check(db < 255, "Dialog exterior bottom shadow db=" + db);
        } finally {
            dialog.dismiss();
            DialogOverlay.clear();
        }

        // 2. Material themed Dialog & AlertDialog resolve windowElevation and preserve shadow during entrance.
        Context materialCtx = themedMaterialContext();
        Dialog themedDialog = new Dialog(materialCtx);
        themedDialog.getWindow().setDimAmount(0f);
        // Set 0-inset rounded card before getDecorView()/setContentView so decor padding is 0 and card spans (80,80)-(140,140).
        GradientDrawable zeroInsetCard = new GradientDrawable();
        zeroInsetCard.setColor(Color.WHITE);
        zeroInsetCard.setCornerRadius(4f);
        themedDialog.getWindow().setBackgroundDrawable(new InsetDrawable(zeroInsetCard, 0));
        View themedBody = new View(materialCtx);
        themedBody.setBackgroundColor(Color.WHITE);
        themedDialog.setContentView(themedBody, new ViewGroup.LayoutParams(60, 60));
        try {
            themedDialog.show();
            check(themedDialog.getWindow().getDecorView().getElevation() > 0f,
                    "Themed Dialog resolves windowElevation onto decor");
            DialogOverlay.prepare(220, 220);
            Choreographer ch = Choreographer.getInstance();
            long t0 = SystemClock.uptimeMillis() * 1_000_000L;
            ch.shirazDoFrame(t0, null);
            ch.shirazDoFrame(t0 + 60_000_000L, null);
            DialogOverlay.prepare(220, 220);
            sc.drawColor(Color.WHITE);
            DialogOverlay.draw(sc, 220, 220);
            int midDl = target.getPixel(79, 110) & 255;
            check(midDl < 255,
                    "Dialog mid-entrance padded saveLayerAlpha preserves exterior shadow midDl=" + midDl);
            ch.shirazDoFrame(t0 + 250_000_000L, null);
            DialogOverlay.prepare(220, 220);
            sc.drawColor(Color.WHITE);
            DialogOverlay.draw(sc, 220, 220);
            check((target.getPixel(76, 110) & 255) < 255 && (target.getPixel(143, 110) & 255) < 255,
                    "Settled themed Dialog casts symmetric exterior shadow");
        } finally {
            themedDialog.dismiss();
            DialogOverlay.clear();
        }

        AlertDialog alert = new AlertDialog.Builder(materialCtx)
                .setTitle("Alert")
                .setMessage("Shadow check")
                .create();
        alert.getWindow().setDimAmount(0f);
        alert.getWindow().setWindowAnimations(0);
        try {
            alert.show();
            check(alert.getWindow().getDecorView().getElevation() > 0f,
                    "AlertDialog resolves windowElevation onto decor");
            DialogOverlay.prepare(220, 220);
            sc.drawColor(Color.WHITE);
            DialogOverlay.draw(sc, 220, 220);
            View decor = alert.getWindow().getDecorView();
            int dw = decor.getWidth(), dh = decor.getHeight();
            int leftEdge = (220 - dw) / 2;
            int padLeft = decor.getPaddingLeft();
            int sampleX = leftEdge + padLeft - 4;
            check((target.getPixel(sampleX, 110) & 255) < 255,
                    "AlertDialog casts exterior shadow outside inset card at x=" + sampleX + " dh=" + dh);
        } finally {
            alert.dismiss();
            DialogOverlay.clear();
        }

        // 3. Drawable.getOutline tests: LayerDrawable, RippleDrawable (mask vs content), NinePatchDrawable.
        GradientDrawable layerFill = new GradientDrawable();
        layerFill.setColor(Color.WHITE);
        layerFill.setCornerRadius(6f);
        LayerDrawable layerBg = new LayerDrawable(new android.graphics.drawable.Drawable[]{
                new ColorDrawable(0), layerFill});
        layerBg.setBounds(0, 0, 60, 60);
        Outline layerOut = new Outline();
        layerBg.getOutline(layerOut);
        check(!layerOut.isEmpty() && layerOut.getAlpha() > 0f,
                "LayerDrawable.getOutline finds first opaque layer");

        RippleDrawable maskOnlyRipple = new RippleDrawable(
                ColorStateList.valueOf(0x40000000), null, new ColorDrawable(Color.WHITE));
        maskOnlyRipple.setBounds(0, 0, 40, 40);
        Outline maskOut = new Outline();
        maskOnlyRipple.getOutline(maskOut);
        check(maskOut.getAlpha() == 0f, "Mask-only RippleDrawable does not cast shadow");

        RippleDrawable contentRipple = new RippleDrawable(
                ColorStateList.valueOf(0x40000000), new ColorDrawable(Color.WHITE), new ColorDrawable(Color.WHITE));
        contentRipple.setBounds(0, 0, 40, 40);
        Outline contentOut = new Outline();
        contentRipple.getOutline(contentOut);
        check(contentOut.getAlpha() == 1f, "Content RippleDrawable exposes content outline");

        NinePatchDrawable ninePatchBg = createHaloNinePatchDrawable(materialCtx.getResources());
        ninePatchBg.setBounds(0, 0, 60, 60);
        Outline npOut = new Outline();
        ninePatchBg.getOutline(npOut);
        Rect npRect = new Rect();
        check(npOut.getRect(npRect) && npRect.left > 0 && npRect.top > 0 && npRect.right < 60 && npRect.bottom < 60
                && npOut.getAlpha() > 0f,
                "NinePatchDrawable.getOutline insets to opaque interior: " + npRect);

        // 4. PopupWindow shadows: LayerDrawable, NinePatchDrawable, and Material popupElevation.
        FrameLayout root = new FrameLayout(materialCtx);
        View anchor = new View(materialCtx);
        root.addView(anchor, new FrameLayout.LayoutParams(40, 20));
        root.shirazAttachTree(ViewTreeObserver.shirazCreateWindowObserver());
        root.layout(0, 0, 220, 220);
        anchor.layout(60, 20, 100, 40);
        try {
            // 4a. Material ListPopupWindow style resolves popupElevation.
            PopupWindow styledPopup = new PopupWindow(materialCtx, null, 0x010102ff, 0);
            check(styledPopup.getElevation() > 0f,
                    "Material ListPopupWindow resolves popupElevation=" + styledPopup.getElevation());

            // 4b. PopupWindow with LayerDrawable + setElevation casts exterior shadow & preserves mid-entrance halo.
            View popupContent = new View(materialCtx);
            PopupWindow layerPopup = new PopupWindow(popupContent, 80, 60, false);
            layerPopup.setBackgroundDrawable(layerBg);
            layerPopup.setElevation(12f);
            layerPopup.setAnimationStyle(0);
            layerPopup.showAsDropDown(anchor);
            PopupWindow.shirazRevision(220, 220);
            PopupWindow.shirazPrepare();
            sc.drawColor(Color.WHITE);
            PopupWindow.shirazDraw(sc);
            int pl = target.getPixel(56, 70) & 255;
            int pr = target.getPixel(143, 70) & 255;
            int pb = target.getPixel(100, 104) & 255;
            check(pl < 255 && Math.abs(pl - pr) <= 2 && pb < 255,
                    "PopupWindow LayerDrawable exterior shadow pl=" + pl + " pr=" + pr + " pb=" + pb);
            layerPopup.dismiss();

            // 4c. PopupWindow mid-entrance padded saveLayerAlpha + NinePatchDrawable background.
            PopupWindow npPopup = new PopupWindow(new View(materialCtx), 80, 60, false);
            npPopup.setBackgroundDrawable(ninePatchBg);
            npPopup.setElevation(12f);
            npPopup.showAsDropDown(anchor);
            PopupWindow.shirazRevision(220, 220);
            PopupWindow.shirazPrepare();
            Choreographer ch = Choreographer.getInstance();
            long p0 = SystemClock.uptimeMillis() * 1_000_000L;
            ch.shirazDoFrame(p0, null);
            ch.shirazDoFrame(p0 + 70_000_000L, null);
            PopupWindow.shirazRevision(220, 220);
            PopupWindow.shirazPrepare();
            sc.drawColor(Color.WHITE);
            PopupWindow.shirazDraw(sc);
            // Opaque card inside 9-patch starts at left+2..right-2, so shadow appears inside border and outside.
            check((target.getPixel(100, 100) & 255) < 255,
                    "PopupWindow NinePatchDrawable mid-entrance casts shadow");
            ch.shirazDoFrame(p0 + 220_000_000L, null);
            PopupWindow.shirazRevision(220, 220);
            PopupWindow.shirazPrepare();
            sc.drawColor(Color.WHITE);
            PopupWindow.shirazDraw(sc);
            check((target.getPixel(59, 70) & 255) < 255 && (target.getPixel(140, 70) & 255) < 255,
                    "Settled PopupWindow NinePatchDrawable casts symmetric shadow outside opaque card");
            npPopup.dismiss();
        } finally {
            PopupWindow.shirazClear();
            root.shirazDetachTree();
        }
    }

    public static void main(String[] args) {
        final boolean expectGpu = Boolean.parseBoolean(System.getProperty("shiraz.expect.gpu", "false"));
        Looper.prepareMainLooper();
        final Context ctx = hostContext();
        Resources.shirazSetSystemDisplay(220, 220);
        checkBitmapOutlineShadowClamp();
        try (final NativeSurface surface = new NativeSurface(220, 220)) {
            surface.presentDispatched(1, new NativeSurface.FrameCallback() {
                @Override
                public boolean onFrame() {
                    check(NativeGpu.available() == expectGpu,
                            "NativeGpu.available() mismatch: expected=" + expectGpu
                                    + " actual=" + NativeGpu.available());
                    Bitmap target = Bitmap.createBitmap(220, 220, Bitmap.Config.ARGB_8888);
                    try {
                        Canvas canvas = Canvas.shirazScreen(target);
                        check(canvas.isHardwareAccelerated() == expectGpu,
                                "Canvas.isHardwareAccelerated() mismatch: expected=" + expectGpu
                                        + " actual=" + canvas.isHardwareAccelerated());
                        verifyShadows(canvas, target, ctx);
                        target.shirazPostToSurface(surface);
                    } finally {
                        target.recycle();
                    }
                    return true;
                }

                @Override public void onKey(int a, int b, int c, int d, int e, int f, long g, long h) {}
                @Override public void onText(String s, long t) {}
                @Override public void onPointer(int a, float x, float y, int s, long t) {}
            });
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
        System.out.println("M2C_SHADOW_SMOKE_OK");
    }
}

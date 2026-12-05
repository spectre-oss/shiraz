// SPDX-License-Identifier: GPL-3.0-only
package org.shiraz.m2apredraw;

import android.app.Activity;
import android.content.Context;
import android.graphics.Canvas;
import android.os.Bundle;
import android.view.View;
import android.view.ViewTreeObserver;

public final class M2aPreDrawSmoke {
    private static void check(boolean ok, String why) {
        if (!ok) throw new AssertionError(why);
    }

    private static class ProbeView extends View {
        int layoutCalls;
        int drawCalls;
        int drawnWhenUnready;
        boolean ready;

        ProbeView(Context ctx) {
            super(ctx);
        }

        @Override
        protected void onMeasure(int widthMeasureSpec, int heightMeasureSpec) {
            setMeasuredDimension(
                    MeasureSpec.getSize(widthMeasureSpec), MeasureSpec.getSize(heightMeasureSpec));
        }

        @Override
        protected void onLayout(boolean changed, int left, int top, int right, int bottom) {
            super.onLayout(changed, left, top, right, bottom);
            layoutCalls++;
        }

        @Override
        protected void onDraw(Canvas canvas) {
            super.onDraw(canvas);
            drawCalls++;
            if (!ready) drawnWhenUnready++;
        }
    }

    public static final class NoRelayoutActivity extends Activity {
        private ProbeView view;
        private int preDrawCalls;

        @Override
        protected void onCreate(Bundle savedInstanceState) {
            super.onCreate(savedInstanceState);
            view = new ProbeView(this);
            setContentView(view);
            view.getViewTreeObserver().addOnPreDrawListener(
                    new ViewTreeObserver.OnPreDrawListener() {
                        @Override
                        public boolean onPreDraw() {
                            preDrawCalls++;
                            if (preDrawCalls == 1) {
                                view.ready = true;
                                return false;
                            }
                            return true;
                        }
                    });
        }

        @Override
        protected void onDestroy() {
            super.onDestroy();
            check(preDrawCalls == 2, "expected preDrawCalls == 2, got " + preDrawCalls);
            check(view.drawCalls == 1, "expected drawCalls == 1, got " + view.drawCalls);
            check(
                    view.drawnWhenUnready == 0,
                    "expected drawnWhenUnready == 0, got " + view.drawnWhenUnready);
            System.out.println(
                    "M2A_PREDRAW_NO_RELAYOUT_OK preDrawCalls="
                            + preDrawCalls
                            + " drawCalls="
                            + view.drawCalls
                            + " drawnWhenUnready="
                            + view.drawnWhenUnready);
        }
    }

    public static final class RelayoutActivity extends Activity {
        private ProbeView view;
        private int preDrawCalls;

        @Override
        protected void onCreate(Bundle savedInstanceState) {
            super.onCreate(savedInstanceState);
            view = new ProbeView(this);
            setContentView(view);
            view.getViewTreeObserver().addOnPreDrawListener(
                    new ViewTreeObserver.OnPreDrawListener() {
                        @Override
                        public boolean onPreDraw() {
                            preDrawCalls++;
                            if (preDrawCalls < 4) {
                                view.requestLayout();
                                return false;
                            }
                            view.ready = true;
                            return true;
                        }
                    });
        }

        @Override
        protected void onDestroy() {
            super.onDestroy();
            check(preDrawCalls == 4, "expected preDrawCalls == 4, got " + preDrawCalls);
            check(view.layoutCalls == 4, "expected layoutCalls == 4, got " + view.layoutCalls);
            check(view.drawCalls == 1, "expected drawCalls == 1, got " + view.drawCalls);
            check(
                    view.drawnWhenUnready == 0,
                    "expected drawnWhenUnready == 0, got " + view.drawnWhenUnready);
            System.out.println(
                    "M2A_PREDRAW_RELAYOUT_OK preDrawCalls="
                            + preDrawCalls
                            + " layoutCalls="
                            + view.layoutCalls
                            + " drawCalls="
                            + view.drawCalls
                            + " drawnWhenUnready="
                            + view.drawnWhenUnready);
        }
    }
}

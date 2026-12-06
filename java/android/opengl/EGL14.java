// SPDX-License-Identifier: GPL-3.0-only
package android.opengl;

import java.util.HashMap;
import java.util.IdentityHashMap;
import java.util.Map;
import java.util.concurrent.atomic.AtomicLong;
import javax.microedition.khronos.egl.EGL10;

/** Host-backed EGL 1.4 entry points delegating to {@link EGL10} / native GL contexts. */
public final class EGL14 {
    public static final int EGL_DEFAULT_DISPLAY = 0;
    public static final int EGL_FALSE = 0;
    public static final int EGL_TRUE = 1;
    public static final int EGL_DONT_CARE = -1;

    public static final int EGL_SUCCESS = 0x3000;
    public static final int EGL_NOT_INITIALIZED = 0x3001;
    public static final int EGL_BAD_ACCESS = 0x3002;
    public static final int EGL_BAD_ALLOC = 0x3003;
    public static final int EGL_BAD_ATTRIBUTE = 0x3004;
    public static final int EGL_BAD_CONFIG = 0x3005;
    public static final int EGL_BAD_CONTEXT = 0x3006;
    public static final int EGL_BAD_CURRENT_SURFACE = 0x3007;
    public static final int EGL_BAD_DISPLAY = 0x3008;
    public static final int EGL_BAD_MATCH = 0x3009;
    public static final int EGL_BAD_NATIVE_PIXMAP = 0x300A;
    public static final int EGL_BAD_NATIVE_WINDOW = 0x300B;
    public static final int EGL_BAD_PARAMETER = 0x300C;
    public static final int EGL_BAD_SURFACE = 0x300D;
    public static final int EGL_CONTEXT_LOST = 0x300E;

    public static final int EGL_BUFFER_SIZE = 0x3020;
    public static final int EGL_ALPHA_SIZE = 0x3021;
    public static final int EGL_BLUE_SIZE = 0x3022;
    public static final int EGL_GREEN_SIZE = 0x3023;
    public static final int EGL_RED_SIZE = 0x3024;
    public static final int EGL_DEPTH_SIZE = 0x3025;
    public static final int EGL_STENCIL_SIZE = 0x3026;
    public static final int EGL_CONFIG_CAVEAT = 0x3027;
    public static final int EGL_CONFIG_ID = 0x3028;
    public static final int EGL_LEVEL = 0x3029;
    public static final int EGL_MAX_PBUFFER_HEIGHT = 0x302A;
    public static final int EGL_MAX_PBUFFER_PIXELS = 0x302B;
    public static final int EGL_MAX_PBUFFER_WIDTH = 0x302C;
    public static final int EGL_NATIVE_RENDERABLE = 0x302D;
    public static final int EGL_NATIVE_VISUAL_ID = 0x302E;
    public static final int EGL_NATIVE_VISUAL_TYPE = 0x302F;
    public static final int EGL_SAMPLES = 0x3031;
    public static final int EGL_SAMPLE_BUFFERS = 0x3032;
    public static final int EGL_SURFACE_TYPE = 0x3033;
    public static final int EGL_TRANSPARENT_TYPE = 0x3034;
    public static final int EGL_NONE = 0x3038;
    public static final int EGL_SLOW_CONFIG = 0x3050;
    public static final int EGL_NON_CONFORMANT_CONFIG = 0x3051;
    public static final int EGL_TRANSPARENT_RGB = 0x3052;
    public static final int EGL_VENDOR = 0x3053;
    public static final int EGL_VERSION = 0x3054;
    public static final int EGL_EXTENSIONS = 0x3055;
    public static final int EGL_HEIGHT = 0x3056;
    public static final int EGL_WIDTH = 0x3057;
    public static final int EGL_LARGEST_PBUFFER = 0x3058;
    public static final int EGL_DRAW = 0x3059;
    public static final int EGL_READ = 0x305A;
    public static final int EGL_RENDERABLE_TYPE = 0x3040;
    public static final int EGL_PBUFFER_BIT = 0x0001;
    public static final int EGL_PIXMAP_BIT = 0x0002;
    public static final int EGL_WINDOW_BIT = 0x0004;
    public static final int EGL_OPENGL_ES_BIT = 0x0001;
    public static final int EGL_OPENGL_ES2_BIT = 0x0004;
    public static final int EGL_OPENGL_BIT = 0x0008;
    public static final int EGL_OPENGL_ES3_BIT = 0x0040;
    public static final int EGL_RENDER_BUFFER = 0x3086;
    public static final int EGL_SINGLE_BUFFER = 0x3085;
    public static final int EGL_BACK_BUFFER = 0x3084;
    public static final int EGL_CONTEXT_CLIENT_VERSION = 0x3098;
    public static final int EGL_NO_TEXTURE = 0x305C;

    public static final EGLContext EGL_NO_CONTEXT = new EGLContext(0);
    public static final EGLDisplay EGL_NO_DISPLAY = new EGLDisplay(0);
    public static final EGLSurface EGL_NO_SURFACE = new EGLSurface(0);

    private static final AtomicLong NEXT = new AtomicLong(16);
    private static final EGLDisplay DISPLAY = new EGLDisplay(1);
    private static final Object LOCK = new Object();
    private static final Map<Long, javax.microedition.khronos.egl.EGLConfig> CONFIGS_BY_ID =
            new HashMap<Long, javax.microedition.khronos.egl.EGLConfig>();
    private static final Map<javax.microedition.khronos.egl.EGLConfig, EGLConfig> CONFIG_WRAPPERS =
            new IdentityHashMap<javax.microedition.khronos.egl.EGLConfig, EGLConfig>();
    private static final Map<Long, javax.microedition.khronos.egl.EGLContext> CONTEXTS =
            new HashMap<Long, javax.microedition.khronos.egl.EGLContext>();
    private static final Map<Long, javax.microedition.khronos.egl.EGLSurface> SURFACES =
            new HashMap<Long, javax.microedition.khronos.egl.EGLSurface>();

    private static final ThreadLocal<EGLDisplay> CURRENT_DISPLAY =
            new ThreadLocal<EGLDisplay>() {
                @Override
                protected EGLDisplay initialValue() {
                    return EGL_NO_DISPLAY;
                }
            };
    private static final ThreadLocal<EGLContext> CURRENT_CONTEXT =
            new ThreadLocal<EGLContext>() {
                @Override
                protected EGLContext initialValue() {
                    return EGL_NO_CONTEXT;
                }
            };
    private static final ThreadLocal<EGLSurface> CURRENT_DRAW =
            new ThreadLocal<EGLSurface>() {
                @Override
                protected EGLSurface initialValue() {
                    return EGL_NO_SURFACE;
                }
            };
    private static final ThreadLocal<EGLSurface> CURRENT_READ =
            new ThreadLocal<EGLSurface>() {
                @Override
                protected EGLSurface initialValue() {
                    return EGL_NO_SURFACE;
                }
            };

    private EGL14() {}

    private static EGL10 egl() {
        return (EGL10) javax.microedition.khronos.egl.EGLContext.getEGL();
    }

    private static javax.microedition.khronos.egl.EGLDisplay hostDisplay(EGLDisplay display) {
        if (!DISPLAY.equals(display)) return null;
        return egl().eglGetDisplay(EGL10.EGL_DEFAULT_DISPLAY);
    }

    private static int[] sliceAttribs(int[] attribs, int offset) {
        if (attribs == null) return null;
        if (offset < 0 || offset > attribs.length) {
            throw new IllegalArgumentException("offset out of bounds");
        }
        if (offset == 0) return attribs;
        int[] sliced = new int[attribs.length - offset];
        System.arraycopy(attribs, offset, sliced, 0, sliced.length);
        return sliced;
    }

    private static EGLConfig wrapConfig(javax.microedition.khronos.egl.EGLConfig hostConfig) {
        if (hostConfig == null) return null;
        synchronized (LOCK) {
            EGLConfig existing = CONFIG_WRAPPERS.get(hostConfig);
            if (existing != null) return existing;
            long id = NEXT.getAndIncrement();
            EGLConfig wrapped = new EGLConfig(id);
            CONFIGS_BY_ID.put(id, hostConfig);
            CONFIG_WRAPPERS.put(hostConfig, wrapped);
            return wrapped;
        }
    }

    private static javax.microedition.khronos.egl.EGLConfig unwrapConfig(EGLConfig config) {
        if (config == null) return null;
        synchronized (LOCK) {
            return CONFIGS_BY_ID.get(config.getNativeHandle());
        }
    }

    private static javax.microedition.khronos.egl.EGLContext unwrapContext(EGLContext context) {
        if (context == null || EGL_NO_CONTEXT.equals(context)) return EGL10.EGL_NO_CONTEXT;
        synchronized (LOCK) {
            return CONTEXTS.get(context.getNativeHandle());
        }
    }

    private static javax.microedition.khronos.egl.EGLSurface unwrapSurface(EGLSurface surface) {
        if (surface == null || EGL_NO_SURFACE.equals(surface)) return EGL10.EGL_NO_SURFACE;
        synchronized (LOCK) {
            return SURFACES.get(surface.getNativeHandle());
        }
    }

    public static EGLDisplay eglGetDisplay(int displayId) {
        if (displayId != EGL_DEFAULT_DISPLAY) return EGL_NO_DISPLAY;
        javax.microedition.khronos.egl.EGLDisplay d =
                egl().eglGetDisplay(EGL10.EGL_DEFAULT_DISPLAY);
        return d == null || d == EGL10.EGL_NO_DISPLAY ? EGL_NO_DISPLAY : DISPLAY;
    }

    public static boolean eglInitialize(
            EGLDisplay display, int[] major, int majorOffset, int[] minor, int minorOffset) {
        javax.microedition.khronos.egl.EGLDisplay d = hostDisplay(display);
        if (d == null) return false;
        int[] version = new int[2];
        if (!egl().eglInitialize(d, version)) return false;
        if (major != null && majorOffset >= 0 && majorOffset < major.length) {
            major[majorOffset] = version[0];
        }
        if (minor != null && minorOffset >= 0 && minorOffset < minor.length) {
            minor[minorOffset] = version[1];
        }
        return true;
    }

    public static boolean eglTerminate(EGLDisplay display) {
        javax.microedition.khronos.egl.EGLDisplay d = hostDisplay(display);
        return d != null && egl().eglTerminate(d);
    }

    public static int eglGetError() {
        return egl().eglGetError();
    }

    public static String eglQueryString(EGLDisplay display, int name) {
        javax.microedition.khronos.egl.EGLDisplay d = hostDisplay(display);
        return d == null ? "" : egl().eglQueryString(d, name);
    }

    public static boolean eglGetConfigs(
            EGLDisplay display,
            EGLConfig[] configs,
            int configsOffset,
            int configSize,
            int[] numConfig,
            int numConfigOffset) {
        return eglChooseConfig(
                display, null, 0, configs, configsOffset, configSize, numConfig, numConfigOffset);
    }

    public static boolean eglChooseConfig(
            EGLDisplay display,
            int[] attributes,
            int attributesOffset,
            EGLConfig[] configs,
            int configsOffset,
            int configSize,
            int[] count,
            int countOffset) {
        javax.microedition.khronos.egl.EGLDisplay d = hostDisplay(display);
        if (d == null
                || count == null
                || countOffset < 0
                || countOffset >= count.length
                || configsOffset < 0
                || configSize < 0) {
            return false;
        }
        int capacity =
                configs == null ? 0 : Math.min(configSize, Math.max(0, configs.length - configsOffset));
        javax.microedition.khronos.egl.EGLConfig[] kConfigs =
                configs == null ? null : new javax.microedition.khronos.egl.EGLConfig[capacity];
        int[] num = new int[1];
        if (!egl().eglChooseConfig(d, sliceAttribs(attributes, attributesOffset), kConfigs, capacity, num)) {
            return false;
        }
        if (configs != null && kConfigs != null) {
            int n = Math.min(num[0], kConfigs.length);
            for (int i = 0; i < n; i++) {
                configs[configsOffset + i] = wrapConfig(kConfigs[i]);
            }
        }
        count[countOffset] = num[0];
        return true;
    }

    public static boolean eglGetConfigAttrib(
            EGLDisplay display, EGLConfig config, int attribute, int[] value, int offset) {
        javax.microedition.khronos.egl.EGLDisplay d = hostDisplay(display);
        javax.microedition.khronos.egl.EGLConfig kConfig = unwrapConfig(config);
        if (d == null
                || kConfig == null
                || value == null
                || offset < 0
                || offset >= value.length) {
            return false;
        }
        int[] out = new int[1];
        if (!egl().eglGetConfigAttrib(d, kConfig, attribute, out)) return false;
        value[offset] = out[0];
        return true;
    }

    public static EGLContext eglCreateContext(
            EGLDisplay display,
            EGLConfig config,
            EGLContext share,
            int[] attributes,
            int offset) {
        javax.microedition.khronos.egl.EGLDisplay d = hostDisplay(display);
        javax.microedition.khronos.egl.EGLConfig kConfig = unwrapConfig(config);
        javax.microedition.khronos.egl.EGLContext kShare = unwrapContext(share);
        if (d == null || kConfig == null || kShare == null) return EGL_NO_CONTEXT;
        javax.microedition.khronos.egl.EGLContext kCtx =
                egl().eglCreateContext(d, kConfig, kShare, sliceAttribs(attributes, offset));
        if (kCtx == null || kCtx == EGL10.EGL_NO_CONTEXT) return EGL_NO_CONTEXT;
        long id = NEXT.getAndIncrement();
        synchronized (LOCK) {
            CONTEXTS.put(id, kCtx);
        }
        return new EGLContext(id);
    }

    public static EGLSurface eglCreatePbufferSurface(
            EGLDisplay display, EGLConfig config, int[] attributes, int offset) {
        javax.microedition.khronos.egl.EGLDisplay d = hostDisplay(display);
        javax.microedition.khronos.egl.EGLConfig kConfig = unwrapConfig(config);
        if (d == null || kConfig == null) return EGL_NO_SURFACE;
        javax.microedition.khronos.egl.EGLSurface kSurf =
                egl().eglCreatePbufferSurface(d, kConfig, sliceAttribs(attributes, offset));
        if (kSurf == null || kSurf == EGL10.EGL_NO_SURFACE) return EGL_NO_SURFACE;
        long id = NEXT.getAndIncrement();
        synchronized (LOCK) {
            SURFACES.put(id, kSurf);
        }
        return new EGLSurface(id);
    }

    public static EGLSurface eglCreateWindowSurface(
            EGLDisplay display, EGLConfig config, Object window, int[] attributes, int offset) {
        javax.microedition.khronos.egl.EGLDisplay d = hostDisplay(display);
        javax.microedition.khronos.egl.EGLConfig kConfig = unwrapConfig(config);
        if (d == null || kConfig == null) return EGL_NO_SURFACE;
        javax.microedition.khronos.egl.EGLSurface kSurf =
                egl().eglCreateWindowSurface(d, kConfig, window, sliceAttribs(attributes, offset));
        if (kSurf == null || kSurf == EGL10.EGL_NO_SURFACE) return EGL_NO_SURFACE;
        long id = NEXT.getAndIncrement();
        synchronized (LOCK) {
            SURFACES.put(id, kSurf);
        }
        return new EGLSurface(id);
    }

    public static boolean eglDestroyContext(EGLDisplay display, EGLContext context) {
        javax.microedition.khronos.egl.EGLDisplay d = hostDisplay(display);
        if (d == null || context == null || EGL_NO_CONTEXT.equals(context)) return false;
        javax.microedition.khronos.egl.EGLContext kCtx;
        synchronized (LOCK) {
            kCtx = CONTEXTS.remove(context.getNativeHandle());
        }
        if (kCtx == null) return false;
        boolean ok = egl().eglDestroyContext(d, kCtx);
        if (context.equals(CURRENT_CONTEXT.get())) {
            CURRENT_CONTEXT.set(EGL_NO_CONTEXT);
            CURRENT_DISPLAY.set(EGL_NO_DISPLAY);
        }
        return ok;
    }

    public static boolean eglDestroySurface(EGLDisplay display, EGLSurface surface) {
        javax.microedition.khronos.egl.EGLDisplay d = hostDisplay(display);
        if (d == null || surface == null || EGL_NO_SURFACE.equals(surface)) return false;
        javax.microedition.khronos.egl.EGLSurface kSurf;
        synchronized (LOCK) {
            kSurf = SURFACES.remove(surface.getNativeHandle());
        }
        if (kSurf == null) return false;
        boolean ok = egl().eglDestroySurface(d, kSurf);
        if (surface.equals(CURRENT_DRAW.get())) {
            CURRENT_DRAW.set(EGL_NO_SURFACE);
            CURRENT_READ.set(EGL_NO_SURFACE);
            CURRENT_CONTEXT.set(EGL_NO_CONTEXT);
            CURRENT_DISPLAY.set(EGL_NO_DISPLAY);
        }
        return ok;
    }

    public static EGLContext eglGetCurrentContext() {
        return CURRENT_CONTEXT.get();
    }

    public static EGLDisplay eglGetCurrentDisplay() {
        return CURRENT_DISPLAY.get();
    }

    public static EGLSurface eglGetCurrentSurface(int readdraw) {
        if (readdraw == EGL_READ) return CURRENT_READ.get();
        if (readdraw == EGL_DRAW) return CURRENT_DRAW.get();
        return EGL_NO_SURFACE;
    }

    public static boolean eglMakeCurrent(
            EGLDisplay display, EGLSurface draw, EGLSurface read, EGLContext context) {
        javax.microedition.khronos.egl.EGLDisplay d = hostDisplay(display);
        if (d == null) return false;
        boolean release =
                (draw == null || EGL_NO_SURFACE.equals(draw))
                        && (read == null || EGL_NO_SURFACE.equals(read))
                        && (context == null || EGL_NO_CONTEXT.equals(context));
        if (release) {
            boolean ok =
                    egl().eglMakeCurrent(
                            d, EGL10.EGL_NO_SURFACE, EGL10.EGL_NO_SURFACE, EGL10.EGL_NO_CONTEXT);
            if (ok) {
                CURRENT_DISPLAY.set(EGL_NO_DISPLAY);
                CURRENT_DRAW.set(EGL_NO_SURFACE);
                CURRENT_READ.set(EGL_NO_SURFACE);
                CURRENT_CONTEXT.set(EGL_NO_CONTEXT);
            }
            return ok;
        }
        javax.microedition.khronos.egl.EGLSurface kDraw = unwrapSurface(draw);
        javax.microedition.khronos.egl.EGLSurface kRead = unwrapSurface(read);
        javax.microedition.khronos.egl.EGLContext kCtx = unwrapContext(context);
        if (kDraw == null || kRead == null || kCtx == null) return false;
        if (!egl().eglMakeCurrent(d, kDraw, kRead, kCtx)) return false;
        CURRENT_DISPLAY.set(display);
        CURRENT_DRAW.set(draw);
        CURRENT_READ.set(read);
        CURRENT_CONTEXT.set(context);
        return true;
    }

    public static boolean eglQuerySurface(
            EGLDisplay display, EGLSurface surface, int attribute, int[] value, int offset) {
        javax.microedition.khronos.egl.EGLDisplay d = hostDisplay(display);
        javax.microedition.khronos.egl.EGLSurface kSurf = unwrapSurface(surface);
        if (d == null
                || kSurf == null
                || value == null
                || offset < 0
                || offset >= value.length) {
            return false;
        }
        int[] out = new int[1];
        if (!egl().eglQuerySurface(d, kSurf, attribute, out)) return false;
        value[offset] = out[0];
        return true;
    }

    public static boolean eglReleaseThread() {
        javax.microedition.khronos.egl.EGLDisplay d = egl().eglGetDisplay(EGL10.EGL_DEFAULT_DISPLAY);
        egl().eglMakeCurrent(
                d, EGL10.EGL_NO_SURFACE, EGL10.EGL_NO_SURFACE, EGL10.EGL_NO_CONTEXT);
        CURRENT_DISPLAY.remove();
        CURRENT_DRAW.remove();
        CURRENT_READ.remove();
        CURRENT_CONTEXT.remove();
        return true;
    }

    public static boolean eglSwapBuffers(EGLDisplay display, EGLSurface surface) {
        javax.microedition.khronos.egl.EGLDisplay d = hostDisplay(display);
        javax.microedition.khronos.egl.EGLSurface kSurf = unwrapSurface(surface);
        return d != null && kSurf != null && egl().eglSwapBuffers(d, kSurf);
    }

    public static boolean eglWaitGL() {
        return egl().eglWaitGL();
    }

    public static boolean eglWaitNative(int engine, Object bindTarget) {
        return egl().eglWaitNative(engine, bindTarget);
    }
}

// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime;

/** Optional per-render-thread counters. Never retain app content or draw objects. */
public final class AnimationProfile {
    private static final boolean ENABLED = "1".equals(System.getenv("SHIRAZ_ANIMATION_PROFILE"));
    private static final boolean TEXT = ENABLED && "1".equals(System.getenv("SHIRAZ_PROFILE_TEXT"));
    private static final boolean GRAPHICS = ENABLED && "1".equals(System.getenv("SHIRAZ_PROFILE_GRAPHICS"));
    private static final ThreadLocal<AnimationProfile> LOCAL = new ThreadLocal<AnimationProfile>() {
        protected AnimationProfile initialValue() { return new AnimationProfile(); }
    };
    private AnimationProfile() {}

    // Explicit, package-scoped ART sampling. Stop shortly after the first
    // transition, including when a launcher later terminates the process.
    private static boolean tracing;
    private static long samplingDeadline, navigationEnd;
    static void startSampling(String[] args) {
        if (!ENABLED || args.length!=9 || !args[0].equals(System.getenv("SHIRAZ_PROFILE_FIRST_NAV"))
                || "1".equals(System.getenv("SHIRAZ_PROFILE_METHODS"))
                || "1".equals(System.getenv("SHIRAZ_PROFILE_RESIZE"))) return;
        try {
            java.io.File cache = new java.io.File(args[6],"cache");
            if (!cache.isDirectory() && !cache.mkdirs()) return;
            java.io.File file = java.io.File.createTempFile("shiraz-startup-", ".trace", cache);
            long now = System.nanoTime();
            dalvik.system.VMDebug.startMethodTracing(file.getAbsolutePath(),8*1024*1024,0,true,1000);
            tracing=true;
            samplingDeadline=now+30000000000L;
            System.err.println("SHIRAZ_MOTION event=sampling t_us="+now/1000);
        } catch (java.io.IOException | RuntimeException | LinkageError failure) {
            System.err.println("SHIRAZ_SAMPLING unavailable");
        }
    }
    static void sampleFrame(boolean launch) {
        if (!tracing) return;
        long now = System.nanoTime();
        if (launch && navigationEnd==0) navigationEnd=now+600000000L;
        if (now>=samplingDeadline || (navigationEnd!=0 && now>=navigationEnd)) stopSampling();
    }
    static void stopSampling() {
        if (!tracing) return;
        tracing=false;
        navigationEnd=0;
        try {
            dalvik.system.VMDebug.stopMethodTracing();
            System.err.println("SHIRAZ_MOTION event=sampled t_us="+System.nanoTime()/1000);
        } catch (RuntimeException | LinkageError failure) {
            System.err.println("SHIRAZ_SAMPLING stop_failed");
        }
    }

    public static AnimationProfile text() { return TEXT ? LOCAL.get() : null; }
    public static AnimationProfile graphics() { return GRAPHICS ? LOCAL.get() : null; }
    private int measures, shapes, uncached, layouts, lines, narrow;
    private int uploads, flushes, copies, decodes, decodeWidth, decodeHeight, scaledWidth, scaledHeight;
    private int uploadWidth, uploadHeight;
    private long decodeNs, scaleNs, largestDecode;
    private long measureNs, longest, uploadNs, uploadPixels, flushNs, flushPixels, copyNs, copyPixels;

    public void measure() { measures++; }
    public void shape(long elapsed, boolean bypass) {
        shapes++;
        if (bypass) uncached++;
        measureNs += elapsed;
        longest = Math.max(longest, elapsed);
    }
    public static void layout(int width, int lines, float em) {
        if (!TEXT) return;
        AnimationProfile p = LOCAL.get();
        p.layouts++;
        p.lines += lines;
        if (width <= em) p.narrow += lines;
    }
    public void upload(int width, int height, long elapsed) {
        if ((long)width*height > (long)uploadWidth*uploadHeight) {
            uploadWidth = width;
            uploadHeight = height;
        }
        uploads++;
        uploadPixels += (long) width * height;
        uploadNs += elapsed;
    }
    public void decode(int width, int height, int targetWidth, int targetHeight, long decode, long scale) {
        decodes++;
        decodeNs += decode;
        scaleNs += scale;
        if (decode + scale > largestDecode) {
            largestDecode = decode + scale;
            decodeWidth = width;
            decodeHeight = height;
            scaledWidth = targetWidth;
            scaledHeight = targetHeight;
        }
    }
    public void flush(int width, int height, long elapsed) {
        flushes++;
        flushPixels += (long) width * height;
        flushNs += elapsed;
    }
    public void copy(int width, int height, long elapsed) {
        copies++;
        copyPixels += (long) width * height;
        copyNs += elapsed;
    }
    static void beginFrame() {
        if (!TEXT && !GRAPHICS) return;
        AnimationProfile p = LOCAL.get();
        p.measures = p.shapes = p.uncached = p.layouts = p.lines = p.narrow = 0;
        p.uploads = p.flushes = p.copies = 0;
        p.decodes = p.uploadWidth = p.uploadHeight = 0;
        p.decodeNs = p.scaleNs = p.largestDecode = 0;
        p.measureNs = p.longest = p.uploadNs = p.uploadPixels = 0;
        p.flushNs = p.flushPixels = p.copyNs = p.copyPixels = 0;
    }
    static String samples() {
        if (!TEXT && !GRAPHICS) return "";
        AnimationProfile p = LOCAL.get();
        String result = "";
        if (p.measures != 0 || p.layouts != 0)
            result += " measures=" + p.measures + " shapes=" + p.shapes + " uncached=" + p.uncached
                + " measure_us=" + p.measureNs/1000 + " max_measure_us=" + p.longest/1000
                + " layouts=" + p.layouts + " lines=" + p.lines + " narrow_lines=" + p.narrow;
        if (p.decodes != 0)
            result += " decodes=" + p.decodes + " decode_us=" + p.decodeNs/1000 + " scale_us=" + p.scaleNs/1000
                + " decode_w=" + p.decodeWidth + " decode_h=" + p.decodeHeight
                + " scaled_w=" + p.scaledWidth + " scaled_h=" + p.scaledHeight;
        if (p.uploads != 0 || p.flushes != 0 || p.copies != 0)
            result += " uploads=" + p.uploads + " upload_pixels=" + p.uploadPixels + " upload_us=" + p.uploadNs/1000
                + " upload_w=" + p.uploadWidth + " upload_h=" + p.uploadHeight
                + " flushes=" + p.flushes + " flush_pixels=" + p.flushPixels + " flush_us=" + p.flushNs/1000
                + " copies=" + p.copies + " copy_pixels=" + p.copyPixels + " copy_us=" + p.copyNs/1000;
        return result;
    }
}

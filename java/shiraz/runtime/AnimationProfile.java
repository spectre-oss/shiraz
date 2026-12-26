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

    public static AnimationProfile text() { return TEXT ? LOCAL.get() : null; }
    public static AnimationProfile graphics() { return GRAPHICS ? LOCAL.get() : null; }
    private int measures, shapes, uncached, layouts, lines, narrow;
    private int uploads, flushes, copies;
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
        uploads++;
        uploadPixels += (long) width * height;
        uploadNs += elapsed;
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
        if (p.uploads != 0 || p.flushes != 0 || p.copies != 0)
            result += " uploads=" + p.uploads + " upload_pixels=" + p.uploadPixels + " upload_us=" + p.uploadNs/1000
                + " flushes=" + p.flushes + " flush_pixels=" + p.flushPixels + " flush_us=" + p.flushNs/1000
                + " copies=" + p.copies + " copy_pixels=" + p.copyPixels + " copy_us=" + p.copyNs/1000;
        return result;
    }
}

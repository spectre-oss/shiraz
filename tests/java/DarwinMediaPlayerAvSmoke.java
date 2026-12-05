// SPDX-License-Identifier: GPL-3.0-only
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.PixelFormat;
import android.media.MediaExtractor;
import android.media.MediaFormat;
import android.media.MediaPlayer;
import android.os.Looper;
import android.view.Surface;
import android.view.SurfaceHolder;
import java.io.File;
import java.io.IOException;
import java.lang.reflect.InvocationHandler;
import java.lang.reflect.Method;
import java.lang.reflect.Proxy;
import java.nio.ByteBuffer;
import java.util.LinkedHashSet;
import java.util.Set;

/** Verifies synchronized A/V MP4 extraction and MediaPlayer Surface playback on macOS. */
public final class DarwinMediaPlayerAvSmoke {
    private static void check(boolean cond, String message) {
        if (!cond) {
            throw new AssertionError(message);
        }
    }

    private static String sampleSurfaceColor(Surface surface, int w, int h) {
        Bitmap bmp = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888);
        Canvas canvas = new Canvas(bmp);
        surface.shirazDraw(canvas, w, h);
        int px = bmp.getPixel(w / 2, h / 2);
        canvas.setBitmap(null);
        bmp.recycle();
        int r = (px >>> 16) & 0xFF;
        int g = (px >>> 8) & 0xFF;
        int b = px & 0xFF;
        if (r > 180 && g < 80 && b < 80) {
            return "R";
        }
        if (g > 180 && r < 80 && b < 80) {
            return "G";
        }
        if (b > 180 && r < 80 && g < 80) {
            return "B";
        }
        return null;
    }

    private static void verifyExtractor(String path) throws Exception {
        MediaExtractor ex = new MediaExtractor();
        try {
            ex.setDataSource(path);
            check(ex.getTrackCount() == 2, "Expected 2 tracks in av_sync.mp4, got " + ex.getTrackCount());
            int videoTrack = -1;
            int audioTrack = -1;
            for (int i = 0; i < ex.getTrackCount(); i++) {
                MediaFormat fmt = ex.getTrackFormat(i);
                String mime = fmt.getString(MediaFormat.KEY_MIME);
                if ("video/avc".equals(mime)) {
                    videoTrack = i;
                    check(fmt.getInteger(MediaFormat.KEY_WIDTH) == 160, "Video width must be 160");
                    check(fmt.getInteger(MediaFormat.KEY_HEIGHT) == 120, "Video height must be 120");
                    ByteBuffer csd = fmt.getByteBuffer("csd-0");
                    check(csd != null && csd.remaining() >= 7 && csd.get(csd.position()) == 1,
                            "Video track missing avcC csd-0 box");
                } else if ("audio/mp4a-latm".equals(mime)) {
                    audioTrack = i;
                    check(fmt.getInteger(MediaFormat.KEY_SAMPLE_RATE) == 44100, "Audio rate must be 44100");
                    check(fmt.getInteger(MediaFormat.KEY_CHANNEL_COUNT) == 1, "Audio channels must be 1");
                    ByteBuffer csd = fmt.getByteBuffer("csd-0");
                    check(csd != null && csd.remaining() >= 2, "Audio track missing esds csd-0 config");
                }
            }
            check(videoTrack >= 0 && audioTrack >= 0, "Expected video/avc + audio/mp4a-latm tracks");
            ex.selectTrack(videoTrack);
            ByteBuffer sample = ByteBuffer.allocate(256 * 1024);
            int videoCount = 0;
            while (ex.getSampleTrackIndex() >= 0) {
                sample.clear();
                int n = ex.readSampleData(sample, 0);
                if (n > 0) {
                    videoCount++;
                }
                if (!ex.advance()) {
                    break;
                }
            }
            check(videoCount == 12, "Expected 12 H.264 samples, got " + videoCount);
        } finally {
            ex.release();
        }
    }

    public static void main(String[] args) throws Exception {
        Looper.prepareMainLooper();
        File fixtureDir = new File("build/darwin-playback-fixture");
        String avPath = new File(fixtureDir, "av_sync.mp4").getAbsolutePath();
        String videoOnlyPath = new File(fixtureDir, "video_only.mp4").getAbsolutePath();

        verifyExtractor(avPath);

        Surface surface = new Surface();
        surface.shirazConfigure(160, 120, PixelFormat.RGBA_8888);

        final int[] videoSize = {0, 0, 0};
        final int[] infoRenderStart = {0};
        final int[] completions = {0};
        final int[] seeks = {0};

        MediaPlayer player = new MediaPlayer();
        try {
            player.setOnVideoSizeChangedListener(new MediaPlayer.OnVideoSizeChangedListener() {
                @Override
                public void onVideoSizeChanged(MediaPlayer mp, int width, int height) {
                    videoSize[0] = width;
                    videoSize[1] = height;
                    videoSize[2]++;
                }
            });
            player.setOnInfoListener(new MediaPlayer.OnInfoListener() {
                @Override
                public boolean onInfo(MediaPlayer mp, int what, int extra) {
                    if (what == MediaPlayer.MEDIA_INFO_VIDEO_RENDERING_START) {
                        infoRenderStart[0]++;
                    }
                    return true;
                }
            });
            player.setOnCompletionListener(new MediaPlayer.OnCompletionListener() {
                @Override
                public void onCompletion(MediaPlayer mp) {
                    completions[0]++;
                }
            });
            player.setOnSeekCompleteListener(new MediaPlayer.OnSeekCompleteListener() {
                @Override
                public void onSeekComplete(MediaPlayer mp) {
                    seeks[0]++;
                }
            });
            player.setOnErrorListener(new MediaPlayer.OnErrorListener() {
                @Override
                public boolean onError(MediaPlayer mp, int what, int extra) {
                    throw new AssertionError("MediaPlayer error what=" + what + " extra=" + extra);
                }
            });

            player.setSurface(surface);
            player.setDataSource(avPath);
            player.setVolume(0.0f, 0.0f);
            player.prepare();
            Looper.myLooper().shirazDispatchDue(100);

            check(player.getVideoWidth() == 160 && player.getVideoHeight() == 120,
                    "Unexpected video dimensions: " + player.getVideoWidth() + "x" + player.getVideoHeight());
            check(videoSize[2] >= 1 && videoSize[0] == 160 && videoSize[1] == 120,
                    "OnVideoSizeChangedListener not delivered with 160x120");
            check(player.getDuration() >= 450 && player.getDuration() <= 1000,
                    "Unexpected A/V duration ms: " + player.getDuration());
            MediaPlayer.TrackInfo[] tracks = player.getTrackInfo();
            check(tracks.length == 2
                            && tracks[0].getTrackType() == MediaPlayer.TrackInfo.MEDIA_TRACK_TYPE_VIDEO
                            && tracks[1].getTrackType() == MediaPlayer.TrackInfo.MEDIA_TRACK_TYPE_AUDIO,
                    "Expected video + audio TrackInfo entries, got " + tracks.length);

            Set<String> seenColors = new LinkedHashSet<String>();
            long startMs = System.currentTimeMillis();
            player.start();
            long deadline = startMs + 6000L;
            while (completions[0] == 0 && System.currentTimeMillis() < deadline) {
                String c = sampleSurfaceColor(surface, 160, 120);
                if (c != null) {
                    seenColors.add(c);
                }
                Thread.sleep(20);
                Looper.myLooper().shirazDispatchDue(100);
            }
            long elapsedMs = System.currentTimeMillis() - startMs;
            Looper.myLooper().shirazDispatchDue(100);
            String finalColor = sampleSurfaceColor(surface, 160, 120);
            if (finalColor != null) {
                seenColors.add(finalColor);
            }
            check(completions[0] == 1, "Initial A/V playback completion missing");
            check(infoRenderStart[0] >= 1, "MEDIA_INFO_VIDEO_RENDERING_START not delivered");
            check(seenColors.size() >= 2, "Expected >=2 distinct rendered frame colors, saw " + seenColors);
            check(elapsedMs >= 300L && elapsedMs < 6000L, "Expected real A/V clock pacing, elapsedMs=" + elapsedMs);

            // Seek to 400 ms (Blue segment: frames 8..11) and verify playback + Blue color.
            Set<String> seekColors = new LinkedHashSet<String>();
            player.seekTo(400);
            player.start();
            deadline = System.currentTimeMillis() + 5000L;
            while (completions[0] < 2 && System.currentTimeMillis() < deadline) {
                String c = sampleSurfaceColor(surface, 160, 120);
                if (c != null) {
                    seekColors.add(c);
                }
                Thread.sleep(20);
                Looper.myLooper().shirazDispatchDue(100);
            }
            String afterSeekColor = sampleSurfaceColor(surface, 160, 120);
            if (afterSeekColor != null) {
                seekColors.add(afterSeekColor);
            }
            check(seeks[0] >= 1 && completions[0] == 2, "Seek completion missing");
            check(seekColors.contains("B"), "Expected Blue frame after seekTo(400), saw " + seekColors);

            // Verify pause/resume lifecycle during A/V playback.
            player.seekTo(0);
            player.start();
            Thread.sleep(100);
            player.pause();
            check(!player.isPlaying(), "Player still playing after pause()");
            player.start();
            deadline = System.currentTimeMillis() + 5000L;
            while (completions[0] < 3 && System.currentTimeMillis() < deadline) {
                Thread.sleep(20);
                Looper.myLooper().shirazDispatchDue(100);
            }
            check(completions[0] == 3, "Resume after pause completion missing");
        } finally {
            player.release();
        }

        // Verify video-only MP4 playback on Surface.
        final int[] videoOnlyDone = {0};
        MediaPlayer videoOnly = new MediaPlayer();
        try {
            videoOnly.setOnCompletionListener(new MediaPlayer.OnCompletionListener() {
                @Override
                public void onCompletion(MediaPlayer mp) {
                    videoOnlyDone[0]++;
                }
            });
            videoOnly.setOnErrorListener(new MediaPlayer.OnErrorListener() {
                @Override
                public boolean onError(MediaPlayer mp, int what, int extra) {
                    throw new AssertionError("Video-only error what=" + what);
                }
            });
            videoOnly.setSurface(surface);
            videoOnly.setDataSource(videoOnlyPath);
            videoOnly.prepare();
            MediaPlayer.TrackInfo[] voTracks = videoOnly.getTrackInfo();
            check(voTracks.length == 1
                            && voTracks[0].getTrackType() == MediaPlayer.TrackInfo.MEDIA_TRACK_TYPE_VIDEO,
                    "Expected 1 video TrackInfo for video_only.mp4");
            Set<String> voColors = new LinkedHashSet<String>();
            videoOnly.start();
            long voDeadline = System.currentTimeMillis() + 5000L;
            while (videoOnlyDone[0] == 0 && System.currentTimeMillis() < voDeadline) {
                String c = sampleSurfaceColor(surface, 160, 120);
                if (c != null) {
                    voColors.add(c);
                }
                Thread.sleep(20);
                Looper.myLooper().shirazDispatchDue(100);
            }
            check(videoOnlyDone[0] == 1 && voColors.size() >= 2,
                    "Video-only playback failed: done=" + videoOnlyDone[0] + " colors=" + voColors);
        } finally {
            videoOnly.release();
        }

        // Null Surface from SurfaceHolder must still fail explicitly on prepare().
        MediaPlayer badSurface = new MediaPlayer();
        try {
            badSurface.setDataSource(avPath);
            SurfaceHolder nullHolder = (SurfaceHolder) Proxy.newProxyInstance(
                    DarwinMediaPlayerAvSmoke.class.getClassLoader(),
                    new Class<?>[] {SurfaceHolder.class},
                    new InvocationHandler() {
                        @Override
                        public Object invoke(Object proxy, Method method, Object[] values) {
                            return null;
                        }
                    });
            badSurface.setDisplay(nullHolder);
            boolean rejected = false;
            try {
                badSurface.prepare();
            } catch (IOException expected) {
                rejected = true;
            }
            check(rejected, "Expected IOException for null SurfaceHolder surface");
        } finally {
            badSurface.release();
        }

        surface.release();
        Looper.shirazShutdownMain();
        System.out.println("DARWIN_MEDIA_PLAYER_AV_OK");
    }
}

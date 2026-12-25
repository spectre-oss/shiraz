// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime;

import android.app.Application;
import android.content.Context;
import android.content.ContextWrapper;
import android.media.metrics.MediaMetricsManager;
import android.media.metrics.PlaybackSession;
import android.os.Looper;
import java.io.File;
import java.util.Properties;

public final class MediaMetricsServiceSmoke {
    public static void main(String[] args) {
        Looper.prepareMainLooper();
        String name = "org.shiraz.metrics";
        File data = new File(args[0]);
        Properties metadata = new Properties();
        metadata.setProperty("package", name);
        Context context = new ContextWrapper(new ActivityRunner.HostContext(
                name, data, new HostStorage(data, name), new Application(), metadata, 360, 640, 320));
        MediaMetricsManager manager = context.getSystemService(MediaMetricsManager.class);
        if (manager == null || manager != context.getSystemService("media_metrics")) {
            throw new AssertionError("Typed and named service lookup must share a manager");
        }
        try (PlaybackSession first = manager.createPlaybackSession();
             PlaybackSession second = manager.createPlaybackSession()) {
            if (first.getSessionId().getStringId().isEmpty()
                    || first.getSessionId().equals(second.getSessionId())) {
                throw new AssertionError("Expected distinct playback sessions");
            }
        }
        System.out.println("MEDIA_METRICS_SERVICE_OK");
    }
}

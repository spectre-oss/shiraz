// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime;

/** Native handles remain private to consent-enforcing Java capture owners. */
public final class NativeCapture {
    private NativeCapture() {}

    static {
        System.loadLibrary("shiraz-capture");
    }

    public static native long microphoneOpen(int sampleRate, int channels);

    public static native int microphoneRead(long handle, byte[] bytes, int offset, int length);

    public static native long[] microphoneTimestamp(long handle);

    public static native long cameraOpen();

    public static int cameraCount() { return cameraCount(false) > 0 ? 1 : 0; }

    // Zero means unavailable, one usable, two waiting for the desktop's approval.
    // Only the foreground permission dialog may initiate interactive approval.
    static native int cameraCount(boolean approve);

    public static native int[] cameraFrame(long handle);

    public static native int[] cameraSnapshot(long handle);

    public static native int[] cameraSize(long handle);

    public static native long aacOpen(int sampleRate, int channels, int bitrate);

    public static native byte[] aacEncode(long handle, byte[] pcm);

    public static native boolean opusEncAvailable();

    public static native long opusEncOpen(int sampleRate, int channels, int bitrate);

    public static native byte[] opusEncStart(long handle);

    public static native byte[] opusEncEncode(long handle, byte[] pcm, int length);

    public static native byte[] opusEncFinish(long handle);

    public static native boolean vorbisEncAvailable();

    public static native long vorbisEncOpen(int sampleRate, int channels, int bitrate);

    public static native byte[] vorbisEncStart(long handle);

    public static native byte[] vorbisEncEncode(long handle, byte[] pcm, int length);

    public static native byte[] vorbisEncFinish(long handle);

    public static native boolean webmOpusEncAvailable();

    public static native long webmOpusEncOpen(int sampleRate, int channels, int bitrate);

    public static native byte[] webmOpusEncStart(long handle);

    public static native byte[] webmOpusEncEncode(long handle, byte[] pcm, int length);

    public static native byte[] webmOpusEncFinish(long handle);

    public static native boolean amrNbEncAvailable();

    public static native boolean amrWbEncAvailable();

    public static native long amrNbEncOpen(int sampleRate, int channels, int bitrate);

    public static native byte[] amrNbEncStart(long handle);

    public static native byte[] amrNbEncEncode(long handle, byte[] pcm, int length);

    public static native byte[] amrNbEncFinish(long handle);

    public static native boolean isRevoked(long handle);

    public static native void close(long handle);
}

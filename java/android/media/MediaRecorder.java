// SPDX-License-Identifier: GPL-3.0-only
package android.media;

import android.content.Context;
import android.media.metrics.LogSessionId;
import android.os.Handler;
import android.os.Looper;
import android.os.ParcelFileDescriptor;
import android.os.PersistableBundle;
import java.io.*;
import java.nio.ByteBuffer;
import java.util.Collections;
import java.util.List;
import java.util.Objects;
import java.util.concurrent.Executor;
import shiraz.runtime.NativeCapture;

/** Foreground-consent audio recording through the host PCM/AAC/Ogg-Opus bridges. */
public class MediaRecorder implements AudioRouting, AudioRecordingMonitor, MicrophoneDirection {
    public static final int MEDIA_RECORDER_ERROR_UNKNOWN = 1, MEDIA_ERROR_SERVER_DIED = 100;
    public static final int MEDIA_RECORDER_INFO_UNKNOWN = 1,
            MEDIA_RECORDER_INFO_MAX_DURATION_REACHED = 800,
            MEDIA_RECORDER_INFO_MAX_FILESIZE_REACHED = 801,
            MEDIA_RECORDER_INFO_MAX_FILESIZE_APPROACHING = 802,
            MEDIA_RECORDER_INFO_NEXT_OUTPUT_FILE_STARTED = 803;

    public static final class AudioSource {
        public static final int DEFAULT = 0, MIC = 1, VOICE_UPLINK = 2, VOICE_DOWNLINK = 3,
                VOICE_CALL = 4, CAMCORDER = 5, VOICE_RECOGNITION = 6, VOICE_COMMUNICATION = 7,
                REMOTE_SUBMIX = 8, UNPROCESSED = 9, VOICE_PERFORMANCE = 10;

        private AudioSource() {}
    }

    public static final class AudioEncoder {
        public static final int DEFAULT = 0, AMR_NB = 1, AMR_WB = 2, AAC = 3, HE_AAC = 4,
                AAC_ELD = 5, VORBIS = 6, OPUS = 7;

        private AudioEncoder() {}
    }

    public static final class OutputFormat {
        public static final int DEFAULT = 0, THREE_GPP = 1, MPEG_4 = 2, RAW_AMR = 3, AMR_NB = 3,
                AMR_WB = 4, AAC_ADTS = 6, MPEG_2_TS = 8, WEBM = 9, OGG = 11;

        private OutputFormat() {}
    }

    public static final class VideoSource {
        public static final int DEFAULT = 0, CAMERA = 1, SURFACE = 2;

        private VideoSource() {}
    }

    public static final class VideoEncoder {
        public static final int DEFAULT = 0, H263 = 1, H264 = 2, MPEG_4_SP = 3, VP8 = 4, HEVC = 5,
                VP9 = 6, DOLBY_VISION = 7, AV1 = 8;

        private VideoEncoder() {}
    }

    public static final class MetricsConstants {
        public static final String AUDIO_BITRATE = "android.media.mediarecorder.audio-bitrate";
        public static final String AUDIO_CHANNELS = "android.media.mediarecorder.audio-channels";
        public static final String AUDIO_SAMPLERATE =
                "android.media.mediarecorder.audio-samplerate";
        public static final String AUDIO_TIMESCALE = "android.media.mediarecorder.audio-timescale";
        public static final String CAPTURE_FPS = "android.media.mediarecorder.capture-fps";
        public static final String CAPTURE_FPS_ENABLE =
                "android.media.mediarecorder.capture-fpsenable";
        public static final String FRAMERATE = "android.media.mediarecorder.frame-rate";
        public static final String HEIGHT = "android.media.mediarecorder.height";
        public static final String MOVIE_TIMESCALE = "android.media.mediarecorder.movie-timescale";
        public static final String ROTATION = "android.media.mediarecorder.rotation";
        public static final String VIDEO_BITRATE = "android.media.mediarecorder.video-bitrate";
        public static final String VIDEO_IFRAME_INTERVAL =
                "android.media.mediarecorder.video-iframe-interval";
        public static final String VIDEO_LEVEL = "android.media.mediarecorder.video-encoder-level";
        public static final String VIDEO_PROFILE =
                "android.media.mediarecorder.video-encoder-profile";
        public static final String VIDEO_TIMESCALE = "android.media.mediarecorder.video-timescale";
        public static final String WIDTH = "android.media.mediarecorder.width";

        private MetricsConstants() {}
    }

    public interface OnErrorListener {
        void onError(MediaRecorder recorder, int what, int extra);
    }

    public interface OnInfoListener {
        void onInfo(MediaRecorder recorder, int what, int extra);
    }

    private final Handler handler;
    private int source = -1, format = -1, encoder = -1, rate = 44100, channels = 1,
            bitrate = 64000, maxDuration;
    private long maxFileSize = 256L * 1024 * 1024;
    private String path;
    private ParcelFileDescriptor outputPfd;
    private boolean prepared, hasRun, privacySensitive;
    private volatile boolean released;
    private volatile boolean recording;
    private volatile int amplitude;
    private volatile RuntimeException failure;
    private volatile long packets;
    private Thread worker;
    private AudioRecord audio;
    private OnErrorListener errors;
    private OnInfoListener information;
    private LogSessionId logSessionId = LogSessionId.LOG_SESSION_ID_NONE;
    private AudioDeviceInfo preferredDevice;

    public MediaRecorder() {
        Looper looper = Looper.myLooper();
        if (looper == null) looper = Looper.getMainLooper();
        handler = looper == null ? null : new Handler(looper);
    }

    public MediaRecorder(Context context) {
        this();
        Objects.requireNonNull(context, "context");
    }

    private void configurable() {
        if (released || prepared || hasRun) {
            throw new IllegalStateException("Recorder is not configurable");
        }
    }

    public static final int getAudioSourceMax() {
        return AudioSource.VOICE_PERFORMANCE;
    }

    public void setLogSessionId(LogSessionId id) {
        logSessionId = Objects.requireNonNull(id, "id");
    }

    public LogSessionId getLogSessionId() {
        return logSessionId;
    }

    public synchronized void setPrivacySensitive(boolean privacySensitive) {
        configurable();
        this.privacySensitive = privacySensitive;
    }

    public synchronized boolean isPrivacySensitive() {
        return privacySensitive;
    }

    public synchronized void setAudioSource(int value) {
        configurable();
        if (value < 0 || value > 10) throw new IllegalArgumentException("Audio source");
        source = value;
    }

    public synchronized void setOutputFormat(int value) {
        configurable();
        if (value != OutputFormat.DEFAULT
                && value != OutputFormat.THREE_GPP
                && value != OutputFormat.MPEG_4
                && value != OutputFormat.RAW_AMR
                && value != OutputFormat.AMR_WB
                && value != OutputFormat.AAC_ADTS
                && value != OutputFormat.OGG
                && value != OutputFormat.WEBM) {
            throw new UnsupportedOperationException(
                    "Unsupported recording output format: " + value);
        }
        if (value == OutputFormat.RAW_AMR && !NativeCapture.amrNbEncAvailable()) {
            throw new UnsupportedOperationException("AMR-NB output format is unavailable");
        }
        if (value == OutputFormat.AMR_WB && !NativeCapture.amrWbEncAvailable()) {
            throw new UnsupportedOperationException("AMR-WB output format is unavailable");
        }
        if (value == OutputFormat.OGG
                && !NativeCapture.opusEncAvailable()
                && !NativeCapture.vorbisEncAvailable()) {
            throw new UnsupportedOperationException("OGG output format is unavailable");
        }
        if (value == OutputFormat.WEBM && !NativeCapture.webmOpusEncAvailable()) {
            throw new UnsupportedOperationException("WEBM output format is unavailable");
        }
        if (encoder >= 0 && !isCombinationSupported(value, encoder)) {
            throw new UnsupportedOperationException(
                    "Unsupported format/encoder combination: format="
                            + value
                            + " encoder="
                            + encoder);
        }
        format = value;
    }

    public synchronized void setAudioEncoder(int value) {
        configurable();
        if (value != AudioEncoder.DEFAULT
                && value != AudioEncoder.AAC
                && value != AudioEncoder.HE_AAC
                && value != AudioEncoder.OPUS
                && value != AudioEncoder.VORBIS
                && value != AudioEncoder.AMR_NB
                && value != AudioEncoder.AMR_WB) {
            throw new UnsupportedOperationException("Unsupported audio encoder: " + value);
        }
        if (value == AudioEncoder.AMR_NB && !NativeCapture.amrNbEncAvailable()) {
            throw new UnsupportedOperationException("AMR-NB encoder is unavailable");
        }
        if (value == AudioEncoder.AMR_WB && !NativeCapture.amrWbEncAvailable()) {
            throw new UnsupportedOperationException("AMR-WB encoder is unavailable");
        }
        if (value == AudioEncoder.OPUS
                && !NativeCapture.opusEncAvailable()
                && !NativeCapture.webmOpusEncAvailable()) {
            throw new UnsupportedOperationException("Opus encoder is unavailable");
        }
        if (value == AudioEncoder.VORBIS && !NativeCapture.vorbisEncAvailable()) {
            throw new UnsupportedOperationException("Vorbis encoder is unavailable");
        }
        if (format >= 0 && !isCombinationSupported(format, value)) {
            throw new UnsupportedOperationException(
                    "Unsupported format/encoder combination: format="
                            + format
                            + " encoder="
                            + value);
        }
        encoder = value;
    }

    public synchronized void setAudioSamplingRate(int value) {
        configurable();
        int[] supported = {8000, 11025, 12000, 16000, 22050, 24000, 32000, 44100, 48000};
        boolean found = false;
        for (int n : supported) if (n == value) found = true;
        if (!found) throw new IllegalArgumentException("Unsupported audio sample rate: " + value);
        rate = value;
    }

    public synchronized void setAudioChannels(int value) {
        configurable();
        if (value < 1 || value > 2) throw new IllegalArgumentException("Audio channels");
        channels = value;
    }

    public synchronized void setAudioEncodingBitRate(int value) {
        configurable();
        if (value < 6000 || value > 510000) throw new IllegalArgumentException("Audio bit rate");
        bitrate = value;
    }

    public synchronized void setAudioProfile(EncoderProfiles.AudioProfile profile) {
        Objects.requireNonNull(profile, "profile");
        setAudioEncoder(profile.getCodec());
        setAudioChannels(profile.getChannels());
        setAudioSamplingRate(profile.getSampleRate());
        setAudioEncodingBitRate(profile.getBitrate());
    }

    public void setVideoProfile(EncoderProfiles.VideoProfile profile) {
        throw new UnsupportedOperationException("Host video recording is not implemented");
    }

    public synchronized void setOutputFile(String value) {
        configurable();
        if (value == null || value.length() == 0) throw new IllegalArgumentException("Output path");
        closeOutputPfd();
        path = value;
    }

    public void setOutputFile(File file) {
        setOutputFile(file == null ? null : file.getPath());
    }

    public synchronized void setOutputFile(FileDescriptor descriptor) {
        configurable();
        if (descriptor == null || !descriptor.valid()) {
            throw new IllegalArgumentException("Output file descriptor");
        }
        closeOutputPfd();
        path = null;
        try {
            outputPfd = ParcelFileDescriptor.dup(descriptor);
        } catch (IOException e) {
            throw new IllegalStateException("Cannot duplicate output file descriptor", e);
        }
    }

    public void setNextOutputFile(FileDescriptor fd) throws IOException {
        throw new UnsupportedOperationException("Next output file rotation unavailable");
    }

    public void setNextOutputFile(File file) throws IOException {
        throw new UnsupportedOperationException("Next output file rotation unavailable");
    }

    public synchronized void setMaxDuration(int milliseconds) {
        configurable();
        if (milliseconds < 0) throw new IllegalArgumentException("Duration");
        maxDuration = milliseconds;
    }

    public synchronized void setMaxFileSize(long bytes) {
        configurable();
        if (bytes < 0) throw new IllegalArgumentException("File size");
        maxFileSize =
                bytes == 0 ? 256L * 1024 * 1024 : Math.min(bytes, 256L * 1024 * 1024);
    }

    public synchronized void setOnErrorListener(OnErrorListener listener) {
        errors = listener;
    }

    public synchronized void setOnInfoListener(OnInfoListener listener) {
        information = listener;
    }

    public void setProfile(CamcorderProfile profile) {
        throw new UnsupportedOperationException("Host video recording is not implemented");
    }

    public void setVideoSource(int source) {
        throw new UnsupportedOperationException("Host video recording is not implemented");
    }

    public void setVideoEncoder(int encoder) {
        throw new UnsupportedOperationException("Host video recording is not implemented");
    }

    public void setVideoSize(int width, int height) {
        throw new UnsupportedOperationException("Host video recording is not implemented");
    }

    public void setVideoFrameRate(int rate) {
        throw new UnsupportedOperationException("Host video recording is not implemented");
    }

    public void setVideoEncodingBitRate(int rate) {
        throw new UnsupportedOperationException("Host video recording is not implemented");
    }

    public void setVideoEncodingProfileLevel(int profile, int level) {
        throw new UnsupportedOperationException("Host video recording is not implemented");
    }

    public void setCaptureRate(double fps) {
        if (fps <= 0) throw new IllegalArgumentException("fps");
        throw new UnsupportedOperationException("Host video recording is not implemented");
    }

    public void setLocation(float latitude, float longitude) {
        if (latitude < -90.0f
                || latitude > 90.0f
                || longitude < -180.0f
                || longitude > 180.0f) {
            throw new IllegalArgumentException("Invalid coordinates");
        }
    }

    public void setCamera(android.hardware.Camera camera) {
        throw new UnsupportedOperationException("Host video recording is not implemented");
    }

    public android.view.Surface getSurface() {
        throw new UnsupportedOperationException("Host video recording is not implemented");
    }

    public void setInputSurface(android.view.Surface surface) {
        throw new UnsupportedOperationException("Host video recording is not implemented");
    }

    public void setPreviewDisplay(android.view.Surface surface) {
        throw new UnsupportedOperationException("Host video recording is not implemented");
    }

    public void setOrientationHint(int degrees) {
        if (degrees != 0 && degrees != 90 && degrees != 180 && degrees != 270) {
            throw new IllegalArgumentException("Orientation");
        }
    }

    private static boolean isOggOpusMode(int fmt, int enc) {
        if (fmt == OutputFormat.OGG) {
            return enc == AudioEncoder.OPUS || enc == AudioEncoder.DEFAULT;
        }
        return fmt == OutputFormat.DEFAULT && enc == AudioEncoder.OPUS;
    }

    private static boolean isOggVorbisMode(int fmt, int enc) {
        return (fmt == OutputFormat.OGG || fmt == OutputFormat.DEFAULT)
                && enc == AudioEncoder.VORBIS;
    }

    private static boolean isWebmOpusMode(int fmt, int enc) {
        return fmt == OutputFormat.WEBM
                && (enc == AudioEncoder.OPUS || enc == AudioEncoder.DEFAULT);
    }

    private static boolean isAmrNbMode(int fmt, int enc) {
        if (fmt == OutputFormat.RAW_AMR) {
            return enc == AudioEncoder.AMR_NB || enc == AudioEncoder.DEFAULT;
        }
        return fmt == OutputFormat.THREE_GPP && enc == AudioEncoder.AMR_NB;
    }

    private static boolean isAacMode(int fmt, int enc) {
        int effFmt = (fmt == OutputFormat.DEFAULT) ? OutputFormat.MPEG_4 : fmt;
        int effEnc = (enc == AudioEncoder.DEFAULT) ? AudioEncoder.AAC : enc;
        return (effFmt == OutputFormat.MPEG_4
                        || effFmt == OutputFormat.THREE_GPP
                        || effFmt == OutputFormat.AAC_ADTS)
                && (effEnc == AudioEncoder.AAC || effEnc == AudioEncoder.HE_AAC);
    }

    private static boolean isCombinationSupported(int fmt, int enc) {
        return isOggOpusMode(fmt, enc)
                || isOggVorbisMode(fmt, enc)
                || isWebmOpusMode(fmt, enc)
                || isAmrNbMode(fmt, enc)
                || isAacMode(fmt, enc);
    }

    public synchronized void prepare() throws IOException {
        configurable();
        if (source < 0 || format < 0 || encoder < 0 || (path == null && outputPfd == null)) {
            throw new IllegalStateException("Incomplete audio recording configuration");
        }
        if (isOggOpusMode(format, encoder)) {
            if (!NativeCapture.opusEncAvailable()) {
                throw new IOException("Host Ogg/Opus encoder library is unavailable");
            }
        } else if (isOggVorbisMode(format, encoder)) {
            if (!NativeCapture.vorbisEncAvailable()) {
                throw new IOException("Host Ogg/Vorbis encoder library is unavailable");
            }
        } else if (isWebmOpusMode(format, encoder)) {
            if (!NativeCapture.webmOpusEncAvailable()) {
                throw new IOException("Host WebM/Opus encoder library is unavailable");
            }
        } else if (isAmrNbMode(format, encoder)) {
            if (!NativeCapture.amrNbEncAvailable()) {
                throw new UnsupportedOperationException("AMR-NB encoder library is unavailable");
            }
        } else if (!isAacMode(format, encoder)) {
            throw new UnsupportedOperationException(
                    "Unsupported format/encoder combination: format="
                            + format
                            + " encoder="
                            + encoder);
        }
        if (path != null) {
            File parent = new File(path).getAbsoluteFile().getParentFile();
            if (parent == null || !parent.isDirectory()) {
                throw new IOException("Recording output directory unavailable");
            }
        }
        prepared = true;
    }

    public synchronized void start() {
        if (released || !prepared || hasRun) {
            throw new IllegalStateException("Recorder is not prepared");
        }
        AudioRecord opened =
                new AudioRecord(
                        source,
                        rate,
                        channels == 1
                                ? AudioFormat.CHANNEL_IN_MONO
                                : AudioFormat.CHANNEL_IN_STEREO,
                        AudioFormat.ENCODING_PCM_16BIT,
                        Math.max(
                                8192,
                                AudioRecord.getMinBufferSize(
                                        rate, channels == 1 ? 16 : 12, 2)));
        try {
            opened.startRecording();
        } catch (RuntimeException e) {
            opened.release();
            throw e;
        }
        audio = opened;
        recording = true;
        hasRun = true;
        packets = 0;
        failure = null;
        worker =
                new Thread(
                        new Runnable() {
                            public void run() {
                                capture();
                            }
                        },
                        "Shiraz audio recorder");
        worker.start();
    }

    public void pause() {
        if (!recording) throw new IllegalStateException("Recorder not started");
        throw new UnsupportedOperationException("Audio recorder pause is not supported");
    }

    public void resume() {
        if (!recording) throw new IllegalStateException("Recorder not started");
        throw new UnsupportedOperationException("Audio recorder resume is not supported");
    }

    private void notifyInfo(final int code) {
        final OnInfoListener target;
        synchronized (this) {
            target = information;
        }
        if (target != null && handler != null) {
            handler.post(
                    new Runnable() {
                        public void run() {
                            if (!released) target.onInfo(MediaRecorder.this, code, 0);
                        }
                    });
        }
    }

    private String resolveMuxerPath() throws IOException {
        if (path != null) return path;
        if (outputPfd != null) return "/proc/self/fd/" + outputPfd.getFd();
        throw new IOException("No output target");
    }

    private OutputStream openStreamOutput() throws IOException {
        if (path != null) return new BufferedOutputStream(new FileOutputStream(path));
        if (outputPfd != null) {
            return new BufferedOutputStream(
                    new ParcelFileDescriptor.AutoCloseOutputStream(outputPfd.dup()));
        }
        throw new IOException("No output target");
    }

    private static final int STREAM_OGG_OPUS = 1;
    private static final int STREAM_OGG_VORBIS = 2;
    private static final int STREAM_WEBM_OPUS = 3;
    private static final int STREAM_RAW_AMR_NB = 4;

    private void capture() {
        if (isOggOpusMode(format, encoder)) {
            captureFramedStream(STREAM_OGG_OPUS);
        } else if (isOggVorbisMode(format, encoder)) {
            captureFramedStream(STREAM_OGG_VORBIS);
        } else if (isWebmOpusMode(format, encoder)) {
            captureFramedStream(STREAM_WEBM_OPUS);
        } else if (isAmrNbMode(format, encoder)) {
            if (format == OutputFormat.THREE_GPP) {
                captureThreeGppAmrNb();
            } else {
                captureFramedStream(STREAM_RAW_AMR_NB);
            }
        } else {
            captureAac();
        }
    }

    private long openStreamCodec(int mode) {
        if (mode == STREAM_OGG_OPUS) {
            return NativeCapture.opusEncOpen(
                    rate, channels, Math.max(6000, Math.min(bitrate, 510000)));
        }
        if (mode == STREAM_OGG_VORBIS) {
            return NativeCapture.vorbisEncOpen(
                    rate, channels, Math.max(6000, Math.min(bitrate, 510000)));
        }
        if (mode == STREAM_WEBM_OPUS) {
            return NativeCapture.webmOpusEncOpen(
                    rate, channels, Math.max(6000, Math.min(bitrate, 510000)));
        }
        return NativeCapture.amrNbEncOpen(rate, channels, bitrate);
    }

    private byte[] startStreamCodec(int mode, long codec) {
        if (mode == STREAM_OGG_OPUS) return NativeCapture.opusEncStart(codec);
        if (mode == STREAM_OGG_VORBIS) return NativeCapture.vorbisEncStart(codec);
        if (mode == STREAM_WEBM_OPUS) return NativeCapture.webmOpusEncStart(codec);
        return NativeCapture.amrNbEncStart(codec);
    }

    private byte[] encodeStreamCodec(int mode, long codec, byte[] pcm, int filled) {
        if (mode == STREAM_OGG_OPUS) return NativeCapture.opusEncEncode(codec, pcm, filled);
        if (mode == STREAM_OGG_VORBIS) return NativeCapture.vorbisEncEncode(codec, pcm, filled);
        if (mode == STREAM_WEBM_OPUS) return NativeCapture.webmOpusEncEncode(codec, pcm, filled);
        return NativeCapture.amrNbEncEncode(codec, pcm, filled);
    }

    private byte[] finishStreamCodec(int mode, long codec) {
        if (mode == STREAM_OGG_OPUS) return NativeCapture.opusEncFinish(codec);
        if (mode == STREAM_OGG_VORBIS) return NativeCapture.vorbisEncFinish(codec);
        if (mode == STREAM_WEBM_OPUS) return NativeCapture.webmOpusEncFinish(codec);
        return NativeCapture.amrNbEncFinish(codec);
    }

    private void notifyFailureOrInfo(int reason) {
        if (failure != null) {
            final OnErrorListener target;
            synchronized (this) {
                target = errors;
            }
            if (target != null && handler != null) {
                handler.post(
                        new Runnable() {
                            public void run() {
                                if (!released) {
                                    target.onError(
                                            MediaRecorder.this,
                                            MEDIA_RECORDER_ERROR_UNKNOWN,
                                            0);
                                }
                            }
                        });
            }
        } else if (reason != 0) {
            notifyInfo(reason);
        }
    }

    private void captureFramedStream(int mode) {
        long codec = 0;
        OutputStream out = null;
        int reason = 0;
        long total = 0;
        int frameBytes = Math.max(320, (rate / 50) * channels * 2);
        try {
            codec = openStreamCodec(mode);
            out = openStreamOutput();
            byte[] header = startStreamCodec(mode, codec);
            if (header != null && header.length > 0) {
                out.write(header);
                total += header.length;
            }
            byte[] pcm = new byte[frameBytes];
            int filled = 0;
            while (recording) {
                int n = audio.read(pcm, filled, pcm.length - filled);
                if (n < 0) {
                    if (recording) {
                        failure = new IllegalStateException("Microphone recording stopped: " + n);
                    }
                    break;
                }
                if (n == 0) {
                    try {
                        Thread.sleep(5);
                    } catch (InterruptedException ie) {
                        Thread.currentThread().interrupt();
                        break;
                    }
                    continue;
                }
                filled += n;
                if (filled < pcm.length) continue;
                int peak = 0;
                for (int i = 0; i + 1 < filled; i += 2) {
                    peak =
                            Math.max(
                                    peak,
                                    Math.abs((int) (short) ((pcm[i] & 255) | (pcm[i + 1] << 8))));
                }
                amplitude = Math.max(amplitude, peak);
                byte[] chunk = encodeStreamCodec(mode, codec, pcm, filled);
                filled = 0;
                if (chunk != null && chunk.length > 0) {
                    if (total + chunk.length + 4096 > maxFileSize) {
                        reason = MEDIA_RECORDER_INFO_MAX_FILESIZE_REACHED;
                        break;
                    }
                    out.write(chunk);
                    total += chunk.length;
                }
                packets++;
                long elapsedMs = packets * 20L;
                if ((maxDuration > 0 && elapsedMs >= maxDuration) || elapsedMs >= 3600_000L) {
                    reason = MEDIA_RECORDER_INFO_MAX_DURATION_REACHED;
                    break;
                }
            }
            if (filled > 0) {
                byte[] tail = encodeStreamCodec(mode, codec, pcm, filled);
                if (tail != null && tail.length > 0) {
                    out.write(tail);
                }
                packets++;
            }
            byte[] trailer = finishStreamCodec(mode, codec);
            if (trailer != null && trailer.length > 0) {
                out.write(trailer);
            }
            out.flush();
        } catch (Exception e) {
            if (failure == null) {
                failure =
                        e instanceof RuntimeException
                                ? (RuntimeException) e
                                : new IllegalStateException("Recording failed", e);
            }
        } finally {
            recording = false;
            try {
                audio.release();
            } catch (RuntimeException e) {
                if (failure == null) failure = e;
            }
            try {
                if (codec != 0) NativeCapture.close(codec);
            } catch (RuntimeException e) {
                if (failure == null) failure = e;
            }
            try {
                if (out != null) out.close();
            } catch (IOException e) {
                if (failure == null) failure = new IllegalStateException(e);
            }
            closeOutputPfd();
        }
        notifyFailureOrInfo(reason);
    }

    private static byte[] box(String type, byte[]... chunks) throws IOException {
        ByteArrayOutputStream inner = new ByteArrayOutputStream();
        for (byte[] c : chunks) inner.write(c);
        byte[] data = inner.toByteArray();
        ByteBuffer out = ByteBuffer.allocate(8 + data.length);
        out.putInt(8 + data.length);
        out.put(type.getBytes(java.nio.charset.StandardCharsets.US_ASCII));
        out.put(data);
        return out.array();
    }

    private static byte[] fullBox(String type, int flags, byte[]... chunks) throws IOException {
        byte[] f = ByteBuffer.allocate(4).putInt(flags).array();
        byte[][] all = new byte[chunks.length + 1][];
        all[0] = f;
        System.arraycopy(chunks, 0, all, 1, chunks.length);
        return box(type, all);
    }

    private static byte[] ints(int... values) {
        ByteBuffer b = ByteBuffer.allocate(values.length * 4);
        for (int v : values) b.putInt(v);
        return b.array();
    }

    private static byte[] shorts(int... values) {
        ByteBuffer b = ByteBuffer.allocate(values.length * 2);
        for (int v : values) b.putShort((short) v);
        return b.array();
    }

    private static byte[] build3gpAmrMoov(long mdatDataOffset, List<Integer> sizes)
            throws IOException {
        int duration = sizes.size() * 160; // 20ms @ 8kHz
        byte[] matrix = ints(0x10000, 0, 0, 0, 0x10000, 0, 0, 0, 0x40000000);
        byte[] mvhd =
                fullBox(
                        "mvhd",
                        0,
                        ints(0, 0, 8000, duration, 0x10000),
                        shorts(0x100, 0),
                        new byte[8],
                        matrix,
                        new byte[24],
                        ints(2));
        byte[] tkhd =
                fullBox(
                        "tkhd",
                        7,
                        ints(0, 0, 1, 0, duration),
                        new byte[8],
                        shorts(0, 0, 0x100, 0),
                        matrix,
                        ints(0, 0));
        byte[] mdhd = fullBox("mdhd", 0, ints(0, 0, 8000, duration), shorts(0x55c4, 0));
        byte[] hdlr =
                fullBox(
                        "hdlr",
                        0,
                        ints(0),
                        "soun".getBytes(java.nio.charset.StandardCharsets.US_ASCII),
                        new byte[12],
                        "Shiraz AMR\0".getBytes(java.nio.charset.StandardCharsets.US_ASCII));
        byte[] damr =
                box(
                        "damr",
                        "SHRZ".getBytes(java.nio.charset.StandardCharsets.US_ASCII),
                        new byte[] {0, (byte) 0x81, (byte) 0xff, 0, 1});
        byte[] samr =
                box(
                        "samr",
                        new byte[6],
                        shorts(1),
                        new byte[8],
                        shorts(1, 16, 0, 0),
                        ints(8000 << 16),
                        damr);
        byte[] stsd = fullBox("stsd", 0, ints(1), samr);
        byte[] stts =
                fullBox("stts", 0, sizes.isEmpty() ? ints(0) : ints(1, sizes.size(), 160));
        byte[] stsc =
                fullBox("stsc", 0, sizes.isEmpty() ? ints(0) : ints(1, 1, sizes.size(), 1));
        ByteBuffer sz = ByteBuffer.allocate(8 + sizes.size() * 4);
        sz.putInt(0);
        sz.putInt(sizes.size());
        for (int s : sizes) sz.putInt(s);
        byte[] stsz = fullBox("stsz", 0, sz.array());
        byte[] stco =
                fullBox(
                        "stco",
                        0,
                        sizes.isEmpty() ? ints(0) : ints(1, (int) (mdatDataOffset + 8)));
        byte[] stbl = box("stbl", stsd, stts, stsc, stsz, stco);
        byte[] dinf = box("dinf", fullBox("dref", 0, ints(1), fullBox("url ", 1)));
        byte[] minf = box("minf", fullBox("smhd", 0, shorts(0, 0)), dinf, stbl);
        return box("moov", mvhd, box("trak", tkhd, box("mdia", mdhd, hdlr, minf)));
    }

    private void appendAmrFrames(
            RandomAccessFile raf, byte[] amrBytes, List<Integer> frameSizes, long[] dataSize)
            throws IOException {
        final int[] frameLenByMode = {13, 14, 16, 18, 20, 21, 27, 32, 6};
        int off = 0;
        while (off < amrBytes.length) {
            int hdr = amrBytes[off] & 0xff;
            int ft = (hdr >> 3) & 0x0f;
            int len = ft < frameLenByMode.length ? frameLenByMode[ft] : 1;
            if (off + len > amrBytes.length) break;
            raf.write(amrBytes, off, len);
            frameSizes.add(len);
            dataSize[0] += len;
            off += len;
        }
    }

    private void captureThreeGppAmrNb() {
        long codec = 0;
        RandomAccessFile raf = null;
        boolean headerWritten = false;
        long mdatOffset = 0;
        long[] dataSize = {0};
        List<Integer> frameSizes = new java.util.ArrayList<Integer>();
        int reason = 0;
        int frameBytes = Math.max(320, (rate / 50) * channels * 2);
        try {
            codec = NativeCapture.amrNbEncOpen(rate, channels, bitrate);
            NativeCapture.amrNbEncStart(codec);
            raf = new RandomAccessFile(resolveMuxerPath(), "rw");
            raf.setLength(0);
            raf.write(
                    box(
                            "ftyp",
                            "3gp4".getBytes(java.nio.charset.StandardCharsets.US_ASCII),
                            ints(0x200),
                            "3gp4isom".getBytes(java.nio.charset.StandardCharsets.US_ASCII)));
            mdatOffset = raf.getFilePointer();
            raf.writeInt(0);
            raf.write("mdat".getBytes(java.nio.charset.StandardCharsets.US_ASCII));
            headerWritten = true;
            byte[] pcm = new byte[frameBytes];
            int filled = 0;
            while (recording) {
                int n = audio.read(pcm, filled, pcm.length - filled);
                if (n < 0) {
                    if (recording) {
                        failure = new IllegalStateException("Microphone recording stopped: " + n);
                    }
                    break;
                }
                if (n == 0) {
                    try {
                        Thread.sleep(5);
                    } catch (InterruptedException ie) {
                        Thread.currentThread().interrupt();
                        break;
                    }
                    continue;
                }
                filled += n;
                if (filled < pcm.length) continue;
                int peak = 0;
                for (int i = 0; i + 1 < filled; i += 2) {
                    peak =
                            Math.max(
                                    peak,
                                    Math.abs((int) (short) ((pcm[i] & 255) | (pcm[i + 1] << 8))));
                }
                amplitude = Math.max(amplitude, peak);
                byte[] amr = NativeCapture.amrNbEncEncode(codec, pcm, filled);
                filled = 0;
                if (amr != null && amr.length > 0) {
                    if (dataSize[0] + amr.length + 16384 > maxFileSize) {
                        reason = MEDIA_RECORDER_INFO_MAX_FILESIZE_REACHED;
                        break;
                    }
                    appendAmrFrames(raf, amr, frameSizes, dataSize);
                }
                packets++;
                long elapsedMs = packets * 20L;
                if ((maxDuration > 0 && elapsedMs >= maxDuration) || elapsedMs >= 3600_000L) {
                    reason = MEDIA_RECORDER_INFO_MAX_DURATION_REACHED;
                    break;
                }
            }
            if (filled > 0) {
                byte[] tail = NativeCapture.amrNbEncEncode(codec, pcm, filled);
                if (tail != null && tail.length > 0) {
                    appendAmrFrames(raf, tail, frameSizes, dataSize);
                }
                packets++;
            }
            byte[] fin = NativeCapture.amrNbEncFinish(codec);
            if (fin != null && fin.length > 0) {
                appendAmrFrames(raf, fin, frameSizes, dataSize);
            }
        } catch (Exception e) {
            if (failure == null) {
                failure =
                        e instanceof RuntimeException
                                ? (RuntimeException) e
                                : new IllegalStateException("Recording failed", e);
            }
        } finally {
            recording = false;
            try {
                audio.release();
            } catch (RuntimeException e) {
                if (failure == null) failure = e;
            }
            try {
                if (codec != 0) NativeCapture.close(codec);
            } catch (RuntimeException e) {
                if (failure == null) failure = e;
            }
            if (raf != null) {
                try {
                    if (headerWritten) {
                        long end = raf.getFilePointer();
                        raf.seek(mdatOffset);
                        raf.writeInt((int) (dataSize[0] + 8));
                        raf.seek(end);
                        raf.write(build3gpAmrMoov(mdatOffset, frameSizes));
                    }
                } catch (IOException e) {
                    if (failure == null) failure = new IllegalStateException(e);
                } finally {
                    try {
                        raf.close();
                    } catch (IOException e) {
                        if (failure == null) failure = new IllegalStateException(e);
                    }
                }
            }
            closeOutputPfd();
        }
        notifyFailureOrInfo(reason);
    }

    private void captureAac() {
        long codec = 0;
        MediaMuxer muxer = null;
        OutputStream adts = null;
        boolean muxerStarted = false;
        int reason = 0;
        long total = 0;
        try {
            int effBitrate = Math.max(8000, Math.min(bitrate, 320000));
            codec = NativeCapture.aacOpen(rate, channels, effBitrate);
            MediaFormat config = MediaFormat.createAudioFormat("audio/mp4a-latm", rate, channels);
            int index = 0;
            int[] rates = {
                96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000
            };
            while (rates[index] != rate) index++;
            config.setByteBuffer(
                    "csd-0",
                    ByteBuffer.wrap(
                            new byte[] {
                                (byte) (16 | (index >> 1)), (byte) ((index & 1) << 7 | channels << 3)
                            }));
            int effFmt = (format == OutputFormat.DEFAULT) ? OutputFormat.MPEG_4 : format;
            if (effFmt == OutputFormat.MPEG_4 || effFmt == OutputFormat.THREE_GPP) {
                muxer = new MediaMuxer(resolveMuxerPath(), 0);
                muxer.addTrack(config);
                muxer.start();
                muxerStarted = true;
            } else {
                adts = openStreamOutput();
            }
            byte[] pcm = new byte[1024 * channels * 2];
            int filled = 0;
            while (recording) {
                int n = audio.read(pcm, filled, pcm.length - filled);
                if (n < 0) {
                    if (recording) {
                        failure = new IllegalStateException("Microphone recording stopped: " + n);
                    }
                    break;
                }
                if (n == 0) {
                    try {
                        Thread.sleep(5);
                    } catch (InterruptedException ie) {
                        Thread.currentThread().interrupt();
                        break;
                    }
                    continue;
                }
                filled += n;
                if (filled < pcm.length) continue;
                filled = 0;
                int peak = 0;
                for (int i = 0; i < pcm.length; i += 2) {
                    peak = Math.max(peak, Math.abs((int) (short) ((pcm[i] & 255) | (pcm[i + 1] << 8))));
                }
                amplitude = Math.max(amplitude, peak);
                byte[] packet = NativeCapture.aacEncode(codec, pcm);
                long next = total + packet.length + (adts == null ? 0 : 7);
                long containerReserve = muxer == null ? 0 : 16384 + (packets + 1) * 4;
                if (next + containerReserve > maxFileSize) {
                    reason = MEDIA_RECORDER_INFO_MAX_FILESIZE_REACHED;
                    break;
                }
                if (muxer != null) {
                    MediaCodec.BufferInfo info = new MediaCodec.BufferInfo();
                    info.set(0, packet.length, packets * 1024 * 1000000L / rate, 0);
                    muxer.writeSampleData(0, ByteBuffer.wrap(packet), info);
                } else {
                    int length = packet.length + 7;
                    adts.write(
                            new byte[] {
                                (byte) 255,
                                (byte) 241,
                                (byte) (64 | (index << 2) | (channels >> 2)),
                                (byte) ((channels & 3) << 6 | length >> 11),
                                (byte) (length >> 3),
                                (byte) ((length & 7) << 5 | 31),
                                (byte) 252
                            });
                    adts.write(packet);
                }
                total = next;
                packets++;
                if ((maxDuration > 0 && packets * 1024 * 1000L / rate >= maxDuration)
                        || packets * 1024L >= rate * 3600L) {
                    reason = MEDIA_RECORDER_INFO_MAX_DURATION_REACHED;
                    break;
                }
            }
        } catch (Exception e) {
            failure =
                    e instanceof RuntimeException
                            ? (RuntimeException) e
                            : new IllegalStateException("Recording failed", e);
        } finally {
            recording = false;
            try {
                audio.release();
            } catch (RuntimeException e) {
                failure = e;
            }
            try {
                if (codec != 0) NativeCapture.close(codec);
            } catch (RuntimeException e) {
                failure = e;
            }
            try {
                if (muxerStarted) muxer.stop();
            } catch (RuntimeException e) {
                failure = e;
            } finally {
                try {
                    if (muxer != null) muxer.release();
                } catch (RuntimeException e) {
                    failure = e;
                }
                try {
                    if (adts != null) {
                        adts.flush();
                        adts.close();
                    }
                } catch (IOException e) {
                    if (failure == null) failure = new IllegalStateException(e);
                }
                closeOutputPfd();
            }
        }
        if (failure != null) {
            final OnErrorListener target;
            synchronized (this) {
                target = errors;
            }
            if (target != null && handler != null) {
                handler.post(
                        new Runnable() {
                            public void run() {
                                if (!released) {
                                    target.onError(
                                            MediaRecorder.this,
                                            MEDIA_RECORDER_ERROR_UNKNOWN,
                                            0);
                                }
                            }
                        });
            }
        } else if (reason != 0) {
            notifyInfo(reason);
        }
    }

    private void closeOutputPfd() {
        if (outputPfd != null) {
            try {
                outputPfd.close();
            } catch (IOException ignored) {
            }
            outputPfd = null;
        }
    }

    public void stop() {
        Thread thread;
        AudioRecord input;
        synchronized (this) {
            if (!hasRun || worker == null) throw new IllegalStateException("Recorder not started");
            recording = false;
            thread = worker;
            input = audio;
        }
        input.stop();
        try {
            thread.join(3000);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
            throw new IllegalStateException("Interrupted stopping recorder", e);
        }
        if (thread.isAlive()) throw new IllegalStateException("Recorder stop timed out");
        synchronized (this) {
            worker = null;
            prepared = false;
        }
        if (failure != null) throw failure;
        if (packets == 0) throw new RuntimeException("No audio recorded");
    }

    public int getMaxAmplitude() {
        if (released) throw new IllegalStateException("Recorder released");
        int value = amplitude;
        amplitude = 0;
        return value;
    }

    public void reset() {
        if (worker != null) {
            try {
                stop();
            } catch (RuntimeException ignored) {
                if (worker != null) throw ignored;
            }
        }
        synchronized (this) {
            if (released) throw new IllegalStateException("Recorder released");
            prepared = false;
            hasRun = false;
            source = format = encoder = -1;
            path = null;
            closeOutputPfd();
            rate = 44100;
            channels = 1;
            bitrate = 64000;
            maxDuration = 0;
            maxFileSize = 256L * 1024 * 1024;
            amplitude = 0;
            failure = null;
        }
    }

    public void release() {
        if (released) return;
        if (worker != null) {
            try {
                stop();
            } catch (RuntimeException failure) {
                if (worker != null) throw failure;
            }
        }
        synchronized (this) {
            released = true;
            prepared = false;
            closeOutputPfd();
        }
    }

    @Override
    protected void finalize() {
        release();
    }

    public synchronized PersistableBundle getMetrics() {
        PersistableBundle b = new PersistableBundle();
        b.putInt(MetricsConstants.AUDIO_BITRATE, bitrate);
        b.putInt(MetricsConstants.AUDIO_CHANNELS, channels);
        b.putInt(MetricsConstants.AUDIO_SAMPLERATE, rate);
        return b;
    }

    @Override
    public synchronized boolean setPreferredDevice(AudioDeviceInfo device) {
        preferredDevice = device;
        return true;
    }

    @Override
    public synchronized AudioDeviceInfo getPreferredDevice() {
        return preferredDevice;
    }

    @Override
    public synchronized AudioDeviceInfo getRoutedDevice() {
        return preferredDevice;
    }

    @Override
    public void addOnRoutingChangedListener(
            AudioRouting.OnRoutingChangedListener listener, Handler handler) {}

    @Override
    public void removeOnRoutingChangedListener(AudioRouting.OnRoutingChangedListener listener) {}

    public List<MicrophoneInfo> getActiveMicrophones() throws IOException {
        return Collections.emptyList();
    }

    @Override
    public boolean setPreferredMicrophoneDirection(int direction) {
        return false;
    }

    @Override
    public boolean setPreferredMicrophoneFieldDimension(float zoom) {
        return false;
    }

    @Override
    public void registerAudioRecordingCallback(
            Executor executor, AudioManager.AudioRecordingCallback cb) {}

    @Override
    public void unregisterAudioRecordingCallback(AudioManager.AudioRecordingCallback cb) {}

    @Override
    public AudioRecordingConfiguration getActiveRecordingConfiguration() {
        return null;
    }
}

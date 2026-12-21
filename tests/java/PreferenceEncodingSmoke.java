// SPDX-License-Identifier: GPL-3.0-only
import android.os.Looper;
import java.io.ByteArrayOutputStream;
import java.io.DataOutputStream;
import java.io.File;
import java.nio.file.Files;
import java.util.Arrays;
import shiraz.runtime.HostPreferences;

/** Read and write the original preference format across chunk boundaries. */
public final class PreferenceEncodingSmoke {
    private static byte[] original(String value) throws Exception {
        ByteArrayOutputStream bytes = new ByteArrayOutputStream();
        try (DataOutputStream out = new DataOutputStream(bytes)) {
            out.writeInt(0x53505231);
            out.writeInt(1);
            out.writeInt(1);
            out.writeChar('k');
            out.writeByte(1);
            out.writeInt(value.length());
            out.writeChars(value);
        }
        return bytes.toByteArray();
    }

    private static String value(int length) {
        char[] chars = new char[length];
        for (int i = 0; i < length; i++) chars[i] = (char) (i * 197);
        if (length > 8192) {
            chars[8191] = (char) 0xd83d;
            chars[8192] = (char) 0xde03;
        }
        if (length != 0) chars[length - 1] = (char) 0xd800;
        return new String(chars);
    }

    public static void main(String[] args) throws Exception {
        Looper.prepareMainLooper();
        File dir = Files.createTempDirectory(new File("build").toPath(), "encoding-").toFile();
        try {
            for (int length : new int[]{0, 1, 63, 64, 65, 8191, 8192, 8193, 16384, 16385}) {
                String text = value(length);
                try (HostPreferences prefs = new HostPreferences(dir)) {
                    if (!prefs.get("test", 0).edit().putString("k", text).commit()) throw new AssertionError("commit");
                }
                File[] files = dir.listFiles();
                if (files.length != 1 || !Arrays.equals(original(text), Files.readAllBytes(files[0].toPath()))) {
                    throw new AssertionError("encoded bytes at " + length);
                }
                try (HostPreferences prefs = new HostPreferences(dir)) {
                    if (!text.equals(prefs.get("test", 0).getString("k", null))) {
                        throw new AssertionError("round trip at " + length);
                    }
                }
            }
        } finally {
            Looper.shirazShutdownMain();
            for (File file : dir.listFiles()) Files.delete(file.toPath());
            Files.delete(dir.toPath());
        }
        System.out.println("PREFERENCE_ENCODING_OK");
    }
}

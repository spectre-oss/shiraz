// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime;

import android.content.Intent;
import android.net.Uri;
import java.io.BufferedReader;
import java.io.File;
import java.io.InputStreamReader;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.Arrays;
import java.util.List;

/** Cross-platform verification for HostOs, ExternalLauncher, and HostContentPicker. */
public final class HostOsCrossPlatformSmoke {
    private static void check(boolean cond, String msg) {
        if (!cond) throw new AssertionError(msg);
    }

    public static void main(String[] args) throws Exception {
        check(HostOs.DARWIN.equals(HostOs.classify("Darwin", "Linux")), "uname Darwin must win over ART os.name=Linux");
        check(HostOs.LINUX.equals(HostOs.classify("Linux", "Linux")), "uname Linux");
        check(HostOs.WINDOWS.equals(HostOs.classify("MINGW64_NT-10.0", "Windows 11")), "uname MINGW");
        check(HostOs.WINDOWS.equals(HostOs.classify(null, "Windows 11")), "os.name Windows 11");
        check(HostOs.DARWIN.equals(HostOs.classify(null, "Mac OS X")), "os.name Mac OS X");
        check(HostOs.LINUX.equals(HostOs.classify(null, "Linux")), "os.name Linux");

        check("libshiraz-video.so".equals(HostOs.sharedLibraryName("shiraz-video", HostOs.LINUX)), "linux lib name");
        check("libshiraz-video.so".equals(HostOs.sharedLibraryName("shiraz-video", HostOs.DARWIN)), "darwin lib name");
        check("shiraz-video.dll".equals(HostOs.sharedLibraryName("shiraz-video", HostOs.WINDOWS)), "windows lib name");

        check("/dev/null".equals(HostOs.nullDevicePath(HostOs.LINUX)), "linux null device");
        check("/dev/null".equals(HostOs.nullDevicePath(HostOs.DARWIN)), "darwin null device");
        check("NUL".equals(HostOs.nullDevicePath(HostOs.WINDOWS)), "windows null device");

        List<String> linCmd = ExternalLauncher.commandFor("https://example.org", HostOs.LINUX);
        check(Arrays.asList("xdg-open", "https://example.org").equals(linCmd), "linux opener: " + linCmd);

        List<String> macCmd = ExternalLauncher.commandFor("https://example.org", HostOs.DARWIN);
        check(Arrays.asList("/usr/bin/open", "https://example.org").equals(macCmd), "darwin opener: " + macCmd);

        List<String> winCmd = ExternalLauncher.commandFor("https://example.org", HostOs.WINDOWS);
        check(Arrays.asList("rundll32.exe", "url.dll,FileProtocolHandler", "https://example.org").equals(winCmd),
                "windows opener: " + winCmd);

        String active = HostOs.name();
        check(HostOs.LINUX.equals(active) || HostOs.DARWIN.equals(active) || HostOs.WINDOWS.equals(active),
                "valid active OS: " + active);

        // Verify HostContentPicker command construction for active OS and pick/chooser handling.
        List<String> imgPicker = HostContentPicker.command("image/png");
        List<String> anyPicker = HostContentPicker.command("*/*");
        if (HostOs.darwin()) {
            check("/usr/bin/osascript".equals(imgPicker.get(0)), "darwin picker binary");
            check(imgPicker.get(2).contains("public.image"), "darwin image UTI filter");
            check(!anyPicker.get(2).contains("public.image"), "darwin wildcard filter");
        } else if (HostOs.windows()) {
            check("powershell.exe".equals(imgPicker.get(0)), "windows picker binary");
            check(imgPicker.contains("-STA"), "windows STA thread mode");
            check(imgPicker.get(imgPicker.size() - 1).contains("System.Windows.Forms.OpenFileDialog"),
                    "windows OpenFileDialog command");
            check(anyPicker.get(anyPicker.size() - 1).contains("All Files|*.*"), "windows wildcard filter");
        } else {
            check("zenity".equals(imgPicker.get(0)), "linux picker binary");
            check(imgPicker.size() > anyPicker.size(), "linux image filter flag");
        }

        final File sample = Files.createTempFile("shiraz-picker-smoke-", ".txt").toFile();
        try {
            Intent pickIntent = new Intent(Intent.ACTION_GET_CONTENT).setType("text/plain");
            Intent chooser = Intent.createChooser(pickIntent, "Select");
            check(HostContentPicker.handles(pickIntent), "handles GET_CONTENT");
            check(HostContentPicker.handles(chooser), "handles ACTION_CHOOSER wrapping GET_CONTENT");
            check(!HostContentPicker.handles(new Intent(Intent.ACTION_VIEW)), "rejects ACTION_VIEW");

            HostContentPicker.setChooser(new HostContentPicker.Chooser() {
                @Override public String choose(String mimeType) {
                    return "text/plain".equals(mimeType) ? sample.getAbsolutePath() : null;
                }
            });
            Uri chosen = HostContentPicker.pick(chooser);
            check(chosen != null && "file".equals(chosen.getScheme()), "picked file URI scheme");
            check(sample.getAbsolutePath().equals(new File(chosen.getPath()).getAbsolutePath()),
                    "picked file URI path");
        } finally {
            HostContentPicker.setChooser(new HostContentPicker.Chooser() {
                @Override public String choose(String mimeType) { return null; }
            });
            sample.delete();
        }

        if (HostOs.windows()) {
            ProcessBuilder pb = new ProcessBuilder(
                "powershell.exe", "-NoProfile", "-STA", "-Command",
                "Add-Type -AssemblyName System.Windows.Forms; " +
                "$d = New-Object System.Windows.Forms.OpenFileDialog; " +
                "$d.Title = 'Select file'; $d.Filter = 'All Files|*.*'; " +
                "Write-Output $d.GetType().FullName");
            pb.redirectErrorStream(true);
            Process proc = pb.start();
            String output = "";
            try (BufferedReader reader = new BufferedReader(
                     new InputStreamReader(proc.getInputStream(), StandardCharsets.UTF_8))) {
                String line;
                while ((line = reader.readLine()) != null) {
                    if (!line.trim().isEmpty()) {
                        output = line.trim();
                    }
                }
            }
            int code = proc.waitFor();
            check(code == 0 && "System.Windows.Forms.OpenFileDialog".equals(output),
                    "Windows WinForms OpenFileDialog check failed: rc=" + code + " out=" + output);
        }

        System.out.println("HOST_OS_CROSS_PLATFORM_SMOKE_PASS active=" + active);
    }
}

// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.content.Context;
import android.content.res.Resources;
import android.os.Parcel;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Collections;

/** OSS Licenses uses byte offsets into two resources packaged in the client APK. */
final class Licenses extends Endpoint {
    private static final int MAX_ENTRIES = 8192;
    private static final int MAX_TEXT = 256 * 1024;
    private static final int MAX_OFFSET = 16 * 1024 * 1024;

    Licenses(Context context, ServiceSpec spec) { super(context, spec, spec.descriptor); }

    private static final class Entry implements Comparable<Entry> {
        final String name;
        final long offset;
        final int length;
        final String path;

        Entry(Parcel data) {
            if (data.readInt() != 1) throw new IllegalArgumentException("Expected license entry");
            name = data.readString();
            offset = data.readLong();
            length = data.readInt();
            path = data.readString();
            if (name == null || name.length() > 4096 || offset < 0 || length < 0) {
                throw new IllegalArgumentException("Invalid license entry");
            }
        }

        @Override public int compareTo(Entry other) { return name.compareTo(other.name); }

        void write(Parcel response) {
            response.writeInt(1);
            response.writeString(name);
            response.writeLong(offset);
            response.writeInt(length);
            // Pass the client's original metadata back to that client. Never open this path.
            response.writeString(path);
        }
    }

    private InputStream asset(String name) {
        Resources resources = context.getResources();
        int id = resources.getIdentifier(name, "raw", context.getPackageName());
        return id == 0 ? null : resources.openRawResource(id);
    }

    private static String text(InputStream in, int bytes, boolean exact) throws IOException {
        byte[] buffer = new byte[4096];
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        while (out.size() < bytes) {
            int read = in.read(buffer, 0, Math.min(bytes - out.size(), buffer.length));
            if (read <= 0) break;
            out.write(buffer, 0, read);
        }
        if (exact ? out.size() != bytes : in.read() != -1) return null;
        return new String(out.toByteArray(), StandardCharsets.UTF_8);
    }

    private String detail(String library) {
        if (library == null || library.isEmpty() || library.length() > 4096) return null;
        try (InputStream metadata = asset("third_party_license_metadata")) {
            if (metadata == null) return null;
            String index = text(metadata, MAX_TEXT, false);
            if (index == null) return null;
            String[] lines = index.split("\\r?\\n", MAX_ENTRIES + 1);
            if (lines.length > MAX_ENTRIES) return null;
            for (String line : lines) {
                int space = line.indexOf(' ');
                if (space <= 0 || !library.equals(line.substring(space + 1))) continue;
                int colon = line.indexOf(':');
                if (colon < 1 || colon >= space) return null;
                long offset = Long.parseLong(line.substring(0, colon));
                int length = Integer.parseInt(line.substring(colon + 1, space));
                if (offset < 0 || offset > MAX_OFFSET || length <= 0 || length > MAX_TEXT) return null;
                try (InputStream file = asset("third_party_licenses")) {
                    if (file == null) return null;
                    while (offset > 0) {
                        long skipped = file.skip(offset);
                        if (skipped <= 0) return null;
                        offset -= skipped;
                    }
                    return text(file, length, true);
                }
            }
        } catch (IOException | NumberFormatException | Resources.NotFoundException unavailable) {
            // A null detail asks the SDK to fall back to its own bundled notice.
        }
        return null;
    }

    @Override boolean dispatch(int code, Parcel data, Parcel response) {
        if (response == null || code < 2 || code > 5) return false;
        if (code == 5) {
            int count = data.readInt();
            if (count < -1 || count > MAX_ENTRIES) throw new IllegalArgumentException("License list size");
            ArrayList<Entry> entries = new ArrayList<Entry>();
            for (int i = 0; i < count; i++) entries.add(new Entry(data));
            data.enforceNoDataAvail();
            Collections.sort(entries);
            response.writeNoException();
            response.writeInt(entries.size());
            for (Entry entry : entries) entry.write(response);
        } else {
            String name = data.readString();
            data.enforceNoDataAvail();
            if (code != 4) checkPackage(name);
            response.writeNoException();
            response.writeString(code == 4 ? detail(name) : context.getPackageName());
        }
        return true;
    }
}

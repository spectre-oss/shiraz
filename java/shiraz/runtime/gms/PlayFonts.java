// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.database.Cursor;
import android.database.MatrixCursor;
import android.graphics.Typeface;
import android.net.Uri;
import android.os.ParcelFileDescriptor;
import android.provider.FontsContract.Columns;
import java.io.File;
import java.io.FileNotFoundException;
import java.nio.file.Files;
import java.util.HashMap;
import java.util.Locale;
import java.util.Map;

/** Resolve Android downloadable-font queries against the finite standalone font bundle. */
public final class PlayFonts {
    public static final String AUTHORITY = "com.google.android.gms.fonts";
    private static final String[] COLUMNS = {Columns._ID, Columns.FILE_ID, Columns.TTC_INDEX,
            Columns.VARIATION_SETTINGS, Columns.WEIGHT, Columns.ITALIC, Columns.RESULT_CODE};
    private static final String[] FACES = {
        "Roboto-Regular", "DroidSansMono", "NotoColorEmoji",
        "NotoSans-Regular", "NotoSans-Bold",
        "NotoSerif-Regular", "NotoSerif-Bold", "NotoSerif-Italic", "NotoSerif-BoldItalic",
        "NotoNaskhArabic-Regular", "NotoNaskhArabic-Bold",
        "NotoSansArabic-Regular", "NotoSansArabic-Bold",
        "NotoSansHebrew-Regular", "NotoSansHebrew-Bold",
        "NotoSansLao-Regular", "NotoSansLao-Bold",
        "NotoSansSymbols-Regular", "NotoSansSymbols2-Regular"
    };

    private PlayFonts() {}

    private static File file(int id) {
        if (id < 1 || id > FACES.length) return null;
        String dir = System.getenv("SHIRAZ_FONT_DIR");
        if (dir == null || dir.isEmpty()) dir = System.getenv("SHIRAZ_ANDROID_FONT_DIR");
        if (dir == null || !new File(dir).isAbsolute()) return null;
        File path = new File(dir, FACES[id - 1] + ".ttf");
        if (!path.isFile() || Files.isSymbolicLink(path.toPath())) return null;
        return path;
    }

    private static boolean toggle(String raw) {
        if ("1".equals(raw) || "true".equalsIgnoreCase(raw)) return true;
        if ("0".equals(raw) || "false".equalsIgnoreCase(raw)) return false;
        throw new IllegalArgumentException("Expected 0 or 1");
    }

    private static String decode(String value) { return Uri.decode(value.replace('+', ' ')).trim(); }

    private static final class Match {
        int id, weight = 400, result;
        boolean italic;
        String variation;

        void parse(String query) {
            if (query == null || query.length() > 1024) throw new IllegalArgumentException("Invalid font query");
            String name = query;
            boolean nearest = true;
            int width = 100;
            if (query.indexOf('=') >= 0) {
                Map<String, String> fields = new HashMap<String, String>();
                for (String part : query.split("&", -1)) {
                    int eq = part.indexOf('=');
                    if (eq < 1) throw new IllegalArgumentException("Invalid font parameters");
                    String key = decode(part.substring(0, eq)).toLowerCase(Locale.ROOT);
                    if (fields.put(key, decode(part.substring(eq + 1))) != null) {
                        throw new IllegalArgumentException("Duplicate font parameter");
                    }
                }
                name = fields.get("name");
                if (fields.containsKey("weight")) weight = Integer.parseInt(fields.get("weight"));
                if (fields.containsKey("italic")) italic = toggle(fields.get("italic"));
                if (fields.containsKey("width")) width = Integer.parseInt(fields.get("width"));
                if (fields.containsKey("besteffort")) nearest = toggle(fields.get("besteffort"));
            } else name = decode(query);
            if (name == null || name.trim().isEmpty() || weight < 1 || weight > 1000 || width < 1 || width > 1000) {
                throw new IllegalArgumentException("Invalid font parameters");
            }
            boolean bold = weight >= 600;
            switch (name.toLowerCase(Locale.ROOT).replace(" ", "").replace("-", "")) {
                case "roboto": case "sansserif": id = 1; break;
                case "robotocondensed": id = 1; width = 75; break;
                case "droidsansmono": case "monospace": id = 2; break;
                case "notocoloremoji": case "notoemoji": id = 3; break;
                case "notosans": id = bold ? 5 : 4; break;
                case "notoserif": case "serif": id = (bold ? 7 : 6) + (italic ? 2 : 0); break;
                case "notonaskharabic": id = bold ? 11 : 10; break;
                case "notosansarabic": id = bold ? 13 : 12; break;
                case "notosanshebrew": id = bold ? 15 : 14; break;
                case "notosanslao": id = bold ? 17 : 16; break;
                case "notosanssymbols": id = 18; break;
                case "notosanssymbols2": id = 19; break;
                default: result = Columns.RESULT_CODE_FONT_NOT_FOUND; return;
            }
            if (id == 1) {
                if (!nearest && (italic || weight < 100 || weight > 900 || width < 75 || width > 100)) {
                    result = Columns.RESULT_CODE_FONT_NOT_FOUND;
                    return;
                }
                variation = "'wght' " + Math.max(100, Math.min(900, weight))
                        + ", 'wdth' " + Math.max(75, Math.min(100, width));
            } else if (!nearest && (italic != FACES[id - 1].contains("Italic")
                    || weight != (FACES[id - 1].contains("Bold") ? 700 : 400) || width != 100)) {
                result = Columns.RESULT_CODE_FONT_NOT_FOUND;
                return;
            }
            if (file(id) == null) result = Columns.RESULT_CODE_FONT_UNAVAILABLE;
        }

        Object column(String name) {
            if (Columns._ID.equals(name) || Columns.FILE_ID.equals(name)) return result == 0 ? id : 0;
            if (Columns.WEIGHT.equals(name)) return weight;
            if (Columns.ITALIC.equals(name)) return italic ? 1 : 0;
            if (Columns.VARIATION_SETTINGS.equals(name)) return variation;
            if (Columns.TTC_INDEX.equals(name)) return 0;
            if (Columns.RESULT_CODE.equals(name)) return result;
            return null;
        }
    }

    static Cursor query(String[] columns, String[] selectionArgs) {
        if (columns == null) columns = COLUMNS;
        if (columns.length > 64) throw new IllegalArgumentException("Font projection size");
        MatrixCursor cursor = new MatrixCursor(columns);
        Match match = new Match();
        try { match.parse(selectionArgs != null && selectionArgs.length == 1 ? selectionArgs[0] : null); }
        catch (IllegalArgumentException malformed) { match.result = Columns.RESULT_CODE_MALFORMED_QUERY; }
        Object[] values = new Object[columns.length];
        for (int i = 0; i < columns.length; i++) values[i] = match.column(columns[i]);
        cursor.addRow(values);
        return cursor;
    }

    static ParcelFileDescriptor open(Uri uri, String mode) throws FileNotFoundException {
        String path = uri.getEncodedPath();
        if (!"r".equals(mode) || !AUTHORITY.equals(uri.getAuthority()) || path == null
                || !path.matches("/(?:file/)?[1-9][0-9]?") || uri.getQuery() != null || uri.getFragment() != null) {
            throw new FileNotFoundException("Expected a read-only font ID");
        }
        File selected = file(Integer.parseInt(path.substring(path.lastIndexOf('/') + 1)));
        if (selected == null) throw new FileNotFoundException("Unknown bundled font");
        return ParcelFileDescriptor.open(selected, ParcelFileDescriptor.MODE_READ_ONLY);
    }

    /** Framework resource XML can reference a local family without any network provider. */
    public static Typeface resource(String authority, String pkg, String query) {
        if (!PlayServices.enabled() || !AUTHORITY.equals(authority) || !PlayServices.PACKAGE.equals(pkg)) return null;
        Match match = new Match();
        try { match.parse(query); } catch (IllegalArgumentException malformed) { return null; }
        File font = match.result == 0 ? file(match.id) : null;
        if (font == null) return null;
        Typeface.Builder typeface = new Typeface.Builder(font).setWeight(match.weight).setItalic(match.italic);
        if (match.variation != null) typeface.setFontVariationSettings(match.variation);
        return typeface.build();
    }
}

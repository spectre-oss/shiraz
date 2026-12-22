// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.content.ContentProviderClient;
import android.content.ContentResolver;
import android.database.Cursor;
import android.graphics.Typeface;
import android.net.Uri;
import android.os.CancellationSignal;
import android.os.Looper;
import android.os.OperationCanceledException;
import android.os.ParcelFileDescriptor;
import android.provider.FontRequest;
import android.provider.FontsContract;
import java.io.File;
import java.io.FileNotFoundException;
import java.nio.file.Files;
import java.util.Collections;
import static shiraz.runtime.gms.PlayServicesSmoke.*;

public final class PlayFontsSmoke {
    static final String PROVIDER = GMS + ".fonts";

    private static FontsContract.FontInfo[] query(Client client, String query, int expected) throws Exception {
        FontRequest request = new FontRequest(PROVIDER, GMS, query);
        FontsContract.FontFamilyResult response = FontsContract.fetchFonts(client, null, request);
        check(response.getStatusCode() == FontsContract.FontFamilyResult.STATUS_OK, "font provider");
        FontsContract.FontInfo[] fonts = response.getFonts();
        check(fonts.length == 1 && fonts[0].getResultCode() == expected, "query " + query);
        return fonts;
    }

    private static void denied(ContentResolver resolver, Uri uri, String mode) throws Exception {
        try (ParcelFileDescriptor file = resolver.openFileDescriptor(uri, mode)) {
            throw new AssertionError("exposed " + uri + " with mode " + mode);
        } catch (FileNotFoundException expected) { }
    }

    public static void main(String[] args) throws Exception {
        Looper.prepareMainLooper();
        File dir = Files.createTempDirectory(new File("build").toPath(), "play-fonts-").toFile();
        try (Client client = new Client(dir)) {
            ContentResolver resolver = client.getContentResolver();
            FontsContract.FontInfo[] fonts = query(client, "name=Roboto&weight=550&width=80", 0);
            check(fonts[0].getWeight() == 550 && fonts[0].getAxes().length == 2, "variable axes");
            Typeface roboto = FontsContract.buildTypeface(client, null, fonts);
            check(roboto != null && roboto.getWeight() == 550, "Roboto weight");
            FontsContract.FontInfo[] serif = query(client, "name=Noto+Serif&weight=700&italic=1", 0);
            Typeface bold = FontsContract.buildTypeface(client, null, serif);
            check(bold != null && bold.isBold() && bold.isItalic() && !bold.equals(roboto), "serif face");
            check("font/ttf".equals(resolver.getType(serif[0].getUri())), "type");
            try (ParcelFileDescriptor file = resolver.openFileDescriptor(serif[0].getUri(), "r")) {
                check(file.getStatSize() == new File(System.getenv("SHIRAZ_FONT_DIR"),
                        "NotoSerif-BoldItalic.ttf").length(), "file mapping");
            }
            query(client, "name=Noto%20Sans%20Arabic&weight=700", 0);
            query(client, "Noto Color Emoji", 0);
            query(client, "Noto Sans Symbols", 0);
            query(client, "Noto Sans Symbols2", 0);
            query(client, "name=../private.txt", 1);
            query(client, "name=Noto+Sans&italic=1&besteffort=false", 1);
            query(client, "name=Roboto&weight=5000", 3);
            query(client, "name=Roboto&name=Other", 3);
            try (ContentProviderClient handle = resolver.acquireContentProviderClient(PROVIDER);
                    Cursor cursor = handle.query(Uri.parse("content://" + PROVIDER),
                            new String[]{"font_weight", "result_code"}, "query = ?",
                            new String[]{"name=Roboto&weight=500"}, null)) {
                check(cursor.moveToFirst() && cursor.getInt(0) == 500 && cursor.getInt(1) == 0, "projected columns");
            }
            denied(resolver, fonts[0].getUri(), "rw");
            for (String item : new String[]{"/file/../1", "/file/0", "/file/1%2Fetc", "/file/99", "/file/1?x=y"}) {
                denied(resolver, Uri.parse("content://" + PROVIDER + item), "r");
            }
            FontRequest pinned = new FontRequest(PROVIDER, GMS, "Roboto",
                    Collections.singletonList(Collections.singletonList(new byte[]{1, 2, 3})));
            check(FontsContract.fetchFonts(client, null, pinned).getStatusCode()
                    == FontsContract.FontFamilyResult.STATUS_WRONG_CERTIFICATES, "pin bypass");
            CancellationSignal canceled = new CancellationSignal();
            canceled.cancel();
            try {
                FontsContract.fetchFonts(client, canceled, pinned);
                throw new AssertionError("ignored cancellation");
            } catch (OperationCanceledException expected) { }
        } finally {
            Looper.shirazShutdownMain();
            Files.delete(dir.toPath());
        }
        System.out.println("PLAY_FONTS_OK");
    }
}

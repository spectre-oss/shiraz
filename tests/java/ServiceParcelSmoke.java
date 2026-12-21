// SPDX-License-Identifier: GPL-3.0-only
import android.content.IntentFilter;
import android.content.Intent;
import android.database.CursorWindow;
import android.net.Uri;
import android.os.BadParcelableException;
import android.os.Bundle;
import android.os.Parcel;
import android.os.Parcelable;
import android.os.PatternMatcher;

public final class ServiceParcelSmoke {
    static void check(boolean value, String message) {
        if (!value) throw new AssertionError(message);
    }

    static void uris() {
        Parcel p = Parcel.obtain();
        try {
            Uri.writeToParcel(p, null);
            String[] samples = { "", "content://picker/item%20name", "wear://local/پیام", "custom:opaque?x#part" };
            for (String text : samples) {
                Uri u = Uri.parse(text);
                Uri.writeToParcel(p, u);
                p.writeTypedObject(u, 0);
                p.writeParcelable(u, 0);
                Bundle bundle = new Bundle();
                bundle.putParcelable("u", u);
                p.writeBundle(bundle);
            }
            p.setDataPosition(0);
            check(Uri.CREATOR.createFromParcel(p) == null, "null URI");
            for (String text : samples) {
                Uri u = Uri.parse(text);
                check(u.equals(Uri.CREATOR.createFromParcel(p)), "raw URI");
                check(u.equals(p.readTypedObject(Uri.CREATOR)), "typed URI");
                check(u.equals(p.readParcelable(null)), "URI through class name");
                check(u.equals(p.readBundle().getParcelable("u")), "bundled URI");
            }
            p.enforceNoDataAvail();
            p.setDataPosition(0);
            p.writeInt(7);
            p.setDataPosition(0);
            try {
                Uri.CREATOR.createFromParcel(p);
                throw new AssertionError("invalid URI type");
            } catch (BadParcelableException expected) { }
        } finally { p.recycle(); }
    }

    static void filters() throws Exception {
        IntentFilter source = new IntentFilter("view", "image/*");
        source.addCategory("demo");
        source.setPriority(-2);
        source.addDataScheme("wear");
        source.addDataAuthority("*.local", "8443");
        source.addDataPath("/inbox/", PatternMatcher.PATTERN_PREFIX);
        source.addDataSchemeSpecificPart("offline", PatternMatcher.PATTERN_LITERAL);
        Parcel p = Parcel.obtain();
        try {
            p.writeTypedArray(new IntentFilter[]{source, new IntentFilter(source)}, 0);
            source.addAction("after");
            p.setDataPosition(0);
            for (IntentFilter filter : p.createTypedArray(IntentFilter.CREATOR)) {
                check(filter.getPriority() == -2 && filter.hasCategory("demo")
                        && filter.hasAction("view") && !filter.hasAction("after"), "filter snapshot");
                check(filter.countDataPaths() == 1 && filter.countDataAuthorities() == 1
                        && filter.countDataSchemeSpecificParts() == 1, "URI filter sizes");
                check(filter.getDataAuthority(0).getHost().equals("*.local")
                        && filter.getDataPath(0).getType() == PatternMatcher.PATTERN_PREFIX, "URI details");
                String valid = "wear://phone.local:8443/inbox/42";
                Intent intent = new Intent("view").setDataAndType(Uri.parse(valid), "image/png").addCategory("demo");
                check(filter.match(null, intent, true, "test") >= 0, "intent and explicit MIME");
                check(new Intent("view", Uri.parse(valid)).resolveTypeIfNeeded(null) == null, "no external resolver");
                check(filter.match("view", "image/png", "wear", Uri.parse(valid),
                        java.util.Collections.singleton("demo"), "test") >= 0, "combined match");
                check(filter.matchData("image/gif", "wear", Uri.parse("wear:offline")) >= 0, "opaque match");
                for (String uri : new String[]{"wear://phone.local/inbox/42", "wear://phone.local:8443/outbox/42",
                        "wear://phone.invalid:8443/inbox/42", "wear:unregistered"}) {
                    check(filter.matchData("image/png", "wear", Uri.parse(uri)) == IntentFilter.NO_MATCH_DATA, "URI filter " + uri);
                }
                check(filter.matchData("text/plain", "wear", Uri.parse(valid)) == IntentFilter.NO_MATCH_TYPE, "MIME");
            }
            p.enforceNoDataAvail();
            p.setDataPosition(12);
            p.writeInt(1025);
            p.setDataPosition(0);
            try {
                p.createTypedArray(IntentFilter.CREATOR);
                throw new AssertionError("invalid intent filter");
            } catch (BadParcelableException expected) { }
        } finally { p.recycle(); }
    }

    static void rows() {
        Parcel p = Parcel.obtain();
        try {
            try (CursorWindow source = new CursorWindow("local", 4096)) {
                source.setStartPosition(12);
                check(source.setNumColumns(5) && source.allocRow() && source.allocRow(), "row allocation");
                check(source.putString("پیام", 12, 0) && source.putDouble(4.125, 12, 1)
                        && source.putLong(Long.MIN_VALUE, 12, 2) && source.putBlob(new byte[]{-8, 0, 7}, 12, 3)
                        && source.putNull(12, 4) && source.putString("next", 13, 0), "row data");
                source.writeToParcel(p, 0);
                source.putString("modified", 13, 0);
                source.writeToParcel(p, Parcelable.PARCELABLE_WRITE_RETURN_VALUE);
                try {
                    source.getNumRows();
                    throw new AssertionError("returned window not released");
                } catch (IllegalStateException expected) { }
            }
            p.setDataPosition(0);
            try (CursorWindow copy = CursorWindow.CREATOR.createFromParcel(p);
                 CursorWindow returned = CursorWindow.newFromParcel(p)) {
                check(copy.getStartPosition() == 12 && copy.getNumRows() == 2 && "local".equals(copy.getName()), "dimensions");
                check("پیام".equals(copy.getString(12, 0)) && copy.getDouble(12, 1) == 4.125
                        && copy.getLong(12, 2) == Long.MIN_VALUE && copy.getBlob(12, 3)[0] == -8 && copy.isNull(12, 4), "cells");
                check(copy.getString(13, 0).equals("next") && returned.getString(13, 0).equals("modified"), "independent windows");
            }
            p.enforceNoDataAvail();
            p.setDataPosition(0);
            p.readInt();
            p.readString();
            p.readLong();
            p.readInt();
            p.readInt();
            p.writeInt(Integer.MAX_VALUE);
            p.setDataPosition(0);
            try (CursorWindow ignored = CursorWindow.newFromParcel(p)) {
                throw new AssertionError("impossible dimension");
            } catch (BadParcelableException expected) { }
        } finally { p.recycle(); }
    }

    public static void main(String[] args) throws Exception {
        uris();
        filters();
        rows();
        System.out.println("SERVICE_PARCEL_OK");
    }
}

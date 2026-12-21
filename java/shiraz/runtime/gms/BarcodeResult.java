// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.graphics.Point;
import android.os.Parcel;
import java.util.Calendar;
import java.util.Locale;
import java.util.TimeZone;
import shiraz.internal.zxing.Result;
import shiraz.internal.zxing.ResultPoint;
import shiraz.internal.zxing.client.result.AddressBookParsedResult;
import shiraz.internal.zxing.client.result.CalendarParsedResult;
import shiraz.internal.zxing.client.result.EmailAddressParsedResult;
import shiraz.internal.zxing.client.result.GeoParsedResult;
import shiraz.internal.zxing.client.result.ParsedResult;
import shiraz.internal.zxing.client.result.ResultParser;
import shiraz.internal.zxing.client.result.SMSParsedResult;
import shiraz.internal.zxing.client.result.TelParsedResult;
import shiraz.internal.zxing.client.result.URIParsedResult;
import shiraz.internal.zxing.client.result.WifiParsedResult;

/** Serialize the two Android barcode layouts directly into the caller's reply. */
final class BarcodeResult {
    private final Parcel out;
    // The legacy Vision detail records reserve field 1 for the object version.
    private final int offset;

    static void write(Parcel out, Result value, boolean mlKit) {
        new BarcodeResult(out, mlKit).write(value);
    }

    private BarcodeResult(Parcel out, boolean mlKit) {
        this.out = out;
        this.offset = mlKit ? 0 : 1;
    }

    private void write(Result value) {
        ParsedResult detail = ResultParser.parseResult(value);
        int object = SafeParcel.beginTyped(out);
        version();
        SafeParcel.putInt(out, 1 + offset, BarcodeReader.format(value.getBarcodeFormat()));
        SafeParcel.putString(out, 3, value.getText());
        SafeParcel.putString(out, offset == 0 ? 2 : 4, detail.getDisplayResult());
        SafeParcel.putBytes(out, offset == 0 ? 4 : 16, value.getRawBytes());
        if (offset == 1) SafeParcel.putInt(out, 17, 1);
        ResultPoint[] source = value.getResultPoints();
        Point[] points = new Point[source == null ? 0 : source.length];
        for (int i = 0; i < points.length; i++) {
            ResultPoint p = source[i];
            if (p != null) points[i] = new Point((int) p.getX(), (int) p.getY());
        }
        int corners = SafeParcel.begin(out, 5 + offset);
        out.writeTypedArray(points, 0);
        SafeParcel.finish(out, corners);
        int type = detail(detail, value.getText());
        SafeParcel.putInt(out, 6 - offset, type);
        SafeParcel.finish(out, object);
    }

    private void version() { if (offset != 0) SafeParcel.putInt(out, 1, 1); }
    private void text(int field, String value) { SafeParcel.putString(out, field + offset, value); }
    private void number(int field, int value) { SafeParcel.putInt(out, field + offset, value); }

    private int begin(int field) {
        int mark = SafeParcel.begin(out, field);
        SafeParcel.beginObject(out);
        version();
        return mark;
    }

    private void end(int mark) {
        // A nested SafeParcel has its own eight-byte object header.
        SafeParcel.finish(out, mark + 8);
        SafeParcel.finish(out, mark);
    }

    private int detail(ParsedResult value, String raw) {
        switch (value.getType()) {
            case ADDRESSBOOK: contact((AddressBookParsedResult) value); return 1;
            case EMAIL_ADDRESS:
                EmailAddressParsedResult email = (EmailAddressParsedResult) value;
                int e = begin(7);
                number(1, 0);
                text(2, first(email.getTos(), 0));
                text(3, email.getSubject());
                text(4, email.getBody());
                end(e);
                return 2;
            case ISBN: return 3;
            case TEL:
                int phone = begin(8);
                number(1, 0);
                text(2, ((TelParsedResult) value).getNumber());
                end(phone);
                return 4;
            case PRODUCT: return 5;
            case SMS:
                SMSParsedResult sms = (SMSParsedResult) value;
                int s = begin(9);
                text(1, sms.getBody());
                text(2, first(sms.getNumbers(), 0));
                end(s);
                return 6;
            case URI:
                URIParsedResult uri = (URIParsedResult) value;
                int u = begin(11);
                text(1, uri.getTitle());
                text(2, uri.getURI());
                end(u);
                return 8;
            case WIFI:
                WifiParsedResult wifi = (WifiParsedResult) value;
                int w = begin(10);
                text(1, wifi.getSsid());
                text(2, wifi.getPassword());
                String kind = wifi.getNetworkEncryption();
                number(3, "nopass".equalsIgnoreCase(kind) || "OPEN".equalsIgnoreCase(kind) ? 1 :
                        "WEP".equalsIgnoreCase(kind) ? 3 :
                        "WPA".equalsIgnoreCase(kind) || "WPA2".equalsIgnoreCase(kind) ? 2 : 0);
                end(w);
                return 9;
            case GEO:
                GeoParsedResult geo = (GeoParsedResult) value;
                int g = begin(12);
                SafeParcel.putDouble(out, 1 + offset, geo.getLatitude());
                SafeParcel.putDouble(out, 2 + offset, geo.getLongitude());
                end(g);
                return 10;
            case CALENDAR: event((CalendarParsedResult) value, raw); return 11;
            default: return 7;
        }
    }

    private static String first(String[] values, int index) {
        return values != null && index < values.length ? values[index] : null;
    }

    private void strings(int field, String[] values) {
        if (values == null) return;
        int mark = SafeParcel.begin(out, field + offset);
        out.writeStringArray(values);
        SafeParcel.finish(out, mark);
    }

    private void contact(AddressBookParsedResult value) {
        int mark = begin(14);
        if (value.getNames() != null || value.getPronunciation() != null) {
            int name = begin(1 + offset);
            text(1, first(value.getNames(), 0));
            text(2, value.getPronunciation());
            end(name);
        }
        text(2, value.getOrg());
        text(3, value.getTitle());
        contacts(4, value.getPhoneNumbers(), value.getPhoneTypes());
        contacts(5, value.getEmails(), value.getEmailTypes());
        strings(6, value.getURLs());
        contacts(7, value.getAddresses(), value.getAddressTypes());
        end(mark);
    }

    private void contacts(int field, String[] values, String[] types) {
        if (values == null) return;
        int mark = SafeParcel.begin(out, field + offset);
        int size = Math.min(64, values.length);
        out.writeInt(size);
        for (int i = 0; i < size; i++) {
            int item = SafeParcel.beginTyped(out);
            version();
            String type = first(types, i);
            number(1, "WORK".equalsIgnoreCase(type) ? 1 : "HOME".equalsIgnoreCase(type) ? 2 :
                    field == 4 && "FAX".equalsIgnoreCase(type) ? 3 :
                    field == 4 && "CELL".equalsIgnoreCase(type) ? 4 : 0);
            if (field == 7) strings(2, new String[]{values[i]});
            else text(2, values[i]);
            SafeParcel.finish(out, item);
        }
        SafeParcel.finish(out, mark);
    }

    private void event(CalendarParsedResult value, String raw) {
        int mark = begin(13);
        text(1, value.getSummary());
        text(2, value.getDescription());
        text(3, value.getLocation());
        text(4, value.getOrganizer());
        date(6, raw, "DTSTART", value.getStartTimestamp());
        if (value.getEndTimestamp() >= 0) date(7, raw, "DTEND", value.getEndTimestamp());
        end(mark);
    }

    private void date(int field, String raw, String key, long millis) {
        String original = null;
        for (String line : raw.split("\n")) {
            if (line.startsWith(key + ":") || line.startsWith(key + ";")) {
                original = line.substring(line.indexOf(':') + 1).trim();
                break;
            }
        }
        boolean utc = original != null && original.endsWith("Z");
        Calendar date = Calendar.getInstance(utc ? TimeZone.getTimeZone("UTC") : TimeZone.getDefault(), Locale.ROOT);
        date.setTimeInMillis(millis);
        int mark = begin(field + offset);
        number(1, date.get(Calendar.YEAR));
        number(2, date.get(Calendar.MONTH) + 1);
        number(3, date.get(Calendar.DAY_OF_MONTH));
        number(4, date.get(Calendar.HOUR_OF_DAY));
        number(5, date.get(Calendar.MINUTE));
        number(6, date.get(Calendar.SECOND));
        number(7, utc ? 1 : 0);
        text(8, original);
        end(mark);
    }
}

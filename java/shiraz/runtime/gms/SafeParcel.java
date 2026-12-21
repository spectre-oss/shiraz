// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.os.IBinder;
import android.os.Parcel;
import android.os.Parcelable;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;

/**
 * Bounded, field-numbered objects used by the Play services Binder interfaces.
 * Read directly from Parcel so framework objects and binder references keep
 * their original identity. Unknown fields are skipped without loading classes.
 */
final class SafeParcel {
    private static final int OBJECT = 0x4f45;
    private static final int MAX_FIELDS = 256;
    private static final int MAX_ITEMS = 256;
    private final Parcel data;
    private final HashMap<Integer, Span> fields = new HashMap<Integer, Span>();

    private static final class Span {
        final int start, end;
        Span(int start, int end) { this.start = start; this.end = end; }
    }

    private static IllegalArgumentException invalid() {
        return new IllegalArgumentException("Invalid Play services parcel");
    }

    private static int word(Parcel data, int limit) {
        if (limit - data.dataPosition() < 4) throw invalid();
        return data.readInt();
    }

    private static int end(Parcel data, int header, int limit) {
        int length = header >>> 16;
        if (length == 0xffff) length = word(data, limit);
        if (length < 0 || length > limit - data.dataPosition()) throw invalid();
        return data.dataPosition() + length;
    }

    private SafeParcel(Parcel data, int limit) {
        this.data = data;
        int header = word(data, limit);
        if ((header & 0xffff) != OBJECT) throw invalid();
        int tail = end(data, header, limit);
        while (data.dataPosition() < tail) {
            if (fields.size() >= MAX_FIELDS) throw invalid();
            int h = word(data, tail);
            int next = end(data, h, tail);
            int id = h & 0xffff;
            if (fields.put(id, new Span(data.dataPosition(), next)) != null) throw invalid();
            data.setDataPosition(next);
        }
    }

    static SafeParcel typed(Parcel data) {
        return word(data, data.dataSize()) == 0 ? null : new SafeParcel(data, data.dataSize());
    }

    static SafeParcel required(Parcel data) {
        SafeParcel value = typed(data);
        if (value == null) throw invalid();
        return value;
    }

    private Span span(int id) {
        Span s = fields.get(id);
        return s == null || s.start == s.end ? null : s;
    }

    private interface Decoder<T> {
        T decode(Parcel source, int end);
    }

    private <T> T read(int id, T missing, Decoder<T> decoder) {
        Span s = span(id);
        if (s == null) return missing;
        int previous = data.dataPosition();
        data.setDataPosition(s.start);
        try {
            T value = decoder.decode(data, s.end);
            if (data.dataPosition() != s.end) throw invalid();
            return value;
        } finally {
            data.setDataPosition(previous);
        }
    }

    private static final Decoder<Integer> INT = new Decoder<Integer>() {
        public Integer decode(Parcel p, int end) { return word(p, end); }
    };

    private static final Decoder<Long> LONG = new Decoder<Long>() {
        public Long decode(Parcel p, int end) {
            if (end - p.dataPosition() != 8) throw invalid();
            return p.readLong();
        }
    };

    private static final Decoder<String> TEXT = new Decoder<String>() {
        public String decode(Parcel p, int end) { return p.readString(); }
    };

    private static final Decoder<IBinder> BINDER = new Decoder<IBinder>() {
        public IBinder decode(Parcel p, int end) { return p.readStrongBinder(); }
    };

    private static final Decoder<SafeParcel> NESTED = new Decoder<SafeParcel>() {
        public SafeParcel decode(Parcel p, int end) { return new SafeParcel(p, end); }
    };

    int integer(int id, int missing) { return read(id, missing, INT); }
    long number(int id, long missing) { return read(id, missing, LONG); }
    boolean flag(int id, boolean missing) { return integer(id, missing ? 1 : 0) != 0; }
    float decimal(int id, float missing) {
        return Float.intBitsToFloat(integer(id, Float.floatToIntBits(missing)));
    }
    double real(int id, double missing) {
        return Double.longBitsToDouble(number(id, Double.doubleToLongBits(missing)));
    }
    String string(int id) { return read(id, null, TEXT); }
    IBinder binder(int id) { return read(id, null, BINDER); }
    SafeParcel object(int id) { return read(id, null, NESTED); }

    <T> T parcelable(int id, final Parcelable.Creator<T> creator) {
        return read(id, null, new Decoder<T>() {
            public T decode(Parcel p, int end) { return creator.createFromParcel(p); }
        });
    }

    <T> T[] parcelables(int id, final Parcelable.Creator<T> creator, final int maxCount) {
        return read(id, null, new Decoder<T[]>() {
            public T[] decode(Parcel p, int end) {
                int count = word(p, end);
                if (count == -1) return null;
                if (count < 0 || count > maxCount || count > MAX_ITEMS) throw invalid();
                T[] result = creator.newArray(count);
                for (int i = 0; i < count; i++) {
                    int length = word(p, end);
                    int start = p.dataPosition();
                    if (length < 1 || (length != 1 && length > end - start)) throw invalid();
                    result[i] = creator.createFromParcel(p);
                    if (p.dataPosition() > end || (length != 1 && p.dataPosition() - start != length)) throw invalid();
                }
                return result;
            }
        });
    }

    // A client can supply arbitrary Parcelables, file descriptors and URIs in
    // an asset bundle. Test for absence without instantiating any of them.
    boolean emptyBundle(int id) {
        return read(id, true, new Decoder<Boolean>() {
            public Boolean decode(Parcel p, int end) {
                int present = word(p, end);
                if (present == 0) return true;
                if (present != 1) throw invalid();
                int count = word(p, end);
                if (count < 0) throw invalid();
                if (count > 0) p.setDataPosition(end);
                return count == 0;
            }
        });
    }

    byte[] bytes(int id) {
        return read(id, null, new Decoder<byte[]>() {
            public byte[] decode(Parcel p, int end) { return p.createByteArray(); }
        });
    }

    List<String> strings(int id) {
        return read(id, new ArrayList<String>(), new Decoder<List<String>>() {
            public List<String> decode(Parcel p, int end) {
                int count = word(p, end);
                if (count < -1 || count > MAX_ITEMS) throw invalid();
                List<String> items = new ArrayList<String>();
                for (int i = 0; i < count; i++) {
                    if (end - p.dataPosition() < 4) throw invalid();
                    items.add(p.readString());
                }
                return items;
            }
        });
    }

    static List<SafeParcel> readObjects(Parcel p, int limit) {
        int count = word(p, limit);
        if (count < -1 || count > MAX_ITEMS) throw invalid();
        List<SafeParcel> items = new ArrayList<SafeParcel>();
        for (int i = 0; i < count; i++) {
            int length = word(p, limit);
            if (length < 1) throw invalid();
            int start = p.dataPosition();
            items.add(new SafeParcel(p, limit));
            if (length != 1 && length != p.dataPosition() - start) throw invalid();
        }
        return items;
    }

    List<SafeParcel> objects(int id) {
        return read(id, new ArrayList<SafeParcel>(), new Decoder<List<SafeParcel>>() {
            public List<SafeParcel> decode(Parcel p, int end) { return readObjects(p, end); }
        });
    }

    static int begin(Parcel out, int id) {
        out.writeInt(0xffff0000 | id);
        out.writeInt(0);
        return out.dataPosition();
    }

    static int beginObject(Parcel out) { return begin(out, OBJECT); }

    static int beginTyped(Parcel out) {
        out.writeInt(1);
        return beginObject(out);
    }

    static void finish(Parcel out, int mark) {
        int position = out.dataPosition();
        out.setDataPosition(mark - 4);
        out.writeInt(position - mark);
        out.setDataPosition(position);
    }

    static void putInt(Parcel out, int id, int value) {
        out.writeInt(0x40000 | id);
        out.writeInt(value);
    }

    static void putLong(Parcel out, int id, long value) {
        out.writeInt(0x80000 | id);
        out.writeLong(value);
    }

    static void putDouble(Parcel out, int id, double value) {
        putLong(out, id, Double.doubleToLongBits(value));
    }

    static void putString(Parcel out, int id, String value) {
        if (value == null) return;
        int mark = begin(out, id);
        out.writeString(value);
        finish(out, mark);
    }

    static void putBytes(Parcel out, int id, byte[] value) {
        if (value == null) return;
        int mark = begin(out, id);
        out.writeByteArray(value);
        finish(out, mark);
    }

    static void writeStatus(Parcel out, int code) {
        int mark = beginObject(out);
        putInt(out, 1, code);
        putInt(out, 1000, 1);
        finish(out, mark);
    }

    static void status(Parcel out, int code) {
        out.writeInt(1);
        writeStatus(out, code);
    }
}

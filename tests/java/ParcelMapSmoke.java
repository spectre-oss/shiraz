// SPDX-License-Identifier: GPL-3.0-only
import android.os.BadParcelableException;
import android.os.Parcel;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.LinkedHashMap;
import java.util.Map;

public final class ParcelMapSmoke {
    private static void check(boolean ok) {
        if (!ok) throw new AssertionError("map round trip");
    }

    public static void main(String[] args) {
        Parcel p = Parcel.obtain();
        try {
            Map<String, Integer> items = new LinkedHashMap<String, Integer>();
            items.put("sample", 37);
            items.put("nullable", null);
            items.put(null, -5);
            p.writeMap(null);
            p.writeMap(items);
            p.writeMap(items);
            p.writeMap(items);
            Map<String, Object> parent = new HashMap<String, Object>();
            parent.put("nested", items);
            parent.put("list", new ArrayList<Integer>(items.values()));
            p.writeValue(parent);
            p.setDataPosition(0);
            check(p.readHashMap(null) == null);
            check(items.equals(p.readHashMap(null)));
            check(items.equals(p.readHashMap(null, String.class, Integer.class)));
            Map<String, Integer> target = new HashMap<String, Integer>();
            target.put("existing", 0);
            p.readMap(target, null, String.class, Integer.class);
            check(target.remove("existing") == 0 && target.equals(items));
            check(parent.equals(p.readValue(null, Map.class)));
            p.enforceNoDataAvail();
            p.setDataPosition(0);
            p.writeMap(items);
            p.setDataPosition(0);
            try {
                p.readHashMap(null, String.class, Long.class);
                throw new AssertionError("wrong map value type");
            } catch (BadParcelableException expected) { }
            for (int bad : new int[]{Integer.MAX_VALUE, -2, 65536}) {
                p.setDataPosition(0);
                p.writeInt(bad);
                p.setDataPosition(0);
                try {
                    p.readHashMap(null);
                    throw new AssertionError("map size");
                } catch (BadParcelableException expected) { }
            }
            parent.put("nested", parent);
            try {
                p.writeMap(parent);
                throw new AssertionError("cycle");
            } catch (BadParcelableException expected) { }
            p.setDataPosition(0);
            p.writeMap(items);
            p.setDataPosition(0);
            target.clear();
            p.readMap(target, null);
            check(target.equals(items));
        } finally {
            p.recycle();
        }
        System.out.println("PARCEL_MAP_OK");
    }
}

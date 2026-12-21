// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.graphics.Color;
import android.util.JsonReader;
import android.util.JsonToken;
import java.io.IOException;
import java.io.StringReader;

/** Maps JSON style subset for the layers actually present in the offline map. */
final class MapPalette {
    int land = 0xfff1f0e5, water = 0xffb3d9ed, rivers = 0xff88bddb, borders = 0xffbeb4ac;
    int labels = 0xff344352, halo = 0xfffffff8;

    static MapPalette parse(String json) {
        MapPalette style = new MapPalette();
        if (json == null) return style;
        if (json.length() > 65536) return null;
        try (JsonReader in = new JsonReader(new StringReader(json))) {
            in.beginArray();
            while (in.hasNext()) style.rule(in);
            in.endArray();
            return in.peek() == JsonToken.END_DOCUMENT ? style : null;
        } catch (IOException | IllegalArgumentException | IllegalStateException error) {
            return null;
        }
    }

    private void rule(JsonReader in) throws IOException {
        String feature = "all", element = "all";
        Integer color = null;
        boolean off = false;
        in.beginObject();
        while (in.hasNext()) {
            switch (in.nextName()) {
                case "featureType": feature = in.nextString(); break;
                case "elementType": element = in.nextString(); break;
                case "stylers":
                    in.beginArray();
                    while (in.hasNext()) {
                        in.beginObject();
                        while (in.hasNext()) {
                            switch (in.nextName()) {
                                case "color": color = Color.parseColor(in.nextString()); break;
                                case "visibility": off = "off".equals(in.nextString()); break;
                                default: in.skipValue();
                            }
                        }
                        in.endObject();
                    }
                    in.endArray();
                    break;
                default: in.skipValue();
            }
        }
        in.endObject();
        if (color == null && !off) return;
        int value = off ? 0 : color;
        boolean all = "all".equals(feature);
        if ("all".equals(element) || element.startsWith("geometry")) {
            if (all || feature.startsWith("landscape")) land = value;
            if (all || "water".equals(feature)) { water = value; rivers = value; }
            if (all || feature.equals("administrative") || feature.equals("administrative.country")) borders = value;
        }
        if (all || feature.equals("administrative") || feature.equals("administrative.locality")) {
            if ("labels.text.stroke".equals(element)) halo = value;
            else if (element.startsWith("labels") || "all".equals(element)) labels = value;
        }
    }
}

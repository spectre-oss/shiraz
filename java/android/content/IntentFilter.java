// SPDX-License-Identifier: GPL-3.0-only
package android.content;
import android.net.Uri;
import android.os.*;
import java.util.*;

/** Action, category, MIME and URI matching for bounded Android intent filters. */
public class IntentFilter implements Parcelable {
    public static final int MATCH_ADJUSTMENT_MASK = 65535, MATCH_ADJUSTMENT_NORMAL = 32768,
        MATCH_CATEGORY_EMPTY = 0x100000, MATCH_CATEGORY_SCHEME = 0x200000, MATCH_CATEGORY_HOST = 0x300000,
        MATCH_CATEGORY_PORT = 0x400000, MATCH_CATEGORY_PATH = 0x500000, MATCH_CATEGORY_SCHEME_SPECIFIC_PART = 0x580000,
        MATCH_CATEGORY_TYPE = 0x600000, MATCH_CATEGORY_MASK = 0xfff0000,
        NO_MATCH_TYPE = -1, NO_MATCH_DATA = -2, NO_MATCH_ACTION = -3, NO_MATCH_CATEGORY = -4,
        SYSTEM_HIGH_PRIORITY = 1000, SYSTEM_LOW_PRIORITY = -1000;
    private final ArrayList<String> actions = new ArrayList<String>(), categories = new ArrayList<String>(), types = new ArrayList<String>(), schemes = new ArrayList<String>();
    private final ArrayList<AuthorityEntry> authorities = new ArrayList<AuthorityEntry>();
    private final ArrayList<PatternMatcher> paths = new ArrayList<PatternMatcher>();
    private final ArrayList<PatternMatcher> parts = new ArrayList<PatternMatcher>();
    private int priority, textBytes;
    public IntentFilter() { }
    public IntentFilter(String action) { addAction(action); }
    public IntentFilter(String action, String type) throws MalformedMimeTypeException { addAction(action); addDataType(type); }
    public IntentFilter(IntentFilter source) {
        actions.addAll(source.actions);
        categories.addAll(source.categories);
        types.addAll(source.types);
        schemes.addAll(source.schemes);
        authorities.addAll(source.authorities);
        paths.addAll(source.paths);
        parts.addAll(source.parts);
        priority = source.priority;
        textBytes = source.textBytes;
    }
    public static IntentFilter create(String action, String type) { try { return new IntentFilter(action, type); } catch (MalformedMimeTypeException error) { throw new IllegalArgumentException(error); } }
    public final int shirazByteSize() { return textBytes + 256; }
    public final void setPriority(int value) { priority = value; }
    public final int getPriority() { return priority; }
    private void reserve(int count, String value) {
        if (value.length() > 65536 || count >= 1024 || value.length() * 2L + 32 > 131072 - textBytes) {
            throw new IllegalArgumentException("Intent filter exceeds host limit");
        }
        textBytes += value.length() * 2 + 32;
    }
    private void add(ArrayList<String> values, String value) {
        if (values.contains(Objects.requireNonNull(value))) return;
        reserve(values.size(), value);
        values.add(value);
    }
    public final void addAction(String value) { add(actions, value); }
    public final int countActions() { return actions.size(); }
    public final String getAction(int index) { return actions.get(index); }
    public final boolean hasAction(String action) { return actions.contains(action); }
    public final boolean matchAction(String action) { return hasAction(action); }
    public final Iterator<String> actionsIterator() { return entries(actions); }
    public final void addCategory(String value) { add(categories, value); }
    public final int countCategories() { return categories.size(); }
    public final String getCategory(int index) { return categories.get(index); }
    public final boolean hasCategory(String category) { return categories.contains(category); }
    public final Iterator<String> categoriesIterator() { return entries(categories); }
    public final String matchCategories(Set<String> intentCategories) { if (intentCategories != null) for (String category : intentCategories) if (!categories.contains(category)) return category; return null; }
    public static class MalformedMimeTypeException extends Exception { public MalformedMimeTypeException(String type) { super(type); } }
    public final void addDataType(String type) throws MalformedMimeTypeException {
        int slash = type == null ? -1 : type.indexOf('/');
        if (slash <= 0 || slash == type.length() - 1 || type.indexOf('/', slash + 1) >= 0) throw new MalformedMimeTypeException(type);
        add(types, type);
    }
    private boolean mime(String type) {
        if (type == null) return false;
        for (String candidate : types) {
            if (candidate.equals(type) || candidate.equals("*/*") || type.equals("*/*")) return true;
            int slash = type.indexOf('/'), other = candidate.indexOf('/');
            if (slash > 0 && other == slash && type.regionMatches(0, candidate, 0, slash) && (type.substring(slash + 1).equals("*") || candidate.substring(other + 1).equals("*"))) return true;
        } return false;
    }
    public final boolean hasDataType(String type) { return mime(type); }
    public final int countDataTypes() { return types.size(); }
    public final String getDataType(int index) { String type = types.get(index); return type.endsWith("/*") ? type.substring(0, type.length() - 2) : type; }
    public final Iterator<String> typesIterator() { if (types.isEmpty()) return null; ArrayList<String> result = new ArrayList<String>(); for (int i = 0; i < types.size(); ++i) result.add(getDataType(i)); return Collections.unmodifiableList(result).iterator(); }
    public final void addDataScheme(String value) { add(schemes, value); }
    public final int countDataSchemes() { return schemes.size(); }
    public final String getDataScheme(int index) { return schemes.get(index); }
    public final boolean hasDataScheme(String value) { return schemes.contains(value); }
    public final Iterator<String> schemesIterator() { return entries(schemes); }
    public final void addDataAuthority(String host, String port) {
        AuthorityEntry entry = new AuthorityEntry(Objects.requireNonNull(host), port);
        if (port != null && (entry.getPort() < 0 || entry.getPort() > 65535)) {
            throw new IllegalArgumentException("Invalid URI port");
        }
        reserve(authorities.size(), host);
        authorities.add(entry);
    }
    public final int countDataAuthorities() { return authorities.size(); }
    public final AuthorityEntry getDataAuthority(int index) { return authorities.get(index); }
    public final Iterator<AuthorityEntry> authoritiesIterator() { return entries(authorities); }
    public final boolean hasDataAuthority(Uri data) { return matchDataAuthority(data) >= 0; }
    public final int matchDataAuthority(Uri data) {
        for (AuthorityEntry entry : authorities) {
            int match = entry.match(data);
            if (match >= 0) return match;
        }
        return NO_MATCH_DATA;
    }
    private static <T> Iterator<T> entries(ArrayList<T> values) {
        return values.isEmpty() ? null : Collections.unmodifiableList(new ArrayList<T>(values)).iterator();
    }
    private void addPattern(ArrayList<PatternMatcher> values, String text, int type) {
        if (type < PatternMatcher.PATTERN_LITERAL || type > PatternMatcher.PATTERN_SUFFIX) {
            throw new IllegalArgumentException("Unknown intent pattern type");
        }
        reserve(values.size(), text);
        values.add(new PatternMatcher(text, type));
    }
    private static boolean matches(ArrayList<PatternMatcher> patterns, String text) {
        for (PatternMatcher pattern : patterns) if (pattern.match(text)) return true;
        return false;
    }
    public final void addDataPath(String path, int pattern) { addPattern(paths, path, pattern); }
    public final int countDataPaths() { return paths.size(); }
    public final PatternMatcher getDataPath(int index) { return paths.get(index); }
    public final Iterator<PatternMatcher> pathsIterator() { return entries(paths); }
    public final boolean hasDataPath(String path) { return matches(paths, path); }
    public final void addDataSchemeSpecificPart(String part, int pattern) { addPattern(parts, part, pattern); }
    public final int countDataSchemeSpecificParts() { return parts.size(); }
    public final PatternMatcher getDataSchemeSpecificPart(int index) { return parts.get(index); }
    public final Iterator<PatternMatcher> schemeSpecificPartsIterator() { return entries(parts); }
    public final boolean hasDataSchemeSpecificPart(String text) { return matches(parts, text); }
    public final int matchData(String type, String scheme, Uri data) {
        int result = MATCH_CATEGORY_EMPTY;
        if (types.isEmpty() && schemes.isEmpty()) return type == null && data == null ? result + MATCH_ADJUSTMENT_NORMAL : NO_MATCH_DATA;
        if (!schemes.isEmpty()) {
            if (!schemes.contains(scheme == null ? "" : scheme)) return NO_MATCH_DATA;
            result = MATCH_CATEGORY_SCHEME;
            if (!parts.isEmpty() && data != null && hasDataSchemeSpecificPart(data.getSchemeSpecificPart())) {
                result = MATCH_CATEGORY_SCHEME_SPECIFIC_PART;
            } else if (!authorities.isEmpty()) {
                result = matchDataAuthority(data);
                if (result < 0) return NO_MATCH_DATA;
                if (!paths.isEmpty()) {
                    if (!hasDataPath(data.getPath())) return NO_MATCH_DATA;
                    result = MATCH_CATEGORY_PATH;
                }
            } else if (!parts.isEmpty()) return NO_MATCH_DATA;
        }
        else if (scheme != null && !scheme.isEmpty() && !scheme.equals("content") && !scheme.equals("file")) return NO_MATCH_DATA;
        if (!types.isEmpty()) { if (!mime(type)) return NO_MATCH_TYPE; result = MATCH_CATEGORY_TYPE; }
        else if (type != null) return NO_MATCH_TYPE;
        return result + MATCH_ADJUSTMENT_NORMAL;
    }
    public final int match(String action, String type, String scheme, Uri data, Set<String> intentCategories, String logTag) {
        if (action != null && !hasAction(action)) return NO_MATCH_ACTION;
        int result = matchData(type, scheme, data); if (result < 0) return result;
        return matchCategories(intentCategories) == null ? result : NO_MATCH_CATEGORY;
    }
    public final int match(ContentResolver resolver, Intent intent, boolean resolve, String logTag) {
        String type = resolve ? intent.resolveType(resolver) : intent.getType();
        return match(intent.getAction(), type, intent.getScheme(), intent.getData(), intent.getCategories(), logTag);
    }
    public static final class AuthorityEntry {
        private final String mOrigHost;
        private final String mHost;
        private final boolean mWild;
        private final int mPort;
        public AuthorityEntry(String host, String port) {
            mOrigHost = host;
            mWild = host != null && host.length() > 0 && host.charAt(0) == '*';
            mHost = mWild ? host.substring(1) : host;
            mPort = port != null ? Integer.parseInt(port) : -1;
        }
        public String getHost() { return mOrigHost; }
        public int getPort() { return mPort; }
        @Override public int hashCode() { return 31 * Objects.hashCode(mOrigHost) + mPort; }
        @Override public boolean equals(Object obj) {
            if (!(obj instanceof AuthorityEntry)) return false;
            AuthorityEntry other = (AuthorityEntry) obj;
            return Objects.equals(mOrigHost, other.mOrigHost) && mPort == other.mPort;
        }
        public int match(Uri data) {
            if (data == null) return NO_MATCH_DATA;
            String host = data.getHost();
            if (host == null) return NO_MATCH_DATA;
            if (mWild) {
                if (host.length() < mHost.length()) return NO_MATCH_DATA;
                host = host.substring(host.length() - mHost.length());
            }
            if (mHost == null || !host.equalsIgnoreCase(mHost)) return NO_MATCH_DATA;
            if (mPort >= 0) {
                if (mPort != data.getPort()) return NO_MATCH_DATA;
                return MATCH_CATEGORY_PORT;
            }
            return MATCH_CATEGORY_HOST;
        }
    }
    public int describeContents() { return 0; }
    private static final int FILTER_V1 = 0x49460101;
    public void writeToParcel(Parcel out, int flags) {
        out.writeInt(FILTER_V1);
        out.writeStringList(actions);
        out.writeStringList(categories);
        out.writeStringList(types);
        out.writeStringList(schemes);
        out.writeInt(authorities.size());
        for (AuthorityEntry entry : authorities) {
            out.writeString(entry.getHost());
            out.writeInt(entry.getPort());
        }
        writePatterns(out, paths, flags);
        writePatterns(out, parts, flags);
        out.writeInt(priority);
    }
    private static void writePatterns(Parcel out, ArrayList<PatternMatcher> values, int flags) {
        out.writeInt(values.size());
        for (PatternMatcher value : values) value.writeToParcel(out, flags);
    }
    private static int count(Parcel in) {
        int n = in.readInt();
        if (n < 0 || n > 1024 || n > in.dataAvail() / 4) throw new BadParcelableException("Intent filter size");
        return n;
    }
    private static String text(Parcel in) {
        String s = in.readString();
        if (s == null) throw new BadParcelableException("Null intent filter entry");
        return s;
    }
    public IntentFilter(Parcel in) {
        if (in.readInt() != FILTER_V1) throw new BadParcelableException("Unknown intent filter encoding");
        for (int n = count(in); n > 0; n--) addAction(text(in));
        for (int n = count(in); n > 0; n--) addCategory(text(in));
        try {
            for (int n = count(in); n > 0; n--) addDataType(text(in));
        } catch (MalformedMimeTypeException invalid) { throw new BadParcelableException(invalid); }
        for (int n = count(in); n > 0; n--) addDataScheme(text(in));
        for (int n = count(in); n > 0; n--) {
            String host = text(in);
            int port = in.readInt();
            if (port < -1 || port > 65535) throw new BadParcelableException("Invalid URI port");
            addDataAuthority(host, port < 0 ? null : Integer.toString(port));
        }
        for (int n = count(in); n > 0; n--) addDataPath(text(in), in.readInt());
        for (int n = count(in); n > 0; n--) addDataSchemeSpecificPart(text(in), in.readInt());
        priority = in.readInt();
    }
    public static final Parcelable.Creator<IntentFilter> CREATOR = new Parcelable.Creator<IntentFilter>() {
        public IntentFilter createFromParcel(Parcel in) { return new IntentFilter(in); }
        public IntentFilter[] newArray(int size) { return new IntentFilter[size]; }
    };
}

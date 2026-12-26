// SPDX-License-Identifier: GPL-3.0-only
package android.content.res;
import java.nio.charset.StandardCharsets;
import java.util.Locale;

/** Original-APK resources on an initial API-28/mdpi virtual display. */
public class Resources {
    static { System.loadLibrary("shiraz-resources"); }
    private volatile long handle;
    private volatile ResourcesImpl mResourcesImpl;
    private ClassLoader mClassLoader = ClassLoader.getSystemClassLoader();
    public ClassLoader getClassLoader() { return mClassLoader; }
    private final String apkPath;
    private final String[] splitPaths;
    private Resources parent;
    private Configuration override;
    private DisplayState parentDisplay, publishedDisplay;
    private volatile Configuration contextOverride;
    private int depth;
    private java.util.concurrent.atomic.AtomicInteger familySize = new java.util.concurrent.atomic.AtomicInteger();
    private final java.util.ArrayList<Resources> children = new java.util.ArrayList<Resources>();
    private final boolean processSystem;
    private static Resources system;
    private static int systemWidth=720,systemHeight=1280,systemDensity=160;
    public static synchronized void shirazSetSystemDisplay(int width,int height) {shirazSetSystemDisplay(width,height,systemDensity);}
    public static synchronized void shirazSetSystemDisplay(int width,int height,int density) {
        if(width<1||height<1||width>8192||height>8192||(long)width*height>16*1024*1024)throw new IllegalArgumentException("System display geometry");
        if(density<1||density>1280)throw new IllegalArgumentException("System display density");
        if(system!=null)system.shirazResizeDisplay(width,height,density);
        systemWidth=width;systemHeight=height;systemDensity=density;
        android.graphics.Bitmap.shirazSetDefaultDensity(density);
    }
    public static synchronized Resources getSystem() {
        if(system==null){String framework=System.getProperty("shiraz.frameworkResources");if(framework==null||framework.isEmpty())throw new NotFoundException("Framework resources are not configured");system=new Resources(framework,systemWidth,systemHeight,Locale.getDefault(),true,systemDensity);}
        return system;
    }
    private Configuration configuration;
    private android.util.DisplayMetrics metrics;
    private final android.util.DisplayMetrics baseMetrics;
    private int width, height;
    private AssetManager assets;
    /** Creates an unattached resource facade; an implementation is installed by the runtime. */
    public Resources(ClassLoader classLoader) {
        if (classLoader != null) mClassLoader = classLoader;
        this.apkPath=null;this.splitPaths=new String[0];this.processSystem=false;
        this.baseMetrics=new android.util.DisplayMetrics();
    }
    private Resources(String apk, int width, int height, Locale locale,boolean processSystem) {
        this(apk,width,height,locale,processSystem,160);
    }
    private Resources(String apk,int width,int height,Locale locale,boolean processSystem,int density) {
        this(apk,new String[0],width,height,locale,processSystem,density);
    }
    private Resources(String apk,String[] splits,int width,int height,Locale locale,boolean processSystem,int density) {
        if(density<1||density>1280)throw new IllegalArgumentException("Display density");
        this.processSystem=processSystem; this.apkPath=apk;this.mResourcesImpl=new ResourcesImpl(this);
        if(splits==null)throw new NullPointerException("split paths");
        if(splits.length>256)throw new IllegalArgumentException("Split resource limit");
        this.splitPaths=splits.clone();
        java.util.HashSet<String> paths=new java.util.HashSet<String>();
        byte[][] encodedSplits=new byte[splits.length][];
        byte[] encodedBase;
        try {
            validateArchivePath(apk,paths);
            encodedBase=encodeArchivePath(apk);
            int total=encodedBase.length;
            for(int i=0;i<splitPaths.length;i++) {
                validateArchivePath(splitPaths[i],paths);
                encodedSplits[i]=encodeArchivePath(splitPaths[i]);
                total+=encodedSplits[i].length;
                if(total>16*1048576)throw new IllegalArgumentException("Resource path size limit");
            }
        } catch(java.io.IOException failure) {throw new IllegalArgumentException("Invalid resource archive path",failure);}
        this.width = width; this.height = height;
        configuration = new Configuration(); configuration.fontScale=1; configuration.setLocale(locale);
        configuration.densityDpi = density; configuration.screenWidthDp = Math.max(1,Math.round(width*160f/density)); configuration.screenHeightDp = Math.max(1,Math.round(height*160f/density));
        configuration.smallestScreenWidthDp = Math.min(configuration.screenWidthDp, configuration.screenHeightDp);
        configuration.screenLayout = displayScreenLayout(configuration.screenLayout, configuration.screenWidthDp, configuration.screenHeightDp);
        configuration.orientation = width > height ? Configuration.ORIENTATION_LANDSCAPE : Configuration.ORIENTATION_PORTRAIT;
        configuration.uiMode = Configuration.UI_MODE_TYPE_NORMAL | Configuration.UI_MODE_NIGHT_NO;
        metrics = new android.util.DisplayMetrics(); metrics.widthPixels = width; metrics.heightPixels = height;
        metrics.densityDpi=density;metrics.density=metrics.scaledDensity=density/160f;metrics.xdpi=metrics.ydpi=density;
        baseMetrics = new android.util.DisplayMetrics(); baseMetrics.setTo(metrics);
        String framework = System.getProperty("shiraz.frameworkResources");
        handle = processSystem ? nativeOpenSystem(encodedBase,locale.toLanguageTag(),width,height) : nativeOpen(encodedBase, encodedSplits, framework == null ? null : framework.getBytes(StandardCharsets.UTF_8), locale.toLanguageTag(), width, height);
        if (handle == 0) throw new IllegalStateException("Cannot open APK resource manager");
        try { configure(configuration, metrics); } catch (Throwable error) { nativeClose(handle); handle = 0; throw error; }
    }
    public static Resources shirazOpen(String apk,int width,int height,int density) {
        return new Resources(apk,width,height,Locale.getDefault(),false,density);
    }
    /** Open an already validated installed package's base and ordered resource splits. */
    public static Resources shirazOpen(String apk,String[] splits,int width,int height,int density) {
        return new Resources(apk,splits==null?new String[0]:splits,width,height,Locale.getDefault(),false,density);
    }
    private static void validateArchivePath(String path,java.util.Set<String> paths)throws java.io.IOException {
        if(path==null||path.isEmpty()||path.length()>1048576||path.indexOf('\0')>=0)
            throw new IllegalArgumentException("Invalid resource archive path");
        if(!paths.add(new java.io.File(path).getCanonicalPath()))throw new IllegalArgumentException("Duplicate resource archive");
    }
    private static byte[] encodeArchivePath(String path) {
        byte[] value=path.getBytes(StandardCharsets.UTF_8);
        if(value.length>1048576)throw new IllegalArgumentException("Resource path size limit");
        return value;
    }
    public static Resources shirazOpen(String apk, int width, int height) {
        return new Resources(apk, width, height, Locale.getDefault(),false);
    }
    /** Shares the package archives but owns an independent resource configuration. */
    @Deprecated
    public Resources(AssetManager assets, android.util.DisplayMetrics display, Configuration changes) {
        this(assets.shirazResourceOwner(), assets, display, changes);
    }
    private Resources(Resources source, AssetManager shared, android.util.DisplayMetrics display,
                      Configuration changes) {
        this(source, source.displayState(), shared, display, changes);
    }
    private Resources(Resources source, DisplayState state, AssetManager shared,
                      android.util.DisplayMetrics display, Configuration changes) {
        this(source.apkPath, source.splitPaths, state.physical.widthPixels, state.physical.heightPixels,
             state.configuration.locale, source.processSystem, state.physical.densityDpi);
        try {
            applyConfiguration(state.configuration, state.physical);
            override = changes == null ? new Configuration() : new Configuration(changes);
            if (changes == null) override.fontScale = 0;
            if (display != null && override.densityDpi == 0) override.densityDpi = display.densityDpi;
            applyConfiguration(override, display);
            mClassLoader = source.mClassLoader;
            assets = shared;
            parentDisplay = state;
            source.attachChild(this);
        } catch (Throwable failure) {
            closeOwned();
            throw failure;
        }
    }
    private synchronized void attachChild(Resources child) {
        requireOpen();
        for (java.util.Iterator<Resources> it = children.iterator(); it.hasNext();) {
            if (it.next().handle == 0) it.remove();
        }
        if (depth >= 32) throw new IllegalStateException("Configuration context nesting limit");
        if (familySize.incrementAndGet() > 128) {
            familySize.decrementAndGet();
            throw new IllegalStateException("Configuration resource limit");
        }
        child.familySize = familySize;
        child.depth = depth + 1;
        child.parent = this;
        children.add(child);
    }
    public synchronized Resources shirazWithConfiguration(Configuration changes) {
        if (changes == null) throw new NullPointerException("overrideConfiguration");
        Resources owner = facadeOwner();
        if (owner != null) return owner.shirazWithConfiguration(changes);
        return new Resources(this, null, null, changes);
    }
    /** createConfigurationContext may share resource state for identical
     * overrides. Explicit resource constructors always get their own owner.
     * Never hold a parent's lock while entering an existing child. */
    public synchronized Resources shirazContextResources(Configuration changes) {
        if (changes == null) throw new NullPointerException("overrideConfiguration");
        Resources owner = facadeOwner();
        if (owner != null) return owner.shirazContextResources(changes);
        requireOpen();
        Configuration key = new Configuration(changes);
        for (Resources child : children) {
            if (child.handle != 0 && key.equals(child.contextOverride)) return child;
        }
        Resources child = new Resources(this, null, null, key);
        child.contextOverride = key;
        return child;
    }
    public void shirazClose() {
        if(apkPath==null&&mResourcesImpl!=null)throw new UnsupportedOperationException("A resource facade does not own its resource manager");
        if(processSystem&&parent==null)throw new IllegalStateException("System resources belong to the process");
        closeOwned();
    }
    private void closeOwned() {
        java.util.ArrayList<Resources> owned;
        synchronized(this) {
            if(handle==0)return;
            nativeClose(handle);handle=0;identifiers.clear();valueCache.clear();styleCache.clear();clearXmlCache();
            owned=new java.util.ArrayList<Resources>(children);children.clear();
            if(parent!=null)familySize.decrementAndGet();
        }
        for(Resources child:owned)child.closeOwned();
    }
    /** App resource size qualifiers, excluding the framework APK, for activity resize policy. */
    public synchronized Configuration[] getSizeConfigurations(){
        requireOpen();int[] values=nativeSizeConfigurations(handle);
        if(values==null||values.length%3!=0||values.length>32768*3)throw new IllegalStateException("Invalid resource size configurations");
        Configuration[] result=new Configuration[values.length/3];
        for(int i=0;i<result.length;i++){Configuration value=new Configuration();value.screenWidthDp=values[i*3];value.screenHeightDp=values[i*3+1];value.smallestScreenWidthDp=values[i*3+2];result[i]=value;}
        return result;
    }
    public synchronized AssetManager getAssets() { Resources owner=facadeOwner();if(owner!=null)return mResourcesImpl.getAssets();requireOpen(); if (assets == null) assets = new AssetManager(this); return assets; }
    synchronized String[] shirazAssetArchives(){
        requireOpen();String[] paths=new String[splitPaths.length+1];paths[0]=apkPath;
        System.arraycopy(splitPaths,0,paths,1,splitPaths.length);return paths;
    }
    synchronized long[] shirazOpenAssetStream(String name) throws java.io.IOException {
        requireOpen(); return nativeAssetStream(handle, ("assets/" + name).getBytes(StandardCharsets.UTF_8));
    }
    synchronized long[] shirazOpenAssetFd(String name) throws java.io.IOException {
        requireOpen(); return nativeAssetFd(handle, ("assets/" + name).getBytes(StandardCharsets.UTF_8));
    }
    // Native resource change bits differ from ActivityInfo's public Java masks.
    private static int javaConfigurationFlags(int nativeFlags) {
        int result=nativeFlags & 255;
        if ((nativeFlags & 0x100) != 0) result |= 0x1000;
        if ((nativeFlags & 0x200) != 0) result |= 0x400;
        if ((nativeFlags & 0x800) != 0) result |= 0x100;
        if ((nativeFlags & 0x1000) != 0) result |= 0x200;
        if ((nativeFlags & 0x2000) != 0) result |= 0x800;
        if ((nativeFlags & 0x4000) != 0) result |= 0x2000;
        if ((nativeFlags & 0x10000) != 0) result |= 0x4000;
        if ((nativeFlags & 0x20000) != 0) result |= 0x8000;
        return result;
    }
    // Resource values depend on this manager's configuration, never on a Theme.
    // Keep scalar/bag reference queries separate and bound retained APK strings.
    // Most constructor queries are negative. Cache those with a sentinel
    // so they take just one lookup, and keep at most 1 Mi characters.
    private static final android.util.TypedValue ABSENT_STYLE=new android.util.TypedValue();
    private final ResourceCache<Long,android.util.TypedValue> styleCache=new ResourceCache<>(4096);
    private final java.util.LinkedHashMap<Long,android.util.TypedValue> valueCache=new java.util.LinkedHashMap<Long,android.util.TypedValue>(64,.75f,true);
    private void resourceValue(int id,int density,boolean resolve,boolean allowBag,android.util.TypedValue out){
        long key=((id&0xffffffffL)<<18)|((long)density<<2)|(resolve?2:0)|(allowBag?1:0);
        android.util.TypedValue found=valueCache.get(key);if(found!=null){out.setTo(found);return;}
        int[] fields=new int[6];String[] text=new String[1];nativeValue(handle,id,density,resolve,allowBag,fields,text);assignValue(out,fields,text[0]);
        if(text[0]==null||text[0].length()<=1024){android.util.TypedValue copy=new android.util.TypedValue();copy.setTo(out);valueCache.put(key,copy);if(valueCache.size()>512)valueCache.remove(valueCache.keySet().iterator().next());}
    }
    private static void assignValue(android.util.TypedValue out,int[] value,String text) {
        out.type=value[0]; out.data=value[1]; out.assetCookie=value[2]; out.changingConfigurations=javaConfigurationFlags(value[3]);
        out.resourceId=value[4]; out.density=value[5]; out.string=text;
    }
    public void getValue(int id,android.util.TypedValue out,boolean resolveRefs) { getValueForDensity(id,0,out,resolveRefs); }
    public void getValue(String name,android.util.TypedValue out,boolean resolveRefs) { getValue(getIdentifier(name,"string",null),out,resolveRefs); }
    public synchronized void getValueForDensity(int id,int density,android.util.TypedValue out,boolean resolveRefs) {
        Resources owner=facadeOwner();if(owner!=null){owner.getValueForDensity(id,density,out,resolveRefs);return;}
        if (out == null) throw new NullPointerException("typed value"); requireOpen();
        if (density < 0 || density > 65535) throw new IllegalArgumentException("Resource density");
        resourceValue(id,density,resolveRefs,false,out);
    }
    /** Manifest android:value uses TypedArray semantics. A complex entry
     * resolves to a reference to its bag, unlike scalar getValue(). */
    public synchronized void shirazMetadataValue(int id, android.util.TypedValue out) {
        Resources owner = facadeOwner();
        if (owner != null) { owner.shirazMetadataValue(id, out); return; }
        requireOpen();
        resourceValue(id, 0, true, true, out);
    }
    private android.util.TypedValue scalar(int id,int type) {
        android.util.TypedValue value=new android.util.TypedValue(); getValue(id,value,true);
        if (value.type != type) throw new NotFoundException("Resource 0x"+Integer.toHexString(id)+" has incompatible type "+value.type);
        return value;
    }
    public synchronized float getDimension(int id) { Resources owner=facadeOwner();return owner!=null?owner.getDimension(id):scalar(id,5).getDimension(metrics); }
    public synchronized int getDimensionPixelOffset(int id) { Resources owner=facadeOwner();return owner!=null?owner.getDimensionPixelOffset(id):android.util.TypedValue.complexToDimensionPixelOffset(scalar(id,5).data,metrics); }
    public synchronized int getDimensionPixelSize(int id) { Resources owner=facadeOwner();return owner!=null?owner.getDimensionPixelSize(id):android.util.TypedValue.complexToDimensionPixelSize(scalar(id,5).data,metrics); }
    public float getFraction(int id,int base,int parentBase) { return scalar(id,6).getFraction(base,parentBase); }
    public int getInteger(int id) {
        android.util.TypedValue value=new android.util.TypedValue(); getValue(id,value,true);
        if (value.type < 16 || value.type > 31) throw new NotFoundException("Resource is not an integer"); return value.data;
    }
    public synchronized CharSequence[] getTextArray(int id) { Resources owner=facadeOwner();if(owner!=null)return owner.getTextArray(id);requireOpen(); return nativeTextArray(handle,id); }
    public synchronized String[] getStringArray(int id) { Resources owner=facadeOwner();if(owner!=null)return owner.getStringArray(id);requireOpen(); return nativeTextArray(handle,id); }
    public synchronized int[] getIntArray(int id) { Resources owner=facadeOwner();if(owner!=null)return owner.getIntArray(id);requireOpen(); return nativeIntArray(handle,id); }
    public synchronized TypedArray obtainTypedArray(int id) {
        requireOpen();
        if (id == 0) throw new NotFoundException("Resource ID #0x0");
        Object[] bag = nativeTypedArray(handle, id);
        int[] fields = (int[]) bag[0];
        String[] strings = (String[]) bag[1];
        int count = strings.length;
        android.util.TypedValue[] values = new android.util.TypedValue[count];
        int[] entry = new int[6];
        for (int i = 0; i < count; i++) {
            System.arraycopy(fields, i * 6, entry, 0, 6);
            android.util.TypedValue value = new android.util.TypedValue();
            assignValue(value, entry, strings[i]);
            values[i] = value;
        }
        return new TypedArray(this, null, values, "<array>");
    }
    private static native String[] nativeTextArray(long handle,int id);
    private static native int[] nativeIntArray(long handle,int id);
    private static native Object[] nativeTypedArray(long handle,int id);
    public synchronized CharSequence getQuantityText(int id, int quantity) {
        Resources owner=facadeOwner();if(owner!=null)return owner.getQuantityText(id,quantity);
        requireOpen(); Object[] bag = nativePlural(handle, id);
        int[] keys = (int[]) bag[0]; String[] values = (String[]) bag[1];
        String selected = textFor(keys, values, quantityAttribute(shiraz.runtime.CardinalPlural.select(configuration.locale, quantity)));
        if (selected == null) selected = textFor(keys, values, 0x01000004);
        if (selected == null) throw new NotFoundException("Plural resource 0x" + Integer.toHexString(id) + " quantity=" + quantity);
        return selected;
    }
    public synchronized String getQuantityString(int id, int quantity) { return getQuantityText(id, quantity).toString(); }
    public synchronized String getQuantityString(int id, int quantity, Object... formatArgs) {
        Resources owner=facadeOwner();if(owner!=null)return owner.getQuantityString(id,quantity,formatArgs);
        return String.format(configuration.locale, getQuantityString(id, quantity), formatArgs);
    }
    private static String textFor(int[] keys, String[] values, int attribute) {
        for (int i = 0; i < keys.length; i++) if (keys[i] == attribute && values[i] != null) return values[i];
        return null;
    }
    private static int quantityAttribute(String category) {
        if ("zero".equals(category)) return 0x01000005;
        if ("one".equals(category)) return 0x01000006;
        if ("two".equals(category)) return 0x01000007;
        if ("few".equals(category)) return 0x01000008;
        if ("many".equals(category)) return 0x01000009;
        return 0x01000004;
    }
    private static native Object[] nativePlural(long handle, int id);
    public boolean getBoolean(int id) { return getInteger(id) != 0; }
    public float getFloat(int id) {
        android.util.TypedValue value=new android.util.TypedValue(); getValue(id,value,true);
        if (value.type == 4) return value.getFloat();
        if (value.type >= 16 && value.type <= 31) return value.data;
        throw new NotFoundException("Resource is not numeric");
    }
    // A cookie identifies an APK within this resource owner. Splits may
    // contain different files with the same path. Never expose the retained
    // byte array to a caller, or keep more than 1 MiB of file contents.
    private static final class ResourceCache<K,V> extends java.util.LinkedHashMap<K,V> {
        private final int limit;
        ResourceCache(int limit) { super(16, .75f, true); this.limit = limit; }
        protected boolean removeEldestEntry(java.util.Map.Entry<K,V> entry) { return size() > limit; }
    }
    private final ResourceCache<String, byte[]> smallFiles = new ResourceCache<>(128);
    private final ResourceCache<Integer, String> stringValues = new ResourceCache<>(512);
    private final ResourceCache<ColorQuery, ColorStateList> colorValues = new ResourceCache<>(64);
    synchronized byte[] shirazReadNonAsset(int cookie,String path) {
        requireOpen();
        String key = path.length() <= 256 ? cookie + ":" + path : null;
        if (key != null) {
            byte[] cached = smallFiles.get(key);
            if (cached != null) return cached.clone();
        }
        byte[] bytes = nativeResourceFile(handle,cookie,path.getBytes(StandardCharsets.UTF_8));
        if (key != null && bytes.length <= 8192) smallFiles.put(key, bytes.clone());
        return bytes;
    }
    private byte[] fileBytes(android.util.TypedValue value) {
        requireOpen(); if (value.type != 3 || value.string == null) throw new NotFoundException("Resource is not a packaged file");
        return shirazReadNonAsset(value.assetCookie,value.string.toString());
    }
    public synchronized byte[] shirazReadResourceFile(int id,android.util.TypedValue out) {
        Resources owner=facadeOwner();if(owner!=null)return owner.shirazReadResourceFile(id,out);
        if (out == null) throw new NullPointerException("typed value"); android.util.TypedValue value=new android.util.TypedValue(); getValue(id,value,true);
        byte[] bytes=fileBytes(value); out.setTo(value); return bytes;
    }
    private void clearXmlCache(){
        mResourcesImpl.flushLayoutCache();
        fontCache.clear();
        smallFiles.clear();
        stringValues.clear();
        colorValues.clear();
        styled.clear();
        drawableImages.clear();
        cachedImagePixels=0;
    }
    public ResourcesImpl getImpl(){return mResourcesImpl;}
    public synchronized void setImpl(ResourcesImpl impl){
        if(impl==null)throw new NullPointerException("resource implementation");
        if(mResourcesImpl==impl)return;
        if(apkPath!=null||mResourcesImpl!=null)throw new UnsupportedOperationException("Replacing an attached resource implementation is not supported");
        Resources owner=impl.shirazResourceOwner();if(owner==this)throw new IllegalArgumentException("Recursive resource facade");
        if(impl.getAssets()!=owner.getAssets())throw new UnsupportedOperationException("Custom resource asset managers are not supported");
        mResourcesImpl=impl;
    }
    private Resources facadeOwner(){
        if(apkPath!=null||mResourcesImpl==null)return null;
        Resources owner=mResourcesImpl.shirazResourceOwner();
        if(mResourcesImpl.getAssets()!=owner.getAssets())throw new UnsupportedOperationException("Custom resource asset managers are not supported");
        return owner;
    }
    public synchronized android.view.DisplayAdjustments getDisplayAdjustments(){Resources owner=facadeOwner();if(owner==null)requireOpen();return mResourcesImpl.getDisplayAdjustments();}
    public synchronized XmlResourceParser getXml(int id) {
        Resources owner=facadeOwner();if(owner!=null)return mResourcesImpl.loadXmlResourceParser(id);
        requireOpen();return mResourcesImpl.loadXmlResourceParser(id);
    }
    private final java.util.LinkedHashMap<Integer,android.graphics.Typeface> fontCache=new java.util.LinkedHashMap<Integer,android.graphics.Typeface>(16,.75f,true);
    public synchronized android.graphics.Typeface getFont(int id) {
        requireOpen();android.graphics.Typeface cached=fontCache.get(id);if(cached!=null)return cached;
        android.util.TypedValue value=new android.util.TypedValue();getValue(id,value,true);
        if(value.type!=3||value.string==null)throw new NotFoundException("Resource is not a font");
        String path=value.string.toString();int weight=400,italic=0,ttc=0;
        if(path.endsWith(".xml")) {
            XmlResourceParser parser=getXml(id);int best=Integer.MAX_VALUE;String selected=null;int cookie=0;
            try {
                int event;
                while((event=parser.next())!=org.xmlpull.v1.XmlPullParser.END_DOCUMENT) {
                    if(event!=org.xmlpull.v1.XmlPullParser.START_TAG)continue;
                    if("font-family".equals(parser.getName())) {
                        String authority=null,pkg=null,query=null;
                        boolean provider=false,requiresCertificate=false;
                        for(int i=0;i<parser.getAttributeCount();i++){
                            String name=parser.getAttributeName(i);
                            if(!name.startsWith("fontProvider"))continue;
                            provider=true;
                            if("fontProviderCerts".equals(name)){requiresCertificate=true;continue;}
                            if(!"fontProviderAuthority".equals(name)&&!"fontProviderPackage".equals(name)&&!"fontProviderQuery".equals(name))continue;
                            int res=parser.getAttributeResourceValue(i,0);
                            String text=res==0?parser.getAttributeValue(i):getString(res);
                            if("fontProviderAuthority".equals(name))authority=text;
                            else if("fontProviderPackage".equals(name))pkg=text;
                            else query=text;
                        }
                        if(provider){
                            android.graphics.Typeface local=requiresCertificate?null:shiraz.runtime.gms.PlayFonts.resource(authority,pkg,query);
                            if(local==null)throw new UnsupportedOperationException("Font provider unavailable or unverified");
                            fontCache.put(id,local);
                            if(fontCache.size()>64)fontCache.remove(fontCache.keySet().iterator().next());
                            return local;
                        }
                    }
                    if(!"font".equals(parser.getName()))continue;
                    int resource=0,w=400,it=0,index=0;
                    for(int i=0;i<parser.getAttributeCount();i++) {
                        String name=parser.getAttributeName(i);
                        if("font".equals(name))resource=parser.getAttributeResourceValue(i,0);
                        else if("fontWeight".equals(name))w=parser.getAttributeIntValue(i,400);
                        else if("fontStyle".equals(name))it=parser.getAttributeIntValue(i,0);
                        else if("ttcIndex".equals(name))index=parser.getAttributeIntValue(i,0);
                        else if("fontVariationSettings".equals(name))throw new UnsupportedOperationException("Variable resource fonts are not supported");
                    }
                    int score=Math.abs(w-400)*2+(it==0?0:1);
                    if(resource!=0&&score<best){android.util.TypedValue item=new android.util.TypedValue();getValue(resource,item,true);if(item.string==null)throw new NotFoundException("Invalid font entry");selected=item.string.toString();cookie=item.assetCookie;weight=w;italic=it;ttc=index;best=score;}
                }
            } catch(java.io.IOException|org.xmlpull.v1.XmlPullParserException error){throw new NotFoundException("Cannot read font family",error);} finally {parser.close();}
            if(selected==null)throw new NotFoundException("Empty font family");path=selected;value.assetCookie=cookie;
        }
        android.graphics.FontFamily family=new android.graphics.FontFamily();
        if(!family.addFontFromAssetManager(getAssets(),path,value.assetCookie,false,ttc,weight,italic,null)||!family.freeze())throw new NotFoundException("Cannot load font resource #"+Integer.toHexString(id));
        android.graphics.Typeface result=android.graphics.Typeface.createFromFamiliesWithDefault(new android.graphics.FontFamily[]{family},weight,italic);
        fontCache.put(id,result);if(fontCache.size()>64)fontCache.remove(fontCache.keySet().iterator().next());
        return result;
    }
    public XmlResourceParser getLayout(int id) { return getXml(id); }
    public XmlResourceParser getAnimation(int id) { return getXml(id); }
    public synchronized AssetFileDescriptor openRawResourceFd(int id) throws NotFoundException {
        requireOpen();android.util.TypedValue value=new android.util.TypedValue();getValue(id,value,true);
        if(value.type!=3||value.string==null)throw new NotFoundException("Resource is not a packaged file");
        long[] region=nativeResourceFd(handle,value.assetCookie,value.string.toString().getBytes(StandardCharsets.UTF_8));
        if(region==null)return null;
        int raw=(int)region[0];android.os.ParcelFileDescriptor descriptor=null;
        try{descriptor=android.os.ParcelFileDescriptor.adoptFd(raw);raw=-1;return new AssetFileDescriptor(descriptor,region[1],region[2]);}
        catch(Throwable failure){if(descriptor!=null)try{descriptor.close();}catch(java.io.IOException close){failure.addSuppressed(close);}throw failure;}
        finally{if(raw>=0)shiraz.runtime.NativeFd.closeRawQuietly(raw);}
    }
    private static native long[] nativeResourceFd(long handle,int cookie,byte[] path);
    public java.io.InputStream openRawResource(int id) { return openRawResource(id,new android.util.TypedValue()); }
    public java.io.InputStream openRawResource(int id,android.util.TypedValue out) { return new java.io.ByteArrayInputStream(shirazReadResourceFile(id,out)); }
    public android.graphics.drawable.Drawable getDrawable(int id) { return getDrawable(id,null); }
    private final java.util.ArrayList<Integer> drawableStack=new java.util.ArrayList<Integer>();
    private int drawableNodes; private long drawableBytes,drawablePixels;
    public synchronized void shirazClaimDrawableNode() { if(drawableStack.isEmpty()) throw new IllegalStateException("No drawable inflation"); if(++drawableNodes>1024) throw new IllegalArgumentException("Drawable inflation node budget"); }
    // Keep only decoded, immutable pixels. Each use gets its own tint, state,
    // callback and bounds. A live Drawable may outlast this resource cache.
    private static final long IMAGE_PIXEL_LIMIT=4L*1024*1024;
    private final java.util.LinkedHashMap<String,DrawableImage> drawableImages=new java.util.LinkedHashMap<>(16,.75f,true);
    private long cachedImagePixels;
    private static final class DrawableImage {
        final android.graphics.Bitmap bitmap;
        final int length,density,generation;
        final long pixels,thread;
        final boolean premultiplied;
        DrawableImage(android.graphics.Bitmap bitmap,int length){
            this.bitmap=bitmap;this.length=length;density=bitmap.getDensity();
            generation=bitmap.getGenerationId();premultiplied=bitmap.isPremultiplied();
            pixels=(long)bitmap.getWidth()*bitmap.getHeight();thread=Thread.currentThread().getId();
        }
        boolean valid(){
            return thread==Thread.currentThread().getId()&&!bitmap.isRecycled()&&!bitmap.isMutable()
                &&bitmap.getGenerationId()==generation&&bitmap.getDensity()==density&&bitmap.isPremultiplied()==premultiplied;
        }
    }
    private void rememberImage(String key,DrawableImage image){
        if(image.pixels>IMAGE_PIXEL_LIMIT||image.bitmap.isMutable())return;
        DrawableImage previous=drawableImages.put(key,image);
        cachedImagePixels+=image.pixels-(previous==null?0:previous.pixels);
        while(drawableImages.size()>48||cachedImagePixels>IMAGE_PIXEL_LIMIT){
            java.util.Iterator<DrawableImage> it=drawableImages.values().iterator();
            cachedImagePixels-=it.next().pixels;it.remove();
        }
    }
    private void claimDrawableBytes(int length){
        drawableBytes+=length;
        if(drawableBytes>32L*1024*1024)throw new IllegalArgumentException("Drawable inflation byte budget");
    }
    public android.graphics.drawable.Drawable getDrawable(int id,Theme theme) {
        Resources owner=facadeOwner();if(owner!=null)return owner.getDrawable(id,theme);
        if(theme!=null&&theme.owner()!=this){Theme local=newThemeFor(this);local.setTo(theme);theme=local;}
        synchronized(this){
        if(drawableStack.size()>=32 || drawableStack.contains(id)) throw new NotFoundException("Drawable reference cycle/depth");
        if(drawableStack.isEmpty()) {drawableNodes=0;drawableBytes=drawablePixels=0;}
        drawableStack.add(id);
        try { shirazClaimDrawableNode(); return loadDrawable(id,theme); } finally { drawableStack.remove(drawableStack.size()-1); }
        }
    }
    private android.graphics.drawable.Drawable loadDrawable(int id,Theme theme) {
        if (theme != null && theme.owner() != this) throw new UnsupportedOperationException("Cross-manager drawable themes are not implemented");
        android.util.TypedValue value=new android.util.TypedValue(); getValue(id,value,true); int flags=value.changingConfigurations;
        if (value.type == 2 && (theme == null || !theme.resolveAttribute(value.data,value,true))) throw new NotFoundException("Drawable requires a theme");
        flags |= value.changingConfigurations; android.graphics.drawable.Drawable drawable;
        if (value.type >= 28 && value.type <= 31) drawable=new android.graphics.drawable.ColorDrawable(value.data);
        else if (value.type == 3 && value.string != null) {
            String filename=value.string.toString();
            String key=value.assetCookie+":"+value.density+":"+metrics.densityDpi+":"+filename;
            DrawableImage image=drawableImages.get(key);
            byte[] encoded=null;
            if(image!=null&&image.valid())claimDrawableBytes(image.length);
            else {
                image=null;
                encoded=fileBytes(value);
                claimDrawableBytes(encoded.length);
            }
            boolean compiledXml=encoded!=null && encoded.length>=4 && encoded[0]==3 && encoded[1]==0 && encoded[2]==8 && encoded[3]==0;
            if (filename.endsWith(".xml") || compiledXml) drawable=shiraz.runtime.DrawableXml.inflate(this,theme,encoded);
            else {
                if(image==null){
                    android.graphics.Bitmap decoded=android.graphics.BitmapFactory.shirazDrawableSource(this,value,encoded);
                    if(decoded==null)throw new NotFoundException("Cannot decode image drawable");
                    image=new DrawableImage(decoded,encoded.length);
                }
                android.graphics.Bitmap bitmap=image.bitmap;
                // Charge the full logical raster to the inflation budget even
                // when the GPU can sample a smaller immutable source.
                drawablePixels+=(long)bitmap.getScaledWidth(metrics.densityDpi)*bitmap.getScaledHeight(metrics.densityDpi);
                if(drawablePixels>16L*1024*1024) {
                    if(encoded!=null)bitmap.recycle();
                    throw new IllegalArgumentException("Drawable inflation pixel budget");
                }
                if(encoded!=null)rememberImage(key,image);
                drawable=bitmap.getNinePatchChunk()==null?android.graphics.drawable.BitmapDrawable.shirazResource(this,bitmap):new android.graphics.drawable.NinePatchDrawable(this,bitmap,bitmap.getNinePatchChunk(),null,filename);
            }
        } else throw new NotFoundException("Resource is not a drawable");
        drawable.setChangingConfigurations(drawable.getChangingConfigurations()|flags); return drawable;
    }
    public CharSequence getText(int id) { return getString(id); }
    public CharSequence getText(int id,CharSequence fallback) {
        if(id==0)return fallback;
        try{return getText(id);}catch(NotFoundException missing){return fallback;}
    }
    public synchronized String getString(int id) {
        Resources owner=facadeOwner();if(owner!=null)return owner.getString(id);
        requireOpen();
        String value = stringValues.get(id);
        if (value != null) return value;
        value = nativeString(handle, id);
        if (value != null && value.length() <= 256) stringValues.put(id, value);
        return value;
    }
    public synchronized String getString(int id, Object... formatArgs) { Resources owner=facadeOwner();if(owner!=null)return owner.getString(id,formatArgs);requireOpen(); return String.format(configuration.locale, getString(id), formatArgs); }
    public synchronized Configuration getConfiguration() {
        Resources owner=facadeOwner();if(owner!=null)return owner.getConfiguration();
        requireOpen(); return new Configuration(configuration);
    }
    public synchronized android.util.DisplayMetrics getDisplayMetrics() {
        Resources owner=facadeOwner();if(owner!=null)return owner.getDisplayMetrics();
        requireOpen(); android.util.DisplayMetrics copy = new android.util.DisplayMetrics(); copy.setTo(metrics); return copy;
    }
    public synchronized android.util.DisplayMetrics shirazBaseDisplayMetrics() {
        requireOpen(); android.util.DisplayMetrics copy = new android.util.DisplayMetrics(); copy.setTo(baseMetrics); return copy;
    }
    private static final class DisplayState {
        final Configuration configuration; final android.util.DisplayMetrics physical;
        DisplayState(Configuration c,android.util.DisplayMetrics p){configuration=c;physical=p;}
    }
    private synchronized DisplayState displayState(){
        requireOpen();
        // Children read these private snapshots at every resource lookup.
        // Replace the snapshot on configuration changes, never mutate one
        // that is already in use by another thread.
        if(publishedDisplay==null){
            android.util.DisplayMetrics p=new android.util.DisplayMetrics();p.setTo(baseMetrics);
            publishedDisplay=new DisplayState(new Configuration(configuration),p);
        }
        return publishedDisplay;
    }
    /** Host-only resize; applications cannot resize the window through updateConfiguration. */
    public synchronized Configuration shirazPreviewInheritedConfiguration(Configuration rootConfiguration) {
        if(rootConfiguration==null)throw new NullPointerException("configuration");
        Resources owner=facadeOwner();if(owner!=null)return owner.shirazPreviewInheritedConfiguration(rootConfiguration);
        requireOpen();
        Configuration next=parent==null?new Configuration(rootConfiguration):parent.shirazPreviewInheritedConfiguration(rootConfiguration);
        if(parent!=null)next.updateFrom(override);return next;
    }
    public synchronized Configuration shirazPreviewDisplay(int newWidth,int newHeight) {return shirazPreviewDisplay(newWidth,newHeight,metrics.densityDpi);}
    public synchronized Configuration shirazPreviewDisplay(int newWidth,int newHeight,int density) {
        requireOpen();if(parent!=null)throw new IllegalStateException("Only the display owner can resize resources");
        if(newWidth<1||newHeight<1||newWidth>8192||newHeight>8192||(long)newWidth*newHeight>16*1024*1024)throw new IllegalArgumentException("Display geometry");

        Configuration next=new Configuration(configuration);
        if(density<1||density>1280)throw new IllegalArgumentException("Display density");
        next.densityDpi=density;
        int wd=Math.max(1,Math.round(newWidth*160f/density)),hd=Math.max(1,Math.round(newHeight*160f/density));
        if(wd>8192||hd>8192)throw new IllegalArgumentException("Display dp geometry");
        next.screenWidthDp=wd;next.screenHeightDp=hd;next.smallestScreenWidthDp=Math.min(wd,hd);
        next.orientation=newWidth>newHeight?Configuration.ORIENTATION_LANDSCAPE:Configuration.ORIENTATION_PORTRAIT;
        next.screenLayout=displayScreenLayout(next.screenLayout,wd,hd);
        return next;
    }
    private static int displayScreenLayout(int current,int wd,int hd) {
        int longer=Math.max(wd,hd),shorter=Math.min(wd,hd);
        int size=longer<470?1:longer>=960&&shorter>=720?4:longer>=640&&shorter>=480?3:2;
        int aspect=longer>=470&&longer*3/5>=shorter-1?32:16;
        return (current&~63)|size|aspect;
    }
    public synchronized void shirazResizeDisplay(int newWidth,int newHeight) {resizeDisplay(newWidth,newHeight,metrics.densityDpi,false);}
    public synchronized void shirazResizeDisplay(int newWidth,int newHeight,int density) {resizeDisplay(newWidth,newHeight,density,true);}
    private void resizeDisplay(int newWidth,int newHeight,int density,boolean hostDensity) {
        Configuration next=shirazPreviewDisplay(newWidth,newHeight,density);
        if(width==newWidth&&height==newHeight&&metrics.densityDpi==density&&(!hostDensity||baseMetrics.densityDpi==density))return;
        android.util.DisplayMetrics dm=new android.util.DisplayMetrics();dm.setTo(metrics);dm.widthPixels=newWidth;dm.heightPixels=newHeight;
        dm.densityDpi=density;dm.density=density/160f;dm.scaledDensity=dm.density*next.fontScale;dm.xdpi=dm.ydpi=density;
        configure(next,dm);
        width=newWidth;height=newHeight;configuration=next;metrics=dm;contextOverride=null;
        baseMetrics.widthPixels=newWidth;baseMetrics.heightPixels=newHeight;if(hostDensity)baseMetrics.setTo(dm);
    }
    private void requireOpen() {
        if(handle==0&&apkPath==null&&mResourcesImpl!=null)throw new UnsupportedOperationException("This resource facade operation is not implemented");
        if(handle==0)throw new IllegalStateException("Resources are closed");
        if(parent!=null) {
            DisplayState state=parent.displayState();
            if(state!=parentDisplay||width!=state.physical.widthPixels||height!=state.physical.heightPixels) {
                Configuration next=new Configuration(state.configuration);next.updateFrom(override);
                android.util.DisplayMetrics dm=new android.util.DisplayMetrics();dm.setTo(metrics);dm.widthPixels=state.physical.widthPixels;dm.heightPixels=state.physical.heightPixels;
                dm.densityDpi=next.densityDpi;dm.density=next.densityDpi/160f;dm.scaledDensity=dm.density*next.fontScale;dm.xdpi=dm.ydpi=next.densityDpi;
                configure(next,dm);width=dm.widthPixels;height=dm.heightPixels;configuration=next;metrics=dm;parentDisplay=state;baseMetrics.setTo(state.physical);
            }
        }
    }
    public synchronized void updateConfiguration(Configuration changes, android.util.DisplayMetrics display) {
        Resources owner=facadeOwner();if(owner!=null){owner.updateConfiguration(changes,display);return;}
        // A direct update can change this child's override. Inherited
        // changes still propagate lazily from the same parent in requireOpen.
        contextOverride=null;
        applyConfiguration(changes, display);
    }
    // Constructors must not call a subclass override before its fields exist.
    private void applyConfiguration(Configuration changes, android.util.DisplayMetrics display) {
        requireOpen();
        Configuration next = new Configuration(configuration);
        if (changes != null) {
            Configuration c = new Configuration(changes);
            if (c.getLocales().size() > 1) throw new UnsupportedOperationException("Multiple resource fallback locales are not implemented");
            if (!Float.isFinite(c.fontScale) || c.fontScale < 0 || (c.screenLayout & ~255) != 0)
                throw new IllegalArgumentException("Invalid resource configuration override");
            next.updateFrom(c);
        }
        android.util.DisplayMetrics dm = new android.util.DisplayMetrics(); dm.setTo(metrics);
        if (display != null) {
            dm.setTo(display);
            if (dm.widthPixels != width || dm.heightPixels != height)
                throw new UnsupportedOperationException("Resource updates cannot resize the host window");
            if (changes == null || changes.densityDpi == 0) next.densityDpi = dm.densityDpi;
        }
        if (!Float.isFinite(next.fontScale) || next.fontScale <= 0 || next.fontScale > 10 || next.densityDpi < 1 || next.densityDpi > 1280
                || next.screenWidthDp < 1 || next.screenWidthDp > 8192 || next.screenHeightDp < 1 || next.screenHeightDp > 8192
                || next.smallestScreenWidthDp < 1 || next.smallestScreenWidthDp > 8192 || next.orientation < 1 || next.orientation > 2
                || (next.screenLayout & ~255) != 0 || (next.uiMode & ~63) != 0)
            throw new IllegalArgumentException("Invalid resource configuration");
        dm.densityDpi = next.densityDpi; dm.density = next.densityDpi / 160f; dm.scaledDensity = dm.density * next.fontScale;
        dm.xdpi = dm.ydpi = next.densityDpi;
        configure(next, dm); configuration = next; metrics = dm;
        if(parent!=null) {
            if(changes!=null)override.updateFrom(changes);
            if(display!=null&&(changes==null||changes.densityDpi==0))override.densityDpi=display.densityDpi;
        }
    }
    private long themeGeneration;
    synchronized long shirazResourceGeneration(){requireOpen();return themeGeneration;}
    private void configure(Configuration c, android.util.DisplayMetrics dm) {
        nativeConfigure(handle, c.locale.toLanguageTag(), new int[]{dm.widthPixels, dm.heightPixels, dm.densityDpi, c.screenWidthDp,
            c.screenHeightDp, c.smallestScreenWidthDp, c.orientation, c.screenLayout, c.uiMode});
        publishedDisplay=null;themeGeneration++;valueCache.clear();styleCache.clear();clearXmlCache();
    }
    public synchronized Theme newTheme() {
        Resources owner=facadeOwner();
        return owner==null?newThemeFor(this):owner.newThemeFor(this);
    }
    private synchronized Theme newThemeFor(Resources view) { requireOpen(); return new Theme(view); }
    public int getColor(int id) { return getColor(id, null); }
    public int getColor(int id, Theme theme) { return loadColors(id, theme, true).getDefaultColor(); }
    public ColorStateList getColorStateList(int id) { return getColorStateList(id, null); }
    public ColorStateList getColorStateList(int id, Theme theme) { return loadColors(id, theme, false); }
    // Theme.sequence() returns an immutable snapshot. The lookup is owned by
    // the target configuration, even for a theme from another resource owner.
    private static final class ColorQuery {
        final int id;
        final int[] styles;
        final boolean integers;
        ColorQuery(int id, int[] styles, boolean integers) {
            this.id = id;
            this.styles = styles;
            this.integers = integers;
        }
        public int hashCode() {
            return (id * 31 + java.util.Arrays.hashCode(styles)) * 31 + (integers ? 1 : 0);
        }
        public boolean equals(Object other) {
            if (!(other instanceof ColorQuery)) return false;
            ColorQuery q = (ColorQuery) other;
            return id == q.id && integers == q.integers && java.util.Arrays.equals(styles, q.styles);
        }
    }
    private ColorStateList loadColors(int id, Theme theme, boolean integers) {
        Resources owner=facadeOwner();if(owner!=null)return owner.loadColors(id,theme,integers);
        int[] styles=null;
        if(theme!=null){
            Resources source=theme.owner();
            if(!apkPath.equals(source.apkPath)||!java.util.Arrays.equals(splitPaths,source.splitPaths)||processSystem!=source.processSystem)
                throw new UnsupportedOperationException("Color themes between different APKs are not implemented");
            // Snapshot before taking this manager's lock: opposite-direction lookups
            // must not nest two resource-owner monitors. Resolve against our config.
            synchronized(source){source.requireOpen();styles=theme.sequence();}
        }
        synchronized(this){
        requireOpen();
        ColorQuery key = styles == null || styles.length <= 64 ? new ColorQuery(id, styles, integers) : null;
        if (key != null) {
            ColorStateList cached = colorValues.get(key);
            if (cached != null) return cached;
        }
        int[] packed = nativeColorList(handle, id, styles, integers);
        int count = packed[0], offset = 1; int[] colors = new int[count]; int[][] states = new int[count][];
        int[][] deferred = new int[count][]; boolean hasDeferred = false;
        for (int i = 0; i < count; ++i) {
            colors[i] = packed[offset++];
            int colorAttr = packed[offset++], alphaAttr = packed[offset++], base = packed[offset++], alpha = packed[offset++];
            if (colorAttr != 0 || alphaAttr != 0) { deferred[i] = new int[]{colorAttr, alphaAttr, base, alpha}; hasDeferred = true; }
            int size = packed[offset++]; states[i] = new int[size];
            System.arraycopy(packed, offset, states[i], 0, size); offset += size;
        }
        ColorStateList result = new ColorStateList(states, colors, hasDeferred ? deferred : null);
        if (key != null && packed.length <= 512) colorValues.put(key, result);
        return result;
        }
    }
    public TypedArray obtainAttributes(android.util.AttributeSet set,int[] attrs){return styledAttributes(null,set,attrs,0,0);}
    private boolean styleValue(int style,int attr,android.util.TypedValue out) {
        long key=((long)style<<32)|(attr&0xffffffffL);android.util.TypedValue found=styleCache.get(key);
        if(found==ABSENT_STYLE)return false;
        if(found!=null){out.setTo(found);return true;}
        int[] fields=new int[6];String[] text=new String[1];boolean present=nativeStyleValue(handle,style,attr,fields,text);
        if(present)assignValue(out,fields,text[0]);
        if(!present)styleCache.put(key,ABSENT_STYLE);
        else if(text[0]==null||text[0].length()<=256){
            android.util.TypedValue copy=new android.util.TypedValue();
            copy.setTo(out);styleCache.put(key,copy);
        }
        return present;
    }
    private static native boolean nativeStyleValue(long handle,int style,int attr,int[] out,String[] text);
    // Activity recreation often produces an equivalent Theme. Key by its
    // immutable style history without retaining that Theme or its Activity.
    private final ResourceCache<StyleQuery,StyledValues> styled=new ResourceCache<>(1024);
    // XML cursors can share a document. The runtime exposes mutable node
    // lists, so a position alone doesn't guarantee identical attributes.
    // The individual Attribute and Value objects are immutable.
    private static final class StyledValues {
        final android.util.TypedValue[] values;
        final shiraz.runtime.BinaryXml.Attribute[] explicit;
        final int styleIndex;
        StyledValues(android.util.TypedValue[] values,shiraz.runtime.BinaryXml.Node node){
            this.values=values;
            styleIndex=node==null?-1:node.styleIndex;
            explicit=node==null?null:node.attributes.toArray(new shiraz.runtime.BinaryXml.Attribute[node.attributes.size()]);
        }
        boolean matches(shiraz.runtime.BinaryXml.Node node){
            if(node==null)return explicit==null;
            if(explicit==null||node.styleIndex!=styleIndex||node.attributes.size()!=explicit.length)return false;
            for(int i=0;i<explicit.length;i++)if(explicit[i]!=node.attributes.get(i))return false;
            return true;
        }
        static boolean cacheable(android.util.TypedValue[] values,shiraz.runtime.BinaryXml.Node node){
            long chars=0;
            for(android.util.TypedValue item:values)if(item!=null&&item.string!=null)chars+=item.string.length();
            if(node!=null)for(shiraz.runtime.BinaryXml.Attribute attr:node.attributes){
                if(attr.name!=null)chars+=attr.name.length();
                if(attr.namespace!=null)chars+=attr.namespace.length();
                if(attr.value.text!=null)chars+=attr.value.text.length();
            }
            return chars<=2048;
        }
    }
    private static final class StyleQuery {
        final Object source;final int position,defAttr,defRes;final int[] attrs,styles;
        StyleQuery(shiraz.runtime.CompiledXmlParser parser,int[] attrs,int defAttr,int defRes,int[] styles){
            source=parser==null?null:parser.shirazSourceKey();
            position=parser==null?-1:parser.shirazPosition();
            this.defAttr=defAttr;this.defRes=defRes;this.attrs=attrs.clone();this.styles=styles;
        }
        public int hashCode(){return System.identityHashCode(source)*31+position*17+defAttr+defRes+java.util.Arrays.hashCode(attrs)+31*java.util.Arrays.hashCode(styles);}
        public boolean equals(Object other){if(!(other instanceof StyleQuery))return false;StyleQuery q=(StyleQuery)other;return source==q.source&&position==q.position&&defAttr==q.defAttr&&defRes==q.defRes&&java.util.Arrays.equals(attrs,q.attrs)&&java.util.Arrays.equals(styles,q.styles);}
    }
    private TypedArray styledAttributes(Theme base,android.util.AttributeSet set,int[] attrs,int defAttr,int defRes) {
        return styledAttributes(base,set,attrs,defAttr,defRes,this);
    }
    private TypedArray styledAttributes(Theme base,android.util.AttributeSet set,int[] attrs,int defAttr,int defRes,Resources view) {
        Resources owner=facadeOwner();if(owner!=null)return owner.styledAttributes(base,set,attrs,defAttr,defRes,view);
        if(attrs==null)throw new NullPointerException("attrs");
        if(attrs.length>4096)throw new IllegalArgumentException("Attribute query limit");
        if(set!=null&&!(set instanceof shiraz.runtime.CompiledXmlParser))throw new UnsupportedOperationException("Only compiled XML attributes are implemented");
        synchronized(this) {
            requireOpen();
            shiraz.runtime.BinaryXml.Node node=set==null?null:((shiraz.runtime.CompiledXmlParser)set).shirazNode();
            if(set!=null&&(node==null||set.getAttributeCount()<0))throw new IllegalStateException("Attributes require an XML start tag");
            StyleQuery query=null;
            if(base!=null&&attrs.length>=4&&attrs.length<=256&&base.styles.size()<=64
                &&(node==null||node.attributes.size()<=64)){
                if(base.generation!=themeGeneration)base.invalidate();
                query=new StyleQuery((shiraz.runtime.CompiledXmlParser)set,attrs,defAttr,defRes,base.sequence());
                StyledValues cached=styled.get(query);
                if(cached!=null&&cached.matches(node))return new TypedArray(view,base,cached.values,set==null?"<theme>":set.getPositionDescription());
            }
            android.util.TypedValue selected=new android.util.TypedValue();
            if(base!=null&&defAttr!=0&&base.resolveAttribute(defAttr,selected,false)&&selected.type==1)defRes=selected.data;
            int xmlStyle=0;
            if(base!=null&&node!=null&&node.styleIndex>=0) {
                shiraz.runtime.BinaryXml.Value style=node.attributes.get(node.styleIndex).value;
                int id=style.data;
                if(style.type==2){if(!base.resolveAttribute(id,selected,false)||selected.type!=1)throw new NotFoundException("XML style attribute");id=selected.data;}
                else if(style.type!=1)throw new IllegalArgumentException("XML style type");
                if(id!=0)nativeValidateStyle(handle,id);xmlStyle=id;
            }
            // Index explicit attributes once for constructor-sized queries. Keep
            // this query-local: parser nodes and callers' ID arrays can change.
            android.util.SparseArray<shiraz.runtime.BinaryXml.Attribute> explicit=null;
            if(node!=null&&attrs.length>=16&&node.attributes.size()>=4){
                explicit=new android.util.SparseArray<shiraz.runtime.BinaryXml.Attribute>(node.attributes.size());
                for(int j=0;j<node.attributes.size();j++){
                    shiraz.runtime.BinaryXml.Attribute attribute=node.attributes.get(j);
                    if(attribute.resourceId!=0&&explicit.get(attribute.resourceId)==null)explicit.put(attribute.resourceId,attribute);
                }
            }
            android.util.TypedValue[] values=new android.util.TypedValue[attrs.length];
            android.util.TypedValue value=null;
            for(int i=0;i<attrs.length;i++) {
                // A missing lookup leaves the output untouched. Reuse its empty
                // scratch value instead of allocating once per absent attribute.
                if(value==null)value=new android.util.TypedValue();boolean found=false;
                shiraz.runtime.BinaryXml.Attribute attribute=null;
                if(node!=null&&attrs[i]!=0){
                    if(explicit!=null)attribute=explicit.get(attrs[i]);
                    else for(int j=0;j<node.attributes.size();j++){shiraz.runtime.BinaryXml.Attribute candidate=node.attributes.get(j);if(candidate.resourceId==attrs[i]){attribute=candidate;break;}}
                }
                if(attribute!=null){value.type=attribute.value.type;value.data=attribute.value.data;value.string=attribute.value.text;value.assetCookie=-1;found=true;}
                if(!found&&xmlStyle!=0)found=styleValue(xmlStyle,attrs[i],value);
                if(!found&&defRes!=0)found=styleValue(defRes,attrs[i],value);
                if(!found&&base!=null)found=base.resolveAttribute(attrs[i],value,false);
                if(!found)continue;
                int flags=value.changingConfigurations;
                for(int depth=0;value.type==1||value.type==2;depth++) {
                    if(depth>=32)throw new NotFoundException("Attribute reference cycle/depth");
                    if(value.type==1){if(value.data==0){value.type=0;value.resourceId=0;break;}int ref=value.data;try{resourceValue(ref,0,true,true,value);}catch(NotFoundException e){NotFoundException named=new NotFoundException("Attribute 0x"+Integer.toHexString(attrs[i])+" references missing resource 0x"+Integer.toHexString(ref));named.initCause(e);throw named;}if(value.type==1)break;}
                    else {if(base==null)break;int id=value.data;if(!base.resolveAttribute(id,value,false))break;}
                    flags|=value.changingConfigurations;
                }
                value.changingConfigurations|=flags;values[i]=value;value=null;
            }
            if(query!=null&&StyledValues.cacheable(values,node))styled.put(query,new StyledValues(values,node));
            return new TypedArray(view,base,values,set==null?"<theme>":set.getPositionDescription());
        }
    }
    public final class Theme {
        public android.graphics.drawable.Drawable getDrawable(int id) { return Resources.this.getDrawable(id,this); }
        private final java.util.ArrayList<Integer> styles = new java.util.ArrayList<Integer>();
        private int[] cachedSequence;
        private long generation=-1;
        // Keep frequently reused attributes when a new query reaches the bound.
        // Theme/configuration changes still invalidate every cached resolution.
        private final java.util.LinkedHashMap<Long,Resolved> resolved=new java.util.LinkedHashMap<Long,Resolved>(32,0.75f,true){
            protected boolean removeEldestEntry(java.util.Map.Entry<Long,Resolved> entry){return size()>256;}
        };
        private final class Resolved {
            final android.util.TypedValue value;
            Resolved(int[] fields,String text){value=fields==null?null:new android.util.TypedValue();if(value!=null)assignValue(value,fields,text);}
        }
        private final Resolved missing=new Resolved(null,null);
        private void invalidate(){cachedSequence=null;resolved.clear();generation=themeGeneration;}
        public TypedArray obtainStyledAttributes(int[] attrs){return styledAttributes(this,null,attrs,0,0,resourceView);}
        public TypedArray obtainStyledAttributes(int style,int[] attrs){return styledAttributes(this,null,attrs,0,style,resourceView);}
        public TypedArray obtainStyledAttributes(android.util.AttributeSet set,int[] attrs,int defStyleAttr,int defStyleRes){return styledAttributes(this,set,attrs,defStyleAttr,defStyleRes,resourceView);}
        private final Resources resourceView;
        private Theme(Resources view) { resourceView=view; }
        private Resources owner() { return Resources.this; }
        private int[] sequence() {
            if(cachedSequence!=null)return cachedSequence;
            int[] sequence = new int[styles.size()];
            for (int i = 0; i < sequence.length; ++i) sequence[i] = styles.get(i);
            cachedSequence=sequence;return sequence;
        }
        public Resources getResources() { return resourceView; }
        public void applyStyle(int id, boolean force) {
            synchronized (Resources.this) {
                requireOpen();
                if (id == 0) return;
                if (styles.size() >= 2048) throw new IllegalStateException("Too many theme styles");
                nativeValidateStyle(handle, id);
                styles.add(id); styles.add(force ? 1 : 0);
                invalidate();
            }
        }
        public void setTo(Theme other) {
            if (other == null) throw new NullPointerException("theme");
            if (!apkPath.equals(other.owner().apkPath) || !java.util.Arrays.equals(splitPaths,other.owner().splitPaths) || processSystem!=other.owner().processSystem)
                throw new UnsupportedOperationException("Theme copying between different APKs is not implemented");
            int[] copied;
            synchronized(other.owner()){other.owner().requireOpen();copied=other.sequence();}
            synchronized(Resources.this){requireOpen();styles.clear();for(int value:copied)styles.add(value);invalidate();}
        }

        public boolean resolveAttribute(int id, android.util.TypedValue out, boolean resolveRefs) {
            if (out == null) throw new NullPointerException("typed value");
            synchronized (Resources.this) {
                requireOpen();if(generation!=themeGeneration)invalidate();
                long key=((long)id<<1)|(resolveRefs?1:0);
                Resolved found=resolved.get(key);
                if(found!=null){if(found.value==null)return false;out.setTo(found.value);return true;}
                int[] sequence = sequence();
                int[] value = new int[6]; String[] text = new String[1];
                if (!nativeThemeResolve(handle, sequence, id, resolveRefs, value, text)){resolved.put(key,missing);return false;}
                Resolved result=new Resolved(value,text[0]);resolved.put(key,result);
                out.setTo(result.value);
                return true;
            }
        }
        // Native style snapshots are invalidated whenever resource configuration changes.
        public void rebase() {
            synchronized (Resources.this) { requireOpen();invalidate(); for (int i = 0; i < styles.size(); i += 2) nativeValidateStyle(handle, styles.get(i)); }
        }
    }
    private synchronized String resourceNamePart(int id,int part){Resources owner=facadeOwner();if(owner!=null)return owner.resourceNamePart(id,part);requireOpen();return nativeResourceName(handle,id,part);}
    public String getResourcePackageName(int id){return resourceNamePart(id,0);}
    public String getResourceTypeName(int id){return resourceNamePart(id,1);}
    public String getResourceEntryName(int id){return resourceNamePart(id,2);}
    public synchronized String getResourceName(int id){return getResourcePackageName(id)+":"+getResourceTypeName(id)+"/"+getResourceEntryName(id);}
    private static native String nativeResourceName(long handle,int id,int part);
    private static final class IdentifierKey {
        final String name,type,pkg;final int hash;
        IdentifierKey(String name,String type,String pkg){this.name=name;this.type=type;this.pkg=pkg;hash=(name.hashCode()*31+type.hashCode())*31+pkg.hashCode();}
        public int hashCode(){return hash;}
        public boolean equals(Object value){if(!(value instanceof IdentifierKey))return false;IdentifierKey other=(IdentifierKey)value;return name.equals(other.name)&&type.equals(other.type)&&pkg.equals(other.pkg);}
    }
    // Resource names/IDs are immutable for this owner's fixed APK/split set.
    // Keep symbolic lookup on the Java side to avoid repeated UTF-8/JNI work.
    private final java.util.LinkedHashMap<IdentifierKey,Integer> identifiers=new java.util.LinkedHashMap<IdentifierKey,Integer>(64,0.75f,true){
        protected boolean removeEldestEntry(java.util.Map.Entry<IdentifierKey,Integer> entry){return size()>512;}
    };
    public synchronized int getIdentifier(String name, String defType, String defPackage) {
        Resources owner=facadeOwner();if(owner!=null)return owner.getIdentifier(name,defType,defPackage);
        if (name == null) throw new NullPointerException("Resource name");
        if (handle == 0) throw new IllegalStateException("Resources are closed");
        // Most callers pass symbolic names. Avoid allocating an exception and its
        // stack trace for each one, retaining parseInt semantics for numeric input.
        if (!name.isEmpty() && (name.charAt(0) == '+' || name.charAt(0) == '-'
                || Character.digit(name.charAt(0), 10) >= 0)) {
            try { return Integer.parseInt(name); } catch (NumberFormatException ignored) { }
        }
        String type=defType==null?"":defType,pkg=defPackage==null?"":defPackage;
        IdentifierKey key=(long)name.length()+type.length()+pkg.length()<=512?new IdentifierKey(name,type,pkg):null;
        if(key!=null){Integer cached=identifiers.get(key);if(cached!=null)return cached;}
        int result=nativeIdentifier(handle,name.getBytes(StandardCharsets.UTF_8),type.getBytes(StandardCharsets.UTF_8),pkg.getBytes(StandardCharsets.UTF_8));
        if(key!=null)identifiers.put(key,result);
        return result;
    }
    public static class NotFoundException extends RuntimeException {
        public NotFoundException() { }
        public NotFoundException(String message) { super(message); }
        public NotFoundException(String message, Exception cause) { super(message, cause); }
    }
    public void parseBundleExtra(String tagName, android.util.AttributeSet attrs, android.os.Bundle outBundle)
            throws org.xmlpull.v1.XmlPullParserException {
        if (attrs == null || outBundle == null) return;
        String name = attrs.getAttributeValue("http://schemas.android.com/apk/res/android", "name");
        if (name == null) name = attrs.getAttributeValue(null, "name");
        if (name == null) throw new org.xmlpull.v1.XmlPullParserException("<" + tagName + "> requires an android:name attribute");
        String value = attrs.getAttributeValue("http://schemas.android.com/apk/res/android", "value");
        if (value == null) value = attrs.getAttributeValue(null, "value");
        if (value != null) {
            outBundle.putString(name, value);
        }
    }
    private static String coerce(int type, int data) { return shirazCoerce(type, data); }
    public static String shirazCoerce(int type, int data) {
        if (type == 1) return "@" + data;
        if (type == 2) return "?" + data;
        if (type == 4) return Float.toString(Float.intBitsToFloat(data));
        if (type == 5 || type == 6) {
            float value = android.util.TypedValue.complexToFloat(data);
            int unit = data & 15;
            String[] units = type == 5 ? new String[]{"px", "dip", "sp", "pt", "in", "mm"} : new String[]{"%", "%p"};
            if (unit >= units.length) throw new NotFoundException("Invalid complex resource unit");
            return Float.toString(type == 6 ? value * 100 : value) + units[unit];
        }
        if (type == 0x11) return "0x" + Integer.toHexString(data);
        if (type == 0x12) return data == 0 ? "false" : "true";
        if (type >= 0x1c && type <= 0x1f) return "#" + Integer.toHexString(data);
        if (type >= 0x10 && type <= 0x1f) return Integer.toString(data);
        throw new NotFoundException("Resource cannot be represented as text");
    }
    synchronized String[] shirazLocales(boolean excludeSystem){
        Resources owner=facadeOwner();if(owner!=null)return owner.shirazLocales(excludeSystem);
        requireOpen();
        try{return nativeLocales(handle,excludeSystem);}
        catch(UnsatisfiedLinkError fallback){
            String tag=configuration!=null&&configuration.locale!=null?configuration.locale.toLanguageTag():"";
            return tag.isEmpty()?new String[0]:new String[]{tag};
        }
    }
    private static native String[] nativeLocales(long handle,boolean excludeSystem);
    private static native int[] nativeSizeConfigurations(long handle);
    private static native long nativeOpenSystem(byte[] path,String locale,int width,int height);
    private static native long nativeOpen(byte[] path, byte[][] splits, byte[] framework, String locale, int width, int height);
    private static native void nativeClose(long handle);
    private static native byte[] nativeResourceFile(long handle,int cookie,byte[] path);
    private static native void nativeValue(long handle,int id,int density,boolean resolveRefs,boolean allowBag,int[] fields,String[] text);
    private static native String nativeString(long handle, int id);
    private static native int nativeIdentifier(long handle, byte[] name, byte[] type, byte[] packageName);
    private static native void nativeConfigure(long handle, String locale, int[] configuration);
    private static native void nativeValidateStyle(long handle, int id);
    private static native boolean nativeThemeResolve(long handle, int[] styles, int id, boolean resolveRefs, int[] out, String[] text);
    private static native int[] nativeColorList(long handle, int id, int[] styles, boolean integers);
    private static native long[] nativeAssetStream(long handle, byte[] path) throws java.io.IOException;
    private static native long[] nativeAssetFd(long handle, byte[] path) throws java.io.IOException;
}

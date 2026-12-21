// SPDX-License-Identifier: GPL-3.0-only
package android.content;
import android.content.res.AssetFileDescriptor;
import android.content.res.Resources;
import android.net.Uri;
import android.os.ParcelFileDescriptor;
import java.io.*;
import java.util.List;
/** Host file/resource reads plus in-process content providers for the loaded package. */
public class ContentResolver {
 public static final int NOTIFY_SYNC_TO_NETWORK=1,NOTIFY_SKIP_NOTIFY_FOR_DESCENDANTS=2,NOTIFY_INSERT=4,NOTIFY_UPDATE=8,NOTIFY_DELETE=16;
 public static final String SYNC_EXTRAS_EXPEDITED="expedited",SYNC_EXTRAS_MANUAL="force",SYNC_EXTRAS_IGNORE_SETTINGS="ignore_settings",
  SYNC_EXTRAS_IGNORE_BACKOFF="ignore_backoff",SYNC_EXTRAS_DO_NOT_RETRY="do_not_retry",SYNC_EXTRAS_UPLOAD="upload",
  SYNC_EXTRAS_OVERRIDE_TOO_MANY_DELETIONS="deletions_override",SYNC_EXTRAS_DISCARD_LOCAL_DELETIONS="discard_deletions",
  SYNC_EXTRAS_INITIALIZE="initialize",SYNC_EXTRAS_REQUIRE_CHARGING="require_charging";
 public static final String SCHEME_CONTENT="content",SCHEME_FILE="file",SCHEME_ANDROID_RESOURCE="android.resource";
 public static final String CURSOR_ITEM_BASE_TYPE="vnd.android.cursor.item",CURSOR_DIR_BASE_TYPE="vnd.android.cursor.dir",ANY_CURSOR_ITEM_TYPE="vnd.android.cursor.item/*";
 public static final class MimeTypeInfo {
  private final android.graphics.drawable.Icon mIcon;private final CharSequence mLabel;private final CharSequence mContentDescription;
  public MimeTypeInfo(android.graphics.drawable.Icon icon,CharSequence label,CharSequence contentDescription){
   mIcon=java.util.Objects.requireNonNull(icon);mLabel=java.util.Objects.requireNonNull(label);mContentDescription=java.util.Objects.requireNonNull(contentDescription);
  }
  public android.graphics.drawable.Icon getIcon(){return mIcon;}
  public CharSequence getLabel(){return mLabel;}
  public CharSequence getContentDescription(){return mContentDescription;}
 }
 public final MimeTypeInfo getTypeInfo(String mimeType){
  java.util.Objects.requireNonNull(mimeType);
  String label=mimeType.isEmpty()?"File":mimeType;
  android.graphics.Bitmap bmp=android.graphics.Bitmap.createBitmap(1,1,android.graphics.Bitmap.Config.ARGB_8888);
  return new MimeTypeInfo(android.graphics.drawable.Icon.createWithBitmap(bmp),label,label);
 }
 private final Context context;
 public static SyncAdapterType[] getSyncAdapterTypes(){return shiraz.runtime.SyncAdapterDiscovery.getSyncAdapterTypes();}
 public static void requestSync(android.accounts.Account account,String authority,android.os.Bundle extras){shiraz.runtime.SyncRequests.request(account,authority,extras);}
 public static void validateSyncExtrasBundle(android.os.Bundle extras){
  try{
   for(String key:extras.keySet()){
    Object value=extras.get(key);
    if(value!=null&&!(value instanceof Integer||value instanceof Long||value instanceof Boolean
      ||value instanceof Float||value instanceof Double||value instanceof String||value instanceof android.accounts.Account))
     throw new IllegalArgumentException("Unsupported sync extra type: "+value.getClass().getName());
   }
  }catch(IllegalArgumentException invalid){throw invalid;}
  catch(RuntimeException malformed){throw new IllegalArgumentException("Unable to read sync extras",malformed);}
 }
 public ContentResolver(Context context){if(context==null)throw new NullPointerException("context");this.context=context;}
 public java.util.List<UriPermission> getPersistedUriPermissions(){return shiraz.runtime.HostDocuments.forContext(context).persisted();}
 public java.util.List<UriPermission> getOutgoingPersistedUriPermissions(){return new java.util.ArrayList<UriPermission>();}
 public void takePersistableUriPermission(Uri uri,int modes){shiraz.runtime.HostDocuments.forContext(context).take(uri,modes);}
 public void releasePersistableUriPermission(Uri uri,int modes){shiraz.runtime.HostDocuments.forContext(context).release(uri,modes);}
 public final android.os.Bundle call(Uri uri,String method,String arg,android.os.Bundle extras){
  if(uri==null)throw new NullPointerException("uri");
  if(!"content".equals(uri.getScheme()))throw new IllegalArgumentException("Provider calls require a content URI");
  if(method==null)throw new NullPointerException("method");
  try{return localProvider(uri).call(method,arg,extras);}
  catch(FileNotFoundException missing){throw new IllegalArgumentException("Unknown content provider: "+uri.getAuthority(),missing);}
 }
 public final android.os.Bundle call(String authority,String method,String arg,android.os.Bundle extras){
  if(authority==null)throw new NullPointerException("authority");
  return call(new Uri.Builder().scheme("content").authority(authority).build(),method,arg,extras);
 }
 private ContentProvider localProvider(Uri uri)throws FileNotFoundException{
  ContentProvider builtIn=shiraz.runtime.gms.PlayServices.provider(context,uri.getAuthority());
  if(builtIn!=null)return builtIn;
  if(shiraz.runtime.HostDocuments.AUTHORITY.equals(uri.getAuthority()))return shiraz.runtime.HostDocuments.forContext(context);
  String authority=uri.getAuthority();if("downloads".equals(authority)){android.app.DownloadManager manager=(android.app.DownloadManager)context.getSystemService(Context.DOWNLOAD_SERVICE);if(manager!=null)return manager.shirazProvider();}
  ContentProvider provider=ContentProvider.shirazLocal(authority);
  if(provider==null)throw new FileNotFoundException("No content provider for "+uri);return provider;
 }
 public final InputStream openInputStream(Uri uri)throws FileNotFoundException {
  if(uri==null)throw new NullPointerException("uri");String scheme=uri.getScheme();
  if("file".equals(scheme)){
   String authority=uri.getAuthority();if(authority!=null&&!authority.isEmpty()&&!"localhost".equals(authority))throw new FileNotFoundException("Remote file authority unavailable: "+authority);
   String path=uri.getPath();if(path==null||path.indexOf('\0')>=0)throw new FileNotFoundException("Invalid file path");return new FileInputStream(path);
  }
  if("android.resource".equals(scheme)){
   String authority=uri.getAuthority();Resources resources;
   if("android".equals(authority))resources=Resources.getSystem();else if(context.getPackageName().equals(authority))resources=context.getResources();else throw new FileNotFoundException("Resource package unavailable: "+authority);
   List<String> parts=uri.getPathSegments();int id=0;
   try{if(parts.size()==1)id=Integer.parseInt(parts.get(0));else if(parts.size()==2)id=resources.getIdentifier(parts.get(1),parts.get(0),authority);else throw new FileNotFoundException("Resource URI requires id or type/name");
    if(id==0)throw new FileNotFoundException("Resource not found: "+uri);return resources.openRawResource(id);
   }catch(NumberFormatException|Resources.NotFoundException error){FileNotFoundException failure=new FileNotFoundException("Resource not found: "+uri);failure.initCause(error);throw failure;}
  }
  if("content".equals(scheme)){
   try{
    AssetFileDescriptor asset=localProvider(uri).openAssetFile(uri,"r");
    if(asset==null)throw new FileNotFoundException("No entry for "+uri);
    return asset.createInputStream();
   }catch(FileNotFoundException error){throw error;}
   catch(IOException error){FileNotFoundException failure=new FileNotFoundException("Unable to create stream for "+uri);failure.initCause(error);throw failure;}
  }
  throw new FileNotFoundException("No content provider for "+uri);
 }
 public final OutputStream openOutputStream(Uri uri)throws FileNotFoundException{return openOutputStream(uri,"w");}
 public final OutputStream openOutputStream(Uri uri,String mode)throws FileNotFoundException{
  if(uri==null)throw new NullPointerException("uri");if(mode==null)throw new NullPointerException("mode");
  if("file".equals(uri.getScheme())){
   final ParcelFileDescriptor owner=ParcelFileDescriptor.open(localFile(uri),descriptorMode(mode));
   return new FileOutputStream(owner.getFileDescriptor()){
    @Override public void close()throws IOException{try{super.close();}finally{owner.close();}}
   };
  }
  if(!"content".equals(uri.getScheme()))throw new FileNotFoundException("No content provider for "+uri);
  AssetFileDescriptor asset=localProvider(uri).openAssetFile(uri,mode);
  if(asset==null)throw new FileNotFoundException("No entry for "+uri);
  try{return asset.createOutputStream();}
  catch(IOException error){
   try{asset.close();}catch(IOException cleanup){error.addSuppressed(cleanup);}
   FileNotFoundException failure=new FileNotFoundException("Unable to create output stream for "+uri);failure.initCause(error);throw failure;
  }
 }
 public final ParcelFileDescriptor openFileDescriptor(Uri uri,String mode)throws FileNotFoundException{
  return openFileDescriptor(uri,mode,null);
 }
 public final ParcelFileDescriptor openFileDescriptor(Uri uri,String mode,android.os.CancellationSignal signal)throws FileNotFoundException{
  if(uri==null)throw new NullPointerException("uri");if(mode==null)throw new NullPointerException("mode");
  if(signal!=null)signal.throwIfCanceled();
  if("file".equals(uri.getScheme()))return ParcelFileDescriptor.open(localFile(uri),descriptorMode(mode));
  if(!"content".equals(uri.getScheme()))throw new FileNotFoundException("No content provider for "+uri);
  return localProvider(uri).openFile(uri,mode,signal);
 }
 public final AssetFileDescriptor openAssetFileDescriptor(Uri uri,String mode)throws FileNotFoundException{
  return openAssetFileDescriptor(uri,mode,null);
 }
 public final AssetFileDescriptor openAssetFileDescriptor(Uri uri,String mode,android.os.CancellationSignal signal)throws FileNotFoundException{
  if(uri==null)throw new NullPointerException("uri");if(mode==null)throw new NullPointerException("mode");
  if(signal!=null)signal.throwIfCanceled();
  if("file".equals(uri.getScheme()))return new AssetFileDescriptor(openFileDescriptor(uri,mode),0,AssetFileDescriptor.UNKNOWN_LENGTH);
  if(!"content".equals(uri.getScheme()))throw new FileNotFoundException("No content provider for "+uri);
  return localProvider(uri).openAssetFile(uri,mode,signal);
 }
 public final AssetFileDescriptor openTypedAssetFileDescriptor(Uri uri,String mimeType,android.os.Bundle opts)throws FileNotFoundException{
  return openTypedAssetFileDescriptor(uri,mimeType,opts,null);
 }
 public final AssetFileDescriptor openTypedAssetFileDescriptor(Uri uri,String mimeType,android.os.Bundle opts,android.os.CancellationSignal signal)throws FileNotFoundException{
  if(uri==null)throw new NullPointerException("uri");if(mimeType==null)throw new NullPointerException("mimeType");
  if(signal!=null)signal.throwIfCanceled();
  if(!"content".equals(uri.getScheme()))throw new FileNotFoundException("No content provider for "+uri);
  return localProvider(uri).openTypedAssetFile(uri,mimeType,opts,signal);
 }
 public String[] getStreamTypes(Uri url,String mimeTypeFilter){
  if(url==null)throw new NullPointerException("url");if(mimeTypeFilter==null)throw new NullPointerException("mimeTypeFilter");
  if(!"content".equals(url.getScheme()))return null;
  try{return localProvider(url).getStreamTypes(url,mimeTypeFilter);}catch(FileNotFoundException missing){return null;}
 }
 private static File localFile(Uri uri)throws FileNotFoundException{
  String authority=uri.getAuthority(),path=uri.getPath();
  if(authority!=null&&!authority.isEmpty()&&!"localhost".equals(authority))throw new FileNotFoundException("Remote file authority unavailable");
  if(path==null||path.isEmpty()||path.indexOf('\0')>=0)throw new FileNotFoundException("Invalid file path");
  return new File(path);
 }
 private static int descriptorMode(String mode){
  if("r".equals(mode))return ParcelFileDescriptor.MODE_READ_ONLY;
  int create=ParcelFileDescriptor.MODE_CREATE;
  if("w".equals(mode)||"wt".equals(mode))return ParcelFileDescriptor.MODE_WRITE_ONLY|create|ParcelFileDescriptor.MODE_TRUNCATE;
  if("wa".equals(mode))return ParcelFileDescriptor.MODE_WRITE_ONLY|create|ParcelFileDescriptor.MODE_APPEND;
  if("rw".equals(mode))return ParcelFileDescriptor.MODE_READ_WRITE|create;
  if("rwt".equals(mode))return ParcelFileDescriptor.MODE_READ_WRITE|create|ParcelFileDescriptor.MODE_TRUNCATE;
  throw new IllegalArgumentException("Invalid file mode: "+mode);
 }
 public final String getType(Uri uri){
  if(uri==null)throw new NullPointerException("uri");
  if(!"content".equals(uri.getScheme()))return null;
  try{return localProvider(uri).getType(uri);}catch(FileNotFoundException missing){return null;}
 }
 public final android.database.Cursor query(Uri uri,String[] projection,String selection,String[] selectionArgs,String sortOrder){
  return query(uri,projection,selection,selectionArgs,sortOrder,null);
 }
 public final android.database.Cursor query(Uri uri,String[] projection,String selection,String[] selectionArgs,String sortOrder,android.os.CancellationSignal cancellationSignal){
  if(uri==null)throw new NullPointerException("uri");
  if(!"content".equals(uri.getScheme()))return null;
  try{return localProvider(uri).query(uri,projection,selection,selectionArgs,sortOrder,cancellationSignal);}catch(FileNotFoundException missing){return null;}
 }
 public final android.database.Cursor query(Uri uri,String[] projection,android.os.Bundle queryArgs,android.os.CancellationSignal cancellationSignal){
  return query(uri,projection,null,null,null,cancellationSignal);
 }
 public final ContentProviderClient acquireContentProviderClient(Uri uri){
  if(uri==null)throw new NullPointerException("uri");
  if("content".equals(uri.getScheme())&&shiraz.runtime.HostDocuments.AUTHORITY.equals(uri.getAuthority()))return new ContentProviderClient(shiraz.runtime.HostDocuments.forContext(context));
  ContentProvider provider="content".equals(uri.getScheme())?ContentProvider.shirazLocal(uri.getAuthority()):null;
  return provider==null?null:new ContentProviderClient(provider);
 }
 public final ContentProviderClient acquireContentProviderClient(String name){
  if(shiraz.runtime.HostDocuments.AUTHORITY.equals(name))return new ContentProviderClient(shiraz.runtime.HostDocuments.forContext(context));
  ContentProvider provider=ContentProvider.shirazLocal(name);
  return provider==null?null:new ContentProviderClient(provider);
 }
 public final ContentProviderClient acquireUnstableContentProviderClient(Uri uri){return acquireContentProviderClient(uri);}
 public final ContentProviderClient acquireUnstableContentProviderClient(String name){return acquireContentProviderClient(name);}
 public final Uri insert(Uri url,ContentValues values){
  if(url==null)throw new NullPointerException("url");
  if(!"content".equals(url.getScheme()))return null;
  ContentProvider provider=ContentProvider.shirazLocal(url.getAuthority());
  return provider==null?null:provider.insert(url,values);
 }
 public final int delete(Uri url,String where,String[] selectionArgs){
  if(url==null)throw new NullPointerException("url");
  if(!"content".equals(url.getScheme()))return 0;
  ContentProvider provider=ContentProvider.shirazLocal(url.getAuthority());
  return provider==null?0:provider.delete(url,where,selectionArgs);
 }
 public final int update(Uri uri,ContentValues values,String where,String[] selectionArgs){
  if(uri==null)throw new NullPointerException("uri");
  if(!"content".equals(uri.getScheme()))return 0;
  ContentProvider provider=ContentProvider.shirazLocal(uri.getAuthority());
  return provider==null?0:provider.update(uri,values,where,selectionArgs);
 }
 public final void registerContentObserver(Uri uri,boolean notifyForDescendants,android.database.ContentObserver observer){context.shirazContentObservers().register(uri,notifyForDescendants,observer);}
 public final void unregisterContentObserver(android.database.ContentObserver observer){context.shirazContentObservers().unregister(observer);}
 public void notifyChange(Uri uri,android.database.ContentObserver observer){notifyChange(uri,observer,true);}
 public void notifyChange(Uri uri,android.database.ContentObserver observer,boolean syncToNetwork){notifyChange(uri,observer,syncToNetwork?NOTIFY_SYNC_TO_NETWORK:0);}
 public void notifyChange(Uri uri,android.database.ContentObserver observer,int flags){context.shirazContentObservers().notifyChange(uri,observer,flags);}
 /** No Android settings provider is installed. Absence is distinct from a value of zero,
  *  except secure android_id which Android guarantees non-null per app installation. */
 private static final java.util.concurrent.ConcurrentHashMap<String,String> SHIRAZ_ANDROID_IDS=new java.util.concurrent.ConcurrentHashMap<String,String>();
 private String shirazDefaultAndroidId(){
  String pkg=null;
  try{pkg=context.getPackageName();}catch(RuntimeException ignored){}
  String key=(pkg!=null&&!pkg.isEmpty())?pkg:"default";
  String cached=SHIRAZ_ANDROID_IDS.get(key);
  if(cached!=null)return cached;
  File dir=null;
  try{dir=context.getFilesDir();}catch(RuntimeException ignored){}
  if(dir!=null){
   File store=new File(dir,".shiraz_android_id");
   try{
    if(store.isFile()){
     try(BufferedReader reader=new BufferedReader(new InputStreamReader(new FileInputStream(store),"UTF-8"))){
      String line=reader.readLine();
      if(line!=null&&line.length()==16&&line.matches("[0-9a-f]{16}")){
       String prev=SHIRAZ_ANDROID_IDS.putIfAbsent(key,line);
       return prev!=null?prev:line;
      }
     }
    }
   }catch(IOException ignored){}
  }
  String generated;
  try{
   java.security.MessageDigest md=java.security.MessageDigest.getInstance("SHA-256");
   String seed="shiraz:android_id:"+key+":"+(dir!=null?dir.getAbsolutePath():"");
   byte[] digest=md.digest(seed.getBytes("UTF-8"));
   StringBuilder sb=new StringBuilder(16);
   for(int i=0;i<8;i++)sb.append(String.format(java.util.Locale.US,"%02x",digest[i]&0xff));
   generated=sb.toString();
  }catch(Exception error){
   generated=String.format(java.util.Locale.US,"%016x",(long)key.hashCode()&0xffffffffL);
  }
  if(dir!=null){
   try{
    dir.mkdirs();
    File store=new File(dir,".shiraz_android_id");
    if(!store.exists()){
     try(FileOutputStream out=new FileOutputStream(store)){out.write((generated+"\n").getBytes("UTF-8"));}
    }
   }catch(IOException ignored){}
  }
  String prev=SHIRAZ_ANDROID_IDS.putIfAbsent(key,generated);
  return prev!=null?prev:generated;
 }
 public String shirazReadSetting(String table,String name){if(name==null)throw new NullPointerException("name");if(!"global".equals(table)&&!"system".equals(table)&&!"secure".equals(table))throw new IllegalArgumentException("Settings table");if(shiraz.runtime.DeviceProfile.selected()){if("secure".equals(table)&&"android_id".equals(name)){shiraz.runtime.HostAppInstaller.recordAccess("settings:secure:android_id");return shiraz.runtime.DeviceProfile.get("settings.androidId",null);}if("system".equals(table)&&"screen_brightness".equals(name)){shiraz.runtime.HostAppInstaller.recordAccess("settings:system:screen_brightness");return shiraz.runtime.DeviceProfile.get("settings.screenBrightness",null);}}if("secure".equals(table)&&"android_id".equals(name))return shirazDefaultAndroidId();return null;}
}

// SPDX-License-Identifier: GPL-3.0-only
import android.content.*;
import android.net.Uri;
import android.os.Parcel;
public class UriPermissionSmoke {
 public static void main(String[] args)throws Exception{
  Uri uri=Uri.parse("content://fixture/document/1");
  UriPermission read=new UriPermission(uri,Intent.FLAG_GRANT_READ_URI_PERMISSION,123);
  if(!uri.equals(read.getUri())||!read.isReadPermission()||read.isWritePermission()||read.getPersistedTime()!=123)throw new AssertionError("grant value");
  // The value survives IPC. Reconstructing it must never install a grant.
  Parcel parcel=Parcel.obtain();
  UriPermission copy;
  try{
   read.writeToParcel(parcel,0);
   parcel.setDataPosition(0);
   copy=UriPermission.CREATOR.createFromParcel(parcel);
   parcel.enforceNoDataAvail();
   if(copy==read||!uri.equals(copy.getUri())||!copy.isReadPermission()||copy.isWritePermission()
      ||copy.getPersistedTime()!=123)throw new AssertionError("grant value parcel");
  }finally{parcel.recycle();}
  UriPermission write=new UriPermission(uri,Intent.FLAG_GRANT_WRITE_URI_PERMISSION,UriPermission.INVALID_TIME);
  if(write.isReadPermission()||!write.isWritePermission())throw new AssertionError("mode flags");
  final java.io.File data=java.nio.file.Files.createTempDirectory("shiraz-uri-grants-").toFile();
  final shiraz.runtime.HostStorage storage=new shiraz.runtime.HostStorage(data,"org.shiraz.fixture");
  android.os.Environment.shirazInitialize(storage);
  ContentResolver resolver=new ContentResolver(new ContextWrapper(null){public java.io.File getFilesDir(){return storage.files();}});
  resolver.getPersistedUriPermissions().add(copy);
  if(!resolver.getPersistedUriPermissions().isEmpty()||!resolver.getOutgoingPersistedUriPermissions().isEmpty())throw new AssertionError("fabricated grant");
  try{resolver.takePersistableUriPermission(copy.getUri(),1);throw new AssertionError("unauthorized persistence");}catch(SecurityException expected){}
  try{resolver.releasePersistableUriPermission(uri,1);throw new AssertionError("nonexistent grant");}catch(SecurityException expected){}
  android.os.Environment.shirazShutdown();
  storage.files().delete();storage.preparePrimary().delete();data.delete();
  System.out.println("URI_PERMISSION_VALUE_OK");
 }
}

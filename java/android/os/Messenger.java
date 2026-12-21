// SPDX-License-Identifier: GPL-3.0-only
package android.os;
/** Android IMessenger, with a direct fast path for a local Handler. */
public final class Messenger implements Parcelable {
 private static final String DESCRIPTOR="android.os.IMessenger";
 private static final class Local extends Binder {
  final Handler handler;
  Local(Handler handler){this.handler=handler;attachInterface(null,DESCRIPTOR);}
  void deliver(Message message)throws RemoteException{
   message.sendingUid=Binder.getCallingUid();
   if(!handler.sendMessage(message))throw new RemoteException("Messenger target stopped");
  }
  @Override protected boolean onTransact(int code,Parcel data,Parcel reply,int flags)throws RemoteException{
   if(code!=IBinder.FIRST_CALL_TRANSACTION)return super.onTransact(code,data,reply,flags);
   if(data==null||data.dataSize()>1024*1024)throw new IllegalArgumentException("Message size");
   data.enforceInterface(DESCRIPTOR);
   Message message=data.readTypedObject(Message.CREATOR);
   data.enforceNoDataAvail();
   if(message==null)throw new IllegalArgumentException("Missing message");
   deliver(message);
   return true;
  }
 }
 private final IBinder binder;
 public Messenger(Handler handler){if(handler==null)throw new NullPointerException("handler");binder=new Local(handler);}
 public Messenger(IBinder target){binder=java.util.Objects.requireNonNull(target);}
 public void send(Message message)throws RemoteException{
  if(message==null)throw new NullPointerException("message");
  if(binder instanceof Local){((Local)binder).deliver(Message.obtain(message));return;}
  Parcel request=Parcel.obtain();
  try{
   request.writeInterfaceToken(DESCRIPTOR);
   request.writeTypedObject(message,0);
   if(!binder.transact(IBinder.FIRST_CALL_TRANSACTION,request,null,IBinder.FLAG_ONEWAY))
    throw new RemoteException("Messenger rejected delivery");
  }finally{request.recycle();}
 }
 public IBinder getBinder(){return binder;}
 public int describeContents(){return 0;}
 public void writeToParcel(Parcel destination,int flags){destination.writeStrongBinder(binder);}
 public static final Parcelable.Creator<Messenger> CREATOR=new Parcelable.Creator<Messenger>(){
  public Messenger createFromParcel(Parcel source){return new Messenger(source.readStrongBinder());}
  public Messenger[] newArray(int size){return new Messenger[size];}
 };
 public static void writeMessengerOrNullToParcel(Messenger messenger,Parcel destination){destination.writeStrongBinder(messenger==null?null:messenger.getBinder());}
 public static Messenger readMessengerOrNullFromParcel(Parcel source){IBinder value=source.readStrongBinder();return value==null?null:new Messenger(value);}

 @Override public boolean equals(Object other){return other instanceof Messenger&&((Messenger)other).binder==binder;}
 @Override public int hashCode(){return System.identityHashCode(binder);}
}

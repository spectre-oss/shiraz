// SPDX-License-Identifier: GPL-3.0-only
package android.os;
import java.util.ArrayList;
/** Bounded parcel data with owned local Binder/descriptor attachments. */
public final class Parcel {
 private static final int MAX=16*1024*1024;
 private static final ThreadLocal<ArrayList<Parcel>> POOL=new ThreadLocal<ArrayList<Parcel>>(){protected ArrayList<Parcel> initialValue(){return new ArrayList<Parcel>();}};
 private byte[] data=new byte[64];
 private int size,position,parcelableDepth;
 private java.util.TreeMap<Integer,Object> objects=new java.util.TreeMap<Integer,Object>();
 private void discardObjects(int start,int end){
  java.util.Iterator<java.util.Map.Entry<Integer,Object>> iterator=objects.entrySet().iterator();
  while(iterator.hasNext()){
   java.util.Map.Entry<Integer,Object> entry=iterator.next();
   if(entry.getKey()<end&&entry.getKey()+4>start){
    Object value=entry.getValue();iterator.remove();
    if(value instanceof ParcelFileDescriptor)try{((ParcelFileDescriptor)value).close();}catch(java.io.IOException ignored){}
   }
  }
 }

 private boolean recycled;
 private Parcel(){}
 public static Parcel obtain(){
  ArrayList<Parcel> pool=POOL.get();
  if(!pool.isEmpty()){Parcel parcel=pool.remove(pool.size()-1);parcel.recycled=false;parcel.size=0;parcel.position=0;return parcel;}
  return new Parcel();
 }
 public final void recycle(){
  if(recycled)return;
  discardObjects(0,MAX);recycled=true;size=0;position=0;
  ArrayList<Parcel> pool=POOL.get();
  if(pool.size()<32)pool.add(this);
 }
 private void live(){if(recycled)throw new IllegalStateException("Parcel is recycled");}
 private void ensure(int extra){
  live();
  int need=position+extra;
  if(need<0||need>MAX)throw new IllegalStateException("Parcel capacity");
  if(need>data.length){
   int capacity=data.length;
   while(capacity<need){if(capacity>MAX/2){capacity=MAX;break;}capacity*=2;}
   if(capacity>MAX)capacity=MAX;
   if(need>capacity)throw new IllegalStateException("Parcel capacity");
   byte[] next=new byte[capacity];System.arraycopy(data,0,next,0,size);data=next;
  }
  discardObjects(position,need);
  if(need>size)size=need;
 }
 public final int dataPosition(){live();return position;}
 public final int dataSize(){live();return size;}
 public final int dataAvail(){live();return size-position;}
 public final int dataCapacity(){live();return data.length;}
 public final void setDataPosition(int offset){live();if(offset<0||offset>size)throw new IllegalArgumentException("Parcel position");position=offset;}
 public final void setDataSize(int value){live();if(value<0||value>data.length)throw new IllegalArgumentException("Parcel size");if(value<size)discardObjects(value,size);size=value;if(position>size)position=size;}
 public final void writeInt(int value){ensure(4);data[position++]=(byte)value;data[position++]=(byte)(value>>8);data[position++]=(byte)(value>>16);data[position++]=(byte)(value>>24);}
 public final int readInt(){live();if(position+4>size)throw new RuntimeException("Parcel underrun");int value=(data[position]&255)|((data[position+1]&255)<<8)|((data[position+2]&255)<<16)|((data[position+3]&255)<<24);position+=4;return value;}
 public final void writeLong(long value){writeInt((int)value);writeInt((int)(value>>32));}
 public final long readLong(){long low=readInt()&0xffffffffL;long high=readInt();return low|(high<<32);}
 public final void writeFloat(float value){writeInt(Float.floatToIntBits(value));}
 public final float readFloat(){return Float.intBitsToFloat(readInt());}
 public final void writeDouble(double value){writeLong(Double.doubleToLongBits(value));}
 public final double readDouble(){return Double.longBitsToDouble(readLong());}
 public final void writeByte(byte value){ensure(1);data[position++]=value;}
 public final byte readByte(){live();if(position>=size)throw new RuntimeException("Parcel underrun");return data[position++];}
 public final void writeBoolean(boolean value){writeInt(value?1:0);}
 public final boolean readBoolean(){return readInt()!=0;}
 public final void writeString(String value){
  if(value==null){writeInt(-1);return;}
  int length=value.length();writeInt(length);
  ensure(length*2);
  for(int i=0;i<length;i++){char c=value.charAt(i);data[position++]=(byte)c;data[position++]=(byte)(c>>8);}
  if((length&1)!=0){ensure(2);data[position++]=0;data[position++]=0;}
 }
 public final String readString(){
  int length=readInt();if(length<0)return null;
  if(length>MAX/2||position+length*2+((length&1)*2)>size)throw new RuntimeException("Parcel string underrun");
  char[] chars=new char[length];
  for(int i=0;i<length;i++){chars[i]=(char)((data[position]&255)|((data[position+1]&255)<<8));position+=2;}
  if((length&1)!=0)position+=2;
  return new String(chars);
 }
 public final void writeByteArray(byte[] value){writeByteArray(value,0,value==null?0:value.length);}
 public final void writeByteArray(byte[] value,int offset,int length){
  if(value==null){writeInt(-1);return;}
  if(offset<0||length<0||offset>value.length||length>value.length-offset)throw new ArrayIndexOutOfBoundsException();
  live();if(length>MAX-4-position)throw new IllegalStateException("Parcel capacity");
  writeInt(length);ensure(length);System.arraycopy(value,offset,data,position,length);position+=length;
 }
 public final byte[] createByteArray(){
  int length=readInt();if(length<0)return null;
  if(length>MAX||position+length>size)throw new RuntimeException("Parcel byte array underrun");
  byte[] value=new byte[length];System.arraycopy(data,position,value,0,length);position+=length;return value;
 }
 public final void readByteArray(byte[] value){
  if(value==null)throw new NullPointerException("value");
  int length=readInt();if(length!=value.length)throw new RuntimeException("Parcel byte array length mismatch");
  if(position+length>size)throw new RuntimeException("Parcel byte array underrun");
  System.arraycopy(data,position,value,0,length);position+=length;
 }
 public final void writeIntArray(int[] value){if(value==null){writeInt(-1);return;}writeInt(value.length);for(int item:value)writeInt(item);}
 public final int[] createIntArray(){int length=readInt();if(length<0)return null;if(length>MAX/4)throw new RuntimeException("Parcel int array limit");int[] value=new int[length];for(int i=0;i<length;i++)value[i]=readInt();return value;}
 public final void readIntArray(int[] value){if(value==null)throw new NullPointerException("value");int length=readInt();if(length!=value.length)throw new RuntimeException("Parcel int array length mismatch");for(int i=0;i<length;i++)value[i]=readInt();}
 public final void writeLongArray(long[] value){if(value==null){writeInt(-1);return;}writeInt(value.length);for(long item:value)writeLong(item);}
 public final long[] createLongArray(){int length=readInt();if(length<0)return null;if(length>MAX/8)throw new RuntimeException("Parcel long array limit");long[] value=new long[length];for(int i=0;i<length;i++)value[i]=readLong();return value;}
 public final void readLongArray(long[] value){if(value==null)throw new NullPointerException("value");int length=readInt();if(length!=value.length)throw new RuntimeException("Parcel long array length mismatch");for(int i=0;i<length;i++)value[i]=readLong();}
 public final void writeFloatArray(float[] value){if(value==null){writeInt(-1);return;}writeInt(value.length);for(float item:value)writeFloat(item);}
 public final float[] createFloatArray(){int length=readInt();if(length<0)return null;if(length>MAX/4)throw new RuntimeException("Parcel float array limit");float[] value=new float[length];for(int i=0;i<length;i++)value[i]=readFloat();return value;}
 public final void readFloatArray(float[] value){if(value==null)throw new NullPointerException("value");int length=readInt();if(length!=value.length)throw new RuntimeException("Parcel float array length mismatch");for(int i=0;i<length;i++)value[i]=readFloat();}
 public final void writeDoubleArray(double[] value){if(value==null){writeInt(-1);return;}writeInt(value.length);for(double item:value)writeDouble(item);}
 public final double[] createDoubleArray(){int length=readInt();if(length<0)return null;if(length>MAX/8)throw new RuntimeException("Parcel double array limit");double[] value=new double[length];for(int i=0;i<length;i++)value[i]=readDouble();return value;}
 public final void readDoubleArray(double[] value){if(value==null)throw new NullPointerException("value");int length=readInt();if(length!=value.length)throw new RuntimeException("Parcel double array length mismatch");for(int i=0;i<length;i++)value[i]=readDouble();}
 public final void writeBooleanArray(boolean[] value){if(value==null){writeInt(-1);return;}writeInt(value.length);for(boolean item:value)writeInt(item?1:0);}
 public final boolean[] createBooleanArray(){int length=readInt();if(length<0)return null;if(length>MAX/4)throw new RuntimeException("Parcel boolean array limit");boolean[] value=new boolean[length];for(int i=0;i<length;i++)value[i]=readInt()!=0;return value;}
 public final void readBooleanArray(boolean[] value){if(value==null)throw new NullPointerException("value");int length=readInt();if(length!=value.length)throw new RuntimeException("Parcel boolean array length mismatch");for(int i=0;i<length;i++)value[i]=readInt()!=0;}
 public final void writeStringArray(String[] value){if(value==null){writeInt(-1);return;}writeInt(value.length);for(String item:value)writeString(item);}
 public final String[] createStringArray(){int length=readInt();if(length<0)return null;if(length>65536)throw new RuntimeException("Parcel string array limit");String[] value=new String[length];for(int i=0;i<length;i++)value[i]=readString();return value;}
 public final void readStringArray(String[] value){if(value==null)throw new NullPointerException("value");int length=readInt();if(length!=value.length)throw new RuntimeException("Parcel string array length mismatch");for(int i=0;i<length;i++)value[i]=readString();}
 public final void writeStringList(java.util.List<String> value){
  if(value==null){writeInt(-1);return;}
  int length=value.size();writeInt(length);
  for(int i=0;i<length;i++)writeString(value.get(i));
 }
 public final ArrayList<String> createStringArrayList(){
  int length=readInt();if(length<0)return null;if(length>65536)throw new RuntimeException("Parcel string list limit");
  ArrayList<String> value=new ArrayList<String>(length);
  for(int i=0;i<length;i++)value.add(readString());
  return value;
 }
 public final void writeMap(java.util.Map<?,?> value){
  if(value==null){writeInt(-1);return;}
  int remaining=value.size();
  if(remaining<0||remaining>65536)throw new BadParcelableException("Parcel map limit");
  writeInt(remaining);
  for(java.util.Map.Entry<?,?> entry:value.entrySet()){
   if(remaining--==0)throw new BadParcelableException("Parcel map changed size");
   writeValue(entry.getKey());writeValue(entry.getValue());
  }
  if(remaining!=0)throw new BadParcelableException("Parcel map changed size");
 }
 public final <K,V> java.util.HashMap<K,V> readHashMap(ClassLoader loader,Class<K> keys,Class<V> values){
  java.util.Objects.requireNonNull(keys);java.util.Objects.requireNonNull(values);
  int n=readInt();if(n==-1)return null;
  if(n<0||n>65536||n>dataAvail()/8)throw new BadParcelableException("Parcel map size");
  java.util.HashMap<K,V> result=new java.util.HashMap<K,V>(n);
  for(int i=0;i<n;i++)result.put(readValue(loader,keys),readValue(loader,values));
  return result;
 }
 @SuppressWarnings("unchecked")
 public final <K,V> java.util.HashMap<K,V> readHashMap(ClassLoader loader){
  return (java.util.HashMap<K,V>)readHashMap(loader,Object.class,Object.class);
 }
 public final <K,V> void readMap(java.util.Map<? super K,? super V> out,ClassLoader loader,Class<K> keys,Class<V> values){
  java.util.HashMap<K,V> result=readHashMap(loader,keys,values);
  if(result!=null)out.putAll(result);
 }
 public final <K,V> void readMap(java.util.Map<K,V> out,ClassLoader loader){
  java.util.HashMap<K,V> result=readHashMap(loader);
  if(result!=null)out.putAll(result);
 }
 public final void writeList(java.util.List<?> value){
  if(value==null){writeInt(-1);return;}
  int length=value.size();writeInt(length);
  for(int i=0;i<length;i++)writeValue(value.get(i));
 }
 public final void readList(java.util.List<? super Object> outVal,ClassLoader loader){
  int length=readInt();if(length<0)return;if(length>65536)throw new RuntimeException("Parcel list limit");
  for(int i=0;i<length;i++)outVal.add(readValue(loader));
 }
 public final ArrayList<Object> readArrayList(ClassLoader loader){
  int length=readInt();if(length<0)return null;if(length>65536)throw new RuntimeException("Parcel list limit");
  ArrayList<Object> value=new ArrayList<Object>(length);
  for(int i=0;i<length;i++)value.add(readValue(loader));
  return value;
 }
 public final void writeBundle(Bundle value){writeTypedObject(value,0);}
 public final Bundle readBundle(){return readBundle(null);}
 public final Bundle readBundle(ClassLoader loader){if(readInt()==0)return null;return BundleParcel.read(this,loader);}
 public final void writeParcelable(Parcelable value,int flags){
  if(value==null){writeString(null);return;}
  if(parcelableDepth>=64)throw new BadParcelableException("Parcelable depth limit");
  parcelableDepth++;
  try{writeString(value.getClass().getName());value.writeToParcel(this,flags);}
  finally{parcelableDepth--;}
 }
 public final <T extends Parcelable> T readParcelable(ClassLoader loader){
  String name=readString();if(name==null)return null;
  if(parcelableDepth>=64)throw new BadParcelableException("Parcelable depth limit");
  parcelableDepth++;
  try{
   Class<?> type=Class.forName(name,false,loader!=null?loader:Parcel.class.getClassLoader());
   if(!Parcelable.class.isAssignableFrom(type))throw new BadParcelableException("Not a Parcelable: "+name);
   java.lang.reflect.Field field=type.getField("CREATOR");
   int mods=field.getModifiers();
   if(!java.lang.reflect.Modifier.isStatic(mods)||!Parcelable.Creator.class.isAssignableFrom(field.getType()))
    throw new BadParcelableException("Invalid Parcelable creator: "+name);
   // Framework widgets use private nested classes with public CREATOR fields.
   if(!java.lang.reflect.Modifier.isPublic(field.getDeclaringClass().getModifiers()))field.setAccessible(true);
   Parcelable.Creator<?> creator=(Parcelable.Creator<?>)field.get(null);
   if(creator==null)throw new BadParcelableException("Missing Parcelable creator: "+name);
   Object value=creator instanceof Parcelable.ClassLoaderCreator
    ?((Parcelable.ClassLoaderCreator<?>)creator).createFromParcel(this,loader):creator.createFromParcel(this);
   @SuppressWarnings("unchecked") T result=(T)value;return result;
  }catch(ReflectiveOperationException error){throw new RuntimeException("Cannot read Parcelable "+name,error);}
  finally{parcelableDepth--;}
 }
 public final <T> T readParcelable(ClassLoader loader,Class<T> clazz){
  java.util.Objects.requireNonNull(clazz,"clazz");
  Parcelable value=readParcelable(loader);
  if(value==null)return null;
  if(!clazz.isInstance(value))throw new BadParcelableException("Parcelable "+value.getClass().getName()+" is not an instance of "+clazz.getName());
  return clazz.cast(value);
 }
 public final <T extends Parcelable> void writeParcelableArray(T[] value,int parcelableFlags){
  if(value==null){writeInt(-1);return;}
  writeInt(value.length);
  for(int i=0;i<value.length;i++)writeParcelable(value[i],parcelableFlags);
 }
 public final Parcelable[] readParcelableArray(ClassLoader loader){
  int length=readInt();if(length<0)return null;if(length>65536)throw new RuntimeException("Parcel parcelable array limit");
  Parcelable[] value=new Parcelable[length];
  for(int i=0;i<length;i++)value[i]=readParcelable(loader);
  return value;
 }
 @SuppressWarnings("unchecked")
 public final <T> T[] readParcelableArray(ClassLoader loader,Class<T> clazz){
  java.util.Objects.requireNonNull(clazz,"clazz");
  int length=readInt();if(length<0)return null;if(length>65536)throw new RuntimeException("Parcel parcelable array limit");
  T[] value=(T[])java.lang.reflect.Array.newInstance(clazz,length);
  for(int i=0;i<length;i++)value[i]=readParcelable(loader,clazz);
  return value;
 }
 public final void writeSerializable(java.io.Serializable value){
  if(value==null){writeString(null);return;}
  String name=value.getClass().getName();
  writeString(name);
  try{
   java.io.ByteArrayOutputStream baos=new java.io.ByteArrayOutputStream();
   java.io.ObjectOutputStream oos=new java.io.ObjectOutputStream(baos);
   oos.writeObject(value);
   oos.close();
   writeByteArray(baos.toByteArray());
  }catch(java.io.IOException error){
   throw new RuntimeException("Parcelable encountered IOException writing serializable object (name = "+name+")",error);
  }
 }
 public final java.io.Serializable readSerializable(){
  String name=readString();if(name==null)return null;
  byte[] serializedData=createByteArray();
  try{
   java.io.ObjectInputStream ois=new java.io.ObjectInputStream(new java.io.ByteArrayInputStream(serializedData));
   return (java.io.Serializable)ois.readObject();
  }catch(java.io.IOException|ClassNotFoundException error){
   throw new RuntimeException("Parcelable encountered exception reading a Serializable object (name = "+name+")",error);
  }
 }
 public final void writeValue(Object v){
  if(parcelableDepth>=64)throw new BadParcelableException("Parcel value depth limit");
  parcelableDepth++;
  try{writeValueContents(v);}finally{parcelableDepth--;}
 }
 private void writeValueContents(Object v){
  if(v==null){writeInt(-1);return;}
  if(v instanceof String){writeInt(0);writeString((String)v);}
  else if(v instanceof Integer){writeInt(1);writeInt((Integer)v);}
  else if(v instanceof java.util.Map){
   writeInt(2);
   writeMap((java.util.Map<?,?>)v);
  }else if(v instanceof Bundle){writeInt(3);writeBundle((Bundle)v);}
  else if(v instanceof Parcelable){writeInt(4);writeParcelable((Parcelable)v,0);}
  else if(v instanceof Short){writeInt(5);writeInt(((Short)v).intValue());}
  else if(v instanceof Long){writeInt(6);writeLong((Long)v);}
  else if(v instanceof Float){writeInt(7);writeFloat((Float)v);}
  else if(v instanceof Double){writeInt(8);writeDouble((Double)v);}
  else if(v instanceof Boolean){writeInt(9);writeInt((Boolean)v?1:0);}
  else if(v instanceof CharSequence){writeInt(10);writeString(v.toString());}
  else if(v instanceof java.util.List){writeInt(11);writeList((java.util.List<?>)v);}
  else if(v instanceof android.util.SparseArray){
   writeInt(12);
   android.util.SparseArray<?> sa=(android.util.SparseArray<?>)v;
   int n=sa.size();writeInt(n);
   for(int i=0;i<n;i++){writeInt(sa.keyAt(i));writeValue(sa.valueAt(i));}
  }else if(v instanceof byte[]){writeInt(13);writeByteArray((byte[])v);}
  else if(v instanceof String[]){writeInt(14);writeStringArray((String[])v);}
  else if(v instanceof IBinder){writeInt(15);writeStrongBinder((IBinder)v);}
  else if(v instanceof Parcelable[]){writeInt(16);writeParcelableArray((Parcelable[])v,0);}
  else if(v instanceof int[]){writeInt(18);writeIntArray((int[])v);}
  else if(v instanceof long[]){writeInt(19);writeLongArray((long[])v);}
  else if(v instanceof Byte){writeInt(20);writeByte((Byte)v);}
  else if(v instanceof boolean[]){writeInt(23);writeBooleanArray((boolean[])v);}
  else if(v instanceof double[]){writeInt(24);writeDoubleArray((double[])v);}
  else if(v instanceof float[]){writeInt(25);writeFloatArray((float[])v);}
  else if(v instanceof CharSequence[]){
   writeInt(26);CharSequence[] cs=(CharSequence[])v;writeInt(cs.length);
   for(CharSequence item:cs)writeString(item==null?null:item.toString());
  }else if(v instanceof Character){writeInt(27);writeInt(((Character)v).charValue());}
  else if(v instanceof android.util.Size){writeInt(28);writeInt(((android.util.Size)v).getWidth());writeInt(((android.util.Size)v).getHeight());}
  else if(v instanceof android.util.SizeF){writeInt(29);writeFloat(((android.util.SizeF)v).getWidth());writeFloat(((android.util.SizeF)v).getHeight());}
  else if(v instanceof short[]){
   writeInt(30);short[] arr=(short[])v;writeInt(arr.length);for(short s:arr)writeInt(s);
  }else if(v instanceof char[]){
   writeInt(31);char[] arr=(char[])v;writeInt(arr.length);for(char c:arr)writeInt(c);
  }else if(v instanceof java.io.Serializable){writeInt(21);writeSerializable((java.io.Serializable)v);}
  else throw new RuntimeException("Parcel: unable to marshal value "+v);
 }
 public final Object readValue(ClassLoader loader){
  if(parcelableDepth>=64)throw new BadParcelableException("Parcel value depth limit");
  parcelableDepth++;
  try{return readValueContents(loader);}finally{parcelableDepth--;}
 }
 public final <T> T readValue(ClassLoader loader,Class<T> expected){
  java.util.Objects.requireNonNull(expected);
  Object value=readValue(loader);
  if(value!=null&&!expected.isInstance(value))throw new BadParcelableException("Parcel value does not match "+expected.getName());
  return expected.cast(value);
 }
 private Object readValueContents(ClassLoader loader){
  int type=readInt();
  switch(type){
   case -1:return null;
   case 0:return readString();
   case 1:return Integer.valueOf(readInt());
   case 2:return readHashMap(loader);
   case 3:return readBundle(loader);
   case 4:return readParcelable(loader);
   case 5:return Short.valueOf((short)readInt());
   case 6:return Long.valueOf(readLong());
   case 7:return Float.valueOf(readFloat());
   case 8:return Double.valueOf(readDouble());
   case 9:return Boolean.valueOf(readInt()!=0);
   case 10:return readString();
   case 11:return readArrayList(loader);
   case 12:{
    int n=readInt();if(n<0)return null;if(n>65536)throw new RuntimeException("Parcel SparseArray limit");
    android.util.SparseArray<Object> sa=new android.util.SparseArray<Object>(n);
    for(int i=0;i<n;i++)sa.append(readInt(),readValue(loader));
    return sa;
   }
   case 13:return createByteArray();
   case 14:return createStringArray();
   case 15:return readStrongBinder();
   case 16:return readParcelableArray(loader);
   case 18:return createIntArray();
   case 19:return createLongArray();
   case 20:return Byte.valueOf(readByte());
   case 21:return readSerializable();
   case 23:return createBooleanArray();
   case 24:return createDoubleArray();
   case 25:return createFloatArray();
   case 26:{
    int n=readInt();if(n<0||n>65536)throw new RuntimeException("Parcel CharSequence[] limit");
    CharSequence[] cs=new CharSequence[n];for(int i=0;i<n;i++)cs[i]=readString();
    return cs;
   }
   case 27:return Character.valueOf((char)readInt());
   case 28:return new android.util.Size(readInt(),readInt());
   case 29:return new android.util.SizeF(readFloat(),readFloat());
   case 30:{
    int n=readInt();if(n<0||n>65536)throw new RuntimeException("Parcel short[] limit");
    short[] arr=new short[n];for(int i=0;i<n;i++)arr[i]=(short)readInt();return arr;
   }
   case 31:{
    int n=readInt();if(n<0||n>65536)throw new RuntimeException("Parcel char[] limit");
    char[] arr=new char[n];for(int i=0;i<n;i++)arr[i]=(char)readInt();return arr;
   }
   default:throw new RuntimeException("Parcel: unknown value tag "+type);
  }
 }
 public final <T extends Parcelable> void writeTypedObject(T value,int flags){if(value==null){writeInt(0);return;}writeInt(1);value.writeToParcel(this,flags);}
 public final <T> T readTypedObject(Parcelable.Creator<T> creator){if(readInt()==0)return null;return creator.createFromParcel(this);}
 public final <T extends Parcelable> void writeTypedList(java.util.List<T> value){
  if(value==null){writeInt(-1);return;}
  int length=value.size();writeInt(length);
  for(int i=0;i<length;i++){T item=value.get(i);if(item==null)writeInt(0);else{writeInt(1);item.writeToParcel(this,0);}}
 }
 public final <T> java.util.ArrayList<T> createTypedArrayList(Parcelable.Creator<T> creator){
  int length=readInt();if(length<0)return null;if(length>65536)throw new RuntimeException("Parcel typed list limit");
  java.util.ArrayList<T> value=new java.util.ArrayList<T>(length);
  for(int i=0;i<length;i++)value.add(readInt()!=0?creator.createFromParcel(this):null);
  return value;
 }
 public final <T> void readTypedList(java.util.List<T> list,Parcelable.Creator<T> creator){
  if(list==null)throw new NullPointerException("list");
  int length=readInt();list.clear();if(length<0)return;if(length>65536)throw new RuntimeException("Parcel typed list limit");
  for(int i=0;i<length;i++)list.add(readInt()!=0?creator.createFromParcel(this):null);
 }
 public final <T extends Parcelable> void writeTypedArray(T[] value,int flags){
  if(value==null){writeInt(-1);return;}
  writeInt(value.length);for(T item:value){if(item==null)writeInt(0);else{writeInt(1);item.writeToParcel(this,flags);}}
 }
 public final <T> T[] createTypedArray(Parcelable.Creator<T> creator){
  int length=readInt();if(length<0)return null;if(length>65536)throw new RuntimeException("Parcel typed array limit");
  T[] value=creator.newArray(length);for(int i=0;i<length;i++)value[i]=readInt()!=0?creator.createFromParcel(this):null;return value;
 }
 public final <T> void readTypedArray(T[] value,Parcelable.Creator<T> creator){
  if(value==null)throw new NullPointerException("value");
  int length=readInt();if(length!=value.length)throw new RuntimeException("Parcel typed array length mismatch");
  for(int i=0;i<length;i++)value[i]=readInt()!=0?creator.createFromParcel(this):null;
 }
 public final void writeParcelableList(java.util.List<? extends Parcelable> value,int flags){
  if(value==null){writeInt(-1);return;}
  int length=value.size();writeInt(length);for(int i=0;i<length;i++)writeParcelable(value.get(i),flags);
 }
 public final <T extends Parcelable> java.util.ArrayList<T> readParcelableList(java.util.List<T> list,ClassLoader loader){
  int length=readInt();if(length<0){if(list!=null)list.clear();return null;}
  if(length>65536)throw new RuntimeException("Parcel parcelable list limit");
  java.util.ArrayList<T> out=list instanceof java.util.ArrayList?(java.util.ArrayList<T>)list:new java.util.ArrayList<T>(length);
  out.clear();for(int i=0;i<length;i++)out.add(this.<T>readParcelable(loader));return out;
 }
 public static Parcel obtain(IBinder binder){return obtain();}
 public final void writeInterfaceToken(String descriptor){if(descriptor==null)throw new NullPointerException("descriptor");writeString(descriptor);}
 public final void enforceInterface(String descriptor){if(descriptor==null||!descriptor.equals(readString()))throw new SecurityException("Binder interface mismatch");}
 public final void enforceNoDataAvail(){if(dataAvail()!=0)throw new IllegalArgumentException("Unexpected trailing parcel data");}
 public final void writeNoException(){writeInt(0);}
 public final void writeException(Exception exception){
  int code=exception instanceof SecurityException?-1:exception instanceof IllegalArgumentException?-3:
   exception instanceof NullPointerException?-4:exception instanceof IllegalStateException?-5:
   exception instanceof UnsupportedOperationException?-7:0;
  if(code==0)throw new RuntimeException(exception);
  writeInt(code);writeString(exception.getMessage());
 }
 // Android's native exception-header read returns zero on an incomplete int
 // without advancing the cursor. An unhandled Binder transaction still returns
 // false; inspecting its empty reply must not invent a remote exception.
 public final int readExceptionCode(){live();return dataAvail()<4?0:readInt();}
 public final void readException(){int code=readExceptionCode();if(code!=0)readException(code,readString());}
 public final void readException(int code,String message){
  switch(code){case 0:return;case -1:throw new SecurityException(message);case -3:throw new IllegalArgumentException(message);
   case -4:throw new NullPointerException(message);case -5:throw new IllegalStateException(message);case -7:throw new UnsupportedOperationException(message);
   default:throw new RuntimeException("Remote exception "+code+": "+message);}
 }
 private void writeObject(Object value,int marker){
  live();if(objects.size()>=1024&&!objects.containsKey(position))throw new IllegalStateException("Parcel attachment limit");
  int offset=position;writeInt(marker);objects.put(offset,value);
 }
 private Object readObject(int marker,Class<?> type){
  int offset=position;int value=readInt();
  if(value==0&&type==IBinder.class)return null;
  Object object=objects.get(offset);
  if(value!=marker||!type.isInstance(object))throw new IllegalArgumentException("Invalid parcel attachment");
  return object;
 }
 public final void writeStrongBinder(IBinder binder){if(binder==null)writeInt(0);else writeObject(binder,0x42494e44);}
 public final void writeStrongInterface(IInterface owner){writeStrongBinder(owner==null?null:owner.asBinder());}
 public final IBinder readStrongBinder(){return (IBinder)readObject(0x42494e44,IBinder.class);}
 private int binderCount(){
  int n=readInt();
  if(n < -1 || n > 65536 || n > dataAvail()/4)throw new BadParcelableException("Invalid Binder collection size");
  return n;
 }
 public final void writeBinderList(java.util.List<IBinder> list){
  if(list==null){writeInt(-1);return;}
  int size=list.size();
  if(size>65536)throw new IllegalArgumentException("Binder list limit");
  writeInt(size);
  for(int i=0;i<size;i++)writeStrongBinder(list.get(i));
 }
 public final ArrayList<IBinder> createBinderArrayList(){
  int count=binderCount();
  if(count<0)return null;
  ArrayList<IBinder> items=new ArrayList<IBinder>(count);
  for(int i=0;i<count;i++)items.add(readStrongBinder());
  return items;
 }
 public final void readBinderList(java.util.List<IBinder> out){
  ArrayList<IBinder> items=createBinderArrayList();
  out.clear();
  if(items!=null)out.addAll(items);
 }
 public final void writeBinderArray(IBinder[] array){
  if(array==null){writeInt(-1);return;}
  if(array.length>65536)throw new IllegalArgumentException("Binder array limit");
  writeInt(array.length);
  for(IBinder item:array)writeStrongBinder(item);
 }
 public final IBinder[] createBinderArray(){
  int n=binderCount();
  if(n<0)return null;
  IBinder[] result=new IBinder[n];
  for(int i=0;i<n;i++)result[i]=readStrongBinder();
  return result;
 }
 public final void readBinderArray(IBinder[] out){
  int n=binderCount();
  if(out.length!=n)throw new BadParcelableException("Binder array length mismatch");
  for(int i=0;i<n;i++)out[i]=readStrongBinder();
 }
 public final boolean hasBinders(){live();for(Object value:objects.values())if(value instanceof IBinder)return true;return false;}
 public final boolean hasFileDescriptors(){live();for(Object value:objects.values())if(value instanceof ParcelFileDescriptor)return true;return false;}
 public final void writeFileDescriptor(java.io.FileDescriptor descriptor){
  ParcelFileDescriptor copy;
  try{copy=ParcelFileDescriptor.dup(descriptor);}catch(java.io.IOException error){throw new IllegalStateException("Cannot duplicate parcel descriptor",error);}
  boolean stored=false;
  try{writeObject(copy,0x46494c45);stored=true;}finally{if(!stored)try{copy.close();}catch(java.io.IOException ignored){}}
 }
 public final ParcelFileDescriptor readFileDescriptor(){
  ParcelFileDescriptor stored=(ParcelFileDescriptor)readObject(0x46494c45,ParcelFileDescriptor.class);
  try{return stored.dup();}catch(java.io.IOException error){throw new IllegalStateException("Cannot duplicate received descriptor",error);}
 }
 // Package-private capability access for the private Binder transport. Raw bytes
 // alone never grant a Binder handle or descriptor: each slot is validated here.
 byte[] transportBytes(){live();return java.util.Arrays.copyOf(data,size);}
 java.util.Map<Integer,Object> transportObjects(){live();return new java.util.TreeMap<Integer,Object>(objects);}
 void transportAttach(int offset,Object value){
  live();if(offset<0||offset>size-4||objects.size()>=1024)throw new IllegalArgumentException("Invalid attachment offset");
  Integer before=objects.floorKey(offset),after=objects.ceilingKey(offset);
  if(before!=null&&before+4>offset||after!=null&&after<offset+4)throw new IllegalArgumentException("Overlapping parcel attachments");
  int marker=(data[offset]&255)|((data[offset+1]&255)<<8)|((data[offset+2]&255)<<16)|((data[offset+3]&255)<<24);
  if(!(value instanceof IBinder&&marker==0x42494e44)&&!(value instanceof ParcelFileDescriptor&&marker==0x46494c45))
   throw new IllegalArgumentException("Attachment type mismatch");
  objects.put(offset,value);
 }
 void transportMoveFrom(Parcel source){
  live();source.live();if(source==this)return;
  byte[] replacement=new byte[64];discardObjects(0,MAX);
  java.util.TreeMap<Integer,Object> empty=objects;objects=source.objects;source.objects=empty;
  data=source.data;size=source.size;position=0;source.data=replacement;source.size=source.position=0;
 }
 /** Copy data and owned attachments; source position and lifetime are independent. */
 public final void appendFrom(Parcel source,int offset,int length){
  live();java.util.Objects.requireNonNull(source,"source").live();
  if(offset<0||length<0||offset>source.size||length>source.size-offset)throw new IllegalArgumentException("Parcel copy range");
  if(length==0)return;
  if(length>MAX-position)throw new IllegalStateException("Parcel capacity");
  int end=offset+length,destination=position,remaining=0;
  java.util.TreeMap<Integer,Object> copied=new java.util.TreeMap<Integer,Object>();
  for(java.util.Map.Entry<Integer,Object> entry:source.objects.entrySet()){
   int slot=entry.getKey();if(slot<end&&slot+4>offset){
    if(slot<offset||slot+4>end)throw new IllegalArgumentException("Partial parcel attachment");
    copied.put(destination+slot-offset,entry.getValue());
   }
  }
  for(Integer slot:objects.keySet())if(!(slot<destination+length&&slot+4>destination))remaining++;
  if(remaining+copied.size()>1024)throw new IllegalStateException("Parcel attachment limit");
  byte[] bytes=java.util.Arrays.copyOfRange(source.data,offset,end);
  ArrayList<ParcelFileDescriptor> owned=new ArrayList<ParcelFileDescriptor>();boolean committed=false;
  try{
   for(java.util.Map.Entry<Integer,Object> entry:copied.entrySet())if(entry.getValue() instanceof ParcelFileDescriptor){
    ParcelFileDescriptor duplicate=((ParcelFileDescriptor)entry.getValue()).dup();owned.add(duplicate);entry.setValue(duplicate);
   }
   ensure(length);System.arraycopy(bytes,0,data,destination,length);position+=length;objects.putAll(copied);committed=true;
  }catch(java.io.IOException error){throw new IllegalStateException("Cannot duplicate parcel attachment",error);}
  finally{if(!committed)for(ParcelFileDescriptor descriptor:owned)try{descriptor.close();}catch(java.io.IOException ignored){}}
 }
 public final byte[] marshall(){live();if(!objects.isEmpty())throw new IllegalStateException("Cannot marshall Binder or descriptor attachments as bytes");byte[] out=new byte[size];System.arraycopy(data,0,out,0,size);return out;}
 public final void unmarshall(byte[] buffer,int offset,int length){
  live();if(buffer==null)throw new NullPointerException("buffer");
  if(offset<0||length<0||offset>buffer.length-length||length>MAX)throw new IllegalArgumentException("Parcel buffer");
  if(data.length<length)data=new byte[Math.min(MAX,Math.max(64,length))];
  discardObjects(0,MAX);System.arraycopy(buffer,offset,data,0,length);size=length;position=0;
 }
}

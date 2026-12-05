// SPDX-License-Identifier: GPL-3.0-only
package android.media;
import java.io.*;
import java.util.List;
import java.util.Map;
import java.util.UUID;
import android.content.Context;
import android.content.res.AssetFileDescriptor;
import android.content.res.Resources;
import android.net.Uri;
import android.os.Handler;
import android.os.Looper;
import android.os.Parcel;
import android.os.Parcelable;
import android.os.PersistableBundle;
import android.view.Surface;
import android.view.SurfaceHolder;
import java.nio.ByteBuffer;
import shiraz.runtime.NativeFd;
import shiraz.runtime.NativePlayback;
/** Local, bounded audio and synchronized video playback. Network streams fail explicitly through the Android error paths. */
public class MediaPlayer implements VolumeAutomation, AudioRouting {
 public interface OnCompletionListener {void onCompletion(MediaPlayer player);}
 public interface OnErrorListener {boolean onError(MediaPlayer player,int what,int extra);}
 public interface OnPreparedListener {void onPrepared(MediaPlayer player);}
 public interface OnSeekCompleteListener {void onSeekComplete(MediaPlayer player);}
 public interface OnInfoListener {boolean onInfo(MediaPlayer player,int what,int extra);}
 public interface OnBufferingUpdateListener {void onBufferingUpdate(MediaPlayer player,int percent);}
 public interface OnVideoSizeChangedListener {void onVideoSizeChanged(MediaPlayer player,int width,int height);}
 public interface OnTimedTextListener {void onTimedText(MediaPlayer mp, TimedText text);}
 public interface OnSubtitleDataListener {void onSubtitleData(MediaPlayer mp, SubtitleData data);}
 public interface OnMediaTimeDiscontinuityListener {void onMediaTimeDiscontinuity(MediaPlayer mp, MediaTimestamp mts);}
 public interface OnTimedMetaDataAvailableListener {void onTimedMetaDataAvailable(MediaPlayer mp, TimedMetaData data);}
 public interface OnDrmConfigHelper {void onDrmConfig(MediaPlayer mp);}
 public interface OnDrmInfoListener {void onDrmInfo(MediaPlayer mp, DrmInfo drmInfo);}
 public interface OnDrmPreparedListener {void onDrmPrepared(MediaPlayer mp, int status);}

 public static final class DrmInfo {
  private final Map<UUID, byte[]> mPssh;
  private final UUID[] mSupportedSchemes;
  DrmInfo(Map<UUID, byte[]> pssh, UUID[] supportedSchemes) {
   mPssh = pssh;
   mSupportedSchemes = supportedSchemes != null ? supportedSchemes.clone() : new UUID[0];
  }
  public Map<UUID, byte[]> getPssh() { return mPssh; }
  public UUID[] getSupportedSchemes() { return mSupportedSchemes.clone(); }
 }

 public static final class MetricsConstants {
  public static final String MIME_TYPE_VIDEO = "android.media.mediaplayer.video.mime";
  public static final String CODEC_VIDEO = "android.media.mediaplayer.video.codec";
  public static final String WIDTH = "android.media.mediaplayer.width";
  public static final String HEIGHT = "android.media.mediaplayer.height";
  public static final String FRAMES = "android.media.mediaplayer.frames";
  public static final String FRAMES_DROPPED = "android.media.mediaplayer.dropped";
  public static final String MIME_TYPE_AUDIO = "android.media.mediaplayer.audio.mime";
  public static final String CODEC_AUDIO = "android.media.mediaplayer.audio.codec";
  public static final String DURATION = "android.media.mediaplayer.durationMs";
  public static final String PLAYING = "android.media.mediaplayer.playingMs";
  public static final String ERRORS = "android.media.mediaplayer.err";
  public static final String ERROR_CODE = "android.media.mediaplayer.errcode";
  private MetricsConstants() {}
 }

 public static final class NoDrmSchemeException extends MediaDrmException {
  public NoDrmSchemeException(String detailMessage) { super(detailMessage); }
 }

 public static final class ProvisioningNetworkErrorException extends MediaDrmException {
  public ProvisioningNetworkErrorException(String detailMessage) { super(detailMessage); }
 }

 public static final class ProvisioningServerErrorException extends MediaDrmException {
  public ProvisioningServerErrorException(String detailMessage) { super(detailMessage); }
 }

 public static class TrackInfo implements Parcelable {
  public static final int MEDIA_TRACK_TYPE_UNKNOWN = 0;
  public static final int MEDIA_TRACK_TYPE_VIDEO = 1;
  public static final int MEDIA_TRACK_TYPE_AUDIO = 2;
  public static final int MEDIA_TRACK_TYPE_TIMEDTEXT = 3;
  public static final int MEDIA_TRACK_TYPE_SUBTITLE = 4;
  public static final int MEDIA_TRACK_TYPE_METADATA = 5;
  private final int mTrackType;
  private final MediaFormat mFormat;
  TrackInfo(int trackType, MediaFormat format) {
   mTrackType = trackType;
   mFormat = format;
  }
  public int getTrackType() { return mTrackType; }
  public String getLanguage() {
   if (mFormat != null && mFormat.containsKey(MediaFormat.KEY_LANGUAGE)) {
    String lang = mFormat.getString(MediaFormat.KEY_LANGUAGE);
    if (lang != null && !lang.isEmpty()) return lang;
   }
   return "und";
  }
  public MediaFormat getFormat() { return mFormat; }
  @Override public int describeContents() { return 0; }
  @Override public void writeToParcel(Parcel dest, int flags) {
   dest.writeInt(mTrackType);
   dest.writeString(getLanguage());
  }
  @Override public String toString() {
   return "TrackInfo{type=" + mTrackType + ", lang=" + getLanguage() + "}";
  }
 }

 public static final int MEDIA_ERROR_UNKNOWN=1,MEDIA_ERROR_SERVER_DIED=100,MEDIA_ERROR_NOT_VALID_FOR_PROGRESSIVE_PLAYBACK=200,
  MEDIA_ERROR_IO=-1004,MEDIA_ERROR_MALFORMED=-1007,MEDIA_ERROR_UNSUPPORTED=-1010,MEDIA_ERROR_TIMED_OUT=-110;
 public static final int MEDIA_INFO_UNKNOWN=1,MEDIA_INFO_STARTED_AS_NEXT=2,MEDIA_INFO_VIDEO_RENDERING_START=3,
  MEDIA_INFO_VIDEO_TRACK_LAGGING=700,MEDIA_INFO_BUFFERING_START=701,MEDIA_INFO_BUFFERING_END=702,
  MEDIA_INFO_BAD_INTERLEAVING=800,MEDIA_INFO_NOT_SEEKABLE=801,MEDIA_INFO_METADATA_UPDATE=802,
  MEDIA_INFO_AUDIO_NOT_PLAYING=804,MEDIA_INFO_VIDEO_NOT_PLAYING=805,
  MEDIA_INFO_UNSUPPORTED_SUBTITLE=901,MEDIA_INFO_SUBTITLE_TIMED_OUT=902;
 public static final String MEDIA_MIMETYPE_TEXT_SUBRIP = "application/x-subrip";
 public static final int PREPARE_DRM_STATUS_SUCCESS = 0, PREPARE_DRM_STATUS_PROVISIONING_NETWORK_ERROR = 1,
  PREPARE_DRM_STATUS_PROVISIONING_SERVER_ERROR = 2, PREPARE_DRM_STATUS_PREPARATION_ERROR = 3;
 public static final int VIDEO_SCALING_MODE_SCALE_TO_FIT = 1, VIDEO_SCALING_MODE_SCALE_TO_FIT_WITH_CROPPING = 2;
 public static final int SEEK_PREVIOUS_SYNC=0,SEEK_NEXT_SYNC=1,SEEK_CLOSEST_SYNC=2,SEEK_CLOSEST=3;
 private static final String TAG="MediaPlayer";
 private static final int MAX_SOURCE=16*1024*1024;
 private static final java.util.concurrent.atomic.AtomicInteger SESSIONS=new java.util.concurrent.atomic.AtomicInteger(1);
 private enum State {IDLE,INITIALIZED,PREPARING,PREPARED,STARTED,PAUSED,STOPPED,COMPLETE,ERROR,RELEASED}
 private static final class VideoTrack {
  final MediaFormat format;
  final String mime;
  final int width, height;
  final long durationUs;
  final byte[][] samples;
  final long[] ptsUs;
  final int[] flags;
  VideoTrack(MediaFormat format, String mime, int width, int height, long durationUs,
          byte[][] samples, long[] ptsUs, int[] flags) {
   this.format = format;
   this.mime = mime;
   this.width = width;
   this.height = height;
   this.durationUs = durationUs;
   this.samples = samples;
   this.ptsUs = ptsUs;
   this.flags = flags;
  }
 }
 private static final int MAX_DECODED_PCM = 64 * 1024 * 1024;
 private final Object videoRenderLock = new Object();
 private State state=State.IDLE;private byte[] source,pcm;private int rate,channels,offset,generation,lifecycleGen;private boolean looping,displayAttached;private float volume=1;private AudioTrack track;
 private SurfaceHolder displayHolder;private Surface surface;private VideoTrack videoTrack;private MediaFormat audioFormat;
 private int videoWidth,videoHeight,durationMs,positionMs;private long framesRendered,framesDropped;
 private int sessionId=SESSIONS.getAndIncrement();
 private PlaybackParams playbackParams=new PlaybackParams().setSpeed(1.0f).setPitch(1.0f);
 private SyncParams syncParams=new SyncParams().allowDefaults();
 private AudioDeviceInfo preferredDevice;
 private OnCompletionListener completion;private OnErrorListener error;private OnPreparedListener prepared;private OnSeekCompleteListener seekComplete;
 private OnInfoListener infoListener;private OnVideoSizeChangedListener videoSizeChanged;
 private final Handler handler;
 public MediaPlayer(){Looper looper=Looper.myLooper();if(looper==null)looper=Looper.getMainLooper();handler=looper==null?null:new Handler(looper);}
 public MediaPlayer(Context context){this();if(context==null)throw new NullPointerException("context");}
 public static MediaPlayer create(Context context,int resid){return create(context,resid,null,0);}
 public static MediaPlayer create(Context context,int resid,AudioAttributes attributes,int audioSessionId){
  if(context==null)throw new NullPointerException("context");
  MediaPlayer player=new MediaPlayer();
  try{
   if(attributes!=null)player.setAudioAttributes(attributes);
   if(audioSessionId>0)player.setAudioSessionId(audioSessionId);
   Resources resources=context.getResources();AssetFileDescriptor asset=null;
   try{asset=resources.openRawResourceFd(resid);}catch(Resources.NotFoundException compressed){asset=null;}
   if(asset!=null){try{player.setDataSource(asset);}finally{asset.close();}}
   else{try(InputStream in=resources.openRawResource(resid)){player.setSource(readBounded(in));}}
   player.prepare();return player;
  }catch(IOException|IllegalArgumentException|SecurityException|Resources.NotFoundException failure){
   android.util.Log.w(TAG,"create failed",failure);player.release();return null;
  }
 }
 public static MediaPlayer create(Context context,Uri uri){return create(context,uri,null,null,0);}
 public static MediaPlayer create(Context context,Uri uri,SurfaceHolder holder){return create(context,uri,holder,null,0);}
 public static MediaPlayer create(Context context,Uri uri,SurfaceHolder holder,AudioAttributes attributes,int audioSessionId){
  MediaPlayer player=new MediaPlayer();
  try{
   if(attributes!=null)player.setAudioAttributes(attributes);
   if(audioSessionId>0)player.setAudioSessionId(audioSessionId);
   player.setDataSource(context,uri);if(holder!=null)player.setDisplay(holder);player.prepare();return player;
  }catch(IOException|IllegalArgumentException|SecurityException failure){
   android.util.Log.w(TAG,"create failed",failure);player.release();return null;
  }
 }
 private void live(){if(state==State.RELEASED)throw new IllegalStateException("MediaPlayer released");}
 private synchronized Surface resolveSurface(){return displayHolder!=null?displayHolder.getSurface():surface;}
 private static byte[] readBounded(InputStream in)throws IOException{
  ByteArrayOutputStream out=new ByteArrayOutputStream();byte[] buffer=new byte[8192];int n;
  while((n=in.read(buffer))>0){if(out.size()+(long)n>MAX_SOURCE)throw new IOException("Audio source region limit");out.write(buffer,0,n);}
  return out.toByteArray();
 }
 private synchronized void setSource(byte[] bytes)throws IOException{live();if(state!=State.IDLE)throw new IllegalStateException("MediaPlayer is not idle");if(bytes.length>MAX_SOURCE)throw new IOException("Audio source region limit");source=bytes;state=State.INITIALIZED;}
 public synchronized void setDataSource(FileDescriptor fd,long start,long length)throws IOException{live();if(state!=State.IDLE)throw new IllegalStateException("MediaPlayer is not idle");if(fd==null||start<0||length<0||length>MAX_SOURCE)throw new IOException("Audio source region limit");synchronized(fd){source=NativeFd.readRegion(fd,start,length);}state=State.INITIALIZED;}
 public void setDataSource(FileDescriptor fd)throws IOException{setDataSource(fd,0,NativeFd.size(fd));}
 public void setDataSource(AssetFileDescriptor asset)throws IOException{
  if(asset==null)throw new IllegalArgumentException("asset");
  if(asset.getDeclaredLength()<0)setDataSource(asset.getFileDescriptor());else setDataSource(asset.getFileDescriptor(),asset.getStartOffset(),asset.getDeclaredLength());
 }
 public void setDataSource(MediaDataSource data) {
  if(data==null)throw new IllegalArgumentException("data source");
  try {
   long size=data.getSize();if(size<0||size>MAX_SOURCE)throw new IOException("Audio data source must have a known size up to the region limit");
   byte[] bytes=new byte[(int)size];int done=0;
   while(done<bytes.length){int n=data.readAt(done,bytes,done,bytes.length-done);if(n<=0)throw new IOException("Short media data source");done+=n;}
   setSource(bytes);
  } catch (IOException e) {
   throw new IllegalArgumentException(e.getMessage(), e);
  }
 }
 public void setDataSource(String path)throws IOException{
  if(path==null)throw new IllegalArgumentException("path");
  if(network(path))throw new IOException("Network media streams are not implemented: "+path);
  if(path.startsWith("file://"))path=Uri.parse(path).getPath();
  try(FileInputStream in=new FileInputStream(path)){setDataSource(in.getFD());}
 }
 public void setDataSource(Context context,Uri uri)throws IOException{setDataSource(context,uri,null);}
 public void setDataSource(Context context,Uri uri,Map<String,String> headers,List<java.net.HttpCookie> cookies)throws IOException{setDataSource(context,uri,headers);}
 public void setDataSource(Context context,Uri uri,Map<String,String> headers)throws IOException{
  if(context==null||uri==null)throw new IllegalArgumentException("context/uri");
  if(network(uri.toString()))throw new IOException("Network media streams are not implemented: "+uri.getScheme());
  if("file".equals(uri.getScheme())||uri.getScheme()==null){setDataSource(uri.getPath());return;}
  try(InputStream in=context.getContentResolver().openInputStream(uri)){if(in==null)throw new FileNotFoundException(uri.toString());setSource(readBounded(in));}
 }
 private static boolean network(String location){String lower=location.toLowerCase(java.util.Locale.ROOT);return lower.startsWith("http://")||lower.startsWith("https://")||lower.startsWith("rtsp://");}
 private static final class Decoded {
  final byte[] pcm;final int rate,channels,durationMs;final MediaFormat audioFormat;final VideoTrack video;
  Decoded(byte[] pcm,int rate,int channels,int durationMs,MediaFormat audioFormat,VideoTrack video){
   this.pcm=pcm;this.rate=rate;this.channels=channels;this.durationMs=durationMs;this.audioFormat=audioFormat;this.video=video;
  }
 }
 private static MediaExtractor openMemoryExtractor(final byte[] bytes)throws IOException{
  MediaExtractor extractor=new MediaExtractor();
  extractor.setDataSource(new MediaDataSource(){
   @Override public int readAt(long position,byte[] buffer,int offset,int size){
    if(position<0||position>=bytes.length)return -1;
    int n=(int)Math.min(size,bytes.length-position);
    System.arraycopy(bytes,(int)position,buffer,offset,n);
    return n;
   }
   @Override public long getSize(){return bytes.length;}
   @Override public void close(){}
  });
  return extractor;
 }
 private static VideoTrack extractVideoTrack(MediaExtractor extractor,int trackIndex,MediaFormat fmt)throws IOException{
  String mime=fmt.getString(MediaFormat.KEY_MIME);
  int w=fmt.getInteger(MediaFormat.KEY_WIDTH,0),h=fmt.getInteger(MediaFormat.KEY_HEIGHT,0);
  if(mime==null||w<1||h<1)throw new IOException("Invalid video track metadata");
  MediaCodec probe=MediaCodec.createDecoderByType(mime);probe.release();
  extractor.selectTrack(trackIndex);
  java.util.ArrayList<byte[]> packets=new java.util.ArrayList<byte[]>();
  java.util.ArrayList<Long> ptsList=new java.util.ArrayList<Long>();
  java.util.ArrayList<Integer> flagList=new java.util.ArrayList<Integer>();
  ByteBuffer buf=ByteBuffer.allocate(Math.max(65536,fmt.getInteger(MediaFormat.KEY_MAX_INPUT_SIZE,0)));
  long maxPtsUs=0;
  for(;;){
   int idx=extractor.getSampleTrackIndex();
   if(idx<0)break;
   if(idx==trackIndex){
    long sampleSize=extractor.getSampleSize();
    if(sampleSize<0||sampleSize>MAX_SOURCE)throw new IOException("Video sample exceeds bounds");
    if(sampleSize>buf.capacity())buf=ByteBuffer.allocate((int)sampleSize);
    buf.clear();
    int n=extractor.readSampleData(buf,0);
    if(n>0){
     byte[] packet=new byte[n];
     buf.rewind();
     buf.get(packet);
     long pts=Math.max(0L,extractor.getSampleTime());
     if(pts>maxPtsUs)maxPtsUs=pts;
     packets.add(packet);
     ptsList.add(Long.valueOf(pts));
     flagList.add(Integer.valueOf(extractor.getSampleFlags()));
    }
   }
   if(!extractor.advance())break;
  }
  extractor.unselectTrack(trackIndex);
  if(packets.isEmpty())throw new IOException("Video track contains no samples");
  long durationUs=fmt.containsKey(MediaFormat.KEY_DURATION)?fmt.getLong(MediaFormat.KEY_DURATION):(maxPtsUs+33333L);
  byte[][] samples=packets.toArray(new byte[packets.size()][]);
  long[] ptsUs=new long[ptsList.size()];
  int[] flags=new int[flagList.size()];
  for(int i=0;i<ptsUs.length;i++){ptsUs[i]=ptsList.get(i).longValue();flags[i]=flagList.get(i).intValue();}
  return new VideoTrack(fmt,mime,w,h,durationUs,samples,ptsUs,flags);
 }
 private static Decoded decodeAudioTrack(MediaExtractor extractor,int audioIndex,MediaFormat fmt,byte[] bytes)throws IOException{
  String mime=fmt.getString(MediaFormat.KEY_MIME);
  if("audio/mp4a-latm".equals(mime)||"audio/opus".equals(mime)){
   MediaCodec codec=null;
   try{
    codec=MediaCodec.createDecoderByType(mime);
    codec.configure(fmt,null,null,0);
    codec.start();
    extractor.selectTrack(audioIndex);
    ByteArrayOutputStream pcmOut=new ByteArrayOutputStream();
    MediaCodec.BufferInfo info=new MediaCodec.BufferInfo();
    ByteBuffer readBuf=ByteBuffer.allocate(65536);
    boolean inputEos=false,outputEos=false;
    int outRate=fmt.getInteger(MediaFormat.KEY_SAMPLE_RATE,44100);
    int outChannels=fmt.getInteger(MediaFormat.KEY_CHANNEL_COUNT,1);
    while(!outputEos){
     if(!inputEos){
      int inIdx=codec.dequeueInputBuffer(0);
      if(inIdx>=0){
       while(extractor.getSampleTrackIndex()>=0&&extractor.getSampleTrackIndex()!=audioIndex&&extractor.advance()){}
       int idx=extractor.getSampleTrackIndex();
       if(idx==audioIndex){
        long sz=extractor.getSampleSize();
        if(sz>0&&sz<=readBuf.capacity()){
         readBuf.clear();
         int n=extractor.readSampleData(readBuf,0);
         long pts=Math.max(0L,extractor.getSampleTime());
         if(n>0){
          readBuf.position(0);
          readBuf.limit(n);
          ByteBuffer inBuf=codec.getInputBuffer(inIdx);
          inBuf.clear();
          if(n>inBuf.remaining())throw new IOException("Audio sample exceeds codec input buffer");
          inBuf.put(readBuf);
          codec.queueInputBuffer(inIdx,0,n,pts,0);
         }else{
          codec.queueInputBuffer(inIdx,0,0,0,0);
         }
        }else{
         codec.queueInputBuffer(inIdx,0,0,0,0);
        }
        extractor.advance();
       }else{
        codec.queueInputBuffer(inIdx,0,0,0,MediaCodec.BUFFER_FLAG_END_OF_STREAM);
        inputEos=true;
       }
      }
     }
     int outIdx=codec.dequeueOutputBuffer(info,0);
     if(outIdx==MediaCodec.INFO_OUTPUT_FORMAT_CHANGED){
      MediaFormat outFmt=codec.getOutputFormat();
      outRate=outFmt.getInteger(MediaFormat.KEY_SAMPLE_RATE,outRate);
      outChannels=outFmt.getInteger(MediaFormat.KEY_CHANNEL_COUNT,outChannels);
     }else if(outIdx>=0){
      if((info.flags&MediaCodec.BUFFER_FLAG_END_OF_STREAM)!=0){
       codec.releaseOutputBuffer(outIdx,false);
       outputEos=true;
      }else{
       ByteBuffer outBuf=codec.getOutputBuffer(outIdx);
       if(outBuf!=null&&info.size>0){
        if(pcmOut.size()+info.size>MAX_DECODED_PCM)throw new IOException("Decoded audio exceeds limit");
        byte[] chunk=new byte[info.size];
        outBuf.position(info.offset);
        outBuf.get(chunk);
        pcmOut.write(chunk,0,chunk.length);
       }
       codec.releaseOutputBuffer(outIdx,false);
      }
     }
    }
    extractor.unselectTrack(audioIndex);
    byte[] pcm=pcmOut.toByteArray();
    if(pcm.length>0){
     int durationMs=(int)((long)pcm.length*1000L/(outRate*outChannels*2));
     MediaFormat audioOut=MediaFormat.createAudioFormat("audio/raw",outRate,outChannels);
     return new Decoded(pcm,outRate,outChannels,durationMs,audioOut,null);
    }
   }catch(RuntimeException|IOException ignored){
    try{extractor.unselectTrack(audioIndex);}catch(RuntimeException ignoredUnselect){}
   }finally{
    if(codec!=null)codec.release();
   }
  }
  try{
   int[] format=new int[2];
   byte[] samples=NativePlayback.decodeFile(bytes,format);
   int durationMs=(int)((long)samples.length*1000L/(format[0]*format[1]*2));
   return new Decoded(samples,format[0],format[1],durationMs,MediaFormat.createAudioFormat("audio/raw",format[0],format[1]),null);
  }catch(RuntimeException e){
   throw new IOException("Audio track decode failed",e);
  }
 }
 private static Decoded decode(byte[] bytes,Surface targetSurface,boolean displayAttached)throws IOException{
  if(displayAttached&&(targetSurface==null||!targetSurface.isValid()))
   throw new IOException("MediaPlayer display has no valid Surface");
  MediaExtractor extractor=null;
  try{
   try{
    extractor=openMemoryExtractor(bytes);
   }catch(IOException containerUnsupported){
    // Fall back to direct audio container decode (MP3/OGG/FLAC/etc.).
    extractor=null;
   }
   if(extractor!=null){
    int videoIdx=-1,audioIdx=-1;
    for(int i=0;i<extractor.getTrackCount();i++){
     MediaFormat fmt=extractor.getTrackFormat(i);
     String mime=fmt!=null?fmt.getString(MediaFormat.KEY_MIME):null;
     if(mime==null)continue;
     if(videoIdx<0&&mime.startsWith("video/"))videoIdx=i;
     else if(audioIdx<0&&mime.startsWith("audio/"))audioIdx=i;
    }
    if(videoIdx>=0){
     VideoTrack vt=extractVideoTrack(extractor,videoIdx,extractor.getTrackFormat(videoIdx));
     byte[] pcm=null;int rate=0,channels=0;MediaFormat audioFmt=null;
     if(audioIdx>=0){
      Decoded audio=decodeAudioTrack(extractor,audioIdx,extractor.getTrackFormat(audioIdx),bytes);
      pcm=audio.pcm;rate=audio.rate;channels=audio.channels;audioFmt=audio.audioFormat;
     }
     int audioMs=(pcm!=null&&rate>0&&channels>0)?(int)((long)pcm.length*1000L/(rate*channels*2)):0;
     int totalMs=Math.max((int)(vt.durationUs/1000L),audioMs);
     return new Decoded(pcm,rate,channels,totalMs,audioFmt,vt);
    }
   }
  }finally{
   if(extractor!=null)extractor.release();
  }
  try{
   int[] format=new int[2];
   byte[] samples=NativePlayback.decodeFile(bytes,format);
   int durationMs=(int)((long)samples.length*1000L/(format[0]*format[1]*2));
   return new Decoded(samples,format[0],format[1],durationMs,MediaFormat.createAudioFormat("audio/raw",format[0],format[1]),null);
  }catch(RuntimeException e){
   throw new IOException("Audio decoding failed",e);
  }
 }
 private void install(Decoded decoded){
  pcm=decoded.pcm;rate=decoded.rate;channels=decoded.channels;audioFormat=decoded.audioFormat;
  videoTrack=decoded.video;videoWidth=decoded.video!=null?decoded.video.width:0;
  videoHeight=decoded.video!=null?decoded.video.height:0;
  durationMs=decoded.durationMs;offset=0;positionMs=0;framesRendered=0;framesDropped=0;
  state=State.PREPARED;
  if(videoTrack!=null&&videoWidth>0&&videoHeight>0){
   final int lcToken=lifecycleGen,w=videoWidth,h=videoHeight;
   dispatchLifecycle(lcToken,new Runnable(){public void run(){
    OnVideoSizeChangedListener listener;
    synchronized(MediaPlayer.this){listener=videoSizeChanged;}
    if(listener!=null)listener.onVideoSizeChanged(MediaPlayer.this,w,h);
   }});
  }
 }
 public void prepare()throws IOException{
  byte[] input;Surface target;boolean attached;
  synchronized(this){live();if(state!=State.INITIALIZED&&state!=State.STOPPED)throw new IllegalStateException("MediaPlayer source not initialized");input=source;target=resolveSurface();attached=displayAttached;}
  try{Decoded decoded=decode(input,target,attached);synchronized(this){live();install(decoded);}}
  catch(IOException failure){synchronized(this){if(state!=State.RELEASED)state=State.ERROR;}throw failure;}
 }
 public synchronized void prepareAsync(){
  live();if(state!=State.INITIALIZED&&state!=State.STOPPED)throw new IllegalStateException("MediaPlayer source not initialized");
  state=State.PREPARING;final int token=generation;final int lcToken=lifecycleGen;final byte[] input=source;final Surface target=resolveSurface();final boolean attached=displayAttached;
  new Thread(new Runnable(){public void run(){
   try{
    final Decoded decoded=decode(input,target,attached);
    synchronized(MediaPlayer.this){if(token!=generation||lcToken!=lifecycleGen||state!=State.PREPARING)return;install(decoded);}
    dispatchLifecycle(lcToken,new Runnable(){public void run(){if(prepared!=null)prepared.onPrepared(MediaPlayer.this);}});
   }catch(IOException failure){
    synchronized(MediaPlayer.this){if(token!=generation||state!=State.PREPARING)return;state=State.ERROR;}
    android.util.Log.w(TAG,"prepareAsync failed",failure);post(token,true,attached?MEDIA_ERROR_UNSUPPORTED:MEDIA_ERROR_MALFORMED);
   }
  }},"Shiraz MediaPlayer prepare").start();
 }
 public synchronized void start(){live();if(state==State.STARTED)return;if(state!=State.PREPARED&&state!=State.PAUSED&&state!=State.COMPLETE)throw new IllegalStateException("MediaPlayer not prepared");if(state==State.COMPLETE){offset=0;positionMs=0;}
  state=State.STARTED;spawn();}
 private void spawn(){final int token=++generation;new Thread(new Runnable(){public void run(){play(token);}},"Shiraz MediaPlayer").start();}
 private void playAudioSegment(final int token,AudioTrack output,int startOffset,long audioStartUs)throws InterruptedException{
  int totalFrames=(pcm.length-startOffset)/(channels*2);
  int curOffset=startOffset;
  while(curOffset<pcm.length){
   synchronized(this){if(token!=generation||state!=State.STARTED)return;}
   int n=output.write(pcm,curOffset,Math.min(4096,pcm.length-curOffset),AudioTrack.WRITE_NON_BLOCKING);
   if(n<0)throw new IllegalStateException("Audio output failed: "+n);
   if(n>0){
    curOffset+=n;
    synchronized(this){if(token==generation){offset=curOffset;if(videoTrack==null)positionMs=(int)(((long)curOffset*1000L)/(rate*channels*2));}}
   }
   Thread.sleep(5);
  }
  output.shirazStartPending();
  long remainingMs=Math.max(0L,(long)totalFrames*1000L/rate);
  long deadline=android.os.SystemClock.uptimeMillis()+remainingMs+2000;
  while(output.getPlaybackHeadPosition()<totalFrames&&android.os.SystemClock.uptimeMillis()<deadline){
   synchronized(this){
    if(token!=generation||state!=State.STARTED)return;
    if(videoTrack==null){
     long head=output.getPlaybackHeadPosition();
     positionMs=(int)((audioStartUs+(head*1000000L)/rate)/1000L);
    }
   }
   Thread.sleep(5);
  }
  if(output.getPlaybackHeadPosition()<totalFrames)throw new IllegalStateException("Audio drain timed out");
 }
 private static int findStartVideoSample(VideoTrack vt,long targetUs){
  int best=0;
  for(int i=0;i<vt.samples.length;i++){
   if(vt.ptsUs[i]>targetUs)break;
   if((vt.flags[i]&MediaExtractor.SAMPLE_FLAG_SYNC)!=0)best=i;
  }
  return best;
 }
 private void play(final int token){
  final VideoTrack vt;final Surface renderSurface;
  synchronized(this){vt=videoTrack;renderSurface=resolveSurface();}
  if(vt!=null&&renderSurface!=null&&renderSurface.isValid()){
   playSynchronizedAv(token,vt,renderSurface);
   return;
  }
  if(pcm==null){
   playSilentTimeline(token);
   return;
  }
  AudioTrack output=null;int startOffset=0;
  try{
   synchronized(this){if(token!=generation||state!=State.STARTED)return;output=new AudioTrack(3,rate,channels==1?4:12,2,Math.max(4096,rate*channels/5),1);track=output;startOffset=offset;output.setVolume(volume);output.play();}
   long audioStartUs=rate>0&&channels>0?((long)(startOffset/(channels*2))*1000000L)/rate:0L;
   playAudioSegment(token,output,startOffset,audioStartUs);
   synchronized(this){if(token!=generation||state!=State.STARTED)return;positionMs=durationMs;state=State.COMPLETE;if(looping){start();return;}}
   post(token,false,0);
  }catch(Exception failure){synchronized(this){if(token!=generation||state==State.RELEASED||state!=State.STARTED)return;state=State.ERROR;}android.util.Log.w(TAG,"Audio playback failed",failure);post(token,true,MEDIA_ERROR_UNKNOWN);
  }finally{if(output!=null)output.release();synchronized(this){if(track==output)track=null;}}
 }
 private void playSilentTimeline(final int token){
  int startMs;int totalMs;
  synchronized(this){if(token!=generation||state!=State.STARTED)return;startMs=positionMs;totalMs=durationMs;}
  try{
   long t0=android.os.SystemClock.uptimeMillis();
   for(;;){
    synchronized(this){if(token!=generation||state!=State.STARTED)return;}
    long elapsed=android.os.SystemClock.uptimeMillis()-t0;
    int cur=(int)Math.min(totalMs,startMs+elapsed);
    synchronized(this){if(token==generation)positionMs=cur;}
    if(cur>=totalMs)break;
    Thread.sleep(10);
   }
   synchronized(this){if(token!=generation||state!=State.STARTED)return;state=State.COMPLETE;if(looping){start();return;}}
   post(token,false,0);
  }catch(Exception failure){synchronized(this){if(token!=generation||state==State.RELEASED||state!=State.STARTED)return;state=State.ERROR;}post(token,true,MEDIA_ERROR_UNKNOWN);}
 }
 private void playSynchronizedAv(final int token,final VideoTrack vt,final Surface renderSurface){
  synchronized(videoRenderLock){
   AudioTrack output=null;MediaCodec videoCodec=null;Thread audioThread=null;
   final boolean[] audioDone={false};final Exception[] audioFailure={null};
   try{
    final int startPosMs;final int startByteOffset;final boolean hasAudio;
    synchronized(this){
     if(token!=generation||state!=State.STARTED)return;
     startPosMs=positionMs;startByteOffset=offset;
     hasAudio=(pcm!=null&&pcm.length>0&&rate>0&&channels>0&&startByteOffset<pcm.length);
     if(hasAudio){
      output=new AudioTrack(3,rate,channels==1?4:12,2,Math.max(4096,rate*channels/5),1);
      track=output;output.setVolume(volume);output.play();
     }
    }
    final long startPosUs=(long)startPosMs*1000L;
    final long audioStartUs=hasAudio?((long)(startByteOffset/(channels*2))*1000000L)/rate:startPosUs;
    final AudioTrack audioOutput=output;
    if(hasAudio){
     audioThread=new Thread(new Runnable(){public void run(){
      try{playAudioSegment(token,audioOutput,startByteOffset,audioStartUs);}
      catch(Exception e){synchronized(MediaPlayer.this){if(token==generation&&state==State.STARTED)audioFailure[0]=e;}}
      finally{audioDone[0]=true;}
     }},"Shiraz MediaPlayer audio");
     audioThread.start();
    }
    videoCodec=MediaCodec.createDecoderByType(vt.mime);
    videoCodec.configure(vt.format,renderSurface,null,0);
    videoCodec.start();
    int sampleCursor=findStartVideoSample(vt,startPosUs);
    final long wallStartNs=System.nanoTime();
    MediaCodec.BufferInfo info=new MediaCodec.BufferInfo();
    boolean inputEos=false,outputEos=false,renderingStarted=false;
    long localRendered=0,localDropped=0;
    while(!outputEos){
     synchronized(this){if(token!=generation||state!=State.STARTED)return;}
     boolean progressed=false;
     if(!inputEos){
      int inIdx=videoCodec.dequeueInputBuffer(0);
      if(inIdx>=0){
       progressed=true;
       if(sampleCursor<vt.samples.length){
        byte[] sample=vt.samples[sampleCursor];
        ByteBuffer inBuf=videoCodec.getInputBuffer(inIdx);
        inBuf.clear();
        if(sample.length>inBuf.remaining())throw new IOException("Video sample exceeds codec input buffer");
        inBuf.put(sample);
        int codecFlags=(vt.flags[sampleCursor]&MediaExtractor.SAMPLE_FLAG_SYNC)!=0?MediaCodec.BUFFER_FLAG_KEY_FRAME:0;
        videoCodec.queueInputBuffer(inIdx,0,sample.length,vt.ptsUs[sampleCursor],codecFlags);
        sampleCursor++;
       }else{
        videoCodec.queueInputBuffer(inIdx,0,0,0,MediaCodec.BUFFER_FLAG_END_OF_STREAM);
        inputEos=true;
       }
      }
     }
     int outIdx=videoCodec.dequeueOutputBuffer(info,0);
     if(outIdx==MediaCodec.INFO_OUTPUT_FORMAT_CHANGED){
      progressed=true;
      MediaFormat outFmt=videoCodec.getOutputFormat();
      final int nw=outFmt.getInteger(MediaFormat.KEY_WIDTH,vt.width),nh=outFmt.getInteger(MediaFormat.KEY_HEIGHT,vt.height);
      boolean sizeChanged=false;
      synchronized(this){
       if(nw>0&&nh>0&&(nw!=videoWidth||nh!=videoHeight)){videoWidth=nw;videoHeight=nh;sizeChanged=true;}
      }
      if(sizeChanged){
       dispatch(token,new Runnable(){public void run(){
        OnVideoSizeChangedListener listener;
        synchronized(MediaPlayer.this){listener=videoSizeChanged;}
        if(listener!=null)listener.onVideoSizeChanged(MediaPlayer.this,nw,nh);
       }});
      }
     }else if(outIdx>=0){
      progressed=true;
      if((info.flags&MediaCodec.BUFFER_FLAG_END_OF_STREAM)!=0){
       videoCodec.releaseOutputBuffer(outIdx,false);
       outputEos=true;
       break;
      }
      if(info.presentationTimeUs+5000L<startPosUs&&sampleCursor<vt.samples.length){
       videoCodec.releaseOutputBuffer(outIdx,false);
       continue;
      }
      for(;;){
       synchronized(this){if(token!=generation||state!=State.STARTED)return;}
       long clockUs=currentClockUs(startPosUs,wallStartNs,hasAudio,audioDone[0],audioOutput,audioStartUs,rate);
       if(localRendered==0||info.presentationTimeUs-clockUs<=5000L)break;
       Thread.sleep(5);
      }
      synchronized(this){if(token!=generation||state!=State.STARTED)return;}
      long clockUs=currentClockUs(startPosUs,wallStartNs,hasAudio,audioDone[0],audioOutput,audioStartUs,rate);
      boolean render=(localRendered==0)||((info.presentationTimeUs-clockUs)>=-80000L);
      videoCodec.releaseOutputBuffer(outIdx,render);
      synchronized(this){
       if(token==generation){
        positionMs=Math.max(positionMs,(int)(info.presentationTimeUs/1000L));
        if(render){framesRendered++;}else{framesDropped++;}
       }
      }
      if(render){
       localRendered++;
       if(!renderingStarted){
        renderingStarted=true;
        dispatch(token,new Runnable(){public void run(){
         OnInfoListener listener;
         synchronized(MediaPlayer.this){listener=infoListener;}
         if(listener!=null)listener.onInfo(MediaPlayer.this,MEDIA_INFO_VIDEO_RENDERING_START,0);
        }});
       }
      }else{
       localDropped++;
      }
     }
     if(!progressed)Thread.sleep(5);
    }
    if(audioThread!=null){
     long waitDeadline=android.os.SystemClock.uptimeMillis()+Math.max(2000L,durationMs)+2000L;
     while(!audioDone[0]&&android.os.SystemClock.uptimeMillis()<waitDeadline){
      synchronized(this){if(token!=generation||state!=State.STARTED)return;}
      Thread.sleep(5);
     }
     if(audioFailure[0]!=null)throw audioFailure[0];
     if(!audioDone[0])throw new IllegalStateException("Audio drain timed out");
    }
    synchronized(this){if(token!=generation||state!=State.STARTED)return;positionMs=durationMs;state=State.COMPLETE;if(looping){start();return;}}
    post(token,false,0);
   }catch(Exception failure){
    synchronized(this){if(token!=generation||state==State.RELEASED||state!=State.STARTED)return;state=State.ERROR;}
    android.util.Log.w(TAG,"Video playback failed",failure);
    post(token,true,MEDIA_ERROR_UNKNOWN);
   }finally{
    if(videoCodec!=null)videoCodec.release();
    if(output!=null)output.release();
    synchronized(this){if(track==output)track=null;}
    if(audioThread!=null){try{audioThread.join(2000);}catch(InterruptedException e){Thread.currentThread().interrupt();}}
   }
  }
 }
 private static long currentClockUs(long startPosUs,long wallStartNs,boolean hasAudio,boolean audioDone,AudioTrack output,long audioStartUs,int audioRate){
  long wallUs=startPosUs+(System.nanoTime()-wallStartNs)/1000L;
  if(!hasAudio||audioDone||output==null||audioRate<=0)return wallUs;
  long headFrames=output.getPlaybackHeadPosition();
  if(headFrames>0)return audioStartUs+(headFrames*1000000L)/audioRate;
  return Math.min(wallUs,startPosUs+50000L);
 }
 private void dispatchLifecycle(final int lcToken,final Runnable callback){if(handler!=null)handler.post(new Runnable(){public void run(){synchronized(MediaPlayer.this){if(lcToken!=lifecycleGen||state==State.RELEASED)return;}callback.run();}});}
 private void dispatch(final int token,final Runnable callback){if(handler!=null)handler.post(new Runnable(){public void run(){synchronized(MediaPlayer.this){if(token!=generation||state==State.RELEASED)return;}callback.run();}});}
 private void post(final int token,final boolean failed,final int what){dispatch(token,new Runnable(){public void run(){OnErrorListener onError;OnCompletionListener onCompletion;synchronized(MediaPlayer.this){onError=error;onCompletion=completion;}if(failed&&onError!=null&&onError.onError(MediaPlayer.this,what,0))return;if(onCompletion!=null)onCompletion.onCompletion(MediaPlayer.this);}});}
 private void cancel(){generation++;if(track!=null){track.release();track=null;}}
 public synchronized void pause(){live();if(state==State.STARTED){cancel();state=State.PAUSED;}}
 public synchronized void stop(){live();if(state==State.IDLE||state==State.INITIALIZED)throw new IllegalStateException("MediaPlayer not prepared");cancel();offset=0;positionMs=0;state=State.STOPPED;}
 public synchronized void reset(){live();lifecycleGen++;cancel();source=null;pcm=null;audioFormat=null;videoTrack=null;displayHolder=null;surface=null;displayAttached=false;videoWidth=0;videoHeight=0;durationMs=0;offset=0;positionMs=0;framesRendered=0;framesDropped=0;state=State.IDLE;}
 public synchronized void release(){if(state==State.RELEASED)return;lifecycleGen++;cancel();source=null;pcm=null;audioFormat=null;videoTrack=null;displayHolder=null;surface=null;completion=null;error=null;prepared=null;seekComplete=null;infoListener=null;videoSizeChanged=null;state=State.RELEASED;}
 @Override protected void finalize(){release();}
 public synchronized void seekTo(int msec){
  live();if(state!=State.PREPARED&&state!=State.STARTED&&state!=State.PAUSED&&state!=State.COMPLETE)throw new IllegalStateException("MediaPlayer cannot seek in state "+state);
  int clamped=Math.max(0,Math.min(msec,durationMs));
  positionMs=clamped;
  if(pcm!=null&&rate>0&&channels>0){
   int frame=channels*2;long target=(long)clamped*rate/1000*frame;offset=(int)Math.min(target,pcm.length-pcm.length%frame);
  }else{
   offset=0;
  }
  if(state==State.STARTED){cancel();spawn();}else if(state==State.COMPLETE)state=State.PAUSED;
  dispatchLifecycle(lifecycleGen,new Runnable(){public void run(){OnSeekCompleteListener listener;synchronized(MediaPlayer.this){listener=seekComplete;}if(listener!=null)listener.onSeekComplete(MediaPlayer.this);}});
 }
 public void seekTo(long msec,int mode){if(mode<SEEK_PREVIOUS_SYNC||mode>SEEK_CLOSEST)throw new IllegalArgumentException("Illegal seek mode: "+mode);seekTo((int)Math.max(Integer.MIN_VALUE,Math.min(Integer.MAX_VALUE,msec)));}
 public synchronized MediaTimestamp getTimestamp(){
  live();
  if(pcm==null&&videoTrack==null)return null;
  return new MediaTimestamp(getCurrentPosition()*1000L,System.nanoTime(),state==State.STARTED?1.0f:0.0f);
 }
 public synchronized boolean isPlaying(){live();return state==State.STARTED;}
 public synchronized int getDuration(){live();return durationMs;}
 public synchronized int getCurrentPosition(){live();return positionMs;}
 public synchronized int getVideoWidth(){live();return videoWidth;}
 public synchronized int getVideoHeight(){live();return videoHeight;}
 public synchronized PersistableBundle getMetrics(){
  live();
  PersistableBundle b=new PersistableBundle();
  b.putLong(MetricsConstants.DURATION,getDuration());
  if(videoTrack!=null){
   b.putString(MetricsConstants.MIME_TYPE_VIDEO,videoTrack.mime);
   b.putInt(MetricsConstants.WIDTH,videoWidth);
   b.putInt(MetricsConstants.HEIGHT,videoHeight);
   b.putLong(MetricsConstants.FRAMES,framesRendered);
   b.putLong(MetricsConstants.FRAMES_DROPPED,framesDropped);
  }
  if(audioFormat!=null){
   String am=audioFormat.getString(MediaFormat.KEY_MIME);
   if(am!=null)b.putString(MetricsConstants.MIME_TYPE_AUDIO,am);
  }
  return b;
 }
 public synchronized void setPlaybackParams(PlaybackParams params){live();if(params==null)throw new IllegalArgumentException("params");playbackParams=params;}
 public synchronized PlaybackParams getPlaybackParams(){live();return playbackParams;}
 public synchronized void setSyncParams(SyncParams params){live();if(params==null)throw new IllegalArgumentException("params");syncParams=params;}
 public synchronized SyncParams getSyncParams(){live();return syncParams;}
 public void setVideoScalingMode(int mode){
  live();
  if(mode!=VIDEO_SCALING_MODE_SCALE_TO_FIT&&mode!=VIDEO_SCALING_MODE_SCALE_TO_FIT_WITH_CROPPING)throw new IllegalArgumentException("Scaling mode: "+mode);
 }
 public synchronized void setVolume(float left,float right){live();if(!Float.isFinite(left)||!Float.isFinite(right)||left!=right)throw new IllegalArgumentException("Equal finite channel gains required");volume=Math.max(0,Math.min(1,left));if(track!=null)track.setVolume(volume);}
 @Override
 public VolumeShaper createVolumeShaper(VolumeShaper.Configuration configuration) {
  live();
  return new VolumeShaper(configuration, new VolumeShaper.VolumeSink() {
   @Override public void onShaperVolumeChanged(float v) {
    if (state != State.RELEASED) setVolume(v, v);
   }
  });
 }
 @Override public synchronized boolean setPreferredDevice(AudioDeviceInfo device){live();preferredDevice=device;return true;}
 @Override public synchronized AudioDeviceInfo getPreferredDevice(){live();return preferredDevice;}
 @Override public synchronized AudioDeviceInfo getRoutedDevice(){live();return preferredDevice;}
 @Override public void addOnRoutingChangedListener(AudioRouting.OnRoutingChangedListener listener, Handler handler){}
 @Override public void removeOnRoutingChangedListener(AudioRouting.OnRoutingChangedListener listener){}
 public synchronized void setLooping(boolean value){live();looping=value;}
 public synchronized boolean isLooping(){live();return looping;}
 public synchronized void setAudioAttributes(AudioAttributes attributes){live();if(attributes==null)throw new IllegalArgumentException("attributes");}
 public synchronized void setAudioStreamType(int stream){live();}
 public synchronized int getAudioSessionId(){live();return sessionId;}
 public synchronized void setAudioSessionId(int id){live();if(state!=State.IDLE)throw new IllegalStateException("Audio session must be set while idle");if(id<=0)throw new IllegalArgumentException("Audio session id");sessionId=id;}
 public void attachAuxEffect(int effectId){live();}
 public void setAuxEffectSendLevel(float level){live();}
 public synchronized TrackInfo[] getTrackInfo() {
  live();
  java.util.ArrayList<TrackInfo> tracks=new java.util.ArrayList<TrackInfo>();
  if(videoTrack!=null)tracks.add(new TrackInfo(TrackInfo.MEDIA_TRACK_TYPE_VIDEO,videoTrack.format));
  if(pcm!=null)tracks.add(new TrackInfo(TrackInfo.MEDIA_TRACK_TYPE_AUDIO,audioFormat!=null?audioFormat:MediaFormat.createAudioFormat("audio/raw",rate,channels)));
  return tracks.toArray(new TrackInfo[tracks.size()]);
 }
 public void addTimedTextSource(String path, String mimeType) throws IOException { live(); }
 public void addTimedTextSource(Context context, Uri uri, String mimeType) throws IOException { live(); }
 public void addTimedTextSource(FileDescriptor fd, String mimeType) { live(); }
 public void addTimedTextSource(FileDescriptor fd, long offset, long length, String mime) { live(); }
 public synchronized int getSelectedTrack(int trackType) {
  live();
  int idx=0;
  if(videoTrack!=null){if(trackType==TrackInfo.MEDIA_TRACK_TYPE_VIDEO)return idx;idx++;}
  if(pcm!=null&&trackType==TrackInfo.MEDIA_TRACK_TYPE_AUDIO)return idx;
  return -1;
 }
 public void selectTrack(int index) { live(); }
 public void deselectTrack(int index) { live(); }
 /** Wake locks and screen-on requests have no host effect; accepted like a device without power management. */
 public synchronized void setWakeMode(Context context,int mode){live();}
 public synchronized void setScreenOnWhilePlaying(boolean value){live();}
 /** Attach a video output surface for synchronized A/V playback. */
 public synchronized void setDisplay(SurfaceHolder holder){live();displayHolder=holder;surface=holder!=null?holder.getSurface():null;displayAttached=holder!=null;}
 public synchronized void setSurface(Surface value){live();displayHolder=null;surface=value;displayAttached=value!=null;}
 public synchronized void setNextMediaPlayer(MediaPlayer next){live();if(next!=null)throw new UnsupportedOperationException("Gapless MediaPlayer chaining is not implemented");}
 public synchronized void setOnCompletionListener(OnCompletionListener value){completion=value;}
 public synchronized void setOnErrorListener(OnErrorListener value){error=value;}
 public synchronized void setOnPreparedListener(OnPreparedListener value){prepared=value;}
 public synchronized void setOnSeekCompleteListener(OnSeekCompleteListener value){seekComplete=value;}
 public synchronized void setOnInfoListener(OnInfoListener value){infoListener=value;}
 public void setOnBufferingUpdateListener(OnBufferingUpdateListener value){}
 public synchronized void setOnVideoSizeChangedListener(OnVideoSizeChangedListener value){videoSizeChanged=value;}
 public void setOnTimedTextListener(OnTimedTextListener listener){}
 public void setOnSubtitleDataListener(OnSubtitleDataListener listener, Handler handler){}
 public void setOnSubtitleDataListener(OnSubtitleDataListener listener){}
 public void clearOnSubtitleDataListener(){}
 public void setOnMediaTimeDiscontinuityListener(OnMediaTimeDiscontinuityListener listener, Handler handler){}
 public void setOnMediaTimeDiscontinuityListener(OnMediaTimeDiscontinuityListener listener){}
 public void clearOnMediaTimeDiscontinuityListener(){}
 public void setOnTimedMetaDataAvailableListener(OnTimedMetaDataAvailableListener listener){}
 public void setOnDrmConfigHelper(OnDrmConfigHelper listener){}
 public void setOnDrmInfoListener(OnDrmInfoListener listener){}
 public void setOnDrmInfoListener(OnDrmInfoListener listener, Handler handler){}
 public void setOnDrmPreparedListener(OnDrmPreparedListener listener){}
 public void setOnDrmPreparedListener(OnDrmPreparedListener listener, Handler handler){}
 public DrmInfo getDrmInfo(){live();return null;}
 public void prepareDrm(UUID uuid) throws UnsupportedSchemeException, ResourceBusyException,
         ProvisioningNetworkErrorException, ProvisioningServerErrorException {
  live();
  if (uuid == null) throw new IllegalArgumentException("uuid must not be null");
  throw new UnsupportedSchemeException("Unsupported DRM scheme: " + uuid);
 }
 public void releaseDrm() throws NoDrmSchemeException {
  live();
  throw new NoDrmSchemeException("No DRM scheme active");
 }
 public MediaDrm.KeyRequest getKeyRequest(byte[] keySetId, byte[] initData, String mimeType, int keyType,
         Map<String, String> optionalParameters) throws NoDrmSchemeException {
  live();
  throw new NoDrmSchemeException("No DRM scheme active");
 }
 public byte[] provideKeyResponse(byte[] keySetId, byte[] response)
         throws NoDrmSchemeException, DeniedByServerException {
  live();
  throw new NoDrmSchemeException("No DRM scheme active");
 }
 public void restoreKeys(byte[] keySetId) throws NoDrmSchemeException {
  live();
  throw new NoDrmSchemeException("No DRM scheme active");
 }
 public String getDrmPropertyString(String propertyName) throws NoDrmSchemeException {
  live();
  throw new NoDrmSchemeException("No DRM scheme active");
 }
 public void setDrmPropertyString(String propertyName, String value) throws NoDrmSchemeException {
  live();
  throw new NoDrmSchemeException("No DRM scheme active");
 }
}

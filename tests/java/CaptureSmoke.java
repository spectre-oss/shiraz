// SPDX-License-Identifier: GPL-3.0-only
import android.app.*;
import android.content.*;
import android.content.res.*;
import android.os.*;
import android.view.*;
import android.widget.*;
import android.media.*;
import shiraz.runtime.*;
import java.io.*;
import java.nio.*;
import java.util.*;
public final class CaptureSmoke {
 static void check(boolean value,String why){if(!value)throw new AssertionError(why);}
 static void checkIndicator(CapturePermissions policy,Activity owner){
  for(int[] size:new int[][]{{320,480},{561,320},{320,320},{320,32},{320,640}}){
   int width=size[0],height=size[1],top=height<192?0:64,center=top+13;
   android.graphics.Bitmap image=android.graphics.Bitmap.createBitmap(width,height,android.graphics.Bitmap.Config.ARGB_8888);
   policy.draw(new android.graphics.Canvas(image),width,height);
   int left=width,right=0;Set<Integer> edgeColors=new HashSet<>();
   for(int x=0;x<width;x++){
    if(image.getPixel(x,center)!=0){left=Math.min(left,x);right=x+1;}
    if(top>0)check(image.getPixel(x,16)==0,"indicator obscured toolbar");
   }
   // Count only glyph edges. The rounded corners have their own antialiasing.
   for(int x=left+14;x<right-14;x++)for(int y=top+2;y<top+24;y++){
    int pixel=image.getPixel(x,y);
    if(pixel!=0&&pixel!=0xff116b39&&pixel!=0xffffffff)edgeColors.add(pixel);
   }
   check(edgeColors.size()>16,"privacy indicator must have smooth antialiased letters");
   check(left>0&&Math.abs(width-left-right)<=1,"indicator centered after resize");
   check(!policy.pointer(MotionEvent.ACTION_DOWN,left-1,center,width,height,owner),"outside indicator");
   if(top>0)check(!policy.pointer(MotionEvent.ACTION_DOWN,width/2,16,width,height,owner),"toolbar hit");
   check(policy.pointer(MotionEvent.ACTION_DOWN,right-1,center,width,height,owner),"indicator action");
   check(policy.pointer(MotionEvent.ACTION_CANCEL,right-1,center,width,height,owner),"cancel indicator action");
   image.recycle();
  }
 }
 static final class Owner extends Activity {
  int calls;
  int[] results;
  String events="";
  void bind(Context c){attachBaseContext(c);}
  public int checkSelfPermission(String p){
   CapturePermissions policy=CapturePermissions.current();
   return policy!=null&&policy.granted(p)?0:-1;
  }
  @Override protected void onResume(){super.onResume();events+="R";}
  @Override protected void onPause(){events+="P";super.onPause();}
  @Override protected void onStop(){events+="S";super.onStop();}
  @Override public void onRequestPermissionsResult(int code,String[] names,int[] values){
   events+="G";calls++;results=values;
  }
 }
 static void permissionLifecycle(final Context context,CapturePermissions policy)throws Exception{
  Properties manifest=new Properties();
  manifest.setProperty("activity.count","1");manifest.setProperty("activity.0.name","sample.Scanner");
  try(ActivityLifecycle life=new ActivityLifecycle(new ActivityLifecycle.Factory(){
    public Activity create(){Owner owner=new Owner();owner.bind(context);return owner;}
   },new ActivityLifecycle.Cleanup(){public void detached(Activity a){}},
   new ActivityConfigurationPolicy(manifest,"sample.Scanner",27),27)){
   life.start();
   Owner scanner=(Owner)life.current();
   scanner.requestPermissions(new String[]{CapturePermissions.CAMERA},7);pump();
   check("RP".equals(scanner.events),"pause without a stop during camera dialog");
   check(find(pending(scanner).getWindow().getDecorView(),"Only this time").performClick(),"allow once");pump();
   check("RPGR".equals(scanner.events)&&scanner.results[0]==0,"permission result before first scanner resume");
   scanner.requestPermissions(new String[]{CapturePermissions.CAMERA},8);pump();
   check("RPGRG".equals(scanner.events),"already granted has no extra pause");
   policy.revoke(CapturePermissions.CAMERA);
   scanner.requestPermissions(new String[]{CapturePermissions.CAMERA,CapturePermissions.MICROPHONE},9);pump();
   find(pending(scanner).getWindow().getDecorView(),"Don't allow").performClick();pump();
   check("RPGRGP".equals(scanner.events),"stay paused for both prompts");
   pending(scanner).cancel();pump();
   check("RPGRGPGR".equals(scanner.events)&&scanner.results[0]==-1&&scanner.results[1]==-1,"one resume on cancel");
   scanner.requestPermissions(new String[]{CapturePermissions.CAMERA},10);pump();
   life.setVisible(false);
   pending(scanner).cancel();pump();
   check("RPGRGPGRPSG".equals(scanner.events),"hidden scanner cannot resume");
   life.setVisible(true);life.resumeFromBackStack();
   check("RPGRGPGRPSGR".equals(scanner.events),"visible scanner resumes once");
  }
 }
 static Button find(View v,String label){if(v instanceof Button&&label.contentEquals(((Button)v).getText()))return (Button)v;if(v instanceof ViewGroup)for(int i=0;i<((ViewGroup)v).getChildCount();i++){Button found=find(((ViewGroup)v).getChildAt(i),label);if(found!=null)return found;}return null;}
 static AlertDialog pending(Owner owner)throws Exception{java.lang.reflect.Field requests=Activity.class.getDeclaredField("permissionRequests");requests.setAccessible(true);java.lang.reflect.Field prompt=PermissionRequests.class.getDeclaredField("prompt");prompt.setAccessible(true);return (AlertDialog)prompt.get(requests.get(owner));}
 static void pump(){for(int i=0;i<3;i++)Looper.myLooper().shirazDispatchDue(100);}
 static void choose(Owner owner,CapturePermissions policy,String p,String label){final int[] calls={0};AlertDialog dialog=policy.prompt(owner,p,new Runnable(){public void run(){calls[0]++;}});check(!policy.granted(p),"grant requires consent");Button button=find(dialog.getWindow().getDecorView(),label);check(button!=null,"consent choice visible");button.performClick();check(calls[0]==1&&!dialog.isShowing(),"consent completes once");}
 private static void generatedCamera(){
  // Only run against the explicitly selected isolated PipeWire test pattern.
  if(!"1".equals(System.getenv("SHIRAZ_TEST_CAPTURE_CAMERA"))||
     !"generated-video".equals(System.getenv("SHIRAZ_PIPEWIRE_CAMERA_TARGET")))return;
  check(NativeCapture.cameraCount()>0,"discover generated PipeWire camera");
  long camera=NativeCapture.cameraOpen();
  try{
   int[] size=NativeCapture.cameraSize(camera);
   check(size[0]==640&&size[1]==480,"camera format negotiation");
   for(int i=0;i<2;i++){
    int[] frame=i==0?NativeCapture.cameraFrame(camera):NativeCapture.cameraSnapshot(camera);
    check(frame!=null&&frame[0]==size[0]&&frame[1]==size[1]&&frame.length==size[0]*size[1]+2,"camera frame size");
    boolean varied=false;
    for(int p=2;p<frame.length;p+=31){
     check((frame[p]>>>24)==255,"camera alpha");
     if(frame[p]!=frame[2])varied=true;
    }
    check(varied,"capture color bars");
   }
  }finally{NativeCapture.close(camera);}
  System.out.println("PIPEWIRE_CAMERA_OK");
 }
 public static void main(String[] args)throws Exception {
  Looper.prepareMainLooper();try{
   File data=new File(System.getProperty("shiraz.captureTestData"));data.mkdirs();Properties metadata=new Properties();metadata.setProperty("permission.count","2");metadata.setProperty("permission.0",CapturePermissions.CAMERA);metadata.setProperty("permission.1",CapturePermissions.MICROPHONE);
   CapturePermissions policy=new CapturePermissions(data,"Capture test",metadata);CapturePermissions.install(policy);
   Context context=new ContextWrapper(null){private final Resources.Theme theme=Resources.getSystem().newTheme();public Resources getResources(){return Resources.getSystem();}public Resources.Theme getTheme(){return theme;}public String getPackageName(){return "org.shiraz.capturetest";}};Owner owner=new Owner();owner.bind(context);
   Properties packageFacts=new Properties();packageFacts.setProperty("package","org.shiraz.capturetest");packageFacts.setProperty("activity.count","0");HostPackageManager packageManager=new HostPackageManager(packageFacts,context);
   check(new Intent("android.media.action.IMAGE_CAPTURE").resolveActivity(packageManager).getClassName().equals(HostCameraCapture.class.getName())&&new Intent("org.shiraz.unknown").resolveActivity(packageManager)==null,"camera intent resolution without an external Android registry");
   check(!policy.granted(CapturePermissions.CAMERA)&&!policy.granted(CapturePermissions.MICROPHONE),"default deny");
   try{NativeCapture.microphoneOpen(44100,1);throw new AssertionError("native consent bypass");}catch(SecurityException expected){}
   try{NativeCapture.cameraOpen();throw new AssertionError("native camera consent bypass");}catch(SecurityException expected){}
   permissionLifecycle(context,policy);
   CameraImageChecks.run(data,policy,metadata);
   owner.requestPermissions(new String[]{CapturePermissions.CAMERA},17);pump();AlertDialog before=pending(owner);check(before!=null&&before.isShowing()&&owner.calls==0,"request waits for visible consent");PermissionRequests requests=owner.shirazTakePermissionRequests();check(!before.isShowing(),"old consent detaches on recreation");Owner replacement=new Owner();replacement.bind(context);replacement.shirazRestorePermissionRequests(requests);owner.shirazSetDestroyed();pump();AlertDialog after=pending(replacement);check(after!=null&&after!=before&&after.isShowing(),"unanswered capture prompt recreated");find(after.getWindow().getDecorView(),"Don't allow").performClick();pump();check(owner.calls==0&&replacement.calls==1&&replacement.results[0]==-1,"only replacement receives denial");owner=replacement;
   choose(owner,policy,CapturePermissions.MICROPHONE,"Don't allow");check(!policy.granted(CapturePermissions.MICROPHONE)&&policy.wasDenied(CapturePermissions.MICROPHONE),"deny tracked");
   AlertDialog privacy=policy.showPrivacy(owner);
   Button allow=find(privacy.getWindow().getDecorView(),"Allow microphone access");
   check(allow!=null&&allow.isEnabled()&&allow.performClick(),"privacy can request a previously denied permission");
   check(!policy.granted(CapturePermissions.MICROPHONE),"privacy still requires consent");
   java.lang.reflect.Method top=DialogOverlay.class.getDeclaredMethod("top");top.setAccessible(true);
   Object entry=top.invoke(null);
   java.lang.reflect.Field window=entry.getClass().getDeclaredField("dialog");window.setAccessible(true);
   AlertDialog consent=(AlertDialog)window.get(entry);
   find(consent.getWindow().getDecorView(),"Only this time").performClick();
   check(policy.granted(CapturePermissions.MICROPHONE),"allow once from privacy");
   find(privacy.getWindow().getDecorView(),"Revoke microphone access").performClick();
   check(!policy.granted(CapturePermissions.MICROPHONE),"revoke from privacy");
   choose(owner,policy,CapturePermissions.MICROPHONE,"Only this time");
   privacy.onWindowFocusChanged(true);
   check(find(privacy.getWindow().getDecorView(),"Revoke microphone access")!=null,"refresh restored grant");
   policy.setForeground(false);policy.setForeground(true);privacy.onWindowFocusChanged(true);
   check(find(privacy.getWindow().getDecorView(),"Allow microphone access")!=null,"refresh expired grant");
   privacy.dismiss();
   choose(owner,policy,CapturePermissions.MICROPHONE,"Only this time");check(policy.granted(CapturePermissions.MICROPHONE),"one-time grant");
   AudioRecord recorder=new AudioRecord(1,44100,16,2,8192);recorder.startRecording();check(recorder.getRecordingState()==3&&policy.activeSummary().contains("Microphone"),"capture indicator");byte[] pcm=new byte[2048];
   checkIndicator(policy,owner);
   check(recorder.read(pcm,0,0)==0&&recorder.read(pcm,0,1)==0&&recorder.getRecordingState()==3,"partial frame keeps recording");
   check(recorder.read(pcm,0,pcm.length)==pcm.length,"PCM read");
   if("1".equals(System.getenv("SHIRAZ_TEST_CAPTURE_SIGNAL"))){long energy=0;for(int i=0;i<pcm.length;i+=2){long sample=(short)((pcm[i]&255)|(pcm[i+1]<<8));energy+=sample*sample;}check(energy/(pcm.length/2)>1000000,"microphone source signal survives capture");}
   java.util.Arrays.fill(pcm,(byte)42);
   policy.setForeground(false);
   check(recorder.getRecordingState()==AudioRecord.RECORDSTATE_STOPPED&&policy.activeSummary().isEmpty(),"focus loss closes microphone");
   long began=System.nanoTime();
   check(recorder.read(pcm,0,pcm.length)==0,"interrupted read lets encoder finish");
   check(System.nanoTime()-began>=5_000_000L,"interrupted reader spins");
   for(byte value:pcm)check(value==42,"background read returned audio");
   policy.setForeground(true);
   check(!policy.granted(CapturePermissions.MICROPHONE)&&recorder.read(pcm,0,pcm.length)==0,"focus gain cannot restart microphone");
   recorder.stop();
   check(recorder.read(pcm,0,pcm.length)==AudioRecord.ERROR_INVALID_OPERATION,"app stop ends interrupted reads");
   choose(owner,policy,CapturePermissions.MICROPHONE,"Only this time");
   recorder.startRecording();
   check(recorder.read(pcm,0,pcm.length)==pcm.length,"new grant restarts capture");
   policy.revoke(CapturePermissions.MICROPHONE);check(recorder.getRecordingState()==1&&policy.activeSummary().isEmpty()&&recorder.read(pcm,0,pcm.length)==-3,"revocation closes capture");recorder.release();
   choose(owner,policy,CapturePermissions.MICROPHONE,"Only this time");policy.setForeground(false);policy.setForeground(true);check(!policy.granted(CapturePermissions.MICROPHONE),"one-time expires in background");
   choose(owner,policy,CapturePermissions.CAMERA,"While using app");CapturePermissions reloaded=new CapturePermissions(data,"Capture test",metadata);check(reloaded.granted(CapturePermissions.CAMERA),"durable app grant");reloaded.setForeground(false);check(!reloaded.granted(CapturePermissions.CAMERA),"background never granted");
   generatedCamera();
   Properties none=new Properties();CapturePermissions undeclared=new CapturePermissions(new File(data,"undeclared"),"other",none);check(!undeclared.canRequest(CapturePermissions.CAMERA),"undeclared cannot prompt");
   String audit=new String(java.nio.file.Files.readAllBytes(new File(data,"privacy/access-history.log").toPath()),java.nio.charset.StandardCharsets.UTF_8);check(audit.contains("capture-start")&&audit.contains("capture-stop")&&audit.contains("decision:")&&audit.contains("one-time-expired")&&policy.history().contains("Capture started"),"durable metadata history and readable UI");
   MediaFormat format=MediaFormat.createAudioFormat("audio/mp4a-latm",44100,1);format.setInteger("bitrate",32000);MediaCodec codec=MediaCodec.createEncoderByType("audio/mp4a-latm");codec.configure(format,null,null,1);codec.start();MediaCodec.BufferInfo info=new MediaCodec.BufferInfo();check(codec.dequeueOutputBuffer(info,0)==-2,"AAC output format");
   File recording=new File(data,"encoded-test.m4a");MediaMuxer muxer=new MediaMuxer(recording.getAbsolutePath(),0);muxer.addTrack(codec.getOutputFormat());muxer.start();int packets=0;
   for(int i=0;i<8;i++){check(codec.dequeueInputBuffer(0)==0,"AAC input buffer");codec.getInputBuffer(0).put(new byte[2048]);codec.queueInputBuffer(0,0,2048,i*1024L*1000000/44100,i==7?4:0);while(codec.dequeueOutputBuffer(info,0)>=0){if(info.size>0){muxer.writeSampleData(0,codec.getOutputBuffer(0),info);packets++;}codec.releaseOutputBuffer(0,false);}}
   muxer.stop();muxer.release();codec.release();byte[] encoded=java.nio.file.Files.readAllBytes(recording.toPath());String boxes=new String(encoded,java.nio.charset.StandardCharsets.ISO_8859_1);check(packets==8&&boxes.contains("ftypM4A ")&&boxes.contains("moov")&&boxes.contains("mp4a")&&boxes.contains("esds")&&encoded.length>500,"AAC MPEG-4 recording");
   MediaMetadataRetriever metadataReader=new MediaMetadataRetriever();metadataReader.setDataSource(recording.getAbsolutePath());check("185".equals(metadataReader.extractMetadata(9))&&"yes".equals(metadataReader.extractMetadata(16))&&metadataReader.getFrameAtTime()==null,"recorded AAC duration and audio metadata");metadataReader.release();
   try(FileInputStream recordingInput=new FileInputStream(recording)){recordingInput.getChannel().position(5);metadataReader.setDataSource(recordingInput.getFD(),0,recording.length());check(recordingInput.getChannel().position()==5&&"185".equals(metadataReader.extractMetadata(9)),"descriptor metadata preserves position and caller ownership");}metadataReader.release();
   System.out.println("CAPTURE_CONSENT_AUDIT_CODEC_OK");
  }finally{CapturePermissions.install(null);DialogOverlay.clear();Looper.shirazShutdownMain();}
 }
}

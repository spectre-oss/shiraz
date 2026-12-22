// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime;

import android.app.*;
import android.content.*;
import android.os.*;
import android.graphics.*;
import android.widget.Button;
import java.io.*;
import java.nio.charset.StandardCharsets;
import java.util.*;

/** Per-loaded-app camera/microphone policy and metadata-only access history. */
public final class CapturePermissions {
 public static final String CAMERA="android.permission.CAMERA", MICROPHONE="android.permission.RECORD_AUDIO";
 private static volatile CapturePermissions current;
 private String appName;
 private final Set<String> declared=new HashSet<String>(),once=new HashSet<String>();
 private final Properties decisions=new Properties();
 private final File state,history;
 private boolean foreground=true;
 // A selected image lives only through the current camera use. It never
 // grants the physical camera or contributes bytes to a persistent profile.
 private int[] selectedImage;
 synchronized int[] cameraImage(){return canRequest(CAMERA)?selectedImage:null;}
 synchronized void selectImage(int[] frame){
  if(!canRequest(CAMERA)||frame==null||frame.length!=640*480+2||frame[0]!=640||frame[1]!=480)
   throw new IllegalStateException("Camera image unavailable");
  once.remove(CAMERA);
  if(decisions.remove(CAMERA)!=null)save();
  selectedImage=frame;
  event(CAMERA,"image-selected");
  android.app.AppOpsManager.shirazPermissionChanged(CAMERA);
 }
 private synchronized void authorizeDevice(String permission){
  require(permission);
  if(CAMERA.equals(permission)&&selectedImage!=null)
   throw new SecurityException("Selected image does not grant camera access");
 }
 private long nextLease=1,revision;
 private final Map<Long,Lease> active=new LinkedHashMap<Long,Lease>();
 private static final class Lease {final String permission;final Runnable stop;Lease(String p,Runnable s){permission=p;stop=s;}}
 public CapturePermissions(File data,String name,Properties metadata){
  appName=name;File directory=new File(data,"privacy");if(!directory.isDirectory()&&!directory.mkdirs())throw new IllegalStateException("Cannot create app privacy directory");
  directory.setReadable(false,false);directory.setWritable(false,false);directory.setExecutable(false,false);directory.setReadable(true,true);directory.setWritable(true,true);directory.setExecutable(true,true);
  state=new File(directory,"permissions.properties");history=new File(directory,"access-history.log");
  int count=Integer.parseInt(metadata.getProperty("permission.count","0"));if(count<0||count>1024)throw new IllegalArgumentException("Permission count");
  for(int i=0;i<count;i++)declared.add(metadata.getProperty("permission."+i,""));
  if(state.isFile()){if(state.length()>16384)throw new IllegalStateException("Permission state exceeds limit");try(InputStream in=new FileInputStream(state)){decisions.load(in);}catch(IOException e){throw new IllegalStateException("Cannot load app permissions",e);}}
 }
 public static synchronized void install(CapturePermissions value){if(current!=null&&current!=value)current.setForeground(false);current=value;}
 public static CapturePermissions current(){return current;}
 public synchronized void setAppName(CharSequence value){if(value!=null&&value.length()>0)appName=value.toString().substring(0,Math.min(256,value.length()));}
 public static void authorize(String permission){CapturePermissions policy=current;if(policy==null)throw new SecurityException("Capture consent is unavailable");policy.authorizeDevice(permission);}
 public static boolean supports(String p){return CAMERA.equals(p)||MICROPHONE.equals(p);}
 private static String label(String p){return "wifi".equals(p)?"Wi-Fi":CAMERA.equals(p)?"Camera":"Microphone";}
 public synchronized boolean canRequest(String p){return supports(p)&&declared.contains(p)&&foreground;}
 private long checkedCameraUntil;
 private boolean cameraReady;
 private static final boolean HOST_CAMERA_CHANNEL=System.getenv("SHIRAZ_CAMERA_FD")!=null;
 private int cameraStatus(boolean approve){
  int result;
  try{result=NativeCapture.cameraCount(approve);}
  catch(LinkageError|RuntimeException unavailable){result=0;}
  synchronized(this){
   cameraReady=result==1;
   checkedCameraUntil=SystemClock.uptimeMillis()+2000;
  }
  return result;
 }
 public synchronized boolean granted(String p){
  if(!canRequest(p))return false;
  boolean webcam=CAMERA.equals(p);
  if(webcam&&selectedImage!=null)return true;
  if(!once.contains(p)&&!"foreground".equals(decisions.getProperty(p)))return false;
  if(!webcam||!HOST_CAMERA_CHANNEL)return true;
  // A stored Android grant cannot manufacture hardware or authorize a new
  // host process. Don't probe repeatedly while a camera is streaming.
  for(Lease lease:active.values())if(CAMERA.equals(lease.permission))return true;
  if(SystemClock.uptimeMillis()>=checkedCameraUntil)cameraStatus(false);
  return cameraReady;
 }
 public synchronized boolean wasDenied(String p){return "denied".equals(decisions.getProperty(p));}
 private void save(){File temporary=new File(state.getParentFile(),"permissions.tmp");try(OutputStream out=new FileOutputStream(temporary)){decisions.store(out,"Shiraz per-app capture consent");}catch(IOException e){throw new IllegalStateException("Cannot save app permissions",e);}if(!temporary.renameTo(state))throw new IllegalStateException("Cannot replace app permissions");state.setReadable(false,false);state.setWritable(false,false);state.setReadable(true,true);state.setWritable(true,true);}
 public void wifiAccess(String action){
  if(!action.matches("(?:service:requested|(?:isWifiEnabled|getWifiState):(?:requested|enabled|disabled|unavailable)|(?:getConnectionInfo|getSSID):redacted|getIpAddress:unavailable)"))throw new IllegalArgumentException("Wi-Fi audit action");
  android.os.StrictMode.ThreadPolicy old=android.os.StrictMode.allowThreadDiskWrites();try{event("wifi",action);}finally{android.os.StrictMode.setThreadPolicy(old);}
 }
 private synchronized void event(String permission,String action){
  try{if(history.length()>512*1024){File previous=new File(history.getParentFile(),"access-history.previous.log");if(previous.exists()&&!previous.delete())throw new IOException("history rotation");if(!history.renameTo(previous))throw new IOException("history rotation");}
   try(Writer out=new OutputStreamWriter(new FileOutputStream(history,true),StandardCharsets.UTF_8)){out.write(System.currentTimeMillis()+"\t"+label(permission)+"\t"+action+"\n");}
   history.setReadable(false,false);history.setWritable(false,false);history.setReadable(true,true);history.setWritable(true,true);revision++;
  }catch(IOException e){throw new IllegalStateException("Cannot track capture access",e);}
 }
 private synchronized void decide(String p,String choice){
  if(!canRequest(p))throw new SecurityException("Capture permission is undeclared or app is in background");
  if(!"once".equals(choice)&&!"foreground".equals(choice)&&!"denied".equals(choice))throw new IllegalArgumentException("permission choice");
  if(CAMERA.equals(p))selectedImage=null;
  once.remove(p);if("once".equals(choice)){once.add(p);decisions.remove(p);}else decisions.setProperty(p,choice);
  save();event(p,"decision:"+choice);android.app.AppOpsManager.shirazPermissionChanged(p);
 }
 public void revoke(String p){if(!supports(p))throw new IllegalArgumentException("permission");synchronized(this){if(CAMERA.equals(p))selectedImage=null;once.remove(p);decisions.setProperty(p,"denied");save();}stop(p);event(p,"revoked");android.app.AppOpsManager.shirazPermissionChanged(p);}
 public synchronized void require(String p){if(!granted(p)){event(p,"access-denied");throw new SecurityException(label(p)+" permission has not been granted for foreground use");}}
 public synchronized long begin(String p,Runnable stop){require(p);if(active.size()>=16)throw new IllegalStateException("Capture device limit");long id=nextLease++;event(p,"capture-start");active.put(id,new Lease(p,stop));return id;}
 public synchronized void end(long id){
  Lease lease=active.remove(id);
  if(lease==null)return;
  event(lease.permission,"capture-stop");
  if(CAMERA.equals(lease.permission)&&selectedImage!=null){
   for(Lease other:active.values())if(CAMERA.equals(other.permission))return;
   selectedImage=null;
   android.app.AppOpsManager.shirazPermissionChanged(CAMERA);
  }
 }
 // Deliver device errors to the window even when an APK catches the error
 // and leaves its own recording timer or viewfinder on screen.
 private String deviceNotice;
 private long noticeAfter;
 private synchronized void notice(String message){
  if(!foreground||SystemClock.uptimeMillis()<noticeAfter)return;
  noticeAfter=SystemClock.uptimeMillis()+3500;
  deviceNotice=message;
  System.err.println("Shiraz: "+message);
  revision++;
 }
 synchronized String takeDeviceNotice(){
  String message=deviceNotice;
  deviceNotice=null;
  return message;
 }
 public void failure(String p){
  event(p,"device-unavailable");
  if(MICROPHONE.equals(p))notice("No microphone input. Select a working input in your desktop sound settings and try again.");
  if(CAMERA.equals(p))notice("No camera frames. Check your webcam and desktop camera permissions, then try again.");
 }
 public void microphoneSilent(){
  notice("Microphone is silent. Check the selected input and mute switch in your desktop sound settings.");
 }
 void cameraDark(){
  notice("Camera frames are black. Check the camera cover and your desktop video source.");
 }
 private void stop(String permission){List<Map.Entry<Long,Lease>> leases;synchronized(this){leases=new ArrayList<Map.Entry<Long,Lease>>(active.entrySet());}for(Map.Entry<Long,Lease> e:leases)if(permission==null||permission.equals(e.getValue().permission)){try{e.getValue().stop.run();}finally{end(e.getKey());}}}
 public void setForeground(boolean value){synchronized(this){foreground=value;if(!value){selectedImage=null;for(String p:once)event(p,"one-time-expired");once.clear();}revision++;}if(!value)stop(null);android.app.AppOpsManager.shirazPermissionChanged(null);}
 public synchronized long revision(){return revision;}
 public synchronized String activeSummary(){boolean camera=false,mic=false;for(Lease lease:active.values()){camera|=CAMERA.equals(lease.permission);mic|=MICROPHONE.equals(lease.permission);}if(camera&&selectedImage!=null)return mic?"Image + microphone in use":"Selected image in use";return camera&&mic?"Camera + microphone in use":camera?"Camera in use":mic?"Microphone in use":"";}
 public synchronized String history(){
  ArrayDeque<String> lines=new ArrayDeque<String>();try{if(history.isFile())try(BufferedReader in=new BufferedReader(new InputStreamReader(new FileInputStream(history),StandardCharsets.UTF_8))){String line;while((line=in.readLine())!=null){if(lines.size()==12)lines.removeFirst();lines.addLast(line);}}}catch(IOException e){return "History unavailable";}
  StringBuilder out=new StringBuilder();for(String line:lines){String[] parts=line.split("\t");if(parts.length==3){try{out.append(new java.text.SimpleDateFormat("HH:mm:ss",Locale.ROOT).format(new Date(Long.parseLong(parts[0])))).append("  ").append(parts[1]).append("  ").append(eventLabel(parts[2])).append('\n');}catch(NumberFormatException ignored){}}}return out.length()==0?"No capture access yet.":out.toString();
 }
 private static String eventLabel(String event){if("image-selected".equals(event))return "Shared one image as camera input";if("service:requested".equals(event))return "Wi-Fi service requested";if("getSSID:redacted".equals(event))return "Network name requested (redacted)";if("getConnectionInfo:redacted".equals(event))return "Connection information requested (redacted)";if(event.startsWith("isWifiEnabled:")||event.startsWith("getWifiState:")){String result=event.substring(event.indexOf(':')+1);return "requested".equals(result)?"Wi-Fi status requested":"Wi-Fi status: "+result;}if("prompt".equals(event))return "Permission requested";if("decision:foreground".equals(event))return "Allowed while using app";if("decision:once".equals(event))return "Allowed once";if("decision:denied".equals(event))return "Denied";if("capture-start".equals(event))return "Capture started";if("capture-stop".equals(event))return "Capture stopped";if("revoked".equals(event))return "Access revoked";if("one-time-expired".equals(event))return "Permission expired";if("device-unavailable".equals(event))return "Device unavailable";if("access-denied".equals(event))return "Access denied";return "Permission event";}
 public AlertDialog prompt(final Activity owner,final String p,final Runnable completed){
  synchronized(this){if(!canRequest(p))throw new SecurityException("Capture permission unavailable");event(p,"prompt");}
  final boolean[] answered={false};
  final boolean desktopCamera=CAMERA.equals(p)&&(HOST_CAMERA_CHANNEL||System.getenv("SHIRAZ_APPDIR")!=null);
  final boolean canPick=desktopCamera&&DesktopFilePicker.available();
  final String question="Allow "+appName+" to use your "+label(p).toLowerCase(Locale.ROOT)+"?";
  final String notice="Only while this window is in use.\n\nPermission decisions and access times appear in Privacy. Captured audio and images are never added to that history.";
  final String[] choices={"foreground","once","denied"};final String[] labels={"While using app","Only this time","Don't allow"};
  final AlertDialog dialog=new AlertDialog(owner){
   private android.view.View card;
   private android.widget.TextView title,explanation;
   private final Button[] actions=new Button[3];
   private boolean missing,busy;
   private int[] pendingImage;
   private String pendingChoice;
   @Override protected void onStart(){
    super.onStart();
    if(desktopCamera)checkCamera(null);
   }
   @Override protected void onStop(){pendingImage=null;pendingChoice=null;super.onStop();}
   @Override public void onWindowFocusChanged(boolean focused){
    super.onWindowFocusChanged(focused);
    if(focused)completeCamera();
   }
   // The host's portal or chooser can temporarily take window focus. Never
   // start a foreground grant until the decision and the focus both return.
   private void completeCamera(){
    if(answered[0]||!isShowing()||!canRequest(CAMERA))return;
    if(pendingImage!=null)selectImage(pendingImage);
    else if(pendingChoice!=null)decide(CAMERA,pendingChoice);
    else return;
    pendingImage=null;pendingChoice=null;answered[0]=true;
    dismiss();completed.run();
   }
   private void busy(boolean value){
    busy=value;
    actions[0].setEnabled(!value);
    actions[1].setEnabled(!value);
   }
   private void checkCamera(final String choice){
    busy(true);
    final Handler main=new Handler(Looper.getMainLooper());
    Thread check=new Thread(new Runnable(){public void run(){
     final int status=cameraStatus(choice!=null);
     main.post(new Runnable(){public void run(){
      if(answered[0]||!isShowing())return;
      if(choice!=null&&status==1){
       pendingChoice=choice;
       completeCamera();
       return;
      }
      missing=status==0;
      title.setText(missing?(choice==null?"No camera available":"Camera access unavailable"):question);
      if(!missing)explanation.setText(notice);
      else if(!canPick)explanation.setText("Connect a webcam and check your desktop camera permissions, then check again.");
      else if(choice==null)explanation.setText("Connect a webcam and check again, or choose one image for "+appName
        +". Only that image will be shared. Your other files stay private.");
      else explanation.setText("The desktop did not grant camera access. Restart the app to request it again, "
        +"or choose one image to share with "+appName+".");
      actions[0].setText(missing?"Choose an image":labels[0]);
      actions[0].setVisibility(!missing||canPick?android.view.View.VISIBLE:android.view.View.GONE);
      actions[1].setText(missing?"Check again":labels[1]);
      actions[1].setVisibility(missing&&choice!=null&&canPick?android.view.View.GONE:android.view.View.VISIBLE);
      actions[2].setText(missing?"Cancel":labels[2]);
      busy(false);
     }});
    }},"Shiraz camera discovery");
    check.setDaemon(true);check.start();
   }
   private void chooseImage(){
    busy(true);
    DesktopFilePicker.chooseImage(owner,new DesktopFilePicker.CameraSelection(){
     public void selected(int[] image,boolean failed){
      if(answered[0]||!isShowing())return;
      if(image==null){
       busy(false);
       if(failed)explanation.setText("Could not load the image. Choose a PNG, JPEG or WebP file up to 16 MB and 16 megapixels.");
       return;
      }
      pendingImage=image;
      completeCamera();
     }
    });
   }
   private void choose(String choice){
    if(answered[0]||busy&&!"denied".equals(choice))return;
    if(missing&&"foreground".equals(choice)){chooseImage();return;}
    if(missing&&"once".equals(choice)){checkCamera(null);return;}
    if(desktopCamera&&!"denied".equals(choice)){checkCamera(choice);return;}
    answered[0]=true;
    if(canRequest(p))decide(p,choice);
    dismiss();completed.run();
   }
   @Override public boolean shirazAnimateEntrance(){return true;}
   protected void onCreate(Bundle state){super.onCreate(state);((android.view.ViewGroup)card.getParent()).removeView(card);setContentView(card,new android.view.ViewGroup.LayoutParams(-2,-2));getWindow().setBackgroundDrawable(new android.graphics.drawable.ColorDrawable(Color.TRANSPARENT));getWindow().setDimAmount(.32f);}
   protected android.view.View createBody(){
    android.widget.LinearLayout body=new android.widget.LinearLayout(owner);body.setOrientation(1);body.setPadding(dp(24),dp(24),dp(24),dp(16));
    android.view.View icon=new android.view.View(owner){protected void onDraw(Canvas canvas){int save=canvas.save();try{canvas.scale(getWidth()/48f,getHeight()/48f);Paint paint=new Paint(Paint.ANTI_ALIAS_FLAG);paint.setColor(0xff344b3f);canvas.drawCircle(24,24,24,paint);paint.setColor(0xffc1e9d2);paint.setStyle(Paint.Style.STROKE);paint.setStrokeWidth(1.8f);
      if(CAMERA.equals(p)){canvas.drawRoundRect(new RectF(12,17,36,33),3,3,paint);canvas.drawCircle(24,25,5,paint);canvas.drawLine(19,17,21,13,paint);canvas.drawLine(21,13,27,13,paint);canvas.drawLine(27,13,29,17,paint);}
      else{canvas.drawRoundRect(new RectF(20,12,28,27),4,4,paint);Path cradle=new Path();cradle.moveTo(16,22);cradle.lineTo(16,25);cradle.cubicTo(16,36,32,36,32,25);cradle.lineTo(32,22);canvas.drawPath(cradle,paint);canvas.drawLine(24,33,24,37,paint);canvas.drawLine(20,37,28,37,paint);}
     }finally{canvas.restoreToCount(save);}}};icon.setContentDescription(label(p));android.widget.LinearLayout.LayoutParams iconParams=new android.widget.LinearLayout.LayoutParams(dp(48),dp(48));iconParams.gravity=android.view.Gravity.CENTER_HORIZONTAL;body.addView(icon,iconParams);
    body.addView(consentText(owner,"Shiraz permissions",12,0xffbdc9c0,16,0),new android.widget.LinearLayout.LayoutParams(-1,-2));
    title=consentText(owner,question,22,0xffe5ede5,8,0);
    body.addView(title,new android.widget.LinearLayout.LayoutParams(-1,-2));
    explanation=consentText(owner,notice,14,0xffbdc9c0,16,20);
    explanation.setGravity(android.view.Gravity.START);
    explanation.setLineSpacing(dp(3),1);
    body.addView(explanation,new android.widget.LinearLayout.LayoutParams(-1,-2));
    for(int i=0;i<choices.length;i++){final String choice=choices[i];android.widget.Button button=new android.widget.Button(owner);actions[i]=button;button.setText(labels[i]);button.setAllCaps(false);button.setTextSize(14);button.setTypeface(Typeface.create("sans-serif-medium",Typeface.NORMAL));button.setTextColor(i==0?0xff173b2a:0xffc1e9d2);button.setGravity(android.view.Gravity.CENTER);button.setPadding(dp(16),0,dp(16),0);button.setMinimumHeight(dp(48));
     android.graphics.drawable.GradientDrawable shape=consentShape(dp(24),i==0?0xffc1e9d2:Color.TRANSPARENT);if(i==1)shape.setStroke(dp(1),0xff63776a);android.graphics.drawable.GradientDrawable mask=consentShape(dp(24),Color.WHITE);button.setBackground(new android.graphics.drawable.RippleDrawable(android.content.res.ColorStateList.valueOf(i==0?0x24173b2a:0x24c1e9d2),shape,mask));
     android.widget.LinearLayout.LayoutParams params=new android.widget.LinearLayout.LayoutParams(-1,dp(48));params.topMargin=i==0?0:dp(8);body.addView(button,params);button.setOnClickListener(new android.view.View.OnClickListener(){public void onClick(android.view.View view){choose(choice);}});
    }
    android.widget.ScrollView scroll=new android.widget.ScrollView(owner){protected void onMeasure(int widthSpec,int heightSpec){int cap=Math.max(1,getResources().getDisplayMetrics().heightPixels-dp(48));int size=android.view.View.MeasureSpec.getMode(heightSpec)==android.view.View.MeasureSpec.UNSPECIFIED?cap:Math.min(cap,android.view.View.MeasureSpec.getSize(heightSpec));int width=Math.min(dp(400),Math.max(1,getResources().getDisplayMetrics().widthPixels-dp(48)));if(android.view.View.MeasureSpec.getMode(widthSpec)!=android.view.View.MeasureSpec.UNSPECIFIED)width=Math.min(width,android.view.View.MeasureSpec.getSize(widthSpec));super.onMeasure(android.view.View.MeasureSpec.makeMeasureSpec(width,android.view.View.MeasureSpec.EXACTLY),android.view.View.MeasureSpec.makeMeasureSpec(size,android.view.View.MeasureSpec.AT_MOST));}};
    scroll.setBackground(consentShape(dp(28),0xff202a24));scroll.setClipToOutline(true);scroll.addView(body,new android.widget.FrameLayout.LayoutParams(-1,-2));card=scroll;return card;
   }
  };
  dialog.setOnCancelListener(new DialogInterface.OnCancelListener(){public void onCancel(DialogInterface d){if(!answered[0]){answered[0]=true;if(canRequest(p))decide(p,"denied");completed.run();}}});dialog.setCanceledOnTouchOutside(false);dialog.show();return dialog;
 }
 public AlertDialog showPrivacy(final Activity owner){
  AlertDialog dialog=new AlertDialog(owner){
   private android.widget.TextView recent;
   private final Map<String,Button> controls=new LinkedHashMap<>();
   private long shownRevision=-1;
   protected void onCreate(Bundle state){super.onCreate(state);styleDialog(this);}
   @Override public void onWindowFocusChanged(boolean focused){
    super.onWindowFocusChanged(focused);
    // A one-time grant expires if the host deactivates the window.
    if(focused&&recent!=null)refresh();
   }
   private void refresh(){
    long currentRevision=CapturePermissions.this.revision();
    if(currentRevision==shownRevision)return;
    shownRevision=currentRevision;
    for(Map.Entry<String,Button> entry:controls.entrySet()){
     String permission=entry.getKey();
     Button button=entry.getValue();
     button.setText((granted(permission)?"Revoke ":"Allow ")+label(permission).toLowerCase(Locale.ROOT)+" access");
     button.setEnabled(canRequest(permission));
     button.setAlpha(button.isEnabled()?1f:.4f);
    }
    String summary=activeSummary();
    setMessage(summary.isEmpty()?"Camera and microphone are idle.":summary);
    recent.setText("Recent access\n"+history());
   }
   protected android.view.View createBody(){
    android.widget.LinearLayout body=new android.widget.LinearLayout(owner);
    body.setOrientation(android.widget.LinearLayout.VERTICAL);
    recent=new android.widget.TextView(owner);
    recent.setPadding(0,dp(12),0,0);
    for(final String permission:new String[]{CAMERA,MICROPHONE}){
     if(!declared.contains(permission))continue;
     Button button=new Button(owner);
     button.setAllCaps(false);
     controls.put(permission,button);
     android.widget.LinearLayout.LayoutParams params=new android.widget.LinearLayout.LayoutParams(-1,dp(48));
     params.topMargin=dp(6);
     body.addView(button,params);
     button.setOnClickListener(new android.view.View.OnClickListener(){
      public void onClick(android.view.View v){
       if(!canRequest(permission))return;
       if(granted(permission)){revoke(permission);refresh();return;}
       prompt(owner,permission,new Runnable(){public void run(){refresh();}});
      }
     });
    }
    refresh();
    body.addView(recent,new android.widget.LinearLayout.LayoutParams(-1,-2));
    android.widget.TextView storage=new android.widget.TextView(owner);
    storage.setPadding(0,dp(12),0,0);
    storage.setText("App data\n"+state.getParentFile().getParentFile().getAbsolutePath());
    body.addView(storage,new android.widget.LinearLayout.LayoutParams(-1,-2));
    android.widget.ScrollView scroll=new android.widget.ScrollView(owner){
     protected void onMeasure(int widthSpec,int heightSpec){
      int cap=Math.max(dp(54),getResources().getDisplayMetrics().heightPixels-dp(210));
      if(MeasureSpec.getMode(heightSpec)!=MeasureSpec.UNSPECIFIED)cap=Math.min(cap,MeasureSpec.getSize(heightSpec));
      super.onMeasure(widthSpec,MeasureSpec.makeMeasureSpec(cap,MeasureSpec.AT_MOST));
     }
    };
    scroll.addView(body,new android.widget.FrameLayout.LayoutParams(-1,-2));
    return scroll;
   }
  };
  dialog.setTitle("Privacy — "+appName);
  dialog.setButton(-2,"Close",(DialogInterface.OnClickListener)null);
  dialog.show();
  return dialog;
 }
 // Use the same fractional advances, font and bounds for drawing and hit testing.
 private static final class Indicator {
  static final int HEIGHT=26;
  final Paint paint=new Paint(Paint.ANTI_ALIAS_FLAG | Paint.SUBPIXEL_TEXT_FLAG);
  final RectF bounds;
  final int baseline;
  final float textLeft;
  final int width,height;
  final String text;

  Indicator(String text,int width,int height){
   this.width=width;
   this.height=height;
   this.text=text;
   paint.setTypeface(Typeface.create("sans-serif-medium",Typeface.NORMAL));
   paint.setTextSize(14);
   float advance=paint.measureText(text);
   int room=Math.max(1,width-24);
   if(advance>room){
    paint.setTextSize(14f*room/advance);
    advance=paint.measureText(text);
   }
   // Clear the usual app bar so titles, Back and menu actions stay visible.
   // Short windows have room for only the indicator itself at the top.
   int top=height>=192?64:0;
   int w=Math.min(width,(int)Math.ceil(advance)+24);
   int left=(width-w)/2;
   bounds=new RectF(left,top,left+w,top+HEIGHT);
   textLeft=left+Math.max(0,(w-advance)*.5f);
   Paint.FontMetrics metrics=paint.getFontMetrics();
   baseline=top+Math.round((HEIGHT-metrics.ascent-metrics.descent)*.5f);
  }
 }
 private Indicator indicator;
 private Indicator indicator(String text,int width,int height){
  if(indicator==null||width!=indicator.width||height!=indicator.height||!text.equals(indicator.text))
   indicator=new Indicator(text,width,height);
  return indicator;
 }
 private boolean indicatorPointer;
 public boolean pointer(int action,float x,float y,int width,int height,Activity owner){
  if(action==android.view.MotionEvent.ACTION_DOWN){
   String text=activeSummary();
   indicatorPointer=!text.isEmpty()&&indicator(text,width,height).bounds.contains(x,y);
  }
  boolean owned=indicatorPointer;
  if(action==android.view.MotionEvent.ACTION_UP||action==android.view.MotionEvent.ACTION_CANCEL){
   indicatorPointer=false;
   if(owned&&action==android.view.MotionEvent.ACTION_UP)showPrivacy(owner);
  }
  return owned;
 }
 private static int consentDp(android.content.Context context,int value){return Math.round(value*context.getResources().getDisplayMetrics().density);}
 private static android.graphics.drawable.GradientDrawable consentShape(int radius,int color){android.graphics.drawable.GradientDrawable shape=new android.graphics.drawable.GradientDrawable();shape.setColor(color);shape.setCornerRadius(radius);return shape;}
 private static android.widget.TextView consentText(android.content.Context context,String text,int size,int color,int top,int bottom){android.widget.TextView view=new android.widget.TextView(context);view.setText(text);view.setTextSize(size);view.setTextColor(color);view.setGravity(android.view.Gravity.CENTER);view.setPadding(0,consentDp(context,top),0,consentDp(context,bottom));return view;}
 public static void styleDialog(AlertDialog dialog){styleView(dialog.getWindow().getDecorView());}
 private static void styleView(android.view.View view){if(view instanceof android.widget.TextView)((android.widget.TextView)view).setTextColor(0xfff5f5f5);if(view instanceof android.widget.Button)view.setBackgroundColor(0xff365b6b);else if(view instanceof android.view.ViewGroup)view.setBackgroundColor(0xff20252b);if(view instanceof android.view.ViewGroup){android.view.ViewGroup group=(android.view.ViewGroup)view;for(int i=0;i<group.getChildCount();i++)styleView(group.getChildAt(i));}}
 public void draw(Canvas canvas,int width,int height){
  String text=activeSummary();
  if(text.isEmpty())return;
  Indicator badge=indicator(text,width,height);
  badge.paint.setColor(0xff116b39);
  canvas.drawRoundRect(badge.bounds,Indicator.HEIGHT/2f,Indicator.HEIGHT/2f,badge.paint);
  badge.paint.setColor(0xffffffff);
  canvas.drawText(text,badge.textLeft,badge.baseline,badge.paint);
 }
}

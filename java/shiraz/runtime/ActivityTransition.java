// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime;
import android.content.Context;
import android.graphics.*;
import android.view.animation.*;
/** Bounded GPU/software composition of activity surfaces; does not retain stopped View trees. */
public final class ActivityTransition implements AutoCloseable {
 private Bitmap outgoing,incoming;
 private Animation enter,exit;
 private long started=-1,requestedAt=-1;
 private long elapsed;
 private boolean active,closing,extendEdges;
 private float scale;
 private final Transformation inTransform=new Transformation(),outTransform=new Transformation();
 private final Paint drawPaint=new Paint();
 private final Rect edgeSrc=new Rect(),edgeDst=new Rect();
 public boolean isRunning(){return active;}
 // Elapsed activity animation time is independent of page construction.
 int progressPermille(){
  if(!active||started<0)return -1;
  long length=Math.max(enter==null?0:enter.computeDurationHint(),exit==null?0:exit.computeDurationHint());
  return length>0?(int)Math.min(1000,elapsed*1000.0/length):1000;
 }
 public boolean hasCachedContent(){return active&&started>=0;}
 /** Deadline for noncritical first service bindings, bounded even for long custom animations. */
 public long firstFrameDeadline(){
  if(!hasCachedContent())return 0;
  long duration=Math.max(enter==null?0:enter.computeDurationHint(),exit==null?0:exit.computeDurationHint());
  return started+Math.min(180L,Math.max(0L,(long)(duration*(double)scale)));
 }
 public void start(Bitmap frame,Context context,int[] custom,boolean back,boolean disabled){
  start(frame,context,custom,back,disabled,-1);
 }
 public void start(Bitmap frame,Context context,int[] custom,boolean back,boolean disabled,long launchUptime){
  finish();scale=android.animation.ValueAnimator.getDurationScale();if("1".equals(System.getenv("SHIRAZ_TRACE_FRAMES")))System.err.println("SHIRAZ_NAVIGATION back="+back+" disabled="+disabled+" scale="+scale+" custom="+(custom==null?"default":java.util.Arrays.toString(custom)));if(disabled||scale==0)return;
  Animation nextEnter,nextExit;
  if(custom!=null){nextEnter=load(context,custom[0]);nextExit=load(context,custom[1]);}
  else{nextEnter=defaultAnimation(back,true);nextExit=defaultAnimation(back,false);}
  if(nextEnter==null&&nextExit==null)return;
  int w=frame.getWidth(),h=frame.getHeight();
  if(outgoing==null||outgoing.isRecycled()||outgoing.getWidth()!=w||outgoing.getHeight()!=h){
   close();
   outgoing=Bitmap.createBitmap(w,h,Bitmap.Config.ARGB_8888);
   try{incoming=Bitmap.createBitmap(w,h,Bitmap.Config.ARGB_8888);}catch(RuntimeException|Error e){close();throw e;}
  }
  frame.shirazCopyPixelsInto(outgoing);
  enter=nextEnter;exit=nextExit;closing=back;extendEdges=custom==null;active=true;requestedAt=launchUptime;
  for(Animation a:new Animation[]{enter,exit})if(a!=null){a.restrictDuration(10000);a.initialize(w,h,w,h);a.setStartTime(0);}
 }
 // Keep desktop travel short even for wide windows. App overrides use their own timing.
 private static Animation defaultAnimation(boolean back,boolean entering){
  Path path=new Path();path.moveTo(0,0);path.cubicTo(.05f,0,.133333f,.06f,.166666f,.4f);path.cubicTo(.208333f,.82f,.25f,1,1,1);
  AnimationSet set=new AnimationSet(false);
  float from=entering?(back?-.05f:.05f):0,to=entering?0:(back?.05f:-.05f);
  TranslateAnimation move=new TranslateAnimation(Animation.RELATIVE_TO_PARENT,from,Animation.RELATIVE_TO_PARENT,to,Animation.RELATIVE_TO_PARENT,0,Animation.RELATIVE_TO_PARENT,0);
  move.setDuration(165);move.setInterpolator(new PathInterpolator(path));move.setFillEnabled(true);move.setFillBefore(true);move.setFillAfter(true);set.addAnimation(move);
  AlphaAnimation alpha=new AlphaAnimation(!back&&entering?0:1,back&&!entering?0:1);alpha.setDuration(115);alpha.setInterpolator(new LinearInterpolator());alpha.setFillEnabled(true);alpha.setFillBefore(true);alpha.setFillAfter(true);set.addAnimation(alpha);return set;
 }
 private static Animation load(Context context,int id){return id==0?null:AnimationUtils.loadAnimation(context,id);}
 /** Render fresh app content here only when invalidated; animation never dirties it. */
 public Bitmap drawingSurface(Bitmap frame){return active?incoming:frame;}
 public boolean compose(Bitmap frame,long now){
  if(active&&frame.getWidth()==outgoing.getWidth()&&frame.getHeight()==outgoing.getHeight())frame.shirazCopyPixelsInto(incoming);
  return composeCached(frame,now);
 }
 public boolean composeCached(Bitmap frame,long now){
  if(!active)return false;
  if(frame.getWidth()!=outgoing.getWidth()||frame.getHeight()!=outgoing.getHeight()){finish();return false;}
  if(!android.animation.ValueAnimator.areAnimatorsEnabled()){incoming.shirazCopyPixelsInto(frame);finish();return false;}
  // The target cannot animate until its first layout has produced pixels.
  // Advance by at most one frame on that first draw, even when starting the
  // activity took longer than the entire animation. Later draws follow time.
  if(started<0){
   long duration=Math.max(enter==null?0:enter.computeDurationHint(),exit==null?0:exit.computeDurationHint());
   long lead=Math.min(16L,Math.max(0L,(long)(duration*(double)scale/5)));
   started=requestedAt<0?now:Math.max(now-lead,Math.min(now,requestedAt));
  }
  long time=(long)(Math.max(0,now-started)/(double)scale);
  elapsed=time;
  if(time>=10000){incoming.shirazCopyPixelsInto(frame);finish();return false;}
  inTransform.clear();outTransform.clear();
  boolean moreIn=enter!=null&&enter.getTransformation(time,inTransform),moreOut=exit!=null&&exit.getTransformation(time,outTransform);
  if((!moreIn&&!moreOut)||((enter==null||enter.hasEnded())&&(exit==null||exit.hasEnded()))){incoming.shirazCopyPixelsInto(frame);finish();return false;}
  frame.eraseColor(0xff000000);Canvas canvas=Canvas.shirazScreen(frame);
  if(closing){draw(canvas,incoming,inTransform);draw(canvas,outgoing,outTransform);}else{draw(canvas,outgoing,outTransform);draw(canvas,incoming,inTransform);}
  return true;
 }
 private void draw(Canvas canvas,Bitmap bitmap,Transformation transform){if(transform.getAlpha()<=0)return;int save=canvas.save();try{canvas.concat(transform.getMatrix());if(transform.hasClipRect())canvas.clipRect(transform.getClipRect());drawPaint.setAlpha(Math.max(0,Math.min(255,Math.round(transform.getAlpha()*255))));if(extendEdges){int w=bitmap.getWidth(),h=bitmap.getHeight(),edge=(int)Math.ceil(w*.1);edgeSrc.set(0,0,1,h);edgeDst.set(-edge,0,0,h);canvas.drawBitmap(bitmap,edgeSrc,edgeDst,drawPaint);edgeSrc.set(w-1,0,w,h);edgeDst.set(w,0,w+edge,h);canvas.drawBitmap(bitmap,edgeSrc,edgeDst,drawPaint);}canvas.drawBitmap(bitmap,0,0,drawPaint);}finally{canvas.restoreToCount(save);}}
 private void finish(){active=false;enter=exit=null;started=requestedAt=-1;}
 public void close(){finish();if(outgoing!=null)outgoing.recycle();if(incoming!=null)incoming.recycle();outgoing=incoming=null;}
}

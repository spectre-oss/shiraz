// SPDX-License-Identifier: GPL-3.0-only
import android.content.*;
import android.content.res.*;
import android.graphics.*;
import android.os.*;
import android.view.*;
import android.view.animation.*;
public final class LegacyAnimationSmoke {
 static void check(boolean value,String message){if(!value)throw new AssertionError(message);}
 static void near(float a,float b,String message){check(Math.abs(a-b)<.001,message+": "+a+" != "+b);}
 static float y(Transformation t){float[] m=new float[9];t.getMatrix().getValues(m);return m[5];}
 static final class Group extends android.widget.FrameLayout {Group(Context c){super(c);}void at(Canvas canvas,View child,long time){drawChild(canvas,child,time);}}
 static final class Box extends View {int starts,ends;Box(Context c){super(c);setBackgroundColor(Color.RED);}protected void onAnimationStart(){starts++;}protected void onAnimationEnd(){ends++;}}
 public static void main(String[] args)throws Exception{
  Looper.prepareMainLooper();final Resources r=Resources.shirazOpen(args[0],100,100);Context context=new ContextWrapper(null){public Resources getResources(){return r;}public Resources.Theme getTheme(){return r.newTheme();}public android.content.pm.ApplicationInfo getApplicationInfo(){android.content.pm.ApplicationInfo i=new android.content.pm.ApplicationInfo();i.targetSdkVersion=27;return i;}};
  try{
   Group clipped=new Group(context);
   final int[] painted={0};
   View content=new View(context){
    @Override public void draw(Canvas c){painted[0]++;c.drawRect(0,0,10,10,new Paint());}
   };
   clipped.layout(0,0,20,20);content.layout(0,0,10,10);
   Bitmap viewport=Bitmap.createBitmap(20,20,Bitmap.Config.ARGB_8888);
   try {
    Canvas view=new Canvas(viewport);
    content.setTranslationX(30);
    clipped.at(view,content,0);
    check(painted[0]==0,"fully clipped child drew");
    content.setTranslationX(18);
    clipped.at(view,content,1);
    check(painted[0]==1 && viewport.getPixel(19,5)==Color.BLACK,"returning child was skipped");
    content.setTranslationX(30);
    clipped.setClipChildren(false);
    clipped.at(view,content,2);
    check(painted[0]==2,"unclipped child suppressed");
   } finally {viewport.recycle();}
   Animation slide=AnimationUtils.loadAnimation(context,r.getIdentifier("legacy_slide","anim","org.shiraz.fixture"));check(slide instanceof AnimationSet&&((AnimationSet)slide).getAnimations().size()==2,"loaded real animation tree");slide.setInterpolator(new LinearInterpolator());slide.initialize(10,10,100,80);slide.setStartTime(1000);Transformation t=new Transformation();slide.getTransformation(1050,t);near(y(t),40,"parent-relative translation");near(t.getAlpha(),.5f,"set alpha composition");
   final StringBuilder events=new StringBuilder();AlphaAnimation alpha=new AlphaAnimation(0,1);alpha.setInterpolator(new LinearInterpolator());alpha.setDuration(100);alpha.setStartOffset(20);alpha.setFillEnabled(true);alpha.setFillBefore(false);alpha.setRepeatCount(1);alpha.setRepeatMode(Animation.REVERSE);alpha.setAnimationListener(new Animation.AnimationListener(){public void onAnimationStart(Animation a){events.append('S');}public void onAnimationRepeat(Animation a){events.append('R');}public void onAnimationEnd(Animation a){events.append('E');}});alpha.setStartTime(1000);t.clear();alpha.getTransformation(1010,t);near(t.getAlpha(),1,"delay no fill");check(events.length()==0,"no delayed start callback");t.clear();alpha.getTransformation(1070,t);near(t.getAlpha(),.5f,"timed alpha");alpha.getTransformation(1120,t);check(events.toString().equals("SR"),"repeat callback");alpha.getTransformation(1140,t);alpha.getTransformation(1260,t);alpha.getTransformation(1261,t);check(events.toString().equals("SRE")&&alpha.hasEnded(),"reverse end once");
   AlphaAnimation canceled=new AlphaAnimation(1,0);canceled.setDuration(100);canceled.setAnimationListener(new Animation.AnimationListener(){public void onAnimationStart(Animation a){events.append('s');}public void onAnimationRepeat(Animation a){}public void onAnimationEnd(Animation a){events.append('e');}});canceled.getTransformation(1,new Transformation());canceled.cancel();canceled.cancel();check(events.toString().endsWith("se"),"cancel end once");
   Group group=new Group(context);group.layout(0,0,100,100);Box box=new Box(context);group.addView(box);box.layout(0,0,10,10);Animation visual=AnimationUtils.loadAnimation(context,r.getIdentifier("legacy_slide","anim","org.shiraz.fixture"));visual.setInterpolator(new LinearInterpolator());box.startAnimation(visual);visual.setStartTime(1000);Bitmap bitmap=Bitmap.createBitmap(100,100,Bitmap.Config.ARGB_8888);Canvas canvas=new Canvas(bitmap);group.at(canvas,box,1050);check((bitmap.getPixel(5,55)>>>24)==128&&bitmap.getPixel(5,5)==0,"actual translated alpha pixels outside original child bounds");check(box.getTranslationY()==0&&box.getAlpha()==1,"legacy animation does not mutate properties");group.at(canvas,box,1100);group.at(canvas,box,1101);check(box.getAnimation()==null&&box.starts==1&&box.ends==1,"view completion cleanup");bitmap.eraseColor(0);group.at(canvas,box,1102);check(bitmap.getPixel(5,5)==Color.RED,"base position restored");
   TranslateAnimation retained=new TranslateAnimation(0,0,0,20);retained.setDuration(10);retained.setFillAfter(true);box.startAnimation(retained);retained.setStartTime(0);group.at(canvas,box,10);group.at(canvas,box,11);group.at(canvas,box,12);check(box.starts==2&&box.ends==2&&box.getAnimation()==retained,"fillAfter retains without callback churn");box.clearAnimation();check(box.getAnimation()==null,"clear removes retained transform");bitmap.recycle();
   bitmap=Bitmap.createBitmap(100,100,Bitmap.Config.ARGB_8888);canvas=new Canvas(bitmap);
   ViewTreeObserver observer=ViewTreeObserver.shirazCreateWindowObserver();group.shirazAttachTree(observer);
   AlphaAnimation active=new AlphaAnimation(1,.5f);active.setDuration(1000);final int[] detached={0};active.setAnimationListener(new Animation.AnimationListener(){public void onAnimationStart(Animation a){}public void onAnimationRepeat(Animation a){}public void onAnimationEnd(Animation a){detached[0]++;}});box.startAnimation(active);active.setStartTime(0);group.at(canvas,box,10);check(!box.shirazIsInvalidated(),"draw clears dirty state");Choreographer.getInstance().shirazDoFrame(SystemClock.uptimeMillis()*1000000,null);check(box.shirazIsInvalidated(),"running animation schedules next frame invalidation");group.shirazDetachTree();check(box.getAnimation()==null&&detached[0]==1,"detach clears animation and delivers end once");observer.shirazKill();
   Box root=new Box(context);root.layout(0,0,10,10);TranslateAnimation rootMove=new TranslateAnimation(20,20,0,0);rootMove.setDuration(100);root.startAnimation(rootMove);bitmap.eraseColor(0);root.shirazDrawWithAlpha(canvas);Paint green=new Paint();green.setColor(Color.GREEN);canvas.drawRect(0,20,5,25,green);check(bitmap.getPixel(2,22)==Color.GREEN&&bitmap.getPixel(22,22)==0,"root animation restores caller canvas transform");root.clearAnimation();
   final Box changing=new Box(context);changing.layout(0,0,10,10);AlphaAnimation replaced=new AlphaAnimation(0,0);replaced.setDuration(100);replaced.setAnimationListener(new Animation.AnimationListener(){public void onAnimationStart(Animation a){changing.clearAnimation();}public void onAnimationRepeat(Animation a){}public void onAnimationEnd(Animation a){}});changing.startAnimation(replaced);bitmap.eraseColor(0);changing.shirazDrawWithAlpha(canvas);check(changing.getAnimation()==null&&bitmap.getPixel(5,5)==Color.RED&&changing.starts==0,"listener clear prevents stale transform and view start");bitmap.recycle();
   Group stack=new Group(context);stack.layout(0,0,20,20);Box first=new Box(context),second=new Box(context);second.setBackgroundColor(Color.GREEN);stack.addView(first);stack.addView(second);first.layout(0,0,20,20);second.layout(0,0,20,20);
   Bitmap layered=Bitmap.createBitmap(20,20,Bitmap.Config.ARGB_8888);Canvas layers=new Canvas(layered);stack.draw(layers);check(layered.getPixel(5,5)==Color.GREEN,"normal sibling order");
   AlphaAnimation top=new AlphaAnimation(1,1);top.setDuration(100000);top.setZAdjustment(Animation.ZORDER_TOP);first.startAnimation(top);stack.draw(layers);check(layered.getPixel(5,5)==Color.RED,"animation top paints above later sibling");
   top.setZAdjustment(Animation.ZORDER_BOTTOM);stack.draw(layers);check(layered.getPixel(5,5)==Color.GREEN,"animation bottom paints below sibling");first.clearAnimation();stack.draw(layers);check(layered.getPixel(5,5)==Color.GREEN&&stack.getChildAt(0)==first,"clear restores order without reparenting");layered.recycle();
   try{new AlphaAnimation(0,1).setZAdjustment(2);throw new AssertionError("invalid z accepted");}catch(IllegalArgumentException expected){}
   System.out.println("LEGACY_ANIMATION_TIMING_XML_VIEW_OK");
  }finally{r.shirazClose();Looper.shirazShutdownMain();}
 }
}

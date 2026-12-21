// SPDX-License-Identifier: GPL-3.0-only
package android.widget;
import android.content.Context;
import android.content.res.ColorStateList;
import android.graphics.*;
import android.graphics.drawable.*;
import android.util.AttributeSet;
import android.view.View;
import android.view.animation.*;
import android.view.animation.Interpolator;
import android.animation.ValueAnimator;

/** Drawable-backed progress with bounded host-frame indeterminate animation. */
public class ProgressBar extends View {
 private int min,max=100,progress,secondary,visual,minWidth=24,minHeight=24,maxWidth=48,maxHeight=48,duration=4000,behavior=1;
 private boolean indeterminate,only,cycling,mirror;
 private Drawable progressDrawable,indeterminateDrawable;
 private Interpolator interpolator=new LinearInterpolator();private long cycleStart;private ValueAnimator animator;
 private final ColorStateList[] tints=new ColorStateList[4];private final PorterDuff.Mode[] modes=new PorterDuff.Mode[4];private final boolean[] hasTint=new boolean[4],hasMode=new boolean[4];
 private final Runnable frame=new Runnable(){public void run(){if(!cycling)return;long elapsed=Math.max(0,AnimationUtils.currentAnimationTimeMillis()-cycleStart);float phase=(elapsed%duration)/(float)duration;if(behavior==2&&(elapsed/duration)%2!=0)phase=1-phase;if(indeterminateDrawable!=null)indeterminateDrawable.setLevel(Math.round(10000*interpolator.getInterpolation(phase)));invalidate();postOnAnimation(this);}};
 public ProgressBar(Context c){this(c,null);}public ProgressBar(Context c,AttributeSet a){this(c,a,0x01010077);}public ProgressBar(Context c,AttributeSet a,int style){this(c,a,style,0);}
 public ProgressBar(Context c,AttributeSet attrs,int style,int resource){super(c,attrs,style,resource);
  if(attrs!=null||style!=0||resource!=0){shiraz.runtime.XmlAttributes a=new shiraz.runtime.XmlAttributes(c,attrs,style,resource);mirror=a.bool("mirrorForRtl",false);
   duration=a.integer("indeterminateDuration",4000);if(duration<=0||duration>3600000)throw new IllegalArgumentException("Progress animation duration");behavior=a.integer("indeterminateBehavior",1);if(behavior!=1&&behavior!=2)throw new IllegalArgumentException("Progress animation behavior");
   setMinWidth(a.dimension("minWidth",24,false));setMaxWidth(a.dimension("maxWidth",48,false));setMinHeight(a.dimension("minHeight",24,false));setMaxHeight(a.dimension("maxHeight",48,false));min=a.integer("min",0);max=Math.max(min,a.integer("max",100));clamp();setProgress(a.integer("progress",0));setSecondaryProgress(a.integer("secondaryProgress",0));
   if(a.has("progressDrawable"))setProgressDrawable(a.drawable("progressDrawable"));if(a.has("indeterminateDrawable"))setIndeterminateDrawable(a.drawable("indeterminateDrawable"));int id=a.reference("interpolator",0);if(id!=0)setInterpolator(c,id);
   String[] names={"progressTint","secondaryProgressTint","progressBackgroundTint","indeterminateTint"};for(int i=0;i<4;i++){if(a.has(names[i])){shiraz.runtime.BinaryXml.Value v=a.raw(names[i]);tints[i]=v==null||v.type==0?null:v.type>=28&&v.type<=31?ColorStateList.valueOf(v.data):getResources().getColorStateList(a.reference(names[i],0));hasTint[i]=true;}String mode=names[i]+"Mode";if(a.has(mode)){modes[i]=parseMode(a.integer(mode,5));hasMode[i]=true;}}applyTints();only=a.bool("indeterminateOnly",false);setIndeterminate(only||a.bool("indeterminate",false));
  }
 }
 private static PorterDuff.Mode parseMode(int value){switch(value){case 3:return PorterDuff.Mode.SRC_OVER;case 5:return PorterDuff.Mode.SRC_IN;case 9:return PorterDuff.Mode.SRC_ATOP;case 14:return PorterDuff.Mode.MULTIPLY;case 15:return PorterDuff.Mode.SCREEN;case 16:return PorterDuff.Mode.ADD;default:throw new UnsupportedOperationException("Progress tint mode "+value);}}
 private static int dimension(int v){if(v<0||v>8192)throw new IllegalArgumentException("Progress dimension");return v;}
 public void setMinWidth(int v){minWidth=dimension(v);requestLayout();}public int getMinWidth(){return minWidth;}public void setMaxWidth(int v){maxWidth=dimension(v);requestLayout();}public int getMaxWidth(){return maxWidth;}
 public void setMinHeight(int v){minHeight=dimension(v);requestLayout();}public int getMinHeight(){return minHeight;}public void setMaxHeight(int v){maxHeight=dimension(v);requestLayout();}public int getMaxHeight(){return maxHeight;}
 public synchronized int getMin(){return min;}public synchronized int getMax(){return max;}public synchronized void setMin(int value){min=Math.min(value,max);clamp();}public synchronized void setMax(int value){max=Math.max(value,min);clamp();}
 private void clamp(){cancelProgress();progress=Math.max(min,Math.min(max,progress));secondary=Math.max(min,Math.min(max,secondary));visual=level(progress);refresh();}
 private int level(int value){return max==min?0:(int)(((long)value-min)*10000/((long)max-min));}
 public synchronized int getProgress(){return indeterminate?0:progress;}public synchronized int getSecondaryProgress(){return indeterminate?0:secondary;}
 public synchronized void setProgress(int value){setProgress(value,false);}public synchronized void setProgress(int value,boolean animate){if(indeterminate)return;progress=Math.max(min,Math.min(max,value));cancelProgress();final int target=level(progress);if(animate&&isAttachedToWindow()){animator=ValueAnimator.ofInt(visual,target);animator.setDuration(80);animator.addUpdateListener(new ValueAnimator.AnimatorUpdateListener(){public void onAnimationUpdate(ValueAnimator a){visual=((Integer)a.getAnimatedValue()).intValue();refresh();}});animator.start();}else{visual=target;refresh();}}
 private void cancelProgress(){if(animator!=null){animator.cancel();animator=null;}}
 public synchronized void setSecondaryProgress(int value){if(indeterminate)return;secondary=Math.max(min,Math.min(max,value));refresh();}
 public final synchronized void incrementProgressBy(int diff){setProgress((int)Math.max(Integer.MIN_VALUE,Math.min(Integer.MAX_VALUE,(long)progress+diff)));}public final synchronized void incrementSecondaryProgressBy(int diff){setSecondaryProgress((int)Math.max(Integer.MIN_VALUE,Math.min(Integer.MAX_VALUE,(long)secondary+diff)));}
 private Drawable part(int index){if(index==3)return indeterminateDrawable;Drawable d=progressDrawable;if(d instanceof LayerDrawable){int id=index==0?0x0102000d:index==1?0x0102000f:0x01020000;Drawable child=((LayerDrawable)d).findDrawableByLayerId(id);return child==null&&index==0?d:child;}return index==0?d:null;}
 private void refresh(){Drawable p=part(0),s=part(1);if(p!=null)p.setLevel(visual);if(s!=null)s.setLevel(level(secondary));invalidate();}
 public synchronized boolean isIndeterminate(){return indeterminate;}public synchronized void setIndeterminate(boolean value){if(only&&indeterminate&&!value)return;if(indeterminate==value)return;stopCycle();cancelProgress();indeterminate=value;visual=level(progress);bounds();visibility();refresh();startCycle();}
 public Drawable getProgressDrawable(){return progressDrawable;}public Drawable getIndeterminateDrawable(){return indeterminateDrawable;}
 private void detach(Drawable d,Drawable other){if(d!=null&&d!=other){d.setCallback(null);unscheduleDrawable(d);if(d instanceof Animatable)((Animatable)d).stop();}}
 private void attach(Drawable d){if(d!=null){d.setCallback(this);d.setState(getDrawableState());d.setLayoutDirection(getLayoutDirection());}}
 public void setProgressDrawable(Drawable d){detach(progressDrawable,indeterminateDrawable);progressDrawable=d;attach(d);applyTints();bounds();visibility();refresh();requestLayout();}
 public void setIndeterminateDrawable(Drawable d){stopCycle();detach(indeterminateDrawable,progressDrawable);indeterminateDrawable=d;attach(d);applyTints();bounds();visibility();requestLayout();invalidate();startCycle();}
 private static boolean requiresTiling(Drawable d,int depth){if(depth>32)throw new IllegalArgumentException("Progress drawable nesting");if(d instanceof BitmapDrawable)return true;if(d instanceof DrawableWrapper)return requiresTiling(((DrawableWrapper)d).getDrawable(),depth+1);if(d instanceof LayerDrawable){LayerDrawable layers=(LayerDrawable)d;for(int i=0;i<layers.getNumberOfLayers();i++)if(requiresTiling(layers.getDrawable(i),depth+1))return true;}return false;}
 public void setProgressDrawableTiled(Drawable d){if(requiresTiling(d,0))throw new UnsupportedOperationException("Progress bitmap tiling");setProgressDrawable(d);}public void setIndeterminateDrawableTiled(Drawable d){if(requiresTiling(d,0))throw new UnsupportedOperationException("Progress bitmap tiling");setIndeterminateDrawable(d);}
 public boolean getMirrorForRtl(){return mirror;}
 private Drawable current(){return indeterminate?indeterminateDrawable:progressDrawable;}
 private void bounds(){int w=Math.max(0,getWidth()-getPaddingLeft()-getPaddingRight()),h=Math.max(0,getHeight()-getPaddingTop()-getPaddingBottom());if(progressDrawable!=null)progressDrawable.setBounds(0,0,w,h);if(indeterminateDrawable!=null){int iw=indeterminateDrawable.getIntrinsicWidth(),ih=indeterminateDrawable.getIntrinsicHeight();if(only&&iw>0&&ih>0){double scale=Math.min((double)w/iw,(double)h/ih);int dw=(int)Math.round(iw*scale),dh=(int)Math.round(ih*scale),l=(w-dw)/2,t=(h-dh)/2;indeterminateDrawable.setBounds(l,t,l+dw,t+dh);}else indeterminateDrawable.setBounds(0,0,w,h);}}
 private void visibility(){if(progressDrawable!=null&&progressDrawable==indeterminateDrawable){progressDrawable.setVisible(isShown(),false);return;}if(progressDrawable!=null)progressDrawable.setVisible(isShown()&&!indeterminate,false);if(indeterminateDrawable!=null)indeterminateDrawable.setVisible(isShown()&&indeterminate,false);}
 private void stopCycle(){cycling=false;removeCallbacks(frame);if(indeterminateDrawable instanceof Animatable)((Animatable)indeterminateDrawable).stop();}
 private void startCycle(){if(!indeterminate||!isShown()||indeterminateDrawable==null)return;if(indeterminateDrawable instanceof Animatable){Animatable a=(Animatable)indeterminateDrawable;if(!a.isRunning())a.start();}else if(!cycling){cycling=true;cycleStart=AnimationUtils.currentAnimationTimeMillis();postOnAnimation(frame);}}
 @Override protected void onAttachedToWindow(){super.onAttachedToWindow();visibility();startCycle();}@Override protected void onDetachedFromWindow(){stopCycle();cancelProgress();if(progressDrawable!=null){progressDrawable.setVisible(false,false);unscheduleDrawable(progressDrawable);}if(indeterminateDrawable!=null){indeterminateDrawable.setVisible(false,false);unscheduleDrawable(indeterminateDrawable);}super.onDetachedFromWindow();}
 @Override protected void onVisibilityChanged(View changed,int value){super.onVisibilityChanged(changed,value);stopCycle();visibility();startCycle();}
 @Override protected void onSizeChanged(int w,int h,int ow,int oh){super.onSizeChanged(w,h,ow,oh);bounds();}
 @Override protected synchronized void onDraw(Canvas canvas){super.onDraw(canvas);bounds();Drawable d=current();if(d!=null){int save=canvas.save();try{canvas.translate(getPaddingLeft(),getPaddingTop());if(mirror&&getLayoutDirection()==View.LAYOUT_DIRECTION_RTL){int w=Math.max(0,getWidth()-getPaddingLeft()-getPaddingRight()),h=Math.max(0,getHeight()-getPaddingTop()-getPaddingBottom());if(w>0&&h>0){if((long)w*h>4L*1024*1024)throw new IllegalArgumentException("Progress mirror bitmap bound");Bitmap image=Bitmap.createBitmap(w,h,Bitmap.Config.ARGB_8888);try{d.draw(new Canvas(image));int[] pixels=new int[w*h];image.getPixels(pixels,0,w,0,0,w,h);for(int y=0;y<h;y++)for(int x=0;x<w/2;x++){int left=y*w+x,right=y*w+w-1-x,value=pixels[left];pixels[left]=pixels[right];pixels[right]=value;}image.setPixels(pixels,0,w,0,0,w,h);canvas.drawBitmap(image,null,new Rect(0,0,w,h),null);}finally{image.recycle();}}}else d.draw(canvas);}finally{canvas.restoreToCount(save);}}}
 @Override protected synchronized void onMeasure(int ws,int hs){Drawable d=current();int w=Math.max(minWidth,Math.min(maxWidth,d==null?0:d.getIntrinsicWidth())),h=Math.max(minHeight,Math.min(maxHeight,d==null?0:d.getIntrinsicHeight()));setMeasuredDimension(resolveSizeAndState(Math.max(getSuggestedMinimumWidth(),w+getPaddingLeft()+getPaddingRight()),ws,0),resolveSizeAndState(Math.max(getSuggestedMinimumHeight(),h+getPaddingTop()+getPaddingBottom()),hs,0));}
 @Override protected boolean verifyDrawable(Drawable d){return d==progressDrawable||d==indeterminateDrawable||super.verifyDrawable(d);}@Override protected void drawableStateChanged(){super.drawableStateChanged();if(progressDrawable!=null)progressDrawable.setState(getDrawableState());if(indeterminateDrawable!=null)indeterminateDrawable.setState(getDrawableState());invalidate();}
 @Override public void onRtlPropertiesChanged(int direction){super.onRtlPropertiesChanged(direction);if(progressDrawable!=null)progressDrawable.setLayoutDirection(direction);if(indeterminateDrawable!=null)indeterminateDrawable.setLayoutDirection(direction);}
 @Override public void jumpDrawablesToCurrentState(){super.jumpDrawablesToCurrentState();cancelProgress();visual=level(progress);refresh();if(progressDrawable!=null)progressDrawable.jumpToCurrentState();if(indeterminateDrawable!=null)indeterminateDrawable.jumpToCurrentState();}
 public void setInterpolator(Context c,int id){setInterpolator(AnimationUtils.loadInterpolator(c,id));}public void setInterpolator(Interpolator value){interpolator=value==null?new LinearInterpolator():value;}public Interpolator getInterpolator(){return interpolator;}
 private void applyTints(){for(int i=0;i<4;i++){Drawable d=part(i);if(d!=null){if(hasTint[i])d.setTintList(tints[i]);if(hasMode[i])d.setTintMode(modes[i]);}}}
 private void tint(int i,ColorStateList value){tints[i]=value;hasTint[i]=true;applyTints();invalidate();}private void mode(int i,PorterDuff.Mode value){if(value==null)throw new UnsupportedOperationException("Clearing progress tint mode");modes[i]=value;hasMode[i]=true;applyTints();invalidate();}
 public void setProgressTintList(ColorStateList value){tint(0,value);}public ColorStateList getProgressTintList(){return tints[0];}public void setProgressTintMode(PorterDuff.Mode value){mode(0,value);}public PorterDuff.Mode getProgressTintMode(){return modes[0];}
 public void setSecondaryProgressTintList(ColorStateList value){tint(1,value);}public ColorStateList getSecondaryProgressTintList(){return tints[1];}public void setSecondaryProgressTintMode(PorterDuff.Mode value){mode(1,value);}public PorterDuff.Mode getSecondaryProgressTintMode(){return modes[1];}
 public void setProgressBackgroundTintList(ColorStateList value){tint(2,value);}public ColorStateList getProgressBackgroundTintList(){return tints[2];}public void setProgressBackgroundTintMode(PorterDuff.Mode value){mode(2,value);}public PorterDuff.Mode getProgressBackgroundTintMode(){return modes[2];}
 public void setIndeterminateTintList(ColorStateList value){tint(3,value);}public ColorStateList getIndeterminateTintList(){return tints[3];}public void setIndeterminateTintMode(PorterDuff.Mode value){mode(3,value);}public PorterDuff.Mode getIndeterminateTintMode(){return modes[3];}
 private static final class Saved extends BaseSavedState {
     final int primary,secondary;
     Saved(android.os.Parcelable parent,int p,int s){super(parent);primary=p;secondary=s;}

     private Saved(android.os.Parcel in, ClassLoader loader) {
         super(in, loader);
         primary = in.readInt();
         secondary = in.readInt();
     }

     @Override public void writeToParcel(android.os.Parcel out, int flags) {
         super.writeToParcel(out, flags);
         out.writeInt(primary);
         out.writeInt(secondary);
     }

     public static final android.os.Parcelable.ClassLoaderCreator<Saved> CREATOR =
             new android.os.Parcelable.ClassLoaderCreator<Saved>() {
         @Override public Saved createFromParcel(android.os.Parcel in, ClassLoader loader) {
             return new Saved(in, loader);
         }
         @Override public Saved createFromParcel(android.os.Parcel in) {
             return new Saved(in, null);
         }
         @Override public Saved[] newArray(int size) { return new Saved[size]; }
     };
 }
 @Override public android.os.Parcelable onSaveInstanceState(){return new Saved(super.onSaveInstanceState(),progress,secondary);}
 @Override public void onRestoreInstanceState(android.os.Parcelable value){if(!(value instanceof Saved)){super.onRestoreInstanceState(value);return;}Saved saved=(Saved)value;super.onRestoreInstanceState(saved.getSuperState());progress=saved.primary;secondary=saved.secondary;clamp();}
}

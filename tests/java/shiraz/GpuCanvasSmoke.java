// SPDX-License-Identifier: GPL-3.0-only
package shiraz;
import android.graphics.*;
import shiraz.runtime.*;
public final class GpuCanvasSmoke {
 static void check(boolean ok,String message){if(!ok)throw new AssertionError(message);}
 static void colorModes() {
  Bitmap surface=Bitmap.createBitmap(24,18,Bitmap.Config.ARGB_8888);
  RenderNode root=new RenderNode("Blend");
  root.setPosition(0,0,24,18);
  try {
   RecordingCanvas rec=root.beginRecording();
   rec.drawColor(Color.BLUE);
   rec.clipRect(2,2,10,12);
   rec.translate(100,50);
   rec.drawColor(Color.RED,BlendMode.SRC);
   rec.clipRect(-96,-46,-93,-43);
   rec.drawColor(Color.GREEN,PorterDuff.Mode.CLEAR);
   root.endRecording();
   Canvas live=Canvas.shirazScreen(surface);
   live.drawRenderNode(root);
   check(surface.getPixel(1,1)==Color.BLUE,"retained fill escaped clip");
   check(surface.getPixel(3,3)==Color.RED,"translated device color fill");
   check(surface.getPixel(5,5)==0,"recorded clear must erase the previous command");
   Outline o=new Outline();
   o.setRect(12,2,18,8);
   int saved=live.shirazSaveOutlineClip(o);
   live.drawColor(Color.GREEN,BlendMode.SRC);
   live.restoreToCount(saved);
   check(surface.getPixel(12,2)==Color.GREEN && surface.getPixel(18,2)==Color.BLUE,"outline device clip");
   live.drawColor(0,BlendMode.CLEAR);
   check(surface.getPixel(23,17)==0 && surface.getPixel(3,3)==0,"hardware clear");
  } finally {root.discardDisplayList();surface.recycle();}
 }
 static void cachedText() {
  Bitmap surface=Bitmap.createBitmap(140,46,Bitmap.Config.ARGB_8888);
  try {
   Paint p=new Paint(Paint.ANTI_ALIAS_FLAG|Paint.SUBPIXEL_TEXT_FLAG);
   p.setTextSize(27f);
   int[] first=new int[140*46], next=new int[140*46];
   Canvas c=Canvas.shirazScreen(surface);
   for (int pass=0;pass<4;++pass) {
    c.drawColor(Color.WHITE,BlendMode.SRC);
    p.setColor(pass==1 ? Color.RED : Color.BLUE);
    p.setTextSize(pass==2 ? 18f : 27f);
    c.drawText("Cache",7.25f,35f,p);
    surface.getPixels(next,0,140,0,0,140,46);
    int red=0,blue=0;
    for (int pixel:next) {
     if (Color.red(pixel)>Color.blue(pixel)) red++;
     if (Color.red(pixel)<Color.blue(pixel)) blue++;
    }
    check(pass==1 ? red>0&&blue==0 : blue>0&&red==0,"cached text color");
    if (pass==0) System.arraycopy(next,0,first,0,first.length);
    else check(java.util.Arrays.equals(first,next)==(pass==3),"text cache geometry");
   }
  } finally {surface.recycle();}
 }
 static void sharedImages() {
  Bitmap surface=Bitmap.createBitmap(30,8,Bitmap.Config.ARGB_8888);
  Bitmap image=Bitmap.createBitmap(8,4,Bitmap.Config.ARGB_8888);
  Bitmap mask=Bitmap.createBitmap(4,4,Bitmap.Config.ALPHA_8);
  RenderNode first=new RenderNode("original"), second=new RenderNode("replacement");
  first.setPosition(0,0,30,8);second.setPosition(0,0,30,8);
  try {
   image.eraseColor(Color.BLUE);
   mask.eraseColor(Color.WHITE);
   for (RenderNode node : new RenderNode[]{first,second}) {
    RecordingCanvas rec=node.beginRecording();
    rec.drawBitmap(image,0,0,null);
    rec.drawBitmap(image,0,4,null);
    node.endRecording();
   }
   Canvas live=Canvas.shirazScreen(surface);
   live.drawRenderNode(first);
   first.discardDisplayList();
   image.setPixel(1,1,Color.RED);
   image.setPixel(6,1,Color.GREEN);
   RecordingCanvas rec=first.beginRecording();
   rec.drawBitmap(image,null,new Rect(8,0,16,4),null);
   rec.drawBitmap(image,new Rect(0,0,4,4),new Rect(16,0,20,4),null);
   rec.drawBitmap(image,new Rect(4,0,8,4),new Rect(20,0,24,4),null);
   Paint tint=new Paint();
   tint.setColor(Color.GREEN);rec.drawBitmap(mask,24,0,tint);
   tint.setColor(Color.RED);rec.drawBitmap(mask,24,4,tint);
   first.endRecording();
   mask.recycle();image.recycle();
   live.drawColor(Color.WHITE,BlendMode.SRC);
   live.drawRenderNode(second);
   live.drawRenderNode(first);
   check(surface.getPixel(1,1)==Color.BLUE && surface.getPixel(6,5)==Color.BLUE,"released image alias");
   check(surface.getPixel(9,1)==Color.RED && surface.getPixel(14,1)==Color.GREEN,"stale image generation");
   check(surface.getPixel(17,1)==Color.RED && surface.getPixel(22,1)==Color.GREEN,"stale source rect");
   check(surface.getPixel(25,1)==Color.GREEN && surface.getPixel(25,5)==Color.RED,"stale mask tint");
  } finally {
   first.discardDisplayList();second.discardDisplayList();
   surface.recycle();mask.recycle();image.recycle();
  }
 }
 static void retainedArguments() {
  Bitmap source=Bitmap.createBitmap(4,4,Bitmap.Config.ARGB_8888);
  Bitmap surface=Bitmap.createBitmap(48,24,Bitmap.Config.ARGB_8888);
  RenderNode root=new RenderNode("Arguments");
  root.setPosition(0,0,48,24);
  try {
   RecordingCanvas recording=root.beginRecording();
   recording.drawColor(Color.WHITE);
   Paint paint=new Paint();
   paint.setColor(Color.RED);
   Path path=new Path();
   path.addRect(1,1,7,7,Path.Direction.CW);
   recording.drawPath(path,paint);
   path.reset();
   paint.setColor(Color.BLUE);
   recording.drawRect(10,1,16,7,paint);
   source.eraseColor(Color.GREEN);
   RectF destination=new RectF(20,1,26,7);
   recording.drawBitmap(source,null,destination,null);
   source.eraseColor(Color.BLACK);
   source.recycle();
   destination.setEmpty();
   Bitmap mask=Bitmap.createBitmap(3,3,Bitmap.Config.ALPHA_8);
   mask.eraseColor(0x80000000);
   paint.setColor(Color.RED);
   recording.drawBitmap(mask,28,2,paint);
   mask.recycle();
   Bitmap icon=Bitmap.createBitmap(3,3,Bitmap.Config.RGB_565);
   icon.eraseColor(Color.BLUE);
   recording.drawBitmap(icon,33,2,null);
   icon.recycle();
   LinearGradient ramp=new LinearGradient(42,0,45,0,Color.GREEN,Color.RED,Shader.TileMode.CLAMP);
   Matrix offset=new Matrix();offset.setTranslate(-3,0);
   ramp.setLocalMatrix(offset);
   paint.setShader(ramp);
   recording.drawRect(37,1,47,7,paint);
   ramp.setLocalMatrix(null);
   RadialGradient glow=new RadialGradient(36,16,2,Color.BLUE,Color.GREEN,Shader.TileMode.CLAMP);
   paint.setShader(glow);
   recording.drawCircle(36,16,7,paint);
   glow.setLocalMatrix(offset);
   paint.setShader(null);
   int saved=recording.saveLayerAlpha(new RectF(0,10,48,24),128);
   paint.setColor(Color.BLACK);
   recording.drawRect(2,12,16,23,paint);
   recording.drawRect(8,12,22,23,paint);
   recording.restoreToCount(saved);
   paint.setColor(Color.WHITE);
   root.endRecording();
   Canvas.shirazScreen(surface).drawRenderNode(root);
   check(surface.getPixel(3,3)==Color.RED,"changed path or paint affected recorded draw");
   check(surface.getPixel(12,3)==Color.BLUE,"paint was not copied");
   check(surface.getPixel(23,3)==Color.GREEN,"bitmap was not retained");
   int tint=surface.getPixel(29,3);
   check(Color.red(tint)==255&&Math.abs(Color.green(tint)-127)<=1&&Color.blue(tint)==Color.green(tint),"alpha mask tint");
   check(surface.getPixel(34,3)==Color.BLUE,"RGB565 retention");
   check(surface.getPixel(38,3)==Color.GREEN&&surface.getPixel(43,3)==Color.RED,"recorded linear shader matrix");
   check(Color.blue(surface.getPixel(36,16))>Color.green(surface.getPixel(36,16)),"recorded radial shader matrix");
   int gray=surface.getPixel(10,15)&255;
   check(gray>=126&&gray<=128&&gray==(surface.getPixel(5,15)&255),"layer alpha applied per item");
  } finally {root.discardDisplayList();if(!source.isRecycled())source.recycle();surface.recycle();}
 }
 static void interleavedLayers() {
  RenderNode root=new RenderNode("Catalog"), child=new RenderNode("Badge");
  root.setPosition(0,0,512,512);
  child.setPosition(0,0,16,16);
  Bitmap surface=Bitmap.createBitmap(512,512,Bitmap.Config.ARGB_8888);
  try {
   // Keeping a full 512x512 copy per label exceeds the display list limit.
   RecordingCanvas recording=root.beginRecording();
   Paint paint=new Paint();
   for(int i=0;i<68;i++){
    recording.drawRenderNode(child);
    paint.setColor((i&1)==0?Color.RED:Color.BLUE);
    recording.drawRect(20,i*7,24,i*7+4,paint);
   }
   root.endRecording();
   check(root.computeApproximateMemoryUsage()<512*512,"retained full-screen fragments");
   child.beginRecording().drawColor(Color.GREEN);
   child.endRecording();
   Outline outline=new Outline();
   outline.setRoundRect(0,0,16,16,8f);
   child.setOutline(outline);
   child.setClipToOutline(true);
   surface.eraseColor(Color.WHITE);
   Canvas.shirazScreen(surface).drawRenderNode(root);
   check(surface.getPixel(8,8)==Color.GREEN&&surface.getPixel(0,0)==Color.WHITE,"child outline");
   check(surface.getPixel(21,1)==Color.RED&&surface.getPixel(21,470)==Color.BLUE,"fragment offset");
   check(surface.getPixel(21,6)==Color.WHITE,"fragment overdraw");
  } finally {root.discardDisplayList();child.discardDisplayList();surface.recycle();}
 }
 static void retainedChildren() {
  Bitmap surface=Bitmap.createBitmap(32,24,Bitmap.Config.ARGB_8888);
  RenderNode root=new RenderNode("Root"), child=new RenderNode("Child"), cycle=new RenderNode("Cycle");
  root.setPosition(0,0,32,24);
  child.setPosition(2,2,14,14);
  cycle.setPosition(0,0,32,24);
  Paint paint=new Paint();
  try {
   // Record the parent once, before the child has any content.
   RecordingCanvas record=root.beginRecording();
   record.drawColor(Color.WHITE);
   int saved=record.save();
   record.translate(4,4);
   record.clipRect(0,0,10,12);
   record.drawRenderNode(child);
   record.restoreToCount(saved);
   paint.setColor(Color.BLACK);
   record.drawRect(7,7,9,9,paint);
   root.endRecording();
   for(int color:new int[]{Color.RED,Color.BLUE,Color.GREEN}){
    child.beginRecording().drawColor(color);
    child.endRecording();
    Canvas canvas=Canvas.shirazScreen(surface);
    canvas.drawRenderNode(root);
    check(surface.getPixel(10,10)==color,"child recording was flattened");
    check(surface.getPixel(7,7)==Color.BLACK,"foreground ran before child");
    check(surface.getPixel(15,10)==Color.WHITE,"child escaped recorded clip");
   }
   child.setTranslationX(5);
   Canvas.shirazScreen(surface).drawRenderNode(root);
   check(surface.getPixel(10,10)==Color.WHITE&&surface.getPixel(12,10)==Color.GREEN,"stale child transform");
   child.discardDisplayList();
   Canvas.shirazScreen(surface).drawRenderNode(root);
   check(surface.getPixel(12,10)==Color.WHITE,"discarded child still visible");
   record=child.beginRecording();
   record.drawRenderNode(cycle);
   child.endRecording();
   cycle.beginRecording().drawRenderNode(root);
   cycle.endRecording();
   Canvas canvas=Canvas.shirazScreen(surface);
   int depth=canvas.getSaveCount();
   try {canvas.drawRenderNode(root);throw new AssertionError("cycle accepted");}
   catch(IllegalStateException expected){check(expected.getMessage().contains("RenderNode"),"wrong cycle error");}
   check(canvas.getSaveCount()==depth,"failed replay corrupted canvas state");
   child.beginRecording().drawColor(Color.RED);
   child.endRecording();
   canvas.drawRenderNode(root);
   check(surface.getPixel(12,10)==Color.RED,"replay did not recover");
  } finally {
   root.discardDisplayList();child.discardDisplayList();cycle.discardDisplayList();surface.recycle();
  }
 }
 static void textOrigin() {
  Bitmap screen=Bitmap.createBitmap(200,58,Bitmap.Config.ARGB_8888);
  Bitmap reference=Bitmap.createBitmap(200,58,Bitmap.Config.ARGB_8888);
  int[] cpuPixels=new int[200*58],gpuPixels=new int[200*58];
  Paint p=new Paint(Paint.SUBPIXEL_TEXT_FLAG|Paint.ANTI_ALIAS_FLAG);
  p.setTypeface(Typeface.create("sans-serif-medium",Typeface.NORMAL));
  p.setColor(Color.BLACK);p.setTextSize(17);p.setTextAlign(Paint.Align.CENTER);
  try {
   for(String feature:new String[]{"liga=1","liga=0","liga=1"}) {
    p.setFontFeatureSettings(feature);
    for(float phase:new float[]{0f,0.25f,0.75f,0f}) {
     screen.eraseColor(Color.WHITE);reference.eraseColor(Color.WHITE);
     for(Canvas canvas:new Canvas[]{Canvas.shirazScreen(screen),new Canvas(reference)}) {
      canvas.translate(phase,0.25f);
      canvas.drawText("office ffi 12",100.125f,31.25f,p);
     }
     int ink=0;
     reference.getPixels(cpuPixels,0,200,0,0,200,58);
     screen.getPixels(gpuPixels,0,200,0,0,200,58);
     for(int y=0;y<58;y++)for(int x=0;x<200;x++) {
      int cpu=cpuPixels[y*200+x]&255,gpu=gpuPixels[y*200+x]&255;
      if(cpu!=255)ink++;
      if(Math.abs(cpu-gpu)>2)throw new AssertionError("text phase "+phase+" "+feature+" at "+x+","+y+" cpu="+cpu+" gpu="+gpu);
     }
     check(ink>100,"Expected visible text");
    }
   }
  }finally{screen.recycle();reference.recycle();}
 }
 public static void main(String[] args){
  final Bitmap[] retained=new Bitmap[2];
  try(final NativeSurface surface=new NativeSurface(160,120)){
   surface.presentDispatched(4,new NativeSurface.ResizeCallback(){
    int frame;Bitmap bitmap;
    public void onResize(int w,int h){surface.resize(w,h);if(bitmap!=null){bitmap.recycle();bitmap=null;}}
    public boolean onFrame(){
     if(frame==0){retainedChildren();interleavedLayers();retainedArguments();sharedImages();cachedText();colorModes();}
     if(bitmap==null)bitmap=Bitmap.createBitmap(surface.getWidth(),surface.getHeight(),Bitmap.Config.ARGB_8888);
     bitmap.shirazClearScreen(Color.WHITE);Canvas canvas=Canvas.shirazScreen(bitmap);
     if(frame==0){
      Bitmap copy=Bitmap.createBitmap(bitmap.getWidth(),bitmap.getHeight(),Bitmap.Config.ARGB_8888);
      try {
       copy.eraseColor(Color.BLUE);
       bitmap.shirazCopyPixelsInto(copy);
       check(copy.getPixel(0,0)==Color.WHITE,"whole-target copy");
       Canvas reused=Canvas.shirazScreen(copy);
       for(int color:new int[]{Color.GREEN,Color.RED,Color.BLUE}){
        reused.drawColor(color);
        check(copy.getPixel(0,0)==color&&copy.getPixel(1,1)==color,"readback after canvas mutation");
       }
       copy.shirazClearScreen(Color.BLACK);
       check(copy.getPixel(0,0)==Color.BLACK&&bitmap.getPixel(0,0)==Color.WHITE,"independent target clear");
      }finally{copy.recycle();}
     }
     check(canvas.isHardwareAccelerated()=="gpu".equals(System.getenv("EXPECT_CANVAS")),"backend selection");
     int broad=canvas.save();check(canvas.clipRect(-Float.MAX_VALUE,0,Float.MAX_VALUE,5),"Unbounded horizontal clip");canvas.drawColor(Color.MAGENTA);canvas.restoreToCount(broad);
     check(bitmap.getPixel(2,2)==Color.MAGENTA&&bitmap.getPixel(2,8)==Color.WHITE,"Large clip preserves bounded axis");
     if(canvas.isHardwareAccelerated()){broad=canvas.save();check(canvas.clipRect(Float.NaN,0,10,10),"Skia ignores nonfinite clip");canvas.restoreToCount(broad);}
     canvas.drawColor(Color.WHITE);
     Path compound=new Path();compound.addCircle(140,20,12,Path.Direction.CW);compound.addCircle(140,20,6,Path.Direction.CW);compound.setFillType(Path.FillType.EVEN_ODD);
     Paint geometry=new Paint(3);geometry.setColor(Color.GREEN);canvas.drawPath(compound,geometry);
     check(bitmap.getPixel(140,20)==Color.WHITE,"compound hole after resize");check(bitmap.getPixel(140,10)==Color.GREEN,"compound contour after resize");
     Paint p=new Paint(Paint.ANTI_ALIAS_FLAG);p.setColor(Color.RED);canvas.drawRoundRect(10,10,70,70,12,12,p);
     int saved=canvas.save();Path clip=new Path();clip.addCircle(100,40,22,Path.Direction.CW);canvas.clipPath(clip);p.setColor(Color.BLUE);canvas.drawRect(70,10,130,70,p);canvas.restoreToCount(saved);
     saved=canvas.saveLayerAlpha(new RectF(0,80,160,120),128);p.setColor(Color.BLACK);canvas.drawRect(0,80,160,120,p);canvas.restoreToCount(saved);
     check(bitmap.getPixel(30,30)==Color.RED,"path color");check(bitmap.getPixel(100,40)==Color.BLUE,"clip interior "+Integer.toHexString(bitmap.getPixel(100,40)));check(bitmap.getPixel(78,18)==Color.WHITE,"clip exterior");
     int gray=bitmap.getPixel(10,100)&255;check(gray>=126&&gray<=128,"layer alpha");
     Bitmap copy=bitmap.copy(Bitmap.Config.ARGB_8888,false);check(copy.getPixel(30,30)==Color.RED,"copy synchronization");copy.recycle();
     if(canvas.isHardwareAccelerated()){p.setColor(Color.WHITE);canvas.shirazPatternRipple(new float[]{80,60,100,.25f,20,160,120,80,60,70,0,0},0xff336699,0xffffffff,p);}
     p.setColor(Color.BLACK);p.setTextSize(18);canvas.drawText("GPU text",5,100,p);
     Bitmap source=Bitmap.createBitmap(4,4,Bitmap.Config.ARGB_8888);source.eraseColor(Color.RED);canvas.drawBitmap(source,0,0,null);
     source.eraseColor(Color.GREEN);canvas.drawBitmap(source,0,0,null);check(bitmap.getPixel(1,1)==Color.GREEN,"CPU image upload invalidation");
     Canvas mutable=Canvas.shirazScreen(source);
     Paint blue=new Paint();blue.setColor(Color.BLUE);
     mutable.drawRect(2,2,4,4,blue);
     canvas.drawBitmap(source,0,0,null);
     check(bitmap.getPixel(3,3)==Color.BLUE&&bitmap.getPixel(1,1)==Color.GREEN,"image promoted to render target retained original pixels");
     source.recycle();
     // Fast primitives must preserve transformed/difference clips, strokes,
     // save/restore, and a shader returning to its identity local matrix.
     saved=canvas.save();canvas.translate(8,6);
     check(canvas.clipRect(10,10,60,60),"rectangle clip nonempty");
     check(canvas.clipRect(20,20,40,40,Region.Op.DIFFERENCE),"difference clip nonempty");
     p.setColor(Color.RED);canvas.drawRect(10,10,60,60,p);
     check(bitmap.getPixel(23,21)==Color.RED,"translated rectangle interior");
     int hole=bitmap.getPixel(38,36);p.setColor(Color.GREEN);canvas.drawOval(10,10,60,60,p);
     check(bitmap.getPixel(38,36)==hole,"difference hole preserved");
     check(!canvas.clipRect(70,70,80,80),"empty clip result");canvas.restoreToCount(saved);
     p.setColor(Color.BLUE);p.setStyle(Paint.Style.STROKE);p.setStrokeWidth(4);
     canvas.drawRoundRect(80,80,120,115,8,8,p);
     check(bitmap.getPixel(100,81)==Color.BLUE,"round rectangle stroke");p.setStyle(Paint.Style.FILL);
     Bitmap tile=Bitmap.createBitmap(2,1,Bitmap.Config.ARGB_8888);tile.setPixel(0,0,Color.RED);tile.setPixel(1,0,Color.BLUE);
     BitmapShader shader=new BitmapShader(tile,Shader.TileMode.REPEAT,Shader.TileMode.CLAMP);
     Matrix local=new Matrix();local.setTranslate(1,0);shader.setLocalMatrix(local);p.setShader(shader);
     canvas.drawRect(0,110,10,115,p);check(bitmap.getPixel(0,112)==Color.BLUE,"translated shader");
     local.reset();shader.setLocalMatrix(local);canvas.drawRect(0,110,10,115,p);
     check(bitmap.getPixel(0,112)==Color.RED,"identity shader after translated shader");p.setShader(null);tile.recycle();
     p.setColor(Color.WHITE);p.setShader(new RadialGradient(130.5f,90.5f,10,Color.RED,Color.BLUE,Shader.TileMode.CLAMP));canvas.drawRect(120,80,150,110,p);
     int center=bitmap.getPixel(130,90),mid=bitmap.getPixel(135,90);check((center&255)<=1&&((center>>16)&255)>=254,"Radial center");
     check(Math.abs(((mid>>16)&255)-128)<=1&&Math.abs((mid&255)-128)<=1&&bitmap.getPixel(142,90)==Color.BLUE,"Radial midpoint and clamp");p.setShader(null);
     p.setColor(Color.WHITE);canvas.drawRect(0,116,60,120,p);
     p.setShader(new LinearGradient(0,0,30,0,Color.TRANSPARENT,Color.WHITE,Shader.TileMode.CLAMP));canvas.drawRect(0,116,30,120,p);p.setShader(null);
     android.graphics.drawable.GradientDrawable fade=new android.graphics.drawable.GradientDrawable(android.graphics.drawable.GradientDrawable.Orientation.LEFT_RIGHT,new int[]{Color.TRANSPARENT,Color.WHITE});fade.setBounds(30,116,60,120);fade.draw(canvas);
     for(int x=0;x<60;x++)check(bitmap.getPixel(x,118)==Color.WHITE,"transparent fade has no dark fringe at "+x);
     if(frame==0){
      Bitmap stateImage=Bitmap.createBitmap(80,40,Bitmap.Config.ARGB_8888);
      Canvas first=Canvas.shirazScreen(stateImage);Paint statePaint=new Paint();statePaint.setColor(Color.RED);
      first.translate(10,0);first.drawRect(0,0,10,10,statePaint);
      int stateSave=first.save();first.translate(20,0);first.drawRect(0,0,10,10,statePaint);first.restoreToCount(stateSave);
      first.drawRect(0,10,10,20,statePaint);
      check(stateImage.getPixel(15,15)==Color.RED&&stateImage.getPixel(35,15)==0,"unchanged paint restores transform");
      Canvas second=Canvas.shirazScreen(stateImage);statePaint.setColor(Color.BLUE);second.drawRect(0,20,10,30,statePaint);
      statePaint.setColor(Color.RED);first.drawRect(0,20,10,30,statePaint);
      check(stateImage.getPixel(5,25)==Color.BLUE&&stateImage.getPixel(15,25)==Color.RED,"interleaved Canvas state remains independent");
      statePaint.setShader(new LinearGradient(0,0,10,0,Color.GREEN,Color.GREEN,Shader.TileMode.CLAMP));first.drawRect(0,30,10,40,statePaint);
      statePaint.setShader(null);first.drawRect(20,30,30,40,statePaint);
      check(stateImage.getPixel(15,35)==Color.GREEN&&stateImage.getPixel(35,35)==Color.RED,"simple paint after shader clears shader");
      stateImage.recycle();

      textOrigin();
      StringBuilder longRun=new StringBuilder();for(int i=0;i<1200;i++)longRun.append("Abc ");
      String text=longRun.toString();Paint tp=new Paint(3);tp.setTextSize(18);tp.setColor(Color.BLACK);
      check(tp.measureText(text)>8192,"regression exceeds bitmap dimension limit");
      Bitmap actual=Bitmap.createBitmap(160,80,Bitmap.Config.ARGB_8888),expected=Bitmap.createBitmap(160,80,Bitmap.Config.ARGB_8888);
      for(Paint.Align align:Paint.Align.values()){
       tp.setTextAlign(align);actual.eraseColor(Color.WHITE);expected.eraseColor(Color.WHITE);
       Canvas ac=Canvas.shirazScreen(actual),ec=new Canvas(expected);
       ac.translate(7,3);ec.translate(7,3);ac.clipRect(10,0,140,60);ec.clipRect(10,0,140,60);
       ac.drawText(text,75,35,tp);ec.drawText(text,75,35,tp);
       int ink=0;for(int yy=0;yy<80;yy++)for(int xx=0;xx<160;xx++){
        int a=actual.getPixel(xx,yy),e=expected.getPixel(xx,yy);if(e!=Color.WHITE)ink++;
        check(Math.abs((a&255)-(e&255))<=2,"oversized text pixels "+align+" at "+xx+","+yy);
       }
       check(ink>20,"oversized text remains visible "+align);
      }
      actual.recycle();expected.recycle();
      Bitmap shadowBmp=Bitmap.createBitmap(200,200,Bitmap.Config.ARGB_8888);
      try{
       Canvas sc=Canvas.shirazScreen(shadowBmp);
       sc.drawColor(Color.WHITE);
       Outline roundOut=new Outline();roundOut.setRoundRect(80,80,120,120,8);roundOut.setAlpha(1f);
       sc.shirazDrawOutlineShadow(roundOut,10f,1f);
       int leftS=shadowBmp.getPixel(76,100)&255,rightS=shadowBmp.getPixel(123,100)&255;
       int topS=shadowBmp.getPixel(100,75)&255,botS=shadowBmp.getPixel(100,124)&255;
       check(leftS<255&&Math.abs(leftS-rightS)<=2,"Centered outline shadow horizontal symmetry left="+leftS+" right="+rightS);
       check(botS<topS,"Centered outline shadow directional drop top="+topS+" bot="+botS);
       check(shadowBmp.getPixel(5,5)==Color.WHITE,"Shadow bounded at far corner");

       sc.drawColor(Color.WHITE);
       int ts=sc.save();sc.translate(80,80);
       Outline localOut=new Outline();localOut.setRoundRect(0,0,40,40,8);localOut.setAlpha(1f);
       sc.shirazDrawOutlineShadow(localOut,10f,1f);
       sc.restoreToCount(ts);
       int tLeft=shadowBmp.getPixel(76,100)&255,tRight=shadowBmp.getPixel(123,100)&255;
       check(tLeft<255&&Math.abs(tLeft-tRight)<=2,"Translated outline shadow horizontal symmetry");

       sc.drawColor(Color.WHITE);
       sc.shirazDrawOutlineShadow(roundOut,10f,0.5f);
       check((shadowBmp.getPixel(100,100)&255)<255,"Translucent shadow fills interior umbra without hollow cutout");

       sc.drawColor(Color.WHITE);
       Outline rectOut=new Outline();rectOut.setRect(80,80,120,120);rectOut.setAlpha(1f);
       sc.shirazDrawOutlineShadow(rectOut,8f,1f);
       check((shadowBmp.getPixel(77,100)&255)<255,"setRect zero-radius outline casts shadow");

       Outline ovalOut=new Outline();ovalOut.setOval(70,80,130,120);ovalOut.setAlpha(1f);
       sc.shirazDrawOutlineShadow(ovalOut,8f,1f);
       Outline pathOut=new Outline();Path pathShape=new Path();pathShape.addRoundRect(new RectF(80,80,120,120),new float[]{12,12,12,12,0,0,0,0},Path.Direction.CW);pathOut.setPath(pathShape);pathOut.setAlpha(1f);
       sc.shirazDrawOutlineShadow(pathOut,8f,1f);

       sc.drawColor(Color.WHITE);
       Outline emptyOut=new Outline();emptyOut.setEmpty();
       sc.shirazDrawOutlineShadow(emptyOut,10f,1f);
       Outline zeroAlphaOut=new Outline();zeroAlphaOut.setRoundRect(80,80,120,120,8);zeroAlphaOut.setAlpha(0f);
       sc.shirazDrawOutlineShadow(zeroAlphaOut,10f,1f);
       check(shadowBmp.getPixel(100,124)==Color.WHITE,"Empty and zero-alpha outlines draw nothing");

       android.content.Context ctx=new android.content.ContextWrapper(null){public android.content.res.Resources getResources(){return android.content.res.Resources.getSystem();}public android.content.res.Resources.Theme getTheme(){return getResources().newTheme();}};
       android.view.View card=new android.view.View(ctx);
       android.graphics.drawable.GradientDrawable gd=new android.graphics.drawable.GradientDrawable();
       gd.setColor(Color.WHITE);gd.setCornerRadius(8);gd.setStroke(2,0x33000000);
       gd.setTintList(android.content.res.ColorStateList.valueOf(0xff2196f3));
       card.setBackground(gd);card.setElevation(8f);card.layout(0,0,40,40);
       sc.drawColor(Color.WHITE);ts=sc.save();sc.translate(60,40);card.shirazDrawShadow(sc);sc.restoreToCount(ts);
       int vLeft=shadowBmp.getPixel(56,60)&255,vRight=shadowBmp.getPixel(103,60)&255;
       check(vLeft<255&&Math.abs(vLeft-vRight)<=2,"View tinted GradientDrawable shadow symmetric on GPU/CPU");
      }finally{shadowBmp.recycle();}
     }
     if(frame==0&&canvas.isHardwareAccelerated()){
      Bitmap rtBmp=Bitmap.createBitmap(80,80,Bitmap.Config.ARGB_8888);
      try{
       Canvas rc=Canvas.shirazScreen(rtBmp);
       RuntimeShader rs=new RuntimeShader(
           "uniform float2 center;\n"
           +"uniform float radius;\n"
           +"uniform int mode;\n"
           +"layout(color) uniform vec4 color;\n"
           +"float4 main(float2 p) {\n"
           +"  return (mode == 1 && distance(p, center) < radius) ? color : vec4(0, 0, 1, 1);\n"
           +"}\n");
       rs.setFloatUniform("center",40f,40f);
       rs.setFloatUniform("radius",18f);
       rs.setIntUniform("mode",1);
       rs.setColorUniform("color",Color.RED);
       Paint rp=new Paint();rp.setShader(rs);
       rc.drawRect(0,0,80,80,rp);
       check(rtBmp.getPixel(40,40)==Color.RED,"GPU RuntimeShader interior pixel");
       check(rtBmp.getPixel(5,5)==Color.BLUE,"GPU RuntimeShader background pixel");
       rp.setShader(null);rp.setColor(Color.GREEN);
       rc.drawRect(0,0,20,20,rp);
       check(rtBmp.getPixel(10,10)==Color.GREEN,"GPU simple paint clears RuntimeShader");
      }finally{rtBmp.recycle();}
     }
     if(frame==0){
      Bitmap opaqueBmp=Bitmap.createBitmap(720,1150,Bitmap.Config.RGB_565);
      try{
       Canvas oc=new Canvas(opaqueBmp);
       Paint op=new Paint();op.setColor(0xff224466);
       long t0=System.nanoTime();
       for(int row=0;row<40;row++)for(int col=0;col<30;col++)
        oc.drawRect(col*24,row*28,col*24+20,row*28+24,op);
       long elapsedMs=(System.nanoTime()-t0)/1000000L;
       check(elapsedMs<5000,"RGB_565 drawRect loop must avoid O(W*H) scans: "+elapsedMs+" ms");
       int px=opaqueBmp.getPixel(10,10);
       check((px>>>24)==255,"RGB_565 drawn pixel remains opaque");
       op.setColor(0);op.setXfermode(new PorterDuffXfermode(PorterDuff.Mode.CLEAR));
       oc.drawRect(0,0,8,8,op);
       check((opaqueBmp.getPixel(2,2)>>>24)==255,"RGB_565 remains opaque after transfer clear");
      }finally{opaqueBmp.recycle();}
     }
     bitmap.shirazPostToSurface(surface);frame++;
     if(frame==4){retained[0]=bitmap;retained[1]=Bitmap.createBitmap(4,4,Bitmap.Config.ARGB_8888);Canvas.shirazScreen(retained[1]).drawColor(Color.RED);new Canvas(retained[1]).drawColor(Color.BLUE);}
     return true;
    }
    public void onKey(int a,int b,int c,int d,int e,int f,long g,long h){}
    public void onText(String s,long t){}
    public void onPointer(int a,float x,float y,int source,long t){}
   });
  }
  check(retained[0].getPixel(1,1)==Color.GREEN,"GPU shutdown readback");
  check(retained[1].getPixel(1,1)==Color.BLUE,"shutdown must not overwrite CPU mutation");
  retained[0].recycle();retained[1].recycle();
  System.out.println("GPU_CANVAS_OK");
 }
}

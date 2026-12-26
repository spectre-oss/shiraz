// SPDX-License-Identifier: GPL-3.0-only
import android.graphics.*;
public final class CanvasColorModeSmoke {
 static void pixel(Bitmap b,int x,int y,int expected){int actual=b.getPixel(x,y);if(actual!=expected)throw new AssertionError(Integer.toHexString(actual)+" != "+Integer.toHexString(expected));}
 public static void main(String[] args){
  Bitmap b=Bitmap.createBitmap(8,8,Bitmap.Config.ARGB_8888);Canvas c=new Canvas(b);
  c.drawColor(0xff123456);c.save();c.clipRect(2,2,6,6);c.translate(100,100);
  c.drawColor(0xffff0000,PorterDuff.Mode.CLEAR);pixel(b,3,3,0);pixel(b,1,1,0xff123456);
  c.drawColor(0x80402010,PorterDuff.Mode.SRC);pixel(b,3,3,0x80402010);
  c.drawColor(0xffabcdef,PorterDuff.Mode.DST);pixel(b,3,3,0x80402010);c.restore();
  c.drawColor(0xff0000ff,PorterDuff.Mode.SRC);c.drawColor(0x80ff0000,PorterDuff.Mode.SRC_OVER);pixel(b,0,0,0xff80007f);
  c.save();Path p=new Path();p.addCircle(4,4,2,Path.Direction.CW);c.clipPath(p);c.drawColor(0,PorterDuff.Mode.CLEAR);pixel(b,4,4,0);pixel(b,0,0,0xff80007f);c.restore();
  try{c.drawColor(0,(PorterDuff.Mode)null);throw new AssertionError("null mode accepted");}catch(NullPointerException expected){}
  Paint erase=new Paint(Paint.ANTI_ALIAS_FLAG);erase.setBlendMode(BlendMode.CLEAR);
  c.drawColor(Color.GREEN,BlendMode.SRC);c.save();c.clipRect(1,1,7,7);
  c.translate(2,1);c.scale(2,1);c.drawRect(-2,1,2,9,erase);
  pixel(b,0,2,Color.GREEN);pixel(b,1,1,Color.GREEN);pixel(b,1,2,0);
  pixel(b,5,6,0);pixel(b,6,6,Color.GREEN);pixel(b,5,7,Color.GREEN);
  Paint src=new Paint(erase);src.setBlendMode(BlendMode.SRC);src.setColor(0x80665544);
  c.drawRect(1,2,2,4,src);pixel(b,4,3,0x80665544);pixel(b,3,3,0);c.restore();
  c.drawColor(Color.RED,BlendMode.SRC);c.drawRect(1.5f,1,4,4,erase);
  int alpha=Color.alpha(b.getPixel(1,2));if(alpha<126||alpha>129)throw new AssertionError("fractional clear edge "+alpha);
  pixel(b,2,2,0);pixel(b,0,2,Color.RED);
  c.drawRect(-100,-100,100,100,erase);pixel(b,0,0,0);pixel(b,7,7,0);
  Bitmap mask=Bitmap.createBitmap(5,5,Bitmap.Config.ALPHA_8);
  Canvas m=new Canvas(mask);mask.eraseColor(Color.WHITE);
  m.drawRect(.125f,.125f,3.876f,3.876f,erase);
  pixel(mask,0,0,0);pixel(mask,3,3,0);pixel(mask,4,2,0xff000000);
  mask.eraseColor(Color.WHITE);
  m.drawRect(.875f,0,3.875f,4,erase);
  pixel(mask,1,2,0);
  if(Color.alpha(mask.getPixel(0,2))!=191 || Color.alpha(mask.getPixel(3,2))!=64)
   throw new AssertionError("alpha mask fractional boundaries");
  erase.setAntiAlias(false);mask.eraseColor(Color.WHITE);
  m.drawRect(.5f,.5f,3.5f,3.5f,erase);
  pixel(mask,0,0,0);pixel(mask,2,2,0);pixel(mask,3,2,0xff000000);
  m.save();m.clipRect(2,2,4,4);m.drawRect(0,0,5,5,erase);m.restore();
  pixel(mask,3,3,0);pixel(mask,4,4,0xff000000);
  mask.recycle();
  b.recycle();System.out.println("CANVAS_COLOR_MODE_OK");
 }
}

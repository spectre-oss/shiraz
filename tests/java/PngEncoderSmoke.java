// SPDX-License-Identifier: GPL-3.0-only
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import java.io.*;
public final class PngEncoderSmoke {
    static final class Stream extends ByteArrayOutputStream {
        boolean closed;
        public void close() { closed = true; }
    }
    private static void densityDrawable() {
        android.content.res.Resources resources = new android.content.res.Resources((ClassLoader)null) {
            public android.util.DisplayMetrics getDisplayMetrics() {
                android.util.DisplayMetrics m = new android.util.DisplayMetrics();
                m.densityDpi=640;
                return m;
            }
        };
        android.util.TypedValue value=new android.util.TypedValue();
        value.density=160;
        Bitmap raw=Bitmap.createBitmap(256,256,Bitmap.Config.ARGB_8888);
        raw.eraseColor(0xff336699);
        raw.setPixel(37,34,0x80660033);
        Stream stream=new Stream();
        if(!raw.compress(Bitmap.CompressFormat.PNG,100,stream)) throw new AssertionError("density encode");
        byte[] bytes=stream.toByteArray();
        Bitmap source=BitmapFactory.shirazDrawableSource(resources,value,bytes);
        Bitmap explicit=BitmapFactory.decodeResourceBytes(resources,value,bytes,null);
        if(source.getWidth()!=256 || source.isMutable() || source.getDensity()!=160
                || explicit.getWidth()!=1024 || explicit.isMutable() || explicit.getDensity()!=640)
            throw new AssertionError("drawable and explicit density");
        android.graphics.drawable.BitmapDrawable drawable=
                android.graphics.drawable.BitmapDrawable.shirazResource(resources,source);
        if(drawable.getIntrinsicWidth()!=1024 || drawable.getIntrinsicHeight()!=1024)
            throw new AssertionError("logical resource size");
        Bitmap pixels=drawable.getBitmap();
        if(pixels.isMutable() || pixels.getDensity()!=640 || !explicit.sameAs(pixels)
                || pixels!=drawable.getBitmap() || source.isRecycled())
            throw new AssertionError("materialized drawable pixels");
        drawable.setTargetDensity(320);
        if(drawable.getIntrinsicWidth()!=512) throw new AssertionError("density change");
        value.density=android.util.TypedValue.DENSITY_NONE;
        Bitmap unscaled=BitmapFactory.shirazDrawableSource(resources,value,bytes);
        if(unscaled.getDensity()!=0 || unscaled.getWidth()!=256) throw new AssertionError("nodpi");
    }
    public static void main(String[] args) throws Exception {
        densityDrawable();
        for (Bitmap.Config format : new Bitmap.Config[]{Bitmap.Config.ARGB_8888, Bitmap.Config.ALPHA_8}) {
            Bitmap original = Bitmap.createBitmap(127, 91, format);
            int state = 17;
            for (int y=0; y<91; y++) for (int x=0; x<127; x++) {
                state = state * 1664525 + 1013904223; original.setPixel(x,y,state);
            }
            Stream stream = new Stream();
            if (!original.compress(Bitmap.CompressFormat.PNG, 0, stream) || stream.closed) throw new AssertionError("stream ownership");
            byte[] png = stream.toByteArray();
            Bitmap decoded = BitmapFactory.decodeByteArray(png, 0, png.length);
            if (decoded == null || decoded.getWidth()!=127 || decoded.getHeight()!=91) throw new AssertionError("PNG shape");
            for (int y=0; y<91; y++) for (int x=0; x<127; x++)
                if (original.getPixel(x,y)!=decoded.getPixel(x,y)) throw new AssertionError("PNG pixel roundtrip");
            Stream second = new Stream(); original.compress(Bitmap.CompressFormat.PNG,100,second);
            if (!java.util.Arrays.equals(png,second.toByteArray())) throw new AssertionError("PNG quality should be ignored");
            if (original.compress(Bitmap.CompressFormat.PNG,50,new OutputStream(){public void write(int v)throws IOException{throw new IOException("full");}})) throw new AssertionError("I/O failure hidden");
            try { original.compress(Bitmap.CompressFormat.PNG,101,stream); throw new AssertionError(); } catch (IllegalArgumentException expected) {}
            if (format == Bitmap.Config.ARGB_8888) {
                Stream jpegStream = new Stream();
                if (!original.compress(Bitmap.CompressFormat.JPEG, 80, jpegStream) || jpegStream.closed) throw new AssertionError("JPEG stream ownership");
                byte[] jpeg = jpegStream.toByteArray();
                if (jpeg.length < 100 || (jpeg[0] & 255) != 0xFF || (jpeg[1] & 255) != 0xD8) throw new AssertionError("JPEG header");
                Bitmap jpegDecoded = BitmapFactory.decodeByteArray(jpeg, 0, jpeg.length);
                if (jpegDecoded == null || jpegDecoded.getWidth() != 127 || jpegDecoded.getHeight() != 91) throw new AssertionError("JPEG shape");
                jpegDecoded.recycle();
            }
            original.recycle();
            try { original.compress(Bitmap.CompressFormat.PNG,50,stream); throw new AssertionError(); } catch (IllegalStateException expected) {}
        }
        System.out.println("PNG_STREAMING_NATIVE_DECODER_ROUNDTRIP_OK");
    }
}

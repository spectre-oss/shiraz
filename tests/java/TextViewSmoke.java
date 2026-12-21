// SPDX-License-Identifier: GPL-3.0-only
public final class TextViewSmoke {
 private static int[] raster(android.graphics.Paint p,String text){
  android.graphics.Bitmap image=android.graphics.Bitmap.createBitmap(260,50,android.graphics.Bitmap.Config.ARGB_8888);
  try{
   new android.graphics.Canvas(image).drawText(text,6.25f,32,p);
   int[] out=new int[260*50];image.getPixels(out,0,260,0,0,260,50);return out;
  }finally{image.recycle();}
 }
 private static void typography(android.content.Context context){
  android.widget.TextView label=new android.widget.TextView(context);
  android.graphics.Paint p=new android.graphics.Paint(label.getPaint());
  if(!p.isAntiAlias()||!p.isSubpixelText())throw new AssertionError("Default widget text must retain fractional advances");
  p.setTextSize(17);
  String text="Only this time";
  p.setTypeface(android.graphics.Typeface.DEFAULT);
  int[] regular=raster(p,text);
  if(!p.setFontVariationSettings("'wght' 500"))throw new AssertionError("Bundled Roboto weight");
  int[] medium=raster(p,text);
  if(java.util.Arrays.equals(regular,medium))throw new AssertionError("Weight had no effect on glyph shapes");
  float advance=p.measureText(text);
  for(android.graphics.Typeface face:new android.graphics.Typeface[]{
    android.graphics.Typeface.create("sans-serif-medium",0),
    android.graphics.Typeface.create(android.graphics.Typeface.DEFAULT,500,false)}) {
   label.setTypeface(face,0);p.set(label.getPaint());p.setTextSize(17);
   if(face.getWeight()!=500||p.getFontVariationSettings()!=null||p.measureText(text)!=advance||
       !java.util.Arrays.equals(medium,raster(p,text)))throw new AssertionError("Medium face differs from 500");
   p.setFontVariationSettings("'wght' 400");
   if(!java.util.Arrays.equals(regular,raster(p,text)))throw new AssertionError("Weight override");
   p.setFontVariationSettings(null);
   if(!java.util.Arrays.equals(medium,raster(p,text)))throw new AssertionError("Clearing variation lost named weight");
  }
  p.setTypeface(android.graphics.Typeface.create("sans-serif-condensed-medium",0));
  if(p.measureText(text)>=advance)throw new AssertionError("Condensed face width");
  p.setTypeface(android.graphics.Typeface.DEFAULT);
  String mixed="Saved پیام‌های من ✨";
  float width=p.measureText(mixed);
  int[] expected=raster(p,mixed);
  p.setTypeface(android.graphics.Typeface.create("sans-serif-light",0));raster(p,mixed);
  p.setTypeface(android.graphics.Typeface.DEFAULT);
  if(width<=0||width!=p.measureText(mixed)||!java.util.Arrays.equals(expected,raster(p,mixed)))
   throw new AssertionError("Mixed-script fallback changed on font switch");
 }
 private static void cursor(android.content.Context context){
  android.widget.EditText view=new android.widget.EditText(context);view.setText("x");view.setSelection(1);view.requestFocus();
  int spec=android.view.View.MeasureSpec.makeMeasureSpec(100,android.view.View.MeasureSpec.EXACTLY);view.measure(spec,spec);view.layout(0,0,100,100);
  android.graphics.drawable.Drawable original=view.getTextCursorDrawable();if(original==null)throw new AssertionError("Default cursor");
  android.graphics.drawable.ColorDrawable custom=new android.graphics.drawable.ColorDrawable(0xff00ff00){public int getIntrinsicWidth(){return 3;}};view.setTextCursorDrawable(custom);
  android.graphics.Bitmap bitmap=android.graphics.Bitmap.createBitmap(100,100,android.graphics.Bitmap.Config.ARGB_8888);view.draw(new android.graphics.Canvas(bitmap));
  android.graphics.Rect bounds=custom.getBounds();int px=Math.max(0,Math.min(99,bounds.left)),py=Math.max(0,Math.min(99,bounds.top));if(bounds.width()!=3||bounds.height()<=0||bitmap.getPixel(px,py)!=0xff00ff00)throw new AssertionError("Custom cursor pixels and width");
  if(original.getCallback()!=null||custom.getCallback()!=view||view.getTextCursorDrawable()!=custom)throw new AssertionError("Cursor ownership");
  custom.setTintList(new android.content.res.ColorStateList(new int[][]{new int[]{16842919 /* android:state_pressed */},new int[0]},new int[]{0xffff0000,0xff00ff00}));view.setPressed(true);bitmap.eraseColor(0);view.draw(new android.graphics.Canvas(bitmap));if(bitmap.getPixel(px,py)!=0xffff0000)throw new AssertionError("Stateful cursor tint");view.setPressed(false);
  view.setTextCursorDrawable((android.graphics.drawable.Drawable)null);bitmap.eraseColor(0);view.draw(new android.graphics.Canvas(bitmap));if(bitmap.getPixel(px,py)==0xff00ff00||custom.getCallback()!=null||view.getTextCursorDrawable()!=null)throw new AssertionError("Clear cursor");
  view.setTextCursorDrawable(custom);view.setCursorVisible(false);bitmap.eraseColor(0);view.draw(new android.graphics.Canvas(bitmap));if(bitmap.getPixel(px,py)==0xff00ff00)throw new AssertionError("Hidden cursor");bitmap.recycle();
 }
 private static void repeatedText(android.content.Context context) {
  final int[] changes={0};
  android.widget.TextView label=new android.widget.TextView(context){
   protected void onTextChanged(CharSequence value,int start,int before,int count){changes[0]++;}
  };
  label.setText("North");
  int width=android.view.View.MeasureSpec.makeMeasureSpec(140,android.view.View.MeasureSpec.EXACTLY);
  label.measure(width,width);label.layout(0,0,140,140);
  int before=changes[0];android.text.Layout layout=label.getLayout();
  label.setText(new String("North"));
  if(label.isLayoutRequested()||label.getLayout()!=layout||changes[0]!=before+1)
   throw new AssertionError("Equal plain text must notify without repeating layout");
  label.setText(new android.text.SpannableString("North"));
  if(!label.isLayoutRequested())throw new AssertionError("Span changes must invalidate text layout");
  label.shirazAttachTree(android.view.ViewTreeObserver.shirazCreateWindowObserver());
  try{
   label.setVisibility(android.view.View.INVISIBLE);
   label.measure(width,width);label.layout(0,0,140,140);
   before=changes[0];
   label.setText(new android.text.SpannedString("North"));
   if(label.isLayoutRequested()||changes[0]!=before+1)
    throw new AssertionError("Repeated hidden labels should notify without a layout pass");
   android.text.SpannableString styled=new android.text.SpannableString("North");
   styled.setSpan(new android.text.style.StyleSpan(android.graphics.Typeface.BOLD),0,5,
       android.text.Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);
   label.setText(styled);
   if(!label.isLayoutRequested())throw new AssertionError("New hidden styles require layout");
   label.measure(width,width);label.layout(0,0,140,140);
   label.setText(new android.text.SpannedString("North"));
   if(!label.isLayoutRequested())throw new AssertionError("Removing hidden styles requires layout");
  }finally{label.shirazDetachTree();}
 }
 public static void main(String[] args)throws Exception{
  android.os.Looper.prepareMainLooper();
  android.content.Context context=new android.content.ContextWrapper(null){public android.content.res.Resources getResources(){return android.content.res.Resources.getSystem();}};
  typography(context);repeatedText(context);cursor(context);org.shiraz.fixture.TextViewFixture.check(context);
  android.widget.TextView hyphenation=new android.widget.TextView(context);for(int mode=0;mode<=4;mode++){hyphenation.setHyphenationFrequency(mode);if(hyphenation.getHyphenationFrequency()!=mode)throw new AssertionError("Retained hyphenation mode");}try{hyphenation.setHyphenationFrequency(5);throw new AssertionError("Unknown hyphenation mode accepted");}catch(IllegalArgumentException expected){}if(hyphenation.getHyphenationFrequency()!=4)throw new AssertionError("Invalid mode changed state");
  android.widget.TextView inline=new android.widget.TextView(context);android.text.SpannableString withImage=new android.text.SpannableString("a b");android.graphics.drawable.ColorDrawable swatch=new android.graphics.drawable.ColorDrawable(0xff00ff00);swatch.setBounds(0,0,10,10);withImage.setSpan(new android.text.style.ImageSpan(swatch),1,2,android.text.Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);inline.setText(withImage);inline.measure(android.view.View.MeasureSpec.makeMeasureSpec(300,android.view.View.MeasureSpec.AT_MOST),android.view.View.MeasureSpec.makeMeasureSpec(300,android.view.View.MeasureSpec.AT_MOST));if(inline.getMeasuredWidth()<=0||inline.getMeasuredHeight()<=0)throw new AssertionError("TextView with inline image span");
  android.widget.TextView clipped=new android.widget.TextView(context);android.text.SpannableString wide=new android.text.SpannableString("A long styled title that cannot fit on one line at all");wide.setSpan(new android.text.style.RelativeSizeSpan(1.5f),2,6,android.text.Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);wide.setSpan(new android.text.style.StyleSpan(1),8,14,android.text.Spanned.SPAN_EXCLUSIVE_EXCLUSIVE);clipped.setSingleLine(true);clipped.setEllipsize(android.text.TextUtils.TruncateAt.END);clipped.setText(wide);clipped.measure(android.view.View.MeasureSpec.makeMeasureSpec(120,android.view.View.MeasureSpec.EXACTLY),android.view.View.MeasureSpec.makeMeasureSpec(100,android.view.View.MeasureSpec.AT_MOST));if(clipped.getMeasuredWidth()!=120||clipped.getMeasuredHeight()<=0)throw new AssertionError("Ellipsized styled TextView measure");clipped.layout(0,0,clipped.getMeasuredWidth(),clipped.getMeasuredHeight());clipped.draw(new android.graphics.Canvas(android.graphics.Bitmap.createBitmap(120,100,android.graphics.Bitmap.Config.ARGB_8888)));
  android.widget.TextView linked=new android.widget.TextView(context);linked.setText("site https://osmand.net");if(!android.text.util.Linkify.addLinks(linked,android.text.util.Linkify.ALL)||!(linked.getText() instanceof android.text.Spanned)||((android.text.Spanned)linked.getText()).getSpans(0,linked.getText().length(),android.text.style.URLSpan.class).length!=1||linked.getMovementMethod()==null)throw new AssertionError("Linkify on TextView");
  android.widget.TextView automatic=new android.widget.TextView(context);automatic.setAutoLinkMask(3);automatic.setText("Visit https://example.org or mail a@example.org");if(automatic.getUrls().length!=2||automatic.getMovementMethod()==null)throw new AssertionError("Automatic web/email links");automatic.setText(automatic.getText());if(automatic.getUrls().length!=2)throw new AssertionError("Duplicate automatic spans");automatic.setText("plain replacement");if(automatic.getUrls().length!=0)throw new AssertionError("Stale automatic spans");
  android.widget.TextView inactive=new android.widget.TextView(context);inactive.setLinksClickable(false);inactive.setAutoLinkMask(1);inactive.setText("https://example.org");if(inactive.getUrls().length!=1||inactive.getMovementMethod()!=null)throw new AssertionError("linksClickable false");
  String apk=System.getenv("SHIRAZ_TEST_TEXT_APK");if(apk!=null){final android.content.res.Resources resources=android.content.res.Resources.shirazOpen(apk,720,1280);android.content.Context app=new android.content.ContextWrapper(null){public android.content.res.Resources getResources(){return resources;}public android.content.res.Resources.Theme getTheme(){android.content.res.Resources.Theme theme=resources.newTheme();theme.applyStyle(0x7f1402b4,true);return theme;}};
   android.content.res.XmlResourceParser xml=resources.getLayout(0x7f0d004c);int count=0;try{while(xml.next()!=org.xmlpull.v1.XmlPullParser.END_DOCUMENT){if(xml.getEventType()==org.xmlpull.v1.XmlPullParser.START_TAG&&xml.getAttributeIntValue("http://schemas.android.com/apk/res/android","autoLink",0)!=0){android.widget.TextView v=new android.widget.TextView(app,xml);v.setText("Visit https://example.org");if(v.getAutoLinkMask()==0||v.getUrls().length==0)throw new AssertionError("Actual chat XML autoLink");count++;}}if(count==0)throw new AssertionError("Actual failing XML node not exercised");}finally{xml.close();resources.shirazClose();}
  }
  android.widget.TextView hintView=new android.widget.TextView(context);hintView.setHint("Message");hintView.measure(1073741924,1073741864);hintView.layout(0,0,100,40);hintView.setTextSize(android.util.TypedValue.COMPLEX_UNIT_PX,hintView.getTextSize());hintView.setMaxLines(hintView.getMaxLines());hintView.setHint(new String("Message"));if(hintView.isLayoutRequested())throw new AssertionError("Unchanged hint requested another layout");hintView.setHint("New hint");if(!hintView.isLayoutRequested())throw new AssertionError("Changed hint did not request layout");
  android.widget.TextView text=new android.widget.TextView(context);if(text.getLayout()!=null)throw new AssertionError("Layout exists before measurement");text.setText("Map route\nSecond line");
  int exact=android.view.View.MeasureSpec.EXACTLY,loose=android.view.View.MeasureSpec.AT_MOST;
  text.measure(android.view.View.MeasureSpec.makeMeasureSpec(300,exact),android.view.View.MeasureSpec.makeMeasureSpec(300,loose));android.text.Layout first=text.getLayout();
  if(first==null||first.getLineCount()!=2||first.getLineStart(1)!=10||first.getLineEnd(1)!=21||first.getLineWidth(0)<=0||first.getLineBaseline(0)!=text.getBaseline()-text.getCompoundPaddingTop())throw new AssertionError("Measured line metadata");
  float width=first.getLineWidth(0);text.measure(android.view.View.MeasureSpec.makeMeasureSpec(300,exact),android.view.View.MeasureSpec.makeMeasureSpec(300,loose));if(text.getLayout()!=first)throw new AssertionError("Unchanged measurement replaces layout");
  text.setTextSize(30);if(text.getLayout()!=null)throw new AssertionError("Metric changes leave stale layout");text.measure(android.view.View.MeasureSpec.makeMeasureSpec(300,exact),android.view.View.MeasureSpec.makeMeasureSpec(300,loose));if(text.getLayout().getLineWidth(0)<=width||first.getLineWidth(0)!=width)throw new AssertionError("Remeasure widths and old snapshot");
  text.setGravity(android.view.Gravity.RIGHT);if(text.getLayout()!=null)throw new AssertionError("Gravity leaves stale alignment");text.measure(android.view.View.MeasureSpec.makeMeasureSpec(300,exact),android.view.View.MeasureSpec.makeMeasureSpec(300,loose));if(text.getLayout().getAlignment()!=android.text.Layout.Alignment.ALIGN_OPPOSITE)throw new AssertionError("Gravity alignment metadata");
  android.widget.TextView marquee=new android.widget.TextView(context);marquee.setSingleLine(true);marquee.setEllipsize(android.text.TextUtils.TruncateAt.MARQUEE);marquee.setText("Settings");marquee.setSelected(true);
  marquee.measure(android.view.View.MeasureSpec.makeMeasureSpec(300,exact),android.view.View.MeasureSpec.makeMeasureSpec(100,loose));
  if(marquee.getEllipsize()!=android.text.TextUtils.TruncateAt.MARQUEE||marquee.getLayout().getLineCount()!=1||marquee.getLayout().getLineWidth(0)<=0)throw new AssertionError("Fitting marquee lost text");
  try{marquee.measure(android.view.View.MeasureSpec.makeMeasureSpec(8,exact),android.view.View.MeasureSpec.makeMeasureSpec(100,loose));throw new AssertionError("Overflowing marquee silently accepted");}catch(UnsupportedOperationException expected){}
  marquee.setSelected(false);marquee.measure(android.view.View.MeasureSpec.makeMeasureSpec(40,exact),android.view.View.MeasureSpec.makeMeasureSpec(100,loose));if(marquee.getLayout().getLineWidth(0)>40)throw new AssertionError("Inactive marquee not ellipsized");
  android.widget.TextView endSmall=new android.widget.TextView(context);endSmall.setSingleLine(true);endSmall.setEllipsize(android.text.TextUtils.TruncateAt.END_SMALL);endSmall.setText("Settings");endSmall.measure(android.view.View.MeasureSpec.makeMeasureSpec(40,exact),android.view.View.MeasureSpec.makeMeasureSpec(100,loose));
  marquee.layout(0,0,40,40);endSmall.layout(0,0,40,40);android.graphics.Bitmap ma=android.graphics.Bitmap.createBitmap(40,40,android.graphics.Bitmap.Config.ARGB_8888),mb=android.graphics.Bitmap.createBitmap(40,40,android.graphics.Bitmap.Config.ARGB_8888);marquee.draw(new android.graphics.Canvas(ma));endSmall.draw(new android.graphics.Canvas(mb));for(int y=0;y<40;y++)for(int x=0;x<40;x++)if(ma.getPixel(x,y)!=mb.getPixel(x,y))throw new AssertionError("Inactive marquee pixels differ from END_SMALL");ma.recycle();mb.recycle();
  if(android.view.ViewConfiguration.get(context).isFadingMarqueeEnabled())throw new AssertionError("Unsupported marquee fading advertised");
  marquee.setSelected(true);try{marquee.measure(android.view.View.MeasureSpec.makeMeasureSpec(40,exact),android.view.View.MeasureSpec.makeMeasureSpec(100,loose));throw new AssertionError("Selection reused inactive marquee layout");}catch(UnsupportedOperationException expected){}
  marquee.measure(android.view.View.MeasureSpec.makeMeasureSpec(300,exact),android.view.View.MeasureSpec.makeMeasureSpec(100,loose));if(marquee.getLayout()==null)throw new AssertionError("Marquee failed to recover after resize");
  text.setText("A longer line that should wrap at the narrow width");text.measure(android.view.View.MeasureSpec.makeMeasureSpec(50,exact),android.view.View.MeasureSpec.makeMeasureSpec(500,loose));if(text.getLayout().getLineCount()<2||text.getLayout().getWidth()!=50)throw new AssertionError("Narrow layout wrapping");
 }
}

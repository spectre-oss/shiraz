// SPDX-License-Identifier: GPL-3.0-only
/** Direct VM coverage, independent of unrelated APK fixture services. */
public final class LayoutSmoke {
 private static final class CountingPaint extends android.text.TextPaint {
  int measured,maxProbe;
  @Override public float measureText(String value){
   measured+=value.length();maxProbe=Math.max(maxProbe,value.length());return value.length();
  }
 }
 private static void wrapping(){
  CountingPaint paint=new CountingPaint();
  StringBuilder source=new StringBuilder();
  for(int i=0;i<800;i++)source.append("word ");
  String text=source.toString();
  android.text.StaticLayout lines=android.text.StaticLayout.Builder.obtain(text,0,text.length(),paint,22).build();
  if(lines.getLineCount()!=200)throw new AssertionError("Long paragraph width");
  for(int i=0;i<200;i++)if(lines.getLineStart(i)!=i*20||lines.getLineWidth(i)!=20)throw new AssertionError("Wrapped word boundaries");
  if(paint.maxProbe>64||paint.measured>text.length()*14)throw new AssertionError("Repeated suffix shaping");
  paint.measured=paint.maxProbe=0;
  lines=android.text.StaticLayout.Builder.obtain(text,0,text.length(),paint,64).setMaxLines(2).build();
  if(lines.getLineStart(1)!=60||paint.maxProbe>128||paint.measured>2*64*14)
   throw new AssertionError("Short preview of long paragraph "+lines.getLineStart(1)+"/"+paint.maxProbe+"/"+paint.measured);
  paint.measured=paint.maxProbe=0;
  lines=android.text.StaticLayout.Builder.obtain(text,0,500,paint,0).build();
  if(lines.getLineCount()!=500||paint.maxProbe!=1||paint.measured>1000)throw new AssertionError("Narrow layout shaping");
  String mixed="A\u0301\ud83c\udf0d\n\u0628\u0628\n";
  lines=android.text.StaticLayout.Builder.obtain(mixed,0,mixed.length(),paint,1).build();
  if(lines.getLineStart(1)!=2||lines.getLineStart(2)!=5||lines.getParagraphDirection(2)!=-1
      ||lines.getLineStart(lines.getLineCount()-1)!=mixed.length())throw new AssertionError("Cluster or paragraph split");
 }
 public static void main(String[] args){
  org.shiraz.fixture.BoringLayoutFixture.check();
  org.shiraz.fixture.StaticLayoutFixture.check();
  wrapping();
  android.text.TextPaint paint=new android.text.TextPaint();paint.setTextSize(20);
  android.text.SpannableString text=new android.text.SpannableString("center\nnormal");
  text.setSpan(new android.text.style.AlignmentSpan.Standard(android.text.Layout.Alignment.ALIGN_CENTER),0,7,android.text.Spanned.SPAN_PARAGRAPH);
  android.text.StaticLayout layout=new android.text.StaticLayout(text,paint,300,android.text.Layout.Alignment.ALIGN_NORMAL,1,0,false);
  if(layout.getParagraphAlignment(0)!=android.text.Layout.Alignment.ALIGN_CENTER||layout.getParagraphAlignment(1)!=android.text.Layout.Alignment.ALIGN_NORMAL)throw new AssertionError("paragraph alignment span boundaries");
  if(layout.getLineLeft(0)<=0||layout.getLineLeft(1)!=0)throw new AssertionError("paragraph horizontal alignment");
  android.graphics.Rect bounds=new android.graphics.Rect();
  for(int line=0;line<layout.getLineCount();line++){
   int baseline=layout.getLineBounds(line,bounds);
   if(bounds.left!=0||bounds.right!=300||bounds.top!=layout.getLineTop(line)||bounds.bottom!=layout.getLineTop(line+1)||baseline!=layout.getLineBaseline(line)||layout.getLineBounds(line,null)!=baseline)throw new AssertionError("full-width line bounds and optional output");
  }
  System.out.println("LAYOUT_GEOMETRY_REPLACEMENT_OK");
 }
}

// SPDX-License-Identifier: GPL-3.0-only
package android.widget;
import android.content.Context;
import android.content.res.ColorStateList;
import android.graphics.Canvas;
import android.graphics.drawable.Drawable;
import android.graphics.Paint;
import android.graphics.Typeface;
import android.text.TextPaint;
import android.text.*;
import android.util.AttributeSet;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import java.util.ArrayList;

/** Software text widget. Visual glyph clusters are shared with native shaping. */
public class TextView extends View {
    public static final int AUTO_SIZE_TEXT_TYPE_NONE=0,AUTO_SIZE_TEXT_TYPE_UNIFORM=1;
    private int autoSizeType,autoSizeMin=-1,autoSizeMax=-1,autoSizeStep=-1;
    private int[] autoSizes=new int[0];
    public int getAutoSizeTextType(){return autoSizeType;}
    public int getAutoSizeMinTextSize(){return autoSizeMin;}
    public int getAutoSizeMaxTextSize(){return autoSizeMax;}
    public int getAutoSizeStepGranularity(){return autoSizeStep;}
    public int[] getAutoSizeTextAvailableSizes(){return autoSizes.clone();}
    public void setAutoSizeTextTypeWithDefaults(int type){
        if(type==AUTO_SIZE_TEXT_TYPE_NONE){autoSizeType=0;autoSizeMin=autoSizeMax=autoSizeStep=-1;autoSizes=new int[0];changed();}
        else if(type==AUTO_SIZE_TEXT_TYPE_UNIFORM)setAutoSizeTextTypeUniformWithConfiguration(12,112,1,TypedValue.COMPLEX_UNIT_SP);
        else throw new IllegalArgumentException("Auto-size type");
    }
    public void setAutoSizeTextTypeUniformWithConfiguration(int min,int max,int step,int unit){
        int low=Math.round(TypedValue.applyDimension(unit,min,getResources().getDisplayMetrics())),high=Math.round(TypedValue.applyDimension(unit,max,getResources().getDisplayMetrics())),stride=Math.round(TypedValue.applyDimension(unit,step,getResources().getDisplayMetrics()));
        if(low<=0||high<=low||stride<=0||(high-low)/stride>10000)throw new IllegalArgumentException("Auto-size range");
        int[] sizes=new int[(high-low)/stride+1];for(int i=0;i<sizes.length;i++)sizes[i]=low+i*stride;
        autoSizes=sizes;autoSizeType=1;autoSizeMin=low;autoSizeMax=high;autoSizeStep=stride;changed();
    }
    public void setAutoSizeTextTypeUniformWithPresetSizes(int[] sizes,int unit){
        if(sizes==null)throw new NullPointerException("sizes");if(sizes.length>10000)throw new IllegalArgumentException("Auto-size count");
        java.util.TreeSet<Integer> sorted=new java.util.TreeSet<Integer>();for(int size:sizes){int px=Math.round(TypedValue.applyDimension(unit,size,getResources().getDisplayMetrics()));if(px>0)sorted.add(px);}
        if(sorted.isEmpty())throw new IllegalArgumentException("No positive auto-size values");
        autoSizes=new int[sorted.size()];int at=0;for(int size:sorted)autoSizes[at++]=size;
        autoSizeType=1;autoSizeMin=autoSizes[0];autoSizeMax=autoSizes[autoSizes.length-1];autoSizeStep=-1;changed();
    }
    private void autoSizeForBounds(int widthSpec,int heightSpec){
        if(autoSizeType==0||autoSizes.length==0||this instanceof EditText||MeasureSpec.getMode(widthSpec)==MeasureSpec.UNSPECIFIED)return;
        int width=Math.max(1,MeasureSpec.getSize(widthSpec)-getCompoundPaddingLeft()-getCompoundPaddingRight());
        int height=MeasureSpec.getMode(heightSpec)==MeasureSpec.UNSPECIFIED?Integer.MAX_VALUE:Math.max(1,MeasureSpec.getSize(heightSpec)-getCompoundPaddingTop()-getCompoundPaddingBottom());
        int low=0,high=autoSizes.length-1,best=0;TextUtils.TruncateAt saved=ellipsize;ellipsize=null;
        try{while(low<=high){int middle=(low+high)>>>1;paint.setTextSize(autoSizes[middle]);layoutWidth=-1;ensure(width);boolean fits=lines.size()<=maxLines&&contentHeight<=height;for(int i=0;i<advances.size();i++)if(advances.get(i)+bulletMargins.get(i)>width)fits=false;if(fits){best=middle;low=middle+1;}else high=middle-1;}}
        finally{ellipsize=saved;paint.setTextSize(autoSizes[best]);layoutWidth=-1;}
    }
    private boolean showSoftInputOnFocus=true;
    public void setShowSoftInputOnFocus(boolean value){showSoftInputOnFocus=value;}
    public boolean getShowSoftInputOnFocus(){return showSoftInputOnFocus;}

    private boolean freezesText;
    public void setFreezesText(boolean value){freezesText=value;}
    public boolean getFreezesText(){return freezesText;}
    /** In-process text snapshot; transient buffer observers are not copied. */
    public static class SavedState extends View.BaseSavedState {
        private final CharSequence text;private final int start,end;
        private SavedState(android.os.Parcelable parent,CharSequence text,int start,int end){super(parent);this.text=text;this.start=start;this.end=end;}

        private SavedState(android.os.Parcel in, ClassLoader loader) {
            super(in, loader);
            text = android.text.TextUtils.CHAR_SEQUENCE_CREATOR.createFromParcel(in);
            start = in.readInt();
            end = in.readInt();
        }

        @Override public void writeToParcel(android.os.Parcel out, int flags) {
            super.writeToParcel(out, flags);
            android.text.TextUtils.writeToParcel(text, out, flags);
            out.writeInt(start);
            out.writeInt(end);
        }

        public static final android.os.Parcelable.ClassLoaderCreator<SavedState> CREATOR =
                new android.os.Parcelable.ClassLoaderCreator<SavedState>() {
            @Override public SavedState createFromParcel(android.os.Parcel in, ClassLoader loader) {
                return new SavedState(in, loader);
            }
            @Override public SavedState createFromParcel(android.os.Parcel in) {
                return new SavedState(in, null);
            }
            @Override public SavedState[] newArray(int size) { return new SavedState[size]; }
        };
    }
    @Override public android.os.Parcelable onSaveInstanceState(){
        android.os.Parcelable parent=super.onSaveInstanceState();int start=getSelectionStart(),end=getSelectionEnd();
        if(!getFreezesText()&&start<0&&end<0)return parent;
        CharSequence snapshot=null;if(getFreezesText())snapshot=text instanceof Spanned?new SpannedString(new SpannableStringBuilder(text)):text.toString();
        return new SavedState(parent,snapshot,start,end);
    }
    @Override public void onRestoreInstanceState(android.os.Parcelable state){
        if(!(state instanceof SavedState)){super.onRestoreInstanceState(state);return;}
        SavedState saved=(SavedState)state;super.onRestoreInstanceState(saved.getSuperState());if(saved.text!=null)setText(saved.text);
        if(text instanceof Spannable&&saved.start>=0&&saved.end>=0&&saved.start<=text.length()&&saved.end<=text.length())Selection.setSelection((Spannable)text,saved.start,saved.end);
    }
    public enum BufferType { NORMAL, SPANNABLE, EDITABLE }
    // Keep HarfBuzz's fractional advances between letters at small UI sizes.
    private final TextPaint paint=new TextPaint(Paint.ANTI_ALIAS_FLAG | Paint.SUBPIXEL_TEXT_FLAG);
    private CharSequence text="";
    private BufferType bufferType=BufferType.NORMAL;
    private Editable.Factory editableFactory=Editable.Factory.getInstance();
    private Spannable.Factory spannableFactory=Spannable.Factory.getInstance();
    public final void setEditableFactory(Editable.Factory factory){if(factory==null)throw new NullPointerException("editable factory");editableFactory=factory;setText(text);}
    public final void setSpannableFactory(Spannable.Factory factory){if(factory==null)throw new NullPointerException("spannable factory");spannableFactory=factory;setText(text);}

    private String hint;
    private final ArrayList<TextWatcher> watchers=new ArrayList<TextWatcher>();
    private InputFilter[] filters=new InputFilter[0];
    private BufferObserver observer;
    private android.text.method.TransformationMethod transformation;
    private Layout measuredLayout;
    public final Layout getLayout(){return measuredLayout;}
    private static final class MeasuredLayout extends Layout {
        ArrayList<byte[]> levels;ArrayList<Integer> bases;int[] tops,baselines,margins;int alignmentMode;
        public int getParagraphDirection(int line){return bases.get(line)==0?DIR_LEFT_TO_RIGHT:DIR_RIGHT_TO_LEFT;}
        public Directions getLineDirections(int line){return new Directions(shiraz.runtime.TextGeometry.directions(levels.get(line)));}
        final int[] starts;final float[] widths;final int baseline,step,height;
        int[][] ellipses;
        @Override public int getEllipsisStart(int line) {
            index(line,false);
            return ellipses==null||ellipses[line]==null?0:ellipses[line][0];
        }
        @Override public int getEllipsisCount(int line) {
            index(line,false);
            return ellipses==null||ellipses[line]==null?0:ellipses[line][1]-ellipses[line][0];
        }
        int sourceOffset(int line,int hit) {
            // A drawn ellipsis is one glyph replacing a range of source UTF-16 offsets.
            int[] range=ellipses==null?null:ellipses[line];
            if(range!=null&&hit>range[0])hit+=range[1]-range[0]-1;
            return starts[line]+hit;
        }
        MeasuredLayout(CharSequence text,TextPaint paint,int width,Alignment alignment,float mult,float add,int[] starts,float[] widths,int baseline,int step,int height){super(text,paint,width,alignment,mult,add);this.starts=starts;this.widths=widths;this.baseline=baseline;this.step=step;this.height=height;}
        private void index(int line,boolean end){if(line<0||line>(end?widths.length:widths.length-1))throw new IndexOutOfBoundsException("Layout line");}
        public int getLineCount(){return widths.length;}
        public int getLineTop(int line){index(line,true);return tops!=null?tops[line]:line==widths.length?height:line*step;}
        public int getLineDescent(int line){index(line,false);return getLineTop(line+1)-(baselines!=null?baselines[line]:baseline+line*step);}
        public int getLineStart(int line){index(line,true);return starts[line];}
        public float getLineWidth(int line){index(line,false);return widths[line];}
        public float getLineLeft(int line){index(line,false);int margin=margins==null?0:margins[line];boolean rtl=bases!=null&&bases.get(line)!=0;float left=rtl?0:margin,right=rtl?margin:0;boolean alignRight=alignmentMode==1||alignmentMode==3&&rtl||alignmentMode==4&&!rtl;return alignmentMode==2?left+(getWidth()-left-right-widths[line])/2:alignRight?getWidth()-right-widths[line]:left;}
        public float getLineRight(int line){return getLineLeft(line)+widths[line];}
    }
    private String layoutText;
    private TextUtils.TruncateAt ellipsize;
    private int breakStrategy;
    private java.util.Locale layoutLocale;
    private ColorStateList colors=ColorStateList.valueOf(0xff000000),hintColors=ColorStateList.valueOf(0xff808080);
    private boolean minHeightPixels,maxHeightPixels;private int textMinHeight,textMaxHeight=Integer.MAX_VALUE;
    private int gravity=Gravity.TOP|Gravity.START,minLines=0,maxLines=Integer.MAX_VALUE;
    private boolean singleLine,includePadding=true;
    private int textMinWidth=0,textMaxWidth=Integer.MAX_VALUE;
    private boolean minWidthEms,maxWidthEms;
    private float spacingAdd,spacingMult=1;
    private final ArrayList<String> lines=new ArrayList<String>();
    private final ArrayList<Integer> lineStarts=new ArrayList<Integer>();
    private int renderOffset;
    private boolean cursorVisible=true;
    private Drawable cursorDrawable=new android.graphics.drawable.ColorDrawable(0xff000000);
    private boolean defaultCursorDrawable=true;
    private int inputType=this instanceof EditText?InputType.TYPE_CLASS_TEXT|InputType.TYPE_TEXT_FLAG_MULTI_LINE:InputType.TYPE_NULL;
    private android.text.method.KeyListener keyListener=this instanceof EditText?new shiraz.runtime.TextKeyListener(inputType):null;
    public final android.text.method.KeyListener getKeyListener(){return keyListener;}
    public void setKeyListener(android.text.method.KeyListener value){
        int type=value==null?InputType.TYPE_NULL:value.getInputType();
        if((type&InputType.TYPE_MASK_CLASS)==InputType.TYPE_CLASS_TEXT)type=singleLine?type&~InputType.TYPE_TEXT_FLAG_MULTI_LINE:type|InputType.TYPE_TEXT_FLAG_MULTI_LINE;
        keyListener=value;inputType=type;if(value!=null&&!(text instanceof Editable))setText(text,bufferType);if(text instanceof Editable)configureFilters((Editable)text);
        boolean active=value!=null||movement!=null;setFocusable(active);setClickable(active);setLongClickable(active);
    }
    @Override public boolean onCheckIsTextEditor(){return inputType!=InputType.TYPE_NULL;}
    private int batchEditDepth;
    public void beginBatchEdit(){batchEditDepth++;}
    public void endBatchEdit(){if(batchEditDepth>0)batchEditDepth--;}
    private final class ShirazEditableInputConnection extends android.view.inputmethod.BaseInputConnection {
        ShirazEditableInputConnection(TextView view){super(view,true);}
        @Override public Editable getEditable(){return TextView.this.getEditableText();}
        @Override public boolean beginBatchEdit(){if(getEditable()==null)return false;TextView.this.beginBatchEdit();return true;}
        @Override public boolean endBatchEdit(){if(getEditable()==null)return false;TextView.this.endBatchEdit();return true;}
        @Override public boolean commitText(CharSequence newText,int newCursorPosition){
            if(!isEnabled()||!shirazAcceptsTextInput())return false;
            if(newText==null)newText="";
            if(singleLine&&"\n".contentEquals(newText)){
                if((imeOptions&android.view.inputmethod.EditorInfo.IME_FLAG_NO_ENTER_ACTION)==0&&editorActionListener!=null){
                    onEditorAction(imeOptions&android.view.inputmethod.EditorInfo.IME_MASK_ACTION);
                }
                return true;
            }
            return super.commitText(newText,newCursorPosition);
        }
        @Override public boolean setComposingText(CharSequence newText,int newCursorPosition){
            if(!isEnabled()||!shirazAcceptsTextInput())return false;
            return super.setComposingText(newText==null?"":newText,newCursorPosition);
        }
        @Override public boolean deleteSurroundingText(int beforeLength,int afterLength){
            if(!isEnabled()||!shirazAcceptsTextInput())return false;
            return super.deleteSurroundingText(beforeLength,afterLength);
        }
        @Override public boolean deleteSurroundingTextInCodePoints(int beforeLength,int afterLength){
            if(!isEnabled()||!shirazAcceptsTextInput())return false;
            return super.deleteSurroundingTextInCodePoints(beforeLength,afterLength);
        }
        @Override public boolean finishComposingText(){
            if(!isEnabled()||!shirazAcceptsTextInput())return false;
            return super.finishComposingText();
        }
        @Override public boolean performEditorAction(int actionCode){
            TextView.this.onEditorAction(actionCode);
            return true;
        }
        @Override public boolean sendKeyEvent(android.view.KeyEvent event){
            return event!=null&&isEnabled()&&dispatchKeyEvent(event);
        }
    }
    @Override public android.view.inputmethod.InputConnection onCreateInputConnection(android.view.inputmethod.EditorInfo outAttrs){
        if(!onCheckIsTextEditor()||!isEnabled())return null;
        if(!(text instanceof Editable))setText(text,BufferType.EDITABLE);
        if(outAttrs!=null){
            outAttrs.inputType=inputType;
            outAttrs.imeOptions=imeOptions;
            outAttrs.privateImeOptions=privateImeOptions;
            outAttrs.actionLabel=imeActionLabel;
            outAttrs.actionId=imeActionId;
            outAttrs.hintText=hint;
            outAttrs.hintLocales=imeHintLocales;
            try{outAttrs.packageName=getContext()!=null?getContext().getPackageName():null;}catch(IllegalStateException unattached){outAttrs.packageName=null;}
            outAttrs.initialSelStart=getSelectionStart();
            outAttrs.initialSelEnd=getSelectionEnd();
            outAttrs.initialCapsMode=0;
            if((inputType&InputType.TYPE_MASK_CLASS)==InputType.TYPE_CLASS_TEXT&&outAttrs.initialSelStart>=0){
                int a=Math.min(outAttrs.initialSelStart,outAttrs.initialSelEnd);
                int b=Math.max(outAttrs.initialSelStart,outAttrs.initialSelEnd);
                if(a>=0&&b<=text.length())outAttrs.initialCapsMode=TextUtils.getCapsMode(text,a,inputType);
            }
        }
        return new ShirazEditableInputConnection(this);
    }
    private boolean editorEnterDown;
    private static boolean isEnterKey(int code){return code==android.view.KeyEvent.KEYCODE_ENTER||code==android.view.KeyEvent.KEYCODE_NUMPAD_ENTER;}
    @Override public boolean onKeyMultiple(int code,int count,android.view.KeyEvent event){if(isEnabled()&&isFocused()&&keyListener!=null&&text instanceof Editable&&keyListener.onKeyOther(this,(Editable)text,event))return true;return super.onKeyMultiple(code,count,event);}
    @Override public boolean onKeyDown(int code,android.view.KeyEvent event){
        if(!isEnabled()||!isFocused()||keyListener==null||!(text instanceof Editable))return super.onKeyDown(code,event);
        if(isEnterKey(code)&&event.hasNoModifiers()){
            if(shirazEditorActionKey(event)){editorEnterDown=true;return true;}
            if((event.getFlags()&android.view.KeyEvent.FLAG_EDITOR_ACTION)!=0)return true;
        }
        return keyListener!=null&&text instanceof Editable&&keyListener.onKeyDown(this,(Editable)text,code,event)||super.onKeyDown(code,event);
    }
    @Override public boolean onKeyUp(int code,android.view.KeyEvent event){
        if(isEnterKey(code)&&editorEnterDown){editorEnterDown=false;if(isEnabled()&&isFocused()&&!event.isCanceled()&&event.hasNoModifiers()&&shirazEditorActionKey(event))return true;}
        if(isEnabled()&&isFocused()&&keyListener!=null&&text instanceof Editable&&keyListener.onKeyUp(this,(Editable)text,code,event))return true;return super.onKeyUp(code,event);
    }

    private int imeOptions,imeActionId;private CharSequence imeActionLabel;private String privateImeOptions;private android.os.LocaleList imeHintLocales;private OnEditorActionListener editorActionListener;
    public interface OnEditorActionListener {boolean onEditorAction(TextView view,int actionId,android.view.KeyEvent event);}
    public int getInputType(){return inputType;}
    /** Mutable spans, selection and editing can change independently of the view geometry. */
    public final boolean shirazCanCacheLabel(){
        return text instanceof String && !textSelectable && inputType==InputType.TYPE_NULL
                && !(this instanceof EditText) && (hint==null || hint instanceof String);
    }
    public void setRawInputType(int value){inputType=value;}
    public void setInputType(int value){
        int kind=value&InputType.TYPE_MASK_CLASS,variation=value&InputType.TYPE_MASK_VARIATION;
        boolean masksText=kind==InputType.TYPE_CLASS_NUMBER ? variation==InputType.TYPE_NUMBER_VARIATION_PASSWORD
                : kind==InputType.TYPE_CLASS_TEXT&&(variation==InputType.TYPE_TEXT_VARIATION_PASSWORD||variation==InputType.TYPE_TEXT_VARIATION_WEB_PASSWORD);
        // Android treats flag-only input types as text while retaining the caller's bits.
        if(kind==0&&value!=0)kind=InputType.TYPE_CLASS_TEXT;
        boolean numeric=kind==InputType.TYPE_CLASS_NUMBER,phone=kind==InputType.TYPE_CLASS_PHONE;
        if(value!=0&&!numeric&&!phone&&(kind!=InputType.TYPE_CLASS_TEXT||(variation&15)!=0||variation>0xe0||(value&~0xff0ff)!=0))throw new UnsupportedOperationException("Input type requires an unsupported key listener");
        inputType=value;keyListener=value==0?null:phone?android.text.method.DialerKeyListener.getInstance():numeric?android.text.method.DigitsKeyListener.getInstance((value&InputType.TYPE_NUMBER_FLAG_SIGNED)!=0,(value&InputType.TYPE_NUMBER_FLAG_DECIMAL)!=0):new shiraz.runtime.TextKeyListener(value);if(text instanceof Editable)configureFilters((Editable)text);
        if(value!=0){if(!(text instanceof Editable))setText(text,BufferType.EDITABLE);setSingleLine(numeric||phone||(value&InputType.TYPE_TEXT_FLAG_MULTI_LINE)==0);}
        if(masksText)setTransformationMethod(android.text.method.PasswordTransformationMethod.getInstance());else if(transformation instanceof android.text.method.PasswordTransformationMethod)setTransformationMethod(null);
    }
    protected final boolean shirazAcceptsTextInput(){return keyListener!=null;}
    public int getImeOptions(){return imeOptions;}
    public void setImeOptions(int value){if((value&255)>7)throw new IllegalArgumentException("IME action");imeOptions=value;}
    public void setPrivateImeOptions(String type){privateImeOptions=type;}
    public String getPrivateImeOptions(){return privateImeOptions;}
    public void setImeHintLocales(android.os.LocaleList hintLocales){imeHintLocales=hintLocales;}
    public android.os.LocaleList getImeHintLocales(){return imeHintLocales;}
    public void setImeActionLabel(CharSequence label,int id){imeActionLabel=label;imeActionId=id;}
    public CharSequence getImeActionLabel(){return imeActionLabel;}public int getImeActionId(){return imeActionId;}
    public void setOnEditorActionListener(OnEditorActionListener listener){editorActionListener=listener;}
    protected final boolean shirazEditorActionKey(android.view.KeyEvent event){
        if(editorActionListener==null)return false;
        if(event!=null&&(imeOptions&android.view.inputmethod.EditorInfo.IME_FLAG_NO_ENTER_ACTION)!=0&&(event.getFlags()&android.view.KeyEvent.FLAG_EDITOR_ACTION)==0)return false;
        return editorActionListener.onEditorAction(this,android.view.inputmethod.EditorInfo.IME_NULL,event);
    }
    public boolean onTextContextMenuItem(int id){
        if(!(text instanceof Spannable))return false;
        int start=getSelectionStart(),end=getSelectionEnd();
        if(start<0||end<0){start=0;end=text.length();}
        int min=Math.min(start,end),max=Math.max(start,end);
        if(id==0x0102001f){Selection.setSelection((Spannable)text,0,text.length());return true;}
        android.content.ClipboardManager cm=null;
        if(getContext()!=null){
            try{
                Object svc=getContext().getSystemService(Context.CLIPBOARD_SERVICE);
                if(svc instanceof android.content.ClipboardManager)cm=(android.content.ClipboardManager)svc;
            }catch(IllegalStateException unattached){}
        }
        if(id==0x01020020){
            if(!(text instanceof Editable)||!isEnabled()||!shirazAcceptsTextInput()||min>=max||cm==null)return false;
            cm.setPrimaryClip(android.content.ClipData.newPlainText(null,text.subSequence(min,max)));
            ((Editable)text).delete(min,max);Selection.setSelection((Editable)text,min);
            return true;
        }
        if(id==0x01020021){
            if(min>=max||cm==null)return false;
            cm.setPrimaryClip(android.content.ClipData.newPlainText(null,text.subSequence(min,max)));
            return true;
        }
        if(id==0x01020022||id==0x01020031){
            if(!(text instanceof Editable)||!isEnabled()||!shirazAcceptsTextInput()||cm==null)return false;
            CharSequence clip=cm.getText();
            if(clip==null)return false;
            String value=clip.toString();
            ((Editable)text).replace(min,max,value);
            Selection.setSelection((Editable)text,Math.min(((Editable)text).length(),min+value.length()));
            return true;
        }
        return false;
    }
    public void onEditorAction(int action){
        if(editorActionListener!=null&&editorActionListener.onEditorAction(this,action,null))return;
        if(action==android.view.inputmethod.EditorInfo.IME_ACTION_DONE)return;
        if(action==android.view.inputmethod.EditorInfo.IME_ACTION_NEXT||action==android.view.inputmethod.EditorInfo.IME_ACTION_PREVIOUS)throw new UnsupportedOperationException("Editor next/previous focus actions are not implemented");
        if(!isAttachedToWindow())return;
        long now=android.os.SystemClock.uptimeMillis();for(int phase:new int[]{android.view.KeyEvent.ACTION_DOWN,android.view.KeyEvent.ACTION_UP}){android.view.KeyEvent event=new android.view.KeyEvent(now,now,phase,android.view.KeyEvent.KEYCODE_ENTER,0,0,-1,0,android.view.KeyEvent.FLAG_SOFT_KEYBOARD|android.view.KeyEvent.FLAG_EDITOR_ACTION);try{dispatchKeyEvent(event);}finally{event.recycle();}}
    }

    private final ArrayList<Float> advances=new ArrayList<Float>();
    private final ArrayList<Integer> bulletMargins=new ArrayList<Integer>();
    private int paragraphMargin;
    private android.text.style.BulletSpan[] bullets(int start,int end){
        if(!(text instanceof Spanned)||text.length()==0)return new android.text.style.BulletSpan[0];
        return ((Spanned)text).getSpans(start,Math.min(text.length(),end),android.text.style.BulletSpan.class);
    }
    private int bulletMargin(int start,int end){
        long total=0;for(android.text.style.BulletSpan bullet:bullets(start,end)){int margin=bullet.getLeadingMargin(true);if(margin<0)throw new IllegalArgumentException("Negative bullet margin");total+=margin;if(total>32768)throw new IllegalArgumentException("Bullet margin limit");}return (int)total;
    }
    private int layoutTextAlignment=-1,layoutViewDirection=-1;
    private int layoutWidth=-1,contentHeight,firstBaseline,lineStep;
    private float layoutSize=-1;private Typeface layoutFace;
    private static final shiraz.runtime.XmlAttributes.Styleable CONSTRUCTOR_ATTRIBUTES =
        new shiraz.runtime.XmlAttributes.Styleable(
            "linksClickable", "autoLink", "breakStrategy", "drawableBottom", "drawableEnd",
            "drawableLeft", "drawablePadding", "drawableRight", "drawableStart", "drawableTop",
            "editable", "ellipsize", "ems", "fontFeatureSettings", "freezesText",
            "gravity", "height", "hint", "hyphenationFrequency", "imeActionId",
            "imeActionLabel", "imeOptions", "includeFontPadding", "inputType", "lineSpacingExtra",
            "lineSpacingMultiplier", "lines", "maxEms", "maxHeight", "maxLength",
            "maxLines", "maxWidth", "minEms", "minHeight", "minLines",
            "minWidth", "password", "singleLine", "text", "textAppearance",
            "textIsSelectable", "width");
    public TextView(Context context){this(context,null);}
    public TextView(Context context,AttributeSet attrs){this(context,attrs,0);}
    public TextView(Context context,AttributeSet attrs,int style){this(context,attrs,style,0);}
    public TextView(Context context,AttributeSet attrs,int style,int resource){
        super(context,attrs,style,resource);
        paint.density=getResources().getDisplayMetrics().density;paint.setTextSize(15*getResources().getDisplayMetrics().scaledDensity);
        if(attrs!=null||style!=0||resource!=0){
            shiraz.runtime.XmlAttributes a=new shiraz.runtime.XmlAttributes(context,attrs,style,resource);a.prefetch(CONSTRUCTOR_ATTRIBUTES);
            if(a.has("freezesText"))setFreezesText(a.bool("freezesText",false));
            a.reject("editable password textIsSelectable fontFeatureSettings");setAutoLinkMask(a.integer("autoLink",0));if(a.has("linksClickable"))setLinksClickable(a.bool("linksClickable",true));
            if(a.has("maxLength")){int max=a.integer("maxLength",-1);if(max>=0)setFilters(new InputFilter[]{new InputFilter.LengthFilter(max)});}
            if(a.has("imeOptions"))setImeOptions(a.integer("imeOptions",0));if(a.has("imeActionLabel")||a.has("imeActionId"))setImeActionLabel(a.text("imeActionLabel"),a.integer("imeActionId",0));
            if(a.has("breakStrategy"))setBreakStrategy(a.integer("breakStrategy",0));if(a.has("hyphenationFrequency"))setHyphenationFrequency(a.integer("hyphenationFrequency",0));
            if(a.has("ellipsize")){int mode=a.integer("ellipsize",0);switch(mode){case 0:setEllipsize(null);break;case 1:setEllipsize(TextUtils.TruncateAt.START);break;case 2:setEllipsize(TextUtils.TruncateAt.MIDDLE);break;case 3:setEllipsize(TextUtils.TruncateAt.END);break;case 4:setEllipsize(TextUtils.TruncateAt.MARQUEE);break;default:throw new IllegalArgumentException("ellipsis mode");}}
            if(a.has("text"))setText(a.text("text"));if(a.has("hint"))setHint(a.text("hint"));
            int appearance=a.reference("textAppearance",0);if(appearance!=0)setTextAppearance(context,appearance);
            android.content.res.TypedArray typography=context.obtainStyledAttributes(attrs,TEXT_APPEARANCE,style,resource);
            try{applyTextAppearance(typography,false);}finally{typography.recycle();}
            if(a.has("inputType"))setInputType(a.integer("inputType",0));
            setGravity(a.integer("gravity",gravity));setIncludeFontPadding(a.bool("includeFontPadding",true));
            if(a.has("singleLine"))setSingleLine(a.bool("singleLine",false));
            if(a.has("maxLines"))setMaxLines(a.integer("maxLines",0));
            if(a.has("maxHeight"))setMaxHeight(a.maximumDimension("maxHeight",Integer.MAX_VALUE));
            if(a.has("lines"))setLines(a.integer("lines",0));
            if(a.has("height"))setHeight(a.dimension("height",0,false));
            if(a.has("minLines"))setMinLines(a.integer("minLines",0));
            if(a.has("minHeight"))setMinHeight(a.dimension("minHeight",0,false));
            // TypedArray iteration follows public attribute IDs, including mode overrides.
            if(a.has("maxWidth"))setMaxWidth(a.maximumDimension("maxWidth",Integer.MAX_VALUE));
            if(a.has("minWidth"))setMinWidth(a.dimension("minWidth",0,false));
            if(a.has("maxEms"))setMaxEms(a.integer("maxEms",0));
            if(a.has("ems"))setEms(a.integer("ems",0));
            if(a.has("width"))setWidth(a.dimension("width",0,false));
            if(a.has("minEms"))setMinEms(a.integer("minEms",0));
            if(a.has("drawableLeft")||a.has("drawableTop")||a.has("drawableRight")||a.has("drawableBottom"))setCompoundDrawablesWithIntrinsicBounds(a.drawable("drawableLeft"),a.drawable("drawableTop"),a.drawable("drawableRight"),a.drawable("drawableBottom"));
            if(a.has("drawableStart")||a.has("drawableEnd"))setCompoundDrawablesRelativeWithIntrinsicBounds(a.drawable("drawableStart"),compoundTop,a.drawable("drawableEnd"),compoundBottom);
            setCompoundDrawablePadding(a.dimension("drawablePadding",0,false));
            setLineSpacing(a.dimension("lineSpacingExtra",0,false),a.number("lineSpacingMultiplier",1));
        }
    }
    // Public API27 attribute IDs; theme/style precedence is resolved by Resources.Theme.
    private static final int[] TEXT_APPEARANCE={0x01010095,0x01010098,0x0101009a,0x01010097,0x01010096,0x010103ac,0x0101009b,0x0101038c,0x010104b6,0x01010161,0x01010162,0x01010163,0x01010164,0x010104b7};
    private ColorStateList linkColors=ColorStateList.valueOf(0xff0000ff);
    public void setTextAppearance(int resource){setTextAppearance(getContext(),resource);}
    public void setTextAppearance(Context context,int resource){android.content.res.TypedArray values=context.obtainStyledAttributes(resource,TEXT_APPEARANCE);try{applyTextAppearance(values,true);}finally{values.recycle();}}
    public final ColorStateList getLinkTextColors(){return linkColors;}
    public final void setLinkTextColor(int color){setLinkTextColor(ColorStateList.valueOf(color));}
    public final void setLinkTextColor(ColorStateList colors){if(colors==null)throw new NullPointerException("link colors");linkColors=colors;invalidate();}
    private void applyTextAppearance(android.content.res.TypedArray values,boolean resetTypeface){
        if(values.hasValue(7))setAllCaps(values.getBoolean(7,false));
        if(values.hasValue(8))setLetterSpacing(values.getFloat(8,0));
        if(values.hasValue(9)||values.hasValue(10)||values.hasValue(11)||values.hasValue(12))setShadowLayer(values.getFloat(12,0),values.getFloat(10,0),values.getFloat(11,0),values.getColor(9,0));
        String features=values.getString(13);if(features!=null&&!features.isEmpty())throw new UnsupportedOperationException("Text font feature settings are not implemented");
        if(values.hasValue(0))setTextSizeInternal(TypedValue.COMPLEX_UNIT_PX,values.getDimensionPixelSize(0,(int)getTextSize()));
        if(values.hasValue(1))setTextColor(values.getColorStateList(1));if(values.hasValue(2))setHintTextColor(values.getColorStateList(2));if(values.hasValue(6))setLinkTextColor(values.getColorStateList(6));
        if(resetTypeface&&!values.hasValue(3)&&!values.hasValue(4)&&!values.hasValue(5))setTypeface((Typeface)null);
        if(values.hasValue(3)||values.hasValue(4)||values.hasValue(5)){
            Typeface face=resetTypeface?null:getTypeface();int style=values.getInt(3,face==null?Typeface.NORMAL:face.getStyle());if(style<0||style>3)throw new IllegalArgumentException("Text style");
            if(values.hasValue(4)){int index=values.getInt(4,0);switch(index){case 0:face=null;break;case 1:face=Typeface.SANS_SERIF;break;case 2:face=Typeface.SERIF;break;case 3:face=Typeface.MONOSPACE;break;default:throw new IllegalArgumentException("Text typeface");}}
            if(values.hasValue(5)){
                String family=values.getString(5);
                if(family!=null&&family.startsWith("res/")){
                    try{face=values.getFont(5);}
                    catch(UnsupportedOperationException|android.content.res.Resources.NotFoundException unavailable){
                        android.util.Log.w("TextView","Font resource unavailable; using system fallback",unavailable);
                        face=Typeface.defaultFromStyle(style);
                    }
                }else face=Typeface.create(family,style);
            }
            if(face==null&&style==0)setTypeface((Typeface)null);else setTypeface(face,style);
        }
    }
    @Override protected boolean shirazHasAccessibilityContent(){return super.shirazHasAccessibilityContent()||text.length()!=0||hint!=null&&!hint.isEmpty();}
    @Override protected void shirazInitializeAccessibilityNodeInfo(android.view.accessibility.AccessibilityNodeInfo info){super.shirazInitializeAccessibilityNodeInfo(info);info.setText(transformation instanceof android.text.method.PasswordTransformationMethod?transformedText():text);info.setPassword(transformation instanceof android.text.method.PasswordTransformationMethod);info.setHintText(hint);info.setShowingHintText(text.length()==0&&hint!=null);info.setMultiLine(!singleLine);info.setEditable(keyListener!=null&&text instanceof Editable);if(text instanceof Editable)info.setTextSelection(getSelectionStart(),getSelectionEnd());}
    @Override protected void shirazInitializeAccessibilityEvent(android.view.accessibility.AccessibilityEvent event){super.shirazInitializeAccessibilityEvent(event);event.setPassword(transformation instanceof android.text.method.PasswordTransformationMethod);}
    @Override protected void shirazPopulateAccessibilityEvent(android.view.accessibility.AccessibilityEvent event){super.shirazPopulateAccessibilityEvent(event);String value=displayed();if(!value.isEmpty())event.getText().add(value);}
    private void changed(){measuredLayout=null;layoutWidth=-1;requestLayout();invalidate();}
    private static String plain(CharSequence value){
        if(value==null)return "";
        if(value instanceof Spanned){for(Object span:((Spanned)value).getSpans(0,value.length(),Object.class))if(span instanceof android.text.style.ParagraphStyle&&!(span instanceof android.text.style.LineHeightSpan)&&!(span instanceof android.text.style.BulletSpan))throw new UnsupportedOperationException("TextView span rendering is not implemented: "+span.getClass().getName());}
        else if(!(value instanceof String||value instanceof StringBuilder||value instanceof StringBuffer))throw new UnsupportedOperationException("Styled text is not implemented");
        if(value.length()>32768)throw new IllegalArgumentException("TextView text limit");
        String result=value.toString();

        return result;
    }
    public void setText(CharSequence value){setText(value,bufferType);}
    private final class BufferObserver implements TextWatcher,SpanWatcher,NoCopySpan {
        public void beforeTextChanged(CharSequence value,int start,int before,int count){if(value==text)for(TextWatcher w:snapshot())w.beforeTextChanged(value,start,before,count);}
        public void onTextChanged(CharSequence value,int start,int before,int count){if(value==text){changed();TextView.this.onTextChanged(value,start,before,count);for(TextWatcher w:snapshot())w.onTextChanged(value,start,before,count);}}
        public void afterTextChanged(Editable value){if(value==text)for(TextWatcher w:snapshot())w.afterTextChanged(value);}
        public void onSpanAdded(Spannable value,Object what,int start,int end){spanChanged(value,what);}
        public void onSpanRemoved(Spannable value,Object what,int start,int end){spanChanged(value,what);}
        public void onSpanChanged(Spannable value,Object what,int a,int b,int c,int d){spanChanged(value,what);}
        private void spanChanged(Spannable value,Object what){if(value==text){if(what instanceof android.text.style.MetricAffectingSpan||what instanceof android.text.style.LineHeightSpan||what instanceof android.text.style.BulletSpan)changed();else invalidate();if(what==Selection.SELECTION_END)onSelectionChanged(getSelectionStart(),getSelectionEnd());}}
    }
    private TextWatcher[] snapshot(){return watchers.toArray(new TextWatcher[0]);}
    public void addTextChangedListener(TextWatcher watcher){if(watcher==null)throw new NullPointerException("watcher");if(watchers.size()>=1024)throw new IllegalStateException("Text watcher limit");watchers.add(watcher);}
    public void removeTextChangedListener(TextWatcher watcher){watchers.remove(watcher);}
    private void configureFilters(Editable buffer){boolean numeric=keyListener instanceof InputFilter;InputFilter[] all=java.util.Arrays.copyOf(filters,filters.length+(numeric?2:1));if(numeric)all[filters.length+1]=(InputFilter)keyListener;all[filters.length]=new InputFilter(){public CharSequence filter(CharSequence source,int start,int end,Spanned dest,int a,int b){plain(source.subSequence(start,end));return null;}};buffer.setFilters(all);}
    public void setFilters(InputFilter[] value){if(value==null)throw new NullPointerException("filters");if(value.length>1024)throw new IllegalArgumentException("Filter limit");for(InputFilter f:value)if(f==null)throw new NullPointerException("filter");filters=value.clone();if(text instanceof Editable)configureFilters((Editable)text);}
    public InputFilter[] getFilters(){return filters.clone();}
    public void setText(CharSequence value,BufferType type){
        if(type==null)throw new NullPointerException("buffer type");
        CharSequence source=value==null?"":value;plain(source);
        if(filters.length!=0||keyListener instanceof InputFilter){SpannableStringBuilder filtered=new SpannableStringBuilder();configureFilters(filtered);filtered.append(source);source=filtered;}
        CharSequence replacement;
        if(type==BufferType.EDITABLE||keyListener!=null||!watchers.isEmpty()){Editable buffer=editableFactory.newEditable(source);if(buffer==null)throw new IllegalStateException("Editable factory returned null");configureFilters(buffer);replacement=buffer;}
        else if(type==BufferType.SPANNABLE||movement!=null||autoLinkMask!=0){replacement=spannableFactory.newSpannable(source);if(replacement==null)throw new IllegalStateException("Spannable factory returned null");}
        else replacement=source instanceof Spanned?new SpannedString(source):source.toString();
        if(autoLinkMask!=0&&replacement instanceof Spannable&&android.text.util.Linkify.addLinks((Spannable)replacement,autoLinkMask)&&linksClickable){movement=android.text.method.LinkMovementMethod.getInstance();setFocusable(true);}
        plain(replacement);
        CharSequence old=text;for(TextWatcher w:snapshot())w.beforeTextChanged(old,0,old.length(),replacement.length());
        if(old instanceof Spannable&&observer!=null)((Spannable)old).removeSpan(observer);
        text=replacement;bufferType=type;
        if(movement!=null&&text instanceof Spannable)movement.initialize(this,(Spannable)text);
        if(transformation instanceof android.text.method.TransformationMethod2)((android.text.method.TransformationMethod2)transformation).setLengthChangesAllowed(!(text instanceof Editable));
        if(text instanceof Spannable){observer=new BufferObserver();((Spannable)text).setSpan(observer,0,text.length(),Spanned.SPAN_INCLUSIVE_INCLUSIVE);}
        // A live toolbar can set the same immutable label on every map frame.
        // Keep its measured layout, but always deliver the text callbacks.
        boolean identical=old instanceof String && text instanceof String
                && old.equals(text) && transformation==null;
        // Emoji input filters can wrap even a hidden, empty label in a
        // SpannedString. Keep styled and editable text on the full path.
        if(!identical && old instanceof SpannedString && text instanceof SpannedString
                && isAttachedToWindow() && !isShown() && old.toString().equals(text.toString()))
            identical=((Spanned)old).getSpans(0,old.length(),Object.class).length==0
                    && ((Spanned)text).getSpans(0,text.length(),Object.class).length==0;
        if(!identical || type!=BufferType.NORMAL)changed();
        onTextChanged(text,0,old.length(),text.length());for(TextWatcher w:snapshot())w.onTextChanged(text,0,old.length(),text.length());
        if(text instanceof Editable)for(TextWatcher w:snapshot())w.afterTextChanged((Editable)text);
    }
    private int autoLinkMask;private boolean linksClickable=true;
    public final void setAutoLinkMask(int mask){autoLinkMask=mask;}
    public final int getAutoLinkMask(){return autoLinkMask;}
    public final void setLinksClickable(boolean value){linksClickable=value;}
    public final boolean getLinksClickable(){return linksClickable;}
    public android.text.style.URLSpan[] getUrls(){return text instanceof Spanned?((Spanned)text).getSpans(0,text.length(),android.text.style.URLSpan.class):new android.text.style.URLSpan[0];}
    private android.text.method.MovementMethod movement;
    public final android.text.method.MovementMethod getMovementMethod(){return movement;}
    public final void setMovementMethod(android.text.method.MovementMethod value){if(movement==value)return;movement=value;if(value!=null){if(!(text instanceof Spannable))setText(text,BufferType.SPANNABLE);else value.initialize(this,(Spannable)text);setFocusable(true);}}
    @Override public boolean onTouchEvent(android.view.MotionEvent event){if(isEnabled()&&movement!=null&&text instanceof Spannable&&movement.onTouchEvent(this,(Spannable)text,event))return true;return super.onTouchEvent(event);}
    public android.text.style.ClickableSpan shirazLinkAt(float x,float y){
        if(!(text instanceof Spanned)||!displayed().equals(text.toString()))return null;ensure(available(getWidth()));float localY=y-getCompoundPaddingTop()-verticalOffset(getHeight());int line=measuredLayout.getLineForVertical((int)localY);if(localY<0||localY>=contentHeight||line<0||line>=Math.min(lines.size(),maxLines)||x<lineX(line)||x>=lineX(line)+advances.get(line))return null;
        int offset=getOffsetForPosition(x,y);Spanned spans=(Spanned)text;for(android.text.style.ClickableSpan link:spans.getSpans(offset,offset,android.text.style.ClickableSpan.class))if(offset>=spans.getSpanStart(link)&&offset<spans.getSpanEnd(link))return link;return null;
    }
    public Editable getEditableText(){return text instanceof Editable?(Editable)text:null;}
    public final void append(CharSequence value){append(value,0,value.length());}
    public void append(CharSequence value,int start,int end){if(!(text instanceof Editable))setText(text,BufferType.EDITABLE);((Editable)text).append(value,start,end);}
    public int getSelectionStart(){return Selection.getSelectionStart(text);}
    public int getSelectionEnd(){return Selection.getSelectionEnd(text);}
    private int highlightColor=0x663399ff;
    public void setHighlightColor(int color){if(highlightColor!=color){highlightColor=color;invalidate();}}
    public int getHighlightColor(){return highlightColor;}
    public boolean hasSelection(){return getSelectionStart()>=0&&getSelectionStart()!=getSelectionEnd();}
    private boolean textSelectable;
    public boolean isTextSelectable(){return textSelectable;}
    // Retain customization until an action mode is requested; keyboard selection
    // and clipboard shortcuts do not create a floating Android toolbar.
    private android.view.ActionMode.Callback selectionActionCallback,insertionActionCallback;
    public void setCustomSelectionActionModeCallback(android.view.ActionMode.Callback callback){selectionActionCallback=callback;}
    public android.view.ActionMode.Callback getCustomSelectionActionModeCallback(){return selectionActionCallback;}
    public void setCustomInsertionActionModeCallback(android.view.ActionMode.Callback callback){insertionActionCallback=callback;}
    public android.view.ActionMode.Callback getCustomInsertionActionModeCallback(){return insertionActionCallback;}
    public void setTextIsSelectable(boolean selectable){if(selectable&&!(this instanceof EditText))throw new UnsupportedOperationException("Read-only text selection is not implemented");textSelectable=selectable;if(selectable){setFocusableInTouchMode(true);setFocusable(true);}}
    public int getJustificationMode(){return 0;}
    public void setJustificationMode(int mode){if(mode!=0)throw new UnsupportedOperationException("Text justification is not implemented");}
    protected void onSelectionChanged(int start,int end){}
    public final void setText(int id){setText(getContext().getString(id));}
    public final void setText(int id,BufferType type){setText(getContext().getString(id),type);}
    public final void setText(char[] value,int start,int length){setText(new String(value,start,length));}
    public CharSequence getText(){return text;}
    public int length(){return text.length();}
    protected void onTextChanged(CharSequence value,int start,int before,int count){}
    public final void setHint(CharSequence value){String next=value==null?null:plain(value);if(java.util.Objects.equals(hint,next))return;hint=next;changed();}
    public final void setHint(int id){setHint(getContext().getString(id));}
    public CharSequence getHint(){return hint;}
    public void setTextColor(int value){setTextColor(ColorStateList.valueOf(value));}
    public void setTextColor(ColorStateList value){if(value==null)throw new NullPointerException("colors");colors=value;invalidate();}
    public final ColorStateList getTextColors(){return colors;}
    public final int getCurrentTextColor(){return colors.getColorForState(getDrawableState(),colors.getDefaultColor());}
    public void setHintTextColor(int value){setHintTextColor(ColorStateList.valueOf(value));}
    public void setHintTextColor(ColorStateList value){if(value==null)throw new NullPointerException("hint colors");hintColors=value;invalidate();}
    public final ColorStateList getHintTextColors(){return hintColors;}
    public final int getCurrentHintTextColor(){return hintColors.getColorForState(getDrawableState(),hintColors.getDefaultColor());}
    public TextPaint getPaint(){return paint;}
    public String getFontFeatureSettings(){return paint.getFontFeatureSettings();}
    public void setFontFeatureSettings(String settings){paint.setFontFeatureSettings(settings);changed();}
    public String getFontVariationSettings(){return paint.getFontVariationSettings();}
    public boolean setFontVariationSettings(String fontVariationSettings){boolean ok=paint.setFontVariationSettings(fontVariationSettings);if(ok)changed();return ok;}
    public java.util.Locale getTextLocale(){return paint.getTextLocale();}
    public android.os.LocaleList getTextLocales(){return paint.getTextLocales();}
    public void setTextLocale(java.util.Locale locale){paint.setTextLocale(locale);changed();}
    public void setTextLocales(android.os.LocaleList locales){paint.setTextLocales(locales);changed();}
    private CharSequence error;
    public void setError(CharSequence error){this.error=error;invalidate();}
    public CharSequence getError(){return error;}
    private android.view.textclassifier.TextClassifier textClassifier;
    public void setTextClassifier(android.view.textclassifier.TextClassifier textClassifier){this.textClassifier=textClassifier;}
    public android.view.textclassifier.TextClassifier getTextClassifier(){return textClassifier!=null?textClassifier:android.view.textclassifier.TextClassifier.NO_OP;}
    public TextDirectionHeuristic getTextDirectionHeuristic(){
        boolean defaultIsRtl=getLayoutDirection()==LAYOUT_DIRECTION_RTL;
        switch(getTextDirection()){
            case TEXT_DIRECTION_ANY_RTL:return TextDirectionHeuristics.ANYRTL_LTR;
            case TEXT_DIRECTION_LTR:return TextDirectionHeuristics.LTR;
            case TEXT_DIRECTION_RTL:return TextDirectionHeuristics.RTL;
            case TEXT_DIRECTION_LOCALE:return TextDirectionHeuristics.LOCALE;
            case TEXT_DIRECTION_FIRST_STRONG_LTR:return TextDirectionHeuristics.FIRSTSTRONG_LTR;
            case TEXT_DIRECTION_FIRST_STRONG_RTL:return TextDirectionHeuristics.FIRSTSTRONG_RTL;
            case TEXT_DIRECTION_FIRST_STRONG:default:return defaultIsRtl?TextDirectionHeuristics.FIRSTSTRONG_RTL:TextDirectionHeuristics.FIRSTSTRONG_LTR;
        }
    }
    public PrecomputedText.Params getTextMetricsParams(){
        return new PrecomputedText.Params.Builder(new TextPaint(paint))
                .setBreakStrategy(breakStrategy)
                .setHyphenationFrequency(hyphenationFrequency)
                .setTextDirection(getTextDirectionHeuristic())
                .build();
    }
    public int getPaintFlags(){return paint.getFlags();}
    public void setPaintFlags(int flags){if(flags!=paint.getFlags()){paint.setFlags(flags);changed();}}
    public float getTextSize(){return paint.getTextSize();}
    public void setShadowLayer(float radius,float dx,float dy,int color){paint.setShadowLayer(radius,dx,dy,color);invalidate();}
    public float getShadowRadius(){return paint.getShadowLayerRadius();}public float getShadowDx(){return paint.getShadowLayerDx();}public float getShadowDy(){return paint.getShadowLayerDy();}public int getShadowColor(){return paint.getShadowLayerColor();}
    public float getLetterSpacing(){return paint.getLetterSpacing();}
    public void setLetterSpacing(float value){if(value!=paint.getLetterSpacing()){paint.setLetterSpacing(value);changed();}}
    public void setTextSize(float value){setTextSize(TypedValue.COMPLEX_UNIT_SP,value);}
    public void setTextSize(int unit,float value){setTextSizeInternal(unit,value);}
    private void setTextSizeInternal(int unit,float value){float size=TypedValue.applyDimension(unit,value,getResources().getDisplayMetrics());if(size!=paint.getTextSize()){paint.setTextSize(size);changed();}}
    public void setTypeface(Typeface value){paint.setTypeface(value);changed();}
    public void setTypeface(Typeface value,int style){setTypeface(Typeface.create(value,style));}
    public Typeface getTypeface(){return paint.getTypeface();}
    @Override public void onRtlPropertiesChanged(int direction){super.onRtlPropertiesChanged(direction);changed();}
    public void setGravity(int value){if((value&Gravity.RELATIVE_HORIZONTAL_GRAVITY_MASK)==0)value|=Gravity.START;if((value&Gravity.VERTICAL_GRAVITY_MASK)==0)value|=Gravity.TOP;gravity=value;changed();}
    public int getGravity(){return gravity;}
    public void setIncludeFontPadding(boolean value){includePadding=value;changed();}
    public boolean getIncludeFontPadding(){return includePadding;}
    public void setLineSpacing(float add,float mult){if(!Float.isFinite(add)||!Float.isFinite(mult)||mult<0||Math.abs(add)>8192||mult>128)throw new IllegalArgumentException("Line spacing bounds");spacingAdd=add;spacingMult=mult;changed();}
    public float getLineSpacingExtra(){return spacingAdd;}
    public float getLineSpacingMultiplier(){return spacingMult;}
    public void setMinWidth(int value){if(value<0)throw new IllegalArgumentException("min width");textMinWidth=value;minWidthEms=false;changed();}
    public int getMinWidth(){return minWidthEms?-1:textMinWidth;}
    public void setMaxWidth(int value){if(value<0)throw new IllegalArgumentException("max width");textMaxWidth=value;maxWidthEms=false;changed();}
    public int getMaxWidth(){return maxWidthEms?-1:textMaxWidth;}
    public void setWidth(int value){setMinWidth(value);setMaxWidth(value);}
    public void setMinEms(int value){if(value<0)throw new IllegalArgumentException("min ems");textMinWidth=value;minWidthEms=true;changed();}
    public int getMinEms(){return minWidthEms?textMinWidth:-1;}
    public void setMaxEms(int value){if(value<0)throw new IllegalArgumentException("max ems");textMaxWidth=value;maxWidthEms=true;changed();}
    public int getMaxEms(){return maxWidthEms?textMaxWidth:-1;}
    public void setEms(int value){setMinEms(value);setMaxEms(value);}
    private int widthLimit(int value,boolean ems){return (int)Math.min(Integer.MAX_VALUE,ems?(long)value*getLineHeight():value);}
    public void setMinHeight(int value){if(value<0)throw new IllegalArgumentException("min height");textMinHeight=value;minHeightPixels=true;minLines=0;changed();}
    public int getMinHeight(){return minHeightPixels?textMinHeight:-1;}
    public void setMaxHeight(int value){if(value<0)throw new IllegalArgumentException("max height");textMaxHeight=value;maxHeightPixels=true;maxLines=Integer.MAX_VALUE;changed();}
    public int getMaxHeight(){return maxHeightPixels?textMaxHeight:-1;}
    public void setHeight(int value){setMinHeight(value);setMaxHeight(value);}
    public void setMinLines(int value){if(value<0)throw new IllegalArgumentException("min lines");minLines=value;minHeightPixels=false;changed();}
    public int getMinLines(){return minHeightPixels?-1:minLines;}
    public void setMaxLines(int value){if(value<0)throw new IllegalArgumentException("max lines");if(maxLines!=value||maxHeightPixels){maxLines=value;maxHeightPixels=false;changed();}}
    public int getMaxLines(){return maxHeightPixels?-1:maxLines;}
    public void setLines(int value){setMinLines(value);setMaxLines(value);}
    public int getBreakStrategy(){return breakStrategy;}
    public void setBreakStrategy(int strategy){if(strategy<0||strategy>2)throw new IllegalArgumentException("break strategy");if(breakStrategy!=strategy){breakStrategy=strategy;changed();}}
    private int hyphenationFrequency;
    public int getHyphenationFrequency(){return hyphenationFrequency;}
    public void setHyphenationFrequency(int frequency){if(frequency<0||frequency>4)throw new IllegalArgumentException("hyphenation frequency: "+frequency);hyphenationFrequency=frequency;}
    @Override public void setSelected(boolean selected){boolean old=isSelected();super.setSelected(selected);if(old!=selected&&ellipsize==TextUtils.TruncateAt.MARQUEE)changed();}
    public TextUtils.TruncateAt getEllipsize(){return ellipsize;}
    public void setEllipsize(TextUtils.TruncateAt where){ellipsize=where;changed();}
    private boolean horizontallyScrolling;
    public void setHorizontallyScrolling(boolean whether){if(horizontallyScrolling!=whether){horizontallyScrolling=whether;changed();}}
    public final boolean isHorizontallyScrollable(){return horizontallyScrolling;}
    public void setSingleLine(){setSingleLine(true);}
    public void setSingleLine(boolean value){if((inputType&InputType.TYPE_MASK_CLASS)==InputType.TYPE_CLASS_TEXT)inputType=value?inputType&~InputType.TYPE_TEXT_FLAG_MULTI_LINE:inputType|InputType.TYPE_TEXT_FLAG_MULTI_LINE;singleLine=value;horizontallyScrolling=value;if(value)setLines(1);else setMaxLines(Integer.MAX_VALUE);changed();}
    public android.text.method.TransformationMethod getTransformationMethod(){return transformation;}
    public final void setTransformationMethod(android.text.method.TransformationMethod value){transformation=value;if(value instanceof android.text.method.TransformationMethod2)((android.text.method.TransformationMethod2)value).setLengthChangesAllowed(!(text instanceof Editable));changed();}
    public void setAllCaps(boolean enabled){setTransformationMethod(enabled?new android.text.method.AllCapsTransformationMethod(getContext()):null);}
    public boolean isAllCaps(){return transformation instanceof android.text.method.AllCapsTransformationMethod;}
    private android.view.inputmethod.InputMethodManager shirazImm(){
        Context ctx=getContext();
        if(ctx==null)return null;
        try{
            Object service=ctx.getSystemService(Context.INPUT_METHOD_SERVICE);
            return service instanceof android.view.inputmethod.InputMethodManager?(android.view.inputmethod.InputMethodManager)service:null;
        }catch(IllegalStateException unattached){
            return null;
        }
    }
    @Override protected void onAttachedToWindow(){
        super.onAttachedToWindow();
        if(hasFocus()&&onCheckIsTextEditor()&&isEnabled()){
            android.view.inputmethod.InputMethodManager imm=shirazImm();
            if(imm!=null)imm.restartInput(this);
        }
    }
    @Override protected void onDetachedFromWindow(){
        if(text instanceof Editable)android.view.inputmethod.BaseInputConnection.removeComposingSpans((Editable)text);
        super.onDetachedFromWindow();
    }
    @Override protected void onFocusChanged(boolean focused,int direction,android.graphics.Rect previous){
        super.onFocusChanged(focused,direction,previous);
        if(ellipsize==TextUtils.TruncateAt.MARQUEE)changed();
        if(!focused)editorEnterDown=false;
        if(transformation!=null){transformation.onFocusChanged(this,text,focused,direction,previous);changed();}
        android.view.inputmethod.InputMethodManager imm=shirazImm();
        if(imm!=null){
            if(focused&&isAttachedToWindow()&&onCheckIsTextEditor()&&isEnabled())imm.restartInput(this);
            else if(!focused&&text instanceof Editable)android.view.inputmethod.BaseInputConnection.removeComposingSpans((Editable)text);
        }
    }
    private String transformedText(){return transformation==null?plain(text):plain(transformation.getTransformation(text,this));}
    private String displayed(){boolean showingHint=text.length()==0&&hint!=null;String value=showingHint?hint:transformedText();return singleLine?value.replace('\n',' ').replace('\r',' '):value;}

    private static int dimension(long value){if(value>MEASURED_SIZE_MASK)throw new IllegalArgumentException("TextView layout extent");return (int)Math.max(0,value);}
    private Drawable compoundLeft,compoundRight,compoundTop,compoundBottom,compoundStart,compoundEnd;
    private boolean compoundRelative;
    private int compoundPadding;
    private Drawable leftDrawable(){return compoundRelative?(getLayoutDirection()==LAYOUT_DIRECTION_RTL?compoundEnd:compoundStart):compoundLeft;}
    private Drawable rightDrawable(){return compoundRelative?(getLayoutDirection()==LAYOUT_DIRECTION_RTL?compoundStart:compoundEnd):compoundRight;}
    private static int dw(Drawable d){return d==null?0:Math.max(0,d.getBounds().width());}
    private static int dh(Drawable d){return d==null?0:Math.max(0,d.getBounds().height());}
    public void setCompoundDrawablePadding(int value){if(value<0||value>8192)throw new IllegalArgumentException("Drawable padding");compoundPadding=value;changed();}
    public int getCompoundDrawablePadding(){return compoundPadding;}
    public Drawable[] getCompoundDrawables(){return new Drawable[]{leftDrawable(),compoundTop,rightDrawable(),compoundBottom};}
    public Drawable[] getCompoundDrawablesRelative(){return new Drawable[]{compoundStart,compoundTop,compoundEnd,compoundBottom};}
    private android.content.res.ColorStateList compoundTint;
    private android.graphics.PorterDuff.Mode compoundTintMode=android.graphics.PorterDuff.Mode.SRC_IN;
    public void setCompoundDrawableTintList(android.content.res.ColorStateList tint){compoundTint=tint;applyCompoundTint();invalidate();}
    public android.content.res.ColorStateList getCompoundDrawableTintList(){return compoundTint;}
    public void setCompoundDrawableTintMode(android.graphics.PorterDuff.Mode mode){compoundTintMode=mode==null?android.graphics.PorterDuff.Mode.SRC_IN:mode;applyCompoundTint();invalidate();}
    public android.graphics.PorterDuff.Mode getCompoundDrawableTintMode(){return compoundTintMode;}
    private void applyCompoundTint(){if(compoundTint==null)return;int color=compoundTint.getColorForState(getDrawableState(),compoundTint.getDefaultColor());for(Drawable d:getCompoundDrawables())if(d!=null)d.setColorFilter(color,compoundTintMode);}
    private void compound(Drawable l,Drawable t,Drawable r,Drawable b,boolean relative){
        Drawable[] old=getCompoundDrawables();compoundRelative=relative;
        if(relative){compoundStart=l;compoundEnd=r;compoundLeft=compoundRight=null;}else{compoundLeft=l;compoundRight=r;compoundStart=compoundEnd=null;}
        compoundTop=t;compoundBottom=b;
        for(Drawable d:old)if(d!=null&&!verifyDrawable(d)){d.setCallback(null);unscheduleDrawable(d);}
        for(Drawable d:getCompoundDrawables())if(d!=null){d.setCallback(this);d.setState(getDrawableState());d.setVisible(getVisibility()==VISIBLE,false);}
        applyCompoundTint();changed();
    }
    public void setCompoundDrawables(Drawable l,Drawable t,Drawable r,Drawable b){compound(l,t,r,b,false);}
    public void setCompoundDrawablesRelative(Drawable l,Drawable t,Drawable r,Drawable b){compound(l,t,r,b,true);}
    private static Drawable intrinsic(Drawable d){if(d!=null)d.setBounds(0,0,Math.max(0,d.getIntrinsicWidth()),Math.max(0,d.getIntrinsicHeight()));return d;}
    public void setCompoundDrawablesWithIntrinsicBounds(Drawable l,Drawable t,Drawable r,Drawable b){setCompoundDrawables(intrinsic(l),intrinsic(t),intrinsic(r),intrinsic(b));}
    public void setCompoundDrawablesRelativeWithIntrinsicBounds(Drawable l,Drawable t,Drawable r,Drawable b){setCompoundDrawablesRelative(intrinsic(l),intrinsic(t),intrinsic(r),intrinsic(b));}
    private Drawable compoundResource(int id){return id==0?null:getResources().getDrawable(id,getContext().getTheme());}
    public void setCompoundDrawablesWithIntrinsicBounds(int l,int t,int r,int b){setCompoundDrawablesWithIntrinsicBounds(compoundResource(l),compoundResource(t),compoundResource(r),compoundResource(b));}
    public void setCompoundDrawablesRelativeWithIntrinsicBounds(int l,int t,int r,int b){setCompoundDrawablesRelativeWithIntrinsicBounds(compoundResource(l),compoundResource(t),compoundResource(r),compoundResource(b));}
    public int getCompoundPaddingLeft(){Drawable d=leftDrawable();return getPaddingLeft()+(d==null?0:dw(d)+compoundPadding);}
    public int getCompoundPaddingRight(){Drawable d=rightDrawable();return getPaddingRight()+(d==null?0:dw(d)+compoundPadding);}
    public int getCompoundPaddingTop(){return getPaddingTop()+(compoundTop==null?0:dh(compoundTop)+compoundPadding);}
    public int getCompoundPaddingBottom(){return getPaddingBottom()+(compoundBottom==null?0:dh(compoundBottom)+compoundPadding);}
    public int getCompoundPaddingStart(){return getLayoutDirection()==LAYOUT_DIRECTION_RTL?getCompoundPaddingRight():getCompoundPaddingLeft();}
    public int getCompoundPaddingEnd(){return getLayoutDirection()==LAYOUT_DIRECTION_RTL?getCompoundPaddingLeft():getCompoundPaddingRight();}
    public int getTotalPaddingLeft(){return getCompoundPaddingLeft();}
    public int getTotalPaddingRight(){return getCompoundPaddingRight();}
    public int getExtendedPaddingTop(){ensure(available(getWidth()));return getCompoundPaddingTop()+(lines.size()>maxLines?verticalOffset(getHeight()):0);}
    public int getExtendedPaddingBottom(){ensure(available(getWidth()));return getCompoundPaddingBottom()+(lines.size()>maxLines?Math.max(0,getHeight()-getCompoundPaddingTop()-getCompoundPaddingBottom()-contentHeight)-verticalOffset(getHeight()):0);}
    public int getTotalPaddingTop(){ensure(available(getWidth()));return getCompoundPaddingTop()+verticalOffset(getHeight());}
    public int getTotalPaddingBottom(){ensure(available(getWidth()));return getCompoundPaddingBottom()+Math.max(0,getHeight()-getCompoundPaddingTop()-getCompoundPaddingBottom()-contentHeight)-verticalOffset(getHeight());}
    public int getTotalPaddingStart(){return getCompoundPaddingStart();}
    public int getTotalPaddingEnd(){return getCompoundPaddingEnd();}
    @Override protected boolean verifyDrawable(Drawable d){return super.verifyDrawable(d)||d!=null&&(d==cursorDrawable||d==compoundLeft||d==compoundRight||d==compoundTop||d==compoundBottom||d==compoundStart||d==compoundEnd);}
    @Override protected void onVisibilityChanged(View changed,int visibility){super.onVisibilityChanged(changed,visibility);if(cursorDrawable!=null)cursorDrawable.setVisible(isShown()&&cursorVisible,false);for(Drawable d:getCompoundDrawables())if(d!=null)d.setVisible(isShown(),false);}
    @Override public void jumpDrawablesToCurrentState(){super.jumpDrawablesToCurrentState();if(cursorDrawable!=null)cursorDrawable.jumpToCurrentState();for(Drawable d:getCompoundDrawables())if(d!=null)d.jumpToCurrentState();}
    private void drawCompound(Canvas canvas,Drawable d,int x,int y){if(d==null)return;int save=canvas.save();try{d.setLayoutDirection(getLayoutDirection());canvas.translate(x+getScrollX(),y+getScrollY());d.draw(canvas);}finally{canvas.restoreToCount(save);}}
    private void drawCompounds(Canvas canvas){int l=getCompoundPaddingLeft(),r=getWidth()-getCompoundPaddingRight(),t=getCompoundPaddingTop(),b=getHeight()-getCompoundPaddingBottom();Drawable left=leftDrawable(),right=rightDrawable();drawCompound(canvas,left,getPaddingLeft(),t+(b-t-dh(left))/2);drawCompound(canvas,right,getWidth()-getPaddingRight()-dw(right),t+(b-t-dh(right))/2);drawCompound(canvas,compoundTop,l+(r-l-dw(compoundTop))/2,getPaddingTop());drawCompound(canvas,compoundBottom,l+(r-l-dw(compoundBottom))/2,getHeight()-getPaddingBottom()-dh(compoundBottom));}
    private int available(int width){return dimension((long)width-getCompoundPaddingLeft()-getCompoundPaddingRight());}
    private static int next(String value,int index){
        int end=index+Character.charCount(value.codePointAt(index));
        while(end<value.length()){int cp=value.codePointAt(end),type=Character.getType(cp);if(type!=Character.NON_SPACING_MARK&&type!=Character.COMBINING_SPACING_MARK&&type!=Character.ENCLOSING_MARK&&cp!=0xfe0f)break;end+=Character.charCount(cp);}return end;
    }
    private final ArrayList<Integer> lineBaseLevels=new ArrayList<Integer>();
    private final ArrayList<byte[]> lineLevels=new ArrayList<byte[]>();
    private java.text.Bidi paragraphBidi;private int paragraphOrigin;
    private TextPaint linePaint(int line){TextPaint result=uniformMetrics()?metricPaint(0,text.length()):new TextPaint(paint);result.shirazSetBidiLevels(lineLevels.get(line));return result;}
    private final ArrayList<CharSequence> styledLines=new ArrayList<CharSequence>();
    private boolean hasMetrics(){return text instanceof Spanned&&((Spanned)text).getSpans(0,text.length(),android.text.style.MetricAffectingSpan.class).length!=0;}
    // A full-text metric span changes the font, not the shaping boundaries. Keep
    // the whole bidi paragraph together so Persian joining and visual order survive.
    private boolean uniformMetrics(){
        if(!(text instanceof Spanned))return false;Spanned spans=(Spanned)text;
        android.text.style.MetricAffectingSpan[] metrics=spans.getSpans(0,text.length(),android.text.style.MetricAffectingSpan.class);
        if(metrics.length==0)return false;
        for(android.text.style.MetricAffectingSpan span:metrics)if(span instanceof android.text.style.ReplacementSpan||spans.getSpanStart(span)!=0||spans.getSpanEnd(span)!=text.length())return false;
        return true;
    }
    private TextPaint metricPaint(int start,int end){TextPaint result=new TextPaint();result.set(paint);if(text instanceof Spanned)for(android.text.style.MetricAffectingSpan span:((Spanned)text).getSpans(start,end,android.text.style.MetricAffectingSpan.class))span.updateMeasureState(result);return result;}
    private float advance(String value,int start,int end,int origin){
        if(!hasMetrics())return paint.measureText(value,start,end);if(uniformMetrics()){if(!displayed().equals(text.toString()))throw new UnsupportedOperationException("Transformed metric text");TextPaint measured=metricPaint(0,text.length());measured.shirazSetBidiLevels(null);return measured.measureText(value,start,end);}if(java.text.Bidi.requiresBidi(value.toCharArray(),0,value.length()))throw new UnsupportedOperationException("Bidirectional metric spans require styled shaping context");if(!displayed().equals(text.toString()))throw new UnsupportedOperationException("Transformed metric text");
        Spanned spans=(Spanned)text;float width=0;for(int at=start;at<end;){int next=spans.nextSpanTransition(origin+at,origin+end,android.text.style.MetricAffectingSpan.class)-origin;TextPaint run=metricPaint(origin+at,origin+next);width+=run.measureText(value,at,next);at=next;}return width;
    }
    private void append(String value){if(lines.size()>=4096)throw new IllegalArgumentException("TextView line limit");bulletMargins.add(paragraphMargin);lineStarts.add(renderOffset);lineBaseLevels.add(paragraphBidi==null ? 0 : paragraphBidi.getBaseLevel());
        lineLevels.add(paragraphBidi==null ? new byte[value.length()] : shiraz.runtime.TextGeometry.levels(
            paragraphBidi,renderOffset-paragraphOrigin,renderOffset-paragraphOrigin+value.length()));
        advances.add(advance(value,0,value.length(),renderOffset));renderOffset+=value.length();lines.add(value);styledLines.add(null);}
    private void paragraph(String value,int width){
        paragraphOrigin=renderOffset;
        paragraphBidi=java.text.Bidi.requiresBidi(value.toCharArray(),0,value.length())
            ? new java.text.Bidi(value,java.text.Bidi.DIRECTION_DEFAULT_LEFT_TO_RIGHT) : null;
        int origin=renderOffset;
        if(horizontallyScrolling||singleLine||ellipsize!=null&&maxLines==1||value.isEmpty()){append(value);return;}
        if(breakStrategy!=0){optimalParagraph(value,width);return;}
        // Avoid building a glyph-cluster search tree for the common one-line case.
        if(advance(value,0,value.length(),origin)<=width){append(value);return;}
        // Measure exponentially growing prefixes, then binary search cluster boundaries.
        ArrayList<Integer> ends=new shiraz.runtime.TextGeometry(value,paint).boundaries();
        int start=0;
        while(start<ends.size()-1){int low=start,high=Math.min(start+1,ends.size()-1),span=1;
            while(advance(value,ends.get(start),ends.get(high),origin)<=width){low=high;if(high==ends.size()-1)break;span*=2;high=Math.min(start+span,ends.size()-1);}
            while(high-low>1){int mid=(low+high)/2;if(advance(value,ends.get(start),ends.get(mid),origin)<=width)low=mid;else high=mid;}
            int end=Math.max(start+1,low);
            if(end<ends.size()-1){for(int i=end;i>start;i--){if(Character.isWhitespace(value.codePointAt(ends.get(i-1)))){end=i;break;}}}
            append(value.substring(ends.get(start),ends.get(end)));start=end;
        }
    }
    private int trimLineEnd(String value,int start,int end){while(end>start){int cp=value.codePointBefore(end);if(cp!=32&&cp!=9)break;end-=Character.charCount(cp);}return end;}
    private void optimalParagraph(String value,int width){
        int origin=renderOffset;
        if(advance(value,0,value.length(),origin)<=width){append(value);return;}
        java.util.Locale locale=getResources().getConfiguration().locale;
        java.text.BreakIterator iterator=java.text.BreakIterator.getLineInstance(locale);iterator.setText(value);
        boolean[] normal=new boolean[value.length()+1],cluster=new boolean[value.length()+1];cluster[0]=true;for(int at=0;at<value.length();){at=next(value,at);cluster[at]=true;}
        java.util.TreeSet<Integer> candidates=new java.util.TreeSet<Integer>();candidates.add(0);normal[0]=true;int previous=0;
        for(int end=iterator.next();end!=java.text.BreakIterator.DONE;end=iterator.next()){
            if(!cluster[end])continue;normal[end]=true;candidates.add(end);
            if(advance(value,previous,trimLineEnd(value,previous,end),origin)>width)for(int at=previous;at<end;){at=next(value,at);candidates.add(at);}
            previous=end;
        }
        candidates.add(value.length());normal[value.length()]=true;Integer[] ends=candidates.toArray(new Integer[0]);int count=ends.length;
        double[] cost=new double[count];java.util.Arrays.fill(cost,Double.POSITIVE_INFINITY);cost[0]=0;int[] parent=new int[count];float[] widths=new float[count];long measured=0;
        for(int end=1;end<count;end++){
            parent[end]=-1;
            for(int start=end-1;start>=0;start--){int left=ends[start],right=trimLineEnd(value,left,ends[end]);measured+=right-left;if(measured>8000000)throw new IllegalArgumentException("Optimal text measurement budget");float advance=advance(value,left,right,origin);
                if(advance>width&&start<end-1)break;
                double slack=Math.max(0,width-advance),penalty=end==count-1&&breakStrategy==1?0:slack*slack;
                if(!normal[ends[end]])penalty+=1e12;if(advance>width)penalty+=1e15;
                double score=cost[start]+penalty+1;
                if(score<cost[end]){cost[end]=score;parent[end]=start;widths[end]=advance;}
            }
            if(parent[end]<0)throw new IllegalStateException("No text break candidate");
        }
        ArrayList<Integer> breaks=new ArrayList<Integer>();for(int at=count-1;at>0;at=parent[at])breaks.add(at);
        for(int i=breaks.size()-1;i>=0;i--){int end=breaks.get(i);append(value.substring(ends[parent[end]],ends[end]));advances.set(advances.size()-1,widths[end]);}
    }
    private void ensure(int width){
        String rendered=displayed();
        if(text instanceof Editable&&text.length()!=0&&rendered.length()!=text.length())throw new UnsupportedOperationException("Length-changing editable transformations are not implemented");
        if(layoutTextAlignment==getTextAlignment()&&layoutViewDirection==getLayoutDirection()&&layoutWidth==width&&layoutSize==paint.getTextSize()&&layoutFace==paint.getTypeface()&&rendered.equals(layoutText)&&getResources().getConfiguration().locale.equals(layoutLocale))return;
        measuredLayout=null;layoutWidth=-1;lines.clear();lineLevels.clear();lineBaseLevels.clear();styledLines.clear();advances.clear();bulletMargins.clear();lineStarts.clear();renderOffset=0;for(String part:rendered.split("\n",-1)){paragraphMargin=bulletMargin(renderOffset,renderOffset+part.length());paragraph(part,Math.max(0,width-paragraphMargin));renderOffset++;}
        int[][] ellipses=null;
        if(ellipsize!=null&&!(text instanceof Editable)){
            if(!singleLine&&maxLines!=1&&(ellipsize==TextUtils.TruncateAt.START||ellipsize==TextUtils.TruncateAt.MIDDLE))throw new UnsupportedOperationException("Multiline start/middle ellipsis is not implemented");
            int visible=Math.min(lines.size(),maxLines);
            for(int i=0;i<visible;i++){
                int textWidth=Math.max(0,width-bulletMargins.get(i));
                boolean hidden=i==visible-1&&lines.size()>visible;
                if(hidden&&(ellipsize==TextUtils.TruncateAt.START||ellipsize==TextUtils.TruncateAt.MIDDLE))
                    throw new UnsupportedOperationException("Multiline start/middle ellipsis is not implemented");
                String value=lines.get(i);
                if(!hidden&&advances.get(i)<=textWidth)continue;
                if(ellipsize==TextUtils.TruncateAt.MARQUEE&&(isSelected()||isFocused()))
                    throw new UnsupportedOperationException("Active overflowing marquee requires scrolling support");
                final int[] cut=new int[2];
                String result=TextUtils.shirazEllipsize(value,paint,textWidth,
                        ellipsize==TextUtils.TruncateAt.MARQUEE?TextUtils.TruncateAt.END_SMALL:ellipsize,
                        hidden,new TextUtils.EllipsizeCallback(){
                            public void ellipsized(int start,int end){cut[0]=start;cut[1]=end;}
                        });
                if(ellipses==null)ellipses=new int[visible][];
                ellipses[i]=new int[]{cut[0],hidden?rendered.length()-lineStarts.get(i):cut[1]};
                lines.set(i,result);
                java.text.Bidi bidi=new java.text.Bidi(result,(lineBaseLevels.get(i)&1)!=0?
                        java.text.Bidi.DIRECTION_RIGHT_TO_LEFT:java.text.Bidi.DIRECTION_LEFT_TO_RIGHT);
                lineLevels.set(i,shiraz.runtime.TextGeometry.levels(bidi,0,result.length()));
                advances.set(i,paint.measureText(result));
                if(text instanceof Spanned)styledLines.set(i,ellipsizedSpans(value,lineStarts.get(i),result,cut[0],cut[1]));
            }
        }
        Paint.FontMetricsInt metrics=paint.getFontMetricsInt();if(hasMetrics()){Spanned spans=(Spanned)text;for(int at=0;at<text.length();){int next=spans.nextSpanTransition(at,text.length(),android.text.style.MetricAffectingSpan.class);TextPaint run=metricPaint(at,next);Paint.FontMetricsInt m=run.getFontMetricsInt();metrics.top=Math.min(metrics.top,m.top+run.baselineShift);metrics.ascent=Math.min(metrics.ascent,m.ascent+run.baselineShift);metrics.descent=Math.max(metrics.descent,m.descent+run.baselineShift);metrics.bottom=Math.max(metrics.bottom,m.bottom+run.baselineShift);at=next;}}for(int i=0;i<lines.size();i++){android.graphics.Rect ink=new android.graphics.Rect();linePaint(i).getTextBounds(lines.get(i),0,lines.get(i).length(),ink);metrics.top=Math.min(metrics.top,ink.top);metrics.ascent=Math.min(metrics.ascent,ink.top);metrics.descent=Math.max(metrics.descent,ink.bottom);metrics.bottom=Math.max(metrics.bottom,ink.bottom);}int base=metrics.descent-metrics.ascent;
        lineStep=Math.max(0,Math.round(base*spacingMult+spacingAdd));firstBaseline=-(includePadding?metrics.top:metrics.ascent);
        int count=Math.min(lines.size(),maxLines);contentHeight=count==0?0:dimension((long)(count-1)*lineStep+firstBaseline+(includePadding?metrics.bottom:metrics.descent));
        int[] starts=new int[count+1];float[] widths=new float[count];for(int i=0;i<count;i++){starts[i]=lineStarts.get(i);widths[i]=advances.get(i);}starts[count]=rendered.length();
        int alignment=Gravity.getAbsoluteGravity(gravity,getLayoutDirection())&Gravity.HORIZONTAL_GRAVITY_MASK;
        int mode=alignment==Gravity.CENTER_HORIZONTAL?2:alignment==Gravity.RIGHT?1:0;
        switch(getTextAlignment()){
            case TEXT_ALIGNMENT_TEXT_START:mode=3;break;
            case TEXT_ALIGNMENT_TEXT_END:mode=4;break;
            case TEXT_ALIGNMENT_CENTER:mode=2;break;
            case TEXT_ALIGNMENT_VIEW_START:mode=getLayoutDirection()==LAYOUT_DIRECTION_RTL?1:0;break;
            case TEXT_ALIGNMENT_VIEW_END:mode=getLayoutDirection()==LAYOUT_DIRECTION_RTL?0:1;break;
        }
        measuredLayout=new MeasuredLayout(rendered,new TextPaint(paint),width,mode==2?Layout.Alignment.ALIGN_CENTER:mode==1||mode==4?Layout.Alignment.ALIGN_OPPOSITE:Layout.Alignment.ALIGN_NORMAL,spacingMult,spacingAdd,starts,widths,firstBaseline,lineStep,contentHeight);
        ((MeasuredLayout)measuredLayout).ellipses=ellipses;
        applyLineHeights((MeasuredLayout)measuredLayout,metrics,rendered,count);
        ((MeasuredLayout)measuredLayout).margins=new int[count];for(int i=0;i<count;i++)((MeasuredLayout)measuredLayout).margins[i]=bulletMargins.get(i);
        ((MeasuredLayout)measuredLayout).levels=new ArrayList<byte[]>(lineLevels);((MeasuredLayout)measuredLayout).bases=new ArrayList<Integer>(lineBaseLevels);
        ((MeasuredLayout)measuredLayout).alignmentMode=mode;layoutTextAlignment=getTextAlignment();layoutViewDirection=getLayoutDirection();
        layoutWidth=width;layoutSize=paint.getTextSize();layoutFace=paint.getTypeface();layoutText=rendered;layoutLocale=getResources().getConfiguration().locale;
    }
    private void applyLineHeights(MeasuredLayout layout,Paint.FontMetricsInt original,String rendered,int count){
        if(!(text instanceof Spanned)||count==0)return;
        Spanned spans=(Spanned)text;
        if(spans.getSpans(0,text.length(),android.text.style.LineHeightSpan.class).length==0)return;
        // Ellipsis changes painted glyphs, not the source line offsets used below.
        if(!rendered.equals(text.toString()))throw new UnsupportedOperationException("Line-height spans with transformed text");
        layout.tops=new int[count+1];layout.baselines=new int[count];
        java.util.IdentityHashMap<android.text.style.LineHeightSpan,Integer> origins=new java.util.IdentityHashMap<android.text.style.LineHeightSpan,Integer>();
        for(int line=0;line<count;line++){
            Paint.FontMetricsInt fm=new Paint.FontMetricsInt();fm.top=original.top;fm.ascent=original.ascent;fm.descent=original.descent;fm.bottom=original.bottom;fm.leading=original.leading;
            int start=lineStarts.get(line),end=line+1<lines.size()?lineStarts.get(line+1):text.length();
            int paragraphStart=start,paragraphEnd=start;
            while(paragraphStart>0&&text.charAt(paragraphStart-1)!='\n')paragraphStart--;
            while(paragraphEnd<text.length()&&text.charAt(paragraphEnd)!='\n')paragraphEnd++;
            if(paragraphEnd<text.length())paragraphEnd++;
            for(android.text.style.LineHeightSpan span:spans.getSpans(paragraphStart,paragraphEnd,android.text.style.LineHeightSpan.class)){
                Integer origin=origins.get(span);if(origin==null){origin=layout.tops[line];origins.put(span,origin);}
                if(span instanceof android.text.style.LineHeightSpan.WithDensity)((android.text.style.LineHeightSpan.WithDensity)span).chooseHeight(text,start,end,origin,layout.tops[line],fm,paint);
                else span.chooseHeight(text,start,end,origin,layout.tops[line],fm);
            }
            if(fm.ascent>fm.descent||Math.abs((long)fm.top)>1000000||Math.abs((long)fm.ascent)>1000000||Math.abs((long)fm.descent)>1000000||Math.abs((long)fm.bottom)>1000000)throw new IllegalArgumentException("Line-height span metrics");
            int ascent=includePadding&&line==0?fm.top:fm.ascent,descent=includePadding&&line==count-1?fm.bottom:fm.descent;
            if(ascent>descent)throw new IllegalArgumentException("Negative line-height extent");
            int extra=line==count-1?0:Math.max(ascent-descent,Math.round((fm.descent-fm.ascent)*(spacingMult-1)+spacingAdd));
            layout.baselines[line]=dimension((long)layout.tops[line]-ascent);
            layout.tops[line+1]=dimension((long)layout.tops[line]+descent-ascent+extra);
        }
        firstBaseline=layout.baselines[0];contentHeight=layout.tops[count];
    }
    @Override protected void onMeasure(int widthSpec,int heightSpec){
        autoSizeForBounds(widthSpec,heightSpec);
        int measured;
        if(MeasureSpec.getMode(widthSpec)==MeasureSpec.EXACTLY)measured=MeasureSpec.getSize(widthSpec);
        else {
        float widest=0;int origin=0;for(String part:displayed().split("\n",-1)){widest=Math.max(widest,advance(part,0,part.length(),origin)+bulletMargin(origin,origin+part.length()));origin+=part.length()+1;}
        int desired=dimension((long)Math.max((int)Math.ceil(widest),Math.max(dw(compoundTop),dw(compoundBottom)))+getCompoundPaddingLeft()+getCompoundPaddingRight());
        desired=Math.max(widthLimit(textMinWidth,minWidthEms),Math.min(widthLimit(textMaxWidth,maxWidthEms),desired));
        measured=resolveSizeAndState(Math.max(getSuggestedMinimumWidth(),desired),widthSpec,0);
        }
        int width=measured&MEASURED_SIZE_MASK;
        ensure(available(width));int lineCount=Math.min(lines.size(),maxLines);
        int height=dimension((long)Math.max(contentHeight,Math.max(dh(leftDrawable()),dh(rightDrawable())))+getCompoundPaddingTop()+getCompoundPaddingBottom());
        if(maxHeightPixels)height=Math.min(height,textMaxHeight);if(minHeightPixels)height=Math.max(height,textMinHeight);else if(lineCount<minLines)height=dimension((long)height+(long)getLineHeight()*(minLines-lineCount));
        setMeasuredDimension(measured,resolveSizeAndState(Math.max(getSuggestedMinimumHeight(),height),heightSpec,0));
    }
    private int verticalOffset(int height){int free=dimension((long)height-getCompoundPaddingTop()-getCompoundPaddingBottom()-contentHeight);switch(gravity&Gravity.VERTICAL_GRAVITY_MASK){case Gravity.BOTTOM:return Math.max(0,free);case Gravity.CENTER_VERTICAL:return Math.max(0,free/2);default:return 0;}}
    public int getLineCount(){return lines.size();}
    public int getLineHeight(){if(hasMetrics()){ensure(available(getWidth()));return lineStep;}Paint.FontMetricsInt m=paint.getFontMetricsInt();return Math.max(0,Math.round((m.descent-m.ascent)*spacingMult+spacingAdd));}
    public void setLineHeight(int lineHeight){
        if(lineHeight<0)throw new IllegalArgumentException("lineHeight must be >= 0");
        int fontHeight=paint.getFontMetricsInt(null);
        if(lineHeight!=fontHeight)setLineSpacing(lineHeight-fontHeight,1f);
    }
    public void setLineHeight(int unit,float lineHeight){
        if(lineHeight<0)throw new IllegalArgumentException("lineHeight must be >= 0");
        setLineHeight(Math.round(TypedValue.applyDimension(unit,lineHeight,getResources().getDisplayMetrics())));
    }
    public void setFirstBaselineToTopHeight(int firstBaselineToTopHeight){
        if(firstBaselineToTopHeight<0)throw new IllegalArgumentException("firstBaselineToTopHeight must be >= 0");
        Paint.FontMetricsInt fm=paint.getFontMetricsInt();
        int fontMetricsTop=includePadding?fm.top:fm.ascent;
        int extra=firstBaselineToTopHeight-(-fontMetricsTop);
        if(extra>0)setPadding(getPaddingLeft(),extra,getPaddingRight(),getPaddingBottom());
    }
    public void setLastBaselineToBottomHeight(int lastBaselineToBottomHeight){
        if(lastBaselineToBottomHeight<0)throw new IllegalArgumentException("lastBaselineToBottomHeight must be >= 0");
        Paint.FontMetricsInt fm=paint.getFontMetricsInt();
        int fontMetricsBottom=includePadding?fm.bottom:fm.descent;
        int extra=lastBaselineToBottomHeight-fontMetricsBottom;
        if(extra>0)setPadding(getPaddingLeft(),getPaddingTop(),getPaddingRight(),extra);
    }
    public int getLineBounds(int line,android.graphics.Rect bounds){
        ensure(available(getWidth()));
        int baseline=measuredLayout.getLineBounds(line,bounds);
        int offsetY=getCompoundPaddingTop()+verticalOffset(getHeight());
        if(bounds!=null)bounds.offset(getCompoundPaddingLeft(),offsetY);
        return offsetY+baseline;
    }
    @Override public int getBaseline(){ensure(available(getMeasuredWidth()));return getCompoundPaddingTop()+verticalOffset(getMeasuredHeight())+firstBaseline;}
    @Override protected void drawableStateChanged(){super.drawableStateChanged();if(cursorDrawable!=null&&cursorDrawable.isStateful())cursorDrawable.setState(getDrawableState());for(Drawable d:getCompoundDrawables())if(d!=null&&d.isStateful())d.setState(getDrawableState());applyCompoundTint();invalidate();}
    public Drawable getTextCursorDrawable(){if(cursorDrawable!=null)cursorDrawable.setCallback(this);return cursorDrawable;}
    public void setTextCursorDrawable(int resource){setTextCursorDrawable(resource==0?null:getResources().getDrawable(resource,getContext().getTheme()));}
    public void setTextCursorDrawable(Drawable drawable){
        Drawable old=cursorDrawable;cursorDrawable=drawable;defaultCursorDrawable=false;
        if(old!=null&&old!=drawable&&!verifyDrawable(old)){old.setCallback(null);unscheduleDrawable(old);}
        if(drawable!=null){drawable.setCallback(this);drawable.setState(getDrawableState());drawable.setVisible(getVisibility()==VISIBLE,false);}
        invalidate();
    }
    public void setCursorVisible(boolean visible){cursorVisible=visible;if(cursorDrawable!=null)cursorDrawable.setVisible(isShown()&&visible,false);invalidate();}
    public boolean isCursorVisible(){return cursorVisible;}
    private float lineX(int line){return getCompoundPaddingLeft()+measuredLayout.getLineLeft(line);}
    public int getOffsetForPosition(float x,float y){
        // Editable text is never shortened by ensure(), even if an XML style sets
        // ellipsize. Hint glyphs do not correspond to editable characters.
        if(text.length()==0||maxLines==0)return 0;
        ensure(available(getWidth()));
        MeasuredLayout layout=(MeasuredLayout)measuredLayout;
        if(layout.getLineCount()==0)return 0;
        int line=layout.getLineForVertical((int)(y+getScrollY()-getCompoundPaddingTop()-verticalOffset(getHeight())));
        String value=lines.get(line);
        float local=x+getScrollX()-lineX(line);
        int hit;
        if(!hasMetrics()||uniformMetrics()||layout.getEllipsisCount(line)>0
                ||java.text.Bidi.requiresBidi(value.toCharArray(),0,value.length())){
            hit=new shiraz.runtime.TextGeometry(value,linePaint(line),lineBaseLevels.get(line)).hit(local);
        }else{
            hit=0;
            float before=0;
            while(hit<value.length()){
                int end=next(value,hit);
                float after=advance(value,0,end,lineStarts.get(line));
                if(local<(before+after)/2)break;
                hit=end;
                before=after;
            }
        }
        return Math.min(text.length(),layout.sourceOffset(line,hit));
    }
    private void drawEditor(Canvas canvas,int line,float x,float baseline){
        if(!(text instanceof Editable)||!isFocused())return;int a=getSelectionStart(),b=getSelectionEnd();if(a<0||b<0)return;
        String value=lines.get(line);int start=lineStarts.get(line),end=start+value.length();Paint marker=new Paint();Paint.FontMetricsInt metrics=(uniformMetrics()?linePaint(line):paint).getFontMetricsInt();
        if(a!=b){int left=Math.max(start,Math.min(a,b)),right=Math.min(end,Math.max(a,b));if(left<right){marker.setColor(highlightColor);if(!hasMetrics()||uniformMetrics()){float[] ranges=new shiraz.runtime.TextGeometry(value,linePaint(line),lineBaseLevels.get(line)).ranges(left-start,right-start);for(int i=0;i<ranges.length;i+=2)canvas.drawRect(x+ranges[i],baseline+metrics.ascent,x+ranges[i+1],baseline+metrics.descent,marker);}else canvas.drawRect(x+advance(value,0,left-start,start),baseline+metrics.ascent,x+advance(value,0,right-start,start),baseline+metrics.descent,marker);}}
        else if(cursorVisible&&a>=start&&a<=end&&(a!=end||line+1==lines.size()||lineStarts.get(line+1)>end)){float at=x+(hasMetrics()&&!uniformMetrics()?advance(value,0,a-start,start):new shiraz.runtime.TextGeometry(value,linePaint(line),lineBaseLevels.get(line)).caret(a-start));if(cursorDrawable!=null){if(defaultCursorDrawable)((android.graphics.drawable.ColorDrawable)cursorDrawable).setColor(getCurrentTextColor());cursorDrawable.setCallback(this);int width=Math.max(1,cursorDrawable.getIntrinsicWidth());int left=Math.round(at);cursorDrawable.setBounds(left,Math.round(baseline+metrics.ascent),left+width,Math.round(baseline+metrics.descent));cursorDrawable.draw(canvas);}}
    }
    private CharSequence ellipsizedSpans(String original,int origin,String result,int left,int right){
        if(!displayed().equals(text.toString())||!(text instanceof Spanned))return result;
        android.text.SpannableString mapped=new android.text.SpannableString(result);if(result.isEmpty())return mapped;Spanned source=(Spanned)text;
        for(android.text.style.CharacterStyle span:source.getSpans(origin,origin+original.length(),android.text.style.CharacterStyle.class)){
            int start=Math.max(0,source.getSpanStart(span)-origin),end=Math.min(original.length(),source.getSpanEnd(span)-origin),lo=Integer.MAX_VALUE,hi=-1;
            if(start<left&&end>0){lo=start;hi=Math.min(end,left);}
            if(end>right){lo=Math.min(lo,Math.max(start,right)-right+left+1);hi=Math.max(hi,end-right+left+1);}
            int styleAt=Math.min(left,Math.max(0,original.length()-1));if(start<=styleAt&&end>styleAt){lo=Math.min(lo,left);hi=Math.max(hi,left+1);}
            if(lo<hi&&lo<result.length())mapped.setSpan(span,lo,Math.min(hi,result.length()),source.getSpanFlags(span));
        }
        return mapped;
    }
    private void drawStyledLine(Canvas canvas,int line,float x,float baseline){
        String value=lines.get(line);paint.shirazSetBidiLevels(lineLevels.get(line));if(!(text instanceof Spanned)||text.length()==0){canvas.drawText(value,x,baseline,paint);return;}
        Spanned spans=styledLines.get(line) instanceof Spanned?(Spanned)styledLines.get(line):(Spanned)text;plain(text);if(spans.getSpans(0,spans.length(),android.text.style.CharacterStyle.class).length==0){canvas.drawText(value,x,baseline,paint);return;}int start=styledLines.get(line)==null?lineStarts.get(line):0,end=Math.min(spans.length(),start+value.length());
        if(!displayed().equals(text.toString()))throw new UnsupportedOperationException("Transformed styled text");
        float position=x;for(int runStart=start;runStart<end;){int runEnd=spans.nextSpanTransition(runStart,end,android.text.style.MetricAffectingSpan.class);TextPaint measured=metricPaint(runStart,runEnd);measured.shirazSetBidiLevels(java.util.Arrays.copyOfRange(lineLevels.get(line),runStart-start,runEnd-start));String runText=value.substring(runStart-start,runEnd-start);float runWidth=measured.measureText(runText);
            for(int at=runStart;at<runEnd;){int next=spans.nextSpanTransition(at,runEnd,android.text.style.CharacterStyle.class);TextPaint draw=new TextPaint();draw.set(paint);draw.shirazSetBidiLevels(java.util.Arrays.copyOfRange(lineLevels.get(line),runStart-start,runEnd-start));draw.linkColor=linkColors.getColorForState(getDrawableState(),linkColors.getDefaultColor());for(android.text.style.CharacterStyle span:spans.getSpans(at,next,android.text.style.CharacterStyle.class))span.updateDrawState(draw);
                float[] ranges=new shiraz.runtime.TextGeometry(runText,measured).ranges(at-runStart,next-runStart);for(int r=0;r<ranges.length;r+=2){int save=canvas.save();try{canvas.clipRect(position+ranges[r],0,position+ranges[r+1],getHeight());canvas.drawText(runText,position,baseline+draw.baselineShift,draw);}finally{canvas.restoreToCount(save);}}at=next;
            }position+=runWidth;runStart=runEnd;
        }
    }
    private void drawBullets(Canvas canvas,int line){
        if(bulletMargins.get(line)==0)return;
        int start=lineStarts.get(line),paragraphStart=start,end=start;
        while(paragraphStart>0&&text.charAt(paragraphStart-1)!='\n')paragraphStart--;
        while(end<text.length()&&text.charAt(end)!='\n')end++;
        int direction=measuredLayout.getParagraphDirection(line),edge=direction==Layout.DIR_RIGHT_TO_LEFT?layoutWidth:0;
        int saved=canvas.save();try{
            canvas.translate(getCompoundPaddingLeft(),getCompoundPaddingTop()+verticalOffset(getHeight()));
            for(android.text.style.BulletSpan bullet:bullets(paragraphStart,end)){
                bullet.drawLeadingMargin(canvas,paint,edge,direction,measuredLayout.getLineTop(line),measuredLayout.getLineBaseline(line),measuredLayout.getLineTop(line+1),text,start,Math.min(text.length(),start+lines.get(line).length()),start==paragraphStart,measuredLayout);
                edge+=direction*bullet.getLeadingMargin(true);
            }
        }finally{canvas.restoreToCount(saved);}
    }
    @Override protected void onDraw(Canvas canvas){
        super.onDraw(canvas);drawCompounds(canvas);ensure(available(getWidth()));paint.setColor(text.length()==0&&hint!=null?getCurrentHintTextColor():getCurrentTextColor());paint.drawableState=getDrawableState();
        int save=canvas.save();try{canvas.clipRect(getCompoundPaddingLeft(),getCompoundPaddingTop(),getWidth()-getCompoundPaddingRight(),getHeight()-getCompoundPaddingBottom());
            float baseline=getCompoundPaddingTop()+verticalOffset(getHeight())+firstBaseline;int alignment=Gravity.getAbsoluteGravity(gravity,getLayoutDirection())&Gravity.HORIZONTAL_GRAVITY_MASK;
            for(int i=0;i<Math.min(lines.size(),maxLines);i++){baseline=getCompoundPaddingTop()+verticalOffset(getHeight())+measuredLayout.getLineBaseline(i);float x=lineX(i);drawBullets(canvas,i);drawEditor(canvas,i,x,baseline);drawStyledLine(canvas,i,x,baseline);baseline+=lineStep;}
        }finally{paint.shirazSetBidiLevels(null);canvas.restoreToCount(save);}
    }
}

// SPDX-License-Identifier: GPL-3.0-only
package android.widget;
import android.content.Context;
import android.util.AttributeSet;
import android.view.*;
import android.database.DataSetObserver;
import java.util.*;
import android.graphics.Canvas;
import android.graphics.Rect;
import android.graphics.drawable.Drawable;
/** Bounded adapter viewport. Rows are positioned locally, not via View.scrollY. */
public abstract class AbsListView extends AdapterView<ListAdapter> {
 public interface SelectionBoundsAdjuster {void adjustListItemSelectionBounds(android.graphics.Rect bounds);}
 public interface MultiChoiceModeListener extends ActionMode.Callback {void onItemCheckedStateChanged(ActionMode mode,int position,long id,boolean checked);}
 public interface RecyclerListener {void onMovedToScrapHeap(View view);}
 public interface OnScrollListener {int SCROLL_STATE_IDLE=0,SCROLL_STATE_TOUCH_SCROLL=1,SCROLL_STATE_FLING=2;void onScrollStateChanged(AbsListView view,int state);void onScroll(AbsListView view,int first,int visible,int total);}
 public static class LayoutParams extends ViewGroup.LayoutParams {public int viewType;public LayoutParams(int w,int h){super(w,h);}public LayoutParams(Context c,AttributeSet a){super(c,a);}public LayoutParams(ViewGroup.LayoutParams p){super(p);}}
 private MultiChoiceModeListener multiChoiceModeListener;
 private RecyclerListener recyclerListener;
 public void setMultiChoiceModeListener(MultiChoiceModeListener listener){multiChoiceModeListener=listener;}
 public void setRecyclerListener(RecyclerListener listener){recyclerListener=listener;}
 // Rows render directly; retain the legacy bitmap-cache hint without changing their background.
 private int cacheColorHint;
 public void setCacheColorHint(int color){cacheColorHint=color;}
 public int getCacheColorHint(){return cacheColorHint;}
 private final Rect selectorPadding=new Rect();
 public int getListPaddingLeft(){return getPaddingLeft()+selectorPadding.left;}
 public int getListPaddingTop(){return getPaddingTop()+selectorPadding.top;}
 public int getListPaddingRight(){return getPaddingRight()+selectorPadding.right;}
 public int getListPaddingBottom(){return getPaddingBottom()+selectorPadding.bottom;}
 private Drawable selector;private boolean selectorOnTop,touchSelection,selectedChildViewEnabled=true;private int selectorPosition=INVALID_POSITION;private View pressedRow;
 public boolean isSelectedChildViewEnabled(){return selectedChildViewEnabled;}
 public void setSelectedChildViewEnabled(boolean enabled){selectedChildViewEnabled=enabled;}
 protected void layoutChildren(){layoutRows();}
 public void setDrawSelectorOnTop(boolean value){selectorOnTop=value;invalidate();}
 public void setSelector(int resource){setSelector(resource==0?null:getResources().getDrawable(resource,getContext().getTheme()));}
 public void setSelector(Drawable value){if(selector==value)return;if(selector!=null){selector.setCallback(null);unscheduleDrawable(selector);}selector=value;selectorPosition=INVALID_POSITION;selectorPadding.set(0,0,0,0);if(value!=null)value.getPadding(selectorPadding);if(value!=null){value.setCallback(this);value.setState(getDrawableState());value.setVisible(getVisibility()==VISIBLE,false);}requestLayout();invalidate();}
 public Drawable getSelector(){return selector;}
 public static final int CHOICE_MODE_NONE=0,CHOICE_MODE_SINGLE=1,CHOICE_MODE_MULTIPLE=2,CHOICE_MODE_MULTIPLE_MODAL=3;
 private int choiceMode=CHOICE_MODE_NONE;
 private final android.util.SparseBooleanArray checked=new android.util.SparseBooleanArray();
 public void setChoiceMode(int mode){if(mode<CHOICE_MODE_NONE||mode>CHOICE_MODE_MULTIPLE_MODAL)throw new IllegalArgumentException("choice mode");if(choiceMode==mode)return;choiceMode=mode;clearChoices();if(mode!=CHOICE_MODE_NONE)setLongClickable(mode==CHOICE_MODE_MULTIPLE_MODAL||isLongClickable());}
 public int getChoiceMode(){return choiceMode;}
 public void clearChoices(){checked.clear();invalidate();}
 public void setItemChecked(int position,boolean value){if(choiceMode==CHOICE_MODE_NONE)return;if(choiceMode==CHOICE_MODE_SINGLE){checked.clear();if(value)checked.put(position,true);}else if(value)checked.put(position,true);else checked.delete(position);invalidate();}
 public boolean isItemChecked(int position){return choiceMode!=CHOICE_MODE_NONE&&checked.get(position);}
 public int getCheckedItemPosition(){if(choiceMode!=CHOICE_MODE_SINGLE||checked.size()!=1)return INVALID_POSITION;return checked.keyAt(0);}
 public android.util.SparseBooleanArray getCheckedItemPositions(){return choiceMode==CHOICE_MODE_NONE?null:checked;}
 public int getCheckedItemCount(){return checked.size();}
 public long[] getCheckedItemIds(){if(adapter==null||!adapter.hasStableIds())return new long[0];long[] ids=new long[checked.size()];int n=0;for(int i=0;i<checked.size();i++)if(checked.valueAt(i))ids[n++]=adapter.getItemId(checked.keyAt(i));if(n==ids.length)return ids;return java.util.Arrays.copyOf(ids,n);}
 @Override protected boolean verifyDrawable(Drawable d){return d==selector&&d!=null||super.verifyDrawable(d);}
 @Override protected void drawableStateChanged(){super.drawableStateChanged();if(!isEnabled()){selectorPosition=INVALID_POSITION;releasePressedRow();}if(selector!=null){selector.setState(getDrawableState());invalidate();}}
 @Override protected void onVisibilityChanged(View changed,int visibility){super.onVisibilityChanged(changed,visibility);if(selector!=null)selector.setVisible(isShown(),false);}
 @Override public void jumpDrawablesToCurrentState(){super.jumpDrawablesToCurrentState();if(selector!=null)selector.jumpToCurrentState();}
 @Override public void drawableHotspotChanged(float x,float y){super.drawableHotspotChanged(x,y);if(selector!=null)selector.setHotspot(x,y);}
 @Override protected void onDetachedFromWindow(){releasePressedRow();selectorPosition=INVALID_POSITION;setPressed(false);dragging=false;super.onDetachedFromWindow();}
 private void releasePressedRow(){if(pressedRow!=null){pressedRow.setPressed(false);pressedRow=null;}}
 private boolean selectorAnimating(){return selector instanceof android.graphics.drawable.RippleDrawable&&((android.graphics.drawable.RippleDrawable)selector).shirazIsAnimating();}
 private void positionSelector(int position,View row){
  selectorPosition=position;if(selector==null||row==null)return;
  Rect bounds=new Rect(row.getLeft(),row.getTop(),row.getRight(),row.getBottom());
  if(row instanceof SelectionBoundsAdjuster)((SelectionBoundsAdjuster)row).adjustListItemSelectionBounds(bounds);
  Rect padding=new Rect();selector.getPadding(padding);
  selector.setLayoutDirection(getLayoutDirection());
  selector.setBounds(bounds.left-padding.left,bounds.top-padding.top,bounds.right+padding.right,bounds.bottom+padding.bottom);
 }
 private void drawSelector(Canvas canvas){
  if(selector==null||!isEnabled()||dragging)return;
  int position=isPressed()?downPosition:!touchSelection&&isFocused()?getSelectedItemPosition():selectorPosition>=0&&selectorAnimating()?selectorPosition:-1;
  if(position<0||position>=count()||!adapter.isEnabled(position)){if(!isPressed())selectorPosition=INVALID_POSITION;return;}
  View row=getChildAt(position-firstPosition);if(row==null){if(!isPressed())selectorPosition=INVALID_POSITION;return;}
  positionSelector(position,row);selector.setState(getDrawableState());
  int saved=canvas.save();try{if(getClipToPadding())canvas.clipRect(getPaddingLeft(),getPaddingTop(),getWidth()-getPaddingRight(),getHeight()-getPaddingBottom());selector.draw(canvas);}finally{canvas.restoreToCount(saved);}
 }
 @Override protected void dispatchDraw(Canvas canvas){if(!selectorOnTop)drawSelector(canvas);super.dispatchDraw(canvas);if(selectorOnTop)drawSelector(canvas);}
 // Configuration recreation is in-process; BaseSavedState explicitly rejects parcel transport.
 private static final class SavedState extends BaseSavedState {
  final int first,top,selection;final long firstId,selectionId;final boolean stable;
  final int[] choices;final long[] choiceIds;
  SavedState(android.os.Parcelable parent,AbsListView list){
   super(parent);first=list.firstPosition;top=list.getChildCount()==0?list.offset:list.getChildAt(0).getTop()-list.getListPaddingTop();
   selection=list.getSelectedItemPosition();firstId=list.getItemIdAtPosition(first);selectionId=list.getSelectedItemId();stable=list.adapter!=null&&list.adapter.hasStableIds();
   int n=list.checked.size();if(n>4096)throw new IllegalStateException("Saved list choices limit");int selected=0;for(int i=0;i<n;i++)if(list.checked.valueAt(i))selected++;choices=new int[selected];choiceIds=new long[selected];
   for(int i=0,j=0;i<n;i++)if(list.checked.valueAt(i)){choices[j]=list.checked.keyAt(i);choiceIds[j]=list.getItemIdAtPosition(choices[j]);j++;}
  }

     private SavedState(android.os.Parcel in, ClassLoader loader) {
         super(in, loader);
         first = in.readInt();
         top = in.readInt();
         selection = in.readInt();
         firstId = in.readLong();
         selectionId = in.readLong();
         stable = in.readInt() != 0;
         int count = in.readInt();
         if (count < 0 || count > 4096 || count > in.dataAvail() / 12) {
             throw new android.os.BadParcelableException("Invalid saved list choice count");
         }
         choices = new int[count];
         choiceIds = new long[count];
         for (int i = 0; i < count; i++) {
             choices[i] = in.readInt();
             choiceIds[i] = in.readLong();
         }
     }

     @Override public void writeToParcel(android.os.Parcel out, int flags) {
         super.writeToParcel(out, flags);
         out.writeInt(first);
         out.writeInt(top);
         out.writeInt(selection);
         out.writeLong(firstId);
         out.writeLong(selectionId);
         out.writeInt(stable ? 1 : 0);
         out.writeInt(choices.length);
         for (int i = 0; i < choices.length; i++) {
             out.writeInt(choices[i]);
             out.writeLong(choiceIds[i]);
         }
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
 @Override protected void dispatchSaveInstanceState(android.util.SparseArray<android.os.Parcelable> state){dispatchFreezeSelfOnly(state);}
 @Override protected void dispatchRestoreInstanceState(android.util.SparseArray<android.os.Parcelable> state){dispatchThawSelfOnly(state);}
 private SavedState pendingRestore;
 @Override public android.os.Parcelable onSaveInstanceState(){android.os.Parcelable parent=super.onSaveInstanceState();return pendingRestore!=null?pendingRestore:new SavedState(parent,this);}
 @Override public void onRestoreInstanceState(android.os.Parcelable state){
  if(!(state instanceof SavedState)){super.onRestoreInstanceState(state);return;}
  SavedState saved=(SavedState)state;super.onRestoreInstanceState(saved.getSuperState());pendingRestore=saved;dirty=true;requestLayout();
 }
 private void restorePending(int n){
  if(pendingRestore==null||n==0)return;
  SavedState saved=pendingRestore;pendingRestore=null;
  boolean stable=saved.stable&&adapter.hasStableIds();
  HashMap<Long,Integer> ids=new HashMap<Long,Integer>();
  if(stable){int center=Math.min(n-1,Math.max(0,saved.first)),start=Math.max(0,center-2048),end=Math.min(n,start+4096);for(int p=start;p<end;p++)ids.put(adapter.getItemId(p),p);}
  firstPosition=restoredPosition(saved.first,saved.firstId,n,stable,ids,true);offset=saved.top;
  int selection=restoredPosition(saved.selection,saved.selectionId,n,stable,ids,false);
  checked.clear();if(choiceMode!=CHOICE_MODE_NONE)for(int i=0;i<saved.choices.length;i++){
   int position=restoredPosition(saved.choices[i],saved.choiceIds[i],n,stable,ids,false);
   if(position>=0){checked.put(position,true);if(choiceMode==CHOICE_MODE_SINGLE)break;}
  }
  shirazSelect(selection);
 }
 private int restoredPosition(int position,long id,int n,boolean stable,HashMap<Long,Integer> ids,boolean anchor){
  if(position<0)return anchor?0:INVALID_POSITION;
  if(!stable)return position<n?position:anchor?n-1:INVALID_POSITION;
  if(position<n&&adapter.getItemId(position)==id)return position;
  Integer found=ids.get(id);return found!=null?found:anchor?Math.min(position,n-1):INVALID_POSITION;
 }
 private ListAdapter adapter;private OnScrollListener listener;private boolean dirty=true,invalid,laying;
 private boolean measuring;private int measureWidthSpec;
 private int lastPaddingLeft,lastPaddingTop,lastPaddingRight,lastPaddingBottom,lastGap;
 private int offset,lastWidth=-1,lastHeight=-1;private float downY,lastY;private boolean dragging;private int downPosition=-1;
 private final IdentityHashMap<View,Integer> rowTypes=new IdentityHashMap<View,Integer>();
 private final HashMap<Integer,ArrayDeque<View>> scrap=new HashMap<Integer,ArrayDeque<View>>();private int scrapCount;
 private final DataSetObserver observer=new DataSetObserver(){public void onChanged(){invalid=false;dirty=true;shirazUpdateEmpty();requestLayout();invalidate();}public void onInvalidated(){invalid=true;firstPosition=0;offset=0;clearRows(false);shirazSelect(-1);dirty=true;shirazUpdateEmpty(true);requestLayout();invalidate();}};
 public AbsListView(Context c){this(c,null);}public AbsListView(Context c,AttributeSet a){this(c,a,0);}public AbsListView(Context c,AttributeSet a,int s){this(c,a,s,0);}public AbsListView(Context c,AttributeSet a,int s,int r){super(c,a,s,r);setClickable(true);shiraz.runtime.XmlAttributes attrs=new shiraz.runtime.XmlAttributes(c,a,s,r);if(attrs.has("listSelector"))setSelector(attrs.drawable("listSelector"));setDrawSelectorOnTop(attrs.bool("drawSelectorOnTop",false));}
 protected final void shirazDataChanged(){observer.onChanged();}
 public ListAdapter getAdapter(){return adapter;}
 @Override public int getCount(){return count();}
 @Override public void setEmptyView(View view){super.setEmptyView(view);shirazUpdateEmpty(count()==0);}
 public void setAdapter(ListAdapter value){releasePressedRow();selectorPosition=INVALID_POSITION;setPressed(false);touchSelection=false;if(adapter!=null)adapter.unregisterDataSetObserver(observer);clearRows(false);scrap.clear();scrapCount=0;adapter=value;invalid=false;firstPosition=0;offset=0;dirty=true;clearChoices();shirazSelect(-1);if(value!=null)value.registerDataSetObserver(observer);shirazUpdateEmpty();requestLayout();invalidate();}
 private int count(){int n=invalid||adapter==null?0:adapter.getCount();if(n<0||n>1000000)throw new IllegalArgumentException("List item count bound");return n;}
 public View getSelectedView(){return getChildAt(getSelectedItemPosition()-firstPosition);}
 public void setSelection(int position){setSelectionFromTop(position,0);}
 protected final void shirazClearTouchSelection(){touchSelection=false;setPressed(false);}
 public void setSelectionFromTop(int position,int y){pendingRestore=null;shirazClearTouchSelection();if(Math.abs((long)y)>8192)throw new IllegalArgumentException("List selection offset");int n=count();firstPosition=n==0?0:Math.max(0,Math.min(n-1,position));offset=y;dirty=true;requestLayout();if(getWidth()>0&&getHeight()>0)layoutRows();shirazSelect(position);invalidate();}
 public void setOnScrollListener(OnScrollListener value){listener=value;if(value!=null)value.onScroll(this,firstPosition,getChildCount(),count());}
 protected int rowGap(){return 0;}
 private void recycle(View v,Integer type){if(type==null||type<0||scrapCount>=256)return;ArrayDeque<View> pool=scrap.get(type);if(pool==null){pool=new ArrayDeque<View>();scrap.put(type,pool);}pool.addLast(v);scrapCount++;if(recyclerListener!=null)recyclerListener.onMovedToScrapHeap(v);}
 private void clearRows(boolean reuse){releasePressedRow();selectorPosition=INVALID_POSITION;while(getChildCount()>0){View v=getChildAt(getChildCount()-1);Integer type=rowTypes.remove(v);shirazRemoveRow(getChildCount()-1);if(reuse)recycle(v,type);}}
 private View obtain(int position){int types=adapter.getViewTypeCount(),type=adapter.getItemViewType(position);if(types<1||types>256||type>=types||type< -2)throw new IllegalArgumentException("List view type");ArrayDeque<View> pool=scrap.get(type);View old=pool==null?null:pool.pollFirst();if(old!=null)scrapCount--;View v=adapter.getView(position,old,this);boolean attachedFixed=measuring&&v!=null&&type==-2&&v.getParent()==this&&Integer.valueOf(-2).equals(rowTypes.get(v));if(v==null||v.getParent()!=null&&!attachedFixed)throw new IllegalStateException("Adapter must return an unparented row");if(v!=old&&old!=null)recycle(old,type);ViewGroup.LayoutParams params=v.getLayoutParams();if(params==null)params=new LayoutParams(LayoutParams.MATCH_PARENT,LayoutParams.WRAP_CONTENT);if(!attachedFixed)v.setLayoutParams(params);int parentWidth=measuring?measureWidthSpec:MeasureSpec.makeMeasureSpec(getMeasuredWidth(),MeasureSpec.EXACTLY);int width=getChildMeasureSpec(parentWidth,getListPaddingLeft()+getListPaddingRight(),params.width);v.measure(width,MeasureSpec.makeMeasureSpec(Math.max(0,params.height),params.height>=0?MeasureSpec.EXACTLY:MeasureSpec.UNSPECIFIED));if(v.getMeasuredHeight()<0||v.getMeasuredHeight()>65536)throw new IllegalArgumentException("List row height bound");rowTypes.put(v,type);return v;}
 private void discard(View v){if(v.getParent()==this)return;recycle(v,rowTypes.remove(v));}
 protected final void layoutRows(){if(laying)return;laying=true;try{int n=count();restorePending(n);clearRows(true);if(n==0){firstPosition=0;offset=0;dirty=false;shirazSelect(-1);return;}firstPosition=Math.min(firstPosition,n-1);int top=getListPaddingTop(),bottom=getHeight()-getListPaddingBottom(),gap=rowGap(),steps=0;
  while(offset>0&&firstPosition>0){if(++steps>4096)throw new IllegalStateException("List scroll work bound");View previous=obtain(--firstPosition);offset-=previous.getMeasuredHeight()+gap;discard(previous);}if(firstPosition==0)offset=Math.min(0,offset);
  int y=top+offset;while(firstPosition<n-1){if(++steps>4096)throw new IllegalStateException("List scroll work bound");View v=obtain(firstPosition);int h=v.getMeasuredHeight()+gap;if(y+h>top){discard(v);break;}y+=h;firstPosition++;discard(v);}offset=y-top;
  for(int p=firstPosition;p<n&&y<bottom;p++){if(getChildCount()>=256)throw new IllegalStateException("List visible row bound");View v=obtain(p);shirazAddRow(v,-1,v.getLayoutParams());v.layout(getListPaddingLeft(),y,getListPaddingLeft()+v.getMeasuredWidth(),y+v.getMeasuredHeight());y+=v.getMeasuredHeight()+gap;}
  int end=getChildCount()==0?top:getChildAt(getChildCount()-1).getBottom();if(firstPosition+getChildCount()==n&&end<bottom){int shift=bottom-end;while(firstPosition>0&&offset+shift>0){if(getChildCount()>=256)throw new IllegalStateException("List visible row bound");View v=obtain(--firstPosition);int h=v.getMeasuredHeight()+gap;offset-=h;shirazAddRow(v,0,v.getLayoutParams());v.layout(getListPaddingLeft(),top+offset,getListPaddingLeft()+v.getMeasuredWidth(),top+offset+v.getMeasuredHeight());}shift=Math.min(shift,-offset);for(int i=0;i<getChildCount();i++){View v=getChildAt(i);v.layout(v.getLeft(),v.getTop()+shift,v.getRight(),v.getBottom()+shift);}offset+=shift;}
  dirty=false;lastWidth=getWidth();lastHeight=getHeight();lastPaddingLeft=getListPaddingLeft();lastPaddingTop=getListPaddingTop();lastPaddingRight=getListPaddingRight();lastPaddingBottom=getListPaddingBottom();lastGap=rowGap();if(getSelectedItemPosition()>=n)shirazSelect(-1);if(listener!=null)listener.onScroll(this,firstPosition,getChildCount(),n);onScrollChanged(0,0,0,0);
 }finally{laying=false;}}
 @Override protected void onLayout(boolean changed,int l,int t,int r,int b){if(dirty||lastWidth!=getWidth()||lastHeight!=getHeight()||lastPaddingLeft!=getListPaddingLeft()||lastPaddingTop!=getListPaddingTop()||lastPaddingRight!=getListPaddingRight()||lastPaddingBottom!=getListPaddingBottom()||lastGap!=rowGap()||!layoutRetainedRows())layoutRows();}
 private boolean layoutRetainedRows(){
  for(int i=0;i<getChildCount();i++){
   View row=getChildAt(i);ViewGroup.LayoutParams params=row.getLayoutParams();
   row.measure(getChildMeasureSpec(MeasureSpec.makeMeasureSpec(getWidth(),MeasureSpec.EXACTLY),getListPaddingLeft()+getListPaddingRight(),params.width),MeasureSpec.makeMeasureSpec(Math.max(0,params.height),params.height>=0?MeasureSpec.EXACTLY:MeasureSpec.UNSPECIFIED));
   if(row.getMeasuredWidth()!=row.getWidth()||row.getMeasuredHeight()!=row.getHeight())return false;
  }
  for(int i=0;i<getChildCount();i++){View row=getChildAt(i);row.layout(row.getLeft(),row.getTop(),row.getRight(),row.getBottom());}
  return true;
 }
 // Measuring unchanged rows must not detach popup anchors on the next layout pass.
 @Override protected void onMeasure(int w,int h){int width=getListPaddingLeft()+getListPaddingRight(),height=getListPaddingTop()+getListPaddingBottom();int mode=MeasureSpec.getMode(h),limit=MeasureSpec.getSize(h),n=count();measuring=true;measureWidthSpec=w;try{if(MeasureSpec.getMode(w)!=MeasureSpec.EXACTLY||mode!=MeasureSpec.EXACTLY){for(int p=0;p<n;p++){if(p>=256)throw new IllegalStateException("List measure work bound");View row=obtain(p);width=Math.max(width,row.getMeasuredWidth()+getListPaddingLeft()+getListPaddingRight());height=Math.addExact(height,row.getMeasuredHeight()+(p==0?0:rowGap()));discard(row);if(mode==MeasureSpec.UNSPECIFIED||mode==MeasureSpec.EXACTLY||height>=limit)break;}}setMeasuredDimension(resolveSize(Math.max(getSuggestedMinimumWidth(),width),w),resolveSize(Math.max(getSuggestedMinimumHeight(),height),h));}finally{measuring=false;}}
 public void scrollListBy(int pixels){if(Math.abs((long)pixels)>8192)throw new IllegalArgumentException("List scroll delta bound");offset-=pixels;dirty=true;layoutRows();invalidate();}
 public boolean canScrollList(int direction){if(getChildCount()==0)return false;return direction<0?firstPosition>0||getChildAt(0).getTop()<getListPaddingTop():direction>0&&(getLastVisiblePosition()<count()-1||getChildAt(getChildCount()-1).getBottom()>getHeight()-getListPaddingBottom());}
 @Override public boolean canScrollVertically(int direction){return canScrollList(direction);}
 public int pointToPosition(int x,int y){for(int i=0;i<getChildCount();i++){View v=getChildAt(i);if(x>=v.getLeft()&&x<v.getRight()&&y>=v.getTop()&&y<v.getBottom())return firstPosition+i;}return INVALID_POSITION;}
 public long pointToRowId(int x,int y){return getItemIdAtPosition(pointToPosition(x,y));}
 private void recordDown(MotionEvent e){downY=lastY=e.getY();downPosition=pointToPosition((int)e.getX(),(int)e.getY());dragging=false;touchSelection=true;}
 private void down(MotionEvent e){
  recordDown(e);releasePressedRow();
  boolean enabled=downPosition>=0&&downPosition<count()&&adapter.isEnabled(downPosition);
  View row=enabled?getChildAt(downPosition-firstPosition):null;
  if(enabled&&row!=null){
   positionSelector(downPosition,row);
   drawableHotspotChanged(e.getX(),e.getY());
   row.drawableHotspotChanged(e.getX()-row.getLeft(),e.getY()-row.getTop());
   row.setPressed(true);pressedRow=row;
   setPressed(true);
  }else{
   selectorPosition=INVALID_POSITION;setPressed(false);
  }
 }
 private void cancelSelector(){releasePressedRow();selectorPosition=INVALID_POSITION;setPressed(false);if(selector!=null)selector.jumpToCurrentState();}
 @Override public boolean onInterceptTouchEvent(MotionEvent e){if(!isEnabled())return false;if(e.getActionMasked()==MotionEvent.ACTION_DOWN){recordDown(e);if(choiceMode!=CHOICE_MODE_NONE)return true;}if(e.getActionMasked()==MotionEvent.ACTION_MOVE&&Math.abs(e.getY()-downY)>ViewConfiguration.get(getContext()).getScaledTouchSlop()){if(!dragging&&listener!=null)listener.onScrollStateChanged(this,OnScrollListener.SCROLL_STATE_TOUCH_SCROLL);dragging=true;cancelSelector();return true;}return dragging||(choiceMode!=CHOICE_MODE_NONE&&e.getActionMasked()!=MotionEvent.ACTION_DOWN&&downPosition>=0);}
 @Override public boolean onGenericMotionEvent(MotionEvent event){if(event.getActionMasked()==MotionEvent.ACTION_SCROLL&&isEnabled()&&!dragging){float value=event.getAxisValue(MotionEvent.AXIS_VSCROLL);if(value!=0){scrollListBy(Math.max(-8192,Math.min(8192,Math.round(-value*ViewConfiguration.get(getContext()).getScaledVerticalScrollFactor()))));return true;}}return super.onGenericMotionEvent(event);}
 @Override public boolean onTouchEvent(MotionEvent e){if(!isEnabled())return false;switch(e.getActionMasked()){case MotionEvent.ACTION_DOWN:down(e);return true;case MotionEvent.ACTION_MOVE:if(!dragging&&Math.abs(e.getY()-downY)>ViewConfiguration.get(getContext()).getScaledTouchSlop()){dragging=true;cancelSelector();if(listener!=null)listener.onScrollStateChanged(this,1);}if(dragging){scrollListBy(Math.max(-8192,Math.min(8192,Math.round(lastY-e.getY()))));if(getParent()!=null)getParent().requestDisallowInterceptTouchEvent(true);}else if(isPressed()){drawableHotspotChanged(e.getX(),e.getY());if(pressedRow!=null)pressedRow.drawableHotspotChanged(e.getX()-pressedRow.getLeft(),e.getY()-pressedRow.getTop());}lastY=e.getY();return true;case MotionEvent.ACTION_UP:int position=pointToPosition((int)e.getX(),(int)e.getY());boolean click=!dragging&&position==downPosition&&position>=0&&adapter!=null&&adapter.isEnabled(position);View row=click?getChildAt(position-firstPosition):null;releasePressedRow();if(click){drawableHotspotChanged(e.getX(),e.getY());setPressed(false);shirazSelect(position);if("1".equals(System.getenv("SHIRAZ_TRACE_INPUT")))System.err.println("SHIRAZ_LIST_CLICK position="+position+" row="+(row==null?"null":row.getClass().getName())+" hasListener="+(getOnItemClickListener()!=null));performItemClick(row,position,adapter.getItemId(position));}else{cancelSelector();}dragging=false;if(listener!=null)listener.onScrollStateChanged(this,0);if(getParent()!=null)getParent().requestDisallowInterceptTouchEvent(false);return true;case MotionEvent.ACTION_CANCEL:dragging=false;cancelSelector();if(listener!=null)listener.onScrollStateChanged(this,0);if(getParent()!=null)getParent().requestDisallowInterceptTouchEvent(false);return true;default:return true;}}
}

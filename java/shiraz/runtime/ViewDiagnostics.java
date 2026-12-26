// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime;
import android.view.View;
import android.view.ViewGroup;
import android.view.accessibility.AccessibilityNodeInfo;
import android.view.accessibility.AccessibilityNodeProvider;
import java.io.PrintStream;
import java.util.IdentityHashMap;

/** Opt-in geometry diagnostics. Never includes text, descriptions, tags, or app data. */
public final class ViewDiagnostics {
 private ViewDiagnostics(){}
 private static final boolean TRACE="1".equals(System.getenv("SHIRAZ_TRACE_INPUT"));
 // Find an explicitly requested control in a live layout without printing
 // labels, descriptions, editable values or pixels from the user's screen.
 private static final String[] CONTROLS=controlSelectors(System.getenv("SHIRAZ_PROFILE_CONTROLS"));
 private static String[] controlSelectors(String selectors){
  if(selectors==null||selectors.length()>1024||selectors.isEmpty())return new String[0];
  String[] names=selectors.split("\\|",33);
  return names.length>32?new String[0]:names;
 }
 private static final String VIRTUAL_PACKAGE=System.getenv("SHIRAZ_PROFILE_VIRTUAL_CONTROLS");
 private static int pendingVirtualPass;
 // Compose can change screens entirely inside one View, without another
 // Android layout pass. Query only the selected app once input has settled.
 static void settledControls(final View root,String packageName){
  if(root==null||CONTROLS.length==0||!packageName.equals(VIRTUAL_PACKAGE))return;
  final int pass=++pendingVirtualPass;
  root.postDelayed(new Runnable(){public void run(){
   if(pass!=pendingVirtualPass||!root.isAttachedToWindow()||!root.hasWindowFocus())return;
   int[] budget={512};
   try{
    findHosts(root,0,budget);
    System.err.println("SHIRAZ_VIRTUAL visited="+(512-budget[0]));
   }catch(RuntimeException|LinkageError failure){
    // Neither exception messages nor stack traces are safe to log here.
    System.err.println("SHIRAZ_VIRTUAL failure="+failure.getClass().getName());
   }
  }},1250L);
 }
 private static void findHosts(View view,int depth,int[] budget){
  if(depth>64||budget[0]<=0||view.getVisibility()!=View.VISIBLE||view.getAlpha()<=0)return;
  budget[0]--;
  if(view instanceof android.widget.EditText)return;
  AccessibilityNodeProvider provider=view.getAccessibilityNodeProvider();
  if(provider!=null){
   inspectVirtual(provider.createAccessibilityNodeInfo(AccessibilityNodeProvider.HOST_VIEW_ID),0,budget);
  }else if(view instanceof ViewGroup){
   ViewGroup group=(ViewGroup)view;
   for(int i=0;i<group.getChildCount()&&budget[0]>0;i++)findHosts(group.getChildAt(i),depth+1,budget);
  }
 }
 private static boolean matches(String name,CharSequence value){
  return value!=null&&value.length()==name.length()&&name.contentEquals(value);
 }
 private static void inspectVirtual(AccessibilityNodeInfo node,int depth,int[] budget){
  budget[0]--;
  if(node==null)return;
  try{
   if(depth>48||node.isPassword()||node.isEditable())return;
   if(node.isVisibleToUser())for(int i=0;i<CONTROLS.length;i++){
    String name=CONTROLS[i];
    if(!name.isEmpty()&&(matches(name,node.getText())||matches(name,node.getContentDescription()))){
     android.graphics.Rect r=new android.graphics.Rect();
     node.getBoundsInScreen(r);
     if(!r.isEmpty())System.err.println("SHIRAZ_CONTROL index="+i+
      " left="+r.left+" top="+r.top+" right="+r.right+" bottom="+r.bottom);
    }
   }
   for(int i=0;i<node.getChildCount()&&budget[0]>0;i++)inspectVirtual(node.getChild(i),depth+1,budget);
  }finally{node.recycle();}
 }
 private static int controlPasses;
 static void controls(View root){
  if(CONTROLS.length==0||controlPasses>=32)return;
  controlPasses++;
  try{
   findControls(root,0,new int[]{2048});
  }catch(RuntimeException ignored){
   // A custom view's getter must not cause a profiled app to exit.
  }
 }
 private static void findControls(View v,int depth,int[] budget){
  if(v==null||depth>64||budget[0]--<=0||v.getVisibility()!=View.VISIBLE||v.getAlpha()<=0)return;
  if(v instanceof android.widget.EditText)return;
  if(v instanceof android.widget.TextView){
   android.widget.TextView text=(android.widget.TextView)v;
   if(text.getTransformationMethod() instanceof android.text.method.PasswordTransformationMethod)return;
   CharSequence label=text.getText();
   for(int index=0;index<CONTROLS.length;index++){
    String name=CONTROLS[index];
    if(!name.isEmpty()&&label!=null&&name.contentEquals(label)){
     android.graphics.Rect r=new android.graphics.Rect();
     if(v.getGlobalVisibleRect(r))System.err.println("SHIRAZ_CONTROL index="+index+
      " left="+r.left+" top="+r.top+" right="+r.right+" bottom="+r.bottom);
    }
   }
  }
  if(v instanceof ViewGroup){
   ViewGroup group=(ViewGroup)v;
   for(int i=0;i<group.getChildCount()&&budget[0]>0;i++)findControls(group.getChildAt(i),depth+1,budget);
  }
 }
 private static final boolean DRAW_TRACE="1".equals(System.getenv("SHIRAZ_TRACE_FRAMES"));
 private static int draws,layoutRequests;
 private static final boolean MEASURE_TRACE="1".equals(System.getenv("SHIRAZ_TRACE_PREDRAW"));
 private static int measures;
 public static long measureStart(){return MEASURE_TRACE?System.nanoTime():0;}
 public static synchronized void measureEnd(View view,long start,int widthSpec,int heightSpec){
  if(!MEASURE_TRACE||measures>=256)return;
  long elapsed=System.nanoTime()-start;if(elapsed<10000000)return;
  measures++;System.err.println("SHIRAZ_VIEW_MEASURE class="+view.getClass().getName()+" id="+Integer.toHexString(view.getId())+" widthSpec="+widthSpec+" heightSpec="+heightSpec+" elapsed_us="+elapsed/1000);
 }

 private static final boolean LAYOUT_TRACE="1".equals(System.getenv("SHIRAZ_TRACE_LAYOUT_REQUESTS"));
 private static int tracedLayoutRequests;
 private static boolean layoutPass;
 public static void layoutPass(boolean active){if(DRAW_TRACE)layoutPass=active;}
 public static void layoutRequest(View view){
  if(LAYOUT_TRACE&&events>0&&tracedLayoutRequests<256&&view.isAttachedToWindow()){
   StackTraceElement[] callers=new Throwable().getStackTrace();
   if(callers.length>2&&!(callers[2].getClassName().equals("android.view.View")&&callers[2].getMethodName().equals("requestLayout"))){
    tracedLayoutRequests++;StringBuilder trace=new StringBuilder();for(int i=2;i<Math.min(10,callers.length);i++)trace.append(" <- ").append(callers[i]);
    System.err.println("SHIRAZ_LAYOUT_ORIGIN uptime="+android.os.SystemClock.uptimeMillis()+" class="+view.getClass().getName()+" id="+Integer.toHexString(view.getId())+trace);
   }
  }
  if(!DRAW_TRACE||!layoutPass||layoutRequests>=64||!view.isAttachedToWindow())return;
  StackTraceElement[] stack=new Throwable().getStackTrace();
  if(stack.length<3||stack[2].getClassName().equals("android.view.View")&&stack[2].getMethodName().equals("requestLayout"))return;
  layoutRequests++;StringBuilder callers=new StringBuilder();for(int i=2;i<Math.min(6,stack.length);i++)callers.append(" <- ").append(stack[i]);
  System.err.println("SHIRAZ_LAYOUT_REQUEST class="+view.getClass().getName()+" id="+Integer.toHexString(view.getId())+callers);
 }

 public static long drawStart(){return DRAW_TRACE?System.nanoTime():0;}
 public static synchronized void drawEnd(View view,long start){
  if(!DRAW_TRACE||draws>=4096)return;
  long elapsed=(System.nanoTime()-start)/1000000;
  if(elapsed<10)return;
  draws++;System.err.println("SHIRAZ_VIEW_DRAW class="+view.getClass().getName()+" id="+Integer.toHexString(view.getId())+" elapsed_ms="+elapsed);
 }
 private static int events,inputTrees;
 public static synchronized void clickListener(Object listener){if(!TRACE||events>=4096||listener==null)return;String name=listener.getClass().getName();System.err.println("SHIRAZ_CLICK_LISTENER class="+name.substring(0,Math.min(256,name.length())));}
 public static synchronized void inputTree(View root){
  if(!TRACE||!"1".equals(System.getenv("SHIRAZ_DUMP_VIEWS"))||inputTrees>=32)return;
  inputTrees++;System.err.println("SHIRAZ_INPUT_TREE n="+inputTrees);dump(root,System.err);DialogOverlay.dumpVisible(System.err);
 }
 /** Bounded metadata only: no View text, listener data or event payload strings. */
 public static synchronized void input(View view,int action,boolean click){
  if(!TRACE||events>=4096)return;events++;
  String name=view.getClass().getName();if(name.length()>256)name=name.substring(0,256);
  System.err.println("SHIRAZ_INPUT_VIEW uptime="+android.os.SystemClock.uptimeMillis()+" action="+action+" click="+click+" class="+name+" id="+Integer.toHexString(view.getId())+" bounds="+view.getLeft()+","+view.getTop()+","+view.getRight()+","+view.getBottom()+" enabled="+view.isEnabled()+" clickable="+view.isClickable()+(click?" hasListener="+view.hasOnClickListeners():""));
  if(events==4096)System.err.println("SHIRAZ_INPUT_TRACE_TRUNCATED");
 }

 public static void dump(View root,PrintStream output){
  output.println("SHIRAZ_VIEW_TREE_BEGIN");
  int[] budget={4096};walk(root,-1,0,new IdentityHashMap<View,Integer>(),budget,output);
  if(budget[0]==0)output.println("SHIRAZ_VIEW_TREE_TRUNCATED");
  output.println("SHIRAZ_VIEW_TREE_END");
 }
 private static void walk(View view,int parent,int depth,IdentityHashMap<View,Integer> seen,int[] budget,PrintStream out){
  if(view==null||budget[0]==0)return;budget[0]--;
  if(depth>64||seen.size()>=4096){out.println("SHIRAZ_VIEW_TREE_TRUNCATED");return;}
  if(seen.containsKey(view)){out.println("SHIRAZ_VIEW_TREE_REPEATED");return;}
  int index=seen.size();seen.put(view,index);String name=view.getClass().getName();if(name.length()>256)name=name.substring(0,256);
  out.println("SHIRAZ_VIEW "+index+" parent="+parent+" class="+name+" id="+Integer.toHexString(view.getId())+
   " bounds="+view.getLeft()+","+view.getTop()+","+view.getRight()+","+view.getBottom()+" padding="+view.getPaddingLeft()+","+view.getPaddingTop()+","+view.getPaddingRight()+","+view.getPaddingBottom()+" visibility="+view.getVisibility()+
   " overlayDrawables="+view.shirazOverlayDrawableCount()+" alpha="+view.getAlpha()+" translation="+view.getTranslationX()+","+view.getTranslationY()+" scroll="+view.getScrollX()+","+view.getScrollY()+
   " clickable="+view.isClickable()+" enabled="+view.isEnabled()+
   " focused="+view.isFocused()+" focusable="+view.isFocusable()+" touchFocusable="+view.isFocusableInTouchMode()+
   (view instanceof android.widget.TextView?" textColor=0x"+Integer.toHexString(((android.widget.TextView)view).getCurrentTextColor()):""));
  if(view instanceof ViewGroup){ViewGroup group=(ViewGroup)view;java.util.List<View> children=group.shirazWindowChildren();int count=Math.min(children.size(),4096);out.println("SHIRAZ_VIEW_CHILDREN parent="+index+" regular="+group.getChildCount()+" window="+children.size());for(int i=0;i<count&&budget[0]>0;i++)walk(children.get(i),index,depth+1,seen,budget,out);if(children.size()>count)out.println("SHIRAZ_VIEW_TREE_TRUNCATED");}
 }
}

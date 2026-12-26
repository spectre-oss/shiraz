// SPDX-License-Identifier: GPL-3.0-only
import android.view.*;
import android.view.accessibility.*;
public final class AccessibilitySmoke {
 private static void virtualHierarchy(android.content.Context context){
  final int[] clicked={-1};
  View host=new View(context){
   public AccessibilityNodeProvider getAccessibilityNodeProvider(){
    View host=this;
    return new AccessibilityNodeProvider(){
     public AccessibilityNodeInfo createAccessibilityNodeInfo(int id){
      if(id!=HOST_VIEW_ID&&id!=3&&id!=4)return null;
      AccessibilityNodeInfo n=AccessibilityNodeInfo.obtain(host,id);
      if(id==HOST_VIEW_ID){
       n.addChild(host,3);n.addChild(host,4);n.addChild(host,3);
      }else{
       n.setParent(host);n.setText("item "+id);n.setFocused(id==4);
       n.setViewIdResourceName("item"+id);
       if(id==3)n.addChild(host,HOST_VIEW_ID);
      }
      return n;
     }
     public boolean performAction(int id,int action,android.os.Bundle args){
      if(action!=AccessibilityNodeInfo.ACTION_CLICK)return false;
      clicked[0]=id;return true;
     }
    };
   }
  };
  AccessibilityNodeInfo root=host.createAccessibilityNodeInfo();
  if(root.getChildCount()!=2)throw new AssertionError("Virtual child identity");
  AccessibilityNodeInfo a=root.getChild(0),b=root.getChild(1),copy=AccessibilityNodeInfo.obtain(b);
  if(a.equals(b)||!b.equals(copy)||copy.hashCode()!=b.hashCode()||!copy.refresh())
   throw new AssertionError("Virtual copy/refresh");
  b.recycle();
  if(!copy.performAction(AccessibilityNodeInfo.ACTION_CLICK)||clicked[0]!=4)
   throw new AssertionError("Click routed to wrong virtual child");
  a.setTraversalAfter(host,4);a.setLabelFor(host,4);
  AccessibilityNodeInfo after=a.getTraversalAfter(),label=a.getLabelFor(),parent=a.getParent();
  if(!copy.equals(after)||!copy.equals(label)||!root.equals(parent))
   throw new AssertionError("Virtual relationships");
  AccessibilityNodeInfo focus=root.findFocus(AccessibilityNodeInfo.FOCUS_INPUT);
  java.util.List<AccessibilityNodeInfo> items=root.findAccessibilityNodeInfosByText("ITEM");
  java.util.List<AccessibilityNodeInfo> ids=root.findAccessibilityNodeInfosByViewId("item4");
  if(!copy.equals(focus)||items.size()!=2||ids.size()!=1||!copy.equals(ids.get(0)))
   throw new AssertionError("Virtual lookup through cyclic provider");
  root.addChild(host,99);
  if(root.getChild(2)!=null||!root.removeChild(host,3)||root.removeChild(host,3))
   throw new AssertionError("Missing or removed virtual child");
  for(AccessibilityNodeInfo item:items)item.recycle();
  for(AccessibilityNodeInfo item:ids)item.recycle();
  root.recycle();a.recycle();copy.recycle();after.recycle();label.recycle();parent.recycle();focus.recycle();
 }
 public static void main(String[] args){
  android.os.Looper.prepareMainLooper();
  android.content.Context context=new android.content.ContextWrapper(null){public String getPackageName(){return "org.shiraz.fixture";}public android.content.res.Resources getResources(){return android.content.res.Resources.getSystem();}};
  android.widget.FrameLayout root=org.shiraz.fixture.AccessibilityFixture.prepare(context);root.shirazAttachTree(ViewTreeObserver.shirazCreateWindowObserver());org.shiraz.fixture.AccessibilityFixture.checkAttached(root);root.shirazDetachTree();
  AccessibilityNodeInfo node=root.createAccessibilityNodeInfo();if(node.isVisibleToUser())throw new AssertionError("Detached node visible");node.recycle();try{node.getText();throw new AssertionError("Recycled node readable");}catch(IllegalStateException expected){}
  AccessibilityNodeInfo modern=AccessibilityNodeInfo.obtain();AccessibilityNodeInfo.AccessibilityAction[] actions={AccessibilityNodeInfo.AccessibilityAction.ACTION_SHOW_TOOLTIP,AccessibilityNodeInfo.AccessibilityAction.ACTION_HIDE_TOOLTIP,AccessibilityNodeInfo.AccessibilityAction.ACTION_PAGE_UP,AccessibilityNodeInfo.AccessibilityAction.ACTION_PAGE_DOWN,AccessibilityNodeInfo.AccessibilityAction.ACTION_PAGE_LEFT,AccessibilityNodeInfo.AccessibilityAction.ACTION_PAGE_RIGHT};
  for(int i=0;i<actions.length;i++){if(actions[i].getId()!=16908356+i)throw new AssertionError("Modern action ID");modern.addAction(actions[i]);}
  AccessibilityNodeInfo snapshot=AccessibilityNodeInfo.obtain(modern);modern.removeAction(actions[0]);if(snapshot.getActionList().size()!=6||modern.getActionList().size()!=5||snapshot.getActions()!=0||snapshot.performAction(actions[2].getId()))throw new AssertionError("Modern action snapshots and unsupported dispatch");modern.recycle();snapshot.recycle();
  AccessibilityEvent event=AccessibilityEvent.obtain(AccessibilityEvent.TYPE_WINDOW_CONTENT_CHANGED);event.setContentChangeTypes(3);event.getText().add("source");AccessibilityRecord record=AccessibilityRecord.obtain();if(record.getScrollX()!=-1||record.getScrollY()!=-1||record.getItemCount()!=-1)throw new AssertionError("Undefined record fields");record.setItemCount(7);event.appendRecord(record);AccessibilityEvent copy=AccessibilityEvent.obtain(event);event.recycle();if(copy.getRecord(0).getItemCount()!=7||copy.getContentChangeTypes()!=3||!copy.getText().contains("source"))throw new AssertionError("Event copy");copy.recycle();
  AccessibilityNodeProvider provider=new AccessibilityNodeProvider();if(provider.createAccessibilityNodeInfo(-1)!=null||provider.performAction(-1,16,null))throw new AssertionError("Empty provider fabricated nodes/actions");
  virtualHierarchy(context);
  View virtualHost=new View(context){
   public AccessibilityNodeProvider getAccessibilityNodeProvider(){return new AccessibilityNodeProvider(){
    public AccessibilityNodeInfo createAccessibilityNodeInfo(int id){
     if(id!=42&&id!=HOST_VIEW_ID)return null;
     AccessibilityNodeInfo result=AccessibilityNodeInfo.obtain();result.setText(id==42?"virtual child":"host");return result;
    }
   };}
  };
  AccessibilityEvent virtualEvent=AccessibilityEvent.obtain(AccessibilityEvent.TYPE_VIEW_CLICKED);
  virtualEvent.setSource(virtualHost,42);
  AccessibilityEvent virtualCopy=AccessibilityEvent.obtain(virtualEvent);
  virtualEvent.setSource(virtualHost);
  AccessibilityNodeInfo child=virtualCopy.getSource(),host=virtualEvent.getSource();
  if(child==null||!"virtual child".contentEquals(child.getText())||host==null||!"host".contentEquals(host.getText()))throw new AssertionError("Virtual source identity or copy lost");
  child.recycle();host.recycle();virtualEvent.recycle();
  child=virtualCopy.getSource();if(child==null||!"virtual child".contentEquals(child.getText()))throw new AssertionError("Recycling original changed copied source");child.recycle();
  virtualCopy.setSource(virtualHost,99);if(virtualCopy.getSource()!=null)throw new AssertionError("Missing virtual node became host");
  virtualCopy.setSource(root,42);if(virtualCopy.getSource()!=null)throw new AssertionError("Missing provider fabricated source");
  virtualCopy.setSource(null,42);if(virtualCopy.getSource()!=null)throw new AssertionError("Null host fabricated source");
  virtualCopy.recycle();try{virtualCopy.setSource(virtualHost,42);throw new AssertionError("Recycled source writable");}catch(IllegalStateException expected){}
  View liveView=new View(context);if(liveView.getAccessibilityLiveRegion()!=View.ACCESSIBILITY_LIVE_REGION_NONE)throw new AssertionError("Default live region");liveView.setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_POLITE);AccessibilityNodeInfo live=liveView.createAccessibilityNodeInfo(),liveCopy=AccessibilityNodeInfo.obtain(live);liveView.setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_ASSERTIVE);if(live.getLiveRegion()!=1||liveCopy.getLiveRegion()!=1||liveView.getAccessibilityLiveRegion()!=2)throw new AssertionError("Live region snapshot isolation");try{liveView.setAccessibilityLiveRegion(3);throw new AssertionError("Invalid live region accepted");}catch(IllegalArgumentException expected){}live.recycle();try{live.getLiveRegion();throw new AssertionError("Recycled live region readable");}catch(IllegalStateException expected){}liveCopy.recycle();
  System.out.println("ACCESSIBILITY_LOCAL_SNAPSHOT_OK");
 }
}

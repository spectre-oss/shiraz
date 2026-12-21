// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime;
import android.app.Activity;
import android.content.res.Configuration;
import android.os.Bundle;
import java.lang.reflect.*;
/** Main-thread activity instance ownership; display changes are supplied by the host. */
public final class ActivityLifecycle implements AutoCloseable {
 private static final boolean TRACE="1".equals(System.getenv("SHIRAZ_TRACE_FRAMES"));
 private static void timing(String phase,long start){if(TRACE)System.err.println("SHIRAZ_LIFECYCLE phase="+phase+" elapsed_us="+(System.nanoTime()-start)/1000);}
 private static void traceState(String phase,Bundle state){
  if(!TRACE)return;
  System.err.println("SHIRAZ_SAVED_STATE phase="+phase+" entries="+(state==null?-1:state.size()));
  if(state==null)return;
  // Inspect framework-owned slots only; never log application keys or values.
  String[] keys={"android:fragments","android:support:fragments","androidx.lifecycle.BundlableSavedStateRegistry.key"};
  for(String key:keys){Object value=state.get(key);System.err.println("SHIRAZ_SAVED_STATE slot="+key+" present="+(value!=null)+" bundle_entries="+(value instanceof Bundle?((Bundle)value).size():-1));}
  Bundle registry=state.getBundle("androidx.lifecycle.BundlableSavedStateRegistry.key");
  Bundle fragments=registry==null?null:registry.getBundle("android:support:fragments");
  System.err.println("SHIRAZ_SAVED_STATE fragment_bundle_entries="+(fragments==null?-1:fragments.size()));
  Object manager=fragments==null?null:fragments.get("state");
  if(manager!=null&&"androidx.fragment.app.FragmentManagerState".equals(manager.getClass().getName())){
   for(String name:new String[]{"mActive","mAdded","mBackStack"})try{
    Field field=manager.getClass().getDeclaredField(name);field.setAccessible(true);Object value=field.get(manager);
    int count=value==null?0:value instanceof java.util.Collection?((java.util.Collection<?>)value).size():value.getClass().isArray()?Array.getLength(value):-1;
    System.err.println("SHIRAZ_SAVED_STATE fragment_field="+name+" count="+count);
   }catch(ReflectiveOperationException|RuntimeException unavailable){System.err.println("SHIRAZ_SAVED_STATE fragment_field="+name+" unavailable=true");}
  }
 }
 public interface Factory { Activity create(); }
 private void traceFragments(String phase){
  if(!TRACE)return;
  try{
   Object manager=activity.getClass().getMethod("getSupportFragmentManager").invoke(activity);
   java.util.List<?> fragments=(java.util.List<?>)manager.getClass().getMethod("getFragments").invoke(manager);
   System.err.println("SHIRAZ_FRAGMENT_VIEWS phase="+phase+" count="+fragments.size());
   for(int i=0;i<Math.min(64,fragments.size());i++){
    Object fragment=fragments.get(i);Object value=fragment.getClass().getMethod("getView").invoke(fragment);
    android.view.View view=value instanceof android.view.View?(android.view.View)value:null;
    System.err.println("SHIRAZ_FRAGMENT_VIEWS index="+i+" view="+(view!=null)+" visibility="+(view==null?-1:view.getVisibility())+" alpha="+(view==null?-1:view.getAlpha())+" parent="+(view!=null&&view.getParent()!=null));
   }
  }catch(NoSuchMethodException absent){}catch(ReflectiveOperationException|RuntimeException unavailable){System.err.println("SHIRAZ_FRAGMENT_VIEWS phase="+phase+" unavailable=true");}
 }
 public interface Cleanup { void detached(Activity activity); }
 private final Factory factory;private final Cleanup cleanup;private final ActivityConfigurationPolicy policy;
 private final int targetSdk;private final Thread owner=Thread.currentThread();
 private java.util.function.BooleanSupplier taskRootQuery;
 public void setTaskRootQuery(java.util.function.BooleanSupplier query){thread();taskRootQuery=query;}
 private Activity activity;private boolean created,started,resumed,closed,transition,visible=true;
 private Activity permissionOwner;
 public ActivityLifecycle(Factory factory,Cleanup cleanup,ActivityConfigurationPolicy policy,int targetSdk){if(factory==null||cleanup==null||policy==null)throw new NullPointerException();this.factory=factory;this.cleanup=cleanup;this.policy=policy;this.targetSdk=targetSdk;}
 private void thread(){if(Thread.currentThread()!=owner)throw new IllegalStateException("Activity lifecycle must run on its owner thread");}
 private void enter(){thread();if(closed||transition)throw new IllegalStateException("Activity lifecycle is closed or transitioning");transition=true;}
 private static Object invoke(Activity value,String name,Class<?>[] types,Object... args){
  long begin=TRACE?System.nanoTime():0;
  try{Method method=Activity.class.getDeclaredMethod(name,types);method.setAccessible(true);return method.invoke(value,args);}
  catch(InvocationTargetException error){Throwable cause=error.getCause();if(cause instanceof RuntimeException)throw (RuntimeException)cause;if(cause instanceof Error)throw (Error)cause;throw new IllegalStateException("Activity callback failed: "+name,cause);}
  catch(ReflectiveOperationException error){throw new IllegalStateException("Activity callback unavailable: "+name,error);}
  finally{timing(name,begin);}
 }
 private void dispatch(int kind,Bundle bundle){activity.shirazDispatchLifecycle(kind,2,bundle);}
 private void call(String name){int kind=name.equals("onStart")?1:name.equals("onResume")?2:-1;if(kind>=0)activity.shirazDispatchLifecycle(kind,0,null);invoke(activity,name,new Class<?>[0]);}
 private void state(String name,Bundle bundle){int kind=name.equals("onCreate")?0:name.equals("onSaveInstanceState")?5:-1;if(kind>=0)activity.shirazDispatchLifecycle(kind,0,bundle);invoke(activity,name,new Class<?>[]{Bundle.class},bundle);if(kind==5){activity.shirazSaveFragments(bundle);dispatch(5,bundle);}}
 public Activity current(){thread();if(activity==null)throw new IllegalStateException("No live activity");return activity;}
 private void launch(Bundle state,Object retained,android.content.Intent intent,PermissionRequests permissions){
  traceState("launch",state);
  long begin=TRACE?System.nanoTime():0;
  activity=factory.create();if(activity==null)throw new IllegalStateException("Activity factory returned null");
  timing("factory",begin);
  activity.shirazSetTaskRootQuery(taskRootQuery);
  if(state!=null)activity.setIntent(intent);
  activity.shirazSetLifecycleState(false,false,retained);
  activity.shirazSetPermissionLifecycle(this);
  activity.shirazRestorePermissionRequests(permissions);
  activity.shirazPrepareFragments(state);state("onCreate",state);created=true;activity.shirazMoveFragments(2);dispatch(0,state);
  traceFragments("created");
  if(activity.isFinishing())return;
  call("onStart");started=true;activity.shirazMoveFragments(3);dispatch(1,null);
  if(state!=null)state("onRestoreInstanceState",state);
  traceFragments("restored");
  state("onPostCreate",state);
  if(activity.isFinishing())return;
  if(!visible){stop();return;}
  call("onResume");resumed=true;activity.shirazMoveFragments(4);call("onPostResume");dispatch(2,null);
  traceFragments("resumed");
 }
 public void start(){start(true);}
 public void start(boolean visible){enter();try{if(activity!=null)throw new IllegalStateException("Activity already started");this.visible=visible;launch(null,null,null,null);}finally{transition=false;}}
 /** Restore resumes explicitly, so result/intent delivery can precede onResume. */
 public void setVisible(boolean value){enter();try{requireCreated();visible=value;if(!value){pause();stop();}}finally{transition=false;}}
 /** Pause before launching a covering activity; a failed launch can resume this instance. */
 public void pauseForLaunch(){enter();try{requireCreated();pause();}finally{transition=false;}}
 /** A permission activity covers the caller without stopping it. Apps such as
  * QR scanners start the preview in onResume after the permission result. */
 public void permissionDialog(Activity caller,boolean showing){
  thread();
  if(closed||activity!=caller||!created)return;
  if(showing){
   if(!resumed||caller.isFinishing())return;
   enter();
   try{permissionOwner=caller;pause();}finally{transition=false;}
  }else if(permissionOwner==caller){
   permissionOwner=null;
   if(started&&visible&&!caller.isFinishing()&&!caller.isDestroyed())resumeFromBackStack();
  }
 }
 /** Stop only after the covering activity has resumed. Keep this instance and its state. */
 public void stopCovered(){enter();try{requireCreated();if(resumed)throw new IllegalStateException("Pause activity before covering it");stop();}finally{transition=false;}}
 /** Return from a covering activity without onCreate or configuration-retention callbacks. */
 public void resumeFromBackStack(){
  enter();try{
   requireCreated();if(activity.isFinishing())throw new IllegalStateException("Cannot resume a finishing activity");if(!visible)return;
   if(!started){call("onRestart");call("onStart");started=true;activity.shirazMoveFragments(3);dispatch(1,null);}
   if(permissionOwner==activity)return;
   if(!resumed){call("onResume");resumed=true;activity.shirazMoveFragments(4);call("onPostResume");dispatch(2,null);windowVisibility(android.view.View.VISIBLE);}
  }finally{transition=false;}
 }
 /** Deliver a new launch to a retained instance. Android leaves getIntent unchanged. */
 public void newIntent(android.content.Intent intent){
  if(intent==null)throw new NullPointerException("intent");enter();try{requireCreated();if(resumed)throw new IllegalStateException("Pause activity before delivering a new intent");invoke(activity,"onNewIntent",new Class<?>[]{android.content.Intent.class},intent);}finally{transition=false;}
 }
 private void requireCreated(){if(activity==null||!created)throw new IllegalStateException("Activity not created");}
 private void pause(){if(resumed){resumed=false;activity.shirazDispatchLifecycle(3,0,null);try{activity.shirazMoveFragments(3);}finally{call("onPause");dispatch(3,null);}}}
 private void windowVisibility(int visibility){android.view.View root=activity.shirazContentView();if(root!=null)root.shirazSetWindowVisibility(visibility);}
 private void stop(){if(started){started=false;activity.shirazDispatchLifecycle(4,0,null);try{try{activity.shirazMoveFragments(2);}finally{call("onStop");dispatch(4,null);}}finally{windowVisibility(android.view.View.GONE);}}}
 private void destroy(){
  Activity old=activity;if(old==null)return;
  permissionOwner=null;
  try{try{if(created)old.shirazDispatchLifecycle(6,0,null);old.shirazDestroyFragments();}finally{if(created){created=false;old.shirazSetDestroyed();call("onDestroy");dispatch(6,null);}}}finally{old.shirazSetDestroyed();try{old.shirazReleaseServiceBindings();}finally{try{old.shirazReleaseWindow();}finally{activity=null;cleanup.detached(old);}}}
 }
 public boolean reconfigure(Configuration configuration,int changes,Runnable apply){return reconfigure(configuration,changes,changes,apply);}
 public boolean reconfigure(Configuration before,Configuration configuration,int changes,Runnable apply){return reconfigure(configuration,changes,policy.significantChanges(before,configuration,changes),apply);}
 // A single configure is immediate. During a drag, update the real resources
 // and layout on every frame, but only restart for the final resource bucket.
 private static final long RESIZE_QUIET_MS=80;
 private long lastResizeMs=-1;
 private Configuration deferredFrom;
 public boolean resize(Configuration before,Configuration next,int changes,Runnable apply,long now){
  thread();
  boolean dragging=lastResizeMs>=0&&now>=lastResizeMs&&now-lastResizeMs<RESIZE_QUIET_MS;
  lastResizeMs=now;
  if(deferredFrom!=null){
   before=deferredFrom;
   changes=new Configuration(before).updateFrom(next);
  }
  int significant=policy.significantChanges(before,next,changes);
  if(dragging&&before.densityDpi==next.densityDpi&&policy.requiresRecreation(significant)){
   enter();
   try {
    requireCreated();
    if(deferredFrom==null)deferredFrom=new Configuration(before);
    apply.run();
    return false;
   }finally{transition=false;}
  }
  deferredFrom=null;
  return reconfigure(next,changes,significant,apply);
 }
 /** Finish a live drag once quiet, or before dispatching input into the new layout. */
 public boolean settleResize(long now,boolean force){
  thread();
  if(force)lastResizeMs=-1;
  if(deferredFrom==null||(!force&&now-lastResizeMs<RESIZE_QUIET_MS))return false;
  deferredFrom=null;
  if(activity.isFinishing())return false;
  recreate();
  return true;
 }
 private boolean reconfigure(Configuration configuration,int changes,int significant,Runnable apply){
  if(configuration==null||apply==null)throw new NullPointerException();enter();
  try{
   if(activity==null)throw new IllegalStateException("Activity not started");
   if(changes==0||activity.isFinishing()){apply.run();return false;}
   if(!policy.requiresRecreation(significant)){apply.run();activity.onConfigurationChanged(new Configuration(configuration));return false;}
   replace(apply);return true;
  }finally{transition=false;}
 }
 /** Explicit application request, independent of manifest configChanges. */
 public void recreate(){enter();try{requireCreated();if(!activity.isFinishing())replace(new Runnable(){public void run(){}});}finally{transition=false;}}
 private void replace(Runnable apply){
   deferredFrom=null;
   activity.shirazSetLifecycleState(true,false,activity.getLastNonConfigurationInstance());pause();
   Bundle saved=new Bundle();
   if(targetSdk<28)state("onSaveInstanceState",saved);
   stop();if(targetSdk>=28)state("onSaveInstanceState",saved);
   traceState("saved",saved);
   Object retained=activity.onRetainNonConfigurationInstance();
   android.content.Intent intent=activity.getIntent();
   PermissionRequests permissions=activity.shirazTakePermissionRequests();
   Activity previous=activity;
   try{destroy();apply.run();launch(saved,retained,intent,permissions);DesktopFilePicker.recreated(previous,activity);}catch(RuntimeException|Error failure){if(permissions!=null)permissions.close();throw failure;}
 }

 @Override public void close(){close(null);}
 public void close(Runnable hidden){thread();if(closed)return;if(transition)throw new IllegalStateException("Activity lifecycle is transitioning");transition=true;
  try{try{pause();}finally{try{boolean wasStarted=started;stop();if(wasStarted&&activity!=null){activity.onTrimMemory(android.content.ComponentCallbacks2.TRIM_MEMORY_UI_HIDDEN);if(hidden!=null)hidden.run();}}finally{destroy();}}}finally{closed=true;transition=false;}
 }
}

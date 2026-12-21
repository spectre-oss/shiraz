// SPDX-License-Identifier: GPL-3.0-only
import android.content.*;
import android.content.res.Configuration;
import shiraz.runtime.*;
import org.shiraz.fixture.LifecycleFixture;
import java.util.Properties;
public final class ActivityLifecycleSmoke {
 static void check(boolean value,String message){if(!value)throw new AssertionError(message+": "+LifecycleFixture.events);}
 private static Configuration size(int width,int height){Configuration c=new Configuration();c.screenWidthDp=width;c.screenHeightDp=height;c.smallestScreenWidthDp=Math.min(width,height);return c;}
 private static void buckets(final Context context,Properties metadata){
  ActivityConfigurationPolicy policy=new ActivityConfigurationPolicy(metadata,"sample.Main",27);Configuration qualifier=new Configuration();qualifier.screenWidthDp=600;policy.setSizeConfigurations(new Configuration[]{qualifier});
  final int[] detached={0};ActivityLifecycle life=new ActivityLifecycle(new ActivityLifecycle.Factory(){public android.app.Activity create(){return new LifecycleFixture.Sample(context);}},new ActivityLifecycle.Cleanup(){public void detached(android.app.Activity activity){detached[0]++;}},policy,27);
  life.start();LifecycleFixture.Sample first=(LifecycleFixture.Sample)life.current();first.value=79;LifecycleFixture.events.clear();
  check(!life.reconfigure(size(650,800),size(640,790),0xc00,new Runnable(){public void run(){LifecycleFixture.events.add("apply");}}),"same bucket recreated");check(life.current()==first&&detached[0]==0&&LifecycleFixture.events.toString().equals("[apply, configuration]"),"same bucket resources apply before callback without detaching");
  LifecycleFixture.events.clear();check(life.reconfigure(size(640,790),size(599,790),0xc00,new Runnable(){public void run(){LifecycleFixture.events.add("apply");}}),"resource bucket boundary not recreated");check(life.current()!=first&&detached[0]==1&&((LifecycleFixture.Sample)life.current()).value==79,"crossing restores activity state");life.close();
 }
 private static void liveResize(final Context context,Properties metadata){
  ActivityConfigurationPolicy policy=new ActivityConfigurationPolicy(metadata,"sample.Main",27);
  Configuration qualifier=new Configuration();qualifier.screenWidthDp=600;
  policy.setSizeConfigurations(new Configuration[]{qualifier});
  final int[] changes={0},detached={0};
  Runnable apply=new Runnable(){public void run(){changes[0]++;}};
  ActivityLifecycle life=new ActivityLifecycle(new ActivityLifecycle.Factory(){public android.app.Activity create(){return new LifecycleFixture.Sample(context);}},new ActivityLifecycle.Cleanup(){public void detached(android.app.Activity activity){detached[0]++;}},policy,27);
  life.start();
  LifecycleFixture.Sample first=(LifecycleFixture.Sample)life.current();first.value=85;
  check(!life.resize(size(550,790),size(570,790),0xc00,apply,100),"ordinary relayout");
  check(!life.resize(size(570,790),size(605,790),0xc00,apply,123),"restart during drag");
  check(!life.resize(size(605,790),size(615,790),0xc00,apply,148),"second restart during drag");
  check(!life.settleResize(165,false)&&changes[0]==3&&detached[0]==0,"live sizes applied without restart");
  check(!life.resize(size(615,790),size(575,790),0xc00,apply,178),"drag back to source bucket");
  check(!life.settleResize(350,false)&&life.current()==first,"transient bucket change restarted");
  check(!life.resize(size(575,790),size(580,790),0xc00,apply,375),"start second drag");
  check(!life.resize(size(580,790),size(605,790),0xc00,apply,400),"early second drag restart");
  check(!life.resize(size(605,790),size(650,790),0xc00,apply,425),"lost original bucket");
  check(life.settleResize(550,false)&&!life.settleResize(580,false)&&detached[0]==1&&changes[0]==7,"single restart when quiet");
  check(first.isDestroyed()&&((LifecycleFixture.Sample)life.current()).value==85,"drag state not restored");
  check(!life.resize(size(650,790),size(620,790),0xc00,apply,700),"start third drag");
  check(!life.resize(size(620,790),size(590,790),0xc00,apply,725)&&life.settleResize(726,true),"input must settle first");
  check(life.resize(size(590,790),size(620,790),0xc00,apply,735),"isolated configure delayed");
  Configuration scaled=size(650,790);scaled.densityDpi=320;
  check(life.resize(size(620,790),scaled,0x1c00,apply,750)&&!life.settleResize(900,false),"density change delayed");
  check(changes[0]==11&&detached[0]==4,"live layout and restart counts");
  life.close();
 }
 private static void covered(final Context context,Properties metadata){
  final int[] created={0},detached={0};
  ActivityLifecycle life=new ActivityLifecycle(new ActivityLifecycle.Factory(){public android.app.Activity create(){created[0]++;return new LifecycleFixture.Sample(context);}},new ActivityLifecycle.Cleanup(){public void detached(android.app.Activity activity){detached[0]++;}},new ActivityConfigurationPolicy(metadata,"sample.Main",27),27);
  try{life.resumeFromBackStack();throw new AssertionError("uncreated activity resumed");}catch(IllegalStateException expected){}
  life.start();LifecycleFixture.Sample original=(LifecycleFixture.Sample)life.current();original.value=91;LifecycleFixture.events.clear();
  try{life.stopCovered();throw new AssertionError("resumed activity stopped without pause");}catch(IllegalStateException expected){}
  check(LifecycleFixture.events.isEmpty(),"invalid transition changed callbacks");
  life.pauseForLaunch();life.pauseForLaunch();check(LifecycleFixture.events.toString().equals("[pause:false]"),"pause exactly once");
  life.resumeFromBackStack();check(LifecycleFixture.events.toString().equals("[pause:false, resume, postResume]"),"failed covering launch resumes without restart");
  LifecycleFixture.events.clear();life.pauseForLaunch();life.stopCovered();life.stopCovered();
  check(LifecycleFixture.events.toString().equals("[pause:false, stop]")&&detached[0]==0&&!original.isDestroyed(),"covered instance retained");
  life.resumeFromBackStack();life.resumeFromBackStack();
  check(LifecycleFixture.events.toString().equals("[pause:false, stop, restart, start, resume, postResume]"),"back-stack restart order exactly once");
  check(life.current()==original&&original.value==91&&created[0]==1,"back navigation preserves live instance state");
  LifecycleFixture.events.clear();life.pauseForLaunch();life.stopCovered();life.close();life.close();
  check(LifecycleFixture.events.toString().equals("[pause:false, stop, destroy]")&&detached[0]==1,"closing covered activity destroys without duplicate pause/stop");
  try{life.resumeFromBackStack();throw new AssertionError("closed activity resumed");}catch(IllegalStateException expected){}
 }
 private static void stack(final Context context,final Properties metadata){
  final java.util.ArrayList<LifecycleFixture.Sample> made=new java.util.ArrayList<LifecycleFixture.Sample>();final int[] detached={0};
  ActivityStack stack=new ActivityStack(new ActivityStack.Factory(){public ActivityLifecycle create(final Intent intent){if("fail".equals(intent.getAction()))throw new IllegalArgumentException("launch failure");return new ActivityLifecycle(new ActivityLifecycle.Factory(){public android.app.Activity create(){LifecycleFixture.Sample a=new LifecycleFixture.Sample(context){protected void onCreate(android.os.Bundle state){super.onCreate(state);check(isTaskRoot()==("map".equals(intent.getAction())||"root".equals(intent.getAction())),"Task root available during onCreate");if("fail-create".equals(intent.getAction()))throw new IllegalArgumentException("create failure");}};a.setIntent(intent);made.add(a);return a;}},new ActivityLifecycle.Cleanup(){public void detached(android.app.Activity a){detached[0]++;}},new ActivityConfigurationPolicy(metadata,"sample.Main",27),27);}});
  check(stack.current()==null&&stack.size()==0&&!stack.finishTop(),"empty stack");
  Intent launch=new Intent("map").putExtra("value",1);stack.launch(launch);launch.putExtra("value",2);LifecycleFixture.Sample map=made.get(0);map.value=73;check(map.getIntent().getIntExtra("value",0)==1,"launch intent snapshot");
  check(map.isTaskRoot(),"Initial activity is task root");
  LifecycleFixture.events.clear();stack.launch(new Intent("download").addFlags(Intent.FLAG_ACTIVITY_FORWARD_RESULT));LifecycleFixture.Sample download=made.get(1);
  try{stack.launch(new Intent("other").addFlags(Intent.FLAG_ACTIVITY_FORWARD_RESULT));throw new AssertionError("Unsupported result handoff accepted");}catch(UnsupportedOperationException expected){}
  check(stack.size()==2&&stack.current()==download,"Rejected forwarding preserves stack");
  try{download.startActivityForResult(new Intent("other").addFlags(Intent.FLAG_ACTIVITY_FORWARD_RESULT),1);throw new AssertionError("Conflicting result request accepted");}catch(android.util.AndroidRuntimeException expected){}
  check(LifecycleFixture.events.toString().equals("[pause:false, create, start, postCreate, resume, postResume, stop]"),"new screen resumes before covered screen stops");
  check(map.isTaskRoot()&&!download.isTaskRoot(),"Root status distinguishes covered root and child");
  check(stack.current()==download&&stack.size()==2&&!map.isDestroyed()&&detached[0]==0,"push retains old activity");
  LifecycleFixture.events.clear();download.finish();check(stack.finishTop()&&stack.current()==map&&map.value==73&&download.isDestroyed(),"back restores map instance");
  check(LifecycleFixture.events.toString().equals("[pause:false, restart, start, resume, postResume, stop, destroy]"),"back lifecycle order");
  LifecycleFixture.events.clear();try{stack.launch(new Intent("fail"));throw new AssertionError("factory failure swallowed");}catch(IllegalArgumentException expected){}
  check(stack.current()==map&&stack.size()==1&&LifecycleFixture.events.toString().equals("[pause:false, resume, postResume]"),"failed launch restores current activity");
  stack.launch(new Intent("download"));map.finish();made.get(2).finish();check(stack.finishTop()&&stack.current()==null&&stack.size()==0&&map.isDestroyed(),"skip finished covered activity");
  stack.launch(new Intent("root"));LifecycleFixture.Sample root=(LifecycleFixture.Sample)stack.current();
  try{stack.launch(new Intent("fail-create"));throw new AssertionError("creation failure swallowed");}catch(IllegalArgumentException expected){check(expected.getMessage().equals("create failure"),"creation exception identity");}
  check(stack.current()==root&&stack.size()==1&&made.get(made.size()-1).isDestroyed(),"failed creation cleaned up and old screen resumed");
  for(int i=1;i<32;i++)stack.launch(new Intent("depth"));int count=made.size();
  try{stack.launch(new Intent("overflow"));throw new AssertionError("stack budget bypassed");}catch(IllegalStateException expected){}
  check(stack.size()==32&&made.size()==count,"depth overflow rejected before creation");
  stack.close();stack.close();check(detached[0]==36,"all stack entries destroyed once");try{stack.launch(new Intent("closed"));throw new AssertionError("closed stack launched");}catch(IllegalStateException expected){}
 }
 private static final java.util.ArrayList<Intent> delivered=new java.util.ArrayList<Intent>();
 public static class RetainedMap extends LifecycleFixture.Sample {public RetainedMap(Context c){super(c);}protected void onNewIntent(Intent value){delivered.add(value);LifecycleFixture.events.add("newIntent");}}
 public static class DownloadScreen extends LifecycleFixture.Sample {public DownloadScreen(Context c){super(c);}}
 private static void retainedLaunches(final Context context,final Properties metadata){
  final int[] created={0},detached={0};delivered.clear();
  ActivityStack stack=new ActivityStack(new ActivityStack.Factory(){public ActivityLifecycle create(final Intent intent){return new ActivityLifecycle(new ActivityLifecycle.Factory(){public android.app.Activity create(){created[0]++;LifecycleFixture.Sample a=intent.getComponent().getClassName().equals(RetainedMap.class.getName())?new RetainedMap(context):new DownloadScreen(context);a.setIntent(intent);a.shirazBindComponent(intent.getComponent());return a;}},new ActivityLifecycle.Cleanup(){public void detached(android.app.Activity a){detached[0]++;}},new ActivityConfigurationPolicy(metadata,"sample.Main",27),27);}});
  Intent map=new Intent("initial").setComponent(new ComponentName("sample",RetainedMap.class.getName())),download=new Intent().setComponent(new ComponentName("sample",DownloadScreen.class.getName()));
  stack.launch(map,2);android.app.Activity original=stack.current();stack.launch(download);LifecycleFixture.events.clear();
  Intent returned=new Intent(map).setAction("return");stack.launch(returned,2);returned.setAction("mutated");
  check(stack.size()==1&&stack.current()==original&&created[0]==2&&detached[0]==1,"singleTask clears above and reuses map");
  check(delivered.size()==1&&delivered.get(0).getAction().equals("return")&&original.getIntent().getAction().equals("initial"),"new intent snapshot without replacing getIntent");
  check(LifecycleFixture.events.toString().equals("[pause:false, stop, destroy, newIntent, restart, start, resume, postResume]"),"retained task launch callbacks");
  stack.launch(map,1);check(stack.current()==original&&created[0]==2&&delivered.size()==2,"singleTop reuses top");stack.launch(download);stack.launch(map,1);check(stack.size()==3&&stack.current()!=original&&created[0]==4,"singleTop does not search below top");
  try{stack.launch(map,3);throw new AssertionError("unsupported separate task accepted");}catch(UnsupportedOperationException expected){}check(stack.size()==3,"unsupported launch preserves stack");
  android.app.Activity newMap=stack.current();stack.launch(new Intent(download).addFlags(Intent.FLAG_ACTIVITY_REORDER_TO_FRONT));check(stack.size()==3&&stack.current().getClass()==DownloadScreen.class&&created[0]==4&&detached[0]==1,"reorder retains intermediate activities");stack.current().finish();stack.finishTop();check(stack.current()==newMap&&stack.size()==2&&detached[0]==2,"Back after reorder restores previous top");stack.close();check(detached[0]==4,"retained task cleanup");
 }
 private static class RecordingCallbacks implements android.app.Application.ActivityLifecycleCallbacks {
  final String label;final java.util.List<String> events;
  RecordingCallbacks(String label,java.util.List<String> events){this.label=label;this.events=events;}
  void record(String event){events.add(label+":"+event);}
  public void onActivityPreCreated(android.app.Activity activity,android.os.Bundle state){record("PreCreated");}
  public void onActivityPreStarted(android.app.Activity activity){record("PreStarted");}
  public void onActivityPreResumed(android.app.Activity activity){record("PreResumed");}
  public void onActivityPrePaused(android.app.Activity activity){record("PrePaused");}
  public void onActivityPreStopped(android.app.Activity activity){record("PreStopped");}
  public void onActivityPreSaveInstanceState(android.app.Activity activity,android.os.Bundle state){record("PreSaveInstanceState");}
  public void onActivityPreDestroyed(android.app.Activity activity){record("PreDestroyed");}
  public void onActivityCreated(android.app.Activity activity,android.os.Bundle state){record("Created");}
  public void onActivityStarted(android.app.Activity activity){record("Started");}
  public void onActivityResumed(android.app.Activity activity){record("Resumed");}
  public void onActivityPaused(android.app.Activity activity){record("Paused");}
  public void onActivityStopped(android.app.Activity activity){record("Stopped");}
  public void onActivitySaveInstanceState(android.app.Activity activity,android.os.Bundle state){record("SaveInstanceState");}
  public void onActivityDestroyed(android.app.Activity activity){record("Destroyed");}
  public void onActivityPostCreated(android.app.Activity activity,android.os.Bundle state){record("PostCreated");}
  public void onActivityPostStarted(android.app.Activity activity){record("PostStarted");}
  public void onActivityPostResumed(android.app.Activity activity){record("PostResumed");}
  public void onActivityPostPaused(android.app.Activity activity){record("PostPaused");}
  public void onActivityPostStopped(android.app.Activity activity){record("PostStopped");}
  public void onActivityPostSaveInstanceState(android.app.Activity activity,android.os.Bundle state){record("PostSaveInstanceState");}
  public void onActivityPostDestroyed(android.app.Activity activity){record("PostDestroyed");}
 }
 private static void scopedCallbacks(){
  final java.util.List<String> events=new java.util.ArrayList<String>();
  final android.app.Application app=new android.app.Application();
  app.registerActivityLifecycleCallbacks(new RecordingCallbacks("G",events));
  Properties metadata=new Properties();metadata.setProperty("activity.count","1");metadata.setProperty("activity.0.name","sample.Main");
  ActivityLifecycle life=new ActivityLifecycle(new ActivityLifecycle.Factory(){public android.app.Activity create(){
   return new android.app.Activity(){
    {attachBaseContext(app);registerActivityLifecycleCallbacks(new RecordingCallbacks("A",events));registerActivityLifecycleCallbacks(new RecordingCallbacks("B",events));}
    protected void onCreate(android.os.Bundle state){
     events.add("body:before");super.onCreate(state);events.add("body:after");
     registerActivityLifecycleCallbacks(new RecordingCallbacks("L",events){public void onActivityPostCreated(android.app.Activity activity,android.os.Bundle saved){super.onActivityPostCreated(activity,saved);activity.unregisterActivityLifecycleCallbacks(this);}});
    }
   };
  }},new ActivityLifecycle.Cleanup(){public void detached(android.app.Activity activity){}},new ActivityConfigurationPolicy(metadata,"sample.Main",29),29);
  life.start();life.close();
  java.util.List<String> expected=new java.util.ArrayList<String>();
  java.util.Collections.addAll(expected,"G:PreCreated","A:PreCreated","B:PreCreated","body:before","G:Created","A:Created","B:Created","body:after","A:PostCreated","B:PostCreated","L:PostCreated","G:PostCreated");
  for(String event:new String[]{"Started","Resumed","Paused","Stopped","Destroyed"}){
   boolean reverse=event.equals("Paused")||event.equals("Stopped")||event.equals("Destroyed");
   String first=reverse?"B:":"A:",second=reverse?"A:":"B:";
   java.util.Collections.addAll(expected,"G:Pre"+event,first+"Pre"+event,second+"Pre"+event);
   if(!reverse)expected.add("G:"+event);
   java.util.Collections.addAll(expected,first+event,second+event);
   if(reverse)expected.add("G:"+event);
   java.util.Collections.addAll(expected,first+"Post"+event,second+"Post"+event,"G:Post"+event);
  }
  if(!events.equals(expected))throw new AssertionError("Lifecycle callback order: "+events+" expected "+expected);
 }
 public static class TaskScreen extends LifecycleFixture.Sample {
  int intents,results,starts,stops,resumes;
  TaskScreen(Context context){super(context);}
  protected void onStart(){super.onStart();starts++;}
  protected void onStop(){super.onStop();stops++;}
  protected void onResume(){super.onResume();resumes++;}
  void checkFirstLaunch(){check(starts==1&&stops==0&&resumes==1,"unexpected initial stop/restart");}
  protected void onNewIntent(Intent intent){intents++;}
  protected void onActivityResult(int request,int result,Intent data){results++;}
 }
 private static void tasks(final Context context,final Properties metadata){
  final java.util.ArrayList<TaskScreen> made=new java.util.ArrayList<TaskScreen>();final int[] destroyed={0};
  ActivityTasks tasks=new ActivityTasks(new ActivityStack.Factory(){public ActivityLifecycle create(final Intent intent){
   return new ActivityLifecycle(new ActivityLifecycle.Factory(){public android.app.Activity create(){
    TaskScreen screen=new TaskScreen(context){protected void onCreate(android.os.Bundle state){super.onCreate(state);if("fail".equals(intent.getAction()))throw new IllegalStateException("task create failure");}};
    screen.setIntent(intent);screen.shirazBindComponent(intent.getComponent(),screen.getClass().getName());made.add(screen);return screen;
   }},new ActivityLifecycle.Cleanup(){public void detached(android.app.Activity activity){destroyed[0]++;}},new ActivityConfigurationPolicy(metadata,"sample.Main",27),27);
  }},new ActivityStack.Activation(){public void prepare(ActivityLifecycle lifecycle){}});
  Intent normal=new Intent().setComponent(new ComponentName("sample","Normal")),isolated=new Intent().setComponent(new ComponentName("sample","Isolated")),child=new Intent().setComponent(new ComponentName("sample","Child"));
  tasks.launch(normal);TaskScreen root=(TaskScreen)tasks.current();check(root.isTaskRoot(),"normal task root");
  root.checkFirstLaunch();
  tasks.launch(isolated,3);TaskScreen single=(TaskScreen)tasks.current();check(tasks.taskCount()==2&&tasks.size()==1&&single.isTaskRoot()&&!root.isDestroyed(),"isolated task root");
  single.checkFirstLaunch();
  tasks.launch(isolated,3);check(tasks.current()==single&&single.intents==1&&made.size()==2,"single instance reused");
  tasks.launch(child);TaskScreen nested=(TaskScreen)tasks.current();check(tasks.taskCount()==2&&tasks.size()==2&&!nested.isTaskRoot(),"child routed to normal task");
  nested.checkFirstLaunch();check(root.resumes==1,"covered task root resumed during switch");
  tasks.launch(isolated,3);check(tasks.current()==single&&single.intents==2&&tasks.size()==1,"isolated task retains no children");
  single.setResult(99,new Intent("result"));single.finish();check(tasks.finishTop()&&tasks.current()==nested&&tasks.taskCount()==1,"back returns to previous task");
  check(nested.results==0&&root.results==0,"cross-task result leaked");
  nested.finish();tasks.finishTop();check(tasks.current()==root,"normal task back stack preserved");
  try{tasks.launch(new Intent(isolated).setAction("fail"),3);throw new AssertionError("failed task accepted");}catch(IllegalStateException expected){check("task create failure".equals(expected.getMessage()),"task failure identity");}
  check(tasks.current()==root&&tasks.taskCount()==1&&!root.isDestroyed(),"failed task did not restore caller");
  tasks.setVisible(false);tasks.launch(isolated,3);TaskScreen last=(TaskScreen)tasks.current();
  check(last.resumes==0&&last.stops==1,"hidden task started in foreground");
  tasks.setVisible(true);check(last.resumes==1,"hidden task did not resume");
  root.finish();last.finish();tasks.finishTop();check(tasks.current()==null&&tasks.taskCount()==0,"covered finishing task retained");
  Intent perTask=new Intent().setComponent(new ComponentName("sample","PerTask"));
  tasks.launch(perTask,4);TaskScreen singlePerTask=(TaskScreen)tasks.current();check(tasks.taskCount()==1&&tasks.size()==1&&singlePerTask.isTaskRoot(),"singleInstancePerTask isolated root");
  tasks.launch(perTask,4);check(tasks.current()==singlePerTask&&singlePerTask.intents==1,"singleInstancePerTask reused");
  tasks.launch(isolated,3);TaskScreen single2=(TaskScreen)tasks.current();check(tasks.taskCount()==2&&single2!=singlePerTask,"singleInstance separates from singleInstancePerTask");
  single2.finish();check(tasks.finishTop()&&tasks.current()==singlePerTask&&tasks.taskCount()==1,"back returns to singleInstancePerTask task");
  tasks.close();tasks.close();check(destroyed[0]==made.size(),"task lifecycle cleanup count");
 }
 public static void main(String[] args)throws Exception {
  scopedCallbacks();
  final Context context=new ContextWrapper(null);
  Properties metadata=new Properties();metadata.setProperty("activity.count","1");metadata.setProperty("activity.0.name","sample.Main");metadata.setProperty("activity.0.config_changes","512");
  for(int sdk:new int[]{27,35}){
   final Intent launch=new Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER);
   LifecycleFixture.events.clear();final int[] detached={0},applied={0};
   ActivityLifecycle lifecycle=new ActivityLifecycle(new ActivityLifecycle.Factory(){public android.app.Activity create(){LifecycleFixture.Sample value=new LifecycleFixture.Sample(context);value.setIntent(launch);return value;}},new ActivityLifecycle.Cleanup(){public void detached(android.app.Activity a){detached[0]++;}},new ActivityConfigurationPolicy(metadata,"sample.Main",sdk),sdk);
   lifecycle.start();LifecycleFixture.Sample first=(LifecycleFixture.Sample)lifecycle.current();first.value=79;check(first.getIntent()==launch&&first.createdIntent==launch,"Launch intent before onCreate");final Intent replacement=new Intent(Intent.ACTION_VIEW,android.net.Uri.parse("geo:1,2")).putExtra("route",17);first.setIntent(replacement);check(first.getIntent()==replacement,"setIntent preserves reference");
   check(LifecycleFixture.events.toString().equals("[create, start, postCreate, resume, postResume]"),"launch order");
   LifecycleFixture.events.clear();check(!lifecycle.reconfigure(new Configuration(),512,new Runnable(){public void run(){applied[0]++;}}),"handled change recreated");check(lifecycle.current()==first&&LifecycleFixture.events.toString().equals("[configuration]"),"handled callback");
   LifecycleFixture.events.clear();check(lifecycle.reconfigure(new Configuration(),128,new Runnable(){public void run(){applied[0]++;LifecycleFixture.events.add("apply");}}),"unhandled change did not recreate");
   String middle=sdk<28?"save, stop":"stop, save";
   check(LifecycleFixture.events.toString().equals("[pause:true, "+middle+", retain, destroy, apply, create, start, restore, postCreate, resume, postResume]"),"recreation order");
   LifecycleFixture.Sample second=(LifecycleFixture.Sample)lifecycle.current();check(second!=first&&first.isDestroyed()&&!second.isChangingConfigurations()&&second.value==79&&second.restored&&detached[0]==1&&applied[0]==2,"replacement ownership/state");
   check(second.getIntent()==replacement&&second.createdIntent==replacement&&second.getIntent().getIntExtra("route",0)==17,"Replacement intent survives recreation before onCreate");second.setIntent(null);check(second.getIntent()==null,"Nullable intent setter");
   LifecycleFixture.events.clear();second.value=83;second.recreate();second.recreate();
   check(lifecycle.current()==second&&LifecycleFixture.events.isEmpty(),"recreate is deferred outside click callback");
   check(second.shirazTakeRecreationRequest()&&!second.shirazTakeRecreationRequest(),"repeated recreation requests coalesce");
   lifecycle.recreate();LifecycleFixture.Sample third=(LifecycleFixture.Sample)lifecycle.current();
   check(third!=second&&second.isDestroyed()&&third.value==83&&third.getIntent()==null&&detached[0]==2,"explicit recreation preserves saved state and nullable intent");
   check(LifecycleFixture.events.toString().equals("[pause:true, "+middle+", retain, destroy, create, start, restore, postCreate, resume, postResume]"),"explicit recreation lifecycle order");
   final Throwable[] wrongThread={null};Thread requester=new Thread(new Runnable(){public void run(){try{third.recreate();}catch(Throwable t){wrongThread[0]=t;}}});requester.start();requester.join();check(wrongThread[0] instanceof IllegalStateException,"cross-thread recreation rejected");
   second.recreate();check(!second.shirazTakeRecreationRequest(),"destroyed activity cannot request recreation");
   final Throwable[] cross={null};Thread worker=new Thread(new Runnable(){public void run(){try{lifecycle.current();}catch(Throwable t){cross[0]=t;}}});worker.start();worker.join();check(cross[0] instanceof IllegalStateException,"cross-thread lifecycle");
   LifecycleFixture.events.clear();lifecycle.close();lifecycle.close();check(LifecycleFixture.events.toString().equals("[pause:false, stop, destroy]")&&detached[0]==3,"final teardown");
  }
  buckets(context,metadata);liveResize(context,metadata);covered(context,metadata);stack(context,metadata);retainedLaunches(context,metadata);tasks(context,metadata);
  ActivityLifecycle failing=new ActivityLifecycle(new ActivityLifecycle.Factory(){public android.app.Activity create(){return new LifecycleFixture.Sample(context);}},new ActivityLifecycle.Cleanup(){public void detached(android.app.Activity a){}},new ActivityConfigurationPolicy(metadata,"sample.Main",27),27);failing.start();LifecycleFixture.events.clear();LifecycleFixture.failPause=true;
  try{failing.close();throw new AssertionError("callback failure hidden");}catch(IllegalStateException expected){check(expected.getMessage().equals("pause failure"),"failure identity");}finally{LifecycleFixture.failPause=false;}
  check(LifecycleFixture.events.toString().equals("[pause:false, stop, destroy]"),"failure cleanup");failing.close();
  System.out.println("ACTIVITY_LIFECYCLE_OK");
 }
}

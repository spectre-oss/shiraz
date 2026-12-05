// SPDX-License-Identifier: GPL-3.0-only
package android.view;
import android.os.Parcel;
/** Bounded pointer snapshots with full joystick and relative-mouse axis support; history and parcel transport remain unsupported. */
public final class MotionEvent extends InputEvent {
    public static final int ACTION_DOWN = 0, ACTION_UP = 1, ACTION_MOVE = 2, ACTION_CANCEL = 3, ACTION_OUTSIDE = 4;
    public static final int ACTION_POINTER_DOWN = 5, ACTION_POINTER_UP = 6, ACTION_HOVER_MOVE = 7, ACTION_SCROLL = 8, ACTION_HOVER_ENTER = 9, ACTION_HOVER_EXIT = 10, ACTION_BUTTON_PRESS = 11, ACTION_BUTTON_RELEASE = 12;
    public static final int ACTION_MASK = 255, ACTION_POINTER_INDEX_MASK = 0xff00, ACTION_POINTER_INDEX_SHIFT = 8;
    public static final int FLAG_WINDOW_IS_OBSCURED = 0x1, FLAG_WINDOW_IS_PARTIALLY_OBSCURED = 0x2, FLAG_IS_GENERATED_GESTURE = 0x8, FLAG_NO_FOCUS_CHANGE = 0x1000;
    public static final int BUTTON_PRIMARY = 1, BUTTON_SECONDARY = 2, BUTTON_TERTIARY = 4, BUTTON_BACK = 8, BUTTON_FORWARD = 16, BUTTON_STYLUS_PRIMARY = 32, BUTTON_STYLUS_SECONDARY = 64;
    public static final int TOOL_TYPE_UNKNOWN = 0, TOOL_TYPE_FINGER = 1, TOOL_TYPE_MOUSE = 3;
    public static final int CLASSIFICATION_NONE = 0, CLASSIFICATION_AMBIGUOUS_GESTURE = 1, CLASSIFICATION_DEEP_PRESS = 2, CLASSIFICATION_TWO_FINGER_SWIPE = 3, CLASSIFICATION_MULTI_FINGER_SWIPE = 4;
    public static final int AXIS_X=0;
    public static final int AXIS_Y=1;
    public static final int AXIS_PRESSURE=2;
    public static final int AXIS_SIZE=3;
    public static final int AXIS_TOUCH_MAJOR=4;
    public static final int AXIS_TOUCH_MINOR=5;
    public static final int AXIS_TOOL_MAJOR=6;
    public static final int AXIS_TOOL_MINOR=7;
    public static final int AXIS_ORIENTATION=8;
    public static final int AXIS_VSCROLL=9;
    public static final int AXIS_HSCROLL=10;
    public static final int AXIS_Z=11;
    public static final int AXIS_RX=12;
    public static final int AXIS_RY=13;
    public static final int AXIS_RZ=14;
    public static final int AXIS_HAT_X=15;
    public static final int AXIS_HAT_Y=16;
    public static final int AXIS_LTRIGGER=17;
    public static final int AXIS_RTRIGGER=18;
    public static final int AXIS_THROTTLE=19;
    public static final int AXIS_RUDDER=20;
    public static final int AXIS_WHEEL=21;
    public static final int AXIS_GAS=22;
    public static final int AXIS_BRAKE=23;
    public static final int AXIS_DISTANCE=24;
    public static final int AXIS_TILT=25;
    public static final int AXIS_SCROLL=26;
    public static final int AXIS_RELATIVE_X=27;
    public static final int AXIS_RELATIVE_Y=28;
    public static final int AXIS_GENERIC_1=32;
    public static final int AXIS_GENERIC_2=33;
    public static final int AXIS_GENERIC_3=34;
    public static final int AXIS_GENERIC_4=35;
    public static final int AXIS_GENERIC_5=36;
    public static final int AXIS_GENERIC_6=37;
    public static final int AXIS_GENERIC_7=38;
    public static final int AXIS_GENERIC_8=39;
    public static final int AXIS_GENERIC_9=40;
    public static final int AXIS_GENERIC_10=41;
    public static final int AXIS_GENERIC_11=42;
    public static final int AXIS_GENERIC_12=43;
    public static final int AXIS_GENERIC_13=44;
    public static final int AXIS_GENERIC_14=45;
    public static final int AXIS_GENERIC_15=46;
    public static final int AXIS_GENERIC_16=47;
    private static final String[] AXIS_NAMES={"AXIS_X", "AXIS_Y", "AXIS_PRESSURE", "AXIS_SIZE", "AXIS_TOUCH_MAJOR", "AXIS_TOUCH_MINOR", "AXIS_TOOL_MAJOR", "AXIS_TOOL_MINOR", "AXIS_ORIENTATION", "AXIS_VSCROLL", "AXIS_HSCROLL", "AXIS_Z", "AXIS_RX", "AXIS_RY", "AXIS_RZ", "AXIS_HAT_X", "AXIS_HAT_Y", "AXIS_LTRIGGER", "AXIS_RTRIGGER", "AXIS_THROTTLE", "AXIS_RUDDER", "AXIS_WHEEL", "AXIS_GAS", "AXIS_BRAKE", "AXIS_DISTANCE", "AXIS_TILT", "AXIS_SCROLL", "AXIS_RELATIVE_X", "AXIS_RELATIVE_Y", null, null, null, "AXIS_GENERIC_1", "AXIS_GENERIC_2", "AXIS_GENERIC_3", "AXIS_GENERIC_4", "AXIS_GENERIC_5", "AXIS_GENERIC_6", "AXIS_GENERIC_7", "AXIS_GENERIC_8", "AXIS_GENERIC_9", "AXIS_GENERIC_10", "AXIS_GENERIC_11", "AXIS_GENERIC_12", "AXIS_GENERIC_13", "AXIS_GENERIC_14", "AXIS_GENERIC_15", "AXIS_GENERIC_16"};
    public static String axisToString(int axis){return axis>=0&&axis<AXIS_NAMES.length&&AXIS_NAMES[axis]!=null?AXIS_NAMES[axis]:Integer.toString(axis);}
    public static int axisFromString(String name){
        if(name==null)throw new IllegalArgumentException("Axis name must not be null");
        for(int i=0;i<AXIS_NAMES.length;i++)if(name.equals(AXIS_NAMES[i]))return i;
        try{return Integer.parseInt(name);}catch(NumberFormatException error){return -1;}
    }
    public float getAxisValue(int axis){return getAxisValue(axis,0);}
    public float getAxisValue(int axis,int pointer){index(pointer);return coords[pointer].getAxisValue(axis);}
    public static MotionEvent shirazScroll(long time,float x,float y,float horizontal,float vertical){MotionEvent e=shirazObtain(time,time,ACTION_SCROLL,x,y,0x2002);e.buttons=0;e.coords[0].pressure=0;e.coords[0].hscroll=horizontal;e.coords[0].vscroll=vertical;return e;}
    public static MotionEvent shirazJoystick(long time,int deviceId,float lx,float ly,float rx,float ry,float lt,float rt,float hatX,float hatY){
        PointerProperties prop=new PointerProperties();prop.id=0;prop.toolType=TOOL_TYPE_UNKNOWN;
        PointerCoords coord=new PointerCoords();coord.x=lx;coord.y=ly;
        coord.setAxisValue(AXIS_Z,rx);coord.setAxisValue(AXIS_RZ,ry);
        coord.setAxisValue(AXIS_LTRIGGER,lt);coord.setAxisValue(AXIS_BRAKE,lt);
        coord.setAxisValue(AXIS_RTRIGGER,rt);coord.setAxisValue(AXIS_GAS,rt);
        coord.setAxisValue(AXIS_HAT_X,hatX);coord.setAxisValue(AXIS_HAT_Y,hatY);
        return obtain(time,time,ACTION_MOVE,1,new PointerProperties[]{prop},new PointerCoords[]{coord},0,0,1,1,deviceId,0,InputDevice.SOURCE_JOYSTICK,0);
    }
    public static MotionEvent shirazCapturedPointer(long down,long time,int action,float x,float y,float scrollX,float scrollY,int buttonState,int actionButton){
        PointerProperties prop=new PointerProperties();prop.id=0;prop.toolType=TOOL_TYPE_MOUSE;
        PointerCoords coord=new PointerCoords();coord.x=x;coord.y=y;coord.hscroll=scrollX;coord.vscroll=scrollY;
        coord.setAxisValue(AXIS_RELATIVE_X,x);coord.setAxisValue(AXIS_RELATIVE_Y,y);
        MotionEvent e=obtain(down,time,action,1,new PointerProperties[]{prop},new PointerCoords[]{coord},0,buttonState,1,1,0,0,InputDevice.SOURCE_MOUSE_RELATIVE,0);
        e.actionButton=actionButton;
        return e;
    }
    public static MotionEvent shirazMouseButton(long down,long time,int action,float x,float y,int buttonState,int actionButton){
        MotionEvent e=obtain(down,time,action,x,y,0);
        e.source=InputDevice.SOURCE_MOUSE;
        e.properties[0].toolType=TOOL_TYPE_MOUSE;
        e.coords[0].pressure=buttonState!=0?1:0;
        e.buttons=buttonState;
        e.actionButton=actionButton;
        return e;
    }
    public static String actionToString(int action){
        int kind=action&ACTION_MASK;
        if(kind==ACTION_POINTER_DOWN||kind==ACTION_POINTER_UP)return (kind==ACTION_POINTER_DOWN?"ACTION_POINTER_DOWN(":"ACTION_POINTER_UP(")+((action&ACTION_POINTER_INDEX_MASK)>>>ACTION_POINTER_INDEX_SHIFT)+")";
        String[] names={"ACTION_DOWN","ACTION_UP","ACTION_MOVE","ACTION_CANCEL","ACTION_OUTSIDE",null,null,"ACTION_HOVER_MOVE","ACTION_SCROLL","ACTION_HOVER_ENTER","ACTION_HOVER_EXIT","ACTION_BUTTON_PRESS","ACTION_BUTTON_RELEASE"};
        return action>=0&&action<names.length&&names[action]!=null?names[action]:Integer.toString(action);
    }
    public static String toolTypeToString(int tool){String[] names={"TOOL_TYPE_UNKNOWN","TOOL_TYPE_FINGER","TOOL_TYPE_STYLUS","TOOL_TYPE_MOUSE","TOOL_TYPE_ERASER"};return tool>=0&&tool<names.length?names[tool]:Integer.toString(tool);}
    public static String buttonStateToString(int state){
        String[] names={"BUTTON_PRIMARY","BUTTON_SECONDARY","BUTTON_TERTIARY","BUTTON_BACK","BUTTON_FORWARD","BUTTON_STYLUS_PRIMARY","BUTTON_STYLUS_SECONDARY"};
        if(state==0)return "0";StringBuilder out=new StringBuilder();
        for(int bit=0;bit<32;bit++)if((state&(1<<bit))!=0){if(out.length()!=0)out.append('|');out.append(bit<names.length?names[bit]:String.format(java.util.Locale.ROOT,"0x%08x",1<<bit));}
        return out.toString();
    }
    public int getActionButton(){live();return actionButton;}
    public void setActionButton(int button){live();actionButton=button;}
    @Override public String toString(){
        live();StringBuilder out=new StringBuilder("MotionEvent { action=").append(actionToString(action)).append(", actionButton=").append(buttonStateToString(actionButton));
        for(int i=0;i<coords.length;i++)out.append(", id[").append(i).append("]=").append(properties[i].id).append(", x[").append(i).append("]=").append(coords[i].x).append(", y[").append(i).append("]=").append(coords[i].y).append(", toolType[").append(i).append("]=").append(toolTypeToString(properties[i].toolType));
        return out.append(", buttonState=").append(buttonStateToString(buttons)).append(", metaState=").append(KeyEvent.metaStateToString(meta)).append(", flags=0x").append(Integer.toHexString(flags)).append(", edgeFlags=0x").append(Integer.toHexString(edge)).append(", pointerCount=").append(coords.length).append(", historySize=").append(getHistorySize()).append(", eventTime=").append(time).append(", downTime=").append(down).append(", deviceId=").append(device).append(", source=0x").append(Integer.toHexString(source)).append(" }").toString();
    }
    private long down, time;
    private int action, meta, device, edge, source, buttons, flags, actionButton, classification;
    private float precisionX, precisionY;
    private PointerProperties[] properties;
    private PointerCoords[] coords;
    private float[] rawX,rawY;
    private long[] historyTimes;
    private PointerCoords[][] historyCoords;
    private int historySize;
    public static final class PointerProperties {
        public int id=-1,toolType;
        public PointerProperties(){} public PointerProperties(PointerProperties other){copyFrom(other);}
        public void clear(){id=-1;toolType=0;} public void copyFrom(PointerProperties other){id=other.id;toolType=other.toolType;}
    }
    public static final class PointerCoords {
        public float hscroll,vscroll;
        public float x,y,pressure,size,touchMajor,touchMinor,toolMajor,toolMinor,orientation;
        private float[] extraAxes;
        public PointerCoords(){} public PointerCoords(PointerCoords other){copyFrom(other);}
        public void clear(){hscroll=vscroll=x=y=pressure=size=touchMajor=touchMinor=toolMajor=toolMinor=orientation=0;if(extraAxes!=null)java.util.Arrays.fill(extraAxes,0f);}
        public void copyFrom(PointerCoords other){hscroll=other.hscroll;vscroll=other.vscroll;x=other.x;y=other.y;pressure=other.pressure;size=other.size;touchMajor=other.touchMajor;touchMinor=other.touchMinor;toolMajor=other.toolMajor;toolMinor=other.toolMinor;orientation=other.orientation;extraAxes=other.extraAxes==null?null:other.extraAxes.clone();}
        public float getAxisValue(int axis){
            switch(axis){
                case AXIS_X:return x;
                case AXIS_Y:return y;
                case AXIS_PRESSURE:return pressure;
                case AXIS_SIZE:return size;
                case AXIS_TOUCH_MAJOR:return touchMajor;
                case AXIS_TOUCH_MINOR:return touchMinor;
                case AXIS_TOOL_MAJOR:return toolMajor;
                case AXIS_TOOL_MINOR:return toolMinor;
                case AXIS_ORIENTATION:return orientation;
                case AXIS_VSCROLL:return vscroll;
                case AXIS_HSCROLL:return hscroll;
                default:return (extraAxes!=null&&axis>=0&&axis<extraAxes.length)?extraAxes[axis]:0f;
            }
        }
        public void setAxisValue(int axis,float value){
            switch(axis){
                case AXIS_X:x=value;return;
                case AXIS_Y:y=value;return;
                case AXIS_PRESSURE:pressure=value;return;
                case AXIS_SIZE:size=value;return;
                case AXIS_TOUCH_MAJOR:touchMajor=value;return;
                case AXIS_TOUCH_MINOR:touchMinor=value;return;
                case AXIS_TOOL_MAJOR:toolMajor=value;return;
                case AXIS_TOOL_MINOR:toolMinor=value;return;
                case AXIS_ORIENTATION:orientation=value;return;
                case AXIS_VSCROLL:vscroll=value;return;
                case AXIS_HSCROLL:hscroll=value;return;
                default:
                    if(axis<0||axis>=256)throw new IllegalArgumentException("Axis out of range: "+axis);
                    if(extraAxes==null)extraAxes=new float[Math.max(48,axis+1)];
                    else if(axis>=extraAxes.length)extraAxes=java.util.Arrays.copyOf(extraAxes,axis+1);
                    extraAxes[axis]=value;
            }
        }
    }
    private boolean recycled;
    private MotionEvent() { }
    private void live() { if (recycled) throw new IllegalStateException("MotionEvent is recycled"); }
    private void index(int index) { live(); if(index<0||index>=coords.length)throw new IllegalArgumentException("Pointer index"); }
    private static void action(int value,int count){int masked=value&ACTION_MASK,at=(value&ACTION_POINTER_INDEX_MASK)>>ACTION_POINTER_INDEX_SHIFT;if(masked<0||masked>ACTION_BUTTON_RELEASE||(value&~0xffff)!=0||at<0||at>=count)throw new IllegalArgumentException("Pointer action/index");}
    public static MotionEvent obtain(long down,long time,int action,float x,float y,int meta){return obtain(down,time,action,x,y,1,1,meta,1,1,0,0);}
    public static MotionEvent obtain(long down,long time,int action,float x,float y,float pressure,float size,int meta,float px,float py,int device,int edge){
        PointerProperties prop=new PointerProperties();prop.id=0;PointerCoords coord=new PointerCoords();coord.x=x;coord.y=y;coord.pressure=pressure;coord.size=size;
        return obtain(down,time,action,1,new PointerProperties[]{prop},new PointerCoords[]{coord},meta,0,px,py,device,edge,0,0);
    }
    public static MotionEvent obtain(long down,long time,int action,int count,PointerProperties[] properties,PointerCoords[] coords,int meta,int buttons,float px,float py,int device,int edge,int source,int flags){
        if(count<1||count>32||properties==null||coords==null||properties.length<count||coords.length<count)throw new IllegalArgumentException("Pointer array/count");
        action(action,count);if((flags&~(FLAG_WINDOW_IS_OBSCURED|FLAG_WINDOW_IS_PARTIALLY_OBSCURED|FLAG_IS_GENERATED_GESTURE|FLAG_NO_FOCUS_CHANGE))!=0)throw new UnsupportedOperationException("Motion event flags");
        MotionEvent event=new MotionEvent();event.down=down;event.time=time;event.action=action;event.meta=meta;event.buttons=buttons;event.precisionX=px;event.precisionY=py;event.device=device;event.edge=edge;event.source=source;event.flags=flags;
        event.properties=new PointerProperties[count];event.coords=new PointerCoords[count];event.rawX=new float[count];event.rawY=new float[count];int ids=0;
        for(int i=0;i<count;i++){PointerProperties prop=properties[i];PointerCoords coord=coords[i];if(prop==null||coord==null||prop.id<0||prop.id>31||(ids&(1<<prop.id))!=0||!Float.isFinite(coord.x)||!Float.isFinite(coord.y))throw new IllegalArgumentException("Invalid pointer identity/coordinate");ids|=1<<prop.id;event.properties[i]=new PointerProperties(prop);event.coords[i]=new PointerCoords(coord);event.rawX[i]=coord.x;event.rawY[i]=coord.y;}
        return event;
    }
    public static MotionEvent obtain(long down,long time,int action,int count,PointerProperties[] properties,PointerCoords[] coords,int meta,int buttons,float px,float py,int device,int edge,int source,int displayId,int flags,int classification){
        MotionEvent event=obtain(down,time,action,count,properties,coords,meta,buttons,px,py,device,edge,source,flags);
        event.classification=classification;
        return event;
    }
    public static MotionEvent obtain(MotionEvent source){source.live();MotionEvent event=obtain(source.down,source.time,source.action,source.coords.length,source.properties,source.coords,source.meta,source.buttons,source.precisionX,source.precisionY,source.device,source.edge,source.source,source.flags);event.actionButton=source.actionButton;event.classification=source.classification;event.rawX=source.rawX.clone();event.rawY=source.rawY.clone();
        if(source.historySize>0){event.historySize=source.historySize;event.historyTimes=java.util.Arrays.copyOf(source.historyTimes,source.historySize);event.historyCoords=new PointerCoords[source.historySize][];for(int h=0;h<source.historySize;h++){event.historyCoords[h]=new PointerCoords[source.coords.length];for(int p=0;p<source.coords.length;p++)event.historyCoords[h][p]=new PointerCoords(source.historyCoords[h][p]);}}
        return event;}
    public int getPointerIdBits(){live();int bits=0;for(PointerProperties prop:properties)bits|=1<<prop.id;return bits;}
    public MotionEvent split(int bits){
        live();bits&=getPointerIdBits();int count=Integer.bitCount(bits);if(count==0)throw new IllegalArgumentException("Empty pointer subset");
        PointerProperties[] props=new PointerProperties[count];PointerCoords[] points=new PointerCoords[count];int at=0,changed=-1;float[] rx=new float[count],ry=new float[count];
        for(int i=0;i<coords.length;i++)if((bits&(1<<properties[i].id))!=0){if(i==getActionIndex())changed=at;props[at]=properties[i];points[at]=coords[i];rx[at]=rawX[i];ry[at]=rawY[i];at++;}
        int next=action,masked=getActionMasked();if(masked==ACTION_POINTER_DOWN||masked==ACTION_POINTER_UP)next=changed<0?ACTION_MOVE:count==1?(masked==ACTION_POINTER_DOWN?ACTION_DOWN:ACTION_UP):masked|(changed<<8);
        MotionEvent result=obtain(down,time,next,count,props,points,meta,buttons,precisionX,precisionY,device,edge,source,flags);result.actionButton=actionButton;result.rawX=rx;result.rawY=ry;return result;
    }
    public void getPointerProperties(int index,PointerProperties out){index(index);out.copyFrom(properties[index]);}
    public void getPointerCoords(int index,PointerCoords out){index(index);out.copyFrom(coords[index]);}
    public static MotionEvent obtainNoHistory(MotionEvent source) { return obtain(source); }
    public static MotionEvent shirazObtain(long down, long time, int action, float x, float y, int source) {
        MotionEvent event = obtain(down, time, action, x, y, 0);
        event.source = source;
        event.coords[0].pressure = action == ACTION_UP || action == ACTION_CANCEL || action == ACTION_HOVER_MOVE ? 0 : 1;
        event.properties[0].toolType=source==0x2002?TOOL_TYPE_MOUSE:source==0x1002?TOOL_TYPE_FINGER:TOOL_TYPE_UNKNOWN;
        event.buttons = source == 0x2002 && event.coords[0].pressure != 0 ? BUTTON_PRIMARY : 0;
        return event;
    }
    public static MotionEvent shirazTouch(long down,long time,int action,int[] ids,float[] xs,float[] ys,float[] pressures) {
        if(ids==null||xs==null||ys==null||pressures==null||ids.length<1||ids.length>32||ids.length!=xs.length||ids.length!=ys.length||ids.length!=pressures.length)throw new IllegalArgumentException("Touch arrays");
        PointerProperties[] props=new PointerProperties[ids.length];PointerCoords[] points=new PointerCoords[ids.length];
        for(int i=0;i<ids.length;i++){props[i]=new PointerProperties();props[i].id=ids[i];props[i].toolType=TOOL_TYPE_FINGER;points[i]=new PointerCoords();points[i].x=xs[i];points[i].y=ys[i];points[i].pressure=pressures[i];}
        return obtain(down,time,action,ids.length,props,points,0,0,1,1,0,0,0x1002,0);
    }
    public void recycle() {}
    public int getAction() { live(); return action; }
    public int getActionMasked() { return getAction() & ACTION_MASK; }
    public int getFlags(){live();return flags;}
    public int getActionIndex() { live(); return (action&ACTION_POINTER_INDEX_MASK)>>ACTION_POINTER_INDEX_SHIFT; }
    public void setAction(int value) { live(); action(value,coords.length); action = value; }
    public long getDownTime() { live(); return down; }
    public long getEventTime() { live(); return time; }
    public int getPointerCount() { live(); return coords.length; }
    public int getPointerId(int index) { index(index); return properties[index].id; }
    public int findPointerIndex(int id) { live();for(int i=0;i<properties.length;i++)if(properties[i].id==id)return i;return -1; }
    public float getX() { live(); return coords[0].x; }
    public float getY() { live(); return coords[0].y; }
    public float getX(int index) { index(index); return coords[index].x; }
    public float getY(int index) { index(index); return coords[index].y; }
    public float getRawX() { live(); return rawX[0]; }
    public float getRawY() { live(); return rawY[0]; }
    public float getRawX(int pointerIndex) { index(pointerIndex); return rawX[pointerIndex]; }
    public float getRawY(int pointerIndex) { index(pointerIndex); return rawY[pointerIndex]; }
    public int getClassification() { live(); return classification; }
    public float getPressure() { live(); return coords[0].pressure; }
    public float getPressure(int index) { index(index); return coords[index].pressure; }
    public float getSize() { live(); return coords[0].size; }
    public float getSize(int index) { index(index); return coords[index].size; }
    public float getTouchMajor() { return getTouchMajor(0); }
    public float getTouchMinor() { return getTouchMinor(0); }
    public float getToolMajor() { return getToolMajor(0); }
    public float getToolMinor() { return getToolMinor(0); }
    public float getOrientation() { return getOrientation(0); }
    public float getTouchMajor(int index) { index(index); return coords[index].touchMajor; }
    public float getTouchMinor(int index) { index(index); return coords[index].touchMinor; }
    public float getToolMajor(int index) { index(index); return coords[index].toolMajor; }
    public float getToolMinor(int index) { index(index); return coords[index].toolMinor; }
    public float getOrientation(int index) { index(index); return coords[index].orientation; }
    public int getMetaState() { live(); return meta; }
    public int getButtonState() { live(); return buttons; }
    public int getDeviceId() { live(); return device; }
    public int getSource() { live(); return source; }
    public void setSource(int value) { live(); source = value; }
    public int getToolType(int index) { index(index); return properties[index].toolType; }
    public float getXPrecision() { live(); return precisionX; }
    public float getYPrecision() { live(); return precisionY; }
    public int getEdgeFlags() { live(); return edge; }
    public void setEdgeFlags(int value) { live(); edge = value; }
    public int getHistorySize() { live(); return historySize; }
    private void checkHistory(int pos) { if (pos < 0 || pos >= historySize) throw new IllegalArgumentException("History position out of range: " + pos); }
    public long getHistoricalEventTime(int pos) { live(); checkHistory(pos); return historyTimes[pos]; }
    public float getHistoricalX(int pointerIndex, int pos) { index(pointerIndex); checkHistory(pos); return historyCoords[pos][pointerIndex].x; }
    public float getHistoricalY(int pointerIndex, int pos) { index(pointerIndex); checkHistory(pos); return historyCoords[pos][pointerIndex].y; }
    public float getHistoricalAxisValue(int axis, int pointerIndex, int pos) { index(pointerIndex); checkHistory(pos); return historyCoords[pos][pointerIndex].getAxisValue(axis); }
    public void getHistoricalPointerCoords(int pointerIndex, int pos, PointerCoords outPointerCoords) {
        index(pointerIndex); checkHistory(pos);
        if (outPointerCoords == null) throw new NullPointerException("outPointerCoords");
        outPointerCoords.copyFrom(historyCoords[pos][pointerIndex]);
    }
    public void addBatch(long eventTime, PointerCoords[] pointerCoords, int metaState) {
        live();
        if (pointerCoords == null || pointerCoords.length < coords.length) throw new IllegalArgumentException("pointerCoords");
        if (historyTimes == null) {
            historyTimes = new long[4];
            historyCoords = new PointerCoords[4][];
        } else if (historySize == historyTimes.length) {
            historyTimes = java.util.Arrays.copyOf(historyTimes, historySize * 2);
            historyCoords = java.util.Arrays.copyOf(historyCoords, historySize * 2);
        }
        historyTimes[historySize] = time;
        historyCoords[historySize] = new PointerCoords[coords.length];
        for (int i = 0; i < coords.length; i++) historyCoords[historySize][i] = new PointerCoords(coords[i]);
        historySize++;
        time = eventTime;
        meta = metaState;
        for (int i = 0; i < coords.length; i++) {
            float dx = rawX[i] - coords[i].x;
            float dy = rawY[i] - coords[i].y;
            coords[i].copyFrom(pointerCoords[i]);
            rawX[i] = coords[i].x + dx;
            rawY[i] = coords[i].y + dy;
        }
    }
    public void transform(android.graphics.Matrix matrix) {
        live();
        if (matrix == null) throw new IllegalArgumentException("matrix must not be null");
        float[] pts = new float[2];
        for (PointerCoords point : coords) {
            pts[0] = point.x; pts[1] = point.y;
            matrix.mapPoints(pts);
            point.x = pts[0]; point.y = pts[1];
        }
        for (int h = 0; h < historySize; h++) {
            for (PointerCoords point : historyCoords[h]) {
                pts[0] = point.x; pts[1] = point.y;
                matrix.mapPoints(pts);
                point.x = pts[0]; point.y = pts[1];
            }
        }
    }
    public void offsetLocation(float dx,float dy){live();if(!Float.isFinite(dx)||!Float.isFinite(dy))throw new IllegalArgumentException("Pointer offset");for(PointerCoords point:coords)if(!Float.isFinite(point.x+dx)||!Float.isFinite(point.y+dy))throw new IllegalArgumentException("Pointer overflow");for(PointerCoords point:coords){point.x+=dx;point.y+=dy;}}
    /** Host window-animation mapping; raw screen coordinates remain unchanged. */
    public void shirazScaleLocation(float scale,float pivotX,float pivotY){live();if(!Float.isFinite(scale)||scale<=0||!Float.isFinite(pivotX)||!Float.isFinite(pivotY))throw new IllegalArgumentException("Pointer scale");for(PointerCoords point:coords)if(!Float.isFinite(pivotX+(point.x-pivotX)*scale)||!Float.isFinite(pivotY+(point.y-pivotY)*scale))throw new IllegalArgumentException("Pointer overflow");for(PointerCoords point:coords){point.x=pivotX+(point.x-pivotX)*scale;point.y=pivotY+(point.y-pivotY)*scale;}}
    final boolean shirazInverseViewScale(View view){live();
        for(PointerCoords point:coords)if(!Float.isFinite(view.shirazLocalX(point.x,point.y))||!Float.isFinite(view.shirazLocalY(point.x,point.y)))return false;
        for(PointerCoords point:coords){float x=view.shirazLocalX(point.x,point.y),y=view.shirazLocalY(point.x,point.y);point.x=x;point.y=y;point.orientation=view.shirazLocalOrientation(point.orientation);}return true;}
    final void shirazMirrorX(float width){live();for(PointerCoords point:coords){point.x=width-point.x;point.orientation=-point.orientation;}}
    public void setLocation(float x,float y){live();double dx=(double)x-coords[0].x,dy=(double)y-coords[0].y;if(!Float.isFinite(x)||!Float.isFinite(y))throw new IllegalArgumentException("Pointer location");for(PointerCoords point:coords)if(!Float.isFinite((float)(point.x+dx))||!Float.isFinite((float)(point.y+dy)))throw new IllegalArgumentException("Pointer location overflow");for(PointerCoords point:coords){point.x=(float)(point.x+dx);point.y=(float)(point.y+dy);}coords[0].x=x;coords[0].y=y;}
    public int describeContents() { return 0; }
    public void writeToParcel(Parcel destination, int flags) { throw new UnsupportedOperationException("MotionEvent parcel transport is not implemented"); }
}

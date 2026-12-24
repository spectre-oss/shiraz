// SPDX-License-Identifier: GPL-3.0-only
package android.os;
public final class Message implements Parcelable {
    public int what, arg1, arg2;
    public int sendingUid = -1;
    public Object obj;
    Handler target;
    Runnable callback;
    Bundle data;
    long when;
    Message next;
    public Messenger replyTo;
    static final int FLAG_IN_USE = 1, FLAG_ASYNCHRONOUS = 2;
    int flags;
    private boolean recycled;
    public Message() { }
    public static Message obtain() { return new Message(); }
    public static Message obtain(Message source) {
        Message copy = obtain(); copy.copyFrom(source); copy.target = source.target; copy.callback = source.callback; return copy;
    }
    public static Message obtain(Handler target) { Message message = obtain(); message.target = target; return message; }
    public static Message obtain(Handler target, Runnable callback) { Message message = obtain(target); message.callback = callback; return message; }
    public static Message obtain(Handler target, int what) { Message message = obtain(target); message.what = what; return message; }
    public static Message obtain(Handler target, int what, Object object) { Message message = obtain(target, what); message.obj = object; return message; }
    public static Message obtain(Handler target, int what, int arg1, int arg2) { return obtain(target, what, arg1, arg2, null); }
    public static Message obtain(Handler target, int what, int arg1, int arg2, Object object) {
        Message message = obtain(target, what, object); message.arg1 = arg1; message.arg2 = arg2; return message;
    }
    public void copyFrom(Message source) {
        what = source.what; arg1 = source.arg1; arg2 = source.arg2; obj = source.obj;
        replyTo = source.replyTo; sendingUid = source.sendingUid;
        data = source.data == null ? null : new Bundle(source.data); setAsynchronous(source.isAsynchronous());
    }
    public Handler getTarget() { return target; }
    public void setTarget(Handler target) { this.target = target; }
    public Runnable getCallback() { return callback; }
    public long getWhen() { return when; }
    public Bundle getData() { if (data == null) data = new Bundle(); return data; }
    public Bundle peekData() { return data; }
    public void setData(Bundle data) { this.data = data; }
    public boolean isAsynchronous() { return (flags & FLAG_ASYNCHRONOUS) != 0; }
    public void setAsynchronous(boolean value) { if (value) flags |= FLAG_ASYNCHRONOUS; else flags &= ~FLAG_ASYNCHRONOUS; }
    public void sendToTarget() { if (target == null) throw new IllegalStateException("Message has no target"); target.sendMessage(this); }
    synchronized void markInUse() {
        if ((flags & FLAG_IN_USE) != 0 || recycled) throw new IllegalStateException("Message is already in use or recycled");
        flags |= FLAG_IN_USE;
    }
    public synchronized void recycle() {
        if ((flags & FLAG_IN_USE) != 0 && !recycled) throw new IllegalStateException("Cannot recycle a queued/dispatching message");
        recycleUnchecked();
    }
    synchronized void recycleUnchecked() {
        flags = FLAG_IN_USE; recycled = true; target = null; callback = null; data = null; obj = null; next = null;
        replyTo = null; sendingUid = -1;
    }
    public int describeContents() { return 0; }
    public void writeToParcel(Parcel destination, int flags) {
        if (callback != null || obj != null && !(obj instanceof Parcelable)) {
            throw new IllegalArgumentException("Only a Parcelable message payload can cross a Binder");
        }
        destination.writeInt(what);
        destination.writeInt(arg1);
        destination.writeInt(arg2);
        destination.writeInt(obj == null ? 0 : 1);
        if (obj != null) destination.writeParcelable((Parcelable) obj, flags);
        destination.writeLong(when);
        destination.writeBundle(data);
        Messenger.writeMessengerOrNullToParcel(replyTo, destination);
        destination.writeInt(sendingUid);
    }

    public static final Parcelable.Creator<Message> CREATOR = new Parcelable.Creator<Message>() {
        @Override public Message createFromParcel(Parcel in) {
            Message message = obtain();
            message.what = in.readInt();
            message.arg1 = in.readInt();
            message.arg2 = in.readInt();
            if (in.readInt() != 0) message.obj = in.readParcelable(Message.class.getClassLoader());
            message.when = in.readLong();
            message.data = in.readBundle();
            message.replyTo = Messenger.readMessengerOrNullFromParcel(in);
            message.sendingUid = in.readInt();
            return message;
        }
        @Override public Message[] newArray(int size) { return new Message[size]; }
    };
}

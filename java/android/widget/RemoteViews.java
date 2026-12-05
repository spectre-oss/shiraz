// SPDX-License-Identifier: GPL-3.0-only
package android.widget;

import android.app.PendingIntent;
import android.content.Intent;
import android.content.res.ColorStateList;
import android.graphics.Bitmap;
import android.graphics.Outline;
import android.graphics.drawable.Icon;
import android.net.Uri;
import android.os.Parcel;
import android.os.Parcelable;
import android.util.SizeF;
import android.view.View;
import android.view.ViewOutlineProvider;
import java.lang.annotation.ElementType;
import java.lang.annotation.Retention;
import java.lang.annotation.RetentionPolicy;
import java.lang.annotation.Target;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

/** Remote view hierarchy descriptor with Parcelable metadata transport. */
public class RemoteViews implements Parcelable {
    @Retention(RetentionPolicy.RUNTIME)
    @Target({ElementType.TYPE})
    public @interface RemoteView {
    }

    public static class ActionException extends RuntimeException {
        public ActionException(Exception ex) {
            super(ex);
        }

        public ActionException(String message) {
            super(message);
        }
    }

    public static class RemoteResponse {
        private PendingIntent mPendingIntent;
        private Intent mFillInIntent;
        private final ArrayList<Integer> mViewIds = new ArrayList<Integer>();
        private final ArrayList<String> mElementNames = new ArrayList<String>();

        public RemoteResponse() {
        }

        public static RemoteResponse fromPendingIntent(PendingIntent pendingIntent) {
            RemoteResponse response = new RemoteResponse();
            response.mPendingIntent = pendingIntent;
            return response;
        }

        public static RemoteResponse fromFillInIntent(Intent fillIntent) {
            RemoteResponse response = new RemoteResponse();
            response.mFillInIntent = fillIntent;
            return response;
        }

        public RemoteResponse addSharedElement(int viewId, String sharedElementName) {
            mViewIds.add(Integer.valueOf(viewId));
            mElementNames.add(sharedElementName);
            return this;
        }
    }

    public static final class RemoteCollectionItems implements Parcelable {
        private final long[] mIds;
        private final RemoteViews[] mViews;
        private final boolean mHasStableIds;
        private final int mViewTypeCount;

        RemoteCollectionItems(long[] ids, RemoteViews[] views, boolean hasStableIds, int viewTypeCount) {
            mIds = ids;
            mViews = views;
            mHasStableIds = hasStableIds;
            mViewTypeCount = Math.max(1, viewTypeCount);
        }

        RemoteCollectionItems(Parcel in) {
            mHasStableIds = in.readInt() != 0;
            mViewTypeCount = in.readInt();
            int count = in.readInt();
            mIds = new long[count];
            mViews = new RemoteViews[count];
            for (int i = 0; i < count; i++) {
                mIds[i] = in.readLong();
                if (in.readInt() != 0) {
                    mViews[i] = RemoteViews.CREATOR.createFromParcel(in);
                }
            }
        }

        @Override
        public int describeContents() {
            return 0;
        }

        @Override
        public void writeToParcel(Parcel dest, int flags) {
            dest.writeInt(mHasStableIds ? 1 : 0);
            dest.writeInt(mViewTypeCount);
            dest.writeInt(mIds.length);
            for (int i = 0; i < mIds.length; i++) {
                dest.writeLong(mIds[i]);
                if (mViews[i] != null) {
                    dest.writeInt(1);
                    mViews[i].writeToParcel(dest, flags);
                } else {
                    dest.writeInt(0);
                }
            }
        }

        public long getItemId(int position) {
            return mIds[position];
        }

        public RemoteViews getItemView(int position) {
            return mViews[position];
        }

        public int getItemCount() {
            return mIds.length;
        }

        public int getViewTypeCount() {
            return mViewTypeCount;
        }

        public boolean hasStableIds() {
            return mHasStableIds;
        }

        public static final Parcelable.Creator<RemoteCollectionItems> CREATOR =
                new Parcelable.Creator<RemoteCollectionItems>() {
                    @Override
                    public RemoteCollectionItems createFromParcel(Parcel source) {
                        return new RemoteCollectionItems(source);
                    }

                    @Override
                    public RemoteCollectionItems[] newArray(int size) {
                        return new RemoteCollectionItems[size];
                    }
                };

        public static final class Builder {
            private final ArrayList<Long> mIds = new ArrayList<Long>();
            private final ArrayList<RemoteViews> mViews = new ArrayList<RemoteViews>();
            private boolean mHasStableIds;
            private int mViewTypeCount;

            public Builder() {
            }

            public Builder addItem(long id, RemoteViews view) {
                if (view == null) {
                    throw new NullPointerException("view");
                }
                mIds.add(Long.valueOf(id));
                mViews.add(view);
                return this;
            }

            public Builder setHasStableIds(boolean hasStableIds) {
                mHasStableIds = hasStableIds;
                return this;
            }

            public Builder setViewTypeCount(int viewTypeCount) {
                mViewTypeCount = viewTypeCount;
                return this;
            }

            public RemoteCollectionItems build() {
                int n = mIds.size();
                long[] ids = new long[n];
                RemoteViews[] views = new RemoteViews[n];
                for (int i = 0; i < n; i++) {
                    ids[i] = mIds.get(i).longValue();
                    views[i] = mViews.get(i);
                }
                int typeCount = mViewTypeCount > 0 ? mViewTypeCount : 1;
                return new RemoteCollectionItems(ids, views, mHasStableIds, typeCount);
            }
        }
    }

    public static final class DrawInstructions {
        private final List<byte[]> mInstructions;

        DrawInstructions(List<byte[]> instructions) {
            mInstructions = instructions;
        }

        public static long getSupportedVersion() {
            return 1L;
        }

        public static final class Builder {
            private final ArrayList<byte[]> mInstructions;

            public Builder(List<byte[]> instructions) {
                mInstructions = instructions != null
                        ? new ArrayList<byte[]>(instructions) : new ArrayList<byte[]>();
            }

            public DrawInstructions build() {
                return new DrawInstructions(mInstructions);
            }
        }
    }

    public static final class RemoteViewOutlineProvider extends ViewOutlineProvider {
        private final float mRadius;

        public RemoteViewOutlineProvider(float radius) {
            mRadius = radius;
        }

        public float getRadius() {
            return mRadius;
        }

        @Override
        public void getOutline(View view, Outline outline) {
            outline.setRoundRect(0, 0, view.getWidth(), view.getHeight(), mRadius);
        }
    }

    private final String mPackage;
    private final int mLayoutId;
    private final int mViewId;
    private RemoteViews mLandscape;
    private RemoteViews mPortrait;
    private Map<SizeF, RemoteViews> mSizedViews;
    private DrawInstructions mDrawInstructions;
    private final ArrayList<String> mActions = new ArrayList<String>();

    public RemoteViews(String packageName, int layoutId) {
        this(packageName, layoutId, 0);
    }

    public RemoteViews(String packageName, int layoutId, int viewId) {
        mPackage = packageName;
        mLayoutId = layoutId;
        mViewId = viewId;
    }

    public RemoteViews(RemoteViews src) {
        if (src == null) throw new NullPointerException("src");
        mPackage = src.mPackage;
        mLayoutId = src.mLayoutId;
        mViewId = src.mViewId;
        mLandscape = src.mLandscape;
        mPortrait = src.mPortrait;
        mSizedViews = src.mSizedViews == null ? null : new LinkedHashMap<SizeF, RemoteViews>(src.mSizedViews);
        mDrawInstructions = src.mDrawInstructions;
        mActions.addAll(src.mActions);
    }

    public RemoteViews(RemoteViews landscape, RemoteViews portrait) {
        if (landscape == null || portrait == null) throw new NullPointerException("landscape and portrait must be non-null");
        mPackage = landscape.mPackage;
        mLayoutId = landscape.mLayoutId;
        mViewId = landscape.mViewId;
        mLandscape = landscape;
        mPortrait = portrait;
    }

    public RemoteViews(Map<SizeF, RemoteViews> remoteViews) {
        if (remoteViews == null || remoteViews.isEmpty()) throw new IllegalArgumentException("remoteViews must be non-empty");
        mSizedViews = new LinkedHashMap<SizeF, RemoteViews>(remoteViews);
        RemoteViews first = remoteViews.values().iterator().next();
        mPackage = first != null ? first.mPackage : "";
        mLayoutId = first != null ? first.mLayoutId : 0;
        mViewId = first != null ? first.mViewId : 0;
    }

    public RemoteViews(DrawInstructions drawInstructions) {
        mPackage = "";
        mLayoutId = 0;
        mViewId = 0;
        mDrawInstructions = drawInstructions;
    }

    public RemoteViews(Parcel parcel) {
        mPackage = parcel.readString();
        mLayoutId = parcel.readInt();
        mViewId = parcel.readInt();
    }

    public String getPackage() {
        return mPackage;
    }

    public int getLayoutId() {
        return mLayoutId;
    }

    public int getViewId() {
        return mViewId;
    }

    private void recordAction(String op, int viewId) {
        mActions.add(op + ":" + viewId);
    }

    public void addView(int viewId, RemoteViews nestedView) {
        recordAction("addView", viewId);
    }

    public void addStableView(int viewId, RemoteViews nestedView, int stableId) {
        recordAction("addStableView", viewId);
    }

    public void removeAllViews(int viewId) {
        recordAction("removeAllViews", viewId);
    }

    public void setViewVisibility(int viewId, int visibility) {
        recordAction("setViewVisibility", viewId);
    }

    public void setTextViewText(int viewId, CharSequence text) {
        recordAction("setTextViewText", viewId);
    }

    public void setTextViewTextSize(int viewId, int units, float size) {
        recordAction("setTextViewTextSize", viewId);
    }

    public void setTextColor(int viewId, int color) {
        recordAction("setTextColor", viewId);
    }

    public void setImageViewResource(int viewId, int srcId) {
        recordAction("setImageViewResource", viewId);
    }

    public void setImageViewUri(int viewId, Uri uri) {
        recordAction("setImageViewUri", viewId);
    }

    public void setImageViewBitmap(int viewId, Bitmap bitmap) {
        recordAction("setImageViewBitmap", viewId);
    }

    public void setImageViewIcon(int viewId, Icon icon) {
        recordAction("setImageViewIcon", viewId);
    }

    public void setProgressBar(int viewId, int max, int progress, boolean indeterminate) {
        recordAction("setProgressBar", viewId);
    }

    public void setOnClickPendingIntent(int viewId, PendingIntent pendingIntent) {
        recordAction("setOnClickPendingIntent", viewId);
    }

    public void setPendingIntentTemplate(int viewId, PendingIntent pendingIntentTemplate) {
        recordAction("setPendingIntentTemplate", viewId);
    }

    public void setOnClickFillInIntent(int viewId, Intent fillInIntent) {
        recordAction("setOnClickFillInIntent", viewId);
    }

    public void setRemoteAdapter(int viewId, Intent intent) {
        recordAction("setRemoteAdapter", viewId);
    }

    public void setContentDescription(int viewId, CharSequence contentDescription) {
        recordAction("setContentDescription", viewId);
    }

    public void setCompoundButtonChecked(int viewId, boolean checked) {
        recordAction("setCompoundButtonChecked", viewId);
    }

    public void setBoolean(int viewId, String methodName, boolean value) {
        recordAction("setBoolean:" + methodName, viewId);
    }

    public void setInt(int viewId, String methodName, int value) {
        recordAction("setInt:" + methodName, viewId);
    }

    public void setIntDimen(int viewId, String methodName, float value, int unit) {
        recordAction("setIntDimen:" + methodName, viewId);
    }

    public void setColor(int viewId, String methodName, int colorResource) {
        recordAction("setColor:" + methodName, viewId);
    }

    public void setColorInt(int viewId, String methodName, int notNight, int night) {
        recordAction("setColorInt:" + methodName, viewId);
    }

    public void setColorStateList(int viewId, String methodName, int colorResource) {
        recordAction("setColorStateList:" + methodName, viewId);
    }

    public void setColorStateList(int viewId, String methodName, ColorStateList value) {
        recordAction("setColorStateList:" + methodName, viewId);
    }

    public void setColorStateList(int viewId, String methodName, ColorStateList notNight, ColorStateList night) {
        recordAction("setColorStateList:" + methodName, viewId);
    }

    public void setViewPadding(int viewId, int left, int top, int right, int bottom) {
        recordAction("setViewPadding", viewId);
    }

    public void setViewLayoutWidth(int viewId, float width, int units) {
        recordAction("setViewLayoutWidth", viewId);
    }

    public void setViewLayoutWidthDimen(int viewId, int widthDimen) {
        recordAction("setViewLayoutWidthDimen", viewId);
    }

    public void setViewLayoutHeight(int viewId, float height, int units) {
        recordAction("setViewLayoutHeight", viewId);
    }

    public void setViewLayoutHeightDimen(int viewId, int heightDimen) {
        recordAction("setViewLayoutHeightDimen", viewId);
    }

    public void setViewOutlinePreferredRadius(int viewId, float radius, int units) {
        recordAction("setViewOutlinePreferredRadius", viewId);
    }

    public void setViewOutlinePreferredRadiusDimen(int viewId, int resId) {
        recordAction("setViewOutlinePreferredRadiusDimen", viewId);
    }

    public void setOnClickResponse(int viewId, RemoteResponse response) {
        recordAction("setOnClickResponse", viewId);
    }

    public void setOnCheckedChangeResponse(int viewId, RemoteResponse response) {
        recordAction("setOnCheckedChangeResponse", viewId);
    }

    public void setRemoteAdapter(int viewId, RemoteCollectionItems items) {
        recordAction("setRemoteAdapterItems", viewId);
    }

    @Override
    public int describeContents() {
        return 0;
    }

    @Override
    public void writeToParcel(Parcel dest, int flags) {
        dest.writeString(mPackage);
        dest.writeInt(mLayoutId);
        dest.writeInt(mViewId);
    }

    public static final Parcelable.Creator<RemoteViews> CREATOR =
            new Parcelable.Creator<RemoteViews>() {
                @Override
                public RemoteViews createFromParcel(Parcel parcel) {
                    return new RemoteViews(parcel);
                }

                @Override
                public RemoteViews[] newArray(int size) {
                    return new RemoteViews[size];
                }
            };
}

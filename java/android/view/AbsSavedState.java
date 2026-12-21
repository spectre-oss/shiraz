// SPDX-License-Identifier: GPL-3.0-only
package android.view;

import android.os.Parcel;
import android.os.Parcelable;

/** The empty state is a singleton, including after a hierarchy crosses a Parcel. */
public abstract class AbsSavedState implements Parcelable {
    public static final AbsSavedState EMPTY_STATE = new AbsSavedState() {};
    private final Parcelable superState;

    private AbsSavedState() { superState = null; }

    protected AbsSavedState(Parcelable state) {
        if (state == null) throw new IllegalArgumentException("superState must not be null");
        superState = state == EMPTY_STATE ? null : state;
    }

    protected AbsSavedState(Parcel source) { this(source, null); }

    protected AbsSavedState(Parcel source, ClassLoader loader) {
        Parcelable parent = source.readParcelable(loader);
        superState = parent == null ? EMPTY_STATE : parent;
    }

    public final Parcelable getSuperState() { return superState; }
    @Override public int describeContents() { return 0; }

    @Override public void writeToParcel(Parcel out, int flags) {
        out.writeParcelable(superState, flags);
    }

    public static final Parcelable.Creator<AbsSavedState> CREATOR =
            new Parcelable.ClassLoaderCreator<AbsSavedState>() {
                @Override public AbsSavedState createFromParcel(Parcel in, ClassLoader loader) {
                    if (in.readParcelable(loader) != null) {
                        throw new IllegalStateException("Empty state cannot have a parent");
                    }
                    return EMPTY_STATE;
                }

                @Override public AbsSavedState createFromParcel(Parcel in) {
                    return createFromParcel(in, null);
                }

                @Override public AbsSavedState[] newArray(int size) { return new AbsSavedState[size]; }
            };
}

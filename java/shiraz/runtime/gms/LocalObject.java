// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.content.Context;
import android.os.Binder;
import android.os.IBinder;
import android.os.RemoteException;
import java.lang.reflect.Field;
import java.lang.reflect.Modifier;

/**
 * IObjectWrapper carries one private field across class loaders in the same VM.
 * Never dereference a proxy, static field, multi-field object or arbitrary binder.
 */
final class LocalObject extends Binder {
    // Clients count non-synthetic fields, including static fields, during unwrap.
    private final Object value;

    LocalObject(Object value) {
        this.value = value;
        attachInterface(null, "com.google.android.gms.dynamic.IObjectWrapper");
    }

    static <T> T unwrap(IBinder binder, Class<T> type) throws RemoteException {
        if (binder == null) return null;
        if (!(binder instanceof Binder)
                || !"com.google.android.gms.dynamic.IObjectWrapper".equals(binder.getInterfaceDescriptor())) {
            throw new IllegalArgumentException("Expected a local object wrapper");
        }
        if (binder instanceof LocalObject) return type.cast(((LocalObject) binder).value);
        Field field = null;
        for (Field f : binder.getClass().getDeclaredFields()) {
            if (f.isSynthetic()) continue;
            if (field != null || !Modifier.isPrivate(f.getModifiers()) || Modifier.isStatic(f.getModifiers())) {
                throw new IllegalArgumentException("Invalid object wrapper");
            }
            field = f;
        }
        if (field == null) throw new IllegalArgumentException("Missing wrapped object");
        try {
            field.setAccessible(true);
            return type.cast(field.get(binder));
        } catch (IllegalAccessException | ClassCastException e) {
            throw new IllegalArgumentException("Invalid wrapped object", e);
        } finally {
            field.setAccessible(false);
        }
    }

    static Context caller(IBinder binder) throws RemoteException {
        Context context = unwrap(binder, Context.class);
        if (context == null || !PlayServices.available(context)) throw new SecurityException("Invalid module context");
        return context;
    }
}

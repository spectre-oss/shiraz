// SPDX-License-Identifier: GPL-3.0-only
package net.osmand.plus.resources;

import android.app.ActivityThread;
import android.app.Application;
import android.os.AsyncTask;
import android.os.Looper;
import java.io.File;
import java.io.FileDescriptor;
import java.io.RandomAccessFile;
import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.TimeUnit;

/** Only the object relationships matter. Short names exercise a shrunk APK. */
public final class IndexReloadFixture extends Application {
    private final A a = new A();

    private static final class A {
        B b;
        final Map<String, C> c = new ConcurrentHashMap<>();
    }

    private final class B extends AsyncTask<Void, Void, Void> {
        final File target;
        final RandomAccessFile opened;
        B(File file, RandomAccessFile opened) { target = file; this.opened = opened; }

        @Override protected Void doInBackground(Void... unused) {
            C old = a.c.get(target.getName());
            old.list.add(new D(opened)); // First used during the reload.
            a.c.put(target.getName(), new C(target));
            return null;
        }
    }

    private static final class C {
        final File file;
        final List<D> list = new ArrayList<>();
        C(File file) { this.file = file; }
    }

    private static final class D {
        final RandomAccessFile file;
        D(RandomAccessFile file) { this.file = file; }
    }

    private void replace(String pkg, File target, RandomAccessFile first, RandomAccessFile second,
                         RandomAccessFile late)
            throws Exception {
        ActivityThread.shirazBind(this, pkg);
        C original = new C(target);
        original.list.add(null);
        original.list.add(new D(first));
        a.c.put(target.getName(), original);
        a.b = new B(target, second);
        a.b.execute().get(3, TimeUnit.SECONDS);
        Looper.myLooper().shirazDispatchDue(100);
        // A map layer can have kept the obsolete holder across publication of
        // the new index, then open a reader after the reload callback returns.
        if (late != null) original.list.add(new D(late));
        Runtime.getRuntime().gc();
        Thread.sleep(25);
        if (original.list.get(1).file.read() != 42 || original.list.get(2).file.read() != 42)
            throw new AssertionError("A live reader lost its map file");
        if (late != null && original.list.get(3).file.read() != 42)
            throw new AssertionError("A late reader lost its live map file");
    }

    public static void check() throws Exception {
        File target = File.createTempFile("map-", ".obf", new File("build/ui-thread-smoke"));
        try (RandomAccessFile writer = new RandomAccessFile(target, "rw");
             RandomAccessFile first = new RandomAccessFile(target, "r");
             RandomAccessFile second = new RandomAccessFile(target, "r");
             RandomAccessFile late = new RandomAccessFile(target, "r");
             RandomAccessFile unrelated = new RandomAccessFile(target, "r");
             RandomAccessFile spare = new RandomAccessFile(target, "r")) {
            writer.write(42);
            FileDescriptor fd1 = first.getFD(), fd2 = second.getFD(), fd3 = late.getFD();
            new IndexReloadFixture().replace("org.example.unrelated", target, unrelated, spare, null);
            new IndexReloadFixture().replace("net.osmand.plus", target, first, second, late);
            // Keep each RandomAccessFile strongly reachable to distinguish
            // our cleanup from RandomAccessFile.finalize().
            for (int attempt = 0; attempt < 80 && (fd1.valid() || fd2.valid() || fd3.valid()); attempt++) {
                Runtime.getRuntime().gc();
                Thread.sleep(25);
            }
            if (fd1.valid() || fd2.valid()) throw new AssertionError("Retired map readers stayed open");
            if (fd3.valid()) throw new AssertionError("Late map reader stayed open");
            if (!unrelated.getFD().valid() || !spare.getFD().valid())
                throw new AssertionError("Unrelated package was touched");
        } finally {
            ActivityThread.shirazClear();
            if (!target.delete()) throw new AssertionError("Failed to remove map fixture");
        }
    }
}

// SPDX-License-Identifier: GPL-3.0-only
import android.database.sqlite.SQLiteDatabase;
import java.io.File;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicReference;

public class SQLiteDeadlockSmoke {
    private static void checkClosedThrows(SQLiteDatabase database, String label) {
        try {
            database.isReadOnly();
            throw new AssertionError(label + " isReadOnly succeeded after close");
        } catch (IllegalStateException expected) {
            if (expected.getMessage() == null) {
                throw new AssertionError("Missing close message");
            }
        }
        try {
            database.inTransaction();
            throw new AssertionError(label + " inTransaction succeeded after close");
        } catch (IllegalStateException expected) {
            if (expected.getMessage() == null) {
                throw new AssertionError("Missing close message");
            }
        }
    }

    public static void main(String[] args) throws Exception {
        final File dbFile = File.createTempFile("shiraz-sqlite-deadlock", ".db");
        final File db2File = File.createTempFile("shiraz-sqlite-shutdown", ".db");
        try {
            final SQLiteDatabase db = SQLiteDatabase.openOrCreateDatabase(dbFile, null);
            final CountDownLatch txEntered = new CountDownLatch(1);
            final CountDownLatch txRelease = new CountDownLatch(1);
            final AtomicReference<Throwable> txFailure = new AtomicReference<Throwable>();

            Thread holder = new Thread(new Runnable() {
                @Override
                public void run() {
                    try {
                        db.beginTransaction();
                        txEntered.countDown();
                        txRelease.await(5L, TimeUnit.SECONDS);
                        db.setTransactionSuccessful();
                    } catch (Throwable error) {
                        txFailure.compareAndSet(null, error);
                    } finally {
                        if (db.inTransaction()) {
                            db.endTransaction();
                        }
                    }
                }
            }, "sqlite-tx-holder");
            holder.start();
            if (!txEntered.await(5L, TimeUnit.SECONDS)) {
                throw new AssertionError("Transaction holder never entered transaction");
            }

            // Room's ProcessLock thread calls isReadOnly() and inTransaction() from a second
            // thread while another thread holds SQLiteDatabase.lock; neither call may block.
            final CountDownLatch readerDone = new CountDownLatch(1);
            final AtomicReference<Throwable> readerFailure = new AtomicReference<Throwable>();
            final AtomicBoolean readOnlyValue = new AtomicBoolean(true);
            final AtomicBoolean inTxValue = new AtomicBoolean(true);
            Thread reader = new Thread(new Runnable() {
                @Override
                public void run() {
                    try {
                        readOnlyValue.set(db.isReadOnly());
                        inTxValue.set(db.inTransaction());
                    } catch (Throwable error) {
                        readerFailure.compareAndSet(null, error);
                    } finally {
                        readerDone.countDown();
                    }
                }
            }, "room-processlock-reader");
            reader.start();
            if (!readerDone.await(2L, TimeUnit.SECONDS)) {
                txRelease.countDown();
                throw new AssertionError("isReadOnly/inTransaction blocked on held transaction lock");
            }
            if (readerFailure.get() != null) {
                txRelease.countDown();
                throw new AssertionError("Reader failed", readerFailure.get());
            }
            if (readOnlyValue.get() || inTxValue.get()) {
                txRelease.countDown();
                throw new AssertionError("Unexpected readOnly=" + readOnlyValue.get()
                        + " inTransaction=" + inTxValue.get());
            }

            txRelease.countDown();
            holder.join(5000L);
            if (txFailure.get() != null) {
                throw new AssertionError("Transaction holder failed", txFailure.get());
            }
            db.close();
            checkClosedThrows(db, "db.close()");

            // Verify shirazShutdown() completes boundedly even when a worker holds a lock.
            final SQLiteDatabase db2 = SQLiteDatabase.openOrCreateDatabase(db2File, null);
            final CountDownLatch tx2Entered = new CountDownLatch(1);
            final CountDownLatch tx2Release = new CountDownLatch(1);
            Thread stuckHolder = new Thread(new Runnable() {
                @Override
                public void run() {
                    db2.beginTransaction();
                    tx2Entered.countDown();
                    try {
                        tx2Release.await(5L, TimeUnit.SECONDS);
                    } catch (InterruptedException ignored) {
                        Thread.currentThread().interrupt();
                    } finally {
                        try {
                            db2.endTransaction();
                        } catch (IllegalStateException expectedAfterShutdown) {
                            if (expectedAfterShutdown.getMessage() == null) {
                                throw new AssertionError("Missing closed message");
                            }
                        }
                    }
                }
            }, "sqlite-stuck-tx");
            stuckHolder.start();
            if (!tx2Entered.await(5L, TimeUnit.SECONDS)) {
                throw new AssertionError("Second transaction never started");
            }

            long startNs = System.nanoTime();
            SQLiteDatabase.shirazShutdown();
            long elapsedMs = TimeUnit.NANOSECONDS.toMillis(System.nanoTime() - startNs);
            if (elapsedMs > 4500L) {
                tx2Release.countDown();
                throw new AssertionError("shirazShutdown hung on held lock: " + elapsedMs + " ms");
            }
            checkClosedThrows(db2, "shirazShutdown()");
            tx2Release.countDown();
            stuckHolder.join(5000L);
            db2.close();

            System.out.println("SQLITE_DEADLOCK_PASS");
        } finally {
            SQLiteDatabase.deleteDatabase(dbFile);
            SQLiteDatabase.deleteDatabase(db2File);
        }
    }
}

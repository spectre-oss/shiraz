// SPDX-License-Identifier: GPL-3.0-only

public final class MterpHeapRefSmoke {
    private static final class Box {
        boolean z;
        byte b;
        char c;
        short s;
        int i;
        long j;
        float f;
        double d;
        Object ref;
        Box next;
    }

    private static final class CustomBoom extends Exception {
        final int code;

        CustomBoom(String msg, int code) {
            super(msg);
            this.code = code;
        }
    }

    private interface Transformer {
        Object transform(Object input, int depth);
    }

    private static final class ChainTransformer implements Transformer {
        @Override
        public Object transform(Object input, int depth) {
            if (depth <= 0) {
                return input;
            }
            if ((depth & 1) == 0 && input instanceof Box) {
                Box b = (Box) input;
                Box wrapped = new Box();
                wrapped.i = b.i + depth;
                wrapped.j = b.j + depth;
                wrapped.ref = b;
                return transform(wrapped, depth - 1);
            }
            return transform(makeNullOrBox(input, depth), depth - 1);
        }

        private Object makeNullOrBox(Object input, int depth) {
            if (depth == 999) {
                return null;
            }
            return input;
        }
    }

    private static void check(boolean cond, String msg) {
        if (!cond) {
            throw new AssertionError(msg);
        }
    }

    private static void churnGc() {
        byte[][] junk = new byte[64][];
        for (int i = 0; i < junk.length; i++) {
            junk[i] = new byte[32768];
        }
        System.gc();
    }

    private static void testFields() {
        Box box = new Box();
        for (int iter = 0; iter < 500; iter++) {
            box.z = (iter & 1) == 0;
            box.b = (byte) (iter & 0x7f);
            box.c = (char) ('A' + (iter % 26));
            box.s = (short) (iter - 250);
            box.i = iter * 17;
            box.j = ((long) iter << 33) | 0x55aaL;
            box.f = iter * 0.5f;
            box.d = iter * 1.25;
            box.ref = "v" + iter;
            box.next = box;

            check(box.z == ((iter & 1) == 0), "iget-boolean");
            check(box.b == (byte) (iter & 0x7f), "iget-byte");
            check(box.c == (char) ('A' + (iter % 26)), "iget-char");
            check(box.s == (short) (iter - 250), "iget-short");
            check(box.i == iter * 17, "iget");
            check(box.j == (((long) iter << 33) | 0x55aaL), "iget-wide");
            check(box.f == iter * 0.5f, "iget-float");
            check(box.d == iter * 1.25, "iget-double");
            check(("v" + iter).equals(box.ref), "iget-object");
            check(box.next == box, "iget-object self");
        }

        Box nil = null;
        boolean caughtInt = false;
        try {
            int unused = nil.i;
            check(unused == 0, "unreachable");
        } catch (NullPointerException expected) {
            caughtInt = true;
        }
        check(caughtInt, "iget null");

        boolean caughtWide = false;
        try {
            long unused = nil.j;
            check(unused == 0L, "unreachable");
        } catch (NullPointerException expected) {
            caughtWide = true;
        }
        check(caughtWide, "iget-wide null");

        boolean caughtObj = false;
        try {
            Object unused = nil.ref;
            check(unused == null, "unreachable");
        } catch (NullPointerException expected) {
            caughtObj = true;
        }
        check(caughtObj, "iget-object null");
    }

    private static void testArraysAndFillData() {
        int[] intTable = {10, 20, 30, 40, 50, 60, 70, 80, 90, 100, 110, 120};
        byte[] byteTable = {1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12};
        short[] shortTable = {101, 202, 303, 404, 505, 606, 707, 808, 909, 1010};
        long[] longTable = {
            10000000000L, 20000000000L, 30000000000L, 40000000000L,
            50000000000L, 60000000000L, 70000000000L, 80000000000L,
            90000000000L, 100000000000L
        };
        check(intTable.length == 12 && intTable[11] == 120, "fill-array-data int");
        check(byteTable.length == 12 && byteTable[10] == 11, "fill-array-data byte");
        check(shortTable.length == 10 && shortTable[9] == 1010, "fill-array-data short");
        check(longTable.length == 10 && longTable[8] == 90000000000L, "fill-array-data long");

        boolean[] zb = new boolean[6];
        byte[] bb = new byte[6];
        char[] cb = new char[6];
        short[] sb = new short[6];
        int[] ib = new int[6];
        long[] jb = new long[6];
        Object[] ob = new Object[6];

        for (int i = 0; i < 6; i++) {
            zb[i] = (i % 2) == 1;
            bb[i] = (byte) (i - 3);
            cb[i] = (char) ('z' - i);
            sb[i] = (short) (i * 100 - 200);
            ib[i] = i * 1000;
            jb[i] = ((long) i << 40) + 7L;
            ob[i] = i == 0 ? null : new Box();
        }
        check(zb[3] && !zb[2], "aget/aput boolean");
        check(bb[0] == -3 && bb[5] == 2, "aget/aput byte");
        check(cb[2] == 'x', "aget/aput char");
        check(sb[1] == -100 && sb[5] == 300, "aget/aput short");
        check(ib[4] == 4000, "aget/aput int");
        check(jb[3] == ((3L << 40) + 7L), "aget/aput wide");
        check(ob[0] == null && ob[5] instanceof Box, "aget/aput object");

        boolean caughtOob = false;
        try {
            int x = ib[9];
            check(x == 0, "unreachable");
        } catch (ArrayIndexOutOfBoundsException expected) {
            caughtOob = true;
        }
        check(caughtOob, "aget out-of-bounds");

        boolean caughtStore = false;
        try {
            Object[] strings = new String[2];
            strings[0] = Integer.valueOf(7);
        } catch (ArrayStoreException expected) {
            caughtStore = true;
        }
        check(caughtStore, "aput-object ArrayStoreException");

        int[] nilInts = null;
        Object[] nilObjs = null;
        boolean caughtLen = false;
        try {
            int l = nilInts.length;
            check(l == 0, "unreachable");
        } catch (NullPointerException expected) {
            caughtLen = true;
        }
        check(caughtLen, "array-length null");

        boolean caughtAgetObjNull = false;
        try {
            Object x = nilObjs[0];
            check(x == null, "unreachable");
        } catch (NullPointerException expected) {
            caughtAgetObjNull = true;
        }
        check(caughtAgetObjNull, "aget-object null");
    }

    private static void testMonitors() throws InterruptedException {
        final Object lock = new Object();
        final Box counter = new Box();
        synchronized (lock) {
            synchronized (lock) {
                counter.i = 10;
            }
        }
        check(counter.i == 10, "nested monitor-enter/exit");

        final Object nilLock = null;
        boolean caughtNullLock = false;
        try {
            synchronized (nilLock) {
                counter.i++;
            }
        } catch (NullPointerException expected) {
            caughtNullLock = true;
        }
        check(caughtNullLock, "monitor-enter null");

        counter.i = 0;
        Thread[] workers = new Thread[4];
        for (int t = 0; t < workers.length; t++) {
            workers[t] = new Thread(new Runnable() {
                @Override
                public void run() {
                    for (int k = 0; k < 500; k++) {
                        synchronized (lock) {
                            counter.i++;
                        }
                    }
                }
            });
            workers[t].start();
        }
        for (Thread worker : workers) {
            worker.join(10000);
            check(!worker.isAlive(), "monitor worker finished");
        }
        check(counter.i == 2000, "contended synchronized counter == 2000, got " + counter.i);
    }

    private static Object returnNullHelper() {
        return null;
    }

    private static Object returnChainAndCast() {
        Box start = new Box();
        start.i = 1;
        Transformer tx = new ChainTransformer();
        Object result = tx.transform(start, 24);
        check(result instanceof Box, "instance-of Box");
        Box head = (Box) result;
        check(head.i > 1 && head.ref instanceof Box, "return-object chain");
        check(returnNullHelper() == null, "return-object null");

        boolean caughtCast = false;
        try {
            Object strObj = "not-a-box";
            Box bad = (Box) strObj;
            check(bad == null, "unreachable");
        } catch (ClassCastException expected) {
            caughtCast = true;
        }
        check(caughtCast, "check-cast failure");
        return head;
    }

    private static void deepThrow(int level) throws CustomBoom {
        if (level <= 0) {
            throw new CustomBoom("boom", 42);
        }
        deepThrow(level - 1);
    }

    private static void testThrowAndCatch() {
        boolean caughtCustom = false;
        try {
            deepThrow(12);
        } catch (CustomBoom e) {
            caughtCustom = e.code == 42 && "boom".equals(e.getMessage());
        }
        check(caughtCustom, "throw/move-exception");

        RuntimeException nilEx = null;
        boolean caughtNullThrow = false;
        try {
            throw nilEx;
        } catch (NullPointerException expected) {
            caughtNullThrow = true;
        }
        check(caughtNullThrow, "throw null");
    }

    public static void main(String[] args) throws Exception {
        for (int round = 0; round < 3; round++) {
            testFields();
            testArraysAndFillData();
            Object head = returnChainAndCast();
            check(head != null, "head retained");
            testThrowAndCatch();
            churnGc();
        }
        testMonitors();
        System.out.println("MTERP_HEAP_REF_SMOKE_OK");
    }
}

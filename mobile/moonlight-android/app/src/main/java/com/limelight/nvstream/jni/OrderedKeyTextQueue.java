package com.limelight.nvstream.jni;

import androidx.annotation.Nullable;

import com.limelight.LimeLog;
import com.limelight.nvstream.input.KeyboardPacket;
import com.limelight.utils.WindowsVkConstants;

import java.util.ArrayDeque;
import java.util.Arrays;
import java.util.HashSet;
import java.util.Iterator;
import java.util.Set;
import java.util.concurrent.Executors;
import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.ScheduledFuture;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;

/**
 * Unified bounded cross-channel causal FIFO queue and lock-free all-channel input teardown gate
 * for {@link MoonBridge}, guaranteeing:
 * <ul>
 *     <li>Zero-allocation direct JNI fast path when idle (no active {@code LBQ_BOUND_EXCEEDED} backlog);</li>
 *     <li>Strict cross-channel causal FIFO ordering when a long paste triggers {@code 8ms} backoff;</li>
 *     <li>17-bit E0-extended-isolated key-slot tracking (preserving full 16-bit {@code keyMap} plus
 *         bit 16 for {@link MoonBridge#SS_KBE_FLAG_EXTENDED}, excluding {@code VK_PAUSE = 0x13} and
 *         {@code VK_RSHIFT = 0xA1}) so concurrent Main {@code Enter (0x0D)} and Numpad
 *         {@code Enter (0x010D)} never collide during orphan {@link KeyboardPacket#KEY_UP}
 *         suppression or {@code 2048..2432} release deduplication;</li>
 *     <li>Post-drain {@code FRAME_INPUT_KEY_SYNC (0x1A)} all-keys-up callback recovery if extreme
 *         {@code >= 2432} saturation ever drops a {@code KEY_UP} for an actually pressed key;</li>
 *     <li>Uninterruptible, reentrancy-safe teardown barrier ({@link #shutdownAndAwaitInFlight()})
 *         across all 17 input JNI channels prior to native {@code LiStopConnection()}.</li>
 * </ul>
 */
final class OrderedKeyTextQueue {

    static final int MAX_ORDERED_CAUSAL_EVENTS = 2048;
    static final int KEY_UP_EMERGENCY_SLACK = 128;
    static final int KEY_UP_DEDUP_HARD_RESERVE = 256;
    static final int MAX_ORDERED_EVENTS_WITH_KEY_UP_SLACK =
            MAX_ORDERED_CAUSAL_EVENTS + KEY_UP_EMERGENCY_SLACK;
    static final int MAX_ORDERED_EVENTS_ABSOLUTE_CEILING =
            MAX_ORDERED_EVENTS_WITH_KEY_UP_SLACK + KEY_UP_DEDUP_HARD_RESERVE;
    static final int MAX_ORDERED_UTF8_BACKLOG_BYTES = 256 * 1024;

    private static final int GATE_OPEN_BIT = 0x4000_0000;
    private static final int READER_COUNT_MASK = 0x3FFF_FFFF;

    private static final class PendingCausalEvent {
        final boolean isKey;
        final byte[] utf8Data;
        int utf8Pos;
        final short keyMap;
        final byte keyDirection;
        byte modifier;
        byte flags;

        private PendingCausalEvent(
                boolean isKey, byte[] utf8Data, int utf8Pos,
                short keyMap, byte keyDirection, byte modifier, byte flags
        ) {
            this.isKey = isKey;
            this.utf8Data = utf8Data;
            this.utf8Pos = utf8Pos;
            this.keyMap = keyMap;
            this.keyDirection = keyDirection;
            this.modifier = modifier;
            this.flags = flags;
        }

        static PendingCausalEvent forUtf8(byte[] data, int pos) {
            return new PendingCausalEvent(false, data, pos, (short) 0, (byte) 0, (byte) 0, (byte) 0);
        }

        static PendingCausalEvent forKey(short keyMap, byte keyDirection, byte modifier, byte flags) {
            return new PendingCausalEvent(true, null, 0, keyMap, keyDirection, modifier, flags);
        }
    }

    private static final Object LOCK = new Object();
    private static final ArrayDeque<PendingCausalEvent> ORDERED_QUEUE = new ArrayDeque<>();
    private static final Set<Integer> ACCEPTED_DOWN_KEYS = new HashSet<>();
    private static final Set<Integer> DROPPED_ORPHAN_KEYS = new HashSet<>();
    private static final AtomicInteger DIRECT_INPUT_GATE = new AtomicInteger(GATE_OPEN_BIT);
    private static final ThreadLocal<int[]> REENTRANT_JNI_DEPTH =
            ThreadLocal.withInitial(() -> new int[1]);

    private static int queuedUtf8Bytes = 0;
    private static long droppedKeyDownCount = 0L;
    private static long droppedUtf8BytesCount = 0L;
    private static long suppressedOrphanKeyUpCount = 0L;
    private static long triggeredPostDrainKeySyncCount = 0L;
    private static boolean pendingFullKeySyncAfterDrain = false;
    private static int postDrainSyncInFlight = 0;
    @Nullable
    private static Runnable postDrainKeySyncCallback = null;
    private static ScheduledExecutorService executor;
    private static ScheduledFuture<?> pendingDrainFuture;
    private static boolean drainScheduled = false;
    private static boolean acceptingInput = true;
    private static int inFlightCausalJniCalls = 0;
    private static int generation = 0;

    private OrderedKeyTextQueue() {
    }

    /**
     * Maps {@code (keyMap, flags)} into an extended-isolated 17-bit key slot: preserves all 16 bits
     * of {@code keyMap} while setting bit 16 ({@code 0x1_0000}) when
     * {@link MoonBridge#SS_KBE_FLAG_EXTENDED} is active ({@code VK_PAUSE = 0x13} and
     * {@code VK_RSHIFT = 0xA1} never set {@code E0}).
     */
    static int keySlot(short keyMap, byte flags) {
        int raw16 = keyMap & 0xFFFF;
        boolean ext = !WindowsVkConstants.neverCarriesExtendedE0(raw16)
                && ((flags & MoonBridge.SS_KBE_FLAG_EXTENDED) != 0);
        return (ext ? 0x1_0000 : 0) | raw16;
    }

    static void setPostDrainKeySyncCallback(@Nullable Runnable callback) {
        synchronized (LOCK) {
            postDrainKeySyncCallback = callback;
        }
    }

    static boolean tryEnterDirectInputJni() {
        for (;;) {
            int state = DIRECT_INPUT_GATE.get();
            if ((state & GATE_OPEN_BIT) == 0) {
                return false;
            }
            if (DIRECT_INPUT_GATE.compareAndSet(state, state + 1)) {
                REENTRANT_JNI_DEPTH.get()[0]++;
                return true;
            }
        }
    }

    static void exitDirectInputJni() {
        int[] depth = REENTRANT_JNI_DEPTH.get();
        if (depth[0] > 0) {
            depth[0]--;
        }
        int after = DIRECT_INPUT_GATE.decrementAndGet();
        if ((after & GATE_OPEN_BIT) == 0 && (after & READER_COUNT_MASK) == 0) {
            synchronized (LOCK) {
                LOCK.notifyAll();
            }
        }
    }

    private static void setDirectGateOpenBit(boolean open) {
        for (;;) {
            int state = DIRECT_INPUT_GATE.get();
            int next = open ? (state | GATE_OPEN_BIT) : (state & ~GATE_OPEN_BIT);
            if (state == next || DIRECT_INPUT_GATE.compareAndSet(state, next)) {
                return;
            }
        }
    }

    private static void clearQueueLocked() {
        if (pendingDrainFuture != null) {
            pendingDrainFuture.cancel(false);
            pendingDrainFuture = null;
        }
        ORDERED_QUEUE.clear();
        ACCEPTED_DOWN_KEYS.clear();
        DROPPED_ORPHAN_KEYS.clear();
        pendingFullKeySyncAfterDrain = false;
        queuedUtf8Bytes = 0;
        drainScheduled = false;
    }

    static void resetForSession() {
        synchronized (LOCK) {
            generation++;
            clearQueueLocked();
            droppedKeyDownCount = 0L;
            droppedUtf8BytesCount = 0L;
            suppressedOrphanKeyUpCount = 0L;
            triggeredPostDrainKeySyncCount = 0L;
            acceptingInput = true;
            setDirectGateOpenBit(true);
            LOCK.notifyAll();
        }
    }

    static long getDroppedKeyDownCount() {
        synchronized (LOCK) {
            return droppedKeyDownCount;
        }
    }

    static long getDroppedUtf8BytesCount() {
        synchronized (LOCK) {
            return droppedUtf8BytesCount;
        }
    }

    static long getSuppressedOrphanKeyUpCount() {
        synchronized (LOCK) {
            return suppressedOrphanKeyUpCount;
        }
    }

    static long getTriggeredPostDrainKeySyncCount() {
        synchronized (LOCK) {
            return triggeredPostDrainKeySyncCount;
        }
    }

    static int truncateUtf8PrefixAtCodePointBoundary(byte[] buf, int offset, int length, int maxBytes) {
        if (maxBytes <= 0 || length <= 0) {
            return 0;
        }
        if (maxBytes >= length) {
            return length;
        }
        int cut = offset + maxBytes;
        int floor = Math.max(offset, cut - 4);
        while (cut > floor && (buf[cut] & 0xC0) == 0x80) {
            cut--;
        }
        return cut <= offset ? 0 : (cut - offset);
    }

    static void clearPending() {
        synchronized (LOCK) {
            generation++;
            clearQueueLocked();
            LOCK.notifyAll();
        }
    }

    static void shutdownAndAwaitInFlight() {
        synchronized (LOCK) {
            acceptingInput = false;
            setDirectGateOpenBit(false);
            generation++;
            clearQueueLocked();
            final int selfDepth = Math.max(0, REENTRANT_JNI_DEPTH.get()[0]);
            boolean interrupted = false;
            try {
                while ((inFlightCausalJniCalls + (DIRECT_INPUT_GATE.get() & READER_COUNT_MASK)) > selfDepth) {
                    try {
                        LOCK.wait(5L);
                    } catch (InterruptedException e) {
                        interrupted = true;
                    }
                }
            } finally {
                if (interrupted) {
                    Thread.currentThread().interrupt();
                }
            }
            LOCK.notifyAll();
        }
    }

    static boolean isAcceptingInput() {
        synchronized (LOCK) {
            return acceptingInput && (DIRECT_INPUT_GATE.get() & GATE_OPEN_BIT) != 0;
        }
    }

    static int getInFlightJniCount() {
        synchronized (LOCK) {
            return inFlightCausalJniCalls + (DIRECT_INPUT_GATE.get() & READER_COUNT_MASK);
        }
    }

    static int getPendingQueueSize() {
        synchronized (LOCK) {
            return ORDERED_QUEUE.size();
        }
    }

    private static int invokeSendUtf8NativeLocked(byte[] buf, int offset, int length) {
        inFlightCausalJniCalls++;
        int[] depth = REENTRANT_JNI_DEPTH.get();
        depth[0]++;
        try {
            return MoonBridge.sendUtf8BytesNative(buf, offset, length);
        } finally {
            depth[0]--;
            inFlightCausalJniCalls--;
            if (inFlightCausalJniCalls == 0) {
                LOCK.notifyAll();
            }
        }
    }

    private static int invokeSendKeyboardNativeLocked(short keyMap, byte keyDirection, byte modifier, byte flags) {
        inFlightCausalJniCalls++;
        int[] depth = REENTRANT_JNI_DEPTH.get();
        depth[0]++;
        try {
            return MoonBridge.sendKeyboardInputNative(keyMap, keyDirection, modifier, flags);
        } finally {
            depth[0]--;
            inFlightCausalJniCalls--;
            if (inFlightCausalJniCalls == 0) {
                LOCK.notifyAll();
            }
        }
    }

    private static ScheduledExecutorService ensureExecutorLocked() {
        if (executor == null || executor.isShutdown()) {
            executor = Executors.newSingleThreadScheduledExecutor(r -> {
                Thread t = new Thread(r, "MoonBridge-OrderedKeyTextQueue");
                t.setDaemon(true);
                return t;
            });
        }
        return executor;
    }

    private static void scheduleBackoffDrainLocked(final int expectedGen) {
        if (!acceptingInput || drainScheduled || ORDERED_QUEUE.isEmpty()) {
            return;
        }
        drainScheduled = true;
        pendingDrainFuture = ensureExecutorLocked().schedule(
                () -> drainOrderedQueue(expectedGen),
                MoonBridge.UTF8_PASTE_BACKOFF_MS,
                TimeUnit.MILLISECONDS);
    }

    private static void drainOrderedQueue(final int expectedGeneration) {
        Runnable syncCallbackToRun = null;
        synchronized (LOCK) {
            drainScheduled = false;
            pendingDrainFuture = null;
            if (!acceptingInput || expectedGeneration != generation) {
                LOCK.notifyAll();
                return;
            }
            while (!ORDERED_QUEUE.isEmpty()) {
                PendingCausalEvent head = ORDERED_QUEUE.peekFirst();
                if (head.isKey) {
                    int rc = invokeSendKeyboardNativeLocked(
                            head.keyMap, head.keyDirection, head.modifier, head.flags);
                    if (rc <= -2) {
                        clearQueueLocked();
                        LOCK.notifyAll();
                        return;
                    }
                    if (rc != 0) {
                        scheduleBackoffDrainLocked(expectedGeneration);
                        return;
                    }
                    ORDERED_QUEUE.pollFirst();
                } else {
                    int remaining = head.utf8Data.length - head.utf8Pos;
                    if (remaining <= 0) {
                        ORDERED_QUEUE.pollFirst();
                        continue;
                    }
                    int sent = invokeSendUtf8NativeLocked(head.utf8Data, head.utf8Pos, remaining);
                    if (sent <= -2) {
                        clearQueueLocked();
                        LOCK.notifyAll();
                        return;
                    }
                    if (sent <= 0) {
                        scheduleBackoffDrainLocked(expectedGeneration);
                        return;
                    }
                    head.utf8Pos += sent;
                    queuedUtf8Bytes = Math.max(0, queuedUtf8Bytes - sent);
                    if (head.utf8Pos >= head.utf8Data.length) {
                        ORDERED_QUEUE.pollFirst();
                    } else {
                        scheduleBackoffDrainLocked(expectedGeneration);
                        return;
                    }
                }
            }
            if (pendingFullKeySyncAfterDrain) {
                pendingFullKeySyncAfterDrain = false;
                ACCEPTED_DOWN_KEYS.clear();
                DROPPED_ORPHAN_KEYS.clear();
                triggeredPostDrainKeySyncCount++;
                syncCallbackToRun = postDrainKeySyncCallback;
                if (syncCallbackToRun != null) {
                    postDrainSyncInFlight++;
                }
            }
            LOCK.notifyAll();
        }
        if (syncCallbackToRun != null) {
            try {
                syncCallbackToRun.run();
            } catch (Throwable t) {
                LimeLog.warning("OrderedKeyTextQueue post-drain KEY_SYNC callback threw: " + t.getMessage());
            } finally {
                synchronized (LOCK) {
                    postDrainSyncInFlight = Math.max(0, postDrainSyncInFlight - 1);
                    LOCK.notifyAll();
                }
            }
        }
    }

    static boolean awaitDrainForTest(long timeoutMs) throws InterruptedException {
        long deadlineNs = System.nanoTime() + (Math.max(0L, timeoutMs) * 1_000_000L);
        synchronized (LOCK) {
            while (!ORDERED_QUEUE.isEmpty() || drainScheduled || postDrainSyncInFlight > 0) {
                long remainingNs = deadlineNs - System.nanoTime();
                if (remainingNs <= 0L) {
                    return ORDERED_QUEUE.isEmpty() && !drainScheduled && postDrainSyncInFlight == 0;
                }
                LOCK.wait(Math.max(1L, (remainingNs + 999_999L) / 1_000_000L));
            }
            return true;
        }
    }

    static void dispatchKeyboard(short keyMap, byte keyDirection, byte modifier, byte flags) {
        synchronized (LOCK) {
            if (!acceptingInput) {
                return;
            }
            final boolean isKeyUp = (keyDirection == KeyboardPacket.KEY_UP);
            final int slot = keySlot(keyMap, flags);
            final Integer boxedSlot = slot;
            if (isKeyUp && !ACCEPTED_DOWN_KEYS.contains(boxedSlot) && DROPPED_ORPHAN_KEYS.remove(boxedSlot)) {
                suppressedOrphanKeyUpCount++;
                return;
            }
            if (ORDERED_QUEUE.isEmpty()) {
                int rc = invokeSendKeyboardNativeLocked(keyMap, keyDirection, modifier, flags);
                if (rc == 0) {
                    if (isKeyUp) {
                        ACCEPTED_DOWN_KEYS.remove(boxedSlot);
                    } else {
                        ACCEPTED_DOWN_KEYS.add(boxedSlot);
                    }
                    DROPPED_ORPHAN_KEYS.remove(boxedSlot);
                    return;
                }
                if (rc <= -2) {
                    clearQueueLocked();
                    return;
                }
            }
            final int size = ORDERED_QUEUE.size();
            if (!isKeyUp && size >= MAX_ORDERED_CAUSAL_EVENTS - 64) {
                PendingCausalEvent tail = ORDERED_QUEUE.peekLast();
                if (tail != null && tail.isKey
                        && tail.keyDirection == keyDirection
                        && tail.keyMap == keyMap
                        && tail.modifier == modifier
                        && tail.flags == flags) {
                    ACCEPTED_DOWN_KEYS.add(boxedSlot);
                    DROPPED_ORPHAN_KEYS.remove(boxedSlot);
                    return;
                }
            }
            if (!isKeyUp) {
                if (size < MAX_ORDERED_CAUSAL_EVENTS) {
                    ORDERED_QUEUE.addLast(PendingCausalEvent.forKey(keyMap, keyDirection, modifier, flags));
                    ACCEPTED_DOWN_KEYS.add(boxedSlot);
                    DROPPED_ORPHAN_KEYS.remove(boxedSlot);
                    scheduleBackoffDrainLocked(generation);
                } else {
                    droppedKeyDownCount++;
                    if (!ACCEPTED_DOWN_KEYS.contains(boxedSlot)) {
                        DROPPED_ORPHAN_KEYS.add(boxedSlot);
                    }
                    LimeLog.warning("OrderedKeyTextQueue reached capacity (" + size + "); dropping excess KEY_DOWN");
                }
                return;
            }
            if (size < MAX_ORDERED_EVENTS_WITH_KEY_UP_SLACK) {
                ORDERED_QUEUE.addLast(PendingCausalEvent.forKey(keyMap, keyDirection, modifier, flags));
                ACCEPTED_DOWN_KEYS.remove(boxedSlot);
                scheduleBackoffDrainLocked(generation);
                return;
            }
            for (Iterator<PendingCausalEvent> it = ORDERED_QUEUE.descendingIterator(); it.hasNext(); ) {
                PendingCausalEvent ev = it.next();
                if (ev.isKey && keySlot(ev.keyMap, ev.flags) == slot) {
                    if (ev.keyDirection == KeyboardPacket.KEY_UP) {
                        ev.modifier = modifier;
                        ev.flags = flags;
                        ACCEPTED_DOWN_KEYS.remove(boxedSlot);
                        scheduleBackoffDrainLocked(generation);
                        return;
                    }
                    break;
                }
            }
            if (size < MAX_ORDERED_EVENTS_ABSOLUTE_CEILING) {
                ORDERED_QUEUE.addLast(PendingCausalEvent.forKey(keyMap, keyDirection, modifier, flags));
                ACCEPTED_DOWN_KEYS.remove(boxedSlot);
                scheduleBackoffDrainLocked(generation);
            } else {
                if (ACCEPTED_DOWN_KEYS.remove(boxedSlot)) {
                    pendingFullKeySyncAfterDrain = true;
                }
                LimeLog.warning("OrderedKeyTextQueue reached absolute KEY_UP ceiling (" + size
                        + "); postDrainKeySync=" + pendingFullKeySyncAfterDrain);
            }
        }
    }

    static void dispatchUtf8Bytes(byte[] utf8, int offset, int length) {
        if (utf8 == null || offset < 0 || length <= 0 || offset + length > utf8.length) {
            return;
        }
        byte[] targetBuf = utf8;
        int targetOffset = offset;
        int targetLen = length;
        int nulCount = 0;
        for (int i = 0; i < length; i++) {
            if (utf8[offset + i] == 0) {
                nulCount++;
            }
        }
        if (nulCount > 0) {
            if (nulCount == length) {
                return;
            }
            byte[] stripped = new byte[length - nulCount];
            int w = 0;
            for (int i = 0; i < length; i++) {
                byte b = utf8[offset + i];
                if (b != 0) {
                    stripped[w++] = b;
                }
            }
            targetBuf = stripped;
            targetOffset = 0;
            targetLen = w;
        }

        synchronized (LOCK) {
            if (!acceptingInput) {
                return;
            }
            int enqueueOff = targetOffset;
            int enqueueLen = targetLen;
            if (ORDERED_QUEUE.isEmpty()) {
                int sent = invokeSendUtf8NativeLocked(targetBuf, targetOffset, targetLen);
                if (sent <= -2 || sent >= targetLen) {
                    return;
                }
                if (sent > 0) {
                    enqueueOff = targetOffset + sent;
                    enqueueLen = targetLen - sent;
                }
            }
            int availBytes = MAX_ORDERED_UTF8_BACKLOG_BYTES - queuedUtf8Bytes;
            if (ORDERED_QUEUE.size() >= MAX_ORDERED_CAUSAL_EVENTS || availBytes <= 0) {
                droppedUtf8BytesCount += enqueueLen;
                LimeLog.warning("OrderedKeyTextQueue UTF-8 backlog full; dropping " + enqueueLen + " paste bytes");
                return;
            }
            int acceptedLen = enqueueLen;
            if (acceptedLen > availBytes) {
                acceptedLen = truncateUtf8PrefixAtCodePointBoundary(targetBuf, enqueueOff, enqueueLen, availBytes);
                droppedUtf8BytesCount += (enqueueLen - acceptedLen);
                if (acceptedLen <= 0) {
                    return;
                }
                LimeLog.warning("OrderedKeyTextQueue truncated oversize paste at UTF-8 boundary ("
                        + acceptedLen + "/" + enqueueLen + " bytes accepted)");
            }
            byte[] queued = Arrays.copyOfRange(targetBuf, enqueueOff, enqueueOff + acceptedLen);
            ORDERED_QUEUE.addLast(PendingCausalEvent.forUtf8(queued, 0));
            queuedUtf8Bytes += queued.length;
            scheduleBackoffDrainLocked(generation);
        }
    }
}

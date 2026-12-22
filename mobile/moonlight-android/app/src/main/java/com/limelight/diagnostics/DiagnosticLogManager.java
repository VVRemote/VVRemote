package com.limelight.diagnostics;

import android.content.Context;
import android.util.Log;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import java.io.BufferedOutputStream;
import java.io.File;
import java.io.FileOutputStream;
import java.io.OutputStream;
import java.nio.charset.StandardCharsets;
import java.text.SimpleDateFormat;
import java.util.ArrayList;
import java.util.Date;
import java.util.EnumSet;
import java.util.List;
import java.util.Locale;
import java.util.Set;
import java.util.TimeZone;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicLong;
import java.util.function.LongSupplier;

public final class DiagnosticLogManager {
    public static final int RING_CAPACITY = 512;
    private static final int RATE_BUCKETS = 128;
    private static final long RATE_WINDOW_NS = TimeUnit.SECONDS.toNanos(10);
    private static final int RATE_BURST_LIMIT = 3;
    private static final long MAX_SESSION_FILE_BYTES = 256L * 1024L;
    private static final String LOGCAT_TAG = "VVRemoteDiag";

    public static final class LogEntry {
        public final long seq;
        public final long epochMs;
        public final LogLevel level;
        public final LogSubsystem subsystem;
        public final String code;
        public final String formattedLine;

        LogEntry(long seq, long epochMs, LogLevel level, LogSubsystem subsystem, String code, String formattedLine) {
            this.seq = seq;
            this.epochMs = epochMs;
            this.level = level;
            this.subsystem = subsystem;
            this.code = code;
            this.formattedLine = formattedLine;
        }
    }

    private static final class RateBucket {
        long keyHash;
        long windowStartNs;
        int emittedInWindow;
        int suppressedCount;
    }

    private static final DiagnosticLogManager INSTANCE = new DiagnosticLogManager();

    private final LogEntry[] ring = new LogEntry[RING_CAPACITY];
    private final Object ringLock = new Object();
    private final AtomicLong nextSeq = new AtomicLong(1L);

    private final RateBucket[] rateBuckets = new RateBucket[RATE_BUCKETS];
    private final LinkedBlockingQueue<String> diskQueue = new LinkedBlockingQueue<>(1024);
    private final AtomicBoolean writerStarted = new AtomicBoolean(false);
    private final AtomicBoolean echoToAndroidLogcat = new AtomicBoolean(true);

    private volatile File diagDir = null;
    private volatile LongSupplier epochMsClock = System::currentTimeMillis;
    private volatile LongSupplier monoNsClock = System::nanoTime;

    private static final ThreadLocal<SimpleDateFormat> ISO_UTC_FMT = new ThreadLocal<SimpleDateFormat>() {
        @Override
        protected SimpleDateFormat initialValue() {
            SimpleDateFormat sdf = new SimpleDateFormat("yyyy-MM-dd'T'HH:mm:ss.SSS'Z'", Locale.US);
            sdf.setTimeZone(TimeZone.getTimeZone("UTC"));
            return sdf;
        }
    };

    private DiagnosticLogManager() {
        for (int i = 0; i < RATE_BUCKETS; i++) {
            rateBuckets[i] = new RateBucket();
        }
    }

    @NonNull
    public static DiagnosticLogManager getInstance() {
        return INSTANCE;
    }

    public void initialize(@NonNull Context context) {
        File dir = new File(context.getApplicationContext().getFilesDir(), "diagnostics");
        if (!dir.exists()) {
            //noinspection ResultOfMethodCallIgnored
            dir.mkdirs();
        }
        this.diagDir = dir;
        if (writerStarted.compareAndSet(false, true)) {
            Thread writer = new Thread(this::runDiskWriterLoop, "VVRemote-DiagWriter");
            writer.setDaemon(true);
            writer.setPriority(Thread.MIN_PRIORITY + 1);
            writer.start();
        }
    }

    @Nullable
    public File getDiagnosticsDir() {
        return diagDir;
    }

    public void setClocksForTest(@NonNull LongSupplier epochClock, @NonNull LongSupplier nanoClock, boolean logcatEcho) {
        this.epochMsClock = epochClock;
        this.monoNsClock = nanoClock;
        this.echoToAndroidLogcat.set(logcatEcho);
    }

    public void resetForTest() {
        synchronized (ringLock) {
            for (int i = 0; i < RING_CAPACITY; i++) {
                ring[i] = null;
            }
            nextSeq.set(1L);
            for (RateBucket b : rateBuckets) {
                b.keyHash = 0L;
                b.windowStartNs = 0L;
                b.emittedInWindow = 0;
                b.suppressedCount = 0;
            }
        }
        diskQueue.clear();
    }

    public void log(
            @NonNull LogLevel level,
            @NonNull LogSubsystem subsystem,
            @NonNull String code,
            @Nullable String message,
            @Nullable Throwable throwable,
            boolean rateLimited
    ) {
        log(level, subsystem, code, null, message, throwable, rateLimited);
    }

    public void log(
            @NonNull LogLevel level,
            @NonNull LogSubsystem subsystem,
            @NonNull String code,
            @Nullable String rateKey,
            @Nullable String message,
            @Nullable Throwable throwable,
            boolean rateLimited
    ) {
        String safeCode = normalizeCode(code);
        String bucketKey = (rateKey != null && !rateKey.trim().isEmpty()) ? rateKey.trim() : safeCode;
        int suppressedToReport = 0;
        if (rateLimited) {
            int decision = evaluateRateLimit(subsystem, bucketKey);
            if (decision < 0) {
                return;
            }
            suppressedToReport = decision;
        }

        long nowMs = epochMsClock.getAsLong();
        String threadName = Thread.currentThread().getName();
        String formatted = formatStandardLine(
                nowMs, level, subsystem, safeCode, message, threadName, throwable, suppressedToReport);

        recordInternal(nowMs, level, subsystem, safeCode, formatted, echoToAndroidLogcat.get());
    }

    public void ingestExternal(
            long timestampUtcMs,
            @NonNull LogLevel level,
            @NonNull LogSubsystem subsystem,
            @NonNull String code,
            @Nullable String originThreadOrTag,
            @Nullable String message,
            boolean echoLogcat
    ) {
        long effectiveMs = timestampUtcMs > 0L ? timestampUtcMs : epochMsClock.getAsLong();
        String safeCode = normalizeCode(code);
        String origin = (originThreadOrTag == null || originThreadOrTag.isEmpty()) ? "native" : originThreadOrTag;
        String formatted = formatStandardLine(
                effectiveMs, level, subsystem, safeCode, message, origin, null, 0);
        recordInternal(effectiveMs, level, subsystem, safeCode, formatted, echoLogcat && echoToAndroidLogcat.get());
    }

    private void recordInternal(
            long epochMs,
            LogLevel level,
            LogSubsystem subsystem,
            String code,
            String formattedLine,
            boolean echoLogcat
    ) {
        long seq;
        synchronized (ringLock) {
            seq = nextSeq.getAndIncrement();
            int slot = (int) ((seq - 1L) % RING_CAPACITY);
            ring[slot] = new LogEntry(seq, epochMs, level, subsystem, code, formattedLine);
        }

        if (diagDir != null) {
            diskQueue.offer(formattedLine);
        }

        if (echoLogcat) {
            emitToAndroidLogcat(level, formattedLine);
        }
    }

    private int evaluateRateLimit(LogSubsystem subsystem, String bucketKey) {
        long keyHash = (((long) subsystem.ordinal()) << 32) ^ (bucketKey.hashCode() & 0xFFFFFFFFL);
        if (keyHash == 0L) {
            keyHash = 1L;
        }
        int idx = (int) ((keyHash ^ (keyHash >>> 16)) & (RATE_BUCKETS - 1));
        RateBucket bucket = rateBuckets[idx];
        long nowNs = monoNsClock.getAsLong();

        synchronized (bucket) {
            if (bucket.keyHash != keyHash || (nowNs - bucket.windowStartNs) >= RATE_WINDOW_NS) {
                int priorSuppressed = (bucket.keyHash == keyHash) ? bucket.suppressedCount : 0;
                bucket.keyHash = keyHash;
                bucket.windowStartNs = nowNs;
                bucket.emittedInWindow = 1;
                bucket.suppressedCount = 0;
                return priorSuppressed;
            }
            if (bucket.emittedInWindow < RATE_BURST_LIMIT) {
                bucket.emittedInWindow++;
                return 0;
            }
            bucket.suppressedCount++;
            return -1;
        }
    }

    @NonNull
    public List<LogEntry> snapshotRecent(int maxCount, @Nullable LogSubsystem filterSubsystem) {
        Set<LogSubsystem> filter = filterSubsystem != null ? EnumSet.of(filterSubsystem) : null;
        return snapshotRecent(maxCount, filter);
    }

    @NonNull
    public List<LogEntry> snapshotRecent(int maxCount, @Nullable Set<LogSubsystem> filterSubsystems) {
        int cap = maxCount <= 0 ? RING_CAPACITY : Math.min(maxCount, RING_CAPACITY);
        boolean hasFilter = filterSubsystems != null && !filterSubsystems.isEmpty();
        List<LogEntry> allOrdered;
        synchronized (ringLock) {
            long currentNext = nextSeq.get();
            long totalWritten = currentNext - 1L;
            if (totalWritten <= 0L) {
                return new ArrayList<>(0);
            }
            long startSeq = Math.max(1L, currentNext - RING_CAPACITY);
            allOrdered = new ArrayList<>((int) (currentNext - startSeq));
            for (long s = startSeq; s < currentNext; s++) {
                LogEntry e = ring[(int) ((s - 1L) % RING_CAPACITY)];
                if (e != null && e.seq == s && (!hasFilter || filterSubsystems.contains(e.subsystem))) {
                    allOrdered.add(e);
                }
            }
        }
        int size = allOrdered.size();
        if (size <= cap) {
            return allOrdered;
        }
        return new ArrayList<>(allOrdered.subList(size - cap, size));
    }

    @NonNull
    public static String formatIsoUtc(long epochMs) {
        SimpleDateFormat sdf = ISO_UTC_FMT.get();
        return sdf != null ? sdf.format(new Date(epochMs)) : Long.toString(epochMs);
    }

    @NonNull
    static String formatStandardLine(
            long epochMs,
            @NonNull LogLevel level,
            @NonNull LogSubsystem subsystem,
            @NonNull String code,
            @Nullable String rawMessage,
            @NonNull String threadName,
            @Nullable Throwable throwable,
            int suppressedCount
    ) {
        String cleanMsg = LogSanitizer.sanitize(rawMessage);
        if (cleanMsg == null || cleanMsg.isEmpty()) {
            cleanMsg = "(no message)";
        } else {
            cleanMsg = cleanMsg.replace('\n', ' ').replace('\r', ' ');
        }

        StringBuilder sb = new StringBuilder(160);
        sb.append('[').append(formatIsoUtc(epochMs)).append(']')
          .append('[').append(level.label()).append(']')
          .append('[').append(subsystem.name()).append(']')
          .append('[').append(code).append("] ")
          .append(cleanMsg)
          .append(" | thread=").append(threadName);

        if (throwable != null) {
            sb.append(" | err=").append(summarizeThrowableChain(throwable));
        }
        if (suppressedCount > 0) {
            sb.append(" (+").append(suppressedCount).append(" suppressed)");
        }
        return sb.toString();
    }

    @NonNull
    public static String summarizeThrowableChain(@NonNull Throwable t) {
        StringBuilder sb = new StringBuilder(128);
        Throwable cur = t;
        int depth = 0;
        while (cur != null && depth < 4) {
            if (depth > 0) {
                sb.append(" <- ");
            }
            sb.append(cur.getClass().getSimpleName());
            String msg = LogSanitizer.sanitize(cur.getMessage());
            if (msg != null && !msg.isEmpty() && !"null".equalsIgnoreCase(msg.trim())) {
                sb.append(": ").append(msg.replace('\n', ' ').replace('\r', ' '));
            }
            StackTraceElement[] frames = cur.getStackTrace();
            if (frames != null && frames.length > 0) {
                StackTraceElement top = selectRelevantFrame(frames);
                sb.append(" (at ")
                  .append(top.getFileName() != null ? top.getFileName() : top.getClassName())
                  .append(':')
                  .append(top.getLineNumber())
                  .append(')');
            }
            Throwable next = cur.getCause();
            if (next == cur) {
                break;
            }
            cur = next;
            depth++;
        }
        return sb.toString();
    }

    @NonNull
    private static StackTraceElement selectRelevantFrame(@NonNull StackTraceElement[] frames) {
        for (StackTraceElement frame : frames) {
            String cls = frame.getClassName();
            if (cls != null && (cls.startsWith("com.limelight.") || cls.startsWith("com.easytier."))) {
                return frame;
            }
        }
        return frames[0];
    }

    @NonNull
    private static String normalizeCode(@Nullable String rawCode) {
        if (rawCode == null || rawCode.trim().isEmpty()) {
            return "GENERAL";
        }
        String trimmed = rawCode.trim().toUpperCase(Locale.US);
        StringBuilder sb = new StringBuilder(trimmed.length());
        for (int i = 0; i < trimmed.length(); i++) {
            char c = trimmed.charAt(i);
            if ((c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9') || c == '_') {
                sb.append(c);
            } else {
                sb.append('_');
            }
        }
        return sb.toString();
    }

    private static void emitToAndroidLogcat(LogLevel level, String line) {
        try {
            switch (level) {
                case FATAL:
                case ERROR:
                    Log.e(LOGCAT_TAG, line);
                    break;
                case WARN:
                    Log.w(LOGCAT_TAG, line);
                    break;
                default:
                    Log.i(LOGCAT_TAG, line);
                    break;
            }
        } catch (Throwable ignored) {
            // Safe fallback under host JVM unit tests where android.util.Log is stubbed
        }
    }

    private void runDiskWriterLoop() {
        AtomicInteger batchCount = new AtomicInteger();
        while (true) {
            try {
                String first = diskQueue.take();
                File dir = diagDir;
                if (dir == null) {
                    continue;
                }
                File currentFile = new File(dir, "session_current.log");
                if (currentFile.exists() && currentFile.length() >= MAX_SESSION_FILE_BYTES) {
                    File prevFile = new File(dir, "session_prev.log");
                    if (prevFile.exists()) {
                        //noinspection ResultOfMethodCallIgnored
                        prevFile.delete();
                    }
                    //noinspection ResultOfMethodCallIgnored
                    currentFile.renameTo(prevFile);
                }

                try (OutputStream fos = new FileOutputStream(currentFile, true);
                     BufferedOutputStream bos = new BufferedOutputStream(fos, 4096)) {
                    writeLineUtf8(bos, first);
                    batchCount.set(1);
                    String next;
                    while (batchCount.get() < 64 && (next = diskQueue.poll()) != null) {
                        writeLineUtf8(bos, next);
                        batchCount.incrementAndGet();
                    }
                    bos.flush();
                }
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
                return;
            } catch (Throwable ignored) {
            }
        }
    }

    private static void writeLineUtf8(OutputStream out, String line) throws java.io.IOException {
        out.write(line.getBytes(StandardCharsets.UTF_8));
        out.write('\n');
    }
}

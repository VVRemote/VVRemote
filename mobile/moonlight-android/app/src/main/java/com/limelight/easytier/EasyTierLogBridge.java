package com.limelight.easytier;

import android.os.SystemClock;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.easytier.jni.EasyTierJNI;
import com.google.gson.JsonArray;
import com.google.gson.JsonElement;
import com.google.gson.JsonObject;
import com.google.gson.JsonParser;
import com.limelight.LimeLog;
import com.limelight.diagnostics.DiagnosticLogManager;
import com.limelight.diagnostics.LogLevel;
import com.limelight.diagnostics.LogSubsystem;

import java.util.Locale;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicLong;

/**
 * Lock-free single-flight native diagnostic ring drainer bridging Rust {@code easytier-ffi} /
 * {@code vibe-quic-core} structured events ({@link EasyTierJNI#collectDiagnosticEvents(long, int)})
 * into Android's secret-redacted {@link DiagnosticLogManager}.
 *
 * <p>Tracks monotonic sequence numbers and {@code ring_epoch} resets across native engine restarts
 * so zero duplicate events are ingested and ring overwrites emit rate-limited drop telemetry.</p>
 */
public final class EasyTierLogBridge {
    private static final AtomicLong LAST_DRAINED_SEQ = new AtomicLong(0L);
    private static final AtomicBoolean DRAINING = new AtomicBoolean(false);
    private static volatile long lastRingEpoch = -1L;
    private static final int DRAIN_BATCH_LIMIT = 128;
    private static final int MAX_DRAIN_ROUNDS = 4;

    private EasyTierLogBridge() {
    }

    /** Non-blocking single-flight drain of up to {@code 4 * 128} queued native diagnostic events. */
    public static void drainNativeEvents() {
        if (!EasyTierJNI.isNativeAvailable()) {
            return;
        }
        if (!DRAINING.compareAndSet(false, true)) {
            return;
        }
        try {
            drainUnderSingleFlightLock();
        } finally {
            DRAINING.set(false);
        }
    }

    /** Bounded-wait blocking drain used when exporting crash/diagnostic reports. */
    public static void flushNativeEventsBlocking(long maxWaitMs) {
        if (!EasyTierJNI.isNativeAvailable()) {
            return;
        }
        long deadline = SystemClock.uptimeMillis() + Math.max(10L, maxWaitMs);
        while (!DRAINING.compareAndSet(false, true)) {
            if (SystemClock.uptimeMillis() >= deadline) {
                return;
            }
            try {
                Thread.sleep(8L);
            } catch (InterruptedException ie) {
                Thread.currentThread().interrupt();
                return;
            }
        }
        try {
            drainUnderSingleFlightLock();
        } finally {
            DRAINING.set(false);
        }
    }

    private static void drainUnderSingleFlightLock() {
        try {
            for (int round = 0; round < MAX_DRAIN_ROUNDS; round++) {
                long sinceSeq = LAST_DRAINED_SEQ.get();
                String rawJson = EasyTierJNI.collectDiagnosticEvents(sinceSeq, DRAIN_BATCH_LIMIT);
                if (rawJson == null || rawJson.isEmpty()) {
                    return;
                }
                JsonElement parsed = JsonParser.parseString(rawJson);
                if (parsed == null || !parsed.isJsonObject()) {
                    return;
                }
                JsonObject batch = parsed.getAsJsonObject();
                long ringEpoch = JsonNullSafe.optLong(batch, "ring_epoch", 0L);
                long latestSeq = JsonNullSafe.optLong(batch, "latest_seq", sinceSeq);
                long ringHeadSeq = JsonNullSafe.optLong(batch, "ring_head_seq", latestSeq);
                if ((lastRingEpoch > 0L && ringEpoch > 0L && ringEpoch != lastRingEpoch)
                        || (sinceSeq > 0L && ringHeadSeq >= 0L && sinceSeq > ringHeadSeq)) {
                    LAST_DRAINED_SEQ.set(0L);
                    lastRingEpoch = ringEpoch;
                    continue;
                }
                if (ringEpoch > 0L) {
                    lastRingEpoch = ringEpoch;
                }

                long dropped = JsonNullSafe.optLong(batch, "dropped", 0L);
                if (dropped > 0L) {
                    LimeLog.warnRateLimited("et_native_ring_drop", LogSubsystem.EASYTIER,
                            "ET_NATIVE_DIAG_DROPPED",
                            "Native diagnostic ring dropped " + dropped + " events before seq " + latestSeq,
                            null);
                }

                JsonArray events = JsonNullSafe.optArray(batch, "events");
                long maxObserved = sinceSeq;
                int ingestedCount = 0;
                if (events != null) {
                    DiagnosticLogManager logMgr = DiagnosticLogManager.getInstance();
                    for (int i = 0; i < events.size(); i++) {
                        JsonElement evEl = events.get(i);
                        if (evEl == null || !evEl.isJsonObject()) continue;
                        JsonObject ev = evEl.getAsJsonObject();
                        long seq = JsonNullSafe.optLong(ev, "seq", 0L);
                        if (seq <= LAST_DRAINED_SEQ.get() || seq <= maxObserved) continue;
                        maxObserved = seq;
                        ingestedCount++;

                        long tsEpochMs = JsonNullSafe.optLong(ev, "ts_epoch_ms", System.currentTimeMillis());
                        LogLevel level = parseLevel(JsonNullSafe.optCleanString(ev, "level", "INFO"));
                        String codeName = JsonNullSafe.optCleanString(ev, "code_name", "ET_NATIVE_EVENT");
                        String source = JsonNullSafe.optCleanString(ev, "source", "ffi");
                        String tag = JsonNullSafe.optNullableString(ev, "tag");
                        String instance = JsonNullSafe.optNullableString(ev, "instance");
                        String thread = JsonNullSafe.optCleanString(ev, "thread", "et-native");
                        String message = JsonNullSafe.optCleanString(ev, "message", "");

                        StringBuilder detail = new StringBuilder(message.length() + 40);
                        detail.append('[').append(source);
                        if (instance != null && !instance.isEmpty()) {
                            detail.append(':').append(instance);
                        }
                        if (tag != null && !tag.isEmpty() && !tag.equals(source)) {
                            detail.append('/').append(tag);
                        }
                        detail.append("] ").append(message);

                        logMgr.ingestExternal(
                                tsEpochMs,
                                level,
                                LogSubsystem.EASYTIER,
                                codeName,
                                thread,
                                detail.toString(),
                                false
                        );
                    }
                }

                long newCursor = ingestedCount > 0 ? maxObserved : Math.max(sinceSeq, Math.min(latestSeq, ringHeadSeq));
                if (newCursor > sinceSeq) {
                    updateCursorMonotonically(newCursor);
                } else {
                    break;
                }

                int rawEventCount = events != null ? events.size() : 0;
                boolean hasMore = JsonNullSafe.optBoolean(batch, "has_more", rawEventCount >= DRAIN_BATCH_LIMIT);
                if (!hasMore || ingestedCount == 0) {
                    break;
                }
            }
        } catch (Throwable t) {
            LimeLog.warnRateLimited("et_log_bridge_err", LogSubsystem.EASYTIER,
                    "ET_DIAG_BRIDGE_PARSE_ERR", "Failed to drain native diagnostic ring", t);
        }
    }

    /** Formats the most recent structured or plain-text error reported by the Rust FFI layer. */
    @NonNull
    public static String describeLastNativeError() {
        if (!EasyTierJNI.isNativeAvailable()) {
            String loadErr = EasyTierJNI.getLoadError();
            return loadErr != null ? loadErr : "native library unavailable";
        }
        try {
            String errJson = EasyTierJNI.getLastErrorJson();
            if (errJson != null && !errJson.isEmpty()) {
                JsonElement el = JsonParser.parseString(errJson);
                if (el != null && el.isJsonObject()) {
                    JsonObject obj = el.getAsJsonObject();
                    String codeName = JsonNullSafe.optNullableString(obj, "code_name");
                    String msg = JsonNullSafe.optNullableString(obj, "message");
                    if (msg != null) {
                        return codeName != null ? (codeName + ": " + msg) : msg;
                    }
                }
            }
        } catch (Throwable ignored) {
        }
        String plain = EasyTierJNI.getLastError();
        return (plain != null && !plain.isEmpty()) ? plain : "unknown native error";
    }

    /** Normalizes blank or literal {@code "null"} error strings to Java {@code null}. */
    @Nullable
    public static String sanitizeNullableError(@Nullable String err) {
        if (err == null) {
            return null;
        }
        String trimmed = err.trim();
        if (trimmed.isEmpty() || "null".equalsIgnoreCase(trimmed)) {
            return null;
        }
        return trimmed;
    }

    private static void updateCursorMonotonically(long candidate) {
        while (true) {
            long cur = LAST_DRAINED_SEQ.get();
            if (candidate <= cur || LAST_DRAINED_SEQ.compareAndSet(cur, candidate)) {
                return;
            }
        }
    }

    private static LogLevel parseLevel(@NonNull String raw) {
        switch (raw.toUpperCase(Locale.US)) {
            case "FATAL":
                return LogLevel.FATAL;
            case "ERROR":
                return LogLevel.ERROR;
            case "WARN":
            case "WARNING":
                return LogLevel.WARN;
            default:
                return LogLevel.INFO;
        }
    }
}

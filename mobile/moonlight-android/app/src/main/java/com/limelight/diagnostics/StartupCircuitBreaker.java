package com.limelight.diagnostics;

import android.annotation.SuppressLint;
import android.content.Context;
import android.content.SharedPreferences;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.easytier.EasyTierConfig;

import java.util.concurrent.atomic.AtomicBoolean;

public final class StartupCircuitBreaker {
    private static final String GUARD_PREFS = "vvremote_boot_guard";
    private static final String KEY_ARMED = "et_armed";
    private static final String KEY_STRIKES = "et_strikes";
    private static final String KEY_ARMED_AT_MS = "et_armed_at_ms";
    private static final String KEY_STAGE = "et_last_stage";
    private static final String KEY_TRIPPED_STAGE = "et_tripped_stage";
    private static final String KEY_TOAST_SHOWN = "et_tripped_toast_shown";

    public static final int MAX_CONSECUTIVE_STRIKES = 2;
    public static final long STRIKE_WINDOW_MS = 5L * 60L * 1000L;

    // Prevents rapid in-process config reloads from incrementing crash strikes;
    // only a fresh OS process restarting while KEY_ARMED was left true counts as an unfinished crash strike.
    private static final AtomicBoolean ARMED_IN_CURRENT_PROCESS = new AtomicBoolean(false);

    private StartupCircuitBreaker() {
    }

    public static synchronized void resetProcessStateForTest() {
        ARMED_IN_CURRENT_PROCESS.set(false);
        EasyTierConfig.invalidateCache();
    }

    public static boolean checkAndApplyStartupGuard(@NonNull Context context) {
        return checkAndTripIfRepeatedCrash(context, System.currentTimeMillis());
    }

    /**
     * Checks if previous native startup attempts crashed repeatedly within STRIKE_WINDOW_MS.
     * If tripped, automatically disables EasyTier (preserving all saved config) so the app starts cleanly.
     *
     * @return true if the circuit breaker tripped and disabled EasyTier auto-start
     */
    @SuppressLint("ApplySharedPref")
    public static synchronized boolean checkAndTripIfRepeatedCrash(@NonNull Context context, long nowMs) {
        SharedPreferences guard = context.getSharedPreferences(GUARD_PREFS, Context.MODE_PRIVATE);
        boolean wasArmed = guard.getBoolean(KEY_ARMED, false);
        int strikes = guard.getInt(KEY_STRIKES, 0);
        long armedAt = guard.getLong(KEY_ARMED_AT_MS, 0L);
        String lastStage = guard.getString(KEY_STAGE, "UNKNOWN");

        if (!wasArmed) {
            return false;
        }

        if (nowMs - armedAt > STRIKE_WINDOW_MS) {
            ARMED_IN_CURRENT_PROCESS.set(false);
            guard.edit()
                    .putBoolean(KEY_ARMED, false)
                    .putInt(KEY_STRIKES, 0)
                    .commit();
            return false;
        }

        if (strikes >= MAX_CONSECUTIVE_STRIKES) {
            ARMED_IN_CURRENT_PROCESS.set(false);
            SharedPreferences etPrefs = context.getSharedPreferences(EasyTierConfig.PREFS_NAME, Context.MODE_PRIVATE);
            etPrefs.edit().putBoolean(EasyTierConfig.KEY_ENABLED, false).commit();
            EasyTierConfig.invalidateCache();

            guard.edit()
                    .putBoolean(KEY_ARMED, false)
                    .putInt(KEY_STRIKES, 0)
                    .putString(KEY_TRIPPED_STAGE, lastStage != null ? lastStage : "UNKNOWN")
                    .putBoolean(KEY_TOAST_SHOWN, false)
                    .commit();

            DiagnosticLogManager.getInstance().log(
                    LogLevel.ERROR,
                    LogSubsystem.EASYTIER,
                    "ET_BOOT_CIRCUIT_TRIPPED",
                    "Auto-disabled EasyTier after " + strikes
                            + " consecutive unfinished native startups at stage=" + lastStage,
                    null,
                    false
            );
            return true;
        }
        return false;
    }

    public static void beginStartupAttempt(@NonNull Context context, @Nullable String stage) {
        armBeforeNativeStart(context, stage != null && !stage.isEmpty() ? stage : "run_network_instance", System.currentTimeMillis());
    }

    @SuppressLint("ApplySharedPref")
    public static synchronized void armBeforeNativeStart(@NonNull Context context, @NonNull String stage, long nowMs) {
        SharedPreferences guard = context.getSharedPreferences(GUARD_PREFS, Context.MODE_PRIVATE);
        boolean alreadyArmedInThisProcess = ARMED_IN_CURRENT_PROCESS.getAndSet(true);
        boolean wasArmed = guard.getBoolean(KEY_ARMED, false);
        long prevArmedAt = guard.getLong(KEY_ARMED_AT_MS, 0L);
        int prevStrikes = (wasArmed && (nowMs - prevArmedAt <= STRIKE_WINDOW_MS))
                ? guard.getInt(KEY_STRIKES, 0)
                : 0;
        int nextStrikes = alreadyArmedInThisProcess ? Math.max(1, prevStrikes) : (prevStrikes + 1);

        guard.edit()
                .putBoolean(KEY_ARMED, true)
                .putInt(KEY_STRIKES, nextStrikes)
                .putLong(KEY_ARMED_AT_MS, nowMs)
                .putString(KEY_STAGE, LogSanitizer.sanitize(stage))
                .commit();
    }

    public static void markStartupHealthy(@NonNull Context context) {
        disarmAfterHealthyStart(context);
    }

    @SuppressLint("ApplySharedPref")
    public static synchronized void markStartupCleanlyAborted(@NonNull Context context) {
        ARMED_IN_CURRENT_PROCESS.set(false);
        SharedPreferences guard = context.getSharedPreferences(GUARD_PREFS, Context.MODE_PRIVATE);
        if (guard.getBoolean(KEY_ARMED, false)) {
            int prev = Math.max(0, guard.getInt(KEY_STRIKES, 1) - 1);
            guard.edit()
                    .putBoolean(KEY_ARMED, prev > 0)
                    .putInt(KEY_STRIKES, prev)
                    .commit();
        }
    }

    @SuppressLint("ApplySharedPref")
    public static synchronized void disarmAfterHealthyStart(@NonNull Context context) {
        ARMED_IN_CURRENT_PROCESS.set(false);
        SharedPreferences guard = context.getSharedPreferences(GUARD_PREFS, Context.MODE_PRIVATE);
        if (guard.getBoolean(KEY_ARMED, false) || guard.getInt(KEY_STRIKES, 0) > 0
                || guard.contains(KEY_TRIPPED_STAGE)) {
            guard.edit()
                    .putBoolean(KEY_ARMED, false)
                    .putInt(KEY_STRIKES, 0)
                    .remove(KEY_TRIPPED_STAGE)
                    .remove(KEY_TOAST_SHOWN)
                    .commit();
        }
    }

    public static synchronized boolean wasRecentlyTripped(@NonNull Context context) {
        SharedPreferences guard = context.getSharedPreferences(GUARD_PREFS, Context.MODE_PRIVATE);
        String stage = guard.getString(KEY_TRIPPED_STAGE, null);
        return stage != null && !stage.isEmpty();
    }

    public static synchronized boolean consumeTripToastOnce(@NonNull Context context) {
        SharedPreferences guard = context.getSharedPreferences(GUARD_PREFS, Context.MODE_PRIVATE);
        String stage = guard.getString(KEY_TRIPPED_STAGE, null);
        if (stage == null || stage.isEmpty()) {
            return false;
        }
        if (guard.getBoolean(KEY_TOAST_SHOWN, false)) {
            return false;
        }
        guard.edit().putBoolean(KEY_TOAST_SHOWN, true).apply();
        return true;
    }

    @NonNull
    public static synchronized String getLastTripReason(@NonNull Context context) {
        SharedPreferences guard = context.getSharedPreferences(GUARD_PREFS, Context.MODE_PRIVATE);
        String stage = guard.getString(KEY_TRIPPED_STAGE, null);
        return (stage != null && !stage.isEmpty()) ? stage : "native_startup";
    }

    public static synchronized void clearTrippedFlag(@NonNull Context context) {
        SharedPreferences guard = context.getSharedPreferences(GUARD_PREFS, Context.MODE_PRIVATE);
        guard.edit().remove(KEY_TRIPPED_STAGE).remove(KEY_TOAST_SHOWN).apply();
    }

    @Nullable
    public static synchronized String consumeTrippedNoticeStage(@NonNull Context context) {
        SharedPreferences guard = context.getSharedPreferences(GUARD_PREFS, Context.MODE_PRIVATE);
        String stage = guard.getString(KEY_TRIPPED_STAGE, null);
        if (stage != null) {
            guard.edit().remove(KEY_TRIPPED_STAGE).remove(KEY_TOAST_SHOWN).apply();
        }
        return stage;
    }
}

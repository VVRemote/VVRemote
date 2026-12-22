package com.limelight.diagnostics;

import android.app.ActivityManager;
import android.app.ApplicationExitInfo;
import android.content.Context;
import android.content.SharedPreferences;
import android.os.Build;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.PrintWriter;
import java.io.StringWriter;
import java.nio.charset.StandardCharsets;
import java.util.List;
import java.util.concurrent.atomic.AtomicBoolean;

public final class CrashBreadcrumbInstaller {
    private static final String PREFS_NAME = "vvremote_crash_breadcrumbs";
    private static final String KEY_LAST_CRASH_MS = "last_crash_ms";
    private static final String KEY_LAST_CRASH_SUMMARY = "last_crash_summary";
    private static final String KEY_LAST_NATIVE_EXIT_MS = "last_harvested_exit_ms";
    private static final String CRASH_FILE_NAME = "last_crash.log";
    private static final int BREADCRUMB_TAIL_COUNT = 80;

    private static final AtomicBoolean INSTALLED = new AtomicBoolean(false);
    private static final AtomicBoolean HANDLING_CRASH = new AtomicBoolean(false);

    private CrashBreadcrumbInstaller() {
    }

    public static void install(@NonNull Context context) {
        if (context instanceof android.content.ContextWrapper
                && ((android.content.ContextWrapper) context).getBaseContext() == null) {
            return;
        }
        final Context resolved = context.getApplicationContext();
        final Context appCtx = resolved != null ? resolved : context;
        DiagnosticLogManager.getInstance().initialize(appCtx);

        if (INSTALLED.compareAndSet(false, true)) {
            final Thread.UncaughtExceptionHandler previous = Thread.getDefaultUncaughtExceptionHandler();
            Thread.setDefaultUncaughtExceptionHandler((thread, throwable) -> {
                handleUncaughtException(appCtx, thread, throwable);
                if (previous != null) {
                    previous.uncaughtException(thread, throwable);
                }
            });
        }

        harvestPreviousNativeExitIfAny(appCtx);
    }

    public static void handleUncaughtException(
            @NonNull Context context,
            @NonNull Thread thread,
            @NonNull Throwable throwable
    ) {
        if (!HANDLING_CRASH.compareAndSet(false, true)) {
            return;
        }
        try {
            long nowMs = System.currentTimeMillis();
            String summary = DiagnosticLogManager.summarizeThrowableChain(throwable);
            DiagnosticLogManager.getInstance().log(
                    LogLevel.FATAL,
                    LogSubsystem.APP,
                    "APP_UNCAUGHT_CRASH",
                    "Uncaught exception on thread " + thread.getName(),
                    throwable,
                    false
            );

            DiagnosticReportBuilder report = new DiagnosticReportBuilder();
            report.section("Uncaught Fatal Exception")
                  .addField("Timestamp", DiagnosticLogManager.formatIsoUtc(nowMs))
                  .addField("Thread", thread.getName())
                  .addField("Device", Build.MANUFACTURER + " " + Build.MODEL)
                  .addField("Android SDK", Integer.toString(Build.VERSION.SDK_INT))
                  .addField("Summary", summary);

            StringWriter sw = new StringWriter(2048);
            throwable.printStackTrace(new PrintWriter(sw));
            report.section("Sanitized Stacktrace")
                  .addRawBlock(LogSanitizer.sanitize(sw.toString()));

            List<DiagnosticLogManager.LogEntry> recent =
                    DiagnosticLogManager.getInstance().snapshotRecent(BREADCRUMB_TAIL_COUNT, (LogSubsystem) null);
            DiagnosticReportBuilder.Section crumbSec = report.section("Recent Breadcrumbs");
            for (DiagnosticLogManager.LogEntry entry : recent) {
                crumbSec.addRawLine(entry.formattedLine);
            }

            File dir = new File(context.getFilesDir(), "diagnostics");
            if (!dir.exists()) {
                //noinspection ResultOfMethodCallIgnored
                dir.mkdirs();
            }
            File crashFile = new File(dir, CRASH_FILE_NAME);
            byte[] payload = report.build().getBytes(StandardCharsets.UTF_8);
            try (FileOutputStream fos = new FileOutputStream(crashFile, false)) {
                fos.write(payload);
                fos.flush();
                fos.getFD().sync();
            }

            SharedPreferences prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE);
            prefs.edit()
                    .putLong(KEY_LAST_CRASH_MS, nowMs)
                    .putString(KEY_LAST_CRASH_SUMMARY, summary)
                    .commit();
        } catch (Throwable ignored) {
        } finally {
            HANDLING_CRASH.set(false);
        }
    }

    private static void harvestPreviousNativeExitIfAny(@NonNull Context context) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) {
            return;
        }
        try {
            ActivityManager am = (ActivityManager) context.getSystemService(Context.ACTIVITY_SERVICE);
            if (am == null) {
                return;
            }
            List<ApplicationExitInfo> exits = am.getHistoricalProcessExitReasons(context.getPackageName(), 0, 1);
            if (exits == null || exits.isEmpty()) {
                return;
            }
            ApplicationExitInfo info = exits.get(0);
            int reason = info.getReason();
            if (reason != ApplicationExitInfo.REASON_CRASH_NATIVE
                    && reason != ApplicationExitInfo.REASON_ANR
                    && reason != ApplicationExitInfo.REASON_CRASH) {
                return;
            }
            long exitTs = info.getTimestamp();
            SharedPreferences prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE);
            if (exitTs <= prefs.getLong(KEY_LAST_NATIVE_EXIT_MS, 0L)) {
                return;
            }
            prefs.edit().putLong(KEY_LAST_NATIVE_EXIT_MS, exitTs).apply();

            String reasonLabel = reason == ApplicationExitInfo.REASON_CRASH_NATIVE
                    ? "NATIVE_SIGNAL"
                    : (reason == ApplicationExitInfo.REASON_ANR ? "ANR" : "JAVA_CRASH");
            String desc = LogSanitizer.sanitize(info.getDescription());
            String summary = "type=" + reasonLabel
                    + ", status=" + info.getStatus()
                    + (desc != null && !desc.isEmpty() ? (", desc=" + desc) : "");

            DiagnosticLogManager.getInstance().ingestExternal(
                    exitTs,
                    LogLevel.ERROR,
                    LogSubsystem.APP,
                    "APP_PREV_PROCESS_EXIT",
                    "ApplicationExitInfo",
                    summary,
                    true
            );
            if (reason == ApplicationExitInfo.REASON_CRASH_NATIVE || reason == ApplicationExitInfo.REASON_ANR) {
                prefs.edit()
                        .putLong(KEY_LAST_CRASH_MS, exitTs)
                        .putString(KEY_LAST_CRASH_SUMMARY, summary)
                        .apply();
            }
        } catch (Throwable ignored) {
        }
    }

    @Nullable
    public static String readLastCrashSummary(@NonNull Context context) {
        SharedPreferences prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE);
        long ts = prefs.getLong(KEY_LAST_CRASH_MS, 0L);
        String sum = prefs.getString(KEY_LAST_CRASH_SUMMARY, null);
        if (ts <= 0L || sum == null || sum.isEmpty()) {
            return null;
        }
        return DiagnosticLogManager.formatIsoUtc(ts) + " — " + sum;
    }

    @Nullable
    public static String readLastCrashReportFile(@NonNull Context context) {
        File crashFile = new File(new File(context.getFilesDir(), "diagnostics"), CRASH_FILE_NAME);
        if (!crashFile.exists()) {
            return null;
        }
        try (FileInputStream fis = new FileInputStream(crashFile);
             ByteArrayOutputStream baos = new ByteArrayOutputStream()) {
            byte[] buf = new byte[4096];
            int n;
            while ((n = fis.read(buf)) >= 0) {
                baos.write(buf, 0, n);
            }
            return new String(baos.toByteArray(), StandardCharsets.UTF_8);
        } catch (Throwable ignored) {
            return null;
        }
    }

    public static void clearLastCrashRecord(@NonNull Context context) {
        SharedPreferences prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE);
        prefs.edit().remove(KEY_LAST_CRASH_MS).remove(KEY_LAST_CRASH_SUMMARY).apply();
        File crashFile = new File(new File(context.getFilesDir(), "diagnostics"), CRASH_FILE_NAME);
        if (crashFile.exists()) {
            //noinspection ResultOfMethodCallIgnored
            crashFile.delete();
        }
    }
}

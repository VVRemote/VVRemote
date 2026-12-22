package com.limelight.diagnostics;

import android.app.Activity;
import android.content.ActivityNotFoundException;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.net.Uri;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.view.LayoutInflater;
import android.view.View;
import android.widget.TextView;
import android.widget.Toast;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;
import androidx.appcompat.app.AlertDialog;
import androidx.core.content.FileProvider;

import com.limelight.BuildConfig;
import com.limelight.LimeLog;
import com.limelight.R;
import com.limelight.easytier.EasyTierController;
import com.limelight.easytier.EasyTierDiagnosticContributor;
import com.limelight.easytier.EasyTierLogBridge;
import com.limelight.easytier.EasyTierPeerInspector;
import com.limelight.utils.DeviceUtils;
import com.limelight.utils.PerformanceDataTracker;

import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.util.List;
import java.util.function.Consumer;

/**
 * Single Source of Truth for diagnostic report dialogs, themed scrollable text rendering,
 * clipboard copy, and FileProvider export sharing across Settings, EasyTier, and Debug screens.
 * Uses {@link EasyTierController#queryNetworkSnapshotAsync} exclusively to prevent main-thread
 * or cross-executor blocking ANRs.
 */
public final class DiagnosticDialogHelper {

    private DiagnosticDialogHelper() {
    }

    public static boolean isActivityDead(@Nullable Activity activity) {
        if (activity == null || activity.isFinishing()) {
            return true;
        }
        return Build.VERSION.SDK_INT >= Build.VERSION_CODES.JELLY_BEAN_MR1 && activity.isDestroyed();
    }

    public static void showUnifiedReportDialogAsync(
            @NonNull final Activity activity,
            @NonNull final String title,
            final boolean includeShareButton,
            @Nullable final Consumer<AlertDialog> onDialogShown
    ) {
        if (isActivityDead(activity)) {
            return;
        }
        final Context appCtx = activity.getApplicationContext();
        final EasyTierController controller = EasyTierController.getInstance(appCtx);
        final Handler uiHandler = new Handler(Looper.getMainLooper());
        controller.queryNetworkSnapshotAsync(snapshot -> {
            if (isActivityDead(activity)) {
                return;
            }
            new Thread(() -> {
                final String reportText = buildUnifiedSystemReport(appCtx, controller, snapshot);
                uiHandler.post(() -> {
                    if (isActivityDead(activity)) {
                        return;
                    }
                    AlertDialog dialog = showScrollableReportDialog(
                            activity, title, reportText, includeShareButton);
                    if (onDialogShown != null) {
                        onDialogShown.accept(dialog);
                    }
                });
            }, "VVRemote-BuildDiag").start();
        });
    }

    @Nullable
    public static AlertDialog showScrollableReportDialog(
            @NonNull final Activity activity,
            @NonNull final String title,
            @NonNull final String reportText,
            final boolean includeShareButton
    ) {
        if (isActivityDead(activity)) {
            return null;
        }
        AlertDialog.Builder builder = com.limelight.utils.VibeDialogs.builder(activity);
        View dialogView = LayoutInflater.from(builder.getContext())
                .inflate(R.layout.dialog_scrollable_text, null, false);
        TextView tv = dialogView.findViewById(R.id.dialogScrollableText);
        tv.setText(reportText);

        builder.setTitle(title)
                .setView(dialogView)
                .setPositiveButton(android.R.string.ok, null)
                .setNeutralButton(android.R.string.copy, (d, w) -> {
                    ClipboardManager cm = (ClipboardManager) activity.getSystemService(Context.CLIPBOARD_SERVICE);
                    if (cm != null) {
                        cm.setPrimaryClip(ClipData.newPlainText(title, reportText));
                        Toast.makeText(activity, R.string.debug_diagnostics_copied, Toast.LENGTH_SHORT).show();
                    }
                });

        if (includeShareButton) {
            builder.setNegativeButton(R.string.diag_share_report, (d, w) -> {
                Intent share = new Intent(Intent.ACTION_SEND);
                share.setType("text/plain");
                share.putExtra(Intent.EXTRA_SUBJECT, activity.getString(R.string.vv_diagnostic_subject));
                share.putExtra(Intent.EXTRA_TEXT, reportText);
                try {
                    activity.startActivity(Intent.createChooser(share, title));
                } catch (Throwable ignored) {
                }
            });
        }

        AlertDialog dialog = builder.create();
        dialog.show();
        return dialog;
    }

    @NonNull
    public static String buildUnifiedSystemReport(
            @NonNull Context context,
            @NonNull EasyTierController controller,
            @NonNull EasyTierPeerInspector.NetworkSnapshot snapshot
    ) {
        EasyTierLogBridge.drainNativeEvents();
        DiagnosticReportBuilder rb = new DiagnosticReportBuilder();
        rb.section("System & Build")
                .addField("App Version", BuildConfig.VERSION_NAME + " (" + BuildConfig.VERSION_CODE + ")")
                .addField("Device", DeviceUtils.getManufacturer() + " " + DeviceUtils.getModel())
                .addField("Android", DeviceUtils.getSDKVersionName() + " (API " + Build.VERSION.SDK_INT + ")")
                .addField("Kernel", System.getProperty("os.version"))
                .addField("Last Crash/Exit", CrashBreadcrumbInstaller.readLastCrashSummary(context));

        String crashFile = CrashBreadcrumbInstaller.readLastCrashReportFile(context);
        if (crashFile != null && !crashFile.trim().isEmpty()) {
            rb.section("Last Crash Breadcrumb Report").addRawBlock(crashFile);
        }

        EasyTierDiagnosticContributor.appendSections(context, controller, snapshot, rb, 0);
        rb.appendRecentLogs("Recent Unified Diagnostics", DiagnosticLogManager.getInstance(), null, 100);
        return rb.build();
    }

    public static void shareDiagnosticReportAsync(
            @NonNull final Context context,
            @Nullable final Activity hostActivity
    ) {
        final Context appCtx = context.getApplicationContext();
        final Handler uiHandler = new Handler(Looper.getMainLooper());
        final EasyTierController etCtrl = EasyTierController.getInstance(appCtx);

        etCtrl.queryNetworkSnapshotAsync(etSnap -> new Thread(() -> {
            EasyTierLogBridge.flushNativeEventsBlocking(250L);
            PerformanceDataTracker tracker = new PerformanceDataTracker();
            String perfLogs = tracker.getLog(appCtx);
            String crashFile = CrashBreadcrumbInstaller.readLastCrashReportFile(appCtx);
            List<DiagnosticLogManager.LogEntry> recentEntries =
                    DiagnosticLogManager.getInstance().snapshotRecent(120, (LogSubsystem) null);
            String lastCrashSummary = CrashBreadcrumbInstaller.readLastCrashSummary(appCtx);

            boolean hasPerf = perfLogs != null && !perfLogs.trim().isEmpty();
            boolean hasCrashFile = crashFile != null && !crashFile.trim().isEmpty();
            boolean hasDiag = (recentEntries != null && !recentEntries.isEmpty())
                    || (lastCrashSummary != null && !lastCrashSummary.isEmpty());
            if (!hasPerf && !hasCrashFile && !hasDiag) {
                uiHandler.post(() -> Toast.makeText(
                        appCtx, appCtx.getString(R.string.toast_no_logs), Toast.LENGTH_SHORT).show());
                return;
            }

            DiagnosticReportBuilder report = new DiagnosticReportBuilder();
            report.section("System & Build")
                    .addField("App Version", BuildConfig.VERSION_NAME + " (" + BuildConfig.VERSION_CODE + ")")
                    .addField("Device", DeviceUtils.getManufacturer() + " " + DeviceUtils.getModel())
                    .addField("Android", DeviceUtils.getSDKVersionName() + " (API " + Build.VERSION.SDK_INT + ")")
                    .addField("Kernel", System.getProperty("os.version"));
            if (hasPerf) {
                report.section("Performance Statistics").addRawBlock(perfLogs);
            }
            if (lastCrashSummary != null) {
                report.section("Last Crash / Process Exit").addField("Summary", lastCrashSummary);
            }
            if (hasCrashFile) {
                report.section("Last Crash Breadcrumb Report").addRawBlock(crashFile);
            }
            EasyTierDiagnosticContributor.appendSections(appCtx, etCtrl, etSnap, report, 0);
            report.appendRecentLogs("Unified Diagnostic Log", DiagnosticLogManager.getInstance(), null, 120);
            String payload = report.build();

            try {
                File cacheDir = appCtx.getCacheDir();
                File logFile = new File(cacheDir, "vv-remote-logs.txt");
                try (FileOutputStream fos = new FileOutputStream(logFile)) {
                    fos.write(payload.getBytes(StandardCharsets.UTF_8));
                }

                final Uri logFileUri = FileProvider.getUriForFile(
                        appCtx,
                        appCtx.getPackageName() + ".fileprovider",
                        logFile
                );
                uiHandler.post(() -> {
                    Context launchCtx = (!isActivityDead(hostActivity)) ? hostActivity : context;
                    Intent emailIntent = new Intent(Intent.ACTION_SEND);
                    emailIntent.setType("text/plain");
                    emailIntent.putExtra(Intent.EXTRA_SUBJECT, appCtx.getString(R.string.email_subject));
                    emailIntent.putExtra(Intent.EXTRA_STREAM, logFileUri);
                    emailIntent.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
                    if (!(launchCtx instanceof Activity)) {
                        emailIntent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
                    }
                    try {
                        Intent chooser = Intent.createChooser(emailIntent, appCtx.getString(R.string.email_chooser_title));
                        if (!(launchCtx instanceof Activity)) {
                            chooser.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
                        }
                        launchCtx.startActivity(chooser);
                    } catch (ActivityNotFoundException ex) {
                        Toast.makeText(appCtx, appCtx.getString(R.string.toast_no_email_clients), Toast.LENGTH_SHORT).show();
                    }
                });
            } catch (IOException e) {
                LimeLog.error(LogSubsystem.UI, "LOG_EXPORT_IO_ERR", "Error writing diagnostic log export file", e);
            }
        }, "VVRemote-ExportDiag").start());
    }
}

package com.limelight.update;

import android.app.Activity;
import android.app.Application;
import android.content.ClipData;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.net.Uri;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.widget.Toast;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;
import androidx.appcompat.app.AlertDialog;
import androidx.preference.PreferenceManager;

import com.limelight.Game;
import com.limelight.PcView;
import com.limelight.PcViewPairingAndActionsHelper;
import com.limelight.R;
import com.limelight.preferences.StreamPrefContract;
import com.limelight.utils.HelpLauncher;
import com.limelight.utils.VibeDialogs;
import com.limelight.utils.VibeProgressDialog;
import com.limelight.vibe.files.OpenApkActivity;

import java.io.File;
import java.lang.ref.WeakReference;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicReference;

import javax.net.ssl.HttpsURLConnection;

/**
 * Coordinates silent background update pre-checks, opportune-moment update prompts on
 * {@link PcView}, and proactive {@link OpenApkActivity} installation immediately after SHA-256
 * and package-signature verification completes.
 */
public final class AppUpdatePromptHelper {

    static final long AUTO_RECHECK_DEBOUNCE_MS = 2L * 60L * 1000L;
    private static final long PROMPT_SETTLE_DELAY_MS = 450L;

    private static final Handler MAIN_HANDLER = new Handler(Looper.getMainLooper());
    private static final AtomicBoolean LIFECYCLE_INSTALLED = new AtomicBoolean(false);
    private static final AtomicBoolean CHECK_IN_FLIGHT = new AtomicBoolean(false);
    private static final AtomicBoolean DOWNLOAD_IN_FLIGHT = new AtomicBoolean(false);
    private static final AtomicBoolean STARTUP_CLEANED = new AtomicBoolean(false);
    private static final AtomicReference<AtomicBoolean> ACTIVE_CANCEL_FLAG = new AtomicReference<>();
    private static final AtomicReference<HttpsURLConnection> ACTIVE_DOWNLOAD_CONN = new AtomicReference<>();

    private static volatile WeakReference<Activity> resumedUiActivityRef = new WeakReference<>(null);
    private static volatile WeakReference<Activity> startedUiActivityRef = new WeakReference<>(null);
    private static volatile WeakReference<AlertDialog> activePromptDialogRef = new WeakReference<>(null);

    private static volatile AppUpdateChecker.ReleaseReport cachedReport = null;
    private static volatile boolean cachedPreviewChannel = false;
    private static volatile long lastSilentCheckElapsedMs = 0L;

    private static volatile int activeDownloadPercent = 0;
    private static volatile String activeDownloadAsset = "";
    private static volatile String dismissedSessionVersion = "";
    private static volatile Uri pendingPostStreamInstallUri = null;
    private static volatile String pendingPostStreamVersion = "";

    private static final Runnable SETTLED_PROMPT_TASK = AppUpdatePromptHelper::presentCachedUpdateIfOpportune;

    private AppUpdatePromptHelper() {
    }

    public static void install(@NonNull Application application) {
        if (LIFECYCLE_INSTALLED.compareAndSet(false, true)) {
            application.registerActivityLifecycleCallbacks(new Application.ActivityLifecycleCallbacks() {
                @Override
                public void onActivityCreated(@NonNull Activity activity, @Nullable Bundle savedInstanceState) {
                }

                @Override
                public void onActivityStarted(@NonNull Activity activity) {
                    if (isInstallHostCandidate(activity)) {
                        startedUiActivityRef = new WeakReference<>(activity);
                    }
                }

                @Override
                public void onActivityResumed(@NonNull Activity activity) {
                    if (!isInstallHostCandidate(activity)) {
                        return;
                    }
                    resumedUiActivityRef = new WeakReference<>(activity);
                    startedUiActivityRef = new WeakReference<>(activity);
                    if (consumePendingInstallIfReady(activity)) {
                        return;
                    }
                    startSilentPreCheckIfNeeded(activity.getApplicationContext());
                    scheduleOpportunePromptEvaluation();
                }

                @Override
                public void onActivityPaused(@NonNull Activity activity) {
                    Activity cur = resumedUiActivityRef.get();
                    if (cur == activity) {
                        resumedUiActivityRef = new WeakReference<>(null);
                    }
                }

                @Override
                public void onActivityStopped(@NonNull Activity activity) {
                    Activity cur = startedUiActivityRef.get();
                    if (cur == activity) {
                        startedUiActivityRef = new WeakReference<>(null);
                    }
                }

                @Override
                public void onActivitySaveInstanceState(@NonNull Activity activity, @NonNull Bundle outState) {
                }

                @Override
                public void onActivityDestroyed(@NonNull Activity activity) {
                    if (resumedUiActivityRef.get() == activity) {
                        resumedUiActivityRef = new WeakReference<>(null);
                    }
                    if (startedUiActivityRef.get() == activity) {
                        startedUiActivityRef = new WeakReference<>(null);
                    }
                }
            });
        }
        ensureStartupCleanup(application.getApplicationContext());
        startSilentPreCheckIfNeeded(application.getApplicationContext());
    }

    public static void invalidateCachedCheck(@NonNull Context context) {
        cachedReport = null;
        lastSilentCheckElapsedMs = 0L;
        dismissedSessionVersion = "";
        startSilentPreCheckIfNeeded(context.getApplicationContext());
    }

    static void resetStateForTest() {
        MAIN_HANDLER.removeCallbacks(SETTLED_PROMPT_TASK);
        CHECK_IN_FLIGHT.set(false);
        DOWNLOAD_IN_FLIGHT.set(false);
        resumedUiActivityRef = new WeakReference<>(null);
        startedUiActivityRef = new WeakReference<>(null);
        activePromptDialogRef = new WeakReference<>(null);
        cachedReport = null;
        cachedPreviewChannel = false;
        lastSilentCheckElapsedMs = 0L;
        dismissedSessionVersion = "";
        pendingPostStreamInstallUri = null;
        pendingPostStreamVersion = "";
    }

    static void noteResumedActivityForTest(@Nullable Activity activity) {
        resumedUiActivityRef = new WeakReference<>(activity);
        startedUiActivityRef = new WeakReference<>(activity);
    }

    @Nullable
    static Uri peekPendingInstallUriForTest() {
        return pendingPostStreamInstallUri;
    }

    private static boolean isInstallHostCandidate(@Nullable Activity activity) {
        return activity != null
                && !(activity instanceof Game)
                && !(activity instanceof OpenApkActivity)
                && !activity.isFinishing()
                && !activity.isDestroyed();
    }

    @Nullable
    private static Activity findForegroundInstallHostActivity(@Nullable Activity fallback) {
        Activity resumed = resumedUiActivityRef.get();
        if (isInstallHostCandidate(resumed)) {
            return resumed;
        }
        Activity started = startedUiActivityRef.get();
        if (isInstallHostCandidate(started)) {
            return started;
        }
        if (isInstallHostCandidate(fallback) && fallback.hasWindowFocus()) {
            return fallback;
        }
        return null;
    }

    static boolean consumePendingInstallIfReady(@Nullable Activity activity) {
        if (pendingPostStreamInstallUri == null || Game.getActiveSession() != null) {
            return false;
        }
        Activity host = isInstallHostCandidate(activity)
                ? activity
                : findForegroundInstallHostActivity(null);
        if (host == null) {
            return false;
        }
        final Uri readyUri = pendingPostStreamInstallUri;
        pendingPostStreamInstallUri = null;
        pendingPostStreamVersion = "";
        AppUpdateNotificationHelper.cancel(host.getApplicationContext());
        launchOpenApkFromActivity(host, readyUri);
        return true;
    }

    private static void ensureStartupCleanup(@NonNull Context appContext) {
        if (STARTUP_CLEANED.compareAndSet(false, true)) {
            new Thread(() -> AppUpdateStorageHelper.cleanupInstalledUpdatesOnStartup(appContext),
                    "VVRemote-UpdateCleanup").start();
        }
    }

    public static void cancelActiveBackgroundDownload(@NonNull Context context) {
        AtomicBoolean flag = ACTIVE_CANCEL_FLAG.getAndSet(null);
        if (flag != null) {
            flag.set(true);
        }
        HttpsURLConnection conn = ACTIVE_DOWNLOAD_CONN.getAndSet(null);
        if (conn != null) {
            new Thread(conn::disconnect, "VVRemote-CancelUpdate").start();
        }
        AppUpdateNotificationHelper.cancel(context.getApplicationContext());
    }

    private static boolean previews(SharedPreferences prefs) {
        return prefs.getBoolean(StreamPrefContract.KEY_UPDATE_PREVIEWS, false);
    }

    private static String displayVersion(Context ctx, AppUpdateChecker.ReleaseReport report) {
        String label = report.latestVersion + " (" + report.latestBuild + ")";
        return report.preview ? ctx.getString(R.string.update_preview_label, label) : label;
    }

    public static void maybeAutoCheckOnHome(@NonNull final Activity activity) {
        if (!isInstallHostCandidate(activity)) {
            return;
        }
        resumedUiActivityRef = new WeakReference<>(activity);
        startedUiActivityRef = new WeakReference<>(activity);
        if (consumePendingInstallIfReady(activity)) {
            return;
        }
        Context appContext = activity.getApplicationContext();
        ensureStartupCleanup(appContext);
        startSilentPreCheckIfNeeded(appContext);
        scheduleOpportunePromptEvaluation();
    }

    private static void scheduleOpportunePromptEvaluation() {
        MAIN_HANDLER.removeCallbacks(SETTLED_PROMPT_TASK);
        MAIN_HANDLER.postDelayed(SETTLED_PROMPT_TASK, PROMPT_SETTLE_DELAY_MS);
    }

    private static void startSilentPreCheckIfNeeded(@NonNull final Context appContext) {
        if (Game.getActiveSession() != null || DOWNLOAD_IN_FLIGHT.get() || pendingPostStreamInstallUri != null) {
            return;
        }
        final SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(appContext);
        if (!prefs.getBoolean(StreamPrefContract.KEY_AUTO_CHECK_UPDATES, true)) {
            return;
        }
        final boolean requestedPreviews = previews(prefs);
        long nowElapsed = SystemClock.elapsedRealtime();
        if (cachedReport != null
                && cachedPreviewChannel == requestedPreviews
                && lastSilentCheckElapsedMs > 0L
                && nowElapsed - lastSilentCheckElapsedMs < AUTO_RECHECK_DEBOUNCE_MS) {
            return;
        }
        if (!CHECK_IN_FLIGHT.compareAndSet(false, true)) {
            return;
        }
        new Thread(() -> {
            try {
                AppUpdateChecker.ReleaseReport report =
                        AppUpdateChecker.fetchLatestReleaseBlocking(requestedPreviews);
                if (requestedPreviews != previews(prefs)) {
                    return;
                }
                cachedReport = report;
                cachedPreviewChannel = requestedPreviews;
                lastSilentCheckElapsedMs = SystemClock.elapsedRealtime();
                prefs.edit()
                        .putLong(StreamPrefContract.KEY_LAST_UPDATE_CHECK_MS, System.currentTimeMillis())
                        .apply();
                if (report.hasUpdate) {
                    MAIN_HANDLER.post(AppUpdatePromptHelper::presentCachedUpdateIfOpportune);
                }
            } catch (Exception ignoredErr) {
                // Silent background pre-check never disturbs the user on transient network failure.
            } finally {
                CHECK_IN_FLIGHT.set(false);
            }
        }, "VVRemote-AutoUpdateCheck").start();
    }

    private static void presentCachedUpdateIfOpportune() {
        Activity activity = resumedUiActivityRef.get();
        if (consumePendingInstallIfReady(activity)) {
            return;
        }
        if (!(activity instanceof PcView)
                || !isInstallHostCandidate(activity)
                || !activity.hasWindowFocus()
                || Game.getActiveSession() != null
                || PcViewPairingAndActionsHelper.hasActivePinPairing()
                || DOWNLOAD_IN_FLIGHT.get()) {
            return;
        }
        AlertDialog existing = activePromptDialogRef.get();
        if (existing != null && existing.isShowing()) {
            return;
        }
        final SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(activity);
        if (!prefs.getBoolean(StreamPrefContract.KEY_AUTO_CHECK_UPDATES, true)) {
            return;
        }
        final AppUpdateChecker.ReleaseReport report = cachedReport;
        if (report == null || !report.hasUpdate || cachedPreviewChannel != previews(prefs)) {
            return;
        }
        String buildStr = Integer.toString(report.latestBuild);
        String ignored = prefs.getString(StreamPrefContract.KEY_IGNORED_UPDATE_VERSION, "");
        if (buildStr.equals(ignored) || buildStr.equals(dismissedSessionVersion)) {
            return;
        }
        showUpdateAvailableDialog(activity, prefs, report);
    }

    public static void checkManually(@NonNull final Activity activity) {
        if (activity.isFinishing() || activity.isDestroyed()) {
            return;
        }
        if (consumePendingInstallIfReady(activity)) {
            return;
        }
        if (DOWNLOAD_IN_FLIGHT.get()) {
            VibeDialogs.builder(activity)
                    .setTitle(R.string.update_downloading_title)
                    .setMessage(activity.getString(R.string.update_downloading_progress,
                            activeDownloadAsset, activeDownloadPercent))
                    .setPositiveButton(android.R.string.ok, null)
                    .setNegativeButton(android.R.string.cancel,
                            (d, w) -> cancelActiveBackgroundDownload(activity))
                    .show();
            return;
        }
        if (!CHECK_IN_FLIGHT.compareAndSet(false, true)) {
            return;
        }
        final SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(activity);
        final VibeProgressDialog progress = VibeProgressDialog.show(
                activity,
                activity.getString(R.string.update_check_now),
                activity.getString(R.string.update_checking),
                false
        );
        new Thread(() -> {
            try {
                boolean requestedPreviews = previews(prefs);
                AppUpdateChecker.ReleaseReport report =
                        AppUpdateChecker.fetchLatestReleaseBlocking(requestedPreviews);
                cachedReport = report;
                cachedPreviewChannel = requestedPreviews;
                lastSilentCheckElapsedMs = SystemClock.elapsedRealtime();
                prefs.edit()
                        .putLong(StreamPrefContract.KEY_LAST_UPDATE_CHECK_MS, System.currentTimeMillis())
                        .apply();
                activity.runOnUiThread(() -> {
                    progress.dismiss();
                    if (activity.isFinishing() || activity.isDestroyed()) return;
                    if (requestedPreviews != previews(prefs)) return;
                    if (report.hasUpdate) {
                        dismissedSessionVersion = "";
                        showUpdateAvailableDialog(activity, prefs, report);
                    } else {
                        Toast.makeText(
                                activity,
                                activity.getString(R.string.update_up_to_date,
                                        report.currentVersion + " (" + com.limelight.BuildConfig.VERSION_CODE + ")"),
                                Toast.LENGTH_SHORT
                        ).show();
                    }
                });
            } catch (Exception err) {
                activity.runOnUiThread(() -> {
                    progress.dismiss();
                    if (!activity.isFinishing() && !activity.isDestroyed()) {
                        Toast.makeText(activity, R.string.update_offline_error, Toast.LENGTH_LONG).show();
                    }
                });
            } finally {
                CHECK_IN_FLIGHT.set(false);
            }
        }, "VVRemote-ManualUpdateCheck").start();
    }

    private static void showUpdateAvailableDialog(
            @NonNull final Activity activity,
            @NonNull final SharedPreferences prefs,
            @NonNull final AppUpdateChecker.ReleaseReport report
    ) {
        AlertDialog prev = activePromptDialogRef.get();
        if (prev != null && prev.isShowing()) {
            prev.dismiss();
        }
        String message = report.releaseNotes.isEmpty()
                ? ("v" + report.currentVersion + " → v" + report.latestVersion)
                : report.releaseNotes;
        if (message.length() > 1200) {
            message = message.substring(0, 1200) + "…";
        }
        AlertDialog.Builder builder = VibeDialogs.builder(activity)
                .setTitle(activity.getString(R.string.update_available_title, displayVersion(activity, report)))
                .setMessage(message)
                .setOnCancelListener(d -> dismissedSessionVersion = Integer.toString(report.latestBuild))
                .setNegativeButton(R.string.update_ignore_version, (d, w) -> {
                    dismissedSessionVersion = Integer.toString(report.latestBuild);
                    prefs.edit()
                            .putString(StreamPrefContract.KEY_IGNORED_UPDATE_VERSION,
                                    Integer.toString(report.latestBuild))
                            .apply();
                });

        if (report.canInAppInstall) {
            builder.setPositiveButton(R.string.update_download_install,
                    (d, w) -> startVerifiedApkDownload(activity, report));
            builder.setNeutralButton(R.string.update_open_github,
                    (d, w) -> HelpLauncher.launchUrl(activity, report.releaseUrl));
        } else {
            builder.setPositiveButton(R.string.update_open_github,
                    (d, w) -> HelpLauncher.launchUrl(activity, report.releaseUrl));
        }
        AlertDialog shown = builder.show();
        activePromptDialogRef = new WeakReference<>(shown);
    }

    static void launchOpenApkFromActivity(@NonNull Activity activity, @NonNull Uri apkUri) {
        Intent install = new Intent(activity, OpenApkActivity.class)
                .setData(apkUri)
                .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
        install.setClipData(ClipData.newRawUri("apk", apkUri));
        activity.startActivity(install);
    }

    static boolean deliverVerifiedApkOnMainThread(
            @NonNull Context appContext,
            @Nullable Activity originActivity,
            @NonNull Uri apkUri,
            @NonNull String latestVersion
    ) {
        // Never interrupt an active remote desktop session; notify and queue until exit.
        if (Game.getActiveSession() != null) {
            pendingPostStreamInstallUri = apkUri;
            pendingPostStreamVersion = latestVersion;
            AppUpdateNotificationHelper.showReadyToInstall(appContext, latestVersion, apkUri);
            return false;
        }
        Activity host = findForegroundInstallHostActivity(originActivity);
        if (host != null) {
            pendingPostStreamInstallUri = null;
            pendingPostStreamVersion = "";
            AppUpdateNotificationHelper.cancel(appContext);
            launchOpenApkFromActivity(host, apkUri);
            return true;
        }
        pendingPostStreamInstallUri = apkUri;
        pendingPostStreamVersion = latestVersion;
        AppUpdateNotificationHelper.showReadyToInstall(appContext, latestVersion, apkUri);
        return false;
    }

    private static void startVerifiedApkDownload(
            @NonNull final Activity activity,
            @NonNull final AppUpdateChecker.ReleaseReport report
    ) {
        if (!DOWNLOAD_IN_FLIGHT.compareAndSet(false, true)) {
            Toast.makeText(activity, R.string.update_bg_started, Toast.LENGTH_SHORT).show();
            return;
        }
        final Context appContext = activity.getApplicationContext();
        final AtomicBoolean cancelled = new AtomicBoolean(false);
        ACTIVE_CANCEL_FLAG.set(cancelled);
        activeDownloadAsset = report.assetName;
        activeDownloadPercent = 0;
        dismissedSessionVersion = Integer.toString(report.latestBuild);

        Toast.makeText(appContext, R.string.update_bg_started, Toast.LENGTH_SHORT).show();
        AppUpdateNotificationHelper.showProgress(appContext, report.assetName, 0);

        new Thread(() -> {
            try {
                File verifiedApk = AppUpdateChecker.downloadAndVerifyApkBlocking(
                        appContext,
                        report,
                        cancelled,
                        ACTIVE_DOWNLOAD_CONN,
                        pct -> {
                            activeDownloadPercent = pct;
                            AppUpdateNotificationHelper.showProgress(appContext, report.assetName, pct);
                        }
                );
                if (cancelled.get()) {
                    throw new AppUpdateChecker.DownloadCancelledException();
                }
                AppUpdateChecker.ApkCompatibility compat =
                        AppUpdateStorageHelper.inspectVerifiedApk(appContext, verifiedApk, report.latestBuild);
                if (compat == AppUpdateChecker.ApkCompatibility.CORRUPT_ARCHIVE) {
                    //noinspection ResultOfMethodCallIgnored
                    verifiedApk.delete();
                    AppUpdateNotificationHelper.cancel(appContext);
                    MAIN_HANDLER.post(() ->
                            Toast.makeText(appContext, R.string.update_apk_corrupt, Toast.LENGTH_LONG).show());
                    return;
                }
                if (compat == AppUpdateChecker.ApkCompatibility.SIGNATURE_OR_DOWNGRADE_CONFLICT) {
                    AppUpdateNotificationHelper.cancel(appContext);
                    MAIN_HANDLER.post(() -> {
                        Activity host = findForegroundInstallHostActivity(activity);
                        if (host != null && host.hasWindowFocus()) {
                            VibeDialogs.builder(host)
                                    .setTitle(host.getString(R.string.update_available_title, displayVersion(host, report)))
                                    .setMessage(R.string.update_signature_conflict)
                                    .setNegativeButton(android.R.string.cancel, null)
                                    .setPositiveButton(R.string.update_open_github,
                                            (d, w) -> HelpLauncher.launchUrl(host, report.releaseUrl))
                                    .show();
                        } else {
                            Toast.makeText(appContext, R.string.update_signature_conflict, Toast.LENGTH_LONG).show();
                        }
                    });
                    return;
                }
                final Uri apkUri = AppUpdateChecker.buildInstallerContentUri(appContext, verifiedApk);
                MAIN_HANDLER.post(() -> {
                    if (cancelled.get()) return;
                    deliverVerifiedApkOnMainThread(appContext, activity, apkUri, report.latestVersion);
                });
            } catch (AppUpdateChecker.DownloadCancelledException cancelErr) {
                AppUpdateNotificationHelper.cancel(appContext);
                MAIN_HANDLER.post(() ->
                        Toast.makeText(appContext, R.string.update_cancelled, Toast.LENGTH_SHORT).show());
            } catch (SecurityException secErr) {
                AppUpdateNotificationHelper.cancel(appContext);
                MAIN_HANDLER.post(() ->
                        Toast.makeText(appContext, R.string.update_verify_error, Toast.LENGTH_LONG).show());
            } catch (Exception ioErr) {
                AppUpdateNotificationHelper.cancel(appContext);
                MAIN_HANDLER.post(() ->
                        Toast.makeText(appContext, R.string.update_download_error, Toast.LENGTH_LONG).show());
            } finally {
                ACTIVE_CANCEL_FLAG.compareAndSet(cancelled, null);
                ACTIVE_DOWNLOAD_CONN.set(null);
                DOWNLOAD_IN_FLIGHT.set(false);
            }
        }, "VVRemote-ApkUpdater").start();
    }
}

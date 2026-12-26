package com.limelight.update;

import android.app.Activity;
import android.content.ClipData;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.net.Uri;
import android.os.Handler;
import android.os.Looper;
import android.widget.Toast;

import androidx.annotation.NonNull;
import androidx.appcompat.app.AlertDialog;
import androidx.preference.PreferenceManager;

import com.limelight.Game;
import com.limelight.R;
import com.limelight.preferences.StreamPrefContract;
import com.limelight.utils.HelpLauncher;
import com.limelight.utils.VibeDialogs;
import com.limelight.utils.VibeProgressDialog;
import com.limelight.vibe.files.OpenApkActivity;

import java.io.File;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicReference;

import javax.net.ssl.HttpsURLConnection;

/**
 * UI coordinator for silent background update checks on {@link com.limelight.PcView} startup
 * and manual update checks from Settings, with SHA-256 verification before launching
 * {@link OpenApkActivity}.
 */
public final class AppUpdatePromptHelper {

    private static final long AUTO_CHECK_COOLDOWN_MS = 6L * 60L * 60L * 1000L;
    private static final AtomicBoolean CHECK_IN_FLIGHT = new AtomicBoolean(false);
    private static final AtomicBoolean DOWNLOAD_IN_FLIGHT = new AtomicBoolean(false);
    private static final AtomicBoolean STARTUP_CLEANED = new AtomicBoolean(false);
    private static final AtomicReference<AtomicBoolean> ACTIVE_CANCEL_FLAG = new AtomicReference<>();
    private static final AtomicReference<HttpsURLConnection> ACTIVE_DOWNLOAD_CONN = new AtomicReference<>();
    private static volatile int activeDownloadPercent = 0;
    private static volatile String activeDownloadAsset = "";
    private static volatile String dismissedSessionVersion = "";
    private static volatile Uri pendingPostStreamInstallUri = null;
    private static volatile String pendingPostStreamVersion = "";

    private AppUpdatePromptHelper() {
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
        if (activity instanceof Game || activity.isFinishing() || activity.isDestroyed()) {
            return;
        }
        if (pendingPostStreamInstallUri != null && activity.hasWindowFocus()) {
            final Uri readyUri = pendingPostStreamInstallUri;
            pendingPostStreamInstallUri = null;
            pendingPostStreamVersion = "";
            AppUpdateNotificationHelper.cancel(activity);
            launchOpenApkFromActivity(activity, readyUri);
            return;
        }
        final Context appContext = activity.getApplicationContext();
        if (STARTUP_CLEANED.compareAndSet(false, true)) {
            new Thread(() -> AppUpdateStorageHelper.cleanupInstalledUpdatesOnStartup(appContext),
                    "VVRemote-UpdateCleanup").start();
        }
        final SharedPreferences prefs = PreferenceManager.getDefaultSharedPreferences(activity);
        if (!prefs.getBoolean(StreamPrefContract.KEY_AUTO_CHECK_UPDATES, true)) {
            return;
        }
        long lastCheck = prefs.getLong(StreamPrefContract.KEY_LAST_UPDATE_CHECK_MS, 0L);
        long now = System.currentTimeMillis();
        if (lastCheck > 0L && now - lastCheck < AUTO_CHECK_COOLDOWN_MS) {
            return;
        }
        new Handler(Looper.getMainLooper()).postDelayed(() -> {
            if (activity.isFinishing() || activity.isDestroyed() || !activity.hasWindowFocus()) {
                return;
            }
            long latestLastCheck = prefs.getLong(StreamPrefContract.KEY_LAST_UPDATE_CHECK_MS, 0L);
            if (latestLastCheck > 0L && System.currentTimeMillis() - latestLastCheck < AUTO_CHECK_COOLDOWN_MS) {
                return;
            }
            if (!CHECK_IN_FLIGHT.compareAndSet(false, true)) {
                return;
            }
            new Thread(() -> {
                try {
                    boolean requestedPreviews = previews(prefs);
                    AppUpdateChecker.ReleaseReport report = AppUpdateChecker.fetchLatestReleaseBlocking(requestedPreviews);
                    if (requestedPreviews != previews(prefs)) return;
                    if (!report.hasUpdate) {
                        prefs.edit()
                                .putLong(StreamPrefContract.KEY_LAST_UPDATE_CHECK_MS, System.currentTimeMillis())
                                .apply();
                        return;
                    }
                    String ignored = prefs.getString(StreamPrefContract.KEY_IGNORED_UPDATE_VERSION, "");
                    if (Integer.toString(report.latestBuild).equals(ignored)
                            || Integer.toString(report.latestBuild).equals(dismissedSessionVersion)) {
                        prefs.edit()
                                .putLong(StreamPrefContract.KEY_LAST_UPDATE_CHECK_MS, System.currentTimeMillis())
                                .apply();
                        return;
                    }
                    activity.runOnUiThread(() -> {
                        if (requestedPreviews == previews(prefs) && !activity.isFinishing() && !activity.isDestroyed() && activity.hasWindowFocus()) {
                            // Only stamp the 6h cooldown once the update prompt is actually shown!
                            prefs.edit()
                                    .putLong(StreamPrefContract.KEY_LAST_UPDATE_CHECK_MS, System.currentTimeMillis())
                                    .apply();
                            showUpdateAvailableDialog(activity, prefs, report);
                        }
                    });
                } catch (Exception ignoredErr) {
                    // Silent background check never disturbs the user on transient network failure.
                } finally {
                    CHECK_IN_FLIGHT.set(false);
                }
            }, "VVRemote-AutoUpdateCheck").start();
        }, 1800L);
    }

    public static void checkManually(@NonNull final Activity activity) {
        if (activity.isFinishing() || activity.isDestroyed()) {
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
                AppUpdateChecker.ReleaseReport report = AppUpdateChecker.fetchLatestReleaseBlocking(requestedPreviews);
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
                                activity.getString(R.string.update_up_to_date, report.currentVersion + " (" + com.limelight.BuildConfig.VERSION_CODE + ")"),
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
                            .putString(StreamPrefContract.KEY_IGNORED_UPDATE_VERSION, Integer.toString(report.latestBuild))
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
        builder.show();
    }

    private static void launchOpenApkFromActivity(@NonNull Activity activity, @NonNull Uri apkUri) {
        Intent install = new Intent(activity, OpenApkActivity.class)
                .setData(apkUri)
                .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
        install.setClipData(ClipData.newRawUri("apk", apkUri));
        activity.startActivity(install);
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
                    new Handler(Looper.getMainLooper()).post(() ->
                            Toast.makeText(appContext, R.string.update_apk_corrupt, Toast.LENGTH_LONG).show());
                    return;
                }
                if (compat == AppUpdateChecker.ApkCompatibility.SIGNATURE_OR_DOWNGRADE_CONFLICT) {
                    AppUpdateNotificationHelper.cancel(appContext);
                    new Handler(Looper.getMainLooper()).post(() -> {
                        if (!activity.isFinishing() && !activity.isDestroyed() && activity.hasWindowFocus()) {
                            VibeDialogs.builder(activity)
                                    .setTitle(activity.getString(R.string.update_available_title, displayVersion(activity, report)))
                                    .setMessage(R.string.update_signature_conflict)
                                    .setNegativeButton(android.R.string.cancel, null)
                                    .setPositiveButton(R.string.update_open_github,
                                            (d, w) -> HelpLauncher.launchUrl(activity, report.releaseUrl))
                                    .show();
                        } else {
                            Toast.makeText(appContext, R.string.update_signature_conflict, Toast.LENGTH_LONG).show();
                        }
                    });
                    return;
                }
                final Uri apkUri = AppUpdateChecker.buildInstallerContentUri(appContext, verifiedApk);
                new Handler(Looper.getMainLooper()).post(() -> {
                    if (cancelled.get()) return;
                    // Never interrupt an active remote desktop session; notify and queue until exit.
                    if (Game.getActiveSession() != null) {
                        pendingPostStreamInstallUri = apkUri;
                        pendingPostStreamVersion = report.latestVersion;
                        AppUpdateNotificationHelper.showReadyToInstall(appContext, report.latestVersion, apkUri);
                        return;
                    }
                    if (!activity.isFinishing() && !activity.isDestroyed() && activity.hasWindowFocus()) {
                        AppUpdateNotificationHelper.cancel(appContext);
                        launchOpenApkFromActivity(activity, apkUri);
                    } else {
                        pendingPostStreamInstallUri = apkUri;
                        pendingPostStreamVersion = report.latestVersion;
                        AppUpdateNotificationHelper.showReadyToInstall(appContext, report.latestVersion, apkUri);
                    }
                });
            } catch (AppUpdateChecker.DownloadCancelledException cancelErr) {
                AppUpdateNotificationHelper.cancel(appContext);
                new Handler(Looper.getMainLooper()).post(() ->
                        Toast.makeText(appContext, R.string.update_cancelled, Toast.LENGTH_SHORT).show());
            } catch (SecurityException secErr) {
                AppUpdateNotificationHelper.cancel(appContext);
                new Handler(Looper.getMainLooper()).post(() ->
                        Toast.makeText(appContext, R.string.update_verify_error, Toast.LENGTH_LONG).show());
            } catch (Exception ioErr) {
                AppUpdateNotificationHelper.cancel(appContext);
                new Handler(Looper.getMainLooper()).post(() ->
                        Toast.makeText(appContext, R.string.update_download_error, Toast.LENGTH_LONG).show());
            } finally {
                ACTIVE_CANCEL_FLAG.compareAndSet(cancelled, null);
                ACTIVE_DOWNLOAD_CONN.set(null);
                DOWNLOAD_IN_FLIGHT.set(false);
            }
        }, "VVRemote-ApkUpdater").start();
    }
}

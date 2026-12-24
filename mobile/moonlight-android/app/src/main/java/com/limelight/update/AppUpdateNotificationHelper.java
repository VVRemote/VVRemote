package com.limelight.update;

import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.ClipData;
import android.content.Context;
import android.content.Intent;
import android.net.Uri;
import android.os.Build;

import androidx.annotation.NonNull;
import androidx.core.app.NotificationCompat;
import androidx.core.app.NotificationManagerCompat;

import com.limelight.R;
import com.limelight.vibe.files.OpenApkActivity;

/** Posts non-intrusive background download progress and ready-to-install notifications. */
final class AppUpdateNotificationHelper {
    static final String CHANNEL_PROGRESS = "vv_app_update_progress";
    static final String CHANNEL_READY = "vv_app_update_ready";
    static final int NOTIF_ID = 47991;

    private AppUpdateNotificationHelper() {
    }

    static void showProgress(@NonNull Context context, @NonNull String assetName, int percent) {
        NotificationManager nm = (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
        if (nm == null || !NotificationManagerCompat.from(context).areNotificationsEnabled()) return;
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                nm.createNotificationChannel(new NotificationChannel(
                        CHANNEL_PROGRESS,
                        context.getString(R.string.update_downloading_title),
                        NotificationManager.IMPORTANCE_LOW
                ));
            }
            int piFlags = PendingIntent.FLAG_UPDATE_CURRENT;
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) piFlags |= PendingIntent.FLAG_IMMUTABLE;
            Intent cancelIntent = new Intent(context, AppUpdateCancelReceiver.class)
                    .setAction(AppUpdateCancelReceiver.ACTION_CANCEL_UPDATE);
            PendingIntent cancelPi = PendingIntent.getBroadcast(context, NOTIF_ID, cancelIntent, piFlags);

            boolean verifying = percent >= 100;
            String text = verifying
                    ? context.getString(R.string.update_verifying)
                    : context.getString(R.string.update_downloading_progress, assetName, Math.max(0, percent));

            NotificationCompat.Builder b = new NotificationCompat.Builder(context, CHANNEL_PROGRESS)
                    .setSmallIcon(R.drawable.ic_vv_mark)
                    .setContentTitle(context.getString(R.string.update_downloading_title))
                    .setContentText(text)
                    .setOngoing(true)
                    .setOnlyAlertOnce(true)
                    .setProgress(100, Math.min(100, Math.max(0, percent)), verifying)
                    .addAction(0, context.getString(android.R.string.cancel), cancelPi);
            nm.notify(NOTIF_ID, b.build());
        } catch (SecurityException ignored) {
        }
    }

    static void showReadyToInstall(
            @NonNull Context context,
            @NonNull String latestVersion,
            @NonNull Uri apkUri
    ) {
        NotificationManager nm = (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
        if (nm == null || !NotificationManagerCompat.from(context).areNotificationsEnabled()) return;
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                nm.createNotificationChannel(new NotificationChannel(
                        CHANNEL_READY,
                        context.getString(R.string.update_download_install),
                        NotificationManager.IMPORTANCE_DEFAULT
                ));
            }
            Intent install = new Intent(context, OpenApkActivity.class)
                    .setData(apkUri)
                    .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_ACTIVITY_NEW_TASK);
            install.setClipData(ClipData.newRawUri("apk", apkUri));
            int piFlags = PendingIntent.FLAG_UPDATE_CURRENT;
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) piFlags |= PendingIntent.FLAG_IMMUTABLE;
            PendingIntent pi = PendingIntent.getActivity(context, NOTIF_ID + 1, install, piFlags);

            NotificationCompat.Builder b = new NotificationCompat.Builder(context, CHANNEL_READY)
                    .setSmallIcon(R.drawable.ic_vv_mark)
                    .setContentTitle(context.getString(R.string.update_available_title, latestVersion))
                    .setContentText(context.getString(R.string.update_ready_tap_install, latestVersion))
                    .setContentIntent(pi)
                    .setAutoCancel(true);
            nm.notify(NOTIF_ID, b.build());
        } catch (SecurityException ignored) {
        }
    }

    static void cancel(@NonNull Context context) {
        NotificationManager nm = (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
        if (nm != null) {
            nm.cancel(NOTIF_ID);
        }
    }
}

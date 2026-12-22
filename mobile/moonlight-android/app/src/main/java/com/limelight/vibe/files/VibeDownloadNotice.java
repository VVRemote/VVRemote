package com.limelight.vibe.files;

import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.os.Build;
import android.widget.Toast;
import androidx.core.app.NotificationCompat;
import androidx.core.app.NotificationManagerCompat;
import com.limelight.R;

/** Only published downloads get a completion notification, once per task. */
final class VibeDownloadNotice {
    static final String CHANNEL = "vibe_file_downloads";
    private VibeDownloadNotice() {}

    static void show(Context context, VibeFileTransferTask task) {
        String caption = context.getString(R.string.file_download_finished, task.title);
        NotificationManager manager = (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
        try {
            if (manager != null && NotificationManagerCompat.from(context).areNotificationsEnabled()) {
                if (Build.VERSION.SDK_INT >= 26) {
                    manager.createNotificationChannel(new NotificationChannel(CHANNEL,
                            context.getText(R.string.vsp_ft_title), NotificationManager.IMPORTANCE_DEFAULT));
                    if (manager.getNotificationChannel(CHANNEL).getImportance() == NotificationManager.IMPORTANCE_NONE) {
                        Toast.makeText(context, caption, Toast.LENGTH_SHORT).show();
                        return;
                    }
                }
                int flags = PendingIntent.FLAG_UPDATE_CURRENT;
                if (Build.VERSION.SDK_INT >= 23) flags |= PendingIntent.FLAG_IMMUTABLE;
                Intent open = new Intent(context, VibeFileTransferActivity.class)
                        .putExtra(VibeFileTransferActivity.EXTRA_PC_UUID, task.pcUuid)
                        .putExtra(VibeFileTransferActivity.EXTRA_OPEN_TRANSFERS_TAB, true);
                int id = (int) task.taskId;
                PendingIntent view = PendingIntent.getActivity(context, id, open, flags);
                NotificationCompat.Builder notice = new NotificationCompat.Builder(context, CHANNEL)
                        .setSmallIcon(R.drawable.ic_vibe_file)
                        .setContentTitle(caption)
                        .setContentText(context.getText(R.string.file_view_transfers))
                        .setContentIntent(view)
                        .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
                        .setAutoCancel(true);
                Intent file = VibeFileStorageHelper.completedFileIntent(context, task);
                if (file != null && (file.getComponent() != null || file.resolveActivity(context.getPackageManager()) != null)) {
                    notice.addAction(R.drawable.ic_vibe_file, context.getText(R.string.file_open_download),
                            PendingIntent.getActivity(context, id, file, flags));
                }
                manager.notify(CHANNEL, id, notice.build());
                return;
            }
        } catch (SecurityException denied) {
            // A user may revoke notification access while a transfer is running.
        }
        Toast.makeText(context, caption, Toast.LENGTH_SHORT).show();
    }
}

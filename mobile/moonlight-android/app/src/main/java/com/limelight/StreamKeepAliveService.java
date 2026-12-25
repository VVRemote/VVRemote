package com.limelight;

import android.Manifest;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.content.pm.ServiceInfo;
import android.os.Build;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.os.PowerManager;

import com.limelight.diagnostics.LogSubsystem;

import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicReference;

public class StreamKeepAliveService extends Service {
    public static final String ACTION_START_OR_UPDATE = "com.limelight.action.KEEPALIVE_START";
    public static final String ACTION_TOGGLE_MUTE = "com.limelight.action.KEEPALIVE_TOGGLE_MUTE";
    public static final String ACTION_DISCONNECT = "com.limelight.action.KEEPALIVE_DISCONNECT";

    private static final String EXTRA_STREAM_TITLE = "stream_title";
    private static final String EXTRA_STREAM_MUTED = "stream_muted";

    private static final String CHANNEL_ID = "stream_keep_alive";
    private static final int NOTIFICATION_ID = 47989;
    private static final long WAKELOCK_TIMEOUT_MS = 12L * 60L * 60L * 1000L;

    private static final AtomicBoolean sForegroundActive = new AtomicBoolean(false);
    private static final AtomicBoolean sDesiredRunning = new AtomicBoolean(false);
    private static final AtomicBoolean sLoggedNotifPermDenied = new AtomicBoolean(false);
    private static final AtomicReference<StreamKeepAliveService> sActiveInstance = new AtomicReference<>(null);

    private PowerManager.WakeLock wakeLock;
    // Only accessed on the service's main looper, after foreground promotion.
    private int deliveredStartId;
    private String currentTitle;
    private boolean currentMuted = false;

    public static boolean isForegroundActive() {
        return sForegroundActive.get();
    }

    public static boolean startOrUpdate(Context context, String streamTitle, boolean muted) {
        if (context == null) {
            return false;
        }
        Context appCtx = context.getApplicationContext();
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            if (appCtx.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS)
                    != PackageManager.PERMISSION_GRANTED) {
                if (sLoggedNotifPermDenied.compareAndSet(false, true)) {
                    LimeLog.info(LogSubsystem.KEEPALIVE, "FGS_NOTIF_PERM_DENIED",
                            "Foreground keep-alive running without POST_NOTIFICATIONS permission");
                }
            } else {
                sLoggedNotifPermDenied.set(false);
            }
        }

        Intent intent = new Intent(appCtx, StreamKeepAliveService.class);
        intent.setAction(ACTION_START_OR_UPDATE);
        intent.putExtra(EXTRA_STREAM_TITLE, streamTitle);
        intent.putExtra(EXTRA_STREAM_MUTED, muted);
        sDesiredRunning.set(true);
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                appCtx.startForegroundService(intent);
            } else {
                appCtx.startService(intent);
            }
            return true;
        } catch (Throwable t) {
            if (!sForegroundActive.get()) {
                sDesiredRunning.set(false);
            }
            LimeLog.warn(LogSubsystem.KEEPALIVE, "FGS_START_BLOCKED",
                    "StreamKeepAliveService start blocked or deferred by OS", t);
            return false;
        }
    }

    public static void stop(Context context) {
        Game active = Game.getActiveSession();
        if (context instanceof Game && active != null && context != active && Game.hasLiveStreamSession()) {
            return;
        }
        sDesiredRunning.set(false);
        // A failed connection can arrive before Android even creates the
        // service. Let onStartCommand fulfil startForegroundService first.
        StreamKeepAliveService service = sActiveInstance.get();
        if (service == null) return;
        new Handler(Looper.getMainLooper()).post(() -> {
            if (sActiveInstance.get() == service && !sDesiredRunning.get() && service.deliveredStartId != 0) {
                service.finishStart(service.deliveredStartId);
            }
        });
    }

    private void finishStart(int startId) {
        // A new start can already be queued for this instance.
        if (stopSelfResult(startId)) {
            deliveredStartId = 0;
            stopForegroundCompat();
        }
    }

    @Override
    public void onCreate() {
        super.onCreate();
        currentTitle = getString(R.string.app_label);
        sActiveInstance.set(this);
        ensureNotificationChannel();
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        sActiveInstance.set(this);
        String action = intent != null ? intent.getAction() : null;
        if (intent != null && !ACTION_DISCONNECT.equals(action) && !ACTION_TOGGLE_MUTE.equals(action)) {
            String title = intent.getStringExtra(EXTRA_STREAM_TITLE);
            if (title != null && !title.isEmpty()) {
                currentTitle = title;
            }
            currentMuted = intent.getBooleanExtra(EXTRA_STREAM_MUTED, currentMuted);
        }

        // Unconditionally satisfy startForeground() on Android 8.0+ BEFORE any early stopSelf() branch
        boolean fgPromoted = promoteToForeground(buildNotification(currentTitle, currentMuted));
        deliveredStartId = startId;

        if (ACTION_DISCONNECT.equals(action)) {
            sDesiredRunning.set(false);
            Game.disconnectFromNotification();
            finishStart(startId);
            return START_NOT_STICKY;
        }

        if (!fgPromoted || !sDesiredRunning.get() || !Game.hasLiveStreamSession()) {
            finishStart(startId);
            return START_NOT_STICKY;
        }

        if (wakeLock == null) acquireWakeLock();
        if (ACTION_TOGGLE_MUTE.equals(action)) {
            Boolean toggled = Game.toggleAudioMutedFromNotification();
            if (toggled == null) {
                finishStart(startId);
                return START_NOT_STICKY;
            }
            if (currentMuted != toggled) {
                currentMuted = toggled;
                promoteToForeground(buildNotification(currentTitle, currentMuted));
            }
        }
        return START_NOT_STICKY;
    }

    @Override
    public void onTaskRemoved(Intent rootIntent) {
        stop(this);
        Game.disconnectFromNotification();
        super.onTaskRemoved(rootIntent);
    }

    @Override
    public void onDestroy() {
        if (sActiveInstance.compareAndSet(this, null)) {
            sForegroundActive.set(false);
        }
        releaseWakeLock();
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    private boolean promoteToForeground(Notification notification) {
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                startForeground(NOTIFICATION_ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK);
            } else {
                startForeground(NOTIFICATION_ID, notification);
            }
            if (sActiveInstance.get() == this) {
                sForegroundActive.set(true);
            }
            return true;
        } catch (Throwable t) {
            if (sActiveInstance.get() == this) {
                sForegroundActive.set(false);
            }
            LimeLog.warn(LogSubsystem.KEEPALIVE, "FGS_PROMOTE_FAILED",
                    "StreamKeepAliveService foreground promotion failed", t);
            return false;
        }
    }

    private void ensureNotificationChannel() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            NotificationManager nm = (NotificationManager) getSystemService(Context.NOTIFICATION_SERVICE);
            if (nm != null) {
                NotificationChannel channel = new NotificationChannel(
                        CHANNEL_ID,
                        getString(R.string.stream_keepalive_channel_name),
                        NotificationManager.IMPORTANCE_LOW);
                channel.setShowBadge(false);
                channel.enableVibration(false);
                channel.setSound(null, null);
                nm.createNotificationChannel(channel);
            }
        }
    }

    private Notification buildNotification(String title, boolean muted) {
        int pendingFlags = PendingIntent.FLAG_UPDATE_CURRENT;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            pendingFlags |= PendingIntent.FLAG_IMMUTABLE;
        }

        Intent resumeIntent = new Intent(this, Game.class);
        resumeIntent.addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP | Intent.FLAG_ACTIVITY_REORDER_TO_FRONT);
        PendingIntent contentPendingIntent = PendingIntent.getActivity(this, 1, resumeIntent, pendingFlags);

        Intent muteIntent = new Intent(this, StreamKeepAliveService.class);
        muteIntent.setAction(ACTION_TOGGLE_MUTE);
        PendingIntent mutePendingIntent = PendingIntent.getService(this, 2, muteIntent, pendingFlags);

        Intent disconnectIntent = new Intent(this, StreamKeepAliveService.class);
        disconnectIntent.setAction(ACTION_DISCONNECT);
        PendingIntent disconnectPendingIntent = PendingIntent.getService(this, 3, disconnectIntent, pendingFlags);

        Notification.Builder builder = Build.VERSION.SDK_INT >= Build.VERSION_CODES.O
                ? new Notification.Builder(this, CHANNEL_ID)
                : new Notification.Builder(this);

        String subtitle = getString(muted
                ? R.string.stream_keepalive_status_muted
                : R.string.stream_keepalive_status_active);
        String muteActionText = getString(muted
                ? R.string.stream_keepalive_action_unmute
                : R.string.stream_keepalive_action_mute);

        builder.setSmallIcon(R.drawable.ic_play)
                .setContentTitle(title)
                .setContentText(subtitle)
                .setContentIntent(contentPendingIntent)
                .setOngoing(true)
                .setOnlyAlertOnce(true)
                .setShowWhen(false);

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.LOLLIPOP) {
            builder.setCategory(Notification.CATEGORY_SERVICE)
                    .setVisibility(Notification.VISIBILITY_PUBLIC);
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            builder.setForegroundServiceBehavior(Notification.FOREGROUND_SERVICE_IMMEDIATE);
        }

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            builder.addAction(new Notification.Action.Builder(null, muteActionText, mutePendingIntent).build());
            builder.addAction(new Notification.Action.Builder(
                    null, getString(R.string.stream_keepalive_action_disconnect), disconnectPendingIntent).build());
        } else {
            builder.addAction(0, muteActionText, mutePendingIntent);
            builder.addAction(0, getString(R.string.stream_keepalive_action_disconnect), disconnectPendingIntent);
        }

        return builder.build();
    }

    private void stopForegroundCompat() {
        if (sActiveInstance.get() == this) {
            sForegroundActive.set(false);
        }
        try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
                stopForeground(STOP_FOREGROUND_REMOVE);
            } else {
                stopForeground(true);
            }
        } catch (Throwable ignored) {
        }
    }

    private void acquireWakeLock() {
        try {
            PowerManager pm = (PowerManager) getSystemService(Context.POWER_SERVICE);
            if (pm != null) {
                wakeLock = pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "VVRemote:StreamKeepAlive");
                wakeLock.setReferenceCounted(false);
                wakeLock.acquire(WAKELOCK_TIMEOUT_MS);
            }
        } catch (Throwable t) {
            LimeLog.warn(LogSubsystem.KEEPALIVE, "FGS_WAKELOCK_SKIPPED",
                    "WakeLock acquire skipped", t);
        }
    }

    private void releaseWakeLock() {
        if (wakeLock != null) {
            try {
                if (wakeLock.isHeld()) {
                    wakeLock.release();
                }
            } catch (Throwable ignored) {
            }
            wakeLock = null;
        }
    }
}

package com.limelight.easytier;

import android.app.Activity;
import android.app.Application;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.ServiceInfo;
import android.net.ConnectivityManager;
import android.net.LinkProperties;
import android.net.Network;
import android.os.Build;
import android.os.Bundle;
import android.os.IBinder;
import android.util.Log;
import android.widget.Toast;

import com.limelight.R;

/** Keeps the process-wide EasyTier connector alive while the user enables the mesh. */
public final class MeshConnectionService extends Service {
    static final String CHANNEL = "mesh_connections";
    static final int NOTICE = 47993;
    static final String STOP = "com.limelight.mesh.STOP";
    private static boolean foreground;
    private static boolean starting;
    private ConnectivityManager.NetworkCallback networks;
    private java.util.concurrent.ScheduledFuture<?> recovery;

    public static void install(Application app) {
        Lifetime lifetime = new Lifetime(app);
        app.registerActivityLifecycleCallbacks(lifetime);
        app.getSharedPreferences(EasyTierConfig.PREFS_NAME, MODE_PRIVATE)
                .registerOnSharedPreferenceChangeListener(lifetime);
    }

    // Request foreground promotion only while an activity is visible. Android
    // handles sticky service recreation separately, including a null intent.
    static final class Lifetime implements Application.ActivityLifecycleCallbacks,
            SharedPreferences.OnSharedPreferenceChangeListener {
        private final Application app;
        private int visible;
        Lifetime(Application app) { this.app = app; }

        @Override public void onActivityStarted(Activity activity) {
            if (++visible == 1) update();
        }
        @Override public void onActivityStopped(Activity activity) {
            visible = Math.max(0, visible - 1);
        }
        @Override public void onSharedPreferenceChanged(SharedPreferences prefs, String key) {
            if (key == null || EasyTierConfig.KEY_ENABLED.equals(key) || EasyTierConfig.KEY_NETWORK_NAME.equals(key)) {
                EasyTierConfig.invalidateCache();
                update();
            }
        }
        private void update() {
            if (!EasyTierConfig.read(app).isReadyToStart()) {
                if (foreground) app.stopService(new Intent(app, MeshConnectionService.class));
                return;
            }
            if (visible == 0 || foreground || starting) return;
            starting = true;
            try {
                Intent intent = new Intent(app, MeshConnectionService.class);
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) app.startForegroundService(intent);
                else app.startService(intent);
            } catch (RuntimeException denied) {
                starting = false;
                reportBlocked(app, denied);
            }
        }
        @Override public void onActivityResumed(Activity activity) {}
        @Override public void onActivityPaused(Activity activity) {}
        @Override public void onActivityCreated(Activity activity, Bundle state) {}
        @Override public void onActivityDestroyed(Activity activity) {}
        @Override public void onActivitySaveInstanceState(Activity activity, Bundle state) {}
    }

    @Override public int onStartCommand(Intent intent, int flags, int startId) {
        starting = false;
        if (intent != null && STOP.equals(intent.getAction())) {
            getSharedPreferences(EasyTierConfig.PREFS_NAME, MODE_PRIVATE).edit()
                    .putBoolean(EasyTierConfig.KEY_ENABLED, false).apply();
            EasyTierConfig.invalidateCache();
            EasyTierController.getInstance(this).syncAsync(false);
        }
        if (!EasyTierConfig.read(this).isReadyToStart()) {
            stopForeground(true);
            stopSelfResult(startId);
            return START_NOT_STICKY;
        }
        if (!foreground) {
            try {
                Notification notification = makeNotification();
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                    startForeground(NOTICE, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE);
                } else {
                    startForeground(NOTICE, notification);
                }
                foreground = true;
            } catch (RuntimeException denied) {
                reportBlocked(this, denied);
                stopSelfResult(startId);
                return START_NOT_STICKY;
            }
            watchNetwork();
            recovery = EasyTierController.getInstance(this).watchIdleRoutes();
        }
        // EasyTier runs its own direct connector, UDP punch and relay recovery
        // tasks. Only the local routing table is sampled for stalled joins.
        EasyTierController.getInstance(this).syncAsync(false);
        return START_STICKY;
    }

    private Notification makeNotification() {
        Context localized = com.limelight.utils.UiHelper.localizedContext(this);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            NotificationChannel channel = new NotificationChannel(CHANNEL,
                    localized.getString(R.string.mesh_connection_channel), NotificationManager.IMPORTANCE_LOW);
            channel.setShowBadge(false);
            getSystemService(NotificationManager.class).createNotificationChannel(channel);
        }
        int flags = PendingIntent.FLAG_UPDATE_CURRENT | (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M
                ? PendingIntent.FLAG_IMMUTABLE : 0);
        Intent settings = new Intent(this, EasyTierSettingsActivity.class)
                .addFlags(Intent.FLAG_ACTIVITY_REORDER_TO_FRONT | Intent.FLAG_ACTIVITY_SINGLE_TOP);
        Intent stop = new Intent(this, MeshConnectionService.class).setAction(STOP);
        Notification.Builder b = Build.VERSION.SDK_INT >= Build.VERSION_CODES.O
                ? new Notification.Builder(this, CHANNEL) : new Notification.Builder(this);
        b.setSmallIcon(R.drawable.ic_vibe_mesh)
                .setContentTitle(localized.getString(R.string.mesh_connection_title))
                .setContentText(localized.getString(R.string.mesh_connection_body))
                .setContentIntent(PendingIntent.getActivity(this, NOTICE, settings, flags))
                .setCategory(Notification.CATEGORY_SERVICE).setVisibility(Notification.VISIBILITY_PRIVATE)
                .setPriority(Notification.PRIORITY_LOW).setLocalOnly(true)
                .setOnlyAlertOnce(true).setOngoing(true).setShowWhen(false)
                .addAction(android.R.drawable.ic_menu_close_clear_cancel,
                        localized.getString(R.string.mesh_connection_stop), PendingIntent.getService(this, NOTICE, stop, flags));
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            b.setForegroundServiceBehavior(Notification.FOREGROUND_SERVICE_IMMEDIATE);
        }
        return b.build();
    }

    public static void refreshNotificationIfRunning(Context context) {
        if (!foreground || context == null || !EasyTierConfig.read(context).isReadyToStart()) return;
        try {
            context.startService(new Intent(context, MeshConnectionService.class));
        } catch (RuntimeException ignored) {
        }
    }

    private static void reportBlocked(Context context, RuntimeException error) {
        Log.w("VibeMesh", "Foreground promotion unavailable: " + error.getClass().getSimpleName());
        Toast.makeText(context, R.string.mesh_connection_blocked, Toast.LENGTH_LONG).show();
    }

    // The device browser may unbind while we remain in the background.
    private void watchNetwork() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.N) return;
        ConnectivityManager cm = getSystemService(ConnectivityManager.class);
        if (cm == null) return;
        EasyTierController controller = EasyTierController.getInstance(this);
        networks = new ConnectivityManager.NetworkCallback() {
            private Network current;
            @Override public void onAvailable(Network network) {
                current = network;
                controller.onDefaultNetworkAvailable(network.getNetworkHandle(), null);
            }
            @Override public void onLinkPropertiesChanged(Network network, LinkProperties properties) {
                if (network.equals(current)) controller.onDefaultLinkPropertiesChanged(properties);
            }
            @Override public void onLost(Network network) {
                if (network.equals(current)) current = null;
            }
        };
        try { cm.registerDefaultNetworkCallback(networks); }
        catch (RuntimeException error) {
            networks = null;
            Log.w("VibeMesh", "Network callback unavailable: " + error.getClass().getSimpleName());
        }
    }

    @Override public void onDestroy() {
        if (recovery != null) recovery.cancel(false);
        if (networks != null && Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
            try { getSystemService(ConnectivityManager.class).unregisterNetworkCallback(networks); }
            catch (IllegalArgumentException ignored) {}
        }
        starting = foreground = false;
        super.onDestroy();
    }

    @Override public IBinder onBind(Intent intent) { return null; }
}

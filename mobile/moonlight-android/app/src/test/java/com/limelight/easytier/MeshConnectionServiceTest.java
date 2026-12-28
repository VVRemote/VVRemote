package com.limelight.easytier;

import android.app.Activity;
import android.app.Application;
import android.app.Notification;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.ServiceInfo;
import android.os.Build;
import android.os.Looper;

import com.easytier.jni.EasyTierJNI;
import com.limelight.R;
import com.limelight.shadows.ShadowMoonBridge;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;

import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

@RunWith(RobolectricTestRunner.class)
@Config(sdk=34, shadows={ShadowMoonBridge.class})
public class MeshConnectionServiceTest {
    private Application app;
    private SharedPreferences prefs;
    private EasyTierController previous;

    @Before public void setup() {
        app = RuntimeEnvironment.getApplication();
        previous = ReflectionHelpers.getStaticField(EasyTierController.class, "instance");
        ReflectionHelpers.setStaticField(EasyTierController.class, "instance", null);
        EasyTierJNI.setForceNativeUnavailableForTest(true);
        ReflectionHelpers.setStaticField(MeshConnectionService.class, "starting", false);
        ReflectionHelpers.setStaticField(MeshConnectionService.class, "foreground", false);
        prefs = app.getSharedPreferences(EasyTierConfig.PREFS_NAME, Context.MODE_PRIVATE);
        prefs.edit().clear().putBoolean(EasyTierConfig.KEY_ENABLED, true)
                .putString(EasyTierConfig.KEY_NETWORK_NAME, "unit-private-group")
                .putBoolean(EasyTierConfig.KEY_USE_PUBLIC_SERVER, false).commit();
        EasyTierConfig.invalidateCache();
    }

    @After public void tearDown() {
        prefs.edit().clear().commit();
        EasyTierConfig.invalidateCache();
        EasyTierJNI.setForceNativeUnavailableForTest(false);
        ReflectionHelpers.setStaticField(EasyTierController.class, "instance", previous);
        ReflectionHelpers.setStaticField(MeshConnectionService.class, "starting", false);
        ReflectionHelpers.setStaticField(MeshConnectionService.class, "foreground", false);
    }

    @Test @Config(sdk={28,34})
    public void notificationWorksWithoutAnActiveGameAndStopRetainsTheRoom() {
        var service = Robolectric.buildService(MeshConnectionService.class).create();
        try {
            MeshConnectionService s = service.get();
            assertEquals(Service.START_STICKY, s.onStartCommand(null, 0, 1));
            Notification notice = shadowOf(s).getLastForegroundNotification();
            assertNotNull(notice);
            assertEquals(MeshConnectionService.NOTICE, shadowOf(s).getLastForegroundNotificationId());
            assertTrue((notice.flags & Notification.FLAG_ONGOING_EVENT) != 0);
            assertTrue((notice.flags & Notification.FLAG_LOCAL_ONLY) != 0);
            assertEquals(Notification.VISIBILITY_PRIVATE, notice.visibility);
            assertEquals(Notification.CATEGORY_SERVICE, notice.category);
            assertEquals(MeshConnectionService.CHANNEL, notice.getChannelId());
            if (Build.VERSION.SDK_INT >= 29)
                assertEquals(ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE, s.getForegroundServiceType());
            assertEquals(1, notice.actions.length);
            assertEquals(app.getString(R.string.mesh_connection_stop), notice.actions[0].title);
            assertFalse(notice.extras.getString(Notification.EXTRA_TEXT).contains("unit-private-group"));
            assertEquals(EasyTierSettingsActivity.class.getName(),
                    shadowOf(notice.contentIntent).getSavedIntent().getComponent().getClassName());
            assertEquals(0, shadowOf(notice.contentIntent).getSavedIntent().getFlags()
                    & Intent.FLAG_ACTIVITY_CLEAR_TOP);
            Intent action = shadowOf(notice.actions[0].actionIntent).getSavedIntent();
            assertEquals(MeshConnectionService.STOP, action.getAction());
            assertEquals(Service.START_NOT_STICKY, s.onStartCommand(action, 0, 2));
            assertFalse(EasyTierConfig.read(app).enabled);
            assertEquals("unit-private-group", EasyTierConfig.read(app).networkName);
            assertEquals(Service.START_NOT_STICKY, s.onStartCommand(null, 0, 3));
        } finally { service.destroy(); }
    }

    @Test public void leavingBothScreensDoesNotStopOrStartDuplicateConnectors() {
        Activity activity = Robolectric.buildActivity(Activity.class).create().get();
        MeshConnectionService.Lifetime lifetime = new MeshConnectionService.Lifetime(app);
        while (shadowOf(app).getNextStartedService() != null) { }
        lifetime.onActivityStarted(activity);
        Intent start = shadowOf(app).getNextStartedService();
        assertNotNull(start);
        assertEquals(MeshConnectionService.class.getName(), start.getComponent().getClassName());
        var service = Robolectric.buildService(MeshConnectionService.class).create();
        try {
            MeshConnectionService s = service.get();
            s.onStartCommand(start, 0, 1);
            for (int i=0; i<100; i++) {
                lifetime.onActivityStopped(activity);
                lifetime.onActivityStarted(activity);
            }
            lifetime.onActivityStopped(activity);
            shadowOf(Looper.getMainLooper()).idle();
            assertFalse(shadowOf(s).isStoppedBySelf());
            assertNull(shadowOf(app).getNextStartedService());
            assertTrue(EasyTierConfig.read(app).enabled);
        } finally { service.destroy(); }
    }

    @Test public void disabledOrIncompleteConfigDoesNotKeepTheAppAlive() {
        prefs.edit().putString(EasyTierConfig.KEY_NETWORK_NAME, "").apply();
        EasyTierConfig.invalidateCache();
        var service = Robolectric.buildService(MeshConnectionService.class).create();
        try {
            assertEquals(Service.START_NOT_STICKY, service.get().onStartCommand(null, 0, 1));
            assertNull(shadowOf(service.get()).getLastForegroundNotification());
        } finally { service.destroy(); }
    }
}

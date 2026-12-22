package com.limelight;

import android.Manifest;
import android.app.Activity;
import android.app.Application;
import androidx.preference.PreferenceManager;
import com.limelight.preferences.StreamPrefContract;
import com.limelight.shadows.ShadowMoonBridge;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;

import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

@RunWith(RobolectricTestRunner.class)
@Config(sdk=33, shadows={ShadowMoonBridge.class})
public class DevicePermissionTest {
    @Test public void requestsNearbyAndNotificationsWithoutOverlappingPrompts() {
        Application app = RuntimeEnvironment.getApplication();
        shadowOf(app).denyPermissions(Manifest.permission.NEARBY_WIFI_DEVICES,Manifest.permission.POST_NOTIFICATIONS);
        PreferenceManager.getDefaultSharedPreferences(app).edit()
                .putBoolean(StreamPrefContract.KEY_KEEP_STREAM_IN_BACKGROUND, true).commit();
        Activity first = Robolectric.buildActivity(Activity.class).setup().get();
        VibePcViewUiHelper.requestDevicePermissionsIfNeeded(first);
        assertArrayEquals(new String[]{Manifest.permission.NEARBY_WIFI_DEVICES, Manifest.permission.POST_NOTIFICATIONS},
                shadowOf(first).getLastRequestedPermission().requestedPermissions);
        Activity again = Robolectric.buildActivity(Activity.class).setup().get();
        VibePcViewUiHelper.requestDevicePermissionsIfNeeded(again);
        assertNull(shadowOf(again).getLastRequestedPermission());
    }

    @Test public void existingUsersCanGrantNearbyWithoutReopeningNotificationPermission() {
        Application app = RuntimeEnvironment.getApplication();
        shadowOf(app).denyPermissions(Manifest.permission.NEARBY_WIFI_DEVICES);
        PreferenceManager.getDefaultSharedPreferences(app).edit()
                .putBoolean(StreamPrefContract.KEY_ASKED_KEEPALIVE_NOTIF_PERM,true).commit();
        Activity a = Robolectric.buildActivity(Activity.class).setup().get();
        VibePcViewUiHelper.requestDevicePermissionsIfNeeded(a);
        assertArrayEquals(new String[]{Manifest.permission.NEARBY_WIFI_DEVICES},
                shadowOf(a).getLastRequestedPermission().requestedPermissions);
    }

    @Test @Config(sdk=28) public void skipsUnavailablePermissionGroups() {
        Activity a = Robolectric.buildActivity(Activity.class).setup().get();
        VibePcViewUiHelper.requestDevicePermissionsIfNeeded(a);
        assertNull(shadowOf(a).getLastRequestedPermission());
    }

    @Test public void meshAsksForItsNotificationIndependentlyOfVideoPlayback() {
        Application app = RuntimeEnvironment.getApplication();
        shadowOf(app).grantPermissions(Manifest.permission.NEARBY_WIFI_DEVICES);
        shadowOf(app).denyPermissions(Manifest.permission.POST_NOTIFICATIONS);
        PreferenceManager.getDefaultSharedPreferences(app).edit()
                .putBoolean(StreamPrefContract.KEY_KEEP_STREAM_IN_BACKGROUND, false)
                .putBoolean(StreamPrefContract.KEY_ASKED_KEEPALIVE_NOTIF_PERM, false).commit();
        var prefs = app.getSharedPreferences(com.limelight.easytier.EasyTierConfig.PREFS_NAME, 0);
        prefs.edit().putBoolean(com.limelight.easytier.EasyTierConfig.KEY_ENABLED,true)
                .putString(com.limelight.easytier.EasyTierConfig.KEY_NETWORK_NAME,"fixture").commit();
        com.limelight.easytier.EasyTierConfig.invalidateCache();
        Activity a = Robolectric.buildActivity(Activity.class).create().get();
        VibePcViewUiHelper.requestDevicePermissionsIfNeeded(a);
        assertArrayEquals(new String[]{Manifest.permission.POST_NOTIFICATIONS},
                shadowOf(a).getLastRequestedPermission().requestedPermissions);
        prefs.edit().clear().commit();
        com.limelight.easytier.EasyTierConfig.invalidateCache();
    }
}

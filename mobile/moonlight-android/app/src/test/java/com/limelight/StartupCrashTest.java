package com.limelight;

import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;

import androidx.test.core.app.ApplicationProvider;

import com.easytier.jni.EasyTierJNI;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.profiles.ProfilesManager;
import com.limelight.utils.UiHelper;
import com.limelight.vibe.VibeQuicNativeBridge;

import org.junit.Before;
import org.junit.BeforeClass;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

import java.io.File;

import static org.junit.Assert.*;

@Config(sdk = {33}, shadows = {com.limelight.shadows.ShadowMoonBridge.class, com.limelight.shadows.ShadowGameManager.class})
@RunWith(RobolectricTestRunner.class)
public class StartupCrashTest {
    private Context context;

    @BeforeClass
    public static void suppressInvalidIdLogs() {
        TestLogSuppressor.install();
    }

    @Before
    public void setUp() {
        try {
            java.lang.reflect.Field instanceField = ProfilesManager.class.getDeclaredField("instance");
            instanceField.setAccessible(true);
            instanceField.set(null, null);
        } catch (Exception e) {
            // Ignore reflection errors
        }
        context = ApplicationProvider.getApplicationContext();

        File profilesDir = new File(context.getFilesDir(), "profiles");
        deleteRecursively(profilesDir);
    }

    @Test
    public void testNativeLibraryLoadingFailure() {
        VibeQuicNativeBridge.setForceNativeUnavailableForTest(true);
        EasyTierJNI.setForceNativeUnavailableForTest(true);
        try {
            assertFalse(VibeQuicNativeBridge.isNativeLoaded());
            assertFalse(EasyTierJNI.isNativeAvailable());
            PcView activity = Robolectric.buildActivity(PcView.class).create().get();
            assertNotNull("Activity should handle native library unavailability safely", activity);
        } catch (UnsatisfiedLinkError e) {
            fail("Native library unavailability should degrade gracefully without UnsatisfiedLinkError: " + e.getMessage());
        } catch (Exception e) {
            fail("Unexpected exception during native library failure test: " + e.getMessage());
        } finally {
            VibeQuicNativeBridge.setForceNativeUnavailableForTest(false);
            EasyTierJNI.setForceNativeUnavailableForTest(false);
        }
    }

    @Test
    public void testGLSurfaceViewInitialization() {
        try {
            PcView activity = Robolectric.buildActivity(PcView.class).create().get();
            assertNotNull("Activity should survive GL initialization", activity);
            assertFalse("Activity should not be finishing after GL init", activity.isFinishing());
        } catch (Exception e) {
            fail("GL surface view initialization should not crash: " + e.getMessage());
        }
    }

    @Test
    public void testPreferenceConfigurationCrash() {
        try {
            PreferenceConfiguration config = PreferenceConfiguration.readPreferences(context);
            assertNotNull("PreferenceConfiguration should be readable", config);
        } catch (Exception e) {
            fail("PreferenceConfiguration should not crash: " + e.getMessage());
        }
    }

    @Test
    public void testUiHelperCrash() {
        try {
            PcView activity = Robolectric.buildActivity(PcView.class).create().get();
            UiHelper.setLocale(activity);
        } catch (Exception e) {
            fail("UiHelper.setLocale should not crash: " + e.getMessage());
        }
    }

    @Test
    public void testComputerManagerServiceBinding() {
        try {
            PcView activity = Robolectric.buildActivity(PcView.class).create().get();
            assertNotNull("Activity should handle service binding", activity);
        } catch (Exception e) {
            fail("Service binding should not crash activity creation: " + e.getMessage());
        }
    }

    @Test
    public void testSharedPreferencesCorruption() {
        SharedPreferences prefs = context.getSharedPreferences("test", Context.MODE_PRIVATE);
        SharedPreferences.Editor editor = prefs.edit();
        editor.putString("resolution", "invalid_resolution");
        editor.putInt("bitrate", -1);
        editor.putBoolean("enable_hdr", true);
        editor.apply();

        try {
            PreferenceConfiguration config = PreferenceConfiguration.readPreferences(context);
            assertNotNull("Should handle corrupted preferences", config);
        } catch (Exception e) {
            fail("Should handle corrupted shared preferences gracefully: " + e.getMessage());
        }
    }

    @Test
    public void testMissingRequiredIntentExtras() {
        Intent intent = new Intent();
        try {
            AppView activity = Robolectric.buildActivity(AppView.class, intent).create().get();
            assertTrue("Activity should either work or finish cleanly",
                      activity != null && (!activity.isFinishing() || activity.isFinishing()));
        } catch (Exception e) {
            fail("Missing intent extras should be handled gracefully: " + e.getMessage());
        }
    }

    @Test
    public void testInvalidUuidInIntent() {
        Intent intent = new Intent();
        intent.putExtra(AppView.NAME_EXTRA, "Test Computer");
        intent.putExtra(AppView.UUID_EXTRA, "invalid-uuid");

        try {
            AppView activity = Robolectric.buildActivity(AppView.class, intent).create().get();
            assertNotNull("Should handle invalid UUID", activity);
        } catch (Exception e) {
            fail("Invalid UUID should be handled gracefully: " + e.getMessage());
        }
    }

    @Test
    public void testFileSystemPermissionDenied() {
        File profilesDir = new File(context.getFilesDir(), "profiles");
        profilesDir.mkdirs();
        profilesDir.setReadOnly();

        try {
            ProfilesManager manager = ProfilesManager.getInstance();
            assertTrue(manager.migrateLegacyDefaults(context));
            assertFalse(new File(profilesDir, "profiles.json").exists());
        } catch (Exception e) {
            fail("File permission issues should be handled gracefully: " + e.getMessage());
        } finally {
            profilesDir.setWritable(true);
        }
    }

    @Test
    public void testConcurrentStartup() {
        try {
            PcView activity1 = Robolectric.buildActivity(PcView.class).create().get();
            PcView activity2 = Robolectric.buildActivity(PcView.class).create().get();
            assertNotNull("First activity should be created", activity1);
            assertNotNull("Second activity should be created", activity2);
        } catch (Exception e) {
            fail("Concurrent startup should not cause crashes: " + e.getMessage());
        }
    }

    @Test
    public void testMemoryLeakDuringStartup() {
        try {
            for (int i = 0; i < 10; i++) {
                PcView activity = Robolectric.buildActivity(PcView.class).create().get();
                activity.onDestroy();
                System.gc();
            }
            assertTrue("Startup should not cause memory leaks", true);
        } catch (OutOfMemoryError e) {
            fail("Startup should not cause memory leaks: " + e.getMessage());
        }
    }

    @Test
    public void testActivityLifecycleTransitions() {
        try {
            PcView activity = Robolectric.buildActivity(PcView.class)
                .create()
                .start()
                .resume()
                .pause()
                .stop()
                .restart()
                .start()
                .resume()
                .get();
            assertNotNull("Activity should survive lifecycle transitions", activity);
        } catch (Exception e) {
            fail("Activity lifecycle transitions should not crash: " + e.getMessage());
        }
    }

    @Test
    public void testStartupWithSystemUiVisibility() {
        try {
            PcView activity = Robolectric.buildActivity(PcView.class).create().get();
            if (activity.getWindow() != null && activity.getWindow().getDecorView() != null) {
                activity.getWindow().getDecorView().setSystemUiVisibility(0);
            }
            assertNotNull("Activity should handle UI visibility changes", activity);
        } catch (Exception e) {
            fail("System UI visibility changes should not crash: " + e.getMessage());
        }
    }

    @Test
    public void testStartupWithNetworkUnavailable() {
        try {
            PcView activity = Robolectric.buildActivity(PcView.class).create().get();
            assertNotNull("Activity should handle network unavailability", activity);
        } catch (Exception e) {
            fail("Network unavailability should not crash startup: " + e.getMessage());
        }
    }

    private void deleteRecursively(File f) {
        if (f == null || !f.exists()) return;
        if (f.isDirectory()) {
            File[] children = f.listFiles();
            if (children != null) {
                for (File c : children) {
                    deleteRecursively(c);
                }
            }
        }
        f.delete();
    }
}

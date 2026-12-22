package com.limelight;

import android.content.Context;
import androidx.test.core.app.ApplicationProvider;
import com.limelight.profiles.ProfilesManager;

import org.junit.Before;
import org.junit.BeforeClass;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

import java.io.File;

import static org.junit.Assert.*;

import com.limelight.TestLogSuppressor;

@Config(sdk = {33}, shadows = {com.limelight.shadows.ShadowMoonBridge.class, com.limelight.shadows.ShadowGameManager.class})
@RunWith(RobolectricTestRunner.class)
public class SimpleStartupTest {
    private Context context;

    @BeforeClass
    public static void suppressInvalidIdLogs() {
        TestLogSuppressor.install();
    }

    @Before
    public void setUp() {
        // Reset ProfilesManager instance using reflection since it's package-private
        try {
            java.lang.reflect.Field instanceField = ProfilesManager.class.getDeclaredField("instance");
            instanceField.setAccessible(true);
            instanceField.set(null, null);
        } catch (Exception e) {
            // Ignore reflection errors
        }
        context = ApplicationProvider.getApplicationContext();

        // Clean up any existing profiles
        File profilesDir = new File(context.getFilesDir(), "profiles");
        deleteRecursively(profilesDir);
    }

    @Test
    public void testApplicationCreation() {
        // Test basic application creation
        VVRemoteApplication app = new VVRemoteApplication();
        assertNotNull("Application should be created", app);
    }

    @Test
    public void testApplicationOnCreate() {
        // Test application onCreate which initializes ProfilesManager
        // After the fix, this should no longer crash
        try {
            VVRemoteApplication app = new VVRemoteApplication();
            app.onCreate();

            // Should now work without crashing
            ProfilesManager manager = ProfilesManager.getInstance();
            assertNotNull("ProfilesManager should be initialized", manager);
            assertTrue(manager.migrateLegacyDefaults(context));

            LimeLog.info("SUCCESS: Application startup no longer crashes!");
        } catch (Exception e) {
            fail("Application onCreate should not crash after fix: " + e.getMessage());
        }
    }

    @Test
    public void testProfilesManagerSingleton() {
        // Test ProfilesManager singleton behavior
        ProfilesManager manager1 = ProfilesManager.getInstance();
        ProfilesManager manager2 = ProfilesManager.getInstance();

        assertNotNull("First instance should not be null", manager1);
        assertNotNull("Second instance should not be null", manager2);
        assertSame("Should return same instance", manager1, manager2);
    }

    @Test
    public void startupDoesNotCreateLegacyProfileDirectory() {
        assertTrue(ProfilesManager.getInstance().migrateLegacyDefaults(context));
        assertFalse(new File(context.getFilesDir(), "profiles/profiles.json").exists());
    }

    @Test
    public void storedDefaultsRemainWritableWithoutLegacyProfiles() {
        ProfilesManager manager = ProfilesManager.getInstance();
        assertTrue(manager.migrateLegacyDefaults(context));
        manager.writeScopedBoolean(context, com.limelight.preferences.StreamPrefContract.KEY_SMART_CLIPBOARD_SYNC, false);
        assertFalse(com.limelight.preferences.PreferenceConfiguration.readPreferences(context).smartClipboardSync);
    }

    @Test
    public void testContextFileAccess() {
        // Test basic file system access that the app needs
        try {
            File filesDir = context.getFilesDir();
            assertNotNull("Files directory should be accessible", filesDir);

            File testDir = new File(filesDir, "test");
            boolean created = testDir.mkdirs();
            assertTrue("Should be able to create directories", created || testDir.exists());

            boolean deleted = testDir.delete();
            assertTrue("Should be able to delete directories", deleted);
        } catch (Exception e) {
            fail("Basic file operations should work: " + e.getMessage());
        }
    }

    @Test
    public void testNullContextHandling() {
        // Test ProfilesManager with null context - after fix, it should handle gracefully
        ProfilesManager manager = ProfilesManager.getInstance();

        try {
            assertFalse(manager.migrateLegacyDefaults(null));
            // Should now handle null context gracefully without crashing
            assertTrue("Should handle null context gracefully", true);
        } catch (Exception e) {
            fail("Should handle null context gracefully: " + e.getMessage());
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

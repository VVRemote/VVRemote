package com.limelight.profiles;

import android.content.Context;
import android.content.SharedPreferences;
import androidx.preference.PreferenceManager;
import androidx.test.core.app.ApplicationProvider;
import com.google.gson.Gson;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.shadows.ShadowMoonBridge;

import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

import java.io.File;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.Arrays;
import java.util.Collections;
import java.util.HashMap;
import java.util.Map;
import java.util.UUID;

import static com.limelight.preferences.StreamPrefContract.*;
import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk=33, shadows={ShadowMoonBridge.class})
public class StreamDefaultsMigrationTest {
    private Context app;
    private SharedPreferences defaults;
    private ProfilesManager manager;
    private File archive;

    @Before public void setup() {
        app = ApplicationProvider.getApplicationContext();
        defaults = PreferenceManager.getDefaultSharedPreferences(app);
        manager = ProfilesManager.getInstance();
        archive = new File(app.getFilesDir(), "profiles/profiles.json");
    }

    private void archive(UUID active, SettingsProfile... entries) throws Exception {
        Files.createDirectories(archive.getParentFile().toPath());
        Map<String, Object> data = new HashMap<>();
        data.put("profiles", Arrays.asList(entries));
        data.put("activeProfileId", active);
        Files.write(archive.toPath(), new Gson().toJson(data).getBytes(StandardCharsets.UTF_8));
    }

    @Test public void onlyPreviouslyActiveValuesBecomeDefaultsAndNeverOverrideDeviceEdits() throws Exception {
        defaults.edit().putInt(KEY_BITRATE_KBPS, 24000).putBoolean(KEY_SMART_CLIPBOARD_SYNC, false).apply();
        DeviceStreamSettings.onPaired(app, "old");
        DeviceStreamSettings.storage(app, "old").edit().putInt(KEY_BITRATE_KBPS, 24000)
                .putBoolean(KEY_SMART_CLIPBOARD_SYNC, false).apply();
        UUID chosen = UUID.randomUUID();
        Map<String,Object> values = new HashMap<>();
        values.put(KEY_BITRATE_KBPS, 80000.0);
        values.put(KEY_FPS, "120");
        values.put(KEY_DIRECT_TOUCH, false);
        values.put(KEY_ZOOM_SCALE, 1.5);
        values.put(KEY_SMART_CLIPBOARD_SYNC, true);
        values.put(KEY_ENABLE_PERF_LOGGING, true);
        values.put("stale-option", 3.0);
        archive(chosen, new SettingsProfile(chosen, "selected", 0, 1, values),
                new SettingsProfile(UUID.randomUUID(), "unused", 1, 2, Collections.singletonMap(KEY_BITRATE_KBPS, 45000.0)));
        byte[] original = Files.readAllBytes(archive.toPath());
        assertTrue(manager.migrateLegacyDefaults(app));
        assertArrayEquals(original, Files.readAllBytes(archive.toPath()));
        assertFalse(defaults.contains(KEY_ENABLE_PERF_LOGGING));
        assertFalse(defaults.contains("stale-option"));
        assertEquals(1.5f, defaults.getFloat(KEY_ZOOM_SCALE, 0), .001f);
        assertEquals(80000, defaults.getInt(KEY_BITRATE_KBPS, 0));
        assertEquals("120", defaults.getString(KEY_FPS, null));
        assertFalse(defaults.getBoolean(KEY_DIRECT_TOUCH,true));
        DeviceStreamSettings.onPaired(app, "new");
        assertTrue(DeviceStreamSettings.read(app,"new").smartClipboardSync);
        assertFalse(DeviceStreamSettings.read(app,"old").smartClipboardSync);
        assertEquals(24000, DeviceStreamSettings.read(app,"old").bitrate);
        assertEquals(80000, DeviceStreamSettings.read(app,"new").bitrate);
        manager.writeScopedInt(app, KEY_BITRATE_KBPS, 52000);
        manager.writeScopedBoolean(app,KEY_SMART_CLIPBOARD_SYNC,false);
        assertTrue(manager.migrateLegacyDefaults(app));
        assertEquals(52000, PreferenceConfiguration.readPreferences(app).bitrate);
        assertFalse(PreferenceConfiguration.readPreferences(app).smartClipboardSync);
        assertEquals(52000, DeviceStreamSettings.read(app,"new").bitrate);
        assertEquals(24000, DeviceStreamSettings.read(app,"old").bitrate);
        assertFalse(DeviceStreamSettings.read(app,"new").smartClipboardSync);
        assertArrayEquals(original, Files.readAllBytes(archive.toPath()));
    }

    @Test public void noSelectedEntryDoesNotApplyInactiveOptions() throws Exception {
        archive(null, new SettingsProfile(UUID.randomUUID(), "unused", 0, 1, Collections.singletonMap(KEY_FPS, "120")));
        assertTrue(manager.migrateLegacyDefaults(app));
        assertFalse(defaults.contains(KEY_FPS));
        assertTrue(PreferenceConfiguration.readPreferences(app).smartClipboardSync);
    }

    @Test public void missingSelectionKeepsStoredOptOut() throws Exception {
        defaults.edit().putBoolean(KEY_SMART_CLIPBOARD_SYNC, false).apply();
        archive(UUID.randomUUID(), new SettingsProfile(UUID.randomUUID(), "other", 0, 1,
                Collections.singletonMap(KEY_SMART_CLIPBOARD_SYNC, true)));
        assertTrue(manager.migrateLegacyDefaults(app));
        assertFalse(defaults.getBoolean(KEY_SMART_CLIPBOARD_SYNC, true));
    }

    @Test public void brokenFileDoesNotPartiallyApply() throws Exception {
        defaults.edit().putInt(KEY_BITRATE_KBPS, 61000).apply();
        Files.createDirectories(archive.getParentFile().toPath());
        Files.write(archive.toPath(), "{bad:".getBytes(StandardCharsets.UTF_8));
        assertFalse(manager.migrateLegacyDefaults(app));
        assertEquals(61000, defaults.getInt(KEY_BITRATE_KBPS, 0));
    }

    @Test public void uneditedKeysFollowDefaultsUntilAnExplicitOverride() {
        DeviceStreamSettings.onPaired(app, "pc");
        SharedPreferences scoped = DeviceStreamSettings.effective(app,"pc");
        manager.writeScopedString(app, KEY_KEYBOARD_SCHEME, "keys");
        manager.writeScopedBoolean(app, KEY_SMART_CLIPBOARD_SYNC, false);
        assertEquals("keys", scoped.getAll().get(KEY_KEYBOARD_SCHEME));
        assertEquals("keys", scoped.getString(KEY_KEYBOARD_SCHEME, ""));
        assertFalse(scoped.getBoolean(KEY_SMART_CLIPBOARD_SYNC, true));
        scoped.edit().putBoolean(KEY_SMART_CLIPBOARD_SYNC, true).apply();
        assertTrue(scoped.getBoolean(KEY_SMART_CLIPBOARD_SYNC, false));
        assertFalse(defaults.getBoolean(KEY_SMART_CLIPBOARD_SYNC, true));
        DeviceStreamSettings.follow(app, "pc", Collections.singleton(KEY_SMART_CLIPBOARD_SYNC));
        assertFalse(scoped.getBoolean(KEY_SMART_CLIPBOARD_SYNC, true));
    }
}

package com.limelight.preferences;

import android.os.Looper;
import android.view.View;
import android.widget.TextView;
import androidx.preference.Preference;
import com.limelight.R;
import com.limelight.shadows.ShadowMoonBridge;
import com.limelight.shadows.ShadowGameManager;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.Shadows;
import org.robolectric.annotation.Config;
import static org.junit.Assert.*;
import static com.limelight.preferences.StreamPrefContract.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk=33, qualifiers="zh-rCN-w1164dp-h776dp-land-night", shadows={ShadowMoonBridge.class, ShadowGameManager.class})
public class StreamSettingsSectionsTest {
    private void idle() { Shadows.shadowOf(Looper.getMainLooper()).idle(); }

    private void verifyDeviceSubpage() {
        android.content.Context app = androidx.test.core.app.ApplicationProvider.getApplicationContext();
        com.limelight.profiles.DeviceStreamSettings.onPaired(app, "qa-host");
        android.content.Intent intent;
        try (var source = Robolectric.buildActivity(android.app.Activity.class).setup()) {
            com.limelight.profiles.DeviceStreamSettings.open(source.get(), "qa-host", null);
            intent = Shadows.shadowOf(source.get()).getNextStartedActivity();
        }
        try (var host = Robolectric.buildActivity(StreamSettings.class, intent).setup()) {
            StreamSettings screen = host.get();
            idle();
            assertEquals("设备串流设置", screen.getTitle().toString());
            assertEquals(View.GONE, screen.findViewById(R.id.vibeBottomNavBar).getVisibility());
            assertEquals(View.GONE, screen.findViewById(R.id.settingsBottomDivider).getVisibility());
            assertFalse(screen.findViewById(R.id.vibeNavTabSettings).isShown());
            assertEquals(View.GONE, screen.findViewById(R.id.vibeUpdatesCard).getVisibility());
            assertNull(screen.findViewById(R.id.vibeAutoUpdate));
            assertEquals(View.VISIBLE, screen.findViewById(R.id.vibeBackButton).getVisibility());
            assertEquals("qa-host", ((TextView) screen.findViewById(R.id.streamSettingsScope)).getText().toString());
            assertTrue(com.limelight.profiles.DeviceStreamSettings.overrides(app, "qa-host").toString(),
                    com.limelight.profiles.DeviceStreamSettings.overrides(app, "qa-host").isEmpty());
            screen.findViewById(R.id.vibeRowAutoClipboard).performClick();
            idle();
            assertEquals(java.util.Collections.singleton(KEY_SMART_CLIPBOARD_SYNC),
                    com.limelight.profiles.DeviceStreamSettings.overrides(app, "qa-host"));
            assertFalse(com.limelight.profiles.DeviceStreamSettings.read(app, "qa-host").smartClipboardSync);
            assertTrue(PreferenceConfiguration.readPreferences(app).smartClipboardSync);
            screen.findViewById(R.id.copyStreamDefaults).performClick();
            idle();
            var dialog = (androidx.appcompat.app.AlertDialog) org.robolectric.shadows.ShadowDialog.getLatestDialog();
            assertNotNull(dialog);
            assertEquals(1, dialog.getListView().getAdapter().getCount());
            dialog.getButton(androidx.appcompat.app.AlertDialog.BUTTON_NEUTRAL).performClick();
            assertTrue(dialog.getListView().isItemChecked(0));
            dialog.getButton(androidx.appcompat.app.AlertDialog.BUTTON_POSITIVE).performClick();
            idle();
            assertTrue(com.limelight.profiles.DeviceStreamSettings.read(app, "qa-host").smartClipboardSync);
            assertTrue(com.limelight.profiles.DeviceStreamSettings.overrides(app, "qa-host").isEmpty());
            host.get().findViewById(R.id.vibeBackButton).performClick();
            assertTrue(host.get().isFinishing());
        }
    }

    @Test public void landscapeDeviceSettingsIsNotATopLevelTab() { verifyDeviceSubpage(); }

    @Test @Config(qualifiers="zh-rCN-w400dp-h840dp-port-night")
    public void portraitDeviceSettingsIsNotATopLevelTab() { verifyDeviceSubpage(); }

    @Test public void appSettingsAreFlatAndLanguageIsFirst() {
        try (var host = Robolectric.buildActivity(StreamSettings.class).setup()) {
            StreamSettings screen = host.get();
            idle();
            screen.findViewById(R.id.vibeSecAllPrefsHeader).performClick();
            idle();
            StreamSettingsFragment fragment = (StreamSettingsFragment)
                    screen.getSupportFragmentManager().findFragmentById(R.id.stream_settings);
            assertNotNull(fragment);
            androidx.preference.PreferenceScreen root = fragment.getPreferenceScreen();
            Preference first = null;
            for (int i = 0; i < root.getPreferenceCount(); i++) {
                Preference row = root.getPreference(i);
                if (!row.isVisible()) continue;
                assertFalse(row instanceof androidx.preference.PreferenceGroup);
                if (first == null) first = row;
            }
            assertNotNull(first);
            assertEquals(KEY_LANGUAGE, first.getKey());
            assertSame(first, fragment.findPreference(KEY_LANGUAGE));
            assertTrue(fragment.findPreference(KEY_FULL_SCREEN).isVisible());
            screen.findViewById(R.id.vibeMoreInput).performClick();
            idle();
            assertFalse(first.isVisible());
            assertTrue(fragment.findPreference(KEY_RIGHT_ALT_AS_META).isVisible());
            screen.findViewById(R.id.vibeSecAllPrefsHeader).performClick();
            idle();
            assertTrue(first.isVisible());
        }
    }

    @Test public void updatesDoNotBelongToStreamAndBackground() {
        try (var host = Robolectric.buildActivity(StreamSettings.class).setup()) {
            StreamSettings screen = host.get();
            idle();
            View net = screen.findViewById(R.id.vibeSecNetBody);
            assertNull(net.findViewById(R.id.vibeCheckUpdateNow));
            assertNull(net.findViewById(R.id.vibeAutoUpdate));
            assertNull(net.findViewById(R.id.vibePreviewUpdate));
            View card = screen.findViewById(R.id.vibeUpdatesCard);
            assertEquals(View.VISIBLE, card.getVisibility());
            assertTrue(((TextView) card.findViewById(R.id.vibeSecUpdatesVersion)).getText().toString()
                    .contains(com.limelight.BuildConfig.VERSION_NAME));
            card.findViewById(R.id.vibeSecUpdatesHeader).performClick();
            idle();
            View body = card.findViewById(R.id.vibeSecUpdatesBody);
            assertEquals(View.VISIBLE, body.getVisibility());
            assertNotNull(body.findViewById(R.id.vibeCheckUpdateNow));
            assertNotNull(body.findViewById(R.id.vibeAutoUpdate));
            assertNotNull(body.findViewById(R.id.vibePreviewUpdate));
            body.findViewById(R.id.vibeSoftwareRelease).performClick();
            android.content.Intent open = Shadows.shadowOf(screen).getNextStartedActivity();
            assertNotNull(open);
            assertEquals(android.content.Intent.ACTION_VIEW, open.getAction());
            assertEquals("https://github.com/VVRemote/VVRemote/releases", open.getDataString());
        }
    }

    @Test public void controllerHeadingAndSingleEntryForEachSetting() {
        try (var host = Robolectric.buildActivity(StreamSettings.class).setup()) {
            StreamSettings screen = host.get();
            idle();
            screen.getSupportFragmentManager().executePendingTransactions();
            StreamSettingsFragment fragment = (StreamSettingsFragment)
                    screen.getSupportFragmentManager().findFragmentById(R.id.stream_settings);
            assertNotNull(fragment);
            assertNotNull(fragment.sections);
            assertEquals(View.VISIBLE, screen.findViewById(R.id.vibeBottomNavBar).getVisibility());
            assertTrue(((com.limelight.ui.sidebar.PillSwitchView) screen.findViewById(R.id.vibeSwitchAutoClipboard)).isChecked());
            assertEquals("远程控制其他设备默认设置", ((TextView)screen.findViewById(R.id.streamSettingsHeading)).getText().toString());
            assertEquals(View.GONE, screen.findViewById(R.id.stream_settings).getVisibility());
            screen.findViewById(R.id.vibeMoreVideo).performClick();
            idle();
            assertTrue(fragment.findPreference(KEY_LOW_LATENCY_FRAME_BALANCE).isVisible());
            assertFalse(fragment.findPreference(KEY_ENFORCE_DISPLAY_MODE).isVisible());
            assertTrue(fragment.findPreference(KEY_FULL_EX_DISPLAY).isVisible());
            screen.findViewById(R.id.vibeMoreInput).performClick();
            idle();
            assertFalse(fragment.findPreference(KEY_FULL_EX_DISPLAY).isVisible());
            assertTrue(fragment.findPreference(KEY_RIGHT_ALT_AS_META).isVisible());
            assertTrue(fragment.findPreference(KEY_IGNORE_SYNTH_EVENTS).isVisible());
            assertTrue(fragment.findPreference(KEY_RIGHT_ALT_AS_META).getTitle().toString().contains("右 Alt"));
            screen.findViewById(R.id.vibeMoreKeys).performClick();
            idle();
            assertTrue(fragment.findPreference(KEY_KEYBOARD_SCHEME).isVisible());
            assertEquals(View.VISIBLE,screen.findViewById(R.id.stream_settings).getVisibility());
            screen.findViewById(R.id.vibeSecAllPrefsHeader).performClick();
            idle();
            assertTrue(fragment.findPreference(KEY_FULL_SCREEN).isVisible());
            for (String key : new String[] { "option_follow_update", "option_software_release",
                    "checkbox_small_icon_mode", "checkbox_remember_zoom_pan", "checkbox_enable_quit_dialog",
                    "checkbox_enable_floating_button", "checkbox_show_overlay_zoom_toggle_button" }) {
                assertNull(key, fragment.findPreference(key));
            }
            assertNull(fragment.findPreference("checkbox_resume_without_confirm"));
            assertNull(fragment.findPreference("pref_easytier_launcher"));
            for (String key : UnifiedControllerSettings.HOME_KEYS) {
                Preference option = fragment.findPreference(key);
                if (option != null) assertFalse(key,option.isVisible());
            }
            screen.findViewById(R.id.vibeSecAllPrefsHeader).performClick();
            assertEquals(View.GONE,screen.findViewById(R.id.stream_settings).getVisibility());
        }
    }
}

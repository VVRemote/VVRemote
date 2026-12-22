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
            assertEquals(View.VISIBLE, screen.findViewById(R.id.vibeBackButton).getVisibility());
            assertEquals("qa-host", ((TextView) screen.findViewById(R.id.streamSettingsScope)).getText().toString());
            screen.findViewById(R.id.vibeRowAutoClipboard).performClick();
            assertFalse(com.limelight.profiles.DeviceStreamSettings.read(app, "qa-host").smartClipboardSync);
            assertTrue(PreferenceConfiguration.readPreferences(app).smartClipboardSync);
            screen.findViewById(R.id.vibeBackButton).performClick();
            assertTrue(screen.isFinishing());
        }
    }

    @Test public void landscapeDeviceSettingsIsNotATopLevelTab() { verifyDeviceSubpage(); }

    @Test @Config(qualifiers="zh-rCN-w400dp-h840dp-port-night")
    public void portraitDeviceSettingsIsNotATopLevelTab() { verifyDeviceSubpage(); }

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
            assertTrue(fragment.findPreference(KEY_ENABLE_QUIT_DIALOG).isVisible());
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

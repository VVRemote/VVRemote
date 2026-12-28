package com.limelight.preferences;

import android.app.Activity;
import android.content.Intent;
import android.os.Looper;
import android.view.View;
import android.view.ViewParent;
import android.widget.TextView;
import androidx.core.widget.NestedScrollView;
import androidx.preference.Preference;
import androidx.preference.PreferenceGroup;
import androidx.preference.PreferenceScreen;
import com.limelight.R;
import com.limelight.profiles.DeviceStreamSettings;
import com.limelight.shadows.ShadowMoonBridge;
import com.limelight.shadows.ShadowGameManager;
import com.limelight.ui.sidebar.PillSwitchView;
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
    private static final String[] HIDDEN_KEYS = {
            KEY_ENABLE_SOPS,
            KEY_RENDER_MODE,
            KEY_PARALLAX_DEPTH,
            KEY_CONVERGENCE_RATIO,
            KEY_BALANCE_SHIFT
    };

    private void idle() { Shadows.shadowOf(Looper.getMainLooper()).idle(); }

    private void assertOnlyDrawerKeysVisible(StreamSettingsFragment fragment) {
        PreferenceScreen screen = fragment.getPreferenceScreen();
        for (int i = 0; i < screen.getPreferenceCount(); i++) {
            Preference child = screen.getPreference(i);
            if (!child.isVisible()) continue;
            if (child instanceof PreferenceGroup) {
                PreferenceGroup group = (PreferenceGroup) child;
                for (int n = 0; n < group.getPreferenceCount(); n++) {
                    Preference row = group.getPreference(n);
                    if (!row.isVisible()) continue;
                    assertTrue("Unexpected non-allowlisted pref visible: " + row.getKey(),
                            StreamSettingsSections.Index.isDrawerKey(row.getKey()));
                }
            } else {
                assertTrue("Unexpected non-allowlisted flat pref visible: " + child.getKey(),
                        StreamSettingsSections.Index.isDrawerKey(child.getKey()));
            }
        }
        for (String legacyKey : HIDDEN_KEYS) {
            Preference pref = fragment.findPreference(legacyKey);
            if (pref != null) assertFalse("Legacy pref must be hidden by default: " + legacyKey, pref.isVisible());
        }
    }

    private static NestedScrollView findParentScrollView(View view) {
        ViewParent parent = view.getParent();
        while (parent != null) {
            if (parent instanceof NestedScrollView) return (NestedScrollView) parent;
            parent = parent.getParent();
        }
        return null;
    }

    private void verifyDeviceSubpage() {
        android.content.Context app = androidx.test.core.app.ApplicationProvider.getApplicationContext();
        DeviceStreamSettings.onPaired(app, "qa-host");
        android.content.Intent intent;
        try (var source = Robolectric.buildActivity(android.app.Activity.class).setup()) {
            DeviceStreamSettings.open(source.get(), "qa-host", null);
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
            StreamSettingsFragment fragment = (StreamSettingsFragment)
                    screen.getSupportFragmentManager().findFragmentById(R.id.stream_settings);
            assertNotNull(fragment);
            assertNotNull(fragment.sections);
            screen.findViewById(R.id.vibeMoreVideo).performClick();
            idle();
            assertTrue(fragment.findPreference(KEY_LOW_LATENCY_FRAME_BALANCE).isVisible());
            assertTrue(fragment.findPreference(KEY_ULTRA_LOW_LATENCY).isVisible());
            assertTrue(fragment.findPreference(KEY_FORCE_TIGHT_THRESHOLDS).isVisible());
            assertOnlyDrawerKeysVisible(fragment);
            screen.findViewById(R.id.vibeSecAllPrefsHeader).performClick();
            idle();
            assertFalse(fragment.findPreference(KEY_DEBUG_INFO).isVisible());
            assertFalse(fragment.findPreference(KEY_LANGUAGE).isVisible());
            assertTrue(DeviceStreamSettings.overrides(app, "qa-host").toString(),
                    DeviceStreamSettings.overrides(app, "qa-host").isEmpty());
            screen.findViewById(R.id.vibeRowAutoClipboard).performClick();
            idle();
            assertEquals(java.util.Collections.singleton(KEY_SMART_CLIPBOARD_SYNC),
                    DeviceStreamSettings.overrides(app, "qa-host"));
            assertFalse(DeviceStreamSettings.read(app, "qa-host").smartClipboardSync);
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
            assertTrue(DeviceStreamSettings.read(app, "qa-host").smartClipboardSync);
            assertTrue(DeviceStreamSettings.overrides(app, "qa-host").isEmpty());
            host.get().findViewById(R.id.vibeBackButton).performClick();
            assertTrue(host.get().isFinishing());
        }
    }

    @Test public void landscapeDeviceSettingsIsNotATopLevelTab() { verifyDeviceSubpage(); }

    @Test @Config(qualifiers="zh-rCN-w400dp-h840dp-port-night")
    public void portraitDeviceSettingsIsNotATopLevelTab() { verifyDeviceSubpage(); }

    @Test public void keyboardImportCanBeCancelledAndOpenedAgain() {
        try (var host = Robolectric.buildActivity(StreamSettings.class).setup()) {
            StreamSettings screen = host.get();
            idle();
            screen.findViewById(R.id.vibeMoreKeys).performClick();
            idle();
            StreamSettingsFragment fragment = (StreamSettingsFragment)
                    screen.getSupportFragmentManager().findFragmentById(R.id.stream_settings);
            Preference picker = fragment.findPreference(KEY_IMPORT_KEYBOARD_FILE);
            var activity = Shadows.shadowOf(screen);
            for (int i = 0; i < 2; i++) {
                picker.getOnPreferenceClickListener().onPreferenceClick(picker);
                Intent intent = activity.getNextStartedActivityForResult().intent;
                assertEquals(Intent.ACTION_OPEN_DOCUMENT, intent.getAction());
                assertTrue(intent.hasCategory(Intent.CATEGORY_OPENABLE));
                assertArrayEquals(new String[]{"application/json", "application/octet-stream", "text/plain"},
                        intent.getStringArrayExtra(Intent.EXTRA_MIME_TYPES));
                activity.receiveResult(intent, Activity.RESULT_CANCELED, null);
                idle();
                assertFalse(screen.isFinishing());
            }
            screen.getOnBackPressedDispatcher().onBackPressed();
            assertTrue(screen.isFinishing());
        }
    }

    @Test public void seekBarKeepsPersistedValueAheadOfTheXmlDefault() {
        try (var host = Robolectric.buildActivity(StreamSettings.class).setup()) {
            idle();
            StreamSettingsFragment fragment = (StreamSettingsFragment)
                    host.get().getSupportFragmentManager().findFragmentById(R.id.stream_settings);
            SeekBarPreference deadzone = fragment.findPreference(KEY_DEADZONE);
            var prefs = deadzone.getSharedPreferences();
            prefs.edit().remove(KEY_DEADZONE).commit();
            deadzone.onSetInitialValue(5);
            assertEquals(5, deadzone.getProgress());
            prefs.edit().putInt(KEY_DEADZONE, 9).commit();
            deadzone.onSetInitialValue(null);
            assertEquals(9, deadzone.getProgress());
        }
    }

    @Test public void appSettingsAreFlatAndLanguageIsFirst() {
        try (var host = Robolectric.buildActivity(StreamSettings.class).setup()) {
            StreamSettings screen = host.get();
            idle();
            screen.findViewById(R.id.vibeSecAllPrefsHeader).performClick();
            idle();
            StreamSettingsFragment fragment = (StreamSettingsFragment)
                    screen.getSupportFragmentManager().findFragmentById(R.id.stream_settings);
            assertNotNull(fragment);
            PreferenceScreen root = fragment.getPreferenceScreen();
            Preference first = null;
            for (int i = 0; i < root.getPreferenceCount(); i++) {
                Preference row = root.getPreference(i);
                if (!row.isVisible()) continue;
                assertFalse(row instanceof PreferenceGroup);
                if (first == null) first = row;
            }
            assertNotNull(first);
            assertEquals(KEY_LANGUAGE, first.getKey());
            assertSame(first, fragment.findPreference(KEY_LANGUAGE));
            assertTrue(fragment.findPreference(KEY_FULL_SCREEN).isVisible());
            assertTrue(fragment.findPreference(KEY_DEBUG_INFO).isVisible());
            assertOnlyDrawerKeysVisible(fragment);
            screen.findViewById(R.id.vibeMoreInput).performClick();
            idle();
            assertFalse(first.isVisible());
            assertTrue(fragment.findPreference(KEY_RIGHT_ALT_AS_META).isVisible());
            assertOnlyDrawerKeysVisible(fragment);
            screen.findViewById(R.id.vibeSecAllPrefsHeader).performClick();
            idle();
            assertTrue(first.isVisible());
            assertOnlyDrawerKeysVisible(fragment);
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
            assertTrue(((PillSwitchView) screen.findViewById(R.id.vibeSwitchAutoClipboard)).isChecked());
            assertEquals("远程控制其他设备默认设置", ((TextView)screen.findViewById(R.id.streamSettingsHeading)).getText().toString());
            assertEquals(View.GONE, screen.findViewById(R.id.stream_settings).getVisibility());
            screen.findViewById(R.id.vibeMoreVideo).performClick();
            idle();
            assertTrue(fragment.findPreference(KEY_LOW_LATENCY_FRAME_BALANCE).isVisible());
            assertTrue(fragment.findPreference(KEY_ULTRA_LOW_LATENCY).isVisible());
            assertTrue(fragment.findPreference(KEY_FORCE_TIGHT_THRESHOLDS).isVisible());
            assertFalse(fragment.findPreference(KEY_ENFORCE_DISPLAY_MODE).isVisible());
            assertTrue(fragment.findPreference(KEY_FULL_EX_DISPLAY).isVisible());
            assertTrue(fragment.findPreference(KEY_AUTO_ORIENTATION).isVisible());
            assertOnlyDrawerKeysVisible(fragment);

            // Audit Input drawer
            screen.findViewById(R.id.vibeMoreInput).performClick();
            idle();
            assertFalse(fragment.findPreference(KEY_FULL_EX_DISPLAY).isVisible());
            assertTrue(fragment.findPreference(KEY_RIGHT_ALT_AS_META).isVisible());
            assertTrue(fragment.findPreference(KEY_IGNORE_SYNTH_EVENTS).isVisible());
            assertTrue(fragment.findPreference(KEY_TRACKPAD_SENSITIVITY_X).isVisible());
            assertTrue(fragment.findPreference(KEY_RIGHT_ALT_AS_META).getTitle().toString().contains("右 Alt"));
            assertOnlyDrawerKeysVisible(fragment);

            // Audit Special keys & virtual gamepad drawer
            screen.findViewById(R.id.vibeMoreKeys).performClick();
            idle();
            assertTrue(fragment.findPreference(KEY_KEYBOARD_SCHEME).isVisible());
            assertTrue(fragment.findPreference(KEY_IMPORT_KEYBOARD_FILE).isVisible());
            assertTrue(fragment.findPreference(KEY_EXPORT_KEYBOARD_FILE).isVisible());
            assertEquals(View.VISIBLE, screen.findViewById(R.id.stream_settings).getVisibility());
            assertOnlyDrawerKeysVisible(fragment);

            // Audit Physical gamepads drawer
            screen.findViewById(R.id.vibeMoreGamepad).performClick();
            idle();
            assertTrue(fragment.findPreference(KEY_DEADZONE).isVisible());
            assertOnlyDrawerKeysVisible(fragment);

            // App settings and diagnostics belong to the controller.
            screen.findViewById(R.id.vibeSecAllPrefsHeader).performClick();
            idle();
            assertTrue(fragment.findPreference(KEY_FULL_SCREEN).isVisible());
            assertTrue(fragment.findPreference(KEY_DEBUG_INFO).isVisible());
            assertOnlyDrawerKeysVisible(fragment);
            for (String key : new String[] { "option_follow_update", "option_software_release",
                    "checkbox_small_icon_mode", "checkbox_remember_zoom_pan", "checkbox_enable_quit_dialog",
                    "checkbox_enable_floating_button", "checkbox_show_overlay_zoom_toggle_button" }) {
                assertNull(key, fragment.findPreference(key));
            }
            assertNull(fragment.findPreference("checkbox_resume_without_confirm"));
            assertNull(fragment.findPreference("pref_easytier_launcher"));
            for (String key : UnifiedControllerSettings.HOME_KEYS) {
                Preference option = fragment.findPreference(key);
                if (option != null) assertFalse(key, option.isVisible());
            }
            screen.findViewById(R.id.vibeSecAllPrefsHeader).performClick();
            assertEquals(View.GONE, screen.findViewById(R.id.stream_settings).getVisibility());
        }
    }

    @Test public void emptyDrawerLinksAreSuppressedWhenSectionHasNoVisiblePrefs() {
        try (var host = Robolectric.buildActivity(StreamSettings.class).setup()) {
            StreamSettings screen = host.get();
            idle();
            StreamSettingsFragment fragment = (StreamSettingsFragment)
                    screen.getSupportFragmentManager().findFragmentById(R.id.stream_settings);
            assertNotNull(fragment);

            assertEquals(View.VISIBLE, screen.findViewById(R.id.vibeMoreVideo).getVisibility());
            assertEquals(View.VISIBLE, screen.findViewById(R.id.vibeMoreGamepad).getVisibility());

            // Open gamepad drawer, then simulate capability/device filtering emptying it while DISPLAY remains populated
            screen.findViewById(R.id.vibeMoreGamepad).performClick();
            idle();
            assertEquals(View.VISIBLE, screen.findViewById(R.id.stream_settings).getVisibility());

            PreferenceGroup gamepadCategory = fragment.findPreference("category_gamepad_settings");
            assertNotNull(gamepadCategory);
            fragment.getPreferenceScreen().removePreference(gamepadCategory);
            screen.onPreferencesInitialized();
            idle();

            assertFalse(fragment.sections.contains(StreamSettingsSections.EXTERNAL));
            assertTrue(fragment.sections.contains(StreamSettingsSections.DISPLAY));
            assertEquals(View.GONE, screen.findViewById(R.id.vibeMoreGamepad).getVisibility());
            assertEquals(View.GONE, screen.findViewById(R.id.stream_settings).getVisibility());
            assertEquals(View.VISIBLE, screen.findViewById(R.id.vibeMoreVideo).getVisibility());
        }
    }

    @Test public void togglingDrawersPreservesParentNestedScrollPosition() {
        try (var host = Robolectric.buildActivity(StreamSettings.class).setup()) {
            StreamSettings screen = host.get();
            idle();
            NestedScrollView scrollView = findParentScrollView(screen.findViewById(R.id.vibeStreamSettingsContainer));
            assertNotNull(scrollView);

            scrollView.measure(View.MeasureSpec.makeMeasureSpec(900, View.MeasureSpec.EXACTLY),
                    View.MeasureSpec.makeMeasureSpec(360, View.MeasureSpec.EXACTLY));
            scrollView.layout(0, 0, 900, 360);
            scrollView.scrollTo(0, 320);
            int initialScroll = scrollView.getScrollY();
            assertTrue(initialScroll > 0);

            screen.findViewById(R.id.vibeMoreVideo).performClick();
            idle();
            assertEquals(initialScroll, scrollView.getScrollY());

            screen.findViewById(R.id.vibeMoreInput).performClick();
            idle();
            assertEquals(initialScroll, scrollView.getScrollY());

            screen.findViewById(R.id.vibeSecAllPrefsHeader).performClick();
            idle();
            assertEquals(initialScroll, scrollView.getScrollY());

            screen.findViewById(R.id.vibeSecAllPrefsHeader).performClick();
            idle();
            assertEquals(initialScroll, scrollView.getScrollY());
        }
    }
}

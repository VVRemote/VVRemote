package com.limelight.preferences;

import android.app.Activity;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.os.Build;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.view.ViewParent;
import android.widget.LinearLayout;
import android.widget.TextView;

import androidx.core.content.ContextCompat;
import androidx.core.widget.NestedScrollView;
import androidx.preference.Preference;
import androidx.preference.PreferenceGroup;
import androidx.preference.PreferenceManager;
import androidx.recyclerview.widget.RecyclerView;

import com.limelight.R;
import com.limelight.profiles.DeviceStreamSettings;
import com.limelight.utils.ServerHelper;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.HashMap;
import java.util.HashSet;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;
import static com.limelight.preferences.StreamPrefContract.*;

/**
 * One AndroidX preference tree, moved to the expanded group. Filtering the same
 * objects preserves platform capability checks, dependencies and dialog state.
 */
final class StreamSettingsSections {
    static final int APP = 0, DISPLAY = 1, INPUT = 2, BUTTONS = 3, EXTERNAL = 4, LEGACY = 5;
    private static final int NONE = -1;
    private final Activity activity;
    private final VibeStreamSettingsCardsHelper.FragmentProvider provider;
    private final View container;
    private final ViewGroup home;
    private final Map<Integer,TextView> links = new LinkedHashMap<>();
    private int open = NONE;

    StreamSettingsSections(Activity activity, VibeStreamSettingsCardsHelper.FragmentProvider provider) {
        this.activity = activity;
        this.provider = provider;
        container = activity.findViewById(R.id.stream_settings);
        home = (ViewGroup)container.getParent();
    }

    static boolean supportsForcedRate(Activity activity) {
        return Build.VERSION.SDK_INT >= Build.VERSION_CODES.S && (
                activity.getPackageManager().hasSystemFeature(PackageManager.FEATURE_LEANBACK)
                        || ServerHelper.getSecondaryDisplay(activity) != null);
    }

    static final class Index {
        private static final Map<String, Integer> EVERYDAY_SECTIONS;
        static final Set<String> LEGACY_KEYS = Collections.unmodifiableSet(new HashSet<>(Arrays.asList(
                KEY_ENABLE_SOPS,
                KEY_RENDER_MODE,
                KEY_PARALLAX_DEPTH,
                KEY_CONVERGENCE_RATIO,
                KEY_BALANCE_SHIFT,
                KEY_LOW_LATENCY_FRAME_BALANCE,
                KEY_ULTRA_LOW_LATENCY,
                KEY_FORCE_TIGHT_THRESHOLDS,
                KEY_DEBUG_INFO
        )));

        static {
            Map<String, Integer> m = new HashMap<>(96);
            // Curated everyday Display & playback options
            allow(m, DISPLAY,
                    KEY_AUTO_ORIENTATION, KEY_AUTO_INVERT_VIDEO_RES, KEY_ALIGN_DISPLAY_TOP_CENTER,
                    KEY_RESOLUTION_SCALE_FACTOR, KEY_ENFORCE_DISPLAY_MODE, KEY_FULL_EX_DISPLAY,
                    KEY_UNLOCK_FPS, KEY_REDUCE_REFRESH_RATE, KEY_FULL_RANGE);
            // Curated everyday Mouse, keyboard & touch options
            allow(m, INPUT,
                    KEY_MOUSE_NAV_BUTTONS, KEY_ABSOLUTE_MOUSE_MODE,
                    KEY_TRACKPAD_SENSITIVITY_X, KEY_TRACKPAD_SENSITIVITY_Y,
                    KEY_TRACKPAD_DRAG_VIBRATION, KEY_TRACKPAD_DRAG_THRESHOLD, KEY_TRACKPAD_SWAP_AXIS,
                    KEY_FORCE_QWERTY, KEY_BACK_AS_META, KEY_RIGHT_ALT_AS_META, KEY_BACK_AS_GUIDE,
                    KEY_IGNORE_SYNTH_EVENTS, KEY_ENABLE_COMMIT_TEXT,
                    KEY_ENABLE_TOUCH_SENSITIVITY, KEY_GLOBAL_TOUCH_SENSITIVITY, KEY_AUTO_TOUCH_SENSITIVITY,
                    KEY_TOUCH_SENSITIVITY_X, KEY_TOUCH_SENSITIVITY_Y);
            // Curated everyday Special keys & virtual gamepad layout options
            allow(m, BUTTONS,
                    KEY_KEYBOARD_OPACITY, KEY_KEYBOARD_AUTOFIT_DISABLED,
                    KEY_KEYBOARD_HEIGHT, KEY_KEYBOARD_WIDTH, KEY_KEYBOARD_ALIGN_MODE,
                    KEY_STICKY_MODIFIER_KEY,
                    KEY_HIDE_OSC_WHEN_GAMEPAD, KEY_OSC_STYLE_OFFICIAL, KEY_ONLY_L3_R3,
                    KEY_SHOW_GUIDE_BUTTON, KEY_OSC_OPACITY, KEY_FREE_ANALOG_STICK,
                    KEY_FREE_ANALOG_STICK_OPACITY, KEY_RESET_OSC_PREF,
                    KEY_ENABLE_KEYBOARD, KEY_CLEAR_DEFAULT_EXTRA_KEYS, KEY_KEYBOARD_SCHEME,
                    KEY_KEYBOARD_SQUARE, KEY_RESET_KEYBOARD_PREF,
                    KEY_IMPORT_KEYBOARD_FILE, KEY_EXPORT_KEYBOARD_FILE, KEY_HELP_CUSTOM_KEYS);
            // Curated everyday Physical gamepad options
            allow(m, EXTERNAL,
                    KEY_DEADZONE, KEY_USB_DRIVER, KEY_USB_BIND_ALL,
                    KEY_MOUSE_EMULATION, KEY_ANALOG_SCROLLING, KEY_FLIP_FACE_BUTTONS,
                    KEY_GAMEPAD_TOUCHPAD_AS_MOUSE, KEY_GAMEPAD_MOTION_SENSORS,
                    KEY_GAMEPAD_MOTION_FALLBACK, KEY_FORCE_DEVICE_MOTION,
                    KEY_ENABLE_JOYCON_FIX, KEY_GAMEPAD_BATTERY_REPORT,
                    KEY_ENABLE_RUMBLE, KEY_VIBRATE_FALLBACK, KEY_ENABLE_DEVICE_RUMBLE,
                    KEY_VIBRATE_FALLBACK_STRENGTH);
            // Curated everyday Interface & app options
            allow(m, APP,
                    KEY_LANGUAGE, KEY_FULL_SCREEN, KEY_DISABLE_WARNINGS,
                    KEY_POST_STREAM_TOAST, KEY_ENABLE_PIP);
            EVERYDAY_SECTIONS = Collections.unmodifiableMap(m);
        }

        private static void allow(Map<String, Integer> map, int section, String... keys) {
            for (String key : keys) map.put(key, section);
        }

        static boolean isCuratedEverydayKey(String key) {
            return key != null && EVERYDAY_SECTIONS.containsKey(key);
        }

        static boolean isLegacyDeveloperKey(String key) {
            return key != null && LEGACY_KEYS.contains(key);
        }

        static boolean isAllowedKey(String key, boolean localDevice) {
            return isCuratedEverydayKey(key) || (!localDevice && isLegacyDeveloperKey(key));
        }

        private final Map<PreferenceGroup,Map<Preference,Integer>> rows = new LinkedHashMap<>();
        private final List<Preference> appRows = new ArrayList<>();
        private boolean developerEnabled;

        Index(StreamSettingsFragment fragment) {
            Activity owner = fragment.requireActivity();
            boolean local = DeviceStreamSettings.deviceId(owner) != null;
            PreferenceGroup screen = fragment.getPreferenceScreen();
            for (int i=0; i<screen.getPreferenceCount(); i++) {
                Preference child = screen.getPreference(i);
                if (!(child instanceof PreferenceGroup)) {
                    child.setVisible(false);
                    continue;
                }
                if (!child.isVisible()) continue;
                PreferenceGroup group = (PreferenceGroup) child;
                group.setInitialExpandedChildrenCount(Integer.MAX_VALUE);
                if ("category_advanced_settings".equals(group.getKey())) group.setTitle(R.string.settings_section_display);
                if ("category_gamepad_settings".equals(group.getKey())) group.setTitle(R.string.settings_section_controller);
                if ("category_input_settings".equals(group.getKey())) group.setTitle(R.string.settings_section_keyboard);
                if ("category_video_settings".equals(group.getKey())) group.setTitle(R.string.settings_section_video);
                Map<Preference,Integer> entries = new LinkedHashMap<>();
                for (int n=0; n<group.getPreferenceCount(); ++n) {
                    Preference option = group.getPreference(n);
                    if (!option.isVisible()) continue;
                    String key = option.getKey();
                    if ((KEY_ENFORCE_DISPLAY_MODE.equals(key) && !supportsForcedRate(owner))
                            || (KEY_FULL_EX_DISPLAY.equals(key) && Build.VERSION.SDK_INT < 26)) {
                        option.setVisible(false);
                        continue;
                    }
                    int destination = section(key, local);
                    if (destination == NONE) {
                        option.setVisible(false);
                        continue;
                    }
                    if (KEY_ENABLE_TOUCH_SENSITIVITY.equals(key)) option.setTitle(R.string.settings_touch_action);
                    if (destination == APP) {
                        if (KEY_LANGUAGE.equals(key)) appRows.add(0, option);
                        else appRows.add(option);
                    } else {
                        entries.put(option, destination);
                    }
                }
                rows.put(group, entries);
            }
            // Keep the original controls and dependencies, without the category headings.
            int order = 0;
            for (Preference option : appRows) {
                option.getParent().removePreference(option);
                option.setOrder(order++);
                screen.addPreference(option);
            }
            hideAll();
        }

        private static int section(String key, boolean localDevice) {
            if (key == null) return NONE;
            Integer everyday = EVERYDAY_SECTIONS.get(key);
            if (everyday != null) return everyday;
            if (!localDevice && LEGACY_KEYS.contains(key)) return LEGACY;
            return NONE;
        }

        void setDeveloperEnabled(boolean enabled) {
            this.developerEnabled = enabled;
        }

        boolean contains(int section) {
            if (section == LEGACY && !developerEnabled) return false;
            if (section == APP) return !appRows.isEmpty();
            for (Map.Entry<PreferenceGroup,Map<Preference,Integer>> page : rows.entrySet()) {
                if (page.getKey().getParent() != null && page.getValue().containsValue(section)) return true;
            }
            return false;
        }

        void hideAll() {
            for (Preference option : appRows) option.setVisible(false);
            for (Map.Entry<PreferenceGroup,Map<Preference,Integer>> page : rows.entrySet()) {
                for (Preference option : page.getValue().keySet()) option.setVisible(false);
                page.getKey().setVisible(false);
            }
        }
        void show(int section) {
            if (section == LEGACY && !developerEnabled) {
                hideAll();
                return;
            }
            for (Preference option : appRows) option.setVisible(section == APP);
            for (Map.Entry<PreferenceGroup,Map<Preference,Integer>> page : rows.entrySet()) {
                PreferenceGroup group = page.getKey();
                for (Map.Entry<Preference,Integer> row : page.getValue().entrySet())
                    row.getKey().setVisible(row.getValue() == section);
                if ("category_ui_settings".equals(group.getKey())) group.setTitle(section == BUTTONS
                        ? R.string.keyboard_full : R.string.category_ui_settings);
                group.setVisible(page.getValue().containsValue(section));
            }
        }
    }

    void attach() {
        link(DISPLAY, R.id.vibeSecVideoBody,R.id.vibeMoreVideo,R.string.settings_more_video);
        link(INPUT, R.id.vibeSecInputBody,R.id.vibeMoreInput,R.string.settings_more_input);
        link(BUTTONS, R.id.vibeSecInputBody,R.id.vibeMoreKeys,R.string.settings_more_buttons);
        link(EXTERNAL, R.id.vibeSecInputBody,R.id.vibeMoreGamepad,R.string.settings_more_controller);
        if (DeviceStreamSettings.deviceId(activity) == null) {
            TextView legacy = link(LEGACY, home, R.id.vibeMoreLegacy, R.string.settings_more_legacy);
            legacy.setVisibility(View.GONE);
        }
        activity.findViewById(R.id.vibeSecAllPrefsHeader).setOnClickListener(v -> toggle(APP));
        container.setVisibility(View.GONE);
        refresh();
    }

    void refresh() {
        StreamSettingsFragment fragment = provider.get();
        if (fragment == null || !fragment.isAdded() || fragment.sections == null) return;
        boolean globalSettings = DeviceStreamSettings.deviceId(activity) == null;
        SharedPreferences globalPrefs = PreferenceManager.getDefaultSharedPreferences(activity.getApplicationContext());
        boolean developerEnabled = globalSettings && globalPrefs.getBoolean(KEY_SHOW_LEGACY_OPTIONS, false);
        fragment.sections.setDeveloperEnabled(developerEnabled);
        for (Map.Entry<Integer, TextView> item : links.entrySet()) {
            boolean available = fragment.sections.contains(item.getKey());
            item.getValue().setVisibility(available ? View.VISIBLE : View.GONE);
        }
        boolean hasAppRows = fragment.sections.contains(APP);
        if (!globalSettings) {
            home.setVisibility(hasAppRows ? View.VISIBLE : View.GONE);
        } else {
            home.setVisibility(View.VISIBLE);
            View appHeader = activity.findViewById(R.id.vibeSecAllPrefsHeader);
            if (appHeader != null) {
                appHeader.setVisibility(hasAppRows ? View.VISIBLE : View.GONE);
            }
        }
        // Reapply the open drawer after the preference fragment is recreated.
        if (open != NONE && !fragment.sections.contains(open)) collapse(fragment);
        else if (open != NONE) fragment.sections.show(open);
    }

    private TextView link(int section, int parent, int id, int text) {
        return link(section, (LinearLayout) activity.findViewById(parent), id, text);
    }

    private TextView link(int section, ViewGroup group, int id, int text) {
        TextView button = new TextView(activity);
        button.setId(id);
        button.setTag(activity.getString(text));
        button.setText(activity.getString(text) + "  ▾");
        button.setGravity(Gravity.CENTER_VERTICAL);
        button.setTextSize(14);
        button.setMinHeight(Math.round(activity.getResources().getDisplayMetrics().density*48));
        button.setTextColor(ContextCompat.getColor(activity,R.color.vibe_primary));
        button.setFocusable(true);
        button.setOnClickListener(v -> toggle(section));
        group.addView(button,new LinearLayout.LayoutParams(-1,-2));
        links.put(section,button);
        return button;
    }

    private void updateToggleChrome() {
        for (Map.Entry<Integer,TextView> item : links.entrySet()) {
            boolean active = item.getKey() == open;
            TextView row = item.getValue();
            row.setSelected(active);
            row.setText(row.getTag() + (active ? "  ▴" : "  ▾"));
        }
        TextView label = activity.findViewById(R.id.vibeSecAllPrefsToggleText);
        if (label != null) label.setText(open == APP ? R.string.settings_more_close : R.string.settings_more_open);
        View chevron = activity.findViewById(R.id.vibeSecAllPrefsChevron);
        if (chevron != null) chevron.setRotation(open == APP ? 180 : 0);
    }

    private void collapse(StreamSettingsFragment fragment) {
        open = NONE;
        updateToggleChrome();
        container.setVisibility(View.GONE);
        if (fragment != null && fragment.sections != null) {
            fragment.sections.hideAll();
        }
    }

    private void toggle(int section) {
        StreamSettingsFragment fragment = provider.get();
        if (fragment == null || !fragment.isAdded() || fragment.sections == null) return;
        NestedScrollView scrollView = findScrollView(home);
        int savedScrollX = scrollView != null ? scrollView.getScrollX() : 0;
        int savedScrollY = scrollView != null ? scrollView.getScrollY() : 0;
        if (open == section || !fragment.sections.contains(section)) {
            collapse(fragment);
            preserveScroll(scrollView, savedScrollX, savedScrollY);
            return;
        }
        open = section;
        updateToggleChrome();
        container.setVisibility(View.GONE);
        fragment.sections.show(section);
        View anchor = section == APP ? activity.findViewById(R.id.vibeSecAllPrefsHeader) : links.get(section);
        ViewGroup group = section == APP ? home : (ViewGroup) anchor.getParent();
        ViewParent previousParent = container.getParent();
        if (previousParent instanceof ViewGroup) {
            ((ViewGroup) previousParent).removeView(container);
        }
        int insertIndex = anchor != null && anchor.getParent() == group
                ? group.indexOfChild(anchor) + 1
                : group.getChildCount();
        group.addView(container, insertIndex);
        if (fragment.getView() != null) {
            RecyclerView listView = fragment.getListView();
            if (listView != null) listView.setNestedScrollingEnabled(false);
        }
        container.setVisibility(View.VISIBLE);
        preserveScroll(scrollView, savedScrollX, savedScrollY);
    }

    private static NestedScrollView findScrollView(View view) {
        ViewParent parent = view.getParent();
        while (parent != null) {
            if (parent instanceof NestedScrollView) return (NestedScrollView) parent;
            parent = parent.getParent();
        }
        return null;
    }

    private static void preserveScroll(NestedScrollView scrollView, int scrollX, int scrollY) {
        if (scrollView == null) return;
        restoreScroll(scrollView, scrollX, scrollY);
        scrollView.post(() -> restoreScroll(scrollView, scrollX, scrollY));
    }

    private static void restoreScroll(NestedScrollView scrollView, int scrollX, int scrollY) {
        int targetY = Math.max(0, scrollY);
        if (scrollView.getChildCount() > 0 && scrollView.getHeight() > 0) {
            View content = scrollView.getChildAt(0);
            int contentHeight = content.getHeight();
            if (contentHeight > 0) {
                int viewportHeight = scrollView.getHeight()
                        - scrollView.getPaddingTop()
                        - scrollView.getPaddingBottom();
                int maxScroll = Math.max(0, contentHeight - viewportHeight);
                targetY = Math.min(targetY, maxScroll);
            }
        }
        scrollView.scrollTo(scrollX, targetY);
    }
}

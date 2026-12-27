package com.limelight.preferences;

import android.app.Activity;
import android.content.pm.PackageManager;
import android.os.Build;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.LinearLayout;
import android.widget.TextView;

import androidx.core.content.ContextCompat;
import androidx.preference.Preference;
import androidx.preference.PreferenceGroup;
import com.limelight.R;
import com.limelight.utils.ServerHelper;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import static com.limelight.preferences.StreamPrefContract.*;

/**
 * One AndroidX preference tree, moved to the expanded group. Filtering the same
 * objects preserves platform capability checks, dependencies and dialog state.
 */
final class StreamSettingsSections {
    static final int APP = 0, DISPLAY = 1, INPUT = 2, BUTTONS = 3, EXTERNAL = 4;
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
        private final Map<PreferenceGroup,Map<Preference,Integer>> rows = new LinkedHashMap<>();
        private final List<Preference> appRows = new ArrayList<>();

        Index(StreamSettingsFragment fragment) {
            Activity owner = fragment.requireActivity();
            PreferenceGroup screen = fragment.getPreferenceScreen();
            for (int i=0; i<screen.getPreferenceCount(); i++) {
                Preference child = screen.getPreference(i);
                if (!(child instanceof PreferenceGroup) || !child.isVisible()) continue;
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
                    if (KEY_ENABLE_TOUCH_SENSITIVITY.equals(key)) option.setTitle(R.string.settings_touch_action);
                    if (KEY_VIBRATE_KEYBOARD.equals(key)) option.setTitle(R.string.settings_keyboard_haptic);
                    if (KEY_VIBRATE_OSC.equals(key)) option.setTitle(R.string.settings_gamepad_haptic);
                    int destination = section(group.getKey(), key);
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
        }
        private static int section(String group, String key) {
            if (KEY_ENABLE_SOPS.equals(key)) return DISPLAY;
            if (KEY_KEYBOARD_OPACITY.equals(key) || KEY_KEYBOARD_AUTOFIT_DISABLED.equals(key)
                    || KEY_KEYBOARD_HEIGHT.equals(key) || KEY_KEYBOARD_WIDTH.equals(key)
                    || KEY_KEYBOARD_ALIGN_MODE.equals(key) || KEY_STICKY_MODIFIER_KEY.equals(key)
                    || KEY_HELP_CUSTOM_KEYS.equals(key)) return BUTTONS;
            if ("category_video_settings".equals(group) || "category_advanced_settings".equals(group)) return DISPLAY;
            if ("category_gamepad_settings".equals(group)) return EXTERNAL;
            if ("category_onscreen_controls".equals(group) || "category_special_key_layout".equals(group)) return BUTTONS;
            if ("category_touch_sensitivity".equals(group) || "category_input_settings".equals(group)) return INPUT;
            return APP;
        }

        boolean contains(int section) {
            if (section == APP) return !appRows.isEmpty();
            for (Map<Preference,Integer> group : rows.values()) if (group.containsValue(section)) return true;
            return false;
        }
        void show(int section) {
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
        activity.findViewById(R.id.vibeSecAllPrefsHeader).setOnClickListener(v -> toggle(APP));
        container.setVisibility(View.GONE);
    }

    private void link(int section, int parent, int id, int text) {
        LinearLayout group = activity.findViewById(parent);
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
    }

    private void toggle(int section) {
        StreamSettingsFragment fragment = provider.get();
        if (fragment == null || !fragment.isAdded() || fragment.sections == null) return;
        boolean expand = open != section && fragment.sections.contains(section);
        open = expand ? section : NONE;
        for (Map.Entry<Integer,TextView> item : links.entrySet()) {
            boolean active = item.getKey() == open;
            TextView row = item.getValue();
            row.setSelected(active);
            row.setText(row.getTag() + (active ? "  ▴" : "  ▾"));
        }
        TextView label = activity.findViewById(R.id.vibeSecAllPrefsToggleText);
        label.setText(open == APP ? R.string.settings_more_close : R.string.settings_more_open);
        activity.findViewById(R.id.vibeSecAllPrefsChevron).setRotation(open == APP ? 180 : 0);
        container.setVisibility(View.GONE);
        if (!expand) return;
        fragment.sections.show(section);
        TextView link = links.get(section);
        ViewGroup group = section == APP ? home : (ViewGroup)link.getParent();
        ((ViewGroup)container.getParent()).removeView(container);
        group.addView(container, section == APP ? group.getChildCount() : group.indexOfChild(link)+1);
        container.setVisibility(View.VISIBLE);
        container.post(() -> {
            if (fragment.getView() != null && fragment.isAdded()) fragment.getListView().scrollToPosition(0);
        });
    }
}

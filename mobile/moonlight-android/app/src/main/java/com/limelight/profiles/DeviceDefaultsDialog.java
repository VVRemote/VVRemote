package com.limelight.profiles;

import android.content.SharedPreferences;
import android.view.View;
import android.widget.TextView;
import androidx.appcompat.app.AlertDialog;
import androidx.preference.Preference;
import com.limelight.R;
import com.limelight.preferences.StreamSettings;
import com.limelight.preferences.StreamSettingsFragment;
import com.limelight.utils.VibeDialogs;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

import static com.limelight.preferences.StreamPrefContract.*;

/** One list of explicit choices, including controls in collapsed or currently inactive sections. */
final class DeviceDefaultsDialog {
    static void bind(StreamSettings screen, String pc) {
        TextView button = screen.findViewById(R.id.copyStreamDefaults);
        button.setVisibility(View.VISIBLE);
        button.setOnClickListener(v -> show(screen, pc));
        SharedPreferences local = DeviceStreamSettings.storage(screen, pc);
        if (local == null) return;
        button.addOnAttachStateChangeListener(new View.OnAttachStateChangeListener() {
            final SharedPreferences.OnSharedPreferenceChangeListener changed = (prefs, key) -> refresh();
            void refresh() {
                int count = groups(screen, pc).size();
                button.setText(count == 0 ? screen.getString(R.string.device_all_follow)
                        : screen.getString(R.string.device_edit_overrides, count));
            }
            @Override public void onViewAttachedToWindow(View v) {
                local.registerOnSharedPreferenceChangeListener(changed);
                refresh();
            }
            @Override public void onViewDetachedFromWindow(View v) {
                local.unregisterOnSharedPreferenceChangeListener(changed);
            }
        });
    }

    private static String group(String key) {
        switch (key) {
            case KEY_STRETCH_COMPAT: return KEY_VIDEO_SCALE_MODE;
            case KEY_HOST_AUDIO: return KEY_AUDIO_OUTPUT_MODE;
            case KEY_USE_VIRTUAL_DISPLAY: return KEY_HOST_DISPLAY_MODE;
            case KEY_VIBRATE_OSC: return KEY_VIBRATE_KEYBOARD;
            default: return key;
        }
    }

    private static Map<String, List<String>> groups(StreamSettings screen, String pc) {
        Map<String, List<String>> groups = new LinkedHashMap<>();
        for (String key : DeviceStreamSettings.overrides(screen, pc))
            groups.computeIfAbsent(group(key), id -> new ArrayList<>()).add(key);
        return groups;
    }

    private static String label(StreamSettings screen, StreamSettingsFragment fragment, String key) {
        switch (key) {
            case KEY_RESOLUTION: case KEY_FPS: case KEY_BITRATE_KBPS:
            case KEY_P2P_RESOLUTION: case KEY_P2P_FPS: case KEY_P2P_BITRATE_KBPS:
            case KEY_RELAY_RESOLUTION: case KEY_RELAY_FPS: case KEY_RELAY_BITRATE_KBPS:
                int route = KEY_P2P_RESOLUTION.equals(key) || KEY_P2P_FPS.equals(key) || KEY_P2P_BITRATE_KBPS.equals(key)
                        ? R.string.route_tier_p2p
                        : KEY_RELAY_RESOLUTION.equals(key) || KEY_RELAY_FPS.equals(key) || KEY_RELAY_BITRATE_KBPS.equals(key)
                        ? R.string.route_tier_relay : R.string.route_tier_lan;
                int name = KEY_RESOLUTION.equals(key) || KEY_P2P_RESOLUTION.equals(key) || KEY_RELAY_RESOLUTION.equals(key)
                        ? R.string.vibe_settings_res_label
                        : KEY_FPS.equals(key) || KEY_P2P_FPS.equals(key) || KEY_RELAY_FPS.equals(key)
                        ? R.string.vibe_settings_fps_label : R.string.bitrate_short;
                return screen.getString(route) + " · " + screen.getString(name);
            case KEY_EXPERIMENT_REQUESTS: return screen.getString(R.string.advanced_video_experiments);
            case KEY_VSP_HOST_PRIVACY_SCREEN: return screen.getString(R.string.title_vsp_host_privacy_screen);
            case KEY_VIBRATE_KEYBOARD: return screen.getString(R.string.settings_keys_vibration);
            case KEY_HOST_DISPLAY_MODE: return screen.getString(R.string.host_display_title);
            case KEY_AUDIO_OUTPUT_MODE: return screen.getString(R.string.sidebar_vsp_audio_output);
            case KEY_VIDEO_SCALE_MODE: return screen.getString(R.string.title_video_scale_mode);
            case KEY_SWAP_VIRTUAL_BUTTONS: return screen.getString(R.string.settings_swap_mouse);
            case KEY_VIRTUAL_MOUSE_DISABLE_TOUCH: return screen.getString(R.string.sidebar_virtual_mouse_title);
            default:
                Preference row = fragment == null ? null : fragment.findPreference(key);
                return row != null && row.getTitle() != null ? row.getTitle().toString()
                        : screen.getString(R.string.device_other_override);
        }
    }

    private static void show(StreamSettings screen, String pc) {
        Map<String, List<String>> groups = groups(screen, pc);
        if (groups.isEmpty()) {
            VibeDialogs.builder(screen).setTitle(R.string.device_all_follow)
                    .setMessage(R.string.device_follow_explanation)
                    .setPositiveButton(android.R.string.ok, null).show();
            return;
        }
        StreamSettingsFragment fragment = (StreamSettingsFragment)
                screen.getSupportFragmentManager().findFragmentById(R.id.stream_settings);
        List<String> names = new ArrayList<>();
        for (String key : groups.keySet()) names.add(label(screen, fragment, key));
        boolean[] selected = new boolean[names.size()];
        AlertDialog dialog = VibeDialogs.builder(screen)
                .setTitle(R.string.device_follow_choose)
                .setMultiChoiceItems(names.toArray(new String[0]), selected, (d, i, checked) -> selected[i] = checked)
                .setNeutralButton(R.string.vsp_ft_select_all, null)
                .setNegativeButton(android.R.string.cancel, null)
                .setPositiveButton(R.string.device_follow_defaults, (d, which) -> {
                    List<String> keys = new ArrayList<>();
                    int index = 0;
                    for (List<String> options : groups.values()) if (selected[index++]) keys.addAll(options);
                    if (keys.isEmpty()) return;
                    DeviceStreamSettings.follow(screen, pc, keys);
                    screen.recreate();
                }).show();
        dialog.getButton(AlertDialog.BUTTON_NEUTRAL).setOnClickListener(v -> {
            Arrays.fill(selected, true);
            for (int i = 0; i < selected.length; i++) dialog.getListView().setItemChecked(i, true);
        });
    }
}

package com.limelight.preferences;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.Map;

/**
 * Single Source of Truth for preference keys, value types, scopes, defaults, and JSON type coercion.
 * Ensures 100% parity between res/xml/preferences.xml, PreferenceConfiguration, and ProfilesManager.
 */
public final class StreamPrefContract {

    public enum ValType {
        BOOLEAN,
        INT,
        FLOAT,
        LONG,
        STRING,
        ACTION_ONLY
    }

    public enum PrefScope {
        PROFILEABLE,
        GLOBAL_SETTING,
        RUNTIME_STATE
    }

    public static final class PrefSpec {
        public final String key;
        public final ValType type;
        public final PrefScope scope;
        public final Object defaultValue;

        PrefSpec(@NonNull String key, @NonNull ValType type, @NonNull PrefScope scope, @Nullable Object defaultValue) {
            this.key = key;
            this.type = type;
            this.scope = scope;
            this.defaultValue = defaultValue;
        }
    }

    // Canonical keys matching res/xml/preferences.xml
    public static final String KEY_RESOLUTION = "list_resolution";
    public static final String KEY_FPS = "list_fps";
    public static final String FOLLOW_HOST = "host";
    public static final String FOLLOW_LAN = "lan";
    public static final String KEY_BITRATE_KBPS = "seekbar_bitrate_kbps";
    public static final String KEY_P2P_RESOLUTION = "vsp_p2p_resolution";
    public static final String KEY_P2P_FPS = "vsp_p2p_fps";
    public static final String KEY_P2P_BITRATE_KBPS = "vsp_p2p_bitrate_kbps";
    public static final String KEY_RELAY_RESOLUTION = "vsp_relay_resolution";
    public static final String KEY_RELAY_FPS = "vsp_relay_fps";
    public static final String KEY_RELAY_BITRATE_KBPS = "vsp_relay_bitrate_kbps";
    public static final String KEY_FRAME_PACING = "frame_pacing";
    public static final String KEY_LOW_LATENCY_FRAME_BALANCE = "pref_low_latency_frame_balance";
    public static final String KEY_ULTRA_LOW_LATENCY = "checkbox_ultra_low_latency";
    public static final String KEY_FORCE_TIGHT_THRESHOLDS = "checkbox_forceTightThresholds";
    public static final String KEY_USE_VIRTUAL_DISPLAY = "checkbox_use_virtual_display";
    public static final String KEY_VIRTUAL_DISPLAY_SECONDARY = "checkbox_virtual_display_secondary";
    public static final String KEY_HOST_DISPLAY_MODE = "list_host_display_mode";
    public static final String KEY_HOST_SCALE_BY_DEVICE = "host_scale_by_device";
    public static final String KEY_STRETCH_COMPAT = "checkbox_stretch_compat";
    public static final String KEY_AUTO_ORIENTATION = "checkbox_auto_orientation";
    public static final String KEY_AUTO_INVERT_VIDEO_RES = "checkbox_auto_invert_video_resolution";
    public static final String KEY_ALIGN_DISPLAY_TOP_CENTER = "checkbox_enable_view_top_center";
    public static final String KEY_RESOLUTION_SCALE_FACTOR = "seekbar_resolution_scale_factor";
    public static final String KEY_VIDEO_SCALE_MODE = "list_video_scale_mode";
    public static final String KEY_CUSTOM_RESOLUTION = "edit_diy_w_h";
    public static final String KEY_CUSTOM_REFRESH_RATE = "custom_refresh_rate";
    public static final String KEY_ENFORCE_DISPLAY_MODE = "checkbox_enforce_display_mode";
    public static final String KEY_RENDER_MODE = "render_mode_list";
    public static final String KEY_PARALLAX_DEPTH = "parallax_depth";
    public static final String KEY_CONVERGENCE_RATIO = "convergence_ratio";
    public static final String KEY_BALANCE_SHIFT = "balance_shift";
    public static final String KEY_ENABLE_HDR = "checkbox_enable_hdr";
    public static final String KEY_FULL_EX_DISPLAY = "checkbox_enable_fullexdisplay";

    public static final String KEY_AUDIO_CONFIG = "list_audio_config";
    public static final String KEY_ENABLE_AUDIO_FX = "checkbox_enable_audiofx";

    public static final String KEY_DEADZONE = "seekbar_deadzone";
    public static final String KEY_MULTI_CONTROLLER = "checkbox_multi_controller";
    public static final String KEY_USB_DRIVER = "checkbox_usb_driver";
    public static final String KEY_USB_BIND_ALL = "checkbox_usb_bind_all";
    public static final String KEY_MOUSE_EMULATION = "checkbox_mouse_emulation";
    public static final String KEY_ANALOG_SCROLLING = "analog_scrolling";
    public static final String KEY_FLIP_FACE_BUTTONS = "checkbox_flip_face_buttons";
    public static final String KEY_GAMEPAD_TOUCHPAD_AS_MOUSE = "checkbox_gamepad_touchpad_as_mouse";
    public static final String KEY_GAMEPAD_MOTION_SENSORS = "checkbox_gamepad_motion_sensors";
    public static final String KEY_GAMEPAD_MOTION_FALLBACK = "checkbox_gamepad_motion_fallback";
    public static final String KEY_FORCE_DEVICE_MOTION = "checkbox_force_device_motion";
    public static final String KEY_ENABLE_JOYCON_FIX = "checkbox_enable_joyconfix";
    public static final String LEGACY_KEY_JOYCON_FIX = "checkbox_joycon_fix";
    public static final String KEY_GAMEPAD_BATTERY_REPORT = "checkbox_gamepad_enable_battery_report";
    public static final String KEY_ENABLE_RUMBLE = "checkbox_enable_rumble";
    public static final String KEY_VIBRATE_FALLBACK = "checkbox_vibrate_fallback";
    public static final String KEY_ENABLE_DEVICE_RUMBLE = "checkbox_enable_device_rumble";
    public static final String KEY_VIBRATE_FALLBACK_STRENGTH = "seekbar_vibrate_fallback_strength";

    public static final String KEY_DIRECT_TOUCH = "checkbox_direct_touch";
    public static final String KEY_VIRTUAL_MOUSE = "checkbox_virtual_mouse";
    public static final String KEY_VIRTUAL_MOUSE_DISABLE_TOUCH = "checkbox_virtual_mouse_disable_touch";
    public static final String KEY_SWAP_VIRTUAL_BUTTONS = "checkbox_swap_virtual_buttons";
    public static final String KEY_MOUSE_LOCAL_CURSOR = "checkbox_mouse_local_cursor";
    public static final String KEY_MULTI_TOUCH_GESTURES = "checkbox_multi_touch_gestures";
    public static final String KEY_MOUSE_NAV_BUTTONS = "checkbox_mouse_nav_buttons";
    public static final String KEY_ABSOLUTE_MOUSE_MODE = "checkbox_absolute_mouse_mode";
    public static final String KEY_TRACKPAD_SENSITIVITY_X = "seekbar_trackpad_sensitivity_x";
    public static final String KEY_TRACKPAD_SENSITIVITY_Y = "seekbar_trackpad_sensitivity_y";
    public static final String KEY_TRACKPAD_DRAG_VIBRATION = "checkbox_trackpad_drag_drop_vibration";
    public static final String KEY_TRACKPAD_DRAG_THRESHOLD = "seekbar_trackpad_drag_drop_threshold";
    public static final String KEY_TRACKPAD_SWAP_AXIS = "checkbox_trackpad_swap_axis";
    public static final String KEY_FORCE_QWERTY = "checkbox_force_qwerty";
    public static final String KEY_BACK_AS_META = "checkbox_back_as_meta";
    public static final String KEY_RIGHT_ALT_AS_META = "checkbox_right_alt_as_meta";
    public static final String KEY_BACK_AS_GUIDE = "checkbox_back_as_guide";
    public static final String KEY_IGNORE_SYNTH_EVENTS = "checkbox_ignore_synth_events";
    public static final String KEY_ENABLE_COMMIT_TEXT = "checkbox_enable_commit_text";

    public static final String KEY_ENABLE_SOPS = "checkbox_enable_sops";
    public static final String KEY_HOST_AUDIO = "checkbox_host_audio";
    public static final String KEY_AUDIO_OUTPUT_MODE = "vsp_audio_output_mode";

    public static final String KEY_SMART_CLIPBOARD_SYNC = "checkbox_smart_clipboard_sync";
    public static final String KEY_SMART_CLIPBOARD_TOAST = "checkbox_smart_clipboard_sync_toast";
    public static final String KEY_HIDE_CLIPBOARD_CONTENT = "checkbox_hide_clipboard_content";

    public static final String KEY_KEEP_STREAM_IN_BACKGROUND = "checkbox_keep_stream_in_background";
    public static final String KEY_ENABLE_QUIT_DIALOG = "checkbox_enable_quit_dialog";
    public static final String KEY_ENABLE_FLOATING_BUTTON = "checkbox_enable_floating_button";
    public static final String KEY_FULL_SCREEN = "checkbox_full_screen";
    public static final String KEY_KEYBOARD_OPACITY = "seekbar_keyboard_axi_opacity";
    public static final String KEY_KEYBOARD_AUTOFIT_DISABLED = "onscreen_keyboard_autofit";
    public static final String KEY_KEYBOARD_HEIGHT = "seekbar_onscreen_keyboard_height";
    public static final String KEY_KEYBOARD_WIDTH = "seekbar_onscreen_keyboard_width";
    public static final String KEY_KEYBOARD_ALIGN_MODE = "list_onscreen_keyboard_align_mode";
    public static final String KEY_STICKY_MODIFIER_KEY = "checkbox_enable_sticky_modifier_key_virtual_keyboard";
    public static final String KEY_DISABLE_WARNINGS = "checkbox_disable_warnings";
    public static final String KEY_SHOW_OVERLAY_ZOOM_BUTTON = "checkbox_show_overlay_zoom_toggle_button";
    public static final String KEY_REMEMBER_ZOOM_PAN = "checkbox_remember_zoom_pan";
    public static final String KEY_POST_STREAM_TOAST = "checkbox_enable_post_stream_toast";
    public static final String KEY_SMALL_ICON_MODE = "checkbox_small_icon_mode";
    public static final String KEY_ENABLE_PIP = "checkbox_enable_pip";

    public static final String KEY_SHOW_OSC = "checkbox_show_onscreen_controls";
    public static final String KEY_HIDE_OSC_WHEN_GAMEPAD = "checkbox_hide_osc_when_has_gamepad";
    public static final String KEY_OSC_STYLE_OFFICIAL = "checkbox_onscreen_style_official";
    public static final String KEY_VIBRATE_OSC = "checkbox_vibrate_osc";
    public static final String KEY_ONLY_L3_R3 = "checkbox_only_show_L3R3";
    public static final String KEY_SHOW_GUIDE_BUTTON = "checkbox_show_guide_button";
    public static final String KEY_OSC_OPACITY = "seekbar_osc_opacity";
    public static final String KEY_FREE_ANALOG_STICK = "checkbox_enable_analog_stick_new";
    public static final String KEY_FREE_ANALOG_STICK_OPACITY = "seekbar_osc_free_analog_stick_opacity";
    public static final String KEY_RESET_OSC_PREF = "option_reset_osc_preference";

    public static final String KEY_ENABLE_KEYBOARD = "checkbox_enable_keyboard";
    public static final String KEY_CLEAR_DEFAULT_EXTRA_KEYS = "checkbox_enable_clear_default_special_button";
    public static final String KEY_VIBRATE_KEYBOARD = "checkbox_vibrate_keyboard";
    public static final String KEY_KEYBOARD_SCHEME = "keyboard_axi_list";
    public static final String KEY_KEYBOARD_SQUARE = "checkbox_enable_keyboard_square";
    public static final String KEY_RESET_KEYBOARD_PREF = "option_reset_osc";
    public static final String KEY_IMPORT_KEYBOARD_FILE = "import_keyboard_file";
    public static final String KEY_EXPORT_KEYBOARD_FILE = "export_keyboard_file";

    public static final String KEY_ENABLE_TOUCH_SENSITIVITY = "checkbox_enable_touch_sensitivity";
    public static final String KEY_GLOBAL_TOUCH_SENSITIVITY = "checkbox_enable_global_touch_sensitivity";
    public static final String KEY_AUTO_TOUCH_SENSITIVITY = "checkbox_enable_touch_sensitivity_rotation_auto";
    public static final String KEY_TOUCH_SENSITIVITY_X = "seekbar_touch_sensitivity_opacity_x";
    public static final String KEY_TOUCH_SENSITIVITY_Y = "seekbar_touch_sensitivity_opacity_y";

    public static final String KEY_ENABLE_PERF_OVERLAY = "checkbox_enable_perf_overlay";
    public static final String KEY_ENABLE_PERF_OVERLAY_LITE = "checkbox_enable_perf_overlay_lite";
    public static final String KEY_ENABLE_PERF_OVERLAY_DIALOG = "checkbox_enable_perf_overlay_lite_dialog";
    public static final String KEY_ENABLE_PERF_OVERLAY_BOTTOM = "checkbox_enable_perf_overlay_bottom";
    public static final String KEY_ENABLE_PERF_LOGGING = "checkbox_enable_perf_logging";
    public static final String KEY_SHARE_PERF_LOGS = "share_performance_logs";

    public static final String KEY_VIDEO_FORMAT = "video_format";
    public static final String KEY_UNLOCK_FPS = "checkbox_unlock_fps";
    public static final String KEY_REDUCE_REFRESH_RATE = "checkbox_reduce_refresh_rate";
    public static final String KEY_FULL_RANGE = "checkbox_full_range";
    public static final String KEY_VSP_QUIC_TRANSPORT = "checkbox_vsp_quic_transport";
    // Reserved for negotiated decoder selection, no longer an experimental preference.
    public static final int CODEC_NEGOTIATION_BIT = 1 << 4;
    public static final String KEY_EXPERIMENT_REQUESTS = "vsp_experiment_requests";
    public static final String KEY_VSP_LOCAL_HW_CURSOR = "checkbox_vsp_local_hw_cursor";
    public static final String KEY_VSP_DUPLEX_MIC = "checkbox_vsp_duplex_mic";
    public static final String KEY_VSP_HOST_PRIVACY_CURTAIN = "checkbox_vsp_host_privacy_curtain";
    public static final String KEY_VSP_HOST_PRIVACY_SCREEN = "checkbox_vsp_host_privacy_screen";

    public static final String KEY_LANGUAGE = "list_languages";
    public static final String KEY_IMPORT_SPECIAL_BUTTON_FILE = "import_special_button_file";
    public static final String KEY_HELP_CUSTOM_KEYS = "option_help_custom_keys";
    public static final String KEY_DEBUG_INFO = "pref_debug_info";
    public static final String KEY_SOFTWARE_RELEASE = "option_software_release";
    public static final String KEY_FOLLOW_UPDATE = "option_follow_update";
    public static final String KEY_AUTO_CHECK_UPDATES = "checkbox_auto_check_updates";
    public static final String KEY_UPDATE_PREVIEWS = "include_preview_updates";
    public static final String KEY_IGNORED_UPDATE_VERSION = "ignored_update_build";
    public static final String KEY_LAST_UPDATE_CHECK_MS = "last_update_check_epoch_ms";

    // Stored runtime state is separate from the values copied to a new device.
    public static final String KEY_ZOOM_SCALE = "number_zoom_scale";
    public static final String KEY_PAN_OFFSET_X = "number_pan_offset_x";
    public static final String KEY_PAN_OFFSET_Y = "number_pan_offset_y";
    public static final String KEY_PREV_NOTIFIED_VERSION = "prev_notified_version";
    public static final String KEY_ASKED_KEEPALIVE_NOTIF_PERM = "asked_keepalive_notif_perm";
    public static final String KEY_ASKED_NEARBY_WIFI = "asked_nearby_wifi";
    public static final String PREFS_VIBE_UI = "vibe_ui_prefs";
    public static final String KEY_VIBE_NIGHT_MODE = "night_mode";
    public static final String PREFS_DECODER_TOMBSTONE = "DecoderTombstone";
    public static final String KEY_TOMBSTONE_CRASH_COUNT = "CrashCount";
    public static final String KEY_TOMBSTONE_LAST_NOTIFIED = "LastNotifiedCrashCount";

    // Legacy migration keys
    public static final String LEGACY_KEY_METERED_BITRATE = "seekbar_metered_bitrate_kbps";
    public static final String LEGACY_KEY_BITRATE = "seekbar_bitrate";
    public static final String LEGACY_KEY_RES_FPS = "list_resolution_fps";
    public static final String LEGACY_KEY_51_SURROUND = "checkbox_51_surround";
    public static final String LEGACY_KEY_STRETCH_VIDEO = "checkbox_stretch_video";
    public static final String LEGACY_KEY_ENFORCE_REFRESH = "checkbox_enforce_refresh_rate";
    public static final String LEGACY_KEY_DISABLE_FRAME_DROP = "checkbox_disable_frame_drop";

    private static final Map<String, PrefSpec> REGISTRY;

    static {
        Map<String, PrefSpec> m = new LinkedHashMap<>(128);
        // Video
        reg(m, KEY_RESOLUTION, ValType.STRING, PrefScope.PROFILEABLE, "1280x720");
        reg(m, KEY_FPS, ValType.STRING, PrefScope.PROFILEABLE, "60");
        reg(m, KEY_BITRATE_KBPS, ValType.INT, PrefScope.PROFILEABLE, 0);
        reg(m, KEY_P2P_RESOLUTION, ValType.STRING, PrefScope.PROFILEABLE, FOLLOW_LAN);
        reg(m, KEY_P2P_FPS, ValType.STRING, PrefScope.PROFILEABLE, FOLLOW_LAN);
        reg(m, KEY_P2P_BITRATE_KBPS, ValType.INT, PrefScope.PROFILEABLE, 0);
        reg(m, KEY_RELAY_RESOLUTION, ValType.STRING, PrefScope.PROFILEABLE, FOLLOW_LAN);
        reg(m, KEY_RELAY_FPS, ValType.STRING, PrefScope.PROFILEABLE, FOLLOW_LAN);
        reg(m, KEY_RELAY_BITRATE_KBPS, ValType.INT, PrefScope.PROFILEABLE, 0);
        reg(m, KEY_FRAME_PACING, ValType.STRING, PrefScope.PROFILEABLE, "latency");
        reg(m, KEY_LOW_LATENCY_FRAME_BALANCE, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_ULTRA_LOW_LATENCY, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_FORCE_TIGHT_THRESHOLDS, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_USE_VIRTUAL_DISPLAY, ValType.BOOLEAN, PrefScope.PROFILEABLE, true);
        reg(m, KEY_VIRTUAL_DISPLAY_SECONDARY, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_HOST_DISPLAY_MODE, ValType.STRING, PrefScope.PROFILEABLE, "virtual");
        reg(m, KEY_HOST_SCALE_BY_DEVICE, ValType.STRING, PrefScope.PROFILEABLE, "{}");
        reg(m, KEY_STRETCH_COMPAT, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_AUTO_ORIENTATION, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_AUTO_INVERT_VIDEO_RES, ValType.BOOLEAN, PrefScope.PROFILEABLE, true);
        reg(m, KEY_ALIGN_DISPLAY_TOP_CENTER, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_RESOLUTION_SCALE_FACTOR, ValType.INT, PrefScope.PROFILEABLE, 100);
        reg(m, KEY_VIDEO_SCALE_MODE, ValType.STRING, PrefScope.PROFILEABLE, "fit");
        reg(m, KEY_CUSTOM_RESOLUTION, ValType.STRING, PrefScope.PROFILEABLE, null);
        reg(m, KEY_CUSTOM_REFRESH_RATE, ValType.STRING, PrefScope.PROFILEABLE, null);
        reg(m, KEY_ENFORCE_DISPLAY_MODE, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_RENDER_MODE, ValType.STRING, PrefScope.PROFILEABLE, "0");
        reg(m, KEY_PARALLAX_DEPTH, ValType.INT, PrefScope.PROFILEABLE, 50);
        reg(m, KEY_CONVERGENCE_RATIO, ValType.INT, PrefScope.PROFILEABLE, 50);
        reg(m, KEY_BALANCE_SHIFT, ValType.INT, PrefScope.PROFILEABLE, 50);
        reg(m, KEY_ENABLE_HDR, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_FULL_EX_DISPLAY, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);

        // Audio
        reg(m, KEY_AUDIO_CONFIG, ValType.STRING, PrefScope.PROFILEABLE, "2");
        reg(m, KEY_ENABLE_AUDIO_FX, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);

        // Gamepad
        reg(m, KEY_DEADZONE, ValType.INT, PrefScope.PROFILEABLE, 5);
        reg(m, KEY_MULTI_CONTROLLER, ValType.BOOLEAN, PrefScope.PROFILEABLE, true);
        reg(m, KEY_USB_DRIVER, ValType.BOOLEAN, PrefScope.PROFILEABLE, true);
        reg(m, KEY_USB_BIND_ALL, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_MOUSE_EMULATION, ValType.BOOLEAN, PrefScope.PROFILEABLE, true);
        reg(m, KEY_ANALOG_SCROLLING, ValType.STRING, PrefScope.PROFILEABLE, "right");
        reg(m, KEY_FLIP_FACE_BUTTONS, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_GAMEPAD_TOUCHPAD_AS_MOUSE, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_GAMEPAD_MOTION_SENSORS, ValType.BOOLEAN, PrefScope.PROFILEABLE, true);
        reg(m, KEY_GAMEPAD_MOTION_FALLBACK, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_FORCE_DEVICE_MOTION, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_ENABLE_JOYCON_FIX, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_GAMEPAD_BATTERY_REPORT, ValType.BOOLEAN, PrefScope.PROFILEABLE, true);
        reg(m, KEY_ENABLE_RUMBLE, ValType.BOOLEAN, PrefScope.PROFILEABLE, true);
        reg(m, KEY_VIBRATE_FALLBACK, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_ENABLE_DEVICE_RUMBLE, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_VIBRATE_FALLBACK_STRENGTH, ValType.INT, PrefScope.PROFILEABLE, 100);

        // Input
        reg(m, KEY_DIRECT_TOUCH, ValType.BOOLEAN, PrefScope.PROFILEABLE, true);
        reg(m, KEY_VIRTUAL_MOUSE, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_VIRTUAL_MOUSE_DISABLE_TOUCH, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_SWAP_VIRTUAL_BUTTONS, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_MOUSE_LOCAL_CURSOR, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_MULTI_TOUCH_GESTURES, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_MOUSE_NAV_BUTTONS, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_ABSOLUTE_MOUSE_MODE, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_TRACKPAD_SENSITIVITY_X, ValType.INT, PrefScope.PROFILEABLE, 100);
        reg(m, KEY_TRACKPAD_SENSITIVITY_Y, ValType.INT, PrefScope.PROFILEABLE, 100);
        reg(m, KEY_TRACKPAD_DRAG_VIBRATION, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_TRACKPAD_DRAG_THRESHOLD, ValType.INT, PrefScope.PROFILEABLE, 250);
        reg(m, KEY_TRACKPAD_SWAP_AXIS, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_FORCE_QWERTY, ValType.BOOLEAN, PrefScope.PROFILEABLE, true);
        reg(m, KEY_BACK_AS_META, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_RIGHT_ALT_AS_META, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_BACK_AS_GUIDE, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_IGNORE_SYNTH_EVENTS, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_ENABLE_COMMIT_TEXT, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);

        // Host
        reg(m, KEY_ENABLE_SOPS, ValType.BOOLEAN, PrefScope.PROFILEABLE, true);
        reg(m, KEY_HOST_AUDIO, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_AUDIO_OUTPUT_MODE, ValType.STRING, PrefScope.PROFILEABLE, "controller");

        // Clipboard
        reg(m, KEY_SMART_CLIPBOARD_SYNC, ValType.BOOLEAN, PrefScope.PROFILEABLE, true);
        reg(m, KEY_SMART_CLIPBOARD_TOAST, ValType.BOOLEAN, PrefScope.PROFILEABLE, true);
        reg(m, KEY_HIDE_CLIPBOARD_CONTENT, ValType.BOOLEAN, PrefScope.PROFILEABLE, true);

        // UI
        reg(m, KEY_KEEP_STREAM_IN_BACKGROUND, ValType.BOOLEAN, PrefScope.PROFILEABLE, true);
        reg(m, KEY_ENABLE_QUIT_DIALOG, ValType.BOOLEAN, PrefScope.PROFILEABLE, true);
        reg(m, KEY_ENABLE_FLOATING_BUTTON, ValType.BOOLEAN, PrefScope.PROFILEABLE, true);
        reg(m, KEY_FULL_SCREEN, ValType.BOOLEAN, PrefScope.PROFILEABLE, true);
        reg(m, KEY_KEYBOARD_OPACITY, ValType.INT, PrefScope.PROFILEABLE, 90);
        reg(m, KEY_KEYBOARD_AUTOFIT_DISABLED, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_KEYBOARD_HEIGHT, ValType.INT, PrefScope.PROFILEABLE, 200);
        reg(m, KEY_KEYBOARD_WIDTH, ValType.INT, PrefScope.PROFILEABLE, 1000);
        reg(m, KEY_KEYBOARD_ALIGN_MODE, ValType.STRING, PrefScope.PROFILEABLE, "center");
        reg(m, KEY_STICKY_MODIFIER_KEY, ValType.BOOLEAN, PrefScope.PROFILEABLE, true);
        reg(m, KEY_DISABLE_WARNINGS, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_SHOW_OVERLAY_ZOOM_BUTTON, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_REMEMBER_ZOOM_PAN, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_POST_STREAM_TOAST, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_SMALL_ICON_MODE, ValType.BOOLEAN, PrefScope.GLOBAL_SETTING, false);
        reg(m, KEY_ENABLE_PIP, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);

        // On-screen controls
        reg(m, KEY_SHOW_OSC, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_HIDE_OSC_WHEN_GAMEPAD, ValType.BOOLEAN, PrefScope.PROFILEABLE, true);
        reg(m, KEY_OSC_STYLE_OFFICIAL, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_VIBRATE_OSC, ValType.BOOLEAN, PrefScope.PROFILEABLE, true);
        reg(m, KEY_ONLY_L3_R3, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_SHOW_GUIDE_BUTTON, ValType.BOOLEAN, PrefScope.PROFILEABLE, true);
        reg(m, KEY_OSC_OPACITY, ValType.INT, PrefScope.PROFILEABLE, 90);
        reg(m, KEY_FREE_ANALOG_STICK, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_FREE_ANALOG_STICK_OPACITY, ValType.INT, PrefScope.PROFILEABLE, 20);
        reg(m, KEY_RESET_OSC_PREF, ValType.ACTION_ONLY, PrefScope.GLOBAL_SETTING, null);

        // Special keyboard layout
        reg(m, KEY_ENABLE_KEYBOARD, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_CLEAR_DEFAULT_EXTRA_KEYS, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_VIBRATE_KEYBOARD, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_KEYBOARD_SCHEME, ValType.STRING, PrefScope.PROFILEABLE, "vibe_gamepad");
        reg(m, KEY_KEYBOARD_SQUARE, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_RESET_KEYBOARD_PREF, ValType.ACTION_ONLY, PrefScope.GLOBAL_SETTING, null);
        reg(m, KEY_IMPORT_KEYBOARD_FILE, ValType.ACTION_ONLY, PrefScope.GLOBAL_SETTING, null);
        reg(m, KEY_EXPORT_KEYBOARD_FILE, ValType.ACTION_ONLY, PrefScope.GLOBAL_SETTING, null);

        // Virtual trackpad
        reg(m, KEY_ENABLE_TOUCH_SENSITIVITY, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_GLOBAL_TOUCH_SENSITIVITY, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_AUTO_TOUCH_SENSITIVITY, ValType.BOOLEAN, PrefScope.PROFILEABLE, true);
        reg(m, KEY_TOUCH_SENSITIVITY_X, ValType.INT, PrefScope.PROFILEABLE, 100);
        reg(m, KEY_TOUCH_SENSITIVITY_Y, ValType.INT, PrefScope.PROFILEABLE, 100);

        // Perf monitor
        reg(m, KEY_ENABLE_PERF_OVERLAY, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_ENABLE_PERF_OVERLAY_LITE, ValType.BOOLEAN, PrefScope.PROFILEABLE, true);
        reg(m, KEY_ENABLE_PERF_OVERLAY_DIALOG, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_ENABLE_PERF_OVERLAY_BOTTOM, ValType.BOOLEAN, PrefScope.PROFILEABLE, true);
        reg(m, KEY_ENABLE_PERF_LOGGING, ValType.BOOLEAN, PrefScope.GLOBAL_SETTING, false);
        reg(m, KEY_SHARE_PERF_LOGS, ValType.ACTION_ONLY, PrefScope.GLOBAL_SETTING, null);

        // Advanced
        reg(m, KEY_VIDEO_FORMAT, ValType.STRING, PrefScope.PROFILEABLE, "auto");
        reg(m, KEY_UNLOCK_FPS, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_REDUCE_REFRESH_RATE, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_FULL_RANGE, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_VSP_QUIC_TRANSPORT, ValType.BOOLEAN, PrefScope.PROFILEABLE, true);
        reg(m, KEY_EXPERIMENT_REQUESTS, ValType.INT, PrefScope.PROFILEABLE, 0);
        reg(m, KEY_VSP_LOCAL_HW_CURSOR, ValType.BOOLEAN, PrefScope.PROFILEABLE, true);
        reg(m, KEY_VSP_DUPLEX_MIC, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_VSP_HOST_PRIVACY_CURTAIN, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);
        reg(m, KEY_VSP_HOST_PRIVACY_SCREEN, ValType.BOOLEAN, PrefScope.PROFILEABLE, false);

        // Misc global actions & settings
        reg(m, KEY_LANGUAGE, ValType.STRING, PrefScope.GLOBAL_SETTING, "default");
        reg(m, KEY_IMPORT_SPECIAL_BUTTON_FILE, ValType.ACTION_ONLY, PrefScope.GLOBAL_SETTING, null);
        reg(m, KEY_HELP_CUSTOM_KEYS, ValType.ACTION_ONLY, PrefScope.GLOBAL_SETTING, null);
        reg(m, KEY_DEBUG_INFO, ValType.ACTION_ONLY, PrefScope.GLOBAL_SETTING, null);
        reg(m, KEY_SOFTWARE_RELEASE, ValType.ACTION_ONLY, PrefScope.GLOBAL_SETTING, null);
        reg(m, KEY_FOLLOW_UPDATE, ValType.ACTION_ONLY, PrefScope.GLOBAL_SETTING, null);
        reg(m, KEY_AUTO_CHECK_UPDATES, ValType.BOOLEAN, PrefScope.GLOBAL_SETTING, true);
        reg(m, KEY_UPDATE_PREVIEWS, ValType.BOOLEAN, PrefScope.GLOBAL_SETTING, false);

        // Per-device zoom and pan state and global notification runtime key
        reg(m, KEY_ZOOM_SCALE, ValType.FLOAT, PrefScope.PROFILEABLE, 1.0f);
        reg(m, KEY_PAN_OFFSET_X, ValType.FLOAT, PrefScope.PROFILEABLE, 0.0f);
        reg(m, KEY_PAN_OFFSET_Y, ValType.FLOAT, PrefScope.PROFILEABLE, 0.0f);
        reg(m, KEY_PREV_NOTIFIED_VERSION, ValType.INT, PrefScope.RUNTIME_STATE, 0);
        reg(m, KEY_ASKED_KEEPALIVE_NOTIF_PERM, ValType.BOOLEAN, PrefScope.RUNTIME_STATE, false);
        reg(m, KEY_ASKED_NEARBY_WIFI, ValType.BOOLEAN, PrefScope.RUNTIME_STATE, false);
        reg(m, KEY_VIBE_NIGHT_MODE, ValType.INT, PrefScope.RUNTIME_STATE, -1);
        reg(m, KEY_TOMBSTONE_CRASH_COUNT, ValType.INT, PrefScope.RUNTIME_STATE, 0);
        reg(m, KEY_TOMBSTONE_LAST_NOTIFIED, ValType.INT, PrefScope.RUNTIME_STATE, 0);
        reg(m, KEY_IGNORED_UPDATE_VERSION, ValType.STRING, PrefScope.RUNTIME_STATE, "");
        reg(m, KEY_LAST_UPDATE_CHECK_MS, ValType.LONG, PrefScope.RUNTIME_STATE, 0L);

        REGISTRY = Collections.unmodifiableMap(m);
    }

    private StreamPrefContract() {
    }

    private static void reg(Map<String, PrefSpec> m, String key, ValType type, PrefScope scope, Object def) {
        m.put(key, new PrefSpec(key, type, scope, def));
    }

    @NonNull
    public static Map<String, PrefSpec> registry() {
        return REGISTRY;
    }

    @Nullable
    public static PrefSpec findSpec(@Nullable String key) {
        if (key == null) {
            return null;
        }
        return REGISTRY.get(key);
    }

    public static boolean isProfileableDataKey(@Nullable String key) {
        if (key == null || key.isEmpty() || key.startsWith("category_") || key.startsWith("easytier_")) {
            return false;
        }
        PrefSpec spec = findSpec(key);
        if (spec == null) {
            return true;
        }
        return spec.scope == PrefScope.PROFILEABLE && spec.type != ValType.ACTION_ONLY;
    }

    @Nullable
    public static Object coerceValue(@Nullable String key, @Nullable Object raw) {
        if (raw == null) {
            return null;
        }
        PrefSpec spec = findSpec(key);
        if (spec == null) {
            if (raw instanceof Double) {
                double d = (Double) raw;
                if (d == Math.rint(d) && d >= Integer.MIN_VALUE && d <= Integer.MAX_VALUE) {
                    return (int) d;
                }
            }
            return raw;
        }
        switch (spec.type) {
            case BOOLEAN:
                if (raw instanceof Boolean) return raw;
                if (raw instanceof String) return Boolean.parseBoolean((String) raw);
                return null;
            case INT:
                if (raw instanceof Integer) return raw;
                if (raw instanceof Number) return ((Number) raw).intValue();
                if (raw instanceof String) {
                    try {
                        return (int) Math.round(Double.parseDouble(((String) raw).trim()));
                    } catch (NumberFormatException e) {
                        return null;
                    }
                }
                return null;
            case FLOAT:
                if (raw instanceof Float) return raw;
                if (raw instanceof Number) return ((Number) raw).floatValue();
                if (raw instanceof String) {
                    try {
                        return Float.parseFloat(((String) raw).trim());
                    } catch (NumberFormatException e) {
                        return null;
                    }
                }
                return null;
            case LONG:
                if (raw instanceof Long) return raw;
                if (raw instanceof Number) return ((Number) raw).longValue();
                if (raw instanceof String) {
                    try {
                        return Long.parseLong(((String) raw).trim());
                    } catch (NumberFormatException e) {
                        return null;
                    }
                }
                return null;
            case STRING:
                return raw instanceof String ? raw : raw.toString();
            case ACTION_ONLY:
            default:
                return null;
        }
    }

    @NonNull
    public static Map<String, Object> sanitizeProfileOptionsMap(@Nullable Map<String, ?> rawOptions) {
        if (rawOptions == null || rawOptions.isEmpty()) {
            return new LinkedHashMap<>();
        }
        Map<String, Object> clean = new LinkedHashMap<>();
        for (Map.Entry<String, ?> entry : rawOptions.entrySet()) {
            String key = entry.getKey();
            if (LEGACY_KEY_JOYCON_FIX.equals(key)) {
                key = KEY_ENABLE_JOYCON_FIX;
            }
            if (!isProfileableDataKey(key)) {
                continue;
            }
            Object coerced = coerceValue(key, entry.getValue());
            if (coerced != null) {
                clean.put(key, coerced);
            }
        }
        return clean;
    }

}

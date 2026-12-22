package com.limelight.profiles;

import android.content.Context;
import android.content.Intent;
import android.content.ContextWrapper;
import android.app.Activity;
import android.os.Build;
import android.widget.TextView;

import android.content.SharedPreferences;
import android.util.Base64;

import androidx.annotation.Nullable;
import androidx.preference.PreferenceManager;

import com.limelight.Game;
import com.limelight.R;
import com.limelight.preferences.StreamSettings;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.vibe.VibeStreamProfile;

import java.math.BigDecimal;
import java.nio.charset.StandardCharsets;
import java.util.Map;
import java.util.UUID;

import static com.limelight.preferences.StreamPrefContract.*;

/** Each confirmed pairing owns a typed, independent copy of the stream defaults.
 * Only global UI options and the shared special-key library bypass this store. */
public final class DeviceStreamSettings {
    private DeviceStreamSettings() {}
    private static final String CAPABILITIES = "_experiment_capabilities";
    private static final String GENERATION = "_pair_generation";
    private static final String EXTRA_SCOPE = "com.limelight.device.settings";
    private static final String EXTRA_NAME = "com.limelight.device.label";

    @Nullable private static Activity owner(Context context) {
        while (context instanceof ContextWrapper && !(context instanceof Activity)) {
            Context next = ((ContextWrapper) context).getBaseContext();
            if (next == context) break;
            context = next;
        }
        return context instanceof Activity ? (Activity) context : null;
    }

    @Nullable public static String deviceId(Context context) {
        Activity activity = owner(context);
        if (activity == null || activity.getIntent() == null) return null;
        String key = activity instanceof Game ? Game.EXTRA_PC_UUID : EXTRA_SCOPE;
        return activity.getIntent().getStringExtra(key);
    }

    @Nullable public static String fileName(@Nullable String pc) {
        if (pc == null || pc.trim().isEmpty() || pc.getBytes(StandardCharsets.UTF_8).length > 144) return null;
        return "vibe_stream_" + Base64.encodeToString(pc.trim().getBytes(StandardCharsets.UTF_8),
                Base64.NO_PADDING | Base64.NO_WRAP | Base64.URL_SAFE);
    }

    @Nullable public static SharedPreferences storage(Context context, @Nullable String pc) {
        String name = fileName(pc);
        if (name == null) return null;
        SharedPreferences local = context.getSharedPreferences(name, Context.MODE_PRIVATE);
        if (!local.contains(GENERATION)) return null;
        migrateGamepadOption(local);
        return local;
    }

    public static void migrateGamepadOption(SharedPreferences target) {
        if (target.contains(KEY_SHOW_OSC)) {
            SharedPreferences.Editor edit = target.edit().remove(KEY_SHOW_OSC);
            if (target.getBoolean(KEY_SHOW_OSC, false)) edit.putBoolean(KEY_ENABLE_KEYBOARD,true);
            edit.apply();
        }
    }

    public static boolean isLocalKey(String key) {
        if (key == null || !registry().containsKey(key) || !isProfileableDataKey(key)) return false;
        return !KEY_KEYBOARD_SCHEME.equals(key) && !KEY_CLEAR_DEFAULT_EXTRA_KEYS.equals(key)
                && !KEY_HOST_SCALE_BY_DEVICE.equals(key);
    }

    public static synchronized void onPaired(Context context, String pc) {
        String name = fileName(pc);
        if (name == null) return;
        SharedPreferences local = context.getSharedPreferences(name, Context.MODE_PRIVATE);
        if (!local.contains(GENERATION)) copyDefaults(context, local, true);
    }

    public static String scaleKey(boolean virtual) {
        return virtual ? "_windows_virtual_dpi" : "_windows_physical_dpi";
    }

    public static synchronized void migrateExistingPair(Context context, String pc) {
        if (storage(context, pc) != null) return;
        onPaired(context, pc);
        SharedPreferences local = storage(context, pc);
        if (local == null) return;
        SharedPreferences defaults = PreferenceManager.getDefaultSharedPreferences(context);
        try {
            org.json.JSONObject scales = new org.json.JSONObject(defaults.getString(KEY_HOST_SCALE_BY_DEVICE, "{}"));
            for (boolean virtual : new boolean[]{true, false}) {
                String key = pc + (virtual ? "/virtual" : "/physical");
                int percent = scales.optInt(key);
                if (percent > 0) local.edit().putInt(scaleKey(virtual), percent).apply();
            }
        } catch (org.json.JSONException ignored) {
            // Invalid old overrides retain the original host scale.
        }
    }

    private static void copyDefaults(Context context, SharedPreferences local, boolean newPair) {
        Context app = context.getApplicationContext();
        PreferenceConfiguration.readCached(app);
        Map<String, ?> values = PreferenceManager.getDefaultSharedPreferences(app).getAll();
        String token = newPair ? UUID.randomUUID().toString() : local.getString(GENERATION, null);
        if (token == null) return;
        SharedPreferences.Editor edit = local.edit().clear().putString(GENERATION, token);
        if (!newPair && local.contains(CAPABILITIES)) edit.putInt(CAPABILITIES, local.getInt(CAPABILITIES, -1));
        for (String key : registry().keySet()) {
            if (!isLocalKey(key) || KEY_EXPERIMENT_REQUESTS.equals(key) || KEY_ZOOM_SCALE.equals(key) || KEY_PAN_OFFSET_X.equals(key)
                    || KEY_PAN_OFFSET_Y.equals(key)) continue;
            Object value = coerceValue(key, values.get(key));
            // Absent entries use the same platform-aware factory defaults on both screens.
            if (value instanceof Boolean) edit.putBoolean(key, (Boolean) value);
            else if (value instanceof Integer) edit.putInt(key, (Integer) value);
            else if (value instanceof String) edit.putString(key, (String) value);
            else if (value instanceof Float) edit.putFloat(key, (Float) value);
            else if (value instanceof Long) edit.putLong(key, (Long) value);
        }
        edit.apply();
    }

    public static synchronized void forget(Context context, String pc) {
        String name = fileName(pc);
        if (name == null) return;
        SharedPreferences local = context.getSharedPreferences(name, Context.MODE_PRIVATE);
        if (local.contains(GENERATION)) local.edit().clear().apply();
        if (Build.VERSION.SDK_INT >= 24) context.deleteSharedPreferences(name);
    }

    public static SharedPreferences effective(Context context, @Nullable String pc) {
        Context app = context.getApplicationContext();
        SharedPreferences defaults = PreferenceManager.getDefaultSharedPreferences(app);
        SharedPreferences local = storage(context, pc);
        if (local == null) return defaults;
        return new DevicePreferences(local, defaults);
    }

    public static PreferenceConfiguration read(Context context, @Nullable String pc) {
        PreferenceConfiguration.readCached(context.getApplicationContext());
        SharedPreferences values = effective(context, pc);
        PreferenceConfiguration result = PreferenceConfiguration.readPreferences(context, values);
        result.experimentRequests = experiments(context, values);
        return result;
    }

    public static int experiments(Context context, SharedPreferences selected) {
        int choice = selected.getInt(KEY_EXPERIMENT_REQUESTS, -1);
        return choice >= 0 && choice <= 255 ? choice : globalExperiments(context);
    }

    public static int capabilities(Context context, String pc, long plan) {
        SharedPreferences local = storage(context, pc);
        if ((plan & (1L << 56)) != 0) {
            int mask = (int)(plan >>> 48) & 255;
            if (local != null && local.getInt(CAPABILITIES,-1) != mask)
                local.edit().putInt(CAPABILITIES,mask).apply();
            return mask;
        }
        return local != null ? local.getInt(CAPABILITIES, -1) : -1;
    }

    public static int globalExperiments(Context context) {
        SharedPreferences root = PreferenceManager.getDefaultSharedPreferences(context.getApplicationContext());
        int mask = root.getInt(KEY_EXPERIMENT_REQUESTS, -1);
        return mask >= 0 && mask <= 255 ? mask : 0;
    }

    // Never fall back to a global write for an unpaired/removed PC.
    static boolean writeIfScoped(Context context, String key, Object value) {
        if (!isLocalKey(key)) return false;
        String pc = deviceId(context);
        if (pc == null && !(owner(context) instanceof Game)) return false;
        SharedPreferences local = storage(context, pc);
        if (local == null) return true;
        if (value instanceof Boolean) local.edit().putBoolean(key, (Boolean) value).apply();
        else if (value instanceof String) local.edit().putString(key, (String) value).apply();
        else if (value instanceof Integer) local.edit().putInt(key, (Integer) value).apply();
        return true;
    }

    public static void saveHud(Game game, boolean visible) {
        SharedPreferences local = storage(game, deviceId(game));
        if (local == null) return;
        local.edit().putBoolean(KEY_ENABLE_PERF_OVERLAY, visible).apply();
    }

    public static void saveScaleMode(Game game, PreferenceConfiguration.ScaleMode mode) {
        SharedPreferences local = storage(game, deviceId(game));
        if (local == null) return;
        local.edit().putString(KEY_VIDEO_SCALE_MODE, mode == PreferenceConfiguration.ScaleMode.STRETCH
                ? "stretch" : mode == PreferenceConfiguration.ScaleMode.FILL ? "fill" : "fit")
                .putBoolean(KEY_STRETCH_COMPAT, mode == PreferenceConfiguration.ScaleMode.STRETCH).apply();
    }

    /** Only persist the fields edited in this acknowledged transaction. A follow flag is an edit
     * even if the host happens to use exactly the same dimensions or refresh rate today. */
    public static void saveVideo(Context context, String pc, VibeStreamProfile before, VibeStreamProfile next,
                                 boolean autoInvert) {
        saveVideo(context, pc, before, next, autoInvert, false);
    }

    public static void saveVideo(Context context, String pc, VibeStreamProfile before, VibeStreamProfile next,
                                 boolean autoInvert, boolean metered) {
        SharedPreferences local = storage(context, pc);
        if (local == null || !next.canApply()) return;
        SharedPreferences.Editor edit = local.edit();
        if (before.followResolution != next.followResolution || (!next.followResolution && !next.sameSize(before))) {
            int w = autoInvert ? Math.max(next.width, next.height) : next.width;
            int h = autoInvert ? Math.min(next.width, next.height) : next.height;
            edit.putString(KEY_RESOLUTION, next.followResolution ? FOLLOW_HOST : w + "x" + h);
        }
        if (before.followFrameRate != next.followFrameRate || (!next.followFrameRate && next.fpsX100 != before.fpsX100)) {
            edit.putString(KEY_FPS, next.followFrameRate ? FOLLOW_HOST :
                    BigDecimal.valueOf(next.fpsX100, 2).stripTrailingZeros().toPlainString());
        }
        if (before.bitrateKbps != next.bitrateKbps)
            edit.putInt(metered ? KEY_METERED_BITRATE_KBPS : KEY_BITRATE_KBPS, next.bitrateKbps);
        edit.apply();
    }

    public static synchronized void reset(Context context, String pc) {
        SharedPreferences local = storage(context, pc);
        if (local != null) copyDefaults(context, local, false);
    }

    public static void open(Activity activity, String pc, String label) {
        if (storage(activity, pc) == null) return;
        activity.startActivity(new Intent(activity, StreamSettings.class)
                .putExtra(EXTRA_SCOPE, pc).putExtra(EXTRA_NAME, label));
    }

    public static void bindScope(StreamSettings activity) {
        String id = deviceId(activity);
        TextView scope = activity.findViewById(R.id.streamSettingsScope);
        if (id == null) {
            activity.setTitle(R.string.controller_defaults);
            ((android.view.View)scope.getParent()).setVisibility(android.view.View.GONE);
            return;
        }
        String label = activity.getIntent().getStringExtra(EXTRA_NAME);
        activity.findViewById(R.id.vibeBottomNavBar).setVisibility(android.view.View.GONE);
        activity.findViewById(R.id.settingsBottomDivider).setVisibility(android.view.View.GONE);
        activity.setTitle(R.string.device_stream_settings);
        ((TextView)activity.findViewById(R.id.streamSettingsHeading)).setText(R.string.device_stream_settings);
        scope.setText(label == null ? id : label);
        TextView copy = activity.findViewById(R.id.copyStreamDefaults);
        copy.setVisibility(android.view.View.VISIBLE);
        copy.setOnClickListener(v -> com.limelight.utils.VibeDialogs.builder(activity)
                .setTitle(R.string.device_copy_defaults).setMessage(R.string.device_replace_confirm)
                .setNegativeButton(android.R.string.cancel, null)
                .setPositiveButton(R.string.device_copy_defaults, (dialog, which) -> {
                    reset(activity, id);
                    activity.recreate();
                }).show());
    }
}

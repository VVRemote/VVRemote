package com.limelight.profiles;

import android.content.Context;
import android.content.SharedPreferences;
import androidx.annotation.NonNull;
import androidx.annotation.Nullable;
import androidx.preference.PreferenceManager;

import com.google.gson.Gson;
import com.google.gson.annotations.SerializedName;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.preferences.StreamPrefContract;

import java.io.File;
import java.io.FileInputStream;
import java.io.IOException;
import java.io.InputStreamReader;
import java.io.Reader;
import java.nio.charset.StandardCharsets;
import java.util.List;
import java.util.Map;
import java.util.UUID;

/** Stream defaults and writes scoped to a paired PC. Legacy presets are read only on upgrade. */
public final class ProfilesManager {
    private static final String MIGRATED = "_stream_defaults_migrated";
    private static ProfilesManager instance;

    private ProfilesManager() {}

    public static synchronized ProfilesManager getInstance() {
        if (instance == null) instance = new ProfilesManager();
        return instance;
    }

    private static final class ProfilesData {
        @SerializedName("profiles") List<SettingsProfile> profiles;
        @SerializedName("activeProfileId") UUID activeProfileId;
    }

    /** Import only effective options, in one edit with the marker. Existing devices stay independent. */
    public synchronized boolean migrateLegacyDefaults(@Nullable Context context) {
        if (context == null) return false;
        SharedPreferences defaults = PreferenceManager.getDefaultSharedPreferences(context);
        if (defaults.getBoolean(MIGRATED, false)) return true;
        File file = new File(context.getFilesDir(), "profiles/profiles.json");
        if (!file.isFile()) return true;
        SharedPreferences.Editor edit = defaults.edit();
        try (Reader input = new InputStreamReader(new FileInputStream(file), StandardCharsets.UTF_8)) {
            ProfilesData data = new Gson().fromJson(input, ProfilesData.class);
            if (data != null && data.activeProfileId != null && data.profiles != null) {
                for (SettingsProfile entry : data.profiles) {
                    if (entry == null || !data.activeProfileId.equals(entry.getUuid())) continue;
                    Map<String, Object> selected = StreamPrefContract.sanitizeProfileOptionsMap(entry.getOptions());
                    for (Map.Entry<String, Object> option : selected.entrySet()) {
                        String key = option.getKey();
                        if (StreamPrefContract.findSpec(key) == null) continue;
                        Object value = option.getValue();
                        if (value instanceof Boolean) edit.putBoolean(key, (Boolean) value);
                        else if (value instanceof Integer) edit.putInt(key, (Integer) value);
                        else if (value instanceof String) edit.putString(key, (String) value);
                        else if (value instanceof Float) edit.putFloat(key, (Float) value);
                        else if (value instanceof Long) edit.putLong(key, (Long) value);
                    }
                    break;
                }
            }
        } catch (IOException | RuntimeException invalid) {
            // Leave a damaged or unreadable archive and all current values untouched.
            return false;
        }
        edit.putBoolean(MIGRATED, true).apply();
        PreferenceConfiguration.invalidateCache();
        return true;
    }

    public void writeScopedBoolean(@NonNull Context context, @NonNull String key, boolean value) {
        if (DeviceStreamSettings.writeIfScoped(context, key, value)) return;
        PreferenceManager.getDefaultSharedPreferences(context).edit().putBoolean(key, value).apply();
        PreferenceConfiguration.invalidateCache();
    }

    public void writeScopedString(@NonNull Context context, @NonNull String key, @NonNull String value) {
        if (DeviceStreamSettings.writeIfScoped(context, key, value)) return;
        PreferenceManager.getDefaultSharedPreferences(context).edit().putString(key, value).apply();
        PreferenceConfiguration.invalidateCache();
    }

    public void writeScopedInt(@NonNull Context context, @NonNull String key, int value) {
        if (DeviceStreamSettings.writeIfScoped(context, key, value)) return;
        PreferenceManager.getDefaultSharedPreferences(context).edit().putInt(key, value).apply();
        PreferenceConfiguration.invalidateCache();
    }
}

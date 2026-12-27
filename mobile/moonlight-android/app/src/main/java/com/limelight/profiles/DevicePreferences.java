package com.limelight.profiles;

import android.content.SharedPreferences;

import java.util.HashMap;
import java.util.Map;
import java.util.Set;

/** Device edits shadow defaults individually. Zoom and pan never cross devices. */
final class DevicePreferences implements SharedPreferences {
    private final SharedPreferences local;
    private final SharedPreferences shared;

    DevicePreferences(SharedPreferences local, SharedPreferences shared) {
        this.local = local;
        this.shared = shared;
    }

    private SharedPreferences source(String key) {
        if (!DeviceStreamSettings.isLocalKey(key)) return shared;
        return local.contains(key) || DeviceStreamSettings.localOnly(key) ? local : shared;
    }

    @Override public Map<String, ?> getAll() {
        Map<String, Object> result = new HashMap<>();
        for (Map.Entry<String, ?> e : shared.getAll().entrySet()) {
            if (!DeviceStreamSettings.localOnly(e.getKey())) result.put(e.getKey(), e.getValue());
        }
        for (Map.Entry<String, ?> e : local.getAll().entrySet()) {
            if (DeviceStreamSettings.isLocalKey(e.getKey())) result.put(e.getKey(), e.getValue());
        }
        return result;
    }

    @Override public boolean contains(String key) { return source(key).contains(key); }
    @Override public boolean getBoolean(String key, boolean def) { return source(key).getBoolean(key, def); }
    @Override public int getInt(String key, int def) { return source(key).getInt(key, def); }
    @Override public long getLong(String key, long def) { return source(key).getLong(key, def); }
    @Override public float getFloat(String key, float def) { return source(key).getFloat(key, def); }
    @Override public String getString(String key, String def) { return source(key).getString(key, def); }
    @Override public Set<String> getStringSet(String key, Set<String> def) { return source(key).getStringSet(key, def); }

    @Override public Editor edit() { return local.edit(); }
    @Override public void registerOnSharedPreferenceChangeListener(OnSharedPreferenceChangeListener listener) {
        local.registerOnSharedPreferenceChangeListener(listener);
        shared.registerOnSharedPreferenceChangeListener(listener);
    }
    @Override public void unregisterOnSharedPreferenceChangeListener(OnSharedPreferenceChangeListener listener) {
        local.unregisterOnSharedPreferenceChangeListener(listener);
        shared.unregisterOnSharedPreferenceChangeListener(listener);
    }
}

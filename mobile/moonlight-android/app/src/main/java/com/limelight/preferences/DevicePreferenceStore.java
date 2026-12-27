package com.limelight.preferences;

import android.content.Context;
import android.content.SharedPreferences;

import androidx.preference.PreferenceDataStore;

import com.limelight.profiles.DeviceStreamSettings;

import java.util.Set;

/** AndroidX initializes many hidden rows. Their defaults are not device edits. */
final class DevicePreferenceStore extends PreferenceDataStore {
    final SharedPreferences values;
    private final SharedPreferences local;
    private final Context context;
    private final String device;
    boolean ready;

    DevicePreferenceStore(Context context, String device) {
        this.context = context.getApplicationContext();
        this.device = device;
        local = DeviceStreamSettings.storage(context, device);
        values = DeviceStreamSettings.effective(context, device);
    }

    private boolean canWrite(String key) {
        return ready && local != null && DeviceStreamSettings.isLocalKey(key)
                && local == DeviceStreamSettings.storage(context, device);
    }

    @Override public boolean getBoolean(String key, boolean fallback) { return values.getBoolean(key, fallback); }
    @Override public int getInt(String key, int fallback) { return values.getInt(key, fallback); }
    @Override public float getFloat(String key, float fallback) { return values.getFloat(key, fallback); }
    @Override public long getLong(String key, long fallback) { return values.getLong(key, fallback); }
    @Override public String getString(String key, String fallback) { return values.getString(key, fallback); }
    @Override public Set<String> getStringSet(String key, Set<String> fallback) { return values.getStringSet(key, fallback); }
    @Override public void putBoolean(String key, boolean value) {
        if (canWrite(key)) local.edit().putBoolean(key, value).apply();
    }
    @Override public void putInt(String key, int value) {
        if (canWrite(key)) local.edit().putInt(key, value).apply();
    }
    @Override public void putFloat(String key, float value) {
        if (canWrite(key)) local.edit().putFloat(key, value).apply();
    }
    @Override public void putLong(String key, long value) {
        if (canWrite(key)) local.edit().putLong(key, value).apply();
    }
    @Override public void putString(String key, String value) {
        if (canWrite(key)) local.edit().putString(key, value).apply();
    }
    @Override public void putStringSet(String key, Set<String> value) {
        if (canWrite(key)) local.edit().putStringSet(key, value).apply();
    }
}

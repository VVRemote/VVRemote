package com.limelight.preferences;

import android.app.LocaleManager;
import android.content.Context;
import android.os.Build;
import android.os.LocaleList;
import android.util.AttributeSet;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;
import androidx.appcompat.app.AppCompatDelegate;
import androidx.core.os.LocaleListCompat;
import androidx.preference.ListPreference;
import androidx.preference.PreferenceManager;

import java.util.Locale;

/** The language belongs to this app, never to a paired computer. */
public final class LanguagePreference extends ListPreference {
    public LanguagePreference(@NonNull Context context, @Nullable AttributeSet attrs) {
        super(context, attrs);
        setSummaryProvider(SimpleSummaryProvider.getInstance());
        setOnPreferenceChangeListener((preference, value) -> {
            String tag = (String) value;
            if (findIndexOfValue(tag) < 0) return false;
            select(context, tag);
            return true;
        });
    }

    static String tags(@Nullable String preference) {
        return preference == null || PreferenceConfiguration.DEFAULT_LANGUAGE.equals(preference)
                ? "" : preference.replace('_', '-');
    }

    public static void restore(Context context) {
        if (Build.VERSION.SDK_INT < 33) {
            String saved = PreferenceManager.getDefaultSharedPreferences(context)
                    .getString(StreamPrefContract.KEY_LANGUAGE, PreferenceConfiguration.DEFAULT_LANGUAGE);
            select(context, saved);
        }
    }

    static void select(Context context, @Nullable String value) {
        String tags = tags(value);
        if (Build.VERSION.SDK_INT >= 33) {
            LocaleManager manager = context.getSystemService(LocaleManager.class);
            LocaleList chosen = LocaleList.forLanguageTags(tags);
            if (manager != null && !chosen.equals(manager.getApplicationLocales()))
                manager.setApplicationLocales(chosen);
        } else {
            LocaleListCompat chosen = LocaleListCompat.forLanguageTags(tags);
            if (!chosen.equals(AppCompatDelegate.getApplicationLocales()))
                AppCompatDelegate.setApplicationLocales(chosen);
        }
    }

    @Override public void onAttached() {
        super.onAttached();
        if (Build.VERSION.SDK_INT < 33) return;
        LocaleManager manager = getContext().getSystemService(LocaleManager.class);
        if (manager == null) return;
        // Reflect changes made in Android settings without overriding them on startup.
        LocaleList current = manager.getApplicationLocales();
        if (current.isEmpty()) {
            setValue(PreferenceConfiguration.DEFAULT_LANGUAGE);
        } else {
            Locale locale = current.get(0);
            String tag = locale.toLanguageTag();
            if (findIndexOfValue(tag) < 0) {
                tag = locale.getLanguage();
                if ("zh".equals(tag))
                    tag = "Hant".equals(locale.getScript()) || "TW".equals(locale.getCountry())
                            || "HK".equals(locale.getCountry()) ? "zh-TW" : "zh-CN";
            }
            if (findIndexOfValue(tag) >= 0) setValue(tag);
        }
    }
}

package com.limelight.preferences;

import android.app.LocaleManager;
import android.content.Context;
import android.os.LocaleList;

import com.limelight.R;
import com.limelight.shadows.ShadowMoonBridge;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, shadows = ShadowMoonBridge.class)
public class AppLanguageTest {
    @Test public void manualLanguageTracksTheAndroidAppLocaleAndSystemResetClearsIt() {
        Context context = RuntimeEnvironment.getApplication();
        LocaleManager manager = context.getSystemService(LocaleManager.class);
        LocaleList original = manager.getApplicationLocales();
        try {
            for (String tag : new String[]{"zh-CN", "en", "default"}) {
                LanguagePreference.select(context, tag);
                assertEquals("default".equals(tag) ? "" : tag,
                        manager.getApplicationLocales().toLanguageTags());
            }
            manager.setApplicationLocales(LocaleList.forLanguageTags("en"));
            LanguagePreference.restore(context);
            assertEquals("en", manager.getApplicationLocales().toLanguageTags());
        } finally {
            manager.setApplicationLocales(original);
        }
    }

    @Test public void selectorsKeepAllExistingLanguagesAndFollowSystemByDefault() {
        Context context = RuntimeEnvironment.getApplication();
        String[] labels = context.getResources().getStringArray(R.array.language_names);
        String[] values = context.getResources().getStringArray(R.array.language_values);
        assertEquals(labels.length, values.length);
        assertEquals(PreferenceConfiguration.DEFAULT_LANGUAGE, values[0]);
        assertEquals("", LanguagePreference.tags(values[0]));
        assertEquals("zh-CN", LanguagePreference.tags("zh_CN"));
        assertEquals("en", LanguagePreference.tags("en"));
        assertTrue(java.util.Arrays.asList(values).contains("zh-CN"));
        assertTrue(java.util.Arrays.asList(values).contains("en"));
    }
}

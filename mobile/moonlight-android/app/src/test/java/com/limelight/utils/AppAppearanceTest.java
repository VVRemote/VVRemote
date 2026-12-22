package com.limelight.utils;

import android.app.Activity;
import android.content.Context;
import android.content.res.Configuration;
import android.widget.ImageButton;

import androidx.appcompat.app.AppCompatDelegate;
import androidx.appcompat.view.ContextThemeWrapper;

import com.limelight.R;
import com.limelight.preferences.StreamPrefContract;
import com.limelight.shadows.ShadowMoonBridge;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, shadows = ShadowMoonBridge.class)
public class AppAppearanceTest {
    private static final int NIGHT = Configuration.UI_MODE_NIGHT_YES;
    private static final int DAY = Configuration.UI_MODE_NIGHT_NO;

    @Test public void noSelectionAndUnknownSelectionFollowSystem() {
        Context app = RuntimeEnvironment.getApplication();
        var prefs = app.getSharedPreferences(StreamPrefContract.PREFS_VIBE_UI, Context.MODE_PRIVATE);
        prefs.edit().remove(StreamPrefContract.KEY_VIBE_NIGHT_MODE).commit();
        UiHelper.applySavedNightMode(app);
        assertEquals(AppAppearance.Mode.SYSTEM, AppAppearance.read(app));
        assertEquals(AppCompatDelegate.MODE_NIGHT_FOLLOW_SYSTEM, AppCompatDelegate.getDefaultNightMode());
        assertFalse(prefs.contains(StreamPrefContract.KEY_VIBE_NIGHT_MODE));
        prefs.edit().putInt(StreamPrefContract.KEY_VIBE_NIGHT_MODE, 78).commit();
        assertEquals(AppAppearance.Mode.SYSTEM, AppAppearance.read(app));
    }

    @Test public void threeChoicesHaveDistinctIconsAndAccessibleNames() {
        try (var scenario = Robolectric.buildActivity(Activity.class).setup()) {
            Activity owner = scenario.get();
            owner.setTheme(R.style.AppTheme);
            ImageButton button = new ImageButton(owner);
            owner.setContentView(button);
            java.util.Set<Integer> icons = new java.util.HashSet<>();
            java.util.Set<CharSequence> labels = new java.util.HashSet<>();
            for (var mode : AppAppearance.Mode.values()) {
                AppAppearance.save(owner, mode);
                assertSame(mode, AppAppearance.read(owner));
                AppAppearance.updateButton(button);
                assertNotNull(button.getDrawable());
                icons.add(mode.icon);
                labels.add(button.getContentDescription());
                assertTrue(button.getContentDescription().toString().contains(owner.getString(mode.label)));
            }
            assertEquals(3, icons.size());
            assertEquals(3, labels.size());
        }
    }

    @Test public void systemChoiceUsesPlatformPaletteEvenAfterLiveDrawerOverride() {
        var app = RuntimeEnvironment.getApplication();
        int global = AppCompatDelegate.getDefaultNightMode();
        for (int mask : new int[]{DAY, NIGHT, DAY}) {
            RuntimeEnvironment.setQualifiers(mask == DAY ? "+notnight" : "+night");
            ContextThemeWrapper stream = new ContextThemeWrapper(app, R.style.StreamTheme);
            Configuration forced = new Configuration();
            forced.uiMode = mask == DAY ? NIGHT : DAY;
            stream.applyOverrideConfiguration(forced);
            AppAppearance.save(stream, AppAppearance.Mode.DARK);
            assertEquals(NIGHT, nightMask(VibeDialogs.themed(stream)));
            AppAppearance.save(stream, AppAppearance.Mode.LIGHT);
            assertEquals(DAY, nightMask(VibeDialogs.themed(stream)));
            AppAppearance.save(stream, AppAppearance.Mode.SYSTEM);
            assertEquals(mask, nightMask(VibeDialogs.themed(stream)));
            assertEquals(global, AppCompatDelegate.getDefaultNightMode());
        }
    }

    private static int nightMask(Context context) {
        return context.getResources().getConfiguration().uiMode & Configuration.UI_MODE_NIGHT_MASK;
    }
}

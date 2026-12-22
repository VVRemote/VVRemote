package com.limelight;

import android.content.Context;
import android.content.Intent;
import android.view.Gravity;
import android.view.View;
import android.widget.FrameLayout;
import android.widget.TextView;

import androidx.test.core.app.ApplicationProvider;
import com.limelight.binding.input.GameInputDevice;
import com.limelight.profiles.DeviceStreamSettings;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.shadows.ShadowMoonBridge;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

import static org.junit.Assert.*;
import static com.limelight.preferences.StreamPrefContract.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk=33, shadows={ShadowMoonBridge.class})
public class StreamHudInteractionsTest {
    private Game game;
    private int menuCount;

    @Before public void setup() {
        Context app = ApplicationProvider.getApplicationContext();
        DeviceStreamSettings.onPaired(app,"qa");
        game = Robolectric.buildActivity(Game.class,
                new Intent(app, Game.class).putExtra(Game.EXTRA_PC_UUID,"qa")).get();
        game.prefConfig = PreferenceConfiguration.readPreferences(game);
        game.performanceOverlayView = new FrameLayout(app);
        game.performanceOverlayView.setLayoutParams(new FrameLayout.LayoutParams(-1,-2));
        game.performanceOverlayBig = new TextView(app);
        game.performanceOverlayLite = new TextView(app);
        game.gameMenuCallbacks = new Game.GameMenuCallbacks() {
            @Override public void showMenu(GameInputDevice device) { menuCount++; }
            @Override public void hideMenu() {}
            @Override public boolean isMenuOpen() { return false; }
        };
    }

    @Test public void tapRequiresVisibleLiteAndExplicitMenuOption() {
        game.prefConfig.enablePerfOverlay = true;
        game.prefConfig.enablePerfOverlayLite = true;
        game.prefConfig.enablePerfOverlayLiteDialog = false;
        game.bootstrapHelper.configureInitialPerfOverlay();
        assertFalse(game.performanceOverlayLite.isClickable());
        assertFalse(game.performanceOverlayLite.performClick());

        game.prefConfig.enablePerfOverlayLiteDialog = true;
        game.bootstrapHelper.configureInitialPerfOverlay();
        assertTrue(game.performanceOverlayLite.isClickable());
        assertTrue(game.performanceOverlayLite.performClick());
        assertEquals(1,menuCount);
        game.toggleHUD();
        assertEquals(View.GONE,game.performanceOverlayView.getVisibility());
        assertFalse(game.performanceOverlayLite.performClick());
        game.toggleHUD();
        assertTrue(game.performanceOverlayLite.performClick());
        assertEquals(2,menuCount);
        game.prefConfig.enablePerfOverlayLite = false;
        game.bootstrapHelper.configureInitialPerfOverlay();
        assertFalse(game.performanceOverlayLite.performClick());
        assertEquals(2,menuCount);
    }

    @Test public void sidebarRespectsDetailedTopDisplayAndBottomLiteFactoryDefault() {
        game.toggleHUD();
        assertEquals(View.VISIBLE,game.performanceOverlayLite.getVisibility());
        assertEquals(View.GONE,game.performanceOverlayBig.getVisibility());
        assertEquals(Gravity.BOTTOM,gravity());
        game.toggleHUD();
        DeviceStreamSettings.storage(game,"qa").edit().putBoolean(KEY_ENABLE_PERF_OVERLAY_LITE,false)
                .putBoolean(KEY_ENABLE_PERF_OVERLAY_BOTTOM,false).apply();
        game.prefConfig = PreferenceConfiguration.readPreferences(game);
        game.toggleHUD();
        assertEquals(View.VISIBLE,game.performanceOverlayBig.getVisibility());
        assertEquals(View.GONE,game.performanceOverlayLite.getVisibility());
        assertEquals(Gravity.TOP,gravity());
        PreferenceConfiguration saved = PreferenceConfiguration.readPreferences(game);
        assertFalse(saved.enablePerfOverlayBottom);
        assertFalse(saved.enablePerfOverlayLite);
        assertTrue(saved.enablePerfOverlay);
    }

    private int gravity() {
        return ((FrameLayout.LayoutParams) game.performanceOverlayView.getLayoutParams()).gravity
                & Gravity.VERTICAL_GRAVITY_MASK;
    }
}

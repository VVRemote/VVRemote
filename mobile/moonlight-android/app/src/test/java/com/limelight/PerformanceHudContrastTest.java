package com.limelight;

import android.content.Context;
import android.graphics.Color;
import android.graphics.Rect;
import android.graphics.drawable.GradientDrawable;
import android.view.ContextThemeWrapper;
import android.view.LayoutInflater;
import android.widget.FrameLayout;
import android.widget.TextView;
import androidx.core.graphics.ColorUtils;
import androidx.test.core.app.ApplicationProvider;
import com.limelight.shadows.ShadowMoonBridge;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, shadows = ShadowMoonBridge.class)
public class PerformanceHudContrastTest {
    @Test public void midtonesKeepThePreviousPalette() {
        int[] mid = {Color.rgb(156,156,156), Color.rgb(143,143,143)};
        assertTrue(PerformanceHudContrast.lightBackground(new int[]{Color.WHITE}, false));
        assertTrue(PerformanceHudContrast.lightBackground(mid, true));
        assertFalse(PerformanceHudContrast.lightBackground(new int[]{Color.BLACK}, true));
        assertFalse(PerformanceHudContrast.lightBackground(mid, false));
    }

    @Test public void cropFollowsFixedResolutionZoomAndBlackBars() {
        Rect bottom = new Rect(200, 980, 800, 1000);
        assertEquals(new Rect(400, 1960, 1600, 2000), PerformanceHudContrast.sourceRect(
                bottom, new Rect(0, 0, 1000, 1000), 2000, 2000));
        assertEquals(new Rect(700, 1480, 1300, 1500), PerformanceHudContrast.sourceRect(
                bottom, new Rect(-500, -500, 1500, 1500), 2000, 2000));
        assertNull(PerformanceHudContrast.sourceRect(bottom, new Rect(0, 80, 1000, 920), 2000, 1680));
        assertNull(PerformanceHudContrast.sourceRect(bottom, new Rect(), 0, 0));
    }

    @Test public void bothModesMatchAndStayLegibleEvenBeforeTheNextSample() {
        Context c = new ContextThemeWrapper(ApplicationProvider.getApplicationContext(), R.style.StreamTheme);
        FrameLayout root = new FrameLayout(c);
        LayoutInflater.from(c).inflate(R.layout.activity_game, root, true);
        for (boolean light : new boolean[]{false, true, false}) {
            for (int id : new int[]{R.id.performanceOverlayLite, R.id.performanceOverlayBig}) {
                TextView target = root.findViewById(id);
                PerformanceHudContrast.applyPalette(target, light);
                int text = target.getCurrentTextColor();
                int bg = ((GradientDrawable) target.getBackground()).getColor().getDefaultColor();
                assertEquals(light ? c.getColor(R.color.perf_hud_ink) : Color.WHITE, text);
                assertEquals(c.getColor(light ? R.color.perf_hud_light : R.color.perf_hud_dark), bg);
                for (int video : new int[]{Color.BLACK, Color.WHITE}) {
                    assertTrue(ColorUtils.calculateContrast(text, ColorUtils.compositeColors(bg, video)) >= 4.5);
                }
            }
        }
    }
}

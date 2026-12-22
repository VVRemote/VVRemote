package com.limelight;

import android.app.Application;
import android.content.res.Configuration;
import android.content.res.Resources;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.drawable.ColorDrawable;
import android.graphics.drawable.AdaptiveIconDrawable;
import android.graphics.drawable.InsetDrawable;
import android.graphics.drawable.VectorDrawable;
import android.os.LocaleList;

import com.limelight.shadows.ShadowMoonBridge;
import com.limelight.vibe.VibeHostDiscoveryBridge;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;

import java.util.Locale;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, shadows = ShadowMoonBridge.class)
public class AppBrandTest {
    private Resources localized(Locale locale) {
        Application app = RuntimeEnvironment.getApplication();
        Configuration config = new Configuration(app.getResources().getConfiguration());
        config.setLocales(new LocaleList(locale));
        return app.createConfigurationContext(config).getResources();
    }

    @Test public void launcherLabelFollowsTheSystemLanguageForAllBuildTypes() {
        int label = RuntimeEnvironment.getApplication().getApplicationInfo().labelRes;
        assertEquals(R.string.app_label, label);
        assertEquals("VV远程", localized(Locale.SIMPLIFIED_CHINESE).getString(label));
        assertEquals("VV遠程", localized(Locale.TRADITIONAL_CHINESE).getString(label));
        assertEquals("VV Remote", localized(Locale.ENGLISH).getString(label));
    }

    @Test public void launcherUsesTheVectorOnAllAdaptiveMasks() {
        Application app = RuntimeEnvironment.getApplication();
        assertEquals(R.mipmap.ic_launcher, app.getApplicationInfo().icon);
        AdaptiveIconDrawable icon = (AdaptiveIconDrawable) app.getDrawable(R.mipmap.ic_launcher);
        assertTrue(icon.getBackground() instanceof ColorDrawable);
        assertEquals(Color.WHITE, ((ColorDrawable) icon.getBackground()).getColor());
        assertTrue(icon.getForeground() instanceof InsetDrawable);
        assertTrue(((InsetDrawable) icon.getForeground()).getDrawable() instanceof VectorDrawable);
        assertNotNull(icon.getMonochrome());
    }

    @Test @GraphicsMode(GraphicsMode.Mode.NATIVE)
    public void launcherMarkStaysCenteredInsideRoundAndRoundedSquareMasks() {
        Application app = RuntimeEnvironment.getApplication();
        AdaptiveIconDrawable icon = (AdaptiveIconDrawable) app.getDrawable(R.mipmap.ic_launcher);
        // 108 dp foreground, centered 72 dp viewport, sampled at 3x density.
        Bitmap bitmap = Bitmap.createBitmap(324, 324, Bitmap.Config.ARGB_8888);
        Canvas canvas = new Canvas(bitmap);
        icon.getBackground().setBounds(0, 0, 324, 324);
        icon.getBackground().draw(canvas);
        icon.getForeground().setBounds(0, 0, 324, 324);
        icon.getForeground().draw(canvas);
        int blue = 0;
        long sumX = 0, sumY = 0;
        for (int y = 54; y < 270; ++y) {
            for (int x = 54; x < 270; ++x) {
                int pixel = bitmap.getPixel(x, y);
                assertEquals(255, Color.alpha(pixel));
                if (Color.red(pixel) > 150) continue;
                // The round viewport is the smaller of the two masks.
                assertTrue(Math.hypot(x - 161.5, y - 161.5) < 108);
                ++blue;
                sumX += x;
                sumY += y;
            }
        }
        assertTrue(blue > 2000);
        assertEquals(161.5, (double) sumX / blue, 1.0);
        assertEquals(161.5, (double) sumY / blue, 3.0);
        assertEquals(Color.WHITE, bitmap.getPixel(162, 84));
        // The rear stroke darkens at the join. The front stroke stays bright.
        int rear = bitmap.getPixel(148, 185);
        int front = bitmap.getPixel(176, 185);
        assertTrue(Color.blue(rear) > 150 && Color.blue(front) > 150);
        assertTrue(Color.green(bitmap.getPixel(116, 125)) > Color.green(rear) + 25);
        assertTrue(Color.green(front) > Color.green(rear) + 25);
        bitmap.recycle();
    }

    @Test public void pinnedComputerUsesTheNewMarkAndTheOriginalBannerIsGone() {
        Application app = RuntimeEnvironment.getApplication();
        AdaptiveIconDrawable shortcut = (AdaptiveIconDrawable) app.getDrawable(R.mipmap.ic_pc_scut);
        assertEquals(Color.WHITE, ((ColorDrawable) shortcut.getBackground()).getColor());
        android.graphics.drawable.LayerDrawable layers =
                (android.graphics.drawable.LayerDrawable) shortcut.getForeground();
        assertEquals(2, layers.getNumberOfLayers());
        assertTrue(((InsetDrawable) layers.getDrawable(1)).getDrawable() instanceof VectorDrawable);
        assertNotNull(shortcut.getMonochrome());
        assertEquals(0, app.getResources().getIdentifier("ouya_icon", "drawable", app.getPackageName()));
        assertEquals(0, app.getResources().getIdentifier("ic_lime_layer", "drawable", app.getPackageName()));
    }

    @Test public void automaticNamesCanBeReplacedWithoutOverwritingPersonalNames() {
        for (String name : new String[]{"VVRemote", "VV远程", "VV遠程", "VV Remote"}) {
            assertTrue(VibeHostDiscoveryBridge.isGenericPlaceholderName(name + " (192.0.2.1)"));
        }
        assertFalse(VibeHostDiscoveryBridge.isGenericPlaceholderName("VV Remote Studio"));
    }
}

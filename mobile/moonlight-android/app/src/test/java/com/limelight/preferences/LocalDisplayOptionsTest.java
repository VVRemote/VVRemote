package com.limelight.preferences;

import android.app.Activity;
import android.content.Context;
import android.content.pm.PackageManager;
import android.content.res.Configuration;
import android.content.res.Resources;
import android.graphics.Rect;
import android.util.Size;
import android.view.Display;
import android.view.WindowManager;
import android.view.WindowMetrics;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

import static org.junit.Assert.*;
import static org.mockito.Mockito.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33)
public class LocalDisplayOptionsTest {
    private static Display.Mode mode(int id, int width, int height, float rate) throws ReflectiveOperationException {
        // Robolectric exposes the framework constructors, which aren't in the public SDK.
        return Display.Mode.class.getConstructor(int.class, int.class, int.class, float.class)
                .newInstance(id, width, height, rate);
    }

    @Test public void nativeOptionsFollowTheActivityDisplayAndItsCurrentResolution() throws ReflectiveOperationException {
        Activity activity = mock(Activity.class);
        Display display = mock(Display.class);
        when(activity.getDisplay()).thenReturn(display);
        Display.Mode active = mode(1, 2136, 3200, 120);
        Display.Mode peak = mode(2, 2136, 3200, 144);
        Display.Mode otherSize = mode(3, 1080, 1920, 240);
        when(display.getMode()).thenReturn(active);
        when(display.getRefreshRate()).thenReturn(120f);
        when(display.getSupportedModes()).thenReturn(new Display.Mode[]{active, peak, otherSize});

        LocalDisplayOptions local = new LocalDisplayOptions(activity);
        assertEquals(new Size(3200, 2136), local.orientedSize(false));
        assertEquals(new Size(2136, 3200), local.orientedSize(true));
        assertEquals(14400, local.fpsX100);
        assertFalse(PreferenceConfiguration.isSquarishScreen(display));
        Display.Mode unfolded = mode(4, 2100, 2360, 90);
        when(display.getMode()).thenReturn(unfolded);
        assertTrue(PreferenceConfiguration.isSquarishScreen(display));
    }

    @Test public void cutoutAreaKeepsRotationAndIgnoresSplitScreenSize() {
        Activity activity = mock(Activity.class);
        WindowManager windows = mock(WindowManager.class);
        WindowMetrics maximum = mock(WindowMetrics.class);
        when(activity.getWindowManager()).thenReturn(windows);
        when(windows.getMaximumWindowMetrics()).thenReturn(maximum);
        when(maximum.getBounds()).thenReturn(new Rect(0, 0, 2400, 1080), new Rect(0, 0, 1080, 2400));
        Display display = mock(Display.class);
        assertEquals(new Size(2400, 1080), LocalDisplayOptions.cutoutArea(activity, display));
        assertEquals(new Size(1080, 2400), LocalDisplayOptions.cutoutArea(activity, display));
        verify(windows, never()).getCurrentWindowMetrics();
    }

    @Test public void android13ReadsDisplayWideHdrCapabilities() throws ReflectiveOperationException {
        Display display = mock(Display.class);
        assertFalse(LocalDisplayOptions.supportsHdr10(display));
        // The API 33 framework exposes this constructor outside the public SDK.
        Display.HdrCapabilities caps = Display.HdrCapabilities.class
                .getConstructor(int[].class, float.class, float.class, float.class)
                .newInstance(new int[]{Display.HdrCapabilities.HDR_TYPE_HDR10}, 0f, 0f, 0f);
        when(display.getHdrCapabilities()).thenReturn(caps);
        assertTrue(LocalDisplayOptions.supportsHdr10(display));
        verify(display, never()).getMode();
    }

    @Test @Config(sdk = 34)
    public void android14ChecksHdrOnlyForTheActiveMode() throws ReflectiveOperationException {
        Display display = mock(Display.class);
        var constructor = Display.Mode.class.getConstructor(
                int.class, int.class, int.class, float.class, float[].class, int[].class);
        Display.Mode hlg = constructor.newInstance(1, 3840, 2160, 60f, new float[0],
                new int[]{Display.HdrCapabilities.HDR_TYPE_HLG});
        Display.Mode hdr10 = constructor.newInstance(2, 3840, 2160, 60f, new float[0],
                new int[]{Display.HdrCapabilities.HDR_TYPE_HDR10});
        when(display.getSupportedModes()).thenReturn(new Display.Mode[]{hlg, hdr10});
        when(display.getMode()).thenReturn(hlg);
        assertFalse(LocalDisplayOptions.supportsHdr10(display));
        when(display.getMode()).thenReturn(hdr10);
        assertTrue(LocalDisplayOptions.supportsHdr10(display));
        verify(display, never()).getSupportedModes();
        verify(display, never()).getHdrCapabilities();
    }

    @Test public void televisionChecksLeanbackAndTvUiEvenInNightMode() {
        Context context = mock(Context.class);
        PackageManager manager = mock(PackageManager.class);
        Resources resources = mock(Resources.class);
        Configuration config = new Configuration();
        when(context.getPackageManager()).thenReturn(manager);
        when(context.getResources()).thenReturn(resources);
        when(resources.getConfiguration()).thenReturn(config);
        config.uiMode = Configuration.UI_MODE_TYPE_NORMAL;
        assertFalse(PreferenceConfiguration.isTelevisionDevice(context));
        config.uiMode = Configuration.UI_MODE_NIGHT_YES | Configuration.UI_MODE_TYPE_TELEVISION;
        assertTrue(PreferenceConfiguration.isTelevisionDevice(context));
        config.uiMode = Configuration.UI_MODE_TYPE_NORMAL;
        when(manager.hasSystemFeature(PackageManager.FEATURE_LEANBACK)).thenReturn(true);
        assertTrue(PreferenceConfiguration.isTelevisionDevice(context));
    }
}

package com.limelight.ui.sidebar;

import static org.junit.Assert.*;

import android.graphics.Insets;
import android.util.Size;
import android.view.WindowInsets;

import com.limelight.utils.UiHelper;
import com.limelight.vibe.VibeProtocolConstants;
import com.limelight.vibe.VibeStreamProfile;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33)
public class SidebarStreamControlsTest {
    @Test public void homeGestureAndSideNavigationStayClearEvenWhenHidden() {
        WindowInsets gestures = new WindowInsets.Builder()
                .setInsets(WindowInsets.Type.mandatorySystemGestures(), Insets.of(0, 0, 0, 44))
                .setInsets(WindowInsets.Type.tappableElement(), Insets.NONE).build();
        assertEquals(44, UiHelper.navigationSpace(gestures).bottom);
        assertEquals(44, SidebarVspControlsHelper.extractSafeSystemAndCutoutInsets(gestures)[3]);
        WindowInsets buttons = new WindowInsets.Builder()
                .setInsetsIgnoringVisibility(WindowInsets.Type.navigationBars(), Insets.of(0, 0, 96, 0))
                .setVisible(WindowInsets.Type.navigationBars(), false).build();
        assertEquals(96, UiHelper.navigationSpace(buttons).right);
        assertEquals(96, SidebarVspControlsHelper.extractSafeSystemAndCutoutInsets(buttons)[2]);
    }

    @Test public void preservesCustomProfilesAndProtocolUnits() {
        Size custom = new Size(1080, 2400);
        assertTrue(SidebarStreamControls.resolutions(custom).contains(custom));
        assertTrue(SidebarStreamControls.resolutions(custom).contains(new Size(720, 1280)));
        assertEquals("59.94 FPS", SidebarStreamControls.fpsLabel(5994));
        assertEquals("12.5 Mbps", SidebarStreamControls.bitrateLabel(12500));
        VibeStreamProfile initial = new VibeStreamProfile(1280, 720, 6000, 10000);
        assertEquals(VibeProtocolConstants.RECONFIGURE_REASON_USER_BITRATE,
                new VibeStreamProfile(1280, 720, 6000, 27000).changeReason(initial));
        assertEquals(VibeProtocolConstants.RECONFIGURE_REASON_REFRESH_RATE_SWITCH,
                new VibeStreamProfile(1280, 720, 14400, 10000).changeReason(initial));
        assertEquals(VibeProtocolConstants.RECONFIGURE_REASON_ROTATION_RESIZE,
                new VibeStreamProfile(3840, 2160, 14400, 250000).changeReason(initial));
        assertFalse(new VibeStreamProfile(1281, 720, 6000, 10000).canApply());
        assertFalse(new VibeStreamProfile(1280, 720, 24001, 10000).canApply());
        assertFalse(new VibeStreamProfile(1280, 720, 6000, 1499).canApply());
    }
}

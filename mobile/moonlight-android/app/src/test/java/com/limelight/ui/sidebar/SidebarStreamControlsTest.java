package com.limelight.ui.sidebar;

import static org.junit.Assert.*;

import android.graphics.Insets;
import android.graphics.Rect;
import android.util.Size;
import android.view.View;
import android.view.WindowInsets;
import android.view.accessibility.AccessibilityNodeInfo;

import androidx.core.view.WindowInsetsCompat;
import androidx.core.view.accessibility.AccessibilityNodeInfoCompat;
import androidx.test.core.app.ApplicationProvider;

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
    private View parentWithInsets(WindowInsets insets) {
        View parent = new View(ApplicationProvider.getApplicationContext()) {
            @Override public WindowInsets getRootWindowInsets() { return insets; }
        };
        parent.layout(0, 0, 1000, 800);
        return parent;
    }

    @Test @Config(sdk = 28)
    public void legacySystemInsetsKeepTheKeyboardAndDockedEdgeClear() {
        WindowInsets insets = new WindowInsetsCompat.Builder()
                .setInsets(WindowInsetsCompat.Type.systemBars(), androidx.core.graphics.Insets.of(64, 100, 0, 270))
                .build().toWindowInsets();
        assertNotNull(insets);
        View parent = parentWithInsets(insets);
        assertTrue(FloatingBallInsetHelper.hasVisibleSystemBarOnDockedEdge(parent, false));
        assertFalse(FloatingBallInsetHelper.hasVisibleSystemBarOnDockedEdge(parent, true));
        assertEquals(new Rect(70, 106, 994, 524), FloatingBallInsetHelper.computeSafeOrbBounds(parent, 40, 6, false));
        assertArrayEquals(new int[]{64, 100, 0, 270}, SidebarVspControlsHelper.extractSafeSystemAndCutoutInsets(insets));
    }

    @Test public void floatingBallAvoidsImeButDockingDoesNotShiftForASideCutout() {
        WindowInsets insets = new WindowInsets.Builder()
                .setInsets(WindowInsets.Type.ime(), Insets.of(0, 0, 0, 260))
                .setInsetsIgnoringVisibility(WindowInsets.Type.displayCutout(), Insets.of(78, 112, 0, 0))
                .build();
        View parent = parentWithInsets(insets);
        assertFalse(FloatingBallInsetHelper.hasVisibleSystemBarOnDockedEdge(parent, false));
        assertEquals(new Rect(0, 118, 1000, 534), FloatingBallInsetHelper.computeSafeOrbBounds(parent, 40, 6, true));
        assertArrayEquals(new int[]{78, 112, 0, 0}, SidebarVspControlsHelper.extractSafeSystemAndCutoutInsets(insets));
    }

    @Test public void switchReportsBothCheckedStatesToAccessibility() {
        PillSwitchView toggle = new PillSwitchView(ApplicationProvider.getApplicationContext());
        for (boolean checked : new boolean[]{true, false}) {
            toggle.setChecked(checked, false);
            AccessibilityNodeInfo node = new AccessibilityNodeInfo();
            toggle.onInitializeAccessibilityNodeInfo(node);
            assertEquals("android.widget.Switch", node.getClassName());
            assertTrue(node.isCheckable());
            assertEquals(checked, AccessibilityNodeInfoCompat.wrap(node).isChecked());
        }
    }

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

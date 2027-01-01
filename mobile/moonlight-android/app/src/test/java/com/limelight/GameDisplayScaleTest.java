package com.limelight;

import android.app.Activity;
import android.content.Context;
import android.widget.FrameLayout;
import androidx.test.core.app.ApplicationProvider;

import com.limelight.preferences.StreamPrefContract;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.shadows.ShadowMoonBridge;
import com.limelight.profiles.ProfilesManager;
import com.limelight.vibe.HostScaleState;
import com.limelight.vibe.VibeProtocolConstants;

import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, shadows = {ShadowMoonBridge.class})
public class GameDisplayScaleTest {
    private Context context;

    @Before public void prepare() {
        context = ApplicationProvider.getApplicationContext();
        com.limelight.profiles.DeviceStreamSettings.onPaired(context, "A");
        com.limelight.profiles.DeviceStreamSettings.reset(context, "A");
    }

    private static HostScaleState status(int current, int original, int limit, int output, boolean virtual, boolean ok) {
        return HostScaleState.unpack(current | ((long) original << 10) | ((long) limit << 20)
                | (virtual ? 1L << 30 : 0) | (ok ? 1L << 31 : 0) | ((long) output << 32));
    }

    @Test public void sizeWarningIsOncePerIncidentAndDoesNotOverrideDisplayWait() {
        GameDisplayTransition transition = new GameDisplayTransition(null);
        long waiting = VibeProtocolConstants.HOST_DISPLAY_WAIT;
        long mismatch = VibeProtocolConstants.HOST_DISPLAY_MISMATCH;
        assertFalse(transition.shouldWarnSize(1, waiting));
        assertFalse(transition.shouldWarnSize(1, waiting | mismatch));
        assertTrue(transition.shouldWarnSize(1, mismatch));
        assertFalse(transition.shouldWarnSize(1, mismatch));
        assertTrue(transition.shouldWarnSize(2, mismatch));
        assertFalse(transition.shouldWarnSize(2, 0));
        assertTrue(transition.shouldWarnSize(2, mismatch));
    }

    @Test public void desktopSizeComesFromTheSameOutputAndRejectsPartialValues() {
        long packed = (42L << 32) | (3L << 30) | (250L << 20) | (125L << 10) | 150L;
        HostScaleState scale = HostScaleState.unpack(packed, 2560, 1600);
        assertEquals(42, scale.output);
        assertEquals(2560, scale.width);
        assertEquals(1600, scale.height);
        assertTrue(scale.matchesOutput(true, 2560, 1600));
        assertFalse(scale.matchesOutput(true, 1920, 1080));
        assertFalse(HostScaleState.unpack(packed & ~(1L << 30), 2560, 1600).matchesOutput(true, 2560, 1600));
        assertNull(HostScaleState.unpack(0, 2560, 1600));
        assertEquals(0, HostScaleState.unpack(packed, 0, 720).height);
        assertEquals(0, HostScaleState.unpack(packed, 65536, 720).width);
        assertEquals(0, HostScaleState.unpack(packed).width);
        assertFalse(HostScaleState.unpack(packed).matchesOutput(true, 1920, 1080));
    }

    @Test public void expiredRetryShowsActualDesktopButCannotRestoreDpiUntilConfirmed() {
        Game game = Robolectric.buildActivity(Game.class).get();
        game.displayWidth = 2560;
        game.displayHeight = 1600;
        long packed = (42L << 32) | (3L << 30) | (250L << 20) | (125L << 10) | 150L;
        HostScaleState physical = HostScaleState.unpack(packed & ~(1L << 30), 3840, 2160);
        HostScaleState oldMode = HostScaleState.unpack(packed, 1280, 720);
        HostScaleState next = HostScaleState.unpack(packed, game.displayWidth, game.displayHeight);
        GameDisplayScale scale = game.displayScale;
        assertFalse(scale.acceptQuery(physical, true, 0));
        assertSame(physical, scale.current());
        assertFalse(scale.acceptQuery(oldMode, true, 0));
        assertSame(oldMode, scale.current());
        assertFalse(scale.acceptQuery(HostScaleState.unpack(packed), true, 0));
        assertFalse(scale.acceptQuery(HostScaleState.unpack(packed & ~(1L << 31), 2560, 1600), true, 0));
        assertTrue(scale.acceptQuery(next, true, 0));
        assertSame(next, scale.current());
        assertFalse(scale.acceptQuery(next, false, 0));
        assertTrue(scale.acceptQuery(physical, false, 0));
    }

    @Test public void supportedWindowsStepsAreDiscreteAndRespectTheCurrentMonitor() {
        assertNull(HostScaleState.unpack(0));
        assertNull(status(115, 100, 150, 3, true, true));
        assertNull(status(250, 100, 200, 1, false, true));
        HostScaleState scale = status(250, 150, 350, 19, false, true);
        assertEquals(19, scale.output);
        assertEquals(150, scale.original);
        assertEquals(225, scale.adjacent(-1));
        assertEquals(300, scale.adjacent(1));
        assertEquals(350, scale.options()[scale.options().length - 1]);
        assertFalse(scale.supports(275));
        assertFalse(scale.supports(400));
        assertEquals(100, status(100, 100, 175, 1, true, true).adjacent(-1));
        assertEquals(175, status(175, 100, 175, 1, true, true).adjacent(1));
    }

    @Test public void savesOnlyConfirmedValuesPerDeviceAndOutputTypeAndCanFollowAgain() {
        assertEquals(0, GameDisplayScale.saved(context, "A", true));
        assertTrue(GameDisplayScale.saveConfirmed(context, "A", status(175, 125, 300, 1, true, true), 175, 1));
        assertEquals(175, GameDisplayScale.saved(context, "A", true));
        assertEquals(0, GameDisplayScale.saved(context, "A", false));
        assertEquals(0, GameDisplayScale.saved(context, "B", true));
        assertTrue(GameDisplayScale.saveConfirmed(context, "A", status(200, 150, 350, 2, false, true), 200, 2));
        assertFalse(GameDisplayScale.saveConfirmed(context, "A", status(150, 125, 300, 3, true, true), 150, 1));
        assertFalse(GameDisplayScale.saveConfirmed(context, "A", status(150, 125, 300, 3, true, false), 150, 3));
        assertFalse(GameDisplayScale.saveConfirmed(context, "A", status(150, 125, 300, 3, true, true), 225, 3));
        assertEquals(175, GameDisplayScale.saved(context, "A", true));
        assertTrue(GameDisplayScale.saveConfirmed(context, "A", status(125, 125, 300, 3, true, true),
                HostScaleState.FOLLOW, 3));
        assertEquals(0, GameDisplayScale.saved(context, "A", true));
        assertEquals(200, GameDisplayScale.saved(context, "A", false));
    }

    @Test public void explicitOriginalPercentageIsDifferentFromFollowing() {
        assertTrue(GameDisplayScale.saveConfirmed(context, "A", status(150, 150, 350, 2, false, true), 150, 2));
        assertEquals(150, GameDisplayScale.saved(context, "A", false));
        assertFalse(GameDisplayScale.saveConfirmed(context, "A", status(150, 200, 350, 3, false, true),
                HostScaleState.FOLLOW, 3));
        assertEquals(150, GameDisplayScale.saved(context, "A", false));
    }

    @Test public void displaySetupIsVisibleBeforeDpiConfirmationAndCanBeCancelled() {
        long hostMode = (3840L<<32) | (2160L<<16) | 12000;
        assertTrue(GameDisplayTransition.expectsVirtual(hostMode, false, false, true));
        assertTrue(GameDisplayTransition.expectsVirtual(hostMode, true, false, false));
        assertTrue(GameDisplayTransition.expectsVirtual(hostMode, false, true, false));
        assertTrue(GameDisplayTransition.expectsVirtual(hostMode | VibeProtocolConstants.HOST_PRIVACY_LOCKED,
                false, false, false));
        assertFalse(GameDisplayTransition.expectsVirtual(hostMode | VibeProtocolConstants.HOST_PRIVACY_UNSUPPORTED,
                true, true, true));
        assertFalse(GameDisplayTransition.expectsVirtual(hostMode, false, false, false));
        Activity activity = Robolectric.buildActivity(Activity.class).setup().get();
        FrameLayout root = new FrameLayout(activity);
        activity.setContentView(root);
        Game game = Robolectric.buildActivity(Game.class).get();
        game.rootView = root;
        game.prefConfig = PreferenceConfiguration.readPreferences(context);
        game.prefConfig.useVirtualDisplay = true;
        game.displayWidth = 3840;
        game.displayHeight = 2160;
        game.displayTransition.prepare(hostMode);
        assertTrue(game.displayTransition.creating());
        game.connected = true;
        game.displayTransition.begin();
        assertNotNull(root.findViewById(R.id.vibeConnectionMessage));
        game.displayTransition.confirmed(false);
        assertEquals(0,root.getChildCount());
        game.displayTransition.prepare(hostMode);
        game.displayTransition.begin();
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(
                2900, java.util.concurrent.TimeUnit.MILLISECONDS);
        assertEquals(0,root.getChildCount());
    }

    @Test public void statusOnlyAppearsForConfirmedExclusiveDisplayAndDoesNotInterceptInput() {
        Activity activity = Robolectric.buildActivity(Activity.class).setup().get();
        FrameLayout root = new FrameLayout(activity);
        Game game = Robolectric.buildActivity(Game.class).get();
        game.rootView = root;
        game.prefConfig = PreferenceConfiguration.readPreferences(context);
        game.prefConfig.useVirtualDisplay = true;
        game.prefConfig.virtualDisplayAsSecondary = true;
        game.connected = true;
        game.displayTransition.begin();
        game.displayTransition.confirmed(true);
        assertEquals(0, root.getChildCount());
        game.prefConfig.virtualDisplayAsSecondary = false;
        game.displayTransition.begin();
        game.displayTransition.confirmed(false);
        assertEquals(0, root.getChildCount());
        game.displayTransition.begin();
        game.displayTransition.confirmed(true);
        assertEquals(1, root.getChildCount());
        assertFalse(root.getChildAt(0).isClickable());
        game.onUserInteraction();
        assertEquals(0, root.getChildCount());
        game.displayTransition.begin();
        game.onUserInteraction();
        game.displayTransition.confirmed(true);
        assertEquals(0, root.getChildCount());
    }
}

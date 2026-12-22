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
        assertFalse(GameDisplayTransition.expectsVirtual(hostMode,3840,2160,false,false,true));
        assertTrue(GameDisplayTransition.expectsVirtual(hostMode,3840,2160,true,false,false));
        assertTrue(GameDisplayTransition.expectsVirtual(hostMode,3840,2160,false,true,false));
        assertFalse(GameDisplayTransition.expectsVirtual(hostMode|(1L<<49),3200,2136,false,true,true));
        assertFalse(GameDisplayTransition.expectsVirtual(hostMode,3200,2136,false,false,false));
        Activity activity = Robolectric.buildActivity(Activity.class).setup().get();
        FrameLayout root = new FrameLayout(activity);
        activity.setContentView(root);
        Game game = Robolectric.buildActivity(Game.class).get();
        game.rootView = root;
        game.prefConfig = PreferenceConfiguration.readPreferences(context);
        game.prefConfig.useVirtualDisplay = true;
        game.displayTransition.prepare(hostMode,3200,2136);
        assertTrue(game.displayTransition.creating());
        game.connected = true;
        game.displayTransition.begin();
        assertNotNull(root.findViewById(R.id.vibeConnectionMessage));
        game.displayTransition.confirmed(false);
        assertEquals(0,root.getChildCount());
        game.displayTransition.prepare(hostMode,3200,2136);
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

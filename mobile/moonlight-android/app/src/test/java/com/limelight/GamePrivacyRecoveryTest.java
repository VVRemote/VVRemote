package com.limelight;

import android.app.Activity;
import android.os.Looper;
import androidx.preference.PreferenceManager;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicReference;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import static com.limelight.preferences.StreamPrefContract.KEY_VSP_HOST_PRIVACY_SCREEN;
import static com.limelight.preferences.StreamPrefContract.KEY_VSP_HOST_PRIVACY_CURTAIN;
import android.app.Dialog;
import android.content.Context;
import android.content.Intent;
import android.view.View;
import androidx.test.core.app.ApplicationProvider;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.profiles.DeviceStreamSettings;
import com.limelight.shadows.ShadowMoonBridge;
import com.limelight.utils.VibeProgressDialog;
import com.limelight.vibe.VibeQuicNativeBridge;
import com.limelight.vibe.VibeSessionCoordinator;
import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowDialog;
import org.robolectric.shadows.ShadowLooper;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk=33, shadows={ShadowMoonBridge.class})
public class GamePrivacyRecoveryTest {
    private static final long LOCK = 1L << 48;
    private Game game;
    private VibeSessionCoordinator coord;
    private Dialog progress;
    private GamePrivacyRecovery recovery;

    @Before public void setup() {
        Context app = ApplicationProvider.getApplicationContext();
        DeviceStreamSettings.onPaired(app,"alpha");
        game = Robolectric.buildActivity(Game.class,
                new Intent(app, Game.class).putExtra(Game.EXTRA_PC_UUID,"alpha")).get();
        game.pcUuid = "alpha";
        game.setTheme(R.style.StreamTheme);
        recovery = new GamePrivacyRecovery(game);
        game.prefConfig = PreferenceConfiguration.readPreferences(game);
        game.connecting = true;
        coord = game.vibeSessionCoordinator = new VibeSessionCoordinator(game,game.prefConfig,1920,1080);
        Activity owner = Robolectric.buildActivity(Activity.class).setup().get();
        owner.setTheme(R.style.StreamTheme);
        game.connectionProgress = VibeProgressDialog.show(owner,"Connecting","Session",true);
        progress = ShadowDialog.getLatestDialog();
    }

    @After public void teardown() {
        if (recovery != null) recovery.finish();
        VibeQuicNativeBridge.setHostPrivacyScreenInterceptorForTest(null);
        if (coord != null) coord.destroy();
        if (progress != null) progress.dismiss();
    }

    private View offer() {
        coord.bindActiveTransportHandle(13L, null);
        coord.syncHostPrivacyScreenFromPackedMode(LOCK);
        game.displayTransition.prepare(LOCK, 1920, 1080);
        assertFalse(recovery.poll(coord, 13L, false, false));
        ShadowLooper.idleMainLooper();
        View unlock = progress.findViewById(R.id.vibePrivacyRecovery);
        assertTrue(unlock.isShown());
        return unlock;
    }

    private Dialog openPrompt() {
        offer().performClick();
        ShadowLooper.idleMainLooper();
        Dialog dialog = ShadowDialog.getLatestDialog();
        assertNotSame(progress, dialog);
        assertTrue(dialog.isShowing());
        assertTrue(recovery.poll(coord, 13L, false, false));
        return dialog;
    }

    @Test public void lockedHostCanBeRecoveredBeforeTheFirstPicture() {
        assertFalse(game.connected);
        offer();
        VspFirstFrameWatch watch = new VspFirstFrameWatch(0);
        assertEquals(VspFirstFrameWatch.Action.START_DECODER, watch.poll(0, 13, false, false, false));
        assertFalse(recovery.poll(coord, 13, false, false));
        assertEquals(VspFirstFrameWatch.Action.FIRST_FRAME_TIMEOUT, watch.poll(6500, 13, true, false, false));
        assertTrue(coord.isHostPrivacyScreenEnabled());
    }

    @Test public void savedPrivacyOrCurtainAloneNeverAuthorizeAnUnlock() {
        View button = progress.findViewById(R.id.vibePrivacyRecovery);
        game.prefConfig.enableHostPrivacyScreen = true;
        game.prefConfig.enableHostPrivacyCurtain = true;
        coord.bindActiveTransportHandle(13L, null);
        for (long mode : new long[]{0L, 1L << 49 | LOCK}) {
            coord.syncHostPrivacyScreenFromPackedMode(mode);
            assertFalse(recovery.poll(coord, 13L, false, false));
            assertFalse(button.isShown());
        }
        coord.syncHostPrivacyScreenFromPackedMode(LOCK);
        assertFalse(recovery.poll(coord, 0, false, false));
        assertFalse(recovery.poll(coord, 13L, false, true));
        assertFalse(recovery.poll(coord, 13L, true, false));
        assertFalse(button.isShown());
    }

    @Test public void cancellationAndReplacedHandlesDoNotReleaseAnything() {
        AtomicInteger calls = new AtomicInteger();
        VibeQuicNativeBridge.setHostPrivacyScreenInterceptorForTest((h, on, curtain) -> calls.incrementAndGet());
        Dialog dialog = openPrompt();
        dialog.findViewById(android.R.id.button2).performClick();
        ShadowLooper.idleMainLooper();
        assertFalse(recovery.poll(coord, 13, false, false));
        assertTrue(coord.isHostPrivacyScreenEnabled());
        Dialog next = openPrompt();
        coord.bindActiveTransportHandle(42L, null);
        next.findViewById(android.R.id.button1).performClick();
        ShadowLooper.idleMainLooper();
        assertFalse(recovery.poll(coord, 42, false, false));
        assertFalse(coord.canReleaseStartupPrivacy(42));
        assertEquals(0, calls.get());
    }

    @Test public void confirmationTurnsOffBothOnlyForThisPairedDevice() throws Exception {
        Context context = game.getApplicationContext();
        PreferenceManager.getDefaultSharedPreferences(context).edit().putBoolean(KEY_VSP_HOST_PRIVACY_SCREEN,true)
                .putBoolean(KEY_VSP_HOST_PRIVACY_CURTAIN,true).apply();
        DeviceStreamSettings.onPaired(context, "beta");
        DeviceStreamSettings.reset(context, "alpha");
        AtomicReference<String> command = new AtomicReference<>();
        CountDownLatch sent = new CountDownLatch(1);
        VibeQuicNativeBridge.setHostPrivacyScreenInterceptorForTest((h, on, curtain) -> {
            command.set(h + "/" + on + "/" + curtain + "/" + (Looper.myLooper() == Looper.getMainLooper()));
            sent.countDown();
            return 0;
        });
        Dialog dialog = openPrompt();
        assertNull(command.get());
        dialog.findViewById(android.R.id.button1).performClick();
        ShadowLooper.idleMainLooper();
        assertTrue(sent.await(2, TimeUnit.SECONDS));
        for (int n = 0; n < 200 && DeviceStreamSettings.storage(context, "alpha")
                .getBoolean(KEY_VSP_HOST_PRIVACY_SCREEN,true); n++) Thread.sleep(5L);
        ShadowLooper.idleMainLooper();
        assertEquals("13/false/false/false", command.get());
        assertFalse(coord.isHostPrivacyScreenEnabled());
        assertFalse(coord.isHostPrivacyCurtainEnabled());
        assertFalse(DeviceStreamSettings.read(context,"alpha").enableHostPrivacyScreen);
        assertFalse(DeviceStreamSettings.read(context,"alpha").enableHostPrivacyCurtain);
        assertTrue(DeviceStreamSettings.read(context,"beta").enableHostPrivacyScreen);
        assertTrue(PreferenceManager.getDefaultSharedPreferences(context).getBoolean(KEY_VSP_HOST_PRIVACY_CURTAIN,false));
    }

    @Test public void rejectedAndLateAcknowledgementsPreserveSettings() {
        offer();
        VibeQuicNativeBridge.setHostPrivacyScreenInterceptorForTest((h, on, curtain) -> -1);
        assertFalse(coord.releaseStartupPrivacy(13L));
        assertTrue(coord.isHostPrivacyScreenEnabled());
        VibeQuicNativeBridge.setHostPrivacyScreenInterceptorForTest((h, on, curtain) -> {
            coord.bindActiveTransportHandle(23L, null);
            return 0;
        });
        assertFalse(coord.releaseStartupPrivacy(13L));
        assertTrue(coord.isHostPrivacyScreenEnabled());
        assertFalse(coord.canReleaseStartupPrivacy(13L));
    }

    @Test @Config(qualifiers = "zh-rCN-w320dp-h640dp-night")
    public void firstPictureDismissesAnOpenPromptWithoutUnlocking() {
        AtomicInteger calls = new AtomicInteger();
        VibeQuicNativeBridge.setHostPrivacyScreenInterceptorForTest((h, on, curtain) -> calls.incrementAndGet());
        Dialog dialog = openPrompt();
        assertFalse(recovery.poll(coord, 13, true, false));
        ShadowLooper.idleMainLooper();
        assertFalse(dialog.isShowing());
        assertTrue(coord.isHostPrivacyScreenEnabled());
        assertEquals(0, calls.get());
    }

    @Test public void onlyAnExplicitDecisionHoldsTheDeadlineAndAHungRpcStillTimesOut() throws Exception {
        VspFirstFrameWatch watch = new VspFirstFrameWatch(0);
        watch.poll(0, 13, true, false, false);
        Dialog dialog = openPrompt();
        assertTrue(recovery.poll(coord, 13, false, false));
        watch.holdForDecision(20_000);
        assertEquals(VspFirstFrameWatch.Action.WAIT, watch.poll(20_000, 13, true, false, false));
        CountDownLatch resume = new CountDownLatch(1);
        CountDownLatch entered = new CountDownLatch(1);
        VibeQuicNativeBridge.setHostPrivacyScreenInterceptorForTest((h, on, curtain) -> {
            entered.countDown();
            try { resume.await(2, TimeUnit.SECONDS); }
            catch (InterruptedException e) { Thread.currentThread().interrupt(); }
            return -1;
        });
        try {
            dialog.findViewById(android.R.id.button1).performClick();
            ShadowLooper.idleMainLooper();
            assertTrue(entered.await(2, TimeUnit.SECONDS));
            assertTrue(recovery.poll(coord, 13, false, false));
            watch.holdForDecision(20_500);
            assertFalse(recovery.poll(coord, 13, false, false));
            assertEquals(VspFirstFrameWatch.Action.FIRST_FRAME_TIMEOUT, watch.poll(27_000, 13, true, false, false));
        } finally {
            resume.countDown();
        }
    }
}

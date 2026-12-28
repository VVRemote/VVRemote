package com.limelight;

import android.app.PictureInPictureUiState;
import android.content.Intent;
import android.os.Handler;
import android.os.Looper;
import android.view.Surface;
import android.view.View;
import android.widget.TextView;

import com.limelight.binding.video.MediaCodecDecoderRenderer;
import com.limelight.computers.ProbeTestSupport;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.shadows.ShadowGameManager;
import com.limelight.shadows.ShadowMoonBridge;
import com.limelight.vibe.VibeSessionCoordinator;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowLooper;

import java.util.function.BooleanSupplier;

import static org.junit.Assert.*;
import static org.mockito.Mockito.mock;
import static org.mockito.Mockito.verify;
import static org.mockito.Mockito.when;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, shadows = {ShadowMoonBridge.class, ShadowGameManager.class})
public class PipSessionRecoveryTest {
    private Game game;
    private BooleanSupplier canProbe;

    @Before public void setUp() {
        // Exercise the lifecycle callbacks without launching a decoder or a network connection.
        game = Robolectric.buildActivity(Game.class).get();
        game.setTheme(R.style.StreamTheme);
        game.timerHandler = new Handler(Looper.getMainLooper());
        game.prefConfig = new PreferenceConfiguration();
        game.prefConfig.keepStreamInBackground = true;
        game.performanceOverlayView = new View(game);
        game.notificationOverlayView = new TextView(game);
        Game.setActiveSession(game);
        canProbe = ProbeTestSupport.subscribedDevicePage(game.getApplicationContext());
    }

    @After public void cleanUp() {
        game.lifecycleHelper.stopKeepAliveServiceIfNeeded();
        game.timerHandler.removeCallbacksAndMessages(null);
        Game.clearActiveSession(game);
    }

    private void enterPip() {
        game.attemptedConnection = true;
        game.connected = true;
        game.prefConfig.enablePip = true;
        game.controlFacade.handleOnPause();
        game.onPictureInPictureModeChanged(true, game.getResources().getConfiguration());
        assertTrue(game.isHidingOverlays);
        assertFalse(canProbe.getAsBoolean());
    }

    @Test public void finishingPipAllowsProbesBeforeDestroy() {
        enterPip();
        // Android can finish the window before delivering the final lifecycle callbacks.
        game.finish();
        assertTrue(game.isFinishing());
        assertFalse(game.isDestroyed());
        assertTrue(canProbe.getAsBoolean());
        game.controlFacade.handleOnStop();
        assertTrue(game.sessionTornDown);
        assertTrue(canProbe.getAsBoolean());
    }

    @Test public void tornDownSessionCannotBlockProbesWhileActivityStillExists() {
        game.attemptedConnection = true;
        game.connected = true;
        game.teardownStreamSession(false);
        assertTrue(game.sessionTornDown);
        assertFalse(game.isFinishing());
        assertTrue(canProbe.getAsBoolean());
    }

    @Test public void backgroundFailureAllowsProbesWhileRecoveryDialogIsDeferred() {
        game.connected = true;
        game.attemptedConnection = true;
        game.controlFacade.handleOnStop();
        assertTrue(game.streamBackgrounded);
        assertFalse(canProbe.getAsBoolean());
        game.connectionTerminated(MoonBridge.ML_ERROR_NO_VIDEO_TRAFFIC);
        ShadowLooper.idleMainLooper();
        assertFalse(game.isFinishing());
        assertFalse(game.isDestroyed());
        assertTrue(game.lifecycleHelper.hasPendingBackgroundFailure());
        assertTrue(canProbe.getAsBoolean());
    }

    @Test public void startingAndReconnectingStillBlockProbesWithoutAHandle() {
        // Game registers itself before the first Surface is available.
        assertFalse(canProbe.getAsBoolean());
        game.vibeSessionCoordinator = mock(VibeSessionCoordinator.class);
        game.attemptedConnection = true;
        game.connecting = true;
        assertFalse(canProbe.getAsBoolean());
        game.connected = true;
        game.connecting = false;
        when(game.vibeSessionCoordinator.isReconnecting()).thenReturn(true);
        assertEquals(0L, game.vibeSessionCoordinator.getActiveVspClientHandle());
        assertFalse(canProbe.getAsBoolean());
    }

    @Test public void stashingAndExpandingPipKeepTheOriginalStream() {
        enterPip();
        PictureInPictureUiState state = mock(PictureInPictureUiState.class);
        when(state.isStashed()).thenReturn(true);
        game.onPictureInPictureUiStateChanged(state);
        assertFalse(canProbe.getAsBoolean());
        game.onPictureInPictureModeChanged(false, game.getResources().getConfiguration());
        assertFalse(game.isHidingOverlays);
        assertTrue(Game.hasLiveStreamSession());
        assertFalse(canProbe.getAsBoolean());
    }

    @Test public void stoppedBackgroundStreamCanReturnWithoutNewLaunchParameters() {
        enterPip();
        game.decoderRenderer = mock(MediaCodecDecoderRenderer.class);
        game.surfaceCreated = true;
        game.controlFacade.handleOnStop();
        assertTrue(game.streamBackgrounded);
        game.controlFacade.handleSurfaceDestroyed(game.attemptedConnection);
        verify(game.decoderRenderer).detachSurfaceForBackground();
        assertFalse(canProbe.getAsBoolean());

        game.controlFacade.handleNewIntent(new Intent(game, Game.class));
        game.controlFacade.handleOnStart();
        assertFalse(game.streamBackgrounded);
        Surface restored = mock(Surface.class);
        when(restored.isValid()).thenReturn(true);
        game.bootstrapHelper.onStreamSurfaceAvailable(restored);
        verify(game.decoderRenderer).attachSurface(restored);
        assertSame(game, Game.getActiveSession());
        assertTrue(Game.hasLiveStreamSession());
        assertFalse(game.sessionTornDown);
        assertFalse(canProbe.getAsBoolean());
    }

    @Test public void delayedCleanupOfDismissedPipDoesNotReleaseANewerSession() {
        enterPip();
        game.finish();
        game.controlFacade.handleOnStop();
        Game next = Robolectric.buildActivity(Game.class).get();
        next.connecting = true;
        Game.setActiveSession(next);
        try {
            game.controlFacade.handleOnDestroyCleanup();
            assertSame(next, Game.getActiveSession());
            assertFalse(canProbe.getAsBoolean());
        } finally {
            Game.clearActiveSession(next);
        }
        assertTrue(canProbe.getAsBoolean());
    }
}

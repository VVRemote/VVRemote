package com.limelight;

import android.app.Activity;
import android.view.Display;
import android.view.Surface;
import android.view.WindowManager;

import com.limelight.binding.video.MediaCodecDecoderRenderer;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.shadows.ShadowMoonBridge;
import com.limelight.ui.StreamContainer;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

import static org.junit.Assert.*;
import static org.mockito.Mockito.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, shadows = ShadowMoonBridge.class)
public class StreamDisplayRequestTest {
    private static Display.Mode mode(int id, int w, int h, float hz) throws ReflectiveOperationException {
        // The API 33 framework provides this constructor outside the public SDK.
        return Display.Mode.class.getConstructor(int.class, int.class, int.class, float.class)
                .newInstance(id, w, h, hz);
    }

    @Test public void windowAndVisibleSurfaceRequestPeakEvenWhenOsCapsRefresh() throws ReflectiveOperationException {
        try (var activity = Robolectric.buildActivity(Activity.class).setup()) {
            Activity host = activity.get();
            Game game = mock(Game.class);
            when(game.getWindow()).thenReturn(host.getWindow());
            when(game.getPackageManager()).thenReturn(host.getPackageManager());
            game.prefConfig = PreferenceConfiguration.readPreferences(host);
            game.prefConfig.fps = 60;
            game.prefConfig.reduceRefreshRate = false;
            game.prefConfig.framePacing = PreferenceConfiguration.FRAME_PACING_MAX_SMOOTHNESS;
            game.displayWidth = 1920;
            game.displayHeight = 1080;
            game.streamContainer = mock(StreamContainer.class);
            game.decoderRenderer = mock(MediaCodecDecoderRenderer.class);
            Surface output = mock(Surface.class);
            when(output.isValid()).thenReturn(true);
            when(game.streamContainer.getDisplaySurface()).thenReturn(output);

            Display screen = mock(Display.class);
            Display.Mode current = mode(1, 2136, 3200, 120);
            Display.Mode peak = mode(2, 2136, 3200, 144);
            when(screen.isValid()).thenReturn(true);
            when(screen.getMode()).thenReturn(current);
            when(screen.getRefreshRate()).thenReturn(120f);
            when(screen.getSupportedModes()).thenReturn(new Display.Mode[]{
                    current, peak, mode(3, 2136, 3200, 90), mode(4, 1080, 1920, 240)});
            GameDisplayModeHelper helper = new GameDisplayModeHelper(game);
            assertEquals(120f, helper.prepareDisplayForRendering(screen), 0);
            WindowManager.LayoutParams attrs = host.getWindow().getAttributes();
            assertEquals(2, attrs.preferredDisplayModeId);
            helper.refreshDisplayRequest();
            verify(output).setFrameRate(144f, Surface.FRAME_RATE_COMPATIBILITY_DEFAULT,
                    Surface.CHANGE_FRAME_RATE_ALWAYS);
            assertEquals(60f, game.prefConfig.fps, 0);
            assertEquals(1920, game.displayWidth);
            assertEquals(1080, game.displayHeight);

            // Returning to the current mode must also replace a stale higher vote.
            game.prefConfig.reduceRefreshRate = true;
            game.prefConfig.fps = 90;
            helper.refreshDisplayRequest();
            assertEquals(1, host.getWindow().getAttributes().preferredDisplayModeId);
            verify(output).setFrameRate(120f, Surface.FRAME_RATE_COMPATIBILITY_DEFAULT,
                    Surface.CHANGE_FRAME_RATE_ALWAYS);
            game.prefConfig.fps = 120;
            game.decoderRenderer = mock(MediaCodecDecoderRenderer.class);
            helper.refreshDisplayRequest();
            verify(game.decoderRenderer).setDisplayRefreshRequest(any());
            verify(output, times(2)).setFrameRate(144f, Surface.FRAME_RATE_COMPATIBILITY_DEFAULT,
                    Surface.CHANGE_FRAME_RATE_ALWAYS);
        }
    }

    @Test public void skipDetachedSurfacesAndKeepExternalDisplaySwitchesSeamless() {
        Surface output = mock(Surface.class);
        StreamDisplayRate.Request external = new StreamDisplayRate.Request(120, false);
        external.apply(null);
        external.apply(output);
        when(output.isValid()).thenReturn(true);
        StreamDisplayRate.Request.NONE.apply(output);
        external.apply(output);
        verify(output, times(1)).setFrameRate(120, Surface.FRAME_RATE_COMPATIBILITY_DEFAULT,
                Surface.CHANGE_FRAME_RATE_ONLY_IF_SEAMLESS);
    }
}

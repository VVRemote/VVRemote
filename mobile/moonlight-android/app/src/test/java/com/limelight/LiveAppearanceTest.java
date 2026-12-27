package com.limelight;

import static org.junit.Assert.*;
import android.app.Activity;
import android.content.Context;
import android.content.res.Configuration;
import android.view.View;
import android.view.WindowInsetsController;
import androidx.core.view.ViewCompat;
import androidx.core.view.WindowInsetsCompat;
import androidx.appcompat.app.AppCompatDelegate;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.preferences.StreamPrefContract;
import com.limelight.utils.VibeDialogs;
import com.limelight.utils.VibeConnectionStatus;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

@RunWith(RobolectricTestRunner.class)
@Config(sdk=33)
public class LiveAppearanceTest {
    public static class FocusedGame extends Game {
        android.app.PictureInPictureParams picture;
        @Override public void setPictureInPictureParams(android.app.PictureInPictureParams next) { picture = next; }
        @Override public boolean hasWindowFocus() { return true; }
    }

    @Test public void navigationBarReappearingUnderAnAlreadyVisibleStatusBarIsHiddenAgain() {
        try (var owner = Robolectric.buildActivity(Activity.class).setup()) {
            FocusedGame game = Robolectric.buildActivity(FocusedGame.class).get();
            game.prefConfig = new PreferenceConfiguration();
            game.prefConfig.fullScreen = true;
            View root = owner.get().findViewById(android.R.id.content);
            game.immersion.install(root);
            var ui = org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper());
            var controller = game.getWindow().getInsetsController();
            var bars = new WindowInsetsCompat.Builder().setVisible(WindowInsetsCompat.Type.ime(), false)
                    .setVisible(WindowInsetsCompat.Type.statusBars(), true);
            ViewCompat.dispatchApplyWindowInsets(root, bars.setVisible(WindowInsetsCompat.Type.navigationBars(), false).build());
            ui.idleFor(2, java.util.concurrent.TimeUnit.SECONDS);
            game.immersion.cancel();
            controller.setSystemBarsBehavior(WindowInsetsController.BEHAVIOR_DEFAULT);
            ViewCompat.dispatchApplyWindowInsets(root, bars.setVisible(WindowInsetsCompat.Type.navigationBars(), true).build());
            ui.idleFor(1, java.util.concurrent.TimeUnit.SECONDS);
            assertEquals(WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE,
                    controller.getSystemBarsBehavior());
            game.immersion.close();
        }
    }

    @Test public void pipAutoEnterFollowsActiveStreamAndSuppression() {
        FocusedGame game = Robolectric.buildActivity(FocusedGame.class).get();
        game.prefConfig = new PreferenceConfiguration();
        game.prefConfig.videoScaleMode = PreferenceConfiguration.ScaleMode.FIT;
        game.streamContainer = new com.limelight.ui.StreamContainer(game, null);
        game.streamContainer.layout(0, 0, 1920, 1080);
        game.connected = true;
        game.updatePipAutoEnter();
        assertNull(game.picture);
        game.prefConfig.enablePip = true;
        game.updatePipAutoEnter();
        assertTrue(game.picture.isAutoEnterEnabled());
        game.onUsbPermissionPromptStarting();
        assertFalse(game.picture.isAutoEnterEnabled());
        game.onUsbPermissionPromptCompleted();
        assertTrue(game.picture.isAutoEnterEnabled());
        game.connected = false;
        game.updatePipAutoEnter();
        assertFalse(game.picture.isAutoEnterEnabled());
    }

    @Test public void restoringFocusReassertsImmersionWithoutNeedingABackGesture() {
        try (var scenario = Robolectric.buildActivity(Activity.class).setup()) {
            Activity owner = scenario.get();
            FocusedGame game = Robolectric.buildActivity(FocusedGame.class).get();
            game.prefConfig = new PreferenceConfiguration();
            game.prefConfig.fullScreen = true;
            var ui = org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper());
            game.immersion.install(owner.findViewById(android.R.id.content));
            var controller = game.getWindow().getInsetsController();
            for (int i=0; i<3; ++i) {
                game.immersion.cancel();
                controller.setSystemBarsBehavior(WindowInsetsController.BEHAVIOR_DEFAULT);
                game.immersion.restore();
                game.hideSystemUi(350);
                ui.idleFor(64,java.util.concurrent.TimeUnit.MILLISECONDS);
                assertEquals(WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE,
                        controller.getSystemBarsBehavior());
                controller.setSystemBarsBehavior(WindowInsetsController.BEHAVIOR_DEFAULT);
                ui.idleFor(520,java.util.concurrent.TimeUnit.MILLISECONDS);
                assertEquals(WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE,
                        controller.getSystemBarsBehavior());
            }
            game.immersion.close();
            controller.setSystemBarsBehavior(WindowInsetsController.BEHAVIOR_DEFAULT);
            ui.idleFor(1,java.util.concurrent.TimeUnit.SECONDS);
            assertEquals(WindowInsetsController.BEHAVIOR_DEFAULT,controller.getSystemBarsBehavior());
        }
    }
    @Test public void themeSwitchAppliesToNewOverlaysWithoutRecreatingStream() {
        try (var scenario = Robolectric.buildActivity(Activity.class).setup()) {
            Activity owner = scenario.get();
            owner.setTheme(R.style.StreamTheme);
            var prefs = owner.getSharedPreferences(StreamPrefContract.PREFS_VIBE_UI, Context.MODE_PRIVATE);
            for (int mode : new int[]{AppCompatDelegate.MODE_NIGHT_NO,AppCompatDelegate.MODE_NIGHT_YES,AppCompatDelegate.MODE_NIGHT_NO}) {
                prefs.edit().putInt(StreamPrefContract.KEY_VIBE_NIGHT_MODE,mode).commit();
                Context themed = VibeDialogs.themed(owner);
                View notice = VibeConnectionStatus.create(owner,owner.getText(R.string.vibe_host_update_title),
                        owner.getText(R.string.vibe_host_updating),true);
                var dialog = VibeDialogs.builder(owner).setMessage("Test").create();
                dialog.show();
                for (Context ctx : new Context[]{themed, notice.getContext(), dialog.getContext()}) {
                    boolean dark = mode == AppCompatDelegate.MODE_NIGHT_YES;
                    String which = ctx == themed ? "owner" : ctx == notice.getContext() ? "banner" : "dialog";
                    assertEquals(which + " mode=" + mode, dark ? Configuration.UI_MODE_NIGHT_YES : Configuration.UI_MODE_NIGHT_NO,
                            ctx.getResources().getConfiguration().uiMode & Configuration.UI_MODE_NIGHT_MASK);
                    assertEquals(dark ? 0xff58a6ff : 0xff005cc5, ctx.getColor(R.color.vibe_primary));
                }
                dialog.dismiss();
                assertFalse(owner.isFinishing());
            }
        }
    }

    @Test public void immersiveVideoUsesTransientBarsAndHonorsTheFullscreenOption() {
        Game game = Robolectric.buildActivity(Game.class).get();
        game.prefConfig = new PreferenceConfiguration();
        game.prefConfig.fullScreen = true;
        assertTrue(StreamImmersion.fullscreen(game));
        StreamImmersion.apply(game);
        assertEquals(WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE,
                game.getWindow().getInsetsController().getSystemBarsBehavior());
        game.streamBackgrounded = true;
        assertFalse(StreamImmersion.fullscreen(game));
        game.streamBackgrounded = false;
        game.isHidingOverlays = true;
        assertFalse(StreamImmersion.fullscreen(game));
        game.isHidingOverlays = false;
        game.prefConfig.fullScreen = false;
        assertFalse(StreamImmersion.fullscreen(game));
        StreamImmersion.apply(game);
        assertEquals(WindowInsetsController.BEHAVIOR_DEFAULT,
                game.getWindow().getInsetsController().getSystemBarsBehavior());
    }
}

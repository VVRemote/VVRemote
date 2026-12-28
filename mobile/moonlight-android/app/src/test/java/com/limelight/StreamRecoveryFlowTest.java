package com.limelight;

import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.os.Handler;
import android.os.Looper;
import android.view.View;
import android.widget.Button;
import android.widget.TextView;

import androidx.appcompat.app.AlertDialog;
import androidx.appcompat.app.AppCompatActivity;

import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.shadows.ShadowGameManager;
import com.limelight.shadows.ShadowMoonBridge;
import com.limelight.utils.Dialog;

import org.junit.BeforeClass;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.Shadows;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowDialog;
import org.robolectric.shadows.ShadowLooper;

import java.util.concurrent.atomic.AtomicBoolean;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertTrue;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = {33}, shadows = {ShadowMoonBridge.class, ShadowGameManager.class})
public class StreamRecoveryFlowTest {

    @BeforeClass
    public static void suppressLogs() {
        TestLogSuppressor.install();
    }

    public static class TestHostActivity extends AppCompatActivity {}

    public static class TestGameActivity extends Game {
        boolean recreateCalled = false;

        @Override
        protected void onCreate(android.os.Bundle savedInstanceState) {
            setTheme(R.style.AppTheme);
            super.onCreate(savedInstanceState);
        }

        @Override
        public void recreate() {
            recreateCalled = true;
        }
    }

    private TestHostActivity createHostActivity() {
        ActivityController<TestHostActivity> controller = Robolectric.buildActivity(TestHostActivity.class);
        TestHostActivity activity = controller.get();
        activity.setTheme(R.style.AppTheme);
        controller.create().start().resume().visible();
        return activity;
    }

    private TestGameActivity createMinimalGameActivity(Intent launchIntent) {
        ActivityController<TestGameActivity> controller =
                Robolectric.buildActivity(TestGameActivity.class, launchIntent);
        TestGameActivity game = controller.get();
        game.setTheme(R.style.StreamTheme);
        game.timerHandler = new Handler(Looper.getMainLooper());
        game.prefConfig = PreferenceConfiguration.readPreferences(game);
        game.host = launchIntent.getStringExtra(Game.EXTRA_HOST);
        game.port = launchIntent.getIntExtra(Game.EXTRA_PORT, 47989);
        game.pcUuid = launchIntent.getStringExtra(Game.EXTRA_PC_UUID);
        game.appId = launchIntent.getIntExtra(Game.EXTRA_APP_ID, 1);
        game.connecting = true;
        return game;
    }

    @Test
    public void recoveryDialogWiresReconnectCloseHelpAndCollapsibleDiagnostics() {
        TestHostActivity activity = createHostActivity();
        AtomicBoolean reconnected = new AtomicBoolean(false);
        AtomicBoolean closed = new AtomicBoolean(false);

        Dialog.displayRecoveryDialog(
                activity,
                "Connection Error",
                "Plain-language summary.",
                "Stage: RTSP handshake\nError code: -408",
                () -> reconnected.set(true),
                () -> closed.set(true)
        );
        ShadowLooper.runUiThreadTasksIncludingDelayedTasks();

        AlertDialog dialog = (AlertDialog) ShadowDialog.getLatestDialog();
        assertNotNull("Recovery dialog should be shown", dialog);
        assertTrue(dialog.isShowing());

        View detailsContainer = dialog.findViewById(R.id.streamRecoveryDetailsContainer);
        View toggle = dialog.findViewById(R.id.streamRecoveryDetailsToggle);
        View copyBtn = dialog.findViewById(R.id.streamRecoveryCopyDetailsBtn);
        TextView diagText = dialog.findViewById(R.id.streamRecoveryDiagnosticsText);

        assertNotNull(detailsContainer);
        assertEquals("Technical details must start collapsed", View.GONE, detailsContainer.getVisibility());
        toggle.performClick();
        assertEquals("Technical details should expand on tap", View.VISIBLE, detailsContainer.getVisibility());
        assertTrue(diagText.getText().toString().contains("RTSP handshake"));

        copyBtn.performClick();
        ClipboardManager cm = (ClipboardManager) activity.getSystemService(Context.CLIPBOARD_SERVICE);
        assertNotNull(cm.getPrimaryClip());
        assertEquals(
                "Stage: RTSP handshake\nError code: -408",
                cm.getPrimaryClip().getItemAt(0).getText().toString()
        );

        Button reconnectBtn = dialog.getButton(AlertDialog.BUTTON_POSITIVE);
        assertEquals(activity.getString(R.string.stream_recovery_reconnect), reconnectBtn.getText().toString());
        reconnectBtn.performClick();
        ShadowLooper.idleMainLooper();
        assertTrue("Reconnect callback should be invoked", reconnected.get());
        assertFalse("Close callback should not run on Reconnect", closed.get());
        assertFalse("Dialog should dismiss after Reconnect", dialog.isShowing());
    }

    @Test
    public void recoveryDialogHelpLaunchesVvRemoteDocsNotMoonlightDocs() {
        TestHostActivity activity = createHostActivity();
        AtomicBoolean closed = new AtomicBoolean(false);

        Dialog.displayRecoveryDialog(
                activity,
                "Connection Error",
                "Summary",
                "Error code: -100",
                () -> {},
                () -> closed.set(true)
        );
        ShadowLooper.runUiThreadTasksIncludingDelayedTasks();

        AlertDialog dialog = (AlertDialog) ShadowDialog.getLatestDialog();
        assertNotNull(dialog);
        dialog.getButton(AlertDialog.BUTTON_NEUTRAL).performClick();
        ShadowLooper.idleMainLooper();

        assertTrue(closed.get());
        Intent started = Shadows.shadowOf(activity).getNextStartedActivity();
        assertNotNull("Help button should start documentation intent", started);
        assertNotNull(started.getData());
        String launchedUrl = started.getData().toString();
        assertTrue("Help URL must point to VVRemote docs, got: " + launchedUrl,
                launchedUrl.startsWith("https://github.com/VVRemote/VVRemote/"));
        assertFalse("Help URL must not point to moonlight-docs", launchedUrl.contains("moonlight-docs"));
    }

    @Test
    public void nonRecoverableDialogOmitsReconnectAndTracksCloseDialogs() {
        TestHostActivity activity = createHostActivity();

        Dialog.displayRecoveryDialog(
                activity,
                "Connection Error",
                activity.getString(R.string.vv_no_h264),
                "decoder=avc_unsupported",
                null,
                activity::finish
        );
        ShadowLooper.runUiThreadTasksIncludingDelayedTasks();

        AlertDialog dialog = (AlertDialog) ShadowDialog.getLatestDialog();
        assertNotNull(dialog);
        assertTrue(dialog.isShowing());
        assertEquals(
                activity.getString(R.string.stream_recovery_close),
                dialog.getButton(AlertDialog.BUTTON_POSITIVE).getText().toString()
        );
        Button negative = dialog.getButton(AlertDialog.BUTTON_NEGATIVE);
        assertTrue(negative == null || negative.getVisibility() == View.GONE);

        Dialog.closeDialogs(activity);
        assertFalse("Dialog.closeDialogs(owner) must dismiss recovery dialog", dialog.isShowing());
    }

    @Test
    public void backgroundedFailureDefersDialogUntilResumeInsteadOfFinishing() {
        Intent intent = new Intent()
                .putExtra(Game.EXTRA_HOST, "192.168.1.50")
                .putExtra(Game.EXTRA_PORT, 47989)
                .putExtra(Game.EXTRA_PC_UUID, "pc-uuid-1")
                .putExtra(Game.EXTRA_APP_ID, 42)
                .putExtra(Game.EXTRA_MESH_ENDPOINT, "10.144.0.2:47999");
        TestGameActivity game = createMinimalGameActivity(intent);
        game.streamBackgrounded = true;

        game.lifecycleHelper.handleStageFailed("control stream", 0, -408);
        ShadowLooper.runUiThreadTasks();

        assertFalse("Backgrounded failure must not finish Game immediately", game.isFinishing());
        assertTrue("Backgrounded failure must be stored for resume",
                game.lifecycleHelper.hasPendingBackgroundFailure());

        // Returning to foreground: onStart clears streamBackgrounded, onResume presents recovery dialog.
        game.controlFacade.handleOnStart();
        assertFalse(game.streamBackgrounded);
        game.controlFacade.handleOnResume();
        ShadowLooper.runUiThreadTasks();

        assertFalse("Pending failure should be consumed on resume",
                game.lifecycleHelper.hasPendingBackgroundFailure());
        AlertDialog dialog = (AlertDialog) ShadowDialog.getLatestDialog();
        assertNotNull("Recovery dialog must appear when returning to foreground", dialog);
        assertTrue(dialog.isShowing());

        // Use an independent profile and verify that restart never overwrites this device's preferences.
        com.limelight.profiles.DeviceStreamSettings.onPaired(game, game.pcUuid);
        android.content.SharedPreferences local = com.limelight.profiles.DeviceStreamSettings.storage(game, game.pcUuid);
        assertNotNull(local);
        local.edit().putInt("fps", 120).commit();
        dialog.getButton(AlertDialog.BUTTON_POSITIVE).performClick();
        ShadowLooper.idleMainLooper();
        assertTrue("Reconnect must call recreate()", game.recreateCalled);
        assertEquals(120, local.getInt("fps", 0));
        assertTrue("restartingSession flag must protect onStop from calling finish()", game.restartingSession);
        assertEquals("192.168.1.50", game.getIntent().getStringExtra(Game.EXTRA_HOST));
        assertEquals("pc-uuid-1", game.getIntent().getStringExtra(Game.EXTRA_PC_UUID));
        assertEquals(42, game.getIntent().getIntExtra(Game.EXTRA_APP_ID, -1));
        assertEquals("10.144.0.2:47999", game.getIntent().getStringExtra(Game.EXTRA_MESH_ENDPOINT));

        game.controlFacade.handleOnStop();
        assertFalse("handleOnStop during recreate() must not call game.finish()", game.isFinishing());
    }

    @Test
    public void foregroundReconnectCancelsSecondScreenFinishRunnable() {
        Intent intent = new Intent()
                .putExtra(Game.EXTRA_HOST, "192.168.1.50")
                .putExtra(Game.EXTRA_PORT, 47989)
                .putExtra(Game.EXTRA_PC_UUID, "pc-uuid-2")
                .putExtra(Game.EXTRA_APP_ID, 7);
        TestGameActivity game = createMinimalGameActivity(intent);
        game.prefConfig.enableFullExDisplay = true;

        game.lifecycleHelper.handleStageFailed("audio stream", 0, -1);
        ShadowLooper.runUiThreadTasks();

        AlertDialog dialog = (AlertDialog) ShadowDialog.getLatestDialog();
        assertNotNull(dialog);
        dialog.getButton(AlertDialog.BUTTON_POSITIVE).performClick();

        // Advance past the 2000ms second-screen finish delay; game must NOT finish because Reconnect cancelled it.
        ShadowLooper.idleMainLooper(3000, java.util.concurrent.TimeUnit.MILLISECONDS);
        assertTrue(game.recreateCalled);
        assertFalse("Reconnect must cancel finishSecondScreenRunnable", game.isFinishing());
    }

    @Test
    public void gracefulTerminationStillFinishesWithoutFailureDialog() {
        Intent intent = new Intent()
                .putExtra(Game.EXTRA_HOST, "192.168.1.50")
                .putExtra(Game.EXTRA_APP_ID, 1);
        TestGameActivity game = createMinimalGameActivity(intent);
        game.streamBackgrounded = true;

        game.lifecycleHelper.handleConnectionTerminated(MoonBridge.ML_ERROR_GRACEFUL_TERMINATION);
        ShadowLooper.runUiThreadTasks();

        assertTrue("Graceful termination should finish Game", game.isFinishing());
        assertFalse(game.lifecycleHelper.hasPendingBackgroundFailure());
    }

    @Test
    public void explicitExitWhileRecoveryIsOpenPreventsStaleReconnect() {
        TestGameActivity game = createMinimalGameActivity(new Intent()
                .putExtra(Game.EXTRA_HOST, "192.0.2.10")
                .putExtra(Game.EXTRA_APP_ID, 1));
        game.lifecycleHelper.handleStageFailed("control", 0, -408);
        ShadowLooper.runUiThreadTasks();
        AlertDialog dialog = (AlertDialog) ShadowDialog.getLatestDialog();
        assertTrue(dialog.isShowing());
        game.explicitExitRequested = true;
        dialog.getButton(AlertDialog.BUTTON_POSITIVE).performClick();
        ShadowLooper.idleMainLooper();
        assertFalse(game.recreateCalled);
    }
}

package com.limelight;

import android.app.Activity;
import android.app.Notification;
import android.content.ComponentName;
import android.content.Context;
import android.content.ContextWrapper;
import android.content.Intent;

import androidx.test.core.app.ApplicationProvider;

import com.limelight.shadows.ShadowGameManager;
import com.limelight.shadows.ShadowMoonBridge;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.utils.Dialog;
import com.limelight.vibe.VibeSessionCoordinator;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowDialog;
import org.robolectric.shadows.ShadowLooper;

import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, shadows = {ShadowMoonBridge.class, ShadowGameManager.class})
public class StreamStartupRaceTest {
    private static final class DelayedContext extends ContextWrapper {
        int stops;
        Intent queued;

        DelayedContext() { super(ApplicationProvider.getApplicationContext()); }
        @Override public Context getApplicationContext() { return this; }
        @Override public ComponentName startForegroundService(Intent intent) {
            queued = intent;
            return intent.getComponent();
        }
        @Override public boolean stopService(Intent intent) {
            ++stops;
            return true;
        }
    }

    @Test public void failedLaunchBeforeServiceCreationLetsAndroidDeliverStart() {
        DelayedContext ctx = new DelayedContext();
        assertTrue(StreamKeepAliveService.startOrUpdate(ctx, "Test", false));
        StreamKeepAliveService.stop(ctx);
        assertEquals("Foreground service stopped before onStartCommand", 0, ctx.stops);
        var service = Robolectric.buildService(StreamKeepAliveService.class).create();
        try {
            service.get().onStartCommand(ctx.queued, 0, 7);
            assertTrue(shadowOf(service.get()).getLastForegroundNotificationId() > 0);
            assertTrue(shadowOf(service.get()).isStoppedBySelf());
            assertFalse(StreamKeepAliveService.isForegroundActive());
        } finally {
            service.destroy();
        }
    }

    @Test public void cancellationBetweenCreationAndFirstCommandDoesNotStopEarly() {
        DelayedContext ctx = new DelayedContext();
        assertTrue(StreamKeepAliveService.startOrUpdate(ctx, "Test", false));
        var service = Robolectric.buildService(StreamKeepAliveService.class).create();
        try {
            StreamKeepAliveService.stop(ctx);
            ShadowLooper.idleMainLooper();
            assertEquals(0, ctx.stops);
            assertFalse(shadowOf(service.get()).isStoppedBySelf());
            service.get().onStartCommand(ctx.queued, 0, 10);
            assertTrue(shadowOf(service.get()).getLastForegroundNotificationId() > 0);
            assertEquals(10, shadowOf(service.get()).getStopSelfResultId());
        } finally {
            service.destroy();
        }
    }

    @Test public void immediateRetrySupersedesQueuedStopAndStopsWithLatestStartId() {
        DelayedContext ctx = new DelayedContext();
        Game stream = Robolectric.buildActivity(Game.class).get();
        stream.connecting = true;
        Game.setActiveSession(stream);
        var service = Robolectric.buildService(StreamKeepAliveService.class).create();
        try {
            assertTrue(StreamKeepAliveService.startOrUpdate(ctx, "First", false));
            service.get().onStartCommand(ctx.queued, 0, 1);
            assertTrue(StreamKeepAliveService.isForegroundActive());
            StreamKeepAliveService.stop(ctx);
            assertTrue(StreamKeepAliveService.startOrUpdate(ctx, "Second", true));
            service.get().onStartCommand(ctx.queued, 0, 2);
            ShadowLooper.idleMainLooper();
            assertTrue(StreamKeepAliveService.isForegroundActive());
            assertFalse(shadowOf(service.get()).isStoppedBySelf());
            Notification notice = shadowOf(service.get()).getLastForegroundNotification();
            assertEquals("stream_keep_alive", notice.getChannelId());
            assertEquals(Notification.CATEGORY_SERVICE, notice.category);
            assertEquals(Notification.VISIBILITY_PUBLIC, notice.visibility);
            assertTrue((notice.flags & Notification.FLAG_ONGOING_EVENT) != 0);
            assertEquals("Second", notice.extras.getCharSequence(Notification.EXTRA_TITLE));
            Intent resume = shadowOf(notice.contentIntent).getSavedIntent();
            assertEquals(Game.class.getName(), resume.getComponent().getClassName());
            int resumeFlags = Intent.FLAG_ACTIVITY_SINGLE_TOP | Intent.FLAG_ACTIVITY_REORDER_TO_FRONT;
            assertEquals(resumeFlags, resume.getFlags() & resumeFlags);
            assertEquals(2, notice.actions.length);
            assertEquals(ctx.getString(R.string.stream_keepalive_action_unmute), notice.actions[0].title);
            assertEquals(StreamKeepAliveService.ACTION_TOGGLE_MUTE,
                    shadowOf(notice.actions[0].actionIntent).getSavedIntent().getAction());
            assertEquals(StreamKeepAliveService.ACTION_DISCONNECT,
                    shadowOf(notice.actions[1].actionIntent).getSavedIntent().getAction());
            StreamKeepAliveService.stop(ctx);
            ShadowLooper.idleMainLooper();
            assertEquals(2, shadowOf(service.get()).getStopSelfResultId());
            assertFalse(StreamKeepAliveService.isForegroundActive());
            assertEquals(0, ctx.stops);
        } finally {
            Game.clearActiveSession(stream);
            service.destroy();
        }
    }

    @Test public void failedStandaloneLaunchExplainsThatTheSessionNeverStarted() {
        Game stream = Robolectric.buildActivity(Game.class).get();
        stream.setTheme(R.style.StreamTheme);
        stream.prefConfig = PreferenceConfiguration.readPreferences(stream);
        stream.timerHandler = new android.os.Handler(android.os.Looper.getMainLooper());
        stream.connecting = true;
        stream.vibeSessionCoordinator = new VibeSessionCoordinator(stream, stream.prefConfig, 1920, 1080);
        try {
            stream.connectionTerminated(MoonBridge.ML_ERROR_NO_VIDEO_TRAFFIC);
            ShadowLooper.idleMainLooper();
            android.app.Dialog failure = ShadowDialog.getLatestDialog();
            assertTrue(failure.isShowing());
            assertEquals(stream.getString(R.string.vibe_launch_failed),
                    failure.<android.widget.TextView>findViewById(android.R.id.message).getText().toString());
            assertFalse(stream.connecting);
            failure.<android.widget.Button>findViewById(android.R.id.button2).performClick();
            ShadowLooper.idleMainLooper();
            assertTrue(stream.isFinishing());
        } finally {
            Dialog.closeDialogs(stream);
            stream.vibeSessionCoordinator.destroy();
        }
    }

    @Test public void oldDevicePageStoppingDoesNotRemoveTheStreamFailure() {
        var devices = Robolectric.buildActivity(PcView.class).create().start().resume().pause();
        Dialog.displayDialog(devices.get(), "Devices", "Previous screen", false);
        android.app.Dialog previous = ShadowDialog.getLatestDialog();
        Activity stream = Robolectric.buildActivity(Activity.class).setup().get();
        stream.setTheme(R.style.StreamTheme);
        Dialog.displayDialog(stream, "Stream", "Connection failed", true);
        android.app.Dialog failure = ShadowDialog.getLatestDialog();
        assertTrue(failure.isShowing());
        devices.stop();
        ShadowLooper.idleMainLooper();
        assertFalse(previous.isShowing());
        assertTrue("Old screen dismissed the new screen's error", failure.isShowing());
        failure.<android.widget.Button>findViewById(android.R.id.button1).performClick();
        ShadowLooper.idleMainLooper();
        assertTrue(stream.isFinishing());
        devices.destroy();
    }
}

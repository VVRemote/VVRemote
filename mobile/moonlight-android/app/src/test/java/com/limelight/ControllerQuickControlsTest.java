package com.limelight;

import android.app.Activity;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import com.limelight.profiles.DeviceStreamSettings;
import android.graphics.RectF;
import android.os.Looper;
import android.os.PersistableBundle;
import android.view.View;
import android.widget.FrameLayout;
import androidx.test.core.app.ApplicationProvider;

import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.preferences.StreamBitrate;
import com.limelight.shadows.ShadowMoonBridge;
import com.limelight.vibe.VibeLocalCursorOverlayView;
import com.limelight.vibe.VibeSessionCoordinator;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.Shadows;
import org.robolectric.annotation.Config;

import java.nio.charset.StandardCharsets;
import java.util.Arrays;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.function.BooleanSupplier;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk=33, shadows={ShadowMoonBridge.class})
public class ControllerQuickControlsTest {
    @Test public void bitrateSortedWithoutRoundingOrOverflow() {
        for (int kbps : new int[] {1500, 99000, 100000, 100125, 120000, 250000}) {
            int[] choices = StreamBitrate.choices(kbps);
            assertTrue(Arrays.binarySearch(choices, kbps) >= 0);
            for (int i=1; i<choices.length; i++) assertTrue(choices[i] > choices[i-1]);
            assertEquals(kbps, StreamBitrate.parse(StreamBitrate.mbps(kbps)));
        }
        assertEquals(123456, StreamBitrate.parse("123,456"));
        for (String text : new String[] {"1.499","0","-5","250.001","1e2","2.2222","251","","NaN"}) {
            assertEquals(-1, StreamBitrate.parse(text));
        }
    }

    @org.robolectric.annotation.GraphicsMode(org.robolectric.annotation.GraphicsMode.Mode.NATIVE)
    @Test public void projectedCursorClipsPanAndRespectsSoftwareMouseAndHiddenState() {
        Context app = ApplicationProvider.getApplicationContext();
        FrameLayout root = new FrameLayout(app), container = new FrameLayout(app);
        View image = new View(app);
        root.addView(container);
        container.addView(image);
        root.layout(0,0,1280,900);
        container.layout(0,0,1280,900);
        image.layout(0,90,1280,810);
        RectF bounds = new RectF(), clip = new RectF();
        float[] point = new float[2];
        assertTrue(GameCursorRenderer.project(image,root,0,1,point,bounds,clip));
        assertEquals(809,point[1],0.1);
        assertEquals(90,clip.top,0.1);
        image.setTranslationX(-60);
        assertFalse(GameCursorRenderer.project(image,root,0,0,point,bounds,clip));
        assertTrue(GameCursorRenderer.project(image,root,1,1,point,bounds,clip));
        VibeLocalCursorOverlayView cursor = new VibeLocalCursorOverlayView(app);
        cursor.setUserEnabled(true);
        cursor.updatePointerPosition(100,120);
        assertEquals(View.VISIBLE,cursor.getVisibility());
        android.graphics.Region transparent = new android.graphics.Region(0,0,1280,900);
        assertFalse(cursor.gatherTransparentRegion(transparent));
        assertTrue("The translated pointer can visit any part of the video",transparent.isEmpty());
        cursor.setSuppressed(true);
        cursor.updatePointerPosition(150,150);
        assertEquals(View.GONE,cursor.getVisibility());
        cursor.setUserEnabled(false);
        cursor.setSuppressed(false);
        assertEquals(View.GONE,cursor.getVisibility());
        cursor.setUserEnabled(true);
        cursor.applyWireCursorShapeMessage(0,10,false,10,0,0,0,0,null);
        assertEquals(View.GONE,cursor.getVisibility());
        cursor.updatePointerPosition(-1,-1);
        cursor.applyWireCursorShapeMessage(0,2,true,2,0,0,0,0,null);
        assertEquals(View.GONE,cursor.getVisibility());
    }

    private void await(BooleanSupplier condition) throws Exception {
        long deadline = System.nanoTime() + 2000000000L;
        do {
            Shadows.shadowOf(Looper.getMainLooper()).idle();
            if (condition.getAsBoolean()) return;
            Thread.sleep(4);
        } while (System.nanoTime() < deadline);
        fail("Expected callback not received");
    }

    @Test public void rejectedSubscriptionDoesNotPersistAnOptOut() throws Exception {
        Context app = ApplicationProvider.getApplicationContext();
        DeviceStreamSettings.onPaired(app, "clipboard-host");
        Game game = Robolectric.buildActivity(Game.class, new Intent(app, Game.class)
                .putExtra(Game.EXTRA_PC_UUID, "clipboard-host")).get();
        game.prefConfig = PreferenceConfiguration.readPreferences(game);
        game.connected = true;
        game.clipboardManager = (ClipboardManager)app.getSystemService(Context.CLIPBOARD_SERVICE);
        game.vibeSessionCoordinator = new VibeSessionCoordinator(game, game.prefConfig, 1280, 720);
        game.vibeSessionCoordinator.bindActiveTransportHandle(3021L,null);
        AtomicInteger attempts = new AtomicInteger();
        GameClipboardSyncHelper sync = new GameClipboardSyncHelper(game, (handle, action, data) -> {
            if (action == GameClipboardSyncHelper.SUBSCRIBE) attempts.incrementAndGet();
            return null;
        });
        try {
            assertTrue(game.prefConfig.smartClipboardSync);
            sync.start();
            await(() -> !game.prefConfig.smartClipboardSync);
            assertEquals(1, attempts.get());
            assertTrue(PreferenceConfiguration.readPreferences(game).smartClipboardSync);
            assertTrue(PreferenceConfiguration.readPreferences(app).smartClipboardSync);
        } finally {
            sync.close();
            game.vibeSessionCoordinator.destroy();
        }
    }

    @Test public void privacyAvailabilityAndActualLockAreIndependent() {
        Activity a = Robolectric.buildActivity(Activity.class).setup().get();
        var coord = new VibeSessionCoordinator(a, PreferenceConfiguration.readPreferences(a), 1280, 720);
        try {
            coord.syncHostPrivacyScreenFromPackedMode((1L << 49) | (1920L << 32));
            assertFalse(coord.isPrivacyAvailable());
            assertFalse(coord.isHostPrivacyScreenEnabled());
            coord.syncHostPrivacyScreenFromPackedMode((1L << 48) | (1920L << 32));
            assertTrue(coord.isPrivacyAvailable());
            assertTrue(coord.isHostPrivacyScreenEnabled());
            assertTrue(coord.isHostPrivacyCurtainEnabled());
        } finally { coord.destroy(); }
    }

    @Test public void clipboardUsesChangeNotificationsWithoutInitialPushOrFeedback() throws Exception {
        Activity a = Robolectric.buildActivity(Activity.class).setup().get();
        Game game = Robolectric.buildActivity(Game.class).get();
        game.prefConfig = PreferenceConfiguration.readPreferences(a);
        game.prefConfig.smartClipboardSync = true;
        game.prefConfig.smartClipboardSyncToast = false;
        game.connected = true;
        game.vibeSessionCoordinator = new VibeSessionCoordinator(a,game.prefConfig,1280,720);
        game.vibeSessionCoordinator.bindActiveTransportHandle(3020L,null);
        ClipboardManager clipboard = (ClipboardManager)a.getSystemService(Context.CLIPBOARD_SERVICE);
        game.clipboardManager = clipboard;
        clipboard.setPrimaryClip(ClipData.newPlainText("test","pre-session"));
        LinkedBlockingQueue<byte[]> pushes = new LinkedBlockingQueue<>();
        // Each transport has its own feed. A late EOF from the retired
        // transport must not be consumed by the newly bound receiver.
        LinkedBlockingQueue<byte[]> reboundPushes = new LinkedBlockingQueue<>();
        LinkedBlockingQueue<String> uploads = new LinkedBlockingQueue<>();
        AtomicInteger waits = new AtomicInteger();
        final byte[] stop = new byte[0];
        GameClipboardSyncHelper sync = new GameClipboardSyncHelper(game, (handle, action, text) -> {
            LinkedBlockingQueue<byte[]> feed = handle == 3099L ? reboundPushes : pushes;
            if (action == GameClipboardSyncHelper.SEND) uploads.offer(new String(text,StandardCharsets.UTF_8));
            if (action == GameClipboardSyncHelper.WAIT) {
                waits.incrementAndGet();
                try { byte[] value = feed.take(); return value == stop ? null : value; }
                catch (InterruptedException e) { return null; }
            }
            if (action == GameClipboardSyncHelper.STOP) feed.offer(stop);
            return new byte[0];
        });
        try {
            sync.start();
            sync.handleFocusChange(true);
            await(() -> waits.get() == 1);
            assertTrue(uploads.isEmpty());
            clipboard.setPrimaryClip(ClipData.newPlainText("test","local-日本語"));
            await(() -> !uploads.isEmpty());
            assertEquals("local-日本語",uploads.poll());
            pushes.offer("remote-中文".getBytes(StandardCharsets.UTF_8));
            await(() -> waits.get() == 2 && GameClipboardSyncHelper.received(clipboard.getPrimaryClipDescription()));
            assertEquals("remote-中文",clipboard.getPrimaryClip().getItemAt(0).getText());
            assertTrue(uploads.isEmpty());
            ClipData secret = ClipData.newPlainText("test","sensitive");
            PersistableBundle flags = new PersistableBundle();
            flags.putBoolean(GameClipboardSyncHelper.SENSITIVE,true);
            secret.getDescription().setExtras(flags);
            clipboard.setPrimaryClip(secret);
            assertNull(GameClipboardSyncHelper.localText(secret));
            sync.handleFocusChange(false);
            pushes.offer("deferred".getBytes(StandardCharsets.UTF_8));
            await(() -> waits.get() == 3);
            assertEquals("sensitive",clipboard.getPrimaryClip().getItemAt(0).getText());
            sync.handleFocusChange(true);
            assertEquals("deferred",clipboard.getPrimaryClip().getItemAt(0).getText());
            assertNull(uploads.poll(80,TimeUnit.MILLISECONDS));
            sync.toggle();
            clipboard.setPrimaryClip(ClipData.newPlainText("test","after-stop"));
            assertNull(uploads.poll(80,TimeUnit.MILLISECONDS));
            assertEquals(3,waits.get());
            sync.toggle();
            await(() -> waits.get() == 4);
            game.vibeSessionCoordinator.bindActiveTransportHandle(3099L,null);
            sync.rebindIfNeeded();
            await(() -> waits.get() == 5);
            pushes.offer(stop);
            reboundPushes.offer("after-rebind".getBytes(StandardCharsets.UTF_8));
            await(() -> "after-rebind".contentEquals(clipboard.getPrimaryClip().getItemAt(0).getText()));
            assertTrue(game.prefConfig.smartClipboardSync);
        } finally {
            pushes.offer(stop);
            reboundPushes.offer(stop);
            sync.close();
            game.vibeSessionCoordinator.destroy();
        }
    }
}

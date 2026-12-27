package com.limelight;

import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import androidx.preference.PreferenceManager;
import androidx.test.core.app.ApplicationProvider;

import com.limelight.computers.ComputerDatabaseManager;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.PairingManager;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.preferences.StreamRouteProfile;
import com.limelight.profiles.DeviceStreamSettings;
import com.limelight.profiles.ProfilesManager;
import com.limelight.shadows.ShadowMoonBridge;
import com.limelight.vibe.VibeSessionCoordinator;
import com.limelight.vibe.VibeStreamProfile;

import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;

import static com.limelight.preferences.StreamPrefContract.*;
import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk=33, shadows={ShadowMoonBridge.class})
public class DeviceStreamSettingsTest {
    private Context app;
    private SharedPreferences defaults;
    private Game game;
    @Before public void setup() {
        app = ApplicationProvider.getApplicationContext();
        defaults = PreferenceManager.getDefaultSharedPreferences(app);
        defaults.edit().putInt(KEY_BITRATE_KBPS, 24000).putString(KEY_FPS, "90")
                .putString(KEY_RESOLUTION, "1920x1080").putBoolean(KEY_DIRECT_TOUCH, true).apply();
        game = Robolectric.buildActivity(Game.class,
                new Intent(app, Game.class).putExtra(Game.EXTRA_PC_UUID, "alpha")).get();
    }

    @Test public void pairsFollowDefaultsAndForgetEvenOffline() {
        ComputerDatabaseManager db = new ComputerDatabaseManager(app);
        ComputerDetails pc = new ComputerDetails();
        pc.name = "work";
        pc.uuid = "alpha";
        pc.pairState = PairingManager.PairState.NOT_PAIRED;
        assertTrue(db.updateComputer(pc));
        assertNull(DeviceStreamSettings.storage(app, "alpha"));
        pc.pairState = PairingManager.PairState.PAIRED;
        assertTrue(db.updateComputer(pc));
        defaults.edit().putInt(KEY_BITRATE_KBPS, 9000).putString(KEY_FPS, "60")
                .putString(KEY_RESOLUTION, "1280x720").putBoolean(KEY_SMART_CLIPBOARD_SYNC, false).apply();
        pc.name = "other";
        assertTrue(db.updateComputer(pc));
        PreferenceConfiguration first = PreferenceConfiguration.readPreferences(game);
        assertEquals(9000, first.bitrate);
        assertEquals(60f, first.fps, 0);
        assertFalse(first.smartClipboardSync);
        DeviceStreamSettings.onPaired(app, "beta");
        assertFalse(DeviceStreamSettings.read(app, "beta").smartClipboardSync);
        assertFalse(PreferenceConfiguration.readPreferences(app).smartClipboardSync);
        ProfilesManager.getInstance().writeScopedBoolean(game, KEY_DIRECT_TOUCH, false);
        assertFalse(PreferenceConfiguration.readPreferences(game).enableMultiTouchScreen);
        assertTrue(PreferenceConfiguration.readPreferences(app).enableMultiTouchScreen);
        assertTrue(DeviceStreamSettings.read(app, "beta").enableMultiTouchScreen);
        db.deleteComputer(pc);
        assertNull(DeviceStreamSettings.storage(app, "alpha"));
        ProfilesManager.getInstance().writeScopedBoolean(game, KEY_DIRECT_TOUCH, false);
        assertNull(DeviceStreamSettings.storage(app, "alpha"));
        assertTrue(defaults.getBoolean(KEY_DIRECT_TOUCH, false));
        assertTrue(db.updateComputer(pc));
        assertEquals(9000, DeviceStreamSettings.read(app, "alpha").bitrate);
        db.close();
    }

    @Test public void onlyEditedOptionsOverrideAndMayFollowAgainWithoutResettingViewport() {
        DeviceStreamSettings.onPaired(app, "alpha");
        DeviceStreamSettings.onPaired(app, "beta");
        SharedPreferences local = DeviceStreamSettings.storage(app, "alpha");
        assertNotNull(local);
        assertTrue(DeviceStreamSettings.overrides(app, "alpha").isEmpty());
        ProfilesManager.getInstance().writeScopedInt(game, KEY_BITRATE_KBPS, 36000);
        ProfilesManager.getInstance().writeScopedBoolean(game, KEY_DIRECT_TOUCH, false);
        local.edit().putFloat(KEY_ZOOM_SCALE, 2f).putFloat(KEY_PAN_OFFSET_X, -120f)
                .putInt(DeviceStreamSettings.scaleKey(true), 150).apply();
        defaults.edit().putString(KEY_FPS, "120").putInt(KEY_BITRATE_KBPS, 48000)
                .putFloat(KEY_ZOOM_SCALE, 3f).apply();
        assertEquals(120f, DeviceStreamSettings.read(app, "alpha").fps, 0);
        assertEquals(36000, DeviceStreamSettings.read(app, "alpha").bitrate);
        assertEquals(48000, DeviceStreamSettings.read(app, "beta").bitrate);
        assertEquals(1f, DeviceStreamSettings.read(app, "beta").zoomScale, 0);
        DeviceStreamSettings.follow(app, "alpha", Arrays.asList(KEY_BITRATE_KBPS, KEY_ZOOM_SCALE));
        assertFalse(DeviceStreamSettings.read(app, "alpha").enableMultiTouchScreen);
        assertEquals(48000, DeviceStreamSettings.read(app, "alpha").bitrate);
        defaults.edit().putInt(KEY_BITRATE_KBPS, 54000).apply();
        assertEquals(54000, DeviceStreamSettings.read(app, "alpha").bitrate);
        DeviceStreamSettings.reset(app, "alpha");
        assertTrue(DeviceStreamSettings.read(app, "alpha").enableMultiTouchScreen);
        assertTrue(DeviceStreamSettings.overrides(app, "alpha").isEmpty());
        assertEquals(2f, DeviceStreamSettings.read(app, "alpha").zoomScale, 0);
        assertEquals(-120f, DeviceStreamSettings.read(app, "alpha").panOffsetX, 0);
        assertEquals(150, local.getInt(DeviceStreamSettings.scaleKey(true), 0));
    }

    @Test public void oldCopiesDropOnlyUnchangedFieldsAndKeepExplicitExperimentChoices() {
        SharedPreferences local = app.getSharedPreferences(DeviceStreamSettings.fileName("alpha"), 0);
        local.edit().putString("_pair_generation", "fixture").putString(KEY_FPS, "90")
                .putInt(KEY_BITRATE_KBPS, 33000).putInt(KEY_EXPERIMENT_REQUESTS, 0).apply();
        assertEquals(33000, DeviceStreamSettings.read(app, "alpha").bitrate);
        defaults.edit().putString(KEY_FPS,"60").putInt(KEY_EXPERIMENT_REQUESTS, 32).apply();
        assertEquals(60f, DeviceStreamSettings.read(app, "alpha").fps, 0);
        assertEquals(0, DeviceStreamSettings.read(app, "alpha").experimentRequests);
        assertFalse(local.contains(KEY_FPS));
        assertEquals("fixture", local.getString("_pair_generation", null));
    }

    @Test public void liveBitrateEditKeepsInheritedRouteResolutionAndFps() {
        defaults.edit().putString(KEY_P2P_RESOLUTION, "1920x1080").putString(KEY_P2P_FPS, "60").apply();
        DeviceStreamSettings.onPaired(app, "alpha");
        StreamRouteProfile.saveLiveEdit(game, "alpha", StreamRouteProfile.TIER_P2P,
                new VibeStreamProfile(1920,1080,6000,24000,false,false),
                new VibeStreamProfile(1920,1080,6000,18000,false,false),
                false,false,false,false);
        assertEquals(java.util.Collections.singleton(KEY_P2P_BITRATE_KBPS), DeviceStreamSettings.overrides(app,"alpha"));
        defaults.edit().putString(KEY_P2P_RESOLUTION,"2560x1440").putString(KEY_P2P_FPS,"90").apply();
        StreamRouteProfile selected = DeviceStreamSettings.read(game, "alpha").routeProfile;
        assertEquals("2560x1440", selected.rawResolutionChoice(StreamRouteProfile.TIER_P2P));
        assertEquals("90", selected.rawFpsChoice(StreamRouteProfile.TIER_P2P));
        assertEquals(18000, selected.rawBitrateKbps(StreamRouteProfile.TIER_P2P));
    }

    @Test public void sidebarOnlyChangesVisibilityAndPreservesTheSelectedHud() {
        defaults.edit().putBoolean(KEY_ENABLE_PERF_OVERLAY_LITE, false)
                .putBoolean(KEY_ENABLE_PERF_OVERLAY_BOTTOM, false)
                .putBoolean(KEY_ENABLE_PERF_OVERLAY_DIALOG, true).apply();
        DeviceStreamSettings.onPaired(app,"alpha");
        DeviceStreamSettings.saveHud(game, false);
        DeviceStreamSettings.saveHud(game, true);
        PreferenceConfiguration config = PreferenceConfiguration.readPreferences(game);
        assertTrue(config.enablePerfOverlay);
        assertFalse(config.enablePerfOverlayLite);
        assertFalse(config.enablePerfOverlayBottom);
        assertTrue(config.enablePerfOverlayLiteDialog);
    }

    @Test public void liveChangesArePerPcAndPreserveUneditedFollowModesAndSharedKeys() {
        defaults.edit().putString(KEY_RESOLUTION, FOLLOW_HOST).putString(KEY_KEYBOARD_SCHEME, "one").apply();
        DeviceStreamSettings.onPaired(app, "alpha");
        DeviceStreamSettings.onPaired(app, "beta");
        VibeStreamProfile start = new VibeStreamProfile(3200, 2136, 9000, 24000, true, false);
        VibeStreamProfile next = new VibeStreamProfile(3200, 2136, 9000, 64000, true, false);
        DeviceStreamSettings.saveVideo(game, "alpha", start, next, true);
        defaults.edit().putString(KEY_KEYBOARD_SCHEME, "two").putBoolean(KEY_ENABLE_PERF_OVERLAY, false).apply();
        assertEquals("two", DeviceStreamSettings.effective(game, "alpha").getString(KEY_KEYBOARD_SCHEME, ""));
        assertTrue(PreferenceConfiguration.readPreferences(game).followHostResolution);
        PreferenceConfiguration afterLanEdit = PreferenceConfiguration.readPreferences(game);
        assertEquals(64000, afterLanEdit.bitrate);
        assertTrue(afterLanEdit.routeProfile.followsLanBitrate(StreamRouteProfile.TIER_P2P));
        assertTrue(afterLanEdit.routeProfile.followsLanBitrate(StreamRouteProfile.TIER_RELAY));
        assertEquals(64000, afterLanEdit.routeProfile.effectiveBitrateKbps(StreamRouteProfile.TIER_P2P));
        assertEquals(64000, afterLanEdit.routeProfile.effectiveBitrateKbps(StreamRouteProfile.TIER_RELAY));
        VibeStreamProfile p2pOverride = new VibeStreamProfile(2560, 1440, 6000, 28000, false, false);
        VibeStreamProfile relayOverride = new VibeStreamProfile(1920, 1080, 6000, 12000, false, false);
        StreamRouteProfile.saveExplicitLiveEdit(
                game, "alpha", StreamRouteProfile.TIER_P2P, afterLanEdit, next, p2pOverride,
                false, false, false);
        StreamRouteProfile.saveExplicitLiveEdit(
                game, "alpha", StreamRouteProfile.TIER_RELAY, afterLanEdit, next, relayOverride,
                true, true, false);
        PreferenceConfiguration tiered = PreferenceConfiguration.readPreferences(game);
        assertEquals(64000, tiered.bitrate);
        assertEquals(64000, tiered.routeProfile.effectiveBitrateKbps(StreamRouteProfile.TIER_LAN));
        assertEquals(28000, tiered.routeProfile.effectiveBitrateKbps(StreamRouteProfile.TIER_P2P));
        assertEquals("2560x1440", tiered.routeProfile.effectiveResolutionChoice(StreamRouteProfile.TIER_P2P));
        assertEquals("60", tiered.routeProfile.effectiveFpsChoice(StreamRouteProfile.TIER_P2P));
        assertEquals(12000, tiered.routeProfile.effectiveBitrateKbps(StreamRouteProfile.TIER_RELAY));
        assertTrue(tiered.routeProfile.followsLanResolution(StreamRouteProfile.TIER_RELAY));
        assertTrue(tiered.routeProfile.followsLanFps(StreamRouteProfile.TIER_RELAY));
        assertEquals(24000, PreferenceConfiguration.readPreferences(app).bitrate);
        assertEquals(24000, DeviceStreamSettings.read(app, "beta").bitrate);
        DeviceStreamSettings.saveHud(game, true);
        assertTrue(PreferenceConfiguration.readPreferences(game).enablePerfOverlayLite);
        assertTrue(PreferenceConfiguration.readPreferences(game).enablePerfOverlayBottom);
        assertTrue(PreferenceConfiguration.readPreferences(game).enablePerfOverlay);
        assertFalse(PreferenceConfiguration.readPreferences(app).enablePerfOverlay);
        DeviceStreamSettings.reset(app, "alpha");
        assertEquals(24000, PreferenceConfiguration.readPreferences(game).bitrate);
        assertFalse(PreferenceConfiguration.readPreferences(game).enablePerfOverlay);
    }

    @Test public void oldExperimentOptOutCannotChangeTheRegularFormatPreference() {
        defaults.edit().putInt(KEY_EXPERIMENT_REQUESTS, 0).remove(KEY_VIDEO_FORMAT).apply();
        DeviceStreamSettings.onPaired(app, "alpha");
        assertEquals(PreferenceConfiguration.FormatOption.AUTO, DeviceStreamSettings.read(app,"alpha").videoFormat);
        assertEquals("auto", app.getResources().getStringArray(R.array.video_format_values)[0]);
        assertEquals(app.getString(R.string.videoformat_auto),
                app.getResources().getStringArray(R.array.video_format_names)[0]);
        SharedPreferences device = DeviceStreamSettings.storage(app, "alpha");
        device.edit().putInt(KEY_EXPERIMENT_REQUESTS, 16 | 32).putString(KEY_VIDEO_FORMAT, "forceh265").apply();
        assertEquals(32, DeviceStreamSettings.read(app, "alpha").experimentRequests);
        assertEquals(PreferenceConfiguration.FormatOption.FORCE_HEVC, DeviceStreamSettings.read(app, "alpha").videoFormat);
        device.edit().putInt(KEY_EXPERIMENT_REQUESTS, 0).apply();
        assertEquals(PreferenceConfiguration.FormatOption.FORCE_HEVC, DeviceStreamSettings.read(app, "alpha").videoFormat);
        DeviceStreamSettings.forget(app, "alpha");
    }

    @Test public void hostCapabilitiesNeverSetRequestsOrLeakAcrossPairings() {
        DeviceStreamSettings.onPaired(app,"alpha");
        DeviceStreamSettings.onPaired(app,"beta");
        assertEquals(-1, DeviceStreamSettings.capabilities(app,"alpha",0));
        assertEquals(0, DeviceStreamSettings.capabilities(app,"alpha",1L << 56));
        assertEquals(-1, DeviceStreamSettings.capabilities(app,"beta",0));
        assertEquals(127, DeviceStreamSettings.capabilities(app,"alpha",(1L<<56)|(127L<<48)|0x101L));
        assertEquals(127, DeviceStreamSettings.capabilities(app,"alpha",0));
        assertEquals(0, DeviceStreamSettings.read(app,"alpha").experimentRequests);
        defaults.edit().putInt(KEY_EXPERIMENT_REQUESTS,127).apply();
        assertEquals(111,DeviceStreamSettings.read(app,"alpha").experimentRequests);
        ProfilesManager.getInstance().writeScopedInt(game,KEY_EXPERIMENT_REQUESTS,0);
        assertEquals(0,DeviceStreamSettings.read(app,"alpha").experimentRequests);
        assertEquals(111,DeviceStreamSettings.read(app,"beta").experimentRequests);
        assertEquals(0x17f,GameExperimentSwitch.wire(127,true));
        assertEquals(0x100,GameExperimentSwitch.wire(0,true));
        DeviceStreamSettings.forget(app,"alpha");
        assertEquals(-1,DeviceStreamSettings.capabilities(app,"alpha",0));
    }

    @Test public void oneShotProbeStopsEvenIfEnableAckArrivesAfterToggleOff() {
        game.prefConfig = PreferenceConfiguration.readPreferences(app);
        game.prefConfig.enablePerfOverlay = false;
        game.vibeSessionCoordinator = new VibeSessionCoordinator(game, game.prefConfig, 1280, 720);
        game.vibeSessionCoordinator.bindActiveTransportHandle(3020L, null);
        List<Boolean> commands = new ArrayList<>();
        List<Runnable> delayed = new ArrayList<>();
        SessionNetworkDebug debug = new SessionNetworkDebug(game, (handle, on) -> {
            commands.add(on); return true;
        }, delayed::add);
        debug.toggle(() -> {});
        assertFalse(debug.enabled());
        assertTrue(delayed.isEmpty());
        game.prefConfig.enablePerfOverlay = true;
        debug.toggle(() -> {});
        assertTrue(debug.enabled());
        game.prefConfig.enablePerfOverlay = false;
        debug.stop();
        for (Runnable job : delayed) job.run();
        assertFalse(debug.enabled());
        assertFalse(game.vibeSessionCoordinator.isWireObservabilityEnabled());
        assertEquals(Arrays.asList(true, false), commands);
        assertFalse(defaults.contains("checkbox_vsp_wire_e2e_timestamps"));
        game.vibeSessionCoordinator.destroy();
    }
}

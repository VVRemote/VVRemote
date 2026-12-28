package com.limelight;

import android.content.Context;
import android.content.Intent;
import android.os.Build;
import android.view.View;
import android.widget.GridView;
import android.widget.TextView;

import androidx.preference.PreferenceManager;
import androidx.test.core.app.ApplicationProvider;

import com.limelight.grid.PcGridAdapter;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.PairingManager.PairState;
import com.limelight.preferences.GlPreferences;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.preferences.StreamPrefContract;
import com.limelight.shadows.ShadowGameManager;
import com.limelight.shadows.ShadowMoonBridge;
import com.limelight.vibe.VibeEd25519IdentityManager;
import com.limelight.vibe.VibeHostDiscoveryBridge;

import org.junit.After;
import org.junit.Before;
import org.junit.BeforeClass;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowLooper;

import static org.junit.Assert.*;
import static org.robolectric.Shadows.shadowOf;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, shadows = {ShadowMoonBridge.class, ShadowGameManager.class})
public class PcViewPipRecoveryTest {
    private static final String KEY = "ca".repeat(32);
    private static final String ID = VibeHostDiscoveryBridge.deriveUuidFromEd25519Hex(KEY);
    private final ComputerDetails pc = new ComputerDetails();
    private VibeEd25519IdentityManager identities;
    private Game stream;
    private ActivityController<PcView> owner;
    private PcView devices;
    private GridView grid;
    private PcGridAdapter adapter;

    @BeforeClass public static void suppressLogs() { TestLogSuppressor.install(); }

    @Before public void setUp() {
        Context app = ApplicationProvider.getApplicationContext();
        PreferenceManager.getDefaultSharedPreferences(app).edit()
                .putBoolean(StreamPrefContract.KEY_AUTO_CHECK_UPDATES, false)
                .putBoolean(StreamPrefContract.KEY_ASKED_NEARBY_WIFI, true)
                .putBoolean(StreamPrefContract.KEY_ASKED_KEEPALIVE_NOTIF_PERM, true).apply();
        GlPreferences gl = GlPreferences.readPreferences(app);
        gl.savedFingerprint = Build.FINGERPRINT;
        gl.glRenderer = "Robolectric-GL";
        gl.writePreferences();
        identities = new VibeEd25519IdentityManager(app);
        identities.pinHostPublicKey(ID, KEY, 0);
        // A saved device is loaded before polling can supply pairState or runningGameId.
        pc.uuid = ID;
        pc.name = "Desktop";
        pc.localAddress = new ComputerDetails.AddressTuple("192.0.2.10", 47989);
        pc.state = ComputerDetails.State.UNKNOWN;
    }

    private void retainBackgroundStream() {
        stream = Robolectric.buildActivity(Game.class).get();
        stream.pcUuid = ID;
        stream.host = pc.localAddress.address;
        stream.appId = 42;
        stream.prefConfig = new PreferenceConfiguration();
        stream.prefConfig.enablePip = true;
        stream.prefConfig.keepStreamInBackground = true;
        stream.connected = true;
        stream.streamBackgrounded = true;
        Game.setActiveSession(stream);
    }

    private View openDevices() {
        owner = Robolectric.buildActivity(PcView.class).setup();
        ShadowLooper.idleMainLooper();
        devices = owner.get();
        grid = devices.findViewById(R.id.fragmentView);
        adapter = (PcGridAdapter) grid.getAdapter();
        return bindCard(null);
    }

    private View bindCard(View recycled) {
        PcViewRenderSync.updateComputer(devices, adapter, pc);
        assertEquals(1, adapter.getCount());
        return adapter.getView(0, recycled, grid);
    }

    private String text(View card, int id) {
        return ((TextView) card.findViewById(id)).getText().toString();
    }

    @After public void tearDown() {
        if (stream != null) Game.clearActiveSession(stream);
        if (owner != null) owner.close();
    }

    @Test public void unknownCardResumesExistingGameWithoutLaunchingAnotherSession() {
        retainBackgroundStream();
        View card = openDevices();
        assertEquals(devices.getString(R.string.applist_menu_resume), text(card, R.id.vibe_pc_primary_label));
        assertNotEquals(devices.getString(R.string.vibe_route_probing), text(card, R.id.vibe_pc_route_tag));
        assertNotEquals(View.VISIBLE, card.findViewById(R.id.grid_spinner).getVisibility());
        View resume = card.findViewById(R.id.vibe_pc_primary_btn);
        assertTrue(resume.isEnabled());
        assertNull(shadowOf(devices).getNextStartedActivity());
        assertTrue(resume.performClick());
        Intent intent = shadowOf(devices).getNextStartedActivity();
        assertNotNull(intent);
        assertEquals(Game.class.getName(), intent.getComponent().getClassName());
        int flags = Intent.FLAG_ACTIVITY_SINGLE_TOP | Intent.FLAG_ACTIVITY_REORDER_TO_FRONT;
        assertEquals(flags, intent.getFlags() & flags);
        assertTrue(intent.getExtras() == null || intent.getExtras().isEmpty());
        assertNull(shadowOf(devices).getNextStartedActivity());
        assertSame(stream, Game.getActiveSession());
    }

    @Test public void tappingTheCardResumesWithoutWaitingForHostPresence() {
        retainBackgroundStream();
        View card = openDevices();
        assertTrue(grid.performItemClick(card, 0, adapter.getItemId(0)));
        Intent intent = shadowOf(devices).getNextStartedActivity();
        assertNotNull(intent);
        assertEquals(Game.class.getName(), intent.getComponent().getClassName());
        assertTrue(intent.getExtras() == null || intent.getExtras().isEmpty());
        assertNull(shadowOf(devices).getNextStartedActivity());
    }

    @Test public void pendingDestructionRemovesTheActionEvenIfTheCardDidNotChange() {
        retainBackgroundStream();
        View card = openDevices();
        int active = PcViewRenderSync.computeExternalFlags(devices, pc);
        stream.sessionTornDown = true;
        assertNotEquals(active, PcViewRenderSync.computeExternalFlags(devices, pc));
        assertFalse(StreamResume.open(devices, pc));
        assertNull(shadowOf(devices).getNextStartedActivity());
        card = bindCard(card);
        assertFalse(card.findViewById(R.id.vibe_pc_primary_btn).isEnabled());
        assertEquals(devices.getString(R.string.vibe_pc_btn_connecting),
                text(card, R.id.vibe_pc_primary_label));
    }

    @Test public void differentPairedDeviceAtTheSameAddressCannotResume() {
        retainBackgroundStream();
        String other = "dc".repeat(32);
        pc.uuid = VibeHostDiscoveryBridge.deriveUuidFromEd25519Hex(other);
        identities.pinHostPublicKey(pc.uuid, other, 0);
        pc.pairState = PairState.PAIRED;
        View card = openDevices();
        assertNotEquals(devices.getString(R.string.applist_menu_resume), text(card, R.id.vibe_pc_primary_label));
        assertFalse(card.findViewById(R.id.vibe_pc_primary_btn).isEnabled());
        assertNull(shadowOf(devices).getNextStartedActivity());
    }

    @Test public void rejectionBetweenRenderAndClickInvalidatesTheResumeAction() {
        retainBackgroundStream();
        pc.pairState = PairState.PAIRED;
        View card = openDevices();
        assertEquals(devices.getString(R.string.applist_menu_resume), text(card, R.id.vibe_pc_primary_label));
        assertTrue(identities.suspendRejectedPairing(ID, identities.getPinnedHost(ID)));
        card.findViewById(R.id.vibe_pc_primary_btn).performClick();
        assertNull(shadowOf(devices).getNextStartedActivity());
        card = bindCard(card);
        assertNotEquals(devices.getString(R.string.applist_menu_resume), text(card, R.id.vibe_pc_primary_label));
        assertEquals(PairState.NOT_PAIRED, pc.pairState);
    }

    @Test public void withoutALocalStreamTheCardStillWaitsForARealPoll() {
        pc.pairState = PairState.PAIRED;
        pc.runningGameId = 42;
        View card = openDevices();
        assertEquals(devices.getString(R.string.vibe_route_probing), text(card, R.id.vibe_pc_route_tag));
        assertEquals(devices.getString(R.string.vibe_pc_btn_connecting), text(card, R.id.vibe_pc_primary_label));
        assertFalse(card.findViewById(R.id.vibe_pc_primary_btn).isEnabled());
        pc.state = ComputerDetails.State.ONLINE;
        pc.activeAddress = pc.localAddress;
        card = bindCard(card);
        assertEquals(devices.getString(R.string.vibe_pc_btn_enter_desktop), text(card, R.id.vibe_pc_primary_label));
        assertTrue(card.findViewById(R.id.vibe_pc_primary_btn).isEnabled());
        assertNull(shadowOf(devices).getNextStartedActivity());
    }
}

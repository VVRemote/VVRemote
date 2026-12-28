package com.limelight;

import android.content.Intent;
import android.content.res.Configuration;
import android.view.View;
import android.widget.TextView;

import com.limelight.easytier.EasyTierSettingsActivity;
import com.limelight.grid.PcGridAdapter;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.preferences.GlPreferences;
import com.limelight.preferences.StreamPrefContract;
import com.limelight.shadows.ShadowGameManager;
import com.limelight.shadows.ShadowMoonBridge;
import com.limelight.vibe.VibeQrScannerActivity;

import org.junit.BeforeClass;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.Shadows;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowLooper;
import org.robolectric.util.ReflectionHelpers;

import java.util.Collections;
import java.util.concurrent.TimeUnit;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertTrue;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = {33}, shadows = {ShadowMoonBridge.class, ShadowGameManager.class})
public class PcViewEmptyLobbyTest {

    @BeforeClass
    public static void suppressLogs() {
        TestLogSuppressor.install();
    }

    private ActivityController<PcView> startPcViewWithCachedGl() {
        android.content.Context app = androidx.test.core.app.ApplicationProvider.getApplicationContext();
        androidx.preference.PreferenceManager.getDefaultSharedPreferences(app).edit()
                .putBoolean(StreamPrefContract.KEY_AUTO_CHECK_UPDATES, false).commit();
        GlPreferences glPrefs = GlPreferences.readPreferences(app);
        glPrefs.savedFingerprint = android.os.Build.FINGERPRINT;
        glPrefs.glRenderer = "Robolectric-GL";
        glPrefs.writePreferences();

        ActivityController<PcView> controller = Robolectric.buildActivity(PcView.class);
        controller.create().start().resume().visible();
        ShadowLooper.idleMainLooper();
        return controller;
    }

    private ComputerDetails createSampleComputer(String uuid, String name) {
        ComputerDetails details = new ComputerDetails();
        details.uuid = uuid;
        details.name = name;
        details.state = ComputerDetails.State.ONLINE;
        details.localAddress = new ComputerDetails.AddressTuple("192.168.1.25", 47989);
        details.activeAddress = details.localAddress;
        return details;
    }

    @Test
    public void emptyLobbyTransitionsAfterTimeoutHidesOnHostArrivalAndRearmsOnRemoval() {
        ActivityController<PcView> controller = startPcViewWithCachedGl();
        PcView pcView = controller.get();

        View noPcFound = pcView.findViewById(R.id.no_pc_found_layout);
        View searchingGroup = pcView.findViewById(R.id.emptyLobbySearchingGroup);
        View timedOutGroup = pcView.findViewById(R.id.emptyLobbyTimedOutGroup);
        TextView searchingText = pcView.findViewById(R.id.emptyLobbySearchingText);

        assertEquals(View.VISIBLE, noPcFound.getVisibility());
        assertEquals(View.VISIBLE, searchingGroup.getVisibility());
        assertEquals(View.GONE, timedOutGroup.getVisibility());
        assertEquals(pcView.getString(R.string.searching_pc), searchingText.getText().toString());
        assertTrue(searchingText.getText().toString().contains(pcView.getString(R.string.app_label)));
        View grid = pcView.findViewById(R.id.fragmentView);
        assertEquals("Empty grid must pass taps to the lobby", View.GONE, grid.getVisibility());
        assertFalse(searchingText.getText().toString().contains("Apollo"));
        assertFalse(searchingText.getText().toString().contains("Sunshine"));

        // Advance past the 8-second discovery timeout.
        ShadowLooper.idleMainLooper(PcViewEmptyLobbyHelper.DISCOVERY_TIMEOUT_MS, TimeUnit.MILLISECONDS);
        assertEquals(View.VISIBLE, noPcFound.getVisibility());
        assertEquals(View.GONE, searchingGroup.getVisibility());
        assertEquals(View.VISIBLE, timedOutGroup.getVisibility());

        // All entry points should open the same UI as the main toolbar.
        pcView.findViewById(R.id.emptyLobbyAddComputerBtn).performClick();
        android.app.Dialog addHost = org.robolectric.shadows.ShadowDialog.getLatestDialog();
        assertTrue(addHost.isShowing());
        assertNotNull(addHost.findViewById(R.id.vibeAddHostIpInput));
        addHost.dismiss();
        pcView.findViewById(R.id.emptyLobbyScanQrBtn).performClick();
        Intent qrIntent = Shadows.shadowOf(pcView).getNextStartedActivity();
        assertNotNull(qrIntent);
        assertEquals(VibeQrScannerActivity.class.getName(), qrIntent.getComponent().getClassName());

        pcView.findViewById(R.id.emptyLobbyMeshSetupBtn).performClick();
        Intent meshIntent = Shadows.shadowOf(pcView).getNextStartedActivity();
        assertNotNull(meshIntent);
        assertEquals(EasyTierSettingsActivity.class.getName(), meshIntent.getComponent().getClassName());

        // Search Again resets to searching state and re-arms the 8s timer.
        pcView.findViewById(R.id.emptyLobbySearchAgainBtn).performClick();
        assertEquals(View.VISIBLE, searchingGroup.getVisibility());
        assertEquals(View.GONE, timedOutGroup.getVisibility());

        // Adding a host hides no_pc_found_layout immediately and cancels the timer.
        PcGridAdapter adapter = ReflectionHelpers.getField(pcView, "pcGridAdapter");
        PcViewRenderSync.updateComputer(pcView, adapter, createSampleComputer("host-1", "DeskPC"));
        assertEquals(View.GONE, noPcFound.getVisibility());
        assertEquals(View.VISIBLE, grid.getVisibility());

        ShadowLooper.idleMainLooper(PcViewEmptyLobbyHelper.DISCOVERY_TIMEOUT_MS, TimeUnit.MILLISECONDS);
        assertEquals("Empty-lobby card must remain hidden while hosts exist",
                View.GONE, noPcFound.getVisibility());

        // Removing the last host via reconcileSnapshot shows searching state and re-arms timer.
        PcViewRenderSync.reconcileSnapshot(pcView, adapter, Collections.emptyList());
        assertEquals(View.VISIBLE, noPcFound.getVisibility());
        assertEquals(View.VISIBLE, searchingGroup.getVisibility());
        assertEquals(View.GONE, timedOutGroup.getVisibility());

        ShadowLooper.idleMainLooper(PcViewEmptyLobbyHelper.DISCOVERY_TIMEOUT_MS, TimeUnit.MILLISECONDS);
        assertEquals(View.GONE, searchingGroup.getVisibility());
        assertEquals(View.VISIBLE, timedOutGroup.getVisibility());
        controller.pause().stop().destroy();
    }

    @Test
    public void emptyLobbyTimerCancelsOnPauseAndPreservesTimedOutStateAcrossConfigChange() {
        ActivityController<PcView> controller = startPcViewWithCachedGl();
        PcView pcView = controller.get();

        // Pause before timeout; advancing clock must not flip to timed-out state.
        controller.pause();
        ShadowLooper.idleMainLooper(PcViewEmptyLobbyHelper.DISCOVERY_TIMEOUT_MS, TimeUnit.MILLISECONDS);
        assertEquals(View.VISIBLE, pcView.findViewById(R.id.emptyLobbySearchingGroup).getVisibility());
        assertEquals(View.GONE, pcView.findViewById(R.id.emptyLobbyTimedOutGroup).getVisibility());

        // Resume re-arms timer and transitions after 8s.
        controller.resume();
        ShadowLooper.idleMainLooper(PcViewEmptyLobbyHelper.DISCOVERY_TIMEOUT_MS, TimeUnit.MILLISECONDS);
        assertEquals(View.GONE, pcView.findViewById(R.id.emptyLobbySearchingGroup).getVisibility());
        assertEquals(View.VISIBLE, pcView.findViewById(R.id.emptyLobbyTimedOutGroup).getVisibility());

        // Configuration change re-inflates views cleanly and preserves timed-out actions.
        Configuration config = new Configuration(pcView.getResources().getConfiguration());
        config.orientation = Configuration.ORIENTATION_LANDSCAPE;
        pcView.onConfigurationChanged(config);
        assertEquals(View.GONE, pcView.findViewById(R.id.emptyLobbySearchingGroup).getVisibility());
        assertEquals(View.VISIBLE, pcView.findViewById(R.id.emptyLobbyTimedOutGroup).getVisibility());
        assertNotNull(pcView.findViewById(R.id.emptyLobbyAddComputerBtn));
        assertNotNull(pcView.findViewById(R.id.emptyLobbyScanQrBtn));
        assertNotNull(pcView.findViewById(R.id.emptyLobbyMeshSetupBtn));
        assertNotNull(pcView.findViewById(R.id.emptyLobbySearchAgainBtn));
        controller.pause().stop().destroy();
    }
}

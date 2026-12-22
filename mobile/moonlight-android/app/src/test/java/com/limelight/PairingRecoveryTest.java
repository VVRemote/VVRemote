package com.limelight;

import android.app.Activity;
import android.content.Context;
import android.content.DialogInterface;
import android.view.View;
import android.widget.FrameLayout;
import android.widget.TextView;

import androidx.appcompat.app.AlertDialog;

import com.limelight.grid.PcGridAdapter;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.PairingManager.PairState;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.profiles.DeviceStreamSettings;
import com.limelight.shadows.ShadowMoonBridge;
import com.limelight.vibe.VibeEd25519IdentityManager;
import com.limelight.vibe.VibeHostDiscoveryBridge;
import com.limelight.vibe.VibeProtocolConstants;
import com.limelight.vibe.VibeSessionCoordinator;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowDialog;

import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, shadows = ShadowMoonBridge.class)
public class PairingRecoveryTest {
    private static final String KEY = "cb".repeat(32);
    private static final String ID = VibeHostDiscoveryBridge.deriveUuidFromEd25519Hex(KEY);
    private static final String HOST = "192.168.1.89";

    private static ComputerDetails pair(Context context) {
        VibeEd25519IdentityManager manager = new VibeEd25519IdentityManager(context);
        manager.pinHostPublicKey(ID, KEY, 0);
        manager.pinHostPublicKey(HOST, KEY, 0);
        manager.pinHostPublicKey("192.168.1.89:47999", KEY, 0);
        ComputerDetails pc = new ComputerDetails();
        pc.state = ComputerDetails.State.ONLINE;
        pc.pairState = PairState.PAIRED;
        pc.name = "Studio";
        pc.uuid = ID;
        pc.activeAddress = pc.localAddress = new ComputerDetails.AddressTuple(HOST, 47989);
        return pc;
    }

    @Test public void rejectedCredentialStopsEveryAliasAndKeepsProfileUntilVerifiedPairing() {
        Context ctx = RuntimeEnvironment.getApplication();
        ComputerDetails pc = pair(ctx);
        VibeEd25519IdentityManager mgr = new VibeEd25519IdentityManager(ctx);
        DeviceStreamSettings.onPaired(ctx, ID);
        DeviceStreamSettings.storage(ctx, ID).edit().putInt("fps", 120).apply();
        String other = "ab".repeat(32);
        mgr.pinHostPublicKey("192.168.1.90", other, 0);
        var attempt = mgr.findPinnedHostForSession(HOST, 47989, ID);
        assertNotNull(attempt);
        assertTrue(mgr.suspendRejectedPairing(ID, attempt));
        assertFalse(mgr.suspendRejectedPairing(ID, attempt));
        assertFalse(VibeHostDiscoveryBridge.isComputerPaired(ctx, pc));
        var afterRestart = new VibeEd25519IdentityManager(ctx);
        assertNull(afterRestart.findPinnedHostForSession(HOST, 47989, null));
        assertNull(afterRestart.findPinnedHostForSession("", 0, ID));
        assertNull(afterRestart.getPinnedHost(HOST));
        assertEquals(1, afterRestart.listPinnedHosts().size());
        assertEquals(other, afterRestart.getPinnedHost("192.168.1.90").serverPubKeyHex);
        PairingRecovery.enforce(ctx, pc);
        assertEquals(PairState.NOT_PAIRED, pc.pairState);
        assertEquals(120, DeviceStreamSettings.storage(ctx, ID).getInt("fps", 0));
        pair(ctx);
        assertFalse(mgr.suspendRejectedPairing(ID, attempt));
        assertNotNull(afterRestart.findPinnedHostForSession(HOST, 47989, ID));
        assertTrue(VibeHostDiscoveryBridge.isComputerPaired(ctx, pc));
    }

    @Test public void aConnectionRejectionDisablesTheCardBeforeTheUiCallback() throws Exception {
        try (var controller = Robolectric.buildActivity(Activity.class).setup()) {
            Activity ctx = controller.get();
            pair(ctx);
            PreferenceConfiguration prefs = new PreferenceConfiguration();
            prefs.enableVspQuicTransport = true;
            VibeSessionCoordinator session = new VibeSessionCoordinator(ctx, prefs, 1920, 1080);
            CountDownLatch rejected = new CountDownLatch(1);
            session.setConnectHooksForTest((a,b,c,d,e,f,g,h,i) ->
                    VibeProtocolConstants.CONNECT_ERR_SECURITY_PIN_REJECTED, null);
            session.setOnSecurityPinRejectedListener(rejected::countDown);
            try {
                assertTrue(session.tryAutoConnectPairedHostAsync(HOST, 47989, ID, 1, false));
                assertTrue(rejected.await(3, TimeUnit.SECONDS));
                assertTrue(VibeEd25519IdentityManager.requiresPairing(ctx, ID));
                assertFalse(session.tryAutoConnectPairedHostAsync(HOST, 47989, ID, 1, false));
            } finally {
                session.destroy();
            }
        }
    }

    @Test public void cancellationLeavesUnpairedCardAndRemoteRoutesDoNotOfferLanPin() {
        try (var controller = Robolectric.buildActivity(Activity.class).setup()) {
            Activity ctx = controller.get();
            ctx.setTheme(R.style.AppTheme);
            ComputerDetails pc = pair(ctx);
            var mgr = new VibeEd25519IdentityManager(ctx);
            assertTrue(mgr.suspendRejectedPairing(ID, mgr.getPinnedHost(ID)));
            AtomicInteger clicks = new AtomicInteger();
            PairingRecovery.show(ctx, pc, h -> clicks.incrementAndGet(), h -> clicks.incrementAndGet());
            AlertDialog prompt = (AlertDialog) ShadowDialog.getLatestDialog();
            assertTrue(prompt.isShowing());
            assertEquals(ctx.getString(R.string.vibe_pc_btn_pair),
                    prompt.getButton(DialogInterface.BUTTON_POSITIVE).getText().toString());
            prompt.cancel();
            assertEquals(0, clicks.get());
            PcGridAdapter adapter = new PcGridAdapter(ctx, new PreferenceConfiguration());
            adapter.addComputer(new PcView.ComputerObject(pc));
            View view = adapter.getView(0, null, new FrameLayout(ctx));
            assertEquals(ctx.getString(R.string.vibe_pc_btn_pair),
                    ((TextView) view.findViewById(R.id.vibe_pc_primary_label)).getText().toString());
            assertEquals(View.GONE, view.findViewById(R.id.vibe_pc_files_btn).getVisibility());
            pc.easyTierAddress = pc.activeAddress;
            PairingRecovery.show(ctx, pc, h -> fail("PIN must be LAN only"), h -> clicks.incrementAndGet());
            AlertDialog remote = (AlertDialog) ShadowDialog.getLatestDialog();
            assertEquals(ctx.getString(R.string.vv_pair_scan_or_key),
                    remote.getButton(DialogInterface.BUTTON_POSITIVE).getText().toString());
            remote.dismiss();
        }
    }
}

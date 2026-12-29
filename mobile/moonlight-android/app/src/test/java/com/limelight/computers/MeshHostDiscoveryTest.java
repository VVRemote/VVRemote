package com.limelight.computers;

import android.content.Context;

import androidx.test.core.app.ApplicationProvider;

import com.easytier.jni.EasyTierJNI;
import com.limelight.R;
import com.limelight.TestLogSuppressor;
import com.limelight.easytier.EasyTierConfig;
import com.limelight.easytier.EasyTierController;
import com.limelight.easytier.EasyTierPeerInspector;
import com.limelight.grid.PcGridAdapter;
import com.limelight.preferences.StreamRouteProfile;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.ComputerDetails.AddressTuple;
import com.limelight.nvstream.http.PairingManager.PairState;
import com.limelight.profiles.DeviceStreamSettings;
import com.limelight.shadows.ShadowMoonBridge;
import com.limelight.vibe.VibeEd25519IdentityManager;
import com.limelight.vibe.VibeHostDiscoveryBridge;
import com.limelight.vibe.VibeQuicNativeBridge;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import org.robolectric.util.ReflectionHelpers;

import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicReference;

import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, shadows = {ShadowMoonBridge.class})
public class MeshHostDiscoveryTest {
    private static final AddressTuple OLD = new AddressTuple("10.144.2.2", 47989);
    private static final AddressTuple NOW = new AddressTuple("10.144.2.38", 47989);
    private static final String KEY = "08bc55fa277a12fce1de92a616caa7ab" + "c29117b221311eda7223fc6f3a622101";
    private Context app;
    private EasyTierController previous;
    private VibeEd25519IdentityManager identities;
    private ComputerDetails card;

    @Before public void setup() {
        TestLogSuppressor.install();
        app = ApplicationProvider.getApplicationContext();
        previous = ReflectionHelpers.getStaticField(EasyTierController.class, "instance");
        ReflectionHelpers.setStaticField(EasyTierController.class, "instance", null);
        app.getSharedPreferences(EasyTierConfig.PREFS_NAME, Context.MODE_PRIVATE).edit().clear()
                .putBoolean(EasyTierConfig.KEY_ENABLED, true)
                .putString(EasyTierConfig.KEY_NETWORK_NAME, "local-fixture").apply();
        EasyTierConfig.invalidateCache();
        ReflectionHelpers.setField(EasyTierController.getInstance(app), "instanceRunning", true);
        identities = new VibeEd25519IdentityManager(app);
        identities.ensureIdentityPublicKeyHex();
        card = new ComputerDetails();
        card.uuid = VibeHostDiscoveryBridge.deriveUuidFromEd25519Hex(KEY);
        card.name = "test";
        card.easyTierAddress = OLD;
        card.pairState = PairState.PAIRED;
        identities.pinHostPublicKey(card.uuid, KEY, 1);
    }

    @After public void teardown() {
        VibeQuicNativeBridge.setHostEndpointIdentityInterceptorForTest(null);
        identities.releaseNativeHandle();
        ReflectionHelpers.setStaticField(EasyTierController.class, "instance", previous);
        EasyTierConfig.invalidateCache();
    }

    @Test public void discoveredPeerReplacesOldAddressWithoutLosingPairing() throws Exception {
        AtomicInteger probes = new AtomicInteger();
        VibeQuicNativeBridge.setHostEndpointIdentityInterceptorForTest((target, index, limit) -> {
            probes.incrementAndGet();
            return target.equals(NOW.address + ":47999") ? "7400|" + KEY : null;
        });
        ComputerDetails candidate = new ComputerDetails();
        candidate.easyTierAddress = NOW;
        ComputerDetails found = ParallelComputerPoller.parallelPollPc(app, null, candidate);
        assertNotNull(found);
        assertEquals(PairState.PAIRED, found.pairState);
        assertTrue(ComputerManagerService.mergeDiscovery(card, found, false));
        assertEquals(NOW, found.activeAddress);
        assertEquals(NOW, found.easyTierAddress);
        assertEquals(ComputerDetails.State.ONLINE, found.state);
        assertEquals(1, probes.get());
        card.update(found);
        assertEquals(NOW, ParallelComputerPoller.parallelPollPc(app, null, card).activeAddress);
    }

    @Test public void directOnlyProbesIdentityBeforeMediaRouteAndStillChecksThePin() throws Exception {
        app.getSharedPreferences(EasyTierConfig.PREFS_NAME, Context.MODE_PRIVATE).edit()
                .putBoolean(EasyTierConfig.KEY_STRICT_P2P_ONLY, true).apply();
        EasyTierConfig.invalidateCache();
        var et = EasyTierController.getInstance(app);
        var snapshot = EasyTierPeerInspector.parse("{\"e\":{\"running\":true,\"bootstrap_connected\":true,"
                + "\"reachable_peers\":[{\"virtual_ipv4\":\"" + OLD.address + "\",\"cost\":2}]}}", "e");
        var ctor = Class.forName(EasyTierController.class.getName() + "$CachedSnapshot")
                .getDeclaredConstructor(long.class, EasyTierPeerInspector.NetworkSnapshot.class);
        ctor.setAccessible(true);
        ReflectionHelpers.setField(et, "recentSnapshot", ctor.newInstance(android.os.SystemClock.elapsedRealtime(), snapshot));
        assertTrue(et.getConfig().strictP2pOnly);
        assertEquals(2, et.peerRouteCost(OLD.address));
        VibeQuicNativeBridge.setHostEndpointIdentityInterceptorForTest((ep, i, ms) -> "8500|" + KEY);
        var found = VibeHostDiscoveryBridge.tryPollVspHost(app, card, OLD);
        assertNotNull(found);
        assertEquals(ComputerDetails.State.ONLINE, found.state);
        assertEquals(PairState.PAIRED, found.pairState);
        assertEquals(OLD, found.activeAddress);
        assertEquals(R.string.mesh_direct_wait, PcGridAdapter.resolveRouteDisplaySpec(found)[0]);
        assertFalse(et.isRelayOnlyOnce());
        assertEquals(StreamRouteProfile.TIER_P2P, StreamRouteProfile.classifyTier(app, 0L, OLD.address + ":47999"));
        VibeQuicNativeBridge.setHostEndpointIdentityInterceptorForTest((ep, i, ms) -> "8500|" + KEY.substring(0,63) + "7");
        assertNull(VibeHostDiscoveryBridge.tryPollVspHost(app, card, OLD));
        assertEquals(KEY, identities.findPinnedHostForSession("", 47989, card.uuid).serverPubKeyHex);
    }

    @Test public void failedMeshProbeSkipsHttpAndNextAttemptCanRecover() throws Exception {
        AtomicInteger probes = new AtomicInteger();
        VibeQuicNativeBridge.setHostEndpointIdentityInterceptorForTest((target, index, limit) ->
                probes.incrementAndGet() == 1 ? null : "12000|" + KEY);
        assertNull(ParallelComputerPoller.parallelPollPc(app, null, card));
        assertEquals(1, probes.get());
        assertEquals(ComputerDetails.State.ONLINE, ParallelComputerPoller.parallelPollPc(app, null, card).state);
        assertEquals(2, probes.get());
    }

    @Test public void noReplyKeyAndSameUuidPrefixCannotReplacePairing() {
        VibeQuicNativeBridge.setHostEndpointIdentityInterceptorForTest((a, b, t) -> "12000|");
        assertNull(VibeHostDiscoveryBridge.tryPollVspHost(app, card, OLD));
        String different = KEY.substring(0, 63) + "9";
        VibeQuicNativeBridge.setHostEndpointIdentityInterceptorForTest((a, b, t) -> "12000|" + different);
        assertNull(VibeHostDiscoveryBridge.tryPollVspHost(app, card, NOW));
        assertEquals(KEY, identities.findPinnedHostForSession("", 47989, card.uuid).serverPubKeyHex);
    }

    @Test public void lanAndMeshStaySeparateWhenManualBindingWasCleared() {
        ComputerDetails local = new ComputerDetails();
        local.localAddress = local.activeAddress = new AddressTuple("192.168.1.22", 47989);
        local.uuid = card.uuid;
        local.state = ComputerDetails.State.ONLINE;
        assertTrue(ComputerManagerService.mergeDiscovery(card, local, true));
        assertNull(local.easyTierAddress);
        assertEquals(local.localAddress, local.activeAddress);
        assertEquals(PairState.PAIRED, local.pairState);
    }

    @Test public void thrownProbeAndMissingNativeDoNotHangOrDisableNextProbe() throws Exception {
        VibeQuicNativeBridge.setHostEndpointIdentityInterceptorForTest((a, b, t) -> {
            throw new IllegalStateException("simulated unavailable pipe");
        });
        assertNull(ParallelComputerPoller.parallelPollPc(app, null, card));
        VibeQuicNativeBridge.setHostEndpointIdentityInterceptorForTest((a, b, t) -> "12000|" + KEY);
        assertNotNull(ParallelComputerPoller.parallelPollPc(app, null, card));
    }

    @Test public void servicePublishesAndPersistsFreshAddressInOneNetworkRound() throws Exception {
        EasyTierJNI.setForceNativeUnavailableForTest(true); // Only inject probes. Never join a real mesh.
        var owner = Robolectric.buildService(ComputerManagerService.class).create();
        try {
            ComputerManagerService service = owner.get();
            ComputerManagerService.ComputerManagerBinder binder =
                    (ComputerManagerService.ComputerManagerBinder) service.onBind(null);
            binder.upsertPairedVspComputer(card);
            AtomicReference<ComputerDetails> published = new AtomicReference<>();
            ComputerStateHub stateHub = ReflectionHelpers.getField(service, "stateHub");
            stateHub.addSubscriber(published::set);
            AtomicInteger attempts = new AtomicInteger();
            AtomicInteger stale = new AtomicInteger();
            VibeQuicNativeBridge.setHostEndpointIdentityInterceptorForTest((endpoint, ifIndex, timeout) -> {
                if (endpoint.startsWith(OLD.address + ":")) stale.incrementAndGet();
                return attempts.incrementAndGet() == 1 && endpoint.startsWith(NOW.address + ":")
                        ? "8600|" + KEY : null;
            });
            ComputerDetails peer = new ComputerDetails();
            peer.easyTierAddress = NOW;
            boolean online = service.addComputerBlocking(peer, true);
            assertEquals("obsolete mesh address retried after confirmed identity", 0, stale.get());
            assertTrue(online);
            assertEquals(1, attempts.get());
            assertEquals(NOW, binder.getComputer(card.uuid).easyTierAddress);
            assertEquals(NOW, EasyTierController.getInstance(app).getBoundVirtualAddress(card.uuid));
            assertEquals(NOW, published.get().activeAddress);
            assertEquals(ComputerDetails.State.ONLINE, published.get().state);
            assertEquals(PairState.PAIRED, published.get().pairState);
            ComputerDatabaseManager db = ReflectionHelpers.getField(service, "dbManager");
            assertEquals(1, db.getAllComputers().size());
            assertEquals(NOW, db.getComputerByUUID(card.uuid).easyTierAddress);
        } finally {
            owner.destroy();
            EasyTierJNI.setForceNativeUnavailableForTest(false);
        }
    }

    private static void publishPoll(ComputerManagerService service, ComputerDetails result) {
        boolean accepted = ReflectionHelpers.callInstanceMethod(service, "publishComputer",
                ReflectionHelpers.ClassParameter.from(ComputerDetails.class, result),
                ReflectionHelpers.ClassParameter.from(boolean.class, false));
        assertTrue(accepted);
    }

    @Test public void stableOnlinePollsStillNotifyWithoutForgettingSuspendedComputers() {
        EasyTierJNI.setForceNativeUnavailableForTest(true);
        var owner = Robolectric.buildService(ComputerManagerService.class).create();
        try {
            ComputerManagerService service = owner.get();
            ComputerManagerService.ComputerManagerBinder binder =
                    (ComputerManagerService.ComputerManagerBinder) service.onBind(null);
            ComputerDatabaseManager db = ReflectionHelpers.getField(service, "dbManager");
            var writes = new ComputerDatabaseManagerTest.Writes(db);
            card.state = ComputerDetails.State.ONLINE;
            card.remoteAddress = new AddressTuple("192.0.2.3", 47989);
            binder.upsertPairedVspComputer(card);
            assertEquals(1, writes.saves());
            AtomicInteger updates = new AtomicInteger();
            ComputerStateHub stateHub = ReflectionHelpers.getField(service, "stateHub");
            stateHub.addSubscriber(ignored -> updates.incrementAndGet());
            // Polls can omit an address that is retained from the previous row.
            card.remoteAddress = null;
            for (int round = 0; round < 32; round++) {
                card.activeAddress = new AddressTuple("192.0.2.9", 47989 + round);
                card.meshRouteCost = round;
                card.runningGameId = round;
                card.rawAppList = "apps-" + round;
                publishPoll(service, card);
            }
            assertEquals(32, updates.get());
            assertEquals(1, writes.saves());
            assertEquals(47989, db.getComputerByUUID(card.uuid).remoteAddress.port);

            // ComputerDetails.update mutates the previously saved tuple in place.
            card.externalPort = 48001;
            publishPoll(service, card);
            publishPoll(service, card);
            assertEquals(2, writes.saves());
            assertEquals(48001, db.getComputerByUUID(card.uuid).remoteAddress.port);
            String scale = DeviceStreamSettings.scaleKey(true);
            DeviceStreamSettings.storage(app, card.uuid).edit().putInt(scale, 175).apply();
            assertTrue(identities.suspendRejectedPairing(card.uuid, identities.getPinnedHost(card.uuid)));
            publishPoll(service, card);
            assertEquals(0, writes.deletes());
            assertEquals(2, writes.saves());
            assertNotNull(db.getComputerByUUID(card.uuid));
            assertEquals(PairState.NOT_PAIRED, card.pairState);
            assertNull(identities.getPinnedHost(card.uuid));
            assertEquals(175, DeviceStreamSettings.storage(app, card.uuid).getInt(scale, 0));
            assertEquals(35, updates.get());
            owner.destroy();
            owner = Robolectric.buildService(ComputerManagerService.class).create();
            var reopened = (ComputerManagerService.ComputerManagerBinder) owner.get().onBind(null);
            ComputerDetails stored = reopened.getComputer(card.uuid);
            assertNotNull(stored);
            assertEquals(PairState.NOT_PAIRED, stored.pairState);
            assertFalse(VibeHostDiscoveryBridge.isComputerPaired(app, stored));
            assertEquals(175, DeviceStreamSettings.storage(app, card.uuid).getInt(scale, 0));
            identities.pinHostPublicKey(card.uuid, KEY, 3);
            stored.pairState = PairState.PAIRED;
            reopened.upsertPairedVspComputer(stored);
            assertEquals(175, DeviceStreamSettings.storage(app, card.uuid).getInt(scale, 0));
            reopened.unpairVspComputer(stored);
            assertNull(DeviceStreamSettings.storage(app, card.uuid));
            assertNull(identities.getPinnedHost(card.uuid));
        } finally {
            owner.destroy();
            EasyTierJNI.setForceNativeUnavailableForTest(false);
        }
    }
}

package com.limelight;

import androidx.annotation.NonNull;
import androidx.annotation.Nullable;

import com.limelight.computers.ComputerAddressSanitizer;
import com.limelight.easytier.EasyTierLoopbackRegistry;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.utils.ServerHelper;
import com.limelight.vibe.NetworkHandoverCoordinator;
import com.limelight.vibe.VibeNetworkPolicy;
import com.limelight.vibe.VibeObservabilityController;
import com.limelight.vibe.VibeProtocolConstants;
import com.limelight.vibe.VibeQuicNativeBridge;

import org.junit.After;
import org.junit.BeforeClass;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.Executors;
import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicReference;

import static org.junit.Assert.assertArrayEquals;
import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotEquals;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

@Config(sdk = {33})
@RunWith(RobolectricTestRunner.class)
public class NetworkHandoverEpochMigrationTest {

    @BeforeClass
    public static void installLogSuppressor() {
        TestLogSuppressor.install();
    }

    private ScheduledExecutorService executor;

    @After
    public void tearDown() {
        if (executor != null) {
            executor.shutdownNow();
            executor = null;
        }
    }

    @Test
    public void test80msTrailingEdgeDebounceDeduplicationAndStrictExecutionOrder() throws Exception {
        executor = Executors.newSingleThreadScheduledExecutor();
        List<String> callSequence = Collections.synchronizedList(new ArrayList<>());
        AtomicReference<String[]> capturedDns = new AtomicReference<>();
        AtomicReference<Thread> workerThreadRef = new AtomicReference<>();
        CountDownLatch firstHandoverDone = new CountDownLatch(1);

        NetworkHandoverCoordinator.HandoverBackend backend = new NetworkHandoverCoordinator.HandoverBackend() {
            @Override
            public int refreshEasyTierRoutes(@Nullable String[] dnsServers) {
                workerThreadRef.set(Thread.currentThread());
                capturedDns.set(dnsServers);
                callSequence.add("1:refreshEasyTierRoutes");
                return 0;
            }

            @Override
            public int notifyVspPathHandover(
                    long vspClientHandle,
                    long networkHandle,
                    int handoverEpoch,
                    @NonNull String serverAddr
            ) {
                callSequence.add("2:notifyVspPathHandover:" + vspClientHandle + ":"
                        + networkHandle + ":epoch=" + handoverEpoch + ":" + serverAddr);
                return 0;
            }

            @Override
            public void onHandoverCompleted(long networkHandle, int handoverEpoch) {
                callSequence.add("3:onHandoverCompleted:" + networkHandle + ":epoch=" + handoverEpoch);
                firstHandoverDone.countDown();
            }
        };

        NetworkHandoverCoordinator coordinator = new NetworkHandoverCoordinator(
                VibeProtocolConstants.DEFAULT_HANDOVER_DEBOUNCE_MS,
                () -> 0xBEEF_CAFE_0001L,
                () -> "10.144.144.1:47999",
                backend,
                executor
        );
        coordinator.seedInitialNetworkHandle(1001L);
        coordinator.start();

        // Duplicate notification for already-committed baseline networkHandle 1001L -> 0 migrations
        coordinator.onNetworkHandleAvailable(1001L);
        Thread.sleep(110L);
        assertEquals(0, coordinator.getHandoverEpoch());
        assertTrue(callSequence.isEmpty());

        // Rapid Wi-Fi <-> Cellular burst within 80ms window: 2002L -> 3003L -> 4004L
        coordinator.onNetworkCandidateObserved(2002L, new String[]{"1.1.1.1"});
        Thread.sleep(20L);
        coordinator.onNetworkCandidateObserved(3003L, new String[]{"8.8.8.8"});
        Thread.sleep(20L);
        coordinator.onNetworkCandidateObserved(4004L, new String[]{"9.9.9.9", "223.5.5.5"});

        assertTrue("Debounced handover must complete after 80ms quiet window",
                firstHandoverDone.await(1500L, TimeUnit.MILLISECONDS));

        assertEquals("Burst of 3 candidate switches must coalesce into epoch=1",
                1, coordinator.getHandoverEpoch());
        assertEquals(4004L, coordinator.getCommittedNetworkHandle());
        assertNotEquals("Handover must run on background worker thread, never main/test thread",
                Thread.currentThread(), workerThreadRef.get());
        assertArrayEquals(new String[]{"9.9.9.9", "223.5.5.5"}, capturedDns.get());

        // Verify strict sequential order: EasyTier route refresh BEFORE VSP path handover BEFORE completion hook
        assertEquals(Arrays.asList(
                "1:refreshEasyTierRoutes",
                "2:notifyVspPathHandover:" + 0xBEEF_CAFE_0001L + ":4004:epoch=1:10.144.144.1:47999",
                "3:onHandoverCompleted:4004:epoch=1"
        ), callSequence);

        // Flap-back within 80ms window (4004L -> 5005L -> 4004L) must cancel pending migration!
        callSequence.clear();
        coordinator.onNetworkHandleAvailable(5005L);
        Thread.sleep(25L);
        coordinator.onNetworkHandleAvailable(4004L);
        Thread.sleep(120L);
        assertEquals("Flapping back to committed handle within 80ms must not increment epoch",
                1, coordinator.getHandoverEpoch());
        assertTrue("Flap-back must emit zero backend calls", callSequence.isEmpty());

        coordinator.stop();
    }

    @Test
    public void testSignedBit63CellularHandleAlgebraAndNegativeHandleHandover() throws Exception {
        assertEquals(Long.MIN_VALUE, VibeProtocolConstants.NETWORK_HINT_CELLULAR_OR_METERED);
        assertEquals(47999, VibeProtocolConstants.DEFAULT_VSP_QUIC_UDP_PORT);
        assertEquals(80L, VibeProtocolConstants.DEFAULT_HANDOVER_DEBOUNCE_MS);
        assertEquals(376, VibeProtocolConstants.WEAK_NET_MIGRATION_PROBE_BYTES);
        assertEquals(32, VibeProtocolConstants.STANDALONE_TIMING_PROBE_BYTES);
        assertEquals(32, new VibeObservabilityController(true).getExpectedWireTrailerBytesPerSampledFrame());
        assertEquals(0, new VibeObservabilityController(false).getExpectedWireTrailerBytesPerSampledFrame());
        assertEquals(32, VibeProtocolConstants.MAX_UNCONFIRMED_EPOCH_ADVANCE);

        assertEquals(0L, VibeNetworkPolicy.canonicalizeRawNetworkHandle(0L));
        assertEquals(0L, VibeNetworkPolicy.encodeHintedNetworkHandle(0L, true));
        assertEquals("Bare Long.MIN_VALUE must canonicalize to 1L rather than 0L sentinel",
                1L, VibeNetworkPolicy.canonicalizeRawNetworkHandle(Long.MIN_VALUE));

        long hinted5g = VibeNetworkPolicy.encodeHintedNetworkHandle(7788L, true);
        assertTrue("Bit-63 cellular hint must make signed Java long negative", hinted5g < 0L);
        assertTrue(VibeNetworkPolicy.hasCellularOrMeteredHint(hinted5g));
        assertEquals(7788L, VibeNetworkPolicy.canonicalizeRawNetworkHandle(hinted5g));

        long unhintedWifi = VibeNetworkPolicy.encodeHintedNetworkHandle(hinted5g, false);
        assertEquals(7788L, unhintedWifi);
        assertFalse(VibeNetworkPolicy.hasCellularOrMeteredHint(unhintedWifi));

        // Verify NetworkHandoverCoordinator transitions Wi-Fi (positive) -> 5G (negative bit-63)
        // and same-network Wi-Fi -> Metered Wi-Fi capability flip (7788L -> 7788L | (1L << 63))!
        executor = Executors.newSingleThreadScheduledExecutor();
        CountDownLatch meteredFlipDone = new CountDownLatch(1);
        AtomicReference<Long> deliveredHandle = new AtomicReference<>(0L);
        NetworkHandoverCoordinator coordinator = new NetworkHandoverCoordinator(
                20L,
                () -> 42L,
                () -> "[2001:db8::10]:47999",
                new NetworkHandoverCoordinator.HandoverBackend() {
                    @Override
                    public int refreshEasyTierRoutes(@Nullable String[] dnsServers) {
                        return 0;
                    }

                    @Override
                    public int notifyVspPathHandover(
                            long vspClientHandle, long networkHandle, int handoverEpoch, @NonNull String serverAddr) {
                        deliveredHandle.set(networkHandle);
                        return 0;
                    }

                    @Override
                    public void onHandoverCompleted(long networkHandle, int handoverEpoch) {
                        meteredFlipDone.countDown();
                    }
                },
                executor
        );
        coordinator.seedInitialNetworkHandle(7788L);
        coordinator.start();
        coordinator.onNetworkHandleAvailable(hinted5g);
        assertTrue(meteredFlipDone.await(1000L, TimeUnit.MILLISECONDS));
        assertEquals(hinted5g, deliveredHandle.get().longValue());
        assertEquals(1, coordinator.getHandoverEpoch());
        coordinator.stop();
    }

    @Test
    public void testVspQuicEndpointResolutionAndZeroTunClashFakeIpFirewallParity() {
        // Single-port QUIC (47999 + portDelta) & IPv6 bracketing
        assertEquals("10.144.144.2:47999",
                VibeNetworkPolicy.resolveVspQuicEndpoint("10.144.144.2", 47989, null));
        assertEquals("10.144.144.2:48999",
                VibeNetworkPolicy.resolveVspQuicEndpoint("10.144.144.2", 48989, null));
        assertEquals("[2001:db8::1]:47999",
                VibeNetworkPolicy.resolveVspQuicEndpoint("2001:db8::1", 47989, null));
        assertEquals("[2001:db8::1]:48999",
                VibeNetworkPolicy.resolveVspQuicEndpoint("[2001:db8::1]", 47989, "[2001:db8::1]:48999"));
        assertEquals("2001:db8::1",
                VibeNetworkPolicy.extractBareHostFromEndpoint("[2001:db8::1]:47999"));

        // Synthetic endpoints forbidden on physical OS sockets
        assertTrue(VibeNetworkPolicy.isVspSyntheticTunnelUla("fd56:5350:0100:0001::1234:5678"));
        assertTrue(VibeNetworkPolicy.isOsForbiddenSyntheticEndpoint("[fd56:5350:0100:2::1]:47999"));
        assertTrue(VibeNetworkPolicy.isVspSyntheticOverlayBusIpv4("198.19.254.1"));
        assertTrue(VibeNetworkPolicy.isOsForbiddenSyntheticEndpoint("[::ffff:198.19.254.42]:47999"));
        assertFalse(VibeNetworkPolicy.isClashFakeIpTunCompatIpv4("198.19.254.1"));

        // Clash/Mihomo/Sing-box 198.18.0.0/15 Fake-IP TUN outside 198.19.254.0/24 MUST be permitted
        for (String clashFakeIp : Arrays.asList(
                "198.18.0.25", "198.18.253.255", "198.18.255.1", "198.19.240.12")) {
            assertFalse("Clash Fake-IP must NOT be blocked by synthetic firewall: " + clashFakeIp,
                    VibeNetworkPolicy.isOsForbiddenSyntheticEndpoint(clashFakeIp));
            assertTrue("Clash Fake-IP must be recognized in 198.18.0.0/15 compat space: " + clashFakeIp,
                    VibeNetworkPolicy.isClashFakeIpTunCompatIpv4(clashFakeIp));
        }
    }

    @Test
    public void testRouteAPlusVirtualIpTunnelRegistrySanitizerAndWanConntestSkip() {
        EasyTierLoopbackRegistry registry = new EasyTierLoopbackRegistry();
        EasyTierLoopbackRegistry.HostBinding binding =
                registry.registerHost("10.144.144.2", 47989, 47984);
        assertNotNull(binding);

        assertTrue(EasyTierLoopbackRegistry.isLoopbackAddress(binding.loopbackIp));
        assertFalse(EasyTierLoopbackRegistry.isLoopbackAddress("10.144.144.2"));
        assertTrue(registry.isManagedTunnelHost("10.144.144.2", true));
        assertFalse(registry.isManagedTunnelHost("10.144.144.2", false));
        assertEquals(binding, registry.getByHostOrLoopbackIp("10.144.144.2"));
        assertEquals(binding, registry.getByHostOrLoopbackIp(binding.loopbackIp));

        // Route A+ /serverinfo poll via virtual IP must isolate remote <LocalIP> pollution
        ComputerDetails existing = new ComputerDetails();
        existing.easyTierAddress = new ComputerDetails.AddressTuple("10.144.144.2", 47989);
        ComputerDetails polled = new ComputerDetails();
        polled.localAddress = new ComputerDetails.AddressTuple("10.144.144.2", 47989);
        ComputerAddressSanitizer.sanitizePolledComputer(
                polled,
                new ComputerDetails.AddressTuple("127.26.0.2", 47989),
                existing,
                null);
        assertNull("Remote tunnel VIP reported inside <LocalIP> must never pollute localAddress",
                polled.localAddress);

        // WAN conntest skip coverage across LAN, CGNAT, ULA, Synthetic, and Clash Fake-IP TUN
        for (String localOrTunnel : Arrays.asList(
                "192.168.1.20", "10.144.144.2:47989", "172.20.0.5", "100.64.1.9",
                "127.26.0.2", "[::1]:47989", "169.254.1.2", "fe80::1%wlan0",
                "[fd12:3456::1]:47989", "[fd56:5350:0100:1::2]:47999",
                "198.19.254.10", "198.18.0.25", "198.19.12.8",
                "gaming-pc", "host.local", "et://10.144.144.2", "vsp://10.144.144.2:47999")) {
            assertTrue("Expected WAN conntest skip for: " + localOrTunnel,
                    ServerHelper.shouldSkipPublicConnectivityTest(null, localOrTunnel, false));
        }
        for (String publicWan : Arrays.asList(
                "8.8.8.8", "203.0.113.45:47989", "[2001:4860:4860::8888]:47989", "stream.example.com")) {
            assertFalse("Expected WAN conntest enabled for public target: " + publicWan,
                    ServerHelper.shouldSkipPublicConnectivityTest(null, publicWan, false));
        }
    }

    @Test
    public void testVibeQuicPathHandoverRejectsInvalidOrExpiredHandles() throws Exception {
        assertTrue("Host x86_64 libeasytier_android_jni.so must be loaded",
                VibeQuicNativeBridge.isNativeLoaded());

        int liveRc = VibeQuicNativeBridge.notifyPathHandover(0L, 4004L, 1, "10.144.144.1:47999");
        assertEquals(-1, liveRc);

        assertTrue(VibeQuicNativeBridge.notifyPathHandover(
                Long.MAX_VALUE, 4004L, 2, "10.144.144.1:47999") < 0);
    }
}

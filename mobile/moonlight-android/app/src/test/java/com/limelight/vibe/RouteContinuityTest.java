package com.limelight.vibe;

import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import java.util.concurrent.*;
import java.util.concurrent.atomic.*;
import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33)
public class RouteContinuityTest {
    @Test public void onlyLiveSameLanPeerCanSkipHandover() {
        var lan = VspStreamRoute.parse("0|192.168.43.12:47999|100");
        assertTrue(VspStreamRoute.stillReceivingOnLan(lan, VspStreamRoute.parse("0|192.168.43.12:47999|101")));
        assertFalse(VspStreamRoute.stillReceivingOnLan(lan, lan));
        for (String next : new String[]{null, "bad", "0|192.168.43.12:47999|4", "0|192.168.43.21:47999|101",
                "1|192.168.43.12:47999|101", "2|192.168.43.12:47999|101"}) {
            assertFalse(VspStreamRoute.stillReceivingOnLan(lan, VspStreamRoute.parse(next)));
        }
    }

    @Test public void idleHotspotChecksPrefixAndRejectsUnrelatedRoutes() throws Exception {
        var local = java.net.InetAddress.getByName("192.168.43.1");
        var peer = java.net.InetAddress.getByName("192.168.43.100");
        assertTrue(LocalStreamLink.sameSubnet(local, peer, 24));
        assertTrue(LocalStreamLink.sameSubnet(local, peer, 25));
        assertFalse(LocalStreamLink.sameSubnet(local, peer, 26));
        assertFalse(LocalStreamLink.sameSubnet(local, peer, 0));
        assertFalse(LocalStreamLink.sameSubnet(local, java.net.InetAddress.getByName("192.168.42.1"), 24));
        assertFalse(LocalStreamLink.sameSubnet(local, java.net.InetAddress.getByName("::1"), 24));
    }

    @Test public void changingUplinkLeavesLiveHotspotAloneButRecoversADeadPeer() throws Exception {
        ScheduledExecutorService worker = Executors.newSingleThreadScheduledExecutor();
        AtomicLong rx = new AtomicLong(15);
        AtomicBoolean independent = new AtomicBoolean();
        AtomicInteger migrations = new AtomicInteger(), scans = new AtomicInteger(), repairs = new AtomicInteger();
        NetworkHandoverCoordinator.HandoverBackend backend = new NetworkHandoverCoordinator.HandoverBackend() {
            public VspStreamRoute snapshot(long handle) { return VspStreamRoute.parse("0|192.168.43.9:47999|" + rx.get()); }
            public boolean independentLan(String endpoint) { return independent.get(); }
            public int refreshEasyTierRoutes(String[] dns) { return 0; }
            public int notifyVspPathHandover(long h, long net, int epoch, String target) {
                migrations.incrementAndGet(); return 0;
            }
            public void onHandoverCompleted(long net, int epoch) { repairs.incrementAndGet(); }
        };
        NetworkHandoverCoordinator handover = new NetworkHandoverCoordinator(15L, () -> 52,
                () -> { scans.incrementAndGet(); return "192.168.43.9:47999"; }, backend, worker);
        try {
            handover.seedInitialNetworkHandle(1L);
            handover.start();
            handover.onNetworkCandidateObserved(2L, null, true);
            rx.addAndGet(20);
            worker.schedule(() -> {}, 70, TimeUnit.MILLISECONDS).get(2, TimeUnit.SECONDS);
            assertEquals(0, handover.getHandoverEpoch());
            assertEquals(0, scans.get() + migrations.get() + repairs.get());
            independent.set(true);
            handover.onNetworkCandidateObserved(3L, null, false);
            worker.schedule(() -> {}, 70, TimeUnit.MILLISECONDS).get(2, TimeUnit.SECONDS);
            assertEquals(0, handover.getHandoverEpoch());
            assertEquals(0, scans.get() + migrations.get() + repairs.get());
            independent.set(false);
            handover.onNetworkCandidateObserved(4L, null, false);
            worker.schedule(() -> {}, 70, TimeUnit.MILLISECONDS).get(2, TimeUnit.SECONDS);
            assertEquals(1, scans.get());
            assertEquals(1, migrations.get());
            assertEquals(1, repairs.get());
        } finally { handover.stop(); worker.shutdownNow(); }
    }

    @Test public void maintenanceKickAndDisplayFailuresHaveDifferentCallbacks() throws Exception {
        for (int code : new int[]{-410, -411, -414}) {
            VibeVideoReceiveLoop loop = new VibeVideoReceiveLoop();
            CountDownLatch done = new CountDownLatch(1);
            AtomicInteger reason = new AtomicInteger();
            loop.setTransportEventsListener(new VibeVideoReceiveLoop.TransportEventsListener() {
                public void onTransportLost(long h) { done.countDown(); }
                public void onHostDisconnected(long h) { reason.set(-410); done.countDown(); }
                public void onHostUpdating(long h) { reason.set(-411); done.countDown(); }
                public void onDisplayUnavailable(long h) { reason.set(-414); done.countDown(); }
            });
            try {
                VibeQuicNativeBridge.setPopVideoFrameInterceptorForTest((h, buf, meta) -> code);
                assertTrue(loop.start(5, (track, id, flags, slot, data, length) -> 0));
                assertTrue(done.await(2,TimeUnit.SECONDS));
                assertEquals(code, reason.get());
            } finally { loop.stop(); VibeQuicNativeBridge.setPopVideoFrameInterceptorForTest(null); }
        }
    }

    @Test public void delayedRecoveryCannotStopTheNewStream() throws Exception {
        VibeVideoReceiveLoop loop = new VibeVideoReceiveLoop();
        CountDownLatch reading = new CountDownLatch(1), release = new CountDownLatch(1);
        try {
            VibeQuicNativeBridge.setPopVideoFrameInterceptorForTest((h, buf, meta) -> {
                reading.countDown();
                try { release.await(2, TimeUnit.SECONDS); }
                catch (InterruptedException interrupted) { Thread.currentThread().interrupt(); }
                return VibeProtocolConstants.ERR_SYMBOL_UNAVAILABLE;
            });
            assertTrue(loop.start(8, (track, id, flags, slot, data, length) -> 0));
            assertTrue(reading.await(2, TimeUnit.SECONDS));
            assertFalse(loop.stopFor(7));
            assertTrue(loop.isRunning());
            assertTrue(loop.stopFor(8));
            assertFalse(loop.isRunning());
            assertFalse(loop.stopFor(8));
        } finally {
            release.countDown();
            loop.stop();
            VibeQuicNativeBridge.setPopVideoFrameInterceptorForTest(null);
        }
    }
}

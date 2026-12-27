package com.limelight.vibe;

import android.app.Activity;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.shadows.ShadowMoonBridge;
import java.util.Collections;
import java.util.concurrent.*;
import java.util.concurrent.atomic.*;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;
import static org.junit.Assert.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk=33, shadows=ShadowMoonBridge.class)
public class HandoverRaceTest {
    private static final String PIN = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    private static final String OLD = "192.168.1.51:47999", NEW = "192.168.1.52:47999";
    private static long await(CountDownLatch entered, CountDownLatch release) {
        entered.countDown();
        try { return release.await(2, TimeUnit.SECONDS) ? 1000L : -1L; }
        catch (InterruptedException e) { Thread.currentThread().interrupt(); return -1L; }
    }

    @Test public void oldProbeCannotWriteIntoReplacementSession() throws Exception {
        Activity a = Robolectric.buildActivity(Activity.class).create().get();
        var c = new VibeSessionCoordinator(a, PreferenceConfiguration.readPreferences(a), 1920, 1080);
        var entered = new CountDownLatch(1);
        var release = new CountDownLatch(1);
        var worker = Executors.newSingleThreadExecutor();
        try {
            c.bindActiveTransportHandle(3020, null);
            c.getDirectRaceCoordinator().setCandidateProberForTest((ep,nic,t) -> await(entered,release));
            var future = worker.submit(() -> c.raceAndApplyDirectPath(PIN, Collections.singletonList(OLD), null,47999));
            assertTrue(entered.await(2,TimeUnit.SECONDS));
            c.bindActiveTransportHandle(3021, null);
            c.setActiveServerEndpoint(NEW);
            release.countDown();
            future.get(2,TimeUnit.SECONDS);
            assertEquals(NEW,c.getActiveServerEndpoint());
        } finally { release.countDown(); worker.shutdownNow(); c.destroy(); }
    }

    @Test public void lastCompletionCannotReplaceNewerSuccessfulCandidate() throws Exception {
        var c = new VibeDirectRaceCoordinator(null);
        var entered = new CountDownLatch(1);
        var release = new CountDownLatch(1);
        var worker = Executors.newSingleThreadExecutor();
        try {
            c.setCandidateProberForTest((ep,nic,t) -> OLD.equals(ep) ? await(entered,release) : 1500L);
            var future = worker.submit(() -> c.raceDirectCandidates(PIN,null,Collections.singletonList(OLD),null,47999,1000));
            assertTrue(entered.await(2,TimeUnit.SECONDS));
            assertTrue(c.raceDirectCandidates(PIN,null,Collections.singletonList(NEW),null,47999,1000).directWon);
            release.countDown();
            future.get(2,TimeUnit.SECONDS);
            assertEquals(NEW,c.lookupCachedDirectHint(PIN,"default").winningEndpoint);
        } finally { release.countDown(); worker.shutdownNow(); c.cancelActiveRaces(); }
    }

    @Test public void initialNoSessionObservationCannotMigrateANewSession() throws Exception {
        var worker = Executors.newSingleThreadScheduledExecutor();
        var handle = new AtomicLong();
        var migrations = new AtomicInteger();
        var entered = new CountDownLatch(1);
        var release = new CountDownLatch(1);
        var backend = new NetworkHandoverCoordinator.HandoverBackend() {
            public int refreshEasyTierRoutes(String[] dns) { return 0; }
            public int notifyVspPathHandover(long h, long net, int epoch, String target) {
                migrations.incrementAndGet(); return 0;
            }
            public void onHandoverCompleted(long n,int e) {}
        };
        var handover = new NetworkHandoverCoordinator(5L,handle::get,() -> { await(entered,release); return OLD; },backend,worker);
        try {
            handover.seedInitialNetworkHandle(1L);
            handover.start();
            handover.onNetworkHandleAvailable(2L);
            assertTrue(entered.await(2, TimeUnit.SECONDS));
            handle.set(301);
            release.countDown();
            worker.submit(() -> {}).get(2,TimeUnit.SECONDS);
            assertEquals(0,migrations.get());
            assertEquals(0L, handover.getCommittedNetworkHandle());
            handover.onNetworkHandleAvailable(2L);
            worker.submit(() -> {}).get(2,TimeUnit.SECONDS);
        } finally { release.countDown(); handover.stop(); worker.shutdownNow(); }
    }

    @Test public void repeatedLinkPropertiesDoNotPostponeTheSameCandidate() throws Exception {
        var worker = new ScheduledThreadPoolExecutor(1);
        var initial = new CountDownLatch(1);
        var release = new CountDownLatch(1);
        var completed = new CountDownLatch(1);
        var dns = new AtomicReference<String[]>();
        var timers = new AtomicInteger();
        var backend = new NetworkHandoverCoordinator.HandoverBackend() {
            public int refreshEasyTierRoutes(String[] addresses) { dns.set(addresses); return 0; }
            public int notifyVspPathHandover(long h, long net, int epoch, String target) { return 0; }
            public void onHandoverCompleted(long n,int e) { completed.countDown(); }
        };
        var handover = new NetworkHandoverCoordinator(5L,() -> 55, () -> NEW, backend,worker);
        try {
            handover.seedInitialNetworkHandle(1L);
            handover.start();
            worker.execute(() -> await(initial,release));
            assertTrue(initial.await(1,TimeUnit.SECONDS));
            handover.onNetworkCandidateObserved(2L,new String[]{"192.0.2.5"});
            for (int i=0; i<30; ++i)
                handover.onNetworkCandidateObserved(2L,new String[]{"192.0.2.6"});
            timers.set(worker.getQueue().size());
            release.countDown();
            assertTrue(completed.await(1, TimeUnit.SECONDS));
            assertArrayEquals(new String[]{"192.0.2.6"},dns.get());
            assertEquals(1, timers.get());
        } finally { release.countDown(); handover.stop(); worker.shutdownNow(); }
    }

    @Test public void separateNetworkDoesNotInheritPreviousCandidateDns() throws Exception {
        var worker = Executors.newSingleThreadScheduledExecutor();
        var done = new CountDownLatch(1);
        var dns = new AtomicReference<String[]>();
        var backend = new NetworkHandoverCoordinator.HandoverBackend() {
            public int refreshEasyTierRoutes(String[] addresses) { dns.set(addresses); return 0; }
            public int notifyVspPathHandover(long h, long net, int epoch, String target) { return 0; }
            public void onHandoverCompleted(long n,int e) { done.countDown(); }
        };
        var handover = new NetworkHandoverCoordinator(80L, () -> 55, () -> NEW, backend, worker);
        try {
            handover.seedInitialNetworkHandle(1L);
            handover.start();
            handover.onNetworkCandidateObserved(2L,new String[]{"192.0.2.5"});
            handover.onNetworkCandidateObserved(3L,null);
            assertTrue(done.await(2, TimeUnit.SECONDS));
            assertNull(dns.get());
        } finally { handover.stop(); worker.shutdownNow(); }
    }
}

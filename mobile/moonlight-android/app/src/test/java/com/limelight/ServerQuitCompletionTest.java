package com.limelight;

import android.app.Activity;
import android.os.Looper;

import com.limelight.computers.ComputerManagerService.ComputerManagerBinder;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.NvApp;
import com.limelight.nvstream.http.NvHTTP;
import com.limelight.nvstream.http.PairingManager.PairState;
import com.limelight.utils.ServerHelper;
import com.limelight.vibe.VibeEd25519IdentityManager;
import com.limelight.vibe.VibeHostDiscoveryBridge;

import org.junit.After;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowLooper;

import java.net.SocketTimeoutException;
import java.util.concurrent.Callable;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;

import static org.junit.Assert.*;
import static org.mockito.Mockito.*;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33)
public class ServerQuitCompletionTest {
    private ActivityController<Activity> owner;
    private final AtomicInteger completed = new AtomicInteger();
    private final AtomicInteger failed = new AtomicInteger();

    @Before public void setUp() {
        owner = Robolectric.buildActivity(Activity.class).setup();
    }

    @After public void tearDown() {
        owner.close();
    }

    private void mark(AtomicInteger calls) {
        assertSame(Looper.getMainLooper(), Looper.myLooper());
        calls.incrementAndGet();
    }

    private void checkQuit(Callable<Boolean> reply, boolean success) throws Exception {
        NvHTTP http = mock(NvHTTP.class);
        CompletableFuture<Thread> request = new CompletableFuture<>();
        when(http.quitApp()).thenAnswer(call -> {
            request.complete(Thread.currentThread());
            return reply.call();
        });
        ServerHelper.doQuit(owner.get(), http, "App", () -> mark(completed), () -> mark(failed));
        Thread worker = request.get(3, TimeUnit.SECONDS);
        assertNotSame(Thread.currentThread(), worker);
        worker.join(3000);
        assertFalse(worker.isAlive());
        ShadowLooper.idleMainLooper();
        assertEquals(success ? 1 : 0, completed.get());
        assertEquals(success ? 0 : 1, failed.get());
    }

    @Test public void confirmedQuitCompletesOnUiThread() throws Exception {
        checkQuit(() -> true, true);
    }

    @Test public void negativeReplyOnlyInvokesFailure() throws Exception {
        checkQuit(() -> false, false);
    }

    @Test public void timeoutWithoutMessageStillInvokesFailure() throws Exception {
        checkQuit(() -> { throw new SocketTimeoutException(); }, false);
    }

    @Test public void missingServiceAndSetupFailureEachSettleOnce() {
        ComputerDetails pc = onlineHost();
        NvApp app = new NvApp("App");
        ServerHelper.doQuit(owner.get(), pc, app, null, () -> mark(completed));
        assertEquals(1, completed.get());
        ComputerManagerBinder service = mock(ComputerManagerBinder.class);
        when(service.getUniqueId()).thenThrow(new IllegalStateException());
        ServerHelper.doQuit(owner.get(), pc, app, service, () -> mark(completed));
        ShadowLooper.idleMainLooper();
        verify(service).getUniqueId();
        assertEquals(2, completed.get());
    }

    @Test public void rejectedPairingCannotQuitFromAStaleMenu() {
        ComputerDetails pc = onlineHost();
        String key = "cb".repeat(32);
        pc.uuid = VibeHostDiscoveryBridge.deriveUuidFromEd25519Hex(key);
        var identities = new VibeEd25519IdentityManager(owner.get());
        identities.pinHostPublicKey(pc.uuid, key, 0);
        assertTrue(identities.suspendRejectedPairing(pc.uuid, identities.getPinnedHost(pc.uuid)));
        ComputerManagerBinder service = mock(ComputerManagerBinder.class);
        ServerHelper.doQuit(owner.get(), pc, new NvApp("App"), service, () -> mark(completed));
        ShadowLooper.idleMainLooper();
        verify(service, never()).getUniqueId();
        assertEquals(1, completed.get());
    }

    private static ComputerDetails onlineHost() {
        ComputerDetails pc = new ComputerDetails();
        pc.state = ComputerDetails.State.ONLINE;
        pc.pairState = PairState.PAIRED;
        pc.uuid = "test-pc";
        pc.activeAddress = new ComputerDetails.AddressTuple("192.0.2.1", 47989);
        return pc;
    }
}

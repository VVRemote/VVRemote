package com.limelight;

import android.content.ComponentName;
import android.content.Intent;
import android.content.ServiceConnection;
import android.view.View;
import android.widget.GridView;
import android.widget.TextView;

import com.limelight.computers.ComputerManagerListener;
import com.limelight.computers.ComputerAppListPoller;
import com.limelight.computers.ComputerManagerService;
import com.limelight.computers.ComputerManagerService.ApplistPoller;
import com.limelight.computers.ComputerManagerService.ComputerManagerBinder;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.http.PairingManager.PairState;
import com.limelight.shadows.ShadowGameManager;
import com.limelight.shadows.ShadowMoonBridge;
import com.limelight.utils.CacheHelper;
import com.limelight.vibe.VibeEd25519IdentityManager;
import com.limelight.vibe.VibeHostDiscoveryBridge;
import com.limelight.vibe.VibeQuicNativeBridge;

import org.junit.After;
import org.junit.Before;
import org.junit.BeforeClass;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.mockito.ArgumentCaptor;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.annotation.Config;
import org.robolectric.shadows.ShadowLooper;
import org.robolectric.util.ReflectionHelpers;

import java.io.IOException;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;

import static org.junit.Assert.*;
import static org.mockito.Mockito.*;
import static org.robolectric.Shadows.shadowOf;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 33, shadows = {ShadowMoonBridge.class, ShadowGameManager.class})
public class AppViewRecoveryTest {
    private static final String KEY = "ac".repeat(32);
    private static final String ID = VibeHostDiscoveryBridge.deriveUuidFromEd25519Hex(KEY);
    private static final String EMPTY = "<root status_code=\"200\"/>";
    private static final String DESKTOP = VibeHostDiscoveryBridge.SYNTHETIC_DESKTOP_APPLIST_XML;
    private final ComputerDetails pc = new ComputerDetails();
    private ActivityController<AppView> owner;
    private AppView screen;
    private VibeEd25519IdentityManager identities;
    private ComponentName name;
    private ComputerManagerBinder service;
    private ComputerManagerListener listener;
    private ApplistPoller poller;
    private Runnable failure;

    @BeforeClass public static void suppressLogs() { TestLogSuppressor.install(); }

    @Before public void open() throws Exception {
        pc.name = "Studio";
        pc.uuid = ID;
        pc.activeAddress = pc.localAddress = new ComputerDetails.AddressTuple("192.0.2.15", 47989);
        pc.state = ComputerDetails.State.ONLINE;
        pc.pairState = PairState.PAIRED;
        owner = Robolectric.buildActivity(AppView.class, new Intent()
                .putExtra(AppView.NAME_EXTRA, pc.name).putExtra(AppView.UUID_EXTRA, ID)).setup();
        screen = owner.get();
        ShadowLooper.idleMainLooper();
        name = new ComponentName(screen, ComputerManagerService.class);
        identities = new VibeEd25519IdentityManager(screen);
        identities.pinHostPublicKey(ID, KEY, 0);
        // A local poster prevents the real adapter from starting a network artwork request.
        writeCache("boxart", "1.png", "fixture");
    }

    @After public void close() { owner.close(); }

    private void writeCache(String directory, String leaf, String contents) throws IOException {
        String[] path = directory.equals("boxart") ? new String[]{directory, ID, leaf} : new String[]{directory, leaf};
        try (var out = CacheHelper.openCacheFileForOutput(screen.getCacheDir(), path)) {
            CacheHelper.writeStringToOutputStream(out, contents);
        }
    }

    private ServiceConnection connection() {
        Object binder = ReflectionHelpers.getField(screen, "serviceBinder");
        return ReflectionHelpers.getField(binder, "activeConnection");
    }

    private void connect() throws Exception {
        service = mock(ComputerManagerBinder.class);
        poller = mock(ApplistPoller.class);
        CompletableFuture<Thread> setup = new CompletableFuture<>();
        when(service.getComputer(ID)).thenAnswer(invocation -> {
            setup.complete(Thread.currentThread());
            return pc;
        });
        when(service.getUniqueId()).thenReturn("test-client");
        when(service.createAppListPoller(pc)).thenReturn(poller);
        connection().onServiceConnected(name, service);
        Thread worker = setup.get(3, TimeUnit.SECONDS);
        worker.join(3000);
        assertFalse(worker.isAlive());
        ShadowLooper.idleMainLooper();
        var updates = ArgumentCaptor.forClass(ComputerManagerListener.class);
        verify(service).startPolling(updates.capture());
        listener = updates.getValue();
        var failed = ArgumentCaptor.forClass(Runnable.class);
        verify(poller).setOnFailure(failed.capture());
        failure = failed.getValue();
        verify(poller).start();
    }

    private void publish(String xml) {
        pc.rawAppList = xml;
        listener.notifyComputerUpdated(pc);
        ShadowLooper.idleMainLooper();
    }

    private void message(int resource) {
        assertEquals(View.VISIBLE, screen.findViewById(R.id.vvAppListStatus).getVisibility());
        assertEquals(screen.getString(resource),
                screen.<TextView>findViewById(R.id.vvAppListMessage).getText().toString());
    }

    private GridView grid() { return screen.findViewById(R.id.fragmentView); }

    @Test public void failedVspPollDoesNotPublishOrPersistASyntheticCatalog() throws Exception {
        var bridge = mock(ComputerAppListPoller.HostBridge.class);
        when(bridge.getContext()).thenReturn(screen);
        var realPoller = new ComputerAppListPoller(pc, bridge);
        CountDownLatch unavailable = new CountDownLatch(1);
        realPoller.setOnFailure(unavailable::countDown);
        writeCache("applist", ID, EMPTY);
        VibeQuicNativeBridge.setForceNativeUnavailableForTest(true);
        try {
            realPoller.start();
            assertTrue(unavailable.await(3, TimeUnit.SECONDS));
            assertNull(pc.rawAppList);
            verify(bridge, never()).notifyComputerUpdated(any());
            assertEquals(EMPTY, CacheHelper.readInputStreamToString(
                    CacheHelper.openCacheFileForInput(screen.getCacheDir(), "applist", ID)));
        } finally {
            realPoller.stop();
            VibeQuicNativeBridge.setForceNativeUnavailableForTest(false);
        }
    }

    @Test public void serviceTimeoutCanRebindWithoutPublishingADesktop() throws Exception {
        ServiceConnection old = connection();
        ShadowLooper.idleMainLooper(AppView.LOAD_TIMEOUT_MS, TimeUnit.MILLISECONDS);
        message(R.string.vv_apps_unavailable);
        assertEquals(View.GONE, screen.findViewById(R.id.vvAppListDesktop).getVisibility());
        screen.findViewById(R.id.vvAppListRetry).performClick();
        assertNotSame(old, connection());
        old.onServiceConnected(name, mock(ComputerManagerBinder.class));
        connect();
        publish(DESKTOP);
        assertEquals(1, grid().getCount());
        assertEquals(View.GONE, screen.findViewById(R.id.vvAppListStatus).getVisibility());
    }

    @Test public void onlyAnOnlinePinnedHostGetsATemporaryDesktopAfterTimeout() throws Exception {
        connect();
        message(R.string.vv_apps_loading);
        ShadowLooper.idleMainLooper(AppView.LOAD_TIMEOUT_MS, TimeUnit.MILLISECONDS);
        message(R.string.vv_apps_unavailable);
        View desktop = screen.findViewById(R.id.vvAppListDesktop);
        assertEquals(View.VISIBLE, desktop.getVisibility());
        assertNull(pc.rawAppList);
        assertEquals(0, grid().getCount());
        desktop.performClick();
        Intent intent = shadowOf(screen).getNextStartedActivity();
        assertNotNull(intent);
        assertEquals(Game.class.getName(), intent.getComponent().getClassName());
        assertEquals(ID, intent.getStringExtra(Game.EXTRA_PC_UUID));
        assertEquals(1, intent.getIntExtra(Game.EXTRA_APP_ID, -1));
    }

    @Test @Config(qualifiers = "land")
    public void emptyCatalogIsAuthoritativeAndRetryCanRecover() throws Exception {
        connect();
        publish(EMPTY);
        message(R.string.vv_apps_empty);
        failure.run();
        ShadowLooper.idleMainLooper();
        assertEquals(View.GONE, screen.findViewById(R.id.vvAppListDesktop).getVisibility());
        screen.findViewById(R.id.vvAppListRetry).performClick();
        verify(poller, times(2)).start();
        publish(DESKTOP);
        assertEquals(1, grid().getCount());
        screen.<TextView>findViewById(R.id.vibeAppSearchInput).setText("unmatched");
        message(R.string.vv_apps_filtered);
        assertEquals(View.GONE, screen.findViewById(R.id.vvAppListRetry).getVisibility());
        screen.<TextView>findViewById(R.id.vibeAppSearchInput).setText("");
        assertEquals(1, grid().getCount());
    }

    @Test public void malformedCacheAndFailedPollDoNotBlockLaterCatalogUpdates() throws Exception {
        String invalid = "<root status_code=\"200\"><App><IDX>bad</IDX></App></root>";
        writeCache("applist", ID, invalid);
        connect();
        publish(invalid);
        message(R.string.vv_apps_unavailable);
        publish(DESKTOP);
        failure.run();
        ShadowLooper.idleMainLooper();
        assertEquals(1, grid().getCount());
        assertEquals(View.GONE, screen.findViewById(R.id.vvAppListDesktop).getVisibility());
        publish(EMPTY);
        message(R.string.vv_apps_empty);
    }

    @Test public void serviceLossStopsOnlyThisListenerAndIgnoresItsLateReply() throws Exception {
        writeCache("applist", ID, DESKTOP);
        connect();
        assertEquals(1, grid().getCount());
        ComputerManagerListener stale = listener;
        connection().onServiceDisconnected(name);
        verify(service).stopPolling(stale);
        verify(poller).stop();
        message(R.string.vv_apps_unavailable);
        grid().performItemClick(new View(screen), 0, 1);
        assertNull(shadowOf(screen).getNextStartedActivity());
        connect();
        publish(EMPTY);
        ComputerDetails late = new ComputerDetails(pc);
        late.rawAppList = DESKTOP;
        stale.notifyComputerUpdated(late);
        assertEquals(0, grid().getCount());
        message(R.string.vv_apps_empty);
    }

    @Test public void temporaryOfflineAndExplicitDenialHaveDifferentOutcomes() throws Exception {
        connect();
        pc.state = ComputerDetails.State.OFFLINE;
        publish(null);
        assertFalse(screen.isFinishing());
        assertNotNull(identities.getPinnedHost(ID));
        assertEquals(View.GONE, screen.findViewById(R.id.vvAppListDesktop).getVisibility());
        pc.state = ComputerDetails.State.ONLINE;
        publish(DESKTOP);
        assertEquals(1, grid().getCount());
        assertTrue(identities.suspendRejectedPairing(ID, identities.getPinnedHost(ID)));
        grid().performItemClick(new View(screen), 0, 1);
        assertTrue(screen.isFinishing());
        assertNull(shadowOf(screen).getNextStartedActivity());
        assertEquals(PairState.NOT_PAIRED, pc.pairState);
    }
}

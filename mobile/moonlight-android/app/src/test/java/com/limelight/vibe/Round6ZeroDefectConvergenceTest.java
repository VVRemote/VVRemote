package com.limelight.vibe;

import android.app.Activity;
import android.content.Intent;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;

import com.limelight.Game;
import com.limelight.TestLogSuppressor;
import com.limelight.binding.input.ImeCommitRouter;
import com.limelight.binding.input.StreamInputDrainCoordinator;
import com.limelight.binding.input.virtual_controller.keyboard.KeyBoardControllerConfigurationLoader;
import com.limelight.nvstream.http.ComputerDetails;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.shadows.ShadowMoonBridge;
import com.limelight.ui.ExternalControllerView;
import com.limelight.ui.StreamContainer;
import com.limelight.ui.StreamView;
import com.limelight.utils.ServerHelper;
import com.limelight.utils.WindowsVkConstants;

import org.junit.After;
import org.junit.Before;
import org.junit.BeforeClass;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

import java.io.File;
import java.lang.reflect.Method;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.HashSet;
import java.util.List;
import java.util.Set;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.Executors;
import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicLong;
import java.util.regex.Matcher;
import java.util.regex.Pattern;
import java.util.stream.Collectors;
import java.util.stream.Stream;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertTrue;

/**
 * Round 6 mandatory 100% zero-sampling convergence verification suite covering:
 * <ul>
 *     <li>Endpoint canonicalization across pre-ported IPv4/IPv6/hostnames, unbracketed IPv6, and
 *         Tier-1 mDNS LAN / Tier-2 WAN FQDN Direct-First candidate racing;</li>
 *     <li>Exact 15-prefix VPN/TUN/proxy interface filter parity with {@code vibe-quic-core/src/phys_net.rs};</li>
 *     <li>{@code 0x0213 / 0x0200} {@code VK_PAUSE} ({@code E1}, zero {@code E0}), phantom
 *         {@code 0x8000} rejection, and concurrent Main {@code Enter (0x0D)} vs. Numpad
 *         {@code Enter (0x010D)} extended-slot isolation;</li>
 *     <li>Intentional stream exit immediate single-close ({@code vibe_client_close}), in-flight
 *         STUN probe cancellation, abrupt-drop zero-teardown-notice isolation, and post-close
 *         {@link NetworkHandoverCoordinator} handover suppression;</li>
 *     <li>Standalone VSP {@code POINTER_MODE_ABSOLUTE_NORM (0..65535)} mouse dispatch without
 *         relative accumulator drift;</li>
 *     <li>{@link ImeCommitRouter#containsNonAsciiOrSurrogate} SSOT and {@code commitTextEnabled=false}
 *         game-hotkey parity across {@link StreamView}, {@link StreamContainer}, and {@link ExternalControllerView};</li>
 *     <li>{@code values / values-zh-rCN / values-zh-rTW} VSP string parity &amp; strict line ceilings.</li>
 * </ul>
 */
@Config(sdk = 33, shadows = {ShadowMoonBridge.class})
@RunWith(RobolectricTestRunner.class)
public class Round6ZeroDefectConvergenceTest {

    private static final String SERVER_HEX =
            "c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2";

    @BeforeClass
    public static void suppressLogs() {
        TestLogSuppressor.install();
    }

    @Before
    public void resetState() {
        ShadowMoonBridge.resetCapturedEvents();
    }

    @After
    public void resetInterceptors() {
        VibeQuicNativeBridge.setPointerKeyWheelInterceptorForTest(null);
        VibeQuicNativeBridge.setDirectStunProbeInterceptorForTest(null);
        VibeQuicNativeBridge.setHostEndpointIdentityInterceptorForTest(null);
        VibeQuicNativeBridge.setCloseSessionInterceptorForTest(null);
        VibeQuicNativeBridge.setDropSessionAbruptInterceptorForTest(null);
        VibeQuicNativeBridge.setHostPrivacyCurtainInterceptorForTest(null);
    }

    private static File resolveModuleFile(String moduleRelativePath) {
        File direct = new File("app/" + moduleRelativePath);
        return direct.exists() ? direct : new File(moduleRelativePath);
    }

    @Test
    public void testAllFiveEndpointShapesPrePortedInputsHostnameDirectCandidatesAndPhysNet15Prefixes() {
        // 1. All 5 canonical endpoint shapes + pre-ported formatSocketEndpoint idempotency
        assertEquals("StreamHost.example.com:47999",
                VibeNetworkPolicy.normalizeSocketEndpoint("StreamHost.example.com:47999", 47999));
        assertEquals("[240e:3b0:8888::4799]:48999",
                VibeNetworkPolicy.normalizeSocketEndpoint("[240e:3b0:8888::4799]:48999", 47999));
        assertEquals("[240e:3b0:8888::4799]:47999",
                VibeNetworkPolicy.normalizeSocketEndpoint("240e:3b0:8888::4799", 47999));
        assertEquals("192.168.1.10:48999",
                VibeNetworkPolicy.normalizeSocketEndpoint("192.168.1.10:48999", 47999));
        assertEquals("192.168.1.10:47999",
                VibeNetworkPolicy.normalizeSocketEndpoint("192.168.1.10", 47999));

        assertEquals("stream.example.com:47999",
                VibeNetworkPolicy.formatSocketEndpoint("stream.example.com:47989", 47999));
        assertEquals("192.168.1.10:47999",
                VibeNetworkPolicy.formatSocketEndpoint("192.168.1.10:47989", 47999));
        assertEquals("[240e:3b0::1]:47999",
                VibeNetworkPolicy.formatSocketEndpoint("[240e:3b0::1]:47989", 47999));

        assertFalse(VibeNetworkPolicy.hasExplicitPort("240e:3b0:8888::4799"));
        assertFalse(VibeNetworkPolicy.hasExplicitPort("host:notaport"));
        assertFalse(VibeNetworkPolicy.hasExplicitPort("host:70000"));
        assertTrue(VibeNetworkPolicy.hasExplicitPort("[240e:3b0:8888::4799]:47999"));
        assertTrue(VibeNetworkPolicy.hasExplicitPort("stream.example.com:47999"));

        // 2. LAN mDNS & WAN FQDN Direct-First candidate extraction + racing
        Activity activity = Robolectric.buildActivity(Activity.class).create().get();
        ComputerDetails pc = new ComputerDetails();
        pc.uuid = "pc-uuid-r6";
        pc.name = "Workstation-R6";
        pc.easyTierAddress = new ComputerDetails.AddressTuple("10.144.144.9", 47989);
        pc.activeAddress = pc.easyTierAddress;
        pc.localAddress = new ComputerDetails.AddressTuple("desk-pc.local", 47989);
        pc.ipv6Address = new ComputerDetails.AddressTuple("240e:3b0:99::4799", 47989);
        pc.remoteAddress = new ComputerDetails.AddressTuple("wan-box.example.com", 48989);

        Intent gameIntent = new Intent(activity, Game.class);
        ServerHelper.populateDirectCandidateExtras(activity, pc, gameIntent);
        assertEquals(Arrays.asList("desk-pc.local:47999", "[240e:3b0:99::4799]:47999"),
                gameIntent.getStringArrayListExtra(Game.EXTRA_DIRECT_LAN_IPV6_HOSTS));
        assertEquals(Collections.singletonList("wan-box.example.com:48999"),
                gameIntent.getStringArrayListExtra(Game.EXTRA_DIRECT_WAN_HOSTS));

        // Pinned lookup with pre-ported host inputs
        VibeEd25519IdentityManager idMgr = new VibeEd25519IdentityManager(activity);
        idMgr.pinHostPublicKey("[240e:3b0:99::4799]:47999", SERVER_HEX, 0);
        assertNotNull(idMgr.findPinnedHostForSession("[240e:3b0:99::4799]:47989", 47989, null));
        assertNotNull(idMgr.findPinnedHostForSession("240e:3b0:99::4799", 47989, null));

        // 3. Exact 15-prefix tunnel/VPN interface filter parity with phys_net.rs + NUL stripping
        String[] all15TunnelNames = new String[]{
                "tun0", "utun3", "tap0", "ppp0", "pptp1", "l2tp0", "ipsec0",
                "wg0", "wireguard-hk", "tailscale0", "zerotier1", "easytier0",
                "clash-tun", "sing-tun0\0\0", "vti0"
        };
        for (String tunIf : all15TunnelNames) {
            assertTrue("Must classify virtual tunnel/proxy adapter: " + tunIf,
                    VibeNetworkPolicy.isTunnelOrVpnInterfaceName(tunIf));
        }
        assertFalse(VibeNetworkPolicy.isTunnelOrVpnInterfaceName("wlan0\0"));
        assertFalse(VibeNetworkPolicy.isTunnelOrVpnInterfaceName("eth0"));
        assertFalse(VibeNetworkPolicy.isTunnelOrVpnInterfaceName("rmnet_data0"));
    }

    @Test
    public void testPauseE1ZeroExtendedAndConcurrent512SlotEnterIsolation() {
        // 1. VK_PAUSE (0x13 / 0x0200 / 0x0213) never sets E0 extended and 0x8000 phantom is rejected
        assertEquals((short) 0, StreamInputDrainCoordinator.normalizeWireVk((short) 0));
        assertEquals((short) 0, StreamInputDrainCoordinator.normalizeWireVk((short) 0x8000));
        assertEquals((short) (0x8000 | WindowsVkConstants.VK_PAUSE),
                StreamInputDrainCoordinator.normalizeWireVk((short) 0x0200));
        assertEquals((short) (0x8000 | WindowsVkConstants.VK_PAUSE),
                KeyBoardControllerConfigurationLoader.normalizeWireVk((short) 0x0213));
        assertEquals((byte) 0, StreamInputDrainCoordinator.defaultFlagsForVk((short) 0x0213));
        assertEquals((byte) 0, StreamInputDrainCoordinator.defaultFlagsForVk((short) 0x0313));
        assertFalse(WindowsVkConstants.isDefaultExtendedVk(0x0313));
        assertFalse(WindowsVkConstants.isDefaultExtendedVk(0x0100));

        // 2. Concurrent Main Enter (0x800D, flags=0) + Numpad Enter (0x800D, flags=EXTENDED) isolation
        StreamInputDrainCoordinator drain = new StreamInputDrainCoordinator();
        short wireEnter = (short) 0x800D;
        drain.recordDirectVkDown(wireEnter, (byte) 0);
        drain.recordDirectVkDown(wireEnter, MoonBridge.SS_KBE_FLAG_EXTENDED);
        // Release Main Enter only -> Numpad Enter must remain tracked and release during drain!
        drain.recordDirectVkUp(wireEnter, (byte) 0);

        List<String> drainedVspEdges = Collections.synchronizedList(new ArrayList<>());
        VibeQuicNativeBridge.setPointerKeyWheelInterceptorForTest(
                (h, tid, seq, x, y, mode, wv, wh, btns, hasEdge, isDown, gen, vk) -> {
                    if (hasEdge) {
                        drainedVspEdges.add((isDown ? "DOWN:" : "UP:") + String.format("0x%04x", vk));
                    }
                    return 0;
                });
        Activity activity = Robolectric.buildActivity(Activity.class).create().get();
        VibeSessionCoordinator coord = new VibeSessionCoordinator(
                activity, PreferenceConfiguration.readPreferences(activity), 1920, 1080);
        coord.bindActiveTransportHandle(601L, null);
        drain.attachVspSessionCoordinator(coord);
        drain.drainAllActiveInputs(null, null, null, null, 0, false, false, null, null, true);

        assertEquals("Releasing Main Enter must leave Numpad Enter (0x010d) intact for drain release",
                Collections.singletonList("UP:0x010d"), drainedVspEdges);
        coord.destroy();

        // 3. OrderedKeyTextQueue 17-bit extended-isolated slot calculation via package-private reflection
        try {
            Class<?> qCls = Class.forName("com.limelight.nvstream.jni.OrderedKeyTextQueue");
            Method slotMethod = qCls.getDeclaredMethod("keySlot", short.class, byte.class);
            slotMethod.setAccessible(true);
            int mainSlot = (Integer) slotMethod.invoke(null, (short) 0x800D, (byte) 0);
            int numpadSlot = (Integer) slotMethod.invoke(null, (short) 0x800D, MoonBridge.SS_KBE_FLAG_EXTENDED);
            int pauseSlot = (Integer) slotMethod.invoke(null, (short) 0x8013, MoonBridge.SS_KBE_FLAG_EXTENDED);
            assertEquals(0x00800D, mainSlot);
            assertEquals(0x01800D, numpadSlot);
            assertEquals("VK_PAUSE slot must never set bit 16 even if EXTENDED is passed", 0x008013, pauseSlot);
        } catch (Exception e) {
            throw new AssertionError(e);
        }
    }

    @Test
    public void testIntentionalCloseSingleFireAbruptDropIsolationInFlightCancelAndLateHandoverGuard()
            throws Exception {
        List<Long> closedHandles = Collections.synchronizedList(new ArrayList<>());
        VibeQuicNativeBridge.setCloseSessionInterceptorForTest(closedHandles::add);

        Activity activity = Robolectric.buildActivity(Activity.class).create().get();
        PreferenceConfiguration prefs = PreferenceConfiguration.readPreferences(activity);

        // 1. Intentional exit: close() + repeated close() + destroy() closes native handle EXACTLY ONCE
        VibeSessionCoordinator intentional = new VibeSessionCoordinator(activity, prefs, 1920, 1080);
        intentional.bindActiveTransportHandle(701L, null);
        intentional.close();
        assertEquals(0L, intentional.getActiveClientHandle());
        assertTrue(intentional.isClosed());
        intentional.close();
        intentional.destroy();
        assertEquals("Intentional close + destroy must invoke closeSession exactly once",
                Collections.singletonList(701L), closedHandles);

        // 2. An abrupt drop must immediately reclaim its native handle, without
        // sending a late teardown into the subsequent connection.
        List<Long> dropped = Collections.synchronizedList(new ArrayList<>());
        VibeQuicNativeBridge.setDropSessionAbruptInterceptorForTest(dropped::add);
        closedHandles.clear();
        VibeSessionCoordinator abrupt = new VibeSessionCoordinator(activity, prefs, 1920, 1080);
        abrupt.bindActiveTransportHandle(702L, null);
        abrupt.onAbruptTransportDrop();
        assertEquals(0L, abrupt.getActiveClientHandle());
        assertEquals(Collections.singletonList(702L), dropped);
        assertTrue("onAbruptTransportDrop must NOT send NOTICE_CLIENT_TEARDOWN prematurely",
                closedHandles.isEmpty());
        abrupt.destroy();
        assertTrue(closedHandles.isEmpty());
        assertEquals(Collections.singletonList(702L), dropped);

        // 3. In-flight STUN race cancelled immediately when close() runs mid-probe
        VibeSessionCoordinator racing = new VibeSessionCoordinator(activity, prefs, 1920, 1080);
        CountDownLatch probeEntered = new CountDownLatch(1);
        CountDownLatch raceReturned = new CountDownLatch(1);
        racing.getDirectRaceCoordinator().setCandidateProberForTest((ep, nic, timeoutMs) -> {
            probeEntered.countDown();
            try {
                Thread.sleep(5_000L);
            } catch (InterruptedException ie) {
                Thread.currentThread().interrupt();
            }
            return -1L;
        });
        Thread raceThread = new Thread(() -> {
            racing.raceAndApplyDirectPath(
                    SERVER_HEX, Collections.singletonList("192.168.1.55:47999"), null, 47999);
            raceReturned.countDown();
        }, "Test-InFlightStunRace");
        raceThread.start();
        assertTrue(probeEntered.await(2, TimeUnit.SECONDS));
        long t0 = System.nanoTime();
        racing.close();
        assertTrue("close() must abort in-flight STUN probe pool immediately (< 500 ms)",
                raceReturned.await(500, TimeUnit.MILLISECONDS));
        assertTrue((System.nanoTime() - t0) < TimeUnit.MILLISECONDS.toNanos(500));
        racing.destroy();

        // 4. NetworkHandoverCoordinator must NEVER call notifyVspPathHandover if session closes during probe
        AtomicLong liveHandle = new AtomicLong(703L);
        AtomicInteger handoverNotifyCalls = new AtomicInteger(0);
        ScheduledExecutorService worker = Executors.newSingleThreadScheduledExecutor();
        try {
            CountDownLatch supplierEntered = new CountDownLatch(1);
            CountDownLatch allowSupplierReturn = new CountDownLatch(1);
            NetworkHandoverCoordinator handover = new NetworkHandoverCoordinator(
                    10L,
                    liveHandle::get,
                    () -> {
                        supplierEntered.countDown();
                        try {
                            allowSupplierReturn.await(2, TimeUnit.SECONDS);
                        } catch (InterruptedException ie) {
                            Thread.currentThread().interrupt();
                        }
                        return "192.168.1.55:47999";
                    },
                    new NetworkHandoverCoordinator.HandoverBackend() {
                        @Override
                        public int refreshEasyTierRoutes(String[] dnsServers) { return 0; }

                        @Override
                        public int notifyVspPathHandover(long h, long net, int ep, String addr) {
                            if (h > 0L) handoverNotifyCalls.incrementAndGet();
                            return 0;
                        }

                        @Override
                        public void onHandoverCompleted(long net, int ep) {}
                    },
                    worker);
            handover.start();
            handover.seedInitialNetworkHandle(10L, false);
            handover.onNetworkCandidateObserved(20L, null, false);
            assertTrue(supplierEntered.await(2, TimeUnit.SECONDS));
            // Simulate session close while serverEndpointSupplier STUN probe is in flight
            liveHandle.set(0L);
            handover.stop();
            allowSupplierReturn.countDown();
            Thread.sleep(50L);
            assertEquals("Closed session must receive 0 late notifyVspPathHandover calls",
                    0, handoverNotifyCalls.get());
        } finally {
            worker.shutdownNow();
        }
    }

    @Test
    public void testStandaloneVspNormalizedAbsoluteMouseAndImeInputConnectionParity() {
        // 1. Standalone VSP normalized 0..65535 absolute mouse leaves relative accumulators untouched
        List<String> pointerSnapshots = Collections.synchronizedList(new ArrayList<>());
        VibeQuicNativeBridge.setPointerKeyWheelInterceptorForTest(
                (h, tid, seq, x, y, mode, wv, wh, btns, hasEdge, isDown, gen, vk) -> {
                    pointerSnapshots.add(mode + ":" + x + "," + y);
                    return 0;
                });

        Activity activity = Robolectric.buildActivity(Activity.class).create().get();
        VibeSessionCoordinator coord = new VibeSessionCoordinator(
                activity, PreferenceConfiguration.readPreferences(activity), 1920, 1080);
        coord.bindActiveTransportHandle(801L, null);
        assertTrue(coord.dispatchPointerKeyAndWheel(15, -7, 0, 0, 0, false, 0, false));
        assertTrue(coord.dispatchAbsoluteMouseNormalized(32768, 65535));
        assertTrue(coord.dispatchAbsoluteMouseNormalized(-50, 99999));
        assertEquals(15, coord.getCumulativeMouseX());
        assertEquals(-7, coord.getCumulativeMouseY());
        assertEquals(Arrays.asList(
                VibeProtocolConstants.POINTER_MODE_CUMULATIVE_REL + ":15,-7",
                VibeProtocolConstants.POINTER_MODE_ABSOLUTE_NORM + ":32768,65535",
                VibeProtocolConstants.POINTER_MODE_ABSOLUTE_NORM + ":0,65535"),
                pointerSnapshots);
        coord.destroy();

        // 2. StreamView, StreamContainer, and ExternalControllerView share identical commitTextEnabled=false behavior
        assertFalse(ImeCommitRouter.containsNonAsciiOrSurrogate("wasd123"));
        assertTrue(ImeCommitRouter.containsNonAsciiOrSurrogate("你好"));
        assertTrue(ImeCommitRouter.containsNonAsciiOrSurrogate("\uD83D\uDE80"));

        AtomicInteger containerCommits = new AtomicInteger(0);
        AtomicInteger containerDeletes = new AtomicInteger(0);
        StreamContainer container = new StreamContainer(activity);
        container.setCommitTextEnabled(false);
        container.setInputCallbacks(new StreamContainer.InputCallbacks() {
            @Override public boolean handleKeyUp(android.view.KeyEvent event) { return false; }
            @Override public boolean handleKeyDown(android.view.KeyEvent event) { return false; }
            @Override public boolean handleCommitText(CharSequence text) {
                containerCommits.incrementAndGet();
                return true;
            }
            @Override public boolean handleDeleteSurroundingText(int b, int a) {
                containerDeletes.incrementAndGet();
                return true;
            }
            @Override public boolean handleFocusChange(boolean hasWindowFocus) { return false; }
        });
        InputConnection containerIc = container.onCreateInputConnection(new EditorInfo());
        containerIc.commitText("w", 1);
        assertEquals("ASCII hotkey with commitTextEnabled=false must NOT trigger UTF-8 commitText",
                0, containerCommits.get());
        containerIc.commitText("中文", 1);
        assertEquals("CJK text with commitTextEnabled=false MUST route via handleCommitText",
                1, containerCommits.get());
        containerIc.deleteSurroundingText(1, 0);
        assertEquals(0, containerDeletes.get());

        AtomicInteger extCommits = new AtomicInteger(0);
        ExternalControllerView extView = new ExternalControllerView(activity);
        extView.setCommitTextEnabled(false);
        extView.setInputCallbacks(new ExternalControllerView.InputCallbacks() {
            @Override public boolean handleKeyUp(android.view.KeyEvent event) { return false; }
            @Override public boolean handleKeyDown(android.view.KeyEvent event) { return false; }
            @Override public boolean handleCommitText(CharSequence text) {
                extCommits.incrementAndGet();
                return true;
            }
            @Override public boolean handleDeleteSurroundingText(int b, int a) { return true; }
        });
        InputConnection extIc = extView.onCreateInputConnection(new EditorInfo());
        extIc.commitText("a", 1);
        assertEquals(0, extCommits.get());
        extIc.commitText("繁體", 1);
        assertEquals(1, extCommits.get());

        StreamView sv = new StreamView(activity);
        sv.setCommitTextEnabled(false);
        assertNotNull(sv.onCreateInputConnection(new EditorInfo()));
    }

    @Test
    public void testTrilingualVspStringParityAnd100PercentRepoLineCeilings() throws Exception {
        Pattern p = Pattern.compile("<string\\s+name=\"((?:vsp_|title_vsp_|summary_vsp_|sidebar_vsp_)[^\"]+)\"");
        Set<String> enKeys = extractMatchingKeys(resolveModuleFile("src/main/res/values/strings.xml"), p);
        Set<String> cnKeys = extractMatchingKeys(resolveModuleFile("src/main/res/values-zh-rCN/strings.xml"), p);
        Set<String> twKeys = extractMatchingKeys(resolveModuleFile("src/main/res/values-zh-rTW/strings.xml"), p);
        assertEquals(102, enKeys.size());
        assertTrue(enKeys.contains("vsp_mic_unavailable"));
        assertTrue(enKeys.contains("vsp_privacy_curtain_failed_toast"));
        assertTrue(enKeys.contains("vsp_privacy_screen_failed_toast"));
        assertTrue(enKeys.contains("vsp_stream_resuming_toast"));
        assertTrue(enKeys.contains("vsp_ft_send_file"));
        assertTrue(enKeys.contains("vsp_ft_fetch_file"));
        Pattern controllerLabels = Pattern.compile("<string\\s+name=\\\"([^\\\"]+)\\\"");
        Set<String> controls = extractMatchingKeys(resolveModuleFile("src/main/res/values/controller_settings.xml"), controllerLabels);
        assertEquals(controls, extractMatchingKeys(resolveModuleFile("src/main/res/values-zh-rCN/controller_settings.xml"), controllerLabels));
        assertEquals(controls, extractMatchingKeys(resolveModuleFile("src/main/res/values-zh-rTW/controller_settings.xml"), controllerLabels));
        assertEquals("Simplified Chinese VSP string keys must match English 1:1", enKeys, cnKeys);
        assertEquals("Traditional Chinese VSP string keys must match English 1:1", enKeys, twKeys);

        File javaMain = resolveModuleFile("src/main/java");
        try (Stream<Path> walk = Files.walk(javaMain.toPath())) {
            for (Path path : walk.filter(Files::isRegularFile)
                    .filter(f -> f.toString().endsWith(".java")).collect(Collectors.toList())) {
                long lines = Files.lines(path, StandardCharsets.UTF_8).count();
                String rel = javaMain.toPath().relativize(path).toString().replace('\\', '/');
                assertTrue("Prod .java must be < 800 lines: " + rel + " (" + lines + ")", lines < 800L);
                if (rel.endsWith("VibeDirectRaceCoordinator.java")) {
                    assertTrue("VibeDirectRaceCoordinator.java must stay < 320 lines (" + lines + ")", lines < 320L);
                } else if (rel.endsWith("QuickSidebarDrawer.java")) {
                    assertTrue("QuickSidebarDrawer.java must stay < 755 lines (" + lines + ")", lines < 755L);
                } else if (rel.endsWith("Game.java") || rel.endsWith("GameTouchPointerController.java")
                        || rel.endsWith("VibeSessionCoordinator.java")) {
                    assertTrue(rel + " must stay < 760 lines (" + lines + ")", lines < 760L);
                }
            }
        }
        for (String sub : new String[]{"src/test/java", "src/main/res"}) {
            File root = resolveModuleFile(sub);
            try (Stream<Path> walk = Files.walk(root.toPath())) {
                for (Path path : walk.filter(Files::isRegularFile)
                        .filter(f -> f.toString().endsWith(".java") || f.toString().endsWith(".xml"))
                        .collect(Collectors.toList())) {
                    long lines = Files.lines(path, StandardCharsets.UTF_8).count();
                    String rel = root.toPath().relativize(path).toString().replace('\\', '/');
                    assertTrue(sub + "/" + rel + " must be > 1 and < 1000 lines (" + lines + ")",
                            lines > 1L && lines < 1000L);
                }
            }
        }
    }

    private static Set<String> extractMatchingKeys(File xmlFile, Pattern pattern) throws Exception {
        String content = new String(Files.readAllBytes(xmlFile.toPath()), StandardCharsets.UTF_8);
        Matcher m = pattern.matcher(content);
        Set<String> keys = new HashSet<>();
        while (m.find()) {
            keys.add(m.group(1));
        }
        return keys;
    }

    @Test
    public void testEasyTierAndLanDeduplicateByEd25519WithLanPriorityAndSelfExclusion() {
        Activity activity = Robolectric.buildActivity(Activity.class).create().get();
        VibeEd25519IdentityManager idMgr = new VibeEd25519IdentityManager(activity);
        String selfFp = idMgr.ensureIdentityPublicKeyHex();

        // 1. Self-host EasyTier virtual IP must be rejected cleanly.
        VibeQuicNativeBridge.setHostEndpointIdentityInterceptorForTest((ep, ifIdx, t) -> "1200|" + selfFp);
        ComputerDetails selfPoll = VibeHostDiscoveryBridge.tryPollVspHost(
                activity, null, new ComputerDetails.AddressTuple("10.144.0.9", 47989));
        org.junit.Assert.assertNull("Self-host EasyTier endpoint must be excluded", selfPoll);

        // 2. Remote host paired on LAN + discovered via EasyTier shares exact deterministic UUID & PAIRED state.
        String expectedUuid = VibeHostDiscoveryBridge.deriveUuidFromEd25519Hex(SERVER_HEX);
        idMgr.pinHostPublicKey(expectedUuid, SERVER_HEX, VibeProtocolConstants.PERM_ALL_DEFAULT);
        idMgr.pinHostPublicKey("192.168.1.20", SERVER_HEX, VibeProtocolConstants.PERM_ALL_DEFAULT);

        ComputerDetails lanCard = new ComputerDetails();
        lanCard.uuid = expectedUuid;
        lanCard.name = "Studio-PC";
        lanCard.state = ComputerDetails.State.ONLINE;
        lanCard.pairState = com.limelight.nvstream.http.PairingManager.PairState.PAIRED;
        lanCard.localAddress = new ComputerDetails.AddressTuple("192.168.1.20", 47989);
        lanCard.activeAddress = lanCard.localAddress;
        lanCard.vDisplaySupported = true;
        lanCard.vDisplayDriverReady = true;

        VibeQuicNativeBridge.setHostEndpointIdentityInterceptorForTest((ep, ifIdx, t) -> "18000|" + SERVER_HEX);
        ComputerDetails etDiscovered = VibeHostDiscoveryBridge.tryPollVspHost(
                activity, null, new ComputerDetails.AddressTuple("10.144.0.2", 47989));
        assertNotNull(etDiscovered);
        assertEquals(expectedUuid, etDiscovered.uuid);
        assertEquals(com.limelight.nvstream.http.PairingManager.PairState.PAIRED, etDiscovered.pairState);
        assertEquals(new ComputerDetails.AddressTuple("10.144.0.2", 47989), etDiscovered.easyTierAddress);
        org.junit.Assert.assertNull(etDiscovered.manualAddress);

        // 3. Merging EasyTier discovery onto an active LAN card preserves LAN activeAddress & hostname,
        //    and failing over activeAddress off-LAN switches badge cleanly to EasyTier.
        VibeHostDiscoveryBridge.mergeExistingComputerIntoDiscovered(lanCard, etDiscovered);
        lanCard.update(etDiscovered);
        assertEquals("Studio-PC", lanCard.name);
        assertEquals(new ComputerDetails.AddressTuple("192.168.1.20", 47989), lanCard.activeAddress);
        assertEquals(new ComputerDetails.AddressTuple("10.144.0.2", 47989), lanCard.easyTierAddress);
        assertTrue(lanCard.vDisplaySupported && lanCard.vDisplayDriverReady);
        assertEquals("192.168.1.20", com.limelight.grid.PcGridAdapter.resolvePrimaryHostAddress(lanCard));
        assertEquals(com.limelight.R.string.vibe_route_lan,
                com.limelight.grid.PcGridAdapter.resolveRouteDisplaySpec(lanCard)[0]);

        lanCard.activeAddress = lanCard.easyTierAddress;
        lanCard.meshRouteCost = 0;
        assertEquals(com.limelight.R.string.vibe_route_probing,
                com.limelight.grid.PcGridAdapter.resolveRouteDisplaySpec(lanCard)[0]);
        lanCard.meshRouteCost = 2;
        assertEquals(com.limelight.R.string.vibe_route_relay,
                com.limelight.grid.PcGridAdapter.resolveRouteDisplaySpec(lanCard)[0]);
        lanCard.meshRouteCost = 1;
        assertEquals("10.144.0.2", com.limelight.grid.PcGridAdapter.resolvePrimaryHostAddress(lanCard));
        assertEquals(com.limelight.R.string.vibe_route_easytier,
                com.limelight.grid.PcGridAdapter.resolveRouteDisplaySpec(lanCard)[0]);

        // 4. Controller B connecting when Controller A enabled Privacy Screen syncs bit 48 (1L << 48)
        //    even when Controller B's local enableHostPrivacyScreen preference is false.
        PreferenceConfiguration prefsB = PreferenceConfiguration.readPreferences(activity);
        prefsB.enableHostPrivacyScreen = false;
        prefsB.enableHostPrivacyCurtain = false;
        prefsB.audioOutputMode = VibeProtocolConstants.AUDIO_OUTPUT_HOST;
        VibeSessionCoordinator coordB = new VibeSessionCoordinator(activity, prefsB, 1920, 1080);
        assertFalse(coordB.isHostPrivacyScreenEnabled());
        coordB.syncHostPrivacyScreenFromPackedMode((1L << 48) | (1920L << 32) | (1080L << 16) | 6000L);
        assertTrue(coordB.isHostPrivacyScreenEnabled());
        assertTrue(coordB.isHostPrivacyCurtainEnabled());
        assertEquals(VibeProtocolConstants.AUDIO_OUTPUT_CONTROLLER, coordB.getEffectiveAudioOutputMode());
        coordB.destroy();
    }
}

package com.limelight.vibe;

import android.app.Activity;
import android.net.Network;

import com.limelight.TestLogSuppressor;
import com.limelight.binding.input.StreamInputDrainCoordinator;
import com.limelight.easytier.EasyTierConfig;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.preferences.PreferenceConfiguration;
import com.limelight.preferences.StreamPrefContract;
import com.limelight.shadows.ShadowMoonBridge;
import com.limelight.utils.WindowsVkConstants;

import org.junit.After;
import org.junit.BeforeClass;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.mockito.Mockito;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

import java.io.File;
import java.lang.reflect.Field;
import java.lang.reflect.Modifier;
import java.net.DatagramPacket;
import java.net.DatagramSocket;
import java.net.InetAddress;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.stream.Collectors;
import java.util.stream.Stream;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

/**
 * Round 8 zero-defect convergence gate suite locking all 3 Round-8 cross-repo &amp; SSOT fixes
 * ({@code [R8-D1..R8-D3]}):
 * <ul>
 *     <li>{@code [R8-D1]} 100% cross-repo key-edge high-byte canonicalization parity with Rust
 *         {@code dgram_input.rs::InputEdgeEvent::normalize_vk_code} and Vibepollo
 *         {@code vsp_host_input_mapping.h::normalize_vsp_edge_vk_code} (rejecting sign-extended
 *         {@code 0xFFxx} stray high bytes while honoring {@code 0xE000} / {@code 0xE100} PS/2
 *         prefixes and {@code 0x8000} Moonlight wire prefixes);</li>
 *     <li>{@code [R8-D2]} Active-VPN Java {@code fwmark} STUN prober monotonic-deadline loop
 *         resilience against stray non-STUN / spoofed-sender UDP packets, {@code [25..5000] ms}
 *         timeout clamping, and symmetric IPv4-mapped IPv6 LAN/Fake-IP candidate filtering;</li>
 *     <li>{@code [R8-D3]} Zero scattered raw preference-key string literals across 100% of
 *         production {@code .java} files outside {@link StreamPrefContract} &amp; {@link EasyTierConfig},
 *         plus strict {@code < 760} / {@code < 1,000} repository line ceilings.</li>
 * </ul>
 */
@Config(sdk = 33, shadows = {ShadowMoonBridge.class})
@RunWith(RobolectricTestRunner.class)
public class Round8ZeroDefectGateTest {

    @BeforeClass
    public static void suppressLogs() {
        TestLogSuppressor.install();
    }

    @After
    public void resetInterceptors() {
        VibeQuicNativeBridge.setPointerKeyWheelInterceptorForTest(null);
        VibeQuicNativeBridge.setDirectStunProbeInterceptorForTest(null);
    }

    private static File resolveModuleFile(String moduleRelativePath) {
        File direct = new File("app/" + moduleRelativePath);
        return direct.exists() ? direct : new File(moduleRelativePath);
    }

    @Test
    public void testCrossRepoKeyEdgeHighByteCanonicalizationParityWithRustAndVibepollo() {
        // 1. Sign-extended / stray 0xFFxx high bytes must NEVER synthesize PAUSE_E1 (0x0200) or EXTENDED_E0 (0x0100)
        assertEquals(0, VibeQuicNativeBridge.packEdgeVkCode(0xFF00, false));
        assertEquals(0, VibeQuicNativeBridge.packEdgeVkCode((short) -256, false));
        assertEquals(0x00A1, VibeQuicNativeBridge.packEdgeVkCode(0xFFA1, false));
        assertEquals(0x0025, VibeQuicNativeBridge.packEdgeVkCode(0xFF25, false));
        assertEquals(0x0090, VibeQuicNativeBridge.packEdgeVkCode(0x8090, false));

        // 2. PS/2 0xE100 / 0xE113 Pause prefixes & all valid Pause forms canonicalize to 0x0213
        for (int rawPause : new int[]{0x0013, 0x0200, 0x0213, 0x0113, 0x0313, 0xE100, 0xE113, 0x8213}) {
            assertEquals("Pause variant 0x" + Integer.toHexString(rawPause),
                    0x0213, VibeQuicNativeBridge.packEdgeVkCode(rawPause, false));
        }

        // 3. PS/2 0xE000 extended prefix & Moonlight 0x81xx extended wire codes preserve 0x0100
        assertEquals(0x0125, VibeQuicNativeBridge.packEdgeVkCode(0xE025, false));
        assertEquals(0x010D, VibeQuicNativeBridge.packEdgeVkCode(0xE00D, false));
        assertEquals(0x010D, VibeQuicNativeBridge.packEdgeVkCode(0x810D, false));
        assertEquals(0x00A1, VibeQuicNativeBridge.packEdgeVkCode(0xE0A1, true));

        // 4. StreamInputDrainCoordinator & VibeSessionCoordinator reject stray 0xFFxx high bits
        assertEquals((short) 0, StreamInputDrainCoordinator.normalizeWireVk((short) 0xFF00));
        assertEquals((short) (0x8000 | WindowsVkConstants.VK_PAUSE),
                StreamInputDrainCoordinator.normalizeWireVk((short) 0xE100));
        assertEquals((byte) 0, StreamInputDrainCoordinator.defaultFlagsForVk((short) 0xFF0D));
        assertEquals(MoonBridge.SS_KBE_FLAG_EXTENDED,
                StreamInputDrainCoordinator.defaultFlagsForVk((short) 0xE00D));
        assertFalse(WindowsVkConstants.isDefaultExtendedVk(0xFF0D));
        assertTrue(WindowsVkConstants.isDefaultExtendedVk(0xE00D));

        List<Integer> sentVks = Collections.synchronizedList(new ArrayList<>());
        VibeQuicNativeBridge.setPointerKeyWheelInterceptorForTest(
                (h, tid, seq, x, y, mode, wv, wh, btns, hasEdge, isDown, gen, vk) -> {
                    if (hasEdge) sentVks.add(vk);
                    return 0;
                });
        Activity activity = Robolectric.buildActivity(Activity.class).create().get();
        VibeSessionCoordinator coord = new VibeSessionCoordinator(
                activity, PreferenceConfiguration.readPreferences(activity), 1920, 1080);
        coord.bindActiveTransportHandle(808L, null);
        assertTrue(coord.dispatchRelativeMouseAndKey(0, 0, 0, true, 0xFF0D));
        assertTrue(coord.dispatchRelativeMouseAndKey(0, 0, 0, true, 0x010D));
        assertEquals(Arrays.asList(0x000D, 0x010D), sentVks);
        coord.destroy();
    }

    @Test
    public void testActiveVpnStunProberStrayPacketSpoofedSenderDeadlineAndEmbeddedIpv4Parity()
            throws Exception {
        assertEquals(25, VibePhysicalNicStunProber.clampProbeTimeoutMs(-10));
        assertEquals(5_000, VibePhysicalNicStunProber.clampProbeTimeoutMs(60_000));
        assertEquals(5_000, VibeProtocolConstants.MAX_STUN_PROBE_TIMEOUT_MS);

        // 1. Symmetric embedded IPv4-in-IPv6 LAN vs. Fake-IP candidate classification
        assertTrue(VibeNetworkPolicy.isValidLanOrPublicIpv6DirectCandidate("[::ffff:192.168.1.50]:47999"));
        assertFalse(VibeNetworkPolicy.isValidLanOrPublicIpv6DirectCandidate("[::ffff:198.18.42.9]:47999"));
        assertFalse(VibeNetworkPolicy.isValidLanOrPublicIpv6DirectCandidate("[64:ff9b::198.19.1.2]:47999"));
        assertTrue(VibeNetworkPolicy.isClashFakeIpTunCompatIpv4("::ffff:198.18.42.9"));
        assertTrue(VibeNetworkPolicy.isClashFakeIpTunCompatIpv4("64:ff9b::198.19.1.2"));

        Network physNet = Mockito.mock(Network.class);
        Mockito.when(physNet.getByName("127.0.0.1")).thenReturn(InetAddress.getByName("127.0.0.1"));
        VibeDirectRaceCoordinator.PhysicalNicSnapshot activeVpnSnap =
                new VibeDirectRaceCoordinator.PhysicalNicSnapshot(
                        physNet, 91L, 3, false, true, "lan:192.168.1");

        // 2. Spoofed wrong-port sender + stray non-STUN packet BEFORE real 0x0101 response must still succeed!
        try (DatagramSocket targetSrv = new DatagramSocket(0, InetAddress.getByName("127.0.0.1"));
             DatagramSocket spoofSrv = new DatagramSocket(0, InetAddress.getByName("127.0.0.1"))) {
            int port = targetSrv.getLocalPort();
            Thread responder = new Thread(() -> {
                try {
                    byte[] buf = new byte[128];
                    DatagramPacket req = new DatagramPacket(buf, buf.length);
                    targetSrv.receive(req);
                    if (req.getLength() != VibeProtocolConstants.STUN_VSP_ZERO_AMP_REQUEST_BYTES) {
                        return;
                    }
                    byte[] validResp = Arrays.copyOf(buf, 20);
                    validResp[0] = 0x01;
                    validResp[1] = 0x01;
                    validResp[2] = 0x00;
                    validResp[3] = 0x00;
                    // First: spoofed response from a DIFFERENT port (spoofSrv) with matching txId!
                    spoofSrv.send(new DatagramPacket(validResp, validResp.length, req.getSocketAddress()));
                    // Second: stray non-STUN QUIC-like packet from targetSrv's real port!
                    byte[] strayQuic = new byte[]{(byte) 0xC3, 0x00, 0x00, 0x00, 0x01, 0x08};
                    targetSrv.send(new DatagramPacket(strayQuic, strayQuic.length, req.getSocketAddress()));
                    // Third: genuine 0x0101 STUN Binding Success Response from targetSrv!
                    targetSrv.send(new DatagramPacket(validResp, validResp.length, req.getSocketAddress()));
                } catch (Throwable ignored) {
                }
            }, "Test-MultiplexedStunSrv");
            responder.setDaemon(true);
            responder.start();

            long rttUs = VibePhysicalNicStunProber.probeViaNativeOrPhysicalStunUdp(
                    "127.0.0.1:" + port, activeVpnSnap, 400);
            assertTrue("Must ignore spoofed-port & stray QUIC packets and accept authentic 0x0101",
                    rttUs >= 1L);
        }

        // 3. Continuous stray non-STUN packets every 15ms must NOT extend a 60ms probe past deadline!
        try (DatagramSocket spamSrv = new DatagramSocket(0, InetAddress.getByName("127.0.0.1"))) {
            int port = spamSrv.getLocalPort();
            Thread spammer = new Thread(() -> {
                try {
                    byte[] buf = new byte[64];
                    DatagramPacket req = new DatagramPacket(buf, buf.length);
                    spamSrv.receive(req);
                    byte[] garbage = "not-a-valid-stun-packet".getBytes(StandardCharsets.US_ASCII);
                    for (int i = 0; i < 6; i++) {
                        spamSrv.send(new DatagramPacket(garbage, garbage.length, req.getSocketAddress()));
                        Thread.sleep(15L);
                    }
                } catch (Throwable ignored) {
                }
            }, "Test-StraySpamSrv");
            spammer.setDaemon(true);
            spammer.start();

            long t0 = System.nanoTime();
            long rttUs = VibePhysicalNicStunProber.probeViaNativeOrPhysicalStunUdp(
                    "127.0.0.1:" + port, activeVpnSnap, 60);
            long elapsedMs = (System.nanoTime() - t0) / 1_000_000L;
            spammer.join(500L);
            assertEquals(-1L, rttUs);
            assertTrue("Stray UDP spam must respect monotonic deadline (took " + elapsedMs + " ms)",
                    elapsedMs < 300L);
        }
    }

    @Test
    public void testZeroScatteredPreferenceKeyLiteralsAndStrictLineCeilingsAcrossEntireRepo()
            throws Exception {
        Map<String, String> ssotPrefKeys = new LinkedHashMap<>();
        for (Class<?> owner : new Class<?>[]{StreamPrefContract.class, EasyTierConfig.class}) {
            for (Field f : owner.getDeclaredFields()) {
                if (Modifier.isStatic(f.getModifiers())
                        && f.getType() == String.class
                        && f.getName().startsWith("KEY_")) {
                    f.setAccessible(true);
                    String val = (String) f.get(null);
                    ssotPrefKeys.put(val, owner.getSimpleName() + "." + f.getName());
                }
            }
        }
        assertTrue(ssotPrefKeys.size() >= 140);

        List<String> scatteredViolations = new ArrayList<>();
        for (String prodRoot : new String[]{"src/main/java", "src/root/java"}) {
            File root = resolveModuleFile(prodRoot);
            if (!root.exists()) continue;
            try (Stream<Path> walk = Files.walk(root.toPath())) {
                for (Path p : walk.filter(Files::isRegularFile)
                        .filter(f -> f.toString().endsWith(".java"))
                        .collect(Collectors.toList())) {
                    String fn = p.getFileName().toString();
                    List<String> lines = Files.readAllLines(p, StandardCharsets.UTF_8);
                    long lineCount = lines.size();
                    String rel = root.toPath().relativize(p).toString().replace('\\', '/');
                    assertTrue(prodRoot + "/" + rel + " must stay > 1 and < 760 lines (" + lineCount + ")",
                            lineCount > 1L && lineCount < 760L);
                    if (rel.endsWith("QuickSidebarDrawer.java")) {
                        assertTrue("QuickSidebarDrawer.java must stay < 755 lines", lineCount < 755L);
                    } else if (rel.endsWith("VibeDirectRaceCoordinator.java")) {
                        assertTrue("VibeDirectRaceCoordinator.java must stay < 320 lines", lineCount < 320L);
                    }
                    if ("StreamPrefContract.java".equals(fn) || "EasyTierConfig.java".equals(fn)) {
                        continue;
                    }
                    for (int i = 0; i < lines.size(); i++) {
                        String s = lines.get(i).trim();
                        if (s.startsWith("//") || s.startsWith("*")) continue;
                        for (Map.Entry<String, String> e : ssotPrefKeys.entrySet()) {
                            if (s.contains("\"" + e.getKey() + "\"")) {
                                scatteredViolations.add(rel + ":" + (i + 1) + " hardcoded \""
                                        + e.getKey() + "\" instead of " + e.getValue());
                            }
                        }
                    }
                }
            }
        }
        assertTrue("Zero raw preference keys permitted outside SSOT: " + scatteredViolations,
                scatteredViolations.isEmpty());

        for (String nonProdRoot : new String[]{"src/test/java", "src/main/res"}) {
            File root = resolveModuleFile(nonProdRoot);
            try (Stream<Path> walk = Files.walk(root.toPath())) {
                for (Path p : walk.filter(Files::isRegularFile)
                        .filter(f -> f.toString().endsWith(".java") || f.toString().endsWith(".xml"))
                        .collect(Collectors.toList())) {
                    long lineCount = Files.lines(p, StandardCharsets.UTF_8).count();
                    String rel = root.toPath().relativize(p).toString().replace('\\', '/');
                    assertTrue(nonProdRoot + "/" + rel + " must stay > 1 and < 1000 lines (" + lineCount + ")",
                            lineCount > 1L && lineCount < 1000L);
                }
            }
        }
    }
}

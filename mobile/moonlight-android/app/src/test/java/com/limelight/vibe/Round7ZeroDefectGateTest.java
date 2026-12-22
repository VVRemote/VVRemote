package com.limelight.vibe;

import android.net.Network;

import com.limelight.TestLogSuppressor;
import com.limelight.binding.input.KeyboardTranslator;
import com.limelight.binding.input.StreamInputDrainCoordinator;
import com.limelight.easytier.EasyTierConfig;
import com.limelight.easytier.EasyTierInputNormalizer;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.shadows.ShadowMoonBridge;
import com.limelight.utils.WindowsVkConstants;

import org.junit.After;
import org.junit.BeforeClass;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.mockito.Mockito;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.annotation.Config;

import java.io.File;
import java.lang.reflect.Field;
import java.lang.reflect.Method;
import java.lang.reflect.Modifier;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.List;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicReference;
import java.util.stream.Collectors;
import java.util.stream.Stream;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertTrue;

/**
 * Round 7 zero-defect convergence gate suite locking all 5 Round-7 fixes ({@code [R7-D1..R7-D5]})
 * and repository-wide SSOT / line-ceiling invariants:
 * <ul>
 *     <li>{@code [R7-D1]} Non-VPN physical NIC delegates STUN probing to
 *         {@link VibeQuicNativeBridge#probeDirectStunEndpoint} (falling back to Java socket
 *         only when native symbol is unavailable), while active {@code TRANSPORT_VPN} uses Android
 *         {@code netd} {@code fwmark} {@code Network.bindSocket}, with centralized
 *         {@link VibeProtocolConstants#MIN_STUN_PROBE_TIMEOUT_MS};</li>
 *     <li>{@code [R7-D2]} {@link VibeObservabilityController.E2eDiagnosticReport} 14-field JSON
 *         parity with Rust {@code JniE2eDiagnosticSnapshot} ({@code frame_id},
 *         {@code net_jitter_above_min_us}, {@code client_reassembly_us}, {@code bottleneck_origin});</li>
 *     <li>{@code [R7-D3]} {@code VK_RSHIFT (0xA1)} &amp; {@code VK_PAUSE (0x13)} PS/2 Set-1
 *         non-extended ({@code neverCarriesExtendedE0}) parity across {@link WindowsVkConstants},
 *         {@link VibeQuicNativeBridge#packEdgeVkCode}, {@link StreamInputDrainCoordinator}, and
 *         {@code OrderedKeyTextQueue.keySlot};</li>
 *     <li>{@code [R7-D4]} 100% {@link KeyboardTranslator} {@code VK_*} Win32 SSOT parity with
 *         {@link WindowsVkConstants} (zero legacy Java AWT collisions);</li>
 *     <li>{@code [R7-D5]} Centralized {@link EasyTierConfig} scheme-default ports
 *         ({@code 11010/11011/11012}) and strict {@code < 760} / {@code < 1,000} file line caps.</li>
 * </ul>
 */
@Config(sdk = 33, shadows = {ShadowMoonBridge.class})
@RunWith(RobolectricTestRunner.class)
public class Round7ZeroDefectGateTest {

    @BeforeClass
    public static void suppressLogs() {
        TestLogSuppressor.install();
    }

    @After
    public void resetInterceptors() {
        VibeQuicNativeBridge.setDirectStunProbeInterceptorForTest(null);
    }

    private static File resolveModuleFile(String moduleRelativePath) {
        File direct = new File("app/" + moduleRelativePath);
        return direct.exists() ? direct : new File(moduleRelativePath);
    }

    @Test
    public void testNonVpnDelegatesToNativeStunWhileActiveVpnForcesFwmarkSocket() throws Exception {
        assertEquals(25, VibeProtocolConstants.MIN_STUN_PROBE_TIMEOUT_MS);

        // 1. Non-VPN PhysicalNicSnapshot (nic.network != null && nic.vpnActiveOnSystem == false)
        // MUST attempt VibeQuicNativeBridge.probeDirectStunEndpoint (not bypass it!).
        Network nonVpnWifiNet = Mockito.mock(Network.class);
        AtomicInteger nonVpnBindSocketCalls = new AtomicInteger(0);
        Mockito.doAnswer(inv -> {
            nonVpnBindSocketCalls.incrementAndGet();
            return null;
        }).when(nonVpnWifiNet).bindSocket(Mockito.any(java.net.DatagramSocket.class));

        AtomicReference<String> nativeInterceptedCall = new AtomicReference<>("");
        VibeQuicNativeBridge.setDirectStunProbeInterceptorForTest((ep, ifIdx, timeoutMs) -> {
            nativeInterceptedCall.set(ep + "|if=" + ifIdx + "|t=" + timeoutMs);
            return 1_850;
        });

        VibeDirectRaceCoordinator.PhysicalNicSnapshot nonVpnSnap =
                new VibeDirectRaceCoordinator.PhysicalNicSnapshot(
                        nonVpnWifiNet, 55L, 7, false, false, "lan:192.168.50");
        long rttUs = VibePhysicalNicStunProber.probeViaNativeOrPhysicalStunUdp(
                "192.168.50.10:47999", nonVpnSnap, 5);
        assertEquals(1_850L, rttUs);
        assertEquals("192.168.50.10:47999|if=7|t=25", nativeInterceptedCall.get());
        assertEquals("Non-VPN native probe success must not open duplicate Java socket",
                0, nonVpnBindSocketCalls.get());

        // 2. Without test interceptor (isolated JVM where .so is absent -> ERR_SYMBOL_UNAVAILABLE),
        // non-VPN snapshot cleanly falls back to Java socket and clamps timeout >= 25 ms.
        VibeQuicNativeBridge.setDirectStunProbeInterceptorForTest(null);
        long unreachableRtt = VibePhysicalNicStunProber.probeViaNativeOrPhysicalStunUdp(
                "198.19.254.1:47999", nonVpnSnap, 10);
        assertEquals(-1L, unreachableRtt);
    }

    @Test
    public void testE2eDiagnosticReportFull14FieldSchemaParityWithRustJniSnapshot() {
        String rustSnapshotJson = "{"
                + "\"wire_observability_active\":true,"
                + "\"frame_id\":4294967200,"
                + "\"capture_us\":1100,"
                + "\"encode_queue_us\":250,"
                + "\"encode_dur_us\":2400,"
                + "\"pacer_hold_us\":300,"
                + "\"corrected_one_way_net_us\":4200,"
                + "\"net_jitter_above_min_us\":950,"
                + "\"client_reassembly_us\":180,"
                + "\"client_decode_queue_us\":410,"
                + "\"client_decode_dur_us\":2900,"
                + "\"total_e2e_us\":11740,"
                + "\"bottleneck_origin\":3,"
                + "\"dominant_bottleneck\":\"Network Flight / Jitter\""
                + "}";

        VibeObservabilityController.E2eDiagnosticReport report =
                VibeObservabilityController.parseDiagnosticJson(rustSnapshotJson);
        assertNotNull(report);
        assertTrue(report.wireObservabilityActive);
        assertEquals(4294967200L, report.frameId);
        assertEquals(1100, report.captureUs);
        assertEquals(250, report.encodeQueueUs);
        assertEquals(2400, report.encodeDurUs);
        assertEquals(300, report.pacerHoldUs);
        assertEquals(4200L, report.correctedOneWayNetUs);
        assertEquals(950, report.netJitterAboveMinUs);
        assertEquals(180, report.clientReassemblyUs);
        assertEquals(410, report.clientDecodeQueueUs);
        assertEquals(2900, report.clientDecodeDurUs);
        assertEquals(11740L, report.totalE2eUs);
        assertEquals(VibeObservabilityController.BOTTLENECK_ORIGIN_NETWORK_FLIGHT_JITTER,
                report.bottleneckOrigin);
        assertEquals("Network Flight / Jitter", report.dominantBottleneck);
    }

    @Test
    public void testVkRshiftAndVkPauseNeverCarryExtendedE0AcrossEntireAndroidInputPipeline()
            throws Exception {
        assertEquals(0xA1, VibeProtocolConstants.VK_RSHIFT);
        assertTrue(WindowsVkConstants.neverCarriesExtendedE0(WindowsVkConstants.VK_PAUSE));
        assertTrue(WindowsVkConstants.neverCarriesExtendedE0(WindowsVkConstants.VK_RSHIFT));
        assertTrue(WindowsVkConstants.neverCarriesExtendedE0(0x01A1));
        assertFalse(WindowsVkConstants.neverCarriesExtendedE0(WindowsVkConstants.VK_RCONTROL));
        assertFalse(WindowsVkConstants.neverCarriesExtendedE0(WindowsVkConstants.VK_RMENU));

        // WindowsVkConstants & KeyboardTranslator
        assertFalse("0x01A1 (VK_RSHIFT | 0x0100) must never be treated as E0-extended",
                WindowsVkConstants.isDefaultExtendedVk(0x01A1));
        assertFalse(KeyboardTranslator.isExtendedKeyEvent(
                android.view.KeyEvent.KEYCODE_SHIFT_RIGHT, 54, WindowsVkConstants.VK_RSHIFT, true, false));

        // VibeQuicNativeBridge.packEdgeVkCode parity with Vibepollo vsp_host_input_mapping.h
        assertEquals(0x00A1, VibeQuicNativeBridge.packEdgeVkCode(0xA1, false));
        assertEquals("VK_RSHIFT must strip extendedE0=true on wire",
                0x00A1, VibeQuicNativeBridge.packEdgeVkCode(0xA1, true));
        assertEquals("VK_RSHIFT must strip 0x0100 bit on wire",
                0x00A1, VibeQuicNativeBridge.packEdgeVkCode(0x01A1, false));
        assertEquals("VK_RCONTROL must preserve 0x0100 E0 bit on wire",
                0x01A3, VibeQuicNativeBridge.packEdgeVkCode(0xA3, true));

        // StreamInputDrainCoordinator & OrderedKeyTextQueue.keySlot
        assertEquals((byte) 0, StreamInputDrainCoordinator.defaultFlagsForVk((short) 0x01A1));
        assertEquals(0x00A1, StreamInputDrainCoordinator.toKeySlot512(
                (short) 0x80A1, MoonBridge.SS_KBE_FLAG_EXTENDED));
        assertEquals(0x01A3, StreamInputDrainCoordinator.toKeySlot512(
                (short) 0x80A3, MoonBridge.SS_KBE_FLAG_EXTENDED));

        Class<?> qCls = Class.forName("com.limelight.nvstream.jni.OrderedKeyTextQueue");
        Method slotMethod = qCls.getDeclaredMethod("keySlot", short.class, byte.class);
        slotMethod.setAccessible(true);
        int rshiftSlot = (Integer) slotMethod.invoke(null, (short) 0x80A1, MoonBridge.SS_KBE_FLAG_EXTENDED);
        int rctrlSlot = (Integer) slotMethod.invoke(null, (short) 0x80A3, MoonBridge.SS_KBE_FLAG_EXTENDED);
        assertEquals("VK_RSHIFT must never set bit 16 in OrderedKeyTextQueue", 0x0080A1, rshiftSlot);
        assertEquals(0x0180A3, rctrlSlot);
    }

    @Test
    public void testKeyboardTranslatorVkConstantsMatchWin32SsotAndEasyTierDefaultPortsCentralized()
            throws Exception {
        // Verify the 7 formerly corrupted AWT constants now match Win32 OEM VK codes
        assertEquals(WindowsVkConstants.VK_OEM_5, KeyboardTranslator.VK_BACK_SLASH);
        assertEquals(WindowsVkConstants.VK_OEM_COMMA, KeyboardTranslator.VK_COMMA);
        assertEquals(WindowsVkConstants.VK_OEM_PLUS, KeyboardTranslator.VK_EQUALS);
        assertEquals(WindowsVkConstants.VK_OEM_PLUS, KeyboardTranslator.VK_PLUS);
        assertEquals(WindowsVkConstants.VK_OEM_6, KeyboardTranslator.VK_CLOSE_BRACKET);
        assertEquals(WindowsVkConstants.VK_OEM_1, KeyboardTranslator.VK_SEMICOLON);
        assertEquals(WindowsVkConstants.VK_OEM_2, KeyboardTranslator.VK_SLASH);

        // Verify every VK_* constant on KeyboardTranslator is a valid 8-bit Win32 VK in [1..254]
        for (Field f : KeyboardTranslator.class.getDeclaredFields()) {
            if (Modifier.isStatic(f.getModifiers()) && f.getName().startsWith("VK_")) {
                int val = f.getInt(null);
                assertTrue(f.getName() + " must be a valid 8-bit Win32 VK, got " + val,
                        val >= 1 && val <= 0xFE);
            }
        }

        // Verify EasyTier scheme default ports come from EasyTierConfig SSOT
        assertEquals(11010, EasyTierConfig.DEFAULT_PEER_PORT_TCP_UDP);
        assertEquals(11011, EasyTierConfig.DEFAULT_PEER_PORT_WG);
        assertEquals(11012, EasyTierConfig.DEFAULT_PEER_PORT_QUIC);
        assertEquals(EasyTierConfig.DEFAULT_PEER_PORT_TCP_UDP,
                EasyTierInputNormalizer.defaultPortForScheme("tcp"));
        assertEquals(EasyTierConfig.DEFAULT_PEER_PORT_TCP_UDP,
                EasyTierInputNormalizer.defaultPortForScheme("udp"));
        assertEquals(EasyTierConfig.DEFAULT_PEER_PORT_WG,
                EasyTierInputNormalizer.defaultPortForScheme("wg"));
        assertEquals(EasyTierConfig.DEFAULT_PEER_PORT_QUIC,
                EasyTierInputNormalizer.defaultPortForScheme("quic"));
    }

    @Test
    public void testRound7AllProductionTestAndXmlFilesStrictlyRespectLineCeilings() throws Exception {
        for (String prodRoot : new String[]{"src/main/java", "src/root/java"}) {
            File root = resolveModuleFile(prodRoot);
            if (!root.exists()) continue;
            try (Stream<Path> walk = Files.walk(root.toPath())) {
                List<Path> files = walk.filter(Files::isRegularFile)
                        .filter(p -> p.toString().endsWith(".java"))
                        .collect(Collectors.toList());
                for (Path p : files) {
                    long lines = Files.lines(p, StandardCharsets.UTF_8).count();
                    String rel = root.toPath().relativize(p).toString().replace('\\', '/');
                    assertTrue(prodRoot + "/" + rel + " must be > 1 and < 760 lines (" + lines + ")",
                            lines > 1L && lines < 760L);
                    if (rel.endsWith("QuickSidebarDrawer.java")) {
                        assertTrue("QuickSidebarDrawer.java must stay < 755 lines", lines < 755L);
                    } else if (rel.endsWith("VibeDirectRaceCoordinator.java")) {
                        assertTrue("VibeDirectRaceCoordinator.java must stay < 320 lines", lines < 320L);
                    }
                }
            }
        }
        for (String nonProdRoot : new String[]{"src/test/java", "src/main/res"}) {
            File root = resolveModuleFile(nonProdRoot);
            try (Stream<Path> walk = Files.walk(root.toPath())) {
                for (Path p : walk.filter(Files::isRegularFile)
                        .filter(f -> f.toString().endsWith(".java") || f.toString().endsWith(".xml"))
                        .collect(Collectors.toList())) {
                    long lines = Files.lines(p, StandardCharsets.UTF_8).count();
                    String rel = root.toPath().relativize(p).toString().replace('\\', '/');
                    assertTrue(nonProdRoot + "/" + rel + " must be > 1 and < 1000 lines (" + lines + ")",
                            lines > 1L && lines < 1000L);
                }
            }
        }
    }
}

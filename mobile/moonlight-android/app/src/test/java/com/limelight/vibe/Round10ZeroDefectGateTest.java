package com.limelight.vibe;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import com.limelight.binding.input.StreamInputDrainCoordinator;
import com.limelight.easytier.EasyTierConfig;
import com.limelight.easytier.EasyTierTomlBuilder;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.utils.NetHelper;
import com.limelight.utils.WindowsVkConstants;

import org.junit.After;
import org.junit.Test;

import java.lang.reflect.Method;
import java.net.InetAddress;
import java.util.Arrays;
import java.util.Collections;
import java.util.concurrent.atomic.AtomicInteger;

/**
 * Round-10 zero-defect cross-repo convergence regression suite verifying:
 * <ul>
 *     <li><b>[R10-D1]</b> Unified {@code [25..5000] ms} {@link VibeProtocolConstants#clampStunProbeTimeoutMs}
 *         SSOT across {@link VibeQuicNativeBridge#probeDirectStunEndpoint},
 *         {@link VibeDirectRaceCoordinator#raceDirectCandidates}, and
 *         {@link VibePhysicalNicStunProber#clampProbeTimeoutMs}, plus single-implementation
 *         {@link NetHelper#canonicalizeIpLiteralKey} deduplication in
 *         {@link VibePhysicalNicStunProber#canonicalPeerIpKey};</li>
 *     <li><b>[R10-D2]</b> Cross-repo {@code 0x8300} ({@link WindowsVkConstants#KEY_EDGE_CLEAN_HIGH_MASK}),
 *         {@code 0x8000} ({@link WindowsVkConstants#LEGACY_MOONLIGHT_KEY_PREFIX}),
 *         {@code 0xE000} ({@link WindowsVkConstants#KEY_EDGE_PS2_EXTENDED_E0}), and
 *         {@code 0xE100} ({@link WindowsVkConstants#KEY_EDGE_PS2_PAUSE_E1}) SSOT parity,
 *         high-byte Pause {@code 0xE100 / 0x0200 / 0x8200} {@code neverCarriesExtendedE0} coverage
 *         across {@code OrderedKeyTextQueue.keySlot} and {@link StreamInputDrainCoordinator},
 *         complete {@code VIDEO_FLAG_*} ({@code 0x01..0x80}) wire constants, and RFC 4291
 *         {@code [::7f00:1]} / {@code [::c613:fe01]} parity with Round-9 Rust &amp; Vibepollo.</li>
 * </ul>
 */
public class Round10ZeroDefectGateTest {

    private static final String TEST_ED25519_HEX =
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    @After
    public void tearDown() {
        VibeQuicNativeBridge.setDirectStunProbeInterceptorForTest(null);
    }

    @Test
    public void testR10D1UnifiedStunProbeTimeoutClamp25To5000MsAcrossAllCallSites() {
        assertEquals(25, VibeProtocolConstants.clampStunProbeTimeoutMs(-500));
        assertEquals(25, VibeProtocolConstants.clampStunProbeTimeoutMs(0));
        assertEquals(25, VibeProtocolConstants.clampStunProbeTimeoutMs(10));
        assertEquals(220, VibeProtocolConstants.clampStunProbeTimeoutMs(220));
        assertEquals(5_000, VibeProtocolConstants.clampStunProbeTimeoutMs(5_000));
        assertEquals(5_000, VibeProtocolConstants.clampStunProbeTimeoutMs(60_000));
        assertEquals(5_000, VibePhysicalNicStunProber.clampProbeTimeoutMs(120_000));
        assertEquals(25, VibePhysicalNicStunProber.clampProbeTimeoutMs(1));

        AtomicInteger interceptedBridgeTimeout = new AtomicInteger(-1);
        VibeQuicNativeBridge.setDirectStunProbeInterceptorForTest((ep, ifIdx, timeoutMs) -> {
            interceptedBridgeTimeout.set(timeoutMs);
            return 420;
        });

        assertEquals(420, VibeQuicNativeBridge.probeDirectStunEndpoint("192.168.1.20:47999", 3, 95_000));
        assertEquals(5_000, interceptedBridgeTimeout.get());

        assertEquals(420, VibeQuicNativeBridge.probeDirectStunEndpoint("192.168.1.20:47999", 3, 3));
        assertEquals(25, interceptedBridgeTimeout.get());

        VibeDirectRaceCoordinator racer = new VibeDirectRaceCoordinator(null);
        AtomicInteger observedRacerTimeout = new AtomicInteger(-1);
        racer.setCandidateProberForTest((endpoint, nic, timeoutMs) -> {
            observedRacerTimeout.set(timeoutMs);
            return 350L;
        });
        VibeDirectRaceCoordinator.DirectRaceResult won = racer.raceDirectCandidates(
                TEST_ED25519_HEX,
                null,
                Collections.singletonList("192.168.1.50"),
                Collections.emptyList(),
                47999,
                180_000);
        assertTrue(won.directWon);
        assertEquals(5_000, observedRacerTimeout.get());
    }

    @Test
    public void testR10D1CanonicalPeerIpKeyDelegatesToNetHelperCanonicalizeIpLiteralKey() throws Exception {
        InetAddress ipv4 = InetAddress.getByAddress(new byte[]{(byte) 192, (byte) 168, 10, 44});
        assertEquals("192.168.10.44", VibePhysicalNicStunProber.canonicalPeerIpKey(ipv4));

        // IPv4-mapped IPv6 ::ffff:192.168.10.44 collapses to the exact same canonical IPv4 key
        byte[] mapped = new byte[]{
                0, 0, 0, 0, 0, 0, 0, 0, 0, 0, (byte) 0xff, (byte) 0xff,
                (byte) 192, (byte) 168, 10, 44
        };
        assertEquals(
                VibePhysicalNicStunProber.canonicalPeerIpKey(ipv4),
                VibePhysicalNicStunProber.canonicalPeerIpKey(InetAddress.getByAddress(mapped)));

        byte[] globalV6 = NetHelper.parseIpv6To16Bytes("240e:390:1234::88");
        assertEquals(
                NetHelper.canonicalizeIpLiteralKey("240e:390:1234::88"),
                VibePhysicalNicStunProber.canonicalPeerIpKey(InetAddress.getByAddress(globalV6)));
    }

    @Test
    public void testR10D2KeyEdgeCleanHighMask0x8300AndHighBytePauseE1Parity() throws Exception {
        assertEquals(0x00FF, VibeProtocolConstants.KEY_EDGE_VK_MASK);
        assertEquals(0x0100, VibeProtocolConstants.KEY_EDGE_EXTENDED_E0);
        assertEquals(0x0200, VibeProtocolConstants.KEY_EDGE_PAUSE_E1);
        assertEquals(0x8000, VibeProtocolConstants.LEGACY_MOONLIGHT_KEY_PREFIX);
        assertEquals(0x8300, VibeProtocolConstants.KEY_EDGE_CLEAN_HIGH_MASK);
        assertEquals(0xE000, VibeProtocolConstants.KEY_EDGE_PS2_EXTENDED_E0);
        assertEquals(0xE100, VibeProtocolConstants.KEY_EDGE_PS2_PAUSE_E1);

        assertEquals(0x20, VibeProtocolConstants.VIDEO_FLAG_INTRA_REFRESH);
        assertEquals(0x40, VibeProtocolConstants.VIDEO_FLAG_HAS_SIDEBAND_EXT);
        assertEquals(0x80, VibeProtocolConstants.VIDEO_FLAG_DESKTOP_IDLE_WAKE);

        // High-byte Pause prefixes with zero low byte (0xE100, 0x0200, 0x8200) NEVER carry E0
        assertTrue(WindowsVkConstants.neverCarriesExtendedE0(0x0013));
        assertTrue(WindowsVkConstants.neverCarriesExtendedE0(0x00A1));
        assertTrue(WindowsVkConstants.neverCarriesExtendedE0(0x8013));
        assertTrue(WindowsVkConstants.neverCarriesExtendedE0(0x80A1));
        assertTrue(WindowsVkConstants.neverCarriesExtendedE0(0x0213));
        assertTrue(WindowsVkConstants.neverCarriesExtendedE0(0x0200));
        assertTrue(WindowsVkConstants.neverCarriesExtendedE0(0x8200));
        assertTrue(WindowsVkConstants.neverCarriesExtendedE0(0xE100));
        assertTrue(WindowsVkConstants.neverCarriesExtendedE0(0xE113));

        // Sign-extended 0xFF00 or E0 Numpad Enter 0x010D must NOT be treated as Pause/RShift
        assertFalse(WindowsVkConstants.neverCarriesExtendedE0(0xFF00));
        assertFalse(WindowsVkConstants.neverCarriesExtendedE0(0x010D));

        // OrderedKeyTextQueue.keySlot must NEVER set bit 16 (0x1_0000) on 0xE100 / 0x0200 / 0x80A1
        Class<?> queueClass = Class.forName("com.limelight.nvstream.jni.OrderedKeyTextQueue");
        Method keySlotMethod = queueClass.getDeclaredMethod("keySlot", short.class, byte.class);
        keySlotMethod.setAccessible(true);
        assertEquals(0xE100, ((Integer) keySlotMethod.invoke(
                null, (short) 0xE100, MoonBridge.SS_KBE_FLAG_EXTENDED)).intValue());
        assertEquals(0x0200, ((Integer) keySlotMethod.invoke(
                null, (short) 0x0200, MoonBridge.SS_KBE_FLAG_EXTENDED)).intValue());
        assertEquals(0x80A1, ((Integer) keySlotMethod.invoke(
                null, (short) 0x80A1, MoonBridge.SS_KBE_FLAG_EXTENDED)).intValue());
        assertEquals(0x1_800D, ((Integer) keySlotMethod.invoke(
                null, (short) 0x800D, MoonBridge.SS_KBE_FLAG_EXTENDED)).intValue());

        // StreamInputDrainCoordinator fallback normalization parity with Vibepollo normalize_vsp_key_for_platf
        short normE100 = StreamInputDrainCoordinator.normalizeWireVk((short) 0xE100);
        assertEquals((short) 0x8013, normE100);
        assertEquals(0, StreamInputDrainCoordinator.sanitizeEffectiveFlags(
                (short) 0xE100, normE100, MoonBridge.SS_KBE_FLAG_EXTENDED));

        short norm0200 = StreamInputDrainCoordinator.normalizeWireVk((short) 0x0200);
        assertEquals((short) 0x8013, norm0200);
        assertEquals(0, StreamInputDrainCoordinator.sanitizeEffectiveFlags(
                (short) 0x0200, norm0200, MoonBridge.SS_KBE_FLAG_EXTENDED));

        short norm010D = StreamInputDrainCoordinator.normalizeWireVk((short) 0x010D);
        assertEquals((short) 0x800D, norm010D);
        assertEquals(MoonBridge.SS_KBE_FLAG_EXTENDED,
                StreamInputDrainCoordinator.sanitizeEffectiveFlags((short) 0x010D, norm010D, (byte) 0));

        // Sign-extended 0xFF0D must NOT set E0 extended flag
        short normFF0D = StreamInputDrainCoordinator.normalizeWireVk((short) 0xFF0D);
        assertEquals((short) 0x800D, normFF0D);
        assertEquals(0, StreamInputDrainCoordinator.sanitizeEffectiveFlags(
                (short) 0xFF0D, normFF0D, (byte) 0));
    }

    @Test
    public void testRound9CrossRepoRfc4291HexIpv4EmbeddedBootstrapAndCandidateRejection() {
        assertTrue(NetHelper.isLoopbackOrUnspecifiedOrMulticastHost("[::7f00:1]"));
        assertTrue(NetHelper.isLoopbackOrUnspecifiedOrMulticastHost("[::ffff:7f00:1]"));
        assertTrue(NetHelper.isLoopbackOrUnspecifiedOrMulticastHost("[64:ff9b::a9fe:101]"));
        assertTrue(VibeNetworkPolicy.isOsForbiddenSyntheticEndpoint("[::c613:fe01]:47999"));
        assertTrue(VibeNetworkPolicy.isOsForbiddenSyntheticEndpoint("[::ffff:c613:fe2a]:47999"));

        EasyTierConfig cfg = new EasyTierConfig(
                true,
                "vvremote-easytier",
                "11111111-2222-3333-4444-555555555555",
                "mesh-r10",
                "SecretR10",
                "phone-node",
                false,
                EasyTierConfig.DEFAULT_PUBLIC_SERVER,
                Arrays.asList(
                        "tcp://[::7f00:1]:11010",
                        "udp://[::c613:fe01]:11010",
                        "tcp://[fe80::1]:11010",
                        "tcp://240.0.0.1:11010",
                        "tcp://169.254.10.20:11010",
                        "https://bootstrap.example.com"
                ),
                11010,
                true,
                false,
                true,
                true,
                true,
                false,
                true
        );
        EasyTierTomlBuilder.CompiledPlan plan = EasyTierTomlBuilder.compile(cfg, false);
        assertEquals(Collections.singletonList("https://bootstrap.example.com"), plan.payload.bootstrapPeers);
    }
}

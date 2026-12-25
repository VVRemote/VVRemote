package com.limelight.vibe;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import com.limelight.binding.input.KeyboardTranslator;
import com.limelight.binding.input.StreamInputDrainCoordinator;
import com.limelight.easytier.EasyTierConfig;
import com.limelight.easytier.EasyTierTomlBuilder;
import com.limelight.nvstream.jni.MoonBridge;
import com.limelight.utils.LinuxScancodeToVkTable;
import com.limelight.utils.NetHelper;
import com.limelight.utils.WindowsVkConstants;

import org.junit.Test;

import java.lang.reflect.Field;
import java.lang.reflect.Method;
import java.util.Arrays;
import java.util.Collections;
import java.util.HashSet;
import java.util.List;
import java.util.Set;

/**
 * Round-9 Full-Codebase 100% Zero-Sampling Final Zero-Defect Convergence Gate Test Suite.
 *
 * <p>Locks cross-repo parity across Android ({@code moonlight-android}), Rust
 * ({@code easytier-v2.7.2/easytier-contrib/{vibe-quic-core,easytier-ffi}}), and C++23
 * ({@code Vibepollo/src/{vsp_host_input_mapping.h,easytier/pipe_spec_compiler.cpp}}).</p>
 */
public class Round9ZeroDefectGateTest {

    @Test
    public void testR9D1RouteAPlusPipeSchemeFilterDefaultPortsAndCanonicalSelfInterfaceStripping() throws Exception {
        assertEquals(80, EasyTierConfig.DEFAULT_PEER_PORT_WS_HTTP);
        assertEquals(443, EasyTierConfig.DEFAULT_PEER_PORT_WSS_HTTPS);
        assertEquals(11010, EasyTierTomlBuilder.defaultPipePortForScheme("tcp"));
        assertEquals(11010, EasyTierTomlBuilder.defaultPipePortForScheme("udp"));
        assertEquals(80, EasyTierTomlBuilder.defaultPipePortForScheme("ws"));
        assertEquals(80, EasyTierTomlBuilder.defaultPipePortForScheme("http"));
        assertEquals(443, EasyTierTomlBuilder.defaultPipePortForScheme("wss"));
        assertEquals(443, EasyTierTomlBuilder.defaultPipePortForScheme("https"));
        assertEquals(0, EasyTierTomlBuilder.defaultPipePortForScheme("txt"));
        assertEquals(0, EasyTierTomlBuilder.defaultPipePortForScheme("srv"));

        for (String supported : Arrays.asList("udp", "tcp", "ws", "wss", "http", "https", "txt", "srv")) {
            assertTrue(EasyTierTomlBuilder.isRouteAPlusSupportedPipeScheme(supported));
        }
        assertFalse(EasyTierTomlBuilder.isRouteAPlusSupportedPipeScheme("wg"));
        assertFalse(EasyTierTomlBuilder.isRouteAPlusSupportedPipeScheme("quic"));
        assertFalse(EasyTierTomlBuilder.isRouteAPlusSupportedPipeScheme("faketcp"));

        // Schemeless host:port parity with Vibepollo pipe_spec_compiler.cpp
        assertFalse(EasyTierTomlBuilder.isForbiddenLoopbackOrSelfEndpoint(
                "203.0.113.10:11010", 11010, "phone-node"));
        assertTrue(EasyTierTomlBuilder.isForbiddenLoopbackOrSelfEndpoint(
                "127.0.0.1:11010", 11010, "phone-node"));
        assertTrue(EasyTierTomlBuilder.isForbiddenLoopbackOrSelfEndpoint(
                "http://phone-node", 80, "phone-node"));
        assertTrue(EasyTierTomlBuilder.isForbiddenLoopbackOrSelfEndpoint(
                "https://phone-node/et", 443, "phone-node"));

        // Unsupported wg/quic schemes, synthetic overlay IPs, and CIDR / IPv4-mapped / expanded IPv6 self-loops
        EasyTierConfig cfg = new EasyTierConfig(
                true,
                "vvremote-easytier",
                "11111111-2222-3333-4444-555555555555",
                "mesh-r9",
                "SecretR9",
                "phone-node",
                false,
                EasyTierConfig.DEFAULT_PUBLIC_SERVER,
                Arrays.asList(
                        "udp://203.0.113.10:11010",
                        "http://bootstrap.example.com/et",
                        "https://secure-boot.example.com",
                        "txt://_easytier.example.com",
                        "srv://mesh.example.com",
                        "wg://wg.example.com:11011",
                        "quic://quic.example.com:11012",
                        "http://198.19.254.10",
                        "txt://fd56:5350:0100::1",
                        "srv://127.0.0.1",
                        "udp://[::ffff:192.168.50.88]:11010",
                        "udp://[64:ff9b::192.168.50.88]:11010",
                        "tcp://[2001:0db8:0000:0000:0000:0000:0000:0088]:11010",
                        "udp://198.18.0.42:11010"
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

        Set<String> localIps = new HashSet<>(Arrays.asList(
                "192.168.50.88/24",
                "2001:db8::88/64"
        ));
        EasyTierTomlBuilder.CompiledPlan plan = EasyTierTomlBuilder.compile(cfg, false, localIps);
        assertEquals(8, plan.strippedLoopbackPeerCount);
        assertEquals(
                Arrays.asList(
                        "udp://203.0.113.10:11010",
                        "http://bootstrap.example.com/et",
                        "https://secure-boot.example.com",
                        "txt://_easytier.example.com",
                        "srv://mesh.example.com",
                        "udp://198.18.0.42:11010"
                ),
                plan.payload.bootstrapPeers
        );

        // Verify raw un-ported udp/tcp fallback fills :11010 matching Rust pipe_config.rs
        Field peerUrlsField = EasyTierConfig.class.getDeclaredField("peerUrls");
        peerUrlsField.setAccessible(true);
        List<String> rawUnported = Arrays.asList("udp://203.0.113.55", "tcp://[2001:db8::55]");
        peerUrlsField.set(cfg, rawUnported);
        EasyTierTomlBuilder.CompiledPlan rawPlan = EasyTierTomlBuilder.compile(cfg, false, localIps);
        assertEquals(
                Arrays.asList("udp://203.0.113.55:11010", "tcp://[2001:db8::55]:11010"),
                rawPlan.payload.bootstrapPeers
        );
    }

    @Test
    public void testR9D2StrictRfcIpv4LeadingZeroRejectionAndWhatwgOctalHexLoopbackHardening() {
        // Valid canonical IPv4 addresses including single-zero octets remain valid
        assertEquals(0L, NetHelper.parseIpv4ToLong("0.0.0.0"));
        assertEquals(0x0A000001L, NetHelper.parseIpv4ToLong("10.0.0.1"));
        assertEquals(0x64400001L, NetHelper.parseIpv4ToLong("100.64.0.1"));

        // Multi-digit leading-zero octets rejected identically to Rust Ipv4Addr::from_str & C++23 parse_ipv4_octets
        assertEquals(-1L, NetHelper.parseIpv4ToLong("0177.0.0.1"));
        assertEquals(-1L, NetHelper.parseIpv4ToLong("012.0.0.1"));
        assertEquals(-1L, NetHelper.parseIpv4ToLong("192.168.01.1"));
        assertEquals(-1L, NetHelper.parseIpv4ToLong("00.0.0.1"));
        assertNull(NetHelper.normalizeUnicastIpv4("012.0.0.1"));

        // 012.0.0.1 (WHATWG/POSIX octal 10.0.0.1) must NEVER be misclassified as AT&T public WAN 12.0.0.1
        assertFalse(VibeNetworkPolicy.isGloballyRoutableWanIpv4("012.0.0.1"));
        assertFalse(VibeNetworkPolicy.isValidWanDirectCandidate("012.0.0.1"));

        // Non-canonical WHATWG/POSIX octal, hex, dword, and shorthand IPv4 aliases blocked everywhere
        for (String alias : Arrays.asList(
                "0177.0.0.1", "012.0.0.1", "0x7f.0.0.1", "0x7f000001", "2130706433", "127.1")) {
            assertTrue("Expected WHATWG alias detected: " + alias,
                    NetHelper.isNonCanonicalWhatwgIpv4Alias(alias));
            assertTrue("Expected non-canonical alias rejected as forbidden host: " + alias,
                    NetHelper.isLoopbackOrUnspecifiedOrMulticastHost(alias));
            assertFalse("Alias must never pass WAN hostname check: " + alias,
                    VibeNetworkPolicy.isValidWanDirectCandidate(alias));
            assertFalse("Alias must never pass LAN hostname check: " + alias,
                    VibeNetworkPolicy.isValidLanOrPublicIpv6DirectCandidate(alias));
            assertTrue("Alias must be stripped by EasyTierTomlBuilder: " + alias,
                    EasyTierTomlBuilder.isForbiddenLoopbackOrSelfEndpoint(
                            "udp://" + alias + ":11010", 11010, "phone-node"));
        }

        // Legitimate numeric-prefixed LAN & public DNS names remain valid
        assertTrue(VibeNetworkPolicy.isValidLanOrPublicIpv6DirectCandidate("7950x-pc"));
        assertTrue(VibeNetworkPolicy.isValidLanOrPublicIpv6DirectCandidate("3d-rig.local"));
        assertTrue(VibeNetworkPolicy.isValidWanDirectCandidate("public.easytier.cn"));
        assertFalse(VibeNetworkPolicy.isValidPublicWanHostname("host.123"));
    }

    @Test
    public void testCrossRepoVkRshiftAndVkPauseNeverCarryExtendedE0Parity() throws Exception {
        // Cross-verify Round-8 Rust dgram_input.rs & Vibepollo vsp_host_input_mapping.h parity:
        // VK_RSHIFT (0xA1) -> 0x00A1 (never 0x01A1); VK_PAUSE (0x13) -> 0x0213 on wire (never 0x0113/0x0313)
        assertTrue(WindowsVkConstants.neverCarriesExtendedE0(WindowsVkConstants.VK_RSHIFT));
        assertTrue(WindowsVkConstants.neverCarriesExtendedE0(WindowsVkConstants.VK_PAUSE));

        assertEquals(0x00A1, VibeQuicNativeBridge.packEdgeVkCode(0x80A1, true));
        assertEquals(0x00A1, VibeQuicNativeBridge.packEdgeVkCode(0x01A1, true));
        assertEquals(0x0213, VibeQuicNativeBridge.packEdgeVkCode(0x8013, true));
        assertEquals(0x0213, VibeQuicNativeBridge.packEdgeVkCode(0x0313, true));
        assertEquals(0x0213, VibeQuicNativeBridge.packEdgeVkCode(0x0200, false));

        // OrderedKeyTextQueue.keySlot uses 17-bit key slots: bit 16 (0x1_0000) is set ONLY when E0 is valid
        Class<?> queueCls = Class.forName("com.limelight.nvstream.jni.OrderedKeyTextQueue");
        Method keySlotMethod = queueCls.getDeclaredMethod("keySlot", short.class, byte.class);
        keySlotMethod.setAccessible(true);
        assertEquals(0x80A1, ((Integer) keySlotMethod.invoke(
                null, (short) 0x80A1, MoonBridge.SS_KBE_FLAG_EXTENDED)).intValue());
        assertEquals(0x8013, ((Integer) keySlotMethod.invoke(
                null, (short) 0x8013, MoonBridge.SS_KBE_FLAG_EXTENDED)).intValue());
        assertEquals(0x1_800D, ((Integer) keySlotMethod.invoke(
                null, (short) 0x800D, MoonBridge.SS_KBE_FLAG_EXTENDED)).intValue());

        assertFalse(KeyboardTranslator.isExtendedKeyEvent(
                android.view.KeyEvent.KEYCODE_SHIFT_RIGHT,
                LinuxScancodeToVkTable.KEY_RIGHTSHIFT,
                WindowsVkConstants.VK_RSHIFT,
                true,
                false));
        assertFalse(KeyboardTranslator.isExtendedKeyEvent(
                android.view.KeyEvent.KEYCODE_BREAK,
                LinuxScancodeToVkTable.KEY_PAUSE,
                WindowsVkConstants.VK_PAUSE,
                true,
                false));

        assertEquals((byte) 0, StreamInputDrainCoordinator.defaultFlagsForVk((short) 0x80A1));
        assertEquals((byte) 0, StreamInputDrainCoordinator.defaultFlagsForVk((short) 0x8013));
        assertEquals((short) (0x8000 | WindowsVkConstants.VK_RSHIFT),
                StreamInputDrainCoordinator.normalizeWireVk((short) 0xE0A1));
        assertEquals((short) (0x8000 | WindowsVkConstants.VK_PAUSE),
                StreamInputDrainCoordinator.normalizeWireVk((short) 0xE113));

        // Canonical IP literal key equivalence across CIDR, IPv4-mapped IPv6, NAT64, and compressed IPv6
        String expectedV4Key = "192.168.50.88";
        assertEquals(expectedV4Key, NetHelper.canonicalizeIpLiteralKey("192.168.50.88/24"));
        assertEquals(expectedV4Key, NetHelper.canonicalizeIpLiteralKey("[::ffff:192.168.50.88]"));
        assertEquals(expectedV4Key, NetHelper.canonicalizeIpLiteralKey("::ffff:c0a8:3258"));
        assertEquals(expectedV4Key, NetHelper.canonicalizeIpLiteralKey("64:ff9b::192.168.50.88"));
        assertEquals(
                NetHelper.canonicalizeIpLiteralKey("2001:db8::88"),
                NetHelper.canonicalizeIpLiteralKey("[2001:0db8:0:0:0:0:0:88]%wlan0")
        );
        assertNull(NetHelper.canonicalizeIpLiteralKey("public.easytier.cn"));
        assertEquals(Collections.emptyList(),
                EasyTierTomlBuilder.compile(
                        new EasyTierConfig(
                                true, "vvremote-easytier", "", "mesh-empty", "", "self-host",
                                false, "", Collections.singletonList("wg://only-wg.example.com:11011"),
                                11010, true, false, true, true, true, false, true),
                        false).payload.bootstrapPeers);
    }
}

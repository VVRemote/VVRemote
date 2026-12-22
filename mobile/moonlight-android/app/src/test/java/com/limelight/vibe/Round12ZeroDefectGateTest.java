package com.limelight.vibe;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import com.limelight.easytier.EasyTierConfig;
import com.limelight.easytier.EasyTierInputNormalizer;
import com.limelight.easytier.EasyTierTomlBuilder;

import org.junit.Test;

import java.lang.reflect.Field;
import java.util.Arrays;
import java.util.Collections;
import java.util.HashSet;
import java.util.List;
import java.util.Set;
import java.util.UUID;

/**
 * Round-12 Cross-Repo Simultaneous Zero-Defect Verification Gate regression suite locking
 * {@code [R12-D1]}: 1:1 parity with Round-11 Rust {@code easytier-ffi/src/pipe_config.rs}
 * ({@code prepare_bootstrap_peer_uri} + {@code is_forbidden_bootstrap_peer}) on:
 * <ul>
 *     <li>{@code txt://} and {@code srv://} unbracketed IPv6 bracketing
 *         ({@code txt://2001:db8::55} &rarr; {@code txt://[2001:db8::55]}), {@code %zone} and
 *         trailing-slash stripping, and rejection of illegal {@code :port} suffixes
 *         ({@code txt://mesh.example.com:53}).</li>
 *     <li>Schemeless portless {@code host} promotion onto {@code udp://...:11010} inside
 *         {@link EasyTierTomlBuilder#isForbiddenLoopbackOrSelfEndpoint(String, int, String)}.</li>
 *     <li>Full 22-vector equivalence with Rust {@code test_r11_d1_schemeless_udp_promotion_unbracketed_ipv6_zone_and_8scheme_whitelist_parity}.</li>
 * </ul>
 */
public class Round12ZeroDefectGateTest {

    @Test
    public void testTxtSrvIpv6BracketingPortRejectionAndSchemelessSelfEndpointParity() {
        // EasyTierInputNormalizer 1:1 parity with pipe_config.rs::prepare_bootstrap_peer_uri
        assertEquals("txt://[2001:db8::55]",
                EasyTierInputNormalizer.normalizeSinglePeerUri("txt://2001:db8::55", "udp"));
        assertEquals("srv://[2001:db8::66]",
                EasyTierInputNormalizer.normalizeSinglePeerUri("srv://[2001:db8::66%wlan0]/", "udp"));
        assertEquals("txt://mesh.example.com",
                EasyTierInputNormalizer.normalizeSinglePeerUri("txt://mesh.example.com///", "udp"));
        assertNull(EasyTierInputNormalizer.normalizeSinglePeerUri("txt://mesh.example.com:53", "udp"));
        assertNull(EasyTierInputNormalizer.normalizeSinglePeerUri("srv://[2001:db8::55]:53", "udp"));
        assertNull(EasyTierInputNormalizer.normalizeSinglePeerUri("txt://user@mesh.example.com", "udp"));
        assertNull(EasyTierInputNormalizer.normalizeSinglePeerUri("txt://[2001:db8::55%]", "udp"));

        // Schemeless & portless self-hostname check promotes to udp://...:11010
        assertTrue(EasyTierTomlBuilder.isForbiddenLoopbackOrSelfEndpoint(
                "phone-node", 11010, "phone-node"));
        assertTrue(EasyTierTomlBuilder.isForbiddenLoopbackOrSelfEndpoint(
                "phone-node.", 11010, "phone-node"));
        assertFalse(EasyTierTomlBuilder.isForbiddenLoopbackOrSelfEndpoint(
                "phone-node:22020", 11010, "phone-node"));
        assertTrue(EasyTierTomlBuilder.isForbiddenLoopbackOrSelfEndpoint(
                "txt://mesh.example.com:53", 11010, "phone-node"));
        assertFalse(EasyTierTomlBuilder.isForbiddenLoopbackOrSelfEndpoint(
                "txt://2001:db8::55", 11010, "phone-node"));
    }

    @Test
    public void testExactRustRound11PeerPipeConfigBootstrapVectorParity() throws Exception {
        EasyTierConfig cfg = new EasyTierConfig(
                true,
                EasyTierConfig.INSTANCE_NAME,
                UUID.randomUUID().toString(),
                "vsp-r12-mesh",
                "Secret#R12",
                "phone-node",
                false,
                EasyTierConfig.DEFAULT_PUBLIC_SERVER,
                Collections.emptyList(),
                11010,
                true,
                false,
                true,
                true,
                true,
                false,
                true
        );

        // Mirrors Rust easytier-ffi/src/tests.rs::test_r11_d1_* + txt/srv IPv6 & port edge cases
        List<String> rawBootstrapPeers = Arrays.asList(
                // Valid schemeless & explicit-scheme peers (10 survive):
                "203.0.113.10:11010",
                "203.0.113.55",
                "public.easytier.top:22020",
                "public.easytier.cn",
                "[2001:db8::55]:11010",
                "2001:db8::66",
                "udp://2001:db8::77",
                "tcp://[2001:db8::88%wlan0]:11010",
                "txt://2001:db8::55",
                "srv://[2001:db8::66%wlan0]/",
                // Forbidden / unsupported / malformed entries (13 stripped):
                "127.0.0.1:11010",
                "0177.0.0.1:11010",
                "198.19.254.1:11010",
                "fd56:5350:0100::1",
                "phone-node:11010",
                "phone-node",
                "wg://wg.example.com:11011",
                "quic://quic.example.com:11012",
                "faketcp://ft.example.com:11013",
                "txt://fd56:5350:0100::1",
                "txt://mesh.example.com:53",
                "srv://[2001:db8::55]:53",
                "http://2001:db8::99"
        );

        Field peerUrlsField = EasyTierConfig.class.getDeclaredField("peerUrls");
        peerUrlsField.setAccessible(true);
        peerUrlsField.set(cfg, rawBootstrapPeers);

        Set<String> localIps = new HashSet<>(Collections.singletonList("192.168.50.88"));
        EasyTierTomlBuilder.CompiledPlan plan = EasyTierTomlBuilder.compile(cfg, false, localIps);
        assertEquals(13, plan.strippedLoopbackPeerCount);
        assertEquals(
                Arrays.asList(
                        "udp://203.0.113.10:11010",
                        "udp://203.0.113.55:11010",
                        "udp://public.easytier.top:22020",
                        "udp://public.easytier.cn:11010",
                        "udp://[2001:db8::55]:11010",
                        "udp://[2001:db8::66]:11010",
                        "udp://[2001:db8::77]:11010",
                        "tcp://[2001:db8::88]:11010",
                        "txt://[2001:db8::55]",
                        "srv://[2001:db8::66]"
                ),
                plan.payload.bootstrapPeers
        );
    }
}

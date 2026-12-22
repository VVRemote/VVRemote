package com.limelight.vibe;

import static org.junit.Assert.assertEquals;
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
 * Round-14 Cross-Repo Simultaneous Fixed-Point Gate regression suite locking {@code [R14-D1]}:
 * 1:1 canonical authority deduplication, {@code txt://} &amp; {@code srv://} single/multi
 * trailing-slash stripping, leading-zero integer port normalization, unbracketed
 * {@code http/https/ws/wss} IPv6 rejection across both {@link EasyTierConfig} and raw
 * {@link EasyTierTomlBuilder}, and interior whitespace rejection against Round-13
 * {@code Vibepollo/src/easytier/pipe_spec_compiler.cpp} and Rust
 * {@code easytier-ffi/src/pipe_config.rs}.
 */
public class Round14ZeroDefectGateTest {

    @Test
    public void testRawTomlBuilderCanonicalAuthorityDeduplicationAndTrailingSlashParity()
            throws Exception {
        EasyTierConfig cfg = new EasyTierConfig(
                true,
                EasyTierConfig.INSTANCE_NAME,
                UUID.randomUUID().toString(),
                "vsp-r14-mesh",
                "secret-r14",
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

        // Exact 22-entry canonical deduplication matrix verified against C++23 pipe_spec_compiler.cpp
        List<String> rawPeers = Arrays.asList(
                "TXT://MESH.EXAMPLE.COM///",
                "txt://mesh.example.com/",
                "txt://mesh.example.com",
                "SRV://[2001:DB8::66]///",
                "srv://[2001:db8::66]/",
                "srv://2001:db8::66/",
                "UDP://PUBLIC.EASYTIER.TOP:11010",
                "udp://public.easytier.top:11010",
                "udp://public.easytier.top:011010",
                "udp://public.easytier.top:11010/ignored",
                "tcp://[2001:DB8::88%wlan0]:11010",
                "TCP://[2001:db8::88]:11010/",
                "2001:DB8::66",
                "udp://[2001:db8::66]:11010",
                "HTTPS://BOOT.EXAMPLE.COM/Peers?k=V",
                "https://boot.example.com/Peers?k=V",
                "WS://Boot.Example.Com:8080/ws",
                "ws://boot.example.com:08080/ws",
                "txt://203.0.113.10.///",
                "txt://203.0.113.10",
                "txt://peers.example.com.///",
                "TXT://PEERS.EXAMPLE.COM.",
                // Interior whitespace entries rejected in 1:1 parity with pipe_spec_compiler.cpp & pipe_config.rs
                "udp:// 203.0.113.10:11010",
                "txt:// mesh.example.com",
                "http://boot.example.com /peers"
        );

        Field peerUrlsField = EasyTierConfig.class.getDeclaredField("peerUrls");
        peerUrlsField.setAccessible(true);
        peerUrlsField.set(cfg, rawPeers);

        Set<String> localIps = new HashSet<>(Collections.singletonList("192.168.50.88"));
        EasyTierTomlBuilder.CompiledPlan plan = EasyTierTomlBuilder.compile(cfg, false, localIps);
        assertEquals(3, plan.strippedLoopbackPeerCount);
        assertEquals(
                Arrays.asList(
                        "txt://mesh.example.com",
                        "srv://[2001:db8::66]",
                        "udp://public.easytier.top:11010",
                        "tcp://[2001:db8::88]:11010",
                        "udp://[2001:db8::66]:11010",
                        "https://boot.example.com/Peers?k=V",
                        "ws://boot.example.com:8080/ws",
                        "txt://203.0.113.10",
                        "txt://peers.example.com."
                ),
                plan.payload.bootstrapPeers
        );

        assertTrue(EasyTierTomlBuilder.isForbiddenLoopbackOrSelfEndpoint(
                "udp:// 203.0.113.10:11010", 11010, "phone-node"));
        assertTrue(EasyTierTomlBuilder.isForbiddenLoopbackOrSelfEndpoint(
                "txt:// mesh.example.com", 11010, "phone-node"));
    }

    @Test
    public void testEndToEndEasyTierConfigNormalizerDeduplicationAndHttpUnbracketedIpv6Rejection() {
        assertNull(EasyTierInputNormalizer.normalizeSinglePeerUri("https://2001:db8::55", "udp"));
        assertNull(EasyTierInputNormalizer.normalizeSinglePeerUri("http://2001:db8::99", "udp"));
        assertNull(EasyTierInputNormalizer.normalizeSinglePeerUri("ws://2001:db8::55/ws", "udp"));
        assertNull(EasyTierInputNormalizer.normalizeSinglePeerUri("wss://2001:db8::55/ws", "udp"));
        assertEquals("tcp://[2001:db8::88]:11010",
                EasyTierInputNormalizer.normalizeSinglePeerUri("TCP://[2001:DB8::88%wlan0]:011010", "udp"));

        EasyTierConfig prodCfg = new EasyTierConfig(
                true,
                EasyTierConfig.INSTANCE_NAME,
                UUID.randomUUID().toString(),
                "vsp-r14-prod",
                "secret-r14",
                "phone-node",
                false,
                EasyTierConfig.DEFAULT_PUBLIC_SERVER,
                Arrays.asList(
                        "https://2001:db8::55",
                        "ws://2001:db8::55/ws",
                        "TXT://MESH.EXAMPLE.COM///",
                        "txt://mesh.example.com/",
                        "SRV://[2001:DB8::66%wlan0]///",
                        "srv://2001:db8::66/",
                        "UDP://PUBLIC.EASYTIER.TOP:011010",
                        "public.easytier.top"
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

        EasyTierTomlBuilder.CompiledPlan plan = EasyTierTomlBuilder.compile(prodCfg, false);
        assertEquals(0, plan.strippedLoopbackPeerCount);
        assertEquals(
                Arrays.asList(
                        "txt://mesh.example.com",
                        "srv://[2001:db8::66]",
                        "udp://public.easytier.top:11010"
                ),
                plan.payload.bootstrapPeers
        );
    }
}

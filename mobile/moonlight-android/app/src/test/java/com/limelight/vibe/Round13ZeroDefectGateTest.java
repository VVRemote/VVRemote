package com.limelight.vibe;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import com.limelight.easytier.EasyTierConfig;
import com.limelight.easytier.EasyTierTomlBuilder;

import org.junit.Test;

import java.lang.reflect.Field;
import java.net.InetAddress;
import java.util.Arrays;
import java.util.Collections;
import java.util.HashSet;
import java.util.List;
import java.util.Set;
import java.util.UUID;

/**
 * Round-13 Cross-Repo Simultaneous Fixed-Point Gate regression suite locking {@code [R13-D1]}:
 * 1:1 structural host canonicalization parity across {@link EasyTierTomlBuilder} and
 * {@link VibePhysicalNicStunProber} against Round-12 Rust {@code easytier-ffi/src/pipe_config.rs},
 * {@code vibe-quic-core/src/phys_net.rs}, {@code easytier/src/common/dns.rs}, and C++23
 * {@code Vibepollo/src/easytier/pipe_spec_compiler.cpp}:
 * <ul>
 *     <li>Interior and trailing empty DNS labels ({@code foo..bar.com}, {@code .example.com},
 *         {@code peers.example.com..}, {@code 203.0.113.10..}) and non-IPv6 {@code %zone}
 *         suffixes ({@code udp://example.com%eth0:11010}, {@code txt://example.com%eth0}).</li>
 *     <li>Zero-DNS single-trailing-dot canonical IPv4 fast-path ({@code 203.0.113.10.}) and
 *         WHATWG/empty-label rejection in {@link VibePhysicalNicStunProber#resolvePhysicalTargetAddress}.</li>
 * </ul>
 */
public class Round13ZeroDefectGateTest {

    @Test
    public void testExactRustRound12TrailingDotInteriorEmptyLabelAndNonIpv6ZoneParity()
            throws Exception {
        assertTrue(EasyTierTomlBuilder.isForbiddenLoopbackOrSelfEndpoint(
                "udp://foo..bar.com:11010", 11010, "phone-node"));
        assertTrue(EasyTierTomlBuilder.isForbiddenLoopbackOrSelfEndpoint(
                "udp://.example.com:11010", 11010, "phone-node"));
        assertTrue(EasyTierTomlBuilder.isForbiddenLoopbackOrSelfEndpoint(
                "txt://peers.example.com..", 11010, "phone-node"));
        assertTrue(EasyTierTomlBuilder.isForbiddenLoopbackOrSelfEndpoint(
                "udp://example.com%eth0:11010", 11010, "phone-node"));
        assertTrue(EasyTierTomlBuilder.isForbiddenLoopbackOrSelfEndpoint(
                "txt://example.com%eth0", 11010, "phone-node"));

        EasyTierConfig cfg = new EasyTierConfig(
                true,
                EasyTierConfig.INSTANCE_NAME,
                UUID.randomUUID().toString(),
                "vsp-mesh",
                "secret-r13",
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

        // Exact 18 vectors from Rust easytier-ffi/src/tests.rs::test_r12_d1_* + 2 non-IPv6 %zone cases
        List<String> rawPeers = Arrays.asList(
                "https://2001:db8::55",
                "ws://2001:db8::55/ws",
                "udp://2001:db8::55",
                "udp://[not:valid:ipv6]:11010",
                "udp://[2001:db8::77%]:11010",
                "udp://203.0.113.10..:11010",
                "udp://.example.com:11010",
                "udp://foo..bar.com:11010",
                "udp://example.com\u007f:11010",
                "udp://127.0.0.1.:11010",
                "http://198.19.254.1.",
                "udp://phone-node.",
                "udp://example.com%eth0:11010",
                "txt://example.com%eth0",
                "udp://203.0.113.10.:11010",
                "203.0.113.11.",
                "tcp://198.18.0.10:11010",
                "https://[2001:db8::99]/mesh",
                "txt://peers.example.com.",
                "txt://peers.example.com.."
        );
        Field peerUrlsField = EasyTierConfig.class.getDeclaredField("peerUrls");
        peerUrlsField.setAccessible(true);
        peerUrlsField.set(cfg, rawPeers);

        Set<String> localIps = new HashSet<>(Collections.singletonList("192.168.50.88"));
        EasyTierTomlBuilder.CompiledPlan plan = EasyTierTomlBuilder.compile(cfg, false, localIps);
        assertEquals(14, plan.strippedLoopbackPeerCount);
        assertEquals(
                Arrays.asList(
                        "udp://[2001:db8::55]:11010",
                        "udp://203.0.113.10:11010",
                        "udp://203.0.113.11:11010",
                        "tcp://198.18.0.10:11010",
                        "https://[2001:db8::99]/mesh",
                        "txt://peers.example.com."
                ),
                plan.payload.bootstrapPeers
        );
    }

    @Test
    public void testPhysicalNicStunProberTrailingDotIpv4FastPathAndMalformedHostRejection()
            throws Exception {
        InetAddress resolved = VibePhysicalNicStunProber.resolvePhysicalTargetAddress(
                "203.0.113.10.", null);
        assertNotNull(resolved);
        assertEquals("203.0.113.10", resolved.getHostAddress());

        for (String badHost : Arrays.asList(
                "203.0.113.10..",
                ".example.com",
                "foo..bar.example.com",
                "0177.0.0.1",
                "2130706433",
                "0x7f000001"
        )) {
            assertNull("Expected malformed/WHATWG host rejected: " + badHost,
                    VibePhysicalNicStunProber.resolvePhysicalTargetAddress(badHost, null));
        }
    }
}

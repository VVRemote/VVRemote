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
 * Round-15 Cross-Repo Simultaneous Fixed-Point Gate regression suite locking:
 * <ul>
 *     <li>{@code [R15-D1]} Bracketed non-IPv6 authority rejection ({@code txt://[mesh.example.com]},
 *         {@code srv://[peers.example.com]/}, {@code txt://[203.0.113.10]}, {@code [host%eth0:1]})
 *         across {@link EasyTierTomlBuilder} and {@link EasyTierInputNormalizer} in exact 15-vector
 *         parity with Round-14 Rust {@code easytier-ffi/src/tests.rs::test_r14_d1_*}.</li>
 *     <li>{@code [R15-D2]} Zero-packet pre-bind physical STUN target firewall
 *         ({@link VibeNetworkPolicy#isForbiddenPhysicalStunTarget(String)},
 *         {@link VibeQuicNativeBridge#probeDirectStunEndpoint(String, int, int)}, and
 *         {@link VibePhysicalNicStunProber}) rejecting synthetic ULA/overlay bus,
 *         {@code 198.18.0.0/15} Fake-IP (including IPv4-mapped / NAT64), unspecified
 *         ({@code 0.0.0.0:47999}, {@code [::]:47999}), and explicit {@code :0} / out-of-range ports
 *         ({@code 203.0.113.10:0}) in {@code < 50 ms} without socket timeout waits, matching
 *         Round-14 Rust {@code stun_mux.rs::ensure_physical_stun_target_allowed}
 *         ({@code test_r14_d2_*}).</li>
 * </ul>
 */
public class Round15ZeroDefectGateTest {

    @Test
    public void testExactRustRound14BracketedNonIpv6RejectionAndCanonicalAuthorityMatrix()
            throws Exception {
        for (String malformedBracketed : Arrays.asList(
                "txt://[mesh.example.com]",
                "srv://[peers.example.com]/",
                "txt://[203.0.113.10]",
                "txt://[mesh.example.com%eth0:1]",
                "udp://[mesh.example.com%eth0:1]:11010"
        )) {
            assertNull("EasyTierInputNormalizer must reject bracketed non-IPv6: " + malformedBracketed,
                    EasyTierInputNormalizer.normalizeSinglePeerUri(malformedBracketed, "udp"));
            assertTrue("EasyTierTomlBuilder must treat bracketed non-IPv6 as forbidden: " + malformedBracketed,
                    EasyTierTomlBuilder.isForbiddenLoopbackOrSelfEndpoint(
                            malformedBracketed, 11010, "phone-node"));
        }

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

        // Exact 15 vectors from Rust easytier-ffi/src/tests.rs::test_r14_d1_*
        List<String> rawPeers = Arrays.asList(
                "txt://mesh.example.com",
                "txt://mesh.example.com/",
                "txt://mesh.example.com///",
                "TXT://MESH.EXAMPLE.COM///",
                "srv://[2001:db8::66]",
                "srv://[2001:db8::66]/",
                "srv://[2001:DB8::66%wlan0]///",
                "srv://2001:DB8::66/",
                "udp://PUBLIC.EASYTIER.CN:11010/",
                "public.easytier.cn",
                "txt://peers.example.com./",
                "txt://[mesh.example.com]",
                "srv://[peers.example.com]/",
                "txt://example.com%eth0/",
                "udp://example.com%eth0:11010"
        );

        Field peerUrlsField = EasyTierConfig.class.getDeclaredField("peerUrls");
        peerUrlsField.setAccessible(true);
        peerUrlsField.set(cfg, rawPeers);

        Set<String> localIps = new HashSet<>(Collections.singletonList("192.168.50.88"));
        EasyTierTomlBuilder.CompiledPlan plan = EasyTierTomlBuilder.compile(cfg, false, localIps);
        assertEquals(4, plan.strippedLoopbackPeerCount);
        assertEquals(
                Arrays.asList(
                        "txt://mesh.example.com",
                        "srv://[2001:db8::66]",
                        "udp://public.easytier.cn:11010",
                        "txt://peers.example.com."
                ),
                plan.payload.bootstrapPeers
        );
    }

    @Test
    public void testExactRustRound14StunProberZeroPacketSyntheticFakeIpUnspecifiedAndPortZeroGuard()
            throws Exception {
        // Valid direct & local loopback STUN targets remain allowed
        assertFalse(VibeNetworkPolicy.isForbiddenPhysicalStunTarget("192.168.1.20:47999"));
        assertFalse(VibeNetworkPolicy.isForbiddenPhysicalStunTarget("203.0.113.10.:47999"));
        assertFalse(VibeNetworkPolicy.isForbiddenPhysicalStunTarget("[2001:db8::1]:47999"));
        assertFalse(VibeNetworkPolicy.isForbiddenPhysicalStunTarget("127.0.0.1:47999"));
        assertFalse(VibeNetworkPolicy.isForbiddenPhysicalStunTarget("7950x-pc.local"));

        // Exact 9 vectors from Rust vibe-quic-core test_r14_d2_* + IPv6 unspecified/port-zero variants
        List<String> forbiddenTargets = Arrays.asList(
                "[fd56:5350:0100:1::1]:47999",
                "198.19.254.1:47999",
                "198.19.254.1.:47999",
                "198.18.0.42:47999",
                "198.19.10.20.:47999",
                "[::ffff:198.18.0.42]:47999",
                "[64:ff9b::198.18.0.42]:47999",
                "0.0.0.0:47999",
                "[::]:47999",
                "[::ffff:0.0.0.0]:47999",
                "203.0.113.10:0",
                "[2001:db8::1]:0",
                "203.0.113.10:99999"
        );

        long t0Ns = System.nanoTime();
        for (String target : forbiddenTargets) {
            assertTrue("Expected STUN target forbidden: " + target,
                    VibeNetworkPolicy.isForbiddenPhysicalStunTarget(target));
            assertEquals("JNI bridge must reject forbidden STUN target immediately: " + target,
                    -1, VibeQuicNativeBridge.probeDirectStunEndpoint(target, 0, 500));
            assertEquals("Java physical STUN prober must reject target in 0 packets: " + target,
                    -1L, VibePhysicalNicStunProber.probeViaAndroidPhysicalSocket(target, null, 500));
            assertEquals("Unified native/physical STUN prober must reject target in 0 packets: " + target,
                    -1L, VibePhysicalNicStunProber.probeViaNativeOrPhysicalStunUdp(target, null, 500));
        }
        long elapsedMs = (System.nanoTime() - t0Ns) / 1_000_000L;
        assertTrue("All 13 forbidden STUN rejections must fail closed without socket timeout wait (took "
                + elapsedMs + " ms)", elapsedMs < 50L);

        assertNull(VibePhysicalNicStunProber.resolvePhysicalTargetAddress("0.0.0.0", null));
        assertNull(VibePhysicalNicStunProber.resolvePhysicalTargetAddress("[::]", null));
    }
}

package com.limelight.vibe;

import org.junit.Test;

import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.util.zip.CRC32;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotEquals;
import static org.junit.Assert.assertTrue;

/**
 * Round-18 external audit closure verification for VV Remote Android:
 * <ul>
 *     <li>376 B {@code WEAK_NET_MIGRATION_PROBE_BYTES} + 27 B minimum 1-RTT overhead
 *         ({@code 3 * (376 + 27) = 1,209 >= 1,200 B} RFC 9000 &sect;8.1 anti-amplification);</li>
 *     <li>{@code 198.19.254.0/24} synthetic test bus isolated from Clash default {@code 198.18.0.1/16}
 *         Fake-IP pool ({@code 198.18.254.1} remains routable as Fake-IP TUN);</li>
 *     <li>76 B strict zero-amplification {@code VP01} STUN Binding Request with IEEE CRC-32
 *         {@code FINGERPRINT (0x8028)} and {@code 0-RTT} {@code HmacSHA256} {@code punch_token} KDF parity.</li>
 * </ul>
 */
public class Round18ExternalAuditClosureTest {

    @Test
    public void testRfc9000AntiAmplification376ByteProbeAndUpperHalfSyntheticBus() {
        assertEquals(376, VibeProtocolConstants.WEAK_NET_MIGRATION_PROBE_BYTES);
        assertEquals(0, VibeProtocolConstants.WEAK_NET_MIGRATION_PROBE_BYTES % 8);
        assertEquals(27, VibeProtocolConstants.MIN_QUIC_1RTT_PROBE_OVERHEAD_BYTES);
        int minQuicUdpBytes = VibeProtocolConstants.WEAK_NET_MIGRATION_PROBE_BYTES
                + VibeProtocolConstants.MIN_QUIC_1RTT_PROBE_OVERHEAD_BYTES;
        assertEquals(403, minQuicUdpBytes);
        assertTrue(3 * minQuicUdpBytes >= 1200);

        // Clash default 198.18.0.1/16 upper address 198.18.254.1 MUST remain routable Fake-IP TUN!
        assertFalse(VibeNetworkPolicy.isVspSyntheticOverlayBusIpv4("198.18.254.1"));
        assertTrue(VibeNetworkPolicy.isClashFakeIpTunCompatIpv4("198.18.254.1"));
        assertFalse(VibeNetworkPolicy.isOsForbiddenSyntheticEndpoint("198.18.254.1:47999"));

        // Upper-half 198.19.254.0/24 synthetic bus MUST be blocked on physical OS sockets!
        assertTrue(VibeNetworkPolicy.isVspSyntheticOverlayBusIpv4("198.19.254.1"));
        assertFalse(VibeNetworkPolicy.isClashFakeIpTunCompatIpv4("198.19.254.1"));
        assertTrue(VibeNetworkPolicy.isOsForbiddenSyntheticEndpoint("198.19.254.1:47999"));
        assertTrue(VibeNetworkPolicy.isOsForbiddenSyntheticEndpoint("[::ffff:198.19.254.42]:47999"));
    }

    @Test
    public void testZeroAmplification76ByteVp01StunRequestAndHmacKdfDeterminism() {
        byte[] hostPk = new byte[32];
        for (int i = 0; i < 32; i++) {
            hostPk[i] = (byte) (0xA0 + i);
        }
        long tok1 = VibePhysicalNicStunProber.deriveVp01PunchToken(hostPk, 5_900_000L);
        long tok2 = VibePhysicalNicStunProber.deriveVp01PunchToken(hostPk, 5_900_000L);
        long tokNext = VibePhysicalNicStunProber.deriveVp01PunchToken(hostPk, 5_900_001L);
        assertNotEquals(0L, tok1);
        assertEquals(tok1, tok2);
        assertNotEquals(tok1, tokNext);

        byte[] txId = "VSP1R18STUN!".getBytes(StandardCharsets.US_ASCII);
        byte[] pkt = VibePhysicalNicStunProber.buildVspZeroAmpStunRequest76B(txId, tok1);
        assertEquals(76, pkt.length);

        ByteBuffer buf = ByteBuffer.wrap(pkt);
        assertEquals(0x0001, buf.getShort() & 0xFFFF);
        assertEquals(56, buf.getShort() & 0xFFFF);
        assertEquals(VibeProtocolConstants.STUN_MAGIC_COOKIE, buf.getInt());
        buf.position(20);
        assertEquals(VibeProtocolConstants.STUN_ATTR_VSP_PRFLX, buf.getShort() & 0xFFFF);
        assertEquals(16, buf.getShort() & 0xFFFF);
        byte[] magic4 = new byte[4];
        buf.get(magic4);
        assertEquals("VP01", new String(magic4, StandardCharsets.US_ASCII));
        assertEquals(tok1, buf.getLong());

        // Verify trailing IEEE 802.3 CRC-32 FINGERPRINT (0x8028 ^ 0x5354554E)
        CRC32 crc = new CRC32();
        crc.update(pkt, 0, 68);
        int expectedFp = ((int) crc.getValue()) ^ VibeProtocolConstants.STUN_FINGERPRINT_XOR;
        buf.position(68);
        assertEquals(VibeProtocolConstants.STUN_ATTR_FINGERPRINT, buf.getShort() & 0xFFFF);
        assertEquals(4, buf.getShort() & 0xFFFF);
        assertEquals(expectedFp, buf.getInt());

        // Round-19: paired symmetric secret produces a distinct non-public VP01 token from public PK_host
        byte[] pairedSecret = new byte[32];
        for (int i = 0; i < 32; i++) {
            pairedSecret[i] = (byte) (0x5C ^ i);
        }
        long pairedTok = VibePhysicalNicStunProber.deriveVp01PunchToken(pairedSecret, 5_900_000L);
        assertNotEquals(0L, pairedTok);
        assertNotEquals(tok1, pairedTok);
        VibePhysicalNicStunProber.registerPairedPunchSecret(
                "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
                pairedSecret);
    }
}

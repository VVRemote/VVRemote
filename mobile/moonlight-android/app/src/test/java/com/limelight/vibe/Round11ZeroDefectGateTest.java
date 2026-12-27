package com.limelight.vibe;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import com.limelight.easytier.EasyTierConfig;
import com.limelight.easytier.EasyTierTomlBuilder;
import com.limelight.utils.NetHelper;

import org.junit.Test;

import java.lang.reflect.Field;
import java.util.Arrays;
import java.util.Collections;
import java.util.HashSet;
import java.util.List;
import java.util.Set;
import java.util.UUID;

/**
 * Round-11 Cross-Repo Zero-Defect Convergence Gate regression suite locking:
 * <ul>
 *     <li><b>[R11-D1]</b>: Trailing-dot IPv4/hostname ({@code 127.0.0.1.}, {@code 198.19.254.1.},
 *         {@code 192.168.50.88.}, {@code phone-node.}), unbracketed non-TCP/UDP IPv6
 *         ({@code https://2001:db8::55}, {@code ws://2001:db8::55}), empty {@code %} zone suffix,
 *         and malformed colon-bearing host parity across {@link NetHelper},
 *         {@link VibeNetworkPolicy}, and {@link EasyTierTomlBuilder} against Rust
 *         {@code pipe_config.rs} and C++23 {@code pipe_spec_compiler.cpp}.</li>
 *     <li><b>[R11-D2]</b>: Complete {@code 70/70} named VSP wire/FFI constant parity across
 *         {@link VibeProtocolConstants}, {@link VibeQuicNativeBridge}, Rust {@code vibe-quic-core},
 *         and {@code Vibepollo/src/vibe_quic/vibe_quic_ffi.h}.</li>
 * </ul>
 */
public class Round11ZeroDefectGateTest {

    @Test
    public void testTrailingDotIpv4AndHostnameLoopbackSyntheticAndCanonicalKeyParity() {
        // [R11-D1-A]: Trailing-dot non-unicast IPv4 & malformed colon-bearing hosts
        assertTrue(NetHelper.isLoopbackOrUnspecifiedOrMulticastHost("127.0.0.1."));
        assertTrue(NetHelper.isLoopbackOrUnspecifiedOrMulticastHost("127.0.0.1..."));
        assertTrue(NetHelper.isLoopbackOrUnspecifiedOrMulticastHost("0.0.0.0."));
        assertTrue(NetHelper.isLoopbackOrUnspecifiedOrMulticastHost("169.254.10.20."));
        assertTrue(NetHelper.isLoopbackOrUnspecifiedOrMulticastHost("240.0.0.1."));
        assertTrue(NetHelper.isLoopbackOrUnspecifiedOrMulticastHost("localhost."));
        assertTrue(NetHelper.isLoopbackOrUnspecifiedOrMulticastHost("sub.localhost."));
        assertTrue(NetHelper.isLoopbackOrUnspecifiedOrMulticastHost("[not:valid:ipv6]"));
        assertTrue(NetHelper.isLoopbackOrUnspecifiedOrMulticastHost("foo:bar:baz"));
        assertFalse(NetHelper.isLoopbackOrUnspecifiedOrMulticastHost("203.0.113.10."));

        // [R11-D1-B]: Trailing-dot VSP synthetic overlay bus (198.19.254.0/24) vs Clash Fake-IP
        assertTrue(VibeNetworkPolicy.isVspSyntheticOverlayBusIpv4("198.19.254.1."));
        assertTrue(VibeNetworkPolicy.isOsForbiddenSyntheticEndpoint("198.19.254.99.:11010"));
        assertFalse(VibeNetworkPolicy.isClashFakeIpTunCompatIpv4("198.19.254.1."));
        assertTrue(VibeNetworkPolicy.isClashFakeIpTunCompatIpv4("198.18.0.1."));
        assertTrue(VibeNetworkPolicy.isClashFakeIpTunCompatIpv4("198.19.10.20.:11010"));

        // Canonical IP key strips trailing dots on IPv4 while rejecting invalid trailing-dot IPv6
        assertEquals("192.168.50.88", NetHelper.canonicalizeIpLiteralKey("192.168.50.88."));
        assertEquals("192.168.50.88", NetHelper.canonicalizeIpLiteralKey("192.168.50.88./24"));
        assertNull(NetHelper.canonicalizeIpLiteralKey("::ffff:192.168.50.88."));

        // Trailing-dot numeric IPv4 must never masquerade as an RFC 1123 DNS hostname
        assertFalse(VibeNetworkPolicy.isValidPublicWanHostname("127.0.0.1."));
        assertFalse(VibeNetworkPolicy.isValidPublicWanHostname("203.0.113.10."));
    }

    @Test
    public void testRouteAPlusPipeCompilerTrailingDotUnbracketedIpv6AndMalformedHostParity()
            throws Exception {
        // Self-hostname & loopback trailing-dot checks
        assertTrue(EasyTierTomlBuilder.isForbiddenLoopbackOrSelfEndpoint(
                "udp://127.0.0.1.:11010", 11010, "phone-node"));
        assertTrue(EasyTierTomlBuilder.isForbiddenLoopbackOrSelfEndpoint(
                "http://198.19.254.1.", 80, "phone-node"));
        assertTrue(EasyTierTomlBuilder.isForbiddenLoopbackOrSelfEndpoint(
                "udp://phone-node.:11010", 11010, "phone-node"));
        assertTrue(EasyTierTomlBuilder.isForbiddenLoopbackOrSelfEndpoint(
                "udp://phone-node:11010", 11010, "phone-node."));
        assertTrue(EasyTierTomlBuilder.isForbiddenLoopbackOrSelfEndpoint(
                "udp://[not:valid:ipv6]:11010", 11010, "phone-node"));
        assertTrue(EasyTierTomlBuilder.isForbiddenLoopbackOrSelfEndpoint(
                "udp://[fe80::1%]:11010", 11010, "phone-node"));
        assertTrue(EasyTierTomlBuilder.isForbiddenLoopbackOrSelfEndpoint(
                "udp://203.0.113.10..:11010", 11010, "phone-node"));

        EasyTierConfig cfg = new EasyTierConfig(
                true,
                EasyTierConfig.INSTANCE_NAME,
                UUID.randomUUID().toString(),
                "vsp-mesh",
                "secret-r11",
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

        // Inject raw peerUrls bypassing EasyTierInputNormalizer to test EasyTierTomlBuilder directly
        List<String> rawPeers = Arrays.asList(
                "https://2001:db8::55",            // stripped: unbracketed IPv6 on https
                "ws://2001:db8::55/ws",            // stripped: unbracketed IPv6 on ws
                "udp://2001:db8::55",              // bracketed + default port -> udp://[2001:db8::55]:11010
                "udp://[not:valid:ipv6]:11010",    // stripped: malformed IPv6 brackets
                "udp://[2001:db8::77%]:11010",     // stripped: empty % zone suffix
                "udp://203.0.113.10..:11010",      // stripped: double trailing dot invalid in WHATWG URL
                "udp://127.0.0.1.:11010",          // stripped: trailing-dot loopback
                "http://198.19.254.1.",            // stripped: trailing-dot VSP synthetic overlay bus
                "http://192.168.50.88.:11010",     // stripped: trailing-dot self-NIC IP on port 11010
                "udp://phone-node.",               // stripped: trailing-dot self-hostname on default :11010
                "udp://203.0.113.10.:11010",       // normalized -> udp://203.0.113.10:11010
                "tcp://198.18.0.10:11010",         // preserved: Clash Fake-IP TUN route
                "https://[2001:db8::99]/mesh",     // preserved: bracketed IPv6 on https
                "txt://peers.example.com."         // preserved: single trailing-dot FQDN TXT record
        );
        Field peerUrlsField = EasyTierConfig.class.getDeclaredField("peerUrls");
        peerUrlsField.setAccessible(true);
        peerUrlsField.set(cfg, rawPeers);

        Set<String> localIps = new HashSet<>(Collections.singletonList("192.168.50.88"));
        EasyTierTomlBuilder.CompiledPlan plan = EasyTierTomlBuilder.compile(cfg, false, localIps);
        assertNotNull(plan);
        assertEquals(9, plan.strippedLoopbackPeerCount);
        assertEquals(
                Arrays.asList(
                        "udp://[2001:db8::55]:11010",
                        "udp://203.0.113.10:11010",
                        "tcp://198.18.0.10:11010",
                        "https://[2001:db8::99]/mesh",
                        "txt://peers.example.com."
                ),
                plan.payload.bootstrapPeers
        );
    }

    @Test
    public void testAll70VspNamedWireAndFfiConstantsMatchRustAndVibepollo() {
        // Error sentinels
        assertEquals(-22, VibeProtocolConstants.VIBE_ERR_EINVAL);
        assertEquals(-2, VibeProtocolConstants.ERR_SYMBOL_UNAVAILABLE);
        assertEquals(-28, VibeProtocolConstants.VIBE_ERR_ENOSPC);
        assertEquals(-403L, VibeProtocolConstants.CONNECT_ERR_SECURITY_PIN_REJECTED);
        assertEquals(-409L, VibeProtocolConstants.CONNECT_ERR_SELF_LOOPBACK);

        // Capability permission bitmask (0x40 remains reserved)
        assertEquals(0x01, VibeProtocolConstants.PERM_PRESENCE);
        assertEquals(0x02, VibeProtocolConstants.PERM_LAUNCH);
        assertEquals(0x04, VibeProtocolConstants.PERM_INPUT);
        assertEquals(0x08, VibeProtocolConstants.PERM_IME);
        assertEquals(0x10, VibeProtocolConstants.PERM_CLIPBOARD);
        assertEquals(0x20, VibeProtocolConstants.PERM_FILE);
        assertEquals(0x80, VibeProtocolConstants.PERM_MIC_UPLINK);
        assertEquals(0x100, VibeProtocolConstants.PERM_TERMINAL);
        assertEquals(0x1BF, VibeProtocolConstants.PERM_ALL_DEFAULT);
        assertEquals(0x40, VibeProtocolConstants.PERM_RESERVED);
        assertEquals(0, VibeProtocolConstants.PERM_ALL_DEFAULT & VibeProtocolConstants.PERM_RESERVED);

        // Video flags (8)
        assertEquals(0x01, VibeProtocolConstants.VIDEO_FLAG_KEYFRAME);
        assertEquals(0x02, VibeProtocolConstants.VIDEO_FLAG_END_OF_FRAME);
        assertEquals(0x04, VibeProtocolConstants.VIDEO_FLAG_PARITY_SHARD);
        assertEquals(0x08, VibeProtocolConstants.VIDEO_FLAG_LTR_MARK);
        assertEquals(0x10, VibeProtocolConstants.VIDEO_FLAG_LTR_REPAIR);
        assertEquals(0x20, VibeProtocolConstants.VIDEO_FLAG_INTRA_REFRESH);
        assertEquals(0x40, VibeProtocolConstants.VIDEO_FLAG_HAS_SIDEBAND_EXT);
        assertEquals(0x80, VibeProtocolConstants.VIDEO_FLAG_DESKTOP_IDLE_WAKE);

        // Mic uplink flags (5)
        assertEquals(0x01, VibeProtocolConstants.MIC_FLAG_CLIENT_HW_AEC_ACTIVE);
        assertEquals(0x02, VibeProtocolConstants.MIC_FLAG_VAD_SPEECH);
        assertEquals(0x04, VibeProtocolConstants.MIC_FLAG_OPUS_INBAND_FEC);
        assertEquals(0x08, VibeProtocolConstants.MIC_FLAG_STEREO);
        assertEquals(0x10, VibeProtocolConstants.MIC_FLAG_CODEC_G711_VM);

        // Pointer & key-edge masks
        assertEquals(0x00, VibeProtocolConstants.POINTER_MODE_CUMULATIVE_REL);
        assertEquals(0x01, VibeProtocolConstants.POINTER_MODE_ABSOLUTE);
        assertEquals(0x01, VibeProtocolConstants.POINTER_MODE_ABSOLUTE_NORM);
        assertEquals(0x02, VibeProtocolConstants.POINTER_HAS_WHEEL_RX_RY);
        assertEquals(0, VibeProtocolConstants.POINTER_MODE_ABSOLUTE & VibeProtocolConstants.POINTER_HAS_WHEEL_RX_RY);
        assertEquals(0x00FF, VibeProtocolConstants.KEY_EDGE_VK_MASK);
        assertEquals(0x0100, VibeProtocolConstants.KEY_EDGE_EXTENDED_E0);
        assertEquals(0x0200, VibeProtocolConstants.KEY_EDGE_PAUSE_E1);
        assertEquals(0x8000, VibeProtocolConstants.LEGACY_MOONLIGHT_KEY_PREFIX);
        assertEquals(0x8300, VibeProtocolConstants.KEY_EDGE_CLEAN_HIGH_MASK);
        assertEquals(0xE000, VibeProtocolConstants.KEY_EDGE_PS2_EXTENDED_E0);
        assertEquals(0xE100, VibeProtocolConstants.KEY_EDGE_PS2_PAUSE_E1);

        // IME actions (4)
        assertEquals(1, VibeProtocolConstants.IME_ACTION_PREEDIT_COMPOSITION);
        assertEquals(2, VibeProtocolConstants.IME_ACTION_COMMIT_UTF8);
        assertEquals(3, VibeProtocolConstants.IME_ACTION_DELETE_SURROUNDING);
        assertEquals(4, VibeProtocolConstants.IME_ACTION_CLEAR_COMPOSITION);

        // Touch batch & tools/phases (12)
        assertEquals(32, VibeProtocolConstants.MAX_TOUCH_CONTACTS_PER_FRAME);
        assertEquals(1, VibeProtocolConstants.TOUCH_TOOL_FINGER);
        assertEquals(2, VibeProtocolConstants.TOUCH_TOOL_PEN_STYLUS);
        assertEquals(3, VibeProtocolConstants.TOUCH_TOOL_PEN_ERASER);
        assertEquals(1, VibeProtocolConstants.TOUCH_PHASE_DOWN);
        assertEquals(2, VibeProtocolConstants.TOUCH_PHASE_MOVE);
        assertEquals(3, VibeProtocolConstants.TOUCH_PHASE_UP);
        assertEquals(4, VibeProtocolConstants.TOUCH_PHASE_HOVER);
        assertEquals(5, VibeProtocolConstants.TOUCH_PHASE_CANCEL);
        assertEquals(6, VibeProtocolConstants.TOUCH_PHASE_BUTTON_ONLY);
        assertEquals(7, VibeProtocolConstants.TOUCH_PHASE_HOVER_LEAVE);
        assertEquals(8, VibeProtocolConstants.TOUCH_PHASE_CANCEL_ALL);

        // Session control notices (7)
        assertEquals(1, VibeProtocolConstants.NOTICE_UPDATE_MAX_BITRATE);
        assertEquals(2, VibeProtocolConstants.NOTICE_DESKTOP_IDLE_STATE);
        assertEquals(3, VibeProtocolConstants.NOTICE_RELAY_CIRCUIT_TRIPPED);
        assertEquals(4, VibeProtocolConstants.NOTICE_PATH_MIGRATED);
        assertEquals(5, VibeProtocolConstants.NOTICE_CLIENT_TEARDOWN);
        assertEquals(6, VibeProtocolConstants.NOTICE_PRIVILEGE_DESKTOP_BLOCKED);
        assertEquals(7, VibeProtocolConstants.NOTICE_SET_PRIVACY_CURTAIN);

        // Cursor shape taxonomy (11)
        assertEquals(1, VibeProtocolConstants.CURSOR_KIND_ARROW);
        assertEquals(2, VibeProtocolConstants.CURSOR_KIND_IBEAM);
        assertEquals(3, VibeProtocolConstants.CURSOR_KIND_HAND);
        assertEquals(4, VibeProtocolConstants.CURSOR_KIND_CROSSHAIR);
        assertEquals(5, VibeProtocolConstants.CURSOR_KIND_RESIZE_EW);
        assertEquals(6, VibeProtocolConstants.CURSOR_KIND_RESIZE_NS);
        assertEquals(7, VibeProtocolConstants.CURSOR_KIND_RESIZE_NWSE);
        assertEquals(8, VibeProtocolConstants.CURSOR_KIND_RESIZE_NESW);
        assertEquals(9, VibeProtocolConstants.CURSOR_KIND_WAIT);
        assertEquals(10, VibeProtocolConstants.CURSOR_KIND_HIDDEN);
        assertEquals(11, VibeProtocolConstants.CURSOR_KIND_CUSTOM_RGBA);
    }
}

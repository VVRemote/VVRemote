package com.limelight.vibe;

import com.limelight.nvstream.StreamPortProfile;
import com.limelight.utils.WindowsVkConstants;

/**
 * Single Source of Truth (SSOT) VSP/1 v1.2 wire protocol, transport, STUN Happy-Eyeballs racing,
 * capability permissions, IME actions, control notices, and path-handover constants synchronized
 * verbatim across {@code com.limelight.vibe.*}, {@code com.limelight.easytier.*}, Rust
 * {@code easytier-android-jni} / {@code vibe-quic-core}, and C++23 {@code Vibepollo}
 * ({@code Vibepollo/src/vibe_quic/vibe_quic_ffi.h}).
 *
 * <h3>Transport, Direct-First Racing &amp; Path-Handover Wire Invariants</h3>
 * <ul>
 *     <li><b>Single-UDP-Port QUIC + STUN Demux ({@value #DEFAULT_VSP_QUIC_UDP_PORT})</b>:
 *         Control, dual-track video ({@code VVF1} uni-streams + {@code DGRAM_VIDEO_SHARD}),
 *         full-duplex audio/mic, cumulative input, {@code vsp.touch.v1}, {@code vsp.cursor.v1},
 *         IME UTF-8, E2E timing probes, and 20-byte RFC 5389 STUN Direct-First Happy-Eyeballs
 *         probes share UDP {@code 47999 + portDelta}.</li>
 *     <li><b>Zero-Relay-By-Default Happy-Eyeballs ({@value #HAPPY_EYEBALLS_STAGGER_MS} ms)</b>:
 *         {@link VibeDirectRaceCoordinator} races strictly direct candidates (Tier 0 cached direct
 *         {@code 0 ms}, Tier 1 LAN/IPv6 {@code 0..25 ms}, Tier 2 WAN NAT-PMP/PCP/UPnP {@code 25..50 ms})
 *         on the physical {@code NET_CAPABILITY_NOT_VPN} NIC; relay ({@code cost >= 2}) never runs
 *         at {@code t = 0 ms} and remains blocked unless 100% of direct + EasyTier P2P ({@code cost == 1})
 *         paths fail and single-session relay is explicitly authorized.</li>
 *     <li><b>Signed-64-Bit Cellular/Metered Hint ({@link #NETWORK_HINT_CELLULAR_OR_METERED})</b>:
 *         Bit 63 ({@code 1L << 63 == Long.MIN_VALUE < 0L} in Java) encodes cellular or metered
 *         links inside the 64-bit OS {@code networkHandle}. Validity checks on {@code networkHandle}
 *         must test {@code != 0L} (never {@code > 0L}) so negative hinted handles are never skipped.</li>
 *     <li><b>RFC 9000 &sect;8.1 Weak-Network Migration Probe ({@value #WEAK_NET_MIGRATION_PROBE_BYTES} B)</b>:
 *         On cellular/metered or {@code <= 6 Mbps} links, {@code vibe-quic-core} emits a {@code 376 B}
 *         {@code DGRAM_PATH_MIGRATION_PROBE (0x09)} payload ({@code 403..408 B} 1-RTT QUIC UDP
 *         packet on the wire, {@code 3 * 403 = 1,209 B >= 1,200 B}), funding {@code quinn}'s
 *         {@code 1,200 B} PMTU-padded {@code PATH_RESPONSE} under the {@code 3x} anti-amplification
 *         limit on the very first probe packet.</li>
 * </ul>
 */
public final class VibeProtocolConstants {

    private VibeProtocolConstants() {
    }

    // ---- Transport, Single-Port QUIC, Direct-First STUN & Path-Handover Defaults ----
    public static final int DEFAULT_VSP_QUIC_UDP_PORT = StreamPortProfile.DEFAULT_VSP_QUIC_UDP_PORT;
    public static final long DEFAULT_HANDOVER_DEBOUNCE_MS = 80L;
    public static final long HAPPY_EYEBALLS_STAGGER_MS = 25L;
    public static final int MIN_STUN_PROBE_TIMEOUT_MS = 25;
    public static final int MAX_STUN_PROBE_TIMEOUT_MS = 5_000;
    public static final int DIRECT_RACE_DEFAULT_PROBE_TIMEOUT_MS = 220;
    public static final int DEFAULT_RELAY_MAX_BITRATE_KBPS = 12_000;
    public static final int WEAK_NET_MIGRATION_PROBE_BYTES = 376;
    public static final int MIN_QUIC_1RTT_PROBE_OVERHEAD_BYTES = 27;
    public static final int STUN_VSP_ZERO_AMP_REQUEST_BYTES = 76;
    public static final long VP01_TOKEN_WINDOW_SECS = 300L;
    public static final int STANDALONE_TIMING_PROBE_BYTES = 32;
    public static final int MAX_UNCONFIRMED_EPOCH_ADVANCE = 32;

    /**
     * Clamps a single-port STUN Happy-Eyeballs probe timeout into
     * {@code [MIN_STUN_PROBE_TIMEOUT_MS, MAX_STUN_PROBE_TIMEOUT_MS]} ({@code [25, 5000] ms}),
     * matching Rust {@code VspTraversalPolicy::clamp_stun_probe_timeout_ms} ({@code net_traversal_policy.rs}).
     */
    public static int clampStunProbeTimeoutMs(int timeoutMs) {
        return Math.min(MAX_STUN_PROBE_TIMEOUT_MS, Math.max(MIN_STUN_PROBE_TIMEOUT_MS, timeoutMs));
    }

    // ---- RFC 5389 STUN Binding Probe & TLV Wire Constants (Single-Port 47999 Demux) ----
    public static final int STUN_HEADER_BYTES = 20;
    public static final int STUN_TRANSACTION_ID_BYTES = 12;
    public static final int STUN_MAX_RESPONSE_BYTES = 256;
    public static final int STUN_BINDING_REQUEST = 0x0001;
    public static final int STUN_BINDING_SUCCESS_RESPONSE = 0x0101;
    public static final int STUN_MAGIC_COOKIE = 0x2112A442;
    public static final int STUN_MAGIC_COOKIE_HI16 = 0x2112;
    public static final int STUN_ATTR_MAPPED_ADDRESS = 0x0001;
    public static final int STUN_ATTR_XOR_MAPPED_ADDRESS = 0x0020;
    public static final int STUN_ATTR_SOFTWARE = 0x8022;
    public static final int STUN_ATTR_FINGERPRINT = 0x8028;
    public static final int STUN_ATTR_VSP_PRFLX = 0x8056;
    public static final int STUN_FINGERPRINT_XOR = 0x5354554E;
    public static final int STUN_FAMILY_IPV4 = 0x01;
    public static final int STUN_FAMILY_IPV6 = 0x02;

    // ---- Route Cost Classification (Zero-Relay Gate) ----
    public static final int ROUTE_COST_DIRECT_OR_LAN = 0;
    public static final int ROUTE_COST_EASYTIER_P2P = 1;
    public static final int ROUTE_COST_RELAY_MIN = 2;

    // ---- VSP/1 Audio Output Routing Modes (`vsp.audio-output.v1` & `0x25`/`0x26`) ----
    public static final int AUDIO_OUTPUT_CONTROLLER = 0;
    public static final int AUDIO_OUTPUT_HOST = 1;
    public static final int AUDIO_OUTPUT_BOTH = 2;

    /**
     * Stateless 128-bit IPv6 ULA prefix {@code fd56:5350:0100::/48} ("VSP\x01\x00") used inside
     * {@code vibe-quic-core} as an O(1) pure bijection {@code (peer_id, epoch) <-> SocketAddr} over
     * the EasyTier zero-TUN capability pipe; strictly blocked on physical OS sockets.
     */
    public static final int VSP_SYNTHETIC_ULA_SEG0 = 0xfd56;
    public static final int VSP_SYNTHETIC_ULA_SEG1 = 0x5350;
    public static final int VSP_SYNTHETIC_ULA_SEG2 = 0x0100;

    /**
     * Internal zero-syscall overlay bus subnet {@code 198.19.254.0/24} blocked on physical OS
     * sockets, carved out from the broader {@code 198.18.0.0/15} benchmark block so Clash/Mihomo
     * Fake-IP TUN routes ({@code 198.18.0.0/15} excluding {@code 198.19.254.0/24}) remain routable.
     */
    public static final long VSP_SYNTHETIC_OVERLAY_BUS_IPV4_PREFIX = 0xC613_FE00L; // 198.19.254.0
    public static final long VSP_SYNTHETIC_OVERLAY_BUS_IPV4_MASK = 0xFFFF_FF00L;   // /24
    public static final long CLASH_FAKE_IP_TUN_IPV4_PREFIX = 0xC612_0000L;         // 198.18.0.0
    public static final long CLASH_FAKE_IP_TUN_IPV4_MASK = 0xFFFE_0000L;           // /15

    // ---- Session, Handover & FFI Error Sentinels ----
    public static final int ERR_SYMBOL_UNAVAILABLE = -2;
    public static final int VIBE_ERR_EINVAL = -22;
    public static final int VIBE_ERR_ENOSPC = -28;
    public static final int ERR_HOST_DISCONNECTED = -410;
    public static final int ERR_HOST_UPDATING = -411;
    public static final int ERR_PRIVACY_UNAVAILABLE = -412;
    public static final int ERR_APP_UNAVAILABLE = -413;
    public static final int ERR_DISPLAY_UNAVAILABLE = -414;
    public static boolean hostActionUnavailable(long status) {
        return status == ERR_PRIVACY_UNAVAILABLE || status == ERR_APP_UNAVAILABLE
                || status == ERR_DISPLAY_UNAVAILABLE;
    }

    /**
     * Fail-closed mTLS Ed25519 pin/certificate rejection sentinel ({@code -403L}).
     * When returned by {@code nativeConnectAndLaunchWithCatalog}, the client MUST abort the session and tear
     * down {@code Game} rather than silently downgrading to legacy {@code NvConnection}.
     */
    public static final long CONNECT_ERR_SECURITY_PIN_REJECTED = -403L;

    /**
     * Multi-layer self-loopback anti-avalanche sentinel ({@code -409L}).
     * Returned when {@code serverEd25519PubkeyHex == clientEd25519PubkeyHex} or when the native
     * engine detects a local self-loopback target; MUST fail closed immediately (no
     * {@code NvConnection} fallback and no retry loop) to prevent mirror-in-mirror encoding storms.
     */
    public static final long CONNECT_ERR_SELF_LOOPBACK = -409L;

    // ---- Capability Permission Bitmask (protocol.rs / vibe_quic_ffi.h PERM_* parity) ----
    public static final int PERM_PRESENCE = 0x01;
    public static final int PERM_LAUNCH = 0x02;
    public static final int PERM_INPUT = 0x04;
    public static final int PERM_IME = 0x08;
    public static final int PERM_CLIPBOARD = 0x10;
    public static final int PERM_FILE = 0x20;
    public static final int PERM_RESERVED = 0x40;
    public static final int PERM_MIC_UPLINK = 0x80;
    public static final int PERM_TERMINAL = 0x100;
    /** Default paired-client permission mask ({@code 0x40} remains reserved). */
    public static final int PERM_ALL_DEFAULT =
            PERM_PRESENCE | PERM_LAUNCH | PERM_INPUT | PERM_IME
                    | PERM_CLIPBOARD | PERM_FILE | PERM_MIC_UPLINK | PERM_TERMINAL;

    /**
     * Bit 63 cellular / metered network hint ORed into the 64-bit OS {@code networkHandle}
     * ({@code Long.MIN_VALUE} as a signed Java {@code long}; must NEVER be filtered with {@code > 0L}).
     */
    public static final long NETWORK_HINT_CELLULAR_OR_METERED = 1L << 63;
    public static final long NETWORK_RAW_HANDLE_MASK = ~NETWORK_HINT_CELLULAR_OR_METERED;

    public static final int MIN_ENROLLMENT_TOKEN_LENGTH = 16;

    /**
     * Maximum unsigned 16-bit wire value ({@code 65535 µs}) for {@code avg_decode_time_us} in
     * {@code DGRAM_TRANSPORT_FEEDBACK (0x04)} / E2E diagnostics so {@code > 65.5 ms} software
     * decode or Surface stalls saturate to {@code 65535} instead of wrapping low 16 bits.
     */
    public static final int MAX_U16_DECODE_TIME_US = 65_535;

    public static int clampU16DecodeTimeUs(long decodeTimeUs) {
        return (int) Math.min(MAX_U16_DECODE_TIME_US, Math.max(0L, decodeTimeUs));
    }

    // ---- Control Notices (protocol.rs / vibe_quic_ffi.h NOTICE_* parity), Input Stream & Datagram Tags ----
    public static final int NOTICE_UPDATE_MAX_BITRATE = 1;
    public static final int NOTICE_DESKTOP_IDLE_STATE = 2;
    public static final int NOTICE_RELAY_CIRCUIT_TRIPPED = 3;
    public static final int NOTICE_PATH_MIGRATED = 4;
    public static final int NOTICE_CLIENT_TEARDOWN = 5;
    public static final int NOTICE_PRIVILEGE_DESKTOP_BLOCKED = 6;
    /** Live control notice ID toggling Windows {@code WDA_EXCLUDEFROMCAPTURE} host privacy curtain. */
    public static final int NOTICE_SET_PRIVACY_CURTAIN = 7;
    public static final int NOTICE_HOST_MIC_STOPPED = 10;
    public static final int NOTICE_HOST_GAMEPAD_CAPABILITIES = 11;
    public static final int NOTICE_HOST_PRIVACY_STATE = 9;
    public static final long HOST_PRIVACY_LOCKED = 1L << 48;
    public static final long HOST_PRIVACY_UNSUPPORTED = 1L << 49;
    public static final long HOST_CURTAIN_REPORTED = 1L << 50;
    public static final long HOST_CURTAIN_VISIBLE = 1L << 51;
    public static final long HOST_CURTAIN_REQUESTED = 1L << 52;
    public static final long HOST_DISPLAY_WAIT = 1L << 53;
    public static final long HOST_DISPLAY_MISMATCH = 1L << 54;

    public static final int DGRAM_TIMING_PROBE = 0x08;
    public static final int DGRAM_PATH_MIGRATION_PROBE = 0x09;
    public static final int DGRAM_GAMEPAD_MOTION = 0x0B;
    public static final int DGRAM_GAMEPAD_RUMBLE = 0x0C;
    public static final int FRAME_INPUT_KEY_SYNC = 0x1A;

    // ---- vsp.ime.v1 Action Taxonomy (channels.rs / vibe_quic_ffi.h IME_ACTION_* parity) ----
    public static final int IME_ACTION_PREEDIT_COMPOSITION = 1;
    public static final int IME_ACTION_COMMIT_UTF8 = 2;
    public static final int IME_ACTION_DELETE_SURROUNDING = 3;
    public static final int IME_ACTION_CLEAR_COMPOSITION = 4;

    // ---- 3-Tier Dynamic Session Reconfigure Constants ----
    public static final int RECONFIGURE_REASON_ROTATION_RESIZE = 1;
    public static final int RECONFIGURE_REASON_REFRESH_RATE_SWITCH = 2;
    public static final int RECONFIGURE_REASON_USER_BITRATE = 3;
    public static final int RECONFIGURE_REASON_HDR_TOGGLE = 4;
    public static final int RECONFIGURE_REASON_CHROMA_CODING_MODE = 5;

    public static final int RECONFIG_TIER_PARAM_ONLY_PFRAME = 1;
    public static final int RECONFIG_TIER_ADAPTIVE_CSD_IDR = 2;
    public static final int RECONFIG_TIER_SURFACE_CODEC_REINIT = 3;

    // ---- Pointer & Extended Key Wire Flags (dgram_input.rs / vsp_host_input_mapping.h) ----
    public static final int POINTER_MODE_CUMULATIVE_REL = 0x00;
    public static final int POINTER_MODE_ABSOLUTE = 0x01;
    public static final int POINTER_MODE_ABSOLUTE_NORM = POINTER_MODE_ABSOLUTE;
    public static final int POINTER_HAS_WHEEL_RX_RY = 0x02;
    public static final int KEY_EDGE_VK_MASK = WindowsVkConstants.KEY_EDGE_VK_MASK;
    public static final int KEY_EDGE_EXTENDED_E0 = WindowsVkConstants.KEY_EDGE_EXTENDED_E0;
    public static final int KEY_EDGE_PAUSE_E1 = WindowsVkConstants.KEY_EDGE_PAUSE_E1;
    public static final int LEGACY_MOONLIGHT_KEY_PREFIX = WindowsVkConstants.LEGACY_MOONLIGHT_KEY_PREFIX;
    public static final int KEY_EDGE_CLEAN_HIGH_MASK = WindowsVkConstants.KEY_EDGE_CLEAN_HIGH_MASK;
    public static final int KEY_EDGE_PS2_EXTENDED_E0 = WindowsVkConstants.KEY_EDGE_PS2_EXTENDED_E0;
    public static final int KEY_EDGE_PS2_PAUSE_E1 = WindowsVkConstants.KEY_EDGE_PS2_PAUSE_E1;
    public static final int VK_PAUSE = WindowsVkConstants.VK_PAUSE;
    public static final int VK_RSHIFT = WindowsVkConstants.VK_RSHIFT;

    // ---- Video Frame Wire Flags (VVF1 / DGRAM_VIDEO_SHARD — protocol.rs / vibe_quic_ffi.h) ----
    public static final int VIDEO_FLAG_KEYFRAME = 0x01;
    public static final int VIDEO_FLAG_END_OF_FRAME = 0x02;
    public static final int VIDEO_FLAG_PARITY_SHARD = 0x04;
    public static final int VIDEO_FLAG_LTR_MARK = 0x08;
    public static final int VIDEO_FLAG_LTR_REPAIR = 0x10;
    public static final int VIDEO_FLAG_INTRA_REFRESH = 0x20;
    public static final int VIDEO_FLAG_HAS_SIDEBAND_EXT = 0x40;
    public static final int VIDEO_FLAG_DESKTOP_IDLE_WAKE = 0x80;

    // ---- Duplex Microphone Uplink Wire Flags (DGRAM_AUDIO_UPLINK_MIC = 0x05) ----
    public static final int MIC_FLAG_CLIENT_HW_AEC_ACTIVE = 0x01;
    public static final int MIC_FLAG_VAD_SPEECH = 0x02;
    public static final int MIC_FLAG_OPUS_INBAND_FEC = 0x04;
    public static final int MIC_FLAG_STEREO = 0x08;
    /**
     * Explicit wire codec discriminator flag marking the 164-byte {@code "VM"} 16 kHz G.711
     * mu-law speech envelope (eliminating the 0.734% Opus TOC {@code 0x56 0x4D} magic collision).
     */
    public static final int MIC_FLAG_CODEC_G711_VM = 0x10;
    public static final byte MIC_VM_MAGIC_0 = (byte) 0x56; // 'V'
    public static final byte MIC_VM_MAGIC_1 = (byte) 0x4D; // 'M'

    // ---- vsp.touch.v1 8-Byte-Aligned Batch Layout (16 B Header + 48 B * N Contacts) ----
    public static final int TOUCH_BATCH_HEADER_BYTES = 16;
    public static final int TOUCH_CONTACT_BYTES = 48;
    public static final int MAX_TOUCH_CONTACTS_PER_FRAME = 32;

    public static final int TOUCH_TOOL_FINGER = 1;
    public static final int TOUCH_TOOL_PEN_STYLUS = 2;
    public static final int TOUCH_TOOL_PEN_ERASER = 3;

    public static final int TOUCH_PHASE_DOWN = 1;
    public static final int TOUCH_PHASE_MOVE = 2;
    public static final int TOUCH_PHASE_UP = 3;
    public static final int TOUCH_PHASE_HOVER = 4;
    public static final int TOUCH_PHASE_CANCEL = 5;
    public static final int TOUCH_PHASE_BUTTON_ONLY = 6;
    public static final int TOUCH_PHASE_HOVER_LEAVE = 7;
    public static final int TOUCH_PHASE_CANCEL_ALL = 8;

    // ---- vsp.cursor.v1 Cross-Repo SSOT Cursor Shape Identifiers (1..11) ----
    public static final int CURSOR_KIND_ARROW = 1;
    public static final int CURSOR_KIND_IBEAM = 2;
    public static final int CURSOR_KIND_HAND = 3;
    public static final int CURSOR_KIND_CROSSHAIR = 4;
    public static final int CURSOR_KIND_RESIZE_EW = 5;
    public static final int CURSOR_KIND_RESIZE_NS = 6;
    public static final int CURSOR_KIND_RESIZE_NWSE = 7;
    public static final int CURSOR_KIND_RESIZE_NESW = 8;
    public static final int CURSOR_KIND_WAIT = 9;
    public static final int CURSOR_KIND_HIDDEN = 10;
    public static final int CURSOR_KIND_CUSTOM_RGBA = 11;
}

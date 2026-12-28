//! Binary datagram wire codec for `DGRAM_INPUT_SNAPSHOT (0x03)`, `EXTENDEDKEY` / `PAUSE_E1` flags,
//! `CONTROLLER_ID_KEYBOARD_MOUSE (0xFF)`, `pointer_mode_and_mods` (byte 47), and 3-slot `RollingKeyEdgeRing`.

use bytes::{Buf, BufMut, Bytes, BytesMut};

use crate::protocol::DGRAM_INPUT_SNAPSHOT;

/// Dedicated `InputSnapshotPacket::controller_id` tag identifying a Keyboard/Mouse/Wheel snapshot
/// (as opposed to `0..=15` XInput/Gamepad controller slots), preventing gamepad `button_flags`
/// from triggering false mouse left/right/middle clicks!
pub const CONTROLLER_ID_KEYBOARD_MOUSE: u8 = 0xFF;

/// Canonical Win32 Virtual-Key code for `Pause / Break` (`VK_PAUSE = 0x13`).
pub const VK_PAUSE: u16 = 0x0013;
/// Canonical Win32 Virtual-Key code for Right Shift (`VK_RSHIFT = 0xA1`, PS/2 Set-1 `0x36`, NEVER `0xE0`-extended).
pub const VK_RSHIFT: u16 = 0x00A1;
/// Low 8-bit Windows Virtual-Key mask inside `InputEdgeEvent::vk_code`.
pub const KEY_EDGE_VK_MASK: u16 = 0x00FF;
/// Extended PS/2 `0xE0` scancode prefix flag (`KEYEVENTF_EXTENDEDKEY`: arrows, nav cluster, RAlt/RCtrl, Win, Numpad Enter/Divide).
pub const KEY_EDGE_EXTENDED_E0: u16 = 0x0100;
/// `0xE1 0x1D 0x45` Pause/Break scancode sequence flag (`0x0213` or bare `0x0200` normalized to `0x0213`).
pub const KEY_EDGE_PAUSE_E1: u16 = 0x0200;
/// Optional Moonlight wire `KEY_PREFIX (0x8000)` stripped after preserving `0x0100`/`0x0200` flags.
pub const LEGACY_MOONLIGHT_KEY_PREFIX: u16 = 0x8000;
/// Clean upper-byte bitmask (`0x8300`) matching Android `WindowsVkConstants.hasValid{PauseE1,ExtendedE0}HighBits`
/// (`(high & !0x8300) == 0`), accepting `0x8000` Moonlight prefixes while rejecting `0xFFxx` sign-extended garbage.
pub const KEY_EDGE_CLEAN_HIGH_MASK: u16 =
    LEGACY_MOONLIGHT_KEY_PREFIX | KEY_EDGE_PAUSE_E1 | KEY_EDGE_EXTENDED_E0;
/// Raw PS/2 Set-1 `0xE000` extended scancode high-byte prefix (`vibe_quic_ffi.h::VSP_KEY_EDGE_PS2_EXTENDED_E0`).
pub const KEY_EDGE_PS2_EXTENDED_E0: u16 = 0xE000;
/// Raw PS/2 Set-1 `0xE100` Pause/Break scancode high-byte prefix (`vibe_quic_ffi.h::VSP_KEY_EDGE_PS2_PAUSE_E1`).
pub const KEY_EDGE_PS2_PAUSE_E1: u16 = 0xE100;

/// Default cumulative relative pointer mode (`pointer_mode_and_mods & POINTER_MODE_ABSOLUTE == 0`).
pub const POINTER_MODE_CUMULATIVE_REL: u8 = 0x00;
/// Bit 0 of `InputSnapshotPacket::pointer_mode_and_mods`: `accum_mouse_x/y` carry absolute target coordinates.
pub const POINTER_MODE_ABSOLUTE: u8 = 0x01;
/// Bit 1 of `InputSnapshotPacket::pointer_mode_and_mods`: `rx` carries cumulative `wheel_v_120` and `ry` carries cumulative `wheel_h_120`.
pub const POINTER_HAS_WHEEL_RX_RY: u8 = 0x02;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InputEdgeEvent {
    pub edge_flags: u8,
    pub vk_code: u16,
}

impl InputEdgeEvent {
    pub const fn empty() -> Self {
        Self {
            edge_flags: 0,
            vk_code: 0,
        }
    }

    /// Canonicalizes `InputEdgeEvent::vk_code` in 1:1 parity with Android
    /// `VibeQuicNativeBridge.packEdgeVkCode` and Vibepollo `vsp_host_input_mapping.h`:
    /// - `VK_PAUSE (0x13)` / `KEY_EDGE_PAUSE_E1 (0x0200)` (`0x0013`, `0x0200`, `0x0213`, `0x0113`, `0x0313`)
    ///   canonicalizes to `0x0213` (`VK_PAUSE | KEY_EDGE_PAUSE_E1`), stripping `0x0100` (`0xE0 0x45` is NumLock).
    /// - `VK_RSHIFT (0xA1)` (PS/2 Set-1 1-byte scancode `0x36`) strips `KEY_EDGE_EXTENDED_E0 (0x0100)` (`0x01A1 -> 0x00A1`).
    /// - All other non-zero `base_vk` preserve `KEY_EDGE_EXTENDED_E0 (0x0100)` (`0x01xx`) while masking stray upper bits.
    #[inline]
    pub const fn normalize_vk_code(vk_code: u16) -> u16 {
        let high = vk_code & !KEY_EDGE_VK_MASK;
        let is_vsp_edge_high = (high & !KEY_EDGE_CLEAN_HIGH_MASK) == 0;
        let pause_e1 = (is_vsp_edge_high && (high & KEY_EDGE_PAUSE_E1) != 0) || high == KEY_EDGE_PS2_PAUSE_E1;
        let mut base_vk = vk_code & KEY_EDGE_VK_MASK;
        if pause_e1 && base_vk == 0 {
            base_vk = VK_PAUSE;
        }
        if base_vk == 0 {
            return 0;
        }
        if pause_e1 || base_vk == VK_PAUSE {
            return base_vk | KEY_EDGE_PAUSE_E1;
        }
        if base_vk == VK_RSHIFT {
            return base_vk;
        }
        let ext_e0 = (is_vsp_edge_high && (high & KEY_EDGE_EXTENDED_E0) != 0) || high == KEY_EDGE_PS2_EXTENDED_E0;
        if ext_e0 {
            base_vk | KEY_EDGE_EXTENDED_E0
        } else {
            base_vk
        }
    }

    pub const fn new(is_down: bool, edge_gen_low6: u8, vk_code: u16) -> Self {
        let flags = 0x80 | ((edge_gen_low6 & 0x3F) << 1) | (if is_down { 0x01 } else { 0x00 });
        Self {
            edge_flags: flags,
            vk_code: Self::normalize_vk_code(vk_code),
        }
    }

    pub const fn with_extended(
        is_down: bool,
        edge_gen_low6: u8,
        base_vk: u8,
        extended_e0: bool,
        pause_e1: bool,
    ) -> Self {
        let mut vk = base_vk as u16;
        if extended_e0 {
            vk |= KEY_EDGE_EXTENDED_E0;
        }
        if pause_e1 {
            vk |= KEY_EDGE_PAUSE_E1;
        }
        Self::new(is_down, edge_gen_low6, vk)
    }

    #[inline]
    pub const fn is_valid(&self) -> bool {
        (self.edge_flags & 0x80) != 0 && (Self::normalize_vk_code(self.vk_code) & KEY_EDGE_VK_MASK) != 0
    }

    #[inline]
    pub const fn is_down(&self) -> bool {
        (self.edge_flags & 0x01) != 0
    }

    #[inline]
    pub const fn edge_gen_low6(&self) -> u8 {
        (self.edge_flags >> 1) & 0x3F
    }

    #[inline]
    pub const fn base_vk(&self) -> u8 {
        (Self::normalize_vk_code(self.vk_code) & KEY_EDGE_VK_MASK) as u8
    }

    #[inline]
    pub const fn is_extended_e0(&self) -> bool {
        (Self::normalize_vk_code(self.vk_code) & KEY_EDGE_EXTENDED_E0) != 0
    }

    #[inline]
    pub const fn is_pause_e1(&self) -> bool {
        (Self::normalize_vk_code(self.vk_code) & KEY_EDGE_PAUSE_E1) != 0
    }
}

/// Fixed 48-byte input snapshot. Extended gamepad snapshots append a 16-byte offer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InputSnapshotPacket {
    pub track_id: u8,
    pub controller_id: u8,
    pub edge_count: u8,
    pub input_seq: u32,
    pub client_ts_us: u64,
    pub button_flags: u32,
    pub lt: u8,
    pub rt: u8,
    pub lx: i16,
    pub ly: i16,
    pub rx: i16,
    pub ry: i16,
    pub accum_mouse_x: i32,
    pub accum_mouse_y: i32,
    pub edges: [InputEdgeEvent; 3],
    pub pointer_mode_and_mods: u8,
}

impl InputSnapshotPacket {
    pub const WIRE_LEN: usize = 48;

    #[inline]
    pub const fn pack_pointer_mode_and_mods(
        is_absolute: bool,
        has_wheel_rx_ry: bool,
        modifiers_low6: u8,
    ) -> u8 {
        (if is_absolute {
            POINTER_MODE_ABSOLUTE
        } else {
            0
        }) | (if has_wheel_rx_ry {
            POINTER_HAS_WHEEL_RX_RY
        } else {
            0
        }) | ((modifiers_low6 & 0x3F) << 2)
    }

    #[inline]
    pub const fn is_keyboard_mouse_snapshot(&self) -> bool {
        self.controller_id == CONTROLLER_ID_KEYBOARD_MOUSE
    }

    #[inline]
    pub const fn is_absolute_pointer(&self) -> bool {
        (self.pointer_mode_and_mods & POINTER_MODE_ABSOLUTE) != 0
    }

    #[inline]
    pub const fn has_wheel_rx_ry(&self) -> bool {
        (self.pointer_mode_and_mods & POINTER_HAS_WHEEL_RX_RY) != 0
    }

    #[inline]
    pub const fn modifiers_low6(&self) -> u8 {
        (self.pointer_mode_and_mods >> 2) & 0x3F
    }

    #[inline]
    pub const fn wheel_v_120(&self) -> i16 {
        if self.has_wheel_rx_ry() { self.rx } else { 0 }
    }

    #[inline]
    pub const fn wheel_h_120(&self) -> i16 {
        if self.has_wheel_rx_ry() { self.ry } else { 0 }
    }

    pub fn encode(&self) -> Bytes {
        self.encode_buffer(0).freeze()
    }

    pub(crate) fn encode_buffer(&self, tail_capacity: usize) -> BytesMut {
        let mut buf = BytesMut::with_capacity(Self::WIRE_LEN + tail_capacity);
        buf.put_u8(DGRAM_INPUT_SNAPSHOT);
        buf.put_u8(self.track_id);
        buf.put_u8(self.controller_id);
        buf.put_u8(self.edge_count.min(3));
        buf.put_u32_le(self.input_seq);
        buf.put_u64_le(self.client_ts_us);
        buf.put_u32_le(self.button_flags);
        buf.put_u8(self.lt);
        buf.put_u8(self.rt);
        buf.put_i16_le(self.lx);
        buf.put_i16_le(self.ly);
        buf.put_i16_le(self.rx);
        buf.put_i16_le(self.ry);
        buf.put_i32_le(self.accum_mouse_x);
        buf.put_i32_le(self.accum_mouse_y);
        for e in &self.edges {
            buf.put_u8(e.edge_flags);
            buf.put_u16_le(InputEdgeEvent::normalize_vk_code(e.vk_code));
        }
        buf.put_u8(self.pointer_mode_and_mods);
        debug_assert_eq!(buf.len(), Self::WIRE_LEN);
        buf
    }

    pub fn decode(mut raw: Bytes) -> Option<Self> {
        if raw.len() < Self::WIRE_LEN || raw[0] != DGRAM_INPUT_SNAPSHOT {
            return None;
        }
        let _tag = raw.get_u8();
        let track_id = raw.get_u8();
        let controller_id = raw.get_u8();
        let edge_count = raw.get_u8().min(3);
        let input_seq = raw.get_u32_le();
        let client_ts_us = raw.get_u64_le();
        let button_flags = raw.get_u32_le();
        let lt = raw.get_u8();
        let rt = raw.get_u8();
        let lx = raw.get_i16_le();
        let ly = raw.get_i16_le();
        let rx = raw.get_i16_le();
        let ry = raw.get_i16_le();
        let accum_mouse_x = raw.get_i32_le();
        let accum_mouse_y = raw.get_i32_le();
        let mut edges = [InputEdgeEvent::empty(); 3];
        for slot in &mut edges {
            slot.edge_flags = raw.get_u8();
            slot.vk_code = InputEdgeEvent::normalize_vk_code(raw.get_u16_le());
        }
        let pointer_mode_and_mods = raw.get_u8();
        Some(Self {
            track_id,
            controller_id,
            edge_count,
            input_seq,
            client_ts_us,
            button_flags,
            lt,
            rt,
            lx,
            ly,
            rx,
            ry,
            accum_mouse_x,
            accum_mouse_y,
            edges,
            pointer_mode_and_mods,
        })
    }
}

/// Client-side 3-slot rolling keyboard edge ring (`edges[0]` = newest, `edges[2]` = oldest).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RollingKeyEdgeRing {
    edges: [InputEdgeEvent; 3],
    count: u8,
}

impl RollingKeyEdgeRing {
    pub const fn new() -> Self {
        Self {
            edges: [InputEdgeEvent::empty(); 3],
            count: 0,
        }
    }

    pub fn clear(&mut self) {
        self.edges = [InputEdgeEvent::empty(); 3];
        self.count = 0;
    }

    #[inline]
    pub const fn count(&self) -> u8 {
        self.count
    }

    #[inline]
    pub const fn snapshot(&self) -> (u8, [InputEdgeEvent; 3]) {
        (self.count, self.edges)
    }

    pub fn push_edge(&mut self, mut ev: InputEdgeEvent) {
        ev.vk_code = InputEdgeEvent::normalize_vk_code(ev.vk_code);
        if !ev.is_valid() {
            return;
        }
        let n = self.count.min(3) as usize;
        for existing in &self.edges[..n] {
            if existing.is_valid()
                && existing.edge_gen_low6() == ev.edge_gen_low6()
                && existing.vk_code == ev.vk_code
                && existing.is_down() == ev.is_down()
            {
                return;
            }
        }
        self.edges[2] = self.edges[1];
        self.edges[1] = self.edges[0];
        self.edges[0] = ev;
        self.count = (self.count + 1).min(3);
    }

    pub fn record_and_stamp(&mut self, pkt: &mut InputSnapshotPacket) {
        let incoming_n = pkt.edge_count.min(3) as usize;
        for ev in pkt.edges[..incoming_n].iter().rev() {
            if ev.is_valid() {
                self.push_edge(*ev);
            }
        }
        pkt.edge_count = self.count;
        pkt.edges = self.edges;
    }
}

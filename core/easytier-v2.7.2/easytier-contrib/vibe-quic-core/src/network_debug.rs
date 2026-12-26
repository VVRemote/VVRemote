//! Numeric, opt-in diagnostics for one authenticated stream. No endpoint,
//! control text, packet data or device identifiers cross this channel.
use crate::client::VibeQuicClient;
use crate::protocol::{
    FRAME_NETWORK_SAMPLE, FRAME_NETWORK_SAMPLE_REPLY, read_control_frame_raw, write_control_frame,
};
use crate::server::{ServerClient, VibeServerState};
use crate::transport::{VibeHybridUdpSocket, decode_stateless_tunnel_ula};
use prost::Message;
use quinn::Connection;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::atomic::{
    AtomicBool, AtomicU32,
    Ordering::{Acquire, Relaxed, Release},
};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::watch;

pub const URI: &str = "vsp.network-metrics.v1";
const HISTORY_BYTES: usize = 128 * 1024;
const HISTORY_ROWS: usize = 120;
const SAMPLE_LIMIT: usize = 1536;

#[derive(Clone, PartialEq, Message)]
struct Envelope {
    #[prost(uint64, tag = "1")]
    session: u64,
    #[prost(uint64, tag = "2")]
    seq: u64,
    #[prost(bool, tag = "3")]
    enabled: bool,
    #[prost(uint64, tag = "4")]
    utc_ms: u64,
    #[prost(message, optional, tag = "5")]
    metrics: Option<Metrics>,
}

#[derive(Clone, PartialEq, Message, Serialize)]
struct Metrics {
    #[prost(sint32, tag = "1")]
    route: i32,
    #[prost(uint64, tag = "2")]
    path_generation: u64,
    #[prost(uint64, tag = "3")]
    rtt_us: u64,
    #[prost(uint64, tag = "4")]
    cwnd_bytes: u64,
    #[prost(uint32, tag = "5")]
    mtu: u32,
    #[prost(uint32, optional, tag = "6")]
    #[serde(skip_serializing_if = "Option::is_none")]
    interval_ms: Option<u32>,
    #[prost(uint32, optional, tag = "7")]
    #[serde(skip_serializing_if = "Option::is_none")]
    tx_kbps: Option<u32>,
    #[prost(uint32, optional, tag = "8")]
    #[serde(skip_serializing_if = "Option::is_none")]
    rx_kbps: Option<u32>,
    #[prost(uint32, optional, tag = "9")]
    #[serde(skip_serializing_if = "Option::is_none")]
    sent_packets: Option<u32>,
    #[prost(uint32, optional, tag = "10")]
    #[serde(skip_serializing_if = "Option::is_none")]
    lost_packets: Option<u32>,
    #[prost(uint32, optional, tag = "11")]
    #[serde(skip_serializing_if = "Option::is_none")]
    lost_bytes: Option<u32>,
    #[prost(uint32, optional, tag = "12")]
    #[serde(skip_serializing_if = "Option::is_none")]
    congestion_events: Option<u32>,
    #[prost(uint32, optional, tag = "13")]
    #[serde(skip_serializing_if = "Option::is_none")]
    mtu_black_holes: Option<u32>,
    #[prost(uint32, optional, tag = "14")]
    #[serde(skip_serializing_if = "Option::is_none")]
    ip_version: Option<u32>,
    #[prost(uint32, optional, tag = "15")]
    #[serde(skip_serializing_if = "Option::is_none")]
    initial_ttl: Option<u32>,
    #[prost(uint32, optional, tag = "16")]
    #[serde(skip_serializing_if = "Option::is_none")]
    remaining_ttl: Option<u32>,
    #[prost(uint32, optional, tag = "17")]
    #[serde(skip_serializing_if = "Option::is_none")]
    overlay_cost: Option<u32>,
    #[prost(uint32, optional, tag = "18")]
    #[serde(skip_serializing_if = "Option::is_none")]
    target_kbps: Option<u32>,
    #[prost(uint32, optional, tag = "19")]
    #[serde(skip_serializing_if = "Option::is_none")]
    encoder_kbps: Option<u32>,
    #[prost(uint32, optional, tag = "20")]
    #[serde(skip_serializing_if = "Option::is_none")]
    fec_percent: Option<u32>,
    #[prost(uint32, optional, tag = "21")]
    #[serde(skip_serializing_if = "Option::is_none")]
    reliable_queue: Option<u32>,
    #[prost(uint32, optional, tag = "22")]
    #[serde(skip_serializing_if = "Option::is_none")]
    reliable_queue_bytes: Option<u32>,
    #[prost(uint32, optional, tag = "23")]
    #[serde(skip_serializing_if = "Option::is_none")]
    reliable_frames: Option<u32>,
    #[prost(uint32, optional, tag = "24")]
    #[serde(skip_serializing_if = "Option::is_none")]
    keyframes: Option<u32>,
    #[prost(uint32, optional, tag = "25")]
    #[serde(skip_serializing_if = "Option::is_none")]
    largest_frame_bytes: Option<u32>,
    #[prost(uint32, optional, tag = "26")]
    #[serde(skip_serializing_if = "Option::is_none")]
    queue_rejected: Option<u32>,
    #[prost(uint32, optional, tag = "27")]
    #[serde(skip_serializing_if = "Option::is_none")]
    send_expired: Option<u32>,
    #[prost(uint32, optional, tag = "28")]
    #[serde(skip_serializing_if = "Option::is_none")]
    preempted: Option<u32>,
    #[prost(uint32, optional, tag = "29")]
    #[serde(skip_serializing_if = "Option::is_none")]
    relay_blocked: Option<u32>,
    #[prost(uint32, optional, tag = "30")]
    #[serde(skip_serializing_if = "Option::is_none")]
    dgram_missing: Option<u32>,
    #[prost(uint32, optional, tag = "31")]
    #[serde(skip_serializing_if = "Option::is_none")]
    dgram_expected: Option<u32>,
    #[prost(uint32, optional, tag = "32")]
    #[serde(skip_serializing_if = "Option::is_none")]
    dgram_reordered: Option<u32>,
    #[prost(uint32, optional, tag = "33")]
    #[serde(skip_serializing_if = "Option::is_none")]
    dgram_duplicates: Option<u32>,
    #[prost(uint32, optional, tag = "34")]
    #[serde(skip_serializing_if = "Option::is_none")]
    dgram_beyond_window: Option<u32>,
    #[prost(uint32, optional, tag = "35")]
    #[serde(skip_serializing_if = "Option::is_none")]
    dgram_max_back: Option<u32>,
    #[prost(uint32, optional, tag = "36")]
    #[serde(skip_serializing_if = "Option::is_none")]
    jitter_us: Option<u32>,
    #[prost(uint32, optional, tag = "37")]
    #[serde(skip_serializing_if = "Option::is_none")]
    frames_held: Option<u32>,
    #[prost(uint32, optional, tag = "38")]
    #[serde(skip_serializing_if = "Option::is_none")]
    reorder_timeouts: Option<u32>,
    #[prost(uint32, optional, tag = "39")]
    #[serde(skip_serializing_if = "Option::is_none")]
    reorder_overflows: Option<u32>,
    #[prost(uint32, optional, tag = "40")]
    #[serde(skip_serializing_if = "Option::is_none")]
    frames_received: Option<u32>,
    #[prost(uint32, optional, tag = "41")]
    #[serde(skip_serializing_if = "Option::is_none")]
    frames_submitted: Option<u32>,
    #[prost(uint32, optional, tag = "42")]
    #[serde(skip_serializing_if = "Option::is_none")]
    submit_gaps: Option<u32>,
    #[prost(uint32, optional, tag = "43")]
    #[serde(skip_serializing_if = "Option::is_none")]
    queue_depth: Option<u32>,
    #[prost(uint32, optional, tag = "44")]
    #[serde(skip_serializing_if = "Option::is_none")]
    queue_drops: Option<u32>,
    #[prost(uint32, optional, tag = "45")]
    #[serde(skip_serializing_if = "Option::is_none")]
    max_queue_us: Option<u32>,
    #[prost(uint32, optional, tag = "46")]
    #[serde(skip_serializing_if = "Option::is_none")]
    repair_count: Option<u32>,
    #[prost(uint32, optional, tag = "47")]
    #[serde(skip_serializing_if = "Option::is_none")]
    presentation_drops: Option<u32>,
    #[prost(uint32, optional, tag = "48")]
    #[serde(skip_serializing_if = "Option::is_none")]
    max_submit_gap_us: Option<u32>,
    #[prost(uint32, optional, tag = "49")]
    #[serde(skip_serializing_if = "Option::is_none")]
    frame_id: Option<u32>,
    #[prost(uint32, optional, tag = "50")]
    #[serde(skip_serializing_if = "Option::is_none")]
    capture_us: Option<u32>,
    #[prost(uint32, optional, tag = "51")]
    #[serde(skip_serializing_if = "Option::is_none")]
    encode_us: Option<u32>,
    #[prost(uint32, optional, tag = "52")]
    #[serde(skip_serializing_if = "Option::is_none")]
    reassembly_us: Option<u32>,
    #[prost(uint32, optional, tag = "53")]
    #[serde(skip_serializing_if = "Option::is_none")]
    decode_queue_us: Option<u32>,
    #[prost(uint32, optional, tag = "54")]
    #[serde(skip_serializing_if = "Option::is_none")]
    decode_us: Option<u32>,
    #[prost(uint32, optional, tag = "55")]
    #[serde(skip_serializing_if = "Option::is_none")]
    submit_us: Option<u32>,
    #[prost(uint32, optional, tag = "56")]
    #[serde(skip_serializing_if = "Option::is_none")]
    p50_us: Option<u32>,
    #[prost(uint32, optional, tag = "57")]
    #[serde(skip_serializing_if = "Option::is_none")]
    p95_us: Option<u32>,
    #[prost(uint32, optional, tag = "58")]
    #[serde(skip_serializing_if = "Option::is_none")]
    p99_us: Option<u32>,
    #[prost(uint32, optional, tag = "59")]
    #[serde(skip_serializing_if = "Option::is_none")]
    delay_samples: Option<u32>,
    #[prost(uint32, optional, tag = "60")]
    #[serde(skip_serializing_if = "Option::is_none")]
    tx_packets: Option<u32>,
    #[prost(uint32, optional, tag = "61")]
    #[serde(skip_serializing_if = "Option::is_none")]
    rx_packets: Option<u32>,
    #[prost(uint32, optional, tag = "62")]
    #[serde(skip_serializing_if = "Option::is_none")]
    width: Option<u32>,
    #[prost(uint32, optional, tag = "63")]
    #[serde(skip_serializing_if = "Option::is_none")]
    height: Option<u32>,
    #[prost(uint32, optional, tag = "64")]
    #[serde(skip_serializing_if = "Option::is_none")]
    fps_x100: Option<u32>,
    #[prost(uint32, optional, tag = "65")]
    #[serde(skip_serializing_if = "Option::is_none")]
    codec: Option<u32>,
    #[prost(uint32, optional, tag = "66")]
    #[serde(skip_serializing_if = "Option::is_none")]
    video_datagram_frames: Option<u32>,
    #[prost(uint32, optional, tag = "67")]
    #[serde(skip_serializing_if = "Option::is_none")]
    frame_age_ms: Option<u32>,
    #[prost(uint32, optional, tag = "68")]
    #[serde(skip_serializing_if = "Option::is_none")]
    media_epoch: Option<u32>,
    #[prost(uint32, optional, tag = "69")]
    #[serde(skip_serializing_if = "Option::is_none")]
    peak_tx_10ms_kbps: Option<u32>,
    #[prost(uint32, optional, tag = "70")]
    #[serde(skip_serializing_if = "Option::is_none")]
    peak_tx_100ms_kbps: Option<u32>,
    #[prost(uint32, optional, tag = "71")]
    #[serde(skip_serializing_if = "Option::is_none")]
    max_packet_bytes: Option<u32>,
    #[prost(uint32, optional, tag = "72")]
    #[serde(skip_serializing_if = "Option::is_none")]
    inputs: Option<u32>,
    #[prost(uint32, optional, tag = "73")]
    #[serde(skip_serializing_if = "Option::is_none")]
    input_frame_gaps: Option<u32>,
    #[prost(uint32, optional, tag = "74")]
    #[serde(skip_serializing_if = "Option::is_none")]
    unique_datagrams: Option<u32>,
    #[prost(message, optional, tag = "75")]
    #[serde(skip_serializing_if = "Option::is_none")]
    p2p_startup: Option<crate::peer_rendezvous::telemetry::Startup>,
}

#[derive(Default)]
struct Intervals {
    at: Option<Instant>,
    last: [u64; 12],
    path_generation: u64,
}

fn sat(n: u64) -> u32 {
    n.min(u32::MAX as u64) as u32
}
fn optional(n: u32) -> Option<u32> {
    (n != u32::MAX).then_some(n)
}

impl Intervals {
    fn snapshot(
        &mut self,
        conn: &Connection,
        socket: &VibeHybridUdpSocket,
        peer: SocketAddr,
        route: i32,
        path_generation: u64,
        allow_ip: bool,
    ) -> Metrics {
        let stats = conn.stats();
        let p = stats.path;
        let now = Instant::now();
        let mut out = Metrics {
            route,
            path_generation,
            rtt_us: conn.rtt().as_micros() as u64,
            cwnd_bytes: p.cwnd,
            mtu: u32::from(p.current_mtu),
            ..Default::default()
        };
        if let Some((short, long, max)) = socket.debug_burst.sample(conn.remote_address()) {
            out.peak_tx_10ms_kbps = Some(short);
            out.peak_tx_100ms_kbps = Some(long);
            out.max_packet_bytes = Some(max);
        }
        let counts = [
            stats.udp_tx.bytes,
            stats.udp_rx.bytes,
            p.sent_packets,
            p.lost_packets,
            p.lost_bytes,
            p.congestion_events,
            p.black_holes_detected,
            stats.udp_tx.datagrams,
            stats.udp_rx.datagrams,
        ];
        if let Some(prev) = self.at
            && self.path_generation == path_generation
        {
            let micros = now
                .saturating_duration_since(prev)
                .as_micros()
                .min(u64::MAX as u128) as u64;
            if micros > 0 {
                let delta = |i: usize| counts[i].checked_sub(self.last[i]);
                let rate = |i| delta(i).map(|n| sat(n.saturating_mul(8000) / micros));
                out.interval_ms = Some(sat(micros / 1000));
                out.tx_kbps = rate(0);
                out.rx_kbps = rate(1);
                out.sent_packets = delta(2).map(sat);
                out.lost_packets = delta(3).map(sat);
                out.lost_bytes = delta(4).map(sat);
                out.congestion_events = delta(5).map(sat);
                out.mtu_black_holes = delta(6).map(sat);
                out.tx_packets = delta(7).map(sat);
                out.rx_packets = delta(8).map(sat);
            }
        }
        self.last[..counts.len()].copy_from_slice(&counts);
        self.at = Some(now);
        self.path_generation = path_generation;
        let tunnel = socket.tunnel_endpoint();
        let overlay_peer = decode_stateless_tunnel_ula(peer).map(|a| a.0).or_else(|| {
            tunnel
                .as_ref()?
                .resolve_virtual_ip(peer.ip().to_canonical())
        });
        if let Some(id) = overlay_peer {
            out.overlay_cost = tunnel.and_then(|t| t.overlay_cost(id));
        }
        let physical = allow_ip && overlay_peer.is_none() && (0..=1).contains(&route);
        let (sent, received) = socket.sample_hops(physical.then_some(peer));
        if physical {
            out.ip_version = Some(if peer.ip().to_canonical().is_ipv4() {
                4
            } else {
                6
            });
            out.initial_ttl = sent;
            out.remaining_ttl = received;
        }
        out
    }
}

impl Metrics {
    fn host(state: &VibeServerState, c: &ServerClient, history: &mut Intervals) -> Self {
        let peer = c.conn.remote_address();
        let cost = crate::ffi_vsp_ext::route_cost(&state.hybrid_socket, peer);
        let mut m = history.snapshot(
            &c.conn,
            &state.hybrid_socket,
            peer,
            crate::ffi_vsp_ext::classify_live_route_tier(cost, peer),
            state.path_generation.load(Acquire),
            true,
        );
        let decision = *state.latest_abr.read().unwrap();
        m.target_kbps = Some(decision.target_max_bitrate_kbps);
        m.encoder_kbps = Some(decision.recommended_encoder_bitrate_kbps);
        m.fec_percent = Some(u32::from(decision.recommended_fec_pct));
        if let Some(d) = c.uni_video.get(&0) {
            let queue = d.queue.lock().unwrap();
            m.reliable_queue = Some(queue.len() as u32);
            m.reliable_queue_bytes =
                Some(sat(queue.iter().map(|j| j.vvf1_frame.len() as u64).sum()));
        }
        let counters = &state.network_debug;
        if let Ok(info) = state.bootstrap.read() {
            m.width = Some(info.active_width);
            m.height = Some(info.active_height);
            m.fps_x100 = Some(info.active_fps_x100);
        }
        m.codec = Some(state.active_codec.load(Acquire));
        m.media_epoch = Some(state.media_epoch.load(Acquire));
        if let Some((at, id, t)) = *counters.last_frame.lock().unwrap() {
            m.frame_id = Some(id);
            m.capture_us = Some(t.host_capture_dur_us);
            m.encode_us = Some(t.host_encode_dur_us);
            m.frame_age_ms = Some(sat(at.elapsed().as_millis() as u64));
        }
        m.video_datagram_frames = Some(counters.datagram_frames.load(Relaxed));
        m.reliable_frames = Some(counters.frames.load(Relaxed));
        m.keyframes = Some(counters.anchors.load(Relaxed));
        m.largest_frame_bytes = Some(counters.largest.swap(0, Relaxed));
        m.queue_rejected = Some(counters.rejected.load(Relaxed));
        m.send_expired = Some(counters.expired.load(Relaxed));
        m.preempted = Some(state.uni_video_preempt_resets.load(Relaxed));
        m.relay_blocked = Some(state.relay_breaker.dropped_video_shards());
        m
    }

    fn controller(c: &VibeQuicClient, history: &mut Intervals) -> Self {
        let (cost, peer) =
            crate::ffi_vsp_ext::live_path(c).unwrap_or((-1, c.effective_server_addr()));
        let mut m = history.snapshot(
            &c.connection,
            &c.hybrid_socket,
            peer,
            crate::ffi_vsp_ext::classify_live_route_tier(cost, peer),
            c.last_path_generation.load(Acquire),
            !c.via_socks5,
        );
        m.p2p_startup = c.hybrid_socket.startup_report();
        let loss = c.media_loss_window();
        if loss >= 0 {
            m.dgram_missing = Some((loss >> 32) as u32);
            m.dgram_expected = Some(loss as u32);
        }
        let timing = c.network_timing_us();
        if timing >= 0 {
            m.jitter_us = optional(timing as u32);
        }
        {
            let t = c.tw_arrival_tracker.lock().unwrap();
            m.unique_datagrams = Some(sat(t.unique_datagrams));
            if t.unique_datagrams >= 2 {
                m.dgram_reordered = Some(sat(t.reordered));
                m.dgram_duplicates = Some(sat(t.duplicates));
                m.dgram_beyond_window = Some(sat(t.beyond_window));
                m.dgram_max_back = Some(t.max_back);
            }
        }
        {
            let r = c.reassembler.lock().unwrap();
            m.frames_held = Some(sat(r.frames_held));
            m.reorder_timeouts = Some(sat(r.reorder_timeouts));
            m.reorder_overflows = Some(sat(r.reorder_overflows));
        }
        let q = &c.video_limits;
        m.queue_depth = Some(q.depth.load(Relaxed) as u32);
        m.frames_received = Some(sat(q.received.load(Relaxed)));
        m.queue_drops = Some(sat(q.skipped.load(Relaxed)));
        m.repair_count = Some(sat(q.repairs.load(Relaxed)));
        m.max_queue_us = Some(q.max_age_us.load(Relaxed));
        let (inputs, input_gaps) = c.timing.pulled_sequence();
        m.inputs = Some(sat(inputs));
        m.input_frame_gaps = Some(sat(input_gaps));
        let (submitted, missing) = c.timing.observed_sequence();
        m.frames_submitted = Some(sat(submitted));
        m.submit_gaps = Some(sat(missing));
        if let Some((frame, d)) = c.live_delivery_diagnostic() {
            m.presentation_drops = Some(d.presentation_drops);
            m.max_submit_gap_us = Some(d.max_submit_gap_us);
            if d.samples > 0 {
                m.frame_id = Some(frame.frame_id);
                m.capture_us = Some(frame.host_capture_dur_us);
                m.encode_us = Some(frame.host_encode_dur_us);
                m.reassembly_us = Some(frame.client_reassembly_us);
                m.decode_queue_us = Some(frame.client_decode_queue_us);
                m.decode_us = Some(frame.client_decode_dur_us);
                m.submit_us = optional(d.present_us);
                m.p50_us = Some(d.p50_us);
                m.p95_us = Some(d.p95_us);
                m.p99_us = Some(d.p99_us);
                m.delay_samples = Some(d.samples);
            }
        }
        m
    }
}

fn hop_count(sender: &Metrics, receiver: &Metrics) -> Option<u32> {
    if sender.ip_version? != receiver.ip_version? || !matches!(sender.ip_version?, 4 | 6) {
        return None;
    }
    let (start, end) = (sender.initial_ttl?, receiver.remaining_ttl?);
    if !(1..=255).contains(&start) || !(1..=start).contains(&end) {
        return None;
    }
    Some(start - end)
}

#[derive(Default)]
struct Journal {
    session: u64,
    seq: u64,
    bytes: usize,
    last_hops: [Option<u32>; 2],
    rows: VecDeque<String>,
}
impl Journal {
    fn append(&mut self, request: &Envelope, client: Option<&Metrics>) {
        if self.session != request.session || request.seq <= self.seq {
            return;
        }
        let Some(host) = request.metrics.as_ref() else {
            return;
        };
        let mut hops = [None; 2];
        if let Some(c) = client {
            hops = [hop_count(host, c), hop_count(c, host)];
        }
        let mut changes = [None; 2];
        for i in 0..2 {
            if let (Some(prev), Some(n)) = (self.last_hops[i], hops[i]) {
                changes[i] = Some(n as i32 - prev as i32)
            }
        }
        self.last_hops = hops;
        self.seq = request.seq;
        let row = json!({"schema":1,"session":format!("{:016x}",request.session),
            "sample":request.seq,"utc_ms":request.utc_ms,"host":host,"controller":client,
            "down_hops":hops[0],"up_hops":hops[1],"down_change":changes[0],"up_change":changes[1]})
        .to_string();
        while self.rows.len() >= HISTORY_ROWS || self.bytes + row.len() + 1 > HISTORY_BYTES {
            let Some(old) = self.rows.pop_front() else {
                return;
            };
            self.bytes = self.bytes.saturating_sub(old.len() + 1);
        }
        self.bytes += row.len() + 1;
        self.rows.push_back(row);
    }
    fn latest(&self) -> Option<Value> {
        self.rows
            .back()
            .and_then(|line| serde_json::from_str(line).ok())
    }
    fn export(&self) -> String {
        self.rows
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[derive(Default)]
pub(crate) struct ClientDebug {
    pub owner: OnceLock<Weak<VibeQuicClient>>,
    data: Mutex<(Journal, Intervals)>,
    active: AtomicBool,
}

impl ClientDebug {
    pub fn begin(&self, session: u64) {
        self.active.store(false, Release);
        *self.data.lock().unwrap() = (
            Journal {
                session,
                ..Default::default()
            },
            Intervals::default(),
        );
    }

    // Called on the authenticated connection's control receiver, never the render thread.
    pub async fn answer(&self, raw: &[u8], mut send: quinn::SendStream) {
        if raw.len() > SAMPLE_LIMIT {
            return;
        }
        let Ok(request) = Envelope::decode(raw) else {
            return;
        };
        let Some(c) = self.owner.get().and_then(Weak::upgrade) else {
            return;
        };
        let reply = {
            let mut data = self.data.lock().unwrap();
            if request.session == 0
                || request.session != data.0.session
                || request.seq <= data.0.seq
            {
                return;
            }
            let was_active = self.active.swap(request.enabled, Release);
            if !request.enabled {
                data.0.seq = request.seq;
                data.1 = Intervals::default();
                c.timing.enable(false);
                c.hybrid_socket.sample_hops(None);
                c.hybrid_socket.debug_burst.stop();
                return;
            }
            if request.metrics.is_none() {
                return;
            }
            if !was_active && !c.timing.active.load(Acquire) {
                c.timing.enable(true);
            }
            let metrics = Metrics::controller(&c, &mut data.1);
            data.0.append(&request, Some(&metrics));
            Envelope {
                metrics: Some(metrics),
                ..request
            }
        };
        if write_control_frame(&mut send, FRAME_NETWORK_SAMPLE_REPLY, &reply)
            .await
            .is_ok()
        {
            let _ = send.finish();
        }
    }
    fn output(&self, full: bool) -> Option<String> {
        if !full && !self.active.load(Acquire) {
            return None;
        }
        let data = self.data.lock().ok()?;
        if full {
            Some(data.0.export())
        } else {
            data.0.rows.back().cloned()
        }
    }
}

#[derive(Default)]
struct Control {
    session: u64,
    arm_until: Option<Instant>,
    tx: Option<watch::Sender<bool>>,
    log: Journal,
}

#[derive(Default)]
pub(crate) struct HostDebug {
    control: Mutex<Control>,
    pub rejected: AtomicU32,
    pub expired: AtomicU32,
    frames: AtomicU32,
    anchors: AtomicU32,
    largest: AtomicU32,
    datagram_frames: AtomicU32,
    last_frame: Mutex<Option<(Instant, u32, crate::observability::VideoE2eTimingExt)>>,
}

impl HostDebug {
    pub fn note_timing(&self, id: u32, t: crate::observability::VideoE2eTimingExt) {
        if let Ok(mut slot) = self.last_frame.try_lock() {
            *slot = Some((Instant::now(), id, t));
        }
    }
    pub fn note_datagram(&self) {
        self.datagram_frames.fetch_add(1, Relaxed);
    }
    pub fn note_frame(&self, bytes: usize, anchor: bool) {
        self.frames.fetch_add(1, Relaxed);
        self.largest.fetch_max(bytes as u32, Relaxed);
        if anchor {
            self.anchors.fetch_add(1, Relaxed);
        }
    }
    fn arm_next(&self, enabled: bool) -> bool {
        let mut g = self.control.lock().unwrap();
        if g.session != 0 {
            return false;
        }
        g.arm_until = enabled.then(|| Instant::now() + Duration::from_secs(300));
        true
    }
    pub fn detach(&self) {
        let mut g = self.control.lock().unwrap();
        g.tx = None;
        g.session = 0;
    }
    pub fn set(&self, session: u64, on: bool) -> bool {
        let g = self.control.lock().unwrap();
        if session == 0 || session != g.session {
            return false;
        }
        let Some(tx) = &g.tx else { return false };
        tx.send_if_modified(|prev| {
            let change = *prev != on;
            *prev = on;
            change
        });
        true
    }
    pub fn begin(
        state: &Arc<VibeServerState>,
        conn: &Connection,
        session: u64,
        capable: bool,
        enabled: bool,
    ) {
        let debug = &state.network_debug;
        let mut g = debug.control.lock().unwrap();
        // Dropping a previous sender also stops a superseded session's task.
        g.tx = None;
        g.session = session;
        let armed = g
            .arm_until
            .take()
            .is_some_and(|until| Instant::now() < until);
        if !capable || session == 0 {
            return;
        }
        let (tx, rx) = watch::channel(enabled || armed);
        if armed {
            state.observability_sample_interval.store(1, Release);
            state.wire_observability_enabled.store(true, Release);
        }
        debug.rejected.store(0, Relaxed);
        debug.expired.store(0, Relaxed);
        *debug.last_frame.lock().unwrap() = None;
        debug.datagram_frames.store(0, Relaxed);
        debug.frames.store(0, Relaxed);
        debug.anchors.store(0, Relaxed);
        debug.largest.store(0, Relaxed);
        g.tx = Some(tx);
        tokio::spawn(run(Arc::downgrade(state), conn.clone(), session, rx));
    }
    fn report(&self, full: bool) -> String {
        let g = self.control.lock().unwrap();
        let mut out = json!({"armed":g.arm_until.is_some_and(|until|Instant::now()<until),"available":g.tx.is_some(),"active":g.tx.as_ref().is_some_and(|t| *t.borrow()),
            "session":format!("{:016x}",g.session),"count":g.log.rows.len(),"latest":g.log.latest()});
        if full {
            out["jsonl"] = Value::String(g.log.export());
        }
        out.to_string()
    }
}

async fn send_probe(conn: &Connection, packet: &Envelope) -> Option<Metrics> {
    let (mut send, mut recv) = conn.open_bi().await.ok()?;
    send.set_priority(-10).ok()?;
    write_control_frame(&mut send, FRAME_NETWORK_SAMPLE, packet)
        .await
        .ok()?;
    send.finish().ok()?;
    if !packet.enabled {
        return None;
    }
    let (kind, raw) = read_control_frame_raw(&mut recv).await.ok()?;
    if kind != FRAME_NETWORK_SAMPLE_REPLY || raw.len() > SAMPLE_LIMIT {
        return None;
    }
    let answer = Envelope::decode(raw).ok()?;
    if answer.session != packet.session || answer.seq != packet.seq || !answer.enabled {
        return None;
    }
    answer.metrics
}

async fn run(
    state: Weak<VibeServerState>,
    conn: Connection,
    session: u64,
    mut mode: watch::Receiver<bool>,
) {
    let mut seq = 0;
    let mut was_active = false;
    let mut last_kbps: Option<u32> = None;
    let mut fast_samples = 0u8;
    let mut window = Intervals::default();
    loop {
        let enabled = *mode.borrow_and_update();
        if !enabled && !was_active {
            tokio::select! { _=conn.closed()=>return, changed=mode.changed()=>if changed.is_err(){return} }
            continue;
        }
        let Some(s) = state.upgrade() else { return };
        let Some(owner) = s.streaming_client().filter(|active| {
            active.conn.stable_id() == conn.stable_id()
                && active.media_session_id.load(Acquire) == session
        }) else {
            return;
        };
        if !enabled {
            s.hybrid_socket.sample_hops(None);
            s.hybrid_socket.debug_burst.stop();
            window = Intervals::default();
        }
        seq += 1;
        let sample = Envelope {
            session,
            seq,
            enabled,
            utc_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as u64),
            metrics: enabled.then(|| Metrics::host(&s, &owner, &mut window)),
        };
        let start = tokio::time::Instant::now();
        let peer = tokio::time::timeout(Duration::from_millis(900), send_probe(&conn, &sample))
            .await
            .ok()
            .flatten();
        if enabled {
            let mut g = s.network_debug.control.lock().unwrap();
            if g.session != session || g.tx.is_none() {
                return;
            }
            if g.log.session != session {
                g.log = Journal {
                    session,
                    ..Default::default()
                };
            }
            g.log.append(&sample, peer.as_ref());
        }
        was_active = enabled;
        drop(owner);
        drop(s);
        if !enabled {
            continue;
        }
        // Collect denser windows at startup and when filling the pipe after idle.
        let current = sample.metrics.as_ref().and_then(|m| m.tx_kbps);
        if last_kbps.is_none()
            || matches!((last_kbps,current), (Some(before),Some(after))
               if after>4_000 && after>before.saturating_mul(2))
        {
            fast_samples = 8;
        }
        last_kbps = current;
        let delay = if fast_samples > 0 {
            fast_samples -= 1;
            250
        } else {
            1000
        };
        tokio::select! {
            _=conn.closed()=>return,
            changed=mode.changed()=>if changed.is_err(){return},
            _=tokio::time::sleep_until(start+Duration::from_millis(delay))=>{}
        }
    }
}

pub fn client_report(handle: u64, full: bool) -> Option<String> {
    crate::get_client(handle)?.network_debug.output(full)
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_client_network_debug_json(handle: u64, full: u8) -> *mut std::ffi::c_char {
    crate::ffi_catch!(std::ptr::null_mut(), || {
        client_report(handle, full != 0)
            .map_or(std::ptr::null_mut(), |s| crate::string_to_c_ptr(&s))
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_network_debug_json(handle: u64, full: u8) -> *mut std::ffi::c_char {
    crate::ffi_catch!(std::ptr::null_mut(), || {
        crate::get_server(handle).map_or(std::ptr::null_mut(), |s| {
            crate::string_to_c_ptr(&s.state.network_debug.report(full != 0))
        })
    })
}

// Both the local IPC command and the peer RPC must refer to the live session.
pub(crate) fn set_if_current(
    state: &VibeServerState,
    conn: Option<usize>,
    session: Option<u64>,
    on: bool,
    interval: u32,
) -> bool {
    let Ok(active) = state.active_connection.read() else {
        return false;
    };
    let Some(owner) = active.as_ref() else {
        return false;
    };
    let current = owner.media_session_id.load(Acquire);
    if current == 0
        || owner.conn.close_reason().is_some()
        || owner.permissions(state) & crate::protocol::PERM_LAUNCH == 0
        || conn.is_some_and(|id| id != owner.conn.stable_id())
        || session.is_some_and(|expected| current != expected)
    {
        return false;
    }
    let shared = state.network_debug.set(current, on);
    // Older controllers can still opt into the original one-way frame probes.
    if session.is_some() && !shared {
        return false;
    }
    state
        .observability_sample_interval
        .store(interval.max(1), Release);
    state.wire_observability_enabled.store(on, Release);
    true
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_control_network_debug(handle: u64, session: u64, enabled: u8) -> i32 {
    crate::ffi_catch!(-1, || {
        let Some(server) = crate::get_server(handle) else {
            return -1;
        };
        if session == 0 {
            return if server.state.network_debug.arm_next(enabled != 0) {
                0
            } else {
                -1
            };
        }
        if set_if_current(&server.state, None, Some(session), enabled != 0, 1) {
            0
        } else {
            -1
        }
    })
}

#[cfg(test)]
#[path = "tests_network_debug.rs"]
mod tests;

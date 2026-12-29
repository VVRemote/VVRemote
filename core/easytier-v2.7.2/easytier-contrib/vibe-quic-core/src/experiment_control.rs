//! Session-local experiment requests. The media owner swaps a prepared encoder
//! between frames, before publishing the next media epoch to packetization.
use std::ffi::c_void;
use std::sync::{Arc, Mutex, atomic::Ordering};
use std::time::{Duration, Instant};

use prost::Message;
use tokio::sync::oneshot;

use crate::media_caps::{CHROMA_420, CHROMA_444, CODEC_AV1, CODEC_H264};
use crate::performance_options as opt;
use crate::protocol::{PERM_LAUNCH, StartSessionRequest, StartSessionResponse};
use crate::server::{ServerClient, VibeServerState};
use crate::{ffi_catch, get_server};

#[derive(Clone, PartialEq, Message)]
pub(crate) struct Change {
    #[prost(uint64, tag = "1")]
    pub session: u64,
    #[prost(uint64, tag = "2")]
    pub serial: u64,
    #[prost(uint32, tag = "3")]
    pub requests: u32,
}

#[derive(Clone, PartialEq, Message)]
pub(crate) struct Answer {
    #[prost(uint64, tag = "1")]
    pub session: u64,
    #[prost(uint64, tag = "2")]
    pub serial: u64,
    #[prost(uint64, tag = "3")]
    pub plan: u64,
    #[prost(uint32, tag = "4")]
    pub epoch: u32,
    #[prost(bool, tag = "5")]
    pub patches: bool,
    #[prost(bool, tag = "6")]
    pub refresh: bool,
}

#[derive(Default)]
pub(crate) struct Offer {
    // Only keep the media capabilities needed to re-evaluate this session.
    request: StartSessionRequest,
    session: u64,
    serial: u64,
    patches: bool,
}

impl Offer {
    pub(crate) fn from_request(req: &StartSessionRequest) -> Self {
        let mut client_media_catalog = req.client_media_catalog.clone();
        if let Some(catalog) = &mut client_media_catalog {
            catalog
                .extensions
                .retain(|e| e.namespace_uri != opt::REQUESTS);
        }
        Self {
            request: StartSessionRequest {
                app_id: req.app_id,
                codec: req.codec,
                enable_hdr10: req.enable_hdr10,
                client_media_catalog,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    fn select(
        &self,
        state: &VibeServerState,
        client: &ServerClient,
        requests: u32,
        current: u64,
    ) -> Option<(u64, bool)> {
        let boot = state.bootstrap.read().ok()?;
        let host = state.performance_options.load(Ordering::Acquire);
        let policy = opt::requested_policy(host, requests);
        let publish = |flags, codec, w, h| {
            opt::with_capabilities(opt::plan(flags, codec, w, h), opt::capabilities(host))
        };
        let catalog = self.request.client_media_catalog.as_ref();
        let peer = opt::offered(catalog);
        let old = current as u32 & 255;
        let codec = (current >> 8) as u32 & 255;
        let (w, h) = (
            (current >> 16) as u32 & 65535,
            (current >> 32) as u32 & 65535,
        );
        if !(CODEC_H264..=CODEC_AV1).contains(&codec) || w == 0 || h == 0 {
            return None;
        }
        if current & opt::YUV444 != 0 {
            // Neither an experiment restart nor a probe update may silently
            // replace the decoder profile in a running full-chroma session.
            let supports = |cat| crate::desktop_media::supports(
                cat, CODEC_H264, CHROMA_444, w, h, boot.active_fps_x100,
            );
            if host & crate::desktop_media::DESKTOP == 0
                || !boot.capabilities.media_catalog.as_ref().is_some_and(supports)
                || !catalog.is_some_and(supports)
            {
                return None;
            }
            return Some((publish(0, CODEC_H264, w, h) | opt::YUV444, false));
        }
        if requests & opt::RESTART == 0 {
            if host & crate::desktop_media::DESKTOP != 0 && !boot.capabilities.media_catalog.as_ref()
                .is_some_and(|cat| crate::desktop_media::supports(cat, codec, CHROMA_420, w, h, boot.active_fps_x100))
            {
                return None;
            }
            let active = opt::negotiate(policy, peer, self.patches) & opt::LIVE;
            return Some((
                publish((old & !opt::LIVE) | active, codec, w, h),
                self.patches,
            ));
        }
        let mut req = self.request.clone();
        req.width = w;
        req.height = h;
        req.fps_x100 = boot.active_fps_x100;
        req.target_max_bitrate_kbps = state.latest_abr.read().ok()?.target_max_bitrate_kbps;
        let (next, accelerated) = if host & crate::desktop_media::DESKTOP != 0 {
            crate::desktop_media::choose(&boot.capabilities, policy, &req)?
        } else {
            let chosen = opt::choose_codec(policy, &req);
            let fallback = if old & opt::CODEC != 0 { CODEC_H264 } else { codec };
            (chosen.unwrap_or(fallback), chosen.is_some())
        };
        drop(boot);
        let center = opt::center_allowed(policy, peer, &req);
        let patches = !center
            && !req.enable_hdr10
            && crate::server_patch::negotiate(state, &client.conn, catalog, policy & peer);
        let mut flags = opt::negotiate(policy, peer, patches);
        if center {
            flags |= opt::CENTER;
        }
        if accelerated {
            flags |= opt::CODEC;
        }
        if next != codec
            && !catalog.is_some_and(|c| crate::desktop_media::supports(c, next, CHROMA_420, w, h, req.fps_x100))
        {
            return None;
        }
        Some((publish(flags, next, w, h), patches))
    }
}

struct Pending {
    change: Change,
    expires: Instant,
    answer: oneshot::Sender<Answer>,
}

#[derive(Default)]
pub(crate) struct HostExperiments {
    offer: Mutex<Offer>,
    pending: Mutex<Option<Pending>>,
}

impl HostExperiments {
    pub(crate) fn supports_desktop_format(
        &self, codec: u32, chroma: u32, w: u32, h: u32, fps: u32,
    ) -> bool {
        let offer = self.offer.lock().unwrap();
        offer.request.client_media_catalog.as_ref()
            .filter(|cat| !cat.video_profiles.is_empty())
            .map_or(chroma == CHROMA_420, |cat| {
                crate::desktop_media::supports(cat, codec, chroma, w, h, fps)
            })
    }

    pub(crate) fn begin(&self, mut offer: Offer, response: &StartSessionResponse) {
        offer.session = response.session_id;
        offer.patches = response.desktop_patches;
        *self.offer.lock().unwrap() = offer;
        self.pending.lock().unwrap().take();
    }

    fn queue(&self, change: Change, answer: oneshot::Sender<Answer>) -> Option<()> {
        let mut offer = self.offer.lock().ok()?;
        if change.session == 0
            || change.session != offer.session
            || change.serial <= offer.serial
            || !opt::valid_change(change.requests)
        {
            return None;
        }
        let mut slot = self.pending.lock().ok()?;
        if slot.as_ref().is_some_and(|p| !p.answer.is_closed()) {
            return None;
        }
        offer.serial = change.serial;
        *slot = Some(Pending {
            change,
            expires: Instant::now() + Duration::from_millis(1500),
            answer,
        });
        Some(())
    }
}

pub(crate) async fn submit(
    state: &VibeServerState,
    conn: &quinn::Connection,
    change: Change,
) -> Answer {
    let Some(client) = state.streaming_client().filter(|c| {
        c.conn.stable_id() == conn.stable_id()
            && c.media_session_id.load(Ordering::Acquire) == change.session
    }) else {
        return Answer::default();
    };
    let (out, rx) = oneshot::channel();
    if client.experiments.queue(change, out).is_none() {
        return Answer::default();
    }
    tokio::select! {
        _ = conn.closed() => Answer::default(),
        result = tokio::time::timeout(Duration::from_millis(1750), rx) =>
            result.ok().and_then(Result::ok).unwrap_or_default(),
    }
}

/// The preparation callback keeps the old encoder alive until this function
/// returns a nonzero plan. No transport/session lock is held during GPU setup.
pub(crate) fn pump(
    state: &VibeServerState,
    session: u64,
    prepare: impl FnOnce(u64) -> bool,
) -> Option<u64> {
    let client = state.streaming_client()?;
    if session == 0 || client.media_session_id.load(Ordering::Acquire) != session {
        return None;
    }
    let Pending {
        change,
        expires,
        answer,
    } = client.experiments.pending.lock().ok()?.take()?;
    let valid = |offer: &Offer| {
        change.session == session
            && offer.session == session
            && offer.serial == change.serial
            && !answer.is_closed()
            && Instant::now() < expires
    };
    let current = client.performance_plan.load(Ordering::Acquire);
    let (plan, patches) = {
        let offer = client.experiments.offer.lock().ok()?;
        if !valid(&offer) {
            return None;
        }
        offer.select(state, &client, change.requests, current)?
    };
    let refresh = change.requests & opt::RESTART != 0 || (plan ^ current) & opt::MEDIA_BITS != 0;
    if !opt::valid_capabilities(plan) || (refresh && !prepare(plan)) {
        return None;
    }

    // A pending operation can outlive a disconnect, a grant revocation or a
    // display reconfiguration. Recheck all three before committing anything.
    let owners = state.active_connection.read().ok()?;
    let active = owners.as_ref()?;
    if !Arc::ptr_eq(active, &client)
        || active.conn.close_reason().is_some()
        || active.permissions(state) & PERM_LAUNCH == 0
        || active.media_session_id.load(Ordering::Acquire) != session
    {
        return None;
    }
    let mut offer = client.experiments.offer.lock().ok()?;
    if !valid(&offer)
        || client.performance_plan.load(Ordering::Acquire) != current
        || offer.select(state, &client, change.requests, current)? != (plan, patches)
    {
        return None;
    }
    let epoch = if refresh {
        state
            .active_codec
            .store((plan >> 8) as u32 & 255, Ordering::Release);
        state
            .client_has_decoded_frame
            .store(false, Ordering::Release);
        state
            .client_last_decoded_frame_id
            .store(0, Ordering::Release);
        state.track_states.clear();
        offer.patches = patches;
        client.patches.start(if patches { session } else { 0 });
        state
            .media_epoch
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1)
    } else {
        state.media_epoch.load(Ordering::Acquire)
    };
    client.performance_plan.store(plan, Ordering::Release);
    let _ = answer.send(Answer {
        session,
        serial: change.serial,
        plan,
        epoch,
        patches,
        refresh,
    });
    Some(plan)
}

type Prepare = unsafe extern "C" fn(*mut c_void, u64) -> i32;

/// Only call between video frames on the session's media thread.
/// # Safety
/// `prepare` and `ctx` are borrowed synchronously. The callback must not unwind.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_server_pump_experiments(
    server: u64,
    session: u64,
    ctx: *mut c_void,
    prepare: Option<Prepare>,
) -> u64 {
    ffi_catch!(0, || {
        let (Some(server), Some(prepare)) = (get_server(server), prepare) else {
            return 0;
        };
        pump(&server.state, session, |plan| unsafe {
            prepare(ctx, plan) > 0
        })
        .unwrap_or(0)
    })
}

pub use crate::experiment_client::vibe_client_apply_experiments;

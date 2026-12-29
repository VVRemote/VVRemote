//! An output-specific, acknowledged Windows display scale operation. This uses
//! a one-shot control stream so slow monitor drivers never block other RPCs.
use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::Ordering;
use std::time::Duration;

use prost::Message;
use tokio::sync::oneshot;

use crate::client::VibeQuicClient;
use crate::protocol::{
    FRAME_DISPLAY_SCALE_REQUEST, FRAME_DISPLAY_SCALE_RESPONSE, PERM_INPUT, read_control_frame_raw,
    write_control_frame,
};
use crate::server::{ServerClient, VibeServerState};
use crate::{ffi_catch, get_server};

/// 0 reads, -1 restores the session's original value, positive values are percent.
#[derive(Clone, PartialEq, Message)]
pub struct ScaleRequest {
    #[prost(int32, tag = "1")]
    pub percent: i32,
    #[prost(uint32, tag = "2")]
    pub output: u32,
}

#[derive(Clone, PartialEq, Message)]
pub struct ScaleResponse {
    #[prost(bool, tag = "1")]
    pub applied: bool,
    #[prost(uint32, tag = "2")]
    pub current: u32,
    #[prost(uint32, tag = "3")]
    pub original: u32,
    #[prost(uint32, tag = "4")]
    pub maximum: u32,
    #[prost(bool, tag = "5")]
    pub virtual_display: bool,
    #[prost(uint32, tag = "6")]
    pub output: u32,
    // Physical desktop pixels read from the same capture output, before scaling.
    #[prost(uint32, tag = "7")]
    pub width: u32,
    #[prost(uint32, tag = "8")]
    pub height: u32,
}

impl ScaleRequest {
    fn valid(&self) -> bool {
        self.percent == 0
            || (self.output != 0 && (self.percent == -1 || (100..=500).contains(&self.percent)))
    }
}

impl ScaleResponse {
    pub fn desktop_size(&self) -> [u32; 2] {
        let valid = 1..=u32::from(u16::MAX);
        if self.pack() != 0 && valid.contains(&self.width) && valid.contains(&self.height) {
            [self.width, self.height]
        } else {
            [0; 2]
        }
    }

    /// The upper half of the packed scale identifies the
    /// output revision, so stale UI actions cannot modify a different monitor.
    pub fn pack(&self) -> u64 {
        if self.output == 0
            || !(100..=500).contains(&self.maximum)
            || !(100..=self.maximum).contains(&self.current)
            || !(100..=self.maximum).contains(&self.original)
        {
            return 0;
        }
        u64::from(self.current)
            | (u64::from(self.original) << 10)
            | (u64::from(self.maximum) << 20)
            | (u64::from(self.virtual_display) << 30)
            | (u64::from(self.applied) << 31)
            | (u64::from(self.output) << 32)
    }
}

impl VibeQuicClient {
    pub async fn display_scale(&self, percent: i32, output: u32) -> Result<ScaleResponse, String> {
        let request = ScaleRequest { percent, output };
        if !request.valid() {
            return Err("invalid display scale request".into());
        }
        tokio::time::timeout(Duration::from_millis(2500), async {
            let (mut send, mut recv) =
                self.connection.open_bi().await.map_err(|e| e.to_string())?;
            write_control_frame(&mut send, FRAME_DISPLAY_SCALE_REQUEST, &request).await?;
            let _ = send.finish();
            let (kind, raw) = read_control_frame_raw(&mut recv).await?;
            if kind != FRAME_DISPLAY_SCALE_RESPONSE {
                return Err("expected display scale response".into());
            }
            ScaleResponse::decode(raw).map_err(|e| e.to_string())
        })
        .await
        .map_err(|_| "display scale query timed out".to_string())?
    }
}

struct Pending {
    session: u64,
    request: ScaleRequest,
    reply: oneshot::Sender<ScaleResponse>,
}

#[derive(Default)]
pub(crate) struct ScaleRequests(Mutex<Option<Pending>>);

fn authorized(client: &ServerClient, state: &VibeServerState, request: &ScaleRequest) -> bool {
    request.valid() && (request.percent == 0 || client.permissions(state) & PERM_INPUT != 0)
}

pub(crate) async fn submit(
    state: &VibeServerState,
    connection: &quinn::Connection,
    request: ScaleRequest,
) -> ScaleResponse {
    let Some(client) = state.streaming_client() else {
        return Default::default();
    };
    if connection.stable_id() != client.conn.stable_id() || !authorized(&client, state, &request) {
        return Default::default();
    }
    let (reply, receiver) = oneshot::channel();
    {
        let Ok(mut mailbox) = client.scale_requests.0.lock() else {
            return Default::default();
        };
        if mailbox
            .as_ref()
            .is_some_and(|pending| !pending.reply.is_closed())
        {
            return Default::default();
        }
        *mailbox = Some(Pending {
            session: client.media_session_id.load(Ordering::Acquire),
            request,
            reply,
        });
    }
    tokio::select! {
        _ = connection.closed() => Default::default(),
        result = tokio::time::timeout(Duration::from_millis(1900), receiver) =>
            result.ok().and_then(Result::ok).unwrap_or_default()
    }
}

#[derive(Default)]
#[repr(C)]
pub struct VibeDisplayScaleInfo {
    pub current: u32,
    pub original: u32,
    pub maximum: u32,
    pub virtual_display: u32,
    pub output: u32,
    pub width: u32,
    pub height: u32,
}

const _: () = assert!(std::mem::size_of::<VibeDisplayScaleInfo>() == 28);

type ApplyScale = unsafe extern "C" fn(*mut c_void, i32, u32, *mut VibeDisplayScaleInfo) -> i32;

/// Run on the media owner's thread, outside the encode deadline. The context
/// and callback are borrowed for this call only. No raw pointers cross threads.
///
/// # Safety
/// `context` must designate the current live session display for the entire call.
/// `apply` must write only to the supplied result and must never unwind.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_server_pump_display_scale(
    handle: u64,
    session: u64,
    context: *mut c_void,
    apply: Option<ApplyScale>,
) -> i32 {
    ffi_catch!(0, || {
        let (Some(server), Some(apply)) = (get_server(handle), apply) else {
            return 0;
        };
        let state = &server.state;
        let Some(client) = state.streaming_client() else {
            return 0;
        };
        if context.is_null()
            || session == 0
            || client.media_session_id.load(Ordering::Acquire) != session
        {
            return 0;
        }
        let pending = client
            .scale_requests
            .0
            .lock()
            .ok()
            .and_then(|mut slot| slot.take());
        let Some(Pending {
            session: requested,
            request,
            reply,
        }) = pending
        else {
            return 0;
        };
        if requested != session
            || reply.is_closed()
            || !authorized(&client, state, &request)
            || !state
                .streaming_client()
                .is_some_and(|owner| std::sync::Arc::ptr_eq(&owner, &client))
        {
            return 0;
        }
        let mut info = VibeDisplayScaleInfo::default();
        let status = unsafe { apply(context, request.percent, request.output, &mut info) };
        let applied = status > 0
            && info.output != 0
            && (request.percent == 0
                || (request.output == info.output
                    && info.current
                        == if request.percent < 0 {
                            info.original
                        } else {
                            request.percent as u32
                        }));
        let _ = reply.send(ScaleResponse {
            applied,
            current: info.current,
            original: info.original,
            maximum: info.maximum,
            virtual_display: info.virtual_display != 0,
            output: info.output,
            width: info.width,
            height: info.height,
        });
        i32::from(applied && request.percent != 0)
    })
}

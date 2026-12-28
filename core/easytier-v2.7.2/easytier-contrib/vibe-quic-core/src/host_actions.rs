//! Unix host app launch and physical mode acknowledgement. A controller can
//! select an advertised ID, never send a command, directory or display name.
use crate::protocol::{PERM_INPUT, PERM_LAUNCH, ReconfigureSessionRequest, StartSessionRequest};
use crate::server::{ServerClient, VibeServerState};
use crate::{desktop_media, ffi_catch, get_server, performance_options as opt};
use quinn::Connection;
use std::ffi::{CString, c_char, c_void};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{Mutex as AsyncMutex, MutexGuard, oneshot};

struct Pending {
    client: Arc<ServerClient>,
    session: u64,
    app_id: u32,
    uuid: String,
    resize: [u32; 3],
    reply: oneshot::Sender<i32>,
}

struct Recent {
    owner: [u8; 32],
    uuid: String,
    time: Instant,
}

#[derive(Default)]
pub(crate) struct HostActions {
    pub enabled: AtomicBool,
    transaction: AsyncMutex<()>,
    ready: AtomicBool,
    request: Mutex<Option<Pending>>,
    last: Mutex<Option<Recent>>,
}

type Lease<'a> = Option<MutexGuard<'a, ()>>;
const NOT_AUTHORIZED: &str = "host action not authorized";
pub(crate) const NOT_AVAILABLE: &str = "host application unavailable";
pub(crate) const MODE_UNSUPPORTED: &str = "physical display mode unavailable";

fn owner(state: &VibeServerState, conn: &Connection) -> Result<Arc<ServerClient>, &'static str> {
    state
        .active_connection
        .read()
        .unwrap()
        .as_ref()
        .filter(|c| {
            c.conn.stable_id() == conn.stable_id()
                && conn.close_reason().is_none()
                && c.permissions(state) & PERM_LAUNCH != 0
        })
        .cloned()
        .ok_or(NOT_AUTHORIZED)
}

impl HostActions {
    pub(crate) async fn start<'a>(
        &'a self,
        state: &VibeServerState,
        conn: &Connection,
        req: &StartSessionRequest,
        physical: bool,
    ) -> Result<Lease<'a>, &'static str> {
        if !self.enabled.load(Ordering::Acquire) || req.app_id == 0 {
            return Ok(None);
        }
        let client = owner(state, conn)?;
        // Legacy embedded DPI hints have no output generation to authorize a
        // physical write. Native hosts use the acknowledged display_scale RPC.
        if req.host_dpi_scale_percent != 0 {
            return Err("display scale requires a current output");
        }
        let (uuid, current) = {
            let b = state.bootstrap.read().unwrap();
            let host = state.performance_options.load(Ordering::Acquire);
            let policy =
                opt::requested_policy(host, opt::requested(req.client_media_catalog.as_ref()));
            if host & desktop_media::DESKTOP != 0
                && desktop_media::launch_format(&b.capabilities, policy, req).is_none()
            {
                return Err("no shared desktop video format");
            }
            let app = b
                .apps
                .iter()
                .find(|a| a.app_id == req.app_id && !a.app_uuid.is_empty())
                .ok_or(NOT_AVAILABLE)?;
            (app.app_uuid.clone(), b.running_app_id == req.app_id)
        };
        let same_stream = current && client.media_session_id.load(Ordering::Acquire) != 0;
        // A lost StartSession reply or a transport replacement may cause the
        // controller to retry. Do not spawn a second instance on that retry.
        let retry = self.last.lock().unwrap().as_ref().is_some_and(|last| {
            last.owner == client.pubkey
                && last.uuid == uuid
                && (same_stream
                    || (!state.last_disconnect_was_graceful.load(Ordering::Acquire)
                        && last.time.elapsed() < Duration::from_secs(15)))
        });
        let id = if retry || uuid == "desktop-main" {
            0
        } else {
            req.app_id
        };
        let resize = if physical {
            [req.width, req.height, req.fps_x100]
        } else {
            [0; 3]
        };
        if physical && (req.width == 0 || req.height == 0) {
            return Err(MODE_UNSUPPORTED);
        }
        self.submit(state, client, id, uuid, resize).await
    }

    pub(crate) async fn reconfigure<'a>(
        &'a self,
        state: &VibeServerState,
        conn: &Connection,
        req: &ReconfigureSessionRequest,
    ) -> Result<Lease<'a>, &'static str> {
        if !self.enabled.load(Ordering::Acquire) {
            return Ok(None);
        }
        if req.host_dpi_scale_percent != 0 {
            return Err("display scale requires a current output");
        }
        if req.width == 0 && req.height == 0 {
            return Ok(None);
        }
        let client = owner(state, conn)?;
        if client.media_session_id.load(Ordering::Acquire) == 0 {
            return Err(NOT_AUTHORIZED);
        }
        if client.display_mode.load(Ordering::Acquire) & 255 != 3 {
            return Ok(None);
        }
        let plan = client.performance_plan.load(Ordering::Acquire);
        if !desktop_media::constrain_resize(state, plan, &mut req.clone()) {
            return Err(MODE_UNSUPPORTED);
        }
        let resize = {
            let b = state.bootstrap.read().unwrap();
            let w = if req.width == 0 {
                b.active_width
            } else {
                req.width
            };
            let h = if req.height == 0 {
                b.active_height
            } else {
                req.height
            };
            if (w, h) == (b.active_width, b.active_height) {
                return Ok(None);
            }
            let fps = if req.fps_x100 == 0 {
                b.active_fps_x100
            } else {
                req.fps_x100
            };
            if req.track_id != 0 || (plan & u64::from(opt::CENTER) != 0 && (w | h) & 1 != 0) {
                return Err(MODE_UNSUPPORTED);
            }
            [w, h, fps]
        };
        self.submit(state, client, 0, String::new(), resize).await
    }

    async fn submit<'a>(
        &'a self,
        state: &VibeServerState,
        client: Arc<ServerClient>,
        app_id: u32,
        uuid: String,
        resize: [u32; 3],
    ) -> Result<Lease<'a>, &'static str> {
        let guard = self
            .transaction
            .try_lock()
            .map_err(|_| "host action busy")?;
        if resize[0] == 0 && app_id == 0 {
            return Ok(Some(guard));
        }
        if resize[0] != 0 {
            if client.permissions(state) & PERM_INPUT == 0 {
                return Err(NOT_AUTHORIZED);
            }
            if !(320..=8192).contains(&resize[0]) || !(240..=8192).contains(&resize[1]) {
                return Err(MODE_UNSUPPORTED);
            }
        }
        let (reply, response) = oneshot::channel();
        let session = client.media_session_id.load(Ordering::Acquire);
        *self.request.lock().unwrap() = Some(Pending {
            client: client.clone(),
            session,
            app_id,
            uuid,
            resize,
            reply,
        });
        self.ready.store(true, Ordering::Release);
        let applied = tokio::select! {
            _ = client.conn.closed() => 0,
            result = tokio::time::timeout(Duration::from_millis(2200), response) =>
                result.ok().and_then(Result::ok).unwrap_or(0),
        };
        if applied != 1 {
            return Err(if app_id == 0 || applied == -1 {
                MODE_UNSUPPORTED
            } else {
                NOT_AVAILABLE
            });
        }
        let active = owner(state, &client.conn)?;
        if active.media_session_id.load(Ordering::Acquire) != session
            || (resize[0] != 0 && active.permissions(state) & PERM_INPUT == 0)
        {
            return Err(NOT_AUTHORIZED);
        }
        Ok(Some(guard))
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn vibe_server_enable_host_actions(handle: u64) -> i32 {
    ffi_catch!(-1, || {
        let Some(server) = get_server(handle) else {
            return -1;
        };
        server
            .state
            .host_actions
            .enabled
            .store(true, Ordering::Release);
        0
    })
}

type Apply = unsafe extern "C" fn(*mut c_void, u32, *const c_char, u32, u32, u32) -> i32;

/// # Safety
/// The context and callback are borrowed synchronously on the display owner.
/// The callback must not unwind or retain the app UUID. A zero ID only resizes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn vibe_server_pump_host_action(
    handle: u64,
    context: *mut c_void,
    apply: Option<Apply>,
) -> i32 {
    ffi_catch!(0, || {
        let (Some(server), Some(apply)) = (get_server(handle), apply) else {
            return 0;
        };
        let state = &server.state;
        let actions = &state.host_actions;
        if context.is_null() || !actions.ready.load(Ordering::Acquire) {
            return 0;
        }
        // The display owner must not restore a freshly applied physical mode
        // between the callback and publication of the authorized session ID.
        // Drop expired jobs without ever invoking the OS callback.
        if let Ok(_idle) = actions.transaction.try_lock() {
            actions.request.lock().unwrap().take();
            actions.ready.store(false, Ordering::Release);
            return 0;
        }
        let Some(job) = actions.request.lock().unwrap().take() else {
            return 1;
        };
        let [w, h, fps] = job.resize;
        let authorized = owner(state, &job.client.conn).is_ok_and(|live| {
            Arc::ptr_eq(&live, &job.client)
                && live.media_session_id.load(Ordering::Acquire) == job.session
                && (w == 0 || live.permissions(state) & PERM_INPUT != 0)
        });
        let valid_app = job.app_id == 0
            || state
                .bootstrap
                .read()
                .unwrap()
                .apps
                .iter()
                .any(|a| a.app_id == job.app_id && a.app_uuid == job.uuid);
        let applied = if authorized && valid_app && !job.reply.is_closed() {
            CString::new(job.uuid.as_str()).map_or(0, |uuid| unsafe {
                apply(context, job.app_id, uuid.as_ptr(), w, h, fps)
            })
        } else {
            0
        };
        if applied == 1 && job.app_id != 0 {
            *actions.last.lock().unwrap() = Some(Recent {
                owner: job.client.pubkey,
                uuid: job.uuid,
                time: Instant::now(),
            });
        }
        let _ = job.reply.send(applied);
        1
    })
}

use std::ffi::c_int;
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use dashmap::DashMap;
use easytier::common::global_ctx::GlobalCtxEvent;
use easytier::instance::factory::{NativeInstanceManager, native_instance_manager_with_runtime};

use crate::{
    android_diagnostics::{DIAG_LEVEL_ERROR, DIAG_LEVEL_INFO, DIAG_LEVEL_WARN, DIAGNOSTIC_RING},
    android_sanitize::LocalVipContext,
    pipe_endpoint::list_active_raw_pipes,
};

pub(crate) static INSTANCE_NAME_ID_MAP: LazyLock<DashMap<String, uuid::Uuid>> =
    LazyLock::new(DashMap::new);
pub(crate) static INSTANCE_LOCAL_VIP_MAP: LazyLock<DashMap<String, LocalVipContext>> =
    LazyLock::new(DashMap::new);
pub(crate) static INSTANCE_MANAGER: LazyLock<NativeInstanceManager> =
    LazyLock::new(|| native_instance_manager_with_runtime(FFI_HELPER_RUNTIME.handle().clone()));
pub(crate) static LIFECYCLE_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

pub(crate) static FFI_HELPER_RUNTIME: LazyLock<tokio::runtime::Runtime> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .thread_name("et-ffi-helper")
        .enable_all()
        .build()
        .expect("failed to initialize EasyTier FFI helper runtime")
});

pub(crate) fn ffi_helper_block_on<F, T>(fut: F) -> T
where
    F: std::future::Future<Output = T> + Send,
    T: Send,
{
    match tokio::runtime::Handle::try_current() {
        Ok(h) if h.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread => {
            tokio::task::block_in_place(|| FFI_HELPER_RUNTIME.block_on(fut))
        }
        Ok(_) => {
            std::thread::scope(|s| s.spawn(|| FFI_HELPER_RUNTIME.block_on(fut)).join().unwrap())
        }
        Err(_) => FFI_HELPER_RUNTIME.block_on(fut),
    }
}

static ROUTE_REFRESH_IN_FLIGHT: AtomicBool = AtomicBool::new(false);
static ROUTE_REFRESH_PENDING: AtomicBool = AtomicBool::new(false);
static ROUTE_REFRESH_EXEC_COUNT: AtomicU64 = AtomicU64::new(0);

struct RouteRefreshGuard;

impl Drop for RouteRefreshGuard {
    fn drop(&mut self) {
        ROUTE_REFRESH_IN_FLIGHT.store(false, Ordering::Release);
    }
}

pub fn refresh_network_routes_with_hook<F>(mut refresh_step: F) -> c_int
where
    F: FnMut(),
{
    if ROUTE_REFRESH_IN_FLIGHT
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        ROUTE_REFRESH_PENDING.store(true, Ordering::Release);
        return 0;
    }

    let _guard = RouteRefreshGuard;
    let mut passes = 0u32;
    loop {
        ROUTE_REFRESH_PENDING.store(false, Ordering::Release);
        refresh_step();
        ROUTE_REFRESH_EXEC_COUNT.fetch_add(1, Ordering::Relaxed);
        passes += 1;
        if !ROUTE_REFRESH_PENDING.swap(false, Ordering::AcqRel) || passes >= 4 {
            break;
        }
    }
    passes as c_int
}

pub fn refresh_network_routes_internal() -> c_int {
    refresh_network_routes_with_hook(|| {
        let observed_handle =
            vibe_quic_core::phys_net::current_android_active_network_handle();
        let active_mgr_count = INSTANCE_MANAGER.instance_ids().len();
        if active_mgr_count > 0 {
            let _ = ffi_helper_block_on(async {
                tokio::time::timeout(
                    Duration::from_millis(600),
                    INSTANCE_MANAGER.collect_network_infos(),
                )
                .await
            });
        }
        let pipes = list_active_raw_pipes();
        for pipe in &pipes {
            pipe.updates.network_changed();
            pipe.peer_manager().invalidate_stun_info();
            pipe.refresh_topology();
        }
        vibe_quic_core::peer_rendezvous::network_changed_preserving_fresh_handle(
            observed_handle,
        );
        DIAGNOSTIC_RING.push(
            DIAG_LEVEL_INFO,
            "INFO",
            "ffi",
            1105,
            "ET_ROUTES_REFRESHED",
            "refresh_network_routes",
            "",
            &format!(
                "Coalesced route/interface refresh completed across {} legacy instance(s) and {} raw pipe(s)",
                active_mgr_count,
                pipes.len()
            ),
        );
    })
}

pub fn route_refresh_exec_count() -> u64 {
    ROUTE_REFRESH_EXEC_COUNT.load(Ordering::Relaxed)
}

pub(crate) fn spawn_instance_event_watcher(
    inst_name: String,
    mut rx: tokio::sync::broadcast::Receiver<GlobalCtxEvent>,
) {
    FFI_HELPER_RUNTIME.spawn(async move {
        loop {
            match rx.recv().await {
                Ok(ev) => record_global_ctx_event(&inst_name, ev),
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                    DIAGNOSTIC_RING.push(
                        DIAG_LEVEL_WARN,
                        "WARN",
                        "event_bus",
                        2099,
                        "ET_EVENT_BUS_LAGGED",
                        "GlobalCtxEvent",
                        &inst_name,
                        &format!("GlobalCtxEvent subscriber lagged by {} events", skipped),
                    );
                }
            }
        }
    });
}

pub(crate) fn update_runtime_dhcp_vip(inst_name: &str, new_ip: Option<Ipv4Addr>) {
    INSTANCE_LOCAL_VIP_MAP
        .entry(inst_name.to_string())
        .and_modify(|ctx| ctx.runtime_v4 = new_ip)
        .or_insert_with(|| LocalVipContext {
            runtime_v4: new_ip,
            ..Default::default()
        });
}

fn record_global_ctx_event(inst_name: &str, event: GlobalCtxEvent) {
    match event {
        GlobalCtxEvent::TunDeviceError(err) => {
            DIAGNOSTIC_RING.push(
                DIAG_LEVEL_ERROR,
                "ERROR",
                "event_bus",
                2001,
                "ET_TUN_DEVICE_ERROR",
                "GlobalCtxEvent::TunDeviceError",
                inst_name,
                &format!("TunDeviceError: {}", err),
            );
        }
        GlobalCtxEvent::ListenerAddFailed(url, err) => {
            DIAGNOSTIC_RING.push(
                DIAG_LEVEL_ERROR,
                "ERROR",
                "event_bus",
                2002,
                "ET_LISTENER_ADD_FAILED",
                "GlobalCtxEvent::ListenerAddFailed",
                inst_name,
                &format!("ListenerAddFailed url={} err={}", url, err),
            );
        }
        GlobalCtxEvent::ListenerAcceptFailed(url, err) => {
            DIAGNOSTIC_RING.push(
                DIAG_LEVEL_WARN,
                "WARN",
                "event_bus",
                2003,
                "ET_LISTENER_ACCEPT_FAILED",
                "GlobalCtxEvent::ListenerAcceptFailed",
                inst_name,
                &format!("ListenerAcceptFailed url={} err={}", url, err),
            );
        }
        GlobalCtxEvent::ConnectError(dst, ip_ver, err) => {
            DIAGNOSTIC_RING.push(
                DIAG_LEVEL_WARN,
                "WARN",
                "event_bus",
                2004,
                "ET_CONNECT_ERROR",
                "GlobalCtxEvent::ConnectError",
                inst_name,
                &format!("ConnectError dst={} ip_ver={} err={}", dst, ip_ver, err),
            );
        }
        GlobalCtxEvent::ConnectionError(local, remote, err) => {
            DIAGNOSTIC_RING.push(
                DIAG_LEVEL_WARN,
                "WARN",
                "event_bus",
                2005,
                "ET_CONNECTION_ERROR",
                "GlobalCtxEvent::ConnectionError",
                inst_name,
                &format!(
                    "ConnectionError local={} remote={} err={}",
                    local, remote, err
                ),
            );
        }
        GlobalCtxEvent::DhcpIpv4Conflicted(ip) => {
            DIAGNOSTIC_RING.push(
                DIAG_LEVEL_WARN,
                "WARN",
                "event_bus",
                2006,
                "ET_DHCP_CONFLICT",
                "GlobalCtxEvent::DhcpIpv4Conflicted",
                inst_name,
                &format!("DhcpIpv4Conflicted ip={:?}", ip),
            );
        }
        GlobalCtxEvent::DhcpIpv4Changed(old_ip, new_ip) => {
            update_runtime_dhcp_vip(inst_name, new_ip.map(|inet| inet.address()));
            DIAGNOSTIC_RING.push(
                DIAG_LEVEL_INFO,
                "INFO",
                "event_bus",
                2101,
                "ET_DHCP_CHANGED",
                "GlobalCtxEvent::DhcpIpv4Changed",
                inst_name,
                &format!("DhcpIpv4Changed old={:?} new={:?}", old_ip, new_ip),
            );
        }
        GlobalCtxEvent::PeerAdded(peer_id) => {
            DIAGNOSTIC_RING.push(
                DIAG_LEVEL_INFO,
                "INFO",
                "event_bus",
                2102,
                "ET_PEER_ADDED",
                "GlobalCtxEvent::PeerAdded",
                inst_name,
                &format!("PeerAdded peer_id={}", peer_id),
            );
        }
        GlobalCtxEvent::PeerRemoved(peer_id) => {
            DIAGNOSTIC_RING.push(
                DIAG_LEVEL_INFO,
                "INFO",
                "event_bus",
                2103,
                "ET_PEER_REMOVED",
                "GlobalCtxEvent::PeerRemoved",
                inst_name,
                &format!("PeerRemoved peer_id={}", peer_id),
            );
        }
        GlobalCtxEvent::ListenerAdded(url) => {
            DIAGNOSTIC_RING.push(
                DIAG_LEVEL_INFO,
                "INFO",
                "event_bus",
                2104,
                "ET_LISTENER_ADDED",
                "GlobalCtxEvent::ListenerAdded",
                inst_name,
                &format!("ListenerAdded url={}", url),
            );
        }
        GlobalCtxEvent::PortForwardAdded(pf) => {
            DIAGNOSTIC_RING.push(
                DIAG_LEVEL_INFO,
                "INFO",
                "event_bus",
                2105,
                "ET_PORT_FORWARD_ADDED",
                "GlobalCtxEvent::PortForwardAdded",
                inst_name,
                &format!(
                    "PortForwardAdded proto={} bind={:?} dst={:?}",
                    pf.socket_type, pf.bind_addr, pf.dst_addr
                ),
            );
        }
        GlobalCtxEvent::ConfigPatched(_) => {
            DIAGNOSTIC_RING.push(
                DIAG_LEVEL_INFO,
                "INFO",
                "event_bus",
                2106,
                "ET_CONFIG_PATCHED",
                "GlobalCtxEvent::ConfigPatched",
                inst_name,
                "Live instance config patched",
            );
        }
        GlobalCtxEvent::UdpBroadcastRelayStartResult {
            capture_backend,
            error: Some(err),
        } => {
            DIAGNOSTIC_RING.push(
                DIAG_LEVEL_WARN,
                "WARN",
                "event_bus",
                2007,
                "ET_UDP_RELAY_ERROR",
                "GlobalCtxEvent::UdpBroadcastRelayStartResult",
                inst_name,
                &format!("backend={:?} err={}", capture_backend, err),
            );
        }
        _ => {}
    }
}

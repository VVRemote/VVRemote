use std::ffi::{CStr, c_char, c_int};
use std::net::Ipv4Addr;
use std::ptr;
use std::sync::atomic::Ordering;
use std::time::Duration;

use easytier::{
    common::config::{ConfigLoader as _, TomlConfigLoader},
    instance::factory::subscribe_native_instance_event,
    proto::common::CompressionAlgoPb,
};
use easytier_core::instance::manager::ConfigFileControl;

pub use crate::android_events::{
    refresh_network_routes_internal, refresh_network_routes_with_hook, route_refresh_exec_count,
};
use crate::{
    KeyValuePair,
    android_diagnostics::{
        DIAG_LEVEL_INFO, DIAG_LEVEL_WARN, DIAGNOSTIC_RING, MIN_DIAG_LEVEL, SecretRedactor,
        init_native_diagnostics_internal, make_safe_cstring, record_ffi_error,
    },
    android_events::{
        INSTANCE_LOCAL_VIP_MAP, INSTANCE_MANAGER, INSTANCE_NAME_ID_MAP, LIFECYCLE_LOCK,
        ffi_helper_block_on, spawn_instance_event_watcher, update_runtime_dhcp_vip,
    },
    android_sanitize::LocalVipContext,
    free_string,
    pipe_endpoint::{
        PeerPipeConfig, finish_stop_raw_pipe, list_active_raw_pipes, start_raw_pipe,
        take_raw_pipe_by_name, take_unretained_raw_pipes_by_name,
    },
};

pub(crate) unsafe fn set_tun_fd_internal(inst_name: *const c_char, fd: c_int) -> c_int {
    if inst_name.is_null() {
        record_ffi_error(
            1001,
            "ET_NULL_ARG",
            "set_tun_fd",
            "",
            "inst_name pointer is null",
        );
        return -1;
    }
    let inst_name = unsafe { CStr::from_ptr(inst_name).to_string_lossy().into_owned() };
    let Some(entry) = INSTANCE_NAME_ID_MAP.get(&inst_name) else {
        record_ffi_error(
            1004,
            "ET_INSTANCE_NOT_FOUND",
            "set_tun_fd",
            &inst_name,
            &format!("instance '{}' not found", inst_name),
        );
        return -1;
    };
    let inst_id = *entry.value();
    drop(entry);

    match INSTANCE_MANAGER.attach_tun_fd(inst_id, fd) {
        Ok(_) => 0,
        Err(e) => {
            record_ffi_error(
                1005,
                "ET_SET_TUN_FD_FAILED",
                "set_tun_fd",
                &inst_name,
                &format!("set_tun_fd failed: {}", e),
            );
            -1
        }
    }
}

pub(crate) fn enforce_headless_toml_overrides(cfg: &TomlConfigLoader) -> usize {
    let cleared_forwards = cfg.get_port_forwards().len();
    let peers = cfg.get_peers();
    let only_official = !peers.is_empty()
        && peers
            .iter()
            .all(|p| crate::pipe_config::official_domain_peer(p.uri.as_str()));
    let mut flags = cfg.get_flags();
    flags.no_tun = true;
    flags.use_smoltcp = false;
    flags.enable_kcp_proxy = false;
    flags.disable_kcp_input = true;
    flags.enable_quic_proxy = false;
    flags.disable_quic_input = true;
    flags.enable_exit_node = false;
    flags.disable_tcp_hole_punching = true;
    if only_official {
        flags.p2p_only = true;
        flags.disable_relay_data = true;
        flags.need_p2p = true;
        flags.disable_p2p = false;
    }
    if flags.data_compress_algo == 2 {
        flags.data_compress_algo = CompressionAlgoPb::None as i32;
    }
    cfg.set_flags(flags);
    cfg.set_port_forwards(Vec::new());
    cfg.clear_proxy_cidrs();
    cfg.set_socks5_portal(None);
    cleared_forwards
}

pub(crate) unsafe fn parse_config_internal(cfg_str: *const c_char) -> c_int {
    let _ = init_native_diagnostics_internal(MIN_DIAG_LEVEL.load(Ordering::Relaxed));
    if cfg_str.is_null() {
        record_ffi_error(
            1001,
            "ET_NULL_ARG",
            "parse_config",
            "",
            "cfg_str pointer is null",
        );
        return -1;
    }
    let cfg_str = unsafe { CStr::from_ptr(cfg_str).to_string_lossy().into_owned() };
    SecretRedactor::register_from_toml(&cfg_str);

    let trimmed = cfg_str.trim();
    if trimmed.starts_with('{') {
        return match serde_json::from_str::<PeerPipeConfig>(trimmed) {
            Ok(mut pipe_cfg) => match pipe_cfg.validate_and_sanitize() {
                Ok(_) => 0,
                Err(msg) => {
                    record_ffi_error(
                        1002,
                        "ET_CONFIG_PARSE_ERROR",
                        "parse_config",
                        &pipe_cfg.instance_name,
                        &msg,
                    );
                    -1
                }
            },
            Err(e) => {
                record_ffi_error(
                    1002,
                    "ET_CONFIG_PARSE_ERROR",
                    "parse_config",
                    "",
                    &format!("failed to parse PeerPipeConfig JSON: {}", e),
                );
                -1
            }
        };
    }

    match TomlConfigLoader::new_from_str(&cfg_str) {
        Ok(cfg) => {
            if let Some(sec) = cfg.get_network_identity().network_secret {
                SecretRedactor::register_literal_secret(&sec);
            }
            0
        }
        Err(e) => {
            record_ffi_error(
                1002,
                "ET_CONFIG_PARSE_ERROR",
                "parse_config",
                "",
                &format!("failed to parse config: {:?}", e),
            );
            -1
        }
    }
}

pub(crate) unsafe fn run_network_instance_internal(cfg_str: *const c_char) -> c_int {
    let _ = init_native_diagnostics_internal(MIN_DIAG_LEVEL.load(Ordering::Relaxed));
    if cfg_str.is_null() {
        record_ffi_error(
            1001,
            "ET_NULL_ARG",
            "run_network_instance",
            "",
            "cfg_str pointer is null",
        );
        return -1;
    }
    let cfg_str = unsafe { CStr::from_ptr(cfg_str).to_string_lossy().into_owned() };
    SecretRedactor::register_from_toml(&cfg_str);

    let trimmed = cfg_str.trim();
    if trimmed.starts_with('{') {
        let pipe_cfg = match serde_json::from_str::<PeerPipeConfig>(trimmed) {
            Ok(c) => c,
            Err(e) => {
                record_ffi_error(
                    1002,
                    "ET_CONFIG_PARSE_ERROR",
                    "run_network_instance",
                    "",
                    &format!("failed to parse PeerPipeConfig JSON: {}", e),
                );
                return -1;
            }
        };
        let inst_name = pipe_cfg.instance_name.trim().to_string();
        if !inst_name.is_empty() {
            let _lifecycle_guard = LIFECYCLE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
            if let Some((_, existing_id)) = INSTANCE_NAME_ID_MAP.remove(&inst_name) {
                let _ =
                    ffi_helper_block_on(INSTANCE_MANAGER.delete_network_instances([existing_id]));
                INSTANCE_LOCAL_VIP_MAP.remove(&inst_name);
            }
        }
        return match start_raw_pipe(pipe_cfg) {
            Ok(_) => 0,
            Err(msg) => {
                record_ffi_error(
                    1006,
                    "ET_INSTANCE_START_FAILED",
                    "run_network_instance",
                    &inst_name,
                    &msg,
                );
                -1
            }
        };
    }

    let cfg = match TomlConfigLoader::new_from_str(&cfg_str) {
        Ok(cfg) => {
            if let Some(sec) = cfg.get_network_identity().network_secret {
                SecretRedactor::register_literal_secret(&sec);
            }
            cfg
        }
        Err(e) => {
            record_ffi_error(
                1002,
                "ET_CONFIG_PARSE_ERROR",
                "run_network_instance",
                "",
                &format!("failed to parse config: {:?}", e),
            );
            return -1;
        }
    };

    let inst_name = cfg.get_inst_name();
    let target_id = cfg.get_id();
    let cleared_forwards = enforce_headless_toml_overrides(&cfg);
    let vip_ctx = LocalVipContext::from_config(&cfg, None);

    // ARCH-R2-02: Detach old pipe & instance under LIFECYCLE_LOCK, then drop the lock BEFORE
    // calling `finish_stop_raw_pipe` (`worker.join()`) or `std::thread::sleep(35ms)`!
    let (detached_pipe, evicted_running) = {
        let _lifecycle_guard = LIFECYCLE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let detached = take_raw_pipe_by_name(&inst_name);
        let mut was_running_any = false;
        if let Some(existing_entry) = INSTANCE_NAME_ID_MAP.get(&inst_name) {
            let existing_id = *existing_entry.value();
            drop(existing_entry);
            let was_running = INSTANCE_MANAGER
                .instance(existing_id)
                .is_some_and(|i| i.is_ready());
            let _ = ffi_helper_block_on(INSTANCE_MANAGER.delete_network_instances([existing_id]));
            INSTANCE_NAME_ID_MAP.remove(&inst_name);
            INSTANCE_LOCAL_VIP_MAP.remove(&inst_name);
            was_running_any = was_running;
            DIAGNOSTIC_RING.push(
                DIAG_LEVEL_INFO,
                "INFO",
                "ffi",
                1101,
                if was_running {
                    "ET_INSTANCE_REPLACED"
                } else {
                    "ET_ZOMBIE_EVICTED"
                },
                "run_network_instance",
                &inst_name,
                &format!(
                    "{} instance '{}' ({}) after config validation",
                    if was_running {
                        "Atomically replaced running"
                    } else {
                        "Evicted stopped"
                    },
                    inst_name,
                    existing_id
                ),
            );
        }
        if INSTANCE_MANAGER
            .instance(target_id)
            .is_some_and(|i| i.is_ready())
        {
            was_running_any = true;
        }
        let _ = ffi_helper_block_on(INSTANCE_MANAGER.delete_network_instances([target_id]));
        (detached, was_running_any)
    };

    if let Some(pipe) = detached_pipe {
        finish_stop_raw_pipe(pipe);
    }
    if evicted_running {
        std::thread::sleep(Duration::from_millis(35));
    }

    let _lifecycle_guard = LIFECYCLE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let toml_relay_rules: Vec<(String, bool)> = {
        let f = cfg.get_flags();
        let allow_custom = !f.p2p_only && !f.disable_relay_data;
        cfg.get_peers()
            .into_iter()
            .map(|p| {
                let u = p.uri.to_string();
                let allow = allow_custom && !crate::pipe_config::official_domain_peer(&u);
                (u, allow)
            })
            .collect()
    };
    let instance_id =
        match INSTANCE_MANAGER.run_network_instance(cfg, ConfigFileControl::STATIC_CONFIG) {
            Ok(id) => id,
            Err(e) => {
                record_ffi_error(
                    1006,
                    "ET_INSTANCE_START_FAILED",
                    "run_network_instance",
                    &inst_name,
                    &format!("failed to start instance: {:?}", e),
                );
                return -1;
            }
        };
    if let Some(inst) = INSTANCE_MANAGER.instance(instance_id) {
        inst.peer_manager()
            .set_vv_relay_permissions(&toml_relay_rules);
    }

    INSTANCE_LOCAL_VIP_MAP.insert(inst_name.clone(), vip_ctx);
    if let Some(rx) = INSTANCE_MANAGER
        .instance(instance_id)
        .and_then(|inst| subscribe_native_instance_event(&inst))
    {
        spawn_instance_event_watcher(inst_name.clone(), rx);
    }

    INSTANCE_NAME_ID_MAP.insert(inst_name.clone(), instance_id);
    DIAGNOSTIC_RING.push(
        DIAG_LEVEL_INFO,
        "INFO",
        "ffi",
        1100,
        "ET_INSTANCE_STARTED",
        "run_network_instance",
        &inst_name,
        &format!(
            "Started headless EasyTier instance '{}' ({}, cleared_port_forwards={})",
            inst_name, instance_id, cleared_forwards
        ),
    );
    0
}

pub(crate) unsafe fn retain_network_instance_internal(
    inst_names: *const *const c_char,
    length: usize,
) -> c_int {
    let max_items = (isize::MAX as usize) / std::mem::size_of::<*const c_char>();
    if length > 0 && (inst_names.is_null() || length > max_items) {
        record_ffi_error(
            1001,
            "ET_INVALID_SLICE",
            "retain_network_instance",
            "",
            "inst_names pointer is null or length exceeds isize::MAX",
        );
        return -1;
    }
    let mut names = Vec::new();
    if length > 0 && !inst_names.is_null() {
        let raw_slice = unsafe { std::slice::from_raw_parts(inst_names, length) };
        names.reserve(length);
        for &ptr_item in raw_slice {
            if !ptr_item.is_null() {
                let s = unsafe { CStr::from_ptr(ptr_item).to_string_lossy().into_owned() };
                names.push(s);
            }
        }
    }

    // Detach unretained raw pipes & retain instances under LIFECYCLE_LOCK, then join workers outside lock:
    let (detached_pipes, rc) = {
        let _lifecycle_guard = LIFECYCLE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let detached = take_unretained_raw_pipes_by_name(&names);
        if names.is_empty() {
            if let Err(e) = ffi_helper_block_on(INSTANCE_MANAGER.retain_network_instances(&[])) {
                record_ffi_error(
                    1007,
                    "ET_INSTANCE_RETAIN_FAILED",
                    "retain_network_instance",
                    "",
                    &format!("failed to retain instances: {:?}", e),
                );
                (detached, -1)
            } else {
                INSTANCE_NAME_ID_MAP.clear();
                INSTANCE_LOCAL_VIP_MAP.clear();
                DIAGNOSTIC_RING.push(
                    DIAG_LEVEL_INFO,
                    "INFO",
                    "ffi",
                    1102,
                    "ET_INSTANCES_STOPPED",
                    "retain_network_instance",
                    "",
                    "All EasyTier instances and raw pipes stopped",
                );
                (detached, 0)
            }
        } else {
            let inst_ids: Vec<uuid::Uuid> = names
                .iter()
                .filter_map(|name| INSTANCE_NAME_ID_MAP.get(name).map(|id| *id))
                .collect();
            if let Err(e) =
                ffi_helper_block_on(INSTANCE_MANAGER.retain_network_instances(&inst_ids))
            {
                record_ffi_error(
                    1007,
                    "ET_INSTANCE_RETAIN_FAILED",
                    "retain_network_instance",
                    "",
                    &format!("failed to retain instances: {:?}", e),
                );
                (detached, -1)
            } else {
                INSTANCE_NAME_ID_MAP.retain(|k, _| names.contains(k));
                INSTANCE_LOCAL_VIP_MAP.retain(|k, _| names.contains(k));
                (detached, 0)
            }
        }
    };

    for pipe in detached_pipes {
        finish_stop_raw_pipe(pipe);
    }
    rc
}

pub(crate) unsafe fn collect_network_infos_internal(
    infos: *mut KeyValuePair,
    max_length: usize,
) -> c_int {
    if max_length == 0 {
        return 0;
    }
    let max_items = (isize::MAX as usize) / std::mem::size_of::<KeyValuePair>();
    if infos.is_null() || max_length > max_items {
        record_ffi_error(
            1001,
            "ET_NULL_ARG",
            "collect_network_infos",
            "",
            "infos buffer pointer is null or max_length exceeds isize::MAX",
        );
        return -1;
    }

    let infos = unsafe { std::slice::from_raw_parts_mut(infos, max_length) };
    let mut index = 0usize;

    if !INSTANCE_MANAGER.instance_ids().is_empty() {
        let collected_infos = match ffi_helper_block_on(async {
            tokio::time::timeout(
                Duration::from_millis(1200),
                INSTANCE_MANAGER.collect_network_infos(),
            )
            .await
        }) {
            Ok(Ok(map)) => map,
            Ok(Err(e)) => {
                record_ffi_error(
                    1009,
                    "ET_COLLECT_INFOS_FAILED",
                    "collect_network_infos",
                    "",
                    &format!("failed to collect network infos: {:?}", e),
                );
                return -1;
            }
            Err(_) => {
                record_ffi_error(
                    1009,
                    "ET_COLLECT_INFOS_TIMEOUT",
                    "collect_network_infos",
                    "",
                    "collect_network_infos timed out after 1200ms",
                );
                return -1;
            }
        };

        for (instance_id, value) in collected_infos.iter() {
            if index >= max_length {
                break;
            }
            let Some(key) = INSTANCE_MANAGER
                .instance(*instance_id)
                .map(|inst| inst.instance_name().to_owned())
            else {
                continue;
            };
            if let Some(my_info) = value.my_node_info.as_ref()
                && let Some(vip) = my_info.virtual_ipv4
                && let Some(addr_pb) = vip.address
            {
                update_runtime_dhcp_vip(&key, Some(Ipv4Addr::from(addr_pb.addr)));
            }
            let value_json = match serde_json::to_string(value) {
                Ok(v) => SecretRedactor::redact(&v),
                Err(e) => {
                    for item in infos.iter_mut().take(index) {
                        free_string(item.key);
                        free_string(item.value);
                        item.key = ptr::null();
                        item.value = ptr::null();
                    }
                    record_ffi_error(
                        1010,
                        "ET_SERIALIZE_INFO_FAILED",
                        "collect_network_infos",
                        &key,
                        &format!("failed to serialize instance info: {}", e),
                    );
                    return -1;
                }
            };

            infos[index] = KeyValuePair {
                key: make_safe_cstring(&key).into_raw(),
                value: make_safe_cstring(&value_json).into_raw(),
            };
            index += 1;
        }
    }

    for pipe in list_active_raw_pipes() {
        if index >= max_length {
            break;
        }
        let report = pipe.status_report();
        if let Ok(json) = serde_json::to_string(&report) {
            let redacted = SecretRedactor::redact(&json);
            infos[index] = KeyValuePair {
                key: make_safe_cstring(pipe.instance_name()).into_raw(),
                value: make_safe_cstring(&redacted).into_raw(),
            };
            index += 1;
        }
    }

    index as c_int
}

pub(crate) unsafe fn patch_port_forwards_internal(
    inst_name: *const c_char,
    rules_json: *const c_char,
) -> c_int {
    if inst_name.is_null() || rules_json.is_null() {
        record_ffi_error(
            1001,
            "ET_NULL_ARG",
            "patch_port_forwards",
            "",
            "inst_name or rules_json pointer is null",
        );
        return -1;
    }
    let inst_name_str = unsafe { CStr::from_ptr(inst_name).to_string_lossy().into_owned() };
    DIAGNOSTIC_RING.push(
        DIAG_LEVEL_WARN,
        "WARN",
        "ffi",
        1120,
        "ET_PORT_FORWARDS_DISABLED",
        "patch_port_forwards",
        &inst_name_str,
        "Rejected patch_port_forwards: dynamic port-forward injection is disabled in VSP/1 v1.2 headless raw-pipe mode",
    );
    -2
}

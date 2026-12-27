#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--version")) {
        println!("VV Remote {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--prepare-host-update"))
    {
        let ok = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map(|rt| {
                rt.block_on(async {
                    use vibe_desktop_lib::host_ipc_client::{
                        HostIpcClient, default_local_ipc_endpoint_path,
                    };
                    let ipc = HostIpcClient::new(default_local_ipc_endpoint_path());
                    tokio::time::timeout(
                        std::time::Duration::from_millis(1200),
                        ipc.call_raw_ipc("host.prepare_update", serde_json::json!({})),
                    )
                    .await
                    .is_ok_and(|r| r.is_ok())
                })
            })
            .unwrap_or(false);
        std::process::exit(if ok { 0 } else { 1 });
    }
    #[cfg(feature = "desktop-shell")]
    vibe_desktop_lib::run_desktop_daemon();

    #[cfg(not(feature = "desktop-shell"))]
    println!("vv-remote built in headless library verification mode");
}

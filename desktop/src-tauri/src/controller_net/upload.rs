use super::format_byte_size_label;
use crate::file_session_pool::{FileSessionError, FileSessionPool};
use crate::ui_error::{UiErrorPayload, map_transfer_error};
use serde_json::{Value, json};
use std::path::Path;
use std::time::{Duration, Instant};
use tokio::sync::watch;
use vibe_quic_core::crypto_pair::{VibeIdentity, hex_decode_32};
use vibe_quic_core::file_transfer::{TRANSFER_CANCELLED, upload_with_cancellation};

pub async fn upload_file_to_remote_host(
    endpoint: &str,
    pinned_ed25519_hex: &str,
    source_path: &str,
    controller_identity: &VibeIdentity,
    pool: &FileSessionPool,
    mut cancel: watch::Receiver<bool>,
    progress: &(dyn Fn(u64, u64) + Sync),
) -> Result<Value, UiErrorPayload> {
    let path = Path::new(source_path);
    let cancelled = || Ok(json!({"ok": false, "cancelled": true}));
    let prepare = async {
        let meta = tokio::fs::symlink_metadata(path).await.map_err(|e| {
            UiErrorPayload::with_params_and_detail(
                "transfer.sourceUnreadable",
                vec![source_path.to_string()],
                e.to_string(),
            )
        })?;
        if meta.file_type().is_symlink() {
            return Err(UiErrorPayload::new("transfer.symlinkUnsupported"));
        }
        if !meta.is_file() && !meta.is_dir() {
            return Err(UiErrorPayload::with_params(
                "transfer.notRegularFile",
                vec![source_path.to_string()],
            ));
        }
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("upload")
            .to_string();

        let pk = hex_decode_32(pinned_ed25519_hex)
            .map_err(|_| UiErrorPayload::new("transfer.pairFirst"))?;
        let pooled = pool
            .acquire_session(
                endpoint,
                pinned_ed25519_hex,
                pk,
                controller_identity,
                Duration::from_millis(3500),
            )
            .await
            .map_err(|err| match err {
                FileSessionError::Pairing => UiErrorPayload::new("transfer.pairFirst"),
                FileSessionError::Resolve(detail) => UiErrorPayload::with_params_and_detail(
                    "transfer.resolveFailed",
                    vec![endpoint.to_string()],
                    detail,
                ),
                FileSessionError::Timeout => {
                    UiErrorPayload::with_params("transfer.timeout", vec![endpoint.to_string()])
                }
                FileSessionError::Transport(detail) => map_transfer_error(detail),
            })?;

        Ok::<_, UiErrorPayload>((meta, file_name, pooled))
    };
    let (meta, file_name, pooled) = tokio::select! {
        biased;
        _ = cancel.changed() => return cancelled(),
        result = prepare => result?,
    };
    let started = Instant::now();
    // Keep the upload future alive after cancellation so the protocol can
    // abort the active part and wait for the host's acknowledgement.
    let mut wake = cancel.clone();
    let result = upload_with_cancellation(
        &pooled.session.connection,
        pooled.session.pacing.clone(),
        path,
        "",
        &|done, total| {
            if *cancel.borrow() {
                return 1;
            }
            progress(done, total);
            i32::from(*cancel.borrow())
        },
        async move {
            if !*wake.borrow() {
                let _ = wake.changed().await;
            }
        },
    )
    .await;
    let (total_bytes, file_count, _) = match result {
        Ok(committed) => committed,
        Err(err) if err == TRANSFER_CANCELLED => return cancelled(),
        Err(err) => {
            // A lost commit acknowledgement can mean the host already saved
            // the file. Evict closed sessions without replaying writes.
            if pooled.session.connection.close_reason().is_some() {
                pool.evict_if_same(&pooled.key, &pooled.session);
            }
            return Err(map_transfer_error(err));
        }
    };

    let elapsed_sec = started.elapsed().as_secs_f64().max(0.001);
    let mbps = ((total_bytes as f64) / (1024.0 * 1024.0)) / elapsed_sec;
    let size_label = if meta.is_dir() {
        crate::ui_language::item_count(format_byte_size_label(total_bytes), &file_count)
    } else {
        format_byte_size_label(total_bytes)
    };

    Ok(json!({
        "ok": true,
        "file_name": file_name,
        "bytes_sent": total_bytes,
        "size_label": size_label,
        "throughput_mb_s": (mbps * 10.0).round() / 10.0,
    }))
}

#[cfg(test)]
#[tokio::test]
async fn cancellation_before_open_skips_metadata_and_connection() {
    let identity = VibeIdentity::generate("upload-cancel").unwrap();
    let pool = FileSessionPool::default();
    let (tx, cancel) = watch::channel(false);
    tx.send(true).unwrap();
    let response =
        upload_file_to_remote_host("", "", "", &identity, &pool, cancel, &|_, _| unreachable!())
            .await
            .unwrap();
    assert_eq!(response["cancelled"], true);
    assert_eq!(pool.connect_count(), 0);
}

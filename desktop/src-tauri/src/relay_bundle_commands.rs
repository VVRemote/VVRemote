#[cfg(feature = "desktop-shell")]
#[tauri::command]
pub async fn encode_relay_bundle(
    payload: vibe_quic_core::relay_bundle::RelayBundlePayload,
    passphrase: String,
) -> Result<String, String> {
    tokio::task::spawn_blocking(move || {
        vibe_quic_core::relay_bundle::encode_relay_bundle(&payload, &passphrase)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(feature = "desktop-shell")]
#[tauri::command]
pub async fn decode_relay_bundle(
    bundle: String,
    passphrase: String,
) -> Result<vibe_quic_core::relay_bundle::RelayBundlePayload, String> {
    tokio::task::spawn_blocking(move || {
        vibe_quic_core::relay_bundle::decode_relay_bundle(&bundle, &passphrase)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

//! Client-side Zero-MITM CPace PAKE & Pinned Enrollment URI Pairing (`vibe-pair/1`).

use std::net::SocketAddr;
use std::sync::Arc;

use prost::Message;
use quinn::{ClientConfig, Endpoint, VarInt, default_runtime};
use rustls::pki_types::ServerName;

use crate::client::VibeQuicClient;
use crate::congestion::{
    KeepAliveTier, SharedGccPacingHandle, build_vsp_endpoint_config, build_vsp_transport_config,
};
use crate::crypto_pair::{
    PinnedServerCertVerifier, VibeIdentity, constant_time_eq_32, derive_exporter_pair_punch_secret,
    export_pairing_ekm, generate_nonce_16, ring_crypto_provider,
};
use crate::pake_pair::{CpacePakeState, EnrollmentUri};
use crate::protocol::{
    ALPN_VIBE_PAIR, FRAME_PAIR_CHALLENGE, FRAME_PAIR_COMPLETE, FRAME_PAIR_CONFIRM,
    FRAME_PAIR_REQUEST, PERM_ALL_DEFAULT, PairChallenge, PairComplete, PairConfirm, PairRequest,
    VibeError, read_control_frame_raw, write_control_frame,
};
use crate::transport::{
    VibeHybridUdpSocket, classify_path_mtu, decode_stateless_tunnel_ula, default_client_tunnel,
    encode_stateless_tunnel_ula,
};

impl VibeQuicClient {
    pub async fn pair_with_enrollment_uri(
        enrollment_uri: &str,
        client_identity: &VibeIdentity,
        device_uuid: &str,
        device_name: &str,
    ) -> Result<[u8; 32], String> {
        let (pk, _) = Self::pair_with_enrollment_uri_resolved(
            enrollment_uri,
            client_identity,
            device_uuid,
            device_name,
        )
        .await?;
        Ok(pk)
    }

    pub async fn pair_with_enrollment_uri_resolved(
        enrollment_uri: &str,
        client_identity: &VibeIdentity,
        device_uuid: &str,
        device_name: &str,
    ) -> Result<([u8; 32], SocketAddr), String> {
        Self::pair_uri_on_network(
            enrollment_uri,
            client_identity,
            device_uuid,
            device_name,
            None,
        )
        .await
    }

    pub(crate) async fn pair_uri_on_network(
        enrollment_uri: &str,
        client_identity: &VibeIdentity,
        device_uuid: &str,
        device_name: &str,
        network: Option<u64>,
    ) -> Result<([u8; 32], SocketAddr), String> {
        let parsed = EnrollmentUri::parse(enrollment_uri)?;
        let server_addr: SocketAddr =
            crate::phys_net::resolve_first_endpoint_addr(&parsed.host_addr)
                .map_err(|e| format!("invalid host endpoint in enrollment URI: {}", e))?;
        let tun_peers: Vec<u32> = default_client_tunnel()
            .filter(|tun| {
                decode_stateless_tunnel_ula(server_addr).is_none()
                    && tun.resolve_virtual_ip(server_addr.ip()).is_none()
            })
            .map(|tun| tun.reachable_peers())
            .unwrap_or_default();

        let primary_res = if !tun_peers.is_empty() {
            match tokio::time::timeout(
                std::time::Duration::from_millis(1800),
                Self::pair_on_network(
                    server_addr,
                    client_identity,
                    device_uuid,
                    device_name,
                    &parsed.secret_token,
                    Some(parsed.pinned_server_ed25519),
                    network,
                ),
            )
            .await
            {
                Ok(res) => res,
                Err(_) => Err("QUIC direct pairing timed out before tunnel fallback".to_string()),
            }
        } else {
            Self::pair_on_network(
                server_addr,
                client_identity,
                device_uuid,
                device_name,
                &parsed.secret_token,
                Some(parsed.pinned_server_ed25519),
                network,
            )
            .await
        };

        match primary_res {
            Ok(pk) => Ok((pk, server_addr)),
            // An authenticated answer is final. Only a transport failure can
            // justify trying a different route to the same pinned host.
            Err(primary_err)
                if !tun_peers.is_empty()
                    && primary_err.starts_with("QUIC ")
                    && !primary_err.contains("(409)")
                    && !primary_err.contains("pairing-busy")
                    && !crate::ffi_abr::is_connect_error_security_rejection(&primary_err) =>
            {
                for peer_id in tun_peers {
                    let ula_addr = encode_stateless_tunnel_ula(peer_id, 1);
                    if let Ok(Ok(pk)) = tokio::time::timeout(
                        std::time::Duration::from_millis(2600),
                        Self::pair_with_server_ex(
                            ula_addr,
                            client_identity,
                            device_uuid,
                            device_name,
                            &parsed.secret_token,
                            Some(parsed.pinned_server_ed25519),
                        ),
                    )
                    .await
                    {
                        return Ok((pk, ula_addr));
                    }
                }
                Err(primary_err)
            }
            Err(e) => Err(e),
        }
    }

    pub async fn pair_with_server(
        server_addr: SocketAddr,
        client_identity: &VibeIdentity,
        device_uuid: &str,
        device_name: &str,
        token_or_pin: &str,
    ) -> Result<[u8; 32], String> {
        Self::pair_with_server_ex(
            server_addr,
            client_identity,
            device_uuid,
            device_name,
            token_or_pin,
            None,
        )
        .await
    }

    pub async fn pair_with_server_ex(
        server_addr: SocketAddr,
        client_identity: &VibeIdentity,
        device_uuid: &str,
        device_name: &str,
        token_or_pin: &str,
        expected_server_ed25519: Option<[u8; 32]>,
    ) -> Result<[u8; 32], String> {
        Self::pair_on_network(
            server_addr,
            client_identity,
            device_uuid,
            device_name,
            token_or_pin,
            expected_server_ed25519,
            None,
        )
        .await
    }

    pub(crate) async fn pair_on_network(
        server_addr: SocketAddr,
        client_identity: &VibeIdentity,
        device_uuid: &str,
        device_name: &str,
        token_or_pin: &str,
        expected_server_ed25519: Option<[u8; 32]>,
        network: Option<u64>,
    ) -> Result<[u8; 32], String> {
        if expected_server_ed25519
            .is_some_and(|exp| constant_time_eq_32(&client_identity.ed25519_pubkey, &exp))
        {
            return Err(VibeError::SelfLoopbackForbidden.to_string());
        }
        let verifier = Arc::new(
            PinnedServerCertVerifier::new_optional_pinned(expected_server_ed25519)
                .with_forbidden_self_ed25519(client_identity.ed25519_pubkey),
        );
        let obs_der = verifier.observed_server_der.clone();
        let obs_ed = verifier.observed_server_ed25519.clone();

        let mut tls_client = rustls::ClientConfig::builder_with_provider(ring_crypto_provider())
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map_err(|e| e.to_string())?
            .dangerous()
            .with_custom_certificate_verifier(verifier)
            .with_client_auth_cert(client_identity.cert_chain(), client_identity.private_key())
            .map_err(|e| e.to_string())?;
        tls_client.alpn_protocols = vec![ALPN_VIBE_PAIR.to_vec()];
        tls_client.enable_early_data = false;

        let pacing = Arc::new(SharedGccPacingHandle::new(10_000));
        let bind_any: SocketAddr = if server_addr.is_ipv6() {
            "[::]:0".parse().unwrap()
        } else {
            "0.0.0.0:0".parse().unwrap()
        };
        let hybrid_sock = VibeHybridUdpSocket::bind_on_network(bind_any, 2, None, network)
            .map_err(|e| format!("QUIC pairing endpoint unavailable: {e}"))?;
        hybrid_sock.set_client_canonical_remote(Some(server_addr));
        let route_value = token_or_pin.strip_prefix("wait:").unwrap_or(token_or_pin);
        let short_pin = route_value.len() == 6 && route_value.bytes().all(|b| b.is_ascii_digit());
        let (outbound, via_socks5) = crate::controller_route::ControllerRoute::current()?
            .socket(hybrid_sock, server_addr, short_pin)
            .await?;
        let mtu_class = if via_socks5 {
            crate::congestion::PathMtuClass::OverlayTunnel
        } else {
            classify_path_mtu(server_addr)
        };
        let quic_crypto = quinn::crypto::rustls::QuicClientConfig::try_from(tls_client)
            .map_err(|e| e.to_string())?;
        let mut client_cfg = ClientConfig::new(Arc::new(quic_crypto));
        client_cfg.transport_config(build_vsp_transport_config(
            mtu_class,
            KeepAliveTier::ActiveStream,
            pacing,
        ));

        let runtime =
            default_runtime().ok_or_else(|| "no active tokio runtime for client".to_string())?;
        let mut ep = Endpoint::new_with_abstract_socket(
            build_vsp_endpoint_config(mtu_class),
            None,
            outbound,
            runtime,
        )
        .map_err(|e| e.to_string())?;
        ep.set_default_client_config(client_cfg);

        let server_name = ServerName::try_from("vibe.local").unwrap();
        let conn = ep
            .connect(server_addr, server_name.to_str().as_ref())
            .map_err(|e| e.to_string())?
            .await
            .map_err(|e| format!("QUIC pairing connect failed: {}", e))?;

        let server_der = obs_der
            .read()
            .unwrap()
            .clone()
            .ok_or_else(|| "missing server certificate DER".to_string())?;
        let server_ed25519 = obs_ed
            .read()
            .unwrap()
            .ok_or_else(|| "missing server Ed25519 public key".to_string())?;
        if constant_time_eq_32(&client_identity.ed25519_pubkey, &server_ed25519) {
            conn.close(VarInt::from_u32(409), b"self-loopback-forbidden");
            return Err(VibeError::SelfLoopbackForbidden.to_string());
        }

        let (raw_secret, wait_for_host_pin) = match token_or_pin.trim().strip_prefix("wait:") {
            Some(rest) => (rest.trim(), true),
            None => (token_or_pin.trim(), false),
        };
        let clean_secret: String =
            if raw_secret.len() < crate::pake_pair::MIN_HIGH_ENTROPY_TOKEN_LEN {
                raw_secret
                    .chars()
                    .filter(|c| !c.is_whitespace() && *c != '-')
                    .collect()
            } else {
                raw_secret.to_string()
            };
        if clean_secret.is_empty() {
            return Err("empty pairing PIN or enrollment token".to_string());
        }

        let (mut send, mut recv) = conn.open_bi().await.map_err(|e| e.to_string())?;
        let client_nonce = generate_nonce_16()?;
        let pair_req = PairRequest {
            device_uuid: device_uuid.to_string(),
            device_name: device_name.to_string(),
            client_nonce: client_nonce.to_vec(),
            ed25519_pubkey: client_identity.ed25519_pubkey.to_vec(),
            requested_permissions: PERM_ALL_DEFAULT,
            use_enrollment_token: clean_secret.len()
                >= crate::pake_pair::MIN_HIGH_ENTROPY_TOKEN_LEN,
            wait_for_host_pin,
        };
        write_control_frame(&mut send, FRAME_PAIR_REQUEST, &pair_req).await?;

        let (ft, raw) = read_control_frame_raw(&mut recv).await?;
        if ft == FRAME_PAIR_COMPLETE {
            let early_fail = PairComplete::decode(raw).map_err(|e| e.to_string())?;
            conn.close(VarInt::from_u32(0), b"pair-rejected");
            return Err(format!("pairing rejected: {}", early_fail.error_message));
        }
        if ft != FRAME_PAIR_CHALLENGE {
            return Err("unexpected frame instead of PairChallenge".to_string());
        }
        let challenge = PairChallenge::decode(raw).map_err(|e| e.to_string())?;

        let ekm = export_pairing_ekm(&conn, &client_identity.cert_der, &server_der)?;
        let client_pake =
            CpacePakeState::start(&clean_secret, &ekm, &client_nonce, &challenge.server_nonce)?;
        let (client_mac, expected_server_mac) =
            client_pake.finish(&challenge.cpace_public_element, true)?;

        let confirm = PairConfirm {
            client_mac: client_mac.to_vec(),
            cpace_public_element: client_pake.public_element.to_vec(),
        };
        write_control_frame(&mut send, FRAME_PAIR_CONFIRM, &confirm).await?;

        let (ft2, raw2) = read_control_frame_raw(&mut recv).await?;
        if ft2 != FRAME_PAIR_COMPLETE {
            return Err("unexpected frame instead of PairComplete".to_string());
        }
        let complete = PairComplete::decode(raw2).map_err(|e| e.to_string())?;
        let _ = send.finish();
        conn.close(VarInt::from_u32(0), b"pair-done");

        if !complete.paired {
            return Err(format!("pairing rejected: {}", complete.error_message));
        }
        if !constant_time_eq_32(&complete.server_mac, &expected_server_mac) {
            return Err("server CPace PAKE MAC verification failed (potential MITM)".to_string());
        }
        if let Some(sec) = client_identity.derive_static_pair_punch_secret(&server_ed25519) {
            crate::stun_mux::register_client_pair_punch_secret(
                Some(server_addr),
                server_ed25519,
                sec,
            );
        }
        crate::stun_mux::register_client_pair_punch_secret(
            Some(server_addr),
            server_ed25519,
            derive_exporter_pair_punch_secret(&ekm),
        );
        Ok(server_ed25519)
    }
}

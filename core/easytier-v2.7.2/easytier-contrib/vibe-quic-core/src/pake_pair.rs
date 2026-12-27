//! MITM-Immune Pairing Cryptography for `vibe-pair/1`:
//! 1. **Ristretto255 CPace Balanced PAKE** (RFC-draft-irtf-cfrg-cpace / SPAKE2-class) bound to
//!    each connection's TLS 1.3 Exporter (`ekm`): even a 4-digit short PIN (`"1234"`) yields zero
//!    offline brute-force oracle to an Active MITM holding two TLS sessions (`ekm_A != ekm_B`),
//!    and a single failed online guess atomically burns short PINs (`< 32` chars).
//! 2. **Pinned-Fingerprint Out-of-Band Enrollment URI** (`vsp://pair?host=<addr>&fp=<64-hex>&token=<128b>`):
//!    pins the server's `Ed25519` public key during the TLS 1.3 handshake itself (zero TOFU).
//! 3. **LAN / Private-Overlay Source IP Gate (`VspSyntheticFirewallPolicy::is_lan_or_overlay_ip`)**:
//!    short PINs (`< 16` chars) are rejected from untrusted public WAN source IPs unless
//!    `allow_wan_short_pin` is explicitly enabled.

use std::net::SocketAddr;

use curve25519_dalek::ristretto::{CompressedRistretto, RistrettoPoint};
use curve25519_dalek::scalar::Scalar;
use ring::hmac;
use ring::rand::{SecureRandom, SystemRandom};
use sha2::{Digest, Sha512};
use url::Url;

use crate::crypto_pair::{hex_decode_32, hex_encode};
use crate::net_policy::VspSyntheticFirewallPolicy;

pub const MIN_HIGH_ENTROPY_TOKEN_LEN: usize = 16;

/// Parsed zero-MITM out-of-band pairing URI:
/// `vsp://pair?host=192.168.1.10:47999&fp=<64-hex-server-ed25519>&token=<32-hex-secret>`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnrollmentUri {
    pub host_addr: String,
    pub pinned_server_ed25519: [u8; 32],
    pub secret_token: String,
}

impl EnrollmentUri {
    /// Generates a cryptographically random 128-bit one-time enrollment URI pinning `server_ed25519`.
    pub fn generate_one_time(
        host_addr: &str,
        server_ed25519: &[u8; 32],
    ) -> Result<(Self, String), String> {
        let rng = SystemRandom::new();
        let mut token_bytes = [0u8; 16];
        rng.fill(&mut token_bytes)
            .map_err(|_| "SystemRandom failed generating 128-bit token".to_string())?;
        let token_hex = hex_encode(&token_bytes);
        let fp_hex = hex_encode(server_ed25519);

        let mut u = Url::parse("vsp://pair").map_err(|e| e.to_string())?;
        u.query_pairs_mut()
            .append_pair("host", host_addr.trim())
            .append_pair("fp", &fp_hex)
            .append_pair("token", &token_hex);

        let parsed = Self {
            host_addr: host_addr.trim().to_string(),
            pinned_server_ed25519: *server_ed25519,
            secret_token: token_hex,
        };
        Ok((parsed, u.to_string()))
    }

    pub fn parse(uri_str: &str) -> Result<Self, String> {
        let u = Url::parse(uri_str.trim()).map_err(|e| format!("invalid enrollment URI: {}", e))?;
        if u.scheme() != "vsp" {
            return Err(format!("unsupported URI scheme '{}', expected 'vsp'", u.scheme()));
        }
        let mut host_addr = String::new();
        let mut fp_hex = String::new();
        let mut token = String::new();
        for (k, v) in u.query_pairs() {
            match k.as_ref() {
                "host" => host_addr = v.trim().to_string(),
                "fp" => fp_hex = v.trim().to_string(),
                "token" => token = v.trim().to_string(),
                _ => {}
            }
        }
        if host_addr.is_empty() {
            return Err("enrollment URI missing 'host' parameter".to_string());
        }
        let pinned_server_ed25519 = hex_decode_32(&fp_hex)?;
        if token.len() < MIN_HIGH_ENTROPY_TOKEN_LEN {
            return Err("enrollment URI token must be at least 16 characters".to_string());
        }
        Ok(Self {
            host_addr,
            pinned_server_ed25519,
            secret_token: token,
        })
    }
}

/// Delegates private LAN / CGNAT / Fake-IP / ULA overlay classification to `VspSyntheticFirewallPolicy`.
#[inline]
pub fn is_lan_or_overlay_source(peer_addr: SocketAddr) -> bool {
    VspSyntheticFirewallPolicy::is_lan_or_overlay_ip(peer_addr.ip())
}

/// Strictly verifies that `peer_addr` originates from a direct physical LAN or local loopback
/// interface — explicitly rejecting EasyTier virtual mesh (`10.144.0.0/16`, `fd56:5350::/32`),
/// CGNAT/Tailscale (`100.64.0.0/10`), Clash Fake-IP (`198.18.0.0/15`), and public WAN IPs so
/// untrusted virtual-mesh peers cannot spam controller-initiated PIN pairing requests.
pub fn is_strict_physical_lan_source(peer_addr: SocketAddr) -> bool {
    match peer_addr.ip() {
        std::net::IpAddr::V4(v4) => {
            let o = v4.octets();
            if v4.is_loopback() {
                return true;
            }
            if o[0] == 10 && (o[1] == 144 || o[1] == 126) {
                return false;
            }
            (o[0] == 192 && o[1] == 168)
                || (o[0] == 172 && (16..=31).contains(&o[1]))
                || o[0] == 10
                || (o[0] == 169 && o[1] == 254)
        }
        std::net::IpAddr::V6(v6) => {
            if v6.is_loopback() || v6.is_unicast_link_local() {
                return true;
            }
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_strict_physical_lan_source(SocketAddr::new(
                    std::net::IpAddr::V4(v4),
                    peer_addr.port(),
                ));
            }
            false
        }
    }
}

/// Returns `true` iff `peer_addr` matches an active local third-party overlay subnet
/// (such as Tailscale `100.64.0.0/10`, WireGuard, or ZeroTier), strictly rejecting
/// EasyTier virtual subnets (`10.144.0.0/16`, `10.126.0.0/16`), Clash Fake-IP
/// (`198.18.0.0/15`), synthetic tunnel ranges, and globally routable public WAN IPs.
pub fn is_trusted_overlay_source(
    peer_addr: SocketAddr,
    local_overlay_subnets: &[(std::net::Ipv4Addr, u8)],
) -> bool {
    if local_overlay_subnets.is_empty()
        || VspSyntheticFirewallPolicy::is_os_forbidden_synthetic_ip(peer_addr.ip())
        || VspSyntheticFirewallPolicy::is_synthetic_tunnel_ip(peer_addr.ip())
        || VspSyntheticFirewallPolicy::is_rfc2544_fake_ip(peer_addr.ip())
    {
        return false;
    }
    let canon = VspSyntheticFirewallPolicy::canonicalize_embedded_ip(peer_addr.ip());
    let std::net::IpAddr::V4(v4) = canon else {
        return false;
    };
    let o = v4.octets();
    if v4.is_loopback()
        || v4.is_unspecified()
        || v4.is_link_local()
        || v4.is_multicast()
        || v4.is_broadcast()
        || (o[0] == 10 && (o[1] == 144 || o[1] == 126))
        || crate::portmap_gateway::is_globally_routable_wan_ipv4(v4)
    {
        return false;
    }
    let ip_u32 = u32::from_be_bytes(o);
    local_overlay_subnets.iter().any(|&(net, pfx)| {
        let p = pfx.min(32);
        if p == 0 {
            return false;
        }
        let mask = u32::MAX << (32 - p);
        (ip_u32 & mask) == (u32::from_be_bytes(net.octets()) & mask)
    })
}

/// Validates whether a controller-initiated short-PIN request from `peer_addr` is permitted:
/// always accepts strict physical LAN / loopback sources, and accepts matching local overlay
/// sources only when `allow_overlay` is explicitly opted in.
pub fn is_allowed_short_pin_source(
    peer_addr: SocketAddr,
    allow_overlay: bool,
    local_overlay_subnets: &[(std::net::Ipv4Addr, u8)],
) -> bool {
    is_strict_physical_lan_source(peer_addr)
        || (allow_overlay && is_trusted_overlay_source(peer_addr, local_overlay_subnets))
}

/// Validates whether a pairing attempt from `peer_addr` is permitted for the armed secret length.
pub fn check_pairing_source_policy(
    peer_addr: SocketAddr,
    armed_secret: &str,
    allow_wan_short_pin: bool,
) -> Result<(), &'static str> {
    if armed_secret.trim().len() >= MIN_HIGH_ENTROPY_TOKEN_LEN || allow_wan_short_pin {
        return Ok(());
    }
    if is_lan_or_overlay_source(peer_addr) {
        Ok(())
    } else {
        Err("Short PIN pairing rejected from public WAN IP; use high-entropy vsp:// enrollment URI or EasyTier/LAN")
    }
}

/// Ristretto255 CPace Balanced PAKE Session State.
pub struct CpacePakeState {
    scalar: Scalar,
    pub public_element: [u8; 32],
    ekm: [u8; 32],
}

impl CpacePakeState {
    pub fn start(
        secret_pin_or_token: &str,
        ekm: &[u8; 32],
        client_nonce: &[u8],
        server_nonce: &[u8],
    ) -> Result<Self, String> {
        let rng = SystemRandom::new();
        let mut scalar_wide = [0u8; 64];
        rng.fill(&mut scalar_wide)
            .map_err(|_| "SystemRandom failed generating CPace scalar".to_string())?;
        let mut scalar = Scalar::from_bytes_mod_order_wide(&scalar_wide);
        if scalar == Scalar::ZERO {
            scalar = Scalar::ONE;
        }

        let generator = derive_cpace_generator(secret_pin_or_token, ekm, client_nonce, server_nonce);
        let pub_point = scalar * generator;
        Ok(Self {
            scalar,
            public_element: pub_point.compress().to_bytes(),
            ekm: *ekm,
        })
    }

    /// Completes the balanced PAKE Diffie-Hellman step and returns `(client_confirm_mac, server_confirm_mac)`.
    pub fn finish(
        &self,
        peer_public_bytes: &[u8],
        is_client: bool,
    ) -> Result<([u8; 32], [u8; 32]), String> {
        if peer_public_bytes.len() != 32 {
            return Err("invalid CPace Ristretto255 public element length".to_string());
        }
        let mut arr = [0u8; 32];
        arr.copy_from_slice(peer_public_bytes);
        let compressed = CompressedRistretto(arr);
        let peer_point = compressed
            .decompress()
            .ok_or_else(|| "invalid Ristretto255 point in CPace handshake".to_string())?;
        let shared_point = self.scalar * peer_point;
        let shared_bytes = shared_point.compress().to_bytes();
        if shared_bytes == [0u8; 32] {
            return Err("rejected identity Ristretto255 element in CPace".to_string());
        }

        let (client_pub, server_pub) = if is_client {
            (&self.public_element[..], peer_public_bytes)
        } else {
            (peer_public_bytes, &self.public_element[..])
        };

        let mut isk_hasher = Sha512::new();
        isk_hasher.update(b"VSP1-CPACE-SHARED-ISK-v1:");
        isk_hasher.update(&self.ekm);
        isk_hasher.update(&shared_bytes);
        isk_hasher.update(client_pub);
        isk_hasher.update(server_pub);
        let isk = isk_hasher.finalize();

        let mac_key = hmac::Key::new(hmac::HMAC_SHA256, &isk[..32]);
        let mut c_msg = Vec::with_capacity(48);
        c_msg.extend_from_slice(b"vsp1-cpace-client:");
        c_msg.extend_from_slice(&self.ekm);
        let c_tag = hmac::sign(&mac_key, &c_msg);

        let mut s_msg = Vec::with_capacity(48);
        s_msg.extend_from_slice(b"vsp1-cpace-server:");
        s_msg.extend_from_slice(&self.ekm);
        let s_tag = hmac::sign(&mac_key, &s_msg);

        let mut c_out = [0u8; 32];
        let mut s_out = [0u8; 32];
        c_out.copy_from_slice(c_tag.as_ref());
        s_out.copy_from_slice(s_tag.as_ref());
        Ok((c_out, s_out))
    }
}

fn derive_cpace_generator(
    secret: &str,
    ekm: &[u8; 32],
    client_nonce: &[u8],
    server_nonce: &[u8],
) -> RistrettoPoint {
    let mut h = Sha512::new();
    h.update(b"VSP1-CPACE-RISTRETTO255-GEN-v1:");
    h.update(ekm);
    h.update(&(secret.trim().len() as u32).to_le_bytes());
    h.update(secret.trim().as_bytes());
    h.update(client_nonce);
    h.update(server_nonce);
    let digest = h.finalize();
    let mut uniform = [0u8; 64];
    uniform.copy_from_slice(&digest);
    RistrettoPoint::from_uniform_bytes(&uniform)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[test]
    fn short_pin_overlay_source_requires_opt_in_and_matching_subnet() {
        let overlays = [
            (Ipv4Addr::new(100, 64, 0, 1), 10),
            (Ipv4Addr::new(10, 8, 0, 1), 24),
        ];
        let tailscale_peer: SocketAddr = "100.64.25.10:47999".parse().unwrap();
        let wg_peer: SocketAddr = "10.8.0.12:47999".parse().unwrap();
        let easytier_peer: SocketAddr = "10.144.8.5:47999".parse().unwrap();
        let fake_ip_peer: SocketAddr = "198.18.0.1:47999".parse().unwrap();
        let wan_peer: SocketAddr = "58.213.44.9:47999".parse().unwrap();

        // Physical LAN check still strictly rejects 100.64.0.0/10 and EasyTier.
        assert!(!is_strict_physical_lan_source(tailscale_peer));
        assert!(!is_strict_physical_lan_source(easytier_peer));

        // With opt-in OFF, Tailscale 100.64.x.y is rejected.
        assert!(!is_allowed_short_pin_source(tailscale_peer, false, &overlays));
        assert!(!is_allowed_short_pin_source(wan_peer, false, &overlays));
        assert!(!is_allowed_short_pin_source(easytier_peer, false, &overlays));

        // With opt-in ON, matching Tailscale and WireGuard peers are accepted,
        // while EasyTier, Clash Fake-IP, and public WAN remain rejected.
        assert!(is_allowed_short_pin_source(tailscale_peer, true, &overlays));
        assert!(is_allowed_short_pin_source(wg_peer, true, &overlays));
        assert!(!is_allowed_short_pin_source(easytier_peer, true, &overlays));
        assert!(!is_allowed_short_pin_source(fake_ip_peer, true, &overlays));
        assert!(!is_allowed_short_pin_source(wan_peer, true, &overlays));
    }
}

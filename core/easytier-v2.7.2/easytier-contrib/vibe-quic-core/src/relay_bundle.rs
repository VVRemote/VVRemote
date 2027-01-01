//! Passphrase-encrypted `vsp-relay://enc1/` bundle codec with 64-hex Ed25519 server key pinning.
//!
//! Wire format:
//! - Prefix: `vsp-relay://enc1/`
//! - Payload: RFC 4648 base64url (no padding) of:
//!   `salt (16 B) || nonce (12 B) || AES-256-GCM(key, nonce, AAD="vsp-relay-bundle-enc1", json)`
//! - Key derivation: PBKDF2-HMAC-SHA256 with 210,000 iterations into a 32-byte AES-256 key.
//! - Passphrases and decrypted room secrets are never logged.

use std::fmt;
use std::num::NonZeroU32;

use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use ring::pbkdf2::{self, PBKDF2_HMAC_SHA256};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};

pub const RELAY_BUNDLE_PREFIX: &str = "vsp-relay://enc1/";
pub const RELAY_BUNDLE_AAD: &[u8] = b"vsp-relay-bundle-enc1";
pub const RELAY_BUNDLE_VERSION: u8 = 1;
pub const PBKDF2_ITERATIONS: u32 = 210_000;
pub const SALT_LEN: usize = 16;
pub const NONCE_LEN: usize = 12;
pub const KEY_LEN: usize = 32;
pub const TAG_LEN: usize = 16;
pub const MAX_BUNDLE_LEN: usize = 4096;
pub const MAX_SERVERS: usize = 8;

fn default_bundle_version() -> u8 {
    RELAY_BUNDLE_VERSION
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelayServerPin {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    pub uri: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_pubkey_hex: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelayBundlePayload {
    #[serde(default = "default_bundle_version")]
    pub v: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mesh: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub peers: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub servers: Vec<RelayServerPin>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RelayBundleError {
    EmptyPassphrase,
    InvalidPassphrase,
    InvalidPrefix,
    BundleTooLarge,
    InvalidBase64Url,
    TruncatedEnvelope,
    InvalidVersion(u8),
    InvalidServerPubkeyHex,
    InvalidServerUri,
    InvalidMeshIp,
    TooManyServers,
    CryptoFailure,
    InvalidJson,
}

impl fmt::Display for RelayBundleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyPassphrase => write!(f, "passphrase must not be empty"),
            Self::InvalidPassphrase => write!(
                f,
                "passphrase contains invalid control characters or exceeds limit"
            ),
            Self::InvalidPrefix => write!(f, "bundle must start with {}", RELAY_BUNDLE_PREFIX),
            Self::BundleTooLarge => write!(f, "bundle exceeds maximum allowed size"),
            Self::InvalidBase64Url => write!(f, "bundle contains invalid base64url encoding"),
            Self::TruncatedEnvelope => write!(f, "bundle envelope is truncated"),
            Self::InvalidVersion(v) => write!(f, "unsupported bundle version: {}", v),
            Self::InvalidServerPubkeyHex => {
                write!(
                    f,
                    "server_pubkey_hex must be 64 lowercase hexadecimal characters"
                )
            }
            Self::InvalidServerUri => write!(f, "server URI is empty or invalid"),
            Self::InvalidMeshIp => {
                write!(f, "mesh virtual IPv4 must be in 10.144.x.x or 10.126.x.x")
            }
            Self::TooManyServers => write!(f, "bundle exceeds maximum server count"),
            Self::CryptoFailure => write!(f, "failed to decrypt or authenticate relay bundle"),
            Self::InvalidJson => write!(f, "decrypted relay bundle payload is not valid JSON"),
        }
    }
}

impl std::error::Error for RelayBundleError {}

/// Validates that a server Ed25519 public key is exactly 64 lowercase hexadecimal characters.
pub fn validate_server_pubkey_hex(raw: &str) -> Result<String, RelayBundleError> {
    if raw.len() == 64
        && raw
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        Ok(raw.to_string())
    } else {
        Err(RelayBundleError::InvalidServerPubkeyHex)
    }
}

fn validate_passphrase(passphrase: &str) -> Result<&[u8], RelayBundleError> {
    if passphrase.is_empty() {
        return Err(RelayBundleError::EmptyPassphrase);
    }
    if passphrase.len() > 256 || passphrase.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err(RelayBundleError::InvalidPassphrase);
    }
    Ok(passphrase.as_bytes())
}

fn is_valid_mesh_ipv4(ip: &str) -> bool {
    if !(ip.starts_with("10.144.") || ip.starts_with("10.126.")) {
        return false;
    }
    let parts: Vec<&str> = ip.split('.').collect();
    if parts.len() != 4 {
        return false;
    }
    parts.iter().all(|p| {
        !p.is_empty()
            && !(p.len() > 1 && p.starts_with('0'))
            && p.bytes().all(|b| b.is_ascii_digit())
            && p.parse::<u8>().is_ok()
    })
}

fn validate_payload(payload: &RelayBundlePayload) -> Result<(), RelayBundleError> {
    if payload.v != RELAY_BUNDLE_VERSION {
        return Err(RelayBundleError::InvalidVersion(payload.v));
    }
    if payload.peers.len() > MAX_SERVERS || payload.servers.len() > MAX_SERVERS {
        return Err(RelayBundleError::TooManyServers);
    }
    if let Some(ref mesh) = payload.mesh
        && !is_valid_mesh_ipv4(mesh)
    {
        return Err(RelayBundleError::InvalidMeshIp);
    }
    for peer in &payload.peers {
        let trimmed = peer.trim();
        if trimmed.is_empty()
            || trimmed.len() > 256
            || trimmed.bytes().any(|b| b < 0x20 || b == 0x7f)
        {
            return Err(RelayBundleError::InvalidServerUri);
        }
    }
    for server in &payload.servers {
        let trimmed = server.uri.trim();
        if trimmed.is_empty()
            || trimmed.len() > 256
            || trimmed.bytes().any(|b| b < 0x20 || b == 0x7f)
        {
            return Err(RelayBundleError::InvalidServerUri);
        }
        if let Some(ref hex) = server.server_pubkey_hex {
            validate_server_pubkey_hex(hex)?;
        }
    }
    Ok(())
}

fn derive_aes256_key(passphrase: &[u8], salt: &[u8; SALT_LEN]) -> [u8; KEY_LEN] {
    let mut key = [0u8; KEY_LEN];
    let iters = NonZeroU32::new(PBKDF2_ITERATIONS).expect("PBKDF2_ITERATIONS > 0");
    pbkdf2::derive(PBKDF2_HMAC_SHA256, iters, salt, passphrase, &mut key);
    key
}

/// Encrypts and encodes a `RelayBundlePayload` into a `vsp-relay://enc1/<base64url>` string.
pub fn encode_relay_bundle(
    payload: &RelayBundlePayload,
    passphrase: &str,
) -> Result<String, RelayBundleError> {
    let rng = SystemRandom::new();
    let mut salt = [0u8; SALT_LEN];
    let mut nonce = [0u8; NONCE_LEN];
    rng.fill(&mut salt)
        .map_err(|_| RelayBundleError::CryptoFailure)?;
    rng.fill(&mut nonce)
        .map_err(|_| RelayBundleError::CryptoFailure)?;
    encode_relay_bundle_with_salt_nonce(payload, passphrase, salt, nonce)
}

/// Deterministic encoder accepting explicit salt and nonce for reproducible cross-platform vectors.
pub fn encode_relay_bundle_with_salt_nonce(
    payload: &RelayBundlePayload,
    passphrase: &str,
    salt: [u8; SALT_LEN],
    nonce_bytes: [u8; NONCE_LEN],
) -> Result<String, RelayBundleError> {
    let pass = validate_passphrase(passphrase)?;
    validate_payload(payload)?;
    let mut in_out = serde_json::to_vec(payload).map_err(|_| RelayBundleError::InvalidJson)?;
    let key_bytes = derive_aes256_key(pass, &salt);
    let unbound =
        UnboundKey::new(&AES_256_GCM, &key_bytes).map_err(|_| RelayBundleError::CryptoFailure)?;
    let key = LessSafeKey::new(unbound);
    let nonce = Nonce::assume_unique_for_key(nonce_bytes);
    key.seal_in_place_append_tag(nonce, Aad::from(RELAY_BUNDLE_AAD), &mut in_out)
        .map_err(|_| RelayBundleError::CryptoFailure)?;

    let mut envelope = Vec::with_capacity(SALT_LEN + NONCE_LEN + in_out.len());
    envelope.extend_from_slice(&salt);
    envelope.extend_from_slice(&nonce_bytes);
    envelope.extend_from_slice(&in_out);

    let encoded = format!("{}{}", RELAY_BUNDLE_PREFIX, base64url_encode(&envelope));
    if encoded.len() > MAX_BUNDLE_LEN {
        return Err(RelayBundleError::BundleTooLarge);
    }
    Ok(encoded)
}

/// Decodes, authenticates, decrypts, and validates a `vsp-relay://enc1/<base64url>` bundle.
pub fn decode_relay_bundle(
    bundle: &str,
    passphrase: &str,
) -> Result<RelayBundlePayload, RelayBundleError> {
    let pass = validate_passphrase(passphrase)?;
    let trimmed = bundle.trim();
    if trimmed.len() > MAX_BUNDLE_LEN {
        return Err(RelayBundleError::BundleTooLarge);
    }
    let body = trimmed
        .strip_prefix(RELAY_BUNDLE_PREFIX)
        .ok_or(RelayBundleError::InvalidPrefix)?;
    let envelope = base64url_decode(body)?;
    if envelope.len() <= SALT_LEN + NONCE_LEN + TAG_LEN {
        return Err(RelayBundleError::TruncatedEnvelope);
    }
    let mut salt = [0u8; SALT_LEN];
    salt.copy_from_slice(&envelope[..SALT_LEN]);
    let mut nonce_bytes = [0u8; NONCE_LEN];
    nonce_bytes.copy_from_slice(&envelope[SALT_LEN..SALT_LEN + NONCE_LEN]);
    let mut ciphertext = envelope[SALT_LEN + NONCE_LEN..].to_vec();

    let key_bytes = derive_aes256_key(pass, &salt);
    let unbound =
        UnboundKey::new(&AES_256_GCM, &key_bytes).map_err(|_| RelayBundleError::CryptoFailure)?;
    let key = LessSafeKey::new(unbound);
    let nonce = Nonce::assume_unique_for_key(nonce_bytes);
    let plaintext = key
        .open_in_place(nonce, Aad::from(RELAY_BUNDLE_AAD), &mut ciphertext)
        .map_err(|_| RelayBundleError::CryptoFailure)?;

    let payload: RelayBundlePayload =
        serde_json::from_slice(plaintext).map_err(|_| RelayBundleError::InvalidJson)?;
    validate_payload(&payload)?;
    Ok(payload)
}

const B64URL_TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

fn base64url_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity((input.len() * 4).div_ceil(3));
    let mut i = 0;
    while i + 3 <= input.len() {
        let n = ((input[i] as u32) << 16) | ((input[i + 1] as u32) << 8) | (input[i + 2] as u32);
        out.push(B64URL_TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(B64URL_TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(B64URL_TABLE[((n >> 6) & 0x3f) as usize] as char);
        out.push(B64URL_TABLE[(n & 0x3f) as usize] as char);
        i += 3;
    }
    let rem = input.len() - i;
    if rem == 1 {
        let n = (input[i] as u32) << 16;
        out.push(B64URL_TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(B64URL_TABLE[((n >> 12) & 0x3f) as usize] as char);
    } else if rem == 2 {
        let n = ((input[i] as u32) << 16) | ((input[i + 1] as u32) << 8);
        out.push(B64URL_TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(B64URL_TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(B64URL_TABLE[((n >> 6) & 0x3f) as usize] as char);
    }
    out
}

fn b64url_val(b: u8) -> Option<u8> {
    match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'-' => Some(62),
        b'_' => Some(63),
        _ => None,
    }
}

fn base64url_decode(input: &str) -> Result<Vec<u8>, RelayBundleError> {
    let bytes = input.as_bytes();
    if bytes.is_empty() || bytes.len() % 4 == 1 {
        return Err(RelayBundleError::InvalidBase64Url);
    }
    let mut out = Vec::with_capacity((bytes.len() * 3) / 4);
    let mut i = 0;
    while i + 4 <= bytes.len() {
        let a = b64url_val(bytes[i]).ok_or(RelayBundleError::InvalidBase64Url)? as u32;
        let b = b64url_val(bytes[i + 1]).ok_or(RelayBundleError::InvalidBase64Url)? as u32;
        let c = b64url_val(bytes[i + 2]).ok_or(RelayBundleError::InvalidBase64Url)? as u32;
        let d = b64url_val(bytes[i + 3]).ok_or(RelayBundleError::InvalidBase64Url)? as u32;
        let n = (a << 18) | (b << 12) | (c << 6) | d;
        out.push(((n >> 16) & 0xff) as u8);
        out.push(((n >> 8) & 0xff) as u8);
        out.push((n & 0xff) as u8);
        i += 4;
    }
    let rem = bytes.len() - i;
    if rem == 2 {
        let a = b64url_val(bytes[i]).ok_or(RelayBundleError::InvalidBase64Url)? as u32;
        let b = b64url_val(bytes[i + 1]).ok_or(RelayBundleError::InvalidBase64Url)? as u32;
        if (b & 0x0f) != 0 {
            return Err(RelayBundleError::InvalidBase64Url);
        }
        let n = (a << 18) | (b << 12);
        out.push(((n >> 16) & 0xff) as u8);
    } else if rem == 3 {
        let a = b64url_val(bytes[i]).ok_or(RelayBundleError::InvalidBase64Url)? as u32;
        let b = b64url_val(bytes[i + 1]).ok_or(RelayBundleError::InvalidBase64Url)? as u32;
        let c = b64url_val(bytes[i + 2]).ok_or(RelayBundleError::InvalidBase64Url)? as u32;
        if (c & 0x03) != 0 {
            return Err(RelayBundleError::InvalidBase64Url);
        }
        let n = (a << 18) | (b << 12) | (c << 6);
        out.push(((n >> 16) & 0xff) as u8);
        out.push(((n >> 8) & 0xff) as u8);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_pubkey() -> String {
        "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".to_string()
    }

    fn sample_payload() -> RelayBundlePayload {
        RelayBundlePayload {
            v: RELAY_BUNDLE_VERSION,
            mesh: Some("10.144.8.5".to_string()),
            room: Some("studio room".to_string()),
            secret: Some("A+B &#=s3cr3t".to_string()),
            peers: vec![
                "wss://relay.example:4443".to_string(),
                "udp://mesh.example:11010".to_string(),
            ],
            servers: vec![RelayServerPin {
                name: "Self-Hosted Relay".to_string(),
                uri: "wss://relay.example:4443".to_string(),
                server_pubkey_hex: Some(sample_pubkey()),
            }],
        }
    }

    #[test]
    fn round_trip_encrypts_and_decrypts_with_pbkdf2_210k_and_aad() {
        let payload = sample_payload();
        let passphrase = "vv-share-passphrase-2026";
        let bundle = encode_relay_bundle(&payload, passphrase).expect("encode bundle");
        assert!(bundle.starts_with(RELAY_BUNDLE_PREFIX));
        assert!(!bundle.contains("s3cr3t"));
        assert!(!bundle.contains("studio room"));

        let decoded = decode_relay_bundle(&bundle, passphrase).expect("decode bundle");
        assert_eq!(decoded, payload);
    }

    #[test]
    fn rejects_wrong_passphrase_and_tampered_ciphertext() {
        let payload = sample_payload();
        let bundle = encode_relay_bundle(&payload, "correct-horse").expect("encode");
        assert_eq!(
            decode_relay_bundle(&bundle, "wrong-horse"),
            Err(RelayBundleError::CryptoFailure)
        );

        let body = bundle.strip_prefix(RELAY_BUNDLE_PREFIX).unwrap();
        let mut raw = base64url_decode(body).unwrap();
        // Flip a bit in the ciphertext / GCM authentication tag.
        let last = raw.len() - 1;
        raw[last] ^= 0x01;
        let tampered = format!("{}{}", RELAY_BUNDLE_PREFIX, base64url_encode(&raw));
        assert_eq!(
            decode_relay_bundle(&tampered, "correct-horse"),
            Err(RelayBundleError::CryptoFailure)
        );
    }

    #[test]
    fn validates_64_lowercase_hex_server_pubkey() {
        assert!(validate_server_pubkey_hex(&sample_pubkey()).is_ok());
        // Reject uppercase, wrong length, non-hex, whitespace.
        for bad in [
            "0123456789ABCDEF0123456789abcdef0123456789abcdef0123456789abcdef",
            "0123456789abcdef",
            &"g".repeat(64),
            &format!("{} ", &sample_pubkey()[..63]),
        ] {
            assert_eq!(
                validate_server_pubkey_hex(bad),
                Err(RelayBundleError::InvalidServerPubkeyHex)
            );
            let mut p = sample_payload();
            p.servers[0].server_pubkey_hex = Some(bad.to_string());
            assert_eq!(
                encode_relay_bundle(&p, "pass"),
                Err(RelayBundleError::InvalidServerPubkeyHex)
            );
        }
    }

    #[test]
    fn deterministic_cross_platform_test_vector() {
        let salt = [
            0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e,
            0x0f, 0x10,
        ];
        let nonce = [
            0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x1b, 0x1c,
        ];
        let payload = sample_payload();
        let passphrase = "K7M9-P2Q4-R8T6";
        let bundle = encode_relay_bundle_with_salt_nonce(&payload, passphrase, salt, nonce)
            .expect("encode deterministic vector");
        assert_eq!(
            bundle,
            "vsp-relay://enc1/AQIDBAUGBwgJCgsMDQ4PEBESExQVFhcYGRobHKGBjJIP53e4-M6gfCtMT8TUD-1apjqLi3h1NxFsWKPa5mncDFltYqEJ-tSljqrP5iuPpmRC53soDZfMgp9emTkmGG8Tp_O7UX4aF_c0CzvVQZ6Lwl7AQ6Wzzn2nyna-BFYsR-J1ci_ZafGyNVhbbjCcIb2D-u7pOVJ9rMvgwfWNUmOx8XTzLdGLSVoDo5FYeUZYd7NscK6jjy5P5CNt8i_aAnj7stG6NZNVDGDhMYWM_RjDMf8jYFmPIk3dnQWgAMoA8H6137ulKo9OKLiFCtBnaBMZhUK4cpRw1VL_7P6aD13tK-fT13DD288KcrgiCVDrSa8A11pAmx1y3n9JM5whVQ_X2s5uU4fgfp6PW_-8vxS8FpI2nTNgbAMXobVV0gLYB-UDWM5CTShqGJnVj9Vt5y13_VySq5U_"
        );
        let decoded = decode_relay_bundle(&bundle, passphrase).expect("decode vector");
        assert_eq!(decoded, payload);
        // Ensure AAD is actually bound: decrypting with wrong AAD must fail.
        let body = bundle.strip_prefix(RELAY_BUNDLE_PREFIX).unwrap();
        let envelope = base64url_decode(body).unwrap();
        let key_bytes = derive_aes256_key(passphrase.as_bytes(), &salt);
        let key = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &key_bytes).unwrap());
        let mut ct = envelope[SALT_LEN + NONCE_LEN..].to_vec();
        assert!(
            key.open_in_place(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(b"wrong-aad"),
                &mut ct
            )
            .is_err()
        );
        // Print vector in test output with --nocapture when needed.
        assert!(bundle.starts_with(RELAY_BUNDLE_PREFIX));
    }
}

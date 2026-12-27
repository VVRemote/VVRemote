use std::sync::{Arc, RwLock};

use curve25519_dalek::edwards::CompressedEdwardsY;
use curve25519_dalek::scalar::Scalar;
use dashmap::DashMap;
use rcgen::{Certificate, CertificateParams, DistinguishedName, DnType, KeyPair, PKCS_ED25519};
use ring::{digest, hmac};
use ring::rand::{SecureRandom, SystemRandom};
use sha2::{Digest as Sha2Digest, Sha512};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::{DigitallySignedStruct, DistinguishedName as RustlsDn, Error as TlsError, SignatureScheme};

/// RFC 8410 Ed25519 SubjectPublicKeyInfo ASN.1 prefix:
/// `30 2a 30 05 06 03 2b 65 70 03 21 00` followed immediately by the 32-byte raw Ed25519 public key!
const ED25519_SPKI_PREFIX: [u8; 12] = [
    0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceGrant {
    pub permissions_mask: u32,
}

/// Modern Ed25519 Device Identity (SSH `authorized_keys` / WireGuard 32-byte public-key model).
#[derive(Clone)]
pub struct VibeIdentity {
    pub common_name: String,
    pub ed25519_pubkey: [u8; 32],
    pub cert_der: Vec<u8>,
    pub key_pkcs8_der: Vec<u8>,
    pub fingerprint_sha256: [u8; 32],
}

impl VibeIdentity {
    /// Generates a native RFC 8410 Ed25519 keypair + minimal TLS 1.3 carrier certificate.
    pub fn generate(common_name: &str) -> Result<Self, String> {
        let mut params = CertificateParams::new(vec!["vibe.local".to_string()]);
        params.alg = &PKCS_ED25519;
        let mut dn = DistinguishedName::new();
        dn.push(DnType::CommonName, common_name);
        params.distinguished_name = dn;
        let cert = Certificate::from_params(params)
            .map_err(|e| format!("Ed25519 keygen failed: {}", e))?;
        let cert_der = cert
            .serialize_der()
            .map_err(|e| format!("Ed25519 cert serialize_der failed: {}", e))?;
        let key_pkcs8_der = cert.serialize_private_key_der();
        let ed25519_pubkey = extract_ed25519_pubkey_from_cert_der(&cert_der)
            .ok_or_else(|| "failed to extract raw 32-byte Ed25519 SPKI public key".to_string())?;
        let fingerprint_sha256 = sha256_array(&cert_der);
        Ok(Self {
            common_name: common_name.to_string(),
            ed25519_pubkey,
            cert_der,
            key_pkcs8_der,
            fingerprint_sha256,
        })
    }

    /// Formats the identity in SSH / WireGuard style: `vibe-ed25519 <64-hex-pubkey> <common_name>`
    pub fn to_authorized_key_line(&self) -> String {
        format!(
            "vibe-ed25519 {} {}",
            hex_encode(&self.ed25519_pubkey),
            self.common_name
        )
    }

    pub fn from_pkcs8_hex(common_name: &str, pkcs8_hex: &str) -> Result<Self, String> {
        let pkcs8_der = hex_decode_vec(pkcs8_hex)?;
        let kp = KeyPair::from_der(&pkcs8_der)
            .map_err(|e| format!("Ed25519 PKCS#8 load failed: {}", e))?;
        let mut params = CertificateParams::new(vec!["vibe.local".to_string()]);
        params.alg = &PKCS_ED25519;
        let mut dn = DistinguishedName::new();
        dn.push(DnType::CommonName, common_name);
        params.distinguished_name = dn;
        params.key_pair = Some(kp);
        let cert = Certificate::from_params(params)
            .map_err(|e| format!("Ed25519 cert from PKCS#8 failed: {}", e))?;
        let cert_der = cert
            .serialize_der()
            .map_err(|e| format!("Ed25519 cert serialize_der failed: {}", e))?;
        let ed25519_pubkey = extract_ed25519_pubkey_from_cert_der(&cert_der)
            .ok_or_else(|| "failed to extract raw 32-byte Ed25519 SPKI public key".to_string())?;
        let fingerprint_sha256 = sha256_array(&cert_der);
        Ok(Self {
            common_name: common_name.to_string(),
            ed25519_pubkey,
            cert_der,
            key_pkcs8_der: pkcs8_der,
            fingerprint_sha256,
        })
    }

    pub fn pkcs8_der_hex(&self) -> String {
        hex_encode(&self.key_pkcs8_der)
    }

    pub fn ed25519_pubkey_hex(&self) -> String {
        hex_encode(&self.ed25519_pubkey)
    }

    pub fn cert_chain(&self) -> Vec<CertificateDer<'static>> {
        vec![CertificateDer::from(self.cert_der.clone())]
    }

    pub fn private_key(&self) -> PrivateKeyDer<'static> {
        PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(self.key_pkcs8_der.clone()))
    }

    /// Extracts the raw 32-byte RFC 8410 Ed25519 private seed from `self.key_pkcs8_der`.
    pub fn extract_ed25519_private_seed(&self) -> Option<[u8; 32]> {
        const OID_AND_SEED_PREFIX: [u8; 9] = [0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04, 0x20];
        let der = &self.key_pkcs8_der;
        if der.len() >= 41 {
            for idx in 0..=(der.len() - 41) {
                if der[idx..idx + 9] == OID_AND_SEED_PREFIX {
                    let mut seed = [0u8; 32];
                    seed.copy_from_slice(&der[idx + 9..idx + 41]);
                    return Some(seed);
                }
            }
        }
        None
    }

    /// Derives a symmetric 32-byte `pair_punch_secret` between `self` and `peer_ed25519_pubkey`
    /// via cofactor-cleared Curve25519 static ECDH (`[8 * a_local] * A_peer == [8 * a_peer] * A_local`),
    /// rejecting small-order torsion points so active scanners knowing only `PK_host` cannot forge `VP01`.
    pub fn derive_static_pair_punch_secret(&self, peer_ed25519_pubkey: &[u8; 32]) -> Option<[u8; 32]> {
        let seed = self.extract_ed25519_private_seed()?;
        let peer_pt = CompressedEdwardsY(*peer_ed25519_pubkey).decompress()?;
        if peer_pt.is_small_order() {
            return None;
        }
        let hash = Sha512::digest(seed);
        let mut clamped = [0u8; 32];
        clamped.copy_from_slice(&hash[0..32]);
        clamped[0] &= 248;
        clamped[31] &= 127;
        clamped[31] |= 64;
        let scalar = Scalar::from_bytes_mod_order(clamped);
        let shared_pt = peer_pt.mul_by_cofactor() * scalar;
        if shared_pt.is_small_order() {
            return None;
        }
        let shared_bytes = shared_pt.compress().to_bytes();
        let (min_pk, max_pk) = if self.ed25519_pubkey <= *peer_ed25519_pubkey {
            (&self.ed25519_pubkey, peer_ed25519_pubkey)
        } else {
            (peer_ed25519_pubkey, &self.ed25519_pubkey)
        };
        let mut ctx = digest::Context::new(&digest::SHA256);
        ctx.update(b"VSP1-VP01-STATIC-DH-v1");
        ctx.update(&shared_bytes);
        ctx.update(min_pk);
        ctx.update(max_pk);
        let d = ctx.finish();
        let mut out = [0u8; 32];
        out.copy_from_slice(d.as_ref());
        Some(out)
    }
}

/// Extracts the exact 32-byte raw Ed25519 public key from an RFC 8410 X.509 certificate DER.
pub fn extract_ed25519_pubkey_from_cert_der(cert_der: &[u8]) -> Option<[u8; 32]> {
    // Use the same certificate parser as rustls. Identity must come from the
    // end-entity subjectPublicKeyInfo used for the handshake signature.
    let der = CertificateDer::from(cert_der);
    let cert = webpki::EndEntityCert::try_from(&der).ok()?;
    let spki = cert.subject_public_key_info();
    spki.as_ref().strip_prefix(&ED25519_SPKI_PREFIX)?.try_into().ok()
}

#[cfg(test)]
mod certificate_tests {
    use super::*;

    #[test]
    fn identity_key_matches_the_certificate_subject_key() {
        let identity = VibeIdentity::generate("loopback").unwrap();
        let pair = KeyPair::from_der(&identity.key_pkcs8_der).unwrap();
        let expected: [u8; 32] = pair.public_key_raw().try_into().unwrap();
        assert_eq!(extract_ed25519_pubkey_from_cert_der(&identity.cert_der), Some(expected));
        assert_eq!(identity.ed25519_pubkey, expected);
    }

    #[test]
    fn incomplete_and_non_ed25519_certificates_are_not_identities() {
        let mut der = VibeIdentity::generate("test").unwrap().cert_der;
        der.pop();
        assert!(extract_ed25519_pubkey_from_cert_der(&der).is_none());
        let other = Certificate::from_params(CertificateParams::default()).unwrap();
        assert!(extract_ed25519_pubkey_from_cert_der(&other.serialize_der().unwrap()).is_none());
        assert!(extract_ed25519_pubkey_from_cert_der(&[]).is_none());
    }
}

/// Parses an SSH/WireGuard-style `vibe-ed25519 <64-hex> [comment]` or bare `<64-hex>` public key.
pub fn parse_authorized_ed25519_pubkey(raw_line: &str) -> Result<[u8; 32], String> {
    let trimmed = raw_line.trim();
    let rest = trimmed
        .strip_prefix("vibe-ed25519")
        .or_else(|| trimmed.strip_prefix("vsp-ed25519"))
        .unwrap_or(trimmed);
    let token = rest
        .split_whitespace()
        .next()
        .ok_or_else(|| "empty ed25519 public key".to_string())?;
    hex_decode_32(token)
}

pub fn hex_decode_vec(hex_str: &str) -> Result<Vec<u8>, String> {
    let clean = hex_str.trim();
    if clean.is_empty() || (clean.len() & 1) != 0 {
        return Err(format!("invalid even hex length: {}", clean.len()));
    }
    let mut out = Vec::with_capacity(clean.len() / 2);
    for idx in 0..(clean.len() / 2) {
        let b = u8::from_str_radix(&clean[idx * 2..idx * 2 + 2], 16)
            .map_err(|e| format!("invalid hex byte at {}: {}", idx, e))?;
        out.push(b);
    }
    Ok(out)
}

pub fn sha256_array(data: &[u8]) -> [u8; 32] {
    let d = digest::digest(&digest::SHA256, data);
    let mut out = [0u8; 32];
    out.copy_from_slice(d.as_ref());
    out
}

pub fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0F) as usize] as char);
    }
    s
}

pub fn hex_decode_32(hex_str: &str) -> Result<[u8; 32], String> {
    let clean = hex_str.trim();
    if clean.len() != 64 {
        return Err(format!("expected 64-char hex key, got len={}", clean.len()));
    }
    let mut out = [0u8; 32];
    for (idx, slot) in out.iter_mut().enumerate() {
        let byte = u8::from_str_radix(&clean[idx * 2..idx * 2 + 2], 16)
            .map_err(|e| format!("invalid hex at {}: {}", idx, e))?;
        *slot = byte;
    }
    Ok(out)
}

pub fn generate_nonce_16() -> Result<[u8; 16], String> {
    let rng = SystemRandom::new();
    let mut nonce = [0u8; 16];
    rng.fill(&mut nonce)
        .map_err(|_| "SystemRandom failed".to_string())?;
    Ok(nonce)
}

#[allow(deprecated)]
pub fn ring_crypto_provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

pub fn export_pairing_ekm(
    conn: &quinn::Connection,
    client_cert_der: &[u8],
    server_cert_der: &[u8],
) -> Result<[u8; 32], String> {
    let mut transcript = Vec::with_capacity(client_cert_der.len() + server_cert_der.len());
    transcript.extend_from_slice(client_cert_der);
    transcript.extend_from_slice(server_cert_der);
    let context_hash = sha256_array(&transcript);

    let mut ekm = [0u8; 32];
    conn.export_keying_material(&mut ekm, b"EXPORTER-vibe-pair-v1", &context_hash)
        .map_err(|e| format!("TLS exporter failed: {:?}", e))?;
    Ok(ekm)
}

/// Derives a persistent 32-byte symmetric `pair_punch_secret` from the `EXPORTER-vibe-pair-v1` EKM
/// (`HMAC-SHA256(ekm, "VSP1-PAIR-PUNCH-SECRET-v1")`) for post-pairing `0-RTT` `VP01` authentication.
#[inline]
pub fn derive_exporter_pair_punch_secret(ekm: &[u8; 32]) -> [u8; 32] {
    let key = hmac::Key::new(hmac::HMAC_SHA256, ekm);
    let tag = hmac::sign(&key, b"VSP1-PAIR-PUNCH-SECRET-v1");
    let mut out = [0u8; 32];
    out.copy_from_slice(tag.as_ref());
    out
}

pub fn constant_time_eq_32(a: &[u8], b: &[u8; 32]) -> bool {
    if a.len() != 32 {
        return false;
    }
    let mut acc = 0u8;
    for i in 0..32 {
        acc |= a[i] ^ b[i];
    }
    std::hint::black_box(acc) == 0
}

/// Ed25519 Public-Key & Certificate-Fingerprint Client Verifier.
#[derive(Debug)]
pub struct PinnedClientCertVerifier {
    authorized_ed25519: Arc<DashMap<[u8; 32], DeviceGrant>>,
    allow_unpaired_for_pairing: bool,
    provider: Arc<CryptoProvider>,
}

impl PinnedClientCertVerifier {
    pub fn new(
        authorized_ed25519: Arc<DashMap<[u8; 32], DeviceGrant>>,
        allow_unpaired_for_pairing: bool,
    ) -> Self {
        Self {
            authorized_ed25519,
            allow_unpaired_for_pairing,
            provider: ring_crypto_provider(),
        }
    }
}

impl ClientCertVerifier for PinnedClientCertVerifier {
    fn root_hint_subjects(&self) -> &[RustlsDn] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, TlsError> {
        let Some(ed_pub) = extract_ed25519_pubkey_from_cert_der(end_entity.as_ref()) else {
            return Err(TlsError::General(
                "client identity must present an RFC 8410 Ed25519 public key".to_string(),
            ));
        };
        if self.allow_unpaired_for_pairing || self.authorized_ed25519.contains_key(&ed_pub) {
            Ok(ClientCertVerified::assertion())
        } else {
            Err(TlsError::General(
                "client Ed25519 public key is not in authorized_keys".to_string(),
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }

    fn client_auth_mandatory(&self) -> bool {
        true
    }
}

/// Client-side Server Verifier pinning the host's 32-byte `Ed25519` public key (WireGuard/SSH style)
/// and enforcing the `-409` self-loopback anti-avalanche guard (`client_ed25519 != server_ed25519`).
#[derive(Debug)]
pub struct PinnedServerCertVerifier {
    expected_server_ed25519: Option<[u8; 32]>,
    forbidden_self_ed25519: Option<[u8; 32]>,
    pub observed_server_der: Arc<RwLock<Option<Vec<u8>>>>,
    pub observed_server_ed25519: Arc<RwLock<Option<[u8; 32]>>>,
    provider: Arc<CryptoProvider>,
}

impl PinnedServerCertVerifier {
    pub fn new_optional_pinned(expected_ed25519: Option<[u8; 32]>) -> Self {
        Self {
            expected_server_ed25519: expected_ed25519,
            forbidden_self_ed25519: None,
            observed_server_der: Arc::new(RwLock::new(None)),
            observed_server_ed25519: Arc::new(RwLock::new(None)),
            provider: ring_crypto_provider(),
        }
    }

    pub fn new_pinned_ed25519(expected_ed25519: [u8; 32]) -> Self {
        Self::new_optional_pinned(Some(expected_ed25519))
    }

    pub fn new_pairing_tofu() -> Self {
        Self::new_optional_pinned(None)
    }

    pub fn with_forbidden_self_ed25519(mut self, self_ed25519: [u8; 32]) -> Self {
        self.forbidden_self_ed25519 = Some(self_ed25519);
        self
    }
}

impl ServerCertVerifier for PinnedServerCertVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        let Some(actual_ed) = extract_ed25519_pubkey_from_cert_der(end_entity.as_ref()) else {
            return Err(TlsError::General(
                "server identity does not carry an RFC 8410 Ed25519 public key".to_string(),
            ));
        };
        if self
            .forbidden_self_ed25519
            .is_some_and(|self_ed| constant_time_eq_32(&actual_ed, &self_ed))
        {
            return Err(TlsError::General(
                "self-loopback-forbidden (-409): server Ed25519 equals client Ed25519".to_string(),
            ));
        }
        if let Some(expected) = self.expected_server_ed25519
            && !constant_time_eq_32(&actual_ed, &expected)
        {
            return Err(TlsError::General(
                "server Ed25519 public key mismatch against pinned host key".to_string(),
            ));
        }
        if let Ok(mut guard) = self.observed_server_der.write() {
            *guard = Some(end_entity.as_ref().to_vec());
        }
        if let Ok(mut guard) = self.observed_server_ed25519.write() {
            *guard = Some(actual_ed);
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

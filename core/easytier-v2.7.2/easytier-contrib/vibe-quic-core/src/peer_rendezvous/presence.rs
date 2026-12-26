//! Public host discovery over Peer RPC. Possession of a key is not trust:
//! callers still match an existing pin or require explicit pairing.
use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use curve25519_dalek::edwards::CompressedEdwardsY;
use ring::signature::{ED25519, Ed25519KeyPair, UnparsedPublicKey};

use crate::crypto_pair::{VibeIdentity, generate_nonce_16};
use crate::transport_ula::InProcessTunnelEndpoint;

const MAGIC: &[u8; 4] = b"VVD1";
const DOMAIN: &[u8] = b"VVRemote/ET/HostDiscovery/v1";
const DENIED: &str = "peer discovery unavailable";
const SIZE: usize = 32 + 64; // response: Ed25519 public key and signature
const WINDOW: Duration = Duration::from_secs(2);
const PER_PEER: usize = 8;
const GLOBAL: usize = 64;

// A fixed, zero-padded challenge avoids amplification and cannot carry
// variable-length application data or choose the signature's domain.
pub(super) fn is_discovery(wire: &[u8]) -> bool {
    wire.len() == SIZE
        && &wire[..4] == MAGIC
        && wire[12..28] != [0; 16]
        && wire[28..].iter().all(|&b| b == 0)
}

fn challenge(local: u32, peer: u32) -> Result<Vec<u8>, String> {
    if local == 0 || peer == 0 || local == peer {
        return Err(DENIED.into());
    }
    let mut wire = vec![0; SIZE];
    wire[..4].copy_from_slice(MAGIC);
    wire[4..8].copy_from_slice(&local.to_be_bytes());
    wire[8..12].copy_from_slice(&peer.to_be_bytes());
    wire[12..28].copy_from_slice(&generate_nonce_16()?);
    Ok(wire)
}

fn transcript(wire: &[u8], key: &[u8; 32]) -> Vec<u8> {
    [DOMAIN, wire, key].concat()
}

#[derive(Default)]
pub(super) struct Discovery(Mutex<VecDeque<(Instant, u32, [u8; 16])>>);

impl Discovery {
    pub(super) fn answer(
        &self,
        id: &VibeIdentity,
        local: u32,
        peer: u32,
        wire: &[u8],
    ) -> Result<Vec<u8>, String> {
        if local == 0
            || peer == 0
            || local == peer
            || !is_discovery(wire)
            || wire[4..8] != peer.to_be_bytes()
            || wire[8..12] != local.to_be_bytes()
        {
            return Err(DENIED.into());
        }
        {
            let mut recent = self.0.lock().map_err(|_| DENIED)?;
            let now = Instant::now();
            while recent
                .front()
                .is_some_and(|e| now.duration_since(e.0) >= WINDOW)
            {
                recent.pop_front();
            }
            let nonce = wire[12..28].try_into().unwrap();
            if recent.len() >= GLOBAL
                || recent.iter().filter(|e| e.1 == peer).count() >= PER_PEER
                || recent.iter().any(|e| e.1 == peer && e.2 == nonce)
            {
                return Err(DENIED.into());
            }
            recent.push_back((now, peer, nonce));
        }
        let key = &id.ed25519_pubkey;
        let signer = Ed25519KeyPair::from_seed_and_public_key(
            &id.extract_ed25519_private_seed().ok_or(DENIED)?,
            key,
        )
        .map_err(|_| DENIED)?;
        let signature = signer.sign(&transcript(wire, key));
        Ok([key.as_slice(), signature.as_ref()].concat())
    }
}

fn verify(wire: &[u8], reply: &[u8]) -> Result<[u8; 32], String> {
    if reply.len() != SIZE {
        return Err(DENIED.into());
    }
    let key: [u8; 32] = reply[..32].try_into().unwrap();
    let point = CompressedEdwardsY(key).decompress().ok_or(DENIED)?;
    if point.is_small_order() || !point.is_torsion_free() || point.compress().to_bytes() != key {
        return Err(DENIED.into());
    }
    UnparsedPublicKey::new(&ED25519, key)
        .verify(&transcript(wire, &key), &reply[32..])
        .map_err(|_| DENIED)?;
    Ok(key)
}

pub(crate) async fn discover(
    tun: &dyn InProcessTunnelEndpoint,
    peer: u32,
) -> Result<[u8; 32], String> {
    let local = tun.local_peer_id();
    let wire = challenge(local, peer)?;
    let reply = tokio::time::timeout(
        Duration::from_millis(850),
        tun.peer_rendezvous(peer, wire.clone()),
    )
    .await
    .map_err(|_| DENIED)??;
    if tun.local_peer_id() != local {
        return Err(DENIED.into());
    }
    verify(&wire, &reply)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_binds_host_identity_to_both_peers_and_fresh_challenge() {
        let service = Discovery::default();
        let host = VibeIdentity::generate("host").unwrap();
        let wire = challenge(1, 2).unwrap();
        assert!(service.answer(&host, 1, 2, &wire).is_err());
        let reply = service.answer(&host, 2, 1, &wire).unwrap();
        assert_eq!(wire.len(), reply.len());
        assert_eq!(verify(&wire, &reply).unwrap(), host.ed25519_pubkey);
        assert!(service.answer(&host, 2, 1, &wire).is_err());
        assert!(verify(&challenge(1, 2).unwrap(), &reply).is_err());
        for i in [7, 11, 12] {
            let mut changed = wire.clone();
            changed[i] ^= 1;
            assert!(verify(&changed, &reply).is_err());
        }
        assert!(verify(&wire, &reply[..95]).is_err());
        for i in [0, 32, 95] {
            let mut changed = reply.clone();
            changed[i] ^= 1;
            assert!(verify(&wire, &changed).is_err());
        }
    }

    #[test]
    fn discovery_rejects_unexpected_payloads_and_limits_signatures() {
        let service = Discovery::default();
        let host = VibeIdentity::generate("host").unwrap();
        assert!(challenge(1, 1).is_err());
        assert!(challenge(0, 1).is_err());
        let mut wire = challenge(1, 2).unwrap();
        wire[28] = 1;
        assert!(!is_discovery(&wire));
        assert!(service.answer(&host, 2, 1, &wire).is_err());
        for _ in 0..PER_PEER {
            assert!(
                service
                    .answer(&host, 2, 1, &challenge(1, 2).unwrap())
                    .is_ok()
            );
        }
        assert!(
            service
                .answer(&host, 2, 1, &challenge(1, 2).unwrap())
                .is_err()
        );
        assert!(
            service
                .answer(&host, 2, 3, &challenge(3, 2).unwrap())
                .is_ok()
        );
    }
}

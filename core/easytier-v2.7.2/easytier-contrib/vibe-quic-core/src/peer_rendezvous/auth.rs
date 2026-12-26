//! End-to-end protection for pre-session EasyTier peer RPCs. An overlay
//! route is not a VSP grant. Only an already paired device can send candidates.
use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ring::{aead, hkdf};

use crate::crypto_pair::{VibeIdentity, generate_nonce_16};

const MAX_WIRE: usize = 1200;
const TAG: usize = 16;
// version, client peer ID, host peer ID, Unix seconds, random request ID,
// client public key (for grant lookup). All header fields are authenticated.
const HEADER: usize = 4 + 4 + 4 + 8 + 16 + 32;
const MAGIC: &[u8; 4] = b"VVR1";
const SKEW: u64 = 30;
const WINDOW: Duration = Duration::from_secs(2);
const PER_CLIENT: usize = 16;
const GLOBAL: usize = 64;
const DENIED: &str = "peer rendezvous denied";

fn now() -> Result<u64, String> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| DENIED)?
        .as_secs())
}

fn check_ids(local: u32, peer: u32) -> Result<(), String> {
    if local == 0 || peer == 0 || local == peer {
        return Err(DENIED.into());
    }
    Ok(())
}

struct Transaction {
    header: [u8; HEADER],
    prk: hkdf::Prk,
}

impl Transaction {
    fn new(id: &VibeIdentity, remote: &[u8; 32], header: [u8; HEADER]) -> Result<Self, String> {
        if remote == &id.ed25519_pubkey {
            return Err(DENIED.into());
        }
        let shared = id.derive_static_pair_punch_secret(remote).ok_or(DENIED)?;
        let salt = hkdf::Salt::new(hkdf::HKDF_SHA256, b"VVRemote/ET/PeerRendezvous/v1");
        Ok(Self {
            header,
            prk: salt.extract(&shared),
        })
    }

    // Separate request and response keys per random 128-bit transaction.
    // The pair secret already binds both public keys. The header fixes roles.
    fn key(&self, direction: &[u8]) -> Result<aead::LessSafeKey, String> {
        let info = [direction, &self.header[..]];
        let okm = self
            .prk
            .expand(&info, &aead::CHACHA20_POLY1305)
            .map_err(|_| DENIED)?;
        Ok(aead::LessSafeKey::new(okm.into()))
    }

    fn request_nonce(&self) -> &[u8] {
        &self.header[20..32]
    }

    fn seal(&self, direction: &[u8], nonce: &[u8], payload: &[u8]) -> Result<Vec<u8>, String> {
        let mut body = Vec::with_capacity(payload.len() + TAG);
        body.extend_from_slice(payload);
        let nonce = aead::Nonce::try_assume_unique_for_key(nonce).map_err(|_| DENIED)?;
        self.key(direction)?
            .seal_in_place_append_tag(nonce, aead::Aad::from(&self.header), &mut body)
            .map_err(|_| DENIED)?;
        Ok(body)
    }

    fn open(&self, direction: &[u8], nonce: &[u8], body: &[u8]) -> Result<Vec<u8>, String> {
        if !(TAG..=MAX_WIRE).contains(&body.len()) {
            return Err(DENIED.into());
        }
        let mut bytes = body.to_vec();
        let nonce = aead::Nonce::try_assume_unique_for_key(nonce).map_err(|_| DENIED)?;
        let len = self
            .key(direction)?
            .open_in_place(nonce, aead::Aad::from(&self.header), &mut bytes)
            .map_err(|_| DENIED)?
            .len();
        bytes.truncate(len);
        Ok(bytes)
    }
}

pub(super) struct Pending(Transaction, AtomicBool);
pub(super) struct Reply(Transaction);

pub(super) fn request(
    id: &VibeIdentity,
    host: [u8; 32],
    local: u32,
    peer: u32,
    payload: &[u8],
) -> Result<(Vec<u8>, Pending), String> {
    check_ids(local, peer)?;
    if payload.len() > MAX_WIRE - HEADER - TAG {
        return Err(DENIED.into());
    }
    let mut header = [0; HEADER];
    header[..4].copy_from_slice(MAGIC);
    header[4..8].copy_from_slice(&local.to_be_bytes());
    header[8..12].copy_from_slice(&peer.to_be_bytes());
    header[12..20].copy_from_slice(&now()?.to_be_bytes());
    header[20..36].copy_from_slice(&generate_nonce_16()?);
    header[36..].copy_from_slice(&id.ed25519_pubkey);
    let tx = Transaction::new(id, &host, header)?;
    let encrypted = tx.seal(b"request", tx.request_nonce(), payload)?;
    let mut bytes = Vec::with_capacity(HEADER + encrypted.len());
    bytes.extend_from_slice(&header);
    bytes.extend_from_slice(&encrypted);
    Ok((bytes, Pending(tx, AtomicBool::new(false))))
}

impl Pending {
    // A Pending belongs to exactly one bounded RPC call. A reply to a
    // different call, even between the same two devices, won't authenticate.
    pub(super) fn open(&self, reply: &[u8]) -> Result<Vec<u8>, String> {
        if !(aead::NONCE_LEN + TAG..=MAX_WIRE).contains(&reply.len()) {
            return Err(DENIED.into());
        }
        let (nonce, body) = reply.split_at(aead::NONCE_LEN);
        let plain = self.0.open(b"reply", nonce, body)?;
        if self.1.swap(true, Ordering::Relaxed) {
            return Err(DENIED.into());
        }
        Ok(plain)
    }
}

impl Reply {
    pub(super) fn seal(self, payload: &[u8]) -> Result<Vec<u8>, String> {
        if payload.len() > MAX_WIRE - TAG - aead::NONCE_LEN {
            return Err(DENIED.into());
        }
        // An otherwise valid request can arrive again immediately after a
        // host restart. Never reuse a response nonce across those lifetimes.
        let random = generate_nonce_16()?;
        let nonce = &random[..aead::NONCE_LEN];
        let encrypted = self.0.seal(b"reply", nonce, payload)?;
        Ok([nonce, &encrypted].concat())
    }

    pub(super) fn client(&self) -> [u8; 32] {
        self.0.header[36..].try_into().unwrap()
    }
}

#[derive(Default)]
struct History {
    attempts: VecDeque<(Instant, [u8; 32])>,
    seen: VecDeque<(Instant, [u8; 32], [u8; 16])>,
}

impl History {
    fn reserve(&mut self, at: Instant, client: [u8; 32], nonce: [u8; 16]) -> Result<(), String> {
        while self
            .attempts
            .front()
            .is_some_and(|e| at.duration_since(e.0) >= WINDOW)
        {
            self.attempts.pop_front();
        }
        // A timestamp initially at the future edge remains valid across
        // both skew windows. Keep every accepted ID for at least that long.
        let retention = Duration::from_secs(2 * SKEW + 2);
        while self
            .seen
            .front()
            .is_some_and(|e| at.duration_since(e.0) >= retention)
        {
            self.seen.pop_front();
        }
        if self.attempts.len() >= GLOBAL
            || self.attempts.iter().filter(|e| e.1 == client).count() >= PER_CLIENT
            || self.seen.iter().any(|e| e.1 == client && e.2 == nonce)
        {
            return Err(DENIED.into());
        }
        self.attempts.push_back((at, client));
        Ok(())
    }

    fn commit(&mut self, client: [u8; 32], nonce: [u8; 16]) -> Result<(), String> {
        // Recheck under lock after authentication. Never evict a valid
        // transaction early to make room for a new one.
        if self.seen.len() >= 2048 || self.seen.iter().any(|e| e.1 == client && e.2 == nonce) {
            return Err(DENIED.into());
        }
        self.seen.push_back((Instant::now(), client, nonce));
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct Guard(Mutex<History>);

impl Guard {
    pub(super) fn accept(
        &self,
        id: &VibeIdentity,
        local: u32,
        peer: u32,
        wire: &[u8],
        authorized: impl FnOnce(&[u8; 32]) -> bool,
    ) -> Result<(Vec<u8>, Reply), String> {
        check_ids(local, peer)?;
        if !(HEADER + TAG..=MAX_WIRE).contains(&wire.len())
            || &wire[..4] != MAGIC
            || wire[4..8] != peer.to_be_bytes()
            || wire[8..12] != local.to_be_bytes()
            || now()?.abs_diff(u64::from_be_bytes(wire[12..20].try_into().unwrap())) > SKEW
        {
            return Err(DENIED.into());
        }
        let client = wire[36..HEADER].try_into().unwrap();
        if client == id.ed25519_pubkey || !authorized(&client) {
            return Err(DENIED.into());
        }
        let nonce = wire[20..36].try_into().unwrap();
        self.0
            .lock()
            .map_err(|_| DENIED)?
            .reserve(Instant::now(), client, nonce)?;
        let tx = Transaction::new(id, &client, wire[..HEADER].try_into().unwrap())?;
        let payload = tx.open(b"request", tx.request_nonce(), &wire[HEADER..])?;
        self.0.lock().map_err(|_| DENIED)?.commit(client, nonce)?;
        Ok((payload, Reply(tx)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair() -> (VibeIdentity, VibeIdentity) {
        (
            VibeIdentity::generate("controller").unwrap(),
            VibeIdentity::generate("host").unwrap(),
        )
    }

    #[test]
    fn paired_candidates_roundtrip_and_reply_is_bound_to_request() {
        let (client, host) = pair();
        let guard = Guard::default();
        let candidates = b"udp://[2001:db8::1]:47999";
        let send = || request(&client, host.ed25519_pubkey, 1, 2, candidates).unwrap();
        let (wire, pending) = send();
        let (other, other_pending) = send();
        assert_ne!(&wire[20..36], &other[20..36]);
        assert!(!wire.windows(candidates.len()).any(|w| w == candidates));
        let auth = |pk: &[u8; 32]| pk == &client.ed25519_pubkey;
        let (decoded, reply) = guard.accept(&host, 2, 1, &wire, auth).unwrap();
        assert_eq!(decoded, candidates.as_slice());
        assert_eq!(reply.client(), client.ed25519_pubkey);
        assert!(guard.accept(&host, 2, 1, &wire, auth).is_err());
        assert!(pending.open(&wire[HEADER..]).is_err());
        let encrypted = reply.seal(candidates).unwrap();
        assert!(other_pending.open(&encrypted).is_err());
        let mut bad = encrypted.clone();
        bad[0] ^= 1;
        assert!(pending.open(&bad).is_err());
        assert_eq!(pending.open(&encrypted).unwrap(), candidates.as_slice());
        assert!(pending.open(&encrypted).is_err());
    }

    #[test]
    fn overlapping_deliveries_accept_one_request() {
        let (client, host) = pair();
        let guard = Guard::default();
        let (wire, _) = request(&client, host.ed25519_pubkey, 1, 2, b"prepare").unwrap();
        let ready = std::sync::Barrier::new(2);
        let run = || {
            ready.wait();
            guard.accept(&host, 2, 1, &wire, |_| true).is_ok()
        };
        std::thread::scope(|scope| {
            let concurrent = scope.spawn(run);
            let local = run();
            assert_ne!(local, concurrent.join().unwrap());
        });
    }

    #[test]
    fn invalid_request_does_not_consume_the_nonce_or_bypass_grants() {
        let (client, host) = pair();
        let guard = Guard::default();
        let (wire, _) = request(&client, host.ed25519_pubkey, 1, 2, b"prepare").unwrap();
        assert!(guard.accept(&host, 2, 1, &wire, |_| false).is_err());
        assert!(guard.accept(&host, 1, 2, &wire, |_| panic!()).is_err());
        assert!(guard.accept(&host, 2, 3, &wire, |_| panic!()).is_err());
        assert!(guard.accept(&client, 2, 1, &wire, |_| panic!()).is_err());
        assert!(
            guard
                .accept(
                    &VibeIdentity::generate("other").unwrap(),
                    2,
                    1,
                    &wire,
                    |_| true
                )
                .is_err()
        );
        for i in [7, 11, 20, 35, 36, HEADER, wire.len() - 1] {
            let mut bad = wire.clone();
            bad[i] ^= 4;
            let src = u32::from_be_bytes(bad[4..8].try_into().unwrap());
            let dst = u32::from_be_bytes(bad[8..12].try_into().unwrap());
            assert!(guard.accept(&host, dst, src, &bad, |_| true).is_err());
        }
        for time in [0u64, u64::MAX] {
            let mut stale = wire.clone();
            stale[12..20].copy_from_slice(&time.to_be_bytes());
            assert!(guard.accept(&host, 2, 1, &stale, |_| panic!()).is_err());
        }
        assert!(guard.accept(&host, 2, 1, &wire, |_| true).is_ok());
    }

    #[test]
    fn messages_have_a_hard_size_limit_and_distinct_identities() {
        let (client, host) = pair();
        let send = |key, src, dst, size| request(&client, key, src, dst, &vec![7; size]);
        assert!(send(client.ed25519_pubkey, 1, 2, 12).is_err());
        assert!(send([0; 32], 1, 2, 12).is_err());
        for (src, dst) in [(0, 1), (1, 0), (1, 1)] {
            assert!(send(host.ed25519_pubkey, src, dst, 12).is_err());
        }
        let guard = Guard::default();
        let max = MAX_WIRE - HEADER - TAG;
        assert!(send(host.ed25519_pubkey, 1, 2, max + 1).is_err());
        let (wire, pending) = send(host.ed25519_pubkey, 1, 2, max).unwrap();
        assert_eq!(wire.len(), MAX_WIRE);
        for len in [0, HEADER, HEADER + TAG - 1, MAX_WIRE + 1] {
            assert!(
                guard
                    .accept(&host, 2, 1, &vec![0; len], |_| panic!())
                    .is_err()
            );
        }
        let (_, reply) = guard.accept(&host, 2, 1, &wire, |_| true).unwrap();
        const RESPONSE_MAX: usize = MAX_WIRE - TAG - aead::NONCE_LEN;
        let msg = reply.seal(&[7; RESPONSE_MAX]).unwrap();
        assert_eq!(msg.len(), MAX_WIRE);
        assert_eq!(pending.open(&msg).unwrap().len(), RESPONSE_MAX);
    }

    #[test]
    fn admission_is_bounded_and_replay_survives_rate_window() {
        let mut history = History::default();
        let at = Instant::now();
        for i in 0..GLOBAL {
            let device = [(i / PER_CLIENT) as u8; 32];
            history.reserve(at, device, [i as u8; 16]).unwrap();
            if i + 1 == PER_CLIENT {
                assert!(history.reserve(at, device, [255; 16]).is_err());
            }
        }
        assert!(history.reserve(at, [255; 32], [1; 16]).is_err());
        history.commit([1; 32], [1; 16]).unwrap();
        assert!(history.commit([1; 32], [1; 16]).is_err());
        assert!(history.reserve(at + WINDOW, [1; 32], [1; 16]).is_err());
        assert!(history.reserve(at + WINDOW, [1; 32], [2; 16]).is_ok());
        assert!(
            history
                .reserve(at + Duration::from_secs(2 * SKEW + 3), [1; 32], [1; 16])
                .is_ok()
        );
    }
}

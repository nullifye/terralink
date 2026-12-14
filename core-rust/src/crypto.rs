//! Identity, Noise_XX_25519_ChaChaPoly_BLAKE2s sessions and per-call voice ciphers.
//!
//! * Identity = Ed25519 signing key (PeerID = BLAKE2s(ed25519_pub)[..16]) plus an
//!   X25519 Noise static key. The Noise static key is bound to the identity by an
//!   Ed25519 signature carried in Noise XX messages 2 and 3, and the claimed PeerID
//!   is checked against the signer, so a node cannot impersonate another PeerID.
//! * Chat/control traffic uses the Noise transport keys with explicit nonces and a
//!   64-entry sliding replay window (mesh delivery may reorder packets).
//! * Voice uses *separate* ChaCha20-Poly1305 keys derived per call and per direction
//!   from the Noise handshake hash and a random call salt, so voice and chat nonces
//!   can never collide under the same key.

use crate::TerraLinkError;
use blake2::{Blake2s256, Digest};
use chacha20poly1305::{
    aead::{AeadInPlace, KeyInit},
    ChaCha20Poly1305, Key, Nonce, Tag, XChaCha20Poly1305, XNonce,
};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use snow::{params::NoiseParams, Builder, HandshakeState, StatelessTransportState};
use std::{
    collections::HashMap,
    fs,
    io::Write,
    path::Path,
    sync::Mutex,
    time::{Duration, Instant},
};

const NOISE_PATTERN: &str = "Noise_XX_25519_ChaChaPoly_BLAKE2s";
const IDENTITY_CONTEXT: &[u8] = b"TL-noise-v1";
const BROADCAST_CONTEXT: &[u8] = b"TL-bcast-v1";
const VOICE_CONTEXT: &[u8] = b"TL-voice-v1";
const GROUP_CONTEXT: &[u8] = b"TL-group-v1";
const MAIL_CONTEXT: &[u8] = b"TL-mail-v1";
const PEER_ID_CONTEXT: &[u8] = b"TL-peer-id";
const PROOF_LEN: usize = 32 + 64;
const IDENTITY_FILE_LEN: usize = 96;
const PENDING_HANDSHAKE_TTL: Duration = Duration::from_secs(10);
pub const TAG_LEN: usize = 16;
const MAX_NOISE_MSG: usize = 65_535;

fn noise_params() -> NoiseParams {
    // The pattern string is a compile-time constant known to parse.
    NOISE_PATTERN.parse().expect("valid noise pattern")
}

pub fn random_bytes<const N: usize>() -> [u8; N] {
    let mut buf = [0u8; N];
    // getrandom only fails on exotic platforms without an entropy source.
    getrandom::getrandom(&mut buf).expect("OS entropy source unavailable");
    buf
}

fn to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0xf) as usize] as char);
    }
    s
}

/// PeerID = lowercase hex of the first 16 bytes of BLAKE2s(context || ed25519_pub).
pub fn peer_id_from_ed(ed_pub: &[u8; 32]) -> String {
    let mut h = Blake2s256::new();
    h.update(PEER_ID_CONTEXT);
    h.update(ed_pub);
    to_hex(&h.finalize()[..16])
}

pub struct Identity {
    pub peer_id: String,
    signing: SigningKey,
    pub ed_public: [u8; 32],
    noise_private: [u8; 32],
    noise_public: [u8; 32],
}

impl Identity {
    pub fn generate() -> Result<Self, TerraLinkError> {
        let ed_secret: [u8; 32] = random_bytes();
        let kp = Builder::new(noise_params())
            .generate_keypair()
            .map_err(|_| TerraLinkError::CryptoFailure)?;
        let noise_private: [u8; 32] = kp
            .private
            .as_slice()
            .try_into()
            .map_err(|_| TerraLinkError::CryptoFailure)?;
        let noise_public: [u8; 32] = kp
            .public
            .as_slice()
            .try_into()
            .map_err(|_| TerraLinkError::CryptoFailure)?;
        Ok(Self::from_parts(ed_secret, noise_private, noise_public))
    }

    fn from_parts(ed_secret: [u8; 32], noise_private: [u8; 32], noise_public: [u8; 32]) -> Self {
        let signing = SigningKey::from_bytes(&ed_secret);
        let ed_public = signing.verifying_key().to_bytes();
        Self {
            peer_id: peer_id_from_ed(&ed_public),
            signing,
            ed_public,
            noise_private,
            noise_public,
        }
    }

    /// Loads `identity.key` (ed25519 secret || x25519 private || x25519 public) or
    /// creates it on first launch with owner-only permissions.
    pub fn load_or_create(storage_dir: &str) -> Result<Self, TerraLinkError> {
        let path = Path::new(storage_dir).join("identity.key");
        if let Ok(bytes) = fs::read(&path) {
            if bytes.len() == IDENTITY_FILE_LEN {
                let mut a = [0u8; 32];
                let mut b = [0u8; 32];
                let mut c = [0u8; 32];
                a.copy_from_slice(&bytes[..32]);
                b.copy_from_slice(&bytes[32..64]);
                c.copy_from_slice(&bytes[64..96]);
                return Ok(Self::from_parts(a, b, c));
            }
        }

        let id = Self::generate()?;
        let mut data = Vec::with_capacity(IDENTITY_FILE_LEN);
        data.extend_from_slice(&id.signing.to_bytes());
        data.extend_from_slice(&id.noise_private);
        data.extend_from_slice(&id.noise_public);

        let mut opts = fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&path).map_err(|_| TerraLinkError::StorageFailure)?;
        f.write_all(&data).map_err(|_| TerraLinkError::StorageFailure)?;
        Ok(id)
    }

    pub fn sign(&self, msg: &[u8]) -> [u8; 64] {
        self.signing.sign(msg).to_bytes()
    }

    /// Opens mail sealed to this identity with `mail_seal`; None when it isn't for us or was
    /// tampered with.
    pub fn mail_open(&self, sealed: &[u8]) -> Option<Vec<u8>> {
        if sealed.len() < 32 + 24 + TAG_LEN {
            return None;
        }
        let eph: [u8; 32] = sealed[..32].try_into().ok()?;
        let shared = curve25519_dalek::MontgomeryPoint(eph).mul_clamped(self.signing.to_scalar_bytes()).to_bytes();
        if shared == [0u8; 32] {
            return None;
        }
        let mut buf = sealed[56..].to_vec();
        mail_cipher(&shared, &eph, &self.peer_id)
            .decrypt_in_place(XNonce::from_slice(&sealed[32..56]), self.peer_id.as_bytes(), &mut buf)
            .ok()?;
        Some(buf)
    }

    /// ed25519_pub || Ed25519(IDENTITY_CONTEXT || own X25519 static public key)
    fn identity_proof(&self) -> [u8; PROOF_LEN] {
        let mut msg = Vec::with_capacity(IDENTITY_CONTEXT.len() + 32);
        msg.extend_from_slice(IDENTITY_CONTEXT);
        msg.extend_from_slice(&self.noise_public);
        let sig = self.sign(&msg);
        let mut out = [0u8; PROOF_LEN];
        out[..32].copy_from_slice(&self.ed_public);
        out[32..].copy_from_slice(&sig);
        out
    }
}

fn verify_ed(ed_pub: &[u8], msg: &[u8], sig: &[u8]) -> bool {
    let (Ok(pk), Ok(sig)) = (
        <[u8; 32]>::try_from(ed_pub),
        <[u8; 64]>::try_from(sig),
    ) else {
        return false;
    };
    let Ok(vk) = VerifyingKey::from_bytes(&pk) else {
        return false;
    };
    vk.verify(msg, &Signature::from_bytes(&sig)).is_ok()
}

/// Checks that `payload` proves ownership of `remote_static` by the identity whose
/// PeerID is `claimed_peer`.
/// Checks the identity proof and returns the peer's verified Ed25519 public key.
fn verify_identity_proof(payload: &[u8], remote_static: Option<&[u8]>, claimed_peer: &str) -> Option<[u8; 32]> {
    let remote_static = remote_static?;
    if payload.len() != PROOF_LEN {
        return None;
    }
    let ed_pub: [u8; 32] = payload[..32].try_into().ok()?;
    if peer_id_from_ed(&ed_pub) != claimed_peer {
        return None;
    }
    let mut msg = Vec::with_capacity(IDENTITY_CONTEXT.len() + remote_static.len());
    msg.extend_from_slice(IDENTITY_CONTEXT);
    msg.extend_from_slice(remote_static);
    verify_ed(&ed_pub, &msg, &payload[32..]).then_some(ed_pub)
}

/// Canonical, length-prefixed bytes signed for an Emergency Broadcast.
pub fn broadcast_signing_input(message_id: &str, sender_name: &str, text: &str, ts: u64) -> Vec<u8> {
    let mut v = Vec::with_capacity(
        BROADCAST_CONTEXT.len() + 20 + message_id.len() + sender_name.len() + text.len(),
    );
    v.extend_from_slice(BROADCAST_CONTEXT);
    for field in [message_id, sender_name, text] {
        v.extend_from_slice(&(field.len() as u32).to_be_bytes());
        v.extend_from_slice(field.as_bytes());
    }
    v.extend_from_slice(&ts.to_be_bytes());
    v
}

/// Verifies a broadcast signature and that the signing key matches the sender PeerID.
pub fn verify_broadcast(
    sender_id: &str,
    ed_pub: &[u8],
    sig: &[u8],
    message_id: &str,
    sender_name: &str,
    text: &str,
    ts: u64,
) -> bool {
    let Ok(pk) = <[u8; 32]>::try_from(ed_pub) else {
        return false;
    };
    peer_id_from_ed(&pk) == sender_id
        && verify_ed(ed_pub, &broadcast_signing_input(message_id, sender_name, text, ts), sig)
}

// ---------------------------------------------------------------------------
// Groups
// ---------------------------------------------------------------------------

/// Canonical bytes a member signs for a group message: bound to the group, so a message
/// can't be replayed into another group or the Emergency Channel.
pub fn group_signing_input(group_id: &str, message_id: &str, sender_name: &str, text: &str, ts: u64) -> Vec<u8> {
    let mut v = Vec::with_capacity(GROUP_CONTEXT.len() + 24 + group_id.len() + message_id.len() + sender_name.len() + text.len());
    v.extend_from_slice(GROUP_CONTEXT);
    for field in [group_id, message_id, sender_name, text] {
        v.extend_from_slice(&(field.len() as u32).to_be_bytes());
        v.extend_from_slice(field.as_bytes());
    }
    v.extend_from_slice(&ts.to_be_bytes());
    v
}

/// Verifies a group message's signature and that its key belongs to `sender_id`.
#[allow(clippy::too_many_arguments)]
pub fn verify_group_msg(
    sender_id: &str,
    group_id: &str,
    ed_pub: &[u8],
    sig: &[u8],
    message_id: &str,
    sender_name: &str,
    text: &str,
    ts: u64,
) -> bool {
    let Ok(pk) = <[u8; 32]>::try_from(ed_pub) else {
        return false;
    };
    peer_id_from_ed(&pk) == sender_id
        && verify_ed(ed_pub, &group_signing_input(group_id, message_id, sender_name, text, ts), sig)
}

/// The cipher for a group's messages in `epoch`.
fn group_cipher(key: &[u8; 32], epoch: u32) -> XChaCha20Poly1305 {
    let mut h = Blake2s256::new();
    h.update(GROUP_CONTEXT);
    h.update(key);
    h.update(epoch.to_be_bytes());
    let k: [u8; 32] = h.finalize().into();
    XChaCha20Poly1305::new(Key::from_slice(&k))
}

fn group_aad(group_id: &str, epoch: u32, src: &str) -> Vec<u8> {
    let mut v = Vec::with_capacity(group_id.len() + 4 + src.len() + 2);
    v.extend_from_slice(group_id.as_bytes());
    v.push(0);
    v.extend_from_slice(&epoch.to_be_bytes());
    v.extend_from_slice(src.as_bytes());
    v
}

/// Seals a group message from `src`: (24-byte random nonce, ciphertext and tag).
pub fn group_seal(key: &[u8; 32], epoch: u32, group_id: &str, src: &str, plain: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    let nonce = random_bytes::<24>();
    let mut buf = plain.to_vec();
    group_cipher(key, epoch)
        .encrypt_in_place(XNonce::from_slice(&nonce), &group_aad(group_id, epoch, src), &mut buf)
        .ok()?;
    Some((nonce.to_vec(), buf))
}

/// Opens a group message sealed by `src`; None for the wrong key, group, epoch or sender.
pub fn group_open(key: &[u8; 32], epoch: u32, group_id: &str, src: &str, nonce: &[u8], sealed: &[u8]) -> Option<Vec<u8>> {
    if nonce.len() != 24 {
        return None;
    }
    let mut buf = sealed.to_vec();
    group_cipher(key, epoch)
        .decrypt_in_place(XNonce::from_slice(nonce), &group_aad(group_id, epoch, src), &mut buf)
        .ok()?;
    Some(buf)
}

// ---------------------------------------------------------------------------
// Mail: sealed to a recipient's identity key, so it can wait with another device
// ---------------------------------------------------------------------------

fn mail_cipher(shared: &[u8; 32], eph: &[u8; 32], recipient_id: &str) -> XChaCha20Poly1305 {
    let mut h = Blake2s256::new();
    h.update(MAIL_CONTEXT);
    h.update(shared);
    h.update(eph);
    h.update(recipient_id.as_bytes());
    let k: [u8; 32] = h.finalize().into();
    XChaCha20Poly1305::new(Key::from_slice(&k))
}

/// Seals `plain` for the identity whose Ed25519 key is `recipient_ed`: an ephemeral X25519
/// key agreed with the recipient's key (in its Montgomery form). Only the recipient can open
/// it; the device holding it sees nothing but its size. Layout: ephemeral public key (32),
/// nonce (24), ciphertext and tag.
pub fn mail_seal(recipient_ed: &[u8; 32], plain: &[u8]) -> Option<Vec<u8>> {
    let recipient = VerifyingKey::from_bytes(recipient_ed).ok()?.to_montgomery();
    let eph_secret = random_bytes::<32>();
    let eph = curve25519_dalek::MontgomeryPoint::mul_base_clamped(eph_secret).to_bytes();
    let shared = recipient.mul_clamped(eph_secret).to_bytes();
    if shared == [0u8; 32] {
        return None;
    }
    let recipient_id = peer_id_from_ed(recipient_ed);
    let nonce = random_bytes::<24>();
    let mut buf = plain.to_vec();
    mail_cipher(&shared, &eph, &recipient_id)
        .encrypt_in_place(XNonce::from_slice(&nonce), recipient_id.as_bytes(), &mut buf)
        .ok()?;
    let mut out = Vec::with_capacity(56 + buf.len());
    out.extend_from_slice(&eph);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&buf);
    Some(out)
}

/// A short hex digest of `data`, prefixed with `label` (signed in place of a group voice
/// message part's text, so the signature covers the clip).
pub fn digest_hex(label: &str, data: &[u8]) -> String {
    let mut h = Blake2s256::new();
    h.update(data);
    format!("{label}:{}", to_hex(&h.finalize()))
}

/// Canonical bytes the sender signs inside sealed mail: bound to the recipient, so mail can't
/// be re-sealed for someone else under the sender's name.
pub fn mail_signing_input(to: &str, ts: u64, payload: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(MAIL_CONTEXT.len() + 16 + to.len() + payload.len());
    v.extend_from_slice(MAIL_CONTEXT);
    v.extend_from_slice(&(to.len() as u32).to_be_bytes());
    v.extend_from_slice(to.as_bytes());
    v.extend_from_slice(&ts.to_be_bytes());
    v.extend_from_slice(payload);
    v
}

/// Verifies the sender's signature on mail and that its key belongs to `from`.
pub fn verify_mail(from: &str, ed_pub: &[u8], sig: &[u8], to: &str, ts: u64, payload: &[u8]) -> bool {
    let Ok(pk) = <[u8; 32]>::try_from(ed_pub) else {
        return false;
    };
    peer_id_from_ed(&pk) == from && verify_ed(ed_pub, &mail_signing_input(to, ts, payload), sig)
}

// ---------------------------------------------------------------------------
// Replay protection
// ---------------------------------------------------------------------------

#[derive(Default, Debug, Clone, Copy)]
pub struct ReplayWindow {
    highest: u64,
    bitmap: u64,
    init: bool,
}

impl ReplayWindow {
    pub fn check(&self, n: u64) -> bool {
        if !self.init || n > self.highest {
            return true;
        }
        let diff = self.highest - n;
        diff < 64 && (self.bitmap & (1u64 << diff)) == 0
    }

    pub fn commit(&mut self, n: u64) {
        if !self.init {
            self.init = true;
            self.highest = n;
            self.bitmap = 1;
        } else if n > self.highest {
            let shift = n - self.highest;
            self.bitmap = if shift >= 64 { 0 } else { self.bitmap << shift };
            self.bitmap |= 1;
            self.highest = n;
        } else {
            self.bitmap |= 1u64 << (self.highest - n);
        }
    }
}

// ---------------------------------------------------------------------------
// Noise sessions
// ---------------------------------------------------------------------------

struct Session {
    transport: StatelessTransportState,
    tx_nonce: u64,
    rx: ReplayWindow,
    handshake_hash: [u8; 32],
    /// The peer's Ed25519 identity key, verified during the handshake.
    remote_ed: [u8; 32],
}

enum Role {
    Initiator,
    Responder,
}

struct PendingHandshake {
    role: Role,
    state: HandshakeState,
    started: Instant,
}

#[derive(Debug, PartialEq, Eq)]
pub enum HsStep {
    /// Send this handshake message (stage, bytes) back to the peer.
    Reply(u8, Vec<u8>),
    /// Send this final message and the session is now established.
    ReplyEstablished(u8, Vec<u8>),
    /// Session established, nothing to send.
    Established,
    /// Message intentionally ignored (handshake collision tie-break).
    Ignore,
}

#[derive(Debug, PartialEq, Eq)]
pub enum DecryptError {
    NoSession,
    Replay,
    BadCiphertext,
}

pub struct CryptoEngine {
    pub identity: Identity,
    pending: Mutex<HashMap<String, PendingHandshake>>,
    sessions: Mutex<HashMap<String, Session>>,
}

impl CryptoEngine {
    pub fn new(identity: Identity) -> Self {
        Self {
            identity,
            pending: Mutex::new(HashMap::new()),
            sessions: Mutex::new(HashMap::new()),
        }
    }

    #[cfg(test)]
    pub fn peer_id(&self) -> &str {
        &self.identity.peer_id
    }

    pub fn has_session(&self, peer: &str) -> bool {
        self.sessions
            .lock()
            .map(|s| s.contains_key(peer))
            .unwrap_or(false)
    }

    pub fn drop_session(&self, peer: &str) {
        if let Ok(mut s) = self.sessions.lock() {
            s.remove(peer);
        }
    }

    /// The peer's handshake-verified Ed25519 identity key, if a session exists.
    pub fn remote_identity(&self, peer: &str) -> Option<[u8; 32]> {
        self.sessions.lock().ok()?.get(peer).map(|s| s.remote_ed)
    }

    pub fn handshake_hash(&self, peer: &str) -> Option<[u8; 32]> {
        self.sessions.lock().ok()?.get(peer).map(|s| s.handshake_hash)
    }

    fn builder(&self) -> Builder<'_> {
        Builder::new(noise_params()).local_private_key(&self.identity.noise_private)
    }

    /// Starts a handshake towards `peer`. Returns message 1, or `None` when a
    /// handshake with this peer is already in flight (caller should just wait).
    pub fn initiate(&self, peer: &str) -> Result<Option<Vec<u8>>, TerraLinkError> {
        let mut pending = self.pending.lock().map_err(|_| TerraLinkError::CryptoFailure)?;
        if let Some(p) = pending.get(peer) {
            if p.started.elapsed() < PENDING_HANDSHAKE_TTL {
                return Ok(None);
            }
        }
        let mut hs = self
            .builder()
            .build_initiator()
            .map_err(|_| TerraLinkError::CryptoFailure)?;
        let mut out = vec![0u8; 256];
        let len = hs
            .write_message(&[], &mut out)
            .map_err(|_| TerraLinkError::CryptoFailure)?;
        out.truncate(len);
        pending.insert(
            peer.to_string(),
            PendingHandshake {
                role: Role::Initiator,
                state: hs,
                started: Instant::now(),
            },
        );
        Ok(Some(out))
    }

    pub fn on_handshake(&self, peer: &str, stage: u8, msg: &[u8]) -> Result<HsStep, TerraLinkError> {
        let fail = |_| TerraLinkError::CryptoFailure;
        let mut pending = self.pending.lock().map_err(|_| TerraLinkError::CryptoFailure)?;
        let mut payload = [0u8; 512];
        match stage {
            1 => {
                // Collision: both sides initiated. The lower PeerID stays initiator.
                if let Some(p) = pending.get(peer) {
                    if matches!(p.role, Role::Initiator)
                        && p.started.elapsed() < PENDING_HANDSHAKE_TTL
                        && self.identity.peer_id.as_str() < peer
                    {
                        return Ok(HsStep::Ignore);
                    }
                }
                let mut hs = self.builder().build_responder().map_err(fail)?;
                hs.read_message(msg, &mut payload).map_err(fail)?;
                let mut out = vec![0u8; 512];
                let len = hs
                    .write_message(&self.identity.identity_proof(), &mut out)
                    .map_err(fail)?;
                out.truncate(len);
                pending.insert(
                    peer.to_string(),
                    PendingHandshake {
                        role: Role::Responder,
                        state: hs,
                        started: Instant::now(),
                    },
                );
                Ok(HsStep::Reply(2, out))
            }
            2 => {
                let Some(PendingHandshake {
                    role: Role::Initiator,
                    state: mut hs,
                    ..
                }) = pending.remove(peer)
                else {
                    return Err(TerraLinkError::CryptoFailure);
                };
                let n = hs.read_message(msg, &mut payload).map_err(fail)?;
                let remote_ed = verify_identity_proof(&payload[..n], hs.get_remote_static(), peer)
                    .ok_or(TerraLinkError::CryptoFailure)?;
                let mut out = vec![0u8; 512];
                let len = hs
                    .write_message(&self.identity.identity_proof(), &mut out)
                    .map_err(fail)?;
                out.truncate(len);
                drop(pending);
                self.install_session(peer, hs, remote_ed)?;
                Ok(HsStep::ReplyEstablished(3, out))
            }
            3 => {
                let Some(PendingHandshake {
                    role: Role::Responder,
                    state: mut hs,
                    ..
                }) = pending.remove(peer)
                else {
                    return Err(TerraLinkError::CryptoFailure);
                };
                let n = hs.read_message(msg, &mut payload).map_err(fail)?;
                let remote_ed = verify_identity_proof(&payload[..n], hs.get_remote_static(), peer)
                    .ok_or(TerraLinkError::CryptoFailure)?;
                drop(pending);
                self.install_session(peer, hs, remote_ed)?;
                Ok(HsStep::Established)
            }
            _ => Err(TerraLinkError::CryptoFailure),
        }
    }

    fn install_session(&self, peer: &str, hs: HandshakeState, remote_ed: [u8; 32]) -> Result<(), TerraLinkError> {
        if !hs.is_handshake_finished() {
            return Err(TerraLinkError::CryptoFailure);
        }
        let mut handshake_hash = [0u8; 32];
        let hh = hs.get_handshake_hash();
        if hh.len() != 32 {
            return Err(TerraLinkError::CryptoFailure);
        }
        handshake_hash.copy_from_slice(hh);
        let transport = hs
            .into_stateless_transport_mode()
            .map_err(|_| TerraLinkError::CryptoFailure)?;
        self.sessions
            .lock()
            .map_err(|_| TerraLinkError::CryptoFailure)?
            .insert(
                peer.to_string(),
                Session {
                    transport,
                    tx_nonce: 0,
                    rx: ReplayWindow::default(),
                    handshake_hash,
                    remote_ed,
                },
            );
        Ok(())
    }

    /// Output: [8-byte nonce BE] || ciphertext || 16-byte tag
    pub fn encrypt(&self, peer: &str, plaintext: &[u8]) -> Result<Vec<u8>, TerraLinkError> {
        if plaintext.len() + TAG_LEN > MAX_NOISE_MSG {
            return Err(TerraLinkError::InvalidInput);
        }
        let mut sessions = self.sessions.lock().map_err(|_| TerraLinkError::CryptoFailure)?;
        let s = sessions.get_mut(peer).ok_or(TerraLinkError::CryptoFailure)?;
        let nonce = s.tx_nonce;
        s.tx_nonce = s.tx_nonce.checked_add(1).ok_or(TerraLinkError::CryptoFailure)?;
        let mut out = vec![0u8; 8 + plaintext.len() + TAG_LEN];
        out[..8].copy_from_slice(&nonce.to_be_bytes());
        let len = s
            .transport
            .write_message(nonce, plaintext, &mut out[8..])
            .map_err(|_| TerraLinkError::CryptoFailure)?;
        out.truncate(8 + len);
        Ok(out)
    }

    pub fn decrypt(&self, peer: &str, packet: &[u8]) -> Result<Vec<u8>, DecryptError> {
        if packet.len() < 8 + TAG_LEN {
            return Err(DecryptError::BadCiphertext);
        }
        let nonce = u64::from_be_bytes(packet[..8].try_into().map_err(|_| DecryptError::BadCiphertext)?);
        let mut sessions = self.sessions.lock().map_err(|_| DecryptError::NoSession)?;
        let s = sessions.get_mut(peer).ok_or(DecryptError::NoSession)?;
        if !s.rx.check(nonce) {
            return Err(DecryptError::Replay);
        }
        let mut out = vec![0u8; packet.len() - 8];
        let len = s
            .transport
            .read_message(nonce, &packet[8..], &mut out)
            .map_err(|_| DecryptError::BadCiphertext)?;
        s.rx.commit(nonce);
        out.truncate(len);
        Ok(out)
    }
}

// ---------------------------------------------------------------------------
// Voice
// ---------------------------------------------------------------------------

/// Per-call, per-direction ChaCha20-Poly1305 keys for UDP voice frames.
/// Nonce = 4 zero bytes || sequence number (u64 BE); the 12-byte packet header is
/// authenticated as associated data.
pub struct VoiceCipher {
    tx: ChaCha20Poly1305,
    rx: ChaCha20Poly1305,
}

impl VoiceCipher {
    fn direction_key(hh: &[u8; 32], salt: &[u8; 32], sender: &str) -> [u8; 32] {
        let mut h = Blake2s256::new();
        h.update(VOICE_CONTEXT);
        h.update(hh);
        h.update(salt);
        h.update(sender.as_bytes());
        h.finalize().into()
    }

    pub fn derive(hh: &[u8; 32], salt: &[u8; 32], local_id: &str, remote_id: &str) -> Self {
        let tx = Self::direction_key(hh, salt, local_id);
        let rx = Self::direction_key(hh, salt, remote_id);
        Self {
            tx: ChaCha20Poly1305::new(Key::from_slice(&tx)),
            rx: ChaCha20Poly1305::new(Key::from_slice(&rx)),
        }
    }

    fn nonce(seq: u32) -> [u8; 12] {
        let mut n = [0u8; 12];
        n[8..].copy_from_slice(&seq.to_be_bytes());
        n
    }

    /// Encrypts `buf[..len]` in place and appends the tag. Returns the sealed length.
    pub fn seal(&self, header: &[u8; 12], seq: u32, buf: &mut [u8], len: usize) -> Option<usize> {
        if buf.len() < len + TAG_LEN {
            return None;
        }
        let nonce = Self::nonce(seq);
        let tag = self
            .tx
            .encrypt_in_place_detached(Nonce::from_slice(&nonce), header, &mut buf[..len])
            .ok()?;
        buf[len..len + TAG_LEN].copy_from_slice(&tag);
        Some(len + TAG_LEN)
    }

    /// Decrypts `buf` (ciphertext || tag) in place. Returns the plaintext length.
    pub fn open(&self, header: &[u8; 12], seq: u32, buf: &mut [u8]) -> Option<usize> {
        if buf.len() < TAG_LEN {
            return None;
        }
        let len = buf.len() - TAG_LEN;
        let (data, tag) = buf.split_at_mut(len);
        let tag = Tag::from_slice(tag);
        let nonce = Self::nonce(seq);
        self.rx
            .decrypt_in_place_detached(Nonce::from_slice(&nonce), header, data, tag)
            .ok()?;
        Some(len)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_messages_open_only_with_their_key_group_epoch_and_sender() {
        let key = random_bytes::<32>();
        let (g, a) = ("0123456789abcdef0123456789abcdef", "aa".repeat(16));
        let (nonce, sealed) = group_seal(&key, 3, g, &a, b"hello").unwrap();
        assert_eq!(group_open(&key, 3, g, &a, &nonce, &sealed).as_deref(), Some(&b"hello"[..]));
        assert!(group_open(&random_bytes::<32>(), 3, g, &a, &nonce, &sealed).is_none());
        assert!(group_open(&key, 4, g, &a, &nonce, &sealed).is_none());
        assert!(group_open(&key, 3, &"11".repeat(16), &a, &nonce, &sealed).is_none());
        assert!(group_open(&key, 3, g, &"bb".repeat(16), &nonce, &sealed).is_none());
    }

    fn handshake(a: &CryptoEngine, b: &CryptoEngine) {
        let (aid, bid) = (a.peer_id().to_string(), b.peer_id().to_string());
        let m1 = a.initiate(&bid).unwrap().unwrap();
        let HsStep::Reply(2, m2) = b.on_handshake(&aid, 1, &m1).unwrap() else {
            panic!("expected msg2")
        };
        let HsStep::ReplyEstablished(3, m3) = a.on_handshake(&bid, 2, &m2).unwrap() else {
            panic!("expected msg3")
        };
        assert_eq!(b.on_handshake(&aid, 3, &m3).unwrap(), HsStep::Established);
    }

    #[test]
    fn handshake_and_chat_roundtrip() {
        let a = CryptoEngine::new(Identity::generate().unwrap());
        let b = CryptoEngine::new(Identity::generate().unwrap());
        handshake(&a, &b);
        assert_eq!(a.handshake_hash(b.peer_id()), b.handshake_hash(a.peer_id()));

        let c1 = a.encrypt(b.peer_id(), b"hello").unwrap();
        let c2 = a.encrypt(b.peer_id(), b"world").unwrap();
        // out-of-order delivery is accepted, replays are not
        assert_eq!(b.decrypt(a.peer_id(), &c2).unwrap(), b"world");
        assert_eq!(b.decrypt(a.peer_id(), &c1).unwrap(), b"hello");
        assert_eq!(b.decrypt(a.peer_id(), &c1), Err(DecryptError::Replay));
    }

    #[test]
    fn impersonation_is_rejected() {
        let a = CryptoEngine::new(Identity::generate().unwrap());
        let b = CryptoEngine::new(Identity::generate().unwrap());
        let victim = Identity::generate().unwrap().peer_id;
        // `a` thinks it is talking to `victim`, but `b` answers with its own identity.
        let m1 = a.initiate(&victim).unwrap().unwrap();
        let HsStep::Reply(2, m2) = b.on_handshake(a.peer_id(), 1, &m1).unwrap() else {
            panic!()
        };
        assert!(a.on_handshake(&victim, 2, &m2).is_err());
        assert!(!a.has_session(&victim));

        // And `b` cannot claim to be `victim` towards a responder either.
        let c = CryptoEngine::new(Identity::generate().unwrap());
        let m1 = b.initiate(c.peer_id()).unwrap().unwrap();
        let HsStep::Reply(2, m2) = c.on_handshake(&victim, 1, &m1).unwrap() else {
            panic!()
        };
        let HsStep::ReplyEstablished(3, m3) = b.on_handshake(c.peer_id(), 2, &m2).unwrap() else {
            panic!()
        };
        assert!(c.on_handshake(&victim, 3, &m3).is_err());
        assert!(!c.has_session(&victim));
    }

    #[test]
    fn handshake_collision_resolves() {
        let a = CryptoEngine::new(Identity::generate().unwrap());
        let b = CryptoEngine::new(Identity::generate().unwrap());
        let (lo, hi) = if a.peer_id() < b.peer_id() { (&a, &b) } else { (&b, &a) };
        let m1_lo = lo.initiate(hi.peer_id()).unwrap().unwrap();
        let m1_hi = hi.initiate(lo.peer_id()).unwrap().unwrap();
        // lower id ignores the higher id's msg1 and remains initiator
        assert_eq!(lo.on_handshake(hi.peer_id(), 1, &m1_hi).unwrap(), HsStep::Ignore);
        let HsStep::Reply(2, m2) = hi.on_handshake(lo.peer_id(), 1, &m1_lo).unwrap() else {
            panic!()
        };
        let HsStep::ReplyEstablished(3, m3) = lo.on_handshake(hi.peer_id(), 2, &m2).unwrap() else {
            panic!()
        };
        assert_eq!(hi.on_handshake(lo.peer_id(), 3, &m3).unwrap(), HsStep::Established);
        assert!(lo.has_session(hi.peer_id()) && hi.has_session(lo.peer_id()));
    }

    #[test]
    fn voice_seal_open_and_direction_separation() {
        let hh = random_bytes::<32>();
        let salt = random_bytes::<32>();
        let a = VoiceCipher::derive(&hh, &salt, "aa", "bb");
        let b = VoiceCipher::derive(&hh, &salt, "bb", "aa");
        let header = [7u8; 12];
        let mut buf = [0u8; 64];
        buf[..5].copy_from_slice(b"opus!");
        let n = a.seal(&header, 42, &mut buf, 5).unwrap();
        let mut rx = buf[..n].to_vec();
        assert_eq!(b.open(&header, 42, &mut rx), Some(5));
        assert_eq!(&rx[..5], b"opus!");
        // own tx key is not the peer's tx key → a cannot open its own packets
        let mut own = buf[..n].to_vec();
        assert_eq!(a.open(&header, 42, &mut own), None);
        // tampered header fails authentication
        let mut rx2 = buf[..n].to_vec();
        assert_eq!(b.open(&[8u8; 12], 42, &mut rx2), None);
    }

    #[test]
    fn broadcast_signature() {
        let id = Identity::generate().unwrap();
        let sig = id.sign(&broadcast_signing_input("m1", "Alpha", "help", 5));
        assert!(verify_broadcast(&id.peer_id, &id.ed_public, &sig, "m1", "Alpha", "help", 5));
        assert!(!verify_broadcast(&id.peer_id, &id.ed_public, &sig, "m1", "Alpha", "HELP", 5));
        let other = Identity::generate().unwrap();
        assert!(!verify_broadcast(&other.peer_id, &id.ed_public, &sig, "m1", "Alpha", "help", 5));
    }

    #[test]
    fn mail_opens_only_for_its_recipient() {
        let bob = Identity::generate().unwrap();
        let eve = Identity::generate().unwrap();
        let sealed = mail_seal(&bob.ed_public, b"see you at the hut").unwrap();
        assert_eq!(bob.mail_open(&sealed).as_deref(), Some(&b"see you at the hut"[..]));
        assert_eq!(eve.mail_open(&sealed), None);
        let mut tampered = sealed.clone();
        *tampered.last_mut().unwrap() ^= 1;
        assert_eq!(bob.mail_open(&tampered), None);
        assert_eq!(bob.mail_open(&sealed[..40]), None);

        // The sender's signature binds the recipient: it can't be replayed to someone else.
        let alice = Identity::generate().unwrap();
        let sig = alice.sign(&mail_signing_input(&bob.peer_id, 9, b"payload"));
        assert!(verify_mail(&alice.peer_id, &alice.ed_public, &sig, &bob.peer_id, 9, b"payload"));
        assert!(!verify_mail(&alice.peer_id, &alice.ed_public, &sig, &eve.peer_id, 9, b"payload"));
        assert!(!verify_mail(&eve.peer_id, &alice.ed_public, &sig, &bob.peer_id, 9, b"payload"));
    }

    #[test]
    fn replay_window() {
        let mut w = ReplayWindow::default();
        for n in [0u64, 2, 1, 70] {
            assert!(w.check(n));
            w.commit(n);
        }
        assert!(!w.check(2));
        assert!(!w.check(1)); // too old (70 - 1 >= 64)
        assert!(w.check(69));
    }
}

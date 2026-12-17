//! UKEY2, Google's key exchange (github.com/google/ukey2): P-256 keys, with the client's key
//! committed to in advance so that nobody in between can steer the 4-digit code.

use crate::{
    endpoint::random,
    error::{Error, Result},
    proto::*,
    secure::{hkdf, Keys},
    wire::{read_frame, write_frame, LinkRead, MAX_PLAIN_FRAME},
};
use p256::{
    ecdh::diffie_hellman,
    elliptic_curve::{sec1::ToSec1Point, Generate},
    PublicKey, SecretKey,
};
use prost::Message;
use sha2::{Digest, Sha256, Sha512};
use std::{io::Write, time::Instant};

const NEXT_PROTOCOL: &str = "AES_256_CBC-HMAC_SHA256";

/// A failed step, with the alert to send back.
struct Refused(i32, &'static str);

pub(crate) fn new_key() -> SecretKey {
    SecretKey::generate()
}

/// The two coordinates of a public key, 32 bytes each.
pub(crate) fn coordinates(key: &PublicKey) -> Result<(Vec<u8>, Vec<u8>)> {
    let point = key.to_sec1_point(false);
    match (point.x(), point.y()) {
        (Some(x), Some(y)) => Ok((x.to_vec(), y.to_vec())),
        _ => Err(Error::Internal),
    }
}

fn encode_key(key: &PublicKey) -> Result<Vec<u8>> {
    let (x, y) = coordinates(key)?;
    Ok(GenericPublicKey { key_type: KEY_EC_P256, ec_p256: Some(EcP256PublicKey { x: signed(x), y: signed(y) }) }
        .encode_to_vec())
}

/// Java's BigInteger form: shortest, with a zero in front when the top bit is set.
fn signed(b: Vec<u8>) -> Vec<u8> {
    let mut v: Vec<u8> = b.into_iter().skip_while(|b| *b == 0).collect();
    if v.first().is_none_or(|b| b & 0x80 != 0) {
        v.insert(0, 0);
    }
    v
}

fn decode_key(data: &[u8]) -> Option<PublicKey> {
    let key = GenericPublicKey::decode(data).ok().filter(|k| k.key_type == KEY_EC_P256)?.ec_p256?;
    let mut point = vec![4u8];
    for part in [&key.x, &key.y] {
        let digits: Vec<u8> = part.iter().copied().skip_while(|b| *b == 0).collect();
        point.extend(std::iter::repeat_n(0, 32usize.checked_sub(digits.len())?));
        point.extend(digits);
    }
    // Also checks that the point is on the curve.
    PublicKey::from_sec1_bytes(&point).ok()
}

fn wrap(message_type: i32, data: Vec<u8>) -> Vec<u8> {
    Ukey2Message { message_type: Some(message_type), message_data: Some(data) }.encode_to_vec()
}

fn unwrap_message(raw: &[u8], want: i32) -> std::result::Result<Vec<u8>, Refused> {
    let m = Ukey2Message::decode(raw).map_err(|_| Refused(alert::BAD_MESSAGE, "unreadable key exchange"))?;
    if m.message_type != Some(want) {
        return Err(Refused(alert::BAD_MESSAGE_TYPE, "unexpected key exchange step"));
    }
    m.message_data.ok_or(Refused(alert::BAD_MESSAGE_DATA, "empty key exchange step"))
}

fn refuse(w: &mut dyn Write, r: Refused) -> Error {
    let _ = write_frame(w, &wrap(ukey_type::ALERT, Ukey2Alert { alert_type: Some(r.0) }.encode_to_vec()));
    Error::Protocol(r.1)
}

fn keys(ours: &SecretKey, theirs: &PublicKey, m1: &[u8], m2: &[u8], server: bool) -> Result<Keys> {
    let shared = diffie_hellman(ours.to_nonzero_scalar(), theirs.as_affine());
    let secret = Sha256::digest(shared.raw_secret_bytes());
    let info = [m1, m2].concat();
    Ok(Keys {
        auth: hkdf(&secret, b"UKEY2 v1 auth", &info)?,
        next: hkdf(&secret, b"UKEY2 v1 next", &info)?,
        server,
    })
}

/// The side that connected (the sender of the files).
pub(crate) fn client(r: &mut dyn LinkRead, w: &mut dyn Write, deadline: Instant) -> Result<Keys> {
    let key = new_key();
    let finish = wrap(
        ukey_type::CLIENT_FINISH,
        Ukey2ClientFinished { public_key: Some(encode_key(&key.public_key())?) }.encode_to_vec(),
    );
    let init = wrap(
        ukey_type::CLIENT_INIT,
        Ukey2ClientInit {
            version: Some(1),
            random: Some(random::<32>()?.to_vec()),
            cipher_commitments: vec![CipherCommitment {
                handshake_cipher: Some(CIPHER_P256_SHA512),
                commitment: Some(Sha512::digest(&finish).to_vec()),
            }],
            next_protocol: Some(NEXT_PROTOCOL.into()),
        }
        .encode_to_vec(),
    );
    write_frame(w, &init)?;
    let reply = read_frame(r, MAX_PLAIN_FRAME, deadline)?;
    let theirs = server_key(&reply).map_err(|e| refuse(w, e))?;
    write_frame(w, &finish)?;
    keys(&key, &theirs, &init, &reply, false)
}

fn server_key(raw: &[u8]) -> std::result::Result<PublicKey, Refused> {
    let data = unwrap_message(raw, ukey_type::SERVER_INIT)?;
    let m = Ukey2ServerInit::decode(data.as_slice())
        .map_err(|_| Refused(alert::BAD_MESSAGE_DATA, "unreadable server key"))?;
    if m.version != Some(1) {
        return Err(Refused(alert::BAD_VERSION, "unknown key exchange version"));
    }
    if m.random.is_none_or(|r| r.len() != 32) {
        return Err(Refused(alert::BAD_RANDOM, "bad random value"));
    }
    if m.handshake_cipher != Some(CIPHER_P256_SHA512) {
        return Err(Refused(alert::BAD_HANDSHAKE_CIPHER, "unknown cipher"));
    }
    m.public_key.as_deref().and_then(decode_key).ok_or(Refused(alert::BAD_PUBLIC_KEY, "bad public key"))
}

/// The side that was connected to (the receiver of the files).
pub(crate) fn server(r: &mut dyn LinkRead, w: &mut dyn Write, deadline: Instant) -> Result<Keys> {
    let init = read_frame(r, MAX_PLAIN_FRAME, deadline)?;
    let commitment = client_commitment(&init).map_err(|e| refuse(w, e))?;
    let key = new_key();
    let reply = wrap(
        ukey_type::SERVER_INIT,
        Ukey2ServerInit {
            version: Some(1),
            random: Some(random::<32>()?.to_vec()),
            handshake_cipher: Some(CIPHER_P256_SHA512),
            public_key: Some(encode_key(&key.public_key())?),
        }
        .encode_to_vec(),
    );
    write_frame(w, &reply)?;
    let finish = read_frame(r, MAX_PLAIN_FRAME, deadline)?;
    if Sha512::digest(&finish).as_slice() != commitment.as_slice() {
        return Err(Error::Protocol("the key doesn't match its commitment"));
    }
    let data = unwrap_message(&finish, ukey_type::CLIENT_FINISH).map_err(|e| Error::Protocol(e.1))?;
    let theirs = Ukey2ClientFinished::decode(data.as_slice())
        .ok()
        .and_then(|m| decode_key(m.public_key.as_deref()?))
        .ok_or(Error::Protocol("bad public key"))?;
    keys(&key, &theirs, &init, &reply, true)
}

fn client_commitment(raw: &[u8]) -> std::result::Result<Vec<u8>, Refused> {
    let data = unwrap_message(raw, ukey_type::CLIENT_INIT)?;
    let m = Ukey2ClientInit::decode(data.as_slice())
        .map_err(|_| Refused(alert::BAD_MESSAGE_DATA, "unreadable client offer"))?;
    if m.version != Some(1) {
        return Err(Refused(alert::BAD_VERSION, "unknown key exchange version"));
    }
    if m.random.is_none_or(|r| r.len() != 32) {
        return Err(Refused(alert::BAD_RANDOM, "bad random value"));
    }
    if m.next_protocol.as_deref() != Some(NEXT_PROTOCOL) {
        return Err(Refused(alert::BAD_NEXT_PROTOCOL, "unknown encryption"));
    }
    m.cipher_commitments
        .into_iter()
        .find(|c| c.handshake_cipher == Some(CIPHER_P256_SHA512))
        .and_then(|c| c.commitment)
        .ok_or(Refused(alert::BAD_HANDSHAKE_CIPHER, "no common cipher"))
}

//! The encrypted layer: every frame after the key exchange is a signed, encrypted SecureMessage
//! with a sequence number.

use crate::{
    endpoint::random,
    error::{Error, Result},
    proto::*,
};
use aes::Aes256;
use bytes::Bytes;
use cbc::cipher::{block_padding::Pkcs7, BlockModeDecrypt, BlockModeEncrypt, KeyIvInit};
use hkdf::Hkdf;
use hmac::{Hmac, KeyInit, Mac};
use prost::Message;
use sha2::Sha256;

type HmacSha256 = Hmac<Sha256>;

/// SHA-256("D2D")
const D2D_SALT: [u8; 32] = [
    0x82, 0xAA, 0x55, 0xA0, 0xD3, 0x97, 0xF8, 0x83, 0x46, 0xCA, 0x1C, 0xEE, 0x8D, 0x39, 0x09, 0xB9, 0x5F, 0x13, 0xFA,
    0x7D, 0xEB, 0x1D, 0x4A, 0xB3, 0x83, 0x76, 0xB8, 0x25, 0x6D, 0xA8, 0x55, 0x10,
];
/// SHA-256("SecureMessage")
const SECURE_MESSAGE_SALT: [u8; 32] = [
    0xBF, 0x9D, 0x2A, 0x53, 0xC6, 0x36, 0x16, 0xD7, 0x5D, 0xB0, 0xA7, 0x16, 0x5B, 0x91, 0xC1, 0xEF, 0x73, 0xE5, 0x37,
    0xF2, 0x42, 0x74, 0x05, 0xFA, 0x23, 0x61, 0x0A, 0x4B, 0xE6, 0x57, 0x64, 0x2E,
];

pub(crate) fn hkdf<const N: usize>(ikm: &[u8], salt: &[u8], info: &[u8]) -> Result<[u8; N]> {
    let mut out = [0u8; N];
    Hkdf::<Sha256>::new(Some(salt), ikm).expand(info, &mut out).map_err(|_| Error::Internal)?;
    Ok(out)
}

/// What the key exchange produces.
pub(crate) struct Keys {
    pub auth: [u8; 32],
    pub next: [u8; 32],
    pub server: bool,
}

impl Keys {
    /// The 4-digit code both devices show.
    pub fn pin(&self) -> String {
        let (mut hash, mut mult) = (0i32, 1i32);
        for b in self.auth {
            hash = (hash + i32::from(b as i8) * mult) % 9973;
            mult = (mult * 31) % 9973;
        }
        format!("{:04}", hash.abs())
    }

    pub fn split(&self) -> Result<(Sealer, Opener)> {
        let client: [u8; 32] = hkdf(&self.next, &D2D_SALT, b"client")?;
        let server: [u8; 32] = hkdf(&self.next, &D2D_SALT, b"server")?;
        let (ours, theirs) = if self.server { (server, client) } else { (client, server) };
        let mac = |key: &[u8; 32]| -> Result<HmacSha256> {
            let k: [u8; 32] = hkdf(key, &SECURE_MESSAGE_SALT, b"SIG:1")?;
            HmacSha256::new_from_slice(&k).map_err(|_| Error::Internal)
        };
        let metadata = GcmMetadata { message_type: GCM_DEVICE_TO_DEVICE_MESSAGE, version: Some(1) }.encode_to_vec();
        Ok((
            Sealer { key: hkdf(&ours, &SECURE_MESSAGE_SALT, b"ENC:2")?, mac: mac(&ours)?, seq: 0, metadata },
            Opener { key: hkdf(&theirs, &SECURE_MESSAGE_SALT, b"ENC:2")?, mac: mac(&theirs)?, seq: 0 },
        ))
    }
}

pub(crate) struct Sealer {
    key: [u8; 32],
    mac: HmacSha256,
    seq: i32,
    metadata: Vec<u8>,
}

impl Sealer {
    pub fn seal(&mut self, frame: &OfflineFrame) -> Result<Vec<u8>> {
        self.seq = self.seq.checked_add(1).ok_or(Error::Internal)?;
        let plain =
            DeviceToDeviceMessage { message: Some(frame.encode_to_vec().into()), sequence_number: Some(self.seq) }
                .encode_to_vec();
        let iv: [u8; 16] = random()?;
        let body =
            cbc::Encryptor::<Aes256>::new(&self.key.into(), &iv.into()).encrypt_padded_vec::<Pkcs7>(&plain);
        let header_and_body: Bytes = HeaderAndBody {
            header: Header {
                signature_scheme: SIG_HMAC_SHA256,
                encryption_scheme: ENC_AES_256_CBC,
                iv: Some(iv.to_vec()),
                public_metadata: Some(self.metadata.clone()),
            },
            body: body.into(),
        }
        .encode_to_vec()
        .into();
        let mut mac = self.mac.clone();
        mac.update(&header_and_body);
        let signature = Bytes::copy_from_slice(&mac.finalize().into_bytes());
        Ok(SecureMessage { header_and_body, signature }.encode_to_vec())
    }
}

pub(crate) struct Opener {
    key: [u8; 32],
    mac: HmacSha256,
    seq: i32,
}

impl Opener {
    pub fn open(&mut self, data: Bytes) -> Result<OfflineFrame> {
        const BAD: Error = Error::Protocol("unreadable encrypted message");
        let msg = SecureMessage::decode(data).map_err(|_| BAD)?;
        // Nothing below this check runs on data from anyone but the other device.
        let mut mac = self.mac.clone();
        mac.update(&msg.header_and_body);
        mac.verify_slice(&msg.signature).map_err(|_| Error::Protocol("wrong signature"))?;
        let hb = HeaderAndBody::decode(msg.header_and_body).map_err(|_| BAD)?;
        if hb.header.signature_scheme != SIG_HMAC_SHA256 || hb.header.encryption_scheme != ENC_AES_256_CBC {
            return Err(Error::Protocol("unknown encryption"));
        }
        let iv: [u8; 16] = hb.header.iv.as_deref().and_then(|v| v.try_into().ok()).ok_or(BAD)?;
        let plain = cbc::Decryptor::<Aes256>::new(&self.key.into(), &iv.into())
            .decrypt_padded_vec::<Pkcs7>(&hb.body)
            .map_err(|_| BAD)?;
        let d2d = DeviceToDeviceMessage::decode(Bytes::from(plain)).map_err(|_| BAD)?;
        self.seq = self.seq.checked_add(1).ok_or(Error::Internal)?;
        if d2d.sequence_number != Some(self.seq) {
            return Err(Error::Protocol("wrong sequence number"));
        }
        OfflineFrame::decode(d2d.message.ok_or(BAD)?).map_err(|_| BAD)
    }
}

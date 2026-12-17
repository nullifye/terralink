//! Sending by QR code: the other device scans it, becomes visible and can be recognised. Also
//! how a phone is reached that a Mac app can't wake over Bluetooth.

use crate::{
    endpoint::EndpointInfo,
    error::{Error, Result},
    secure::hkdf,
    ukey::{coordinates, new_key},
};
use aes_gcm::{
    aead::{Aead, KeyInit, Payload},
    Aes128Gcm,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use p256::ecdsa::{signature::Signer, Signature, SigningKey};

pub struct QrKey {
    signing: SigningKey,
    data: Vec<u8>,
    token: [u8; 16],
    name_key: [u8; 16],
}

impl QrKey {
    pub fn new() -> Result<Self> {
        let key = new_key();
        let (x, y) = coordinates(&key.public_key())?;
        // A 2-byte version, then the compressed public key.
        let sign = if y.last().is_some_and(|b| b & 1 == 1) { 3 } else { 2 };
        let data = [vec![0, 0, sign], x].concat();
        let (token, name_key) = tokens(&data)?;
        Ok(Self { signing: SigningKey::from(&key), data, token, name_key })
    }

    pub fn url(&self) -> String {
        format!("https://quickshare.google/qrcode#key={}", URL_SAFE_NO_PAD.encode(&self.data))
    }

    /// Whether `info` belongs to the device that scanned this code, and its name. A hidden device
    /// sends its name encrypted.
    pub fn matches(&self, info: &EndpointInfo) -> Option<String> {
        let qr = info.qr.as_deref()?;
        if qr == self.token {
            return Some(info.name.clone().unwrap_or_default());
        }
        let (nonce, sealed) = qr.split_first_chunk::<12>()?;
        let cipher = Aes128Gcm::new(&self.name_key.into());
        let name = cipher.decrypt(&(*nonce).into(), Payload { msg: sealed, aad: &self.token }).ok()?;
        Some(crate::endpoint::clean_label(&String::from_utf8_lossy(&name)))
    }

    /// Proves to the other device that we made the code it scanned.
    pub(crate) fn sign(&self, auth: &[u8]) -> Vec<u8> {
        let s: Signature = self.signing.sign(auth);
        s.to_bytes().to_vec()
    }
}

fn tokens(data: &[u8]) -> Result<([u8; 16], [u8; 16])> {
    Ok((hkdf(data, &[], b"advertisingContext")?, hkdf(data, &[], b"encryptionKey")?))
}

/// A QR code as rows of squares, true for dark. Every app draws the same one.
pub fn qr_squares(text: &str) -> Result<Vec<Vec<bool>>> {
    let code =
        qrcodegen::QrCode::encode_text(text, qrcodegen::QrCodeEcc::Medium).map_err(|_| Error::Internal)?;
    let n = code.size();
    Ok((0..n).map(|y| (0..n).map(|x| code.get_module(x, y)).collect()).collect())
}

#[cfg(test)]
pub(crate) fn tokens_for_test(data: &[u8]) -> Result<([u8; 16], [u8; 16])> {
    tokens(data)
}

//! How a device names itself on the network: the mDNS service name and the "endpoint info".

use crate::error::{Error, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};

pub const SERVICE_TYPE: &str = "_FC9F5ED42C8A._tcp";
/// The key of the TXT record that holds the endpoint info.
pub const TXT_KEY: &str = "n";

/// SHA-256("NearbySharing"), first 3 bytes.
pub(crate) const SERVICE_ID: [u8; 3] = [0xFC, 0x9F, 0x5E];
const PCP: u8 = 0x23;
const MAX_NAME: usize = 120;
const TLV_QR: u8 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceType {
    Unknown,
    Phone,
    Tablet,
    Laptop,
}

impl DeviceType {
    fn bits(self) -> u8 {
        match self {
            DeviceType::Unknown => 0,
            DeviceType::Phone => 1,
            DeviceType::Tablet => 2,
            DeviceType::Laptop => 3,
        }
    }

    fn from_bits(b: u8) -> Self {
        match b {
            1 | 5 => DeviceType::Phone,
            2 => DeviceType::Tablet,
            3 => DeviceType::Laptop,
            _ => DeviceType::Unknown,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Os {
    Android,
    Windows,
    Apple,
}

impl Os {
    pub(crate) fn wire(self) -> i32 {
        match self {
            Os::Android => 1,
            Os::Windows => 3,
            Os::Apple => 4,
        }
    }
}

/// How this device shows itself to others.
#[derive(Clone, Debug)]
pub struct Profile {
    pub name: String,
    pub device: DeviceType,
    pub os: Os,
    /// Four random letters or digits; a new one for each run.
    pub endpoint_id: [u8; 4],
}

impl Profile {
    pub fn new(name: &str, device: DeviceType, os: Os) -> Result<Self> {
        const ALPHABET: &[u8; 62] = b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";
        let mut endpoint_id = [0u8; 4];
        for b in &mut endpoint_id {
            // 248 is the largest multiple of 62 in a byte: keeps every letter equally likely.
            *b = loop {
                let [r] = random::<1>()?;
                if let Some(c) = ALPHABET.get(usize::from(r % 62)).filter(|_| r < 248) {
                    break *c;
                }
            };
        }
        Ok(Self { name: cut(name.trim(), MAX_NAME).to_string(), device, os, endpoint_id })
    }

    pub fn endpoint_id_str(&self) -> String {
        self.endpoint_id.iter().map(|b| char::from(*b)).collect()
    }

    /// The mDNS instance name.
    pub fn service_name(&self) -> String {
        let mut b = Vec::with_capacity(10);
        b.push(PCP);
        b.extend_from_slice(&self.endpoint_id);
        b.extend_from_slice(&SERVICE_ID);
        b.extend_from_slice(&[0, 0]);
        URL_SAFE_NO_PAD.encode(b)
    }

    pub fn endpoint_info(&self) -> Result<Vec<u8>> {
        let name = cut(&self.name, MAX_NAME).as_bytes();
        let mut b = Vec::with_capacity(18 + name.len());
        b.push(self.device.bits() << 1);
        // Only means something to devices on the same Google account.
        b.extend_from_slice(&random::<16>()?);
        b.push(u8::try_from(name.len()).map_err(|_| Error::Internal)?);
        b.extend_from_slice(name);
        Ok(b)
    }

    /// The value of the TXT record.
    pub fn txt(&self) -> Result<String> {
        Ok(URL_SAFE_NO_PAD.encode(self.endpoint_info()?))
    }
}

/// What another device says about itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EndpointInfo {
    /// None when the device is hidden.
    pub name: Option<String>,
    pub device: DeviceType,
    pub qr: Option<Vec<u8>>,
}

impl EndpointInfo {
    pub fn parse(b: &[u8]) -> Option<Self> {
        let (&head, rest) = b.split_first()?;
        let mut rest = rest.get(16..)?;
        let name = if head & 0x10 == 0 {
            let (&len, after) = rest.split_first()?;
            let (name, after) = after.split_at_checked(usize::from(len))?;
            rest = after;
            Some(clean_label(&String::from_utf8_lossy(name)))
        } else {
            None
        };
        let mut qr = None;
        while let [kind, len, after @ ..] = rest {
            let Some((value, after)) = after.split_at_checked(usize::from(*len)) else { break };
            if *kind == TLV_QR {
                qr = Some(value.to_vec());
            }
            rest = after;
        }
        Some(Self { name, device: DeviceType::from_bits((head >> 1) & 7), qr })
    }

    pub fn parse_txt(txt: &str) -> Option<Self> {
        Self::parse(&URL_SAFE_NO_PAD.decode(txt.trim_end_matches('=')).ok()?)
    }
}

/// The endpoint id in an mDNS instance name, or None if it isn't a Quick Share device.
pub fn endpoint_id_of(service_name: &str) -> Option<String> {
    let b = URL_SAFE_NO_PAD.decode(service_name.trim_end_matches('=')).ok()?;
    match b.as_slice() {
        [PCP, id @ .., a, b, c, _, _] if [*a, *b, *c] == SERVICE_ID && id.len() == 4 && id.is_ascii() => {
            Some(id.iter().map(|b| char::from(*b)).collect())
        }
        _ => None,
    }
}

/// A name from another device, safe to show on one line.
pub fn clean_label(s: &str) -> String {
    let one_line: String = s.chars().filter(|c| !is_unsafe_char(*c)).collect();
    cut(one_line.trim(), 2 * MAX_NAME).to_string()
}

/// Control characters, and the invisible ones that reorder text ("gpj.exe" shown as "exe.jpg").
pub(crate) fn is_unsafe_char(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}')
}

/// At most `max` bytes, cut between characters.
pub(crate) fn cut(s: &str, max: usize) -> &str {
    let mut end = max.min(s.len());
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s.get(..end).unwrap_or("")
}

pub(crate) fn random<const N: usize>() -> Result<[u8; N]> {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).map_err(|_| Error::Internal)?;
    Ok(b)
}

pub(crate) fn random_id() -> Result<i64> {
    Ok(i64::from_le_bytes(random()?))
}

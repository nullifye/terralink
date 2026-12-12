//! The few Meshtastic client-API protobuf messages TerraLink needs, encoded by hand.
//!
//! Field numbers follow `meshtastic/mesh.proto`: ToRadio, FromRadio, MeshPacket, Data, MyNodeInfo
//! and QueueStatus. Unknown fields are skipped, so newer firmware stays compatible.

/// Port for apps that aren't registered with Meshtastic. Other apps ignore these packets.
pub const PRIVATE_APP: u32 = 256;
pub const BROADCAST: u32 = 0xFFFF_FFFF;

/// A packet to send (ToRadio.packet).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutPacket {
    pub to: u32,
    pub id: u32,
    pub hop_limit: u32,
    pub want_ack: bool,
    pub payload: Vec<u8>,
}

/// A packet received from the mesh (FromRadio.packet with a decoded PRIVATE_APP payload).
#[derive(Debug, Clone, PartialEq)]
pub struct InPacket {
    pub from: u32,
    pub to: u32,
    pub portnum: u32,
    pub payload: Vec<u8>,
    pub rx_rssi: i32,
}

/// What one FromRadio message says. Several can be set at once on odd firmware; all are applied.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct FromRadio {
    pub packet: Option<InPacket>,
    pub my_node_num: Option<u32>,
    pub config_complete_id: Option<u32>,
    pub rebooted: bool,
    /// Free slots in the radio's transmit queue.
    pub queue_free: Option<u32>,
}

// ---------------------------------------------------------------------------
// Encoding
// ---------------------------------------------------------------------------

fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

fn put_key(out: &mut Vec<u8>, field: u32, wire: u8) {
    put_varint(out, (u64::from(field) << 3) | u64::from(wire));
}

fn put_uint(out: &mut Vec<u8>, field: u32, v: u64) {
    put_key(out, field, 0);
    put_varint(out, v);
}

fn put_fixed32(out: &mut Vec<u8>, field: u32, v: u32) {
    put_key(out, field, 5);
    out.extend_from_slice(&v.to_le_bytes());
}

fn put_bytes(out: &mut Vec<u8>, field: u32, b: &[u8]) {
    put_key(out, field, 2);
    put_varint(out, b.len() as u64);
    out.extend_from_slice(b);
}

/// `ToRadio { want_config_id }`: starts the configuration download.
pub fn want_config(id: u32) -> Vec<u8> {
    let mut out = Vec::new();
    put_uint(&mut out, 3, u64::from(id));
    out
}

/// `ToRadio { packet: MeshPacket { to, id, hop_limit, want_ack, decoded: Data { PRIVATE_APP, payload } } }`.
pub fn to_radio_packet(p: &OutPacket) -> Vec<u8> {
    let mut data = Vec::with_capacity(p.payload.len() + 8);
    put_uint(&mut data, 1, u64::from(PRIVATE_APP));
    put_bytes(&mut data, 2, &p.payload);

    let mut mesh = Vec::with_capacity(data.len() + 24);
    put_fixed32(&mut mesh, 2, p.to);
    put_bytes(&mut mesh, 4, &data);
    put_fixed32(&mut mesh, 6, p.id);
    if p.hop_limit > 0 {
        put_uint(&mut mesh, 9, u64::from(p.hop_limit));
    }
    if p.want_ack {
        put_uint(&mut mesh, 10, 1);
    }

    let mut out = Vec::with_capacity(mesh.len() + 4);
    put_bytes(&mut out, 1, &mesh);
    out
}

// ---------------------------------------------------------------------------
// Decoding
// ---------------------------------------------------------------------------

enum Value<'a> {
    Varint(u64),
    Fixed32(u32),
    Fixed64,
    Bytes(&'a [u8]),
}

struct Reader<'a> {
    b: &'a [u8],
}

impl<'a> Reader<'a> {
    fn varint(&mut self) -> Option<u64> {
        let mut v = 0u64;
        for shift in (0..64).step_by(7) {
            let (&byte, rest) = self.b.split_first()?;
            self.b = rest;
            v |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Some(v);
            }
        }
        None
    }

    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        if self.b.len() < n {
            return None;
        }
        let (head, rest) = self.b.split_at(n);
        self.b = rest;
        Some(head)
    }

    /// Next (field, value); None at the end. Malformed input also ends the message.
    fn field(&mut self) -> Option<(u32, Value<'a>)> {
        if self.b.is_empty() {
            return None;
        }
        let key = self.varint()?;
        let field = u32::try_from(key >> 3).ok()?;
        let value = match key & 7 {
            0 => Value::Varint(self.varint()?),
            1 => {
                self.take(8)?;
                Value::Fixed64
            }
            2 => {
                let n = usize::try_from(self.varint()?).ok()?;
                Value::Bytes(self.take(n)?)
            }
            5 => {
                let b = self.take(4)?;
                Value::Fixed32(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            }
            _ => return None,
        };
        Some((field, value))
    }
}

fn fields(b: &[u8]) -> impl Iterator<Item = (u32, Value<'_>)> {
    let mut r = Reader { b };
    std::iter::from_fn(move || r.field())
}

fn decode_packet(b: &[u8]) -> Option<InPacket> {
    let mut p = InPacket { from: 0, to: 0, portnum: 0, payload: Vec::new(), rx_rssi: 0 };
    let mut decoded = false;
    for (f, v) in fields(b) {
        match (f, v) {
            (1, Value::Fixed32(x)) => p.from = x,
            (2, Value::Fixed32(x)) => p.to = x,
            (4, Value::Bytes(data)) => {
                decoded = true;
                for (df, dv) in fields(data) {
                    match (df, dv) {
                        (1, Value::Varint(x)) => p.portnum = x as u32,
                        (2, Value::Bytes(x)) => p.payload = x.to_vec(),
                        _ => {}
                    }
                }
            }
            // int32 travels as a sign-extended varint.
            (12, Value::Varint(x)) => p.rx_rssi = x as i64 as i32,
            _ => {}
        }
    }
    // Encrypted-only packets (no channel key on this radio) carry nothing we can use.
    decoded.then_some(p)
}

pub fn decode_from_radio(b: &[u8]) -> FromRadio {
    let mut out = FromRadio::default();
    for (f, v) in fields(b) {
        match (f, v) {
            (2, Value::Bytes(x)) => out.packet = decode_packet(x),
            (3, Value::Bytes(x)) => {
                for (mf, mv) in fields(x) {
                    if let (1, Value::Varint(n)) = (mf, mv) {
                        out.my_node_num = Some(n as u32);
                    }
                }
            }
            (7, Value::Varint(x)) => out.config_complete_id = Some(x as u32),
            (8, Value::Varint(x)) => out.rebooted = x != 0,
            (11, Value::Bytes(x)) => {
                for (qf, qv) in fields(x) {
                    if let (2, Value::Varint(n)) = (qf, qv) {
                        out.queue_free = Some(n as u32);
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// Test helpers: what a radio would send.
#[doc(hidden)]
pub mod encode_from_radio {
    use super::*;

    pub fn packet(from: u32, to: u32, payload: &[u8]) -> Vec<u8> {
        let mut data = Vec::new();
        put_uint(&mut data, 1, u64::from(PRIVATE_APP));
        put_bytes(&mut data, 2, payload);
        let mut mesh = Vec::new();
        put_fixed32(&mut mesh, 1, from);
        put_fixed32(&mut mesh, 2, to);
        put_bytes(&mut mesh, 4, &data);
        put_uint(&mut mesh, 12, (-71i64) as u64);
        let mut out = Vec::new();
        put_uint(&mut out, 1, 7); // FromRadio.id
        put_bytes(&mut out, 2, &mesh);
        out
    }

    pub fn my_info(node: u32) -> Vec<u8> {
        let mut info = Vec::new();
        put_uint(&mut info, 1, u64::from(node));
        let mut out = Vec::new();
        put_bytes(&mut out, 3, &info);
        out
    }

    pub fn config_complete(id: u32) -> Vec<u8> {
        let mut out = Vec::new();
        put_uint(&mut out, 7, u64::from(id));
        out
    }

    pub fn queue_status(free: u32) -> Vec<u8> {
        let mut q = Vec::new();
        put_uint(&mut q, 1, 0);
        put_uint(&mut q, 2, u64::from(free));
        put_uint(&mut q, 3, 16);
        let mut out = Vec::new();
        put_bytes(&mut out, 11, &q);
        out
    }

    /// Decodes a ToRadio the way a radio would: (want_config_id, packet).
    pub fn decode_to_radio(b: &[u8]) -> (Option<u32>, Option<OutPacket>) {
        let (mut want, mut packet) = (None, None);
        for (f, v) in fields(b) {
            match (f, v) {
                (3, Value::Varint(x)) => want = Some(x as u32),
                (1, Value::Bytes(mesh)) => {
                    let mut p = OutPacket { to: 0, id: 0, hop_limit: 0, want_ack: false, payload: Vec::new() };
                    for (mf, mv) in fields(mesh) {
                        match (mf, mv) {
                            (2, Value::Fixed32(x)) => p.to = x,
                            (6, Value::Fixed32(x)) => p.id = x,
                            (9, Value::Varint(x)) => p.hop_limit = x as u32,
                            (10, Value::Varint(x)) => p.want_ack = x != 0,
                            (4, Value::Bytes(data)) => {
                                for (df, dv) in fields(data) {
                                    if let (2, Value::Bytes(x)) = (df, dv) {
                                        p.payload = x.to_vec();
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                    packet = Some(p);
                }
                _ => {}
            }
        }
        (want, packet)
    }
}

#[cfg(test)]
mod tests {
    use super::encode_from_radio as radio;
    use super::*;

    #[test]
    fn golden_vectors() {
        // field 3, varint 42
        assert_eq!(want_config(42), [0x18, 0x2A]);
        let p = OutPacket { to: BROADCAST, id: 0x0102_0304, hop_limit: 3, want_ack: false, payload: vec![0xAB] };
        let bytes = to_radio_packet(&p);
        let expected_mesh: Vec<u8> = [
            vec![0x15, 0xFF, 0xFF, 0xFF, 0xFF],             // to (fixed32)
            vec![0x22, 0x06, 0x08, 0x80, 0x02, 0x12, 0x01, 0xAB], // decoded { portnum 256, payload }
            vec![0x35, 0x04, 0x03, 0x02, 0x01],             // id (fixed32, little endian)
            vec![0x48, 0x03],                               // hop_limit
        ]
        .concat();
        assert_eq!(bytes, [vec![0x0A, expected_mesh.len() as u8], expected_mesh].concat());
        assert_eq!(radio::decode_to_radio(&bytes), (None, Some(p)));
    }

    #[test]
    fn decodes_what_a_radio_sends() {
        let f = decode_from_radio(&radio::packet(0xDEAD_BEEF, 0x1234, b"hi"));
        let p = f.packet.unwrap();
        assert_eq!((p.from, p.to, p.portnum, p.payload.as_slice(), p.rx_rssi), (0xDEAD_BEEF, 0x1234, PRIVATE_APP, &b"hi"[..], -71));
        assert_eq!(decode_from_radio(&radio::my_info(77)).my_node_num, Some(77));
        assert_eq!(decode_from_radio(&radio::config_complete(9)).config_complete_id, Some(9));
        assert_eq!(decode_from_radio(&radio::queue_status(5)).queue_free, Some(5));
        // Garbage or truncated input decodes to nothing rather than panicking.
        assert_eq!(decode_from_radio(&[0x12, 0x50, 0x01]), FromRadio::default());
        assert_eq!(decode_from_radio(&[0xFF; 12]), FromRadio::default());
    }
}

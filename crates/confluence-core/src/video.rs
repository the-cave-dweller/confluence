//! Framing of a call's video socket.
//!
//! The daemon owns the call and its audio. Video is captured, encoded, decoded
//! and drawn by the UI, so the daemon never needs a display or a camera: it
//! listens on `CallInfo::video_socket` and relays H.264 between the network
//! and whichever client connects.
//!
//! Each packet is a 13-byte header followed by the payload:
//! kind (1 byte), presentation time in milliseconds (8 bytes, big endian),
//! payload length (4 bytes, big endian). The payload of a picture is one
//! H.264 access unit in Annex B byte-stream format.

use std::io::{self, Read, Write};

pub const HEADER_LEN: usize = 13;
/// Upper bound for one packet; anything larger is a framing error.
pub const MAX_PAYLOAD: usize = 4 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum PacketKind {
    /// Picture that depends on earlier ones.
    Delta = 0,
    /// Picture decodable by itself (IDR with its parameter sets).
    Key = 1,
    /// The receiver lost sync and asks the sender for a key picture. No payload.
    KeyRequest = 2,
    /// The sender stopped its camera. No payload.
    Paused = 3,
    /// Payload is one byte: clockwise rotation to apply, in quarter turns.
    Rotation = 4,
}

impl PacketKind {
    pub fn from_u8(v: u8) -> Option<Self> {
        Some(match v {
            0 => PacketKind::Delta,
            1 => PacketKind::Key,
            2 => PacketKind::KeyRequest,
            3 => PacketKind::Paused,
            4 => PacketKind::Rotation,
            _ => return None,
        })
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Packet {
    pub kind: PacketKind,
    pub pts_ms: u64,
    pub payload: Vec<u8>,
}

impl Packet {
    pub fn header(&self) -> [u8; HEADER_LEN] {
        let mut h = [0u8; HEADER_LEN];
        h[0] = self.kind as u8;
        h[1..9].copy_from_slice(&self.pts_ms.to_be_bytes());
        h[9..13].copy_from_slice(&(self.payload.len() as u32).to_be_bytes());
        h
    }

    /// Splits a header into kind, time and payload length.
    pub fn parse_header(h: &[u8; HEADER_LEN]) -> io::Result<(PacketKind, u64, usize)> {
        let kind = PacketKind::from_u8(h[0])
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "unknown video packet kind"))?;
        let pts = u64::from_be_bytes(h[1..9].try_into().unwrap());
        let len = u32::from_be_bytes(h[9..13].try_into().unwrap()) as usize;
        if len > MAX_PAYLOAD {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "video packet too large"));
        }
        Ok((kind, pts, len))
    }

    pub fn write_to(&self, w: &mut impl Write) -> io::Result<()> {
        w.write_all(&self.header())?;
        w.write_all(&self.payload)
    }

    pub fn read_from(r: &mut impl Read) -> io::Result<Self> {
        let mut h = [0u8; HEADER_LEN];
        r.read_exact(&mut h)?;
        let (kind, pts_ms, len) = Self::parse_header(&h)?;
        let mut payload = vec![0u8; len];
        r.read_exact(&mut payload)?;
        Ok(Packet { kind, pts_ms, payload })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let p = Packet { kind: PacketKind::Key, pts_ms: 1234567, payload: vec![0, 0, 0, 1, 0x67, 9] };
        let mut buf = Vec::new();
        p.write_to(&mut buf).unwrap();
        assert_eq!(buf.len(), HEADER_LEN + 6);
        assert_eq!(Packet::read_from(&mut buf.as_slice()).unwrap(), p);
    }

    #[test]
    fn rejects_bad_header() {
        let mut h = [0u8; HEADER_LEN];
        h[0] = 99;
        assert!(Packet::parse_header(&h).is_err());
        h[0] = 0;
        h[9..13].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(Packet::parse_header(&h).is_err());
    }
}

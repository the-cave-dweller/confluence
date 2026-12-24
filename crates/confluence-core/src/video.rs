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
    /// Service to interface: how many kbit/s the camera's encoder should aim
    /// at. Payload: four bytes, big endian.
    Bitrate = 5,
    /// A kind this program does not know, from a later version: its payload is
    /// read and dropped. Never written.
    Unknown = 255,
}

impl PacketKind {
    pub fn from_u8(v: u8) -> Option<Self> {
        Some(match v {
            0 => PacketKind::Delta,
            1 => PacketKind::Key,
            2 => PacketKind::KeyRequest,
            3 => PacketKind::Paused,
            4 => PacketKind::Rotation,
            5 => PacketKind::Bitrate,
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

    /// Splits a header into kind, time and payload length. A kind that is not
    /// known is `PacketKind::Unknown`, so that its payload can be passed over.
    pub fn parse_header(h: &[u8; HEADER_LEN]) -> io::Result<(PacketKind, u64, usize)> {
        let kind = PacketKind::from_u8(h[0]).unwrap_or(PacketKind::Unknown);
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
        h[9..13].copy_from_slice(&(MAX_PAYLOAD as u32).to_be_bytes());
        assert!(Packet::parse_header(&h).is_ok());
        // Too large is an error whatever the kind, known or not.
        h[9..13].copy_from_slice(&(MAX_PAYLOAD as u32 + 1).to_be_bytes());
        assert!(Packet::parse_header(&h).is_err());
        h[0] = 99;
        assert!(Packet::parse_header(&h).is_err());
        h[9..13].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(Packet::parse_header(&h).is_err());

        // So is a header, or a payload, that is cut short.
        let whole = Packet { kind: PacketKind::Rotation, pts_ms: 1, payload: vec![2] };
        let mut buf = Vec::new();
        whole.write_to(&mut buf).unwrap();
        for len in 0..buf.len() {
            let error = Packet::read_from(&mut &buf[..len]).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof, "{len}");
        }
    }

    #[test]
    fn a_video_packet_of_an_unknown_kind_is_skipped() {
        assert_eq!(PacketKind::from_u8(99), None);
        let key = Packet { kind: PacketKind::Key, pts_ms: 40, payload: vec![0, 0, 0, 1, 0x67] };
        let mut buf = Vec::new();
        Packet { kind: PacketKind::Rotation, pts_ms: 7, payload: vec![1, 2, 3] }.write_to(&mut buf).unwrap();
        buf[0] = 99;
        key.write_to(&mut buf).unwrap();

        let mut stream = buf.as_slice();
        let strange = Packet::read_from(&mut stream).unwrap();
        assert_eq!((strange.kind, strange.pts_ms), (PacketKind::Unknown, 7));
        // Its payload was read with it: the next packet starts where it should.
        assert_eq!(Packet::read_from(&mut stream).unwrap(), key);
        assert!(stream.is_empty());
    }

    #[test]
    fn a_bitrate_packet_round_trips() {
        let p = Packet { kind: PacketKind::Bitrate, pts_ms: 0, payload: 800u32.to_be_bytes().to_vec() };
        let mut buf = Vec::new();
        p.write_to(&mut buf).unwrap();
        assert_eq!((buf[0], &buf[HEADER_LEN..]), (5, &[0, 0, 3, 32][..]));
        assert_eq!(Packet::read_from(&mut buf.as_slice()).unwrap(), p);
    }
}

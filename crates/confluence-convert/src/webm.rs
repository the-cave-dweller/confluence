//! The little of Matroska that video stickers need. WebM keeps transparency
//! as a second VP9 stream inside "block additions", which not every decoder
//! understands; taking the two streams apart here means that any plain VP9
//! decoder or encoder will do.
//!
//! Element numbers: https://www.matroska.org/technical/elements.html. The
//! alpha layout: https://wiki.webmproject.org/alpha-channel.

use anyhow::{Context, Result, bail, ensure};

/// One encoded picture.
#[derive(Clone, Debug, PartialEq)]
pub struct Packet {
    pub start_ms: f64,
    pub key: bool,
    pub color: Vec<u8>,
    pub alpha: Option<Vec<u8>>,
}

/// The VP9 stream of a WebM file.
#[derive(Clone, Debug, PartialEq)]
pub struct Video {
    pub width: usize,
    pub height: usize,
    pub packets: Vec<Packet>,
    /// When the last picture ends.
    pub total_ms: f64,
}

const MAX_PACKETS: usize = 2000;

mod id {
    pub const EBML: u32 = 0x1A45_DFA3;
    pub const DOC_TYPE: u32 = 0x4282;
    pub const SEGMENT: u32 = 0x1853_8067;
    pub const INFO: u32 = 0x1549_A966;
    pub const TIMESTAMP_SCALE: u32 = 0x2A_D7B1;
    pub const DURATION: u32 = 0x4489;
    pub const TRACKS: u32 = 0x1654_AE6B;
    pub const TRACK: u32 = 0xAE;
    pub const TRACK_NUMBER: u32 = 0xD7;
    pub const TRACK_UID: u32 = 0x73C5;
    pub const TRACK_TYPE: u32 = 0x83;
    pub const CODEC: u32 = 0x86;
    pub const MAX_ADDITION: u32 = 0x55EE;
    pub const VIDEO: u32 = 0xE0;
    pub const WIDTH: u32 = 0xB0;
    pub const HEIGHT: u32 = 0xBA;
    pub const ALPHA_MODE: u32 = 0x53C0;
    pub const ENCODINGS: u32 = 0x6D80;
    pub const CLUSTER: u32 = 0x1F43_B675;
    pub const TIMESTAMP: u32 = 0xE7;
    pub const SIMPLE_BLOCK: u32 = 0xA3;
    pub const GROUP: u32 = 0xA0;
    pub const BLOCK: u32 = 0xA1;
    pub const BLOCK_DURATION: u32 = 0x9B;
    pub const REFERENCE: u32 = 0xFB;
    pub const ADDITIONS: u32 = 0x75A1;
    pub const MORE: u32 = 0xA6;
    pub const ADD_ID: u32 = 0xEE;
    pub const ADDITIONAL: u32 = 0xA5;
}

/// The track being read.
#[derive(Default)]
struct Track {
    number: u64,
    video: bool,
    codec: Vec<u8>,
    encoded: bool,
    width: u64,
    height: u64,
}

impl Track {
    fn usable(&self) -> bool {
        self.video && self.codec == b"V_VP9" && !self.encoded
    }
}

/// Reads the first VP9 track. Containers are entered without keeping track
/// of where they end, which also reads files whose sizes are unknown because
/// they were written to a pipe.
pub fn parse(bytes: &[u8]) -> Result<Video> {
    ensure!(
        bytes.starts_with(&id::EBML.to_be_bytes()),
        "not a WebM file"
    );
    let mut reader = Reader { bytes, at: 0 };
    let mut tracks: Vec<Track> = Vec::new();
    let mut chosen: Option<u64> = None;
    let mut scale_ms = 1.0;
    let mut duration = None;
    let mut cluster = 0f64;
    let mut packets: Vec<Packet> = Vec::new();
    let mut last_length = None;
    // Whether the block just read is of the chosen track.
    let mut ours = false;

    while let Some((element, size)) = reader.header()? {
        match element {
            id::SEGMENT | id::TRACKS | id::VIDEO | id::INFO | id::ADDITIONS | id::MORE => continue,
            id::TRACK => {
                tracks.push(Track::default());
                continue;
            }
            id::CLUSTER => {
                ours = false;
                continue;
            }
            id::GROUP => {
                ours = false;
                last_length = None;
                continue;
            }
            _ => {}
        }
        let Some(size) = size else {
            bail!("element {element:#x} without a size");
        };
        let Some(data) = reader.take(size) else {
            // A download cut short still has its first pictures.
            break;
        };
        match element {
            id::TIMESTAMP_SCALE => scale_ms = unsigned(data)? as f64 / 1e6,
            id::DURATION => duration = Some(float(data)?),
            id::TRACK_NUMBER
            | id::TRACK_TYPE
            | id::CODEC
            | id::WIDTH
            | id::HEIGHT
            | id::ENCODINGS => {
                let track = tracks.last_mut().context("track data without a track")?;
                match element {
                    id::TRACK_NUMBER => track.number = unsigned(data)?,
                    id::TRACK_TYPE => track.video = unsigned(data)? == 1,
                    // Strings may be padded with zeros; GStreamer's are.
                    id::CODEC => {
                        track.codec = data.iter().copied().take_while(|b| *b != 0).collect();
                    }
                    id::WIDTH => track.width = unsigned(data)?,
                    id::HEIGHT => track.height = unsigned(data)?,
                    _ => track.encoded = true,
                }
            }
            id::TIMESTAMP => cluster = unsigned(data)? as f64,
            id::SIMPLE_BLOCK | id::BLOCK => {
                let wanted = match chosen {
                    Some(number) => number,
                    None => {
                        let track = tracks.iter().find(|track| track.usable());
                        *chosen.insert(track.context("no VP9 video in the file")?.number)
                    }
                };
                let mut block = Reader { bytes: data, at: 0 };
                let number = block.variable()?.context("damaged block")?;
                let rest = &data[block.at..];
                ensure!(rest.len() > 3, "damaged block");
                ours = number == wanted;
                if !ours {
                    continue;
                }
                ensure!(rest[2] & 0x06 == 0, "laced video is not supported");
                ensure!(packets.len() < MAX_PACKETS, "too many frames");
                let offset = i16::from_be_bytes([rest[0], rest[1]]);
                packets.push(Packet {
                    start_ms: (cluster + f64::from(offset)) * scale_ms,
                    // In a group, a reference says otherwise later.
                    key: element == id::BLOCK || rest[2] & 0x80 != 0,
                    color: rest[3..].to_vec(),
                    alpha: None,
                });
            }
            id::REFERENCE if ours => {
                if let Some(packet) = packets.last_mut() {
                    packet.key = false;
                }
            }
            id::BLOCK_DURATION if ours => last_length = Some(unsigned(data)? as f64 * scale_ms),
            // Alpha is addition number one, the only one in WebM.
            id::ADDITIONAL if ours => {
                if let Some(packet) = packets.last_mut() {
                    packet.alpha = Some(data.to_vec());
                }
            }
            _ => {}
        }
    }

    ensure!(!packets.is_empty(), "the video has no frames");
    let origin = packets[0].start_ms;
    for packet in &mut packets {
        packet.start_ms -= origin;
    }
    ensure!(
        packets.windows(2).all(|p| p[0].start_ms <= p[1].start_ms),
        "frames out of order"
    );
    let track = tracks
        .iter()
        .find(|track| Some(track.number) == chosen)
        .context("no VP9 video in the file")?;

    let last = packets[packets.len() - 1].start_ms;
    let average = if packets.len() > 1 {
        last / (packets.len() - 1) as f64
    } else {
        1000.0 / 30.0
    };
    let mut total_ms = last + last_length.unwrap_or(average);
    // The declared duration covers the last frame too; ignore nonsense.
    if let Some(declared) = duration.map(|d: f64| d * scale_ms - origin)
        && declared > last
        && declared < last + 2.0 * average + 1.0
    {
        total_ms = declared;
    }
    Ok(Video {
        width: usize::try_from(track.width)?,
        height: usize::try_from(track.height)?,
        total_ms,
        packets,
    })
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    /// The next element's number and size; no size when it is unknown.
    fn header(&mut self) -> Result<Option<(u32, Option<u64>)>> {
        let Some(&first) = self.bytes.get(self.at) else {
            return Ok(None);
        };
        let length = first.leading_zeros() as usize + 1;
        ensure!(length <= 4, "damaged WebM file");
        let Some(raw) = self.bytes.get(self.at..self.at + length) else {
            return Ok(None);
        };
        let element = raw.iter().fold(0u32, |all, b| all << 8 | u32::from(*b));
        self.at += length;
        let Some(&first) = self.bytes.get(self.at) else {
            return Ok(None);
        };
        let length = first.leading_zeros() as usize + 1;
        ensure!(length <= 8, "damaged WebM file");
        let unknown = (1u64 << (7 * length)) - 1;
        Ok(self
            .variable()?
            .map(|size| (element, (size != unknown).then_some(size))))
    }

    /// A number of variable length, without its length marker.
    fn variable(&mut self) -> Result<Option<u64>> {
        let Some(&first) = self.bytes.get(self.at) else {
            return Ok(None);
        };
        let length = first.leading_zeros() as usize + 1;
        ensure!(length <= 8, "damaged WebM file");
        let Some(raw) = self.bytes.get(self.at..self.at + length) else {
            return Ok(None);
        };
        self.at += length;
        let all = raw.iter().fold(0u64, |all, b| all << 8 | u64::from(*b));
        Ok(Some(all & ((1u64 << (7 * length)) - 1)))
    }

    fn take(&mut self, size: u64) -> Option<&'a [u8]> {
        let end = self.at.checked_add(usize::try_from(size).ok()?)?;
        let data = self.bytes.get(self.at..end)?;
        self.at = end;
        Some(data)
    }
}

fn unsigned(data: &[u8]) -> Result<u64> {
    ensure!(data.len() <= 8, "damaged WebM file");
    Ok(data.iter().fold(0, |all, b| all << 8 | u64::from(*b)))
}

fn float(data: &[u8]) -> Result<f64> {
    Ok(match data.len() {
        0 => 0.0,
        4 => f64::from(f32::from_be_bytes(data.try_into()?)),
        8 => f64::from_be_bytes(data.try_into()?),
        _ => bail!("damaged WebM file"),
    })
}

/// Writes a WebM file, with an alpha channel when every packet has one.
/// All the packets must be within 32 seconds, the reach of one cluster.
pub fn write(video: &Video) -> Vec<u8> {
    let alpha = video.packets.iter().all(|packet| packet.alpha.is_some());

    let mut head = Vec::new();
    element(&mut head, 0x4286, &[1]); // EBMLVersion
    element(&mut head, 0x42F7, &[1]); // EBMLReadVersion
    element(&mut head, 0x42F2, &[4]); // EBMLMaxIDLength
    element(&mut head, 0x42F3, &[8]); // EBMLMaxSizeLength
    element(&mut head, id::DOC_TYPE, b"webm");
    element(&mut head, 0x4287, &[4]); // DocTypeVersion
    element(&mut head, 0x4285, &[2]); // DocTypeReadVersion

    let mut info = Vec::new();
    element(&mut info, id::TIMESTAMP_SCALE, &1_000_000u32.to_be_bytes());
    element(&mut info, id::DURATION, &video.total_ms.to_be_bytes());
    element(&mut info, 0x4D80, b"confluence"); // MuxingApp
    element(&mut info, 0x5741, b"confluence"); // WritingApp

    let mut picture = Vec::new();
    element(&mut picture, id::WIDTH, &(video.width as u32).to_be_bytes());
    element(
        &mut picture,
        id::HEIGHT,
        &(video.height as u32).to_be_bytes(),
    );
    if alpha {
        element(&mut picture, id::ALPHA_MODE, &[1]);
    }
    let mut track = Vec::new();
    element(&mut track, id::TRACK_NUMBER, &[1]);
    element(&mut track, id::TRACK_UID, &[1]);
    element(&mut track, id::TRACK_TYPE, &[1]);
    element(&mut track, id::CODEC, b"V_VP9");
    if alpha {
        element(&mut track, id::MAX_ADDITION, &[1]);
    }
    element(&mut track, id::VIDEO, &picture);
    let mut tracks = Vec::new();
    element(&mut tracks, id::TRACK, &track);

    let mut cluster = Vec::new();
    element(&mut cluster, id::TIMESTAMP, &[0]);
    let time = |ms: f64| ms.round() as i64;
    for (index, packet) in video.packets.iter().enumerate() {
        let start = time(packet.start_ms);
        let end = video
            .packets
            .get(index + 1)
            .map_or(time(video.total_ms), |next| time(next.start_ms));
        let mut block = vec![0x81];
        block.extend_from_slice(&(start as i16).to_be_bytes());
        block.push(if packet.key && !alpha { 0x80 } else { 0 });
        block.extend_from_slice(&packet.color);
        if !alpha {
            element(&mut cluster, id::SIMPLE_BLOCK, &block);
            continue;
        }
        let mut group = Vec::new();
        element(&mut group, id::BLOCK, &block);
        if let Some(alpha) = &packet.alpha {
            let mut more = Vec::new();
            element(&mut more, id::ADD_ID, &[1]);
            element(&mut more, id::ADDITIONAL, alpha);
            let mut additions = Vec::new();
            element(&mut additions, id::MORE, &more);
            element(&mut group, id::ADDITIONS, &additions);
        }
        let length = (end - start).max(1) as u32;
        element(&mut group, id::BLOCK_DURATION, &length.to_be_bytes());
        if !packet.key && index > 0 {
            let back = time(video.packets[index - 1].start_ms) - start;
            element(&mut group, id::REFERENCE, &(back as i16).to_be_bytes());
        }
        element(&mut cluster, id::GROUP, &group);
    }

    let mut segment = Vec::new();
    element(&mut segment, id::INFO, &info);
    element(&mut segment, id::TRACKS, &tracks);
    // One index entry, for players that only seek when there is an index.
    // Its length does not depend on the position it holds.
    let cues = |position: u32| {
        let mut place = Vec::new();
        element(&mut place, 0xF7, &[1]); // CueTrack
        element(&mut place, 0xF1, &position.to_be_bytes()); // CueClusterPosition
        let mut point = Vec::new();
        element(&mut point, 0xB3, &[0]); // CueTime
        element(&mut point, 0xB7, &place); // CueTrackPositions
        let mut entry = Vec::new();
        element(&mut entry, 0xBB, &point); // CuePoint
        let mut all = Vec::new();
        element(&mut all, 0x1C53_BB6B, &entry); // Cues
        all
    };
    let position = segment.len() + cues(0).len();
    segment.extend_from_slice(&cues(position as u32));
    element(&mut segment, id::CLUSTER, &cluster);

    let mut file = Vec::new();
    element(&mut file, id::EBML, &head);
    element(&mut file, id::SEGMENT, &segment);
    file
}

fn element(out: &mut Vec<u8>, element: u32, data: &[u8]) {
    let id = element.to_be_bytes();
    out.extend_from_slice(&id[element.leading_zeros() as usize / 8..]);
    if data.len() < 0x7F {
        out.push(0x80 | data.len() as u8);
    } else {
        // Four bytes reach 256 MB, far above any sticker.
        out.extend_from_slice(&(0x1000_0000 | data.len() as u32).to_be_bytes());
    }
    out.extend_from_slice(data);
}

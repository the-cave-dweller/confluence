//! The files of the demo account. All of them were made for it: two hummed
//! voice notes and a film with a test pattern, which are kept as files, and
//! pictures, a tone and documents that are made when they are wanted.
//!
//! The sound of the voice notes is computed: phrases of short tones, each with
//! three overtones, whose pitch and loudness move as those of a voice do. The
//! files were then made with
//!
//! ```text
//! ffmpeg -i voice-a.wav -map_metadata -1 -fflags +bitexact -flags:a +bitexact -ac 1 -ar 48000 \
//!        -c:a libopus -b:a 24k -application voip voice-a.ogg
//! ffmpeg -f lavfi -i testsrc=size=320x240:rate=30:duration=3 -f lavfi -i sine=frequency=440:duration=3 \
//!        -map_metadata -1 -fflags +bitexact -flags:v +bitexact -flags:a +bitexact \
//!        -c:v libvpx -b:v 120k -deadline good -g 30 -pix_fmt yuv420p -c:a libvorbis -b:a 48k -ac 1 clip.webm
//! ```

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use anyhow::Result;
use confluence_core::model::*;
use image::{ExtendedColorType, Rgb, RgbImage};

const VOICE_A: &[u8] = include_bytes!("../assets/demo/voice-a.ogg");
const VOICE_B: &[u8] = include_bytes!("../assets/demo/voice-b.ogg");
/// VP8 and Vorbis: what the basic players of a system can show.
const CLIP: &[u8] = include_bytes!("../assets/demo/clip.webm");

/// How loud each voice note is along its length.
const BARS_A: [u8; 48] = [
    0, 64, 70, 74, 75, 31, 68, 77, 79, 67, 43, 0, 58, 63, 74, 69, 78, 77, 68, 57, 0, 54, 58, 72, 58, 72, 71, 77, 80, 73, 67, 0, 0,
    68, 64, 70, 54, 64, 49, 77, 76, 74, 68, 64, 37, 0, 0, 0,
];
const BARS_B: [u8; 48] = [
    0, 0, 77, 74, 62, 42, 69, 69, 55, 74, 80, 76, 70, 70, 58, 0, 0, 58, 64, 64, 49, 69, 68, 51, 72, 72, 72, 61, 58, 68, 54, 54, 0,
    78, 79, 77, 76, 76, 74, 71, 67, 62, 51, 51, 0, 0, 0, 0,
];

const PHOTO: (u32, u32) = (1280, 960);
/// The same photo as it comes first, to those who did not ask for more.
const SMALL_PHOTO: (u32, u32) = (480, 360);
/// The sides of a picture of an album, the colours of its sky from above and
/// from below, and that of the ground.
type View = ((u32, u32), [[f32; 3]; 3]);
const VIEWS: [View; 6] = [
    ((640, 480), [[60.0, 120.0, 200.0], [190.0, 225.0, 245.0], [40.0, 110.0, 70.0]]),
    ((480, 640), [[20.0, 24.0, 60.0], [90.0, 70.0, 140.0], [16.0, 18.0, 36.0]]),
    ((640, 480), [[230.0, 120.0, 90.0], [250.0, 210.0, 150.0], [90.0, 50.0, 60.0]]),
    ((640, 360), [[150.0, 170.0, 180.0], [225.0, 230.0, 230.0], [95.0, 110.0, 120.0]]),
    ((640, 480), [[40.0, 150.0, 160.0], [200.0, 240.0, 220.0], [210.0, 185.0, 130.0]]),
    ((480, 640), [[90.0, 160.0, 90.0], [230.0, 240.0, 180.0], [50.0, 80.0, 40.0]]),
];
const CLIP_SIDES: (u32, u32) = (320, 240);

const NOTES: &str = "\
Notes

This file belongs to the demo account of Confluence. The demo account has no
network behind it: it is there to look around, to try things without writing
to anybody, and to test the program.

In this conversation there is one message of each kind that carries a file:

- a photo, with a caption
- two voice messages, one after the other
- a short video, and one that takes its time to arrive
- a sound, which is not a voice message
- this text, and a report that does not arrive at the first try
- a photo that is no longer on the server

Some words are answered in a way of their own here:

    /voice     the other side records a voice message and sends it
    /played    the other side listens to the last voice message you sent

And these in every conversation:

    /fail               the message is not sent (also as the caption of a file)
    /fail-delivered     it seems not to be sent, but it was
    /echo-first         it arrives before the program hears that it was sent
    /hd                 a photo comes, and two seconds later the better copy
                        of it, in its place
    /album              three photos come one after the other, as one album
    /poll               a poll comes, which not every program can show
    /call               the other side calls back (/videocall: with video)
    /call busy          a call that ends in some way: busy, declined, missed,
                        lost, failed, elsewhere or noaudio
    /call reconnecting  a call whose sound stops arriving for a while
    /call connecting    a call that is never established

And one in the conversation that is only a number:

    /rename    the network finds out who it is, and gives the conversation
               another address; it goes on as the same one

What you send here comes back as a line that says what arrived: whether a
voice message is one, and in which format a sound left. In a video call the
other side shows what your own camera sees.
";

const PACKING: &str = "\
Packing list

- two red lamps
- the tripod
- warm socks
- tea, and something to eat
";

/// Size of the report, most of which is blank space.
const REPORT_SIZE: usize = 40_000;

/// The large film comes in parts of this size.
const FILM_PART: usize = 3 << 20;
pub const FILM_PARTS: usize = 20;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sample {
    Sticker,
    Photo,
    /// The photo again, smaller.
    SmallPhoto,
    /// One of the pictures of the albums, counted from 1.
    View(usize),
    VoiceA,
    VoiceB,
    Clip,
    Tone,
    Notes,
    Packing,
    Report,
    /// The clip again, in a file of 60 MiB.
    Film,
}

impl Sample {
    /// Its name among the downloaded files. Whichever message brings a
    /// sample, there is one copy of it.
    pub fn file_name(self) -> &'static str {
        match self {
            Sample::Sticker => "sticker.webp",
            Sample::Photo => "photo.jpg",
            Sample::SmallPhoto => "photo-small.jpg",
            Sample::View(n) => VIEW_NAMES[n - 1],
            Sample::VoiceA => "voice-a.ogg",
            Sample::VoiceB => "voice-b.ogg",
            Sample::Clip => "clip.webm",
            Sample::Tone => "Tone.wav",
            Sample::Notes => "Notes.txt",
            Sample::Packing => "Packing list.txt",
            Sample::Report => "Report.pdf",
            Sample::Film => "Holiday.webm",
        }
    }

    /// What the file holds; of the film, its first part.
    pub fn bytes(self) -> Result<Cow<'static, [u8]>> {
        Ok(match self {
            Sample::Sticker => crate::stickers::sample()?.into(),
            Sample::Photo => Cow::Borrowed(&DRAWN.photo),
            Sample::SmallPhoto => Cow::Borrowed(&DRAWN.small_photo),
            Sample::View(n) => Cow::Borrowed(&PAINTED[n - 1].0),
            Sample::VoiceA => VOICE_A.into(),
            Sample::VoiceB => VOICE_B.into(),
            Sample::Clip => CLIP.into(),
            Sample::Tone => tone().into(),
            Sample::Notes => NOTES.as_bytes().into(),
            Sample::Packing => PACKING.as_bytes().into(),
            Sample::Report => report().into(),
            Sample::Film => film_part(CLIP).into(),
        })
    }

    /// What arrives of it in one of so many equal steps, given `bytes`.
    pub fn part(self, bytes: &[u8], step: usize, steps: usize) -> Cow<'_, [u8]> {
        match self {
            Sample::Film if step > 0 => film_part(&[]).into(),
            Sample::Film => bytes.into(),
            _ => bytes[bytes.len() * step / steps..bytes.len() * (step + 1) / steps].into(),
        }
    }

    /// How a message describes it that has not been fetched yet.
    pub fn described(self) -> Media {
        let sound = |bars: &[u8], ms| Media {
            kind: MediaKind::Voice,
            mime: "audio/ogg; codecs=opus".into(),
            duration_ms: Some(ms),
            waveform: bars.to_vec(),
            ..Default::default()
        };
        let film = |ms| Media {
            kind: MediaKind::Video,
            mime: "video/webm".into(),
            duration_ms: Some(ms),
            width: Some(CLIP_SIDES.0),
            height: Some(CLIP_SIDES.1),
            ..Default::default()
        };
        let picture = |(width, height): (u32, u32)| {
            let (kind, mime) = (MediaKind::Image, "image/jpeg".into());
            Media { kind, mime, width: Some(width), height: Some(height), ..Default::default() }
        };
        let named = |kind, mime: &str| Media {
            kind,
            mime: mime.into(),
            file_name: Some(self.file_name().into()),
            ..Default::default()
        };
        let (size, media) = match self {
            Sample::Sticker => {
                let sides = Some(crate::stickers::SIDE);
                let mime = "image/webp".into();
                (None, Media { kind: MediaKind::Sticker, mime, width: sides, height: sides, ..Default::default() })
            }
            Sample::Photo => (Some(DRAWN.photo.len()), picture(PHOTO)),
            Sample::SmallPhoto => (Some(DRAWN.small_photo.len()), picture(SMALL_PHOTO)),
            Sample::View(n) => (Some(PAINTED[n - 1].0.len()), picture(VIEWS[n - 1].0)),
            Sample::VoiceA => (Some(VOICE_A.len()), sound(&BARS_A, 7_000)),
            Sample::VoiceB => (Some(VOICE_B.len()), sound(&BARS_B, 4_000)),
            Sample::Clip => (Some(CLIP.len()), film(3_000)),
            Sample::Tone => (Some(tone().len()), Media { duration_ms: Some(3_000), ..named(MediaKind::Audio, "audio/x-wav") }),
            Sample::Notes => (Some(NOTES.len()), named(MediaKind::File, "text/plain")),
            Sample::Packing => (Some(PACKING.len()), named(MediaKind::File, "text/plain")),
            Sample::Report => (Some(REPORT_SIZE), named(MediaKind::File, "application/pdf")),
            Sample::Film => {
                (Some(FILM_PART * FILM_PARTS), Media { file_name: Some(self.file_name().into()), ..film(45_000) })
            }
        };
        Media { size: size.map(|size| size as u64), ..media }
    }
}

/// The small pictures that are there before the files, as they come with the
/// messages of a network: of the photo, and of the film. Written into `dir`
/// unless they are there. Draws them the first time.
pub fn thumbnails(dir: &Path) -> Result<(PathBuf, PathBuf)> {
    Ok((unless_there(dir, "thumb-photo.jpg", &DRAWN.photo_thumbnail)?, unless_there(dir, "thumb-clip.jpg", &DRAWN.clip_thumbnail)?))
}

/// The same for the pictures of the albums, in their order.
pub fn view_thumbnails(dir: &Path) -> Result<Vec<PathBuf>> {
    PAINTED.iter().zip(VIEW_NAMES).map(|((_, small), name)| unless_there(dir, &format!("thumb-{name}"), small)).collect()
}

fn unless_there(dir: &Path, name: &str, bytes: &[u8]) -> Result<PathBuf> {
    let path = dir.join(name);
    if !path.is_file() {
        std::fs::write(&path, bytes)?;
    }
    Ok(path)
}

/// The picture of the page that the demo's link leads to.
pub fn card() -> Vec<u8> {
    jpeg(&hills(640, 336, &VIEWS[0].1))
}

const VIEW_NAMES: [&str; VIEWS.len()] = ["view-1.jpg", "view-2.jpg", "view-3.jpg", "view-4.jpg", "view-5.jpg", "view-6.jpg"];

/// The pictures of the albums, each with its small one.
static PAINTED: LazyLock<Vec<(Vec<u8>, Vec<u8>)>> = LazyLock::new(|| {
    let paint = |((width, height), colours): &View| {
        let picture = hills(*width, *height, colours);
        let small = image::imageops::thumbnail(&picture, width * 96 / width.max(height), height * 96 / width.max(height));
        (jpeg(&picture), jpeg(&small))
    };
    VIEWS.iter().map(paint).collect()
});

/// Hills under a sky.
fn hills(width: u32, height: u32, [above, below, ground]: &[[f32; 3]; 3]) -> RgbImage {
    RgbImage::from_fn(width, height, |x, y| {
        let (x, y) = (x as f32 / width as f32, y as f32 / height as f32);
        // The nearer ones are lower and darker.
        let near = [(0.55, 7.0, 0.75), (0.7, 4.0, 0.5), (0.85, 9.0, 0.25)];
        let hill = near.iter().rfind(|(top, waves, _)| y > top + 0.05 * (x * waves + top * 20.0).sin());
        let part = hill.map_or((y / 0.6).min(1.0), |(_, _, far)| *far);
        let (from, to) = if hill.is_some() { (ground, below) } else { (above, below) };
        Rgb([0, 1, 2].map(|i| (from[i] + (to[i] - from[i]) * part) as u8))
    })
}

struct Drawn {
    photo: Vec<u8>,
    small_photo: Vec<u8>,
    photo_thumbnail: Vec<u8>,
    clip_thumbnail: Vec<u8>,
}

/// The pictures are drawn once, by the first who asks for one.
static DRAWN: LazyLock<Drawn> = LazyLock::new(|| {
    let photo = sunset();
    let small = |width: u32| jpeg(&image::imageops::thumbnail(&photo, width, width * PHOTO.1 / PHOTO.0));
    Drawn { photo: jpeg(&photo), small_photo: small(SMALL_PHOTO.0), photo_thumbnail: small(96), clip_thumbnail: jpeg(&bars()) }
});

fn jpeg(picture: &RgbImage) -> Vec<u8> {
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 88)
        .encode(picture.as_raw(), picture.width(), picture.height(), ExtendedColorType::Rgb8)
        .expect("a picture in memory can be encoded");
    out
}

/// An evening sky with a sun, seen over some roofs.
fn sunset() -> RgbImage {
    let (width, height) = PHOTO;
    let mix = |a: [f32; 3], b: [f32; 3], part: f32| [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * part.clamp(0.0, 1.0));
    let sun = (width as f32 * 0.62, height as f32 * 0.6);
    let roofs = [(0, 250, 640), (250, 520, 740), (520, 700, 610), (700, 990, 770), (990, 1280, 690)];
    RgbImage::from_fn(width, height, |x, y| {
        let down = y as f32 / height as f32;
        let sky = if down < 0.45 {
            mix([38.0, 44.0, 96.0], [196.0, 88.0, 118.0], down / 0.45)
        } else {
            mix([196.0, 88.0, 118.0], [255.0, 186.0, 92.0], (down - 0.45) / 0.3)
        };
        let away = ((x as f32 - sun.0).powi(2) + (y as f32 - sun.1).powi(2)).sqrt();
        let colour = if roofs.iter().any(|(from, to, top)| (*from..*to).contains(&x) && y >= *top) {
            mix([44.0, 30.0, 52.0], [18.0, 14.0, 26.0], (down - 0.6) / 0.4)
        } else if away < 90.0 {
            [255.0, 238.0, 190.0]
        } else {
            // Rings of light around the sun.
            mix([255.0, 214.0, 150.0], sky, 0.45 + 0.1 * (away / 70.0).floor())
        };
        Rgb(colour.map(|c| c as u8))
    })
}

/// Coloured bars over a grey ramp, for the clip.
fn bars() -> RgbImage {
    const COLOURS: [[u8; 3]; 8] =
        [[235, 235, 235], [235, 235, 16], [16, 235, 235], [16, 235, 16], [235, 16, 235], [235, 16, 16], [16, 16, 235], [16, 16, 16]];
    let (width, height) = (160, 120);
    RgbImage::from_fn(width, height, |x, y| {
        if y < height * 3 / 4 { Rgb(COLOURS[(x * 8 / width) as usize]) } else { Rgb([(x * 255 / width) as u8; 3]) }
    })
}

/// Three seconds of a tone, uncompressed: what no network takes as a voice
/// message.
pub fn tone() -> Vec<u8> {
    const RATE: u32 = 8000;
    let count = 3 * RATE;
    let bytes = count * 2;
    let mut out = Vec::with_capacity(44 + bytes as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + bytes).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    // Plain samples, one channel.
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&RATE.to_le_bytes());
    out.extend_from_slice(&(RATE * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&bytes.to_le_bytes());
    for i in 0..count {
        // It fades in and out, or it would begin and end with a click.
        let fade = (i.min(count - i) as f32 / 400.0).min(1.0);
        let sample = (i as f32 / RATE as f32 * 440.0 * std::f32::consts::TAU).sin() * fade * 9000.0;
        out.extend_from_slice(&(sample as i16).to_le_bytes());
    }
    out
}

/// A document of one page.
fn report() -> Vec<u8> {
    let page = "BT /F1 28 Tf 72 740 Td (Report) Tj /F1 12 Tf 0 -36 Td (A sample document of the demo account.) Tj ET";
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_string(),
        format!("<< /Length {} >>\nstream\n{page}\nendstream", page.len()),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
    ];
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut table = format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
    for (i, object) in objects.iter().enumerate() {
        table.push_str(&format!("{:010} 00000 n \n", out.len()));
        out.extend_from_slice(format!("{} 0 obj\n{object}\nendobj\n", i + 1).as_bytes());
    }
    table.push_str(&format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n", objects.len() + 1));
    let ending = |start: usize| format!("{table}{start}\n%%EOF\n");
    // Blank comments fill it up; where the table starts has five digits.
    let start = REPORT_SIZE - ending(10_000).len();
    while out.len() < start {
        let line = (start - out.len()).min(64);
        out.extend((1..=line).map(|i| if i == line { b'\n' } else if i == 1 { b'%' } else { b' ' }));
    }
    out.extend_from_slice(ending(start).as_bytes());
    out
}

/// A part of the large film: what it begins with, and an element that every
/// player skips (a "Void" with a length of eight bytes) up to its end.
fn film_part(beginning: &[u8]) -> Vec<u8> {
    let mut part = vec![0; FILM_PART];
    let (used, rest) = part.split_at_mut(beginning.len());
    used.copy_from_slice(beginning);
    let length = (1 << 56) | (rest.len() as u64 - 9);
    rest[0] = 0xEC;
    rest[1..9].copy_from_slice(&length.to_be_bytes());
    part
}

#[cfg(test)]
mod tests {
    use confluence_convert::voice::{Inspection, inspect};

    use super::*;
    use crate::stickers::tests::folder;

    #[test]
    fn embedded_voice_notes_are_mono_opus() {
        let dir = folder("samples-voice");
        for (sample, bars, about) in [(Sample::VoiceA, BARS_A, 7000), (Sample::VoiceB, BARS_B, 4000)] {
            let path = dir.join(sample.file_name());
            std::fs::write(&path, sample.bytes().unwrap()).unwrap();
            let Inspection::Voice { duration_ms: Some(ms) } = inspect(&path).unwrap() else { panic!("{sample:?}") };
            let media = sample.described();
            assert!(ms.abs_diff(about) < 100 && media.duration_ms == Some(about), "{ms}");
            assert_eq!((media.kind, media.waveform.as_slice()), (MediaKind::Voice, bars.as_slice()));
            // They can be told from silence, and from noise.
            assert!(bars.iter().all(|b| *b <= 100) && bars.contains(&0) && bars.iter().any(|b| *b > 70));
        }
    }

    #[test]
    fn clip_is_webm() {
        for sample in [Sample::Clip, Sample::Film] {
            assert!(sample.bytes().unwrap().starts_with(&[0x1A, 0x45, 0xDF, 0xA3]));
        }
        for asset in [VOICE_A, VOICE_B, CLIP] {
            assert!(asset.len() < 80_000, "{}", asset.len());
        }
    }

    #[test]
    fn samples_are_as_large_as_they_say() {
        use Sample::*;
        for sample in [Photo, SmallPhoto, VoiceA, VoiceB, Clip, Tone, Notes, Packing, Report].into_iter().chain((1..=6).map(View)) {
            let bytes = sample.bytes().unwrap();
            assert_eq!(sample.described().size, Some(bytes.len() as u64), "{sample:?}");
            let parts: Vec<u8> = (0..4).flat_map(|step| sample.part(&bytes, step, 4).into_owned()).collect();
            assert!(parts == *bytes, "{sample:?}");
        }
        let bytes = Film.bytes().unwrap();
        let sizes: Vec<_> = (0..FILM_PARTS).map(|step| Film.part(&bytes, step, FILM_PARTS).len()).collect();
        assert_eq!(sizes.iter().sum::<usize>(), 60 << 20);
        assert_eq!(Film.described().size, Some(60 << 20));
        // Behind the clip come elements that end where the next one starts.
        let skip = |part: &[u8], at: usize| {
            assert_eq!(part[at], 0xEC);
            at + 9 + (u64::from_be_bytes(part[at + 1..at + 9].try_into().unwrap()) & !(1 << 56)) as usize
        };
        assert_eq!(skip(&bytes, CLIP.len()), FILM_PART);
        assert_eq!(skip(&Film.part(&bytes, 1, FILM_PARTS), 0), FILM_PART);
    }

    #[test]
    fn pictures_and_documents_can_be_opened() {
        for sample in [Sample::Photo, Sample::SmallPhoto].into_iter().chain((1..=6).map(Sample::View)) {
            let (picture, media) = (image::load_from_memory(&sample.bytes().unwrap()).unwrap(), sample.described());
            assert_eq!((Some(picture.width()), Some(picture.height())), (media.width, media.height), "{sample:?}");
        }
        let dir = folder("samples-thumbnails");
        assert_eq!(view_thumbnails(&dir).unwrap().len(), VIEWS.len());
        let (small, clip) = thumbnails(&dir).unwrap();
        for (path, sides) in [(&small, (96, 72)), (&clip, (160, 120))] {
            let picture = image::load_from_memory(&std::fs::read(path).unwrap()).unwrap();
            assert_eq!((picture.width(), picture.height()), sides);
            // No cleaning takes them: they are not fetched again.
            assert!(crate::storage::protected_name(&path.file_name().unwrap().to_string_lossy()));
        }

        let report = String::from_utf8(report()).unwrap();
        let start: usize = report.lines().rev().nth(1).unwrap().parse().unwrap();
        assert!(report[start..].starts_with("xref\n0 6\n"));
        for (i, entry) in report[start..].lines().skip(3).take(5).enumerate() {
            let at: usize = entry[..10].parse().unwrap();
            assert!(report[at..].starts_with(&format!("{} 0 obj\n", i + 1)), "{entry}");
        }
    }
}

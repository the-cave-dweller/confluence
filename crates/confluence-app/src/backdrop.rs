//! What is behind a conversation while there is no picture: dots, or small
//! drawings of what one sends there. A pattern is one tile that the style sheet
//! repeats. It is drawn once for a dark ground and once for a light one, and
//! kept as a file in the cache folder.

use std::f64::consts::TAU;
use std::path::{Path, PathBuf};

use confluence_core::paths;
use gtk::prelude::*;
use gtk::{cairo, gdk, glib};
use serde::{Deserialize, Deserializer, Serialize};

/// Pixels of the file for each one of the tile: enough for sharp screens.
const SCALE: i32 = 2;
/// Part of the names of the files: another one when the drawings change.
const REVISION: u32 = 1;
/// Side of the tiles.
const DOTS: i32 = 22;
const DOODLES: i32 = 240;
/// How the drawings lie in their tile, and how large each one is there.
const COLUMNS: usize = 5;
const ROWS: usize = 4;
const SIZE: f64 = 0.8;
/// How thick their lines are.
const STROKE: f64 = 1.5;

/// The pattern behind a conversation.
#[derive(Serialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum Pattern {
    None,
    #[default]
    Dots,
    Doodles,
}

// Read by hand: a word not known here must not make the whole file of the look
// unreadable.
impl<'de> Deserialize<'de> for Pattern {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(match serde_json::Value::deserialize(d)?.as_str() {
            Some("none") => Pattern::None,
            Some("doodles") => Pattern::Doodles,
            _ => Pattern::Dots,
        })
    }
}

impl Pattern {
    /// Side of its tile.
    pub fn side(self) -> i32 {
        if self == Pattern::Doodles { DOODLES } else { DOTS }
    }
}

/// The drawings, each around the middle of its own place and at most 16 to each
/// side. `M` goes to a point, `L` draws a line to one, `C` a curve, `Z` closes
/// and `O` is a circle, with its middle and its radius.
const DRAWINGS: [&str; COLUMNS * ROWS] = [
    // A bubble.
    "M -9 -11 L 9 -11 C 13 -11 15 -9 15 -5 L 15 3 C 15 7 13 9 9 9 L -3 9 L -9 14 L -9 9 C -13 9 -15 7 -15 3 L -15 -5 C -15 -9 -13 -11 -9 -11 Z O -6 -1 1 O 0 -1 1 O 6 -1 1",
    // A paper plane.
    "M -15 -1 L 15 -13 L 7 14 L -1 5 Z M -1 5 L 15 -13 M -1 5 L -3 13 L 3 9",
    // A heart.
    "M 0 12 C -20 -1 -13 -13 -6 -13 C -3 -13 -1 -11 0 -8 C 1 -11 3 -13 6 -13 C 13 -13 20 -1 0 12 Z",
    // Notes.
    "O -7 10 4 M -3 10 L -3 -10 L 11 -13 L 11 7 O 7 7 4 M -3 -5 L 11 -8",
    // A sticker.
    "M -9 -13 L 9 -13 C 12 -13 13 -12 13 -9 L 13 3 L 3 13 L -9 13 C -12 13 -13 12 -13 9 L -13 -9 C -13 -12 -12 -13 -9 -13 Z \
     M 13 3 L 7 3 C 4 3 3 4 3 7 L 3 13 O -5 -4 1 O 4 -4 1 M -7 3 C -5 6 -2 6 0 4",
    // A camera.
    "M -14 -7 L -7 -7 L -4 -11 L 4 -11 L 7 -7 L 14 -7 L 14 11 L -14 11 Z O 0 2 6",
    // A star.
    "M 0 -14 L 3.5 -4.9 L 13.3 -4.3 L 5.7 1.9 L 8.2 11.3 L 0 6 L -8.2 11.3 L -5.7 1.9 L -13.3 -4.3 L -3.5 -4.9 Z",
    // A microphone.
    "M -5 -9 C -5 -16 5 -16 5 -9 L 5 0 C 5 7 -5 7 -5 0 Z M -10 -1 C -10 13 10 13 10 -1 M 0 9.5 L 0 15 M -5 15 L 5 15",
    // A cup.
    "M -12 -6 L 8 -6 L 6 9 C 6 12 4 13 2 13 L -6 13 C -8 13 -10 12 -10 9 Z M 8 -3 C 15 -4 15 6 7 5 M -6 -15 C -9 -12 -3 -12 -6 -9 M 1 -15 C -2 -12 4 -12 1 -9",
    // An envelope.
    "M -15 -10 L 15 -10 L 15 10 L -15 10 Z M -15 -10 L 0 3 L 15 -10",
    // A smile.
    "O 0 0 14 O -5 -4 1.2 O 5 -4 1.2 M -7 4 C -4 9 4 9 7 4",
    // A leaf.
    "M -12 12 C -14 -6 -2 -14 13 -13 C 14 2 6 14 -8 8 M -12 12 L 5 -5",
    // A clock.
    "O 0 0 14 M 0 -8 L 0 0 L 6 4",
    // A present.
    "M -13 -5 L 13 -5 L 13 0 L -13 0 Z M -11 0 L -11 13 L 11 13 L 11 0 M 0 -5 L 0 13 M 0 -5 C -12 -6 -8 -16 0 -5 C 8 -16 12 -6 0 -5",
    // The moon.
    "M 6 -13 C -8 -14 -16 2 -8 10 C 0 16 12 12 13 3 C 4 7 -5 -3 6 -13 Z",
    // A telephone.
    "M -12 -9 C -12 -12 -9 -14 -7 -13 L -3 -6 L -6 -2 C -4 3 -1 6 4 8 L 8 4 L 14 8 C 15 11 12 14 9 14 C -3 13 -12 3 -12 -9 Z",
    // A cloud.
    "M -9 9 C -16 9 -16 -2 -9 -2 C -9 -12 5 -13 7 -4 C 15 -5 16 9 8 9 Z",
    // A lock.
    "M -10 -2 L 10 -2 L 10 13 L -10 13 Z M -6 -2 L -6 -7 C -6 -15 6 -15 6 -7 L 6 -2 O 0 5 2",
    // The sun.
    "O 0 0 6 M 0 -14 L 0 -10 M 0 10 L 0 14 M -14 0 L -10 0 M 10 0 L 14 0 M -10 -10 L -7 -7 M 7 7 L 10 10 M -10 10 L -7 7 M 7 -7 L 10 -10",
    // A paper clip.
    "M 10 -4 L -1 9 C -6 14 -13 8 -8 2 L 4 -11 C 8 -15 14 -10 10 -5 L 0 6 C -2 9 -6 6 -4 3 L 5 -7",
];

/// Follows a drawing with the pen.
fn trace(cr: &cairo::Context, drawing: &str) {
    let mut words = drawing.split_whitespace();
    while let Some(word) = words.next() {
        let mut n = || words.next().and_then(|n| n.parse::<f64>().ok()).unwrap_or_default();
        match word {
            "M" => cr.move_to(n(), n()),
            "L" => cr.line_to(n(), n()),
            "C" => cr.curve_to(n(), n(), n(), n(), n(), n()),
            "Z" => cr.close_path(),
            "O" => {
                cr.new_sub_path();
                cr.arc(n(), n(), n(), 0.0, TAU);
            }
            _ => log::warn!("[ui] a drawing has a line of no kind: {word}"),
        }
    }
}

/// Draws the tile of a pattern, for a dark ground or for a light one.
fn draw(pattern: Pattern, on_dark: bool) -> Result<cairo::ImageSurface, cairo::Error> {
    let side = pattern.side();
    let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, side * SCALE, side * SCALE)?;
    let cr = cairo::Context::new(&surface)?;
    cr.scale(SCALE.into(), SCALE.into());
    let ink = if on_dark { 1.0 } else { 0.0 };
    let side = f64::from(side);
    match pattern {
        Pattern::None => {}
        Pattern::Dots => {
            cr.set_source_rgba(ink, ink, ink, 0.06);
            cr.arc(side / 2.0, side / 2.0, 1.2, 0.0, TAU);
            cr.fill()?;
        }
        Pattern::Doodles => {
            cr.set_source_rgba(ink, ink, ink, 0.05);
            cr.set_line_width(STROKE / SIZE);
            cr.set_line_cap(cairo::LineCap::Round);
            cr.set_line_join(cairo::LineJoin::Round);
            let (wide, high) = (side / COLUMNS as f64, side / ROWS as f64);
            for (n, drawing) in DRAWINGS.iter().enumerate() {
                let (column, row) = (n % COLUMNS, n / COLUMNS);
                // Every second row begins half a place further on, and nothing
                // stands quite straight nor quite in line.
                let x = (column as f64 + if row % 2 == 0 { 0.25 } else { 0.75 }) * wide;
                let y = (row as f64 + 0.5) * high + [5.0, -6.0, 2.0][n % 3];
                let turn = [-0.22, 0.12, 0.3, -0.1, 0.2, -0.3, 0.05][n % 7];
                // What goes over an edge comes in at the other one.
                for from in [-side, 0.0, side] {
                    cr.save()?;
                    cr.translate(x + from, y);
                    cr.rotate(turn);
                    cr.scale(SIZE, SIZE);
                    trace(&cr, drawing);
                    cr.stroke()?;
                    cr.restore()?;
                }
            }
        }
    }
    drop(cr);
    Ok(surface)
}

fn folder() -> PathBuf {
    paths::cache_dir().join("patterns")
}

/// What the file with a tile is called.
fn name(pattern: Pattern, on_dark: bool) -> Option<String> {
    let word = match pattern {
        Pattern::None => return None,
        Pattern::Dots => "dots",
        Pattern::Doodles => "doodles",
    };
    Some(format!("{word}-{}-{REVISION}.png", if on_dark { "light" } else { "dark" }))
}

fn save(mut surface: cairo::ImageSurface, file: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let (width, height, stride) = (surface.width(), surface.height(), surface.stride());
    let bytes = glib::Bytes::from_owned(surface.data()?.to_vec());
    // What each pixel is one number of in memory.
    let format = if cfg!(target_endian = "big") { gdk::MemoryFormat::A8r8g8b8Premultiplied } else { gdk::MemoryFormat::B8g8r8a8Premultiplied };
    let texture = gdk::MemoryTexture::new(width, height, format, &bytes, stride as usize);
    std::fs::create_dir_all(folder())?;
    // In one piece: a file that is there is never drawn again.
    let half = file.with_extension(format!("{}.part", std::process::id()));
    texture.save_to_png(&half)?;
    std::fs::rename(&half, file)?;
    Ok(())
}

/// The address of the file with the tile of a pattern, which is drawn if it is
/// not there. The cache may have been emptied.
pub fn tile(pattern: Pattern, on_dark: bool) -> Option<String> {
    let file = folder().join(name(pattern, on_dark)?);
    if !file.is_file() {
        let drawn = draw(pattern, on_dark).map_err(Into::into).and_then(|surface| save(surface, &file));
        if let Err(e) = drawn {
            log::warn!("[ui] drawing what is behind the conversation: {e}");
            return None;
        }
    }
    // It goes in a quoted string.
    let uri = glib::filename_to_uri(&file, None).ok()?;
    Some(uri.replace('\\', "\\\\").replace('"', "\\\""))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How much ink each pixel of a tile has, line by line.
    fn ink(pattern: Pattern, on_dark: bool) -> Vec<Vec<u8>> {
        let mut surface = draw(pattern, on_dark).unwrap();
        let (width, stride) = (surface.width() as usize, surface.stride() as usize);
        let data = surface.data().unwrap();
        let of = |pixel: &[u8]| (u32::from_ne_bytes(pixel.try_into().unwrap()) >> 24) as u8;
        data.chunks(stride).map(|line| line[..width * 4].chunks(4).map(of).collect()).collect()
    }

    #[test]
    fn every_drawing_stays_in_its_place() {
        for drawing in DRAWINGS {
            let mut words = drawing.split_whitespace().peekable();
            while let Some(word) = words.next() {
                let wants = match word {
                    "M" | "L" => 2,
                    "C" => 6,
                    "O" => 3,
                    "Z" => 0,
                    other => panic!("{other} in {drawing}"),
                };
                let mut n = Vec::new();
                while let Some(number) = words.next_if(|word| word.parse::<f64>().is_ok()) {
                    n.push(number.parse::<f64>().unwrap());
                }
                assert_eq!(n.len(), wants, "{word} in {drawing}");
                // The points that pull a curve may lie outside of it.
                let end = &n[n.len().saturating_sub(2)..];
                let far = if word == "O" { n[0].abs().max(n[1].abs()) + n[2] } else { end.iter().fold(0.0, |far, n| n.abs().max(far)) };
                assert!(far <= 16.0, "{word} {n:?} in {drawing}");
            }
        }
    }

    #[test]
    fn a_tile_is_faint_and_goes_on_in_the_next_one() {
        for (pattern, most) in [(Pattern::Dots, 16), (Pattern::Doodles, 13)] {
            for on_dark in [true, false] {
                let tile = ink(pattern, on_dark);
                assert_eq!(tile.len(), (pattern.side() * SCALE) as usize);
                let there = tile.iter().flatten().filter(|ink| **ink > 0).count();
                assert!(there > 0 && there < tile.len() * tile.len() / 4, "{pattern:?}: {there}");
                assert!(tile.iter().flatten().all(|ink| *ink <= most), "{pattern:?}");
            }
        }
        // A line that is cut at one side is there at the other, as far as it
        // goes: nothing begins at an edge.
        let tile = ink(Pattern::Doodles, false);
        let last = tile.len() - 1;
        let cut = tile.iter().filter(|line| line[0] >= 12 || line[last] >= 12).count();
        assert!(cut > 0);
        assert!(tile.iter().filter(|line| line[0] >= 12).all(|line| line[last] > 0 || line[1] > 0));
        // Neither above nor below is anything cut.
        assert!(tile[0].iter().chain(&tile[last]).all(|ink| *ink == 0));
        assert!(ink(Pattern::None, false).iter().flatten().all(|ink| *ink == 0));
    }

    #[test]
    fn each_tile_has_a_file_of_its_own() {
        let all = [Pattern::Dots, Pattern::Doodles].map(|pattern| [true, false].map(|on_dark| name(pattern, on_dark).unwrap()));
        let mut names: Vec<_> = all.iter().flatten().collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), 4);
        assert_eq!(name(Pattern::None, true), None);
    }

    #[test]
    fn a_pattern_not_known_is_the_usual_one() {
        let read = |text: &str| serde_json::from_str::<Pattern>(text).unwrap();
        assert_eq!([read(r#""none""#), read(r#""dots""#), read(r#""doodles""#)], [Pattern::None, Pattern::Dots, Pattern::Doodles]);
        assert_eq!([read(r#""stripes""#), read("7"), read("null")], [Pattern::Dots; 3]);
        assert_eq!(serde_json::to_string(&Pattern::Doodles).unwrap(), r#""doodles""#);
    }
}

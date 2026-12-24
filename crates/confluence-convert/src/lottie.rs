//! Lottie to pixels. Files come from strangers, so the document is measured
//! before the renderer sees it.

use std::collections::HashMap;
use std::io::Read;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::Instant;

use anyhow::{Context, Result, anyhow, bail, ensure};
use flate2::read::GzDecoder;
use rasterlottie::{
    AnimatedValue, Animation, Asset, Layer, PreparedAnimation, RenderConfig, Renderer, Rgba8,
    ShapeItem,
};

use crate::frames::{Clip, SIDE, is_blank, pad, unpremultiply};
use crate::{CONVERSION_TIMEOUT, MAX_DURATION_MS, MAX_FRAMES};

/// Telegram's own stickers are at most 64 KB compressed, a megabyte or two
/// once unpacked.
const MAX_JSON: u64 = 4 << 20;
/// What the parsed document may take while the renderer prepares it, when
/// it holds four copies. The text says little about it: `{},` is three
/// bytes and becomes a kilobyte in each copy.
const MAX_PARSED: u64 = 256 << 20;
/// What each object, each array and each further value of the document
/// takes then, as measured with the renderer; see `weigh`.
const OBJECT_BYTES: u64 = 4096;
const ARRAY_BYTES: u64 = 512;
const VALUE_BYTES: u64 = 128;
const MAX_CANVAS: u32 = 4096;
const MAX_FPS: f32 = 240.0;
/// Layers drawn per frame once every precomposition is expanded, and
/// layers in the whole document.
const MAX_EXPANDED_LAYERS: u64 = 5000;
/// Shape items drawn per frame, each as many times as precompositions and
/// repeaters show it.
const MAX_EXPANDED_SHAPES: u64 = 20_000;
const MAX_PRECOMP_DEPTH: usize = 16;
/// Copies of a repeater, and steps between the first one and the original.
const MAX_REPEATER_COPIES: f32 = 64.0;
const MAX_STAR_POINTS: f32 = 256.0;

/// An animation ready to be drawn.
struct Prepared {
    renderer: PreparedAnimation,
    first: f64,
    frames: f64,
    fps: f64,
    /// Output size before padding.
    scale: f32,
}

/// Renders the animation at up to `fps` frames per second.
pub fn render(bytes: &[u8], fps: f64) -> Result<Clip> {
    let started = Instant::now();
    let prepared = prepare(bytes)?;
    let total_ms = (prepared.frames * 1000.0 / prepared.fps).min(MAX_DURATION_MS);
    let fps = fps
        .min(prepared.fps)
        .min(MAX_FRAMES as f64 * 1000.0 / total_ms);
    let count = ((total_ms * fps / 1000.0).round() as usize).clamp(1, MAX_FRAMES);
    let mut clip = Clip {
        width: SIDE,
        height: SIDE,
        frames: Vec::with_capacity(count),
        starts: Vec::with_capacity(count),
        total_ms,
    };
    for index in 0..count {
        ensure!(
            started.elapsed() < CONVERSION_TIMEOUT,
            "the animation takes too long to draw"
        );
        // Evenly spread, so the last frame is as long as the others.
        let start = index as f64 * total_ms / count as f64;
        clip.frames.push(draw(&prepared, start)?);
        clip.starts.push(start);
    }
    ensure!(
        clip.frames.iter().any(|frame| !is_blank(frame)),
        "the animation draws nothing"
    );
    Ok(clip)
}

/// The first frame that shows something.
pub fn first_frame(bytes: &[u8]) -> Result<Vec<u8>> {
    let prepared = prepare(bytes)?;
    let total_ms = (prepared.frames * 1000.0 / prepared.fps).min(MAX_DURATION_MS);
    for step in 0..=20 {
        let frame = draw(&prepared, total_ms * f64::from(step) / 21.0)?;
        if !is_blank(&frame) {
            return Ok(frame);
        }
    }
    bail!("the animation draws nothing")
}

fn prepare(bytes: &[u8]) -> Result<Prepared> {
    let json = unpack(bytes)?;
    weigh(&json)?;
    let animation = Animation::from_json_str(&json).context("not a Lottie document")?;
    drop(json);
    measure(&animation)?;
    let first = f64::from(animation.in_point);
    let frames = f64::from(animation.duration_frames());
    let fps = f64::from(animation.frame_rate);
    let scale = SIDE as f32 / animation.width.max(animation.height) as f32;
    let renderer = guarded(|| Renderer::default().prepare(&animation))?
        .map_err(|error| anyhow!("unsupported animation: {error}"))?;
    Ok(Prepared {
        renderer,
        first,
        frames,
        fps,
        scale,
    })
}

fn draw(prepared: &Prepared, at_ms: f64) -> Result<Vec<u8>> {
    // The end is exclusive: never ask for the frame after the last one.
    let frame = (at_ms * prepared.fps / 1000.0).min(prepared.frames - 0.001);
    let config = RenderConfig::new(Rgba8::TRANSPARENT, prepared.scale);
    let drawn = guarded(|| {
        prepared
            .renderer
            .render_frame((prepared.first + frame) as f32, config)
    })?
    .context("drawing the animation")?;
    // Rounding up can give one pixel too many on a side.
    let (width, height) = (drawn.width as usize, drawn.height as usize);
    let (w, h) = (width.min(SIDE), height.min(SIDE));
    let mut pixels = if (w, h) == (width, height) {
        drawn.pixels
    } else {
        drawn
            .pixels
            .chunks_exact(width * 4)
            .take(h)
            .flat_map(|row| &row[..w * 4])
            .copied()
            .collect()
    };
    unpremultiply(&mut pixels);
    Ok(pad(&pixels, w, h, (SIDE, SIDE)))
}

/// A bug of the renderer on a strange file must not take the caller down.
fn guarded<T>(work: impl FnOnce() -> T) -> Result<T> {
    catch_unwind(AssertUnwindSafe(work)).map_err(|_| anyhow!("the Lottie renderer failed"))
}

fn unpack(bytes: &[u8]) -> Result<String> {
    let mut json = String::new();
    if bytes.starts_with(&[0x1f, 0x8b]) {
        GzDecoder::new(bytes)
            .take(MAX_JSON + 1)
            .read_to_string(&mut json)
            .context("damaged .tgs file")?;
    } else {
        json = std::str::from_utf8(bytes)
            .context("not a Lottie document")?
            .to_owned();
    }
    ensure!(json.len() as u64 <= MAX_JSON, "the animation is too large");
    Ok(json)
}

/// Estimates what the document takes once parsed, from its punctuation
/// alone, so that nothing is built from one that is too large. Whether it
/// is a valid document is found out later.
fn weigh(json: &str) -> Result<()> {
    let mut parsed = 0u64;
    let (mut text, mut escaped) = (false, false);
    for byte in json.bytes() {
        if text {
            match byte {
                _ if escaped => escaped = false,
                b'\\' => escaped = true,
                b'"' => text = false,
                _ => {}
            }
            continue;
        }
        parsed += match byte {
            b'"' => {
                text = true;
                0
            }
            b'{' => OBJECT_BYTES,
            b'[' => ARRAY_BYTES,
            b',' | b':' => VALUE_BYTES,
            _ => 0,
        };
    }
    ensure!(parsed <= MAX_PARSED, "the animation is too large");
    Ok(())
}

/// Rejects animations that would take absurd memory or time to draw. It
/// reads what the renderer was given and finds a precomposition the way
/// the renderer does, so that both follow the same layers.
fn measure(animation: &Animation) -> Result<()> {
    let (width, height) = (animation.width, animation.height);
    ensure!(
        (1..=MAX_CANVAS).contains(&width) && (1..=MAX_CANVAS).contains(&height),
        "absurd canvas size {width}x{height}"
    );
    let fps = animation.frame_rate;
    ensure!((1.0..=MAX_FPS).contains(&fps), "absurd frame rate {fps}");
    let length = animation.out_point - animation.in_point;
    ensure!(length > 0.0 && length.is_finite(), "the animation is empty");

    // The renderer prepares every composition, also those that nothing
    // uses, and layers chained as parents cost it the cube of their number.
    let listed = animation
        .assets
        .iter()
        .fold(animation.layers.len(), |sum, asset| {
            sum.saturating_add(asset.layers.len())
        });
    ensure!(
        listed as u64 <= MAX_EXPANDED_LAYERS,
        "the animation has too many layers"
    );

    // Of several assets with one name the renderer takes the first, and
    // one without a name is called "".
    let mut assets = HashMap::new();
    for asset in &animation.assets {
        assets.entry(asset.id.as_str()).or_insert(asset);
    }
    let drawn = expanded(&animation.layers, &assets, &mut HashMap::new(), 0)?;
    ensure!(
        drawn.layers <= MAX_EXPANDED_LAYERS,
        "the animation has too many layers"
    );
    ensure!(
        drawn.shapes <= MAX_EXPANDED_SHAPES,
        "the animation has too many shapes"
    );
    Ok(())
}

/// What a frame draws.
#[derive(Clone, Copy, Default)]
struct Drawn {
    layers: u64,
    shapes: u64,
}

/// Layers and shapes of a composition with those of the precompositions it
/// uses. Known totals are kept, so nested reuse costs nothing to count.
fn expanded<'a>(
    layers: &'a [Layer],
    assets: &HashMap<&'a str, &'a Asset>,
    known: &mut HashMap<&'a str, Drawn>,
    depth: usize,
) -> Result<Drawn> {
    ensure!(
        depth <= MAX_PRECOMP_DEPTH,
        "precompositions nested too deep"
    );
    let mut total = Drawn::default();
    for layer in layers {
        total.layers = total.layers.saturating_add(1);
        total.shapes = total.shapes.saturating_add(expanded_shapes(&layer.shapes)?);
        let Some(id) = layer.ref_id.as_deref() else {
            continue;
        };
        let inner = match (known.get(id), assets.get(id)) {
            (Some(drawn), _) => *drawn,
            (None, Some(asset)) => {
                let drawn = expanded(&asset.layers, assets, known, depth + 1)?;
                known.insert(id, drawn);
                drawn
            }
            (None, None) => Drawn::default(),
        };
        total.layers = total.layers.saturating_add(inner.layers);
        total.shapes = total.shapes.saturating_add(inner.shapes);
    }
    Ok(total)
}

/// Shape items in a list and in the groups inside it, as many times as its
/// repeater draws them. Repeaters and stars multiply geometry by a number
/// in the file, which is checked here.
fn expanded_shapes(items: &[ShapeItem]) -> Result<u64> {
    let (mut total, mut copies) = (0u64, 1u64);
    for item in items {
        total = total
            .saturating_add(1)
            .saturating_add(expanded_shapes(&item.items)?);
        match item.item_type.as_str() {
            "rp" => {
                let count = constant(item.repeater_copies())?;
                // Each copy is placed by going over all the steps to it.
                let offset = constant(item.repeater_offset())?.abs();
                ensure!(
                    count <= MAX_REPEATER_COPIES && offset <= MAX_REPEATER_COPIES,
                    "a shape repeats too many times"
                );
                copies = copies.max(count.ceil() as u64);
            }
            "sr" => {
                let points = constant(item.polystar_points().as_ref())?;
                ensure!(points <= MAX_STAR_POINTS, "a shape repeats too many times");
            }
            _ => {}
        }
    }
    Ok(total.saturating_mul(copies))
}

/// The number a property keeps for the whole animation. One that changes
/// has no bound: between two keyframes the easing can take it far beyond
/// both.
fn constant(value: Option<&AnimatedValue>) -> Result<f32> {
    match value {
        None => Ok(0.0),
        Some(value) => value
            .as_scalar()
            .context("a shape repeats a changing number of times"),
    }
}

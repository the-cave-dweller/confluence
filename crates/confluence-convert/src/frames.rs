//! Decoded animations in memory and the pixel operations the converters
//! share. Pixels are RGBA, 8 bits per channel, alpha not premultiplied.

/// One side of a sticker, in pixels, on every network.
pub const SIDE: usize = 512;

/// A decoded animation.
pub struct Clip {
    pub width: usize,
    pub height: usize,
    pub frames: Vec<Vec<u8>>,
    /// When each frame appears, in milliseconds from the start.
    pub starts: Vec<f64>,
    /// When the last frame ends.
    pub total_ms: f64,
}

impl Clip {
    /// The frame on screen at a moment.
    pub fn index_at(&self, ms: f64) -> usize {
        // Half a millisecond of slack: containers round times to whole ones.
        self.starts
            .partition_point(|start| *start <= ms + 0.5)
            .saturating_sub(1)
    }

    /// The highest frame rate the animation really uses.
    pub fn fps(&self) -> f64 {
        if self.total_ms <= 0.0 {
            return 1.0;
        }
        self.frames.len() as f64 * 1000.0 / self.total_ms
    }

    /// True when nothing moves.
    pub fn is_static(&self) -> bool {
        self.frames.windows(2).all(|pair| pair[0] == pair[1])
    }

    /// The first frame with something in it: many animations start empty
    /// and an empty picture is of no use as a still.
    pub fn first_visible(&self) -> usize {
        self.frames
            .iter()
            .position(|frame| !is_blank(frame))
            .unwrap_or(0)
    }
}

pub fn is_blank(rgba: &[u8]) -> bool {
    rgba.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 0)
}

/// Turns premultiplied pixels into straight ones, in place.
pub fn unpremultiply(rgba: &mut [u8]) {
    for pixel in rgba.as_chunks_mut::<4>().0 {
        let alpha = u32::from(pixel[3]);
        if alpha == 0 || alpha == 255 {
            continue;
        }
        for channel in &mut pixel[..3] {
            *channel = ((u32::from(*channel) * 255 + alpha / 2) / alpha).min(255) as u8;
        }
    }
}

/// The size of a picture scaled so its longer side is [`SIDE`].
pub fn fitted(width: usize, height: usize) -> (usize, usize) {
    let longest = width.max(height).max(1);
    let scale = |side: usize| ((side * SIDE + longest / 2) / longest).clamp(1, SIDE);
    (scale(width), scale(height))
}

/// Centres a picture on a larger transparent canvas.
pub fn pad(rgba: &[u8], width: usize, height: usize, to: (usize, usize)) -> Vec<u8> {
    if (width, height) == to {
        return rgba.to_vec();
    }
    let mut out = vec![0; to.0 * to.1 * 4];
    let left = (to.0 - width) / 2;
    let top = (to.1 - height) / 2;
    for (y, row) in rgba.chunks_exact(width * 4).enumerate() {
        let at = ((top + y) * to.0 + left) * 4;
        out[at..at + width * 4].copy_from_slice(row);
    }
    out
}

/// Scales a picture with a triangle filter, wide enough to average when
/// shrinking. Colours are weighted by alpha so edges get no dark fringe.
pub fn resize(rgba: &[u8], width: usize, height: usize, to: (usize, usize)) -> Vec<u8> {
    if (width, height) == to {
        return rgba.to_vec();
    }
    let premultiplied: Vec<f32> = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| {
            let a = f32::from(p[3]) / 255.0;
            [
                f32::from(p[0]) * a,
                f32::from(p[1]) * a,
                f32::from(p[2]) * a,
                f32::from(p[3]),
            ]
        })
        .collect();

    let columns = weights(width, to.0);
    let mut across = vec![0f32; to.0 * height * 4];
    for y in 0..height {
        for (x, (first, taps)) in columns.iter().enumerate() {
            let out = (y * to.0 + x) * 4;
            for (tap, weight) in taps.iter().enumerate() {
                let from = (y * width + first + tap) * 4;
                for c in 0..4 {
                    across[out + c] += premultiplied[from + c] * weight;
                }
            }
        }
    }
    let rows = weights(height, to.1);
    let mut result = vec![0f32; to.0 * to.1 * 4];
    for (y, (first, taps)) in rows.iter().enumerate() {
        let out = &mut result[y * to.0 * 4..(y + 1) * to.0 * 4];
        for (tap, weight) in taps.iter().enumerate() {
            let from = (first + tap) * to.0 * 4;
            for (value, source) in out.iter_mut().zip(&across[from..from + to.0 * 4]) {
                *value += source * weight;
            }
        }
    }
    result
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| {
            let alpha = p[3].round().clamp(0.0, 255.0);
            if alpha == 0.0 {
                return [0; 4];
            }
            let straight = |v: f32| (v * 255.0 / p[3]).round().clamp(0.0, 255.0) as u8;
            [straight(p[0]), straight(p[1]), straight(p[2]), alpha as u8]
        })
        .collect()
}

/// For every output position, the first input position and the weights.
fn weights(from: usize, to: usize) -> Vec<(usize, Vec<f32>)> {
    let ratio = from as f32 / to as f32;
    let radius = ratio.max(1.0);
    (0..to)
        .map(|position| {
            let centre = (position as f32 + 0.5) * ratio - 0.5;
            let first = (centre - radius).ceil().max(0.0) as usize;
            let last = ((centre + radius).floor() as usize).min(from - 1);
            let mut taps: Vec<f32> = (first..=last)
                .map(|i| (1.0 - (i as f32 - centre).abs() / radius).max(0.0))
                .collect();
            let sum: f32 = taps.iter().sum();
            if sum > 0.0 {
                taps.iter_mut().for_each(|w| *w /= sum);
            } else {
                taps = vec![1.0];
            }
            (first, taps)
        })
        .collect()
}

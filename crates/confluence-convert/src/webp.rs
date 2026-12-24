//! WebP through a statically linked libwebp: pure Rust encoders only do
//! lossless stills, far too large for an animation.

use std::ffi::CStr;
use std::mem::MaybeUninit;
use std::ptr;
use std::thread;
use std::time::Instant;

use anyhow::{Context, Result, anyhow, bail, ensure};
use libwebp_sys as sys;

use crate::CONVERSION_TIMEOUT;
use crate::frames::{Clip, SIDE, fitted, resize};

/// WhatsApp's limits for stickers, from its developer documentation
/// (https://github.com/WhatsApp/stickers/blob/main/Android/README.md):
/// exactly 512x512 pixels; "Animated stickers must be less than or equal to
/// 500 KB", static ones 100 KB; every frame at least 8 ms; the whole
/// animation at most 10 seconds.
pub const WHATSAPP_ANIMATED_BYTES: usize = 500_000;
pub const WHATSAPP_STILL_BYTES: usize = 100_000;
pub const WHATSAPP_MIN_FRAME_MS: f64 = 8.0;
pub const WHATSAPP_MAX_DURATION_MS: f64 = 10_000.0;

/// What is aimed for, a little under the limits.
const ANIMATED_TARGET: usize = WHATSAPP_ANIMATED_BYTES - 10_000;
const STILL_TARGET: usize = WHATSAPP_STILL_BYTES - 2_000;

/// The largest side of a WebP that is decoded.
const MAX_INPUT_SIDE: i32 = 2048;

/// One way of encoding, from best to smallest.
#[derive(Clone, Copy, Debug)]
struct Step {
    fps: f64,
    quality: f32,
    /// Below 100 the transparency is reduced to fewer levels.
    alpha: i32,
    /// Side the picture is shrunk to and enlarged from, to drop detail.
    detail: usize,
}

const fn step(fps: f64, quality: f32, alpha: i32, detail: usize) -> Step {
    Step {
        fps,
        quality,
        alpha,
        detail,
    }
}

/// Quality goes first, then frames per second, then detail.
const STEPS: &[Step] = &[
    step(30.0, 80.0, 100, SIDE),
    step(30.0, 65.0, 90, SIDE),
    step(30.0, 50.0, 80, SIDE),
    step(24.0, 50.0, 80, SIDE),
    step(20.0, 45.0, 70, SIDE),
    step(15.0, 45.0, 70, SIDE),
    step(15.0, 30.0, 50, SIDE),
    step(12.0, 25.0, 40, SIDE),
    step(12.0, 20.0, 30, SIDE / 2),
    step(12.0, 8.0, 10, SIDE / 3),
    step(12.0, 1.0, 0, SIDE / 6),
];

/// Encodes a 512x512 animation within WhatsApp's limits.
pub fn animate(clip: &Clip) -> Result<Vec<u8>> {
    ensure!((clip.width, clip.height) == (SIDE, SIDE), "wrong size");
    // libwebp writes a plain picture for these, so its limit applies.
    if clip.is_static() {
        return still(&clip.frames[0]);
    }
    let deadline = Instant::now() + CONVERSION_TIMEOUT;
    // A few attempts at once; each needs some megabytes of its own.
    let width = thread::available_parallelism()
        .map_or(1, usize::from)
        .clamp(1, 4);

    let mut rest = STEPS;
    let mut batch = 1;
    while !rest.is_empty() {
        let (now, later) = rest.split_at(batch.min(rest.len()));
        rest = later;
        batch = width;
        let results: Vec<Result<Vec<u8>>> = thread::scope(|scope| {
            let workers: Vec<_> = now
                .iter()
                .map(|step| scope.spawn(move || encode(clip, *step, deadline)))
                .collect();
            workers
                .into_iter()
                .map(|worker| {
                    worker
                        .join()
                        .unwrap_or_else(|_| Err(anyhow!("the WebP encoder failed")))
                })
                .collect()
        });
        for (step, result) in now.iter().zip(results) {
            let bytes = result?;
            log::debug!("[convert] webp {step:?}: {} bytes", bytes.len());
            if bytes.len() <= ANIMATED_TARGET {
                return Ok(bytes);
            }
        }
    }
    bail!("the animation does not fit in a sticker")
}

/// Encodes a 512x512 picture within WhatsApp's limit for static stickers.
pub fn still(rgba: &[u8]) -> Result<Vec<u8>> {
    const STEPS: &[(f32, i32, usize)] = &[
        (90.0, 100, SIDE),
        (75.0, 100, SIDE),
        (50.0, 80, SIDE),
        (25.0, 50, SIDE),
        (20.0, 30, SIDE / 2),
        (5.0, 0, SIDE / 6),
    ];
    for (quality, alpha, detail) in STEPS {
        let config = config(*quality, *alpha)?;
        let bytes = picture(rgba, *detail)?.encode(&config)?;
        if bytes.len() <= STILL_TARGET {
            return Ok(bytes);
        }
    }
    bail!("the picture does not fit in a sticker")
}

/// A 512x512 picture, blurred when less detail is asked for.
fn picture(rgba: &[u8], detail: usize) -> Result<Picture> {
    if detail >= SIDE {
        return Picture::new(rgba, SIDE, SIDE);
    }
    let small = resize(rgba, SIDE, SIDE, (detail, detail));
    let soft = resize(&small, detail, detail, (SIDE, SIDE));
    Picture::new(&soft, SIDE, SIDE)
}

fn config(quality: f32, alpha: i32) -> Result<sys::WebPConfig> {
    let mut config =
        sys::WebPConfig::new_with_preset(sys::WebPPreset::WEBP_PRESET_DRAWING, quality)
            .map_err(|()| anyhow!("libwebp version mismatch"))?;
    config.method = 4;
    config.alpha_quality = alpha;
    Ok(config)
}

/// Which frames to show and when, at most `fps` per second.
fn schedule(clip: &Clip, fps: f64) -> Vec<(usize, i32)> {
    let total = clip.total_ms.min(WHATSAPP_MAX_DURATION_MS);
    // Frames already slower than asked keep their own times.
    if clip.fps() <= fps + 0.5 {
        let mut last = f64::NEG_INFINITY;
        return clip
            .starts
            .iter()
            .enumerate()
            .filter(|(_, start)| {
                let keep = **start < total && **start - last >= WHATSAPP_MIN_FRAME_MS;
                if keep {
                    last = **start;
                }
                keep
            })
            .map(|(index, start)| (index, start.round() as i32))
            .collect();
    }
    let count = ((total * fps / 1000.0).round() as usize).max(1);
    (0..count)
        .map(|i| {
            let start = i as f64 * total / count as f64;
            (clip.index_at(start), start.round() as i32)
        })
        .collect()
}

fn encode(clip: &Clip, step: Step, deadline: Instant) -> Result<Vec<u8>> {
    let config = config(step.quality, step.alpha)?;
    let encoder = AnimEncoder::new(SIDE as i32, SIDE as i32)?;
    for (index, start) in schedule(clip, step.fps) {
        ensure!(Instant::now() < deadline, "encoding takes too long");
        let mut picture = picture(&clip.frames[index], step.detail)?;
        encoder.add(&mut picture, start, &config)?;
    }
    encoder.finish(clip.total_ms.min(WHATSAPP_MAX_DURATION_MS).round() as i32)
}

/// Decodes the first `limit_ms` of an animated or still WebP, scaled so its
/// longer side is 512. Only the frames an output of `fps` frames per second
/// would show are kept, which bounds the memory taken.
pub fn decode(bytes: &[u8], fps: f64, limit_ms: f64) -> Result<Clip> {
    // SAFETY: `features` is plain data that libwebp fills in on success, and
    // it reads at most the given length.
    let features = unsafe {
        let mut features = MaybeUninit::<sys::WebPBitstreamFeatures>::zeroed();
        let status = sys::WebPGetFeatures(bytes.as_ptr(), bytes.len(), features.as_mut_ptr());
        ensure!(
            status == sys::VP8StatusCode::VP8_STATUS_OK,
            "not a WebP file"
        );
        features.assume_init()
    };
    // Checked before the decoder allocates its canvas.
    ensure!(
        (1..=MAX_INPUT_SIDE).contains(&features.width)
            && (1..=MAX_INPUT_SIDE).contains(&features.height),
        "absurd WebP size {}x{}",
        features.width,
        features.height
    );
    let mut decoder = AnimDecoder::new(bytes)?;
    let (width, height) = decoder.size;
    let size = fitted(width, height);
    let started = Instant::now();
    let mut clip = Clip {
        width: size.0,
        height: size.1,
        frames: Vec::new(),
        starts: Vec::new(),
        total_ms: 0.0,
    };
    let tick = 1000.0 / fps;
    let mut previous_end = 0;
    while clip.total_ms < limit_ms {
        ensure!(
            started.elapsed() < CONVERSION_TIMEOUT,
            "decoding takes too long"
        );
        let Some((pixels, end)) = decoder.next()? else {
            break;
        };
        let start = clip.total_ms;
        // Browsers show frames of 10 ms or less for a tenth of a second,
        // and files are made with that in mind.
        let length = match end.saturating_sub(previous_end) {
            ..=10 => 100.0,
            length => f64::from(length),
        };
        previous_end = end;
        clip.total_ms += length;
        // The first output frame that starts within this one, if any.
        let shown = (start / tick - 1e-6).ceil() * tick;
        if clip.frames.is_empty() || shown < clip.total_ms {
            clip.frames.push(resize(pixels, width, height, size));
            clip.starts.push(start);
        }
    }
    ensure!(!clip.frames.is_empty(), "the WebP has no frames");
    clip.total_ms = clip.total_ms.min(limit_ms);
    Ok(clip)
}

/// A picture owned by libwebp.
struct Picture(sys::WebPPicture);

impl Picture {
    fn new(rgba: &[u8], width: usize, height: usize) -> Result<Self> {
        ensure!(rgba.len() == width * height * 4, "wrong picture length");
        let mut picture =
            Self(sys::WebPPicture::new().map_err(|()| anyhow!("libwebp version mismatch"))?);
        picture.0.use_argb = 1;
        picture.0.width = width as i32;
        picture.0.height = height as i32;
        // SAFETY: the picture is initialised and the buffer holds exactly
        // `height` rows of `width * 4` bytes, checked above.
        let ok =
            unsafe { sys::WebPPictureImportRGBA(&mut picture.0, rgba.as_ptr(), width as i32 * 4) };
        ensure!(ok != 0, "out of memory");
        Ok(picture)
    }

    fn encode(&mut self, config: &sys::WebPConfig) -> Result<Vec<u8>> {
        // SAFETY: the writer outlives the call that uses it, is cleared
        // once its bytes are copied, and the picture is valid.
        unsafe {
            let mut writer = MaybeUninit::<sys::WebPMemoryWriter>::zeroed();
            sys::WebPMemoryWriterInit(writer.as_mut_ptr());
            self.0.writer = Some(sys::WebPMemoryWrite);
            self.0.custom_ptr = writer.as_mut_ptr().cast();
            let ok = sys::WebPEncode(config, &mut self.0);
            self.0.custom_ptr = ptr::null_mut();
            let mut writer = writer.assume_init();
            let bytes = if ok != 0 && !writer.mem.is_null() {
                Some(std::slice::from_raw_parts(writer.mem, writer.size).to_vec())
            } else {
                None
            };
            sys::WebPMemoryWriterClear(&mut writer);
            bytes.with_context(|| format!("libwebp: {:?}", self.0.error_code))
        }
    }
}

impl Drop for Picture {
    fn drop(&mut self) {
        // SAFETY: initialised in `new`, freed only here.
        unsafe { sys::WebPPictureFree(&mut self.0) }
    }
}

struct AnimEncoder(*mut sys::WebPAnimEncoder);

impl AnimEncoder {
    fn new(width: i32, height: i32) -> Result<Self> {
        let version = sys::WebPGetMuxABIVersion();
        // SAFETY: the options are plain data that libwebp fills in before
        // they are read.
        let encoder = unsafe {
            let mut options = MaybeUninit::<sys::WebPAnimEncoderOptions>::zeroed();
            ensure!(
                sys::WebPAnimEncoderOptionsInitInternal(options.as_mut_ptr(), version) != 0,
                "libwebp version mismatch"
            );
            let mut options = options.assume_init();
            // Zero is forever; the background is transparent.
            options.anim_params.loop_count = 0;
            options.anim_params.bgcolor = 0;
            sys::WebPAnimEncoderNewInternal(width, height, &options, version)
        };
        ensure!(!encoder.is_null(), "out of memory");
        Ok(Self(encoder))
    }

    fn add(&self, picture: &mut Picture, start: i32, config: &sys::WebPConfig) -> Result<()> {
        // SAFETY: the encoder, picture and config are all valid.
        let ok = unsafe { sys::WebPAnimEncoderAdd(self.0, &mut picture.0, start, config) };
        ensure!(ok != 0, "libwebp: {}", self.error());
        Ok(())
    }

    fn finish(self, end: i32) -> Result<Vec<u8>> {
        // SAFETY: a null picture marks the end; the assembled data is copied
        // before it is freed.
        unsafe {
            let mut data = sys::WebPData::default();
            let ok = sys::WebPAnimEncoderAdd(self.0, ptr::null_mut(), end, ptr::null()) != 0
                && sys::WebPAnimEncoderAssemble(self.0, &mut data) != 0;
            ensure!(ok && !data.bytes.is_null(), "libwebp: {}", self.error());
            let bytes = std::slice::from_raw_parts(data.bytes, data.size).to_vec();
            sys::WebPDataClear(&mut data);
            Ok(bytes)
        }
    }

    fn error(&self) -> String {
        // SAFETY: libwebp returns a string that lives as long as the encoder.
        unsafe {
            let text = sys::WebPAnimEncoderGetError(self.0);
            if text.is_null() {
                return "unknown error".into();
            }
            CStr::from_ptr(text).to_string_lossy().into_owned()
        }
    }
}

impl Drop for AnimEncoder {
    fn drop(&mut self) {
        // SAFETY: created in `new`, deleted only here.
        unsafe { sys::WebPAnimEncoderDelete(self.0) }
    }
}

/// Borrows the file: libwebp reads it while decoding.
struct AnimDecoder<'a> {
    decoder: *mut sys::WebPAnimDecoder,
    size: (usize, usize),
    _data: Box<sys::WebPData>,
    _file: &'a [u8],
}

impl<'a> AnimDecoder<'a> {
    fn new(file: &'a [u8]) -> Result<Self> {
        let data = Box::new(sys::WebPData {
            bytes: file.as_ptr(),
            size: file.len(),
        });
        // SAFETY: the options are filled in before they are read, and the
        // file outlives the decoder.
        let decoder = unsafe {
            let mut options = MaybeUninit::<sys::WebPAnimDecoderOptions>::zeroed();
            ensure!(
                sys::WebPAnimDecoderOptionsInit(options.as_mut_ptr()) != 0,
                "libwebp version mismatch"
            );
            let mut options = options.assume_init();
            options.color_mode = sys::WEBP_CSP_MODE::MODE_RGBA;
            sys::WebPAnimDecoderNew(&*data, &options)
        };
        ensure!(!decoder.is_null(), "damaged WebP file");
        let mut this = Self {
            decoder,
            size: (0, 0),
            _data: data,
            _file: file,
        };
        // SAFETY: the decoder was just created, and the information is
        // plain data that is only read when libwebp says it filled it in.
        unsafe {
            let mut info = MaybeUninit::<sys::WebPAnimInfo>::zeroed();
            ensure!(
                sys::WebPAnimDecoderGetInfo(this.decoder, info.as_mut_ptr()) != 0,
                "damaged WebP file"
            );
            let info = info.assume_init();
            this.size = (info.canvas_width as usize, info.canvas_height as usize);
        }
        Ok(this)
    }

    /// The next complete frame and when it ends, in milliseconds.
    fn next(&mut self) -> Result<Option<(&[u8], i32)>> {
        // SAFETY: the decoder is valid, and the buffer it hands out has the
        // size of the canvas and stays untouched until the next call, which
        // the exclusive borrow holds back.
        unsafe {
            if sys::WebPAnimDecoderHasMoreFrames(self.decoder) == 0 {
                return Ok(None);
            }
            let mut pixels = ptr::null_mut();
            let mut end = 0;
            let ok = sys::WebPAnimDecoderGetNext(self.decoder, &mut pixels, &mut end);
            ensure!(ok != 0 && !pixels.is_null(), "damaged WebP file");
            let length = self.size.0 * self.size.1 * 4;
            Ok(Some((std::slice::from_raw_parts(pixels, length), end)))
        }
    }
}

impl Drop for AnimDecoder<'_> {
    fn drop(&mut self) {
        // SAFETY: created in `new`, deleted only here.
        unsafe { sys::WebPAnimDecoderDelete(self.decoder) }
    }
}

//! Whole conversions, on animations written here. Nothing is left behind:
//! every file is in a temporary directory.

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use flate2::Compression;
use flate2::write::GzEncoder;
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::frames::{Clip, SIDE, is_blank};
use crate::vp9::Tool;
use crate::webm::{self, Packet, Video};
use crate::*;

fn fixed(value: Value) -> Value {
    json!({"a": 0, "k": value})
}

/// A property that goes from one value to another over the animation.
fn moving(from: Value, to: Value, end: u32) -> Value {
    let ease = json!({"x": [0.5], "y": [0.5]});
    json!({"a": 1, "k": [
        {"t": 0, "s": from, "i": ease, "o": ease},
        {"t": end, "s": to}
    ]})
}

fn placed(position: Value, rotation: Value) -> Value {
    json!({
        "o": fixed(json!(100)), "r": rotation, "p": position,
        "a": fixed(json!([0, 0, 0])), "s": fixed(json!([100, 100, 100]))
    })
}

fn group(mut items: Vec<Value>) -> Value {
    items.push(json!({
        "ty": "tr", "p": fixed(json!([0, 0])), "a": fixed(json!([0, 0])),
        "s": fixed(json!([100, 100])), "r": fixed(json!(0)), "o": fixed(json!(100)),
        "sk": fixed(json!(0)), "sa": fixed(json!(0))
    }));
    json!({"ty": "gr", "it": items})
}

fn shapes(index: u32, end: u32, transform: Value, shapes: Vec<Value>) -> Value {
    json!({
        "ty": 4, "ind": index, "ip": 0, "op": end, "st": 0, "sr": 1,
        "ks": transform, "shapes": shapes
    })
}

fn document(width: u32, height: u32, fps: u32, end: u32, layers: Vec<Value>) -> Value {
    json!({
        "v": "5.5.2", "tgs": 1, "fr": fps, "ip": 0, "op": end,
        "w": width, "h": height, "ddd": 0, "assets": [], "layers": layers
    })
}

fn ellipse(size: u32) -> Value {
    json!({"ty": "el", "p": fixed(json!([0, 0])), "s": fixed(json!([size, size]))})
}

fn fill(color: [f32; 3]) -> Value {
    let [r, g, b] = color;
    json!({"ty": "fl", "c": fixed(json!([r, g, b, 1])), "o": fixed(json!(100)), "r": 1})
}

fn repeater(copies: u32, offset: i32) -> Value {
    json!({"ty": "rp", "c": fixed(json!(copies)), "o": fixed(json!(offset)), "m": 1, "tr": {
        "p": fixed(json!([130, 0])), "a": fixed(json!([0, 0])), "s": fixed(json!([100, 100])),
        "r": fixed(json!(0)), "so": fixed(json!(100)), "eo": fixed(json!(100))
    }})
}

/// The ball with a repeater in its group.
fn repeated(copies: Value, offset: Value) -> Value {
    let mut document = ball(60);
    let mut item = repeater(0, 0);
    (item["c"], item["o"]) = (copies, offset);
    let items = document["layers"][0]["shapes"][0]["it"]
        .as_array_mut()
        .unwrap();
    items.insert(2, item);
    document
}

/// A ball crossing the canvas: fill and moving transform.
fn ball(end: u32) -> Value {
    let path = moving(json!([100, 256, 0]), json!([412, 256, 0]), end);
    document(
        512,
        512,
        60,
        end,
        vec![shapes(
            1,
            end,
            placed(path, fixed(json!(0))),
            vec![group(vec![ellipse(120), fill([1.0, 0.2, 0.1])])],
        )],
    )
}

/// A stroke drawn by a trim path.
fn trimmed() -> Value {
    document(
        512,
        512,
        60,
        120,
        vec![shapes(
            1,
            120,
            placed(fixed(json!([256, 256, 0])), fixed(json!(0))),
            vec![group(vec![
                ellipse(300),
                json!({"ty": "tm", "s": fixed(json!(0)), "e": moving(json!([5]), json!([100]), 120),
                   "o": fixed(json!(0)), "m": 1}),
                json!({"ty": "st", "c": fixed(json!([0, 0.4, 1, 1])), "o": fixed(json!(100)),
                   "w": fixed(json!(24)), "lc": 2, "lj": 2}),
            ])],
        )],
    )
}

/// A turning square with a gradient, inside a precomposition used twice.
fn nested() -> Value {
    let mut all = document(
        512,
        512,
        30,
        60,
        vec![
            json!({"ty": 0, "ind": 1, "refId": "inner", "ip": 0, "op": 60, "st": 0, "sr": 1,
               "w": 512, "h": 512, "ks": placed(fixed(json!([0, 0, 0])), fixed(json!(0)))}),
            json!({"ty": 0, "ind": 2, "refId": "inner", "ip": 0, "op": 60, "st": 0, "sr": 1,
               "w": 512, "h": 512, "ks": placed(fixed(json!([200, 200, 0])), fixed(json!(0)))}),
        ],
    );
    let square = json!({"ty": "sh", "ks": fixed(json!({
        "c": true, "v": [[-80, -80], [80, -80], [80, 80], [-80, 80]],
        "i": [[0, 0], [0, 0], [0, 0], [0, 0]], "o": [[0, 0], [0, 0], [0, 0], [0, 0]]
    }))});
    let gradient = json!({"ty": "gf", "o": fixed(json!(100)), "r": 1, "t": 1,
        "s": fixed(json!([-80, 0])), "e": fixed(json!([80, 0])),
        "g": {"p": 2, "k": fixed(json!([0, 1, 0.8, 0, 1, 0.6, 0, 0.8]))}});
    all["assets"] = json!([{"id": "inner", "layers": [shapes(
        1,
        60,
        placed(fixed(json!([150, 150, 0])), moving(json!([0]), json!([90]), 60)),
        vec![group(vec![square, gradient])],
    )]}]);
    all
}

/// Says what is left unchecked for want of a program. Where they are all
/// expected, as when the packages are built, that is a failure: set
/// `CONFLUENCE_REQUIRE_TOOLS=1` there.
pub(crate) fn skipped(why: &str) {
    let required = std::env::var_os("CONFLUENCE_REQUIRE_TOOLS");
    assert!(
        required.is_none_or(|value| value.is_empty() || value == "0"),
        "{why}"
    );
    println!("skipped: {why}");
}

struct Files(TempDir);

impl Files {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    fn put(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.path().join(name);
        fs::write(&path, bytes).unwrap();
        path
    }

    fn tgs(&self, document: &Value) -> PathBuf {
        let mut gzip = GzEncoder::new(Vec::new(), Compression::best());
        gzip.write_all(document.to_string().as_bytes()).unwrap();
        self.put("sticker.tgs", &gzip.finish().unwrap())
    }
}

/// Decodes a result keeping every frame of up to 60 per second.
fn open(webp: &[u8]) -> Clip {
    webp::decode(webp, 60.0, 20_000.0).unwrap()
}

/// The number of times to loop from the ANIM chunk; none in a still.
fn loops(webp: &[u8]) -> Option<u16> {
    let at = webp.windows(4).position(|chunk| chunk == b"ANIM")?;
    Some(u16::from_le_bytes([webp[at + 12], webp[at + 13]]))
}

/// Mean difference of what is seen over grey.
fn difference(a: &[u8], b: &[u8]) -> f64 {
    assert_eq!(a.len(), b.len());
    let seen = |p: &[u8], c: usize| {
        let alpha = f64::from(p[3]) / 255.0;
        f64::from(p[c]) * alpha + 128.0 * (1.0 - alpha)
    };
    let sum: f64 = a
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_chunks::<4>().0)
        .map(|(a, b)| (0..3).map(|c| (seen(a, c) - seen(b, c)).abs()).sum::<f64>())
        .sum();
    sum / (a.len() / 4 * 3) as f64
}

fn check_whatsapp(webp: &[u8], length_ms: f64) -> Clip {
    assert!(webp.len() <= WHATSAPP_ANIMATED_BYTES, "{}", webp.len());
    assert_eq!(loops(webp), Some(0));
    let clip = open(webp);
    assert_eq!((clip.width, clip.height), (SIDE, SIDE));
    assert!(
        (clip.total_ms - length_ms).abs() <= 1.0,
        "{}",
        clip.total_ms
    );
    assert!(!clip.is_static());
    assert!(clip.frames.iter().any(|frame| !is_blank(frame)));
    assert_eq!(clip.frames[0][3], 0, "the corner is transparent");
    clip
}

#[test]
fn lottie_becomes_an_animated_sticker() {
    let files = Files::new();
    for (name, document, length) in [
        ("ball", ball(180), 3000.0),
        ("trim", trimmed(), 2000.0),
        ("nested", nested(), 2000.0),
    ] {
        let started = Instant::now();
        let webp = to_webp(&files.tgs(&document), Animated::Lottie).unwrap();
        let took = started.elapsed();
        let clip = check_whatsapp(&webp, length);
        println!(
            "{name}: {} bytes, {} frames, {} ms, {took:?}",
            webp.len(),
            clip.frames.len(),
            clip.total_ms
        );
    }
}

#[test]
fn drawings_have_the_right_colours_and_places() {
    let clip = lottie::render(ball(180).to_string().as_bytes(), 30.0).unwrap();
    assert_eq!(clip.frames.len(), 90);
    let pixel = |frame: usize, x: usize| &clip.frames[frame][(256 * SIDE + x) * 4..][..4];
    assert_eq!(pixel(0, 100), [255, 51, 26, 255]);
    assert_eq!(pixel(0, 412)[3], 0);
    assert_eq!(pixel(89, 100)[3], 0);
    assert_eq!(pixel(89, 405), [255, 51, 26, 255]);

    let clip = lottie::render(nested().to_string().as_bytes(), 30.0).unwrap();
    let pixel = |x: usize, y: usize| &clip.frames[0][(y * SIDE + x) * 4..][..4];
    // The gradient goes from yellow to purple, in both copies.
    for shift in [0, 200] {
        let (left, right) = (
            pixel(80 + shift, 150 + shift),
            pixel(220 + shift, 150 + shift),
        );
        assert!(left[1] > 170 && left[2] < 40, "{left:?}");
        assert!(right[1] < 40 && right[2] > 170, "{right:?}");
    }
}

/// Two groups on one level whose rotations, and two strokes whose trim
/// paths, have keyframes of their own.
#[test]
#[ignore = "rasterlottie 0.3.0 gives both the keyframes of one: patches/rasterlottie-0.3.0-sample-cache.patch"]
fn siblings_keep_their_own_keyframes() {
    // Each reaches its value at frame 1 and keeps it.
    let reaching = |value: u32| moving(json!([0]), json!([value]), 1);
    let turned = |x: i32, degrees: u32| {
        let mut bar = group(vec![
            json!({"ty": "rc", "p": fixed(json!([0, 0])), "s": fixed(json!([120, 20])),
                "r": fixed(json!(0))}),
            fill([1.0, 0.2, 0.1]),
        ]);
        (bar["it"][2]["p"], bar["it"][2]["r"]) = (fixed(json!([x, 0])), reaching(degrees));
        bar
    };
    let drawn = |y: i32, percent: u32| {
        let mut line = group(vec![
            json!({"ty": "sh", "ks": fixed(json!({
                "c": false, "v": [[-50, 0], [50, 0]], "i": [[0, 0], [0, 0]], "o": [[0, 0], [0, 0]]
            }))}),
            json!({"ty": "tm", "s": fixed(json!(0)), "e": reaching(percent),
                "o": fixed(json!(0)), "m": 1}),
            json!({"ty": "st", "c": fixed(json!([0, 0.4, 1, 1])), "o": fixed(json!(100)),
                "w": fixed(json!(20)), "lc": 1, "lj": 2}),
        ]);
        line["it"][3]["p"] = fixed(json!([0, y]));
        line
    };
    let centred = placed(fixed(json!([256, 256, 0])), fixed(json!(0)));
    let last = |groups: Vec<Value>| {
        let document = document(
            512,
            512,
            30,
            30,
            vec![shapes(1, 30, centred.clone(), groups)],
        );
        let mut clip = lottie::render(document.to_string().as_bytes(), 30.0).unwrap();
        clip.frames.pop().unwrap()
    };
    let alpha = |frame: &[u8], x: usize, y: usize| frame[(y * SIDE + x) * 4 + 3];

    // The left bar ends upright, the right one lying as it began.
    let frame = last(vec![turned(-110, 90), turned(110, 180)]);
    assert_eq!((alpha(&frame, 146, 206), alpha(&frame, 96, 256)), (255, 0));
    assert_eq!((alpha(&frame, 316, 256), alpha(&frame, 366, 206)), (255, 0));

    // The upper line is drawn whole, the lower one up to its middle.
    let frame = last(vec![drawn(-100, 100), drawn(100, 50)]);
    assert_eq!(
        (alpha(&frame, 216, 156), alpha(&frame, 296, 156)),
        (255, 255)
    );
    assert_eq!((alpha(&frame, 216, 356), alpha(&frame, 296, 356)), (255, 0));
}

#[test]
fn shapes_other_than_square_are_padded_and_late_starts_respected() {
    let mut document = ball(60);
    document["h"] = json!(256);
    document["layers"][0]["ks"]["p"] = moving(json!([100, 128, 0]), json!([412, 128, 0]), 60);
    // Starts at frame 30: the first half is never shown.
    document["ip"] = json!(30);
    let clip = lottie::render(document.to_string().as_bytes(), 30.0).unwrap();
    assert_eq!(clip.total_ms, 500.0);
    let first = &clip.frames[0];
    let alpha = |x: usize, y: usize| first[(y * SIDE + x) * 4 + 3];
    assert_eq!(
        (alpha(256, 256), alpha(100, 256), alpha(256, 100)),
        (255, 0, 0)
    );
}

#[test]
fn still_skips_an_empty_start() {
    let files = Files::new();
    let mut document = ball(180);
    document["layers"][0]["ip"] = json!(60);
    let webp = still(&files.tgs(&document), Animated::Lottie).unwrap();
    assert!(webp.len() <= WHATSAPP_STILL_BYTES);
    assert_eq!(loops(&webp), None);
    let clip = open(&webp);
    assert_eq!((clip.width, clip.height), (SIDE, SIDE));
    assert!(!is_blank(&clip.frames[0]));
}

#[test]
fn an_animation_that_does_not_move_becomes_a_small_still() {
    let files = Files::new();
    let mut document = ball(60);
    document["layers"][0]["ks"]["p"] = fixed(json!([256, 256, 0]));
    let webp = to_webp(&files.tgs(&document), Animated::Lottie).unwrap();
    assert!(webp.len() <= WHATSAPP_STILL_BYTES);
    assert_eq!(loops(&webp), None);
}

#[test]
fn hostile_animations_are_refused() {
    let files = Files::new();
    let refuse = |document: &Value| {
        let started = Instant::now();
        let error = to_webp(&files.tgs(document), Animated::Lottie).unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(10));
        format!("{error:#}")
    };
    let mut huge = ball(60);
    huge["w"] = json!(1_000_000);
    assert!(refuse(&huge).contains("absurd canvas"));

    let mut looped = nested();
    looped["assets"][0]["layers"] = looped["layers"].clone();
    assert!(refuse(&looped).contains("too deep"));

    // Each level uses the next one ten times.
    let mut bomb = nested();
    let mut assets = Vec::new();
    for level in 0..10 {
        let mut layer = bomb["layers"][0].clone();
        layer["refId"] = json!(format!("level{}", level + 1));
        assets.push(json!({"id": format!("level{level}"), "layers": vec![layer; 10]}));
    }
    bomb["layers"][0]["refId"] = json!("level0");
    bomb["assets"] = json!(assets);
    assert!(refuse(&bomb).contains("too many layers"));

    // The renderer calls an asset without a name "" and, of two with one
    // name, takes the first: a loop hides behind either.
    let unnamed = json!({
        "v": "5", "fr": 60, "ip": 0, "op": 60, "w": 512, "h": 512,
        "assets": [{"layers": [{"ty": 0, "refId": ""}]}],
        "layers": [{"ty": 0, "refId": ""}]
    });
    assert!(refuse(&unnamed).contains("too deep"));
    let mut twice = looped.clone();
    let assets = twice["assets"].as_array_mut().unwrap();
    assets.push(json!({"id": "inner", "layers": []}));
    assert!(refuse(&twice).contains("too deep"));

    // Layers that nothing uses are prepared like the others.
    let mut unused = ball(60);
    unused["assets"] = json!([{"id": "unused", "layers": vec![json!({"ty": 4}); 6000]}]);
    assert!(refuse(&unused).contains("too many layers"));

    let mut copies = ball(60);
    let items = copies["layers"][0]["shapes"].as_array_mut().unwrap();
    items.push(json!({"ty": "rp", "c": fixed(json!(1e9)), "o": fixed(json!(0))}));
    assert!(refuse(&copies).contains("too many times"));

    for far in [1e18, -1e18] {
        assert!(refuse(&repeated(fixed(json!(2)), fixed(json!(far)))).contains("too many times"));
    }
    // The easing takes the number far beyond both keyframes.
    let overshoot = |from: Value, to: Value| {
        json!({"a": 1, "k": [
            {"t": 0, "s": from, "o": {"x": [0], "y": [1e12]}, "i": {"x": [1], "y": [1]}},
            {"t": 60, "s": to}
        ]})
    };
    let grown = repeated(overshoot(json!([1]), json!([2])), fixed(json!(0)));
    assert!(refuse(&grown).contains("changing"));
    let moved = repeated(fixed(json!(2)), overshoot(json!([0]), json!([1])));
    assert!(refuse(&moved).contains("changing"));
    let star = |points: Value| {
        let mut document = ball(60);
        document["layers"][0]["shapes"][0]["it"][0] = json!({
            "ty": "sr", "sy": 2, "p": fixed(json!([0, 0])), "pt": points,
            "r": fixed(json!(0)), "or": fixed(json!(60)), "os": fixed(json!(0))
        });
        document
    };
    assert!(refuse(&star(overshoot(json!([5]), json!([6])))).contains("changing"));
    assert!(refuse(&star(fixed(json!(1e9)))).contains("too many times"));

    // Six repeaters of 64 copies, one inside the other.
    let mut nest = group(vec![ellipse(120), fill([1.0, 0.2, 0.1]), repeater(64, 0)]);
    for _ in 0..5 {
        nest = group(vec![nest, repeater(64, 0)]);
    }
    let mut nested_copies = ball(60);
    nested_copies["layers"][0]["shapes"] = json!([nest]);
    assert!(refuse(&nested_copies).contains("too many shapes"));

    // Three bytes that take a kilobyte each once parsed.
    let mut heavy = ball(60);
    heavy["layers"][0]["shapes"] = json!(vec![json!({}); 100_000]);
    assert!(refuse(&heavy).contains("too large"));

    let deep = format!(
        r#"{{"v":"5","fr":60,"ip":0,"op":60,"w":512,"h":512,"layers":[{{"ty":4,"shapes":[{}{}]}}]}}"#,
        r#"{"ty":"gr","it":["#.repeat(5000),
        "]}".repeat(5000)
    );
    assert!(to_webp(&files.put("deep.tgs", deep.as_bytes()), Animated::Lottie).is_err());

    let mut empty = ball(60);
    empty["op"] = json!(0);
    assert!(refuse(&empty).contains("empty"));

    let mut gzip = GzEncoder::new(Vec::new(), Compression::best());
    gzip.write_all(&vec![b' '; 20 << 20]).unwrap();
    let bomb = files.put("bomb.tgs", &gzip.finish().unwrap());
    let error = to_webp(&bomb, Animated::Lottie).unwrap_err();
    assert!(format!("{error:#}").contains("too large"));

    for noise in [&b""[..], b"{}", b"\x1f\x8bnot gzip", b"RIFF\x04\0\0\0WEBP"] {
        let file = files.put("noise", noise);
        assert!(to_webp(&file, Animated::Lottie).is_err());
        assert!(to_webp(&file, Animated::Webm).is_err());
        assert!(still(&file, Animated::Webm).is_err());
        assert!(webp_to_webm(&file).is_err());
    }
    let big = files.put("big", &vec![0; 9 << 20]);
    assert!(format!("{:#}", webp_to_webm(&big).unwrap_err()).contains("too large"));
}

#[test]
fn harmless_animations_are_not_taken_for_hostile() {
    // Three balls instead of one, the first where the single one is.
    let single = lottie::render(ball(60).to_string().as_bytes(), 30.0).unwrap();
    let clip = lottie::render(
        repeated(fixed(json!(3)), fixed(json!(0)))
            .to_string()
            .as_bytes(),
        30.0,
    )
    .unwrap();
    let seen = |clip: &Clip| {
        let pixels = clip.frames[0].as_chunks::<4>().0;
        pixels.iter().filter(|pixel| pixel[3] == 255).count()
    };
    assert_eq!(seen(&clip), seen(&single) * 3);
    let pixel = |x: usize| &clip.frames[0][(256 * SIDE + x) * 4..][..4];
    for x in [100, 230, 360] {
        assert_eq!(pixel(x), [255, 51, 26, 255]);
    }

    // Braces and quotes inside a name are text, not structure.
    let mut named = ball(60);
    named["layers"][0]["nm"] = json!(r#"{"[\"#.repeat(100_000));
    lottie::render(named.to_string().as_bytes(), 30.0).unwrap();
}

/// Moving noise, the hardest thing to compress.
fn noise(frames: usize, total_ms: f64) -> Clip {
    let mut state = 1u32;
    let mut random = move || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state.to_le_bytes()
    };
    Clip {
        width: SIDE,
        height: SIDE,
        frames: (0..frames)
            .map(|_| (0..SIDE * SIDE).flat_map(|_| random()).collect())
            .collect(),
        starts: (0..frames)
            .map(|i| i as f64 * total_ms / frames as f64)
            .collect(),
        total_ms,
    }
}

#[test]
fn even_noise_fits_in_the_limits() {
    let clip = noise(30, 1000.0);
    let webp = webp::animate(&clip).unwrap();
    assert!(webp.len() <= WHATSAPP_ANIMATED_BYTES);
    let back = open(&webp);
    assert!((back.total_ms - 1000.0).abs() <= 1.0);
    let webp = webp::still(&clip.frames[0]).unwrap();
    assert!(webp.len() <= WHATSAPP_STILL_BYTES);
}

/// An animated WebP made of a ball, to convert to video.
fn sample(files: &Files, end: u32) -> (PathBuf, Clip) {
    let clip = lottie::render(ball(end).to_string().as_bytes(), 30.0).unwrap();
    let webp = webp::animate(&clip).unwrap();
    (files.put("sample.webp", &webp), clip)
}

#[test]
fn webp_becomes_a_video_sticker_and_back() {
    let tools = vp9::tools();
    let files = Files::new();
    // Five seconds: Telegram's limit cuts it at three.
    let (path, original) = sample(&files, 300);
    let bytes = fs::read(&path).unwrap();
    for encoder in [Tool::Ffmpeg, Tool::GStreamer] {
        if !tools.encode.contains(&encoder) {
            skipped(&format!("{encoder:?} cannot encode VP9 here"));
            continue;
        }
        let started = Instant::now();
        let clip = webp::decode(&bytes, TELEGRAM_FPS as f64, TELEGRAM_MAX_DURATION_MS).unwrap();
        let webm = vp9::encode(&clip, &[encoder]).unwrap();
        println!(
            "{encoder:?}: {} bytes in {:?}",
            webm.len(),
            started.elapsed()
        );
        assert!(webm.len() <= TELEGRAM_BYTES);
        let video = webm::parse(&webm).unwrap();
        assert_eq!((video.width, video.height), (SIDE, SIDE));
        assert_eq!(video.packets.len(), 90);
        assert_eq!(video.total_ms, TELEGRAM_MAX_DURATION_MS);
        assert!(video.packets[0].key);
        assert!(video.packets.iter().all(|packet| packet.alpha.is_some()));

        for decoder in [Tool::Ffmpeg, Tool::GStreamer] {
            if !tools.decode.contains(&decoder) {
                skipped(&format!("{decoder:?} cannot decode VP9 here"));
                continue;
            }
            let back = vp9::decode(&webm, false, &[decoder]).unwrap();
            assert_eq!(back.frames.len(), 90, "{decoder:?}");
            assert_eq!(back.total_ms, 3000.0);
            for index in [0, 45, 89] {
                // The original has fewer frames per second, being longer.
                let same = original.index_at(index as f64 * 1000.0 / 30.0);
                let wrong = difference(&back.frames[index], &original.frames[same]);
                assert!(
                    wrong < 1.5,
                    "{encoder:?} {decoder:?} frame {index}: {wrong}"
                );
            }
            assert_eq!(back.frames[0][3], 0, "transparency is kept");
            check_whatsapp(&webp::animate(&back).unwrap(), 3000.0);
        }
    }
}

/// The file itself, transparency included, read by a decoder that knows
/// nothing of the code here.
#[test]
fn another_decoder_sees_the_transparency() {
    let files = Files::new();
    let works = |command: &mut Command| {
        command
            .output()
            .ok()
            .filter(|output| output.status.success())
            .map(|output| output.stdout)
    };
    let decoders = works(Command::new("ffmpeg").args(["-hide_banner", "-decoders"]));
    if vp9::tools().encode.is_empty()
        || !decoders.is_some_and(|text| String::from_utf8_lossy(&text).contains("libvpx-vp9"))
    {
        skipped("needs ffmpeg with libvpx");
        return;
    }
    let (path, original) = sample(&files, 60);
    let webm = files.put("out.webm", &webp_to_webm(&path).unwrap());
    let pixels = works(
        Command::new("ffmpeg")
            .args(["-v", "error", "-c:v", "libvpx-vp9", "-i"])
            .arg(&webm)
            .args(["-f", "rawvideo", "-pix_fmt", "rgba", "-"]),
    )
    .unwrap();
    let frames: Vec<&[u8]> = pixels.chunks(SIDE * SIDE * 4).collect();
    assert_eq!(frames.len(), 30);
    for index in [0, 15, 29] {
        let wrong = difference(frames[index], &original.frames[index]);
        assert!(wrong < 1.5, "frame {index}: {wrong}");
    }
}

/// A video from another program: not square, odd sides, no transparency.
#[test]
fn opaque_video_of_another_shape_is_padded() {
    let files = Files::new();
    let path = files.0.path().join("in.webm");
    let made = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=s=301x175:r=25:d=2",
        ])
        .args(["-c:v", "libvpx-vp9", "-pix_fmt", "yuv420p", "-b:v", "300k"])
        .args(["-deadline", "realtime", "-cpu-used", "8"])
        .arg(&path)
        .status();
    if !made.is_ok_and(|status| status.success()) {
        skipped("needs ffmpeg with libvpx");
        return;
    }
    let bytes = fs::read(&path).unwrap();
    let mut seen = Vec::new();
    for tool in &vp9::tools().decode {
        let clip = vp9::decode(&bytes, false, &[*tool]).unwrap();
        assert_eq!((clip.width, clip.height), (SIDE, SIDE));
        assert_eq!((clip.frames.len(), clip.total_ms), (50, 2000.0));
        let alpha = |x: usize, y: usize| clip.frames[0][(y * SIDE + x) * 4 + 3];
        assert_eq!(
            (alpha(256, 50), alpha(256, 256), alpha(2, 256)),
            (0, 255, 255)
        );
        seen.push(clip.frames[25].clone());
    }
    for pair in seen.windows(2) {
        assert!(difference(&pair[0], &pair[1]) < 1.0, "both programs agree");
    }
    check_whatsapp(&to_webp(&path, Animated::Webm).unwrap(), 2000.0);
    let webp = still(&path, Animated::Webm).unwrap();
    assert!(webp.len() <= WHATSAPP_STILL_BYTES);
}

/// Only the first picture of a video is measured here before a program is
/// given the file, and the others can be of any size.
#[test]
fn pictures_of_another_size_are_not_decoded() {
    let files = Files::new();
    let encoded = |name: &str, size: &str| {
        let path = files.0.path().join(name);
        let made = Command::new("ffmpeg")
            .args(["-v", "error", "-f", "lavfi", "-i"])
            .arg(format!("color=c=red:s={size}:r=25:d=0.04"))
            .args(["-c:v", "libvpx-vp9", "-pix_fmt", "yuv420p"])
            .args(["-deadline", "realtime", "-cpu-used", "8"])
            .arg(&path)
            .status();
        made.is_ok_and(|status| status.success())
            .then(|| webm::parse(&fs::read(&path).unwrap()).unwrap())
    };
    let (Some(mut video), Some(large)) = (
        encoded("small.webm", "64x64"),
        encoded("large.webm", "2304x2304"),
    ) else {
        skipped("needs ffmpeg with libvpx");
        return;
    };
    video.packets.truncate(1);
    video.packets.extend(large.packets.into_iter().take(1));
    video.packets[1].start_ms = 40.0;
    video.total_ms = 80.0;
    let bytes = webm::write(&video);
    for tool in &vp9::tools().decode {
        // Refusing the file and showing its first picture alone both do.
        if let Ok(clip) = vp9::decode(&bytes, false, &[*tool]) {
            assert_eq!(clip.frames.len(), 1, "{tool:?}");
        }
    }
}

#[test]
fn tall_webp_keeps_its_shape() {
    if !capabilities().webp_to_webm {
        skipped("nothing encodes VP9 here");
        return;
    }
    let mut clip = noise(4, 400.0);
    // 200x300 is 341x512 once scaled, 344 wide with padding.
    (clip.width, clip.height) = (341, 512);
    for frame in &mut clip.frames {
        *frame = [90, 160, 30, 255].repeat(341 * 512);
    }
    let webm = vp9::encode(&clip, &vp9::tools().encode).unwrap();
    let video = webm::parse(&webm).unwrap();
    assert_eq!((video.width, video.height), (344, 512));
    assert_eq!(video.packets.len(), 12);
}

#[test]
fn webm_files_read_back_as_written() {
    let packet = |index: usize, alpha: bool| Packet {
        start_ms: index as f64 * 40.0,
        key: index == 0,
        color: vec![index as u8; 100 + index * 100],
        alpha: alpha.then(|| vec![7; 5]),
    };
    for alpha in [false, true] {
        let video = Video {
            width: 512,
            height: 300,
            packets: (0..5).map(|index| packet(index, alpha)).collect(),
            total_ms: 200.0,
        };
        let bytes = webm::write(&video);
        assert_eq!(webm::parse(&bytes).unwrap(), video);
        // Damage must never panic.
        for cut in 0..bytes.len() {
            let _ = webm::parse(&bytes[..cut]);
        }
        for at in 0..bytes.len() {
            let mut damaged = bytes.clone();
            damaged[at] ^= 0xFF;
            let _ = webm::parse(&damaged);
        }
    }
}

#[test]
fn programs_are_stopped_in_time() {
    let run = |program: &str, arguments: &[&str], most, limit| {
        let started = Instant::now();
        let result = process::run(Command::new(program).args(arguments), &[], most, limit);
        (
            result.map_err(|error| format!("{error:#}")),
            started.elapsed(),
        )
    };
    let (result, took) = run("sleep", &["30"], 10, Duration::from_millis(100));
    assert!(result.unwrap_err().contains("too long"));
    assert!(took < Duration::from_secs(5));
    let (result, took) = run("yes", &[], 1000, Duration::from_secs(20));
    assert!(result.unwrap_err().contains("too much"));
    assert!(took < Duration::from_secs(5));
    let (result, _) = run("false", &[], 10, Duration::from_secs(5));
    assert!(result.unwrap_err().contains("failed"));
    let (result, _) = run("no-such-program", &[], 10, Duration::from_secs(5));
    assert!(result.unwrap_err().contains("starting"));
}

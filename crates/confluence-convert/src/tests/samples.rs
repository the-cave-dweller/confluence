//! Animations written here, for the unit tests and for those of `tests/`.

use std::io::Write;

use flate2::Compression;
use flate2::write::GzEncoder;
use serde_json::{Value, json};

/// A document as a `.tgs` file.
pub fn packed(document: &Value) -> Vec<u8> {
    let mut gzip = GzEncoder::new(Vec::new(), Compression::best());
    gzip.write_all(document.to_string().as_bytes()).unwrap();
    gzip.finish().unwrap()
}

pub fn fixed(value: Value) -> Value {
    json!({"a": 0, "k": value})
}

/// A property that goes from one value to another over the animation.
pub fn moving(from: Value, to: Value, end: u32) -> Value {
    let ease = json!({"x": [0.5], "y": [0.5]});
    json!({"a": 1, "k": [
        {"t": 0, "s": from, "i": ease, "o": ease},
        {"t": end, "s": to}
    ]})
}

pub fn placed(position: Value, rotation: Value) -> Value {
    json!({
        "o": fixed(json!(100)), "r": rotation, "p": position,
        "a": fixed(json!([0, 0, 0])), "s": fixed(json!([100, 100, 100]))
    })
}

pub fn group(mut items: Vec<Value>) -> Value {
    items.push(json!({
        "ty": "tr", "p": fixed(json!([0, 0])), "a": fixed(json!([0, 0])),
        "s": fixed(json!([100, 100])), "r": fixed(json!(0)), "o": fixed(json!(100)),
        "sk": fixed(json!(0)), "sa": fixed(json!(0))
    }));
    json!({"ty": "gr", "it": items})
}

pub fn shapes(index: u32, end: u32, transform: Value, shapes: Vec<Value>) -> Value {
    json!({
        "ty": 4, "ind": index, "ip": 0, "op": end, "st": 0, "sr": 1,
        "ks": transform, "shapes": shapes
    })
}

pub fn document(width: u32, height: u32, fps: u32, end: u32, layers: Vec<Value>) -> Value {
    json!({
        "v": "5.5.2", "tgs": 1, "fr": fps, "ip": 0, "op": end,
        "w": width, "h": height, "ddd": 0, "assets": [], "layers": layers
    })
}

pub fn ellipse(size: u32) -> Value {
    json!({"ty": "el", "p": fixed(json!([0, 0])), "s": fixed(json!([size, size]))})
}

pub fn fill(color: [f32; 3]) -> Value {
    let [r, g, b] = color;
    json!({"ty": "fl", "c": fixed(json!([r, g, b, 1])), "o": fixed(json!(100)), "r": 1})
}

/// A ball crossing the canvas: fill and moving transform.
pub fn ball(end: u32) -> Value {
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
pub fn trimmed() -> Value {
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
pub fn nested() -> Value {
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

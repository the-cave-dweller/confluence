//! Converts one file from the command line, to look at the results by hand:
//!
//!     cargo run --release -p confluence-convert --example convert -- \
//!         webp|still|webm INPUT OUTPUT

use std::path::Path;
use std::time::Instant;

use anyhow::{Context, Result, bail};
use confluence_convert::{Animated, capabilities, still, to_webp, webp_to_webm};

fn main() -> Result<()> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [mode, input, output] = arguments.as_slice() else {
        println!("{:?}", capabilities());
        bail!("usage: convert webp|still|webm INPUT OUTPUT");
    };
    let input = Path::new(input);
    let kind = match input.extension().and_then(|extension| extension.to_str()) {
        Some("webm") => Animated::Webm,
        _ => Animated::Lottie,
    };
    let started = Instant::now();
    let bytes = match mode.as_str() {
        "webp" => to_webp(input, kind)?,
        "still" => still(input, kind)?,
        "webm" => webp_to_webm(input)?,
        _ => bail!("unknown conversion {mode}"),
    };
    println!("{} bytes in {:?}", bytes.len(), started.elapsed());
    std::fs::write(output, bytes).context("writing the result")
}

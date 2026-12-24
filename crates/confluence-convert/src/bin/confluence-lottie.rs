//! Draws one Lottie animation (`.tgs`) to a WebP file and exits:
//!
//!     confluence-lottie animated|still INPUT OUTPUT
//!
//! It ends with status 1 when it refuses the animation, 2 when the command
//! line is wrong and 3 when it cannot read INPUT or write OUTPUT.
//!
//! The library of this crate starts it to be able to stop a drawing that
//! takes too long, see its module `helper`.

use std::process::ExitCode;

use confluence_convert::helper::{self, Picture};

fn main() -> ExitCode {
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    let (picture, input, output) = match arguments.as_slice() {
        [word, input, output] => (word.to_str().and_then(Picture::named), input, output),
        _ => return usage(),
    };
    let Some(picture) = picture else {
        return usage();
    };
    match helper::serve(picture, input.as_ref(), output.as_ref()) {
        Ok(()) => ExitCode::SUCCESS,
        Err((status, error)) => {
            eprintln!("{error:#}");
            ExitCode::from(status)
        }
    }
}

fn usage() -> ExitCode {
    eprintln!("usage: {} animated|still INPUT OUTPUT", helper::NAME);
    ExitCode::from(helper::USAGE)
}

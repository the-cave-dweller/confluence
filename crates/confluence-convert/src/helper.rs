//! Lottie drawing in a process of its own, the program `confluence-lottie`.
//!
//! One frame of a strange file can take very long, and nothing stops a
//! thread in the middle of it. A process can be killed, and what it took or
//! broke goes with it. The program is optional: without it the animation is
//! drawn here, where the time is only looked at between frames.

use std::env;
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf, absolute};
use std::process::Command;
use std::time::Duration;

use anyhow::{Context, Error, Result};

use crate::process;
use crate::vp9::private_dir;
use crate::{Animated, CONVERSION_TIMEOUT};

/// The file name of the program.
pub const NAME: &str = "confluence-lottie";

/// The environment variable that names a program to use before the one that
/// is installed.
pub const VARIABLE: &str = "CONFLUENCE_LOTTIE_HELPER";

/// The program's exit status when it refuses the animation.
pub const REFUSED: u8 = 1;
/// Its exit status when it does not understand its command line.
pub const USAGE: u8 = 2;
/// Its exit status when it cannot read its input or write its output.
pub const NO_FILES: u8 = 3;

/// What ends a program from outside: SIGHUP, SIGINT and SIGTERM, with the
/// same numbers on every Linux.
const STOPPED: [i32; 3] = [1, 2, 15];

/// What to make of an animation. Either way it is a WebP file.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Picture {
    /// See [`crate::to_webp`].
    Animated,
    /// See [`crate::still`].
    Still,
}

impl Picture {
    /// How the command line of the program calls it.
    fn word(self) -> &'static str {
        match self {
            Self::Animated => "animated",
            Self::Still => "still",
        }
    }

    /// The one with this name on the command line.
    pub fn named(word: &str) -> Option<Self> {
        [Self::Animated, Self::Still]
            .into_iter()
            .find(|picture| picture.word() == word)
    }
}

/// Where the program is: what [`VARIABLE`] names, else next to the program
/// that is running, else in `PATH`.
pub fn find() -> Option<PathBuf> {
    if let Some(named) = env::var_os(VARIABLE).filter(|named| !named.is_empty()) {
        match absolute(&named).ok().filter(|path| is_program(path)) {
            Some(path) => return Some(path),
            None => log::warn!("[convert] {VARIABLE} names no program: {}", named.display()),
        }
    }
    let beside = env::current_exe()
        .ok()
        .and_then(|running| Some(running.parent()?.to_path_buf()));
    let path = env::var_os("PATH").unwrap_or_default();
    beside
        .into_iter()
        .chain(env::split_paths(&path))
        .filter(|directory| directory.is_absolute())
        .map(|directory| directory.join(NAME))
        .find(|path| is_program(path))
}

fn is_program(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|file| file.is_file() && file.permissions().mode() & 0o111 != 0)
}

/// Draws an animation with the program, if there is one that starts.
pub(crate) fn draw(bytes: &[u8], picture: Picture) -> Option<Result<Vec<u8>>> {
    // The unit tests are about drawing here, whatever is installed.
    if cfg!(test) {
        return None;
    }
    let result = run(&find()?, picture, bytes, CONVERSION_TIMEOUT);
    match result {
        // Taking too long is about the animation, and so is dying of it:
        // drawing it here would go no better.
        Err(error) if !is_about_the_animation(&error) => {
            log::warn!("[convert] drawing without {NAME}: {error:#}");
            None
        }
        result => Some(result),
    }
}

/// Whether an error of [`run`] says anything about the animation. Callers
/// may give up a sticker for good after such an error, so it must not come
/// from anything else.
fn is_about_the_animation(error: &Error) -> bool {
    // The program was not started or left nothing.
    if error.is::<io::Error>() {
        return false;
    }
    let Some(failed) = error.downcast_ref::<process::Failed>() else {
        return true;
    };
    match (failed.status.code(), failed.status.signal()) {
        // A full disk, or a program of another version.
        (Some(code), _) => ![USAGE, NO_FILES].map(i32::from).contains(&code),
        // The service manager sends SIGTERM to every process of a service
        // that it stops, this one included.
        (None, Some(signal)) => !STOPPED.contains(&signal),
        (None, None) => true,
    }
}

/// Has `program` draw an animation, and kills it when it takes longer than
/// `limit`.
pub fn run(program: &Path, picture: Picture, bytes: &[u8], limit: Duration) -> Result<Vec<u8>> {
    let directory = private_dir()?;
    let (input, output) = (directory.path().join("in"), directory.path().join("out"));
    fs::write(&input, bytes).context("no room for the animation")?;
    let mut command = Command::new(program);
    command.arg(picture.word()).arg(&input).arg(&output);
    process::run(&mut command, &[], 4096, limit)?;
    crate::read(&output)
}

/// What the program does: draws `input` and writes the picture to `output`.
/// An error comes with the exit status that tells its kind.
pub fn serve(picture: Picture, input: &Path, output: &Path) -> Result<(), (u8, Error)> {
    let bytes = crate::read(input).map_err(|error| (NO_FILES, error))?;
    let webp = match picture {
        Picture::Animated => crate::animated_here(&bytes, Animated::Lottie),
        Picture::Still => crate::still_here(&bytes, Animated::Lottie),
    }
    .map_err(|error| (REFUSED, error))?;
    fs::write(output, webp)
        .with_context(|| format!("writing {}", output.display()))
        .map_err(|error| (NO_FILES, error))
}

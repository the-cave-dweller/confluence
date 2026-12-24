//! Lottie drawing with `confluence-lottie`, which cargo builds for tests of
//! this kind only. The conversions run in processes of their own, each with
//! the environment it is about.

#[path = "../src/tests/samples.rs"]
mod samples;

use std::env;
use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use confluence_convert::helper::{self, Picture};
use confluence_convert::{Animated, still, to_webp};
use serde_json::{Value, json};
use tempfile::TempDir;

use samples::*;

const PROGRAM: &str = env!("CARGO_BIN_EXE_confluence-lottie");

/// The directory with the sticker to convert, for the process that does it.
const WORK: &str = "CONFLUENCE_TEST_WORK";
const PICTURE: &str = "CONFLUENCE_TEST_PICTURE";
/// Another limit for the program, in milliseconds.
const LIMIT: &str = "CONFLUENCE_TEST_LIMIT";

/// Not a test: what [`Bench::convert`] starts.
#[test]
fn conversion_for_another_test() {
    let Some(work) = env::var_os(WORK).map(PathBuf::from) else {
        return;
    };
    let sticker = work.join("sticker.tgs");
    let picture = Picture::named(&env::var(PICTURE).unwrap()).unwrap();
    let result = match (env::var(LIMIT), picture) {
        (Ok(limit), _) => helper::run(
            &helper::find().unwrap(),
            picture,
            &fs::read(sticker).unwrap(),
            Duration::from_millis(limit.parse().unwrap()),
        ),
        (Err(_), Picture::Animated) => to_webp(&sticker, Animated::Lottie),
        (Err(_), Picture::Still) => still(&sticker, Animated::Lottie),
    };
    match result {
        Ok(webp) => fs::write(work.join("webp"), webp).unwrap(),
        Err(error) => fs::write(work.join("error"), format!("{error:#}")).unwrap(),
    }
}

/// A place for the files of a test. The tests take turns: a program cannot
/// be started while another process holds it open for writing, which is so
/// for a moment when one test writes a program and another starts one.
struct Bench {
    files: TempDir,
    _turn: MutexGuard<'static, ()>,
}

impl Bench {
    fn new() -> Self {
        static TURN: Mutex<()> = Mutex::new(());
        let turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
        let files = tempfile::tempdir().unwrap();
        fs::create_dir(files.path().join("run")).unwrap();
        Self { files, _turn: turn }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.files.path().join(name)
    }

    /// An executable script.
    fn script(&self, name: &str, text: &str) -> PathBuf {
        let path = self.path(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    /// The drawing program under another name, which leaves its process
    /// number next to it.
    fn stand_in(&self, name: &str) -> PathBuf {
        self.script(
            name,
            &format!("#!/bin/sh\necho $$ > \"$0.pid\"\nexec '{PROGRAM}' \"$@\"\n"),
        )
    }

    /// The process number of a stand-in that ran since it was last asked.
    fn ran(&self, name: &str) -> Option<u32> {
        let path = self.path(&format!("{name}.pid"));
        let number = fs::read_to_string(&path).ok()?;
        fs::remove_file(path).unwrap();
        Some(number.trim().parse().unwrap())
    }

    fn convert(
        &self,
        document: &Value,
        picture: &str,
        variables: &[(&str, &OsStr)],
    ) -> Result<Vec<u8>, String> {
        self.convert_with(&env::current_exe().unwrap(), document, picture, variables)
    }

    /// Converts in a process of `tests`, a copy of this program. It finds no
    /// drawing program but those the variables lead to.
    fn convert_with(
        &self,
        tests: &Path,
        document: &Value,
        picture: &str,
        variables: &[(&str, &OsStr)],
    ) -> Result<Vec<u8>, String> {
        let (webp, error) = (self.path("webp"), self.path("error"));
        for old in [&webp, &error] {
            let _ = fs::remove_file(old);
        }
        fs::write(self.path("sticker.tgs"), packed(document)).unwrap();
        let output = Command::new(tests)
            .args(["--exact", "conversion_for_another_test"])
            .env_remove(helper::VARIABLE)
            .env_remove(LIMIT)
            .env("PATH", "/nonexistent")
            .env("XDG_RUNTIME_DIR", self.path("run"))
            .env(WORK, self.files.path())
            .env(PICTURE, picture)
            .envs(variables.iter().copied())
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let left = fs::read_dir(self.path("run")).unwrap().count();
        assert_eq!(left, 0, "files were left behind");
        fs::read(webp).map_err(|_| fs::read_to_string(error).unwrap())
    }
}

/// Five thousand discs larger than the canvas, one over the other: the
/// first frame alone takes some ten seconds on a fast computer.
fn slow() -> Value {
    let mut veil = fill([1.0, 0.2, 0.1]);
    veil["o"] = fixed(json!(50));
    let discs = vec![group(vec![ellipse(700), veil]); 50];
    let centred = placed(fixed(json!([256, 256, 0])), fixed(json!(0)));
    let layer = json!({"ty": 0, "refId": "inner", "ip": 0, "op": 60, "st": 0, "sr": 1,
        "w": 512, "h": 512, "ks": placed(fixed(json!([0, 0, 0])), fixed(json!(0)))});
    let mut all = document(512, 512, 60, 60, vec![layer; 100]);
    all["assets"] = json!([{"id": "inner", "layers": [shapes(1, 60, centred, discs)]}]);
    all
}

#[test]
fn it_draws_the_same_as_the_library() {
    let bench = Bench::new();
    let named = bench.stand_in("named");
    let with = [(helper::VARIABLE, named.as_os_str())];
    let mut late = ball(180);
    late["layers"][0]["ip"] = json!(60);
    for (name, document) in [
        ("ball", ball(180)),
        ("trim", trimmed()),
        ("nested", nested()),
        ("late", late),
    ] {
        for picture in ["animated", "still"] {
            let here = bench.convert(&document, picture, &[]).unwrap();
            assert_eq!(bench.ran("named"), None);
            let there = bench.convert(&document, picture, &with).unwrap();
            assert!(bench.ran("named").is_some(), "{name}: it was not used");
            assert!(here.starts_with(b"RIFF"));
            assert!(here == there, "{name}, {picture}: another picture");
        }
    }
}

#[test]
fn it_is_stopped_in_the_middle_of_a_frame() {
    let bench = Bench::new();
    let named = bench.stand_in("named");
    let limited = [
        (helper::VARIABLE, named.as_os_str()),
        (LIMIT, OsStr::new("500")),
    ];
    let started = Instant::now();
    let drawn = bench.convert(&slow(), "still", &limited);
    let took = started.elapsed();
    println!("stopped after {took:?}");
    let error = drawn.map(|webp| webp.len()).unwrap_err();
    assert!(error.contains("took too long"), "{error}");
    assert!(took >= Duration::from_millis(500), "{took:?}");
    assert!(took < Duration::from_secs(5), "{took:?}");
    let number = bench.ran("named").expect("it was not used");
    let process = PathBuf::from(format!("/proc/{number}"));
    assert!(!process.exists(), "it is still there");
}

#[test]
fn it_is_found_where_it_may_be() {
    let bench = Bench::new();
    let places = [
        "named",
        "beside/confluence-lottie",
        "path/confluence-lottie",
    ];
    for place in places {
        bench.stand_in(place);
    }
    // Neither a file that is no program nor a directory is taken for it.
    fs::create_dir(bench.path("text")).unwrap();
    fs::write(bench.path("text/confluence-lottie"), "").unwrap();
    fs::create_dir_all(bench.path("folder/confluence-lottie")).unwrap();
    let path = env::join_paths(["text", "folder", "path"].map(|name| bench.path(name))).unwrap();
    let here = env::current_exe().unwrap();
    let beside = bench.path("beside/tests");
    fs::copy(&here, &beside).unwrap();

    let (named, missing) = (bench.path("named"), bench.path("missing"));
    for (tests, variable, expected) in [
        (&beside, Some(named.as_os_str()), places[0]),
        (&beside, Some(missing.as_os_str()), places[1]),
        (&beside, None, places[1]),
        (&here, Some(OsStr::new("")), places[2]),
        (&here, None, places[2]),
    ] {
        let mut variables = vec![("PATH", path.as_os_str())];
        variables.extend(variable.map(|value| (helper::VARIABLE, value)));
        bench
            .convert_with(tests, &ball(60), "still", &variables)
            .unwrap();
        for place in places {
            assert_eq!(
                bench.ran(place).is_some(),
                place == expected,
                "{place}, expected {expected}"
            );
        }
    }
}

#[test]
fn one_that_does_not_work_is_done_without() {
    let bench = Bench::new();
    let here = bench.convert(&ball(60), "animated", &[]).unwrap();
    for program in [
        bench.script("broken", "#!/nonexistent/interpreter\n"),
        bench.script("idle", "#!/bin/sh\n"),
        bench.script("other", "#!/bin/sh\nexit 2\n"),
        // As when the service it belongs to is stopped.
        bench.script("hung-up", "#!/bin/sh\nkill -HUP $$\n"),
        bench.script("interrupted", "#!/bin/sh\nkill -INT $$\n"),
        bench.script("stopped", "#!/bin/sh\nkill -TERM $$\n"),
    ] {
        let with = [(helper::VARIABLE, program.as_os_str())];
        let drawn = bench.convert(&ball(60), "animated", &with);
        assert!(
            drawn.as_ref() == Ok(&here),
            "{program:?}: {:?}",
            drawn.err()
        );
    }
}

/// The program itself, where there is no room for the picture.
#[test]
fn what_it_cannot_write_is_drawn_without() {
    let bench = Bench::new();
    let here = bench.convert(&ball(60), "animated", &[]).unwrap();
    // Files of one block at most, and an error instead of a signal beyond.
    let cramped = bench.script(
        "cramped",
        &format!(
            "#!/bin/sh\necho $$ > \"$0.pid\"\ntrap '' XFSZ\nulimit -f 1\n\
             '{PROGRAM}' \"$@\"\nstatus=$?\necho $status > \"$0.status\"\nexit $status\n"
        ),
    );
    let with = [(helper::VARIABLE, cramped.as_os_str())];
    let drawn = bench.convert(&ball(60), "animated", &with);
    assert!(bench.ran("cramped").is_some());
    let status = fs::read_to_string(bench.path("cramped.status")).unwrap();
    assert_eq!(status.trim(), helper::NO_FILES.to_string());
    assert!(drawn.as_ref() == Ok(&here), "{:?}", drawn.err());
}

#[test]
fn what_it_refuses_or_dies_of_is_an_error() {
    let bench = Bench::new();
    let named = bench.stand_in("named");
    let with = [(helper::VARIABLE, named.as_os_str())];
    let mut huge = ball(60);
    huge["w"] = json!(1_000_000);
    let error = bench.convert(&huge, "animated", &with).unwrap_err();
    assert!(bench.ran("named").is_some());
    assert!(error.contains("absurd canvas"), "{error}");

    // What killed the program would kill whoever drew it next.
    let dying = bench.script("dying", "#!/bin/sh\nkill -9 $$\n");
    let with = [(helper::VARIABLE, dying.as_os_str())];
    let error = bench.convert(&ball(60), "animated", &with).unwrap_err();
    assert!(error.contains("signal: 9"), "{error}");
}

#[test]
fn its_command_line() {
    let bench = Bench::new();
    let (input, output) = (bench.path("in.json"), bench.path("out.webp"));
    fs::write(&input, ball(60).to_string()).unwrap();
    let run = |arguments: &[&OsStr]| {
        let result = Command::new(PROGRAM).args(arguments).output().unwrap();
        let text = String::from_utf8(result.stderr).unwrap();
        (result.status.code(), text)
    };
    let good: [&OsStr; 3] = ["still".as_ref(), input.as_ref(), output.as_ref()];
    let unknown: [&OsStr; 3] = ["moving".as_ref(), input.as_ref(), output.as_ref()];
    for wrong in [&[][..], &good[..2], &unknown] {
        let (code, text) = run(wrong);
        assert_eq!(code, Some(helper::USAGE.into()));
        assert!(text.starts_with("usage: confluence-lottie "), "{text}");
    }
    assert_eq!(run(&good), (Some(0), String::new()));
    assert!(fs::read(&output).unwrap().starts_with(b"RIFF"));

    fs::remove_file(&output).unwrap();
    fs::write(&input, "{}").unwrap();
    let (code, text) = run(&good);
    assert_eq!(code, Some(helper::REFUSED.into()));
    assert!(text.contains("not a Lottie document"), "{text}");
    assert!(!output.exists());

    fs::write(&input, ball(60).to_string()).unwrap();
    let missing = bench.path("missing/file");
    let nowhere: [&OsStr; 3] = ["still".as_ref(), input.as_ref(), missing.as_ref()];
    let nothing: [&OsStr; 3] = ["still".as_ref(), missing.as_ref(), output.as_ref()];
    for (arguments, trouble) in [(nowhere, "writing "), (nothing, "reading ")] {
        let (code, text) = run(&arguments);
        assert_eq!(code, Some(helper::NO_FILES.into()));
        assert!(text.starts_with(trouble), "{text}");
    }
}

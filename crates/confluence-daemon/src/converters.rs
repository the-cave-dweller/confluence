//! The programs that convert files, when the service stops before they are
//! done. Nobody would end them any more, nor delete what they work on, which
//! is usually in memory.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How the folders begin that `confluence_convert` makes, one for each file.
const FOLDER: &str = "confluence-convert-";
/// How long whoever waits for a converter has to delete its folder.
const PATIENCE: Duration = Duration::from_secs(1);

/// Ends the converters that a process has started, and deletes their folders.
/// What else it started goes on, as an interface opened from a notification.
pub fn end(parent: u32) {
    let deadline = Instant::now() + PATIENCE;
    let mut folders = BTreeSet::new();
    loop {
        // Looked for again each time: one that ends may be followed by another.
        let running = running(parent);
        for (pid, folder) in &running {
            log::info!("[main] ending a conversion that was not done");
            // SAFETY: sends a signal, and touches no memory.
            unsafe { libc::kill(*pid, libc::SIGKILL) };
            folders.insert(folder.clone());
        }
        folders.retain(|folder| folder.exists());
        if (running.is_empty() && folders.is_empty()) || Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    for folder in folders {
        if let Err(e) = std::fs::remove_dir_all(&folder) {
            log::warn!("[main] deleting {}: {e}", folder.display());
        }
    }
}

/// The converters among the programs that a process has started, each with its
/// folder.
fn running(parent: u32) -> Vec<(libc::pid_t, PathBuf)> {
    let Ok(processes) = std::fs::read_dir("/proc") else { return Vec::new() };
    let pids = processes.flatten().filter_map(|entry| entry.file_name().to_str()?.parse().ok());
    pids.filter(|pid| parent_of(*pid) == Some(parent)).filter_map(|pid| Some((pid, folder_of(pid)?))).collect()
}

fn parent_of(pid: libc::pid_t) -> Option<u32> {
    let about = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // Its name is in brackets, and may hold some itself.
    about.rsplit_once(')')?.1.split_whitespace().nth(1)?.parse().ok()
}

/// Where a converter works: it was started there, or was given files there.
fn folder_of(pid: libc::pid_t) -> Option<PathBuf> {
    let here = std::fs::read_link(format!("/proc/{pid}/cwd")).ok().filter(|dir| is_folder(dir));
    here.or_else(|| {
        let line = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
        let mut given = line.split(|byte| *byte == 0).filter_map(|word| Path::new(OsStr::from_bytes(word)).parent());
        given.find(|dir| dir.is_absolute() && is_folder(dir)).map(Path::to_path_buf)
    })
}

fn is_folder(dir: &Path) -> bool {
    dir.file_name().is_some_and(|name| name.as_bytes().starts_with(FOLDER.as_bytes()))
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader};
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command, Stdio};

    use super::*;
    use crate::stickers::tests::folder;

    /// A program and all that it starts, which end with this.
    struct Group(Child);

    impl Drop for Group {
        fn drop(&mut self) {
            // SAFETY: sends a signal to the group that the program was put in.
            unsafe { libc::kill(-(self.0.id() as libc::pid_t), libc::SIGKILL) };
            let _ = self.0.wait();
        }
    }

    #[test]
    fn only_converters_end_with_the_service() {
        let dir = folder("converters");
        let [works, given, other] = ["confluence-convert-a", "confluence-convert-b", "other"].map(|name| dir.join(name));
        for dir in [&works, &given, &other] {
            std::fs::create_dir(dir).unwrap();
            std::fs::write(dir.join("in"), "x").unwrap();
        }
        // In the place of the service, so that what other tests convert at the
        // same time goes on. One program has to do with no converter, one
        // works in its folder, and one was given a file of its folder.
        let script = r#"
            (cd "$2" && exec sleep 60) &
            echo $!
            (cd "$0" && exec sleep 60) &
            tail -f "$1/in" >/dev/null &
            wait
        "#;
        let service = Command::new("sh")
            .args(["-c", script])
            .args([&works, &given, &other])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .process_group(0)
            .spawn();
        let mut service = Group(service.unwrap());
        let id = service.0.id();
        let mut line = String::new();
        BufReader::new(service.0.stdout.take().unwrap()).read_line(&mut line).unwrap();
        let its_folder = || std::fs::read_link(format!("/proc/{}/cwd", line.trim())).ok();
        let started = Instant::now();
        while running(id).len() < 2 || its_folder() != other.canonicalize().ok() {
            assert!(started.elapsed() < Duration::from_secs(10), "{:?}", running(id));
            std::thread::sleep(Duration::from_millis(5));
        }

        end(id);
        assert_eq!(running(id), []);
        assert!(!works.exists() && !given.exists() && other.join("in").exists());
        assert!(its_folder().is_some(), "the other program goes on");
        // Nothing to end, and so nothing to wait for.
        let started = Instant::now();
        end(id);
        assert!(started.elapsed() < PATIENCE);
    }
}

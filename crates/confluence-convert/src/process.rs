//! Runs a helper program with pipes, a time limit and a bound on its output.

use std::fmt;
use std::io::{ErrorKind, Read, Write};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};

/// Kills and reaps the program on every way out.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The error of a program that ran and ended without success by itself, or
/// was ended by somebody else.
#[derive(Debug)]
pub struct Failed {
    name: String,
    pub status: ExitStatus,
    complaints: String,
}

impl fmt::Display for Failed {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let Self {
            name,
            status,
            complaints,
        } = self;
        write!(f, "{name} failed ({status}): {complaints}")
    }
}

impl std::error::Error for Failed {}

/// Feeds `input` to the program and returns what it prints, up to
/// `max_output` bytes; more than that is an error.
pub fn run(
    command: &mut Command,
    input: &[u8],
    max_output: usize,
    timeout: Duration,
) -> Result<Vec<u8>> {
    let name = command.get_program().to_string_lossy().into_owned();
    command
        .env("LC_ALL", "C")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let deadline = Instant::now() + timeout;
    let child = command
        .spawn()
        .with_context(|| format!("starting {name}"))?;
    let mut running = Running(child);
    let child = &mut running.0;
    let mut stdin = child.stdin.take().context("no stdin")?;
    let stdout = child.stdout.take().context("no stdout")?;
    let mut stderr = child.stderr.take().context("no stderr")?;

    thread::scope(|scope| {
        // A program that ends early closes the pipe; its status tells why.
        scope.spawn(move || {
            let _ = stdin.write_all(input);
        });
        let printed = scope.spawn(move || {
            let mut bytes = Vec::new();
            // Dropping the pipe when full makes the program stop.
            stdout
                .take(max_output as u64 + 1)
                .read_to_end(&mut bytes)
                .map(|_| bytes)
        });
        let complaints = scope.spawn(move || {
            let mut kept = Vec::new();
            let mut buffer = [0; 1024];
            loop {
                match stderr.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(n) if kept.len() < 4096 => kept.extend_from_slice(&buffer[..n]),
                    Ok(_) => {}
                    Err(error) if error.kind() == ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
            String::from_utf8_lossy(&kept).trim().to_owned()
        });

        let status = loop {
            if let Some(status) = child.try_wait()? {
                break Some(status);
            }
            if Instant::now() >= deadline {
                // Also ends the threads above, which wait on its pipes.
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            thread::sleep(Duration::from_millis(5));
        };
        let printed = printed.join().ok().context("reading failed")??;
        let complaints = complaints.join().unwrap_or_default();
        let Some(status) = status else {
            bail!("{name} took too long");
        };
        ensure!(printed.len() <= max_output, "{name} printed too much");
        if !status.success() {
            bail!(Failed {
                name,
                status,
                complaints,
            });
        }
        Ok(printed)
    })
}

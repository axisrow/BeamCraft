// SPDX-License-Identifier: MPL-2.0
//! Monotonic subprocess watchdog and a crash-safe, cross-worktree file lock.

use crate::{Result, fail, report::Stage};
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Set by the executable's interrupt handler; never installs per-test global handlers.
pub static CANCELLED: AtomicBool = AtomicBool::new(false);

/// The per-user directory, shared by repositories and worktrees, that holds the gate lock and
/// the gate queue.
pub fn home() -> Result<PathBuf> {
    let home = std::env::var_os("XDG_CACHE_HOME")
        .or_else(|| std::env::var_os("LOCALAPPDATA"))
        .or_else(|| std::env::var_os("HOME"))
        .ok_or("no per-user lock directory")?;
    Ok(PathBuf::from(home).join(".beamcraft-test-gate"))
}

/// Acquires a per-user lock shared by repositories and worktrees; process exit releases it.
pub fn lock() -> Result<File> {
    let path = home()?;
    std::fs::create_dir_all(&path)?;
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path.join("heavy.lock"))?;
    let mut announced = false;
    loop {
        if CANCELLED.load(Ordering::Relaxed) {
            return fail("cancelled while waiting for the gate lock");
        }
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(std::fs::TryLockError::WouldBlock) => {
                if !announced {
                    eprintln!(
                        "Another heavy gate is running; waiting before starting any build or test timer."
                    );
                    announced = true;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(error) => return Err(error.into()),
        }
    }
}

/// Terminates a supervised tree, not merely its Cargo parent.
pub fn kill_tree(child: &mut Child) {
    terminate(child.id());
    let _ = child.kill();
    let _ = child.wait();
}

/// What the operating system reports about a process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Presence {
    /// It runs, under this executable name.
    Running(String),
    /// It does not exist any more, or is a zombie waiting to be reaped.
    Gone,
    /// The lookup itself failed, so nothing is known about it.
    Unknown,
}

/// Asks `ps` about a process. Only a well-formed answer that names no process counts as
/// [`Presence::Gone`]; a `ps` that cannot be started or that reports an error leaves the process
/// [`Presence::Unknown`].
#[cfg(unix)]
pub fn lookup(pid: u32) -> Presence {
    use std::io::Read;
    // `stat` has no spaces; `comm` is the executable's path on macOS and its name on Linux.
    let Ok(mut child) = Command::new("ps")
        .args(["-p", &pid.to_string(), "-o", "stat=,comm="])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    else {
        return Presence::Unknown;
    };
    let mut text = String::new();
    let mut complaint = String::new();
    let answered = child
        .stdout
        .take()
        .map(|out| out.take(crate::MAX_BYTES + 1).read_to_string(&mut text));
    let complained = child.stderr.take().map(|err| {
        err.take(crate::MAX_BYTES + 1)
            .read_to_string(&mut complaint)
    });
    let Ok(status) = child.wait() else {
        return Presence::Unknown;
    };
    if [answered, complained]
        .into_iter()
        .flatten()
        .any(|read| read.is_err())
    {
        return Presence::Unknown;
    }
    let line = text.trim();
    // `ps` answers an unknown pid with an empty listing, a non-zero status and no message.
    if !status.success() {
        return if line.is_empty() && complaint.trim().is_empty() {
            Presence::Gone
        } else {
            Presence::Unknown
        };
    }
    let Some((state, name)) = line.split_once(char::is_whitespace) else {
        return if line.is_empty() {
            Presence::Gone
        } else {
            Presence::Unknown
        };
    };
    if state.starts_with('Z') {
        return Presence::Gone;
    }
    Path::new(name.trim())
        .file_name()
        .map(|name| Presence::Running(name.to_string_lossy().into_owned()))
        .unwrap_or(Presence::Unknown)
}

/// Asks `tasklist` about a process; a `tasklist` that cannot be run or that fails leaves the
/// process [`Presence::Unknown`].
#[cfg(windows)]
pub fn lookup(pid: u32) -> Presence {
    let Ok(output) = Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    else {
        return Presence::Unknown;
    };
    let Ok(text) = String::from_utf8(output.stdout) else {
        return Presence::Unknown;
    };
    if !output.status.success() {
        return Presence::Unknown;
    }
    if !text.contains(&format!("\",{pid},\"")) {
        return Presence::Gone;
    }
    text.lines()
        .next()
        .and_then(|row| row.split(',').next())
        .map(|name| Presence::Running(name.trim_matches('"').to_owned()))
        .unwrap_or(Presence::Unknown)
}

/// Terminates a process and every descendant it has, not merely its Cargo parent.
pub fn terminate(pid: u32) {
    #[cfg(unix)]
    {
        // Nextest puts individual cases in their own groups. Enumerate descendants before
        // killing the parent so cancellation also reaches those separate groups.
        let listing = crate::capture(Command::new("ps").args(["-A", "-o", "pid=,ppid="]));
        let mut descendants = vec![pid];
        if let Ok(listing) = listing {
            let rows: Vec<(u32, u32)> = listing
                .lines()
                .filter_map(|line| {
                    let mut fields = line.split_whitespace();
                    Some((fields.next()?.parse().ok()?, fields.next()?.parse().ok()?))
                })
                .collect();
            loop {
                let previous = descendants.len();
                for (id, parent) in &rows {
                    if *id > 1 && descendants.contains(parent) && !descendants.contains(id) {
                        descendants.push(*id);
                    }
                }
                if descendants.len() == previous {
                    break;
                }
            }
        }
        for id in descendants.into_iter().rev() {
            let value = id.to_string();
            let _ = Command::new("sh")
                .args([
                    "-c",
                    "kill -KILL -- -\"$1\" 2>/dev/null; kill -KILL \"$1\" 2>/dev/null; :",
                    "gate-kill",
                    &value,
                ])
                .status();
        }
    }
    #[cfg(windows)]
    let _ = Command::new("taskkill")
        .args(["/F", "/T", "/PID", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Runs a command with file-backed stdout/stderr; timeout and cancellation retain diagnostics.
pub fn run(name: &str, command: &mut Command, output: &Path, limit: Duration) -> Result<Stage> {
    if CANCELLED.load(Ordering::Relaxed) {
        return Ok(Stage {
            name: name.into(),
            exit_code: 130,
            elapsed_ms: 0,
            timed_out: false,
        });
    }
    std::fs::create_dir_all(output)?;
    let stdout = File::create(output.join(format!("{name}.stdout.log")))?;
    let stderr = File::create(output.join(format!("{name}.stderr.log")))?;
    command.stdin(Stdio::null()).stdout(stdout).stderr(stderr);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    eprintln!("gate: {name}");
    let started = Instant::now();
    let mut child = command.spawn()?;
    loop {
        let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let interrupted = CANCELLED.load(Ordering::Relaxed);
        if interrupted || started.elapsed() > limit {
            kill_tree(&mut child);
            return Ok(Stage {
                name: name.into(),
                exit_code: if interrupted { 130 } else { 124 },
                elapsed_ms,
                timed_out: !interrupted,
            });
        }
        if let Some(status) = child.try_wait()? {
            return Ok(Stage {
                name: name.into(),
                exit_code: status.code().unwrap_or(1),
                elapsed_ms,
                timed_out: false,
            });
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

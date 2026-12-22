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

pub(crate) fn lock_file(path: &Path) -> Result<File> {
    Ok(OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)?)
}

pub(crate) fn heavy_file() -> Result<File> {
    let path = home()?;
    std::fs::create_dir_all(&path)?;
    lock_file(&path.join("heavy.lock"))
}

pub(crate) fn try_take(file: &File) -> Result<bool> {
    match file.try_lock() {
        Ok(()) => Ok(true),
        Err(std::fs::TryLockError::WouldBlock) => Ok(false),
        Err(error) => Err(error.into()),
    }
}

/// Acquires the cross-worktree lock; exit releases it.
pub fn lock() -> Result<File> {
    let file = heavy_file()?;
    let mut announced = false;
    loop {
        if CANCELLED.load(Ordering::Relaxed) {
            return fail("cancelled while waiting for the gate lock");
        }
        if try_take(&file)? {
            if CANCELLED.load(Ordering::Relaxed) {
                return fail("cancelled while waiting for the gate lock");
            }
            return Ok(file);
        }
        if !announced {
            eprintln!(
                "Another heavy gate is running; waiting before starting any build or test timer."
            );
            announced = true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Terminates a supervised tree, not merely its Cargo parent.
pub fn kill_tree(child: &mut Child) {
    #[cfg(windows)]
    let pid = child.id().to_string();
    #[cfg(unix)]
    {
        // Nextest puts individual cases in their own groups. Enumerate descendants before
        // killing the parent so cancellation also reaches those separate groups.
        let listing = crate::capture(Command::new("ps").args(["-A", "-o", "pid=,ppid="]));
        let mut descendants = vec![child.id()];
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
        .args(["/F", "/T", "/PID", &pid])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let _ = child.kill();
    let _ = child.wait();
}

/// Runs a command with file-backed stdout/stderr; timeout and cancellation retain diagnostics.
pub fn run(name: &str, command: &mut Command, output: &Path, limit: Duration) -> Result<Stage> {
    run_with(name, command, output, limit, None)
}

pub(crate) struct Gate<'a> {
    pub lock: &'a File,
    pub ticket: Option<&'a crate::queue::Ticket>,
    /// Watches swap while the stages run, for the outcome of a failed gate.
    pub peak: &'a crate::queue::Peak,
}

pub(crate) fn run_with(
    name: &str,
    command: &mut Command,
    output: &Path,
    limit: Duration,
    gate: Option<&Gate<'_>>,
) -> Result<Stage> {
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
    // The empty lock file supplies EOF and pins exclusion in the stage even if
    // the runner is killed. Never signal a process identified by a queue file.
    let input = match gate {
        Some(g) if g.lock.metadata()?.len() == 0 => Stdio::from(g.lock.try_clone()?),
        Some(_) => return fail("expected an empty heavy.lock for the stage"),
        None => Stdio::null(),
    };
    command.stdin(input).stdout(stdout).stderr(stderr);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    eprintln!("gate: {name}");
    let started = Instant::now();
    let spawned = command.spawn();
    command.stdin(Stdio::null()); // don't keep the duplicate in a reusable Command
    let mut child = spawned?;
    loop {
        let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        if let Some(ticket) = gate.and_then(|g| g.ticket)
            && let Err(error) = ticket.tick()
        {
            kill_tree(&mut child);
            CANCELLED.store(true, Ordering::Relaxed);
            return Err(error);
        }
        if let Some(peak) = gate.map(|g| g.peak) {
            peak.note();
        }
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

#[test]
fn live_stage_keeps_lock_after_runner_death() -> Result<()> {
    const ROLE: &str = "BEAMCRAFT_PIN_FIXTURE";
    let mut child = Command::new(std::env::current_exe()?);
    child.args([
        "--exact",
        "process::live_stage_keeps_lock_after_runner_death",
    ]);
    let timeout = Duration::from_secs(20);
    let start = Instant::now();
    let live = Path::new("stage.live");
    match std::env::var(ROLE).as_deref() {
        Ok("stage") => {
            std::fs::write(live, "")?;
            while live.exists() && start.elapsed() < timeout {
                std::thread::sleep(Duration::from_millis(20));
            }
            return Ok(());
        }
        Ok("runner") => {
            let gate = Gate {
                lock: &lock()?,
                ticket: None,
                peak: &crate::queue::Peak::default(),
            };
            child.env(ROLE, "stage");
            run_with("live", &mut child, Path::new("."), timeout, Some(&gate))?;
            return Ok(());
        }
        _ => {}
    }
    let dir = std::env::temp_dir().join(format!("gate-pin-{}", std::process::id()));
    std::fs::create_dir(&dir)?;
    child
        .current_dir(&dir)
        .env(ROLE, "runner")
        .env("XDG_CACHE_HOME", &dir);
    let mut runner = child.spawn()?;
    let marker = dir.join(live);
    while !marker.exists() && start.elapsed() < timeout {
        std::thread::sleep(Duration::from_millis(20));
    }
    let _ = runner.kill(); // leave the separate stage group alive
    runner.wait()?;
    let contender = lock_file(&dir.join(".beamcraft-test-gate/heavy.lock"))?;
    let blocked = !try_take(&contender)?;
    std::fs::remove_file(marker)?;
    assert!(blocked, "next gate overlapped the live stage");
    while !try_take(&contender)? {
        assert!(start.elapsed() < timeout, "stage did not release its lock");
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(contender);
    Ok(std::fs::remove_dir_all(dir)?)
}

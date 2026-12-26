// SPDX-License-Identifier: MPL-2.0
//! Opt-in, machine-wide Mac admission. The human terminal client cooperates
//! with the broker. An unattended fallback runs only in the constrained VM.

mod broker;
mod cloud;

use crate::{Result, fail, process};
use broker::Lease;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

const ROOT: &str = "/Library/Application Support/BeamCraft/Dispatcher";
const ACTIVE: &str = "BEAMCRAFT_DISPATCH_ACTIVE";
const INCOMPLETE: i32 = 75;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Class {
    Terminal,
    Idle,
}

struct Layout {
    root: PathBuf,
    runtime: PathBuf,
    slot: PathBuf,
    socket: PathBuf,
}

impl Layout {
    fn new(root: &Path) -> Self {
        let runtime = root.join("run");
        Self {
            root: root.into(),
            slot: root.join("slot"),
            socket: runtime.join("dispatcher.sock"),
            runtime,
        }
    }
}

/// Entry point for the system service, the terminal shim and direct calls to
/// the gate. The system path never depends on HOME, a worktree or an agent.
pub fn managed() -> Option<Result<i32>> {
    let layout = Layout::new(Path::new(ROOT));
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let action = args.first()?.to_str()?;
    if action == "mac-dispatch" {
        return Some(dispatch(&layout, args.get(1..).unwrap_or_default()));
    }
    if !cfg!(target_os = "macos") || std::env::var_os(ACTIVE).as_deref() == Some(OsStr::new("1")) {
        return None;
    }
    let class = match action {
        "check" | "ci-archive" | "ci-test" => Class::Terminal,
        "mac-recheck" if args.len() == 1 || args.get(1).is_some_and(|s| s == "--scheduled") => {
            Class::Idle
        }
        _ => return None,
    };
    match layout.root.join("enabled").try_exists() {
        Ok(false) => None,
        Err(e) => Some(Err(e.into())),
        Ok(true) => Some(
            std::env::current_exe()
                .map_err(Into::into)
                .and_then(|exe| terminal(&layout, class, exe.as_os_str(), &args)),
        ),
    }
}

fn dispatch(layout: &Layout, args: &[OsString]) -> Result<i32> {
    if !cfg!(target_os = "macos") {
        return fail("mac-dispatch requires macOS");
    }
    match (args.first().and_then(|s| s.to_str()), args.len()) {
        (Some("serve"), 1) => broker::serve(layout)?,
        (Some("status"), 1) => print!("{}", broker::status(layout)?),
        (Some("fallback"), 1) => return cloud::poll(layout),
        (Some("cargo"), _) => {
            let cargo = args.get(1..).unwrap_or_default();
            if cargo.is_empty() || overrides_limit(cargo) {
                return fail("managed Cargo accepts at most two jobs or test threads");
            }
            let recheck = cargo.iter().any(|a| a == "mac-recheck")
                && !cargo.iter().any(|a| {
                    matches!(
                        a.to_str(),
                        Some("install" | "uninstall" | "status" | "--dry-run")
                    )
                });
            let class = if recheck {
                Class::Idle
            } else {
                Class::Terminal
            };
            return terminal(layout, class, OsStr::new("cargo"), cargo);
        }
        _ => return fail("expected mac-dispatch serve|status|fallback|cargo ..."),
    }
    Ok(0)
}

fn application(args: &[OsString]) -> bool {
    let mut before_app = args.iter().take_while(|a| *a != "--");
    before_app.clone().any(|a| a == "run" || a == "r")
        && !before_app
            .any(|a| a == "nextest" || a.to_string_lossy().contains("beamcraft-test-gate"))
}

fn overrides_limit(args: &[OsString]) -> bool {
    let mut values = args.iter();
    while let Some(value) = values.next() {
        let text = value.to_string_lossy();
        if text == "--" && application(args) {
            break;
        }
        let count = if matches!(&*text, "-j" | "--jobs" | "--test-threads") {
            values.next().and_then(|v| v.to_str()).unwrap_or_default()
        } else if let Some(value) = text
            .strip_prefix("-j")
            .or_else(|| text.strip_prefix("--jobs="))
            .or_else(|| text.strip_prefix("--test-threads="))
        {
            value.trim_start_matches('=')
        } else {
            continue;
        };
        if !matches!(count, "1" | "2") {
            return true;
        }
    }
    false
}

fn terminal(layout: &Layout, class: Class, exe: &OsStr, args: &[OsString]) -> Result<i32> {
    // The dedicated account's ordinary commands run only while the owner is
    // away. Use the actual uid's name, never USER or LOGNAME from the shell.
    let class = if crate::capture(Command::new("/usr/bin/id").arg("-un"))? == "beamcraft-agent" {
        Class::Idle
    } else {
        class
    };
    let mut lease = if args.first().is_some_and(|s| s == "mac-recheck")
        && args.get(1).is_some_and(|s| s == "--scheduled")
    {
        // LaunchAgents have a fixed nightly window. A busy slot defers this
        // probe to the next tick instead of queuing an obsolete invocation.
        let Some(available) = Lease::idle(layout)? else {
            return Ok(0);
        };
        available
    } else {
        Lease::wait(layout, class)?
    };
    let config = std::env::temp_dir().join(format!(
        "beamcraft-dispatch-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    ));
    std::fs::create_dir(&config)?;
    let mut command = Command::new("/usr/bin/taskpolicy");
    // A standalone gate (including measure) can be started directly in a
    // shell with the shim on PATH. It already owns the slot for its Cargo calls.
    if let (Some(home), Some(path)) = (std::env::var_os("HOME"), std::env::var_os("PATH")) {
        let shim = PathBuf::from(home).join(".local/share/beamcraft-dispatch/bin");
        command.env(
            "PATH",
            std::env::join_paths(std::env::split_paths(&path).filter(|p| *p != shim))?,
        );
    }
    let interactive = exe == "cargo" && application(args);
    command
        .args(["-c", "utility"])
        .arg(exe)
        .args(args)
        .env(ACTIVE, "1");
    if !interactive {
        command
            .env("BEAMCRAFT_CONFIG_DIR", &config)
            .env("BEAMCRAFT_GATE_REQUIRE_GPU", "1")
            .env_remove("BEAMCRAFT_THEME");
    }
    for name in [
        "CARGO_BUILD_JOBS",
        "BEAMCRAFT_GATE_MAX_JOBS",
        "RUST_TEST_THREADS",
        "NEXTEST_TEST_THREADS",
    ] {
        command.env(
            name,
            if std::env::var_os(name).as_deref() == Some(OsStr::new("1")) {
                "1"
            } else {
                "2"
            },
        );
    }
    let result = supervise(&mut lease, command, interactive, || true);
    let _ = std::fs::remove_dir_all(&config);
    result
}

// Keep the machine slot pinned during a stage even if both the supervising
// terminal and the inner gate disappear. Never pass an actual terminal or a
// random pipe to the tests.
#[cfg(target_os = "macos")]
pub(crate) fn stage_slot() -> Result<Option<std::fs::File>> {
    use std::os::{fd::AsFd, unix::fs::MetadataExt};
    if std::env::var_os(ACTIVE).as_deref() != Some(OsStr::new("1")) {
        return Ok(None);
    }
    let slot = Path::new(ROOT).join("slot");
    if !slot.try_exists()? {
        return Ok(None);
    }
    let input = std::fs::File::from(std::io::stdin().as_fd().try_clone_to_owned()?);
    let fd = input.metadata()?;
    let pinned = slot.metadata()?;
    Ok((fd.dev() == pinned.dev() && fd.ino() == pinned.ino() && fd.len() == 0).then_some(input))
}

// The process and its descendants pin the same system lock on stdin. The
// scheduler never accepts a pid from a client or signals an unrelated job.
fn supervise(
    lease: &mut Lease,
    mut command: Command,
    interactive: bool,
    mut still_needed: impl FnMut() -> bool,
) -> Result<i32> {
    use std::os::unix::process::CommandExt;
    let mut last = Instant::now();
    if !lease.alive(&mut last) || !still_needed() {
        return fail("the dispatcher withdrew the grant before execution");
    }
    // Interactive app runs keep the user's stdin. Ordinary build/test children
    // inherit the empty slot descriptor even if the terminal client crashes.
    if !interactive {
        command
            .process_group(0)
            .stdin(Stdio::from(lease.slot.try_clone()?));
    }
    let mut child = command.spawn()?;
    let started = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            let code = status.code().unwrap_or(INCOMPLETE);
            if code == INCOMPLETE || (code == 0 && (!lease.alive(&mut last) || !still_needed())) {
                eprintln!("INCOMPLETE: interrupted child or expired dispatcher grant");
                return Ok(INCOMPLETE);
            }
            return Ok(code);
        }
        let cancelled = process::CANCELLED.load(Ordering::Relaxed);
        if cancelled
            || !lease.alive(&mut last)
            || !still_needed()
            || started.elapsed() > Duration::from_secs(4 * 3600)
        {
            // A completed failure racing with a stop remains a failure.
            if let Some(status) = child.try_wait()? {
                return Ok(status.code().filter(|&c| c != 0).unwrap_or(INCOMPLETE));
            }
            process::kill_tree(&mut child);
            eprintln!("INCOMPLETE: shared slot withdrawn, cancelled, or watchdog expired");
            return Ok(if cancelled { 130 } else { INCOMPLETE });
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn managed_cargo_preserves_small_explicit_limits_and_application_arguments() {
        let args = |s: &str| s.split_whitespace().map(OsString::from).collect::<Vec<_>>();
        for good in [
            "+stable build -j 1",
            "test --jobs=2 -- --test-threads=1",
            "run -- --jobs 40",
        ] {
            assert!(!overrides_limit(&args(good)), "{good}");
        }
        for bad in [
            "check -j10",
            "test --jobs=-1",
            "test -- --test-threads=12",
            "nextest run -j num-cpus",
        ] {
            assert!(overrides_limit(&args(bad)), "{bad}");
        }
        assert!(!application(&args("run -p beamcraft-test-gate -- check")));
        assert!(!application(&args("nextest run")));
        assert!(application(&args(
            "run -p beamcraft-cli -- inspect-elements"
        )));
    }
}

// SPDX-License-Identifier: MPL-2.0
//! Optional local diagnostics on the current integrated revision. This command
//! never publishes a receipt, changes GitHub status or runs PR code.

mod agent;
mod evidence;

use crate::evidence::Cases;
use crate::{
    Result, capture, fail,
    github::FORK,
    local, process, read,
    report::{NEXTEST_VERSION, Scope, oid},
};
use evidence::Selection;
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const REMOTE: &str = "https://github.com/axisrow/BeamCraft.git";
const BUILD: Duration = Duration::from_secs(2700);

fn master() -> Result<String> {
    let line = capture(Command::new("git").env("GIT_TERMINAL_PROMPT", "0").args([
        "ls-remote",
        "--exit-code",
        REMOTE,
        "refs/heads/master",
    ]))?;
    let sha = line
        .strip_suffix("\trefs/heads/master")
        .filter(|sha| oid(sha))
        .ok_or("cannot identify master")?;
    Ok(sha.to_owned())
}

// The checkout and downloaded inputs are disposable. Keep logs and build
// products outside it, separate from the user's working tree and Cargo target.
struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Result<Self> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = env::temp_dir().join(format!(
            "beamcraft-mac-{}-{}-{}",
            std::process::id(),
            stamp()?,
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn stamp() -> Result<u128> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis())
}

fn build<'a>(cmd: &'a mut Command, target: &Path) -> &'a mut Command {
    cmd.env_remove("GH_TOKEN")
        .env_remove("GITHUB_TOKEN")
        .env("RUSTUP_TOOLCHAIN", agent::RUST)
        .env("CARGO_TARGET_DIR", target)
}

// A targeting failure before execution can fall back to the full gate. Once
// tests have started never run a second selection, even on failure or timeout.
fn targeted(root: &Path, output: &Path, target: &Path, cases: &Cases) -> Result<bool> {
    let Some(filter) = evidence::filter(cases) else {
        return Ok(false);
    };
    let cfg = local::config(root, output)?;
    let jobs = local::max_jobs(env::var_os("BEAMCRAFT_GATE_MAX_JOBS").as_deref())?;
    let mut list = local::nextest(root, "list", "gate-full", &cfg, jobs);
    let args = ["--workspace", "--locked", "-E", &filter];
    build(&mut list, target)
        .args(args)
        .args(["--message-format", "json"]);
    let prepare = local::stage("prepare", &mut list, output, BUILD);
    if prepare.exit_code != 0 {
        return fail("could not list the local tests");
    }
    let inventory = crate::evidence::inventory(&read(&output.join("prepare.stdout.log"))?)?;
    if &inventory != cases {
        return Ok(false);
    }
    let mut run = local::nextest(root, "run", "gate-full", &cfg, jobs);
    build(&mut run, target).args(args).args([
        "--no-fail-fast",
        "--no-tests",
        "fail",
        "--retries",
        "0",
    ]);
    let mut tests = local::stage("tests", &mut run, output, BUILD);
    local::finish_tests(
        &mut tests,
        output,
        cases.len() as u64,
        Scope::Full.budget_ms(),
    );
    fs::write(
        output.join("repeat.json"),
        serde_json::to_vec_pretty(&[prepare, tests.clone()])?,
    )?;
    if tests.exit_code != 0 {
        return fail("macOS test repeat failed or incomplete");
    }
    Ok(true)
}

fn full(root: &Path, output: &Path, target: &Path, sha: &str) -> Result<()> {
    let mut gate = Command::new(env::current_exe()?);
    build(&mut gate, target)
        .current_dir(root)
        .args(["check", "--scope", "full", "--base", sha, "--report"])
        .arg(output.join("full/report.json"));
    // The full check takes its own cross-worktree lock and supervises each stage.
    let check = local::stage("full", &mut gate, output, Duration::from_secs(4 * 3600));
    let _lock = process::lock()?;
    let jobs = local::max_jobs(env::var_os("BEAMCRAFT_GATE_MAX_JOBS").as_deref())?;
    let mut stages = vec![check];
    for (name, args) in [
        (
            "stable-clippy",
            &[
                "clippy",
                "--workspace",
                "--all-targets",
                "--locked",
                "--",
                "-D",
                "warnings",
            ][..],
        ),
        (
            "fixtures",
            &[
                "run",
                "--locked",
                "-p",
                "beamcraft-fixtures",
                "--",
                "verify",
                "--dir",
                "tests/fixtures/f07",
            ],
        ),
        (
            "boundaries",
            &[
                "run",
                "--locked",
                "-p",
                "beamcraft-boundaries",
                "--",
                "check",
            ],
        ),
    ] {
        let mut cargo = local::cargo(root, jobs);
        build(&mut cargo, &target.join("stable"))
            .env("RUSTUP_TOOLCHAIN", "stable")
            .env("CARGO_PROFILE_DEV_DEBUG", "0")
            .args(args);
        stages.push(local::stage(name, &mut cargo, output, BUILD));
    }
    fs::write(
        output.join("stages.json"),
        serde_json::to_vec_pretty(&stages)?,
    )?;
    if stages.iter().any(|s| s.exit_code != 0) {
        return fail("full macOS diagnostic failed or incomplete");
    }
    Ok(())
}

fn execute(scratch: &Path, output: &Path, sha: &str, choice: &Selection) -> Result<()> {
    let root = scratch.join("source");
    let mut clone = Command::new("git");
    clone
        .args([
            "clone",
            "--no-tags",
            "--depth=1",
            "--single-branch",
            "--branch=master",
            REMOTE,
        ])
        .arg(&root)
        .env("GIT_TERMINAL_PROMPT", "0");
    if local::stage("checkout", &mut clone, output, Duration::from_secs(300)).exit_code != 0 {
        return fail("could not check out master");
    }
    let before = local::snapshot(&root, false)?;
    if before.commit != sha {
        return fail("master moved before local execution");
    }
    let target = agent::data()?.join("target");
    let version = capture(
        build(Command::new("cargo").current_dir(&root), &target).args(["nextest", "--version"]),
    )?;
    if version.split_whitespace().nth(1) != Some(NEXTEST_VERSION) {
        return fail(format!("install cargo-nextest {NEXTEST_VERSION}"));
    }
    let repeated = if let Selection::Failed(cases) = choice {
        let _lock = process::lock()?;
        targeted(&root, output, &target, cases)?
    } else {
        false
    };
    if !repeated {
        eprintln!("mac-recheck: full local check");
        full(&root, output, &target, sha)?;
    }
    if local::snapshot(&root, false)? != before {
        return fail("diagnostic source changed");
    }
    Ok(())
}

fn claim(dir: &Path, day: &str) -> Result<bool> {
    match fs::create_dir(dir.join(day)) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(e.into()),
    }
}

/// Run one diagnostic, preview the decision or manage the user's LaunchAgent.
pub fn run(action: &str) -> Result<()> {
    if !matches!(
        action,
        "" | "--scheduled" | "--dry-run" | "install" | "status" | "uninstall"
    ) {
        return fail("unknown mac-recheck action");
    }
    if action != "--dry-run" && !cfg!(target_os = "macos") {
        return fail("mac-recheck requires macOS (use --dry-run to inspect the plan)");
    }
    if matches!(action, "install" | "status" | "uninstall") {
        return agent::manage(action);
    }
    let scheduled = action == "--scheduled";
    let now = if action == "--dry-run" {
        String::new()
    } else {
        agent::clock()?
    };
    let day = now.split_once(' ').map_or("", |(day, _)| day);
    if scheduled && (agent::data()?.join(day).exists() || !agent::ready()?) {
        return Ok(());
    }

    let sha = master()?;
    let scratch = Scratch::new()?;
    eprintln!("{FORK} master {sha} {now}");
    let (mut choice, source) = evidence::select(&sha, &scratch.0.join("reports"));
    eprintln!("{source}mac-recheck: {choice:?}");
    if action == "--dry-run" || choice == Selection::Green {
        return Ok(());
    }
    if choice == Selection::Pending {
        // Leave an in-progress run a chance to finish until the final slot.
        if scheduled && now.split_once(' ').is_none_or(|(_, time)| time < "05:45") {
            return Ok(());
        }
        choice = Selection::Full;
    }
    let dir = agent::data()?;
    fs::create_dir_all(&dir)?;
    let output = if scheduled {
        if !agent::ready()? || !claim(&dir, day)? {
            return Ok(());
        }
        agent::monitor();
        dir.join(day)
    } else {
        let output = dir.join(format!("manual-{}", stamp()?));
        fs::create_dir(&output)?;
        output
    };
    fs::write(
        output.join("selection.txt"),
        format!("{now} {sha}\n{source}{choice:?}\n"),
    )?;
    eprintln!("mac-recheck: logs {}", output.display());
    let result = execute(&scratch.0, &output, &sha, &choice);
    let message = match &result {
        Ok(()) => "passed".to_owned(),
        Err(e) => format!("failed or interrupted: {e}"),
    };
    fs::write(output.join("result.txt"), &message)?;
    eprintln!("mac-recheck: {sha} {message}");
    result
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_night_can_be_claimed_only_once_even_after_a_failure() {
        let tmp = Scratch::new().unwrap();
        assert!(claim(&tmp.0, "2026-12-13").unwrap());
        assert!(!claim(&tmp.0, "2026-12-13").unwrap());
        assert!(claim(&tmp.0, "2026-12-14").unwrap());
        assert!(evidence::filter(&Cases::from([("bin".into(), "name) | all(".into())])).is_none());
    }

    #[test]
    fn only_the_requested_binary_and_test_run_once_and_failure_is_retained() {
        let tmp = Scratch::new().unwrap();
        let root = &tmp.0;
        fs::create_dir(root.join(".config")).unwrap();
        fs::create_dir(root.join("tests")).unwrap();
        fs::write(
            root.join(".config/nextest.toml"),
            include_str!("../../../../.config/nextest.toml")
                .split("[profile.fast]")
                .next()
                .unwrap(),
        )
        .unwrap();
        fs::write(
            root.join("Cargo.toml"),
            "[workspace]\n[package]\nname='repeat-fixture'\nversion='0.1.0'\nedition='2024'\n",
        )
        .unwrap();
        fs::write(
            root.join("Cargo.lock"),
            "version = 4\n[[package]]\nname='repeat-fixture'\nversion='0.1.0'\n",
        )
        .unwrap();
        fs::write(
            root.join("tests/first.rs"),
            r#"
            #[test] fn sample() { }
            #[test] fn sample_extra() { panic!("substring selected") }
        "#,
        )
        .unwrap();
        fs::write(root.join("tests/second.rs"), r#"
            #[test] fn sample() {
                use std::io::Write;
                let mut log = std::fs::OpenOptions::new().create(true).append(true).open("attempts").unwrap();
                writeln!(log, "failed").unwrap();
                panic!("still broken");
            }
        "#).unwrap();
        let target = root.join("target");
        let repeat = |binary: &str| {
            let output = root.join(binary);
            fs::create_dir(&output).unwrap();
            let cases = Cases::from([(format!("repeat-fixture::{binary}"), "sample".into())]);
            let result = targeted(root, &output, &target, &cases);
            if result.is_err() {
                for log in ["prepare.stderr.log", "tests.stderr.log"] {
                    if let Ok(text) = read(&output.join(log)) {
                        eprintln!("{text}");
                    }
                }
            }
            result
        };
        assert!(repeat("first").unwrap());
        assert!(!root.join("attempts").exists());
        assert!(repeat("second").is_err());
        assert_eq!(read(&root.join("attempts")).unwrap(), "failed\n");
        assert!(!root.join("second/report.json").exists());
    }
}

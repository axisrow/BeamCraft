// SPDX-License-Identifier: MPL-2.0
//! Real subprocess failures, descendant cleanup and isolated application workspaces.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use beamcraft_test_gate::{
    capture, local, process,
    report::{Report, Scope},
};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

static NEXT: AtomicU64 = AtomicU64::new(0);
struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "beamcraft-gate-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&root).unwrap();
        Self(root)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn fixture(role: &str) -> Command {
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args(["--ignored", "--exact", "process_fixture", "--nocapture"])
        .env("GATE_FIXTURE_ROLE", role);
    cmd
}

#[test]
#[ignore = "subprocess fixture, invoked explicitly by the watchdog tests"]
fn process_fixture() {
    match std::env::var("GATE_FIXTURE_ROLE").unwrap().as_str() {
        "fail" => panic!("intentional ordinary-test failure"),
        "pass" => {}
        "lock" => {
            use std::io::{Read, Write};
            println!("GATE-REQUEST");
            std::io::stdout().flush().unwrap();
            let _held = process::lock().unwrap();
            println!("GATE-LOCKED");
            std::io::stdout().flush().unwrap();
            std::io::stdin().read_exact(&mut [0_u8]).unwrap();
        }
        "parent" => {
            let mut cmd = fixture("child");
            #[cfg(unix)]
            if std::env::var_os("GATE_FIXTURE_DETACH").is_some() {
                use std::os::unix::process::CommandExt;
                cmd.process_group(0);
            }
            let mut child = cmd
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            child.wait().unwrap();
        }
        "child" => {
            std::fs::write(
                std::env::var_os("GATE_FIXTURE_PID").unwrap(),
                std::process::id().to_string(),
            )
            .unwrap();
            loop {
                std::thread::park();
            }
        }
        _ => panic!("unknown fixture role"),
    }
}

fn running(pid: u32) -> bool {
    #[cfg(unix)]
    {
        let result = capture(Command::new("ps").args(["-p", &pid.to_string(), "-o", "stat="]));
        result.is_ok_and(|s| !s.trim().is_empty() && !s.trim_start().starts_with('Z'))
    }
    #[cfg(windows)]
    {
        capture(Command::new("tasklist").args([
            "/FI",
            &format!("PID eq {pid}"),
            "/FO",
            "CSV",
            "/NH",
        ]))
        .is_ok_and(|s| s.contains(&format!("\",\"{pid}\",")))
    }
}

fn assert_descendant_stopped(path: &Path) {
    let pid: u32 = std::fs::read_to_string(path)
        .expect("fixture child reached its ready point")
        .parse()
        .unwrap();
    let leaked = running(pid);
    if leaked {
        // Keep a failing regression from leaking its own fixture.
        #[cfg(unix)]
        let _ = Command::new("kill")
            .args(["-KILL", &pid.to_string()])
            .status();
        #[cfg(windows)]
        let _ = Command::new("taskkill")
            .args(["/F", "/T", "/PID", &pid.to_string()])
            .status();
    }
    assert!(!leaked, "descendant {pid} survived the gate timeout");
}

#[test]
fn watchdog_kills_the_parent_and_a_separately_grouped_descendant() {
    let temp = Temp::new();
    let ready = temp.0.join("pid");
    let mut cmd = fixture("parent");
    cmd.env("GATE_FIXTURE_PID", &ready)
        .env("GATE_FIXTURE_DETACH", "1");
    let result = process::run("deadline", &mut cmd, &temp.0, Duration::from_secs(2)).unwrap();
    assert!(result.timed_out);
    assert_eq!(result.exit_code, 124);
    assert_descendant_stopped(&ready);
    assert!(temp.0.join("deadline.stderr.log").is_file());
}

#[test]
fn a_later_success_does_not_change_an_earlier_real_failure() {
    let temp = Temp::new();
    let failed = process::run(
        "ordinary",
        &mut fixture("fail"),
        &temp.0,
        Duration::from_secs(15),
    )
    .unwrap();
    let passed = process::run(
        "doctests",
        &mut fixture("pass"),
        &temp.0,
        Duration::from_secs(15),
    )
    .unwrap();
    assert_ne!(failed.exit_code, 0);
    assert_eq!(passed.exit_code, 0);
    assert!(
        std::fs::read_to_string(temp.0.join("ordinary.stdout.log"))
            .unwrap()
            .contains("FAILED")
    );
    assert!(
        std::fs::read_to_string(temp.0.join("doctests.stdout.log"))
            .unwrap()
            .contains("ok")
    );
}

#[test]
fn two_worktrees_share_a_crash_safe_native_file_lock() {
    use std::io::{BufRead, Write};
    fn line_until(reader: &mut impl BufRead, marker: &str) {
        loop {
            let mut line = String::new();
            assert!(
                reader.read_line(&mut line).unwrap() > 0,
                "missing handshake {marker}"
            );
            if line.contains(marker) {
                break;
            }
        }
    }
    let temp = Temp::new();
    let a = temp.0.join("worktree-a");
    let b = temp.0.join("worktree-b");
    std::fs::create_dir(&a).unwrap();
    std::fs::create_dir(&b).unwrap();
    let mut first = fixture("lock")
        .current_dir(&a)
        .env("XDG_CACHE_HOME", temp.0.join("cache"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut first_out = std::io::BufReader::new(first.stdout.take().unwrap());
    line_until(&mut first_out, "GATE-LOCKED");
    let mut second = fixture("lock")
        .current_dir(&b)
        .env("XDG_CACHE_HOME", temp.0.join("cache"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut second_out = std::io::BufReader::new(second.stdout.take().unwrap());
    line_until(&mut second_out, "GATE-REQUEST");
    assert!(second.try_wait().unwrap().is_none());
    first.stdin.take().unwrap().write_all(b"x").unwrap();
    assert!(first.wait().unwrap().success());
    line_until(&mut second_out, "GATE-LOCKED");
    second.stdin.take().unwrap().write_all(b"x").unwrap();
    assert!(second.wait().unwrap().success());
}

#[test]
fn a_broken_real_doctest_returns_a_failed_stage() {
    let temp = Temp::new();
    std::fs::create_dir(temp.0.join("src")).unwrap();
    std::fs::write(temp.0.join("Cargo.toml"), "[package]\nname=\"broken-gate-doctest\"\nversion=\"0.1.0\"\nedition=\"2024\"\n[workspace]\n").unwrap();
    std::fs::write(
        temp.0.join("src/lib.rs"),
        "/// ```\n/// a_missing_function();\n/// ```\npub fn example() {}\n",
    )
    .unwrap();
    let mut cmd = Command::new("cargo");
    cmd.current_dir(&temp.0)
        .args(["test", "--doc", "--offline", "--no-fail-fast"])
        .env("CARGO_TARGET_DIR", temp.0.join("target"));
    let result = process::run("doctests", &mut cmd, &temp.0, Duration::from_secs(180)).unwrap();
    assert_ne!(result.exit_code, 0);
    assert!(!result.timed_out);
    assert!(
        std::fs::read_to_string(temp.0.join("doctests.stdout.log"))
            .unwrap()
            .contains("FAILED")
    );
    let stderr = std::fs::read_to_string(temp.0.join("doctests.stderr.log")).unwrap();
    // A real doctest failure is never the vacuous no-library-targets refusal.
    assert!(!local::no_library_targets(&stderr));
}

#[test]
fn a_bin_only_selection_has_no_doctests_to_run() {
    let temp = Temp::new();
    std::fs::create_dir(temp.0.join("src")).unwrap();
    std::fs::write(temp.0.join("Cargo.toml"), "[package]\nname=\"bin-only-gate-doctest\"\nversion=\"0.1.0\"\nedition=\"2024\"\n[workspace]\n").unwrap();
    std::fs::write(temp.0.join("src/main.rs"), "fn main() {}\n").unwrap();
    let mut cmd = Command::new("cargo");
    cmd.current_dir(&temp.0)
        .args(["test", "--doc", "--offline", "--no-fail-fast"])
        .env("CARGO_TARGET_DIR", temp.0.join("target"));
    let result = process::run("doctests", &mut cmd, &temp.0, Duration::from_secs(180)).unwrap();
    assert_ne!(result.exit_code, 0);
    assert!(!result.timed_out);
    let stderr = std::fs::read_to_string(temp.0.join("doctests.stderr.log")).unwrap();
    assert!(local::no_library_targets(&stderr));
}

#[test]
fn a_throttled_machine_is_refused_before_any_stage_starts() {
    let temp = Temp::new();
    let root = temp.0.join("repo");
    std::fs::create_dir(&root).unwrap();
    write(&root, "README.md", "throttle refusal fixture\n");
    write(&root, ".gitignore", "/target\n");
    git(&root, &["init", "-b", "master"]);
    git(&root, &["config", "user.name", "Gate test"]);
    git(&root, &["config", "user.email", "gate@example.invalid"]);
    git(&root, &["add", "."]);
    git(&root, &["commit", "-m", "initial fixture"]);
    let base = git(&root, &["rev-parse", "HEAD"]);
    let result = gate(&root)
        .args([
            "check",
            "--scope",
            "full",
            "--base",
            &base,
            "--report",
            "target/refused/report.json",
        ])
        .env("BEAMCRAFT_GATE_TEST_THROTTLED", "1")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(!result.status.success(), "{stderr}");
    assert!(
        stderr.contains("record the gate on normal power"),
        "{stderr}"
    );
    assert!(
        !root.join("target/refused").exists(),
        "a refusal writes no report"
    );
    assert!(
        !root.join("target/test-gate").exists(),
        "a refusal must not start a build or a nextest run"
    );
}

#[test]
fn nextest_individual_and_global_timeouts_stop_real_descendants() {
    let temp = Temp::new();
    let root = temp.0.join("fixture");
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("Cargo.toml"), "[package]\nname=\"nextest-timeout-fixture\"\nversion=\"0.1.0\"\nedition=\"2024\"\n[workspace]\n").unwrap();
    std::fs::write(root.join("src/lib.rs"), r#"
#[cfg(test)]
mod tests {
    #[test]
    fn hangs() {
        let _child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "tests::child"])
            .spawn().unwrap();
        loop { std::thread::park(); }
    }
    #[test]
    #[ignore]
    fn child() {
        std::fs::write(std::env::var_os("GATE_FIXTURE_PID").unwrap(), std::process::id().to_string()).unwrap();
        loop { std::thread::park(); }
    }
}
"#).unwrap();
    capture(
        Command::new("cargo")
            .current_dir(&root)
            .args(["generate-lockfile", "--offline"]),
    )
    .unwrap();
    for (name, slow, global) in [("individual", "1s", "30s"), ("global", "30s", "1s")] {
        let cfg = temp.0.join(format!("{name}.toml"));
        std::fs::write(&cfg, format!("[profile.default]\nslow-timeout={{period=\"{slow}\",terminate-after=1,grace-period=\"0s\"}}\nglobal-timeout=\"{global}\"\n")).unwrap();
        let ready = temp.0.join(format!("{name}.pid"));
        let mut cmd = Command::new("cargo");
        cmd.current_dir(&root)
            .args([
                "nextest",
                "run",
                "--locked",
                "--offline",
                "--profile",
                "default",
                "--user-config-file",
                "none",
                "-E",
                "test(/^tests::hangs$/)",
                "--no-fail-fast",
                "--config-file",
            ])
            .arg(cfg)
            .env("NEXTEST_PROFILE", "deliberately-unknown-parent-profile")
            .env("GATE_FIXTURE_PID", &ready)
            .env("CARGO_TARGET_DIR", root.join("target"));
        let result = process::run(name, &mut cmd, &temp.0, Duration::from_secs(180)).unwrap();
        assert_ne!(result.exit_code, 0);
        assert!(!result.timed_out, "nextest's own budget must fire first");
        assert_descendant_stopped(&ready);
    }
}

fn write(root: &Path, name: &str, text: &str) {
    let path = root.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn git(root: &Path, args: &[&str]) -> String {
    beamcraft_test_gate::git(root, args).unwrap()
}

/// Waits bounded for a directory written by the fixture gate's grandchild cargo
/// processes before handing it out. Hosted shards once read it absent for the
/// whole grace after a fully successful gate; `None` means the directory never
/// became listable within `limit`, which stays a failure.
fn dir_built_within(path: &Path, limit: Duration) -> Option<std::fs::ReadDir> {
    let deadline = Instant::now() + limit;
    loop {
        match std::fs::read_dir(path) {
            Ok(entries) => return Some(entries),
            Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(100)),
            Err(_) => return None,
        }
    }
}

/// Reports whether any file under the fixture gate's isolated target tree is
/// named after the UI crate. The walk covers whatever layout the running
/// cargo produced: hosted cargos place test and doctest executables under
/// per-package build directories (`debug/build/<pkg>/<hash>/out`), so a fixed
/// `debug/deps` listing never sees the artifacts it must judge. The budget
/// bounds the walk for a hostile-looking tree; the fixture's own gate builds
/// a few hundred entries at most.
fn ui_artifacts_under(root: &Path, budget: usize) -> bool {
    let mut stack = vec![root.to_path_buf()];
    let mut visited = 0;
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            visited += 1;
            if visited > budget {
                return true;
            }
            let name = entry.file_name();
            if name.to_string_lossy().contains("beamcraft_ui") {
                return true;
            }
            if entry.file_type().is_ok_and(|file_type| file_type.is_dir()) {
                stack.push(dir.join(name));
            }
        }
    }
    false
}

#[test]
fn the_fixture_artifact_reader_waits_out_a_late_directory_and_reports_an_absent_one() {
    let temp = Temp::new();
    let late = temp.0.join("late").join("deps");
    std::fs::create_dir_all(late.parent().unwrap()).unwrap();
    let writer = std::thread::spawn({
        let late = late.clone();
        move || {
            std::thread::sleep(Duration::from_millis(300));
            std::fs::create_dir_all(&late).unwrap();
        }
    });
    assert!(dir_built_within(&late, Duration::from_secs(10)).is_some());
    writer.join().unwrap();
    assert!(
        dir_built_within(&temp.0.join("absent"), Duration::from_millis(300)).is_none(),
        "a directory that never appears must stay a failure"
    );
}

#[test]
fn the_ui_artifact_walk_finds_a_buried_name_and_a_clean_tree_stays_clean() {
    let temp = Temp::new();
    let buried = temp.0.join("debug/build/beamcraft-cli/hash/out");
    std::fs::create_dir_all(&buried).unwrap();
    std::fs::write(buried.join("beamcraft_ui-abc123.rlib"), b"").unwrap();
    assert!(
        ui_artifacts_under(&temp.0.join("debug"), 10_000),
        "a UI artifact buried in a per-package build directory must be found"
    );
    let clean = temp.0.join("clean/debug/build/beamcraft-cli/hash/out");
    std::fs::create_dir_all(&clean).unwrap();
    std::fs::write(clean.join("beamcraft_cli-abc123"), b"").unwrap();
    assert!(
        !ui_artifacts_under(&temp.0.join("clean"), 10_000),
        "CLI-named artifacts must not trip the UI check"
    );
}

fn write_worker_fixture(root: &Path) {
    write(
        root,
        "apps/beamcraft-usd-worker/Cargo.toml",
        "[package]\nname=\"beamcraft-usd-worker\"\nversion=\"0.1.0\"\nedition=\"2024\"\n",
    );
    write(
        root,
        "apps/beamcraft-usd-worker/src/main.rs",
        "fn main() {}\n",
    );
}

fn applications(temp: &Temp) -> PathBuf {
    let root = temp.0.join("repo");
    std::fs::create_dir(&root).unwrap();
    write(
        &root,
        "Cargo.toml",
        "[workspace]\nresolver=\"3\"\nmembers=[\"apps/beamcraft-cli\",\"apps/beamcraft-usd-worker\",\"apps/beamcraft-ui\"]\n",
    );
    write_worker_fixture(&root);
    write(&root, ".gitignore", "/target\n");
    write(&root, "README.md", "source snapshot fixture\n");
    write(
        &root,
        "apps/beamcraft-ui/Cargo.toml",
        "[package]\nname=\"beamcraft-ui\"\nversion=\"0.1.0\"\nedition=\"2024\"\n",
    );
    let config = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.config/nextest.toml"),
    )
    .unwrap();
    write(
        &root,
        ".config/nextest.toml",
        config.split("[profile.fast]").next().unwrap(),
    );
    root
}

fn initial_commit(root: &Path) -> String {
    capture(
        Command::new("cargo")
            .current_dir(root)
            .args(["generate-lockfile", "--offline"]),
    )
    .unwrap();
    git(root, &["init", "-b", "master"]);
    git(root, &["config", "user.name", "Gate test"]);
    git(root, &["config", "user.email", "gate@example.invalid"]);
    git(root, &["add", "."]);
    git(root, &["commit", "-m", "initial fixture"]);
    git(root, &["rev-parse", "HEAD"])
}

/// One fresh empty configuration directory per test process: the recorded gate refuses
/// to read the user's real application config, so every fixture gate gets an isolated
/// one (issue 841).
fn fixture_config_dir() -> PathBuf {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let dir =
            std::env::temp_dir().join(format!("beamcraft-gate-config-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    })
    .clone()
}

fn gate(root: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_beamcraft-test-gate"));
    cmd.current_dir(root)
        .env_remove("AO_SESSION_ID")
        .env_remove("BEAMCRAFT_GATE_QUEUE_STALE_SECS")
        .env_remove("BEAMCRAFT_THEME")
        .env_remove("BEAMCRAFT_GATE_BUILD_PURPOSE")
        .env("CARGO_TARGET_DIR", root.join("target"))
        .env("XDG_CACHE_HOME", root.join("target/cache"))
        .env("BEAMCRAFT_CONFIG_DIR", fixture_config_dir());
    cmd
}

fn archive_and_run(root: &Path, scope: &str) {
    let output = root.join("target/archive");
    let result = gate(root)
        .args(["ci-archive", "--scope", scope, "--output"])
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}: {:?}",
        String::from_utf8_lossy(&result.stderr),
        std::fs::read_to_string(output.join("archive.stderr.log"))
    );
    // Nothing built locally may stand in for a missing archive entry.
    let target = root.join("target/test-gate");
    std::fs::rename(target.join("target"), target.join("original")).unwrap();
    let result = local::nextest(
        root,
        "run",
        "gate-ci",
        &root.join(".config/nextest.toml"),
        Some(1),
    )
    .env("CARGO_TARGET_DIR", target.join("target"))
    .arg("--archive-file")
    .arg(output.join("nextest-archive.tar.zst"))
    .args(["--extract-overwrite", "--extract-to"])
    .arg(&target)
    .args(["--no-tests", "fail"])
    .output()
    .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
fn automatic_ui_gate_and_archive_build_the_two_siblings_but_not_cli_tests() {
    let temp = Temp::new();
    let root = applications(&temp);
    write(
        &root,
        "apps/beamcraft-cli/Cargo.toml",
        "[package]\nname=\"beamcraft-cli\"\nversion=\"0.1.0\"\nedition=\"2024\"\n[[bin]]\nname=\"beamcraft\"\npath=\"src/main.rs\"\n",
    );
    let main = "apps/beamcraft-cli/src/main.rs";
    write(&root, main, "fn main() {}\n");
    write(
        &root,
        "apps/beamcraft-cli/tests/never.rs",
        "compile_error!(\"UI gate built CLI tests\");\n",
    );
    write(&root, "apps/beamcraft-ui/src/main.rs", "fn main() {}\n");
    write(
        &root,
        "apps/beamcraft-ui/src/lib.rs",
        "pub fn window() {}\n",
    );
    let base = initial_commit(&root);
    write(
        &root,
        "apps/beamcraft-ui/tests/ui.rs",
        r#"#[test]
fn real_clients() {
    let ui = std::path::Path::new(env!("CARGO_BIN_EXE_beamcraft-ui"));
    for name in ["beamcraft", "beamcraft-usd-worker"] {
        let exe = ui.with_file_name(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        assert!(std::process::Command::new(exe).status().unwrap().success());
    }
}
"#,
    );
    git(&root, &["add", "."]);
    git(&root, &["commit", "-m", "UI only"]);
    let args = ["check", "--wait", "--no-quiet-window", "--base", &base];
    let themed = gate(&root)
        .args(args)
        .env("BEAMCRAFT_THEME", "dark")
        .output()
        .unwrap();
    assert!(!themed.status.success());
    assert!(String::from_utf8_lossy(&themed.stderr).contains("unset BEAMCRAFT_THEME"));
    let out = gate(&root)
        .args(args)
        .args(["--report", "target/ui/report.json"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report: Report =
        serde_json::from_slice(&std::fs::read(root.join("target/ui/report.json")).unwrap())
            .unwrap();
    report.validate().unwrap();
    assert_eq!(report.scope, Scope::Ui);
    assert!(report.ui_tested && !report.cli_tested);
    assert_eq!(report.executed_tests, 1);
    let log =
        std::fs::read_to_string(root.join("target/cache/.beamcraft-test-gate/queue/runs.log"))
            .unwrap();
    assert!(log.contains("\"scope\":\"ui\""));
    archive_and_run(&root, "ui");

    let invalid = gate(&root)
        .args(args)
        .args(["--scope", "cli", "--ui-independent-reason", "wrong app"])
        .output()
        .unwrap();
    assert!(!invalid.status.success());
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("ineligible"));
    let full = gate(&root)
        .args(["check", "--base", &base, "--scope", "full"])
        .output()
        .unwrap();
    assert!(!full.status.success());
    assert!(String::from_utf8_lossy(&full.stderr).contains("scope full"));

    // An old binary remains on disk; a failed prerequisite must still stop acceptance.
    write(
        &root,
        main,
        "compile_error!(\"CLI unavailable\");\nfn main() {}\n",
    );
    git(&root, &["commit", "-am", "broken prerequisite"]);
    let broken = git(&root, &["rev-parse", "HEAD"]);
    write(&root, "apps/beamcraft-ui/src/app.rs", "// presentation\n");
    git(&root, &["add", "."]);
    git(&root, &["commit", "-m", "presentation only"]);
    let out = gate(&root)
        .args([
            "check",
            "--base",
            &broken,
            "--scope",
            "ui",
            "--report",
            "target/broken/report.json",
        ])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let report: Report =
        serde_json::from_slice(&std::fs::read(root.join("target/broken/report.json")).unwrap())
            .unwrap();
    assert!(report.validate().is_err());
    assert!(
        report
            .stages
            .iter()
            .any(|s| s.name == "ui-binaries" && s.exit_code != 0)
    );
    assert_eq!(report.executed_tests, 0);
}

#[test]
fn cli_gate_runs_real_tests_and_doctests_without_building_the_ui() {
    let temp = Temp::new();
    let root = applications(&temp);
    write(
        &root,
        "apps/beamcraft-cli/Cargo.toml",
        "[package]\nname=\"beamcraft-cli\"\nversion=\"0.1.0\"\nedition=\"2024\"\n[[bin]]\nname=\"beamcraft-test-gate\"\npath=\"src/main.rs\"\n",
    );
    write(&root, "apps/beamcraft-cli/src/main.rs", "fn main() {}\n");
    write(
        &root,
        "apps/beamcraft-cli/src/lib.rs",
        "/// Double a number.\n/// ```\n/// assert_eq!(beamcraft_cli::twice(2), 4);\n/// ```\npub fn twice(value: i32) -> i32 {\n    value * 2\n}\n",
    );
    write(
        &root,
        "apps/beamcraft-cli/tests/behaviour.rs",
        "#[test]\nfn doubles() {\n    assert_eq!(beamcraft_cli::twice(3), 6);\n}\n",
    );
    write(
        &root,
        "apps/beamcraft-ui/src/lib.rs",
        "pub fn ui_marker() {}\n",
    );
    write(
        &root,
        "apps/beamcraft-ui/build.rs",
        "fn main() {\n    panic!(\"CLI gate must never build the UI\");\n}\n",
    );
    let base = initial_commit(&root);
    write(
        &root,
        "apps/beamcraft-cli/tests/additional.rs",
        "#[test]\nfn another_cli_case() {\n    assert_eq!(beamcraft_cli::twice(4), 8);\n}\n",
    );
    git(&root, &["add", "."]);
    git(&root, &["commit", "-m", "CLI-only fixture change"]);
    // A workspace binary with the running wrapper's name must not replace or lock it.
    let wrapper = root.join(format!(
        "target/debug/beamcraft-test-gate{}",
        std::env::consts::EXE_SUFFIX
    ));
    std::fs::create_dir_all(wrapper.parent().unwrap()).unwrap();
    std::fs::copy(env!("CARGO_BIN_EXE_beamcraft-test-gate"), &wrapper).unwrap();
    let mut cmd = Command::new(&wrapper);
    cmd.current_dir(&root)
        .args([
            "check",
            "--base",
            &base,
            "--report",
            "target/run/report.json",
        ])
        // A ceiling set for an enclosing gate reaches this fixture gate through the environment.
        .env_remove("BEAMCRAFT_GATE_MAX_JOBS")
        .env("CARGO_TARGET_DIR", root.join("target"))
        .env("XDG_CACHE_HOME", temp.0.join("cache"))
        .env("BEAMCRAFT_CONFIG_DIR", fixture_config_dir());
    let result = process::run("cli-gate", &mut cmd, &temp.0, Duration::from_secs(180)).unwrap();
    let stderr = std::fs::read_to_string(temp.0.join("cli-gate.stderr.log")).unwrap();
    assert_eq!(result.exit_code, 0, "{stderr}");
    assert_eq!(
        std::fs::read(&wrapper).unwrap(),
        std::fs::read(env!("CARGO_BIN_EXE_beamcraft-test-gate")).unwrap()
    );
    let report: Report = serde_json::from_str(
        &std::fs::read_to_string(root.join("target/run/report.json")).unwrap(),
    )
    .unwrap();
    report.validate().unwrap();
    assert_eq!(report.max_jobs, None);
    assert_eq!(report.scope, Scope::Cli);
    assert!(!report.ui_tested && report.cli_tested);
    assert!(report.ui_independent_reason.is_none());
    assert_eq!(report.executed_tests, 2);
    assert!(
        std::fs::read_to_string(root.join("target/run/doctests.stdout.log"))
            .unwrap()
            .contains("1 passed")
    );
    let isolated_target = root.join("target/test-gate/target");
    dir_built_within(&isolated_target, Duration::from_secs(10))
        .expect("the fixture gate built its isolated target directory");
    assert!(
        !ui_artifacts_under(&isolated_target, 100_000),
        "the fixture gate's isolated target must hold no beamcraft_ui artifacts"
    );
    assert!(local::snapshot(&root, false).is_ok());
    archive_and_run(&root, "cli");
    // A green test process must not certify source changed by one of its tests.
    write(
        &root,
        "apps/beamcraft-cli/tests/mutation.rs",
        "#[test]\nfn mutation() {\n    let path = std::path::Path::new(env!(\"CARGO_MANIFEST_DIR\"));\n    std::fs::write(path.join(\"../../README.md\"), \"changed\").unwrap();\n}\n",
    );
    git(&root, &["add", "."]);
    git(&root, &["commit", "-m", "source mutation fixture"]);
    let mut cmd = Command::new(&wrapper);
    cmd.current_dir(&root)
        .args([
            "check",
            "--wait",
            "--no-quiet-window",
            "--scope",
            "cli",
            "--base",
            &base,
            "--ui-independent-reason",
            "Only CLI tests changed; this fixture must detect a mutated source snapshot.",
            "--report",
            "target/mutating/report.json",
        ])
        .env("BEAMCRAFT_GATE_MAX_JOBS", "2")
        .env_remove("BEAMCRAFT_GATE_QUEUE_STALE_SECS")
        .env("CARGO_TARGET_DIR", root.join("target"))
        .env("XDG_CACHE_HOME", temp.0.join("cache"))
        .env("BEAMCRAFT_CONFIG_DIR", fixture_config_dir());
    let failed = process::run("mutated-gate", &mut cmd, &temp.0, Duration::from_secs(180)).unwrap();
    assert_ne!(failed.exit_code, 0);
    let queue = temp.0.join("cache/.beamcraft-test-gate/queue");
    let runs = std::fs::read_to_string(queue.join("runs.log")).unwrap();
    assert!(runs.contains("\"ok\":false"), "{runs}");
    assert!(!std::fs::read_dir(queue).unwrap().any(|entry| {
        entry
            .unwrap()
            .path()
            .extension()
            .is_some_and(|e| e == "json")
    }));
    let changed: Report = serde_json::from_str(
        &std::fs::read_to_string(root.join("target/mutating/report.json")).unwrap(),
    )
    .unwrap();
    // A set ceiling runs the real gate and is recorded as receipt provenance.
    assert_eq!(changed.max_jobs, Some(2));
    assert!(!changed.source_unchanged);
    assert!(changed.validate().is_err());
    // A mistyped ceiling stops the gate before it builds or runs anything.
    let mut cmd = Command::new(&wrapper);
    cmd.current_dir(&root)
        .args([
            "check",
            "--scope",
            "cli",
            "--base",
            &base,
            "--ui-independent-reason",
            "Only CLI tests changed; the ceiling itself must refuse to run.",
            "--report",
            "target/invalid/report.json",
        ])
        .env("BEAMCRAFT_GATE_MAX_JOBS", "0")
        .env("XDG_CACHE_HOME", temp.0.join("cache"));
    let refused = process::run(
        "invalid-ceiling",
        &mut cmd,
        &temp.0,
        Duration::from_secs(60),
    )
    .unwrap();
    assert_ne!(refused.exit_code, 0);
    assert!(
        std::fs::read_to_string(temp.0.join("invalid-ceiling.stderr.log"))
            .unwrap()
            .contains("BEAMCRAFT_GATE_MAX_JOBS")
    );
    assert!(!root.join("target/invalid").exists());
}

#[test]
fn a_cli_gate_passes_vacuously_when_the_package_has_no_library_target() {
    let temp = Temp::new();
    let root = temp.0.join("repo");
    std::fs::create_dir(&root).unwrap();
    write(
        &root,
        "Cargo.toml",
        "[workspace]\nresolver=\"3\"\nmembers=[\"apps/beamcraft-cli\",\"apps/beamcraft-usd-worker\"]\n",
    );
    write_worker_fixture(&root);
    write(&root, ".gitignore", "/target\n");
    write(&root, "README.md", "source snapshot fixture\n");
    write(
        &root,
        "apps/beamcraft-cli/Cargo.toml",
        "[package]\nname=\"beamcraft-cli\"\nversion=\"0.1.0\"\nedition=\"2024\"\n[[bin]]\nname=\"fixture-cli\"\npath=\"src/main.rs\"\n",
    );
    write(&root, "apps/beamcraft-cli/src/main.rs", "fn main() {}\n");
    write(
        &root,
        "apps/beamcraft-cli/tests/behaviour.rs",
        "#[test]\nfn doubles() {\n    assert_eq!(2 + 2, 4);\n}\n",
    );
    let config = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.config/nextest.toml"),
    )
    .unwrap();
    write(
        &root,
        ".config/nextest.toml",
        config.split("[profile.fast]").next().unwrap(),
    );
    capture(
        Command::new("cargo")
            .current_dir(&root)
            .args(["generate-lockfile", "--offline"]),
    )
    .unwrap();
    git(&root, &["init", "-b", "master"]);
    git(&root, &["config", "user.name", "Gate test"]);
    git(&root, &["config", "user.email", "gate@example.invalid"]);
    git(&root, &["add", "."]);
    git(&root, &["commit", "-m", "initial fixture"]);
    let base = git(&root, &["rev-parse", "HEAD"]);
    write(
        &root,
        "apps/beamcraft-cli/tests/additional.rs",
        "#[test]\nfn another_cli_case() {\n    assert_eq!(3 * 3, 9);\n}\n",
    );
    git(&root, &["add", "."]);
    git(&root, &["commit", "-m", "CLI-only fixture change"]);
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_beamcraft-test-gate"));
    cmd.current_dir(&root)
        .args([
            "check",
            "--scope",
            "cli",
            "--base",
            &base,
            "--ui-independent-reason",
            "Only a CLI case was added; the UI contract is unchanged.",
            "--report",
            "target/run/report.json",
        ])
        .env("CARGO_TARGET_DIR", root.join("target"))
        .env("XDG_CACHE_HOME", temp.0.join("cache"))
        .env("BEAMCRAFT_CONFIG_DIR", fixture_config_dir());
    let result = process::run("cli-gate", &mut cmd, &temp.0, Duration::from_secs(180)).unwrap();
    let stderr = std::fs::read_to_string(temp.0.join("cli-gate.stderr.log")).unwrap();
    assert_eq!(result.exit_code, 0, "{stderr}");
    assert!(stderr.contains("no doctests to run"), "{stderr}");
    let report: Report = serde_json::from_str(
        &std::fs::read_to_string(root.join("target/run/report.json")).unwrap(),
    )
    .unwrap();
    report.validate().unwrap();
    assert!(!report.ui_tested);
    assert_eq!(report.executed_tests, 2);
    let refusal = std::fs::read_to_string(root.join("target/run/doctests.stderr.log")).unwrap();
    assert!(local::no_library_targets(&refusal), "{refusal}");
}

#[test]
fn a_gate_without_config_isolation_refuses_rather_than_read_the_real_config() {
    let temp = Temp::new();
    let root = temp.0.join("repo");
    std::fs::create_dir(&root).unwrap();
    write(&root, "README.md", "config isolation fixture\n");
    write(&root, ".gitignore", "/target\n");
    git(&root, &["init", "-b", "master"]);
    git(&root, &["config", "user.name", "Gate test"]);
    git(&root, &["config", "user.email", "gate@example.invalid"]);
    git(&root, &["add", "."]);
    git(&root, &["commit", "-m", "initial fixture"]);
    let base = git(&root, &["rev-parse", "HEAD"]);
    // A fake home whose platform default configuration exists: the shape of the
    // owner's machine, fabricated per platform so every OS runs this refusal.
    let home = temp.0.join("home");
    let roaming = home.join("AppData/Roaming");
    for dir in [
        home.join("Library/Application Support/BeamCraft"),
        roaming.join("BeamCraft"),
        home.join(".config/beamcraft"),
    ] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let shape = [
        "check",
        "--scope",
        "full",
        "--base",
        &base,
        "--report",
        "target/refused/report.json",
    ];
    let refused = gate(&root)
        .args(shape)
        .env("HOME", &home)
        .env("APPDATA", &roaming)
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("BEAMCRAFT_CONFIG_DIR")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(!refused.status.success(), "{stderr}");
    assert!(
        stderr.contains("must not read the real application config"),
        "{stderr}"
    );
    assert!(
        !root.join("target/refused").exists(),
        "a refusal writes no report"
    );
    // The isolation itself is the fix: the same gate walks past the refusal and
    // fails later on this manifest-less fixture's own terms.
    let isolated = gate(&root)
        .args([
            "check",
            "--scope",
            "full",
            "--base",
            &base,
            "--report",
            "target/isolated/report.json",
        ])
        .env("HOME", &home)
        .env("APPDATA", &roaming)
        .env_remove("XDG_CONFIG_HOME")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&isolated.stderr);
    assert!(!isolated.status.success(), "{stderr}");
    assert!(
        !stderr.contains("must not read the real application config"),
        "{stderr}"
    );
}

// The real gate, not a deletion mock, builds a tiny workspace and records its
// inventory. The wrapper and unrelated legacy target must survive either purpose.
fn lifecycle_fixture(temp: &Temp) -> (PathBuf, String) {
    let root = applications(temp);
    write(
        &root,
        "apps/beamcraft-cli/Cargo.toml",
        "[package]\nname=\"beamcraft-cli\"\nversion=\"0.1.0\"\nedition=\"2024\"\n",
    );
    for app in ["beamcraft-cli", "beamcraft-ui"] {
        write(
            &root,
            &format!("apps/{app}/src/lib.rs"),
            "pub fn twice(value: i32) -> i32 {\n    value * 2\n}\n\n#[test]\nfn real_test() {\n    assert_eq!(twice(2), 4);\n}\n",
        );
    }
    let base = initial_commit(&root);
    write(&root, "target/test-gate/target/keep", "legacy output");
    (root, base)
}

fn lifecycle_check(
    root: &Path,
    base: &str,
    name: &str,
    purpose: &str,
) -> (Report, serde_json::Value, PathBuf) {
    let output = root.join("target").join(name);
    let status = gate(root)
        .env_remove("CARGO_TARGET_DIR")
        .env("BEAMCRAFT_GATE_BUILD_PURPOSE", purpose)
        .env("BEAMCRAFT_GATE_MAX_JOBS", "1")
        .args(["check", "--scope", "full", "--base", base, "--report"])
        .arg(output.join("report.json"))
        .output()
        .unwrap();
    assert!(
        status.status.success(),
        "{}",
        String::from_utf8_lossy(&status.stderr)
    );
    let report: Report =
        serde_json::from_slice(&std::fs::read(output.join("report.json")).unwrap()).unwrap();
    report.validate().unwrap();
    let receipt: serde_json::Value =
        serde_json::from_slice(&std::fs::read(output.join("cleanup-result.json")).unwrap())
            .unwrap();
    let target = PathBuf::from(receipt["target"].as_str().unwrap());
    println!("lifecycle fixture {name}: {receipt}");
    for log in ["cleanup-dry-run.stderr.log", "cleanup.stderr.log"] {
        if let Ok(text) = std::fs::read_to_string(output.join(log)) {
            println!("fixture {log}: {text}");
        }
    }
    if target.exists() {
        println!(
            "fixture target root entries: {:?}",
            std::fs::read_dir(&target)
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect::<Vec<_>>()
        );
    }
    assert_eq!(receipt["purpose"], purpose);
    assert!(!std::fs::read(output.join("junit.xml")).unwrap().is_empty());
    assert!(output.join("build-lifecycle.json").is_file());
    assert_eq!(git(root, &["rev-parse", "HEAD"]), base);
    assert_eq!(git(root, &["status", "--porcelain"]), "");
    assert_eq!(
        std::fs::read_to_string(root.join("target/test-gate/target/keep")).unwrap(),
        "legacy output"
    );
    (report, receipt, target)
}

#[test]
fn marked_visual_gate_retains_its_own_real_build() {
    let temp = Temp::new();
    let (root, base) = lifecycle_fixture(&temp);
    let (report, receipt, target) = lifecycle_check(&root, &base, "retained", "qa/retain");
    assert_eq!(report.executed_tests, 2);
    assert_eq!(receipt["outcome"]["status"], "retained-for-qa");
    assert!(receipt["logical_bytes_after"].as_u64().unwrap() > 0);
    assert!(target.join("debug").is_dir());
    assert!(!root.join("target/retained/cleanup-started.json").exists());
}

#[cfg(unix)]
#[test]
fn marked_disposable_gate_rebuilds_the_same_inventory_without_touching_legacy_output() {
    let temp = Temp::new();
    let (root, base) = lifecycle_fixture(&temp);
    // A platform or runner without a trustworthy no-handle probe must retain,
    // not silently claim that it reclaimed a target.
    let probe_dir = root.join("target/probe");
    std::fs::create_dir(&probe_dir).unwrap();
    let probe = Command::new("lsof")
        .args(["-t", "+D"])
        .arg(&probe_dir)
        .output()
        .ok()
        .is_some_and(|out| {
            out.status.code() == Some(1) && out.stdout.is_empty() && out.stderr.is_empty()
        });
    let abandoned = root.join("target/test-gate/build-runs/interrupted/target");
    std::fs::create_dir_all(&abandoned).unwrap();
    std::fs::write(abandoned.join("previous-build"), "must survive").unwrap();
    let (first, receipt, target) =
        lifecycle_check(&root, &base, "disposable-one", "test/disposable");
    assert_eq!(
        std::fs::read_to_string(abandoned.join("previous-build")).unwrap(),
        "must survive"
    );
    if probe {
        assert_eq!(receipt["outcome"]["status"], "cleaned", "{receipt}");
        assert!(receipt["logical_bytes_before"].as_u64().unwrap() > 0);
        assert_eq!(receipt["logical_bytes_after"], 0);
        assert!(!target.exists());
    } else {
        assert_eq!(receipt["outcome"]["status"], "held-or-incomplete");
        assert!(target.exists());
    }
    let (second, second_receipt, other) =
        lifecycle_check(&root, &base, "disposable-two", "test/disposable");
    assert_ne!(target, other);
    assert_eq!(first.expected_tests, second.expected_tests);
    assert_eq!(first.executed_tests, second.executed_tests);
    assert_eq!(second.executed_tests, 2);
    assert_eq!(
        receipt["outcome"]["status"],
        second_receipt["outcome"]["status"]
    );
}

#[test]
fn marked_gate_refuses_to_adopt_the_configured_shared_target() {
    let temp = Temp::new();
    let (root, base) = lifecycle_fixture(&temp);
    let status = gate(&root)
        .env("BEAMCRAFT_GATE_BUILD_PURPOSE", "test/disposable")
        .args(["check", "--scope", "full", "--base", &base])
        .output()
        .unwrap();
    assert!(!status.status.success());
    assert!(String::from_utf8_lossy(&status.stderr).contains("unset CARGO_TARGET_DIR"));
    assert_eq!(
        std::fs::read_to_string(root.join("target/test-gate/target/keep")).unwrap(),
        "legacy output"
    );
}

#[cfg(unix)]
#[test]
fn marked_disposable_complete_failed_gate_keeps_diagnostics_and_failure_verdict() {
    let temp = Temp::new();
    let (root, _) = lifecycle_fixture(&temp);
    let source = root.join("apps/beamcraft-cli/src/lib.rs");
    let text = std::fs::read_to_string(&source).unwrap();
    assert!(text.contains("assert_eq!(twice(2), 4);"));
    std::fs::write(
        &source,
        text.replace("assert_eq!(twice(2), 4);", "assert_eq!(twice(2), 5);"),
    )
    .unwrap();
    git(&root, &["commit", "-am", "one ordinary failing assertion"]);
    let head = git(&root, &["rev-parse", "HEAD"]);
    let output = root.join("target/failed-disposable");
    let status = gate(&root)
        .env_remove("CARGO_TARGET_DIR")
        .env("BEAMCRAFT_GATE_BUILD_PURPOSE", "test/disposable")
        .env("BEAMCRAFT_GATE_MAX_JOBS", "1")
        .args(["check", "--scope", "full", "--base", &head, "--report"])
        .arg(output.join("report.json"))
        .output()
        .unwrap();
    assert!(!status.status.success());
    let report: Report =
        serde_json::from_slice(&std::fs::read(output.join("report.json")).unwrap()).unwrap();
    assert!(report.validate().is_err());
    assert_eq!(report.executed_tests, 2);
    let receipt: serde_json::Value =
        serde_json::from_slice(&std::fs::read(output.join("cleanup-result.json")).unwrap())
            .unwrap();
    let junit = std::fs::read_to_string(output.join("junit.xml")).unwrap();
    let outcome = local::junit(&junit).unwrap();
    assert_eq!(outcome.failed, 1);
    assert!(!outcome.passed);
    let target = PathBuf::from(receipt["target"].as_str().unwrap());
    let probe_dir = root.join("target/probe");
    std::fs::create_dir(&probe_dir).unwrap();
    let probe = Command::new("lsof")
        .args(["-t", "+D"])
        .arg(&probe_dir)
        .output()
        .ok()
        .is_some_and(|out| {
            out.status.code() == Some(1) && out.stdout.is_empty() && out.stderr.is_empty()
        });
    println!("complete failed fixture: {receipt}");
    if probe {
        assert_eq!(receipt["outcome"]["status"], "cleaned", "{receipt}");
        assert!(receipt["logical_bytes_before"].as_u64().unwrap() > 0);
        assert_eq!(receipt["logical_bytes_after"], 0);
        assert!(!target.exists());
    } else {
        assert_eq!(receipt["outcome"]["status"], "held-or-incomplete");
        assert!(target.exists());
    }
    assert!(output.join("tests.stderr.log").is_file());
    assert_eq!(git(&root, &["rev-parse", "HEAD"]), head);
    assert_eq!(git(&root, &["status", "--porcelain"]), "");
}

#[test]
fn marked_gate_refuses_foreign_intermediate_build_directory() {
    let temp = Temp::new();
    let (root, base) = lifecycle_fixture(&temp);
    let shared = root.join("target/shared-intermediates");
    std::fs::create_dir(&shared).unwrap();
    std::fs::write(shared.join("keep"), "shared cache").unwrap();
    let status = gate(&root)
        .env_remove("CARGO_TARGET_DIR")
        .env("CARGO_BUILD_BUILD_DIR", &shared)
        .env("BEAMCRAFT_GATE_BUILD_PURPOSE", "test/disposable")
        .args(["check", "--scope", "full", "--base", &base])
        .output()
        .unwrap();
    assert!(!status.status.success());
    assert!(String::from_utf8_lossy(&status.stderr).contains("CARGO_BUILD_BUILD_DIR"));

    // The configuration form has no identifying environment variable.
    write(
        &root,
        ".cargo/config.toml",
        "[build]\nbuild-dir = \"target/shared-intermediates\"\n",
    );
    git(&root, &["add", ".cargo/config.toml"]);
    git(
        &root,
        &["commit", "-m", "shared build directory configuration"],
    );
    let head = git(&root, &["rev-parse", "HEAD"]);
    let status = gate(&root)
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("CARGO_BUILD_BUILD_DIR")
        .env("BEAMCRAFT_GATE_BUILD_PURPOSE", "test/disposable")
        .args(["check", "--scope", "full", "--base", &head])
        .output()
        .unwrap();
    assert!(!status.status.success());
    assert!(
        String::from_utf8_lossy(&status.stderr)
            .contains("foreign target or intermediate build directory")
    );
    assert_eq!(
        std::fs::read_to_string(shared.join("keep")).unwrap(),
        "shared cache"
    );
}

// SPDX-License-Identifier: MPL-2.0
//! Queue order, holder liveness, stale release, the quiet window and the run log.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use beamcraft_test_gate::{
    local,
    queue::{self, DEFAULT_STALE as TTL, Request, Run, State},
    report::Scope,
};
use std::ffi::OsStr;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

static NEXT: AtomicU64 = AtomicU64::new(0);
struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "beamcraft-queue-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn request(root: &str, created_ms: u64) -> Request {
    Request {
        root: root.into(),
        label: root.into(),
        created_ms,
        ..Request::default()
    }
}

fn place(dir: &Path, request: &Request, age: Duration) -> PathBuf {
    fs::create_dir_all(dir).unwrap();
    let path = dir.join(format!("{}.json", request.created_ms));
    let file = File::create(&path).unwrap();
    serde_json::to_writer(&file, request).unwrap();
    file.set_modified(SystemTime::now() - age).unwrap();
    path
}

fn json_files(dir: &Path) -> usize {
    fs::read_dir(dir)
        .unwrap()
        .flatten()
        .filter(|e| e.path().extension() == Some(OsStr::new("json")))
        .count()
}

fn git(path: &Path, args: &[&str]) {
    beamcraft_test_gate::git(path, args).unwrap();
}

fn repo(root: &Path, label: &str) -> PathBuf {
    let path = root.join(label);
    fs::create_dir(&path).unwrap();
    git(&path, &["init", "-q", "-b", label]);
    git(&path, &["config", "user.name", "Test"]);
    git(&path, &["config", "user.email", "test@example.invalid"]);
    fs::write(path.join(".gitignore"), "/target\n").unwrap();
    // A real check stops here after admission, without building the workspace.
    fs::create_dir(path.join(".config")).unwrap();
    fs::write(path.join(".config/nextest.toml"), "").unwrap();
    git(&path, &["add", "-f", ".gitignore", ".config/nextest.toml"]);
    git(&path, &["commit", "-qm", "fixture"]);
    path
}

fn command(root: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_beamcraft-test-gate"));
    cmd.current_dir(root)
        .args(args)
        .env("XDG_CACHE_HOME", root.parent().unwrap())
        .env(
            "BEAMCRAFT_CONFIG_DIR",
            root.parent().unwrap().join("gate-config"),
        )
        .env_remove("AO_SESSION_ID")
        .env_remove("GITHUB_ACTIONS")
        .env_remove("BEAMCRAFT_GATE_QUEUE_STALE_SECS")
        .env_remove("BEAMCRAFT_GATE_ADMISSION")
        .env_remove("BEAMCRAFT_GATE_TEST_SWAP_USED")
        .env_remove("BEAMCRAFT_GATE_TEST_COMPRESSOR_USED")
        // Each fixture builds below its own checkout. Inside a recorded gate the inherited
        // CARGO_TARGET_DIR would make the fixtures share one directory and run each other's
        // test binaries.
        .env("CARGO_TARGET_DIR", root.join("target"))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

fn queue(root: &Path, action: &str) -> String {
    let mut cmd = command(root, &["queue"]);
    if !action.is_empty() {
        cmd.arg(action);
    }
    let out = cmd.output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn refused(out: std::process::Output, reason: &str) -> String {
    let log = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(!out.status.success() && log.contains(reason), "{log}");
    log
}

fn positioned(child: &mut std::process::Child, n: usize) {
    use std::io::{BufRead, BufReader};
    let mut stream = BufReader::new(child.stderr.as_mut().unwrap());
    let mut log = String::new();
    while !log.contains(&format!("position {n}, eta")) {
        assert_ne!(stream.read_line(&mut log).unwrap(), 0, "{log}");
    }
}

// Reads the runner's stderr until a line says `text`; its one caller waits for the quiet window.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn said(child: &mut std::process::Child, text: &str) -> String {
    use std::io::{BufRead, BufReader};
    let mut stream = BufReader::new(child.stderr.as_mut().unwrap());
    let mut log = String::new();
    while !log.contains(text) {
        assert_ne!(stream.read_line(&mut log).unwrap(), 0, "{log}");
    }
    log
}

fn until(mut check: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !check() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn order_and_eta_use_occupancy_only_not_historical_load_wait() {
    use std::io::Write;
    let temp = Temp::new();
    let dir = &temp.0;
    place(dir, &request("c", 3000), Duration::ZERO);
    for (name, t) in [("a", 1000), ("b", 2000)] {
        let mut r = request(name, t);
        r.state = State::Ready;
        place(dir, &r, Duration::ZERO);
    }
    let list = || queue::listing(dir, Some("c"), TTL).unwrap();
    assert!(list().contains("position 2, eta ~24m"));
    assert!(list().contains("#2  b (b)  ready"));
    let mut log = File::create(dir.join("runs.log")).unwrap();
    let mut append = |held_ms, wait_ms, scope, ok| {
        let r = Run {
            ended_ms: 0,
            label: "prior".into(),
            scope,
            ok,
            wait_ms,
            load_ms: 0,
            held_ms,
            gate_ms: Some(600_000),
            slow: vec![],
            peak_compressor: 0,
            peak_swap: 0,
            memory_pressure: false,
        };
        writeln!(log, "{}", serde_json::to_string(&r).unwrap()).unwrap();
    };
    append(14_400_000, None, Scope::Full, true);
    assert!(list().contains("eta ~20m"));
    append(660_000, Some(300_000), Scope::Full, true);
    append(900_000, Some(0), Scope::Full, true);
    append(60_000, None, Scope::Cli, true);
    append(60_000, None, Scope::Full, false);
    assert!(list().contains("eta ~22m"));
    append(1_200_000, Some(0), Scope::Full, true);
    assert!(list().contains("eta ~26m"));
}

#[test]
fn listing_never_reaps_and_an_active_lease_survives_sleep() {
    let temp = Temp::new();
    let dir = temp.0.join("queue");
    let stale = TTL;
    let path = place(&dir, &request("holder", 1), Duration::ZERO);
    let ticket = queue::Ticket::wait(&dir, "holder", &path, stale).unwrap();
    let old = SystemTime::now() - stale * 2;
    File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(old)
        .unwrap();
    let expired = place(&dir, &request("expired", 2), stale * 2);
    let before = fs::metadata(&path).unwrap().modified().unwrap();
    let view = queue::listing(&dir, None, stale).unwrap();
    assert!(view.contains("(stale)") && expired.exists());
    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), before);
    queue::release(&dir, "expired", stale).unwrap();
    assert!(!expired.exists());
    assert!(path.exists());
    assert!(queue::Ticket::wait(&dir, "holder", &path, stale).is_err());
    drop(ticket);
    assert!(!path.exists());
}

#[test]
fn exits_leave_reasons_in_the_log_and_labels_are_provenance_only() {
    let temp = Temp::new();
    let dir = temp.0.join("queue");
    place(&dir, &request("stale", 1), TTL * 2);
    let mut crashed = request("crashed", 2);
    crashed.pid = Some(1);
    let lost = place(&dir, &crashed, Duration::ZERO);
    File::create(lost.with_extension("lease")).unwrap();
    let live = place(&dir, &request("live", 3), Duration::ZERO);
    let ticket = queue::Ticket::wait(&dir, "live", &live, TTL).unwrap();
    let view = queue::listing(&dir, None, TTL).unwrap();
    assert!(view.contains("expired reservation: stale"), "{view}");
    assert!(view.contains("lost lease: crashed"), "{view}");
    drop(ticket);
    let log = fs::read_to_string(dir.join("runs.log")).unwrap();
    let exits: Vec<String> = log
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter_map(|value| {
            value
                .get("exit")
                .and_then(|exit| exit.as_str())
                .map(str::to_owned)
        })
        .collect();
    assert!(exits.iter().any(|exit| exit == "expired"), "{exits:?}");
    assert!(exits.iter().any(|exit| exit == "lost_lease"), "{exits:?}");
    assert!(exits.iter().any(|exit| exit == "released"), "{exits:?}");

    let plain = repo(&temp.0, "labeled");
    let mut join = command(&plain, &["queue"]);
    join.env("AO_SESSION_ID", "worker-498");
    assert!(join.output().unwrap().status.success());
    let view = queue(&plain, "--list");
    assert!(view.contains("session worker-498"), "{view}");
    assert!(view.contains("labeled (labeled"), "{view}");
    // A different session releases the place: the label never became an ownership key.
    let mut leave = command(&plain, &["queue", "--release"]);
    leave.env("AO_SESSION_ID", "someone-else");
    assert!(leave.output().unwrap().status.success());
    assert_eq!(json_files(&dir), 0);
}

#[test]
fn the_first_writer_after_a_crash_releases_the_lost_lease() {
    let temp = Temp::new();
    let dir = temp.0.join("queue");
    let mut dead = request("dead", 1);
    // Even a recycled pid naming this live test grants no authority over it.
    dead.pid = Some(std::process::id());
    let path = place(&dir, &dead, Duration::ZERO);
    File::create(path.with_extension("lease")).unwrap();
    let next = place(&dir, &request("next", 2), Duration::ZERO);
    let ticket = queue::Ticket::wait(&dir, "next", &next, TTL).unwrap();
    assert!(!path.exists());
    ticket.reserve().unwrap();
    queue::release(&dir, "next", TTL).unwrap();
    assert!(!next.exists());
    place(&dir, &request("next", 3), Duration::ZERO);
    assert!(queue::Ticket::wait(&dir, "next", &next, TTL).is_err());
}

#[test]
fn the_stale_ceiling_reads_its_setting_and_refuses_a_mistyped_one() {
    assert_eq!(queue::stale_after(None).unwrap(), Duration::from_secs(600));
    assert_eq!(
        queue::stale_after(Some(OsStr::new(""))).unwrap(),
        Duration::from_secs(600)
    );
    assert_eq!(
        queue::stale_after(Some(OsStr::new("120"))).unwrap(),
        Duration::from_secs(120)
    );
    assert!(queue::stale_after(Some(OsStr::new("59"))).is_err());
    assert!(queue::stale_after(Some(OsStr::new("soon"))).is_err());
}

#[test]
fn unreadable_and_foreign_files_do_not_break_the_queue() {
    let temp = Temp::new();
    let dir = temp.0.join("queue");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("notes.txt"), "not a request").unwrap();
    fs::write(dir.join("1-1.json"), "{not json").unwrap();
    fs::write(dir.join("2-2.json"), "{\"nonsense\":true}").unwrap();
    let good = place(&dir, &request("/w/good", 3000), Duration::ZERO);
    let view = queue::listing(&dir, None, TTL).unwrap();
    assert!(view.contains("/w/good (good)  queued"), "{view}");
    assert!(dir.join("1-1.json").exists());
    queue::release(&dir, "absent", TTL).unwrap();
    assert!(good.exists());
    assert!(dir.join("notes.txt").exists());
    assert!(!dir.join("1-1.json").exists() && !dir.join("2-2.json").exists());
    // A queue that was never created is empty rather than an error.
    let absent = temp.0.join("absent");
    assert!(
        queue::listing(&absent, None, TTL)
            .unwrap()
            .contains("0 request")
    );
    assert!(!absent.exists());
}

#[test]
fn load_averages_parse_from_both_platforms_and_refuse_garbage() {
    assert_eq!(
        queue::loads("0.52 0.58 0.59 1/1234 56789\n").unwrap(),
        (0.52, 0.58)
    );
    assert_eq!(queue::loads("{ 3.41 4.02 4.50 }").unwrap(), (3.41, 4.02));
    assert!(queue::loads("").is_err());
    assert!(queue::loads("{ }").is_err());
    assert!(queue::loads("high load").is_err());
}

#[test]
fn slow_tests_are_listed_slowest_first_and_the_warnings_name_them() {
    let junit = r#"<testsuites name="nextest" tests="3" failures="0" disabled="0" errors="0" time="200.0"><testsuite name="cli" package="cli" tests="3" time="200.0"><testcase name="alpha::runs" classname="cli" time="118.4"/><testcase name="quick" classname="cli" time="0.5"/><testcase name="beta &amp; co" classname="cli" time="61.0"/></testsuite></testsuites>"#;
    assert_eq!(
        local::slow_tests(junit, queue::SLOW_TEST).unwrap(),
        ["cli::alpha::runs 118s", "cli::beta & co 61s"]
    );
    assert!(
        local::slow_tests(junit, Duration::from_secs(300))
            .unwrap()
            .is_empty()
    );
    assert!(
        local::slow_tests("<testsuites></testsuites>", queue::SLOW_TEST)
            .unwrap()
            .is_empty()
    );
    let mut run = Run {
        ended_ms: 0,
        label: "feat/x".into(),
        scope: Scope::Full,
        ok: true,
        wait_ms: Some(0),
        load_ms: 0,
        held_ms: 1_500_000,
        gate_ms: Some(1_500_000),
        slow: vec!["cli::alpha::runs 118s".into()],
        peak_compressor: 0,
        peak_swap: 0,
        memory_pressure: false,
    };
    let norm = Some(Duration::from_secs(600));
    let messages = queue::warnings(&run, norm);
    assert_eq!(messages.len(), 2);
    assert!(messages[0].contains("cli::alpha::runs 118s"));
    assert!(messages[1].contains("25m against a 10m norm"));
    assert_eq!(queue::warnings(&run, None).len(), 1);
    run.gate_ms = Some(900_000);
    run.slow.clear();
    assert!(queue::warnings(&run, norm).is_empty());
}

#[test]
fn only_budget_kills_count_as_killed_and_everything_else_as_a_failure() {
    // What nextest 0.9.149 writes for a test it killed at its budget.
    let timeout = r#"<testsuites name="nextest-run" tests="1" skipped="0" failures="1" errors="0"><testsuite name="p" tests="1" skipped="0" errors="0" failures="1"><testcase name="tests::hangs" classname="p" time="2.004"><failure type="test timeout"/><system-out>running 1 test</system-out></testcase></testsuite></testsuites>"#;
    assert_eq!(local::budget_kills(timeout).unwrap(), (1, 0));
    // A global timeout kills with SIGKILL when no grace period is left.
    let kill = r#"<testsuites name="nextest-run" tests="1" skipped="0" failures="1" errors="0"><testsuite name="p"><testcase name="tests::hangs" classname="p" time="1.003"><failure message="process aborted with signal 9 (SIGKILL)" type="test abort">process aborted with signal 9 (SIGKILL)</failure></testcase></testsuite></testsuites>"#;
    assert_eq!(local::budget_kills(kill).unwrap(), (1, 0));
    // With the repository's grace period the same kill ends in SIGTERM first.
    let term = r#"<testsuites name="nextest-run" tests="1" skipped="0" failures="1" errors="0"><testsuite name="p"><testcase name="tests::hangs" classname="p" time="1.004"><failure message="process aborted with signal 15 (SIGTERM)" type="test abort">process aborted with signal 15 (SIGTERM)</failure></testcase></testsuite></testsuites>"#;
    assert_eq!(local::budget_kills(term).unwrap(), (1, 0));
    // A crash of the change wears the same type with another signal: an abort, a stack overflow.
    let abort = r#"<testsuites name="nextest-run" tests="1" skipped="0" failures="1" errors="0"><testsuite name="p"><testcase name="tests::aborts" classname="p" time="0.006"><failure message="process aborted with signal 6 (SIGABRT)" type="test abort">process aborted with signal 6 (SIGABRT)</failure><system-err>fatal runtime error: stack overflow, aborting</system-err></testcase></testsuite></testsuites>"#;
    assert_eq!(local::budget_kills(abort).unwrap(), (0, 1));
    // A panic is a failure of the change, whatever the machine was doing.
    let panic = r#"<testsuites name="nextest-run" tests="1" skipped="0" failures="1" errors="0"><testsuite name="p"><testcase name="tests::fails" classname="p" time="0.014"><failure message="thread &apos;tests::fails&apos; (286462111) panicked at src/lib.rs:12:9" type="test failure with exit code 101">assertion `left == right` failed</failure></testcase></testsuite></testsuites>"#;
    assert_eq!(local::budget_kills(panic).unwrap(), (0, 1));
    // A test that could not even start is not a kill either.
    let error = r#"<testsuites name="nextest-run" tests="1" skipped="0" failures="0" errors="1"><testsuite name="p"><testcase name="tests::gone" classname="p"><error message="no such file" type="test exec failure"/></testcase></testsuite></testsuites>"#;
    assert_eq!(local::budget_kills(error).unwrap(), (0, 1));
    assert_eq!(
        local::budget_kills("<testsuites></testsuites>").unwrap(),
        (0, 0)
    );
    assert!(local::budget_kills("<a></b>").is_err());
}

#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn memory_pressure_holds_a_queued_gate_before_any_stage() {
    let t = Temp::new();
    let a = repo(&t.0, "alice");
    let mut cmd = command(&a, &["check", "--wait", "--base", "HEAD"]);
    // Compressor and swap in use over the default ceilings; the hooks can only add a hold.
    cmd.env("BEAMCRAFT_GATE_TEST_SWAP_USED", "14G");
    cmd.env("BEAMCRAFT_GATE_TEST_COMPRESSOR_USED", "12G");
    let mut child = cmd.spawn().unwrap();
    let log = said(&mut child, "memory pressure");
    let view = queue(&a, "--list");
    // A waiter held by memory keeps no lock: a gate outside the queue is not stuck behind it.
    let heavy = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(t.0.join(".beamcraft-test-gate/heavy.lock"))
        .unwrap();
    let free = heavy.try_lock().is_ok();
    if free {
        heavy.unlock().unwrap();
    }
    let untouched = !a.join("target").exists();
    // Released before any assertion, so a failing one leaves no waiting runner behind.
    queue(&a, "--release");
    refused(child.wait_with_output().unwrap(), "request is gone");
    // The hooks can only add a hold, so a hotter machine names its own higher readings.
    assert!(
        log.contains("compressor ") && log.contains("over the 13.50G ceiling"),
        "{log}"
    );
    assert!(
        view.contains("waiting for memory pressure to ease") && view.contains("compressor "),
        "{view}"
    );
    assert!(untouched, "a stage started under memory pressure");
    assert!(free, "a waiter held by memory holds the heavy lock");
    // No gate ran: the log may hold the release of the place, never a finished run.
    let logged = fs::read_to_string(t.0.join(DIR).join("runs.log")).unwrap_or_default();
    assert!(!logged.contains("\"ok\""), "{logged}");
    assert_eq!(json_files(&t.0.join(DIR)), 0);
}

#[test]
fn the_guard_refuses_a_queue_free_gate_before_any_stage() {
    let t = Temp::new();
    let root = repo(&t.0, "sync");
    let guarded = |args: &[&str], key: &str, value: &str| {
        let mut cmd = command(&root, args);
        cmd.arg("--guard").env(key, value);
        cmd
    };
    // Swap in use over the default ceiling, with or without a staged merge.
    for args in [CHECK, &["check", "--staged-merge"]] {
        let log = refused(
            guarded(args, "BEAMCRAFT_GATE_TEST_SWAP_USED", "14G")
                .output()
                .unwrap(),
            "memory pressure",
        );
        assert!(log.contains("no stage was started"), "{log}");
    }
    assert!(!root.join("target").exists());
    assert!(!t.0.join(DIR).exists());
    // Ceilings no machine reaches admit the gate, which stops at its own refusal.
    refused(
        guarded(
            CHECK,
            "BEAMCRAFT_GATE_ADMISSION",
            "load1=9999,load5=9999,swap=1T,compressor=1T",
        )
        .output()
        .unwrap(),
        REFUSAL,
    );
    // A mistyped ceiling stops the gate instead of lifting it.
    refused(
        guarded(CHECK, "BEAMCRAFT_GATE_ADMISSION", "swap=8GB or so")
            .output()
            .unwrap(),
        "BEAMCRAFT_GATE_ADMISSION",
    );
    // Without the guard a queue-free gate is what it always was.
    let mut plain = command(&root, CHECK);
    plain.env("BEAMCRAFT_GATE_TEST_SWAP_USED", "14G");
    refused(plain.output().unwrap(), REFUSAL);
}

#[test]
fn the_compressor_alone_refuses_a_gate() {
    let t = Temp::new();
    let root = repo(&t.0, "compressed");
    // The compressor over its default ceiling holds a gate with the swap of an idle machine:
    // no swap is forced here, whatever this machine actually keeps.
    let mut cmd = command(&root, CHECK);
    cmd.arg("--guard")
        .env("BEAMCRAFT_GATE_TEST_COMPRESSOR_USED", "12G");
    let log = refused(cmd.output().unwrap(), "memory pressure");
    assert!(
        log.contains("compressor ") && log.contains("over the 10.00G ceiling"),
        "{log}"
    );
    assert!(!root.join("target").exists());
}

/// A package whose gate dies the way a loaded machine kills one: a test hangs until nextest's
/// budget kills it. `extra` is appended to its test file.
fn dying(root: &Path, label: &str, extra: &str) -> PathBuf {
    let path = root.join(label);
    fs::create_dir_all(path.join("src")).unwrap();
    fs::create_dir_all(path.join(".config")).unwrap();
    fs::write(
        path.join("Cargo.toml"),
        "[package]\nname=\"dying\"\nversion=\"0.1.0\"\nedition=\"2024\"\n[workspace]\n",
    )
    .unwrap();
    fs::write(
        path.join("src/lib.rs"),
        "/// Answers zero.\npub fn calm() -> u8 {\n    0\n}\n",
    )
    .unwrap();
    let mut tests = String::from(
        "#[test]\nfn quick() {\n    assert_eq!(dying::calm(), 0);\n}\n\n#[test]\nfn hangs() {\n    loop {\n        std::thread::park();\n    }\n}\n",
    );
    tests.push_str(extra);
    fs::create_dir_all(path.join("tests")).unwrap();
    fs::write(path.join("tests/suite.rs"), tests).unwrap();
    fs::write(path.join(".gitignore"), "/target\n").unwrap();
    fs::write(
        path.join(".config/nextest.toml"),
        "[profile.default]\nretries = 0\nslow-timeout = { period = \"1s\", terminate-after = 1, grace-period = \"0s\" }\n\n[profile.gate-full]\nglobal-timeout = \"60s\"\n[profile.gate-full.junit]\npath = \"junit.xml\"\n",
    )
    .unwrap();
    beamcraft_test_gate::capture(
        Command::new("cargo")
            .current_dir(&path)
            .args(["generate-lockfile", "--offline"]),
    )
    .unwrap();
    git(&path, &["init", "-q", "-b", label]);
    git(&path, &["config", "user.name", "Test"]);
    git(&path, &["config", "user.email", "test@example.invalid"]);
    git(&path, &["add", "."]);
    git(&path, &["commit", "-qm", "fixture"]);
    path
}

/// The last finished gate in the run log; a queue-exit line, should the log grow them, is skipped.
fn last_run(dir: &Path) -> String {
    let log = fs::read_to_string(dir.join(DIR).join("runs.log")).unwrap();
    log.lines()
        .rev()
        .find(|line| line.contains("\"ok\""))
        .unwrap()
        .to_owned()
}

#[test]
fn killed_tests_under_high_swap_end_as_memory_pressure_in_the_run_log() {
    let t = Temp::new();
    let root = dying(&t.0, "pressured", "");
    // The same death under a ceiling no machine reaches is an ordinary failed gate.
    let mut calm = command(&root, WAIT);
    calm.env("BEAMCRAFT_GATE_ADMISSION", "swap=1T,compressor=1T");
    refused(calm.output().unwrap(), "unsuccessful gate step: tests");
    assert!(last_run(&t.0).contains("\"memory_pressure\":false"));
    // Tests killed at their budget, none failing on its own, swap over the ceiling.
    let mut pressured = command(&root, WAIT);
    pressured.env("BEAMCRAFT_GATE_TEST_SWAP_USED", "14G");
    let log = refused(pressured.output().unwrap(), "memory pressure");
    assert!(
        log.contains("1 test(s) were killed") && log.contains("memory peaked at"),
        "{log}"
    );
    let run = last_run(&t.0);
    assert!(
        run.contains("\"ok\":false") && run.contains("\"memory_pressure\":true"),
        "{run}"
    );
}

/// A test that fails on its own.
const BROKEN: &str =
    "\n#[test]\nfn broken() {\n    assert_eq!(dying::calm(), 1, \"a real failure\");\n}\n";
/// A crash of the change. nextest records it like a kill, as `test abort`, with its own signal.
const CRASH: &str = "\n#[test]\nfn crashes() {\n    std::process::abort();\n}\n";
/// Code Clippy refuses under warnings denied, so its stage fails beside the kill.
const LINT: &str = "\nfn never_called() {}\n";

#[test]
fn a_real_failure_under_high_swap_is_still_a_failed_gate() {
    let t = Temp::new();
    let root = dying(&t.0, "regression", BROKEN);
    let mut cmd = command(&root, WAIT);
    cmd.env("BEAMCRAFT_GATE_TEST_SWAP_USED", "14G");
    refused(cmd.output().unwrap(), "unsuccessful gate step: tests");
    assert!(last_run(&t.0).contains("\"memory_pressure\":false"));
}

#[test]
fn a_crashing_test_under_high_swap_is_still_a_failed_gate() {
    let t = Temp::new();
    let root = dying(&t.0, "crashing", CRASH);
    let mut cmd = command(&root, WAIT);
    cmd.env("BEAMCRAFT_GATE_TEST_SWAP_USED", "14G");
    refused(cmd.output().unwrap(), "unsuccessful gate step: tests");
    assert!(last_run(&t.0).contains("\"memory_pressure\":false"));
}

#[test]
fn a_failed_stage_beside_budget_kills_is_not_memory_pressure() {
    let t = Temp::new();
    let root = dying(&t.0, "linted", LINT);
    let mut cmd = command(&root, WAIT);
    cmd.env("BEAMCRAFT_GATE_TEST_SWAP_USED", "14G");
    // The kill beside the lint does not turn the lint into memory pressure.
    refused(cmd.output().unwrap(), "unsuccessful gate step: clippy");
    assert!(last_run(&t.0).contains("\"memory_pressure\":false"));
}

const CHECK: &[&str] = &["check", "--base", "HEAD"];
const WAIT: &[&str] = &["check", "--wait", "--base", "HEAD", "--no-quiet-window"];
const REFUSAL: &str = "gate profiles must write JUnit reports";
const DIR: &str = ".beamcraft-test-gate/queue";

#[test]
fn reservations_report_position_but_cannot_block_a_ready_check() {
    let t = Temp::new();
    let a = repo(&t.0, "alice");
    let b = repo(&t.0, "bob");
    let dir = t.0.join(DIR);
    assert!(queue(&a, "--list").contains("0 request"));
    assert!(!dir.exists());
    assert!(queue(&a, "").contains("position 0"));
    assert!(queue(&b, "--list").contains("alice (alice)  queued"));
    assert_eq!(json_files(&dir), 1);
    assert!(queue(&b, "").contains("position 1"));
    let log = refused(command(&b, WAIT).output().unwrap(), REFUSAL);
    assert!(log.contains("released the slot"));
    assert!(dir.join("runs.log").is_file());
    assert_eq!(json_files(&dir), 1);
    assert!(queue(&a, "--release").contains("left the queue"));
    assert_eq!(json_files(&dir), 0);
}

#[test]
fn early_refusals_do_not_create_a_queue() {
    let t = Temp::new();
    let root = repo(&t.0, "plain");
    fs::write(root.join("dirty"), "x").unwrap();
    for args in [CHECK, WAIT, &["check", "--staged-merge"]] {
        refused(
            command(&root, args).output().unwrap(),
            "untracked source files",
        );
    }
    assert!(!t.0.join(DIR).exists());
}

#[test]
fn automatic_queue_requires_both_an_ao_session_and_a_local_opt_in() {
    let t = Temp::new();
    let dir = t.0.join(DIR);
    let mut other = request("neighbour", 1);
    other.state = State::Ready;
    let head = place(&dir, &other, Duration::ZERO);
    let plain = repo(&t.0, "plain");
    for value in ["true", "false"] {
        let config = format!("beamcraft.gateQueue={value}");
        git(&t.0, &["clone", "-q", "--config", &config, "plain", value]);
    }
    let enabled = t.0.join("true");
    let disabled = t.0.join("false");
    let invalid = |root: &Path| {
        let mut c = command(root, CHECK);
        c.env("BEAMCRAFT_GATE_QUEUE_STALE_SECS", "invalid");
        c
    };
    for root in [&plain, &disabled, &enabled] {
        refused(invalid(root).output().unwrap(), REFUSAL);
    }
    for (root, id, ci) in [
        (&plain, "a", false),
        (&disabled, "a", false),
        (&enabled, "", false),
        (&enabled, "a", true),
    ] {
        let mut cmd = invalid(root);
        cmd.env("AO_SESSION_ID", id);
        if ci {
            cmd.env("GITHUB_ACTIONS", "true");
        }
        refused(cmd.output().unwrap(), REFUSAL);
    }
    assert!(head.exists() && !dir.join("queue.lock").exists());
    assert!(!dir.join("runs.log").exists());
    assert!(t.0.join(".beamcraft-test-gate/heavy.lock").exists());
    let explicit = invalid(&disabled).arg("--wait").output().unwrap();
    refused(explicit, "BEAMCRAFT_GATE_QUEUE_STALE_SECS");
    git(
        &enabled,
        &["worktree", "add", "-q", "--detach", "../linked", "HEAD"],
    );
    fs::write(enabled.join("dirty"), "x").unwrap();
    let mut sync = invalid(&enabled);
    sync.arg("--staged-merge").env("AO_SESSION_ID", "worker");
    refused(sync.output().unwrap(), "untracked source files");
    let mut auto = command(&t.0.join("linked"), CHECK);
    auto.arg("--no-quiet-window").env("AO_SESSION_ID", "worker");
    let mut child = auto.spawn().unwrap();
    positioned(&mut child, 1);
    assert_eq!(json_files(&dir), 2);
    fs::remove_file(head).unwrap();
    refused(child.wait_with_output().unwrap(), REFUSAL);
    assert_eq!(json_files(&dir), 0);
}

#[test]
fn parallel_joins_deduplicate_each_worktree_and_cancellation_advances_the_next() {
    let t = Temp::new();
    let roots = ["alice", "bob", "carol"].map(|label| repo(&t.0, label));
    let workers: Vec<_> = roots
        .iter()
        .cycle()
        .take(12)
        .map(|r| command(r, &["queue"]).spawn().unwrap())
        .collect();
    for mut p in workers {
        assert!(p.wait().unwrap().success());
    }
    let view = queue(&roots[0], "--list");
    assert!(view.contains("no queued gate running"));
    let ordered: Vec<_> = view
        .lines()
        .skip(1)
        .map(|l| t.0.join(l.split_whitespace().nth(1).unwrap()))
        .collect();
    assert_eq!(ordered.len(), 3);
    let wait = |r: &Path| command(r, &["queue", "--wait"]).spawn().unwrap();
    let mut b = wait(&ordered[1]);
    let mut c = wait(&ordered[2]);
    positioned(&mut b, 1);
    positioned(&mut c, 2);
    queue(&ordered[1], "--release");
    refused(b.wait_with_output().unwrap(), "request is gone");
    positioned(&mut c, 1);
    queue(&ordered[0], "--release");
    assert!(c.wait().unwrap().success());
    assert!(queue(&ordered[2], "--list").contains("position 0"));
    assert_eq!(json_files(&t.0.join(DIR)), 1);
}

#[test]
fn cancelling_a_ready_ticket_never_evicts_the_runner() {
    let t = Temp::new();
    let dir = t.0.join(DIR);
    let a = repo(&t.0, "alice");
    fs::create_dir_all(&dir).unwrap();
    let lock = File::create(dir.parent().unwrap().join("heavy.lock")).unwrap();
    lock.try_lock().unwrap();
    let owner = command(&a, WAIT).spawn().unwrap();
    until(|| {
        queue::listing(&dir, None, TTL)
            .unwrap()
            .contains("ready; wait")
    });
    let mut tickets = fs::read_dir(&dir).unwrap().flatten().map(|e| e.path());
    let ticket = tickets
        .find(|p| p.extension() == Some(OsStr::new("json")))
        .unwrap();
    let stamp = || fs::metadata(&ticket).unwrap().modified().unwrap();
    let before = stamp();
    refused(command(&a, WAIT).output().unwrap(), "already owns");
    until(|| stamp() != before);
    assert!(!a.join("target").exists());
    queue(&a, "--release");
    refused(owner.wait_with_output().unwrap(), "request is gone");
    // The release and the cancelled waiter leave their exits in the log, never a run.
    let log = fs::read_to_string(dir.join("runs.log")).unwrap();
    assert!(log.contains("\"exit\":\"released\""), "{log}");
    assert!(!log.contains("\"ok\""), "{log}");
    assert_eq!(json_files(&dir), 0);
}

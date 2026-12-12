// SPDX-License-Identifier: MPL-2.0
//! Queue order, holder liveness, stale release, the quiet window and the run log.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use beamcraft_test_gate::{local, process, queue, queue::Request, queue::Run, report::Scope};
use std::ffi::OsStr;
use std::fs::File;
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
        std::fs::create_dir(&root).unwrap();
        Self(root)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
#[ignore = "subprocess fixture, invoked explicitly by the stale-holder tests"]
fn queue_fixture() {
    match std::env::var("GATE_FIXTURE_ROLE").unwrap().as_str() {
        "exit" => {}
        "park" => {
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

fn fixture(role: &str) -> Command {
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args(["--ignored", "--exact", "queue_fixture", "--nocapture"])
        .env("GATE_FIXTURE_ROLE", role);
    cmd
}

/// A fixture process that parks and reports its pid.
fn parked(ready: &Path) -> (std::process::Child, u32) {
    let mut child = fixture("park")
        .env("GATE_FIXTURE_PID", ready)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let reported = std::fs::read_to_string(ready)
            .unwrap_or_default()
            .trim()
            .parse::<u32>()
            .ok();
        match reported {
            Some(pid) => return (child, pid),
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("fixture did not report its pid");
            }
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

fn image() -> String {
    std::env::current_exe()
        .unwrap()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

fn running(pid: u32) -> bool {
    matches!(process::lookup(pid), process::Presence::Running(_))
}

fn request(root: &str, created_ms: u64) -> Request {
    Request {
        root: root.into(),
        label: root.rsplit('/').next().unwrap().into(),
        created_ms,
        pid: None,
        image: None,
    }
}

/// Writes a request whose last heartbeat lies `age` in the past.
fn place(dir: &Path, request: &Request, age: Duration) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join(format!(
        "{}-{}.json",
        request.created_ms,
        request.pid.unwrap_or(1)
    ));
    std::fs::write(&path, serde_json::to_vec(request).unwrap()).unwrap();
    File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(SystemTime::now() - age)
        .unwrap();
    path
}

fn append(dir: &Path, gate_ms: u64, scope: Scope, ok: bool) {
    use std::io::Write;
    let run = Run {
        ended_ms: 0,
        label: "earlier".into(),
        scope,
        ok,
        held_ms: gate_ms,
        gate_ms: Some(gate_ms),
        slow: Vec::new(),
    };
    std::fs::create_dir_all(dir).unwrap();
    writeln!(
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("runs.log"))
            .unwrap(),
        "{}",
        serde_json::to_string(&run).unwrap()
    )
    .unwrap();
}

fn labels(dir: &Path) -> Vec<String> {
    queue::scan(dir, queue::DEFAULT_STALE)
        .unwrap()
        .into_iter()
        .map(|entry| entry.request.label)
        .collect()
}

fn json_files(dir: &Path) -> usize {
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| entry.path().extension().is_some_and(|e| e == "json"))
                .count()
        })
        .unwrap_or(0)
}

fn git(path: &Path, args: &[&str]) {
    assert!(
        Command::new("git")
            .current_dir(path)
            .args(args)
            .status()
            .unwrap()
            .success(),
        "git {args:?} failed"
    );
}

/// A committed repository the real gate can run in.
fn repo(path: &Path, branch: &str) {
    std::fs::create_dir(path).unwrap();
    git(path, &["init", "-q", "-b", branch]);
    git(path, &["config", "user.name", "Queue test"]);
    git(path, &["config", "user.email", "queue@example.invalid"]);
    std::fs::write(path.join("README.md"), "queue fixture\n").unwrap();
    std::fs::write(path.join(".gitignore"), "/target\n").unwrap();
    git(path, &["add", "."]);
    git(path, &["commit", "-q", "-m", "initial"]);
}

/// Runs the real gate command to completion.
fn gate(cwd: &Path, cache: &Path, args: &[&str]) -> std::process::Output {
    spawned(cwd, cache, args).wait_with_output().unwrap()
}

/// Starts the real gate command with piped output, to be observed while it waits.
fn spawned(cwd: &Path, cache: &Path, args: &[&str]) -> std::process::Child {
    Command::new(env!("CARGO_BIN_EXE_beamcraft-test-gate"))
        .current_dir(cwd)
        .args(args)
        .env("XDG_CACHE_HOME", cache)
        .env_remove("BEAMCRAFT_GATE_QUEUE_STALE_SECS")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

/// The command must have failed, naming `needle` in its stderr.
fn refused(output: &std::process::Output, needle: &str) {
    assert!(!output.status.success(), "{}", text(&output.stdout));
    let log = text(&output.stderr);
    assert!(log.contains(needle), "{log}");
}

/// The command must have succeeded; `needle` is in its stdout, or in its stderr when `stdout`
/// is `false`.
fn answered(output: &std::process::Output, stdout: bool, needle: &str) {
    assert!(output.status.success(), "{}", text(&output.stderr));
    let said = text(if stdout {
        &output.stdout
    } else {
        &output.stderr
    });
    assert!(said.contains(needle), "{said}");
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Waits until the queue holds `count` requests.
fn requests(dir: &Path, count: usize) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while json_files(dir) != count {
        assert!(
            Instant::now() < deadline,
            "the queue holds {} requests, expected {count}",
            json_files(dir)
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn requests_run_oldest_first_and_the_wait_is_estimated_from_the_run_log() {
    let temp = Temp::new();
    let dir = temp.0.join("queue");
    place(&dir, &request("/w/c", 3000), Duration::ZERO);
    place(&dir, &request("/w/a", 1000), Duration::ZERO);
    place(&dir, &request("/w/b", 2000), Duration::ZERO);
    assert_eq!(labels(&dir), ["a", "b", "c"]);
    let listed = queue::listing(&dir, Some("/w/a"), queue::DEFAULT_STALE).unwrap();
    assert!(listed.contains("gate queue: slot is yours"), "{listed}");
    let listed = queue::listing(&dir, Some("/w/c"), queue::DEFAULT_STALE).unwrap();
    assert!(
        listed.contains("gate queue: position 2, eta ~24m (12m per gate)"),
        "{listed}"
    );
    assert!(listed.contains("<- yours"), "{listed}");
    let listed = queue::listing(&dir, None, queue::DEFAULT_STALE).unwrap();
    assert!(
        listed.contains("gate queue: 3 request(s), 12m per gate"),
        "{listed}"
    );
    assert!(!listed.contains("<- yours"), "{listed}");
    // Three successful full gates of 10, 11 and 15 minutes put the median at 11 minutes; a
    // short CLI gate of another scope does not shorten the estimate.
    for gate_ms in [600_000, 660_000, 900_000] {
        append(&dir, gate_ms, Scope::Full, true);
    }
    append(&dir, 60_000, Scope::Cli, true);
    append(&dir, 60_000, Scope::Full, false);
    let listed = queue::listing(&dir, Some("/w/c"), queue::DEFAULT_STALE).unwrap();
    assert!(
        listed.contains("gate queue: position 2, eta ~22m (11m per gate)"),
        "{listed}"
    );
}

#[test]
fn a_fresh_holder_keeps_the_slot_while_a_stale_or_dead_one_is_released() {
    let temp = Temp::new();
    let dir = temp.0.join("queue");
    let fresh = place(
        &dir,
        &request("/w/fresh", 1000),
        queue::DEFAULT_STALE - Duration::from_secs(1),
    );
    let stale = place(
        &dir,
        &request("/w/stale", 2000),
        queue::DEFAULT_STALE + Duration::from_secs(1),
    );
    assert_eq!(labels(&dir), ["fresh"]);
    assert!(fresh.exists());
    assert!(!stale.exists());
    // A gate whose process has gone is released at once, whatever its heartbeat says.
    let mut exited = fixture("exit")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    exited.wait().unwrap();
    let mut dead = request("/w/dead", 500);
    dead.pid = Some(exited.id());
    dead.image = Some(image());
    let dead = place(&dir, &dead, Duration::ZERO);
    assert_eq!(labels(&dir), ["fresh"]);
    assert!(!dead.exists());
    // A live process of its own is no reason to release a request.
    let mut live = request("/w/live", 500);
    live.pid = Some(std::process::id());
    live.image = Some(image());
    let live = place(&dir, &live, Duration::ZERO);
    assert_eq!(labels(&dir), ["live", "fresh"]);
    assert!(live.exists());
}

#[test]
fn a_stale_gate_process_is_terminated_unless_the_pid_is_no_longer_its_own() {
    let temp = Temp::new();
    let dir = temp.0.join("queue");
    let (mut held, held_pid) = parked(&temp.0.join("held.pid"));
    let mut holder = request("/w/held", 1000);
    holder.pid = Some(held_pid);
    holder.image = Some(image());
    let held_path = place(&dir, &holder, queue::DEFAULT_STALE + Duration::from_secs(1));
    queue::scan(&dir, queue::DEFAULT_STALE).unwrap();
    held.wait().unwrap();
    assert!(!held_path.exists());
    assert!(
        process::lookup(held_pid) == process::Presence::Gone,
        "the stale holder survived"
    );
    // A pid recycled by another program is left alone.
    let (mut other, other_pid) = parked(&temp.0.join("other.pid"));
    let mut recycled = request("/w/recycled", 1000);
    recycled.pid = Some(other_pid);
    recycled.image = Some("another-program".into());
    let recycled = place(
        &dir,
        &recycled,
        queue::DEFAULT_STALE + Duration::from_secs(1),
    );
    // So is a process that a live request still names.
    let (mut named, named_pid) = parked(&temp.0.join("named.pid"));
    let mut gone = request("/w/gone", 2000);
    gone.pid = Some(named_pid);
    gone.image = Some(image());
    let gone = place(&dir, &gone, queue::DEFAULT_STALE + Duration::from_secs(1));
    let mut keeper = request("/w/keeper", 3000);
    keeper.pid = Some(named_pid);
    keeper.image = Some(image());
    place(&dir, &keeper, Duration::ZERO);
    queue::scan(&dir, queue::DEFAULT_STALE).unwrap();
    assert!(!recycled.exists() && !gone.exists());
    assert!(
        running(other_pid) && running(named_pid),
        "a process that is not the stale holder was terminated"
    );
    process::terminate(other_pid);
    other.wait().unwrap();
    process::terminate(named_pid);
    named.wait().unwrap();
}

#[test]
fn release_keeps_a_request_held_by_a_running_gate() {
    let temp = Temp::new();
    let dir = temp.0.join("queue");
    let (mut child, pid) = parked(&temp.0.join("pid"));
    let mut held = request("/w/me", 1000);
    held.pid = Some(pid);
    held.image = Some(image());
    let path = place(&dir, &held, Duration::ZERO);
    assert!(queue::release(&dir, "/w/me", queue::DEFAULT_STALE).is_err());
    assert!(path.exists());
    process::terminate(pid);
    child.wait().unwrap();
    queue::release(&dir, "/w/me", queue::DEFAULT_STALE).unwrap();
    assert!(!path.exists());
    // Leaving a queue that no longer holds the request is not an error.
    queue::release(&dir, "/w/me", queue::DEFAULT_STALE).unwrap();
    queue::release(&dir, "/w/nobody", queue::DEFAULT_STALE).unwrap();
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
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("notes.txt"), "not a request").unwrap();
    std::fs::write(dir.join("1-1.json"), "{not json").unwrap();
    std::fs::write(dir.join("2-2.json"), "{\"nonsense\":true}").unwrap();
    let good = place(&dir, &request("/w/good", 3000), Duration::ZERO);
    assert_eq!(labels(&dir), ["good"]);
    assert!(good.exists());
    assert!(dir.join("notes.txt").exists());
    assert!(!dir.join("1-1.json").exists() && !dir.join("2-2.json").exists());
    // A queue that was never created is empty rather than an error.
    assert!(
        queue::scan(&temp.0.join("absent"), queue::DEFAULT_STALE)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn only_a_reported_exit_releases_a_gate_at_once() {
    let request = request("/w/me", 1000);
    let stale = queue::DEFAULT_STALE;
    let silent = Some(stale + Duration::from_secs(1));
    let long_silent = |owner| queue::abandoned(Some(&request), silent, owner, stale);
    assert_eq!(
        long_silent(process::Presence::Unknown),
        Some(queue::Reason::Silent)
    );
    assert_eq!(
        long_silent(process::Presence::Running(image())),
        Some(queue::Reason::Silent)
    );
    assert_eq!(
        long_silent(process::Presence::Gone),
        Some(queue::Reason::Silent)
    );
    let fresh = |owner| queue::abandoned(Some(&request), Some(Duration::ZERO), owner, stale);
    assert_eq!(
        fresh(process::Presence::Unknown),
        None,
        "a failed lookup leaves the request to the heartbeat rule"
    );
    assert_eq!(fresh(process::Presence::Running(image())), None);
    assert_eq!(fresh(process::Presence::Gone), Some(queue::Reason::Exited));
    assert_eq!(
        queue::abandoned(
            None,
            Some(Duration::ZERO),
            process::Presence::Unknown,
            stale
        ),
        Some(queue::Reason::Unreadable)
    );
    assert_eq!(
        queue::abandoned(Some(&request), None, process::Presence::Unknown, stale),
        Some(queue::Reason::Unreadable)
    );
}

#[test]
fn a_holder_keeps_its_request_alive_logs_the_run_and_releases_the_slot() {
    let temp = Temp::new();
    let dir = temp.0.join("queue");
    let path = place(&dir, &request("/w/me", 1000), Duration::ZERO);
    let mut holder = queue::Holder::start(
        &dir,
        path.clone(),
        &request("/w/me", 1000),
        Scope::Full,
        Duration::from_millis(20),
    )
    .unwrap();
    File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(120))
        .unwrap();
    std::thread::sleep(Duration::from_millis(200));
    assert!(
        std::fs::metadata(&path).unwrap().modified().unwrap()
            > SystemTime::now() - Duration::from_secs(60),
        "the heartbeat did not touch the request"
    );
    let owned: Request = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(owned.pid, Some(std::process::id()));
    assert_eq!(owned.image, Some(image()));
    holder.record(Some(700_000), vec!["cli::slow::case 90s".into()], true);
    drop(holder);
    assert!(!path.exists());
    let run: Run = serde_json::from_str(
        std::fs::read_to_string(dir.join("runs.log"))
            .unwrap()
            .trim(),
    )
    .unwrap();
    assert!(run.ok);
    assert_eq!(run.gate_ms, Some(700_000));
    assert_eq!(run.scope, Scope::Full);
    // The logged gate now estimates the wait of whoever queues behind.
    place(&dir, &request("/w/ahead", 2000), Duration::ZERO);
    let next = place(&dir, &request("/w/next", 3000), Duration::ZERO);
    let listed = queue::listing(&dir, Some("/w/next"), queue::DEFAULT_STALE).unwrap();
    assert!(
        listed.contains("gate queue: position 1, eta ~11m (11m per gate)"),
        "{listed}"
    );
    // A gate that stops before it can record still leaves a failed line and releases its slot.
    drop(
        queue::Holder::start(
            &dir,
            next,
            &request("/w/next", 3000),
            Scope::Cli,
            Duration::from_secs(5),
        )
        .unwrap(),
    );
    let runs: Vec<Run> = std::fs::read_to_string(dir.join("runs.log"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(runs.len(), 2);
    assert!(!runs[1].ok);
    assert_eq!(runs[1].scope, Scope::Cli);
    assert_eq!(json_files(&dir), 1, "only the request ahead is left");
}

#[test]
fn the_quiet_window_needs_three_calm_probes_in_a_row() {
    let calm = (3.99, 4.99);
    let mut probes = [(4.0, 1.0), calm, calm, (1.0, 5.0), calm, calm, calm].into_iter();
    let mut pauses = Vec::new();
    queue::quiet_after(
        || Ok(probes.next().unwrap()),
        |pause| {
            pauses.push(pause);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(pauses, [Duration::from_secs(30); 6]);
    assert!(
        queue::quiet_after(|| beamcraft_test_gate::fail("no load average"), |_| Ok(())).is_err()
    );
    assert!(queue::quiet_after(|| Ok(calm), |_| beamcraft_test_gate::fail("cancelled")).is_err());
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
        held_ms: 1_500_000,
        gate_ms: Some(1_500_000),
        slow: vec!["cli::alpha::runs 118s".into()],
    };
    let norm = Some(Duration::from_secs(600));
    let warnings = queue::warnings(&run, norm);
    assert_eq!(warnings.len(), 2);
    assert!(
        warnings[0].contains("1 test(s) ran longer than 1m")
            && warnings[0].contains("cli::alpha::runs 118s"),
        "{}",
        warnings[0]
    );
    assert!(
        warnings[1].contains("25m against a 10m norm"),
        "{}",
        warnings[1]
    );
    assert_eq!(
        queue::warnings(&run, None).len(),
        1,
        "without earlier runs there is no norm to drift from"
    );
    run.gate_ms = Some(900_000);
    run.slow.clear();
    assert!(queue::warnings(&run, norm).is_empty());
}

#[test]
fn the_queue_command_answers_with_a_place_and_wait_returns_with_the_slot() {
    let temp = Temp::new();
    let cache = temp.0.join("cache");
    let dir = cache.join(".beamcraft-test-gate/queue");
    let a = temp.0.join("a");
    repo(&a, "feat/a");
    let b = temp.0.join("b");
    repo(&b, "feat/b");
    let head = place(&dir, &request("/w/a", 1000), Duration::ZERO);
    let listed = gate(&b, &cache, &["queue", "--list"]);
    answered(&listed, true, "  holding  a  ");
    assert_eq!(json_files(&dir), 1, "listing the queue joins nothing");
    let asked = gate(&b, &cache, &["queue"]);
    answered(
        &asked,
        true,
        "gate queue: position 1, eta ~12m (12m per gate); holding: a, heartbeat",
    );
    answered(&asked, true, "<- yours");
    gate(&b, &cache, &["queue", "--release"]);
    assert_eq!(json_files(&dir), 1);
    let mut waiting = spawned(&b, &cache, &["queue", "--wait"]);
    requests(&dir, 2);
    assert!(waiting.try_wait().unwrap().is_none());
    std::fs::remove_file(&head).unwrap();
    let woken = waiting.wait_with_output().unwrap();
    answered(&woken, true, "gate queue: slot is yours");
    answered(&woken, false, "gate queue: position 1, eta ~12m");
    let left = gate(&b, &cache, &["queue", "--release"]);
    assert!(left.status.success(), "{}", text(&left.stderr));
    assert_eq!(json_files(&dir), 0);
}

#[test]
fn a_queue_less_check_is_unchanged_and_refuses_while_others_are_queued() {
    let temp = Temp::new();
    let cache = temp.0.join("cache");
    let dir = cache.join(".beamcraft-test-gate/queue");
    let a = temp.0.join("a");
    repo(&a, "feat/a");
    let untracked = a.join("untracked.txt");
    std::fs::write(&untracked, "untracked").unwrap();
    refused(
        &gate(&a, &cache, &["check", "--scope", "full"]),
        "untracked source files",
    );
    assert!(!dir.exists(), "a gate without a queue must not create one");
    // The owner's no-PR sync never looks at the queue.
    let sync = gate(&a, &cache, &["check", "--scope", "full", "--staged-merge"]);
    refused(&sync, "untracked source files");
    std::fs::remove_file(&untracked).unwrap();
    place(&dir, &request("/w/neighbour", 1000), Duration::ZERO);
    let queued = gate(&a, &cache, &["check", "--scope", "full", "--base", "HEAD"]);
    refused(&queued, "1 gate(s) are queued ahead");
    assert!(!a.join("target").exists());
}

#[test]
fn check_wait_queues_behind_the_holder_and_runs_once_released() {
    let temp = Temp::new();
    let cache = temp.0.join("cache");
    let dir = cache.join(".beamcraft-test-gate/queue");
    let a = temp.0.join("a");
    repo(&a, "feat/a");
    let head = place(&dir, &request("/w/neighbour", 1000), Duration::ZERO);
    // A worktree that cannot run is refused at once and takes no place in the queue.
    let untracked = a.join("untracked.txt");
    std::fs::write(&untracked, "untracked").unwrap();
    let dirty = gate(
        &a,
        &cache,
        &["check", "--wait", "--scope", "full", "--base", "HEAD"],
    );
    refused(&dirty, "untracked source files");
    assert_eq!(json_files(&dir), 1, "a refused worktree takes no place");
    assert!(
        !dir.join("runs.log").exists(),
        "a refusal before the turn is not a run"
    );
    std::fs::remove_file(&untracked).unwrap();
    // A worktree that can run waits for its turn and then runs. Only the checks under the lock
    // see that its report directory cannot be created beneath a file.
    let blocker = a.join("target/blocker");
    std::fs::create_dir_all(blocker.parent().unwrap()).unwrap();
    std::fs::write(&blocker, "a file where a directory is needed").unwrap();
    let mut waiting = spawned(
        &a,
        &cache,
        &[
            "check",
            "--wait",
            "--scope",
            "full",
            "--base",
            "HEAD",
            "--no-quiet-window",
            "--report",
            "target/blocker/sub/report.json",
        ],
    );
    requests(&dir, 2);
    assert!(waiting.try_wait().unwrap().is_none());
    std::fs::remove_file(&head).unwrap();
    let done = waiting.wait_with_output().unwrap();
    refused(&done, "gate queue: position 1, eta ~12m");
    refused(&done, "gate queue: released the slot");
    assert_eq!(json_files(&dir), 0, "a finished gate releases its request");
    assert!(
        std::fs::read_to_string(dir.join("runs.log"))
            .unwrap()
            .contains("\"ok\":false")
    );
}

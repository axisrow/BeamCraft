// SPDX-License-Identifier: MPL-2.0
//! Queue order, holder liveness, stale release, the quiet window and the run log.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use beamcraft_test_gate::{local, queue, queue::Request, queue::Run, report::Scope};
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

fn request(root: &str, created_ms: u64) -> Request {
    Request {
        root: root.into(),
        label: root.rsplit('/').next().unwrap().into(),
        created_ms,
        pid: None,
        state: String::new(),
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

fn append(dir: &Path, held_ms: u64, scope: Scope, ok: bool) {
    use std::io::Write;
    let run = Run {
        ended_ms: 0,
        label: "earlier".into(),
        scope,
        ok,
        held_ms,
        gate_ms: Some(123_000),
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
    gate_command(cwd, cache, args).spawn().unwrap()
}

fn gate_command(cwd: &Path, cache: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_beamcraft-test-gate"));
    cmd.current_dir(cwd)
        .args(args)
        .env("XDG_CACHE_HOME", cache)
        .env_remove("BEAMCRAFT_GATE_QUEUE_STALE_SECS")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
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

fn positioned(child: &mut std::process::Child, position: usize) {
    use std::io::{BufRead, BufReader};
    let mut reader = BufReader::new(child.stderr.as_mut().unwrap());
    let mut line = String::new();
    while !line.contains(&format!("position {position}, eta ~")) {
        assert_ne!(reader.read_line(&mut line).unwrap(), 0, "{line}");
    }
}

fn wait_for(dir: &Path, needle: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let view = queue::listing(dir, None, queue::DEFAULT_STALE).unwrap();
        if view.contains(needle) {
            return view;
        }
        assert!(Instant::now() < deadline, "missing {needle}: {view}");
        std::thread::sleep(Duration::from_millis(25));
    }
}

#[test]
fn requests_run_oldest_first_and_the_wait_is_estimated_from_the_run_log() {
    let temp = Temp::new();
    let dir = temp.0.join("queue");
    place(&dir, &request("/w/c", 3000), Duration::ZERO);
    place(&dir, &request("/w/a", 1000), Duration::ZERO);
    place(&dir, &request("/w/b", 2000), Duration::ZERO);
    let ordered = queue::listing(&dir, None, queue::DEFAULT_STALE).unwrap();
    assert!(ordered.find("waiting  b").unwrap() < ordered.find("waiting  c").unwrap());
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
    for held_ms in [600_000, 660_000, 900_000] {
        append(&dir, held_ms, Scope::Full, true);
    }
    append(&dir, 60_000, Scope::Cli, true);
    append(&dir, 60_000, Scope::Full, false);
    let listed = queue::listing(&dir, Some("/w/c"), queue::DEFAULT_STALE).unwrap();
    assert!(
        listed.contains("gate queue: position 2, eta ~22m (11m per gate)"),
        "{listed}"
    );
    append(&dir, 1_200_000, Scope::Full, true);
    let listed = queue::listing(&dir, Some("/w/c"), queue::DEFAULT_STALE).unwrap();
    assert!(listed.contains("eta ~26m (13m per gate)"), "{listed}");
}

#[test]
fn listing_never_reaps_and_an_active_lease_survives_sleep() {
    let temp = Temp::new();
    let dir = temp.0.join("queue");
    let stale = queue::DEFAULT_STALE;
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
    let before = std::fs::metadata(&path).unwrap().modified().unwrap();
    let view = queue::listing(&dir, None, stale).unwrap();
    assert!(view.contains("(stale)") && expired.exists());
    assert_eq!(
        std::fs::metadata(&path).unwrap().modified().unwrap(),
        before
    );
    assert!(queue::release(&dir, "holder", stale).is_err());
    assert!(!expired.exists());
    assert!(path.exists());
    assert!(queue::Ticket::wait(&dir, "holder", &path, stale).is_err());
    drop(ticket);
    assert!(!path.exists());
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
    let ticket = queue::Ticket::wait(&dir, "next", &next, queue::DEFAULT_STALE).unwrap();
    assert!(!path.exists());
    ticket.reserve().unwrap();
    queue::release(&dir, "next", queue::DEFAULT_STALE).unwrap();
    assert!(!next.exists());
    place(&dir, &request("next", 3), Duration::ZERO);
    assert!(queue::Ticket::wait(&dir, "next", &next, queue::DEFAULT_STALE).is_err());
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
    let view = queue::listing(&dir, None, queue::DEFAULT_STALE).unwrap();
    assert!(view.contains("holding  good"));
    assert!(dir.join("1-1.json").exists());
    queue::release(&dir, "absent", queue::DEFAULT_STALE).unwrap();
    assert!(good.exists());
    assert!(dir.join("notes.txt").exists());
    assert!(!dir.join("1-1.json").exists() && !dir.join("2-2.json").exists());
    // A queue that was never created is empty rather than an error.
    let absent = temp.0.join("absent");
    assert!(
        queue::listing(&absent, None, queue::DEFAULT_STALE)
            .unwrap()
            .contains("0 request")
    );
    assert!(!absent.exists());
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
    positioned(&mut waiting, 1);
    assert!(waiting.try_wait().unwrap().is_none());
    std::fs::remove_file(&head).unwrap();
    let woken = waiting.wait_with_output().unwrap();
    answered(&woken, true, "gate queue: slot is yours");
    let left = gate(&b, &cache, &["queue", "--release"]);
    assert!(left.status.success(), "{}", text(&left.stderr));
    assert_eq!(json_files(&dir), 0);
}

#[test]
fn early_refusals_do_not_create_a_queue() {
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
    assert!(!dir.exists());
}

#[test]
fn automatic_queue_requires_both_an_ao_session_and_a_local_opt_in() {
    let temp = Temp::new();
    let cache = temp.0.join("cache");
    let dir = cache.join(".beamcraft-test-gate/queue");
    let head = place(&dir, &request("/w/neighbour", 1), Duration::ZERO);
    let plain = temp.0.join("plain");
    repo(&plain, "plain");
    // Reject deterministically after admission and the heavy lock, before any builds.
    std::fs::create_dir(plain.join(".config")).unwrap();
    std::fs::write(plain.join(".config/nextest.toml"), "").unwrap();
    git(&plain, &["add", "-f", ".config/nextest.toml"]);
    git(&plain, &["commit", "-qm", "test configuration"]);
    for value in ["true", "false"] {
        git(
            &temp.0,
            &[
                "clone",
                "-q",
                "--config",
                &format!("beamcraft.gateQueue={value}"),
                "plain",
                value,
            ],
        );
    }
    let enabled = temp.0.join("true");
    let disabled = temp.0.join("false");
    let args = ["check", "--base", "HEAD"];
    let command = |root: &Path| {
        let mut cmd = gate_command(root, &cache, &args);
        cmd.env_remove("GITHUB_ACTIONS").env_remove("AO_SESSION_ID");
        cmd
    };
    for (root, session, ci) in [
        (&plain, None, false),
        (&disabled, None, false),
        (&enabled, None, false),
        (&plain, Some("worker"), false),
        (&disabled, Some("worker"), false),
        (&enabled, Some(""), false),
        (&enabled, Some("worker"), true),
    ] {
        let mut cmd = command(root);
        if let Some(id) = session {
            cmd.env("AO_SESSION_ID", id);
        }
        if ci {
            cmd.env("GITHUB_ACTIONS", "true");
        }
        let result = cmd
            .env("BEAMCRAFT_GATE_QUEUE_STALE_SECS", "invalid")
            .output()
            .unwrap();
        refused(&result, "gate profiles must write JUnit reports");
        assert!(!text(&result.stderr).contains("gate queue"));
    }
    assert!(head.exists() && !dir.join("queue.lock").exists());
    assert!(!dir.join("runs.log").exists());
    assert!(cache.join(".beamcraft-test-gate/heavy.lock").exists());
    // A linked worktree inherits its clone's opt-in; a one-off command still works elsewhere.
    git(
        &enabled,
        &["worktree", "add", "-q", "--detach", "../linked", "HEAD"],
    );
    let linked = temp.0.join("linked");
    let explicit = command(&disabled)
        .arg("--wait")
        .env("BEAMCRAFT_GATE_QUEUE_STALE_SECS", "invalid")
        .output()
        .unwrap();
    refused(&explicit, "BEAMCRAFT_GATE_QUEUE_STALE_SECS");
    std::fs::write(enabled.join("untracked.txt"), "untracked").unwrap();
    let sync = command(&enabled)
        .env("AO_SESSION_ID", "worker")
        .env("BEAMCRAFT_GATE_QUEUE_STALE_SECS", "invalid")
        .arg("--staged-merge")
        .output()
        .unwrap();
    refused(&sync, "untracked source files");
    let mut waiting = command(&linked)
        .arg("--no-quiet-window")
        .env("AO_SESSION_ID", "worker")
        .spawn()
        .unwrap();
    positioned(&mut waiting, 1);
    assert_eq!(json_files(&dir), 2);
    std::fs::remove_file(head).unwrap();
    let result = waiting.wait_with_output().unwrap();
    refused(&result, "gate profiles must write JUnit reports");
    refused(&result, "released the slot");
    assert_eq!(json_files(&dir), 0);
    assert!(dir.join("runs.log").exists());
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
    positioned(&mut waiting, 1);
    assert!(waiting.try_wait().unwrap().is_none());
    std::fs::remove_file(&head).unwrap();
    let done = waiting.wait_with_output().unwrap();
    refused(&done, "gate queue: released the slot");
    assert_eq!(json_files(&dir), 0, "a finished gate releases its request");
    assert!(
        std::fs::read_to_string(dir.join("runs.log"))
            .unwrap()
            .contains("\"ok\":false")
    );
}

#[test]
fn parallel_joins_deduplicate_each_worktree_and_cancellation_advances_the_next() {
    let temp = Temp::new();
    let cache = temp.0.join("cache");
    let dir = cache.join(".beamcraft-test-gate/queue");
    let roots = ["alice", "bob", "carol"].map(|label| {
        let path = temp.0.join(label);
        repo(&path, label);
        path
    });
    let workers: Vec<_> = roots
        .iter()
        .cycle()
        .take(12)
        .map(|root| spawned(root, &cache, &["queue"]))
        .collect();
    for worker in workers {
        assert!(worker.wait_with_output().unwrap().status.success());
    }
    assert_eq!(json_files(&dir), 3);
    let view = queue::listing(&dir, None, queue::DEFAULT_STALE).unwrap();
    assert_eq!(view.matches("  holding  ").count(), 1, "{view}");
    let ordered: Vec<_> = view
        .lines()
        .skip(1)
        .map(|line| temp.0.join(line.split_whitespace().nth(1).unwrap()))
        .collect();
    let mut b = spawned(&ordered[1], &cache, &["queue", "--wait"]);
    let mut c = spawned(&ordered[2], &cache, &["queue", "--wait"]);
    positioned(&mut b, 1);
    positioned(&mut c, 2);
    answered(
        &gate(&ordered[1], &cache, &["queue", "--release"]),
        true,
        "left the queue",
    );
    refused(&b.wait_with_output().unwrap(), "request is gone");
    positioned(&mut c, 1);
    answered(
        &gate(&ordered[0], &cache, &["queue", "--release"]),
        true,
        "left the queue",
    );
    answered(&c.wait_with_output().unwrap(), true, "slot is yours");
    assert_eq!(json_files(&dir), 1);
}

#[test]
fn only_the_owner_waits_for_the_lock_and_renews_the_heartbeat() {
    let temp = Temp::new();
    let cache = temp.0.join("cache");
    let dir = cache.join(".beamcraft-test-gate/queue");
    let a = temp.0.join("a");
    repo(&a, "feat/a");
    std::fs::create_dir_all(&dir).unwrap();
    let lock = File::create(dir.parent().unwrap().join("heavy.lock")).unwrap();
    lock.try_lock().unwrap();
    let args = ["check", "--wait", "--base", "HEAD", "--no-quiet-window"];
    let owner = spawned(&a, &cache, &args);
    wait_for(&dir, "waiting for lock pid");
    let ticket = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|e| e == "json"))
        .unwrap();
    let stamp = || std::fs::metadata(&ticket).unwrap().modified().unwrap();
    let before = stamp();
    refused(&gate(&a, &cache, &args), "already owns");
    refused(&gate(&a, &cache, &["queue", "--release"]), "owns this slot");
    let deadline = Instant::now() + Duration::from_secs(20);
    while stamp() == before {
        assert!(
            Instant::now() < deadline,
            "no heartbeat while waiting for heavy.lock"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(!a.join("target").exists());
    drop(lock);
    // This tiny repo has no nextest profile, so it stops before doing any builds.
    let result = owner.wait_with_output().unwrap();
    refused(&result, "released the slot");
    assert_eq!(json_files(&dir), 0);
}

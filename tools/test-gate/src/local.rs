// SPDX-License-Identifier: MPL-2.0
//! Real Cargo/nextest stages, fresh inventories and exact-source verification.

mod reuse;
pub(crate) use reuse::environment;

use crate::{
    Result, capture, fail, git, process, queue, read,
    report::{self, NEXTEST_VERSION, Os, Report, Scope, Stage, oid},
};
// Only the macOS probe answers quietly; elsewhere the import would sit unused.
#[cfg(target_os = "macos")]
use crate::capture_quiet;
use crate::evidence;
use quick_xml::{Reader, events::Event};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const BUILD_LIMIT: Duration = Duration::from_secs(2700);
const DOC_LIMIT: Duration = Duration::from_secs(120);

/// Options for a final local gate. No arbitrary test filters or platform overrides are accepted.
pub struct Options {
    /// Explicit selection, or automatic from the final source snapshot.
    pub scope: Option<Scope>,
    /// Integration base ref.
    pub base: String,
    /// Explicit CLI/UI contract assertion.
    pub reason: Option<String>,
    /// Optional output report path.
    pub report: Option<PathBuf>,
    /// The existing sync's staged, uncommitted merge rather than an ordinary clean HEAD.
    pub staged_merge: bool,
    /// Join the shared gate queue and wait for this worktree's turn before the gate.
    pub wait: bool,
    /// Require the shared quiet window before attempting to take the gate lock.
    pub quiet_window: bool,
    /// Refuse before any stage while the machine is over an admission ceiling: the guard of a
    /// gate outside the queue, the no-PR sync gate included.
    pub guard: bool,
}

/// Source identity before and after a gate.
#[derive(Debug, PartialEq, Eq)]
pub struct Snapshot {
    /// HEAD at verification start.
    pub commit: String,
    /// Exact content tree.
    pub tree: String,
    /// Optional pending upstream parent.
    pub merge_parent: Option<String>,
}

/// Captures clean source, or a staged merge with neither unstaged nor untracked source changes.
pub fn snapshot(root: &Path, staged: bool) -> Result<Snapshot> {
    let commit = git(root, &["rev-parse", "--verify", "HEAD^{commit}"])?;
    if !git(root, &["ls-files", "--others", "--exclude-standard", "-z"])?.is_empty() {
        return fail("untracked source files: commit or remove them before a final gate");
    }
    let (tree, merge_parent) = if staged {
        git(root, &["diff", "--quiet"])?;
        let parent = git(root, &["rev-parse", "--verify", "MERGE_HEAD"])?;
        if !oid(&parent) {
            return fail("sync gate requires exactly one pending merge parent");
        }
        (git(root, &["write-tree"])?, Some(parent))
    } else {
        if !git(root, &["status", "--porcelain=v1", "--untracked-files=all"])?.is_empty() {
            return fail(
                "final gate requires committed, clean source; iteration commands remain available",
            );
        }
        (git(root, &["rev-parse", "HEAD^{tree}"])?, None)
    };
    Ok(Snapshot {
        commit,
        tree,
        merge_parent,
    })
}

/// Returns both old and new paths of changes; a leading status protects initial
/// whitespace in the first filename from the command reader's trim.
pub fn changed_paths(root: &Path, base: &str, head: &str) -> Result<Vec<String>> {
    if !oid(base) || !oid(head) {
        return fail("scope comparison requires object IDs");
    }
    let text = git(
        root,
        &[
            "diff",
            "--name-status",
            "--no-ext-diff",
            "--ignore-submodules=none",
            "--no-renames",
            "-z",
            base,
            head,
            "--",
        ],
    )?;
    let mut fields = text.split_terminator('\0');
    let mut paths = Vec::new();
    while let Some(status) = fields.next() {
        if !matches!(status, "A" | "M" | "D") {
            return fail("ambiguous change type");
        }
        paths.push(fields.next().ok_or("missing change path")?.to_owned());
    }
    Ok(paths)
}

pub(crate) fn scope_for(
    root: &Path,
    base: &str,
    head: &str,
    assertion: Option<&str>,
) -> (Scope, &'static str) {
    match changed_paths(root, base, head) {
        Ok(paths) => report::selection(paths.iter().map(String::as_str), assertion),
        Err(_) => (
            Scope::Full,
            "cannot establish the complete application diff",
        ),
    }
}

fn build_target(root: &Path) -> PathBuf {
    let base = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("target"));
    let base = if base.is_absolute() {
        base
    } else {
        root.join(base)
    };
    // Keep Cargo's running `cargo run` wrapper outside the artifacts it rebuilds.
    // The final `target` component also preserves archive paths on another runner.
    base.join("test-gate/target")
}

/// Parses `BEAMCRAFT_GATE_MAX_JOBS`. An absent or empty value keeps Cargo's and nextest's own
/// defaults; anything else must be a positive integer, so a mistyped ceiling stops the gate
/// instead of silently lifting it.
pub fn max_jobs(value: Option<&OsStr>) -> Result<Option<u32>> {
    let Some(text) = value.filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    match text.to_string_lossy().parse::<u32>() {
        Ok(jobs) if jobs > 0 => Ok(Some(jobs)),
        _ => fail(format!(
            "BEAMCRAFT_GATE_MAX_JOBS must be a positive integer, not {text:?}"
        )),
    }
}

/// Parses a Low Power Mode probe response: `Some(true)` only for an explicit "on".
/// The sysctl form answers with a bare `0`/`1`; `pmset -g` prints a
/// `lowpowermode <0|1>` settings line. Anything unreadable means the probe cannot
/// tell, which never refuses a gate. macOS compiles it for its probe; other
/// platforms compile it only into unit-test builds, where its tests call it.
#[cfg(any(target_os = "macos", test))]
fn low_power_on(response: &str) -> Option<bool> {
    match response.trim() {
        "0" => Some(false),
        "1" => Some(true),
        _ => response.lines().find_map(|line| {
            let mut parts = line.split_whitespace();
            (parts.next() == Some("lowpowermode")).then(|| parts.next() == Some("1"))
        }),
    }
}

/// Whether this macOS machine reports Low Power Mode, which roughly doubles test
/// wall time and kills a run at the global budget with most tests never started.
/// The sysctl OID exists on older releases; macOS 26 answers only through `pmset`.
/// A missing OID or an unreadable probe is not evidence of throttling. Both probes
/// fail quietly: a missing OID is an answer, not a diagnostic for the gate output.
#[cfg(target_os = "macos")]
fn throttled() -> bool {
    if let Ok(value) = capture_quiet(Command::new("sysctl").args(["-n", "kern.lowpowermode"])) {
        return low_power_on(&value).unwrap_or(false);
    }
    if let Ok(settings) = capture_quiet(Command::new("pmset").arg("-g")) {
        return low_power_on(&settings).unwrap_or(false);
    }
    false
}

/// Other platforms have not shown the throttled-budget failure; follow up only if
/// it is ever observed there.
#[cfg(not(target_os = "macos"))]
fn throttled() -> bool {
    false
}

/// Refuses a recorded gate on a machine that cannot meet the fixed execution
/// budgets, before the first stage runs ([issue #838](https://github.com/axisrow/BeamCraft/issues/838)):
/// a throttled run used to die at the global budget after ten wasted minutes.
/// Asked before queueing and again under the lock after a queue wait, so the
/// verdict always reflects the machine that would actually run the tests.
/// `BEAMCRAFT_GATE_TEST_THROTTLED` simulates the refusal in the runner's
/// conformance fixtures; it can only add a refusal, never mask a real probe.
pub(crate) fn refuse_throttled_machine() -> Result<()> {
    if throttled() || std::env::var_os("BEAMCRAFT_GATE_TEST_THROTTLED").is_some() {
        return fail(
            "machine appears throttled (macOS Low Power Mode is on); record the gate on normal power",
        );
    }
    Ok(())
}

/// Puts a child below interactive work while it keeps every core. macOS schedules by QoS class
/// and barely reacts to `nice`, so there the child is clamped to utility QoS; children inherit
/// the setting.
#[cfg(target_os = "macos")]
const SCHEDULER: (&str, &[&str]) = ("taskpolicy", &["-c", "utility"]);
/// The counterpart on other Unix systems: niceness 10.
#[cfg(all(unix, not(target_os = "macos")))]
const SCHEDULER: (&str, &[&str]) = ("nice", &["-n", "10"]);

// `cargo run` exports the gate's package metadata. Nested Cargo supplies each
// crate's own values, but also fingerprints the inherited CARGO_PKG_VERSION
// for ifc-lite-processing's rerun-if-env-changed directive. Leaking it makes
// switching launchers rebuild IFC and its dependents in an unchanged tree.
fn launcher_metadata(name: &str) -> bool {
    name.starts_with("CARGO_PKG_") || name.starts_with("CARGO_MANIFEST_")
}

/// Cargo for the selected checkout: below interactive priority, with the gate's fixed build
/// settings and, when `jobs` is set, that ceiling on its build jobs.
pub fn cargo(root: &Path, jobs: Option<u32>) -> Command {
    #[cfg(unix)]
    let mut command = {
        let (launcher, policy) = SCHEDULER;
        let mut command = Command::new(launcher);
        command.args(policy).arg("cargo");
        command
    };
    #[cfg(not(unix))]
    let mut command = Command::new("cargo");
    for (name, _) in std::env::vars_os() {
        if launcher_metadata(&name.to_string_lossy()) {
            command.env_remove(name);
        }
    }
    // Match CI's compact test artifacts without disabling runtime assertions.
    command
        .current_dir(root)
        .env("CARGO_TARGET_DIR", build_target(root))
        .env("CARGO_PROFILE_TEST_DEBUG", "0")
        .env("CARGO_PROFILE_TEST_DEBUG_ASSERTIONS", "true")
        .env("CARGO_PROFILE_TEST_OVERFLOW_CHECKS", "true")
        .env("CARGO_INCREMENTAL", "0");
    if let Some(jobs) = jobs {
        command.env("CARGO_BUILD_JOBS", jobs.to_string());
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // BELOW_NORMAL_PRIORITY_CLASS, the Windows counterpart of the Unix settings above.
        command.creation_flags(0x0000_4000);
    }
    command
}

pub(crate) fn config(root: &Path, output: &Path) -> Result<PathBuf> {
    let original = read(&root.join(".config/nextest.toml"))?;
    if !original.contains("path = \"junit.xml\"") {
        return fail("gate profiles must write JUnit reports");
    }
    let junit = serde_json::to_string(&output.join("junit.xml").to_string_lossy())?;
    let path = output.join("nextest.toml");
    std::fs::write(
        &path,
        original.replace("path = \"junit.xml\"", &format!("path = {junit}")),
    )?;
    Ok(path)
}

/// nextest through [`cargo`]. Only `run` takes the test-thread ceiling: nextest keeps its own
/// thread count, independent of Cargo's build jobs.
pub fn nextest(
    root: &Path,
    action: &str,
    profile: &str,
    config: &Path,
    jobs: Option<u32>,
) -> Command {
    let mut command = cargo(root, jobs);
    command
        .args([
            "nextest",
            action,
            "--profile",
            profile,
            "--user-config-file",
            "none",
            "--config-file",
        ])
        .arg(config)
        .arg("--ignore-default-filter");
    if let (Some(jobs), "run") = (jobs, action) {
        command.args(["-j", &jobs.to_string()]);
    }
    command
}

pub(crate) fn stage(name: &str, command: &mut Command, output: &Path, limit: Duration) -> Stage {
    supervised(name, command, output, limit, None)
}

// A gate ceiling applies to builds and tests. The dispatcher can additionally
// restrict just the expensive compiler jobs. Take the smaller positive bound
// at launch, preserving nextest's independent test-thread argument.
fn limit_build(command: &mut Command, inherited: Option<&OsStr>) {
    let requested = command
        .get_envs()
        .find(|(k, _)| *k == "CARGO_BUILD_JOBS")
        .and_then(|(_, v)| v);
    if let (Ok(Some(build)), Ok(Some(gate))) = (max_jobs(inherited), max_jobs(requested))
        && build < gate
    {
        command.env("CARGO_BUILD_JOBS", build.to_string());
    }
}

#[test]
fn a_build_ceiling_never_raises_the_gate_limit_or_reduces_test_threads() {
    for (inherited, expected) in [("1", "1"), ("2", "2"), ("12", "6")] {
        let mut run = nextest(
            Path::new("."),
            "run",
            "gate-full",
            Path::new("config"),
            Some(6),
        );
        limit_build(&mut run, Some(OsStr::new(inherited)));
        assert!(
            run.get_envs().any(
                |(key, value)| key == "CARGO_BUILD_JOBS" && value == Some(OsStr::new(expected))
            )
        );
        assert_eq!(run.get_args().last(), Some(OsStr::new("6")));
    }
}

// Keep OS scratch space separate from settings, the Cargo target and evidence.
// PIDs repeat. Some subprocesses leave data behind even on a normal exit.
// A TempDir owns only the path atomically allocated for this invocation.
pub(crate) fn test_scratch(command: &mut Command) -> Result<tempfile::TempDir> {
    let mut builder = tempfile::Builder::new();
    builder.prefix("bc-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let scratch = builder.tempdir()?;
    for name in ["TMPDIR", "TMP", "TEMP"] {
        command.env(name, scratch.path());
    }
    Ok(scratch)
}

fn supervised(
    name: &str,
    command: &mut Command,
    output: &Path,
    limit: Duration,
    guard: Option<&process::Gate<'_>>,
) -> Stage {
    limit_build(command, std::env::var_os("CARGO_BUILD_JOBS").as_deref());
    // Every run owns a new report directory. A test inheriting the caller's
    // directory could read real user settings or another worktree's fixtures.
    let scratch = if matches!(name, "tests" | "doctests") {
        command
            .env("BEAMCRAFT_CONFIG_DIR", output.join("test-config"))
            .env("BEAMCRAFT_GATE_REQUIRE_GPU", "1")
            .env_remove("BEAMCRAFT_THEME");
        test_scratch(command).map(Some)
    } else {
        Ok(None)
    };
    match scratch.and_then(|_dir| process::run_with(name, command, output, limit, guard)) {
        Ok(result) => result,
        Err(error) => {
            eprintln!("gate: {name}: {error}");
            Stage {
                name: name.into(),
                exit_code: 1,
                elapsed_ms: 0,
                timed_out: false,
            }
        }
    }
}

/// Recognizes cargo's refusal to run doctests for a selection without any library target:
/// such a selection holds no doctests at all, so the doctest step passes vacuously.
pub fn no_library_targets(stderr: &str) -> bool {
    stderr.contains("no library targets found in package")
}

fn not_run(name: &str) -> Stage {
    Stage {
        name: name.into(),
        exit_code: 1,
        elapsed_ms: 0,
        timed_out: false,
    }
}

const UI_BINARIES: [&str; 2] = ["beamcraft", "beamcraft-usd-worker"];

// UI acceptance executes both siblings. Build them, not their test targets.
fn ui_binaries(
    root: &Path,
    output: &Path,
    jobs: Option<u32>,
    guard: Option<&process::Gate<'_>>,
) -> Stage {
    let mut build = cargo(root, jobs);
    build
        .args(["build", "--locked", "--profile", "test"])
        .args(Scope::Cli.cargo_args());
    for binary in UI_BINARIES {
        build.args(["--bin", binary]);
    }
    supervised("ui-binaries", &mut build, output, BUILD_LIMIT, guard)
}

fn doctests(
    root: &Path,
    output: &Path,
    scope: Scope,
    jobs: Option<u32>,
    guard: Option<&process::Gate<'_>>,
) -> Stage {
    let mut docs = supervised(
        "doctests",
        cargo(root, jobs)
            .arg("test")
            .args(scope.cargo_args())
            .args(["--doc", "--locked", "--no-fail-fast"]),
        output,
        DOC_LIMIT,
        guard,
    );
    // The bin-only CLI and worker have no doctests. Keep Cargo's refusal in the log.
    if scope == Scope::Cli
        && docs.exit_code != 0
        && !docs.timed_out
        && read(&output.join("doctests.stderr.log")).is_ok_and(|text| no_library_targets(&text))
    {
        eprintln!("gate: doctests: the selection has no library targets; no doctests to run");
        docs.exit_code = 0;
    }
    docs
}

/// Counts the exact runnable tests selected by the nextest list JSON, not a log-line heuristic.
pub fn inventory(text: &str) -> Result<u64> {
    let cases = evidence::inventory(text)?;
    if cases.is_empty() {
        return fail("the gate selected zero runnable tests");
    }
    Ok(cases.len() as u64)
}

/// Validated execution counts and runner-only time from a complete JUnit report.
pub struct TestResult {
    /// Actually executed cases, excluding explicitly skipped cases.
    pub executed: u64,
    /// Runner execution duration, without Cargo/build/archive overhead.
    pub elapsed_ms: u64,
    /// Whether every executed case passed.
    pub passed: bool,
    /// Number of failures and errors declared by the root element.
    pub failed: u64,
}

/// Reads fresh JUnit output and rejects incomplete XML or inconsistent testcase counts.
pub fn junit(text: &str) -> Result<TestResult> {
    let mut reader = Reader::from_str(text);
    let mut root = None;
    let mut entries = 0_u64;
    let mut closed = false;
    loop {
        match reader.read_event()? {
            Event::Start(e) if e.name().as_ref() == b"testsuites" => {
                if root.is_some() {
                    return fail("repeated JUnit root");
                }
                let mut tests = None;
                let mut skipped = None;
                let mut errors = None;
                let mut failures = None;
                let mut time = None;
                for attr in e.attributes() {
                    let a = attr?;
                    let value = std::str::from_utf8(a.value.as_ref())?;
                    match a.key.as_ref() {
                        b"tests" => tests = Some(value.parse::<u64>()?),
                        b"skipped" => skipped = Some(value.parse::<u64>()?),
                        b"errors" => errors = Some(value.parse::<u64>()?),
                        b"failures" => failures = Some(value.parse::<u64>()?),
                        b"time" => time = Some(Duration::try_from_secs_f64(value.parse()?)?),
                        _ => {}
                    }
                }
                root = Some((
                    tests.ok_or("missing test count")?,
                    skipped.ok_or("missing skip count")?,
                    errors.ok_or("missing error count")?,
                    failures.ok_or("missing failure count")?,
                    time.ok_or("missing runtime")?,
                ));
            }
            Event::Start(e) | Event::Empty(e) if e.name().as_ref() == b"testcase" => {
                entries = entries.checked_add(1).ok_or("too many JUnit cases")?;
            }
            Event::End(e) if e.name().as_ref() == b"testsuites" => closed = true,
            Event::Eof => break,
            _ => {}
        }
    }
    let (tests, skipped, errors, failures, time) = root.ok_or("missing JUnit root")?;
    if !closed || tests != entries {
        return fail("incomplete JUnit report");
    }
    Ok(TestResult {
        executed: tests.checked_sub(skipped).ok_or("invalid skipped count")?,
        elapsed_ms: u64::try_from(time.as_millis())?,
        passed: errors == 0 && failures == 0,
        failed: errors
            .checked_add(failures)
            .ok_or("invalid failure count")?,
    })
}

/// Tests slower than `limit` in a JUnit report, slowest first, each as `name 118s`.
pub fn slow_tests(text: &str, limit: Duration) -> Result<Vec<String>> {
    let mut reader = Reader::from_str(text);
    let mut slow = Vec::new();
    loop {
        match reader.read_event()? {
            Event::Start(e) | Event::Empty(e) if e.name().as_ref() == b"testcase" => {
                let (mut name, mut class, mut time) = (None, None, 0.0);
                let normalize = |attr: quick_xml::events::attributes::Attribute<'_>| {
                    attr.normalized_value(quick_xml::XmlVersion::Implicit1_0)
                        .map(|value| value.into_owned())
                };
                for attr in e.attributes() {
                    let attr = attr?;
                    match attr.key.as_ref() {
                        b"name" => name = Some(normalize(attr)?),
                        b"classname" => class = Some(normalize(attr)?),
                        b"time" => time = normalize(attr)?.parse::<f64>()?,
                        _ => {}
                    }
                }
                let elapsed = Duration::try_from_secs_f64(time)?;
                if elapsed > limit {
                    let name = match class {
                        Some(class) => format!("{class}::{}", name.unwrap_or_default()),
                        None => name.unwrap_or_default(),
                    };
                    slow.push((elapsed, format!("{name} {}s", elapsed.as_secs())));
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    slow.sort_by_key(|(elapsed, _)| std::cmp::Reverse(*elapsed));
    Ok(slow.into_iter().map(|(_, name)| name).collect())
}

/// What nextest writes when it, or the kernel for it, ended a test process: the kill at the
/// global timeout, SIGTERM first and SIGKILL once the grace period is over, and a kill for want
/// of memory. A crash of the change wears the same `test abort` type with its own signal.
const ENDED: [&[u8]; 2] = [b"signal 15 (SIGTERM)", b"signal 9 (SIGKILL)"];

/// Counts the cases nextest killed at a budget and those that failed on their own. A kill is
/// `test timeout`, or `test abort` ending in SIGTERM or SIGKILL. An abort by any other signal,
/// a panic or a test that could not start is a failure of the change, whatever the machine was
/// doing. A gate whose tests were only killed says nothing about the change it ran (issue #870).
pub fn budget_kills(text: &str) -> Result<(u64, u64)> {
    let mut reader = Reader::from_str(text);
    let (mut killed, mut failed) = (0_u64, 0_u64);
    loop {
        match reader.read_event()? {
            Event::Start(e) | Event::Empty(e) if e.name().as_ref() == b"failure" => {
                let (mut kind, mut ended) = (Vec::new(), false);
                for attr in e.attributes().flatten() {
                    match attr.key.as_ref() {
                        b"type" => kind = attr.value.into_owned(),
                        b"message" => {
                            ended = ENDED
                                .iter()
                                .any(|mark| attr.value.windows(mark.len()).any(|w| w == *mark))
                        }
                        _ => {}
                    }
                }
                let kill = match kind.as_slice() {
                    b"test timeout" => true,
                    b"test abort" => ended,
                    _ => false,
                };
                if kill {
                    killed += 1;
                } else {
                    failed += 1;
                }
            }
            Event::Start(e) | Event::Empty(e) if e.name().as_ref() == b"error" => failed += 1,
            Event::Eof => break,
            _ => {}
        }
    }
    Ok((killed, failed))
}

pub(crate) fn finish_tests(step: &mut Stage, output: &Path, expected: u64, budget_ms: u64) -> u64 {
    match evidence::verify(output) {
        Ok(result) => {
            step.elapsed_ms = result.elapsed_ms;
            if (!result.passed
                || expected == 0
                || result.executed != expected
                || result.elapsed_ms > budget_ms)
                && step.exit_code == 0
            {
                step.exit_code = 1;
            }
            result.executed
        }
        Err(error) => {
            eprintln!("gate: missing/incomplete test evidence: {error}");
            if step.exit_code == 0 {
                step.exit_code = 1;
            }
            0
        }
    }
}

/// Executes and records the full local gate, retaining failed reports for diagnosis. A gate in
/// the shared queue holds its slot for the run and leaves a line in the queue's run log; without
/// a queue, and for the owner's no-PR sync, the gate is exactly what it always was.
/// The child inherits its supervisor's stdout; only the runner returns a path.
pub fn check(
    root: &Path,
    options: Options,
    ticket_path: Option<PathBuf>,
) -> Result<Option<PathBuf>> {
    let jobs = max_jobs(std::env::var_os("BEAMCRAFT_GATE_MAX_JOBS").as_deref())?;
    let admission = queue::admission(std::env::var_os("BEAMCRAFT_GATE_ADMISSION").as_deref())?;
    let peak = queue::Peak::default();
    let mut slot = None;
    // The child must finish the same request even if the setting changes after launch.
    if !options.staged_merge && (ticket_path.is_some() || options.wait || queue::automatic(root)?) {
        let dir = queue::directory()?;
        let stale =
            queue::stale_after(std::env::var_os("BEAMCRAFT_GATE_QUEUE_STALE_SECS").as_deref())?;
        let Some(path) = ticket_path else {
            preflight(root, &options, jobs)?;
            let path = queue::reserve(&dir, root, stale)?;
            queue::supervise(&path, stale)?;
            return Ok(None);
        };
        let state = if options.quiet_window && cfg!(any(target_os = "linux", target_os = "macos")) {
            queue::State::WaitingLoad
        } else {
            queue::State::Ready
        };
        let ticket = queue::Ticket::claim(&dir, &root.to_string_lossy(), &path, stale, state)?;
        slot = Some(queue::Holder::start(ticket, admission)?);
    }
    if options.guard {
        queue::refuse_loaded(admission)?;
    }
    let direct;
    let guard = match &slot {
        Some(s) => process::Gate {
            lock: &s.lock,
            ticket: Some(&s.ticket),
            peak: &peak,
        },
        None => {
            direct = process::lock()?;
            process::Gate {
                lock: &direct,
                ticket: None,
                peak: &peak,
            }
        }
    };
    // Re-check after admission, while holding the same lock as the producer.
    let cache = reuse::Cache::managed(root, &options)?;
    if let Some(cache) = &cache {
        if let Ok(path) = cache.previous(root, &options, jobs) {
            eprintln!(
                "gate: REUSED verified managed full report {}",
                path.display()
            );
            return Ok(Some(path));
        }
        cache.invalidate()?;
    }
    let (path, report) = stages(root, options, jobs, &guard)?;
    let verdict = report.validate();
    let (killed, failed) = path
        .parent()
        .and_then(|output| read(&output.join("junit.xml")).ok())
        .and_then(|text| budget_kills(&text).ok())
        .unwrap_or((0, 0));
    // Tests killed at their budget with none failing on its own died of the machine when memory
    // was over a ceiling. That is memory pressure, not a failing change, and only while the
    // tests are the one stage that failed: a lint or a broken doc beside the kills is a real
    // failure that a re-run would meet again.
    let failed_stages: Vec<&str> = report
        .stages
        .iter()
        .filter(|stage| stage.exit_code != 0)
        .map(|stage| stage.name.as_str())
        .collect();
    let pressure = verdict.is_err()
        && failed_stages == ["tests"]
        && killed > 0
        && failed == 0
        && peak.over(admission);
    if let (Some(slot), Some(output)) = (&mut slot, path.parent()) {
        let gate_ms = report
            .stages
            .iter()
            .fold(0_u64, |sum, stage| sum.saturating_add(stage.elapsed_ms));
        let slow = read(&output.join("junit.xml"))
            .and_then(|text| slow_tests(&text, queue::SLOW_TEST))
            .unwrap_or_default();
        slot.record(
            report.scope,
            gate_ms,
            slow,
            verdict.is_ok(),
            &peak,
            pressure,
        );
    }
    if pressure {
        return fail(format!(
            "memory pressure: {killed} test(s) were killed at their budget and none failed on its own, while memory peaked at compressor {} and swap {}. The change is untested: record the gate again on a calm machine",
            queue::size(peak.peaks().0),
            queue::size(peak.peaks().1)
        ));
    }
    verdict?;
    if report.scope == Scope::Full
        && let Some(cache) = cache
    {
        cache.record(path.clone())?;
    }
    Ok(Some(path))
}

/// The directory `beamcraft_session::settings::default_dir` resolves to when
/// `BEAMCRAFT_CONFIG_DIR` is unset, duplicated to keep this tool dependency-free.
fn real_config_dir() -> Option<PathBuf> {
    let var = |name: &str| {
        std::env::var_os(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    if cfg!(windows) {
        return var("APPDATA").map(|dir| dir.join("BeamCraft"));
    }
    if cfg!(target_os = "macos") {
        return var("HOME").map(|home| home.join("Library/Application Support/BeamCraft"));
    }
    var("XDG_CONFIG_HOME")
        .map(|dir| dir.join("beamcraft"))
        .or_else(|| var("HOME").map(|home| home.join(".config/beamcraft")))
}

/// Refuses a recorded gate that would read the user's real application configuration:
/// siblings' local runs pollute settings.json, and its recent entries have decided test
/// outcomes ([issue #841](https://github.com/axisrow/BeamCraft/issues/841)). The gate
/// requires `BEAMCRAFT_CONFIG_DIR`; a machine without a real configuration (CI, a fresh
/// account) has nothing to isolate from and is never refused.
pub(crate) fn refuse_real_config() -> Result<()> {
    let unset = std::env::var_os("BEAMCRAFT_CONFIG_DIR").is_none_or(|value| value.is_empty());
    if unset && real_config_dir().is_some_and(|dir| dir.try_exists().unwrap_or(false)) {
        return fail(
            "set BEAMCRAFT_CONFIG_DIR to a fresh empty directory: a recorded gate must not read the real application config",
        );
    }
    Ok(())
}

/// Everything a gate needs before its first stage, asked without taking the lock.
fn preflight(root: &Path, options: &Options, jobs: Option<u32>) -> Result<()> {
    refuse_real_config()?;
    refuse_throttled_machine()?;
    source(root, options)?;
    report_file(root, options)?;
    tool_versions(root, jobs)?;
    Ok(())
}

/// The clean source and its integration base, or the reason this worktree cannot run a gate.
fn source(root: &Path, options: &Options) -> Result<(Snapshot, String, Scope, &'static str)> {
    let before = snapshot(root, options.staged_merge)?;
    if options.base.starts_with('-') {
        return fail("base cannot be an option");
    }
    let base = if options.staged_merge {
        before.commit.clone()
    } else {
        git(
            root,
            &[
                "rev-parse",
                "--verify",
                &format!("{}^{{commit}}", options.base),
            ],
        )?
    };
    git(
        root,
        &["merge-base", "--is-ancestor", &base, &before.commit],
    )?;
    if (options.scope == Some(Scope::Cli) || options.reason.is_some())
        && !options.reason.as_deref().is_some_and(report::valid_reason)
    {
        return fail(
            "provide --ui-independent-reason explaining unchanged UI-consumed commands/options/JSON",
        );
    }
    let (scope, why) = if options.staged_merge {
        (Scope::Full, "staged merge")
    } else if options.scope == Some(Scope::Full) {
        (Scope::Full, "explicit full check")
    } else {
        scope_for(root, &base, &before.commit, options.reason.as_deref())
    };
    if options.scope.is_some_and(|requested| requested != scope) {
        return fail(format!("requested scope is ineligible: {why}"));
    }
    if scope != Scope::Cli && std::env::var_os("BEAMCRAFT_THEME").is_some() {
        return fail("unset BEAMCRAFT_THEME: it suppresses theme acceptance tests");
    }
    Ok((before, base, scope, why))
}

/// The fresh report file of this gate; an existing report directory is refused.
fn report_file(root: &Path, options: &Options) -> Result<PathBuf> {
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
    let report_path = options.report.clone().unwrap_or_else(|| {
        root.join(format!(
            "target/test-gate/{stamp}-{}/report.json",
            std::process::id()
        ))
    });
    let report_path = if report_path.is_absolute() {
        report_path
    } else {
        root.join(report_path)
    };
    let output = report_path
        .parent()
        .ok_or("report needs a parent directory")?;
    if output.exists() {
        return fail("report directory already exists; each gate needs fresh evidence");
    }
    Ok(report_path)
}

/// The tool versions a report records; the nextest release is pinned.
fn tool_versions(root: &Path, jobs: Option<u32>) -> Result<(String, String, String)> {
    let rustc = capture(Command::new("rustc").arg("--version"))?;
    let cargo_version = capture(cargo(root, jobs).arg("--version"))?;
    let nextest_version = capture(cargo(root, jobs).args(["nextest", "--version"]))?;
    if nextest_version.split_whitespace().nth(1) != Some(NEXTEST_VERSION) {
        return fail("install cargo-nextest 0.9.149 before running the gate");
    }
    Ok((rustc, cargo_version, nextest_version))
}

/// Runs the stages of a committed-source check and writes its report, valid or not. The checks
/// of `preflight` run again here, under the lock.
fn stages(
    root: &Path,
    options: Options,
    jobs: Option<u32>,
    guard: &process::Gate<'_>,
) -> Result<(PathBuf, Report)> {
    let active = std::time::Instant::now();
    let (before, base, scope, why) = source(root, &options)?;
    eprintln!("gate: scope {}: {why}", scope.name());
    refuse_real_config()?;
    refuse_throttled_machine()?;
    let report_path = report_file(root, &options)?;
    let output = report_path
        .parent()
        .ok_or("report needs a parent directory")?;
    std::fs::create_dir_all(output)?;
    let (rustc, cargo_version, nextest_version) = tool_versions(root, jobs)?;
    let cfg = config(root, output)?;
    let selection = scope.cargo_args();
    let run =
        |name, command: &mut Command, limit| supervised(name, command, output, limit, Some(guard));
    let mut stages = vec![run(
        "format",
        cargo(root, jobs).args(["fmt", "--all", "--", "--check"]),
        BUILD_LIMIT,
    )];
    stages.push(run(
        "clippy",
        cargo(root, jobs).arg("clippy").args(selection).args([
            "--all-targets",
            "--locked",
            "--",
            "-D",
            "warnings",
        ]),
        BUILD_LIMIT,
    ));
    let prerequisites = if scope == Scope::Ui {
        let binaries = ui_binaries(root, output, jobs, Some(guard));
        let ok = binaries.exit_code == 0;
        stages.push(binaries);
        ok
    } else {
        true
    };
    let prepare = if prerequisites {
        run(
            "prepare",
            nextest(root, "list", scope.profile(), &cfg, jobs)
                .args(selection)
                .args(["--locked", "--message-format", "json"]),
            BUILD_LIMIT,
        )
    } else {
        not_run("prepare")
    };
    let prepared = prepare.exit_code == 0;
    stages.push(prepare);
    let expected = if prepared {
        read(&output.join("prepare.stdout.log"))
            .and_then(|text| {
                if scope != Scope::Full {
                    return inventory(&text);
                }
                let path = root.join(".config/ci-ignored.txt");
                let allowed = if path.try_exists()? {
                    read(&path)?
                } else {
                    String::new()
                };
                evidence::full_inventory(&text, &allowed)
            })
            .unwrap_or_else(|error| {
                eprintln!("gate: {error}");
                0
            })
    } else {
        0
    };
    let mut tests = if expected > 0 {
        run(
            "tests",
            nextest(root, "run", scope.profile(), &cfg, jobs)
                .args(selection)
                .args([
                    "--locked",
                    "--no-fail-fast",
                    "--retries",
                    "0",
                    "--no-tests",
                    "fail",
                ]),
            BUILD_LIMIT,
        )
    } else {
        not_run("tests")
    };
    let executed = finish_tests(&mut tests, output, expected, scope.budget_ms());
    stages.push(tests);
    stages.push(if prepared {
        doctests(root, output, scope, jobs, Some(guard))
    } else {
        not_run("doctests")
    });
    stages.push(run(
        "docs",
        cargo(root, jobs)
            .arg("doc")
            .args(selection)
            .args(["--no-deps", "--locked"])
            .env("RUSTDOCFLAGS", "-D warnings"),
        BUILD_LIMIT,
    ));
    let ignored_tests = if prepared {
        evidence::ignored(&read(&output.join("prepare.stdout.log"))?)?
    } else {
        Vec::new()
    };
    eprintln!(
        "gate: {executed}/{expected} runnable tests executed; {} explicitly ignored cases remain listed in the report",
        ignored_tests.len()
    );
    let report = Report {
        version: 1,
        commit: before.commit.clone(),
        tree: before.tree.clone(),
        base,
        merge_parent: before.merge_parent.clone(),
        os: Os::current()?,
        arch: std::env::consts::ARCH.into(),
        scope,
        scope_reason: Some(why.into()),
        cli_tested: scope != Scope::Ui,
        ui_tested: scope != Scope::Cli,
        ui_independent_reason: options.reason.filter(|_| scope == Scope::Cli),
        rustc,
        cargo: cargo_version,
        nextest: nextest_version,
        max_jobs: jobs,
        expected_tests: expected,
        executed_tests: executed,
        ignored_tests,
        source_unchanged: snapshot(root, options.staged_merge).is_ok_and(|after| after == before),
        stages,
    };
    std::fs::write(&report_path, serde_json::to_vec_pretty(&report)?)?;
    std::fs::write(
        output.join("resources.json"),
        guard.peak.measurements().to_string(),
    )?;
    std::fs::write(
        output.join("active-ms"),
        active.elapsed().as_millis().to_string(),
    )?;
    eprintln!("gate: report {}", report_path.display());
    Ok((report_path, report))
}

/// Builds a CI archive and checks doctests, preserving both failure statuses.
pub fn ci_archive(root: &Path, output: &Path, scope: Scope) -> Result<()> {
    std::fs::create_dir_all(output)?;
    eprintln!("gate: archiving {} tests", scope.name());
    let mut stages = Vec::new();
    let mut archive = cargo(root, None);
    archive
        .args(["nextest", "archive", "--locked"])
        .args(scope.cargo_args())
        .arg("--archive-file")
        .arg(output.join("nextest-archive.tar.zst"));
    if scope == Scope::Ui {
        stages.push(ui_binaries(root, output, None, None));
        // nextest only discovers binaries belonging to the selected packages.
        let mut cfg = read(&root.join(".config/nextest.toml"))?;
        for binary in UI_BINARIES {
            cfg.push_str(&format!(
                "\n[[profile.default.archive.include]]\npath = \"debug/{binary}{}\"\nrelative-to = \"target\"\non-missing = \"error\"\n",
                std::env::consts::EXE_SUFFIX,
            ));
        }
        let path = output.join("archive.toml");
        std::fs::write(&path, cfg)?;
        archive
            .args(["--profile", "default", "--config-file"])
            .arg(path);
    }
    let build = if stages.iter().all(|s| s.exit_code == 0) {
        stage("archive", &mut archive, output, BUILD_LIMIT)
    } else {
        not_run("archive")
    };
    let docs = if build.exit_code == 0 {
        doctests(root, output, scope, None, None)
    } else {
        not_run("doctests")
    };
    stages.extend([build, docs]);
    std::fs::write(
        output.join("archive-report.json"),
        serde_json::to_vec_pretty(&stages)?,
    )?;
    if stages.iter().any(|s| s.exit_code != 0 || s.timed_out) {
        return fail("archive/doctest gate failed; see archive-report.json");
    }
    std::fs::copy(
        std::env::current_exe()?,
        output.join(format!(
            "beamcraft-test-gate{}",
            std::env::consts::EXE_SUFFIX
        )),
    )?;
    Ok(())
}

/// Executes a complete CI partition with a fresh inventory and its fixed 180-second budget.
pub fn ci_test(root: &Path, output: &Path, archive: &Path, partition: &str) -> Result<()> {
    let (index, total) = partition.split_once('/').ok_or("partition must be i/n")?;
    let index: u32 = index.parse()?;
    let total: u32 = total.parse()?;
    if index == 0 || index > total || total != Os::current()?.shards() {
        return fail("unexpected CI partition");
    }
    std::fs::create_dir_all(output)?;
    let cfg = config(root, output)?;
    let target = build_target(root);
    let extract = target
        .parent()
        .ok_or("missing archive extraction directory")?;
    std::fs::create_dir_all(extract)?;
    // Empty Cargo scratch directories are not stored in nextest archives.
    std::fs::create_dir_all(target.join("tmp"))?;
    let part = format!("hash:{index}/{total}");
    let prepare = stage(
        "prepare",
        nextest(root, "list", "gate-ci", &cfg, None)
            .arg("--archive-file")
            .arg(archive)
            .args([
                "--extract-overwrite",
                "--partition",
                &part,
                "--message-format",
                "json",
            ])
            .arg("--extract-to")
            .arg(extract),
        output,
        BUILD_LIMIT,
    );
    let expected = if prepare.exit_code == 0 {
        inventory(&read(&output.join("prepare.stdout.log"))?)?
    } else {
        0
    };
    let mut tests = if expected > 0 {
        stage(
            "tests",
            nextest(root, "run", "gate-ci", &cfg, None)
                .arg("--archive-file")
                .arg(archive)
                .args([
                    "--extract-overwrite",
                    "--partition",
                    &part,
                    "--no-fail-fast",
                    "--retries",
                    "0",
                    "--no-tests",
                    "fail",
                ])
                .arg("--extract-to")
                .arg(extract),
            output,
            BUILD_LIMIT,
        )
    } else {
        not_run("tests")
    };
    let executed = finish_tests(&mut tests, output, expected, 180_000);
    std::fs::write(
        output.join("partition-report.json"),
        serde_json::to_vec_pretty(
            &serde_json::json!({"expected_tests":expected,"executed_tests":executed,"stages":[prepare,tests.clone()]}),
        )?,
    )?;
    if tests.exit_code != 0 {
        return fail("CI partition failed or did not produce complete evidence");
    }
    Ok(())
}

// The parser compiles into unit-test builds on every platform, so these tests run
// wherever the workspace tests do; plain library builds on other platforms compile
// it out, which keeps their dead-code check clean.
#[cfg(test)]
mod throttle_probe {
    use super::low_power_on;

    #[test]
    fn an_explicit_answer_is_parsed_and_noise_stays_unreadable() {
        assert_eq!(low_power_on("1"), Some(true));
        assert_eq!(low_power_on("0\n"), Some(false));
        assert_eq!(low_power_on(" lowpowermode         1"), Some(true));
        assert_eq!(low_power_on(" lowpowermode         0"), Some(false));
        assert_eq!(
            low_power_on("AC Power:\n lowpowermode         0\n"),
            Some(false)
        );
        assert_eq!(low_power_on("unknown oid"), None);
        assert_eq!(low_power_on(""), None);
        assert_eq!(low_power_on("lowpowermode"), Some(false));
    }
}

// SPDX-License-Identifier: MPL-2.0
//! The file-based order for the one heavy-gate slot — position, ETA and holder liveness — the
//! quiet window a slot holder waits for, and the log of finished gates.

use crate::{Result, fail, process, process::Presence, read, report::Scope};
use serde::{Deserialize, Serialize};
use std::ffi::OsStr;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// A request nobody has touched for this long is abandoned; the default of
/// `BEAMCRAFT_GATE_QUEUE_STALE_SECS`.
pub const DEFAULT_STALE: Duration = Duration::from_secs(600);
/// Estimated gate duration until successful runs of that scope were logged.
pub const DEFAULT_GATE: Duration = Duration::from_secs(12 * 60);
/// A test slower than this, half its 120-second budget, is reported for optimisation.
pub const SLOW_TEST: Duration = Duration::from_secs(60);
/// How often a slot holder touches its request.
const HEARTBEAT: Duration = Duration::from_secs(5);
/// Shortest sleep of a wait, so Ctrl-C and the stop flag are noticed between heartbeats.
const SLICE: Duration = Duration::from_millis(100);
/// How often a waiter re-reads the queue.
const POLL: Duration = Duration::from_secs(2);
/// Successful runs of one scope whose median duration estimates a wait.
const NORM_RUNS: usize = 5;
/// Slow tests named in one warning, slowest first.
const LISTED: usize = 10;
/// Request files read at once, bounding a directory anyone can fill.
const MAX_REQUESTS: usize = 4096;
/// Calm load probes, 30 seconds apart, before a slot holder launches.
const PROBES: usize = 3;
const APART: Duration = Duration::from_secs(30);
const LOAD1: f64 = 4.0;
const LOAD5: f64 = 5.0;
/// The run log inside the queue directory.
const RUNS: &str = "runs.log";

/// One worktree's place in the queue. A worktree holds at most one request, and the
/// modification time of its file is the heartbeat that keeps the place.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    /// Worktree the gate runs in.
    pub root: String,
    /// Branch, shown to the other waiters.
    pub label: String,
    /// Wall-clock milliseconds at creation; requests run oldest first.
    pub created_ms: u64,
    /// Process that holds the slot for this request.
    #[serde(default)]
    pub pid: Option<u32>,
    /// Executable name of `pid`, checked before an abandoned holder is terminated.
    #[serde(default)]
    pub image: Option<String>,
}

/// One finished gate through the queue, a line of the run log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Run {
    /// Wall-clock milliseconds when the gate released the slot.
    pub ended_ms: u64,
    /// Branch the gate ran on.
    pub label: String,
    /// Verification scope.
    pub scope: Scope,
    /// Whether the report validated.
    pub ok: bool,
    /// How long the slot was held, the quiet-window and lock waits included.
    pub held_ms: u64,
    /// Sum of the recorded stage durations; absent when the gate wrote no report.
    pub gate_ms: Option<u64>,
    /// Tests slower than `SLOW_TEST`, slowest first.
    pub slow: Vec<String>,
}

/// A live request, in queue order.
#[derive(Debug, Clone)]
pub struct Entry {
    /// The request's file.
    pub path: PathBuf,
    /// Its content.
    pub request: Request,
    /// Time since its last heartbeat.
    pub age: Duration,
}

/// The queue every worktree of this user shares, beside the heavy-gate lock it orders.
pub fn directory() -> Result<PathBuf> {
    Ok(process::home()?.join("queue"))
}

/// Parses `BEAMCRAFT_GATE_QUEUE_STALE_SECS`. Unset or empty keeps `DEFAULT_STALE`; anything else
/// must be a number of seconds of at least 60, well above the 5-second heartbeat, so a mistyped
/// ceiling stops the command instead of releasing live requests.
pub fn stale_after(value: Option<&OsStr>) -> Result<Duration> {
    let Some(text) = value.filter(|value| !value.is_empty()) else {
        return Ok(DEFAULT_STALE);
    };
    match text.to_string_lossy().parse::<u64>() {
        Ok(seconds) if seconds >= 60 => Ok(Duration::from_secs(seconds)),
        _ => fail(format!(
            "BEAMCRAFT_GATE_QUEUE_STALE_SECS must be a number of seconds of at least 60, not {text:?}"
        )),
    }
}

/// The branch of a worktree, or its directory name on a detached HEAD.
fn label(root: &Path) -> Result<String> {
    let branch = crate::git(root, &["rev-parse", "--abbrev-ref", "HEAD"])?;
    Ok(match root.file_name() {
        Some(name) if branch == "HEAD" => name.to_string_lossy().into_owned(),
        _ => branch,
    })
}

fn now_ms() -> Result<u64> {
    Ok(u64::try_from(
        SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis(),
    )?)
}

/// A duration for people: seconds under a minute, then whole minutes, then hours and minutes.
fn ago(duration: Duration) -> String {
    let seconds = duration.as_secs();
    if seconds < 60 {
        format!("{seconds}s")
    } else if seconds < 3600 {
        format!("{}m", seconds / 60)
    } else {
        format!("{}h{:02}m", seconds / 3600, seconds % 3600 / 60)
    }
}

/// Writes a request whole: a visible file is never half-written.
fn write(path: &Path, request: &Request) -> Result<()> {
    let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
    let written = std::fs::write(&temporary, serde_json::to_vec(request)?)
        .and_then(|()| std::fs::rename(&temporary, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    Ok(written?)
}

/// Refreshes a request's heartbeat; `false` once the request no longer exists.
fn touch(path: &Path) -> Result<bool> {
    match File::options().write(true).open(path) {
        Ok(file) => file
            .set_modified(SystemTime::now())
            .map(|()| true)
            .map_err(Into::into),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

/// Time since a request's last heartbeat; a future timestamp counts as none.
fn age(path: &Path) -> Result<Duration> {
    let modified = std::fs::metadata(path)?.modified()?;
    Ok(SystemTime::now()
        .duration_since(modified)
        .unwrap_or_default())
}

/// Whether a running process is the one a request recorded. Linux truncates `comm` to 15 bytes.
fn same_image(live: &str, recorded: &str) -> bool {
    live == recorded || (live.len() == 15 && recorded.starts_with(live))
}

/// The gate process that owns a request, when it is another live process than this one. A
/// lookup that could not tell leaves the request unowned here: nothing is refused on a guess.
fn other_owner(request: &Request) -> Option<u32> {
    let pid = request.pid?;
    if pid == std::process::id() {
        return None;
    }
    match process::lookup(pid) {
        Presence::Running(live) => request
            .image
            .as_deref()
            .filter(|recorded| same_image(&live, recorded))
            .map(|_| pid),
        _ => None,
    }
}

/// Why a request no longer holds its place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// Nobody touched it for longer than the stale ceiling.
    Silent,
    /// The operating system reports that the gate process it recorded has exited.
    Exited,
    /// The file is not a readable request.
    Unreadable,
}

/// Whether a request is abandoned, and why. A gate process the operating system cannot be asked
/// about keeps its request: only its reported exit releases at once, and silence alone is left
/// to the heartbeat rule.
pub fn abandoned(
    request: Option<&Request>,
    heartbeat: Option<Duration>,
    owner: Presence,
    stale: Duration,
) -> Option<Reason> {
    match (request, heartbeat) {
        (Some(_), Some(age)) if age > stale => Some(Reason::Silent),
        (Some(_), Some(_)) if owner == Presence::Gone => Some(Reason::Exited),
        (Some(_), Some(_)) => None,
        _ => Some(Reason::Unreadable),
    }
}

/// Removes an abandoned request and, once its executable name confirms the pid and no live
/// request names it, the process tree of the holder that stopped.
fn reap(
    path: &Path,
    request: Option<&Request>,
    heartbeat: Option<Duration>,
    owner: &Presence,
    owners: &[u32],
    reason: Reason,
) -> Result<()> {
    let mut note = match (reason, request) {
        (Reason::Silent, Some(request)) => format!(
            "{}: no heartbeat for {}",
            request.label,
            heartbeat.map(ago).unwrap_or_default()
        ),
        (Reason::Exited, Some(request)) => {
            format!("{}: its gate process has exited", request.label)
        }
        _ => "an unreadable request".to_owned(),
    };
    let image = request.and_then(|request| request.image.as_deref());
    if let Some(pid) = request
        .filter(|_| reason != Reason::Unreadable)
        .and_then(|request| request.pid)
        .filter(|pid| !owners.contains(pid))
        && let Presence::Running(live) = owner
        && image.is_some_and(|recorded| same_image(live, recorded))
    {
        process::terminate(pid);
        note.push_str(&format!(" (pid {pid} terminated)"));
    }
    match std::fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
        _ => {}
    }
    eprintln!("gate queue: released {note}");
    Ok(())
}

/// Removes abandoned requests and returns the live ones oldest first; whoever sees an abandoned
/// request releases it, so a dead or wedged holder never needs a person to free the slot.
pub fn scan(dir: &Path, stale: Duration) -> Result<Vec<Entry>> {
    let listing = match std::fs::read_dir(dir) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        listing => listing?,
    };
    let mut found = Vec::new();
    for entry in listing.take(MAX_REQUESTS).flatten() {
        let path = entry.path();
        if !path
            .extension()
            .is_some_and(|extension| extension == "json")
        {
            continue;
        }
        let request = crate::read(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<Request>(&text).ok());
        let heartbeat = age(&path).ok();
        found.push((path, request, heartbeat));
    }
    let mut live = Vec::new();
    let mut dead = Vec::new();
    for (path, request, heartbeat) in found {
        // Nothing is asked about a request that records no process.
        let owner = request
            .as_ref()
            .and_then(|request| request.pid)
            .map(process::lookup)
            .unwrap_or(Presence::Unknown);
        let reason = abandoned(request.as_ref(), heartbeat, owner.clone(), stale);
        match (reason, &request, heartbeat) {
            (None, Some(request), Some(age)) => live.push(Entry {
                path,
                request: request.clone(),
                age,
            }),
            (Some(reason), ..) => dead.push((path, request, heartbeat, owner, reason)),
            // A request without content or heartbeat is always abandoned.
            (None, ..) => {}
        }
    }
    let owners: Vec<u32> = live.iter().filter_map(|entry| entry.request.pid).collect();
    for (path, request, heartbeat, owner, reason) in dead {
        reap(&path, request.as_ref(), heartbeat, &owner, &owners, reason)?;
    }
    live.sort_by(|a, b| {
        a.request
            .created_ms
            .cmp(&b.request.created_ms)
            .then_with(|| a.path.cmp(&b.path))
    });
    Ok(live)
}

fn place<'a>(entries: &'a [Entry], root: &str) -> Option<(usize, &'a Entry)> {
    entries
        .iter()
        .enumerate()
        .find(|(_, entry)| entry.request.root == root)
}

/// Median duration of the last successful gates of a scope in the run log.
fn norm(dir: &Path, scope: Scope) -> Option<Duration> {
    let text = read(&dir.join(RUNS)).ok()?;
    let mut gates: Vec<u64> = text
        .lines()
        .rev()
        .filter_map(|line| serde_json::from_str::<Run>(line).ok())
        .filter(|run| run.ok && run.scope == scope)
        .filter_map(|run| run.gate_ms)
        .take(NORM_RUNS)
        .collect();
    gates.sort_unstable();
    gates
        .get(gates.len() / 2)
        .map(|ms| Duration::from_millis(*ms))
}

fn per_gate(dir: &Path) -> Duration {
    norm(dir, Scope::Full).unwrap_or(DEFAULT_GATE)
}

/// What a finished gate leaves in the log: the tests to speed up, and a run far above the norm.
pub fn warnings(run: &Run, norm: Option<Duration>) -> Vec<String> {
    let mut warnings = Vec::new();
    if !run.slow.is_empty() {
        let listed = run
            .slow
            .iter()
            .take(LISTED)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        warnings.push(format!(
            "{} test(s) ran longer than {}; make them faster before a loaded machine eats their budget: {listed}",
            run.slow.len(),
            ago(SLOW_TEST)
        ));
    }
    if let Some((gate, norm)) = run.gate_ms.zip(norm) {
        let gate = Duration::from_millis(gate);
        if gate > norm + norm / 2 {
            warnings.push(format!(
                "this gate took {} against a {} norm (median of the last {NORM_RUNS} runs); the machine was loaded or the tests got slower",
                ago(gate),
                ago(norm)
            ));
        }
    }
    warnings
}

fn log(dir: &Path, run: &Run) -> Result<()> {
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join(RUNS))?;
    writeln!(file, "{}", serde_json::to_string(run)?)?;
    Ok(())
}

fn headline(entries: &[Entry], mine: Option<usize>, per_gate: Duration) -> String {
    let holder = entries.first();
    match mine {
        Some(0) => "gate queue: slot is yours".to_owned(),
        Some(index) => {
            let eta = per_gate.saturating_mul(u32::try_from(index).unwrap_or(u32::MAX));
            format!(
                "gate queue: position {index}, eta ~{} ({} per gate); holding: {}, heartbeat {}",
                ago(eta),
                ago(per_gate),
                holder
                    .map(|entry| entry.request.label.as_str())
                    .unwrap_or("nobody"),
                holder.map(|entry| ago(entry.age)).unwrap_or_default()
            )
        }
        None => format!(
            "gate queue: {} request(s), {} per gate",
            entries.len(),
            ago(per_gate)
        ),
    }
}

/// The queue as a waiter sees it: its own place first, then every request in order. `root` is
/// absent for a reader that is not waiting itself.
pub fn listing(dir: &Path, root: Option<&str>, stale: Duration) -> Result<String> {
    let entries = scan(dir, stale)?;
    let mine = root.and_then(|root| place(&entries, root).map(|(index, _)| index));
    let mut lines = vec![headline(&entries, mine, per_gate(dir))];
    for (index, entry) in entries.iter().enumerate() {
        let state = if index == 0 { "holding" } else { "waiting" };
        let touched = match entry.request.pid {
            Some(pid) => format!("gate pid {pid}, heartbeat {}", ago(entry.age)),
            None => format!("touched {}", ago(entry.age)),
        };
        let yours = if Some(index) == mine {
            "  <- yours"
        } else {
            ""
        };
        lines.push(format!(
            "  {state}  {}  {touched}{yours}",
            entry.request.label
        ));
    }
    Ok(lines.join("\n"))
}

/// Creates the worktree's request, or touches the one it already has, and returns its file.
pub fn join(dir: &Path, root: &Path, stale: Duration) -> Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let name = label(root)?;
    let root = root.to_string_lossy().into_owned();
    if let Some((_, mine)) = place(&scan(dir, stale)?, &root)
        && touch(&mine.path)?
    {
        return Ok(mine.path.clone());
    }
    let created = now_ms()?;
    let path = dir.join(format!("{created}-{}.json", std::process::id()));
    write(
        &path,
        &Request {
            root,
            label: name,
            created_ms: created,
            pid: None,
            image: None,
        },
    )?;
    Ok(path)
}

/// Blocks until the worktree's request holds the slot, keeping the request alive and naming
/// each new place in the log.
pub fn wait(dir: &Path, root: &str, stale: Duration) -> Result<()> {
    let mut said = None;
    loop {
        let entries = scan(dir, stale)?;
        let Some((index, entry)) = place(&entries, root) else {
            return fail("the gate queue request is gone; join the queue again");
        };
        if !touch(&entry.path).unwrap_or(false) {
            return fail("the gate queue request is gone; join the queue again");
        }
        if index == 0 {
            return Ok(());
        }
        if said != Some(index) {
            eprintln!("{}", headline(&entries, Some(index), per_gate(dir)));
            said = Some(index);
        }
        if !delay(POLL) {
            let _ = release(dir, root, stale);
            return fail("cancelled while waiting in the gate queue");
        }
    }
}

/// Removes the worktree's request. A request held by a running gate is kept: stop that gate.
pub fn release(dir: &Path, root: &str, stale: Duration) -> Result<()> {
    let entries = scan(dir, stale)?;
    let Some((_, mine)) = place(&entries, root) else {
        return Ok(());
    };
    if let Some(pid) = other_owner(&mine.request) {
        return fail(format!(
            "a gate is running for this worktree (pid {pid}); stop it before leaving the queue"
        ));
    }
    std::fs::remove_file(&mine.path)?;
    Ok(())
}

/// Lets a gate take its turn, or leaves a queue-less gate untouched. `wait_turn` first joins
/// the queue and waits for the slot; otherwise a worktree runs only while its request holds the
/// slot, or when nobody has a request at all.
pub fn admit(root: &Path, scope: Scope, wait_turn: bool, quiet: bool) -> Result<Option<Holder>> {
    let dir = directory()?;
    let stale = stale_after(std::env::var_os("BEAMCRAFT_GATE_QUEUE_STALE_SECS").as_deref())?;
    let name = root.to_string_lossy().into_owned();
    if wait_turn {
        join(&dir, root, stale)?;
        wait(&dir, &name, stale)?;
    }
    let entries = scan(&dir, stale)?;
    let Some((index, mine)) = place(&entries, &name) else {
        return if entries.is_empty() {
            Ok(None)
        } else {
            fail(format!(
                "{} gate(s) are queued ahead; run 'beamcraft-test-gate check --wait' first",
                entries.len()
            ))
        };
    };
    if index != 0 {
        return fail(format!(
            "queue position {index}; run 'beamcraft-test-gate queue --wait' first"
        ));
    }
    if let Some(pid) = other_owner(&mine.request) {
        return fail(format!(
            "a gate is already running for this worktree (pid {pid})"
        ));
    }
    let holder = Holder::start(&dir, mine.path.clone(), &mine.request, scope, HEARTBEAT)?;
    if quiet {
        quiet_window()?;
    }
    Ok(Some(holder))
}

/// A gate's hold on the slot: its heartbeat keeps the request alive until the gate releases it
/// and adds the run to the queue's log.
pub struct Holder {
    /// Queue directory, which holds the run log.
    dir: PathBuf,
    /// The request being held.
    path: PathBuf,
    label: String,
    scope: Scope,
    /// Duration of earlier successful runs, for the drift warning.
    norm: Option<Duration>,
    held: Instant,
    stop: Arc<AtomicBool>,
    beat: Option<std::thread::JoinHandle<()>>,
    logged: bool,
}

impl Holder {
    /// Records this process as the owner of the head request and starts touching it every
    /// `heartbeat`.
    pub fn start(
        dir: &Path,
        path: PathBuf,
        request: &Request,
        scope: Scope,
        heartbeat: Duration,
    ) -> Result<Self> {
        let mut owned = request.clone();
        owned.pid = Some(std::process::id());
        owned.image = std::env::current_exe().ok().and_then(|exe| {
            exe.file_name()
                .map(|name| name.to_string_lossy().into_owned())
        });
        write(&path, &owned)?;
        let stop = Arc::new(AtomicBool::new(false));
        let beating = Arc::clone(&stop);
        let touched = path.clone();
        let beat = std::thread::spawn(move || {
            loop {
                let mut waited = Duration::ZERO;
                while !beating.load(Ordering::Relaxed) && waited < heartbeat {
                    std::thread::sleep(SLICE.min(heartbeat.saturating_sub(waited)));
                    waited += SLICE;
                }
                if beating.load(Ordering::Relaxed) || !touch(&touched).unwrap_or(false) {
                    break;
                }
            }
        });
        Ok(Self {
            norm: norm(dir, scope),
            dir: dir.to_owned(),
            path,
            label: owned.label,
            scope,
            held: Instant::now(),
            stop,
            beat: Some(beat),
            logged: false,
        })
    }

    fn held_ms(&self) -> u64 {
        u64::try_from(self.held.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    fn run(&self, ok: bool, gate_ms: Option<u64>, slow: Vec<String>) -> Run {
        Run {
            ended_ms: now_ms().unwrap_or(0),
            label: self.label.clone(),
            scope: self.scope,
            ok,
            held_ms: self.held_ms(),
            gate_ms,
            slow,
        }
    }

    /// Adds the finished gate to the run log and prints its warnings.
    pub fn record(&mut self, gate_ms: Option<u64>, slow: Vec<String>, ok: bool) {
        let run = self.run(ok, gate_ms, slow);
        for warning in warnings(&run, self.norm) {
            eprintln!("gate: warning: {warning}");
        }
        match log(&self.dir, &run) {
            Ok(()) => self.logged = true,
            Err(error) => eprintln!("gate queue: cannot write the run log: {error}"),
        }
    }
}

impl Drop for Holder {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(beat) = self.beat.take() {
            let _ = beat.join();
        }
        if !self.logged {
            let run = self.run(false, None, Vec::new());
            if let Err(error) = log(&self.dir, &run) {
                eprintln!("gate queue: cannot write the run log: {error}");
            }
        }
        match std::fs::remove_file(&self.path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                eprintln!("gate queue: cannot release the slot: {error}");
            }
            _ => {}
        }
        eprintln!(
            "gate queue: released the slot after {}",
            ago(Duration::from_millis(self.held_ms()))
        );
    }
}

/// Sleeps in short slices; `false` when Ctrl-C ended the wait.
fn delay(total: Duration) -> bool {
    let woke = Instant::now();
    while woke.elapsed() < total {
        if process::CANCELLED.load(Ordering::Relaxed) {
            return false;
        }
        std::thread::sleep(SLICE.min(total.saturating_sub(woke.elapsed())));
    }
    !process::CANCELLED.load(Ordering::Relaxed)
}

/// Waits for a quiet machine before a slot holder launches.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn quiet_window() -> Result<()> {
    quiet_after(load_average, |pause| {
        if delay(pause) {
            Ok(())
        } else {
            fail("cancelled while waiting for a quiet machine")
        }
    })
}

/// Starts at once: this platform reports no load average to wait for.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn quiet_window() -> Result<()> {
    eprintln!("gate: this platform reports no load average; the quiet window is not checked");
    Ok(())
}

/// Waits until `PROBES` consecutive probes 30 seconds apart all sit below the ceilings; a probe
/// at or above them starts the count again. `load` and `pause` are supplied by the caller, so the
/// rule is tested without a loaded machine or a real minute.
pub fn quiet_after(
    mut load: impl FnMut() -> Result<(f64, f64)>,
    mut pause: impl FnMut(Duration) -> Result<()>,
) -> Result<()> {
    eprintln!(
        "gate: waiting for a quiet machine: {PROBES} probes {}s apart with load1 < {LOAD1} and load5 < {LOAD5}",
        APART.as_secs()
    );
    let mut calm = 0;
    loop {
        let (one, five) = load()?;
        calm = if one < LOAD1 && five < LOAD5 {
            calm + 1
        } else {
            0
        };
        if calm >= PROBES {
            return Ok(());
        }
        eprintln!("gate: load {one:.2}/{five:.2}, {calm} of {PROBES} calm probes");
        pause(APART)?;
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn load_average() -> Result<(f64, f64)> {
    #[cfg(target_os = "linux")]
    let text = read(Path::new("/proc/loadavg"))?;
    #[cfg(target_os = "macos")]
    let text = crate::capture(std::process::Command::new("sysctl").args(["-n", "vm.loadavg"]))?;
    loads(&text)
}

/// Parses the one- and five-minute load averages of `/proc/loadavg` or `sysctl -n vm.loadavg`.
pub fn loads(text: &str) -> Result<(f64, f64)> {
    let mut fields = text.trim().trim_matches(['{', '}']).split_whitespace();
    let one = fields
        .next()
        .ok_or("missing one-minute load average")?
        .parse::<f64>()?;
    let five = fields
        .next()
        .ok_or("missing five-minute load average")?
        .parse::<f64>()?;
    Ok((one, five))
}

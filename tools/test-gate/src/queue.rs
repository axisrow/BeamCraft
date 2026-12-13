// SPDX-License-Identifier: MPL-2.0
//! The file-based order for the one heavy-gate slot — position, ETA and holder liveness — the
//! quiet window a slot holder waits for, and the log of finished gates.

use crate::{Result, fail, process, read, report::Scope};
use serde::{Deserialize, Serialize};
use std::cell::Cell;
use std::ffi::OsStr;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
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
/// Polling slice of a wait, so Ctrl-C and the stop flag are noticed between heartbeats.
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
    /// For display only. The OS lease, not this pid, proves ownership.
    #[serde(default)]
    pub pid: Option<u32>,
    /// Current activity of the command, empty for an unattended reservation.
    #[serde(default)]
    pub state: String,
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

/// Only an existing reservation can be refreshed.
fn touch(path: &Path) -> Result<()> {
    File::options()
        .write(true)
        .open(path)?
        .set_modified(SystemTime::now())?;
    Ok(())
}

/// Time since a request's last heartbeat; a future timestamp counts as none.
fn age(path: &Path) -> Result<Duration> {
    let modified = std::fs::metadata(path)?.modified()?;
    Ok(SystemTime::now()
        .duration_since(modified)
        .unwrap_or_default())
}

/// Serialize only the short queue transactions, never a wait, a Git call or a gate.
fn transaction(dir: &Path) -> Result<File> {
    let file = process::lock_file(&dir.join("queue.lock"))?;
    file.lock()?;
    Ok(file)
}

fn remove(path: &Path) -> Result<()> {
    std::fs::remove_file(path)?;
    let _ = std::fs::remove_file(path.with_extension("lease"));
    Ok(())
}

// A waiter or runner holds a separate file lock: Windows locks can exclude JSON readers.
// A sleeping process retains it; a dead one cannot, even if its pid was reused.
fn leased(path: &Path) -> Result<Option<bool>> {
    let lease = path.with_extension("lease");
    if !lease.try_exists()? {
        return Ok(None);
    }
    match process::lock_file(&lease)?.try_lock() {
        Ok(()) => Ok(Some(false)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(Some(true)),
        Err(err) => Err(err.into()),
    }
}

/// Read a snapshot. Only a mutating command holding queue.lock may pass a stale limit.
fn scan(dir: &Path, prune: Option<Duration>) -> Result<Vec<Entry>> {
    let listing = match std::fs::read_dir(dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        listing => listing?,
    };
    let mut live = Vec::new();
    for file in listing {
        let file = file?;
        let path = file.path();
        if path.extension() != Some(OsStr::new("json")) {
            continue;
        }
        if live.len() >= MAX_REQUESTS {
            return fail("too many requests in the gate queue");
        }
        if !file.file_type()?.is_file() || file.metadata()?.len() > 64 * 1024 {
            return fail(format!("invalid gate request: {}", path.display()));
        }
        let text = read(&path)?;
        let request = match serde_json::from_str(&text) {
            Ok(request) => request,
            Err(err) if prune.is_some() => {
                if leased(&path)? == Some(true) {
                    return Err(err.into());
                }
                // Only malformed content, never a transient read failure, is discarded.
                remove(&path)?;
                continue;
            }
            Err(_) => continue,
        };
        let entry = Entry {
            age: age(&path)?,
            path,
            request,
        };
        if let Some(stale) = prune
            && !leased(&entry.path)?.unwrap_or(entry.age <= stale)
        {
            remove(&entry.path)?;
        } else {
            live.push(entry);
        }
    }
    live.sort_by_key(|entry| entry.request.created_ms);
    Ok(live)
}

fn place<'a>(entries: &'a [Entry], root: &str) -> Option<(usize, &'a Entry)> {
    entries
        .iter()
        .enumerate()
        .find(|(_, entry)| entry.request.root == root)
}

/// Median duration of the last successful gates of a scope in the run log.
fn norm(dir: &Path, scope: Scope, metric: impl Fn(Run) -> Option<u64>) -> Option<Duration> {
    let text = read(&dir.join(RUNS)).ok()?;
    let mut gates: Vec<u64> = text
        .lines()
        .rev()
        .filter_map(|line| serde_json::from_str::<Run>(line).ok())
        .filter(|run| run.ok && run.scope == scope)
        .filter_map(metric)
        .take(NORM_RUNS)
        .collect();
    gates.sort_unstable();
    let hi = *gates.get(gates.len() / 2)?;
    let lo = *gates.get(gates.len().saturating_sub(1) / 2)?;
    Some(Duration::from_millis(lo.midpoint(hi)))
}

fn per_gate(dir: &Path) -> Duration {
    norm(dir, Scope::Full, |run| Some(run.held_ms)).unwrap_or(DEFAULT_GATE)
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
                "gate queue: position {index}, eta ~{} ({} per gate); holding: {}, heartbeat {}{}",
                ago(eta),
                ago(per_gate),
                holder
                    .map(|entry| entry.request.label.as_str())
                    .unwrap_or("nobody"),
                holder.map(|entry| ago(entry.age)).unwrap_or_default(),
                holder
                    .filter(|e| !e.request.state.is_empty())
                    .map(|e| format!(", {}", e.request.state))
                    .unwrap_or_default()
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
    // Listing an unused queue must not create any files.
    let lock = dir.join("queue.lock");
    let _guard = if lock.try_exists()? {
        let file = File::open(lock)?;
        file.lock_shared()?;
        Some(file)
    } else {
        None
    };
    let entries = scan(dir, None)?;
    drop(_guard);
    let mine = root.and_then(|root| place(&entries, root).map(|(index, _)| index));
    let mut lines = vec![headline(&entries, mine, per_gate(dir))];
    for (index, entry) in entries.iter().enumerate() {
        let state = if index == 0 { "holding" } else { "waiting" };
        let touched = match entry.request.pid {
            Some(pid) => format!(
                "{} pid {pid}, heartbeat {}",
                entry.request.state,
                ago(entry.age)
            ),
            None => format!("touched {}", ago(entry.age)),
        };
        let stale_note = if entry.age > stale { " (stale)" } else { "" };
        let yours = if Some(index) == mine {
            "  <- yours"
        } else {
            ""
        };
        lines.push(format!(
            "  {state}  {}  {touched}{stale_note}{yours}",
            entry.request.label
        ));
    }
    Ok(lines.join("\n"))
}

/// Reserve a place, or require the head reservation for a non-waiting check.
/// A bare check with no queue needs neither a ticket nor a supervisor.
pub fn reserve(dir: &Path, root: &Path, stale: Duration, join: bool) -> Result<Option<PathBuf>> {
    if !join && !dir.try_exists()? {
        return Ok(None);
    }
    let label = label(root)?;
    let root = root.to_string_lossy().into_owned();
    std::fs::create_dir_all(dir)?;
    let _guard = transaction(dir)?;
    let entries = scan(dir, Some(stale))?;
    if let Some((index, entry)) = place(&entries, &root) {
        if !join && index != 0 {
            return fail(format!(
                "queue position {index}; run 'beamcraft-test-gate check --wait'"
            ));
        }
        if entry.request.pid.is_none() {
            touch(&entry.path)?;
        }
        return Ok(Some(entry.path.clone()));
    }
    if !join {
        return if entries.is_empty() {
            Ok(None)
        } else {
            fail(format!(
                "{} gate(s) are queued ahead; run 'beamcraft-test-gate check --wait'",
                entries.len()
            ))
        };
    }
    if entries.len() >= MAX_REQUESTS {
        return fail("the gate queue is full");
    }
    // Allocate the timestamp under the lock, including ties and backwards clock steps.
    let mut created_ms = now_ms()?;
    if let Some(last) = entries.last() {
        created_ms = created_ms.max(
            last.request
                .created_ms
                .checked_add(1)
                .ok_or("queue timestamp overflow")?,
        );
    }
    let path = dir.join(format!("{created_ms}-{}.json", std::process::id()));
    write(
        &path,
        &Request {
            root,
            label,
            created_ms,
            pid: None,
            state: String::new(),
        },
    )?;
    Ok(Some(path))
}

pub(crate) fn require_empty() -> Result<()> {
    let dir = directory()?;
    let stale = stale_after(std::env::var_os("BEAMCRAFT_GATE_QUEUE_STALE_SECS").as_deref())?;
    let _guard = transaction(&dir)?;
    if !scan(&dir, Some(stale))?.is_empty() {
        return fail("gate queue changed; run 'beamcraft-test-gate check --wait'");
    }
    Ok(())
}

/// Cancel a reservation or a waiting command, never an active gate.
pub fn release(dir: &Path, root: &str, stale: Duration) -> Result<()> {
    if dir.try_exists()? {
        let _guard = transaction(dir)?;
        let entries = scan(dir, Some(stale))?;
        if let Some((index, mine)) = place(&entries, root) {
            if index == 0 && mine.request.pid.is_some() {
                return fail("a gate owns this slot; stop that command before leaving the queue");
            }
            remove(&mine.path)?;
        }
    }
    Ok(())
}

/// Exclusive ownership of one request. Only the command running the gate can renew it.
pub struct Ticket {
    dir: PathBuf,
    path: PathBuf,
    request: Request,
    lease: File,
    last: Cell<Instant>,
}

impl Ticket {
    /// Claim exactly the reservation observed before launch. Never adopt its replacement.
    pub fn wait(dir: &Path, root: &str, path: &Path, stale: Duration) -> Result<Self> {
        let mut ticket = {
            let _guard = transaction(dir)?;
            let entries = scan(dir, Some(stale))?;
            let (_, entry) = place(&entries, root)
                .filter(|(_, e)| e.path == path)
                .ok_or("the gate queue request is gone")?;
            if entry.request.pid.is_some() {
                return fail("a command already owns this gate request");
            }
            let lease = process::lock_file(&path.with_extension("lease"))?;
            lease.try_lock()?;
            let mut request = entry.request.clone();
            request.pid = Some(std::process::id());
            request.state = "waiting".into();
            write(path, &request)?;
            Self {
                dir: dir.to_owned(),
                path: path.to_owned(),
                request,
                lease,
                last: Cell::new(Instant::now()),
            }
        };
        let mut said = None;
        loop {
            let (index, entries) = {
                let _guard = transaction(dir)?;
                let entries = scan(dir, Some(stale))?;
                let (index, _) = place(&entries, root)
                    .filter(|(_, e)| e.path == path)
                    .ok_or("the gate queue request is gone")?;
                ticket.tick()?;
                (index, entries)
            };
            if said != Some(index) {
                eprintln!("{}", headline(&entries, Some(index), per_gate(dir)));
                said = Some(index);
            }
            if index == 0 {
                ticket.state("waiting for lock")?;
                return Ok(ticket);
            }
            if !delay(POLL) {
                return fail("cancelled while waiting in the gate queue");
            }
        }
    }

    /// Hand the slot to a subsequent check from this checkout.
    pub fn reserve(mut self) -> Result<()> {
        let _guard = transaction(&self.dir)?;
        let mut reservation = self.request.clone();
        reservation.pid = None;
        reservation.state.clear();
        write(&self.path, &reservation)?;
        self.request = reservation;
        self.lease.unlock()?;
        let _ = std::fs::remove_file(self.path.with_extension("lease"));
        Ok(())
    }

    pub(crate) fn state(&mut self, state: &str) -> Result<()> {
        let _guard = transaction(&self.dir)?;
        let current: Request = serde_json::from_str(&read(&self.path)?)?;
        if current != self.request {
            return fail("gate queue ownership changed");
        }
        self.request.state = state.into();
        write(&self.path, &self.request)
    }

    // Called by the foreground control loops only, never by a timer thread.
    pub(crate) fn tick(&self) -> Result<()> {
        if self.last.get().elapsed() >= HEARTBEAT {
            touch(&self.path)?;
            self.last.set(Instant::now());
        }
        Ok(())
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        if self.request.pid.is_some()
            && let Ok(_guard) = transaction(&self.dir)
            && let Ok(text) = read(&self.path)
            && let Ok(current) = serde_json::from_str::<Request>(&text)
            && current.pid == self.request.pid
        {
            let _ = self.lease.unlock();
            let _ = remove(&self.path);
        }
    }
}

// Count observed silence, not wall-clock age. A stopped observer (e.g. system sleep)
// must see another full deadline of silence after waking before it can stop its child.
fn silence(previous: Duration, gap: Duration, renewed: bool) -> Duration {
    if renewed || gap > HEARTBEAT * 2 {
        Duration::ZERO
    } else {
        previous.saturating_add(gap)
    }
}

/// Supervise our own child only. No process is ever signalled using data from a request.
pub fn supervise(path: &Path, stale: Duration) -> Result<()> {
    let mut cmd = std::process::Command::new(std::env::current_exe()?);
    cmd.args(std::env::args_os().skip(1))
        .arg("--queue-ticket")
        .arg(path);
    let result = watch(&mut cmd.spawn()?, path, stale);
    if result.is_err()
        && let Some(dir) = path.parent()
        && let Ok(_guard) = transaction(dir)
    {
        // A killed runner cannot drop its ticket. Only prune unlocked entries.
        let _ = scan(dir, Some(stale));
    }
    result
}

fn watch(child: &mut std::process::Child, path: &Path, stale: Duration) -> Result<()> {
    let mut last = Instant::now();
    let mut seen = None;
    let mut silent = Duration::ZERO;
    loop {
        if let Some(status) = child.try_wait()? {
            return if status.success() {
                Ok(())
            } else {
                fail(format!("queued gate failed: {status}"))
            };
        }
        let stamp = std::fs::metadata(path).and_then(|m| m.modified()).ok();
        silent = silence(silent, last.elapsed(), stamp.is_some() && stamp != seen);
        last = Instant::now();
        if stamp.is_some() {
            seen = stamp;
        }
        if silent >= stale || process::CANCELLED.load(Ordering::Relaxed) {
            process::kill_tree(child);
            return fail(if silent >= stale {
                "queued gate stopped sending heartbeats"
            } else {
                "queued gate cancelled"
            });
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

pub(crate) struct Holder {
    pub(crate) ticket: Ticket,
    scope: Scope,
    norm: Option<Duration>,
    held: Instant,
    logged: bool,
}

impl Holder {
    pub(crate) fn start(ticket: Ticket, scope: Scope) -> Self {
        Self {
            norm: norm(&ticket.dir, scope, |run| run.gate_ms),
            ticket,
            scope,
            held: Instant::now(),
            logged: false,
        }
    }

    fn held_ms(&self) -> u64 {
        u64::try_from(self.held.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    fn run(&self, ok: bool, gate_ms: Option<u64>, slow: Vec<String>) -> Run {
        Run {
            ended_ms: now_ms().unwrap_or(0),
            label: self.ticket.request.label.clone(),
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
        match log(&self.ticket.dir, &run) {
            Ok(()) => self.logged = true,
            Err(error) => eprintln!("gate queue: cannot write the run log: {error}"),
        }
    }
}

impl Drop for Holder {
    fn drop(&mut self) {
        if !self.logged {
            let run = self.run(false, None, Vec::new());
            if let Err(error) = log(&self.ticket.dir, &run) {
                eprintln!("gate queue: cannot write the run log: {error}");
            }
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
pub(crate) fn quiet_window(ticket: &Ticket) -> Result<()> {
    quiet_after(load_average, |pause| {
        let start = Instant::now();
        while start.elapsed() < pause {
            ticket.tick()?;
            if !delay(HEARTBEAT.min(pause.saturating_sub(start.elapsed()))) {
                return fail("cancelled while waiting for a quiet machine");
            }
        }
        Ok(())
    })
}

/// Starts at once: this platform reports no load average to wait for.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(crate) fn quiet_window(_ticket: &Ticket) -> Result<()> {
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
    let mut previous = SystemTime::now();
    loop {
        let (one, five) = load()?;
        // Don't carry calm probes across sleep or a clock reset.
        if !previous.elapsed().is_ok_and(|elapsed| elapsed < APART * 2) {
            calm = 0;
        }
        previous = SystemTime::now();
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sleep_is_not_evidence_of_a_stall() {
        let almost = DEFAULT_STALE - HEARTBEAT;
        assert_eq!(silence(almost, DEFAULT_STALE * 2, false), Duration::ZERO);
        assert_eq!(silence(almost, HEARTBEAT, true), Duration::ZERO);
        assert_eq!(silence(almost, HEARTBEAT, false), DEFAULT_STALE);
    }

    #[test]
    #[allow(clippy::unwrap_used)]
    fn stalled_child_is_stopped_by_its_own_parent() {
        const ROLE: &str = "BEAMCRAFT_TEST_STALLED_FIXTURE";
        if std::env::var_os(ROLE).is_some() {
            std::thread::sleep(Duration::from_secs(30));
            return;
        }
        let exe = std::env::current_exe().unwrap();
        let mut child = std::process::Command::new(&exe)
            .args([
                "--exact",
                "queue::tests::stalled_child_is_stopped_by_its_own_parent",
            ])
            .env(ROLE, "1")
            .spawn()
            .unwrap();
        let error = watch(&mut child, &exe, Duration::from_millis(500)).unwrap_err();
        assert!(error.to_string().contains("stopped sending heartbeats"));
        assert!(!child.wait().unwrap().success());
    }
}

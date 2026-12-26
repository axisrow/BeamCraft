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
/// Only the oldest load-sensitive command takes these samples.
const PROBES: u8 = 3;
const APART: Duration = Duration::from_secs(30);
/// A binary gigabyte.
const GIB: u64 = 1 << 30;
/// Queue exits of one kind kept for the `--list` tail.
const DEPARTURES: usize = 5;
/// Longest stored and shown session label. It is display provenance, never a key.
const SESSION_CAP: usize = 64;
/// The run log inside the queue directory.
const RUNS: &str = "runs.log";

/// A reservation is never permission to start a build.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Place only; no gate command is trying to run.
    #[default]
    #[serde(alias = "", alias = "waiting")]
    Queued,
    /// Waiting for three calm samples, without the heavy lock.
    #[serde(alias = "waiting for quiet window")]
    WaitingLoad,
    /// Eligible, but another eligible command may be older.
    #[serde(alias = "waiting for lock")]
    Ready,
    /// Holds the cross-worktree heavy lock.
    Running,
}
use State::*;

impl State {
    fn name(self) -> &'static str {
        match self {
            Queued => "queued",
            WaitingLoad => "waiting for lower load",
            Ready => "ready",
            Running => "running",
        }
    }
}

/// The machine a gate is admitted into. Load is what a waiter sees; memory is what kills a run
/// (issue #870). Memory is read twice, because neither reading alone separates a death from an
/// idle day on the shared Mac: the recorded budget deaths ran at 6–11 GB of compressor and
/// 11–14 GiB of swap, and an idle machine keeps 8–9 GiB and 11–13 GiB of the same readings.
/// One setting, [`admission`], holds the ceilings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Admission {
    /// Ceiling on the one-minute load average.
    pub load1: f64,
    /// Ceiling on the five-minute load average.
    pub load5: f64,
    /// Ceiling on the bytes the compressor occupies.
    pub compressor: u64,
    /// Ceiling on the swap the machine has in use, in bytes.
    pub swap: u64,
}

impl Admission {
    /// Load ceilings where a working desktop idles (issue #882), and memory ceilings above what
    /// an idle machine keeps: on the shared Mac an idle day holds 8–9 GiB of compressor and
    /// 11–13 GiB of swap, and the recorded budget deaths ran at 6–11 GB and 11–14 GiB,
    /// overlapping those bands. The old load band of 4/5 never opened on a working day — the
    /// owner's interactive load holds 7–16 — which queued gates for hours; 8/10 is safe because
    /// the heavy phase runs below interactive priority (`taskpolicy -c utility` on macOS),
    /// sharing the CPU with foreground apps instead of starving them. The compressor is the
    /// primary memory ceiling and swap the passive second; each ceiling stops only the readings
    /// no idle machine reaches, and all are calibrated per machine through
    /// `BEAMCRAFT_GATE_ADMISSION`.
    pub const DEFAULT: Self = Self {
        load1: 8.0,
        load5: 10.0,
        compressor: 10 * GIB,
        swap: 13_824 * 1024 * 1024,
    };

    /// What holds a gate out on one reading. Memory is named first: it is what kills a run.
    pub(crate) fn held_by(self, sample: Sample) -> Option<Held> {
        let hot = sample.swap.is_some_and(|(used, _)| used >= self.swap)
            || sample
                .compressor
                .is_some_and(|used| used >= self.compressor);
        if hot {
            Some(Held::Memory)
        } else if sample
            .load
            .is_some_and(|(one, five)| one >= self.load1 || five >= self.load5)
        {
            Some(Held::Load)
        } else {
            None
        }
    }
}

/// What holds a waiting gate: the load, or the memory pressure that actually kills a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Held {
    /// A load average is over its ceiling.
    Load,
    /// The compressor or the swap in use is over its ceiling.
    Memory,
}

impl Held {
    /// What the other waiters read in `queue --list`.
    fn name(self) -> &'static str {
        match self {
            Self::Load => "waiting for lower load",
            Self::Memory => "waiting for memory pressure to ease",
        }
    }

    /// The verdict of one reading, in the probe log and in a refusal alike.
    fn verdict(self, sample: Sample, admission: Admission) -> String {
        match self {
            Self::Memory => format!(
                "memory pressure: {} (load {})",
                exceeded(sample, admission),
                load(sample.load)
            ),
            Self::Load => format!(
                "load {} is over {}/{}, {}",
                load(sample.load),
                admission.load1,
                admission.load5,
                memory(sample)
            ),
        }
    }
}

/// Each memory ceiling the reading is over, with the reading that crossed it.
fn exceeded(sample: Sample, admission: Admission) -> String {
    let mut exceeded = Vec::new();
    if let Some(used) = sample
        .compressor
        .filter(|used| *used >= admission.compressor)
    {
        exceeded.push(format!(
            "compressor {}, over the {} ceiling",
            size(used),
            size(admission.compressor)
        ));
    }
    if let Some((used, _)) = sample.swap.filter(|(used, _)| *used >= admission.swap) {
        exceeded.push(format!(
            "swap {}, over the {} ceiling",
            size(used),
            size(admission.swap)
        ));
    }
    exceeded.join(" and ")
}

/// One reading of the machine. What cannot be read is absent, which is never evidence of pressure.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sample {
    /// The one- and five-minute load averages.
    pub load: Option<(f64, f64)>,
    /// Bytes the compressor occupies.
    pub compressor: Option<u64>,
    /// Swap in use, and the size of the swap it was measured against.
    pub swap: Option<(u64, u64)>,
}

fn load(load: Option<(f64, f64)>) -> String {
    load.map_or_else(
        || "unreadable".to_owned(),
        |(one, five)| format!("{one:.2}/{five:.2}"),
    )
}

fn memory(sample: Sample) -> String {
    let compressor = sample
        .compressor
        .map_or_else(|| "unreadable".to_owned(), size);
    let swap = sample.swap.map_or_else(
        || "unreadable".to_owned(),
        |(used, total)| format!("{} of {} used", size(used), size(total)),
    );
    format!("compressor {compressor}, swap {swap}")
}

/// Parses `BEAMCRAFT_GATE_ADMISSION`: comma-separated `load1`, `load5`, `compressor` and `swap`
/// ceilings that replace the defaults one by one, for example `compressor=4G`. Unset or empty
/// keeps [`Admission::DEFAULT`]. A name or a value the gate does not know stops it, instead of
/// silently lifting a ceiling.
pub fn admission(value: Option<&OsStr>) -> Result<Admission> {
    let Some(text) = value.filter(|value| !value.is_empty()) else {
        return Ok(Admission::DEFAULT);
    };
    let mut admission = Admission::DEFAULT;
    for pair in text.to_string_lossy().split(',') {
        let (name, ceiling) = pair
            .trim()
            .split_once('=')
            .ok_or("BEAMCRAFT_GATE_ADMISSION holds name=value pairs")?;
        admission = match (name.trim(), ceiling.trim()) {
            ("load1", value) => number(value).ok().map(|load1| Admission { load1, ..admission }),
            ("load5", value) => number(value).ok().map(|load5| Admission { load5, ..admission }),
            ("swap", value) => bytes(value).map(|swap| Admission { swap, ..admission }),
            ("compressor", value) => {
                bytes(value).map(|compressor| Admission { compressor, ..admission })
            }
            _ => None,
        }
        .ok_or_else(|| {
            format!(
                "BEAMCRAFT_GATE_ADMISSION: {pair:?} is not load1, load5, compressor or swap with a number, or a byte count such as 8G"
            )
        })?;
    }
    Ok(admission)
}

/// Bytes as macOS prints swap: two decimals in the largest binary unit below 1024.
pub fn size(bytes: u64) -> String {
    let (mut value, mut unit) = (bytes as f64, "B");
    for next in ["K", "M", "G", "T"] {
        if value < 1024.0 {
            break;
        }
        value /= 1024.0;
        unit = next;
    }
    if unit == "B" {
        format!("{bytes}B")
    } else {
        format!("{value:.2}{unit}")
    }
}

/// Parses a byte count with an optional binary unit, as macOS prints swap and the admission
/// setting writes a ceiling: `8G`, `10507.88M`, `4096`.
pub fn bytes(text: &str) -> Option<u64> {
    let text = text.trim();
    let digits: String = text
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let scale = match text
        .chars()
        .skip(digits.len())
        .collect::<String>()
        .to_ascii_uppercase()
        .as_str()
    {
        "" | "B" => 1.0,
        "K" | "KB" => 1024.0,
        "M" | "MB" => 1024.0 * 1024.0,
        "G" | "GB" => GIB as f64,
        "T" | "TB" => GIB as f64 * 1024.0,
        _ => return None,
    };
    let total = digits.parse::<f64>().ok()? * scale;
    (total.is_finite() && total >= 0.0).then_some(total.round() as u64)
}

/// Swap in use and its size from `sysctl -n vm.swapusage`, which prints
/// `total = 11264.00M  used = 10507.88M  free = 756.12M  (encrypted)`.
pub fn swapusage(text: &str) -> Option<(u64, u64)> {
    let field = |key: &str| {
        text.split_once(&format!("{key} = "))
            .and_then(|(_, rest)| rest.split_whitespace().next())
            .and_then(bytes)
    };
    Some((field("used")?, field("total")?))
}

/// Swap in use and its size from `/proc/meminfo`, which counts `SwapTotal` and `SwapFree` in kB.
pub fn meminfo(text: &str) -> Option<(u64, u64)> {
    let kb = |key: &str| {
        text.lines().find_map(|line| {
            line.strip_prefix(key)
                .and_then(|rest| rest.trim().strip_suffix("kB"))
                .and_then(|kb| kb.trim().parse::<u64>().ok())
        })
    };
    let total = kb("SwapTotal:")?;
    Some((total.checked_sub(kb("SwapFree:")?)? * 1024, total * 1024))
}

/// Bytes the compressor occupies, from `vm_stat`: the page size of its first line and its
/// `Pages occupied by compressor` line.
pub fn compressor(text: &str) -> Option<u64> {
    let number = |line: Option<&str>| {
        line.and_then(|line| {
            line.split(|c: char| !c.is_ascii_digit())
                .find(|field| !field.is_empty())
        })
        .and_then(|number| number.parse::<u64>().ok())
    };
    let pages = text
        .lines()
        .find(|line| line.starts_with("Pages occupied by compressor"));
    number(text.lines().next())?.checked_mul(number(pages)?)
}

// `BEAMCRAFT_GATE_TEST_SWAP_USED` and `BEAMCRAFT_GATE_TEST_COMPRESSOR_USED` show the conformance
// fixtures a machine under memory pressure. They can only add a hold or a refusal, never mask one.
fn forced(name: &str) -> Option<u64> {
    std::env::var_os(name).and_then(|value| bytes(&value.to_string_lossy()))
}

fn pressured(reading: Option<(u64, u64)>) -> Option<(u64, u64)> {
    let forced = forced("BEAMCRAFT_GATE_TEST_SWAP_USED");
    match (reading, forced) {
        (Some((used, total)), Some(forced)) => Some((used.max(forced), total.max(forced))),
        (None, forced) => forced.map(|forced| (forced, forced)),
        (reading, None) => reading,
    }
}

fn compressed(reading: Option<u64>) -> Option<u64> {
    reading.max(forced("BEAMCRAFT_GATE_TEST_COMPRESSOR_USED"))
}

/// The machine as it is now, on Linux: `/proc/loadavg` and `/proc/meminfo`; it has no compressor.
#[cfg(target_os = "linux")]
pub(crate) fn pressure() -> Sample {
    #[cfg(test)]
    if let Some(sample) = tests::sample() {
        return sample;
    }
    let file = |path: &str| read(Path::new(path)).ok();
    Sample {
        load: file("/proc/loadavg").and_then(|text| loads(&text).ok()),
        compressor: compressed(None),
        swap: pressured(file("/proc/meminfo").and_then(|text| meminfo(&text))),
    }
}

/// The machine as it is now, on macOS: `sysctl` answers the load averages and the swap, and
/// `vm_stat` the compressor.
#[cfg(target_os = "macos")]
pub(crate) fn pressure() -> Sample {
    #[cfg(test)]
    if let Some(sample) = tests::sample() {
        return sample;
    }
    // An unreadable machine is an answer, not a diagnostic: nothing reaches the gate's output.
    let read = |program: &str, args: &[&str]| {
        crate::capture_quiet(std::process::Command::new(program).args(args)).ok()
    };
    let text = read("sysctl", &["-n", "vm.loadavg", "vm.swapusage"]);
    Sample {
        load: text
            .as_deref()
            .and_then(|text| text.lines().next())
            .and_then(|line| loads(line).ok()),
        compressor: compressed(read("vm_stat", &[]).as_deref().and_then(compressor)),
        swap: pressured(text.as_deref().and_then(swapusage)),
    }
}

/// The machine as it is now, where nothing can be read: no reading holds a gate, and only the
/// fixture hooks can.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(crate) fn pressure() -> Sample {
    Sample {
        load: None,
        compressor: compressed(None),
        swap: pressured(None),
    }
}

/// The queue-free gate's guard: one reading, and a refusal before any stage while the machine is
/// over a ceiling. A gate outside the queue has no turn to wait for, so it does not wait.
pub fn refuse_loaded(admission: Admission) -> Result<()> {
    let sample = pressure();
    match admission.held_by(sample) {
        Some(held) => fail(format!(
            "guard: {}; no stage was started. Wait for the machine to calm down, or move the ceiling in BEAMCRAFT_GATE_ADMISSION",
            held.verdict(sample, admission)
        )),
        None => Ok(()),
    }
}

/// The most compressor and the most swap a gate's stages saw. The outcome of a failed run is
/// judged on these peaks, not on a reading taken after its kills freed the memory.
#[derive(Default)]
pub struct Peak {
    compressor: Cell<Option<u64>>,
    swap: Cell<Option<u64>>,
    pressure_level: Cell<Option<u8>>,
    load: Cell<Option<(f64, f64)>>,
    last: Cell<Option<Instant>>,
}

impl Peak {
    /// Called by every stage loop; reads the machine at most once per heartbeat.
    pub(crate) fn note(&self) {
        if self
            .last
            .get()
            .is_none_or(|last| last.elapsed() >= HEARTBEAT)
        {
            self.last.set(Some(Instant::now()));
            let sample = pressure();
            #[cfg(target_os = "macos")]
            if let Ok(reading) = crate::capture_quiet(
                std::process::Command::new("/usr/sbin/sysctl")
                    .args(["-n", "kern.memorystatus_vm_pressure_level"]),
            ) {
                self.pressure_level
                    .set(self.pressure_level.get().max(reading.parse().ok()));
            }
            self.compressor
                .set(self.compressor.get().max(sample.compressor));
            self.swap
                .set(self.swap.get().max(sample.swap.map(|(used, _)| used)));
            if let Some((one, five)) = sample.load {
                let (a, b) = self.load.get().unwrap_or_default();
                self.load.set(Some((one.max(a), five.max(b))));
            }
        }
    }

    /// Whether the compressor or the swap peaked over its ceiling while the stages ran.
    pub fn over(&self, admission: Admission) -> bool {
        let (compressor, swap) = self.peaks();
        compressor >= admission.compressor || swap >= admission.swap
    }

    /// The peaks of the compressor and of the swap, in bytes.
    pub fn peaks(&self) -> (u64, u64) {
        (
            self.compressor.get().unwrap_or_default(),
            self.swap.get().unwrap_or_default(),
        )
    }

    // Unavailable sensors (for example the macOS compressor on Linux) stay
    // null in the measurement, distinct from an observed zero.
    pub(crate) fn measurements(&self) -> serde_json::Value {
        serde_json::json!({
            "peak_compressor_bytes": self.compressor.get(),
            "peak_swap_bytes": self.swap.get(),
            "peak_macos_pressure_level": self.pressure_level.get(),
            "peak_load_1m": self.load.get().map(|(one, _)| one),
            "peak_load_5m": self.load.get().map(|(_, five)| five)
        })
    }
}

/// One worktree's place in the queue. A worktree holds at most one request, and the
/// modification time of its file is the heartbeat that keeps the place.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
    /// Current activity; not inferred from queue position.
    #[serde(default)]
    pub state: State,
    /// Last streak published by the elected sampler.
    #[serde(default)]
    pub calm: u8,
    /// What held the gate at its last sample; absent once a sample was calm.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<Held>,
    /// The reading that crossed a memory ceiling, for the peers reading `queue --list`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_reason: Option<String>,
    /// Wall time of admission, present only for a running gate.
    #[serde(default)]
    pub started_ms: Option<u64>,
    /// Optional display-only session label, never an ownership key: the OS lease
    /// proves ownership and queue identity stays root plus creation time ([issue
    /// #841](https://github.com/axisrow/BeamCraft/issues/841)).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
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
    /// Total wait before admission. Older logs included this in held_ms.
    pub wait_ms: Option<u64>,
    /// Part of the wait spent probing for a calm machine.
    #[serde(default)]
    pub load_ms: u64,
    /// Actual time occupying the gate, not time waiting to start.
    pub held_ms: u64,
    /// Sum of the recorded stage durations; absent when the gate wrote no report.
    pub gate_ms: Option<u64>,
    /// Tests slower than `SLOW_TEST`, slowest first.
    pub slow: Vec<String>,
    /// The most compressor in use while the stages ran, in bytes; absent in logs older than
    /// issue #876.
    #[serde(default)]
    pub peak_compressor: u64,
    /// The most swap in use while the stages ran, in bytes; absent in logs older than issue #870.
    #[serde(default)]
    pub peak_swap: u64,
    /// The run failed because the machine ran out of memory, not because of what it verified:
    /// the tests stage alone failed, every failing case was a budget kill, and memory peaked
    /// over a ceiling.
    #[serde(default)]
    pub memory_pressure: bool,
}

/// Why a request left the queue without becoming a finished gate. The vocabulary is
/// deliberately open: a later exit kind joins without changing any reader.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Exit {
    /// The command or its owner gave the place up.
    Released,
    /// The heartbeat went silent past the stale ceiling.
    Expired,
    /// The OS lease was free although the file still looked live.
    LostLease,
}
impl Exit {
    fn name(self) -> &'static str {
        match self {
            Exit::Released => "released",
            Exit::Expired => "expired reservation",
            Exit::LostLease => "lost lease",
        }
    }
}

/// One queue exit without a finished gate, a line of the run log: waiters read why a
/// request vanished instead of asking ([issue #841](https://github.com/axisrow/BeamCraft/issues/841)).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Departure {
    /// Wall-clock milliseconds when the request left the queue.
    pub ended_ms: u64,
    /// Branch the request was waiting for.
    pub label: String,
    /// Why it left.
    pub exit: Exit,
    /// Wall-clock milliseconds when the request was created.
    pub created_ms: u64,
}

struct Entry {
    path: PathBuf,
    request: Request,
    age: Duration,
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
    let ms = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
    Ok(u64::try_from(ms)?)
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
    Ok(modified.elapsed().unwrap_or_default())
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
    let file = process::lock_file(&lease)?;
    Ok(Some(!process::try_take(&file)?))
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
        if let Some(stale) = prune {
            let lease = leased(&entry.path)?;
            if !lease.unwrap_or(entry.age <= stale) {
                depart(
                    dir,
                    &entry.request,
                    if lease.is_some() {
                        Exit::LostLease
                    } else {
                        Exit::Expired
                    },
                );
                remove(&entry.path)?;
            } else {
                live.push(entry);
            }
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
    norm(dir, Scope::Full, |r| {
        r.wait_ms.map(|_| r.held_ms).or(r.gate_ms)
    })
    .unwrap_or(DEFAULT_GATE)
}

/// What a finished gate leaves in the log: the tests to speed up, and a run far above the norm.
pub fn warnings(run: &Run, norm: Option<Duration>) -> Vec<String> {
    let mut warnings = Vec::new();
    if !run.slow.is_empty() {
        let names = run.slow.get(..LISTED).unwrap_or(&run.slow);
        let listed = names.join(", ");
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

/// Appends one whole line to the run log in a single write. Concurrent appenders —
/// a finished gate under the heavy lock, a prune or release under queue.lock — must
/// never interleave: two glued JSON lines would lose both entries from the evidence.
fn append_line(dir: &Path, mut line: String) -> std::io::Result<()> {
    use std::io::Write;
    line.push('\n');
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join(RUNS))
        .and_then(|mut file| file.write_all(line.as_bytes()))
}

fn log(dir: &Path, run: &Run) -> Result<()> {
    append_line(dir, serde_json::to_string(run)?)?;
    Ok(())
}

/// Appends a queue exit to the run log, best effort: the departure is evidence for the
/// other waiters, never a condition any queue command depends on.
fn depart(dir: &Path, request: &Request, exit: Exit) {
    let Ok(ended_ms) = now_ms() else {
        return;
    };
    let line = Departure {
        ended_ms,
        label: request.label.clone(),
        exit,
        created_ms: request.created_ms,
    };
    let Ok(text) = serde_json::to_string(&line) else {
        return;
    };
    let _ = append_line(dir, text);
}

/// The most recent queue exits, newest first, up to `limit`.
fn departures(dir: &Path, limit: usize) -> Vec<Departure> {
    let Ok(text) = read(&dir.join(RUNS)) else {
        return Vec::new();
    };
    text.lines()
        .rev()
        .filter_map(|line| serde_json::from_str::<Departure>(line).ok())
        .take(limit)
        .collect()
}

/// Who a request belongs to: branch, short worktree name and the optional session
/// label. The session label is provenance for people ([issue #841](https://github.com/axisrow/BeamCraft/issues/841));
/// ownership stays with the OS lease, never with an environment value.
fn who(request: &Request) -> String {
    let worktree = Path::new(&request.root).file_name().map_or_else(
        || request.root.clone(),
        |name| name.to_string_lossy().into_owned(),
    );
    match &request.session {
        Some(session) => {
            let session: String = session.chars().take(SESSION_CAP).collect();
            format!("{} ({}, session {session})", request.label, worktree)
        }
        None => format!("{} ({})", request.label, worktree),
    }
}

fn headline(entries: &[Entry], mine: Option<usize>, per_gate: Duration) -> String {
    let owner = entries.iter().find(|e| e.request.state == Running);
    let status = match owner {
        Some(e) => format!("running: {}, heartbeat {}", who(&e.request), ago(e.age)),
        None => "no queued gate running".into(),
    };
    let position = match mine {
        Some(i) if entries.get(i).is_some_and(|e| e.request.state == Running) => {
            "slot is yours".into()
        }
        Some(i) => {
            let state = entries.get(i).map(|e| e.request.state);
            let earlier = entries
                .iter()
                .take(i)
                .filter(|e| {
                    e.request.state == Ready
                        || (state != Some(Ready) && e.request.state == WaitingLoad)
                })
                .count();
            let ahead = earlier + usize::from(owner.is_some());
            let eta = per_gate.saturating_mul(u32::try_from(ahead).unwrap_or(u32::MAX));
            format!("position {i}, eta ~{} excluding load wait", ago(eta))
        }
        None => format!("{} request(s)", entries.len()),
    };
    format!(
        "gate queue: {position} ({} per gate); {status}",
        ago(per_gate)
    )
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
    let now = now_ms()?;
    let duration = |ms| ago(Duration::from_millis(ms));
    let calm = entries
        .iter()
        .find(|e| e.request.state == WaitingLoad)
        .map_or(0, |e| e.request.calm);
    for (index, entry) in entries.iter().enumerate() {
        let r = &entry.request;
        let wait = r.started_ms.unwrap_or(now).saturating_sub(r.created_ms);
        // A waiter held by memory says what it saw, where its peers read why nothing starts.
        let waiting = match r.held.filter(|_| r.state == WaitingLoad) {
            Some(Held::Memory) => format!(
                "waiting for memory pressure to ease: {}",
                r.held_reason
                    .as_deref()
                    .unwrap_or("a reading is over its ceiling")
            ),
            Some(held) => Held::name(held).to_owned(),
            None => r.state.name().to_owned(),
        };
        let mut detail = format!("{waiting}; wait {}", duration(wait));
        if let Some(started) = r.started_ms {
            let elapsed = duration(now.saturating_sub(started));
            detail.push_str(&format!(", run {elapsed}"));
        } else if r.state == WaitingLoad {
            detail.push_str(&format!(", {calm}/{PROBES} calm"));
        }
        if let Some(pid) = r.pid {
            detail.push_str(&format!(", pid {pid}, heartbeat {}", ago(entry.age)));
        }
        let stale_note = if entry.age > stale { " (stale)" } else { "" };
        let yours = if Some(index) == mine {
            "  <- yours"
        } else {
            ""
        };
        let number = index + 1;
        lines.push(format!(
            "  #{number}  {}  {detail}{stale_note}{yours}",
            who(r)
        ));
    }
    for departure in departures(dir, DEPARTURES) {
        lines.push(format!(
            "  - {}: {} (waited {}, {} ago)",
            departure.exit.name(),
            departure.label,
            ago(Duration::from_millis(
                departure.ended_ms.saturating_sub(departure.created_ms)
            )),
            ago(Duration::from_millis(
                now.saturating_sub(departure.ended_ms)
            )),
        ));
    }
    Ok(lines.join("\n"))
}

/// Automatic waiting is local to this clone and to orchestrated checks.
pub(crate) fn automatic(root: &Path) -> Result<bool> {
    if std::env::var_os("AO_SESSION_ID").is_none_or(|id| id.is_empty())
        || std::env::var_os("GITHUB_ACTIONS").is_some()
    {
        return Ok(false);
    }
    Ok(crate::git(
        root,
        &[
            "config",
            "--local",
            "--type=bool",
            "--default=false",
            "--get",
            "beamcraft.gateQueue",
        ],
    )? == "true")
}

/// Reserve or reuse this checkout's place in the queue.
pub fn reserve(dir: &Path, root: &Path, stale: Duration) -> Result<PathBuf> {
    let label = label(root)?;
    let root = root.to_string_lossy().into_owned();
    std::fs::create_dir_all(dir)?;
    let _guard = transaction(dir)?;
    let entries = scan(dir, Some(stale))?;
    if let Some((_, entry)) = place(&entries, &root) {
        if entry.request.pid.is_none() {
            touch(&entry.path)?;
        }
        return Ok(entry.path.clone());
    }
    if entries.len() >= MAX_REQUESTS {
        return fail("the gate queue is full");
    }
    // Allocate the timestamp under the lock, including ties and backwards clock steps.
    let mut created_ms = now_ms()?;
    if let Some(last) = entries.last() {
        let prev = last.request.created_ms;
        created_ms = created_ms.max(prev.checked_add(1).ok_or("queue timestamp overflow")?);
    }
    let session = std::env::var("AO_SESSION_ID")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .map(|value| value.trim().chars().take(SESSION_CAP).collect::<String>());
    let path = dir.join(format!("{created_ms}-{}.json", std::process::id()));
    let request = Request {
        root,
        label,
        created_ms,
        session,
        ..Request::default()
    };
    write(&path, &request)?;
    Ok(path)
}

/// Cancel a reservation or a waiting command, never an active gate.
pub fn release(dir: &Path, root: &str, stale: Duration) -> Result<()> {
    if dir.try_exists()? {
        let _guard = transaction(dir)?;
        let entries = scan(dir, Some(stale))?;
        if let Some((_, mine)) = place(&entries, root) {
            if mine.request.state == Running {
                return fail("a gate owns this slot; stop that command before leaving the queue");
            }
            depart(dir, &mine.request, Exit::Released);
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
    stale: Duration,
}

impl Ticket {
    /// Claim exactly the reservation observed before launch. Never adopt its replacement.
    pub(crate) fn claim(
        dir: &Path,
        root: &str,
        path: &Path,
        stale: Duration,
        state: State,
    ) -> Result<Self> {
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
        request.state = state;
        write(path, &request)?;
        Ok(Self {
            dir: dir.to_owned(),
            path: path.to_owned(),
            request,
            lease,
            last: Cell::new(Instant::now()),
            stale,
        })
    }

    fn position(&self, entries: &[Entry]) -> Result<usize> {
        entries
            .iter()
            .position(|e| e.path == self.path && e.request == self.request)
            .ok_or_else(|| "the gate queue request is gone".into())
    }

    fn observe(&self, said: &mut Option<usize>) -> Result<(usize, Vec<Entry>)> {
        if process::CANCELLED.load(Ordering::Relaxed) {
            return fail("cancelled while waiting in the gate queue");
        }
        let guard = transaction(&self.dir)?;
        let entries = scan(&self.dir, Some(self.stale))?;
        let index = self.position(&entries)?;
        self.tick()?;
        drop(guard);
        if *said != Some(index) {
            eprintln!("{}", headline(&entries, Some(index), per_gate(&self.dir)));
            *said = Some(index);
        }
        Ok((index, entries))
    }

    /// Wait for a place to prepare the checkout, never for exclusive use of the gate.
    pub fn wait(dir: &Path, root: &str, path: &Path, stale: Duration) -> Result<Self> {
        let ticket = Self::claim(dir, root, path, stale, Queued)?;
        let mut said = None;
        loop {
            let (index, entries) = ticket.observe(&mut said)?;
            if !entries.iter().enumerate().any(|(i, e)| {
                e.request.state == Running || (i < index && e.request.state != WaitingLoad)
            }) {
                return Ok(ticket);
            }
            pause()?;
        }
    }

    /// Leave a non-exclusive reservation for a subsequent check.
    pub fn reserve(mut self) -> Result<()> {
        let _guard = transaction(&self.dir)?;
        self.position(&scan(&self.dir, Some(self.stale))?)?;
        self.request.pid = None;
        write(&self.path, &self.request)?;
        self.lease.unlock()?;
        let _ = std::fs::remove_file(self.path.with_extension("lease"));
        Ok(())
    }

    // Only the oldest load-sensitive ticket samples. An unrelated ready ticket
    // skips those waiting for load, but never a running or older ready command.
    fn turn(&self, entries: &[Entry], index: usize, quiet: bool) -> bool {
        !entries.iter().enumerate().any(|(i, e)| {
            e.request.state == Running
                || (i < index
                    && e.age <= self.stale
                    && (e.request.state == Ready || (quiet && e.request.state == WaitingLoad)))
        })
    }

    fn publish(
        &mut self,
        state: State,
        calm: u8,
        held: Option<Held>,
        reason: Option<String>,
    ) -> Result<()> {
        if self.request.state != state
            || self.request.calm != calm
            || self.request.held != held
            || self.request.held_reason != reason
        {
            let _guard = transaction(&self.dir)?;
            self.position(&scan(&self.dir, Some(self.stale))?)?;
            self.request.state = state;
            self.request.calm = calm;
            self.request.held = held;
            self.request.held_reason = reason;
            write(&self.path, &self.request)?;
        }
        Ok(())
    }

    fn admit(&mut self, quiet: bool, admission: Admission) -> Result<(File, u64)> {
        let heavy = process::heavy_path()?;
        let mut window = Window::default();
        let mut said = None;
        let mut load_ms = 0u64;
        loop {
            let (index, entries) = self.observe(&mut said)?;
            let turn = self.turn(&entries, index, quiet);
            if turn && (!quiet || window.sample(clock(), pressure, admission)) {
                self.publish(Ready, window.calm, None, None)?;
                if let Some(lock) = process::try_take_heavy(&heavy)?
                    && self.confirm(quiet, &window, admission)?
                {
                    return Ok((lock, load_ms));
                }
                window = Window::default();
            } else if !turn {
                window = Window::default();
            }
            if quiet {
                self.publish(WaitingLoad, window.calm, window.held, window.reason.clone())?;
            }
            let start = Instant::now();
            pause()?;
            if turn && quiet {
                load_ms = load_ms.saturating_add(millis(start.elapsed()));
            }
        }
    }

    // Called with heavy.lock, never sleeping or probing under queue.lock.
    fn confirm(&mut self, quiet: bool, window: &Window, admission: Admission) -> Result<bool> {
        if quiet && admission.held_by(pressure()).is_some() {
            return Ok(false);
        }
        let guard = process::lock_file(&self.dir.join("queue.lock"))?;
        if !process::try_take(&guard)? {
            return Ok(false);
        }
        let entries = scan(&self.dir, Some(self.stale))?;
        let index = self.position(&entries)?;
        if (quiet && window.age(clock()) >= APART)
            || process::CANCELLED.load(Ordering::Relaxed)
            || !self.turn(&entries, index, quiet)
        {
            return Ok(false);
        }
        self.request.state = Running;
        self.request.started_ms = Some(now_ms()?);
        write(&self.path, &self.request)?;
        Ok(true)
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
            // A finished gate already tells its story in the run log; only a place
            // given up before admission needs the release line.
            if self.request.state != Running {
                depart(&self.dir, &self.request, Exit::Released);
            }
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
    pub(crate) lock: File,
    held: Instant,
    run: Run,
}

impl Holder {
    pub(crate) fn start(mut ticket: Ticket, admission: Admission) -> Result<Self> {
        let quiet = ticket.request.state == WaitingLoad;
        let (lock, load_ms) = ticket.admit(quiet, admission)?;
        let r = &ticket.request;
        let run = Run {
            label: r.label.clone(),
            scope: Scope::Full, // replaced by the scope verified under the lock
            ok: false,
            ended_ms: 0,
            held_ms: 0,
            load_ms,
            wait_ms: r.started_ms.map(|t| t.saturating_sub(r.created_ms)),
            gate_ms: None,
            slow: vec![],
            peak_compressor: 0,
            peak_swap: 0,
            memory_pressure: false,
        };
        eprintln!("gate queue: slot is yours");
        #[cfg(test)]
        tests::step("running")?;
        Ok(Self {
            ticket,
            lock,
            held: Instant::now(),
            run,
        })
    }

    /// Closes the run's evidence: the peaks of the compressor and the swap its stages saw, and
    /// `memory_pressure`, which says the machine, not the change, ended it.
    pub(crate) fn record(
        &mut self,
        scope: Scope,
        gate_ms: u64,
        slow: Vec<String>,
        ok: bool,
        peak: &Peak,
        memory_pressure: bool,
    ) {
        self.run.scope = scope;
        self.run.ok = ok;
        self.run.gate_ms = Some(gate_ms);
        self.run.slow = slow;
        (self.run.peak_compressor, self.run.peak_swap) = peak.peaks();
        self.run.memory_pressure = memory_pressure;
        let baseline = norm(&self.ticket.dir, self.run.scope, |r| r.gate_ms);
        for warning in warnings(&self.run, baseline) {
            eprintln!("gate: warning: {warning}");
        }
    }
}

impl Drop for Holder {
    fn drop(&mut self) {
        self.run.ended_ms = now_ms().unwrap_or(0);
        self.run.held_ms = millis(self.held.elapsed());
        if let Err(error) = log(&self.ticket.dir, &self.run) {
            eprintln!("gate queue: cannot write the run log: {error}");
        }
        eprintln!(
            "gate queue: released the slot after {}",
            ago(self.held.elapsed())
        );
    }
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

fn pause() -> Result<()> {
    #[cfg(test)]
    if tests::scripted() {
        return tests::step("waiting");
    }
    for _ in 0..POLL.as_millis() / SLICE.as_millis() {
        if process::CANCELLED.load(Ordering::Relaxed) {
            return fail("cancelled while waiting in the gate queue");
        }
        std::thread::sleep(SLICE);
    }
    Ok(())
}

#[derive(Default)]
struct Window {
    last: Option<SystemTime>,
    calm: u8,
    held: Option<Held>,
    reason: Option<String>,
}

impl Window {
    fn age(&self, now: SystemTime) -> Duration {
        self.last
            .and_then(|t| now.duration_since(t).ok())
            .unwrap_or(Duration::MAX)
    }

    /// Takes one spaced sample of the machine. A hot load or hot memory resets the streak; either
    /// way the log names what holds the gate.
    fn sample(
        &mut self,
        now: SystemTime,
        read: impl FnOnce() -> Sample,
        admission: Admission,
    ) -> bool {
        if self.age(now) < APART {
            return false;
        }
        if self.age(now) >= APART * 2 {
            self.calm = 0;
        }
        let sample = read();
        self.last = Some(now);
        self.held = admission.held_by(sample);
        self.reason = self
            .held
            .filter(|held| *held == Held::Memory)
            .map(|_| exceeded(sample, admission));
        self.calm = if self.held.is_none() {
            self.calm.saturating_add(1)
        } else {
            0
        };
        let probes = format!("{} of {PROBES} calm probes", self.calm);
        eprintln!(
            "gate: {}",
            match self.held {
                Some(held) => format!("{}, holding; {probes}", held.verdict(sample, admission)),
                None => format!("load {}, {}; {probes}", load(sample.load), memory(sample)),
            }
        );
        self.calm >= PROBES
    }
}

fn clock() -> SystemTime {
    #[cfg(test)]
    if tests::scripted() {
        return UNIX_EPOCH + Duration::from_secs(tests::seconds());
    }
    SystemTime::now()
}

/// Parses the one- and five-minute load averages of `/proc/loadavg` or `sysctl -n vm.loadavg`.
pub fn loads(text: &str) -> Result<(f64, f64)> {
    let mut fields = text.trim().trim_matches(['{', '}']).split_whitespace();
    let mut next = || -> Result<f64> { number(fields.next().ok_or("missing load average")?) };
    Ok((next()?, next()?))
}

fn number(text: &str) -> Result<f64> {
    let value = text.parse::<f64>()?;
    if !value.is_finite() || value < 0.0 {
        return fail("invalid load average");
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;
    static TIME: AtomicU64 = AtomicU64::new(0);
    pub(super) fn seconds() -> u64 {
        TIME.load(Ordering::Relaxed)
    }
    pub(super) fn scripted() -> bool {
        std::env::var_os("GATE_TEST_CLOCK").is_some()
    }

    // The libtest subprocess answers with scripted load and no memory readings.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(super) fn sample() -> Option<Sample> {
        scripted().then(|| Sample {
            load: Some(if seconds() < 4 * 3600 {
                (12.0, 11.0)
            } else {
                (1.0, 2.0)
            }),
            ..Sample::default()
        })
    }

    // Only the libtest subprocess has a controlled clock. Production has no test flags.
    pub(super) fn step(name: &str) -> Result<()> {
        if !scripted() {
            return Ok(());
        }
        println!("tick:{name}");
        let mut line = String::new();
        std::io::stdin().read_line(&mut line)?;
        TIME.store(line.trim().parse()?, Ordering::Relaxed);
        if seconds() >= 6 * 3600 && std::env::var("GATE_TEST_CLOCK")? != "worker" {
            // The scheduled Mac monitor uses this same cancellation signal.
            process::CANCELLED.store(true, Ordering::Relaxed);
        }
        Ok(())
    }

    #[test]
    #[allow(clippy::unwrap_used, clippy::indexing_slicing)]
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn scheduled_cli() -> Result<()> {
        use std::{
            io::{BufRead, BufReader, Write},
            process::{Child, ChildStdout, Command, Stdio},
        };
        if let Ok(role) = std::env::var("GATE_TEST_CLOCK") {
            let path = crate::git(Path::new("."), &["rev-parse", "--show-toplevel"])?;
            let ticket = reserve(&directory()?, Path::new(&path), DEFAULT_STALE)?;
            let mut args = vec!["check", "--wait", "--base", "HEAD"];
            args.extend(["--queue-ticket", ticket.to_str().unwrap()]);
            step("joined")?;
            // Model a scheduled check with its own admission policy, independent of load.
            if role == "eligible" {
                args.push("--no-quiet-window");
            }
            return crate::cli::run(args.into_iter().map(str::to_string));
        }
        let tmp = std::env::temp_dir().join(format!("gate-cli-{}", std::process::id()));
        std::fs::create_dir(&tmp)?;
        let dir = tmp.join(".beamcraft-test-gate/queue");
        struct Actor(Child, BufReader<ChildStdout>);
        impl Actor {
            fn advance(&mut self, sec: u64, event: &str) {
                if sec != 0 {
                    writeln!(self.0.stdin.as_mut().unwrap(), "{sec}").unwrap();
                }
                if event == "exit" {
                    assert!(!self.0.wait().unwrap().success());
                    return;
                }
                let mut line = String::new();
                while !line.contains("tick:") {
                    assert_ne!(self.1.read_line(&mut line).unwrap(), 0);
                }
                assert!(line.contains(event), "{line}");
            }
        }
        for policy in ["eligible", "blocked"] {
            let actor = |role: &str| -> Result<Actor> {
                let root = tmp.join(format!("{role}-{policy}"));
                std::fs::create_dir(&root)?;
                crate::git(&root, &["init", "-q", "-b", role])?;
                let who = ["-c", "user.name=test", "-c", "user.email=t@example.invalid"];
                let commit = ["commit", "-qm", "init", "--allow-empty"];
                crate::git(&root, &[&who[..], &commit[..]].concat())?;
                let mut cmd = Command::new(std::env::current_exe()?);
                cmd.args(["--exact", "queue::tests::scheduled_cli", "--nocapture"])
                    .env("XDG_CACHE_HOME", &tmp)
                    .env("BEAMCRAFT_CONFIG_DIR", tmp.join("gate-config"))
                    .env_remove("BEAMCRAFT_GATE_QUEUE_STALE_SECS")
                    .env("GATE_TEST_CLOCK", role)
                    .current_dir(root);
                let mut child = cmd
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .spawn()?;
                let output = BufReader::new(child.stdout.take().unwrap());
                Ok(Actor(child, output))
            };
            let mut a = actor("worker")?;
            a.advance(0, "joined");
            a.advance(8700, "waiting"); // 02:25
            let snapshot = || scan(&dir, None).unwrap();
            let ticket = snapshot().remove(0);
            let heavy = process::lock_file(&tmp.join(".beamcraft-test-gate/heavy.lock"))?;
            heavy.try_lock()?;
            heavy.unlock()?;
            let mut b = actor(policy)?;
            b.advance(0, "joined");
            if policy == "eligible" {
                b.advance(13500, "running"); // 03:45
                let runner = &snapshot()[1].request;
                assert_eq!(runner.state, Running);
                let view = listing(&dir, Some(&runner.root), DEFAULT_STALE)?;
                assert!(view.contains("slot is yours"), "{view}");
                assert!(!view.contains("eta ~"), "{view}");
                assert!(matches!(
                    heavy.try_lock(),
                    Err(std::fs::TryLockError::WouldBlock)
                ));
                assert!(release(&dir, &runner.root, DEFAULT_STALE).is_err());
                for at in [14400, 14430, 14460] {
                    a.advance(at, "waiting");
                }
                b.advance(14461, "exit");
            } else {
                b.advance(13500, "waiting");
                b.advance(21599, "waiting");
                b.advance(21600, "exit"); // 06:00
                assert!(!tmp.join("blocked-blocked/target").exists());
                // A cancelled reservation leaves its release in the log, never a run.
                let log = std::fs::read_to_string(dir.join(RUNS))?;
                assert!(log.contains("\"exit\":\"released\""), "{log}");
                assert!(!log.contains("\"ok\""), "{log}");
            }
            assert_eq!(snapshot()[0].path, ticket.path);
            assert_eq!(snapshot()[0].request.created_ms, ticket.request.created_ms);
            a.advance(21601, "waiting");
            a.advance(21631, "waiting");
            a.advance(21661, "running");
            a.advance(21662, "exit");
            assert!(snapshot().is_empty());
            std::fs::remove_file(dir.join(RUNS))?;
        }
        Ok(std::fs::remove_dir_all(tmp)?)
    }

    #[test]
    fn three_spaced_samples_reset_on_load_or_sleep() {
        let mut window = Window::default();
        for (sec, one, five, n) in [
            (0, 3., 4., 1),
            (20, 3., 4., 1),
            (30, 9., 1., 0),
            (60, 3., 4., 1),
            (90, 1., 11., 0),
            (120, 3., 4., 1),
            (180, 3., 4., 1),
            (210, 3., 4., 2),
            // The band a working desktop holds all day admits at the boundary (issue #882).
            (240, 7.99, 9.99, 3),
        ] {
            let sample = Sample {
                load: Some((one, five)),
                ..Sample::default()
            };
            let ready = window.sample(
                UNIX_EPOCH + Duration::from_secs(sec),
                || sample,
                Admission::DEFAULT,
            );
            assert_eq!((window.calm, ready), (n, n == 3));
        }
    }

    #[test]
    fn hot_memory_resets_the_streak_and_is_named_before_the_load() {
        let admission = Admission::DEFAULT;
        let reading = |one, five, used| Sample {
            load: Some((one, five)),
            swap: Some((used, 14 * GIB)),
            ..Sample::default()
        };
        let calm = reading(3.0, 4.0, 2 * GIB);
        let hot = reading(3.0, 4.0, 14 * GIB);
        assert_eq!(admission.held_by(calm), None);
        assert_eq!(admission.held_by(hot), Some(Held::Memory));
        // Swap in the band an idle machine keeps is no evidence of pressure.
        assert_eq!(admission.held_by(reading(3.0, 4.0, 13 * GIB)), None);
        // The compressor alone holds a gate.
        let compressed = Sample {
            compressor: Some(12 * GIB),
            ..Sample::default()
        };
        assert_eq!(admission.held_by(compressed), Some(Held::Memory));
        // The band an idle Mac keeps is no evidence of pressure; the recorded deaths overlap it.
        let idling = Sample {
            compressor: Some(8 * GIB),
            ..Sample::default()
        };
        assert_eq!(admission.held_by(idling), None);
        // Both over: memory is named, it is what kills a run.
        assert_eq!(
            admission.held_by(reading(9.0, 9.0, 14 * GIB)),
            Some(Held::Memory)
        );
        assert_eq!(
            admission.held_by(reading(9.0, 1.0, 2 * GIB)),
            Some(Held::Load)
        );
        // The band a working desktop holds all day is no evidence of pressure (issue #882).
        assert_eq!(admission.held_by(reading(7.99, 9.99, 13 * GIB)), None);
        // What cannot be read is no evidence of pressure.
        assert_eq!(admission.held_by(Sample::default()), None);
        let mut window = Window::default();
        for (sec, sample, n) in [
            (0, calm, 1),
            (30, calm, 2),
            (60, hot, 0),
            (90, hot, 0),
            (120, calm, 1),
            (150, calm, 2),
            (180, calm, 3),
        ] {
            let ready = window.sample(UNIX_EPOCH + Duration::from_secs(sec), || sample, admission);
            assert_eq!(
                (window.calm, window.held, ready),
                (n, (n == 0).then_some(Held::Memory), n == 3)
            );
        }
        assert!(
            Held::Memory
                .verdict(hot, admission)
                .starts_with("memory pressure: swap 14.00G, over the 13.50G ceiling"),
            "{}",
            Held::Memory.verdict(hot, admission)
        );
        assert_eq!(
            Held::Memory.verdict(compressed, admission),
            "memory pressure: compressor 12.00G, over the 10.00G ceiling (load unreadable)"
        );
    }

    #[test]
    fn the_ceilings_come_from_one_setting_and_a_mistyped_one_stops_the_gate() {
        // The load ceilings sit where a working desktop idles (issue #882): the owner's
        // interactive load holds 7–16 during the day, and the old 4/5 band never opened.
        assert_eq!(
            Admission::DEFAULT,
            Admission {
                load1: 8.0,
                load5: 10.0,
                compressor: 10 * GIB,
                swap: 13_824 * 1024 * 1024,
            }
        );
        assert_eq!(admission(None).unwrap(), Admission::DEFAULT);
        assert_eq!(admission(Some(OsStr::new(""))).unwrap(), Admission::DEFAULT);
        assert_eq!(
            admission(Some(OsStr::new("swap=10G, load5 = 6, compressor=4G"))).unwrap(),
            Admission {
                load5: 6.0,
                compressor: 4 * GIB,
                swap: 10 * GIB,
                ..Admission::DEFAULT
            }
        );
        for typo in ["swap", "swap=8GB or so", "load1=-1", "memory=8G", "swap="] {
            let error = admission(Some(OsStr::new(typo))).unwrap_err().to_string();
            assert!(
                error.contains("BEAMCRAFT_GATE_ADMISSION"),
                "{typo}: {error}"
            );
        }
    }

    #[test]
    fn swap_is_read_from_the_mac_sysctl_and_linux_meminfo() {
        let line = "total = 11264.00M  used = 8192.00M  free = 3072.00M  (encrypted)";
        assert_eq!(swapusage(line), Some((8 * GIB, 11 * GIB)));
        assert_eq!(
            swapusage("vm.swapusage: total = 13.29G  used = 12.07G  free = 1.22G  (encrypted)"),
            Some((
                (12.07 * GIB as f64).round() as u64,
                (13.29 * GIB as f64).round() as u64
            ))
        );
        assert_eq!(swapusage("unknown oid"), None);
        let text = "MemTotal:       16384256 kB\nSwapCached:            0 kB\nSwapTotal:      8388608 kB\nSwapFree:       4194304 kB\n";
        assert_eq!(meminfo(text), Some((4 * GIB, 8 * GIB)));
        assert_eq!(
            meminfo("SwapTotal:             0 kB\nSwapFree:              0 kB\n"),
            Some((0, 0))
        );
        assert_eq!(meminfo("MemTotal: 1 kB"), None);
        let stat = "Mach Virtual Memory Statistics: (page size of 16384 bytes)\nPages free:  7866.\nPages occupied by compressor:  681441.\n";
        assert_eq!(compressor(stat), Some(681_441 * 16_384));
        assert_eq!(compressor("vm_stat: no statistics"), None);
        assert_eq!(bytes("8G"), Some(8 * GIB));
        assert_eq!(bytes("4096M"), Some(4 * GIB));
        assert_eq!(bytes("4096"), Some(4096));
        assert_eq!(bytes("-8G"), None);
        assert_eq!(size(8 * GIB), "8.00G");
        assert_eq!(size(330 * 1024 * 1024), "330.00M");
        assert_eq!(size(0), "0B");
    }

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

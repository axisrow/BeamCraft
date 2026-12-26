// SPDX-License-Identifier: MPL-2.0
//! Read-only handoff for a queued Actions run. Cache a *specific* request and
//! its source while GitHub is reachable. An outage alone never invents work.

use super::{INCOMPLETE, Layout, Lease, supervise};
use crate::{
    Result, capture, evidence, fail, git,
    github::FORK,
    process, read,
    report::{Os, oid},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const WAIT: u64 = 15 * 60;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct Job {
    id: u64,
    attempt: u64,
    pr: u64,
    head: String,
    base: String,
}

impl Job {
    fn key(&self) -> String {
        format!("{}-{}", self.head, self.base)
    }

    fn queued(run: &Value) -> Option<Self> {
        let [pr] = run.get("pull_requests")?.as_array()?.as_slice() else {
            return None;
        };
        let job = Self {
            id: run.get("id")?.as_u64()?,
            attempt: run.get("run_attempt")?.as_u64()?,
            pr: pr.get("number")?.as_u64()?,
            head: pr.pointer("/head/sha")?.as_str()?.to_owned(),
            base: pr.pointer("/base/sha")?.as_str()?.to_owned(),
        };
        (run.get("event")? == "pull_request"
            && run.get("path")? == ".github/workflows/ci.yml"
            && run.get("status")? == "queued"
            && run
                .pointer("/head_repository/full_name")?
                .as_str()?
                .eq_ignore_ascii_case(FORK)
            && run.get("head_sha")? == &job.head
            && job.id > 0
            && job.pr > 0
            && job.attempt == 1
            && oid(&job.head)
            && oid(&job.base))
        .then_some(job)
    }

    fn current(&self, pr: &Value) -> bool {
        pr.get("number").and_then(Value::as_u64) == Some(self.pr)
            && pr.get("state").is_some_and(|s| s == "open")
            && pr.pointer("/head/sha").and_then(Value::as_str) == Some(&self.head)
            && pr.pointer("/base/sha").and_then(Value::as_str) == Some(&self.base)
    }

    fn already_checked(&self, runs: &[Value]) -> bool {
        runs.iter().any(|other| {
            other.get("head_sha").and_then(Value::as_str) == Some(&self.head)
                && other
                    .pointer("/pull_requests/0/number")
                    .and_then(Value::as_u64)
                    == Some(self.pr)
                && other
                    .pointer("/pull_requests/0/base/sha")
                    .and_then(Value::as_str)
                    == Some(&self.base)
                && (other.get("status").and_then(Value::as_str) == Some("in_progress")
                    || matches!(
                        other.get("conclusion").and_then(Value::as_str),
                        Some("success" | "failure" | "timed_out")
                    ))
        })
    }
}

// GitHub returns newest runs first. Do not look past a cancelled, failed,
// successful or started run for another queued instance of the same PR.
fn candidates(data: &Value, state: &Path) -> Result<Vec<Job>> {
    let runs = data
        .get("workflow_runs")
        .and_then(Value::as_array)
        .ok_or("missing run list")?;
    let mut seen = BTreeSet::new();
    let mut queue = Vec::new();
    for run in runs {
        let Some(pr) = run
            .pointer("/pull_requests/0/number")
            .and_then(Value::as_u64)
        else {
            continue;
        };
        if seen.insert(pr)
            && let Some(job) = Job::queued(run)
            && !job.already_checked(runs)
            && !state.join(job.key()).try_exists()?
        {
            queue.push(job);
        }
    }
    Ok(queue)
}

// A transient outage permits a previously observed job. A revoked credential,
// a missing repository or an invalid response must never grant that permission.
fn response(text: &str) -> Result<Option<Value>> {
    let (body, status) = text.rsplit_once('\n').unwrap_or(("", text));
    match status.parse::<u16>()? {
        200 => Ok(Some(serde_json::from_str(body)?)),
        408 | 429 | 500..=599 => Ok(None),
        status => fail(format!("GitHub declined the fallback lookup ({status})")),
    }
}

// Keep the service's limited read credential out of argv, the checkout and
// the VM. Never follow an API redirect with it or read a user's curlrc.
fn api(layout: &Layout, path: &str) -> Result<Option<Value>> {
    let header = layout.root.join("github-header");
    if !header.symlink_metadata()?.is_file() {
        return fail("expected a private credential file");
    }
    let text = capture(
        Command::new("/usr/bin/curl")
            .args([
                "--disable",
                "--silent",
                "--show-error",
                "--max-time",
                "8",
                "--write-out",
                "\\n%{http_code}",
                "--header",
            ])
            .arg(format!("@{}", header.display()))
            .arg(format!("https://api.github.com/repos/{FORK}/{path}")),
    );
    match text {
        Ok(body) => response(&body),
        Err(e) => {
            eprintln!("cloud unavailable: {e}");
            Ok(None)
        }
    }
}

fn pending(layout: &Layout, job: &Job) -> Result<Option<bool>> {
    let Some(run) = api(layout, &format!("actions/runs/{}", job.id))? else {
        return Ok(None);
    };
    if Job::queued(&run).as_ref() != Some(job) {
        return Ok(Some(false));
    }
    Ok(api(layout, &format!("pulls/{}", job.pr))?.map(|pr| job.current(&pr)))
}

enum Observation {
    Offline,
    Live(Option<Job>),
}

fn observe(layout: &Layout, state: &Path, cached: Option<&Cached>) -> Result<Observation> {
    let Some(data) = api(
        layout,
        "actions/workflows/ci.yml/runs?event=pull_request&per_page=100",
    )?
    else {
        return Ok(Observation::Offline);
    };
    select(candidates(&data, state)?, cached, |number| {
        api(layout, &format!("pulls/{number}"))
    })
}

fn select(
    queue: Vec<Job>,
    cached: Option<&Cached>,
    mut pull: impl FnMut(u64) -> Result<Option<Value>>,
) -> Result<Observation> {
    // A closed PR can still appear in the run list. Walk oldest first so
    // a stale entry cannot indefinitely block a different eligible request.
    for job in queue.into_iter().rev() {
        let Some(pr) = pull(job.pr)? else {
            return Ok(if cached.is_some_and(|earlier| earlier.job == job) {
                Observation::Offline
            } else {
                // The run list has already superseded the old cached candidate.
                Observation::Live(None)
            });
        };
        if job.current(&pr) {
            return Ok(Observation::Live(Some(job)));
        }
    }
    Ok(Observation::Live(None))
}

#[derive(Serialize, Deserialize)]
struct Cached {
    job: Job,
    seen: u64,
    confirmed: u64,
}

impl Cached {
    fn eligible(&self, now: u64, down: bool) -> bool {
        if self.seen > self.confirmed || self.confirmed > now {
            return false;
        }
        if down {
            now - self.confirmed < 3600
        } else {
            now - self.seen >= WAIT
        }
    }
}

fn prepare(layout: &Layout, state: &Path, job: &Job) -> Result<bool> {
    let mirror = state.join("public.git");
    if mirror.exists()
        && git(&mirror, &["rev-parse", "refs/heads/gated"]).is_ok_and(|head| head == job.head)
    {
        return Ok(true);
    }
    // Fetching a large history is work too. Cache the lightweight request
    // while the Mac is busy and stage the source only with an idle lease.
    let Some(mut lease) = Lease::idle(layout)? else {
        return Ok(false);
    };
    if !mirror.exists() {
        git(state, &["init", "--bare", "public.git"])?;
    }
    // No checkout, filters or hooks from a PR on the host. The untrusted tree
    // will be checked out only by a guest with no host credentials or network.
    let mut fetch = Command::new("/usr/bin/git");
    fetch.current_dir(&mirror).args([
        "-c",
        "credential.helper=",
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "pack.threads=2",
        "fetch",
        "--no-auto-maintenance",
        "--no-tags",
        "--no-recurse-submodules",
        &format!("https://github.com/{FORK}.git"),
        &format!("+refs/pull/{}/head:refs/heads/gated", job.pr),
    ]);
    if supervise(&mut lease, fetch, false, || true)? != 0 {
        return Ok(false);
    }
    if git(&mirror, &["rev-parse", "refs/heads/gated"])? != job.head {
        return fail("queued head moved during fetch");
    }
    Ok(true)
}

fn request(layout: &Layout, state: &Path, now: u64) -> Result<Option<Job>> {
    let path = state.join("pending.json");
    let cached: Option<Cached> = if path.try_exists()? {
        Some(serde_json::from_str(&read(&path)?)?)
    } else {
        None
    };
    let observed = observe(layout, state, cached.as_ref());
    if cached.is_some() && matches!(observed, Err(_) | Ok(Observation::Live(None))) {
        fs::remove_file(&path)?;
    }
    let (cached, down) = match observed? {
        Observation::Live(None) => return Ok(None),
        Observation::Live(Some(job)) => {
            // Count queue residence from the first observation. Expire
            // disconnected snapshots from the last successful observation.
            let seen = match cached {
                Some(found) if found.job == job && found.confirmed <= now => found.seen,
                _ => now,
            };
            let current = Cached {
                job,
                seen,
                confirmed: now,
            };
            fs::write(state.join("next"), serde_json::to_vec(&current)?)?;
            fs::rename(state.join("next"), &path)?;
            if !prepare(layout, state, &current.job)? {
                return Ok(None);
            }
            (current, false)
        }
        Observation::Offline => {
            let Some(found) = cached else { return Ok(None) };
            (found, true)
        }
    };
    // Expire disconnected snapshots. A stale local result must never authorize
    // integration, even if a PR has been closed or updated during an outage.
    if state.join(cached.job.key()).try_exists()? || !cached.eligible(now, down) {
        return Ok(None);
    }
    let mirror = state.join("public.git");
    if !mirror.exists() || git(&mirror, &["rev-parse", "refs/heads/gated"])? != cached.job.head {
        return Ok(None);
    }
    git(
        &mirror,
        &[
            "merge-base",
            "--is-ancestor",
            &cached.job.base,
            &cached.job.head,
        ],
    )?;
    Ok(Some(cached.job))
}

fn checked(path: &Path) -> Result<String> {
    if !path.symlink_metadata()?.file_type().is_file() {
        return fail("guest evidence must be a regular file");
    }
    read(path)
}

fn outcome(
    layout: &Layout,
    output: &Path,
    job: &Job,
    tree: &str,
    code: i32,
) -> Result<&'static str> {
    if code != 0 {
        return Ok("INCOMPLETE");
    }
    match checked(&output.join("complete"))?.trim() {
        "FAIL" => return Ok("FAIL"),
        "PASS" => (),
        _ => return Ok("INCOMPLETE"),
    }
    for file in ["report.json", "junit.xml", "prepare.stdout.log"] {
        if !output.join(file).symlink_metadata()?.file_type().is_file() {
            return fail("missing or unsafe VM evidence");
        }
    }
    let report = evidence::full(output, &read(&layout.root.join("ci-ignored.txt"))?)?;
    report.validate_pr(&job.head, &job.base, tree)?;
    if report.os != Os::Macos
        || report.arch != "aarch64"
        || !report.rustc.starts_with("rustc 1.99.1 ")
        || !report.cargo.starts_with("cargo 1.99.1 ")
        || report.max_jobs != Some(4)
    {
        return fail("unexpected guest configuration");
    }
    Ok("PASS")
}

fn guest(
    layout: &Layout,
    state: &Path,
    job: &Job,
    dir: &Path,
    lease: &mut Lease,
) -> Result<&'static str> {
    let input = dir.join("input");
    let output = dir.join("output");
    fs::create_dir(&input)?;
    fs::create_dir(&output)?;
    let mirror = state.join("public.git");
    if git(&mirror, &["rev-parse", "refs/heads/gated"])? != job.head {
        return fail("cached head changed");
    }
    let tree = git(&mirror, &["rev-parse", "refs/heads/gated^{tree}"])?;
    fs::write(input.join("head"), &job.head)?;
    fs::write(input.join("base"), &job.base)?;

    let keep = Arc::new(AtomicBool::new(true));
    let watcher = keep.clone();
    let location = layout.root.clone();
    let observed = job.clone();
    std::thread::spawn(move || {
        let layout = Layout::new(&location);
        while watcher.load(Ordering::Acquire) {
            if matches!(pending(&layout, &observed), Err(_) | Ok(Some(false))) {
                watcher.store(false, Ordering::Release);
                break;
            }
            std::thread::sleep(Duration::from_secs(10));
        }
    });
    // Compressing the Git history can take longer than a heartbeat. Apply
    // cancellation and the CPU limit to this step as well as to the VM.
    let mut pack = Command::new("/usr/bin/git");
    pack.current_dir(&mirror)
        .args(["-c", "pack.threads=2", "bundle", "create"])
        .arg(input.join("source.bundle"))
        .arg("refs/heads/gated");
    let needed = || keep.load(Ordering::Acquire);
    let status = supervise(lease, pack, false, needed).and_then(|code| {
        if code != 0 {
            return Ok(INCOMPLETE);
        }
        let mut vm = Command::new("/usr/bin/taskpolicy");
        vm.args(["-c", "utility"])
            .arg(layout.root.join("boot-vm"))
            .arg(dir);
        supervise(lease, vm, false, needed)
    });
    keep.store(false, Ordering::Release);
    // The guest is down. Its writable disk and NVRAM are disposable APFS clones.
    for file in ["Disk.img", "AuxiliaryStorage", "input/source.bundle"] {
        let path = dir.join(file);
        if path.try_exists()? {
            fs::remove_file(path)?;
        }
    }
    outcome(layout, &output, job, &tree, status?)
}

// A launchd StartInterval invocation is short unless one eligible job exists.
// A second invocation cannot claim the same request or start a second VM.
pub(super) fn poll(layout: &Layout) -> Result<i32> {
    let state = layout.root.join("fallback");
    let lock = process::lock_file(&state.join("poll.lock"))?;
    if !process::try_take(&lock)? {
        return Ok(0);
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let Some(job) = request(layout, &state, now)? else {
        return Ok(0);
    };
    match pending(layout, &job) {
        Ok(Some(true) | None) => {}
        result => {
            fs::remove_file(state.join("pending.json"))?;
            result?;
            return Ok(0);
        }
    }
    let Some(mut lease) = Lease::idle(layout)? else {
        return Ok(0);
    };
    let dir = state.join(job.key());
    fs::create_dir(&dir)?;
    fs::write(dir.join("job.json"), serde_json::to_vec_pretty(&job)?)?;
    // A crash cannot leave a green result. Keep incomplete evidence separate
    // and never publish a Mac diagnostic as a hosted Linux receipt.
    fs::write(dir.join("result"), "INCOMPLETE\n")?;
    let verdict = guest(layout, &state, &job, &dir, &mut lease).unwrap_or_else(|e| {
        eprintln!("INCOMPLETE: {e}");
        "INCOMPLETE"
    });
    fs::write(dir.join("new-result"), format!("{verdict}\n"))?;
    fs::rename(dir.join("new-result"), dir.join("result"))?;
    fs::write(
        layout.runtime.join("last-result"),
        format!("PR {} {} {verdict}\n", job.pr, job.head),
    )?;
    eprintln!("PR {} {} {verdict} ({})", job.pr, job.head, dir.display());
    Ok(match verdict {
        "PASS" => 0,
        "FAIL" => 1,
        _ => INCOMPLETE,
    })
}

#[cfg(test)]
mod tests;

// SPDX-License-Identifier: MPL-2.0
//! Reproducible, uncached comparisons of the whole gate. Warm-up, queue
//! residence and test execution are reported separately from active time.

use crate::{
    Result,
    evidence::{self, Cases},
    fail, local, process, read,
    report::Report,
};
use quick_xml::{Reader, events::Event};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

#[derive(Serialize, Deserialize, PartialEq, Eq)]
struct Context {
    runner: String,
    environment: String,
    logical_cpus: usize,
}

impl Context {
    fn current(root: &Path) -> Result<Self> {
        Ok(Self {
            runner: crate::capture(
                Command::new("git")
                    .current_dir(root)
                    .args(["hash-object", "--no-filters", "--"])
                    .arg(std::env::current_exe()?),
            )?,
            environment: local::environment(root)?,
            logical_cpus: std::thread::available_parallelism()?.get(),
        })
    }
}

// Report the normal-priority supervisor's excess wake-up time separately from
// the gate's elapsed time. This is a scheduling proxy, not a GUI latency test.
fn responsiveness(mut micros: Vec<u128>) -> serde_json::Value {
    micros.sort_unstable();
    let percentile = |p| {
        let rank = micros.len().saturating_mul(p).div_ceil(100);
        micros.get(rank.saturating_sub(1)).copied()
    };
    serde_json::json!({
        "interval_ms": process::POLL.as_millis(),
        "supervisor_under_dispatch": std::env::var_os("BEAMCRAFT_DISPATCH_ACTIVE").is_some(),
        "samples": micros.len(),
        "p50_late_us": percentile(50),
        "p95_late_us": percentile(95),
        "p99_late_us": percentile(99),
        "max_late_us": micros.last(),
    })
}

/// Measure one pinned clean tree. Every trial has its own report, config, and
/// nextest run ID. A failed trial ends the experiment and retains diagnostics.
pub fn measure(root: &Path, output: &Path) -> Result<()> {
    let source = local::snapshot(root, false)?;
    fs::create_dir(output)?;
    let context = Context::current(root)?;
    fs::write(
        output.join("context.json"),
        serde_json::to_vec_pretty(&context)?,
    )?;
    for trial in ["warmup", "1", "2", "3", "4", "5"] {
        if local::snapshot(root, false)? != source || Context::current(root)? != context {
            return fail("source, runner or environment changed between trials");
        }
        let config = output.join(format!("config-{trial}"));
        fs::create_dir(&config)?;
        let mut gate = Command::new(std::env::current_exe()?);
        gate.current_dir(root)
            .env("BEAMCRAFT_CONFIG_DIR", &config)
            .args([
                "check",
                "--scope",
                "full",
                "--base",
                &source.commit,
                "--report",
            ])
            .arg(output.join(trial).join("report.json"));
        let dir = output.join(trial);
        let mut active = false;
        let mut latency = Vec::new();
        let stage = process::observe(
            trial,
            &mut gate,
            output,
            Duration::from_secs(4 * 3600),
            None,
            |delay| {
                // The child creates its fresh output directory under the slot.
                if active {
                    latency.push(delay.as_micros());
                } else {
                    active = dir.is_dir();
                }
            },
        )?;
        let response = responsiveness(latency);
        if dir.is_dir() {
            fs::write(dir.join("responsiveness.json"), response.to_string())?;
        }
        if stage.timed_out || stage.exit_code != 0 {
            return fail(format!(
                "trial {trial} failed or incomplete, see {}",
                output.display()
            ));
        }
        let active = read(&dir.join("active-ms"))?.trim().parse::<u64>()?;
        println!(
            "{trial}: active {active} ms, waiting and startup {} ms, {}, {response}",
            stage.elapsed_ms.saturating_sub(active),
            read(&dir.join("resources.json"))?
        );
    }
    let series = load(root, output)?;
    series.print("measured");
    Ok(())
}

#[test]
fn wake_delay_uses_the_nearest_rank_and_distinguishes_unsampled_from_idle() {
    let missing = responsiveness(Vec::new());
    assert_eq!(missing.get("samples"), Some(&serde_json::json!(0)));
    assert_eq!(missing.get("p99_late_us"), Some(&serde_json::Value::Null));
    let measured = responsiveness((0..100).rev().collect());
    for (field, expected) in [
        ("p50_late_us", 49),
        ("p95_late_us", 94),
        ("p99_late_us", 98),
        ("max_late_us", 99),
    ] {
        assert_eq!(measured.get(field), Some(&serde_json::json!(expected)));
    }
}

fn run_id(path: &Path) -> Result<String> {
    let xml = read(path)?;
    let mut reader = Reader::from_str(&xml);
    loop {
        match reader.read_event()? {
            Event::Start(s) if s.name().as_ref() == b"testsuites" => {
                let id = s
                    .try_get_attribute("uuid")?
                    .ok_or("missing nextest run ID")?;
                let value = std::str::from_utf8(id.value.as_ref())?;
                if value.is_empty() {
                    return fail("empty nextest run ID");
                }
                return Ok(value.into());
            }
            Event::Eof => return fail("missing JUnit evidence"),
            _ => {}
        }
    }
}

struct Series {
    context: Context,
    first: Report,
    cases: Cases,
    runs: BTreeSet<String>,
    millis: [u64; 5],
}

impl Series {
    fn median(&self) -> u64 {
        let mut sorted = self.millis;
        sorted.sort_unstable();
        let [_, _, middle, _, _] = sorted;
        middle
    }
    fn print(&self, label: &str) {
        println!(
            "{label} {} on {:?}/{} jobs {:?}, {} passed, {} explicitly ignored, active ms {:?}, median {} ms",
            self.first.commit,
            self.first.os,
            self.first.arch,
            self.first.max_jobs,
            self.cases.len(),
            self.first.ignored_tests.len(),
            self.millis,
            self.median()
        );
    }
}

fn compatible(a: &Report, b: &Report) -> bool {
    a.os == b.os
        && a.arch == b.arch
        && a.rustc == b.rustc
        && a.cargo == b.cargo
        && a.nextest == b.nextest
        && a.max_jobs == b.max_jobs
        && a.ignored_tests == b.ignored_tests
}

fn load(root: &Path, base: &Path) -> Result<Series> {
    let context: Context = serde_json::from_str(&read(&base.join("context.json"))?)?;
    if context.logical_cpus == 0
        || !crate::report::oid(&context.runner)
        || !crate::report::oid(&context.environment)
    {
        return fail("invalid benchmark context");
    }
    let allowed = read(&root.join(".config/ci-ignored.txt"))?;
    let warmup = base.join("warmup");
    let first = evidence::full(&warmup, &allowed)?;
    let cases = evidence::inventory(&read(&warmup.join("prepare.stdout.log"))?)?;
    let mut runs = BTreeSet::from([run_id(&warmup.join("junit.xml"))?]);
    let mut millis = [0; 5];
    for (number, elapsed) in (1..=5).zip(&mut millis) {
        let dir = base.join(number.to_string());
        let report = evidence::full(&dir, &allowed)?;
        report.validate_pr(&first.commit, &first.base, &first.tree)?;
        if !compatible(&first, &report)
            || !runs.insert(run_id(&dir.join("junit.xml"))?)
            || evidence::inventory(&read(&dir.join("prepare.stdout.log"))?)? != cases
        {
            return fail(format!(
                "changed inventory, environment or reused evidence in trial {number}"
            ));
        }
        *elapsed = read(&dir.join("active-ms"))?.trim().parse::<u64>()?;
        let recorded = report
            .stages
            .iter()
            .try_fold(0_u64, |sum, s| sum.checked_add(s.elapsed_ms))
            .ok_or("invalid stage time total")?;
        if *elapsed < recorded {
            return fail("trial shorter than its recorded stages");
        }
    }
    Ok(Series {
        context,
        first,
        cases,
        runs,
        millis,
    })
}

/// Reject missing or substituted cases, mixed configurations and recycled
/// evidence. New dispatcher tests may add coverage to an otherwise fixed suite.
pub fn compare(root: &Path, before: &Path, after: &Path) -> Result<()> {
    let old = load(root, before)?;
    let new = load(root, after)?;
    old.print("before");
    new.print("after");
    if old.context != new.context
        || !compatible(&old.first, &new.first)
        || !old.runs.is_disjoint(&new.runs)
    {
        return fail(
            "comparison requires independent runs and matching runner, tools, environment, CPU count and job limit",
        );
    }
    if let Some(case) = old.cases.difference(&new.cases).next() {
        return fail(format!("lost a baseline test: {case:?}"));
    }
    if let Some(case) = new
        .cases
        .difference(&old.cases)
        .find(|(binary, _)| binary.split("::").next() != Some("beamcraft-test-gate"))
    {
        return fail(format!("product test inventory changed: {case:?}"));
    }
    println!(
        "All baseline cases retained. Added {} gate tests. Five-minute target met: {}",
        new.cases.len().saturating_sub(old.cases.len()),
        new.median() <= 300_000
    );
    Ok(())
}

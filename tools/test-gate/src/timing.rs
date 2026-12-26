// SPDX-License-Identifier: MPL-2.0
//! Read-only timing comparison of two recorded runs
//! ([axisrow/BeamCraft#888](https://github.com/axisrow/BeamCraft/issues/888)): stage walls,
//! test demand and per-test time. A run is the directory the gate wrote: `report.json`, and
//! `junit.xml` when the tests stage produced it. Nothing here is written, fetched or kept.

use crate::{
    Result, fail, read,
    report::{Report, Stage},
};
use quick_xml::{Reader, events::Event};
use std::{collections::BTreeMap, path::Path};

/// Two gates of one tree moved by 27 % or more on every tree measured twice, once by 2.15×,
/// and by 28 % and 39 % on the hosted runner. A single-run wall inside this band is noise.
const WALL_NOISE_PERCENT: f64 = 30.0;
/// A common test is listed when it moved by more than this. One test still moves by tens of
/// percent on identical content, so the list names candidates to measure again.
const TEST_THRESHOLD_PERCENT: u64 = 10;

/// What the test evidence of one run supports; only [`Status::Green`] is timed against another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Status {
    /// No readable `junit.xml` beside the report.
    NoJunit,
    /// The runner's watchdog ended the tests stage.
    StageTimeout,
    /// Fewer test cases than the report's inventory, or a document that did not end: tests
    /// never ran, which is neither a skip nor a pass.
    IncompleteKilled,
    /// Tests failed on their own.
    TestFailures,
    /// Every test ran, but the stage did not exit 0: a budget ended it.
    BudgetKill,
    /// Tests were skipped: not passes.
    HasSkipped,
    /// The report's counters disagree with the JUnit document.
    CountMismatch,
    /// Every inventoried test ran once and passed.
    Green,
}

impl Status {
    /// Stable name, as the issue's reports use it.
    const fn name(self) -> &'static str {
        match self {
            Self::NoJunit => "NO_JUNIT",
            Self::StageTimeout => "STAGE_TIMEOUT",
            Self::IncompleteKilled => "INCOMPLETE_KILLED",
            Self::TestFailures => "TEST_FAILURES",
            Self::BudgetKill => "TESTS_STAGE_EXIT_NONZERO",
            Self::HasSkipped => "HAS_SKIPPED",
            Self::CountMismatch => "COUNT_MISMATCH",
            Self::Green => "GREEN",
        }
    }
}

/// Per-test evidence of one tests stage.
#[derive(Default)]
struct Evidence {
    /// Test time in milliseconds by `classname::name`.
    cases: BTreeMap<String, u64>,
    /// `testcase` elements read, repeated names included.
    count: u64,
    /// Elements carrying a `failure` or an `error`.
    failures: u64,
    /// Elements carrying `skipped`.
    skipped: u64,
    /// Whether the document ended with its root element closed.
    closed: bool,
}

/// A summed group of tests.
#[derive(Default)]
struct Sum {
    /// Tests in the group.
    tests: u64,
    /// Their time in the base run, milliseconds.
    base_ms: u64,
    /// Their time in the current run, milliseconds.
    cur_ms: u64,
}

impl Sum {
    /// Adds one test with its time in both runs; a run without the test passes 0.
    fn add(&mut self, base_ms: u64, cur_ms: u64) {
        self.tests += 1;
        self.base_ms = self.base_ms.saturating_add(base_ms);
        self.cur_ms = self.cur_ms.saturating_add(cur_ms);
    }
}

/// One recorded run.
struct Run {
    /// Directory name, for the header.
    label: String,
    /// The gate's report.
    report: Report,
    /// What the tests stage wrote, when it is there to read.
    cases: Option<Evidence>,
    /// What that evidence supports.
    status: Status,
}

/// Milliseconds of a JUnit `time` in seconds. Nextest writes three decimals, so the value is
/// rounded, and anything but a finite duration is refused instead of wrapped.
fn millis(seconds: &str) -> Result<u64> {
    let value = seconds.parse::<f64>()? * 1000.0;
    if !(0.0..=1.0e12).contains(&value) {
        return fail("JUnit time outside 0 s and 1e9 s");
    }
    Ok(value.round() as u64)
}

/// Reads every complete `testcase` of a JUnit document. A document that the gate's kill left
/// truncated yields what was written, with `closed` false: the evidence of a run that did not
/// end.
fn evidence(xml: &str) -> Result<Evidence> {
    let mut reader = Reader::from_str(xml);
    let mut data = Evidence::default();
    let mut inside = false;
    // A read error is the truncation itself: the loop ends there and `closed` stays false.
    while let Ok(event) = reader.read_event() {
        match &event {
            Event::Start(e) | Event::Empty(e) if e.name().as_ref() == b"testcase" => {
                inside = matches!(&event, Event::Start(_));
                let attribute = |key: &str| -> Result<String> {
                    Ok(e.try_get_attribute(key)?
                        .ok_or("missing JUnit identity")?
                        .decoded_and_normalized_value(
                            quick_xml::XmlVersion::Implicit1_0,
                            reader.decoder(),
                        )?
                        .into_owned())
                };
                let key = format!("{}::{}", attribute("classname")?, attribute("name")?);
                data.cases.insert(key, millis(&attribute("time")?)?);
                data.count += 1;
            }
            Event::Start(e) | Event::Empty(e)
                if inside && matches!(e.name().as_ref(), b"failure" | b"error") =>
            {
                data.failures += 1;
            }
            Event::Start(e) | Event::Empty(e) if inside && e.name().as_ref() == b"skipped" => {
                data.skipped += 1;
            }
            Event::End(e) if e.name().as_ref() == b"testcase" => inside = false,
            Event::End(e) if e.name().as_ref() == b"testsuites" => data.closed = true,
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(data)
}

/// Tests that never ran, failed, were skipped or disagree with the report are never green: an
/// incomplete run is not a fast one.
fn status(report: &Report, cases: Option<&Evidence>) -> Status {
    let Some(cases) = cases else {
        return Status::NoJunit;
    };
    let tests = stage(report, "tests");
    if tests.is_some_and(|tests| tests.timed_out) {
        Status::StageTimeout
    } else if !cases.closed || cases.count < report.expected_tests {
        Status::IncompleteKilled
    } else if cases.failures > 0 {
        Status::TestFailures
    } else if tests.is_some_and(|tests| tests.exit_code != 0) {
        Status::BudgetKill
    } else if cases.skipped > 0 {
        Status::HasSkipped
    } else if report.executed_tests != report.expected_tests || cases.count != report.executed_tests
    {
        Status::CountMismatch
    } else {
        Status::Green
    }
}

/// Reads the run in a directory, or in the directory of a `report.json`, each taken relative to
/// `root`: a bare `report.json` names the run in that directory, not a file below itself.
fn load(root: &Path, path: &Path) -> Result<Run> {
    let located = root.join(path);
    let path = located.as_path();
    let dir = match path.parent() {
        Some(dir) if path.is_file() => dir,
        _ => path,
    };
    let path = dir.join("report.json");
    let report: Report =
        serde_json::from_str(&read(&path).map_err(|error| format!("{}: {error}", path.display()))?)
            .map_err(|error| format!("{}: {error}", path.display()))?;
    let path = dir.join("junit.xml");
    let cases = match read(&path) {
        Ok(xml) => Some(evidence(&xml).map_err(|error| format!("{}: {error}", path.display()))?),
        Err(_) => None,
    };
    let status = status(&report, cases.as_ref());
    Ok(Run {
        label: dir
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| dir.display().to_string()),
        report,
        cases,
        status,
    })
}

fn stage<'a>(report: &'a Report, name: &str) -> Option<&'a Stage> {
    report.stages.iter().find(|stage| stage.name == name)
}

/// The first eight characters of an object ID.
fn short(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}

fn head(text: &str) -> &str {
    text.lines().next().unwrap_or("")
}

fn seconds(ms: u64) -> f64 {
    ms as f64 / 1000.0
}

/// Both headers and the stage walls: what two receipts alone can show.
fn stages(base: &Run, cur: &Run) -> String {
    let elapsed = |run: &Run, name: &str| stage(&run.report, name).map(|tests| tests.elapsed_ms);
    let mut out = String::new();
    for (role, run) in [("base", base), ("cur", cur)] {
        let ended = match stage(&run.report, "tests") {
            Some(tests) if tests.timed_out => {
                format!("  tests exit {}, timed out", tests.exit_code)
            }
            Some(tests) if tests.exit_code != 0 => format!("  tests exit {}", tests.exit_code),
            _ => String::new(),
        };
        out.push_str(&format!(
            "{role:<5}{}  {}{ended}  tree {}  commit {}\n",
            run.label,
            run.status.name(),
            short(&run.report.tree),
            short(&run.report.commit)
        ));
    }
    let cell = |ms: Option<u64>| ms.map_or("-".to_owned(), |ms| format!("{:.1}", seconds(ms)));
    let row = |name: &str, before: Option<u64>, after: Option<u64>| {
        let delta = match (before, after) {
            (Some(before), Some(after)) => format!("{:+.1}", seconds(after) - seconds(before)),
            _ => "-".to_owned(),
        };
        format!(
            "{name:<12}{:>9}{:>9}{:>9}",
            cell(before),
            cell(after),
            delta
        )
    };
    out.push_str(&format!(
        "\n{:<12}{:>9}{:>9}{:>9}\n",
        "stage", "base s", "cur s", "delta s"
    ));
    let names = base
        .report
        .stages
        .iter()
        .map(|stage| stage.name.as_str())
        .chain(
            cur.report
                .stages
                .iter()
                .map(|stage| stage.name.as_str())
                .filter(|name| stage(&base.report, name).is_none()),
        );
    for name in names {
        out.push_str(&row(name, elapsed(base, name), elapsed(cur, name)));
        if name == "tests" {
            // The scopes may differ; such runs are skipped below, after their walls.
            let budget = |run: &Run| run.report.scope.budget_ms();
            let used = |run: &Run| {
                elapsed(run, name).map_or(0, |ms| ms as u128 * 100 / budget(run) as u128)
            };
            let budgets = match (budget(base), budget(cur)) {
                (same, other) if same == other => format!("the {} s budget", same / 1000),
                (before, after) => format!("the {} s -> {} s budget", before / 1000, after / 1000),
            };
            out.push_str(&format!(
                "   used {} % -> {} % of {budgets}",
                used(base),
                used(cur)
            ));
        }
        out.push('\n');
    }
    let total = |run: &Run| {
        Some(
            run.report
                .stages
                .iter()
                .fold(0_u64, |sum, stage| sum.saturating_add(stage.elapsed_ms)),
        )
    };
    out.push_str(&format!("{}\n", row("all", total(base), total(cur))));
    out
}

/// The first profile field by which two runs differ: their times would not be comparable.
fn mismatch(base: &Report, cur: &Report) -> Option<&'static str> {
    [
        (base.os != cur.os, "os"),
        (base.arch != cur.arch, "arch"),
        (base.scope != cur.scope, "scope"),
        (base.max_jobs != cur.max_jobs, "max_jobs"),
        (head(&base.rustc) != head(&cur.rustc), "rustc"),
    ]
    .into_iter()
    .find_map(|(differs, field)| differs.then_some(field))
}

/// One profile field of a report, for the skip message.
fn profile(report: &Report, field: &str) -> String {
    match field {
        "os" => format!("{:?}", report.os).to_lowercase(),
        "arch" => report.arch.clone(),
        "scope" => report.scope.name().to_owned(),
        "max_jobs" => report
            .max_jobs
            .map_or("default".to_owned(), |jobs| jobs.to_string()),
        _ => head(&report.rustc).to_owned(),
    }
}

/// Demand and per-test time of two green runs of one profile.
fn analysis(base: &Run, cur: &Run) -> Result<String> {
    if base.status != Status::Green || cur.status != Status::Green {
        return fail(format!(
            "comparison skipped: base is {}, cur is {}; only two green runs are timed",
            base.status.name(),
            cur.status.name()
        ));
    }
    if let Some(field) = mismatch(&base.report, &cur.report) {
        return fail(format!(
            "comparison skipped: the runs differ in {field}: {} vs {}",
            profile(&base.report, field),
            profile(&cur.report, field)
        ));
    }
    let (Some(before), Some(after)) = (&base.cases, &cur.cases) else {
        return fail("comparison skipped: a green run without JUnit evidence");
    };
    let wall = |run: &Run| stage(&run.report, "tests").map_or(0, |tests| tests.elapsed_ms);
    let (base_wall, cur_wall) = (wall(base), wall(cur));
    let moved = (seconds(cur_wall) / seconds(base_wall) - 1.0) * 100.0;
    let verdict = if base.report.tree == cur.report.tree {
        "same tree: every difference below is run-to-run noise".to_owned()
    } else if moved.abs() >= WALL_NOISE_PERCENT {
        format!(
            "different trees: outside the ±{WALL_NOISE_PERCENT:.0} % single-run noise floor, gate the head again before reading it as a change"
        )
    } else {
        format!("different trees: inside the ±{WALL_NOISE_PERCENT:.0} % single-run noise floor")
    };

    let mut common: Vec<(&str, u64, u64)> = Vec::new();
    let mut crates: BTreeMap<&str, Sum> = BTreeMap::new();
    let (mut all, mut new, mut removed) = (Sum::default(), Sum::default(), Sum::default());
    for (key, before_ms) in &before.cases {
        let Some(after_ms) = after.cases.get(key) else {
            removed.add(*before_ms, 0);
            continue;
        };
        common.push((key.as_str(), *before_ms, *after_ms));
        all.add(*before_ms, *after_ms);
        crates
            .entry(key.split("::").next().unwrap_or(""))
            .or_default()
            .add(*before_ms, *after_ms);
    }
    for (key, after_ms) in &after.cases {
        if !before.cases.contains_key(key) {
            new.add(0, *after_ms);
        }
    }
    let total =
        |cases: &BTreeMap<String, u64>| cases.values().copied().fold(0, u64::saturating_add);
    let (base_total, cur_total) = (total(&before.cases), total(&after.cases));
    let busy = |run: &Run, total: u64| seconds(total) / seconds(wall(run));

    let tests = |count: u64| {
        let noun = if count == 1 { "test" } else { "tests" };
        format!("{count} {noun}")
    };
    let mut out = format!(
        "\n{verdict}\ndemand  base {:.1} s, cur {:.1} s, delta {:+.1} s\n        common {:+.1} s, new {} ({:.1} s), removed {} ({:.1} s)\n",
        seconds(base_total),
        seconds(cur_total),
        seconds(cur_total) - seconds(base_total),
        seconds(all.cur_ms) - seconds(all.base_ms),
        tests(new.tests),
        seconds(new.cur_ms),
        tests(removed.tests),
        seconds(removed.base_ms)
    );
    match base.report.max_jobs {
        Some(jobs) => out.push_str(&format!(
            "wall    demand delta over {jobs} slots {:+.1} s; measured {:+.1} s\n        slots busy {:.2} -> {:.2} of {jobs}; tail {:.1} s -> {:.1} s\n",
            (seconds(cur_total) - seconds(base_total)) / f64::from(jobs),
            seconds(cur_wall) - seconds(base_wall),
            busy(base, base_total),
            busy(cur, cur_total),
            seconds(base_wall) - seconds(base_total) / f64::from(jobs),
            seconds(cur_wall) - seconds(cur_total) / f64::from(jobs),
        )),
        None => out.push_str(&format!(
            "wall    slots busy {:.2} -> {:.2}; no job ceiling was recorded\n",
            busy(base, base_total),
            busy(cur, cur_total)
        )),
    }

    out.push_str(&format!(
        "\n{:<22}{:>6}{:>10}{:>10}{:>10}\n",
        "crate", "tests", "base s", "cur s", "delta s"
    ));
    let mut rows: Vec<(&str, &Sum)> = crates.iter().map(|(name, sum)| (*name, sum)).collect();
    rows.sort_by(|a, b| {
        (b.1.cur_ms.abs_diff(b.1.base_ms))
            .cmp(&a.1.cur_ms.abs_diff(a.1.base_ms))
            .then_with(|| a.0.cmp(b.0))
    });
    for (name, sum) in rows {
        out.push_str(&format!(
            "{name:<22}{:>6}{:>10.1}{:>10.1}{:>+10.1}\n",
            sum.tests,
            seconds(sum.base_ms),
            seconds(sum.cur_ms),
            seconds(sum.cur_ms) - seconds(sum.base_ms)
        ));
    }

    // A sub-millisecond base has no resolved ratio to move by.
    let mut slower = Vec::new();
    let mut faster = Vec::new();
    for &(key, before_ms, after_ms) in &common {
        if before_ms == 0
            || after_ms.abs_diff(before_ms).saturating_mul(100)
                <= before_ms.saturating_mul(TEST_THRESHOLD_PERCENT)
        {
            continue;
        }
        let row = (key, before_ms, after_ms);
        if after_ms > before_ms {
            slower.push(row);
        } else {
            faster.push(row);
        }
    }
    let by_move = |rows: &mut Vec<(&str, u64, u64)>| {
        rows.sort_by(|a, b| {
            b.2.abs_diff(b.1)
                .cmp(&a.2.abs_diff(a.1))
                .then_with(|| a.0.cmp(b.0))
        });
    };
    for (title, rows, take) in [
        (
            "slower common tests by more than 10 %, one run each (candidates to measure again)",
            &mut slower,
            10,
        ),
        (
            "faster common tests by more than 10 %, one run each",
            &mut faster,
            5,
        ),
    ] {
        by_move(rows);
        out.push_str(&format!(
            "\n{title}: {} of {} common tests\n",
            rows.len(),
            common.len()
        ));
        for &(key, before_ms, after_ms) in rows.iter().take(take) {
            out.push_str(&format!(
                "{:>+8.0} ms {:>+7.1} %  {:>7} -> {:<7} {key}\n",
                after_ms as f64 - before_ms as f64,
                (after_ms as f64 / before_ms as f64 - 1.0) * 100.0,
                before_ms,
                after_ms
            ));
        }
    }
    Ok(out)
}

/// Compares two recorded runs and prints the result: `timing compare BASE CUR`. Each argument
/// is a run directory or its `report.json`. The stage walls always print; a missing, non-green
/// or incomparable run then stops with `comparison skipped`.
pub fn run(mut args: impl Iterator<Item = String>) -> Result<()> {
    const USAGE: &str = "usage: beamcraft-test-gate timing compare BASE CUR, each a run directory or its report.json";
    if args.next().as_deref() != Some("compare") {
        return fail(USAGE);
    }
    let Ok([base, cur]) = <[String; 2]>::try_from(args.take(3).collect::<Vec<_>>()) else {
        return fail(USAGE);
    };
    let root = std::env::current_dir()?;
    let (base, cur) = (
        load(&root, Path::new(&base))?,
        load(&root, Path::new(&cur))?,
    );
    print!("{}", stages(&base, &cur));
    print!("{}", analysis(&base, &cur)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::path::PathBuf;

    /// Removes its directory when the test ends.
    struct Fixture(PathBuf);

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A directory under `root` holding one run: a report whose tests stage took `wall` ms and
    /// ended as `(exit, timed out)`, and the given tests, each `(name, ms, child element)`.
    /// No JUnit file is written for `None`.
    fn put(
        root: &Path,
        name: &str,
        report: &Value,
        cases: Option<&[(&str, u64, &str)]>,
        closed: bool,
    ) -> Result<PathBuf> {
        let dir = root.join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join("report.json"), report.to_string())?;
        if let Some(cases) = cases {
            std::fs::write(dir.join("junit.xml"), junit(cases, closed))?;
        }
        Ok(dir)
    }

    /// A run at its absolute path, as the tests write them.
    fn open(path: &Path) -> Result<Run> {
        load(Path::new(""), path)
    }

    /// A nextest-style JUnit document of one suite. With `closed` false it ends inside its last
    /// test, as a document the gate's kill left behind.
    fn junit(cases: &[(&str, u64, &str)], closed: bool) -> String {
        let mut xml = format!(
            "<testsuites name=\"nextest-run\" tests=\"{}\" skipped=\"0\" failures=\"0\" errors=\"0\" time=\"6.000\">\
             <testsuite name=\"suite\" tests=\"{}\">",
            cases.len(),
            cases.len()
        );
        for (position, (name, ms, child)) in cases.iter().enumerate() {
            xml.push_str(&format!(
                "<testcase name=\"{name}\" classname=\"crate::bin\" time=\"{:.3}\"",
                seconds(*ms)
            ));
            if !closed && position + 1 == cases.len() {
                break;
            }
            if child.is_empty() {
                xml.push_str("/>");
            } else {
                xml.push_str(&format!(">{child}</testcase>"));
            }
        }
        if closed {
            xml.push_str("</testsuite></testsuites>");
        }
        xml
    }

    /// A full-scope Linux report of six successful stages; `tests` is the tests stage.
    fn report(
        tree: &str,
        wall: u64,
        expected: u64,
        executed: u64,
        exit: i32,
        timed_out: bool,
    ) -> Value {
        let stage = |name: &str, exit_code: i32, elapsed_ms: u64, timed_out: bool| json!({"name": name, "exit_code": exit_code, "elapsed_ms": elapsed_ms, "timed_out": timed_out});
        json!({
            "version": 1,
            "commit": "1".repeat(40),
            "tree": tree.repeat(40),
            "base": "3".repeat(40),
            "merge_parent": null,
            "os": "linux",
            "arch": "x86_64",
            "scope": "full",
            "ui_independent_reason": null,
            "ui_tested": true,
            "cli_tested": true,
            "rustc": "rustc 1.99.1 (hash date)",
            "cargo": "cargo 1.99.1",
            "nextest": "cargo-nextest 0.9.149 (hash date)",
            "max_jobs": 6,
            "expected_tests": expected,
            "executed_tests": executed,
            "ignored_tests": [],
            "source_unchanged": true,
            "stages": [
                stage("format", 0, 1000, false),
                stage("clippy", 0, 2000, false),
                stage("prepare", 0, 3000, false),
                stage("tests", exit, wall, timed_out),
                stage("doctests", 0, 4000, false),
                stage("docs", 0, 5000, false)
            ]
        })
    }

    /// The same report with one field replaced.
    fn with(report: &Value, pointer: &str, value: Value) -> Result<Value> {
        let mut report = report.clone();
        *report.pointer_mut(pointer).ok_or("no such report field")? = value;
        Ok(report)
    }

    fn temp(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("gate-timing-{name}-{}", std::process::id()))
    }

    /// The diagnostic of a refused command, empty when it was accepted.
    fn refused<T>(result: Result<T>) -> String {
        match result {
            Ok(_) => String::new(),
            Err(error) => error.to_string(),
        }
    }

    /// Words with runs of spaces squeezed, so column widths stay free to move.
    fn flat(text: &str) -> String {
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn a_run_that_did_not_end_well_is_never_green() -> Result<()> {
        let root = temp("status");
        let _fixture = Fixture(root.clone());
        let green = vec![("t01", 1000, ""), ("t02", 500, ""), ("t03", 200, "")];
        let two: Vec<(&str, u64, &str)> = green.iter().take(2).copied().collect();
        let failed = vec![
            ("t01", 1000, "<failure/>"),
            ("t02", 500, ""),
            ("t03", 200, ""),
        ];
        let skipped = vec![("t01", 0, "<skipped/>"), ("t02", 500, ""), ("t03", 200, "")];
        let cases = [
            (
                "green",
                report("a", 6000, 3, 3, 0, false),
                Some(green.as_slice()),
                true,
                Status::Green,
            ),
            (
                "no junit",
                report("a", 6000, 3, 3, 0, false),
                None,
                true,
                Status::NoJunit,
            ),
            (
                "timeout",
                report("a", 6000, 3, 2, 124, true),
                Some(two.as_slice()),
                true,
                Status::StageTimeout,
            ),
            (
                "incomplete",
                report("a", 6000, 3, 2, 100, false),
                Some(two.as_slice()),
                true,
                Status::IncompleteKilled,
            ),
            // Every expected case is in the document, but the document did not end.
            (
                "truncated",
                report("a", 6000, 2, 2, 0, false),
                Some(green.as_slice()),
                false,
                Status::IncompleteKilled,
            ),
            (
                "failed",
                report("a", 6000, 3, 3, 101, false),
                Some(failed.as_slice()),
                true,
                Status::TestFailures,
            ),
            (
                "budget kill",
                report("a", 6000, 3, 3, 100, false),
                Some(green.as_slice()),
                true,
                Status::BudgetKill,
            ),
            (
                "skipped",
                report("a", 6000, 3, 3, 0, false),
                Some(skipped.as_slice()),
                true,
                Status::HasSkipped,
            ),
            (
                "count mismatch",
                report("a", 6000, 3, 2, 0, false),
                Some(green.as_slice()),
                true,
                Status::CountMismatch,
            ),
        ];
        for (name, report, cases, closed, expected) in cases {
            let run = open(&put(&root, name, &report, cases, closed)?)?;
            assert_eq!(run.status, expected, "{name}");
        }
        Ok(())
    }

    #[test]
    fn new_tests_add_demand_and_are_never_regressions() -> Result<()> {
        let root = temp("counts");
        let _fixture = Fixture(root.clone());
        let before = [("t01", 1000, ""), ("t02", 500, ""), ("t05", 200, "")];
        let after = [
            ("t01", 1600, ""),
            ("t02", 500, ""),
            ("t11_new", 2500, ""),
            ("t12_new", 10, ""),
        ];
        let base = open(&put(
            &root,
            "base",
            &report("a", 4000, 3, 3, 0, false),
            Some(&before),
            true,
        )?)?;
        let cur = open(&put(
            &root,
            "cur",
            &report("b", 4500, 4, 4, 0, false),
            Some(&after),
            true,
        )?)?;
        let out = analysis(&base, &cur)?;
        for expected in [
            "different trees: inside the ±30 % single-run noise floor",
            "demand base 1.7 s, cur 4.6 s, delta +2.9 s",
            "common +0.6 s, new 2 tests (2.5 s), removed 1 test (0.2 s)",
            "wall demand delta over 6 slots +0.5 s; measured +0.5 s",
            "slower common tests by more than 10 %, one run each (candidates to measure again): 1 of 2 common tests",
            "+600 ms +60.0 % 1000 -> 1600 crate::bin::t01",
            "faster common tests by more than 10 %, one run each: 0 of 2 common tests",
        ] {
            assert!(
                flat(&out).contains(expected),
                "missing `{expected}` in:\n{out}"
            );
        }
        // The slow new tests and the removed test appear as counts and time only.
        for absent in ["t11_new", "t12_new", "t05"] {
            assert!(!out.contains(absent), "{absent} in:\n{out}");
        }
        assert_eq!(out, analysis(&base, &cur)?);
        Ok(())
    }

    #[test]
    fn the_wall_is_demand_over_busy_slots_not_the_sum_of_tests() -> Result<()> {
        // Six slots of six seconds: 36 s of tests in a 6.1 s stage, twice.
        let root = temp("slots");
        let _fixture = Fixture(root.clone());
        let cases = [
            ("s1", 6000, ""),
            ("s2", 6000, ""),
            ("s3", 6000, ""),
            ("s4", 6000, ""),
            ("s5", 6000, ""),
            ("s6", 6000, ""),
        ];
        let base = open(&put(
            &root,
            "base",
            &report("a", 6100, 6, 6, 0, false),
            Some(&cases),
            true,
        )?)?;
        let cur = open(&put(
            &root,
            "cur",
            &report("a", 6100, 6, 6, 0, false),
            Some(&cases),
            true,
        )?)?;
        let out = stages(&base, &cur) + &analysis(&base, &cur)?;
        for expected in [
            "tests 6.1 6.1 +0.0 used 1 % -> 1 % of the 600 s budget",
            "all 21.1 21.1 +0.0",
            "same tree: every difference below is run-to-run noise",
            "wall demand delta over 6 slots +0.0 s; measured +0.0 s",
            "slots busy 5.90 -> 5.90 of 6; tail 0.1 s -> 0.1 s",
            "crate 6 36.0 36.0 +0.0",
        ] {
            assert!(
                flat(&out).contains(expected),
                "missing `{expected}` in:\n{out}"
            );
        }
        Ok(())
    }

    #[test]
    fn runs_that_cannot_be_timed_against_each_other_are_skipped_by_name() -> Result<()> {
        let root = temp("skip");
        let _fixture = Fixture(root.clone());
        let cases = [("t01", 1000, "")];
        let base = open(&put(
            &root,
            "base",
            &report("a", 4000, 1, 1, 0, false),
            Some(&cases),
            true,
        )?)?;
        let green = report("b", 4000, 1, 1, 0, false);
        let skipped = [
            (
                green.clone(),
                None,
                "comparison skipped: base is GREEN, cur is NO_JUNIT",
            ),
            (
                with(&green, "/scope", json!("cli"))?,
                Some(cases.as_slice()),
                "the runs differ in scope: full vs cli",
            ),
            (
                with(&green, "/os", json!("macos"))?,
                Some(cases.as_slice()),
                "the runs differ in os: linux vs macos",
            ),
            (
                with(&green, "/arch", json!("aarch64"))?,
                Some(cases.as_slice()),
                "the runs differ in arch: x86_64 vs aarch64",
            ),
            (
                with(&green, "/max_jobs", Value::Null)?,
                Some(cases.as_slice()),
                "the runs differ in max_jobs: 6 vs default",
            ),
            (
                with(&green, "/rustc", json!("rustc 1.100.0"))?,
                Some(cases.as_slice()),
                "the runs differ in rustc: rustc 1.99.1 (hash date) vs rustc 1.100.0",
            ),
        ];
        for (position, (report, cases, expected)) in skipped.into_iter().enumerate() {
            let cur = open(&put(
                &root,
                &format!("cur-{position}"),
                &report,
                cases,
                true,
            )?)?;
            let message = refused(analysis(&base, &cur));
            assert!(
                message.contains(expected),
                "missing `{expected}` in:\n{message}"
            );
            // The walls print before the skip, each against its own scope's budget.
            if message.contains("differ in scope") {
                let walls = flat(&stages(&base, &cur));
                assert!(
                    walls.contains("used 0 % -> 1 % of the 600 s -> 300 s budget"),
                    "{walls}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn a_single_run_wall_is_read_against_the_noise_floor() -> Result<()> {
        let root = temp("noise");
        let _fixture = Fixture(root.clone());
        let cases = [("t01", 1000, "")];
        let base = open(&put(
            &root,
            "base",
            &report("a", 400_000, 1, 1, 0, false),
            Some(&cases),
            true,
        )?)?;
        for (name, wall, expected) in [
            (
                "loud",
                540_000,
                "outside the ±30 % single-run noise floor, gate the head again before reading it as a change",
            ),
            (
                "quiet",
                480_000,
                "different trees: inside the ±30 % single-run noise floor",
            ),
        ] {
            let cur = open(&put(
                &root,
                name,
                &report("b", wall, 1, 1, 0, false),
                Some(&cases),
                true,
            )?)?;
            assert!(analysis(&base, &cur)?.contains(expected), "{name}");
        }
        Ok(())
    }

    #[test]
    fn the_command_takes_two_runs_and_refuses_the_rest() -> Result<()> {
        let root = temp("command");
        let _fixture = Fixture(root.clone());
        let cases = [("t01", 1000, "")];
        let base = put(
            &root,
            "base",
            &report("a", 4000, 1, 1, 0, false),
            Some(&cases),
            true,
        )?;
        let cur = put(
            &root,
            "cur",
            &report("b", 4000, 1, 1, 0, false),
            Some(&cases),
            true,
        )?;
        // A directory and the report file of the other run name the same directories.
        assert_eq!(open(&cur.join("report.json"))?.label, "cur");
        // A bare report.json names the run in the working directory, not a file below itself.
        assert_eq!(load(&cur, Path::new("report.json"))?.label, "cur");
        let say = |words: &[&str]| {
            words
                .iter()
                .map(|word| word.to_string())
                .collect::<Vec<_>>()
        };
        let text = |path: &PathBuf| path.display().to_string();
        crate::cli::run(say(&["timing", "compare", &text(&base), &text(&cur)]).into_iter())?;
        for words in [
            say(&["timing", "compare", &text(&base)]),
            say(&["timing", "compare", &text(&base), &text(&cur), "extra"]),
            say(&["timing", &text(&base), &text(&cur)]),
            say(&["timing"]),
        ] {
            assert!(
                refused(crate::cli::run(words.into_iter()))
                    .contains("usage: beamcraft-test-gate timing compare"),
                "accepted the arguments"
            );
        }
        let red = put(&root, "red", &report("c", 4000, 1, 1, 0, false), None, true)?;
        assert!(
            refused(crate::cli::run(
                say(&["timing", "compare", &text(&base), &text(&red)]).into_iter()
            ))
            .contains("comparison skipped: base is GREEN, cur is NO_JUNIT")
        );
        assert!(
            refused(crate::cli::run(
                say(&["timing", "compare", &text(&base), "/nowhere"]).into_iter()
            ))
            .contains("/nowhere/report.json")
        );
        Ok(())
    }
}

// SPDX-License-Identifier: MPL-2.0
//! Consult only the fork's latest platform run at the current master SHA.
//! Download test data only. Never run a binary or script from an artifact.

use crate::{
    Result, capture, fail,
    github::{FORK, api},
    local, read,
    report::Stage,
};
use quick_xml::{Reader, events::Event};
use serde::Deserialize;
use serde_json::Value;
use std::{collections::BTreeSet, path::Path, process::Command};

pub(super) type Cases = BTreeSet<(String, String)>;

#[derive(Debug, PartialEq)]
pub(super) enum Selection {
    Green,
    Pending,
    Full,
    Failed(Cases),
}

#[derive(Deserialize)]
struct Partition {
    expected_tests: u64,
    executed_tests: u64,
    stages: [Stage; 2],
}

#[derive(Deserialize)]
struct Run {
    id: u64,
    run_attempt: u64,
    head_sha: String,
    head_branch: String,
    path: String,
    status: String,
}

const JOB: &str = "build test archive and run six shards (macos-15)";
const CHECKS: [&str; 4] = [
    "Prepare all workspace tests and supervise doctests",
    "Clippy on macOS",
    "Verify original fixtures on macOS",
    "Check module boundaries on macOS",
];

impl Run {
    fn failed_shards(&self, jobs: &Value) -> Result<BTreeSet<u32>> {
        let job = jobs["jobs"]
            .as_array()
            .and_then(|list| list.iter().find(|j| j["name"] == JOB))
            .ok_or("no combined macOS job")?;
        if job["run_id"] != self.id
            || job["run_attempt"] != self.run_attempt
            || job["head_sha"] != self.head_sha
        {
            return fail("macOS job belongs to another run, attempt or SHA");
        }
        let steps = job["steps"].as_array().ok_or("no macOS steps")?;
        let outcome = |name: &str| {
            steps
                .iter()
                .find(|s| s["name"] == name)
                .and_then(|s| s["conclusion"].as_str())
        };
        if CHECKS.iter().any(|name| outcome(name) != Some("success")) {
            return fail("macOS build, doctests or quality did not finish successfully");
        }
        let mut failed = BTreeSet::new();
        for shard in 1..=6 {
            match outcome(&format!("Test macOS shard {shard}/6")) {
                Some("success") => (),
                Some("failure") => {
                    failed.insert(shard);
                }
                _ => return fail("missing or interrupted macOS shard"),
            }
        }
        if job["conclusion"]
            != if failed.is_empty() {
                "success"
            } else {
                "failure"
            }
            || steps.iter().any(|s| {
                s["conclusion"] != "success"
                    && !failed
                        .iter()
                        .any(|n| s["name"] == format!("Test macOS shard {n}/6"))
            })
        {
            return fail("macOS failure outside ordinary tests");
        }
        Ok(failed)
    }

    fn reports(&self, root: &Path, failed: &BTreeSet<u32>) -> Result<Selection> {
        let mut all = Cases::new();
        let mut failures = Cases::new();
        for n in 1..=6 {
            let path = root.join(format!("test-evidence-macos-{n}"));
            let source = read(&path.join("source.txt"))?;
            if source.trim() != format!("{} {} {} {n}", self.head_sha, self.id, self.run_attempt) {
                return fail("wrong artifact revision, attempt or partition");
            }
            let report: Partition =
                serde_json::from_str(&read(&path.join("partition-report.json"))?)?;
            let [prepare, tests] = report.stages;
            let xml = read(&path.join("junit.xml"))?;
            let result = local::junit(&xml)?;
            let expected = inventory(&read(&path.join("prepare.stdout.log"))?)?;
            let (cases, broken) = junit_cases(&xml)?;
            if cases != expected
                || result.executed != cases.len() as u64
                || cases.is_empty()
                || !cases.is_disjoint(&all)
                || report.expected_tests != result.executed
                || report.executed_tests != result.executed
                || prepare.name != "prepare"
                || prepare.timed_out
                || prepare.exit_code != 0
                || tests.name != "tests"
                || tests.timed_out
                || (tests.exit_code == 0) != result.passed
                || result.elapsed_ms > 180_000
                || result.failed != broken.len() as u64
                || failed.contains(&n) == broken.is_empty()
            {
                return fail("incomplete or inconsistent partition evidence");
            }
            all.extend(cases);
            failures.extend(broken);
        }
        if failures.is_empty() {
            return fail("no failed test identified");
        }
        Ok(Selection::Failed(failures))
    }
}

/// A missing or unreadable report triggers a full diagnostic, never a green skip.
pub(super) fn select(sha: &str, output: &Path) -> (Selection, String) {
    let mut source = String::new();
    let choice = match lookup(sha, output, &mut source) {
        Ok(choice) => choice,
        Err(e) => {
            source.push_str(&format!("{e}. Full workspace check required.\n"));
            Selection::Full
        }
    };
    (choice, source)
}

fn lookup(sha: &str, output: &Path, source: &mut String) -> Result<Selection> {
    let list = api(
        FORK,
        &format!("actions/workflows/ci-platform.yml/runs?branch=master&head_sha={sha}&per_page=1"),
    )?;
    let run: Run = serde_json::from_value(
        list.pointer("/workflow_runs/0")
            .ok_or("no platform run for master")?
            .clone(),
    )?;
    if run.head_sha != sha
        || run.head_branch != "master"
        || run.path != ".github/workflows/ci-platform.yml"
    {
        return fail("unexpected platform run");
    }
    let id = run.id;
    let attempt = run.run_attempt;
    source.push_str(&format!(
        "https://github.com/{FORK}/actions/runs/{id}/attempts/{attempt}\n"
    ));
    if run.status != "completed" {
        return Ok(Selection::Pending);
    }
    let jobs = api(
        FORK,
        &format!("actions/runs/{id}/attempts/{attempt}/jobs?per_page=100"),
    )?;
    let failed = run.failed_shards(&jobs)?;
    let listing = api(FORK, &format!("actions/runs/{id}/artifacts?per_page=100"))?;
    let artifacts = listing
        .get("artifacts")
        .and_then(Value::as_array)
        .ok_or("missing artifact list")?;
    for n in 1..=6 {
        let name = format!("test-evidence-macos-{n}");
        if !artifacts.iter().any(|a| {
            a["name"] == name
                && a["expired"] == false
                && a.pointer("/workflow_run/id").and_then(Value::as_u64) == Some(id)
                && a.pointer("/workflow_run/head_sha").and_then(Value::as_str) == Some(sha)
        }) {
            return fail(format!("missing {name}"));
        }
    }
    if failed.is_empty() {
        return Ok(Selection::Green);
    }
    capture(
        Command::new("gh")
            .args([
                "run",
                "download",
                &id.to_string(),
                "--repo",
                FORK,
                "--pattern",
                "test-evidence-macos-*",
                "--dir",
            ])
            .arg(output),
    )?;
    run.reports(output, &failed)
}

pub(super) fn inventory(text: &str) -> Result<Cases> {
    let data: Value = serde_json::from_str(text)?;
    let mut cases = Cases::new();
    for (binary, suite) in data
        .get("rust-suites")
        .and_then(Value::as_object)
        .ok_or("missing suites")?
    {
        for (name, case) in suite["testcases"].as_object().ok_or("missing cases")? {
            if case["ignored"] == false
                && case.pointer("/filter-match/status").and_then(Value::as_str) == Some("matches")
            {
                cases.insert((binary.clone(), name.clone()));
            }
        }
    }
    Ok(cases)
}

fn junit_cases(xml: &str) -> Result<(Cases, Cases)> {
    let mut reader = Reader::from_str(xml);
    let mut cases = Cases::new();
    let mut failed = Cases::new();
    let mut current = None;
    loop {
        let event = reader.read_event()?;
        match &event {
            Event::Start(e) | Event::Empty(e) if e.name().as_ref() == b"testcase" => {
                let attribute = |key| -> Result<String> {
                    Ok(e.try_get_attribute(key)?
                        .ok_or("missing JUnit identity")?
                        .decoded_and_normalized_value(
                            quick_xml::XmlVersion::Implicit1_0,
                            reader.decoder(),
                        )?
                        .into_owned())
                };
                let pair = (attribute("classname")?, attribute("name")?);
                if current.is_some() || !cases.insert(pair.clone()) {
                    return fail("duplicate or nested JUnit case");
                }
                if matches!(event, Event::Start(_)) {
                    current = Some(pair);
                }
            }
            Event::Start(e) | Event::Empty(e)
                if matches!(e.name().as_ref(), b"failure" | b"error") =>
            {
                failed.insert(current.clone().ok_or("failure without testcase")?);
            }
            Event::End(e) if e.name().as_ref() == b"testcase" => current = None,
            Event::Eof => break,
            _ => {}
        }
    }
    Ok((cases, failed))
}

// Only pass exact, literal names as one argv element. Anything outside the
// workspace's identifier alphabet or the command length budget gets a full run.
pub(super) fn filter(cases: &Cases) -> Option<String> {
    let literal = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_:./".contains(&b))
    };
    let mut expr = String::new();
    for (binary, test) in cases {
        if !literal(binary) || !literal(test) {
            return None;
        }
        if !expr.is_empty() {
            expr.push_str(" | ");
        }
        expr.push_str(&format!("(binary_id(={binary}) & test(={test}))"));
        if expr.len() > 32768 {
            return None;
        }
    }
    (!expr.is_empty()).then_some(expr)
}

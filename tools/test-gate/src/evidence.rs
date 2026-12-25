// SPDX-License-Identifier: MPL-2.0
//! Name-level verification shared by local gates, CI partitions and Mac repeats.

use crate::{
    Result, fail, local, read,
    report::{Report, Scope},
};
use quick_xml::{Reader, events::Event};
use serde_json::Value;
use std::{collections::BTreeSet, path::Path};

pub(crate) type Cases = BTreeSet<(String, String)>;

fn listed(text: &str, ignored: bool, full: bool) -> Result<Cases> {
    let data: Value = serde_json::from_str(text)?;
    let mut cases = Cases::new();
    for (binary, suite) in data
        .get("rust-suites")
        .and_then(Value::as_object)
        .ok_or("missing nextest suite inventory")?
    {
        for (name, case) in suite
            .get("testcases")
            .and_then(Value::as_object)
            .ok_or("unlisted test suite")?
        {
            let skip = case
                .get("ignored")
                .and_then(Value::as_bool)
                .ok_or("missing ignored flag")?;
            let matched = case
                .pointer("/filter-match/status")
                .and_then(Value::as_str)
                .ok_or("missing filter result")?;
            if !matches!(matched, "matches" | "mismatch") {
                return fail("unknown nextest filter result");
            }
            if full && !skip && matched != "matches" {
                return fail("full inventory contains a filtered-out test");
            }
            if skip == ignored && (ignored || matched == "matches") {
                cases.insert((binary.clone(), name.clone()));
            }
        }
    }
    Ok(cases)
}

pub(crate) fn inventory(text: &str) -> Result<Cases> {
    listed(text, false, false)
}

pub(crate) fn ignored(text: &str) -> Result<Vec<String>> {
    Ok(listed(text, true, false)?
        .into_iter()
        .map(|(binary, name)| format!("{binary}::{name}"))
        .collect())
}

pub(crate) fn junit_cases(xml: &str) -> Result<(Cases, Cases)> {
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
                if current.is_some()
                    || pair.0.is_empty()
                    || pair.1.is_empty()
                    || !cases.insert(pair.clone())
                {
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
            Event::Start(e) | Event::Empty(e)
                if matches!(
                    e.name().as_ref(),
                    b"skipped" | b"rerunFailure" | b"rerunError" | b"flakyFailure" | b"flakyError"
                ) =>
            {
                return fail("skipped or retried JUnit case");
            }
            Event::End(e) if e.name().as_ref() == b"testcase" => current = None,
            Event::Eof => break,
            _ => {}
        }
    }
    Ok((cases, failed))
}

pub(crate) fn verify(dir: &Path) -> Result<local::TestResult> {
    let xml = read(&dir.join("junit.xml"))?;
    let result = local::junit(&xml)?;
    let expected = inventory(&read(&dir.join("prepare.stdout.log"))?)?;
    let (actual, failed) = junit_cases(&xml)?;
    if actual != expected || actual.is_empty() {
        return fail(format!(
            "test inventory mismatch (first missing {:?}, unexpected {:?})",
            expected.difference(&actual).next(),
            actual.difference(&expected).next()
        ));
    }
    if result.executed != actual.len() as u64 || result.failed != failed.len() as u64 {
        return fail("inconsistent JUnit outcomes");
    }
    Ok(result)
}

pub(crate) fn full_inventory(list: &str, allowlist: &str) -> Result<u64> {
    let expected = listed(list, false, true)?;
    let mut allowed = Vec::new();
    for line in allowlist
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        let (binary, name) = line
            .split_once(' ')
            .ok_or("invalid ignored-test allowlist")?;
        allowed.push(format!("{binary}::{name}"));
    }
    allowed.sort();
    if ignored(list)? != allowed {
        return fail("ignored test inventory changed");
    }
    if expected.is_empty() {
        return fail("empty full inventory");
    }
    Ok(expected.len() as u64)
}

// A PR artifact is data. In particular its paths, scripts and binaries have no
// authority in the separate publisher. Read only the three known evidence files.
pub(crate) fn full(dir: &Path, allowlist: &str) -> Result<Report> {
    let report: Report = serde_json::from_str(&read(&dir.join("report.json"))?)?;
    report.validate()?;
    if report.scope != Scope::Full || report.merge_parent.is_some() {
        return fail("expected a full, committed-source gate");
    }
    let result = verify(dir)?;
    let list = read(&dir.join("prepare.stdout.log"))?;
    let expected = full_inventory(&list, allowlist)?;
    if !result.passed
        || report.ignored_tests != ignored(&list)?
        || result.executed != report.executed_tests
        || expected != report.expected_tests
        || !report
            .stages
            .iter()
            .any(|s| s.name == "tests" && s.elapsed_ms == result.elapsed_ms)
    {
        return fail("gate receipt disagrees with its inventory or JUnit evidence");
    }
    Ok(report)
}

// SPDX-License-Identifier: MPL-2.0
//! One command for gate, push, open and publish (issue #737, measure D5). The branch lands
//! back to back: the push, the pull request and the receipt follow one another within
//! seconds, so publication reaches the description inside the two-minute grace window of
//! the CI run that the push itself started, and the first run carries the green checks
//! instead of failing for want of a receipt and waiting for a rerun.

use crate::{
    Result, capture, capture_quiet, fail, git, github, local, read,
    report::{Report, Scope},
};
use std::{
    path::{Path, PathBuf},
    process::Command,
};

/// Options of one landing. No test filters and no platform overrides are accepted.
pub struct Options {
    /// Explicit selection for the fresh gate, or automatic.
    pub scope: Option<Scope>,
    /// Integration base ref for the fresh gate.
    pub base: String,
    /// Explicit CLI/UI contract assertion for the fresh gate.
    pub reason: Option<String>,
    /// An existing passing report to publish instead of running the gate.
    pub report: Option<PathBuf>,
    /// Join the shared gate queue even where joining is not automatic.
    pub wait: bool,
    /// Pin this pull request instead of looking the branch's one up.
    pub pr: Option<u64>,
    /// Owner/name override of the GitHub repository.
    pub repo: Option<String>,
}

/// Runs gate, push, open and publish for the current branch, in that order.
pub fn run(root: &Path, options: Options, ticket_path: Option<PathBuf>) -> Result<()> {
    let branch = git(root, &["rev-parse", "--abbrev-ref", "HEAD"])?;
    if branch == "HEAD" {
        return fail("detached HEAD: land moves a named branch");
    }
    if branch == "master" || branch == "main" {
        return fail("land moves a feature branch; refusing to push the base branch itself");
    }
    let repo = match options.repo.clone() {
        Some(repo) => repo,
        None => github::repository(root)?,
    };
    let report_path = gate(root, &options, ticket_path)?;
    let Some(report_path) = report_path else {
        // The queue's supervision re-executed this command with its ticket, and the gated
        // child owns the whole landing from here. The supervisor has nothing to publish.
        return Ok(());
    };
    git(root, &["push", "origin", "HEAD"])?;
    let number = match options.pr {
        Some(number) => number,
        None => open_pr(root, &repo, &branch)?,
    };
    github::publish(root, &repo, number, &report_path)?;
    println!(
        "land: PR #{number} of {repo} on branch {branch} carries the receipt from {}",
        report_path.display()
    );
    Ok(())
}

/// The gate step: pre-bound existing evidence, or a fresh report from the ordinary check.
/// The pre-binding runs before the push, so stale or foreign evidence never reaches the
/// remote.
fn gate(root: &Path, options: &Options, ticket_path: Option<PathBuf>) -> Result<Option<PathBuf>> {
    if let Some(path) = &options.report {
        let report: Report = serde_json::from_str(&read(path)?)?;
        report.validate()?;
        let snapshot = local::snapshot(root, false)?;
        if report.commit != snapshot.commit {
            return fail(format!(
                "report is for commit {}, but HEAD is {}",
                report.commit, snapshot.commit
            ));
        }
        if report.tree != snapshot.tree {
            return fail("report is for another tree: run the gate again on this source");
        }
        let ancestor = capture_quiet(Command::new("git").current_dir(root).args([
            "merge-base",
            "--is-ancestor",
            &report.base,
            "HEAD",
        ]));
        if ancestor.is_err() {
            return fail(format!(
                "report base {} is not an ancestor of HEAD: merge the base and run the gate again",
                report.base
            ));
        }
        return Ok(Some(path.clone()));
    }
    local::check(
        root,
        local::Options {
            scope: options.scope,
            base: options.base.clone(),
            reason: options.reason.clone(),
            report: None,
            staged_merge: false,
            wait: options.wait,
            quiet_window: true,
            guard: false,
        },
        ticket_path,
    )
}

/// Finds the branch's one open pull request, or creates it as a draft.
fn open_pr(root: &Path, repo: &str, branch: &str) -> Result<u64> {
    let Some((owner, _)) = repo.split_once('/') else {
        return fail("repository must be owner/name");
    };
    // Keep slashes in Git refs, but escape URL fragments and gh placeholders.
    let head = format!("{owner}:{branch}")
        .replace('%', "%25")
        .replace('#', "%23")
        .replace(['{', '}'], "%7D");
    let found = github::api(repo, &format!("pulls?head={head}&state=open"))?;
    let list = found
        .as_array()
        .ok_or_else(|| std::io::Error::other("GitHub returned no pull request list"))?;
    let mut numbers = Vec::new();
    for item in list {
        match item.get("number").and_then(serde_json::Value::as_u64) {
            Some(number) => numbers.push(number),
            None => return fail("GitHub returned a pull request without a number"),
        }
    }
    match numbers.as_slice() {
        [] => create_pr(root, repo, branch),
        [number] => Ok(*number),
        _ => fail(format!(
            "branch {branch} has {} open pull requests; pass --pr NUMBER",
            numbers.len()
        )),
    }
}

/// Creates the branch's draft pull request headlessly from the commit message; the
/// description is refined afterwards with the machine block carried verbatim.
fn create_pr(root: &Path, repo: &str, branch: &str) -> Result<u64> {
    let url = capture(Command::new("gh").current_dir(root).args([
        "pr", "create", "--repo", repo, "--head", branch, "--draft", "--fill",
    ]))?;
    let Some(line) = url.lines().next_back() else {
        return fail("gh did not print the pull request URL");
    };
    let Some(number) = line
        .rsplit('/')
        .next()
        .and_then(|tail| tail.parse::<u64>().ok())
    else {
        return fail(format!("gh printed no pull request URL: {line}"));
    };
    Ok(number)
}

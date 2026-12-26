// SPDX-License-Identifier: MPL-2.0
//! A pull request can supply evidence, never the publication destination or publisher.

use super::{
    Plan, api, confirm_stored, current_pr_matches, field, finalize_pr, store_report, tree,
};
use crate::{
    Result, evidence, fail, git, local, read,
    report::{Os, Report},
};
use serde_json::Value;
use std::{env, path::Path};

fn report(root: &Path, dir: &Path) -> Result<Report> {
    let allowed = read(&root.join(".config/ci-ignored.txt"))?;
    let result = evidence::full(dir, &allowed)?;
    if result.os != Os::Linux
        || result.arch != "x86_64"
        || !result.rustc.starts_with("rustc 1.99.1 ")
        || !result.cargo.starts_with("cargo 1.99.1 ")
    {
        return fail("unexpected hosted platform or compiler");
    }
    Ok(result)
}

/// Revalidate a candidate before reusing a complete hosted run on a clean checkout.
pub fn verify_checkout(root: &Path, dir: &Path) -> Result<()> {
    let evidence = report(root, dir)?;
    let source = local::snapshot(root, false)?;
    let base = env::var("BEAMCRAFT_HOSTED_BASE")
        .map_or_else(|_| git(root, &["rev-parse", "origin/master^{commit}"]), Ok)?;
    evidence.validate_pr(&source.commit, &base, &source.tree)?;
    git(
        root,
        &["merge-base", "--is-ancestor", &base, &source.commit],
    )?;
    Ok(())
}

// The plan and verdict jobs use the *same* artifact. No race with an asynchronous
// description update. refresh_pr still re-reads both live refs before CI can pass.
pub(super) fn plan(root: &Path, payload: &Value, repo: &str, dir: &Path) -> Result<Plan> {
    let pr = payload.get("pull_request").ok_or("missing pull request")?;
    if field(pr, "/state")? != "open" {
        return fail("hosted planning requires an open PR");
    }
    let head = field(pr, "/head/sha")?;
    let result = report(root, dir)?;
    result.validate_pr(head, field(pr, "/base/sha")?, &tree(root, head)?)?;
    finalize_pr(root, pr, &result, repo)
}

fn destination(event: &str, payload: &Value, repo: &str, report: &Report) -> Result<u64> {
    if field(payload, "/repository/full_name")? != repo {
        return fail("wrong publishing repository");
    }
    let number = match event {
        "workflow_dispatch" if field(payload, "/ref")? == "refs/heads/master" => {
            field(payload, "/inputs/pr_number")?.parse()?
        }
        "workflow_run" => {
            let run = payload.get("workflow_run").ok_or("missing source run")?;
            if field(run, "/event")? != "pull_request"
                || field(run, "/conclusion")? != "success"
                || !matches!(
                    field(run, "/path")?,
                    ".github/workflows/ci.yml" | ".github/workflows/recorded-gate.yml"
                )
                || field(run, "/head_sha")? != report.commit
            {
                return fail("unrelated or unsuccessful source run");
            }
            let prs = run
                .get("pull_requests")
                .and_then(Value::as_array)
                .ok_or("no associated PRs")?;
            let [pr] = prs.as_slice() else {
                return fail("a unique PR association is required for automatic publication");
            };
            if field(pr, "/head/sha")? != report.commit || field(pr, "/base/sha")? != report.base {
                return fail("the recorded run belongs to another head/base");
            }
            pr.get("number")
                .and_then(Value::as_u64)
                .ok_or("no associated PR number")?
        }
        _ => return fail("hosted publication requires a trusted event"),
    };
    if number == 0 {
        return fail("invalid pull request number");
    }
    Ok(number)
}

/// Publish data from one successful Actions run, using the default branch's
/// executable. The PR commit is read with Git plumbing and never checked out.
pub fn publish(root: &Path, dir: &Path) -> Result<()> {
    let repo = env::var("GITHUB_REPOSITORY")?;
    let event = env::var("GITHUB_EVENT_NAME")?;
    let payload: Value = serde_json::from_str(&read(Path::new(&env::var("GITHUB_EVENT_PATH")?))?)?;
    let report = report(root, dir)?;
    let number = destination(&event, &payload, &repo, &report)?;
    let pr = api(&repo, &format!("pulls/{number}"))?;
    if field(&pr, "/state")? != "open" {
        return fail("PR is no longer open");
    }
    let head = field(&pr, "/head/sha")?;
    report.validate_pr(head, field(&pr, "/base/sha")?, &tree(root, head)?)?;
    finalize_pr(root, &pr, &report, &repo)?;
    // Fetching the head may take a while. Preserve any description edits made
    // during the fetch and don't patch a PR superseded in the meantime.
    let latest = api(&repo, &format!("pulls/{number}"))?;
    current_pr_matches(&pr, &latest)?;
    if field(&latest, "/state")? != "open" {
        return fail("PR closed during verification");
    }
    if latest
        .get("body")
        .and_then(Value::as_str)
        .is_some_and(|body| confirm_stored(body, &report).is_ok())
    {
        return super::check_live_base(&repo, &latest);
    }
    store_report(&repo, number, &latest, &report)
}

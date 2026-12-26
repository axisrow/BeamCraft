// SPDX-License-Identifier: MPL-2.0
//! Real Git events through the executable: no GitHub API or writes outside isolated fixtures.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use beamcraft_test_gate::{
    git, github, local, process,
    report::{self, Os, Report, STEPS, Scope, Stage},
};
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

static NEXT: AtomicU64 = AtomicU64::new(0);
struct Repo {
    temp: PathBuf,
    root: PathBuf,
}
impl Repo {
    fn new() -> Self {
        let temp = std::env::temp_dir().join(format!(
            "beamcraft-gate-events-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let root = temp.join("repo");
        std::fs::create_dir_all(root.join("apps/beamcraft-cli/src")).unwrap();
        std::fs::write(temp.join("outputs"), "").unwrap();
        let repo = Self { temp, root };
        repo.git(&["init", "-b", "master"]);
        repo.git(&["config", "user.name", "Gate test"]);
        repo.git(&["config", "user.email", "gate@example.invalid"]);
        repo.git(&["config", "commit.gpgsign", "false"]);
        std::fs::write(
            repo.root.join("apps/beamcraft-cli/src/one.rs"),
            "// first\n",
        )
        .unwrap();
        repo.commit("initial");
        repo
    }
    fn git(&self, args: &[&str]) -> String {
        git(&self.root, args).unwrap()
    }
    fn commit(&self, message: &str) {
        self.git(&["add", "."]);
        self.git(&["commit", "-m", message]);
    }
    fn report(&self, base: &str) -> Report {
        Report {
            version: 1,
            commit: self.git(&["rev-parse", "HEAD"]),
            tree: self.git(&["rev-parse", "HEAD^{tree}"]),
            base: base.into(),
            merge_parent: None,
            os: Os::Linux,
            arch: "x86_64".into(),
            scope: Scope::Full,
            scope_reason: None,
            cli_tested: true,
            ui_tested: true,
            ui_independent_reason: None,
            rustc: "rustc 1.99.1".into(),
            cargo: "cargo 1.99.1".into(),
            nextest: "cargo-nextest 0.9.149".into(),
            max_jobs: None,
            expected_tests: 2,
            executed_tests: 2,
            ignored_tests: Vec::new(),
            source_unchanged: true,
            stages: STEPS
                .iter()
                .map(|name| Stage {
                    name: (*name).into(),
                    exit_code: 0,
                    elapsed_ms: 10,
                    timed_out: false,
                })
                .collect(),
        }
    }
}
impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.temp);
    }
}

fn plan(repo: &Repo, event: &str, payload: serde_json::Value) -> (Stage, String, String) {
    let path = repo.temp.join("event.json");
    std::fs::write(&path, payload.to_string()).unwrap();
    let output = repo
        .temp
        .join(format!("run-{}", NEXT.fetch_add(1, Ordering::Relaxed)));
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_beamcraft-test-gate"));
    cmd.current_dir(&repo.root)
        .arg("ci-plan")
        .env("GITHUB_EVENT_NAME", event)
        .env("GITHUB_EVENT_PATH", path)
        .env("GITHUB_RUN_ATTEMPT", "1")
        .env("GITHUB_SHA", repo.git(&["rev-parse", "HEAD"]))
        .env("GITHUB_REPOSITORY", "test/repo")
        .env("GITHUB_OUTPUT", repo.temp.join("outputs"));
    let result = process::run("plan", &mut cmd, &output, Duration::from_secs(10)).unwrap();
    let out = std::fs::read_to_string(output.join("plan.stdout.log")).unwrap();
    let err = std::fs::read_to_string(output.join("plan.stderr.log")).unwrap();
    (result, out, err)
}

#[test]
fn planning_rechecks_both_sides_of_moves_and_the_entire_push() {
    let r = Repo::new();
    let base = r.git(&["rev-parse", "HEAD"]);
    let ui = "apps/beamcraft-ui/src/app.rs";
    std::fs::create_dir_all(r.root.join("apps/beamcraft-ui/src")).unwrap();
    std::fs::write(r.root.join(ui), "// window\n").unwrap();
    r.commit("window");
    let mut receipt = r.report(&base);
    receipt.scope = Scope::Ui;
    receipt.cli_tested = false;
    receipt.scope_reason = Some(report::selection([ui], None).1.into());
    receipt.stages.push(Stage {
        name: "ui-binaries".into(),
        exit_code: 0,
        elapsed_ms: 10,
        timed_out: false,
    });
    let event = |report: &Report| {
        serde_json::json!({"pull_request":{
            "head":{"sha":report.commit},"base":{"sha":report.base},"body":report::with_report("",report).unwrap()
        }})
    };
    let (status, _, err) = plan(&r, "pull_request", event(&receipt));
    assert_eq!(status.exit_code, 0, "{err}");
    let outputs = std::fs::read_to_string(r.temp.join("outputs")).unwrap();
    assert!(
        outputs.contains("scope=ui\npackages=-p beamcraft-ui\n"),
        "{outputs}"
    );

    let window = receipt.commit.clone();
    std::fs::create_dir_all(r.root.join("apps/beamcraft-cli/tests")).unwrap();
    let cli = "apps/beamcraft-cli/tests/moved.rs";
    r.git(&["mv", ui, cli]);
    r.commit("cross-app rename");
    let head = r.git(&["rev-parse", "HEAD"]);
    let paths = local::changed_paths(&r.root, &window, &head).unwrap();
    assert!(paths.iter().any(|p| p == ui) && paths.iter().any(|p| p == cli));
    receipt.base = window;
    receipt.commit = head.clone();
    receipt.tree = r.git(&["rev-parse", "HEAD^{tree}"]);
    assert_ne!(plan(&r, "pull_request", event(&receipt)).0.exit_code, 0);

    r.git(&["rm", cli]);
    r.commit("remove console test");
    let mut deleted = r.report(&head);
    deleted.scope = Scope::Cli;
    deleted.ui_tested = false;
    deleted.scope_reason = Some(report::selection([cli], None).1.into());
    assert_eq!(plan(&r, "pull_request", event(&deleted)).0.exit_code, 0);
    let outputs = std::fs::read_to_string(r.temp.join("outputs")).unwrap();
    assert!(outputs.contains("scope=cli\npackages=-p beamcraft-cli -p beamcraft-usd-worker\n"));
    // The last commit is CLI-only, but the complete range includes a UI deletion.
    deleted.base = receipt.base;
    assert_ne!(plan(&r, "pull_request", event(&deleted)).0.exit_code, 0);
}

#[test]
fn pr_event_requires_current_head_base_source_tree_and_eligible_scope() {
    let r = Repo::new();
    let base = r.git(&["rev-parse", "HEAD"]);
    std::fs::write(
        r.root.join("apps/beamcraft-cli/src/one.rs"),
        "// changed CLI\n",
    )
    .unwrap();
    r.commit("CLI change");
    let report = r.report(&base);
    let body = report::with_report("Human text", &report).unwrap();
    let payload = serde_json::json!({"pull_request":{"head":{"sha":report.commit},"base":{"sha":base},"body":body}});
    let (status, out, err) = plan(&r, "pull_request", payload.clone());
    assert_eq!(status.exit_code, 0, "{err}");
    let selected: github::Plan = serde_json::from_str(&out).unwrap();
    assert_eq!(selected.oses, vec!["macos-15", "windows-latest"]);
    let mut stale = payload.clone();
    stale["pull_request"]["base"]["sha"] = report.commit.clone().into();
    assert_ne!(plan(&r, "pull_request", stale).0.exit_code, 0);
    let mut missing = payload.clone();
    missing["pull_request"]["body"] = "no machine result".into();
    assert_ne!(plan(&r, "pull_request", missing).0.exit_code, 0);
    r.git(&["commit", "--allow-empty", "-m", "new head"]);
    let mut stale = payload;
    stale["pull_request"]["head"]["sha"] = r.git(&["rev-parse", "HEAD"]).into();
    assert_ne!(plan(&r, "pull_request", stale).0.exit_code, 0);
    std::fs::write(r.root.join("Cargo.toml"), "[workspace]\n").unwrap();
    r.commit("shared manifest change");
    let mut report = r.report(&base);
    report.scope = Scope::Cli;
    report.ui_tested = false;
    report.ui_independent_reason = Some("declared independent but paths disagree".into());
    let payload = serde_json::json!({"pull_request":{"head":{"sha":report.commit},"base":{"sha":base},"body":report::with_report("",&report).unwrap()}});
    assert_ne!(plan(&r, "pull_request", payload).0.exit_code, 0);
}

#[test]
fn sync_transport_accepts_the_tested_merge_and_rejects_a_different_committed_tree() {
    let r = Repo::new();
    r.git(&["checkout", "-b", "upstream"]);
    std::fs::write(
        r.root.join("apps/beamcraft-cli/src/one.rs"),
        "// upstream change\n",
    )
    .unwrap();
    r.commit("upstream");
    let upstream = r.git(&["rev-parse", "HEAD"]);
    r.git(&["checkout", "master"]);
    std::fs::write(r.root.join("README.md"), "fork\n").unwrap();
    r.commit("fork change");
    let base = r.git(&["rev-parse", "HEAD"]);
    r.git(&["merge", "--no-commit", "--no-ff", "upstream"]);
    let mut report = r.report(&base);
    report.tree = r.git(&["write-tree"]);
    report.merge_parent = Some(upstream);
    let path = r.temp.join("sync.json");
    std::fs::write(&path, serde_json::to_vec(&report).unwrap()).unwrap();
    let trailer = github::sync_trailer(&r.root, &path).unwrap();
    r.git(&["commit", "-m", "sync", "-m", &trailer]);
    github::verify_sync(&r.root, &path).unwrap();
    let (status, out, err) = plan(&r, "push", serde_json::json!({}));
    assert_eq!(status.exit_code, 0, "{err}");
    assert_eq!(
        serde_json::from_str::<github::Plan>(&out)
            .unwrap()
            .oses
            .len(),
        2
    );
    std::fs::write(r.root.join("README.md"), "changed after the gate\n").unwrap();
    r.git(&["add", "."]);
    r.git(&["commit", "--amend", "--no-edit"]);
    assert!(github::verify_sync(&r.root, &path).is_err());
    assert_ne!(plan(&r, "push", serde_json::json!({})).0.exit_code, 0);
}

type FakeFetch<'a> = &'a mut dyn FnMut(&str, u64) -> beamcraft_test_gate::Result<serde_json::Value>;

fn plan_with_grace(
    r: &Repo,
    payload: serde_json::Value,
    attempt: u32,
    grace: Duration,
    fetch: FakeFetch<'_>,
) -> beamcraft_test_gate::Result<github::Plan> {
    github::plan_with(
        &r.root,
        "pull_request",
        &payload,
        r.git(&["rev-parse", "HEAD"]).trim(),
        "test/repo",
        attempt,
        fetch,
        grace,
    )
}

fn opened_payload(body: &str, head: &str, base: &str) -> serde_json::Value {
    serde_json::json!({"pull_request":{"number":7,"state":"open","head":{"sha":head},"base":{"sha":base},"body":body}})
}

#[test]
fn fork_ci_never_waits_for_a_mac_regardless_of_receipt_os() {
    let r = Repo::new();
    let mut report = r.report(&r.git(&["rev-parse", "HEAD"]));
    for os in [Os::Linux, Os::Windows, Os::Macos] {
        report.os = os;
        let body = report::with_report("", &report).unwrap();
        let payload = opened_payload(&body, &report.commit, &report.base);
        let p = github::plan_with(
            &r.root,
            "pull_request",
            &payload,
            &report.commit,
            "axisrow/BeamCraft",
            1,
            &mut |_, _| panic!("valid receipt"),
            Duration::ZERO,
        )
        .unwrap();
        assert_eq!(p.local_os, os);
        assert_eq!(p.oses, ["ubuntu-latest", "windows-latest"]);
        assert_eq!(p.primary, "ubuntu-latest");
    }
}

#[test]
fn a_receipt_published_after_the_push_is_found_within_the_grace_window() {
    let r = Repo::new();
    let base = r.git(&["rev-parse", "HEAD"]);
    std::fs::write(
        r.root.join("apps/beamcraft-cli/src/one.rs"),
        "// changed CLI\n",
    )
    .unwrap();
    r.commit("CLI change");
    let report = r.report(&base);
    let good = report::with_report("Human text", &report).unwrap();
    let payload = opened_payload("no receipt yet", &report.commit, &base);
    let mut calls = 0_u32;
    let mut fetch = |_repo: &str, number: u64| {
        calls += 1;
        assert_eq!(number, 7);
        if calls == 1 {
            Ok(serde_json::json!({"body":"still no receipt"}))
        } else {
            Ok(serde_json::json!({"body":good.clone()}))
        }
    };
    let selected =
        plan_with_grace(&r, payload, 1, Duration::from_secs(1), &mut fetch).expect("grace receipt");
    assert_eq!(selected.oses, vec!["macos-15", "windows-latest"]);
    assert_eq!(calls, 2);
}

#[test]
fn a_window_without_any_receipt_fails_bounded() {
    let r = Repo::new();
    let base = r.git(&["rev-parse", "HEAD"]);
    let payload = opened_payload("no receipt ever", &r.git(&["rev-parse", "HEAD"]), &base);
    let mut fetch = |_repo: &str, _number: u64| Ok(serde_json::json!({"body":"never"}));
    let start = Instant::now();
    let error = plan_with_grace(&r, payload, 1, Duration::from_secs(1), &mut fetch)
        .expect_err("an absent receipt must still fail");
    assert!(
        start.elapsed() < Duration::from_secs(10),
        "must stay bounded"
    );
    assert!(error.to_string().contains("grace window"), "{error}");
}

#[test]
fn a_live_receipt_for_another_head_never_satisfies_this_run() {
    let r = Repo::new();
    let base = r.git(&["rev-parse", "HEAD"]);
    let report = r.report(&base);
    std::fs::write(r.root.join("README.md"), "advanced\n").unwrap();
    r.commit("newer head, receipt not for this run");
    let newer = r.report(&base);
    let live = report::with_report("", &newer).unwrap();
    let payload = opened_payload("stale snapshot", &report.commit, &base);
    let mut fetch = |_repo: &str, _number: u64| Ok(serde_json::json!({"body":live.clone()}));
    let error = plan_with_grace(&r, payload, 1, Duration::from_secs(1), &mut fetch)
        .expect_err("a newer head's receipt is not this run's evidence");
    assert!(error.to_string().contains("grace window"), "{error}");
}

#[test]
fn a_current_payload_receipt_never_reaches_the_live_poll() {
    let r = Repo::new();
    let base = r.git(&["rev-parse", "HEAD"]);
    let report = r.report(&base);
    let body = report::with_report("Human text", &report).unwrap();
    let payload = opened_payload(&body, &report.commit, &base);
    let mut fetch = |_repo: &str, _number: u64| -> beamcraft_test_gate::Result<serde_json::Value> {
        panic!("the fast path must not consult the API")
    };
    let selected = plan_with_grace(&r, payload, 1, Duration::from_secs(30), &mut fetch).unwrap();
    assert_eq!(selected.oses, vec!["macos-15", "windows-latest"]);
}

#[test]
fn a_replay_skips_the_snapshot_and_plans_from_the_live_description_only() {
    let r = Repo::new();
    let base = r.git(&["rev-parse", "HEAD"]);
    let report = r.report(&base);
    std::fs::write(r.root.join("README.md"), "advanced\n").unwrap();
    r.commit("newer head, live receipt not for this run");
    let newer = r.report(&base);
    let live = report::with_report("", &newer).unwrap();
    // The replayed payload carries a snapshot receipt that is current for this
    // run; a replay must still refuse it and plan from the live description.
    let stale_snapshot = report::with_report("Human text", &report).unwrap();
    let payload = opened_payload(&stale_snapshot, &report.commit, &base);
    let mut fetch = |_repo: &str, _number: u64| Ok(serde_json::json!({"body":live.clone()}));
    let error = plan_with_grace(&r, payload, 2, Duration::from_secs(1), &mut fetch)
        .expect_err("a replay must not trust the event snapshot's receipt");
    assert!(error.to_string().contains("grace window"), "{error}");
}

#[test]
fn a_replay_finds_a_receipt_published_after_the_original_trigger() {
    let r = Repo::new();
    let base = r.git(&["rev-parse", "HEAD"]);
    std::fs::write(
        r.root.join("apps/beamcraft-cli/src/one.rs"),
        "// changed CLI\n",
    )
    .unwrap();
    r.commit("CLI change");
    let report = r.report(&base);
    let good = report::with_report("Human text", &report).unwrap();
    let payload = opened_payload("no receipt yet", &report.commit, &base);
    let mut fetch = |_repo: &str, number: u64| {
        assert_eq!(number, 7);
        Ok(serde_json::json!({"body":good.clone()}))
    };
    let selected = plan_with_grace(&r, payload, 2, Duration::from_secs(1), &mut fetch)
        .expect("a replay reads the published live receipt");
    assert_eq!(selected.oses, vec!["macos-15", "windows-latest"]);
}

fn hosted_fixture(r: &Repo) -> Report {
    let base = r.git(&["rev-parse", "HEAD"]);
    std::fs::create_dir(r.root.join(".config")).unwrap();
    std::fs::write(r.root.join(".config/ci-ignored.txt"), "helper fixture\n").unwrap();
    r.commit("explicit ignore list");
    let mut report = r.report(&base);
    report.cargo.push_str(" (test)");
    report.rustc.push_str(" (test)");
    report.ignored_tests = vec!["helper::fixture".into()];
    std::fs::write(
        r.temp.join("report.json"),
        serde_json::to_vec(&report).unwrap(),
    )
    .unwrap();
    let list = serde_json::json!({"test-count":3,"rust-suites":{
        "one":{"binary-id":"one","status":"listed","testcases":{"test":{"ignored":false,"filter-match":{"status":"matches"}}}},
        "two":{"binary-id":"two","status":"listed","testcases":{"test":{"ignored":false,"filter-match":{"status":"matches"}}}},
        "helper":{"binary-id":"helper","status":"listed","testcases":{"fixture":{"ignored":true,"filter-match":{"status":"mismatch"}}}}
    }});
    std::fs::write(r.temp.join("prepare.stdout.log"), list.to_string()).unwrap();
    std::fs::write(r.temp.join("junit.xml"), r#"<testsuites tests="2" errors="0" failures="0" skipped="0" time="0.010"><testsuite name="one"><testcase classname="one" name="test"/></testsuite><testsuite name="two"><testcase classname="two" name="test"/></testsuite></testsuites>"#).unwrap();
    report
}

#[test]
fn hosted_reuse_requires_exact_names_outcomes_toolchain_and_source() {
    let repo = Repo::new();
    let report = hosted_fixture(&repo);
    let verify = || github::hosted::verify_checkout(&repo.root, &repo.temp);
    // Exercise the binary so each invocation gets an isolated base environment.
    let check = |base: &str| {
        Command::new(env!("CARGO_BIN_EXE_beamcraft-test-gate"))
            .current_dir(&repo.root)
            .args(["verify-hosted", "--report"])
            .arg(repo.temp.join("report.json"))
            .env("BEAMCRAFT_HOSTED_BASE", base)
            .output()
            .unwrap()
            .status
            .success()
    };
    assert!(check(&report.base));
    assert!(!check(&report.commit));
    let path = repo.temp.join("junit.xml");
    let xml = std::fs::read_to_string(&path).unwrap();
    for invalid in [
        xml.replace("two", "one"),
        xml.replace("two", "other"),
        xml.replace(r#"testsuite name="one""#, r#"testsuite name="wrong""#),
        xml.replace("0.010", "0.011"),
        xml.replace(
            r#"classname="one" name="test"/>"#,
            r#"classname="one" name="test"><skipped/></testcase>"#,
        ),
        xml.replace(
            r#"classname="one" name="test"/>"#,
            r#"classname="one" name="test"><rerunFailure/></testcase>"#,
        ),
        xml.replace(
            r#"classname="one" name="test"/>"#,
            r#"classname="one" name="test"><failure/></testcase>"#,
        ),
    ] {
        std::fs::write(&path, invalid).unwrap();
        assert!(!check(&report.base));
    }
    std::fs::write(&path, xml).unwrap();
    let inventory = repo.temp.join("prepare.stdout.log");
    let list = std::fs::read_to_string(&inventory).unwrap();
    for bad in [
        list.replace("fixture", "unapproved"),
        list.replace("listed", "skipped"),
        list.replace(r#""binary-id":"one""#, r#""binary-id":"other""#),
        list.replace(r#""test-count":3"#, r#""test-count":4"#),
    ] {
        std::fs::write(&inventory, bad).unwrap();
        assert!(!check(&report.base));
    }
    std::fs::write(&inventory, list).unwrap();
    let mut wrong = report.clone();
    wrong.rustc = "rustc 1.99.2".into();
    std::fs::write(
        repo.temp.join("report.json"),
        serde_json::to_vec(&wrong).unwrap(),
    )
    .unwrap();
    assert!(verify().is_err());
    std::fs::write(
        repo.temp.join("report.json"),
        serde_json::to_vec(&report).unwrap(),
    )
    .unwrap();
    std::fs::write(repo.root.join("untracked.rs"), "").unwrap();
    assert!(!check(&report.base));
}

#[test]
fn hosted_plan_needs_no_description_and_never_uses_one_to_mask_a_bad_artifact() {
    let r = Repo::new();
    let report = hosted_fixture(&r);
    let event = r.temp.join("payload");
    let run = |body: &str, head: &str| {
        let payload = opened_payload(body, head, &report.base);
        std::fs::write(&event, payload.to_string()).unwrap();
        Command::new(env!("CARGO_BIN_EXE_beamcraft-test-gate"))
            .current_dir(&r.root)
            .arg("ci-plan")
            .env("BEAMCRAFT_HOSTED_EVIDENCE", &r.temp)
            .env("GITHUB_EVENT_NAME", "pull_request")
            .env("GITHUB_EVENT_PATH", &event)
            .env("GITHUB_REPOSITORY", github::FORK)
            .env("GITHUB_SHA", &report.commit)
            .env("GITHUB_OUTPUT", r.temp.join("outputs"))
            .output()
            .unwrap()
            .status
            .success()
    };
    assert!(run("not published yet", &report.commit));
    assert!(!run("", &report.base));
    std::fs::remove_file(r.temp.join("junit.xml")).unwrap();
    assert!(!run(
        &report::with_report("", &report).unwrap(),
        &report.commit
    ));
}

#[cfg(unix)]
#[test]
fn the_default_branch_publisher_accepts_only_the_associated_pr_and_never_checks_it_out() {
    use serde_json::json;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    let r = Repo::new();
    let mut report = hosted_fixture(&r);
    // The trusted checkout has its own allowlist and no files added in the PR.
    let trusted = report.commit.clone();
    fs::write(r.root.join("untrusted"), "PR content").unwrap();
    r.commit("PR head");
    report.commit = r.git(&["rev-parse", "HEAD"]);
    report.tree = r.git(&["rev-parse", "HEAD^{tree}"]);
    let path = r.temp.join("report.json");
    fs::write(&path, serde_json::to_vec(&report).unwrap()).unwrap();
    r.git(&["switch", "--detach", &trusted]);
    let head = &report.commit;
    let base = &report.base;
    let pr = json!({"number":42,"state":"open","body":"Human description","head":{"sha":head},"base":{"sha":base,"ref":"master"}});
    fs::write(r.temp.join("live"), pr.to_string()).unwrap();
    let after = json!({"state":"open","head":{"sha":head},"base":{"sha":base,"ref":"master"}});
    fs::write(r.temp.join("after"), after.to_string()).unwrap();
    let target = json!({"ref":"refs/heads/master","object":{"sha":base}});
    fs::write(r.temp.join("tip"), target.to_string()).unwrap();
    let fake = r.temp.join("gh");
    fs::write(
        &fake,
        r#"#!/bin/sh
set -eu
test ! -e untrusted
case "$*" in
    "api repos/test/repo/pulls/42")
        if test -f "$FAKE/patched"; then
            sed 's/}$/,/' "$FAKE/after"
            sed 's/^{//' "$FAKE/patched"
        else
            cat "$FAKE/live"
        fi ;;
    "api repos/test/repo/git/ref/heads/master") cat "$FAKE/tip" ;;
    "api --method PATCH repos/test/repo/pulls/42 --input -") cat > "$FAKE/patched" ;;
    *) exit 99 ;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o700)).unwrap();
    let mut paths = vec![r.temp.clone()];
    paths.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
    let search = std::env::join_paths(paths).unwrap();
    let event = r.temp.join("publish-event");
    // Verdict runs before publication. It verifies the same artifact against
    // the live refs, independent of the PR description and eventual writer.
    let payload = json!({"pull_request":pr});
    fs::write(&event, payload.to_string()).unwrap();
    let needs = json!({
        "plan":{"result":"success","outputs":{"local_os":"linux"}},
        "quality":{"result":"success"},"wasm":{"result":"success"},
        "deny":{"result":"success"},"build-timings":{"result":"skipped"}
    });
    let verdict = || {
        Command::new(env!("CARGO_BIN_EXE_beamcraft-test-gate"))
            .current_dir(&r.root)
            .arg("ci-verdict")
            .env("BEAMCRAFT_HOSTED_EVIDENCE", &r.temp)
            .env("GATE_NEEDS", needs.to_string())
            .env("GATE_OSES", r#"["macos-15","windows-latest"]"#)
            .env("GATE_SCOPE", "full")
            .env("GITHUB_EVENT_NAME", "pull_request")
            .env("GITHUB_EVENT_PATH", &event)
            .env("GITHUB_REPOSITORY", "test/repo")
            .env("PATH", &search)
            .env("FAKE", &r.temp)
            .env_remove("GH_TOKEN")
            .env_remove("GITHUB_TOKEN")
            .output()
            .unwrap()
    };
    let accepted = verdict();
    assert!(
        accepted.status.success(),
        "{}",
        String::from_utf8_lossy(&accepted.stderr)
    );
    for changed in [
        pr.to_string().replace("open", "closed"),
        pr.to_string().replace(head, base),
    ] {
        fs::write(r.temp.join("live"), changed).unwrap();
        assert!(!verdict().status.success());
    }
    fs::write(r.temp.join("live"), pr.to_string()).unwrap();
    fs::write(r.temp.join("tip"), target.to_string().replace(base, head)).unwrap();
    assert!(!verdict().status.success());
    fs::write(r.temp.join("tip"), target.to_string()).unwrap();
    let send = |name: &str, payload: serde_json::Value| {
        fs::write(&event, payload.to_string()).unwrap();
        Command::new(env!("CARGO_BIN_EXE_beamcraft-test-gate"))
            .current_dir(&r.root)
            .args(["publish-hosted", "--report"])
            .arg(&path)
            .env("GITHUB_EVENT_NAME", name)
            .env("GITHUB_EVENT_PATH", &event)
            .env("GITHUB_REPOSITORY", "test/repo")
            .env("PATH", &search)
            .env("FAKE", &r.temp)
            .env_remove("GH_TOKEN")
            .env_remove("GITHUB_TOKEN")
            .output()
            .unwrap()
    };
    let run = |conclusion: &str, prs: Vec<serde_json::Value>| {
        json!({"repository":{"full_name":"test/repo"},
        "workflow_run":{"event":"pull_request","path":".github/workflows/ci.yml",
            "conclusion":conclusion,"head_sha":head,"pull_requests":prs}})
    };
    for payload in [
        run("failure", vec![pr.clone()]),
        run("success", vec![]),
        run("success", vec![pr.clone(), pr.clone()]),
        run(
            "success",
            vec![json!({"number":42,"head":{"sha":base},"base":{"sha":base}})],
        ),
    ] {
        assert!(!send("workflow_run", payload).status.success());
    }
    let dispatch = |branch: &str| json!({"repository":{"full_name":"test/repo"},"ref":branch,"inputs":{"pr_number":"42"}});
    assert!(
        !send("workflow_dispatch", dispatch("refs/heads/pr"))
            .status
            .success()
    );
    assert!(!r.temp.join("patched").exists());
    let sent = send("workflow_run", run("success", vec![pr]));
    assert!(
        sent.status.success(),
        "{}",
        String::from_utf8_lossy(&sent.stderr)
    );
    let patched: serde_json::Value =
        serde_json::from_slice(&fs::read(r.temp.join("patched")).unwrap()).unwrap();
    let body = patched.get("body").unwrap().as_str().unwrap();
    assert!(body.starts_with("Human description"));
    assert_eq!(report::from_body(body).unwrap(), report);
    fs::remove_file(r.temp.join("patched")).unwrap();
    assert!(
        send("workflow_dispatch", dispatch("refs/heads/master"))
            .status
            .success()
    );
    // The human description and receipt survive, but the ref moved while
    // GitHub was storing them. The publisher must signal the failed handoff.
    fs::remove_file(r.temp.join("patched")).unwrap();
    fs::write(r.temp.join("after"), after.to_string().replace(head, base)).unwrap();
    assert!(
        !send("workflow_dispatch", dispatch("refs/heads/master"))
            .status
            .success()
    );
    assert_eq!(r.git(&["rev-parse", "HEAD"]), trusted);
    assert!(!r.root.join("untrusted").exists());
}

#[cfg(unix)]
fn simulated_cargo(repo: &Repo) -> std::ffi::OsString {
    use std::{fs, os::unix::fs::PermissionsExt};
    let _ = hosted_fixture(repo);
    fs::create_dir(repo.temp.join("system tmp")).unwrap();
    fs::write(
        repo.root.join(".config/nextest.toml"),
        "path = \"junit.xml\"\n",
    )
    .unwrap();
    fs::write(repo.root.join(".gitignore"), "/target\n").unwrap();
    repo.commit("gate configuration");
    let mut paths = vec![repo.temp.clone()];
    paths.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
    let search = std::env::join_paths(paths).unwrap();
    let cargo = repo.temp.join("cargo");
    fs::write(
        &cargo,
        r#"#!/bin/sh
set -eu
test -z "${CARGO_PKG_VERSION+x}"
test -z "${CARGO_MANIFEST_DIR+x}"
case "$*" in
    "nextest run "*|"test "*--doc*)
        test "$(dirname "$TMPDIR")" = "$FIXTURE/system tmp"
        test "$TEMP" = "$TMPDIR"
        test "$TMP" = "$TMPDIR"
        # Leave a fixture behind, including on failure. The next stage and
        # the next gate must never see it, even when the OS recycles PIDs.
        mkdir "$TMPDIR/stale-project"
        printf '%s\n' "$TMPDIR" >> "$FIXTURE/scratch"
        ;;
esac
case "$*" in
    --version) echo "cargo 1.99.1 (test)" ;;
    "nextest --version") echo "cargo-nextest 0.9.149" ;;
    "nextest list "*) cat "$FIXTURE/prepare.stdout.log" ;;
    "nextest run "*)
        echo attempt >> "$FIXTURE/attempts"
        while test "$1" != --config-file; do shift; done
        test "$BEAMCRAFT_CONFIG_DIR" = "$(dirname "$2")/test-config"
        test "$BEAMCRAFT_GATE_REQUIRE_GPU" = 1
        count=$(awk 'END { print NR }' "$FIXTURE/attempts")
        sed "s/<testsuites /<testsuites uuid='trial-$count' /" "$FIXTURE/junit.xml" > "$(dirname "$2")/junit.xml"
        test ! -f "$FIXTURE/fail" ;;
esac
"#,
    )
    .unwrap();
    fs::set_permissions(&cargo, fs::Permissions::from_mode(0o700)).unwrap();
    search
}

#[cfg(unix)]
#[test]
fn measure_writes_two_comparable_series_even_in_a_managed_terminal() {
    let repo = Repo::new();
    let search = simulated_cargo(&repo);
    let series = |name| {
        let output = repo.temp.join(name);
        let result = Command::new(env!("CARGO_BIN_EXE_beamcraft-test-gate"))
            .current_dir(&repo.root)
            .args(["measure", "--output"])
            .arg(&output)
            .env("TMPDIR", repo.temp.join("system tmp"))
            .env("BEAMCRAFT_DISPATCH_ACTIVE", "1")
            .env("CARGO_HOME", repo.temp.join("cargo-home"))
            .env("XDG_CACHE_HOME", repo.temp.join("cache"))
            .env("PATH", &search)
            .env("FIXTURE", &repo.temp)
            .env_remove("BEAMCRAFT_THEME")
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        output
    };
    let first = series("before");
    let second = series("after");
    beamcraft_test_gate::benchmark::compare(&repo.root, &first, &second).unwrap();
    let attempts = std::fs::read_to_string(repo.temp.join("attempts")).unwrap();
    assert_eq!(attempts.lines().count(), 12);
    let roots = std::fs::read_to_string(repo.temp.join("scratch")).unwrap();
    assert_eq!(
        roots
            .lines()
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        24
    );
    assert!(roots.lines().all(|dir| !std::path::Path::new(dir).exists()));
}

#[cfg(unix)]
#[test]
fn managed_checks_reuse_one_complete_report_across_worktrees_and_never_look_behind_a_failure() {
    use std::{fs, path::Path};
    let repo = Repo::new();
    let search = simulated_cargo(&repo);
    let other = repo.temp.join("second worktree");
    repo.git(&[
        "worktree",
        "add",
        "--detach",
        other.to_str().unwrap(),
        "HEAD",
    ]);
    let run = |dir: &Path, flags: &str, extra: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_beamcraft-test-gate"))
            .current_dir(dir)
            .args(["check", "--scope", "full", "--base", "HEAD"])
            .args(extra)
            .env("BEAMCRAFT_DISPATCH_ACTIVE", "1")
            .env("BEAMCRAFT_CONFIG_DIR", repo.temp.join("private"))
            .env("TMPDIR", repo.temp.join("system tmp"))
            .env("CARGO_HOME", repo.temp.join("cargo-home"))
            .env("XDG_CACHE_HOME", repo.temp.join("cache"))
            .env("CARGO_MANIFEST_DIR", dir)
            .env(
                "CARGO_PKG_VERSION",
                if dir == repo.root { "0.0.1" } else { "1.2.3" },
            )
            .env("RUSTFLAGS", flags)
            .env("PATH", &search)
            .env("FIXTURE", &repo.temp)
            .env_remove("AO_SESSION_ID")
            .env_remove("BEAMCRAFT_THEME")
            .output()
            .unwrap()
    };
    let first = run(&repo.root, "", &[]);
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let reused = run(&other, "", &[]);
    assert!(
        reused.status.success(),
        "{}",
        String::from_utf8_lossy(&reused.stderr)
    );
    assert_eq!(first.stdout, reused.stdout);
    assert!(String::from_utf8_lossy(&reused.stderr).contains("REUSED"));
    // Interleaving another agent's unrelated revision keeps our valid run.
    fs::write(repo.root.join("unrelated"), "next revision").unwrap();
    repo.commit("another revision");
    let another = run(&repo.root, "", &[]);
    assert!(another.status.success());
    assert_ne!(another.stdout, reused.stdout);
    assert_eq!(run(&other, "", &[]).stdout, reused.stdout);
    let fresh = run(&other, "", &["--report", "target/fresh/report.json"]);
    assert!(fresh.status.success());
    assert_ne!(fresh.stdout, reused.stdout);
    fs::write(repo.temp.join("fail"), "").unwrap();
    assert!(!run(&other, "-C opt-level=1", &[]).status.success());
    assert!(!run(&other, "", &[]).status.success());
    assert!(
        fs::read_dir(repo.temp.join("system tmp"))
            .unwrap()
            .next()
            .is_none()
    );
    assert_eq!(
        fs::read_to_string(repo.temp.join("attempts"))
            .unwrap()
            .lines()
            .count(),
        5
    );
}

#[test]
fn comparing_warm_series_requires_six_distinct_runs_and_the_same_product_cases() {
    let r = Repo::new();
    let _ = hosted_fixture(&r);
    let series = |label: &str, second: &str| {
        let dest = r.temp.join(label);
        for (index, trial) in ["warmup", "1", "2", "3", "4", "5"].iter().enumerate() {
            let item = dest.join(trial);
            std::fs::create_dir_all(&item).unwrap();
            std::fs::copy(r.temp.join("report.json"), item.join("report.json")).unwrap();
            for name in ["junit.xml", "prepare.stdout.log"] {
                let text = std::fs::read_to_string(r.temp.join(name))
                    .unwrap()
                    .replace(
                        "<testsuites ",
                        &format!("<testsuites uuid=\"{label}-{index}\" "),
                    )
                    .replace("two", second);
                std::fs::write(item.join(name), text).unwrap();
            }
            std::fs::write(item.join("active-ms"), (100 + index).to_string()).unwrap();
            std::fs::write(item.join("resources.json"), "{}").unwrap();
            std::fs::write(item.join("responsiveness.json"), "{}").unwrap();
        }
        let context = serde_json::json!({"runner":"a".repeat(40),"environment":"b".repeat(40),"logical_cpus":4});
        std::fs::write(dest.join("context.json"), context.to_string()).unwrap();
        dest
    };
    let before = series("before", "two");
    let after = series("after", "two");
    let compare = || beamcraft_test_gate::benchmark::compare(&r.root, &before, &after);
    compare().unwrap();
    let context = after.join("context.json");
    let original = std::fs::read_to_string(&context).unwrap();
    for changed in [
        original.replace(&"a".repeat(40), &"c".repeat(40)),
        original.replace(&"b".repeat(40), &"d".repeat(40)),
        original.replace('4', "6"),
    ] {
        std::fs::write(&context, changed).unwrap();
        assert!(compare().is_err());
    }
    std::fs::write(&context, original).unwrap();
    std::fs::copy(after.join("1/junit.xml"), after.join("4/junit.xml")).unwrap();
    assert!(compare().is_err());
    series("after", "different");
    assert!(compare().is_err());
    series("after", "two");
    std::fs::write(after.join("1/active-ms"), "1").unwrap();
    assert!(compare().is_err());
}

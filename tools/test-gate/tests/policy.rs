// SPDX-License-Identifier: MPL-2.0
//! Policy regressions: stale evidence, partial runs, scope and CI aggregation.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use beamcraft_test_gate::{
    github, local,
    report::{self, Os, Report, STEPS, Scope, Stage},
};

fn success() -> Report {
    Report {
        version: 1,
        commit: "1".repeat(40),
        tree: "2".repeat(40),
        base: "3".repeat(40),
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
            .map(|s| Stage {
                name: (*s).into(),
                exit_code: 0,
                elapsed_ms: 10,
                timed_out: false,
            })
            .collect(),
    }
}

#[test]
fn each_native_os_excludes_itself_and_selects_two_complete_lanes() {
    for os in [Os::Linux, Os::Macos, Os::Windows] {
        let mut r = success();
        r.os = os;
        let p = github::select(&r, "test/repo").unwrap();
        assert_eq!(p.oses.len(), 2);
        assert!(!p.oses.iter().any(|s| s == os.runner()));
        assert!(p.oses.contains(&p.primary));
        for other in os.others() {
            assert!(p.oses.iter().any(|s| s == other.runner()));
        }
    }
}

#[test]
fn ordinary_failure_and_doctest_failure_cannot_be_erased_by_later_success() {
    for name in ["tests", "doctests"] {
        let mut r = success();
        r.stages
            .iter_mut()
            .find(|s| s.name == name)
            .unwrap()
            .exit_code = 101;
        assert!(r.validate().is_err());
        assert_eq!(r.stages.last().unwrap().exit_code, 0);
    }
}

#[test]
fn empty_partial_timed_out_and_changed_source_reports_are_ineligible() {
    let mut r = success();
    r.expected_tests = 0;
    r.executed_tests = 0;
    assert!(r.validate().is_err());
    let mut r = success();
    r.executed_tests = 1;
    assert!(r.validate().is_err());
    let mut r = success();
    r.source_unchanged = false;
    assert!(r.validate().is_err());
    let mut r = success();
    r.stages.pop();
    assert!(r.validate().is_err());
    let mut r = success();
    r.stages[0].timed_out = true;
    assert!(r.validate().is_err());
    let mut r = success();
    r.stages[0].name = "tests".into();
    assert!(r.validate().is_err());
    let mut r = success();
    r.stages[3].elapsed_ms = 600_001;
    assert!(r.validate().is_err());
    let mut r = success();
    r.stages[4].elapsed_ms = 120_001;
    assert!(r.validate().is_err());
}

#[test]
fn a_new_head_base_or_tree_needs_new_local_evidence() {
    let r = success();
    r.validate_pr(&r.commit, &r.base, &r.tree).unwrap();
    assert!(r.validate_pr(&"4".repeat(40), &r.base, &r.tree).is_err());
    assert!(r.validate_pr(&r.commit, &"4".repeat(40), &r.tree).is_err());
    assert!(r.validate_pr(&r.commit, &r.base, &"4".repeat(40)).is_err());
}

#[test]
fn a_base_update_during_ci_cannot_receive_a_current_verdict() {
    let event = serde_json::json!({"head":{"sha":"head"},"base":{"sha":"base"}});
    github::current_pr_matches(&event, &event).unwrap();
    let mut changed = event.clone();
    changed["base"]["sha"] = "new-base".into();
    assert!(github::current_pr_matches(&event, &changed).is_err());
    let mut changed = event.clone();
    changed["head"]["sha"] = "new-head".into();
    assert!(github::current_pr_matches(&event, &changed).is_err());
}

#[test]
fn a_green_pr_snapshot_can_lag_behind_the_target_branch() {
    let old = "1".repeat(40);
    let new = "2".repeat(40);
    let pr = serde_json::json!({"head":{"sha":"head"},"base":{"ref":"release/v1","sha":old}});
    // Both the event and the refreshed PR can still name yesterday's base.
    github::current_pr_matches(&pr, &pr).unwrap();
    let mut target = serde_json::json!({"ref":"refs/heads/release/v1","object":{"sha":old}});
    github::check_base_ref(&pr, &target).unwrap();
    target["object"]["sha"] = new.clone().into();
    let error = github::check_base_ref(&pr, &target)
        .unwrap_err()
        .to_string();
    assert!(error.contains(&old) && error.contains(&new), "{error}");
    target["object"]["sha"] = old.into();
    target["ref"] = "refs/heads/another".into();
    assert!(github::check_base_ref(&pr, &target).is_err());
    assert!(github::check_base_ref(&pr, &serde_json::Value::Null).is_err());
}

#[test]
fn integration_receipt_matches_content_not_the_merge_method_commit_id() {
    let r = success();
    github::validate_merged(&r, &r.commit, &r.tree, &r.tree).unwrap();
    assert!(github::validate_merged(&r, &r.commit, &r.tree, &"9".repeat(40)).is_err());
    assert!(github::validate_merged(&r, &"9".repeat(40), &r.tree, &r.tree).is_err());
}

#[test]
fn selection_is_whole_package_and_runtime_cli_requires_explicit_independence() {
    assert_eq!(
        Scope::Cli.cargo_args(),
        &["-p", "beamcraft-cli", "-p", "beamcraft-usd-worker"]
    );
    assert_eq!(Scope::Full.cargo_args(), &["--workspace"]);
    assert_eq!(Scope::Ui.cargo_args(), &["-p", "beamcraft-ui"]);
    let cli = "apps/beamcraft-cli/tests/new.rs";
    let runtime = "apps/beamcraft-cli/src/new_command.rs";
    let reason = Some("Console-only command; no UI options or JSON changed");
    assert_eq!(report::selection([runtime], None).0, Scope::Full);
    assert_eq!(report::selection([runtime], Some(" ")).0, Scope::Full);
    let (automatic, why) = report::selection(
        [
            cli,
            "apps/beamcraft-cli/src/help/member.rs",
            "docs/design/new.md",
        ],
        None,
    );
    assert_eq!(automatic, Scope::Cli);
    assert_eq!(report::selection([runtime], Some(why)).0, Scope::Full);
    assert_eq!(report::selection([runtime, cli], reason).0, Scope::Cli);
    let ui = "apps/beamcraft-ui/src/app.rs";
    assert_eq!(
        report::selection([ui, "apps/beamcraft-ui/tests/new.rs", "README.md"], None).0,
        Scope::Ui
    );
    for shared in [
        "Cargo.lock",
        "Cargo.toml",
        "apps/beamcraft-cli/Cargo.toml",
        "crates/model/src/lib.rs",
        "apps/beamcraft-ui/src/main.rs",
        "apps/beamcraft-ui/src/command.rs",
        "apps/beamcraft-ui/src/new.rs",
        "apps/beamcraft-cli/src/main.rs",
        "apps/beamcraft-cli/src/view_screenshot.rs",
        "apps/beamcraft-cli/src/report.rs",
        "apps/beamcraft-cli/src/options.json",
        "tools/test-gate/src/main.rs",
        ".github/workflows/ci.yml",
        ".config/nextest.toml",
        "docs/contracts/protocol.md",
        "CLAUDE.md",
    ] {
        assert_eq!(
            report::selection([cli, shared], reason).0,
            Scope::Full,
            "{shared}"
        );
        assert_eq!(
            report::selection([ui, shared], reason).0,
            Scope::Full,
            "{shared}"
        );
    }
    assert_eq!(report::selection([cli, ui], reason).0, Scope::Full);
    assert_eq!(
        report::selection(["docs/development.md"], None).0,
        Scope::Full
    );
    assert_eq!(report::selection([], None).0, Scope::Full);
    let mut r = success();
    r.scope = Scope::Cli;
    r.ui_tested = false;
    assert!(r.validate().is_err());
    r.ui_independent_reason =
        Some("Only an independent console command changed; UI replies are unchanged.".into());
    r.validate().unwrap();
    assert!(!github::select(&r, "test/repo").unwrap().local_ui_tested);
}

/// The paths of one row of the zone map, read from the note itself, with the words between
/// the braces of a pattern written out.
fn zone_map_paths(zone: &str) -> Vec<String> {
    let note = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/plan/write-zones.md"),
    )
    .unwrap();
    let row = note
        .lines()
        .find(|line| line.starts_with(&format!("| {zone} |")))
        .unwrap_or_else(|| panic!("the zone map has no row for {zone}"));
    let cell = row.split('|').nth(2).unwrap();
    cell.split('`')
        .skip(1)
        .step_by(2)
        .flat_map(|pattern| {
            let Some((head, rest)) = pattern.split_once('{') else {
                return vec![pattern.to_owned()];
            };
            let (words, tail) = rest.split_once('}').unwrap();
            words
                .split(',')
                .map(|word| format!("{head}{word}{tail}"))
                .collect()
        })
        .collect()
}

#[test]
fn a_zone_is_derived_from_a_path_by_the_patterns_of_the_zone_map() {
    for (path, zone) in [
        // Each row names its paths.
        ("crates/geom/src/lib.rs", Some("core")),
        ("crates/kernel/Cargo.toml", Some("core")),
        ("crates/host/src/lib.rs", Some("platform")),
        ("crates/layer-engine/src/lib.rs", Some("store format")),
        ("crates/steel/src/model/command.rs", Some("steel")),
        ("crates/steel/src/layer/README.md", Some("steel")),
        ("crates/commands/src/drawing.rs", Some("commands")),
        ("crates/commands/src/drawing/sheet.rs", Some("commands")),
        ("apps/beamcraft-cli/src/help/drawing.rs", Some("cli")),
        ("apps/beamcraft-cli/tests/pick/drawing/mod.rs", Some("cli")),
        ("apps/beamcraft-ui/src/app.rs", Some("ui")),
        ("apps/beamcraft-ui/src/app/dock.rs", Some("ui")),
        ("apps/beamcraft-ui/src/viewport.wgsl", Some("ui")),
        ("apps/beamcraft-ui/tests/ui.rs", Some("ui")),
        ("environments/usa/environment.usda", Some("environments")),
        (
            "environments/middle-east/environment.usda",
            Some("environments"),
        ),
        ("tools/test-gate/src/report.rs", Some("gate and CI")),
        ("tools/fork-sync.sh", Some("gate and CI")),
        (".github/workflows/ci.yml", Some("gate and CI")),
        (
            "docs/contracts/f04-model-and-commands-v0.1.md",
            Some("contracts and notes"),
        ),
        (
            "docs/design/a13-fabrications.md",
            Some("contracts and notes"),
        ),
        ("crates/commands/src/registry.rs", Some("registries")),
        ("apps/beamcraft-cli/COMMANDS.md", Some("registries")),
        ("ATTRIBUTION.md", Some("registries")),
        ("Cargo.lock", Some("registries")),
        // Where two rows name one path, the narrower row wins.
        ("crates/commands/src/worker.rs", Some("worker protocol")),
        (
            "crates/commands/src/worker/drawing.rs",
            Some("worker protocol"),
        ),
        ("apps/beamcraft-cli/src/report.rs", Some("worker protocol")),
        (
            "apps/beamcraft-cli/src/view_screenshot.rs",
            Some("worker protocol"),
        ),
        ("apps/beamcraft-ui/src/command.rs", Some("worker protocol")),
        ("apps/beamcraft-cli/tests/registry.rs", Some("registries")),
        // A star that does not end its pattern stays inside one segment.
        ("tools/fixtures/run.sh", None),
        ("tools/pr-overlap.md", None),
        ("apps/beamcraft-ui/tests/support/mod.rs", None),
        ("docs/design/notes/a13.md", None),
        ("environments/README.md", None),
        // No row names these.
        ("Cargo.toml", None),
        ("crates/steel/Cargo.toml", None),
        ("crates/steel/tests/rebase.rs", None),
        ("skills/beamcraft-model/SKILL.md", None),
        ("apps/beamcraft-cli/Cargo.toml", None),
        ("apps/beamcraft-cli/build.rs", None),
        ("apps/beamcraft-ui/build.rs", None),
        ("apps/beamcraft-ui/Cargo.toml", None),
        ("tools/test-gate.md", None),
        ("docs/plan/write-zones.md", None),
        ("apps/beamcraft-cli/src", None),
        ("", None),
        // What a path alone cannot decide keeps the wider row ....
        ("apps/beamcraft-cli/tests/europe_materials.rs", Some("cli")),
        (
            "docs/design/usa-rcsc-fasteners.md",
            Some("contracts and notes"),
        ),
        ("crates/commands/src/lib.rs", Some("commands")),
        // ... and has no zone when no row names it by path.
        ("crates/steel/src/lib.rs", None),
        ("crates/steel/tests/steel.rs", None),
    ] {
        assert_eq!(report::zone(path), zone, "{path}");
    }
}

#[test]
fn the_gate_takes_the_worker_protocol_from_the_map_and_a_zone_is_not_a_scope() {
    let reason = Some("Console-only command; no UI options or JSON changed");
    let literal: Vec<String> = zone_map_paths("worker protocol")
        .into_iter()
        .filter(|path| !path.contains(['<', '*']))
        .collect();
    assert_eq!(
        literal.len(),
        8,
        "seven CLI files and the command bridge of the window"
    );
    for path in &literal {
        assert_eq!(report::zone(path), Some("worker protocol"), "{path}");
        if path.starts_with("apps/beamcraft-cli/") {
            assert_eq!(
                report::selection([path.as_str(), "apps/beamcraft-cli/tests/new.rs"], reason),
                (Scope::Full, "CLI entry point or shared protocol"),
                "{path}"
            );
        } else {
            assert_eq!(
                report::selection([path.as_str(), "apps/beamcraft-ui/src/app.rs"], reason),
                (Scope::Full, "UI entry point, protocol or unknown input"),
                "{path}"
            );
        }
    }
    for path in [
        "crates/commands/src/worker.rs",
        "crates/commands/src/worker/drawing.rs",
    ] {
        assert_eq!(report::zone(path), Some("worker protocol"), "{path}");
    }
    // Ten entries of the `ui` row of the map, each `full` for the gate.
    for file in [
        "capture.rs",
        "dialog/folder.rs",
        "exit.rs",
        "lib.rs",
        "main.rs",
        "metrics.rs",
        "perf.rs",
        "screenshot.rs",
        "selftest.rs",
        "source.rs",
    ] {
        let path = format!("apps/beamcraft-ui/src/{file}");
        assert_eq!(report::zone(&path), Some("ui"), "{path}");
        assert_eq!(
            report::selection([path.as_str()], reason),
            (Scope::Full, "UI entry point, protocol or unknown input"),
            "{path}"
        );
    }
}

#[test]
fn ui_scope_requires_companions_but_does_not_claim_cli_test_coverage() {
    let mut r = success();
    r.scope = Scope::Ui;
    r.scope_reason = Some("Only UI presentation or tests changed".into());
    r.cli_tested = false;
    assert!(r.validate().is_err());
    let mut stage = r.stages[0].clone();
    stage.name = "ui-binaries".into();
    r.stages.push(stage);
    let plan = github::select(&r, "test/repo").unwrap();
    assert!(plan.local_ui_tested && !plan.local_cli_tested);
    assert_eq!(plan.scope, Scope::Ui);
    r.cli_tested = true;
    assert!(r.validate().is_err());
    r.cli_tested = false;
    r.stages.last_mut().unwrap().exit_code = 1;
    assert!(r.validate().is_err());
    let mut legacy = serde_json::to_value(success()).unwrap();
    legacy.as_object_mut().unwrap().remove("cli_tested");
    serde_json::from_value::<Report>(legacy)
        .unwrap()
        .validate()
        .unwrap();
}

#[test]
fn publish_preserves_human_text_escapes_delimiters_and_replaces_one_block() {
    let mut r = success();
    r.scope = Scope::Cli;
    r.ui_tested = false;
    r.ui_independent_reason = Some("text --> <script> is data".into());
    let body = report::with_report("Human description", &r).unwrap();
    assert_eq!(
        report::from_body(&body).unwrap().ui_independent_reason,
        r.ui_independent_reason
    );
    let updated = report::with_report(&format!("{body}\nHuman footer"), &r).unwrap();
    assert!(updated.starts_with("Human description"));
    assert!(updated.ends_with("Human footer"));
    assert_eq!(updated.matches(report::BEGIN).count(), 1);
    assert!(report::from_body("").is_err());
    assert!(report::from_body(&format!("{body}{body}")).is_err());
    assert!(report::from_body(report::BEGIN).is_err());
    github::confirm_stored(&body, &r).unwrap();
    github::confirm_stored("Human text only, no machine block", &r)
        .expect_err("a silent no-op publication must fail loudly");
    let mut different = success();
    different.executed_tests += 1;
    github::confirm_stored(&body, &different)
        .expect_err("a stored block differing from this report must fail loudly");
}

#[test]
fn sync_report_must_bind_full_scope_tree_and_both_actual_parents() {
    let mut r = success();
    r.merge_parent = Some("4".repeat(40));
    let parents = vec![r.commit.clone(), r.merge_parent.clone().unwrap()];
    github::validate_sync(&r, &r.tree, &parents).unwrap();
    assert!(github::validate_sync(&r, &"5".repeat(40), &parents).is_err());
    assert!(github::validate_sync(&r, &r.tree, &["6".repeat(40), parents[1].clone()]).is_err());
    r.scope = Scope::Cli;
    r.ui_tested = false;
    r.ui_independent_reason = Some("not sufficient for sync".into());
    assert!(github::validate_sync(&r, &r.tree, &parents).is_err());
}

#[test]
fn required_ci_jobs_cannot_be_skipped_or_failed_while_platform_tests_run_beside_the_pipeline() {
    let oses = vec!["ubuntu-latest".into(), "windows-latest".into()];
    let verdict = |needs: &serde_json::Value, lanes: &[String], event: &str| {
        github::verdict(needs, lanes, event, github::FORK, Os::Linux)
    };
    let mut needs = serde_json::json!({});
    for name in ["plan", "quality", "wasm", "deny"] {
        needs[name] = serde_json::json!({"result":"success"});
    }
    needs["build-timings"] = serde_json::json!({"result":"skipped"});
    // Platform test lanes are absent from the CI wall: the verdict accepts their
    // hand-off to ci-platform.yml and must not require them here.
    verdict(&needs, &oses, "pull_request").unwrap();
    assert!(
        verdict(
            &needs,
            &["macos-15".into(), "windows-latest".into()],
            "pull_request"
        )
        .is_err()
    );
    assert!(verdict(&needs, &["ubuntu-latest".into()], "pull_request").is_err());
    assert!(
        verdict(
            &needs,
            &["ubuntu-latest".into(), "ubuntu-latest".into()],
            "pull_request"
        )
        .is_err()
    );
    for bad in ["failure", "cancelled", "skipped"] {
        let mut changed = needs.clone();
        changed["quality"]["result"] = bad.into();
        assert!(verdict(&changed, &oses, "pull_request").is_err());
    }
    needs["plan"]["result"] = "failure".into();
    assert!(verdict(&needs, &oses, "pull_request").is_err());
    // A push keeps the cold release gate required.
    let mut push = needs.clone();
    push["plan"]["result"] = "success".into();
    push["build-timings"] = serde_json::json!({"result":"success"});
    verdict(&push, &oses, "push").unwrap();
    push["build-timings"] = serde_json::json!({"result":"skipped"});
    assert!(verdict(&push, &oses, "push").is_err());
}

#[test]
fn inventory_and_junit_are_structured_not_green_log_grep() {
    let inventory = serde_json::json!({"rust-suites":{"cli":{"testcases":{
        "one":{"ignored":false,"filter-match":{"status":"matches"}},
        "ignored":{"ignored":true,"filter-match":{"status":"matches"}},
        "other_shard":{"ignored":false,"filter-match":{"status":"mismatch"}}
    }}}});
    assert_eq!(local::inventory(&inventory.to_string()).unwrap(), 1);
    assert!(local::inventory(r#"{"rust-suites":{}}"#).is_err());
    let xml = r#"<testsuites tests="1" skipped="0" errors="0" failures="0" time="0.125"><testsuite><testcase name="one"/></testsuite></testsuites>"#;
    let result = local::junit(xml).unwrap();
    assert!(result.passed);
    assert_eq!(result.executed, 1);
    assert_eq!(result.elapsed_ms, 125);
    assert!(local::junit(&xml.replace("</testsuites>", "")).is_err());
    assert!(local::junit(&xml.replace("tests=\"1\"", "tests=\"2\"")).is_err());
    assert!(
        !local::junit(&xml.replace("failures=\"0\"", "failures=\"1\""))
            .unwrap()
            .passed
    );
}

#[test]
fn the_job_ceiling_is_opt_in_validated_and_applied_to_every_child() {
    use std::ffi::OsStr;
    use std::path::Path;
    use std::process::Command;
    assert_eq!(local::max_jobs(None).unwrap(), None);
    assert_eq!(local::max_jobs(Some(OsStr::new(""))).unwrap(), None);
    assert_eq!(local::max_jobs(Some(OsStr::new("6"))).unwrap(), Some(6));
    for bad in ["0", "-1", "4x", " 4", "99999999999"] {
        assert!(local::max_jobs(Some(OsStr::new(bad))).is_err(), "{bad:?}");
    }

    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let config = root.join("unused.toml");
    let args = |command: &Command| -> Vec<String> {
        command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    };
    let build_jobs = |command: &Command| {
        command
            .get_envs()
            .find(|(key, _)| *key == "CARGO_BUILD_JOBS")
            .and_then(|(_, value)| value.map(|value| value.to_string_lossy().into_owned()))
    };
    let plain = local::cargo(root, None);
    assert_eq!(build_jobs(&plain), None);
    assert_eq!(build_jobs(&local::cargo(root, Some(6))), Some("6".into()));
    let run = args(&local::nextest(root, "run", "gate-full", &config, Some(6)));
    assert_eq!(run[run.len() - 2..], ["-j", "6"]);
    for uncapped in [
        local::nextest(root, "run", "gate-full", &config, None),
        local::nextest(root, "list", "gate-full", &config, Some(6)),
    ] {
        assert!(!args(&uncapped).iter().any(|arg| arg == "-j"));
    }
    // Every child starts below interactive work: clamped to utility QoS on macOS, niced on
    // other Unix systems, a below-normal priority class on Windows.
    let (launcher, policy): (&str, &[&str]) = match std::env::consts::OS {
        "macos" => ("taskpolicy", &["-c", "utility"]),
        "linux" => ("nice", &["-n", "10"]),
        _ => ("cargo", &[]),
    };
    assert_eq!(plain.get_program(), launcher);
    assert_eq!(args(&plain)[..policy.len()], policy[..]);

    // The ceiling is receipt provenance: an unset one leaves the wire format unchanged.
    let mut report = success();
    let json = serde_json::to_value(&report).unwrap();
    assert!(json.get("max_jobs").is_none());
    assert_eq!(
        serde_json::from_value::<Report>(json).unwrap().max_jobs,
        None
    );
    report.max_jobs = Some(6);
    let json = serde_json::to_value(&report).unwrap();
    assert_eq!(json["max_jobs"], 6);
    assert_eq!(
        serde_json::from_value::<Report>(json).unwrap().max_jobs,
        Some(6)
    );
    report.max_jobs = Some(0);
    assert!(report.validate().is_err());
}

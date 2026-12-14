// SPDX-License-Identifier: MPL-2.0
//! Drive the real CLI against local GitHub metadata and six recorded-style partitions.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use serde_json::{Value, json};
use std::{env, fs, os::unix::fs::PermissionsExt, path::PathBuf, process::Command};

const HEAD: &str = "1111111111111111111111111111111111111111";

struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl Fixture {
    fn new() -> Self {
        let f = Self(env::temp_dir().join(format!("beamcraft-mac-cli-{}", std::process::id())));
        fs::create_dir(&f.0).unwrap();
        for (name, script) in [
            ("git", "printf '%s\\trefs/heads/master\\n' \"$MASTER\""),
            (
                "gh",
                r#"
case "$*" in
    "api repos/axisrow/BeamCraft/actions/workflows/ci-platform.yml/runs?branch=master&head_sha=$MASTER&per_page=1") cat runs ;;
    "api repos/axisrow/BeamCraft/actions/runs/43/attempts/2/jobs?per_page=100") cat jobs ;;
    "api repos/axisrow/BeamCraft/actions/runs/43/artifacts?per_page=100") cat artifacts ;;
    "run download 43 --repo axisrow/BeamCraft --pattern test-evidence-macos-* --dir "*)
        cp -R reports "$9" ;;
    *) exit 2 ;;
esac"#,
            ),
        ] {
            let path = f.0.join(name);
            fs::write(&path, format!("#!/bin/sh\nset -eu\n{script}\n")).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        f.write("runs", json!({"workflow_runs":[{
            "head_branch":"master","head_sha":HEAD,"id":43,"run_attempt":2,
            "path":".github/workflows/ci-platform.yml","status":"completed","conclusion":"failure"
        }]}));
        let artifacts: Vec<_> = (1..=6)
            .map(|n| {
                json!({"name":format!("test-evidence-macos-{n}"),
            "expired":false, "workflow_run":{"id":43,"head_sha":HEAD}})
            })
            .collect();
        f.write("artifacts", json!({"artifacts":artifacts}));
        f
    }

    fn write(&self, file: &str, data: Value) {
        fs::write(self.0.join(file), data.to_string()).unwrap();
    }

    fn jobs(&self, failed: &[u32]) {
        let mut steps: Vec<_> = [
            "Prepare all workspace tests and supervise doctests",
            "Clippy on macOS",
            "Verify original fixtures on macOS",
            "Check module boundaries on macOS",
        ]
        .iter()
        .map(|name| json!({"name":name,"conclusion":"success"}))
        .collect();
        for n in 1..=6 {
            let broken = failed.contains(&n);
            let conclusion = if broken { "failure" } else { "success" };
            steps.push(json!({"name":format!("Test macOS shard {n}/6"), "conclusion":conclusion}));
            let root = format!("reports/test-evidence-macos-{n}");
            fs::create_dir_all(self.0.join(&root)).unwrap();
            let put =
                |name: &str, text: String| fs::write(self.0.join(&root).join(name), text).unwrap();
            put("source.txt", format!("{HEAD} 43 2 {n}\n"));
            let count = u32::from(broken);
            let binary = format!("pkg::suite{n}");
            let element = if !broken {
                ""
            } else if n == 2 {
                "<failure/>"
            } else {
                "<error>timeout</error>"
            };
            let failures = u32::from(broken && n == 2);
            let errors = count - failures;
            put(
                "junit.xml",
                format!(
                    r#"<testsuites tests="1" failures="{failures}" errors="{errors}" skipped="0" time="1.0"><testsuite name="{binary}"><testcase classname="{binary}" name="same_name">{element}</testcase></testsuite></testsuites>"#
                ),
            );
            self.write(
                &format!("{root}/prepare.stdout.log"),
                json!({"rust-suites":{binary:{"testcases":{
                    "same_name":{"ignored":false,"filter-match":{"status":"matches"}}
                }}}}),
            );
            self.write(
                &format!("{root}/partition-report.json"),
                json!({"expected_tests":1,"executed_tests":1,
                "stages":[{"name":"prepare","exit_code":0,"elapsed_ms":1,"timed_out":false},
                {"name":"tests","exit_code":count,"elapsed_ms":1000,"timed_out":false}]}),
            );
        }
        let status = if failed.is_empty() {
            "success"
        } else {
            "failure"
        };
        self.write("jobs", json!({"jobs":[
            {"name":"other platform","conclusion":"failure"},
            {"name":"build test archive and run six shards (macos-15)","run_id":43,"run_attempt":2,
            "head_sha":HEAD,"conclusion":status,"steps":steps}
        ]}));
    }

    fn preview(&self) -> String {
        let result = Command::new(env!("CARGO_BIN_EXE_beamcraft-test-gate"))
            .args(["mac-recheck", "--dry-run"])
            .current_dir(&self.0)
            .env("HOME", &self.0)
            .env("MASTER", HEAD)
            .env("PATH", format!("{}:/bin:/usr/bin", self.0.display()))
            .output()
            .unwrap();
        let log = String::from_utf8(result.stderr).unwrap();
        assert!(result.status.success(), "{log}");
        assert!(!self.0.join("Library").exists());
        log
    }
}

#[test]
fn latest_master_only_and_no_partial_rerun_from_missing_or_mixed_evidence() {
    let f = Fixture::new();
    f.jobs(&[]);
    assert!(f.preview().contains("mac-recheck: Green"));
    let runs = fs::read_to_string(f.0.join("runs")).unwrap();
    fs::write(f.0.join("runs"), runs.replace(HEAD, "old-head")).unwrap();
    assert!(f.preview().contains("mac-recheck: Full"));
    fs::write(f.0.join("runs"), runs.replace("completed", "in_progress")).unwrap();
    assert!(f.preview().contains("mac-recheck: Pending"));
    fs::write(f.0.join("runs"), runs).unwrap();
    let mut jobs: Value =
        serde_json::from_str(&fs::read_to_string(f.0.join("jobs")).unwrap()).unwrap();
    jobs["jobs"][1]["steps"][1]["conclusion"] = "failure".into();
    jobs["jobs"][1]["conclusion"] = "failure".into();
    f.write("jobs", jobs);
    assert!(f.preview().contains("mac-recheck: Full"));
    f.jobs(&[2, 5]);
    let log = f.preview();
    assert!(log.contains("Failed"), "{log}");
    for n in 1..=6 {
        assert_eq!(log.contains(&format!("pkg::suite{n}")), n == 2 || n == 5);
    }
    let dir = f.0.join("reports/test-evidence-macos-5");
    for source in [
        format!("{HEAD} 43 1 5"),
        format!("{HEAD} 42 2 5"),
        "stale 43 2 5".into(),
    ] {
        fs::write(dir.join("source.txt"), source).unwrap();
        assert!(f.preview().contains("mac-recheck: Full"));
    }
    f.jobs(&[2, 5]);
    fs::write(dir.join("junit.xml"), "<testsuites>").unwrap();
    assert!(f.preview().contains("mac-recheck: Full"));
    f.jobs(&[2, 5]);
    fs::write(dir.join("prepare.stdout.log"), r#"{"rust-suites":{}}"#).unwrap();
    assert!(f.preview().contains("mac-recheck: Full"));
    f.jobs(&[2, 5]);
    fs::remove_dir_all(dir).unwrap();
    assert!(f.preview().contains("mac-recheck: Full"));
    f.jobs(&[]);
    f.write("artifacts", json!({"artifacts":[]}));
    assert!(f.preview().contains("mac-recheck: Full"));
    f.write("jobs", json!({"jobs":[]}));
    assert!(f.preview().contains("no combined macOS job"));
    f.write("runs", json!({"workflow_runs":[]}));
    assert!(f.preview().contains("mac-recheck: Full"));
}

#[cfg(target_os = "macos")]
#[test]
fn mac_status_works_without_installation_or_a_working_tree() {
    let root = env::temp_dir().join(format!("beamcraft-agent-status-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_beamcraft-test-gate"))
        .args(["mac-recheck", "status"])
        .current_dir(&root)
        .env("HOME", &root)
        .output()
        .unwrap();
    assert!(result.status.success());
    assert!(
        String::from_utf8(result.stdout)
            .unwrap()
            .contains("Loaded:")
    );
    assert!(!root.join("Library").exists());
    fs::remove_dir(root).unwrap();
}

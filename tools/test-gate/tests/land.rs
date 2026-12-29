// SPDX-License-Identifier: MPL-2.0
//! Drive the real `land` command against a local bare remote and a recorded `gh` fake:
//! the push moves the remote branch, the receipt reaches the description, and every
//! refusal happens before anything touches the remote.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use beamcraft_test_gate::report::{Os, Report, STEPS, Scope, Stage};
use serde_json::{Value, json};
use std::{
    env, fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
};

/// Answers every call `land` and `publish` make, records them, and keeps the served pull
/// request objects in files the PATCH arm rebuilds from the payload it received.
const FAKE_GH: &str = r#"#!/bin/sh
set -eu
f="$BEAMCRAFT_LAND_FIXTURE"
printf '%s\n' "$*" >> "$f/calls"
case "$*" in
    "api repos/ow/nm/pulls?head=ow:land-me&state=open") cat "$f/prlist"; exit 0 ;;
    "api repos/ow/nm/git/ref/heads/master") cat "$f/git-ref"; exit 0 ;;
    "api --method PATCH repos/ow/nm/pulls/"*)
        n=${4##*/}
        cat > "$f/patched-body"
        body=$(sed 's/^{"body"://; s/}$//' "$f/patched-body")
        printf '{"number":%s,"head":{"sha":"%s","ref":"land-me"},"base":{"sha":"%s","ref":"master"},"body":%s}' \
            "$n" "$(git -C "$f/work" rev-parse HEAD)" "$(cat "$f/base")" "$body" > "$f/pr$n"
        exit 0 ;;
    "api repos/ow/nm/pulls/"*) cat "$f/pr${2##*/}"; exit 0 ;;
    "pr create --repo ow/nm --head land-me --draft --fill")
        printf '%s\n' "$*" > "$f/pr-create"
        sha=$(git -C "$f/work" rev-parse HEAD)
        b=$(cat "$f/base")
        printf '[{"number":8,"head":{"sha":"%s","ref":"land-me"},"base":{"sha":"%s","ref":"master"}}]' "$sha" "$b" > "$f/prlist"
        printf '{"number":8,"head":{"sha":"%s","ref":"land-me"},"base":{"sha":"%s","ref":"master"},"body":"draft"}' "$sha" "$b" > "$f/pr8"
        echo "https://github.com/ow/nm/pull/8"
        exit 0 ;;
esac
echo "unexpected gh call: $*" >&2
exit 2
"#;

struct Fixture {
    root: PathBuf,
    head: String,
    tree: String,
    base: String,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// Runs git isolated from the machine's configuration; the fixture's own global config
/// gives the commit an identity and names the initial branch.
fn git(fixture: &Path, cwd: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_CONFIG_GLOBAL", fixture.join("gitconfig"))
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

impl Fixture {
    fn new(name: &str, prlist: Value) -> Self {
        let root = env::temp_dir().join(format!("beamcraft-land-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("work")).unwrap();
        fs::create_dir_all(root.join("bin")).unwrap();
        fs::write(
            root.join("gitconfig"),
            "[init]\n\tdefaultBranch = master\n[user]\n\temail = gate@example.com\n\tname = Gate Fixture\n",
        )
        .unwrap();
        let work = root.join("work");
        git(&root, &work, &["init"]);
        fs::write(work.join("src.txt"), "content\n").unwrap();
        git(&root, &work, &["add", "src.txt"]);
        git(
            &root,
            &work,
            &["commit", "-m", "base subject", "-m", "base body"],
        );
        let base = git(&root, &work, &["rev-parse", "master"]);
        git(&root, &work, &["checkout", "-b", "land-me"]);
        fs::write(work.join("change.txt"), "change\n").unwrap();
        git(&root, &work, &["add", "change.txt"]);
        git(
            &root,
            &work,
            &["commit", "-m", "subject line", "-m", "body of the commit"],
        );
        git(&root, &root, &["init", "--bare", "remote.git"]);
        git(
            &root,
            &work,
            &[
                "remote",
                "add",
                "origin",
                root.join("remote.git").to_str().unwrap(),
            ],
        );
        let head = git(&root, &work, &["rev-parse", "HEAD"]);
        let tree = git(&root, &work, &["rev-parse", "HEAD^{tree}"]);
        let gh = root.join("bin").join("gh");
        fs::write(&gh, FAKE_GH).unwrap();
        fs::set_permissions(&gh, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(root.join("base"), &base).unwrap();
        fs::write(
            root.join("git-ref"),
            json!({"ref": "refs/heads/master", "object": {"sha": base, "type": "commit"}})
                .to_string(),
        )
        .unwrap();
        fs::write(root.join("prlist"), prlist.to_string()).unwrap();
        fs::write(
            root.join("pr7"),
            json!({"number": 7, "head": {"sha": head, "ref": "land-me"},
                   "base": {"sha": base, "ref": "master"},
                   "body": "human description\nsecond line\n"})
            .to_string(),
        )
        .unwrap();
        fs::write(root.join("calls"), "").unwrap();
        Self {
            root,
            head,
            tree,
            base,
        }
    }

    /// Writes a valid passing report bound to the fixture's commit and tree.
    fn report(&self, tree: &str, base: &str) -> PathBuf {
        let report = Report {
            version: 1,
            commit: self.head.clone(),
            tree: tree.to_owned(),
            base: base.to_owned(),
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
        };
        let path = self.root.join("report.json");
        fs::write(&path, serde_json::to_string(&report).unwrap()).unwrap();
        path
    }

    fn land(&self, extra: &[&str]) -> (bool, String, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_beamcraft-test-gate"))
            .args(["land"])
            .args(extra)
            .current_dir(self.root.join("work"))
            .env("BEAMCRAFT_LAND_FIXTURE", &self.root)
            .env(
                "PATH",
                format!("{}:/bin:/usr/bin", self.root.join("bin").display()),
            )
            .env("GIT_CONFIG_GLOBAL", self.root.join("gitconfig"))
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .output()
            .unwrap();
        (
            out.status.success(),
            String::from_utf8(out.stdout).unwrap(),
            String::from_utf8(out.stderr).unwrap(),
        )
    }

    /// The branch ref the bare remote holds after a push, if any.
    fn remote_ref(&self) -> Option<String> {
        let out = Command::new("git")
            .args(["rev-parse", "--verify", "refs/heads/land-me"])
            .current_dir(self.root.join("remote.git"))
            .env("GIT_CONFIG_GLOBAL", self.root.join("gitconfig"))
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .output()
            .unwrap();
        out.status
            .success()
            .then(|| String::from_utf8(out.stdout).unwrap().trim().to_owned())
    }

    fn file(&self, name: &str) -> String {
        fs::read_to_string(self.root.join(name)).unwrap()
    }

    fn file_exists(&self, name: &str) -> bool {
        self.root.join(name).exists()
    }

    fn detached(&self) {
        git(
            &self.root,
            &self.root.join("work"),
            &["checkout", "--detach"],
        );
    }
}

fn pr7_list() -> Value {
    json!([{"number": 7}])
}

#[test]
fn land_pushes_and_publishes_into_the_pinned_pr() {
    let f = Fixture::new("pinned", pr7_list());
    let report = f.report(&f.tree, &f.base);
    let (ok, out, err) = f.land(&[
        "--report",
        report.to_str().unwrap(),
        "--pr",
        "7",
        "--repo",
        "ow/nm",
    ]);
    assert!(ok, "{err}");
    assert!(out.contains("land: PR #7"), "{out}");
    assert_eq!(f.remote_ref().as_deref(), Some(f.head.as_str()));
    let patched = f.file("patched-body");
    assert!(patched.starts_with("{\"body\":"), "{patched}");
    assert!(patched.contains("beamcraft-test-gate:v1"));
    assert!(
        f.file("calls")
            .contains("api --method PATCH repos/ow/nm/pulls/7")
    );
    assert!(!f.file_exists("pr-create"));
}

#[test]
fn land_creates_a_draft_pr_when_the_branch_has_none() {
    let f = Fixture::new("create", json!([]));
    let report = f.report(&f.tree, &f.base);
    let (ok, out, err) = f.land(&["--report", report.to_str().unwrap(), "--repo", "ow/nm"]);
    assert!(ok, "{err}");
    assert!(out.contains("land: PR #8"), "{out}");
    assert_eq!(f.remote_ref().as_deref(), Some(f.head.as_str()));
    assert!(f.file("pr-create").contains("--draft"));
    assert!(f.file("calls").contains("pulls?head=ow:land-me&state=open"));
    assert!(f.file("patched-body").contains("beamcraft-test-gate:v1"));
}

#[test]
fn land_refuses_a_stale_tree_before_touching_the_remote() {
    let f = Fixture::new("stale-tree", pr7_list());
    let report = f.report(&"9".repeat(40), &f.base);
    let (ok, _, err) = f.land(&[
        "--report",
        report.to_str().unwrap(),
        "--pr",
        "7",
        "--repo",
        "ow/nm",
    ]);
    assert!(!ok);
    assert!(err.contains("another tree"), "{err}");
    assert_eq!(f.remote_ref(), None);
    assert!(!f.file_exists("patched-body"));
    assert!(f.file("calls").is_empty());
}

#[test]
fn land_refuses_a_foreign_base_before_touching_the_remote() {
    let f = Fixture::new("foreign-base", pr7_list());
    let report = f.report(&f.tree, &"4".repeat(40));
    let (ok, _, err) = f.land(&[
        "--report",
        report.to_str().unwrap(),
        "--pr",
        "7",
        "--repo",
        "ow/nm",
    ]);
    assert!(!ok);
    assert!(err.contains("not an ancestor of HEAD"), "{err}");
    assert_eq!(f.remote_ref(), None);
    assert!(f.file("calls").is_empty());
}

#[test]
fn land_refuses_a_detached_head_before_anything_else() {
    let f = Fixture::new("detached", pr7_list());
    f.detached();
    let report = f.report(&f.tree, &f.base);
    let (ok, _, err) = f.land(&[
        "--report",
        report.to_str().unwrap(),
        "--pr",
        "7",
        "--repo",
        "ow/nm",
    ]);
    assert!(!ok);
    assert!(err.contains("detached HEAD"), "{err}");
    assert_eq!(f.remote_ref(), None);
    assert!(f.file("calls").is_empty());
}

#[test]
fn land_refuses_when_several_prs_name_the_branch() {
    let f = Fixture::new("ambiguous", json!([{"number": 7}, {"number": 9}]));
    let report = f.report(&f.tree, &f.base);
    let (ok, _, err) = f.land(&["--report", report.to_str().unwrap(), "--repo", "ow/nm"]);
    assert!(!ok);
    assert!(err.contains("--pr"), "{err}");
    // The push is the step before the lookup, so the branch is on the remote and a rerun
    // with --pr lands the same report without another gate.
    assert_eq!(f.remote_ref().as_deref(), Some(f.head.as_str()));
    assert!(!f.file_exists("patched-body"));
}

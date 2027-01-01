// SPDX-License-Identifier: MPL-2.0
//! Opt-in local gate target ownership. Never adopts an existing Cargo target.

use crate::{Result, capture, fail, git, process, read, report::Report};
use serde_json::{Value, json};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const PURPOSE: &str = "BEAMCRAFT_GATE_BUILD_PURPOSE";
const LIMIT: Duration = Duration::from_secs(120);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Purpose {
    Disposable,
    Retain,
}

impl Purpose {
    fn name(self) -> &'static str {
        match self {
            Self::Disposable => "test/disposable",
            Self::Retain => "qa/retain",
        }
    }
}

pub(crate) struct RunTarget {
    root: PathBuf,
    target: PathBuf,
    marker: PathBuf,
    output: PathBuf,
    ownership: String,
    commit: String,
    tree: String,
    base: String,
    purpose: Purpose,
}

// A receipt is new and immutable. An interrupted clean leaves cleanup-started.json
// without cleanup-result.json. A later gate never adopts that target.
fn receipt(path: &Path, text: &str) -> Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    Ok(())
}

fn sync_file(path: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || meta.file_type().is_symlink() {
        return fail("gate evidence is not a regular file");
    }
    OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)?
        .sync_all()?;
    Ok(())
}

fn real_dir(path: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_dir() || meta.file_type().is_symlink() || path.canonicalize()? != path {
        return fail("build lifecycle refuses a noncanonical or linked directory");
    }
    Ok(())
}

fn ensure_dir(path: &Path) -> Result<()> {
    match fs::create_dir(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    real_dir(path)
}

fn private_dir(path: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(false).create(path)?;
    real_dir(path)
}

impl RunTarget {
    pub(crate) fn begin(
        root: &Path,
        output: &Path,
        commit: &str,
        tree: &str,
        base: &str,
    ) -> Result<Option<Self>> {
        let purpose = match std::env::var(PURPOSE).as_deref() {
            Ok("test/disposable") => Purpose::Disposable,
            Ok("qa/retain") => Purpose::Retain,
            // Existing callers, release builds and unknown purposes keep their target.
            _ => return Ok(None),
        };
        if std::env::var_os("CARGO_TARGET_DIR").is_some()
            || std::env::var_os("CARGO_BUILD_BUILD_DIR").is_some()
        {
            return fail(
                "marked local gates require unset CARGO_TARGET_DIR and CARGO_BUILD_BUILD_DIR; configured targets are not run-owned",
            );
        }
        let root = root.canonicalize()?;
        let output = output.canonicalize()?;
        let directory = root.join("target");
        ensure_dir(&directory)?;
        let directory = directory.join("test-gate");
        ensure_dir(&directory)?;
        let directory = directory.join("build-runs");
        ensure_dir(&directory)?;
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let run = directory.join(format!("{stamp}-{}", std::process::id()));
        // create_dir, not create_dir_all: no adoption after interruption or collision.
        private_dir(&run)?;
        // Let Cargo create the child directory and its own CACHEDIR.TAG. A
        // pre-created directory is deliberately not considered a Cargo cache.
        let target = run.join("target");
        let marker = run.join("ownership.json");
        let ownership = serde_json::to_string_pretty(&json!({
            "version": 1,
            "purpose": purpose.name(),
            "target": target,
            "report_directory": output,
            "commit": commit,
            "tree": tree,
            "base": base,
        }))?;
        let owned = Self {
            root,
            target,
            marker,
            output,
            ownership,
            commit: commit.into(),
            tree: tree.into(),
            base: base.into(),
            purpose,
        };
        owned.untracked()?;
        // A Cargo configuration can select a separate shared intermediate
        // directory even when CARGO_TARGET_DIR is unset. Refuse before building.
        owned.cargo_target()?;
        if owned.output.starts_with(&owned.target) {
            return fail("gate evidence must be outside the disposable target");
        }
        receipt(&owned.marker, &owned.ownership)?;
        receipt(&owned.output.join("build-lifecycle.json"), &owned.ownership)?;
        Ok(Some(owned))
    }

    pub(crate) fn target(&self) -> &Path {
        &self.target
    }

    fn untracked(&self) -> Result<()> {
        let relative = self
            .target
            .strip_prefix(&self.root)?
            .to_str()
            .ok_or("non-UTF8 target path")?;
        if !git(&self.root, &["ls-files", "-z", "--", relative])?.is_empty() {
            return fail("build lifecycle refuses tracked content in the target");
        }
        git(&self.root, &["check-ignore", "--quiet", "--", relative])?;
        Ok(())
    }

    fn verify(&self) -> Result<u64> {
        // Check every component of the run's known path, not a supplied cleanup path.
        let mut path = self.root.clone();
        for part in self.target.strip_prefix(&self.root)?.components() {
            path.push(part);
            real_dir(&path)?;
        }
        let meta = fs::symlink_metadata(&self.marker)?;
        if !meta.is_file() || meta.file_type().is_symlink() || read(&self.marker)? != self.ownership
        {
            return fail("run ownership marker changed");
        }
        self.untracked()?;
        self.cargo_target()?;
        target_bytes(&self.target)
    }

    fn cargo(&self) -> Command {
        let mut command = Command::new("cargo");
        command
            .current_dir(&self.root)
            .env("CARGO_TARGET_DIR", &self.target);
        command
    }

    fn cargo_target(&self) -> Result<()> {
        let metadata: Value = serde_json::from_str(&capture(self.cargo().args([
            "metadata",
            "--format-version",
            "1",
            "--no-deps",
            "--locked",
            "--offline",
        ]))?)?;
        for key in ["target_directory", "build_directory"] {
            let actual = metadata
                .get(key)
                .and_then(Value::as_str)
                .ok_or("Cargo metadata omitted target or intermediate build directory")?;
            let path = Path::new(actual);
            let resolved = match fs::symlink_metadata(path) {
                Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {
                    path.canonicalize()?
                }
                // Before the first Cargo stage the exact child does not exist.
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => path
                    .parent()
                    .ok_or("Cargo directory needs a parent")?
                    .canonicalize()?
                    .join(path.file_name().ok_or("Cargo directory needs a name")?),
                _ => return fail("Cargo metadata directory cannot be verified"),
            };
            if resolved != self.target {
                return fail(
                    "Cargo metadata points to a foreign target or intermediate build directory",
                );
            }
        }
        Ok(())
    }

    // A complete ordinary assertion failure also has sufficient evidence for a
    // deliberately disposable build. Killed/incomplete/unknown runs retain.
    fn reclaimable_report(&self, report: &Report) -> Result<()> {
        if report
            .validate_pr(&self.commit, &self.base, &self.tree)
            .is_ok()
        {
            return Ok(());
        }
        let exact = report.commit == self.commit
            && report.base == self.base
            && report.tree == self.tree
            && report.merge_parent.is_none()
            && report.source_unchanged
            && report.expected_tests > 0
            && report.executed_tests == report.expected_tests;
        let failed_stages: Vec<_> = report.stages.iter().filter(|s| s.exit_code != 0).collect();
        if !exact
            || report.stages.iter().any(|s| s.timed_out)
            || !matches!(failed_stages.as_slice(), [step] if step.name == "tests" && step.elapsed_ms <= report.scope.budget_ms())
        {
            return fail("incomplete or uncertain failed gate; target retained");
        }
        let text = read(&self.output.join("junit.xml"))?;
        let junit = crate::local::junit(&text)?;
        let (killed, failed) = crate::local::budget_kills(&text)?;
        if junit.executed != report.expected_tests
            || junit.passed
            || killed != 0
            || failed == 0
            || failed != junit.failed
        {
            return fail("failed gate lacks complete ordinary-test diagnostics; target retained");
        }
        Ok(())
    }

    fn persist_evidence(&self, report_path: &Path, report: &Report) -> Result<()> {
        let persisted: Report = serde_json::from_str(&read(report_path)?)?;
        if &persisted != report {
            return fail("persisted report changed before cleanup");
        }
        sync_file(report_path)?;
        for file in ["nextest.toml", "junit.xml", "build-lifecycle.json"] {
            sync_file(&self.output.join(file))?;
        }
        for stage in &report.stages {
            for stream in ["stdout", "stderr"] {
                sync_file(&self.output.join(format!("{}.{stream}.log", stage.name)))?;
            }
        }
        Ok(())
    }

    fn no_open_handles(&self, name: &str, guard: &process::Gate<'_>) -> Result<()> {
        // On systems without a reliable open-file probe we retain the output.
        // lsof returns 1 for no matches; warnings/errors must not be interpreted as no matches.
        #[cfg(not(unix))]
        {
            let _ = (name, guard);
            fail("open-handle verification unavailable on this platform")
        }
        #[cfg(unix)]
        {
            let probe = process::run_with(
                name,
                Command::new("lsof").args(["-t", "+D"]).arg(&self.target),
                &self.output,
                LIMIT,
                Some(guard),
            )?;
            if !probe.timed_out
                && probe.exit_code == 1
                && read(&self.output.join(format!("{name}.stdout.log")))?.is_empty()
                && read(&self.output.join(format!("{name}.stderr.log")))?.is_empty()
            {
                Ok(())
            } else {
                fail("open handles or uncertain lsof result: target retained")
            }
        }
    }

    fn clean(&self, dry: bool, guard: &process::Gate<'_>) -> Result<()> {
        let mut command = self.cargo();
        command
            .args(["clean", "--locked", "--offline", "--target-dir"])
            .arg(&self.target);
        if dry {
            command.arg("--dry-run");
        }
        let stage = process::run_with(
            if dry { "cleanup-dry-run" } else { "cleanup" },
            &mut command,
            &self.output,
            LIMIT,
            Some(guard),
        )?;
        if stage.exit_code != 0 || stage.timed_out {
            return fail("Cargo clean did not complete successfully");
        }
        Ok(())
    }

    /// Called only by the gate that created the target, while its inherited heavy lock
    /// is still held. Cleanup is separate evidence, never a successful test verdict.
    pub(crate) fn finish(
        &self,
        report_path: &Path,
        report: &Report,
        guard: &process::Gate<'_>,
    ) -> Result<()> {
        let mut before = None;
        let result = (|| -> Result<&str> {
            if self.purpose == Purpose::Retain {
                before = target_bytes(&self.target).ok();
                return Ok("retained-for-qa");
            }
            self.reclaimable_report(report)?;
            self.persist_evidence(report_path, report)?;
            if process::CANCELLED.load(Ordering::Relaxed) {
                return fail("gate cancelled; target retained");
            }
            before = Some(self.verify()?);
            self.no_open_handles("cleanup-handles-before", guard)?;
            self.clean(true, guard)?;
            // Recheck ownership, path, byte inventory and open handles after the dry run.
            if Some(self.verify()?) != before {
                return fail("target changed between cleanup checks");
            }
            self.no_open_handles("cleanup-handles-after", guard)?;
            if process::CANCELLED.load(Ordering::Relaxed) {
                return fail("gate cancelled; target retained");
            }
            receipt(&self.output.join("cleanup-started.json"), &self.ownership)?;
            self.clean(false, guard)?;
            if self.target.try_exists()? && target_bytes(&self.target)? != 0 {
                return fail("Cargo left bytes in the disposable target");
            }
            Ok("cleaned")
        })();
        let after = if self.target.try_exists().unwrap_or(true) {
            target_bytes(&self.target).ok()
        } else {
            Some(0)
        };
        let outcome = match &result {
            Ok(status) => json!({"status":status}),
            Err(error) => json!({"status":"held-or-incomplete","reason":error.to_string()}),
        };
        receipt(
            &self.output.join("cleanup-result.json"),
            &serde_json::to_string_pretty(&json!({
                "version":1,
                "purpose":self.purpose.name(),
                "target":self.target,
                "logical_bytes_before":before,
                "logical_bytes_after":after,
                "outcome":outcome,
            }))?,
        )?;
        result.map(|_| ())
    }
}

// Bounded walk, no link traversal or special files. Known Cargo top-level
// artifacts only: an unexpected root entry may be a unique deliverable.
fn target_bytes(target: &Path) -> Result<u64> {
    real_dir(target)?;
    let mut dirs = vec![target.to_path_buf()];
    let mut bytes = 0_u64;
    let mut count = 0_u64;
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            count += 1;
            if count > 1_000_000 {
                return fail("target inventory is too large to verify");
            }
            if dir == target
                && !matches!(
                    entry.file_name().to_str(),
                    Some(
                        "debug"
                            | "doc"
                            | "tmp"
                            | "nextest"
                            | "CACHEDIR.TAG"
                            | ".rustc_info.json"
                            | ".rustdoc_fingerprint.json"
                            | ".future-incompat-report.json"
                    )
                )
            {
                return fail("target contains an unknown top-level artifact");
            }
            let meta = fs::symlink_metadata(entry.path())?;
            if meta.file_type().is_symlink() {
                return fail("target contains a symbolic link");
            }
            if meta.is_dir() {
                real_dir(&entry.path())?;
                dirs.push(entry.path());
            } else if meta.is_file() {
                bytes = bytes
                    .checked_add(meta.len())
                    .ok_or("target size overflow")?;
            } else {
                return fail("target contains a special file");
            }
        }
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Result<Self> {
            let path = std::env::temp_dir().join(format!(
                "beamcraft-lifecycle-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path)?;
            Ok(Self(path.canonicalize()?))
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn unknown_and_linked_outputs_are_not_verified() -> Result<()> {
        let root = Fixture::new()?;
        let target = root.0.join("target");
        fs::create_dir(&target)?;
        fs::create_dir(target.join("debug"))?;
        fs::write(target.join("debug/artifact"), b"1234")?;
        assert_eq!(target_bytes(&target)?, 4);
        fs::write(target.join("unique-qa.zip"), b"only copy")?;
        assert!(target_bytes(&target).is_err());
        assert!(target.join("unique-qa.zip").is_file());
        #[cfg(unix)]
        {
            fs::remove_file(target.join("unique-qa.zip"))?;
            let foreign = root.0.join("foreign");
            fs::write(&foreign, b"private file")?;
            std::os::unix::fs::symlink(&foreign, target.join("debug/foreign"))?;
            assert!(target_bytes(&target).is_err());
            assert_eq!(fs::read(&foreign)?, b"private file");
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn active_file_handle_refuses_cleanup() -> Result<()> {
        let root = Fixture::new()?;
        let target = root.0.join("target");
        fs::create_dir(&target)?;
        fs::write(target.join("active"), "busy")?;
        let handle = fs::File::open(target.join("active"))?;
        let lock =
            process::try_take_heavy(&root.0.join("heavy.lock"))?.ok_or("fixture lock busy")?;
        let peak = crate::queue::Peak::default();
        let guard = process::Gate {
            lock: &lock,
            ticket: None,
            peak: &peak,
        };
        let owned = RunTarget {
            root: root.0.clone(),
            target: target.clone(),
            marker: root.0.join("unused-marker"),
            output: root.0.clone(),
            ownership: String::new(),
            commit: String::new(),
            tree: String::new(),
            base: String::new(),
            purpose: Purpose::Disposable,
        };
        assert!(owned.no_open_handles("busy-probe", &guard).is_err());
        assert_eq!(fs::read_to_string(target.join("active"))?, "busy");
        drop(handle);
        // Where the probe works, prove that the held handle, not a bad command,
        // caused the refusal. An unavailable probe must still hold the target.
        if owned.no_open_handles("released-probe", &guard).is_ok() {
            assert!(!read(&root.0.join("busy-probe.stdout.log"))?.is_empty());
            println!("active handle detected, released handle clear");
        }
        Ok(())
    }

    #[test]
    fn tracked_target_content_is_refused_even_under_an_ignored_directory() -> Result<()> {
        let root = Fixture::new()?;
        git(&root.0, &["init"])?;
        fs::write(root.0.join(".gitignore"), "/target\n")?;
        let target = root.0.join("target");
        fs::create_dir(&target)?;
        fs::write(target.join("tracked"), "source")?;
        git(&root.0, &["add", "-f", "target/tracked"])?;
        let owned = RunTarget {
            root: root.0.clone(),
            target: target.clone(),
            marker: root.0.join("unused-marker"),
            output: root.0.clone(),
            ownership: String::new(),
            commit: String::new(),
            tree: String::new(),
            base: String::new(),
            purpose: Purpose::Disposable,
        };
        assert!(owned.untracked().is_err());
        assert_eq!(fs::read_to_string(target.join("tracked"))?, "source");
        Ok(())
    }
}

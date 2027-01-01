// SPDX-License-Identifier: MPL-2.0
//! Opt-in local gate target ownership. Never adopts an existing Cargo target.

use crate::{Result, capture, fail, git, process, read, report::Report};
use serde_json::{Value, json};
use std::cell::Cell;
use std::collections::BTreeMap;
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
    run_id: Option<(u64, u64)>,
    target_id: Cell<Option<(u64, u64)>>,
    identity_changed: Cell<bool>,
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
            run_id: file_id(&fs::symlink_metadata(&run)?).ok(),
            target_id: Cell::new(None),
            identity_changed: Cell::new(false),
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

    // Observe the child as soon as the first Cargo stage creates it. A later
    // missing, replaced or unverifiable target irreversibly loses cleanup authority.
    pub(crate) fn observe_target(&self, after_stage: bool) {
        if self.purpose == Purpose::Retain || self.identity_changed.get() {
            return;
        }
        let observed = match fs::symlink_metadata(&self.target) {
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound
                    && self.target_id.get().is_none() =>
            {
                return;
            }
            Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => self
                .target
                .parent()
                .ok_or("missing run directory")
                .map_err(Into::into)
                .and_then(|run| {
                    real_dir(run)?;
                    real_dir(&self.target)?;
                    let id = file_id(&meta)?;
                    if Some(file_id(&fs::symlink_metadata(run)?)?) != self.run_id
                        || Some(id.0) != self.run_id.map(|x| x.0)
                    {
                        return fail("target is on a foreign device");
                    }
                    Ok(id)
                }),
            _ => fail("target identity is not verifiable"),
        };
        match observed {
            Ok(id) if after_stage && self.target_id.get().is_none() => self.target_id.set(Some(id)),
            Ok(id) if self.target_id.get() == Some(id) => {}
            _ => self.identity_changed.set(true),
        }
    }

    fn verify(&self) -> Result<Inventory> {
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
        let current = file_id(&fs::symlink_metadata(&self.target)?)?;
        if self.identity_changed.get()
            || self.target_id.get() != Some(current)
            || self.run_id
                != Some(file_id(&fs::symlink_metadata(
                    self.target.parent().ok_or("missing run directory")?,
                )?)?)
        {
            return fail("run-owned target identity changed or was never observed");
        }
        inventory(&self.target)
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
                before = measure_bytes(&self.target).ok();
                return Ok("retained-for-qa");
            }
            self.reclaimable_report(report)?;
            self.persist_evidence(report_path, report)?;
            if process::CANCELLED.load(Ordering::Relaxed) {
                return fail("gate cancelled; target retained");
            }
            let snapshot = self.verify()?;
            before = Some(snapshot.bytes);
            self.no_open_handles("cleanup-handles-before", guard)?;
            self.clean(true, guard)?;
            // Recheck identity and every inventory entry, not just aggregate bytes.
            if self.verify()? != snapshot {
                return fail("target changed between cleanup checks");
            }
            self.no_open_handles("cleanup-handles-after", guard)?;
            if process::CANCELLED.load(Ordering::Relaxed) {
                return fail("gate cancelled; target retained");
            }
            receipt(&self.output.join("cleanup-started.json"), &self.ownership)?;
            if self.verify()? != snapshot {
                return fail("target changed before cleanup execution");
            }
            self.clean(false, guard)?;
            if self.target.try_exists()? && fs::read_dir(&self.target)?.next().is_some() {
                return fail("Cargo left bytes in the disposable target");
            }
            Ok("cleaned")
        })();
        let after = if self.target.try_exists().unwrap_or(true) {
            measure_bytes(&self.target).ok()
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

// A target is a private Cargo cache, not an arbitrary directory tree. Retain
// unknown artifacts, including unexpected profile children and nested deliverables.
const CACHE_SIGNATURE: &str = "Signature: 8a477f597d28d172789f06886806bc55";

fn file_id(meta: &fs::Metadata) -> Result<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.ino() == 0 {
            return fail("unknown file identity");
        }
        Ok((meta.dev(), meta.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        fail("file identity verification unavailable")
    }
}

// Include per-path identities and change times: a same-size rename, replacement
// or edit cannot pass by merely preserving the sum of bytes.
#[derive(Debug, PartialEq, Eq)]
struct Inventory {
    bytes: u64,
    entries: BTreeMap<PathBuf, FileSignature>,
}

type FileSignature = (u64, u64, u64, u32, i64, i64, i64, i64);

fn signature(meta: &fs::Metadata) -> Result<FileSignature> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let (dev, ino) = file_id(meta)?;
        Ok((
            dev,
            ino,
            meta.len(),
            meta.mode(),
            meta.mtime(),
            meta.mtime_nsec(),
            meta.ctime(),
            meta.ctime_nsec(),
        ))
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        fail("file identity verification unavailable")
    }
}

fn hashed_name(name: &str) -> bool {
    name.rsplit_once('-')
        .is_some_and(|(_, hash)| hash.len() == 16 && hash.bytes().all(|c| c.is_ascii_hexdigit()))
}

fn known_artifact(target: &Path, path: &Path, meta: &fs::Metadata) -> bool {
    let Ok(relative) = path.strip_prefix(target) else {
        return false;
    };
    let parts: Vec<_> = relative.iter().filter_map(|s| s.to_str()).collect();
    if parts.len() != relative.components().count() {
        return false;
    }
    match parts.as_slice() {
        ["debug" | "doc" | "tmp" | "nextest"] => meta.is_dir(),
        [
            "CACHEDIR.TAG"
            | ".rustc_info.json"
            | ".rustdoc_fingerprint.json"
            | ".future-incompat-report.json",
        ] => meta.is_file(),
        [
            "debug",
            ".fingerprint" | "build" | "deps" | "examples" | "incremental",
        ] => meta.is_dir(),
        [
            "debug",
            ".cargo-lock" | ".cargo-artifact-lock" | ".cargo-build-lock",
        ] => meta.is_file(),
        ["debug", name] => {
            meta.is_file()
                && (matches!(
                    path.extension().and_then(|s| s.to_str()),
                    Some(
                        "d" | "rlib"
                            | "rmeta"
                            | "so"
                            | "dylib"
                            | "dll"
                            | "exe"
                            | "a"
                            | "lib"
                            | "pdb"
                    )
                ) || path.with_file_name(format!("{name}.d")).is_file())
        }
        ["debug", ".fingerprint", name] => meta.is_dir() && hashed_name(name),
        ["debug", ".fingerprint", _, name] => {
            meta.is_file()
                && (*name == "invoked.timestamp"
                    || [
                        "doc-",
                        "dep-",
                        "output-",
                        "lib-",
                        "test-",
                        "bin-",
                        "build-script-",
                        "run-build-script-",
                    ]
                    .iter()
                    .any(|prefix| name.starts_with(prefix)))
        }
        ["debug", "deps" | "examples", name] => {
            meta.is_file()
                && (matches!(
                    path.extension().and_then(|s| s.to_str()),
                    Some(
                        "d" | "rlib"
                            | "rmeta"
                            | "so"
                            | "dylib"
                            | "dll"
                            | "exe"
                            | "a"
                            | "lib"
                            | "pdb"
                            | "o"
                            | "obj"
                            | "exp"
                    )
                ) || hashed_name(name)
                    || path.with_file_name(format!("{name}.d")).is_file())
        }
        ["debug", "build", name] => meta.is_dir() && hashed_name(name),
        ["debug", "build", _, "out"] => meta.is_dir(),
        ["debug", "build", _, name] => {
            meta.is_file()
                && (matches!(
                    *name,
                    "output"
                        | "stderr"
                        | "root-output"
                        | "invoked.timestamp"
                        | "build-script-build"
                        | "build-script-build.exe"
                ) || hashed_name(name)
                    || path.extension().is_some_and(|e| e == "d"))
        }
        // Build script out can contain arbitrary project data. Do not guess its
        // provenance; a nonempty out directory intentionally retains the cache.
        ["debug", "incremental", ..] => {
            meta.is_dir()
                || matches!(
                    path.extension().and_then(|s| s.to_str()),
                    Some("lock" | "bin" | "o" | "obj" | "rmeta")
                )
        }
        ["doc", ".lock"] => meta.is_file(),
        ["doc", ..] => {
            meta.is_dir()
                || matches!(
                    path.extension().and_then(|s| s.to_str()),
                    Some(
                        "html"
                            | "js"
                            | "css"
                            | "svg"
                            | "png"
                            | "woff"
                            | "woff2"
                            | "ttf"
                            | "txt"
                            | "md"
                            | "json"
                            | "lock"
                    )
                )
        }
        ["nextest", ..] => {
            meta.is_dir()
                || matches!(
                    path.extension().and_then(|s| s.to_str()),
                    Some("xml" | "json" | "lock")
                )
        }
        _ => false,
    }
}

// A Linux bind mount can share a device number. Refuse mountpoints within the
// disposable child too; do not infer absence if the mount table cannot be read.
#[cfg(target_os = "linux")]
fn refuse_nested_mounts(target: &Path) -> Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let mut encoded = Vec::new();
    for byte in target.as_os_str().as_bytes() {
        match byte {
            b' ' => encoded.extend_from_slice(b"\\040"),
            b'\t' => encoded.extend_from_slice(b"\\011"),
            b'\n' => encoded.extend_from_slice(b"\\012"),
            b'\\' => encoded.extend_from_slice(b"\\134"),
            _ => encoded.push(*byte),
        }
    }
    let table = fs::read("/proc/self/mountinfo")?;
    let mut prefix = encoded.clone();
    prefix.push(b'/');
    for line in table
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
    {
        let mount = line
            .split(|byte| *byte == b' ')
            .nth(4)
            .ok_or("unknown mount table format")?;
        if mount == encoded || mount.starts_with(&prefix) {
            return fail("mount point inside disposable target");
        }
    }
    if table.is_empty() {
        return fail("mount table unavailable");
    }
    Ok(())
}

// Bounded walk, no link traversal, special files, foreign-device mounts or
// unknown artifacts. Only an observed run-owned target with its Cargo tag is eligible.
fn inventory(target: &Path) -> Result<Inventory> {
    real_dir(target)?;
    #[cfg(target_os = "linux")]
    refuse_nested_mounts(target)?;
    let root = fs::symlink_metadata(target)?;
    let tag = target.join("CACHEDIR.TAG");
    let tag_meta = fs::symlink_metadata(&tag)?;
    if !tag_meta.is_file()
        || tag_meta.file_type().is_symlink()
        || tag_meta.len() > 4096
        || read(&tag)?.lines().next() != Some(CACHE_SIGNATURE)
    {
        return fail("missing or invalid Cargo cache tag");
    }
    let root_id = file_id(&root)?;
    let mut dirs = vec![target.to_path_buf()];
    let mut result = Inventory {
        bytes: 0,
        entries: BTreeMap::new(),
    };
    result.entries.insert(PathBuf::new(), signature(&root)?);
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(&dir)? {
            let path = entry?.path();
            if result.entries.len() >= 1_000_000 {
                return fail("target inventory is too large to verify");
            }
            let meta = fs::symlink_metadata(&path)?;
            if meta.file_type().is_symlink() || file_id(&meta)?.0 != root_id.0 {
                return fail("target contains a symbolic link or foreign device");
            }
            if !known_artifact(target, &path, &meta) {
                return fail(format!(
                    "target contains an unknown artifact: {}",
                    path.strip_prefix(target)?.display()
                ));
            }
            if meta.is_dir() {
                real_dir(&path)?;
                dirs.push(path.clone());
            } else if meta.is_file() {
                result.bytes = result
                    .bytes
                    .checked_add(meta.len())
                    .ok_or("target size overflow")?;
            } else {
                return fail("target contains a special file");
            }
            result
                .entries
                .insert(path.strip_prefix(target)?.to_path_buf(), signature(&meta)?);
        }
    }
    Ok(result)
}

// Diagnostic size is not a cleanup proof; retained caches may have unknown
// output types and non-Unix hosts need not expose stable inode identity.
fn measure_bytes(target: &Path) -> Result<u64> {
    real_dir(target)?;
    let mut dirs = vec![target.to_path_buf()];
    let mut bytes = 0_u64;
    let mut count = 0;
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            count += 1;
            if count > 1_000_000 {
                return fail("target inventory is too large to measure");
            }
            let meta = fs::symlink_metadata(&path)?;
            if meta.is_dir() && !meta.file_type().is_symlink() {
                real_dir(&path)?;
                dirs.push(path);
            } else if meta.is_file() {
                bytes = bytes
                    .checked_add(meta.len())
                    .ok_or("target size overflow")?;
            } else {
                return fail("target contains linked or special output");
            }
        }
    }
    Ok(bytes)
}

#[cfg(all(test, unix))]
fn target_bytes(target: &Path) -> Result<u64> {
    Ok(inventory(target)?.bytes)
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

    // No clean invocation: only exercise the verification boundary.
    #[cfg(unix)]
    #[test]
    fn nested_unique_deliverable_and_missing_cache_tag_are_refused() -> Result<()> {
        let root = Fixture::new()?;
        let target = root.0.join("target");
        fs::create_dir(&target)?;
        fs::create_dir(target.join("debug"))?;
        fs::write(target.join("debug/.cargo-lock"), b"1234")?;
        assert!(target_bytes(&target).is_err(), "untagged known artifact");
        fs::write(target.join("CACHEDIR.TAG"), "not a cache tag")?;
        assert!(target_bytes(&target).is_err(), "invalid tag");
        fs::write(target.join("debug/unique-qa.zip"), b"keep")?;
        fs::write(
            target.join("CACHEDIR.TAG"),
            "Signature: 8a477f597d28d172789f06886806bc55\n",
        )?;
        assert!(
            target_bytes(&target).is_err(),
            "nested artifact despite cache tag"
        );
        assert_eq!(fs::read(target.join("debug/unique-qa.zip"))?, b"keep");
        fs::rename(
            target.join("debug/unique-qa.zip"),
            root.0.join("saved-qa.zip"),
        )?;
        fs::create_dir(target.join("debug/deps"))?;
        fs::write(target.join("debug/deps/unique-qa.zip"), b"keep")?;
        assert!(target_bytes(&target).is_err());
        assert_eq!(fs::read(target.join("debug/deps/unique-qa.zip"))?, b"keep");
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn replacement_target_with_equal_bytes_is_refused() -> Result<()> {
        let root = Fixture::new()?;
        git(&root.0, &["init"])?;
        fs::write(root.0.join(".gitignore"), "/target\n")?;
        fs::write(
            root.0.join("Cargo.toml"),
            "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        )?;
        fs::create_dir(root.0.join("src"))?;
        fs::write(root.0.join("src/lib.rs"), "pub fn f() {}")?;
        capture(
            Command::new("cargo")
                .current_dir(&root.0)
                .args(["generate-lockfile", "--offline"]),
        )?;
        let run = root.0.join("target/run");
        fs::create_dir_all(&run)?;
        let target = run.join("target");
        fs::create_dir(&target)?;
        fs::write(
            target.join("CACHEDIR.TAG"),
            "Signature: 8a477f597d28d172789f06886806bc55\n",
        )?;
        fs::create_dir(target.join("debug"))?;
        fs::write(target.join("debug/.cargo-lock"), b"1234")?;
        let marker = run.join("ownership.json");
        fs::write(&marker, "owned")?;
        let owned = RunTarget {
            root: root.0.clone(),
            target: target.clone(),
            marker,
            output: root.0.clone(),
            ownership: "owned".into(),
            commit: String::new(),
            tree: String::new(),
            base: String::new(),
            purpose: Purpose::Disposable,
            run_id: file_id(&fs::symlink_metadata(
                target.parent().ok_or("fixture parent")?,
            )?)
            .ok(),
            target_id: Cell::new(None),
            identity_changed: Cell::new(false),
        };
        owned.observe_target(true);
        let _before = owned.verify()?;
        let old = run.join("original-target");
        fs::rename(&target, &old)?;
        fs::create_dir(&target)?;
        fs::write(
            target.join("CACHEDIR.TAG"),
            "Signature: 8a477f597d28d172789f06886806bc55\n",
        )?;
        fs::create_dir(target.join("debug"))?;
        fs::write(target.join("debug/.cargo-lock"), b"5678")?;
        assert!(
            owned.verify().is_err(),
            "foreign same-path same-size target"
        );
        assert_eq!(fs::read(target.join("debug/.cargo-lock"))?, b"5678");
        assert_eq!(fs::read(old.join("debug/.cargo-lock"))?, b"1234");
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn actual_mount_table_refuses_mount_root_but_not_fixture_child() -> Result<()> {
        let root = Fixture::new()?;
        assert!(refuse_nested_mounts(Path::new("/proc")).is_err());
        refuse_nested_mounts(&root.0)?;
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn inventory_detects_equal_size_nested_replacement() -> Result<()> {
        let root = Fixture::new()?;
        let target = root.0.join("target");
        fs::create_dir(&target)?;
        fs::write(target.join("CACHEDIR.TAG"), format!("{CACHE_SIGNATURE}\n"))?;
        fs::create_dir(target.join("debug"))?;
        let artifact = target.join("debug/.cargo-lock");
        fs::write(&artifact, b"1234")?;
        let before = inventory(&target)?;
        fs::rename(&artifact, root.0.join("original-file"))?;
        fs::write(&artifact, b"5678")?;
        let after = inventory(&target)?;
        assert_eq!(before.bytes, after.bytes);
        assert_ne!(before, after);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn unknown_and_linked_outputs_are_not_verified() -> Result<()> {
        let root = Fixture::new()?;
        let target = root.0.join("target");
        fs::create_dir(&target)?;
        fs::create_dir(target.join("debug"))?;
        fs::write(target.join("CACHEDIR.TAG"), format!("{CACHE_SIGNATURE}\n"))?;
        fs::write(target.join("debug/.cargo-lock"), b"1234")?;
        assert_eq!(target_bytes(&target)?, CACHE_SIGNATURE.len() as u64 + 5);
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
            run_id: file_id(&fs::symlink_metadata(
                target.parent().ok_or("fixture parent")?,
            )?)
            .ok(),
            target_id: Cell::new(None),
            identity_changed: Cell::new(false),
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
            run_id: file_id(&fs::symlink_metadata(
                target.parent().ok_or("fixture parent")?,
            )?)
            .ok(),
            target_id: Cell::new(None),
            identity_changed: Cell::new(false),
        };
        assert!(owned.untracked().is_err());
        assert_eq!(fs::read_to_string(target.join("tracked"))?, "source");
        Ok(())
    }
}

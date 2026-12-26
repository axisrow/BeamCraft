// SPDX-License-Identifier: MPL-2.0
//! Deduplicate queued managed full checks. Store a pointer to the actual
//! evidence, never a cached Boolean. Explicit report destinations stay fresh.

use super::{Options, Scope, source, tool_versions};
use crate::{Result, evidence, fail, process, read, report::Os};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Deserialize, Serialize)]
struct Pointer {
    environment: String,
    path: PathBuf,
}

// Include build flags and feature variables without writing their contents
// (potentially credentials) to disk. The Git tree binds the entire resolved
// workspace, lockfile, manifests, gate and nextest configuration.
pub(crate) fn environment(root: &Path) -> Result<String> {
    let mut vars: Vec<_> = std::env::vars_os()
        .filter(|(k, _)| {
            let name = k.to_string_lossy();
            matches!(
                &*name,
                "PATH"
                    | "CI"
                    | "DISPLAY"
                    | "SDKROOT"
                    | "MACOSX_DEPLOYMENT_TARGET"
                    | "CC"
                    | "CXX"
                    | "CFLAGS"
                    | "CXXFLAGS"
                    | "LDFLAGS"
                    | "DEVELOPER_DIR"
            ) || name.starts_with("CARGO") && !name.starts_with("CARGO_MANIFEST_")
                || name.starts_with("RUST")
                || name.starts_with("NEXTEST_")
                || name.starts_with("VK_")
                || name.starts_with("WGPU_")
                || name.starts_with("BEAMCRAFT_") && name != "BEAMCRAFT_CONFIG_DIR"
        })
        .collect();
    vars.sort();
    let mut hasher = Command::new("git")
        .current_dir(root)
        .args(["hash-object", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut input = hasher.stdin.take().ok_or("missing fingerprint input")?;
    for (name, value) in vars {
        for s in [&name, &value] {
            input.write_all(s.as_encoded_bytes())?;
            input.write_all(&[0])?;
        }
    }
    drop(input);
    let output = hasher.wait_with_output()?;
    if !output.status.success() {
        return fail("could not fingerprint the gate environment");
    }
    let oid = String::from_utf8(output.stdout)?.trim_end().to_owned();
    if !crate::report::oid(&oid) {
        return fail("invalid gate environment fingerprint");
    }
    Ok(oid)
}

pub(super) struct Cache {
    file: PathBuf,
    environment: String,
}

impl Cache {
    pub(super) fn managed(root: &Path, options: &Options) -> Result<Option<Self>> {
        if std::env::var_os("BEAMCRAFT_DISPATCH_ACTIVE").as_deref()
            != Some(std::ffi::OsStr::new("1"))
            || options.staged_merge
            || options.scope.is_some_and(|s| s != Scope::Full)
        {
            return Ok(None);
        }
        let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
            return Ok(None);
        };
        let cargo = std::env::var_os("CARGO_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".cargo"));
        // Ambient Cargo configuration can select a target, a source replacement
        // or a compiler wrapper outside the tested tree. Build fresh in that case.
        for dir in root.ancestors().map(|p| p.join(".cargo")).chain([cargo]) {
            if dir.join("config").try_exists()? || dir.join("config.toml").try_exists()? {
                return Ok(None);
            }
        }
        let (snapshot, base, scope, _) = source(root, options)?;
        if scope != Scope::Full {
            return Ok(None);
        }
        // Other agents may have run intervening commits while a worktree
        // queued. Supersede receipts only for this exact source and base.
        Ok(Some(Self {
            file: process::home()?.join(format!("managed-{}-{base}.json", snapshot.commit)),
            environment: environment(root)?,
        }))
    }

    pub(super) fn previous(
        &self,
        root: &Path,
        options: &Options,
        jobs: Option<u32>,
    ) -> Result<PathBuf> {
        let prior: Pointer = serde_json::from_str(&read(&self.file)?)?;
        if prior.environment != self.environment
            || options.report.is_some()
            || prior.path.file_name().and_then(|f| f.to_str()) != Some("report.json")
        {
            return fail("fresh run requested or configuration changed");
        }
        super::refuse_throttled_machine()?;
        super::refuse_real_config()?;
        let (snapshot, base, scope, _) = source(root, options)?;
        let dir = prior.path.parent().ok_or("missing report directory")?;
        let report = evidence::full(dir, &read(&root.join(".config/ci-ignored.txt"))?)?;
        report.validate_pr(&snapshot.commit, &base, &snapshot.tree)?;
        let (rustc, cargo, nextest) = tool_versions(root, jobs)?;
        if scope != Scope::Full
            || report.os != Os::current()?
            || report.arch != std::env::consts::ARCH
            || report.max_jobs != jobs
            || report.rustc != rustc
            || report.cargo != cargo
            || report.nextest != nextest
            || super::snapshot(root, false)? != snapshot
        {
            return fail("incompatible recorded run");
        }
        Ok(prior.path)
    }

    pub(super) fn invalidate(&self) -> Result<()> {
        if self.file.try_exists()? {
            std::fs::remove_file(&self.file)?;
        }
        Ok(())
    }

    pub(super) fn record(self, path: PathBuf) -> Result<()> {
        let value = Pointer {
            environment: self.environment,
            path,
        };
        std::fs::write(self.file, serde_json::to_vec(&value)?)?;
        Ok(())
    }
}

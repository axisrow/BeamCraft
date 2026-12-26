// SPDX-License-Identifier: MPL-2.0
//! Command-line entry point for local checks, publication and CI execution.

use beamcraft_test_gate::{
    Result, fail, git, github, local, process, queue, read, report::Scope, timing,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

fn usage() {
    eprintln!(
        "beamcraft-test-gate check [--scope auto|full|cli|ui] [--base REF] [--ui-independent-reason TEXT] [--report PATH] [--wait] [--no-quiet-window] [--guard]\n\
beamcraft-test-gate queue [--wait|--list|--release]\n\
beamcraft-test-gate publish --report PATH --pr NUMBER [--repo OWNER/NAME]\n\
beamcraft-test-gate verify-hosted|publish-hosted --report PATH\n\
beamcraft-test-gate verify-pr --pr NUMBER [--repo OWNER/NAME]\n\
beamcraft-test-gate mac-recheck [--dry-run|install|status|uninstall]\n\
beamcraft-test-gate mac-dispatch serve|status|cargo ...|fallback\n\
beamcraft-test-gate measure --output NEW_DIRECTORY\n\
beamcraft-test-gate compare --before DIRECTORY --after DIRECTORY\n\
beamcraft-test-gate timing compare BASE CUR\n\
beamcraft-test-gate ci-plan\n\
beamcraft-test-gate ci-archive --output DIR [--scope full|cli|ui]\n\
beamcraft-test-gate ci-test --archive PATH --partition I/N --output DIR\n\
beamcraft-test-gate sync-trailer|verify-sync --report PATH"
    );
}

fn absolute(root: &Path, path: &str) -> PathBuf {
    let path = PathBuf::from(path);
    if path.is_absolute() {
        path
    } else {
        root.join(path)
    }
}

pub(crate) fn run(mut args: impl Iterator<Item = String>) -> Result<()> {
    let action = args.next().ok_or("missing gate command")?;
    if action == "--help" || action == "help" {
        usage();
        return Ok(());
    }
    // The per-user agent runs outside the developer's checkout.
    if action == "mac-recheck" {
        let mode = args.next().unwrap_or_default();
        if args.next().is_some() {
            return fail("mac-recheck accepts only one action");
        }
        return beamcraft_test_gate::mac_recheck::run(&mode);
    }
    // The two runs are read where they are, inside a checkout or not.
    if action == "timing" {
        return timing::run(args);
    }
    let cwd = std::env::current_dir()?;
    let root = PathBuf::from(git(&cwd, &["rev-parse", "--show-toplevel"])?);
    let mut scope = None;
    let mut base = "origin/master".to_owned();
    let mut reason = None;
    let mut report = None;
    let mut pr = None;
    let mut repo = None;
    let mut output = None;
    let mut before = None;
    let mut after = None;
    let mut archive = None;
    let mut partition = None;
    let mut staged_merge = false;
    let mut ticket_path = None;
    let mut wait = false;
    let mut quiet_window = true;
    let mut guard = false;
    let mut list = false;
    let mut release = false;
    let mut seen = std::collections::BTreeSet::new();
    while let Some(key) = args.next() {
        if !seen.insert(key.clone()) {
            return fail(format!("repeated option: {key}"));
        }
        if key == "--staged-merge" && action == "check" {
            staged_merge = true;
            continue;
        }
        if key == "--wait" && matches!(action.as_str(), "check" | "queue") {
            wait = true;
            continue;
        }
        if key == "--no-quiet-window" && action == "check" {
            quiet_window = false;
            continue;
        }
        if key == "--guard" && action == "check" {
            guard = true;
            continue;
        }
        if key == "--list" && action == "queue" {
            list = true;
            continue;
        }
        if key == "--release" && action == "queue" {
            release = true;
            continue;
        }
        let value = args.next().ok_or("option requires a value")?;
        match (action.as_str(), key.as_str()) {
            ("check" | "ci-archive", "--scope") => {
                scope = match value.as_str() {
                    "auto" if action == "check" => None,
                    "full" => Some(Scope::Full),
                    "cli" => Some(Scope::Cli),
                    "ui" => Some(Scope::Ui),
                    _ => return fail("invalid gate scope"),
                }
            }
            ("check" | "queue", "--queue-ticket") => ticket_path = Some(PathBuf::from(value)),
            ("check", "--base") => base = value,
            ("check", "--ui-independent-reason") => reason = Some(value),
            (
                "check" | "publish" | "verify-hosted" | "publish-hosted" | "sync-trailer"
                | "verify-sync",
                "--report",
            ) => report = Some(absolute(&root, &value)),
            ("publish" | "verify-pr", "--pr") => pr = Some(value.parse::<u64>()?),
            ("publish" | "verify-pr", "--repo") => repo = Some(value),
            ("ci-archive" | "ci-test" | "measure", "--output") => {
                output = Some(absolute(&root, &value))
            }
            ("compare", "--before") => before = Some(absolute(&root, &value)),
            ("compare", "--after") => after = Some(absolute(&root, &value)),
            ("ci-test", "--archive") => archive = Some(absolute(&root, &value)),
            ("ci-test", "--partition") => partition = Some(value),
            _ => {
                return fail(format!(
                    "unknown option {key} for {action}; test filters/platform overrides are not allowed"
                ));
            }
        }
    }
    match action.as_str() {
        "measure" => {
            beamcraft_test_gate::benchmark::measure(&root, &output.ok_or("--output is required")?)?
        }
        "compare" => beamcraft_test_gate::benchmark::compare(
            &root,
            &before.ok_or("--before is required")?,
            &after.ok_or("--after is required")?,
        )?,
        "check" => {
            if staged_merge && (wait || ticket_path.is_some()) {
                return fail("the staged merge gate does not use the queue");
            }
            if let Some(path) = local::check(
                &root,
                local::Options {
                    scope,
                    base,
                    reason,
                    report,
                    staged_merge,
                    wait,
                    quiet_window,
                    guard,
                },
                ticket_path,
            )? {
                println!("{}", path.display());
            }
        }
        "queue" => {
            let dir = queue::directory()?;
            let stale =
                queue::stale_after(std::env::var_os("BEAMCRAFT_GATE_QUEUE_STALE_SECS").as_deref())?;
            let name = root.to_string_lossy().into_owned();
            if u8::from(wait) + u8::from(list) + u8::from(release) > 1 {
                return fail("choose only one of --wait, --list or --release");
            }
            if ticket_path.is_some() && !wait {
                return fail("a queue ticket requires --wait");
            }
            if release {
                queue::release(&dir, &name, stale)?;
                println!("gate queue: left the queue");
            } else {
                if let Some(path) = ticket_path {
                    queue::Ticket::wait(&dir, &name, &path, stale)?.reserve()?;
                } else if !list {
                    let path = queue::reserve(&dir, &root, stale)?;
                    if wait {
                        return queue::supervise(&path, stale);
                    }
                }
                println!("{}", queue::listing(&dir, Some(&name), stale)?);
            }
        }
        "verify-hosted" | "publish-hosted" => {
            let path = report.ok_or("--report is required")?;
            if path.file_name().and_then(|f| f.to_str()) != Some("report.json") {
                return fail("hosted evidence needs report.json");
            }
            let dir = path.parent().ok_or("missing evidence directory")?;
            if action == "verify-hosted" {
                github::hosted::verify_checkout(&root, dir)?;
            } else {
                github::hosted::publish(&root, dir)?;
            }
        }
        "publish" | "verify-pr" => {
            let repo = match repo {
                Some(value) => value,
                None => github::repository(&root)?,
            };
            let number = pr.ok_or("--pr is required")?;
            if action == "publish" {
                github::publish(&root, &repo, number, &report.ok_or("--report is required")?)?;
            } else {
                let receipt = github::verify_pr(&root, &repo, number)?;
                println!(
                    "PR #{number} receipt verified for head {}, base {}, tree {}",
                    receipt.commit, receipt.base, receipt.tree
                );
            }
        }
        "ci-plan" => {
            let event = std::env::var("GITHUB_EVENT_NAME")?;
            let payload =
                serde_json::from_str(&read(Path::new(&std::env::var("GITHUB_EVENT_PATH")?))?)?;
            let plan = github::plan(
                &root,
                &event,
                &payload,
                &std::env::var("GITHUB_SHA")?,
                &std::env::var("GITHUB_REPOSITORY")?,
            )?;
            let serialized = serde_json::to_string(&plan.oses)?;
            if let Some(path) = std::env::var_os("GITHUB_OUTPUT") {
                use std::io::Write;
                let mut file = std::fs::OpenOptions::new().append(true).open(path)?;
                writeln!(file, "oses={serialized}\nprimary={}", plan.primary)?;
                writeln!(
                    file,
                    "scope={}\npackages={}",
                    plan.scope.name(),
                    plan.scope.cargo_args().join(" ")
                )?;
                let os = serde_json::to_value(plan.local_os)?;
                writeln!(file, "local_os={}", os.as_str().ok_or("invalid local OS")?)?;
            }
            println!("{}", serde_json::to_string_pretty(&plan)?);
        }
        "ci-verdict" => {
            let needs = serde_json::from_str(&std::env::var("GATE_NEEDS")?)?;
            if serde_json::Value::pointer(&needs, "/plan/result")
                .and_then(serde_json::Value::as_str)
                != Some("success")
            {
                return fail("CI planning failed: a current successful local report is required");
            }
            let oses = serde_json::from_str::<Vec<String>>(&std::env::var("GATE_OSES")?)?;
            let repo = std::env::var("GITHUB_REPOSITORY")?;
            let local = serde_json::from_value(
                needs
                    .pointer("/plan/outputs/local_os")
                    .ok_or("missing planned local OS")?
                    .clone(),
            )?;
            if std::env::var("GITHUB_EVENT_NAME")? == "pull_request" {
                let payload =
                    serde_json::from_str(&read(Path::new(&std::env::var("GITHUB_EVENT_PATH")?))?)?;
                github::refresh_pr(
                    &root,
                    &payload,
                    &repo,
                    &oses,
                    &std::env::var("GATE_SCOPE")?,
                    local,
                )?;
            }
            github::verdict(
                &needs,
                &oses,
                &std::env::var("GITHUB_EVENT_NAME")?,
                &repo,
                local,
            )?;
            println!("CI verdict: required checks passed on the selected quality lanes");
        }
        "ci-archive" => local::ci_archive(
            &root,
            &output.ok_or("--output is required")?,
            scope.unwrap_or(Scope::Full),
        )?,
        "ci-test" => local::ci_test(
            &root,
            &output.ok_or("--output is required")?,
            &archive.ok_or("--archive is required")?,
            &partition.ok_or("--partition is required")?,
        )?,
        "sync-trailer" => println!(
            "{}",
            github::sync_trailer(&root, &report.ok_or("--report is required")?)?
        ),
        "verify-sync" => github::verify_sync(&root, &report.ok_or("--report is required")?)?,
        _ => {
            usage();
            return fail("unknown gate command");
        }
    }
    Ok(())
}

fn main() {
    if let Err(error) = ctrlc::set_handler(|| process::CANCELLED.store(true, Ordering::Relaxed)) {
        eprintln!("gate: cannot install cancellation handler: {error}");
        std::process::exit(1);
    }
    #[cfg(unix)]
    if let Some(result) = beamcraft_test_gate::dispatcher::managed() {
        match result {
            Ok(code) => std::process::exit(code),
            Err(error) => {
                eprintln!("INCOMPLETE: {error}");
                std::process::exit(if process::CANCELLED.load(Ordering::Relaxed) {
                    130
                } else {
                    75
                });
            }
        }
    }
    if let Err(error) = run(std::env::args().skip(1)) {
        eprintln!("gate: {error}");
        std::process::exit(if process::CANCELLED.load(Ordering::Relaxed) {
            130
        } else {
            1
        });
    }
}

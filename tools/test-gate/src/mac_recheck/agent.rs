// SPDX-License-Identifier: MPL-2.0
//! Opt-in per-user scheduling. No runner registration, wake timer or login hook.

use crate::{Result, capture, fail, process::CANCELLED, report::NEXTEST_VERSION};
use quick_xml::escape::escape;
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::Ordering,
    thread,
    time::Duration,
};

const LABEL: &str = "com.github.axisrow.beamcraft.mac-recheck";
pub(super) const RUST: &str = "1.99.1";

fn home() -> Result<PathBuf> {
    let path = PathBuf::from(env::var_os("HOME").ok_or("missing HOME")?);
    if !path.is_absolute() {
        return fail("expected an absolute home directory");
    }
    Ok(path)
}

pub(super) fn data() -> Result<PathBuf> {
    Ok(home()?.join("Library/Application Support/BeamCraft/MacRecheck"))
}

fn plist(dir: &Path, path: &str) -> String {
    let mut times = String::new();
    for hour in 1..6 {
        for minute in [0, 15, 30, 45] {
            times.push_str(&format!("<dict><key>Hour</key><integer>{hour}</integer><key>Minute</key><integer>{minute}</integer></dict>\n"));
        }
    }
    let base = escape(dir.to_string_lossy());
    let path = escape(path);
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>Label</key><string>{LABEL}</string>
<key>ProgramArguments</key><array><string>{base}/beamcraft-test-gate</string><string>mac-recheck</string><string>--scheduled</string></array>
<key>WorkingDirectory</key><string>{base}</string>
<key>EnvironmentVariables</key><dict><key>PATH</key><string>{path}</string><key>GH_PROMPT_DISABLED</key><string>1</string><key>GIT_TERMINAL_PROMPT</key><string>0</string></dict>
<key>StandardOutPath</key><string>{base}/nightly.log</string>
<key>StandardErrorPath</key><string>{base}/nightly.log</string>
<key>StartCalendarInterval</key><array>{times}</array>
</dict></plist>
"#
    )
}

pub(super) fn manage(action: &str) -> Result<()> {
    let dir = data()?;
    let file = home()?
        .join("Library/LaunchAgents")
        .join(format!("{LABEL}.plist"));
    let binary = dir.join("beamcraft-test-gate");
    let domain = format!("gui/{}", capture(Command::new("/usr/bin/id").arg("-u"))?);
    let service = format!("{domain}/{LABEL}");
    let launch = || Command::new("/bin/launchctl");
    let loaded = launch()
        .args(["print", &service])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?
        .success();
    if action == "status" {
        println!("Loaded: {loaded}\nLogs: {}", dir.display());
        let log = dir.join("nightly.log");
        if log.exists() {
            println!(
                "{}",
                capture(Command::new("/usr/bin/tail").args(["-n", "30"]).arg(log))?
            );
        }
        return Ok(());
    }
    if action == "uninstall" {
        if loaded {
            capture(launch().args(["bootout", &service]))?;
        }
        if file.exists() {
            fs::remove_file(file)?;
        }
        if binary.exists() {
            fs::remove_file(binary)?;
        }
        println!(
            "Removed {LABEL}. Local results retained in {}",
            dir.display()
        );
        return Ok(());
    }
    if loaded || file.exists() {
        return fail("already installed. Run mac-recheck uninstall before replacing the agent");
    }
    let path = format!(
        "{}/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin",
        home()?.display()
    );
    // Verify the exact non-interactive PATH the LaunchAgent will have.
    let tool = |name| {
        let mut cmd = Command::new(name);
        cmd.env("PATH", &path);
        cmd
    };
    capture(tool("gh").args([
        "api",
        "repos/axisrow/BeamCraft/git/ref/heads/master",
        "--jq",
        ".object.sha",
    ]))?;
    capture(tool("git").arg("--version"))?;
    for args in [
        ["+stable", "clippy"],
        ["+1.99.1", "clippy"],
        ["+1.99.1", "fmt"],
    ] {
        capture(tool("cargo").args(args).arg("--version"))?;
    }
    let nextest = capture(tool("cargo").args(["+1.99.1", "nextest", "--version"]))?;
    if nextest.split_whitespace().nth(1) != Some(NEXTEST_VERSION) {
        return fail(format!("install cargo-nextest {NEXTEST_VERSION}"));
    }
    fs::create_dir_all(&dir)?;
    fs::create_dir_all(file.parent().ok_or("missing LaunchAgents directory")?)?;
    let config = plist(&dir, &path);
    let candidate = dir.join("agent.plist");
    fs::write(&candidate, &config)?;
    capture(Command::new("/usr/bin/plutil").arg("-lint").arg(&candidate))?;
    fs::copy(env::current_exe()?, &binary)?;
    fs::rename(candidate, &file)?;
    if let Err(e) = capture(launch().args(["bootstrap", &domain]).arg(&file)) {
        fs::remove_file(file)?;
        return Err(e);
    }
    println!("Loaded {LABEL}. Results in {}", dir.display());
    Ok(())
}

pub(super) fn clock() -> Result<String> {
    capture(Command::new("/bin/date").arg("+%Y-%m-%d %H:%M"))
}

fn eligible(time: &str, power: &str, hid: &str) -> bool {
    let Some((_, hm)) = time.split_once(' ') else {
        return false;
    };
    if !("01:00".."06:00").contains(&hm)
        || !power
            .lines()
            .next()
            .is_some_and(|s| s.contains("'AC Power'"))
    {
        return false;
    }
    hid.lines()
        .filter_map(|line| {
            let (_, value) = line.split_once("\"HIDIdleTime\" = ")?;
            value.trim().parse::<u64>().ok()
        })
        .min()
        .is_some_and(|ns| ns >= 900_000_000_000)
}

pub(super) fn ready() -> Result<bool> {
    let now = clock()?;
    let power = capture(Command::new("/usr/bin/pmset").args(["-g", "batt"]))?;
    let hid =
        capture(Command::new("/usr/sbin/ioreg").args(["-r", "-c", "IOHIDSystem", "-d", "1"]))?;
    Ok(eligible(&now, &power, &hid))
}

// The gate's existing supervisor terminates active Cargo and nextest descendants.
pub(super) fn monitor() {
    thread::spawn(|| {
        loop {
            thread::sleep(Duration::from_secs(5));
            if !matches!(ready(), Ok(true)) {
                eprintln!("mac-recheck: outside the idle AC window, stopping");
                CANCELLED.store(true, Ordering::Relaxed);
                break;
            }
        }
    });
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    #[test]
    fn only_during_idle_nights_on_ac() {
        let ac = "Now drawing from 'AC Power'";
        let idle = r#"  "HIDIdleTime" = 900000000000"#;
        for t in ["01:00", "05:59"] {
            assert!(eligible(&format!("2026-12-14 {t}"), ac, idle));
        }
        for t in ["00:59", "06:00", "11:30"] {
            assert!(!eligible(&format!("2026-12-14 {t}"), ac, idle));
        }
        assert!(!eligible(
            "2026-12-14 02:15",
            "Now drawing from 'Battery Power'",
            idle
        ));
        assert!(!eligible(
            "2026-12-14 02:15",
            ac,
            r#""HIDIdleTime" = 899999999999"#
        ));
        assert!(!eligible("2026-12-14 02:15", ac, ""));
    }

    #[test]
    fn calendar_has_only_twenty_night_slots_and_escaped_paths() {
        let config = plist(Path::new("/Users/A & B"), "/bin");
        assert_eq!(config.matches("<key>Hour</key>").count(), 20);
        assert!(config.contains("/Users/A &amp; B/beamcraft-test-gate"));
        assert!(!config.contains("RunAtLoad"));
        #[cfg(target_os = "macos")]
        {
            use std::io::Write;
            let mut lint = Command::new("/usr/bin/plutil")
                .args(["-lint", "-"])
                .stdin(Stdio::piped())
                .spawn()
                .unwrap();
            lint.stdin
                .take()
                .unwrap()
                .write_all(config.as_bytes())
                .unwrap();
            assert!(lint.wait().unwrap().success());
        }
    }
}

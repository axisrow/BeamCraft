// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! The command registry is the inventory of what the real binary dispatches.

#![allow(clippy::expect_used)]

use beamcraft_commands::registry::{Access, COMMANDS, Route};
use beamcraft_json::{Json, Limits};
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Runs `beamcraft ARGS`, killing it after a deadline so a command that waits for input or
/// serves cannot hang the suite. Returns the exit code and standard output.
fn run(args: &[&str]) -> (Option<i32>, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_beamcraft"))
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn beamcraft");
    let mut stdout = child.stdout.take().expect("stdout");
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        stdout.read_to_string(&mut text).ok();
        text
    });
    let deadline = Instant::now() + Duration::from_secs(20);
    let code = loop {
        if let Some(status) = child.try_wait().expect("wait") {
            break status.code();
        }
        assert!(Instant::now() < deadline, "{args:?} did not finish");
        std::thread::sleep(Duration::from_millis(10));
    };
    (code, reader.join().expect("reader"))
}

/// A scratch store directory: with `--store` the generic blob and revision path reaches its command
/// check, so an undispatched word answers `UNSUPPORTED_COMMAND` instead of an argument refusal.
fn scratch_store() -> String {
    let dir = std::env::temp_dir().join(format!(
        "beamcraft-registry-{}",
        crate::support::boot_nonce()
    ));
    std::fs::create_dir_all(&dir).expect("scratch store");
    dir.to_str().expect("utf-8 path").to_owned()
}

#[test]
fn an_unregistered_word_is_unsupported() {
    let store = scratch_store();
    let (code, out) = run(&["no-such-command", "--store", &store]);
    assert_eq!(code, Some(2));
    assert!(out.contains("UNSUPPORTED_COMMAND"), "{out}");
}

#[test]
fn a_command_help_answers_with_help_not_a_refusal() {
    // Finding 11: `create-plate --help` answered with a JSON INVALID_ARGUMENT refusal
    // because only the top-level `--help` printed help. A per-command help now answers
    // with the command family's own sections: exit 0, plain text.
    let (code, out) = run(&["create-plate", "--help"]);
    assert_eq!(code, Some(0));
    assert!(!out.trim_start().starts_with('{'), "{out}");
    assert!(out.contains("create-plate"), "{out}");
    let (mid_code, mid_out) = run(&["create-plate", "--thickness", "12", "--help"]);
    assert_eq!(mid_code, Some(0));
    assert!(!mid_out.trim_start().starts_with('{'), "{mid_out}");
    // A `-h` in a value position stays a value: the command refuses it as its argument.
    let (value_code, value_out) = run(&["create-plate", "--thickness", "-h"]);
    assert_ne!(value_code, Some(0));
    assert!(value_out.trim_start().starts_with('{'), "{value_out}");
}

#[test]
fn screenshot_view_help_states_the_zoom_scale() {
    // Issue 607: the help says what `--zoom` and `--pan` mean, not just that they exist.
    let (code, out) = run(&["screenshot-view", "--help"]);
    assert_eq!(code, Some(0));
    assert!(out.contains("e to the power"), "{out}");
    assert!(out.contains("-10 to 10"), "{out}");
    assert!(out.contains("+X to the right and +Y up"), "{out}");
}

#[test]
fn early_route_commands_answer_help_before_dispatch() {
    // The early-return routes (commands, session, the batch words, view export/screenshot and
    // export) used to finish before the per-command help block, so `--help` on their words
    // answered with a JSON refusal. The help check now sits above the route match, so every
    // registered word gets its family's help with exit 0.
    for word in [
        "commands",
        "session",
        "run-script",
        "batch-open",
        "batch-commit",
        "batch-abort",
        "export-view",
        "screenshot-view",
        "export-ifc",
        "ifc-guid",
    ] {
        let (code, out) = run(&[word, "--help"]);
        assert_eq!(code, Some(0), "{word}: {out}");
        assert!(!out.trim_start().starts_with('{'), "{word}: {out}");
        assert!(out.contains(word), "{word}: {out}");
    }
    // A `-h` in a value position stays a value on an early route too.
    let (value_code, value_out) = run(&["export-view", "--out", "-h"]);
    assert_ne!(value_code, Some(0));
    assert!(value_out.trim_start().starts_with('{'), "{value_out}");
}

#[test]
fn every_registered_command_is_routed_by_the_binary() {
    let store = scratch_store();
    for command in COMMANDS {
        let (code, out) = run(&[command.name, "--store", &store]);
        assert!(
            !out.contains("UNSUPPORTED_COMMAND"),
            "{} is registered but not dispatched: {out}",
            command.name
        );
        assert!(code.is_some(), "{}: no exit code", command.name);
    }
}

fn names(out: &str) -> Vec<String> {
    commands_of(out)
        .iter()
        .map(|c| {
            c.get("name")
                .and_then(Json::string)
                .expect("name")
                .to_owned()
        })
        .collect()
}

#[test]
fn commands_lists_the_registry() {
    let (code, out) = run(&["commands"]);
    assert_eq!(code, Some(0));
    assert!(out.contains("\"outcome\":\"commands_listed\""), "{out}");
    let all = names(&out);
    assert_eq!(all.len(), COMMANDS.len());
    assert!(all.iter().any(|n| n == "create-member"));

    for removed in ["show-settings", "set-settings", "list-environment"] {
        assert!(!all.iter().any(|n| n == removed), "{removed} was removed");
    }
}

#[test]
fn commands_takes_no_arguments() {
    for args in [
        &["commands", "--tier", "core"][..],
        &["commands", "--tier"],
        &["commands", "extra"],
    ] {
        let (code, out) = run(args);
        assert_eq!(code, Some(2), "{args:?}: {out}");
        assert!(out.contains("INVALID_ARGUMENT"), "{args:?}: {out}");
    }
}

#[test]
fn the_help_inventory_is_the_registry_in_order() {
    let (_, help) = run(&["--help"]);
    let line = help.lines().next().expect("inventory");
    let listed: Vec<_> = line
        .strip_prefix("BeamCraft: ")
        .expect("title")
        .split(" | ")
        .collect();
    let registered: Vec<_> = COMMANDS.iter().map(|c| c.name).collect();
    assert_eq!(listed, registered);
}

/// The `commands` array of a listing.
fn commands_of(out: &str) -> Vec<Json> {
    let json = beamcraft_json::decode(out.as_bytes(), &Limits::DEFAULT).expect("listing is json");
    json.get("commands")
        .and_then(Json::array)
        .expect("commands array")
        .to_vec()
}

fn field<'a>(json: &'a Json, key: &str) -> &'a Json {
    json.get(key).expect("field")
}

#[test]
fn the_listing_carries_access_and_parameters() {
    let (code, out) = run(&["commands"]);
    assert_eq!(code, Some(0));
    let listed = commands_of(&out);
    assert_eq!(listed.len(), COMMANDS.len());
    for (entry, command) in listed.iter().zip(COMMANDS) {
        assert_eq!(field(entry, "name").string(), Ok(command.name));
        let access = match command.access {
            Access::Read => "read",
            Access::Write => "write",
        };
        assert_eq!(
            field(entry, "access").string(),
            Ok(access),
            "{}",
            command.name
        );
        let params = field(entry, "parameters").array().expect("parameters");
        assert!(params.len() >= command.params.len(), "{}", command.name);
        for p in params {
            let name = field(p, "name").string().expect("param name");
            assert!(name.starts_with("--"), "{}: {name}", command.name);
            assert!(field(p, "required").boolean().is_ok());
        }
    }
    // A required option, an optional one, an alternative group and the common identity options.
    let weld = listed
        .iter()
        .find(|c| field(c, "name").string() == Ok("create-weld"))
        .expect("create-weld");
    let params = field(weld, "parameters").array().expect("parameters");
    let find = |name: &str| {
        params
            .iter()
            .find(|p| field(p, "name").string() == Ok(name))
            .unwrap_or_else(|| panic!("create-weld lists {name}"))
    };
    assert_eq!(field(find("--size"), "required").boolean(), Ok(true));
    assert_eq!(field(find("--path"), "required").boolean(), Ok(false));
    assert_eq!(field(find("--op-id"), "value").string(), Ok("UUID"));
    let add_hole = listed
        .iter()
        .find(|c| field(c, "name").string() == Ok("add-hole"))
        .expect("add-hole");
    let group = field(add_hole, "parameters")
        .array()
        .expect("parameters")
        .iter()
        .filter(|p| field(p, "one_of").unsigned() == Ok(1))
        .count();
    assert_eq!(group, 3);
}

#[test]
fn the_paging_and_layer_options_are_listed() {
    // Issue 921: the paging of PR 815 brought `--offset` and `--limit` to the `assemblies` and
    // `levels` adapters and D07 brought `--layer` to `edit-drafting`; the family help printed
    // all three, but no registry row was added, so `commands` and `COMMANDS.md` were silent
    // about options the binary takes.
    let (code, out) = run(&["commands"]);
    assert_eq!(code, Some(0));
    let listed = commands_of(&out);
    for (name, options) in [
        ("assemblies", &["--offset", "--limit"][..]),
        ("levels", &["--offset", "--limit"][..]),
        ("edit-drafting", &["--layer"][..]),
    ] {
        let entry = listed
            .iter()
            .find(|c| field(c, "name").string() == Ok(name))
            .unwrap_or_else(|| panic!("{name} is listed"));
        let listed_options: Vec<&str> = field(entry, "parameters")
            .array()
            .expect("parameters")
            .iter()
            .map(|p| field(p, "name").string().expect("param name"))
            .collect();
        for option in options {
            assert!(
                listed_options.contains(option),
                "{name} takes {option} but lists {listed_options:?}"
            );
        }
    }
}

/// Runs `beamcraft ARGS` in an empty scratch directory with the user configuration redirected
/// into it, so a probe can neither create files in the checkout nor touch the real settings.
fn probe(args: &[&str]) -> String {
    let dir = std::env::temp_dir().join(format!("beamcraft-registry-probe-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("probe directory");
    let output = Command::new(env!("CARGO_BIN_EXE_beamcraft"))
        .args(args)
        .current_dir(&dir)
        .env("BEAMCRAFT_CONFIG_DIR", &dir)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .expect("run beamcraft");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// These routes refuse an unrecognised option without saying that it is unknown: the blob and
/// revision path gives one generic refusal, the view queries a diagnostic code, and `commands`
/// takes a single option.
fn names_unknown_options(route: Route) -> bool {
    !matches!(route, Route::Generic | Route::View | Route::Commands)
}

/// The value a probe gives a listed option: a free `x`, except for the control options. Those
/// the dispatch seam takes with a valid value before the adapter sees the rest of the line
/// (`command_control`), so a free `x` would stop the probe at the seam and the adapter would
/// never parse the options the probe is about.
fn probe_value(option: &str) -> &'static str {
    match option {
        "--timeout-ms" => "60000",
        "--cancel-after-ms" => "120000",
        _ => "x",
    }
}

#[test]
fn an_unlisted_option_is_refused_as_unknown() {
    for command in COMMANDS.iter().filter(|c| names_unknown_options(c.route)) {
        let out = probe(&[command.name, "--no-such-option", "x"]);
        assert!(
            out.contains("unknown"),
            "{}: the unknown-option probe is not recognised: {out}",
            command.name
        );
    }
}

#[test]
fn every_listed_option_is_accepted_by_the_command() {
    let (_, listing) = run(&["commands"]);
    for entry in commands_of(&listing) {
        let name = field(&entry, "name").string().expect("name");
        let route = COMMANDS
            .iter()
            .find(|c| c.name == name)
            .map(|c| c.route)
            .expect("registered");
        if !names_unknown_options(route) {
            continue;
        }
        let params = field(&entry, "parameters").array().expect("parameters");
        let (flags, valued): (Vec<_>, Vec<_>) = params
            .iter()
            .map(|p| {
                (
                    field(p, "name").string().expect("param name"),
                    field(p, "value").string().expect("param value"),
                )
            })
            .partition(|(_, value)| value.is_empty());
        // A few at a time: some adapters cap the number of options in one call.
        for chunk in valued.chunks(6) {
            let mut args = vec![name];
            for (option, _) in chunk {
                args.extend([*option, probe_value(option)]);
            }
            let out = probe(&args);
            assert!(
                !out.contains("unknown"),
                "{name}: an option of {chunk:?} is listed but refused as unknown: {out}"
            );
        }
        // A valueless option stands alone; one that also takes `true`/`false` gets that too.
        for (option, _) in flags {
            let bare = probe(&[name, option]);
            let with_value = probe(&[name, option, "true"]);
            assert!(
                !bare.contains("unknown") || !with_value.contains("unknown"),
                "{name}: {option} is listed but refused as unknown: {bare} {with_value}"
            );
        }
    }
}

#[test]
fn a_full_documented_option_set_is_parsed_in_one_call() {
    // `main` used to truncate argv at 50 words and the plate/views adapters capped the pair
    // count below the documented option sets, so a fully documented call was refused with a
    // misleading "options come in name-value pairs" (issue 552). The widest documented sets
    // must parse in one call; whatever refuses next is not an option-parsing refusal.
    let (_, listing) = run(&["commands"]);
    for (name, documented) in [
        ("create-plate", 28),
        ("define-profile", 27),
        ("create-member", 32),
        ("update-element", 34),
        ("save-view", 46),
        ("update-view", 39),
    ] {
        let entry = commands_of(&listing)
            .into_iter()
            .find(|c| field(c, "name").string() == Ok(name))
            .unwrap_or_else(|| panic!("{name} is listed"));
        let params = field(&entry, "parameters").array().expect("parameters");
        assert!(
            params.len() >= documented,
            "{name}: only {} options documented, issue 552 pinned {documented}",
            params.len()
        );
        let (flags, valued): (Vec<_>, Vec<_>) = params
            .iter()
            .map(|p| {
                (
                    field(p, "name").string().expect("param name"),
                    field(p, "value").string().expect("param value"),
                )
            })
            .partition(|(_, value)| value.is_empty());
        let mut args = vec![name];
        for (option, _) in &valued {
            args.extend([*option, probe_value(option)]);
        }
        let out = probe(&args);
        assert!(
            !out.contains("KEY VALUE pairs")
                && !out.contains("name-value pairs")
                && !out.contains("unknown or repeated option"),
            "{name}: a fully documented set of {} options plus {flags:?} flags was refused \
             at option parsing: {out}",
            valued.len()
        );
    }
}

#[test]
fn the_reference_is_current() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/COMMANDS.md");
    let expected = beamcraft_commands::registry::reference_markdown();
    if std::env::var_os("BEAMCRAFT_BLESS").is_some() {
        std::fs::write(path, &expected).expect("write the reference");
    }
    let committed = std::fs::read_to_string(path).expect("COMMANDS.md is committed");
    // A checkout may convert line endings.
    assert!(
        committed.replace("\r\n", "\n") == expected,
        "COMMANDS.md is out of date: regenerate it with BEAMCRAFT_BLESS=1 \
         cargo test -p beamcraft-cli --test cli registry::the_reference_is_current"
    );
}

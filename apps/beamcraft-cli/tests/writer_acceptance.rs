// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Per-writer acceptance of the checks summary (issue 634, acceptance bullet 2).
//!
//! Every registered `write` command that names a model store root runs once, for real,
//! against a seeded store whose approved task is not met, and the reply the LLM reads must
//! carry the check of the revision that command produced, or `unknown` with the reason the
//! result could not be verified. A guard fails when a registered writer has neither a row
//! nor a recorded reason, so a new writer cannot appear without evidence.
//!
//! Each row runs on its own copy of the seed, so one verdict never depends on another:
//!
//! - the valid result: every line of the row exits 0, and the writer's own reply (the last
//!   line's) carries `checks` that is either a checked status bound to the head its store
//!   then has and equal to `check-model` on that head, or `unknown` with the pinned reason;
//! - the refusal: the writer's line with an unlisted option answers a typed refusal, exit 2,
//!   no `checks`, and leaves the head where it was.
//!
//! The refusal of a row of one line runs on the seed itself, before any copy is made: the
//! row's valid line succeeds on a copy of that same state, so the unlisted option is the
//! only thing that can refuse it, and the seed's head at the end speaks for all of them at
//! once. A row of several lines is refused on its own copy, after its valid lines, with
//! the head of the store it addresses probed before and after. The rows are dealt over four
//! tests with two rows at a time: one test for all of them ran close to its slow-timeout on
//! a slow runner. Every test of this file shares one seed, built once where the other tests
//! find it: a seed per test cost the gate a minute.
//!
//! The seed is the base joint of issue 559 as `task_checks.rs` builds it, with far parts for
//! the writers that need one. Two corners are not cut and both records are missing, so a
//! checked reply carries those findings unless the writer itself changed them. The approved
//! task also asks for the paint of the base plate, which the seed meets.
//!
//! The last line of a row is the writer's own. A line that names no destination of its own
//! gets `{store}`. `{store}`, `{tmp}`, `{seed}` and `{source}` are paths of the copy, the
//! other names are the seed's identities and definitions, and `{n:a.b}` is the value at
//! `a.b` of the nth earlier reply. `screenshot-view` needs the window program beside the
//! CLI, which a whole-workspace build puts there.
//!
//! More tests cover the rest of the bullet. Each row still runs on its own copy of the seed.
//! A session admits a command by its route, and a writer's own line goes through the same
//! dispatch inside a session as on the command line, so the routes below take one row of
//! each route: a row of each writer took more than a minute of the tests stage of a slow
//! runner.
//!
//! - **A writer that breaks the task is told so in its own reply.** `BREACHES` holds, per
//!   writer that can, one way to omit, misvalue or misdirect something the task requires,
//!   and the writer's reply must name what was broken: the rule, the element or attribute
//!   and the status. Every other rooted writer is in `NO_CASE` with why no case applies.
//! - **A session.** The first writer of each route a session serves answers as it does on
//!   the command line: its `checks` is bound to the head of its store, which is what the
//!   routes add, since `check-model` already matched the summary on the command line. The
//!   head is read back inside the session: a command line opens the store again, as a new
//!   process would. A route that takes no line inside a session, and the writer that meets
//!   the lease a session holds, answer their typed refusals (`NO_SESSION`, `SESSION_BUSY`).
//! - **A batch.** The first writer of each route a batch admits is drafted and answers
//!   `draft_not_evaluated`, and the commit carries a status bound to the head it published.
//!   The first writer of each refused route answers the rule of the route, and the batch
//!   writes nothing. `NO_BATCH` records the two writers whose line has no batch route here,
//!   with why.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use crate::support::{StoreFixture, at, list, process_config_dir, synthetic_steel_ifc, text};
use beamcraft_commands::batch::batchable;
use beamcraft_commands::registry::{Access, COMMANDS, Route, route};
use beamcraft_json::{Json, Limits};
use beamcraft_model::digest::Sha256;
use std::collections::{BTreeMap, VecDeque};
use std::ffi::OsStr;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use Cause::{Omission, WrongTarget, WrongValue};
use Expect::{Bound, Exempt, Unknown};

/// The values a line's placeholders name.
type Values = BTreeMap<&'static str, String>;

/// What the writer's own reply must carry.
#[derive(Clone, Copy)]
enum Expect {
    /// A checked status, bound to the revision the command produced.
    Bound,
    /// `unknown`, with the reason the result could not be verified.
    Unknown(&'static str),
    /// No one-shot reply exists; the reason says where the evidence is. The refusal still runs.
    Exempt(&'static str),
}

/// One rooted writer: its lines, the last its own, and the store that holds the revision it
/// produces.
struct Recipe {
    name: &'static str,
    /// The lines of the row, separated by ` ;; `.
    script: &'static str,
    expect: Expect,
    root: &'static str,
}

/// A writer whose revision lands in the seeded store.
const fn r(name: &'static str, script: &'static str, expect: Expect) -> Recipe {
    Recipe {
        name,
        script,
        expect,
        root: "{store}",
    }
}

/// A writer whose revision lands elsewhere: a workspace, a new project, a raw store.
const fn in_(
    name: &'static str,
    root: &'static str,
    script: &'static str,
    expect: Expect,
) -> Recipe {
    Recipe {
        name,
        script,
        expect,
        root,
    }
}

/// The lines of a script, the writer's own last.
fn script_lines(script: &'static str) -> Vec<&'static str> {
    script.split(" ;; ").collect()
}

/// The lines of a row.
fn lines(recipe: &Recipe) -> Vec<&'static str> {
    script_lines(recipe.script)
}

/// The options by which a registered command names a model store root.
const ROOT_OPTIONS: &[&str] = &["--store", "--workspace-dir", "--model-store"];

/// The options by which a line of a row names its own destination; any other line gets
/// `{store}`.
const OWN_DESTINATION: &[&str] = &["--store", "--workspace-dir", "--parent"];

/// The identities of the seed, by the last three characters of their UUIDs.
const IDENTITIES: &[(&str, &str)] = &[
    ("footing", "101"),
    ("pedestal", "102"),
    ("base", "103"),
    ("column", "104"),
    ("rib_a", "105"),
    ("rib_b", "106"),
    ("assembly", "107"),
    ("column_trim", "108"),
    ("spare", "109"),
    ("hole", "10a"),
    ("cut", "10b"),
    ("spare2", "10c"),
    ("bar_a", "10e"),
    ("bar_b", "10f"),
    ("level", "20a"),
    ("grid", "20b"),
    ("axis", "20e"),
    ("drawn", "20f"),
    ("bolts", "30b"),
    ("reference", "40a"),
    ("section", "50a"),
    ("zone", "50b"),
];

const SYNTHETIC_FASTENERS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../assets/libraries/synthetic-fasteners.usda"
);

fn id(tail: &str) -> String {
    format!("019a7bf0-0000-7000-8000-000000000{tail}")
}

/// The configured invocation of the binary; `task` binds the approved specification.
fn command<S: AsRef<OsStr>>(args: &[S], task: Option<(&Path, &str)>) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_beamcraft"));
    command.args(args);
    command.env("BEAMCRAFT_CONFIG_DIR", process_config_dir());
    if let Some((path, digest)) = task {
        command.env("BEAMCRAFT_TASK_SPEC", path);
        command.env("BEAMCRAFT_TASK_SPEC_SHA256", digest);
    } else {
        command.env_remove("BEAMCRAFT_TASK_SPEC");
        command.env_remove("BEAMCRAFT_TASK_SPEC_SHA256");
    }
    command
}

/// One real invocation of the binary.
fn cli<S: AsRef<OsStr>>(args: &[S], task: Option<(&Path, &str)>) -> (i32, Json) {
    let output = command(args, task).output().unwrap();
    (
        output.status.code().unwrap_or(3),
        beamcraft_json::decode(&output.stdout, &Limits::DEFAULT).unwrap_or(Json::Null),
    )
}

/// The seeded directory, its identities and the approved task.
struct Seed {
    dir: PathBuf,
    values: Values,
    spec: PathBuf,
    digest: String,
}

/// The base joint of the #559 sample, far parts and a second project, with the approved
/// task bound to it. The red is the sample's: two ribs without their corner cut and
/// without the records of the requirement.
fn seed(shared: &StoreFixture) -> Seed {
    let dir = shared.root.join("seed");
    fs::create_dir_all(dir.join("store")).unwrap();
    fs::create_dir_all(dir.join("source")).unwrap();
    let store = dir.join("store");
    let store = store.to_str().unwrap();
    // No task is bound while the seed is written, so its own writes run no check.
    let ok = |args: &[&str]| -> Json {
        let mut line = vec![args[0], "--store", store];
        line.extend_from_slice(&args[1..]);
        let (code, reply) = cli(&line, None);
        assert_eq!(code, 0, "{line:?}: {reply:?}");
        reply
    };
    let definition = |args: &[&str]| text(at(&ok(args), &["definition"]), "digest");
    let mut values = Values::new();
    values.insert(
        "steel",
        definition(&["define-material", "--density", "7850"]),
    );
    let opened = ok(&["open-revision"]);
    values.insert("project", text(&opened, "project_id"));
    values.insert("workspace", text(&opened, "workspace_id"));
    values.insert(
        "concrete",
        definition(&["define-material", "--density", "2400"]),
    );
    values.insert(
        "profile",
        definition(&[
            "define-profile",
            "--family",
            "i_shape",
            "--h",
            "420",
            "--b",
            "200",
            "--tw",
            "10",
            "--tf",
            "16",
            "--r",
            "0",
        ]),
    );
    values.insert(
        "rect",
        definition(&["define-profile", "--width", "100", "--height", "100"]),
    );
    for (name, tail) in IDENTITIES {
        values.insert(name, id(tail));
    }
    values.insert("lib", SYNTHETIC_FASTENERS.to_owned());
    for (name, width, start, end) in [
        ("footing", "1200", "0,0,0", "0,0,400"),
        ("pedestal", "700", "0,0,400", "0,0,600"),
    ] {
        let section = definition(&["define-profile", "--width", width, "--height", width]);
        ok(&[
            "create-member",
            "--new-id",
            &values[name],
            "--name",
            name,
            "--kind",
            "column",
            "--start",
            start,
            "--end",
            end,
            "--profile-digest",
            &section,
            "--material-digest",
            &values["concrete"],
        ]);
    }
    ok(&[
        "create-plate",
        "--new-id",
        &values["base"],
        "--name",
        "Base",
        "--width",
        "460",
        "--length",
        "460",
        "--thickness",
        "20",
        "--translation",
        "-230,-230,600",
        "--material-digest",
        &values["steel"],
    ]);
    ok(&[
        "create-member",
        "--new-id",
        &values["column"],
        "--kind",
        "column",
        "--start",
        "0,0,600",
        "--end",
        "0,0,2400",
        "--roll",
        "1.5707963267948966",
        "--profile-digest",
        &values["profile"],
        "--material-digest",
        &values["steel"],
    ]);
    ok(&[
        "cut-by-plane",
        "--id",
        &values["column"],
        "--operation-id",
        &values["column_trim"],
        "--point",
        "0,0,620",
        "--normal",
        "0,0,1",
        "--keep",
        "positive",
    ]);
    for (name, origin, orientation) in [
        (
            "rib_a",
            "0,-6,620",
            "0.7071067811865476,0,0,0.7071067811865476",
        ),
        (
            "rib_b",
            "0,6,620",
            "0,0.7071067811865476,0.7071067811865476,0",
        ),
    ] {
        ok(&[
            "create-plate",
            "--new-id",
            &values[name],
            "--contour",
            "0,0;194,0;194,194",
            "--thickness",
            "10",
            "--translation",
            origin,
            "--orientation-xyzw",
            orientation,
            "--material-digest",
            &values["steel"],
        ]);
    }
    ok(&[
        "create-assembly",
        "--new-id",
        &values["assembly"],
        "--name",
        "ColumnBase",
    ]);
    for name in ["footing", "pedestal", "base", "column", "rib_a", "rib_b"] {
        ok(&[
            "attach-to-assembly",
            "--id",
            &values[name],
            "--assembly-id",
            &values["assembly"],
        ]);
    }

    // The far parts: two bolted plates, two abutting bars, a level and two grids.
    for (name, z) in [("spare", "10000"), ("spare2", "10010")] {
        ok(&[
            "create-plate",
            "--new-id",
            &values[name],
            "--name",
            "Spare",
            "--width",
            "1000",
            "--length",
            "500",
            "--thickness",
            "10",
            "--translation",
            &format!("0,0,{z}"),
            "--material-digest",
            &values["steel"],
        ]);
    }
    for (name, start, end) in [
        ("bar_a", "20000,0,30000", "20400,0,30000"),
        ("bar_b", "20400,0,30000", "20800,0,30000"),
    ] {
        ok(&[
            "create-member",
            "--new-id",
            &values[name],
            "--name",
            "Bar",
            "--start",
            start,
            "--end",
            end,
            "--profile-digest",
            &values["rect"],
            "--material-digest",
            &values["steel"],
        ]);
    }
    ok(&[
        "add-hole",
        "--id",
        &values["spare"],
        "--hole-rect",
        "100,100,80,80",
        "--operation-id",
        &values["hole"],
    ]);
    ok(&[
        "cut-by-plane",
        "--id",
        &values["spare"],
        "--operation-id",
        &values["cut"],
        "--point",
        "400,0,10000",
        "--normal",
        "1,0,0",
        "--keep",
        "negative",
    ]);
    ok(&[
        "create-level",
        "--name",
        "L1",
        "--elevation",
        "3000",
        "--new-id",
        &values["level"],
    ]);
    ok(&[
        "create-grid",
        "--name",
        "G1",
        "--new-id",
        &values["grid"],
        "--u-expression",
        "0 3*6000",
        "--v-expression",
        "0 7500 4500",
    ]);
    ok(&[
        "create-grid",
        "--name",
        "Drawn",
        "--new-id",
        &values["drawn"],
        "--u-from",
        "1000,2000",
        "--u-to",
        "1000,10000",
        "--u-label",
        "A",
        "--u-axis-id",
        &values["axis"],
    ]);
    ok(&[
        "define-fastener",
        "--fastener-library",
        SYNTHETIC_FASTENERS,
        "--designation",
        "SYN-BOLT-12x50",
    ]);
    ok(&[
        "create-bolt-group",
        "--name",
        "G1",
        "--new-id",
        &values["bolts"],
        "--parts",
        &format!("{},{}", values["spare"], values["spare2"]),
        "--fastener-library",
        SYNTHETIC_FASTENERS,
        "--designation",
        "SYN-BOLT-12x50",
        "--point1",
        "0,250,10000",
        "--point2",
        "600,250,10000",
        "--plane-normal",
        "0,0,1",
        "--offset-start",
        "100",
        "--spacings",
        "150",
    ]);
    for name in ["paint", "note"] {
        ok(&["attribute-define", "--name", name, "--type", "text"]);
    }
    // The approved task asks for the paint of the base plate, and the seed meets it.
    ok(&[
        "attribute-set",
        "--element",
        &values["base"],
        "--name",
        "paint",
        "--value",
        "Grey",
    ]);
    let survey = |height: &str| {
        format!(
            "#usda 1.0\n(defaultPrim=\"Survey\"\nmetersPerUnit=0.001\nupAxis=\"Z\")\n\
             def Xform \"Survey\" {{ custom double original:height={height} }}\n"
        )
    };
    fs::write(dir.join("reference.usda"), survey("125")).unwrap();
    fs::write(dir.join("reference2.usda"), survey("200")).unwrap();
    ok(&[
        "attach-reference",
        "--source",
        dir.join("reference.usda").to_str().unwrap(),
        "--new-id",
        &values["reference"],
    ]);
    ok(&[
        "define-section",
        "--code",
        "S1",
        "--module",
        "steel",
        "--section-id",
        &values["section"],
        "--label",
        "S1",
    ]);
    ok(&[
        "define-zone",
        "--code",
        "Z1",
        "--zone-id",
        &values["zone"],
        "--label",
        "Z1",
    ]);

    // A second project to connect to.
    let source = dir.join("source");
    let source = source.to_str().unwrap();
    let there = |args: &[&str]| -> Json {
        let mut line = vec![args[0], "--store", source];
        line.extend_from_slice(&args[1..]);
        let (code, reply) = cli(&line, None);
        assert_eq!(code, 0, "{line:?}: {reply:?}");
        reply
    };
    there(&["define-material", "--density", "7850"]);
    let opened = there(&["open-revision"]);
    values.insert("source_project", text(&opened, "project_id"));
    values.insert("source_workspace", text(&opened, "workspace_id"));
    there(&[
        "define-section",
        "--code",
        "S1",
        "--module",
        "steel",
        "--label",
        "S1",
        "--project-id",
        &values["source_project"],
        "--workspace-id",
        &values["source_workspace"],
    ]);
    there(&[
        "create-plate",
        "--width",
        "1000",
        "--length",
        "500",
        "--thickness",
        "10",
        "--project-id",
        &values["source_project"],
        "--workspace-id",
        &values["source_workspace"],
    ]);
    values.insert(
        "source_revision",
        text(&there(&["open-revision"]), "revision_id"),
    );

    // The files the rows read: a schedule template, a steel delivery, a document of elements
    // and two blobs for the raw door.
    let file = |name: &str, body: &[u8]| fs::write(dir.join(name), body).unwrap();
    file(
        "schedule.json",
        br#"{"version":1,"columns":[{"column":"mark"}]}"#,
    );
    file("steel.ifc", synthetic_steel_ifc().as_bytes());
    file(
        "elements.json",
        br#"{"elements":[{"kind":"plate","id":"019a7bf0-0000-7000-8000-000000000a21","name":"Cleat","width_mm":100,"length_mm":100,"thickness_mm":10,"translation_mm":[7000,5000,0]}]}"#,
    );
    file(
        "hole.json",
        br#"{"elements":[{"kind":"hole","element":"019a7bf0-0000-7000-8000-000000000103","hole":{"round":{"centre_mm":[230,230],"diameter_mm":40}}}]}"#,
    );
    file("root.txt", b"#usda 1.0\n# root\n");
    file("derived.txt", b"#usda 1.0\n# derived\n");

    // The approved task: the sample's own requirements and the column-base template.
    let part = |name: &str| {
        Json::text(format!(
            "/World/Steel/Parts/PRT_{}",
            values[name].replace('-', "")
        ))
    };
    let requirement = |name: &str, attribute: &str, value: Json| {
        Json::object([
            ("type", Json::text("attribute")),
            ("path", part(name)),
            ("name", Json::text(attribute)),
            ("value", value),
        ])
    };
    let mut template: BTreeMap<String, Json> = BTreeMap::new();
    for name in [
        "footing", "pedestal", "column", "rib_a", "rib_b", "assembly",
    ] {
        template.insert(name.to_owned(), Json::text(&values[name]));
    }
    // The template names the base plate by its role.
    template.insert("base_plate".to_owned(), Json::text(&values["base"]));
    template.extend([
        ("type".to_owned(), Json::text("column_base_v1")),
        ("required_mm".to_owned(), Json::uint(10)),
        ("tolerance_mm".to_owned(), Json::uint(1)),
    ]);
    let specification = Json::object([
        ("version", Json::uint(1)),
        ("project_id", Json::text(&values["project"])),
        (
            "requirements",
            Json::Array(vec![
                requirement("base", "steel:plate:thicknessMm", Json::uint(20)),
                requirement("base", "bim:attr:paint", Json::text("Grey")),
                requirement(
                    "column",
                    "steel:cut:operationId",
                    Json::Array(vec![Json::text(&values["column_trim"])]),
                ),
            ]),
        ),
        ("template", Json::Object(template)),
    ]);
    let bytes = specification.encode(&Limits::DEFAULT).unwrap();
    let spec = dir.join("approved-task.json");
    fs::write(&spec, &bytes).unwrap();
    let digest = Sha256::digest(&bytes).unwrap().to_string();

    // The seed is red for the sample's reasons and no other.
    let (code, report) = cli(
        &["check-model", "--store", store],
        Some((spec.as_path(), &digest)),
    );
    let task = at(&report, &["task"]);
    assert_eq!(
        code,
        2,
        "{}; status {}; task {}, {}",
        brief(&report),
        word(&report, "status").unwrap_or("-"),
        word(task, "status").unwrap_or("-"),
        word(task, "reason").unwrap_or("-")
    );
    assert_eq!(
        at(&report, &["counts", "CORNER_NOT_CUT", "fail"])
            .unsigned()
            .unwrap(),
        2
    );
    let codes = |reply: &Json| sorted_codes(at(reply, &["task"]));
    assert_eq!(codes(&report), ["TASK_CORNER_RECORD_MISSING"; 2]);

    Seed {
        dir,
        values,
        spec,
        digest,
    }
}

/// The code of every task finding of a report, sorted, so two reports compare whatever
/// their order.
fn sorted_codes(task: &Json) -> Vec<String> {
    let mut codes: Vec<String> = list(task, "findings")
        .iter()
        .map(|finding| text(finding, "code"))
        .collect();
    codes.sort();
    codes
}

/// The value at a dotted path of a reply; a numeric step indexes an array.
fn at_path<'a>(json: &'a Json, path: &str) -> &'a Json {
    path.split('.')
        .filter(|step| !step.is_empty())
        .fold(json, |json, step| {
            if let Ok(index) = step.parse::<usize>() {
                &json.array().unwrap()[index]
            } else {
                json.get(step).unwrap()
            }
        })
}

fn scalar(json: &Json) -> String {
    match json {
        Json::String(text) => text.clone(),
        Json::Number(spelling) => spelling.clone(),
        Json::Bool(value) => value.to_string(),
        other => String::from_utf8_lossy(&other.encode(&Limits::DEFAULT).unwrap_or_default())
            .into_owned(),
    }
}

/// The string at a key, when the reply carries one.
fn word<'a>(json: &'a Json, key: &str) -> Option<&'a str> {
    json.get(key).ok().and_then(|value| value.string().ok())
}

fn brief(reply: &Json) -> String {
    let show = |key: &str| word(reply, key).unwrap_or("-").to_owned();
    format!(
        "{} {} {}",
        show("outcome"),
        show("code"),
        show("message").chars().take(160).collect::<String>()
    )
}

/// One token with every `{...}` resolved: `{n:a.b}` reads the nth earlier reply, any other
/// name the seed's values.
fn render(token: &str, values: &Values, replies: &[Json]) -> Result<String, String> {
    let mut out = String::new();
    let mut parts = token.split('{');
    out.push_str(parts.next().unwrap_or_default());
    for part in parts {
        let (name, tail) = part
            .split_once('}')
            .ok_or_else(|| format!("unclosed placeholder in `{token}`"))?;
        let earlier = name
            .split_once(':')
            .and_then(|(index, path)| index.parse::<usize>().ok().map(|index| (index, path)));
        let value = match earlier {
            Some((index, path)) => {
                match index.checked_sub(1).and_then(|index| replies.get(index)) {
                    Some(reply) => scalar(at_path(reply, path)),
                    None => {
                        return Err(format!("`{{{name}}}` names a reply the row has not made"));
                    }
                }
            }
            None => values
                .get(name)
                .cloned()
                .ok_or_else(|| format!("nothing is bound to `{{{name}}}`"))?,
        };
        out.push_str(&value);
        out.push_str(tail);
    }
    Ok(out)
}

/// The arguments of one line of a row: the command word first, `{store}` added when the
/// line names no destination of its own.
fn tokens(line: &str, values: &Values, replies: &[Json]) -> Result<Vec<String>, String> {
    let mut words = Vec::new();
    for token in line.split_whitespace() {
        words.push(render(token, values, replies)?);
    }
    let rooted = words[1..]
        .iter()
        .any(|candidate| OWN_DESTINATION.contains(&candidate.as_str()));
    if !rooted {
        words.extend(["--store".to_owned(), values["store"].clone()]);
    }
    Ok(words)
}

/// The head of one store as `open-revision` names it, or why it cannot be opened.
fn head(root: &str) -> String {
    let (code, opened) = cli(&["open-revision", "--store", root], None);
    if code == 0 {
        format!(
            "{} {}",
            text(&opened, "revision_id"),
            text(&opened, "manifest_digest")
        )
    } else {
        format!("unopened ({code})")
    }
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// A workspace opened on the seeded store.
const FORK: &str = "create-workspace --store {store} --workspace-dir {tmp}/w";
/// A connection to the seeded second project.
const LINK: &str = "connect-project --store {store} --source-store {source} --source-project {source_project} --source-revision {source_revision} --label Link --project-id {project} --workspace-id {workspace} --connection-id 019a7bf0-0000-7000-8000-00000000050c";
/// A named view, a filter and a preset, each in its own file.
const VIEW: &str = "save-view --file {tmp}/views.json --name Front --parallel xy";
const FILTER: &str = "save-view-filter --file {tmp}/views.json --name F1";
const PRESET: &str = "define-preset --file {tmp}/presets.json --name P1";
/// The second line of the drawn grid.
const CROSSED: &str = "draw-grid-line --id {drawn} --family v --label B --from 0,0 --to 9000,0 --new-axis-id 019a7bf0-0000-7000-8000-000000000210";

/// Where the revision of a row lands when not in the seeded store.
const WORKSPACE: &str = "{tmp}/w";
const RAW_STORE: &str = "{tmp}/raw";

/// A reply that names no revision.
const NO_REVISION: Expect = Unknown("does not identify its revision");
/// A drawing document's revision, which the model store does not hold.
const OTHER_STORE: Expect = Unknown("does not match the opened snapshot");

/// One row per rooted writer, in the order the registry lists them. A row's lines are
/// separated by ` ;; ` and the last is the writer's own.
#[rustfmt::skip]
const RECIPES: &[Recipe] = &[
    // Blobs and raw revisions: the raw door commits two blobs as a new store's first revision.
    r("put-blob", "put-blob --file {seed}/root.txt", NO_REVISION),
    in_("commit-revision", RAW_STORE,
        "put-blob --store {tmp}/raw --file {seed}/root.txt ;; \
         put-blob --store {tmp}/raw --file {seed}/derived.txt ;; \
         commit-revision --store {tmp}/raw --project-id 019a7bf0-0000-7000-8000-000000000b01 --workspace-id 019a7bf0-0000-7000-8000-000000000b02 \
         --revision-id 019a7bf0-0000-7000-8000-000000000b03 --op-id 019a7bf0-0000-7000-8000-000000000b04 --generation 7 --base none \
         --schema {1:digest} --root-layer root.usda --layers authored:root.usda:{1:digest},derived:derived.usda:{2:digest}",
        Unknown("invalid layer bytes or manifest")),
    r("recover-revision", "recover-revision --min-age-secs 0", Bound),
    // Plates, holes, definitions and members.
    r("create-plate", "create-plate --thickness 10 --width 100 --length 100 --name Small --translation 5000,5000,0 --material-digest {steel}", Bound),
    r("create-lofted-plate", "create-lofted-plate --start 0,0,20000;500,0,20000;500,300,20000 --end 0,0,20010;500,0,20010;500,300,20010 --name Loft --material-digest {steel}", Bound),
    r("add-hole", "add-hole --id {spare} --hole-round 300,250,30 --operation-id 019a7bf0-0000-7000-8000-00000000070a", Bound),
    r("update-hole", "update-hole --id {spare} --operation-id {hole} --hole-rect 120,120,60,60", Bound),
    r("remove-hole", "remove-hole --id {spare} --operation-id {hole}", Bound),
    r("define-material", "define-material --density 7850 --grade S355 --name S355", Bound),
    r("define-profile", "define-profile --width 300 --height 300", Bound),
    r("define-fastener", "define-fastener --fastener-library {lib} --designation SYN-BOLT-12x50", Bound),
    r("create-member", "create-member --new-id 019a7bf0-0000-7000-8000-000000000811 --name Beam --kind beam --start 20000,5000,0 --end 24000,5000,0 --profile-digest {rect} --material-digest {steel}", Bound),
    r("create-polybeam", "create-polybeam --points 20000,6000,0;21000,6000,0;21000,7000,0 --profile-digest {rect} --material-digest {steel} --name Poly", Bound),
    r("create-curved-beam", "create-curved-beam --start 20000,8000,0 --end 24000,8000,0 --radius 6000 --normal 0,0,1 --profile-digest {rect} --material-digest {steel} --name Arc", Bound),
    // Edits and cuts on the spare plates, which have their corner at the translation.
    r("update-element", "update-element --id {spare} --name Renamed", Bound),
    r("move-plate-vertex", "move-plate-vertex --id {spare} --vertex 0 --to -480,-230", Bound),
    r("move-plate-edge", "move-plate-edge --id {spare} --edge 0 --delta 5,0", Bound),
    r("insert-plate-vertex", "insert-plate-vertex --id {spare} --edge 0 --point 0,-250", Bound),
    r("delete-plate-vertex", "delete-plate-vertex --id {spare} --vertex 1", Bound),
    r("set-plate-corner", "set-plate-corner --id {spare} --vertex 0 --corner chamfer:10", Bound),
    r("cut-by-plane", "cut-by-plane --id {spare2} --operation-id 019a7bf0-0000-7000-8000-00000000070b --point 400,0,10010 --normal 1,0,0 --keep negative", Bound),
    r("update-cut", "update-cut --id {spare} --operation-id {cut} --point 300,0,10000 --normal 1,0,0 --keep negative", Bound),
    r("remove-cut", "remove-cut --id {spare} --operation-id {cut}", Bound),
    r("cut-by-line", "cut-by-line --id {spare2} --operation-id 019a7bf0-0000-7000-8000-00000000070c --point-a 500,-100,10010 --point-b 500,600,10010 --axis 0,0,1 --keep positive", Bound),
    r("cut-by-polygon", "cut-by-polygon --id {spare2} --operation-id 019a7bf0-0000-7000-8000-00000000070d --polygon 100,100;100,200;200,200;200,100", Bound),
    // A part cut needs a tool whose band reaches past both faces of the target.
    r("cut-by-part", "create-plate --new-id 019a7bf0-0000-7000-8000-00000000080b --width 200 --length 200 --thickness 40 --translation 400,100,9995 --material-digest {steel} ;; \
                      cut-by-part --id {spare2} --operation-id 019a7bf0-0000-7000-8000-00000000070e --tool 019a7bf0-0000-7000-8000-00000000080b", Bound),
    // A fit trims flush with the tool face nearest the target's midpoint; a fit to a line
    // keeps that side, so the line misses the midpoint. The web has its corner at the
    // translation.
    r("fit-end-to-part", "create-plate --new-id 019a7bf0-0000-7000-8000-00000000080a --name Web --width 1000 --length 500 --thickness 10 --translation 0,30000,0 --material-digest {steel} ;; \
         create-plate --new-id 019a7bf0-0000-7000-8000-00000000080b --name Tool --width 200 --length 200 --thickness 20 --translation 100,30100,5 --material-digest {steel} ;; \
         fit-end-to-part --id 019a7bf0-0000-7000-8000-00000000080a --operation-id 019a7bf0-0000-7000-8000-00000000080c --tool 019a7bf0-0000-7000-8000-00000000080b", Bound),
    r("fit-end-to-line", "create-plate --new-id 019a7bf0-0000-7000-8000-00000000080a --name Web --width 1000 --length 500 --thickness 10 --translation 0,30000,0 --material-digest {steel} ;; \
         fit-end-to-line --id 019a7bf0-0000-7000-8000-00000000080a --operation-id 019a7bf0-0000-7000-8000-00000000080d --point-a 700,29900,0 --point-b 700,30600,0 --axis 0,0,1", Bound),
    r("chamfer-part", "chamfer-part --id {spare} --operation-id 019a7bf0-0000-7000-8000-000000000710 --vertex-index 0 --first-distance 20 --second-distance 20", Bound),
    r("chamfer-edge", "chamfer-edge --id {spare2} --operation-id 019a7bf0-0000-7000-8000-000000000716 --from 200,0,10 --to 800,0,10 --distance-x 3", Bound),
    r("update-chamfer", "chamfer-edge --id {spare2} --operation-id 019a7bf0-0000-7000-8000-000000000716 --from 200,0,10 --to 800,0,10 --distance-x 3 ;; \
         update-chamfer --id {spare2} --operation-id 019a7bf0-0000-7000-8000-000000000716 --from 200,0,10 --to 800,0,10 --distance-x 5", Bound),
    r("split-part", "split-part --id {spare2} --new-id 019a7bf0-0000-7000-8000-000000000711 --new-name Half --operation-id 019a7bf0-0000-7000-8000-000000000712 --point 500,250,10010 --normal 1,0,0 --keep positive", Bound),
    r("combine-parts", "combine-parts --survivor {bar_a} --consumed {bar_b} --operation-id 019a7bf0-0000-7000-8000-000000000713", Bound),
    // A bolt group pins its plates against folding, so the fold gets a blank of its own,
    // and a directional pass cuts the folded plate. The bend line is in the plate's own
    // coordinates.
    r("bend-plate", "create-plate --new-id 019a7bf0-0000-7000-8000-00000000080d --name Folded --width 1000 --length 2000 --thickness 2 --translation 0,30000,0 --material-digest {steel} ;; \
         bend-plate --id 019a7bf0-0000-7000-8000-00000000080d --operation-id 019a7bf0-0000-7000-8000-000000000714 --kind fold --point-a 0,1000,0 --point-b 1000,1000,0 --radius 8 --angle-rad 1.5707963267948966", Bound),
    r("cut-by-pass", "create-plate --new-id 019a7bf0-0000-7000-8000-00000000080d --name Folded --width 1000 --length 2000 --thickness 2 --translation 0,30000,0 --material-digest {steel} ;; \
         bend-plate --id 019a7bf0-0000-7000-8000-00000000080d --operation-id 019a7bf0-0000-7000-8000-000000000714 --kind fold --point-a 0,1000,0 --point-b 1000,1000,0 --radius 8 --angle-rad 1.5707963267948966 ;; \
         cut-by-pass --id 019a7bf0-0000-7000-8000-00000000080d --operation-id 019a7bf0-0000-7000-8000-000000000715 --point 500,500,1 --direction 0,0,-1 --depth 4 --diameter 22", Bound),
    // Delete, copies and arrays.
    r("delete-element", "delete-element --id {rib_b}", Bound),
    r("copy-element", "copy-element --id {spare} --offset 2000,0,0", Bound),
    r("transform-elements", "transform-elements --id {spare} --rotate-about 0,0,0 --rotate-axis 0,0,1 --rotate-angle 0.5", Bound),
    r("copy-instance", "copy-instance --id {spare} --offset 2000,0,0", Bound),
    r("array-linear", "array-linear --id {spare} --direction 0,1,0 --distances 3*1000", Bound),
    r("array-polar", "array-polar --id {spare} --count 3 --point 0,0,10000 --axis 0,0,1 --angle 1.5707963267948966", Bound),
    // Workspaces: a workspace is a store of its own, bound to the published one. A fork
    // with one drafted edit is the state the workspace commands need.
    in_("create-workspace", WORKSPACE, FORK, Bound),
    r("publish-workspace", "create-workspace --store {store} --workspace-dir {tmp}/w ;; \
         update-element --store {tmp}/w --id {base} --name Renamed ;; \
         publish-workspace --store {store} --workspace-dir {tmp}/w", Bound),
    in_("resolve-workspace", WORKSPACE, "create-workspace --store {store} --workspace-dir {tmp}/w ;; \
         update-element --store {tmp}/w --id {base} --name Renamed ;; \
         resolve-workspace --workspace-dir {tmp}/w --op-id 019a7bf0-0000-7000-8000-000000000902 --discard {2:revision.manifest.op_id} \
         --expected-draft {2:revision.revision_id}", Bound),
    r("undo-revision", "undo-revision", Bound),
    r("redo-revision", "undo-revision ;; redo-revision", Bound),
    in_("undo-workspace", WORKSPACE, "create-workspace --store {store} --workspace-dir {tmp}/w ;; \
         update-element --store {tmp}/w --id {base} --name Renamed ;; \
         undo-workspace --workspace-dir {tmp}/w", Bound),
    in_("redo-workspace", WORKSPACE, "create-workspace --store {store} --workspace-dir {tmp}/w ;; \
         update-element --store {tmp}/w --id {base} --name Renamed ;; \
         undo-workspace --workspace-dir {tmp}/w ;; redo-workspace --workspace-dir {tmp}/w", Bound),
    in_("rebase-workspace", WORKSPACE, "create-workspace --store {store} --workspace-dir {tmp}/w ;; \
         update-element --store {tmp}/w --id {base} --name Local ;; \
         update-element --id {rib_a} --name Remote ;; \
         rebase-workspace --store {store} --workspace-dir {tmp}/w --op-id 019a7bf0-0000-7000-8000-000000000901 --expected-head {3:revision.revision_id} \
         --expected-draft {2:revision.revision_id}", Bound),
    in_("compensate-workspace", WORKSPACE, "create-workspace --store {store} --workspace-dir {tmp}/w ;; \
         update-element --store {tmp}/w --id {base} --thickness 12 ;; \
         publish-workspace --store {store} --workspace-dir {tmp}/w ;; \
         compensate-workspace --store {store} --workspace-dir {tmp}/w --target-revision {3:revision.revision_id} \
         --op-id 019a7bf0-0000-7000-8000-000000000903 --expected-head {3:revision.revision_id}", Bound),
    // References, assemblies, welds and bolts.
    r("attach-reference", "attach-reference --source {seed}/reference.usda --new-id 019a7bf0-0000-7000-8000-000000000a01", Bound),
    r("move-reference", "move-reference --id {reference} --translation 100,0,0", Bound),
    // The pinned bytes are refused, so the update takes the other reference file.
    r("update-reference", "update-reference --id {reference} --source {seed}/reference2.usda", Bound),
    r("correct-reference-units", "correct-reference-units --id {reference} --meters-per-unit 0.001 --up-axis Z", Bound),
    r("create-assembly", "create-assembly --name Bracing", Bound),
    r("attach-to-assembly", "attach-to-assembly --id {spare} --assembly-id {assembly}", Bound),
    r("detach-from-assembly", "detach-from-assembly --id {pedestal}", Bound),
    r("set-main-part", "set-main-part --id {base} --assembly-id {assembly}", Bound),
    r("rename-assembly", "rename-assembly --id {assembly} --name Portal", Bound),
    r("set-assembly-series", "set-assembly-series --id {assembly} --series FR:1", Bound),
    r("explode-assembly", "explode-assembly --id {assembly}", Bound),
    r("create-weld", "create-weld --name W1 --main {base} --secondary {column} --size 6 --location workshop --side both --new-id 019a7bf0-0000-7000-8000-00000000030a", Bound),
    r("update-weld", "create-weld --name W1 --main {base} --secondary {column} --size 6 --location workshop --side both --new-id 019a7bf0-0000-7000-8000-00000000030a ;; \
         update-weld --target 019a7bf0-0000-7000-8000-00000000030a --size 8", Bound),
    // A second row of bolts, clear of the seeded one.
    r("create-bolt-group", "create-bolt-group --name G2 --new-id 019a7bf0-0000-7000-8000-00000000030c --parts {spare},{spare2} \
         --fastener-library {lib} --designation SYN-BOLT-12x50 --point1 0,50,10000 --point2 600,50,10000 \
         --plane-normal 0,0,1 --offset-start 100 --spacings 150", Bound),
    r("update-bolt-group", "update-bolt-group --target {bolts} --name G1b", Bound),
    // An end plate of its own owner on a column of its own, clear of the seeded joint: the plate
    // reaches 90 beyond a 420 beam on both sides, with seven stations at 60. The edit takes both
    // extensions to 150, which is eight intervals.
    r("update-end-plate",
      "create-member --new-id 019a7bf0-0000-7000-8000-000000000c01 --name EColumn --kind column --start 40000,0,0 --end 40000,0,2000 --profile-digest {profile} --material-digest {steel} ;; \
       create-member --new-id 019a7bf0-0000-7000-8000-000000000c02 --name EBeam --kind beam --start 40000,226,1000 --end 40000,1226,1000 --profile-digest {profile} --material-digest {steel} ;; \
       create-plate --new-id 019a7bf0-0000-7000-8000-000000000c03 --name EPlate --width 210 --length 600 --thickness 16 --plane 39895,226,700,1,0,0,0,0,1 --material-digest {steel} ;; \
       create-weld --new-id 019a7bf0-0000-7000-8000-000000000c04 --name W9 --main 019a7bf0-0000-7000-8000-000000000c02 --secondary 019a7bf0-0000-7000-8000-000000000c03 --size 5 --location workshop --side arrow --path contact --all-around true --assemble auto ;; \
       create-bolt-group --new-id 019a7bf0-0000-7000-8000-000000000c05 --name G9 --parts 019a7bf0-0000-7000-8000-000000000c01,019a7bf0-0000-7000-8000-000000000c03 --fastener-library {lib} --designation SYN-BOLT-12x50 --point1 40000,226,700 --point2 40000,226,1300 --plane-normal 0,1,0 --offset-start 120 --count 7 --offset-end 120 --row-spacings 100 --cut-depth 80 ;; \
       record-create --new-id 019a7bf0-0000-7000-8000-000000000c06 --kind end_plate_v1 --name EP9 --scope 019a7bf0-0000-7000-8000-000000000c01,019a7bf0-0000-7000-8000-000000000c02,019a7bf0-0000-7000-8000-000000000c03,019a7bf0-0000-7000-8000-000000000c04,019a7bf0-0000-7000-8000-000000000c05 ;; \
       update-end-plate --target 019a7bf0-0000-7000-8000-000000000c06 --extension-above 150 --extension-below 150", Bound),
    // Levels, project descriptor, registries and connections.
    r("create-level", "create-level --name L2 --elevation 6000 --new-id 019a7bf0-0000-7000-8000-00000000020c", Bound),
    r("create-levels", "create-levels --elevations 9000,12000", Bound),
    r("update-level", "update-level --id {level} --name L1a", Bound),
    r("set-project-metadata", "set-project-metadata --code 2401-DEMO --name Demo", Bound),
    r("define-section", "define-section --code S2 --module steel --section-id 019a7bf0-0000-7000-8000-00000000050d --label S2", Bound),
    r("define-zone", "define-zone --code Z2 --zone-id 019a7bf0-0000-7000-8000-00000000050e --label Z2", Bound),
    r("connect-project", LINK, Bound),
    r("update-connection", "connect-project --store {store} --source-store {source} --source-project {source_project} \
         --source-revision {source_revision} --label Link --project-id {project} --workspace-id {workspace} \
         --connection-id 019a7bf0-0000-7000-8000-00000000050c ;; \
         update-connection --store {store} --connection 019a7bf0-0000-7000-8000-00000000050c --expected-revision {source_revision} \
         --source-store {source} --source-project {source_project} --source-revision {source_revision}", Bound),
    r("remove-connection", "connect-project --store {store} --source-store {source} --source-project {source_project} \
         --source-revision {source_revision} --label Link --project-id {project} --workspace-id {workspace} \
         --connection-id 019a7bf0-0000-7000-8000-00000000050c ;; \
         remove-connection --connection 019a7bf0-0000-7000-8000-00000000050c", Bound),
    // User attributes.
    r("attribute-define", "attribute-define --name colour --type choice --options red,green", Bound),
    r("attribute-undefine", "attribute-undefine --name note", Bound),
    // User attributes. The base plate's paint is something the task requires, so the
    // valid rows write a spare plate; the breaches change the base plate's.
    r("attribute-set", "attribute-set --element {spare} --name paint --value Grey", Bound),
    r("attribute-clear", "attribute-set --element {spare} --name paint --value Grey ;; attribute-clear --element {spare} --name paint", Bound),
    // Grids and construction: a regular grid's lines come from its expression, so the
    // edits address the drawn one; a grid keeps at least one line, and only a member
    // binds to a grid.
    r("create-grid", "create-grid --name Drawn2 --new-id 019a7bf0-0000-7000-8000-00000000020d --u-from 2000,2000 --u-to 2000,10000 --u-label B --u-axis-id 019a7bf0-0000-7000-8000-000000000211", Bound),
    r("update-grid", "update-grid --id {grid} --name G1a", Bound),
    r("draw-grid-line", CROSSED, Bound),
    r("reshape-grid-line", "reshape-grid-line --id {drawn} --axis-id {axis} --from 1000,2000 --to 1000,12000", Bound),
    r("remove-grid-line", "draw-grid-line --id {drawn} --family v --label B --from 0,0 --to 9000,0 --new-axis-id 019a7bf0-0000-7000-8000-000000000210 ;; \
         remove-grid-line --id {drawn} --axis-id 019a7bf0-0000-7000-8000-000000000210", Bound),
    r("relabel-grid-line", "relabel-grid-line --id {drawn} --axis-id {axis} --label X", Bound),
    r("bind-grid", "bind-grid --id {bar_a} --grid {grid}", Bound),
    r("unbind-grid", "bind-grid --id {bar_a} --grid {grid} ;; unbind-grid --id {bar_a}", Bound),
    r("create-construction", "create-construction --name P1 --kind point --a 0,0,0 --new-id 019a7bf0-0000-7000-8000-00000000060b", Bound),
    // Export, import and numbering. The import is the rooted form: the delivery lands in
    // the seeded store as one more revision.
    r("export-ifc", "export-ifc --out {tmp}/out.ifc", Bound),
    r("import-ifc", "import-ifc --source {seed}/steel.ifc", Bound),
    r("import-elements", "import-elements --file {seed}/elements.json --store {store}", Bound),
    r("approve-numbering", "preview-numbering ;; approve-numbering --preview-token {1:preview_token}", Bound),
    // Changesets: a package's revision exists only once it is applied, and it is applied
    // for the actor who claimed the workspace.
    in_("create-changeset", WORKSPACE, "create-workspace --store {store} --workspace-dir {tmp}/w --user-id 019a7bf0-0000-7000-8000-0000000009a1 ;; \
         update-element --store {tmp}/w --id {base} --name Renamed ;; \
         create-changeset --store {store} --workspace-dir {tmp}/w", Unknown("unavailable in this store")),
    r("apply-changeset", "create-workspace --store {store} --workspace-dir {tmp}/w --user-id 019a7bf0-0000-7000-8000-0000000009a1 ;; \
         update-element --store {tmp}/w --id {base} --name Renamed ;; \
         create-changeset --store {store} --workspace-dir {tmp}/w ;; \
         apply-changeset --store {store} --workspace-dir {tmp}/w --changeset {3:changeset.digest} \
         --actor-id 019a7bf0-0000-7000-8000-0000000009a1", Bound),
    // The coordinator answers its clients, not this process, so only its refusal runs.
    r("serve-coordinator", "serve-coordinator --store {store} --workspaces-root {tmp}/ws --client 019a7bf0-0000-7000-8000-00000000c001:{tmp}/token --max-requests 1",
        Exempt("a serving mode: it listens, answers each client request and exits after --max-requests, so it has no one-shot reply. tests/coordinator.rs and tests/coordinator_rebase.rs drive it")),
    // Named views, filters, folders and presets write files, not revisions.
    r("save-view", VIEW, NO_REVISION),
    r("update-view", "save-view --file {tmp}/views.json --name Front --parallel xy ;; \
         update-view --file {tmp}/views.json --view Front --name Back", NO_REVISION),
    r("remove-view", "save-view --file {tmp}/views.json --name Front --parallel xy ;; \
         remove-view --file {tmp}/views.json --view Front", NO_REVISION),
    r("save-view-filter", FILTER, NO_REVISION),
    r("remove-view-filter", "save-view-filter --file {tmp}/views.json --name F1 ;; \
         remove-view-filter --file {tmp}/views.json --name F1", NO_REVISION),
    r("rename-view-folder", "save-view --file {tmp}/views.json --name Front --folder A --parallel xy ;; \
         rename-view-folder --file {tmp}/views.json --from A --to B", NO_REVISION),
    r("remove-view-folder", "save-view --file {tmp}/views.json --name Front --folder A --parallel xy ;; \
         remove-view-folder --file {tmp}/views.json --name A", NO_REVISION),
    r("define-preset", PRESET, NO_REVISION),
    r("remove-preset", "define-preset --file {tmp}/presets.json --name P1 ;; \
         remove-preset --file {tmp}/presets.json --name P1", NO_REVISION),
    r("apply-preset", "save-view --file {tmp}/views.json --name Front --parallel xy ;; \
         define-preset --file {tmp}/presets.json --name P1 ;; \
         apply-preset --file {tmp}/presets.json --views-file {tmp}/views.json --preset P1 --view Front", NO_REVISION),
    // Annotation, record and history. An anchor is a feature id; a compaction is confirmed
    // by a second call that follows a dry run.
    r("annotation-create", "annotation-create --name M1 --kind leader --new-id 019a7bf0-0000-7000-8000-00000000060a --anchor fid1:{base}:plate:v.x1.y1.z1 --text Note --end 100,100,100", Bound),
    r("record-create", "record-create --new-id 019a7bf0-0000-7000-8000-00000000060c --kind joint_intent --name Intent --scope {base},{column}", Bound),
    // An owned rib of its own, far from the seeded parts: an end plate bound to its owner, its
    // haunch bound to the owner as a rib, then the owner edit of the haunch.
    r("edit-rib", "create-member --new-id 019a7bf0-0000-7000-8000-000000966d01 --name C9 --kind column --start 60000,0,0 --end 60000,0,3000 --profile-digest {profile} --material-digest {steel} ;; \
         create-member --new-id 019a7bf0-0000-7000-8000-000000966d02 --name B9 --kind beam --start 60000,222,1500 --end 60000,4000,1500 --profile-digest {profile} --material-digest {steel} ;; \
         create-plate --new-id 019a7bf0-0000-7000-8000-000000966d03 --name EP9 --width 180 --length 300 --thickness 12 --plane 59910,222,1350,1,0,0,0,0,1 --material-digest {steel} ;; \
         create-weld --name W9 --main 019a7bf0-0000-7000-8000-000000966d02 --secondary 019a7bf0-0000-7000-8000-000000966d03 --size 5 --location workshop --side arrow --type fillet --path contact --all-around true --new-id 019a7bf0-0000-7000-8000-000000966d04 ;; \
         create-bolt-group --name G9 --new-id 019a7bf0-0000-7000-8000-000000966d05 --parts 019a7bf0-0000-7000-8000-000000966d01,019a7bf0-0000-7000-8000-000000966d03 --fastener-library {lib} --designation SYN-BOLT-12x50 --point1 60000,222,1350 --point2 60000,222,1650 --plane-normal 0,1,0 --offset-start 40 --count 2 --pitch 220 --row-spacings 130 --cut-depth 80 ;; \
         record-create --name EP9 --kind end_plate_v1 --scope 019a7bf0-0000-7000-8000-000000966d01,019a7bf0-0000-7000-8000-000000966d02,019a7bf0-0000-7000-8000-000000966d03,019a7bf0-0000-7000-8000-000000966d04,019a7bf0-0000-7000-8000-000000966d05 --new-id 019a7bf0-0000-7000-8000-000000966d06 ;; \
         create-plate --new-id 019a7bf0-0000-7000-8000-000000966d07 --name H9 --contour 0,0;650,0;0,300 --thickness 12 --plane 60006,222,1290,0,1,0,0,0,-1 --material-digest {steel} ;; \
         create-weld --name HW9 --main 019a7bf0-0000-7000-8000-000000966d02 --secondary 019a7bf0-0000-7000-8000-000000966d07 --size 5 --location workshop --side arrow --type fillet --path contact --all-around true --new-id 019a7bf0-0000-7000-8000-000000966d08 ;; \
         record-create --name H9 --kind rib_v1 --scope 019a7bf0-0000-7000-8000-000000966d06,019a7bf0-0000-7000-8000-000000966d07,019a7bf0-0000-7000-8000-000000966d08 --new-id 019a7bf0-0000-7000-8000-000000966d09 ;; \
         edit-rib --target 019a7bf0-0000-7000-8000-000000966d09 --length 700", Bound),
    r("compact-history", "compact-history --keep-head --dry-run ;; compact-history --keep-head --yes --no-backup --no-workspaces", NO_REVISION),
    // View exports, BOM, schedules and drawings. The window program renders the PNG, and
    // a drawing's revision belongs to its document. Every drawing anchors the section of
    // the first bar.
    r("export-view", "export-view --out {tmp}/view.bin", Bound),
    r("screenshot-view", "screenshot-view --out {tmp}/view.png", NO_REVISION),
    r("export-bom", "export-bom --out {tmp}/bom.csv", Bound),
    r("schedule-export", "schedule-define --name S1 --template {seed}/schedule.json ;; schedule-export --out {tmp}/schedule.csv --schedule S1", Bound),
    r("schedule-define", "schedule-define --name S1 --template {seed}/schedule.json", Bound),
    r("schedule-undefine", "schedule-define --name S1 --template {seed}/schedule.json ;; schedule-undefine --name S1", Bound),
    r("preview-drawing", "preview-drawing --drawing-id 019a7bf0-0000-7000-8000-000000000a04 --view-id 019a7bf0-0000-7000-8000-000000000a05 \
         --dimension-id 019a7bf0-0000-7000-8000-000000000a06 --id {bar_a} --anchor-a fid1:{bar_a}:member:v.x0.y0.z0 \
         --anchor-b fid1:{bar_a}:member:v.x0.y0.z1", NO_REVISION),
    r("create-drawing", "create-drawing --document-dir {tmp}/doc --op-id 019a7bf0-0000-7000-8000-000000000a01 \
         --revision-id 019a7bf0-0000-7000-8000-000000000a02 --actor-id 019a7bf0-0000-7000-8000-000000000a03 \
         --drawing-id 019a7bf0-0000-7000-8000-000000000a04 --view-id 019a7bf0-0000-7000-8000-000000000a05 \
         --dimension-id 019a7bf0-0000-7000-8000-000000000a06 --id {bar_a} --anchor-a fid1:{bar_a}:member:v.x0.y0.z0 \
         --anchor-b fid1:{bar_a}:member:v.x0.y0.z1", OTHER_STORE),
    r("refresh-drawing", "create-drawing --document-dir {tmp}/doc --op-id 019a7bf0-0000-7000-8000-000000000a01 \
         --revision-id 019a7bf0-0000-7000-8000-000000000a02 --actor-id 019a7bf0-0000-7000-8000-000000000a03 \
         --drawing-id 019a7bf0-0000-7000-8000-000000000a04 --view-id 019a7bf0-0000-7000-8000-000000000a05 \
         --dimension-id 019a7bf0-0000-7000-8000-000000000a06 --id {bar_a} --anchor-a fid1:{bar_a}:member:v.x0.y0.z0 \
         --anchor-b fid1:{bar_a}:member:v.x0.y0.z1 ;; \
         refresh-drawing --document-dir {tmp}/doc --expected-head {1:revision_id} --op-id 019a7bf0-0000-7000-8000-000000000a07 \
         --revision-id 019a7bf0-0000-7000-8000-000000000a08 --actor-id 019a7bf0-0000-7000-8000-000000000a03 \
         --drawing-id 019a7bf0-0000-7000-8000-000000000a04 --view-id 019a7bf0-0000-7000-8000-000000000a05 \
         --dimension-id 019a7bf0-0000-7000-8000-000000000a06 --id {bar_a} --anchor-a fid1:{bar_a}:member:v.x0.y0.z0 \
         --anchor-b fid1:{bar_a}:member:v.x0.y0.z1", OTHER_STORE),
    // The script mode: each line's reply carries its own checks.
    r("run-script", "run-script --store {store} --file {seed}/script.json", Bound),
];

/// The registered writers that name no model store root, and why each has no row. Every
/// registered `write` command is in exactly one of this list and `RECIPES`.
const UNROOTED: &[(&str, &str)] = &[
    (
        "add-library",
        "adds a profile to a library file; no model store is read or written",
    ),
    (
        "ifc-convert",
        "converts a received IFC file into USD; no model store is involved",
    ),
    (
        "publish-changeset",
        "a coordinator client: it sends a package over the network, and serve-coordinator \
         answers each request (tests/coordinator.rs, tests/coordinator_rebase.rs)",
    ),
    (
        "coordinator-compensate",
        "a coordinator client: it asks the server to compensate, and serve-coordinator \
         answers the request (tests/coordinator.rs, tests/coordinator_rebase.rs)",
    ),
    (
        "coordinator-rebase",
        "a coordinator client: it asks the server to rebase, and serve-coordinator answers \
         the request (tests/coordinator.rs, tests/coordinator_rebase.rs)",
    ),
    (
        "batch-commit",
        "a word of a running session, with no process of its own (tests/session.rs and \
         task_checks.rs drive it)",
    ),
    (
        "create-project",
        "creates a project rather than changing one: no store exists before it, and the \
         approved task names another project",
    ),
    (
        "edit-drafting",
        "edits a drawing document by --document-dir; a document is not a model store. Its \
         store-taking commands create-drawing and refresh-drawing have rows",
    ),
    (
        "edit-views",
        "edits a drawing document by --document-dir; a document is not a model store. Its \
         store-taking commands create-drawing and refresh-drawing have rows",
    ),
    (
        "edit-sheet",
        "edits a drawing document by --document-dir; a document is not a model store. Its \
         store-taking commands create-drawing and refresh-drawing have rows",
    ),
    (
        "publish-drawing",
        "publishes a version of a drawing document by --document-dir; a document is not a \
         model store. Its store-taking commands create-drawing and refresh-drawing have rows",
    ),
    (
        "export-drawing",
        "renders a published drawing document to SVG or PDF; no model store is written",
    ),
    (
        "print-drawing",
        "prints a published drawing document; no model store is written",
    ),
];

/// One row on its own copy of the seed: the valid result, its verdict and, for a row of
/// several lines, the refusal. Such a row is refused here, on the same copy, because only
/// here does the state its setup lines create exist; a row of one line is refused on the
/// seed before any copy is made.
fn exercise(seed: &Seed, index: usize, recipe: &Recipe) -> Result<(), String> {
    let (scratch, values) = fork(seed, &format!("r{index}"));
    // A script line names its store, so the script row reads one written for this copy.
    let script = Json::Array(vec![Json::Array(
        [
            "update-element",
            "--store",
            values["store"].as_str(),
            "--id",
            values["rib_a"].as_str(),
            "--name",
            "Scripted",
        ]
        .iter()
        .map(|token| Json::text(*token))
        .collect(),
    )]);
    fs::write(
        scratch.join("script.json"),
        script.encode(&Limits::DEFAULT).unwrap(),
    )
    .unwrap();
    let task = Some((seed.spec.as_path(), seed.digest.as_str()));
    let lines = lines(recipe);
    let own = lines[lines.len() - 1];
    let mut replies = Vec::new();
    let mut failures = Vec::new();
    if !matches!(recipe.expect, Exempt(_)) {
        for line in &lines {
            let (code, reply) = cli(&tokens(line, &values, &replies)?, task);
            if code != 0 {
                return Err(format!("`{line}` exited {code}: {}", brief(&reply)));
            }
            replies.push(reply);
        }
        failures.extend(verdict(seed, recipe, &values, &replies).err());
    }
    if lines.len() > 1 {
        let root = render(recipe.root, &values, &replies)?;
        let before = head(&root);
        if let Err(failure) = refusal(&tokens(own, &values, &replies)?, task) {
            failures.push(failure);
        }
        if head(&root) != before {
            failures.push("the refusal moved the head".to_owned());
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("; "))
    }
}

/// The writer's line with an unlisted option: a typed refusal that carries no `checks`.
fn refusal(args: &[String], task: Option<(&Path, &str)>) -> Result<(), String> {
    let mut refused = args.to_vec();
    refused.extend(["--no-such-option".to_owned(), "x".to_owned()]);
    let (code, reply) = cli(&refused, task);
    let typed = code == 2
        && reply.get("checks").is_err()
        && word(&reply, "outcome") == Some("rejected")
        && word(&reply, "code") == Some("INVALID_ARGUMENT");
    if typed {
        Ok(())
    } else {
        Err(format!("the refusal exited {code}: {}", brief(&reply)))
    }
}

/// Whether the writer's own reply carries what its row expects.
fn verdict(seed: &Seed, recipe: &Recipe, values: &Values, replies: &[Json]) -> Result<(), String> {
    let own = &replies[replies.len() - 1];
    let holder = if recipe.name == "run-script" {
        at_path(own, "replies.0.reply")
    } else {
        own
    };
    let Ok(checks) = holder.get("checks") else {
        return Err(format!("no `checks` in the reply: {}", brief(holder)));
    };
    let observed = format!(
        "status {}, reason {}",
        word(checks, "status").unwrap_or("-"),
        word(checks, "reason").unwrap_or("-")
    );
    match recipe.expect {
        Unknown(pin) => {
            let unknown = word(checks, "status") == Some("unknown")
                && word(checks, "reason").is_some_and(|reason| reason.contains(pin));
            if unknown {
                Ok(())
            } else {
                Err(format!("expected `unknown` saying `{pin}`, got {observed}"))
            }
        }
        Bound => {
            let (Some(revision), Some(manifest)) =
                (word(checks, "revision_id"), word(checks, "manifest_digest"))
            else {
                return Err(format!("expected a checked revision, got {observed}"));
            };
            let approved = checks
                .get("task")
                .ok()
                .and_then(|task| task.get("sha256").ok())
                .and_then(|sha| sha.string().ok());
            if approved != Some(seed.digest.as_str()) {
                return Err("the summary does not name the approved task".to_owned());
            }
            // One `check-model` on the head of the row's store: the revision the summary
            // names is that head, and the report is the summary.
            let root = render(recipe.root, values, replies)?;
            let (_, report) = cli(
                &["check-model", "--store", root.as_str()],
                Some((seed.spec.as_path(), &seed.digest)),
            );
            if report.get("task").is_err() {
                return Err(format!("check-model refused the head: {}", brief(&report)));
            }
            let same = word(&report, "revision_id") == Some(revision)
                && word(&report, "manifest_digest") == Some(manifest)
                && word(&report, "status") == word(checks, "status")
                && report.get("counts") == checks.get("counts")
                && sorted_codes(at(&report, &["task"])) == sorted_codes(at(checks, &["task"]))
                && report.get("findings_total") == checks.get("findings_total");
            if same {
                Ok(())
            } else {
                Err(format!(
                    "`checks` names {revision} but the head of its store answers {} ({})",
                    brief(&report),
                    word(&report, "revision_id").unwrap_or("-")
                ))
            }
        }
        Exempt(_) => Ok(()),
    }
}

/// Every registered writer has exactly one row or one recorded reason, a row is a
/// registered writer with a root and ends with its own line, and nothing else is listed.
#[test]
fn every_registered_writer_has_a_row_or_a_reason() {
    let writers: Vec<&str> = COMMANDS
        .iter()
        .filter(|command| command.access == Access::Write)
        .map(|command| command.name)
        .collect();
    let rooted = |name: &str| {
        COMMANDS.iter().any(|command| {
            command.name == name
                && command
                    .params
                    .iter()
                    .any(|param| ROOT_OPTIONS.contains(&param.name))
        })
    };
    let mut problems = Vec::new();
    for name in &writers {
        let rows = RECIPES.iter().filter(|recipe| recipe.name == *name).count();
        let reasons = UNROOTED.iter().filter(|(word, _)| word == name).count();
        if rows + reasons != 1 {
            problems.push(format!(
                "{name} has {rows} rows and {reasons} reasons: it needs exactly one of the two"
            ));
        }
    }
    for (word, reason) in UNROOTED {
        if !writers.contains(word) {
            problems.push(format!("{word} is not a registered writer"));
        }
        if rooted(word) {
            problems.push(format!("{word} names a model store root: it needs a row"));
        }
        if reason.trim().is_empty() {
            problems.push(format!("{word} has an empty reason"));
        }
    }
    for recipe in RECIPES {
        if !rooted(recipe.name) {
            problems.push(format!(
                "{} is not a registered writer with a root",
                recipe.name
            ));
        }
        let lines = lines(recipe);
        let own = lines[lines.len() - 1].split_whitespace().next();
        if own != Some(recipe.name) {
            problems.push(format!("{} does not end with its own line", recipe.name));
        }
        if let Exempt(reason) = recipe.expect
            && reason.trim().is_empty()
        {
            problems.push(format!("{} is exempt without a reason", recipe.name));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// How many tests the rows are dealt over, and how many rows run at once in each. Four
/// parts of two rows at a time are the eight threads of one test in all, and each part
/// stays well inside the slow-timeout of a test on a runner slower than the stand's.
const PARTS: usize = 4;
const WORKERS: usize = 2;

/// One part of the rows, through the real binary. The rows are dealt round-robin, so each
/// part gets its share of the slow ones, and each row runs on its own copy of the part's
/// seed, so one verdict never depends on another.
fn part(part: usize) {
    let (_fixture, seed) = shared_seed();
    let task = Some((seed.spec.as_path(), seed.digest.as_str()));
    let store = seed.dir.join("store");
    let store = store.to_str().unwrap();
    let before = head(store);
    // A row of one line is refused on the seed itself: its valid line succeeds on a copy
    // of this state, so the unlisted option is the only thing that can refuse it, and the
    // seed's head at the end speaks for all of them at once.
    let seed_dir = seed.dir.to_str().unwrap().to_owned();
    let mut on_seed = seed.values.clone();
    for (name, value) in [
        ("store", store.to_owned()),
        ("tmp", seed_dir.clone()),
        ("seed", seed_dir.clone()),
        ("source", format!("{seed_dir}/source")),
    ] {
        on_seed.insert(name, value);
    }
    let rows: Vec<usize> = (0..RECIPES.len())
        .filter(|index| index % PARTS == part)
        .collect();
    let mut failures = Vec::new();
    for index in &rows {
        let lines = lines(&RECIPES[*index]);
        if lines.len() == 1 {
            let refused = tokens(lines[0], &on_seed, &[]).and_then(|args| refusal(&args, task));
            if let Err(failure) = refused {
                failures.push(format!("{}: {failure}", RECIPES[*index].name));
            }
        }
    }
    let pending = Mutex::new(rows.into_iter().collect::<VecDeque<_>>());
    let found = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..WORKERS {
            scope.spawn(|| {
                loop {
                    let next = pending.lock().unwrap().pop_front();
                    let Some(index) = next else { break };
                    if let Err(failure) = exercise(&seed, index, &RECIPES[index]) {
                        found
                            .lock()
                            .unwrap()
                            .push(format!("{}: {failure}", RECIPES[index].name));
                    }
                }
            });
        }
    });
    failures.extend(found.into_inner().unwrap());
    if head(store) != before {
        failures.push("a refusal moved the head of the seed".to_owned());
    }
    failures.sort();
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

#[test]
fn rooted_writers_1() {
    part(0);
}

#[test]
fn rooted_writers_2() {
    part(1);
}

#[test]
fn rooted_writers_3() {
    part(2);
}

#[test]
fn rooted_writers_4() {
    part(3);
}

/// How a writer breaks the approved task.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Cause {
    /// A required part, cut, record, value or membership is gone.
    Omission,
    /// A required value is other than the approved one, or a required part changed so that
    /// its check can no longer be decided.
    WrongValue,
    /// The change landed on something other than what the task requires.
    WrongTarget,
}

/// One way a writer breaks the approved task, and what its own reply must then say.
///
/// An item of `says` names a finding the reply has to carry. `TASK_CODE:tail` is a task
/// finding of that code whose target ends with `tail`. Any other item is a model finding,
/// `RULE:tail:status`: that rule, that status, and the id of its first element ending with
/// `tail`. A tail is the end of an element's id (`105` is the first rib, `103` the base
/// plate) or of its prim and attribute (`103.steel:plate:thicknessMm`,
/// `106.bim:partOf`). A wrong value that is a task finding must also say what was expected.
struct Breach {
    writer: &'static str,
    cause: Cause,
    /// The lines, the writer's own last.
    script: &'static str,
    says: &'static [&'static str],
}

const fn b(
    writer: &'static str,
    cause: Cause,
    script: &'static str,
    says: &'static [&'static str],
) -> Breach {
    Breach {
        writer,
        cause,
        script,
        says,
    }
}

/// One breach per way a writer can omit, misvalue or misdirect something the approved
/// task requires, in the order of `RECIPES`.
#[rustfmt::skip]
const BREACHES: &[Breach] = &[
    // A hole through the base plate where the ribs' corners sit: neither corner can be
    // decided any more.
    b("add-hole", WrongValue, "add-hole --id {base} --hole-round 230,230,40 --operation-id 019a7bf0-0000-7000-8000-000000000730",
        &["CORNER_NOT_CUT:105:unknown", "CORNER_NOT_CUT:106:unknown"]),
    b("update-element", WrongValue, "update-element --id {base} --thickness 30",
        &["TASK_MODEL_MISMATCH:103.steel:plate:thicknessMm"]),
    b("move-plate-vertex", WrongValue, "move-plate-vertex --id {rib_a} --vertex 2 --to 250,250",
        &["CORNER_NOT_CUT:105:unknown"]),
    b("move-plate-edge", WrongValue, "move-plate-edge --id {rib_a} --edge 1 --delta 0,20",
        &["CORNER_NOT_CUT:105:unknown"]),
    b("set-plate-corner", WrongValue, "set-plate-corner --id {rib_a} --vertex 1 --corner chamfer:20",
        &["CORNER_OVERCUT:105:fail"]),
    b("set-plate-corner", WrongTarget, "set-plate-corner --id {base} --vertex 0 --corner chamfer:10",
        &["CORNER_NOT_CUT:105:fail", "CORNER_NOT_CUT:106:fail"]),
    b("update-element", WrongTarget, "update-element --id {rib_a} --corners 0=chamfer:10",
        &["CORNER_NOT_CUT:105:fail"]),
    b("transform-elements", WrongValue, "transform-elements --id {rib_a} --move-from 0,0,0 --move-to 0,0,900",
        &["CORNER_NOT_CUT:105:unknown"]),
    b("cut-by-plane", WrongValue, "cut-by-plane --id {column} --operation-id 019a7bf0-0000-7000-8000-00000000070f --point 0,0,700 --normal 0,0,1 --keep positive",
        &["TASK_MODEL_MISMATCH:104.steel:cut:operationId", "CORNER_NOT_CUT:105:unknown"]),
    b("update-cut", WrongValue, "update-cut --id {column} --operation-id {column_trim} --point 0,0,1800 --normal 0,0,1 --keep positive",
        &["CORNER_NOT_CUT:105:unknown", "CORNER_NOT_CUT:106:unknown"]),
    b("remove-cut", Omission, "remove-cut --id {column} --operation-id {column_trim}",
        &["TASK_MODEL_MISMATCH:104.steel:cut:operationId"]),
    b("chamfer-part", WrongTarget, "chamfer-part --id {base} --operation-id 019a7bf0-0000-7000-8000-000000000711 --vertex-index 0 --first-distance 10 --second-distance 10",
        &["CORNER_NOT_CUT:105:fail", "CORNER_NOT_CUT:106:fail"]),
    b("split-part", WrongValue, "split-part --id {base} --new-id 019a7bf0-0000-7000-8000-000000000744 --new-name Half --operation-id 019a7bf0-0000-7000-8000-000000000745 --point 100,0,610 --normal 1,0,0 --keep positive",
        &["CORNER_NOT_CUT:106:unknown"]),
    b("delete-element", Omission, "delete-element --id {rib_b}",
        &["TASK_MODEL_MISMATCH:106", "TASK_MODEL_MISMATCH:106.bim:partOf", "CORNER_NOT_CUT:106:unknown"]),
    // A draft that deleted a rib, published or packaged.
    b("publish-workspace", Omission, "create-workspace --store {store} --workspace-dir {tmp}/w ;; \
        delete-element --store {tmp}/w --id {rib_b} ;; publish-workspace --store {store} --workspace-dir {tmp}/w",
        &["TASK_MODEL_MISMATCH:106"]),
    b("apply-changeset", Omission, "create-workspace --store {store} --workspace-dir {tmp}/w --user-id 019a7bf0-0000-7000-8000-0000000009a1 ;; \
        delete-element --store {tmp}/w --id {rib_b} ;; create-changeset --store {store} --workspace-dir {tmp}/w ;; \
        apply-changeset --store {store} --workspace-dir {tmp}/w --changeset {3:changeset.digest} --actor-id 019a7bf0-0000-7000-8000-0000000009a1",
        &["TASK_MODEL_MISMATCH:106"]),
    b("resolve-workspace", Omission, "create-workspace --store {store} --workspace-dir {tmp}/w ;; \
        set-plate-corner --store {tmp}/w --id {rib_a} --vertex 1 --corner chamfer:10 ;; \
        resolve-workspace --workspace-dir {tmp}/w --op-id 019a7bf0-0000-7000-8000-000000000902 --discard {2:revision.manifest.op_id} \
        --expected-draft {2:revision.revision_id}",
        &["CORNER_NOT_CUT:105:fail"]),
    // The fix is published, then compensated back: the corner is not cut again.
    b("compensate-workspace", Omission, "create-workspace --store {store} --workspace-dir {tmp}/w ;; \
        set-plate-corner --store {tmp}/w --id {rib_a} --vertex 1 --corner chamfer:10 ;; \
        publish-workspace --store {store} --workspace-dir {tmp}/w ;; \
        compensate-workspace --store {store} --workspace-dir {tmp}/w --target-revision {3:revision.revision_id} \
        --op-id 019a7bf0-0000-7000-8000-000000000903 --expected-head {3:revision.revision_id}",
        &["CORNER_NOT_CUT:105:fail"]),
    // The cut of the first rib, and then its record, are undone.
    b("undo-revision", Omission, "set-plate-corner --id {rib_a} --vertex 1 --corner chamfer:10 ;; undo-revision",
        &["CORNER_NOT_CUT:105:fail"]),
    b("undo-revision", Omission, "record-create --new-id 019a7bf0-0000-7000-8000-00000000060d --kind corner_cut \
        --name Cut --target {rib_a} --neighbours {base},{column} --required-mm 10 --tolerance-mm 1 --purpose clearance ;; undo-revision",
        &["TASK_CORNER_RECORD_MISSING:105"]),
    b("redo-revision", Omission, "delete-element --id {rib_b} ;; undo-revision ;; redo-revision",
        &["TASK_MODEL_MISMATCH:106"]),
    b("undo-workspace", Omission, "create-workspace --store {store} --workspace-dir {tmp}/w ;; \
        set-plate-corner --store {tmp}/w --id {rib_a} --vertex 1 --corner chamfer:10 ;; undo-workspace --workspace-dir {tmp}/w",
        &["CORNER_NOT_CUT:105:fail"]),
    b("redo-workspace", Omission, "create-workspace --store {store} --workspace-dir {tmp}/w ;; \
        delete-element --store {tmp}/w --id {rib_b} ;; undo-workspace --workspace-dir {tmp}/w ;; redo-workspace --workspace-dir {tmp}/w",
        &["TASK_MODEL_MISMATCH:106"]),
    // A draft that deleted a rib carries the deletion over a moved head (issue 913).
    b("rebase-workspace", Omission, "create-workspace --store {store} --workspace-dir {tmp}/w ;; \
        delete-element --store {tmp}/w --id {rib_b} ;; update-element --id {spare} --name Remote ;; \
        rebase-workspace --store {store} --workspace-dir {tmp}/w --op-id 019a7bf0-0000-7000-8000-000000000901 --expected-head {3:revision.revision_id} \
        --expected-draft {2:revision.revision_id}",
        &["TASK_MODEL_MISMATCH:106"]),
    // The record of the first rib's cut says 20 mm where 10 mm is approved.
    b("record-create", WrongValue, "record-create --new-id 019a7bf0-0000-7000-8000-00000000060d \
        --kind corner_cut --name Cut --target {rib_a} --neighbours {base},{column} --required-mm 20 --tolerance-mm 1 --purpose clearance",
        &["TASK_CORNER_RECORD_MISMATCH:105"]),
    // A record for the base plate leaves both ribs without one.
    b("record-create", WrongTarget, "record-create --new-id 019a7bf0-0000-7000-8000-00000000060e \
        --kind corner_cut --name Cut --target {base} --neighbours {column},{rib_a} --required-mm 10 --tolerance-mm 1 --purpose clearance",
        &["TASK_CORNER_RECORD_MISSING:105", "TASK_CORNER_RECORD_MISSING:106"]),
    b("create-weld", WrongValue, "create-weld --name W1 --main {base} --secondary {column} --size 6 \
        --location workshop --side both --new-id 019a7bf0-0000-7000-8000-00000000030a",
        &["CORNER_NOT_CUT:105:unknown", "CORNER_NOT_CUT:106:unknown"]),
    b("detach-from-assembly", Omission, "detach-from-assembly --id {pedestal}",
        &["TASK_MODEL_MISMATCH:102.bim:partOf"]),
    b("explode-assembly", Omission, "explode-assembly --id {assembly}",
        &["TASK_MODEL_MISMATCH:107", "TASK_MODEL_MISMATCH:101.bim:partOf"]),
    b("attribute-set", WrongValue, "attribute-set --element {base} --name paint --value Red",
        &["TASK_MODEL_MISMATCH:103.bim:attr:paint"]),
    b("attribute-clear", Omission, "attribute-clear --element {base} --name paint",
        &["TASK_MODEL_MISMATCH:103.bim:attr:paint"]),
    // A hole through the base plate where the ribs' corners sit, as an entry of a document:
    // neither corner can be decided any more, and the reply of the import says so.
    b("import-elements", WrongValue, "import-elements --file {seed}/hole.json --store {store}",
        &["CORNER_NOT_CUT:105:unknown", "CORNER_NOT_CUT:106:unknown"]),
];

/// The rooted writers with no breach, and why: what each writes that nothing the approved
/// task requires depends on, or what blocks the case. Every rooted writer that is not
/// exempt has a breach or a row here.
#[rustfmt::skip]
const NO_CASE: &[(&str, &str)] = &[
    ("put-blob", "a blob; no revision is written"),
    ("commit-revision", "stored bytes as they are; its row already answers for a revision that cannot be read"),
    ("recover-revision", "what an interrupted commit left; the content of the head stays"),
    ("create-plate", "a part nothing requires; a clash it causes is a model finding"),
    ("create-lofted-plate", "a part nothing requires; a clash it causes is a model finding"),
    ("update-hole", "the position and size of a hole; no required part carries one"),
    ("remove-hole", "a hole; no required part carries one"),
    ("define-material", "a definition, which is not a part"),
    ("define-profile", "a definition, which is not a part"),
    ("define-fastener", "a definition, which is not a part"),
    ("create-member", "a member nothing requires; a clash it causes is a model finding"),
    ("create-polybeam", "a member nothing requires; a clash it causes is a model finding"),
    ("create-curved-beam", "a member nothing requires; a clash it causes is a model finding"),
    ("insert-plate-vertex", "a contour vertex; no case is exercised against a part of the sample"),
    ("delete-plate-vertex", "a contour vertex; a rib of the sample has three and is never reduced"),
    ("cut-by-line", "a cut of a spare plate; no case is exercised against a part of the sample"),
    ("cut-by-polygon", "a cut of a spare plate; no case is exercised against a part of the sample"),
    ("cut-by-part", "a cut of a spare plate; no case is exercised against a part of the sample"),
    ("chamfer-edge", "an edge of a spare plate; no case is exercised against a part of the sample"),
    ("update-chamfer", "an edge of a spare plate; no case is exercised against a part of the sample"),
    ("fit-end-to-part", "the end of a web plate; no case is exercised against a part of the sample"),
    ("fit-end-to-line", "the end of a web plate; no case is exercised against a part of the sample"),
    ("combine-parts", "two abutting members; no two required parts abut"),
    ("bend-plate", "a fold of a blank of its own; no required part is folded"),
    ("cut-by-pass", "a hole through a folded plate; no required part is folded"),
    ("copy-element", "a copy, which is a part nothing requires"),
    ("copy-instance", "a copy, which is a part nothing requires"),
    ("array-linear", "copies, which are parts nothing requires"),
    ("array-polar", "copies, which are parts nothing requires"),
    ("create-workspace", "a fork of the store; until a write changes the draft it equals the base"),
    ("attach-reference", "a reference model, which is not a part of the task"),
    ("move-reference", "a reference model, which is not a part of the task"),
    ("update-reference", "a reference model, which is not a part of the task"),
    ("correct-reference-units", "a reference model, which is not a part of the task"),
    ("create-assembly", "an assembly beside the one the task names"),
    ("attach-to-assembly", "a member of an assembly; the memberships the task requires stay"),
    ("set-assembly-series", "the numbering series of an assembly; the task requires no mark"),
    ("rename-assembly", "the label of an assembly; the task finds it by its identity"),
    ("set-main-part", "the main part of an assembly; the task names no main part"),
    ("update-weld", "a weld that is there already; the task names no weld"),
    ("create-bolt-group", "a bolt group over the spare plates; nothing required depends on bolts"),
    ("update-bolt-group", "a bolt group over the spare plates; nothing required depends on bolts"),
    ("update-end-plate", "a plate its own owner binds as an end plate; nothing required depends on it"),
    ("create-level", "a level, which is not a part of the task"),
    ("create-levels", "levels, which are not parts of the task"),
    ("update-level", "a level, which is not a part of the task"),
    ("set-project-metadata", "the project descriptor; nothing required reads it"),
    ("define-section", "a registry of the project; nothing required reads it"),
    ("define-zone", "a registry of the project; nothing required reads it"),
    ("connect-project", "a link to a second project; it adds no required part and removes none"),
    ("update-connection", "a link to a second project; it adds no required part and removes none"),
    ("remove-connection", "a link to a second project; it adds no required part and removes none"),
    ("attribute-define", "a definition; the values on the elements stay"),
    ("attribute-undefine", "a definition; the required value stays on the element"),
    ("create-grid", "a grid, which is not a part of the task"),
    ("update-grid", "a grid, which is not a part of the task"),
    ("draw-grid-line", "a grid line, which is not a part of the task"),
    ("reshape-grid-line", "a grid line, which is not a part of the task"),
    ("remove-grid-line", "a grid line, which is not a part of the task"),
    ("relabel-grid-line", "a grid line, which is not a part of the task"),
    ("bind-grid", "a grid binding; no required member is bound"),
    ("unbind-grid", "a grid binding; no required member is bound"),
    ("create-construction", "a construction object, which is not a part of the task"),
    ("export-ifc", "a file; the store does not change"),
    ("import-ifc", "the members of a delivery; nothing required is replaced"),
    ("approve-numbering", "marks; no geometry changes"),
    ("create-changeset", "a package of a draft; the store does not change"),
    ("save-view", "a view file; the store does not change"),
    ("update-view", "a view file; the store does not change"),
    ("remove-view", "a view file; the store does not change"),
    ("save-view-filter", "a view file; the store does not change"),
    ("remove-view-filter", "a view file; the store does not change"),
    ("rename-view-folder", "a view file; the store does not change"),
    ("remove-view-folder", "a view file; the store does not change"),
    ("define-preset", "a preset file; the store does not change"),
    ("remove-preset", "a preset file; the store does not change"),
    ("apply-preset", "a view file; the store does not change"),
    ("annotation-create", "an annotation, which is not a part of the task"),
    ("edit-rib", "the contour of a haunch of a joint of its own, far from the sample; no case is exercised against a part of the sample"),
    ("compact-history", "the history; the head and its content stay"),
    ("export-view", "a byte stream; the store does not change"),
    ("screenshot-view", "a picture; the store does not change"),
    ("export-bom", "a file; the store does not change"),
    ("schedule-export", "a schedule file; the store does not change"),
    ("schedule-define", "a schedule definition; nothing required reads it"),
    ("schedule-undefine", "a schedule definition; nothing required reads it"),
    ("preview-drawing", "a drawing preview, which is not a part of the task"),
    ("create-drawing", "a drawing document, which is not the model"),
    ("refresh-drawing", "a drawing document, which is not the model"),
    ("run-script", "other writers, line by line; each line answers for itself"),
];

/// A copy of the seed under `tag`, with the placeholders of a row's lines bound to it.
fn fork(seed: &Seed, tag: &str) -> (PathBuf, Values) {
    let scratch = seed.dir.parent().unwrap().join(tag);
    copy_tree(&seed.dir, &scratch);
    fs::create_dir_all(scratch.join("raw")).unwrap();
    let tmp = scratch.to_str().unwrap().to_owned();
    let mut values = seed.values.clone();
    for (name, value) in [
        ("store", format!("{tmp}/store")),
        ("tmp", tmp.clone()),
        ("seed", tmp.clone()),
        ("source", format!("{tmp}/source")),
    ] {
        values.insert(name, value);
    }
    (scratch, values)
}

/// The lines run one by one through the real binary; each must exit 0.
fn run(script: &[&str], values: &Values, task: Option<(&Path, &str)>) -> Result<Vec<Json>, String> {
    let mut replies = Vec::new();
    for line in script {
        let (code, reply) = cli(&tokens(line, values, &replies)?, task);
        if code != 0 {
            return Err(format!("`{line}` exited {code}: {}", brief(&reply)));
        }
        replies.push(reply);
    }
    Ok(replies)
}

/// Runs `check` over `items` on `workers` threads and returns every failure, sorted, each
/// named by its item.
fn parallel<T: Sync>(
    items: &[T],
    workers: usize,
    name: fn(&T) -> &str,
    check: impl Fn(usize, &T) -> Result<(), String> + Sync,
) -> Vec<String> {
    let pending = Mutex::new((0..items.len()).collect::<VecDeque<_>>());
    let found = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let next = pending.lock().unwrap().pop_front();
                    let Some(index) = next else { break };
                    if let Err(failure) = check(index, &items[index]) {
                        found
                            .lock()
                            .unwrap()
                            .push(format!("{}: {failure}", name(&items[index])));
                    }
                }
            });
        }
    });
    let mut failures = found.into_inner().unwrap();
    failures.sort();
    failures
}

/// The finding an item of `says` names, when `checks` carries it. A task item is cut at
/// its first colon. A model item is cut from the right, because its tail carries colons
/// of its own.
fn finding<'a>(checks: &'a Json, item: &str) -> Option<&'a Json> {
    if item.starts_with("TASK_") {
        let (code, tail) = item.split_once(':')?;
        return checks
            .get("task")
            .ok()?
            .get("findings")
            .ok()?
            .array()
            .ok()?
            .iter()
            .find(|finding| {
                word(finding, "code") == Some(code)
                    && word(finding, "target").is_some_and(|target| target.ends_with(tail))
            });
    }
    let (rest, status) = item.rsplit_once(':')?;
    let (rule, tail) = rest.rsplit_once(':')?;
    checks
        .get("findings")
        .ok()?
        .array()
        .ok()?
        .iter()
        .find(|finding| {
            word(finding, "rule") == Some(rule)
                && word(finding, "status") == Some(status)
                && finding
                    .get("elements")
                    .ok()
                    .and_then(|elements| elements.array().ok())
                    .and_then(|elements| elements.first())
                    .and_then(|element| element.get("id").ok())
                    .and_then(|id| id.string().ok())
                    .is_some_and(|id| id.ends_with(tail))
        })
}

/// What `checks` says, for the message of a failure.
fn said(checks: &Json) -> Vec<String> {
    let mut said: Vec<String> = checks
        .get("findings")
        .ok()
        .and_then(|findings| findings.array().ok())
        .map(|findings| {
            findings
                .iter()
                .map(|finding| {
                    format!(
                        "{}:{}:{}",
                        word(finding, "rule").unwrap_or("-"),
                        word(finding, "status").unwrap_or("-"),
                        finding
                            .get("elements")
                            .ok()
                            .and_then(|elements| elements.array().ok())
                            .and_then(|elements| elements.first())
                            .and_then(|element| element.get("id").ok())
                            .and_then(|id| id.string().ok())
                            .map_or("-", |id| &id[id.len().saturating_sub(3)..])
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    if let Ok(task) = checks.get("task")
        && let Ok(findings) = task.get("findings")
        && let Ok(findings) = findings.array()
    {
        said.extend(findings.iter().map(|finding| {
            format!(
                "{}:{}",
                word(finding, "code").unwrap_or("-"),
                word(finding, "target").unwrap_or("-")
            )
        }));
    }
    said
}

/// One breach on its own copy of the seed: the lines run, and the writer's own reply
/// names everything `says` names.
fn breach(seed: &Seed, index: usize, case: &Breach) -> Result<(), String> {
    let (_, values) = fork(seed, &format!("b{index}"));
    let task = Some((seed.spec.as_path(), seed.digest.as_str()));
    let replies = run(&script_lines(case.script), &values, task)?;
    let own = &replies[replies.len() - 1];
    let Ok(checks) = own.get("checks") else {
        return Err(format!("no `checks` in the reply: {}", brief(own)));
    };
    let mut missing = Vec::new();
    for item in case.says {
        let Some(found) = finding(checks, item) else {
            missing.push(format!("{item}, which is not said"));
            continue;
        };
        let task_finding = item.starts_with("TASK_");
        if case.cause == WrongValue
            && task_finding
            && found
                .get("expected")
                .ok()
                .is_none_or(|expected| *expected == Json::Null)
        {
            missing.push(format!("{item}, said without what was expected"));
        }
    }
    if missing.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "it does not say {missing:?}; it says {:?}",
            said(checks)
        ))
    }
}

/// The writers a session refuses: they take no line inside one.
const NO_SESSION: &[&str] = &["export-ifc", "export-view", "run-script", "screenshot-view"];
/// The writer a session cannot serve: the session holds the lease its compaction needs.
const SESSION_BUSY: &[&str] = &["compact-history"];
/// The writers with no batch route, and why.
const NO_BATCH: &[(&str, &str)] = &[
    (
        "commit-revision",
        "it addresses a raw store that holds no revision before its own line, so no batch opens on it",
    ),
    (
        "define-fastener",
        "its line is a replay on the seeded store: the definition exists, nothing is drafted, and the commit refuses the empty batch",
    ),
];

/// Lines through one `session` process that holds `store`: every reply after
/// `session_ready`, in order.
fn session(store: &str, lines: &[String], task: Option<(&Path, &str)>) -> Vec<Json> {
    let mut child = command(&["session", "--store", store], task)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    input.write_all(lines.join("\n").as_bytes()).unwrap();
    input.write_all(b"\n").unwrap();
    drop(input);
    let output = child.wait_with_output().unwrap();
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| !line.trim().is_empty())
        .skip(1)
        .map(|line| beamcraft_json::decode(line.as_bytes(), &Limits::DEFAULT).unwrap_or(Json::Null))
        .collect()
}

/// The store a session must hold for a line: the one it names, or the seeded store.
fn held(values: &Values, line: &[String]) -> String {
    line.iter()
        .position(|token| token == "--store")
        .and_then(|index| line.get(index + 1))
        .cloned()
        .unwrap_or_else(|| values["store"].clone())
}

/// Whether a session cannot run a row's lines itself: a line of the row reads an earlier
/// reply, or names a store other than the one the writer's own line holds.
fn needs_cli(script: &[&'static str]) -> bool {
    script.iter().any(|line| {
        // `{1:a.b}` reads an earlier reply; no value of the seed starts with a digit.
        line.split('{')
            .skip(1)
            .any(|rest| rest.starts_with(|first: char| first.is_ascii_digit()))
            || line.contains("--store {tmp}")
    })
}

/// Whether the registry lets the writer's own line into a batch.
fn batchable_row(recipe: &Recipe) -> bool {
    route(OsStr::new(recipe.name)).is_some_and(|registered| batchable(registered, recipe.name))
}

/// A fork of the seed with the lines of one session for a row: the writer's own line, after
/// its setup. The setup runs inside the session, unless the session cannot run it or
/// `outside` is set; then it runs on the command line first. Returns the bound values, the
/// lines, the store the session holds, and how many of the lines are the setup's.
fn route_input(
    seed: &Seed,
    tag: &str,
    recipe: &Recipe,
    outside: bool,
) -> Result<(Values, Vec<String>, String, usize), String> {
    let (_, values) = fork(seed, tag);
    let task = Some((seed.spec.as_path(), seed.digest.as_str()));
    let lines = lines(recipe);
    let (setup, own) = lines.split_at(lines.len() - 1);
    let outside = outside || needs_cli(&lines);
    let replies = if outside {
        run(setup, &values, task)?
    } else {
        Vec::new()
    };
    let mut input = Vec::new();
    if !outside {
        for line in setup {
            input.push(tokens(line, &values, &[])?.join(" "));
        }
    }
    let own = tokens(own[0], &values, &replies)?;
    let held = held(&values, &own);
    input.push(own.join(" "));
    let inside = if outside { 0 } else { setup.len() };
    Ok((values, input, held, inside))
}

/// Whether `checks` is a checked status bound to the head a reply of `open-revision` names:
/// the revision and the manifest the store has now, under the approved task. `check-model`
/// already matched the writer's summary on the command line, so a route proves the binding
/// and no more.
fn bound_to(seed: &Seed, opened: &Json, checks: &Json) -> Result<(), String> {
    let (Some(revision), Some(manifest)) =
        (word(checks, "revision_id"), word(checks, "manifest_digest"))
    else {
        return Err(format!(
            "expected a checked revision, got status {}, reason {}",
            word(checks, "status").unwrap_or("-"),
            word(checks, "reason").unwrap_or("-")
        ));
    };
    let approved = checks
        .get("task")
        .ok()
        .and_then(|task| task.get("sha256").ok())
        .and_then(|sha| sha.string().ok());
    if approved != Some(seed.digest.as_str()) {
        return Err("the summary does not name the approved task".to_owned());
    }
    let head = named_head(opened);
    if head == format!("{revision} {manifest}") {
        Ok(())
    } else {
        Err(format!(
            "`checks` names {revision} but the head of its store is {head}"
        ))
    }
}

/// Whether a reply of a route carries what its row expects: a checked status bound to the
/// head of the row's store, which `opened` read back or a command line opens, or the pinned
/// `unknown`.
fn route_verdict(
    seed: &Seed,
    recipe: &Recipe,
    values: &Values,
    reply: &Json,
    opened: Option<&Json>,
) -> Result<(), String> {
    match recipe.expect {
        Bound => {
            let checks = reply
                .get("checks")
                .map_err(|_| format!("no `checks` in the reply: {}", brief(reply)))?;
            match opened {
                Some(opened) => bound_to(seed, opened, checks),
                None => {
                    let root = render(recipe.root, values, std::slice::from_ref(reply))?;
                    let (code, opened) = cli(&["open-revision", "--store", root.as_str()], None);
                    if code != 0 {
                        return Err(format!("the head of {root}: {}", brief(&opened)));
                    }
                    bound_to(seed, &opened, checks)
                }
            }
        }
        _ => verdict(seed, recipe, values, std::slice::from_ref(reply)),
    }
}

/// Whether a session refused a line for the route it ran in. A route that cannot run
/// inside a session says so wherever its line runs; a writer of `SESSION_BUSY` meets the
/// lease the session holds, and says that.
fn refused_in_route(recipe: &Recipe, reply: &Json, rule: &str) -> bool {
    if word(reply, "outcome") != Some("rejected") {
        return false;
    }
    let said = word(reply, "message")
        .is_some_and(|message| message.contains(rule) || message.contains("session"));
    said || (SESSION_BUSY.contains(&recipe.name)
        && word(reply, "code") == Some("BACKEND_UNAVAILABLE"))
}

/// The writer's own line inside a session that holds the store it names. It answers as it
/// does on the command line, so its `checks` is bound to the head of its store, which a last
/// line reads back: a command inside a session opens the store again, as a new process
/// would. The revision of a row that lands in another store, a workspace, is opened by a
/// command line.
fn in_session(seed: &Seed, index: usize, recipe: &Recipe) -> Result<(), String> {
    let (values, mut input, held, _) = route_input(seed, &format!("s{index}"), recipe, false)?;
    let task = Some((seed.spec.as_path(), seed.digest.as_str()));
    let own_store = matches!(recipe.expect, Bound) && recipe.root == "{store}";
    if own_store {
        input.push(probe(&held));
    }
    let replies = session(&held, &input, task);
    let reply = if own_store {
        replies.iter().rev().nth(1)
    } else {
        replies.last()
    };
    let Some(reply) = reply else {
        return Err("the session answered nothing".to_owned());
    };
    route_verdict(
        seed,
        recipe,
        &values,
        reply,
        if own_store { replies.last() } else { None },
    )
}

/// A line the session refuses, in a session that holds its store: the writer's own line
/// with its setup, answered by the typed refusal of its route, and the head where it was,
/// read inside the session before and after.
fn in_refused_session(seed: &Seed, index: usize, recipe: &Recipe) -> Result<(), String> {
    let (_, input, held, _) = route_input(seed, &format!("f{index}"), recipe, false)?;
    let task = Some((seed.spec.as_path(), seed.digest.as_str()));
    let mut lines = vec![probe(&held)];
    lines.extend(input);
    let own = lines.len() - 1;
    lines.push(probe(&held));
    let replies = session(&held, &lines, task);
    let typed = replies
        .get(own)
        .is_some_and(|reply| refused_in_route(recipe, reply, "session"));
    if typed && same_head(replies.first(), replies.last()) {
        Ok(())
    } else {
        Err(format!(
            "inside a session: {}; head {} to {}",
            replies.get(own).map_or_else(|| "-".to_owned(), brief),
            replies.first().map_or_else(|| "-".to_owned(), named_head),
            replies.last().map_or_else(|| "-".to_owned(), named_head)
        ))
    }
}

/// One row per route: the first of `mine` registered on each. A session admits a command
/// by its route, so one row of a route stands for every writer on it.
fn first_per_route(mine: Vec<(usize, &'static Recipe)>) -> Vec<(usize, &'static Recipe)> {
    let mut seen: Vec<Option<Route>> = Vec::new();
    mine.into_iter()
        .filter(|(_, recipe)| {
            let registered = route(OsStr::new(recipe.name));
            let first = !seen.contains(&registered);
            seen.push(registered);
            first
        })
        .collect()
}

/// A line that reads the head of `store` inside a session that holds it.
fn probe(store: &str) -> String {
    format!("open-revision --store {store}")
}

/// The revision and the manifest a reply of `open-revision` names.
fn named_head(reply: &Json) -> String {
    format!(
        "{} {}",
        word(reply, "revision_id").unwrap_or("-"),
        word(reply, "manifest_digest").unwrap_or("-")
    )
}

/// Whether two replies of `open-revision` name one head.
fn same_head(before: Option<&Json>, after: Option<&Json>) -> bool {
    match (before, after) {
        (Some(before), Some(after)) => {
            word(before, "revision_id").is_some() && named_head(before) == named_head(after)
        }
        _ => false,
    }
}

/// One session for a batch around the writer's own line. The head of the store is read
/// back inside the session before the batch opens and at the end, and `last` closes the
/// batch when there is one to close. Returns the replies and where `last` answered.
fn in_a_batch(
    store: &str,
    mut input: Vec<String>,
    inside: usize,
    last: Option<&str>,
    task: Option<(&Path, &str)>,
) -> (Vec<Json>, usize) {
    let own = input.split_off(inside);
    input.extend([probe(store), "batch-open".to_owned()]);
    input.extend(own);
    let closed = input.len();
    input.extend(last.map(str::to_owned));
    input.push(probe(store));
    let replies = session(store, &input, task);
    (replies, closed)
}

/// The writer's own line inside a batch that admits it: it drafts something and answers
/// that the draft is not evaluated, and the commit carries a status bound to the head it
/// published.
fn in_batch(seed: &Seed, index: usize, recipe: &Recipe) -> Result<(), String> {
    let (_, input, held, inside) = route_input(seed, &format!("k{index}"), recipe, false)?;
    let task = Some((seed.spec.as_path(), seed.digest.as_str()));
    let (replies, committed) = in_a_batch(&held, input, inside, Some("batch-commit"), task);
    let Some(drafted) = replies.get(inside + 2) else {
        return Err(format!("the batch answered {replies:?}"));
    };
    let undetermined = drafted
        .get("checks")
        .ok()
        .is_some_and(|checks| word(checks, "reason") == Some("draft_not_evaluated"));
    if !undetermined {
        return Err(format!("the drafted line {}", brief(drafted)));
    }
    let Some(committed) = replies.get(committed) else {
        return Err("nothing followed the drafted line".to_owned());
    };
    if word(committed, "outcome") != Some("batch_committed") {
        return Err(format!("the commit {}", brief(committed)));
    }
    let Some(opened) = replies.last() else {
        return Err("nothing read the head back".to_owned());
    };
    bound_to(
        seed,
        opened,
        committed
            .get("checks")
            .map_err(|_| format!("no `checks` on the commit: {}", brief(committed)))?,
    )
}

/// The writer's own line inside a batch that refuses it. The refusal is the rule of the
/// route, and the head of the store is where it was.
fn in_refused_batch(seed: &Seed, index: usize, recipe: &Recipe) -> Result<(), String> {
    let (_, input, held, inside) = route_input(seed, &format!("r{index}"), recipe, false)?;
    let task = Some((seed.spec.as_path(), seed.digest.as_str()));
    let (replies, _) = in_a_batch(&held, input, inside, None, task);
    let typed = replies
        .get(inside + 2)
        .is_some_and(|reply| refused_in_route(recipe, reply, "batch"));
    if typed && same_head(replies.get(inside), replies.last()) {
        Ok(())
    } else {
        Err(format!(
            "inside a batch: {}; head {} to {}",
            replies
                .get(inside + 2)
                .map_or_else(|| "-".to_owned(), brief),
            replies
                .get(inside)
                .map_or_else(|| "-".to_owned(), named_head),
            replies.last().map_or_else(|| "-".to_owned(), named_head)
        ))
    }
}

/// The seed of every test of this file. Nextest gives each test its own process, so the
/// first test to arrive builds the seed where the others find it, under a directory named
/// after the test binary; every test, the builder included, copies it from there. The
/// operating system holds the build with the process that took it: a builder that is killed
/// or panics hands the build to the next test, and nothing is left behind. The copy lives in
/// the fixture's directory, which the fixture removes when it is dropped: a caller keeps the
/// fixture as long as it uses the seed.
fn shared_seed() -> (StoreFixture, Seed) {
    let stamp = std::fs::metadata(env!("CARGO_BIN_EXE_beamcraft"))
        .and_then(|meta| meta.modified())
        .map_or(0, |time| {
            time.duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |since| since.as_nanos())
        });
    let home = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("seed-{stamp}"));
    fs::create_dir_all(&home).unwrap();
    let ready = home.join("ready");
    let fixture = StoreFixture::new("writer-acceptance-shared");
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(home.join("lock"))
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(90);
    while !ready.exists() {
        if lock.try_lock().is_ok() {
            let built = seed(&fixture);
            copy_tree(&built.dir, &home.join("seed"));
            let mut saved: BTreeMap<String, Json> = built
                .values
                .iter()
                .map(|(name, value)| ((*name).to_owned(), Json::text(value)))
                .collect();
            saved.insert("digest".to_owned(), Json::text(&built.digest));
            fs::write(
                home.join("values.json"),
                Json::Object(saved).encode(&Limits::DEFAULT).unwrap(),
            )
            .unwrap();
            fs::write(&ready, b"").unwrap();
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the shared seed was not built in time"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    let dir = fixture.root.join("seed");
    copy_tree(&home.join("seed"), &dir);
    let saved = fs::read(home.join("values.json")).unwrap();
    let mut values = Values::new();
    let mut digest = String::new();
    if let Ok(Json::Object(entries)) = beamcraft_json::decode(&saved, &Limits::DEFAULT) {
        for (name, value) in entries {
            let Ok(value) = value.string() else { continue };
            if name == "digest" {
                digest = value.to_owned();
            } else {
                let key: &'static str = Box::leak(name.into_boxed_str());
                values.insert(key, value.to_owned());
            }
        }
    }
    (
        fixture,
        Seed {
            spec: dir.join("approved-task.json"),
            dir,
            values,
            digest,
        },
    )
}

/// The rooted writers that are not exempt, except those `skip` names.
fn rows(skip: &[&str]) -> Vec<(usize, &'static Recipe)> {
    RECIPES
        .iter()
        .enumerate()
        .filter(|(_, recipe)| !matches!(recipe.expect, Exempt(_)) && !skip.contains(&recipe.name))
        .collect()
}

/// The rooted writers that answer inside a session: every one that is not exempt, is not
/// refused by the session, and does not meet its lease.
fn session_rows() -> Vec<(usize, &'static Recipe)> {
    rows(&[])
        .into_iter()
        .filter(|(_, recipe)| {
            !NO_SESSION.contains(&recipe.name) && !SESSION_BUSY.contains(&recipe.name)
        })
        .collect()
}

/// The rooted writers with a batch route: those the registry lets into a batch, or those
/// it refuses.
fn batch_route_rows(batchable: bool) -> Vec<(usize, &'static Recipe)> {
    let skip: Vec<&str> = NO_BATCH.iter().map(|(writer, _)| *writer).collect();
    rows(&skip)
        .into_iter()
        .filter(|(_, recipe)| batchable_row(recipe) == batchable)
        .collect()
}

/// Every breach, through the real binary: the writer's own reply names what it broke.
#[test]
fn a_writer_that_breaks_the_task_is_told_so_in_its_own_reply() {
    let (_fixture, seed) = shared_seed();
    let failures = parallel(
        BREACHES,
        4,
        |case| case.writer,
        |index, case| breach(&seed, index, case),
    );
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

/// Every rooted writer that is not exempt breaks the task in a breach or is recorded
/// with the reason no case applies; every breach and every recorded name belongs to such
/// a writer; and the reasons of the batch hold.
#[test]
fn every_rooted_writer_breaks_the_task_or_is_recorded() {
    let row = |name: &str| {
        RECIPES
            .iter()
            .find(|recipe| recipe.name == name)
            .filter(|recipe| !matches!(recipe.expect, Exempt(_)))
    };
    let mut problems = Vec::new();
    for (_, recipe) in rows(&[]) {
        let breaches = BREACHES
            .iter()
            .filter(|case| case.writer == recipe.name)
            .count();
        let reasons = NO_CASE
            .iter()
            .filter(|(writer, _)| *writer == recipe.name)
            .count();
        if breaches == 0 && reasons != 1 {
            problems.push(format!(
                "{} has {breaches} breaches and {reasons} reasons",
                recipe.name
            ));
        }
    }
    for case in BREACHES {
        let lines = script_lines(case.script);
        let own = lines[lines.len() - 1].split_whitespace().next();
        if own != Some(case.writer) {
            problems.push(format!(
                "a breach of {} does not end with its own line",
                case.writer
            ));
        }
    }
    for (writer, reason) in NO_CASE.iter().chain(NO_BATCH) {
        if row(writer).is_none() {
            problems.push(format!("{writer} is recorded with no row of its own"));
        }
        if reason.trim().is_empty() {
            problems.push(format!("{writer} is recorded with an empty reason"));
        }
    }
    for writer in NO_SESSION.iter().chain(SESSION_BUSY) {
        if row(writer).is_none() {
            problems.push(format!("{writer} is recorded with no row of its own"));
        }
    }
    if batchable_row(row("commit-revision").expect("commit-revision has a row")) {
        problems.push("commit-revision lets its line into a batch".to_owned());
    }
    if !batchable_row(row("define-fastener").expect("define-fastener has a row")) {
        problems.push("define-fastener no longer lets its line into a batch".to_owned());
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// The first writer of each route a session serves: its own line answers as it does on the
/// command line, and its `checks` is bound to the head of its store. One row of a route
/// stands for every writer on it.
#[test]
fn a_writer_of_each_route_answers_in_a_session() {
    let (_fixture, seed) = shared_seed();
    let failures = parallel(
        &first_per_route(session_rows()),
        2,
        |(_, recipe)| recipe.name,
        |index, (_, recipe)| in_session(&seed, index, recipe),
    );
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

/// The routes a session refuses and the writer it cannot serve: each answers its typed
/// refusal inside a session.
#[test]
fn a_session_refuses_these_routes() {
    let (_fixture, seed) = shared_seed();
    let mine: Vec<(usize, &Recipe)> = rows(&[])
        .into_iter()
        .filter(|(_, recipe)| {
            NO_SESSION.contains(&recipe.name) || SESSION_BUSY.contains(&recipe.name)
        })
        .collect();
    let failures = parallel(
        &mine,
        1,
        |(_, recipe)| recipe.name,
        |index, (_, recipe)| in_refused_session(&seed, index, recipe),
    );
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

/// The first writer of each route a batch admits: its line is drafted as not evaluated,
/// and the commit carries the check of the revision it published. One row of a route
/// stands for every writer on it.
#[test]
fn a_writer_of_each_route_commits_in_a_batch() {
    let (_fixture, seed) = shared_seed();
    let failures = parallel(
        &first_per_route(batch_route_rows(true)),
        1,
        |(_, recipe)| recipe.name,
        |index, (_, recipe)| in_batch(&seed, index, recipe),
    );
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

/// The first writer of each route a batch refuses answers the rule of the route inside a
/// batch, and the batch writes nothing.
#[test]
fn a_batch_refuses_a_writer_of_each_route() {
    let (_fixture, seed) = shared_seed();
    let failures = parallel(
        &first_per_route(batch_route_rows(false)),
        2,
        |(_, recipe)| recipe.name,
        |index, (_, recipe)| in_refused_batch(&seed, index, recipe),
    );
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim
// Contributor-original synthetic scenarios; the fastener values are the shipped synthetic
// library's, which follows no national standard, MPL-2.0.

//! A14.3 and A14.4 end to end through the real `beamcraft` binary: `create-bolt-group` places a
//! row of identical fasteners of a pinned library definition between two or more parts and,
//! with the bolt's default `hole_mode = generate`, writes one group-owned hole record per
//! crossing fastener on every connected plate in the same revision; `update-bolt-group` edits
//! one group as one atomic edit and one undo unit and regenerates its holes; `bolts` lists the
//! A05 annotation groups (readable, upgradable) next to the placed ones. The positions,
//! generators, length modes, washer and hole cases of the bolt amendment sections 5 and 9 drive
//! the assertions, with the amendment's negative cases refused without a revision.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

mod base_plate;
mod end_plate;
mod end_plate_extensions;
mod ribs;

use crate::support::{StoreFixture, at, list, text};

use beamcraft_json::{Json, Limits};
use std::fs;
use std::path::Path;
use std::process::Command;

static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

const SYNTHETIC: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../assets/libraries/synthetic-fasteners.usda"
);
const GROUP: &str = "019a7bf0-0000-7000-8000-000000710001";
const GROUP2: &str = "019a7bf0-0000-7000-8000-000000710002";
const GROUP3: &str = "019a7bf0-0000-7000-8000-000000710003";
const BRACE: &str = "019a7bf0-0000-7000-8000-0000007100b1";
const GUSSET: &str = "019a7bf0-0000-7000-8000-0000007100b2";
const USER: &str = "019a7bf0-0000-7000-8000-000000719001";

/// SYN-BOLT-12x50 of the shipped synthetic library: washered, lengths [30, 40, 50, 60, 80],
/// nut 9, washer 2, protrusion 3, washer defaults true/true.
const WASHERED: &str = "SYN-BOLT-12x50";
/// SYN-BOLT-16x70-BARE: no washer, lengths [40, 50, 70, 90], nut 12, protrusion 4.
const BARE: &str = "SYN-BOLT-16x70-BARE";
/// SYN-SCREW-10x30: a screw with one washer.
const SCREW: &str = "SYN-SCREW-10x30";

struct Fixture {
    shared: StoreFixture,
    workspace: Option<String>,
}
impl Fixture {
    fn new() -> Self {
        Self {
            shared: StoreFixture::new("a14-3-tests"),
            workspace: None,
        }
    }
    /// Forks a personal workspace from the published head: every later edit runs against the
    /// workspace store, so `undo-workspace` can revert one command at a time.
    fn fork(&mut self) {
        let workspace = self
            .shared
            .root
            .join(format!(
                "workspace-{}",
                NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ))
            .to_str()
            .unwrap()
            .to_owned();
        fs::create_dir(&workspace).unwrap();
        let (code, body) = raw(
            self.shared.root.join("store").to_str().unwrap(),
            &[
                "create-workspace",
                "--workspace-dir",
                &workspace,
                "--user-id",
                USER,
            ],
        );
        assert_eq!(code, 0, "{body:?}");
        self.workspace = Some(workspace);
    }
    fn run(&self, args: &[String]) -> (i32, Json) {
        let refs = args.iter().map(String::as_str).collect::<Vec<_>>();
        let base = self.shared.root.join("store");
        let store = self
            .workspace
            .as_deref()
            .unwrap_or_else(|| base.to_str().unwrap());
        raw(store, &refs)
    }
    fn ok(&self, args: &[String]) -> Json {
        let (code, body) = self.run(args);
        assert_eq!(code, 0, "{} {args:?}: {body:?}", args[0]);
        body
    }
    fn rejected(&self, args: &[String]) -> String {
        let before = self.head();
        let (code, body) = self.run(args);
        assert_eq!(code, 2, "{} {args:?}: {body:?}", args[0]);
        // A refusal writes no revision.
        assert_eq!(self.head(), before, "{} {args:?}", args[0]);
        text(&body, "code")
    }
    fn head(&self) -> String {
        text(&self.ok(&strs("open-revision", &[])), "revision_id")
    }
    fn undo(&self) {
        self.history_step("undo-workspace");
    }
    fn redo(&self) {
        self.history_step("redo-workspace");
    }
    fn history_step(&self, command: &str) {
        let output = Command::new(env!("CARGO_BIN_EXE_beamcraft"))
            .args([
                command,
                "--workspace-dir",
                self.workspace.as_deref().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(output.status.success(), "{command}: {output:?}");
    }
    /// The first-slice plate: world box `[0,1000] x [0,500] x [0,10]` at the given elevation.
    /// Runs against the store that is live: the base store before the fork, the workspace after.
    fn plate(&self, id: &str, z: &str) -> String {
        let mut args = vec![
            "--name".to_owned(),
            "P".to_owned(),
            "--new-id".to_owned(),
            id.to_owned(),
            "--width".to_owned(),
            "1000".to_owned(),
            "--length".to_owned(),
            "500".to_owned(),
            "--thickness".to_owned(),
            "10".to_owned(),
        ];
        if z != "0" {
            args.push("--translation".to_owned());
            args.push(format!("0,0,{z}"));
        }
        let body = self.ok(&strs("create-plate", &args));
        text(at(&body, &["plate"]), "element_id")
    }
    /// Two stacked plates and a row along `y = 250`: every shank crosses `[0,10]` and `[10,20]`,
    /// so the grip is `20`. The plates go into the base store, then the workspace forks.
    fn parts(&mut self) -> Vec<String> {
        let low = self.plate("019a7bf0-0000-7000-8000-0000007100f1", "0");
        let high = self.plate("019a7bf0-0000-7000-8000-0000007100f2", "10");
        self.fork();
        vec![low, high]
    }
    /// The changed layers of a batch that rewrites both parts' meshes (U15): their own derived
    /// layers and — when the bodies change — the referenced asset layer. A batch that also
    /// creates or deletes elements adds or removes stack entries, so the derived stack's entry
    /// list changes with them (`stack_change`).
    fn mesh_changed(parts: &[String], stack_change: bool, geometry_change: bool) -> Vec<String> {
        let mut changed: Vec<String> = parts
            .iter()
            .map(|p| format!("derived/{}.usda", p.replace('-', "")))
            .collect();
        changed.push("authored.usda".to_owned());
        if geometry_change {
            changed.push("derived/geometry.usda".to_owned());
        }
        if stack_change {
            changed.push("derived.usda".to_owned());
        }
        changed.sort();
        changed
    }
    /// The create arguments of one group: two points on `y = 250`, the row along `x`, the
    /// plane normal up, offset start 100.
    fn group_args(
        &self,
        id: &str,
        parts: &[String],
        designation: &str,
        extra: &[&str],
    ) -> Vec<String> {
        let joined = parts.join(",");
        let mut args = vec![
            "--name",
            "G1",
            "--new-id",
            id,
            "--parts",
            joined.as_str(),
            "--fastener-library",
            SYNTHETIC,
            "--designation",
            designation,
            "--point1",
            "0,250,0",
            "--point2",
            "600,250,0",
            "--plane-normal",
            "0,0,1",
            "--offset-start",
            "100",
        ];
        args.extend_from_slice(extra);
        args.iter().map(|s| (*s).to_owned()).collect()
    }
    /// One washered group of two fasteners at `x = 100, 250` (spacing 150).
    fn group(&self, id: &str, parts: &[String]) -> Json {
        self.ok(&strs(
            "create-bolt-group",
            &self.group_args(id, parts, WASHERED, &["--spacings", "150"]),
        ))
    }
    fn groups(&self) -> Vec<Json> {
        list(&self.ok(&strs("bolts", &[])), "bolt_groups").to_vec()
    }
}

/// One command line against the store root.
fn raw(store: &str, args: &[&str]) -> (i32, Json) {
    let mut all = vec![args[0], "--store", store];
    all.extend_from_slice(&args[1..]);
    let output = Command::new(env!("CARGO_BIN_EXE_beamcraft"))
        .args(&all)
        .output()
        .unwrap();
    let body = beamcraft_json::decode(&output.stdout, &Limits::DEFAULT).unwrap();
    (output.status.code().unwrap(), body)
}

fn strs(command: &str, args: &[String]) -> Vec<String> {
    let mut all = vec![command.to_owned()];
    all.extend(args.iter().cloned());
    all
}

/// An argument list of literals.
fn owned(command: &str, args: &[&str]) -> Vec<String> {
    let mut all = vec![command.to_owned()];
    all.extend(args.iter().map(|s| (*s).to_owned()));
    all
}

fn strings(json: &Json, key: &str) -> Vec<String> {
    list(json, key)
        .iter()
        .map(|v| v.string().unwrap().to_owned())
        .collect()
}

fn entries(change: &Json, key: &str) -> Vec<(String, String)> {
    list(at(change, &["footprint"]), key)
        .iter()
        .map(|e| (text(e, "target"), text(e, "group")))
        .collect()
}

/// The hole records of one plate as `inspect-elements` lists them.
fn holes_of(f: &Fixture, plate: &str) -> Vec<Json> {
    let inspected = f.ok(&strs("inspect-elements", &[]));
    let plates = at(&inspected, &["plates"]).array().unwrap().to_vec();
    let record = plates
        .iter()
        .find(|p| text(p, "element_id") == plate)
        .expect("inspected plate is present");
    at(record, &["hole_records"]).array().unwrap().to_vec()
}

/// The mesh digest of one plate, so a generated or removed hole shows in the derived layer.
fn mesh_of(f: &Fixture, plate: &str) -> String {
    let inspected = f.ok(&strs("inspect-elements", &[]));
    let plates = at(&inspected, &["plates"]).array().unwrap().to_vec();
    let record = plates
        .iter()
        .find(|p| text(p, "element_id") == plate)
        .expect("inspected plate is present");
    text(record, "mesh_digest")
}

#[test]
fn a_group_places_its_row_and_edits_as_one_undo_unit() {
    let mut f = Fixture::new();
    let parts = f.parts();

    let created = f.group(GROUP, &parts);
    assert_eq!(text(&created, "outcome"), "bolt_group_committed");
    assert_eq!(text(&created, "element_id"), GROUP);
    // No body of its own, but the group generates: the authored layer changes and the parts'
    // derived meshes are rewritten.
    assert_eq!(
        strings(&created, "changed_layers"),
        Fixture::mesh_changed(&parts, false, true)
    );
    // The parts' lifecycles and shapes and the pinned definition are read; the group's seven
    // groups, the definition's entry (pinned by the same transaction) and both plates' hole
    // records and meshes are written.
    let writes = entries(&created, "writes");
    assert_eq!(writes.len(), 12);
    assert_eq!(
        writes.iter().filter(|(target, _)| target == GROUP).count(),
        7
    );
    let reads = entries(&created, "reads");
    for part in &parts {
        assert!(reads.contains(&(part.clone(), "lifecycle".to_owned())));
        assert!(reads.contains(&(part.clone(), "shape_inputs".to_owned())));
    }
    assert_eq!(
        reads.len(),
        6,
        "the group, both parts and one definition are read"
    );

    // The record: the length `auto` resolved to the smallest standard length over grip 20 +
    // nut washer 2 + nut 9 + protrusion 3 = 34, and the definition's own washer defaults.
    let groups = f.groups();
    assert_eq!(groups.len(), 1);
    let group = &groups[0];
    assert_eq!(text(group, "id"), GROUP);
    assert_eq!(strings(group, "parts"), parts);
    assert!(strings(group, "spacings_mm") == ["150"], "{group:?}");
    assert_eq!(text(group, "spacing_mode"), "spacings");
    assert_eq!(text(group, "length_mode"), "auto");
    assert_eq!(text(group, "length_mm"), "50");
    assert_eq!(text(group, "washer_under_head"), "true");
    assert_eq!(text(group, "washer_under_nut"), "true");
    assert_eq!(text(group, "count"), "2");
    assert_eq!(text(group, "hole_mode"), "generate");
    assert_eq!(strings(group, "point1_mm"), ["0", "250", "0"]);
    assert_eq!(strings(group, "point2_mm"), ["600", "250", "0"]);
    assert_eq!(strings(group, "plane_normal_mm"), ["0", "0", "1"]);

    // One hole record per crossing fastener on every plate, owned by the group.
    for part in &parts {
        let holes = holes_of(&f, part);
        assert_eq!(holes.len(), 2, "{part}");
        for hole in &holes {
            assert_eq!(text(hole, "generated_by"), GROUP);
        }
    }

    // One atomic edit and one undo unit: moving `point2` keeps the authoritative spacings and
    // regenerates the holes, and the undo returns the whole record.
    let op = "019a7bf0-0000-7000-8000-0000007100b1";
    let moved = f.ok(&f_args_edit(
        GROUP,
        &["--point2", "700,250,0"],
        &[("--op-id", op)],
    ));
    assert_eq!(text(&moved, "outcome"), "bolt_group_committed");
    let group = &f.groups()[0];
    assert_eq!(strings(group, "point2_mm"), ["700", "250", "0"]);
    assert!(strings(group, "spacings_mm") == ["150"]);
    // The re-place runs over the meshes the group's own generated holes rewrote: the stored
    // length survives them (issue 519 review).
    assert_eq!(text(group, "length_mm"), "50");
    for part in &parts {
        assert_eq!(holes_of(&f, part).len(), 2, "{part}");
    }
    f.undo();
    let group = &f.groups()[0];
    assert_eq!(strings(group, "point2_mm"), ["600", "250", "0"]);
    assert_eq!(text(group, "length_mm"), "50");
    // The undo returns the created records with their identities.
    for part in &parts {
        let holes = holes_of(&f, part);
        assert_eq!(holes.len(), 2, "{part}");
        for hole in &holes {
            assert_eq!(text(hole, "generated_by"), GROUP);
        }
    }

    // A retry of the same operation replays; other content under the same id is reuse.
    let again = f.ok(&f_args_edit(
        GROUP,
        &["--point2", "700,250,0"],
        &[("--op-id", op)],
    ));
    assert_eq!(text(&again, "outcome"), "bolt_group_replayed");
    let other = f_args_edit(GROUP, &["--point2", "800,250,0"], &[("--op-id", op)]);
    assert_eq!(f.rejected(&other), "OP_ID_REUSE");
}

#[test]
fn a_rename_reaches_the_authored_layer_and_survives_a_reopen() {
    let mut f = Fixture::new();
    let parts = f.parts();

    f.group(GROUP, &parts);
    // The amendment's optional `--name` renames the group: the label is authored layer state,
    // so the rename declares its write, lands in the committed bytes and survives a reopen.
    let op = "019a7bf0-0000-7000-8000-0000007100c9";
    let renamed = f.ok(&f_args_edit(GROUP, &["--name", "G2"], &[("--op-id", op)]));
    assert_eq!(text(&renamed, "outcome"), "bolt_group_committed");
    let writes = entries(&renamed, "writes");
    assert!(
        writes.contains(&(GROUP.to_owned(), "label".to_owned())),
        "{writes:?}"
    );
    let group = &f.groups()[0];
    assert_eq!(text(group, "name"), "G2");
    // A plain rename re-places the group over the meshes its own generated holes rewrote: the
    // stored length survives them instead of collapsing (issue 519 review).
    assert_eq!(text(group, "length_mm"), "50");

    // A retry of the same operation replays; a different name under the same id is reuse:
    // the label is part of the operation's content.
    let again = f.ok(&f_args_edit(GROUP, &["--name", "G2"], &[("--op-id", op)]));
    assert_eq!(text(&again, "outcome"), "bolt_group_replayed");
    let other = f_args_edit(GROUP, &["--name", "G3"], &[("--op-id", op)]);
    assert_eq!(f.rejected(&other), "OP_ID_REUSE");

    // An edit that sends no `--name` keeps the stored label.
    let moved = f.ok(&f_args_edit(GROUP, &["--point2", "700,250,0"], &[]));
    assert_eq!(text(&moved, "outcome"), "bolt_group_committed");
    assert_eq!(text(&f.groups()[0], "name"), "G2");

    // A malformed label is refused without a revision.
    let bad = f_args_edit(GROUP, &["--name", ""], &[]);
    assert_eq!(f.rejected(&bad), "INVALID_ARGUMENT");
}

/// A retry of an accepted create re-places over the meshes the operation itself rewrote with
/// its generated holes: it replays instead of mismatching the stored record into
/// `OP_ID_REUSE` (issue 519 review).
#[test]
fn a_create_retry_replays_over_its_own_holes() {
    let mut f = Fixture::new();
    let parts = f.parts();
    let mut args = f.group_args(GROUP, &parts, WASHERED, &["--spacings", "150"]);
    args.extend([
        "--op-id".to_owned(),
        "019a7bf0-0000-7000-8000-0000007100e1".to_owned(),
    ]);
    f.ok(&strs("create-bolt-group", &args));
    let again = f.ok(&strs("create-bolt-group", &args));
    assert_eq!(text(&again, "outcome"), "bolt_group_replayed");
}

/// An `update-bolt-group` line for `id` with the given values.
fn f_args_edit(id: &str, values: &[&str], op: &[(&str, &str)]) -> Vec<String> {
    let mut args = vec!["update-bolt-group", "--target", id];
    args.extend_from_slice(values);
    for (key, value) in op {
        args.push(key);
        args.push(value);
    }
    args.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn cut_depth_limits_complete_walls_and_round_trips_independently_of_depth() {
    let mut f = Fixture::new();
    let parts = f.parts();
    let create = |depth: &str| {
        strs(
            "create-bolt-group",
            &f.group_args(
                GROUP,
                &parts,
                WASHERED,
                &["--spacings", "150", "--cut-depth", depth],
            ),
        )
    };
    let base = f.head();
    for limit in ["0", "-1", "39"] {
        assert_eq!(f.rejected(&create(limit)), "INVALID_ARGUMENT");
        assert_eq!(f.head(), base);
    }
    f.ok(&create("40"));
    assert_eq!(text(&f.groups()[0], "cut_depth_mm"), "40");
    f.ok(&f_args_edit(GROUP, &["--name", "Renamed"], &[]));
    assert_eq!(text(&f.groups()[0], "cut_depth_mm"), "40");
    f.ok(&f_args_edit(GROUP, &["--cut-depth", "auto"], &[]));
    assert!(matches!(f.groups()[0].get("cut_depth_mm"), Ok(Json::Null)));
}

#[test]
fn generators_expand_and_an_offset_end_follows_a_moved_point2() {
    let mut f = Fixture::new();
    let parts = f.parts();

    // count + pitch: one equal spacing, stored with its generator.
    f.ok(&strs(
        "create-bolt-group",
        &f.group_args(GROUP, &parts, WASHERED, &["--count", "3", "--pitch", "120"]),
    ));
    let group = &f.groups()[0];
    assert_eq!(text(group, "spacing_mode"), "pitch");
    assert_eq!(text(group, "spacing_value_mm"), "120");
    assert!(strings(group, "spacings_mm") == ["120", "120"]);

    // count + offset_end: the last fastener lies `offset_end` before `point2`; a moved `point2`
    // re-expands the row because the generator travels with the group. The row starts at 130,
    // clear of the first group's holes at 100, 220 and 340.
    let mut args = f.group_args(
        GROUP2,
        &parts,
        WASHERED,
        &["--count", "3", "--offset-end", "150"],
    );
    let slot = args.iter().position(|a| a == "--offset-start").unwrap();
    args[slot + 1] = "130".to_owned();
    f.ok(&strs("create-bolt-group", &args));
    let group = &f.groups()[1];
    assert_eq!(text(group, "spacing_mode"), "offset_end");
    assert_eq!(text(group, "spacing_value_mm"), "150");
    // (600 - 130 - 150) / 2: the last fastener stands at 450, 150 before point2.
    assert!(strings(group, "spacings_mm") == ["160", "160"], "{group:?}");
    f.ok(&f_args_edit(GROUP2, &["--point2", "800,250,0"], &[]));
    let group = &f.groups()[1];
    assert!(strings(group, "spacings_mm") == ["260", "260"], "{group:?}");
    // The row re-expanded around the moved point and regenerated its holes: still three
    // records per plate, all owned by the group.
    for part in &parts {
        let holes = holes_of(&f, part);
        assert_eq!(holes.len(), 6, "{part}");
        assert!(
            holes
                .iter()
                .all(|h| text(h, "generated_by") == GROUP || text(h, "generated_by") == GROUP2)
        );
    }
}

#[test]
fn row_spacings_repeat_the_row_across_the_line_and_edit_back_to_one_row() {
    let mut f = Fixture::new();
    let parts = f.parts();
    // Two rows 100 apart, centred on y = 250, two fasteners each: four holes per plate.
    f.ok(&strs(
        "create-bolt-group",
        &f.group_args(
            GROUP,
            &parts,
            WASHERED,
            &["--spacings", "150", "--row-spacings", "100"],
        ),
    ));
    let group = &f.groups()[0];
    assert!(strings(group, "row_spacings_mm") == ["100"], "{group:?}");
    assert_eq!(text(group, "count"), "4");
    for part in &parts {
        assert_eq!(holes_of(&f, part).len(), 4, "{part}");
    }
    // An edit that names no rows keeps them; `none` returns the group to one row.
    f.ok(&f_args_edit(GROUP, &["--offset-start", "120"], &[]));
    assert_eq!(text(&f.groups()[0], "count"), "4");
    f.ok(&f_args_edit(GROUP, &["--row-spacings", "none"], &[]));
    let group = &f.groups()[0];
    assert!(strings(group, "row_spacings_mm").is_empty(), "{group:?}");
    assert_eq!(text(group, "count"), "2");
    for part in &parts {
        assert_eq!(holes_of(&f, part).len(), 2, "{part}");
    }
    // A grid past 512 fasteners and a non-positive row spacing are refused.
    let wide = vec!["1"; 300].join(",");
    for rows in [wide.as_str(), "0", "-5"] {
        f.rejected(&strs(
            "create-bolt-group",
            &f.group_args(
                GROUP2,
                &parts,
                WASHERED,
                &["--spacings", "150", "--row-spacings", rows],
            ),
        ));
    }
}

#[test]
fn length_modes_and_washer_cases_follow_the_amendment() {
    let mut f = Fixture::new();
    let parts = f.parts();

    // A washer a definition lacks refuses, as does one under a screw's missing nut.
    for designation in [BARE, SCREW] {
        let args = f.group_args(
            GROUP,
            &parts,
            designation,
            &["--spacings", "150", "--washer-under-nut", "true"],
        );
        assert_eq!(
            f.rejected(&strs("create-bolt-group", &args)),
            "INVALID_ARGUMENT"
        );
    }
    let args = f.group_args(
        GROUP,
        &parts,
        BARE,
        &["--spacings", "150", "--washer-under-head", "true"],
    );
    assert_eq!(
        f.rejected(&strs("create-bolt-group", &args)),
        "INVALID_ARGUMENT"
    );
    // A fixed length must be one of the definition's standard lengths and must cover the joint.
    for (length, code) in [("65", "INVALID_ARGUMENT"), ("30", "UNSUPPORTED_GEOMETRY")] {
        let args = f.group_args(
            GROUP,
            &parts,
            WASHERED,
            &[
                "--spacings",
                "150",
                "--length-mode",
                "fixed",
                "--length",
                length,
            ],
        );
        assert_eq!(
            f.rejected(&strs("create-bolt-group", &args)),
            code,
            "{length}"
        );
    }

    // An explicit switch overrides the definition's preference; a listed fixed length is kept.
    let args = f.group_args(
        GROUP,
        &parts,
        WASHERED,
        &[
            "--spacings",
            "150",
            "--washer-under-head",
            "false",
            "--length-mode",
            "fixed",
            "--length",
            "50",
        ],
    );
    f.ok(&strs("create-bolt-group", &args));
    let group = &f.groups()[0];
    assert_eq!(text(group, "washer_under_head"), "false");
    assert_eq!(text(group, "washer_under_nut"), "true");
    assert_eq!(text(group, "length_mode"), "fixed");
    assert_eq!(text(group, "length_mm"), "50");
}

#[test]
fn bolts_too_short_for_a_pack_that_grew_are_a_red_check_until_lengthened() {
    let mut f = Fixture::new();
    let parts = f.parts();
    // Whether the model check is red for the group, with the two lengths it gives.
    let short = |f: &Fixture| {
        let (_, report) = f.run(&strs("check-model", &[]));
        list(&report, "findings")
            .iter()
            .find(|finding| text(finding, "rule") == "BOLT_TOO_SHORT")
            .map(|finding| {
                ["measured_mm", "required_mm"].map(|key| at(finding, &[key]).float().unwrap())
            })
    };
    let args = f.group_args(GROUP, &parts, BARE, &["--spacings", "150"]);
    f.ok(&strs("create-bolt-group", &args));
    let length = |f: &Fixture| -> f64 { text(&f.groups()[0], "length_mm").parse().unwrap() };
    let placed = length(&f);
    assert_eq!(short(&f), None, "the length chosen for the pack covers it");

    let thickness = |f: &Fixture, mm: &str| {
        f.ok(&owned(
            "update-element",
            &["--id", &parts[1], "--thickness", mm],
        ));
    };
    thickness(&f, "40");
    assert_eq!(length(&f), placed);
    let [measured, required] = short(&f).unwrap();
    assert_eq!(measured, placed);
    // Lengthened by the user: the group is right again.
    f.ok(&f_args_edit(GROUP, &["--length-mode", "auto"], &[]));
    assert!(length(&f) >= required);
    assert_eq!(short(&f), None);
    // Air counts: parts moved apart need a longer bolt as well.
    thickness(&f, "10");
    f.ok(&owned(
        "update-element",
        &["--id", &parts[1], "--translation", "0,0,60"],
    ));
    assert!(short(&f).is_some());
}

#[test]
fn the_definition_is_pinned_repinned_and_the_holes_follow_a_repin() {
    let mut f = Fixture::new();
    let parts = f.parts();

    // The library file is copied beside the store and deleted after the create: the group keeps
    // its pinned definition, and a later edit without a repin needs no file.
    let library = f
        .shared
        .root
        .join(format!(
            "library-{}.usda",
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ))
        .to_str()
        .unwrap()
        .to_owned();
    fs::copy(Path::new(SYNTHETIC), &library).unwrap();
    let mut args = f.group_args(GROUP, &parts, WASHERED, &["--spacings", "150"]);
    let slot = args.iter().position(|a| a == "--fastener-library").unwrap();
    args[slot + 1] = library.clone();
    let created = f.ok(&strs("create-bolt-group", &args));
    let old_digest = text(&list(&created, "bolt_groups")[0], "fastener");
    fs::remove_file(&library).unwrap();
    f.ok(&f_args_edit(GROUP, &["--on-plane", "5"], &[]));
    let group = &f.groups()[0];
    assert_eq!(text(group, "fastener"), old_digest);
    assert_eq!(text(group, "on_plane_mm"), "5");

    // --repin follows the current library: the group takes the entry the file resolves now,
    // with the stored washer switches replaced, because the bare definition refuses true.
    let repin = f_args_edit(
        GROUP,
        &[
            "--repin",
            "true",
            "--fastener-library",
            SYNTHETIC,
            "--designation",
            BARE,
            "--washer-under-head",
            "false",
            "--washer-under-nut",
            "false",
        ],
        &[],
    );
    f.ok(&repin);
    let group = &f.groups()[0];
    assert_ne!(text(group, "fastener"), old_digest);
    assert_eq!(text(group, "washer_under_head"), "false");
    assert_eq!(text(group, "washer_under_nut"), "false");
    // The repinned record's length follows the new definition's lengths list over the same grip.
    assert_eq!(text(group, "length_mode"), "auto");
    assert_eq!(
        text(group, "length_mm"),
        "50",
        "grip 20 + nut 12 + head 14 + protrusion 4 = 50"
    );
    // The repin regenerates the holes: the records keep the group ownership and the count.
    for part in &parts {
        let holes = holes_of(&f, part);
        assert_eq!(holes.len(), 2, "{part}");
        for hole in &holes {
            assert_eq!(text(hole, "generated_by"), GROUP);
        }
    }
}

#[test]
fn wrong_rows_and_parts_are_refused_with_nothing_written() {
    let mut f = Fixture::new();
    let parts = f.parts();
    f.group(GROUP, &parts);

    // An unknown designation never creates a group.
    let args = f.group_args(GROUP2, &parts, "M-NO-SUCH", &["--spacings", "150"]);
    assert_eq!(f.rejected(&strs("create-bolt-group", &args)), "NOT_FOUND");

    // A missing library file is refused before anything is written.
    let missing = f
        .shared
        .root
        .join("no-library.usda")
        .to_str()
        .unwrap()
        .to_owned();
    let mut args = f.group_args(GROUP2, &parts, WASHERED, &["--spacings", "150"]);
    let slot = args.iter().position(|a| a == "--fastener-library").unwrap();
    args[slot + 1] = missing;
    assert_ne!(f.run(&strs("create-bolt-group", &args)).0, 0);

    // Degenerate rows: coincident points, a normal parallel to the row, a negative offset.
    for (key, value) in [
        ("--point2", "0,250,0"),
        ("--plane-normal", "1,0,0"),
        ("--offset-start", "-1"),
    ] {
        let mut args = f.group_args(GROUP2, &parts, WASHERED, &["--spacings", "150"]);
        let slot = args.iter().position(|a| a == key).unwrap();
        args[slot + 1] = value.to_owned();
        assert_eq!(
            f.rejected(&strs("create-bolt-group", &args)),
            "INVALID_ARGUMENT",
            "{key}"
        );
    }

    // A part the shank never crosses: a plate parked above and beside the row.
    let off = f.ok(&owned(
        "create-plate",
        &[
            "--name",
            "Off",
            "--new-id",
            "019a7bf0-0000-7000-8000-0000007100f4",
            "--width",
            "1000",
            "--length",
            "500",
            "--thickness",
            "10",
            "--translation",
            "0,300,30",
        ],
    ));
    let off = text(at(&off, &["plate"]), "element_id");
    let args = f.group_args(
        GROUP2,
        &[parts[0].clone(), off],
        WASHERED,
        &["--spacings", "150"],
    );
    assert_eq!(
        f.rejected(&strs("create-bolt-group", &args)),
        "INVALID_ARGUMENT"
    );

    // An assembly part, a repeated part, a taken identity, and exclusive spacing forms.
    let assembly = f.ok(&owned("create-assembly", &["--name", "Frame"]));
    let assembly = text(&assembly, "element_id");
    let args = f.group_args(
        GROUP2,
        &[parts[0].clone(), assembly],
        WASHERED,
        &["--spacings", "150"],
    );
    assert_eq!(
        f.rejected(&strs("create-bolt-group", &args)),
        "UNSUPPORTED_GEOMETRY"
    );
    let args = f.group_args(
        GROUP2,
        &[parts[0].clone(), parts[0].clone()],
        WASHERED,
        &["--spacings", "150"],
    );
    assert_eq!(
        f.rejected(&strs("create-bolt-group", &args)),
        "INVALID_ARGUMENT"
    );
    let args = f.group_args(GROUP, &parts, WASHERED, &["--spacings", "150"]);
    assert_eq!(
        f.rejected(&strs("create-bolt-group", &args)),
        "DUPLICATE_ID"
    );
    let args = f.group_args(
        GROUP2,
        &parts,
        WASHERED,
        &["--spacings", "150", "--count", "3", "--pitch", "120"],
    );
    assert_eq!(
        f.rejected(&strs("create-bolt-group", &args)),
        "INVALID_ARGUMENT"
    );
    let args = f.group_args(GROUP2, &parts, WASHERED, &["--pitch", "120"]);
    assert_eq!(
        f.rejected(&strs("create-bolt-group", &args)),
        "INVALID_ARGUMENT"
    );
    assert_eq!(f.groups().len(), 1);
}

#[test]
fn none_writes_no_part_and_a_member_part_refuses_generate() {
    let mut f = Fixture::new();
    let parts = f.parts();
    let plate = parts[0].clone();

    // The screw's default writes no part: the footprint is the quiet A14.3 one and the plate
    // keeps its mesh.
    let mesh_before = mesh_of(&f, &plate);
    let args = f.group_args(
        GROUP,
        &parts,
        SCREW,
        &["--spacings", "150", "--washer-under-head", "false"],
    );
    let quiet = f.ok(&strs("create-bolt-group", &args));
    assert_eq!(strings(&quiet, "changed_layers"), ["authored.usda"]);
    assert_eq!(entries(&quiet, "writes").len(), 8);
    assert_eq!(text(&f.groups()[0], "hole_mode"), "none");
    assert!(matches!(
        f.groups()[0].get("hole_clearance_mm"),
        Ok(Json::Null)
    ));
    assert_eq!(mesh_of(&f, &plate), mesh_before);
    assert!(holes_of(&f, &plate).is_empty());

    // An explicit generate overrides the screw's default and cuts the holes.
    let args = f.group_args(
        GROUP2,
        &parts,
        SCREW,
        &[
            "--spacings",
            "150",
            "--washer-under-head",
            "false",
            "--hole-mode",
            "generate",
        ],
    );
    let forced = f.ok(&strs("create-bolt-group", &args));
    assert_eq!(
        strings(&forced, "changed_layers"),
        Fixture::mesh_changed(&parts, false, true)
    );
    let holes = holes_of(&f, &plate);
    assert_eq!(holes.len(), 2);
    for hole in &holes {
        assert_eq!(text(hole, "generated_by"), GROUP2);
    }
    // A generating group stores its resolved clearance; the quiet one stores none.
    assert!(matches!(
        f.groups()[1].get("hole_clearance_mm"),
        Ok(Json::String(_))
    ));

    // A member the decision cannot serve refuses generate wholesale (the F06 member-hole
    // amendment): a polybeam has no straight body for the records, so the group is refused
    // with nothing written, plates included. With hole_mode none the length is face-exact
    // (issue 519 defect B): the pack grips 30 mm along the shank (the plates inside that
    // span), so the screw's requirement is 30 + head 6 + protrusion 2 = 38 and the 40 mm
    // standard covers it.
    let profile = text(
        at(
            &f.ok(&owned(
                "define-profile",
                &["--width", "100", "--height", "10"],
            )),
            &["definition"],
        ),
        "digest",
    );
    let beam = text(
        at(
            &f.ok(&owned(
                "create-polybeam",
                &[
                    "--points",
                    "0,250,25;500,250,25;1000,125,25",
                    "--profile-digest",
                    &profile,
                ],
            )),
            &["member"],
        ),
        "element_id",
    );
    let mut crossed = parts.clone();
    crossed.push(beam);
    let args = f.group_args(
        "019a7bf0-0000-7000-8000-000000710003",
        &crossed,
        WASHERED,
        &["--spacings", "150"],
    );
    assert_eq!(
        f.rejected(&strs("create-bolt-group", &args)),
        "UNSUPPORTED_GEOMETRY"
    );
    let mut args = f.group_args(
        "019a7bf0-0000-7000-8000-000000710003",
        &crossed,
        SCREW,
        &["--spacings", "150", "--washer-under-head", "false"],
    );
    args.extend([
        "--hole-mode".to_owned(),
        "none".to_owned(),
        "--op-id".to_owned(),
        "019a7bf0-0000-7000-8000-0000007100d1".to_owned(),
    ]);
    f.ok(&strs("create-bolt-group", &args));
    let group = f
        .groups()
        .into_iter()
        .find(|g| text(g, "id") == "019a7bf0-0000-7000-8000-000000710003")
        .expect("the screw group over the polybeam lists back");
    assert_eq!(text(&group, "length_mm"), "40");
}

#[test]
fn holes_are_removed_with_the_group_and_refuse_separate_edits() {
    let mut f = Fixture::new();
    let parts = f.parts();
    let plate = parts[0].clone();

    f.group(GROUP, &parts);
    assert_eq!(holes_of(&f, &plate).len(), 2);

    // A generated hole refuses its own edit and removal; the typed refusal names the group
    // through the record, and a hand-placed hole on the same plate still works.
    let hole = &holes_of(&f, &plate)[0];
    let record = text(hole, "operation_id");
    assert_eq!(
        f.rejected(&owned(
            "remove-hole",
            &["--id", &plate, "--operation-id", &record]
        )),
        "DEPENDENCY_CONFLICT"
    );
    assert_eq!(
        f.rejected(&owned(
            "update-hole",
            &[
                "--id",
                &plate,
                "--operation-id",
                &record,
                "--hole-round",
                "150,250,20"
            ]
        )),
        "DEPENDENCY_CONFLICT"
    );
    let manual = f.ok(&owned(
        "add-hole",
        &[
            "--id",
            &plate,
            "--operation-id",
            "019a7bf0-0000-7000-8000-0000007100e1",
            "--hole-round",
            "500,100,20",
        ],
    ));
    assert_eq!(
        at(&manual, &["element", "hole_records"])
            .array()
            .unwrap()
            .len(),
        3
    );

    // Turning generate off removes exactly the group's holes and keeps the manual one.
    f.ok(&f_args_edit(GROUP, &["--hole-mode", "none"], &[]));
    let holes = holes_of(&f, &plate);
    assert_eq!(holes.len(), 1);
    assert!(matches!(holes[0].get("generated_by"), Ok(Json::Null)));

    // Deleting the group removes its holes from the plates in the same revision.
    let mut args = f.group_args(GROUP2, &parts, WASHERED, &["--spacings", "150"]);
    args.extend([
        "--op-id".to_owned(),
        "019a7bf0-0000-7000-8000-0000007100d2".to_owned(),
    ]);
    f.ok(&strs("create-bolt-group", &args));
    assert_eq!(holes_of(&f, &plate).len(), 3);
    let deleted = f.ok(&owned("delete-element", &["--id", GROUP2]));
    // The delete writes the group's removal and both parts' hole records and meshes.
    assert_eq!(
        strings(&deleted, "changed_layers"),
        Fixture::mesh_changed(&parts, false, false)
    );
    let holes = holes_of(&f, &plate);
    assert_eq!(holes.len(), 1, "only the manual hole stays");
    for hole in &holes {
        assert!(matches!(hole.get("generated_by"), Ok(Json::Null)));
    }
}

/// The hole records of one member as `inspect-elements` lists them.
fn member_holes_of(f: &Fixture, member: &str) -> Vec<Json> {
    let inspected = f.ok(&strs("inspect-elements", &[]));
    let members = at(&inspected, &["members"]).array().unwrap().to_vec();
    let record = members
        .iter()
        .find(|p| text(p, "element_id") == member)
        .expect("inspected member is present");
    at(record, &["hole_records"]).array().unwrap().to_vec()
}

/// The mesh digest of one member, so a generated hole shows in the derived layer.
fn member_mesh_of(f: &Fixture, member: &str) -> String {
    let inspected = f.ok(&strs("inspect-elements", &[]));
    let members = at(&inspected, &["members"]).array().unwrap().to_vec();
    let record = members
        .iter()
        .find(|p| text(p, "element_id") == member)
        .expect("inspected member is present");
    text(record, "mesh_digest")
}

/// The generating groups of one inspected element's records: `None` for a hand-placed one.
fn owners_of(records: &[Json]) -> Vec<Option<String>> {
    records
        .iter()
        .map(|r| {
            r.get("generated_by")
                .unwrap()
                .string()
                .ok()
                .map(str::to_owned)
        })
        .collect()
}

/// The persisted group and both drilled parts, excluding the revision envelope.
/// Undo and redo publish new revisions even when these three records match exactly.
#[derive(Debug, PartialEq)]
struct JointSnapshot {
    group: Json,
    plate: Json,
    member: Json,
}

fn joint_snapshot(f: &Fixture) -> JointSnapshot {
    let inspected = f.ok(&strs("inspect-elements", &[]));
    let only = |records: &[Json]| {
        assert_eq!(records.len(), 1);
        records[0].clone()
    };
    JointSnapshot {
        group: only(&f.groups()),
        plate: only(list(&inspected, "plates")),
        member: only(list(&inspected, "members")),
    }
}

/// A14.4 allocates one serial across plates then members, even with the member first
/// in the parts list. Every new edit replaces the old records under the same owner.
fn check_joint(snapshot: &JointSnapshot, op: &str, stations: &[f64]) {
    let JointSnapshot {
        group,
        plate,
        member,
    } = snapshot;
    assert_eq!(text(group, "id"), GROUP);
    assert_eq!(
        strings(group, "parts"),
        [text(member, "element_id"), text(plate, "element_id")]
    );
    assert_eq!(text(group, "count"), stations.len().to_string());
    assert_eq!(text(group, "hole_mode"), "generate");
    assert_eq!(text(group, "length_mm"), "60");
    let centres: Vec<_> = stations.iter().map(|&x| [x, 250.0]).collect();
    check_holes(plate, member, GROUP, op, &centres);
    check_removed_volume(member, 2_000_000.0, 20.0, stations.len());
}

/// The first two arguments are in serial order, regardless of the order in --parts.
fn check_holes(plate: &Json, member: &Json, group: &str, op: &str, centres: &[[f64; 2]]) {
    let op = beamcraft_model::id::OpId::parse(op).unwrap();
    let plate_holes = list(plate, "hole_records");
    let member_holes = list(member, "hole_records");
    assert_eq!(plate_holes.len(), centres.len());
    assert_eq!(member_holes.len(), centres.len());
    assert!(member_holes.iter().all(|h| text(h, "extent") == "range"));
    for (serial, hole) in plate_holes.iter().chain(member_holes).enumerate() {
        assert_eq!(text(hole, "generated_by"), group);
        let expected = steel::model::command::derived_op_id(op, serial).unwrap();
        assert_eq!(text(hole, "operation_id"), expected.to_string());
    }
    // The synthetic 12 mm bolt has 1.5 mm clearance. Check the actual polygons in the
    // fixed plate frame, independently of the group's reported positions.
    let polygons = list(plate, "holes_mm");
    assert_eq!(polygons.len(), centres.len());
    for (polygon, [x, y]) in polygons.iter().zip(centres) {
        let points = polygon.array().unwrap();
        assert!(points.len() >= 3);
        for point in points {
            let xy = point.array().unwrap();
            let radius = (xy[0].float().unwrap() - x).hypot(xy[1].float().unwrap() - y);
            assert!(
                (radius - 6.75).abs() < 1e-8,
                "wrong hole at ({x}, {y}): {point:?}"
            );
        }
    }
}

/// The synthetic 13.5 mm holes are inscribed polygons. Allow 1% for faceting.
fn check_removed_volume(part: &Json, solid: f64, thickness: f64, count: usize) {
    let removed = solid - at(part, &["quantities", "volume", "mm3"]).float().unwrap();
    let exact = count as f64 * std::f64::consts::PI * 6.75_f64.powi(2) * thickness;
    assert!(
        (0.99 * exact..=exact).contains(&removed),
        "{removed} vs {exact}"
    );
}

#[test]
fn a_bolt_row_follows_its_main_member_through_edits_retries_and_undo_redo() {
    const CREATE: &str = "019a7bf0-0000-7000-8000-000000946005";
    const EDIT: &str = "019a7bf0-0000-7000-8000-000000946006";
    const MOVE: &str = "019a7bf0-0000-7000-8000-000000946007";
    let mut f = Fixture::new();
    let plate = f.plate("019a7bf0-0000-7000-8000-000000946001", "0");
    let profile = f.ok(&owned(
        "define-profile",
        &["--width", "100", "--height", "20"],
    ));
    let digest = text(at(&profile, &["definition"]), "digest");
    let member = f.ok(&owned(
        "create-member",
        &[
            "--start",
            "0,250,20",
            "--end",
            "1000,250,20",
            "--profile-digest",
            &digest,
        ],
    ));
    let beam = text(at(&member, &["member"]), "element_id");
    f.fork();
    let create = |other: &str| {
        let args = f.group_args(
            GROUP,
            &[beam.clone(), other.to_owned()],
            WASHERED,
            &["--count", "3", "--pitch", "120", "--op-id", CREATE],
        );
        strs("create-bolt-group", &args)
    };
    assert_eq!(f.rejected(&create(GROUP2)), "NOT_FOUND");
    f.ok(&create(&plate));
    let created = joint_snapshot(&f);
    check_joint(&created, CREATE, &[100.0, 220.0, 340.0]);
    assert_eq!(strings(&created.group, "spacings_mm"), ["120", "120"]);

    // One edit removes the third fastener and moves the second on both parts.
    let edit = |spacing: &str| f_args_edit(GROUP, &["--spacings", spacing], &[("--op-id", EDIT)]);
    f.ok(&edit("150"));
    let edited = joint_snapshot(&f);
    check_joint(&edited, EDIT, &[100.0, 250.0]);
    assert_eq!(strings(&edited.group, "spacings_mm"), ["150"]);
    assert_eq!(
        text(&edited.group, "fastener"),
        text(&created.group, "fastener")
    );
    let head = f.head();
    assert_eq!(text(&f.ok(&edit("150")), "outcome"), "bolt_group_replayed");
    assert_eq!(f.head(), head);
    assert_eq!(f.rejected(&edit("160")), "OP_ID_REUSE");
    f.undo();
    assert_eq!(joint_snapshot(&f), created);
    f.redo();
    assert_eq!(joint_snapshot(&f), edited);

    // Only the fixed plate sees its holes move in local coordinates.
    let shift = |to: &str| {
        owned(
            "update-element",
            &["--id", &beam, "--move-from", "0,0,0", "--move-to", to],
        )
    };
    let mut movement = shift("40,0,0");
    movement.extend(["--op-id".to_owned(), MOVE.to_owned()]);
    f.ok(&movement);
    let moved = joint_snapshot(&f);
    check_joint(&moved, MOVE, &[140.0, 290.0]);
    assert_eq!(strings(&moved.group, "point1_mm"), ["40", "250", "0"]);
    assert_eq!(strings(&moved.group, "point2_mm"), ["640", "250", "0"]);
    assert_eq!(
        at(&moved.member, &["placement", "translation_mm"])
            .array()
            .unwrap()[0]
            .float()
            .unwrap(),
        40.0
    );
    assert_ne!(
        text(&moved.plate, "mesh_digest"),
        text(&edited.plate, "mesh_digest")
    );
    assert_eq!(
        text(&moved.member, "mesh_digest"),
        text(&edited.member, "mesh_digest")
    );
    assert_eq!(f.rejected(&shift("2000,0,0")), "INVALID_ARGUMENT");
    assert_eq!(
        f.rejected(&f_args_edit(GROUP, &["--spacings", "0"], &[])),
        "INVALID_ARGUMENT"
    );
    assert_eq!(joint_snapshot(&f), moved);
    f.undo();
    assert_eq!(joint_snapshot(&f), edited);
    f.redo();
    assert_eq!(joint_snapshot(&f), moved);
}

#[test]
fn a_straight_member_takes_generated_holes_through_its_wall() {
    let mut f = Fixture::new();
    let parts = f.parts();
    let plate = parts[0].clone();

    // The member: a 100 x 20 bar along X at y = 250, its wall z 35..55 sits 15 mm above
    // the plates. The shank crosses plates then the wall, and the nut seats on the wall's
    // top face 40 mm from the bearing plane.
    let profile = text(
        at(
            &f.ok(&owned(
                "define-profile",
                &["--width", "100", "--height", "20"],
            )),
            &["definition"],
        ),
        "digest",
    );
    let beam = text(
        at(
            &f.ok(&owned(
                "create-member",
                &[
                    "--start",
                    "0,250,45",
                    "--end",
                    "3000,250,45",
                    "--profile-digest",
                    &profile,
                ],
            )),
            &["member"],
        ),
        "element_id",
    );
    let mesh_before = member_mesh_of(&f, &beam);
    let mut joint = parts.clone();
    joint.push(beam.clone());

    // The create writes one range record per crossing fastener on the member in the same
    // revision, owned by the group, and rewrites the member's derived mesh.
    let mut args = f.group_args(GROUP, &joint, WASHERED, &["--spacings", "150"]);
    args.extend([
        "--op-id".to_owned(),
        "019a7bf0-0000-7000-8000-0000007100d3".to_owned(),
    ]);
    f.ok(&strs("create-bolt-group", &args));
    let records = member_holes_of(&f, &beam);
    assert_eq!(records.len(), 2, "one per fastener at x = 100, 250");
    for (ordinal, record) in records.iter().enumerate() {
        assert_eq!(text(record, "generated_by"), GROUP);
        assert_eq!(text(record, "extent"), "range", "only the crossed wall");
        assert_eq!(at(record, &["ordinal"]).unsigned().unwrap(), ordinal as u64);
    }
    assert_ne!(member_mesh_of(&f, &beam), mesh_before);
    // The plates keep their own records: nothing spilled over.
    assert_eq!(
        owners_of(&holes_of(&f, &plate)),
        vec![Some(GROUP.to_owned()), Some(GROUP.to_owned())]
    );

    // A retry of the accepted operation replays over its own member records.
    let again = f.ok(&strs("create-bolt-group", &args));
    assert_eq!(text(&again, "outcome"), "bolt_group_replayed");

    // A generated member record refuses its own edit and removal (DV-REL-009); a
    // hand-placed hole on the same member still works.
    let record = text(&records[0], "operation_id");
    assert_eq!(
        f.rejected(&owned(
            "remove-hole",
            &["--id", &beam, "--operation-id", &record]
        )),
        "DEPENDENCY_CONFLICT"
    );
    assert_eq!(
        f.rejected(&owned(
            "update-hole",
            &[
                "--id",
                &beam,
                "--operation-id",
                &record,
                "--axis-point",
                "0,0,200",
                "--axis-direction",
                "0,1,0",
                "--diameter",
                "20"
            ]
        )),
        "DEPENDENCY_CONFLICT"
    );
    f.ok(&owned(
        "add-hole",
        &[
            "--id",
            &beam,
            "--operation-id",
            "019a7bf0-0000-7000-8000-0000007100e1",
            "--axis-point",
            "0,0,200",
            "--axis-direction",
            "0,1,0",
            "--diameter",
            "10",
        ],
    ));
    let records = member_holes_of(&f, &beam);
    assert_eq!(records.len(), 3);
    assert_eq!(owners_of(&records)[2], None);

    // The edit regenerates the member's records at the new stations and keeps the
    // hand-placed one; the identities are new and the ordinals fresh, so the replay
    // order puts the manual record first.
    f.ok(&f_args_edit(GROUP, &["--offset-start", "300"], &[]));
    let records = member_holes_of(&f, &beam);
    assert_eq!(records.len(), 3);
    assert_eq!(owners_of(&records)[0], None);
    assert_eq!(owners_of(&records)[1], Some(GROUP.to_owned()));
    assert_ne!(text(&records[1], "operation_id"), record);

    // Turning generate off removes exactly the group's member records and keeps the
    // hand-placed one; the group's plate records go with it.
    f.ok(&f_args_edit(GROUP, &["--hole-mode", "none"], &[]));
    let records = member_holes_of(&f, &beam);
    assert_eq!(records.len(), 1);
    assert!(matches!(records[0].get("generated_by"), Ok(Json::Null)));
    assert!(holes_of(&f, &plate).is_empty());

    // A second generating group over the plate and the member drills both again; deleting
    // it removes its member records in the same revision, and undo brings them back as
    // one unit.
    let joint2 = vec![plate.clone(), beam.clone()];
    let mut args = f.group_args(GROUP2, &joint2, WASHERED, &["--spacings", "150"]);
    args.extend([
        "--op-id".to_owned(),
        "019a7bf0-0000-7000-8000-0000007100d4".to_owned(),
    ]);
    f.ok(&strs("create-bolt-group", &args));
    let records = member_holes_of(&f, &beam);
    assert_eq!(records.len(), 3);
    assert_eq!(owners_of(&records)[2], Some(GROUP2.to_owned()));
    f.ok(&owned("delete-element", &["--id", GROUP2]));
    let records = member_holes_of(&f, &beam);
    assert_eq!(records.len(), 1, "only the manual hole stays");
    f.undo();
    let records = member_holes_of(&f, &beam);
    assert_eq!(records.len(), 3, "undo restores the group's member records");
    // The records replay in ordinal order: the manual hole predates the second group's.
    assert_eq!(owners_of(&records)[0], None);
    assert_eq!(owners_of(&records)[1], Some(GROUP2.to_owned()));
    assert_eq!(owners_of(&records)[2], Some(GROUP2.to_owned()));
}

/// The knee brace of #505: a beam whose placement turns it 40 degrees off the vertical and a
/// gusset plate whose placement stands it up out of its local XY plane take a bolt group with
/// `hole_mode = none`. The group commits and lists back with exit 0 and no
/// `UNSUPPORTED_GEOMETRY`: a rotated part is bounded by its placement, never refused.
#[test]
fn a_knee_brace_group_attaches_to_rotated_parts() {
    let f = Fixture::new();
    let profile = text(
        f.ok(&owned(
            "define-profile",
            &["--width", "60", "--height", "60"],
        ))
        .get("definition")
        .unwrap(),
        "digest",
    );
    // The brace's local axis runs along +Z; the placement turns it 40 degrees about +Y and
    // stands it at (100, 0, 1100), so its world axis runs from (100, 0, 1100) to about
    // (614, 0, 1713) and ends near the gusset.
    let brace = text(
        at(
            &f.ok(&owned(
                "create-member",
                &[
                    "--kind",
                    "beam",
                    "--name",
                    "B1",
                    "--new-id",
                    BRACE,
                    "--start",
                    "0,0,0",
                    "--end",
                    "0,0,800",
                    "--orientation-xyzw",
                    "0,0.3420201433256687,0,0.9396926207859084",
                    "--translation",
                    "100,0,1100",
                    "--profile-digest",
                    &profile,
                ],
            )),
            &["member"],
        ),
        "element_id",
    );
    // The plate is authored in its local XY; the 90-degree placement about +X stands it up in
    // the world XZ plane with its 12 mm thickness running toward -Y, so the plate occupies
    // x in [450, 850], y in [-12, 0], z in [1400, 1800].
    let gusset = text(
        at(
            &f.ok(&owned(
                "create-plate",
                &[
                    "--name",
                    "PL1",
                    "--new-id",
                    GUSSET,
                    "--width",
                    "400",
                    "--length",
                    "400",
                    "--thickness",
                    "12",
                    "--orientation-xyzw",
                    "0.7071067811865476,0,0,0.7071067811865476",
                    "--translation",
                    "450,0,1400",
                ],
            )),
            &["plate"],
        ),
        "element_id",
    );

    // A row of two fasteners along +X at y = -6.5 (inside the gusset's thickness), crossing
    // both rotated parts.
    let created = f.ok(&owned(
        "create-bolt-group",
        &[
            "--name",
            "BG1",
            "--new-id",
            GROUP3,
            "--parts",
            &format!("{brace},{gusset}"),
            "--fastener-library",
            SYNTHETIC,
            "--designation",
            WASHERED,
            "--point1",
            "500,-6.5,1600",
            "--point2",
            "650,-6.5,1600",
            "--plane-normal",
            "0,1,0",
            "--offset-start",
            "25",
            "--pitch",
            "100",
            "--count",
            "2",
            "--hole-mode",
            "none",
        ],
    ));
    assert_eq!(text(&created, "outcome"), "bolt_group_committed");
    assert_eq!(text(&created, "element_id"), GROUP3);

    // The same head reads back through the listing: exit 0, the group with its parts.
    let listed = f.groups();
    let group = listed
        .iter()
        .find(|g| text(g, "id") == GROUP3)
        .expect("the created group lists back");
    assert_eq!(strings(group, "parts"), [brace.clone(), gusset.clone()]);
    assert_eq!(text(group, "hole_mode"), "none");
    // The length is face-exact (issue 519 defect B): the first shank grips 36.5 mm of real
    // material (from its bearing inside the brace to the far face; the gusset lies inside that
    // span), so the requirement is 36.5 + washer 2 + nut 9 + protrusion 3 = 50.5 and the
    // smallest covering standard length is 60. The brace's conservative box reaches 48.9 mm
    // along the shank, whose requirement of 62.9 would demand the 80 mm entry.
    assert_eq!(text(group, "length_mm"), "60");
}

/// Issue 544: a bolt group belongs to its main part. Moving the main part carries the row
/// with it and regenerates the other parts' holes; moving another part keeps the fasteners
/// and regenerates that part's holes; parts moved apart, and a mirror, refuse with nothing
/// written; each follow is one undo unit, and moving back restores every mesh exactly.
#[test]
fn a_group_follows_its_main_part_and_never_comes_apart() {
    let mut f = Fixture::new();
    let parts = f.parts();
    let (low, high) = (parts[0].clone(), parts[1].clone());
    // The upper plate is the main part.
    let group = "019a7bf0-0000-7000-8000-0000007105a1";
    f.group(group, &[high.clone(), low.clone()]);
    let (low_mesh, high_mesh) = (mesh_of(&f, &low), mesh_of(&f, &high));
    let points = |f: &Fixture| {
        let g = f.groups()[0].clone();
        (strings(&g, "point1_mm"), strings(&g, "point2_mm"))
    };

    // The main part moves +50 along x: the row follows exactly, the fasteners stay in their
    // holes, and the lower plate's holes are regenerated under them.
    f.ok(&owned(
        "update-element",
        &["--id", &high, "--move-from", "0,0,0", "--move-to", "50,0,0"],
    ));
    assert_eq!(
        points(&f),
        (
            vec!["50".to_owned(), "250".to_owned(), "0".to_owned()],
            vec!["650".to_owned(), "250".to_owned(), "0".to_owned()]
        )
    );
    for part in [&low, &high] {
        let holes = holes_of(&f, part);
        assert_eq!(holes.len(), 2, "{part}");
        assert!(holes.iter().all(|h| text(h, "generated_by") == group));
    }
    assert_ne!(mesh_of(&f, &low), low_mesh, "the lower plate's holes moved");
    // The follow is one undo unit with the move.
    f.undo();
    assert_eq!(
        points(&f),
        (
            vec!["0".to_owned(), "250".to_owned(), "0".to_owned()],
            vec!["600".to_owned(), "250".to_owned(), "0".to_owned()]
        )
    );
    assert_eq!(mesh_of(&f, &low), low_mesh);

    // Another part moves: the fasteners stay, and that part's holes are regenerated in its
    // own frame; moving it back by an absolute placement restores its mesh exactly.
    f.ok(&owned(
        "update-element",
        &["--id", &low, "--move-from", "0,0,0", "--move-to", "0,40,0"],
    ));
    assert_eq!(
        points(&f),
        (
            vec!["0".to_owned(), "250".to_owned(), "0".to_owned()],
            vec!["600".to_owned(), "250".to_owned(), "0".to_owned()]
        )
    );
    assert_ne!(mesh_of(&f, &low), low_mesh);
    assert_eq!(
        mesh_of(&f, &high),
        high_mesh,
        "the main part's holes did not move"
    );
    f.ok(&owned(
        "update-element",
        &["--id", &low, "--translation", "0,0,0"],
    ));
    assert_eq!(mesh_of(&f, &low), low_mesh);
    assert_eq!(mesh_of(&f, &high), high_mesh);

    // Moved apart, the lower plate would no longer be crossed: the whole edit refuses and
    // the head keeps the node together.
    f.rejected(&owned(
        "update-element",
        &[
            "--id",
            &high,
            "--move-from",
            "0,0,0",
            "--move-to",
            "2000,0,0",
        ],
    ));
    // A mirror is not rigid: it refuses on a bolted part.
    assert_eq!(
        f.rejected(&owned(
            "update-element",
            &[
                "--id",
                &low,
                "--mirror-point",
                "500,0,0",
                "--mirror-normal",
                "1,0,0",
            ],
        )),
        "DEPENDENCY_CONFLICT"
    );
}

#[test]
fn a_framed_plate_in_a_bolt_group_refuses_instead_of_reading_a_wrong_slab() {
    // The review on the 1111 batch: a framed (out-of-plane contour) plate carries its
    // material along its contour frame, not the element-local Z the bolt slice's slab and
    // world bounds assume, so the bearing and generated-hole decisions would read the wrong
    // slab. The group refuses honestly; the frame-aware bolt slice is a documented
    // follow-up.
    let mut f = Fixture::new();
    let flat = f.plate("019a7bf0-0000-7000-8000-0000007100f4", "0");
    // A framed plate: an exactly rectangular contour lifted out of z = 0 (A12.3/P13).
    let framed = text(
        at(
            &f.ok(&owned(
                "create-plate",
                &[
                    "--name",
                    "F",
                    "--new-id",
                    "019a7bf0-0000-7000-8000-0000007100f5",
                    "--contour",
                    "0,0,0;200,0,100;200,100,100;0,100,0",
                    "--thickness",
                    "10",
                ],
            )),
            &["plate"],
        ),
        "element_id",
    );
    f.fork();
    assert_eq!(
        f.rejected(&strs(
            "create-bolt-group",
            &f.group_args(
                "019a7bf0-0000-7000-8000-000000710004",
                &[flat, framed],
                WASHERED,
                &["--spacings", "150"],
            ),
        )),
        "UNSUPPORTED_GEOMETRY"
    );
}

#[test]
fn a_hole_group_drills_its_own_diameter_and_slots_without_any_fastener() {
    let f = Fixture::new();
    let single = f.plate("019a7bf0-0000-7000-8000-0000007100e1", "0");
    let volume = |f: &Fixture| {
        let inspected = f.ok(&strs("inspect-elements", &[]));
        let plates = at(&inspected, &["plates"]).array().unwrap().to_vec();
        let record = plates
            .iter()
            .find(|p| text(p, "element_id") == single)
            .unwrap()
            .clone();
        at(&record, &["quantities", "volume", "mm3"])
            .float()
            .unwrap()
    };
    let blank = volume(&f);
    // A hole group names no fastener: the library and the designation are left out.
    let with_fastener = f.group_args(
        GROUP,
        std::slice::from_ref(&single),
        WASHERED,
        &[
            "--spacings",
            "150",
            "--hole-mode",
            "only",
            "--hole-diameter",
            "26",
        ],
    );
    let args: Vec<String> = with_fastener
        .chunks(2)
        .filter(|pair| !matches!(pair[0].as_str(), "--fastener-library" | "--designation"))
        .flatten()
        .cloned()
        .collect();
    // Naming a fastener, or leaving out the diameter, is refused.
    assert_eq!(
        f.rejected(&strs("create-bolt-group", &with_fastener)),
        "INVALID_ARGUMENT"
    );
    let no_diameter: Vec<String> = args
        .chunks(2)
        .filter(|pair| pair[0] != "--hole-diameter")
        .flatten()
        .cloned()
        .collect();
    assert_eq!(
        f.rejected(&strs("create-bolt-group", &no_diameter)),
        "INVALID_ARGUMENT"
    );
    let created = f.ok(&strs("create-bolt-group", &args));
    assert_eq!(text(&created, "outcome"), "bolt_group_committed");
    let listed = created.get("bolt_groups").unwrap().array().unwrap();
    assert_eq!(text(&listed[0], "hole_mode"), "only");
    assert_eq!(text(&listed[0], "hole_diameter_mm"), "26");
    assert_eq!(text(&listed[0], "hole_type"), "round");
    assert!(matches!(listed[0].get("fastener"), Ok(Json::Null)));
    assert!(matches!(listed[0].get("hole_clearance_mm"), Ok(Json::Null)));
    assert_eq!(holes_of(&f, &single).len(), 2);
    // Two round 26 mm holes through the 10 mm plate (the inscribed polygon, within 1%).
    let round = blank - volume(&f);
    let exact = 2.0 * std::f64::consts::PI * 13.0 * 13.0 * 10.0;
    assert!(round < exact && round > exact * 0.99, "{round} vs {exact}");

    // No 3D bolt hardware is emitted into the model view for a hole group.
    let view =
        beamcraft_commands::view::inspect_store(f.shared.root.join("store").to_str().unwrap())
            .unwrap();
    assert!(
        view.snapshot
            .elements()
            .iter()
            .all(|e| e.id.to_string() != GROUP),
        "a hole group must emit no 3D fastener mesh"
    );

    // Slotting the holes across the row keeps the diameter as the width and cuts more.
    let slotted = f.ok(&owned(
        "update-bolt-group",
        &[
            "--target",
            GROUP,
            "--hole-type",
            "slotted",
            "--slot-length",
            "40",
            "--slot-axis",
            "y",
        ],
    ));
    let listed = slotted.get("bolt_groups").unwrap().array().unwrap();
    assert_eq!(text(&listed[0], "hole_type"), "slotted");
    assert_eq!(text(&listed[0], "slot_length_mm"), "40");
    assert_eq!(text(&listed[0], "slot_axis"), "y");
    assert_eq!(text(&listed[0], "hole_diameter_mm"), "26");
    assert_eq!(holes_of(&f, &single).len(), 2);
    let slot = blank - volume(&f);
    let exact_slot = 2.0 * (26.0 * 14.0 + std::f64::consts::PI * 13.0 * 13.0) * 10.0;
    assert!(
        slot < exact_slot && slot > exact_slot * 0.99,
        "{slot} vs {exact_slot}"
    );
    // A slot no longer than the hole is refused.
    assert_eq!(
        f.rejected(&owned(
            "update-bolt-group",
            &[
                "--target",
                GROUP,
                "--hole-type",
                "slotted",
                "--slot-length",
                "26"
            ],
        )),
        "INVALID_ARGUMENT"
    );

    // `--spacings none` is one hole per row.
    let one = f.ok(&owned(
        "update-bolt-group",
        &[
            "--target",
            GROUP,
            "--spacings",
            "none",
            "--hole-type",
            "round",
        ],
    ));
    let listed = one.get("bolt_groups").unwrap().array().unwrap();
    assert!(
        listed[0]
            .get("spacings_mm")
            .unwrap()
            .array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(holes_of(&f, &single).len(), 1);

    // Deleting the hole group removes its generated holes from the single plate.
    f.ok(&owned("delete-element", &["--id", GROUP]));
    assert!(holes_of(&f, &single).is_empty());
}

#[test]
fn a_bolt_group_takes_no_hole_diameter_and_can_slot_its_holes() {
    let mut f = Fixture::new();
    let parts = f.parts();
    let sized = f.group_args(
        GROUP,
        &parts,
        WASHERED,
        &["--spacings", "150", "--hole-diameter", "26"],
    );
    assert_eq!(
        f.rejected(&strs("create-bolt-group", &sized)),
        "INVALID_ARGUMENT"
    );
    let slotted = f.group_args(
        GROUP,
        &parts,
        WASHERED,
        &[
            "--spacings",
            "150",
            "--hole-type",
            "slotted",
            "--slot-length",
            "30",
        ],
    );
    let created = f.ok(&strs("create-bolt-group", &slotted));
    let listed = created.get("bolt_groups").unwrap().array().unwrap();
    assert_eq!(text(&listed[0], "hole_type"), "slotted");
    // The slot axis defaults to along the row.
    assert_eq!(text(&listed[0], "slot_axis"), "x");
    assert_eq!(holes_of(&f, &parts[0]).len(), 2);
    assert_eq!(holes_of(&f, &parts[1]).len(), 2);
}

#[test]
fn copying_parts_carries_dependent_bolt_groups_only_when_all_parts_are_copied() {
    let mut f = Fixture::new();
    let parts = f.parts();
    let (p1, p2) = (parts[0].clone(), parts[1].clone());
    f.group(GROUP, &parts);
    assert_eq!(holes_of(&f, &p1).len(), 2);
    assert_eq!(holes_of(&f, &p2).len(), 2);

    // Copying one plate alone copies only that plate, without bolt-owned holes or the bolt group.
    let solo = f.ok(&owned(
        "copy-element",
        &["--id", &p1, "--offset", "0,700,0"],
    ));
    assert!(solo.get("bolt_groups").is_err());
    let solo_id = text(at(&solo, &["element"]), "element_id");
    assert!(
        holes_of(&f, &solo_id).is_empty(),
        "uncopied bolt group's holes must not remain as orphan holes on a solo plate copy"
    );
    assert_eq!(f.groups().len(), 1);

    // Copying both connected plates together copies both plates AND the bolt group + its holes
    // as one atomic revision and one undo step.
    let pair_ids = format!("{p1},{p2}");
    let copied = f.ok(&owned(
        "copy-element",
        &[
            "--id",
            &pair_ids,
            "--offset",
            "0,1400,0",
            "--op-id",
            "019a7bf0-0000-7000-8000-0000007100e9",
        ],
    ));
    let copied_elements = copied.get("elements").unwrap().array().unwrap();
    assert_eq!(copied_elements.len(), 2);
    let c1 = text(&copied_elements[0], "element_id");
    let c2 = text(&copied_elements[1], "element_id");
    let copied_groups = copied.get("bolt_groups").unwrap().array().unwrap();
    assert_eq!(copied_groups.len(), 1);
    let g_copy = copied_groups[0].string().unwrap().to_owned();
    assert_ne!(g_copy, GROUP);
    assert_eq!(f.groups().len(), 2);
    for (part, expected_owner) in [(&c1, &g_copy), (&c2, &g_copy)] {
        let holes = holes_of(&f, part);
        assert_eq!(holes.len(), 2);
        assert!(
            holes
                .iter()
                .all(|h| text(h, "generated_by") == *expected_owner)
        );
    }

    // Replaying the same `--op-id` is idempotent.
    let replayed = f.ok(&owned(
        "copy-element",
        &[
            "--id",
            &pair_ids,
            "--offset",
            "0,1400,0",
            "--op-id",
            "019a7bf0-0000-7000-8000-0000007100e9",
        ],
    ));
    assert_eq!(text(&replayed, "outcome"), "element_copy_replayed");
    assert_eq!(f.groups().len(), 2);

    // One undo removes both copied plates and the copied bolt group together.
    f.undo();
    assert_eq!(f.groups().len(), 1);
}

/// The world point an array of three numbers holds.
fn triple(json: &Json, key: &str) -> [f64; 3] {
    let values = at(json, &[key]).array().unwrap();
    std::array::from_fn(|i| {
        let value = &values[i];
        value
            .float()
            .unwrap_or_else(|_| value.string().unwrap().parse().unwrap())
    })
}

fn near(a: [f64; 3], b: [f64; 3]) -> bool {
    a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-6)
}

/// A joint with its row off the plane line, so a mirror that keeps the group's own `y` shows.
fn offset_joint(f: &mut Fixture) -> Vec<String> {
    let parts = f.parts();
    f.ok(&strs(
        "create-bolt-group",
        &f.group_args(
            GROUP,
            &parts,
            WASHERED,
            &[
                "--spacings",
                "150",
                "--on-plane",
                "60",
                "--row-spacings",
                "40,90",
            ],
        ),
    ));
    parts
}

#[test]
fn a_bolted_joint_is_moved_turned_and_mirrored_whole() {
    let mut f = Fixture::new();
    let parts = offset_joint(&mut f);
    let both = parts.join(",");
    let sequence = || text(&f.ok(&strs("open-revision", &[])), "sequence");
    let group = || f.groups().into_iter().next().unwrap();
    let on_plane = |g: &Json| text(g, "on_plane_mm").parse::<f64>().unwrap();
    let start = (
        sequence(),
        triple(&group(), "point1_mm"),
        on_plane(&group()),
    );
    let cases: [(&[&str], [f64; 3], f64); 3] = [
        // Far enough that the parts lose each other when they go one by one.
        (
            &["--move-from", "0,0,0", "--move-to", "9000,0,300"],
            [9000.0, 250.0, 300.0],
            1.0,
        ),
        (
            &[
                "--rotate-about",
                "5000,0,0",
                "--rotate-axis",
                "0,0,1",
                "--rotate-angle",
                "1.5707963267948966",
            ],
            [4750.0, -5000.0, 0.0],
            1.0,
        ),
        (
            &["--mirror-point", "0,-1000,0", "--mirror-normal", "0,1,0"],
            [0.0, -2250.0, 0.0],
            -1.0,
        ),
    ];
    for (options, point1, side) in cases {
        let mut args = vec!["--id", both.as_str()];
        args.extend_from_slice(options);
        let done = f.ok(&owned("transform-elements", &args));
        assert_eq!(text(&done, "outcome"), "elements_transformed", "{done:?}");
        assert_eq!(strings(&done, "parts"), parts);
        assert_eq!(strings(&done, "bolt_groups"), [GROUP]);
        let moved = group();
        assert!(near(triple(&moved, "point1_mm"), point1), "{moved:?}");
        assert_eq!(on_plane(&moved), side * start.2);
        // The rows run the other way across the mirrored line.
        let rows = if side < 0.0 {
            ["90", "40"]
        } else {
            ["40", "90"]
        };
        assert_eq!(strings(&moved, "row_spacings_mm"), rows);
        for part in &parts {
            let holes = holes_of(&f, part);
            assert_eq!(holes.len(), 6, "{options:?}");
            assert!(holes.iter().all(|h| text(h, "generated_by") == GROUP));
        }
        // One undo unit for the parts, the group and its holes.
        f.undo();
        assert!(near(triple(&group(), "point1_mm"), start.1));
        assert_eq!(on_plane(&group()), start.2);
    }
}

#[test]
fn copies_of_a_bolted_joint_are_turned_and_mirrored_with_their_group() {
    let mut f = Fixture::new();
    let parts = offset_joint(&mut f);
    let both = parts.join(",");
    let op = "019a7bf0-0000-7000-8000-0000007100ea";
    let mirror = |normal: &'static str| {
        owned(
            "copy-element",
            &[
                "--id",
                &both,
                "--mirror-point",
                "0,-1000,0",
                "--mirror-normal",
                normal,
                "--op-id",
                op,
            ],
        )
    };
    let copied = f.ok(&mirror("0,1,0"));
    assert_eq!(text(&copied, "outcome"), "element_copied");
    assert_eq!(f.groups().len(), 2, "the source keeps its group");
    let new_group = strings(&copied, "bolt_groups").remove(0);
    let copy = f
        .groups()
        .into_iter()
        .find(|g| text(g, "id") == new_group)
        .unwrap();
    assert!(near(triple(&copy, "point1_mm"), [0.0, -2250.0, 0.0]));
    for element in list(&copied, "elements") {
        assert_eq!(holes_of(&f, &text(element, "element_id")).len(), 6);
    }
    // A retry writes nothing; other content under the same operation is refused.
    let head = f.head();
    let replayed = f.ok(&mirror("0,1,0"));
    assert_eq!(text(&replayed, "outcome"), "element_copy_replayed");
    assert_eq!(f.head(), head);
    assert_eq!(f.rejected(&mirror("1,0,0")), "OP_ID_REUSE");
    f.undo();
    assert_eq!(f.groups().len(), 1);
    // A single part is turned too, and an offset beside a rotation is refused.
    let turn = [
        "--id",
        &parts[0],
        "--rotate-about",
        "0,0,0",
        "--rotate-axis",
        "0,0,1",
        "--rotate-angle",
        "3.141592653589793",
    ];
    let turned = f.ok(&owned("copy-element", &turn));
    assert_eq!(f.groups().len(), 1, "half a joint takes no bolts along");
    assert!(near(
        triple(at(&turned, &["element", "placement"]), "translation_mm"),
        [0.0; 3]
    ));
    let mut both_ways = turn.to_vec();
    both_ways.extend(["--offset", "0,0,100"]);
    assert_eq!(
        f.rejected(&owned("copy-element", &both_ways)),
        "INVALID_ARGUMENT"
    );
}

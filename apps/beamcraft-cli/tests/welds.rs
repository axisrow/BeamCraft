// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim
// Contributor-original synthetic plates, beams and welds, MPL-2.0.

//! Welds end to end: `create-weld`, `update-weld` and `welds` through the real CLI binary and committed revisions.
//! A weld is a `connection` element with its own identity, explicitly authored properties
//! (type, size, workshop or site, side) and one `connects` record towards two distinct parts. With
//! a line (A15) it has a solid, which follows the parts when the line is their contact. Wrong parts and properties are refused with nothing written; a welded part cannot
//! be deleted while the weld connects it, and a weld cannot be copied. The F04 weld assembly
//! amendment: a workshop weld under the default `assemble = auto` also joins its two parts into
//! one assembly in the same revision — a new assembly named after the main part, or the second
//! part attached to the main part's assembly — a conflicting membership refuses the whole
//! command, one undo unit removes the weld and the assembly work, and deleting the last workshop
//! weld between a part and the main part takes that part out of the assembly.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use crate::support;

use support::{at, list, text};

use beamcraft_host::{
    ids::IdSource,
    revision::{ExpectedBase, LayerEntry, NoFault, RevisionDraft, RevisionStore, Uuid7},
    storage::BlobStore,
};
use beamcraft_json::Json;

const WELD: &str = "019a7bf0-0000-7000-8000-000000600001";
const SECOND: &str = "019a7bf0-0000-7000-8000-000000600002";
const FRAME: &str = "019a7bf0-0000-7000-8000-000000600003";
const WELD_B: &str = "019a7bf0-0000-7000-8000-000000600004";
/// The pinned parts of the amendment cases; the ascending order is also the stored parts order.
const PART_A: &str = "019a7bf0-0000-7000-8000-000000600011";
const PART_B: &str = "019a7bf0-0000-7000-8000-000000600012";
const PART_C: &str = "019a7bf0-0000-7000-8000-000000600013";
/// The second, explicit assembly of the two-assembly conflict case.
const OTHER: &str = "019a7bf0-0000-7000-8000-000000600014";

struct Fixture {
    shared: support::StoreFixture,
}
impl Fixture {
    fn new() -> Self {
        Self {
            shared: support::StoreFixture::new("a06-tests"),
        }
    }

    fn run(&self, command: &str, extra: &[&str]) -> (i32, Json) {
        self.shared.run(command, extra)
    }

    fn ok(&self, command: &str, extra: &[&str]) -> Json {
        let (code, body) = self.run(command, extra);
        assert_eq!(code, 0, "{command} {extra:?}: {body:?}");
        body
    }
    fn rejected(&self, command: &str, extra: &[&str]) -> String {
        let before = self.head();
        let (code, body) = self.run(command, extra);
        assert_eq!(code, 2, "{command} {extra:?}: {body:?}");
        // A refusal writes no revision.
        assert_eq!(self.head(), before, "{command} {extra:?}");
        text(&body, "code")
    }
    fn head(&self) -> String {
        text(&self.ok("open-revision", &[]), "revision_id")
    }
    fn plate(&self) -> String {
        let body = self.ok(
            "create-plate",
            &["--width", "1000", "--length", "500", "--thickness", "10"],
        );
        text(at(&body, &["plate"]), "element_id")
    }
    fn beam(&self) -> String {
        let profile = text(
            at(
                &self.ok("define-profile", &["--width", "100", "--height", "50"]),
                &["definition"],
            ),
            "digest",
        );
        let body = self.ok(
            "create-member",
            &[
                "--start",
                "0,0,0",
                "--end",
                "3000,0,0",
                "--profile-digest",
                &profile,
            ],
        );
        text(at(&body, &["member"]), "element_id")
    }
    fn weld_args<'a>(id: &'a str, main: &'a str, secondary: &'a str) -> Vec<&'a str> {
        vec![
            "--name",
            "W1",
            "--new-id",
            id,
            "--main",
            main,
            "--secondary",
            secondary,
            "--size",
            "6",
            "--location",
            "workshop",
            "--side",
            "both",
            // The A06 core behaviour the older suites pin: the weld touches no assembly. The
            // amendment's own tests below run the default `auto`.
            "--assemble",
            "off",
        ]
    }
    fn weld(&self, id: &str, main: &str, secondary: &str) -> Json {
        self.ok("create-weld", &Self::weld_args(id, main, secondary))
    }
    /// A plate with an explicit label, so the assembly the amendment names is pinned.
    fn named_plate(&self, id: &str, name: &str) -> String {
        let body = self.ok(
            "create-plate",
            &[
                "--name",
                name,
                "--new-id",
                id,
                "--width",
                "1000",
                "--length",
                "500",
                "--thickness",
                "10",
            ],
        );
        text(at(&body, &["plate"]), "element_id")
    }
    /// The assemblies of the head.
    fn assemblies(&self) -> Vec<Json> {
        list(&self.ok("assemblies", &[]), "assemblies").to_vec()
    }
    /// A workshop weld with no `--assemble` option: the amendment default (`auto`).
    fn amendment_weld(&self, id: &str, main: &str, secondary: &str) -> Json {
        self.ok(
            "create-weld",
            &[
                "--name",
                "W",
                "--new-id",
                id,
                "--main",
                main,
                "--secondary",
                secondary,
                "--size",
                "6",
                "--location",
                "workshop",
                "--side",
                "both",
            ],
        )
    }
    /// Commits a head-based revision with edited layer text and no content verification, the way
    /// a layer edited outside BeamCraft would arrive through `commit-revision`.
    fn tamper(&self, edit: impl Fn(&str, String) -> String) {
        let store = RevisionStore::new(BlobStore::new(self.shared.root.join("store")).unwrap());
        let head = store.open().unwrap();
        let content = head.manifest().content();
        let mut ids = IdSource::system();
        let mut entries = Vec::new();
        for entry in content.entries() {
            let original = String::from_utf8(head.layer_bytes(entry.name()).unwrap()).unwrap();
            let edited = edit(entry.name(), original);
            store.blobs().publish(edited.as_bytes()).unwrap();
            entries.push(
                LayerEntry::from_bytes(entry.name(), entry.role(), edited.as_bytes()).unwrap(),
            );
        }
        let draft = RevisionDraft {
            project: content.project().clone(),
            workspace: content.workspace().clone(),
            revision: Uuid7::parse(&ids.next_id().unwrap().to_string()).unwrap(),
            op: Uuid7::parse(&ids.next_id().unwrap().to_string()).unwrap(),
            workspace_generation: content.workspace_generation() + 1,
            schema: content.schema(),
            root_layer: content.root_layer().to_owned(),
            entries,
        };
        store
            .commit_with(
                &draft,
                &ExpectedBase::Revision(head.info().revision().clone()),
                None,
                &mut NoFault,
            )
            .unwrap();
    }
    fn welds(&self) -> Vec<Json> {
        list(&self.ok("welds", &[]), "welds").to_vec()
    }
}

fn strings(json: &Json, key: &str) -> Vec<String> {
    list(json, key)
        .iter()
        .map(|v| v.string().unwrap().to_owned())
        .collect()
}
fn groups(change: &Json, key: &str) -> Vec<(String, String)> {
    list(at(change, &["footprint"]), key)
        .iter()
        .map(|e| (text(e, "target"), text(e, "group")))
        .collect()
}

#[test]
fn a_weld_authors_its_properties_and_connects_record_and_reads_its_parts() {
    let f = Fixture::new();
    let plate = f.plate();
    let beam = f.beam();
    let inspected = f.ok("inspect-elements", &[]);
    let mesh_before = text(&list(&inspected, "plates")[0], "mesh_digest");

    let created = f.weld(WELD, &plate, &beam);
    assert_eq!(text(&created, "outcome"), "weld_created");
    assert_eq!(text(&created, "element_id"), WELD);
    // No body: only the authored layer changes.
    assert_eq!(strings(&created, "changed_layers"), ["authored.usda"]);
    // The record lives with the weld: every write is the weld's own; both parts are read.
    let writes = groups(&created, "writes");
    assert_eq!(writes.len(), 7);
    assert!(writes.iter().all(|(target, _)| target == WELD));
    for part in [&plate, &beam] {
        assert!(groups(&created, "reads").contains(&(part.clone(), "lifecycle".to_owned())));
    }
    let welds = f.welds();
    assert_eq!(welds.len(), 1);
    let w = &welds[0];
    assert_eq!(text(w, "id"), WELD);
    assert_eq!(text(w, "name"), "W1");
    assert_eq!(text(w, "main"), plate);
    assert_eq!(text(w, "secondary"), beam);
    assert_eq!(text(w, "type"), "fillet");
    assert_eq!(text(w, "size_mm"), "6");
    assert_eq!(text(w, "location"), "workshop");
    assert_eq!(text(w, "side"), "both");

    // The parts' bodies are untouched and the weld adds nothing to the view.
    let inspected = f.ok("inspect-elements", &[]);
    assert_eq!(
        text(&list(&inspected, "plates")[0], "mesh_digest"),
        mesh_before
    );
    assert_eq!(list(at(&inspected, &["snapshot"]), "elements").len(), 2);

    // A retry of the same operation replays; the same id with other content is reuse.
    let op = "019a7bf0-0000-7000-8000-0000006000a1";
    let mut args = Fixture::weld_args(SECOND, &beam, &plate);
    args.extend_from_slice(&["--op-id", op]);
    let first = f.ok("create-weld", &args);
    assert_eq!(text(&first, "outcome"), "weld_created");
    let head = f.head();
    let again = f.ok("create-weld", &args);
    assert_eq!(text(&again, "outcome"), "weld_created_replayed");
    assert_eq!(f.head(), head);
    let mut other = Fixture::weld_args(SECOND, &beam, &plate);
    other[1] = "W2";
    other.extend_from_slice(&["--op-id", op]);
    assert_eq!(f.rejected("create-weld", &other), "OP_ID_REUSE");

    // DV-REL-009: a welded part is not deleted under its weld; DV-REL-011: a weld is not copied.
    assert_eq!(
        f.rejected("delete-element", &["--id", &plate]),
        "DEPENDENCY_CONFLICT"
    );
    assert_eq!(
        f.rejected("copy-element", &["--id", WELD]),
        "DEPENDENCY_CONFLICT"
    );
    for id in [WELD, SECOND] {
        let deleted = f.ok("delete-element", &["--id", id]);
        assert_eq!(text(&deleted, "kind"), "weld");
    }
    assert!(f.welds().is_empty());
    f.ok("delete-element", &["--id", &plate]);
}

#[test]
fn wrong_parts_and_properties_are_refused_with_nothing_written() {
    let f = Fixture::new();
    // No head yet: the parts cannot exist.
    let missing = "019a7bf0-0000-7000-8000-0000006000ff";
    let (code, body) = f.run("create-weld", &Fixture::weld_args(WELD, missing, FRAME));
    assert_eq!((code, text(&body, "code").as_str()), (2, "NOT_FOUND"));

    let plate = f.plate();
    let beam = f.beam();
    f.ok("create-assembly", &["--name", "Frame", "--new-id", FRAME]);
    f.weld(WELD, &plate, &beam);
    let weld = |main: &str, secondary: &str| {
        f.rejected("create-weld", &Fixture::weld_args(SECOND, main, secondary))
    };
    // DV-REL-006/007: two distinct parts.
    assert_eq!(weld(&plate, &plate), "INVALID_ARGUMENT");
    assert_eq!(weld(&plate, missing), "NOT_FOUND");
    // DV-REL-003: a weld joins plates, beams or columns; an assembly is not supported here.
    assert_eq!(weld(&plate, FRAME), "UNSUPPORTED_GEOMETRY");
    assert_eq!(weld(&plate, WELD), "INVALID_ARGUMENT");
    // A weld is not one of its own parts, and its identity must be free.
    assert_eq!(
        f.rejected("create-weld", &Fixture::weld_args(&plate, &plate, &beam)),
        "INVALID_ARGUMENT"
    );
    assert_eq!(
        f.rejected("create-weld", &Fixture::weld_args(FRAME, &plate, &beam)),
        "DUPLICATE_ID"
    );
    // Every property is authored explicitly and checked.
    let with = |key: &str, value: Option<&str>| {
        let mut args = Fixture::weld_args(SECOND, &plate, &beam);
        let at = args.iter().position(|a| *a == key);
        match (at, value) {
            (Some(i), Some(v)) => args[i + 1] = v,
            (Some(i), None) => {
                args.drain(i..i + 2);
            }
            (None, Some(v)) => args.extend_from_slice(&[key, v]),
            (None, None) => {}
        }
        f.rejected("create-weld", &args)
    };
    for key in [
        "--size",
        "--location",
        "--side",
        "--name",
        "--main",
        "--secondary",
    ] {
        assert_eq!(with(key, None), "INVALID_ARGUMENT", "{key}");
    }
    assert_eq!(with("--side", Some("left")), "INVALID_ARGUMENT");
    assert_eq!(with("--location", Some("yard")), "INVALID_ARGUMENT");
    assert_eq!(with("--size", Some("0")), "INVALID_ARGUMENT");
    assert_eq!(with("--size", Some("1000.5")), "INVALID_ARGUMENT");
    assert_eq!(with("--size", Some("NaN")), "NON_FINITE_NUMBER");
    assert_eq!(with("--type", Some("plug")), "UNSUPPORTED_GEOMETRY");
    assert_eq!(with("--size", Some("full")), "INVALID_ARGUMENT");
    assert_eq!(with("--colour", Some("red")), "INVALID_ARGUMENT");
    assert_eq!(f.welds().len(), 1);
}

#[test]
fn a_damaged_connects_record_is_refused_not_reported() {
    let f = Fixture::new();
    let plate = f.plate();
    let beam = f.beam();
    f.weld(WELD, &plate, &beam);
    let path = |id: &str| format!("</World/Steel/Parts/PRT_{}>", id.replace('-', ""));
    let full = format!("rel bim:connects = [{}, {}]", path(&plate), path(&beam));
    let single = format!("rel bim:connects = {}", path(&plate));
    f.tamper(|name, text| {
        if name == "authored.usda" {
            assert!(text.contains(&full), "{text}");
            text.replacen(&full, &single, 1)
        } else {
            text
        }
    });
    let (code, body) = f.run("welds", &[]);
    assert_eq!(
        (code, text(&body, "code").as_str()),
        (2, "DEPENDENCY_CONFLICT")
    );
    let (code, _) = f.run("create-weld", &Fixture::weld_args(SECOND, &plate, &beam));
    assert_eq!(code, 2);
}

#[test]
fn an_operation_id_replays_only_the_weld_its_own_revision_created() {
    let f = Fixture::new();
    let plate = f.plate();
    let beam = f.beam();
    let (op_a, op_b) = (
        "019a7bf0-0000-7000-8000-0000006000b1",
        "019a7bf0-0000-7000-8000-0000006000b2",
    );
    let with_op = |id: &'static str, op: &'static str| {
        let mut args = Fixture::weld_args(id, &plate, &beam);
        args.extend_from_slice(&["--op-id", op]);
        args.iter().map(|s| s.to_string()).collect::<Vec<_>>()
    };
    let first = with_op(WELD, op_a);
    f.ok("create-weld", &as_strs(&first));
    let second = with_op(SECOND, op_b);
    f.ok("create-weld", &as_strs(&second));
    // W2's arguments under op A: the head holds W2, but op A's revision created W1.
    let reused = with_op(SECOND, op_a);
    assert_eq!(f.rejected("create-weld", &as_strs(&reused)), "OP_ID_REUSE");
    // Op A's own request still replays.
    let replay = f.ok("create-weld", &as_strs(&first));
    assert_eq!(text(&replay, "outcome"), "weld_created_replayed");
}

#[test]
fn a_newer_schema_connection_stays_inert_beside_supported_welds() {
    let f = Fixture::new();
    let plate = f.plate();
    let beam = f.beam();
    f.weld(WELD, &plate, &beam);
    let newer = "        def Xform \"CON_019a7bf0000070008000000000600099\" (\n            kind = \"component\"\n        )\n        {\n            custom string bim:id = \"019a7bf0-0000-7000-8000-000000600099\"\n            custom token bim:elementKind = \"connection\"\n            custom string bim:schemaVersion = \"0.2.0\"\n            custom token bim:geometryMode = \"parametric\"\n        }\n";
    f.tamper(|name, text| {
        if name != "authored.usda" {
            return text;
        }
        let folder = text.find("\"Connections\"").unwrap();
        let at = folder + text[folder..].find('{').unwrap() + 1;
        format!("{}{newer}{}", &text[..at], &text[at..])
    });
    // Only the supported weld is reported, and new welds can still be created.
    let welds = f.welds();
    assert_eq!(welds.len(), 1);
    assert_eq!(text(&welds[0], "id"), WELD);
    f.weld(SECOND, &beam, &plate);
    assert_eq!(f.welds().len(), 2);
}

#[test]
fn a_path_weld_keeps_its_symbol_data_and_reports_the_analytic_volume() {
    let f = Fixture::new();
    let plate = f.plate();
    let beam = f.beam();
    // A weld along a world edge: a two-point polyline with symbol data.
    let op = "019a7bf0-0000-7000-8000-0000006000c1";
    let mut args = Fixture::weld_args(WELD, &plate, &beam);
    args.extend_from_slice(&[
        "--path",
        "0,0,0;0,500,0",
        "--all-around",
        "true",
        "--contour",
        "concave",
        "--op-id",
        op,
    ]);
    let created = f.ok("create-weld", &args);
    // The solid is derived data: the authored layer, the new stack entry and the weld's own
    // derived layer (U15) change.
    let mut changed = strings(&created, "changed_layers");
    changed.sort();
    let weld_layer = format!("derived/{}.usda", WELD.replace('-', ""));
    assert_eq!(
        changed,
        [
            "authored.usda".to_owned(),
            "derived.usda".to_owned(),
            weld_layer,
            "derived/geometry.usda".to_owned()
        ]
    );
    let welds = f.welds();
    let w = welds.iter().find(|w| text(w, "id") == WELD).unwrap();
    // Workshop/site and side kept exactly as authored, with the symbol data beside them.
    assert_eq!(text(w, "location"), "workshop");
    assert_eq!(text(w, "side"), "both");
    assert!(at(w, &["all_around"]).boolean().unwrap());
    assert_eq!(text(w, "contour"), "concave");
    assert_eq!(text(w, "length_mm"), "500");
    // The solid volume against the analytical value: s^2/2 * L = 6^2/2 * 500 = 9000 mm3.
    assert_eq!(text(w, "volume_mm3"), "9000");

    // The same operation replays; different symbol data under its id is reuse.
    let head = f.head();
    let again = f.ok("create-weld", &args);
    assert_eq!(text(&again, "outcome"), "weld_created_replayed");
    assert_eq!(f.head(), head);
    let mut other = Fixture::weld_args(SECOND, &plate, &beam);
    other.extend_from_slice(&[
        "--path",
        "0,0,0;0,500,0",
        "--all-around",
        "false",
        "--contour",
        "concave",
        "--op-id",
        op,
    ]);
    assert_eq!(f.rejected("create-weld", &other), "OP_ID_REUSE");

    // Symbol data without a path has no supported meaning, and a degenerate path is refused.
    let mut symbol_only = Fixture::weld_args(SECOND, &plate, &beam);
    symbol_only.extend_from_slice(&["--all-around", "true"]);
    assert_eq!(f.rejected("create-weld", &symbol_only), "INVALID_ARGUMENT");
    let mut degenerate = Fixture::weld_args(SECOND, &plate, &beam);
    degenerate.extend_from_slice(&["--path", "0,0,0;0,0,0"]);
    assert_eq!(f.rejected("create-weld", &degenerate), "INVALID_ARGUMENT");

    // An A06 weld beside the geometric one has no path and no volume.
    f.weld(SECOND, &beam, &plate);
    let welds = f.welds();
    assert_eq!(welds.len(), 2);
    let plain = welds.iter().find(|w| text(w, "id") == SECOND).unwrap();
    assert_eq!(at(plain, &["path_source"]), &Json::Null);
}

#[test]
fn a_workshop_weld_of_two_free_parts_builds_one_assembly_that_one_undo_removes() {
    let f = Fixture::new();
    let main = f.named_plate(PART_A, "Gusset");
    let second = f.named_plate(PART_B, "Flange");
    let created = f.amendment_weld(WELD, &main, &second);
    assert_eq!(text(&created, "outcome"), "weld_created");
    // The amendment's answer names the assembly it created.
    assert_eq!(text(at(&created, &["assembly"]), "role"), "created");
    assert_eq!(text(at(&created, &["assembly"]), "name"), "Gusset");
    let assembly = text(at(&created, &["assembly"]), "id");
    // The assembly is named after the main part, holds both parts and names the main part.
    let listed = f.assemblies();
    assert_eq!(listed.len(), 1);
    assert_eq!(text(&listed[0], "id"), assembly);
    assert_eq!(text(&listed[0], "name"), "Gusset");
    assert_eq!(text(&listed[0], "main"), main);
    let parts = list(&listed[0], "parts");
    assert_eq!(parts.len(), 2);
    assert_eq!(parts[0].string(), Ok(main.as_str()));
    assert_eq!(parts[1].string(), Ok(second.as_str()));
    // The whole command's footprint: the weld's groups, the assembly's, one relationship per part.
    let writes = groups(&created, "writes");
    assert_eq!(writes.len(), 16);
    assert!(writes.contains(&(assembly.clone(), "lifecycle".to_owned())));
    assert!(writes.contains(&(main.clone(), "relationship".to_owned())));
    assert!(writes.contains(&(second.clone(), "relationship".to_owned())));
    assert!(writes.iter().any(|(target, _)| target == WELD));
    // One undo unit removes the weld, the assembly and both memberships; redo brings all back.
    let undone = f.ok("undo-revision", &[]);
    assert_eq!(text(&undone, "outcome"), "revision_undone");
    assert!(f.welds().is_empty());
    assert!(f.assemblies().is_empty());
    let redone = f.ok("redo-revision", &[]);
    assert_eq!(text(&redone, "outcome"), "revision_redone");
    assert_eq!(f.welds().len(), 1);
    assert_eq!(f.assemblies().len(), 1);
    assert_eq!(list(&f.assemblies()[0], "parts").len(), 2);
}

#[test]
fn a_second_workshop_weld_attaches_the_third_part_to_the_same_assembly() {
    let f = Fixture::new();
    let main = f.named_plate(PART_A, "Gusset");
    let second = f.named_plate(PART_B, "Flange");
    let third = f.named_plate(PART_C, "Rib");
    f.amendment_weld(WELD, &main, &second);
    let joined = f.amendment_weld(WELD_B, &main, &third);
    assert_eq!(text(at(&joined, &["assembly"]), "role"), "joined");
    let assembly = text(at(&joined, &["assembly"]), "id");
    // The same assembly gained the third part; its main part did not change.
    let listed = f.assemblies();
    assert_eq!(listed.len(), 1);
    assert_eq!(text(&listed[0], "id"), assembly);
    assert_eq!(text(&listed[0], "main"), main);
    assert_eq!(list(&listed[0], "parts").len(), 3);
    // The joined command writes the weld's own groups and the third part's relationship only.
    let writes = groups(&joined, "writes");
    assert_eq!(writes.len(), 8);
    assert!(writes.contains(&(third.clone(), "relationship".to_owned())));
    assert!(!writes.iter().any(|(target, _)| target == &assembly));
}

#[test]
fn deleting_the_last_workshop_weld_takes_the_part_out_of_the_assembly() {
    let f = Fixture::new();
    let main = f.named_plate(PART_A, "Gusset");
    let second = f.named_plate(PART_B, "Flange");
    f.amendment_weld(WELD, &main, &second);
    let listed = f.assemblies();
    assert_eq!(listed.len(), 1);
    // Two parts already in one assembly: only the weld is created, the assembly is untouched.
    let inside = f.amendment_weld(WELD_B, &main, &second);
    assert_eq!(at(&inside, &["assembly"]), &Json::Null);
    assert_eq!(groups(&inside, "writes").len(), 7);
    let after = f.assemblies();
    assert_eq!(after, listed);
    // The other weld still joins the two parts, so the first delete changes no membership.
    f.ok("delete-element", &["--id", WELD_B]);
    assert_eq!(f.welds().len(), 1);
    assert_eq!(f.assemblies(), listed);
    // The last weld takes the second part out; one part alone is no assembly.
    f.ok("delete-element", &["--id", WELD]);
    assert!(f.welds().is_empty());
    assert!(f.assemblies().is_empty());
    // One undo brings back the weld and the assembly together.
    f.ok("undo-revision", &[]);
    assert_eq!(f.welds().len(), 1);
    assert_eq!(f.assemblies(), listed);
    // A part joined by a weld of its own stays with the main part.
    let third = f.named_plate(PART_C, "Rib");
    f.amendment_weld(WELD_B, &main, &third);
    f.ok("delete-element", &["--id", WELD]);
    let kept = f.assemblies();
    assert_eq!(kept.len(), 1);
    assert_eq!(text(&kept[0], "main"), main);
    let parts = list(&kept[0], "parts");
    assert_eq!(parts.len(), 2);
    assert!(!parts.iter().any(|p| p.string() == Ok(second.as_str())));
}

#[test]
fn dissolving_an_assembly_deletes_its_workshop_welds_only() {
    const WELD_C: &str = "019a7bf0-0000-7000-8000-00000060000c";
    let f = Fixture::new();
    let main = f.named_plate(PART_A, "Gusset");
    let second = f.named_plate(PART_B, "Flange");
    let third = f.named_plate(PART_C, "Rib");
    f.amendment_weld(WELD, &main, &second);
    let site: Vec<&str> = Fixture::weld_args(WELD_B, &main, &second)
        .into_iter()
        .map(|arg| if arg == "workshop" { "site" } else { arg })
        .collect();
    f.ok("create-weld", &site);
    let inner = text(&f.assemblies()[0], "id");
    let ids = || -> Vec<String> { f.welds().iter().map(|w| text(w, "id")).collect() };

    // The assembly is nested, and a workshop weld joins a loose part of the outer one to it.
    f.ok("create-assembly", &["--name", "Frame", "--new-id", FRAME]);
    for part in [&inner, &third] {
        f.ok(
            "attach-to-assembly",
            &["--id", part, "--assembly-id", FRAME],
        );
    }
    f.weld(WELD_C, &main, &third);
    let (before, listed) = (ids(), f.assemblies());
    assert_eq!(before.len(), 3);

    // The outer level takes the weld between its own parts; the inner assembly keeps its weld.
    f.ok("explode-assembly", &["--id", FRAME]);
    assert_eq!(ids(), [WELD, WELD_B]);
    f.ok("explode-assembly", &["--id", &inner]);
    assert_eq!(ids(), [WELD_B]);
    assert!(f.assemblies().is_empty());
    // One undo per level brings back the assembly with its welds.
    f.ok("undo-revision", &[]);
    assert_eq!(ids(), [WELD, WELD_B]);
    f.ok("undo-revision", &[]);
    assert_eq!(ids(), before);
    assert_eq!(f.assemblies(), listed);
}

#[test]
fn dissolving_an_assembly_makes_the_grooved_edges_whole_again() {
    let joint = Joint::welded(&["--type", "bevel"]);
    assert!(!strings(&joint.read(), "cut_parts").is_empty());
    let cuts = || {
        let read = joint.f.ok("inspect-elements", &[]);
        let plates = list(&read, "plates");
        let count = |plate: &Json| {
            plate
                .get("cuts")
                .map_or(0, |cuts| cuts.array().unwrap().len())
        };
        plates.iter().map(count).sum::<usize>()
    };
    assert!(cuts() > 0);
    let f = &joint.f;
    f.ok("create-assembly", &["--name", "Frame", "--new-id", FRAME]);
    for part in [&joint.base, &joint.rib] {
        f.ok(
            "attach-to-assembly",
            &["--id", part, "--assembly-id", FRAME],
        );
    }
    f.ok("explode-assembly", &["--id", FRAME]);
    assert!(joint.f.welds().is_empty());
    assert_eq!(cuts(), 0);
}

#[test]
fn a_site_weld_and_an_explicit_off_build_no_assembly() {
    let f = Fixture::new();
    let main = f.named_plate(PART_A, "Gusset");
    let second = f.named_plate(PART_B, "Flange");
    // A site weld of two free parts creates no assembly.
    let site = f.ok(
        "create-weld",
        &[
            "--name",
            "W",
            "--new-id",
            WELD,
            "--main",
            &main,
            "--secondary",
            &second,
            "--size",
            "6",
            "--location",
            "site",
            "--side",
            "both",
        ],
    );
    assert_eq!(at(&site, &["assembly"]), &Json::Null);
    assert_eq!(groups(&site, "writes").len(), 7);
    assert!(f.assemblies().is_empty());
    // `--assemble off` never touches assemblies either.
    let off = f.ok(
        "create-weld",
        &[
            "--name",
            "W",
            "--new-id",
            WELD_B,
            "--main",
            &main,
            "--secondary",
            &second,
            "--size",
            "6",
            "--location",
            "workshop",
            "--side",
            "both",
            "--assemble",
            "off",
        ],
    );
    assert_eq!(at(&off, &["assembly"]), &Json::Null);
    assert!(f.assemblies().is_empty());
    assert_eq!(f.welds().len(), 2);
}

#[test]
fn a_conflicting_membership_refuses_the_weld_and_changes_nothing() {
    let f = Fixture::new();
    let main = f.named_plate(PART_A, "Gusset");
    let second = f.named_plate(PART_B, "Flange");
    // The second part is a member of an explicit assembly and the first is free: refused, and
    // the whole command changes nothing.
    f.ok("create-assembly", &["--name", "Frame", "--new-id", FRAME]);
    f.ok(
        "attach-to-assembly",
        &["--id", &second, "--assembly-id", FRAME],
    );
    let rejected = f.rejected(
        "create-weld",
        &[
            "--name",
            "W",
            "--new-id",
            WELD,
            "--main",
            &main,
            "--secondary",
            &second,
            "--size",
            "6",
            "--location",
            "workshop",
            "--side",
            "both",
        ],
    );
    assert_eq!(rejected, "DEPENDENCY_CONFLICT");
    assert!(f.welds().is_empty());
    let listed = f.assemblies();
    assert_eq!(listed.len(), 1);
    let parts = list(&listed[0], "parts");
    assert_eq!(parts.len(), 1);
    assert_eq!(parts[0].string(), Ok(second.as_str()));
    // The parts are in two different assemblies: the same refusal, still nothing changed.
    f.ok("create-assembly", &["--name", "Other", "--new-id", OTHER]);
    f.ok(
        "attach-to-assembly",
        &["--id", &main, "--assembly-id", OTHER],
    );
    let rejected = f.rejected(
        "create-weld",
        &[
            "--name",
            "W",
            "--new-id",
            WELD,
            "--main",
            &main,
            "--secondary",
            &second,
            "--size",
            "6",
            "--location",
            "workshop",
            "--side",
            "both",
        ],
    );
    assert_eq!(rejected, "DEPENDENCY_CONFLICT");
    assert!(f.welds().is_empty());
    let listed = f.assemblies();
    assert_eq!(listed.len(), 2);
    for assembly in &listed {
        assert_eq!(list(assembly, "parts").len(), 1);
    }
}

#[test]
fn a_replay_of_an_older_operation_never_adds_the_amendment_assembly() {
    let f = Fixture::new();
    let main = f.named_plate(PART_A, "Gusset");
    let second = f.named_plate(PART_B, "Flange");
    // An operation recorded before the amendment: the weld only, no assembly.
    let op = "019a7bf0-0000-7000-8000-0000006000c1";
    let mut args = Fixture::weld_args(WELD, &main, &second);
    args.extend_from_slice(&["--op-id", op]);
    f.ok("create-weld", &args);
    assert!(f.assemblies().is_empty());
    // The same operation replayed under the amendment default (`auto`): the replay wins,
    // and no assembly is silently added for a weld that was authored without one.
    let replay = vec![
        "--name",
        "W1",
        "--new-id",
        WELD,
        "--main",
        main.as_str(),
        "--secondary",
        second.as_str(),
        "--size",
        "6",
        "--location",
        "workshop",
        "--side",
        "both",
        "--op-id",
        op,
    ];
    let again = f.ok("create-weld", &replay);
    assert_eq!(text(&again, "outcome"), "weld_created_replayed");
    assert!(f.assemblies().is_empty());
    assert_eq!(f.welds().len(), 1);
}

fn as_strs(v: &[String]) -> Vec<&str> {
    v.iter().map(String::as_str).collect()
}

/// A base plate, 200 by 400 by 20, and a rib standing on it: 10 thick, 200 long, 80 high.
struct Joint {
    f: Fixture,
    base: String,
    rib: String,
}

impl Joint {
    fn new() -> Self {
        let f = Fixture::new();
        let base = f.ok(
            "create-plate",
            &[
                "--name",
                "Base",
                "--width",
                "200",
                "--length",
                "400",
                "--thickness",
                "20",
            ],
        );
        let rib = f.ok(
            "create-plate",
            &[
                "--name",
                "Rib",
                "--width",
                "200",
                "--length",
                "80",
                "--thickness",
                "10",
                "--plane",
                "95,100,20,0,1,0,0,0,1",
            ],
        );
        let id = |body: &Json| text(at(body, &["plate"]), "element_id");
        let (base, rib) = (id(&base), id(&rib));
        Self { f, base, rib }
    }

    /// `create-weld` along the contact, with `extra` options.
    fn weld(&self, extra: &[&str]) -> (i32, Json) {
        let mut args = Fixture::weld_args(WELD, &self.base, &self.rib);
        args.extend_from_slice(&["--path", "contact"]);
        args.extend_from_slice(extra);
        self.f.run("create-weld", &args)
    }

    fn welded(extra: &[&str]) -> Self {
        let joint = Self::new();
        let (code, body) = joint.weld(extra);
        assert_eq!(code, 0, "{body:?}");
        joint
    }

    fn update(&self, extra: &[&str]) -> Json {
        self.f.ok("update-weld", &Self::target(extra))
    }

    fn refused(&self, extra: &[&str]) -> String {
        self.f.rejected("update-weld", &Self::target(extra))
    }

    fn target<'a>(extra: &[&'a str]) -> Vec<&'a str> {
        let mut args = vec!["--target", WELD];
        args.extend_from_slice(extra);
        args
    }

    /// The one weld of the head.
    fn read(&self) -> Json {
        let welds = self.f.welds();
        assert_eq!(welds.len(), 1);
        welds[0].clone()
    }

    fn measure(&self, key: &str) -> f64 {
        text(&self.read(), key).parse().unwrap()
    }

    /// Whether the weld has a line with this length and volume.
    #[track_caller]
    fn assert_solid(&self, runs: usize, length: f64, volume: f64) {
        assert_eq!(list(&self.read(), "runs_mm").len(), runs);
        for (key, expected) in [("length_mm", length), ("volume_mm3", volume)] {
            let found = self.measure(key);
            assert!((found - expected).abs() < 1e-3, "{key}: {found}");
        }
    }

    fn move_part(&self, id: &str, from: &str, to: &str) -> Json {
        self.f.ok(
            "update-element",
            &["--id", id, "--move-from", from, "--move-to", to],
        )
    }
}

#[test]
fn a_contact_weld_finds_its_line_on_the_asked_side() {
    for (extra, runs, length) in [
        (&["--all-around", "false"][..], 2, 400.0),
        (&["--all-around", "true"], 1, 420.0),
    ] {
        let joint = Joint::welded(extra);
        joint.assert_solid(runs, length, 18.0 * length);
        assert_eq!(text(&joint.read(), "path_source"), "contact");
    }
    // The verified layers hold the solid like any other body.
    let joint = Joint::welded(&[]);
    joint.update(&["--side", "arrow"]);
    joint.assert_solid(1, 200.0, 18.0 * 200.0);
    let arrow = joint.read();
    joint.update(&["--side", "other"]);
    joint.assert_solid(1, 200.0, 18.0 * 200.0);
    assert_ne!(at(&arrow, &["runs_mm"]), at(&joint.read(), &["runs_mm"]));
}

#[test]
fn a_second_weld_on_the_same_line_is_refused_with_nothing_written() {
    let joint = Joint::welded(&[]);
    joint.update(&["--side", "arrow"]);
    let second = |main: &str, secondary: &str, extra: &[&str]| {
        let mut args = Fixture::weld_args(SECOND, main, secondary);
        args.extend_from_slice(&["--path", "contact"]);
        for pair in extra.chunks(2) {
            // An option of the fixture takes the new value.
            match args.iter().position(|arg| *arg == pair[0]) {
                Some(at) => args[at + 1] = pair[1],
                None => args.extend_from_slice(pair),
            }
        }
        joint.f.run("create-weld", &args)
    };
    let refused = |(code, body): (i32, Json)| {
        assert_ne!(code, 0);
        assert_eq!(text(&body, "code"), "DEPENDENCY_CONFLICT");
    };
    let head = joint.f.head();
    // Another size, a line that only starts there, or the parts the other way round.
    refused(second(
        &joint.base,
        &joint.rib,
        &["--side", "arrow", "--size", "8"],
    ));
    refused(second(&joint.base, &joint.rib, &["--all-around", "true"]));
    refused(second(&joint.rib, &joint.base, &["--all-around", "true"]));
    assert_eq!(joint.f.head(), head);
    // The other side of the rib is another line, and neither weld can then take both.
    let (code, body) = second(&joint.base, &joint.rib, &["--side", "other"]);
    assert_eq!(code, 0, "{body:?}");
    assert_eq!(joint.refused(&["--side", "both"]), "DEPENDENCY_CONFLICT");
    joint.update(&["--size", "8"]);
}

#[test]
fn a_joint_without_a_line_for_the_weld_is_refused_with_nothing_written() {
    let joint = Joint::new();
    // The rib stands away from the base.
    joint.move_part(&joint.rib, "0,0,0", "0,0,30");
    let mut args = Fixture::weld_args(WELD, &joint.base, &joint.rib);
    args.extend_from_slice(&["--path", "contact"]);
    assert_eq!(
        joint.f.rejected("create-weld", &args),
        "UNSUPPORTED_GEOMETRY"
    );
    // Two plates end to end are flush: a fillet weld has no corner there, a groove weld fits.
    let second = joint.f.ok(
        "create-plate",
        &[
            "--width",
            "200",
            "--length",
            "400",
            "--thickness",
            "20",
            "--translation",
            "200,0,0",
        ],
    );
    let second = text(at(&second, &["plate"]), "element_id");
    let mut args = Fixture::weld_args(WELD, &joint.base, &second);
    args.extend_from_slice(&["--path", "contact"]);
    assert_eq!(
        joint.f.rejected("create-weld", &args),
        "UNSUPPORTED_GEOMETRY"
    );
    args.extend_from_slice(&["--type", "square", "--gap", "0"]);
    assert_eq!(joint.f.rejected("create-weld", &args), "INVALID_ARGUMENT");
    args.pop();
    args.push("4");
    joint.f.ok("create-weld", &args);
    joint.assert_solid(2, 800.0, 4.0 * 6.0 * 800.0);
    // Full penetration of the 20 mm plates: half from each side, all of it from one.
    joint.update(&["--type", "v", "--size", "full"]);
    let slope = 30.0_f64.to_radians().tan();
    joint.assert_solid(2, 800.0, 2.0 * 100.0 * slope * 400.0);
    let weld = joint.read();
    assert_eq!(text(&weld, "penetration"), "full");
    assert_eq!(at(&weld, &["size_mm"]), &Json::Null);
    joint.update(&["--side", "arrow", "--root-face", "2"]);
    joint.assert_solid(1, 400.0, 18.0 * 18.0 * slope * 400.0);
    joint.update(&["--size", "8"]);
    joint.assert_solid(1, 400.0, 64.0 * slope * 400.0);
    assert_eq!(text(&joint.read(), "penetration"), "partial");
}

#[test]
fn an_edit_changes_every_field_as_one_revision_and_one_undo_unit() {
    let joint = Joint::welded(&[]);
    let before = joint.read();
    let updated = joint.update(&[
        "--name",
        "W9",
        "--type",
        "square",
        "--size",
        "5",
        "--gap",
        "3",
        "--location",
        "site",
        "--side",
        "arrow",
        "--contour",
        "flush",
        "--all-around",
        "true",
    ]);
    assert_eq!(text(&updated, "outcome"), "weld_updated");
    // Only the weld is written, and the parts whose edges it cuts to the new groove.
    let cut: Vec<String> = strings(&joint.read(), "cut_parts");
    assert!(!cut.is_empty());
    assert!(
        groups(&updated, "writes")
            .iter()
            .all(|(target, _)| target == WELD || cut.contains(target))
    );
    let after = joint.read();
    for (key, value) in [
        ("name", "W9"),
        ("type", "square"),
        ("size_mm", "5"),
        ("penetration", "partial"),
        ("location", "site"),
        ("side", "arrow"),
        ("contour", "flush"),
    ] {
        assert_eq!(text(&after, key), value);
    }
    // Along both sides of the rib; the ends of the strip are filled by them.
    joint.assert_solid(2, 400.0, 15.0 * 400.0);
    joint.f.ok("undo-revision", &[]);
    assert_eq!(joint.read(), before);
    joint.f.ok("redo-revision", &[]);
    assert_eq!(joint.read(), after);
    // Back to a fillet weld: the groove goes with the type.
    joint.update(&["--type", "fillet"]);
    assert_eq!(at(&joint.read(), &["groove"]), &Json::Null);
    // The line can be given by points or taken away.
    joint.update(&["--path", "95,150,20;95,250,20"]);
    assert_eq!(text(&joint.read(), "path_source"), "manual");
    joint.assert_solid(1, 100.0, 12.5 * 100.0);
    joint.update(&["--path", "none"]);
    assert_eq!(at(&joint.read(), &["path_source"]), &Json::Null);
}

#[test]
fn a_wrong_edit_is_refused_and_a_repeated_one_replays() {
    let joint = Joint::welded(&[]);
    assert_eq!(joint.refused(&[]), "INVALID_ARGUMENT");
    assert_eq!(joint.refused(&["--size", "6"]), "INVALID_ARGUMENT");
    assert_eq!(joint.refused(&["--size", "0"]), "INVALID_ARGUMENT");
    assert_eq!(joint.refused(&["--gap", "4"]), "INVALID_ARGUMENT");
    assert_eq!(joint.refused(&["--size", "full"]), "INVALID_ARGUMENT");
    assert_eq!(joint.refused(&["--type", "plug"]), "UNSUPPORTED_GEOMETRY");
    let args = ["--target", &joint.base, "--size", "8"];
    assert_eq!(joint.f.rejected("update-weld", &args), "NOT_FOUND");
    let op = "019a7bf0-0000-7000-8000-0000006000e1";
    joint.update(&["--size", "8", "--op-id", op]);
    // The retry is decided from its own revision, whatever the head holds now.
    joint.update(&["--size", "10"]);
    let head = joint.f.head();
    let again = joint.update(&["--size", "8", "--op-id", op]);
    assert_eq!(text(&again, "outcome"), "weld_updated_replayed");
    assert_eq!(joint.f.head(), head);
    assert_eq!(
        joint.refused(&["--size", "9", "--op-id", op]),
        "OP_ID_REUSE"
    );
    // So is the same groove with the other answer to whether the parts are cut.
    let op = "019a7bf0-0000-7000-8000-0000006000e2";
    joint.update(&["--type", "bevel", "--prepare", "auto", "--op-id", op]);
    assert_eq!(
        joint.refused(&["--type", "bevel", "--prepare", "none", "--op-id", op]),
        "OP_ID_REUSE"
    );
}

#[test]
fn a_contact_weld_follows_its_parts_and_survives_their_separation() {
    let joint = Joint::welded(&[]);
    let before = at(&joint.read(), &["runs_mm"]).clone();
    // Along the base the line moves with the rib, in the same revision as the move.
    let moved = joint.move_part(&joint.rib, "0,0,0", "0,50,0");
    assert!(
        groups(&moved, "writes")
            .iter()
            .any(|(target, _)| target == WELD)
    );
    joint.assert_solid(2, 400.0, 7200.0);
    assert_ne!(at(&joint.read(), &["runs_mm"]), &before);
    joint.f.ok("undo-revision", &[]);
    assert_eq!(at(&joint.read(), &["runs_mm"]), &before);
    // Over the edge only the part of the rib on the base is welded.
    joint.move_part(&joint.rib, "0,0,0", "0,150,0");
    joint.assert_solid(2, 300.0, 18.0 * 300.0);
    // Apart: the link stays, the line and the solid go, and the move is not blocked.
    joint.move_part(&joint.rib, "0,0,0", "0,0,200");
    joint.assert_solid(0, 0.0, 0.0);
    assert_eq!(text(&joint.read(), "secondary"), joint.rib);
    assert_eq!(text(&joint.read(), "length_mm"), "0");
    // Such a weld can be renamed; an edit of its size has no line to work on.
    joint.update(&["--name", "Loose"]);
    assert_eq!(joint.refused(&["--size", "8"]), "UNSUPPORTED_GEOMETRY");
    // Together again: the solid is back.
    joint.move_part(&joint.rib, "0,150,200", "0,0,0");
    joint.assert_solid(2, 400.0, 7200.0);
    assert_eq!(at(&joint.read(), &["runs_mm"]), &before);
    // A thicker base lifts its top face into the rib; the line follows the shape.
    joint.f.ok(
        "update-element",
        &["--id", &joint.base, "--thickness", "30"],
    );
    assert!(joint.measure("length_mm") > 0.0);
    assert_ne!(at(&joint.read(), &["runs_mm"]), &before);
}

#[test]
fn a_weld_by_points_travels_with_its_main_part_only() {
    let joint = Joint::new();
    let mut args = Fixture::weld_args(WELD, &joint.base, &joint.rib);
    args.extend_from_slice(&["--path", "95,150,20;95,250,20"]);
    joint.f.ok("create-weld", &args);
    let first = |joint: &Joint| {
        let weld = joint.read();
        let run = list(&weld, "runs_mm")[0].clone();
        let Json::Array(points) = run else {
            panic!("{run:?}")
        };
        let Json::Array(point) = points[0].clone() else {
            panic!("{points:?}")
        };
        point
            .iter()
            .map(|v| v.string().unwrap().parse::<f64>().unwrap())
            .collect::<Vec<_>>()
    };
    joint.move_part(&joint.rib, "0,0,0", "0,30,0");
    assert_eq!(first(&joint), [95.0, 150.0, 20.0]);
    joint.move_part(&joint.base, "0,0,0", "0,30,0");
    assert_eq!(first(&joint), [95.0, 180.0, 20.0]);
    joint.assert_solid(1, 100.0, 1800.0);
    // A mirror cannot carry the points, and says so.
    let mirror = [
        "--id",
        &joint.base,
        "--mirror-point",
        "0,0,0",
        "--mirror-normal",
        "1,0,0",
    ];
    assert_eq!(
        joint.f.rejected("update-element", &mirror),
        "DEPENDENCY_CONFLICT"
    );
}

#[test]
fn a_line_through_points_welds_three_sides_of_four() {
    let f = Fixture::new();
    let block = |contour: &str, thickness: &str, at_mm: &str| {
        let args = [
            "--contour",
            contour,
            "--thickness",
            thickness,
            "--translation",
            at_mm,
        ];
        text(at(&f.ok("create-plate", &args), &["plate"]), "element_id")
    };
    let base = block("0,0;300,0;300,300;0,300", "10", "0,0,0");
    let post = block("0,0;100,0;100,60;0,60", "200", "100,120,10");
    let weld = |side: &str, path: &str| {
        let mut args = vec!["--name", "W", "--main", &base, "--secondary", &post];
        args.extend(["--size", "6", "--location", "site", "--side", side]);
        args.extend(["--path", path]);
        f.run("create-weld", &args)
    };
    // Around the foot of the post from its first corner; the side at x = 100 stays unwelded.
    let path = "100,120,10;200,120,10;200,180,10;100,180,10";
    assert_eq!(weld("arrow", path).0, 0);
    let made = f.welds().remove(0);
    let number = |key: &str| text(&made, key).parse::<f64>().unwrap();
    assert!((number("length_mm") - 260.0).abs() < 1e-6, "{made:?}");
    assert!((number("volume_mm3") - 18.0 * 260.0).abs() < 1.0);
    // The line opens as the contact does: a weld all around would lie on it, and one along the
    // fourth side does not.
    let (code, body) = weld("both", "contact");
    assert_eq!(code, 2);
    assert_eq!(text(&body, "code"), "DEPENDENCY_CONFLICT");
    assert_eq!(weld("arrow", "100,180,10;100,120,10").0, 0);
}

#[test]
fn a_welded_pair_turns_and_mirrors_with_its_weld_and_its_assembly() {
    let f = Fixture::new();
    let main = f.named_plate(PART_A, "A");
    let secondary = text(
        at(
            &f.ok(
                "create-plate",
                &[
                    "--new-id",
                    PART_B,
                    "--width",
                    "1000",
                    "--length",
                    "500",
                    "--thickness",
                    "10",
                    "--translation",
                    "0,0,10",
                ],
            ),
            &["plate"],
        ),
        "element_id",
    );
    f.amendment_weld(WELD, &main, &secondary);
    let (welds, assemblies) = (f.welds(), f.assemblies());
    let both = format!("{main},{secondary}");
    for options in [
        [
            "--rotate-about",
            "5000,0,0",
            "--rotate-axis",
            "0,0,1",
            "--rotate-angle",
            "1.2",
        ]
        .as_slice(),
        &["--mirror-point", "0,-900,0", "--mirror-normal", "0,1,0"],
    ] {
        let mut args = vec!["--id", both.as_str()];
        args.extend_from_slice(options);
        let done = f.ok("transform-elements", &args);
        // The parts still touch: the weld finds its line in the new place.
        let counts = at(&done, &["checks", "counts", "WELD_WITHOUT_CONTACT"]);
        assert_eq!(at(counts, &["fail"]).float().unwrap(), 0.0);
        assert_eq!(format!("{:?}", f.welds()), format!("{welds:?}"));
        assert_eq!(format!("{:?}", f.assemblies()), format!("{assemblies:?}"));
    }
}

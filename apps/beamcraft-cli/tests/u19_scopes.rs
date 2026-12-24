// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim
// Contributor-original synthetic projects, MPL-2.0. Both projects author KM and KMD through the
// same steel module; the section scopes keep them apart (F10 0.2 DV-SCOPE-001..004).

//! U19 end to end through the real `beamcraft` binary: sectioned projects, authorized
//! workspace scopes, and the refusals that keep other sections, zones and shared layers
//! untouched.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use crate::support::{self, at, text};
use beamcraft_json::{Json, Limits};
use std::process::Command;

const ACTOR: &str = "019a7bf0-0000-7000-8000-00000000a001";

struct Fixture {
    shared: support::StoreFixture,
}

impl Fixture {
    fn new() -> Self {
        Self {
            shared: support::StoreFixture::new("u19-scopes"),
        }
    }

    /// Runs a start/project command without the implicit `--store`.
    fn raw(&self, args: &[&str]) -> (i32, Json) {
        let output = Command::new(env!("CARGO_BIN_EXE_beamcraft"))
            .args(args)
            .output()
            .unwrap();
        let body = beamcraft_json::decode(&output.stdout, &Limits::DEFAULT).unwrap();
        (output.status.code().unwrap(), body)
    }

    fn raw_ok(&self, args: &[&str]) -> Json {
        let (code, body) = self.raw(args);
        assert_eq!(code, 0, "{args:?}: {body:?}");
        body
    }

    fn raw_rejected(&self, args: &[&str]) -> Json {
        let (code, body) = self.raw(args);
        assert_eq!(code, 2, "{args:?}: {body:?}");
        body
    }

    /// Creates one synthetic project and returns its store path.
    fn project(&self, name: &str, code: &str, sections: &str) -> String {
        let parent = self.shared.root.join("models");
        std::fs::create_dir_all(&parent).unwrap();
        let config = self.shared.root.join("config");
        let reply = self.raw_ok(&[
            "create-project",
            "--parent",
            parent.to_str().unwrap(),
            "--name",
            name,
            "--code",
            code,
            "--sections",
            sections,
            "--actor-id",
            ACTOR,
            "--config-dir",
            config.to_str().unwrap(),
        ]);
        text(at(&reply, &["project"]), "path")
    }

    fn run_in(&self, store: &str, command: &str, extra: &[&str]) -> (i32, Json) {
        support::StoreFixture::run_in(store, command, extra)
    }

    fn ok_in(&self, store: &str, command: &str, extra: &[&str]) -> Json {
        let (code, body) = self.run_in(store, command, extra);
        assert_eq!(code, 0, "{command} {extra:?}: {body:?}");
        body
    }

    /// Asserts a rejection and returns the error JSON for code/rule assertions.
    fn refused_in(&self, store: &str, command: &str, extra: &[&str]) -> Json {
        let (code, body) = self.run_in(store, command, extra);
        assert_eq!(code, 2, "{command} {extra:?}: {body:?}");
        body
    }

    fn workspace(
        &self,
        store: &str,
        dir: &str,
        code: &str,
        section: &str,
        zone: Option<&str>,
        shared: bool,
    ) {
        let mut args = vec![
            "create-workspace",
            "--store",
            store,
            "--workspace-dir",
            dir,
            "--scope-code",
            code,
            "--scope-section",
            section,
        ];
        if let Some(zone) = zone {
            args.extend(["--scope-zone", zone]);
        }
        if shared {
            args.extend(["--scope-shared", "true"]);
        }
        self.raw_ok(&args);
    }

    fn publish(&self, store: &str, dir: &str) -> Json {
        self.ok_in(store, "publish-workspace", &["--workspace-dir", dir])
    }

    /// The bytes of one layer of a store's head. The layer list is the `open-revision`
    /// answer; command replies carry only `layer_count` (issue 865).
    fn layer_of(&self, store: &str, _revision: &Json, name: &str) -> Vec<u8> {
        support::head_layer(std::path::Path::new(store), name)
    }
}

use std::fs;

/// The current head revision of one store, for rebase request pins.
fn revision_of(path: &std::path::Path) -> String {
    beamcraft_host::revision::RevisionStore::new(
        beamcraft_host::storage::BlobStore::new(path).unwrap(),
    )
    .head()
    .unwrap()
    .unwrap()
    .revision()
    .as_str()
    .to_owned()
}

/// The F10 rule of the first diagnostic of a rejection.
fn rule(json: &Json) -> String {
    text(&at(json, &["diagnostics"]).array().unwrap()[0], "rule_id")
}

fn plate_args<'a>(new_id: &'a str, name: &'a str) -> Vec<&'a str> {
    vec![
        "--width",
        "1000",
        "--length",
        "500",
        "--thickness",
        "10",
        "--new-id",
        new_id,
        "--name",
        name,
    ]
}

#[test]
fn the_layout_names_one_layer_per_scope_and_the_first_proof_runs_both_sections() {
    let f = Fixture::new();
    // First proof, project one: KM and KMD in one store, both authored through the steel
    // module, each behind its own authorized workspace scope.
    let store = f.project("Shared", "2401-DEMO", "KM,K1:KMD,K2:KMD");
    let created = f.ok_in(&store, "open-revision", &[]);
    let layers: Vec<String> = at(&created, &["layers"])
        .array()
        .unwrap()
        .iter()
        .map(|l| text(l, "name"))
        .collect();
    for expected in [
        "2401-DEMO_Grids.usda",
        "2401-DEMO_K1_Grids.usda",
        "2401-DEMO_K2_Grids.usda",
        "2401-DEMO_KM.usda",
        "2401-DEMO_K1_KMD.usda",
        "2401-DEMO_K2_KMD.usda",
        "derived.usda",
    ] {
        assert!(layers.contains(&expected.to_owned()), "{layers:?}");
    }
    assert!(!layers.iter().any(|l| l == "authored.usda"), "{layers:?}");

    // First proof, project two: one KMD-only project, same steel module.
    let single = f.project("Independent", "2402-DEMO", "KMD");
    let dir = f.shared.root.join("w-single");
    f.workspace(
        &single,
        dir.to_str().unwrap(),
        "2402-DEMO",
        "KMD",
        None,
        false,
    );
    let reply = f.ok_in(
        dir.to_str().unwrap(),
        "create-plate",
        &plate_args("019a7bf0-0000-7000-8000-0000000000b1", "Solo plate"),
    );
    assert_eq!(text(&reply, "outcome"), "plate_created");
    let published = f.publish(&single, dir.to_str().unwrap());
    let layer = f.layer_of(&single, &published, "2402-DEMO_KMD.usda");
    assert!(String::from_utf8_lossy(&layer).contains("Solo plate"));
}

#[test]
fn an_authorized_scope_publishes_inside_itself_and_preserves_the_rest() {
    let f = Fixture::new();
    let store = f.project("Shared", "2401-DEMO", "KM,K1:KMD,K2:KMD");
    // DV-SCOPE-002 positive: the steel module authors the KM section through its own scope...
    let wkm = f.shared.root.join("w-km");
    f.workspace(
        &store,
        wkm.to_str().unwrap(),
        "2401-DEMO",
        "KM",
        None,
        false,
    );
    let km = "019a7bf0-0000-7000-8000-0000000000a2";
    f.ok_in(
        wkm.to_str().unwrap(),
        "create-plate",
        &plate_args(km, "KM plate"),
    );
    let km_published = f.publish(&store, wkm.to_str().unwrap());
    // The KM-side bytes of the byte-for-byte compare below are captured here, right after
    // this publication: `layer_of` reads the head, and a capture after the KMD publication
    // would read the KMD head on both sides (issue 865 replies carry no layer list to read
    // a revision's own bytes from).
    let km_layers = [
        "2401-DEMO_KM.usda",
        "2401-DEMO_K2_KMD.usda",
        "2401-DEMO_Grids.usda",
        "2401-DEMO_K1_Grids.usda",
        "2401-DEMO_K2_Grids.usda",
        "root.usda",
    ]
    .iter()
    .map(|name| (*name, f.layer_of(&store, &km_published, name)))
    .collect::<Vec<_>>();

    // ...and the KMD/K1 workspace, forked after the KM publication, authors and edits the
    // KMD section with the same module.
    let wkmd = f.shared.root.join("w-kmd");
    f.workspace(
        &store,
        wkmd.to_str().unwrap(),
        "2401-DEMO",
        "KMD",
        Some("K1"),
        false,
    );
    let kmd = "019a7bf0-0000-7000-8000-0000000000a3";
    f.ok_in(
        wkmd.to_str().unwrap(),
        "create-plate",
        &plate_args(kmd, "KMD plate"),
    );
    f.ok_in(
        wkmd.to_str().unwrap(),
        "update-element",
        &["--id", kmd, "--name", "KMD plate renamed"],
    );

    // DV-SCOPE-001 positive: the authorized KMD/K1 workspace publishes within its scope.
    let kmd_published = f.publish(&store, wkmd.to_str().unwrap());
    let kmd_layer = f.layer_of(&store, &kmd_published, "2401-DEMO_K1_KMD.usda");
    assert!(String::from_utf8_lossy(&kmd_layer).contains("KMD plate renamed"));
    // DV-SCOPE-003 positive: the KM section, the other zone, every grids layer of the other
    // partitions and the root composition are preserved byte for byte (the KM bytes were
    // captured before this publication, above).
    for (name, bytes) in &km_layers {
        assert_eq!(
            bytes,
            &f.layer_of(&store, &kmd_published, name),
            "{name} changed"
        );
    }
}

#[test]
fn the_same_module_cannot_edit_another_section_or_zone() {
    let f = Fixture::new();
    let store = f.project("Shared", "2401-DEMO", "KM,K1:KMD,K2:KMD");
    // The workspaces fork in publication order: a draft is fast-forward only.
    let wkm = f.shared.root.join("w-km");
    f.workspace(
        &store,
        wkm.to_str().unwrap(),
        "2401-DEMO",
        "KM",
        None,
        false,
    );
    let km = "019a7bf0-0000-7000-8000-0000000000a4";
    f.ok_in(
        wkm.to_str().unwrap(),
        "create-plate",
        &plate_args(km, "KM plate"),
    );
    f.publish(&store, wkm.to_str().unwrap());

    let wkmd = f.shared.root.join("w-kmd");
    f.workspace(
        &store,
        wkmd.to_str().unwrap(),
        "2401-DEMO",
        "KMD",
        Some("K1"),
        false,
    );
    let kmd = "019a7bf0-0000-7000-8000-0000000000a5";
    f.ok_in(
        wkmd.to_str().unwrap(),
        "create-plate",
        &plate_args(kmd, "KMD plate"),
    );
    f.publish(&store, wkmd.to_str().unwrap());

    let wkmd2 = f.shared.root.join("w-kmd2");
    f.workspace(
        &store,
        wkmd2.to_str().unwrap(),
        "2401-DEMO",
        "KMD",
        Some("K2"),
        false,
    );

    // DV-SCOPE-002 negative, other section: the same steel module cannot edit a KM element
    // from the KMD workspace; a stronger opinion over it is still an edit.
    let refused = f.refused_in(
        wkmd.to_str().unwrap(),
        "update-element",
        &["--id", km, "--name", "Smuggled"],
    );
    assert_eq!(text(&refused, "code"), "FOREIGN_READ_ONLY");
    assert_eq!(rule(&refused), "DV-SCOPE-002");

    // DV-SCOPE-002 negative, other zone: the K2 workspace cannot reach this K1 element.
    let refused = f.refused_in(
        wkmd2.to_str().unwrap(),
        "update-element",
        &["--id", kmd, "--name", "Other zone"],
    );
    assert_eq!(text(&refused, "code"), "FOREIGN_READ_ONLY");
    assert_eq!(rule(&refused), "DV-SCOPE-002");

    // A delete is an edit like any other.
    let refused = f.refused_in(wkmd.to_str().unwrap(), "delete-element", &["--id", km]);
    assert_eq!(text(&refused, "code"), "FOREIGN_READ_ONLY");
}

#[test]
fn definitions_are_refused_on_a_sectioned_store() {
    let f = Fixture::new();
    let store = f.project("Shared", "2401-DEMO", "KM,K1:KMD,K2:KMD");
    let wkmd = f.shared.root.join("w-kmd");
    f.workspace(
        &store,
        wkmd.to_str().unwrap(),
        "2401-DEMO",
        "KMD",
        Some("K1"),
        false,
    );
    // A definition is store-wide shared data: no section scope, however authorized, authors
    // it into its own layer (DV-SCOPE-004).
    for dir in [store.as_str(), wkmd.to_str().unwrap()] {
        let refused = f.refused_in(dir, "define-material", &["--density", "7850"]);
        assert_eq!(text(&refused, "code"), "PERMISSION_DENIED", "{dir}");
        assert_eq!(rule(&refused), "DV-SCOPE-004", "{dir}");
    }
    // The classic 0.1 line keeps its behaviour.
    let classic = f.shared.root.join("classic-store");
    std::fs::create_dir(&classic).unwrap();
    let defined = f.ok_in(
        classic.to_str().unwrap(),
        "define-material",
        &["--density", "7850"],
    );
    assert_eq!(text(&defined, "outcome"), "definition_created");
}

#[test]
fn a_claimed_scope_change_cannot_smuggle_publication() {
    let f = Fixture::new();
    let store = f.project("Shared", "2401-DEMO", "KM,K1:KMD,K2:KMD");
    let wkmd = f.shared.root.join("w-kmd");
    f.workspace(
        &store,
        wkmd.to_str().unwrap(),
        "2401-DEMO",
        "KMD",
        Some("K1"),
        false,
    );
    let kmd = "019a7bf0-0000-7000-8000-0000000000a6";
    f.ok_in(
        wkmd.to_str().unwrap(),
        "create-plate",
        &plate_args(kmd, "KMD plate"),
    );

    // DV-SCOPE-001 negative: the recorded authorization, not a client claim, decides what
    // publishes. Re-labelling the workspace's scope as KM leaves the unsent KMD work outside
    // the claimed scope, and the publisher refuses it.
    let meta = wkmd.join("workspace.json");
    let meta_text = fs::read_to_string(&meta).unwrap();
    fs::write(
        &meta,
        meta_text.replace("scope_section=KMD", "scope_section=KM"),
    )
    .unwrap();
    let refused = f.refused_in(
        &store,
        "publish-workspace",
        &["--workspace-dir", wkmd.to_str().unwrap()],
    );
    assert_eq!(text(&refused, "code"), "PERMISSION_DENIED");
    assert_eq!(rule(&refused), "DV-SCOPE-001");

    // A malformed scope record is not usable either.
    fs::write(
        &meta,
        meta_text.replace("scope_section=KMD", "scope_section=K_M"),
    )
    .unwrap();
    let refused = f.refused_in(
        wkmd.to_str().unwrap(),
        "create-plate",
        &plate_args("019a7bf0-0000-7000-8000-0000000000a7", "X"),
    );
    assert_eq!(text(&refused, "code"), "PERMISSION_DENIED");
}

#[test]
fn a_sectioned_store_answers_only_to_an_authorized_workspace() {
    let f = Fixture::new();
    let store = f.project("Shared", "2401-DEMO", "KM,K1:KMD,K2:KMD");
    // No workspace, no scope: the published store refuses every edit.
    let refused = f.refused_in(
        &store,
        "create-plate",
        &plate_args("019a7bf0-0000-7000-8000-0000000000a8", "X"),
    );
    assert_eq!(text(&refused, "code"), "PERMISSION_DENIED");
    assert_eq!(rule(&refused), "DV-SCOPE-001");

    // A workspace without an authorized scope refuses too.
    let bare = f.shared.root.join("w-bare");
    f.raw_ok(&[
        "create-workspace",
        "--store",
        &store,
        "--workspace-dir",
        bare.to_str().unwrap(),
    ]);
    let refused = f.refused_in(
        bare.to_str().unwrap(),
        "create-plate",
        &plate_args("019a7bf0-0000-7000-8000-0000000000a9", "X"),
    );
    assert_eq!(text(&refused, "code"), "PERMISSION_DENIED");

    // The authorization is explicit and checked against the layout: a scope whose layers the
    // store does not contain is refused.
    let refused = f.raw_rejected(&[
        "create-workspace",
        "--store",
        &store,
        "--workspace-dir",
        f.shared.root.join("w-none").to_str().unwrap(),
        "--scope-code",
        "OTHER",
        "--scope-section",
        "KM",
    ]);
    assert_eq!(text(&refused, "code"), "NOT_FOUND");

    // A scope on a classic 0.1 store is refused: nothing infers sections from a store.
    let classic = f.shared.root.join("classic-store");
    std::fs::create_dir(&classic).unwrap();
    f.ok_in(
        classic.to_str().unwrap(),
        "create-plate",
        &plate_args("019a7bf0-0000-7000-8000-0000000000aa", "Classic"),
    );
    let refused = f.raw_rejected(&[
        "create-workspace",
        "--store",
        classic.to_str().unwrap(),
        "--workspace-dir",
        f.shared.root.join("w-classic").to_str().unwrap(),
        "--scope-code",
        "2401-DEMO",
        "--scope-section",
        "KM",
    ]);
    assert_eq!(text(&refused, "code"), "INVALID_ARGUMENT");
}

#[test]
fn shared_grids_answer_only_to_authorized_shared_commands() {
    let f = Fixture::new();
    let store = f.project("Shared", "2401-DEMO", "KM,K1:KMD,K2:KMD");
    // DV-SCOPE-004 positive: the separately authorized shared command updates the common
    // grids of the unzoned partition (T01 §6: a common grid lives in the unzoned layer)...
    let wshared = f.shared.root.join("w-shared");
    f.workspace(
        &store,
        wshared.to_str().unwrap(),
        "2401-DEMO",
        "KM",
        None,
        true,
    );
    let grid = f.ok_in(
        wshared.to_str().unwrap(),
        "create-grid",
        &["--name", "Main", "--u-expression", "0 3*6000"],
    );
    assert_eq!(text(&grid, "outcome"), "grid_created");
    let common_published = f.publish(&store, wshared.to_str().unwrap());
    let grids_layer = f.layer_of(&store, &common_published, "2401-DEMO_Grids.usda");
    assert!(String::from_utf8_lossy(&grids_layer).contains("Main"));
    // ...and the section layers stay out of the shared command's reach.
    let km_layer = f.layer_of(&store, &common_published, "2401-DEMO_KM.usda");
    assert!(!String::from_utf8_lossy(&km_layer).contains("Main"));
    let other_zone_layer = f.layer_of(&store, &common_published, "2401-DEMO_K2_Grids.usda");

    // A shared workspace of one zone authors its own zone's grids layer, not the common one:
    // the zone of a grid is the layer it is stored in (T01 §6).
    let wzone = f.shared.root.join("w-zone");
    f.workspace(
        &store,
        wzone.to_str().unwrap(),
        "2401-DEMO",
        "KMD",
        Some("K1"),
        true,
    );
    let zone_grid = f.ok_in(
        wzone.to_str().unwrap(),
        "create-grid",
        &["--name", "Zone grid", "--u-expression", "0 6000"],
    );
    assert_eq!(text(&zone_grid, "outcome"), "grid_created");
    let zone_published = f.publish(&store, wzone.to_str().unwrap());
    let zone_layer = f.layer_of(&store, &zone_published, "2401-DEMO_K1_Grids.usda");
    assert!(String::from_utf8_lossy(&zone_layer).contains("Zone grid"));
    // The common layer and the other partitions are untouched by the zone publication.
    assert_eq!(
        f.layer_of(&store, &zone_published, "2401-DEMO_Grids.usda"),
        grids_layer
    );
    assert_eq!(
        f.layer_of(&store, &zone_published, "2401-DEMO_K2_Grids.usda"),
        other_zone_layer
    );

    // The zone's shared scope does not reach the common layer: updating the common grid from
    // the K1 workspace is a foreign write (DV-SCOPE-002), like any other section's prim.
    let common_grid_id = text(&grid, "element_id").to_owned();
    let refused = f.refused_in(
        wzone.to_str().unwrap(),
        "update-grid",
        &["--id", &common_grid_id, "--name", "Renamed from K1"],
    );
    assert_eq!(text(&refused, "code"), "FOREIGN_READ_ONLY");
    assert_eq!(rule(&refused), "DV-SCOPE-002");

    // A section workspace, forked after the shared publications, cannot author its zone's
    // grids either (DV-SCOPE-004 negative)...
    let wkmd = f.shared.root.join("w-kmd");
    f.workspace(
        &store,
        wkmd.to_str().unwrap(),
        "2401-DEMO",
        "KMD",
        Some("K1"),
        false,
    );
    let refused = f.refused_in(
        wkmd.to_str().unwrap(),
        "create-grid",
        &["--name", "Sneaky", "--u-expression", "0 6000"],
    );
    assert_eq!(text(&refused, "code"), "PERMISSION_DENIED");
    assert_eq!(rule(&refused), "DV-SCOPE-004");

    // ...but still publishes its own scope beside the shared work, and the publication keeps
    // both grids layers byte for byte.
    let kmd = "019a7bf0-0000-7000-8000-0000000000ab";
    f.ok_in(
        wkmd.to_str().unwrap(),
        "create-plate",
        &plate_args(kmd, "KMD plate"),
    );
    let published = f.publish(&store, wkmd.to_str().unwrap());
    let layer = f.layer_of(&store, &published, "2401-DEMO_K1_KMD.usda");
    assert!(String::from_utf8_lossy(&layer).contains("KMD plate"));
    assert_eq!(
        f.layer_of(&store, &published, "2401-DEMO_Grids.usda"),
        grids_layer,
    );
    assert_eq!(
        f.layer_of(&store, &published, "2401-DEMO_K1_Grids.usda"),
        zone_layer,
    );
}

#[test]
fn the_reserved_grids_section_code_cannot_merge_the_two_write_scopes() {
    let f = Fixture::new();
    // A section named Grids would name its layer exactly like a partition's grids/levels
    // layer; the layout refuses it at creation.
    let parent = f.shared.root.join("models");
    std::fs::create_dir_all(&parent).unwrap();
    let refused = f.raw_rejected(&[
        "create-project",
        "--parent",
        parent.to_str().unwrap(),
        "--name",
        "Colliding",
        "--code",
        "2403-DEMO",
        "--sections",
        "KM,Grids",
        "--actor-id",
        ACTOR,
        "--config-dir",
        f.shared.root.join("config").to_str().unwrap(),
    ]);
    assert_eq!(text(&refused, "code"), "INVALID_ARGUMENT");

    // A workspace scope with the reserved section code is refused at authorization, against
    // a store that exists and holds the unzoned partition the scope would claim.
    let store = f.project("Reserved", "2404-DEMO", "KM");
    let dir = f.shared.root.join("w-grids");
    let refused = f.raw_rejected(&[
        "create-workspace",
        "--store",
        &store,
        "--workspace-dir",
        dir.to_str().unwrap(),
        "--scope-code",
        "2404-DEMO",
        "--scope-section",
        "Grids",
    ]);
    assert_eq!(text(&refused, "code"), "INVALID_ARGUMENT");
}

#[test]
fn a_scoped_rebase_keeps_its_receipt_scope_and_stays_usable() {
    let f = Fixture::new();
    let store = f.project("Shared", "2401-DEMO", "KM,K1:KMD");
    // One seed workspace authors the shared element and its definitions first, so the two
    // rebase participants fork from a settled head instead of racing their own definitions.
    let seed = f.shared.root.join("w-seed");
    f.workspace(
        &store,
        seed.to_str().unwrap(),
        "2401-DEMO",
        "KM",
        None,
        false,
    );
    let a = "019a7bf0-0000-7000-8000-0000000000a6";
    let b = "019a7bf0-0000-7000-8000-0000000000a7";
    f.ok_in(
        seed.to_str().unwrap(),
        "create-plate",
        &plate_args(a, "Seed plate"),
    );
    f.publish(&store, seed.to_str().unwrap());
    // Workspace A renames the shared element; workspace B authors its own section element.
    let wa = f.shared.root.join("w-ra");
    let wb = f.shared.root.join("w-rb");
    f.workspace(&store, wa.to_str().unwrap(), "2401-DEMO", "KM", None, false);
    f.workspace(
        &store,
        wb.to_str().unwrap(),
        "2401-DEMO",
        "KMD",
        Some("K1"),
        false,
    );
    f.ok_in(
        wa.to_str().unwrap(),
        "update-element",
        &["--id", a, "--name", "A plate"],
    );
    f.ok_in(
        wb.to_str().unwrap(),
        "create-plate",
        &plate_args(b, "B plate"),
    );
    // Workspace A publishes; workspace B rebases onto the moved head. The KM layer of this
    // head is captured now: `layer_of` reads the head, and the byte-for-byte compare below
    // needs the baseline from before B's publication (issue 865 replies carry no manifest).
    let before = f.publish(&store, wa.to_str().unwrap());
    let km_before = f.layer_of(&store, &before, "2401-DEMO_KM.usda");
    let accepted = revision_of(std::path::Path::new(&store));
    let draft = revision_of(&wb);
    let reply = f.ok_in(
        &store,
        "rebase-workspace",
        &[
            "--workspace-dir",
            wb.to_str().unwrap(),
            "--op-id",
            "019a7bf0-0000-7000-8000-000000000510",
            "--expected-head",
            accepted.as_str(),
            "--expected-draft",
            draft.as_str(),
        ],
    );
    assert_eq!(text(&reply, "outcome"), "workspace_rebased");
    // The receipt carries the scope: the next workspace command finalizes the pending
    // metadata transition (a scope-losing receipt refused every later command with
    // BASE_REVISION_MISMATCH until rebase.pending was removed by hand).
    let published = f.publish(&store, wb.to_str().unwrap());
    assert!(
        String::from_utf8_lossy(&f.layer_of(&store, &published, "2401-DEMO_K1_KMD.usda"))
            .contains("B plate")
    );
    assert!(
        String::from_utf8_lossy(&f.layer_of(&store, &published, "2401-DEMO_KM.usda"))
            .contains("A plate")
    );
    // The scope keeps the KMD/K1 workspace out of the KM section, byte for byte.
    assert_eq!(
        km_before,
        f.layer_of(&store, &published, "2401-DEMO_KM.usda")
    );
}

#[test]
fn a_scoped_workspace_edits_its_bolt_groups() {
    let f = Fixture::new();
    let store = f.project("Shared", "2401-DEMO", "KM,K1:KMD");
    let seed = f.shared.root.join("w-bseed");
    f.workspace(
        &store,
        seed.to_str().unwrap(),
        "2401-DEMO",
        "KM",
        None,
        false,
    );
    let p1 = "019a7bf0-0000-7000-8000-0000000000b1";
    let p2 = "019a7bf0-0000-7000-8000-0000000000b2";
    for (id, name) in [(p1, "One plate"), (p2, "Two plate")] {
        f.ok_in(
            seed.to_str().unwrap(),
            "create-plate",
            &plate_args(id, name),
        );
    }
    f.publish(&store, seed.to_str().unwrap());

    // The scoped workspace authors the group through its authorized section...
    let wb = f.shared.root.join("w-bolt");
    f.workspace(&store, wb.to_str().unwrap(), "2401-DEMO", "KM", None, false);
    let group = "019a7bf0-0000-7000-8000-000000710001";
    let library = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../assets/libraries/synthetic-fasteners.usda"
    );
    let parts = format!("{p1},{p2}");
    f.ok_in(
        wb.to_str().unwrap(),
        "create-bolt-group",
        &[
            "--name",
            "G1",
            "--new-id",
            group,
            "--parts",
            parts.as_str(),
            "--fastener-library",
            library,
            "--designation",
            "SYN-BOLT-12x50",
            "--point1",
            "0,250,0",
            "--point2",
            "600,250,0",
            "--plane-normal",
            "0,0,1",
            "--offset-start",
            "100",
            "--spacings",
            "150",
        ],
    );
    // ...and amends it: the amendment was the one write path still bound to the classic
    // authored/derived targets, refusing on a sectioned store with FOREIGN_READ_ONLY. The
    // amended name is label state of the section layer like every other authored field.
    let moved = f.ok_in(
        wb.to_str().unwrap(),
        "update-bolt-group",
        &[
            "--target",
            group,
            "--name",
            "G1 moved",
            "--point2",
            "700,250,0",
        ],
    );
    assert_eq!(text(&moved, "outcome"), "bolt_group_committed");
    let published = f.publish(&store, wb.to_str().unwrap());
    let groups = f.ok_in(&store, "bolts", &[]);
    let listed = at(&groups, &["bolt_groups"]).array().unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(
        at(listed.first().unwrap(), &["name"]).string().unwrap(),
        "G1 moved",
        "the scoped rename rides the committed store through the scope"
    );
    assert_eq!(
        at(listed.first().unwrap(), &["point2_mm"])
            .array()
            .unwrap()
            .iter()
            .map(|v| v.string().unwrap().to_owned())
            .collect::<Vec<_>>(),
        ["700", "250", "0"],
        "the amendment rides the committed store through the scope"
    );
    let _ = published;
}

#[test]
fn orphan_scope_flags_are_refused_not_ignored() {
    let f = Fixture::new();
    let store = f.project("Shared", "2401-DEMO", "KM,K1:KMD");
    let dir = f.shared.root.join("w-orphan");
    let refused = f.raw_rejected(&[
        "create-workspace",
        "--store",
        &store,
        "--workspace-dir",
        dir.to_str().unwrap(),
        "--scope-zone",
        "K1",
    ]);
    assert_eq!(text(&refused, "code"), "INVALID_ARGUMENT");
    let refused = f.raw_rejected(&[
        "create-workspace",
        "--store",
        &store,
        "--workspace-dir",
        dir.to_str().unwrap(),
        "--scope-shared",
        "true",
    ]);
    assert_eq!(text(&refused, "code"), "INVALID_ARGUMENT");
    // The paired case still creates the scoped workspace.
    f.workspace(
        &store,
        dir.to_str().unwrap(),
        "2401-DEMO",
        "KMD",
        Some("K1"),
        true,
    );
}

#[test]
fn a_rebase_carries_the_u12_levels_of_a_holed_plate() {
    let f = Fixture::new();
    let store = f.project("Shared", "2401-DEMO", "KM,K1:KMD");
    let seed = f.shared.root.join("w-12seed");
    f.workspace(
        &store,
        seed.to_str().unwrap(),
        "2401-DEMO",
        "KM",
        None,
        false,
    );
    let a = "019a7bf0-0000-7000-8000-0000000000c1";
    let b = "019a7bf0-0000-7000-8000-0000000000c2";
    f.ok_in(
        seed.to_str().unwrap(),
        "create-plate",
        &plate_args(a, "Seed plate"),
    );
    f.publish(&store, seed.to_str().unwrap());

    // Workspace A renames the shared plate; workspace B authors a holed plate of its own
    // section: the hole gives the element U12 level prims (`<part>/Reduced`) in its draft.
    let wa = f.shared.root.join("w-12a");
    let wb = f.shared.root.join("w-12b");
    f.workspace(&store, wa.to_str().unwrap(), "2401-DEMO", "KM", None, false);
    f.workspace(
        &store,
        wb.to_str().unwrap(),
        "2401-DEMO",
        "KMD",
        Some("K1"),
        false,
    );
    f.ok_in(
        wa.to_str().unwrap(),
        "update-element",
        &["--id", a, "--name", "A plate"],
    );
    f.ok_in(
        wb.to_str().unwrap(),
        "create-plate",
        &plate_args(b, "B plate"),
    );
    f.ok_in(
        wb.to_str().unwrap(),
        "add-hole",
        &["--id", b, "--hole-round", "250,150,20"],
    );
    let before = f.publish(&store, wa.to_str().unwrap());
    let km_before = f.layer_of(&store, &before, "2401-DEMO_KM.usda");
    let accepted = revision_of(std::path::Path::new(&store));
    let draft = revision_of(&wb);
    let reply = f.ok_in(
        &store,
        "rebase-workspace",
        &[
            "--workspace-dir",
            wb.to_str().unwrap(),
            "--op-id",
            "019a7bf0-0000-7000-8000-000000000610",
            "--expected-head",
            accepted.as_str(),
            "--expected-draft",
            draft.as_str(),
        ],
    );
    assert_eq!(text(&reply, "outcome"), "workspace_rebased");
    // The scope classifier reads the level prims as derived element state (a /Reduced delta
    // used to refuse the whole rebase as outside the closed schema).
    let published = f.publish(&store, wb.to_str().unwrap());
    assert!(
        String::from_utf8_lossy(&f.layer_of(&store, &published, "2401-DEMO_K1_KMD.usda"))
            .contains("B plate")
    );
    assert_eq!(
        km_before,
        f.layer_of(&store, &published, "2401-DEMO_KM.usda")
    );
}

// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! An original synthetic end plate made of existing records, with no connection generator.
//! The beam is welded to the plate. The column flange and the plate are drilled together.

use super::{
    Fixture, Json, Limits, SYNTHETIC, WASHERED, at, check_holes, check_removed_volume, fs, list,
    owned, strings, text,
};

const COLUMN: &str = "019a7bf0-0000-7000-8000-000000946101";
const BEAM: &str = "019a7bf0-0000-7000-8000-000000946102";
const PLATE: &str = "019a7bf0-0000-7000-8000-000000946103";
const WELD: &str = "019a7bf0-0000-7000-8000-000000946104";
const ROWS: &str = "019a7bf0-0000-7000-8000-000000946105";
const DRILL: &str = "019a7bf0-0000-7000-8000-000000946113";
const EDIT: &str = "019a7bf0-0000-7000-8000-000000946114";

fn frame() -> Fixture {
    let mut f = Fixture::new();
    f.ok(&owned(
        "define-material",
        &["--name", "FixtureSteel", "--density", "7850"],
    ));
    f.ok(&owned(
        "define-fastener",
        &["--fastener-library", SYNTHETIC, "--designation", WASHERED],
    ));
    // The column flange ends at Y=150. The beam starts at Y=162, leaving the plate thickness.
    for (id, kind, start, end, h, b, tw, tf) in [
        (
            COLUMN, "column", "0,0,0", "0,0,1000", "300", "220", "12", "15",
        ),
        (
            BEAM,
            "beam",
            "0,162,500",
            "0,1000,500",
            "180",
            "100",
            "8",
            "12",
        ),
    ] {
        let profile = f.ok(&owned(
            "define-profile",
            &[
                "--family", "i_shape", "--h", h, "--b", b, "--tw", tw, "--tf", tf, "--r", "0",
            ],
        ));
        let digest = text(at(&profile, &["definition"]), "digest");
        f.ok(&owned(
            "create-member",
            &[
                "--new-id",
                id,
                "--kind",
                kind,
                "--start",
                start,
                "--end",
                end,
                "--material",
                "FixtureSteel",
                "--profile-digest",
                &digest,
            ],
        ));
    }
    f.fork();
    f
}

/// The two negative cases vary only the last command, after both the plate and the
/// workshop assembly are already in the draft. The failed IDs are safe to reuse.
fn apply(f: &Fixture, base: &str, column: &str, gauge: &str) -> Vec<String> {
    let store = f.workspace.as_deref().unwrap();
    let line = |tokens: &[&str]| Json::Array(tokens.iter().map(|s| Json::text(*s)).collect());
    let script = Json::Array(vec![
        line(&[
            "create-plate",
            "--store",
            store,
            "--name",
            "EP1",
            "--material",
            "FixtureSteel",
            "--new-id",
            PLATE,
            "--width",
            "180",
            "--length",
            "300",
            "--thickness",
            "12",
            "--plane",
            "-90,162,350,1,0,0,0,0,1",
            "--op-id",
            "019a7bf0-0000-7000-8000-000000946111",
        ]),
        line(&[
            "create-weld",
            "--store",
            store,
            "--name",
            "W1",
            "--new-id",
            WELD,
            "--main",
            BEAM,
            "--secondary",
            PLATE,
            "--location",
            "workshop",
            "--assemble",
            "auto",
            "--side",
            "arrow",
            "--type",
            "fillet",
            "--size",
            "5",
            "--path",
            "contact",
            "--all-around",
            "true",
            "--op-id",
            "019a7bf0-0000-7000-8000-000000946112",
        ]),
        line(&[
            "create-bolt-group",
            "--store",
            store,
            "--name",
            "BG1",
            "--new-id",
            ROWS,
            "--parts",
            &format!("{column},{PLATE}"),
            "--designation",
            WASHERED,
            "--point1",
            "0,162,350",
            "--point2",
            "0,162,650",
            "--plane-normal",
            "0,1,0",
            "--offset-start",
            "40",
            "--count",
            "2",
            "--pitch",
            "220",
            "--row-spacings",
            gauge,
            "--cut-depth",
            "80",
            "--op-id",
            DRILL,
        ]),
    ]);
    let path = f.shared.root.join("end-plate.json");
    fs::write(&path, script.encode(&Limits::DEFAULT).unwrap()).unwrap();
    owned(
        "run-script",
        &["--file", path.to_str().unwrap(), "--atomic-base", base],
    )
}

#[derive(Debug, PartialEq)]
struct State {
    members: Vec<Json>,
    plates: Vec<Json>,
    assemblies: Vec<Json>,
    welds: Vec<Json>,
    groups: Vec<Json>,
}

/// Each call reopens the committed store in independent processes. Exclude the revision
/// envelope so that restoring a model through history can be compared record for record.
fn read(f: &Fixture) -> State {
    let parts = f.ok(&owned("inspect-elements", &[]));
    let records = |word| list(&f.ok(&owned(word, &[])), word).to_vec();
    State {
        members: list(&parts, "members").to_vec(),
        plates: list(&parts, "plates").to_vec(),
        assemblies: records("assemblies"),
        welds: records("welds"),
        groups: f.groups(),
    }
}

fn check(state: &State, op: &str, centres: &[[f64; 2]]) {
    assert_eq!(state.members.len(), 2);
    assert_eq!(state.plates.len(), 1);
    assert_eq!(state.assemblies.len(), 1);
    assert_eq!(state.welds.len(), 1);
    assert_eq!(state.groups.len(), 1);
    let column = &state.members[0];
    let beam = &state.members[1];
    let plate = &state.plates[0];
    assert_eq!(text(column, "element_id"), COLUMN);
    assert_eq!(text(beam, "element_id"), BEAM);
    assert_eq!(text(plate, "element_id"), PLATE);
    assert!(list(beam, "hole_records").is_empty());
    assert_eq!(text(&state.assemblies[0], "main"), BEAM);
    assert_eq!(strings(&state.assemblies[0], "parts"), [BEAM, PLATE]);
    let weld = &state.welds[0];
    assert_eq!(text(weld, "id"), WELD);
    assert_eq!(text(weld, "main"), BEAM);
    assert_eq!(text(weld, "secondary"), PLATE);
    assert_eq!(text(weld, "path_source"), "contact");
    assert_eq!(text(weld, "length_mm"), "744");
    let group = &state.groups[0];
    assert_eq!(text(group, "id"), ROWS);
    assert_eq!(strings(group, "parts"), [COLUMN, PLATE]);
    assert_eq!(text(group, "count"), centres.len().to_string());
    assert_eq!(text(group, "length_mm"), "50");
    check_holes(plate, column, ROWS, op, centres);
    // The 80 mm search straddles the plate face. Only the near 15 mm flange is cut.
    check_removed_volume(column, 9_840_000.0, 15.0, centres.len());
    check_removed_volume(plate, 648_000.0, 12.0, centres.len());
}

#[test]
fn a_welded_end_plate_and_two_bolt_rows_land_in_one_undoable_revision() {
    let f = frame();
    let bare = read(&f);
    let base = text(&f.ok(&owned("open-revision", &[])), "manifest_digest");
    let missing = "019a7bf0-0000-7000-8000-000000946109";
    assert_eq!(f.rejected(&apply(&f, &base, missing, "130")), "NOT_FOUND");
    assert_eq!(
        f.rejected(&apply(&f, &base, COLUMN, "260")),
        "INVALID_ARGUMENT"
    );
    assert_eq!(read(&f), bare);

    let place = apply(&f, &base, COLUMN, "130");
    let result = f.ok(&place);
    assert_eq!(text(&result, "outcome"), "batch_committed");
    assert_eq!(result.get("commands").unwrap(), &Json::uint(3));
    assert_eq!(text(at(&result, &["checks"]), "status"), "green");
    assert_eq!(text(&result, "revision_id"), f.head());
    assert_eq!(f.rejected(&place), "BASE_REVISION_MISMATCH");
    let placed = read(&f);
    // Local U,V map to world X=U-90, Z=V+350 on the vertical plate.
    check(
        &placed,
        DRILL,
        &[[25., 40.], [25., 260.], [155., 40.], [155., 260.]],
    );
    assert_eq!(strings(&placed.groups[0], "spacings_mm"), ["220"]);
    assert_eq!(strings(&placed.groups[0], "row_spacings_mm"), ["130"]);

    let edit = owned(
        "update-bolt-group",
        &[
            "--target",
            ROWS,
            "--offset-start",
            "70",
            "--spacings",
            "160",
            "--row-spacings",
            "140",
            "--op-id",
            EDIT,
        ],
    );
    f.ok(&edit);
    let head = f.head();
    assert_eq!(text(&f.ok(&edit), "outcome"), "bolt_group_replayed");
    assert_eq!(f.head(), head);
    assert_eq!(text(&f.ok(&owned("check-model", &[])), "status"), "green");
    let edited = read(&f);
    check(
        &edited,
        EDIT,
        &[[20., 70.], [20., 230.], [160., 70.], [160., 230.]],
    );
    assert_eq!(strings(&edited.groups[0], "spacings_mm"), ["160"]);
    assert_eq!(strings(&edited.groups[0], "row_spacings_mm"), ["140"]);
    assert_eq!(
        text(&edited.groups[0], "fastener"),
        text(&placed.groups[0], "fastener")
    );
    assert_eq!(edited.assemblies, placed.assemblies);
    assert_eq!(edited.welds, placed.welds);
    assert_eq!(edited.members[1], placed.members[1]);
    assert_ne!(
        text(&edited.members[0], "mesh_digest"),
        text(&placed.members[0], "mesh_digest")
    );
    assert_ne!(
        text(&edited.plates[0], "mesh_digest"),
        text(&placed.plates[0], "mesh_digest")
    );

    f.undo();
    assert_eq!(read(&f), placed);
    f.undo();
    assert_eq!(read(&f), bare);
    f.redo();
    assert_eq!(read(&f), placed);
    f.redo();
    assert_eq!(read(&f), edited);
}

/// Only the drilling pattern is driven. Exercise a change in cardinality on both
/// hosts without attributing ownership of the plate or weld to the group.
#[test]
fn end_plate_grid_grows_and_shrinks_without_leaving_surplus_holes() {
    let f = frame();
    let base = text(&f.ok(&owned("open-revision", &[])), "manifest_digest");
    f.ok(&apply(&f, &base, COLUMN, "130"));
    let initial = read(&f);
    let resize = |op, spacings, gauge| {
        owned(
            "update-bolt-group",
            &[
                "--target",
                ROWS,
                "--offset-start",
                "50",
                "--spacings",
                spacings,
                "--row-spacings",
                gauge,
                "--op-id",
                op,
            ],
        )
    };
    let two = "200";
    let three = "100,100";
    let grow = "019a7bf0-0000-7000-8000-000000946115";
    let shrink = "019a7bf0-0000-7000-8000-000000946116";
    let validate = |op, xs: [f64; 2], ys: &[f64]| {
        let state = read(&f);
        let centres: Vec<_> = xs
            .into_iter()
            .flat_map(|x| ys.iter().map(move |&y| [x, y]))
            .collect();
        check(&state, op, &centres);
        assert_eq!(state.members[1], initial.members[1]);
        assert_eq!(state.assemblies, initial.assemblies);
        assert_eq!(state.welds, initial.welds);
        assert_eq!(
            text(&state.groups[0], "fastener"),
            text(&initial.groups[0], "fastener")
        );
        let report = f.ok(&owned("check-model", &[]));
        assert_eq!(text(&report, "status"), "green", "{op}: {report:?}");
        state
    };
    let stations = [50., 250.];
    f.ok(&resize(EDIT, two, "130"));
    let before = validate(EDIT, [25., 155.], &stations);

    assert_eq!(strings(&before.groups[0], "spacings_mm"), ["200"]);
    assert_eq!(strings(&before.groups[0], "row_spacings_mm"), ["130"]);

    // Outside the plate. A refused operation must leave even its id reusable.
    assert_eq!(f.rejected(&resize(grow, three, "260")), "INVALID_ARGUMENT");
    assert_eq!(read(&f), before);
    let edit = resize(grow, three, "140");
    f.ok(&edit);
    let expanded = validate(grow, [20., 160.], &[50., 150., 250.]);
    assert_eq!(strings(&expanded.groups[0], "spacings_mm"), ["100"; 2]);
    assert_eq!(strings(&expanded.groups[0], "row_spacings_mm"), ["140"]);
    let head = f.head();
    assert_eq!(text(&f.ok(&edit), "outcome"), "bolt_group_replayed");
    assert_eq!(f.head(), head);
    assert_eq!(read(&f), expanded);
    f.undo();
    assert_eq!(read(&f), before);
    f.redo();
    assert_eq!(read(&f), expanded);

    // A fresh op authors fresh hole records but restores identical drilled meshes.
    f.ok(&resize(shrink, two, "130"));
    let restored = validate(shrink, [25., 155.], &stations);
    assert_eq!(restored.groups, before.groups);
    for (a, b) in [
        (&before.members[0], &restored.members[0]),
        (&before.plates[0], &restored.plates[0]),
    ] {
        assert_eq!(text(a, "mesh_digest"), text(b, "mesh_digest"));
    }
}

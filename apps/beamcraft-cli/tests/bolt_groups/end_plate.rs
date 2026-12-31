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

mod drawing;

fn frame() -> Fixture {
    frame_for(SYNTHETIC, WASHERED, "220", "0,162,500")
}

fn frame_for(library: &str, designation: &str, width: &str, beam_start: &str) -> Fixture {
    let mut f = Fixture::new();
    f.ok(&owned(
        "define-material",
        &["--name", "FixtureSteel", "--density", "7850"],
    ));
    f.ok(&owned(
        "define-fastener",
        &["--fastener-library", library, "--designation", designation],
    ));
    // The beam starts one plate thickness beyond the column flange at Y=150.
    for (id, kind, start, end, h, b, tw, tf) in [
        (
            COLUMN, "column", "0,0,0", "0,0,1000", "300", width, "12", "15",
        ),
        (
            BEAM,
            "beam",
            beam_start,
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

const OWNER: &str = "019a7bf0-0000-7000-8000-000000960006";

fn owner_frame() -> Fixture {
    frame_for(
        concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../environments/europe/din-fasteners.usda"
        ),
        "M20",
        "320",
        "0,170,500",
    )
}

fn binding() -> String {
    format!(
        "record-create --name EP --kind end_plate_v1 --scope {COLUMN},{BEAM},{PLATE},{WELD},{ROWS} --new-id {OWNER} --op-id 019a7bf0-0000-7000-8000-000000960010"
    )
}

fn place_owner(f: &Fixture, base: &str, binding: &str) -> Vec<String> {
    let store = f.workspace.as_deref().unwrap();
    let lines = [
        format!(
            "create-plate --name PLT7 --material FixtureSteel --new-id {PLATE} --width 210 --length 502.5 --thickness 20 --plane -105,170,295,1,0,0,0,0,1 --op-id 019a7bf0-0000-7000-8000-000000960007"
        ),
        format!(
            "create-weld --name W1 --new-id {WELD} --main {BEAM} --secondary {PLATE} --location workshop --assemble auto --side arrow --type fillet --size 5 --path contact --all-around true --op-id 019a7bf0-0000-7000-8000-000000960008"
        ),
        format!(
            "create-bolt-group --name BG1 --new-id {ROWS} --parts {COLUMN},{PLATE} --designation M20 --point1 0,170,295 --point2 0,170,797.5 --plane-normal 0,1,0 --offset-start 55 --count 4 --offset-end 55 --row-spacings 115 --cut-depth 80 --op-id {DRILL}"
        ),
        binding.to_owned(),
    ];
    let script = Json::Array(
        lines
            .iter()
            .map(|line| {
                Json::Array(
                    line.split_whitespace()
                        .chain(["--store", store])
                        .map(Json::text)
                        .collect(),
                )
            })
            .collect(),
    );
    let path = f.shared.root.join("component.json");
    fs::write(&path, script.encode(&Limits::DEFAULT).unwrap()).unwrap();
    owned(
        "run-script",
        &["--file", path.to_str().unwrap(), "--atomic-base", base],
    )
}

fn expand(target: &str, gauge: &str) -> Vec<String> {
    owned(
        "update-bolt-group",
        &[
            "--target",
            target,
            "--count",
            "6",
            "--offset-end",
            "55",
            "--row-spacings",
            gauge,
            "--op-id",
            EDIT,
        ],
    )
}

#[test]
fn end_plate_owner_drives_eight_to_twelve_and_back() {
    const NAME_OP: &str = "019a7bf0-0000-7000-8000-000000960021";
    const START_OP: &str = "019a7bf0-0000-7000-8000-000000960022";
    const EDIT2: &str = "019a7bf0-0000-7000-8000-000000960023";
    const APPROVE_OP: &str = "019a7bf0-0000-7000-8000-000000960024";
    let f = owner_frame();
    let store = f.workspace.as_deref().unwrap();
    let base = text(&f.ok(&owned("open-revision", &[])), "manifest_digest");
    let bare = read(&f);
    let bind = binding();
    let place = |binding: &str| place_owner(&f, &base, binding);
    assert_eq!(
        f.rejected(&place(
            &bind.replace(WELD, "019a7bf0-0000-7000-8000-000000960099")
        )),
        "NOT_FOUND"
    );
    assert_eq!(read(&f), bare);
    let result = f.ok(&place(&bind));
    assert_eq!(text(&result, "outcome"), "batch_committed");
    let head = f.head();
    let retry = bind
        .split_whitespace()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    assert_eq!(text(&f.ok(&retry), "outcome"), "record_created_replayed");
    assert_eq!(f.head(), head);
    let duplicate = bind
        .replace(OWNER, "019a7bf0-0000-7000-8000-000000960016")
        .replace("000000960010", "000000960020");
    assert_eq!(
        f.rejected(
            &duplicate
                .split_whitespace()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        ),
        "DEPENDENCY_CONFLICT"
    );
    let bindings = || list(&f.ok(&owned("record-list", &[])), "records").to_vec();
    let saved = bindings();
    assert_eq!(saved.len(), 1);
    for (key, value) in [
        ("kind", "end_plate_v1"),
        ("id", OWNER),
        ("beam", BEAM),
        ("column", COLUMN),
        ("plate", PLATE),
        ("weld", WELD),
        ("bolt_group", ROWS),
    ] {
        assert_eq!(text(&saved[0], key), value);
    }
    let inspect = |n: usize, gauge: f64| {
        let s = read(&f);
        assert_eq!(bindings(), saved);
        assert_eq!(text(&s.groups[0], "id"), ROWS);
        assert_eq!(text(&s.groups[0], "count"), (2 * n).to_string());
        assert_eq!(
            strings(&s.groups[0], "row_spacings_mm"),
            [gauge.to_string()]
        );
        for part in [&s.members[0], &s.plates[0]] {
            let holes = list(part, "hole_records");
            assert_eq!(holes.len(), 2 * n);
            assert!(holes.iter().all(|h| text(h, "generated_by") == ROWS));
        }
        let dims = at(&s.plates[0], &["dimensions_mm"]);
        assert_eq!(dims.get("width").unwrap().float().unwrap(), 210.0);
        assert_eq!(dims.get("length").unwrap().float().unwrap(), 502.5);
        assert_eq!(dims.get("thickness").unwrap().float().unwrap(), 20.0);
        let polygons = list(&s.plates[0], "holes_mm");
        assert_eq!(polygons.len(), 2 * n);
        let mut plate_stations = Vec::new();
        for (i, polygon) in polygons.iter().enumerate() {
            let x = 105.0 + if i < n { -gauge / 2.0 } else { gauge / 2.0 };
            // Both longitudinal edges retain the measured 55 mm distance.
            let y = 55.0 + (i % n) as f64 * 392.5 / (n - 1) as f64;
            let points = polygon.array().unwrap();
            assert!(points.len() >= 3);
            plate_stations.push(
                points
                    .iter()
                    .map(|point| point.array().unwrap()[1].float().unwrap())
                    .sum::<f64>()
                    / points.len() as f64,
            );
            for point in points {
                let p = point.array().unwrap();
                assert!(
                    ((p[0].float().unwrap() - x).hypot(p[1].float().unwrap() - y) - 11.0).abs()
                        < 1e-8
                );
            }
        }
        let check_stations = |mut actual: Vec<f64>| {
            actual.sort_by(f64::total_cmp);
            let expected: Vec<_> = (0..n)
                .flat_map(|i| [55.0 + i as f64 * 392.5 / (n - 1) as f64; 2])
                .collect();
            assert_eq!(actual.len(), expected.len());
            for (actual, expected) in actual.iter().zip(expected) {
                assert!((*actual - expected).abs() < 1e-8);
            }
            assert!((actual[0] - 55.0).abs() < 1e-8);
            assert!((502.5 - actual[actual.len() - 1] - 55.0).abs() < 1e-8);
        };
        check_stations(plate_stations);
        // The CLI inspection exposes only member hole identities. Reopen the same
        // committed workspace via the engine to read the actual cutter axes, rather
        // than inferring the column's drilling from the bolt group's requested spacing.
        let reopened = beamcraft_commands::workspace::open_workspace(
            &f.shared.root.join("store"),
            std::path::Path::new(store),
        )
        .unwrap();
        let report = beamcraft_commands::plate::inspect(&reopened).unwrap();
        let column = report
            .members
            .iter()
            .find(|member| member.authored.id.to_string() == COLUMN)
            .unwrap();
        assert_eq!(
            column.authored.axis_points_mm,
            [[0.0, 0.0, 0.0], [0.0, 0.0, 1000.0]]
        );
        let mut column_stations = Vec::new();
        for hole in &column.authored.hole_records {
            assert_eq!(hole.owner.unwrap().to_string(), ROWS);
            assert!(hole.polygon_mm.len() >= 3);
            for [x, y] in &hole.polygon_mm {
                assert!((x.hypot(*y) - 11.0).abs() < 1e-8);
            }
            // The straight vertical column's member-axis coordinate is world Z;
            // measure both end offsets against the shared plate's span [295, 797.5].
            column_stations.push(hole.axis_point_mm[2] - 295.0);
        }
        check_stations(column_stations);
        s
    };
    let first = inspect(4, 115.);
    f.undo();
    assert_eq!(read(&f), bare);
    assert!(bindings().is_empty());
    f.redo();
    assert_eq!(read(&f), first);
    assert_eq!(f.rejected(&expand(ROWS, "170")), "DEPENDENCY_CONFLICT");
    for id in [PLATE, WELD, ROWS, OWNER] {
        assert_eq!(
            f.rejected(&owned("delete-element", &["--id", id])),
            "DEPENDENCY_CONFLICT"
        );
    }
    assert_eq!(f.rejected(&expand(OWNER, "400")), "INVALID_ARGUMENT");
    assert_eq!(read(&f), first);
    f.ok(&expand(OWNER, "170"));
    let expanded = inspect(6, 170.);
    assert_eq!(first.assemblies, expanded.assemblies);
    assert_eq!(first.welds, expanded.welds);
    assert_eq!(first.members[1], expanded.members[1]);
    let head = f.head();
    assert_eq!(
        text(&f.ok(&expand(OWNER, "170")), "outcome"),
        "bolt_group_replayed"
    );
    assert_eq!(f.head(), head);
    // The accepted id belongs to the owner request. Aiming it at the group is a
    // different request identity: refuse without mutation instead of replaying.
    assert_eq!(f.rejected(&expand(ROWS, "170")), "OP_ID_REUSE");
    assert_eq!(read(&f), expanded);
    f.undo();
    assert_eq!(inspect(4, 115.), first);
    f.redo();
    assert_eq!(inspect(6, 170.), expanded);
    f.ok(&owned(
        "update-bolt-group",
        &[
            "--target",
            OWNER,
            "--count",
            "4",
            "--offset-end",
            "55",
            "--row-spacings",
            "115",
        ],
    ));
    let restored = inspect(4, 115.);
    assert_eq!(
        text(&restored.plates[0], "mesh_digest"),
        text(&first.plates[0], "mesh_digest")
    );
    assert_eq!(
        text(&restored.members[0], "mesh_digest"),
        text(&first.members[0], "mesh_digest")
    );

    // Input placement and non-layout fields are driven: refuse without a write.
    assert_eq!(
        f.rejected(&owned(
            "transform-elements",
            &[
                "--id",
                COLUMN,
                "--move-from",
                "0,0,0",
                "--move-to",
                "10,0,0"
            ],
        )),
        "DEPENDENCY_CONFLICT"
    );
    // The joint assembly must keep the beam as its main part; there is no detach
    // in this slice, so an independent rewrite would brick the owner.
    let assembly = text(&first.assemblies[0], "id");
    assert_eq!(
        f.rejected(&owned(
            "set-main-part",
            &["--id", PLATE, "--assembly-id", &assembly],
        )),
        "DEPENDENCY_CONFLICT"
    );
    assert_eq!(
        f.rejected(&owned(
            "update-bolt-group",
            &[
                "--target",
                OWNER,
                "--name",
                "EPX",
                "--count",
                "6",
                "--offset-end",
                "55",
                "--row-spacings",
                "170",
                "--op-id",
                NAME_OP,
            ],
        )),
        "INVALID_ARGUMENT"
    );
    assert_eq!(
        f.rejected(&owned(
            "update-bolt-group",
            &[
                "--target",
                OWNER,
                "--offset-start",
                "60",
                "--count",
                "6",
                "--offset-end",
                "55",
                "--row-spacings",
                "170",
                "--op-id",
                START_OP,
            ],
        )),
        "INVALID_ARGUMENT"
    );
    // Approving numbering freezes the joint: a fresh owner edit refuses, while the
    // accepted operation still replays from its recorded request.
    let token = text(&f.ok(&owned("preview-numbering", &[])), "preview_token");
    f.ok(&owned(
        "approve-numbering",
        &["--preview-token", &token, "--op-id", APPROVE_OP],
    ));
    let head = f.head();
    assert_eq!(
        f.rejected(&owned(
            "update-bolt-group",
            &[
                "--target",
                OWNER,
                "--count",
                "6",
                "--offset-end",
                "55",
                "--row-spacings",
                "170",
                "--op-id",
                EDIT2,
            ],
        )),
        "DEPENDENCY_CONFLICT"
    );
    assert_eq!(f.head(), head);
    assert_eq!(
        text(&f.ok(&expand(OWNER, "170")), "outcome"),
        "bolt_group_replayed"
    );
    assert_eq!(f.head(), head);
}

/// The window addresses an owner with the two editable values through its isolated worker.
/// A solve is the engine's own decision on the pinned head and writes nothing; the edit
/// commits exactly that drilling as one revision, and both refuse as the CLI does.
#[test]
fn an_owner_edit_previews_the_drilling_it_commits() {
    use beamcraft_commands::worker::{
        EndPlateEdit, EndPlateValues, edit_end_plate_at, end_plate_preview_at,
    };
    use beamcraft_host::control::{Cancellation, Control};
    use beamcraft_model::digest::{ContentDigest, Sha256};
    use beamcraft_model::{ErrorCode, id::ElementId};
    use std::path::{Path, PathBuf};

    /// Every byte under `root`, paths included: a solve or a refusal must not touch one.
    fn tree(root: &Path) -> String {
        fn files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
            let mut entries: Vec<_> = std::fs::read_dir(dir)
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .collect();
            entries.sort();
            for path in entries {
                if path.is_dir() {
                    files(&path, out);
                } else {
                    out.push(path);
                }
            }
        }
        let mut paths = Vec::new();
        files(root, &mut paths);
        let mut bytes = Vec::new();
        for path in paths {
            bytes.extend_from_slice(path.to_string_lossy().as_bytes());
            bytes.push(0);
            bytes.extend_from_slice(&std::fs::read(&path).unwrap());
        }
        Sha256::digest(&bytes).unwrap().to_string()
    }

    let f = owner_frame();
    let store = PathBuf::from(f.workspace.as_deref().unwrap());
    let worker = Path::new(env!("CARGO_BIN_EXE_beamcraft")).with_file_name(format!(
        "beamcraft-usd-worker{}",
        std::env::consts::EXE_SUFFIX
    ));
    assert!(
        worker.is_file(),
        "build beamcraft-usd-worker before this test"
    );
    let control = || Control::new(None, Cancellation::default()).unwrap();
    let pin = |f: &Fixture| {
        text(&f.ok(&owned("open-revision", &[])), "manifest_digest")
            .parse::<ContentDigest>()
            .unwrap()
    };
    let before_binding = pin(&f);
    let base = before_binding.to_string();
    f.ok(&place_owner(&f, &base, &binding()));
    let owner = ElementId::parse(OWNER).unwrap();
    let plate = ElementId::parse(PLATE).unwrap();
    let shown = pin(&f);
    let head = f.head();
    let bound = read(&f);
    let bytes = tree(&f.shared.root);
    // Six equally spaced stations between the two 55 mm end offsets, two columns.
    let twelve = EndPlateValues {
        spacings_mm: vec![78.5; 5],
        gauge_mm: 170.0,
    };
    let preview = |owner: ElementId, values: EndPlateValues, pin: ContentDigest| {
        end_plate_preview_at(&worker, store.clone(), pin, owner, values, &control())
    };
    let solved = preview(owner, twelve.clone(), shown).unwrap();
    // Solved on the displayed revision: not one byte of the fixture changed.
    assert_eq!(tree(&f.shared.root), bytes);
    assert_eq!(f.head(), head);
    assert_eq!(read(&f), bound);
    assert_eq!(solved.spacings_mm, vec![78.5; 5]);
    assert_eq!((solved.stations, solved.columns), (6, 2));
    assert_eq!(solved.member_holes, 12);
    assert!(solved.plate_holes.iter().all(|hole| hole.part == plate));
    // Plate-local centres of the round holes, sorted for an order-independent comparison.
    let centres = |polygons: &[Vec<[f64; 2]>]| {
        let mut centres: Vec<[f64; 2]> = polygons
            .iter()
            .map(|polygon| {
                assert!(polygon.len() >= 3);
                let n = polygon.len() as f64;
                polygon
                    .iter()
                    .fold([0.0; 2], |[sx, sy], [x, y]| [sx + x / n, sy + y / n])
            })
            .collect();
        centres.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
        centres
    };
    let expected: Vec<[f64; 2]> = [20.0, 190.0]
        .into_iter()
        .flat_map(|x| (0..6).map(move |i| [x, 55.0 + i as f64 * 78.5]))
        .collect();
    let solved_polygons: Vec<_> = solved
        .plate_holes
        .iter()
        .map(|hole| hole.polygon_mm.clone())
        .collect();
    let solved_centres = centres(&solved_polygons);
    // Plate-local 105 ± 85 from the plate's near edge, 55 + i · 78.5 along it.
    let near = |actual: &[[f64; 2]], expected: &[[f64; 2]]| {
        assert_eq!(actual.len(), expected.len(), "{actual:?}");
        for (actual, expected) in actual.iter().zip(expected) {
            assert!(
                (actual[0] - expected[0]).abs() < 1e-6 && (actual[1] - expected[1]).abs() < 1e-6,
                "{actual:?} is not at {expected:?}"
            );
        }
    };
    near(&solved_centres, &expected);
    // Ø22: every vertex of every solved polygon lies on its hole circle.
    for (polygon, centre) in solved_polygons.iter().zip(&solved_centres) {
        assert!(
            polygon
                .iter()
                .all(|[x, y]| { ((x - centre[0]).hypot(y - centre[1]) - 11.0).abs() < 1e-8 })
        );
    }
    // Typed refusals of the solve: an unfitting gauge, a role that is not the owner, and a
    // revision the window no longer displays. Each leaves the head and the model untouched.
    let outside = EndPlateValues {
        spacings_mm: vec![78.5; 5],
        gauge_mm: 400.0,
    };
    for (target, values, pin, code) in [
        (owner, outside.clone(), shown, ErrorCode::InvalidArgument),
        (
            ElementId::parse(ROWS).unwrap(),
            twelve.clone(),
            shown,
            ErrorCode::NotFound,
        ),
        (
            owner,
            twelve.clone(),
            before_binding,
            ErrorCode::BaseRevisionMismatch,
        ),
    ] {
        let error = preview(target, values, pin).expect_err("a typed refusal");
        assert_eq!(error.code, code, "{}", error.message);
        assert_eq!(tree(&f.shared.root), bytes, "a refused solve wrote");
    }
    assert_eq!(f.head(), head);
    assert_eq!(read(&f), bound);
    // The edit commits what the solve showed, as one revision.
    let refused = edit_end_plate_at(
        &worker,
        EndPlateEdit {
            store: store.clone(),
            actor: None,
            owner,
            values: outside,
        },
        &control(),
    )
    .expect_err("a typed refusal");
    assert_eq!(refused.code, ErrorCode::InvalidArgument);
    assert_eq!(tree(&f.shared.root), bytes, "a refused edit wrote");
    assert_eq!(f.head(), head);
    let applied = edit_end_plate_at(
        &worker,
        EndPlateEdit {
            store: store.clone(),
            actor: None,
            owner,
            values: twelve,
        },
        &control(),
    )
    .unwrap();
    assert_eq!(applied.id, owner);
    assert!(!applied.replayed);
    assert_ne!(applied.revision.id, head);
    assert_eq!(applied.revision.id, f.head());
    // The solve read the revision before, and the edit advanced the head by one.
    assert_eq!(applied.revision.sequence, solved.sequence + 1);
    // The CLI reads back the committed drilling: the solved polygons, on both hosts.
    let committed = read(&f);
    assert_eq!(text(&committed.groups[0], "count"), "12");
    assert_eq!(strings(&committed.groups[0], "spacings_mm"), ["78.5"; 5]);
    assert_eq!(strings(&committed.groups[0], "row_spacings_mm"), ["170"]);
    let polygons: Vec<Vec<[f64; 2]>> = list(&committed.plates[0], "holes_mm")
        .iter()
        .map(|polygon| {
            polygon
                .array()
                .unwrap()
                .iter()
                .map(|point| {
                    let point = point.array().unwrap();
                    [point[0].float().unwrap(), point[1].float().unwrap()]
                })
                .collect()
        })
        .collect();
    near(&centres(&polygons), &solved_centres);
    let column_holes = list(&committed.members[0], "hole_records");
    assert_eq!(column_holes.len(), 12);
    assert!(
        column_holes
            .iter()
            .all(|hole| text(hole, "generated_by") == ROWS)
    );
    assert_eq!(committed.assemblies, bound.assemblies);
    assert_eq!(committed.welds, bound.welds);
    assert_eq!(committed.members[1], bound.members[1]);
    // One undo unit: a single step returns the bound model, so the edit wrote one revision.
    f.undo();
    assert_eq!(read(&f), bound);
    f.redo();
    // An approved joint is frozen: the solve refuses as the commit does, and writes nothing.
    let token = text(&f.ok(&owned("preview-numbering", &[])), "preview_token");
    f.ok(&owned(
        "approve-numbering",
        &[
            "--preview-token",
            &token,
            "--op-id",
            "019a7bf0-0000-7000-8000-000000960031",
        ],
    ));
    let frozen = f.head();
    let again = EndPlateValues {
        spacings_mm: vec![78.5; 5],
        gauge_mm: 170.0,
    };
    let error = preview(owner, again, pin(&f)).expect_err("a typed refusal");
    assert_eq!(error.code, ErrorCode::DependencyConflict);
    assert_eq!(f.head(), frozen);
}

/// A base plate owns its plate and anchors, but its column is also an end plate's drilling
/// host. Binding the base must not freeze the already-bound end plate's ordinary layout.
#[test]
fn base_plate_binding_keeps_the_end_plate_owner_editable() {
    const BASE_PLATE: &str = "019a7bf0-0000-7000-8000-000000967102";
    const ANCHORS: &str = "019a7bf0-0000-7000-8000-000000967103";
    const BASE_OWNER: &str = "019a7bf0-0000-7000-8000-000000967104";
    const BASE_EDIT: &str = "019a7bf0-0000-7000-8000-000000980015";
    let f = owner_frame();
    let library = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../environments/europe/din-fasteners.usda"
    );
    f.ok(&owned(
        "define-fastener",
        &["--fastener-library", library, "--designation", "ANCHOR-M30"],
    ));
    let profile = f.ok(&owned(
        "define-profile",
        &[
            "--family", "i_shape", "--h", "300", "--b", "320", "--tw", "14", "--tf", "15", "--r",
            "0",
        ],
    ));
    let different_section = text(at(&profile, &["definition"]), "digest");
    let base = text(&f.ok(&owned("open-revision", &[])), "manifest_digest");
    f.ok(&place_owner(&f, &base, &binding()));

    // Existing end plate first, then a different plate with anchor-only drilling underneath
    // the same column. The base plate operations do not write the column.
    let store = f.workspace.as_deref().unwrap();
    let base = text(&f.ok(&owned("open-revision", &[])), "manifest_digest");
    let lines = [
        format!(
            "create-plate --name BP1 --material FixtureSteel --new-id {BASE_PLATE} --width 560 --length 400 --thickness 20 --thickness-side bottom --plane -280,-200,0,1,0,0,0,1,0 --op-id 019a7bf0-0000-7000-8000-000000967111"
        ),
        format!(
            "create-bolt-group --name AN1 --new-id {ANCHORS} --parts {BASE_PLATE} --designation ANCHOR-M30 --point1 -280,0,0 --point2 280,0,0 --plane-normal 0,0,-1 --offset-start 80 --count 2 --offset-end 80 --row-spacings 200 --length-mode fixed --length 400 --op-id 019a7bf0-0000-7000-8000-000000967112"
        ),
        format!(
            "record-create --name BP --kind base_plate_v1 --scope {COLUMN},{BASE_PLATE},{ANCHORS} --new-id {BASE_OWNER} --op-id 019a7bf0-0000-7000-8000-000000967113"
        ),
    ];
    let script = Json::Array(
        lines
            .iter()
            .map(|line| {
                Json::Array(
                    line.split_whitespace()
                        .chain(["--store", store])
                        .map(Json::text)
                        .collect(),
                )
            })
            .collect(),
    );
    let path = f.shared.root.join("shared-column-base-plate.json");
    fs::write(&path, script.encode(&Limits::DEFAULT).unwrap()).unwrap();
    assert_eq!(
        text(
            &f.ok(&owned(
                "run-script",
                &["--file", path.to_str().unwrap(), "--atomic-base", &base]
            )),
            "outcome"
        ),
        "batch_committed"
    );
    fn by_id<'a>(rows: &'a [Json], key: &str, id: &str) -> &'a Json {
        rows.iter().find(|row| text(row, key) == id).unwrap()
    }
    let bindings = || list(&f.ok(&owned("record-list", &[])), "records").to_vec();
    let saved = bindings();
    assert_eq!(saved.len(), 2);
    assert_eq!(text(by_id(&saved, "id", OWNER), "column"), COLUMN);
    assert_eq!(text(by_id(&saved, "id", BASE_OWNER), "column"), COLUMN);
    let initial = read(&f);
    let group = |s: &State, id: &str| by_id(&s.groups, "id", id).clone();
    let plate = |s: &State, id: &str| by_id(&s.plates, "element_id", id).clone();
    let member = |s: &State, id: &str| by_id(&s.members, "element_id", id).clone();
    assert_eq!(strings(&group(&initial, ANCHORS), "parts"), [BASE_PLATE]);
    assert_eq!(text(&group(&initial, ROWS), "count"), "8");

    // Every ordinary independent mutation must still fail atomically. In particular
    // a section or pose change is not the shared column's verified drilling write.
    for refused in [
        owned(
            "update-element",
            &["--id", COLUMN, "--profile-digest", &different_section],
        ),
        owned(
            "transform-elements",
            &[
                "--id",
                COLUMN,
                "--move-from",
                "0,0,0",
                "--move-to",
                "10,0,0",
            ],
        ),
        owned("update-element", &["--id", BASE_PLATE, "--thickness", "25"]),
        owned("update-element", &["--id", PLATE, "--thickness", "25"]),
        owned("delete-element", &["--id", COLUMN]),
        owned("delete-element", &["--id", BASE_PLATE]),
        owned(
            "update-bolt-group",
            &["--target", ANCHORS, "--row-spacings", "160"],
        ),
        owned(
            "update-bolt-group",
            &["--target", ROWS, "--row-spacings", "170"],
        ),
    ] {
        assert_eq!(f.rejected(&refused), "DEPENDENCY_CONFLICT");
    }
    assert_eq!(read(&f), initial);
    assert_eq!(bindings(), saved);

    // Prior to the fix the base plate's independent guard rejects this owner edit.
    f.ok(&expand(OWNER, "170"));
    let edited = read(&f);
    assert_eq!(bindings(), saved);
    assert_eq!(group(&edited, ANCHORS), group(&initial, ANCHORS));
    assert_eq!(plate(&edited, BASE_PLATE), plate(&initial, BASE_PLATE));
    assert_eq!(member(&edited, BEAM), member(&initial, BEAM));
    assert_eq!(edited.welds, initial.welds);
    assert_eq!(edited.assemblies, initial.assemblies);
    let column = member(&edited, COLUMN);
    let old_column = member(&initial, COLUMN);
    for key in [
        "axis_points_mm",
        "placement",
        "profile_digest",
        "section_mm",
    ] {
        assert_eq!(column.get(key), old_column.get(key), "{key}");
    }
    assert_eq!(text(&group(&edited, ROWS), "count"), "12");
    assert_eq!(strings(&group(&edited, ROWS), "row_spacings_mm"), ["170"]);
    for part in [&column, &plate(&edited, PLATE)] {
        let holes = list(part, "hole_records");
        assert_eq!(holes.len(), 12);
        assert!(holes.iter().all(|h| text(h, "generated_by") == ROWS));
    }
    let check = f.ok(&owned("check-model", &[]));
    // The existing contact rule may be unknown for this synthetic end plate;
    // no actual check failure is introduced by the shared-column owner edit.
    assert!(
        matches!(text(&check, "status").as_str(), "green" | "unknown"),
        "{check:?}"
    );
    f.undo();
    assert_eq!(read(&f), initial);
    assert_eq!(bindings(), saved);
    f.redo();
    assert_eq!(read(&f), edited);

    // The reciprocal base owner edit is still admitted, without touching the
    // end plate's group or its drilling in the shared column.
    f.ok(&owned(
        "update-bolt-group",
        &[
            "--target",
            BASE_OWNER,
            "--row-spacings",
            "160",
            "--op-id",
            BASE_EDIT,
        ],
    ));
    let anchored = read(&f);
    assert_eq!(bindings(), saved);
    assert_eq!(member(&anchored, COLUMN), column);
    assert_eq!(group(&anchored, ROWS), group(&edited, ROWS));
    assert_eq!(plate(&anchored, PLATE), plate(&edited, PLATE));
    assert_eq!(
        strings(&group(&anchored, ANCHORS), "row_spacings_mm"),
        ["160"]
    );
    let base_plate = plate(&anchored, BASE_PLATE);
    let holes = list(&base_plate, "hole_records");
    assert_eq!(holes.len(), 4);
    assert!(holes.iter().all(|h| text(h, "generated_by") == ANCHORS));
}

/// A compatible joint on the far flange of the same column binds as the other side of the
/// column (issue 947.4): its outputs stay its own, and the layout edit of the first side
/// rewrites the drilling host they share while it keeps this side's holes.
#[test]
fn a_second_joint_on_a_bound_column_is_the_other_side() {
    const BEAM2: &str = "019a7bf0-0000-7000-8000-000000946201";
    const PLATE2: &str = "019a7bf0-0000-7000-8000-000000946202";
    const WELD2: &str = "019a7bf0-0000-7000-8000-000000946203";
    const GROUP2: &str = "019a7bf0-0000-7000-8000-000000946204";
    const OWNER: &str = "019a7bf0-0000-7000-8000-000000946205";
    const OWNER2: &str = "019a7bf0-0000-7000-8000-000000946206";
    const BIND: &str = "019a7bf0-0000-7000-8000-000000946211";
    const MEMBER_OP: &str = "019a7bf0-0000-7000-8000-000000946212";
    const PLATE_OP: &str = "019a7bf0-0000-7000-8000-000000946213";
    const WELD_OP: &str = "019a7bf0-0000-7000-8000-000000946214";
    const GROUP_OP: &str = "019a7bf0-0000-7000-8000-000000946215";
    const BIND2: &str = "019a7bf0-0000-7000-8000-000000946216";
    const EDIT: &str = "019a7bf0-0000-7000-8000-000000946217";
    let place_mirrored = |f: &Fixture| {
        let store = f.workspace.as_deref().unwrap();
        // The second beam needs a profile of its own; the first frame's definition is
        // already pinned, so pin a distinct one for the mirrored beam.
        let profile = f.ok(&owned(
            "define-profile",
            &[
                "--family", "i_shape", "--h", "200", "--b", "100", "--tw", "8", "--tf", "12",
                "--r", "0",
            ],
        ));
        let digest = text(at(&profile, &["definition"]), "digest");
        let base = text(&f.ok(&owned("open-revision", &[])), "manifest_digest");
        let line = |tokens: &[&str]| Json::Array(tokens.iter().map(|s| Json::text(*s)).collect());
        let script = Json::Array(vec![
            line(&[
                "create-member",
                "--store",
                store,
                "--new-id",
                BEAM2,
                "--kind",
                "beam",
                "--start",
                "0,-162,500",
                "--end",
                "0,-1000,500",
                "--material",
                "FixtureSteel",
                "--profile-digest",
                &digest,
                "--op-id",
                MEMBER_OP,
            ]),
            line(&[
                "create-plate",
                "--store",
                store,
                "--name",
                "EP2",
                "--material",
                "FixtureSteel",
                "--new-id",
                PLATE2,
                "--width",
                "180",
                "--length",
                "300",
                "--thickness",
                "12",
                "--plane",
                "-90,-150,350,1,0,0,0,0,1",
                "--op-id",
                PLATE_OP,
            ]),
            line(&[
                "create-weld",
                "--store",
                store,
                "--name",
                "W2",
                "--new-id",
                WELD2,
                "--main",
                BEAM2,
                "--secondary",
                PLATE2,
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
                WELD_OP,
            ]),
            line(&[
                "create-bolt-group",
                "--store",
                store,
                "--name",
                "BG2",
                "--new-id",
                GROUP2,
                "--parts",
                &format!("{COLUMN},{PLATE2}"),
                "--designation",
                WASHERED,
                "--point1",
                "0,-162,350",
                "--point2",
                "0,-162,650",
                "--plane-normal",
                "0,-1,0",
                "--offset-start",
                "40",
                "--count",
                "2",
                "--pitch",
                "220",
                "--row-spacings",
                "130",
                "--cut-depth",
                "80",
                "--op-id",
                GROUP_OP,
            ]),
        ]);
        let path = f.shared.root.join("second-joint.json");
        fs::write(&path, script.encode(&Limits::DEFAULT).unwrap()).unwrap();
        f.ok(&owned(
            "run-script",
            &["--file", path.to_str().unwrap(), "--atomic-base", &base],
        ));
    };
    let bind = |owner: &str, op: &str| {
        owned(
            "record-create",
            &[
                "--name",
                "EP1",
                "--kind",
                "end_plate_v1",
                "--scope",
                &format!("{COLUMN},{BEAM},{PLATE},{WELD},{ROWS}"),
                "--new-id",
                owner,
                "--op-id",
                op,
            ],
        )
    };
    let bind_second = owned(
        "record-create",
        &[
            "--name",
            "EP2J",
            "--kind",
            "end_plate_v1",
            "--scope",
            &format!("{COLUMN},{BEAM2},{PLATE2},{WELD2},{GROUP2}"),
            "--new-id",
            OWNER2,
            "--op-id",
            BIND2,
        ],
    );
    let bindings = |f: &Fixture| list(&f.ok(&owned("record-list", &[])), "records").to_vec();
    // Positive control in a separate workspace: the mirror is a valid component
    // without a competing owner, and binding does not regenerate any geometry.
    let control = frame();
    place_mirrored(&control);
    let second_unbound = read(&control);
    control.ok(&bind_second);
    let independent = bindings(&control);
    assert_eq!(independent.len(), 1);
    assert_eq!(text(&independent[0], "id"), OWNER2);
    assert_eq!(read(&control), second_unbound);
    // Both joints must already exist, unbound, before testing ownership conflict.
    // Creating a drilling group after the first bind would fail for another reason.
    let f = frame();
    place_mirrored(&f);
    let placed_base = text(&f.ok(&owned("open-revision", &[])), "manifest_digest");
    f.ok(&apply(&f, &placed_base, COLUMN, "130"));
    let both_unbound = read(&f);
    assert_eq!(both_unbound.groups.len(), 2);
    assert_eq!(both_unbound.plates.len(), 2);
    assert!(bindings(&f).is_empty());
    f.ok(&bind(OWNER, BIND));
    let first = read(&f);
    assert_eq!(first, both_unbound);
    let saved = bindings(&f);
    assert_eq!(saved.len(), 1);
    assert_eq!(text(&saved[0], "id"), OWNER);
    // Binding the second side regenerates no geometry.
    f.ok(&bind_second);
    assert_eq!(read(&f), first);
    let both = bindings(&f);
    assert_eq!(both.len(), 2);
    assert_eq!(text(&both[1], "id"), OWNER2);
    // The first owner still drives its layout on the shared column.
    f.ok(&owned(
        "update-bolt-group",
        &[
            "--target",
            OWNER,
            "--spacings",
            "220",
            "--row-spacings",
            "140",
            "--op-id",
            EDIT,
        ],
    ));
    let edited = read(&f);
    assert_eq!(strings(&edited.groups[0], "row_spacings_mm"), ["140"]);
    assert_eq!(text(&edited.groups[0], "count"), "4");
    assert_eq!(edited.groups[1], first.groups[1]);
    assert_eq!(edited.plates[1], first.plates[1]);
    // The column keeps the holes of the side that did not edit, by their owner.
    let owners = |state: &State| {
        let mut owners: Vec<String> = list(&state.members[0], "hole_records")
            .iter()
            .map(|hole| text(hole, "generated_by"))
            .collect();
        owners.sort();
        owners
    };
    assert_eq!(owners(&edited), owners(&first));
    assert_eq!(
        owners(&edited),
        [ROWS, ROWS, ROWS, ROWS, GROUP2, GROUP2, GROUP2, GROUP2]
    );
    assert_eq!(bindings(&f), both);
}

/// The first state of the reference clip of #961: the joint of [`place_owner`] with its bolt
/// group created at gauge 110 and four rows. [`place_owner`] keeps gauge 115 for the tests that
/// already read it.
fn place_source_owner(f: &Fixture, base: &str, binding: &str) -> Vec<String> {
    let store = f.workspace.as_deref().unwrap();
    let lines = [
        format!(
            "create-plate --name PLT7 --material FixtureSteel --new-id {PLATE} --width 210 --length 502.5 --thickness 20 --plane -105,170,295,1,0,0,0,0,1 --op-id 019a7bf0-0000-7000-8000-000000960007"
        ),
        format!(
            "create-weld --name W1 --new-id {WELD} --main {BEAM} --secondary {PLATE} --location workshop --assemble auto --side arrow --type fillet --size 5 --path contact --all-around true --op-id 019a7bf0-0000-7000-8000-000000960008"
        ),
        format!(
            "create-bolt-group --name BG1 --new-id {ROWS} --parts {COLUMN},{PLATE} --designation M20 --point1 0,170,295 --point2 0,170,797.5 --plane-normal 0,1,0 --offset-start 55 --count 4 --offset-end 55 --row-spacings 110 --cut-depth 80 --op-id {DRILL}"
        ),
        binding.to_owned(),
    ];
    let script = Json::Array(
        lines
            .iter()
            .map(|line| {
                Json::Array(
                    line.split_whitespace()
                        .chain(["--store", store])
                        .map(Json::text)
                        .collect(),
                )
            })
            .collect(),
    );
    let path = f.shared.root.join("source-component.json");
    fs::write(&path, script.encode(&Limits::DEFAULT).unwrap()).unwrap();
    owned(
        "run-script",
        &["--file", path.to_str().unwrap(), "--atomic-base", base],
    )
}

/// #961 / #946: observed end-plate states, in seconds. Dimensions are W × L × T in mm.
/// Run from the repository root with the native prerequisites:
/// cargo test -p beamcraft-cli --test bolt_groups clip_matrix_runs_gauge_then_rows_through_the_owner
/// cargo test -p beamcraft-cli --test video1 end_plates::
///
/// Plate 65, beam 6: 180 × 437.9 × 15, automatic gauge 110, end distance 50.
/// See video1/end_plates.rs (beam_6): separate atomic creations, NOT an owner edit.
/// - 22: M20/Ø22, auto 3 rows → 6 holes, 9.0 kg; fixture expects green.
/// - 24: M22/Ø24, 5 rows → 10 holes, 8.7 kg; absent from Europe DIN library.
/// - 27: M27/Ø29, 5 rows → 10 holes, 8.5 kg; explicit 2 mm clearance, unknown.
/// The rafter slope there fits the displayed length; it is not measured from the clip.
///
/// Plate 25, beam 24: 210 × 502.5 × 20, M20/Ø22, end distance 55. This test
/// uses synthetic supports and a fixture weld, not inferred hidden joint dimensions.
/// The masses below are panel readings; video1/end_plates.rs (beam_24) checks the
/// initial mass on the library rafter. This fixture checks geometry, not mass.
/// - 47: atomic plate + contact weld + group + end_plate_v1; 110 × 4 → 8 holes, 16.1 kg.
/// - 49: owner row-spacings 160, 4 rows → 8 holes, 16.1 kg.
/// - 50–51: owner row-spacings 170, 4 rows → 8 holes, 16.1 kg.
/// - 52: owner count 6, gauge still 170 → 12 holes, 15.9 kg.
/// - 56: up/down 90 → 210 × 632.5 × 20, 12 holes, 20.1 kg.
/// - 56.75: sides 28 → 246 × 632.5 × 20, 12 holes, 23.7 kg.
/// Last two states are observation only: the separate end_plate_extensions tests
/// do not establish this combined resize. No live sheet or full frame is asserted.
/// The original 47/50/52 fixture verdict is one unknown column/plate clash, not green.
#[test]
fn clip_matrix_runs_gauge_then_rows_through_the_owner() {
    const MID_OP: &str = "019a7bf0-0000-7000-8000-000000960045";
    const GAUGE_OP: &str = "019a7bf0-0000-7000-8000-000000960041";
    const ROWS_OP: &str = "019a7bf0-0000-7000-8000-000000960042";
    const OUTSIDE_OP: &str = "019a7bf0-0000-7000-8000-000000960043";
    const GROUP_OP: &str = "019a7bf0-0000-7000-8000-000000960044";
    let f = owner_frame();
    let store = f.workspace.as_deref().unwrap();
    let revision = || f.ok(&owned("open-revision", &[]));
    let sequence = |reply: &Json| text(reply, "sequence").parse::<u64>().unwrap();
    let initial = revision();
    let base = text(&initial, "manifest_digest");
    let start = sequence(&initial);
    let placed = f.ok(&place_source_owner(&f, &base, &binding()));
    assert_eq!(text(&placed, "outcome"), "batch_committed");
    assert_eq!(sequence(&revision()), start + 1);
    let bindings = || list(&f.ok(&owned("record-list", &[])), "records").to_vec();
    let saved = bindings();
    assert_eq!(saved.len(), 1);
    for (key, value) in [
        ("kind", "end_plate_v1"),
        ("id", OWNER),
        ("column", COLUMN),
        ("beam", BEAM),
        ("plate", PLATE),
        ("weld", WELD),
        ("bolt_group", ROWS),
    ] {
        assert_eq!(text(&saved[0], key), value);
    }

    // Plate-local millimetres: `u` from the plate's left edge, `v` from its bottom edge. Across
    // the clip's sheet reads `50 | 110 | 50` and then `20 | 170 | 20`. Along it every state
    // keeps 55 at both ends, with the rows equally spaced over the remaining 392.5.
    let expected = |columns: [f64; 2], rows: usize| -> Vec<[f64; 2]> {
        columns
            .into_iter()
            .flat_map(|u| (0..rows).map(move |i| [u, 55.0 + i as f64 * 392.5 / (rows - 1) as f64]))
            .collect()
    };
    // The centre of every plate hole, sorted so that the comparison does not depend on the
    // order of the polygons, after checking that each is a circle of radius 11 (Ø22).
    let centres = |polygons: &[Json]| -> Vec<[f64; 2]> {
        let mut centres: Vec<[f64; 2]> = polygons
            .iter()
            .map(|polygon| {
                let points = polygon.array().unwrap();
                assert!(points.len() >= 3);
                let n = points.len() as f64;
                let centre = points.iter().fold([0.0; 2], |[su, sv], point| {
                    let point = point.array().unwrap();
                    [
                        su + point[0].float().unwrap() / n,
                        sv + point[1].float().unwrap() / n,
                    ]
                });
                assert!(points.iter().all(|point| {
                    let point = point.array().unwrap();
                    ((point[0].float().unwrap() - centre[0])
                        .hypot(point[1].float().unwrap() - centre[1])
                        - 11.0)
                        .abs()
                        < 1e-8
                }));
                centre
            })
            .collect();
        centres.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
        centres
    };
    let near = |actual: &[[f64; 2]], expected: &[[f64; 2]], what: &str| {
        assert_eq!(actual.len(), expected.len(), "{what}");
        for (actual, expected) in actual.iter().zip(expected) {
            assert!(
                (actual[0] - expected[0]).abs() < 1e-6 && (actual[1] - expected[1]).abs() < 1e-6,
                "{what}: {actual:?} is not at {expected:?}"
            );
        }
    };
    let check_contact = |gauge: f64| {
        let report = f.ok(&owned("check-model", &[]));
        // The intermediate 49 s sample has no recorded native verdict. Allow a clean
        // result there, otherwise require the same single unresolved contact.
        if (gauge - 160.0).abs() < 1e-8 && text(&report, "status") == "green" {
            assert!(list(&report, "findings").is_empty());
            return;
        }
        assert_eq!(text(&report, "status"), "unknown");
        assert_eq!(report.get("findings_total").unwrap().unsigned().unwrap(), 1);
        let findings = list(&report, "findings");
        assert_eq!(findings.len(), 1);
        assert_eq!(text(&findings[0], "rule"), "PART_CLASH");
        assert_eq!(text(&findings[0], "status"), "unknown");
        let mut parties: Vec<String> = list(&findings[0], "elements")
            .iter()
            .map(|element| text(element, "id"))
            .collect();
        parties.sort();
        let mut joint = vec![COLUMN.to_owned(), PLATE.to_owned()];
        joint.sort();
        assert_eq!(parties, joint);
    };
    let state = |columns: [f64; 2], rows: usize, gauge: f64| -> State {
        let s = read(&f);
        assert_eq!(bindings(), saved);
        assert_eq!(s.groups.len(), 1);
        assert_eq!(s.welds.len(), 1);
        assert_eq!(s.assemblies.len(), 1);
        assert_eq!(s.plates.len(), 1);
        assert_eq!(s.members.len(), 2);
        assert_eq!(text(&s.plates[0], "element_id"), PLATE);
        assert_eq!(text(&s.members[0], "element_id"), COLUMN);
        assert_eq!(text(&s.members[1], "element_id"), BEAM);
        assert_eq!(text(&s.assemblies[0], "main"), BEAM);
        assert_eq!(strings(&s.assemblies[0], "parts"), [BEAM, PLATE]);
        let weld = &s.welds[0];
        assert_eq!(text(weld, "id"), WELD);
        assert_eq!(text(weld, "main"), BEAM);
        assert_eq!(text(weld, "secondary"), PLATE);
        assert_eq!(text(weld, "path_source"), "contact");
        let group = &s.groups[0];
        assert_eq!(strings(group, "parts"), [COLUMN, PLATE]);
        assert_eq!(text(group, "id"), ROWS);
        assert_eq!(text(group, "count"), (2 * rows).to_string());
        assert_eq!(strings(group, "row_spacings_mm"), [gauge.to_string()]);
        assert_eq!(strings(group, "spacings_mm").len(), rows - 1);
        let dims = at(&s.plates[0], &["dimensions_mm"]);
        assert_eq!(dims.get("width").unwrap().float().unwrap(), 210.0);
        assert_eq!(dims.get("length").unwrap().float().unwrap(), 502.5);
        assert_eq!(dims.get("thickness").unwrap().float().unwrap(), 20.0);
        let want = expected(columns, rows);
        near(
            &centres(list(&s.plates[0], "holes_mm")),
            &want,
            "plate holes",
        );
        for part in [&s.members[0], &s.plates[0]] {
            let holes = list(part, "hole_records");
            assert_eq!(holes.len(), 2 * rows);
            assert!(holes.iter().all(|hole| text(hole, "generated_by") == ROWS));
        }
        assert!(list(&s.members[1], "hole_records").is_empty());
        // The CLI lists only the identities of member holes. Reopen the committed workspace
        // through the engine and read the column's cutters themselves.
        let reopened = beamcraft_commands::workspace::open_workspace(
            &f.shared.root.join("store"),
            std::path::Path::new(store),
        )
        .unwrap();
        let report = beamcraft_commands::plate::inspect(&reopened).unwrap();
        let column = report
            .members
            .iter()
            .find(|member| member.authored.id.to_string() == COLUMN)
            .unwrap();
        assert_eq!(
            column.authored.axis_points_mm,
            [[0.0, 0.0, 0.0], [0.0, 0.0, 1000.0]]
        );
        let mut cutters = Vec::new();
        let mut flange: Option<f64> = None;
        for hole in &column.authored.hole_records {
            assert_eq!(hole.owner.unwrap().to_string(), ROWS);
            assert!(hole.polygon_mm.len() >= 3);
            for [x, y] in &hole.polygon_mm {
                assert!((x.hypot(*y) - 11.0).abs() < 1e-8);
            }
            // One section coordinate of the member frame is the hole's column; the other is the
            // flange, the same for every hole.
            let [u, v, w] = hole.axis_point_mm;
            let (across, through) =
                [(u, v), (v, u)][usize::from((u.abs() - gauge / 2.0).abs() >= 1e-8)];
            assert!(
                (across.abs() - gauge / 2.0).abs() < 1e-8,
                "{:?} is not in a column at {}",
                hole.axis_point_mm,
                gauge / 2.0
            );
            if let Some(seen) = flange {
                assert!(
                    (seen - through).abs() < 1e-8,
                    "{through} is not the flange of the other column holes, {seen}"
                );
            }
            flange = Some(through);
            // A bolt through a flange is square to the member axis.
            assert!(hole.axis_direction[2].abs() < 1e-9);
            // The straight vertical column's member-axis coordinate is world Z. The plate spans
            // [295, 797.5], so both hosts are read against the same line.
            // Match side and station together: independent counts miss two holes
            // on the same side at one station compensated by the opposite side elsewhere.
            cutters.push([columns[usize::from(across > 0.0)], w - 295.0]);
        }
        cutters.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
        near(&cutters, &want, "column holes");
        check_contact(gauge);
        s
    };

    // The final drilling edit of the clip, six rows: sent once, then sent again for the replay.
    let rows = || {
        owned(
            "update-bolt-group",
            &[
                "--target",
                OWNER,
                "--count",
                "6",
                "--offset-end",
                "55",
                "--op-id",
                ROWS_OP,
            ],
        )
    };
    let narrow = state([50.0, 160.0], 4, 110.0);
    let set_gauge = |mm: &str, op: &str| {
        f.ok(&owned(
            "update-bolt-group",
            &["--target", OWNER, "--row-spacings", mm, "--op-id", op],
        ));
    };
    set_gauge("160", MID_OP);
    assert_eq!(sequence(&revision()), start + 2);
    let intermediate = state([25.0, 185.0], 4, 160.0);
    set_gauge("170", GAUGE_OP);
    assert_eq!(sequence(&revision()), start + 3);
    let wide = state([20.0, 190.0], 4, 170.0);
    f.ok(&rows());
    assert_eq!(sequence(&revision()), start + 4);
    let six = state([20.0, 190.0], 6, 170.0);
    // Only the drilling moved: the weld, the assembly and the beam are the same records.
    for other in [&intermediate, &wide, &six] {
        assert_eq!(other.assemblies, narrow.assemblies);
        assert_eq!(other.welds, narrow.welds);
        assert_eq!(other.members[1], narrow.members[1]);
    }
    assert_ne!(
        text(&wide.plates[0], "mesh_digest"),
        text(&narrow.plates[0], "mesh_digest")
    );
    assert_ne!(
        text(&six.plates[0], "mesh_digest"),
        text(&wide.plates[0], "mesh_digest")
    );

    // Typed refusals: each leaves the last state and the head as they are.
    for (args, code) in [
        (
            owned(
                "update-bolt-group",
                &[
                    "--target",
                    OWNER,
                    "--row-spacings",
                    "400",
                    "--op-id",
                    OUTSIDE_OP,
                ],
            ),
            "INVALID_ARGUMENT",
        ),
        (
            owned(
                "update-bolt-group",
                &[
                    "--target",
                    ROWS,
                    "--row-spacings",
                    "170",
                    "--op-id",
                    GROUP_OP,
                ],
            ),
            "DEPENDENCY_CONFLICT",
        ),
        (
            owned("delete-element", &["--id", PLATE]),
            "DEPENDENCY_CONFLICT",
        ),
        (
            owned("delete-element", &["--id", OWNER]),
            "DEPENDENCY_CONFLICT",
        ),
    ] {
        assert_eq!(f.rejected(&args), code);
    }
    assert_eq!(read(&f), six);

    // The accepted edit replays from its recorded request and writes nothing.
    let head = f.head();
    assert_eq!(text(&f.ok(&rows()), "outcome"), "bolt_group_replayed");
    assert_eq!(f.head(), head);
    assert_eq!(read(&f), six);

    // Each edit is one undo unit, and history restores every earlier state record for record.
    f.undo();
    assert_eq!(read(&f), wide);
    f.undo();
    assert_eq!(read(&f), intermediate);
    f.undo();
    assert_eq!(read(&f), narrow);
    f.redo();
    assert_eq!(read(&f), intermediate);
    f.redo();
    assert_eq!(read(&f), wide);
    f.redo();
    assert_eq!(read(&f), six);
}

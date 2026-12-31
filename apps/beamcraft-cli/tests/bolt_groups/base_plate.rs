// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! An original synthetic base plate made of existing records, with no connection generator.
//! A column stands on a plate that a group of anchor rods holds down. Every dimension is a
//! synthetic fixture value, not a dimension taken from a recording.

use super::{Fixture, Json, Limits, at, fs, list, owned, strings, text};

const DIN: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../environments/europe/din-fasteners.usda"
);
const COLUMN: &str = "019a7bf0-0000-7000-8000-000000967101";
const PLATE: &str = "019a7bf0-0000-7000-8000-000000967102";
const ANCHORS: &str = "019a7bf0-0000-7000-8000-000000967103";
const OWNER: &str = "019a7bf0-0000-7000-8000-000000967104";
const PLATE_OP: &str = "019a7bf0-0000-7000-8000-000000967111";
const DRILL: &str = "019a7bf0-0000-7000-8000-000000967112";
const BIND: &str = "019a7bf0-0000-7000-8000-000000967113";
const EDIT: &str = "019a7bf0-0000-7000-8000-000000967114";
const RESTORE: &str = "019a7bf0-0000-7000-8000-000000967115";
const REOPEN: &str = "019a7bf0-0000-7000-8000-000000967116";

/// The end plate joint of issue 960 on the same column (issue 983, the reverse creation order).
const JOINT_BEAM: &str = "019a7bf0-0000-7000-8000-000000967301";
const JOINT_PLATE: &str = "019a7bf0-0000-7000-8000-000000967302";
const JOINT_WELD: &str = "019a7bf0-0000-7000-8000-000000967303";
const JOINT_ROWS: &str = "019a7bf0-0000-7000-8000-000000967304";
const JOINT_OWNER: &str = "019a7bf0-0000-7000-8000-000000967305";
const JOINT_PLATE_OP: &str = "019a7bf0-0000-7000-8000-000000967311";
const JOINT_WELD_OP: &str = "019a7bf0-0000-7000-8000-000000967312";
const JOINT_DRILL: &str = "019a7bf0-0000-7000-8000-000000967313";
const JOINT_BIND: &str = "019a7bf0-0000-7000-8000-000000967314";
const JOINT_EDIT: &str = "019a7bf0-0000-7000-8000-000000967315";
const BASE_EDIT: &str = "019a7bf0-0000-7000-8000-000000967316";

/// The plate is 560 x 400 x 20 with its top face on `z = 0`, where the column starts.
const PLATE_LINE: &str = "create-plate --name BP1 --material FixtureSteel --new-id {PLATE} --width 560 --length 400 --thickness 20 --thickness-side bottom --plane -280,-200,0,1,0,0,0,1,0";
/// Four anchor rods: two stations 400 apart, 80 mm inside the long edges, and one gauge of
/// 200 across, each 400 long from its top nut to the end of its rod.
const ANCHOR_LINE: &str = "create-bolt-group --name AN1 --new-id {ANCHORS} --parts {PLATE} --designation ANCHOR-M30 --point1 -280,0,0 --point2 280,0,0 --plane-normal 0,0,-1 --offset-start 80 --count 2 --offset-end 80 --row-spacings 200 --length-mode fixed --length 400";

/// The plate of the end plate joint, 20 thick against the flange face at `y = 150`.
const JOINT_PLATE_LINE: &str = "create-plate --name PLT7 --material FixtureSteel --new-id {JOINT_PLATE} --width 210 --length 502.5 --thickness 20 --plane -105,170,295,1,0,0,0,0,1";
/// The beam is welded to that plate in the workshop.
const JOINT_WELD_LINE: &str = "create-weld --name W1 --new-id {JOINT_WELD} --main {JOINT_BEAM} --secondary {JOINT_PLATE} --location workshop --assemble auto --side arrow --type fillet --size 5 --path contact --all-around true";
/// The column flange and the plate are drilled together: four stations, two rows 115 apart.
const JOINT_ROWS_LINE: &str = "create-bolt-group --name BG1 --new-id {JOINT_ROWS} --parts {COLUMN},{JOINT_PLATE} --designation M20 --point1 0,170,295 --point2 0,170,797.5 --plane-normal 0,1,0 --offset-start 55 --count 4 --offset-end 55 --row-spacings 115 --cut-depth 80";
const JOINT_BIND_LINE: &str = "record-create --name EP --kind end_plate_v1 --scope {COLUMN},{JOINT_BEAM},{JOINT_PLATE},{JOINT_WELD},{JOINT_ROWS} --new-id {JOINT_OWNER}";

fn frame() -> Fixture {
    let mut f = column_frame("300");
    f.fork();
    f
}

/// The material, both fasteners of the thread and a 300 deep I-column of flange width `width`
/// that starts at the origin. No workspace is forked yet.
fn column_frame(width: &str) -> Fixture {
    let f = Fixture::new();
    f.ok(&owned(
        "define-material",
        &["--name", "FixtureSteel", "--density", "7850"],
    ));
    f.ok(&owned(
        "define-fastener",
        &["--fastener-library", DIN, "--designation", "ANCHOR-M30"],
    ));
    // The ordinary bolt of the same thread, for the refusal.
    f.ok(&owned(
        "define-fastener",
        &["--fastener-library", DIN, "--designation", "M30"],
    ));
    let profile = f.ok(&owned(
        "define-profile",
        &[
            "--family", "i_shape", "--h", "300", "--b", width, "--tw", "12", "--tf", "15", "--r",
            "0",
        ],
    ));
    let digest = text(at(&profile, &["definition"]), "digest");
    f.ok(&owned(
        "create-member",
        &[
            "--new-id",
            COLUMN,
            "--kind",
            "column",
            "--start",
            "0,0,0",
            "--end",
            "0,0,1000",
            "--material",
            "FixtureSteel",
            "--profile-digest",
            &digest,
        ],
    ));
    f
}

/// One atomic script of `lines`, each with its own operation id, over the pinned base.
fn script<const N: usize>(
    f: &Fixture,
    name: &str,
    base: &str,
    lines: [String; N],
    ops: [&str; N],
) -> Vec<String> {
    let store = f.workspace.as_deref().unwrap();
    let script = Json::Array(
        lines
            .iter()
            .zip(ops)
            .map(|(line, op)| {
                Json::Array(
                    line.split_whitespace()
                        .chain(["--store", store, "--op-id", op])
                        .map(Json::text)
                        .collect(),
                )
            })
            .collect(),
    );
    let path = f.shared.root.join(name);
    fs::write(&path, script.encode(&Limits::DEFAULT).unwrap()).unwrap();
    owned(
        "run-script",
        &["--file", path.to_str().unwrap(), "--atomic-base", base],
    )
}

/// The anchor line over the plate, with its identities substituted.
fn anchor_line(anchors: &str) -> String {
    anchors
        .replace("{PLATE}", PLATE)
        .replace("{ANCHORS}", ANCHORS)
}

/// The plate, its anchors and the binding, in one revision.
fn apply(f: &Fixture, base: &str, scope: &str, anchors: &str) -> Vec<String> {
    script(
        f,
        "base-plate.json",
        base,
        [
            PLATE_LINE.replace("{PLATE}", PLATE),
            anchor_line(anchors),
            format!(
                "record-create --name BP --kind base_plate_v1 --scope {scope} --new-id {OWNER}"
            ),
        ],
        [PLATE_OP, DRILL, BIND],
    )
}

#[derive(Debug, PartialEq)]
struct State {
    members: Vec<Json>,
    plates: Vec<Json>,
    groups: Vec<Json>,
    bindings: Vec<Json>,
}

/// Each call reopens the committed store in independent processes, so every comparison below
/// is also a comparison of what a fresh process reads back.
fn read(f: &Fixture) -> State {
    let parts = f.ok(&owned("inspect-elements", &[]));
    State {
        members: list(&parts, "members").to_vec(),
        plates: list(&parts, "plates").to_vec(),
        groups: f.groups(),
        bindings: list(&f.ok(&owned("record-list", &[])), "records").to_vec(),
    }
}

/// The anchor holes of the plate in its own frame: 30 mm rods in 36 mm holes, two stations
/// 400 apart and two rows `gauge` apart, centred on the plate.
fn check(state: &State, op: &str, gauge: f64) {
    assert_eq!(state.members.len(), 1);
    assert_eq!(state.plates.len(), 1);
    assert_eq!(state.groups.len(), 1);
    assert_eq!(state.bindings.len(), 1);
    let column = &state.members[0];
    let plate = &state.plates[0];
    assert_eq!(text(column, "element_id"), COLUMN);
    assert_eq!(text(plate, "element_id"), PLATE);
    // The anchors stand beside the column: it is never drilled.
    assert!(list(column, "hole_records").is_empty());
    for (key, value) in [
        ("kind", "base_plate_v1"),
        ("id", OWNER),
        ("column", COLUMN),
        ("plate", PLATE),
        ("anchors", ANCHORS),
    ] {
        assert_eq!(text(&state.bindings[0], key), value);
    }
    let group = &state.groups[0];
    assert_eq!(text(group, "id"), ANCHORS);
    assert_eq!(strings(group, "parts"), [PLATE]);
    assert_eq!(text(group, "count"), "4");
    assert_eq!(text(group, "length_mode"), "fixed");
    assert_eq!(text(group, "length_mm"), "400");
    assert_eq!(text(group, "hole_mode"), "generate");
    assert_eq!(text(group, "hole_clearance_mm"), "6");
    assert_eq!(strings(group, "spacings_mm"), ["400"]);
    assert_eq!(strings(group, "row_spacings_mm"), [gauge.to_string()]);
    let dims = at(plate, &["dimensions_mm"]);
    for (key, value) in [("width", 560.0), ("length", 400.0), ("thickness", 20.0)] {
        assert_eq!(dims.get(key).unwrap().float().unwrap(), value);
    }
    let holes = list(plate, "hole_records");
    assert_eq!(holes.len(), 4);
    let op = beamcraft_model::id::OpId::parse(op).unwrap();
    for (serial, hole) in holes.iter().enumerate() {
        assert_eq!(text(hole, "generated_by"), ANCHORS);
        let expected = steel::model::command::derived_op_id(op, serial).unwrap();
        assert_eq!(text(hole, "operation_id"), expected.to_string());
    }
    // The plate's origin is (-280, -200, 0): the stations sit at U = 80 and 480.
    let polygons = list(plate, "holes_mm");
    let sort = |points: &mut Vec<[f64; 2]>| {
        points.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    };
    let mut centres: Vec<[f64; 2]> = polygons
        .iter()
        .map(|polygon| {
            let points = polygon.array().unwrap();
            assert!(points.len() >= 3);
            let mut centre = [0.0; 2];
            for point in points {
                let p = point.array().unwrap();
                for axis in 0..2 {
                    centre[axis] += p[axis].float().unwrap();
                }
            }
            let count = points.len() as f64;
            centre.map(|value| value / count)
        })
        .collect();
    sort(&mut centres);
    let mut expected: Vec<[f64; 2]> = [80.0, 480.0]
        .into_iter()
        .flat_map(|u| [200.0 - gauge / 2.0, 200.0 + gauge / 2.0].map(|v| [u, v]))
        .collect();
    sort(&mut expected);
    assert_eq!(centres.len(), expected.len());
    // A centroid is an average of ring vertices: compare within rounding, never exactly.
    for (centre, expected) in centres.iter().zip(&expected) {
        assert!(
            (centre[0] - expected[0]).abs() < 1e-8 && (centre[1] - expected[1]).abs() < 1e-8,
            "{centre:?} against {expected:?}"
        );
    }
    for polygon in polygons {
        for point in polygon.array().unwrap() {
            let p = point.array().unwrap();
            let nearest = expected
                .iter()
                .map(|c| (p[0].float().unwrap() - c[0]).hypot(p[1].float().unwrap() - c[1]))
                .fold(f64::MAX, f64::min);
            assert!((nearest - 18.0).abs() < 1e-8, "{point:?}");
        }
    }
}

/// The world extent of the committed anchors' hardware, read through the engine from a
/// fresh process: 56 mm washers and 46 mm nuts above the plate, and each rod ending 400 mm
/// under the face of its top nut, where its embedded nut closes it. `across` is the gauge.
fn anchor_extent(f: &Fixture, across: f64) -> ([f64; 3], [f64; 3]) {
    let store = f.workspace.as_deref().unwrap();
    let reopened = beamcraft_commands::workspace::open_workspace(
        &f.shared.root.join("store"),
        std::path::Path::new(store),
    )
    .unwrap();
    let report = beamcraft_commands::plate::inspect(&reopened).unwrap();
    let entry = report
        .snapshot
        .element(&beamcraft_model::id::ElementId::parse(ANCHORS).unwrap())
        .expect("the anchors are one connection element");
    let (min, max) = (entry.full.world_bounds.min, entry.full.world_bounds.max);
    let across = across / 2.0 + 28.0;
    for (got, want) in min
        .iter()
        .zip([-228.0, -across, -370.4])
        .chain(max.iter().zip([228.0, across, 29.6]))
    {
        assert!((got - want).abs() < 1e-6, "{got} against {want}");
    }
    (min, max)
}

fn gauge(target: &str, value: &str, op: &str) -> Vec<String> {
    owned(
        "update-bolt-group",
        &["--target", target, "--row-spacings", value, "--op-id", op],
    )
}

/// The frame of the end plate joint on a column 320 wide, as in the forward-order test of
/// #984, with the beam of that joint, which starts one plate thickness beyond the flange face
/// at `y = 150`.
fn joint_frame() -> Fixture {
    let mut f = column_frame("320");
    f.ok(&owned(
        "define-fastener",
        &["--fastener-library", DIN, "--designation", "M20"],
    ));
    let profile = f.ok(&owned(
        "define-profile",
        &[
            "--family", "i_shape", "--h", "180", "--b", "100", "--tw", "8", "--tf", "12", "--r",
            "0",
        ],
    ));
    let digest = text(at(&profile, &["definition"]), "digest");
    f.ok(&owned(
        "create-member",
        &[
            "--new-id",
            JOINT_BEAM,
            "--kind",
            "beam",
            "--start",
            "0,170,500",
            "--end",
            "0,1000,500",
            "--material",
            "FixtureSteel",
            "--profile-digest",
            &digest,
        ],
    ));
    f.fork();
    f
}

/// A joint line with its identities substituted.
fn joint_line(line: &str) -> String {
    [
        ("{COLUMN}", COLUMN),
        ("{JOINT_BEAM}", JOINT_BEAM),
        ("{JOINT_PLATE}", JOINT_PLATE),
        ("{JOINT_WELD}", JOINT_WELD),
        ("{JOINT_ROWS}", JOINT_ROWS),
        ("{JOINT_OWNER}", JOINT_OWNER),
    ]
    .into_iter()
    .fold(line.to_owned(), |line, (from, to)| line.replace(from, to))
}

/// The joint's plate and its drilling of the column, in one revision and without an owner.
fn drill_joint(f: &Fixture, base: &str) -> Vec<String> {
    script(
        f,
        "joint-rows.json",
        base,
        [joint_line(JOINT_PLATE_LINE), joint_line(JOINT_ROWS_LINE)],
        [JOINT_PLATE_OP, JOINT_DRILL],
    )
}

/// The whole end plate joint in one revision: the plate and its drilling, the weld and the
/// binding.
fn place_joint(f: &Fixture, base: &str) -> Vec<String> {
    script(
        f,
        "joint.json",
        base,
        [
            joint_line(JOINT_PLATE_LINE),
            joint_line(JOINT_WELD_LINE),
            joint_line(JOINT_ROWS_LINE),
            joint_line(JOINT_BIND_LINE),
        ],
        [JOINT_PLATE_OP, JOINT_WELD_OP, JOINT_DRILL, JOINT_BIND],
    )
}

fn by_id<'a>(rows: &'a [Json], key: &str, id: &str) -> &'a Json {
    rows.iter().find(|row| text(row, key) == id).unwrap()
}

/// The column of `state`: it keeps the pose and the section it had in `before`, because no
/// joint edit moves or re-sections the base plate's column.
fn column_unchanged<'a>(state: &'a State, before: &State) -> &'a Json {
    let column = by_id(&state.members, "element_id", COLUMN);
    let old = by_id(&before.members, "element_id", COLUMN);
    for key in [
        "axis_points_mm",
        "placement",
        "profile_digest",
        "section_mm",
    ] {
        assert_eq!(column.get(key), old.get(key), "{key}");
    }
    column
}

/// The number of holes of a part, each of which is generated by `group`.
fn holes_of(part: &Json, group: &str) -> usize {
    let holes = list(part, "hole_records");
    assert!(
        holes.iter().all(|hole| text(hole, "generated_by") == group),
        "{holes:?}"
    );
    holes.len()
}

#[test]
fn a_base_plate_binds_its_anchors_and_keeps_its_identity_through_edits() {
    let f = frame();
    let base = text(&f.ok(&owned("open-revision", &[])), "manifest_digest");
    let bare = read(&f);
    assert_eq!(bare.members.len(), 1);
    assert!(bare.plates.is_empty() && bare.groups.is_empty() && bare.bindings.is_empty());
    let scope = format!("{COLUMN},{PLATE},{ANCHORS}");
    let auto = ANCHOR_LINE.replace(" --length-mode fixed --length 400", "");
    // The ordinary M30 bolt of the same set through the same plate.
    let bolt = anchor_line(
        &ANCHOR_LINE
            .replace("ANCHOR-M30", "M30")
            .replace("--length 400", "--length 150"),
    );
    // A missing role, a swapped role order and an anchor of automatic length each refuse the
    // whole script: no plate, no group and no record remain.
    for (what, scope, anchors, code) in [
        (
            "missing anchors",
            format!("{COLUMN},{PLATE},019a7bf0-0000-7000-8000-000000967199"),
            ANCHOR_LINE,
            "NOT_FOUND",
        ),
        (
            "swapped roles",
            format!("{PLATE},{COLUMN},{ANCHORS}"),
            ANCHOR_LINE,
            "INVALID_ARGUMENT",
        ),
        (
            "auto length",
            scope.clone(),
            auto.as_str(),
            "INVALID_ARGUMENT",
        ),
    ] {
        assert_eq!(
            f.rejected(&apply(&f, &base, &scope, anchors)),
            code,
            "{what}"
        );
        assert_eq!(read(&f), bare, "{what}");
    }
    // The ordinary M30 bolt of the same set through the same plate places like any group;
    // the binding is what refuses it, and the draft is discarded with its plate and group.
    let (code, body) = f.run(&apply(&f, &base, &scope, &bolt));
    assert_eq!(code, 2, "{body:?}");
    assert_eq!(text(&body, "code"), "INVALID_ARGUMENT");
    assert!(
        format!("{body:?}").contains("anchor rods"),
        "the refusal names the anchors: {body:?}"
    );
    assert_eq!(read(&f), bare);

    let place = apply(&f, &base, &scope, ANCHOR_LINE);
    let result = f.ok(&place);
    assert_eq!(text(&result, "outcome"), "batch_committed");
    assert_eq!(result.get("commands").unwrap(), &Json::uint(3));
    assert_eq!(f.rejected(&place), "BASE_REVISION_MISMATCH");
    let placed = read(&f);
    check(&placed, DRILL, 200.0);
    anchor_extent(&f, 200.0);
    let head = f.head();
    let model_check = f.ok(&owned("check-model", &[]));
    assert_eq!(text(&model_check, "status"), "green", "{model_check:?}");
    // The binding replays alone under its own operation id.
    let retry = owned(
        "record-create",
        &[
            "--name",
            "BP",
            "--kind",
            "base_plate_v1",
            "--scope",
            &scope,
            "--new-id",
            OWNER,
            "--op-id",
            BIND,
        ],
    );
    assert_eq!(text(&f.ok(&retry), "outcome"), "record_created_replayed");
    assert_eq!(f.head(), head);

    // A gauge past the plate outline is refused and leaves its operation id reusable.
    assert_eq!(f.rejected(&gauge(OWNER, "520", EDIT)), "INVALID_ARGUMENT");
    assert_eq!(read(&f), placed);
    // Everything but the anchor pattern is driven: the group by its own id, the plate, the
    // column and the record refuse an independent write.
    assert_eq!(
        f.rejected(&gauge(ANCHORS, "160", EDIT)),
        "DEPENDENCY_CONFLICT"
    );
    for id in [PLATE, ANCHORS, OWNER] {
        assert_eq!(
            f.rejected(&owned("delete-element", &["--id", id])),
            "DEPENDENCY_CONFLICT",
            "{id}"
        );
    }
    for refused in [
        owned("update-element", &["--id", PLATE, "--thickness", "25"]),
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
    ] {
        assert_eq!(f.rejected(&refused), "DEPENDENCY_CONFLICT");
    }
    assert_eq!(read(&f), placed);

    f.ok(&gauge(OWNER, "160", EDIT));
    let edited = read(&f);
    check(&edited, EDIT, 160.0);
    // The component keeps its identity: the owner, the plate and the anchor group are the
    // same elements, and the column is not touched.
    assert_eq!(edited.bindings, placed.bindings);
    assert_eq!(text(&edited.plates[0], "element_id"), PLATE);
    assert_eq!(text(&edited.groups[0], "id"), ANCHORS);
    assert_eq!(edited.members, placed.members);
    assert_ne!(
        text(&edited.plates[0], "mesh_digest"),
        text(&placed.plates[0], "mesh_digest")
    );
    assert_eq!(anchor_extent(&f, 160.0).0[1], -108.0);
    let head = f.head();
    assert_eq!(
        text(&f.ok(&gauge(OWNER, "160", EDIT)), "outcome"),
        "bolt_group_replayed"
    );
    assert_eq!(f.head(), head);
    // The accepted id belongs to the owner request: aimed at the group it is another request.
    assert_eq!(f.rejected(&gauge(ANCHORS, "160", EDIT)), "OP_ID_REUSE");
    assert_eq!(read(&f), edited);

    f.undo();
    assert_eq!(read(&f), placed);
    f.redo();
    assert_eq!(read(&f), edited);
    f.ok(&gauge(OWNER, "200", RESTORE));
    let restored = read(&f);
    check(&restored, RESTORE, 200.0);
    assert_eq!(
        text(&restored.plates[0], "mesh_digest"),
        text(&placed.plates[0], "mesh_digest")
    );
    // Resolve the saved owner from either output, not from the creation request.
    let plate_owner = by_id(&restored.bindings, "plate", PLATE);
    let anchor_owner = by_id(&restored.bindings, "anchors", ANCHORS);
    assert_eq!(plate_owner, anchor_owner);
    let owner = text(anchor_owner, "id");
    assert_eq!(owner, OWNER);

    // Refusing a direct edit must leave the revision and operation id available.
    assert_eq!(
        f.rejected(&gauge(ANCHORS, "180", REOPEN)),
        "DEPENDENCY_CONFLICT"
    );
    assert_eq!(read(&f), restored);
    f.ok(&gauge(&owner, "180", REOPEN));
    let reopened = read(&f);
    check(&reopened, REOPEN, 180.0);
    assert_eq!(reopened.bindings, placed.bindings);
    assert_eq!(reopened.members, placed.members);
    f.undo();
    assert_eq!(read(&f), restored);
    f.redo();
    assert_eq!(read(&f), reopened);
}

/// A second plate and anchor group cannot bind the same column: the refusal is atomic and
/// the first owner stays editable.
#[test]
fn a_second_base_plate_on_a_bound_column_is_refused_atomically() {
    const PLATE2: &str = "019a7bf0-0000-7000-8000-000000967201";
    const ANCHORS2: &str = "019a7bf0-0000-7000-8000-000000967202";
    const OWNER2: &str = "019a7bf0-0000-7000-8000-000000967203";
    const PLATE2_OP: &str = "019a7bf0-0000-7000-8000-000000967211";
    const DRILL2: &str = "019a7bf0-0000-7000-8000-000000967212";
    const BIND2: &str = "019a7bf0-0000-7000-8000-000000967213";
    const EDIT: &str = "019a7bf0-0000-7000-8000-000000967214";
    let f = frame();
    let base = text(&f.ok(&owned("open-revision", &[])), "manifest_digest");
    let scope = format!("{COLUMN},{PLATE},{ANCHORS}");
    f.ok(&apply(&f, &base, &scope, ANCHOR_LINE));
    let first = read(&f);
    // The second set stands 2000 mm aside, on its own: only the column is shared.
    let aside = |line: &str| {
        line.replace("-280", "1720")
            .replace(" 280,0,0", " 2280,0,0")
            .replace("{PLATE}", PLATE2)
            .replace("{ANCHORS}", ANCHORS2)
            .replace("BP1", "BP2")
            .replace("AN1", "AN2")
    };
    f.ok(&script(
        &f,
        "second-plate.json",
        &text(&f.ok(&owned("open-revision", &[])), "manifest_digest"),
        [aside(PLATE_LINE), aside(ANCHOR_LINE)],
        [PLATE2_OP, DRILL2],
    ));
    let both = read(&f);
    assert_eq!(both.plates.len(), 2);
    assert_eq!(both.groups.len(), 2);
    assert_eq!(both.bindings, first.bindings);
    let bind_second = owned(
        "record-create",
        &[
            "--name",
            "BP2",
            "--kind",
            "base_plate_v1",
            "--scope",
            &format!("{COLUMN},{PLATE2},{ANCHORS2}"),
            "--new-id",
            OWNER2,
            "--op-id",
            BIND2,
        ],
    );
    let head = f.head();
    assert_eq!(f.rejected(&bind_second), "DEPENDENCY_CONFLICT");
    assert_eq!(f.head(), head);
    assert_eq!(read(&f), both);
    // The first owner still drives its anchors.
    f.ok(&gauge(OWNER, "160", EDIT));
    let edited = read(&f);
    assert_eq!(strings(&edited.groups[0], "row_spacings_mm"), ["160"]);
    assert_eq!(edited.groups[1], both.groups[1]);
    assert_eq!(edited.plates[1], both.plates[1]);
    assert_eq!(edited.bindings, both.bindings);
}

/// Issue 983, the reverse creation order. The base plate is bound to its column first; the end
/// plate joint is then created atomically on the same column. The group of that joint drills
/// the column flange: those holes are the group's own output, never an edit of the base plate.
#[test]
fn the_end_plate_is_created_after_the_base_plate_of_its_column() {
    const CLEAT: &str = "019a7bf0-0000-7000-8000-000000967401";
    const OTHER: &str = "019a7bf0-0000-7000-8000-000000967402";
    let f = joint_frame();
    let different = f.ok(&owned(
        "define-profile",
        &[
            "--family", "i_shape", "--h", "300", "--b", "320", "--tw", "14", "--tf", "15", "--r",
            "0",
        ],
    ));
    let different_section = text(at(&different, &["definition"]), "digest");
    let base = text(&f.ok(&owned("open-revision", &[])), "manifest_digest");
    f.ok(&apply(
        &f,
        &base,
        &format!("{COLUMN},{PLATE},{ANCHORS}"),
        ANCHOR_LINE,
    ));
    let bound = read(&f);
    assert_eq!(bound.members.len(), 2);
    assert_eq!(bound.bindings.len(), 1);

    // Before the fix this script was refused at its bolt group: the base plate's guard took
    // the joint's own drilling of the column for an edit of the base plate, and no part of
    // the joint was written.
    let base = text(&f.ok(&owned("open-revision", &[])), "manifest_digest");
    let created = f.ok(&place_joint(&f, &base));
    assert_eq!(text(&created, "outcome"), "batch_committed");
    assert_eq!(created.get("commands").unwrap(), &Json::uint(4));
    let both = read(&f);
    assert_eq!(both.bindings.len(), 2);
    let joint = by_id(&both.bindings, "id", JOINT_OWNER);
    assert_eq!(text(joint, "kind"), "end_plate_v1");
    assert_eq!(text(joint, "column"), COLUMN);
    // The base plate is exactly as it was bound.
    assert_eq!(
        by_id(&both.bindings, "id", OWNER),
        by_id(&bound.bindings, "id", OWNER)
    );
    assert_eq!(
        by_id(&both.plates, "element_id", PLATE),
        by_id(&bound.plates, "element_id", PLATE)
    );
    assert_eq!(
        by_id(&both.groups, "id", ANCHORS),
        by_id(&bound.groups, "id", ANCHORS)
    );
    assert_eq!(holes_of(column_unchanged(&both, &bound), JOINT_ROWS), 8);
    assert_eq!(text(by_id(&both.groups, "id", JOINT_ROWS), "count"), "8");
    let check = f.ok(&owned("check-model", &[]));
    assert!(
        matches!(text(&check, "status").as_str(), "green" | "unknown"),
        "{check:?}"
    );

    // Every unrelated write is still refused, each without a revision.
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
        owned("update-element", &["--id", PLATE, "--thickness", "25"]),
        owned(
            "update-element",
            &["--id", JOINT_PLATE, "--thickness", "25"],
        ),
        owned("delete-element", &["--id", COLUMN]),
        owned("delete-element", &["--id", PLATE]),
        owned("delete-element", &["--id", JOINT_PLATE]),
        owned(
            "update-bolt-group",
            &["--target", ANCHORS, "--row-spacings", "160"],
        ),
        owned(
            "update-bolt-group",
            &["--target", JOINT_ROWS, "--row-spacings", "170"],
        ),
    ] {
        assert_eq!(f.rejected(&refused), "DEPENDENCY_CONFLICT");
    }
    assert_eq!(read(&f), both);

    // The admission opens nothing once the end plate is bound: its owner alone drills the
    // column, so the mirror of the joint on the far flange meets the end plate's guard.
    f.ok(&owned(
        "create-plate",
        &[
            "--name",
            "PLT8",
            "--material",
            "FixtureSteel",
            "--new-id",
            CLEAT,
            "--width",
            "210",
            "--length",
            "502.5",
            "--thickness",
            "20",
            "--plane",
            "105,-170,295,-1,0,0,0,0,1",
        ],
    ));
    let with_cleat = read(&f);
    let head = f.head();
    let (code, body) = f.run(&owned(
        "create-bolt-group",
        &[
            "--name",
            "BG2",
            "--new-id",
            OTHER,
            "--parts",
            &format!("{COLUMN},{CLEAT}"),
            "--designation",
            "M20",
            "--point1",
            "0,-170,295",
            "--point2",
            "0,-170,797.5",
            "--plane-normal",
            "0,-1,0",
            "--offset-start",
            "55",
            "--count",
            "4",
            "--offset-end",
            "55",
            "--row-spacings",
            "115",
            "--cut-depth",
            "80",
        ],
    ));
    assert_eq!(code, 2, "{body:?}");
    assert_eq!(text(&body, "code"), "DEPENDENCY_CONFLICT");
    assert!(
        format!("{body:?}").contains("end plate is driven"),
        "{body:?}"
    );
    assert_eq!(f.head(), head);
    assert_eq!(read(&f), with_cleat);

    // The end plate owner edits its layout as on any other column, and the base plate's
    // plate and anchors do not move with it.
    f.ok(&owned(
        "update-bolt-group",
        &[
            "--target",
            JOINT_OWNER,
            "--count",
            "6",
            "--offset-end",
            "55",
            "--row-spacings",
            "170",
            "--op-id",
            JOINT_EDIT,
        ],
    ));
    let expanded = read(&f);
    assert_eq!(expanded.bindings, both.bindings);
    assert_eq!(
        by_id(&expanded.plates, "element_id", PLATE),
        by_id(&both.plates, "element_id", PLATE)
    );
    assert_eq!(
        by_id(&expanded.groups, "id", ANCHORS),
        by_id(&both.groups, "id", ANCHORS)
    );
    assert_eq!(
        by_id(&expanded.plates, "element_id", CLEAT),
        by_id(&with_cleat.plates, "element_id", CLEAT)
    );
    assert_eq!(
        holes_of(column_unchanged(&expanded, &bound), JOINT_ROWS),
        12
    );
    let rows = by_id(&expanded.groups, "id", JOINT_ROWS);
    assert_eq!(text(rows, "count"), "12");
    assert_eq!(strings(rows, "row_spacings_mm"), ["170"]);
    f.undo();
    assert_eq!(read(&f), with_cleat);
    f.redo();
    assert_eq!(read(&f), expanded);

    // The reciprocal edit: the base plate owner re-spaces its anchors and touches neither
    // the joint's group nor its drilling of the column.
    f.ok(&gauge(OWNER, "160", BASE_EDIT));
    let anchored = read(&f);
    assert_eq!(anchored.bindings, both.bindings);
    assert_eq!(
        strings(by_id(&anchored.groups, "id", ANCHORS), "row_spacings_mm"),
        ["160"]
    );
    assert_eq!(by_id(&anchored.groups, "id", JOINT_ROWS), rows);
    assert_eq!(
        by_id(&anchored.members, "element_id", COLUMN),
        by_id(&expanded.members, "element_id", COLUMN)
    );

    // The joint stays one undo unit: with it undone, the column carries its base plate alone.
    f.undo();
    assert_eq!(read(&f), expanded);
    f.undo();
    assert_eq!(read(&f), with_cleat);
    f.undo();
    assert_eq!(read(&f), both);
    f.undo();
    assert_eq!(read(&f), bound);
    f.redo();
    assert_eq!(read(&f), both);
}

/// What the fix admits is one bolt group's own layout transaction, nothing wider. While only
/// the base plate is bound, an ordinary group drills the column flange and is edited by its
/// own id; the plate and the anchors stay guarded, and so does every other write to the column.
#[test]
fn an_ordinary_group_drills_the_column_of_a_bound_base_plate() {
    const EDIT: &str = "019a7bf0-0000-7000-8000-000000967318";
    let f = joint_frame();
    let different = f.ok(&owned(
        "define-profile",
        &[
            "--family", "i_shape", "--h", "300", "--b", "320", "--tw", "14", "--tf", "15", "--r",
            "0",
        ],
    ));
    let different_section = text(at(&different, &["definition"]), "digest");
    let base = text(&f.ok(&owned("open-revision", &[])), "manifest_digest");
    f.ok(&apply(
        &f,
        &base,
        &format!("{COLUMN},{PLATE},{ANCHORS}"),
        ANCHOR_LINE,
    ));
    let bound = read(&f);

    let base = text(&f.ok(&owned("open-revision", &[])), "manifest_digest");
    assert_eq!(
        text(&f.ok(&drill_joint(&f, &base)), "outcome"),
        "batch_committed"
    );
    let placed = read(&f);
    assert_eq!(holes_of(column_unchanged(&placed, &bound), JOINT_ROWS), 8);
    assert_eq!(
        by_id(&placed.groups, "id", ANCHORS),
        by_id(&bound.groups, "id", ANCHORS)
    );
    assert_eq!(
        by_id(&placed.plates, "element_id", PLATE),
        by_id(&bound.plates, "element_id", PLATE)
    );
    f.ok(&owned(
        "update-bolt-group",
        &[
            "--target",
            JOINT_ROWS,
            "--row-spacings",
            "100",
            "--op-id",
            EDIT,
        ],
    ));
    let edited = read(&f);
    assert_eq!(holes_of(column_unchanged(&edited, &bound), JOINT_ROWS), 8);
    assert_eq!(
        strings(by_id(&edited.groups, "id", JOINT_ROWS), "row_spacings_mm"),
        ["100"]
    );
    assert_eq!(
        by_id(&edited.groups, "id", ANCHORS),
        by_id(&bound.groups, "id", ANCHORS)
    );
    assert_eq!(
        by_id(&edited.plates, "element_id", PLATE),
        by_id(&bound.plates, "element_id", PLATE)
    );

    // The group's holes open neither the base plate nor the rest of the column: the column
    // neither moves nor changes its section, not even with the group that would follow it in
    // the same transaction. Removing the group again is no layout transaction either: that
    // stays refused, as it was before, and undo takes the group back.
    for refused in [
        owned(
            "update-bolt-group",
            &["--target", ANCHORS, "--row-spacings", "160"],
        ),
        owned("update-element", &["--id", PLATE, "--thickness", "25"]),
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
        owned(
            "update-element",
            &["--id", COLUMN, "--profile-digest", &different_section],
        ),
        owned("delete-element", &["--id", JOINT_ROWS]),
    ] {
        assert_eq!(f.rejected(&refused), "DEPENDENCY_CONFLICT");
    }
    assert_eq!(read(&f), edited);
    f.undo();
    assert_eq!(read(&f), placed);
    f.undo();
    assert_eq!(read(&f), bound);
}

#[test]
fn a_plate_cannot_be_an_output_of_both_end_and_base_plate_owners() {
    for base_first in [false, true] {
        let f = joint_frame();
        let base = text(&f.ok(&owned("open-revision", &[])), "manifest_digest");
        // Both independently valid, non-overlapping drilling patterns exist before either
        // owner binds. The shared column is permitted; sharing the output plate is not.
        let anchors = format!(
            "create-bolt-group --name AN1 --new-id {ANCHORS} --parts {JOINT_PLATE} --designation ANCHOR-M30 --point1 0,170,295 --point2 0,170,797.5 --plane-normal 0,1,0 --offset-start 120 --count 2 --offset-end 120 --row-spacings 115 --length-mode fixed --length 400"
        );
        let result = f.ok(&script(
            &f,
            "shared-plate.json",
            &base,
            [
                joint_line(JOINT_PLATE_LINE),
                joint_line(JOINT_WELD_LINE),
                joint_line(JOINT_ROWS_LINE),
                anchors,
            ],
            [JOINT_PLATE_OP, JOINT_WELD_OP, JOINT_DRILL, DRILL],
        ));
        assert_eq!(text(&result, "outcome"), "batch_committed");
        let end = owned(
            "record-create",
            &[
                "--name",
                "EP",
                "--kind",
                "end_plate_v1",
                "--scope",
                &format!("{COLUMN},{JOINT_BEAM},{JOINT_PLATE},{JOINT_WELD},{JOINT_ROWS}"),
                "--new-id",
                JOINT_OWNER,
                "--op-id",
                JOINT_BIND,
            ],
        );
        let anchor = owned(
            "record-create",
            &[
                "--name",
                "BP",
                "--kind",
                "base_plate_v1",
                "--scope",
                &format!("{COLUMN},{JOINT_PLATE},{ANCHORS}"),
                "--new-id",
                OWNER,
                "--op-id",
                BIND,
            ],
        );
        let (first, second) = if base_first {
            (&anchor, &end)
        } else {
            (&end, &anchor)
        };
        assert_eq!(text(&f.ok(first), "outcome"), "record_created");
        let before = read(&f);
        assert_eq!(before.bindings.len(), 1);
        assert_eq!(f.rejected(second), "DEPENDENCY_CONFLICT");
        assert_eq!(read(&f), before);
    }
}

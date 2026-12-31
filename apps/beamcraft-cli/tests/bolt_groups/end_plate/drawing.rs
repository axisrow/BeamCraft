// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! The reference's three drilling states through the owner and the drawing layer: the plate
//! in a front view and on a sheet, each published from its own source revision.

use super::{
    BEAM, Fixture, OWNER, PLATE, binding, expand, fs, list, owned, owner_frame, place_owner,
    strings, text,
};
use crate::support::StoreFixture;

const DRAWING: &str = "01900000-0000-7000-8000-000000969001";
const VIEW: &str = "01900000-0000-7000-8000-000000969002";
const DIM: &str = "01900000-0000-7000-8000-000000969003";
const ACTOR: &str = "01900000-0000-7000-8000-000000969004";
const TOP: &str = "01900000-0000-7000-8000-000000969005";
const RIGHT: &str = "01900000-0000-7000-8000-000000969006";

/// Operation ids of the owner edits: the baseline, the two edits of the reference, the return.
const EDITS: [&str; 4] = [
    "01900000-0000-7000-8000-000000969101",
    "01900000-0000-7000-8000-000000969102",
    "01900000-0000-7000-8000-000000969103",
    "01900000-0000-7000-8000-000000969104",
];

/// The options of a sheet document: A3 portrait, the front view clear of the frame and of
/// the title block.
const SHEET: [&str; 8] = [
    "--origin",
    "60,150",
    "--sheet-size",
    "a3",
    "--sheet-project",
    "Issue 969",
    "--sheet-author",
    "Worker 969",
];

/// A published version: the document head it left, and its two exports.
struct Pin {
    head: String,
    version: String,
    source: String,
    files: [Vec<u8>; 2],
}

/// An identity of one document cycle. `cycle` tells the versions apart, `part` the operation,
/// the revision and the version of one step.
fn id(cycle: u32, part: u32) -> String {
    format!("01900000-0000-7000-8000-000000969{cycle:02}{part}")
}

/// The owner frame with its component bound, as the owner test binds it.
fn component() -> Fixture {
    let f = owner_frame();
    let base = text(&f.ok(&owned("open-revision", &[])), "manifest_digest");
    f.ok(&place_owner(&f, &base, &binding()));
    f
}

/// The plate as `inspect-elements` reports it at the head.
fn plate(f: &Fixture) -> beamcraft_json::Json {
    let parts = f.ok(&owned("inspect-elements", &[]));
    let plates = list(&parts, "plates");
    assert_eq!(plates.len(), 1);
    assert_eq!(text(&plates[0], "element_id"), PLATE);
    plates[0].clone()
}

/// One request through the owner: the row count and the single transverse gauge.
fn layout(count: &str, gauge: &str, op: &str) -> Vec<String> {
    owned(
        "update-bolt-group",
        &[
            "--target",
            OWNER,
            "--count",
            count,
            "--offset-end",
            "55",
            "--row-spacings",
            gauge,
            "--op-id",
            op,
        ],
    )
}

/// The accepted request: one committed edit of the joint.
fn drill(f: &Fixture, count: &str, gauge: &str, op: &str) {
    let edited = f.ok(&layout(count, gauge, op));
    assert_eq!(text(&edited, "outcome"), "bolt_group_committed");
}

fn run(f: &Fixture, command: &str, args: &[&str]) -> beamcraft_json::Json {
    let dir = f.shared.root.join("drawing");
    let mut options = vec!["--document-dir", dir.to_str().unwrap()];
    options.extend_from_slice(args);
    let (code, body) = StoreFixture::run_in(f.workspace.as_deref().unwrap(), command, &options);
    assert_eq!(code, 0, "{command}: {body:?}");
    body
}

/// Exports one published version in both formats. `tag` keeps the exports of one version
/// apart, so a repeated tag must give the same bytes.
fn export(f: &Fixture, version: &str, source: &str, tag: &str) -> [Vec<u8>; 2] {
    ["svg", "pdf"].map(|format| {
        let path = f.shared.root.join(format!("{version}-{tag}.{format}"));
        let result = run(
            f,
            "export-drawing",
            &[
                "--version-id",
                version,
                "--format",
                format,
                "--out",
                path.to_str().unwrap(),
            ],
        );
        assert_eq!(text(&result, "source_revision_id"), source);
        assert_eq!(text(&result, "drawing_id"), DRAWING);
        fs::read(path).unwrap()
    })
}

/// Captures the document from the workspace head: a new document, or a refresh of the one
/// whose last published version is `previous`. A refresh proves first that the document is
/// stale at exactly that version's source. `layout` names the origin and the sheet.
fn capture(f: &Fixture, previous: Option<&Pin>, cycle: u32, layout: &[&str]) -> String {
    let source = f.head();
    let op = id(cycle, 1);
    let rev = id(cycle, 2);
    let a = format!("fid2:{BEAM}:profile:v.z0.o0");
    let b = format!("fid2:{BEAM}:profile:v.z0.o1");
    let mut args = vec![
        "--op-id",
        &op,
        "--revision-id",
        &rev,
        "--actor-id",
        ACTOR,
        "--drawing-id",
        DRAWING,
        "--view-id",
        VIEW,
        "--dimension-id",
        DIM,
        "--id",
        BEAM,
        "--subject",
        PLATE,
        "--plane",
        "front",
        "--scale",
        "10",
        "--anchor-a",
        &a,
        "--anchor-b",
        &b,
    ];
    let command = if let Some(old) = previous {
        let status = run(
            f,
            "inspect-drawing",
            &["--model-store", f.workspace.as_deref().unwrap()],
        );
        assert_eq!(text(&status, "freshness"), "stale");
        assert_eq!(text(&status, "source_revision_id"), old.source);
        assert_eq!(text(&status, "revision_id"), old.head);
        args.extend(["--expected-head", &old.head]);
        "refresh-drawing"
    } else {
        "create-drawing"
    };
    args.extend_from_slice(layout);
    let captured = run(f, command, &args);
    assert_eq!(text(&captured, "source_revision_id"), source);
    assert_eq!(strings(&captured, "subjects"), [PLATE]);
    assert_eq!(text(&captured, "drawing_id"), DRAWING);
    text(&captured, "revision_id")
}

/// Publishes the document `head` as the version of its cycle and exports it.
fn release(f: &Fixture, head: &str, cycle: u32) -> Pin {
    let op = id(cycle, 3);
    let rev = id(cycle, 4);
    let version = id(cycle, 5);
    let published = run(
        f,
        "publish-drawing",
        &[
            "--expected-head",
            head,
            "--op-id",
            &op,
            "--revision-id",
            &rev,
            "--actor-id",
            ACTOR,
            "--version-id",
            &version,
        ],
    );
    let source = text(&published, "source_revision_id");
    assert_eq!(source, f.head());
    assert_eq!(text(&published, "revision_id"), rev);
    assert_eq!(text(&published, "version_id"), version);
    let status = run(
        f,
        "inspect-drawing",
        &["--model-store", f.workspace.as_deref().unwrap()],
    );
    assert_eq!(text(&status, "freshness"), "current");
    assert_eq!(text(&status, "revision_id"), rev);
    let files = export(f, &version, &source, "first");
    Pin {
        head: rev,
        version,
        source,
        files,
    }
}

/// Authors the two placed views of the sheet again and returns the new document head. A
/// refresh keeps the sheet when its options are repeated, but drops the placements, as the
/// help of the drawing commands says; until a refresh keeps them, they follow every refresh.
fn replace_views(f: &Fixture, head: &str, cycle: u32) -> String {
    let op = id(cycle, 6);
    let rev = id(cycle, 7);
    let top = format!("{TOP}:top:10:40,60:TOP");
    let right = format!("{RIGHT}:right:10:40,220:RIGHT");
    let status = run(
        f,
        "inspect-drawing",
        &["--model-store", f.workspace.as_deref().unwrap()],
    );
    assert!(list(&status, "placed_views").is_empty());
    let placed = run(
        f,
        "edit-views",
        &[
            "--expected-head",
            head,
            "--op-id",
            &op,
            "--revision-id",
            &rev,
            "--actor-id",
            ACTOR,
            "--placed-view",
            &top,
            "--placed-view",
            &right,
        ],
    );
    text(&placed, "revision_id")
}

/// Where a plate-local point lands in the primary front view at 1:10, in paper millimetres.
struct Paper {
    origin: [f64; 2],
    /// The height of the sheet in millimetres when the document has one: paper y then counts
    /// up from the bottom edge.
    height: Option<f64>,
}

impl Paper {
    fn at(&self, u: f64, v: f64) -> [f64; 2] {
        let [ox, oy] = self.origin;
        let y = oy + (295. + v) / 10.;
        [
            ox + (u - 105.) / 10.,
            self.height.map_or(-y, |height| height - y),
        ]
    }
}

/// One hole of the plate as the model reports it: its local centre and its closed contour.
struct Hole {
    centre: [f64; 2],
    polygon: Vec<[f64; 2]>,
}

fn holes(plate: &beamcraft_json::Json) -> Vec<Hole> {
    list(plate, "holes_mm")
        .iter()
        .map(|polygon| {
            let points: Vec<[f64; 2]> = polygon
                .array()
                .unwrap()
                .iter()
                .map(|point| {
                    let p = point.array().unwrap();
                    [p[0].float().unwrap(), p[1].float().unwrap()]
                })
                .collect();
            assert!(points.len() >= 3);
            let n = points.len() as f64;
            let centre = points
                .iter()
                .fold([0.; 2], |sum, p| [sum[0] + p[0] / n, sum[1] + p[1] / n]);
            Hole {
                centre,
                polygon: points,
            }
        })
        .collect()
}

/// Every chord of one rim as the SVG writes it, in both directions of the path.
fn chords(hole: &Hole, paper: &Paper) -> Vec<[String; 2]> {
    hole.polygon
        .iter()
        .enumerate()
        .map(|(i, a)| {
            let b = &hole.polygon[(i + 1) % hole.polygon.len()];
            let [ax, ay] = paper.at(a[0], a[1]);
            let [bx, by] = paper.at(b[0], b[1]);
            [
                format!("{ax:.4} {ay:.4} L {bx:.4} {by:.4}"),
                format!("{bx:.4} {by:.4} L {ax:.4} {ay:.4}"),
            ]
        })
        .collect()
}

fn near(a: [f64; 2], b: [f64; 2]) -> bool {
    (a[0] - b[0]).abs() < 1e-6 && (a[1] - b[1]).abs() < 1e-6
}

/// The body path of the primary view, as the SVG writes it. The placed views of a sheet carry
/// their `data-view` attribute first, so only the primary view matches.
fn body(pin: &Pin) -> String {
    let svg = std::str::from_utf8(&pin.files[0]).unwrap();
    assert!(svg.contains("<path class=\"label\" d=\"M"));
    svg.split_once("<path class=\"body\" d=\"")
        .unwrap()
        .1
        .split_once('"')
        .unwrap()
        .0
        .to_owned()
}

/// The sheet furniture of an export: the frame, the title block and every view title, each
/// up to the end of its tag.
fn furniture(pin: &Pin) -> Vec<String> {
    let classes = [
        "class=\"frame\"",
        "class=\"titleblock\"",
        "class=\"viewtitle\"",
    ];
    std::str::from_utf8(&pin.files[0])
        .unwrap()
        .split("<path ")
        .filter(|part| classes.iter().any(|class| part.starts_with(*class)))
        .map(|part| part.split_once('>').unwrap().0.to_owned())
        .collect()
}

/// Checks one published version against the model it was captured from. Every hole is a
/// circle of radius 11 mm about its analytic position and every chord of its rim is drawn.
/// No chord of a hole that a compared version has at another centre is drawn: the earlier
/// drilling did not stay. Neither the metadata nor a changed hash proves that.
fn check_rims(
    current: &Pin,
    plate: &beamcraft_json::Json,
    rows: usize,
    gauge: f64,
    paper: &Paper,
    others: &[&beamcraft_json::Json],
) {
    let present = body(current);
    let own = holes(plate);
    assert_eq!(own.len(), 2 * rows);
    for (i, hole) in own.iter().enumerate() {
        let cx = if i < rows { -gauge / 2. } else { gauge / 2. };
        let cz = 350. + (i % rows) as f64 * 392.5 / (rows - 1) as f64;
        for p in &hole.polygon {
            // Plate-local (u, v) is world (x, z) = (u - 105, 295 + v).
            assert!(((p[0] - 105. - cx).hypot(295. + p[1] - cz) - 11.).abs() < 1e-8);
        }
        for [forward, reverse] in chords(hole, paper) {
            assert!(
                present.contains(&forward) || present.contains(&reverse),
                "missing {forward}"
            );
        }
    }
    for other in others {
        for hole in holes(other) {
            // Four of the eight holes of gauge 170 share their centres with four of the twelve.
            if own.iter().any(|kept| near(kept.centre, hole.centre)) {
                continue;
            }
            for [forward, reverse] in chords(&hole, paper) {
                assert!(
                    !present.contains(&forward) && !present.contains(&reverse),
                    "unexpected {forward}"
                );
            }
        }
    }
}

#[test]
fn the_reference_edits_refresh_the_plate_and_keep_every_published_version() {
    let f = &component();
    let roles = || list(&f.ok(&owned("record-list", &[])), "records").to_vec();
    let saved = roles();
    assert_eq!(saved.len(), 1);
    assert_eq!(text(&saved[0], "id"), OWNER);
    assert_eq!(text(&saved[0], "plate"), PLATE);
    let paper = Paper {
        origin: [0., 0.],
        height: None,
    };

    // The reference shows the connection at rest at gauge 110 with four rows. The shared
    // fixture is laid out at 115, so the baseline is reached through the owner as well.
    drill(f, "4", "110", EDITS[0]);
    let first = plate(f);
    let a = release(f, &capture(f, None, 1, &[]), 1);
    assert_eq!(a.source, f.head());
    // Outside the plate. A refused operation leaves even its id reusable.
    assert_eq!(f.rejected(&expand(OWNER, "400")), "INVALID_ARGUMENT");
    assert_eq!(f.head(), a.source);

    // Gauge 170 with four rows: the first edit of the reference.
    drill(f, "4", "170", EDITS[1]);
    assert_eq!(roles(), saved);
    let wider = plate(f);
    let b = release(f, &capture(f, Some(&a), 2, &[]), 2);
    assert_ne!(a.source, b.source);

    // Six rows: the second edit.
    drill(f, "6", "170", EDITS[2]);
    assert_eq!(roles(), saved);
    let expanded = plate(f);
    let c = release(f, &capture(f, Some(&b), 3, &[]), 3);
    assert_ne!(b.source, c.source);

    // Back to the baseline: an engineering criterion, not something the reference shows.
    drill(f, "4", "110", EDITS[3]);
    assert_eq!(roles(), saved);
    let restored = plate(f);
    let d = release(f, &capture(f, Some(&c), 4, &[]), 4);
    assert_eq!(roles(), saved);
    assert_ne!(c.source, d.source);

    check_rims(&a, &first, 4, 110., &paper, &[&wider, &expanded]);
    check_rims(&b, &wider, 4, 170., &paper, &[&first, &expanded]);
    check_rims(&c, &expanded, 6, 170., &paper, &[&first, &wider]);
    check_rims(&d, &restored, 4, 110., &paper, &[&wider, &expanded]);
    assert_eq!(
        body(&d),
        body(&a),
        "the restored drilling is the first drawing"
    );
    for pin in [&a, &b, &c, &d] {
        // The loose export names the dimension's value; it is the member's, so it never moves.
        let svg = std::str::from_utf8(&pin.files[0]).unwrap();
        assert!(svg.contains("label_mm=100</metadata>"), "{}", pin.version);
        assert_eq!(pin.files, export(f, &pin.version, &pin.source, "again"));
    }
    for (x, y) in [(&a, &b), (&b, &c), (&c, &d), (&a, &d)] {
        for (x, y) in x.files.iter().zip(&y.files) {
            assert_ne!(x, y);
        }
    }
}

/// The sheet of the reference's kind. A refresh does not keep the two placed views today, so
/// the test authors them again after each one; that the views keep their layout through a
/// refresh is the next gate, not this one.
#[test]
fn a_sheet_keeps_its_furniture_and_placed_views_through_every_refresh() {
    let f = &component();
    let paper = Paper {
        origin: [60., 150.],
        height: Some(420.),
    };
    let sheet = |previous: Option<&Pin>, cycle: u32| {
        let captured = capture(f, previous, cycle, &SHEET);
        release(f, &replace_views(f, &captured, cycle), cycle)
    };

    drill(f, "4", "110", EDITS[0]);
    let first = plate(f);
    let a = sheet(None, 1);
    drill(f, "4", "170", EDITS[1]);
    let wider = plate(f);
    let b = sheet(Some(&a), 2);
    drill(f, "6", "170", EDITS[2]);
    let expanded = plate(f);
    let c = sheet(Some(&b), 3);

    check_rims(&a, &first, 4, 110., &paper, &[&wider, &expanded]);
    check_rims(&b, &wider, 4, 170., &paper, &[&first, &expanded]);
    check_rims(&c, &expanded, 6, 170., &paper, &[&first, &wider]);
    // The frame, the title block's lines and text, and the titles of the three views.
    let kept = furniture(&a);
    assert_eq!(kept.len(), 6);
    assert_eq!(kept, furniture(&b));
    assert_eq!(kept, furniture(&c));
    for pin in [&a, &b, &c] {
        let svg = std::str::from_utf8(&pin.files[0]).unwrap();
        for view in [TOP, RIGHT] {
            assert!(
                svg.contains(&format!("<path class=\"body\" data-view=\"{view}\"")),
                "{view}"
            );
        }
        assert_eq!(pin.files, export(f, &pin.version, &pin.source, "again"));
    }
    for (x, y) in [(&a, &b), (&b, &c), (&a, &c)] {
        for (x, y) in x.files.iter().zip(&y.files) {
            assert_ne!(x, y);
        }
    }
}

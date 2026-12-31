// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! The reference's three drilling states through the owner and the drawing layer: the plate
//! in a front view and on a sheet, each published from its own source revision.

use super::{
    BEAM, Fixture, OWNER, PLATE, binding, fs, list, owned, owner_frame, place_owner, strings, text,
};
use crate::support::StoreFixture;

const DRAWING: &str = "01900000-0000-7000-8000-000000969001";
const VIEW: &str = "01900000-0000-7000-8000-000000969002";
const DIM: &str = "01900000-0000-7000-8000-000000969003";
const ACTOR: &str = "01900000-0000-7000-8000-000000969004";
const TOP: &str = "01900000-0000-7000-8000-000000969005";
const RIGHT: &str = "01900000-0000-7000-8000-000000969006";

/// Operation ids of the owner edits: the baseline and the two edits of the reference.
const EDITS: [&str; 3] = [
    "01900000-0000-7000-8000-000000969101",
    "01900000-0000-7000-8000-000000969102",
    "01900000-0000-7000-8000-000000969103",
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

/// The export formats of a test. The front view is exported in both; the sheet in SVG only,
/// because every process costs on a slow runner.
const BOTH: [&str; 2] = ["svg", "pdf"];
const SVG: [&str; 1] = ["svg"];

/// A published version: the document head it left, the source revision it was captured at,
/// and its exports, SVG first.
struct Pin {
    head: String,
    source: String,
    version: String,
    files: Vec<Vec<u8>>,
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

/// The document head with its freshness against the live workspace.
fn inspect(f: &Fixture) -> beamcraft_json::Json {
    run(
        f,
        "inspect-drawing",
        &["--model-store", f.workspace.as_deref().unwrap()],
    )
}

/// Exports one published version in `formats`, SVG first. `tag` keeps the exports of one
/// version apart, so a repeated tag must give the same bytes.
fn export(f: &Fixture, version: &str, source: &str, tag: &str, formats: &[&str]) -> Vec<Vec<u8>> {
    formats
        .iter()
        .map(|format| {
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
        .collect()
}

/// A captured document: its head, the source revision it was captured at, and the reply that
/// reports both and the document's paper objects.
struct Captured {
    head: String,
    source: String,
    reply: beamcraft_json::Json,
}

/// Captures the document from the workspace head: a new document, or a refresh of the one
/// whose last published version is `previous`. `layout` names the origin and the sheet.
fn capture(f: &Fixture, previous: Option<&Pin>, cycle: u32, layout: &[&str]) -> Captured {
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
        args.extend(["--expected-head", &old.head]);
        "refresh-drawing"
    } else {
        "create-drawing"
    };
    args.extend_from_slice(layout);
    let captured = run(f, command, &args);
    assert_eq!(strings(&captured, "subjects"), [PLATE]);
    assert_eq!(text(&captured, "drawing_id"), DRAWING);
    Captured {
        head: text(&captured, "revision_id"),
        source: text(&captured, "source_revision_id"),
        reply: captured,
    }
}

/// Proves that the document is stale: still at the source of `previous` while the model has
/// moved on. One reading is one process, so each test asks for the ones it needs.
fn stale(f: &Fixture, previous: &Pin) {
    let status = inspect(f);
    assert_eq!(text(&status, "freshness"), "stale");
    assert_eq!(text(&status, "source_revision_id"), previous.source);
    assert_eq!(text(&status, "revision_id"), previous.head);
}

/// Publishes the document `head`, captured at `source`, as the version of its cycle and
/// exports it.
fn release(f: &Fixture, head: &str, source: &str, cycle: u32, formats: &[&str]) -> Pin {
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
    assert_eq!(text(&published, "source_revision_id"), source);
    assert_eq!(text(&published, "revision_id"), rev);
    assert_eq!(text(&published, "version_id"), version);
    let files = export(f, &version, source, "first", formats);
    Pin {
        head: rev,
        source: source.to_owned(),
        version,
        files,
    }
}

/// Authors the two placed views of the sheet and returns the new document head with the views
/// as the reply reports them: identity, basis, scale, origin and title.
fn place_views(f: &Fixture, head: &str, cycle: u32) -> (String, Vec<beamcraft_json::Json>) {
    let op = id(cycle, 6);
    let rev = id(cycle, 7);
    let top = format!("{TOP}:top:10:40,60:TOP");
    let right = format!("{RIGHT}:right:10:40,220:RIGHT");
    let edited = run(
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
    (
        text(&edited, "revision_id"),
        list(&edited, "placed_views").to_vec(),
    )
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

/// The paper point of a rim vertex at the plate-local point (u, v), as the SVG writes it.
fn rim_vertex(paper: &Paper, u: f64, v: f64) -> String {
    let [x, y] = paper.at(u, v);
    format!("{x:.4} {y:.4}")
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

fn differ(x: &Pin, y: &Pin) {
    for (x, y) in x.files.iter().zip(&y.files) {
        assert_ne!(x, y);
    }
}

/// Every process of the fixture costs about two seconds on the hosted runner and a test has
/// 120 seconds there, so each test reads only what its claims need. The owner test covers the
/// refused edit and the stable roles; these tests cover the drawing.
#[test]
fn the_reference_edits_refresh_the_plate_and_keep_its_published_versions() {
    let f = &component();
    let paper = Paper {
        origin: [0., 0.],
        height: None,
    };

    // The reference shows the connection at rest at gauge 110 with four rows. The shared
    // fixture is laid out at 115, so the baseline is reached through the owner as well.
    drill(f, "4", "110", EDITS[0]);
    let first = plate(f);
    let captured = capture(f, None, 1, &[]);
    let a = release(f, &captured.head, &captured.source, 1, &BOTH);

    // Gauge 170 with four rows: the first edit of the reference.
    drill(f, "4", "170", EDITS[1]);
    let wider = plate(f);
    stale(f, &a);
    let captured = capture(f, Some(&a), 2, &[]);
    let b = release(f, &captured.head, &captured.source, 2, &BOTH);
    assert_ne!(a.source, b.source);

    // Six rows: the second edit.
    drill(f, "6", "170", EDITS[2]);
    let expanded = plate(f);
    let captured = capture(f, Some(&b), 3, &[]);
    let c = release(f, &captured.head, &captured.source, 3, &BOTH);
    assert_ne!(b.source, c.source);

    check_rims(&a, &first, 4, 110., &paper, &[&wider, &expanded]);
    check_rims(&b, &wider, 4, 170., &paper, &[&first, &expanded]);
    check_rims(&c, &expanded, 6, 170., &paper, &[&first, &wider]);
    for pin in [&a, &b, &c] {
        // The loose export names the dimension's value; it is the member's, so it never moves.
        let svg = std::str::from_utf8(&pin.files[0]).unwrap();
        assert!(svg.contains("label_mm=100</metadata>"), "{}", pin.version);
    }
    differ(&a, &b);
    differ(&b, &c);
    differ(&a, &c);
    // The first version exports the same bytes once the later versions exist.
    assert_eq!(a.files, export(f, &a.version, &a.source, "again", &BOTH));
}

/// The sheet of the reference's kind. The two placed views are authored once and each
/// refresh keeps them where they are; no `edit-views` follows a refresh. The sheet options
/// are named again at each refresh, as the help of the drawing commands says.
#[test]
fn a_sheet_keeps_its_furniture_and_placed_views_through_every_refresh() {
    let f = &component();
    let paper = Paper {
        origin: [60., 150.],
        height: Some(420.),
    };
    // Leftmost rim vertices of the top hole of the left column at each gauge (the column sits
    // at u = 105 - gauge / 2, its left vertices 11 mm further left), and of a hole that only
    // the four-row or only the six-row drilling has at gauge 170.
    let narrow = rim_vertex(&paper, 39., 447.5);
    let wide = rim_vertex(&paper, 9., 447.5);
    let four = rim_vertex(&paper, 9., 55. + 392.5 / 3.);
    let six = rim_vertex(&paper, 9., 55. + 2. * 78.5);
    // The primary view of an export carries every vertex of its own drilling and none of the
    // other patterns: the earlier drilling did not stay.
    let rims = |pin: &Pin, own: &[&str], absent: &[&str]| {
        let present = body(pin);
        assert!(own.iter().all(|v| present.contains(*v)), "{}", pin.version);
        assert!(
            absent.iter().all(|v| !present.contains(*v)),
            "{}",
            pin.version
        );
    };

    drill(f, "4", "110", EDITS[0]);
    let captured = capture(f, None, 1, &SHEET);
    let (authored, placed) = place_views(f, &captured.head, 1);
    assert_eq!(placed.len(), 2);
    let a = release(f, &authored, &captured.source, 1, &SVG);

    // Gauge 170 with four rows: the first edit of the reference.
    drill(f, "4", "170", EDITS[1]);
    let refreshed = capture(f, Some(&a), 2, &SHEET);
    assert_eq!(list(&refreshed.reply, "placed_views").to_vec(), placed);
    let b = release(f, &refreshed.head, &refreshed.source, 2, &SVG);
    assert_ne!(a.source, b.source);

    // Six rows: the second edit.
    drill(f, "6", "170", EDITS[2]);
    let refreshed = capture(f, Some(&b), 3, &SHEET);
    assert_eq!(list(&refreshed.reply, "placed_views").to_vec(), placed);
    let c = release(f, &refreshed.head, &refreshed.source, 3, &SVG);
    assert_ne!(b.source, c.source);

    rims(
        &a,
        &[narrow.as_str()],
        &[wide.as_str(), four.as_str(), six.as_str()],
    );
    rims(
        &b,
        &[wide.as_str(), four.as_str()],
        &[narrow.as_str(), six.as_str()],
    );
    rims(
        &c,
        &[wide.as_str(), six.as_str()],
        &[narrow.as_str(), four.as_str()],
    );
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
    }
    differ(&a, &b);
    differ(&b, &c);
    differ(&a, &c);
    // The earlier versions export the same bytes once the later ones exist.
    for pin in [&a, &b] {
        assert_eq!(
            pin.files,
            export(f, &pin.version, &pin.source, "again", &SVG)
        );
    }
}

/// The native window reads a live wireframe before saving anything. The old published
/// head stays intact until an explicit refresh accepts the reviewed model manifest.
#[test]
fn live_worker_preview_follows_the_owner_and_refresh_keeps_the_sheet() {
    use beamcraft_commands::worker::{self, DrawingChange, EditDrawing};
    use beamcraft_host::control::{Cancellation, Control};
    use beamcraft_model::{ErrorCode, drawing::Freshness};
    use std::path::{Path, PathBuf};

    let f = &component();
    let store = PathBuf::from(f.workspace.as_deref().unwrap());
    let directory = f.shared.root.join("drawing");
    let worker = Path::new(env!("CARGO_BIN_EXE_beamcraft")).with_file_name(format!(
        "beamcraft-usd-worker{}",
        std::env::consts::EXE_SUFFIX
    ));
    let control = || Control::new(None, Cancellation::default()).unwrap();
    let read = || {
        worker::drawing_at(&worker, directory.clone(), Some(store.clone()), &control()).unwrap()
    };
    let edit = |expected, change| {
        worker::edit_drawing_at(
            &worker,
            EditDrawing {
                directory: directory.clone(),
                expected,
                actor: None,
                change,
            },
            &control(),
        )
    };
    let refresh = |manifest| DrawingChange::Refresh {
        store: store.clone(),
        manifest,
    };

    drill(f, "4", "110", EDITS[0]);
    let captured = capture(f, None, 1, &SHEET);
    let (authored, _) = place_views(f, &captured.head, 1);
    let first = release(f, &authored, &captured.source, 1, &SVG);
    let initial = read();
    assert_eq!(initial.placed.len(), 2);
    let mut published = initial.revision_id;
    let mut preview = initial.preview.unwrap();
    // Leftmost point of each 22 mm rim in the front view at 1:10, paper origin (60,150).
    let vertices = |rows: usize, gauge: f64| {
        let mut points = Vec::new();
        for x in [-gauge / 2., gauge / 2.] {
            for i in 0..rows {
                let z = 350. + i as f64 * 392.5 / (rows - 1) as f64;
                points.push([60. + (x - 11.) / 10., 150. + z / 10.]);
            }
        }
        points
    };
    let mut previous = vertices(4, 110.);
    for point in &previous {
        assert!(preview.edges.iter().flatten().any(|p| near(*p, *point)));
    }
    for (count, rows, op) in [("4", 4, EDITS[1]), ("6", 6, EDITS[2])] {
        drill(f, count, "170", op);
        let live = read();
        assert_eq!(live.revision_id, published);
        assert_eq!(live.freshness, Freshness::Stale);
        let after = live.preview.unwrap();
        let present = |point| after.edges.iter().flatten().any(|p| near(*p, point));
        let current = vertices(rows, 170.);
        assert!(current.iter().all(|p| present(*p)));
        for old in previous {
            if !current.iter().any(|p| near(*p, old)) {
                assert!(!present(old));
            }
        }
        let refused = edit(published, refresh(preview.manifest)).unwrap_err();
        assert_eq!(refused.code, ErrorCode::BaseRevisionMismatch);
        assert_eq!(read().revision_id, published);
        let draft = edit(published, refresh(after.manifest.clone())).unwrap();
        assert_eq!(draft.furniture, initial.furniture);
        assert_eq!(draft.primary, initial.primary);
        assert_eq!(draft.placed, initial.placed);
        let reopened = read();
        assert_eq!(reopened.freshness, Freshness::Current);
        assert_eq!(reopened.preview.as_ref(), Some(&after));
        let next = edit(draft.revision_id, DrawingChange::Publish).unwrap();
        assert_ne!(next.version, live.latest_published);
        let version = next.version.unwrap().to_string();
        let source = f.head();
        let pin = Pin {
            head: next.revision_id.to_string(),
            files: export(f, &version, &source, "first", &SVG),
            version,
            source,
        };
        assert_eq!(furniture(&pin), furniture(&first));
        for [x, y] in &current {
            assert!(body(&pin).contains(&format!("{x:.4} {:.4}", 420. - y)));
        }
        published = next.revision_id;
        previous = current;
        preview = after;
    }
    assert_eq!(
        first.files,
        export(f, &first.version, &first.source, "again", &SVG)
    );
}

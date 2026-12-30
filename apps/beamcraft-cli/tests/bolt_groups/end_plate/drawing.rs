// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! A front view through the owner fixture before and after its accepted edit.

use super::{BEAM, Fixture, PLATE, fs, text};
use crate::support::StoreFixture;

const DRAWING: &str = "01900000-0000-7000-8000-000000969001";
const VIEW: &str = "01900000-0000-7000-8000-000000969002";
const DIM: &str = "01900000-0000-7000-8000-000000969003";
const ACTOR: &str = "01900000-0000-7000-8000-000000969004";

struct Pin {
    head: String,
    version: String,
    source: String,
    files: [Vec<u8>; 2],
}

fn run(f: &Fixture, command: &str, args: &[&str]) -> beamcraft_json::Json {
    let dir = f.shared.root.join("drawing");
    let mut options = vec!["--document-dir", dir.to_str().unwrap()];
    options.extend_from_slice(args);
    let (code, body) = StoreFixture::run_in(f.workspace.as_deref().unwrap(), command, &options);
    assert_eq!(code, 0, "{command}: {body:?}");
    body
}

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

fn publish(f: &Fixture, previous: Option<&Pin>) -> Pin {
    let id = |i: u32| {
        format!(
            "01900000-0000-7000-8000-0000009690{}{}",
            if previous.is_some() { 2 } else { 1 },
            i
        )
    };
    let source = f.head();
    let a = format!("fid2:{BEAM}:profile:v.z0.o0");
    let b = format!("fid2:{BEAM}:profile:v.z0.o1");
    let op = id(1);
    let rev = id(2);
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
    let captured = run(f, command, &args);
    assert_eq!(text(&captured, "source_revision_id"), source);
    assert_eq!(super::strings(&captured, "subjects"), [PLATE]);
    assert_eq!(text(&captured, "drawing_id"), DRAWING);
    let version = id(5);
    let head = id(4);
    let published = run(
        f,
        "publish-drawing",
        &[
            "--expected-head",
            &rev,
            "--op-id",
            &id(3),
            "--revision-id",
            &head,
            "--actor-id",
            ACTOR,
            "--version-id",
            &version,
        ],
    );
    assert_eq!(text(&published, "source_revision_id"), source);
    assert_eq!(text(&published, "revision_id"), head);
    assert_eq!(text(&published, "version_id"), version);
    let files = export(f, &version, &source, "first");
    Pin {
        head,
        version,
        source,
        files,
    }
}

#[test]
fn owner_edit_refreshes_the_plate_and_preserves_both_published_versions() {
    use super::{OWNER, binding, expand, list, owned, owner_frame, place_owner};
    let f = &owner_frame();
    let base = text(&f.ok(&owned("open-revision", &[])), "manifest_digest");
    f.ok(&place_owner(f, &base, &binding()));
    let roles = || list(&f.ok(&owned("record-list", &[])), "records").to_vec();
    let saved = roles();
    assert_eq!(saved.len(), 1);
    assert_eq!(text(&saved[0], "id"), OWNER);
    assert_eq!(text(&saved[0], "plate"), PLATE);
    let plate = || {
        let parts = f.ok(&owned("inspect-elements", &[]));
        let plates = list(&parts, "plates");
        assert_eq!(plates.len(), 1);
        assert_eq!(text(&plates[0], "element_id"), PLATE);
        plates[0].clone()
    };
    let first = plate();
    let old = publish(f, None);
    assert_eq!(f.rejected(&expand(OWNER, "400")), "INVALID_ARGUMENT");
    assert_eq!(f.head(), old.source);
    f.ok(&expand(OWNER, "170"));
    assert_eq!(roles(), saved);
    let expanded = plate();
    assert_ne!(old.source, f.head());
    let status = run(
        f,
        "inspect-drawing",
        &["--model-store", f.workspace.as_deref().unwrap()],
    );
    assert_eq!(text(&status, "freshness"), "stale");
    assert_eq!(text(&status, "source_revision_id"), old.source);
    assert_eq!(text(&status, "revision_id"), old.head);
    let new = publish(f, Some(&old));
    check_contours(&first, 4, 115., &old, &new);
    check_contours(&expanded, 6, 170., &new, &old);
    for pin in [&old, &new] {
        assert_eq!(pin.files, export(f, &pin.version, &pin.source, "again"));
    }
    for (a, b) in old.files.iter().zip(&new.files) {
        assert_ne!(a, b);
    }
    assert_eq!(new.source, f.head());
}

// The owner test independently checks the radius, centres and number of polygons.
// Project each closed contour into the front view at 1:10 and check every chord,
// irrespective of path direction. Neither the metadata nor a changed hash proves
// that the old drilling disappeared.
fn check_contours(
    plate: &beamcraft_json::Json,
    rows: usize,
    gauge: f64,
    current: &Pin,
    other: &Pin,
) {
    let body = |pin: &Pin| {
        let svg = std::str::from_utf8(&pin.files[0]).unwrap();
        assert!(svg.contains("label_mm=100</metadata>"));
        assert!(svg.contains("<path class=\"label\" d=\"M"));
        svg.split_once("<path class=\"body\" d=\"")
            .unwrap()
            .1
            .split_once('"')
            .unwrap()
            .0
            .to_owned()
    };
    let present = body(current);
    let absent = body(other);
    let polygons = super::list(plate, "holes_mm");
    assert_eq!(polygons.len(), rows * 2);
    for (i, polygon) in polygons.iter().enumerate() {
        let cx = if i < rows { -gauge / 2. } else { gauge / 2. };
        let cz = 350. + (i % rows) as f64 * 392.5 / (rows - 1) as f64;
        let points: Vec<_> = polygon
            .array()
            .unwrap()
            .iter()
            .map(|point| {
                let p = point.array().unwrap();
                let x = (p[0].float().unwrap() - 105.) / 10.;
                let y = -(295. + p[1].float().unwrap()) / 10.;
                assert!(((10. * x - cx).hypot(-10. * y - cz) - 11.).abs() < 1e-8);
                format!("{x:.4} {y:.4}")
            })
            .collect();
        assert!(points.len() >= 3);
        for (a, b) in points.iter().zip(points.iter().cycle().skip(1)) {
            let forward = format!("{a} L {b}");
            let reverse = format!("{b} L {a}");
            assert!(
                present.contains(&forward) || present.contains(&reverse),
                "missing {forward}"
            );
            assert!(
                !absent.contains(&forward) && !absent.contains(&reverse),
                "unexpected {forward}"
            );
        }
    }
}

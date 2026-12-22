// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! D02 ordinary USD curves from real CLI-authored models and strict archived source snapshots.

use super::*;
use beamcraft_commands::drawing::document::DocumentStore;
use beamcraft_commands::drawing::operations::{
    DocumentContext, DocumentEdit, Format, capture_drawing, edit_drawing, resolve_published,
};
use beamcraft_commands::drawing::{archive::SourceArchive, codec, derived};
use beamcraft_engine::drawing::*;
use beamcraft_engine::query::feature::FeatureId;
use beamcraft_host::revision::ExpectedBase;
use beamcraft_layer_engine::{
    Asset, BACKEND, Budgets, Cancellation, Control, Identity, OpenRequest, Profile, Reader, Value,
};
use beamcraft_model::digest::Sha256;
use beamcraft_model::id::{
    ActorId, DimensionId, DocumentVersionId, DrawingId, DrawingViewId, ElementId, OpId, Uuid7,
};
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

fn intent(pin: SourceModelPin) -> Drawing {
    Drawing::admit(DrawingSpec {
        id: DrawingId::parse(PLATE).unwrap(),
        name: "Original drawing".into(),
        source: pin,
        member: ElementId::parse(MEMBER).unwrap(),
        subjects: Vec::new(),
        view: ViewSpec {
            id: DrawingViewId::parse(COPY).unwrap(),
            plane: Plane::Front,
            scale_denominator: 100.0,
            paper_origin_mm: [0.0, 0.0],
            title: None,
        },
        dimension: DimensionSpec {
            id: DimensionId::parse(HOLED).unwrap(),
            anchors: ["v.x0.y0.z0", "v.x0.y0.z1"]
                .map(|role| FeatureId::parse(&format!("fid1:{MEMBER}:member:{role}")).unwrap()),
            paper_offset_mm: 10.0,
            decimal_places: 1,
        },
        drafting: Vec::new(),
        layers: Vec::new(),
        views: Vec::new(),
        sections: Vec::new(),
        details: Vec::new(),
        sheet: None,
    })
    .unwrap()
}

#[test]
fn standard_curves_and_exact_double_values_compose_in_a_fresh_usd_reader() {
    let f = Fixture::new();
    f.model();
    let head = f.head();
    let source = SourceArchive::capture(&f.shared.root.join("store")).unwrap();
    let drawing = intent(source.pin());
    let snapshot = source.inspect().unwrap().snapshot;
    let geometry = derived::encode(&drawing, &snapshot).unwrap();
    derived::verify(&geometry, &drawing, &snapshot).unwrap();
    assert_eq!(
        geometry.bytes,
        derived::encode(&drawing, &snapshot).unwrap().bytes
    );
    let assets = vec![
        derived::root().unwrap(),
        codec::encode(&drawing).unwrap(),
        geometry.clone(),
    ];
    let mut request = OpenRequest {
        identity: Identity {
            project: source.pin().project.to_string(),
            workspace: drawing.spec().id.to_string(),
            revision: geometry.digest,
            generation: 1,
        },
        root: derived::ROOT_LAYER.into(),
        assets: assets.clone(),
        owned_layers: BTreeSet::from([
            derived::ROOT_LAYER.into(),
            codec::INTENT_LAYER.into(),
            derived::DERIVED_LAYER.into(),
        ]),
        manifest: geometry.digest,
        backend: BACKEND,
        profile: Profile::StaticLocal,
        budgets: Budgets::FIRST_SLICE,
    };
    request.manifest = request.manifest_digest().unwrap();
    let control = Control {
        cancellation: Cancellation::default(),
        deadline: Instant::now() + Duration::from_secs(30),
    };
    let mut reader = Reader::default();
    let opened = reader.open(request, &control).unwrap();
    assert_eq!(opened.prim_count, 5);
    assert_eq!(opened.meters_per_unit, 0.001);
    assert_eq!(opened.up_axis, "Z");
    let page = reader.read(&opened.context, None, &control).unwrap();
    assert!(page.next.is_none());
    let get = |path: &str, field: &str| {
        page.items
            .iter()
            .find(|p| p.path == path)
            .unwrap()
            .properties
            .iter()
            .find(|p| p.name == field)
            .unwrap()
            .value
            .as_ref()
            .unwrap()
    };
    assert_eq!(
        get("/Drawing/View/Geometry", "type"),
        &Value::Text("linear".into())
    );
    assert_eq!(
        get("/Drawing/View/Geometry", "curveVertexCounts"),
        &Value::Array(vec![Value::Int(2); 12])
    );
    assert_eq!(
        get("/Drawing/Dimension", "drawing:projectedLengthMm"),
        &Value::Number(3000.0)
    );
    assert_eq!(
        get("/Drawing/Dimension", "drawing:labelMm"),
        &Value::Text("3000.0".into())
    );
    let Value::Array(points) = get("/Drawing/View/Geometry", "drawing:exactPointsMm") else {
        panic!("missing exact points")
    };
    assert_eq!(points.len(), 24);
    assert_eq!(
        points[0],
        Value::Array(vec![
            Value::Number(0.0),
            Value::Number(-0.25),
            Value::Number(0.0)
        ])
    );
    assert_eq!(
        points[1],
        Value::Array(vec![
            Value::Number(30.0),
            Value::Number(-0.25),
            Value::Number(0.0)
        ])
    );
    let Value::Array(strokes) = get("/Drawing/Dimension/Geometry", "drawing:exactPointsMm") else {
        panic!("missing dimension strokes")
    };
    assert_eq!(strokes.len(), 6);
    assert_eq!(
        strokes[1],
        Value::Array(vec![
            Value::Number(0.0),
            Value::Number(9.75),
            Value::Number(0.0)
        ])
    );
    assert_eq!(f.head(), head);
    // Optional original test output for an external SDK/oracle; never required by normal CI.
    if let Some(output) = std::env::var_os("BEAMCRAFT_DRAWING_DERIVED_OUTPUT") {
        let output = PathBuf::from(output);
        fs::create_dir_all(&output).unwrap();
        for asset in assets {
            fs::write(output.join(asset.name), asset.bytes).unwrap();
        }
    }
}

#[test]
fn rehashed_fabricated_or_stale_geometry_refuses_and_missing_features_store_no_value() {
    let f = Fixture::new();
    f.model();
    let source = SourceArchive::capture(&f.shared.root.join("store")).unwrap();
    let drawing = intent(source.pin());
    let geometry = derived::encode(&drawing, &source.inspect().unwrap().snapshot).unwrap();
    let text = String::from_utf8(geometry.bytes.clone()).unwrap();
    let bytes = text.replace("3000", "4000").into_bytes();
    let fabricated = Asset {
        name: geometry.name.clone(),
        digest: Sha256::digest(&bytes).unwrap(),
        bytes,
    };
    assert!(derived::verify(&fabricated, &drawing, &source.inspect().unwrap().snapshot).is_err());
    f.ok(
        "update-element",
        &["--id", MEMBER, "--translation", "100,2000,0"],
    );
    let moved = SourceArchive::capture(&f.shared.root.join("store")).unwrap();
    let snapshot = moved.inspect().unwrap().snapshot;
    assert!(derived::verify(&geometry, &drawing, &snapshot).is_err());
    assert!(derived::verify(&geometry, &drawing.refreshed(moved.pin()), &snapshot).is_err());
    f.ok("delete-element", &["--id", MEMBER]);
    let deleted = SourceArchive::capture(&f.shared.root.join("store")).unwrap();
    let refreshed = drawing.refreshed(deleted.pin());
    let unresolved = derived::encode(&refreshed, &deleted.inspect().unwrap().snapshot).unwrap();
    let text = String::from_utf8(unresolved.bytes.clone()).unwrap();
    assert!(text.contains("missing_owner"));
    assert!(!text.contains("projectedLengthMm"));
    assert!(!text.contains("labelMm"));
    assert!(!text.contains("BasisCurves"));
    derived::verify(
        &unresolved,
        &refreshed,
        &deleted.inspect().unwrap().snapshot,
    )
    .unwrap();
}

const SUBJECT_ACTOR: &str = "01900000-0000-7000-8000-000000000004";
const SUBJECT_OP1: &str = "01900000-0000-7000-8000-000000000005";
const SUBJECT_REV1: &str = "01900000-0000-7000-8000-000000000006";
const SUBJECT_OP2: &str = "01900000-0000-7000-8000-000000000007";
const SUBJECT_REV2: &str = "01900000-0000-7000-8000-000000000008";
const SUBJECT_VERSION: &str = "01900000-0000-7000-8000-000000000009";

#[test]
fn a_document_at_the_subject_cap_commits_reopens_publishes_and_exports() {
    // The derived layer stays primary-member-only: the full subject cap commits, reopens,
    // publishes and exports through the real store, and the derived bytes never grow with
    // the member count, so the store's reader budgets stay untouched.
    let f = Fixture::new();
    f.model();
    let profile = text(
        at(
            &f.ok("define-profile", &["--width", "100", "--height", "50"]),
            &["definition"],
        ),
        "digest",
    );
    let mut subjects = Vec::new();
    for index in 0..MAX_SUBJECTS as u64 {
        let id = format!("01990000-0000-7000-8000-{index:012}");
        f.ok(
            "create-member",
            &[
                "--start",
                "0,0,0",
                "--end",
                "3000,0,0",
                "--translation",
                &format!("0,{},0", 100_000 + index * 10_000),
                "--profile-digest",
                &profile,
                "--new-id",
                &id,
            ],
        );
        subjects.push(ElementId::parse(&id).unwrap());
    }
    let store_path = f.shared.root.join("store");
    let source = SourceArchive::capture(&store_path).unwrap();
    let documents_path = f.shared.root.join("subject-doc");
    {
        let make = |pin| {
            let mut spec = intent(pin).spec().clone();
            spec.subjects = subjects.clone();
            Drawing::admit(spec).map_err(Into::into)
        };
        // The derived bytes are sized for the cap: the primary member's wireframe only.
        let geometry = derived::encode(
            &make(source.pin()).unwrap(),
            &source.inspect().unwrap().snapshot,
        )
        .unwrap();
        assert!(geometry.bytes.len() <= derived::MAX_DERIVED_BYTES);
        capture_drawing(
            documents_path.as_path(),
            store_path.as_path(),
            DocumentContext {
                expected: ExpectedBase::Initial,
                revision: Uuid7::parse(SUBJECT_REV1).unwrap(),
                operation: OpId::parse(SUBJECT_OP1).unwrap(),
                actor: ActorId::parse(SUBJECT_ACTOR).unwrap(),
            },
            make,
        )
        .unwrap();
    }
    let documents = DocumentStore::open(documents_path.as_path()).unwrap();
    let head = documents.head().unwrap();
    assert_eq!(head.drawing.spec().subjects.len(), MAX_SUBJECTS);
    let published = edit_drawing(
        &documents,
        DocumentContext {
            expected: ExpectedBase::Revision(
                beamcraft_host::revision::Uuid7::parse(SUBJECT_REV1).unwrap(),
            ),
            revision: Uuid7::parse(SUBJECT_REV2).unwrap(),
            operation: OpId::parse(SUBJECT_OP2).unwrap(),
            actor: ActorId::parse(SUBJECT_ACTOR).unwrap(),
        },
        DocumentEdit::Publish(DocumentVersionId::parse(SUBJECT_VERSION).unwrap()),
    )
    .unwrap();
    assert_eq!(published.state.as_str(), "published");
    let published = resolve_published(
        &documents,
        DocumentVersionId::parse(SUBJECT_VERSION).unwrap(),
    )
    .unwrap();
    let destination = f.shared.root.join("subject-export.svg");
    let bytes = published
        .export(Format::Svg, None, &destination, DrawingFont::Liberation)
        .unwrap();
    assert!(bytes > 0);
}

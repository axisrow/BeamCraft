// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim
// Contributor-original generated synthetic fixtures, MPL-2.0; covered by ATTRIBUTION.md's
// test-data row. Expectations follow F04 sections 2-4/8 and F06 sections 2/4.

//! U02 real-backend authoring regressions with original in-memory fixtures.

#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use beamcraft_layer_engine::{authored::*, *};
use steel::layer as steel_layer;
use steel::layer::*;
use steel::model::command::{BendSpec, CutRecord, HoleRecord};
use steel::model::command::{WeldGroove, WeldRun};
use steel::model::definition::SectionProperties;

use beamcraft_model::{
    digest::{ContentDigest, Sha256},
    error::ErrorCode,
};
use openusd::sdf::AbstractData;
use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};

const PLATE: &str = "0199e7a0-0000-7000-8000-000000000003";
const MEMBER: &str = "0199e7a0-0000-7000-8000-000000000004";
const ACTOR: &str = "0199e7a0-0000-7000-8000-000000000005";
const OP: &str = "0199e7a0-0000-7000-8000-000000000006";
/// A second part prim for the A12.2 corner-treatment authoring regression.
const TREATED: &str = "0199e7a0-0000-7000-8000-000000000007";
/// A third part prim for the A10 bend-record authoring regression.
const BENT: &str = "0199e7a0-0000-7000-8000-000000000008";
fn digest(bytes: &[u8]) -> ContentDigest {
    Sha256::digest(bytes).unwrap()
}
fn control() -> Control {
    steel_layer::install();
    Control {
        cancellation: Cancellation::default(),
        deadline: Instant::now() + Duration::from_secs(90),
    }
}
fn asset(name: &str, text: impl AsRef<[u8]>) -> Asset {
    Asset {
        name: name.into(),
        digest: digest(text.as_ref()),
        bytes: text.as_ref().to_vec(),
    }
}
fn layer(body: &str) -> String {
    format!("#usda 1.0\n(metersPerUnit=0.001\nupAxis=\"Z\")\n{body}\n")
}
fn request(assets: Vec<Asset>, owned: &[&str]) -> OpenRequest {
    let mut request = OpenRequest {
        identity: Identity {
            project: "0199e7a0-0000-7000-8000-000000000001".into(),
            workspace: "0199e7a0-0000-7000-8000-000000000002".into(),
            revision: digest(b"pinned U02 base"),
            generation: 42,
        },
        root: "root.usda".into(),
        assets,
        owned_layers: owned.iter().map(|s| (*s).into()).collect(),
        manifest: digest(b"placeholder"),
        backend: BACKEND,
        profile: Profile::StaticLocal,
        budgets: Budgets::default(),
    };
    request.manifest = request.manifest_digest().unwrap();
    request
}
fn initial() -> OpenRequest {
    request(
        vec![
            asset(
                "root.usda",
                "#usda 1.0\n(metersPerUnit=0.001\nupAxis=\"Z\"\nsubLayers=[@authored.usda@,@derived.usda@,@weak.usda@]\ncustomLayerData={string future=\"keep\"})\n",
            ),
            asset(
                "authored.usda",
                layer(
                    "def Scope \"Unknown\" { custom double future:factor=1.125\ncustom double future:absent\ncustom double future:blocked=None\ncustom rel future:link=</Unknown> }",
                ),
            ),
            asset("derived.usda", layer("")),
            asset("weak.usda", layer("")),
        ],
        &["root.usda", "authored.usda", "derived.usda", "weak.usda"],
    )
}
fn targets() -> EditTargets {
    EditTargets {
        authored: "authored.usda".into(),
        derived: "derived.usda".into(),
    }
}

/// The request over an export with every layer owned, as the engine produced it (U15 adds
/// element files beside the roots).
fn export_request_assets(assets: Vec<Asset>) -> OpenRequest {
    let names: Vec<String> = assets.iter().map(|a| a.name.clone()).collect();
    let owned: Vec<&str> = names.iter().map(String::as_str).collect();
    request(assets, &owned)
}
fn open(input: OpenRequest) -> (Author, Opened) {
    Author::open(
        input,
        targets(),
        None,
        schema_identity().unwrap(),
        &control(),
    )
    .unwrap()
}
fn pose() -> Placement {
    Placement {
        translation_mm: [12.25, -42.125, 0.0],
        orientation_xyzw: [0.0, 0.0, 0.0, 1.0],
    }
}
fn resources() -> Vec<Resource> {
    vec![
        Resource::new(rectangle(100.0, 50.0, SectionProperties::default())).unwrap(),
        Resource::new(Definition::Material {
            density_kg_m3: Some(1000.0),
            grade: None,
            standard: None,
            display_name: None,
        })
        .unwrap(),
    ]
}
fn elements() -> Vec<Change> {
    let r = resources();
    vec![
        Change::Create(Element {
            id: PLATE.into(),
            name: "Plate Ω".into(),
            shape: steel_layer::plate(PlateShape {
                contour_mm: vec![
                    [0.0, 0.0, 0.0],
                    [1000.0, 0.0, 0.0],
                    [1000.0, 500.0, 0.0],
                    [0.0, 500.0, 0.0],
                ],
                thickness_mm: 10.123456789012345,
                thickness_side: None,
                corners: Vec::new(),
                holes: Vec::new(),
                hole_records: Vec::new(),
                cuts: Vec::new(),
                bends: Vec::new(),
            }),
            placement: pose(),
            material: Some(r[1].digest),
        }),
        Change::Create(Element {
            id: MEMBER.into(),
            name: "Member".into(),
            shape: steel_layer::member(MemberShape {
                kind: MemberKind::Beam,
                curved: false,
                axis_mm: vec![[0.0, 0.0, 0.0], [0.0, 0.0, 2000.0]],
                profile: r[0].digest,
                roll_rad: Some(0.125),
                placement: None,
                cuts: Vec::new(),
            }),
            placement: pose(),
            material: None,
        }),
    ]
}
fn mesh() -> Mesh {
    // Original synthetic topology transfer fixture; not a certified engineering solid.
    Mesh {
        id: PLATE.into(),
        shape_key: digest(b"engine-supplied-shape-key"),
        points_mm: vec![
            [0.0, 0.0, 0.0],
            [1000.0, 0.0, 0.0],
            [1000.0, 500.0, 0.0],
            [0.0, 500.0, 0.0],
        ],
        face_counts: vec![4],
        indices: vec![0, 1, 2, 3],
        quantities: None,
        reduced: None,
        proxy: None,
        axis: None,
    }
}
fn batch(context: &Context, changes: Vec<Change>) -> Prepare {
    Prepare {
        context: context.clone(),
        op_id: OP.into(),
        actor: ACTOR.into(),
        schema: schema_identity().unwrap(),
        resources: Vec::new(),
        changes,
    }
}

#[test]
fn f10_prepare_keeps_exact_rules_and_leaves_envelope_errors_unclassified() {
    let (mut author, opened) = populated();
    let (_, opened) = installed(&mut author, &opened, vec![assembly(FRAME, "Frame")]);
    let exported = |author: &Author| {
        author
            .export(&opened.context, &control())
            .unwrap()
            .into_iter()
            .map(|a| (a.name, a.digest, a.bytes))
            .collect::<Vec<_>>()
    };
    let unchanged = exported(&author);
    let invalid_id = "not-a-uuid";
    let cases = [
        (
            assembly(invalid_id, "New"),
            ErrorCode::InvalidId,
            "DV-BASE-001",
        ),
        (
            Change::Label {
                id: invalid_id.into(),
                name: "New".into(),
            },
            ErrorCode::InvalidId,
            "DV-BASE-001",
        ),
        (
            part_of(PLATE, Some(invalid_id)),
            ErrorCode::InvalidId,
            "DV-BASE-001",
        ),
        (
            Change::Level {
                id: PLATE.into(),
                level: Some(invalid_id.into()),
            },
            ErrorCode::InvalidId,
            "DV-BASE-001",
        ),
        (
            Change::MainPart {
                id: FRAME.into(),
                part: invalid_id.into(),
            },
            ErrorCode::InvalidId,
            "DV-BASE-001",
        ),
        (
            create_weld(WELD, weld(invalid_id, MEMBER)),
            ErrorCode::InvalidId,
            "DV-BASE-001",
        ),
        (
            create_bolt(BOLT, bolt(PLATE, invalid_id)),
            ErrorCode::InvalidId,
            "DV-BASE-001",
        ),
        (
            assembly(PLATE, "Duplicate"),
            ErrorCode::DuplicateId,
            "DV-BASE-002",
        ),
        (
            Change::Label {
                id: PLATE.into(),
                name: "".into(),
            },
            ErrorCode::InvalidArgument,
            "DV-BASE-003",
        ),
        (
            Change::Label {
                id: PLATE.into(),
                name: "x".repeat(257),
            },
            ErrorCode::LimitExceeded,
            "DV-BASE-003",
        ),
        (
            create_weld(WELD, weld(WELD, MEMBER)),
            ErrorCode::InvalidArgument,
            "DV-REL-006",
        ),
        (
            create_weld(WELD, weld(PLATE, PLATE)),
            ErrorCode::InvalidArgument,
            "DV-REL-007",
        ),
        (
            create_bolt(BOLT, bolt(BOLT, MEMBER)),
            ErrorCode::InvalidArgument,
            "DV-REL-006",
        ),
        (
            create_bolt(BOLT, bolt(PLATE, PLATE)),
            ErrorCode::InvalidArgument,
            "DV-REL-007",
        ),
        (
            Change::Level {
                id: PLATE.into(),
                level: Some(MEMBER.into()),
            },
            ErrorCode::InvalidArgument,
            "DV-REL-003",
        ),
    ];
    for (change, code, rule) in cases {
        let error = author
            .prepare(batch(&opened.context, vec![change]), &control())
            .unwrap_err();
        assert_eq!(error.code, code, "{rule}: {error:?}");
        assert_eq!(error.rule_id, Some(rule), "{error:?}");
    }
    for actor in [false, true] {
        let mut input = batch(
            &opened.context,
            vec![Change::Label {
                id: PLATE.into(),
                name: "Valid".into(),
            }],
        );
        if actor {
            input.actor = invalid_id.into();
        } else {
            input.op_id = invalid_id.into();
        }
        let error = author.prepare(input, &control()).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidId);
        assert_eq!(error.rule_id, None, "envelope identities are not bim:id");
    }
    assert_eq!(exported(&author), unchanged);
}
fn prepare_initial(author: &mut Author, context: &Context) -> Prepared {
    let mut input = batch(context, elements());
    input.resources = resources();
    input.changes.push(Change::Mesh(mesh()));
    author.prepare(input, &control()).unwrap()
}

#[test]
fn f10_definition_admission_preserves_model_rules() {
    for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        for definition in [
            Definition::Material {
                density_kg_m3: Some(value),
                grade: None,
                standard: None,
                display_name: None,
            },
            rectangle(value, 50.0, SectionProperties::default()),
            rectangle(
                100.0,
                50.0,
                SectionProperties {
                    area_mm2: Some(value),
                    ..SectionProperties::default()
                },
            ),
        ] {
            let error = Resource::new(definition).unwrap_err();
            assert_eq!(error.code, ErrorCode::NonFiniteNumber);
            assert_eq!(error.rule_id, Some("DV-ATTR-003"));
        }
    }
    let error =
        Resource::new(rectangle(1_000_001.0, 50.0, SectionProperties::default())).unwrap_err();
    assert_eq!(error.code, ErrorCode::LimitExceeded);
    assert_eq!(error.rule_id, Some("DV-LIM-001"));
    // A pinned resource with a mismatched digest is integrity failure, not a domain finding.
    let mut resource = resources().remove(0);
    resource.digest = digest(b"different definition");
    let error = resource.bytes().unwrap_err();
    assert_eq!(error.code, ErrorCode::IntegrityError);
    assert_eq!(error.rule_id, None);
}
fn populated() -> (Author, Opened) {
    let (mut a, o) = open(initial());
    let prepared = prepare_initial(&mut a, &o.context);
    let installed = a
        .install(
            &o.context,
            &prepared.token,
            &prepared.op_id,
            Decision::Accepted,
            &control(),
        )
        .unwrap();
    (a, installed)
}
fn path(id: &str) -> String {
    use beamcraft_model::prim::ElementCategory;
    let category = match id {
        FRAME | OUTER => ElementCategory::Assembly,
        WELD | BOLT => ElementCategory::Connection,
        STOREY | ROOF => ElementCategory::Level,
        _ => ElementCategory::Part,
    };
    beamcraft_model::id::ElementId::parse(id)
        .unwrap()
        .prim_path(category)
}
fn snapshot(author: &Author, context: &Context) -> Vec<Prim> {
    let mut result = Vec::new();
    let mut cursor = None;
    loop {
        let page = author.read(context, cursor.as_ref(), &control()).unwrap();
        result.extend(page.items);
        cursor = page.next;
        if cursor.is_none() {
            break;
        }
    }
    result
}
fn value<'a>(prims: &'a [Prim], id: &str, name: &str) -> Option<&'a Value> {
    prims
        .iter()
        .find(|p| p.element_id.as_deref() == Some(id))
        .unwrap()
        .properties
        .iter()
        .find(|p| p.name == name)
        .and_then(|p| p.value.as_ref())
}
fn value_on_path<'a>(prims: &'a [Prim], path: &str, name: &str) -> Option<&'a Value> {
    prims
        .iter()
        .find(|p| p.path == path)
        .unwrap()
        .properties
        .iter()
        .find(|p| p.name == name)
        .and_then(|p| p.value.as_ref())
}

#[test]
fn author_install_reopen_standard_mesh_relationships_and_exact_unknown_opinions() {
    let (mut a, o) = open(initial());
    let before = a.export(&o.context, &control()).unwrap();
    let p = prepare_initial(&mut a, &o.context);
    assert_eq!(
        a.export(&o.context, &control())
            .unwrap()
            .iter()
            .map(|a| &a.bytes)
            .collect::<Vec<_>>(),
        before.iter().map(|a| &a.bytes).collect::<Vec<_>>()
    );
    assert_eq!(o.context.identity().generation, 42);
    assert_eq!(p.validation.profile, "u02-structural-v1");
    let new = a
        .install(
            &o.context,
            &p.token,
            &p.op_id,
            Decision::Accepted,
            &control(),
        )
        .unwrap();
    assert_eq!(new.context.identity().generation, 43);
    assert_eq!(new.meters_per_unit, 0.001);
    assert_eq!(new.up_axis, "Z");
    assert_eq!(
        a.read(&o.context, None, &control()).unwrap_err().code,
        ErrorCode::StaleWorkspace
    );
    let all = snapshot(&a, &new.context);
    assert_eq!(
        value(&all, PLATE, "steel:plate:thicknessMm"),
        Some(&Value::Number(10.123456789012345))
    );
    assert_eq!(
        value(&all, MEMBER, "steel:member:rollRad"),
        Some(&Value::Number(0.125))
    );
    assert!(
        all.iter()
            .find(|p| p.element_id.as_deref() == Some(PLATE))
            .unwrap()
            .relationships
            .iter()
            .any(|r| r.name == "bim:material" && r.targets.len() == 1)
    );
    let exported = a.export(&new.context, &control()).unwrap();
    let own = exported.iter().find(|a| a.name == "authored.usda").unwrap();
    let parsed = openusd::usda::parse(std::str::from_utf8(&own.bytes).unwrap()).unwrap();
    assert!(parsed.has_spec(&openusd::sdf::Path::new("/Unknown.future:link").unwrap()));
    assert!(parsed.has_spec(
        &openusd::sdf::Path::new(&format!("{}.bim:axisPointsMm", path(MEMBER))).unwrap()
    ));
    assert!(
        !parsed.has_spec(&openusd::sdf::Path::new(&format!("{}/Geometry", path(PLATE))).unwrap())
    );
    // The mesh lives in the element's own derived layer (U15).
    let element = element_layer(PLATE).unwrap();
    let bin = exported.iter().find(|a| a.name == element).unwrap();
    let parsed = openusd::usda::parse(std::str::from_utf8(&bin.bytes).unwrap()).unwrap();
    // U11: the buffers live on the shared immutable asset; the element's own prim authors only
    // the instanceable reference and its local quantity record.
    let composed = snapshot(&a, &new.context);
    let geometry = composed
        .iter()
        .find(|p| p.path == format!("{}/Geometry", path(PLATE)))
        .unwrap();
    assert!(geometry.instanceable);
    let asset_path = geometry
        .sources
        .iter()
        .map(|s| s.path.clone())
        .find(|p| p.starts_with("/World/Definitions/Geometry/GEO_"))
        .unwrap();
    assert_eq!(
        value_on_path(&composed, &format!("{}/Geometry", path(PLATE)), "points"),
        value_on_path(&composed, &asset_path, "points")
    );
    let asset_spec = openusd::sdf::Path::new(&format!("{asset_path}.points")).unwrap();
    // The asset prim itself composes from the referenced asset layer (U15).
    let assets_layer = exported
        .iter()
        .find(|a| a.name == GEOMETRY_ASSET_LAYER)
        .unwrap();
    let assets_parsed =
        openusd::usda::parse(std::str::from_utf8(&assets_layer.bytes).unwrap()).unwrap();
    assert_eq!(
        assets_parsed
            .get_field(&asset_spec, "typeName")
            .unwrap()
            .as_ref(),
        &openusd::sdf::Value::token("point3f[]")
    );
    assert!(
        !parsed.has_spec(
            &openusd::sdf::Path::new(&format!("{}/Geometry.points", path(PLATE))).unwrap()
        )
    );
    let req = export_request_assets(exported);
    assert!(validate_layers(req.clone(), schema_identity().unwrap(), &control()).is_ok());
    let (fresh, opened) = open(req);
    assert_eq!(snapshot(&fresh, &opened.context), all);
}

#[test]
fn twenty_seeded_permutations_produce_identical_owned_bytes_and_digests() {
    let mut expected = None;
    for seed in 0..20 {
        let (mut a, o) = open(initial());
        let mut changes = elements();
        changes.push(Change::Mesh(mesh()));
        let mut r = resources();
        if seed % 2 == 1 {
            r.reverse();
        }
        changes.rotate_left(seed % 3);
        if seed % 4 == 0 {
            changes.reverse();
        }
        let mut input = batch(&o.context, changes);
        input.resources = r;
        let p = a.prepare(input, &control()).unwrap();
        let bytes = p
            .layers
            .iter()
            .map(|a| (a.name.clone(), a.digest, a.bytes.clone()))
            .collect::<Vec<_>>();
        if let Some(expected) = &expected {
            assert_eq!(expected, &bytes);
        } else {
            expected = Some(bytes);
        }
        let o = a
            .install(
                &o.context,
                &p.token,
                &p.op_id,
                Decision::Accepted,
                &control(),
            )
            .unwrap();
        let exported = a.export(&o.context, &control()).unwrap();
        let req = export_request_assets(exported);
        let (_, o) = open(req);
        assert!(o.prim_count >= 8);
    }
}

#[test]
fn absence_block_removal_reveal_weaker_defaults_without_flattening() {
    let (a, o) = populated();
    let mut assets = a.export(&o.context, &control()).unwrap();
    let weak = assets.iter_mut().find(|a| a.name == "weak.usda").unwrap();
    *weak = asset(
        "weak.usda",
        layer(&format!(
            "over \"World\" {{ over \"Steel\" {{ over \"Parts\" {{ over \"PRT_{}\" {{ custom double steel:member:rollRad=0.75 }} }} }} }}",
            MEMBER.replace('-', "")
        )),
    );
    let weak_before = weak.bytes.clone();
    let (mut a, mut o) = open(export_request_assets(assets));
    for (opinion, expected, spec_exists) in [
        (Opinion::Absent, Some(Value::Number(0.75)), true),
        (Opinion::Block, Some(Value::Block), true),
        (Opinion::Remove, Some(Value::Number(0.75)), false),
        (Opinion::Value(0.125), Some(Value::Number(0.125)), true),
    ] {
        let expected_local = opinion.clone();
        let p = a
            .prepare(
                batch(&o.context, vec![steel_layer::roll(MEMBER.into(), opinion)]),
                &control(),
            )
            .unwrap();
        let local = p
            .opinions
            .iter()
            .find(|v| v.element_id == MEMBER && v.attribute == "steel:member:rollRad")
            .unwrap();
        let expected_local = match expected_local {
            Opinion::Value(n) => Opinion::Value(Value::Number(n)),
            Opinion::Absent => Opinion::Absent,
            Opinion::Block => Opinion::Block,
            Opinion::Remove => Opinion::Remove,
        };
        assert_eq!(local.opinion, expected_local);
        o = a
            .install(
                &o.context,
                &p.token,
                &p.op_id,
                Decision::Accepted,
                &control(),
            )
            .unwrap();
        assert_eq!(
            value(&snapshot(&a, &o.context), MEMBER, "steel:member:rollRad"),
            expected.as_ref()
        );
        let assets = a.export(&o.context, &control()).unwrap();
        assert_eq!(
            assets.iter().find(|a| a.name == "weak.usda").unwrap().bytes,
            weak_before
        );
        let d = openusd::usda::parse(
            std::str::from_utf8(
                &assets
                    .iter()
                    .find(|a| a.name == "authored.usda")
                    .unwrap()
                    .bytes,
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            d.has_spec(
                &openusd::sdf::Path::new(&format!("{}.steel:member:rollRad", path(MEMBER)))
                    .unwrap()
            ),
            spec_exists
        );
    }
}

#[test]
fn foreign_reference_overrides_and_foreign_ancestor_writes_fail_atomically() {
    let mut input = initial();
    let foreign = layer("def Xform \"Source\" { custom double future:value=23 }");
    input.assets.push(asset("foreign.usda", foreign));
    let body = layer(&format!(
        "over \"World\" {{ over \"Steel\" {{ over \"Parts\" {{ def Xform \"PRT_{}\" (references=@foreign.usda@</Source>) {{ custom string bim:id=\"{PLATE}\" }} }} }} }}",
        PLATE.replace('-', "")
    ));
    *input
        .assets
        .iter_mut()
        .find(|a| a.name == "authored.usda")
        .unwrap() = asset("authored.usda", body);
    input.manifest = input.manifest_digest().unwrap();
    let (mut a, o) = open(input);
    let before = a.export(&o.context, &control()).unwrap();
    for change in [
        Change::Label {
            id: PLATE.into(),
            name: "Attempt".into(),
        },
        steel_layer::thickness(PLATE.into(), 10.0),
        Change::Material {
            id: PLATE.into(),
            opinion: MaterialOpinion::Empty,
        },
        Change::Mesh(mesh()),
    ] {
        assert_eq!(
            a.prepare(batch(&o.context, vec![change]), &control())
                .unwrap_err()
                .code,
            ErrorCode::ForeignReadOnly
        );
    }
    assert_eq!(
        a.export(&o.context, &control())
            .unwrap()
            .iter()
            .map(|a| &a.bytes)
            .collect::<Vec<_>>(),
        before.iter().map(|a| &a.bytes).collect::<Vec<_>>()
    );
    // A foreign ancestor also forbids creating a new child in our stronger layer.
    let mut req = initial();
    req.assets.push(asset(
        "foreign.usda",
        layer("over \"World\" { over \"Steel\" {} }"),
    ));
    let root = req
        .assets
        .iter_mut()
        .find(|a| a.name == "root.usda")
        .unwrap();
    *root = asset(
        "root.usda",
        String::from_utf8(root.bytes.clone())
            .unwrap()
            .replace("@weak.usda@]", "@weak.usda@,@foreign.usda@]"),
    );
    req.manifest = req.manifest_digest().unwrap();
    let (mut a, o) = open(req);
    assert_eq!(
        a.prepare(batch(&o.context, elements()), &control())
            .unwrap_err()
            .code,
        ErrorCode::ForeignReadOnly
    );
}

#[test]
fn mismatched_schema_pin_corruption_and_nonfinite_never_change_live_state() {
    let (mut a, o) = populated();
    let before = snapshot(&a, &o.context);
    let mut input = batch(
        &o.context,
        vec![Change::Label {
            id: PLATE.into(),
            name: "after".into(),
        }],
    );
    input.schema.digest = digest(b"wrong schema");
    assert_eq!(
        a.prepare(input, &control()).unwrap_err().code,
        ErrorCode::UnsupportedVersion
    );
    for mm in [
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        0.0,
        -1.0,
        0.0009,
        1_000_000.1,
    ] {
        let code = if !mm.is_finite() {
            ErrorCode::NonFiniteNumber
        } else if mm > 1e6 {
            ErrorCode::LimitExceeded
        } else {
            ErrorCode::InvalidArgument
        };
        assert_eq!(
            a.prepare(
                batch(&o.context, vec![steel_layer::thickness(PLATE.into(), mm)]),
                &control()
            )
            .unwrap_err()
            .code,
            code
        );
        assert_eq!(snapshot(&a, &o.context), before);
    }
    let mut req = initial();
    req.assets[1].bytes.push(0);
    assert_eq!(
        validate_layers(req, schema_identity().unwrap(), &control())
            .unwrap_err()
            .code,
        ErrorCode::IntegrityError
    );
    let mut req = initial();
    req.backend.version = "0.9.0";
    req.manifest = req.manifest_digest().unwrap();
    assert_eq!(
        validate_layers(req, schema_identity().unwrap(), &control())
            .unwrap_err()
            .code,
        ErrorCode::UnsupportedVersion
    );
    let mut req = initial();
    req.assets[1] = asset("authored.usda", layer("def {"));
    req.manifest = req.manifest_digest().unwrap();
    assert!(validate_layers(req, schema_identity().unwrap(), &control()).is_err());
}

#[test]
fn candidate_decision_cancellation_wrong_owner_stale_token_and_generation_gates() {
    let (mut a, o) = open(initial());
    let p = prepare_initial(&mut a, &o.context);
    assert_eq!(
        a.prepare(batch(&o.context, elements()), &control())
            .unwrap_err()
            .code,
        ErrorCode::DependencyConflict
    );
    for decision in [Decision::Accepted, Decision::Unknown] {
        assert_eq!(
            a.discard(&o.context, &p.token, &p.op_id, decision, &control())
                .unwrap_err()
                .code,
            ErrorCode::OutcomeUnknown
        );
    }
    assert_eq!(
        a.install(
            &o.context,
            &p.token,
            &p.op_id,
            Decision::Unknown,
            &control()
        )
        .unwrap_err()
        .code,
        ErrorCode::OutcomeUnknown
    );
    let cancelled = control();
    cancelled.cancellation.cancel();
    assert_eq!(
        a.install(
            &o.context,
            &p.token,
            &p.op_id,
            Decision::Accepted,
            &cancelled
        )
        .unwrap_err()
        .code,
        ErrorCode::OutcomeUnknown
    );
    assert_eq!(snapshot(&a, &o.context).len(), 1);
    let (mut other, other_o) = open(initial());
    assert_eq!(
        other
            .discard(
                &other_o.context,
                &p.token,
                &p.op_id,
                Decision::Undecided,
                &control()
            )
            .unwrap_err()
            .code,
        ErrorCode::StaleWorkspace
    );
    a.discard(
        &o.context,
        &p.token,
        &p.op_id,
        Decision::Rejected,
        &control(),
    )
    .unwrap();
    assert_eq!(
        a.install(
            &o.context,
            &p.token,
            &p.op_id,
            Decision::Accepted,
            &control()
        )
        .unwrap_err()
        .code,
        ErrorCode::StaleWorkspace
    );
    assert_eq!(
        a.prepare(batch(&o.context, elements()), &cancelled)
            .unwrap_err()
            .code,
        ErrorCode::Cancelled
    );
    let p = prepare_initial(&mut a, &o.context);
    let new = a
        .install(
            &o.context,
            &p.token,
            &p.op_id,
            Decision::Accepted,
            &control(),
        )
        .unwrap();
    assert_eq!(new.context.identity().generation, 43);
    let mut req = initial();
    req.identity.generation = u64::MAX;
    req.manifest = req.manifest_digest().unwrap();
    let (mut a, o) = open(req);
    let mut input = batch(&o.context, elements());
    input.resources = resources();
    assert_eq!(
        a.prepare(input, &control()).unwrap_err().code,
        ErrorCode::LimitExceeded
    );
}

#[test]
fn hundred_serialized_changes_invalidate_contexts_and_derive_semantic_groups() {
    let (mut a, mut o) = populated();
    for n in 0..100 {
        let id = format!("0199e7a0-0000-7000-8000-{:012x}", n + 100);
        let mut input = batch(
            &o.context,
            vec![Change::Label {
                id: PLATE.into(),
                name: format!("Plate {n}"),
            }],
        );
        input.op_id = id;
        let p = a.prepare(input, &control()).unwrap();
        assert!(p.writes.contains(&Footprint {
            identity: PLATE.into(),
            group: Group::Label
        }));
        assert!(!p.writes.contains(&Footprint {
            identity: PLATE.into(),
            group: Group::ShapeInputs
        }));
        o = a
            .install(
                &o.context,
                &p.token,
                &p.op_id,
                Decision::Accepted,
                &control(),
            )
            .unwrap();
    }
    assert_eq!(o.context.identity().generation, 143);
    let p = a
        .prepare(
            batch(&o.context, vec![steel_layer::thickness(PLATE.into(), 12.0)]),
            &control(),
        )
        .unwrap();
    assert!(p.reads.contains(&Footprint {
        identity: PLATE.into(),
        group: Group::ShapeInputs
    }));
    assert!(p.writes.contains(&Footprint {
        identity: PLATE.into(),
        group: Group::Derived
    }));
    o = a
        .install(
            &o.context,
            &p.token,
            &p.op_id,
            Decision::Accepted,
            &control(),
        )
        .unwrap();
    // The stale result wrapper is gone; the shared immutable assets (U11) stay.
    assert!(
        !snapshot(&a, &o.context)
            .iter()
            .any(|p| p.path.ends_with("/Geometry") && !p.path.starts_with("/World/Definitions"))
    );
}

#[test]
fn duplicate_keys_wrong_kind_bad_mesh_and_missing_or_forged_definitions_fail() {
    let (mut a, o) = populated();
    let c = Change::Label {
        id: PLATE.into(),
        name: "rename".into(),
    };
    assert_eq!(
        a.prepare(batch(&o.context, vec![c.clone(), c]), &control())
            .unwrap_err()
            .code,
        ErrorCode::MalformedCommand
    );
    assert_eq!(
        a.prepare(
            batch(
                &o.context,
                vec![steel_layer::roll(PLATE.into(), Opinion::Value(0.0))]
            ),
            &control()
        )
        .unwrap_err()
        .code,
        ErrorCode::UnsupportedProperty
    );
    let mut bad = mesh();
    bad.indices[0] = -1;
    assert_eq!(
        a.prepare(batch(&o.context, vec![Change::Mesh(bad)]), &control())
            .unwrap_err()
            .code,
        ErrorCode::InvalidArgument
    );
    let mut bad = mesh();
    bad.points_mm[0][0] = f32::NAN;
    assert_eq!(
        a.prepare(batch(&o.context, vec![Change::Mesh(bad)]), &control())
            .unwrap_err()
            .code,
        ErrorCode::NonFiniteNumber
    );
    assert_eq!(
        a.prepare(
            batch(
                &o.context,
                vec![Change::Material {
                    id: PLATE.into(),
                    opinion: MaterialOpinion::Target(digest(b"missing"))
                }]
            ),
            &control()
        )
        .unwrap_err()
        .code,
        ErrorCode::DanglingRelationship
    );
    let (mut a, o) = open(initial());
    let mut input = batch(&o.context, elements());
    input.resources = resources();
    input.resources[0].digest = digest(b"forged");
    assert_eq!(
        a.prepare(input, &control()).unwrap_err().code,
        ErrorCode::IntegrityError
    );
    let mut req = initial();
    req.owned_layers = BTreeSet::from(["root.usda".into()]);
    req.manifest = req.manifest_digest().unwrap();
    assert_eq!(
        Author::open(req, targets(), None, schema_identity().unwrap(), &control())
            .err()
            .unwrap()
            .code,
        ErrorCode::ForeignReadOnly
    );
}

#[test]
fn material_empty_remove_profile_pin_and_loaded_unknown_schema_preservation() {
    let (mut a, mut o) = populated();
    for opinion in [MaterialOpinion::Empty, MaterialOpinion::Remove] {
        let p = a
            .prepare(
                batch(
                    &o.context,
                    vec![Change::Material {
                        id: PLATE.into(),
                        opinion: opinion.clone(),
                    }],
                ),
                &control(),
            )
            .unwrap();
        let local = p
            .opinions
            .iter()
            .find(|p| p.attribute == "bim:material")
            .unwrap();
        assert_eq!(
            local.opinion,
            if opinion == MaterialOpinion::Empty {
                Opinion::Value(Value::Array(vec![]))
            } else {
                Opinion::Remove
            }
        );
        o = a
            .install(
                &o.context,
                &p.token,
                &p.op_id,
                Decision::Accepted,
                &control(),
            )
            .unwrap();
    }
    let r = Resource::new(rectangle(120.0, 60.0, SectionProperties::default())).unwrap();
    let mut input = batch(
        &o.context,
        vec![steel_layer::profile(MEMBER.into(), r.digest)],
    );
    input.resources = vec![r];
    let p = a.prepare(input, &control()).unwrap();
    assert!(p.reads.contains(&Footprint {
        identity: resources()[0].digest.to_string(),
        group: Group::Relationship
    }));
    o = a
        .install(
            &o.context,
            &p.token,
            &p.op_id,
            Decision::Accepted,
            &control(),
        )
        .unwrap();
    let mut assets = a.export(&o.context, &control()).unwrap();
    let authored = assets
        .iter_mut()
        .find(|a| a.name == "authored.usda")
        .unwrap();
    // A newer schema is inert on load and cannot be silently migrated by editing it.
    let text = String::from_utf8(authored.bytes.clone()).unwrap().replace(
        "bim:schemaVersion = \"0.1.0\"",
        "bim:schemaVersion = \"0.9.0\"",
    );
    *authored = asset("authored.usda", text);
    let (mut a, o) = open(export_request_assets(assets));
    assert_eq!(
        a.prepare(
            batch(
                &o.context,
                vec![Change::Label {
                    id: PLATE.into(),
                    name: "attempt".into()
                }]
            ),
            &control()
        )
        .unwrap_err()
        .code,
        ErrorCode::UnsupportedVersion
    );
}

#[test]
fn validator_rejects_schema_markers_changed_definition_bytes_and_loaded_bad_mesh() {
    let (a, o) = populated();
    let base = a.export(&o.context, &control()).unwrap();
    let mut assets = base.clone();
    let own = assets
        .iter_mut()
        .find(|a| a.name == "authored.usda")
        .unwrap();
    *own = asset(
        "authored.usda",
        String::from_utf8(own.bytes.clone()).unwrap().replace(
            "steel:profile:widthMm = 100.0",
            "steel:profile:widthMm = 101.0",
        ),
    );
    assert_eq!(
        validate_layers(
            export_request_assets(assets.clone()),
            schema_identity().unwrap(),
            &control()
        )
        .unwrap_err()
        .code,
        ErrorCode::IntegrityError
    );
    let mut assets = base.clone();
    // The buffers live in the referenced asset layer (U11/U15): a bad index there is a bad
    // mesh, whatever layer cites it.
    let assets_layer = assets
        .iter_mut()
        .find(|a| a.name == GEOMETRY_ASSET_LAYER)
        .unwrap();
    *assets_layer = asset(
        GEOMETRY_ASSET_LAYER,
        String::from_utf8(assets_layer.bytes.clone())
            .unwrap()
            .replace("[0, 1, 2, 3]", "[0, 1, 2, 999]"),
    );
    assert_eq!(
        validate_layers(
            export_request_assets(assets.clone()),
            schema_identity().unwrap(),
            &control()
        )
        .unwrap_err()
        .code,
        ErrorCode::InvalidArgument
    );
    let mut assets = base;
    let root = assets.iter_mut().find(|a| a.name == "root.usda").unwrap();
    *root = asset(
        "root.usda",
        String::from_utf8(root.bytes.clone()).unwrap().replace(
            &schema_identity().unwrap().digest.to_string(),
            &digest(b"incorrect schema").to_string(),
        ),
    );
    assert_eq!(
        validate_layers(
            request(
                assets,
                &["root.usda", "authored.usda", "derived.usda", "weak.usda"]
            ),
            schema_identity().unwrap(),
            &control()
        )
        .unwrap_err()
        .code,
        ErrorCode::UnsupportedVersion
    );
}

#[test]
fn changed_input_bounds_are_inclusive_and_rejections_keep_the_entire_patch_atomic() {
    let (mut a, mut o) = populated();
    let before = snapshot(&a, &o.context);
    let bad = vec![
        Change::Label {
            id: PLATE.into(),
            name: "would be valid".into(),
        },
        steel_layer::thickness(PLATE.into(), f64::INFINITY),
    ];
    assert_eq!(
        a.prepare(batch(&o.context, bad), &control())
            .unwrap_err()
            .code,
        ErrorCode::NonFiniteNumber
    );
    assert_eq!(snapshot(&a, &o.context), before);
    let p = a
        .prepare(
            batch(
                &o.context,
                vec![steel_layer::thickness(PLATE.into(), 0.001)],
            ),
            &control(),
        )
        .unwrap();
    o = a
        .install(
            &o.context,
            &p.token,
            &p.op_id,
            Decision::Accepted,
            &control(),
        )
        .unwrap();
    let mut bad = mesh();
    // One point above the array ceiling: (MODEL.array_items / 3 + 1) * 3 scalars.
    bad.points_mm = vec![[0.0; 3]; Budgets::MODEL.array_items / 3 + 1];
    assert_eq!(
        a.prepare(batch(&o.context, vec![Change::Mesh(bad)]), &control())
            .unwrap_err()
            .code,
        ErrorCode::LimitExceeded
    );
    let p = a
        .prepare(
            batch(
                &o.context,
                vec![Change::Label {
                    id: PLATE.into(),
                    name: "x".repeat(256),
                }],
            ),
            &control(),
        )
        .unwrap();
    a.discard(
        &o.context,
        &p.token,
        &p.op_id,
        Decision::Undecided,
        &control(),
    )
    .unwrap();
    assert_eq!(
        a.prepare(
            batch(
                &o.context,
                vec![Change::Label {
                    id: PLATE.into(),
                    name: "x".repeat(257)
                }]
            ),
            &control()
        )
        .unwrap_err()
        .code,
        ErrorCode::LimitExceeded
    );
    assert_eq!(
        a.install(
            &o.context,
            &p.token,
            &p.op_id,
            Decision::Accepted,
            &control()
        )
        .unwrap_err()
        .code,
        ErrorCode::StaleWorkspace
    );
}

#[test]
fn a_definition_only_batch_publishes_immutable_definitions_and_an_empty_batch_is_rejected() {
    let (mut a, o) = open(initial());
    assert_eq!(
        a.prepare(batch(&o.context, Vec::new()), &control())
            .unwrap_err()
            .code,
        ErrorCode::InvalidArgument
    );
    let definitions = resources();
    let mut input = batch(&o.context, Vec::new());
    input.resources = definitions.clone();
    let p = a.prepare(input, &control()).unwrap();
    // Two new definitions are written, no element is touched.
    let written: BTreeSet<String> = p.writes.iter().map(|f| f.identity.clone()).collect();
    let expected: BTreeSet<String> = definitions.iter().map(|d| d.digest.to_string()).collect();
    assert_eq!(written, expected);
    assert!(p.opinions.is_empty());
    let o = a
        .install(
            &o.context,
            &p.token,
            &p.op_id,
            Decision::Accepted,
            &control(),
        )
        .unwrap();
    let prims = snapshot(&a, &o.context);
    for d in &definitions {
        let definition = prims
            .iter()
            .find(|p| {
                p.path
                    == (if matches!(d.definition, Definition::Material { .. }) {
                        beamcraft_model::prim::DefinitionCategory::Material
                    } else {
                        beamcraft_model::prim::DefinitionCategory::Profile
                    })
                    .path(d.digest)
            })
            .unwrap();
        let property = |name: &str| {
            definition
                .properties
                .iter()
                .find(|p| p.name == name)
                .and_then(|p| p.value.as_ref())
        };
        assert_eq!(
            property("bim:contentDigest"),
            Some(&Value::Text(d.digest.to_string()))
        );
        assert_eq!(property("bim:units"), Some(&Value::Text("mm".into())));
    }
    // The same definitions again change nothing and write nothing: they are immutable.
    let mut again = batch(&o.context, Vec::new());
    again.resources = definitions;
    let p = a.prepare(again, &control()).unwrap();
    assert!(p.writes.is_empty());
}

fn holed_plate(holes: Vec<Vec<[f64; 3]>>) -> Change {
    Change::Create(Element {
        id: PLATE.into(),
        name: "Holed".into(),
        shape: steel_layer::plate(PlateShape {
            contour_mm: vec![
                [0.0, 0.0, 0.0],
                [1000.0, 0.0, 0.0],
                [1000.0, 500.0, 0.0],
                [0.0, 500.0, 0.0],
            ],
            thickness_mm: 10.0,
            thickness_side: None,
            corners: Vec::new(),
            holes,
            hole_records: Vec::new(),
            cuts: Vec::new(),
            bends: Vec::new(),
        }),
        placement: pose(),
        material: None,
    })
}

#[test]
fn through_hole_polygons_are_authored_as_flat_points_and_counts_and_validated() {
    let square = |x: f64, y: f64| {
        vec![
            [x, y, 0.0],
            [x, y + 100.0, 0.0],
            [x + 100.0, y + 100.0, 0.0],
            [x + 100.0, y, 0.0],
        ]
    };
    let (mut a, o) = open(initial());
    let holes = vec![square(100.0, 100.0), square(400.0, 200.0)];
    let p = a
        .prepare(
            batch(&o.context, vec![holed_plate(holes.clone())]),
            &control(),
        )
        .unwrap();
    let o = a
        .install(
            &o.context,
            &p.token,
            &p.op_id,
            Decision::Accepted,
            &control(),
        )
        .unwrap();
    let prims = snapshot(&a, &o.context);
    let Some(Value::Array(points)) = value(&prims, PLATE, "steel:plate:holePointsMm") else {
        panic!("hole points are missing");
    };
    assert_eq!(points.len(), 8);
    assert_eq!(
        value(&prims, PLATE, "steel:plate:holeVertexCounts"),
        Some(&Value::Array(vec![Value::Int(4), Value::Int(4)]))
    );
    // The exported layers pass the structural validator, so a reader can rely on the shape.
    let layers = a.export(&o.context, &control()).unwrap();
    let mut request = initial();
    request.assets = layers;
    request.manifest = request.manifest_digest().unwrap();
    validate_layers(request, schema_identity().unwrap(), &control()).unwrap();

    // A plate without holes authors neither attribute.
    let (mut b, ob) = open(initial());
    let p = b
        .prepare(
            batch(&ob.context, vec![holed_plate(Vec::new())]),
            &control(),
        )
        .unwrap();
    let ob = b
        .install(
            &ob.context,
            &p.token,
            &p.op_id,
            Decision::Accepted,
            &control(),
        )
        .unwrap();
    assert_eq!(
        value(
            &snapshot(&b, &ob.context),
            PLATE,
            "steel:plate:holePointsMm"
        ),
        None
    );

    // Invalid hole input is refused before anything is written.
    let (mut c, oc) = open(initial());
    let mut bad = |holes: Vec<Vec<[f64; 3]>>| {
        c.prepare(batch(&oc.context, vec![holed_plate(holes)]), &control())
            .map(|_| ())
            .unwrap_err()
            .code
    };
    assert_eq!(
        bad(vec![vec![[1.0, 1.0, 0.0], [2.0, 2.0, 0.0]]]),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        bad(vec![
            square(10.0, 10.0)
                .into_iter()
                .map(|[x, y, _]| [x, y, 1.0])
                .collect()
        ]),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        bad(vec![vec![
            [f64::NAN, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.0, 1.0, 0.0]
        ]]),
        ErrorCode::NonFiniteNumber
    );
    assert_eq!(
        bad(vec![vec![
            [2e9, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.0, 1.0, 0.0]
        ]]),
        ErrorCode::LimitExceeded
    );
    assert_eq!(bad(vec![square(0.0, 0.0); 65]), ErrorCode::LimitExceeded);
}

#[test]
fn corner_treatments_are_authored_as_five_parallel_arrays_and_bounded() {
    use steel::model::command::{CornerTreatment, PlateCorner};
    let treated = |corners: Vec<PlateCorner>| {
        steel_layer::plate(PlateShape {
            contour_mm: vec![
                [0.0, 0.0, 0.0],
                [1000.0, 0.0, 0.0],
                [1000.0, 500.0, 0.0],
                [0.0, 500.0, 0.0],
            ],
            thickness_mm: 10.0,
            thickness_side: None,
            corners,
            holes: Vec::new(),
            hole_records: Vec::new(),
            cuts: Vec::new(),
            bends: Vec::new(),
        })
    };
    let chamfer = PlateCorner {
        vertex: 1,
        treatment: CornerTreatment::Chamfer {
            d1_mm: 100.0,
            d2_mm: 50.0,
        },
    };
    let round = PlateCorner {
        vertex: 3,
        treatment: CornerTreatment::Round { radius_mm: 25.0 },
    };
    let (mut a, o) = open(initial());
    let p = a
        .prepare(
            batch(
                &o.context,
                vec![Change::Create(Element {
                    id: TREATED.into(),
                    name: "Treated plate".into(),
                    shape: treated(vec![chamfer, round]),
                    placement: pose(),
                    material: None,
                })],
            ),
            &control(),
        )
        .unwrap();
    let o = a
        .install(
            &o.context,
            &p.token,
            &p.op_id,
            Decision::Accepted,
            &control(),
        )
        .unwrap();
    let prims = snapshot(&a, &o.context);
    // The five parallel arrays, always together and of equal length; a value its treatment
    // does not use is zero.
    assert_eq!(
        value(&prims, TREATED, "steel:plate:cornerVertex"),
        Some(&Value::Array(vec![Value::Int(1), Value::Int(3)]))
    );
    let kinds = value(&prims, TREATED, "steel:plate:cornerKind").unwrap();
    let Value::Array(kinds) = kinds else {
        panic!("corner kinds are missing");
    };
    fn kind(k: &Value) -> &str {
        match k {
            Value::Text(token) => token.as_str(),
            _ => panic!("a corner kind must be a token"),
        }
    }
    assert_eq!(
        kinds.iter().map(kind).collect::<Vec<_>>(),
        ["chamfer", "round"]
    );
    assert_eq!(
        value(&prims, TREATED, "steel:plate:cornerD1Mm"),
        Some(&Value::Array(vec![
            Value::Number(100.0),
            Value::Number(0.0)
        ]))
    );
    assert_eq!(
        value(&prims, TREATED, "steel:plate:cornerD2Mm"),
        Some(&Value::Array(vec![Value::Number(50.0), Value::Number(0.0)]))
    );
    assert_eq!(
        value(&prims, TREATED, "steel:plate:cornerRadiusMm"),
        Some(&Value::Array(vec![Value::Number(0.0), Value::Number(25.0)]))
    );
    // The exported layers pass the structural validator.
    let layers = a.export(&o.context, &control()).unwrap();
    let mut request = initial();
    request.assets = layers;
    request.manifest = request.manifest_digest().unwrap();
    validate_layers(request, schema_identity().unwrap(), &control()).unwrap();

    // An untreated plate authors none of the five attributes.
    let (mut b, ob) = open(initial());
    let p = b
        .prepare(
            batch(
                &ob.context,
                vec![Change::Create(Element {
                    id: TREATED.into(),
                    name: "Sharp plate".into(),
                    shape: treated(Vec::new()),
                    placement: pose(),
                    material: None,
                })],
            ),
            &control(),
        )
        .unwrap();
    let ob = b
        .install(
            &ob.context,
            &p.token,
            &p.op_id,
            Decision::Accepted,
            &control(),
        )
        .unwrap();
    assert_eq!(
        value(
            &snapshot(&b, &ob.context),
            TREATED,
            "steel:plate:cornerVertex"
        ),
        None
    );

    // Invalid corner input is refused before anything is written.
    let (mut c, oc) = open(initial());
    let mut bad = |corners: Vec<PlateCorner>| {
        c.prepare(
            batch(
                &oc.context,
                vec![Change::Create(Element {
                    id: TREATED.into(),
                    name: "Bad plate".into(),
                    shape: treated(corners),
                    placement: pose(),
                    material: None,
                })],
            ),
            &control(),
        )
        .map(|_| ())
        .unwrap_err()
        .code
    };
    // A vertex that does not exist, one named twice, and unbounded values.
    assert_eq!(
        bad(vec![PlateCorner {
            vertex: 9,
            treatment: CornerTreatment::Round { radius_mm: 10.0 }
        }]),
        ErrorCode::InvalidArgument
    );
    assert_eq!(bad(vec![round, round]), ErrorCode::InvalidArgument);
    assert_eq!(
        bad(vec![PlateCorner {
            vertex: 0,
            treatment: CornerTreatment::Round { radius_mm: 2e9 }
        }]),
        ErrorCode::LimitExceeded
    );
    assert_eq!(
        bad(vec![PlateCorner {
            vertex: 0,
            treatment: CornerTreatment::Round {
                radius_mm: f64::NAN
            }
        }]),
        ErrorCode::NonFiniteNumber
    );
    assert_eq!(
        bad(vec![PlateCorner {
            vertex: 0,
            treatment: CornerTreatment::Round { radius_mm: 0.0 }
        }]),
        ErrorCode::InvalidArgument
    );
}

#[test]
fn bend_records_are_authored_as_seven_parallel_arrays_and_bounded() {
    use beamcraft_model::id::OpId;
    use steel::model::command::BendRecord;
    let bent = |bends: Vec<BendRecord>| {
        steel_layer::plate(PlateShape {
            contour_mm: vec![
                [0.0, 0.0, 0.0],
                [1000.0, 0.0, 0.0],
                [1000.0, 500.0, 0.0],
                [0.0, 500.0, 0.0],
            ],
            thickness_mm: 10.0,
            thickness_side: None,
            corners: Vec::new(),
            bends,
            holes: Vec::new(),
            hole_records: Vec::new(),
            cuts: Vec::new(),
        })
    };
    let fold = BendRecord {
        operation_id: OpId::parse("019a7bf0-0000-7000-8000-0000000000d1").unwrap(),
        spec: BendSpec::Fold {
            a_mm: [0.0, 250.0, 0.0],
            b_mm: [1000.0, 250.0, 0.0],
            radius_mm: 8.0,
            angle_rad: 1.5,
        },
    };
    let roll = BendRecord {
        operation_id: OpId::parse("019a7bf0-0000-7000-8000-0000000000d2").unwrap(),
        spec: BendSpec::Roll {
            a_mm: [0.0, 0.0, 0.0],
            b_mm: [80.0, 0.0, 0.0],
            radius_mm: 54.0,
            radius_b_mm: Some(114.0),
        },
    };
    let (mut a, o) = open(initial());
    let p = a
        .prepare(
            batch(
                &o.context,
                vec![Change::Create(Element {
                    id: BENT.into(),
                    name: "Bent plate".into(),
                    shape: bent(vec![fold, roll]),
                    placement: pose(),
                    material: None,
                })],
            ),
            &control(),
        )
        .unwrap();
    let o = a
        .install(
            &o.context,
            &p.token,
            &p.op_id,
            Decision::Accepted,
            &control(),
        )
        .unwrap();
    let prims = snapshot(&a, &o.context);
    // The seven parallel arrays, always together and of equal length; a fold repeats its
    // radius in the second-radius slot and a roll stores a zero angle.
    assert_eq!(
        value(&prims, BENT, "steel:plate:bendOperationId"),
        Some(&Value::Array(vec![
            Value::Text("019a7bf0-0000-7000-8000-0000000000d1".into()),
            Value::Text("019a7bf0-0000-7000-8000-0000000000d2".into())
        ]))
    );
    let kinds = value(&prims, BENT, "steel:plate:bendKind").unwrap();
    let Value::Array(kinds) = kinds else {
        panic!("bend kinds are missing");
    };
    fn kind(k: &Value) -> &str {
        match k {
            Value::Text(token) => token.as_str(),
            _ => panic!("a bend kind must be a token"),
        }
    }
    assert_eq!(kinds.iter().map(kind).collect::<Vec<_>>(), ["fold", "roll"]);
    assert_eq!(
        value(&prims, BENT, "steel:plate:bendRadiusMm"),
        Some(&Value::Array(vec![Value::Number(8.0), Value::Number(54.0)]))
    );
    assert_eq!(
        value(&prims, BENT, "steel:plate:bendRadiusBMm"),
        Some(&Value::Array(vec![
            Value::Number(8.0),
            Value::Number(114.0)
        ]))
    );
    assert_eq!(
        value(&prims, BENT, "steel:plate:bendAngleRad"),
        Some(&Value::Array(vec![Value::Number(1.5), Value::Number(0.0)]))
    );
    // The exported layers pass the structural validator.
    let layers = a.export(&o.context, &control()).unwrap();
    let mut request = initial();
    request.assets = layers;
    request.manifest = request.manifest_digest().unwrap();
    validate_layers(request, schema_identity().unwrap(), &control()).unwrap();

    // Structural bounds bind before anything is written: the refusals are a separate test.
}

#[test]
fn a_bend_record_refuses_an_out_of_range_angle_or_radius_before_writing() {
    use beamcraft_model::id::OpId;
    use steel::model::command::BendRecord;
    let bent = |bends: Vec<BendRecord>| {
        steel_layer::plate(PlateShape {
            contour_mm: vec![
                [0.0, 0.0, 0.0],
                [1000.0, 0.0, 0.0],
                [1000.0, 500.0, 0.0],
                [0.0, 500.0, 0.0],
            ],
            thickness_mm: 10.0,
            thickness_side: None,
            corners: Vec::new(),
            bends,
            holes: Vec::new(),
            hole_records: Vec::new(),
            cuts: Vec::new(),
        })
    };
    let spec_of = |angle: f64, radius: f64| BendSpec::Fold {
        a_mm: [0.0, 250.0, 0.0],
        b_mm: [1000.0, 250.0, 0.0],
        radius_mm: radius,
        angle_rad: angle,
    };
    let (mut b, ob) = open(initial());
    let refused_record =
        |author: &mut Author, context: &Context, operation: &str, spec: BendSpec| {
            author
                .prepare(
                    batch(
                        context,
                        vec![Change::Create(Element {
                            id: BENT.into(),
                            name: "Bad bend".into(),
                            shape: bent(vec![BendRecord {
                                operation_id: OpId::parse(operation).unwrap(),
                                spec,
                            }]),
                            placement: pose(),
                            material: None,
                        })],
                    ),
                    &control(),
                )
                .err()
                .map(|diagnostic| diagnostic.code)
        };
    assert_eq!(
        refused_record(
            &mut b,
            &ob.context,
            "019a7bf0-0000-7000-8000-0000000000d3",
            spec_of(1.0, 0.0)
        ),
        Some(ErrorCode::InvalidArgument)
    );
    assert_eq!(
        refused_record(
            &mut b,
            &ob.context,
            "019a7bf0-0000-7000-8000-0000000000d4",
            spec_of(0.0, 8.0)
        ),
        Some(ErrorCode::InvalidArgument)
    );
    assert_eq!(
        refused_record(
            &mut b,
            &ob.context,
            "019a7bf0-0000-7000-8000-0000000000d5",
            spec_of(core::f64::consts::PI, 8.0)
        ),
        Some(ErrorCode::InvalidArgument)
    );
    // A cone with equal radii is a cylinder: the stored encoding keeps one radius for a
    // cylinder, so the equal-radius cone is refused before it can wedge its own blank.
    assert_eq!(
        refused_record(
            &mut b,
            &ob.context,
            "019a7bf0-0000-7000-8000-0000000000d6",
            BendSpec::Roll {
                a_mm: [0.0, 0.0, 0.0],
                b_mm: [80.0, 0.0, 0.0],
                radius_mm: 54.0,
                radius_b_mm: Some(54.0),
            }
        ),
        Some(ErrorCode::InvalidArgument)
    );
}

#[test]
fn the_plane_cut_records_are_authored_as_five_parallel_arrays_and_validated() {
    use beamcraft_model::id::OpId;
    use steel::model::command::KeepSide;
    let record = |ordinal: u16, point: [f64; 3], normal: [f64; 3], keep: KeepSide| CutRecord {
        operation_id: OpId::parse("019a7bf0-0000-7000-8000-0000000000c7").unwrap(),
        ordinal,
        point_mm: point,
        normal,
        keep,
        edge: None,
    };
    let cuts = |records: Vec<CutRecord>| {
        steel_layer::plate(PlateShape {
            contour_mm: vec![
                [0.0, 0.0, 0.0],
                [1000.0, 0.0, 0.0],
                [1000.0, 500.0, 0.0],
                [0.0, 500.0, 0.0],
            ],
            thickness_mm: 10.0,
            thickness_side: None,
            corners: Vec::new(),
            holes: Vec::new(),
            hole_records: Vec::new(),
            cuts: records,
            bends: Vec::new(),
        })
    };
    let one = vec![record(
        0,
        [250.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        KeepSide::Negative,
    )];
    let (mut a, o) = open(initial());
    let p = a
        .prepare(
            batch(
                &o.context,
                vec![Change::Create(Element {
                    id: PLATE.into(),
                    name: "Cut".into(),
                    shape: cuts(one.clone()),
                    placement: pose(),
                    material: None,
                })],
            ),
            &control(),
        )
        .unwrap();
    let o = a
        .install(
            &o.context,
            &p.token,
            &p.op_id,
            Decision::Accepted,
            &control(),
        )
        .unwrap();
    let prims = snapshot(&a, &o.context);
    assert_eq!(
        value(&prims, PLATE, "steel:cut:operationId"),
        Some(&Value::Array(vec![Value::Text(
            "019a7bf0-0000-7000-8000-0000000000c7".into()
        )]))
    );
    assert_eq!(
        value(&prims, PLATE, "steel:cut:ordinal"),
        Some(&Value::Array(vec![Value::Int(0)]))
    );
    assert_eq!(
        value(&prims, PLATE, "steel:cut:keep"),
        Some(&Value::Array(vec![Value::Text("negative".into())]))
    );
    // The exported layers pass the structural validator, so a reader can rely on the shape.
    let layers = a.export(&o.context, &control()).unwrap();
    let mut request = initial();
    request.assets = layers;
    request.manifest = request.manifest_digest().unwrap();
    validate_layers(request, schema_identity().unwrap(), &control()).unwrap();

    // A cut on a member is authored the same way.
    let (mut b, ob) = open(initial());
    let mut member_batch = batch(
        &ob.context,
        vec![Change::Create(Element {
            id: MEMBER.into(),
            name: "Cut beam".into(),
            shape: steel_layer::member(MemberShape {
                kind: MemberKind::Beam,
                curved: false,
                axis_mm: vec![[0.0, 0.0, 0.0], [6000.0, 0.0, 0.0]],
                profile: resources()[0].digest,
                roll_rad: None,
                placement: None,
                cuts: vec![record(
                    0,
                    [3000.0, 0.0, 0.0],
                    [1.0, 0.0, 0.0],
                    KeepSide::Negative,
                )],
            }),
            placement: pose(),
            material: None,
        })],
    );
    member_batch.resources = resources();
    let p = b.prepare(member_batch, &control()).unwrap();
    let ob = b
        .install(
            &ob.context,
            &p.token,
            &p.op_id,
            Decision::Accepted,
            &control(),
        )
        .unwrap();
    let prims = snapshot(&b, &ob.context);
    assert!(value(&prims, MEMBER, "steel:cut:pointMm").is_some());
    assert!(value(&prims, MEMBER, "steel:cut:normal").is_some());

    // Invalid or half-authored cuts are refused before anything is written.
    let refuse = |shape: Shape| {
        let (mut c, oc) = open(initial());
        c.prepare(
            batch(
                &oc.context,
                vec![Change::Create(Element {
                    id: PLATE.into(),
                    name: "Bad".into(),
                    shape,
                    placement: pose(),
                    material: None,
                })],
            ),
            &control(),
        )
        .map(|_| ())
        .unwrap_err()
        .code
    };
    // A zero normal is not a plane; finiteness and the coordinate cap come first.
    assert_eq!(
        refuse(cuts(vec![record(
            0,
            [0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0],
            KeepSide::Negative
        )])),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        refuse(cuts(vec![record(
            0,
            [f64::NAN, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            KeepSide::Negative
        )])),
        ErrorCode::NonFiniteNumber
    );
    assert_eq!(
        refuse(cuts(vec![record(
            0,
            [2e9, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            KeepSide::Negative
        )])),
        ErrorCode::LimitExceeded
    );
    // Ordinals are strictly ascending and bounded by the kernel's naming capacity.
    assert_eq!(
        refuse(cuts(vec![
            record(0, [250.0, 0.0, 0.0], [1.0, 0.0, 0.0], KeepSide::Negative),
            record(0, [150.0, 0.0, 0.0], [1.0, 0.0, 0.0], KeepSide::Positive),
        ])),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        refuse(cuts(vec![record(
            1000,
            [250.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            KeepSide::Negative
        )])),
        ErrorCode::LimitExceeded
    );
    // A zero normal never reaches the layer engine either.
    assert_eq!(
        refuse(steel_layer::member(MemberShape {
            kind: MemberKind::Beam,
            curved: false,
            axis_mm: vec![[0.0, 0.0, 0.0], [6000.0, 0.0, 0.0]],
            profile: resources()[0].digest,
            roll_rad: None,
            placement: None,
            cuts: vec![record(
                0,
                [3000.0, 0.0, 0.0],
                [0.0, 0.0, 0.0],
                KeepSide::Negative
            )],
        })),
        ErrorCode::InvalidArgument
    );
}

#[test]
fn a_definition_display_name_is_part_of_the_resource_and_is_checked_before_reuse() {
    let named = Resource::new(Definition::Material {
        density_kg_m3: Some(1000.0),
        grade: None,
        standard: None,
        display_name: Some("Steel".into()),
    })
    .unwrap();
    let unnamed = Resource::new(Definition::Material {
        density_kg_m3: Some(1000.0),
        grade: None,
        standard: None,
        display_name: None,
    })
    .unwrap();
    assert_ne!(named.digest, unnamed.digest);
    let text = String::from_utf8(named.bytes().unwrap()).unwrap();
    assert!(text.contains("displayName = \"Steel\""), "{text}");
    let hex = named.digest.to_string();
    let stage = |metadata: &str| {
        let body = format!(
            "def Xform \"World\" {{ def Scope \"Definitions\" {{ def Scope \"Materials\" {{ def Scope \"MAT_{hex}\" {metadata}{{ \
             custom string bim:schemaVersion = \"0.1.0\"\n custom token bim:units = \"mm\"\n \
             custom token bim:definitionKind = \"material\"\n custom double bim:densityKgM3 = 1000.0\n \
             custom string bim:contentDigest = \"{hex}\" }} }} }} }}"
        );
        request(
            vec![
                asset(
                    "root.usda",
                    "#usda 1.0\n(metersPerUnit=0.001\nupAxis=\"Z\"\nsubLayers=[@authored.usda@,@derived.usda@])\n",
                ),
                asset("authored.usda", layer(&body)),
                asset("derived.usda", layer("")),
            ],
            &["root.usda", "authored.usda", "derived.usda"],
        )
    };
    let prepare = |request: OpenRequest| {
        let (mut a, o) = open(request);
        let mut input = batch(&o.context, Vec::new());
        input.resources = vec![named.clone()];
        a.prepare(input, &control()).map(|p| p.writes.len())
    };
    assert_eq!(prepare(stage("(displayName = \"Steel\")\n")).unwrap(), 0);
    // A changed or removed name no longer matches the pinned content.
    assert!(prepare(stage("(displayName = \"Other\")\n")).is_err());
    assert!(prepare(stage("")).is_err());
}

#[test]
fn an_existing_definition_must_match_the_resource_before_it_is_reused() {
    let resource = Resource::new(Definition::Material {
        density_kg_m3: Some(1000.0),
        grade: None,
        standard: None,
        display_name: None,
    })
    .unwrap();
    let hex = resource.digest.to_string();
    let stage = |density: &str, active: &str| {
        let body = format!(
            "def Xform \"World\" {{ def Scope \"Definitions\" {{ def Scope \"Materials\" {{ def Scope \"MAT_{hex}\" {active}{{ \
             custom string bim:schemaVersion = \"0.1.0\"\n custom token bim:units = \"mm\"\n \
             custom token bim:definitionKind = \"material\"\n {density}\n \
             custom string bim:contentDigest = \"{hex}\" }} }} }} }}"
        );
        request(
            vec![
                asset(
                    "root.usda",
                    "#usda 1.0\n(metersPerUnit=0.001\nupAxis=\"Z\"\nsubLayers=[@authored.usda@,@derived.usda@])\n",
                ),
                asset("authored.usda", layer(&body)),
                asset("derived.usda", layer("")),
            ],
            &["root.usda", "authored.usda", "derived.usda"],
        )
    };
    let prepare = |request: OpenRequest| {
        let (mut a, o) = open(request);
        let mut input = batch(&o.context, Vec::new());
        input.resources = vec![resource.clone()];
        a.prepare(input, &control()).map(|p| p.writes.len())
    };
    // The same content is an immutable no-op.
    assert_eq!(
        prepare(stage("custom double bim:densityKgM3 = 1000.0", "")).unwrap(),
        0
    );
    // A stored density that disagrees with the path digest, a removed density, and a deactivated
    // definition are refused instead of being accepted as a no-op.
    for (density, active) in [
        ("custom double bim:densityKgM3 = 1.0", ""),
        ("", ""),
        ("custom float bim:densityKgM3 = 1000.0", ""),
        (
            "custom double bim:densityKgM3 = 1000.0",
            "(active = false)\n",
        ),
    ] {
        assert!(
            prepare(stage(density, active)).is_err(),
            "{density:?} {active:?}"
        );
    }
}

#[test]
fn replacing_a_mesh_drops_only_the_quantity_record_and_reports_every_removal() {
    let (mut a, o) = populated();
    let with = |quantities| Mesh {
        quantities,
        ..mesh()
    };
    let quantities = StoredQuantities {
        volume_mm3: 5.0e6,
        volume_status: "current".into(),
        mass_kg: Some(39.25),
        mass_status: "current".into(),
        shape_signature: digest(b"shape"),
        mass_signature: digest(b"mass"),
        algorithm: "test/v1".into(),
    };
    let p = a
        .prepare(
            batch(&o.context, vec![Change::Mesh(with(Some(quantities)))]),
            &control(),
        )
        .unwrap();
    let installed = a
        .install(
            &o.context,
            &p.token,
            &p.op_id,
            Decision::Accepted,
            &control(),
        )
        .unwrap();

    // Unknown content that another tool put under the mesh prim (in the element's layer, U15).
    let mut assets = a.export(&installed.context, &control()).unwrap();
    let element = element_layer(PLATE).unwrap();
    let derived = assets.iter_mut().find(|x| x.name == element).unwrap();
    let text = String::from_utf8(derived.bytes.clone()).unwrap();
    let at = text.find("\"Geometry\"").unwrap();
    let brace = at + text[at..].find('{').unwrap() + 1;
    let edited = format!(
        "{}\ncustom double future:note = 5\n{}",
        &text[..brace],
        &text[brace..]
    );
    *derived = asset(&element, edited);
    let (mut b, o) = open(export_request_assets(assets));

    // A replacement without a record removes all seven fields and says so.
    let p = b
        .prepare(
            batch(&o.context, vec![Change::Mesh(with(None))]),
            &control(),
        )
        .unwrap();
    let removed: std::collections::BTreeSet<&str> = p
        .opinions
        .iter()
        .filter(|i| i.opinion == Opinion::Remove)
        .map(|i| i.attribute)
        .collect();
    for name in [
        "bim:volumeMm3",
        "bim:volumeStatus",
        "bim:massStatus",
        "bim:shapeSignature",
        "bim:massSignature",
        "bim:quantityAlgorithm",
        "bim:massKg",
    ] {
        assert!(removed.contains(name), "{name}");
    }
    let layer = p.layers.iter().find(|x| x.name == element).unwrap();
    let text = String::from_utf8(layer.bytes.clone()).unwrap();
    assert!(text.contains("future:note"));
    assert!(!text.contains("bim:volumeMm3") && !text.contains("bim:massKg"));
}

#[test]
fn delete_removes_the_whole_element_in_both_layers_and_nothing_else() {
    let (mut a, o) = populated();
    let before = snapshot(&a, &o.context);
    assert!(
        before
            .iter()
            .any(|p| p.element_id.as_deref() == Some(PLATE))
    );
    let prepared = a
        .prepare(
            batch(&o.context, vec![Change::Delete { id: PLATE.into() }]),
            &control(),
        )
        .unwrap();
    // The footprint is the whole element: every group is written, the lifecycle and the
    // relationships are read.
    let groups = |set: &std::collections::BTreeSet<Footprint>| {
        set.iter()
            .map(|f| (f.identity.clone(), f.group))
            .collect::<std::collections::BTreeSet<_>>()
    };
    assert_eq!(prepared.writes.len(), 7);
    assert!(
        groups(&prepared.writes)
            .iter()
            .all(|(identity, _)| identity == PLATE)
    );
    assert!(prepared.reads.iter().any(|f| f.group == Group::Lifecycle));
    assert!(
        prepared
            .reads
            .iter()
            .any(|f| f.group == Group::Relationship)
    );
    // Every supported field of the element is reported as removed.
    assert!(
        prepared
            .opinions
            .iter()
            .all(|i| i.element_id == PLATE && i.opinion == Opinion::Remove)
    );
    let installed = a
        .install(
            &o.context,
            &prepared.token,
            &prepared.op_id,
            Decision::Accepted,
            &control(),
        )
        .unwrap();
    let after = snapshot(&a, &installed.context);
    assert!(!after.iter().any(|p| p.element_id.as_deref() == Some(PLATE)));
    assert!(!after.iter().any(|p| p.path.starts_with(&path(PLATE))));
    // The other element and the unknown content are exactly as they were.
    let member = |prims: &[Prim]| {
        prims
            .iter()
            .filter(|p| p.element_id.as_deref() == Some(MEMBER))
            .map(|p| Prim {
                sources: Vec::new(),
                ..p.clone()
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(member(&after), member(&before));
    let exported = a.export(&installed.context, &control()).unwrap();
    let authored = exported.iter().find(|a| a.name == "authored.usda").unwrap();
    let parsed = openusd::usda::parse(std::str::from_utf8(&authored.bytes).unwrap()).unwrap();
    assert!(parsed.has_spec(&openusd::sdf::Path::new("/Unknown.future:link").unwrap()));
    assert!(!parsed.has_spec(&openusd::sdf::Path::new(&path(PLATE)).unwrap()));
    let derived = exported.iter().find(|a| a.name == "derived.usda").unwrap();
    let parsed = openusd::usda::parse(std::str::from_utf8(&derived.bytes).unwrap()).unwrap();
    assert!(
        !parsed.has_spec(&openusd::sdf::Path::new(&format!("{}/Geometry", path(PLATE))).unwrap())
    );
    // The element's own derived layer went away with the element (U15).
    let gone = element_layer(PLATE).unwrap();
    assert!(exported.iter().all(|a| a.name != gone));
    assert!(
        !layer_sublayers(&derived.bytes)
            .unwrap()
            .contains(&stack_entry_of(PLATE))
    );
    let request = export_request_assets(exported);
    assert!(validate_layers(request, schema_identity().unwrap(), &control()).is_ok());

    // The element is gone, so a second delete is not found, and a delete cannot share a batch
    // with another change of the same element.
    assert_eq!(
        a.prepare(
            batch(
                &installed.context,
                vec![Change::Delete { id: PLATE.into() }]
            ),
            &control()
        )
        .unwrap_err()
        .code,
        ErrorCode::NotFound
    );
    let (mut b, o) = populated();
    assert_eq!(
        b.prepare(
            batch(
                &o.context,
                vec![
                    Change::Delete { id: MEMBER.into() },
                    Change::Label {
                        id: MEMBER.into(),
                        name: "x".into()
                    }
                ]
            ),
            &control()
        )
        .unwrap_err()
        .code,
        ErrorCode::MalformedCommand
    );
}

#[test]
fn one_pass_open_validated_answers_like_validate_layers_then_open() {
    let (a, o) = populated();
    let schema = schema_identity().unwrap();
    let separate = |input: &OpenRequest| {
        validate_layers(input.clone(), schema, &control())?;
        Reader::default().open(input.clone(), &control())
    };
    // A valid stage: the same composed snapshot.
    let valid = export_request(&a, &o.context);
    let mut reader = Reader::default();
    let (joined, validation) = reader
        .open_validated(valid.clone(), schema, &control())
        .unwrap();
    let alone = separate(&valid).unwrap();
    assert_eq!(
        validation,
        validate_layers(valid.clone(), schema, &control()).unwrap()
    );
    assert_eq!(
        (joined.prim_count, &joined.metadata),
        (alone.prim_count, &alone.metadata)
    );
    let page = |reader: &Reader, context: &Context| {
        reader
            .read(context, None, &control())
            .unwrap()
            .items
            .into_iter()
            .map(|p| p.path)
            .collect::<Vec<_>>()
    };
    let paths = page(&reader, &joined.context);
    // Broken stages: the same code and message, and the live view stays the earlier one.
    let digest_text = schema.digest.to_string();
    let incorrect = digest(b"incorrect schema").to_string();
    // The mesh buffers live in the referenced asset layer (U11/U15).
    for (layer, from, to) in [
        (
            "authored.usda",
            "steel:profile:widthMm = 100.0",
            "steel:profile:widthMm = 101.0",
        ),
        (GEOMETRY_ASSET_LAYER, "[0, 1, 2, 3]", "[0, 1, 2, 999]"),
        ("root.usda", digest_text.as_str(), incorrect.as_str()),
        ("authored.usda", "#usda 1.0", "#usda 9.9"),
    ] {
        let input = tampered(&a, &o.context, layer, from, to);
        let refused = reader
            .open_validated(input.clone(), schema, &control())
            .unwrap_err();
        assert_eq!(refused, separate(&input).unwrap_err(), "{layer}: {from}");
        assert_eq!(page(&reader, &joined.context), paths);
    }
    // A schema pin that is not admitted is refused before anything is parsed, as by the checker.
    let mut unknown = schema;
    unknown.digest = digest(b"another schema");
    assert_eq!(
        reader
            .open_validated(valid.clone(), unknown, &control())
            .unwrap_err(),
        validate_layers(valid, unknown, &control()).unwrap_err()
    );
}

fn prim<'a>(prims: &'a [Prim], path: &str) -> &'a Prim {
    prims.iter().find(|p| p.path == path).unwrap()
}
fn export_request(a: &Author, context: &Context) -> OpenRequest {
    export_request_assets(a.export(context, &control()).unwrap())
}
fn tampered(a: &Author, context: &Context, layer: &str, from: &str, to: &str) -> OpenRequest {
    let mut input = export_request(a, context);
    let asset = input.assets.iter_mut().find(|a| a.name == layer).unwrap();
    let text = String::from_utf8(asset.bytes.clone()).unwrap();
    assert!(text.contains(from), "{from} not found in {text}");
    *asset = self::asset(layer, text.replacen(from, to, 1));
    input.manifest = input.manifest_digest().unwrap();
    input
}

#[test]
fn standard_usd_metadata_kind_display_name_extent_and_flat_normals() {
    let (mut a, o) = populated();
    let all = snapshot(&a, &o.context);
    assert_eq!(prim(&all, "/World").kind.as_deref(), Some("assembly"));
    assert_eq!(prim(&all, "/World/Steel").kind.as_deref(), Some("group"));
    assert_eq!(
        prim(&all, "/World/Steel/Parts").kind.as_deref(),
        Some("group")
    );
    let plate = prim(&all, &path(PLATE));
    assert_eq!(plate.kind.as_deref(), Some("component"));
    assert_eq!(plate.display_name.as_deref(), Some("Plate Ω"));
    let geometry = prim(&all, &format!("{}/Geometry", path(PLATE)));
    assert_eq!(geometry.kind.as_deref(), Some("subcomponent"));
    let v3 = |x: f64, y: f64, z: f64| {
        Value::Array(vec![Value::Number(x), Value::Number(y), Value::Number(z)])
    };
    assert_eq!(
        value_at(geometry, "extent"),
        Some(&Value::Array(vec![
            v3(0.0, 0.0, 0.0),
            v3(1000.0, 500.0, 0.0)
        ]))
    );
    assert_eq!(
        value_at(geometry, "normals"),
        Some(&Value::Array(vec![v3(0.0, 0.0, 1.0)]))
    );

    // A rename changes the display name only: path, identity and the mesh stay.
    let mut input = batch(
        &o.context,
        vec![Change::Label {
            id: PLATE.into(),
            name: "Renamed".into(),
        }],
    );
    input.op_id = "0199e7a0-0000-7000-8000-000000000007".into();
    let p = a.prepare(input, &control()).unwrap();
    let renamed = a
        .install(
            &o.context,
            &p.token,
            &p.op_id,
            Decision::Accepted,
            &control(),
        )
        .unwrap();
    let after = snapshot(&a, &renamed.context);
    let plate = prim(&after, &path(PLATE));
    assert_eq!(plate.display_name.as_deref(), Some("Renamed"));
    assert_eq!(plate.element_id.as_deref(), Some(PLATE));
    assert_eq!(
        prim(&after, &format!("{}/Geometry", path(PLATE))),
        prim(&all, &format!("{}/Geometry", path(PLATE)))
    );
    assert_eq!(
        p.layers.iter().filter(|l| l.name == "derived.usda").count(),
        1
    );
    assert!(
        validate_layers(
            export_request(&a, &renamed.context),
            schema_identity().unwrap(),
            &control()
        )
        .is_ok()
    );
}

#[test]
fn validator_refuses_a_wrong_display_name_kind_extent_or_normal() {
    let (a, o) = populated();
    // The mesh buffers live in the referenced asset layer (U11/U15); the element's own prim
    // stays in the element file.
    let element = element_layer(PLATE).unwrap();
    for (layer, from, to) in [
        (
            "authored.usda",
            "displayName = \"Plate Ω\"",
            "displayName = \"Other\"",
        ),
        ("authored.usda", "kind = \"component\"", "kind = \"group\""),
        (&element, "kind = \"subcomponent\"", "kind = \"component\""),
        (
            GEOMETRY_ASSET_LAYER,
            "(1000.0, 500.0, 0.0)]",
            "(1000.0, 500.0, 1.0)]",
        ),
        (
            GEOMETRY_ASSET_LAYER,
            "[(0.0, 0.0, 1.0)]",
            "[(0.0, 0.0, -1.0)]",
        ),
        (
            GEOMETRY_ASSET_LAYER,
            "interpolation = \"uniform\"",
            "interpolation = \"vertex\"",
        ),
        (
            GEOMETRY_ASSET_LAYER,
            "interpolation = \"uniform\"",
            "doc = \"no interpolation\"",
        ),
    ] {
        let input = tampered(&a, &o.context, layer, from, to);
        assert!(
            validate_layers(input, schema_identity().unwrap(), &control()).is_err(),
            "{from}"
        );
    }
}
fn value_at<'a>(prim: &'a Prim, name: &str) -> Option<&'a Value> {
    prim.properties
        .iter()
        .find(|p| p.name == name)
        .and_then(|p| p.value.as_ref())
}

#[test]
fn a_store_pinned_to_the_previous_mapping_is_refused() {
    let previous = "70fc49a1d81314a6599284532bd2d45c18f77b4318266238cc6923b25c05f28e";
    let pinned = |body: &str| {
        format!(
            "#usda 1.0\n(metersPerUnit=0.001\nupAxis=\"Z\"\ncustomLayerData={{string bimSchemaDigest=\"{previous}\"}})\n{body}\n"
        )
    };
    let mut input = initial();
    for name in ["authored.usda", "derived.usda"] {
        let old = input.assets.iter_mut().find(|a| a.name == name).unwrap();
        let text = String::from_utf8(old.bytes.clone()).unwrap();
        let body = text.split_once(")\n").unwrap().1.to_owned();
        *old = asset(name, pinned(&body));
    }
    input.manifest = input.manifest_digest().unwrap();
    assert_eq!(
        Author::open(
            input,
            targets(),
            None,
            schema_identity().unwrap(),
            &control()
        )
        .err()
        .map(|e| e.code),
        Some(ErrorCode::UnsupportedVersion)
    );
}

const FRAME: &str = "0199e7a0-0000-7000-8000-000000000101";
const OUTER: &str = "0199e7a0-0000-7000-8000-000000000102";
fn assembly(id: &str, name: &str) -> Change {
    Change::Create(Element {
        id: id.into(),
        name: name.into(),
        shape: Shape::Assembly,
        placement: Placement {
            translation_mm: [0.0; 3],
            orientation_xyzw: [0.0, 0.0, 0.0, 1.0],
        },
        material: None,
    })
}
fn part_of(id: &str, assembly: Option<&str>) -> Change {
    Change::PartOf {
        id: id.into(),
        assembly: assembly.map(str::to_owned),
    }
}
fn targets_of(prims: &[Prim], id: &str) -> Option<Vec<String>> {
    prim(prims, &path(id))
        .relationships
        .iter()
        .find(|r| r.name == "bim:partOf")
        .map(|r| r.targets.clone())
}
fn installed(a: &mut Author, o: &Opened, changes: Vec<Change>) -> (Prepared, Opened) {
    let p = a.prepare(batch(&o.context, changes), &control()).unwrap();
    let next = a
        .install(
            &o.context,
            &p.token,
            &p.op_id,
            Decision::Accepted,
            &control(),
        )
        .unwrap();
    (p, next)
}

#[test]
fn assemblies_and_part_of_records_are_authored_on_the_part_and_validated() {
    let (mut a, o) = populated();
    let (p, o) = installed(
        &mut a,
        &o,
        vec![
            assembly(FRAME, "Frame"),
            assembly(OUTER, "Outer"),
            part_of(PLATE, Some(FRAME)),
            part_of(MEMBER, Some(FRAME)),
            part_of(FRAME, Some(OUTER)),
        ],
    );
    let prims = snapshot(&a, &o.context);
    let frame = prim(&prims, &path(FRAME));
    assert_eq!(frame.kind.as_deref(), Some("assembly"));
    assert_eq!(frame.display_name.as_deref(), Some("Frame"));
    assert_eq!(
        value(&prims, FRAME, "bim:elementKind"),
        Some(&Value::Text("assembly".into()))
    );
    // No body, no shape inputs, no material: an assembly is not a part with geometry.
    assert!(
        !prims
            .iter()
            .any(|p| p.path == format!("{}/Geometry", path(FRAME)))
    );
    assert!(value(&prims, FRAME, "steel:plate:thicknessMm").is_none());
    assert_eq!(targets_of(&prims, PLATE), Some(vec![path(FRAME)]));
    assert_eq!(targets_of(&prims, FRAME), Some(vec![path(OUTER)]));
    assert_eq!(targets_of(&prims, OUTER), None);
    // The record lives with its source: the part's relationship group is written, the
    // assembly is only read.
    let plate_writes: BTreeSet<_> = p
        .writes
        .iter()
        .filter(|f| f.identity == PLATE)
        .map(|f| f.group)
        .collect();
    assert_eq!(plate_writes, BTreeSet::from([Group::Relationship]));
    assert!(p.validation.rules.iter().any(|r| r.starts_with("A01-V01")));

    let refused = |a: &mut Author, o: &Opened, changes: Vec<Change>| {
        let digests = |a: &Author| {
            a.export(&o.context, &control())
                .unwrap()
                .iter()
                .map(|l| l.digest)
                .collect::<Vec<_>>()
        };
        let before = digests(a);
        let code = a
            .prepare(batch(&o.context, changes), &control())
            .err()
            .map(|e| e.code);
        assert_eq!(digests(a), before);
        code
    };
    // A cycle of length two (OUTER -> FRAME -> OUTER).
    assert_eq!(
        refused(&mut a, &o, vec![part_of(OUTER, Some(FRAME))]),
        Some(ErrorCode::DependencyConflict)
    );
    // A cycle of length one is the self-link rule.
    assert_eq!(
        refused(&mut a, &o, vec![part_of(OUTER, Some(OUTER))]),
        Some(ErrorCode::InvalidArgument)
    );
    // The target must be an assembly, and it must exist.
    assert_eq!(
        refused(&mut a, &o, vec![part_of(PLATE, Some(MEMBER))]),
        Some(ErrorCode::InvalidArgument)
    );
    assert_eq!(
        refused(
            &mut a,
            &o,
            vec![part_of(PLATE, Some("0199e7a0-0000-7000-8000-0000000001ff"))]
        ),
        Some(ErrorCode::DanglingRelationship)
    );
    // An assembly has no shape and no material, and an identity placement in this slice.
    let unsupported = refused(&mut a, &o, vec![steel_layer::thickness(FRAME.into(), 5.0)]);
    assert_eq!(unsupported, Some(ErrorCode::UnsupportedProperty));
    let mut moved = assembly("0199e7a0-0000-7000-8000-000000000103", "Moved");
    if let Change::Create(e) = &mut moved {
        e.placement.translation_mm = [1.0, 0.0, 0.0];
    }
    assert_eq!(
        refused(&mut a, &o, vec![moved]),
        Some(ErrorCode::UnsupportedProperty)
    );

    // Two targets on one part break the cardinality of loaded content.
    let doubled = tampered(
        &a,
        &o.context,
        "authored.usda",
        &format!("rel bim:partOf = <{}>", path(OUTER)),
        &format!("rel bim:partOf = [<{}>, <{}>]", path(OUTER), path(OUTER)),
    );
    assert_eq!(
        validate_layers(doubled, schema_identity().unwrap(), &control())
            .err()
            .map(|e| e.code),
        Some(ErrorCode::DependencyConflict)
    );

    // Detach authors an explicit empty record; the assembly stays.
    let (_, o) = installed(&mut a, &o, vec![part_of(PLATE, None)]);
    let prims = snapshot(&a, &o.context);
    assert_eq!(targets_of(&prims, PLATE), Some(vec![]));
    assert_eq!(targets_of(&prims, MEMBER), Some(vec![path(FRAME)]));
    assert!(prims.iter().any(|p| p.path == path(FRAME)));
}

#[test]
fn an_assembly_never_gets_a_body_reads_cover_the_chain_and_detach_masks_weaker_records() {
    let (mut a, o) = populated();
    // Create and mesh in one batch: the existing-element kind guard does not apply, the
    // candidate check must.
    let mut body = mesh();
    body.id = FRAME.into();
    let refused = a
        .prepare(
            batch(
                &o.context,
                vec![assembly(FRAME, "Frame"), Change::Mesh(body)],
            ),
            &control(),
        )
        .err()
        .map(|e| e.code);
    assert_eq!(refused, Some(ErrorCode::UnsupportedProperty));

    let (_, o) = installed(
        &mut a,
        &o,
        vec![
            assembly(FRAME, "Frame"),
            assembly(OUTER, "Outer"),
            part_of(FRAME, Some(OUTER)),
        ],
    );
    // Attaching to FRAME reads the whole chain FRAME -> OUTER.
    let p = a
        .prepare(
            batch(&o.context, vec![part_of(PLATE, Some(FRAME))]),
            &control(),
        )
        .unwrap();
    for id in [FRAME, OUTER] {
        for group in [Group::Lifecycle, Group::Relationship] {
            assert!(
                p.reads.contains(&Footprint {
                    identity: id.into(),
                    group
                }),
                "{id} {group:?}"
            );
        }
    }
    a.discard(
        &o.context,
        &p.token,
        &p.op_id,
        Decision::Undecided,
        &control(),
    )
    .unwrap();

    // A weaker owned layer supplies the membership; a detach must still end it.
    let mut weak = export_request(&a, &o.context);
    let text = format!(
        "over \"World\" {{ over \"Steel\" {{ over \"Parts\" {{ over \"PRT_{}\" {{ custom rel bim:partOf = <{}> }} }} }} }}",
        PLATE.replace('-', ""),
        path(FRAME)
    );
    *weak
        .assets
        .iter_mut()
        .find(|l| l.name == "weak.usda")
        .unwrap() = asset("weak.usda", layer(&text));
    weak.manifest = weak.manifest_digest().unwrap();
    let (mut a, o) = open(weak);
    assert_eq!(
        targets_of(&snapshot(&a, &o.context), PLATE),
        Some(vec![path(FRAME)])
    );
    let (_, o) = installed(&mut a, &o, vec![part_of(PLATE, None)]);
    assert_eq!(targets_of(&snapshot(&a, &o.context), PLATE), Some(vec![]));
}

const WELD: &str = "0199e7a0-0000-7000-8000-000000000201";
fn weld(main: &str, secondary: &str) -> Weld {
    Weld {
        connects: [main.into(), secondary.into()],
        weld_type: "fillet".into(),
        size_mm: Some(6.0),
        groove: None,
        location: "workshop".into(),
        side: "both".into(),
        geometry: None,
    }
}
/// A line given by points along the X axis, standing upright.
fn manual(points_mm: Vec<[f64; 3]>) -> WeldPath {
    let legs = vec![[[0.0, -1.0, 0.0], [0.0, 0.0, 1.0]]; points_mm.len() - 1];
    WeldPath {
        source: "manual".into(),
        runs: vec![WeldRun {
            points_mm,
            legs,
            grooves: Vec::new(),
        }],
        all_around: false,
        contour: "none".into(),
    }
}
fn create_weld(id: &str, w: Weld) -> Change {
    Change::Create(Element {
        id: id.into(),
        name: "W1".into(),
        shape: steel_layer::weld(w),
        placement: Placement {
            translation_mm: [0.0; 3],
            orientation_xyzw: [0.0, 0.0, 0.0, 1.0],
        },
        material: None,
    })
}
fn refused_code(a: &mut Author, o: &Opened, changes: Vec<Change>) -> Option<ErrorCode> {
    let digests = |a: &Author| {
        a.export(&o.context, &control())
            .unwrap()
            .iter()
            .map(|l| l.digest)
            .collect::<Vec<_>>()
    };
    let before = digests(a);
    let code = a
        .prepare(batch(&o.context, changes), &control())
        .err()
        .map(|e| e.code);
    assert_eq!(digests(a), before);
    code
}

#[test]
fn a_weld_authors_its_properties_and_connects_record_and_writes_only_itself() {
    let (mut a, o) = populated();
    let (p, o) = installed(&mut a, &o, vec![create_weld(WELD, weld(PLATE, MEMBER))]);
    let prims = snapshot(&a, &o.context);
    let w = prim(&prims, &path(WELD));
    assert_eq!(w.kind.as_deref(), Some("component"));
    assert_eq!(
        value(&prims, WELD, "bim:elementKind"),
        Some(&Value::Text("connection".into()))
    );
    for (name, token) in [
        ("steel:weld:type", "fillet"),
        ("steel:weld:location", "workshop"),
        ("steel:weld:side", "both"),
    ] {
        assert_eq!(value(&prims, WELD, name), Some(&Value::Text(token.into())));
    }
    assert_eq!(
        value(&prims, WELD, "steel:weld:sizeMm"),
        Some(&Value::Number(6.0))
    );
    // The record lives with the weld, in order: main part first.
    let connects = w
        .relationships
        .iter()
        .find(|r| r.name == "bim:connects")
        .map(|r| r.targets.clone());
    assert_eq!(connects, Some(vec![path(PLATE), path(MEMBER)]));
    // No body: a weld is not solid geometry in this slice.
    assert!(
        !prims
            .iter()
            .any(|p| p.path == format!("{}/Geometry", path(WELD)))
    );
    // Only the weld is written; both parts are read (existence and kind).
    assert!(p.writes.iter().all(|f| f.identity == WELD));
    for part in [PLATE, MEMBER] {
        assert!(p.reads.contains(&Footprint {
            identity: part.into(),
            group: Group::Lifecycle,
        }));
    }
    assert!(p.validation.rules.iter().any(|r| r.starts_with("A06-V01")));
    // Every authored weld field is reported.
    for name in [
        "steel:weld:type",
        "steel:weld:sizeMm",
        "steel:weld:location",
        "steel:weld:side",
        "bim:connects",
    ] {
        assert!(
            p.opinions
                .iter()
                .any(|i| i.element_id == WELD && i.attribute == name),
            "{name}"
        );
    }

    // A weld can be renamed; its shape, placement and membership are not edits of this slice.
    let (_, o) = installed(
        &mut a,
        &o,
        vec![Change::Label {
            id: WELD.into(),
            name: "W2".into(),
        }],
    );
    for change in [
        steel_layer::thickness(WELD.into(), 5.0),
        Change::Placement {
            id: WELD.into(),
            placement: Placement {
                translation_mm: [1.0, 0.0, 0.0],
                orientation_xyzw: [0.0, 0.0, 0.0, 1.0],
            },
        },
        Change::PartOf {
            id: WELD.into(),
            assembly: None,
        },
    ] {
        assert_eq!(
            refused_code(&mut a, &o, vec![change]),
            Some(ErrorCode::UnsupportedProperty)
        );
    }

    // A welded part cannot be deleted while the weld connects it (DV-REL-009); the weld itself
    // can, and then the part can.
    let index = a.element_index(&o.context, &control()).unwrap();
    let plate = index::ElementId::parse(PLATE).unwrap();
    assert_eq!(
        a.check_delete(&index, &plate, &control())
            .err()
            .map(|e| e.code),
        Some(ErrorCode::DependencyConflict)
    );
    // A weld has element links, so it is not copied incompletely (DV-REL-011).
    let fresh = index::ElementId::parse("0199e7a0-0000-7000-8000-0000000002ff").unwrap();
    assert_eq!(
        index
            .copy_plan(&index::ElementId::parse(WELD).unwrap(), &fresh)
            .err()
            .map(|e| e.code),
        Some(ErrorCode::DependencyConflict)
    );
    // The welded part itself copies: the incoming record stays on the original.
    assert!(index.copy_plan(&plate, &fresh).is_ok());
    let (_, o) = installed(&mut a, &o, vec![Change::Delete { id: WELD.into() }]);
    let index = a.element_index(&o.context, &control()).unwrap();
    a.check_delete(&index, &plate, &control()).unwrap();
}

#[test]
fn wrong_weld_inputs_targets_and_loaded_records_are_refused() {
    let (mut a, o) = populated();
    let (_, o) = installed(&mut a, &o, vec![assembly(FRAME, "Frame")]);
    let with = |f: &dyn Fn(&mut Weld)| {
        let mut w = weld(PLATE, MEMBER);
        f(&mut w);
        vec![create_weld(WELD, w)]
    };
    let cases: Vec<(Vec<Change>, ErrorCode)> = vec![
        (
            with(&|w| w.connects[1] = PLATE.into()),
            ErrorCode::InvalidArgument,
        ),
        (
            with(&|w| w.connects[0] = WELD.into()),
            ErrorCode::InvalidArgument,
        ),
        (
            with(&|w| w.connects[1] = "0199e7a0-0000-7000-8000-0000000002fe".into()),
            ErrorCode::DanglingRelationship,
        ),
        (
            with(&|w| w.connects[1] = FRAME.into()),
            ErrorCode::UnsupportedProperty,
        ),
        (
            with(&|w| w.connects[1] = "not-a-uuid".into()),
            ErrorCode::InvalidId,
        ),
        (
            with(&|w| w.weld_type = "plug".into()),
            ErrorCode::UnsupportedProperty,
        ),
        // A groove weld needs its groove and a fillet weld has none.
        (
            with(&|w| w.weld_type = "square".into()),
            ErrorCode::InvalidArgument,
        ),
        (
            with(&|w| {
                w.groove = Some(GrooveRecord {
                    gap_mm: 4.0,
                    root_face_mm: 0.0,
                    angle_rad: 0.0,
                    radius_mm: 0.0,
                    prepare: true,
                })
            }),
            ErrorCode::InvalidArgument,
        ),
        (
            with(&|w| w.side = "left".into()),
            ErrorCode::InvalidArgument,
        ),
        (
            with(&|w| w.location = "".into()),
            ErrorCode::InvalidArgument,
        ),
        (with(&|w| w.size_mm = Some(0.0)), ErrorCode::InvalidArgument),
        (
            with(&|w| w.size_mm = Some(1000.5)),
            ErrorCode::LimitExceeded,
        ),
        (
            with(&|w| w.size_mm = Some(f64::NAN)),
            ErrorCode::NonFiniteNumber,
        ),
    ];
    for (changes, code) in cases {
        assert_eq!(
            refused_code(&mut a, &o, changes.clone()),
            Some(code),
            "{changes:?}"
        );
    }
    // A weld has no material and no body; its placement is the identity.
    let mut placed = create_weld(WELD, weld(PLATE, MEMBER));
    if let Change::Create(e) = &mut placed {
        e.placement.translation_mm = [0.0, 0.0, 1.0];
    }
    assert_eq!(
        refused_code(&mut a, &o, vec![placed]),
        Some(ErrorCode::UnsupportedProperty)
    );
    let mut body = mesh();
    body.id = WELD.into();
    assert_eq!(
        refused_code(
            &mut a,
            &o,
            vec![create_weld(WELD, weld(PLATE, MEMBER)), Change::Mesh(body)]
        ),
        Some(ErrorCode::UnsupportedProperty)
    );

    // Loaded content: one target breaks the cardinality, and a connects record on a part is
    // outside the vocabulary.
    let (_, o) = installed(&mut a, &o, vec![create_weld(WELD, weld(PLATE, MEMBER))]);
    let from = format!("rel bim:connects = [<{}>, <{}>]", path(PLATE), path(MEMBER));
    for (to, code) in [
        (
            format!("rel bim:connects = <{}>", path(PLATE)),
            ErrorCode::DependencyConflict,
        ),
        (
            format!("rel bim:connects = [<{}>, <{}>]", path(PLATE), path(PLATE)),
            ErrorCode::InvalidArgument,
        ),
        (
            format!("rel bim:connects = [<{}>, <{}>]", path(PLATE), path(FRAME)),
            ErrorCode::UnsupportedProperty,
        ),
    ] {
        let input = tampered(&a, &o.context, "authored.usda", &from, &to);
        assert_eq!(
            validate_layers(input, schema_identity().unwrap(), &control())
                .err()
                .map(|e| e.code),
            Some(code),
            "{to}"
        );
    }
    let input = tampered(
        &a,
        &o.context,
        "authored.usda",
        "token steel:weld:side = \"both\"",
        "token steel:weld:side = \"left\"",
    );
    assert_eq!(
        validate_layers(input, schema_identity().unwrap(), &control())
            .err()
            .map(|e| e.code),
        Some(ErrorCode::InvalidArgument)
    );
}

#[test]
fn a_path_weld_authors_its_geometry_and_carries_a_derived_solid() {
    let (mut a, o) = populated();
    let mut w = weld(PLATE, MEMBER);
    w.geometry = Some(WeldPath {
        all_around: true,
        contour: "concave".into(),
        ..manual(vec![[0.0; 3], [100.0, 0.0, 0.0]])
    });
    // The derived solid is authored in the same batch as the weld, as every create does.
    let mut body = mesh();
    body.id = WELD.into();
    let (_, o) = installed(&mut a, &o, vec![create_weld(WELD, w), Change::Mesh(body)]);
    let prims = snapshot(&a, &o.context);
    assert_eq!(
        value(&prims, WELD, "steel:weld:allAround"),
        Some(&Value::Text("true".into()))
    );
    assert_eq!(
        value(&prims, WELD, "steel:weld:contour"),
        Some(&Value::Text("concave".into()))
    );
    match value(&prims, WELD, "steel:weld:pathMm") {
        Some(Value::Array(points)) => {
            assert_eq!(points.len(), 2);
        }
        other => panic!("pathMm is not a point array: {other:?}"),
    }
    assert!(
        snapshot(&a, &o.context)
            .iter()
            .any(|p| p.path == format!("{}/Geometry", path(WELD)))
    );

    // Refusals, against a fresh state so no identity is taken: bad paths and a contour token,
    // symbol data without a path, and a mesh under a weld without one.
    let (mut a, o) = populated();
    let with = |f: &dyn Fn(&mut Weld)| {
        let mut w = weld(PLATE, MEMBER);
        f(&mut w);
        vec![create_weld(WELD, w)]
    };
    let path_of = manual;
    let cases: Vec<(Vec<Change>, ErrorCode)> = vec![
        (
            with(&|w| w.geometry = Some(path_of(vec![[0.0; 3]]))),
            ErrorCode::InvalidArgument,
        ),
        (
            with(&|w| w.geometry = Some(path_of(vec![[0.0; 3], [0.0, 0.0, 0.0]]))),
            ErrorCode::InvalidArgument,
        ),
        (
            with(&|w| w.geometry = Some(path_of(vec![[0.0; 3], [f64::NAN, 0.0, 0.0]]))),
            ErrorCode::NonFiniteNumber,
        ),
        (
            with(&|w| w.geometry = Some(path_of(vec![[2.0e10, 0.0, 0.0], [0.0; 3]]))),
            ErrorCode::LimitExceeded,
        ),
        (
            with(&|w| {
                let mut g = path_of(vec![[0.0; 3], [100.0, 0.0, 0.0]]);
                g.contour = "round".into();
                w.geometry = Some(g);
            }),
            ErrorCode::InvalidArgument,
        ),
        (
            with(&|w| {
                let mut g = path_of(vec![[0.0; 3], [100.0, 0.0, 0.0]]);
                g.runs.clear();
                w.geometry = Some(g);
            }),
            ErrorCode::InvalidArgument,
        ),
        (
            with(&|w| {
                let mut g = path_of(vec![[0.0; 3], [100.0, 0.0, 0.0]]);
                g.runs[0].legs.clear();
                w.geometry = Some(g);
            }),
            ErrorCode::InvalidArgument,
        ),
        (with(&|_w| ()), ErrorCode::UnsupportedProperty), // a mesh under this plain weld, added below
    ];
    // The last case pairs the plain weld with a mesh change (no path, so no body).
    for (i, (changes, code)) in cases.iter().enumerate() {
        let changes = if i + 1 == cases.len() {
            let mut body = mesh();
            body.id = WELD.into();
            let mut changes = changes.clone();
            changes.push(Change::Mesh(body));
            changes
        } else {
            changes.clone()
        };
        assert_eq!(refused_code(&mut a, &o, changes), Some(*code), "case {i}");
    }
}

#[test]
fn a_weld_edit_replaces_the_line_and_drops_a_solid_that_is_not_written_again() {
    let (mut a, o) = populated();
    let mut body = mesh();
    body.id = WELD.into();
    let lined = Weld {
        geometry: Some(manual(vec![[0.0; 3], [100.0, 0.0, 0.0]])),
        ..weld(PLATE, MEMBER)
    };
    let (_, o) = installed(
        &mut a,
        &o,
        vec![create_weld(WELD, lined), Change::Mesh(body.clone())],
    );
    // Two runs of a groove weld, with a new solid in the same batch.
    let run = |y: f64| WeldRun {
        points_mm: vec![[0.0, y, 0.0], [50.0, y, 0.0]],
        legs: vec![[[0.0, 1.0, 0.0], [0.0, 0.0, -1.0]]],
        grooves: vec![WeldGroove {
            depth_mm: 6.0,
            root_face_mm: 0.0,
            root_start_mm: -2.0,
        }],
    };
    let mut butt = Weld {
        weld_type: "square".into(),
        groove: Some(GrooveRecord {
            gap_mm: 4.0,
            root_face_mm: 0.0,
            angle_rad: 0.0,
            radius_mm: 0.0,
            prepare: true,
        }),
        geometry: Some(WeldPath {
            source: "contact".into(),
            runs: vec![run(0.0), run(9.0)],
            all_around: false,
            contour: "none".into(),
        }),
        ..weld(PLATE, MEMBER)
    };
    let solid = format!("{}/Geometry", path(WELD));
    let (p, o) = installed(
        &mut a,
        &o,
        vec![
            steel_layer::replace_weld(WELD.into(), butt.clone()),
            Change::Mesh(body.clone()),
        ],
    );
    // Beside the shared body asset only the weld is written.
    assert!(
        p.writes
            .iter()
            .all(|f| f.identity == WELD || f.group == Group::Derived)
    );
    let prims = snapshot(&a, &o.context);
    assert_eq!(
        value(&prims, WELD, "steel:weld:pathCounts"),
        Some(&Value::Array(vec![Value::Int(2), Value::Int(2)]))
    );
    assert_eq!(
        value(&prims, WELD, "steel:weld:gapMm"),
        Some(&Value::Number(4.0))
    );
    assert!(prims.iter().any(|p| p.path == solid));
    // Counts that do not divide the points are a damaged record.
    let input = tampered(
        &a,
        &o.context,
        "authored.usda",
        "int[] steel:weld:pathCounts = [2, 2]",
        "int[] steel:weld:pathCounts = [2, 3]",
    );
    assert_eq!(
        validate_layers(input, schema_identity().unwrap(), &control())
            .err()
            .map(|e| e.code),
        Some(ErrorCode::InvalidArgument)
    );
    // Without its size the weld would be full penetration, which its own token denies.
    let input = tampered(
        &a,
        &o.context,
        "authored.usda",
        "token steel:weld:penetration = \"partial\"",
        "token steel:weld:penetration = \"full\"",
    );
    assert_eq!(
        validate_layers(input, schema_identity().unwrap(), &control())
            .err()
            .map(|e| e.code),
        Some(ErrorCode::InvalidArgument)
    );
    // The parts came apart: the link stays, the line and the solid go.
    if let Some(geometry) = &mut butt.geometry {
        geometry.runs.clear();
    }
    let (_, o) = installed(
        &mut a,
        &o,
        vec![steel_layer::replace_weld(WELD.into(), butt.clone())],
    );
    let prims = snapshot(&a, &o.context);
    assert_eq!(value(&prims, WELD, "steel:weld:pathMm"), None);
    assert_eq!(
        value(&prims, WELD, "steel:weld:pathSource"),
        Some(&Value::Text("contact".into()))
    );
    assert!(!prims.iter().any(|p| p.path == solid));
    // A solid under a weld that has no line now is refused.
    let changes = vec![
        steel_layer::replace_weld(WELD.into(), butt),
        Change::Mesh(body),
    ];
    assert!(refused_code(&mut a, &o, changes).is_some());
}

const BOLT: &str = "0199e7a0-0000-7000-8000-000000000301";
fn bolt(main: &str, secondary: &str) -> Bolt {
    Bolt {
        connects: [main.into(), secondary.into()],
        diameter_mm: 16.0,
        count: 4,
        pitch_mm: 80.0,
        origin_mm: [100.0, 250.0, 5.0],
        direction_mm: [1.0, 0.0, 0.0],
    }
}
fn create_bolt(id: &str, b: Bolt) -> Change {
    Change::Create(Element {
        id: id.into(),
        name: "B1".into(),
        shape: steel_layer::bolt(b),
        placement: Placement {
            translation_mm: [0.0; 3],
            orientation_xyzw: [0.0, 0.0, 0.0, 1.0],
        },
        material: None,
    })
}

#[test]
fn a_bolt_group_authors_its_properties_and_connects_record_and_writes_only_itself() {
    let (mut a, o) = populated();
    let (p, o) = installed(&mut a, &o, vec![create_bolt(BOLT, bolt(PLATE, MEMBER))]);
    let prims = snapshot(&a, &o.context);
    let b = prim(&prims, &path(BOLT));
    assert_eq!(b.kind.as_deref(), Some("component"));
    assert_eq!(
        value(&prims, BOLT, "bim:elementKind"),
        Some(&Value::Text("connection".into()))
    );
    assert_eq!(
        value(&prims, BOLT, "steel:bolt:diameterMm"),
        Some(&Value::Number(16.0))
    );
    assert_eq!(
        value(&prims, BOLT, "steel:bolt:count"),
        Some(&Value::Int(4))
    );
    assert_eq!(
        value(&prims, BOLT, "steel:bolt:pitchMm"),
        Some(&Value::Number(80.0))
    );
    assert_eq!(
        value(&prims, BOLT, "steel:bolt:originMm"),
        Some(&Value::Array(vec![
            Value::Number(100.0),
            Value::Number(250.0),
            Value::Number(5.0)
        ]))
    );
    assert_eq!(
        value(&prims, BOLT, "steel:bolt:directionMm"),
        Some(&Value::Array(vec![
            Value::Number(1.0),
            Value::Number(0.0),
            Value::Number(0.0)
        ]))
    );
    // The record lives with the group, in order: main part first.
    let connects = b
        .relationships
        .iter()
        .find(|r| r.name == "bim:connects")
        .map(|r| r.targets.clone());
    assert_eq!(connects, Some(vec![path(PLATE), path(MEMBER)]));
    // No body: a bolt group is an annotation in this slice.
    assert!(
        !prims
            .iter()
            .any(|p| p.path == format!("{}/Geometry", path(BOLT)))
    );
    // Only the group is written; both parts are read (existence and kind).
    assert!(p.writes.iter().all(|f| f.identity == BOLT));
    for part in [PLATE, MEMBER] {
        assert!(p.reads.contains(&Footprint {
            identity: part.into(),
            group: Group::Lifecycle,
        }));
    }
    assert!(p.validation.rules.iter().any(|r| r.starts_with("A05-V01")));
    // Every authored bolt field is reported.
    for name in [
        "steel:bolt:diameterMm",
        "steel:bolt:count",
        "steel:bolt:pitchMm",
        "steel:bolt:originMm",
        "steel:bolt:directionMm",
        "bim:connects",
    ] {
        assert!(
            p.opinions
                .iter()
                .any(|i| i.element_id == BOLT && i.attribute == name),
            "{name}"
        );
    }

    // A bolted part cannot be deleted while the group connects it (DV-REL-009); the group
    // itself can, and then the part can. A group has links, so it is not copied (DV-REL-011).
    let index = a.element_index(&o.context, &control()).unwrap();
    let plate = index::ElementId::parse(PLATE).unwrap();
    assert_eq!(
        a.check_delete(&index, &plate, &control())
            .err()
            .map(|e| e.code),
        Some(ErrorCode::DependencyConflict)
    );
    let fresh = index::ElementId::parse("0199e7a0-0000-7000-8000-0000000003ff").unwrap();
    assert_eq!(
        index
            .copy_plan(&index::ElementId::parse(BOLT).unwrap(), &fresh)
            .err()
            .map(|e| e.code),
        Some(ErrorCode::DependencyConflict)
    );
    assert!(index.copy_plan(&plate, &fresh).is_ok());
    let (_, o) = installed(&mut a, &o, vec![Change::Delete { id: BOLT.into() }]);
    let index = a.element_index(&o.context, &control()).unwrap();
    a.check_delete(&index, &plate, &control()).unwrap();
}

#[test]
fn wrong_bolt_inputs_targets_and_loaded_records_are_refused() {
    let (mut a, o) = populated();
    let (_, o) = installed(&mut a, &o, vec![assembly(FRAME, "Frame")]);
    let with = |f: &dyn Fn(&mut Bolt)| {
        let mut b = bolt(PLATE, MEMBER);
        f(&mut b);
        vec![create_bolt(BOLT, b)]
    };
    let cases: Vec<(Vec<Change>, ErrorCode)> = vec![
        (
            with(&|b| b.connects[1] = PLATE.into()),
            ErrorCode::InvalidArgument,
        ),
        (
            with(&|b| b.connects[0] = BOLT.into()),
            ErrorCode::InvalidArgument,
        ),
        (
            with(&|b| b.connects[1] = FRAME.into()),
            ErrorCode::UnsupportedProperty,
        ),
        (
            with(&|b| b.connects[1] = "not-a-uuid".into()),
            ErrorCode::InvalidId,
        ),
        (with(&|b| b.diameter_mm = 0.0), ErrorCode::InvalidArgument),
        (with(&|b| b.diameter_mm = 1000.5), ErrorCode::LimitExceeded),
        (
            with(&|b| b.diameter_mm = f64::NAN),
            ErrorCode::NonFiniteNumber,
        ),
        (with(&|b| b.count = 0), ErrorCode::InvalidArgument),
        (with(&|b| b.count = 513), ErrorCode::InvalidArgument),
        (with(&|b| b.pitch_mm = 0.0), ErrorCode::InvalidArgument),
        (with(&|b| b.pitch_mm = 1e12), ErrorCode::LimitExceeded),
        (
            with(&|b| b.origin_mm = [1e10, 0.0, 0.0]),
            ErrorCode::LimitExceeded,
        ),
        (
            with(&|b| b.direction_mm = [2.0, 0.0, 0.0]),
            ErrorCode::InvalidArgument,
        ),
    ];
    for (changes, code) in cases {
        assert_eq!(
            refused_code(&mut a, &o, changes.clone()),
            Some(code),
            "{changes:?}"
        );
    }
    // A group has no material and no body; its placement is the identity.
    let mut placed = create_bolt(BOLT, bolt(PLATE, MEMBER));
    if let Change::Create(e) = &mut placed {
        e.placement.translation_mm = [0.0, 0.0, 1.0];
    }
    assert_eq!(
        refused_code(&mut a, &o, vec![placed]),
        Some(ErrorCode::UnsupportedProperty)
    );
    let mut body = mesh();
    body.id = BOLT.into();
    assert_eq!(
        refused_code(
            &mut a,
            &o,
            vec![create_bolt(BOLT, bolt(PLATE, MEMBER)), Change::Mesh(body)]
        ),
        Some(ErrorCode::UnsupportedProperty)
    );

    // Loaded content: one target breaks the cardinality, a count outside the range and a
    // connection with both property sets are refused, never guessed.
    let (_, o) = installed(&mut a, &o, vec![create_bolt(BOLT, bolt(PLATE, MEMBER))]);
    let from = format!("rel bim:connects = [<{}>, <{}>]", path(PLATE), path(MEMBER));
    for (to, code) in [
        (
            format!("rel bim:connects = <{}>", path(PLATE)),
            ErrorCode::DependencyConflict,
        ),
        (
            format!("rel bim:connects = [<{}>, <{}>]", path(PLATE), path(PLATE)),
            ErrorCode::InvalidArgument,
        ),
    ] {
        let input = tampered(&a, &o.context, "authored.usda", &from, &to);
        assert_eq!(
            validate_layers(input, schema_identity().unwrap(), &control())
                .err()
                .map(|e| e.code),
            Some(code),
            "{to}"
        );
    }
    let input = tampered(
        &a,
        &o.context,
        "authored.usda",
        "int steel:bolt:count = 4",
        "int steel:bolt:count = 513",
    );
    assert_eq!(
        validate_layers(input, schema_identity().unwrap(), &control())
            .err()
            .map(|e| e.code),
        Some(ErrorCode::InvalidArgument)
    );
    let input = tampered(
        &a,
        &o.context,
        "authored.usda",
        "int steel:bolt:count = 4",
        "int steel:bolt:count = 4\ncustom double steel:weld:sizeMm = 5",
    );
    assert_eq!(
        validate_layers(input, schema_identity().unwrap(), &control())
            .err()
            .map(|e| e.code),
        Some(ErrorCode::InvalidArgument)
    );
}

#[test]
fn section_profiles_round_trip_and_tampering_is_refused() {
    use steel::model::section::{CustomSection, ParametricSection, SectionFamily, SectionShape};
    let (mut a, mut o) = populated();
    let i_shape = Resource::new(steel_layer::section(
        SectionShape::Parametric(
            ParametricSection::new(SectionFamily::IShape, vec![300.0, 150.0, 7.0, 10.0, 15.0])
                .unwrap(),
        ),
        SectionProperties {
            designation: Some("EX-I300".into()),
            ..SectionProperties::default()
        },
    ))
    .unwrap();
    let custom = Resource::new(steel_layer::section(
        SectionShape::Custom(CustomSection {
            outer: vec![[-50.0, -50.0], [50.0, -50.0], [50.0, 50.0], [-50.0, 50.0]],
            cavities: vec![vec![
                [-10.0, -10.0],
                [-10.0, 10.0],
                [10.0, 10.0],
                [10.0, -10.0],
            ]],
        }),
        SectionProperties::default(),
    ))
    .unwrap();
    // The member ends linked to the custom outline; only linked definitions are validated.
    for r in [i_shape, custom] {
        let mut input = batch(
            &o.context,
            vec![steel_layer::profile(MEMBER.into(), r.digest)],
        );
        input.resources = vec![r];
        let p = a.prepare(input, &control()).unwrap();
        o = a
            .install(
                &o.context,
                &p.token,
                &p.op_id,
                Decision::Accepted,
                &control(),
            )
            .unwrap();
    }
    let base = a.export(&o.context, &control()).unwrap();
    let owned = ["root.usda", "authored.usda", "derived.usda", "weak.usda"];
    let text = |assets: &[Asset]| {
        String::from_utf8(
            assets
                .iter()
                .find(|a| a.name == "authored.usda")
                .unwrap()
                .bytes
                .clone(),
        )
        .unwrap()
    };
    let authored = text(&base);
    for needle in [
        "bim:definitionKind = \"i_shape\"",
        "steel:profile:twMm = 7.0",
        "bim:definitionKind = \"custom\"",
        "steel:profile:cavityVertexCounts = [4]",
    ] {
        assert!(authored.contains(needle), "{needle}");
    }
    validate_layers(
        request(base.clone(), &owned),
        schema_identity().unwrap(),
        &control(),
    )
    .unwrap();
    let tampered = |from: &str, to: &str| {
        let mut assets = base.clone();
        let own = assets
            .iter_mut()
            .find(|a| a.name == "authored.usda")
            .unwrap();
        let changed = text(&base).replace(from, to);
        assert_ne!(changed, text(&base));
        *own = asset("authored.usda", changed);
        validate_layers(
            request(assets, &owned),
            schema_identity().unwrap(),
            &control(),
        )
        .unwrap_err()
        .code
    };
    assert_eq!(
        tampered("(-10.0, 10.0, 0.0)", "(-11.0, 10.0, 0.0)"),
        ErrorCode::IntegrityError
    );
    assert_eq!(
        tampered(
            "steel:profile:cavityVertexCounts = [4]",
            "steel:profile:cavityVertexCounts = [5]"
        ),
        ErrorCode::InvalidArgument
    );
}

const STOREY: &str = "0199e7a0-0000-7000-8000-000000000401";
const ROOF: &str = "0199e7a0-0000-7000-8000-000000000402";
fn level(id: &str, name: &str, elevation_mm: f64) -> Change {
    Change::Create(Element {
        id: id.into(),
        name: name.into(),
        shape: Shape::Level { elevation_mm },
        placement: Placement {
            translation_mm: [0.0; 3],
            orientation_xyzw: [0.0, 0.0, 0.0, 1.0],
        },
        material: None,
    })
}
fn on_level(id: &str, level: Option<&str>) -> Change {
    Change::Level {
        id: id.into(),
        level: level.map(str::to_owned),
    }
}
fn level_targets(prims: &[Prim], id: &str) -> Option<Vec<String>> {
    prim(prims, &path(id))
        .relationships
        .iter()
        .find(|r| r.name == "bim:level")
        .map(|r| r.targets.clone())
}

#[test]
fn levels_and_level_records_are_authored_on_the_element_and_validated() {
    let (mut a, o) = populated();
    let (p, o) = installed(
        &mut a,
        &o,
        vec![
            level(STOREY, "Level 1", 3000.0),
            level(ROOF, "Roof", -250.5),
            on_level(PLATE, Some(STOREY)),
            on_level(MEMBER, Some(STOREY)),
        ],
    );
    let prims = snapshot(&a, &o.context);
    let storey = prim(&prims, &path(STOREY));
    assert_eq!(storey.kind.as_deref(), Some("component"));
    assert_eq!(storey.display_name.as_deref(), Some("Level 1"));
    assert_eq!(
        value(&prims, STOREY, "bim:elementKind"),
        Some(&Value::Text("level".into()))
    );
    assert_eq!(
        value(&prims, STOREY, "bim:elevationMm"),
        Some(&Value::Number(3000.0))
    );
    assert_eq!(
        value(&prims, ROOF, "bim:elevationMm"),
        Some(&Value::Number(-250.5))
    );
    // No body, no shape inputs, no material: a level is a storey record, not a part.
    assert!(
        !prims
            .iter()
            .any(|p| p.path == format!("{}/Geometry", path(STOREY)))
    );
    assert!(value(&prims, STOREY, "steel:plate:thicknessMm").is_none());
    assert_eq!(level_targets(&prims, PLATE), Some(vec![path(STOREY)]));
    assert_eq!(level_targets(&prims, MEMBER), Some(vec![path(STOREY)]));
    assert_eq!(level_targets(&prims, STOREY), None);
    // The record lives with its source: only the relationship group of the element is written,
    // and no derived group, so a level never changes a body.
    let plate_writes: BTreeSet<_> = p
        .writes
        .iter()
        .filter(|f| f.identity == PLATE)
        .map(|f| f.group)
        .collect();
    assert_eq!(plate_writes, BTreeSet::from([Group::Relationship]));
    assert!(p.reads.contains(&Footprint {
        identity: STOREY.into(),
        group: Group::Lifecycle
    }));
    assert!(p.validation.rules.iter().any(|r| r.starts_with("D2-V01")));

    let dangling = "0199e7a0-0000-7000-8000-0000000003ff";
    for (changes, code) in [
        // An unknown level, and a target that is not a level.
        (
            vec![on_level(PLATE, Some(dangling))],
            ErrorCode::DanglingRelationship,
        ),
        (
            vec![on_level(PLATE, Some(MEMBER))],
            ErrorCode::InvalidArgument,
        ),
        (
            vec![on_level(PLATE, Some("not-a-uuid"))],
            ErrorCode::InvalidId,
        ),
        // Only a plate, beam or column is assigned; a level is not.
        (
            vec![on_level(STOREY, Some(ROOF))],
            ErrorCode::UnsupportedProperty,
        ),
        // A level has no shape inputs, no body, a bounded finite elevation and the identity pose.
        (
            vec![steel_layer::thickness(STOREY.into(), 5.0)],
            ErrorCode::UnsupportedProperty,
        ),
        (
            vec![level(
                "0199e7a0-0000-7000-8000-000000000303",
                "Bad",
                f64::NAN,
            )],
            ErrorCode::NonFiniteNumber,
        ),
        (
            vec![level(
                "0199e7a0-0000-7000-8000-000000000303",
                "Far",
                1_000_000_000.5,
            )],
            ErrorCode::LimitExceeded,
        ),
        (
            vec![level("0199e7a0-0000-7000-8000-000000000303", "", 1.0)],
            ErrorCode::InvalidArgument,
        ),
        (vec![level(STOREY, "Again", 0.0)], ErrorCode::DuplicateId),
    ] {
        assert_eq!(
            refused_code(&mut a, &o, changes.clone()),
            Some(code),
            "{changes:?}"
        );
    }
    let mut placed = level("0199e7a0-0000-7000-8000-000000000303", "Moved", 1.0);
    if let Change::Create(e) = &mut placed {
        e.placement.translation_mm = [0.0, 0.0, 1.0];
    }
    assert_eq!(
        refused_code(&mut a, &o, vec![placed]),
        Some(ErrorCode::UnsupportedProperty)
    );
    let mut body = mesh();
    body.id = ROOF.into();
    assert_eq!(
        refused_code(&mut a, &o, vec![Change::Mesh(body)]),
        Some(ErrorCode::UnsupportedProperty)
    );

    // Loaded content: two targets break the cardinality, a target that is not a level or does
    // not exist is refused, and so is an elevation beyond the cap.
    let one = format!("rel bim:level = <{}>", path(STOREY));
    for (to, code) in [
        (
            format!("rel bim:level = [<{}>, <{}>]", path(STOREY), path(ROOF)),
            ErrorCode::DependencyConflict,
        ),
        (
            format!("rel bim:level = <{}>", path(MEMBER)),
            ErrorCode::InvalidArgument,
        ),
        (
            format!("rel bim:level = <{}>", path(dangling)),
            ErrorCode::DanglingRelationship,
        ),
    ] {
        let input = tampered(&a, &o.context, "authored.usda", &one, &to);
        assert_eq!(
            validate_layers(input, schema_identity().unwrap(), &control())
                .err()
                .map(|e| e.code),
            Some(code),
            "{to}"
        );
    }
    let input = tampered(
        &a,
        &o.context,
        "authored.usda",
        "double bim:elevationMm = 3000.0",
        "double bim:elevationMm = 3000000000.5",
    );
    assert_eq!(
        validate_layers(input, schema_identity().unwrap(), &control())
            .err()
            .map(|e| e.code),
        Some(ErrorCode::LimitExceeded)
    );

    // A level that is in use cannot be deleted; an unused one can. A copy of an element keeps
    // the level link.
    let index = a.element_index(&o.context, &control()).unwrap();
    let storey = index::ElementId::parse(STOREY).unwrap();
    assert_eq!(
        a.check_delete(&index, &storey, &control())
            .err()
            .map(|e| e.code),
        Some(ErrorCode::DependencyConflict)
    );
    a.check_delete(&index, &index::ElementId::parse(ROOF).unwrap(), &control())
        .unwrap();
    let fresh = index::ElementId::parse("0199e7a0-0000-7000-8000-0000000003fe").unwrap();
    let plan = index
        .copy_plan(&index::ElementId::parse(PLATE).unwrap(), &fresh)
        .unwrap();
    assert!(
        plan.links
            .iter()
            .any(|l| l.name == "bim:level" && l.target == index::LinkTarget::Element(storey))
    );

    // Unassigning authors an explicit empty record, then the level can go.
    let (_, o) = installed(
        &mut a,
        &o,
        vec![on_level(PLATE, None), on_level(MEMBER, None)],
    );
    let prims = snapshot(&a, &o.context);
    assert_eq!(level_targets(&prims, PLATE), Some(vec![]));
    let index = a.element_index(&o.context, &control()).unwrap();
    a.check_delete(&index, &storey, &control()).unwrap();
    let (_, o) = installed(&mut a, &o, vec![Change::Delete { id: STOREY.into() }]);
    assert!(
        !snapshot(&a, &o.context)
            .iter()
            .any(|p| p.path == path(STOREY))
    );
}

#[test]
fn the_project_record_is_validated_read_and_kept_through_edits() {
    const PROJECT: &str = "0199e7a0-0000-7000-8000-000000000001";
    let with_root = |data: &str| {
        let mut input = initial();
        let text = format!(
            "#usda 1.0\n(metersPerUnit=0.001\nupAxis=\"Z\"\nsubLayers=[@authored.usda@,@derived.usda@,@weak.usda@]\ncustomLayerData={{{data}}})\n"
        );
        *input
            .assets
            .iter_mut()
            .find(|a| a.name == "root.usda")
            .unwrap() = asset("root.usda", text);
        input.manifest = input.manifest_digest().unwrap();
        input
    };
    let (mut a, o) = open(with_root(&format!(
        "string bimProjectId=\"{PROJECT}\"\nstring future=\"keep\""
    )));
    assert_eq!(
        project_record(&o.metadata).unwrap().as_deref(),
        Some(PROJECT)
    );
    let mut populate = batch(&o.context, elements());
    populate.resources = resources();
    let installed = a
        .prepare(populate, &control())
        .and_then(|p| {
            a.install(
                &o.context,
                &p.token,
                &p.op_id,
                Decision::Accepted,
                &control(),
            )
        })
        .unwrap();
    // The record and the unknown entry survive the rewrite of the root layer, and the record
    // is the one the reader reports.
    assert_eq!(
        project_record(&installed.metadata).unwrap().as_deref(),
        Some(PROJECT)
    );
    let root = a
        .export(&installed.context, &control())
        .unwrap()
        .into_iter()
        .find(|l| l.name == "root.usda")
        .unwrap();
    let text = String::from_utf8(root.bytes).unwrap();
    assert!(text.contains(PROJECT) && text.contains("future"), "{text}");
    // A store without a record reports none; it is never invented.
    let (_, plain) = open(initial());
    assert_eq!(project_record(&plain.metadata).unwrap(), None);
    // A record that is not a full UUIDv7 text is refused when the layers are opened.
    for bad in [
        "string bimProjectId=\"not-a-uuid\"",
        "int bimProjectId=7",
        "string bimProjectId=\"0199E7A0-0000-7000-8000-000000000001\"",
        "string bimProjectId=\"0199e7a0-0000-4000-8000-000000000001\"",
    ] {
        let refused = Author::open(
            with_root(bad),
            targets(),
            None,
            schema_identity().unwrap(),
            &control(),
        )
        .err()
        .map(|e| e.code);
        assert_eq!(refused, Some(ErrorCode::InvalidId), "{bad}");
        assert_eq!(
            validate_layers(with_root(bad), schema_identity().unwrap(), &control())
                .err()
                .map(|e| e.code),
            Some(ErrorCode::InvalidId),
            "{bad}"
        );
    }
}

#[test]
fn the_recorded_environment_identity_is_read_and_validated() {
    let root = |data: &str| {
        format!("#usda 1.0\n(metersPerUnit=0.001\nupAxis=\"Z\"\ncustomLayerData={{{data}}})\n")
    };
    let read = |data: &str| {
        project_environment_record_bytes(root(data).as_bytes())
            .unwrap()
            .map(|r| (r.id, r.version))
    };
    // An id alone, an id with its declared version, and no record at all: a plain project or
    // one created before the record existed reads as none and stays a plain project.
    assert_eq!(
        read("string bimProjectEnvironmentId=\"acme\""),
        Some(("acme".to_owned(), None))
    );
    assert_eq!(
        read("string bimProjectEnvironmentId=\"acme\"\nstring bimProjectEnvironmentVersion=\"7\""),
        Some(("acme".to_owned(), Some("7".to_owned())))
    );
    assert_eq!(read(""), None);
    // A version without an id (no build writes one), a non-text value and an empty id are
    // INVALID_ID, never read as absent and never repaired.
    for bad in [
        "string bimProjectEnvironmentVersion=\"7\"",
        "int bimProjectEnvironmentId=7",
        "int bimProjectEnvironmentVersion=7",
        "string bimProjectEnvironmentId=\"\"",
    ] {
        assert!(
            project_environment_record_bytes(root(bad).as_bytes()).is_err(),
            "{bad}"
        );
    }
    // An open of a stage whose root carries a malformed record is refused on every open and
    // validation, as the project record is.
    let stage = |data: &str| {
        let mut input = initial();
        let text = format!(
            "#usda 1.0\n(metersPerUnit=0.001\nupAxis=\"Z\"\nsubLayers=[@authored.usda@,@derived.usda@,@weak.usda@]\ncustomLayerData={{string bimProjectId=\"0199e7a0-0000-7000-8000-000000000001\"\n{data}}})\n"
        );
        *input
            .assets
            .iter_mut()
            .find(|a| a.name == "root.usda")
            .unwrap() = asset("root.usda", text);
        input.manifest = input.manifest_digest().unwrap();
        input
    };
    for bad in [
        "string bimProjectEnvironmentVersion=\"7\"",
        "int bimProjectEnvironmentId=7",
    ] {
        let refused = Author::open(
            stage(bad),
            targets(),
            None,
            schema_identity().unwrap(),
            &control(),
        )
        .err()
        .map(|e| e.code);
        assert_eq!(refused, Some(ErrorCode::InvalidId), "{bad}");
        assert_eq!(
            validate_layers(stage(bad), schema_identity().unwrap(), &control())
                .err()
                .map(|e| e.code),
            Some(ErrorCode::InvalidId),
            "{bad}"
        );
    }
    // A record that reads is carried through edits with the rest of the dictionary.
    let (mut a, o) = open(stage(
        "string bimProjectEnvironmentId=\"acme\"\nstring bimProjectEnvironmentVersion=\"7\"",
    ));
    assert_eq!(
        project_environment_record(&o.metadata)
            .unwrap()
            .map(|r| (r.id, r.version)),
        Some(("acme".to_owned(), Some("7".to_owned())))
    );
    let mut populate = batch(&o.context, elements());
    populate.resources = resources();
    let installed = a
        .prepare(populate, &control())
        .and_then(|p| {
            a.install(
                &o.context,
                &p.token,
                &p.op_id,
                Decision::Accepted,
                &control(),
            )
        })
        .unwrap();
    assert_eq!(
        project_environment_record(&installed.metadata)
            .unwrap()
            .map(|r| (r.id, r.version)),
        Some(("acme".to_owned(), Some("7".to_owned())))
    );
}

fn mark(series: &str, number: u32) -> Mark {
    Mark {
        series: series.into(),
        number,
        basis: "BCNUM1 plate=PL:1 token=abc".into(),
    }
}
fn marked(id: &str, series: &str, number: u32) -> Change {
    Change::Mark {
        id: id.into(),
        mark: mark(series, number),
    }
}

#[test]
fn a_mark_is_three_properties_of_the_element_replaced_whole_and_writes_only_the_label_group() {
    let (mut a, o) = populated();
    let (_, o) = installed(&mut a, &o, vec![assembly(FRAME, "Frame")]);
    let (p, o) = installed(
        &mut a,
        &o,
        vec![
            marked(PLATE, "PL", 7),
            marked(MEMBER, "B", 0),
            marked(FRAME, "A-", 2_147_483_647),
        ],
    );
    let prims = snapshot(&a, &o.context);
    assert_eq!(
        value(&prims, PLATE, MARK_SERIES),
        Some(&Value::Text("PL".into()))
    );
    assert_eq!(value(&prims, PLATE, MARK_NUMBER), Some(&Value::Int(7)));
    assert_eq!(
        value(&prims, PLATE, MARK_BASIS),
        Some(&Value::Text("BCNUM1 plate=PL:1 token=abc".into()))
    );
    assert_eq!(value(&prims, MEMBER, MARK_NUMBER), Some(&Value::Int(0)));
    assert_eq!(
        value(&prims, FRAME, MARK_NUMBER),
        Some(&Value::Int(i64::from(i32::MAX)))
    );
    // A mark touches the label group alone: no shape, placement, relationship or derived group,
    // so a mark never invalidates a body or a quantity.
    for id in [PLATE, MEMBER, FRAME] {
        let writes: BTreeSet<_> = p
            .writes
            .iter()
            .filter(|f| f.identity == id)
            .map(|f| f.group)
            .collect();
        assert_eq!(writes, BTreeSet::from([Group::Label]), "{id}");
    }
    assert!(
        p.opinions
            .iter()
            .any(|i| i.element_id == PLATE && i.attribute == MARK_NUMBER && i.type_name == "int")
    );
    // The derived mesh and the shape inputs are untouched.
    assert!(value(&prims, PLATE, "steel:plate:thicknessMm").is_some());
    assert!(
        prims
            .iter()
            .any(|p| p.path == format!("{}/Geometry", path(PLATE)))
    );
    // A Unicode mark replaces the first as a whole and can be read back from the stage.
    let basis = "BCNUM1 plate=ПЛ:8 token=def";
    let (_, o) = installed(
        &mut a,
        &o,
        vec![Change::Mark {
            id: PLATE.into(),
            mark: Mark {
                basis: basis.into(),
                ..mark("ПЛ", 8)
            },
        }],
    );
    let prims = snapshot(&a, &o.context);
    assert_eq!(
        value(&prims, PLATE, MARK_SERIES),
        Some(&Value::Text("ПЛ".into()))
    );
    assert_eq!(value(&prims, PLATE, MARK_NUMBER), Some(&Value::Int(8)));
    assert_eq!(
        value(&prims, PLATE, MARK_BASIS),
        Some(&Value::Text(basis.into()))
    );
    validate_layers(
        export_request(&a, &o.context),
        schema_identity().unwrap(),
        &control(),
    )
    .unwrap();
}

#[test]
fn wrong_marks_targets_and_loaded_mark_records_are_refused_with_nothing_written() {
    let (mut a, o) = populated();
    let (_, o) = installed(
        &mut a,
        &o,
        vec![level(STOREY, "Level 1", 3000.0), assembly(FRAME, "Frame")],
    );
    let bad = |m: Mark| Change::Mark {
        id: PLATE.into(),
        mark: m,
    };
    let too_long = "X".repeat(17);
    for (change, code) in [
        (marked(PLATE, &too_long, 1), ErrorCode::InvalidArgument),
        (marked(PLATE, "a b", 1), ErrorCode::InvalidArgument),
        (marked(PLATE, "ПЛ/С", 1), ErrorCode::InvalidArgument),
        (
            marked(PLATE, "PL", 2_147_483_648),
            ErrorCode::InvalidArgument,
        ),
        (
            bad(Mark {
                basis: String::new(),
                ..mark("PL", 1)
            }),
            ErrorCode::InvalidArgument,
        ),
        (
            bad(Mark {
                basis: "x".repeat(513),
                ..mark("PL", 1)
            }),
            ErrorCode::InvalidArgument,
        ),
        (
            bad(Mark {
                basis: "tab\there".into(),
                ..mark("PL", 1)
            }),
            ErrorCode::InvalidArgument,
        ),
        // A level is no part; an absent element is NOT_FOUND.
        (marked(STOREY, "PL", 1), ErrorCode::UnsupportedProperty),
        (
            marked("0199e7a0-0000-7000-8000-0000000009ff", "PL", 1),
            ErrorCode::NotFound,
        ),
        (marked("not-an-id", "PL", 1), ErrorCode::InvalidId),
    ] {
        let got = refused_code(&mut a, &o, vec![change.clone()]);
        assert_eq!(got, Some(code), "{change:?}");
    }
    // Two marks of one element in a batch are a duplicate key.
    assert!(
        refused_code(
            &mut a,
            &o,
            vec![marked(PLATE, "PL", 1), marked(PLATE, "PL", 2)]
        )
        .is_some()
    );
    // Loaded records: a partial record, a wrong type, an out-of-range number, a mark on a level.
    let (_, o) = installed(&mut a, &o, vec![marked(PLATE, "PL", 7)]);
    let number = "int steel:numbering:number = 7";
    let series = "string steel:numbering:series = \"PL\"";
    for (from, to) in [
        (number, "double steel:numbering:number = 7"),
        (number, "int steel:numbering:number = -1"),
        (series, "string steel:numbering:series = \"a b\""),
        (series, "token steel:numbering:series = \"PL\""),
    ] {
        let input = tampered(&a, &o.context, "authored.usda", from, to);
        let verdict = validate_layers(input, schema_identity().unwrap(), &control());
        assert_eq!(
            verdict.err().map(|e| e.code),
            Some(ErrorCode::InvalidArgument),
            "{to}"
        );
    }
}

#[test]
fn a_store_pinned_to_the_pre_a09_mapping_is_refused() {
    let previous = "fdaf890401a7bf4d8d17eb84ad1901b461ff21f1e7cec1e93f9e71203b83865b";
    let mut input = initial();
    for name in ["authored.usda", "derived.usda"] {
        let old = input.assets.iter_mut().find(|a| a.name == name).unwrap();
        let text = String::from_utf8(old.bytes.clone()).unwrap();
        let body = text.split_once(")\n").unwrap().1.to_owned();
        *old = asset(
            name,
            format!(
                "#usda 1.0\n(metersPerUnit=0.001\nupAxis=\"Z\"\ncustomLayerData={{string bimSchemaDigest=\"{previous}\"}})\n{body}\n"
            ),
        );
    }
    input.manifest = input.manifest_digest().unwrap();
    assert_eq!(
        Author::open(
            input,
            targets(),
            None,
            schema_identity().unwrap(),
            &control()
        )
        .err()
        .map(|e| e.code),
        Some(ErrorCode::UnsupportedVersion)
    );
}

#[test]
fn connection_discriminator_roundtrips_and_rejects_missing_unknown_or_conflicting_values() {
    for (id, change, expected) in [
        (WELD, create_weld(WELD, weld(PLATE, MEMBER)), "weld"),
        (BOLT, create_bolt(BOLT, bolt(PLATE, MEMBER)), "bolt_group"),
    ] {
        let (mut author, opened) = populated();
        let (prepared, opened) = installed(&mut author, &opened, vec![change]);
        assert!(
            prepared
                .opinions
                .iter()
                .any(|v| v.attribute == "steel:connection:type")
        );
        let prims = snapshot(&author, &opened.context);
        assert_eq!(
            value(&prims, id, "steel:connection:type"),
            Some(&Value::Text(expected.into()))
        );
        let old = format!("custom token steel:connection:type = \"{expected}\"");
        for (replacement, rule) in [
            (String::new(), "DV-ATTR-001"),
            (
                "custom token steel:connection:type = \"unknown\"".into(),
                "DV-ATTR-002",
            ),
            (
                format!(
                    "custom token steel:connection:type = \"{}\"",
                    if expected == "weld" {
                        "bolt_group"
                    } else {
                        "weld"
                    }
                ),
                "DV-ATTR-002",
            ),
            (
                "custom string steel:connection:type = \"weld\"".into(),
                "DV-ATTR-002",
            ),
        ] {
            let request = tampered(
                &author,
                &opened.context,
                "authored.usda",
                &old,
                &replacement,
            );
            let error =
                validate_layers(request, schema_identity().unwrap(), &control()).unwrap_err();
            assert_eq!(error.code, ErrorCode::InvalidArgument);
            assert_eq!(error.rule_id, Some(rule));
        }
    }
}

#[test]
fn removed_cuts_keep_a_monotone_counter_and_cannot_reactivate_their_id() {
    use beamcraft_model::id::OpId;
    use steel::model::command::KeepSide;
    let record = CutRecord {
        operation_id: OpId::parse("019a7bf0-0000-7000-8000-00000000cf01").unwrap(),
        ordinal: 7,
        point_mm: [250.0, 0.0, 0.0],
        normal: [1.0, 0.0, 0.0],
        keep: KeepSide::Negative,
        edge: None,
    };
    let (mut a, o) = open(initial());
    let mut changes = elements();
    let Change::Create(e) = changes.first_mut().unwrap() else {
        panic!("create");
    };
    let Some(plate) = steel_layer::as_plate(&e.shape) else {
        panic!("plate");
    };
    let mut plate = plate.clone();
    plate.cuts.push(record.clone());
    e.shape = steel_layer::plate(plate);
    let mut create = batch(&o.context, changes);
    create.resources = resources();
    let p = a.prepare(create, &control()).unwrap();
    let o = a
        .install(
            &o.context,
            &p.token,
            &p.op_id,
            Decision::Accepted,
            &control(),
        )
        .unwrap();
    let mut b = batch(
        &o.context,
        vec![steel_layer::cuts(PLATE.into(), Vec::new())],
    );
    b.op_id = "019a7bf0-0000-7000-8000-00000000cf02".into();
    let p = a.prepare(b, &control()).unwrap();
    let o = a
        .install(
            &o.context,
            &p.token,
            &p.op_id,
            Decision::Accepted,
            &control(),
        )
        .unwrap();
    let prims = snapshot(&a, &o.context);
    let prim = prims
        .iter()
        .find(|p| p.element_id.as_deref() == Some(PLATE))
        .unwrap();
    let h = cut_history::read(prim).unwrap();
    assert_eq!(h.next_ordinal, 8);
    assert_eq!(h.retired, vec![record.operation_id]);
    let mut bad = prim.clone();
    bad.properties
        .iter_mut()
        .find(|p| p.name == cut_history::NEXT)
        .unwrap()
        .value = Some(Value::Int(1001));
    assert!(cut_history::read(&bad).is_err());
    let mut bad = prim.clone();
    bad.properties
        .iter_mut()
        .find(|p| p.name == cut_history::RETIRED)
        .unwrap()
        .value = Some(Value::Array(vec![
        Value::Text(
            record.operation_id.to_string()
        );
        2
    ]));
    assert!(cut_history::read(&bad).is_err());

    assert_eq!(
        value(&prims, PLATE, "steel:cut:operationId"),
        Some(&Value::Array(Vec::new()))
    );
    let mut b = batch(
        &o.context,
        vec![steel_layer::cuts(PLATE.into(), vec![record])],
    );
    b.op_id = "019a7bf0-0000-7000-8000-00000000cf03".into();
    assert!(a.prepare(b, &control()).is_err());
    assert_eq!(
        cut_history::read(
            snapshot(&a, &o.context)
                .iter()
                .find(|p| p.element_id.as_deref() == Some(PLATE))
                .unwrap()
        )
        .unwrap(),
        h
    );
}

#[test]
fn removed_holes_mask_weaker_opinions_and_keep_their_history() {
    use beamcraft_model::id::OpId;
    let record = HoleRecord {
        operation_id: OpId::parse("019a7bf0-0000-7000-8000-00000000af01").unwrap(),
        ordinal: 7,
        polygon_mm: vec![[10.0, 10.0], [10.0, 20.0], [20.0, 20.0], [20.0, 10.0]],
        kind: steel::model::command::HoleKind::Hole,
        axis_direction_mm: [0.0, 0.0, 1.0],
        owner: None,
    };
    let (mut a, o) = Author::open(
        initial(),
        EditTargets {
            authored: "weak.usda".into(),
            derived: "derived.usda".into(),
        },
        None,
        schema_identity().unwrap(),
        &control(),
    )
    .unwrap();
    let mut changes = elements();
    let Change::Create(e) = changes.first_mut().unwrap() else {
        panic!("create");
    };
    let Some(plate) = steel_layer::as_plate(&e.shape) else {
        panic!("plate");
    };
    let mut plate = plate.clone();
    plate.hole_records.push(record.clone());
    e.shape = steel_layer::plate(plate);
    let mut b = batch(&o.context, changes);
    b.resources = resources();
    let prepared = a.prepare(b, &control()).unwrap();
    let o = a
        .install(
            &o.context,
            &prepared.token,
            &prepared.op_id,
            Decision::Accepted,
            &control(),
        )
        .unwrap();
    let mut input = initial();
    input.assets = a.export(&o.context, &control()).unwrap();
    input.manifest = input.manifest_digest().unwrap();
    let (mut a, o) = open(input);
    let mut b = batch(
        &o.context,
        vec![steel_layer::hole_records(PLATE.into(), Vec::new())],
    );
    b.op_id = "019a7bf0-0000-7000-8000-00000000af02".into();
    let prepared = a.prepare(b, &control()).unwrap();
    let o = a
        .install(
            &o.context,
            &prepared.token,
            &prepared.op_id,
            Decision::Accepted,
            &control(),
        )
        .unwrap();
    let prims = snapshot(&a, &o.context);
    let p = prims
        .iter()
        .find(|p| p.element_id.as_deref() == Some(PLATE))
        .unwrap();
    let history = cut_history::read_holes(p).unwrap();
    assert_eq!(history.next_ordinal, 8);
    assert_eq!(history.retired, vec![record.operation_id]);
    assert_eq!(
        value(&prims, PLATE, "steel:hole:operationIds"),
        Some(&Value::Array(Vec::new()))
    );
    let mut b = batch(
        &o.context,
        vec![steel_layer::hole_records(PLATE.into(), vec![record])],
    );
    b.op_id = "019a7bf0-0000-7000-8000-00000000af03".into();
    assert!(a.prepare(b, &control()).is_err());
}
#[test]
fn circular_member_path_is_explicit_and_invalid_shape_metadata_is_refused() {
    let (mut author, opened) = open(initial());
    let make = |points: Vec<[f64; 3]>, roll: Option<f64>| {
        Change::Create(Element {
            id: MEMBER.into(),
            name: "arc".into(),
            shape: steel_layer::member(MemberShape {
                kind: MemberKind::Beam,
                curved: true,
                axis_mm: points,
                profile: resources()[0].digest,
                roll_rad: roll,
                placement: None,
                cuts: vec![],
            }),
            placement: pose(),
            material: None,
        })
    };
    for (points, roll) in [
        (vec![[0.; 3], [1000., 0., 0.]], None),
        (
            vec![[1000., 0., 0.], [0., 1000., 0.], [-1000., 0., 0.]],
            Some(0.),
        ),
    ] {
        let mut request = batch(&opened.context, vec![make(points, roll)]);
        request.resources = resources();
        assert!(author.prepare(request, &control()).is_err());
    }
    let mut request = batch(
        &opened.context,
        vec![make(
            vec![[1000., 0., 0.], [0., 1000., 0.], [-1000., 0., 0.]],
            None,
        )],
    );
    request.resources = resources();
    let prepared = author.prepare(request, &control()).unwrap();
    let installed = author
        .install(
            &opened.context,
            &prepared.token,
            &prepared.op_id,
            Decision::Accepted,
            &control(),
        )
        .unwrap();
    let layers = author.export(&installed.context, &control()).unwrap();
    let mut input = initial();
    input.assets = layers;
    input.manifest = input.manifest_digest().unwrap();
    validate_layers(input.clone(), schema_identity().unwrap(), &control()).unwrap();
    let authored = input
        .assets
        .iter_mut()
        .find(|a| a.name == "authored.usda")
        .unwrap();
    let text = String::from_utf8(authored.bytes.clone()).unwrap();
    assert!(text.contains("steel:member:pathType = \"arc\""));
    *authored = asset(
        "authored.usda",
        text.replace(
            "steel:member:pathType = \"arc\"",
            "steel:member:pathType = \"spline\"",
        ),
    );
    input.manifest = input.manifest_digest().unwrap();
    assert!(validate_layers(input, schema_identity().unwrap(), &control()).is_err());
}

#[test]
fn corner_replacement_bounds_vertices_and_can_clear_the_complete_record() {
    use steel::model::command::{CornerTreatment, PlateCorner};
    let (mut a, o) = populated();
    let corner = |vertex| PlateCorner {
        vertex,
        treatment: CornerTreatment::Round { radius_mm: 1. },
    };
    for (id, corners) in [
        (PLATE, vec![corner(999)]),
        (MEMBER, vec![corner(0)]),
        (PLATE, vec![corner(0), corner(0)]),
    ] {
        assert!(
            a.prepare(
                batch(&o.context, vec![steel_layer::corners(id.into(), corners)]),
                &control()
            )
            .is_err()
        );
    }
    let p = a
        .prepare(
            batch(
                &o.context,
                vec![steel_layer::corners(PLATE.into(), vec![corner(0)])],
            ),
            &control(),
        )
        .unwrap();
    let installed = a
        .install(
            &o.context,
            &p.token,
            &p.op_id,
            Decision::Accepted,
            &control(),
        )
        .unwrap();
    let mut input = batch(
        &installed.context,
        vec![steel_layer::corners(PLATE.into(), vec![])],
    );
    input.op_id = "0199e7a0-0000-7000-8000-000000000099".into();
    let clear = a.prepare(input, &control()).unwrap();
    assert!(!clear.opinions.is_empty());
}

// --- U19: authored section/zone scopes (F10 0.2 DV-SCOPE-001..004) ---

/// An element of the KMD section in zone K1.
const KMD_EL: &str = "0199e7a0-0000-7000-8000-000000000501";
/// An element of the shared grids/levels scope.
const GRID_EL: &str = "0199e7a0-0000-7000-8000-000000000502";
/// An element of the KM section.
const KM_EL: &str = "0199e7a0-0000-7000-8000-000000000503";

const KM_LAYER: &str = "2401-DEMO_KM.usda";
const KMD_K1_LAYER: &str = "2401-DEMO_K1_KMD.usda";
const KMD_K2_LAYER: &str = "2401-DEMO_K2_KMD.usda";
const GRIDS_LAYER: &str = "2401-DEMO_Grids.usda";
const SCOPED_OWNED: [&str; 6] = [
    "root.usda",
    KM_LAYER,
    KMD_K1_LAYER,
    KMD_K2_LAYER,
    GRIDS_LAYER,
    "derived.usda",
];

fn scoped_request() -> OpenRequest {
    let empty = layer("");
    let root = format!(
        "#usda 1.0\n(metersPerUnit=0.001\nupAxis=\"Z\"\nsubLayers=[@{KM_LAYER}@,@{KMD_K1_LAYER}@,@{KMD_K2_LAYER}@,@{GRIDS_LAYER}@,@derived.usda@])\n"
    );
    request(
        vec![
            asset("root.usda", root),
            asset(KM_LAYER, &empty),
            asset(KMD_K1_LAYER, &empty),
            asset(KMD_K2_LAYER, &empty),
            asset(GRIDS_LAYER, &empty),
            asset("derived.usda", &empty),
        ],
        &SCOPED_OWNED,
    )
}

fn scope(
    write_layer: &str,
    allowed: &[&str],
    shared: &[&str],
    shared_authorized: bool,
) -> EditScope {
    EditScope {
        write_layer: write_layer.into(),
        allowed: allowed.iter().map(|s| (*s).into()).collect(),
        shared: shared.iter().map(|s| (*s).into()).collect(),
        shared_authorized,
    }
}

fn open_as(targets_authored: &str, s: Option<EditScope>) -> (Author, Opened) {
    Author::open(
        scoped_request(),
        EditTargets {
            authored: targets_authored.into(),
            derived: "derived.usda".into(),
        },
        s,
        schema_identity().unwrap(),
        &control(),
    )
    .unwrap()
}

/// Opens the store on one section/zone scope: the write layer is the target itself.
fn open_scoped(targets_authored: &str) -> (Author, Opened) {
    open_as(
        targets_authored,
        Some(scope(
            targets_authored,
            &[targets_authored],
            &[GRIDS_LAYER],
            false,
        )),
    )
}

/// Opens the store on the shared grids/levels scope, authorized for shared commands.
fn open_grids() -> (Author, Opened) {
    open_as(
        GRIDS_LAYER,
        Some(scope(GRIDS_LAYER, &[GRIDS_LAYER], &[GRIDS_LAYER], true)),
    )
}

/// Reopens the exported layer bytes as a fresh stage pinned to new edit targets and scope.
fn reopen_as(
    author: &Author,
    context: &Context,
    targets_authored: &str,
    s: Option<EditScope>,
) -> (Author, Opened) {
    let assets = author.export(context, &control()).unwrap();
    let mut input = scoped_request();
    input.assets = assets;
    input.manifest = input.manifest_digest().unwrap();
    Author::open(
        input,
        EditTargets {
            authored: targets_authored.into(),
            derived: "derived.usda".into(),
        },
        s,
        schema_identity().unwrap(),
        &control(),
    )
    .unwrap()
}

fn reopen(author: &Author, context: &Context, targets_authored: &str) -> (Author, Opened) {
    reopen_as(
        author,
        context,
        targets_authored,
        Some(scope(
            targets_authored,
            &[targets_authored],
            &[GRIDS_LAYER],
            false,
        )),
    )
}

fn layer_digests(author: &Author, context: &Context) -> Vec<(String, ContentDigest)> {
    author
        .export(context, &control())
        .unwrap()
        .into_iter()
        .map(|a| (a.name, a.digest))
        .collect()
}

fn digest_of_layer(author: &Author, context: &Context, name: &str) -> ContentDigest {
    layer_digests(author, context)
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, d)| *d)
        .unwrap()
}

#[test]
fn a_scoped_edit_stays_inside_its_section_and_preserves_the_other_layers() {
    // Seed one element per scope through its own authorized batch (the steel module serves
    // both sections; the scopes keep them apart).
    let (mut a, o) = open_scoped(KM_LAYER);
    let (_, o) = installed(&mut a, &o, vec![assembly(KM_EL, "KM part")]);
    let (mut a, o) = reopen(&a, &o.context, KMD_K1_LAYER);
    let (_, o) = installed(&mut a, &o, vec![assembly(KMD_EL, "KMD part")]);
    let before = layer_digests(&a, &o.context);
    // DV-SCOPE-002 positive: the KMD workspace edits its own element...
    let p = a
        .prepare(
            batch(
                &o.context,
                vec![Change::Label {
                    id: KMD_EL.into(),
                    name: "Renamed in scope".into(),
                }],
            ),
            &control(),
        )
        .unwrap();
    let o = a
        .install(
            &o.context,
            &p.token,
            &p.op_id,
            Decision::Accepted,
            &control(),
        )
        .unwrap();
    // ...and the KM layer, the other zone, the shared layer and the root composition are
    // preserved byte for byte (DV-SCOPE-003 positive).
    for name in [
        "root.usda",
        KM_LAYER,
        KMD_K2_LAYER,
        GRIDS_LAYER,
        "derived.usda",
    ] {
        assert_eq!(
            digest_of_layer(&a, &o.context, name),
            before
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, d)| *d)
                .unwrap(),
            "{name} changed"
        );
    }
    assert_ne!(
        digest_of_layer(&a, &o.context, KMD_K1_LAYER),
        before
            .iter()
            .find(|(n, _)| n == KMD_K1_LAYER)
            .map(|(_, d)| *d)
            .unwrap()
    );
    let root = a
        .export(&o.context, &control())
        .unwrap()
        .into_iter()
        .find(|a| a.name == "root.usda")
        .unwrap();
    assert_eq!(
        layer_sublayers(&root.bytes).unwrap(),
        [
            KM_LAYER.to_owned(),
            KMD_K1_LAYER.to_owned(),
            KMD_K2_LAYER.to_owned(),
            GRIDS_LAYER.to_owned(),
            "derived.usda".to_owned()
        ]
    );
}

fn seeded_scoped() -> (Author, Opened) {
    let (mut a, o) = open_scoped(KM_LAYER);
    let (_, o) = installed(&mut a, &o, vec![assembly(KM_EL, "KM part")]);
    let (mut a, o) = reopen(&a, &o.context, KMD_K1_LAYER);
    let (_, o) = installed(&mut a, &o, vec![assembly(KMD_EL, "KMD part")]);
    reopen(&a, &o.context, KMD_K1_LAYER)
}

#[test]
fn the_same_module_editing_another_section_or_zone_is_refused_as_foreign() {
    let (mut a, o) = seeded_scoped();
    // DV-SCOPE-002 negative, other section: the KMD workspace names a KM element. The same
    // steel module serves both sections; the section scope, not the module, decides.
    let error = a
        .prepare(
            batch(
                &o.context,
                vec![Change::Label {
                    id: KM_EL.into(),
                    name: "Smuggled override".into(),
                }],
            ),
            &control(),
        )
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::ForeignReadOnly);
    assert_eq!(error.rule_id, Some("DV-SCOPE-002"));
    // DV-SCOPE-002 negative, other zone: a K2 workspace cannot reach this K1 element either.
    let (mut a, o) = reopen_as(
        &a,
        &o.context,
        KMD_K2_LAYER,
        Some(scope(KMD_K2_LAYER, &[KMD_K2_LAYER], &[GRIDS_LAYER], false)),
    );
    let error = a
        .prepare(
            batch(
                &o.context,
                vec![Change::Label {
                    id: KMD_EL.into(),
                    name: "Other zone".into(),
                }],
            ),
            &control(),
        )
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::ForeignReadOnly);
    assert_eq!(error.rule_id, Some("DV-SCOPE-002"));
}

#[test]
fn shared_layers_and_the_attribute_schema_answer_only_to_authorized_commands() {
    // DV-SCOPE-004 positive: the authorized shared command authors the common layer.
    let (mut a, o) = open_grids();
    let (_, o) = installed(&mut a, &o, vec![assembly(GRID_EL, "Common marker")]);
    let (mut a, o) = reopen(&a, &o.context, KMD_K1_LAYER);
    // DV-SCOPE-004 negative: an ordinary section edit cannot change the shared layer...
    let error = a
        .prepare(
            batch(
                &o.context,
                vec![Change::Label {
                    id: GRID_EL.into(),
                    name: "Ordinary edit".into(),
                }],
            ),
            &control(),
        )
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::PermissionDenied);
    assert_eq!(error.rule_id, Some("DV-SCOPE-004"));
    // ...nor the shared user-attribute schema.
    let error = a
        .prepare(
            batch(
                &o.context,
                vec![Change::AttrUndefine {
                    name: "demo_attr".into(),
                }],
            ),
            &control(),
        )
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::PermissionDenied);
    assert_eq!(error.rule_id, Some("DV-SCOPE-004"));
}

#[test]
fn the_edit_target_must_be_the_authorized_write_layer() {
    // A forged scope naming another layer than the open edit target is refused outright:
    // the target decides where creates are authored, so the scope must pin it.
    let (mut a, o) = open_as(
        KMD_K1_LAYER,
        Some(scope(KM_LAYER, &[KM_LAYER], &[GRIDS_LAYER], false)),
    );
    let error = a
        .prepare(
            batch(&o.context, vec![assembly(KMD_EL, "Misplaced")]),
            &control(),
        )
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::InvalidArgument);
}

#[test]
fn representation_levels_are_authored_purpose_marked_and_replaced_with_their_mesh() {
    let (mut a, o) = populated();
    // A plate with a reduced and a simplified body beside the full mesh, and a member with its
    // guide axis. The level bodies are engine results this fixture fabricates, as every other
    // mesh fixture here is.
    let mut plate_mesh = mesh();
    let mut reduced = mesh();
    reduced.shape_key = digest(b"reduced");
    plate_mesh.reduced = Some(Box::new(reduced));
    let mut proxy = mesh();
    proxy.shape_key = digest(b"proxy");
    plate_mesh.proxy = Some(Box::new(proxy));
    let mut member_mesh = mesh();
    member_mesh.id = MEMBER.into();
    member_mesh.axis = Some(vec![[0.0, 0.0, 0.0], [0.0, 0.0, 2000.0]]);
    let (_, next) = installed(
        &mut a,
        &o,
        vec![Change::Mesh(plate_mesh), Change::Mesh(member_mesh)],
    );
    let all = snapshot(&a, &next.context);
    let prop = |prim: &Prim, name: &str| -> Option<Value> {
        prim.properties
            .iter()
            .find(|p| p.name == name)
            .and_then(|p| p.value.clone())
    };
    let prim_at = |all: &[Prim], base: &str, name: &str| -> Prim {
        all.iter()
            .find(|p| p.path == format!("{base}/{name}"))
            .unwrap()
            .clone()
    };
    let plate_path = path(PLATE);
    let member_path = path(MEMBER);
    // The full body is the render level; a level body carries its purpose and the inexact mark.
    assert_eq!(
        prop(&prim_at(&all, &plate_path, "Geometry"), "purpose"),
        Some(Value::Text("render".into()))
    );
    let reduced = prim_at(&all, &plate_path, "Reduced");
    assert_eq!(reduced.type_name.as_deref(), Some("Mesh"));
    assert_eq!(
        prop(&reduced, "purpose"),
        Some(Value::Text("default".into()))
    );
    assert_eq!(prop(&reduced, "bim:exact"), Some(Value::Bool(false)));
    assert_eq!(prop(&reduced, "bim:volumeMm3"), None);
    let proxy = prim_at(&all, &plate_path, "Proxy");
    assert_eq!(prop(&proxy, "purpose"), Some(Value::Text("proxy".into())));
    assert_eq!(prop(&proxy, "bim:exact"), Some(Value::Bool(false)));
    // The axis guide of a member: a linear BasisCurves with the guide purpose.
    let axis = prim_at(&all, &member_path, "Axis");
    assert_eq!(axis.type_name.as_deref(), Some("BasisCurves"));
    assert_eq!(prop(&axis, "purpose"), Some(Value::Text("guide".into())));
    assert_eq!(prop(&axis, "bim:exact"), Some(Value::Bool(false)));
    assert_eq!(
        prop(&axis, "curveVertexCounts"),
        Some(Value::Array(vec![Value::Int(2)]))
    );
    // A replacement without levels erases the stale ones wholesale, never partially.
    let mut plain_plate = mesh();
    plain_plate.reduced = Some(Box::new({
        let mut level = mesh();
        level.shape_key = digest(b"reduced-2");
        level
    }));
    let mut plain_member = mesh();
    plain_member.id = MEMBER.into();
    let (_, next) = installed(
        &mut a,
        &next,
        vec![Change::Mesh(plain_plate), Change::Mesh(plain_member)],
    );
    let all = snapshot(&a, &next.context);
    assert!(all.iter().all(|p| !p.path.ends_with("/Proxy")));
    assert!(all.iter().all(|p| !p.path.ends_with("/Axis")));
    let reduced = all
        .iter()
        .find(|p| p.path == format!("{plate_path}/Reduced"))
        .unwrap();
    assert_eq!(
        prop(reduced, "bim:shapeKey"),
        Some(Value::Text(digest(b"reduced-2").to_string()))
    );
    // An axis under a plate is refused: only a beam or a column has an axis.
    let mut plate_axis = mesh();
    plate_axis.axis = Some(vec![[0.0, 0.0, 0.0], [1000.0, 0.0, 0.0]]);
    let error = a
        .prepare(
            batch(&next.context, vec![Change::Mesh(plate_axis)]),
            &control(),
        )
        .unwrap_err();
    assert_eq!(error.code, ErrorCode::UnsupportedProperty);
}

// ---- U15 per-element derived layers ---------------------------------------------------------

fn plate_element(id: &str, name: &str, thickness: f64) -> Change {
    Change::Create(Element {
        id: id.into(),
        name: name.into(),
        shape: steel_layer::plate(PlateShape {
            contour_mm: vec![
                [0.0, 0.0, 0.0],
                [1000.0, 0.0, 0.0],
                [1000.0, 500.0, 0.0],
                [0.0, 500.0, 0.0],
            ],
            thickness_mm: thickness,
            thickness_side: None,
            corners: Vec::new(),
            holes: Vec::new(),
            hole_records: Vec::new(),
            cuts: Vec::new(),
            bends: Vec::new(),
        }),
        placement: pose(),
        material: None,
    })
}

fn mesh_for(id: &str, shape_key: &[u8]) -> Mesh {
    Mesh {
        id: id.into(),
        shape_key: digest(shape_key),
        points_mm: vec![
            [0.0, 0.0, 0.0],
            [1000.0, 0.0, 0.0],
            [1000.0, 500.0, 0.0],
            [0.0, 500.0, 0.0],
        ],
        face_counts: vec![4],
        indices: vec![0, 1, 2, 3],
        quantities: None,
        reduced: None,
        proxy: None,
        axis: None,
    }
}

fn two_meshed_parts() -> (Author, Opened, Prepared) {
    let (mut a, o) = open(initial());
    let mut input = batch(&o.context, elements());
    input.resources = resources();
    input.changes.push(Change::Mesh(mesh()));
    let first = a.prepare(input, &control()).unwrap();
    let mid = a
        .install(
            &o.context,
            &first.token,
            &first.op_id,
            Decision::Accepted,
            &control(),
        )
        .unwrap();
    let input = batch(
        &mid.context,
        vec![
            plate_element(TREATED, "Treated", 8.0),
            Change::Mesh(mesh_for(TREATED, b"treated-one")),
        ],
    );
    let prepared = match a.prepare(input, &control()) {
        Ok(p) => p,
        Err(e) => panic!("second batch failed: {e:?}"),
    };
    let opened = a
        .install(
            &mid.context,
            &prepared.token,
            &prepared.op_id,
            Decision::Accepted,
            &control(),
        )
        .unwrap();
    (a, opened, prepared)
}

fn owned<'a>(prepared: &'a Prepared, name: &str) -> &'a Asset {
    prepared
        .layers
        .iter()
        .find(|l| l.name == name)
        .unwrap_or_else(|| panic!("{name} is not an owned layer of the candidate"))
}

fn stack_entry_of(id: &str) -> String {
    element_layer(id).unwrap()
}

#[test]
fn u15_a_mesh_edit_rewrites_only_its_element_layer() {
    let (mut a, opened, first) = two_meshed_parts();
    let one = element_layer(PLATE).unwrap();
    let two = element_layer(TREATED).unwrap();
    // The stack lists the element files and the referenced asset layer.
    assert_eq!(
        layer_sublayers(&owned(&first, "derived.usda").bytes).unwrap(),
        [
            stack_entry_of(PLATE),
            stack_entry_of(TREATED),
            GEOMETRY_ASSET_LAYER.to_owned()
        ]
    );
    let stack_digest = owned(&first, "derived.usda").digest;
    let authored_digest = owned(&first, "authored.usda").digest;
    // The mesh of the first element changes; nothing else does.
    let input = batch(
        &opened.context,
        vec![Change::Mesh(Mesh {
            shape_key: digest(b"plate-two"),
            ..mesh_for(PLATE, b"plate-one")
        })],
    );
    let prepared = a.prepare(input, &control()).unwrap();
    assert_ne!(owned(&prepared, &one).digest, owned(&first, &one).digest);
    // The sibling's file, the stack and the authored layer keep their exact bytes. The new
    // body lands in the referenced asset layer, which is not part of this claim.
    assert_eq!(owned(&prepared, &two).digest, owned(&first, &two).digest);
    assert_eq!(owned(&prepared, "derived.usda").digest, stack_digest);
    assert_eq!(owned(&prepared, "authored.usda").digest, authored_digest);
}

#[test]
fn u15_a_delete_drops_its_element_layer_and_stack_entry() {
    let (mut a, opened, first) = two_meshed_parts();
    let one = element_layer(PLATE).unwrap();
    let two = element_layer(TREATED).unwrap();
    let after_first = owned(&first, &one).digest;
    let prepared = a
        .prepare(
            batch(&opened.context, vec![Change::Delete { id: TREATED.into() }]),
            &control(),
        )
        .unwrap();
    assert!(prepared.layers.iter().all(|l| l.name != two));
    assert_eq!(
        layer_sublayers(&owned(&prepared, "derived.usda").bytes).unwrap(),
        [stack_entry_of(PLATE), GEOMETRY_ASSET_LAYER.to_owned()]
    );
    // The sibling's file keeps its exact bytes.
    assert_eq!(owned(&prepared, &one).digest, after_first);
}

#[test]
fn u15_the_derived_stack_and_element_files_must_agree() {
    let (a, _opened, _first) = two_meshed_parts();
    let base = a.export(&_opened.context, &control()).unwrap();
    let two = element_layer(TREATED).unwrap();
    let entry = stack_entry_of(TREATED);
    let owned_names = ["root.usda", "authored.usda", "derived.usda", "weak.usda"];
    // A stack entry without its file: a dangling sublayer dependency.
    let assets: Vec<_> = base.iter().filter(|a| a.name != two).cloned().collect();
    assert_eq!(
        validate_layers(
            request(assets.clone(), &owned_names),
            schema_identity().unwrap(),
            &control()
        )
        .unwrap_err()
        .code,
        ErrorCode::DependencyUnavailable
    );
    // A file without its stack entry: the authoring admission refuses the broken stage.
    let text = String::from_utf8(owned_ref(&base, "derived.usda").bytes.clone()).unwrap();
    let stripped = text.replace(&format!(", @{entry}@"), "");
    assert_ne!(stripped, text, "the stack entry must be strippable");
    let mut assets = base.clone();
    *assets
        .iter_mut()
        .find(|a| a.name == "derived.usda")
        .unwrap() = asset("derived.usda", stripped);
    let assets = assets
        .into_iter()
        .filter(|a| a.name != two)
        .collect::<Vec<_>>();
    let error = Author::open(
        request(assets, &owned_names),
        targets(),
        None,
        schema_identity().unwrap(),
        &control(),
    )
    .err()
    .unwrap_or_else(|| panic!("a file without its stack entry must be refused"));
    assert_eq!(error.code, ErrorCode::IntegrityError);
    // A `derived/` name outside the fixed shape, stack and asset consistent: the admission
    // refuses the reserved namespace's shape, not a dangling stack entry.
    let stack_text = String::from_utf8(owned_ref(&base, "derived.usda").bytes.clone()).unwrap();
    let renamed_stack =
        stack_text.replace(&format!("@{}@", entry), "@derived/not-an-identity.usda@");
    assert_ne!(
        renamed_stack, stack_text,
        "the stack entry must be renamable"
    );
    let renamed: Vec<_> = base
        .iter()
        .map(|a| {
            if a.name == two {
                asset("derived/not-an-identity.usda", &a.bytes)
            } else if a.name == "derived.usda" {
                asset("derived.usda", renamed_stack.clone())
            } else {
                a.clone()
            }
        })
        .collect();
    let error = Author::open(
        request(renamed, &owned_names),
        targets(),
        None,
        schema_identity().unwrap(),
        &control(),
    )
    .err()
    .unwrap_or_else(|| panic!("a derived/ name outside the fixed shape must be refused"));
    assert_eq!(error.code, ErrorCode::IntegrityError);
}

fn owned_ref<'a>(assets: &'a [Asset], name: &str) -> &'a Asset {
    assets
        .iter()
        .find(|a| a.name == name)
        .unwrap_or_else(|| panic!("{name} missing"))
}

#[test]
fn u15_a_legacy_mesh_moves_to_its_element_layer_on_first_rewrite() {
    let (a, opened, _first) = two_meshed_parts();
    let base = a.export(&opened.context, &control()).unwrap();
    let one = element_layer(PLATE).unwrap();
    let entry = stack_entry_of(PLATE);
    // A faithful pre-U15 stage: the element file's body pasted into the shared derived layer
    // with its external asset reference turned into the U11 internal form, the file and its
    // stack entry gone, and the shared asset inlined in that layer.
    let file = owned_ref(&base, &one);
    let text = String::from_utf8(file.bytes.clone()).unwrap();
    let (_, body) = text.split_once(")\n").unwrap();
    let body = body.replace("@geometry.usda@", "");
    let asset_text =
        String::from_utf8(owned_ref(&base, "derived/geometry.usda").bytes.clone()).unwrap();
    let asset_body = asset_text.split_once(")\n").unwrap().1;
    let derived_text = String::from_utf8(owned_ref(&base, "derived.usda").bytes.clone()).unwrap();
    let legacy_derived = derived_text
        .lines()
        .filter(|line| !line.trim_start().starts_with("subLayers"))
        .collect::<Vec<_>>()
        .join("\n");
    let legacy = format!("{legacy_derived}\n{body}\n{asset_body}");
    let assets: Vec<_> = base
        .iter()
        .filter(|a| element_layer_id(&a.name).is_none() && a.name != GEOMETRY_ASSET_LAYER)
        .map(|a| {
            if a.name == "derived.usda" {
                asset("derived.usda", &legacy)
            } else {
                a.clone()
            }
        })
        .collect();
    let owned_names = ["root.usda", "authored.usda", "derived.usda", "weak.usda"];
    let checked = validate_layers(
        request(assets.clone(), &owned_names),
        schema_identity().unwrap(),
        &control(),
    );
    assert!(checked.is_ok(), "legacy stage refused: {:?}", checked.err());
    let (mut a, opened) = open(request(assets, &owned_names));
    // The first rewrite of the legacy mesh moves it into the element's own layer.
    let input = batch(
        &opened.context,
        vec![Change::Mesh(Mesh {
            shape_key: digest(b"plate-legacy-move"),
            ..mesh_for(PLATE, b"plate-one")
        })],
    );
    let prepared = a.prepare(input, &control()).unwrap();
    let derived = String::from_utf8(owned(&prepared, "derived.usda").bytes.clone()).unwrap();
    assert!(
        !derived.contains("instanceable"),
        "the legacy element prim must be gone"
    );
    assert_eq!(
        layer_sublayers(&owned(&prepared, "derived.usda").bytes).unwrap(),
        [entry, GEOMETRY_ASSET_LAYER.to_owned()]
    );
    // The body is content-addressed: the rewritten element file cites the shared asset layer,
    // which carries the body once.
    let assets = owned(&prepared, GEOMETRY_ASSET_LAYER);
    assert!(String::from_utf8_lossy(&assets.bytes).contains("def Mesh \"GEO_"));
    let moved = owned(&prepared, &one);
    let moved_text = String::from_utf8_lossy(&moved.bytes).into_owned();
    assert!(moved_text.contains("instanceable = true"));
    assert!(moved_text.contains("@geometry.usda@"));
}

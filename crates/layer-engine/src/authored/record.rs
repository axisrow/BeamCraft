// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Q03 bounded, explicit USD record inputs. No schema plugin or hidden model.

use super::*;
use beamcraft_model::id::ElementId;
use beamcraft_model::prim::DefinitionCategory;
use beamcraft_model::record::{
    BasePlate, ConnectionKind, CornerCutRequirement, CutPurpose, DeclaredConnection,
    DerivedMeasure, DerivedRequirement, ExtentAxis, GapRequirement, JointIntent, MAX_CONNECTIONS,
    MAX_DERIVED_INPUTS, MAX_SCOPE, PointOf, Record, RecordPayload, Rib, Sides, UpperBound,
};
use openusd::sdf;

/// The attributes authored by a record creation.
pub const FIELDS: &[(&str, &str)] = &[
    ("bim:discipline", "token"),
    ("bim:record:type", "token"),
    ("bim:record:reviewV1", "string[]"),
    ("bim:record:scope", "string[]"),
    ("bim:record:weldConnections", "string[]"),
    ("bim:record:contactConnections", "string[]"),
    ("bim:record:a", "string"),
    ("bim:record:b", "string"),
    ("bim:record:permittedMinMm", "double"),
    ("bim:record:permittedMaxMm", "double"),
    ("bim:record:toleranceMm", "double"),
    ("bim:record:target", "string"),
    ("bim:record:neighbours", "string[]"),
    ("bim:record:requiredMm", "double"),
    ("bim:record:upperBoundMm", "double"),
    ("bim:record:upperBoundToleranceMm", "double"),
    ("bim:record:purpose", "token"),
    ("bim:record:axis", "token"),
    ("bim:record:rule", "string"),
    ("bim:record:inputs", "string[]"),
    ("bim:record:result", "string"),
    ("bim:record:readFrom", "string"),
    ("bim:record:measure", "token"),
    ("bim:record:requiredPointMm", "double3"),
];

pub(super) fn validate_record(r: &Record) -> Result<(), Diagnostic> {
    r.validate().map_err(|e| fail(e.code, e.message))
}

/// Writes the declared scope and connection pairs verbatim: the stored ids are the
/// declared element ids.
pub(super) fn author(data: &mut sdf::Data, path: &str, r: &Record) -> Result<(), Diagnostic> {
    edit::attr(
        data,
        path,
        "bim:discipline",
        "token",
        sdf::Value::token("steel"),
    )?;
    edit::attr(
        data,
        path,
        "bim:record:type",
        "token",
        sdf::Value::token(r.payload_token()),
    )?;
    let pair = |c: &DeclaredConnection| format!("{}|{}|{}", c.a, c.b, c.kind.token());
    match &r.payload {
        RecordPayload::EndPlate(ep) => strings(data, path, "bim:record:scope", &ep.roles())?,
        RecordPayload::Rib(rib) => strings(data, path, "bim:record:scope", &rib.roles())?,
        RecordPayload::Sides(sides) => strings(data, path, "bim:record:scope", &sides.roles())?,
        RecordPayload::BasePlate(bp) => strings(data, path, "bim:record:scope", &bp.roles())?,
        RecordPayload::Review(r) => strings(data, path, "bim:record:reviewV1", &r.fields())?,
        RecordPayload::JointIntent(intent) => {
            strings(data, path, "bim:record:scope", &intent.scope)?;
            let welds = intent
                .connections
                .iter()
                .filter(|c| c.kind == ConnectionKind::Weld)
                .map(pair)
                .collect::<Vec<_>>();
            let contacts = intent
                .connections
                .iter()
                .filter(|c| c.kind == ConnectionKind::Contact)
                .map(pair)
                .collect::<Vec<_>>();
            strings(data, path, "bim:record:weldConnections", &welds)?;
            strings(data, path, "bim:record:contactConnections", &contacts)?;
        }
        RecordPayload::GapRequirement(gap) => {
            let text = |data: &mut sdf::Data, name: &str, value: &str| {
                edit::attr(
                    data,
                    path,
                    name,
                    "string",
                    sdf::Value::String(value.to_owned()),
                )
            };
            text(data, "bim:record:a", &gap.a.to_string())?;
            text(data, "bim:record:b", &gap.b.to_string())?;
            edit::attr(
                data,
                path,
                "bim:record:permittedMinMm",
                "double",
                sdf::Value::Double(gap.permitted_min_mm),
            )?;
            edit::attr(
                data,
                path,
                "bim:record:permittedMaxMm",
                "double",
                sdf::Value::Double(gap.permitted_max_mm),
            )?;
            edit::attr(
                data,
                path,
                "bim:record:toleranceMm",
                "double",
                sdf::Value::Double(gap.tolerance_mm),
            )?;
        }
        RecordPayload::CornerCut(corner) => {
            let text = |data: &mut sdf::Data, name: &str, value: &str| {
                edit::attr(
                    data,
                    path,
                    name,
                    "string",
                    sdf::Value::String(value.to_owned()),
                )
            };
            text(data, "bim:record:target", &corner.target.to_string())?;
            strings(data, path, "bim:record:neighbours", &corner.neighbours)?;
            edit::attr(
                data,
                path,
                "bim:record:requiredMm",
                "double",
                sdf::Value::Double(corner.required_mm),
            )?;
            edit::attr(
                data,
                path,
                "bim:record:toleranceMm",
                "double",
                sdf::Value::Double(corner.tolerance_mm),
            )?;
            // The standalone upper bound travels as its own attributes; their absence is
            // the recorded `none` (contract section 4.1).
            if let Some(bound) = &corner.upper_bound {
                edit::attr(
                    data,
                    path,
                    "bim:record:upperBoundMm",
                    "double",
                    sdf::Value::Double(bound.max_mm),
                )?;
                edit::attr(
                    data,
                    path,
                    "bim:record:upperBoundToleranceMm",
                    "double",
                    sdf::Value::Double(bound.tolerance_mm),
                )?;
            }
            edit::attr(
                data,
                path,
                "bim:record:purpose",
                "token",
                sdf::Value::token(corner.purpose.token()),
            )?;
        }
        RecordPayload::DerivedRequirement(derived) => {
            let size = |data: &mut sdf::Data, name: &str, value: f64| {
                edit::attr(data, path, name, "double", sdf::Value::Double(value))
            };
            text_attr(data, path, "bim:record:target", &derived.target.to_string())?;
            // A size carries its axis and its value; a point, which has no axis, carries the
            // point of the body it measures and its coordinates.
            match derived.measure {
                DerivedMeasure::Extent { axis, required_mm } => {
                    edit::attr(
                        data,
                        path,
                        "bim:record:axis",
                        "token",
                        sdf::Value::token(axis.token()),
                    )?;
                    size(data, "bim:record:requiredMm", required_mm)?;
                }
                DerivedMeasure::Point {
                    of,
                    required: [x, y, z],
                } => {
                    edit::attr(
                        data,
                        path,
                        "bim:record:measure",
                        "token",
                        sdf::Value::token(of.token()),
                    )?;
                    edit::attr(
                        data,
                        path,
                        "bim:record:requiredPointMm",
                        "double3",
                        sdf::Value::vec3d(x, y, z),
                    )?;
                }
            }
            text_attr(data, path, "bim:record:rule", &derived.rule)?;
            strings(data, path, "bim:record:inputs", &derived.inputs)?;
            text_attr(data, path, "bim:record:result", &derived.result)?;
            size(data, "bim:record:toleranceMm", derived.tolerance_mm)?;
            text_attr(data, path, "bim:record:readFrom", &derived.read_from)?;
        }
    }
    Ok(())
}

/// The token of an optional `token` attribute: absent when the prim does not carry it.
fn optional_token<'a>(p: &'a Prim, name: &str) -> Result<Option<&'a str>, Diagnostic> {
    match p.properties.iter().find(|v| v.name == name) {
        None => Ok(None),
        Some(v) => match (&v.type_name, &v.value) {
            (ty, Some(Value::Text(s))) if ty == "token" => Ok(Some(s)),
            _ => Err(invalid()),
        },
    }
}

/// A required `double3` attribute as a world point.
fn point_of(p: &Prim, name: &str) -> Result<[f64; 3], Diagnostic> {
    let Value::Array(values) = p
        .properties
        .iter()
        .find(|v| v.name == name && v.type_name == "double3")
        .and_then(|v| v.value.as_ref())
        .ok_or_else(invalid)?
    else {
        return Err(invalid());
    };
    let mut out = [0.0; 3];
    if values.len() != out.len() {
        return Err(invalid());
    }
    for (slot, value) in out.iter_mut().zip(values) {
        let Value::Number(n) = value else {
            return Err(invalid());
        };
        *slot = *n;
    }
    Ok(out)
}

/// One `string` attribute.
fn text_attr(data: &mut sdf::Data, path: &str, name: &str, value: &str) -> Result<(), Diagnostic> {
    edit::attr(
        data,
        path,
        name,
        "string",
        sdf::Value::String(value.to_owned()),
    )
}

fn strings(
    data: &mut sdf::Data,
    path: &str,
    name: &str,
    values: &[impl std::fmt::Display],
) -> Result<(), Diagnostic> {
    edit::attr(
        data,
        path,
        name,
        "string[]",
        sdf::Value::StringVec(values.iter().map(|v| v.to_string()).collect()),
    )
}

fn text<'a>(p: &'a Prim, name: &str, ty: &str) -> Result<&'a str, Diagnostic> {
    match p
        .properties
        .iter()
        .find(|v| v.name == name && v.type_name == ty)
        .and_then(|v| v.value.as_ref())
    {
        Some(Value::Text(s)) => Ok(s),
        _ => Err(invalid()),
    }
}

fn strings_of(p: &Prim, name: &str) -> Result<Vec<String>, Diagnostic> {
    match p
        .properties
        .iter()
        .find(|v| v.name == name && v.type_name == "string[]")
        .and_then(|v| v.value.as_ref())
    {
        Some(Value::Array(v)) => {
            let mut out = Vec::with_capacity(v.len());
            for t in v {
                match t {
                    Value::Text(text) => out.push(text.to_owned()),
                    _ => return Err(invalid()),
                }
            }
            Ok(out)
        }
        _ => Err(invalid()),
    }
}

fn number(p: &Prim, name: &str) -> Result<f64, Diagnostic> {
    match p
        .properties
        .iter()
        .find(|v| v.name == name && v.type_name == "double")
        .and_then(|v| v.value.as_ref())
    {
        Some(Value::Number(n)) => Ok(*n),
        _ => Err(invalid()),
    }
}

fn element(text: &str) -> Result<ElementId, Diagnostic> {
    ElementId::parse(text).map_err(|_| fail(ErrorCode::InvalidId, "invalid record element id"))
}

fn pairs(texts: &[String]) -> Result<Vec<DeclaredConnection>, Diagnostic> {
    if texts.len() > MAX_CONNECTIONS {
        return Err(limit());
    }
    texts
        .iter()
        .map(|text| {
            let parts = text.split('|').collect::<Vec<_>>();
            let [a, b, kind] = parts.as_slice() else {
                return Err(invalid());
            };
            let kind = ConnectionKind::of_token(kind).ok_or_else(invalid)?;
            Ok(DeclaredConnection {
                a: element(a)?,
                b: element(b)?,
                kind,
            })
        })
        .collect()
}

/// Decode and validate one owned record (Q03).
pub fn read(p: &Prim) -> Result<Record, Diagnostic> {
    let id = element(text(p, "bim:id", "string")?)?;
    if text(p, "bim:discipline", "token")? != "steel" {
        return Err(unsupported());
    }
    let name = text(p, "bim:name", "string")?;
    if name.len() > 256 {
        return Err(limit());
    }
    let payload = match text(p, "bim:record:type", "token")? {
        kind @ ("review_note" | "missing_input" | "review_status") => RecordPayload::Review(
            beamcraft_model::record::review::Review::decode(
                kind,
                &strings_of(p, "bim:record:reviewV1")?,
            )
            .ok_or_else(invalid)?,
        ),
        "end_plate_v1" => {
            let fields = strings_of(p, "bim:record:scope")?;
            let [column, beam, plate, weld, group] = fields.as_slice() else {
                return Err(invalid());
            };
            RecordPayload::EndPlate(beamcraft_model::record::EndPlate {
                column: element(column)?,
                beam: element(beam)?,
                plate: element(plate)?,
                weld: element(weld)?,
                group: element(group)?,
            })
        }
        "rib_v1" => {
            let fields = strings_of(p, "bim:record:scope")?;
            let [owner, plate, weld] = fields.as_slice() else {
                return Err(invalid());
            };
            RecordPayload::Rib(Rib {
                owner: element(owner)?,
                plate: element(plate)?,
                weld: element(weld)?,
            })
        }
        "end_plate_sides_v1" => {
            let fields = strings_of(p, "bim:record:scope")?;
            let [first, second] = fields.as_slice() else {
                return Err(invalid());
            };
            RecordPayload::Sides(Sides {
                first: element(first)?,
                second: element(second)?,
            })
        }
        "base_plate_v1" => {
            let fields = strings_of(p, "bim:record:scope")?;
            let [column, plate, anchors] = fields.as_slice() else {
                return Err(invalid());
            };
            RecordPayload::BasePlate(BasePlate {
                column: element(column)?,
                plate: element(plate)?,
                anchors: element(anchors)?,
            })
        }
        "joint_intent" => {
            let scope = strings_of(p, "bim:record:scope")?;
            if scope.len() < 2 || scope.len() > MAX_SCOPE {
                return Err(limit());
            }
            let scope = scope
                .iter()
                .map(|t| element(t))
                .collect::<Result<Vec<_>, _>>()?;
            let mut connections = pairs(&strings_of(p, "bim:record:weldConnections")?)?;
            connections.extend(pairs(&strings_of(p, "bim:record:contactConnections")?)?);
            RecordPayload::JointIntent(JointIntent { scope, connections })
        }
        "gap_requirement" => RecordPayload::GapRequirement(GapRequirement {
            a: element(text(p, "bim:record:a", "string")?)?,
            b: element(text(p, "bim:record:b", "string")?)?,
            permitted_min_mm: number(p, "bim:record:permittedMinMm")?,
            permitted_max_mm: number(p, "bim:record:permittedMaxMm")?,
            tolerance_mm: number(p, "bim:record:toleranceMm")?,
        }),
        "corner_cut" => {
            let neighbours = strings_of(p, "bim:record:neighbours")?;
            let [a, b] = neighbours.as_slice() else {
                return Err(invalid());
            };
            let upper_bound = match p
                .properties
                .iter()
                .find(|v| v.name == "bim:record:upperBoundMm" && v.type_name == "double")
                .and_then(|v| v.value.as_ref())
            {
                Some(Value::Number(n)) => Some(UpperBound {
                    max_mm: *n,
                    tolerance_mm: number(p, "bim:record:upperBoundToleranceMm")?,
                }),
                None => None,
                _ => return Err(invalid()),
            };
            RecordPayload::CornerCut(CornerCutRequirement {
                target: element(text(p, "bim:record:target", "string")?)?,
                neighbours: [element(a)?, element(b)?],
                required_mm: number(p, "bim:record:requiredMm")?,
                tolerance_mm: number(p, "bim:record:toleranceMm")?,
                upper_bound,
                purpose: CutPurpose::of_token(text(p, "bim:record:purpose", "token")?)
                    .ok_or_else(invalid)?,
            })
        }
        "derived_requirement" => {
            let inputs = strings_of(p, "bim:record:inputs")?;
            if inputs.is_empty() || inputs.len() > MAX_DERIVED_INPUTS {
                return Err(limit());
            }
            // A record of the first slice names no measure: it is the size along its axis.
            let measure = match optional_token(p, "bim:record:measure")? {
                None => DerivedMeasure::Extent {
                    axis: ExtentAxis::of_token(text(p, "bim:record:axis", "token")?)
                        .ok_or_else(invalid)?,
                    required_mm: number(p, "bim:record:requiredMm")?,
                },
                Some(token) => DerivedMeasure::Point {
                    of: PointOf::of_token(token).ok_or_else(invalid)?,
                    required: point_of(p, "bim:record:requiredPointMm")?,
                },
            };
            RecordPayload::DerivedRequirement(DerivedRequirement {
                target: element(text(p, "bim:record:target", "string")?)?,
                rule: text(p, "bim:record:rule", "string")?.to_owned(),
                inputs,
                result: text(p, "bim:record:result", "string")?.to_owned(),
                measure,
                tolerance_mm: number(p, "bim:record:toleranceMm")?,
                read_from: text(p, "bim:record:readFrom", "string")?.to_owned(),
            })
        }
        _ => return Err(unsupported()),
    };
    let record = Record {
        id,
        name: name.to_owned(),
        payload,
    };
    validate_record(&record)?;
    Ok(record)
}

/// Read the owned records; validate the project-wide count.
pub fn read_records(prims: &[Prim]) -> Result<Vec<Record>, Diagnostic> {
    let mut out = Vec::new();
    for p in prims
        .iter()
        .filter(|p| !p.sources.is_empty() && p.sources.iter().all(|s| s.owned))
    {
        if text(p, "bim:elementKind", "token").ok() != Some("record") {
            continue;
        }
        if text(p, "bim:schemaVersion", "string")? != "0.1.0" {
            continue;
        }
        if out.len() >= beamcraft_model::record::MAX_RECORDS {
            return Err(limit());
        }
        out.push(read(p)?);
    }
    out.sort_by_key(|r| r.id);
    Ok(out)
}

/// The most end plates whose drilling one column hosts: the two faces of a joint.
const COLUMN_HOSTS: usize = 2;

/// The records of the built-in end plate family of one snapshot: the end plates by record
/// identity, and the ribs and the sides in identity order.
struct Family {
    plates: BTreeMap<ElementId, beamcraft_model::record::EndPlate>,
    ribs: Vec<(ElementId, Rib)>,
    sides: Vec<(ElementId, Sides)>,
}

/// The family of a snapshot; `None` when it holds no end plate, rib or sides record.
fn family(prims: &[Prim]) -> Result<Option<Family>, Diagnostic> {
    let mut family = Family {
        plates: BTreeMap::new(),
        ribs: Vec::new(),
        sides: Vec::new(),
    };
    for p in prims.iter().filter(|p| {
        !p.sources.is_empty()
            && p.sources.iter().all(|s| s.owned)
            && matches!(
                text(p, "bim:record:type", "token").ok(),
                Some("end_plate_v1" | "rib_v1" | "end_plate_sides_v1")
            )
    }) {
        let record = read(p)?;
        let id = record.id;
        match record.payload {
            RecordPayload::EndPlate(ep) => {
                family.plates.insert(id, ep);
            }
            RecordPayload::Rib(rib) => family.ribs.push((id, rib)),
            RecordPayload::Sides(sides) => family.sides.push((id, sides)),
            _ => return Err(invalid()),
        }
    }
    family.ribs.sort_by_key(|(id, _)| *id);
    family.sides.sort_by_key(|(id, _)| *id);
    Ok(
        (!family.plates.is_empty() || !family.ribs.is_empty() || !family.sides.is_empty())
            .then_some(family),
    )
}

/// An end plate is an explicit binding, never inferred from names. Check the
/// relationship graph on reopen as well as on candidate validation; the rib an end plate
/// owns and the two sides of a column are checked the same way.
pub(super) fn end_plate_links(prims: &[Prim]) -> Result<(), Diagnostic> {
    let Some(family) = family(prims)? else {
        return Ok(());
    };
    let by_id: BTreeMap<_, _> = prims
        .iter()
        .filter_map(|p| Some((p.element_id.as_deref()?, p)))
        .collect();
    let get = |id: ElementId, kind: &str| {
        let p = by_id
            .get(id.to_string().as_str())
            .copied()
            .ok_or_else(invalid)?;
        if p.sources.is_empty()
            || !p.sources.iter().all(|s| s.owned)
            || text(p, "bim:elementKind", "token")? != kind
        {
            return Err(invalid());
        }
        Ok(p)
    };
    // A connection joins the main part to the plate, in that order.
    let joins = |id: ElementId, main: &Prim, plate: &Prim| -> Result<(), Diagnostic> {
        let connection = get(id, "connection")?;
        let targets = connection
            .relationships
            .iter()
            .find(|r| r.name == "bim:connects")
            .ok_or_else(invalid)?;
        if !matches!(targets.targets.as_slice(), [a, b] if *a == main.path && *b == plate.path) {
            return Err(invalid());
        }
        Ok(())
    };
    let mut owned = std::collections::BTreeSet::new();
    let mut hosted: BTreeMap<ElementId, usize> = BTreeMap::new();
    for ep in family.plates.values() {
        let column = get(ep.column, "column")?;
        let beam = get(ep.beam, "beam")?;
        let plate = get(ep.plate, "plate")?;
        joins(ep.weld, beam, plate)?;
        joins(ep.group, column, plate)?;
        if ![ep.plate, ep.weld, ep.group]
            .into_iter()
            .all(|id| owned.insert(id))
        {
            return Err(fail(
                ErrorCode::DependencyConflict,
                "an end plate output already has an owner",
            ));
        }
        // A column is a drilling host. Its two faces carry the two sides of a joint: the
        // layout edit of one side rewrites the host's holes and keeps the other side's. A
        // third owner would have no face of its own.
        let hosts = hosted.entry(ep.column).or_default();
        if *hosts == COLUMN_HOSTS {
            return Err(fail(
                ErrorCode::DependencyConflict,
                "a column hosts the drilling of at most two end plates",
            ));
        }
        *hosts += 1;
    }
    let mut owners = std::collections::BTreeSet::new();
    for rib in family.ribs.iter().map(|(_, rib)| *rib) {
        let Some(ep) = family.plates.get(&rib.owner) else {
            return Err(invalid());
        };
        joins(rib.weld, get(ep.beam, "beam")?, get(rib.plate, "plate")?)?;
        if !owned.insert(rib.plate) || !owned.insert(rib.weld) || !owners.insert(rib.owner) {
            return Err(fail(
                ErrorCode::DependencyConflict,
                "a rib output already has an owner, or its end plate owns a rib already",
            ));
        }
    }
    let mut paired = std::collections::BTreeSet::new();
    for sides in family.sides.iter().map(|(_, sides)| *sides) {
        let (Some(first), Some(second)) = (
            family.plates.get(&sides.first),
            family.plates.get(&sides.second),
        ) else {
            return Err(invalid());
        };
        if first.column != second.column {
            return Err(fail(
                ErrorCode::DependencyConflict,
                "the two sides of a joint share one column",
            ));
        }
        if !paired.insert(sides.first) || !paired.insert(sides.second) {
            return Err(fail(
                ErrorCode::DependencyConflict,
                "an end plate has one other side",
            ));
        }
    }
    Ok(())
}

/// The one change set an end plate owner may authorize, judged by its keys. A layout edit
/// writes the group and the drilled hosts and nothing else. An extension edit of the plate
/// (issue 965) adds the plate's contour, and the line and the solid of its weld together or
/// neither: while the contact runs are the same the weld is not written at all. The contour
/// without the layout, a weld key on its own and any other key are refused. Answers whether
/// the batch is an extension edit.
fn owner_edit(
    keys: &std::collections::BTreeSet<(&str, &'static str)>,
    layout: &[(&str, &'static str); 5],
    contour: &(&str, &'static str),
    weld: &[(&str, &'static str); 2],
) -> Result<bool, Diagnostic> {
    let incomplete = || {
        fail(
            ErrorCode::DependencyConflict,
            "incomplete end plate layout change",
        )
    };
    if !layout.iter().all(|key| keys.contains(key)) {
        return Err(incomplete());
    }
    // Beyond the layout there is the contour, and the two weld keys or none of them.
    let mut beyond = 0;
    let mut welded = 0;
    for key in keys {
        if layout.contains(key) {
            continue;
        }
        beyond += 1;
        if weld.contains(key) {
            welded += 1;
        }
    }
    if beyond == 0 {
        return Ok(false);
    }
    if keys.contains(contour) && welded != 1 && beyond == 1 + welded {
        Ok(true)
    } else {
        Err(incomplete())
    }
}

/// Refuse any independent rewrite of a bound output or its geometry inputs.
/// A layout transaction may only regenerate the group and the drilled hosts. An extension
/// transaction of the plate (issue 965) also rewrites the plate's contour, and the line and the
/// solid of its weld, and nothing else.
/// A rib or sides edit may only rewrite each edited rib's contour and body and the
/// line and solid of its weld.
pub(super) fn guard_end_plates(
    prims: &[Prim],
    writes: &std::collections::BTreeSet<Footprint>,
    changes: &[Change],
    owner: Option<ElementId>,
) -> Result<Option<ElementId>, Diagnostic> {
    let not_found = || fail(ErrorCode::NotFound, "end plate owner not found");
    let Some(family) = family(prims)? else {
        return if owner.is_none() {
            Ok(None)
        } else {
            Err(not_found())
        };
    };
    let mut drilling_host = None;
    let mut found = owner.is_none();
    for (record, ep) in &family.plates {
        // Every owner edit reads the joint's workshop assembly: its main part must
        // stay the beam, and no detach exists in this slice. An independent rewrite
        // of the assembly would brick the owner, so it is guarded like a role.
        let beam = prims
            .iter()
            .find(|q| q.element_id.as_deref() == Some(ep.beam.to_string().as_str()))
            .ok_or_else(invalid)?;
        let targets = beam
            .relationships
            .iter()
            .find(|r| r.name == "bim:partOf")
            .map(|r| r.targets.as_slice())
            .ok_or_else(invalid)?;
        let [parent] = targets else {
            return Err(invalid());
        };
        let assembly = prims
            .iter()
            .find(|q| q.path == *parent)
            .and_then(|q| q.element_id.as_deref())
            .ok_or_else(invalid)
            .and_then(element)?;
        let editing = owner == Some(*record);
        found |= editing;
        // An extension edit (issue 965) rewrites the plate's contour and its weld besides the
        // layout; the contour change it carries is what tells it from a layout edit.
        let mut extensions = false;
        if editing {
            // A caller cannot use an owner id to authorize a move, deletion,
            // different host or partial replacement of the pattern.
            let column = ep.column.to_string();
            let plate = ep.plate.to_string();
            let group = ep.group.to_string();
            let weld = ep.weld.to_string();
            let layout = [
                (group.as_str(), "steel:bolt"),
                (plate.as_str(), "steel:hole"),
                (plate.as_str(), "derived"),
                (column.as_str(), "steel:mhole"),
                (column.as_str(), "derived"),
            ];
            let contour = (plate.as_str(), "steel:plate:contourPointsMm");
            let weld_writes = [(weld.as_str(), "steel:weld"), (weld.as_str(), "derived")];
            let keys = changes
                .iter()
                .map(Change::key)
                .collect::<std::collections::BTreeSet<_>>();
            extensions = owner_edit(&keys, &layout, &contour, &weld_writes)?;
            // Only a complete, validated layout transaction may share its
            // column's drilling write with another component guard. An extension edit
            // writes the same two keys on the column, so it shares the same way.
            drilling_host = Some(ep.column);
        }
        // The other side of the same column: the layout edit of the editing owner rewrites
        // the drilling host they share and keeps this side's holes. Nothing else of this
        // side moves with it.
        let shared = !editing
            && owner
                .and_then(|owner| family.plates.get(&owner))
                .is_some_and(|other| other.column == ep.column);
        for id in ep.roles().into_iter().chain([*record, assembly]) {
            if editing && [ep.column, ep.plate, ep.group].contains(&id)
                || (extensions && id == ep.weld)
            {
                continue;
            }
            if shared && id == ep.column {
                continue;
            }
            let identity = id.to_string();
            if writes.iter().any(|write| {
                write.identity == identity
                    && !matches!(write.group, Group::Attributes | Group::Label)
            }) {
                return Err(fail(
                    ErrorCode::DependencyConflict,
                    "end plate is driven: edit the owner layout",
                ));
            }
        }
    }
    found |= family.ribs.iter().any(|(id, _)| owner == Some(*id))
        || family.sides.iter().any(|(id, _)| owner == Some(*id));
    // The written keys of the whole transaction, and the keys the edited ribs may write.
    let keys = changes
        .iter()
        .map(Change::key)
        .collect::<std::collections::BTreeSet<_>>();
    let mut allowed: Vec<(String, &'static str)> = Vec::new();
    // A sides record edits the rib of each of its two owners in the same transaction.
    let pair = owner
        .and_then(|owner| family.sides.iter().find(|(id, _)| *id == owner))
        .map(|(_, sides)| *sides);
    for (record, rib) in &family.ribs {
        let edits = owner == Some(*record)
            || pair.is_some_and(|pair| [pair.first, pair.second].contains(&rib.owner));
        if !edits {
            let written = |id: ElementId| {
                writes.iter().any(|write| {
                    write.identity == id.to_string()
                        && !matches!(write.group, Group::Attributes | Group::Label)
                })
            };
            if [rib.owner, rib.plate, rib.weld, *record]
                .into_iter()
                .any(written)
            {
                return Err(fail(
                    ErrorCode::DependencyConflict,
                    "rib is driven: edit it through its owner record",
                ));
            }
            continue;
        }
        let plate = rib.plate.to_string();
        let weld = rib.weld.to_string();
        let has = |id: &str, group: &str| keys.contains(&(id, group));
        // The contour and the body of every edited rib are rewritten; its weld changes
        // with its line, which is written whole or not at all.
        if !has(&plate, "steel:plate:contourPointsMm")
            || !has(&plate, "derived")
            || has(&weld, "steel:weld") != has(&weld, "derived")
        {
            return Err(fail(ErrorCode::DependencyConflict, "incomplete rib change"));
        }
        allowed.extend([
            (plate.clone(), "steel:plate:contourPointsMm"),
            (plate, "derived"),
            (weld.clone(), "steel:weld"),
            (weld, "derived"),
        ]);
    }
    if !allowed.is_empty()
        && !keys
            .iter()
            .all(|key| allowed.iter().any(|k| k.0 == key.0 && k.1 == key.1))
    {
        return Err(fail(ErrorCode::DependencyConflict, "incomplete rib change"));
    }
    // A sides record as owner edits the rib of each of its sides: a pair without a rib edits
    // nothing, so nothing may be written in its name.
    if pair.is_some() && allowed.is_empty() {
        return Err(fail(ErrorCode::DependencyConflict, "incomplete rib change"));
    }
    for (record, sides) in &family.sides {
        if owner != Some(*record)
            && [sides.first, sides.second, *record].into_iter().any(|id| {
                writes.iter().any(|write| {
                    write.identity == id.to_string()
                        && !matches!(write.group, Group::Attributes | Group::Label)
                })
            })
        {
            return Err(fail(
                ErrorCode::DependencyConflict,
                "the sides of a joint are declared; there is no detach",
            ));
        }
    }
    if !found {
        return Err(not_found());
    }
    Ok(drilling_host)
}

/// A base plate is an explicit binding, never inferred from names: the column is a column,
/// the plate is a plate, and the anchors role is a group of anchor rods that drills the plate
/// alone — an ordinary bolt group there would be a bolt called an anchor. Checked on reopen
/// as well as on candidate validation.
pub(super) fn base_plate_links(prims: &[Prim]) -> Result<(), Diagnostic> {
    if !prims
        .iter()
        .any(|p| text(p, "bim:record:type", "token").ok() == Some("base_plate_v1"))
    {
        return Ok(());
    }
    let by_id: BTreeMap<_, _> = prims
        .iter()
        .filter_map(|p| Some((p.element_id.as_deref()?, p)))
        .collect();
    let records = read_records(prims)?;
    let mut owned = std::collections::BTreeSet::new();
    // A component output has one owner across families, not merely within each family.
    // An end plate's column is a drilling host, not its output; it may still host a base plate.
    for record in &records {
        match &record.payload {
            RecordPayload::EndPlate(ep) => owned.extend([ep.plate, ep.weld, ep.group]),
            RecordPayload::Rib(rib) => owned.extend([rib.plate, rib.weld]),
            _ => {}
        }
    }
    for record in records {
        let RecordPayload::BasePlate(bp) = record.payload else {
            continue;
        };
        let get = |id: ElementId, kind: &str| {
            let p = by_id
                .get(id.to_string().as_str())
                .copied()
                .ok_or_else(invalid)?;
            if p.sources.is_empty()
                || !p.sources.iter().all(|s| s.owned)
                || text(p, "bim:elementKind", "token")? != kind
            {
                return Err(invalid());
            }
            Ok(p)
        };
        get(bp.column, "column")?;
        let plate = get(bp.plate, "plate")?;
        let group = get(bp.anchors, "connection")?;
        let targets = group
            .relationships
            .iter()
            .find(|r| r.name == "bim:connects")
            .ok_or_else(invalid)?;
        if !matches!(targets.targets.as_slice(), [a] if *a == plate.path)
            || !places_anchors(group, prims)?
        {
            return Err(fail(
                ErrorCode::InvalidArgument,
                "the anchors of a base plate are anchor rods that drill the plate alone",
            ));
        }
        if ![bp.column, bp.plate, bp.anchors]
            .into_iter()
            .all(|id| owned.insert(id))
        {
            return Err(fail(
                ErrorCode::DependencyConflict,
                "a base plate output or its column already has an owner",
            ));
        }
    }
    Ok(())
}

/// Whether a connection is a group of anchor rods: the definition it pins is of the
/// anchor kind. The definition is read through the seam that verifies a pinned one.
fn places_anchors(group: &Prim, prims: &[Prim]) -> Result<bool, Diagnostic> {
    let digest = match group
        .properties
        .iter()
        .find(|v| v.name == "steel:bolt:fastener")
        .and_then(|v| v.value.as_ref())
    {
        Some(Value::Text(text)) => match text.parse::<beamcraft_model::digest::ContentDigest>() {
            Ok(digest) => digest,
            Err(_) => return Ok(false),
        },
        _ => return Ok(false),
    };
    let definition =
        super::validate::resource(prims, digest, &["fastener"], DefinitionCategory::Fastener)?;
    Ok(text(definition, "steel:fastener:kind", "token")? == "anchor")
}

/// The base plate binding records of a stage.
fn base_plates(prims: &[Prim]) -> Result<Vec<Record>, Diagnostic> {
    prims
        .iter()
        .filter(|p| {
            !p.sources.is_empty()
                && p.sources.iter().all(|s| s.owned)
                && text(p, "bim:record:type", "token").ok() == Some("base_plate_v1")
        })
        .map(read)
        .collect()
}

/// Whether a transaction places a bolt group: it replaces the authored inputs of one, or
/// creates an element that carries them.
fn places_group(changes: &[Change]) -> bool {
    changes.iter().any(|change| match change {
        Change::Discipline(hook) => hook.0.group_key() == "steel:bolt",
        Change::Create(element) => matches!(
            &element.shape,
            Shape::Discipline(hook)
                if hook.0.attributes().iter().any(|(name, _)| name.starts_with("steel:bolt:"))
        ),
        _ => false,
    })
}

/// Whether a transaction places a bolt group and writes nothing to the column but its
/// member-hole record and the mesh derived from it: those holes are the group's own output,
/// whichever component of the column is bound first.
fn drills_column(changes: &[Change], column: &str) -> bool {
    let keys = changes
        .iter()
        .map(Change::key)
        .collect::<std::collections::BTreeSet<_>>();
    let on_column = || {
        keys.iter()
            .filter(|(id, _)| *id == column)
            .map(|(_, key)| *key)
    };
    places_group(changes)
        && on_column().any(|key| key == "steel:mhole")
        && on_column().all(|key| matches!(key, "steel:mhole" | "derived"))
}

/// Refuse any independent rewrite of a bound base plate's plate, anchor group or column.
/// A layout transaction of the owner may only regenerate the anchor group and the drilled
/// plate. It stands beside the end plate guard and shares none of its code: the two
/// components are guarded apart.
fn guard_base_plates(
    records: &[Record],
    writes: &std::collections::BTreeSet<Footprint>,
    changes: &[Change],
    owner: Option<ElementId>,
    end_plate_drilling_host: Option<ElementId>,
) -> Result<(), Diagnostic> {
    let mut found = owner.is_none();
    for record in records {
        let RecordPayload::BasePlate(bp) = record.payload else {
            return Err(invalid());
        };
        let editing = owner == Some(record.id);
        found |= editing;
        if editing {
            // A caller cannot use an owner id to authorize a move, deletion, a different
            // host or a partial replacement of the pattern.
            let plate = bp.plate.to_string();
            let anchors = bp.anchors.to_string();
            let keys = changes
                .iter()
                .map(Change::key)
                .collect::<std::collections::BTreeSet<_>>();
            if keys
                != std::collections::BTreeSet::from([
                    (anchors.as_str(), "steel:bolt"),
                    (plate.as_str(), "steel:hole"),
                    (plate.as_str(), "derived"),
                ])
            {
                return Err(fail(
                    ErrorCode::DependencyConflict,
                    "incomplete base plate layout change",
                ));
            }
        }
        for id in bp.roles().into_iter().chain([record.id]) {
            if editing && [bp.plate, bp.anchors].contains(&id) {
                continue;
            }
            let identity = id.to_string();
            // The column may also carry an end plate. Its owner has already
            // passed the exact layout-key check (member holes and mesh only on
            // this column). A group that is no owner's yet drills the column the
            // same way, so the end plate of a column that was bound to its base
            // plate first can still be created (issue 983): those holes are the
            // group's own output, never an edit of the base plate. No direct
            // shape, placement or lifecycle edit gains authority, and the base
            // plate and its anchors remain guarded.
            let shared_drilling = id == bp.column
                && (end_plate_drilling_host == Some(id) || drills_column(changes, &identity));
            if writes.iter().any(|write| {
                write.identity == identity
                    && !matches!(write.group, Group::Attributes | Group::Label)
                    && !(shared_drilling
                        && matches!(write.group, Group::ShapeInputs | Group::Derived))
            }) {
                return Err(fail(
                    ErrorCode::DependencyConflict,
                    "base plate is driven: edit the owner layout",
                ));
            }
        }
    }
    if !found {
        return Err(fail(ErrorCode::NotFound, "base plate owner not found"));
    }
    Ok(())
}

/// Refuse every independent write to a driven component, and check that a write naming an
/// owner is one complete owner edit of that owner's component.
pub(super) fn guard_owners(
    prims: &[Prim],
    writes: &std::collections::BTreeSet<Footprint>,
    changes: &[Change],
    owner: Option<ElementId>,
) -> Result<(), Diagnostic> {
    // The owner of a base plate edit writes no end plate role, so for the end plate guard the
    // edit is any other write. An owner that is no record at all is refused there, as before.
    let records = base_plates(prims)?;
    let base_plate = owner.is_some_and(|id| records.iter().any(|record| record.id == id));
    let end_plate_drilling_host = guard_end_plates(
        prims,
        writes,
        changes,
        if base_plate { None } else { owner },
    )?;
    if records.is_empty() {
        return Ok(());
    }
    guard_base_plates(
        &records,
        writes,
        changes,
        if base_plate { owner } else { None },
        end_plate_drilling_host,
    )
}

#[cfg(test)]
mod owner_edit_tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::{Diagnostic, owner_edit};
    use beamcraft_model::error::ErrorCode;
    use std::collections::BTreeSet;

    type Key = (&'static str, &'static str);

    const COLUMN: &str = "019a7bf0-0000-7000-8000-000000000101";
    const BEAM: &str = "019a7bf0-0000-7000-8000-000000000102";
    const PLATE: &str = "019a7bf0-0000-7000-8000-000000000103";
    const WELD: &str = "019a7bf0-0000-7000-8000-000000000104";
    const GROUP: &str = "019a7bf0-0000-7000-8000-000000000105";
    const CONTOUR: Key = (PLATE, "steel:plate:contourPointsMm");
    const WELD_LINE: Key = (WELD, "steel:weld");
    const WELD_SOLID: Key = (WELD, "derived");

    /// Judges the layout of one owner with `extra` keys beyond it. Without `whole`, one
    /// drilling key of the column is missing from the layout.
    fn judge(extra: &[Key], whole: bool) -> Result<bool, Diagnostic> {
        let layout: [Key; 5] = [
            (GROUP, "steel:bolt"),
            (PLATE, "steel:hole"),
            (PLATE, "derived"),
            (COLUMN, "steel:mhole"),
            (COLUMN, "derived"),
        ];
        let mut keys: BTreeSet<Key> = layout
            .iter()
            .filter(|key| whole || *key != &(COLUMN, "steel:mhole"))
            .copied()
            .collect();
        keys.extend(extra.iter().copied());
        owner_edit(&keys, &layout, &CONTOUR, &[WELD_LINE, WELD_SOLID])
    }

    /// The refusal keeps its own code and message: `DEPENDENCY_CONFLICT`, the incomplete
    /// layout change, under no rule.
    fn refused(result: Result<bool, Diagnostic>) {
        let error = result.expect_err("refused");
        assert_eq!(error.code, ErrorCode::DependencyConflict);
        assert_eq!(error.message, "incomplete end plate layout change");
        assert!(error.rule_id.is_none());
    }

    #[test]
    fn a_layout_edit_or_a_whole_extension_edit_is_admitted() {
        assert!(!judge(&[], true).unwrap(), "the layout alone");
        assert!(judge(&[CONTOUR], true).unwrap(), "the weld keeps its line");
        assert!(
            judge(&[CONTOUR, WELD_LINE, WELD_SOLID], true).unwrap(),
            "the line and the solid of the weld together"
        );
    }

    #[test]
    fn a_weld_key_on_its_own_is_refused_by_its_code_and_message() {
        refused(judge(&[CONTOUR, WELD_LINE], true));
        refused(judge(&[CONTOUR, WELD_SOLID], true));
        // The weld without the contour is not an extension edit either.
        refused(judge(&[WELD_LINE], true));
        refused(judge(&[WELD_SOLID], true));
        refused(judge(&[WELD_LINE, WELD_SOLID], true));
    }

    #[test]
    fn any_other_key_or_a_missing_layout_key_is_refused() {
        refused(judge(&[CONTOUR, (BEAM, "derived")], true));
        refused(judge(&[CONTOUR, (PLATE, "steel:plate:thicknessMm")], true));
        refused(judge(&[], false));
        refused(judge(&[CONTOUR], false));
    }
}

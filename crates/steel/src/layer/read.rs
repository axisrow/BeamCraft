// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! The steel readers of a stored layer (#388 slice): the loaded-content checks of a plate's
//! contour, holes, hole records, member-hole records and cut records, the connection checks,
//! the cross-element `bim:connects` rules and the cut-record admission. Extracted from the
//! platform's `validate.rs` unchanged; the discipline reversal moved them to `crates/steel`,
//! where the discipline's hooks answer the platform's questions with them.

use super::definition::{
    FastenerDef, PROFILE_KINDS, RectangleProfileDef, SectionProfileDef, read_definition,
};
use super::{BoltGroup, GrooveRecord, WeldPath};
use crate::model::command::{CutRecord, Groove, WeldLocation, WeldSide, WeldSpec, WeldType};
use crate::model::edge_cut::{EdgeCut, EdgeEnd, EdgeShape};
use crate::model::{command::KeepSide, fastener::FastenerKind, fastener::FastenerSpec};
use beamcraft_layer_engine::authored::seam::read::{
    cap, definition, finite, link, number, optional, optional_number, points, relationship,
    required, resource, supported_kind, text,
};
use beamcraft_layer_engine::authored::{Definition, cut_history, invalid, is_part_kind};
use beamcraft_layer_engine::{Diagnostic, Prim, Value, corrupt, fail, limit, unsupported, uuid7};
use beamcraft_model::digest::ContentDigest;
use beamcraft_model::error::ErrorCode;
use beamcraft_model::id::{ElementId, OpId};
use beamcraft_model::limits::{
    MAX_MEMBER_PATH_POINTS, MAX_RELATIONSHIP_TARGETS, MAX_WELD_PATH_POINTS, MIN_WELD_SEGMENT_MM,
};
use beamcraft_model::prim::DefinitionCategory;
use std::collections::BTreeMap;

pub(super) fn norm([x, y, z]: [f64; 3]) -> f64 {
    ((x * x + y * y) + z * z).sqrt()
}
pub(super) fn difference([x, y, z]: [f64; 3], [a, b, c]: [f64; 3]) -> [f64; 3] {
    [x - a, y - b, z - c]
}
/// The stored face contours of a lofted plate (A11): the shared coordinate cap and the
/// vertex-count bounds of the schema descriptor. Winding, planarity, simplicity and the
/// equal vertex count of the loft correspondence are the engine's evaluation decision.
pub(super) fn lofted_plate(start: &[[f64; 3]], end: &[[f64; 3]]) -> Result<(), Diagnostic> {
    cap(start.iter().flatten().copied(), 1e9)?;
    cap(end.iter().flatten().copied(), 1e9)?;
    let span = |points: &[[f64; 3]]| -> f64 {
        let Some(&first) = points.first() else {
            return 0.0;
        };
        let mut size = 0.0;
        for &p in points {
            let n = norm(difference(p, first));
            if n > size {
                size = n;
            }
        }
        size
    };
    if start.len() < 3 || start.len() != end.len() || span(start).max(span(end)) > 2e6 {
        return Err(invalid());
    }
    Ok(())
}

pub(super) fn plate(points: &[[f64; 3]], thickness: f64) -> Result<(), Diagnostic> {
    cap(points.iter().flatten().copied(), 1e9)?;
    cap([thickness], 1e6)?;
    let Some(&first) = points.first() else {
        return Err(invalid());
    };
    let mut size = 0.0;
    for &p in points {
        let n = norm(difference(p, first));
        if n > size {
            size = n;
        }
    }
    if size > 2e6 {
        return Err(limit());
    }
    let eps = 0.001f64.max(size / 4194304.0);
    let mut too_small = points.len() < 3 || thickness < eps;
    for (&p, &q) in points
        .iter()
        .zip(points.iter().cycle().skip(1))
        .take(points.len())
    {
        let length = norm(difference(q, p));
        if length > 1e6 {
            return Err(limit());
        }
        if length < eps {
            too_small = true;
        }
    }
    if too_small {
        return Err(invalid());
    }
    // Planarity, exact topology and rectangle support are deliberately the engine's F06 gate.
    Ok(())
}

/// The optional through-hole polygons of a loaded plate: either both attributes or neither, the
/// counts add up to the points, every hole has at least three points, and the totals are capped.
pub(super) fn plate_holes(prim: &Prim) -> Result<Vec<Vec<[f64; 3]>>, Diagnostic> {
    let present = |name: &str| prim.properties.iter().any(|p| p.name == name);
    let (has_points, has_counts) = (
        present("steel:plate:holePointsMm"),
        present("steel:plate:holeVertexCounts"),
    );
    if !has_points && !has_counts {
        return Ok(Vec::new());
    }
    if has_points != has_counts {
        return Err(invalid());
    }
    let points = points(prim, "steel:plate:holePointsMm")?;
    let Value::Array(counts) = required(prim, "steel:plate:holeVertexCounts", "int[]")? else {
        return Err(invalid());
    };
    if counts.len() > MAX_HOLES || points.len() > MAX_HOLES * MAX_HOLE_POINTS {
        return Err(limit());
    }
    cap(points.iter().flatten().copied(), 1e9)?;
    let mut holes = Vec::with_capacity(counts.len());
    let mut at = 0usize;
    for count in counts {
        let n = match count {
            Value::Int(n) => usize::try_from(*n).map_err(|_| invalid())?,
            _ => return Err(invalid()),
        };
        if !(3..=MAX_HOLE_POINTS).contains(&n) {
            return Err(invalid());
        }
        let end = at.checked_add(n).ok_or_else(invalid)?;
        holes.push(points.get(at..end).ok_or_else(invalid)?.to_vec());
        at = end;
    }
    if at != points.len() || holes.iter().flatten().any(|p| p[2] != 0.0) {
        return Err(invalid());
    }
    Ok(holes)
}

/// The optional through-hole operation records of a loaded plate (A04): all four attributes or
/// none, the counts add up to the points, every polygon has at least three in-cap points with
/// every `z` zero, there is one full UUIDv7 and one strictly increasing non-negative ordinal
/// per polygon, and the totals are capped. Winding, placement and clearance are the engine's
/// decision on replay, never re-derived here.
pub(super) fn plate_hole_records(prim: &Prim) -> Result<(), Diagnostic> {
    let present = |name: &str| prim.properties.iter().any(|p| p.name == name);
    let names = [
        "steel:hole:pointsMm",
        "steel:hole:vertexCounts",
        "steel:hole:operationIds",
        "steel:hole:ordinals",
        "steel:hole:kinds",
        "steel:hole:axisDirections",
        "steel:hole:generatedBy",
    ];
    let declared: Vec<bool> = names.iter().map(|name| present(name)).collect();
    if declared.iter().all(|seen| !seen) {
        return Ok(());
    }
    if !declared.iter().all(|seen| *seen) {
        return Err(invalid());
    }
    let Value::Array(counts) = required(prim, "steel:hole:vertexCounts", "int[]")? else {
        return Err(invalid());
    };
    let Value::Array(ids) = required(prim, "steel:hole:operationIds", "string[]")? else {
        return Err(invalid());
    };
    let Value::Array(ordinals) = required(prim, "steel:hole:ordinals", "int[]")? else {
        return Err(invalid());
    };
    let Value::Array(kinds) = required(prim, "steel:hole:kinds", "token[]")? else {
        return Err(invalid());
    };
    let Value::Array(axes) = required(prim, "steel:hole:axisDirections", "double3[]")? else {
        return Err(invalid());
    };
    let Value::Array(owners) = required(prim, "steel:hole:generatedBy", "string[]")? else {
        return Err(invalid());
    };
    if counts.len() > MAX_HOLES
        || counts.len() != ids.len()
        || counts.len() != ordinals.len()
        || counts.len() != kinds.len()
        || counts.len() != axes.len()
        || counts.len() != owners.len()
    {
        return Err(invalid());
    }
    // Every generated record names its full generating bolt group; a hand-placed hole stores
    // the empty string (A14.4).
    for owner in owners {
        let Value::Text(owner) = owner else {
            return Err(invalid());
        };
        if !owner.is_empty() && !uuid7(owner) {
            return Err(invalid());
        }
    }
    // Each record's prism axis is finite and in cap, unit with a positive Z part: the
    // vertical kinds store the +Z, a part cut stores its leaning axis.
    let axes = points(prim, "steel:hole:axisDirections")?;
    if axes.len() != counts.len() {
        return Err(invalid());
    }
    for axis in &axes {
        let [x, y, z] = *axis;
        if !(x.is_finite() && y.is_finite() && z.is_finite()) {
            return Err(invalid());
        }
        let norm = (x * x + y * y + z * z).sqrt();
        if !((norm - 1.0).abs() <= 1e-6 && z > 0.0) {
            return Err(invalid());
        }
    }
    let points = points(prim, "steel:hole:pointsMm")?;
    if points.len() > MAX_HOLES * MAX_HOLE_POINTS {
        return Err(limit());
    }
    cap(points.iter().flatten().copied(), 1e9)?;
    let mut at = 0usize;
    let mut last: Option<i64> = None;
    for count in counts {
        let n = match count {
            Value::Int(n) => usize::try_from(*n).map_err(|_| invalid())?,
            _ => return Err(invalid()),
        };
        if !(3..=MAX_HOLE_POINTS).contains(&n) {
            return Err(invalid());
        }
        let end = at.checked_add(n).ok_or_else(invalid)?;
        let hole = points.get(at..end).ok_or_else(invalid)?;
        if hole.iter().any(|p| p[2] != 0.0) {
            return Err(invalid());
        }
        at = end;
    }
    if at != points.len() {
        return Err(invalid());
    }
    for (id, ordinal) in ids.iter().zip(ordinals.iter()) {
        let Value::Text(id) = id else {
            return Err(invalid());
        };
        if !uuid7(id) {
            return Err(invalid());
        }
        let Value::Int(n) = ordinal else {
            return Err(invalid());
        };
        if *n < 0 || last.is_some_and(|seen| *n <= seen) {
            return Err(invalid());
        }
        last = Some(*n);
    }
    for kind in kinds {
        let Value::Text(kind) = kind else {
            return Err(invalid());
        };
        if crate::model::command::HoleKind::parse(kind).is_none() {
            return Err(invalid());
        }
    }
    Ok(())
}
/// Most through holes of one plate and most points of one hole.
pub(super) const MAX_HOLES: usize = 64;
pub(super) const MAX_HOLE_POINTS: usize = 1024;

/// The optional member-hole operation records of a loaded beam or column (A04.2): all eleven
/// attributes or none, the counts add up to the points, every polygon has at least three
/// in-cap points with every `z` zero, there is one full UUIDv7 and one strictly increasing
/// non-negative ordinal per polygon, each axis point is finite and in cap, each axis direction
/// is finite, in cap and stays in the section plane with a nonzero transverse part for the
/// vertical kinds while a part cut may lean along the member (the
/// magnitude names nothing; the replay normalizes the axis line), each extent is `through`
/// (zero range) or a `from < to` range, and every generated record names its full generating
/// bolt group while a hand-placed hole stores the empty string. Winding, placement and fit are
/// the engine's decision on replay, never re-derived here.
pub(super) fn member_hole_records(prim: &Prim) -> Result<(), Diagnostic> {
    let present = |name: &str| prim.properties.iter().any(|p| p.name == name);
    let names = [
        "steel:mhole:pointsMm",
        "steel:mhole:vertexCounts",
        "steel:mhole:operationIds",
        "steel:mhole:ordinals",
        "steel:mhole:kinds",
        "steel:mhole:axisPointsMm",
        "steel:mhole:axisDirections",
        "steel:mhole:extents",
        "steel:mhole:extentFromMm",
        "steel:mhole:extentToMm",
        "steel:mhole:generatedBy",
        "steel:mhole:kinds",
    ];
    let declared: Vec<bool> = names.iter().map(|name| present(name)).collect();
    if declared.iter().all(|seen| !seen) {
        return Ok(());
    }
    if !declared.iter().all(|seen| *seen) {
        return Err(invalid());
    }
    let Value::Array(counts) = required(prim, "steel:mhole:vertexCounts", "int[]")? else {
        return Err(invalid());
    };
    let Value::Array(ids) = required(prim, "steel:mhole:operationIds", "string[]")? else {
        return Err(invalid());
    };
    let Value::Array(ordinals) = required(prim, "steel:mhole:ordinals", "int[]")? else {
        return Err(invalid());
    };
    let Value::Array(extents) = required(prim, "steel:mhole:extents", "token[]")? else {
        return Err(invalid());
    };
    let Value::Array(from) = required(prim, "steel:mhole:extentFromMm", "double[]")? else {
        return Err(invalid());
    };
    let Value::Array(to) = required(prim, "steel:mhole:extentToMm", "double[]")? else {
        return Err(invalid());
    };
    let Value::Array(owners) = required(prim, "steel:mhole:generatedBy", "string[]")? else {
        return Err(invalid());
    };
    let Value::Array(kinds) = required(prim, "steel:mhole:kinds", "token[]")? else {
        return Err(invalid());
    };
    if counts.len() > MAX_HOLES
        || counts.len() != ids.len()
        || counts.len() != ordinals.len()
        || counts.len() != kinds.len()
        || counts.len() != extents.len()
        || counts.len() != from.len()
        || counts.len() != to.len()
        || counts.len() != owners.len()
        || counts.len() != kinds.len()
    {
        return Err(invalid());
    }
    // Every record names a served kind: a fastener hole, a polygon cut or a part cut.
    for kind in kinds {
        let Value::Text(kind) = kind else {
            return Err(invalid());
        };
        if crate::model::command::MemberHoleKind::parse(kind).is_none() {
            return Err(invalid());
        }
    }
    // Every generated record names its full generating bolt group; a hand-placed hole stores
    // the empty string (the F06 member-hole amendment section 3).
    for owner in owners {
        let Value::Text(owner) = owner else {
            return Err(invalid());
        };
        if !owner.is_empty() && !uuid7(owner) {
            return Err(invalid());
        }
    }
    // Every record kind is the amendment's hole token or the A13 polygon-cut one.
    for kind in kinds {
        let Value::Text(kind) = kind else {
            return Err(invalid());
        };
        if crate::model::command::MemberHoleKind::parse(kind).is_none() {
            return Err(invalid());
        }
    }
    let polygons = points(prim, "steel:mhole:pointsMm")?;
    let axis = points(prim, "steel:mhole:axisPointsMm")?;
    let directions = points(prim, "steel:mhole:axisDirections")?;
    if axis.len() != counts.len() || directions.len() != counts.len() {
        return Err(invalid());
    }
    if polygons.len() > MAX_HOLES * MAX_HOLE_POINTS {
        return Err(limit());
    }
    cap(polygons.iter().flatten().copied(), 1e9)?;
    cap(axis.iter().flatten().copied(), 1e9)?;
    cap(directions.iter().flatten().copied(), 1e9)?;
    // Each axis direction stays finite and nonzero. A hole or a polygon cut keeps the
    // member's section plane with a nonzero transverse part (G14.2); a part cut may lean
    // along the member (the replay normalizes the axis line, so the magnitude names
    // nothing and a purely axial one refuses there).
    for (direction, kind) in directions.iter().zip(kinds.iter()) {
        let Value::Text(kind) = kind else {
            return Err(invalid());
        };
        let [u, v, w] = *direction;
        let finite_nonzero =
            u.is_finite() && v.is_finite() && w.is_finite() && (u != 0.0 || v != 0.0 || w != 0.0);
        let served = match crate::model::command::MemberHoleKind::parse(kind) {
            Some(crate::model::command::MemberHoleKind::PartCut) => finite_nonzero,
            _ => w == 0.0 && (u != 0.0 || v != 0.0) && u.is_finite() && v.is_finite(),
        };
        if !served {
            return Err(invalid());
        }
    }
    let mut at = 0usize;
    for count in counts {
        let n = match count {
            Value::Int(n) => usize::try_from(*n).map_err(|_| invalid())?,
            _ => return Err(invalid()),
        };
        if !(3..=MAX_HOLE_POINTS).contains(&n) {
            return Err(invalid());
        }
        let end = at.checked_add(n).ok_or_else(invalid)?;
        let hole = polygons.get(at..end).ok_or_else(invalid)?;
        if hole.iter().any(|p| p[2] != 0.0) {
            return Err(invalid());
        }
        at = end;
    }
    if at != polygons.len() {
        return Err(invalid());
    }
    let double = |value: &&Value| match value {
        Value::Number(v) => Some(*v),
        _ => None,
    };
    let mut last: Option<i64> = None;
    for (((id, ordinal), extent), (start, end)) in ids
        .iter()
        .zip(ordinals.iter())
        .zip(extents.iter())
        .zip(from.iter().zip(to.iter()))
    {
        let Value::Text(id) = id else {
            return Err(invalid());
        };
        if !uuid7(id) {
            return Err(invalid());
        }
        let Value::Int(n) = ordinal else {
            return Err(invalid());
        };
        if *n < 0 || last.is_some_and(|seen| *n <= seen) {
            return Err(invalid());
        }
        last = Some(*n);
        let Value::Text(extent) = extent else {
            return Err(invalid());
        };
        let (Some(start), Some(end)) = (double(&start), double(&end)) else {
            return Err(invalid());
        };
        if extent == "through" {
            if start != 0.0 || end != 0.0 {
                return Err(invalid());
            }
        } else if extent == "range" {
            if start >= end {
                return Err(invalid());
            }
            cap([start, end], 1e9)?;
        } else {
            return Err(invalid());
        }
    }
    Ok(())
}

/// The owned plane-cut records of a loaded plate, beam or column (A03, amendment A-2): five
/// parallel attributes, all five or none, of one common length, in ascending ordinals at most
/// 999; each point is finite and within the coordinate cap and each normal is not the zero
/// vector. Whether a plane crosses its element is the engine's decision on replay, never
/// re-derived here. A damaged or half-authored list is invalid, never a default.
pub fn element_cut(prim: &Prim) -> Result<Vec<CutRecord>, Diagnostic> {
    const FIELDS: [&str; 5] = [
        "steel:cut:operationId",
        "steel:cut:ordinal",
        "steel:cut:pointMm",
        "steel:cut:normal",
        "steel:cut:keep",
    ];
    let present = |name: &str| prim.properties.iter().any(|p| p.name == name);
    let count = FIELDS.iter().filter(|name| present(name)).count();
    if count == 0 {
        return Ok(Vec::new());
    }
    if count != FIELDS.len() {
        return Err(invalid());
    }
    let strings = |name: &str| -> Result<Vec<String>, Diagnostic> {
        let Value::Array(values) = required(prim, name, "string[]")? else {
            return Err(invalid());
        };
        values
            .iter()
            .map(|v| match v {
                Value::Text(s) => Ok(s.clone()),
                _ => Err(invalid()),
            })
            .collect()
    };
    let ids = strings(FIELDS[0])?;
    let Value::Array(ordinal_values) = required(prim, FIELDS[1], "int[]")? else {
        return Err(invalid());
    };
    let mut ordinals = Vec::with_capacity(ordinal_values.len());
    for value in ordinal_values {
        let Value::Int(n) = value else {
            return Err(invalid());
        };
        let ordinal = u16::try_from(*n).map_err(|_| invalid())?;
        if ordinal > 999 {
            return Err(invalid());
        }
        if ordinals.last().is_some_and(|last: &u16| *last >= ordinal) {
            return Err(invalid());
        }
        ordinals.push(ordinal);
    }
    let cut_points = points(prim, FIELDS[2])?;
    let normals = points(prim, FIELDS[3])?;
    let Value::Array(keeps) = required(prim, FIELDS[4], "token[]")? else {
        return Err(invalid());
    };
    let keep = |value: &Value| match value {
        Value::Text(s) => KeepSide::parse(s),
        _ => None,
    };
    let keeps = keeps
        .iter()
        .map(|value| keep(value).ok_or_else(invalid))
        .collect::<Result<Vec<_>, Diagnostic>>()?;
    if ids.len() != ordinals.len()
        || cut_points.len() != ordinals.len()
        || normals.len() != ordinals.len()
        || keeps.len() != ordinals.len()
    {
        return Err(invalid());
    }
    let edges = cut_edges(prim, ids.len())?;
    let records = ids
        .iter()
        .zip(
            ordinals
                .iter()
                .zip(cut_points.iter().zip(normals.iter().zip(keeps.iter()))),
        )
        .zip(edges)
        .map(|((id, (ordinal, (point, (normal, keep)))), edge)| {
            let record = CutRecord {
                operation_id: OpId::parse(id).map_err(|_| invalid())?,
                ordinal: *ordinal,
                point_mm: *point,
                normal: *normal,
                keep: *keep,
                edge,
            };
            record.validate().map_err(|_| invalid())?;
            Ok(record)
        })
        .collect::<Result<Vec<_>, Diagnostic>>()?;
    Ok(records)
}

/// The columns of the cuts along an edge of a part with `count` cut records: all eight or none,
/// and all empty when no record is one.
fn cut_edges(prim: &Prim, count: usize) -> Result<Vec<Option<EdgeCut>>, Diagnostic> {
    let present = |name: &str| prim.properties.iter().any(|p| p.name == name);
    let columns = super::write::CUT_EDGE_FIELDS;
    if !columns.iter().any(|(name, _)| present(name)) {
        return Ok(vec![None; count]);
    }
    let mut arrays = Vec::with_capacity(columns.len());
    for (name, ty) in columns {
        let Value::Array(values) = required(prim, name, ty)? else {
            return Err(invalid());
        };
        arrays.push(values);
    }
    let [
        shapes,
        end_points,
        across,
        end_kinds,
        run_outs,
        counts,
        _,
        owners,
    ] = arrays.as_slice()
    else {
        return Err(invalid());
    };
    if arrays.iter().all(|values| values.is_empty()) {
        return Ok(vec![None; count]);
    }
    let per_record = [shapes, end_points, across, counts, owners];
    if per_record.iter().any(|values| values.len() != count)
        || [end_kinds, run_outs]
            .iter()
            .any(|values| Some(values.len()) != count.checked_mul(2))
    {
        return Err(invalid());
    }
    let word = |value: &Value| match value {
        Value::Text(s) => Ok(s.clone()),
        _ => Err(invalid()),
    };
    let end_points = points(prim, "steel:cut:edgeEndMm")?;
    let across = points(prim, "steel:cut:edgeAcross")?;
    let profile = points(prim, "steel:cut:profileMm")?;
    let mut profile = profile.as_slice();
    let mut records = Vec::with_capacity(count);
    let ends = end_kinds.chunks(2).zip(run_outs.chunks(2));
    let rows = shapes
        .iter()
        .zip(end_points.iter().zip(&across))
        .zip(ends.zip(counts.iter().zip(owners.iter())));
    for ((shape, (end_mm, across)), ((kinds, lengths), (points, owner))) in rows {
        let Value::Int(points) = points else {
            return Err(invalid());
        };
        let points = usize::try_from(*points).map_err(|_| invalid())?;
        let (own, rest) = profile.split_at_checked(points).ok_or_else(invalid)?;
        profile = rest;
        let (shape, owner) = (word(shape)?, word(owner)?);
        if shape == "plane" {
            if points != 0 || !owner.is_empty() {
                return Err(invalid());
            }
            records.push(None);
            continue;
        }
        let ends = kinds
            .iter()
            .zip(lengths)
            .map(|(kind, length)| {
                let Value::Number(length) = length else {
                    return Err(invalid());
                };
                EdgeEnd::parse(&word(kind)?, *length).ok_or_else(invalid)
            })
            .collect::<Result<Vec<_>, _>>()?;
        records.push(Some(EdgeCut {
            shape: EdgeShape::parse(&shape).ok_or_else(invalid)?,
            end_mm: *end_mm,
            across: *across,
            profile_mm: own
                .iter()
                .map(|[x, y, z]| {
                    if *z == 0.0 {
                        Ok([*x, *y])
                    } else {
                        Err(invalid())
                    }
                })
                .collect::<Result<_, _>>()?,
            ends: ends.try_into().map_err(|_| invalid())?,
            owner: if owner.is_empty() {
                None
            } else {
                Some(ElementId::parse(&owner).map_err(|_| invalid())?)
            },
        }));
    }
    if !profile.is_empty() {
        return Err(invalid());
    }
    Ok(records)
}

/// The A15 weld line rules shared by the loaded-content and candidate checks: known tokens, runs
/// of at least 2 and together at most 1024 points, finite and within the coordinate cap,
/// consecutive points at least the minimum apart, and two unit directions for each segment. Only
/// a line found from the contact may be without runs.
pub(super) fn weld_path(path: &WeldPath, grooved: bool) -> Result<(), Diagnostic> {
    if !matches!(path.source.as_str(), "contact" | "manual")
        || !matches!(
            path.contour.as_str(),
            "none" | "flush" | "concave" | "convex"
        )
        || (path.source == "manual" && path.runs.len() != 1)
    {
        return Err(invalid());
    }
    let mut total = 0usize;
    for run in &path.runs {
        total = total.saturating_add(run.points_mm.len());
        if run.points_mm.len() < 2
            || total > MAX_WELD_PATH_POINTS
            || run.legs.len().checked_add(1) != Some(run.points_mm.len())
            || run.grooves.len() != if grooved { run.legs.len() } else { 0 }
        {
            return Err(invalid());
        }
        for point in &run.points_mm {
            finite(*point)?;
            cap(*point, 1e9)?;
        }
        for (from, to) in run.points_mm.iter().zip(run.points_mm.iter().skip(1)) {
            let squared: f64 = from.iter().zip(to).map(|(a, b)| (b - a) * (b - a)).sum();
            if squared < MIN_WELD_SEGMENT_MM * MIN_WELD_SEGMENT_MM {
                return Err(invalid());
            }
        }
        for groove in &run.grooves {
            weld_size(groove.depth_mm)?;
            finite([groove.root_face_mm, groove.root_start_mm])?;
            if !(0.0..=groove.depth_mm).contains(&groove.root_face_mm)
                || !(-1000.0..=0.0).contains(&groove.root_start_mm)
            {
                return Err(invalid());
            }
        }
        for leg in run.legs.iter().flatten() {
            finite(*leg)?;
            if (leg.iter().map(|v| v * v).sum::<f64>() - 1.0).abs() > 1e-6 {
                return Err(invalid());
            }
        }
    }
    Ok(())
}

/// The weld properties of a loaded `connection` (A06): every one is authored, with a supported
/// token, and the size is finite in `(0, 1000]`; a groove weld and only a groove weld has a groove,
/// and it alone may go without a size, as full penetration. A connection without them is not a weld this slice can read, so it is refused rather than
/// guessed. The optional line (A15) is read as a whole and refused in part.
pub(super) fn weld_properties(p: &Prim) -> Result<(), Diagnostic> {
    let has = |name: &str| p.properties.iter().any(|v| v.name == name);
    let weld_type = text(p, "steel:weld:type", "token")?;
    weld_tokens(
        weld_type,
        text(p, "steel:weld:location", "token")?,
        text(p, "steel:weld:side", "token")?,
    )?;
    let size_mm = if has("steel:weld:sizeMm") {
        Some(number(p, "steel:weld:sizeMm")?)
    } else {
        None
    };
    let parts = [
        "steel:weld:penetration",
        "steel:weld:gapMm",
        "steel:weld:rootFaceMm",
        "steel:weld:grooveAngleRad",
        "steel:weld:grooveRadiusMm",
        "steel:weld:preparation",
    ];
    let groove = match parts.iter().filter(|name| has(name)).count() {
        0 => None,
        6 => {
            let penetration = text(p, "steel:weld:penetration", "token")?;
            if penetration != if size_mm.is_some() { "partial" } else { "full" } {
                return Err(invalid());
            }
            Some(GrooveRecord {
                gap_mm: number(p, "steel:weld:gapMm")?,
                root_face_mm: number(p, "steel:weld:rootFaceMm")?,
                angle_rad: number(p, "steel:weld:grooveAngleRad")?,
                radius_mm: number(p, "steel:weld:grooveRadiusMm")?,
                prepare: match text(p, "steel:weld:preparation", "token")? {
                    "auto" => true,
                    "none" => false,
                    _ => return Err(invalid()),
                },
            })
        }
        _ => return Err(invalid()),
    };
    weld_groove(weld_type, size_mm, groove.as_ref())?;
    let line = [
        "steel:weld:pathMm",
        "steel:weld:pathCounts",
        "steel:weld:legsMm",
    ];
    let stored = line.iter().filter(|name| has(name)).count();
    if !has("steel:weld:pathSource") {
        // A line or symbol data without its source has no supported meaning.
        if stored > 0
            || has("steel:weld:groovesMm")
            || has("steel:weld:allAround")
            || has("steel:weld:contour")
        {
            return Err(invalid());
        }
        return Ok(());
    }
    if has("steel:weld:groovesMm") != (groove.is_some() && stored == line.len()) {
        return Err(invalid());
    }
    let runs = if stored == line.len() {
        let Value::Array(counts) = required(p, "steel:weld:pathCounts", "int[]")? else {
            return Err(invalid());
        };
        let counts = counts
            .iter()
            .map(|count| match count {
                Value::Int(n) => usize::try_from(*n).map_err(|_| invalid()),
                _ => Err(invalid()),
            })
            .collect::<Result<Vec<_>, _>>()?;
        let runs = WeldPath::runs_of(
            &points(p, "steel:weld:pathMm")?,
            &counts,
            &points(p, "steel:weld:legsMm")?,
            groove
                .map(|_| points(p, "steel:weld:groovesMm"))
                .transpose()?
                .as_deref(),
        );
        // Stored but empty is not the same as absent.
        runs.filter(|runs| !runs.is_empty()).ok_or_else(invalid)?
    } else if stored == 0 {
        Vec::new()
    } else {
        return Err(invalid());
    };
    let all_around = match text(p, "steel:weld:allAround", "token")? {
        "true" => true,
        "false" => false,
        _ => return Err(invalid()),
    };
    let path = WeldPath {
        source: text(p, "steel:weld:pathSource", "token")?.to_owned(),
        runs,
        all_around,
        contour: text(p, "steel:weld:contour", "token")?.to_owned(),
    };
    weld_path(&path, groove.is_some())
}

/// The size and the groove of a weld by the rules of its type, as the command admits them.
pub(super) fn weld_groove(
    weld_type: &str,
    size_mm: Option<f64>,
    groove: Option<&GrooveRecord>,
) -> Result<(), Diagnostic> {
    let spec = WeldSpec {
        weld_type: WeldType::parse(weld_type).ok_or_else(unsupported)?,
        size_mm,
        groove: groove.map(|g| Groove {
            gap_mm: g.gap_mm,
            root_face_mm: g.root_face_mm,
            angle_rad: g.angle_rad,
            radius_mm: g.radius_mm,
            prepare: g.prepare,
        }),
        // Neither takes part in the rules.
        location: WeldLocation::Workshop,
        side: WeldSide::Arrow,
    };
    if let Some(size) = size_mm {
        weld_size(size)?;
    }
    finite(groove.map_or([0.0; 4], |g| {
        [g.gap_mm, g.root_face_mm, g.angle_rad, g.radius_mm]
    }))?;
    spec.validate().map_err(|_| invalid())
}
pub(super) fn weld_tokens(weld_type: &str, location: &str, side: &str) -> Result<(), Diagnostic> {
    if WeldType::parse(weld_type).is_none() {
        return Err(unsupported());
    }
    if !matches!(location, "workshop" | "site") || !matches!(side, "arrow" | "other" | "both") {
        return Err(invalid());
    }
    Ok(())
}
pub(super) fn weld_size(mm: f64) -> Result<(), Diagnostic> {
    finite([mm])?;
    if mm <= 0.0 {
        return Err(invalid());
    }
    cap([mm], 1000.0)
}

/// A05 bolt properties of a loaded `connection`: every one is authored, the diameter is finite in
/// `(0, 1000]`, the count is 1 to 512, the pitch is finite in `(0, 1e6]`, the origin is finite
/// within the coordinate cap and the direction is a finite unit vector. A connection without them
/// is not a bolt group this slice can read, so it is refused rather than guessed.
pub(super) fn bolt_properties(p: &Prim) -> Result<(), Diagnostic> {
    // A stray A14.3 attribute on an A05 group is mixed content this version cannot read.
    if p.properties.iter().any(|v| {
        matches!(
            v.name.as_str(),
            "steel:bolt:fastener"
                | "steel:bolt:point1Mm"
                | "steel:bolt:point2Mm"
                | "steel:bolt:planeNormalMm"
                | "steel:bolt:rotationRad"
                | "steel:bolt:onPlaneMm"
                | "steel:bolt:cutDepthMm"
                | "steel:bolt:depthMm"
                | "steel:bolt:offsetStartMm"
                | "steel:bolt:spacingMode"
                | "steel:bolt:spacingValueMm"
                | "steel:bolt:spacingsMm"
                | "steel:bolt:rowSpacingsMm"
                | "steel:bolt:lengthMode"
                | "steel:bolt:lengthMm"
                | "steel:bolt:washerUnderHead"
                | "steel:bolt:washerUnderNut"
        )
    }) {
        return Err(invalid());
    }
    let diameter = number(p, "steel:bolt:diameterMm")?;
    finite([diameter])?;
    if diameter <= 0.0 {
        return Err(invalid());
    }
    cap([diameter], 1000.0)?;
    let count = match required(p, "steel:bolt:count", "int")? {
        Value::Int(n) => *n,
        _ => return Err(invalid()),
    };
    if !(1..=512).contains(&count) {
        return Err(invalid());
    }
    let pitch = number(p, "steel:bolt:pitchMm")?;
    finite([pitch])?;
    if pitch <= 0.0 {
        return Err(invalid());
    }
    cap([pitch], 1e6)?;
    let origin = bolt_vec3(p, "steel:bolt:originMm")?;
    finite(origin)?;
    cap(origin, 1e9)?;
    let direction = bolt_vec3(p, "steel:bolt:directionMm")?;
    finite(direction)?;
    let squared = direction.iter().map(|v| v * v).sum::<f64>();
    if (squared - 1.0).abs() > 1e-6 {
        return Err(invalid());
    }
    Ok(())
}

/// One scalar `double3` property of a prim.
fn bolt_vec3(p: &Prim, name: &str) -> Result<[f64; 3], Diagnostic> {
    let Value::Array(values) = required(p, name, "double3")? else {
        return Err(invalid());
    };
    match values.as_slice() {
        [Value::Number(x), Value::Number(y), Value::Number(z)] => Ok([*x, *y, *z]),
        _ => Err(invalid()),
    }
}

/// One `double[]` property of a prim.
fn bolt_f64s(p: &Prim, name: &str) -> Result<Vec<f64>, Diagnostic> {
    let Value::Array(values) = required(p, name, "double[]")? else {
        return Err(invalid());
    };
    values
        .iter()
        .map(|v| match v {
            Value::Number(n) => Ok(*n),
            _ => Err(invalid()),
        })
        .collect()
}

/// The `connects` identities of an A14.3 group: 1 to 1024 full UUIDv7s (one is a group placed
/// in a single part), distinct, never the
/// group itself (`DV-REL-004`, `DV-REL-006`, `DV-REL-007`).
pub(super) fn bolt_group_connects(connects: &[String], self_id: &str) -> Result<(), Diagnostic> {
    if connects.is_empty() || connects.len() > MAX_RELATIONSHIP_TARGETS {
        return Err(fail(
            ErrorCode::DependencyConflict,
            "a bolt group holds 1 to 1024 parts",
        )
        .with_rule("DV-REL-004"));
    }
    for part in connects {
        if !uuid7(part) {
            return Err(fail(ErrorCode::InvalidId, "invalid full element identity")
                .with_rule("DV-BASE-001"));
        }
        if part == self_id {
            return Err(fail(
                ErrorCode::InvalidArgument,
                "a bolt group cannot connect itself",
            )
            .with_rule("DV-REL-006"));
        }
    }
    for (index, part) in connects.iter().enumerate() {
        if connects.iter().skip(index + 1).any(|other| other == part) {
            return Err(fail(
                ErrorCode::InvalidArgument,
                "a bolt group connects distinct parts",
            )
            .with_rule("DV-REL-007"));
        }
    }
    Ok(())
}

/// The stored values of an A14.3 group (bolt amendment section 4): two distinct points within
/// the coordinate cap, a unit plane normal, finite position values in range, and a spacing and
/// length record consistent with its mode. The engine's crossing, grip and length decisions
/// have already run; this re-checks the stored form so a damaged or forged record is refused,
/// never guessed.
pub(super) fn bolt_group_values(b: &BoltGroup) -> Result<(), Diagnostic> {
    finite(b.point1_mm)?;
    finite(b.point2_mm)?;
    cap(b.point1_mm, 1e9)?;
    cap(b.point2_mm, 1e9)?;
    let squared = b
        .point2_mm
        .iter()
        .zip(b.point1_mm)
        .map(|(q, p)| {
            let d = q - p;
            d * d
        })
        .sum::<f64>();
    if squared < 1e-6 {
        return Err(invalid());
    }
    finite(b.plane_normal_mm)?;
    let unit = b.plane_normal_mm.iter().map(|v| v * v).sum::<f64>();
    if (unit - 1.0).abs() > 1e-6 {
        return Err(invalid());
    }
    finite([b.rotation_rad, b.on_plane_mm, b.depth_mm, b.offset_start_mm])?;
    cap([b.on_plane_mm, b.depth_mm], 1e6)?;
    if let Some(depth) = b.cut_depth_mm {
        finite([depth])?;
        cap([depth], 1e6)?;
        if depth <= 0.0 {
            return Err(invalid());
        }
    }
    if !(0.0..=1e6).contains(&b.offset_start_mm) || !(0.0..=1e6).contains(&b.length_mm) {
        return Err(invalid());
    }
    // The authoritative spacings give 1 to 512 fasteners (none is one), positive and capped.
    if b.spacings_mm.len() >= 512 {
        return Err(invalid());
    }
    finite(b.spacings_mm.iter().copied())?;
    cap(b.spacings_mm.iter().copied(), 1e6)?;
    if b.spacings_mm.iter().any(|s| *s <= 0.0) {
        return Err(invalid());
    }
    // The rows across the line are positive and capped, and the grid stays within 512.
    finite(b.row_spacings_mm.iter().copied())?;
    cap(b.row_spacings_mm.iter().copied(), 1e6)?;
    if b.row_spacings_mm.iter().any(|s| *s <= 0.0)
        || (b.spacings_mm.len() + 1).saturating_mul(b.row_spacings_mm.len() + 1) > 512
    {
        return Err(invalid());
    }
    // The stored pattern agrees with the authoritative list it expanded to: an explicit list
    // carries no value, an equal pitch repeats its value, and an offset-end pattern re-expands
    // from the stored points within a micron.
    match b.spacing_mode.as_str() {
        "spacings" if b.spacing_value_mm == 0.0 => {}
        "pitch" => {
            if b.spacing_value_mm <= 0.0 || b.spacing_value_mm > 1e6 {
                return Err(invalid());
            }
            if b.spacings_mm.iter().any(|s| *s != b.spacing_value_mm) {
                return Err(invalid());
            }
        }
        "offset_end" => {
            if !(0.0..=1e6).contains(&b.spacing_value_mm) {
                return Err(invalid());
            }
            let pitch = (squared.sqrt() - b.offset_start_mm - b.spacing_value_mm)
                / b.spacings_mm.len() as f64;
            let agrees = |stored: f64| (stored - pitch).abs() <= stored.abs() * 1e-9 + 1e-9;
            if pitch <= 0.0 || !b.spacings_mm.iter().all(|s| agrees(*s)) {
                return Err(invalid());
            }
        }
        _ => return Err(invalid()),
    }
    if !matches!(b.length_mode.as_str(), "auto" | "fixed") {
        return Err(invalid());
    }
    // A bolt group pins a fastener and generates holes with its clearance or cuts none; a hole
    // group (`only`) names no fastener, places no washer, has no length and carries its own
    // hole diameter.
    let hole_group = match (b.hole_mode.as_str(), b.fastener) {
        ("generate", Some(_)) => b.hole_clearance_mm.is_some() && b.hole_diameter_mm.is_none(),
        ("none", Some(_)) => {
            b.hole_clearance_mm.is_none() && b.hole_diameter_mm.is_none() && b.hole_type == "round"
        }
        ("only", None) => {
            b.hole_clearance_mm.is_none()
                && b.hole_diameter_mm.is_some()
                && !b.washer_under_head
                && !b.washer_under_nut
                && b.length_mode == "auto"
                && b.length_mm == 0.0
        }
        _ => return Err(invalid()),
    };
    if !hole_group {
        return Err(invalid());
    }
    if let Some(clearance) = b.hole_clearance_mm {
        finite([clearance])?;
        cap([clearance], 1e6)?;
        if clearance < 0.0 {
            return Err(invalid());
        }
    }
    if let Some(diameter) = b.hole_diameter_mm {
        finite([diameter])?;
        if diameter <= 0.0 || diameter > 1e6 {
            return Err(invalid());
        }
    }
    // A slotted hole carries its overall length and its axis; a round hole carries neither.
    match (
        b.hole_type.as_str(),
        b.slot_length_mm,
        b.slot_axis.as_deref(),
    ) {
        ("round", None, None) => {}
        ("slotted", Some(length), Some("x" | "y")) => {
            finite([length])?;
            if length <= 0.0 || length > 1e6 {
                return Err(invalid());
            }
        }
        _ => return Err(invalid()),
    }
    Ok(())
}

/// Consistency of a stored A14.3 group with its pinned definition (bolt amendment sections 2
/// and 4): the resolved length is one of the definition's standard lengths, a washer switch is
/// true only for a washer the definition carries, and under a nut only where the definition
/// has a nut (a bolt, an anchor).
pub(super) fn bolt_group_against(spec: &FastenerSpec, b: &BoltGroup) -> Result<(), Diagnostic> {
    if !spec.lengths_mm.contains(&b.length_mm) {
        return Err(invalid());
    }
    if b.washer_under_head && spec.washer.is_none() {
        return Err(invalid());
    }
    if b.washer_under_nut && (spec.washer.is_none() || spec.kind == FastenerKind::Screw) {
        return Err(invalid());
    }
    Ok(())
}

/// The fastener definition a group places: one this batch pins as a resource, or the pinned
/// definition the model already holds. Anything else is a dangling reference.
pub(super) fn fastener_definition(
    input: &beamcraft_layer_engine::authored::Prepare,
    prims: &[Prim],
    digest: ContentDigest,
) -> Result<FastenerSpec, Diagnostic> {
    if let Some(found) = input.resources.iter().find(|r| r.digest == digest) {
        return match &found.definition {
            Definition::Discipline(hook) => match hook.0.as_any().downcast_ref::<FastenerDef>() {
                Some(def) => Ok(def.spec.clone()),
                _ => Err(invalid()),
            },
            _ => Err(invalid()),
        };
    }
    pinned_fastener(prims, digest)
}

/// The pinned fastener definition of a stored digest, re-admitted from its canonical bytes.
fn pinned_fastener(prims: &[Prim], digest: ContentDigest) -> Result<FastenerSpec, Diagnostic> {
    let p = resource(prims, digest, &["fastener"], DefinitionCategory::Fastener)?;
    let definition = read_definition(p, "fastener")?.ok_or_else(corrupt)?;
    match definition {
        Definition::Discipline(hook) => match hook.0.as_any().downcast_ref::<FastenerDef>() {
            Some(def) => Ok(def.spec.clone()),
            _ => Err(corrupt()),
        },
        _ => Err(corrupt()),
    }
}

/// The A14.3 bolt-group attributes of a loaded `connection` (bolt amendment section 4): every
/// required one is authored and never mixed with the five A05 attributes; the points, the
/// normal and the spacing, length and hole records follow their stored rules; and a digest, when
/// the group pins one, resolves to a pinned fastener definition the stored record agrees with. A connection without them is not a
/// group this slice can read, so it is refused rather than guessed.
pub(super) fn bolt_group_properties(p: &Prim, prims: &[Prim]) -> Result<(), Diagnostic> {
    // A stray A05 attribute on an A14.3 group is mixed content this version cannot read.
    if p.properties.iter().any(|v| {
        matches!(
            v.name.as_str(),
            "steel:bolt:diameterMm"
                | "steel:bolt:count"
                | "steel:bolt:pitchMm"
                | "steel:bolt:originMm"
                | "steel:bolt:directionMm"
        )
    }) {
        return Err(invalid());
    }
    let digest = if p.properties.iter().any(|v| v.name == "steel:bolt:fastener") {
        Some(
            text(p, "steel:bolt:fastener", "string")?
                .parse::<ContentDigest>()
                .map_err(|_| invalid())?,
        )
    } else {
        None
    };
    let point1 = bolt_vec3(p, "steel:bolt:point1Mm")?;
    let point2 = bolt_vec3(p, "steel:bolt:point2Mm")?;
    let normal = bolt_vec3(p, "steel:bolt:planeNormalMm")?;
    let rotation = number(p, "steel:bolt:rotationRad")?;
    let on_plane = number(p, "steel:bolt:onPlaneMm")?;
    let depth = number(p, "steel:bolt:depthMm")?;
    let offset_start = number(p, "steel:bolt:offsetStartMm")?;
    let spacing_mode = text(p, "steel:bolt:spacingMode", "token")?.to_owned();
    let spacing_value = number(p, "steel:bolt:spacingValueMm")?;
    let spacings = bolt_f64s(p, "steel:bolt:spacingsMm")?;
    let row_spacings = if p
        .properties
        .iter()
        .any(|v| v.name == "steel:bolt:rowSpacingsMm")
    {
        bolt_f64s(p, "steel:bolt:rowSpacingsMm")?
    } else {
        Vec::new()
    };
    let length_mode = text(p, "steel:bolt:lengthMode", "token")?.to_owned();
    let length = number(p, "steel:bolt:lengthMm")?;
    let washer_under_head = matches!(
        required(p, "steel:bolt:washerUnderHead", "bool")?,
        Value::Bool(true)
    );
    let washer_under_nut = matches!(
        required(p, "steel:bolt:washerUnderNut", "bool")?,
        Value::Bool(true)
    );
    let hole_mode = text(p, "steel:bolt:holeMode", "token")?.to_owned();
    let hole_clearance_mm = optional_number(p, "steel:bolt:holeClearanceMm")?;
    let hole_diameter_mm = optional_number(p, "steel:bolt:holeDiameterMm")?;
    let hole_type = text(p, "steel:bolt:holeType", "token")?.to_owned();
    let slot_length_mm = optional_number(p, "steel:bolt:slotLengthMm")?;
    let slot_axis = if p.properties.iter().any(|v| v.name == "steel:bolt:slotAxis") {
        Some(text(p, "steel:bolt:slotAxis", "token")?.to_owned())
    } else {
        None
    };
    let record = BoltGroup {
        connects: Vec::new(),
        fastener: digest,
        point1_mm: point1,
        point2_mm: point2,
        plane_normal_mm: normal,
        rotation_rad: rotation,
        on_plane_mm: on_plane,
        depth_mm: depth,
        offset_start_mm: offset_start,
        spacing_mode,
        spacing_value_mm: spacing_value,
        spacings_mm: spacings,
        row_spacings_mm: row_spacings,
        length_mode,
        length_mm: length,
        washer_under_head,
        washer_under_nut,
        hole_mode,
        hole_clearance_mm,
        cut_depth_mm: optional_number(p, "steel:bolt:cutDepthMm")?,
        hole_diameter_mm,
        hole_type,
        slot_length_mm,
        slot_axis,
    };
    bolt_group_values(&record)?;
    match digest {
        Some(digest) => bolt_group_against(&pinned_fastener(prims, digest)?, &record),
        None => Ok(()),
    }
}

/// The authored plane-cut records of a created plate or member (A03): finite and within the
/// coordinate cap, with a non-zero normal, in ascending ordinals at most 999. Whether a plane
/// crosses the element is the engine's gate.
pub(super) fn cut_values(cuts: &[CutRecord]) -> Result<(), Diagnostic> {
    let mut last_ordinal = None;
    for cut in cuts {
        // The record admission keeps the model's codes: non-finite and a zero normal are
        // invalid, the coordinate cap is a limit.
        match cut.validate() {
            Ok(()) => (),
            Err(error) if error.code == ErrorCode::LimitExceeded => return Err(limit()),
            Err(_) => return Err(invalid()),
        }
        if cut.ordinal > 999 {
            return Err(limit());
        }
        if last_ordinal.is_some_and(|last| last >= cut.ordinal) {
            return Err(invalid());
        }
        last_ordinal = Some(cut.ordinal);
    }
    Ok(())
}

/// Decodes and validates the sparse corner records of an authored plate.
pub fn decode_plate_corners(
    p: &Prim,
) -> Result<Vec<crate::model::command::PlateCorner>, Diagnostic> {
    use crate::model::command::{CornerTreatment, PlateCorner};
    let fields = [
        ("steel:plate:cornerVertex", "int[]"),
        ("steel:plate:cornerKind", "token[]"),
        ("steel:plate:cornerD1Mm", "double[]"),
        ("steel:plate:cornerD2Mm", "double[]"),
        ("steel:plate:cornerRadiusMm", "double[]"),
    ];
    let mut arrays = Vec::new();
    let mut absent = 0usize;
    for (name, ty) in fields {
        match optional(p, name, ty)? {
            None => absent += 1,
            Some(Value::Array(a)) => arrays.push(a),
            _ => return Err(invalid()),
        }
    }
    let upper = optional(p, "steel:plate:cornerDz1Mm", "double[]")?;
    let lower = optional(p, "steel:plate:cornerDz2Mm", "double[]")?;
    if absent == fields.len() && upper.is_none() && lower.is_none() {
        return Ok(Vec::new());
    }
    if absent != 0 {
        return Err(invalid());
    }
    let [vertices, kinds, d1s, d2s, radii] = arrays.as_slice() else {
        return Err(invalid());
    };
    if vertices.len() > 1024 {
        return Err(limit());
    }
    if [kinds.len(), d1s.len(), d2s.len(), radii.len()]
        .iter()
        .any(|n| *n != vertices.len())
    {
        return Err(invalid());
    }
    let count = points(p, "steel:plate:contourPointsMm")?.len();
    let offsets = match (upper, lower) {
        (None, None) => None,
        (Some(Value::Array(upper)), Some(Value::Array(lower)))
            if upper.len() == vertices.len() && lower.len() == vertices.len() =>
        {
            Some((upper, lower))
        }
        _ => return Err(invalid()),
    };
    let mut corners = Vec::with_capacity(vertices.len());
    for (index, ((((v, k), d1), d2), r)) in vertices
        .iter()
        .zip(kinds.iter())
        .zip(d1s.iter())
        .zip(d2s.iter())
        .zip(radii.iter())
        .enumerate()
    {
        let Value::Int(v) = v else {
            return Err(invalid());
        };
        let v = usize::try_from(*v).map_err(|_| invalid())?;
        if v >= count
            || corners
                .iter()
                .any(|corner: &PlateCorner| corner.vertex == v)
        {
            return Err(invalid());
        }
        let number = |n: &Value| match n {
            Value::Number(n) => Ok(*n),
            Value::Int(n) => Ok(*n as f64),
            _ => Err(invalid()),
        };
        let (d1, d2, r) = (number(d1)?, number(d2)?, number(r)?);
        let Value::Text(kind) = k else {
            return Err(invalid());
        };
        let dz = match offsets {
            Some((upper, lower)) => [
                number(upper.get(index).ok_or_else(invalid)?)?,
                number(lower.get(index).ok_or_else(invalid)?)?,
            ],
            None => [0.0; 2],
        };
        let treatment =
            CornerTreatment::from_attributes(kind, d1, d2, r, dz).ok_or_else(invalid)?;
        let corner = PlateCorner {
            vertex: v,
            treatment,
        };
        corner.validate().map_err(|_| invalid())?;
        corners.push(corner);
    }
    Ok(corners)
}

/// Validates one owned plate, beam or column prim of a loaded layer: the operation history, the
/// shape inputs and the owned records. Moved unchanged from the platform's `snapshot`.
pub(super) fn steel_part(
    kind: &str,
    p: &Prim,
    prims: &[Prim],
    operation_ids: &mut std::collections::BTreeSet<beamcraft_model::id::OpId>,
) -> Result<(), Diagnostic> {
    let hole_history = cut_history::read_holes(p)?;
    let member_history = cut_history::read_member_holes(p)?;
    let history = cut_history::read(p)?;
    for id in history
        .retired
        .into_iter()
        .chain(hole_history.retired)
        .chain(member_history.retired)
        .chain(cut_history::ids(p, "steel:cut:operationId")?)
        .chain(cut_history::ids(p, "steel:hole:operationIds")?)
        .chain(cut_history::ids(p, "steel:mhole:operationIds")?)
    {
        if !operation_ids.insert(id) {
            return Err(invalid());
        }
    }
    match kind {
        "plate" => {
            // The form token discriminates the stored record: a lofted plate (A11)
            // carries the three loft attributes and no plate extrusion inputs; an
            // extruded plate stores neither the token nor the loft attributes.
            let lofted = match p.properties.iter().find(|a| a.name == "steel:plate:form") {
                None => {
                    if p.properties.iter().any(|a| {
                        matches!(
                            a.name.as_str(),
                            "steel:plate:loftStartMm" | "steel:plate:loftEndMm"
                        )
                    }) {
                        return Err(invalid());
                    }
                    false
                }
                Some(_) => {
                    if text(p, "steel:plate:form", "token")? != "lofted" {
                        return Err(invalid());
                    }
                    if p.properties.iter().any(|a| {
                        matches!(
                            a.name.as_str(),
                            "steel:plate:contourPointsMm" | "steel:plate:thicknessMm"
                        )
                    }) {
                        return Err(invalid());
                    }
                    true
                }
            };
            if lofted {
                lofted_plate(
                    &points(p, "steel:plate:loftStartMm")?,
                    &points(p, "steel:plate:loftEndMm")?,
                )?;
            } else {
                plate(
                    &points(p, "steel:plate:contourPointsMm")?,
                    number(p, "steel:plate:thicknessMm")?,
                )?;
            }
            decode_plate_corners(p)?;
            plate_holes(p)?;
            plate_hole_records(p)?;
            element_cut(p)?;
        }
        "beam" | "column" => {
            let axis = points(p, "bim:axisPointsMm")?;
            if let Some(prop) = p
                .properties
                .iter()
                .find(|v| v.name == "steel:member:pathType")
            {
                if prop.type_name != "token"
                    || text(p, "steel:member:pathType", "token")? != "arc"
                    || axis.len() != 3
                {
                    return Err(invalid());
                }
                if p.properties
                    .iter()
                    .any(|v| v.name == "steel:member:rollRad")
                {
                    return Err(invalid());
                }
            }
            if axis.len() < 2 || axis.len() > MAX_MEMBER_PATH_POINTS {
                return Err(invalid());
            }
            let profile =
                link(p, prims, "bim:profile", &PROFILE_KINDS, true)?.ok_or_else(invalid)?;
            let profile = read_definition(profile, text(profile, "bim:definitionKind", "token")?)?
                .ok_or_else(invalid)?;
            definition(&profile)?;
            // A member pins a section profile: a rectangle for its width and height, a section
            // for its extent. A material or a fastener definition never hangs off `bim:profile`.
            let (width, height) = match &profile {
                Definition::Discipline(hook) => {
                    if let Some(def) = hook.0.as_any().downcast_ref::<RectangleProfileDef>() {
                        (def.width_mm, def.height_mm)
                    } else if let Some(def) = hook.0.as_any().downcast_ref::<SectionProfileDef>() {
                        def.shape.extent_mm()
                    } else {
                        return Err(invalid());
                    }
                }
                _ => return Err(invalid()),
            };
            // The size reference is the total path length for a polybeam and the one
            // chord for a straight member; both sum the same first chord.
            let mut length = 0.0;
            for (a, b) in axis.iter().zip(axis.iter().skip(1)) {
                length += norm(difference(*b, *a));
            }
            let half_width = width / 2.0;
            let half_height = height / 2.0;
            let size = length.max((half_width * half_width + half_height * half_height).sqrt());
            if size > 1e6 {
                return Err(limit());
            }
            let eps = 0.001f64.max(size / 4194304.0);
            // Every chord, not only the total, must clear the geometric floor.
            let mut short = length < eps;
            for (a, b) in axis.iter().zip(axis.iter().skip(1)) {
                short |= norm(difference(*b, *a)) < eps;
            }
            if short || width < eps || height < eps {
                return Err(invalid());
            }
            if let Some(Value::Number(n)) = p
                .properties
                .iter()
                .find(|v| v.name == "steel:member:rollRad")
                .and_then(|v| v.value.as_ref())
            {
                cap([*n], std::f64::consts::TAU)?;
            }
            element_cut(p)?;
            member_hole_records(p)?;
        }
        _ => {}
    }
    Ok(())
}

/// Validates the properties of a weld or bolt-group connection prim; the rest of a connection
/// is the platform's. Moved unchanged from the platform's `snapshot`.
pub(super) fn steel_connection(p: &Prim, prims: &[Prim]) -> Result<(), Diagnostic> {
    let connection_type = text(p, "steel:connection:type", "token")?;
    let has = |prefix: &str| p.properties.iter().any(|v| v.name.starts_with(prefix));
    let placed = has("steel:bolt:point1Mm");
    match connection_type {
        "weld" if !has("steel:bolt:") => weld_properties(p)?,
        // An A05 annotation group and an A14.3 group are discriminated by the row's start
        // point (a hole group pins no definition); a mixed property set is never guessed.
        "bolt_group" if !has("steel:weld:") && placed => bolt_group_properties(p, prims)?,
        "bolt_group" if !has("steel:weld:") && !has("steel:bolt:point1Mm") => bolt_properties(p)?,
        _ => return Err(invalid().with_rule("DV-ATTR-002")),
    }
    Ok(())
}

/// A06 and A05 `connects` records (domain vocabulary section 5.1): only a connection — a weld or
/// a bolt group — carries one, with exactly two distinct targets (`DV-REL-004`, `DV-REL-007`),
/// never itself (`DV-REL-006`), each an active owned plate, beam or column (`DV-REL-001`
/// dangling, `DV-REL-003` kind). An assembly is a valid target in the vocabulary but not for a
/// weld or a bolt group in this slice.
pub(super) fn connects(prims: &[Prim]) -> Result<(), Diagnostic> {
    let elements: BTreeMap<&str, (&Prim, &str)> = prims
        .iter()
        .filter_map(|p| supported_kind(p).map(|k| (p.path.as_str(), (p, k))))
        .collect();
    for (&path, &(p, kind)) in &elements {
        let Some(r) = relationship(p, "bim:connects") else {
            if kind == "connection" {
                return Err(fail(
                    ErrorCode::DependencyConflict,
                    "a connection connects exactly two parts",
                )
                .with_rule("DV-REL-004"));
            }
            continue;
        };
        if kind != "connection" {
            return Err(fail(
                ErrorCode::InvalidArgument,
                "only a connection carries a connects record",
            )
            .with_rule("DV-REL-003"));
        }
        // An A14.3 bolt group carries 1 to 1024 targets (one is a group placed in a single
        // part); a weld and an A05 group connect exactly two.
        let (target_floor, target_cap) =
            if p.properties.iter().any(|v| v.name == "steel:bolt:point1Mm") {
                (1, MAX_RELATIONSHIP_TARGETS)
            } else {
                (2, 2)
            };
        if r.targets.len() < target_floor || r.targets.len() > target_cap {
            return Err(fail(
                ErrorCode::DependencyConflict,
                if target_floor == 1 {
                    "a bolt group holds 1 to 1024 parts"
                } else {
                    "a connection connects exactly two parts"
                },
            )
            .with_rule("DV-REL-004"));
        }
        for (index, first) in r.targets.iter().enumerate() {
            if r.targets.iter().skip(index + 1).any(|other| other == first) {
                return Err(fail(
                    ErrorCode::InvalidArgument,
                    "a connection connects two distinct parts",
                )
                .with_rule("DV-REL-007"));
            }
        }
        for target in &r.targets {
            if target == path {
                return Err(fail(
                    ErrorCode::InvalidArgument,
                    "a connection cannot connect itself",
                ));
            }
            match elements.get(target.as_str()) {
                Some((t, _)) if !t.active => {
                    return Err(fail(
                        ErrorCode::DanglingRelationship,
                        "connects target is not active",
                    )
                    .with_rule("DV-REL-001"));
                }
                Some((_, kind)) if is_part_kind(kind) => {}
                Some((_, "assembly")) => return Err(unsupported()),
                Some(_) => {
                    return Err(fail(
                        ErrorCode::InvalidArgument,
                        "connects target is not a plate, beam or column",
                    ));
                }
                None if prims
                    .iter()
                    .any(|p| p.path == *target && p.element_id.is_some()) =>
                {
                    return Err(fail(
                        ErrorCode::InvalidArgument,
                        "connects target is not a supported owned part",
                    )
                    .with_rule("DV-REL-003"));
                }
                None => {
                    return Err(fail(
                        ErrorCode::DanglingRelationship,
                        "connects target unavailable",
                    )
                    .with_rule("DV-REL-001"));
                }
            }
        }
    }
    Ok(())
}

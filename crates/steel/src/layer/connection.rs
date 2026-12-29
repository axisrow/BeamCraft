// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! The connection family behind the discipline hook (#795): the weld (A06), the A05 bolt group
//! and the A14.3 bolt group. Each body is the arm it replaced in the platform's `edit.rs` and
//! `validate.rs`, moved unchanged, so the bytes written and the refusals returned are the same.
//! The facade constructors in [`super`] build the platform `Shape` and `Change` from these
//! hooks.

use super::read::{
    bolt_group_against, bolt_group_connects, bolt_group_values, fastener_definition, weld_groove,
    weld_path, weld_tokens,
};
use super::write::author_bolt_group;
use crate::model::command::{WeldGroove, WeldRun};
use beamcraft_layer_engine::authored::seam::author::{
    attr, attribute, path, points, relationship_targets,
};
use beamcraft_layer_engine::authored::seam::read::{cap, finite};
use beamcraft_layer_engine::authored::{
    AuthorCx, ChangeAuthorCx, ChangeHook, ChangeValidateCx, Element, Footprint, Group, Opinion,
    ShapeHook, ValidateCx, invalid, target_path,
};
use beamcraft_layer_engine::{Diagnostic, fail, limit, unsupported, uuid7};
use beamcraft_model::digest::ContentDigest;
use beamcraft_model::error::ErrorCode;
use beamcraft_model::prim::ElementCategory;
use openusd::sdf;
use std::any::Any;

/// The authored inputs of a weld (A06). Tokens are the exact stored values.
#[derive(Debug, Clone, PartialEq)]
pub struct Weld {
    /// Full UUIDv7 of the main part, then of the part welded to it. Distinct, each a plate, beam
    /// or column; the order is significant.
    pub connects: [String; 2],
    /// `fillet`, `square`, `v`, `bevel`, `u` or `j`.
    pub weld_type: String,
    /// The leg of a fillet weld or the depth of a groove weld in millimetres, in `(0, 1000]`;
    /// `None` for a full penetration groove weld.
    pub size_mm: Option<f64>,
    /// Root gap, root face and root radius in millimetres and the groove angle in radians, each
    /// 0 where the type has none; `None` for a fillet weld.
    pub groove: Option<GrooveRecord>,
    /// `workshop` or `site`.
    pub location: String,
    /// `arrow`, `other` or `both`.
    pub side: String,
    /// Optional geometry (A15): the line the weld runs along and its symbol data. `None` authors
    /// a weld without a body.
    pub geometry: Option<WeldPath>,
}

/// The authored groove of a weld that is not a fillet.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GrooveRecord {
    /// Root gap in millimetres, in `[0, 1000]`.
    pub gap_mm: f64,
    /// Root face in millimetres, in `[0, 1000]`.
    pub root_face_mm: f64,
    /// Groove angle in radians, in `[0, 2.1]`.
    pub angle_rad: f64,
    /// Root radius in millimetres, in `[0, 1000]`.
    pub radius_mm: f64,
    /// Whether the weld cuts its parts to the groove.
    pub prepare: bool,
}

/// The authored geometry of one weld (A15). The tokens are the exact stored values.
#[derive(Debug, Clone, PartialEq)]
pub struct WeldPath {
    /// `contact` or `manual`.
    pub source: String,
    /// The placed runs: 2 to 1024 world points together, each within the coordinate cap. Empty
    /// only on a `contact` line whose parts do not meet now; such a weld has no solid.
    pub runs: Vec<WeldRun>,
    /// All-around symbol.
    pub all_around: bool,
    /// `none`, `flush`, `concave` or `convex`.
    pub contour: String,
}

impl WeldPath {
    /// Splits the stored points, directions and grooves into runs; `None` when the counts do not
    /// divide them exactly. `grooves` is `None` for a fillet weld.
    pub fn runs_of(
        points_mm: &[[f64; 3]],
        counts: &[usize],
        legs: &[[f64; 3]],
        grooves: Option<&[[f64; 3]]>,
    ) -> Option<Vec<WeldRun>> {
        let (mut points_mm, mut legs) = (points_mm, legs);
        let has_grooves = grooves.is_some();
        let mut grooves = grooves.unwrap_or_default();
        let mut runs = Vec::with_capacity(counts.len());
        for &count in counts {
            let (points, more_points) = points_mm.split_at_checked(count)?;
            let segments = count.checked_sub(1)?;
            let (pairs, more_legs) = legs.split_at_checked(segments.checked_mul(2)?)?;
            let (placed, more_grooves) =
                grooves.split_at_checked(if has_grooves { segments } else { 0 })?;
            runs.push(WeldRun {
                points_mm: points.to_vec(),
                legs: pairs.as_chunks::<2>().0.to_vec(),
                grooves: placed
                    .iter()
                    .map(|&[depth_mm, root_face_mm, root_start_mm]| WeldGroove {
                        depth_mm,
                        root_face_mm,
                        root_start_mm,
                    })
                    .collect(),
            });
            (points_mm, legs, grooves) = (more_points, more_legs, more_grooves);
        }
        (points_mm.is_empty() && legs.is_empty() && grooves.is_empty()).then_some(runs)
    }
}

impl Weld {
    /// Every rule of the properties and the line that needs no other element.
    fn check(&self) -> Result<(), Diagnostic> {
        weld_tokens(&self.weld_type, &self.location, &self.side)?;
        weld_groove(&self.weld_type, self.size_mm, self.groove.as_ref())?;
        self.geometry
            .as_ref()
            .map_or(Ok(()), |path| weld_path(path, self.groove.is_some()))
    }

    /// Whether the optional attribute `name` is authored for this record.
    fn authors(&self, name: &str) -> bool {
        match name {
            "steel:weld:sizeMm" => self.size_mm.is_some(),
            "steel:weld:penetration"
            | "steel:weld:gapMm"
            | "steel:weld:rootFaceMm"
            | "steel:weld:grooveAngleRad"
            | "steel:weld:grooveRadiusMm"
            | "steel:weld:preparation" => self.groove.is_some(),
            "steel:weld:groovesMm" => {
                self.groove.is_some() && self.geometry.as_ref().is_some_and(|g| !g.runs.is_empty())
            }
            "steel:weld:pathSource" | "steel:weld:allAround" | "steel:weld:contour" => {
                self.geometry.is_some()
            }
            "steel:weld:pathMm" | "steel:weld:pathCounts" | "steel:weld:legsMm" => {
                self.geometry.as_ref().is_some_and(|g| !g.runs.is_empty())
            }
            _ => true,
        }
    }

    fn numbers(&self) -> impl Iterator<Item = f64> + '_ {
        let runs = || self.geometry.iter().flat_map(|g| &g.runs);
        self.size_mm
            .into_iter()
            .chain(
                self.groove
                    .into_iter()
                    .flat_map(|g| [g.gap_mm, g.root_face_mm, g.angle_rad, g.radius_mm]),
            )
            .chain(
                runs()
                    .flat_map(|run| run.points_mm.iter().chain(run.legs.iter().flatten()))
                    .flatten()
                    .copied(),
            )
            .chain(
                runs()
                    .flat_map(|run| &run.grooves)
                    .flat_map(|g| [g.depth_mm, g.root_face_mm, g.root_start_mm]),
            )
    }

    fn authored(&self) -> Vec<(&'static str, &'static str)> {
        WELD.iter()
            .copied()
            .filter(|(name, _)| self.authors(name))
            .collect()
    }

    /// Writes every property of the weld and removes the optional ones it does not have, so an
    /// edit never leaves a stale value behind. The `connects` record is the caller's.
    fn author_properties(&self, data: &mut sdf::Data, p: &str) -> Result<(), Diagnostic> {
        let runs = self.geometry.as_ref().map_or(&[][..], |g| &g.runs);
        for &(name, ty) in WELD {
            if name == "bim:connects" {
                continue;
            }
            let value = match (name, &self.geometry) {
                ("steel:connection:type", _) => Some(sdf::Value::token("weld")),
                ("steel:weld:type", _) => Some(sdf::Value::token(self.weld_type.as_str())),
                ("steel:weld:location", _) => Some(sdf::Value::token(self.location.as_str())),
                ("steel:weld:side", _) => Some(sdf::Value::token(self.side.as_str())),
                ("steel:weld:sizeMm", _) => self.size_mm.map(sdf::Value::Double),
                ("steel:weld:penetration", _) => self.groove.map(|_| {
                    sdf::Value::token(if self.size_mm.is_some() {
                        "partial"
                    } else {
                        "full"
                    })
                }),
                ("steel:weld:gapMm", _) => self.groove.map(|g| sdf::Value::Double(g.gap_mm)),
                ("steel:weld:rootFaceMm", _) => {
                    self.groove.map(|g| sdf::Value::Double(g.root_face_mm))
                }
                ("steel:weld:grooveAngleRad", _) => {
                    self.groove.map(|g| sdf::Value::Double(g.angle_rad))
                }
                ("steel:weld:grooveRadiusMm", _) => {
                    self.groove.map(|g| sdf::Value::Double(g.radius_mm))
                }
                ("steel:weld:preparation", _) => self
                    .groove
                    .map(|g| sdf::Value::token(if g.prepare { "auto" } else { "none" })),
                ("steel:weld:groovesMm", Some(_)) if self.authors(name) => {
                    let all: Vec<_> = runs
                        .iter()
                        .flat_map(|r| &r.grooves)
                        .map(|g| [g.depth_mm, g.root_face_mm, g.root_start_mm])
                        .collect();
                    Some(points(&all))
                }
                ("steel:weld:pathSource", Some(g)) => Some(sdf::Value::token(g.source.as_str())),
                ("steel:weld:allAround", Some(g)) => Some(sdf::Value::token(if g.all_around {
                    "true"
                } else {
                    "false"
                })),
                ("steel:weld:contour", Some(g)) => Some(sdf::Value::token(g.contour.as_str())),
                ("steel:weld:pathMm", Some(_)) if !runs.is_empty() => {
                    let all: Vec<_> = runs.iter().flat_map(|r| &r.points_mm).copied().collect();
                    Some(points(&all))
                }
                ("steel:weld:pathCounts", Some(_)) if !runs.is_empty() => {
                    let counts = runs
                        .iter()
                        .map(|r| i32::try_from(r.points_mm.len()).map_err(|_| limit()))
                        .collect::<Result<Vec<_>, _>>()?;
                    Some(sdf::Value::IntVec(counts))
                }
                ("steel:weld:legsMm", Some(_)) if !runs.is_empty() => {
                    let all: Vec<_> = runs
                        .iter()
                        .flat_map(|r| &r.legs)
                        .flatten()
                        .copied()
                        .collect();
                    Some(points(&all))
                }
                _ => None,
            };
            match value {
                Some(value) => attr(data, p, name, ty, value)?,
                None => attribute(data, p, name, ty, Opinion::Remove, true)?,
            }
        }
        Ok(())
    }
}

/// The authored inputs of a bolt group (A05). The group is `count` bolts in a straight world line
/// `origin + direction * (pitch * i)`; the direction is a stored unit vector.
#[derive(Debug, Clone, PartialEq)]
pub struct Bolt {
    /// Full UUIDv7 of the main part, then of the part bolted to it. Distinct, each a plate, beam
    /// or column; the order is significant.
    pub connects: [String; 2],
    /// Nominal bolt diameter in millimetres, in `(0, 1000]`.
    pub diameter_mm: f64,
    /// Bolts in the group, 1 to 512.
    pub count: usize,
    /// Centre-to-centre distance along the line in millimetres, in `(0, 1000000]`.
    pub pitch_mm: f64,
    /// World position of the first bolt in millimetres, each component within the coordinate cap.
    pub origin_mm: [f64; 3],
    /// Unit world direction of the line: finite, squared norm within 1e-6 of one.
    pub direction_mm: [f64; 3],
}

/// The authored inputs of an A14.3 bolt group (bolt amendment section 4): two points, a
/// reference plane with rotation, the position values, the offsets and the authoritative
/// spacings over a pinned fastener definition addressed by its digest, or, for a hole group,
/// over a hole diameter of its own. Every engine decision (crossing, length) has already run;
/// this library stores, bounds and re-reads the record.
#[derive(Debug, Clone, PartialEq)]
pub struct BoltGroup {
    /// Full UUIDv7 of every connected part, main part first: 1 to 1024 distinct plates, beams
    /// or columns.
    pub connects: Vec<String>,
    /// Content digest of the pinned fastener definition the group places; `None` for a hole
    /// group (`hole_mode = only`), which places no hardware.
    pub fastener: Option<ContentDigest>,
    /// World start of the row in millimetres, each component within the coordinate cap.
    pub point1_mm: [f64; 3],
    /// World end of the row.
    pub point2_mm: [f64; 3],
    /// Unit normal of the reference plane at zero rotation.
    pub plane_normal_mm: [f64; 3],
    /// Rotation about the row in radians.
    pub rotation_rad: f64,
    /// Offset of the whole group along the plane axis in millimetres.
    pub on_plane_mm: f64,
    /// Offset of the whole group along the shank axis in millimetres.
    pub depth_mm: f64,
    /// Distance along the row from `point1` to the first fastener, in millimetres.
    pub offset_start_mm: f64,
    /// `spacings`, `pitch` or `offset_end`: the stored pattern a moved `point2` re-expands.
    pub spacing_mode: String,
    /// The value of a `pitch` or `offset_end` pattern; `0.0` for `spacings`.
    pub spacing_value_mm: f64,
    /// The authoritative distances between neighbouring fasteners, one to 511 values.
    pub spacings_mm: Vec<f64>,
    /// The distances between neighbouring rows across the row line; empty is one row, and the
    /// attribute is then absent.
    pub row_spacings_mm: Vec<f64>,
    /// `auto` or `fixed`.
    pub length_mode: String,
    /// The resolved shank length in millimetres, one for the whole group; zero for a hole group.
    pub length_mm: f64,
    /// Whether a washer sits under the head.
    pub washer_under_head: bool,
    /// Whether a washer sits under the nut.
    pub washer_under_nut: bool,
    /// `generate`, `none` or `only` (bolt amendment section 5): whether a bolt group cuts holes
    /// in the parts it passes through; `only` is a hole group, which names no fastener.
    pub hole_mode: String,
    /// The clearance the generated holes use beyond the nominal diameter; `Some` exactly when
    /// `hole_mode` is `generate`.
    pub hole_clearance_mm: Option<f64>,
    /// The hole diameter of a hole group (the width of a slotted hole); `Some` exactly when
    /// `hole_mode` is `only`.
    pub hole_diameter_mm: Option<f64>,
    /// Total axial search length centred on the group plane. Absent means automatic.
    pub cut_depth_mm: Option<f64>,
    /// `round` or `slotted`; `round` for a group that cuts no hole.
    pub hole_type: String,
    /// The overall length of a slotted hole; `Some` exactly when `hole_type` is `slotted`.
    pub slot_length_mm: Option<f64>,
    /// `x` (along the row) or `y` (across it); `Some` exactly when `hole_type` is `slotted`.
    pub slot_axis: Option<String>,
}

impl BoltGroup {
    /// Whether the optional attribute `name` is authored for this record.
    fn authors(&self, name: &str) -> bool {
        match name {
            "steel:bolt:fastener" => self.fastener.is_some(),
            "steel:bolt:holeClearanceMm" => self.hole_clearance_mm.is_some(),
            "steel:bolt:cutDepthMm" => self.cut_depth_mm.is_some(),
            "steel:bolt:holeDiameterMm" => self.hole_diameter_mm.is_some(),
            "steel:bolt:slotLengthMm" => self.slot_length_mm.is_some(),
            "steel:bolt:slotAxis" => self.slot_axis.is_some(),
            _ => true,
        }
    }
}

/// The authored attributes of a weld, replaced as a whole; the size, the groove and the line
/// are authored only when they apply.
pub(super) const WELD: &[(&str, &str)] = &[
    ("steel:connection:type", "token"),
    ("steel:weld:type", "token"),
    ("steel:weld:sizeMm", "double"),
    ("steel:weld:penetration", "token"),
    ("steel:weld:gapMm", "double"),
    ("steel:weld:rootFaceMm", "double"),
    ("steel:weld:grooveAngleRad", "double"),
    ("steel:weld:grooveRadiusMm", "double"),
    ("steel:weld:preparation", "token"),
    ("steel:weld:location", "token"),
    ("steel:weld:side", "token"),
    ("steel:weld:pathSource", "token"),
    ("steel:weld:pathMm", "double3[]"),
    ("steel:weld:pathCounts", "int[]"),
    ("steel:weld:legsMm", "double3[]"),
    ("steel:weld:groovesMm", "double3[]"),
    ("steel:weld:allAround", "token"),
    ("steel:weld:contour", "token"),
    ("bim:connects", "rel"),
];
pub(super) const BOLT: &[(&str, &str)] = &[
    ("steel:connection:type", "token"),
    ("steel:bolt:diameterMm", "double"),
    ("steel:bolt:count", "int"),
    ("steel:bolt:pitchMm", "double"),
    ("steel:bolt:originMm", "double3"),
    ("steel:bolt:directionMm", "double3"),
    ("bim:connects", "rel"),
];
/// The authored attributes of an A14.3 bolt group, replaced as a whole; the fastener digest,
/// the clearance, the hole diameter and the slot are authored only when they apply.
pub(super) const BOLT_GROUP: &[(&str, &str)] = &[
    ("steel:bolt:fastener", "string"),
    ("steel:bolt:point1Mm", "double3"),
    ("steel:bolt:point2Mm", "double3"),
    ("steel:bolt:planeNormalMm", "double3"),
    ("steel:bolt:rotationRad", "double"),
    ("steel:bolt:onPlaneMm", "double"),
    ("steel:bolt:depthMm", "double"),
    ("steel:bolt:offsetStartMm", "double"),
    ("steel:bolt:spacingMode", "token"),
    ("steel:bolt:spacingValueMm", "double"),
    ("steel:bolt:spacingsMm", "double[]"),
    ("steel:bolt:lengthMode", "token"),
    ("steel:bolt:lengthMm", "double"),
    ("steel:bolt:washerUnderHead", "bool"),
    ("steel:bolt:washerUnderNut", "bool"),
    ("steel:bolt:holeMode", "token"),
    ("steel:bolt:holeClearanceMm", "double"),
    ("steel:bolt:rowSpacingsMm", "double[]"),
    ("steel:bolt:cutDepthMm", "double"),
    ("steel:bolt:holeDiameterMm", "double"),
    ("steel:bolt:holeType", "token"),
    ("steel:bolt:slotLengthMm", "double"),
    ("steel:bolt:slotAxis", "token"),
];

/// A connection takes no material and sits at the identity pose.
fn identity_connection(e: &Element) -> Result<(), Diagnostic> {
    if e.material.is_some()
        || e.placement.translation_mm != [0.0; 3]
        || e.placement.orientation_xyzw != [0.0, 0.0, 0.0, 1.0]
    {
        return Err(unsupported());
    }
    Ok(())
}

fn connects_two(
    connects: &[String; 2],
    e: &Element,
    message: &'static str,
    reads: &mut std::collections::BTreeSet<Footprint>,
) -> Result<(), Diagnostic> {
    let [main, secondary] = connects;
    if !uuid7(main) || !uuid7(secondary) {
        return Err(
            fail(ErrorCode::InvalidId, "invalid full element identity").with_rule("DV-BASE-001")
        );
    }
    if main == secondary || main == &e.id || secondary == &e.id {
        return Err(
            fail(ErrorCode::InvalidArgument, message).with_rule(if main == secondary {
                "DV-REL-007"
            } else {
                "DV-REL-006"
            }),
        );
    }
    // The parts' existence and kinds decide acceptance; they are only read.
    for part in [main, secondary] {
        reads.insert(Footprint {
            identity: part.clone(),
            group: Group::Lifecycle,
        });
    }
    Ok(())
}

fn connect_targets(connects: &[String], cx: &AuthorCx<'_>) -> Result<Vec<sdf::Path>, Diagnostic> {
    connects
        .iter()
        .map(|id| path(&target_path(id, ElementCategory::Part, cx.input, cx.prims)?))
        .collect()
}

impl ShapeHook for Weld {
    fn as_any(&self) -> &dyn Any {
        self
    }

    fn same_as(&self, other: &dyn ShapeHook) -> bool {
        other.as_any().downcast_ref::<Self>() == Some(self)
    }

    fn kind_token(&self) -> &'static str {
        "connection"
    }

    fn category(&self) -> ElementCategory {
        ElementCategory::Connection
    }

    fn author(&self, cx: &mut AuthorCx<'_>) -> Result<(), Diagnostic> {
        self.author_properties(cx.data, cx.path)?;
        let targets = connect_targets(&self.connects, cx)?;
        relationship_targets(cx.data, cx.path, "bim:connects", Some(targets))
    }

    fn attributes(&self) -> Vec<(&'static str, &'static str)> {
        self.authored()
    }

    fn validate(&self, cx: &mut ValidateCx<'_>) -> Result<(), Diagnostic> {
        identity_connection(cx.element)?;
        self.check()?;
        connects_two(
            &self.connects,
            cx.element,
            "a weld connects two distinct other parts",
            cx.reads,
        )
    }

    fn check_finite(&self) -> Result<(), Diagnostic> {
        finite(self.numbers())
    }
}

/// The replacement of the properties and the line of a weld as a whole (A15). The engine has
/// already placed the line; this writes it and removes the old solid, which the batch writes
/// again when the weld still has a line. The `connects` record stays as it is.
#[derive(Debug, Clone, PartialEq)]
pub struct ReplaceWeld {
    /// Full target UUIDv7.
    pub id: String,
    /// The complete new record; its parts are those the weld already connects.
    pub weld: Weld,
}

impl ChangeHook for ReplaceWeld {
    fn as_any(&self) -> &dyn Any {
        self
    }

    fn same_as(&self, other: &dyn ChangeHook) -> bool {
        other.as_any().downcast_ref::<Self>() == Some(self)
    }

    fn target(&self) -> &str {
        &self.id
    }

    fn group_key(&self) -> &'static str {
        "steel:weld"
    }

    fn targets_kind(&self, kind: &str) -> bool {
        kind == "connection"
    }

    fn groups(&self) -> (&'static [Group], &'static [Group]) {
        (
            &[Group::Lifecycle, Group::ShapeInputs, Group::Relationship],
            &[Group::ShapeInputs, Group::Derived],
        )
    }

    fn validate(&self, _cx: &mut ChangeValidateCx<'_>) -> Result<(), Diagnostic> {
        self.weld.check()
    }

    fn check_finite(&self) -> Result<(), Diagnostic> {
        self.weld.check_finite()
    }

    fn author(&self, cx: &mut ChangeAuthorCx<'_>) -> Result<(), Diagnostic> {
        self.weld.author_properties(cx.data, cx.path)
    }

    fn attributes(&self) -> Vec<(&'static str, &'static str)> {
        let mut out = self.weld.authored();
        out.retain(|(name, _)| *name != "bim:connects");
        out
    }

    fn invalidates_derived(&self) -> bool {
        true
    }
}

impl ShapeHook for Bolt {
    fn as_any(&self) -> &dyn Any {
        self
    }

    fn same_as(&self, other: &dyn ShapeHook) -> bool {
        other.as_any().downcast_ref::<Self>() == Some(self)
    }

    fn kind_token(&self) -> &'static str {
        "connection"
    }

    fn category(&self) -> ElementCategory {
        ElementCategory::Connection
    }

    fn author(&self, cx: &mut AuthorCx<'_>) -> Result<(), Diagnostic> {
        let (p, b) = (cx.path, self);
        attr(
            cx.data,
            p,
            "steel:connection:type",
            "token",
            sdf::Value::Token("bolt_group".into()),
        )?;
        attr(
            cx.data,
            p,
            "steel:bolt:diameterMm",
            "double",
            sdf::Value::Double(b.diameter_mm),
        )?;
        // The engine admits 1 to 512 bolts, so the count always fits an int.
        attr(
            cx.data,
            p,
            "steel:bolt:count",
            "int",
            sdf::Value::Int(i32::try_from(b.count).map_err(|_| limit())?),
        )?;
        attr(
            cx.data,
            p,
            "steel:bolt:pitchMm",
            "double",
            sdf::Value::Double(b.pitch_mm),
        )?;
        let [ox, oy, oz] = b.origin_mm;
        attr(
            cx.data,
            p,
            "steel:bolt:originMm",
            "double3",
            sdf::Value::vec3d(ox, oy, oz),
        )?;
        let [dx, dy, dz] = b.direction_mm;
        attr(
            cx.data,
            p,
            "steel:bolt:directionMm",
            "double3",
            sdf::Value::vec3d(dx, dy, dz),
        )?;
        let targets = connect_targets(&b.connects, cx)?;
        relationship_targets(cx.data, p, "bim:connects", Some(targets))
    }

    fn attributes(&self) -> Vec<(&'static str, &'static str)> {
        BOLT.to_vec()
    }

    fn validate(&self, cx: &mut ValidateCx<'_>) -> Result<(), Diagnostic> {
        let b = self;
        identity_connection(cx.element)?;
        finite([b.diameter_mm])?;
        if b.diameter_mm <= 0.0 {
            return Err(invalid());
        }
        cap([b.diameter_mm], 1000.0)?;
        if b.count == 0 || b.count > 512 {
            return Err(invalid());
        }
        finite([b.pitch_mm])?;
        if b.pitch_mm <= 0.0 {
            return Err(invalid());
        }
        cap([b.pitch_mm], 1e6)?;
        finite(b.origin_mm)?;
        cap(b.origin_mm, 1e9)?;
        finite(b.direction_mm)?;
        let squared = b.direction_mm.iter().map(|v| v * v).sum::<f64>();
        if (squared - 1.0).abs() > 1e-6 {
            return Err(invalid());
        }
        connects_two(
            &b.connects,
            cx.element,
            "a bolt group connects two distinct other parts",
            cx.reads,
        )
    }

    fn check_finite(&self) -> Result<(), Diagnostic> {
        finite(
            [self.diameter_mm, self.pitch_mm]
                .into_iter()
                .chain(self.origin_mm)
                .chain(self.direction_mm),
        )
    }
}

impl ShapeHook for BoltGroup {
    fn as_any(&self) -> &dyn Any {
        self
    }

    fn same_as(&self, other: &dyn ShapeHook) -> bool {
        other.as_any().downcast_ref::<Self>() == Some(self)
    }

    fn kind_token(&self) -> &'static str {
        "connection"
    }

    fn category(&self) -> ElementCategory {
        ElementCategory::Connection
    }

    fn author(&self, cx: &mut AuthorCx<'_>) -> Result<(), Diagnostic> {
        author_bolt_group(cx.data, cx.path, self)?;
        let targets = connect_targets(&self.connects, cx)?;
        relationship_targets(cx.data, cx.path, "bim:connects", Some(targets))
    }

    fn attributes(&self) -> Vec<(&'static str, &'static str)> {
        let mut out = vec![("steel:connection:type", "token"), ("bim:connects", "rel")];
        for &(name, ty) in BOLT_GROUP {
            if self.authors(name) {
                out.push((name, ty));
            }
        }
        out
    }

    fn validate(&self, cx: &mut ValidateCx<'_>) -> Result<(), Diagnostic> {
        let b = self;
        bolt_group_connects(&b.connects, &cx.element.id)?;
        bolt_group_values(b)?;
        // The pinned definition travels by digest: either this batch pins it as a resource or
        // the model already holds it. Either way the stored record must agree with the
        // definition's own values.
        if let Some(fastener) = b.fastener {
            let spec = fastener_definition(cx.input, cx.prims, fastener)?;
            bolt_group_against(&spec, b)?;
            cx.reads.insert(Footprint {
                identity: fastener.to_string(),
                group: Group::Relationship,
            });
        }
        for part in &b.connects {
            cx.reads.insert(Footprint {
                identity: part.clone(),
                group: Group::Lifecycle,
            });
        }
        Ok(())
    }

    fn check_finite(&self) -> Result<(), Diagnostic> {
        finite(
            self.point1_mm
                .into_iter()
                .chain(self.point2_mm)
                .chain(self.plane_normal_mm)
                .chain([
                    self.rotation_rad,
                    self.on_plane_mm,
                    self.depth_mm,
                    self.offset_start_mm,
                    self.spacing_value_mm,
                    self.length_mm,
                ])
                .chain(self.spacings_mm.iter().copied())
                .chain(self.row_spacings_mm.iter().copied())
                .chain(self.hole_clearance_mm)
                .chain(self.cut_depth_mm)
                .chain(self.hole_diameter_mm)
                .chain(self.slot_length_mm),
        )
    }
}

/// The replacement of the complete authored record of an A14.3 bolt group as a whole (bolt
/// amendment section 6): the seventeen `steel:bolt:*` attributes and the `bim:connects` record,
/// with the five A05 annotation attributes removed. The engine has already decided the
/// placement; this writes it. It is also the upgrade path of a stored A05 group.
#[derive(Debug, Clone, PartialEq)]
pub struct ReplaceBoltGroup {
    /// Full target UUIDv7.
    pub id: String,
    /// The complete new record.
    pub group: BoltGroup,
}

impl ChangeHook for ReplaceBoltGroup {
    fn as_any(&self) -> &dyn Any {
        self
    }

    fn same_as(&self, other: &dyn ChangeHook) -> bool {
        other.as_any().downcast_ref::<Self>() == Some(self)
    }

    fn target(&self) -> &str {
        &self.id
    }

    fn group_key(&self) -> &'static str {
        "steel:bolt"
    }

    fn targets_kind(&self, kind: &str) -> bool {
        kind == "connection"
    }

    // The complete authored inputs and the `connects` record are replaced as a whole (A14.3);
    // a connection derives no body, so no derived group is written.
    fn groups(&self) -> (&'static [Group], &'static [Group]) {
        (
            &[Group::Lifecycle, Group::ShapeInputs, Group::Relationship],
            &[Group::ShapeInputs, Group::Relationship],
        )
    }

    fn validate(&self, cx: &mut ChangeValidateCx<'_>) -> Result<(), Diagnostic> {
        let group = &self.group;
        bolt_group_connects(&group.connects, &self.id)?;
        bolt_group_values(group)?;
        // A repin in the same batch or the pinned definition the model already holds.
        if let Some(fastener) = group.fastener {
            let spec = fastener_definition(cx.input, cx.prims, fastener)?;
            bolt_group_against(&spec, group)?;
            cx.reads.insert(Footprint {
                identity: fastener.to_string(),
                group: Group::Relationship,
            });
        }
        for part in &group.connects {
            cx.reads.insert(Footprint {
                identity: part.clone(),
                group: Group::Lifecycle,
            });
        }
        Ok(())
    }

    fn check_finite(&self) -> Result<(), Diagnostic> {
        self.group.check_finite()
    }

    fn author(&self, cx: &mut ChangeAuthorCx<'_>) -> Result<(), Diagnostic> {
        // An A05 annotation group is upgraded by removing its five attributes; a group of this
        // slice replaces its own attributes as a whole.
        for (name, ty) in [
            ("steel:bolt:diameterMm", "double"),
            ("steel:bolt:count", "int"),
            ("steel:bolt:pitchMm", "double"),
            ("steel:bolt:originMm", "double3"),
            ("steel:bolt:directionMm", "double3"),
        ] {
            attribute(cx.data, cx.path, name, ty, Opinion::Remove, true)?;
        }
        author_bolt_group(cx.data, cx.path, &self.group)?;
        let targets = self
            .group
            .connects
            .iter()
            .map(|id| path(&target_path(id, ElementCategory::Part, cx.input, cx.prims)?))
            .collect::<Result<Vec<_>, _>>()?;
        relationship_targets(cx.data, cx.path, "bim:connects", Some(targets))
    }

    fn attributes(&self) -> Vec<(&'static str, &'static str)> {
        let mut out = vec![("steel:connection:type", "token"), ("bim:connects", "rel")];
        for &(name, ty) in BOLT_GROUP {
            if self.group.authors(name) {
                out.push((name, ty));
            }
        }
        out
    }
}

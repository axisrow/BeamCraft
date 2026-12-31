// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Steel commands: the arguments that create and edit plates, members, holes, bends, welds and
//! bolts, and their model-level admission (F04 section 7). What is true of the arguments
//! regardless of geometry lives here; contour and thickness geometry is evaluated by the engine
//! with the kernel.

use super::edge_cut::EdgeCut;
pub use crate::model::fastener::FastenerSpec;
use beamcraft_geom::canonical_f64_bytes;
use beamcraft_geom::tolerance::ABSOLUTE_FLOOR_MM;
use beamcraft_model::command::{CommandError, Placement, label_is_valid};
use beamcraft_model::digest::{ContentDigest, Sha256};
use beamcraft_model::error::ErrorCode;
use beamcraft_model::id::{ElementId, OpId};
use beamcraft_model::limits::{
    BOLT_DIAMETER_CAP_MM, CONTOUR_POINT_CAP, COORDINATE_CAP_MM, DIMENSION_CAP_MM, MAX_ARRAY_COPIES,
    MAX_BOLT_GROUP_SIZE, MAX_MEMBER_PATH_POINTS, MAX_RELATIONSHIP_TARGETS, MAX_WELD_LENGTH_MM,
    MAX_WELD_PATH_POINTS, MIN_CONTOUR_POINTS, MIN_MEMBER_PATH_POINTS, MIN_WELD_PATH_POINTS,
    MIN_WELD_SEGMENT_MM, ORIENTATION_NORM_TOLERANCE, ROLL_CAP_RAD, WELD_SIZE_CAP_MM,
};

/// Which closed half-space of the cutting plane survives (F04 section 7 `CutByPlane`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeepSide {
    /// The side the plane normal points to (`normal . (p - point) >= 0`).
    Positive,
    /// The opposite side (`normal . (p - point) <= 0`).
    Negative,
}

impl KeepSide {
    /// The wire token.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Positive => "positive",
            Self::Negative => "negative",
        }
    }

    /// Parses the wire token; anything else is `None`.
    pub fn parse(token: &str) -> Option<Self> {
        match token {
            "positive" => Some(Self::Positive),
            "negative" => Some(Self::Negative),
            _ => None,
        }
    }
}

/// One owned `plane_cut` operation record of an element (F04 section 4, amendment A-2): the
/// plane parameters and the kept side, with the record identity the engine assigned it.
///
/// The plane is the exact set `normal . (p - point_mm) = 0` of the stored binary64 numbers; a
/// scaled normal describes the same plane. Whether the plane actually crosses the element (some
/// vertex strictly on each side, no face in the plane) is the kernel's decision at replay; a
/// tangent or missing plane refuses the command that authors or replays it.
///
/// A record with [`CutRecord::edge`] is a cut along one edge instead: the point and the normal are
/// then the start of the cut and its first direction.
#[derive(Debug, Clone, PartialEq)]
pub struct CutRecord {
    /// Full UUIDv7 of the record, unused in the project (`DUPLICATE_ID`).
    pub operation_id: OpId,
    /// The per-element ordinal the engine assigned in creation order; it names the cap face
    /// `cut:f.p<ordinal>` and is never reused or renumbered.
    pub ordinal: u16,
    /// A point of the cutting plane, element-local millimetres.
    pub point_mm: [f64; 3],
    /// A non-zero normal of the plane.
    pub normal: [f64; 3],
    /// The kept half-space.
    pub keep: KeepSide,
    /// The rest of a cut along an edge; `None` for a plane cut.
    pub edge: Option<EdgeCut>,
}

impl CutRecord {
    /// Every number the record stores.
    pub(crate) fn numbers(&self) -> impl Iterator<Item = f64> {
        let edge = self.edge.as_ref().map(EdgeCut::shape_inputs);
        self.point_mm
            .into_iter()
            .chain(self.normal)
            .chain(edge.into_iter().flatten())
    }

    /// Admits what does not depend on geometry: finiteness, the coordinate cap for the point and
    /// every normal component, and a non-zero normal. A non-finite number is
    /// `NON_FINITE_NUMBER`; a coordinate above 1,000,000,000 mm is `LIMIT_EXCEEDED`; a zero
    /// normal is `INVALID_ARGUMENT`.
    pub fn validate(&self) -> Result<(), CommandError> {
        if self
            .point_mm
            .iter()
            .chain(self.normal.iter())
            .any(|v| !v.is_finite())
        {
            return Err(CommandError::new(
                ErrorCode::NonFiniteNumber,
                "cut",
                "value is not finite",
            )
            .with_rule("DV-ATTR-003"));
        }
        if self
            .point_mm
            .iter()
            .chain(self.normal.iter())
            .any(|v| v.abs() > COORDINATE_CAP_MM)
        {
            return Err(CommandError::new(
                ErrorCode::LimitExceeded,
                "cut",
                "coordinate exceeds the coordinate cap",
            )
            .with_rule("DV-LIM-001"));
        }
        if self.normal.iter().all(|v| *v == 0.0) {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "cut",
                "the cutting plane needs a non-zero normal",
            ));
        }
        match &self.edge {
            None => Ok(()),
            Some(edge) if self.keep == KeepSide::Negative => {
                edge.validate(self.point_mm, self.normal)
            }
            Some(_) => Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "cut",
                "an edge cut keeps the negative side",
            )),
        }
    }
}

/// F04 section 7 `CutByPlane`: adds one `plane_cut` record to a valid plate, beam or column and
/// updates its derived data in one transaction. `operation_id` must be unused in the project;
/// the engine assigns the next ordinal of the target.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CutByPlane {
    /// The element to cut.
    pub target_id: ElementId,
    /// Full UUIDv7 of the new record; unused in the project.
    pub operation_id: OpId,
    /// A point of the cutting plane, element-local millimetres.
    pub point_mm: [f64; 3],
    /// A non-zero normal of the plane.
    pub normal: [f64; 3],
    /// The kept half-space.
    pub keep: KeepSide,
}

impl CutByPlane {
    /// Admits what does not depend on geometry or model state: finiteness, the coordinate cap
    /// and a non-zero normal, as [`CutRecord::validate`].
    pub fn validate_arguments(&self) -> Result<(), CommandError> {
        CutRecord {
            operation_id: self.operation_id,
            ordinal: 0,
            point_mm: self.point_mm,
            normal: self.normal,
            keep: self.keep,
            edge: None,
        }
        .validate()
    }

    /// SHA-256 of a versioned, length-prefixed binary encoding of the validated arguments, with
    /// signed zero normalized; the same deterministic digest form as
    /// [`CreatePlate::content_fingerprint`].
    pub fn content_fingerprint(&self) -> Result<ContentDigest, CommandError> {
        self.validate_arguments()?;
        let bad =
            || CommandError::new(ErrorCode::NonFiniteNumber, "cut", "value cannot be encoded");
        let mut bytes = Vec::with_capacity(128);
        bytes.extend_from_slice(b"BeamCraft/A03/CutByPlane/v1\0");
        bytes.extend_from_slice(self.target_id.as_bytes());
        bytes.extend_from_slice(self.operation_id.as_bytes());
        bytes.push(match self.keep {
            KeepSide::Positive => 0,
            KeepSide::Negative => 1,
        });
        for v in self.point_mm.into_iter().chain(self.normal) {
            bytes.extend_from_slice(&canonical_f64_bytes(v).map_err(|_| bad())?);
        }
        Sha256::digest(&bytes).map_err(|_| {
            CommandError::new(ErrorCode::LimitExceeded, "content", "content is too large")
                .with_rule("DV-LIM-001")
        })
    }
}

/// Where the thickness of a plate is laid off from its contour plane (A12.1, the F04 plate
/// amendment section 1). The contour lies in the element-local plane `z = 0`; the side names the
/// band of `z` that carries the material. The side is the axis of the element-local frame, not a
/// world direction: a rotated placement turns it with the plate. Volume, area and mass do not
/// depend on it; the mesh does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlateSide {
    /// Material between `z = 0` and `z = +t`. The default, and what every plate authored before
    /// the field existed reads as.
    Top,
    /// Material between `z = -t/2` and `z = +t/2`, half on each side of the contour plane.
    Middle,
    /// Material between `z = -t` and `z = 0`, laid off in `-Z`.
    Bottom,
}

impl PlateSide {
    /// The wire token.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::Middle => "middle",
            Self::Bottom => "bottom",
        }
    }

    /// Parses the wire token.
    pub fn parse(token: &str) -> Option<Self> {
        match token {
            "top" => Some(Self::Top),
            "middle" => Some(Self::Middle),
            "bottom" => Some(Self::Bottom),
            _ => None,
        }
    }

    /// The element-local `z` of the material's lower face for a plate of the given thickness:
    /// `0`, `-t/2` or `-t`. Halving a finite `f64` and negating it are exact, so the offset is
    /// the authored thickness unchanged.
    pub const fn offset_mm(self, thickness_mm: f64) -> f64 {
        match self {
            Self::Top => 0.0,
            Self::Middle => -thickness_mm / 2.0,
            Self::Bottom => -thickness_mm,
        }
    }
}

/// The outline shape at a plate corner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CornerStyle {
    /// Leave the authored corner sharp.
    Sharp,
    /// Replace the corner with one straight segment.
    Chamfer,
    /// Use an arc tangent to both edges.
    Round,
    /// Cut an arc centred on the authored vertex.
    Arc,
    /// Pass a circular arc through the authored vertex.
    ArcPoint,
    /// Use legs perpendicular to the adjacent edges.
    Square,
    /// Use legs parallel to the adjacent edges.
    SquareParallel,
    /// Combine a straight segment with a circular arc.
    LineArc,
}

impl CornerStyle {
    /// Available outline shapes in editor order.
    pub const ALL: [Self; 8] = [
        Self::Sharp,
        Self::Chamfer,
        Self::Round,
        Self::Arc,
        Self::ArcPoint,
        Self::Square,
        Self::SquareParallel,
        Self::LineArc,
    ];

    /// Wire token for the shape.
    pub const fn token(self) -> &'static str {
        match self {
            Self::Sharp => "sharp",
            Self::Chamfer => "chamfer",
            Self::Round => "round",
            Self::Arc => "arc",
            Self::ArcPoint => "arc-point",
            Self::Square => "square",
            Self::SquareParallel => "square-parallel",
            Self::LineArc => "line-arc",
        }
    }

    /// Reads a wire token.
    pub fn parse(token: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|style| style.token() == token)
    }

    /// Number of active outline dimensions.
    pub const fn dimension_count(self) -> usize {
        match self {
            Self::Sharp | Self::ArcPoint => 0,
            Self::Round | Self::Arc => 1,
            Self::Chamfer | Self::Square | Self::SquareParallel | Self::LineArc => 2,
        }
    }
}

/// The treatment of one contour vertex (A12.2, the F04 plate amendment section 2). The authored
/// contour keeps the sharp corner point; the treatment is an authored parameter, so a rounded
/// corner stays editable by its radius and is never a stored polygon.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CornerTreatment {
    /// The corner is replaced by a straight cut. `d1_mm` is measured from the vertex along the
    /// edge towards the **previous** vertex, `d2_mm` along the edge towards the **next** vertex;
    /// equal values give the symmetric cut of a single authored distance.
    Chamfer {
        /// Cut distance along the previous edge, in millimetres.
        d1_mm: f64,
        /// Cut distance along the next edge, in millimetres.
        d2_mm: f64,
    },
    /// The corner is replaced by a circular arc of the given radius, tangent to both edges.
    Round {
        /// Arc radius in millimetres.
        radius_mm: f64,
    },
    /// A general outline shape with independent local Z offsets of the faces.
    Profile {
        /// Outline shape.
        style: CornerStyle,
        /// Edge distances, or the radius in the first slot. Unused slots are zero.
        dimensions_mm: [f64; 2],
        /// Signed offsets of the upper and lower faces respectively, in millimetres.
        offsets_mm: [f64; 2],
    },
}

impl CornerTreatment {
    /// Builds a treatment, keeping the original representation of unshifted lines and rounds.
    /// A sharp corner with no offsets has no treatment record.
    pub fn new(style: CornerStyle, dimensions_mm: [f64; 2], offsets_mm: [f64; 2]) -> Option<Self> {
        match (style, offsets_mm) {
            (CornerStyle::Sharp, [0.0, 0.0]) => None,
            (CornerStyle::Chamfer, [0.0, 0.0]) => Some(Self::Chamfer {
                d1_mm: dimensions_mm[0],
                d2_mm: dimensions_mm[1],
            }),
            (CornerStyle::Round, [0.0, 0.0]) => Some(Self::Round {
                radius_mm: dimensions_mm[0],
            }),
            _ => Some(Self::Profile {
                style,
                dimensions_mm,
                offsets_mm,
            }),
        }
    }

    /// Returns the shape, active dimensions and face offsets used by the editor and exchanges.
    pub const fn components(self) -> (CornerStyle, [f64; 2], [f64; 2]) {
        match self {
            Self::Chamfer { d1_mm, d2_mm } => (CornerStyle::Chamfer, [d1_mm, d2_mm], [0.0; 2]),
            Self::Round { radius_mm } => (CornerStyle::Round, [radius_mm, 0.0], [0.0; 2]),
            Self::Profile {
                style,
                dimensions_mm,
                offsets_mm,
            } => (style, dimensions_mm, offsets_mm),
        }
    }

    /// The wire token of the treatment kind.
    pub const fn kind(self) -> &'static str {
        self.components().0.token()
    }

    /// Stable profile code and scalar payload for geometry and command fingerprints.
    pub fn profile_key(self) -> (u8, [f64; 4]) {
        let (style, [a, b], [upper, lower]) = self.components();
        let code = match style {
            CornerStyle::Sharp => 3,
            CornerStyle::Chamfer => 4,
            CornerStyle::Round => 5,
            CornerStyle::Arc => 6,
            CornerStyle::ArcPoint => 7,
            CornerStyle::Square => 8,
            CornerStyle::SquareParallel => 9,
            CornerStyle::LineArc => 10,
        };
        (code, [a, b, upper, lower])
    }

    /// Reads the USD corner arrays, including the optional upper and lower offsets.
    pub fn from_attributes(
        kind: &str,
        d1: f64,
        d2: f64,
        radius: f64,
        offsets: [f64; 2],
    ) -> Option<Self> {
        let style = CornerStyle::parse(kind)?;
        let dimensions = match style.dimension_count() {
            0 if [d1, d2, radius] == [0.0; 3] => [0.0; 2],
            1 if [d1, d2] == [0.0; 2] => [radius, 0.0],
            2 if radius == 0.0 => [d1, d2],
            _ => return None,
        };
        Self::new(style, dimensions, offsets)
    }

    /// Supplies the three legacy dimension arrays of a USD corner record.
    pub fn attribute_dimensions(self) -> [f64; 3] {
        let (style, [a, b], _) = self.components();
        if style.dimension_count() == 1 {
            [0.0, 0.0, a]
        } else {
            [a, b, 0.0]
        }
    }

    /// Returns the numeric command parameters for fingerprints, preserving legacy encodings.
    fn command_key(self) -> (u8, [f64; 2], Option<[f64; 2]>) {
        match self {
            Self::Chamfer { d1_mm, d2_mm } => (1, [d1_mm, d2_mm], None),
            Self::Round { radius_mm } => (2, [radius_mm; 2], None),
            Self::Profile { .. } => {
                let (code, [a, b, upper, lower]) = self.profile_key();
                (code, [a, b], Some([upper, lower]))
            }
        }
    }
}

/// One contour vertex's corner treatment (A12.2): the vertex is named by its position in the
/// authored contour (amendment section 3, decision O-1: no stable vertex ids).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlateCorner {
    /// Position of the vertex in the authored contour, `0` to point count - 1.
    pub vertex: usize,
    /// The treatment authored on it.
    pub treatment: CornerTreatment,
}

impl PlateCorner {
    /// Admits one corner: the parameters are finite (`NON_FINITE_NUMBER`), greater than zero
    /// (`INVALID_ARGUMENT`) and within the F04 coordinate cap (`LIMIT_EXCEEDED`).
    pub fn validate(&self) -> Result<(), CommandError> {
        let (style, dimensions, offsets) = self.treatment.components();
        if dimensions.iter().chain(&offsets).any(|v| !v.is_finite()) {
            return Err(CommandError::new(
                ErrorCode::NonFiniteNumber,
                "corner",
                "corner treatment value is not finite",
            )
            .with_rule("DV-ATTR-003"));
        }
        if dimensions
            .iter()
            .take(style.dimension_count())
            .any(|v| *v <= 0.0)
            || dimensions
                .iter()
                .skip(style.dimension_count())
                .any(|v| *v != 0.0)
            || Self::is_noncanonical(self.treatment)
        {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "corner",
                "corner treatment value is not positive",
            ));
        }
        if dimensions
            .iter()
            .chain(&offsets)
            .any(|v| v.abs() > COORDINATE_CAP_MM)
        {
            return Err(CommandError::new(
                ErrorCode::LimitExceeded,
                "corner",
                "corner treatment value exceeds the coordinate cap",
            )
            .with_rule("DV-LIM-001"));
        }
        Ok(())
    }

    fn is_noncanonical(treatment: CornerTreatment) -> bool {
        let (style, dimensions, offsets) = treatment.components();
        CornerTreatment::new(style, dimensions, offsets) != Some(treatment)
    }
}

/// Replace the parameters of an existing cut record, preserving its identity and ordinal.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UpdateCut {
    /// Target, record identity and replacement plane in element-local millimetres.
    pub cut: CutByPlane,
}
impl UpdateCut {
    /// Validate the replacement independently of the target's geometry.
    pub fn validate_arguments(&self) -> Result<(), CommandError> {
        self.cut.validate_arguments()
    }
    /// Versioned request identity, distinct from creating the same plane.
    pub fn content_fingerprint(&self) -> Result<ContentDigest, CommandError> {
        let mut bytes = b"BeamCraft/A03/UpdateCut/v1\0".to_vec();
        bytes.extend_from_slice(self.cut.content_fingerprint()?.as_bytes());
        Sha256::digest(&bytes).map_err(|_| {
            CommandError::new(
                ErrorCode::LimitExceeded,
                "content",
                "cut request exceeds its bound",
            )
        })
    }
}

/// Delete one owned cut record. The logical request identity is separate from the record UUID.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemoveCut {
    /// Part whose operation list is edited.
    pub target_id: ElementId,
    /// Existing cut record; never interpreted as this request's operation identity.
    pub operation_id: OpId,
}
impl RemoveCut {
    /// Stable typed request digest, distinct from cut creation and replacement.
    pub fn content_fingerprint(&self) -> Result<ContentDigest, CommandError> {
        let mut bytes = b"BeamCraft/A03/RemoveCut/v1\0".to_vec();
        bytes.extend_from_slice(self.target_id.as_bytes());
        bytes.extend_from_slice(self.operation_id.as_bytes());
        Sha256::digest(&bytes).map_err(|_| {
            CommandError::new(
                ErrorCode::LimitExceeded,
                "content",
                "cut request exceeds its bound",
            )
        })
    }
}

/// F04 section 7 `CreatePlate`. `material_digest` pins an existing immutable material definition;
/// whether the digest resolves (`NOT_FOUND`) is the engine's decision, not an argument check.
#[derive(Debug, Clone, PartialEq)]
pub struct CreatePlate {
    /// The new element's full identity; creation also checks that it is unused.
    pub new_id: ElementId,
    /// Label, 1 to 256 UTF-8 bytes without control characters. Not an identity.
    pub name: String,
    /// Authored integer part class (P15); zero is the default.
    pub class: i32,
    /// Element-local contour, 3 to 1024 points, closure implicit.
    pub contour_points_mm: Vec<[f64; 3]>,
    /// Extrusion thickness in millimetres.
    pub thickness_mm: f64,
    /// Where the thickness is laid off from the contour plane (A12.1); absent means `top`.
    pub thickness_side: Option<PlateSide>,
    /// Corner treatments of authored contour vertices (A12.2); empty means every corner is
    /// sharp. Each vertex is named at most once; the geometry it must really turn is the
    /// engine's decision.
    pub corners: Vec<PlateCorner>,
    /// Rigid placement.
    pub placement: Placement,
    /// Optional pinned material definition.
    pub material_digest: Option<ContentDigest>,
    /// Through-hole polygons in the plate's local XY, each at least three points, clockwise as
    /// seen from +Z (the cutter convention of the kernel). Whether a hole is strictly inside the
    /// outline and clear of the others is the kernel's decision. Empty means a solid plate.
    pub holes_mm: Vec<Vec<[f64; 2]>>,
}

/// The explicit member kind of F04 section 7; it is independent of the USD model kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemberKind {
    /// A straight beam.
    Beam,
    /// A straight column.
    Column,
}

impl MemberKind {
    /// The `bim:elementKind` token.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Beam => "beam",
            Self::Column => "column",
        }
    }
}

/// Where the section of a beam or column sits across the member width (P14), along the rolled
/// local `X_m` of the F06 section 4 frame. The names are frame-relative, not world directions: a
/// rotated placement turns them with the member. `left` puts the section's bounding box in the
/// `-X_m` half of the frame, `right` in the `+X_m` half and `centre` straddles the axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SectionPlanePosition {
    /// The bounding box straddles the axis, from `-w/2` to `+w/2`. The default, and what every
    /// member authored before the field existed reads as.
    #[default]
    Centre,
    /// The bounding box occupies `-X_m`: from `-w` to `0`.
    Left,
    /// The bounding box occupies `+X_m`: from `0` to `+w`.
    Right,
}

impl SectionPlanePosition {
    /// The wire token.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Centre => "centre",
            Self::Left => "left",
            Self::Right => "right",
        }
    }

    /// Parses the wire token.
    pub fn parse(token: &str) -> Option<Self> {
        match token {
            "centre" => Some(Self::Centre),
            "left" => Some(Self::Left),
            "right" => Some(Self::Right),
            _ => None,
        }
    }

    /// Where the bounding-box centre moves along `X_m` for a section of the given width: `0`,
    /// `-w/2` or `+w/2`. Halving a finite `f64` and negating it are exact.
    pub const fn half_shift_mm(self, width_mm: f64) -> f64 {
        match self {
            Self::Centre => 0.0,
            Self::Left => -width_mm / 2.0,
            Self::Right => width_mm / 2.0,
        }
    }
}

/// Where the section of a beam or column sits along the member height (P14), along the rolled
/// local `Y_m` of the F06 section 4 frame. The names are frame-relative, not world directions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SectionDepthPosition {
    /// The bounding box straddles the axis, from `-h/2` to `+h/2`. The default.
    #[default]
    Centre,
    /// The bounding box occupies `-Y_m`: from `-h` to `0`.
    Front,
    /// The bounding box occupies `+Y_m`: from `0` to `+h`.
    Back,
}

impl SectionDepthPosition {
    /// The wire token.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Centre => "centre",
            Self::Front => "front",
            Self::Back => "back",
        }
    }

    /// Parses the wire token.
    pub fn parse(token: &str) -> Option<Self> {
        match token {
            "centre" => Some(Self::Centre),
            "front" => Some(Self::Front),
            "back" => Some(Self::Back),
            _ => None,
        }
    }

    /// Where the bounding-box centre moves along `Y_m` for a section of the given height: `0`,
    /// `-h/2` or `+h/2`. Halving a finite `f64` and negating it are exact.
    pub const fn half_shift_mm(self, height_mm: f64) -> f64 {
        match self {
            Self::Centre => 0.0,
            Self::Front => -height_mm / 2.0,
            Self::Back => height_mm / 2.0,
        }
    }
}

/// The authored position of the section about the member axis (P14): where the section's
/// bounding-box centre sits in the rolled element-local section plane and where the solid
/// physically starts and ends along the axis. The axis points stay the modelling line; the
/// offsets move the material. All values are element-local and turn with the roll and the
/// placement. The rotation about the axis is the existing `roll_rad`; it composes with this
/// position the same way it composes with the frame. The default value is the centred, unshifted
/// position: the body every member authored before the field existed reads as, bit for bit.
///
/// The shift of the bounding-box centre is `plane.half_shift_mm(w) + plane_offset_mm` along the
/// rolled `X_m` and `depth.half_shift_mm(h) + depth_offset_mm` along the rolled `Y_m`. The solid
/// spans `p1 + start_offset_mm * u .. p2 + end_offset_mm * u` along the unit axis `u`, so its
/// length is the axis length moved by `end_offset_mm - start_offset_mm` and must stay positive.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SectionPlacement {
    /// Across-width position of the section.
    pub plane: SectionPlanePosition,
    /// Extra shift along `X_m` in millimetres, applied after [`SectionPlanePosition`].
    pub plane_offset_mm: f64,
    /// Along-height position of the section.
    pub depth: SectionDepthPosition,
    /// Extra shift along `Y_m` in millimetres, applied after [`SectionDepthPosition`].
    pub depth_offset_mm: f64,
    /// Offset of the solid's start face along `+u` in millimetres.
    pub start_offset_mm: f64,
    /// Offset of the solid's end face along `+u` in millimetres.
    pub end_offset_mm: f64,
}

impl SectionPlacement {
    /// True when nothing is displaced. A member with the default position evaluates exactly as
    /// it did before the field existed: the same mesh bytes, quantities and signatures.
    pub fn is_default(&self) -> bool {
        self.plane == SectionPlanePosition::Centre
            && self.depth == SectionDepthPosition::Centre
            && self.plane_offset_mm == 0.0
            && self.depth_offset_mm == 0.0
            && self.start_offset_mm == 0.0
            && self.end_offset_mm == 0.0
    }
}

/// F04 section 7 `CreateStraightMember`: a straight member with a pinned profile (required) and
/// an optional pinned material. Whether the digests resolve (`NOT_FOUND`) and the shape (axis
/// length, supported section) are the engine's decisions, not argument checks.
#[derive(Debug, Clone, PartialEq)]
pub struct CreateStraightMember {
    /// The new element's full identity.
    pub new_id: ElementId,
    /// Beam or column.
    pub kind: MemberKind,
    /// Label, 1 to 256 UTF-8 bytes without control characters.
    pub name: String,
    /// Authored integer part class (P15); zero is the default.
    pub class: i32,
    /// The two element-local axis points `p1` and `p2`.
    pub axis_points_mm: [[f64; 3]; 2],
    /// Pinned profile definition.
    pub profile_digest: ContentDigest,
    /// Rigid placement.
    pub placement: Placement,
    /// Explicit roll about the member axis; `None` is zero.
    pub roll_rad: Option<f64>,
    /// The authored position of the section about the axis (P14); absence is the centred
    /// default and stores no attributes.
    pub section_placement: Option<SectionPlacement>,
    /// Optional pinned material definition.
    pub material_digest: Option<ContentDigest>,
}

impl CreateStraightMember {
    /// Admits what does not depend on geometry: label, finiteness, the coordinate and roll caps
    /// and the placement. A non-finite number is `NON_FINITE_NUMBER`; a coordinate above
    /// 1,000,000,000 mm or a roll above 2 pi is `LIMIT_EXCEEDED`.
    pub fn validate_arguments(&self) -> Result<(), CommandError> {
        if !label_is_valid(&self.name) {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "name",
                "label must be 1 to 256 bytes without control characters",
            )
            .with_rule("DV-BASE-003"));
        }
        let roll = self.roll_rad.unwrap_or(0.0);
        if !roll.is_finite() || self.axis_points_mm.iter().flatten().any(|v| !v.is_finite()) {
            return Err(CommandError::new(
                ErrorCode::NonFiniteNumber,
                "axis_points_mm",
                "value is not finite",
            )
            .with_rule("DV-ATTR-003"));
        }
        if self
            .axis_points_mm
            .iter()
            .flatten()
            .any(|v| v.abs() > COORDINATE_CAP_MM)
        {
            return Err(CommandError::new(
                ErrorCode::LimitExceeded,
                "axis_points_mm",
                "coordinate exceeds the coordinate cap",
            )
            .with_rule("DV-LIM-001"));
        }
        if roll.abs() > ROLL_CAP_RAD {
            return Err(CommandError::new(
                ErrorCode::LimitExceeded,
                "roll_rad",
                "roll exceeds 2 pi",
            )
            .with_rule("DV-LIM-001"));
        }
        if let Some(placement) = &self.section_placement {
            let offsets = [
                placement.plane_offset_mm,
                placement.depth_offset_mm,
                placement.start_offset_mm,
                placement.end_offset_mm,
            ];
            if offsets.iter().any(|v| !v.is_finite()) {
                return Err(CommandError::new(
                    ErrorCode::NonFiniteNumber,
                    "section_placement",
                    "value is not finite",
                )
                .with_rule("DV-ATTR-003"));
            }
            if offsets.iter().any(|v| v.abs() > DIMENSION_CAP_MM) {
                return Err(CommandError::new(
                    ErrorCode::LimitExceeded,
                    "section_placement",
                    "offset exceeds the dimension cap",
                )
                .with_rule("DV-LIM-001"));
            }
        }
        self.placement.validate()
    }

    /// SHA-256 of a versioned, length-prefixed binary encoding of the validated arguments, with
    /// signed zero normalized; like [`CreatePlate::content_fingerprint`] it is not the F04
    /// canonical form.
    pub fn content_fingerprint(&self) -> Result<ContentDigest, CommandError> {
        self.validate_arguments()?;
        let bad = || {
            CommandError::new(
                ErrorCode::NonFiniteNumber,
                "axis_points_mm",
                "value cannot be encoded",
            )
            .with_rule("DV-ATTR-003")
        };
        let mut bytes = Vec::with_capacity(256);
        bytes.extend_from_slice(b"BeamCraft/P03/CreateStraightMember/v5\0");
        bytes.extend_from_slice(self.new_id.as_bytes());
        bytes.push(match self.kind {
            MemberKind::Beam => 0,
            MemberKind::Column => 1,
        });
        let name = self.name.as_bytes();
        bytes.extend_from_slice(&(name.len() as u64).to_le_bytes());
        bytes.extend_from_slice(name);
        bytes.extend_from_slice(&self.class.to_le_bytes());
        bytes.extend_from_slice(self.profile_digest.as_bytes());
        match &self.material_digest {
            Some(digest) => {
                bytes.push(1);
                bytes.extend_from_slice(digest.as_bytes());
            }
            None => bytes.push(0),
        }
        match self.roll_rad {
            Some(roll) => {
                bytes.push(1);
                bytes.extend_from_slice(&canonical_f64_bytes(roll).map_err(|_| bad())?);
            }
            None => bytes.push(0),
        }
        match &self.section_placement {
            None => bytes.push(0),
            Some(p) => {
                bytes.push(1);
                bytes.push(match p.plane {
                    SectionPlanePosition::Centre => 0,
                    SectionPlanePosition::Left => 1,
                    SectionPlanePosition::Right => 2,
                });
                bytes.push(match p.depth {
                    SectionDepthPosition::Centre => 0,
                    SectionDepthPosition::Front => 1,
                    SectionDepthPosition::Back => 2,
                });
                for v in [
                    p.plane_offset_mm,
                    p.depth_offset_mm,
                    p.start_offset_mm,
                    p.end_offset_mm,
                ] {
                    bytes.extend_from_slice(&canonical_f64_bytes(v).map_err(|_| bad())?);
                }
            }
        }
        let mut scalars = self
            .axis_points_mm
            .iter()
            .flatten()
            .copied()
            .chain(self.placement.translation_mm)
            .chain(self.placement.orientation_xyzw);
        scalars.try_for_each(|v| {
            bytes.extend_from_slice(&canonical_f64_bytes(v).map_err(|_| bad())?);
            Ok::<(), CommandError>(())
        })?;
        Sha256::digest(&bytes).map_err(|_| {
            CommandError::new(ErrorCode::LimitExceeded, "content", "content is too large")
                .with_rule("DV-LIM-001")
        })
    }
}

/// P13 curved member. `member.path_points_mm` is exactly start, on-arc, end.
/// The three points retain the arc's plane and direction; they are never stored as facets.
#[derive(Debug, Clone, PartialEq)]
pub struct CreateCurvedBeam {
    /// Shared identity, profile, material and pose, with three authored arc points.
    pub member: CreatePolybeam,
}
impl CreateCurvedBeam {
    /// Admit bounded, finite inputs. Circle existence is an engineering check.
    pub fn validate_arguments(&self) -> Result<(), CommandError> {
        self.member.validate_arguments()?;
        if self.member.path_points_mm.len() != 3 {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "arc_points_mm",
                "an arc requires exactly three points",
            ));
        }
        Ok(())
    }
    /// Request identity in a separate command domain from a three-point polybeam.
    pub fn content_fingerprint(&self) -> Result<ContentDigest, CommandError> {
        self.validate_arguments()?;
        let mut bytes = b"BeamCraft/P13/CreateCurvedBeam/v1\0".to_vec();
        bytes.extend_from_slice(self.member.content_fingerprint()?.as_bytes());
        Sha256::digest(&bytes).map_err(|_| {
            CommandError::new(
                ErrorCode::LimitExceeded,
                "command",
                "request encoding exceeds capacity",
            )
        })
    }
}

/// P12 `CreatePolybeam`: a member along a polyline path with one section along the whole path.
/// The section is the pinned profile (required), the optional material is a pinned definition,
/// and the path is at least three element-local points whose interior vertices the kernel
/// mitres; a two-point path is a straight member, not a polybeam. Whether the digests resolve
/// (`NOT_FOUND`), the chords are long enough and the section is supported are the engine's
/// decisions, not argument checks.
#[derive(Debug, Clone, PartialEq)]
pub struct CreatePolybeam {
    /// The new element's full identity.
    pub new_id: ElementId,
    /// Beam or column.
    pub kind: MemberKind,
    /// Label, 1 to 256 UTF-8 bytes without control characters.
    pub name: String,
    /// Authored integer part class (P15); zero is the default.
    pub class: i32,
    /// The ordered element-local path points, `MIN_MEMBER_PATH_POINTS` to
    /// `MAX_MEMBER_PATH_POINTS` of them.
    pub path_points_mm: Vec<[f64; 3]>,
    /// Pinned profile definition, one section along the whole path.
    pub profile_digest: ContentDigest,
    /// Rigid placement.
    pub placement: Placement,
    /// Optional pinned material definition.
    pub material_digest: Option<ContentDigest>,
}

impl CreatePolybeam {
    /// Admits what does not depend on geometry: label, point count, finiteness, the coordinate
    /// cap and the placement. A non-finite number is `NON_FINITE_NUMBER`; fewer than
    /// `MIN_MEMBER_PATH_POINTS` points is `INVALID_ARGUMENT` (a two-point path is a straight
    /// member), more than `MAX_MEMBER_PATH_POINTS` points or a coordinate above the coordinate
    /// cap is `LIMIT_EXCEEDED`.
    pub fn validate_arguments(&self) -> Result<(), CommandError> {
        if !label_is_valid(&self.name) {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "name",
                "label must be 1 to 256 bytes without control characters",
            )
            .with_rule("DV-BASE-003"));
        }
        if self.path_points_mm.len() < MIN_MEMBER_PATH_POINTS {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "path_points_mm",
                "a polybeam path needs at least three points",
            ));
        }
        if self.path_points_mm.len() > MAX_MEMBER_PATH_POINTS {
            return Err(CommandError::new(
                ErrorCode::LimitExceeded,
                "path_points_mm",
                "path must have 2 to 1024 points",
            )
            .with_rule("DV-LIM-001"));
        }
        if self.path_points_mm.iter().flatten().any(|v| !v.is_finite()) {
            return Err(CommandError::new(
                ErrorCode::NonFiniteNumber,
                "path_points_mm",
                "value is not finite",
            )
            .with_rule("DV-ATTR-003"));
        }
        if self
            .path_points_mm
            .iter()
            .flatten()
            .any(|v| v.abs() > COORDINATE_CAP_MM)
        {
            return Err(CommandError::new(
                ErrorCode::LimitExceeded,
                "path_points_mm",
                "coordinate exceeds the coordinate cap",
            )
            .with_rule("DV-LIM-001"));
        }
        self.placement.validate()
    }

    /// SHA-256 of a versioned, length-prefixed binary encoding of the validated arguments, with
    /// signed zero normalized; like [`CreateStraightMember::content_fingerprint`] it is not the
    /// F04 canonical form.
    pub fn content_fingerprint(&self) -> Result<ContentDigest, CommandError> {
        self.validate_arguments()?;
        let bad = || {
            CommandError::new(
                ErrorCode::NonFiniteNumber,
                "path_points_mm",
                "value cannot be encoded",
            )
            .with_rule("DV-ATTR-003")
        };
        let mut bytes = Vec::with_capacity(256);
        bytes.extend_from_slice(b"BeamCraft/P12/CreatePolybeam/v1\0");
        bytes.extend_from_slice(self.new_id.as_bytes());
        bytes.push(match self.kind {
            MemberKind::Beam => 0,
            MemberKind::Column => 1,
        });
        let name = self.name.as_bytes();
        bytes.extend_from_slice(&(name.len() as u64).to_le_bytes());
        bytes.extend_from_slice(name);
        bytes.extend_from_slice(&self.class.to_le_bytes());
        bytes.extend_from_slice(self.profile_digest.as_bytes());
        match &self.material_digest {
            Some(digest) => {
                bytes.push(1);
                bytes.extend_from_slice(digest.as_bytes());
            }
            None => bytes.push(0),
        }
        bytes.extend_from_slice(&(self.path_points_mm.len() as u64).to_le_bytes());
        self.path_points_mm
            .iter()
            .flatten()
            .copied()
            .chain(self.placement.translation_mm)
            .chain(self.placement.orientation_xyzw)
            .try_for_each(|v| {
                bytes.extend_from_slice(&canonical_f64_bytes(v).map_err(|_| bad())?);
                Ok::<(), CommandError>(())
            })?;
        Sha256::digest(&bytes).map_err(|_| {
            CommandError::new(ErrorCode::LimitExceeded, "content", "content is too large")
                .with_rule("DV-LIM-001")
        })
    }
}

impl CreatePlate {
    /// Admits what does not depend on geometry: label, contour count, finiteness, coordinate and
    /// dimension caps, then the placement. The count is checked before any traversal.
    ///
    /// A count below 3 is `INVALID_ARGUMENT`, above 1024 `LIMIT_EXCEEDED`; a non-finite number is
    /// `NON_FINITE_NUMBER`; a coordinate above 1,000,000,000 mm or a thickness above
    /// 1,000,000 mm is `LIMIT_EXCEEDED`. Floor, winding, planarity and supported shape are the
    /// engine's.
    pub fn validate_arguments(&self) -> Result<(), CommandError> {
        if !label_is_valid(&self.name) {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "name",
                "label must be 1 to 256 bytes without control characters",
            )
            .with_rule("DV-BASE-003"));
        }
        let count = self.contour_points_mm.len();
        if count > CONTOUR_POINT_CAP {
            return Err(CommandError::new(
                ErrorCode::LimitExceeded,
                "contour_points_mm",
                "contour has more than 1024 points",
            )
            .with_rule("DV-LIM-001"));
        }
        if count < MIN_CONTOUR_POINTS {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "contour_points_mm",
                "contour needs at least 3 points",
            ));
        }
        if !self.thickness_mm.is_finite()
            || self
                .contour_points_mm
                .iter()
                .flatten()
                .any(|v| !v.is_finite())
        {
            return Err(CommandError::new(
                ErrorCode::NonFiniteNumber,
                "contour_points_mm",
                "value is not finite",
            )
            .with_rule("DV-ATTR-003"));
        }
        if self
            .contour_points_mm
            .iter()
            .flatten()
            .any(|v| v.abs() > COORDINATE_CAP_MM)
        {
            return Err(CommandError::new(
                ErrorCode::LimitExceeded,
                "contour_points_mm",
                "coordinate exceeds the coordinate cap",
            )
            .with_rule("DV-LIM-001"));
        }
        if self.thickness_mm > DIMENSION_CAP_MM {
            return Err(CommandError::new(
                ErrorCode::LimitExceeded,
                "thickness_mm",
                "thickness exceeds the dimension cap",
            )
            .with_rule("DV-LIM-001"));
        }
        self.placement.validate()?;
        self.validate_holes()?;
        self.validate_corners()?;
        Ok(())
    }

    /// Admits the corner treatments (A12.2): at most one per contour vertex, each naming a real
    /// vertex of this contour. The values are bounded by [`PlateCorner::validate`]; whether the
    /// treated corner really turns is the engine's decision.
    fn validate_corners(&self) -> Result<(), CommandError> {
        let count = self.contour_points_mm.len();
        if self.corners.len() > count {
            return Err(CommandError::new(
                ErrorCode::LimitExceeded,
                "corner",
                "more corner treatments than contour vertices",
            )
            .with_rule("DV-LIM-001"));
        }
        let mut seen = Vec::new();
        for corner in &self.corners {
            if corner.vertex >= count {
                return Err(CommandError::new(
                    ErrorCode::InvalidArgument,
                    "corner",
                    "corner names no vertex of the contour",
                ));
            }
            if seen.contains(&corner.vertex) {
                return Err(CommandError::new(
                    ErrorCode::InvalidArgument,
                    "corner",
                    "a contour vertex carries more than one corner treatment",
                ));
            }
            seen.push(corner.vertex);
            corner.validate()?;
        }
        Ok(())
    }

    fn validate_holes(&self) -> Result<(), CommandError> {
        if self.holes_mm.len() > MAX_HOLES {
            return Err(CommandError::new(
                ErrorCode::LimitExceeded,
                "holes_mm",
                "more than 64 holes",
            )
            .with_rule("DV-LIM-001"));
        }
        if self.holes_mm.iter().any(|h| h.len() > HOLE_POINT_CAP) {
            return Err(CommandError::new(
                ErrorCode::LimitExceeded,
                "holes_mm",
                "a hole has more than 1024 points",
            )
            .with_rule("DV-LIM-001"));
        }
        if self.holes_mm.iter().any(|h| h.len() < MIN_CONTOUR_POINTS) {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "holes_mm",
                "a hole needs at least 3 points",
            ));
        }
        let coordinates = || self.holes_mm.iter().flatten().flatten();
        if coordinates().any(|v| !v.is_finite()) {
            return Err(CommandError::new(
                ErrorCode::NonFiniteNumber,
                "holes_mm",
                "value is not finite",
            )
            .with_rule("DV-ATTR-003"));
        }
        if coordinates().any(|v| v.abs() > COORDINATE_CAP_MM) {
            return Err(CommandError::new(
                ErrorCode::LimitExceeded,
                "holes_mm",
                "coordinate exceeds the coordinate cap",
            )
            .with_rule("DV-LIM-001"));
        }
        Ok(())
    }

    /// SHA-256 of a versioned, length-prefixed binary encoding of the validated arguments, with
    /// signed zero normalized. Two commands with the same fingerprint have identical content;
    /// it is *not* the F04 canonical form and must not be sent over a wire.
    ///
    /// Fails (`LIMIT_EXCEEDED`, `NON_FINITE_NUMBER`) on arguments that do not validate, so a
    /// fingerprint exists only for admissible content.
    pub fn content_fingerprint(&self) -> Result<ContentDigest, CommandError> {
        self.validate_arguments()?;
        let bad = || {
            CommandError::new(
                ErrorCode::NonFiniteNumber,
                "contour_points_mm",
                "value cannot be encoded",
            )
            .with_rule("DV-ATTR-003")
        };
        let mut bytes = Vec::with_capacity(64 + self.contour_points_mm.len() * 24);
        bytes.extend_from_slice(b"BeamCraft/P04/CreatePlate/v8\0");
        bytes.extend_from_slice(self.new_id.as_bytes());
        let name = self.name.as_bytes();
        bytes.extend_from_slice(&(name.len() as u64).to_le_bytes());
        bytes.extend_from_slice(name);
        bytes.extend_from_slice(&self.class.to_le_bytes());
        bytes.push(match self.thickness_side {
            None => 0,
            Some(PlateSide::Top) => 1,
            Some(PlateSide::Middle) => 2,
            Some(PlateSide::Bottom) => 3,
        });
        bytes.extend_from_slice(&(self.corners.len() as u64).to_le_bytes());
        for corner in &self.corners {
            bytes.extend_from_slice(&(corner.vertex as u64).to_le_bytes());
            let (code, dimensions, offsets) = corner.treatment.command_key();
            bytes.push(code);
            for v in dimensions.into_iter().chain(offsets.into_iter().flatten()) {
                bytes.extend_from_slice(&canonical_f64_bytes(v).map_err(|_| bad())?);
            }
        }
        bytes.extend_from_slice(&(self.contour_points_mm.len() as u64).to_le_bytes());
        let mut scalars = self
            .contour_points_mm
            .iter()
            .flatten()
            .copied()
            .chain([self.thickness_mm])
            .chain(self.placement.translation_mm)
            .chain(self.placement.orientation_xyzw);
        scalars.try_for_each(|v| {
            bytes.extend_from_slice(&canonical_f64_bytes(v).map_err(|_| bad())?);
            Ok::<(), CommandError>(())
        })?;
        match &self.material_digest {
            Some(digest) => {
                bytes.push(1);
                bytes.extend_from_slice(digest.as_bytes());
            }
            None => bytes.push(0),
        }
        bytes.extend_from_slice(&(self.holes_mm.len() as u64).to_le_bytes());
        for hole in &self.holes_mm {
            bytes.extend_from_slice(&(hole.len() as u64).to_le_bytes());
            for v in hole.iter().flatten() {
                bytes.extend_from_slice(&canonical_f64_bytes(*v).map_err(|_| bad())?);
            }
        }
        Sha256::digest(&bytes).map_err(|_| {
            CommandError::new(ErrorCode::LimitExceeded, "content", "content is too large")
                .with_rule("DV-LIM-001")
        })
    }
}

/// The A11 `CreateLoftedPlate`: a plate whose body is the ruled loft between two face
/// contours that need not be coplanar. The sheet thickness is the distance between the
/// contours themselves (the G13 ruled primitive takes no separate thickness input), so the
/// command has no thickness, holes, cuts or corner treatments; those operate on extruded
/// plates and are refused on a lofted one. The two contours must have the same vertex count:
/// the rulings join `start[i]` to `end[i]` by index, and a renumbered end contour twists the
/// walls through the body, which the kernel's certification refuses instead of repairing.
#[derive(Debug, Clone, PartialEq)]
pub struct CreateLoftedPlate {
    /// The new element's full identity; creation also checks that it is unused.
    pub new_id: ElementId,
    /// Label, 1 to 256 UTF-8 bytes without control characters. Not an identity.
    pub name: String,
    /// Authored integer part class (P15); zero is the default.
    pub class: i32,
    /// Element-local start face contour, 3 to 1024 points, closure implicit.
    pub start_points_mm: Vec<[f64; 3]>,
    /// Element-local end face contour, the same vertex count as the start contour.
    pub end_points_mm: Vec<[f64; 3]>,
    /// Rigid placement.
    pub placement: Placement,
    /// Optional pinned material definition.
    pub material_digest: Option<ContentDigest>,
}

impl CreateLoftedPlate {
    /// Admits what does not depend on geometry: label, contour counts, finiteness and the
    /// coordinate cap, then the placement. Floor, planarity, winding and the certified loft
    /// are the engine's.
    pub fn validate_arguments(&self) -> Result<(), CommandError> {
        if !label_is_valid(&self.name) {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "name",
                "label must be 1 to 256 bytes without control characters",
            )
            .with_rule("DV-BASE-003"));
        }
        for (field, points) in [
            ("start_points_mm", &self.start_points_mm),
            ("end_points_mm", &self.end_points_mm),
        ] {
            if points.len() > CONTOUR_POINT_CAP {
                return Err(CommandError::new(
                    ErrorCode::LimitExceeded,
                    field,
                    "contour has more than 1024 points",
                )
                .with_rule("DV-LIM-001"));
            }
            if points.len() < MIN_CONTOUR_POINTS {
                return Err(CommandError::new(
                    ErrorCode::InvalidArgument,
                    field,
                    "contour needs at least 3 points",
                ));
            }
            if points.iter().flatten().any(|v| !v.is_finite()) {
                return Err(CommandError::new(
                    ErrorCode::NonFiniteNumber,
                    field,
                    "value is not finite",
                )
                .with_rule("DV-ATTR-003"));
            }
            if points.iter().flatten().any(|v| v.abs() > COORDINATE_CAP_MM) {
                return Err(CommandError::new(
                    ErrorCode::LimitExceeded,
                    field,
                    "coordinate exceeds the coordinate cap",
                )
                .with_rule("DV-LIM-001"));
            }
        }
        if self.start_points_mm.len() != self.end_points_mm.len() {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "end_points_mm",
                "the two contours must have the same vertex count",
            ));
        }
        self.placement.validate()
    }

    /// SHA-256 of a versioned, length-prefixed binary encoding of the validated arguments,
    /// with signed zero normalized, in the manner of [`CreatePlate::content_fingerprint`].
    pub fn content_fingerprint(&self) -> Result<ContentDigest, CommandError> {
        self.validate_arguments()?;
        let bad = || {
            CommandError::new(
                ErrorCode::NonFiniteNumber,
                "start_points_mm",
                "value cannot be encoded",
            )
            .with_rule("DV-ATTR-003")
        };
        let mut bytes =
            Vec::with_capacity(64 + (self.start_points_mm.len() + self.end_points_mm.len()) * 24);
        bytes.extend_from_slice(b"BeamCraft/A11/CreateLoftedPlate/v1\0");
        bytes.extend_from_slice(self.new_id.as_bytes());
        let name = self.name.as_bytes();
        bytes.extend_from_slice(&(name.len() as u64).to_le_bytes());
        bytes.extend_from_slice(name);
        bytes.extend_from_slice(&self.class.to_le_bytes());
        for points in [&self.start_points_mm, &self.end_points_mm] {
            bytes.extend_from_slice(&(points.len() as u64).to_le_bytes());
            for v in points.iter().flatten().copied() {
                bytes.extend_from_slice(&canonical_f64_bytes(v).map_err(|_| bad())?);
            }
        }
        for v in self
            .placement
            .translation_mm
            .iter()
            .copied()
            .chain(self.placement.orientation_xyzw)
        {
            bytes.extend_from_slice(&canonical_f64_bytes(v).map_err(|_| bad())?);
        }
        match &self.material_digest {
            Some(digest) => {
                bytes.push(1);
                bytes.extend_from_slice(digest.as_bytes());
            }
            None => bytes.push(0),
        }
        Sha256::digest(&bytes).map_err(|_| {
            CommandError::new(ErrorCode::LimitExceeded, "content", "content is too large")
                .with_rule("DV-LIM-001")
        })
    }
}

/// Most through holes of one plate.
pub const MAX_HOLES: usize = 64;
/// Most points of one hole polygon.
pub const HOLE_POINT_CAP: usize = 1024;

/// The hole of F04 section 7 `AddHole`: a clockwise polygon as submitted, or a generator whose
/// parameters name the polygon the command authors. The stored polygon is always authoritative
/// (F04 section 4); a generator is resolved at the input edge by [`HoleSpec::polygon`].
#[derive(Debug, Clone, PartialEq)]
pub enum HoleSpec {
    /// The clockwise polygon itself, 3 to 1024 points in plate-local XY, closure implicit.
    /// Winding, self-intersection, placement inside the outline and clearance from the other
    /// holes are the kernel's decision, with exact predicates.
    Polygon(Vec<[f64; 2]>),
    /// A round hole: the regular inscribed `N`-gon of F06 section 2 (A-2), with `N` decided
    /// from the radius against the fixed threshold table of [`HoleSpec::polygon`].
    Round {
        /// Centre in plate-local XY, each coordinate within the coordinate cap.
        centre_mm: [f64; 2],
        /// Diameter in millimetres, finite and greater than zero.
        diameter_mm: f64,
    },
    /// An axis-aligned rectangular hole from one corner, four clockwise points.
    Rectangle {
        /// The first corner in plate-local XY, each coordinate within the coordinate cap.
        corner_mm: [f64; 2],
        /// Extent along +X, finite and greater than zero.
        width_mm: f64,
        /// Extent along +Y, finite and greater than zero.
        height_mm: f64,
    },
    /// A round hole in a member (A04.2, the F06 member-hole amendment): a straight prism
    /// cutter perpendicular to the member axis, stored in the member frame and replayed with
    /// the member's records. A polygon generator is not admitted for a member in this slice.
    Member(MemberHole),
}

/// How far the member-hole cutter reaches along its axis (F06 member-hole amendment section 1):
/// past the whole body, or an explicit range that must end in free space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HoleExtent {
    /// The cutter reaches past the body on both sides.
    Through,
    /// A range measured along `axis_direction` from `axis_point_mm`; `from_mm < to_mm`. A range
    /// that ends inside material would be a blind hole, which is `UNSUPPORTED_GEOMETRY`.
    Range {
        /// Range start in millimetres along the axis direction.
        from_mm: f64,
        /// Range end in millimetres along the axis direction, greater than `from_mm`.
        to_mm: f64,
    },
}

impl HoleExtent {
    /// Admits finiteness, the coordinate cap and `from < to`.
    pub fn validate(&self) -> Result<(), CommandError> {
        match self {
            Self::Through => Ok(()),
            Self::Range { from_mm, to_mm } => {
                hole_values_finite([*from_mm, *to_mm].into_iter())?;
                hole_values_in_cap([*from_mm, *to_mm].into_iter())?;
                if from_mm < to_mm {
                    Ok(())
                } else {
                    Err(CommandError::new(
                        ErrorCode::InvalidArgument,
                        "hole",
                        "a hole range needs from below to",
                    ))
                }
            }
        }
    }

    /// The wire token.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Through => "through",
            Self::Range { .. } => "range",
        }
    }

    /// Parses the wire token with its range values; anything else is `None`.
    pub fn parse(token: &str, from_mm: f64, to_mm: f64) -> Option<Self> {
        match token {
            "through" => Some(Self::Through),
            "range" => Some(Self::Range { from_mm, to_mm }),
            _ => None,
        }
    }
}

/// The arguments of one member hole (F06 member-hole amendment section 1). The record is stored
/// in the member frame, so it follows the member when it is moved or rotated: the origin is the
/// first axis point, `u` along `X_r`, `v` along `Y_r`, `w` along the member axis `Z_m`,
/// including the roll.
#[derive(Debug, Clone, PartialEq)]
pub struct MemberHole {
    /// A point `(u, v, w)` on the hole axis in the member frame, finite, within the coordinate
    /// cap.
    pub axis_point_mm: [f64; 3],
    /// The direction of the hole axis in the member frame: any section-plane direction
    /// `(u, v, 0)` with a nonzero transverse part (G14.2). The magnitude names nothing — the
    /// replay normalizes the axis line — and a component along the member axis stays
    /// `UNSUPPORTED_GEOMETRY` (the kernel cutter is perpendicular to the member axis).
    pub axis_direction: [f64; 3],
    /// How far the cutter reaches.
    pub extent: HoleExtent,
    /// The round generator's diameter in millimetres, finite and greater than zero. The stored
    /// polygon is authoritative (F06 section 1): the regular inscribed `N`-gon of
    /// [`HoleSpec::polygon`], with vertex 0 on `+Z_m` from the axis point.
    pub diameter_mm: f64,
}

impl MemberHole {
    /// Admits finiteness, the caps, a positive diameter, a section direction and the extent.
    pub fn validate(&self) -> Result<(), CommandError> {
        hole_values_finite(self.axis_point_mm.iter().copied())?;
        hole_values_in_cap(self.axis_point_mm.iter().copied())?;
        hole_values_finite([self.diameter_mm].into_iter())?;
        if self.diameter_mm <= 0.0 {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "hole",
                "a hole diameter must be positive",
            ));
        }
        hole_values_finite(self.axis_direction.iter().copied())?;
        hole_values_in_cap(self.axis_direction.iter().copied())?;
        let [u, v, w] = self.axis_direction;
        if w != 0.0 {
            return Err(CommandError::new(
                ErrorCode::UnsupportedGeometry,
                "hole.axis_direction",
                "the hole axis must stay in the member's section plane (no axial component)",
            ));
        }
        if u == 0.0 && v == 0.0 {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "hole.axis_direction",
                "the hole axis direction needs a nonzero transverse part",
            ));
        }
        self.extent.validate()
    }
}

/// The largest radius each permitted segment count serves (F06 section 2, A-2): the row at
/// index `k` is the largest radius whose chord deviation `r * (1 - cos(pi / N))` stays within
/// 0.05 mm for `N = 16 + 4k`, so the decision compares the radius with these fixed numbers and
/// no platform `cos` result decides it. The values are `0.05 / (1 - cos(pi / N))`.
const ROUND_HOLE_RADIUS_LIMITS: [f64; 61] = [
    2.602_171_722_995_434,     // N=16
    4.061_190_969_939_727_5,   // N=20
    5.844_440_655_460_139,     // N=24
    7.951_919_378_839_592,     // N=28
    1.038_362_655_579_763_1e1, // N=32
    1.313_956_190_743_764_2e1, // N=36
    1.621_972_528_694_607e1,   // N=40
    1.962_411_661_105_958e1,   // N=44
    2.335_273_582_969_88e1,    // N=48
    2.740_558_291_127_616_6e1, // N=52
    3.178_265_783_506_647_3e1, // N=56
    3.648_396_058_701_346e1,   // N=60
    4.150_949_115_731_939_5e1, // N=64
    4.685_924_953_897_042e1,   // N=68
    5.253_323_572_685_768e1,   // N=72
    5.853_144_971_716_463_4e1, // N=76
    6.485_389_150_701_836e1,   // N=80
    7.150_056_109_420_748e1,   // N=84
    7.847_145_847_701_5e1,     // N=88
    8.576_658_365_409_166e1,   // N=92
    9.338_593_662_435_471e1,   // N=96
    1.013_295_173_869_295_7e2, // N=100
    1.095_973_259_411_158_3e2, // N=104
    1.181_893_622_863_406_5e2, // N=108
    1.271_056_264_221_183_9e2, // N=112
    1.363_461_183_480_881e2,   // N=116
    1.459_108_380_638_777_5e2, // N=120
    1.557_997_855_692_493_7e2, // N=124
    1.660_129_608_639_590_2e2, // N=128
    1.765_503_639_477_979e2,   // N=132
    1.874_119_948_205_258e2,   // N=136
    1.985_978_534_820_98e2,    // N=140
    2.101_079_399_324_427_5e2, // N=144
    2.219_422_541_712_727_7e2, // N=148
    2.341_007_961_985_759_2e2, // N=152
    2.465_835_660_143_244_5e2, // N=156
    2.593_905_636_183_075_7e2, // N=160
    2.725_217_890_107_020_4e2, // N=164
    2.859_772_421_911_766_3e2, // N=168
    2.997_569_231_598_656e2,   // N=172
    3.138_608_319_165_718e2,   // N=176
    3.282_889_684_614_987_7e2, // N=180
    3.430_413_327_942_437e2,   // N=184
    3.581_179_249_152_984e2,   // N=188
    3.735_187_448_240_587e2,   // N=192
    3.892_437_925_207_74e2,    // N=196
    4.052_930_680_054_579_4e2, // N=200
    4.216_665_712_780_745e2,   // N=204
    4.383_643_023_387_047e2,   // N=208
    4.553_862_611_870_239e2,   // N=212
    4.727_324_478_229_255_6e2, // N=216
    4.904_028_622_470_072_5e2, // N=220
    5.083_975_044_590_468_4e2, // N=224
    5.267_163_744_590_734e2,   // N=228
    5.453_594_722_465_092e2,   // N=232
    5.643_267_978_213_062e2,   // N=236
    5.836_183_511_843_763e2,   // N=240
    6.032_341_323_355_112e2,   // N=244
    6.231_741_412_739_907e2,   // N=248
    6.434_383_780_007_807e2,   // N=252
    6.640_268_425_141_733e2,   // N=256
];

/// The first non-finite hole coordinate refuses the command (`NON_FINITE_NUMBER`).
fn hole_values_finite(mut values: impl Iterator<Item = f64>) -> Result<(), CommandError> {
    values.all(|v| v.is_finite()).then_some(()).ok_or_else(|| {
        CommandError::new(ErrorCode::NonFiniteNumber, "hole", "value is not finite")
            .with_rule("DV-ATTR-003")
    })
}

/// The first hole coordinate above the coordinate cap refuses the command (`LIMIT_EXCEEDED`).
fn hole_values_in_cap(mut values: impl Iterator<Item = f64>) -> Result<(), CommandError> {
    values
        .all(|v| v.abs() <= COORDINATE_CAP_MM)
        .then_some(())
        .ok_or_else(|| {
            CommandError::new(
                ErrorCode::LimitExceeded,
                "hole",
                "coordinate exceeds the coordinate cap",
            )
            .with_rule("DV-LIM-001")
        })
}

impl HoleSpec {
    /// Admits what does not depend on geometry: finiteness, positivity of generator sizes and
    /// the polygon caps. A non-finite number is `NON_FINITE_NUMBER`; a cap or a non-positive
    /// size is `LIMIT_EXCEEDED` or `INVALID_ARGUMENT` as for `CreatePlate.holes_mm`.
    pub fn validate(&self) -> Result<(), CommandError> {
        match self {
            Self::Polygon(points) => {
                if points.len() > HOLE_POINT_CAP {
                    return Err(CommandError::new(
                        ErrorCode::LimitExceeded,
                        "hole",
                        "a hole has more than 1024 points",
                    )
                    .with_rule("DV-LIM-001"));
                }
                if points.len() < MIN_CONTOUR_POINTS {
                    return Err(CommandError::new(
                        ErrorCode::InvalidArgument,
                        "hole",
                        "a hole needs at least 3 points",
                    ));
                }
                hole_values_finite(points.iter().flatten().copied())?;
                hole_values_in_cap(points.iter().flatten().copied())
            }
            Self::Round {
                centre_mm,
                diameter_mm,
            } => {
                hole_values_finite(centre_mm.iter().copied().chain([*diameter_mm]))?;
                hole_values_in_cap(centre_mm.iter().copied())?;
                if *diameter_mm <= 0.0 {
                    return Err(CommandError::new(
                        ErrorCode::InvalidArgument,
                        "hole",
                        "a hole diameter must be positive",
                    ));
                }
                Ok(())
            }
            Self::Rectangle {
                corner_mm,
                width_mm,
                height_mm,
            } => {
                hole_values_finite(corner_mm.iter().copied().chain([*width_mm, *height_mm]))?;
                hole_values_in_cap(corner_mm.iter().copied())?;
                if *width_mm <= 0.0 || *height_mm <= 0.0 {
                    return Err(CommandError::new(
                        ErrorCode::InvalidArgument,
                        "hole",
                        "a hole width and height must be positive",
                    ));
                }
                Ok(())
            }
            Self::Member(member) => member.validate(),
        }
    }

    /// The clockwise polygon this spec authors, at the input edge (the vertices use the
    /// platform `sin` and `cos` and are the doubles they round to). A round hole of radius
    /// `r` is the regular inscribed `N`-gon of F06 section 2: the smallest multiple of four,
    /// at least 16 and at most 256, whose chord deviation stays within 0.05 mm. A radius
    /// above the last threshold needs `N > 256` and is `UNSUPPORTED_GEOMETRY` (field
    /// `hole.radius`), because no `Approximated` status exists in 0.1.x.
    pub fn polygon(&self) -> Result<Vec<[f64; 2]>, CommandError> {
        self.validate()?;
        match self {
            Self::Polygon(points) => Ok(points.clone()),
            Self::Round {
                centre_mm,
                diameter_mm,
            } => {
                let radius = diameter_mm / 2.0;
                let index = ROUND_HOLE_RADIUS_LIMITS
                    .iter()
                    .position(|limit| radius <= *limit)
                    .ok_or_else(|| {
                        CommandError::new(
                            ErrorCode::UnsupportedGeometry,
                            "hole.radius",
                            "the radius needs more than 256 segments",
                        )
                    })?;
                let segments = 16 + 4 * index;
                Ok((0..segments)
                    .map(|k| {
                        let theta = -core::f64::consts::TAU * (k as f64) / (segments as f64);
                        [
                            centre_mm[0] + radius * theta.cos(),
                            centre_mm[1] + radius * theta.sin(),
                        ]
                    })
                    .collect())
            }
            Self::Rectangle {
                corner_mm: [x, y],
                width_mm,
                height_mm,
            } => Ok(vec![
                [*x, *y],
                [*x, y + height_mm],
                [x + width_mm, y + height_mm],
                [x + width_mm, *y],
            ]),
            // The authoritative member-hole polygon, relative to the axis point in the plane
            // perpendicular to the axis: the plate round generator at the origin, whose vertex 0
            // is the hole frame's +x, i.e. `+Z_m` from the axis point (F06 section 1).
            Self::Member(member) => Self::Round {
                centre_mm: [0.0, 0.0],
                diameter_mm: member.diameter_mm,
            }
            .polygon(),
        }
    }
}

/// The authoritative clockwise polygon of a slotted hole (bolt amendment section 5): two half
/// circles of `width_mm` whose centres lie `length_mm - width_mm` apart on the line through
/// `centre_mm` along the unit `direction`, joined by straight sides. Each half circle carries
/// half the segments of the round hole of the same width ([`HoleSpec::polygon`]), so a slot is
/// as fine as its round hole. A non-finite value, a width outside the round table, a direction
/// that is not a unit vector or a length not longer than the width is refused.
pub fn slotted_hole_polygon(
    centre_mm: [f64; 2],
    direction: [f64; 2],
    width_mm: f64,
    length_mm: f64,
) -> Result<Vec<[f64; 2]>, CommandError> {
    let values = [
        centre_mm[0],
        centre_mm[1],
        direction[0],
        direction[1],
        width_mm,
        length_mm,
    ];
    if values.iter().any(|v| !v.is_finite()) {
        return Err(
            CommandError::new(ErrorCode::NonFiniteNumber, "hole", "value is not finite")
                .with_rule("DV-ATTR-003"),
        );
    }
    let norm = direction[0].hypot(direction[1]);
    if (norm - 1.0).abs() > 1e-9 || width_mm <= 0.0 || length_mm <= width_mm {
        return Err(CommandError::new(
            ErrorCode::InvalidArgument,
            "hole",
            "a slot has a unit direction and a length longer than its width",
        ));
    }
    let radius = width_mm / 2.0;
    let index = ROUND_HOLE_RADIUS_LIMITS
        .iter()
        .position(|limit| radius <= *limit)
        .ok_or_else(|| {
            CommandError::new(
                ErrorCode::UnsupportedGeometry,
                "hole.radius",
                "the radius needs more than 256 segments",
            )
        })?;
    let half = (16 + 4 * index) / 2;
    let reach = (length_mm - width_mm) / 2.0;
    let (u, w) = (direction, [-direction[1], direction[0]]);
    let mut polygon = Vec::with_capacity(2 * (half + 1));
    // Clockwise: the far end's half circle from +w down through +u to -w, then the near end's
    // from -w down through -u to +w; the straight sides close between them.
    for (sign, start) in [
        (1.0, core::f64::consts::FRAC_PI_2),
        (-1.0, -core::f64::consts::FRAC_PI_2),
    ] {
        let end = [
            centre_mm[0] + sign * reach * u[0],
            centre_mm[1] + sign * reach * u[1],
        ];
        for k in 0..=half {
            let theta = start - core::f64::consts::PI * (k as f64) / (half as f64);
            let (sin, cos) = theta.sin_cos();
            polygon.push([
                end[0] + radius * (cos * u[0] + sin * w[0]),
                end[1] + radius * (cos * u[1] + sin * w[1]),
            ]);
        }
    }
    Ok(polygon)
}

/// What one through-cut record of a plate authors (A13): a fastener hole (A04), a polygon
/// cut or a part cut. All three replay through the same certified kernel subtraction and
/// share the per-element ordinal counter and the `cut:f.h<ordinal>` wall ids; the kind
/// keeps the operations distinct for numbering, reports and the replay's prism axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoleKind {
    /// A through hole authored by `AddHole` (A04).
    Hole,
    /// A polygon cut authored by `CutByPolygon` (A13).
    PolygonCut,
    /// A part cut derived from a tool plate's prism by `CutByPart` (A13, epic #556 slice
    /// 2); its prism may lean against the plate (an oblique part cut).
    PartCut,
}

impl HoleKind {
    /// The wire token.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Hole => "hole",
            Self::PolygonCut => "polygon_cut",
            Self::PartCut => "part_cut",
        }
    }

    /// Parses the wire token; anything else is `None`.
    pub fn parse(token: &str) -> Option<Self> {
        match token {
            "hole" => Some(Self::Hole),
            "polygon_cut" => Some(Self::PolygonCut),
            "part_cut" => Some(Self::PartCut),
            _ => None,
        }
    }
}

/// One through-hole operation record of a plate (F04 section 4, A04): an owned record with an
/// engine-assigned ordinal and the authoritative clockwise polygon. The records of one element
/// are always replayed from the base shape in ordinal order, so no stored intermediate mesh can
/// go stale. Ordinals are never reused or renumbered; `UpdateHole` and `RemoveHole`, later
/// slices of A04, address a record by its `operation_id`. Polygon cuts (A13) share the record
/// form and the ordinal counter, told apart by `kind`.
#[derive(Debug, Clone, PartialEq)]
pub struct HoleRecord {
    /// Full UUIDv7 of the record, unused in the project (`DUPLICATE_ID`).
    pub operation_id: OpId,
    /// The per-element ordinal in creation order, starting at zero. It names the record's
    /// FeatureIds (`cut:f.h<ordinal>...`).
    pub ordinal: usize,
    /// The authoritative clockwise polygon in plate-local XY, as generated at the input edge.
    pub polygon_mm: Vec<[f64; 2]>,
    /// Whether the record is a hole (A04), a polygon cut or a part cut (A13).
    pub kind: HoleKind,
    /// The prism axis in plate-local coordinates: `(0, 0, 1)` for the vertical kinds (a
    /// hole or a polygon cut) and the derived tool normal for a part cut, unit with a
    /// positive Z part, so an oblique part cut stores its leaning prism.
    pub axis_direction_mm: [f64; 3],
    /// The bolt group that generated the record (A14.4); `None` for a hand-placed hole. A
    /// generated record is owned by its group: it is created, regenerated and removed with the
    /// group as one unit, and `UpdateHole`/`RemoveHole` refuse it with `DEPENDENCY_CONFLICT`.
    pub owner: Option<ElementId>,
}

/// What one member-hole record authors (A04.2 and the A13 member cuts of epic #556): a
/// fastener hole, a member polygon cut or a member part cut. All three replay through the
/// same certified member prism subtraction and share the per-member ordinal counter and
/// the `cut:f.h<ordinal>` wall ids; the kind keeps the operations distinct for numbering,
/// reports and the replay's direction rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemberHoleKind {
    /// A through hole authored by `AddHole` (A04.2).
    Hole,
    /// A member polygon cut authored by `CutByPolygon` (A13); a through cut only.
    PolygonCut,
    /// A member part cut derived from a tool plate's prism by `CutByPart` (A13, epic #556
    /// slice 2); a through cut whose axis may lean along the member.
    PartCut,
}

impl MemberHoleKind {
    /// The wire token.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Hole => "hole",
            Self::PolygonCut => "polygon_cut",
            Self::PartCut => "part_cut",
        }
    }

    /// Parses the wire token; anything else is `None`.
    pub fn parse(token: &str) -> Option<Self> {
        match token {
            "hole" => Some(Self::Hole),
            "polygon_cut" => Some(Self::PolygonCut),
            "part_cut" => Some(Self::PartCut),
            _ => None,
        }
    }
}

/// One member-hole operation record of a member (A04.2, the F06 member-hole amendment): an
/// owned record with an engine-assigned ordinal, stored entirely in the member frame, so it
/// follows the member when it is moved or rotated. The records of one member are replayed from
/// the base shape in ordinal order. Ordinals are never reused or renumbered; `UpdateHole` and
/// `RemoveHole` address a record by its `operation_id`. Member records live on the member, so
/// they never conflate with the plate records (A04) or polygon cuts (A13) under
/// `update-hole`/`remove-hole`.
#[derive(Debug, Clone, PartialEq)]
pub struct MemberHoleRecord {
    /// Full UUIDv7 of the record, unused in the project (`DUPLICATE_ID`).
    pub operation_id: OpId,
    /// The per-member ordinal in creation order, starting at zero. It names the record's
    /// FeatureIds (`cut:f.h<ordinal>...`).
    pub ordinal: usize,
    /// Whether the record is a hole (A04.2), a polygon cut or a part cut (A13).
    pub kind: MemberHoleKind,
    /// A point `(u, v, w)` on the hole axis in the member frame.
    pub axis_point_mm: [f64; 3],
    /// The direction of the hole axis in the member frame. A hole or a polygon cut keeps
    /// the section-plane form `(u, v, 0)` with a nonzero transverse part; a part cut may
    /// lean along the member (`w != 0`), a purely axial one staying refused. The replay
    /// normalizes the axis line.
    pub axis_direction: [f64; 3],
    /// How far the cutter reaches.
    pub extent: HoleExtent,
    /// The authoritative clockwise polygon relative to the axis point in the plane
    /// perpendicular to the axis, hole-frame XY (x along the member axis's projection
    /// onto the plane, y along `axis_direction x x`), vertex 0 on the projected member
    /// axis — the section-plane frame of A04.2 for the perpendicular kinds.
    pub polygon_mm: Vec<[f64; 2]>,
    /// The bolt group that generated the record (the F06 member-hole amendment section 3, the
    /// member side of the bolt amendment section 5); `None` for a hand-placed hole. A generated
    /// record is owned by its group: it is created, regenerated and removed with the group as
    /// one unit, and `UpdateHole`/`RemoveHole` refuse it with `DEPENDENCY_CONFLICT`.
    pub owner: Option<ElementId>,
}

/// Replace one existing hole's authoritative polygon, preserving its identity and ordinal.
#[derive(Debug, Clone, PartialEq)]
pub struct UpdateHole {
    /// Target, existing record UUID and replacement hole specification.
    pub hole: AddHole,
}
impl UpdateHole {
    /// Admit the shape arguments independently of model state.
    pub fn validate_arguments(&self) -> Result<(), CommandError> {
        self.hole.validate_arguments()
    }
    /// Stable typed request identity, separate from creation.
    pub fn content_fingerprint(&self) -> Result<ContentDigest, CommandError> {
        let mut b = b"BeamCraft/A04/UpdateHole/v1\0".to_vec();
        b.extend_from_slice(self.hole.content_fingerprint()?.as_bytes());
        Sha256::digest(&b).map_err(|_| {
            CommandError::new(
                ErrorCode::LimitExceeded,
                "content",
                "hole request exceeds its bound",
            )
        })
    }
}

/// Remove an existing hole by record identity, never by an unstable polygon index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemoveHole {
    /// Target owned plate.
    pub target_id: ElementId,
    /// Existing hole record.
    pub operation_id: OpId,
}
impl RemoveHole {
    /// Canonical typed removal digest.
    pub fn content_fingerprint(&self) -> Result<ContentDigest, CommandError> {
        let mut b = b"BeamCraft/A04/RemoveHole/v1\0".to_vec();
        b.extend_from_slice(self.target_id.as_bytes());
        b.extend_from_slice(self.operation_id.as_bytes());
        Sha256::digest(&b).map_err(|_| {
            CommandError::new(
                ErrorCode::LimitExceeded,
                "content",
                "hole request exceeds its bound",
            )
        })
    }
}

/// F04 section 7 `AddHole`: one through-hole operation record on a valid plate (A04) or member
/// (A04.2, the F06 member-hole amendment). The record's `operation_id` is also the logical
/// command id: a retry with identical content replays the recorded result, different content
/// under an accepted id is `OP_ID_REUSE`, and an id that already names a record of the project
/// is `DUPLICATE_ID`. The engine assigns the ordinal from the target's per-element counter. A
/// member target carries a [`HoleSpec::Member`] generator; a polygon generator on a member is
/// `UNSUPPORTED_GEOMETRY` in this slice.
#[derive(Debug, Clone, PartialEq)]
pub struct AddHole {
    /// The plate or member that will own the record.
    pub target_id: ElementId,
    /// Full UUIDv7 of the record, unused in the project.
    pub operation_id: OpId,
    /// The hole to author.
    pub hole: HoleSpec,
}

impl AddHole {
    /// Admits the arguments that do not depend on geometry or state.
    pub fn validate_arguments(&self) -> Result<(), CommandError> {
        self.hole.validate()
    }

    /// The clockwise polygon this command authors; the stored polygon is authoritative.
    pub fn polygon(&self) -> Result<Vec<[f64; 2]>, CommandError> {
        self.hole.polygon()
    }

    /// SHA-256 of a versioned, length-prefixed binary encoding of the validated arguments, with
    /// signed zero normalized, as for [`CreatePlate::content_fingerprint`]. It is *not* the F04
    /// canonical form and must not be sent over a wire. Fails on arguments that do not
    /// validate, so a fingerprint exists only for admissible content.
    pub fn content_fingerprint(&self) -> Result<ContentDigest, CommandError> {
        self.validate_arguments()?;
        let bad = || {
            CommandError::new(
                ErrorCode::NonFiniteNumber,
                "hole",
                "value cannot be encoded",
            )
            .with_rule("DV-ATTR-003")
        };
        let polygon = self.polygon()?;
        let mut bytes = Vec::with_capacity(64 + polygon.len() * 16);
        bytes.extend_from_slice(b"BeamCraft/A04/AddHole/v1\0");
        bytes.extend_from_slice(self.target_id.as_bytes());
        bytes.extend_from_slice(self.operation_id.as_bytes());
        match &self.hole {
            HoleSpec::Polygon(_) => bytes.push(0),
            HoleSpec::Round {
                centre_mm,
                diameter_mm,
            } => {
                bytes.push(1);
                for v in centre_mm.iter().copied().chain([*diameter_mm]) {
                    bytes.extend_from_slice(&canonical_f64_bytes(v).map_err(|_| bad())?);
                }
            }
            HoleSpec::Rectangle {
                corner_mm,
                width_mm,
                height_mm,
            } => {
                bytes.push(2);
                for v in corner_mm.iter().copied().chain([*width_mm, *height_mm]) {
                    bytes.extend_from_slice(&canonical_f64_bytes(v).map_err(|_| bad())?);
                }
            }
            HoleSpec::Member(member) => {
                bytes.push(3);
                for v in member
                    .axis_point_mm
                    .iter()
                    .copied()
                    .chain(member.axis_direction.iter().copied())
                    .chain([member.diameter_mm])
                {
                    bytes.extend_from_slice(&canonical_f64_bytes(v).map_err(|_| bad())?);
                }
                bytes.push(match member.extent {
                    HoleExtent::Through => 0,
                    HoleExtent::Range { .. } => 1,
                });
                if let HoleExtent::Range { from_mm, to_mm } = member.extent {
                    for v in [from_mm, to_mm] {
                        bytes.extend_from_slice(&canonical_f64_bytes(v).map_err(|_| bad())?);
                    }
                }
            }
        }
        bytes.extend_from_slice(&(polygon.len() as u64).to_le_bytes());
        for v in polygon.iter().flatten() {
            bytes.extend_from_slice(&canonical_f64_bytes(*v).map_err(|_| bad())?);
        }
        Sha256::digest(&bytes).map_err(|_| {
            CommandError::new(ErrorCode::LimitExceeded, "content", "content is too large")
                .with_rule("DV-LIM-001")
        })
    }
}

/// Most bend records on one bent plate (A10). The records together must describe one
/// constant-cross-section body; the cap keeps the derived cross-section inside the loft
/// vertex budget with room for the bend arcs.
pub const MAX_BENDS: usize = 16;

/// How a plate is bent or rolled (A10). The authored contour of a bent plate is its
/// developed mid-surface outline (the unfold) in the element-local plane `z = 0`; bending
/// about the mid-surface preserves it, so the unfolded outline is the authored contour and
/// the analytic volume stays `outline area x thickness`. All coordinates are element-local
/// millimetres in the contour plane, angles are radians.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BendSpec {
    /// The sheet is folded about the line `a_mm`–`b_mm` by `angle_rad` (positive folds the
    /// far side towards `+Z` by the right-hand rule about `a->b`) on the inner bend radius
    /// `radius_mm`; the outer radius is `radius_mm + thickness`. Several folds of one plate
    /// must be parallel.
    Fold {
        /// First point of the fold line, in the contour plane.
        a_mm: [f64; 3],
        /// Second point of the fold line, in the contour plane; equal to `a_mm` is refused.
        b_mm: [f64; 3],
        /// Inner bend radius in millimetres.
        radius_mm: f64,
        /// Signed bend angle in radians, inside `(-pi, pi)`, never zero.
        angle_rad: f64,
    },
    /// The sheet is rolled about the axis `a_mm`–`b_mm` into a cylinder section of the inner
    /// radius `radius_mm` (the arc follows from the developed length of the blank), or, with
    /// `radius_b_mm`, into a cone section of the two inner mid-surface radii at the axis
    /// ends. A plate carries at most one roll and no fold beside it.
    Roll {
        /// First point of the roll axis, in the contour plane; for a cone it is the centre
        /// of the blank's inner arc.
        a_mm: [f64; 3],
        /// Second point of the roll axis, in the contour plane; equal to `a_mm` is refused.
        b_mm: [f64; 3],
        /// Inner radius at `a_mm` in millimetres.
        radius_mm: f64,
        /// Inner radius at `b_mm` in millimetres; `None` rolls a cylinder. Equal to
        /// `radius_mm` is refused: a true cone cannot have equal radii.
        radius_b_mm: Option<f64>,
    },
}

impl BendSpec {
    /// The wire token of the bend kind.
    pub const fn kind(self) -> &'static str {
        match self {
            Self::Fold { .. } => "fold",
            Self::Roll { .. } => "roll",
        }
    }

    /// Admits what does not depend on the plate: finite values, the coordinate cap for the
    /// line points, positive radii and a bend angle inside `(-pi, pi)` and away from zero.
    pub fn validate(&self) -> Result<(), CommandError> {
        let (points, radii, angle): ([[f64; 3]; 2], &[f64], Option<f64>) = match *self {
            Self::Fold {
                a_mm,
                b_mm,
                radius_mm,
                angle_rad,
            } => ([a_mm, b_mm], &[radius_mm][..], Some(angle_rad)),
            Self::Roll {
                a_mm,
                b_mm,
                radius_mm,
                radius_b_mm,
            } => (
                [a_mm, b_mm],
                match radius_b_mm {
                    Some(rb) => &[radius_mm, rb][..],
                    None => &[radius_mm][..],
                },
                None,
            ),
        };
        if points
            .iter()
            .flatten()
            .copied()
            .chain(radii.iter().copied())
            .any(|v| !v.is_finite())
        {
            return Err(CommandError::new(
                ErrorCode::NonFiniteNumber,
                "bend",
                "bend value is not finite",
            )
            .with_rule("DV-ATTR-003"));
        }
        if points.iter().flatten().any(|v| v.abs() > COORDINATE_CAP_MM) {
            return Err(CommandError::new(
                ErrorCode::LimitExceeded,
                "bend",
                "bend coordinate exceeds the coordinate cap",
            )
            .with_rule("DV-LIM-001"));
        }
        if radii.iter().any(|r| *r <= 0.0) {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "bend",
                "bend radius is not positive",
            ));
        }
        if radii.iter().any(|r| *r > DIMENSION_CAP_MM) {
            return Err(CommandError::new(
                ErrorCode::LimitExceeded,
                "bend",
                "bend radius exceeds the dimension cap",
            )
            .with_rule("DV-LIM-001"));
        }
        if let Some(angle) = angle
            && (angle == 0.0 || angle.abs() >= core::f64::consts::PI)
        {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "bend",
                "fold angle is outside the open range (-pi, pi)",
            ));
        }
        if points[0] == points[1] {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "bend",
                "the bend line needs two distinct points",
            ));
        }
        // A cone whose two radii are equal is a cylinder: the stored encoding keeps one radius
        // for a cylinder and two for a cone, so an equal-radius cone would read back as a
        // cylinder on replay and refuse its own sector blank. A true cone cannot have them.
        if let Self::Roll {
            radius_mm,
            radius_b_mm: Some(radius_b),
            ..
        } = *self
            && radius_b == radius_mm
        {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "bend",
                "a cone roll needs two distinct radii; drop radius_b to roll a cylinder",
            ));
        }
        Ok(())
    }
}

/// One owned bend operation record (A10). As for a cut, the record is authoritative and
/// replayed in creation order; a fold appends to the plate's fold set, a roll requires the
/// plate to carry no other bend.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BendRecord {
    /// Full UUIDv7 of the record, unused in the project (`DUPLICATE_ID`).
    pub operation_id: OpId,
    /// The bend the record authors.
    pub spec: BendSpec,
}

impl BendRecord {
    /// Admits the record's arguments independently of the plate.
    pub fn validate(&self) -> Result<(), CommandError> {
        self.spec.validate()
    }
}

/// F04 section 7 `BendPlate` (A10): appends one bend operation record to a valid plate and
/// updates its derived data in one transaction. The record's `operation_id` is also the
/// logical command id, as for `AddHole`. Whether the records together describe a supported
/// bent body (a rectangular blank for folds, a cylinder or cone section for a roll, no
/// overlap) is the engine's decision at evaluation, and a refusal there refuses the command.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BendPlate {
    /// The plate that will own the record; a member target is `UNSUPPORTED_GEOMETRY`.
    pub target_id: ElementId,
    /// Full UUIDv7 of the record, unused in the project.
    pub operation_id: OpId,
    /// The bend to author.
    pub spec: BendSpec,
}

impl BendPlate {
    /// Admits the arguments that do not depend on geometry or model state.
    pub fn validate_arguments(&self) -> Result<(), CommandError> {
        self.spec.validate()
    }

    /// SHA-256 of a versioned binary encoding of the validated arguments, with signed zero
    /// normalized, as for [`AddHole::content_fingerprint`]. It is *not* the F04 canonical
    /// form and must not be sent over a wire.
    pub fn content_fingerprint(&self) -> Result<ContentDigest, CommandError> {
        self.validate_arguments()?;
        let bad = || {
            CommandError::new(
                ErrorCode::NonFiniteNumber,
                "bend",
                "value cannot be encoded",
            )
            .with_rule("DV-ATTR-003")
        };
        let (a, b, tail): ([f64; 3], [f64; 3], &[f64]) = match self.spec {
            BendSpec::Fold {
                a_mm,
                b_mm,
                radius_mm,
                angle_rad,
            } => (a_mm, b_mm, &[radius_mm, angle_rad]),
            BendSpec::Roll {
                a_mm,
                b_mm,
                radius_mm,
                radius_b_mm,
            } => (
                a_mm,
                b_mm,
                // A cylinder repeats its one radius; the kind byte already separates the two
                // encodings, so the fill value cannot collide with a cone's.
                &[radius_mm, radius_b_mm.unwrap_or(radius_mm)],
            ),
        };
        let mut bytes = Vec::with_capacity(128);
        bytes.extend_from_slice(b"BeamCraft/A10/BendPlate/v1\0");
        bytes.extend_from_slice(self.target_id.as_bytes());
        bytes.extend_from_slice(self.operation_id.as_bytes());
        bytes.push(match self.spec {
            BendSpec::Fold { .. } => 0,
            BendSpec::Roll { .. } => 1,
        });
        for v in a.iter().copied().chain(b).chain(tail.iter().copied()) {
            bytes.extend_from_slice(&canonical_f64_bytes(v).map_err(|_| bad())?);
        }
        Sha256::digest(&bytes).map_err(|_| {
            CommandError::new(ErrorCode::LimitExceeded, "content", "content is too large")
                .with_rule("DV-LIM-001")
        })
    }
}

/// F04 section 7 `CutByPass` (A10, the directional pass): drills a bent plate with a round
/// pass that starts at `point_mm`, runs along the unit `direction` over the penetration
/// `depth_mm` and cuts every flat portion of the fold it runs right through. The command
/// derives one ordinary A04 hole record per cut portion, authored on the developed blank and
/// centred where the pass axis crosses the portion's mid-surface; the record of the first
/// portion keeps `operation_id`, each later one derives its id from it. Whether the pass
/// meets a portion, leaves it again and stays inside it is the engine's decision.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CutByPass {
    /// The bent plate to drill; anything else is `UNSUPPORTED_GEOMETRY`.
    pub target_id: ElementId,
    /// Full UUIDv7 of the record of the first portion the pass cuts, unused in the project.
    pub operation_id: OpId,
    /// Where the pass starts, element-local millimetres.
    pub point_mm: [f64; 3],
    /// The unit direction the pass runs along, element-local.
    pub direction: [f64; 3],
    /// How far the pass reaches from its start, in millimetres.
    pub depth_mm: f64,
    /// The diameter of the round pass, in millimetres.
    pub diameter_mm: f64,
}

impl CutByPass {
    /// Admits the arguments that do not depend on geometry or model state: finite values,
    /// the coordinate cap, a unit direction, and a positive depth and diameter within the
    /// dimension cap.
    pub fn validate_arguments(&self) -> Result<(), CommandError> {
        for (values, field) in [(&self.point_mm, "point_mm"), (&self.direction, "direction")] {
            if values.iter().any(|v| !v.is_finite()) {
                return Err(CommandError::new(
                    ErrorCode::NonFiniteNumber,
                    field,
                    "value is not finite",
                )
                .with_rule("DV-ATTR-003"));
            }
        }
        if self.point_mm.iter().any(|v| v.abs() > COORDINATE_CAP_MM) {
            return Err(CommandError::new(
                ErrorCode::LimitExceeded,
                "point_mm",
                "the pass point exceeds the coordinate cap",
            )
            .with_rule("DV-LIM-001"));
        }
        let squared = self.direction.iter().map(|v| v * v).sum::<f64>();
        if !squared.is_finite() || (squared - 1.0).abs() > ORIENTATION_NORM_TOLERANCE {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "direction",
                "the pass direction must be a unit vector",
            ));
        }
        for (value, field) in [
            (self.depth_mm, "depth_mm"),
            (self.diameter_mm, "diameter_mm"),
        ] {
            if !value.is_finite() {
                return Err(CommandError::new(
                    ErrorCode::NonFiniteNumber,
                    field,
                    "value is not finite",
                )
                .with_rule("DV-ATTR-003"));
            }
            if value <= 0.0 {
                return Err(CommandError::new(
                    ErrorCode::InvalidArgument,
                    field,
                    "the pass depth and diameter are positive",
                ));
            }
            if value > DIMENSION_CAP_MM {
                return Err(CommandError::new(
                    ErrorCode::LimitExceeded,
                    field,
                    "the pass depth and diameter stay within the dimension cap",
                )
                .with_rule("DV-LIM-001"));
            }
        }
        Ok(())
    }

    /// SHA-256 of a versioned binary encoding of the validated arguments, with signed zero
    /// normalized, as for [`AddHole::content_fingerprint`]. It is *not* the F04 canonical
    /// form and must not be sent over a wire.
    pub fn content_fingerprint(&self) -> Result<ContentDigest, CommandError> {
        self.validate_arguments()?;
        let bad = || {
            CommandError::new(
                ErrorCode::NonFiniteNumber,
                "pass",
                "value cannot be encoded",
            )
            .with_rule("DV-ATTR-003")
        };
        let mut bytes = Vec::with_capacity(112);
        bytes.extend_from_slice(b"BeamCraft/A10/CutByPass/v1\0");
        bytes.extend_from_slice(self.target_id.as_bytes());
        bytes.extend_from_slice(self.operation_id.as_bytes());
        for v in self
            .point_mm
            .iter()
            .copied()
            .chain(self.direction)
            .chain([self.depth_mm, self.diameter_mm])
        {
            bytes.extend_from_slice(&canonical_f64_bytes(v).map_err(|_| bad())?);
        }
        Sha256::digest(&bytes).map_err(|_| {
            CommandError::new(ErrorCode::LimitExceeded, "content", "content is too large")
                .with_rule("DV-LIM-001")
        })
    }
}

/// The identity derived from `op` for its generated record `index` (the bolt group's holes of
/// A14.4 and the portions a directional pass cuts): the operation's UUIDv7 with its random
/// bits replaced by the hash of the pair. The same operation derives the same identities, so
/// a retry authors the same records and the committed result never depends on where fresh ids
/// would come from.
pub fn derived_op_id(op: OpId, index: usize) -> Result<OpId, CommandError> {
    let mut seed = Vec::with_capacity(24);
    seed.extend_from_slice(op.as_bytes());
    seed.extend_from_slice(&(index as u64).to_le_bytes());
    let unreadable = |message: &'static str| {
        CommandError::new(ErrorCode::IntegrityError, "operation_id", message)
    };
    let digest = Sha256::digest(&seed)
        .map_err(|_| unreadable("the generated record identity cannot be hashed"))?;
    let mut bytes = *op.as_bytes();
    for (slot, value) in bytes.iter_mut().skip(6).zip(digest.as_bytes()) {
        *slot = *value;
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x70;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let uuid = beamcraft_model::id::Uuid7::from_bytes(bytes)
        .map_err(|_| unreadable("the generated record identity is not a UUIDv7"))?;
    Ok(OpId::from_uuid(uuid))
}

/// F04 section 7 `CutByLine` (A13): cuts a valid plate, beam or column with the plane through
/// the line `point_a_mm`–`point_b_mm` and the given axis direction, keeping one side. The plane
/// is derived once at admission and stored as an ordinary `plane_cut` record; the line itself is
/// not kept in the record.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CutByLine {
    /// The element to cut.
    pub target_id: ElementId,
    /// Full UUIDv7 of the new record; unused in the project.
    pub operation_id: OpId,
    /// First point of the cutting line, element-local millimetres.
    pub point_a_mm: [f64; 3],
    /// Second point of the cutting line, element-local millimetres; equal to `point_a_mm` is
    /// `INVALID_ARGUMENT`.
    pub point_b_mm: [f64; 3],
    /// A non-zero direction the cutting plane contains besides the line; parallel to the line
    /// is `INVALID_ARGUMENT`.
    pub axis: [f64; 3],
    /// The kept half-space of the derived plane.
    pub keep: KeepSide,
}

impl CutByLine {
    /// Admits what does not depend on geometry or model state: finiteness, the coordinate cap,
    /// distinct line points and a non-zero axis. Whether the derived plane actually crosses the
    /// element is the kernel's decision at replay.
    pub fn validate_arguments(&self) -> Result<(), CommandError> {
        let values = [self.point_a_mm, self.point_b_mm, self.axis];
        if values.iter().flatten().any(|v| !v.is_finite()) {
            return Err(CommandError::new(
                ErrorCode::NonFiniteNumber,
                "cut_by_line",
                "value is not finite",
            )
            .with_rule("DV-ATTR-003"));
        }
        if values.iter().flatten().any(|v| v.abs() > COORDINATE_CAP_MM) {
            return Err(CommandError::new(
                ErrorCode::LimitExceeded,
                "cut_by_line",
                "coordinate exceeds the coordinate cap",
            )
            .with_rule("DV-LIM-001"));
        }
        if self.point_a_mm == self.point_b_mm {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "cut_by_line",
                "the two line points must differ",
            ));
        }
        if self.axis == [0.0; 3] {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "cut_by_line",
                "the cutting plane needs a non-zero axis",
            ));
        }
        Ok(())
    }

    /// The derived plane as a `plane_cut` record geometry: the plane contains the line and the
    /// axis, so its normal is `normalize(cross(b - a, axis))`. An axis parallel to the line is
    /// `INVALID_ARGUMENT`.
    pub fn plane(&self) -> Result<([f64; 3], [f64; 3]), CommandError> {
        let dir = [
            self.point_b_mm[0] - self.point_a_mm[0],
            self.point_b_mm[1] - self.point_a_mm[1],
            self.point_b_mm[2] - self.point_a_mm[2],
        ];
        let n = [
            dir[1] * self.axis[2] - dir[2] * self.axis[1],
            dir[2] * self.axis[0] - dir[0] * self.axis[2],
            dir[0] * self.axis[1] - dir[1] * self.axis[0],
        ];
        let length = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        if !length.is_finite() || length == 0.0 {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "cut_by_line",
                "the axis must not be parallel to the line",
            ));
        }
        Ok((
            self.point_a_mm,
            [n[0] / length, n[1] / length, n[2] / length],
        ))
    }

    /// SHA-256 of a versioned, length-prefixed binary encoding of the validated arguments, as
    /// for [`CutByPlane::content_fingerprint`].
    pub fn content_fingerprint(&self) -> Result<ContentDigest, CommandError> {
        fingerprint_cut(
            b"BeamCraft/A13/CutByLine/v2",
            self.target_id,
            self.operation_id,
            self.validate_arguments(),
            |bytes| {
                for value in self
                    .point_a_mm
                    .into_iter()
                    .chain(self.point_b_mm)
                    .chain(self.axis)
                {
                    push_f64(bytes, value)?;
                }
                // The kept side is part of the request: the same line keeping the other side
                // is a different command, never a replay.
                bytes.push(match self.keep {
                    KeepSide::Positive => 0,
                    KeepSide::Negative => 1,
                });
                Ok(())
            },
        )
    }
}

/// `FitEndToLine` (A13): trims the end of a valid plate, beam or column at the plane through
/// the line `point_a_mm`–`point_b_mm` and the given axis direction, keeping the side that holds
/// the target's extent midpoint, as `FitEndToPart` keeps it. Picked in a plan or elevation, the
/// axis is the sight direction and the line is the face the end is fitted to. The plane is
/// derived once at admission and stored as an ordinary `plane_cut` record.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FitEndToLine {
    /// The element to fit.
    pub target_id: ElementId,
    /// Full UUIDv7 of the new record; unused in the project.
    pub operation_id: OpId,
    /// First point of the fitting line, element-local millimetres.
    pub point_a_mm: [f64; 3],
    /// Second point of the fitting line, element-local millimetres; equal to `point_a_mm` is
    /// `INVALID_ARGUMENT`.
    pub point_b_mm: [f64; 3],
    /// A non-zero direction the plane contains besides the line; parallel to the line is
    /// `INVALID_ARGUMENT`.
    pub axis: [f64; 3],
}

impl FitEndToLine {
    /// The same line with an explicit kept side: the admission and the plane are those of
    /// [`CutByLine`].
    pub const fn as_line(&self, keep: KeepSide) -> CutByLine {
        CutByLine {
            target_id: self.target_id,
            operation_id: self.operation_id,
            point_a_mm: self.point_a_mm,
            point_b_mm: self.point_b_mm,
            axis: self.axis,
            keep,
        }
    }

    /// Admits what does not depend on geometry or model state, as [`CutByLine`] does.
    pub fn validate_arguments(&self) -> Result<(), CommandError> {
        self.as_line(KeepSide::Positive).validate_arguments()
    }

    /// The derived plane, as [`CutByLine::plane`].
    pub fn plane(&self) -> Result<([f64; 3], [f64; 3]), CommandError> {
        self.as_line(KeepSide::Positive).plane()
    }

    /// SHA-256 of a versioned, length-prefixed binary encoding of the validated arguments, as
    /// for [`CutByPlane::content_fingerprint`].
    pub fn content_fingerprint(&self) -> Result<ContentDigest, CommandError> {
        fingerprint_cut(
            b"BeamCraft/A13/FitEndToLine/v1",
            self.target_id,
            self.operation_id,
            self.validate_arguments(),
            |bytes| {
                for value in self
                    .point_a_mm
                    .into_iter()
                    .chain(self.point_b_mm)
                    .chain(self.axis)
                {
                    push_f64(bytes, value)?;
                }
                Ok(())
            },
        )
    }
}

/// F04 section 7 `CutByPolygon` (A13): cuts a valid plate with the prism of a closed polygon in
/// plate-local XY swept through the whole thickness, removing the material inside it — or, since
/// the member slice of epic #556, a valid member with the prism of a closed polygon in the
/// member-hole frame swept through the whole body along a section-plane direction. The polygon
/// admission is the kernel's (clockwise, simple, strictly inside the walls, clear of every other
/// record), exactly as for a hole; the record is a cut, not a hole. A member cut is a through
/// cut only, and its frame fields must be present exactly when the target is a member.
#[derive(Debug, Clone, PartialEq)]
pub struct CutByPolygon {
    /// The plate or member to cut.
    pub target_id: ElementId,
    /// Full UUIDv7 of the new record; unused in the project.
    pub operation_id: OpId,
    /// The clockwise polygon: plate-local XY for a plate target, hole-frame XY relative to the
    /// axis point for a member target, 3 to 1024 points, closure implicit.
    pub polygon_mm: Vec<[f64; 2]>,
    /// A point `(u, v, w)` on the cut axis in the member frame; present exactly for a member
    /// target.
    pub axis_point_mm: Option<[f64; 3]>,
    /// The direction of the cut axis in the member frame: any section-plane direction
    /// `(u, v, 0)` with a nonzero transverse part (G14.2); present exactly for a member target.
    pub axis_direction: Option<[f64; 3]>,
}

/// The member frame fields of a member-form `CutByPolygon`: the axis point and the axis
/// direction, both in the member frame.
pub(crate) type MemberCutFrame = ([f64; 3], [f64; 3]);

impl CutByPolygon {
    /// The member frame fields of the command: `None` for the plate form, the axis point and
    /// direction for the member form. Both-or-neither, and the member rules of
    /// [`MemberHole::validate`] without a diameter or extent.
    pub(crate) fn member_frame(&self) -> Result<Option<MemberCutFrame>, CommandError> {
        match (self.axis_point_mm, self.axis_direction) {
            (None, None) => Ok(None),
            (Some(axis_point_mm), Some(axis_direction)) => {
                hole_values_finite(axis_point_mm.iter().copied())?;
                hole_values_in_cap(axis_point_mm.iter().copied())?;
                hole_values_finite(axis_direction.iter().copied())?;
                hole_values_in_cap(axis_direction.iter().copied())?;
                let [u, v, w] = axis_direction;
                if w != 0.0 {
                    return Err(CommandError::new(
                        ErrorCode::UnsupportedGeometry,
                        "axis_direction",
                        "the cut axis must stay in the member's section plane (no axial component)",
                    ));
                }
                if u == 0.0 && v == 0.0 {
                    return Err(CommandError::new(
                        ErrorCode::InvalidArgument,
                        "axis_direction",
                        "the cut axis direction needs a nonzero transverse part",
                    ));
                }
                Ok(Some((axis_point_mm, axis_direction)))
            }
            _ => Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "axis_point_mm",
                "a member cut takes --axis-point and --axis-direction together",
            )),
        }
    }

    /// Admits the polygon shape (count, finiteness, caps) as [`HoleSpec::validate`] does, and
    /// the member frame fields when they are present (the [`MemberHole`] rules without a
    /// diameter).
    pub fn validate_arguments(&self) -> Result<(), CommandError> {
        HoleSpec::Polygon(self.polygon_mm.clone()).validate()?;
        self.member_frame().map(|_| ())
    }

    /// The clockwise polygon this command authors; the stored polygon is authoritative.
    pub fn polygon(&self) -> Result<Vec<[f64; 2]>, CommandError> {
        HoleSpec::Polygon(self.polygon_mm.clone()).polygon()
    }

    /// SHA-256 of a versioned, length-prefixed binary encoding of the validated arguments, as
    /// for [`CutByPlane::content_fingerprint`]. The v2 encoding carries the member frame fields
    /// (present or absent) after the polygon.
    pub fn content_fingerprint(&self) -> Result<ContentDigest, CommandError> {
        let polygon = self.polygon()?;
        let frame = self.member_frame()?;
        fingerprint_cut(
            b"BeamCraft/A13/CutByPolygon/v2",
            self.target_id,
            self.operation_id,
            self.validate_arguments(),
            |bytes| {
                for value in polygon.iter().flatten().copied() {
                    push_f64(bytes, value)?;
                }
                match frame {
                    None => bytes.push(0),
                    Some((axis_point_mm, axis_direction)) => {
                        bytes.push(1);
                        for value in axis_point_mm.into_iter().chain(axis_direction) {
                            push_f64(bytes, value)?;
                        }
                    }
                }
                Ok(())
            },
        )
    }
}

/// F04 section 7 `CutByPart` (A13): cuts a plate with another plate, removing the material
/// inside the tool's prism. The tool's contour and reach are derived once at admission in the
/// target's local frame and stored as a polygon-cut record; moving the tool afterwards never
/// updates the cut. A tool whose relative rotation is not about the target normal, or whose
/// prism does not cross the target, is refused.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CutByPart {
    /// The plate to cut.
    pub target_id: ElementId,
    /// Full UUIDv7 of the new record; unused in the project.
    pub operation_id: OpId,
    /// The plate used as the cutter.
    pub tool_id: ElementId,
}

impl CutByPart {
    /// Nothing to admit beyond identity; everything else is the engine's decision.
    pub const fn validate_arguments(&self) -> Result<(), CommandError> {
        Ok(())
    }

    /// SHA-256 of a versioned, length-prefixed binary encoding of the validated arguments, as
    /// for [`CutByPlane::content_fingerprint`].
    pub fn content_fingerprint(&self) -> Result<ContentDigest, CommandError> {
        fingerprint_cut(
            b"BeamCraft/A13/CutByPart/v1",
            self.target_id,
            self.operation_id,
            self.validate_arguments(),
            |bytes| {
                bytes.extend_from_slice(self.tool_id.as_bytes());
                Ok(())
            },
        )
    }
}

/// F04 section 7 `FitEndToPart` (A13): trims a plate, beam or column flush with the face of
/// another plate. The engine fits to the tool face nearest the target's extent midpoint and
/// keeps the side the target body lies on; the derived plane is stored as an ordinary
/// `plane_cut` record. Moving the tool afterwards never updates the fit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FitEndToPart {
    /// The element to fit.
    pub target_id: ElementId,
    /// Full UUIDv7 of the new record; unused in the project.
    pub operation_id: OpId,
    /// The plate whose face the end is fitted to.
    pub tool_id: ElementId,
}

impl FitEndToPart {
    /// Nothing to admit beyond identity; everything else is the engine's decision.
    pub const fn validate_arguments(&self) -> Result<(), CommandError> {
        Ok(())
    }

    /// SHA-256 of a versioned, length-prefixed binary encoding of the validated arguments, as
    /// for [`CutByPlane::content_fingerprint`].
    pub fn content_fingerprint(&self) -> Result<ContentDigest, CommandError> {
        fingerprint_cut(
            b"BeamCraft/A13/FitEndToPart/v1",
            self.target_id,
            self.operation_id,
            self.validate_arguments(),
            |bytes| {
                bytes.extend_from_slice(self.tool_id.as_bytes());
                Ok(())
            },
        )
    }
}

/// F04 section 7 `ChamferPart` (A13): chamfers one corner of a valid plate by cutting it with
/// the plane through the two points `first_distance_mm` and `second_distance_mm` back along the
/// two contour edges at the vertex, keeping the far side. The derived plane is stored as an
/// ordinary `plane_cut` record; the vertex distances are not kept in the record.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChamferPart {
    /// The plate to chamfer.
    pub target_id: ElementId,
    /// Full UUIDv7 of the new record; unused in the project.
    pub operation_id: OpId,
    /// Index of the contour vertex to chamfer, into the stored contour order; out of range is
    /// `NOT_FOUND` at the engine.
    pub vertex_index: usize,
    /// Distance back along the edge from the previous vertex, in millimetres.
    pub first_distance_mm: f64,
    /// Distance back along the edge to the next vertex, in millimetres.
    pub second_distance_mm: f64,
}

impl ChamferPart {
    /// Admits the distances: finite, positive, within the coordinate cap. Whether they fit the
    /// edges and whether the derived plane crosses the element are the engine's and the
    /// kernel's decisions.
    pub fn validate_arguments(&self) -> Result<(), CommandError> {
        for (name, value) in [
            ("first_distance_mm", self.first_distance_mm),
            ("second_distance_mm", self.second_distance_mm),
        ] {
            if !value.is_finite() {
                return Err(CommandError::new(
                    ErrorCode::NonFiniteNumber,
                    name,
                    "value is not finite",
                )
                .with_rule("DV-ATTR-003"));
            }
            if value <= 0.0 {
                return Err(CommandError::new(
                    ErrorCode::InvalidArgument,
                    name,
                    "a chamfer distance must be positive",
                ));
            }
            if value > COORDINATE_CAP_MM {
                return Err(CommandError::new(
                    ErrorCode::LimitExceeded,
                    name,
                    "distance exceeds the coordinate cap",
                )
                .with_rule("DV-LIM-001"));
            }
        }
        Ok(())
    }

    /// SHA-256 of a versioned, length-prefixed binary encoding of the validated arguments, as
    /// for [`CutByPlane::content_fingerprint`].
    pub fn content_fingerprint(&self) -> Result<ContentDigest, CommandError> {
        fingerprint_cut(
            b"BeamCraft/A13/ChamferPart/v1",
            self.target_id,
            self.operation_id,
            self.validate_arguments(),
            |bytes| {
                push_f64(bytes, self.first_distance_mm)?;
                push_f64(bytes, self.second_distance_mm)?;
                push_f64(bytes, self.vertex_index as f64)
            },
        )
    }
}

/// F04 section 7 `SplitPart` (A13): splits a valid plate, beam or column in two with a plane.
/// The target keeps the `keep` half-space and gains the matching `plane_cut` record; a new
/// element with the given identity receives a copy of the target's authored state and the
/// complementary cut. One command, one revision, one undo unit.
#[derive(Debug, Clone, PartialEq)]
pub struct SplitPart {
    /// The element to split.
    pub target_id: ElementId,
    /// Full identity of the new element holding the other half; unused in the project.
    pub new_id: ElementId,
    /// Full UUIDv7 of the new record; unused in the project.
    pub operation_id: OpId,
    /// Label of the new element.
    pub new_name: String,
    /// A point of the splitting plane, element-local millimetres.
    pub point_mm: [f64; 3],
    /// A non-zero normal of the splitting plane.
    pub normal: [f64; 3],
    /// The half-space the target keeps; the new element keeps the other.
    pub keep: KeepSide,
}

impl SplitPart {
    /// Admits the label and the plane arguments as `CutByPlane` does.
    pub fn validate_arguments(&self) -> Result<(), CommandError> {
        if !label_is_valid(&self.new_name) {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "new_name",
                "label must be 1 to 256 bytes without control characters",
            )
            .with_rule("DV-BASE-003"));
        }
        CutRecord {
            operation_id: self.operation_id,
            ordinal: 0,
            point_mm: self.point_mm,
            normal: self.normal,
            keep: self.keep,
            edge: None,
        }
        .validate()
    }

    /// SHA-256 of a versioned, length-prefixed binary encoding of the validated arguments, as
    /// for [`CutByPlane::content_fingerprint`].
    pub fn content_fingerprint(&self) -> Result<ContentDigest, CommandError> {
        fingerprint_cut(
            b"BeamCraft/A13/SplitPart/v1",
            self.target_id,
            self.operation_id,
            self.validate_arguments(),
            |bytes| {
                bytes.extend_from_slice(self.new_id.as_bytes());
                for value in self.point_mm.into_iter().chain(self.normal) {
                    push_f64(bytes, value)?;
                }
                // The label bytes, length-prefixed as `CreatePlate` does, so same-length
                // renames are never one recorded content.
                let name = self.new_name.as_bytes();
                bytes.extend_from_slice(&(name.len() as u64).to_le_bytes());
                bytes.extend_from_slice(name);
                push_f64(
                    bytes,
                    match self.keep {
                        KeepSide::Positive => 0.0,
                        KeepSide::Negative => 1.0,
                    },
                )
            },
        )
    }
}

/// F04 section 7 `CombineParts` (A13): combines two straight members with the same pinned
/// profile, orientation and material into one longer member along the same axis. The survivor
/// keeps its identity and extends over the union of the two axis ranges, which must overlap or
/// touch; the consumed element is deleted. The effect is the resulting authored state and the
/// revision ledger entry; the journal, not a per-element record, carries the operation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CombineParts {
    /// The member that survives and extends.
    pub survivor_id: ElementId,
    /// The member consumed by the combination; it is deleted.
    pub consumed_id: ElementId,
    /// Full UUIDv7 of the operation; unused in the project.
    pub operation_id: OpId,
}

impl CombineParts {
    /// The two members must differ; everything else is the engine's decision.
    pub fn validate_arguments(&self) -> Result<(), CommandError> {
        if self.survivor_id == self.consumed_id {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "consumed_id",
                "a member cannot be combined with itself",
            ));
        }
        Ok(())
    }

    /// SHA-256 of a versioned, length-prefixed binary encoding of the validated arguments, as
    /// for [`CutByPlane::content_fingerprint`].
    pub fn content_fingerprint(&self) -> Result<ContentDigest, CommandError> {
        fingerprint_cut(
            b"BeamCraft/A13/CombineParts/v1",
            self.survivor_id,
            self.operation_id,
            self.validate_arguments(),
            |bytes| {
                bytes.extend_from_slice(self.consumed_id.as_bytes());
                Ok(())
            },
        )
    }
}

/// The shared fingerprint form of the A13 commands: a version tag, the primary element, the
/// record identity and a caller-provided tail, digested as [`CutByPlane`] does. A failed
/// admission or an inexpressible value has no fingerprint.
pub(super) fn fingerprint_cut(
    tag: &[u8],
    element: ElementId,
    operation: OpId,
    admitted: Result<(), CommandError>,
    tail: impl FnOnce(&mut Vec<u8>) -> Result<(), CommandError>,
) -> Result<ContentDigest, CommandError> {
    admitted?;
    let bad = || {
        CommandError::new(ErrorCode::NonFiniteNumber, "cut", "value cannot be encoded")
            .with_rule("DV-ATTR-003")
    };
    let mut bytes = Vec::with_capacity(96);
    bytes.extend_from_slice(tag);
    bytes.push(0);
    bytes.extend_from_slice(element.as_bytes());
    bytes.extend_from_slice(operation.as_bytes());
    tail(&mut bytes).map_err(|_| bad())?;
    Sha256::digest(&bytes).map_err(|_| {
        CommandError::new(ErrorCode::LimitExceeded, "content", "content is too large")
            .with_rule("DV-LIM-001")
    })
}

/// Appends the canonical bytes of one f64 to a fingerprint buffer.
pub(super) fn push_f64(bytes: &mut Vec<u8>, value: f64) -> Result<(), CommandError> {
    let bad = CommandError::new(ErrorCode::NonFiniteNumber, "cut", "value cannot be encoded")
        .with_rule("DV-ATTR-003");
    bytes.extend_from_slice(&canonical_f64_bytes(value).map_err(|_| bad)?);
    Ok(())
}

/// The supported weld types: the fillet weld and the groove (butt) welds, named by the shape of
/// the prepared edges as in ISO 2553 and AWS A2.4. Every other type (flare, plug, spot and so on)
/// is not modelled and has no token here, so it cannot be requested. A double weld (X, K, double
/// U) is the same type on both sides of the joint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WeldType {
    /// A fillet weld: a triangle in the corner between two surfaces.
    Fillet,
    /// A groove weld between square edges, without edge preparation.
    Square,
    /// Both edges bevelled.
    V,
    /// One edge bevelled.
    Bevel,
    /// Both edges cut to a round root.
    U,
    /// One edge cut to a round root.
    J,
}

/// Where a weld is made. It is always authored explicitly; there is no default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WeldLocation {
    /// Made in the workshop.
    Workshop,
    /// Made on site.
    Site,
}

/// The side of the joint a weld is on, relative to the main part's reference side. It is always
/// authored explicitly; there is no default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WeldSide {
    /// The reference (arrow) side.
    Arrow,
    /// The opposite side.
    Other,
    /// Both sides.
    Both,
}

impl WeldType {
    /// The stored token.
    pub const fn as_token(self) -> &'static str {
        match self {
            Self::Fillet => "fillet",
            Self::Square => "square",
            Self::V => "v",
            Self::Bevel => "bevel",
            Self::U => "u",
            Self::J => "j",
        }
    }
    /// Parses an exact token.
    pub fn parse(token: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.as_token() == token)
    }
    /// Every supported type.
    pub const ALL: [Self; 6] = [
        Self::Fillet,
        Self::Square,
        Self::V,
        Self::Bevel,
        Self::U,
        Self::J,
    ];
    /// Whether the weld lies in a groove between the edges, and not in a corner.
    pub const fn is_groove(self) -> bool {
        !matches!(self, Self::Fillet)
    }
    /// Whether both edges are prepared; such a groove needs two parts that meet edge to edge.
    pub const fn prepares_both(self) -> bool {
        matches!(self, Self::V | Self::U)
    }
    /// Whether the groove has an angle.
    pub const fn has_angle(self) -> bool {
        matches!(self, Self::V | Self::Bevel | Self::U | Self::J)
    }
    /// Whether the groove has a root radius.
    pub const fn has_radius(self) -> bool {
        matches!(self, Self::U | Self::J)
    }
    /// The groove a new weld of this type starts with: the angles and radii AWS D1.1 details for
    /// these grooves, on parts modelled in contact. `None` for a fillet weld.
    pub const fn usual_groove(self) -> Option<Groove> {
        let (gap_mm, degrees, radius_mm) = match self {
            Self::Fillet => return None,
            Self::Square => (2.0, 0.0, 0.0),
            Self::V => (0.0, 60.0, 0.0),
            Self::Bevel => (0.0, 45.0, 0.0),
            Self::U => (0.0, 20.0, 6.0),
            Self::J => (0.0, 45.0, 10.0),
        };
        Some(Groove {
            gap_mm,
            root_face_mm: 0.0,
            angle_rad: degrees * std::f64::consts::PI / 180.0,
            radius_mm,
            prepare: true,
        })
    }
}

impl WeldLocation {
    /// The stored token.
    pub const fn as_token(self) -> &'static str {
        match self {
            Self::Workshop => "workshop",
            Self::Site => "site",
        }
    }
    /// Parses an exact token.
    pub fn parse(token: &str) -> Option<Self> {
        match token {
            "workshop" => Some(Self::Workshop),
            "site" => Some(Self::Site),
            _ => None,
        }
    }
}

impl WeldSide {
    /// The stored token.
    pub const fn as_token(self) -> &'static str {
        match self {
            Self::Arrow => "arrow",
            Self::Other => "other",
            Self::Both => "both",
        }
    }
    /// Parses an exact token.
    pub fn parse(token: &str) -> Option<Self> {
        match token {
            "arrow" => Some(Self::Arrow),
            "other" => Some(Self::Other),
            "both" => Some(Self::Both),
            _ => None,
        }
    }
}

/// The groove between the edges of a weld that is not a fillet.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Groove {
    /// Root gap (root opening): the distance between the edges at the root, at least 0. A square
    /// groove is as wide as its gap, so it needs one.
    pub gap_mm: f64,
    /// Root face: how much of the thickness stays square at the root of a full penetration weld.
    /// 0 for a partial penetration weld, which leaves the rest of the thickness anyway, and for
    /// a square groove.
    pub root_face_mm: f64,
    /// The angle in radians: between the two edges of a V or U groove, of the one prepared edge
    /// of a bevel or J groove; 0 for a square groove.
    pub angle_rad: f64,
    /// The root radius of a U or J groove; 0 for the others.
    pub radius_mm: f64,
    /// Whether the weld cuts the edges of its parts to this groove. The cuts belong to the weld
    /// and change and go with it. Without them the weld keeps its whole groove, root face
    /// included: the edges may be cut already, by a chamfer or in another model.
    pub prepare: bool,
}

/// The widest slope of one prepared edge, in radians.
const MAX_GROOVE_SLOPE_RAD: f64 = std::f64::consts::FRAC_PI_3 + 1e-9;

impl Groove {
    /// The slope of one prepared edge.
    pub fn slope_rad(&self, weld_type: WeldType) -> f64 {
        if weld_type.prepares_both() {
            self.angle_rad / 2.0
        } else {
            self.angle_rad
        }
    }

    fn validate(&self, weld_type: WeldType, full: bool) -> Result<(), CommandError> {
        let refused = |field, message| {
            Err(CommandError::new(
                ErrorCode::InvalidArgument,
                field,
                message,
            ))
        };
        for (value, field) in [
            (self.gap_mm, "gap_mm"),
            (self.root_face_mm, "root_face_mm"),
            (self.angle_rad, "angle_rad"),
            (self.radius_mm, "radius_mm"),
        ] {
            if !value.is_finite() {
                return Err(CommandError::new(
                    ErrorCode::NonFiniteNumber,
                    field,
                    "a weld dimension must be finite",
                )
                .with_rule("DV-ATTR-003"));
            }
            if !(0.0..=WELD_SIZE_CAP_MM).contains(&value) {
                return refused(field, "a groove dimension is from 0 to 1000 mm");
            }
        }
        if weld_type == WeldType::Square && self.gap_mm == 0.0 {
            return refused("gap_mm", "a square groove weld needs a root gap");
        }
        if self.root_face_mm > 0.0 && (!full || weld_type == WeldType::Square) {
            return refused(
                "root_face_mm",
                "only a full penetration weld whose groove has an angle has a root face",
            );
        }
        let slope = self.slope_rad(weld_type);
        if weld_type.has_angle() != (slope > 0.0) || slope > MAX_GROOVE_SLOPE_RAD {
            return refused(
                "angle_rad",
                "each prepared edge slopes by more than 0 and at most 60 degrees; a square groove has no angle",
            );
        }
        if weld_type.has_radius() != (self.radius_mm > 0.0) {
            return refused(
                "radius_mm",
                "a U or J groove needs a root radius and the others have none",
            );
        }
        Ok(())
    }
}

/// The authored properties of one weld (A06).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WeldSpec {
    /// The weld type.
    pub weld_type: WeldType,
    /// The leg of a fillet weld or the penetration depth of a groove weld, in millimetres:
    /// finite, greater than 0 and at most [`WELD_SIZE_CAP_MM`]. `None` is a full penetration
    /// groove weld, through the whole thickness of the joint; a fillet weld always has a size.
    pub size_mm: Option<f64>,
    /// The groove; present exactly when the weld is not a fillet.
    pub groove: Option<Groove>,
    /// Workshop or site.
    pub location: WeldLocation,
    /// Arrow side, other side or both.
    pub side: WeldSide,
}

impl WeldSpec {
    /// Whether a groove weld goes through the whole thickness; `None` for a fillet weld.
    pub fn full_penetration(&self) -> Option<bool> {
        self.weld_type.is_groove().then_some(self.size_mm.is_none())
    }

    /// Admits the size and the groove: finite values within their bounds, a groove exactly when
    /// the weld is a groove weld, and a size unless the weld penetrates fully.
    pub fn validate(&self) -> Result<(), CommandError> {
        if let Some(size) = self.size_mm {
            if !size.is_finite() {
                return Err(CommandError::new(
                    ErrorCode::NonFiniteNumber,
                    "size_mm",
                    "a weld dimension must be finite",
                )
                .with_rule("DV-ATTR-003"));
            }
            if size <= 0.0 || size > WELD_SIZE_CAP_MM {
                return Err(CommandError::new(
                    ErrorCode::InvalidArgument,
                    "size_mm",
                    "a weld dimension must be greater than 0 and at most 1000 mm",
                ));
            }
        }
        let refused = |field, message| {
            Err(CommandError::new(
                ErrorCode::InvalidArgument,
                field,
                message,
            ))
        };
        match (self.weld_type.is_groove(), &self.groove) {
            (true, Some(groove)) => groove.validate(self.weld_type, self.size_mm.is_none()),
            (true, None) => refused("groove", "a groove weld needs its groove"),
            (false, Some(_)) => refused("groove", "a fillet weld has no groove, only a size"),
            (false, None) if self.size_mm.is_none() => {
                refused("size_mm", "a fillet weld needs a size")
            }
            (false, None) => Ok(()),
        }
    }

    fn encode(&self, bytes: &mut Vec<u8>) -> Result<(), CommandError> {
        for token in [
            self.weld_type.as_token(),
            self.location.as_token(),
            self.side.as_token(),
        ] {
            encode_text(bytes, token);
        }
        encode_option(bytes, self.size_mm, |bytes, size| {
            encode_weld_number(bytes, "size_mm", size)
        })?;
        encode_option(bytes, self.groove, |bytes, groove| {
            encode_weld_number(bytes, "gap_mm", groove.gap_mm)?;
            encode_weld_number(bytes, "root_face_mm", groove.root_face_mm)?;
            encode_weld_number(bytes, "angle_rad", groove.angle_rad)?;
            encode_weld_number(bytes, "radius_mm", groove.radius_mm)?;
            bytes.push(u8::from(groove.prepare));
            Ok(())
        })
    }
}

/// The size a weld edit asks for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WeldSizeEdit {
    /// The leg of a fillet weld or the penetration depth of a groove weld in millimetres.
    Mm(f64),
    /// Full penetration.
    Full,
}

/// The groove dimensions a weld edit or a new weld states; an absent one keeps its value.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct GrooveEdit {
    /// The new root gap.
    pub gap_mm: Option<f64>,
    /// The new root face.
    pub root_face_mm: Option<f64>,
    /// The new angle.
    pub angle_rad: Option<f64>,
    /// The new root radius.
    pub radius_mm: Option<f64>,
    /// Whether the weld cuts the edges of its parts.
    pub prepare: Option<bool>,
}

impl GrooveEdit {
    /// The groove after the edit. A groove dimension on a weld without a groove is refused.
    pub fn apply(&self, groove: Option<Groove>) -> Result<Option<Groove>, CommandError> {
        let Some(groove) = groove else {
            return if *self == Self::default() {
                Ok(None)
            } else {
                Err(CommandError::new(
                    ErrorCode::InvalidArgument,
                    "groove",
                    "a fillet weld has no groove, only a size",
                ))
            };
        };
        Ok(Some(Groove {
            gap_mm: self.gap_mm.unwrap_or(groove.gap_mm),
            root_face_mm: self.root_face_mm.unwrap_or(groove.root_face_mm),
            angle_rad: self.angle_rad.unwrap_or(groove.angle_rad),
            radius_mm: self.radius_mm.unwrap_or(groove.radius_mm),
            prepare: self.prepare.unwrap_or(groove.prepare),
        }))
    }

    /// The dimensions; whether the parts are cut is not one of them.
    fn dimensions(&self) -> [(&'static str, Option<f64>); 4] {
        [
            ("gap_mm", self.gap_mm),
            ("root_face_mm", self.root_face_mm),
            ("angle_rad", self.angle_rad),
            ("radius_mm", self.radius_mm),
        ]
    }
}

fn encode_text(bytes: &mut Vec<u8>, text: &str) {
    bytes.extend_from_slice(&(text.len() as u64).to_le_bytes());
    bytes.extend_from_slice(text.as_bytes());
}

fn encode_weld_number(
    bytes: &mut Vec<u8>,
    field: &'static str,
    value: f64,
) -> Result<(), CommandError> {
    let encoded = canonical_f64_bytes(value).map_err(|_| {
        CommandError::new(
            ErrorCode::NonFiniteNumber,
            field,
            "a weld value must be finite",
        )
        .with_rule("DV-ATTR-003")
    })?;
    bytes.extend_from_slice(&encoded);
    Ok(())
}

/// A presence byte, then the value.
fn encode_option<T>(
    bytes: &mut Vec<u8>,
    value: Option<T>,
    encode: impl FnOnce(&mut Vec<u8>, T) -> Result<(), CommandError>,
) -> Result<(), CommandError> {
    match value {
        None => {
            bytes.push(0);
            Ok(())
        }
        Some(value) => {
            bytes.push(1);
            encode(bytes, value)
        }
    }
}

/// The contour symbol of a weld (A15): the finish of its face as the drawing symbol shows it.
/// `none` is an authored absence; there is no default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WeldContour {
    /// No contour symbol.
    None,
    /// Flush contour.
    Flush,
    /// Concave contour.
    Concave,
    /// Convex contour.
    Convex,
}

impl WeldContour {
    /// The stored token.
    pub const fn as_token(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Flush => "flush",
            Self::Concave => "concave",
            Self::Convex => "convex",
        }
    }
    /// Parses an exact token.
    pub fn parse(token: &str) -> Option<Self> {
        match token {
            "none" => Some(Self::None),
            "flush" => Some(Self::Flush),
            "concave" => Some(Self::Concave),
            "convex" => Some(Self::Convex),
            _ => None,
        }
    }
}

/// The symbol data of one weld (A15): what the drawing symbol states besides the type and size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WeldSymbol {
    /// All-around symbol: the weld runs around the whole joint. On a line found from the contact
    /// the weld also follows the whole outline; on a line given by points it is symbol data only.
    pub all_around: bool,
    /// Contour symbol of the weld face.
    pub contour: WeldContour,
}

/// Where the line of a weld comes from (A15).
#[derive(Debug, Clone, PartialEq)]
pub enum WeldLine {
    /// The engine finds the line where the two parts meet and derives it again when a part moves.
    Contact,
    /// The user's world polyline in millimetres: [`MIN_WELD_PATH_POINTS`] to
    /// [`MAX_WELD_PATH_POINTS`] points within the coordinate cap, consecutive points at least
    /// [`MIN_WELD_SEGMENT_MM`] apart and a total length of at most [`MAX_WELD_LENGTH_MM`].
    Manual(Vec<[f64; 3]>),
}

impl WeldLine {
    /// The stored token of the source.
    pub const fn as_token(&self) -> &'static str {
        match self {
            Self::Contact => "contact",
            Self::Manual(_) => "manual",
        }
    }

    fn validate(&self) -> Result<(), CommandError> {
        match self {
            Self::Contact => Ok(()),
            Self::Manual(points) => validate_weld_path(points),
        }
    }

    fn encode(&self, bytes: &mut Vec<u8>) -> Result<(), CommandError> {
        encode_text(bytes, self.as_token());
        if let Self::Manual(points) = self {
            bytes.extend_from_slice(&(points.len() as u64).to_le_bytes());
            for coordinate in points.iter().flatten() {
                encode_weld_number(bytes, "path_mm", *coordinate)?;
            }
        }
        Ok(())
    }
}

/// The optional geometry of one weld (A15): where its line comes from and its symbol data. The
/// type and size of the parent [`WeldSpec`] shape its solid.
#[derive(Debug, Clone, PartialEq)]
pub struct WeldGeometry {
    /// The line the weld runs along.
    pub line: WeldLine,
    /// The symbol data.
    pub symbol: WeldSymbol,
}

/// One continuous run of a weld line as the engine placed it (A15): its world points and, for
/// each segment, the two unit directions the cross-section is built along. A fillet weld lies
/// between the two directions; a butt weld is as wide as its face along the first and as deep as
/// its size along the second.
#[derive(Debug, Clone, PartialEq)]
pub struct WeldRun {
    /// Ordered world points in millimetres, at least two.
    pub points_mm: Vec<[f64; 3]>,
    /// One pair of directions for each segment: one less than the points. Along the two surfaces
    /// for a fillet weld; along the prepared edge, then into the joint, for a groove weld.
    pub legs: Vec<[[f64; 3]; 2]>,
    /// How the groove lies on each segment of a groove weld; empty for a fillet weld.
    pub grooves: Vec<WeldGroove>,
}

/// How the groove of a weld lies on one segment, in millimetres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WeldGroove {
    /// The penetration depth: the thickness of the joint there, half of it where the weld is made
    /// from both sides, or the depth of a partial penetration weld.
    pub depth_mm: f64,
    /// The part of the root face on this side.
    pub root_face_mm: f64,
    /// Where the root gap starts along the prepared edge: half a gap before the line between two
    /// edges, on the line in a corner.
    pub root_start_mm: f64,
}

/// Admits a bounded path of finite world points within the coordinate cap, consecutive points at
/// least [`MIN_WELD_SEGMENT_MM`] apart and a total length of at most [`MAX_WELD_LENGTH_MM`].
pub fn validate_weld_path(path_mm: &[[f64; 3]]) -> Result<(), CommandError> {
    let invalid =
        |message: &'static str| CommandError::new(ErrorCode::InvalidArgument, "path_mm", message);
    if !(MIN_WELD_PATH_POINTS..=MAX_WELD_PATH_POINTS).contains(&path_mm.len()) {
        return Err(invalid("a weld path has 2 to 1024 points"));
    }
    for coordinate in path_mm.iter().flatten() {
        if !coordinate.is_finite() {
            return Err(CommandError::new(
                ErrorCode::NonFiniteNumber,
                "path_mm",
                "a weld path point must be finite",
            )
            .with_rule("DV-ATTR-003"));
        }
        if coordinate.abs() > COORDINATE_CAP_MM {
            return Err(invalid("a weld path point exceeds the coordinate cap"));
        }
    }
    let mut total = 0.0;
    for (point, next) in path_mm.iter().zip(path_mm.iter().skip(1)) {
        let length = point
            .iter()
            .zip(next)
            .map(|(a, b)| (b - a) * (b - a))
            .sum::<f64>()
            .sqrt();
        if length < MIN_WELD_SEGMENT_MM {
            return Err(invalid(
                "consecutive weld path points must be at least 0.001 mm apart",
            ));
        }
        total += length;
    }
    if total > MAX_WELD_LENGTH_MM {
        return Err(CommandError::new(
            ErrorCode::LimitExceeded,
            "path_mm",
            "the weld path is longer than 1000000 mm",
        ));
    }
    Ok(())
}

fn validate_weld_label(name: &str) -> Result<(), CommandError> {
    if label_is_valid(name) {
        return Ok(());
    }
    Err(CommandError::new(
        ErrorCode::InvalidArgument,
        "name",
        "label must be 1 to 256 bytes without control characters",
    )
    .with_rule("DV-BASE-003"))
}

fn weld_digest(bytes: &[u8]) -> Result<ContentDigest, CommandError> {
    Sha256::digest(bytes).map_err(|_| {
        CommandError::new(ErrorCode::LimitExceeded, "content", "content is too large")
            .with_rule("DV-LIM-001")
    })
}

/// Whether creating a weld may also join its two parts into one assembly (the F04 weld assembly
/// amendment). `auto` is the default; the argument exists so a caller can opt out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WeldAssemble {
    /// A workshop weld joins its parts; a site weld does not.
    #[default]
    Auto,
    /// The weld never touches assemblies.
    Off,
}

impl WeldAssemble {
    /// The stored token.
    pub const fn as_token(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Off => "off",
        }
    }
    /// Parses an exact token.
    pub fn parse(token: &str) -> Option<Self> {
        match token {
            "auto" => Some(Self::Auto),
            "off" => Some(Self::Off),
            _ => None,
        }
    }
}

/// A06 `CreateWeld`: a new `connection` element (domain vocabulary section 2.3) that is a weld. Its
/// one `connects` record (section 5.1) names exactly two distinct parts in order, the main part
/// first; the record lives with the weld. It carries the common base and the weld properties; it
/// has no material, a body only when it has a line, and its placement is the identity.
/// A workshop weld under `assemble = auto` (the default) also joins its parts into one assembly
/// in the same command (the F04 weld assembly amendment); the engine decides the assembly step.
#[derive(Debug, Clone, PartialEq)]
pub struct CreateWeld {
    /// Identity of the new weld.
    pub new_id: ElementId,
    /// Explicit user label.
    pub name: String,
    /// The main part: a plate, beam or column.
    pub main_id: ElementId,
    /// The part welded to it: a plate, beam or column.
    pub secondary_id: ElementId,
    /// The weld properties.
    pub weld: WeldSpec,
    /// Optional geometry (A15): the line the weld runs along and its symbol data. `None` is a
    /// weld without a body; `Some` derives the solid and stores the symbol data.
    pub geometry: Option<WeldGeometry>,
    /// The assembly behaviour (the amendment): `auto` (the default) lets a workshop weld join
    /// its parts into one assembly; `off` never touches assemblies.
    pub assemble: WeldAssemble,
}

impl CreateWeld {
    /// Admits the request: the label (`DV-BASE-003`), two distinct parts (`DV-REL-006`,
    /// `DV-REL-007`), a weld that is not one of its own parts, the dimensions its type takes and
    /// a bounded line. Whether the parts exist, their kinds and whether they meet are the
    /// engine's decisions.
    pub fn validate_arguments(&self) -> Result<(), CommandError> {
        validate_weld_label(&self.name)?;
        if self.main_id == self.secondary_id {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "secondary_id",
                "a weld connects two distinct parts",
            )
            .with_rule("DV-REL-007"));
        }
        if self.new_id == self.main_id || self.new_id == self.secondary_id {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "new_id",
                "a weld cannot connect itself",
            )
            .with_rule("DV-REL-006"));
        }
        self.weld.validate()?;
        match &self.geometry {
            Some(geometry) => geometry.line.validate(),
            None => Ok(()),
        }
    }

    /// SHA-256 of a versioned, length-prefixed encoding of the validated request.
    pub fn content_fingerprint(&self) -> Result<ContentDigest, CommandError> {
        self.validate_arguments()?;
        let mut bytes = Vec::with_capacity(128 + self.name.len());
        bytes.extend_from_slice(b"BeamCraft/A06/CreateWeld/v2\0");
        bytes.extend_from_slice(self.new_id.as_bytes());
        encode_text(&mut bytes, &self.name);
        bytes.extend_from_slice(self.main_id.as_bytes());
        bytes.extend_from_slice(self.secondary_id.as_bytes());
        self.weld.encode(&mut bytes)?;
        encode_option(&mut bytes, self.geometry.as_ref(), |bytes, geometry| {
            geometry.line.encode(bytes)?;
            bytes.push(u8::from(geometry.symbol.all_around));
            encode_text(bytes, geometry.symbol.contour.as_token());
            Ok(())
        })?;
        encode_text(&mut bytes, self.assemble.as_token());
        weld_digest(&bytes)
    }
}

/// The line a weld edit asks for (A15).
#[derive(Debug, Clone, PartialEq)]
pub enum WeldLineEdit {
    /// Give the weld this line.
    Set(WeldLine),
    /// Take the line, the symbol data and the solid away.
    Remove,
}

/// A15 `UpdateWeld`: a typed patch of one weld. An absent field keeps its value; the two parts do
/// not change. Changing the location never changes an assembly.
#[derive(Debug, Clone, PartialEq)]
pub struct UpdateWeld {
    /// The weld to edit.
    pub target_id: ElementId,
    /// The new label.
    pub name: Option<String>,
    /// The new type. The groove starts again from the usual one of that type.
    pub weld_type: Option<WeldType>,
    /// The new size.
    pub size: Option<WeldSizeEdit>,
    /// The new groove dimensions.
    pub groove: GrooveEdit,
    /// The new location.
    pub location: Option<WeldLocation>,
    /// The new side.
    pub side: Option<WeldSide>,
    /// The new all-around flag of a weld with a line.
    pub all_around: Option<bool>,
    /// The new contour symbol of a weld with a line.
    pub contour: Option<WeldContour>,
    /// The new line. Asking for the contact line again derives it from the parts as they are now.
    pub line: Option<WeldLineEdit>,
}

impl UpdateWeld {
    /// A patch of `target_id` that changes nothing yet.
    pub const fn new(target_id: ElementId) -> Self {
        Self {
            target_id,
            name: None,
            weld_type: None,
            size: None,
            groove: GrooveEdit {
                gap_mm: None,
                root_face_mm: None,
                angle_rad: None,
                radius_mm: None,
                prepare: None,
            },
            location: None,
            side: None,
            all_around: None,
            contour: None,
            line: None,
        }
    }

    /// Admits what the patch alone decides: at least one field, the label and a bounded line. The
    /// dimensions are judged by [`Self::apply`] on the patched weld.
    pub fn validate_arguments(&self) -> Result<(), CommandError> {
        if *self == Self::new(self.target_id) {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "changes",
                "the patch names no field to change",
            ));
        }
        if let Some(name) = &self.name {
            validate_weld_label(name)?;
        }
        match &self.line {
            Some(WeldLineEdit::Set(line)) => line.validate(),
            Some(WeldLineEdit::Remove) | None => Ok(()),
        }
    }

    /// The properties and geometry of the weld after the patch, admitted as a whole.
    pub fn apply(
        &self,
        spec: &WeldSpec,
        geometry: Option<&WeldGeometry>,
    ) -> Result<(WeldSpec, Option<WeldGeometry>), CommandError> {
        self.validate_arguments()?;
        let weld_type = self.weld_type.unwrap_or(spec.weld_type);
        let size_mm = match self.size {
            None => spec.size_mm,
            Some(WeldSizeEdit::Mm(size)) => Some(size),
            Some(WeldSizeEdit::Full) => None,
        };
        let mut groove = if weld_type == spec.weld_type {
            spec.groove
        } else {
            weld_type.usual_groove()
        };
        // A partial penetration weld has no root face of its own.
        if let Some(groove) = groove.as_mut().filter(|_| size_mm.is_some()) {
            groove.root_face_mm = 0.0;
        }
        let spec = WeldSpec {
            weld_type,
            size_mm,
            groove: self.groove.apply(groove)?,
            location: self.location.unwrap_or(spec.location),
            side: self.side.unwrap_or(spec.side),
        };
        spec.validate()?;
        let line = match &self.line {
            Some(WeldLineEdit::Set(line)) => Some(line.clone()),
            Some(WeldLineEdit::Remove) => None,
            None => geometry.map(|g| g.line.clone()),
        };
        let Some(line) = line else {
            if self.all_around.is_some() || self.contour.is_some() {
                return Err(CommandError::new(
                    ErrorCode::InvalidArgument,
                    "path_mm",
                    "the all-around flag and the contour belong to a weld with a line",
                ));
            }
            return Ok((spec, None));
        };
        let symbol = geometry.map_or(
            WeldSymbol {
                all_around: false,
                contour: WeldContour::None,
            },
            |g| g.symbol,
        );
        let symbol = WeldSymbol {
            all_around: self.all_around.unwrap_or(symbol.all_around),
            contour: self.contour.unwrap_or(symbol.contour),
        };
        Ok((spec, Some(WeldGeometry { line, symbol })))
    }

    /// SHA-256 of a versioned, length-prefixed encoding of the validated request.
    pub fn content_fingerprint(&self) -> Result<ContentDigest, CommandError> {
        self.validate_arguments()?;
        let mut bytes = Vec::with_capacity(128);
        bytes.extend_from_slice(b"BeamCraft/A15/UpdateWeld/v1\0");
        bytes.extend_from_slice(self.target_id.as_bytes());
        for text in [
            self.name.as_deref(),
            self.weld_type.map(WeldType::as_token),
            self.location.map(WeldLocation::as_token),
            self.side.map(WeldSide::as_token),
            self.contour.map(WeldContour::as_token),
            self.all_around.map(|on| if on { "true" } else { "false" }),
        ] {
            encode_option(&mut bytes, text, |bytes, text| {
                encode_text(bytes, text);
                Ok(())
            })?;
        }
        encode_option(&mut bytes, self.size, |bytes, size| match size {
            WeldSizeEdit::Mm(size) => encode_weld_number(bytes, "size_mm", size),
            WeldSizeEdit::Full => {
                encode_text(bytes, "full");
                Ok(())
            }
        })?;
        for (field, value) in self.groove.dimensions() {
            encode_option(&mut bytes, value, |bytes, value| {
                encode_weld_number(bytes, field, value)
            })?;
        }
        encode_option(&mut bytes, self.groove.prepare, |bytes, prepare| {
            bytes.push(u8::from(prepare));
            Ok(())
        })?;
        encode_option(&mut bytes, self.line.as_ref(), |bytes, line| match line {
            WeldLineEdit::Set(line) => line.encode(bytes),
            WeldLineEdit::Remove => {
                encode_text(bytes, "none");
                Ok(())
            }
        })?;
        weld_digest(&bytes)
    }
}

/// The authored properties of one bolt group (A05). The group is `count` bolts in a straight
/// world line `origin + direction * (pitch * i)`, `i` in `0..count`. No solid geometry is derived
/// from them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoltSpec {
    /// Nominal bolt diameter in millimetres: finite, greater than 0 and at most
    /// [`BOLT_DIAMETER_CAP_MM`].
    pub diameter_mm: f64,
    /// Bolts in the group, 1 to [`MAX_BOLT_GROUP_SIZE`].
    pub count: usize,
    /// Centre-to-centre distance along the line in millimetres: finite, greater than 0 and at
    /// most the dimension cap.
    pub pitch_mm: f64,
    /// World position of the first bolt in millimetres, each component within the coordinate cap.
    pub origin_mm: [f64; 3],
    /// Unit world direction of the line: finite, squared norm within
    /// [`ORIENTATION_NORM_TOLERANCE`] of one. Stored normalized; builders pass a unit vector.
    pub direction_mm: [f64; 3],
}

/// A05 `CreateBolt`: a new `connection` element (domain vocabulary section 2.3) that is a bolt
/// group. Its one `connects` record (section 5.1) names exactly two distinct parts in order, the
/// main part first; the record lives with the group, so the parts are only read. It carries the
/// common base and the bolt properties; it has no body, material or derived geometry, and its
/// placement is the identity in this slice.
#[derive(Debug, Clone, PartialEq)]
pub struct CreateBolt {
    /// Identity of the new bolt group.
    pub new_id: ElementId,
    /// Explicit user label.
    pub name: String,
    /// The main part: a plate, beam or column.
    pub main_id: ElementId,
    /// The part bolted to it: a plate, beam or column.
    pub secondary_id: ElementId,
    /// The bolt properties.
    pub bolt: BoltSpec,
}

impl CreateBolt {
    /// Admits the request: the label (`DV-BASE-003`), two distinct parts (`DV-REL-006`,
    /// `DV-REL-007`), a group that is not one of its own parts, a finite diameter in
    /// `(0, BOLT_DIAMETER_CAP_MM]`, a count of 1 to [`MAX_BOLT_GROUP_SIZE`], a finite pitch in
    /// `(0, dimension cap]`, a finite origin within the coordinate cap and a finite unit
    /// direction. Whether the parts exist, their kinds and whether every bolt position lies on
    /// both parts are the engine's decisions.
    pub fn validate_arguments(&self) -> Result<(), CommandError> {
        if !label_is_valid(&self.name) {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "name",
                "label must be 1 to 256 bytes without control characters",
            )
            .with_rule("DV-BASE-003"));
        }
        if self.main_id == self.secondary_id {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "secondary_id",
                "a bolt group connects two distinct parts",
            )
            .with_rule("DV-REL-007"));
        }
        if self.new_id == self.main_id || self.new_id == self.secondary_id {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "new_id",
                "a bolt group cannot connect itself",
            )
            .with_rule("DV-REL-006"));
        }
        let bolt = &self.bolt;
        let scalars = [bolt.diameter_mm, bolt.pitch_mm];
        if scalars.iter().any(|v| !v.is_finite()) || bolt.origin_mm.iter().any(|v| !v.is_finite()) {
            return Err(CommandError::new(
                ErrorCode::NonFiniteNumber,
                "bolt",
                "bolt diameter, pitch or origin is not finite",
            )
            .with_rule("DV-ATTR-003"));
        }
        if bolt.direction_mm.iter().any(|v| !v.is_finite()) {
            return Err(CommandError::new(
                ErrorCode::NonFiniteNumber,
                "direction_mm",
                "direction is not finite",
            )
            .with_rule("DV-ATTR-003"));
        }
        if bolt.diameter_mm <= 0.0 || bolt.diameter_mm > BOLT_DIAMETER_CAP_MM {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "diameter_mm",
                "bolt diameter must be greater than 0 and at most 1000 mm",
            ));
        }
        if bolt.count == 0 {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "count",
                "a bolt group has at least one bolt",
            ));
        }
        if bolt.count > MAX_BOLT_GROUP_SIZE {
            return Err(CommandError::new(
                ErrorCode::LimitExceeded,
                "count",
                "a bolt group has more than 512 bolts",
            )
            .with_rule("DV-LIM-001"));
        }
        if bolt.pitch_mm <= 0.0 || bolt.pitch_mm > DIMENSION_CAP_MM {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "pitch_mm",
                "bolt pitch must be greater than 0 and at most the dimension cap",
            ));
        }
        if bolt.origin_mm.iter().any(|v| v.abs() > COORDINATE_CAP_MM) {
            return Err(CommandError::new(
                ErrorCode::LimitExceeded,
                "origin_mm",
                "origin component exceeds the coordinate cap",
            )
            .with_rule("DV-LIM-001"));
        }
        let squared = bolt.direction_mm.iter().map(|v| v * v).sum::<f64>();
        if (squared - 1.0).abs() > ORIENTATION_NORM_TOLERANCE {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "direction_mm",
                "direction must be a unit vector",
            ));
        }
        Ok(())
    }

    /// SHA-256 of a versioned, length-prefixed encoding of the validated request.
    pub fn content_fingerprint(&self) -> Result<ContentDigest, CommandError> {
        self.validate_arguments()?;
        let bad = || {
            CommandError::new(
                ErrorCode::NonFiniteNumber,
                "bolt",
                "a bolt property cannot be encoded",
            )
            .with_rule("DV-ATTR-003")
        };
        let mut bytes = Vec::with_capacity(160 + self.name.len());
        bytes.extend_from_slice(b"BeamCraft/A05/CreateBolt/v1\0");
        bytes.extend_from_slice(self.new_id.as_bytes());
        bytes.extend_from_slice(&(self.name.len() as u64).to_le_bytes());
        bytes.extend_from_slice(self.name.as_bytes());
        bytes.extend_from_slice(self.main_id.as_bytes());
        bytes.extend_from_slice(self.secondary_id.as_bytes());
        for v in [self.bolt.diameter_mm, self.bolt.pitch_mm] {
            bytes.extend_from_slice(&canonical_f64_bytes(v).map_err(|_| bad())?);
        }
        bytes.extend_from_slice(&(self.bolt.count as u64).to_le_bytes());
        for v in self
            .bolt
            .origin_mm
            .iter()
            .copied()
            .chain(self.bolt.direction_mm)
        {
            bytes.extend_from_slice(&canonical_f64_bytes(v).map_err(|_| bad())?);
        }
        Sha256::digest(&bytes).map_err(|_| {
            CommandError::new(ErrorCode::LimitExceeded, "content", "content is too large")
                .with_rule("DV-LIM-001")
        })
    }
}

/// The spacing pattern of an A14.3 bolt group (bolt amendment section 4): an explicit list of
/// distances, or a generator kept for editing and expanded to the authoritative list. The
/// pattern travels with the group, so a moved `point2` re-expands an `offset_end` pattern.
#[derive(Debug, Clone, PartialEq)]
pub enum BoltSpacing {
    /// The distances between neighbouring fasteners; authoritative as authored.
    Spacings(Vec<f64>),
    /// `count` fasteners at one equal pitch.
    Pitch {
        /// Fasteners in the group, 1 to [`MAX_BOLT_GROUP_SIZE`].
        count: usize,
        /// The one spacing in millimetres.
        pitch_mm: f64,
    },
    /// `count` fasteners equally spaced so the last lies `offset_end_mm` before `point2`.
    OffsetEnd {
        /// Fasteners in the group, 2 to [`MAX_BOLT_GROUP_SIZE`].
        count: usize,
        /// Distance from the last fastener to `point2` in millimetres.
        offset_end_mm: f64,
    },
}

/// The length choice of an A14.3 bolt group (bolt amendment section 4). `auto` picks the
/// smallest standard length that covers the grip, the far washers, the nut and the thread
/// protrusion, so every fastener of the group is identical.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BoltLength {
    /// Pick the smallest standard length that covers the joint.
    Auto,
    /// One exact value from the definition's list of standard lengths.
    Fixed(f64),
}

/// The authored inputs of an A14.3 bolt group (bolt amendment section 4): two points, a
/// reference plane with rotation, the position values, offsets and spacings over a pinned
/// fastener definition. The group is one straight row of identical fasteners; the bearing face
/// of the first lies at `point1 + on_plane * y + depth * z` and the shank runs along `+z`.
#[derive(Debug, Clone, PartialEq)]
pub struct BoltGroupInputs {
    /// Connected parts: 1 to [`MAX_RELATIONSHIP_TARGETS`] distinct plates, beams or columns,
    /// the main part first. Every part must be crossed by the axis of at least one fastener.
    pub parts: Vec<ElementId>,
    /// The pinned fastener definition the group places; `None` is a hole group, which cuts
    /// holes of its own diameter and places no hardware.
    pub fastener: Option<GroupFastener>,
    /// World start of the row in millimetres.
    pub point1_mm: [f64; 3],
    /// World end of the row; distinct from `point1_mm`.
    pub point2_mm: [f64; 3],
    /// Unit normal of the reference plane: its component perpendicular to the row is the shank
    /// axis at zero rotation; parallel to the row is refused.
    pub plane_normal_mm: [f64; 3],
    /// Rotation about the row in radians, turning the plane axes together.
    pub rotation_rad: f64,
    /// Offset of the whole group along the rotated plane axis `y`, in millimetres.
    pub on_plane_mm: f64,
    /// Offset of the whole group along the shank axis `z`, in millimetres.
    pub depth_mm: f64,
    /// Distance along the row from `point1` to the first fastener, in millimetres.
    pub offset_start_mm: f64,
    /// The spacings or the generator that expands to them.
    pub spacing: BoltSpacing,
    /// The distances between neighbouring rows across the row line (the group's `y`), in
    /// millimetres: empty is one row on the line; `n` values give `n + 1` rows centred on it.
    /// Every row repeats the fasteners along `x`.
    pub row_spacings_mm: Vec<f64>,
    /// Washer under the head; `None` takes the definition's preference.
    pub washer_under_head: Option<bool>,
    /// Washer under the nut; `None` takes the definition's preference.
    pub washer_under_nut: Option<bool>,
    /// The length choice, resolved once for the whole group.
    pub length: BoltLength,
    /// Whether the group cuts holes in the parts it passes through (bolt amendment section 5);
    /// `None` takes the definition's own `hole_mode`.
    pub hole_mode: Option<crate::model::fastener::HoleMode>,
    /// The clearance the generated holes use beyond the nominal diameter, in millimetres;
    /// `None` takes the definition's `hole_clearance_mm`. A hole group carries none.
    pub hole_clearance_mm: Option<f64>,
    /// The hole diameter of a hole group in millimetres (the width of a slotted hole); required
    /// without a fastener and refused with one, whose holes are `nominal + clearance`.
    pub hole_diameter_mm: Option<f64>,
    /// Total axial search length centred on the group plane. Absent means automatic.
    pub cut_depth_mm: Option<f64>,
    /// The shape of the generated holes: round, or slotted along or across the row.
    pub hole_type: crate::model::fastener::HoleType,
}

/// The fastener definition a bolt group pins: its content digest and the complete values the
/// digest names, re-admitted by the engine.
#[derive(Debug, Clone, PartialEq)]
pub struct GroupFastener {
    /// Content digest of the pinned definition.
    pub digest: ContentDigest,
    /// The complete definition the digest pins.
    pub spec: FastenerSpec,
}

impl BoltGroupInputs {
    /// The hole mode the group follows: `only` for a hole group, else the command's own
    /// setting or the definition's preference (bolt amendment section 5: `generate` is a
    /// bolt's or an anchor's default, `none` a screw's).
    pub fn resolved_hole_mode(&self) -> crate::model::fastener::HoleMode {
        use crate::model::fastener::{FastenerKind, HoleMode};
        match &self.fastener {
            None => HoleMode::Only,
            Some(fastener) => self.hole_mode.unwrap_or(match fastener.spec.kind {
                FastenerKind::Bolt | FastenerKind::Anchor => HoleMode::Generate,
                FastenerKind::Screw => HoleMode::None,
            }),
        }
    }

    /// The clearance the generated holes use beyond the nominal diameter: the group's own
    /// value, or the definition's; `None` for a hole group.
    pub fn resolved_hole_clearance_mm(&self) -> Option<f64> {
        self.fastener.as_ref().map(|fastener| {
            self.hole_clearance_mm
                .unwrap_or(fastener.spec.hole_clearance_mm)
        })
    }

    /// The diameter of the generated holes (the width of a slotted hole): `nominal +
    /// clearance` for a bolt group, the group's own diameter for a hole group. Admission
    /// guarantees the hole group's value; an unadmitted one reads as zero, which no hole
    /// generator accepts.
    pub fn resolved_hole_diameter_mm(&self) -> f64 {
        match (&self.fastener, self.resolved_hole_clearance_mm()) {
            (Some(fastener), Some(clearance)) => fastener.spec.nominal_diameter_mm + clearance,
            _ => self.hole_diameter_mm.unwrap_or(0.0),
        }
    }

    /// Admits the request: the definition re-admitted (`F04` codes), 1 to
    /// [`MAX_RELATIONSHIP_TARGETS`] distinct parts (one part is a group placed in a single part,
    /// as anchor or erection holes are), two distinct points within the coordinate
    /// cap, a finite unit plane normal, finite position values and spacings of up to
    /// [`MAX_BOLT_GROUP_SIZE`] fasteners, and a fixed length the definition lists. Whether the
    /// parts exist, are supported and are crossed, and which standard length `auto` picks, are
    /// the engine's decisions.
    pub fn validate_arguments(&self) -> Result<(), CommandError> {
        self.validate_hole()?;
        if self.parts.is_empty() || self.parts.len() > MAX_RELATIONSHIP_TARGETS {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "parts",
                "a bolt group holds 1 to 1024 parts",
            )
            .with_rule("DV-REL-004"));
        }
        for (index, part) in self.parts.iter().enumerate() {
            if self.parts.iter().skip(index + 1).any(|other| other == part) {
                return Err(CommandError::new(
                    ErrorCode::InvalidArgument,
                    "parts",
                    "a bolt group connects distinct parts",
                )
                .with_rule("DV-REL-007"));
            }
        }
        for (point, field) in [
            (&self.point1_mm, "point1_mm"),
            (&self.point2_mm, "point2_mm"),
        ] {
            if point.iter().any(|v| !v.is_finite()) {
                return Err(CommandError::new(
                    ErrorCode::NonFiniteNumber,
                    field,
                    "the point is not finite",
                )
                .with_rule("DV-ATTR-003"));
            }
            if point.iter().any(|v| v.abs() > COORDINATE_CAP_MM) {
                return Err(CommandError::new(
                    ErrorCode::LimitExceeded,
                    field,
                    "the point exceeds the coordinate cap",
                )
                .with_rule("DV-LIM-001"));
            }
        }
        let apart = self
            .point2_mm
            .iter()
            .zip(&self.point1_mm)
            .map(|(b, a)| {
                let d = b - a;
                d * d
            })
            .sum::<f64>();
        if apart < ABSOLUTE_FLOOR_MM * ABSOLUTE_FLOOR_MM {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "point2_mm",
                "the two points of the row are distinct",
            ));
        }
        if self.plane_normal_mm.iter().any(|v| !v.is_finite()) {
            return Err(CommandError::new(
                ErrorCode::NonFiniteNumber,
                "plane_normal_mm",
                "the plane normal is not finite",
            )
            .with_rule("DV-ATTR-003"));
        }
        let squared = self.plane_normal_mm.iter().map(|v| v * v).sum::<f64>();
        if (squared - 1.0).abs() > ORIENTATION_NORM_TOLERANCE {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "plane_normal_mm",
                "the plane normal must be a unit vector",
            ));
        }
        if !self.rotation_rad.is_finite() {
            return Err(CommandError::new(
                ErrorCode::NonFiniteNumber,
                "rotation_rad",
                "the rotation is not finite",
            )
            .with_rule("DV-ATTR-003"));
        }
        if self
            .cut_depth_mm
            .is_some_and(|v| !v.is_finite() || v <= 0.0 || v > DIMENSION_CAP_MM)
        {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "cut_depth_mm",
                "cut depth must be positive and within the dimension limit",
            ));
        }
        for (value, field) in [
            (&self.on_plane_mm, "on_plane_mm"),
            (&self.depth_mm, "depth_mm"),
        ] {
            if !value.is_finite() {
                return Err(CommandError::new(
                    ErrorCode::NonFiniteNumber,
                    field,
                    "the offset is not finite",
                )
                .with_rule("DV-ATTR-003"));
            }
            if value.abs() > DIMENSION_CAP_MM {
                return Err(CommandError::new(
                    ErrorCode::LimitExceeded,
                    field,
                    "the offset exceeds the dimension cap",
                )
                .with_rule("DV-LIM-001"));
            }
        }
        if !self.offset_start_mm.is_finite() {
            return Err(CommandError::new(
                ErrorCode::NonFiniteNumber,
                "offset_start_mm",
                "the offset is not finite",
            )
            .with_rule("DV-ATTR-003"));
        }
        if !(0.0..=DIMENSION_CAP_MM).contains(&self.offset_start_mm) {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "offset_start_mm",
                "the offset start is a distance from point1",
            ));
        }
        if self.row_spacings_mm.len() >= MAX_BOLT_GROUP_SIZE {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "row_spacings_mm",
                "the row spacings give 1 to 512 rows",
            ));
        }
        for spacing in &self.row_spacings_mm {
            if !spacing.is_finite() {
                return Err(CommandError::new(
                    ErrorCode::NonFiniteNumber,
                    "row_spacings_mm",
                    "a row spacing is not finite",
                )
                .with_rule("DV-ATTR-003"));
            }
            if *spacing <= 0.0 || *spacing > DIMENSION_CAP_MM {
                return Err(CommandError::new(
                    ErrorCode::InvalidArgument,
                    "row_spacings_mm",
                    "a row spacing is positive and within the dimension cap",
                ));
            }
        }
        let along = match &self.spacing {
            BoltSpacing::Spacings(spacings) => spacings.len().saturating_add(1),
            BoltSpacing::Pitch { count, .. } | BoltSpacing::OffsetEnd { count, .. } => *count,
        };
        if along.saturating_mul(self.row_spacings_mm.len().saturating_add(1)) > MAX_BOLT_GROUP_SIZE
        {
            return Err(CommandError::new(
                ErrorCode::LimitExceeded,
                "row_spacings_mm",
                "the rows times the fasteners per row exceed 512 fasteners",
            ));
        }
        match &self.spacing {
            BoltSpacing::Spacings(spacings) => {
                // An empty list is one fastener per row.
                if spacings.len() >= MAX_BOLT_GROUP_SIZE {
                    return Err(CommandError::new(
                        ErrorCode::InvalidArgument,
                        "spacings_mm",
                        "the spacings give 1 to 512 fasteners",
                    ));
                }
                for spacing in spacings {
                    if !spacing.is_finite() {
                        return Err(CommandError::new(
                            ErrorCode::NonFiniteNumber,
                            "spacings_mm",
                            "a spacing is not finite",
                        )
                        .with_rule("DV-ATTR-003"));
                    }
                    if *spacing <= 0.0 || *spacing > DIMENSION_CAP_MM {
                        return Err(CommandError::new(
                            ErrorCode::InvalidArgument,
                            "spacings_mm",
                            "a spacing is positive and within the dimension cap",
                        ));
                    }
                }
            }
            BoltSpacing::Pitch { count, pitch_mm } => {
                if *count == 0 || *count > MAX_BOLT_GROUP_SIZE {
                    return Err(CommandError::new(
                        ErrorCode::InvalidArgument,
                        "count",
                        "the group has 1 to 512 fasteners",
                    ));
                }
                if !pitch_mm.is_finite() {
                    return Err(CommandError::new(
                        ErrorCode::NonFiniteNumber,
                        "pitch_mm",
                        "the pitch is not finite",
                    )
                    .with_rule("DV-ATTR-003"));
                }
                if *pitch_mm <= 0.0 || *pitch_mm > DIMENSION_CAP_MM {
                    return Err(CommandError::new(
                        ErrorCode::InvalidArgument,
                        "pitch_mm",
                        "the pitch is positive and within the dimension cap",
                    ));
                }
            }
            BoltSpacing::OffsetEnd {
                count,
                offset_end_mm,
            } => {
                if *count < 2 || *count > MAX_BOLT_GROUP_SIZE {
                    return Err(CommandError::new(
                        ErrorCode::InvalidArgument,
                        "count",
                        "an offset-end pattern has 2 to 512 fasteners",
                    ));
                }
                if !offset_end_mm.is_finite() {
                    return Err(CommandError::new(
                        ErrorCode::NonFiniteNumber,
                        "offset_end_mm",
                        "the offset end is not finite",
                    )
                    .with_rule("DV-ATTR-003"));
                }
                if *offset_end_mm < 0.0 || *offset_end_mm > DIMENSION_CAP_MM {
                    return Err(CommandError::new(
                        ErrorCode::InvalidArgument,
                        "offset_end_mm",
                        "the offset end is a distance from point2",
                    ));
                }
            }
        }
        if let (BoltLength::Fixed(length), Some(fastener)) = (self.length, &self.fastener) {
            if !length.is_finite() {
                return Err(CommandError::new(
                    ErrorCode::NonFiniteNumber,
                    "length_mm",
                    "the fixed length is not finite",
                )
                .with_rule("DV-ATTR-003"));
            }
            if !fastener.spec.lengths_mm.contains(&length) {
                return Err(CommandError::new(
                    ErrorCode::InvalidArgument,
                    "length_mm",
                    "the fixed length is one of the definition's standard lengths",
                ));
            }
        }
        // An anchor's embedment is a design input: the shortest rod that passes the plate
        // would hold nothing, so an anchor never takes `auto`.
        if let (BoltLength::Auto, Some(fastener)) = (self.length, &self.fastener)
            && fastener.spec.kind == crate::model::fastener::FastenerKind::Anchor
        {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "length_mm",
                "an anchor takes a fixed length: its embedment is not derived from the parts it \
                 crosses",
            ));
        }
        if let Some(clearance) = self.hole_clearance_mm {
            if !clearance.is_finite() {
                return Err(CommandError::new(
                    ErrorCode::NonFiniteNumber,
                    "hole_clearance_mm",
                    "value is not finite",
                ));
            }
            if !(0.0..=DIMENSION_CAP_MM).contains(&clearance) {
                return Err(CommandError::new(
                    ErrorCode::InvalidArgument,
                    "hole_clearance_mm",
                    "hole clearance is negative or above the dimension cap",
                ));
            }
        }
        Ok(())
    }

    /// Admits what the group pins and the hole it cuts (bolt amendment section 5): a bolt group
    /// re-admits its definition and takes no hole diameter of its own and no `only` mode; a
    /// hole group (no fastener) takes `only` or no mode, a positive hole diameter within the
    /// dimension cap, and no washer, fixed length or clearance. A slotted hole needs generated
    /// holes and a finite length longer than the hole diameter, within the dimension cap.
    fn validate_hole(&self) -> Result<(), CommandError> {
        use crate::model::fastener::{HoleMode, HoleType};
        let refuse = |field, message| {
            Err(CommandError::new(
                ErrorCode::InvalidArgument,
                field,
                message,
            ))
        };
        match &self.fastener {
            Some(fastener) => {
                fastener.spec.validate()?;
                if self.hole_mode == Some(HoleMode::Only) {
                    return refuse(
                        "hole_mode",
                        "only is the mode of a hole group, which names no fastener",
                    );
                }
                if self.hole_diameter_mm.is_some() {
                    return refuse(
                        "hole_diameter_mm",
                        "a bolt group's hole is the nominal diameter plus the clearance",
                    );
                }
            }
            None => {
                if !matches!(self.hole_mode, None | Some(HoleMode::Only)) {
                    return refuse(
                        "hole_mode",
                        "a group without a fastener is a hole group; its mode is only",
                    );
                }
                if self.washer_under_head == Some(true) || self.washer_under_nut == Some(true) {
                    return refuse("washer_under_head", "a hole group places no washer");
                }
                if matches!(self.length, BoltLength::Fixed(_)) {
                    return refuse("length_mm", "a hole group has no fastener length");
                }
                if self.hole_clearance_mm.is_some() {
                    return refuse(
                        "hole_clearance_mm",
                        "a hole group gives its hole diameter, not a clearance",
                    );
                }
                let Some(diameter) = self.hole_diameter_mm else {
                    return refuse("hole_diameter_mm", "a hole group needs a hole diameter");
                };
                if !diameter.is_finite() {
                    return Err(CommandError::new(
                        ErrorCode::NonFiniteNumber,
                        "hole_diameter_mm",
                        "value is not finite",
                    )
                    .with_rule("DV-ATTR-003"));
                }
                if !(ABSOLUTE_FLOOR_MM..=DIMENSION_CAP_MM).contains(&diameter) {
                    return refuse(
                        "hole_diameter_mm",
                        "the hole diameter is positive and within the dimension cap",
                    );
                }
            }
        }
        if let HoleType::Slotted { length_mm, .. } = self.hole_type {
            if self.resolved_hole_mode() == HoleMode::None {
                return refuse("hole_type", "a slotted hole needs generated holes");
            }
            if !length_mm.is_finite() {
                return Err(CommandError::new(
                    ErrorCode::NonFiniteNumber,
                    "slot_length_mm",
                    "value is not finite",
                )
                .with_rule("DV-ATTR-003"));
            }
            if length_mm <= self.resolved_hole_diameter_mm() + ABSOLUTE_FLOOR_MM
                || length_mm > DIMENSION_CAP_MM
            {
                return refuse(
                    "slot_length_mm",
                    "the slot is longer than the hole diameter and within the dimension cap",
                );
            }
        }
        Ok(())
    }

    /// SHA-256 of a versioned, length-prefixed encoding of the validated request. The definition
    /// travels by its digest: content-addressed pinning makes equal digests equal definitions.
    pub fn content_fingerprint(&self) -> Result<ContentDigest, CommandError> {
        self.validate_arguments()?;
        let bad = || {
            CommandError::new(
                ErrorCode::NonFiniteNumber,
                "placement",
                "a placement value cannot be encoded",
            )
            .with_rule("DV-ATTR-003")
        };
        let mut bytes = Vec::with_capacity(320 + 32 * self.parts.len());
        bytes.extend_from_slice(b"BeamCraft/A14/BoltGroupInputs/v3\0");
        bytes.extend_from_slice(&(self.parts.len() as u64).to_le_bytes());
        for part in &self.parts {
            bytes.extend_from_slice(part.as_bytes());
        }
        match &self.fastener {
            Some(fastener) => {
                bytes.push(1);
                bytes.extend_from_slice(fastener.digest.as_bytes());
            }
            None => bytes.push(0),
        }
        for point in [self.point1_mm, self.point2_mm, self.plane_normal_mm] {
            for v in point {
                bytes.extend_from_slice(&canonical_f64_bytes(v).map_err(|_| bad())?);
            }
        }
        for v in [
            self.rotation_rad,
            self.on_plane_mm,
            self.depth_mm,
            self.offset_start_mm,
        ] {
            bytes.extend_from_slice(&canonical_f64_bytes(v).map_err(|_| bad())?);
        }
        match &self.spacing {
            BoltSpacing::Spacings(spacings) => {
                bytes.extend_from_slice(&[0]);
                bytes.extend_from_slice(&(spacings.len() as u64).to_le_bytes());
                for spacing in spacings {
                    bytes.extend_from_slice(&canonical_f64_bytes(*spacing).map_err(|_| bad())?);
                }
            }
            BoltSpacing::Pitch { count, pitch_mm } => {
                bytes.extend_from_slice(&[1]);
                bytes.extend_from_slice(&(*count as u64).to_le_bytes());
                bytes.extend_from_slice(&canonical_f64_bytes(*pitch_mm).map_err(|_| bad())?);
            }
            BoltSpacing::OffsetEnd {
                count,
                offset_end_mm,
            } => {
                bytes.extend_from_slice(&[2]);
                bytes.extend_from_slice(&(*count as u64).to_le_bytes());
                bytes.extend_from_slice(&canonical_f64_bytes(*offset_end_mm).map_err(|_| bad())?);
            }
        }
        for washer in [self.washer_under_head, self.washer_under_nut] {
            bytes.extend_from_slice(&[match washer {
                None => 0,
                Some(false) => 1,
                Some(true) => 2,
            }]);
        }
        match self.length {
            BoltLength::Auto => bytes.extend_from_slice(&[0]),
            BoltLength::Fixed(length) => {
                bytes.extend_from_slice(&[1]);
                bytes.extend_from_slice(&canonical_f64_bytes(length).map_err(|_| bad())?);
            }
        }
        bytes.extend_from_slice(&[match self.hole_mode {
            None => 0,
            Some(mode) => 1 + mode as u8,
        }]);
        match self.hole_clearance_mm {
            None => bytes.extend_from_slice(&[0]),
            Some(clearance) => {
                bytes.extend_from_slice(&[1]);
                bytes.extend_from_slice(&canonical_f64_bytes(clearance).map_err(|_| bad())?);
            }
        }
        bytes.extend_from_slice(&(self.row_spacings_mm.len() as u64).to_le_bytes());
        for spacing in &self.row_spacings_mm {
            bytes.extend_from_slice(&canonical_f64_bytes(*spacing).map_err(|_| bad())?);
        }
        if let Some(depth) = self.cut_depth_mm {
            bytes.extend_from_slice(b"cut-depth");
            bytes.extend_from_slice(&canonical_f64_bytes(depth).map_err(|_| bad())?);
        }
        match self.hole_diameter_mm {
            None => bytes.push(0),
            Some(diameter) => {
                bytes.push(1);
                bytes.extend_from_slice(&canonical_f64_bytes(diameter).map_err(|_| bad())?);
            }
        }
        match self.hole_type {
            crate::model::fastener::HoleType::Round => bytes.push(0),
            crate::model::fastener::HoleType::Slotted { length_mm, axis } => {
                bytes.push(1 + axis as u8);
                bytes.extend_from_slice(&canonical_f64_bytes(length_mm).map_err(|_| bad())?);
            }
        }
        Sha256::digest(&bytes).map_err(|_| {
            CommandError::new(ErrorCode::LimitExceeded, "content", "content is too large")
                .with_rule("DV-LIM-001")
        })
    }
}

/// A14.3 `CreateBoltGroup`: a new `connection` element that places one row of identical
/// fasteners of a pinned definition, or the holes of a hole group, in 1 to 1024 parts (bolt amendment section 6). With
/// `hole_mode = generate` the group also writes one through-hole operation record per crossing
/// fastener on every connected plate (A14.4); members refuse until the G14 contract lands.
#[derive(Debug, Clone, PartialEq)]
pub struct CreateBoltGroup {
    /// Identity of the new bolt group.
    pub new_id: ElementId,
    /// Explicit user label.
    pub name: String,
    /// The complete placement inputs.
    pub inputs: BoltGroupInputs,
}

impl CreateBoltGroup {
    /// Admits the request: the label (`DV-BASE-003`), the inputs and a group that is not one of
    /// its own parts (`DV-REL-006`).
    pub fn validate_arguments(&self) -> Result<(), CommandError> {
        if !label_is_valid(&self.name) {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "name",
                "label must be 1 to 256 bytes without control characters",
            )
            .with_rule("DV-BASE-003"));
        }
        self.inputs.validate_arguments()?;
        if self.inputs.parts.contains(&self.new_id) {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "new_id",
                "a bolt group cannot connect itself",
            )
            .with_rule("DV-REL-006"));
        }
        Ok(())
    }

    /// SHA-256 of a versioned, length-prefixed encoding of the validated request.
    pub fn content_fingerprint(&self) -> Result<ContentDigest, CommandError> {
        self.validate_arguments()?;
        let mut bytes = Vec::with_capacity(96 + self.name.len());
        bytes.extend_from_slice(b"BeamCraft/A14/CreateBoltGroup/v1\0");
        bytes.extend_from_slice(self.new_id.as_bytes());
        bytes.extend_from_slice(&(self.name.len() as u64).to_le_bytes());
        bytes.extend_from_slice(self.name.as_bytes());
        bytes.extend_from_slice(self.inputs.content_fingerprint()?.as_bytes());
        Sha256::digest(&bytes).map_err(|_| {
            CommandError::new(ErrorCode::LimitExceeded, "content", "content is too large")
                .with_rule("DV-LIM-001")
        })
    }
}

/// A14.3 `UpdateBoltGroup`: one atomic edit of an existing group (bolt amendment section 6).
/// The caller sends the complete new inputs — an edit of one value sends the others unchanged,
/// and a `repin` sends the digest and definition of the current library entry. A stored A05
/// group is upgraded by supplying the placement inputs and a fastener. A rename travels with
/// the edit; `None` keeps the stored label.
#[derive(Debug, Clone, PartialEq)]
pub struct UpdateBoltGroup {
    /// Identity of the edited group.
    pub target_id: ElementId,
    /// A new label (`DV-BASE-003`); `None` keeps the stored one.
    pub name: Option<String>,
    /// The complete new placement inputs.
    pub inputs: BoltGroupInputs,
}

impl UpdateBoltGroup {
    /// Admits the request: the label (`DV-BASE-003`), the inputs and a group that is not one of
    /// its own parts (`DV-REL-006`).
    pub fn validate_arguments(&self) -> Result<(), CommandError> {
        if let Some(name) = &self.name
            && !label_is_valid(name)
        {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "name",
                "label must be 1 to 256 bytes without control characters",
            )
            .with_rule("DV-BASE-003"));
        }
        self.inputs.validate_arguments()?;
        if self.inputs.parts.contains(&self.target_id) {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "target_id",
                "a bolt group cannot connect itself",
            )
            .with_rule("DV-REL-006"));
        }
        Ok(())
    }

    /// SHA-256 of a versioned, length-prefixed encoding of the validated request.
    pub fn content_fingerprint(&self) -> Result<ContentDigest, CommandError> {
        self.validate_arguments()?;
        let mut bytes = Vec::with_capacity(96 + self.name.as_ref().map_or(0, |n| n.len()));
        bytes.extend_from_slice(b"BeamCraft/A14/UpdateBoltGroup/v2\0");
        bytes.extend_from_slice(self.target_id.as_bytes());
        match &self.name {
            Some(name) => {
                bytes.push(1);
                bytes.extend_from_slice(&(name.len() as u64).to_le_bytes());
                bytes.extend_from_slice(name.as_bytes());
            }
            None => bytes.push(0),
        }
        bytes.extend_from_slice(self.inputs.content_fingerprint()?.as_bytes());
        Sha256::digest(&bytes).map_err(|_| {
            CommandError::new(ErrorCode::LimitExceeded, "content", "content is too large")
                .with_rule("DV-LIM-001")
        })
    }
}

/// T03: a relative rotation of the whole element about a world axis through `pivot_mm` by
/// `angle_rad`, composed with the element's current placement. The local shape is untouched: the
/// rotation is absorbed by the placement alone, so a retried command recomputes the same absolute
/// placement from the head state.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ElementRotate {
    /// A point on the rotation axis, in world millimetres.
    pub pivot_mm: [f64; 3],
    /// Direction of the rotation axis; need not be unit or axis-aligned, must be nonzero.
    pub axis: [f64; 3],
    /// Rotation angle in radians, right-handed about `axis`.
    pub angle_rad: f64,
}

impl ElementRotate {
    /// Admits the request: finite numbers (`NON_FINITE_NUMBER`), a nonzero axis
    /// (`INVALID_ARGUMENT`) and an angle within `TAU` (`LIMIT_EXCEEDED`). Whether the rotated
    /// placement stays in range is the engine's decision.
    pub fn validate(&self) -> Result<(), CommandError> {
        if self
            .pivot_mm
            .iter()
            .chain(self.axis.iter())
            .any(|v| !v.is_finite())
            || !self.angle_rad.is_finite()
        {
            return Err(CommandError::new(
                ErrorCode::NonFiniteNumber,
                "rotate",
                "value is not finite",
            )
            .with_rule("DV-ATTR-003"));
        }
        if self.axis.iter().all(|v| *v == 0.0) {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "rotate",
                "the rotation axis is the zero vector",
            ));
        }
        if self.angle_rad.abs() > ROLL_CAP_RAD {
            return Err(CommandError::new(
                ErrorCode::LimitExceeded,
                "rotate",
                "the angle exceeds the rotation cap",
            )
            .with_rule("DV-LIM-001"));
        }
        Ok(())
    }
}

/// T03: a relative mirror of the whole element about the world plane through `point_mm` with
/// unit-independent `normal`. The engine re-encodes the element through a symmetry of its local
/// body, so the mirrored part is the same authored shape at a mirrored placement.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ElementMirror {
    /// A point on the mirror plane, in world millimetres.
    pub point_mm: [f64; 3],
    /// Normal of the mirror plane; need not be unit, must be nonzero.
    pub normal: [f64; 3],
}

impl ElementMirror {
    /// Admits the request: finite numbers (`NON_FINITE_NUMBER`) and a nonzero normal
    /// (`INVALID_ARGUMENT`).
    pub fn validate(&self) -> Result<(), CommandError> {
        if self
            .point_mm
            .iter()
            .chain(self.normal.iter())
            .any(|v| !v.is_finite())
        {
            return Err(CommandError::new(
                ErrorCode::NonFiniteNumber,
                "mirror",
                "value is not finite",
            )
            .with_rule("DV-ATTR-003"));
        }
        if self.normal.iter().all(|v| *v == 0.0) {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "mirror",
                "the mirror normal is the zero vector",
            ));
        }
        Ok(())
    }
}

/// The plate half of an [`ElementPatch`]: the fields only a plate owns. A member
/// target refuses every field of it (`UNSUPPORTED_PROPERTY`), field by field with the
/// standing messages.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PlatePatch {
    /// Complete replacement of a plate's sparse corner treatment list; empty clears it.
    pub corners: Option<Vec<PlateCorner>>,
    /// Complete replacement of a plate's authored contour (A12.3): every point, in order.
    /// Whether the new contour is a valid plate shape is the engine's decision; the patch
    /// carries it whole, like a creation.
    pub contour_points_mm: Option<Vec<[f64; 3]>>,
    /// New plate thickness in millimetres.
    pub thickness_mm: Option<f64>,
    /// New thickness side (A12.1); `Some` names the side to lay the thickness off from the
    /// contour plane. A plate always has a side (absent means `top`), so there is no clearing.
    pub thickness_side: Option<PlateSide>,
}

impl PlatePatch {
    /// Whether no plate field is named: the patch leaves a plate's own fields alone.
    pub const fn is_empty(&self) -> bool {
        self.corners.is_none()
            && self.contour_points_mm.is_none()
            && self.thickness_mm.is_none()
            && self.thickness_side.is_none()
    }

    /// Whether a named plate field is a shape input, so the body is rebuilt.
    pub const fn changes_shape(&self) -> bool {
        self.corners.is_some()
            || self.contour_points_mm.is_some()
            || self.thickness_mm.is_some()
            || self.thickness_side.is_some()
    }

    /// Admits the corner treatments: at most [`CONTOUR_POINT_CAP`] of them, each valid, no
    /// duplicate or out-of-range vertex (`LIMIT_EXCEEDED`, `INVALID_ARGUMENT`).
    pub(crate) fn validate_corners(&self) -> Result<(), CommandError> {
        let Some(corners) = &self.corners else {
            return Ok(());
        };
        if corners.len() > CONTOUR_POINT_CAP {
            return Err(CommandError::new(
                ErrorCode::LimitExceeded,
                "corner",
                "too many corner treatments",
            ));
        }
        let mut seen = Vec::new();
        for corner in corners {
            corner.validate()?;
            if corner.vertex >= CONTOUR_POINT_CAP || seen.contains(&corner.vertex) {
                return Err(CommandError::new(
                    ErrorCode::InvalidArgument,
                    "corner",
                    "duplicate or out-of-range corner vertex",
                ));
            }
            seen.push(corner.vertex);
        }
        Ok(())
    }

    /// Admits the contour: at least [`MIN_CONTOUR_POINTS`] and at most
    /// [`CONTOUR_POINT_CAP`] points, all finite and within the coordinate cap.
    pub(crate) fn validate_contour(&self) -> Result<(), CommandError> {
        let Some(points) = &self.contour_points_mm else {
            return Ok(());
        };
        let count = points.len();
        if count > CONTOUR_POINT_CAP {
            return Err(CommandError::new(
                ErrorCode::LimitExceeded,
                "contour_points_mm",
                "contour has more than 1024 points",
            )
            .with_rule("DV-LIM-001"));
        }
        if count < MIN_CONTOUR_POINTS {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "contour_points_mm",
                "contour needs at least 3 points",
            ));
        }
        if points.iter().flatten().any(|v| !v.is_finite()) {
            return Err(CommandError::new(
                ErrorCode::NonFiniteNumber,
                "contour_points_mm",
                "value is not finite",
            )
            .with_rule("DV-ATTR-003"));
        }
        if points.iter().flatten().any(|v| v.abs() > COORDINATE_CAP_MM) {
            return Err(CommandError::new(
                ErrorCode::LimitExceeded,
                "contour_points_mm",
                "coordinate exceeds the coordinate cap",
            )
            .with_rule("DV-LIM-001"));
        }
        Ok(())
    }

    /// Admits the thickness: finite (`NON_FINITE_NUMBER`) and at most 1,000,000 mm
    /// (`LIMIT_EXCEEDED`).
    pub(crate) fn validate_thickness(&self) -> Result<(), CommandError> {
        let Some(t) = self.thickness_mm else {
            return Ok(());
        };
        if !t.is_finite() {
            return Err(CommandError::new(
                ErrorCode::NonFiniteNumber,
                "thickness_mm",
                "value is not finite",
            )
            .with_rule("DV-ATTR-003"));
        }
        if t > DIMENSION_CAP_MM {
            return Err(CommandError::new(
                ErrorCode::LimitExceeded,
                "thickness_mm",
                "thickness exceeds the dimension cap",
            )
            .with_rule("DV-LIM-001"));
        }
        Ok(())
    }
}

/// The member half of an [`ElementPatch`]: the fields only a member owns. A plate target
/// refuses every field of it (`UNSUPPORTED_PROPERTY`), field by field with the standing
/// messages.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MemberPatch {
    /// The complete replacement of a member's path points, two for a straight member and at
    /// least three for a polybeam. The whole path is replaced; there is no per-point setter.
    pub axis_points_mm: Option<Vec<[f64; 3]>>,
    /// A member's new pinned profile definition (replaces the standing one; the body is
    /// rebuilt from it). Whether the digest names a profile definition is the engine's
    /// decision.
    pub profile: Option<ContentDigest>,
    /// A straight member's new roll about its axis in radians (replaces the standing one).
    /// A polybeam carries no roll, so naming it there is `UNSUPPORTED_PROPERTY`.
    pub roll_rad: Option<f64>,
    /// A straight member's new section position about its axis (P14), replacing the standing
    /// one whole: across the width, through the height, their offsets and the end offsets. The
    /// centred default clears the opinion. A polybeam carries none (`UNSUPPORTED_PROPERTY`).
    pub section_placement: Option<SectionPlacement>,
}

impl MemberPatch {
    /// Whether no member field is named: the patch leaves a member's own fields alone.
    pub const fn is_empty(&self) -> bool {
        self.axis_points_mm.is_none()
            && self.profile.is_none()
            && self.roll_rad.is_none()
            && self.section_placement.is_none()
    }

    /// Whether a named member field is a shape input, so the body is rebuilt.
    pub const fn changes_shape(&self) -> bool {
        self.axis_points_mm.is_some()
            || self.profile.is_some()
            || self.roll_rad.is_some()
            || self.section_placement.is_some()
    }

    /// Admits the position fields with the rules a new member's have: a finite roll within
    /// 2 pi, finite section offsets within the dimension cap.
    pub(crate) fn validate_position(&self) -> Result<(), CommandError> {
        if let Some(roll) = self.roll_rad {
            if !roll.is_finite() {
                return Err(CommandError::new(
                    ErrorCode::NonFiniteNumber,
                    "roll_rad",
                    "value is not finite",
                )
                .with_rule("DV-ATTR-003"));
            }
            if roll.abs() > ROLL_CAP_RAD {
                return Err(CommandError::new(
                    ErrorCode::LimitExceeded,
                    "roll_rad",
                    "roll exceeds 2 pi",
                )
                .with_rule("DV-LIM-001"));
            }
        }
        if let Some(placement) = &self.section_placement {
            let offsets = [
                placement.plane_offset_mm,
                placement.depth_offset_mm,
                placement.start_offset_mm,
                placement.end_offset_mm,
            ];
            if offsets.iter().any(|v| !v.is_finite()) {
                return Err(CommandError::new(
                    ErrorCode::NonFiniteNumber,
                    "section_placement",
                    "value is not finite",
                )
                .with_rule("DV-ATTR-003"));
            }
            if offsets.iter().any(|v| v.abs() > DIMENSION_CAP_MM) {
                return Err(CommandError::new(
                    ErrorCode::LimitExceeded,
                    "section_placement",
                    "offset exceeds the dimension cap",
                )
                .with_rule("DV-LIM-001"));
            }
        }
        Ok(())
    }

    /// Admits the path: at most [`MAX_MEMBER_PATH_POINTS`] points, all finite and within the
    /// coordinate cap.
    pub(crate) fn validate_path(&self) -> Result<(), CommandError> {
        let Some(points) = &self.axis_points_mm else {
            return Ok(());
        };
        if points.len() > MAX_MEMBER_PATH_POINTS {
            return Err(CommandError::new(
                ErrorCode::LimitExceeded,
                "axis_points_mm",
                "path has more than 1024 points",
            )
            .with_rule("DV-LIM-001"));
        }
        if points.iter().flatten().any(|v| !v.is_finite()) {
            return Err(CommandError::new(
                ErrorCode::NonFiniteNumber,
                "axis_points_mm",
                "value is not finite",
            )
            .with_rule("DV-ATTR-003"));
        }
        if points.iter().flatten().any(|v| v.abs() > COORDINATE_CAP_MM) {
            return Err(CommandError::new(
                ErrorCode::LimitExceeded,
                "axis_points_mm",
                "coordinate exceeds the coordinate cap",
            )
            .with_rule("DV-LIM-001"));
        }
        Ok(())
    }
}

/// A typed patch of supported authored fields (F04 section 7 `UpdateElement`). A field that is
/// `None` is left unchanged. `material` distinguishes no change (`None`), clearing the reference
/// (`Some(None)`) and pinning a definition (`Some(Some(digest))`). There is no raw USD setter.
///
/// The patch is split by element kind: the generic fields every kind shares stand on the
/// patch, and each kind's own fields live in its [`PlatePatch`] or [`MemberPatch`] half. A half
/// is carried whole and unnamed fields default, so a request mixes kinds only when it names
/// fields of both halves — the engine refuses the wrong half on the target. The bytes of the
/// content fingerprint are pinned per field and unchanged by the split.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ElementPatch {
    /// New label.
    pub name: Option<String>,
    /// New authored integer part class (P15).
    pub class: Option<i32>,
    /// New material reference, or its explicit removal.
    pub material: Option<Option<ContentDigest>>,
    /// New placement translation in millimetres, absolute; the rotation is kept (a move).
    pub translation_mm: Option<[f64; 3]>,
    /// New placement rotation, absolute. Replaces the stored quaternion (the identity resets a
    /// part to the unrotated pose); the translation is kept. The quaternion follows the `Placement` rules and is validated.
    pub orientation_xyzw: Option<[f64; 4]>,
    /// D2: new level assignment of a plate, beam or column, or its explicit removal
    /// (`Some(None)`). Whether the level exists is the engine's decision.
    pub level: Option<Option<ElementId>>,
    /// T03: rotate the element about a world axis, relative to its current placement. Mutually
    /// exclusive with `translation_mm`, `orientation_xyzw` and `mirror`.
    pub rotate: Option<ElementRotate>,
    /// T03: mirror the element about a world plane, relative to its current state. Mutually
    /// exclusive with `translation_mm`, `orientation_xyzw` and `rotate`.
    pub mirror: Option<ElementMirror>,
    /// T03: translate the element by this world offset, relative to its current placement (the
    /// two-point move form is its `to - from`). Mutually exclusive with `translation_mm`,
    /// `rotate` and `mirror`.
    pub move_mm: Option<[f64; 3]>,
    /// The plate's own fields; empty for a patch that leaves them alone.
    pub plate: PlatePatch,
    /// The member's own fields; empty for a patch that leaves them alone.
    pub member: MemberPatch,
}

impl ElementPatch {
    /// The member profile the patch pins, if any; a plate has none.
    pub const fn pinned_profile(&self) -> Option<ContentDigest> {
        self.member.profile
    }
}

/// F04 section 7 `UpdateElement`: the target element and a typed patch.
#[derive(Debug, Clone, PartialEq)]
pub struct UpdateElement {
    /// The element to change.
    pub target_id: ElementId,
    /// The patch.
    pub patch: ElementPatch,
}

impl UpdateElement {
    /// Admits the patch: it must change something, the label follows the F04 rule, the
    /// thickness is finite (`NON_FINITE_NUMBER`) and at most 1,000,000 mm (`LIMIT_EXCEEDED`), and
    /// the translation is finite and within the coordinate cap. That a field applies to the
    /// target's kind and the geometry are the engine's decisions.
    pub fn validate_arguments(&self) -> Result<(), CommandError> {
        let patch = &self.patch;
        patch.member.validate_position()?;
        patch.plate.validate_corners()?;
        patch.plate.validate_contour()?;
        if patch.plate.is_empty()
            && patch.member.is_empty()
            && patch.class.is_none()
            && patch.name.is_none()
            && patch.material.is_none()
            && patch.translation_mm.is_none()
            && patch.orientation_xyzw.is_none()
            && patch.level.is_none()
            && patch.rotate.is_none()
            && patch.mirror.is_none()
            && patch.move_mm.is_none()
        {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "changes",
                "the patch changes nothing",
            ));
        }
        // A relative transform composes with the current placement, so naming an absolute
        // placement field in the same patch would be ambiguous.
        if patch.rotate.is_some() || patch.mirror.is_some() || patch.move_mm.is_some() {
            if patch.translation_mm.is_some() || patch.orientation_xyzw.is_some() {
                return Err(CommandError::new(
                    ErrorCode::InvalidArgument,
                    "changes",
                    "a relative transform takes no absolute placement fields",
                ));
            }
            let named = patch.rotate.is_some() as u8
                + patch.mirror.is_some() as u8
                + patch.move_mm.is_some() as u8;
            if named > 1 {
                return Err(CommandError::new(
                    ErrorCode::InvalidArgument,
                    "changes",
                    "relative transforms are separate patches; compose them with two updates",
                ));
            }
            if let Some(rotate) = &patch.rotate {
                rotate.validate()?;
            }
            if let Some(mirror) = &patch.mirror {
                mirror.validate()?;
            }
            if let Some(move_mm) = patch.move_mm
                && move_mm.iter().any(|v| !v.is_finite())
            {
                return Err(CommandError::new(
                    ErrorCode::NonFiniteNumber,
                    "move_mm",
                    "value is not finite",
                )
                .with_rule("DV-ATTR-003"));
            }
            // A mirror re-encodes the member through its path symmetry: replacing the path in
            // the same patch would mirror through one path and re-encode through another.
            if patch.mirror.is_some() && patch.member.axis_points_mm.is_some() {
                return Err(CommandError::new(
                    ErrorCode::InvalidArgument,
                    "changes",
                    "a mirror takes no path replacement in the same patch",
                ));
            }
        }
        if let Some(translation) = patch.translation_mm {
            if translation.iter().any(|v| !v.is_finite()) {
                return Err(CommandError::new(
                    ErrorCode::NonFiniteNumber,
                    "translation_mm",
                    "value is not finite",
                )
                .with_rule("DV-ATTR-003"));
            }
            if translation.iter().any(|v| v.abs() > COORDINATE_CAP_MM) {
                return Err(CommandError::new(
                    ErrorCode::LimitExceeded,
                    "translation_mm",
                    "translation component exceeds the coordinate cap",
                )
                .with_rule("DV-LIM-001"));
            }
        }
        if let Some(xyzw) = patch.orientation_xyzw {
            Placement::validate_orientation(xyzw)?;
        }
        if patch.name.as_deref().is_some_and(|n| !label_is_valid(n)) {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "name",
                "label must be 1 to 256 bytes without control characters",
            )
            .with_rule("DV-BASE-003"));
        }
        patch.plate.validate_thickness()?;
        patch.member.validate_path()?;
        Ok(())
    }

    /// SHA-256 of a versioned, length-prefixed encoding of the validated request.
    pub fn content_fingerprint(&self) -> Result<ContentDigest, CommandError> {
        self.validate_arguments()?;
        let mut bytes = Vec::with_capacity(128);
        bytes.extend_from_slice(b"BeamCraft/P04/UpdateElement/v2\0");
        bytes.extend_from_slice(self.target_id.as_bytes());
        match &self.patch.name {
            Some(name) => {
                bytes.push(1);
                bytes.extend_from_slice(&(name.len() as u64).to_le_bytes());
                bytes.extend_from_slice(name.as_bytes());
            }
            None => bytes.push(0),
        }
        match self.patch.class {
            Some(class) => {
                bytes.push(1);
                bytes.extend_from_slice(&class.to_le_bytes());
            }
            None => bytes.push(0),
        }
        match &self.patch.material {
            None => bytes.push(0),
            Some(None) => bytes.push(1),
            Some(Some(digest)) => {
                bytes.push(2);
                bytes.extend_from_slice(digest.as_bytes());
            }
        }
        match self.patch.plate.thickness_mm {
            Some(t) => {
                bytes.push(1);
                bytes.extend_from_slice(&canonical_f64_bytes(t).map_err(|_| {
                    CommandError::new(
                        ErrorCode::NonFiniteNumber,
                        "thickness_mm",
                        "value cannot be encoded",
                    )
                    .with_rule("DV-ATTR-003")
                })?);
            }
            None => bytes.push(0),
        }
        // Appended only when present, so the fingerprints of earlier patches are unchanged.
        if let Some(translation) = self.patch.translation_mm {
            bytes.push(2);
            for v in translation {
                bytes.extend_from_slice(&canonical_f64_bytes(v).map_err(|_| {
                    CommandError::new(
                        ErrorCode::NonFiniteNumber,
                        "translation_mm",
                        "value cannot be encoded",
                    )
                    .with_rule("DV-ATTR-003")
                })?);
            }
        }
        // Appended only when present, so the fingerprints of earlier patches are unchanged.
        match self.patch.level {
            None => {}
            Some(None) => bytes.extend_from_slice(&[3, 0]),
            Some(Some(level)) => {
                bytes.extend_from_slice(&[3, 1]);
                bytes.extend_from_slice(level.as_bytes());
            }
        }
        // Appended only when present, so the fingerprints of earlier patches are unchanged.
        if let Some(xyzw) = self.patch.orientation_xyzw {
            bytes.extend_from_slice(&[4, 1]);
            for v in xyzw {
                bytes.extend_from_slice(&canonical_f64_bytes(v).map_err(|_| {
                    CommandError::new(
                        ErrorCode::NonFiniteNumber,
                        "placement.orientation_xyzw",
                        "value cannot be encoded",
                    )
                    .with_rule("DV-ATTR-003")
                })?);
            }
        }
        // Appended only when present, so the fingerprints of earlier patches are unchanged.
        if let Some(side) = self.patch.plate.thickness_side {
            bytes.push(5);
            bytes.push(match side {
                PlateSide::Top => 1,
                PlateSide::Middle => 2,
                PlateSide::Bottom => 3,
            });
        }
        // Appended only when present, so the fingerprints of earlier patches are unchanged.
        if let Some(profile) = &self.patch.member.profile {
            bytes.extend_from_slice(&[7, 1]);
            bytes.extend_from_slice(profile.as_bytes());
        }
        // Appended only when present, so the fingerprints of earlier patches are unchanged.
        if let Some(points) = &self.patch.member.axis_points_mm {
            bytes.extend_from_slice(&[6, 1]);
            bytes.extend_from_slice(&(points.len() as u64).to_le_bytes());
            for v in points.iter().flatten().copied() {
                bytes.extend_from_slice(&canonical_f64_bytes(v).map_err(|_| {
                    CommandError::new(
                        ErrorCode::NonFiniteNumber,
                        "axis_points_mm",
                        "value cannot be encoded",
                    )
                    .with_rule("DV-ATTR-003")
                })?);
            }
        }
        if let Some(corners) = &self.patch.plate.corners {
            bytes.extend_from_slice(b"A12.3/corner-patch/v1\0");
            bytes.extend_from_slice(&(corners.len() as u64).to_le_bytes());
            for corner in corners {
                bytes.extend_from_slice(&(corner.vertex as u64).to_le_bytes());
                let (code, dimensions, offsets) = corner.treatment.command_key();
                bytes.push(code);
                for v in dimensions.into_iter().chain(offsets.into_iter().flatten()) {
                    bytes.extend_from_slice(&v.to_le_bytes());
                }
            }
        }
        // Appended only when present, so the fingerprints of earlier patches are unchanged.
        if let Some(points) = &self.patch.plate.contour_points_mm {
            bytes.extend_from_slice(b"A12.3/contour-patch/v1\0");
            bytes.extend_from_slice(&(points.len() as u64).to_le_bytes());
            for v in points.iter().flatten().copied() {
                bytes.extend_from_slice(&canonical_f64_bytes(v).map_err(|_| {
                    CommandError::new(
                        ErrorCode::NonFiniteNumber,
                        "contour_points_mm",
                        "value cannot be encoded",
                    )
                    .with_rule("DV-ATTR-003")
                })?);
            }
        }
        // Appended only when present, so the fingerprints of earlier patches are unchanged.
        if let Some(rotate) = &self.patch.rotate {
            bytes.extend_from_slice(b"T03/rotate/v1\0");
            for v in rotate.pivot_mm.into_iter().chain(rotate.axis) {
                bytes.extend_from_slice(&canonical_f64_bytes(v).map_err(|_| {
                    CommandError::new(
                        ErrorCode::NonFiniteNumber,
                        "rotate",
                        "value cannot be encoded",
                    )
                    .with_rule("DV-ATTR-003")
                })?);
            }
            bytes.extend_from_slice(&canonical_f64_bytes(rotate.angle_rad).map_err(|_| {
                CommandError::new(
                    ErrorCode::NonFiniteNumber,
                    "rotate",
                    "value cannot be encoded",
                )
                .with_rule("DV-ATTR-003")
            })?);
        }
        // Appended only when present, so the fingerprints of earlier patches are unchanged.
        if let Some(mirror) = &self.patch.mirror {
            bytes.extend_from_slice(b"T03/mirror/v1\0");
            for v in mirror.point_mm.into_iter().chain(mirror.normal) {
                bytes.extend_from_slice(&canonical_f64_bytes(v).map_err(|_| {
                    CommandError::new(
                        ErrorCode::NonFiniteNumber,
                        "mirror",
                        "value cannot be encoded",
                    )
                    .with_rule("DV-ATTR-003")
                })?);
            }
        }
        // Appended only when present, so the fingerprints of earlier patches are unchanged.
        if let Some(move_mm) = self.patch.move_mm {
            bytes.extend_from_slice(b"T03/move/v1\0");
            for v in move_mm {
                bytes.extend_from_slice(&canonical_f64_bytes(v).map_err(|_| {
                    CommandError::new(
                        ErrorCode::NonFiniteNumber,
                        "move_mm",
                        "value cannot be encoded",
                    )
                    .with_rule("DV-ATTR-003")
                })?);
            }
        }
        Sha256::digest(&bytes).map_err(|_| {
            CommandError::new(ErrorCode::LimitExceeded, "content", "content is too large")
                .with_rule("DV-LIM-001")
        })
    }
}

/// F04 section 7 `CopyElement` (P05): a new element with a fresh identity and the same authored
/// inputs as the source, optionally renamed and translated. The source is only read.
#[derive(Debug, Clone, PartialEq)]
pub struct CopyElement {
    /// The element to copy.
    pub source_id: ElementId,
    /// Identity of the copy.
    pub new_id: ElementId,
    /// Label of the copy; the source label when `None`.
    pub name: Option<String>,
    /// Translation added to the source placement, in millimetres.
    pub offset_mm: [f64; 3],
}

impl CopyElement {
    /// Admits the request: the identities differ (`DUPLICATE_ID`), the label follows the F04 rule,
    /// the offset is finite (`NON_FINITE_NUMBER`) and within the coordinate cap
    /// (`LIMIT_EXCEEDED`). That the source exists and the resulting placement stays in range are
    /// the engine's decisions.
    pub fn validate_arguments(&self) -> Result<(), CommandError> {
        if self.source_id == self.new_id {
            return Err(CommandError::new(
                ErrorCode::DuplicateId,
                "new_id",
                "the copy identity equals the source",
            )
            .with_rule("DV-BASE-002"));
        }
        if self.name.as_deref().is_some_and(|n| !label_is_valid(n)) {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "name",
                "label must be 1 to 256 bytes without control characters",
            )
            .with_rule("DV-BASE-003"));
        }
        if self.offset_mm.iter().any(|v| !v.is_finite()) {
            return Err(CommandError::new(
                ErrorCode::NonFiniteNumber,
                "offset_mm",
                "value is not finite",
            )
            .with_rule("DV-ATTR-003"));
        }
        if self.offset_mm.iter().any(|v| v.abs() > COORDINATE_CAP_MM) {
            return Err(CommandError::new(
                ErrorCode::LimitExceeded,
                "offset_mm",
                "offset component exceeds the coordinate cap",
            )
            .with_rule("DV-LIM-001"));
        }
        Ok(())
    }

    /// SHA-256 of a versioned, length-prefixed encoding of the validated request.
    pub fn content_fingerprint(&self) -> Result<ContentDigest, CommandError> {
        self.validate_arguments()?;
        let mut bytes = Vec::with_capacity(128);
        bytes.extend_from_slice(b"BeamCraft/P05/CopyElement/v1\0");
        bytes.extend_from_slice(self.source_id.as_bytes());
        bytes.extend_from_slice(self.new_id.as_bytes());
        match &self.name {
            Some(name) => {
                bytes.push(1);
                bytes.extend_from_slice(&(name.len() as u64).to_le_bytes());
                bytes.extend_from_slice(name.as_bytes());
            }
            None => bytes.push(0),
        }
        for v in self.offset_mm {
            bytes.extend_from_slice(&canonical_f64_bytes(v).map_err(|_| {
                CommandError::new(
                    ErrorCode::NonFiniteNumber,
                    "offset_mm",
                    "value cannot be encoded",
                )
                .with_rule("DV-ATTR-003")
            })?);
        }
        Sha256::digest(&bytes).map_err(|_| {
            CommandError::new(ErrorCode::LimitExceeded, "content", "content is too large")
                .with_rule("DV-LIM-001")
        })
    }
}

/// T03: the placement rule of the copies of one array. The source stays as it is.
#[derive(Debug, Clone, PartialEq)]
pub enum ArrayStep {
    /// A linear array: each copy stands at its own distance from the one before it along
    /// `direction`, the first at `distances_mm[0]` from the source.
    Linear {
        /// Direction of the array; need not be unit, must be nonzero.
        direction: [f64; 3],
        /// Distances between neighbouring copies along `direction`, in millimetres: one per
        /// copy, all positive.
        distances_mm: Vec<f64>,
    },
    /// A polar array: copy `i` (counting from one) is the source rotated by `angle_rad * i` about the world axis
    /// through `point_mm` along `axis`.
    Polar {
        /// A point on the array axis, in world millimetres.
        point_mm: [f64; 3],
        /// Direction of the array axis; need not be unit, must be nonzero.
        axis: [f64; 3],
        /// Angle between neighbouring copies in radians, right-handed about `axis`.
        angle_rad: f64,
    },
}

/// F04 `ArrayElements` (T03): independent copies of one source part, created in one revision so
/// one undo step takes them all back. Each copy is a `CopyElement` duplicate with a fresh
/// identity and freshly minted operation records; the source is only read.
#[derive(Debug, Clone, PartialEq)]
pub struct ArrayElements {
    /// The element to copy.
    pub source_id: ElementId,
    /// Label of every copy; the source label when `None`.
    pub name: Option<String>,
    /// Identities of the copies, in array order. The length is the copy count.
    pub new_ids: Vec<ElementId>,
    /// The placement rule between neighbouring copies.
    pub step: ArrayStep,
}

impl ArrayElements {
    /// Admits a copy count before identities or geometry are allocated.
    pub fn validate_count(count: usize) -> Result<(), CommandError> {
        if !(1..=MAX_ARRAY_COPIES).contains(&count) {
            return Err(CommandError::new(
                ErrorCode::LimitExceeded,
                "new_ids",
                "an array has one to one hundred copies",
            )
            .with_rule("DV-LIM-001"));
        }
        Ok(())
    }

    /// Admits the request: one to [`MAX_ARRAY_COPIES`] copies (`LIMIT_EXCEEDED`), distinct
    /// identities that differ from the source (`DUPLICATE_ID`), a valid label, a nonzero
    /// direction or axis, a positive spacing and finite angles (`NON_FINITE_NUMBER`,
    /// `INVALID_ARGUMENT`, `LIMIT_EXCEEDED`). That the source exists, the placements stay in
    /// range and the identities are unused are the engine's decisions.
    pub fn validate_arguments(&self) -> Result<(), CommandError> {
        Self::validate_count(self.new_ids.len())?;
        if self.new_ids.contains(&self.source_id) {
            return Err(CommandError::new(
                ErrorCode::DuplicateId,
                "new_ids",
                "a copy identity equals the source",
            )
            .with_rule("DV-BASE-002"));
        }
        let mut seen = Vec::new();
        for id in &self.new_ids {
            if seen.contains(id) {
                return Err(CommandError::new(
                    ErrorCode::DuplicateId,
                    "new_ids",
                    "a copy identity repeats in the array",
                )
                .with_rule("DV-BASE-002"));
            }
            seen.push(*id);
        }
        if self.name.as_deref().is_some_and(|n| !label_is_valid(n)) {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "name",
                "label must be 1 to 256 bytes without control characters",
            )
            .with_rule("DV-BASE-003"));
        }
        let zero = |values: &[f64]| values.iter().all(|v| *v == 0.0);
        match &self.step {
            ArrayStep::Linear {
                direction,
                distances_mm,
            } => {
                if direction.iter().chain(distances_mm).any(|v| !v.is_finite()) {
                    return Err(CommandError::new(
                        ErrorCode::NonFiniteNumber,
                        "step",
                        "value is not finite",
                    )
                    .with_rule("DV-ATTR-003"));
                }
                if zero(direction) {
                    return Err(CommandError::new(
                        ErrorCode::InvalidArgument,
                        "step",
                        "the array direction is the zero vector",
                    ));
                }
                if distances_mm
                    .iter()
                    .any(|v| *v <= 0.0 || *v > COORDINATE_CAP_MM)
                {
                    return Err(CommandError::new(
                        ErrorCode::LimitExceeded,
                        "step",
                        "every distance must be positive and within the coordinate cap",
                    )
                    .with_rule("DV-LIM-001"));
                }
                if distances_mm.len() != self.new_ids.len() {
                    return Err(CommandError::new(
                        ErrorCode::InvalidArgument,
                        "step",
                        "a linear array takes one distance per copy",
                    ));
                }
            }
            ArrayStep::Polar {
                point_mm,
                axis,
                angle_rad,
            } => {
                if point_mm.iter().chain(axis.iter()).any(|v| !v.is_finite())
                    || !angle_rad.is_finite()
                {
                    return Err(CommandError::new(
                        ErrorCode::NonFiniteNumber,
                        "step",
                        "value is not finite",
                    )
                    .with_rule("DV-ATTR-003"));
                }
                if zero(axis) {
                    return Err(CommandError::new(
                        ErrorCode::InvalidArgument,
                        "step",
                        "the array axis is the zero vector",
                    ));
                }
                if *angle_rad == 0.0 || angle_rad.abs() > ROLL_CAP_RAD {
                    return Err(CommandError::new(
                        ErrorCode::LimitExceeded,
                        "step",
                        "the angle must be nonzero and within the rotation cap",
                    )
                    .with_rule("DV-LIM-001"));
                }
            }
        }
        Ok(())
    }

    /// SHA-256 of a versioned, length-prefixed encoding of the validated request.
    pub fn content_fingerprint(&self) -> Result<ContentDigest, CommandError> {
        self.validate_arguments()?;
        let mut bytes = Vec::with_capacity(128);
        bytes.extend_from_slice(b"BeamCraft/T03/ArrayElements/v2\0");
        bytes.extend_from_slice(self.source_id.as_bytes());
        match &self.name {
            Some(name) => {
                bytes.push(1);
                bytes.extend_from_slice(&(name.len() as u64).to_le_bytes());
                bytes.extend_from_slice(name.as_bytes());
            }
            None => bytes.push(0),
        }
        bytes.extend_from_slice(&(self.new_ids.len() as u64).to_le_bytes());
        for id in &self.new_ids {
            bytes.extend_from_slice(id.as_bytes());
        }
        let push_values = |bytes: &mut Vec<u8>, values: &[f64]| {
            for v in values {
                bytes.extend_from_slice(&canonical_f64_bytes(*v).map_err(|_| {
                    CommandError::new(
                        ErrorCode::NonFiniteNumber,
                        "step",
                        "value cannot be encoded",
                    )
                    .with_rule("DV-ATTR-003")
                })?);
            }
            Ok(())
        };
        match &self.step {
            ArrayStep::Linear {
                direction,
                distances_mm,
            } => {
                bytes.push(1);
                push_values(&mut bytes, direction)?;
                push_values(&mut bytes, distances_mm)?;
            }
            ArrayStep::Polar {
                point_mm,
                axis,
                angle_rad,
            } => {
                bytes.push(2);
                push_values(&mut bytes, point_mm)?;
                push_values(&mut bytes, axis)?;
                push_values(&mut bytes, &[*angle_rad])?;
            }
        }
        Sha256::digest(&bytes).map_err(|_| {
            CommandError::new(ErrorCode::LimitExceeded, "content", "content is too large")
                .with_rule("DV-LIM-001")
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::command::{
        AddHole, BoltGroupInputs, BoltLength, BoltSpacing, BoltSpec, CreateBolt, CreateBoltGroup,
        CreatePlate, CreatePolybeam, CreateStraightMember, CreateWeld, CutByPlane, FastenerSpec,
        Groove, GrooveEdit, HOLE_POINT_CAP, HoleSpec, KeepSide, MAX_HOLES, MemberKind,
        SectionPlacement, SectionPlanePosition, UpdateBoltGroup, WeldAssemble, WeldContour,
        WeldGeometry, WeldLocation, WeldSide, WeldSizeEdit, WeldSpec, WeldSymbol, WeldType,
    };
    use beamcraft_model::id::OpId;
    use beamcraft_model::limits::MAX_BOLT_GROUP_SIZE;

    fn plate() -> CreatePlate {
        CreatePlate {
            new_id: ElementId::parse("019a7bf0-0000-7000-8000-000000000005").unwrap(),
            name: "Synthetic plate".into(),
            class: 0,
            contour_points_mm: vec![
                [0.0, 0.0, 0.0],
                [1000.0, 0.0, 0.0],
                [1000.0, 500.0, 0.0],
                [0.0, 500.0, 0.0],
            ],
            thickness_mm: 10.0,
            thickness_side: None,
            corners: Vec::new(),
            placement: Placement::IDENTITY,
            material_digest: None,
            holes_mm: Vec::new(),
        }
    }

    fn code(plate: &CreatePlate) -> ErrorCode {
        plate.validate_arguments().unwrap_err().code
    }

    #[test]
    fn the_thickness_side_has_wire_tokens_exact_offsets_and_its_own_fingerprint() {
        // The tokens round-trip; anything else does not parse.
        for (side, token) in [
            (PlateSide::Top, "top"),
            (PlateSide::Middle, "middle"),
            (PlateSide::Bottom, "bottom"),
        ] {
            assert_eq!(side.as_str(), token);
            assert_eq!(PlateSide::parse(token), Some(side));
        }
        assert_eq!(PlateSide::parse("above"), None);
        // The lower face sits at 0, -t/2 and -t; halving and negating are exact.
        assert_eq!(PlateSide::Top.offset_mm(10.0), 0.0);
        assert_eq!(PlateSide::Middle.offset_mm(10.0), -5.0);
        assert_eq!(PlateSide::Bottom.offset_mm(10.0), -10.0);
        // Absence is the top default in content: an older plate and an explicit top plate
        // evaluate the same body, but the authored arguments stay distinguishable.
        let base = plate();
        let top = CreatePlate {
            thickness_side: Some(PlateSide::Top),
            ..base.clone()
        };
        let middle = CreatePlate {
            thickness_side: Some(PlateSide::Middle),
            ..base.clone()
        };
        assert_ne!(
            base.content_fingerprint().unwrap(),
            middle.content_fingerprint().unwrap()
        );
        assert_ne!(
            top.content_fingerprint().unwrap(),
            middle.content_fingerprint().unwrap()
        );
        assert_ne!(
            base.content_fingerprint().unwrap(),
            top.content_fingerprint().unwrap()
        );
    }

    #[test]
    fn corner_treatments_are_admitted_per_vertex_and_in_the_fingerprint() {
        // A12.2: one treatment per vertex, each naming a real vertex, each with bounded values.
        let chamfer = |vertex, d1, d2| {
            let mut c = plate();
            c.corners = vec![PlateCorner {
                vertex,
                treatment: CornerTreatment::Chamfer {
                    d1_mm: d1,
                    d2_mm: d2,
                },
            }];
            c
        };
        let round = |vertex, r| {
            let mut c = plate();
            c.corners = vec![PlateCorner {
                vertex,
                treatment: CornerTreatment::Round { radius_mm: r },
            }];
            c
        };
        assert!(chamfer(0, 100.0, 100.0).validate_arguments().is_ok());
        assert!(round(3, 50.0).validate_arguments().is_ok());
        // A vertex that does not exist, and a vertex named twice.
        assert_eq!(code(&chamfer(4, 100.0, 100.0)), ErrorCode::InvalidArgument);
        let mut twice = plate();
        twice.corners = vec![
            PlateCorner {
                vertex: 1,
                treatment: CornerTreatment::Round { radius_mm: 10.0 },
            },
            PlateCorner {
                vertex: 1,
                treatment: CornerTreatment::Round { radius_mm: 20.0 },
            },
        ];
        assert_eq!(code(&twice), ErrorCode::InvalidArgument);
        // Zero, negative, non-finite and over the cap (the amendment's negative case 1).
        assert_eq!(code(&chamfer(0, 0.0, 100.0)), ErrorCode::InvalidArgument);
        assert_eq!(code(&round(0, -1.0)), ErrorCode::InvalidArgument);
        assert_eq!(code(&round(0, f64::NAN)), ErrorCode::NonFiniteNumber);
        assert_eq!(
            code(&round(0, COORDINATE_CAP_MM * 2.0)),
            ErrorCode::LimitExceeded
        );
        // Different treatments fingerprint differently, and the empty list differs from a
        // treated plate (the v8 tag covers the new block).
        let base = plate().content_fingerprint().unwrap();
        let a = chamfer(0, 100.0, 100.0).content_fingerprint().unwrap();
        let b = chamfer(0, 100.0, 50.0).content_fingerprint().unwrap();
        let c = round(0, 100.0).content_fingerprint().unwrap();
        let other_vertex = chamfer(1, 100.0, 100.0).content_fingerprint().unwrap();
        assert_ne!(base, a);
        assert_ne!(a, b);
        assert_ne!(a, c);
        assert_ne!(a, other_vertex);
    }

    fn hole() -> Vec<[f64; 2]> {
        vec![
            [100.0, 100.0],
            [100.0, 200.0],
            [200.0, 200.0],
            [200.0, 100.0],
        ]
    }

    fn add_hole() -> AddHole {
        AddHole {
            target_id: ElementId::parse("019a7bf0-0000-7000-8000-000000000006").unwrap(),
            operation_id: OpId::parse("019a7bf0-0000-7000-8000-000000000007").unwrap(),
            hole: HoleSpec::Polygon(hole()),
        }
    }

    fn hole_code(command: &AddHole) -> ErrorCode {
        command.validate_arguments().unwrap_err().code
    }

    #[test]
    fn holes_have_caps_codes_and_part_of_the_fingerprint() {
        let solid = plate().content_fingerprint().unwrap();
        let mut p = plate();
        p.holes_mm = vec![hole()];
        assert!(p.validate_arguments().is_ok());
        assert_ne!(p.content_fingerprint().unwrap(), solid);
        let mut moved = p.clone();
        moved.holes_mm[0][0][0] = 101.0;
        assert_ne!(
            moved.content_fingerprint().unwrap(),
            p.content_fingerprint().unwrap()
        );
        let mut bad = plate();
        bad.holes_mm = vec![vec![[1.0, 1.0], [2.0, 2.0]]];
        assert_eq!(code(&bad), ErrorCode::InvalidArgument);
        bad.holes_mm = vec![vec![[f64::NAN, 1.0], [2.0, 2.0], [3.0, 1.0]]];
        assert_eq!(code(&bad), ErrorCode::NonFiniteNumber);
        bad.holes_mm = vec![vec![[2e9, 1.0], [2.0, 2.0], [3.0, 1.0]]];
        assert_eq!(code(&bad), ErrorCode::LimitExceeded);
        bad.holes_mm = vec![hole(); MAX_HOLES + 1];
        assert_eq!(code(&bad), ErrorCode::LimitExceeded);
        bad.holes_mm = vec![vec![[0.0, 0.0]; HOLE_POINT_CAP + 1]];
        assert_eq!(code(&bad), ErrorCode::LimitExceeded);
        bad.holes_mm = vec![hole(); MAX_HOLES];
        assert!(bad.validate_arguments().is_ok());
    }

    #[test]
    fn an_add_hole_admits_generators_and_fingerprints_its_content() {
        let command = add_hole();
        assert!(command.validate_arguments().is_ok());
        // The polygon is authoritative; the generator parameters are part of the content.
        assert_eq!(command.polygon().unwrap(), hole());
        let fingerprint = command.content_fingerprint().unwrap();
        assert_eq!(command.content_fingerprint().unwrap(), fingerprint);
        let mut moved = command.clone();
        moved.hole = HoleSpec::Polygon(vec![
            [100.0, 100.0],
            [100.0, 201.0],
            [200.0, 200.0],
            [200.0, 100.0],
        ]);
        assert_ne!(moved.content_fingerprint().unwrap(), fingerprint);
        // The same polygon from a generator is still a different command.
        let mut from_generator = command.clone();
        from_generator.hole = HoleSpec::Rectangle {
            corner_mm: [100.0, 100.0],
            width_mm: 100.0,
            height_mm: 100.0,
        };
        assert_ne!(from_generator.content_fingerprint().unwrap(), fingerprint);
        assert_eq!(from_generator.polygon().unwrap(), hole());
    }

    #[test]
    fn a_round_hole_decides_n_from_the_fixed_threshold_table() {
        let round = |diameter: f64| HoleSpec::Round {
            centre_mm: [250.0, 250.0],
            diameter_mm: diameter,
        };
        // The examples of F06 section 2: about 5.2 mm gives N = 16, 100 mm gives 72 and
        // 500 mm gives 160.
        assert_eq!(round(5.2).polygon().unwrap().len(), 16);
        assert_eq!(round(100.0).polygon().unwrap().len(), 72);
        assert_eq!(round(500.0).polygon().unwrap().len(), 160);
        // A radius above a threshold needs the next multiple of four.
        assert_eq!(round(5.3).polygon().unwrap().len(), 20);
        // A radius above the last threshold needs more than 256 segments and is refused,
        // because no Approximated status exists.
        let error = round(1329.0).polygon().unwrap_err();
        assert_eq!(error.code, ErrorCode::UnsupportedGeometry);
        assert_eq!(error.field, "hole.radius");
        // Vertices start on +X of the centre and run clockwise (below it next).
        let polygon = round(100.0).polygon().unwrap();
        assert_eq!(polygon[0], [300.0, 250.0]);
        assert!(polygon[1][1] < 250.0);
    }

    #[test]
    fn an_add_hole_carries_the_caps_codes() {
        let mut bad = add_hole();
        bad.hole = HoleSpec::Polygon(vec![[1.0, 1.0], [2.0, 2.0]]);
        assert_eq!(hole_code(&bad), ErrorCode::InvalidArgument);
        bad.hole = HoleSpec::Polygon(vec![[f64::NAN, 1.0], [2.0, 2.0], [3.0, 1.0]]);
        assert_eq!(hole_code(&bad), ErrorCode::NonFiniteNumber);
        bad.hole = HoleSpec::Polygon(vec![[2e9, 1.0], [2.0, 2.0], [3.0, 1.0]]);
        assert_eq!(hole_code(&bad), ErrorCode::LimitExceeded);
        bad.hole = HoleSpec::Polygon(vec![[0.0, 0.0]; HOLE_POINT_CAP + 1]);
        assert_eq!(hole_code(&bad), ErrorCode::LimitExceeded);
        bad.hole = HoleSpec::Round {
            centre_mm: [0.0, 0.0],
            diameter_mm: 0.0,
        };
        assert_eq!(hole_code(&bad), ErrorCode::InvalidArgument);
        bad.hole = HoleSpec::Round {
            centre_mm: [0.0, 0.0],
            diameter_mm: f64::NAN,
        };
        assert_eq!(hole_code(&bad), ErrorCode::NonFiniteNumber);
        bad.hole = HoleSpec::Rectangle {
            corner_mm: [0.0, 0.0],
            width_mm: 0.0,
            height_mm: 1.0,
        };
        assert_eq!(hole_code(&bad), ErrorCode::InvalidArgument);
        bad.hole = HoleSpec::Rectangle {
            corner_mm: [2e9, 0.0],
            width_mm: 1.0,
            height_mm: 1.0,
        };
        assert_eq!(hole_code(&bad), ErrorCode::LimitExceeded);
    }

    fn cut() -> CutByPlane {
        CutByPlane {
            target_id: ElementId::parse("019a7bf0-0000-7000-8000-000000000005").unwrap(),
            operation_id: OpId::parse("019a7bf0-0000-7000-8000-0000000000c7").unwrap(),
            point_mm: [250.0, 0.0, 0.0],
            normal: [1.0, 0.0, 0.0],
            keep: KeepSide::Negative,
        }
    }

    #[test]
    fn a_cut_command_has_caps_codes_and_a_content_fingerprint() {
        let c = cut();
        assert!(c.validate_arguments().is_ok());
        let base = c.content_fingerprint().unwrap();
        assert_eq!(base, c.content_fingerprint().unwrap());
        let mut moved = c;
        moved.point_mm[0] = 251.0;
        assert_ne!(moved.content_fingerprint().unwrap(), base);
        let mut flipped = c;
        flipped.keep = KeepSide::Positive;
        assert_ne!(flipped.content_fingerprint().unwrap(), base);
        // A zero normal is not a plane; finiteness and the coordinate cap come first.
        let zero = CutByPlane {
            normal: [0.0; 3],
            ..cut()
        };
        assert_eq!(
            zero.validate_arguments().unwrap_err().code,
            ErrorCode::InvalidArgument
        );
        let nan = CutByPlane {
            point_mm: [f64::NAN, 0.0, 0.0],
            ..cut()
        };
        assert_eq!(
            nan.validate_arguments().unwrap_err().code,
            ErrorCode::NonFiniteNumber
        );
        let wide = CutByPlane {
            point_mm: [2e9, 0.0, 0.0],
            ..cut()
        };
        assert_eq!(
            wide.validate_arguments().unwrap_err().code,
            ErrorCode::LimitExceeded
        );
        assert_eq!(KeepSide::parse("positive"), Some(KeepSide::Positive));
        assert_eq!(KeepSide::parse("sideways"), None);
    }

    #[test]
    fn a_rectangle_is_admitted() {
        assert!(plate().validate_arguments().is_ok());
    }

    #[test]
    fn labels_follow_the_f04_rule() {
        for (name, ok) in [
            ("a", true),
            ("x".repeat(256).as_str(), true),
            ("x".repeat(257).as_str(), false),
            ("", false),
            ("line\nbreak", false),
            ("nul\0", false),
            ("del\u{7f}", false),
            ("c1\u{85}", true),
            ("é".repeat(128).as_str(), true),
            ("é".repeat(129).as_str(), false),
        ] {
            let mut p = plate();
            p.name = name.into();
            assert_eq!(p.validate_arguments().is_ok(), ok, "{name:?}");
        }
    }

    #[test]
    fn contour_count_finiteness_and_caps_have_their_codes() {
        let mut p = plate();
        p.contour_points_mm.truncate(2);
        assert_eq!(code(&p), ErrorCode::InvalidArgument); // F04-NEG-31
        let mut p = plate();
        p.contour_points_mm = vec![[0.0; 3]; 1025];
        assert_eq!(code(&p), ErrorCode::LimitExceeded);
        let mut p = plate();
        p.contour_points_mm[1][0] = f64::NAN;
        assert_eq!(code(&p), ErrorCode::NonFiniteNumber);
        let mut p = plate();
        p.contour_points_mm[2][1] = f64::NEG_INFINITY;
        assert_eq!(code(&p), ErrorCode::NonFiniteNumber);
        let mut p = plate();
        p.thickness_mm = f64::INFINITY;
        assert_eq!(code(&p), ErrorCode::NonFiniteNumber);
        let mut p = plate();
        p.contour_points_mm[2][1] = 1_000_000_000.5;
        assert_eq!(code(&p), ErrorCode::LimitExceeded);
        let mut p = plate();
        p.contour_points_mm[2][1] = 1_000_000_000.0;
        assert!(p.validate_arguments().is_ok());
        let mut p = plate();
        p.thickness_mm = 1_000_000.5;
        assert_eq!(code(&p), ErrorCode::LimitExceeded);
    }

    #[test]
    fn placement_rules_match_the_f04_cases() {
        let q = |x: f64, y: f64, z: f64, w: f64| {
            let mut p = plate();
            p.placement.orientation_xyzw = [x, y, z, w];
            p.validate_arguments()
        };
        assert!(q(0.0, 0.0, 0.0, 1.0).is_ok());
        assert!(q(0.0, 0.0, 0.0, -1.0).is_ok()); // F04-POS-12
        assert!(q(0.0, 0.0, 0.0, 0.99999995).is_ok()); // F04-POS-11
        let s = core::f64::consts::FRAC_1_SQRT_2;
        assert!(q(0.0, 0.0, s, s).is_ok());
        for (x, y, z, w) in [
            (0.0, 0.0, 0.0, 0.5),      // F04-NEG-22
            (0.0, 0.0, 0.0, 1.5),      // F04-NEG-23
            (0.0, 0.0, 0.0, 0.0),      // F04-NEG-24
            (0.0, 0.0, 0.0, 0.999999), // F04-NEG-25
        ] {
            assert_eq!(q(x, y, z, w).unwrap_err().code, ErrorCode::InvalidArgument);
        }
        assert_eq!(
            q(0.0, f64::NAN, 0.0, 1.0).unwrap_err().code,
            ErrorCode::NonFiniteNumber
        );
        let mut p = plate();
        p.placement.translation_mm = [1_000_000_000.0, 0.0, 0.0]; // F04-POS-09
        assert!(p.validate_arguments().is_ok());
        p.placement.translation_mm = [0.0, -1_000_000_001.0, 0.0];
        assert_eq!(code(&p), ErrorCode::LimitExceeded);
        p.placement.translation_mm = [0.0, 0.0, f64::INFINITY];
        assert_eq!(code(&p), ErrorCode::NonFiniteNumber);
    }

    #[test]
    fn identity_rotation_ignores_the_sign_of_w() {
        let mut p = Placement::IDENTITY;
        assert!(p.is_identity_rotation());
        p.orientation_xyzw = [0.0, 0.0, 0.0, -1.0];
        assert!(p.is_identity_rotation());
        let s = core::f64::consts::FRAC_1_SQRT_2;
        p.orientation_xyzw = [0.0, 0.0, s, s];
        assert!(!p.is_identity_rotation());
    }

    #[test]
    fn the_fingerprint_tracks_content_and_ignores_signed_zero() {
        let a = plate().content_fingerprint().unwrap();
        assert_eq!(a, plate().content_fingerprint().unwrap());
        let mut zero = plate();
        zero.contour_points_mm[0][0] = -0.0;
        assert_eq!(zero.content_fingerprint().unwrap(), a);
        for mutate in [
            |p: &mut CreatePlate| p.thickness_mm = 10.5,
            |p: &mut CreatePlate| p.name = "Other".into(),
            |p: &mut CreatePlate| p.contour_points_mm[1][0] = 750.0,
            |p: &mut CreatePlate| p.placement.translation_mm[2] = 1.0,
            |p: &mut CreatePlate| {
                p.new_id = ElementId::parse("019a7bf0-0000-7000-8000-000000000006").unwrap();
            },
        ] {
            let mut p = plate();
            mutate(&mut p);
            assert_ne!(p.content_fingerprint().unwrap(), a);
        }
        let mut bad = plate();
        bad.thickness_mm = f64::NAN;
        assert!(bad.content_fingerprint().is_err());
    }

    #[test]
    fn a_material_reference_is_admitted_and_part_of_the_fingerprint() {
        let digest = |text: &[u8]| beamcraft_model::digest::Sha256::digest(text).unwrap();
        let none = plate().content_fingerprint().unwrap();
        let mut a = plate();
        a.material_digest = Some(digest(b"a"));
        assert!(a.validate_arguments().is_ok());
        let mut b = plate();
        b.material_digest = Some(digest(b"b"));
        let fingerprints = [
            none,
            a.content_fingerprint().unwrap(),
            b.content_fingerprint().unwrap(),
        ];
        assert_ne!(fingerprints[0], fingerprints[1]);
        assert_ne!(fingerprints[1], fingerprints[2]);
        assert_ne!(fingerprints[0], fingerprints[2]);
    }

    fn member() -> CreateStraightMember {
        let digest = |text: &[u8]| beamcraft_model::digest::Sha256::digest(text).unwrap();
        CreateStraightMember {
            new_id: ElementId::parse("019a7bf0-0000-7000-8000-000000000007").unwrap(),
            kind: MemberKind::Beam,
            name: "Synthetic beam".into(),
            class: 0,
            axis_points_mm: [[0.0; 3], [6000.0, 0.0, 0.0]],
            profile_digest: digest(b"profile"),
            placement: Placement::IDENTITY,
            roll_rad: None,
            section_placement: None,
            material_digest: None,
        }
    }

    #[test]
    fn the_section_placement_tokens_half_shifts_and_default_are_exact() {
        use crate::model::command::SectionDepthPosition as D;
        use SectionPlanePosition as P;
        for (token, plane) in [
            ("centre", P::Centre),
            ("left", P::Left),
            ("right", P::Right),
        ] {
            assert_eq!(P::parse(token), Some(plane));
            assert_eq!(plane.as_str(), token);
        }
        for (token, depth) in [
            ("centre", D::Centre),
            ("front", D::Front),
            ("back", D::Back),
        ] {
            assert_eq!(D::parse(token), Some(depth));
            assert_eq!(depth.as_str(), token);
        }
        assert_eq!(P::parse("above"), None);
        assert_eq!(D::parse("top"), None);
        // Left and front are the negative halves; half shifts are exact.
        assert_eq!(P::Centre.half_shift_mm(200.0), 0.0);
        assert_eq!(P::Left.half_shift_mm(200.0), -100.0);
        assert_eq!(P::Right.half_shift_mm(200.0), 100.0);
        assert_eq!(D::Front.half_shift_mm(300.0), -150.0);
        assert_eq!(D::Back.half_shift_mm(300.0), 150.0);
        assert!(SectionPlacement::default().is_default());
        let neg_zero = SectionPlacement {
            plane_offset_mm: -0.0,
            ..SectionPlacement::default()
        };
        assert!(neg_zero.is_default(), "-0.0 is 0.0");
        let shifted = SectionPlacement {
            plane_offset_mm: 0.5,
            ..SectionPlacement::default()
        };
        assert!(!shifted.is_default());
    }

    #[test]
    fn a_member_section_placement_has_the_argument_rules_and_its_own_fingerprint() {
        fn placed(mutate: impl FnOnce(&mut SectionPlacement)) -> SectionPlacement {
            let mut p = SectionPlacement::default();
            mutate(&mut p);
            p
        }
        let base = member().content_fingerprint().unwrap();
        let mut m = member();
        m.section_placement = Some(placed(|p| p.plane = SectionPlanePosition::Left));
        assert!(m.validate_arguments().is_ok());
        assert_ne!(m.content_fingerprint().unwrap(), base);
        let left = m.content_fingerprint().unwrap();
        m.section_placement = Some(placed(|p| p.plane = SectionPlanePosition::Right));
        assert_ne!(m.content_fingerprint().unwrap(), left);
        for mutate in [
            |p: &mut SectionPlacement| p.plane_offset_mm = f64::NAN,
            |p: &mut SectionPlacement| p.start_offset_mm = f64::INFINITY,
            |p: &mut SectionPlacement| p.end_offset_mm = f64::NAN,
        ] {
            let mut m = member();
            m.section_placement = Some(placed(mutate));
            assert_eq!(
                m.validate_arguments().unwrap_err().code,
                ErrorCode::NonFiniteNumber
            );
        }
        let mut m = member();
        m.section_placement = Some(placed(|p| p.plane_offset_mm = 1_000_000.5));
        assert_eq!(
            m.validate_arguments().unwrap_err().code,
            ErrorCode::LimitExceeded
        );
        // An explicit default placement is valid authored input of its own.
        let mut m = member();
        m.section_placement = Some(SectionPlacement::default());
        assert!(m.validate_arguments().is_ok());
        assert_ne!(m.content_fingerprint().unwrap(), base);
    }

    #[test]
    fn a_member_has_the_f04_argument_rules() {
        assert!(member().validate_arguments().is_ok());
        let code = |m: CreateStraightMember| m.validate_arguments().unwrap_err().code;
        let mut m = member();
        m.name = "line\nbreak".into();
        assert_eq!(code(m), ErrorCode::InvalidArgument);
        let mut m = member();
        m.axis_points_mm[1][2] = f64::NAN;
        assert_eq!(code(m), ErrorCode::NonFiniteNumber);
        let mut m = member();
        m.roll_rad = Some(f64::INFINITY);
        assert_eq!(code(m), ErrorCode::NonFiniteNumber);
        let mut m = member();
        m.axis_points_mm[0][0] = 1_000_000_000.5;
        assert_eq!(code(m), ErrorCode::LimitExceeded);
        let mut m = member();
        m.roll_rad = Some(core::f64::consts::TAU);
        assert!(m.validate_arguments().is_ok());
        m.roll_rad = Some(6.3);
        assert_eq!(code(m), ErrorCode::LimitExceeded);
        let mut m = member();
        m.placement.orientation_xyzw = [0.0, 0.0, 0.0, 0.5];
        assert_eq!(code(m), ErrorCode::InvalidArgument);
    }

    #[test]
    fn the_member_fingerprint_tracks_every_input() {
        let base = member().content_fingerprint().unwrap();
        let digest = |text: &[u8]| beamcraft_model::digest::Sha256::digest(text).unwrap();
        for mutate in [
            |m: &mut CreateStraightMember| m.kind = MemberKind::Column,
            |m: &mut CreateStraightMember| m.name = "Other".into(),
            |m: &mut CreateStraightMember| m.axis_points_mm[1][0] = 6001.0,
            |m: &mut CreateStraightMember| m.roll_rad = Some(0.5),
            |m: &mut CreateStraightMember| m.placement.translation_mm[1] = 1.0,
        ] {
            let mut m = member();
            mutate(&mut m);
            assert_ne!(m.content_fingerprint().unwrap(), base);
        }
        let mut m = member();
        m.profile_digest = digest(b"other profile");
        assert_ne!(m.content_fingerprint().unwrap(), base);
        let mut m = member();
        m.material_digest = Some(digest(b"material"));
        assert_ne!(m.content_fingerprint().unwrap(), base);
        // Signed zero and an explicit zero roll are not the same authored input, but -0.0 is 0.0.
        let mut m = member();
        m.axis_points_mm[0][0] = -0.0;
        assert_eq!(m.content_fingerprint().unwrap(), base);
    }

    fn polybeam() -> CreatePolybeam {
        CreatePolybeam {
            new_id: ElementId::parse("019a7bf0-0000-7000-8000-000000000017").unwrap(),
            kind: MemberKind::Beam,
            name: "Polybeam".into(),
            class: 0,
            path_points_mm: vec![[0.0; 3], [3000.0, 0.0, 0.0], [3000.0, 4000.0, 0.0]],
            profile_digest: beamcraft_model::digest::Sha256::digest(b"profile").unwrap(),
            placement: Placement::IDENTITY,
            material_digest: None,
        }
    }

    #[test]
    fn a_polybeam_has_the_f04_argument_rules() {
        use beamcraft_model::limits::MAX_MEMBER_PATH_POINTS;
        assert!(polybeam().validate_arguments().is_ok());
        let code = |m: CreatePolybeam| m.validate_arguments().unwrap_err().code;
        // Two points author a straight member (P03), never a polybeam.
        let mut m = polybeam();
        m.path_points_mm.truncate(2);
        assert_eq!(code(m), ErrorCode::InvalidArgument);
        let mut m = polybeam();
        m.path_points_mm = vec![[0.0; 3]; MAX_MEMBER_PATH_POINTS + 1];
        assert_eq!(code(m), ErrorCode::LimitExceeded);
        let mut m = polybeam();
        m.path_points_mm[1][2] = f64::NAN;
        assert_eq!(code(m), ErrorCode::NonFiniteNumber);
        let mut m = polybeam();
        m.path_points_mm[2][1] = 1_000_000_000.5;
        assert_eq!(code(m), ErrorCode::LimitExceeded);
        let mut m = polybeam();
        m.name = "line\nbreak".into();
        assert_eq!(code(m), ErrorCode::InvalidArgument);
        let mut m = polybeam();
        m.placement.translation_mm[1] = f64::INFINITY;
        assert_eq!(code(m), ErrorCode::NonFiniteNumber);
    }

    #[test]
    fn the_polybeam_fingerprint_tracks_the_whole_path() {
        let base = polybeam().content_fingerprint().unwrap();
        for mutate in [
            |m: &mut CreatePolybeam| m.kind = MemberKind::Column,
            |m: &mut CreatePolybeam| m.name = "Other".into(),
            |m: &mut CreatePolybeam| {
                m.path_points_mm[1] = [3000.0, 1000.0, 0.0];
            },
            |m: &mut CreatePolybeam| m.path_points_mm.push([6000.0, 4000.0, 0.0]),
            |m: &mut CreatePolybeam| m.placement.translation_mm[1] = 1.0,
        ] {
            let mut m = polybeam();
            mutate(&mut m);
            assert_ne!(m.content_fingerprint().unwrap(), base);
        }
    }

    fn copy() -> CopyElement {
        CopyElement {
            source_id: ElementId::parse("019a7bf0-0000-7000-8000-000000000005").unwrap(),
            new_id: ElementId::parse("019a7bf0-0000-7000-8000-000000000008").unwrap(),
            name: None,
            offset_mm: [100.0, 0.0, 0.0],
        }
    }

    #[test]
    fn a_copy_has_the_f04_argument_rules() {
        assert!(copy().validate_arguments().is_ok());
        let code = |c: CopyElement| c.validate_arguments().unwrap_err().code;
        let mut c = copy();
        c.new_id = c.source_id;
        assert_eq!(code(c), ErrorCode::DuplicateId);
        let mut c = copy();
        c.name = Some(String::new());
        assert_eq!(code(c), ErrorCode::InvalidArgument);
        let mut c = copy();
        c.offset_mm[2] = f64::NAN;
        assert_eq!(code(c), ErrorCode::NonFiniteNumber);
        let mut c = copy();
        c.offset_mm[0] = 1_000_000_001.0;
        assert_eq!(code(c), ErrorCode::LimitExceeded);
    }

    #[test]
    fn the_copy_fingerprint_tracks_every_input() {
        let base = copy().content_fingerprint().unwrap();
        for mutate in [
            |c: &mut CopyElement| c.name = Some("Other".into()),
            |c: &mut CopyElement| c.offset_mm[1] = 1.0,
            |c: &mut CopyElement| {
                c.new_id = ElementId::parse("019a7bf0-0000-7000-8000-000000000009").unwrap()
            },
            |c: &mut CopyElement| {
                c.source_id = ElementId::parse("019a7bf0-0000-7000-8000-000000000004").unwrap()
            },
        ] {
            let mut c = copy();
            mutate(&mut c);
            assert_ne!(c.content_fingerprint().unwrap(), base);
        }
    }

    fn id(n: u8) -> ElementId {
        ElementId::parse(&format!("019a7bf0-0000-7000-8000-0000000000{n:02x}")).unwrap()
    }

    #[test]
    fn an_orientation_patch_has_argument_rules_and_a_fingerprint() {
        let update = |orientation: Option<[f64; 4]>| UpdateElement {
            target_id: id(5),
            patch: ElementPatch {
                orientation_xyzw: orientation,
                name: Some("Beam".into()),
                ..ElementPatch::default()
            },
        };
        let quarter = [0.0, 0.0, 0.5_f64.sqrt(), 0.5_f64.sqrt()];
        let base = update(None).content_fingerprint().unwrap();
        assert_ne!(update(Some(quarter)).content_fingerprint().unwrap(), base);
        // Setting the identity is a real (clearing) change with its own fingerprint.
        assert_ne!(
            update(Some([0.0, 0.0, 0.0, 1.0]))
                .content_fingerprint()
                .unwrap(),
            base
        );
        let code = |u: UpdateElement| u.validate_arguments().unwrap_err().code;
        assert_eq!(
            code(update(Some([0.0, 0.0, 0.5, 0.5]))),
            ErrorCode::InvalidArgument
        );
        assert_eq!(code(update(Some([0.0; 4]))), ErrorCode::InvalidArgument);
        assert_eq!(
            code(update(Some([f64::NAN, 0.0, 0.0, 1.0]))),
            ErrorCode::NonFiniteNumber
        );
        assert!(update(Some(quarter)).validate_arguments().is_ok());
        // The fingerprint covers the quaternion bytes themselves.
        let negated = [-quarter[0], -quarter[1], -quarter[2], -quarter[3]];
        assert_ne!(
            update(Some(negated)).content_fingerprint().unwrap(),
            update(Some(quarter)).content_fingerprint().unwrap()
        );
    }

    #[test]
    fn non_finite_orientation_reports_the_domain_rule_in_validation_and_encoding() {
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            for component in 0..4 {
                let mut orientation = [0.0, 0.0, 0.0, 1.0];
                orientation[component] = value;
                let update = UpdateElement {
                    target_id: id(5),
                    patch: ElementPatch {
                        orientation_xyzw: Some(orientation),
                        ..ElementPatch::default()
                    },
                };
                for error in [
                    Placement::validate_orientation(orientation).unwrap_err(),
                    update.validate_arguments().unwrap_err(),
                    update.content_fingerprint().unwrap_err(),
                ] {
                    assert_eq!(error.code, ErrorCode::NonFiniteNumber);
                    assert_eq!(error.field, "placement.orientation_xyzw");
                    assert_eq!(error.rule_id, Some("DV-ATTR-003"));
                }
            }
        }
    }

    #[test]
    fn a_move_patch_has_argument_rules_and_a_fingerprint() {
        let update = |translation: [f64; 3]| UpdateElement {
            target_id: id(5),
            patch: ElementPatch {
                translation_mm: Some(translation),
                ..ElementPatch::default()
            },
        };
        assert!(update([1.0, 2.0, 3.0]).validate_arguments().is_ok());
        let code = |u: UpdateElement| u.validate_arguments().unwrap_err().code;
        assert_eq!(
            code(update([f64::INFINITY, 0.0, 0.0])),
            ErrorCode::NonFiniteNumber
        );
        assert_eq!(
            code(update([0.0, 1_000_000_001.0, 0.0])),
            ErrorCode::LimitExceeded
        );
        let base = update([1.0, 2.0, 3.0]).content_fingerprint().unwrap();
        assert_ne!(update([1.0, 2.0, 4.0]).content_fingerprint().unwrap(), base);
        // A patch without a move keeps the fingerprint it had before moves existed.
        let rename = UpdateElement {
            target_id: id(5),
            patch: ElementPatch {
                name: Some("A".into()),
                ..ElementPatch::default()
            },
        };
        assert_ne!(rename.content_fingerprint().unwrap(), base);
    }

    #[test]
    fn a_thickness_side_patch_has_its_own_fingerprint() {
        // A retry that differs only in the side must not replay as the same operation (A12.1).
        let update = |side: Option<PlateSide>| UpdateElement {
            target_id: id(5),
            patch: ElementPatch {
                plate: PlatePatch {
                    thickness_side: side,
                    ..PlatePatch::default()
                },
                ..ElementPatch::default()
            },
        };
        assert!(update(Some(PlateSide::Bottom)).validate_arguments().is_ok());
        // A patch that names no field changes nothing and stays inadmissible, so the three
        // sides are compared against each other.
        let top = update(Some(PlateSide::Top)).content_fingerprint().unwrap();
        let middle = update(Some(PlateSide::Middle))
            .content_fingerprint()
            .unwrap();
        let bottom = update(Some(PlateSide::Bottom))
            .content_fingerprint()
            .unwrap();
        assert_ne!(top, middle);
        assert_ne!(top, bottom);
        assert_ne!(middle, bottom);
        // The side rides behind the append-only tags, so older patches keep their digests.
        let rename = UpdateElement {
            target_id: id(5),
            patch: ElementPatch {
                name: Some("A".into()),
                ..ElementPatch::default()
            },
        };
        assert_ne!(rename.content_fingerprint().unwrap(), bottom);
    }

    /// Pins the `BeamCraft/P04/UpdateElement/v2` bytes field by field: the digest of one
    /// patch per field, captured before the `ElementPatch` split moved the plate and member
    /// fields into their payload halves. Stored journal fingerprints compare against these
    /// bytes on a replayed operation, so a changed digest here is an `OP_ID_REUSE` waiting to
    /// happen and stops the suite instead.
    #[test]
    fn the_update_element_fingerprint_bytes_are_pinned_per_field() {
        let digest = |patch: ElementPatch| {
            UpdateElement {
                target_id: id(5),
                patch,
            }
            .content_fingerprint()
            .unwrap()
            .to_string()
        };
        let material = Sha256::digest(b"material").unwrap();
        let profile = Sha256::digest(b"profile").unwrap();
        let level = ElementId::parse("019a7bf0-0000-7000-8000-0000000000a0").unwrap();
        let pinned: &[(&str, &str, ElementPatch)] = &[
            (
                "name",
                "a3c8e4575a77d961eb27db2875eb16f5d676fbf4203ff1d2de1f1db98423bce4",
                ElementPatch {
                    name: Some("A".into()),
                    ..ElementPatch::default()
                },
            ),
            (
                "class",
                "865c0552da985cefe5bc00d03f40e54364c3a23cd3d4f946830978cb0738f644",
                ElementPatch {
                    class: Some(7),
                    ..ElementPatch::default()
                },
            ),
            (
                "material_pin",
                "24f4c19e66ddbe0a6b8a98b26d8d7bb2cac5fb2e997bc7867aad8031c27d6a06",
                ElementPatch {
                    material: Some(Some(material)),
                    ..ElementPatch::default()
                },
            ),
            (
                "material_clear",
                "849fc6b30e190d74d3427b56e107dbb76d6ac103032cd18318aa463ee6a31d8e",
                ElementPatch {
                    material: Some(None),
                    ..ElementPatch::default()
                },
            ),
            (
                "thickness",
                "03477b1a8c5f135d5dfa50db80872fa2011191d60757953988b70302b8282980",
                ElementPatch {
                    plate: PlatePatch {
                        thickness_mm: Some(12.5),
                        ..PlatePatch::default()
                    },
                    ..ElementPatch::default()
                },
            ),
            (
                "translation",
                "49b36a593adcbbd6995ee7cd72df5cb018b93119447f8579db0a13c1de682fe8",
                ElementPatch {
                    translation_mm: Some([1.0, 2.0, 3.0]),
                    ..ElementPatch::default()
                },
            ),
            (
                "level_set",
                "d092836bce4c10c3ab14dfb99a4f90640cdcf0417c9bf190bec0818d0fb0a512",
                ElementPatch {
                    level: Some(Some(level)),
                    ..ElementPatch::default()
                },
            ),
            (
                "level_clear",
                "5b089e758cb52c9af96d61d568dfbe43603e86d6ae77004c5bca8f08a851bb92",
                ElementPatch {
                    level: Some(None),
                    ..ElementPatch::default()
                },
            ),
            (
                "orientation",
                "54e4884d1964d46fbdadc24ce2ae09c8db7122cf3cf632acaf11c81916d2d58d",
                ElementPatch {
                    orientation_xyzw: Some([0.0, 0.0, 0.0, 1.0]),
                    ..ElementPatch::default()
                },
            ),
            (
                "side",
                "919f1137a16872ed1b05cd7bfd119038cc3e6d1cfc6dec814539b460399639e8",
                ElementPatch {
                    plate: PlatePatch {
                        thickness_side: Some(PlateSide::Bottom),
                        ..PlatePatch::default()
                    },
                    ..ElementPatch::default()
                },
            ),
            (
                "profile",
                "b4d010df931ae17e54a4cf4b1d1585d8956a3d07dfe5e7c6bc4f65263dabbfbe",
                ElementPatch {
                    member: MemberPatch {
                        profile: Some(profile),
                        ..MemberPatch::default()
                    },
                    ..ElementPatch::default()
                },
            ),
            (
                "axis",
                "c76bcbfed55bbfa1e1832cbd196814e00b49eb5cc51286282d12304b49f2c710",
                ElementPatch {
                    member: MemberPatch {
                        axis_points_mm: Some(vec![[0.0; 3], [1000.0, 0.0, 0.0]]),
                        ..MemberPatch::default()
                    },
                    ..ElementPatch::default()
                },
            ),
            (
                "corners",
                "6e1800c090f95ba6df73e84b3066b895d64c47d28aedb0bedc4ea2e07f653789",
                ElementPatch {
                    plate: PlatePatch {
                        corners: Some(vec![PlateCorner {
                            vertex: 1,
                            treatment: CornerTreatment::Round { radius_mm: 25.0 },
                        }]),
                        ..PlatePatch::default()
                    },
                    ..ElementPatch::default()
                },
            ),
            (
                "contour",
                "b05e186a41efd6c2bf9ea430137214060672ecc41c83397acb128fd2e25cd1b4",
                ElementPatch {
                    plate: PlatePatch {
                        contour_points_mm: Some(vec![
                            [0.0; 3],
                            [1000.0, 0.0, 0.0],
                            [1000.0, 500.0, 0.0],
                        ]),
                        ..PlatePatch::default()
                    },
                    ..ElementPatch::default()
                },
            ),
            (
                "rotate",
                "d112b6aa902ca9b8f78174474b1ca6cb835d734a5e0eb3dccff46bec230b9ed5",
                ElementPatch {
                    rotate: Some(ElementRotate {
                        pivot_mm: [0.0; 3],
                        axis: [0.0, 0.0, 1.0],
                        angle_rad: core::f64::consts::FRAC_PI_2,
                    }),
                    ..ElementPatch::default()
                },
            ),
            (
                "mirror",
                "236ad4e66ef469e2b659c8aebcb7d0d54fc4228d61b4fdf2f7055974218cd4e4",
                ElementPatch {
                    mirror: Some(ElementMirror {
                        point_mm: [0.0; 3],
                        normal: [1.0, 0.0, 0.0],
                    }),
                    ..ElementPatch::default()
                },
            ),
            (
                "move",
                "d59fbe0781344fa3cfaa10e56ae0728658210a1f9928d831479d29cbbc23f64b",
                ElementPatch {
                    move_mm: Some([10.0, 0.0, -5.0]),
                    ..ElementPatch::default()
                },
            ),
            (
                "combined",
                "f260ff470f2fa02ecae3708a29a43847d8c57156f8c9f11a1fe7e7e6e7e68f2b",
                ElementPatch {
                    name: Some("B".into()),
                    class: Some(3),
                    material: Some(Some(material)),
                    level: Some(Some(level)),
                    plate: PlatePatch {
                        thickness_mm: Some(8.0),
                        thickness_side: Some(PlateSide::Top),
                        corners: Some(vec![PlateCorner {
                            vertex: 0,
                            treatment: CornerTreatment::Chamfer {
                                d1_mm: 10.0,
                                d2_mm: 20.0,
                            },
                        }]),
                        contour_points_mm: Some(vec![
                            [0.0; 3],
                            [1000.0, 0.0, 0.0],
                            [1000.0, 500.0, 0.0],
                        ]),
                    },
                    member: MemberPatch {
                        profile: Some(profile),
                        axis_points_mm: Some(vec![[0.0; 3], [1000.0, 0.0, 0.0]]),
                        ..MemberPatch::default()
                    },
                    ..ElementPatch::default()
                },
            ),
        ];
        for (name, expected, patch) in pinned {
            assert_eq!(&digest(patch.clone()), expected, "field {name}");
        }
    }

    #[test]
    fn create_weld_admits_two_distinct_parts_and_a_bounded_size() {
        let id =
            |n: u32| ElementId::parse(&format!("019a7bf0-0000-7000-8000-0000003{n:05}")).unwrap();
        let weld = CreateWeld {
            new_id: id(1),
            name: "W1".into(),
            main_id: id(2),
            secondary_id: id(3),
            weld: WeldSpec {
                weld_type: WeldType::Fillet,
                size_mm: Some(6.0),
                groove: None,
                location: WeldLocation::Workshop,
                side: WeldSide::Arrow,
            },
            geometry: None,
            assemble: WeldAssemble::Auto,
        };
        assert!(weld.validate_arguments().is_ok());
        let base = weld.content_fingerprint().unwrap();
        // Every authored property and the part order are part of the content.
        let variants = [
            CreateWeld {
                secondary_id: id(2),
                main_id: id(3),
                ..weld.clone()
            },
            CreateWeld {
                weld: WeldSpec {
                    location: WeldLocation::Site,
                    ..weld.weld
                },
                ..weld.clone()
            },
            CreateWeld {
                weld: WeldSpec {
                    side: WeldSide::Both,
                    ..weld.weld
                },
                ..weld.clone()
            },
            CreateWeld {
                weld: WeldSpec {
                    size_mm: Some(8.0),
                    ..weld.weld
                },
                ..weld.clone()
            },
            CreateWeld {
                assemble: WeldAssemble::Off,
                ..weld.clone()
            },
        ];
        for v in &variants {
            assert_ne!(v.content_fingerprint().unwrap(), base);
        }
        let refused = |w: CreateWeld| w.validate_arguments().unwrap_err().code;
        assert_eq!(
            refused(CreateWeld {
                secondary_id: id(2),
                ..weld.clone()
            }),
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            refused(CreateWeld {
                new_id: id(2),
                ..weld.clone()
            }),
            ErrorCode::InvalidArgument
        );
        for size in [0.0, -1.0, 1000.5] {
            assert_eq!(
                refused(CreateWeld {
                    weld: WeldSpec {
                        size_mm: Some(size),
                        ..weld.weld
                    },
                    ..weld.clone()
                }),
                ErrorCode::InvalidArgument
            );
        }
        assert_eq!(
            refused(CreateWeld {
                weld: WeldSpec {
                    size_mm: Some(f64::NAN),
                    ..weld.weld
                },
                ..weld.clone()
            }),
            ErrorCode::NonFiniteNumber
        );
        assert_eq!(
            refused(CreateWeld {
                name: String::new(),
                ..weld.clone()
            }),
            ErrorCode::InvalidArgument
        );
        for token in ["fillet", "workshop", "site", "arrow", "other", "both"] {
            let back = WeldType::parse(token)
                .map(WeldType::as_token)
                .or(WeldLocation::parse(token).map(WeldLocation::as_token))
                .or(WeldSide::parse(token).map(WeldSide::as_token));
            assert_eq!(back, Some(token));
        }
        assert!(WeldType::parse("plug").is_none() && WeldSide::parse("Arrow").is_none());
    }

    #[test]
    fn weld_geometry_admits_a_bounded_path_and_symbols_are_exact_tokens() {
        let id =
            |n: u32| ElementId::parse(&format!("019a7bf0-0000-7000-8000-0000003{n:05}")).unwrap();
        let weld = CreateWeld {
            new_id: id(1),
            name: "W1".into(),
            main_id: id(2),
            secondary_id: id(3),
            weld: WeldSpec {
                weld_type: WeldType::Fillet,
                size_mm: Some(6.0),
                groove: None,
                location: WeldLocation::Workshop,
                side: WeldSide::Arrow,
            },
            geometry: Some(WeldGeometry {
                line: WeldLine::Manual(vec![[0.0; 3], [100.0, 0.0, 0.0]]),
                symbol: WeldSymbol {
                    all_around: false,
                    contour: WeldContour::None,
                },
            }),
            assemble: WeldAssemble::Auto,
        };
        assert!(weld.validate_arguments().is_ok());
        let plain = CreateWeld {
            geometry: None,
            ..weld.clone()
        };
        assert_ne!(
            weld.content_fingerprint().unwrap(),
            plain.content_fingerprint().unwrap()
        );
        let same = CreateWeld {
            geometry: Some(WeldGeometry {
                line: WeldLine::Manual(vec![[0.0; 3], [100.0, 0.0, 0.0]]),
                symbol: WeldSymbol {
                    all_around: false,
                    contour: WeldContour::None,
                },
            }),
            ..weld.clone()
        };
        assert_eq!(
            weld.content_fingerprint().unwrap(),
            same.content_fingerprint().unwrap()
        );
        let variants = [
            CreateWeld {
                geometry: Some(WeldGeometry {
                    line: WeldLine::Manual(vec![[0.0; 3], [200.0, 0.0, 0.0]]),
                    ..weld.geometry.clone().unwrap()
                }),
                ..weld.clone()
            },
            CreateWeld {
                geometry: Some(WeldGeometry {
                    symbol: WeldSymbol {
                        all_around: true,
                        contour: WeldContour::None,
                    },
                    ..weld.geometry.clone().unwrap()
                }),
                ..weld.clone()
            },
            CreateWeld {
                geometry: Some(WeldGeometry {
                    symbol: WeldSymbol {
                        all_around: false,
                        contour: WeldContour::Concave,
                    },
                    ..weld.geometry.clone().unwrap()
                }),
                ..weld.clone()
            },
        ];
        for v in &variants {
            assert_ne!(
                v.content_fingerprint().unwrap(),
                weld.content_fingerprint().unwrap()
            );
        }
        let code = |w: CreateWeld| w.validate_arguments().unwrap_err().code;
        let with_path = |path: Vec<[f64; 3]>| CreateWeld {
            geometry: Some(WeldGeometry {
                line: WeldLine::Manual(path),
                symbol: WeldSymbol {
                    all_around: false,
                    contour: WeldContour::None,
                },
            }),
            ..weld.clone()
        };
        for (path, expected) in [
            (vec![], ErrorCode::InvalidArgument),
            (vec![[0.0; 3]], ErrorCode::InvalidArgument),
            (vec![[0.0; 3], [0.0, 0.0, 0.0]], ErrorCode::InvalidArgument),
            (
                vec![[0.0; 3], [0.0, 0.0005, 0.0]],
                ErrorCode::InvalidArgument,
            ),
            (
                vec![[0.0; 3], [f64::NAN, 0.0, 0.0]],
                ErrorCode::NonFiniteNumber,
            ),
            (
                vec![[0.0; 3], [f64::INFINITY, 0.0, 0.0]],
                ErrorCode::NonFiniteNumber,
            ),
            (
                vec![[2.0e10, 0.0, 0.0], [0.0; 3]],
                ErrorCode::InvalidArgument,
            ),
            (
                vec![[0.0; 3], [1.0e6, 0.0, 0.0], [2.0e6, 0.0, 0.0]],
                ErrorCode::LimitExceeded,
            ),
        ] {
            assert_eq!(code(with_path(path)), expected);
        }
        for token in ["none", "flush", "concave", "convex"] {
            assert_eq!(
                WeldContour::parse(token).map(WeldContour::as_token),
                Some(token)
            );
        }
        assert!(WeldContour::parse("round").is_none() && WeldContour::parse("None").is_none());
    }

    #[test]
    fn a_groove_weld_has_exactly_the_dimensions_of_its_type() {
        for weld_type in WeldType::ALL {
            assert_eq!(WeldType::parse(weld_type.as_token()), Some(weld_type));
            let spec = WeldSpec {
                weld_type,
                size_mm: (weld_type == WeldType::Fillet).then_some(6.0),
                groove: weld_type.usual_groove(),
                location: WeldLocation::Workshop,
                side: WeldSide::Arrow,
            };
            spec.validate().unwrap();
            let Some(groove) = spec.groove else { continue };
            let refused = |groove: Groove, size_mm| {
                WeldSpec {
                    groove: Some(groove),
                    size_mm,
                    ..spec
                }
                .validate()
                .is_err()
            };
            let swap = |on: bool, value: f64| if on { 0.0 } else { value };
            let no_angle = Groove {
                angle_rad: swap(weld_type.has_angle(), 0.5),
                ..groove
            };
            let no_radius = Groove {
                radius_mm: swap(weld_type.has_radius(), 5.0),
                ..groove
            };
            let steep = Groove {
                angle_rad: 2.2,
                ..groove
            };
            let faced = Groove {
                root_face_mm: 2.0,
                ..groove
            };
            for wrong in [no_angle, no_radius, steep] {
                assert!(refused(wrong, None), "{weld_type:?} {wrong:?}");
            }
            assert_eq!(refused(faced, None), weld_type == WeldType::Square);
            assert!(refused(faced, Some(5.0)));
            assert!(!refused(groove, Some(5.0)));
            assert!(refused(groove, Some(0.0)));
            let closed = Groove {
                gap_mm: 0.0,
                ..groove
            };
            assert_eq!(refused(closed, None), weld_type == WeldType::Square);
        }
    }

    #[test]
    fn update_weld_patches_a_whole_valid_weld() {
        let head = WeldSpec {
            weld_type: WeldType::Fillet,
            size_mm: Some(6.0),
            groove: None,
            location: WeldLocation::Workshop,
            side: WeldSide::Arrow,
        };
        let line = WeldGeometry {
            line: WeldLine::Contact,
            symbol: WeldSymbol {
                all_around: true,
                contour: WeldContour::Flush,
            },
        };
        let none = UpdateWeld::new(id(1));
        let code = |patch: &UpdateWeld, geometry: Option<&WeldGeometry>| {
            patch.apply(&head, geometry).unwrap_err().code
        };
        assert_eq!(code(&none, Some(&line)), ErrorCode::InvalidArgument);
        // An absent field keeps its value.
        let bigger = UpdateWeld {
            size: Some(WeldSizeEdit::Mm(8.0)),
            ..none.clone()
        };
        let (spec, geometry) = bigger.apply(&head, Some(&line)).unwrap();
        assert_eq!((spec.size_mm, spec.side), (Some(8.0), WeldSide::Arrow));
        assert_eq!(geometry.as_ref(), Some(&line));
        // A new type starts with its usual groove and keeps the size; full penetration drops it.
        let v = UpdateWeld {
            weld_type: Some(WeldType::V),
            ..none.clone()
        };
        let (partial, _) = v.apply(&head, None).unwrap();
        assert_eq!(partial.size_mm, Some(6.0));
        assert_eq!(partial.groove, WeldType::V.usual_groove());
        assert_eq!(partial.full_penetration(), Some(false));
        let full = UpdateWeld {
            size: Some(WeldSizeEdit::Full),
            groove: GrooveEdit {
                root_face_mm: Some(2.0),
                ..GrooveEdit::default()
            },
            ..none.clone()
        };
        let (whole, _) = full.apply(&partial, None).unwrap();
        assert_eq!(whole.full_penetration(), Some(true));
        assert_eq!(whole.groove.unwrap().root_face_mm, 2.0);
        // A depth again takes the root face away.
        let (again, _) = bigger.apply(&whole, None).unwrap();
        assert_eq!(again.groove.unwrap().root_face_mm, 0.0);
        // A fillet weld needs a size and has no groove.
        assert_eq!(code(&full, None), ErrorCode::InvalidArgument);
        let fillet = UpdateWeld {
            weld_type: Some(WeldType::Fillet),
            ..none.clone()
        };
        assert_eq!(fillet.apply(&partial, None).unwrap().0, head);
        assert!(fillet.apply(&whole, None).is_err());
        let odd = UpdateWeld {
            groove: GrooveEdit {
                gap_mm: Some(4.0),
                ..GrooveEdit::default()
            },
            ..none.clone()
        };
        assert_eq!(code(&odd, None), ErrorCode::InvalidArgument);
        // Symbol data belongs to a line; removing the line removes it.
        let flag = UpdateWeld {
            all_around: Some(false),
            ..none.clone()
        };
        assert_eq!(code(&flag, None), ErrorCode::InvalidArgument);
        assert!(flag.apply(&head, Some(&line)).is_ok());
        let bare = UpdateWeld {
            line: Some(WeldLineEdit::Remove),
            ..none.clone()
        };
        assert_eq!(bare.apply(&head, Some(&line)).unwrap().1, None);
        // Every field counts, so another edit under the same operation id is never a replay.
        let [cut, whole] = [true, false].map(|prepare| UpdateWeld {
            groove: GrooveEdit {
                prepare: Some(prepare),
                ..GrooveEdit::default()
            },
            ..none.clone()
        });
        let [cut_wider, wider] = [Some(true), None].map(|prepare| UpdateWeld {
            groove: GrooveEdit {
                gap_mm: Some(4.0),
                prepare,
                ..GrooveEdit::default()
            },
            size: Some(WeldSizeEdit::Full),
            ..none.clone()
        });
        let edits = [
            &bigger, &v, &full, &fillet, &odd, &flag, &bare, &cut, &whole, &cut_wider, &wider,
        ];
        let prints: Vec<_> = edits
            .iter()
            .map(|patch| patch.content_fingerprint().unwrap())
            .collect();
        for (at, print) in prints.iter().enumerate() {
            assert!(!prints[..at].contains(print));
        }
    }

    fn bolt() -> CreateBolt {
        CreateBolt {
            new_id: id(1),
            name: "B1".into(),
            main_id: id(2),
            secondary_id: id(3),
            bolt: BoltSpec {
                diameter_mm: 16.0,
                count: 4,
                pitch_mm: 80.0,
                origin_mm: [0.0, 200.0, 5.0],
                direction_mm: [1.0, 0.0, 0.0],
            },
        }
    }

    #[test]
    fn create_bolt_admits_two_distinct_parts_and_bounded_properties() {
        let group = bolt();
        assert!(group.validate_arguments().is_ok());
        let base = group.content_fingerprint().unwrap();
        // Every authored property and the part order are part of the content.
        let variants = [
            CreateBolt {
                secondary_id: id(2),
                main_id: id(3),
                ..group.clone()
            },
            CreateBolt {
                bolt: BoltSpec {
                    diameter_mm: 20.0,
                    ..group.bolt
                },
                ..group.clone()
            },
            CreateBolt {
                bolt: BoltSpec {
                    count: group.bolt.count + 1,
                    ..group.bolt
                },
                ..group.clone()
            },
            CreateBolt {
                bolt: BoltSpec {
                    pitch_mm: 90.0,
                    ..group.bolt
                },
                ..group.clone()
            },
            CreateBolt {
                bolt: BoltSpec {
                    origin_mm: [101.0, 200.0, 5.0],
                    ..group.bolt
                },
                ..group.clone()
            },
            CreateBolt {
                bolt: BoltSpec {
                    direction_mm: [0.0, 1.0, 0.0],
                    ..group.bolt
                },
                ..group.clone()
            },
        ];
        for v in &variants {
            assert_ne!(v.content_fingerprint().unwrap(), base);
        }
        let refused = |b: CreateBolt| b.validate_arguments().unwrap_err();
        assert_eq!(
            refused(CreateBolt {
                secondary_id: id(2),
                ..group.clone()
            })
            .code,
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            refused(CreateBolt {
                new_id: id(2),
                ..group.clone()
            })
            .code,
            ErrorCode::InvalidArgument
        );
        for diameter in [0.0, -1.0, 1000.5] {
            assert_eq!(
                refused(CreateBolt {
                    bolt: BoltSpec {
                        diameter_mm: diameter,
                        ..group.bolt
                    },
                    ..group.clone()
                })
                .code,
                ErrorCode::InvalidArgument
            );
        }
        for (count, expected) in [
            (0, ErrorCode::InvalidArgument),
            (MAX_BOLT_GROUP_SIZE + 1, ErrorCode::LimitExceeded),
        ] {
            assert_eq!(
                refused(CreateBolt {
                    bolt: BoltSpec {
                        count,
                        ..group.bolt
                    },
                    ..group.clone()
                })
                .code,
                expected
            );
        }
        assert!(
            CreateBolt {
                bolt: BoltSpec {
                    count: MAX_BOLT_GROUP_SIZE,
                    ..group.bolt
                },
                ..group.clone()
            }
            .validate_arguments()
            .is_ok()
        );
        assert_eq!(
            refused(CreateBolt {
                bolt: BoltSpec {
                    pitch_mm: 0.0,
                    ..group.bolt
                },
                ..group.clone()
            })
            .code,
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            refused(CreateBolt {
                bolt: BoltSpec {
                    pitch_mm: DIMENSION_CAP_MM + 1.0,
                    ..group.bolt
                },
                ..group.clone()
            })
            .code,
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            refused(CreateBolt {
                bolt: BoltSpec {
                    origin_mm: [1_000_000_001.0, 0.0, 0.0],
                    ..group.bolt
                },
                ..group.clone()
            })
            .code,
            ErrorCode::LimitExceeded
        );
        for field in [
            BoltSpec {
                diameter_mm: f64::NAN,
                ..group.bolt
            },
            BoltSpec {
                origin_mm: [0.0, f64::INFINITY, 0.0],
                ..group.bolt
            },
        ] {
            let e = refused(CreateBolt {
                bolt: field,
                ..group.clone()
            });
            assert_eq!(e.code, ErrorCode::NonFiniteNumber, "{}", e.field);
        }
        let e = refused(CreateBolt {
            bolt: BoltSpec {
                direction_mm: [2.0, 0.0, 0.0],
                ..group.bolt
            },
            ..group.clone()
        });
        assert_eq!(e.code, ErrorCode::InvalidArgument);
        assert_eq!(e.field, "direction_mm");
        assert_eq!(
            refused(CreateBolt {
                name: String::new(),
                ..group.clone()
            })
            .code,
            ErrorCode::InvalidArgument
        );
        // Signed zero and an equivalent unit direction fingerprint the same.
        let mut zero = bolt();
        zero.bolt.origin_mm[0] = -0.0;
        assert_eq!(zero.content_fingerprint().unwrap(), base);
        assert_eq!(group.clone().content_fingerprint().unwrap(), base);
    }

    /// A washered bolt definition and the digest standing in for its pinned content.
    fn bolt_group_inputs() -> BoltGroupInputs {
        let fastener = FastenerSpec {
            designation: Some("M16".into()),
            standard: None,
            grade: None,
            display_name: None,
            kind: crate::model::fastener::FastenerKind::Bolt,
            head_kind: crate::model::fastener::HeadKind::Hex,
            nominal_diameter_mm: 16.0,
            head_across_flats_mm: 24.0,
            head_height_mm: 10.0,
            nut_across_flats_mm: Some(24.0),
            nut_height_mm: Some(14.8),
            washer: Some(crate::model::fastener::WasherSpec {
                outer_diameter_mm: 30.0,
                inner_diameter_mm: 17.0,
                thickness_mm: 3.0,
            }),
            hole_clearance_mm: 2.0,
            lengths_mm: vec![45.0, 50.0, 60.0, 80.0],
            thread_protrusion_mm: 5.0,
            washer_under_head: true,
            washer_under_nut: true,
            hole_mode: crate::model::fastener::HoleMode::Generate,
            mass_each_kg: None,
        };
        fastener.validate().unwrap();
        BoltGroupInputs {
            row_spacings_mm: Vec::new(),
            parts: vec![id(2), id(3)],
            fastener: Some(GroupFastener {
                digest: ContentDigest::from_bytes([7u8; 32]),
                spec: fastener,
            }),
            cut_depth_mm: None,
            hole_diameter_mm: None,
            hole_type: crate::model::fastener::HoleType::Round,
            point1_mm: [0.0, 0.0, 0.0],
            point2_mm: [400.0, 0.0, 0.0],
            plane_normal_mm: [0.0, 0.0, 1.0],
            rotation_rad: 0.0,
            on_plane_mm: 0.0,
            depth_mm: 0.0,
            offset_start_mm: 50.0,
            spacing: BoltSpacing::Spacings(vec![80.0, 90.0]),
            washer_under_head: None,
            washer_under_nut: None,
            length: BoltLength::Auto,
            hole_mode: None,
            hole_clearance_mm: None,
        }
    }

    #[test]
    fn bolt_group_inputs_admit_two_parts_spacings_and_generators() {
        let inputs = bolt_group_inputs();
        assert!(inputs.validate_arguments().is_ok());
        let group = CreateBoltGroup {
            new_id: id(1),
            name: "G1".into(),
            inputs: inputs.clone(),
        };
        assert!(group.validate_arguments().is_ok());
        let base = group.content_fingerprint().unwrap();
        assert!(
            UpdateBoltGroup {
                target_id: id(1),
                name: None,
                inputs: inputs.clone(),
            }
            .validate_arguments()
            .is_ok()
        );
        // The label is part of the edit's content: a rename under a retried operation id is
        // reuse, never a silent replay.
        assert_ne!(
            UpdateBoltGroup {
                target_id: id(1),
                name: Some("G9".into()),
                inputs: inputs.clone(),
            }
            .content_fingerprint()
            .unwrap(),
            UpdateBoltGroup {
                target_id: id(1),
                name: None,
                inputs: inputs.clone(),
            }
            .content_fingerprint()
            .unwrap()
        );
        // Every input and the part order are part of the content; equal inputs are equal.
        let variant = |mutate: &dyn Fn(&mut BoltGroupInputs)| {
            let mut v = inputs.clone();
            mutate(&mut v);
            CreateBoltGroup {
                new_id: id(1),
                name: "G1".into(),
                inputs: v,
            }
            .content_fingerprint()
            .unwrap()
        };
        for different in [
            variant(&|v| v.parts.reverse()),
            variant(&|v| v.point2_mm = [500.0, 0.0, 0.0]),
            variant(&|v| v.rotation_rad = 1.5),
            variant(&|v| v.on_plane_mm = 10.0),
            variant(&|v| v.depth_mm = -4.0),
            variant(&|v| v.offset_start_mm = 60.0),
            variant(&|v| {
                v.spacing = BoltSpacing::Pitch {
                    count: 3,
                    pitch_mm: 80.0,
                }
            }),
            variant(&|v| {
                v.spacing = BoltSpacing::OffsetEnd {
                    count: 3,
                    offset_end_mm: 50.0,
                }
            }),
            variant(&|v| v.washer_under_head = Some(false)),
            variant(&|v| v.length = BoltLength::Fixed(50.0)),
            variant(&|v| v.hole_mode = Some(crate::model::fastener::HoleMode::None)),
            variant(&|v| v.hole_clearance_mm = Some(3.0)),
            variant(&|v| {
                if let Some(fastener) = v.fastener.as_mut() {
                    fastener.digest = ContentDigest::from_bytes([8u8; 32]);
                }
            }),
            variant(&|v| {
                v.hole_type = crate::model::fastener::HoleType::Slotted {
                    length_mm: 40.0,
                    axis: crate::model::fastener::SlotAxis::X,
                };
            }),
            variant(&|v| {
                v.hole_type = crate::model::fastener::HoleType::Slotted {
                    length_mm: 40.0,
                    axis: crate::model::fastener::SlotAxis::Y,
                };
            }),
            variant(&|v| {
                v.fastener = None;
                v.hole_mode = None;
                v.hole_clearance_mm = None;
                v.washer_under_head = None;
                v.washer_under_nut = None;
                v.hole_diameter_mm = Some(22.0);
            }),
        ] {
            assert_ne!(different, base);
        }
        // The hole defaults follow the definition: a bolt generates, a screw does not, and an
        // absent clearance takes the definition's.
        assert_eq!(
            inputs.resolved_hole_mode(),
            crate::model::fastener::HoleMode::Generate
        );
        assert_eq!(inputs.resolved_hole_clearance_mm(), Some(2.0));
        let mut screw = inputs.clone();
        screw.fastener.as_mut().unwrap().spec.kind = crate::model::fastener::FastenerKind::Screw;
        screw.fastener.as_mut().unwrap().spec.nut_across_flats_mm = None;
        screw.fastener.as_mut().unwrap().spec.nut_height_mm = None;
        screw.fastener.as_mut().unwrap().spec.washer_under_nut = false;
        screw.fastener.as_mut().unwrap().spec.validate().unwrap();
        assert_eq!(
            screw.resolved_hole_mode(),
            crate::model::fastener::HoleMode::None
        );
        screw.hole_mode = Some(crate::model::fastener::HoleMode::Generate);
        assert_eq!(
            screw.resolved_hole_mode(),
            crate::model::fastener::HoleMode::Generate
        );
        screw.hole_clearance_mm = Some(1.0);
        assert_eq!(screw.resolved_hole_clearance_mm(), Some(1.0));
        assert_eq!(
            CreateBoltGroup {
                new_id: id(1),
                name: "G1".into(),
                inputs: inputs.clone(),
            }
            .content_fingerprint()
            .unwrap(),
            base
        );
    }

    #[test]
    fn an_anchor_takes_a_fixed_length_and_generates_its_holes() {
        use crate::model::fastener::HoleMode;
        let mut inputs = bolt_group_inputs();
        let fastener = inputs.fastener.as_mut().expect("a fastener");
        fastener.spec.kind = crate::model::fastener::FastenerKind::Anchor;
        // An anchor has no head: its head values are its nut.
        fastener.spec.head_height_mm = 14.8;
        assert_eq!(inputs.resolved_hole_mode(), HoleMode::Generate);
        // `auto` would pick the shortest rod that passes the plate, holding nothing.
        let refused = inputs
            .validate_arguments()
            .expect_err("an automatic length");
        assert_eq!(
            (refused.code, refused.field),
            (ErrorCode::InvalidArgument, "length_mm")
        );
        inputs.length = BoltLength::Fixed(80.0);
        assert_eq!(inputs.validate_arguments().map_err(|e| e.field), Ok(()));
    }

    #[test]
    fn bolt_group_inputs_refusals_name_their_field() {
        let field = |mutate: &dyn Fn(&mut BoltGroupInputs)| {
            let mut v = bolt_group_inputs();
            mutate(&mut v);
            v.validate_arguments().unwrap_err().field
        };
        assert_eq!(
            field(&|v| v.parts = Vec::new()),
            "parts",
            "a group holds at least one part"
        );
        // One part is a group placed in a single part (anchor or erection holes).
        let mut single = bolt_group_inputs();
        single.parts = vec![id(2)];
        assert!(single.validate_arguments().is_ok());
        assert_eq!(
            field(&|v| v.parts = vec![id(2), id(2)]),
            "parts",
            "parts are distinct"
        );
        assert_eq!(field(&|v| v.point2_mm = v.point1_mm), "point2_mm");
        assert_eq!(
            field(&|v| v.plane_normal_mm = [0.0, 0.0, 2.0]),
            "plane_normal_mm"
        );
        assert_eq!(field(&|v| v.rotation_rad = f64::NAN), "rotation_rad");
        assert_eq!(
            field(&|v| v.offset_start_mm = -1.0),
            "offset_start_mm",
            "the offset start is a distance"
        );
        assert_eq!(
            field(&|v| v.spacing = BoltSpacing::Spacings(vec![0.0])),
            "spacings_mm"
        );
        assert_eq!(
            field(&|v| v.spacing = BoltSpacing::Pitch {
                count: 0,
                pitch_mm: 80.0
            }),
            "count"
        );
        assert_eq!(
            field(&|v| v.spacing = BoltSpacing::OffsetEnd {
                count: 1,
                offset_end_mm: 50.0
            }),
            "count",
            "an offset end needs a row"
        );
        assert_eq!(
            field(&|v| v.length = BoltLength::Fixed(55.0)),
            "length_mm",
            "a fixed length is listed"
        );
        assert_eq!(
            field(&|v| v.hole_clearance_mm = Some(-1.0)),
            "hole_clearance_mm"
        );
        assert_eq!(
            field(&|v| v.hole_clearance_mm = Some(f64::NAN)),
            "hole_clearance_mm"
        );
        // A fitted hole (zero clearance) and a positive one are admitted.
        let mut v = bolt_group_inputs();
        v.length = BoltLength::Fixed(50.0);
        v.hole_clearance_mm = Some(0.0);
        assert!(v.validate_arguments().is_ok());
    }

    #[test]
    fn a_level_patch_counts_as_a_change_and_is_part_of_the_fingerprint() {
        let patch = |level| UpdateElement {
            target_id: id(5),
            patch: ElementPatch {
                level,
                ..ElementPatch::default()
            },
        };
        assert!(patch(Some(Some(id(9)))).validate_arguments().is_ok());
        assert!(patch(Some(None)).validate_arguments().is_ok());
        assert_eq!(
            patch(None).validate_arguments().unwrap_err().code,
            ErrorCode::InvalidArgument
        );
        let set = patch(Some(Some(id(9)))).content_fingerprint().unwrap();
        let other = patch(Some(Some(id(10)))).content_fingerprint().unwrap();
        let clear = patch(Some(None)).content_fingerprint().unwrap();
        assert!(set != other && set != clear && other != clear);
    }

    fn linear(distance_mm: f64) -> ArrayStep {
        ArrayStep::Linear {
            direction: [1.0, 0.0, 0.0],
            distances_mm: vec![distance_mm; 2],
        }
    }

    fn polar(angle_rad: f64) -> ArrayStep {
        ArrayStep::Polar {
            point_mm: [0.0; 3],
            axis: [0.0, 0.0, 1.0],
            angle_rad,
        }
    }

    fn array(step: ArrayStep) -> ArrayElements {
        ArrayElements {
            source_id: id(5),
            name: Some("Rung".into()),
            new_ids: vec![id(6), id(7)],
            step,
        }
    }

    #[test]
    fn array_elements_admission_refuses_the_limits_and_pins_its_v2_fingerprint() {
        assert!(array(linear(600.0)).validate_arguments().is_ok());
        assert!(
            array(polar(core::f64::consts::FRAC_PI_2))
                .validate_arguments()
                .is_ok()
        );
        let error = |command: ArrayElements| {
            let error = command.validate_arguments().unwrap_err();
            (error.code, error.field)
        };
        // The copy count is one to MAX_ARRAY_COPIES, all distinct and different from the source.
        let many: Vec<ElementId> = (0..=MAX_ARRAY_COPIES).map(|i| id(i as u8 + 30)).collect();
        assert_eq!(
            error(ArrayElements {
                new_ids: Vec::new(),
                ..array(linear(600.0))
            }),
            (ErrorCode::LimitExceeded, "new_ids")
        );
        assert_eq!(
            error(ArrayElements {
                new_ids: many,
                ..array(linear(600.0))
            }),
            (ErrorCode::LimitExceeded, "new_ids")
        );
        assert_eq!(
            error(ArrayElements {
                new_ids: vec![id(5), id(6)],
                ..array(linear(600.0))
            }),
            (ErrorCode::DuplicateId, "new_ids")
        );
        assert_eq!(
            error(ArrayElements {
                new_ids: vec![id(6), id(6)],
                ..array(linear(600.0))
            }),
            (ErrorCode::DuplicateId, "new_ids")
        );
        assert_eq!(
            error(ArrayElements {
                name: Some(String::new()),
                ..array(linear(600.0))
            }),
            (ErrorCode::InvalidArgument, "name")
        );
        // A linear step: finite values, a nonzero direction, a positive spacing in the cap.
        let nan = |mut values: [f64; 3], at: usize| {
            values[at] = f64::NAN;
            values
        };
        assert_eq!(
            error(ArrayElements {
                step: ArrayStep::Linear {
                    direction: nan([1.0, 0.0, 0.0], 2),
                    distances_mm: vec![600.0; 2],
                },
                ..array(linear(600.0))
            }),
            (ErrorCode::NonFiniteNumber, "step")
        );
        assert_eq!(
            error(ArrayElements {
                step: ArrayStep::Linear {
                    direction: [0.0; 3],
                    distances_mm: vec![600.0; 2],
                },
                ..array(linear(600.0))
            }),
            (ErrorCode::InvalidArgument, "step")
        );
        for spacing in [0.0, -600.0, COORDINATE_CAP_MM + 1.0] {
            assert_eq!(
                error(array(linear(spacing))).0,
                ErrorCode::LimitExceeded,
                "spacing {spacing}"
            );
        }
        assert_eq!(
            error(ArrayElements {
                new_ids: vec![id(6)],
                ..array(linear(600.0))
            }),
            (ErrorCode::InvalidArgument, "step"),
            "one distance per copy"
        );
        // A polar step: finite values, a nonzero axis, a nonzero angle in the rotation cap.
        assert_eq!(
            error(ArrayElements {
                step: ArrayStep::Polar {
                    point_mm: nan([0.0; 3], 1),
                    axis: [0.0, 0.0, 1.0],
                    angle_rad: core::f64::consts::FRAC_PI_2,
                },
                ..array(polar(core::f64::consts::FRAC_PI_2))
            }),
            (ErrorCode::NonFiniteNumber, "step")
        );
        assert_eq!(
            error(ArrayElements {
                step: ArrayStep::Polar {
                    point_mm: [0.0; 3],
                    axis: nan([0.0, 0.0, 1.0], 0),
                    angle_rad: f64::NAN,
                },
                ..array(polar(core::f64::consts::FRAC_PI_2))
            }),
            (ErrorCode::NonFiniteNumber, "step")
        );
        assert_eq!(
            error(ArrayElements {
                step: ArrayStep::Polar {
                    point_mm: [0.0; 3],
                    axis: [0.0; 3],
                    angle_rad: core::f64::consts::FRAC_PI_2,
                },
                ..array(polar(core::f64::consts::FRAC_PI_2))
            }),
            (ErrorCode::InvalidArgument, "step")
        );
        for angle in [0.0, ROLL_CAP_RAD + 0.1, -ROLL_CAP_RAD - 0.1] {
            assert_eq!(
                error(array(polar(angle))).0,
                ErrorCode::LimitExceeded,
                "angle {angle}"
            );
        }
        // The `T03/ArrayElements/v2` bytes are pinned: a stored journal replay compares its
        // fingerprints against them, so a silent layout change would be an `OP_ID_REUSE`
        // waiting to happen and stops here instead. One digest per step kind.
        let pinned: &[(&str, &str, ArrayElements)] = &[
            (
                "linear",
                "509a050970ba3faa808fd01be9f78788339e0f3c9e1a4c6faf9e72fb00ccae7e",
                array(linear(600.0)),
            ),
            (
                "polar",
                "222bc9cfee4ddd012d8313d5c8fe4ea0a705650ba700e33c88988500dd692c52",
                array(polar(core::f64::consts::FRAC_PI_2)),
            ),
        ];
        for (name, expected, command) in pinned {
            assert_eq!(
                &command.clone().content_fingerprint().unwrap().to_string(),
                expected,
                "step {name}"
            );
        }
        // Every distinct argument changes the digest; a clone keeps it.
        let base = array(linear(600.0)).content_fingerprint().unwrap();
        let polar_base = array(polar(core::f64::consts::FRAC_PI_2))
            .content_fingerprint()
            .unwrap();
        assert_eq!(array(linear(600.0)).content_fingerprint().unwrap(), base);
        for changed in [
            ArrayElements {
                source_id: id(8),
                ..array(linear(600.0))
            },
            ArrayElements {
                name: None,
                ..array(linear(600.0))
            },
            ArrayElements {
                name: Some("Riser".into()),
                ..array(linear(600.0))
            },
            ArrayElements {
                new_ids: vec![id(6), id(9)],
                ..array(linear(600.0))
            },
            ArrayElements {
                new_ids: vec![id(6), id(7), id(9)],
                ..array(ArrayStep::Linear {
                    direction: [1.0, 0.0, 0.0],
                    distances_mm: vec![600.0; 3],
                })
            },
            array(ArrayStep::Linear {
                direction: [1.0, 0.0, 0.0],
                distances_mm: vec![600.0, 900.0],
            }),
            array(linear(601.0)),
            array(polar(core::f64::consts::FRAC_PI_2)),
        ] {
            assert_ne!(changed.content_fingerprint().unwrap(), base);
        }
        // The direction and the signed angle are part of the bytes.
        let mut direction = array(linear(600.0));
        direction.step = ArrayStep::Linear {
            direction: [0.0, 1.0, 0.0],
            distances_mm: vec![600.0; 2],
        };
        assert_ne!(direction.content_fingerprint().unwrap(), base);
        let flipped = array(polar(-core::f64::consts::FRAC_PI_2));
        assert_ne!(flipped.content_fingerprint().unwrap(), polar_base);
    }

    #[test]
    fn a_relative_transform_patch_takes_no_sibling_transform_absolute_placement_or_path_swap() {
        // The three relative transforms of T03 compose with the current placement, so a patch
        // names at most one of them, no absolute placement field beside it, and no member path
        // replacement beside a mirror (the mirror re-encodes through the stored path).
        fn patch(mutate: impl FnOnce(&mut ElementPatch)) -> UpdateElement {
            let mut patch = ElementPatch::default();
            mutate(&mut patch);
            UpdateElement {
                target_id: id(5),
                patch,
            }
        }
        let rotate = ElementRotate {
            pivot_mm: [0.0; 3],
            axis: [0.0, 0.0, 1.0],
            angle_rad: core::f64::consts::FRAC_PI_2,
        };
        let mirror = ElementMirror {
            point_mm: [0.0; 3],
            normal: [1.0, 0.0, 0.0],
        };
        let code_and_message = |update: UpdateElement| {
            let error = update.validate_arguments().unwrap_err();
            (error.code, error.message)
        };
        // One relative transform alone is admitted.
        assert!(
            patch(|p| p.rotate = Some(rotate))
                .validate_arguments()
                .is_ok()
        );
        assert!(
            patch(|p| p.mirror = Some(mirror))
                .validate_arguments()
                .is_ok()
        );
        assert!(
            patch(|p| p.move_mm = Some([10.0, 0.0, -5.0]))
                .validate_arguments()
                .is_ok()
        );
        // A transform composes with the placement, so absolute placement fields are refused.
        for mutate in [
            |p: &mut ElementPatch| p.translation_mm = Some([5.0; 3]),
            |p: &mut ElementPatch| p.orientation_xyzw = Some([0.0, 0.0, 0.0, 1.0]),
        ] {
            assert_eq!(
                code_and_message(patch(|p| {
                    p.rotate = Some(rotate);
                    mutate(p);
                })),
                (
                    ErrorCode::InvalidArgument,
                    "a relative transform takes no absolute placement fields"
                ),
            );
        }
        // Two transforms in one patch are refused; compose them with two updates.
        for (name, mutate) in [
            ("rotate+mirror", None),
            ("rotate+move", Some([10.0, 0.0, -5.0])),
        ] {
            assert_eq!(
                code_and_message(patch(|p| {
                    p.rotate = Some(rotate);
                    match mutate {
                        Some(offset) => p.move_mm = Some(offset),
                        None => p.mirror = Some(mirror),
                    }
                })),
                (
                    ErrorCode::InvalidArgument,
                    "relative transforms are separate patches; compose them with two updates"
                ),
                "{name}"
            );
        }
        assert_eq!(
            code_and_message(patch(|p| {
                p.mirror = Some(mirror);
                p.move_mm = Some([10.0, 0.0, -5.0]);
            })),
            (
                ErrorCode::InvalidArgument,
                "relative transforms are separate patches; compose them with two updates"
            ),
        );
        // A mirror re-encodes through the stored path: a path replacement in the same patch
        // would mirror through one path and re-encode through another.
        assert_eq!(
            code_and_message(patch(|p| {
                p.mirror = Some(mirror);
                p.member.axis_points_mm = Some(vec![[0.0; 3], [1000.0, 0.0, 0.0]]);
            })),
            (
                ErrorCode::InvalidArgument,
                "a mirror takes no path replacement in the same patch"
            ),
        );
        // A transform is not a placement field: non-positional fields ride along.
        let combined = patch(|p| {
            p.rotate = Some(rotate);
            p.name = Some("Turned".into());
            p.plate.thickness_mm = Some(12.0);
        });
        assert!(combined.validate_arguments().is_ok());
        // The transform arguments carry their own rules through the patch admission.
        assert_eq!(
            code_and_message(patch(|p| {
                p.rotate = Some(ElementRotate {
                    pivot_mm: [0.0; 3],
                    axis: [0.0; 3],
                    angle_rad: core::f64::consts::FRAC_PI_2,
                });
            })),
            (
                ErrorCode::InvalidArgument,
                "the rotation axis is the zero vector"
            ),
        );
        let capped = |angle_rad: f64| {
            patch(|p| {
                p.rotate = Some(ElementRotate {
                    pivot_mm: [0.0; 3],
                    axis: [0.0, 0.0, 1.0],
                    angle_rad,
                })
            })
            .validate_arguments()
            .unwrap_err()
            .code
        };
        assert_eq!(capped(ROLL_CAP_RAD + 0.1), ErrorCode::LimitExceeded);
        assert_eq!(capped(f64::NAN), ErrorCode::NonFiniteNumber);
        assert_eq!(
            code_and_message(patch(|p| {
                p.mirror = Some(ElementMirror {
                    point_mm: [0.0; 3],
                    normal: [0.0; 3],
                });
            })),
            (
                ErrorCode::InvalidArgument,
                "the mirror normal is the zero vector"
            ),
        );
        let move_error = patch(|p| p.move_mm = Some([f64::NAN, 0.0, 0.0]))
            .validate_arguments()
            .unwrap_err();
        assert_eq!(move_error.code, ErrorCode::NonFiniteNumber);
        assert_eq!(move_error.field, "move_mm");
        assert_eq!(move_error.rule_id, Some("DV-ATTR-003"));
    }

    /// Pins the identities `derived_op_id` derives. The bolt adapter derived its generated
    /// holes' identities with the same rule before it moved here, so records that stores
    /// already hold keep their identities only while these values stay put.
    #[test]
    fn a_derived_record_identity_is_pinned() {
        let op = OpId::parse("019a7bf0-0000-7000-8000-0000000000c0").unwrap();
        for (index, expected) in [
            (0_usize, "019a7bf0-0000-73de-bf9a-6578ba57ad2a"),
            (1, "019a7bf0-0000-7e07-9b1c-174026556f29"),
            (2, "019a7bf0-0000-7395-9847-50c957c22847"),
            (17, "019a7bf0-0000-7ea5-92ab-cdc9630292fa"),
        ] {
            assert_eq!(
                derived_op_id(op, index).unwrap().to_string(),
                expected,
                "index {index}"
            );
        }
    }

    /// Pins the `A10/CutByPass/v1` bytes and the argument rules of the directional pass: a
    /// changed byte layout here would replay an accepted pass as `OP_ID_REUSE`.
    #[test]
    fn the_cut_by_pass_v1_fingerprint_is_pinned_and_its_arguments_are_admitted() {
        let pass = CutByPass {
            target_id: id(5),
            operation_id: OpId::parse("019a7bf0-0000-7000-8000-0000000000c0").unwrap(),
            point_mm: [250.0, 400.0, 1.0],
            direction: [0.0, 0.0, -1.0],
            depth_mm: 12.5,
            diameter_mm: 22.0,
        };
        let base = pass.content_fingerprint().unwrap();
        assert_eq!(
            base.to_string(),
            "e6cb5ffbf6fcb599a636450d7a7e22bb08fa7cdd6147d98f02661d6352db31f2"
        );
        // Every distinct argument changes the digest.
        for changed in [
            CutByPass {
                target_id: id(6),
                ..pass
            },
            CutByPass {
                operation_id: OpId::parse("019a7bf0-0000-7000-8000-0000000000c1").unwrap(),
                ..pass
            },
            CutByPass {
                point_mm: [250.0, 401.0, 1.0],
                ..pass
            },
            CutByPass {
                direction: [0.0, 0.0, 1.0],
                ..pass
            },
            CutByPass {
                depth_mm: 12.6,
                ..pass
            },
            CutByPass {
                diameter_mm: 23.0,
                ..pass
            },
        ] {
            assert_ne!(changed.content_fingerprint().unwrap(), base);
        }
        // A unit direction, a positive depth and diameter within the cap, a finite point.
        let field = |pass: CutByPass| pass.validate_arguments().unwrap_err().field;
        let code = |pass: CutByPass| pass.validate_arguments().unwrap_err().code;
        assert_eq!(
            field(CutByPass {
                direction: [0.0, 0.0, 2.0],
                ..pass
            }),
            "direction"
        );
        assert_eq!(
            field(CutByPass {
                depth_mm: 0.0,
                ..pass
            }),
            "depth_mm"
        );
        assert_eq!(
            field(CutByPass {
                diameter_mm: -1.0,
                ..pass
            }),
            "diameter_mm"
        );
        assert_eq!(
            code(CutByPass {
                point_mm: [f64::NAN, 0.0, 0.0],
                ..pass
            }),
            ErrorCode::NonFiniteNumber
        );
        assert_eq!(
            code(CutByPass {
                depth_mm: DIMENSION_CAP_MM + 1.0,
                ..pass
            }),
            ErrorCode::LimitExceeded
        );
        assert!(pass.validate_arguments().is_ok());
    }

    /// Pins the `A10/BendPlate/v1` and `A11/CreateLoftedPlate/v1` bytes: the digests of one
    /// command per stored layout (fold, cylinder roll, cone roll, loft). The engines compare a
    /// replayed command's digest against the stored one, so a changed byte layout here is an
    /// `OP_ID_REUSE` waiting to happen and stops the suite instead.
    #[test]
    fn the_bend_plate_and_lofted_plate_v1_fingerprints_are_pinned() {
        let bend = |spec| BendPlate {
            target_id: id(5),
            operation_id: OpId::parse("019a7bf0-0000-7000-8000-0000000000b0").unwrap(),
            spec,
        };
        let fold = BendSpec::Fold {
            a_mm: [250.0, 0.0, 0.0],
            b_mm: [250.0, 500.0, 0.0],
            radius_mm: 5.0,
            angle_rad: core::f64::consts::FRAC_PI_2,
        };
        let cylinder = BendSpec::Roll {
            a_mm: [0.0, 0.0, 0.0],
            b_mm: [100.0, 0.0, 0.0],
            radius_mm: 8.0,
            radius_b_mm: None,
        };
        let cone = BendSpec::Roll {
            a_mm: [0.0, 0.0, 0.0],
            b_mm: [100.0, 0.0, 0.0],
            radius_mm: 8.0,
            radius_b_mm: Some(12.0),
        };
        let pinned: &[(&str, &str, BendPlate)] = &[
            (
                "fold",
                "419f742838fc0e294f813a05e1c60e257052eac558dada88c4140c51578d9d3c",
                bend(fold),
            ),
            (
                "roll_cylinder",
                "2afe99ee8e1df6d1a91a332e54c375f8b8ca9a88cb96c02a56275920db7d2c4a",
                bend(cylinder),
            ),
            (
                "roll_cone",
                "f2b7860c675793653051166aa3a220c4c8798e42455085c2110d95c272b76e36",
                bend(cone),
            ),
        ];
        for (name, expected, command) in pinned {
            assert_eq!(
                &command.clone().content_fingerprint().unwrap().to_string(),
                expected,
                "layout {name}"
            );
        }
        // Every distinct argument changes the digest; the fold and the two rolls differ.
        let base = bend(fold).content_fingerprint().unwrap();
        for changed in [
            BendPlate {
                target_id: id(6),
                ..bend(fold)
            },
            BendPlate {
                operation_id: OpId::parse("019a7bf0-0000-7000-8000-0000000000b1").unwrap(),
                ..bend(fold)
            },
            bend(cylinder),
            bend(cone),
            BendPlate {
                spec: BendSpec::Fold {
                    a_mm: [250.0, 0.0, 0.0],
                    b_mm: [250.0, 500.0, 0.0],
                    radius_mm: 5.0,
                    angle_rad: -core::f64::consts::FRAC_PI_2,
                },
                ..bend(fold)
            },
            BendPlate {
                spec: BendSpec::Fold {
                    a_mm: [250.0, 0.0, 0.0],
                    b_mm: [250.0, 500.0, 0.0],
                    radius_mm: 6.0,
                    angle_rad: core::f64::consts::FRAC_PI_2,
                },
                ..bend(fold)
            },
        ] {
            assert_ne!(changed.content_fingerprint().unwrap(), base);
        }
        // The argument rules of a bend, independent of the plate: a positive radius, a fold
        // angle in the open range (-pi, pi), two distinct line points, and a cone whose two
        // radii differ (an equal-radius cone would read back as a cylinder on replay).
        let code = |spec: BendSpec| spec.validate().unwrap_err().code;
        assert!(fold.validate().is_ok());
        assert!(cylinder.validate().is_ok());
        assert!(cone.validate().is_ok());
        for spec in [
            BendSpec::Fold {
                a_mm: [250.0, 0.0, 0.0],
                b_mm: [250.0, 500.0, 0.0],
                radius_mm: 0.0,
                angle_rad: core::f64::consts::FRAC_PI_2,
            },
            BendSpec::Roll {
                a_mm: [0.0, 0.0, 0.0],
                b_mm: [100.0, 0.0, 0.0],
                radius_mm: -8.0,
                radius_b_mm: None,
            },
        ] {
            assert_eq!(code(spec), ErrorCode::InvalidArgument);
        }
        for angle in [0.0, core::f64::consts::PI, -core::f64::consts::PI] {
            assert_eq!(
                code(BendSpec::Fold {
                    a_mm: [250.0, 0.0, 0.0],
                    b_mm: [250.0, 500.0, 0.0],
                    radius_mm: 5.0,
                    angle_rad: angle,
                }),
                ErrorCode::InvalidArgument,
                "angle {angle}"
            );
        }
        assert_eq!(
            code(BendSpec::Fold {
                a_mm: [250.0, 0.0, 0.0],
                b_mm: [250.0, 0.0, 0.0],
                radius_mm: 5.0,
                angle_rad: core::f64::consts::FRAC_PI_2,
            }),
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            code(BendSpec::Fold {
                a_mm: [f64::NAN, 0.0, 0.0],
                b_mm: [250.0, 500.0, 0.0],
                radius_mm: 5.0,
                angle_rad: core::f64::consts::FRAC_PI_2,
            }),
            ErrorCode::NonFiniteNumber
        );
        assert_eq!(
            code(BendSpec::Roll {
                a_mm: [0.0, 0.0, 0.0],
                b_mm: [100.0, 0.0, 0.0],
                radius_mm: 8.0,
                radius_b_mm: Some(8.0),
            }),
            ErrorCode::InvalidArgument
        );
        assert_eq!(
            code(BendSpec::Fold {
                a_mm: [250.0, 0.0, 0.0],
                b_mm: [250.0, 500.0, 0.0],
                radius_mm: DIMENSION_CAP_MM + 1.0,
                angle_rad: core::f64::consts::FRAC_PI_2,
            }),
            ErrorCode::LimitExceeded
        );
        // The lofted-plate digest: one command per layout, then its distinct arguments.
        let loft = CreateLoftedPlate {
            new_id: id(7),
            name: "Transition".into(),
            class: 3,
            start_points_mm: vec![
                [0.0, 0.0, 0.0],
                [600.0, 0.0, 0.0],
                [600.0, 400.0, 0.0],
                [0.0, 400.0, 0.0],
            ],
            end_points_mm: vec![
                [100.0, 100.0, 1200.0],
                [500.0, 100.0, 1200.0],
                [500.0, 300.0, 1200.0],
                [100.0, 300.0, 1200.0],
            ],
            placement: Placement::IDENTITY,
            material_digest: None,
        };
        assert!(loft.validate_arguments().is_ok());
        assert_eq!(
            loft.clone().content_fingerprint().unwrap().to_string(),
            "f4b517785689ed63dfd445615fadeeeb2043d5031f053a38a703bcc4666a185c"
        );
        let material = Sha256::digest(b"material").unwrap();
        let loft_base = loft.content_fingerprint().unwrap();
        for changed in [
            CreateLoftedPlate {
                new_id: id(8),
                ..loft.clone()
            },
            CreateLoftedPlate {
                name: "Reducer".into(),
                ..loft.clone()
            },
            CreateLoftedPlate {
                class: 0,
                ..loft.clone()
            },
            CreateLoftedPlate {
                start_points_mm: vec![
                    [0.0, 0.0, 0.0],
                    [600.0, 0.0, 0.0],
                    [600.0, 400.0, 0.0],
                    [1.0, 400.0, 0.0],
                ],
                ..loft.clone()
            },
            CreateLoftedPlate {
                end_points_mm: vec![
                    [100.0, 100.0, 1200.0],
                    [500.0, 100.0, 1200.0],
                    [500.0, 300.0, 1200.0],
                    [100.0, 300.0, 1201.0],
                ],
                ..loft.clone()
            },
            CreateLoftedPlate {
                placement: Placement {
                    translation_mm: [10.0, 0.0, 0.0],
                    orientation_xyzw: [0.0, 0.0, 0.0, 1.0],
                },
                ..loft.clone()
            },
            CreateLoftedPlate {
                material_digest: Some(material),
                ..loft.clone()
            },
        ] {
            assert_ne!(changed.content_fingerprint().unwrap(), loft_base, "loft");
        }
        assert_ne!(
            loft.content_fingerprint().unwrap(),
            bend(fold).content_fingerprint().unwrap()
        );
        // The loft argument rules: the label rule, three to 1024 points per contour, the same
        // vertex count, finiteness, the coordinate cap and the placement rules.
        let loft_error = |loft: CreateLoftedPlate| {
            let error = loft.validate_arguments().unwrap_err();
            (error.code, error.field.to_owned())
        };
        assert_eq!(
            loft_error(CreateLoftedPlate {
                name: String::new(),
                ..loft.clone()
            }),
            (ErrorCode::InvalidArgument, "name".to_owned())
        );
        assert_eq!(
            loft_error(CreateLoftedPlate {
                start_points_mm: vec![[0.0; 3], [600.0, 0.0, 0.0]],
                end_points_mm: vec![[100.0; 3], [500.0, 100.0, 1200.0]],
                ..loft.clone()
            }),
            (ErrorCode::InvalidArgument, "start_points_mm".to_owned())
        );
        assert_eq!(
            loft_error(CreateLoftedPlate {
                end_points_mm: loft.end_points_mm[..3].to_vec(),
                ..loft.clone()
            }),
            (ErrorCode::InvalidArgument, "end_points_mm".to_owned())
        );
        assert_eq!(
            loft_error(CreateLoftedPlate {
                start_points_mm: vec![[0.0; 3]; CONTOUR_POINT_CAP + 1],
                end_points_mm: vec![[0.0; 3]; CONTOUR_POINT_CAP + 1],
                ..loft.clone()
            }),
            (ErrorCode::LimitExceeded, "start_points_mm".to_owned())
        );
        let mut nan_start = loft.start_points_mm.clone();
        nan_start[0][2] = f64::NAN;
        assert_eq!(
            loft_error(CreateLoftedPlate {
                start_points_mm: nan_start,
                ..loft.clone()
            }),
            (ErrorCode::NonFiniteNumber, "start_points_mm".to_owned())
        );
        let mut far_start = loft.start_points_mm.clone();
        far_start[0][0] = COORDINATE_CAP_MM + 1.0;
        assert_eq!(
            loft_error(CreateLoftedPlate {
                start_points_mm: far_start,
                ..loft.clone()
            }),
            (ErrorCode::LimitExceeded, "start_points_mm".to_owned())
        );
        let mut nan_placement = loft.clone();
        nan_placement.placement.translation_mm = [f64::NAN, 0.0, 0.0];
        assert_eq!(
            loft_error(nan_placement),
            (
                ErrorCode::NonFiniteNumber,
                "placement.translation_mm".to_owned()
            )
        );
    }

    #[test]
    fn a_hole_group_names_no_fastener_and_gives_its_own_diameter() {
        use crate::model::fastener::{HoleMode, HoleType, SlotAxis};
        let mut holes = bolt_group_inputs();
        holes.fastener = None;
        holes.washer_under_head = None;
        holes.washer_under_nut = None;
        holes.hole_clearance_mm = None;
        holes.hole_diameter_mm = Some(22.0);
        holes.validate_arguments().unwrap();
        assert_eq!(holes.resolved_hole_mode(), HoleMode::Only);
        assert_eq!(holes.resolved_hole_clearance_mm(), None);
        assert_eq!(holes.resolved_hole_diameter_mm(), 22.0);
        let field = |change: &dyn Fn(&mut BoltGroupInputs)| {
            let mut v = holes.clone();
            change(&mut v);
            v.validate_arguments().unwrap_err().field
        };
        assert_eq!(field(&|v| v.hole_diameter_mm = None), "hole_diameter_mm");
        assert_eq!(
            field(&|v| v.hole_diameter_mm = Some(0.0)),
            "hole_diameter_mm"
        );
        assert_eq!(
            field(&|v| v.hole_mode = Some(HoleMode::Generate)),
            "hole_mode"
        );
        assert_eq!(
            field(&|v| v.hole_clearance_mm = Some(2.0)),
            "hole_clearance_mm"
        );
        assert_eq!(
            field(&|v| v.washer_under_head = Some(true)),
            "washer_under_head"
        );
        assert_eq!(field(&|v| v.length = BoltLength::Fixed(50.0)), "length_mm");
        // A bolt group's hole is its nominal plus clearance: it takes no diameter and no `only`.
        let bolts = bolt_group_inputs();
        let mut sized = bolts.clone();
        sized.hole_diameter_mm = Some(22.0);
        assert_eq!(
            sized.validate_arguments().unwrap_err().field,
            "hole_diameter_mm"
        );
        let mut only = bolts.clone();
        only.hole_mode = Some(HoleMode::Only);
        assert_eq!(only.validate_arguments().unwrap_err().field, "hole_mode");
        // A slot is longer than the hole and needs generated holes.
        let mut slot = holes.clone();
        slot.hole_type = HoleType::Slotted {
            length_mm: 40.0,
            axis: SlotAxis::Y,
        };
        slot.validate_arguments().unwrap();
        let mut stubby = slot.clone();
        stubby.hole_type = HoleType::Slotted {
            length_mm: 22.0,
            axis: SlotAxis::X,
        };
        assert_eq!(
            stubby.validate_arguments().unwrap_err().field,
            "slot_length_mm"
        );
        let mut quiet = bolts;
        quiet.hole_mode = Some(HoleMode::None);
        quiet.hole_type = HoleType::Slotted {
            length_mm: 40.0,
            axis: SlotAxis::X,
        };
        assert_eq!(quiet.validate_arguments().unwrap_err().field, "hole_type");
    }

    #[test]
    fn a_slotted_hole_polygon_is_a_clockwise_stadium_of_the_given_length() {
        let polygon = slotted_hole_polygon([10.0, 5.0], [0.0, 1.0], 22.0, 40.0).unwrap();
        let (mut low, mut high) = ([f64::MAX; 2], [f64::MIN; 2]);
        for point in &polygon {
            for axis in 0..2 {
                low[axis] = low[axis].min(point[axis]);
                high[axis] = high[axis].max(point[axis]);
            }
        }
        // Elongated along +Y: 40 long, 22 wide, centred on the given point.
        assert!((high[1] - low[1] - 40.0).abs() < 1e-9);
        assert!((high[0] - low[0] - 22.0).abs() < 1e-9);
        assert!(((high[1] + low[1]) / 2.0 - 5.0).abs() < 1e-9);
        // Clockwise: the shoelace area is negative and equals the stadium's.
        let twice: f64 = polygon
            .iter()
            .zip(polygon.iter().cycle().skip(1))
            .map(|(a, b)| a[0] * b[1] - b[0] * a[1])
            .sum();
        let exact = 22.0 * 18.0 + core::f64::consts::PI * 11.0 * 11.0;
        assert!(twice < 0.0);
        assert!((-twice / 2.0 - exact).abs() < exact * 0.02);
        assert!(slotted_hole_polygon([0.0; 2], [1.0, 0.0], 22.0, 22.0).is_err());
        assert!(slotted_hole_polygon([0.0; 2], [2.0, 0.0], 22.0, 40.0).is_err());
    }
}

// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Q03 recorded inputs: joint intent and gap requirements as authored model data
//! (contract sections 4 and 5 of `docs/contracts/q03-model-checks-draft-v0.1.md`).
//!
//! W02 adds review notes, missing inputs and decisions. They are separate from geometric
//! checks and preserve their history as immutable records.
//!
//! A Q03 record is an authored element of kind `record` with no engineering body, no material
//! and the identity placement. Its payload is either the declared joint intent — the scope
//! of the joint and the connections the owner declares must join its parts — or the gap
//! requirement of one declared weld connection: the permitted gap range with the tolerance
//! on the comparison. A derived requirement is one value the calculator derived by a pinned
//! rule from stated inputs — the extent of a body along a world axis, or a point of it
//! (contract section 15.5). All are check inputs for `check-model`:
//! the engine never infers them from geometry or from a weld, and only explicit commands
//! create them. A record never blocks export or publication, and deleting it is an explicit
//! `delete-element`.

pub mod review;
use crate::command::{CommandError, label_is_valid};
use crate::digest::{ContentDigest, Sha256};
use crate::error::ErrorCode;
use crate::id::ElementId;
use crate::limits::{COORDINATE_CAP_MM, DIMENSION_CAP_MM};

/// The most records of one project.
pub const MAX_RECORDS: usize = 4096;

/// The most elements of one declared joint scope.
pub const MAX_SCOPE: usize = 256;

/// The most declared connections of one joint intent.
pub const MAX_CONNECTIONS: usize = 256;

/// The most inputs of one derived requirement. The calculator takes no more.
pub const MAX_DERIVED_INPUTS: usize = 24;

/// The longest rule id of one derived requirement, in bytes.
pub const MAX_RULE_BYTES: usize = 64;

/// The longest `NAME=VALUE` entry of one derived requirement, in bytes.
pub const MAX_DERIVED_INPUT_BYTES: usize = 128;

/// The longest result name of one derived requirement, in bytes.
pub const MAX_RESULT_BYTES: usize = 32;

/// A derived requirement is created with a tolerance strictly above this value, in millimetres:
/// half the contact tolerance of the model check (contract sections 7.3 and 15.5). No
/// measurement the check judges is finer, so under a tolerance at or below the floor a body
/// that meets the value exactly stays `indeterminate`. The creation refuses such a tolerance
/// ([`CreateRecord::validate_arguments`]); a stored record that carries one still reads.
pub const DERIVED_TOLERANCE_FLOOR_MM: f64 = 0.25;

/// The declared kind of one connection (contract section 5). Bolted kinds are refused in
/// v0.1 and arrive with the fastener slices, so no variant exists for them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionKind {
    /// The parts must be joined by a weld element.
    Weld,
    /// The parts must be in physical contact within the product tolerance.
    Contact,
}

impl ConnectionKind {
    /// The stored token of the kind.
    pub const fn token(self) -> &'static str {
        match self {
            Self::Weld => "weld",
            Self::Contact => "contact",
        }
    }

    /// The kind of a stored token, and nothing else.
    pub fn of_token(token: &str) -> Option<Self> {
        match token {
            "weld" => Some(Self::Weld),
            "contact" => Some(Self::Contact),
            _ => None,
        }
    }
}

/// One declared connection of a joint intent (contract section 5): two distinct part
/// elements and what the owner declared must join them. Connection notes are not stored
/// in v0.1; the contract marks the note optional.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclaredConnection {
    /// One side of the declared connection.
    pub a: ElementId,
    /// The other side, distinct from `a`.
    pub b: ElementId,
    /// What the owner declared must join the parts.
    pub kind: ConnectionKind,
}

/// The declared joint intent (contract section 5): the elements that form the joint and
/// the connections the owner declares within it. Intent answers only "what did the owner
/// declare must be connected here"; it never infers a connection from contact or contact
/// from a weld.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JointIntent {
    /// The element ids that form the joint, distinct.
    pub scope: Vec<ElementId>,
    /// The declared connections between the joint's parts.
    pub connections: Vec<DeclaredConnection>,
}

/// What the owner recorded a corner-cut requirement for (contract section 4.1). The kind
/// names the purpose of the cut; no supported rule distinguishes them in v0.1, so the
/// kind is provenance carried with the requirement, not a rule selector.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CutPurpose {
    /// Space for the joint at the corner (the sample's case).
    Clearance,
    /// Room to reach the joint beyond an obstruction.
    Access,
}

impl CutPurpose {
    /// The stored token of the purpose.
    pub const fn token(self) -> &'static str {
        match self {
            Self::Clearance => "clearance",
            Self::Access => "access",
        }
    }

    /// The purpose of a stored token, and nothing else.
    pub fn of_token(token: &str) -> Option<Self> {
        match token {
            "clearance" => Some(Self::Clearance),
            "access" => Some(Self::Access),
            _ => None,
        }
    }
}

/// A recorded standalone upper bound on the corner cut (contract section 4.1): the
/// owner's own "no more than X" limit, which replaces the acceptance band's upper edge
/// (the recorded size) when present. No normative upper bound exists, so the bound is
/// never invented — it is only ever this recorded one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UpperBound {
    /// The standalone maximum cut size in millimetres.
    pub max_mm: f64,
    /// The recorded tolerance on that maximum (contract section 7.3).
    pub tolerance_mm: f64,
}

/// The recorded corner-cut requirement of one rib corner (contract section 4.1): the rib
/// element, the two neighbour elements whose surfaces sandwich the corner, the required
/// cut size with its tolerance, an optional standalone upper bound, and the recorded
/// purpose. The corner itself is never stored: on every run the check re-derives the
/// rib's corner adjacent to both neighbours from the final evaluated geometry, and an
/// edit that leaves it ambiguous reports `target_unresolved` instead of retargeting
/// (contract section 4.3). The basis is the owner in v0.1 — no normative corner-cut rule
/// exists — so no basis field is stored, and the record's label carries the owner's note.
#[derive(Debug, Clone, PartialEq)]
pub struct CornerCutRequirement {
    /// The rib element carrying the corner.
    pub target: ElementId,
    /// The two neighbours whose surfaces sandwich the corner, in any order.
    pub neighbours: [ElementId; 2],
    /// The required cut size in millimetres (the sample: 10.0). The acceptance band's
    /// upper edge is this size plus the tolerance, so the recorded size is itself the
    /// upper bound a `CORNER_OVERCUT` verdict uses unless a standalone bound is present.
    pub required_mm: f64,
    /// The recorded tolerance on the comparison (contract section 7.3).
    pub tolerance_mm: f64,
    /// The recorded standalone maximum, when the owner states one.
    pub upper_bound: Option<UpperBound>,
    /// The recorded purpose of the cut.
    pub purpose: CutPurpose,
}

/// The recorded gap requirement of one declared weld connection (contract section 4.1):
/// the permitted local gap range with the tolerance on the comparison. The basis is the
/// owner in v0.1 — no normative permitted-gap rule is supported — so no basis field is
/// stored. `permitted_min_mm` must not exceed `permitted_max_mm`, and two declared
/// connections of one intent never share an unordered pair, so the requirement's pair
/// names at most one declared connection.
#[derive(Debug, Clone, PartialEq)]
pub struct GapRequirement {
    /// One side of the declared weld connection the requirement judges.
    pub a: ElementId,
    /// The other side, distinct from `a`.
    pub b: ElementId,
    /// The permitted minimum local gap in millimetres.
    pub permitted_min_mm: f64,
    /// The permitted maximum local gap in millimetres.
    pub permitted_max_mm: f64,
    /// The recorded tolerance on the comparison (contract section 7.3).
    pub tolerance_mm: f64,
}

/// The world axis a derived requirement measures its target along (contract section 15.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExtentAxis {
    /// World X.
    X,
    /// World Y,
    Y,
    /// World Z.
    Z,
}

impl ExtentAxis {
    /// The stored token of the axis.
    pub const fn token(self) -> &'static str {
        match self {
            Self::X => "x",
            Self::Y => "y",
            Self::Z => "z",
        }
    }

    /// The axis of a stored token, and nothing else.
    pub fn of_token(token: &str) -> Option<Self> {
        match token {
            "x" => Some(Self::X),
            "y" => Some(Self::Y),
            "z" => Some(Self::Z),
            _ => None,
        }
    }
}

/// A point of an element's final evaluated body that a derived requirement measures (contract
/// section 15.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointOf {
    /// Where the member's axis meets the end face of its body at its first axis point.
    AxisStart,
    /// Where the member's axis meets the end face of its body at its second axis point.
    AxisEnd,
    /// The top surface of the body on the vertical line through the recorded point.
    Top,
    /// The underside of the body on the vertical line through the recorded point.
    Underside,
}

impl PointOf {
    /// The stored token of the point.
    pub const fn token(self) -> &'static str {
        match self {
            Self::AxisStart => "axis-start",
            Self::AxisEnd => "axis-end",
            Self::Top => "top",
            Self::Underside => "underside",
        }
    }

    /// The point of a stored token, and nothing else.
    pub fn of_token(token: &str) -> Option<Self> {
        match token {
            "axis-start" => Some(Self::AxisStart),
            "axis-end" => Some(Self::AxisEnd),
            "top" => Some(Self::Top),
            "underside" => Some(Self::Underside),
            _ => None,
        }
    }
}

/// What a derived requirement measures on the target's final evaluated body, and the value
/// it must meet there (contract section 15.5).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DerivedMeasure {
    /// The extent of the body along a world axis: a size in millimetres.
    Extent {
        /// The world axis the body's extent is measured along.
        axis: ExtentAxis,
        /// The derived size in millimetres.
        required_mm: f64,
    },
    /// A point of the body in world millimetres, which the measured point must lie within the
    /// tolerance of.
    Point {
        /// The point of the body that is measured.
        of: PointOf,
        /// The derived point.
        required: [f64; 3],
    },
}

/// The recorded derived requirement (contract section 15.5): one value the calculator derived
/// by a pinned rule from stated inputs, which the target's final evaluated body must meet.
/// The measure says what is measured on that body — the extent along a world axis, or a
/// point of it — and the value it must meet. The rule, the inputs and the result name are
/// what the derivation rests on, and the calculator re-derives the value from them when the
/// requirement is created; it stays the recorded one and is never recomputed or replaced by
/// a check.
#[derive(Debug, Clone, PartialEq)]
pub struct DerivedRequirement {
    /// The element whose final evaluated body carries the derived value.
    pub target: ElementId,
    /// The pinned calculator rule the value was derived by.
    pub rule: String,
    /// The rule's inputs as given, each `NAME=VALUE`.
    pub inputs: Vec<String>,
    /// The name of the rule's result the value is.
    pub result: String,
    /// What the requirement measures on the target's body, and the value it must meet.
    pub measure: DerivedMeasure,
    /// The recorded tolerance on the comparison (contract section 7.3).
    pub tolerance_mm: f64,
    /// What the inputs were read from: the drawing, the catalogue, the video, with their
    /// places. A derivation rests on inputs that were read somewhere, so it is never empty.
    pub read_from: String,
}

/// The fixed role order of the built-in end plate. Geometry and parameters are
/// authoritative on the bound elements, never duplicated as editable metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EndPlate {
    /// Supporting column.
    pub column: ElementId,
    /// Beam at the workshop joint.
    pub beam: ElementId,
    /// Owned plate.
    pub plate: ElementId,
    /// Owned workshop weld.
    pub weld: ElementId,
    /// Owned drilling pattern.
    pub group: ElementId,
}

impl EndPlate {
    /// Stable v1 wire order.
    pub fn roles(self) -> [ElementId; 5] {
        [self.column, self.beam, self.plate, self.weld, self.group]
    }
}

/// One plate a bound end plate owns and drives (issue 947.4): the haunch under the beam, or a
/// stiffener plate. The owner is an [`EndPlate`] record. No size lives here: the plate keeps its
/// own contour, a right triangle or a rectangle with its right angle at the plate's origin, and
/// the weld keeps its contact line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rib {
    /// The end plate record that owns the rib.
    pub owner: ElementId,
    /// The driven plate.
    pub plate: ElementId,
    /// The driven workshop weld from the owner's beam to the plate.
    pub weld: ElementId,
}

impl Rib {
    /// Stable v1 wire order.
    pub fn roles(self) -> [ElementId; 3] {
        [self.owner, self.plate, self.weld]
    }
}

/// The two end plates of one column declared the two sides of one joint (issue 947.4). An edit
/// through this record reaches the rib of each side in the same revision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sides {
    /// The end plate record of the first side.
    pub first: ElementId,
    /// The end plate record of the second side.
    pub second: ElementId,
}

impl Sides {
    /// Stable v1 wire order.
    pub fn roles(self) -> [ElementId; 2] {
        [self.first, self.second]
    }
}

/// The fixed role order of the built-in base plate: a column standing on an owned plate that
/// an owned anchor group holds down. Geometry and parameters are authoritative on the bound
/// elements, never duplicated as editable metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BasePlate {
    /// Supported column.
    pub column: ElementId,
    /// Owned plate.
    pub plate: ElementId,
    /// Owned anchor group.
    pub anchors: ElementId,
}

impl BasePlate {
    /// Stable v1 wire order.
    pub fn roles(self) -> [ElementId; 3] {
        [self.column, self.plate, self.anchors]
    }
}

/// What one record stores.
#[derive(Debug, Clone, PartialEq)]
pub enum RecordPayload {
    /// Explicit ownership of a built-in end plate.
    EndPlate(EndPlate),
    /// One plate a bound end plate drives.
    Rib(Rib),
    /// The two sides of one joint.
    Sides(Sides),
    /// Explicit ownership of a built-in base plate.
    BasePlate(BasePlate),
    /// A review thread or status event, never a geometric requirement.
    Review(review::Review),
    /// The declared joint intent.
    JointIntent(JointIntent),
    /// The gap requirement of one declared weld connection.
    GapRequirement(GapRequirement),
    /// The corner-cut requirement of one rib corner.
    CornerCut(CornerCutRequirement),
    /// The derived requirement of one size of one element.
    DerivedRequirement(DerivedRequirement),
}

/// One recorded input: an authored element of kind `record`.
#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    /// Stable element identity.
    pub id: ElementId,
    /// Label, 1 to 256 UTF-8 bytes without control characters. Not an identity.
    pub name: String,
    /// What the record stores.
    pub payload: RecordPayload,
}

fn admit_dimension(
    value: f64,
    field: &'static str,
    what: &'static str,
) -> Result<(), CommandError> {
    if !value.is_finite() || value.abs() > DIMENSION_CAP_MM {
        return Err(CommandError::new(ErrorCode::InvalidArgument, field, what));
    }
    Ok(())
}

fn admit_corner_cut(corner: &CornerCutRequirement) -> Result<(), CommandError> {
    if corner.target == corner.neighbours[0]
        || corner.target == corner.neighbours[1]
        || corner.neighbours[0] == corner.neighbours[1]
    {
        return Err(CommandError::new(
            ErrorCode::InvalidArgument,
            "target",
            "a corner-cut requirement names three distinct elements: the rib and two \
             neighbours",
        ));
    }
    admit_dimension(
        corner.required_mm,
        "required_mm",
        "must be a bounded millimetre value",
    )?;
    admit_dimension(
        corner.tolerance_mm,
        "tolerance_mm",
        "must be a bounded millimetre value",
    )?;
    if corner.required_mm <= 0.0 {
        return Err(CommandError::new(
            ErrorCode::InvalidArgument,
            "required_mm",
            "a required corner cut is a positive size",
        ));
    }
    if corner.tolerance_mm < 0.0 {
        return Err(CommandError::new(
            ErrorCode::InvalidArgument,
            "tolerance_mm",
            "a tolerance is never negative",
        ));
    }
    match &corner.upper_bound {
        None => {}
        Some(bound) => {
            admit_dimension(
                bound.max_mm,
                "upper_bound_mm",
                "must be a bounded millimetre value",
            )?;
            admit_dimension(
                bound.tolerance_mm,
                "upper_bound_tolerance_mm",
                "must be a bounded millimetre value",
            )?;
            if bound.max_mm <= 0.0 {
                return Err(CommandError::new(
                    ErrorCode::InvalidArgument,
                    "upper_bound_mm",
                    "a recorded maximum is a positive size",
                ));
            }
            if bound.tolerance_mm < 0.0 {
                return Err(CommandError::new(
                    ErrorCode::InvalidArgument,
                    "upper_bound_tolerance_mm",
                    "a tolerance is never negative",
                ));
            }
            if corner.required_mm - corner.tolerance_mm >= bound.max_mm + bound.tolerance_mm {
                return Err(CommandError::new(
                    ErrorCode::InvalidArgument,
                    "upper_bound_mm",
                    "the recorded maximum must leave the acceptance band non-empty",
                ));
            }
        }
    }
    Ok(())
}

fn admit_intent(intent: &JointIntent) -> Result<(), CommandError> {
    if intent.scope.len() < 2 || intent.scope.len() > MAX_SCOPE {
        return Err(CommandError::new(
            ErrorCode::InvalidArgument,
            "scope",
            "a joint intent declares two to 256 elements",
        ));
    }
    let mut seen = std::collections::BTreeSet::new();
    for id in &intent.scope {
        if !seen.insert(*id) {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "scope",
                "the declared scope names each element once",
            ));
        }
    }
    if intent.connections.len() > MAX_CONNECTIONS {
        return Err(CommandError::new(
            ErrorCode::InvalidArgument,
            "connections",
            "a joint intent declares at most 256 connections",
        ));
    }
    let mut pairs = std::collections::BTreeSet::new();
    for connection in &intent.connections {
        if connection.a == connection.b {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "connections",
                "a declared connection joins two distinct elements",
            ));
        }
        let forward = pairs.insert((connection.a, connection.b));
        let reverse = pairs.insert((connection.b, connection.a));
        if !forward || !reverse {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "connections",
                "each unordered pair is declared at most once",
            ));
        }
    }
    Ok(())
}

fn admit_gap(gap: &GapRequirement) -> Result<(), CommandError> {
    if gap.a == gap.b {
        return Err(CommandError::new(
            ErrorCode::InvalidArgument,
            "connection",
            "a gap requirement judges two distinct elements",
        ));
    }
    admit_dimension(
        gap.permitted_min_mm,
        "permitted_min_mm",
        "must be a bounded millimetre value",
    )?;
    admit_dimension(
        gap.permitted_max_mm,
        "permitted_max_mm",
        "must be a bounded millimetre value",
    )?;
    admit_dimension(
        gap.tolerance_mm,
        "tolerance_mm",
        "must be a bounded millimetre value",
    )?;
    if gap.permitted_min_mm < 0.0 {
        return Err(CommandError::new(
            ErrorCode::InvalidArgument,
            "permitted_min_mm",
            "a permitted gap is never negative",
        ));
    }
    if gap.permitted_min_mm > gap.permitted_max_mm {
        return Err(CommandError::new(
            ErrorCode::InvalidArgument,
            "permitted_min_mm",
            "the permitted minimum must not exceed the maximum",
        ));
    }
    if gap.tolerance_mm < 0.0 {
        return Err(CommandError::new(
            ErrorCode::InvalidArgument,
            "tolerance_mm",
            "a tolerance is never negative",
        ));
    }
    Ok(())
}

/// The rule, the inputs and the result of a derived requirement, as its content fingerprint
/// writes them between the measure and the value.
fn record_tail(bytes: &mut Vec<u8>, derived: &DerivedRequirement) {
    bytes.extend_from_slice(derived.rule.as_bytes());
    bytes.push(b'|');
    for input in &derived.inputs {
        bytes.extend_from_slice(input.as_bytes());
        bytes.push(b',');
    }
    bytes.push(b'|');
    bytes.extend_from_slice(derived.result.as_bytes());
}

/// The shape of a recorded derivation. The calculator judges its content when the
/// requirement is created: whether the rule is pinned, whether the inputs are the rule's,
/// and whether the value is the one it derives.
fn admit_derived(derived: &DerivedRequirement) -> Result<(), CommandError> {
    let invalid = |field: &'static str, what: &'static str| {
        CommandError::new(ErrorCode::InvalidArgument, field, what)
    };
    let lower = |text: &str, extra: fn(u8) -> bool| {
        !text.is_empty()
            && text
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || extra(b))
    };
    let plain =
        |text: &str| !text.is_empty() && !text.chars().any(|c| c <= '\u{1f}' || c == '\u{7f}');
    if derived.rule.len() > MAX_RULE_BYTES || !lower(&derived.rule, |b| b == b'-') {
        return Err(invalid(
            "rule",
            "must be 1 to 64 bytes of lower-case letters, digits and hyphens",
        ));
    }
    if derived.inputs.is_empty() || derived.inputs.len() > MAX_DERIVED_INPUTS {
        return Err(invalid(
            "inputs",
            "a derived requirement carries 1 to 24 inputs",
        ));
    }
    for input in &derived.inputs {
        // A rule names its inputs itself, `T` among them, so a name is a word of letters,
        // digits and underscores (`plate-outline` names `edge_along`); the calculator judges
        // whether the rule takes it.
        let admitted = input.split_once('=').is_some_and(|(name, value)| {
            input.len() <= MAX_DERIVED_INPUT_BYTES
                && !name.is_empty()
                && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                && plain(value)
        });
        if !admitted {
            return Err(invalid(
                "inputs",
                "an input is a NAME=VALUE of at most 128 bytes, its name letters, digits and \
                 underscores",
            ));
        }
    }
    if derived.result.len() > MAX_RESULT_BYTES || !lower(&derived.result, |b| b == b'_') {
        return Err(invalid(
            "result",
            "must be 1 to 32 bytes of lower-case letters, digits and underscores",
        ));
    }
    match derived.measure {
        DerivedMeasure::Extent { required_mm, .. } => {
            admit_dimension(
                required_mm,
                "required_mm",
                "must be a bounded millimetre value",
            )?;
            if required_mm <= 0.0 {
                return Err(invalid("required_mm", "a derived size is positive"));
            }
        }
        DerivedMeasure::Point { required, .. } => {
            // A point is a place, not a size: its coordinates may be zero or negative and
            // reach the coordinate cap, as any coordinate of the model does.
            if required
                .iter()
                .any(|c| !c.is_finite() || c.abs() > COORDINATE_CAP_MM)
            {
                return Err(invalid("required_mm", "must be a bounded millimetre value"));
            }
        }
    }
    admit_dimension(
        derived.tolerance_mm,
        "tolerance_mm",
        "must be a bounded millimetre value",
    )?;
    if derived.tolerance_mm < 0.0 {
        return Err(invalid("tolerance_mm", "a tolerance is never negative"));
    }
    if !label_is_valid(&derived.read_from) {
        return Err(invalid(
            "read_from",
            "must be 1 to 256 bytes without control characters",
        ));
    }
    Ok(())
}

/// Whether the record and its roles name each identity once.
fn distinct(record: ElementId, roles: impl IntoIterator<Item = ElementId>) -> bool {
    let mut ids = std::collections::BTreeSet::from([record]);
    roles.into_iter().all(|id| ids.insert(id))
}

impl Record {
    /// Admits the label and the payload, in that order.
    pub fn validate(&self) -> Result<(), CommandError> {
        if !label_is_valid(&self.name) {
            return Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "name",
                "label must be 1 to 256 bytes without control characters",
            )
            .with_rule("DV-BASE-003"));
        }
        match &self.payload {
            RecordPayload::EndPlate(ep) => {
                let mut ids = std::collections::BTreeSet::from([self.id]);
                if !ep.roles().into_iter().all(|id| ids.insert(id)) {
                    return Err(CommandError::new(
                        ErrorCode::InvalidArgument,
                        "scope",
                        "end plate roles and owner must be distinct",
                    ));
                }
                Ok(())
            }
            RecordPayload::Rib(rib) => {
                if !distinct(self.id, rib.roles()) {
                    return Err(CommandError::new(
                        ErrorCode::InvalidArgument,
                        "scope",
                        "rib roles and owner must be distinct",
                    ));
                }
                Ok(())
            }
            RecordPayload::Sides(sides) => {
                if !distinct(self.id, sides.roles()) {
                    return Err(CommandError::new(
                        ErrorCode::InvalidArgument,
                        "scope",
                        "the sides of a joint and their record must be distinct",
                    ));
                }
                Ok(())
            }
            RecordPayload::BasePlate(bp) => {
                let mut ids = std::collections::BTreeSet::from([self.id]);
                if !bp.roles().into_iter().all(|id| ids.insert(id)) {
                    return Err(CommandError::new(
                        ErrorCode::InvalidArgument,
                        "scope",
                        "base plate roles and owner must be distinct",
                    ));
                }
                Ok(())
            }
            RecordPayload::Review(r) => r.validate(),
            RecordPayload::JointIntent(intent) => admit_intent(intent),
            RecordPayload::GapRequirement(gap) => admit_gap(gap),
            RecordPayload::CornerCut(corner) => admit_corner_cut(corner),
            RecordPayload::DerivedRequirement(derived) => admit_derived(derived),
        }
    }

    /// The stored token of the payload's kind, the `steel:record:type` value.
    pub const fn payload_token(&self) -> &'static str {
        match &self.payload {
            RecordPayload::EndPlate(_) => "end_plate_v1",
            RecordPayload::Rib(_) => "rib_v1",
            RecordPayload::Sides(_) => "end_plate_sides_v1",
            RecordPayload::BasePlate(_) => "base_plate_v1",
            RecordPayload::Review(r) => r.kind(),
            RecordPayload::JointIntent(_) => "joint_intent",
            RecordPayload::GapRequirement(_) => "gap_requirement",
            RecordPayload::CornerCut(_) => "corner_cut",
            RecordPayload::DerivedRequirement(_) => "derived_requirement",
        }
    }
}

/// Q03 recorded-input creation request.
#[derive(Debug, Clone, PartialEq)]
pub struct CreateRecord {
    /// The complete record to create.
    pub record: Record,
}

impl CreateRecord {
    /// Admits all model arguments before consulting project state.
    pub fn validate_arguments(&self) -> Result<(), CommandError> {
        self.record.validate()?;
        // The floor of a derived requirement's tolerance is the creation's alone: `validate` is
        // also the reader's validator, and a record that is already stored keeps reading.
        match &self.record.payload {
            RecordPayload::DerivedRequirement(derived)
                if derived.tolerance_mm <= DERIVED_TOLERANCE_FLOOR_MM =>
            {
                return Err(CommandError::new(
                    ErrorCode::InvalidArgument,
                    "tolerance_mm",
                    "a derived requirement takes a tolerance above 0.25 mm, half the contact \
                     tolerance: no measurement of the model check is finer, so a body that \
                     meets the value exactly could never pass",
                ));
            }
            _ => {}
        }
        Ok(())
    }

    /// Versioned, length-prefixed fingerprint of all authored input, as [`crate::command`]
    /// commands do; it is not the F04 canonical form.
    pub fn content_fingerprint(&self) -> Result<ContentDigest, CommandError> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"create-record:v1:");
        bytes.extend_from_slice(&self.record.id.to_string().into_bytes());
        bytes.extend_from_slice(self.record.name.as_bytes());
        match &self.record.payload {
            RecordPayload::EndPlate(ep) => {
                bytes.extend_from_slice(b"end_plate_v1:");
                for id in ep.roles() {
                    bytes.extend_from_slice(id.to_string().as_bytes());
                }
            }
            RecordPayload::Rib(rib) => {
                bytes.extend_from_slice(b"rib_v1:");
                for id in rib.roles() {
                    bytes.extend_from_slice(id.to_string().as_bytes());
                }
            }
            RecordPayload::Sides(sides) => {
                bytes.extend_from_slice(b"end_plate_sides_v1:");
                for id in sides.roles() {
                    bytes.extend_from_slice(id.to_string().as_bytes());
                }
            }
            RecordPayload::BasePlate(bp) => {
                bytes.extend_from_slice(b"base_plate_v1:");
                for id in bp.roles() {
                    bytes.extend_from_slice(id.to_string().as_bytes());
                }
            }
            RecordPayload::Review(r) => {
                bytes.push(0);
                bytes.extend_from_slice(r.kind().as_bytes());
                for field in r.fields() {
                    bytes.extend_from_slice(&(field.len() as u64).to_le_bytes());
                    bytes.extend_from_slice(field.as_bytes());
                }
            }
            RecordPayload::JointIntent(intent) => {
                bytes.extend_from_slice(b"intent:");
                for id in &intent.scope {
                    bytes.extend_from_slice(&id.to_string().into_bytes());
                    bytes.push(b',');
                }
                bytes.push(b';');
                for connection in &intent.connections {
                    bytes.extend_from_slice(&connection.a.to_string().into_bytes());
                    bytes.push(b'|');
                    bytes.extend_from_slice(&connection.b.to_string().into_bytes());
                    bytes.push(b'|');
                    bytes.extend_from_slice(connection.kind.token().as_bytes());
                    bytes.push(b',');
                }
            }
            RecordPayload::GapRequirement(gap) => {
                bytes.extend_from_slice(b"gap:");
                bytes.extend_from_slice(&gap.a.to_string().into_bytes());
                bytes.push(b'|');
                bytes.extend_from_slice(&gap.b.to_string().into_bytes());
                bytes.push(b'|');
                bytes.extend_from_slice(&gap.permitted_min_mm.to_le_bytes());
                bytes.extend_from_slice(&gap.permitted_max_mm.to_le_bytes());
                bytes.extend_from_slice(&gap.tolerance_mm.to_le_bytes());
            }
            RecordPayload::CornerCut(corner) => {
                bytes.extend_from_slice(b"corner:");
                bytes.extend_from_slice(&corner.target.to_string().into_bytes());
                for neighbour in corner.neighbours {
                    bytes.push(b'|');
                    bytes.extend_from_slice(&neighbour.to_string().into_bytes());
                }
                bytes.extend_from_slice(&corner.required_mm.to_le_bytes());
                bytes.extend_from_slice(&corner.tolerance_mm.to_le_bytes());
                match &corner.upper_bound {
                    None => bytes.push(b'-'),
                    Some(bound) => {
                        bytes.push(b'+');
                        bytes.extend_from_slice(&bound.max_mm.to_le_bytes());
                        bytes.extend_from_slice(&bound.tolerance_mm.to_le_bytes());
                    }
                }
                bytes.extend_from_slice(corner.purpose.token().as_bytes());
            }
            // The bytes of a size are those of its first slice, so a recorded creation replays
            // under the same operation id; a point carries its own marker.
            RecordPayload::DerivedRequirement(derived) => {
                bytes.extend_from_slice(b"derived:");
                bytes.extend_from_slice(&derived.target.to_string().into_bytes());
                bytes.push(b'|');
                match derived.measure {
                    DerivedMeasure::Extent { axis, required_mm } => {
                        bytes.extend_from_slice(axis.token().as_bytes());
                        bytes.push(b'|');
                        record_tail(&mut bytes, derived);
                        bytes.extend_from_slice(&required_mm.to_le_bytes());
                    }
                    DerivedMeasure::Point { of, required } => {
                        bytes.extend_from_slice(b"point|");
                        bytes.extend_from_slice(of.token().as_bytes());
                        bytes.push(b'|');
                        record_tail(&mut bytes, derived);
                        for coordinate in required {
                            bytes.extend_from_slice(&coordinate.to_le_bytes());
                        }
                    }
                }
                bytes.extend_from_slice(&derived.tolerance_mm.to_le_bytes());
                bytes.push(b'|');
                bytes.extend_from_slice(derived.read_from.as_bytes());
            }
        }
        Sha256::digest(&bytes).map_err(|_| {
            CommandError::new(
                ErrorCode::InvalidArgument,
                "fingerprint",
                "the content fingerprint could not be computed",
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(text: &str) -> ElementId {
        ElementId::parse(text).unwrap()
    }

    /// The bolt rows of a 600 by 400 plate as `calc` takes them. `plate-outline` is the rule
    /// whose inputs carry an underscore.
    const INPUTS: [&str; 6] = [
        "edge_along=55",
        "edge_across=30",
        "pitch=70",
        "count=8",
        "rows=2",
        "gauge=340",
    ];

    /// The creation of a derived requirement: the outline of the plate, 600 along Y.
    fn derived(inputs: &[&str], tolerance_mm: f64) -> CreateRecord {
        CreateRecord {
            record: Record {
                id: id("019a7bf0-0000-7000-8000-0000000000f2"),
                name: "plate_length".to_owned(),
                payload: RecordPayload::DerivedRequirement(DerivedRequirement {
                    target: id("019a7bf0-0000-7000-8000-0000000000f1"),
                    rule: "plate-outline".to_owned(),
                    inputs: inputs.iter().map(|input| (*input).to_owned()).collect(),
                    result: "length_mm".to_owned(),
                    measure: DerivedMeasure::Extent {
                        axis: ExtentAxis::Y,
                        required_mm: 600.0,
                    },
                    tolerance_mm,
                    read_from: "drawing_sheet_5".to_owned(),
                }),
            },
        }
    }

    #[test]
    fn an_input_name_is_letters_digits_and_underscores() {
        assert!(derived(&INPUTS, 1.0).record.validate().is_ok());
        // The calculator judges whether the rule takes the name; the shape admits no other
        // character, and a name is never empty.
        for input in ["edge-along=55", "edge along=55", "edge.along=55", "=55"] {
            let mut inputs = INPUTS;
            inputs[0] = input;
            assert!(
                derived(&inputs, 1.0).record.validate().is_err(),
                "{input} is admitted"
            );
        }
    }

    #[test]
    fn a_base_plate_binds_three_distinct_roles_and_fingerprints_them() {
        const OWNER: &str = "019a7bf0-0000-7000-8000-0000000000a1";
        const COLUMN: &str = "019a7bf0-0000-7000-8000-0000000000a2";
        const PLATE: &str = "019a7bf0-0000-7000-8000-0000000000a3";
        const ANCHORS: &str = "019a7bf0-0000-7000-8000-0000000000a4";
        const OTHER: &str = "019a7bf0-0000-7000-8000-0000000000a5";
        let base_plate = |anchors: &str| CreateRecord {
            record: Record {
                id: id(OWNER),
                name: "BP1".to_owned(),
                payload: RecordPayload::BasePlate(BasePlate {
                    column: id(COLUMN),
                    plate: id(PLATE),
                    anchors: id(anchors),
                }),
            },
        };
        let bound = base_plate(ANCHORS);
        assert!(bound.validate_arguments().is_ok());
        assert_eq!(bound.record.payload_token(), "base_plate_v1");
        assert_eq!(
            bound.record.payload,
            RecordPayload::BasePlate(BasePlate {
                column: id(COLUMN),
                plate: id(PLATE),
                anchors: id(ANCHORS),
            })
        );
        // A role that repeats the owner or another role is refused.
        for repeated in [OWNER, COLUMN, PLATE] {
            assert!(
                base_plate(repeated).validate_arguments().is_err(),
                "{repeated}"
            );
        }
        // The fingerprint follows the roles: another anchor group is another request.
        assert_ne!(
            bound.content_fingerprint().unwrap(),
            base_plate(OTHER).content_fingerprint().unwrap()
        );
        // And it is not the fingerprint of an end plate binding the same owner.
        let end_plate = CreateRecord {
            record: Record {
                payload: RecordPayload::EndPlate(EndPlate {
                    column: id(COLUMN),
                    beam: id(PLATE),
                    plate: id(ANCHORS),
                    weld: id(OTHER),
                    group: id(OWNER),
                }),
                ..bound.record.clone()
            },
        };
        assert_ne!(
            bound.content_fingerprint().unwrap(),
            end_plate.content_fingerprint().unwrap()
        );
    }

    #[test]
    fn the_creation_refuses_a_tolerance_at_the_floor_and_the_reader_admits_it() {
        for tolerance_mm in [DERIVED_TOLERANCE_FLOOR_MM, 0.2, 0.0] {
            let command = derived(&INPUTS, tolerance_mm);
            let refused = command
                .validate_arguments()
                .expect_err("a tolerance at or below the floor");
            assert_eq!(
                (refused.code, refused.field),
                (ErrorCode::InvalidArgument, "tolerance_mm")
            );
            assert!(refused.message.contains("0.25 mm"), "{}", refused.message);
            // The floor is the creation's alone: a stored record is model data, and the
            // reader's validator is this one.
            assert!(command.record.validate().is_ok(), "{tolerance_mm}");
        }
        assert!(derived(&INPUTS, 0.3).validate_arguments().is_ok());
        // The floor is a derived requirement's alone; the other kinds keep their tolerance.
        let corner = CreateRecord {
            record: Record {
                id: id("019a7bf0-0000-7000-8000-0000000000f3"),
                name: "rib".to_owned(),
                payload: RecordPayload::CornerCut(CornerCutRequirement {
                    target: id("019a7bf0-0000-7000-8000-0000000000f1"),
                    neighbours: [
                        id("019a7bf0-0000-7000-8000-0000000000f4"),
                        id("019a7bf0-0000-7000-8000-0000000000f5"),
                    ],
                    required_mm: 10.0,
                    tolerance_mm: 0.0,
                    upper_bound: None,
                    purpose: CutPurpose::Clearance,
                }),
            },
        };
        assert!(corner.validate_arguments().is_ok());
    }
}

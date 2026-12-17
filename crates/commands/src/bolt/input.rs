// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

use super::GroupSpec;
use crate::definition::{DefinitionRecord, head_definitions};
use beamcraft_host::revision::RevisionStore;
use beamcraft_model::{digest::ContentDigest, error::ErrorCode, id::ElementId};
use serde::{Deserialize, Serialize};
use session::Refusal;
use steel::model::{
    command::{BoltGroupInputs, BoltLength, BoltSpacing},
    fastener::{FastenerKind, FastenerSpec, HeadKind, HoleMode, WasherSpec},
};

fn invalid(message: &'static str) -> Refusal {
    Refusal::new(ErrorCode::InvalidArgument, message)
}

/// Normalizes an explicit plane normal for the authored group.
pub fn normalize_group_plane(normal: [f64; 3]) -> Result<[f64; 3], Refusal> {
    if normal.iter().any(|v| !v.is_finite()) {
        return Err(Refusal::new(
            ErrorCode::NonFiniteNumber,
            "the vector is three comma-separated numbers",
        ));
    }
    let squared = normal.iter().map(|v| v * v).sum::<f64>();
    if squared <= 0.0 {
        return Err(invalid("--plane-normal is a non-zero vector"));
    }
    let norm = squared.sqrt();
    Ok(normal.map(|v| v / norm))
}

/// Reads a fastener definition identified by the digest it has in the head.
pub fn fastener_by_digest(
    store: &RevisionStore,
    digest: &ContentDigest,
) -> Result<DefinitionRecord, Refusal> {
    match head_definitions(store)?.remove(digest) {
        Some(record @ DefinitionRecord::Fastener { .. }) => Ok(record),
        Some(_) => Err(invalid("the digest does not name a fastener")),
        None => Err(Refusal::new(
            ErrorCode::NotFound,
            "no fastener definition in the head has this digest",
        )),
    }
}

/// Reads the full definition a stored group retains across edits.
pub fn pinned_fastener(
    store: &RevisionStore,
    spec: &GroupSpec,
) -> Result<DefinitionRecord, Refusal> {
    head_definitions(store)?
        .remove(&spec.fastener)
        .ok_or_else(|| invalid("the pinned definition of the group is not in the head revision"))
}

/// A complete authored fastener and the digest it pins.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PinnedFastener {
    /// Canonical digest of the definition.
    #[serde(with = "crate::digest_wire")]
    pub digest: ContentDigest,
    /// The fastener supplied by the model or library.
    #[serde(with = "SpecWire")]
    pub spec: FastenerSpec,
}

impl PinnedFastener {
    /// Validates, pins and reads the complete values of a fastener definition.
    pub fn from_record(record: &DefinitionRecord) -> Result<Self, Refusal> {
        let DefinitionRecord::Fastener { spec } = record else {
            return Err(invalid("the designation does not name a fastener"));
        };
        Ok(Self {
            digest: record.resource()?.digest,
            spec: spec.clone(),
        })
    }
}

/// Placement and explicit overrides for an authored bolt group.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GroupInput {
    /// Connected parts with the main part first.
    #[serde(with = "crate::view::identity::list")]
    pub parts: Vec<ElementId>,
    /// Row start in world millimetres.
    pub point1_mm: [f64; 3],
    /// Row end in world millimetres.
    pub point2_mm: [f64; 3],
    /// Unit normal of the reference plane.
    pub plane_normal_mm: [f64; 3],
    /// Rotation about the row.
    pub rotation_rad: f64,
    /// Offset along the plane axis.
    pub on_plane_mm: f64,
    /// Offset along the shank axis.
    pub depth_mm: f64,
    /// Distance from the row start to the first fastener.
    pub offset_start_mm: f64,
    /// Spacing pattern kept for editing.
    #[serde(with = "SpacingWire")]
    pub spacing: BoltSpacing,
    /// Distances between the rows across the row line; `None` keeps the stored rows on an edit
    /// (one row on a creation), an empty list is one row.
    #[serde(default)]
    pub row_spacings_mm: Option<Vec<f64>>,
    /// Washer under the head when explicitly set.
    pub washer_under_head: Option<bool>,
    /// Washer under the nut when explicitly set.
    pub washer_under_nut: Option<bool>,
    /// Length choice, keeping the existing one when absent.
    #[serde(with = "length_wire")]
    pub length: Option<BoltLength>,
    /// Hole setting, keeping the existing one when absent.
    #[serde(with = "mode_wire")]
    pub hole_mode: Option<HoleMode>,
    /// Per-group clearance when explicitly set.
    pub hole_clearance_mm: Option<f64>,
}

impl GroupInput {
    /// Binds placement to a pinned definition and retains existing choices on an edit.
    pub fn bind(self, fastener: PinnedFastener, stored: Option<&GroupSpec>) -> BoltGroupInputs {
        let hole_mode = self
            .hole_mode
            .or_else(|| stored.and_then(|s| HoleMode::from_token(&s.hole_mode)));
        let hole_clearance_mm = self.hole_clearance_mm.or_else(|| {
            if hole_mode == Some(HoleMode::Generate) {
                stored.and_then(|s| s.hole_clearance_mm)
            } else {
                None
            }
        });
        let length = self.length.unwrap_or_else(|| match stored {
            Some(group) if group.length_mode == "fixed" => BoltLength::Fixed(group.length_mm),
            _ => BoltLength::Auto,
        });
        BoltGroupInputs {
            parts: self.parts,
            fastener_digest: fastener.digest,
            fastener: fastener.spec,
            point1_mm: self.point1_mm,
            point2_mm: self.point2_mm,
            plane_normal_mm: self.plane_normal_mm,
            rotation_rad: self.rotation_rad,
            on_plane_mm: self.on_plane_mm,
            depth_mm: self.depth_mm,
            offset_start_mm: self.offset_start_mm,
            spacing: self.spacing,
            row_spacings_mm: self
                .row_spacings_mm
                .or_else(|| stored.map(|s| s.row_spacings_mm.clone()))
                .unwrap_or_default(),
            washer_under_head: self
                .washer_under_head
                .or_else(|| stored.map(|s| s.washer_under_head)),
            washer_under_nut: self
                .washer_under_nut
                .or_else(|| stored.map(|s| s.washer_under_nut)),
            length,
            hole_mode,
            hole_clearance_mm,
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "BoltSpacing")]
enum SpacingWire {
    Spacings(Vec<f64>),
    Pitch { count: usize, pitch_mm: f64 },
    OffsetEnd { count: usize, offset_end_mm: f64 },
}

mod length_wire {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use steel::model::command::BoltLength;

    #[derive(Serialize, Deserialize)]
    #[serde(remote = "BoltLength")]
    enum LengthWire {
        Auto,
        Fixed(f64),
    }

    #[derive(Serialize, Deserialize)]
    struct Length(#[serde(with = "LengthWire")] BoltLength);

    pub(super) fn serialize<S: Serializer>(
        length: &Option<BoltLength>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        length.map(Length).serialize(s)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<BoltLength>, D::Error> {
        Ok(Option::<Length>::deserialize(d)?.map(|length| length.0))
    }
}

mod mode_wire {
    use super::ModeWire;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use steel::model::fastener::HoleMode;

    #[derive(Serialize, Deserialize)]
    struct Mode(#[serde(with = "ModeWire")] HoleMode);

    pub(super) fn serialize<S: Serializer>(
        mode: &Option<HoleMode>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        mode.map(Mode).serialize(s)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<HoleMode>, D::Error> {
        Ok(Option::<Mode>::deserialize(d)?.map(|mode| mode.0))
    }
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "FastenerKind")]
enum KindWire {
    Bolt,
    Screw,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "HeadKind")]
enum HeadWire {
    Hex,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "HoleMode")]
enum ModeWire {
    Generate,
    None,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "WasherSpec")]
struct WasherWire {
    outer_diameter_mm: f64,
    inner_diameter_mm: f64,
    thickness_mm: f64,
}

mod washer_wire {
    use super::WasherWire;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use steel::model::fastener::WasherSpec;

    #[derive(Serialize, Deserialize)]
    struct Washer(#[serde(with = "WasherWire")] WasherSpec);

    pub(super) fn serialize<S: Serializer>(
        spec: &Option<WasherSpec>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        spec.map(Washer).serialize(s)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<WasherSpec>, D::Error> {
        Ok(Option::<Washer>::deserialize(d)?.map(|washer| washer.0))
    }
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "FastenerSpec")]
struct SpecWire {
    designation: Option<String>,
    standard: Option<String>,
    grade: Option<String>,
    display_name: Option<String>,
    #[serde(with = "KindWire")]
    kind: FastenerKind,
    #[serde(with = "HeadWire")]
    head_kind: HeadKind,
    nominal_diameter_mm: f64,
    head_across_flats_mm: f64,
    head_height_mm: f64,
    nut_across_flats_mm: Option<f64>,
    nut_height_mm: Option<f64>,
    #[serde(with = "washer_wire")]
    washer: Option<WasherSpec>,
    hole_clearance_mm: f64,
    lengths_mm: Vec<f64>,
    thread_protrusion_mm: f64,
    mass_each_kg: Option<f64>,
    washer_under_head: bool,
    washer_under_nut: bool,
    #[serde(with = "ModeWire")]
    hole_mode: HoleMode,
}

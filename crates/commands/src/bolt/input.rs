// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

use super::GroupSpec;
use crate::definition::{DefinitionRecord, head_definitions};
use beamcraft_host::revision::RevisionStore;
use beamcraft_model::{digest::ContentDigest, error::ErrorCode, id::ElementId};
use serde::{Deserialize, Serialize};
use session::Refusal;
use steel::model::{
    command::{BoltGroupInputs, BoltLength, BoltSpacing, GroupFastener},
    fastener::{FastenerKind, FastenerSpec, HeadKind, HoleMode, HoleType, SlotAxis, WasherSpec},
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

/// Reads the full definition a stored group retains across edits; `None` for a hole group,
/// which pins none.
pub fn pinned_fastener(
    store: &RevisionStore,
    spec: &GroupSpec,
) -> Result<Option<DefinitionRecord>, Refusal> {
    let Some(digest) = spec.fastener else {
        return Ok(None);
    };
    head_definitions(store)?
        .remove(&digest)
        .map(Some)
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
    /// The hole diameter of a hole group when explicitly set; an edit keeps the stored one.
    #[serde(default)]
    pub hole_diameter_mm: Option<f64>,
    /// Total axial search length centred on the group plane. Absent means automatic.
    #[serde(default)]
    pub cut_depth_mm: Option<f64>,
    /// The hole shape when explicitly set; an edit keeps the stored one, a creation is round.
    #[serde(default, with = "hole_type_wire")]
    pub hole_type: Option<HoleType>,
}

impl GroupInput {
    /// Binds placement to a pinned definition, or to none for a hole group, and retains
    /// existing choices on an edit.
    pub fn bind(
        self,
        fastener: Option<PinnedFastener>,
        stored: Option<&GroupSpec>,
    ) -> BoltGroupInputs {
        let hole_group = fastener.is_none();
        // A hole group's mode is `only`; a bolt group keeps a stored `generate` or `none` and
        // never inherits the stored `only` of a hole group it becomes.
        let hole_mode = if hole_group {
            Some(HoleMode::Only)
        } else {
            self.hole_mode
                .filter(|mode| *mode != HoleMode::Only)
                .or_else(|| {
                    stored
                        .and_then(|s| HoleMode::from_token(&s.hole_mode))
                        .filter(|mode| *mode != HoleMode::Only)
                })
        };
        let hole_clearance_mm = if hole_group {
            None
        } else {
            self.hole_clearance_mm.or_else(|| {
                if matches!(hole_mode, Some(HoleMode::Generate)) {
                    stored.and_then(|s| s.hole_clearance_mm)
                } else {
                    None
                }
            })
        };
        // A hole group keeps its stored diameter when none is given; a bolt group's hole is its
        // nominal diameter plus the clearance, so a diameter given to one reaches admission,
        // which refuses it.
        let hole_diameter_mm = if hole_group {
            self.hole_diameter_mm
                .or_else(|| stored.and_then(|s| s.hole_diameter_mm))
        } else {
            self.hole_diameter_mm
        };
        let hole_type = self
            .hole_type
            .or_else(|| stored.map(GroupSpec::hole_type))
            .unwrap_or(HoleType::Round);
        let length = self.length.unwrap_or_else(|| match stored {
            Some(group) if group.length_mode == "fixed" => BoltLength::Fixed(group.length_mm),
            _ => BoltLength::Auto,
        });
        BoltGroupInputs {
            parts: self.parts,
            fastener: fastener.map(|fastener| GroupFastener {
                digest: fastener.digest,
                spec: fastener.spec,
            }),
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
            washer_under_head: if hole_group {
                None
            } else {
                self.washer_under_head
                    .or_else(|| stored.map(|s| s.washer_under_head))
            },
            washer_under_nut: if hole_group {
                None
            } else {
                self.washer_under_nut
                    .or_else(|| stored.map(|s| s.washer_under_nut))
            },
            length: if hole_group { BoltLength::Auto } else { length },
            hole_mode,
            hole_clearance_mm,
            cut_depth_mm: self.cut_depth_mm,
            hole_diameter_mm,
            hole_type,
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
    Anchor,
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
    Only,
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

mod hole_type_wire {
    use super::{HoleType, SlotAxis};
    use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error};

    /// The wire form of a hole shape: `round`, or `slotted` with its length and axis token.
    #[derive(Serialize, Deserialize)]
    #[serde(tag = "type", rename_all = "snake_case")]
    enum Wire {
        Round,
        Slotted { length_mm: f64, axis: String },
    }

    pub(super) fn serialize<S: Serializer>(
        value: &Option<HoleType>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        value
            .map(|shape| match shape {
                HoleType::Round => Wire::Round,
                HoleType::Slotted { length_mm, axis } => Wire::Slotted {
                    length_mm,
                    axis: axis.token().to_owned(),
                },
            })
            .serialize(s)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<HoleType>, D::Error> {
        Option::<Wire>::deserialize(d)?
            .map(|wire| match wire {
                Wire::Round => Ok(HoleType::Round),
                Wire::Slotted { length_mm, axis } => Ok(HoleType::Slotted {
                    length_mm,
                    axis: SlotAxis::from_token(&axis)
                        .ok_or_else(|| D::Error::custom("the slot axis is x or y"))?,
                }),
            })
            .transpose()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The anchor rod the European set ships, as a committed group pins it.
    fn anchor() -> FastenerSpec {
        FastenerSpec {
            designation: Some("ANCHOR-M30".into()),
            standard: None,
            grade: None,
            display_name: None,
            kind: FastenerKind::Anchor,
            head_kind: HeadKind::Hex,
            nominal_diameter_mm: 30.0,
            head_across_flats_mm: 46.0,
            head_height_mm: 25.6,
            nut_across_flats_mm: Some(46.0),
            nut_height_mm: Some(25.6),
            washer: Some(WasherSpec {
                outer_diameter_mm: 56.0,
                inner_diameter_mm: 31.0,
                thickness_mm: 4.0,
            }),
            hole_clearance_mm: 6.0,
            lengths_mm: vec![300.0, 400.0, 500.0, 600.0],
            thread_protrusion_mm: 9.0,
            mass_each_kg: None,
            washer_under_head: true,
            washer_under_nut: true,
            hole_mode: HoleMode::Generate,
        }
    }

    fn wire(spec: FastenerSpec) -> (String, String) {
        let pinned = PinnedFastener {
            digest: "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
                .parse()
                .unwrap(),
            spec,
        };
        let text = serde_json::to_string(&pinned).unwrap();
        let read = serde_json::from_str::<PinnedFastener>(&text).unwrap();
        (text, format!("{read:?}"))
    }

    #[test]
    fn the_worker_wire_carries_the_anchor_as_its_own_kind() {
        let (text, read) = wire(anchor());
        // The kind travels under its own name: the window's bench never reads an anchor
        // as the bolt of its thread.
        assert!(text.contains(r#""kind":"Anchor""#), "{text}");
        assert!(read.contains("Anchor"), "{read}");
        assert!(read.contains("head_height_mm: 25.6"), "{read}");
        // A kind this build does not know is refused by the reader, never read as a bolt.
        let forged = text.replace(r#""kind":"Anchor""#, r#""kind":"Stud""#);
        assert!(
            serde_json::from_str::<PinnedFastener>(&forged).is_err(),
            "{forged}"
        );
    }

    #[test]
    fn a_bolt_and_a_screw_keep_their_names_on_the_same_wire() {
        let (bolt, _) = wire(FastenerSpec {
            kind: FastenerKind::Bolt,
            head_height_mm: 18.7,
            ..anchor()
        });
        assert!(bolt.contains(r#""kind":"Bolt""#), "{bolt}");
        let (screw, _) = wire(FastenerSpec {
            kind: FastenerKind::Screw,
            nut_across_flats_mm: None,
            nut_height_mm: None,
            washer_under_nut: false,
            ..anchor()
        });
        assert!(screw.contains(r#""kind":"Screw""#), "{screw}");
    }
}

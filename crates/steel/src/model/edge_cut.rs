// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Cuts along one edge of a part (A13): the chamfer a user puts on an edge and the groove a weld
//! needs there. Both are a profile swept along the edge.

use super::command::{fingerprint_cut, push_f64};
use beamcraft_model::command::CommandError;
use beamcraft_model::digest::ContentDigest;
use beamcraft_model::error::ErrorCode;
use beamcraft_model::id::{ElementId, OpId};
use beamcraft_model::limits::COORDINATE_CAP_MM;

/// Most points of one profile.
pub const MAX_EDGE_PROFILE_POINTS: usize = 64;
/// The shortest cut edge and the smallest chamfer distance, in millimetres.
pub const MIN_EDGE_CUT_MM: f64 = 0.1;
/// Straight pieces of a round profile.
const ROUND_PIECES: u32 = 12;

/// The shape of a cut along an edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EdgeShape {
    /// A flat between the two distances.
    Straight,
    /// The edge rounded off, tangent to both faces.
    Round,
    /// A hollow about the edge.
    Hollow,
    /// A rectangular step.
    Square,
    /// The groove of a weld; only a weld makes one.
    Groove,
}

impl EdgeShape {
    /// The shapes a chamfer can have, in display order.
    pub const CHAMFERS: [Self; 4] = [Self::Straight, Self::Round, Self::Hollow, Self::Square];

    /// The wire token.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Straight => "straight",
            Self::Round => "round",
            Self::Hollow => "hollow",
            Self::Square => "square",
            Self::Groove => "groove",
        }
    }

    /// Parses the wire token; anything else is `None`.
    pub fn parse(token: &str) -> Option<Self> {
        [
            Self::Straight,
            Self::Round,
            Self::Hollow,
            Self::Square,
            Self::Groove,
        ]
        .into_iter()
        .find(|shape| shape.as_str() == token)
    }

    /// The new surface of a chamfer from the first face to the second, as distances from the
    /// edge along the two faces. Empty for a groove, whose profile comes from its weld.
    fn profile(self, [x, y]: [f64; 2]) -> Vec<[f64; 2]> {
        let turns = (0..=ROUND_PIECES)
            .map(|i| std::f64::consts::FRAC_PI_2 * f64::from(i) / f64::from(ROUND_PIECES));
        let mut points: Vec<[f64; 2]> = match self {
            Self::Straight => vec![[x, 0.0], [0.0, y]],
            Self::Square => vec![[x, 0.0], [x, y], [0.0, y]],
            Self::Round => turns
                .map(|t| [x * (1.0 - t.sin()), y * (1.0 - t.cos())])
                .collect(),
            Self::Hollow => turns.map(|t| [x * t.cos(), y * t.sin()]).collect(),
            Self::Groove => Vec::new(),
        };
        // The ends lie on the faces exactly, whatever the sine of a right angle rounds to.
        if let Some(first) = points.first_mut() {
            *first = [x, 0.0];
        }
        if let Some(last) = points.last_mut() {
            *last = [0.0, y];
        }
        points
    }
}

/// How a cut along an edge ends.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EdgeEnd {
    /// It goes on to the end of the edge.
    Full,
    /// It stops square at the given point.
    Straight,
    /// It runs out to nothing at the given point, over this length along the edge.
    Bevelled(f64),
}

impl EdgeEnd {
    /// The wire token.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Straight => "straight",
            Self::Bevelled(_) => "bevelled",
        }
    }

    /// The length over which it runs out; zero for a square end.
    pub const fn run_out_mm(self) -> f64 {
        match self {
            Self::Bevelled(length) => length,
            _ => 0.0,
        }
    }

    /// The end of a wire token and a run-out length. Only a bevelled end takes a length.
    pub fn parse(token: &str, run_out_mm: f64) -> Option<Self> {
        match token {
            "full" if run_out_mm == 0.0 => Some(Self::Full),
            "straight" if run_out_mm == 0.0 => Some(Self::Straight),
            "bevelled" => Some(Self::Bevelled(run_out_mm)),
            _ => None,
        }
    }
}

/// The part of a cut record that makes it a cut along an edge.
///
/// The record's point is the start of the cut on the edge and its normal the first direction,
/// along one face away from the edge. The kept side is always negative and says nothing more.
#[derive(Debug, Clone, PartialEq)]
pub struct EdgeCut {
    /// The shape.
    pub shape: EdgeShape,
    /// The end of the cut on the edge, element-local millimetres. A full end already lies past
    /// the end of the body where nothing is in the way.
    pub end_mm: [f64; 3],
    /// The second direction, along the other face away from the edge.
    pub across: [f64; 3],
    /// The new surface from the first face to the second, as distances along the two directions.
    pub profile_mm: Vec<[f64; 2]>,
    /// How the cut ends at its start and at its end.
    pub ends: [EdgeEnd; 2],
    /// The weld that made the cut; `None` for a chamfer. An owned cut is made, changed and
    /// removed with its weld and with nothing else.
    pub owner: Option<ElementId>,
}

impl EdgeCut {
    /// The two distances of a chamfer along the faces.
    pub fn distances_mm(&self) -> [f64; 2] {
        let largest = |at: fn(&[f64; 2]) -> f64| self.profile_mm.iter().map(at).fold(0.0, f64::max);
        [largest(|p| p[0]), largest(|p| p[1])]
    }

    /// Every number the shape of the cut depends on, with how many points the profile has.
    pub(crate) fn shape_inputs(&self) -> Vec<f64> {
        let mut values = vec![self.profile_mm.len() as f64];
        values.extend(self.end_mm.iter().chain(&self.across));
        values.extend(self.ends.map(EdgeEnd::run_out_mm));
        values.extend(self.profile_mm.iter().flatten());
        values
    }

    /// Admits the cut that starts at `point_mm` with the first direction `first`.
    pub(crate) fn validate(&self, point_mm: [f64; 3], first: [f64; 3]) -> Result<(), CommandError> {
        let refuse = |message| {
            Err(CommandError::new(
                ErrorCode::InvalidArgument,
                "edge",
                message,
            ))
        };
        let numbers = self
            .end_mm
            .iter()
            .chain(&self.across)
            .chain(self.profile_mm.iter().flatten())
            .copied()
            .chain(self.ends.map(EdgeEnd::run_out_mm));
        for value in numbers {
            finite(value)?;
        }
        let dot = |a: [f64; 3], b: [f64; 3]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f64>();
        let [px, py, pz] = point_mm;
        let [ex, ey, ez] = self.end_mm;
        let edge = [ex - px, ey - py, ez - pz];
        let length = dot(edge, edge).sqrt();
        if length < MIN_EDGE_CUT_MM {
            return refuse("the two points of the edge are too close");
        }
        let square = |v| (dot(v, v) - 1.0).abs() < 1e-6 && (dot(v, edge) / length).abs() < 1e-4;
        if !square(first) || !square(self.across) || dot(first, self.across).abs() > 1.0 - 1e-4 {
            return refuse("the directions of an edge cut must be unit and square to the edge");
        }
        if !(2..=MAX_EDGE_PROFILE_POINTS).contains(&self.profile_mm.len())
            || self.profile_mm.iter().flatten().any(|v| *v < 0.0)
            || self
                .profile_mm
                .first()
                .is_none_or(|[_, depth]| *depth != 0.0)
        {
            return refuse("the profile of an edge cut is not valid");
        }
        let run_outs = self.ends.map(EdgeEnd::run_out_mm);
        if run_outs.iter().any(|v| *v < 0.0) || run_outs.iter().sum::<f64>() >= length {
            return refuse("the bevelled ends are longer than the chamfer");
        }
        if self.owner.is_some() != (self.shape == EdgeShape::Groove) {
            return refuse("a groove belongs to a weld and a chamfer to none");
        }
        Ok(())
    }
}

fn finite(value: f64) -> Result<(), CommandError> {
    if !value.is_finite() {
        return Err(
            CommandError::new(ErrorCode::NonFiniteNumber, "edge", "value is not finite")
                .with_rule("DV-ATTR-003"),
        );
    }
    if value.abs() > COORDINATE_CAP_MM {
        return Err(CommandError::new(
            ErrorCode::LimitExceeded,
            "edge",
            "coordinate exceeds the coordinate cap",
        )
        .with_rule("DV-LIM-001"));
    }
    Ok(())
}

/// Chamfers a straight outer edge of a plate, beam or column between two points on it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChamferEdge {
    /// The part.
    pub target_id: ElementId,
    /// Full UUIDv7 of the record: unused in the project for a new chamfer, the existing one for
    /// an edit.
    pub operation_id: OpId,
    /// Where the chamfer starts and ends on the edge, element-local millimetres.
    pub points_mm: [[f64; 3]; 2],
    /// The outward normal, or nearly so, of the face the first distance is measured on. Without
    /// it that is the face looking most along the part's Z, then Y, then X.
    pub first_face: Option<[f64; 3]>,
    /// The shape.
    pub shape: EdgeShape,
    /// How far the chamfer reaches from the edge along the first and the second face.
    pub distances_mm: [f64; 2],
    /// How it ends at the first and the second point.
    pub ends: [EdgeEnd; 2],
}

impl ChamferEdge {
    /// Admits what does not depend on the part.
    pub fn validate_arguments(&self) -> Result<(), CommandError> {
        let refuse = |field, message| {
            Err(CommandError::new(
                ErrorCode::InvalidArgument,
                field,
                message,
            ))
        };
        let numbers = self
            .points_mm
            .into_iter()
            .chain(self.first_face)
            .flatten()
            .chain(self.distances_mm)
            .chain(self.ends.map(EdgeEnd::run_out_mm));
        for value in numbers {
            finite(value)?;
        }
        if self.shape == EdgeShape::Groove {
            return refuse("shape", "a groove is made by its weld");
        }
        if self.distances_mm.iter().any(|v| *v < MIN_EDGE_CUT_MM) {
            return refuse("distances_mm", "a chamfer distance must be at least 0.1 mm");
        }
        for end in self.ends {
            if matches!(end, EdgeEnd::Bevelled(length) if length < MIN_EDGE_CUT_MM) {
                return refuse("ends", "a bevelled end needs a length of at least 0.1 mm");
            }
        }
        if self.first_face.is_some_and(|n| n.iter().all(|v| *v == 0.0)) {
            return refuse("first_face", "the face direction must not be zero");
        }
        Ok(())
    }

    /// The new surface between the two faces.
    pub(crate) fn profile(&self) -> Vec<[f64; 2]> {
        self.shape.profile(self.distances_mm)
    }

    /// The digest of the typed arguments; `update` tells an edit from a new chamfer.
    pub fn content_fingerprint(&self, update: bool) -> Result<ContentDigest, CommandError> {
        fingerprint_cut(
            if update {
                b"BeamCraft/A13/UpdateChamfer/v1"
            } else {
                b"BeamCraft/A13/ChamferEdge/v1"
            },
            self.target_id,
            self.operation_id,
            self.validate_arguments(),
            |bytes| {
                bytes.extend_from_slice(self.shape.as_str().as_bytes());
                bytes.push(0);
                for end in self.ends {
                    bytes.extend_from_slice(end.as_str().as_bytes());
                    bytes.push(0);
                    push_f64(bytes, end.run_out_mm())?;
                }
                bytes.push(u8::from(self.first_face.is_some()));
                self.points_mm
                    .into_iter()
                    .chain(self.first_face)
                    .flatten()
                    .chain(self.distances_mm)
                    .try_for_each(|value| push_f64(bytes, value))
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chamfer_profiles_run_from_one_face_to_the_other() {
        for shape in EdgeShape::CHAMFERS {
            let profile = shape.profile([8.0, 5.0]);
            assert_eq!(profile.first(), Some(&[8.0, 0.0]), "{shape:?}");
            assert_eq!(profile.last(), Some(&[0.0, 5.0]), "{shape:?}");
            assert_eq!(EdgeShape::parse(shape.as_str()), Some(shape));
        }
        assert_eq!(
            EdgeEnd::parse("bevelled", 4.0),
            Some(EdgeEnd::Bevelled(4.0))
        );
        assert_eq!(EdgeEnd::parse("full", 4.0), None);
    }
}

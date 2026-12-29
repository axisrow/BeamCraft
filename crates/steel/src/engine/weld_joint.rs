// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Where a weld runs (A15): the line found from the contact of the two parts, or the user's own
//! line, with the directions the cross-section is built along.
//!
//! The kernel gives the lines where the two bodies meet and the open space beside each. A fillet
//! weld needs a corner between the two surfaces; a groove weld goes in along the face where they
//! touch, as its own module decides. The side of a line is the direction the joint opens to: the
//! longest line faces the `arrow` side, the lines that face the opposite way are the `other` side,
//! and `both` is the two together. The whole outline is taken for an all-around weld.

use crate::engine::check::{CONTACT_LIMITS, CONTACT_TOLERANCE_MM};
use crate::model::command::{
    WeldGeometry, WeldGroove, WeldLine, WeldRun, WeldSide, WeldSpec, WeldType, validate_weld_path,
};
use beamcraft_engine::solid::rotate_vector;
use beamcraft_kernel::joint::{JointEdge, joint_edges};
use beamcraft_kernel::trimesh::TriMesh;
use beamcraft_model::command::{CommandError, Placement};
use beamcraft_model::error::ErrorCode;
use beamcraft_model::limits::MAX_WELD_PATH_POINTS;
use std::cmp::Ordering;

use super::weld_groove::{self, Unfit, complete};

type Vector = [f64; 3];

/// The corner angles a fillet weld fits, in radians: from 20 to 160 degrees.
const FILLET_ANGLES: std::ops::RangeInclusive<f64> =
    20.0 * std::f64::consts::PI / 180.0..=160.0 * std::f64::consts::PI / 180.0;
/// Lines shorter than this carry no weld, in millimetres.
const MIN_EDGE_MM: f64 = 0.1;
/// Two lines whose ends are this close make one run, in millimetres.
const JOIN_MM: f64 = 0.05;
/// The widest fit-up gap a weld bridges, in millimetres: a stiffener cut with clearance is still
/// welded to the flanges it stands between.
const FIT_UP_GAP_MM: f64 = 3.0;
/// Two welds share a line when they run together for more than this, in millimetres; less is a
/// corner where one ends and the other starts.
const SHARED_MM: f64 = 1.0;
/// The cosine above which two segments are parallel.
const PARALLEL: f64 = 0.99;
/// How closely a line must face a side: the cosine between the two directions.
const FACING: f64 = 0.5;

/// The body of a part in the world.
#[derive(Debug, Clone, PartialEq)]
pub struct PartBody {
    mesh: TriMesh,
    orientation_xyzw: [f64; 4],
}

impl PartBody {
    pub(super) const fn mesh(&self) -> &TriMesh {
        &self.mesh
    }

    /// Places the stored element-local mesh of a part; `None` for a mesh the kernel refuses.
    pub fn placed(
        points: &[[f32; 3]],
        triangles: &[[u32; 3]],
        placement: &Placement,
    ) -> Option<Self> {
        let world: Vec<Vector> = points
            .iter()
            .map(|point| {
                let turned = rotate_vector(point.map(f64::from), placement.orientation_xyzw);
                along(placement.translation_mm, turned, 1.0)
            })
            .collect();
        Some(Self {
            mesh: TriMesh::from_buffers(&world, triangles).ok()?,
            orientation_xyzw: placement.orientation_xyzw,
        })
    }
}

/// What the parts give for a weld's line.
#[derive(Debug, Clone, PartialEq)]
pub enum JointLine {
    /// The runs of the weld, at least one.
    Runs(Vec<WeldRun>),
    /// The parts do not meet.
    Apart,
    /// The parts meet, but nowhere in a way the weld type fits.
    NoUsableEdge,
    /// A full penetration weld on a line whose thickness is not known.
    NoThickness,
    /// The root face of the weld is as thick as the joint.
    TooThin,
}

impl From<Unfit> for JointLine {
    fn from(unfit: Unfit) -> Self {
        match unfit {
            Unfit::NoThickness => Self::NoThickness,
            Unfit::TooThin => Self::TooThin,
        }
    }
}

impl JointLine {
    /// The runs, or the refusal of a command that asked for a line the parts do not give.
    pub fn required(self, weld_type: WeldType) -> Result<Vec<WeldRun>, CommandError> {
        let refused = |message| {
            Err(CommandError::new(
                ErrorCode::UnsupportedGeometry,
                "path_mm",
                message,
            ))
        };
        match (self, weld_type) {
            (Self::Runs(runs), _) => Ok(runs),
            (Self::Apart, _) => refused(
                "the parts do not touch; move them together or give the weld line by points",
            ),
            (Self::NoUsableEdge, WeldType::Fillet) => refused(
                "the parts meet flush, without a corner for a fillet weld on this side; use a groove weld",
            ),
            (Self::NoUsableEdge, WeldType::V | WeldType::U) => refused(
                "a V or U groove needs two parts that meet edge to edge on this side; use a bevel or J groove in a corner",
            ),
            (Self::NoUsableEdge, _) => {
                refused("the parts meet without an edge for a weld on this side")
            }
            (Self::NoThickness, _) => refused(
                "the thickness of the joint is not known along this line; give the depth of the weld",
            ),
            (Self::TooThin, _) => refused("the root face leaves no groove in this thickness"),
        }
    }

    /// The runs of a weld that follows its parts: none when the parts give no line now.
    pub fn followed(self) -> Vec<WeldRun> {
        match self {
            Self::Runs(runs) => runs,
            Self::Apart | Self::NoUsableEdge | Self::NoThickness | Self::TooThin => Vec::new(),
        }
    }
}

pub(super) fn dot([ax, ay, az]: Vector, [bx, by, bz]: Vector) -> f64 {
    ax * bx + ay * by + az * bz
}

pub(super) fn sub([ax, ay, az]: Vector, [bx, by, bz]: Vector) -> Vector {
    [ax - bx, ay - by, az - bz]
}

pub(super) fn along([ax, ay, az]: Vector, [bx, by, bz]: Vector, t: f64) -> Vector {
    [ax + bx * t, ay + by * t, az + bz * t]
}

fn cross([ax, ay, az]: Vector, [bx, by, bz]: Vector) -> Vector {
    [ay * bz - az * by, az * bx - ax * bz, ax * by - ay * bx]
}

fn unit(v: Vector) -> Option<Vector> {
    let length = dot(v, v).sqrt();
    (length.is_finite() && length > 0.0).then(|| v.map(|x| x / length))
}

/// The part of a direction perpendicular to a unit tangent, as a unit direction.
pub(super) fn across(direction: Vector, tangent: Vector) -> Option<Vector> {
    unit(along(direction, tangent, -dot(direction, tangent)))
}

pub(super) fn tangent(from: Vector, to: Vector) -> Option<Vector> {
    unit(sub(to, from))
}

/// The runs of a weld of `spec` between two parts along the line `geometry` asks for.
///
/// The orientation of the main part settles which of two equal sides is the `arrow` side, so the
/// choice turns with that part.
///
/// A line found from the contact needs both bodies to be decided by the kernel; a body it cannot
/// decide refuses. A line given by points takes the directions of the joint it lies on, and
/// stands upright on its own where it lies on none.
pub fn joint_line(
    main: &PartBody,
    secondary: &PartBody,
    spec: &WeldSpec,
    geometry: &WeldGeometry,
) -> Result<JointLine, CommandError> {
    let edges = joint_edges(
        &main.mesh,
        &secondary.mesh,
        CONTACT_TOLERANCE_MM,
        FIT_UP_GAP_MM,
        CONTACT_LIMITS,
    );
    match &geometry.line {
        WeldLine::Manual(points) => {
            // An undecided joint only leaves the line its upright frame.
            manual_run(points, spec, &edges.unwrap_or_default())
        }
        WeldLine::Contact => {
            let edges = edges.map_err(|_| {
                CommandError::new(
                    ErrorCode::UnsupportedGeometry,
                    "path_mm",
                    "the contact of the two parts could not be decided; give the weld line by points",
                )
            })?;
            contact_runs(&edges, main.orientation_xyzw, spec, geometry)
        }
    }
}

/// The joint lines a weld of this type can lie on.
fn usable(edges: &[JointEdge], weld_type: WeldType) -> Vec<&JointEdge> {
    let mut lines = if weld_type.is_groove() {
        weld_groove::usable(edges, weld_type)
    } else {
        let corner = |edge: &&JointEdge| FILLET_ANGLES.contains(&edge.angle_rad);
        edges.iter().filter(corner).collect()
    };
    lines.retain(|edge| edge.length_mm() >= MIN_EDGE_MM);
    lines
}

/// The cross-section on a joint line: its two directions, and the groove of a groove weld.
type Frame = ([Vector; 2], Option<WeldGroove>);

/// The cross-section of the weld on one of the joint lines it takes, `chosen`.
fn frame_on(
    edge: &JointEdge,
    edges: &[JointEdge],
    chosen: &[&JointEdge],
    spec: &WeldSpec,
) -> Result<Frame, Unfit> {
    match &spec.groove {
        None => Ok((edge.legs, None)),
        Some(groove) => weld_groove::on_edge(edge, edges, chosen, spec, groove)
            .map(|(legs, groove)| (legs, Some(groove))),
    }
}

/// The directions of a segment, square to it.
fn squared([first, second]: [Vector; 2], tangent: Vector) -> Option<[Vector; 2]> {
    Some([across(first, tangent)?, across(second, tangent)?])
}

/// The direction a joint line opens to: away from the inside of the joint.
fn facing(edge: &JointEdge) -> Vector {
    edge.inward.map(|x| -x)
}

fn contact_runs(
    edges: &[JointEdge],
    main_orientation: [f64; 4],
    spec: &WeldSpec,
    geometry: &WeldGeometry,
) -> Result<JointLine, CommandError> {
    if edges.is_empty() {
        return Ok(JointLine::Apart);
    }
    let usable = usable(edges, spec.weld_type);
    // Equal lines are told apart by their direction in the main part, so the same joint always
    // has the same arrow side.
    let [x, y, z, w] = main_orientation;
    let rank = |edge: &JointEdge| {
        let local = rotate_vector(facing(edge), [-x, -y, -z, w]);
        (
            (edge.length_mm() * 100.0).round(),
            local.map(|v| (v * 1e6).round() + 0.0),
        )
    };
    let order = |a: &(f64, Vector), b: &(f64, Vector)| {
        a.0.total_cmp(&b.0).then_with(|| {
            a.1.iter()
                .zip(&b.1)
                .map(|(p, q)| p.total_cmp(q))
                .find(|o| o.is_ne())
                .unwrap_or(Ordering::Equal)
        })
    };
    let Some(longest) = usable.iter().max_by(|a, b| order(&rank(a), &rank(b))) else {
        return Ok(JointLine::NoUsableEdge);
    };
    let arrow = facing(longest);
    let chosen: Vec<&JointEdge> = usable
        .iter()
        .copied()
        .filter(|edge| {
            let toward = dot(facing(edge), arrow);
            geometry.symbol.all_around
                || match spec.side {
                    WeldSide::Arrow => toward > FACING,
                    WeldSide::Other => toward < -FACING,
                    WeldSide::Both => toward.abs() > FACING,
                }
        })
        .collect();
    if chosen.is_empty() {
        return Ok(JointLine::NoUsableEdge);
    }
    let framed = chosen
        .iter()
        .map(|edge| Ok((*edge, frame_on(edge, edges, &chosen, spec)?)))
        .collect::<Result<Vec<_>, Unfit>>();
    let framed = match framed {
        Ok(framed) => framed,
        Err(unfit) => return Ok(unfit.into()),
    };
    let runs = chain(&framed)?;
    validate_weld_runs(&runs)?;
    Ok(JointLine::Runs(runs))
}

/// Joins lines that share an end into runs, in the order the lines were found.
fn chain(edges: &[(&JointEdge, Frame)]) -> Result<Vec<WeldRun>, CommandError> {
    let near = |a: Vector, b: Vector| {
        let d = sub(a, b);
        dot(d, d) <= JOIN_MM * JOIN_MM
    };
    let mut left = edges.to_vec();
    let mut runs = Vec::new();
    while !left.is_empty() {
        let seed = left.remove(0);
        let [from, to] = seed.0.points;
        let mut points = std::collections::VecDeque::from([from, to]);
        let mut members = std::collections::VecDeque::from([seed]);
        while let (Some(&head), Some(&tail)) = (points.front(), points.back()) {
            // A closed run is complete.
            if members.len() > 2 && near(head, tail) {
                break;
            }
            let next = left.iter().enumerate().find_map(|(at, (edge, _))| {
                let [from, to] = edge.points;
                if near(from, tail) {
                    Some((at, true, to))
                } else if near(to, tail) {
                    Some((at, true, from))
                } else if near(from, head) {
                    Some((at, false, to))
                } else if near(to, head) {
                    Some((at, false, from))
                } else {
                    None
                }
            });
            let Some((at, forward, point)) = next else {
                break;
            };
            let edge = left.remove(at);
            if forward {
                points.push_back(point);
                members.push_back(edge);
            } else {
                points.push_front(point);
                members.push_front(edge);
            }
        }
        let points_mm: Vec<Vector> = points.into();
        let legs = points_mm
            .windows(2)
            .zip(&members)
            .map(|(pair, (_, (legs, _)))| {
                let &[from, to] = pair else { return None };
                squared(*legs, tangent(from, to)?)
            })
            .collect::<Option<Vec<_>>>()
            .ok_or_else(undirected)?;
        runs.push(WeldRun {
            points_mm,
            legs,
            grooves: members.iter().filter_map(|(_, (_, g))| *g).collect(),
        });
    }
    Ok(runs)
}

fn undirected() -> CommandError {
    CommandError::new(
        ErrorCode::UnsupportedGeometry,
        "path_mm",
        "a segment of the weld line has no usable direction",
    )
}

fn manual_run(
    points: &[Vector],
    spec: &WeldSpec,
    edges: &[JointEdge],
) -> Result<JointLine, CommandError> {
    validate_weld_path(points)?;
    let usable = usable(edges, spec.weld_type);
    let segments = points
        .windows(2)
        .map(|pair| {
            let &[from, to] = pair else { return None };
            let tangent = tangent(from, to)?;
            let frame = usable
                .iter()
                .find(|edge| lies_on(from, edge) && lies_on(to, edge))
                .map(|edge| frame_on(edge, edges, &[], spec));
            let frame = match (frame, &spec.groove) {
                (Some(frame), _) => frame,
                (None, None) => Ok((upright(tangent, spec.weld_type)?, None)),
                (None, Some(groove)) => {
                    let legs = upright(tangent, spec.weld_type)?;
                    weld_groove::free(spec, groove).map(|groove| (legs, Some(groove)))
                }
            };
            Some(match frame {
                Ok((legs, groove)) => Ok((squared(legs, tangent)?, groove)),
                Err(unfit) => Err(unfit),
            })
        })
        .collect::<Option<Result<Vec<Frame>, Unfit>>>()
        .ok_or_else(undirected)?;
    let segments = match segments {
        Ok(segments) => segments,
        Err(unfit) => return Ok(unfit.into()),
    };
    Ok(JointLine::Runs(vec![WeldRun {
        points_mm: points.to_vec(),
        legs: segments.iter().map(|(legs, _)| *legs).collect(),
        grooves: segments.iter().filter_map(|(_, groove)| *groove).collect(),
    }]))
}

/// Whether a point lies on a joint line within the contact tolerance.
fn lies_on(point: Vector, edge: &JointEdge) -> bool {
    let [from, to] = edge.points;
    let Some(axis) = tangent(from, to) else {
        return false;
    };
    let t = dot(sub(point, from), axis).clamp(0.0, edge.length_mm());
    let off = sub(point, along(from, axis, t));
    dot(off, off) <= CONTACT_TOLERANCE_MM * CONTACT_TOLERANCE_MM
}

/// The frame of a line that lies on no joint: up is the world Z, or X on a nearly vertical line.
fn upright(tangent: Vector, weld_type: WeldType) -> Option<[Vector; 2]> {
    let [_, _, rise] = tangent;
    let up = if rise.abs() > 0.999 {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 0.0, 1.0]
    };
    let up = across(up, tangent)?;
    let aside = unit(cross(up, tangent))?;
    Some(match weld_type {
        WeldType::Fillet => [aside, up],
        _ => [aside, up.map(|x| -x)],
    })
}

/// Whether two welds, both fillets or both groove welds, lie on each other: somewhere they run along the same line, within
/// the contact tolerance, and open the same way. Welds on the two sides of a plate, or one after
/// the other on one line, do not.
pub fn welds_overlap(weld_type: WeldType, first: &[WeldRun], second: &[WeldRun]) -> bool {
    let segments = |runs: &[WeldRun]| -> Vec<(Vector, Vector, Vector)> {
        runs.iter()
            .flat_map(|run| run.points_mm.windows(2).zip(&run.legs))
            .filter_map(|(pair, &[one, two])| {
                let &[from, to] = pair else { return None };
                // The way the section lies: between the legs of a fillet, down the depth of a
                // groove weld.
                let section = match weld_type {
                    WeldType::Fillet => unit(along(one, two, 1.0))?,
                    _ => two,
                };
                Some((from, to, section))
            })
            .collect()
    };
    let second = segments(second);
    segments(first)
        .into_iter()
        .any(|a| second.iter().any(|b| segments_overlap(a, *b)))
}

fn segments_overlap(
    (from, to, section): (Vector, Vector, Vector),
    (other_from, other_to, other_section): (Vector, Vector, Vector),
) -> bool {
    let (Some(axis), Some(other_axis)) = (tangent(from, to), tangent(other_from, other_to)) else {
        return false;
    };
    let slope = dot(axis, other_axis);
    if slope.abs() < PARALLEL || dot(section, other_section) <= FACING {
        return false;
    }
    // Both segments as intervals along the first one.
    let at = |point| dot(sub(point, from), axis);
    let (start, end) = (at(other_from), at(other_to));
    let low = start.min(end).max(0.0);
    let high = start.max(end).min(at(to));
    let near = |t: f64| {
        let off = sub(
            along(other_from, other_axis, (t - start) / slope),
            along(from, axis, t),
        );
        dot(off, off) <= CONTACT_TOLERANCE_MM * CONTACT_TOLERANCE_MM
    };
    high - low > SHARED_MM && near(low) && near(high)
}

/// Admits the runs of a weld of `weld_type`: every segment has its groove, or none has.
pub fn validate_weld_grooves(weld_type: WeldType, runs: &[WeldRun]) -> Result<(), CommandError> {
    if complete(weld_type, runs) {
        Ok(())
    } else {
        Err(undirected())
    }
}

/// Admits the runs as one weld line: every run on its own, and all points together.
pub fn validate_weld_runs(runs: &[WeldRun]) -> Result<(), CommandError> {
    let mut points = 0usize;
    for run in runs {
        validate_weld_path(&run.points_mm)?;
        points = points.saturating_add(run.points_mm.len());
        if run.legs.len().checked_add(1) != Some(run.points_mm.len()) {
            return Err(undirected());
        }
    }
    if points > MAX_WELD_PATH_POINTS {
        return Err(CommandError::new(
            ErrorCode::LimitExceeded,
            "path_mm",
            "the joint of the two parts needs a weld line of more than 1024 points",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::weld::solid;
    use crate::model::command::{WeldContour, WeldLocation, WeldSymbol};

    const NO_TURN: [f64; 4] = [0.0, 0.0, 0.0, 1.0];

    /// A prism over a counter-clockwise polygon between two levels.
    fn prism(polygon: &[[f64; 2]], low: f64, high: f64) -> TriMesh {
        use beamcraft_kernel::profile::{Point2, extrude};
        let outer: Vec<_> = polygon.iter().map(|&[x, y]| Point2 { x, y }).collect();
        let body = extrude(&outer, &[], high - low).unwrap();
        let mesh = TriMesh::from_blob(body.mesh().blob()).unwrap();
        let vertices: Vec<Vector> = mesh
            .vertices()
            .iter()
            .map(|&[x, y, z]| [x, y, z + low])
            .collect();
        TriMesh::from_buffers(&vertices, mesh.triangles()).unwrap()
    }

    fn block([x0, y0, z0]: Vector, [x1, y1, z1]: Vector) -> TriMesh {
        prism(&[[x0, y0], [x1, y0], [x1, y1], [x0, y1]], z0, z1)
    }

    fn turned(mesh: &TriMesh, q: [f64; 4]) -> TriMesh {
        let vertices: Vec<Vector> = mesh
            .vertices()
            .iter()
            .map(|v| rotate_vector(*v, q))
            .collect();
        TriMesh::from_buffers(&vertices, mesh.triangles()).unwrap()
    }

    fn body(mesh: &TriMesh, orientation_xyzw: [f64; 4]) -> PartBody {
        PartBody {
            mesh: mesh.clone(),
            orientation_xyzw,
        }
    }

    fn spec(weld_type: WeldType, side: WeldSide) -> WeldSpec {
        WeldSpec {
            weld_type,
            size_mm: Some(6.0),
            groove: weld_type.usual_groove(),
            location: WeldLocation::Workshop,
            side,
        }
    }

    fn on(line: WeldLine, all_around: bool) -> WeldGeometry {
        WeldGeometry {
            line,
            symbol: WeldSymbol {
                all_around,
                contour: WeldContour::None,
            },
        }
    }

    fn line(
        main: &TriMesh,
        secondary: &TriMesh,
        spec: &WeldSpec,
        geometry: &WeldGeometry,
    ) -> JointLine {
        joint_line(
            &body(main, NO_TURN),
            &body(secondary, NO_TURN),
            spec,
            geometry,
        )
        .unwrap()
    }

    fn runs(joint: JointLine) -> Vec<WeldRun> {
        let JointLine::Runs(runs) = joint else {
            panic!("{joint:?}");
        };
        runs
    }

    fn length(runs: &[WeldRun]) -> f64 {
        runs.iter()
            .map(|r| crate::engine::weld::path_length(&r.points_mm))
            .sum()
    }

    fn base() -> TriMesh {
        block([-100.0, -200.0, -20.0], [100.0, 200.0, 0.0])
    }

    fn rib() -> TriMesh {
        block([-5.0, -100.0, 0.0], [5.0, 100.0, 80.0])
    }

    #[test]
    fn a_rib_is_welded_on_one_side_on_both_or_around() {
        let contact = on(WeldLine::Contact, false);
        let one = |side| {
            runs(line(
                &base(),
                &rib(),
                &spec(WeldType::Fillet, side),
                &contact,
            ))
        };
        let (arrow, other, both) = (
            one(WeldSide::Arrow),
            one(WeldSide::Other),
            one(WeldSide::Both),
        );
        assert_eq!((arrow.len(), other.len(), both.len()), (1, 1, 2));
        assert_eq!(arrow[0].points_mm[0][0], -other[0].points_mm[0][0]);
        assert!((length(&both) - 400.0).abs() < 1e-6);
        let around = runs(line(
            &base(),
            &rib(),
            &spec(WeldType::Fillet, WeldSide::Arrow),
            &on(WeldLine::Contact, true),
        ));
        assert_eq!((around.len(), around[0].points_mm.len()), (1, 5));
        assert!((length(&around) - 420.0).abs() < 1e-6);
    }

    #[test]
    fn welds_overlap_only_along_one_line_on_one_side() {
        let fillet = WeldType::Fillet;
        let weld = |main: &TriMesh, secondary: &TriMesh, side, around| {
            runs(line(
                main,
                secondary,
                &spec(fillet, side),
                &on(WeldLine::Contact, around),
            ))
        };
        let (base, rib) = (base(), rib());
        let arrow = weld(&base, &rib, WeldSide::Arrow, false);
        let other = weld(&base, &rib, WeldSide::Other, false);
        let around = weld(&base, &rib, WeldSide::Both, true);
        assert!(!welds_overlap(fillet, &arrow, &other));
        for one in [&arrow, &other, &around] {
            assert!(welds_overlap(fillet, one, &around));
            assert!(welds_overlap(fillet, &around, one));
        }
        // The order of the parts changes nothing.
        let swapped = weld(&rib, &base, WeldSide::Both, true);
        assert!(welds_overlap(fillet, &around, &swapped));
        // One after the other on one line, and then over each other by a little.
        let piece = |from: f64, to: f64| {
            runs(line(
                &base,
                &rib,
                &spec(fillet, WeldSide::Arrow),
                &on(
                    WeldLine::Manual(vec![[5.0, from, 0.0], [5.0, to, 0.0]]),
                    false,
                ),
            ))
        };
        assert!(!welds_overlap(
            fillet,
            &piece(-50.0, 0.0),
            &piece(0.0, 50.0)
        ));
        assert!(welds_overlap(fillet, &piece(-50.0, 5.0), &piece(50.0, 0.0)));
    }

    #[test]
    fn a_fillet_lies_outside_both_parts_with_its_analytic_volume() {
        let spec = spec(WeldType::Fillet, WeldSide::Both);
        let runs = runs(line(&base(), &rib(), &spec, &on(WeldLine::Contact, false)));
        let solid = solid(&spec, &runs).unwrap();
        assert!((solid.volume_mm3() - 18.0 * 400.0).abs() < 1e-6);
        for &[x, y, z] in solid.mesh().vertices() {
            assert!((-1e-9..=6.0 + 1e-9).contains(&z));
            assert!((5.0 - 1e-9..=11.0 + 1e-9).contains(&x.abs()));
            assert!(y.abs() <= 100.0 + 1e-9);
        }
    }

    #[test]
    fn plates_end_to_end_refuse_a_fillet_and_take_a_groove_weld() {
        let left = block([-100.0, 0.0, 0.0], [0.0, 200.0, 10.0]);
        let right = block([0.0, 0.0, 0.0], [100.0, 200.0, 10.0]);
        let contact = on(WeldLine::Contact, false);
        let fillet = line(
            &left,
            &right,
            &spec(WeldType::Fillet, WeldSide::Both),
            &contact,
        );
        assert_eq!(fillet, JointLine::NoUsableEdge);
        let refused = fillet.required(WeldType::Fillet).unwrap_err();
        assert!(refused.message.contains("groove"), "{}", refused.message);
        let square = spec(WeldType::Square, WeldSide::Arrow);
        let runs = runs(line(&left, &right, &square, &contact));
        assert!((length(&runs) - 200.0).abs() < 1e-6);
        let solid = solid(&square, &runs).unwrap();
        assert!((solid.volume_mm3() - 2.0 * 6.0 * 200.0).abs() < 1e-6);
        for &[x, _, z] in solid.mesh().vertices() {
            // Centred on the joint, from one face of the plates into them.
            assert!(x.abs() <= 1.0 + 1e-9);
            assert!((-1e-9..=10.0 + 1e-9).contains(&z));
        }
    }

    #[test]
    fn an_i_section_on_a_base_plate_is_welded_around_its_outline() {
        let section = [
            [-50.0, -50.0],
            [50.0, -50.0],
            [50.0, -40.0],
            [3.0, -40.0],
            [3.0, 40.0],
            [50.0, 40.0],
            [50.0, 50.0],
            [-50.0, 50.0],
            [-50.0, 40.0],
            [-3.0, 40.0],
            [-3.0, -40.0],
            [-50.0, -40.0],
        ];
        let column = prism(&section, 0.0, 300.0);
        let fillet = spec(WeldType::Fillet, WeldSide::Both);
        let around = runs(line(
            &base(),
            &column,
            &fillet,
            &on(WeldLine::Contact, true),
        ));
        assert_eq!(around.len(), 1);
        assert_eq!(around[0].points_mm.len(), 13);
        let perimeter = 2.0 * 100.0 + 4.0 * 10.0 + 4.0 * 47.0 + 2.0 * 80.0;
        assert!((length(&around) - perimeter).abs() < 1e-6);
        // Without the outline the two sides are the edges across the longest one's direction.
        let sides = runs(line(
            &base(),
            &column,
            &fillet,
            &on(WeldLine::Contact, false),
        ));
        assert!((length(&sides) - (200.0 + 4.0 * 47.0)).abs() < 1e-6);
    }

    #[test]
    fn a_gusset_is_welded_to_a_round_tube_on_both_sides_at_any_angle() {
        use beamcraft_kernel::profile::{Cavity, Point2, extrude};
        let ring = |radius: f64, turn: f64| -> Vec<Point2> {
            (0..32)
                .map(|i| {
                    let (y, x) = (turn * f64::from(i) * std::f64::consts::TAU / 32.0).sin_cos();
                    Point2 {
                        x: radius * x,
                        y: radius * y,
                    }
                })
                .collect()
        };
        let body = extrude(
            &ring(100.0, 1.0),
            &[Cavity::polygon(ring(96.0, -1.0))],
            1000.0,
        )
        .unwrap();
        let tube = TriMesh::from_blob(body.mesh().blob()).unwrap();
        // On an edge of the faceted tube, on the middle of a facet and between; a thin gusset, and
        // one wider than a facet; tight, and with the clearance it is cut with.
        for (degrees, thick, gap) in [
            (0.0_f64, 10.0, 0.0),
            (60.0, 10.0, 0.0),
            (5.625, 10.0, 0.0),
            (5.625, 30.0, 0.0),
            (3.0, 30.0, 0.0),
            (0.0, 10.0, 1.5),
            (60.0, 30.0, 0.5),
        ] {
            let case = format!("{degrees} deg, {thick} mm, gap {gap}");
            let half = thick / 2.0;
            let (sine, cosine) = (degrees.to_radians() / 2.0).sin_cos();
            let gusset = turned(
                &block([100.0 + gap, -half, 100.0], [230.0, half, 300.0]),
                [0.0, 0.0, sine, cosine],
            );
            for (main, secondary) in [(&tube, &gusset), (&gusset, &tube)] {
                let fillet = |side, around| {
                    let spec = spec(WeldType::Fillet, side);
                    let found = runs(line(main, secondary, &spec, &on(WeldLine::Contact, around)));
                    solid(&spec, &found).unwrap();
                    found
                };
                let both = fillet(WeldSide::Both, false);
                assert_eq!(both.len(), 2, "{case}");
                assert!((length(&both) - 400.0).abs() < 1e-3, "{case}");
                for side in [WeldSide::Arrow, WeldSide::Other] {
                    assert!(
                        (length(&fillet(side, false)) - 200.0).abs() < 1e-3,
                        "{case}"
                    );
                }
                // The outline also passes above and below the gusset, over the curve of the tube.
                let around = fillet(WeldSide::Both, true);
                assert_eq!(around.len(), 1, "{case}");
                let over = length(&around) - 400.0 - 2.0 * thick;
                assert!((0.0..0.5).contains(&over), "{case}: {over}");
                for &[x, y, _] in around.iter().flat_map(|run| &run.points_mm) {
                    // On the facets of the tube, never in the air beside them.
                    assert!((99.5..100.01).contains(&x.hypot(y)), "{case}");
                }
            }
        }
    }

    #[test]
    fn a_gusset_with_a_cut_corner_keeps_its_welds_to_a_round_tube() {
        let ring: Vec<[f64; 2]> = (0..32)
            .map(|i| {
                let (y, x) = (f64::from(i) * std::f64::consts::TAU / 32.0).sin_cos();
                [100.0 * x, 100.0 * y]
            })
            .collect();
        let tube = prism(&ring, 0.0, 1000.0);
        // Drawn flat and stood up: x along the radius, y up, the thickness across; the corner at
        // the foot is cut so the weld around the tube passes under it.
        for cut in [5.0, 20.0, 60.0] {
            let flat = prism(
                &[
                    [100.0 + cut, 0.0],
                    [230.0, 0.0],
                    [230.0, 30.0],
                    [130.0, 200.0],
                    [100.0, 200.0],
                    [100.0, cut],
                ],
                -5.0,
                5.0,
            );
            let half = std::f64::consts::FRAC_1_SQRT_2;
            let standing = turned(&flat, [half, 0.0, 0.0, half]);
            for degrees in [0.0_f64, 60.0, 5.625] {
                let (sine, cosine) = (degrees.to_radians() / 2.0).sin_cos();
                let gusset = turned(&standing, [0.0, 0.0, sine, cosine]);
                let spec = spec(WeldType::Fillet, WeldSide::Both);
                let found = runs(line(&tube, &gusset, &spec, &on(WeldLine::Contact, true)));
                solid(&spec, &found).unwrap();
                // Both sides up to the cut, over the top and under the end at the cut.
                let expected = 2.0 * (200.0 - cut) + 20.0;
                let found = length(&found);
                assert!(
                    (found - expected).abs() < 1.0,
                    "cut {cut}, {degrees} deg: {found} of {expected}"
                );
            }
        }
    }

    /// A weld of the usual groove of its type, through the whole thickness.
    fn full(weld_type: WeldType, side: WeldSide) -> WeldSpec {
        WeldSpec {
            size_mm: None,
            ..spec(weld_type, side)
        }
    }

    #[test]
    fn full_penetration_goes_through_from_one_side_and_half_way_from_two() {
        let left = block([-100.0, 0.0, 0.0], [0.0, 200.0, 10.0]);
        let right = block([0.0, 0.0, 0.0], [100.0, 200.0, 10.0]);
        let slope = 30.0_f64.to_radians().tan();
        let made = |spec: &WeldSpec, all| {
            let found = runs(line(&left, &right, spec, &on(WeldLine::Contact, all)));
            let volume = solid(spec, &found).unwrap().volume_mm3();
            (length(&found), volume)
        };
        let near = |(length, volume): (f64, f64), expected: (f64, f64)| {
            assert!((length - expected.0).abs() < 1e-6, "{length} {expected:?}");
            assert!((volume - expected.1).abs() < 0.1, "{volume} {expected:?}");
        };
        let single = full(WeldType::V, WeldSide::Arrow);
        near(made(&single, false), (200.0, 100.0 * slope * 200.0));
        // Both sides and every line are the same X: the ends of the seam are no lines of it.
        let double = full(WeldType::V, WeldSide::Both);
        let half = 25.0 * slope * 400.0;
        near(made(&double, false), (400.0, half));
        near(made(&double, true), (400.0, half));
        // One prepared edge, on the secondary part only.
        let bevel = full(WeldType::Bevel, WeldSide::Arrow);
        near(made(&bevel, false), (200.0, 50.0 * 200.0));
        let found = runs(line(&left, &right, &bevel, &on(WeldLine::Contact, false)));
        for &[x, _, z] in solid(&bevel, &found).unwrap().mesh().vertices() {
            assert!(x > -1e-6 && (-1e-6..=10.0 + 1e-6).contains(&z));
        }
        // A depth past the thickness ends with it; a root face as thick leaves nothing.
        let deep = WeldSpec {
            size_mm: Some(50.0),
            ..single
        };
        near(made(&deep, false), (200.0, 100.0 * slope * 200.0));
        let mut faced = single;
        if let Some(groove) = &mut faced.groove {
            groove.root_face_mm = 10.0;
        }
        let contact = on(WeldLine::Contact, false);
        assert_eq!(line(&left, &right, &faced, &contact), JointLine::TooThin);
        // By points the joint gives the thickness; off the joint nothing does.
        let given = |points: [Vector; 2]| {
            let geometry = on(WeldLine::Manual(points.to_vec()), false);
            line(&left, &right, &single, &geometry)
        };
        let part = runs(given([[0.0, 50.0, 10.0], [0.0, 150.0, 10.0]]));
        assert!((part[0].grooves[0].depth_mm - 10.0).abs() < 1e-6);
        let off = given([[30.0, 50.0, 10.0], [30.0, 150.0, 10.0]]);
        assert_eq!(off, JointLine::NoThickness);
    }

    #[test]
    fn in_a_corner_only_the_standing_part_is_prepared() {
        let contact = on(WeldLine::Contact, false);
        for weld_type in [WeldType::V, WeldType::U] {
            let spec = full(weld_type, WeldSide::Arrow);
            let refused = line(&base(), &rib(), &spec, &contact);
            assert_eq!(refused, JointLine::NoUsableEdge);
        }
        // Whichever part is named first, the groove is in the rib, above the base.
        for (main, secondary) in [(base(), rib()), (rib(), base())] {
            for weld_type in [WeldType::Bevel, WeldType::J] {
                let spec = full(weld_type, WeldSide::Both);
                let found = runs(line(&main, &secondary, &spec, &contact));
                assert_eq!(found.len(), 2);
                for groove in found.iter().flat_map(|run| &run.grooves) {
                    assert!((groove.depth_mm - 5.0).abs() < 1e-6);
                }
                for &[x, _, z] in solid(&spec, &found).unwrap().mesh().vertices() {
                    assert!(z > -1e-6 && x.abs() < 5.0 + 0.001, "{x} {z}");
                }
            }
        }
    }

    #[test]
    fn each_plate_of_a_section_is_penetrated_by_its_own_thickness() {
        // An I section, flanges of 12 and a web of 8, on a base plate.
        let section = prism(
            &[
                [-50.0, -100.0],
                [50.0, -100.0],
                [50.0, -88.0],
                [4.0, -88.0],
                [4.0, 88.0],
                [50.0, 88.0],
                [50.0, 100.0],
                [-50.0, 100.0],
                [-50.0, 88.0],
                [-4.0, 88.0],
                [-4.0, -88.0],
                [-50.0, -88.0],
            ],
            10.0,
            500.0,
        );
        let plate = block([-150.0, -150.0, 0.0], [150.0, 150.0, 10.0]);
        let spec = full(WeldType::Bevel, WeldSide::Both);
        let found = runs(line(&plate, &section, &spec, &on(WeldLine::Contact, true)));
        solid(&spec, &found).unwrap();
        let along = |depth: f64| -> f64 {
            found
                .iter()
                .flat_map(|run| run.points_mm.windows(2).zip(&run.grooves))
                .filter(|(_, groove)| (groove.depth_mm - depth).abs() < 1e-6)
                .map(|(pair, _)| {
                    let d = sub(pair[1], pair[0]);
                    dot(d, d).sqrt()
                })
                .sum()
        };
        assert!((along(4.0) - 2.0 * 176.0).abs() < 1e-6);
        assert!((along(6.0) - 2.0 * (100.0 + 92.0)).abs() < 1e-6);
        // The tips of the flanges are the ends of their strips.
        assert!((length(&found) - 352.0 - 384.0).abs() < 1e-6);
    }

    #[test]
    fn a_tube_is_penetrated_by_its_wall_all_around() {
        let ring = |radius: f64| -> Vec<[f64; 2]> {
            (0..48)
                .map(|i| {
                    let (y, x) = (f64::from(i) * std::f64::consts::TAU / 48.0).sin_cos();
                    [radius * x, radius * y]
                })
                .collect()
        };
        let tube = {
            use beamcraft_kernel::profile::{Cavity, Point2, extrude};
            let points = |ring: Vec<[f64; 2]>| -> Vec<Point2> {
                ring.into_iter().map(|[x, y]| Point2 { x, y }).collect()
            };
            let mut hole = points(ring(96.0));
            hole.reverse();
            let solid = extrude(&points(ring(100.0)), &[Cavity::polygon(hole)], 300.0).unwrap();
            TriMesh::from_blob(solid.mesh().blob()).unwrap()
        };
        let plate = block([-150.0, -150.0, -20.0], [150.0, 150.0, 0.0]);
        let spec = full(WeldType::Bevel, WeldSide::Arrow);
        let found = runs(line(&plate, &tube, &spec, &on(WeldLine::Contact, true)));
        solid(&spec, &found).unwrap();
        // The outside and the inside meet half way through the wall.
        assert_eq!(found.len(), 2);
        for groove in found.iter().flat_map(|run| &run.grooves) {
            assert!((groove.depth_mm - 2.0).abs() < 0.01, "{groove:?}");
        }
    }

    #[test]
    fn a_rib_cut_clear_of_a_bend_has_no_stubs_at_the_cut() {
        // A bent plate of 8 mm on an inner radius of 8, and a rib in its corner cut by 12.
        let arc = |radius: f64, from: i32, to: i32| {
            let turn = move |i: i32| f64::from(from + (to - from) * i / 8).to_radians();
            (0..=8).map(move |i| {
                let (sine, cosine) = turn(i).sin_cos();
                [16.0 + radius * cosine, 16.0 + radius * sine]
            })
        };
        let mut section: Vec<[f64; 2]> = arc(16.0, 180, 270).collect();
        section.extend([[200.0, 0.0], [200.0, 8.0]]);
        section.extend(arc(8.0, 270, 180));
        section.extend([[8.0, 100.0], [0.0, 100.0]]);
        let bent = prism(&section, 0.0, 300.0);
        let rib = prism(
            &[
                [20.0, 8.0],
                [150.0, 8.0],
                [150.0, 40.0],
                [40.0, 80.0],
                [8.0, 80.0],
                [8.0, 20.0],
            ],
            100.0,
            108.0,
        );
        let spec = spec(WeldType::Fillet, WeldSide::Both);
        let found = runs(line(&bent, &rib, &spec, &on(WeldLine::Contact, true)));
        assert_eq!(found.len(), 2, "one around each straight side: {found:?}");
        assert!((length(&found) - 2.0 * (130.0 + 60.0) - 4.0 * 8.0).abs() < 1.0);
    }

    #[test]
    fn a_stiffener_is_welded_to_the_web_and_both_flanges() {
        // A channel open to +X; the stiffener fills it, clear of the inner corners.
        let channel = prism(
            &[
                [0.0, -100.0],
                [100.0, -100.0],
                [100.0, -90.0],
                [10.0, -90.0],
                [10.0, 90.0],
                [100.0, 90.0],
                [100.0, 100.0],
                [0.0, 100.0],
            ],
            -500.0,
            500.0,
        );
        // Tight between the flanges, or cut with the clearance it needs to be fitted.
        for gap in [0.0, 2.0] {
            let half = 90.0 - gap;
            let stiffener = prism(
                &[
                    [30.0, -half],
                    [90.0, -half],
                    [90.0, half],
                    [30.0, half],
                    [10.0, 70.0],
                    [10.0, -70.0],
                ],
                0.0,
                10.0,
            );
            for weld_type in [WeldType::Fillet, WeldType::Square] {
                let around = |on_all| {
                    let spec = spec(weld_type, WeldSide::Both);
                    let geometry = on(WeldLine::Contact, on_all);
                    let found = runs(line(&channel, &stiffener, &spec, &geometry));
                    solid(&spec, &found).unwrap();
                    length(&found)
                };
                // The web and both flanges on both faces of the plate; all around a fillet weld
                // adds the six short lines across the thickness at their ends.
                let faces = 2.0 * (140.0 + 60.0 + 60.0);
                assert!((around(false) - faces).abs() < 1e-6, "{gap} {weld_type:?}");
                let ends = if weld_type.is_groove() { 0.0 } else { 60.0 };
                assert!(
                    (around(true) - faces - ends).abs() < 1e-6,
                    "{gap} {weld_type:?}"
                );
            }
        }
    }

    #[test]
    fn neighbouring_segments_share_their_corners_after_storage() {
        // A turned rib far from the origin: each segment computes the common corner on its own.
        let (sine, cosine) = 0.37_f64.sin_cos();
        let placed = |mesh: &TriMesh| {
            let vertices: Vec<Vector> = mesh
                .vertices()
                .iter()
                .map(|&[x, y, z]| {
                    [
                        x * cosine - y * sine + 3991.25,
                        x * sine + y * cosine - 120.55,
                        z + 1595.3,
                    ]
                })
                .collect();
            TriMesh::from_buffers(&vertices, mesh.triangles()).unwrap()
        };
        let spec = spec(WeldType::Fillet, WeldSide::Both);
        let around = on(WeldLine::Contact, true);
        let found = runs(line(&placed(&base()), &placed(&rib()), &spec, &around));
        let weld = solid(&spec, &found).unwrap();
        let count = |points: Vec<Vector>| {
            points
                .iter()
                .map(|point| point.map(f64::to_bits))
                .collect::<std::collections::BTreeSet<_>>()
                .len()
        };
        let exact = weld.mesh().vertices().to_vec();
        let stored = exact
            .iter()
            .map(|p| p.map(|v| f64::from(v as f32)))
            .collect();
        assert_eq!(count(exact), count(stored));
    }

    #[test]
    fn the_arrow_side_turns_with_the_main_part() {
        let half = 0.4_f64;
        let q = [0.0, 0.0, half.sin(), half.cos()];
        let fillet = spec(WeldType::Fillet, WeldSide::Arrow);
        let contact = on(WeldLine::Contact, false);
        let straight = runs(line(&base(), &rib(), &fillet, &contact));
        let (main, secondary) = (turned(&base(), q), turned(&rib(), q));
        let turned =
            runs(joint_line(&body(&main, q), &body(&secondary, q), &fillet, &contact).unwrap());
        let middle = |run: &WeldRun| along(run.points_mm[0], run.points_mm[1], 1.0);
        let expected = rotate_vector(middle(&straight[0]), q);
        let found = middle(&turned[0]);
        assert!(
            expected
                .iter()
                .zip(found)
                .all(|(a, b)| (a - b).abs() < 1e-3),
            "{expected:?} {found:?}"
        );
    }

    #[test]
    fn a_line_by_points_takes_the_joint_it_lies_on_and_stands_upright_elsewhere() {
        let fillet = spec(WeldType::Fillet, WeldSide::Arrow);
        let given = |points: [Vector; 2]| {
            let geometry = on(WeldLine::Manual(points.to_vec()), false);
            runs(line(&base(), &rib(), &fillet, &geometry)).remove(0)
        };
        let part = given([[-5.0, -30.0, 0.0], [-5.0, 40.0, 0.0]]);
        assert_eq!(part.points_mm, [[-5.0, -30.0, 0.0], [-5.0, 40.0, 0.0]]);
        // The legs run away from the rib and up the rib, not into it.
        assert!(part.legs[0].iter().any(|leg| leg[0] < -0.999));
        assert!(part.legs[0].iter().any(|leg| leg[2] > 0.999));
        let free = given([[60.0, 0.0, 50.0], [60.0, 90.0, 50.0]]);
        assert_eq!(free.legs, [[[-1.0, 0.0, 0.0], [0.0, 0.0, 1.0]]]);
    }

    #[test]
    fn parts_apart_give_no_line() {
        let far = block([-5.0, -100.0, 30.0], [5.0, 100.0, 80.0]);
        let joint = line(
            &base(),
            &far,
            &spec(WeldType::Fillet, WeldSide::Both),
            &on(WeldLine::Contact, false),
        );
        assert_eq!(joint, JointLine::Apart);
        assert!(joint.clone().followed().is_empty());
        assert_eq!(
            joint.required(WeldType::Fillet).unwrap_err().code,
            ErrorCode::UnsupportedGeometry
        );
    }
}

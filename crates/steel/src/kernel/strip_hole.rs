// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Through holes normal to one flat strip of a folded plate (the A10 directional pass).
//!
//! The folded body is the G13 loft of the sheet's cross-section along the fold direction, so
//! a flat leg of the sheet is one pair of broad wall faces: two planar quads the thickness
//! apart, each one face of the body's face table. A hole lies strictly inside the leg and runs
//! normal to it, so no boolean on the folded body is needed: both broad faces are
//! re-triangulated with the hole rings added as further holes (the faces' own loops are kept
//! vertex for vertex, as the through hole of a plate keeps its caps), the rings are joined by
//! the hole walls, and the G09 seal certifies the candidate against the analytic volume (the
//! body minus each ring's prism, `area x thickness`), its Euler characteristic and its genus.
//!
//! The strip frame is `(u, v, w)`: `u` runs along the fold direction, `v` is the developed
//! distance across the leg and `w` is the leg's normal. `project` maps a body point to
//! `(u, v)`; the frame's normal `u x v` is the outward normal of face `faces.0`, and
//! `faces.1` faces the other way. Each hole is clockwise in `(u, v)`, so it is clockwise on
//! both faces, and its walls are `cut:f.h<ordinal>.s<k>` (edge `k` of the ring): the ids of
//! the through hole of a plate.

use beamcraft_kernel::diagnostic::Stage;
use beamcraft_kernel::enclosure::Enclosure;
use beamcraft_kernel::ops::body::{Body, MAX_ORDINAL};
use beamcraft_kernel::ops::diagnostic::{OpCode, OpDefect, OpFailure, OpField};
use beamcraft_kernel::ops::hole::prism_volume;
use beamcraft_kernel::ops::seal::{Candidate, Expect, OpKind, OpResult, seal};
use beamcraft_kernel::ops::section::{CapLoop, area_sign, chain_loops, triangulate_cap};
use beamcraft_kernel::ops::{ExactBudget, OpLimits, OpStats};
use beamcraft_kernel::profile::{Cavity, MAX_CONTOUR_POINTS, Point2};
use beamcraft_kernel::trimesh::{MAX_COORDINATE_MM, TriMesh};

/// One through hole of a flat strip: the ordinal naming its walls and its authoritative
/// clockwise polygon in the strip frame.
#[derive(Debug, Clone, PartialEq)]
pub struct StripHole {
    /// The ordinal naming the walls (`cut:f.h<ordinal>.s<k>`), at most 999.
    pub ordinal: u16,
    /// The clockwise polygon in the strip's `(u, v)` frame, 3 to 1024 points.
    pub polygon_mm: Vec<[f64; 2]>,
}

/// The four corners of one broad face of the strip, counter-clockwise in `(u, v)` and started
/// at its smallest corner: `A, B, C, D`, with `B` along `+u` from `A` and `D` along `+v`.
fn face_frame(
    mesh: &TriMesh,
    face: usize,
    project: &impl Fn([f64; 3]) -> [f64; 2],
    budget: &mut ExactBudget,
) -> Result<CapLoop, OpFailure> {
    let unsupported =
        || OpFailure::unsupported(OpField::Body, OpDefect::BodyCapFaces, Stage::Build);
    let mut edges: Vec<(u32, u32)> = Vec::new();
    for (triangle, owner) in mesh.triangles().iter().zip(mesh.faces()) {
        if usize::from(*owner) == face {
            let [a, b, c] = *triangle;
            edges.extend([(a, b), (b, c), (c, a)]);
        }
    }
    // An edge the face uses once bounds it; one shared by two of its triangles is interior.
    let boundary: Vec<(u32, u32)> = edges
        .iter()
        .copied()
        .filter(|(a, b)| !edges.contains(&(*b, *a)))
        .collect();
    let loops = chain_loops(&boundary, 2).map_err(|_| unsupported())?;
    let [ring] = <[Vec<u32>; 1]>::try_from(loops).map_err(|_| unsupported())?;
    if ring.len() != 4 {
        return Err(unsupported());
    }
    let mut corners = Vec::with_capacity(4);
    for id in &ring {
        let point = mesh
            .vertices()
            .get(usize::try_from(*id).map_err(|_| unsupported())?)
            .copied()
            .ok_or_else(unsupported)?;
        corners.push((project(point), point));
    }
    let mut ids = ring;
    let flat: Vec<[f64; 2]> = corners.iter().map(|(q, _)| *q).collect();
    if area_sign(&flat, budget)? < 0 {
        corners.reverse();
        ids.reverse();
    }
    let first = corners
        .iter()
        .enumerate()
        .min_by(|(_, (p, _)), (_, (q, _))| p[0].total_cmp(&q[0]).then(p[1].total_cmp(&q[1])))
        .map_or(0, |(index, _)| index);
    corners.rotate_left(first);
    ids.rotate_left(first);
    Ok(CapLoop {
        ids,
        xyz: corners.iter().map(|(_, point)| *point).collect(),
    })
}

/// Cuts `holes` normal to the flat strip whose two broad faces are the body faces `faces.0`
/// and `faces.1` (`faces.0` is the one whose outward normal is the `(u, v)` frame's normal).
/// `extent` is the strip's `[u_min, u_max, v_min, v_max]`; every hole polygon lies in `(u, v)`
/// inside it, clockwise. The rings are placed on each face by the affine map of that face's
/// own corners, so they sit on the face planes whatever the fold direction. The result is the
/// body with every wall id it had plus the `cut:f.h<ordinal>.s<k>` walls; a refusal carries no
/// partial result.
pub fn strip_through_holes(
    body: &Body,
    faces: (usize, usize),
    project: impl Fn([f64; 3]) -> [f64; 2] + Copy,
    extent: [f64; 4],
    thickness_mm: f64,
    holes: &[StripHole],
) -> Result<OpResult, OpFailure> {
    let limits = &OpLimits::DEFAULT;
    let refuse = |code, defect, stage| OpFailure::new(code, OpField::Cutter, defect, stage);
    let internal = || OpFailure::self_check(OpDefect::ResultNotCertified, Stage::Build);
    let (u0, u1, v0, v1) = (extent[0], extent[1], extent[2], extent[3]);
    if holes.is_empty()
        || !(u0.is_finite()
            && u1.is_finite()
            && v0.is_finite()
            && v1.is_finite()
            && u0 < u1
            && v0 < v1)
        || !(thickness_mm.is_finite() && thickness_mm > 0.0)
    {
        return Err(refuse(
            OpCode::NotPositive,
            OpDefect::CutterRange,
            Stage::Ranges,
        ));
    }
    if faces.0 == faces.1
        || body.face_table().get(faces.0).is_none()
        || body.face_table().get(faces.1).is_none()
    {
        return Err(OpFailure::unsupported(
            OpField::Body,
            OpDefect::BodyCapFaces,
            Stage::Build,
        ));
    }
    let narrow = |face: usize| u16::try_from(face).map_err(|_| internal());
    let faces = (narrow(faces.0)?, narrow(faces.1)?);
    let mut ring_points = 0_usize;
    for hole in holes {
        let count = hole.polygon_mm.len();
        if !(3..=MAX_CONTOUR_POINTS).contains(&count) {
            return Err(refuse(OpCode::ContourInvalid, OpDefect::None, Stage::Caps));
        }
        if hole.ordinal > MAX_ORDINAL {
            return Err(refuse(OpCode::AboveLimit, OpDefect::Ordinal, Stage::Caps));
        }
        if hole.polygon_mm.iter().flatten().any(|v| !v.is_finite()) {
            return Err(refuse(OpCode::NonFinite, OpDefect::None, Stage::Finiteness));
        }
        if hole
            .polygon_mm
            .iter()
            .flatten()
            .any(|v| v.abs() > MAX_COORDINATE_MM)
        {
            return Err(refuse(OpCode::AboveLimit, OpDefect::None, Stage::Caps));
        }
        let stem = format!("cut:f.h{}", hole.ordinal);
        if body
            .face_table()
            .iter()
            .any(|id| id == &stem || id.starts_with(&format!("{stem}.")))
        {
            return Err(OpFailure::new(
                OpCode::BlobInvalid,
                OpField::FaceTable,
                OpDefect::Ordinal,
                Stage::Validation,
            ));
        }
        ring_points = ring_points.saturating_add(count);
    }
    let mesh = body.mesh();
    let mut budget = ExactBudget::new(limits.max_exact_predicates);
    let frames = [
        face_frame(mesh, usize::from(faces.0), &project, &mut budget)?,
        face_frame(mesh, usize::from(faces.1), &project, &mut budget)?,
    ];
    let sub = |p: [f64; 3], q: [f64; 3]| [p[0] - q[0], p[1] - q[1], p[2] - q[2]];
    let unit = |v: [f64; 3]| -> Result<[f64; 3], OpFailure> {
        let length = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        if !(length.is_finite() && length > 0.0) {
            return Err(internal());
        }
        Ok([v[0] / length, v[1] / length, v[2] / length])
    };
    let at = |frame: &CapLoop, p: [f64; 2]| -> Result<[f64; 3], OpFailure> {
        let (a, b, d) = match (frame.xyz.first(), frame.xyz.get(1), frame.xyz.get(3)) {
            (Some(a), Some(b), Some(d)) => (*a, *b, *d),
            _ => return Err(internal()),
        };
        let (along, across) = ((p[0] - u0) / (u1 - u0), (p[1] - v0) / (v1 - v0));
        let (along_axis, across_axis) = (sub(b, a), sub(d, a));
        Ok([
            a[0] + along * along_axis[0] + across * across_axis[0],
            a[1] + along * along_axis[1] + across * across_axis[1],
            a[2] + along * along_axis[2] + across * across_axis[2],
        ])
    };
    // New vertices: every ring on each of the two faces.
    let mut vertices: Vec<[f64; 3]> = mesh.vertices().to_vec();
    let mut rings: Vec<[CapLoop; 2]> = Vec::with_capacity(holes.len());
    for hole in holes {
        let empty = || CapLoop {
            ids: Vec::new(),
            xyz: Vec::new(),
        };
        let mut pair = [empty(), empty()];
        for (frame, ring) in frames.iter().zip(pair.iter_mut()) {
            ring.xyz = hole
                .polygon_mm
                .iter()
                .map(|p| at(frame, *p))
                .collect::<Result<_, _>>()?;
            let first = vertices.len();
            vertices.extend(ring.xyz.iter().copied());
            ring.ids = (0..hole.polygon_mm.len())
                .map(|k| u32::try_from(first.saturating_add(k)).map_err(|_| internal()))
                .collect::<Result<_, _>>()?;
        }
        rings.push(pair);
    }
    let caps: Vec<Vec<[u32; 3]>> = frames
        .iter()
        .enumerate()
        .map(|(side, frame)| {
            let list: Vec<CapLoop> = rings
                .iter()
                .filter_map(|pair| pair.get(side).cloned())
                .collect();
            triangulate_cap(
                frame,
                &list,
                project,
                limits,
                body.tolerance(),
                OpField::Cap,
                false,
            )
        })
        .collect::<Result<_, _>>()?;
    let mut triangles: Vec<[u32; 3]> = Vec::new();
    let mut owners: Vec<u16> = Vec::new();
    for (triangle, owner) in mesh.triangles().iter().zip(mesh.faces()) {
        if *owner == faces.0 || *owner == faces.1 {
            continue;
        }
        triangles.push(*triangle);
        owners.push(*owner);
    }
    for (side, cap) in caps.iter().enumerate() {
        let owner = if side == 0 { faces.0 } else { faces.1 };
        // The frame's own face is counter-clockwise in `(u, v)`; the opposite face is wound
        // the other way round to face outward.
        for [a, b, c] in cap {
            triangles.push(if side == 0 {
                [*a, *b, *c]
            } else {
                [*a, *c, *b]
            });
            owners.push(owner);
        }
    }
    let (a, b, d) = match (
        frames.first().and_then(|f| f.xyz.first()),
        frames.first().and_then(|f| f.xyz.get(1)),
        frames.first().and_then(|f| f.xyz.get(3)),
    ) {
        (Some(a), Some(b), Some(d)) => (*a, *b, *d),
        _ => return Err(internal()),
    };
    let (axis_u, axis_v) = (unit(sub(b, a))?, unit(sub(d, a))?);
    let mut face_ids = body.face_table().to_vec();
    let mut normals = body.face_normals().to_vec();
    let mut analytic = body.volume_mm3();
    let mut new_vertices = 0_usize;
    for (hole, pair) in holes.iter().zip(&rings) {
        let cavity = Cavity::polygon(
            hole.polygon_mm
                .iter()
                .map(|p| Point2::new(p[0], p[1]))
                .collect(),
        );
        let removed = prism_volume(&cavity, 0.0, thickness_mm)?;
        analytic = analytic
            .add(Enclosure {
                lo: -removed.hi,
                hi: -removed.lo,
            })
            .ok_or_else(|| {
                OpFailure::numeric(OpField::Volume, OpDefect::NumericRange, Stage::Quantities)
            })?;
        let count = hole.polygon_mm.len();
        new_vertices = new_vertices.saturating_add(2 * count);
        for k in 0..count {
            let j = (k + 1) % count;
            let (p, q) = match (hole.polygon_mm.get(k), hole.polygon_mm.get(j)) {
                (Some(p), Some(q)) => (*p, *q),
                _ => return Err(internal()),
            };
            let (dx, dy) = (q[0] - p[0], q[1] - p[1]);
            let length = (dx * dx + dy * dy).sqrt();
            // The outward normal of a clockwise ring's edge points into the hole.
            let (towards_u, towards_v) = (dy / length, -dx / length);
            let normal = unit([
                towards_u * axis_u[0] + towards_v * axis_v[0],
                towards_u * axis_u[1] + towards_v * axis_v[1],
                towards_u * axis_u[2] + towards_v * axis_v[2],
            ])?;
            face_ids.push(format!("cut:f.h{}.s{k}", hole.ordinal));
            normals.push(Some(normal.map(|v| if v == 0.0 { 0.0 } else { v })));
            let wall = u16::try_from(face_ids.len().saturating_sub(1)).map_err(|_| internal())?;
            let id = |side: usize, at: usize| -> Result<u32, OpFailure> {
                pair.get(side)
                    .and_then(|ring| ring.ids.get(at))
                    .copied()
                    .ok_or_else(internal)
            };
            // The ring on the face against the frame normal is the near ring, as the bottom
            // ring of a plate's hole.
            let (bk, bj, tk, tj) = (id(1, k)?, id(1, j)?, id(0, k)?, id(0, j)?);
            triangles.push([bk, bj, tj]);
            triangles.push([bk, tj, tk]);
            owners.push(wall);
            owners.push(wall);
        }
    }
    let shell = body.analysis().shells().first().ok_or_else(internal)?;
    let count = i64::try_from(holes.len()).map_err(|_| internal())?;
    let stats = OpStats {
        triangles_in: mesh.triangles().len(),
        triangles_out: 0,
        new_vertices,
        loops: holes.len().saturating_mul(2).saturating_add(2),
        cap_points: ring_points.saturating_mul(2).saturating_add(8),
        exact_predicates: budget.used(),
    };
    seal(
        Candidate {
            vertices,
            triangles,
            faces: owners,
            face_ids,
            normals,
        },
        body.tolerance(),
        limits,
        Expect {
            kind: OpKind::ThroughHole,
            euler: count
                .checked_mul(2)
                .and_then(|twice| shell.euler_characteristic.checked_sub(twice)),
            genus: shell
                .genus
                .and_then(|g| u32::try_from(count).ok().and_then(|w| g.checked_add(w))),
            analytic_volume: Some(analytic),
            plane_deviation_mm: None,
            stats,
        },
        &mut |_| false,
    )
}

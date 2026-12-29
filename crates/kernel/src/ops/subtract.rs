// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Subtraction of a convex polyhedron from a certified body.
//!
//! The pilot plane cut and through hole only remove material through a whole body. Steel
//! detailing also needs cuts that end inside material (a cope at a beam end, a notch at a plate
//! edge, a pocket), that cross the outline, or that follow an earlier oblique cut. All of them
//! are the subtraction of a convex cutter: the intersection of closed half-spaces
//! `normal . (p - point) <= 0`, one per [`CutPlane`] (the normals point out of the cutter).
//! A non-convex cutter is several calls with its convex pieces.
//!
//! # Method
//!
//! * **Split.** Every triangle of the body is split by every cutter plane in turn, with the
//!   exact side predicate of the plane cut, but for a vertex within a rounding of the plane, which
//!   counts as on it. A strictly crossing edge gets one new vertex, the
//!   correctly rounded exact intersection, shared by both triangles of the edge, so the split
//!   surface has no T-junction. A vertex exactly on the plane is used as it is.
//! * **Contact.** A body face lying in a cutter plane is resolved as if the cutter were moved
//!   off it by an infinitesimal amount: outward when the face looks the same way as the cutter
//!   face (a cut flush with the surface removes that surface), inward when they look at each
//!   other (a cutter that only touches the body removes nothing there). One plane with both
//!   kinds of contact is refused.
//! * **Classify.** A piece inside every half-space is inside the cutter and is dropped.
//! * **Caps.** The new faces are the parts of the cutter faces inside the body. On each cutter
//!   plane the section edges of the kept surface that lie inside the cutter face form chains;
//!   the chains are closed along the boundary of the cutter face (its corners are the
//!   intersection points of three planes, computed once per triple so neighbouring caps share
//!   them). Loops are grouped into outer loops and holes and triangulated by the G05 code.
//! * **Seal.** The candidate is canonicalised and certified by the G06 analysis like every other
//!   operation; anything but one closed, outward, non-degenerate shell is refused. There is no
//!   healing.
//!
//! Local feature ids: input faces keep their ids; the cap on cutter plane `k` of convex piece
//! `piece` of operation `ordinal` is `cut:f.g<ordinal>.<piece>-<k>`, or `cut:f.e...` for a cut
//! along an edge ([`CapFamily`]).

use super::body::{Body, MAX_ORDINAL};
use super::diagnostic::{OpCode, OpDefect, OpFailure, OpField};
use super::plane::CutPlane;
use super::seal::{Candidate, Expect, OpKind, OpResult, seal};
use super::section::{CapLoop, area_sign, canonical_loop, triangulate_cap};
use super::{ExactBudget, OpLimits, OpStats, poll};
use crate::diagnostic::Stage;
use crate::exact::project;
use core::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

/// Most planes of one convex cutter.
pub const MAX_CUTTER_PLANES: usize = 48;

/// How far off a plane rounding may leave a vertex that belongs on it, in millimetres.
const ON_PLANE_MM: f64 = 1e-9;

/// Planes that close an unbounded cutter around the body.
const BOX_PLANES: usize = 6;

fn cmp_point(a: [f64; 3], b: [f64; 3]) -> Ordering {
    a[0].total_cmp(&b[0])
        .then(a[1].total_cmp(&b[1]))
        .then(a[2].total_cmp(&b[2]))
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn internal() -> OpFailure {
    OpFailure::self_check(OpDefect::ResultNotCertified, Stage::Build)
}

fn at<T: Copy>(items: &[T], index: u32) -> Result<T, OpFailure> {
    usize::try_from(index)
        .ok()
        .and_then(|i| items.get(i))
        .copied()
        .ok_or_else(internal)
}

/// One triangle of the split surface: vertex ids, the face it belongs to, and one bit per
/// plane that is set when the triangle lies inside that plane's half-space.
#[derive(Debug, Clone, Copy)]
struct Piece {
    corners: [u32; 3],
    face: u16,
    source: u32,
    inside: u64,
}

/// Which numbered records a cutter belongs to. Two families count on their own, so their caps are
/// told apart by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapFamily {
    /// A hole, or a cut by a polygon or a part: `cut:f.g`.
    Through,
    /// A cut along an edge: `cut:f.e`.
    Edge,
}

impl CapFamily {
    const fn stem(self) -> &'static str {
        match self {
            Self::Through => "cut:f.g",
            Self::Edge => "cut:f.e",
        }
    }
}

/// Subtracts the convex cutter bounded by `planes` from `body`, with the default bounds and no
/// cancellation. `ordinal` (at most 999) and `piece` (the convex piece of a larger cutter,
/// at most 999) name the caps after the stem of `family`: `cut:f.g<ordinal>.<piece>-<k>`.
pub fn convex_subtract(
    body: &Body,
    planes: &[CutPlane],
    family: CapFamily,
    ordinal: u16,
    piece: u16,
) -> Result<OpResult, OpFailure> {
    convex_subtract_with(
        body,
        planes,
        family,
        ordinal,
        piece,
        &OpLimits::DEFAULT,
        |_| false,
    )
}

/// Subtracts with explicit bounds and the F06 cancellation points (`Validation`, `Build`, then
/// those of the certification).
pub fn convex_subtract_with(
    body: &Body,
    planes: &[CutPlane],
    family: CapFamily,
    ordinal: u16,
    piece: u16,
    limits: &OpLimits,
    mut cancelled: impl FnMut(Stage) -> bool,
) -> Result<OpResult, OpFailure> {
    poll(&mut cancelled, Stage::Validation)?;
    if planes.is_empty() || planes.len() > MAX_CUTTER_PLANES {
        return Err(OpFailure::new(
            OpCode::AboveLimit,
            OpField::Cutter,
            OpDefect::None,
            Stage::Caps,
        ));
    }
    for plane in planes {
        plane.validate()?;
    }
    if ordinal > MAX_ORDINAL || piece > MAX_ORDINAL {
        return Err(OpFailure::new(
            OpCode::AboveLimit,
            OpField::Cutter,
            OpDefect::Ordinal,
            Stage::Caps,
        ));
    }
    let cap_ids: Vec<String> = (0..planes.len())
        .map(|k| format!("{}{ordinal}.{piece}-{k}", family.stem()))
        .collect();
    if cap_ids.iter().any(|id| body.face_table().contains(id)) {
        return Err(OpFailure::new(
            OpCode::BlobInvalid,
            OpField::FaceTable,
            OpDefect::Ordinal,
            Stage::Validation,
        ));
    }
    poll(&mut cancelled, Stage::Build)?;

    let mesh = body.mesh();
    let original = mesh.vertices().len();
    let mut positions: Vec<[f64; 3]> = mesh.vertices().to_vec();
    let mut on: Vec<u64> = vec![0; original];
    let mut created_by: Vec<Option<usize>> = vec![None; original];
    let mut pieces: Vec<Piece> = mesh
        .triangles()
        .iter()
        .zip(mesh.faces())
        .zip(0u32..)
        .map(|((corners, face), source)| Piece {
            corners: *corners,
            face: *face,
            source,
            inside: 0,
        })
        .collect();

    // Close the cutter with a box around the body, so every cutter face is a bounded polygon.
    let mut all = planes.to_vec();
    all.extend(bounding_planes(&positions));
    let count = all.len();
    let full: u64 = if count >= 64 {
        u64::MAX
    } else {
        (1u64 << count) - 1
    };

    let mut budget = ExactBudget::new(limits.max_exact_predicates);
    let mut stats = OpStats {
        triangles_in: pieces.len(),
        ..OpStats::default()
    };
    for (k, plane) in all.iter().enumerate() {
        let bit = 1u64 << k;
        // The exact side of every vertex; on-plane vertices are marked. A vertex an earlier cut
        // left on this plane is off it by its rounding only, and counts as on it.
        let n = plane.normal();
        let reach = ON_PLANE_MM * dot(n, n).sqrt();
        let mut sides: Vec<i8> = Vec::with_capacity(positions.len());
        for (v, p) in positions.iter().enumerate() {
            let (sign, value) = plane.evaluate(*p, &mut budget)?;
            let sign = if value.abs() <= reach { 0 } else { sign };
            if sign == 0
                && let Some(mark) = on.get_mut(v)
            {
                *mark |= bit;
            }
            sides.push(sign);
        }
        let side = |v: u32| at(&sides, v);
        // Contact: which side a body face lying in this plane counts on.
        let mut contact: Option<i8> = None;
        for piece in &pieces {
            let [a, b, c] = piece.corners;
            if side(a)? != 0 || side(b)? != 0 || side(c)? != 0 {
                continue;
            }
            let (pa, pb, pc) = (at(&positions, a)?, at(&positions, b)?, at(&positions, c)?);
            if !touches_face(&all, k, [pa, pb, pc]) {
                continue;
            }
            // The normal of a flat face; a sliver of it may have none to speak of.
            let looks = match body.face_normals().get(usize::from(piece.face)) {
                Some(Some(normal)) => *normal,
                _ => cross(sub(pb, pa), sub(pc, pa)),
            };
            let facing = dot(looks, plane.normal());
            // Looking the same way: the cutter grows past the face (inside); else it shrinks.
            let wanted = if facing > 0.0 { -1 } else { 1 };
            if contact.is_some_and(|c| c != wanted) {
                return Err(OpFailure::unsupported(
                    OpField::Cutter,
                    OpDefect::PlaneCoplanarFace,
                    Stage::Build,
                ));
            }
            contact = Some(wanted);
        }
        let tie = contact.unwrap_or(-1);

        let mut crossing: BTreeMap<(u32, u32), u32> = BTreeMap::new();
        let mut split: Vec<Piece> = Vec::with_capacity(pieces.len());
        for piece in &pieces {
            let ids = piece.corners;
            let s = [side(ids[0])?, side(ids[1])?, side(ids[2])?];
            let positive = s.iter().any(|v| *v > 0);
            let negative = s.iter().any(|v| *v < 0);
            if !(positive && negative) {
                let inside = if positive {
                    false
                } else if negative {
                    true
                } else {
                    tie < 0
                };
                split.push(Piece {
                    inside: piece.inside | if inside { bit } else { 0 },
                    ..*piece
                });
                continue;
            }
            let mut above: Vec<u32> = Vec::with_capacity(4);
            let mut below: Vec<u32> = Vec::with_capacity(4);
            for i in 0..3 {
                let current = *ids.get(i).ok_or_else(internal)?;
                let next = *ids.get((i + 1) % 3).ok_or_else(internal)?;
                let (sc, sn) = (
                    *s.get(i).ok_or_else(internal)?,
                    *s.get((i + 1) % 3).ok_or_else(internal)?,
                );
                if sc >= 0 {
                    above.push(current);
                }
                if sc <= 0 {
                    below.push(current);
                }
                if sc * sn < 0 {
                    let key = (current.min(next), current.max(next));
                    let id = match crossing.get(&key) {
                        Some(id) => *id,
                        None => {
                            let point = plane
                                .intersection(at(&positions, key.0)?, at(&positions, key.1)?)?;
                            let id = u32::try_from(positions.len()).map_err(|_| internal())?;
                            positions.push(point);
                            let shared = at(&on, key.0)? & at(&on, key.1)?;
                            on.push(shared | bit);
                            created_by.push(Some(k));
                            crossing.insert(key, id);
                            id
                        }
                    };
                    above.push(id);
                    below.push(id);
                }
            }
            for (polygon, inside) in [(above, false), (below, true)] {
                for corners in fan(&polygon, &positions)? {
                    split.push(Piece {
                        corners,
                        face: piece.face,
                        source: piece.source,
                        inside: piece.inside | if inside { bit } else { 0 },
                    });
                }
            }
        }
        if split.len() > limits.max_triangles {
            return Err(OpFailure::new(
                OpCode::AboveLimit,
                OpField::Limits,
                OpDefect::BudgetTriangles,
                Stage::Build,
            ));
        }
        pieces = split;
    }

    let removed = pieces.iter().filter(|p| p.inside == full).count();
    if removed == 0 {
        return Err(OpFailure::new(
            OpCode::OpNoEffect,
            OpField::Cutter,
            OpDefect::PlaneOutside,
            Stage::Build,
        ));
    }
    if removed == pieces.len() {
        return Err(OpFailure::new(
            OpCode::OpNoEffect,
            OpField::Cutter,
            OpDefect::PlaneEmpty,
            Stage::Build,
        ));
    }
    let mut owner: BTreeMap<(u32, u32), usize> = BTreeMap::new();
    for (index, piece) in pieces.iter().enumerate() {
        let [a, b, c] = piece.corners;
        for edge in [(a, b), (b, c), (c, a)] {
            if owner.insert(edge, index).is_some() {
                return Err(OpFailure::unsupported(
                    OpField::Mesh,
                    OpDefect::ResultOverlapping,
                    Stage::Build,
                ));
            }
        }
    }

    stats.new_vertices = positions.len() - original;
    let split = Split {
        body,
        planes,
        all: &all,
        full,
        pieces: &pieces,
        owner: &owner,
        original,
        positions: &positions,
        on: &on,
        created_by: &created_by,
        cap_ids: &cap_ids,
        limits,
    };
    // Faces laid out anew from their outlines are free of the slivers the split leaves around a
    // many-sided cutter. Where an outline cannot be laid out, the split pieces stay as they are.
    let used = budget.used();
    let mut assemble = |outlines: Option<Outlines>| {
        let mut budget = ExactBudget::new(limits.max_exact_predicates.saturating_sub(used));
        let mut stats = stats;
        let (candidate, deviation) = split.assemble(outlines.as_ref(), &mut budget, &mut stats)?;
        stats.exact_predicates = used + budget.used();
        seal(
            candidate,
            body.tolerance(),
            limits,
            Expect {
                kind: OpKind::ConvexSubtract,
                euler: None,
                genus: None,
                analytic_volume: None,
                plane_deviation_mm: Some(deviation),
                stats,
            },
            &mut cancelled,
        )
    };
    match split.outlines().map(|outlines| assemble(Some(outlines))) {
        Some(Ok(result)) => Ok(result),
        _ => assemble(None),
    }
}

/// A body split by every cutter plane, ready to be put together without the cutter.
struct Split<'a> {
    body: &'a Body,
    planes: &'a [CutPlane],
    all: &'a [CutPlane],
    full: u64,
    pieces: &'a [Piece],
    owner: &'a BTreeMap<(u32, u32), usize>,
    /// How many vertices the body had.
    original: usize,
    positions: &'a [[f64; 3]],
    on: &'a [u64],
    created_by: &'a [Option<usize>],
    cap_ids: &'a [String],
    limits: &'a OpLimits,
}

/// What is laid out in one piece: a whole flat face, or one triangle of a curved one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Sheet {
    Flat(u16),
    Triangle(u32),
}

/// What an edge on the outline of a sheet runs along.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Along {
    /// The sheet and the cutter planes of a new edge.
    Section(Sheet, u64),
    /// The two sheets that meet at an edge of the body.
    Border(Sheet, Sheet),
}

/// The kept surface as outlines of its sheets.
struct Outlines {
    /// The outline edges of each sheet the cutter touches.
    sheets: BTreeMap<Sheet, Vec<(u32, u32)>>,
    /// Split vertices in the middle of a straight outline edge.
    straight: BTreeSet<u32>,
}

impl Split<'_> {
    fn sheet(&self, piece: &Piece) -> Sheet {
        match self.body.face_normals().get(usize::from(piece.face)) {
            Some(Some(_)) => Sheet::Flat(piece.face),
            _ => Sheet::Triangle(piece.source),
        }
    }

    /// The outlines of the kept surface; `None` when an edge has no neighbour.
    fn outlines(&self) -> Option<Outlines> {
        let mark = |v: u32| self.on.get(usize::try_from(v).ok()?).copied();
        let mut sheets: BTreeMap<Sheet, Vec<(u32, u32)>> = BTreeMap::new();
        let mut touched: BTreeSet<Sheet> = BTreeSet::new();
        // The one thing every outline edge at a split vertex runs along, if it is one.
        let mut along: BTreeMap<u32, Option<Along>> = BTreeMap::new();
        for piece in self.pieces {
            let sheet = self.sheet(piece);
            if piece.inside == self.full {
                touched.insert(sheet);
                continue;
            }
            let [a, b, c] = piece.corners;
            for (u, v) in [(a, b), (b, c), (c, a)] {
                let across = self.pieces.get(*self.owner.get(&(v, u))?)?;
                let label = if across.inside == self.full {
                    let planes = mark(u)? & mark(v)?;
                    (planes != 0).then_some(Along::Section(sheet, planes))
                } else {
                    let other = self.sheet(across);
                    if other == sheet {
                        continue;
                    }
                    Some(Along::Border(sheet.min(other), sheet.max(other)))
                };
                sheets.entry(sheet).or_default().push((u, v));
                for end in [u, v] {
                    along
                        .entry(end)
                        .and_modify(|known| {
                            if *known != label {
                                *known = None;
                            }
                        })
                        .or_insert(label);
                }
            }
        }
        let is_new = |v: &u32| usize::try_from(*v).is_ok_and(|v| v >= self.original);
        let straight: BTreeSet<u32> = along
            .iter()
            .filter(|(v, label)| is_new(v) && label.is_some())
            .map(|(v, _)| *v)
            .collect();
        sheets.retain(|sheet, edges| {
            touched.contains(sheet)
                || edges
                    .iter()
                    .any(|(u, _)| is_new(u) && !straight.contains(u))
        });
        Some(Outlines { sheets, straight })
    }

    /// The triangles of the kept faces with their face numbers.
    fn kept(
        &self,
        outlines: Option<&Outlines>,
        budget: &mut ExactBudget,
        stats: &mut OpStats,
    ) -> Result<Vec<([u32; 3], u16)>, OpFailure> {
        let Some(outlines) = outlines else {
            let kept = self.pieces.iter().filter(|p| p.inside != self.full);
            return Ok(kept.map(|p| (p.corners, p.face)).collect());
        };
        let mesh = self.body.mesh();
        let mut out = Vec::new();
        let mut laid: BTreeSet<Sheet> = BTreeSet::new();
        for ((corners, face), source) in mesh.triangles().iter().zip(mesh.faces()).zip(0u32..) {
            let sheet = self.sheet(&Piece {
                corners: *corners,
                face: *face,
                source,
                inside: 0,
            });
            let Some(edges) = outlines.sheets.get(&sheet) else {
                // Untouched, unless nothing of it is left.
                out.push((*corners, *face));
                continue;
            };
            if !laid.insert(sheet) {
                continue;
            }
            let normal = match self.body.face_normals().get(usize::from(*face)) {
                Some(Some(normal)) => *normal,
                _ => {
                    let [a, b, c] = *corners;
                    let (a, b, c) = (
                        at(self.positions, a)?,
                        at(self.positions, b)?,
                        at(self.positions, c)?,
                    );
                    cross(sub(b, a), sub(c, a))
                }
            };
            let mut loops = super::section::chain_loops(edges, self.limits.max_loops)
                .map_err(|_| section_refused())?;
            for ring in &mut loops {
                ring.retain(|v| !outlines.straight.contains(v));
            }
            let tiles = tile(
                &loops,
                normal,
                self.positions,
                self.body,
                self.limits,
                budget,
                stats,
            )?;
            out.extend(tiles.into_iter().map(|corners| (corners, *face)));
        }
        Ok(out)
    }

    /// The kept faces and the caps as one candidate body, with how far its new vertices lie from
    /// the cutter planes.
    fn assemble(
        &self,
        outlines: Option<&Outlines>,
        budget: &mut ExactBudget,
        stats: &mut OpStats,
    ) -> Result<(Candidate, f64), OpFailure> {
        let mut positions = self.positions.to_vec();
        let mut on = self.on.to_vec();
        let (mut triangles, mut faces): (Vec<[u32; 3]>, Vec<u16>) =
            self.kept(outlines, budget, stats)?.into_iter().unzip();
        let none = BTreeSet::new();
        let body = self.body;
        let mut face_ids = body.face_table().to_vec();
        let mut normals = body.face_normals().to_vec();
        let mut corners: BTreeMap<[usize; 3], u32> = BTreeMap::new();
        for (k, plane) in self.planes.iter().enumerate() {
            let caps = Cap {
                k,
                all: self.all,
                full: self.full,
                pieces: self.pieces,
                owner: self.owner,
                straight: outlines.map_or(&none, |outlines| &outlines.straight),
                body,
                limits: self.limits,
            }
            .build(&mut positions, &mut on, &mut corners, budget, stats)?;
            if caps.is_empty() {
                continue;
            }
            let face = u16::try_from(face_ids.len()).map_err(|_| internal())?;
            for corners in caps {
                triangles.push(corners);
                faces.push(face);
            }
            face_ids.push(self.cap_ids.get(k).cloned().ok_or_else(internal)?);
            let n = plane.normal();
            let length = dot(n, n).sqrt();
            let outward = n.map(|v| {
                let unit = -v / length;
                if unit == 0.0 { 0.0 } else { unit }
            });
            if !outward.iter().all(|v| v.is_finite()) {
                return Err(internal());
            }
            normals.push(Some(outward));
        }

        let mut deviation = 0.0f64;
        for (p, creator) in positions.iter().zip(self.created_by).skip(self.original) {
            if let Some(plane) = creator.and_then(|k| self.all.get(k)) {
                deviation = deviation.max(plane.deviation_bound_mm(*p)?);
            }
        }
        let candidate = Candidate {
            vertices: positions,
            triangles,
            faces,
            face_ids,
            normals,
        };
        Ok((candidate, deviation))
    }
}

fn section_refused() -> OpFailure {
    OpFailure::unsupported(
        OpField::Section,
        OpDefect::SectionNotAdmissible,
        Stage::Build,
    )
}

/// The projection along the main axis of `normal`, and whether it turns the winding around.
fn frame_of(normal: [f64; 3]) -> (impl Fn([f64; 3]) -> [f64; 2] + Copy, bool) {
    let axis = CutPlane::new([0.0; 3], normal).dominant_axis();
    let reversed = normal.get(axis).copied().unwrap_or(0.0) < 0.0;
    (move |p: [f64; 3]| project(p, axis), reversed)
}

/// The sign of a loop's area around `normal`: positive for an outline, negative for a hole.
fn outline_sign(
    ring: &[u32],
    normal: [f64; 3],
    positions: &[[f64; 3]],
    budget: &mut ExactBudget,
) -> Result<i8, OpFailure> {
    let (frame, reversed) = frame_of(normal);
    let flat = ring
        .iter()
        .map(|v| Ok(frame(at(positions, *v)?)))
        .collect::<Result<Vec<_>, OpFailure>>()?;
    let sign = area_sign(&flat, budget)?;
    Ok(if reversed { -sign } else { sign })
}

/// Triangles of a flat region between loops: outlines run around `normal`, holes against it. The
/// triangles run around it too.
fn tile(
    loops: &[Vec<u32>],
    normal: [f64; 3],
    positions: &[[f64; 3]],
    body: &Body,
    limits: &OpLimits,
    budget: &mut ExactBudget,
    stats: &mut OpStats,
) -> Result<Vec<[u32; 3]>, OpFailure> {
    let (frame, reversed) = frame_of(normal);
    let position = |i: u32| at(positions, i).ok();
    let mut outers: Vec<CapLoop> = Vec::new();
    let mut holes: Vec<CapLoop> = Vec::new();
    for ring in loops {
        let ring: Vec<u32> = if reversed {
            ring.iter().rev().copied().collect()
        } else {
            ring.clone()
        };
        let cap = canonical_loop(&ring, position).ok_or_else(internal)?;
        let flat: Vec<[f64; 2]> = cap.xyz.iter().map(|p| frame(*p)).collect();
        match area_sign(&flat, budget)? {
            1 => outers.push(cap),
            -1 => holes.push(cap),
            _ => return Err(section_refused()),
        }
    }
    if outers.is_empty() {
        return if holes.is_empty() {
            Ok(Vec::new())
        } else {
            Err(section_refused())
        };
    }
    // Each hole belongs to the smallest outer loop around its first point.
    let mut groups: Vec<Vec<CapLoop>> = vec![Vec::new(); outers.len()];
    for hole in holes {
        let probe = frame(*hole.xyz.first().ok_or_else(internal)?);
        let mut best: Option<(usize, f64)> = None;
        for (i, outer) in outers.iter().enumerate() {
            let flat: Vec<[f64; 2]> = outer.xyz.iter().map(|p| frame(*p)).collect();
            if contains(&flat, probe) {
                let area = signed_area(&flat).abs();
                if best.is_none_or(|(_, a)| area < a) {
                    best = Some((i, area));
                }
            }
        }
        let (i, _) = best.ok_or_else(|| {
            OpFailure::unsupported(
                OpField::Section,
                OpDefect::SectionNotAdmissible,
                Stage::Build,
            )
        })?;
        groups.get_mut(i).ok_or_else(internal)?.push(hole);
    }
    let mut out = Vec::new();
    for (outer, mut holes) in outers.iter().zip(groups) {
        super::section::sort_loops(&mut holes);
        stats.loops += 1 + holes.len();
        stats.cap_points += outer.ids.len() + holes.iter().map(|h| h.ids.len()).sum::<usize>();
        let triangles = triangulate_cap(
            outer,
            &holes,
            frame,
            limits,
            body.tolerance(),
            OpField::Section,
            true,
        )?;
        for [a, b, c] in triangles {
            out.push(if reversed { [a, c, b] } else { [a, b, c] });
        }
    }
    Ok(out)
}

/// Six planes of an axis box around the points, a margin away, normals pointing out.
fn bounding_planes(points: &[[f64; 3]]) -> Vec<CutPlane> {
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for p in points {
        for axis in 0..3 {
            if let (Some(l), Some(h), Some(v)) = (lo.get_mut(axis), hi.get_mut(axis), p.get(axis)) {
                *l = l.min(*v);
                *h = h.max(*v);
            }
        }
    }
    let span = (0..3)
        .map(|a| hi.get(a).copied().unwrap_or(0.0) - lo.get(a).copied().unwrap_or(0.0))
        .fold(0.0f64, f64::max);
    let margin = (span * 0.25).max(10.0);
    let mut out = Vec::with_capacity(BOX_PLANES);
    for axis in 0..3 {
        let mut normal = [0.0; 3];
        if let Some(n) = normal.get_mut(axis) {
            *n = 1.0;
        }
        let mut point = [0.0; 3];
        if let Some(c) = point.get_mut(axis) {
            *c = hi.get(axis).copied().unwrap_or(0.0) + margin;
        }
        out.push(CutPlane::new(point, normal));
        let mut point = [0.0; 3];
        if let Some(c) = point.get_mut(axis) {
            *c = lo.get(axis).copied().unwrap_or(0.0) - margin;
        }
        out.push(CutPlane::new(point, normal.map(|v| -v)));
    }
    out
}

/// Whether a triangle lying in plane `k` reaches into the cutter face: some sample point of it
/// lies strictly inside every other plane.
fn touches_face(all: &[CutPlane], k: usize, triangle: [[f64; 3]; 3]) -> bool {
    let [a, b, c] = triangle;
    let centroid = [
        (a[0] + b[0] + c[0]) / 3.0,
        (a[1] + b[1] + c[1]) / 3.0,
        (a[2] + b[2] + c[2]) / 3.0,
    ];
    let mid = |p: [f64; 3]| {
        [
            (p[0] + centroid[0]) / 2.0,
            (p[1] + centroid[1]) / 2.0,
            (p[2] + centroid[2]) / 2.0,
        ]
    };
    [centroid, mid(a), mid(b), mid(c)].iter().any(|p| {
        all.iter()
            .enumerate()
            .filter(|(j, _)| *j != k)
            .all(|(_, plane)| dot(plane.normal(), sub(*p, plane.point())) < 0.0)
    })
}

/// Triangles of a convex polygon of three or four vertices; a quad is split along the diagonal
/// at its smallest vertex, as in the plane cut.
fn fan(polygon: &[u32], positions: &[[f64; 3]]) -> Result<Vec<[u32; 3]>, OpFailure> {
    match polygon {
        [a, b, c] => Ok(vec![[*a, *b, *c]]),
        [_, _, _, _] => {
            let mut first = 0;
            for i in 1..4 {
                let candidate = at(positions, *polygon.get(i).ok_or_else(internal)?)?;
                let best = at(positions, *polygon.get(first).ok_or_else(internal)?)?;
                if cmp_point(candidate, best) == Ordering::Less {
                    first = i;
                }
            }
            let q = |k: usize| polygon.get((first + k) % 4).copied().ok_or_else(internal);
            Ok(vec![[q(0)?, q(1)?, q(2)?], [q(0)?, q(2)?, q(3)?]])
        }
        _ => Ok(Vec::new()),
    }
}

/// The cap on one cutter plane.
struct Cap<'a> {
    k: usize,
    all: &'a [CutPlane],
    full: u64,
    pieces: &'a [Piece],
    owner: &'a BTreeMap<(u32, u32), usize>,
    /// Vertices in the middle of a straight section edge.
    straight: &'a BTreeSet<u32>,
    body: &'a Body,
    limits: &'a OpLimits,
}

/// A corner of a cutter face: the triple of planes meeting there and its position.
#[derive(Debug, Clone, Copy)]
struct Corner {
    key: [usize; 3],
    point: [f64; 3],
}

impl Cap<'_> {
    fn plane(&self) -> Result<&CutPlane, OpFailure> {
        self.all.get(self.k).ok_or_else(internal)
    }

    /// Cap triangles, wound around the cap's outward normal (into the cutter).
    fn build(
        &self,
        positions: &mut Vec<[f64; 3]>,
        on: &mut Vec<u64>,
        corner_ids: &mut BTreeMap<[usize; 3], u32>,
        budget: &mut ExactBudget,
        stats: &mut OpStats,
    ) -> Result<Vec<[u32; 3]>, OpFailure> {
        let bit = 1u64 << self.k;
        let others = self.full & !bit;
        // Section edges of the kept surface inside the cutter face, reversed for the cap.
        let mut edges: Vec<(u32, u32)> = Vec::new();
        for piece in self.pieces {
            if piece.inside & bit != 0 || piece.inside & others != others {
                continue;
            }
            let [a, b, c] = piece.corners;
            for (u, v) in [(a, b), (b, c), (c, a)] {
                if at(on, u)? & bit == 0 || at(on, v)? & bit == 0 {
                    continue;
                }
                let across = self
                    .owner
                    .get(&(v, u))
                    .and_then(|i| self.pieces.get(*i))
                    .ok_or_else(internal)?;
                if across.inside & bit != 0 {
                    edges.push((v, u));
                }
            }
        }
        let face = self.face_polygon()?;
        if face.len() < 3 {
            return Ok(Vec::new());
        }
        let mut next: BTreeMap<u32, u32> = BTreeMap::new();
        let mut incoming: BTreeMap<u32, u32> = BTreeMap::new();
        let pinched =
            || OpFailure::unsupported(OpField::Section, OpDefect::SectionPinched, Stage::Build);
        for &(a, b) in &edges {
            if next.insert(a, b).is_some() || incoming.insert(b, a).is_some() {
                return Err(pinched());
            }
        }
        let starts: Vec<u32> = next
            .keys()
            .filter(|v| !incoming.contains_key(v))
            .copied()
            .collect();
        let mut used: BTreeMap<u32, bool> = BTreeMap::new();
        let mut loops: Vec<Vec<u32>> = Vec::new();
        let open = || OpFailure::unsupported(OpField::Section, OpDefect::SectionOpen, Stage::Build);
        if !starts.is_empty() {
            // Chains run from the face boundary back to it; join each chain end to the next
            // chain start along the boundary, through the corners in between.
            let mut chains: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
            for &start in &starts {
                let mut chain = vec![start];
                let mut at_vertex = start;
                while let Some(&to) = next.get(&at_vertex) {
                    if chain.len() > edges.len() {
                        return Err(pinched());
                    }
                    chain.push(to);
                    used.insert(at_vertex, true);
                    at_vertex = to;
                }
                chains.insert(start, chain);
            }
            let mut stations: Vec<(f64, u32, bool)> = Vec::new();
            for chain in chains.values() {
                let (first, last) = (
                    *chain.first().ok_or_else(internal)?,
                    *chain.last().ok_or_else(internal)?,
                );
                stations.push((
                    self.station(&face, at(positions, first)?, at(on, first)?)?,
                    first,
                    true,
                ));
                stations.push((
                    self.station(&face, at(positions, last)?, at(on, last)?)?,
                    last,
                    false,
                ));
            }
            stations.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut taken: BTreeMap<u32, bool> = BTreeMap::new();
            for &first in chains.keys() {
                if taken.contains_key(&first) {
                    continue;
                }
                let mut ring: Vec<u32> = Vec::new();
                let mut start = first;
                loop {
                    if taken.insert(start, true).is_some() {
                        return Err(open());
                    }
                    let chain = chains.get(&start).ok_or_else(open)?;
                    ring.extend(chain.iter().copied());
                    let end = *chain.last().ok_or_else(internal)?;
                    let here = stations
                        .iter()
                        .position(|(_, v, is_start)| *v == end && !*is_start)
                        .ok_or_else(internal)?;
                    let n = stations.len();
                    let (from, _, _) = *stations.get(here).ok_or_else(internal)?;
                    let (to, following, is_start) =
                        *stations.get((here + 1) % n).ok_or_else(internal)?;
                    if !is_start {
                        return Err(open());
                    }
                    for corner in corners_between(from, to, face.len()) {
                        let corner = face.get(corner).ok_or_else(internal)?;
                        let id = corner_vertex(*corner, positions, on, corner_ids)?;
                        if ring.last() != Some(&id) && id != following {
                            ring.push(id);
                        }
                    }
                    if following == first {
                        break;
                    }
                    start = following;
                    if ring.len() > positions.len() {
                        return Err(open());
                    }
                }
                loops.push(ring);
            }
        }
        // Closed section loops wholly inside the face.
        for &start in next.keys() {
            if used.contains_key(&start) || starts.contains(&start) {
                continue;
            }
            let mut ring = vec![start];
            used.insert(start, true);
            let mut vertex = *next.get(&start).ok_or_else(open)?;
            while vertex != start {
                if used.insert(vertex, true).is_some() {
                    return Err(pinched());
                }
                ring.push(vertex);
                vertex = *next.get(&vertex).ok_or_else(open)?;
            }
            loops.push(ring);
        }

        for ring in &mut loops {
            ring.retain(|v| !self.straight.contains(v));
        }
        let cap_normal = self.plane()?.normal().map(|v| -v);
        let mut holes_only = || -> Result<bool, OpFailure> {
            for ring in &loops {
                if outline_sign(ring, cap_normal, positions, budget)? > 0 {
                    return Ok(false);
                }
            }
            Ok(true)
        };
        let boundary_inside = if loops.is_empty() {
            self.inside_body(face_centre(&face))
        } else {
            holes_only()?
        };
        if boundary_inside {
            let mut ring = Vec::with_capacity(face.len());
            for corner in &face {
                ring.push(corner_vertex(*corner, positions, on, corner_ids)?);
            }
            loops.push(ring);
        }
        tile(
            &loops,
            cap_normal,
            positions,
            self.body,
            self.limits,
            budget,
            stats,
        )
    }

    /// The cutter face on plane `k`: its corners in order around the cap normal (into the
    /// cutter).
    fn face_polygon(&self) -> Result<Vec<Corner>, OpFailure> {
        let k = self.k;
        let plane = self.plane()?;
        let mut found: Vec<Corner> = Vec::new();
        for j in 0..self.all.len() {
            for l in (j + 1)..self.all.len() {
                if j == k || l == k {
                    continue;
                }
                let mut key = [k, j, l];
                key.sort_unstable();
                let Some(point) = meet(self.all, key) else {
                    continue;
                };
                let scale = point.iter().fold(1.0f64, |m, v| m.max(v.abs()));
                let inside = self.all.iter().enumerate().all(|(i, other)| {
                    key.contains(&i) || {
                        let n = other.normal();
                        dot(n, sub(point, other.point())) <= 1e-9 * scale * dot(n, n).sqrt()
                    }
                });
                if inside
                    && !found.iter().any(|c| {
                        dot(sub(c.point, point), sub(c.point, point)) <= 1e-18 * scale * scale
                    })
                {
                    found.push(Corner { key, point });
                }
            }
        }
        if found.len() < 3 {
            return Ok(Vec::new());
        }
        let centre = face_centre(&found);
        let n = plane.normal();
        let cap_normal = n.map(|v| -v);
        let u = {
            let first = found.first().ok_or_else(internal)?;
            sub(first.point, centre)
        };
        let w = cross(cap_normal, u);
        found.sort_by(|a, b| {
            let (da, db) = (sub(a.point, centre), sub(b.point, centre));
            let angle = |d: [f64; 3]| dot(d, w).atan2(dot(d, u));
            angle(da).total_cmp(&angle(db))
        });
        Ok(found)
    }

    /// Where a boundary point lies along the face outline: edge index plus the fraction along
    /// that edge. The edge is one whose plane the point lies on.
    fn station(&self, face: &[Corner], point: [f64; 3], mark: u64) -> Result<f64, OpFailure> {
        let n = face.len();
        let mut best: Option<(f64, f64)> = None;
        for i in 0..n {
            let a = face.get(i).ok_or_else(internal)?;
            let b = face.get((i + 1) % n).ok_or_else(internal)?;
            let shared = a
                .key
                .iter()
                .find(|p| **p != self.k && b.key.contains(p))
                .copied();
            let Some(edge_plane) = shared else {
                continue;
            };
            let d = sub(b.point, a.point);
            let length = dot(d, d);
            if length <= 0.0 {
                continue;
            }
            let t = (dot(sub(point, a.point), d) / length).clamp(0.0, 1.0);
            let foot = [
                a.point[0] + d[0] * t,
                a.point[1] + d[1] * t,
                a.point[2] + d[2] * t,
            ];
            let miss = dot(sub(point, foot), sub(point, foot));
            // The plane flag is exact; the distance only picks among edges of the same plane.
            let on_plane = edge_plane < 64 && mark & (1u64 << edge_plane) != 0;
            let rank = if on_plane { miss } else { miss + 1e300 };
            if best.is_none_or(|(r, _)| rank < r) {
                best = Some((rank, i as f64 + t.min(1.0 - 1e-12)));
            }
        }
        best.map(|(_, s)| s).ok_or_else(internal)
    }

    /// Whether a point lies inside the body, by the parity of a ray's crossings.
    fn inside_body(&self, point: [f64; 3]) -> bool {
        let mesh = self.body.mesh();
        let direction = [0.577_350_3, 0.577_349_1, 0.577_351_7];
        let vertices = mesh.vertices();
        let mut hits = 0usize;
        for triangle in mesh.triangles() {
            let get = |i: u32| {
                usize::try_from(i)
                    .ok()
                    .and_then(|i| vertices.get(i))
                    .copied()
            };
            let (Some(a), Some(b), Some(c)) =
                (get(triangle[0]), get(triangle[1]), get(triangle[2]))
            else {
                continue;
            };
            let (e1, e2) = (sub(b, a), sub(c, a));
            let h = cross(direction, e2);
            let det = dot(e1, h);
            if det.abs() < 1e-14 {
                continue;
            }
            let s = sub(point, a);
            let u = dot(s, h) / det;
            if !(0.0..=1.0).contains(&u) {
                continue;
            }
            let q = cross(s, e1);
            let v = dot(direction, q) / det;
            if v < 0.0 || u + v > 1.0 {
                continue;
            }
            if dot(e2, q) / det > 0.0 {
                hits += 1;
            }
        }
        hits % 2 == 1
    }
}

/// Indices of the face corners met walking forward from station `from` to station `to`.
fn corners_between(from: f64, to: f64, n: usize) -> Vec<usize> {
    let mut out = Vec::new();
    let mut index = from.floor() as usize + 1;
    let end = if to > from { to } else { to + n as f64 };
    while (index as f64) < end && out.len() <= n {
        out.push(index % n);
        index += 1;
    }
    out
}

/// The shared vertex of a cutter corner (one per triple of planes).
fn corner_vertex(
    corner: Corner,
    positions: &mut Vec<[f64; 3]>,
    on: &mut Vec<u64>,
    ids: &mut BTreeMap<[usize; 3], u32>,
) -> Result<u32, OpFailure> {
    if let Some(id) = ids.get(&corner.key) {
        return Ok(*id);
    }
    // A body vertex already at the corner (a cut flush with an edge) is that corner.
    if let Some(found) = positions.iter().position(|p| *p == corner.point) {
        let id = u32::try_from(found).map_err(|_| internal())?;
        ids.insert(corner.key, id);
        return Ok(id);
    }
    let id = u32::try_from(positions.len()).map_err(|_| internal())?;
    positions.push(corner.point);
    let mark = corner
        .key
        .iter()
        .filter(|k| **k < 64)
        .fold(0u64, |m, k| m | (1u64 << k));
    on.push(mark);
    ids.insert(corner.key, id);
    Ok(id)
}

/// The point where three planes meet (Cramer's rule in a fixed order of the sorted triple),
/// or `None` when they do not meet in one point.
fn meet(all: &[CutPlane], key: [usize; 3]) -> Option<[f64; 3]> {
    let [a, b, c] = key.map(|i| all.get(i));
    let (a, b, c) = (a?, b?, c?);
    let (na, nb, nc) = (a.normal(), b.normal(), c.normal());
    let (da, db, dc) = (dot(na, a.point()), dot(nb, b.point()), dot(nc, c.point()));
    let bc = cross(nb, nc);
    let det = dot(na, bc);
    let scale = dot(na, na).sqrt() * dot(nb, nb).sqrt() * dot(nc, nc).sqrt();
    if det.abs() <= 1e-12 * scale {
        return None;
    }
    let ca = cross(nc, na);
    let ab = cross(na, nb);
    let point = [
        (da * bc[0] + db * ca[0] + dc * ab[0]) / det,
        (da * bc[1] + db * ca[1] + dc * ab[1]) / det,
        (da * bc[2] + db * ca[2] + dc * ab[2]) / det,
    ];
    point
        .iter()
        .all(|v| v.is_finite())
        .then(|| point.map(|v| if v == 0.0 { 0.0 } else { v }))
}

fn face_centre(face: &[Corner]) -> [f64; 3] {
    let n = face.len().max(1) as f64;
    let sum = face.iter().fold([0.0; 3], |s, c| {
        [s[0] + c.point[0], s[1] + c.point[1], s[2] + c.point[2]]
    });
    [sum[0] / n, sum[1] / n, sum[2] / n]
}

fn signed_area(points: &[[f64; 2]]) -> f64 {
    points
        .iter()
        .zip(points.iter().cycle().skip(1))
        .map(|(p, q)| p[0] * q[1] - q[0] * p[1])
        .sum::<f64>()
        / 2.0
}

/// Even-odd containment of a point in a closed 2-D polygon.
fn contains(polygon: &[[f64; 2]], p: [f64; 2]) -> bool {
    let mut inside = false;
    for (a, b) in polygon.iter().zip(polygon.iter().cycle().skip(1)) {
        if (a[1] > p[1]) != (b[1] > p[1]) {
            let x = a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]);
            if p[0] < x {
                inside = !inside;
            }
        }
    }
    inside
}

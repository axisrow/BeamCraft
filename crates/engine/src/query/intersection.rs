// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Display edges from intersections of the model bodies shown in a view.

use crate::query::snapshot::ElementEntry;
use crate::solid::rotate_vector;
use crate::{ElementKind, Representation, ViewSnapshot};
pub use beamcraft_kernel::contact::DisplaySegment;
use beamcraft_kernel::contact::intersection_segments;
use beamcraft_kernel::spatial::BoxIndex;
use beamcraft_kernel::topology::Limits;
use beamcraft_kernel::trimesh::TriMesh;

const MAX_NEIGHBOURS: usize = 512;
const MAX_SEGMENTS: usize = 32_768;
const MAX_TRIANGLE_WORK: u64 = 2_000_000;
const PAIR_LIMITS: Limits = Limits {
    max_candidate_pairs: 32_768,
    max_index_nodes: 16_384,
    // A rounded plate meeting a hollow section can have hundreds of coplanar triangles.
    // Give the exact face-contact check room without increasing the view's pair-work cap.
    max_exact_predicates: 65_536,
};

fn bounds(
    element: &ElementEntry,
    representation: Representation,
) -> beamcraft_kernel::spatial::Aabb {
    let bounds = element.representation(representation).world_bounds;
    beamcraft_kernel::spatial::Aabb {
        min: bounds.min,
        max: bounds.max,
    }
}

fn placed_mesh(
    snapshot: &ViewSnapshot,
    element: &ElementEntry,
    representation: Representation,
) -> Option<TriMesh> {
    let entry = snapshot.mesh_at(element.representation(representation).mesh_slot)?;
    let mesh = TriMesh::from_blob(entry.bytes()).ok()?;
    let vertices: Vec<_> = mesh
        .vertices()
        .iter()
        .map(|&point| {
            let [x, y, z] = rotate_vector(point, element.orientation_xyzw);
            let [tx, ty, tz] = element.placement_mm;
            [x + tx, y + ty, z + tz]
        })
        .collect();
    TriMesh::from_buffers(&vertices, mesh.triangles()).ok()
}

/// Returns display segments in world millimetres for intersections and face-to-face joints
/// between visible plates, beams and columns. The same representation as the viewport is used. The display
/// budgets bound dense and complex models; pairs beyond the budget contribute no segments.
pub fn view_intersection_edges(
    snapshot: &ViewSnapshot,
    representation: Representation,
    visible: impl Fn(&ElementEntry) -> bool,
) -> Vec<DisplaySegment> {
    let items: Vec<_> = snapshot
        .elements()
        .iter()
        .filter(|entry| {
            matches!(
                entry.kind,
                ElementKind::Plate | ElementKind::Beam | ElementKind::Column
            ) && visible(entry)
        })
        .collect();
    if items.len() < 2 {
        return Vec::new();
    }
    let boxes: Vec<_> = items
        .iter()
        .map(|element| bounds(element, representation))
        .collect();
    let Ok(index) = BoxIndex::build(&boxes, beamcraft_kernel::spatial::MAX_INDEX_NODES, || false)
    else {
        return Vec::new();
    };
    let mut edges = Vec::new();
    let mut work = MAX_TRIANGLE_WORK;
    for (i, (a, ab)) in items.iter().zip(&boxes).enumerate() {
        let Ok(neighbours) = index.overlapping(ab, MAX_NEIGHBOURS) else {
            continue;
        };
        let mut a_mesh = None;
        for j in neighbours
            .into_iter()
            .map(|j| j as usize)
            .filter(|&j| j > i)
        {
            let Some((b, bb)) = items.get(j).zip(boxes.get(j)) else {
                continue;
            };
            // At least two dimensions need an area for a face contact. The index already
            // established closed overlap on all three axes.
            let positive_dimensions = ab
                .min
                .iter()
                .zip(ab.max)
                .zip(bb.min.iter().zip(bb.max))
                .filter(|&((&amin, amax), (&bmin, bmax))| amin.max(bmin) < amax.min(bmax))
                .count();
            if positive_dimensions < 2 {
                continue;
            }
            let size = |element: &ElementEntry| {
                snapshot
                    .mesh_at(element.representation(representation).mesh_slot)
                    .map_or(0, |entry| u64::from(entry.triangle_count()))
            };
            let a_size = size(a);
            let b_size = size(b);
            let cost = (a_size * b_size).min(PAIR_LIMITS.max_candidate_pairs) + a_size + b_size;
            let Some(remaining) = work.checked_sub(cost) else {
                return edges;
            };
            work = remaining;
            if a_mesh.is_none() {
                a_mesh = placed_mesh(snapshot, a, representation);
            }
            if let Some((a, b)) = a_mesh
                .as_ref()
                .zip(placed_mesh(snapshot, b, representation))
                && let Ok(segments) =
                    intersection_segments(a, &b, PAIR_LIMITS, MAX_SEGMENTS - edges.len())
            {
                edges.extend(segments);
                if edges.len() == MAX_SEGMENTS {
                    return edges;
                }
            }
        }
    }
    edges
}

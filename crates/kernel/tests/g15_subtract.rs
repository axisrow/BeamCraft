// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Convex subtraction: notches, copes, pockets and flush cuts against closed-form volumes,
//! contact rules and refusals.

#![allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]

use crate::common::p;
use crate::common_ops::{assert_sealed, cuboid};

use beamcraft_kernel::ops::{Body, CapFamily, CutPlane, OpCode, OpDefect, OpKind, convex_subtract};
use beamcraft_kernel::profile::extrude;

const BIG: f64 = 1.0e6;

/// The planes of the axis box `lo..hi`; an infinite bound leaves that side open.
fn boxed(lo: [f64; 3], hi: [f64; 3]) -> Vec<CutPlane> {
    let mut planes = Vec::new();
    for axis in 0..3 {
        let mut n = [0.0; 3];
        n[axis] = 1.0;
        if hi[axis] < BIG {
            let mut q = [0.0; 3];
            q[axis] = hi[axis];
            planes.push(CutPlane::new(q, n));
        }
        if lo[axis] > -BIG {
            let mut q = [0.0; 3];
            q[axis] = lo[axis];
            planes.push(CutPlane::new(q, n.map(|v| -v)));
        }
    }
    planes
}

fn volume_after(body: &Body, planes: &[CutPlane]) -> f64 {
    let result = convex_subtract(body, planes, CapFamily::Through, 0, 0).unwrap();
    assert_eq!(result.kind(), OpKind::ConvexSubtract);
    assert_sealed(&result).volume
}

#[test]
fn a_corner_notch_removes_the_overlap_box() {
    let body = cuboid([0.0; 3], [4.0; 3]);
    assert_eq!(volume_after(&body, &boxed([2.0; 3], [6.0; 3])), 56.0);
}

#[test]
fn an_edge_cope_open_on_two_sides_removes_its_strip() {
    let body = cuboid([0.0; 3], [4.0; 3]);
    let planes = boxed([3.0, -BIG, 3.0], [BIG, BIG, BIG]);
    assert_eq!(planes.len(), 2);
    assert_eq!(volume_after(&body, &planes), 60.0);
}

#[test]
fn a_blind_pocket_gets_a_floor() {
    let body = cuboid([0.0; 3], [4.0; 3]);
    assert_eq!(
        volume_after(&body, &boxed([1.0, 1.0, 3.0], [3.0, 3.0, 10.0])),
        60.0
    );
}

#[test]
fn a_cutter_flush_with_a_face_removes_that_face() {
    let body = cuboid([0.0; 3], [4.0; 3]);
    let result = convex_subtract(
        &body,
        &boxed([1.0, 1.0, 2.0], [3.0, 3.0, 4.0]),
        CapFamily::Through,
        3,
        0,
    )
    .unwrap();
    assert_eq!(assert_sealed(&result).volume, 56.0);
    assert!(
        result
            .body()
            .face_table()
            .contains(&"cut:f.g3.0-5".to_owned())
    );
}

#[test]
fn a_cutter_that_only_touches_removes_nothing() {
    let body = cuboid([0.0; 3], [4.0; 3]);
    let error = convex_subtract(
        &body,
        &boxed([1.0, 1.0, 4.0], [3.0, 3.0, 6.0]),
        CapFamily::Through,
        0,
        0,
    )
    .unwrap_err();
    assert_eq!(error.code, OpCode::OpNoEffect);
}

#[test]
fn a_cut_through_the_whole_body_is_refused_as_two_shells() {
    let body = cuboid([0.0; 3], [4.0; 3]);
    let error = convex_subtract(
        &body,
        &boxed([1.0, -BIG, -BIG], [3.0, BIG, BIG]),
        CapFamily::Through,
        0,
        0,
    )
    .unwrap_err();
    assert_eq!(error.defect, OpDefect::ResultShells);
}

#[test]
fn an_oblique_corner_cut_matches_the_tetrahedron() {
    let body = cuboid([0.0; 3], [4.0; 3]);
    // x + y + z >= 9 keeps a corner tetrahedron of legs 3 at (4,4,4) out: 27/6 removed.
    let planes = [CutPlane::new([3.0, 3.0, 3.0], [-1.0, -1.0, -1.0])];
    assert_eq!(volume_after(&body, &planes), 64.0 - 4.5);
}

fn i_beam() -> Body {
    // An I section 100 wide, 200 high, flanges 10, web 6, 1000 long along z.
    let outline = [
        p(0.0, 0.0),
        p(100.0, 0.0),
        p(100.0, 10.0),
        p(53.0, 10.0),
        p(53.0, 190.0),
        p(100.0, 190.0),
        p(100.0, 200.0),
        p(0.0, 200.0),
        p(0.0, 190.0),
        p(47.0, 190.0),
        p(47.0, 10.0),
        p(0.0, 10.0),
    ];
    Body::from_extrusion(&extrude(&outline, &[], 1000.0).unwrap()).unwrap()
}

#[test]
fn a_beam_end_cope_removes_the_flange_and_the_web_above_its_depth() {
    let body = i_beam();
    let before = body.volume_mm3().midpoint();
    let planes = boxed([-BIG, 160.0, 900.0], [BIG, BIG, BIG]);
    let after = volume_after(&body, &planes);
    assert!((before - after - (1000.0 + 30.0 * 6.0) * 100.0).abs() < 1e-6);
}

#[test]
fn a_cope_exactly_at_the_flange_underside_takes_the_whole_flange() {
    let body = i_beam();
    let before = body.volume_mm3().midpoint();
    let after = volume_after(&body, &boxed([-BIG, 190.0, 900.0], [BIG, BIG, BIG]));
    assert!((before - after - 1000.0 * 100.0).abs() < 1e-6);
}

#[test]
fn a_flange_notch_beside_the_web_crosses_one_flange_only() {
    let body = i_beam();
    let before = body.volume_mm3().midpoint();
    // Remove the flange tip x > 70 over the last 50 mm, both flanges' tips.
    let after = volume_after(&body, &boxed([70.0, -BIG, 950.0], [BIG, BIG, BIG]));
    assert!((before - after - 2.0 * 30.0 * 10.0 * 50.0).abs() < 1e-6);
}

#[test]
fn cuts_compose_one_after_another() {
    let body = cuboid([0.0; 3], [4.0; 3]);
    let first = convex_subtract(
        &body,
        &boxed([3.0, -BIG, 3.0], [BIG, BIG, BIG]),
        CapFamily::Through,
        0,
        0,
    )
    .unwrap();
    let second = convex_subtract(
        first.body(),
        &[CutPlane::new([0.0, 0.0, 1.0], [1.0, 0.0, 1.0])],
        CapFamily::Through,
        1,
        0,
    )
    .unwrap();
    // x + z <= 1 is a prism of triangle area 1/2 along y (4 long).
    let v = assert_sealed(&second).volume;
    assert!((v - (60.0 - 2.0)).abs() < 1e-9, "{v}");
}

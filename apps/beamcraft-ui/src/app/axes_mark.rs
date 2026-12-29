// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! The mark of the work plane axes in the corner of a view (V08): what X, Y and Z mean for
//! typed steps and for Move, Copy and Array. It only shows; it takes no clicks.

use crate::camera::View;
use beamcraft_engine::work_plane::WorkPlane;
use egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Stroke, Vec2, vec2};

/// Colours of the X, Y and Z axes.
pub(super) const COLOURS: [Color32; 3] = [
    Color32::from_rgb(245, 88, 86),
    Color32::from_rgb(66, 196, 99),
    Color32::from_rgb(69, 148, 255),
];
/// Length of an axis that lies in the picture, in points.
const LENGTH: f32 = 30.0;
/// Centre of the mark from the bottom-left corner of the view, in points.
const INSET: Vec2 = vec2(48.0, -48.0);

/// The three axes as seen in the view, farthest first: index, screen offset in units of the
/// axis length, and how much the axis points at the viewer.
fn seen(view: &View, plane: WorkPlane) -> [(usize, Vec2, f64); 3] {
    let along = |axis: [f64; 3], [x, y, z, _]: [f32; 4]| {
        let [a, b, c] = axis;
        a * f64::from(x) + b * f64::from(y) + c * f64::from(z)
    };
    let axis = |index, axis| {
        #[allow(clippy::cast_possible_truncation)]
        let offset = vec2(along(axis, view.right) as f32, -along(axis, view.up) as f32);
        (index, offset, along(axis, view.back))
    };
    let mut axes = [
        axis(0, plane.x()),
        axis(1, plane.y()),
        axis(2, plane.normal()),
    ];
    axes.sort_by(|a, b| a.2.total_cmp(&b.2));
    axes
}

/// Paints the mark in the bottom-left corner of the view.
pub(super) fn paint(painter: &Painter, rect: Rect, view: &View, plane: WorkPlane) {
    if rect.width() < 160.0 || rect.height() < 160.0 {
        return;
    }
    let origin: Pos2 = rect.left_bottom() + INSET;
    for (index, offset, towards) in seen(view, plane) {
        let colour = COLOURS.get(index).copied().unwrap_or(Color32::GRAY);
        let label = ["X", "Y", "Z"].get(index).copied().unwrap_or_default();
        if offset.length() < 0.15 {
            // Seen end-on: a dot towards the viewer, a ring away.
            if towards > 0.0 {
                painter.circle_filled(origin, 4.0, colour);
            } else {
                painter.circle_stroke(origin, 4.0, Stroke::new(1.5, colour));
            }
            continue;
        }
        painter.line_segment([origin, origin + offset * LENGTH], Stroke::new(3.0, colour));
        painter.text(
            origin + offset * LENGTH + offset.normalized() * 9.0,
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(12.0),
            colour,
        );
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::camera::Camera;

    #[test]
    fn the_mark_shows_the_work_plane_and_not_the_view() {
        // An elevation along Y: model X runs right and Z up, so the world work plane shows its Z
        // upwards and its Y end-on.
        let elevation = WorkPlane::parallel("xz", 0.0).unwrap();
        let view = Camera::aligned_to(elevation, [0.0; 3], 8000.0, 8000.0)
            .unwrap()
            .view(1.0)
            .unwrap();
        let of = |plane, wanted| {
            seen(&view, plane)
                .into_iter()
                .find(|(index, ..)| *index == wanted)
                .unwrap()
        };
        let near = |a: Vec2, b: Vec2| assert!((a - b).length() < 1e-5, "{a:?} {b:?}");
        near(of(WorkPlane::default(), 0).1, vec2(1.0, 0.0));
        near(of(WorkPlane::default(), 1).1, vec2(0.0, 0.0));
        near(of(WorkPlane::default(), 2).1, vec2(0.0, -1.0));
        // A turned work plane turns the mark.
        let turned = WorkPlane::new([0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]).unwrap();
        near(of(turned, 0).1, vec2(0.0, -1.0));
        near(of(turned, 1).1, vec2(1.0, 0.0));
    }
}

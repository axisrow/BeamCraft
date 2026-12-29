// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Regular-grid insertion and display, using the existing grid commands and engine endpoints.

use crate::camera::View;
use crate::props::RevisionStamp;
use crate::scene::SceneSummary;
use crate::tools::{FormError, ToolError};
use crate::{command, theme};
use beamcraft_commands::worker::{
    DrawnEdit, DrawnLine, EditGrid, GridOperation, GridPatch, NewGrid, NewGridFamily,
    RegularFamily, RegularFamilyPatch, edit_grid_at,
};
use beamcraft_host::control::Cancellation;
use beamcraft_model::grid::{GridLabelError, parse_grid_expression, parse_grid_labels};
use beamcraft_model::grid_edit::GridFamilyId;
use beamcraft_model::id::ElementId;
use std::path::Path;

/// Whether the grid line between `points` belongs to `shown`, the view a pane displays; a pane
/// with no saved view shows every line. A grid line stands for the vertical grid plane through
/// it (the engine snaps to grid guides the same way). A plane that is not vertical meets that
/// grid plane at every distance, so its slab always crosses it; in a vertical view the distance
/// does not depend on height, and the line's two ground endpoints carry the whole plane: the line
/// belongs when its segment crosses the slab, so the axes a section cuts through stay, as on a
/// drawing. One rule for drawing and picking, so a line is clickable exactly where it is drawn.
fn line_in_view(
    shown: Option<&beamcraft_engine::views::ModelView>,
    points: &[[f64; 3]; 2],
) -> bool {
    shown.is_none_or(|v| {
        let Some([above, below]) = v.depth else {
            return true;
        };
        if crate::views::view_kind(v) != crate::views::ViewKind::Vertical {
            return true;
        }
        let [d0, d1] = points.map(|p| v.plane_distance(p));
        d0.max(d1) >= -below && d0.min(d1) <= above
    })
}

/// The heights an end-on grid line spans when it draws upright: the levels and the grid's own
/// height, with a metre's overhang below and above, and at least four metres tall when there
/// are no levels to measure.
fn upright_span(z: f64, elevations: &[f64]) -> [f64; 2] {
    let finite = elevations.iter().copied().filter(|e| e.is_finite());
    let low = finite.clone().fold(z, f64::min) - 1000.0;
    let high = finite.fold(z, f64::max) + 1000.0;
    [low, high.max(low + 5000.0)]
}

pub(crate) fn project(
    point: [f64; 3],
    rect: egui::Rect,
    view: &View,
    origin: [f64; 3],
) -> Option<egui::Pos2> {
    let local = std::array::from_fn(|i| {
        (point.get(i).copied().unwrap_or(0.0) - origin.get(i).copied().unwrap_or(0.0)) as f32
    });
    let [x, y, depth] = view.project(local);
    (x.is_finite()
        && y.is_finite()
        && x.abs() < 1e5
        && y.abs() < 1e5
        && (0.0..=1.0).contains(&depth))
    .then(|| {
        egui::pos2(
            rect.left() + (x + 1.0) * rect.width() / 2.0,
            rect.top() + (1.0 - y) * rect.height() / 2.0,
        )
    })
}

/// The screen segment of the world segment `points`, cut to what the camera can show: the part
/// behind a perspective eye is cut at the near plane, and the screen line is cut to a band a few
/// panes wide around `rect`. Projecting the two ends alone dropped the whole line once either
/// end left that range, so a zoomed-in view lost the grid lines running through it.
pub(crate) fn project_segment(
    points: [[f64; 3]; 2],
    rect: egui::Rect,
    view: &View,
    origin: [f64; 3],
) -> Option<[egui::Pos2; 2]> {
    let local = |p: [f64; 3]| -> [f32; 3] {
        std::array::from_fn(|i| {
            (p.get(i).copied().unwrap_or(0.0) - origin.get(i).copied().unwrap_or(0.0)) as f32
        })
    };
    let [mut a, mut b] = points.map(local);
    let [ex, ey, ez, _] = view.eye;
    let [bx, by, bz, _] = view.back;
    let [_, _, near, _] = view.params;
    let depth = |[x, y, z]: [f32; 3]| -((x - ex) * bx + (y - ey) * by + (z - ez) * bz);
    if view.mode[0] < 0.5 {
        // Perspective: keep the part in front of the near plane.
        let limit = near * 1.01;
        let (da, db) = (depth(a), depth(b));
        if !(da.is_finite() && db.is_finite()) || (da < limit && db < limit) {
            return None;
        }
        let cut = |from: [f32; 3], to: [f32; 3], df: f32, dt: f32| {
            let t = (limit - df) / (dt - df);
            {
                let [fx, fy, fz] = from;
                let [tx, ty, tz] = to;
                [fx + (tx - fx) * t, fy + (ty - fy) * t, fz + (tz - fz) * t]
            }
        };
        if da < limit {
            a = cut(a, b, da, db);
        } else if db < limit {
            b = cut(b, a, db, da);
        }
    }
    let [ax, ay, _] = view.project(a);
    let [bx2, by2, _] = view.project(b);
    if ![ax, ay, bx2, by2].iter().all(|v| v.is_finite()) {
        return None;
    }
    // Liang-Barsky against a band of a few panes: the visible part is kept exactly, and the
    // painted coordinates stay small.
    const BAND: f32 = 8.0;
    let (dx, dy) = (bx2 - ax, by2 - ay);
    let (mut t0, mut t1) = (0.0f32, 1.0f32);
    for (p, q) in [
        (-dx, ax + BAND),
        (dx, BAND - ax),
        (-dy, ay + BAND),
        (dy, BAND - ay),
    ] {
        if p == 0.0 {
            if q < 0.0 {
                return None;
            }
        } else {
            let r = q / p;
            if p < 0.0 {
                t0 = t0.max(r);
            } else {
                t1 = t1.min(r);
            }
        }
    }
    if t0 > t1 {
        return None;
    }
    let screen = |t: f32| {
        egui::pos2(
            rect.left() + (ax + dx * t + 1.0) * rect.width() / 2.0,
            rect.top() + (1.0 - (ay + dy * t)) * rect.height() / 2.0,
        )
    };
    Some([screen(t0), screen(t1)])
}

/// Whether `view` looks horizontally with the world Z up the screen, orthographically: an
/// elevation or a section, where a grid line seen end-on stands for its vertical grid plane.
fn upright_view(view: &View) -> bool {
    let [.., up_z, _] = view.up;
    let [.., back_z, _] = view.back;
    view.mode[0] > 0.5 && up_z.abs() > 0.999 && back_z.abs() < 0.001
}

/// Clearance between a grid bubble and the pane edge, in points: the pane's frame stroke (2
/// points) plus a margin, so no bubble is painted under the frame.
const BUBBLE_FRAME_CLEARANCE: f32 = 4.0;

/// Inputs of one regular grid family. Empty labels ask the CLI for its default label scheme.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FamilyForm {
    /// First position followed by spacings, in millimetres.
    pub expression: String,
    /// Explicit labels, or empty for automatic labels.
    pub labels: String,
    /// Nonnegative start distance (negated in the command) and the end coordinate,
    /// or both empty for the engine default.
    pub span: [String; 2],
}

/// Editable regular-grid request, in millimetres and display degrees.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GridForm {
    /// Name stored on the grid.
    pub name: String,
    /// World XY origin.
    pub origin: [String; 2],
    /// Rotation about world Z in degrees.
    pub rotation: String,
    /// U lines, parallel to local Y.
    pub u: FamilyForm,
    /// V lines, parallel to local X.
    pub v: FamilyForm,
}

/// One line of a grid the form would create, for the preview drawn before Create.
#[derive(Debug, Clone, PartialEq)]
pub struct PreviewLine {
    /// World end points in millimetres, Z = 0.
    pub points: [[f64; 3]; 2],
    /// The label the line would carry.
    pub label: String,
}

impl GridForm {
    /// The lines Create would make from this form, laid out as the command lays them: each
    /// family's lines span the other family's extent plus 2000 mm on either side unless the
    /// form limits them, turned by the rotation and moved to the origin. Display only; an
    /// unreadable field draws nothing rather than a guess.
    pub fn preview_lines(&self) -> Vec<PreviewLine> {
        let number = |text: &str| text.trim().parse::<f64>().ok().filter(|v| v.is_finite());
        let (Some(ox), Some(oy)) = (number(&self.origin[0]), number(&self.origin[1])) else {
            return Vec::new();
        };
        let angle = number(&self.rotation).unwrap_or(0.0).to_radians();
        let (sin, cos) = angle.sin_cos();
        let positions = |family: &FamilyForm| {
            parse_grid_expression(family.expression.trim())
                .map(|(_, p)| p)
                .unwrap_or_default()
        };
        let (u, v) = (positions(&self.u), positions(&self.v));
        let span = |family: &FamilyForm, other: &[f64]| -> [f64; 2] {
            match (number(&family.span[0]), number(&family.span[1])) {
                (Some(a), Some(b)) => [a, b],
                _ => match (other.first(), other.last()) {
                    (Some(a), Some(b)) => [a - 2000.0, b + 2000.0],
                    _ => [-2000.0, 2000.0],
                },
            }
        };
        let labels = |family: &FamilyForm, count: usize, numeric: bool| -> Vec<String> {
            let typed: Vec<String> = family
                .labels
                .split_whitespace()
                .map(str::to_owned)
                .collect();
            if typed.is_empty() {
                beamcraft_model::grid::generate_grid_labels(
                    if numeric { "numeric" } else { "alpha" },
                    count,
                    None,
                    None,
                    beamcraft_model::grid::GridLabelOrder::Ascending,
                )
                .unwrap_or_default()
            } else {
                typed
            }
        };
        let world = |x: f64, y: f64| [ox + cos * x - sin * y, oy + sin * x + cos * y, 0.0];
        let mut out = Vec::new();
        let [u0, u1] = span(&self.u, &v);
        let u_labels = labels(&self.u, u.len(), true);
        for (index, x) in u.iter().enumerate() {
            out.push(PreviewLine {
                points: [world(*x, u0), world(*x, u1)],
                label: u_labels.get(index).cloned().unwrap_or_default(),
            });
        }
        let [v0, v1] = span(&self.v, &u);
        let v_labels = labels(&self.v, v.len(), false);
        for (index, y) in v.iter().enumerate() {
            out.push(PreviewLine {
                points: [world(v0, *y), world(v1, *y)],
                label: v_labels.get(index).cloned().unwrap_or_default(),
            });
        }
        out
    }
}

/// The preview lines that do not lie on a grid line already in the model: same label and the
/// same ends (in either order) within a millimetre in plan. A form that matches a grid already
/// created (the default form over the default grid, or the form just applied) would otherwise
/// draw every label twice, once in the grid's bubble and once at the preview's line end.
pub fn new_preview_lines(lines: Vec<PreviewLine>, existing: &[GridLine]) -> Vec<PreviewLine> {
    let near = |a: [f64; 3], b: [f64; 3]| (a[0] - b[0]).abs() <= 1.0 && (a[1] - b[1]).abs() <= 1.0;
    let same = |line: &PreviewLine, grid: &GridLine| {
        let [a, b] = line.points;
        let [c, d] = grid.points;
        line.label == grid.label && ((near(a, c) && near(b, d)) || (near(a, d) && near(b, c)))
    };
    lines
        .into_iter()
        .filter(|line| !existing.iter().any(|grid| same(line, grid)))
        .collect()
}

/// Draws the grid a form would create: dashed lines with their labels at both ends, so the
/// layout is seen before Create. Display only.
pub fn paint_preview(
    ui: &egui::Ui,
    rect: egui::Rect,
    view: &View,
    origin: [f64; 3],
    lines: &[PreviewLine],
) {
    let painter = ui.painter_at(rect);
    let palette = theme::Palette::current(ui);
    let stroke = egui::Stroke::new(1.0, theme::BRAND.gamma_multiply(0.8));
    for line in lines {
        let Some([a, b]) = project_segment(line.points, rect, view, origin) else {
            continue;
        };
        painter.extend(egui::Shape::dashed_line(&[a, b], stroke, 8.0, 5.0));
        for end in [a, b] {
            painter.text(
                end,
                egui::Align2::CENTER_CENTER,
                &line.label,
                egui::FontId::proportional(12.0),
                palette.text,
            );
        }
    }
}

impl Default for GridForm {
    fn default() -> Self {
        Self {
            name: "Grid".into(),
            origin: ["0".into(), "0".into()],
            rotation: "0".into(),
            u: FamilyForm {
                expression: "0 2*4000".into(),
                labels: String::new(),
                span: [String::new(), String::new()],
            },
            v: FamilyForm {
                expression: "0 2*5000".into(),
                labels: String::new(),
                span: [String::new(), String::new()],
            },
        }
    }
}

fn form_error(field: &'static str, message: &str) -> FormError {
    FormError {
        field,
        message: message.to_owned(),
    }
}

fn decimal(field: &'static str, value: &str) -> Result<f64, FormError> {
    let value = value.trim();
    if value.len() <= 64
        && let Ok(number) = value.parse::<f64>()
        && number.is_finite()
    {
        return Ok(number);
    }
    Err(form_error(
        field,
        "Enter a finite number using a decimal point.",
    ))
}

/// The action selected in the drawn grid editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrawAction {
    /// Adds a line.
    Draw,
    /// Moves a line's endpoints.
    Reshape,
    /// Renames an axis.
    Relabel,
    /// Removes an axis.
    Remove,
    /// Edits the grid's label and placement.
    Properties,
}

/// Draft of a drawn grid edit. Clicks fill its fields and Apply publishes one revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrawLineForm {
    /// Selected action.
    pub action: DrawAction,
    /// U or V for a new line.
    pub family: GridFamilyId,
    /// Existing axis identity for an edit.
    pub axis: String,
    /// Explicit new label.
    pub label: String,
    /// World XY endpoints in millimetres.
    pub points: [[String; 2]; 2],
    /// Next click fills the first or second endpoint, when drawing.
    pub click: Option<bool>,
}

impl Default for DrawLineForm {
    fn default() -> Self {
        Self {
            action: DrawAction::Draw,
            family: GridFamilyId::U,
            axis: String::new(),
            label: "D1".into(),
            points: [["0".into(), "0".into()], ["3000".into(), "4000".into()]],
            click: None,
        }
    }
}

fn grid_id(id: &str) -> Result<ElementId, FormError> {
    ElementId::parse(id)
        .map_err(|_| form_error("Grid", "The selected grid has an invalid identity."))
}

fn request(
    store: &Path,
    actor: Option<&str>,
    operation: GridOperation,
) -> Result<EditGrid, FormError> {
    if store.to_str().is_none() {
        return Err(form_error("Model", "The model path must be UTF-8."));
    }
    Ok(EditGrid {
        store: store.to_owned(),
        actor: actor.map(str::to_owned),
        operation,
    })
}

impl DrawLineForm {
    /// Prepares an existing grid's edit or creation with one drawn line.
    pub fn prepare(
        &self,
        grid: Option<&str>,
        form: &GridForm,
        store: &Path,
        actor: Option<&str>,
    ) -> Result<EditGrid, FormError> {
        let label = || {
            beamcraft_model::grid::validate_grid_labels(std::slice::from_ref(&self.label))
                .map_err(|_| form_error("Label", "Enter a valid unique axis label."))?;
            Ok(self.label.clone())
        };
        let endpoint = |[x, y]: &[String; 2]| Ok([decimal("X", x)?, decimal("Y", y)?]);
        let points = || {
            let [from, to] = &self.points;
            Ok([endpoint(from)?, endpoint(to)?])
        };
        let line = || {
            Ok(DrawnLine {
                label: label()?,
                points_mm: points()?,
            })
        };
        let axis = || {
            ElementId::parse(&self.axis).map_err(|_| form_error("Axis", "Select an existing axis."))
        };
        let operation = match grid.map(grid_id).transpose()? {
            Some(id) => {
                let edit = match self.action {
                    DrawAction::Draw => DrawnEdit::Draw {
                        family: self.family,
                        line: line()?,
                    },
                    DrawAction::Reshape => DrawnEdit::Reshape {
                        axis: axis()?,
                        points_mm: points()?,
                    },
                    DrawAction::Relabel => DrawnEdit::Relabel {
                        axis: axis()?,
                        label: label()?,
                    },
                    DrawAction::Remove => DrawnEdit::Remove { axis: axis()? },
                    DrawAction::Properties => {
                        return Err(form_error("Line", "Choose a line operation."));
                    }
                };
                GridOperation::Line { id, edit }
            }
            None if self.action == DrawAction::Draw => {
                let mut input = form.frame()?;
                let family = Some(NewGridFamily::Drawn(line()?));
                match self.family {
                    GridFamilyId::U => input.u = family,
                    GridFamilyId::V => input.v = family,
                }
                GridOperation::Create(Box::new(input))
            }
            None => return Err(form_error("Line", "Choose a supported line operation.")),
        };
        request(store, actor, operation)
    }
}

fn start_coordinate(value: &str) -> Result<f64, FormError> {
    let distance = decimal("Line start", value)?;
    if distance < 0.0 {
        return Err(form_error(
            "Line start",
            "Enter a positive distance or zero.",
        ));
    }
    Ok(-distance)
}

fn display_rotation(radians: f64) -> String {
    let rounded = format!("{:.3}", radians.to_degrees());
    let trimmed = rounded.trim_end_matches('0').trim_end_matches('.');
    if trimmed == "-0" {
        "0".into()
    } else {
        trimmed.into()
    }
}

impl GridForm {
    fn frame(&self) -> Result<NewGrid, FormError> {
        let name = self.name.trim();
        if name.is_empty() || name.len() > 256 {
            return Err(form_error(
                "Name",
                "Enter a grid name of at most 256 UTF-8 bytes.",
            ));
        }
        let [x, y] = &self.origin;
        Ok(NewGrid {
            name: name.to_owned(),
            origin_mm: [decimal("Origin X", x)?, decimal("Origin Y", y)?],
            rotation_deg: decimal("Rotation", &self.rotation)?,
            u: None,
            v: None,
        })
    }

    fn regular_families(&self) -> Result<[Option<RegularFamily>; 2], FormError> {
        let u = regular_family(&self.u, "U coordinates", "U labels")?;
        let v = regular_family(&self.v, "V coordinates", "V labels")?;
        if u.is_none() && v.is_none() {
            return Err(form_error("Coordinates", "Enter at least one grid family."));
        }
        Ok([u, v])
    }

    /// Prepares creation from the form's regular families and placement.
    pub fn prepare(&self, store: &Path, actor: Option<&str>) -> Result<EditGrid, FormError> {
        let mut input = self.frame()?;
        let [u, v] = self
            .regular_families()?
            .map(|family| family.map(NewGridFamily::Regular));
        input.u = u;
        input.v = v;
        request(store, actor, GridOperation::Create(Box::new(input)))
    }

    /// Prepares only changed placement and label fields, including for drawn grids.
    pub fn prepare_properties(
        &self,
        original: &Self,
        id: &str,
        store: &Path,
        actor: Option<&str>,
    ) -> Result<EditGrid, FormError> {
        let input = self.frame()?;
        request_update(
            store,
            actor,
            GridPatch {
                id: grid_id(id)?,
                name: (self.name.trim() != original.name.trim()).then_some(input.name),
                origin_mm: (self.origin != original.origin).then_some(input.origin_mm),
                rotation_deg: (self.rotation != original.rotation).then_some(input.rotation_deg),
                u: None,
                v: None,
                fit_spans: false,
            },
        )
    }

    /// Prepares only changed properties or regular families.
    pub fn prepare_update(
        &self,
        original: &Self,
        id: &str,
        store: &Path,
        actor: Option<&str>,
    ) -> Result<EditGrid, FormError> {
        let id = grid_id(id)?;
        let input = self.frame()?;
        let [u, v] = self.regular_families()?;
        let numeric_origin = |form: &Self| {
            form.origin
                .each_ref()
                .map(|text| text.trim().parse::<f64>().ok())
        };
        let numeric_rotation = |form: &Self| form.rotation.trim().parse::<f64>().ok();
        request_update(
            store,
            actor,
            GridPatch {
                id,
                name: (self.name.trim() != original.name.trim()).then_some(input.name),
                origin_mm: (numeric_origin(self) != numeric_origin(original))
                    .then_some(input.origin_mm),
                rotation_deg: (numeric_rotation(self) != numeric_rotation(original))
                    .then_some(input.rotation_deg),
                u: family_patch(u, &self.u, &original.u, "numeric")?,
                v: family_patch(v, &self.v, &original.v, "alpha")?,
                fit_spans: self.u.expression != original.u.expression
                    || self.v.expression != original.v.expression,
            },
        )
    }
}

fn request_update(
    store: &Path,
    actor: Option<&str>,
    patch: GridPatch,
) -> Result<EditGrid, FormError> {
    if patch.name.is_none()
        && patch.origin_mm.is_none()
        && patch.rotation_deg.is_none()
        && patch.u.is_none()
        && patch.v.is_none()
    {
        return Err(form_error("Grid", "No properties have changed."));
    }
    request(store, actor, GridOperation::Update(Box::new(patch)))
}

fn regular_family(
    family: &FamilyForm,
    field: &'static str,
    labels_field: &'static str,
) -> Result<Option<RegularFamily>, FormError> {
    if family.expression.trim().is_empty() {
        if !family.labels.trim().is_empty() || family.span.iter().any(|s| !s.trim().is_empty()) {
            return Err(form_error(
                field,
                "Coordinates are required when labels or line limits are supplied.",
            ));
        }
        return Ok(None);
    }
    let (expression, positions) = parse_grid_expression(family.expression.trim()).map_err(|_| form_error(
        field, "Enter a start coordinate followed by positive spacings, for example 0 2*4000. At most 200 lines are allowed.",
    ))?;
    let labels = if family.labels.trim().is_empty() {
        None
    } else {
        Some(parse_grid_labels(&family.labels, positions.len()).map_err(|error| {
            let message = match error {
                GridLabelError::Count => "Enter a starting label, or leave Labels blank for automatic labels.",
                GridLabelError::Duplicate => "Each axis needs a unique label.",
                GridLabelError::Invalid | GridLabelError::Limit =>
                    "Use labels of up to 16 letters or digits, with -, _, ., + or /. Separate labels with spaces or commas.",
            };
            form_error(labels_field, message)
        })?)
    };
    let [start, end] = &family.span;
    let span_mm = if start.trim().is_empty() && end.trim().is_empty() {
        None
    } else {
        Some([start_coordinate(start)?, decimal("Span end", end)?])
    };
    Ok(Some(RegularFamily {
        expression,
        labels,
        span_mm,
    }))
}

fn family_patch(
    prepared: Option<RegularFamily>,
    family: &FamilyForm,
    original: &FamilyForm,
    scheme: &str,
) -> Result<Option<RegularFamilyPatch>, FormError> {
    let Some(prepared) = prepared else {
        if !original.expression.is_empty() {
            return Err(form_error(
                "Coordinates",
                "A regular family needs at least one coordinate.",
            ));
        }
        return Ok(None);
    };
    let span_mm = if family.span != original.span {
        prepared.span_mm
    } else {
        None
    };
    let changed = family.expression != original.expression || family.labels != original.labels;
    if !changed {
        return Ok(span_mm.map(|span| RegularFamilyPatch {
            expression: None,
            labels: None,
            span_mm: Some(span),
        }));
    }
    let labels = match prepared.labels {
        Some(labels) => labels,
        None => {
            let (_, positions) = parse_grid_expression(&prepared.expression)
                .map_err(|_| form_error("Coordinates", "Enter valid grid coordinates."))?;
            beamcraft_model::grid::generate_grid_labels(
                scheme,
                positions.len(),
                None,
                None,
                beamcraft_model::grid::GridLabelOrder::Ascending,
            )
            .map_err(|_| form_error("Labels", "Automatic labels could not be generated."))?
        }
    };
    Ok(Some(RegularFamilyPatch {
        expression: Some(prepared.expression),
        labels: Some(labels),
        span_mm,
    }))
}

/// Prepares a repair of regular grid spans while retaining coordinates and labels.
pub fn fit_request(store: &Path, id: &str, actor: Option<&str>) -> Result<EditGrid, FormError> {
    request(
        store,
        actor,
        GridOperation::Update(Box::new(GridPatch {
            id: grid_id(id)?,
            name: None,
            origin_mm: None,
            rotation_deg: None,
            u: None,
            v: None,
            fit_spans: true,
        })),
    )
}

/// The accepted grid identity and revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatedGrid {
    /// Identity of the created or updated grid.
    pub id: String,
    /// Revision containing it.
    pub revision: RevisionStamp,
}

/// Applies a typed grid request and translates grid validation diagnostics for the form.
pub fn commit(worker: &Path, request: EditGrid) -> Result<CreatedGrid, ToolError> {
    let control = command::control_for(Cancellation::default())?;
    let result = edit_grid_at(worker, request, &control).map_err(|error| {
        let mut error = ToolError::from(error);
        let message = match error.message.as_str() {
            "GRID_LABEL_DUPLICATE" => Some(
                "Axis labels must be unique across both grid families. Choose different U and V labels.",
            ),
            "GRID_LABEL_COUNT" => Some("Enter exactly one label for each grid line."),
            "GRID_FAMILY_MODE" => {
                Some("This edit cannot change a family between regular axes and drawn lines.")
            }
            "GRID_IN_USE" => {
                Some("Some axes are referenced by other model objects and cannot be removed.")
            }
            "GRID_AXIS_ID_COUNT" => Some(
                "The grid update could not allocate the required axis identities. Reload its properties and retry.",
            ),
            "GRID_LINE_DEGENERATE" => Some("The line end must be at least 1 mm beyond its start."),
            "GRID_LABEL_INVALID" => {
                Some("Use axis labels of up to 16 letters or digits, with -, _, ., + or /.")
            }
            "GRID_SPACING_INVALID" | "GRID_SPACING_MM" => {
                Some("Each spacing must be at least 1 mm.")
            }
            "GRID_EXPRESSION_INVALID" => {
                Some("Enter a start coordinate followed by positive spacings.")
            }
            "GRID_LINES_PER_FAMILY" => Some("A grid family can contain at most 200 lines."),
            "GRID_COORDINATE_CAP_MM" => {
                Some("Grid coordinates must stay within 1,000,000 mm of the origin.")
            }
            _ => None,
        };
        if let Some(message) = message {
            error.message = message.to_owned();
        }
        error
    })?;
    Ok(CreatedGrid {
        id: result.id.to_string(),
        revision: result.revision.into(),
    })
}

/// One label and its engine-computed world segment.
#[derive(Debug, Clone, PartialEq)]
pub struct GridLine {
    /// Axis label.
    pub label: String,
    /// World endpoints in millimetres.
    pub points: [[f64; 3]; 2],
}

/// Read-only display data from the same pinned revision as the meshes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GridScene {
    /// World segments, bounded by the grid model limits.
    pub lines: Vec<GridLine>,
    /// Grid identities and the source properties belonging to those guide segments.
    pub grids: Vec<GridProperties>,
    /// Bounded grid records for the engine's snap query, pinned with the displayed scene.
    pub query_grids: Vec<beamcraft_model::grid::Grid>,
    /// Authored member axes from the same inspection, including offset and non-box sections.
    pub member_axes: Vec<beamcraft_engine::query::pick::MemberSnapAxis>,
    /// Authored part class (`steel:class`) per classed element from the same inspection.
    pub part_classes: std::collections::BTreeMap<ElementId, i32>,
    /// What is wrong with each bolt group whose bolts are too short for their pack.
    pub bolt_faults: std::collections::BTreeMap<ElementId, String>,
}

pub(crate) struct GridDisplay {
    segments: Vec<Option<[[f64; 3]; 2]>>,
    selected: Vec<std::ops::Range<usize>>,
}

pub(crate) fn guide_colour(palette: theme::Palette) -> egui::Color32 {
    palette.link.gamma_multiply(0.6)
}

impl GridDisplay {
    fn is_selected(&self, index: usize) -> bool {
        self.selected.iter().any(|range| range.contains(&index))
    }

    pub(crate) fn guides(&self, origin: [f64; 3]) -> impl Iterator<Item = [[f32; 3]; 2]> + '_ {
        self.segments
            .iter()
            .enumerate()
            .filter_map(move |(index, points)| {
                let points = (*points).filter(|_| !self.is_selected(index))?;
                let [ox, oy, oz] = origin;
                Some(points.map(|[x, y, z]| [(x - ox) as f32, (y - oy) as f32, (z - oz) as f32]))
            })
    }
}

/// Properties read from the same engine inspection as the displayed guides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GridProperties {
    /// Stable model identity.
    pub id: String,
    /// Source fields, not reconstructed from projected endpoints.
    pub form: GridForm,
    /// Whether all nonempty families are regular and supported by this editor.
    pub editable: bool,
    /// Range of this grid's segments in [`GridScene::lines`].
    pub lines: std::ops::Range<usize>,
}

impl GridScene {
    /// Displays guides returned by a verified snapshot request.
    pub fn from_guides(guides: beamcraft_commands::view::ViewGuides) -> Result<Self, ToolError> {
        use beamcraft_model::grid::{DrawnGridLine, Grid, GridFamily};
        let bad = || {
            ToolError::local(
                "UNREADABLE_REPLY",
                "The model returned invalid grid display data.",
            )
        };
        let mut scene = Self {
            member_axes: guides
                .member_axes
                .into_iter()
                .map(|axis| beamcraft_engine::query::pick::MemberSnapAxis {
                    element_id: axis.id,
                    points_mm: axis.points,
                })
                .collect(),
            part_classes: guides
                .classes
                .into_iter()
                .map(|part| (part.id, part.class))
                .collect(),
            bolt_faults: guides
                .short_bolts
                .into_iter()
                .map(|short| {
                    let text = format!(
                        "Bolts too short: {:.0} mm long, the pack needs {:.1} mm. Choose a longer bolt.",
                        short.length_mm, short.required_mm
                    );
                    (short.id, text)
                })
                .collect(),
            ..Self::default()
        };
        for grid in guides.grids {
            let first = scene.lines.len();
            let [u, v] = grid.families;
            let half = grid.rotation / 2.0;
            let frame = Grid {
                id: grid.id,
                name: grid.name.clone(),
                translation_mm: grid.origin,
                orientation_zw: [half.sin(), half.cos()],
                u: GridFamily::Drawn(Vec::new()),
                v: GridFamily::Drawn(Vec::new()),
            };
            let mut family = |family: beamcraft_commands::view::GridFamilyView| {
                let mut lines = Vec::new();
                for line in family.lines {
                    if line
                        .world
                        .into_iter()
                        .flatten()
                        .any(|n| !n.is_finite() || n.abs() > 1e7)
                        || line
                            .local
                            .into_iter()
                            .zip(line.world)
                            .any(|(local, world)| {
                                let expected =
                                    beamcraft_engine::grid_query::local_to_world(&frame, local);
                                world[2] != 0.0
                                    || (expected[0] - world[0]).abs() > 1e-6
                                    || (expected[1] - world[1]).abs() > 1e-6
                            })
                    {
                        return Err(bad());
                    }
                    let [start_mm, end_mm] = line.local;
                    scene.lines.push(GridLine {
                        label: line.label.clone(),
                        points: line.world,
                    });
                    lines.push(DrawnGridLine {
                        axis_id: line.id,
                        label: line.label,
                        start_mm,
                        end_mm,
                    });
                }
                let editable = family.regular.is_some() || lines.is_empty();
                let form = match family.regular {
                    Some(regular) => FamilyForm {
                        expression: regular.expression,
                        labels: lines
                            .iter()
                            .map(|line| line.label.as_str())
                            .collect::<Vec<_>>()
                            .join(" "),
                        span: [
                            regular.span[0].abs().to_string(),
                            regular.span[1].to_string(),
                        ],
                    },
                    None => FamilyForm {
                        expression: String::new(),
                        labels: String::new(),
                        span: [String::new(), String::new()],
                    },
                };
                Ok((form, GridFamily::Drawn(lines), editable))
            };
            let (u, query_u, editable_u) = family(u)?;
            let (v, query_v, editable_v) = family(v)?;
            scene.query_grids.push(Grid {
                u: query_u,
                v: query_v,
                ..frame
            });
            scene.grids.push(GridProperties {
                id: grid.id.to_string(),
                form: GridForm {
                    name: grid.name,
                    origin: grid.origin.map(|coordinate| coordinate.to_string()),
                    rotation: display_rotation(grid.rotation),
                    u,
                    v,
                },
                editable: editable_u && editable_v,
                lines: first..scene.lines.len(),
            });
        }
        beamcraft_engine::grid_query::validate(&scene.query_grids).map_err(|_| bad())?;
        Ok(scene)
    }

    /// Finds an identity in the displayed revision.
    pub fn get(&self, id: &str) -> Option<&GridProperties> {
        self.grids.iter().find(|grid| grid.id == id)
    }

    /// Picks a visible guide in screen pixels. This is display hit testing of engine endpoints.
    /// Only guides within the active view's depth slab can be picked. In an elevation, hidden
    /// axes are excluded even when they project onto the same screen line (issue 584 recheck).
    pub fn hit_test(
        &self,
        rect: egui::Rect,
        view: &View,
        origin: [f64; 3],
        point: egui::Pos2,
        shown: Option<&beamcraft_engine::views::ModelView>,
    ) -> Option<&GridProperties> {
        if !rect.contains(point) {
            return None;
        }
        let mut nearest = 8.0_f32;
        let mut hit = None;
        for grid in &self.grids {
            for line in self.lines.get(grid.lines.clone()).unwrap_or_default() {
                if !line_in_view(shown, &line.points) {
                    continue;
                }
                let Some([a, b]) = project_segment(line.points, rect, view, origin) else {
                    continue;
                };
                let delta = b - a;
                let t = if delta.length_sq() > 1e-8 {
                    ((point - a).dot(delta) / delta.length_sq()).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let mut distance = point.distance(a + delta * t);
                if rect.shrink(14.0).contains(a) && point.distance(a) <= 14.0
                    || rect.shrink(14.0).contains(b) && point.distance(b) <= 14.0
                {
                    distance = 0.0;
                }
                // The bubble that labels an end hangs 26 points past it (see `paint`): a click
                // on the label selects its grid, as on the line.
                let length = delta.length();
                if length >= 24.0 {
                    let outward = delta / length;
                    // The same clamp into the pane as the paint, for the smallest bubble.
                    let inner = rect
                        .shrink(BUBBLE_FRAME_CLEARANCE)
                        .shrink2(egui::vec2(12.0, 12.0));
                    for (end, ahead) in [(a, -1.0f32), (b, 1.0)] {
                        let centre = (end + outward * (26.0 * ahead)).clamp(inner.min, inner.max);
                        if rect.shrink(14.0).contains(end) && point.distance(centre) <= 13.0 {
                            distance = 0.0;
                        }
                    }
                }
                if distance < nearest {
                    nearest = distance;
                    hit = Some(grid);
                }
            }
        }
        hit
    }

    /// The union of the engineering bounds and the grid guides, in scene coordinates; `None` for
    /// an empty scene without grids.
    pub fn bounds(&self, scene: &SceneSummary) -> Option<([f32; 3], [f32; 3])> {
        let mut low = if scene.elements == 0 {
            [f32::INFINITY; 3]
        } else {
            scene.min
        };
        let mut high = if scene.elements == 0 {
            [f32::NEG_INFINITY; 3]
        } else {
            scene.max
        };
        for line in &self.lines {
            for point in line.points {
                for (((lo, hi), value), origin) in low
                    .iter_mut()
                    .zip(&mut high)
                    .zip(point)
                    .zip(scene.origin_mm)
                {
                    let value = (value - origin) as f32;
                    *lo = lo.min(value);
                    *hi = hi.max(value);
                }
            }
        }
        low.iter()
            .zip(high)
            .all(|(a, b)| a.is_finite() && b.is_finite() && *a <= b)
            .then_some((low, high))
    }

    /// Fits the camera to the union of engineering bounds and grid guides, in scene coordinates.
    pub fn framing(&self, scene: &SceneSummary) -> ([f32; 3], f32) {
        if self.lines.is_empty() {
            return scene.framing();
        }
        let Some((low, high)) = self.bounds(scene) else {
            return scene.framing();
        };
        let centre = std::array::from_fn(|i| {
            (low.get(i).copied().unwrap_or(0.0) + high.get(i).copied().unwrap_or(0.0)) / 2.0
        });
        let extent = low
            .iter()
            .zip(high)
            .map(|(a, b)| (b - a) * (b - a))
            .sum::<f32>()
            .sqrt()
            .max(1.0);
        (centre, extent)
    }

    /// Prepares the same world segments for the line pass and the label overlay.
    /// `shown` is the view the pane displays: in a vertical
    /// view, lines outside its depth slab draw and label nothing, so an elevation on grid axis
    /// B labels B and not the family's first line, which an elevation flattens onto the same
    /// screen line (issue 584 item 8). A grid line stands for its vertical grid plane, which a
    /// plan or inclined slab always crosses, so a depth-limited level plan keeps its whole grid
    /// (the 584 recheck: a level plan at 2000 with a ±500 depth lost every line). The work
    /// area is not part of the test: its box may lie strictly inside the spans while grid
    /// endpoints sit at the model limits, so requiring the endpoints inside would drop every
    /// guide from a work-area view (PR 587 review).
    pub(crate) fn display(
        &self,
        rect: egui::Rect,
        view: &View,
        origin: [f64; 3],
        selected: &[String],
        shown: Option<&beamcraft_engine::views::ModelView>,
        elevations: &[f64],
    ) -> GridDisplay {
        let in_view = |points: &[[f64; 3]; 2]| line_in_view(shown, points);
        // What each line draws as. A line seen end-on in an elevation or a section (a crossing
        // axis) stands for its vertical grid plane, so it draws upright through the levels, as
        // a drawing's grid does, instead of collapsing to a dot. A plan or the 3D view never
        // draws a grid line upright: there the lines lie in the XY plane.
        let segments: Vec<Option<[[f64; 3]; 2]>> = self
            .lines
            .iter()
            .map(|line| {
                if !in_view(&line.points) {
                    return None;
                }
                let long = |points: &[[f64; 3]; 2]| {
                    project_segment(*points, rect, view, origin)
                        .is_some_and(|[a, b]| (b - a).length_sq() >= 4.0)
                };
                if long(&line.points) {
                    return Some(line.points);
                }
                if !upright_view(view) {
                    return None;
                }
                let [[x, y, z], _] = line.points;
                let [low, high] = upright_span(z, elevations);
                let upright = [[x, y, low], [x, y, high]];
                long(&upright).then_some(upright)
            })
            .collect();
        let selected = selected
            .iter()
            .filter_map(|id| self.get(id))
            .map(|grid| grid.lines.clone())
            .collect();
        GridDisplay { segments, selected }
    }

    /// Draws the labels and the grid strokes that belong above the model as editor overlays.
    /// Bubbles sit beyond their line ends, with selected grids claiming spaces first. Returns
    /// their screen rectangles so the level labels can avoid them.
    pub(crate) fn paint(
        &self,
        ui: &egui::Ui,
        rect: egui::Rect,
        view: &View,
        origin: [f64; 3],
        display: &GridDisplay,
        depth_tested: bool,
    ) -> Vec<egui::Rect> {
        let painter = ui.painter_at(rect);
        let palette = theme::Palette::current(ui);
        let is_selected = |index| display.is_selected(index);
        for (index, points) in display.segments.iter().enumerate() {
            let Some(points) = points else {
                continue;
            };
            let active = is_selected(index);
            if !active && depth_tested {
                continue;
            }
            let color = if active {
                theme::BRAND
            } else {
                guide_colour(palette)
            };
            if let Some([a, b]) = project_segment(*points, rect, view, origin) {
                painter.line_segment(
                    [a, b],
                    egui::Stroke::new(if active { 2.5 } else { 1.0 }, color),
                );
            }
        }
        // Labels in a second pass, the selected grid first, so its bubbles claim their places;
        // the stable sort keeps the model order within each group.
        let mut order: Vec<usize> = (0..self.lines.len()).collect();
        order.sort_by_key(|index| usize::from(!is_selected(*index)));
        let mut placed: Vec<egui::Rect> = Vec::new();
        for index in order {
            let (Some(line), Some(Some(points))) =
                (self.lines.get(index), display.segments.get(index))
            else {
                continue;
            };
            let active = is_selected(index);
            let Some([a, b]) = project_segment(*points, rect, view, origin) else {
                continue;
            };
            let toward = b - a;
            let length = toward.length();
            // A line seen nearly end-on keeps no labels: a plan grid's U lines in an elevation
            // would stamp their bubbles onto one horizontal line.
            if length < 24.0 {
                continue;
            }
            let outward = toward / length;
            let galley = painter.layout_no_wrap(
                line.label.clone(),
                egui::FontId::proportional(12.0),
                palette.text,
            );
            let size = (galley.size() + egui::vec2(10.0, 6.0)).max(egui::vec2(24.0, 24.0));
            // A bubble wider or taller than the pane (a long label in a deeply split pane)
            // cannot be clamped into it: shrink2 would invert the inner bounds and
            // `Pos2::clamp` panics (AGENTS.md section 4). Such an end keeps no label.
            // Bubbles stay clear of the pane's 2-point frame stroke, which is painted over the
            // body's edge: a bubble clamped flush to the edge lost its outer ring under the
            // active pane's frame (the recheck of item 38).
            let area = rect.shrink(BUBBLE_FRAME_CLEARANCE);
            if size.x > area.width() || size.y > area.height() {
                continue;
            }
            let inner = area.shrink2(size * 0.5);
            for (end, ahead) in [(a, -1.0f32), (b, 1.0)] {
                if !rect.shrink(14.0).contains(end) {
                    continue;
                }
                // Outward off the end and clamped into the pane, so the bubble hangs past the
                // line end yet stays visible. The hang clears a bubble's full 24-point width
                // on one axis, so the crossing family's bubble at the same corner (offset
                // along its own line) cannot touch it.
                let centre = (end + outward * (26.0 * ahead)).clamp(inner.min, inner.max);
                let label_rect = egui::Rect::from_center_size(centre, size);
                // A shared corner or a dense family: the first label on the spot wins, so
                // nothing stacks into a chain.
                if placed.iter().any(|other| other.intersects(label_rect)) {
                    continue;
                }
                placed.push(label_rect);
                painter.rect_filled(
                    label_rect,
                    12,
                    if active {
                        palette.select
                    } else {
                        palette.surface
                    },
                );
                painter.rect_stroke(
                    label_rect,
                    12,
                    egui::Stroke::new(1.0, palette.link),
                    egui::StrokeKind::Inside,
                );
                painter.galley(centre - galley.size() / 2.0, galley.clone(), palette.text);
            }
        }
        // The bubbles drawn, so what paints after the grid (the level captions of a section)
        // can keep clear of them.
        placed
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod form_tests {
    use super::*;

    #[test]
    fn start_distance_is_positive_in_the_form_and_negative_in_the_command() {
        let mut form = GridForm::default();
        form.u.span = ["2500".into(), "12000".into()];
        let request = form.prepare(Path::new("model"), None).unwrap();
        let span = match request.operation {
            GridOperation::Create(input) => match input.u {
                Some(NewGridFamily::Regular(family)) => family.span_mm,
                _ => None,
            },
            _ => None,
        };
        assert_eq!(span, Some([-2500.0, 12000.0]));
        form.u.span[0] = "-2500".into();
        assert!(form.prepare(Path::new("model"), None).is_err());
        form.u.span[0] = "0".into();
        assert!(form.prepare(Path::new("model"), None).is_ok());
    }

    #[test]
    fn rotation_display_has_at_most_three_decimal_places() {
        assert_eq!(display_rotation(45.00000000000001_f64.to_radians()), "45");
        assert_eq!(display_rotation(12.3456789_f64.to_radians()), "12.346");
        assert_eq!(display_rotation(-0.00001_f64.to_radians()), "0");
    }

    /// A 3 x 3 grid: U lines 1..3 along Y, V lines A..C along X, one square 4 m x 5 m.
    fn demo_scene() -> GridScene {
        GridScene {
            lines: vec![
                GridLine {
                    label: "1".into(),
                    points: [[0.0, 0.0, 0.0], [0.0, 10000.0, 0.0]],
                },
                GridLine {
                    label: "2".into(),
                    points: [[4000.0, 0.0, 0.0], [4000.0, 10000.0, 0.0]],
                },
                GridLine {
                    label: "3".into(),
                    points: [[8000.0, 0.0, 0.0], [8000.0, 10000.0, 0.0]],
                },
                GridLine {
                    label: "A".into(),
                    points: [[0.0, 0.0, 0.0], [8000.0, 0.0, 0.0]],
                },
                GridLine {
                    label: "B".into(),
                    points: [[0.0, 5000.0, 0.0], [8000.0, 5000.0, 0.0]],
                },
                GridLine {
                    label: "C".into(),
                    points: [[0.0, 10000.0, 0.0], [8000.0, 10000.0, 0.0]],
                },
            ],
            ..GridScene::default()
        }
    }

    /// The bubble rectangles one paint pass places, in `rect`-relative points.
    fn painted_bubbles(
        scene: &GridScene,
        plane: beamcraft_engine::work_plane::WorkPlane,
    ) -> Vec<egui::Rect> {
        let ctx = egui::Context::default();
        crate::app::inter(&ctx);
        crate::theme::install(&ctx);
        let view = crate::camera::Camera::aligned_to(plane, [0.0; 3], 20_000.0, 100.0)
            .unwrap()
            .view(800.0 / 600.0)
            .unwrap();
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(rect),
                ..Default::default()
            },
            |ui| {
                let display = scene.display(rect, &view, [0.0; 3], &[], None, &[]);
                scene.paint(ui, rect, &view, [0.0; 3], &display, false);
            },
        );
        output.textures_delta.clear();
        output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                // The bubbles are the filled rects; their strokes share the same rect.
                egui::Shape::Rect(rect_shape)
                    if rect_shape.fill != egui::Color32::TRANSPARENT
                        && rect_shape.rect.width() >= 20.0 =>
                {
                    Some(rect_shape.rect)
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_preview_line_on_an_existing_grid_line_is_not_drawn_again() {
        let line = |label: &str, points: [[f64; 3]; 2]| PreviewLine {
            label: label.into(),
            points,
        };
        let existing = vec![GridLine {
            label: "A".into(),
            points: [[0.0, 0.0, 0.0], [0.0, 6000.0, 0.0]],
        }];
        let preview = vec![
            // The same line, its ends the other way round and within a millimetre.
            line("A", [[0.4, 6000.0, 0.0], [0.0, -0.5, 0.0]]),
            // The same place under another label is a new line.
            line("B", [[0.0, 0.0, 0.0], [0.0, 6000.0, 0.0]]),
            // The same label elsewhere is a new line.
            line("A", [[3000.0, 0.0, 0.0], [3000.0, 6000.0, 0.0]]),
        ];
        let kept = new_preview_lines(preview.clone(), &existing);
        assert_eq!(kept, preview[1..].to_vec());
        assert_eq!(new_preview_lines(preview.clone(), &[]), preview);
    }

    #[test]
    fn a_click_on_a_bubble_selects_its_grid() {
        // Owner walkthrough of #839: clicking a grid's label, not only its line, selects it.
        let mut scene = demo_scene();
        scene.grids = vec![GridProperties {
            id: "main".into(),
            form: GridForm::default(),
            editable: true,
            lines: 0..scene.lines.len(),
        }];
        let plane = beamcraft_engine::work_plane::WorkPlane::parallel("xy", 0.0).unwrap();
        let bubbles = painted_bubbles(&scene, plane);
        assert!(!bubbles.is_empty());
        let view = crate::camera::Camera::aligned_to(plane, [0.0; 3], 20_000.0, 100.0)
            .unwrap()
            .view(800.0 / 600.0)
            .unwrap();
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        for bubble in &bubbles {
            assert!(
                scene
                    .hit_test(rect, &view, [0.0; 3], bubble.center(), None)
                    .map(|grid| grid.id.as_str())
                    == Some("main"),
                "the bubble at {bubble:?} selects its grid"
            );
        }
    }

    #[test]
    fn the_new_grid_preview_lays_out_the_lines_create_makes() {
        let form = GridForm::default();
        let lines = form.preview_lines();
        // 0 2*4000 and 0 2*5000: three U lines and three V lines.
        assert_eq!(lines.len(), 6);
        let labels: Vec<_> = lines.iter().map(|l| l.label.as_str()).collect();
        assert_eq!(labels, ["1", "2", "3", "A", "B", "C"]);
        // U line 2 at x = 4000 spans the V extent plus 2000 mm on either side, as the command
        // lays it out; V line B at y = 5000 spans the U extent the same way.
        assert_eq!(
            lines[1].points,
            [[4000.0, -2000.0, 0.0], [4000.0, 12000.0, 0.0]]
        );
        assert_eq!(
            lines[4].points,
            [[-2000.0, 5000.0, 0.0], [10000.0, 5000.0, 0.0]]
        );
        // A rotation of 90 degrees turns local X onto world Y.
        let mut turned = form.clone();
        turned.rotation = "90".into();
        let [a, _] = turned.preview_lines()[1].points;
        assert!(
            (a[0] - 2000.0).abs() < 1e-6 && (a[1] - 4000.0).abs() < 1e-6,
            "{a:?}"
        );
        // An unreadable origin draws nothing rather than a guess.
        let mut broken = form;
        broken.origin[0] = "x".into();
        assert!(broken.preview_lines().is_empty());
    }

    #[test]
    fn plan_bubbles_never_cover_each_other_and_an_elevation_labels_each_crossing_axis() {
        let scene = demo_scene();
        // Plan: looking straight down. Every crossing is a shared corner; the bubbles hang
        // outward and none covers another (issue 562 item 35). The ends that fall on the pane
        // edge keep none (the bubble would sit outside), the rest all do.
        let plan = beamcraft_engine::work_plane::WorkPlane::new(
            [0.0; 3],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
        )
        .unwrap();
        let bubbles = painted_bubbles(&scene, plan);
        assert!(
            bubbles.len() >= 6,
            "the off-edge ends keep a bubble: {bubbles:?}"
        );
        for (i, a) in bubbles.iter().enumerate() {
            for b in bubbles.iter().skip(i + 1) {
                assert!(!a.intersects(*b), "bubbles {a:?} and {b:?} overlap");
            }
        }
        // Elevation: looking along -Y. The V lines all project onto one segment, so only the
        // first pair of their labels is kept (item 38); the three U lines are end-on and stand
        // upright through the levels, each with its own pair, as a drawing's section shows.
        let elevation = beamcraft_engine::work_plane::WorkPlane::new(
            [0.0; 3],
            [1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0],
        )
        .unwrap();
        let bubbles = painted_bubbles(&scene, elevation);
        assert_eq!(
            bubbles.len(),
            8,
            "a pair on the horizontal line and on each upright axis: {bubbles:?}"
        );
        for (i, a) in bubbles.iter().enumerate() {
            for b in bubbles.iter().skip(i + 1) {
                assert!(!a.intersects(*b), "bubbles {a:?} and {b:?} overlap");
            }
        }
    }

    /// The label texts one paint pass draws, in paint order, with `shown` as the view the
    /// pane displays.
    fn painted_labels(
        scene: &GridScene,
        plane: beamcraft_engine::work_plane::WorkPlane,
        shown: Option<&beamcraft_engine::views::ModelView>,
    ) -> Vec<String> {
        let ctx = egui::Context::default();
        crate::app::inter(&ctx);
        crate::theme::install(&ctx);
        let view = crate::camera::Camera::aligned_to(plane, [0.0; 3], 20_000.0, 100.0)
            .unwrap()
            .view(800.0 / 600.0)
            .unwrap();
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(rect),
                ..Default::default()
            },
            |ui| {
                let display = scene.display(rect, &view, [0.0; 3], &[], shown, &[]);
                scene.paint(ui, rect, &view, [0.0; 3], &display, false);
            },
        );
        output.textures_delta.clear();
        output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn an_elevation_on_a_grid_axis_labels_that_axis_not_the_family_head() {
        // Issue 584 item 8: an elevation on grid line B flattens the parallel lines A and B
        // onto one screen line, and the first placed bubble won, so the view read A. The
        // view's depth slab excludes the family's other lines, and only B labels anything.
        let scene = demo_scene();
        let on_a = beamcraft_engine::work_plane::WorkPlane::new(
            [0.0; 3],
            [1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0],
        )
        .unwrap();
        let on_b = beamcraft_engine::work_plane::WorkPlane::new(
            [0.0, 5000.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0],
        )
        .unwrap();
        let mut elevation_b = beamcraft_engine::views::ModelView::new(
            beamcraft_model::id::Uuid7::parse("019a7bf0-0000-7000-8000-000000000001").unwrap(),
            "Elevation B",
            on_b,
            20_000.0,
        );
        elevation_b.depth = Some([300.0, 300.0]);
        fn as_str(labels: &[String]) -> Vec<&str> {
            labels.iter().map(String::as_str).collect()
        }
        // A free view keeps the shared-corner rule for the flattened family: one pair, and
        // the family head wins it; the crossing U lines stand upright with their own labels.
        let labels = painted_labels(&scene, on_a, None);
        assert_eq!(
            as_str(&labels),
            ["1", "1", "2", "2", "3", "3", "A", "A"],
            "the uncut elevation keeps one pair: {labels:?}"
        );
        // The elevation on B shows line B and the U lines it cuts through; the slab excludes
        // A at v=0.
        let labels = painted_labels(&scene, on_b, Some(&elevation_b));
        assert_eq!(
            as_str(&labels),
            ["1", "1", "2", "2", "3", "3", "B", "B"],
            "the elevation on B labels B: {labels:?}"
        );
        // A work area is not part of the test: its box may lie strictly inside the spans
        // while grid endpoints sit at the model limits, and a box test would drop every
        // guide from such a view (PR 587 review). With no depth, a boxed view paints
        // exactly what a free view paints.
        let mut boxed = beamcraft_engine::views::ModelView::new(
            beamcraft_model::id::Uuid7::parse("019a7bf0-0000-7000-8000-000000000002").unwrap(),
            "Boxed",
            on_b,
            20_000.0,
        );
        boxed.work_area = beamcraft_engine::view_clipping::WorkArea::new(
            [2000.0, 2000.0, -1000.0],
            [7000.0, 9000.0, 1000.0],
        )
        .ok();
        let free = painted_labels(&scene, on_a, None);
        let labels = painted_labels(&scene, on_a, Some(&boxed));
        assert_eq!(
            as_str(&labels),
            as_str(&free),
            "a work-area view without a depth keeps every guide: {labels:?}"
        );
    }

    #[test]
    fn a_depth_limited_plan_keeps_the_whole_grid() {
        // The 584 recheck: the item 8 slab test dropped every line from a level plan whose
        // depth does not reach the grid's ground plane (a level at 2000 with ±500 mm), and
        // from an inclined view likewise. A grid line stands for its vertical grid plane,
        // which every plan or inclined slab crosses, so both keep what a free view paints.
        let scene = demo_scene();
        fn as_str(labels: &[String]) -> Vec<&str> {
            labels.iter().map(String::as_str).collect()
        }
        let view = |name: &str, plane, depth| {
            let mut view = beamcraft_engine::views::ModelView::new(
                beamcraft_model::id::Uuid7::parse("019a7bf0-0000-7000-8000-000000000003").unwrap(),
                name,
                plane,
                20_000.0,
            );
            view.depth = Some(depth);
            view
        };
        let level = beamcraft_engine::work_plane::WorkPlane::parallel("xy", 2000.0).unwrap();
        let plan = view("L1 plan", level, [500.0, 500.0]);
        let free = painted_labels(&scene, level, None);
        assert!(!free.is_empty(), "the free plan labels the grid: {free:?}");
        let labels = painted_labels(&scene, level, Some(&plan));
        assert_eq!(
            as_str(&labels),
            as_str(&free),
            "a depth-limited plan keeps the whole grid: {labels:?}"
        );
        let tilted = beamcraft_engine::work_plane::WorkPlane::new(
            [0.0, 0.0, 2000.0],
            [1.0, 0.0, 0.0],
            [0.0, 0.6, 0.8],
        )
        .unwrap();
        let inclined = view("Inclined", tilted, [500.0, 500.0]);
        let free = painted_labels(&scene, tilted, None);
        assert!(
            !free.is_empty(),
            "the free inclined view labels the grid: {free:?}"
        );
        let labels = painted_labels(&scene, tilted, Some(&inclined));
        assert_eq!(
            as_str(&labels),
            as_str(&free),
            "a depth-limited inclined view keeps the whole grid: {labels:?}"
        );
        // A vertical view still tests its slab: the section on line 2 labels 2 and the lines
        // it cuts through, not the parallel lines 1 and 3.
        let on_2 = beamcraft_engine::work_plane::WorkPlane::new(
            [4000.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
        )
        .unwrap();
        let section = view("Section 2", on_2, [300.0, 300.0]);
        let labels = painted_labels(&scene, on_2, Some(&section));
        assert_eq!(
            as_str(&labels),
            ["2", "2", "A", "A", "B", "B", "C", "C"],
            "the section on 2 labels 2 and the axes it cuts: {labels:?}"
        );
    }

    #[test]
    fn a_grid_line_a_vertical_view_leaves_out_is_not_picked() {
        // The 584 recheck: an elevation draws only the lines its depth slab keeps, but a click
        // where a left-out line runs still selected its grid, with nothing drawn under the
        // pointer. Turn the camera off the elevation on B (as orbiting the pane does, while its
        // slab stays) so the left-out lines leave B's screen line.
        let mut scene = demo_scene();
        scene.grids = vec![GridProperties {
            id: "main".into(),
            form: GridForm::default(),
            editable: true,
            lines: 0..6,
        }];
        let on_b = beamcraft_engine::work_plane::WorkPlane::new(
            [0.0, 5000.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0],
        )
        .unwrap();
        let mut elevation_b = beamcraft_engine::views::ModelView::new(
            beamcraft_model::id::Uuid7::parse("019a7bf0-0000-7000-8000-000000000004").unwrap(),
            "Elevation B",
            on_b,
            20_000.0,
        );
        elevation_b.depth = Some([300.0, 300.0]);
        let turned = beamcraft_engine::work_plane::WorkPlane::new(
            [0.0, 5000.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 0.6, 0.8],
        )
        .unwrap();
        let view = crate::camera::Camera::aligned_to(turned, [0.0; 3], 20_000.0, 100.0)
            .unwrap()
            .view(800.0 / 600.0)
            .unwrap();
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        let at = |point: [f64; 3]| super::project(point, rect, &view, [0.0; 3]).unwrap();
        let on_line_a = at([2000.0, 0.0, 0.0]);
        let on_line_b = at([2000.0, 5000.0, 0.0]);
        let on_line_2 = at([4000.0, 8000.0, 0.0]);
        let picked = |point: egui::Pos2, shown| {
            scene
                .hit_test(rect, &view, [0.0; 3], point, shown)
                .map(|grid| grid.id.clone())
        };
        // A pane without a saved view draws every line, and picks every line.
        assert_eq!(picked(on_line_a, None), Some("main".to_owned()));
        // The elevation on B leaves the parallel line A out: nothing is drawn there, nothing
        // is picked. Line 2 crosses the slab, so it is drawn and picked.
        assert_eq!(
            picked(on_line_a, Some(&elevation_b)),
            None,
            "line A at {on_line_a:?}"
        );
        assert_eq!(
            picked(on_line_2, Some(&elevation_b)),
            Some("main".to_owned()),
            "line 2 at {on_line_2:?}"
        );
        // The drawn line B stays pickable.
        assert_eq!(
            picked(on_line_b, Some(&elevation_b)),
            Some("main".to_owned()),
            "line B at {on_line_b:?}"
        );
    }

    #[test]
    fn a_zoomed_in_view_keeps_a_grid_line_whose_ends_are_far_off_screen() {
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
        let plan = beamcraft_engine::work_plane::WorkPlane::parallel("xy", 0.0).unwrap();
        // A 100 mm wide window on a 100 m line through its middle.
        let view = crate::camera::Camera::aligned_to(plan, [0.0; 3], 100.0, 200_000.0)
            .unwrap()
            .view(800.0 / 600.0)
            .unwrap();
        let line = [[-50_000.0, 10.0, 0.0], [50_000.0, 10.0, 0.0]];
        let [a, b] = super::project_segment(line, rect, &view, [0.0; 3]).unwrap();
        assert!(a.x < rect.left() && b.x > rect.right(), "{a:?} {b:?}");
        // The perspective 3D view: an end behind the eye is cut, not the whole line.
        let mut camera = crate::camera::Camera::new([0.0; 3], 1000.0, 1.0).unwrap();
        camera.navigate([0.0, -0.8], [0.0, 0.0], 0.0).unwrap();
        let view = camera.view(800.0 / 600.0).unwrap();
        let [ex, ey, ez, _] = view.eye;
        let through = [
            [f64::from(ex) * 3.0, f64::from(ey) * 3.0, 0.0],
            [-f64::from(ex) * 3.0, -f64::from(ey) * 3.0, 0.0],
        ];
        assert!(ez.is_finite());
        let ends = through.map(|p| super::project(p, rect, &view, [0.0; 3]));
        assert!(
            ends.iter().any(Option::is_none),
            "one end is behind the eye: {ends:?}"
        );
        assert!(super::project_segment(through, rect, &view, [0.0; 3]).is_some());
    }

    #[test]
    fn a_grid_line_seen_end_on_in_3d_never_stands_upright() {
        // A plan grid line along the view direction of a free camera projects to a dot; only
        // an elevation or a section draws such a line upright.
        let scene = GridScene {
            lines: vec![GridLine {
                label: "A".into(),
                points: [[0.0, -5000.0, 0.0], [0.0, 5000.0, 0.0]],
            }],
            ..GridScene::default()
        };
        let looking_along_y = beamcraft_engine::work_plane::WorkPlane::new(
            [0.0; 3],
            [1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0],
        )
        .unwrap();
        // The orthographic elevation draws it upright with its two bubbles.
        assert_eq!(painted_labels(&scene, looking_along_y, None).len(), 2);
        // The same direction in a perspective 3D camera draws nothing.
        let mut camera =
            crate::camera::Camera::aligned_to(looking_along_y, [0.0; 3], 20_000.0, 100.0).unwrap();
        camera = camera.orbiting();
        let view = camera.view(1.0).unwrap();
        assert!(!super::upright_view(&view));
    }

    #[test]
    fn a_bubble_that_cannot_fit_the_pane_is_dropped_instead_of_panicking() {
        // Issue 562 review: a label longer than a deeply split pane inverts the clamped
        // bounds, and `Pos2::clamp` panics on min > max. The paint must quietly drop what
        // cannot fit (AGENTS.md section 4).
        let scene = demo_scene();
        let ctx = egui::Context::default();
        crate::app::inter(&ctx);
        crate::theme::install(&ctx);
        let view = crate::camera::Camera::aligned_to(
            beamcraft_engine::work_plane::WorkPlane::new(
                [0.0; 3],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
            )
            .unwrap(),
            [0.0; 3],
            20_000.0,
            100.0,
        )
        .unwrap()
        .view(2.0)
        .unwrap();
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(20.0, 10.0));
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(rect),
                ..Default::default()
            },
            |ui| {
                let display = scene.display(rect, &view, [0.0; 3], &[], None, &[]);
                scene.paint(ui, rect, &view, [0.0; 3], &display, false);
            },
        );
        output.textures_delta.clear();
        assert!(
            output
                .shapes
                .iter()
                .all(|shape| !matches!(&shape.shape, egui::Shape::Rect(r) if r.fill != egui::Color32::TRANSPARENT)),
            "no bubble fits a 20 x 10 pane"
        );
    }

    #[test]
    fn drawn_grid_name_edit_preserves_the_unedited_precise_frame() {
        let original = GridForm {
            rotation: "12.346".into(),
            ..GridForm::default()
        };
        let mut form = original.clone();
        form.name = "Renamed".into();
        let request = form
            .prepare_properties(
                &original,
                "01990000-0000-7000-8000-000000001001",
                Path::new("model"),
                None,
            )
            .unwrap();
        assert!(matches!(request.operation, GridOperation::Update(patch)
            if patch.name.as_deref() == Some("Renamed")
                && patch.origin_mm.is_none() && patch.rotation_deg.is_none()));
        assert!(
            original
                .prepare_properties(
                    &original,
                    "01990000-0000-7000-8000-000000001001",
                    Path::new("model"),
                    None
                )
                .is_err()
        );
    }
}

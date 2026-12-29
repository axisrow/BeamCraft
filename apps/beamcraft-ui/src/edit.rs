// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Viewport picking and the edit forms for part placement, copy, deletion and history.
//! Picking uses the displayed snapshot. Each accepted form produces a typed model request.

use crate::camera::View;
use crate::tools::{FormError, ToolError};
#[cfg(test)]
use crate::tools::{decode, rejection, text};
use beamcraft_commands::edit::translation_between;
use beamcraft_commands::history::Direction;
use beamcraft_commands::worker::{
    CopyPart, DeleteElement, HistoryScope, HistoryStep, Properties, UpdatePart,
};
use beamcraft_engine::query::feature::FeatureKind;
use beamcraft_engine::query::pick::{PickQuery, RayPick, SelectionFilter, pick};
use beamcraft_engine::solid::rotate_vector;
use beamcraft_engine::{ElementId, ViewSnapshot};
#[cfg(test)]
use beamcraft_json::Json;
use beamcraft_model::limits::COORDINATE_CAP_MM;
use std::path::Path;
#[cfg(test)]
use steel::model::command::CornerStyle;
use steel::model::command::{CornerTreatment, PlateCorner};

/// A world-space ray in millimetres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ray {
    /// Where it starts.
    pub origin: [f64; 3],
    /// Unit direction.
    pub direction: [f64; 3],
}

/// The normalized device coordinates (`-1..1`, y up) of a pixel inside a rectangle, or `None`
/// when the rectangle is empty, a value is not finite or the pixel lies outside it.
pub fn ndc_of(point: [f32; 2], rect_min: [f32; 2], size: [f32; 2]) -> Option<[f32; 2]> {
    let all = point.into_iter().chain(rect_min).chain(size);
    if !all.clone().all(f32::is_finite) || size[0] <= 0.0 || size[1] <= 0.0 {
        return None;
    }
    let fx = (point[0] - rect_min[0]) / size[0];
    let fy = (point[1] - rect_min[1]) / size[1];
    if !(0.0..=1.0).contains(&fx) || !(0.0..=1.0).contains(&fy) {
        return None;
    }
    Some([fx * 2.0 - 1.0, 1.0 - fy * 2.0])
}

/// The world ray through `ndc` for a camera view. Display coordinates are relative to
/// `origin_mm` (the scene origin), so the ray is shifted back to model millimetres in f64. This is
/// the inverse of [`View::project`]: under the perspective projection the ray leaves the eye and
/// aims through the frustum; under the orthographic one every pixel is a parallel ray from the
/// laterally offset eye point, so both draw and pick agree in either projection (V13).
pub fn ray_through(view: &View, ndc: [f32; 2], origin_mm: [f64; 3]) -> Option<Ray> {
    let [scale, aspect, _, _] = view.params;
    let [nx, ny] = ndc;
    if !ndc.into_iter().chain([scale, aspect]).all(f32::is_finite)
        || nx.abs() > 1.0
        || ny.abs() > 1.0
    {
        return None;
    }
    let orthographic = view.mode[0] > 0.5;
    let mut direction = [0.0f64; 3];
    let mut origin = [0.0f64; 3];
    for (axis, (slot, start)) in direction.iter_mut().zip(origin.iter_mut()).enumerate() {
        let right = f64::from(*view.right.get(axis)?);
        let up = f64::from(*view.up.get(axis)?);
        let back = f64::from(*view.back.get(axis)?);
        let eye = f64::from(*view.eye.get(axis)?);
        let lateral = right * f64::from(nx) * f64::from(scale) * f64::from(aspect)
            + up * f64::from(ny) * f64::from(scale);
        *slot = if orthographic { -back } else { lateral - back };
        *start = eye + origin_mm.get(axis).copied()?;
        if orthographic {
            *start += lateral;
        }
    }
    let length = direction.iter().map(|v| v * v).sum::<f64>().sqrt();
    if !length.is_finite() || length < 1e-9 {
        return None;
    }
    Some(Ray {
        origin,
        direction: direction.map(|v| v / length),
    })
}

/// The element under `ray`, computed in this process on `snapshot` by the engine's pick: the
/// element of the nearest front face along the ray, or `None` for empty space. `selection` is the window's switches (V11): a class that is off is
/// never the answer. A refusal carries the engine's code.
pub fn pick_in(
    snapshot: &ViewSnapshot,
    ray: &Ray,
    selection: SelectionFilter,
) -> Result<Option<String>, ToolError> {
    Ok(face_pick(snapshot, ray, selection)?.map(|(_, id)| id))
}

/// The nearest front face's named feature along the ray, with the hit point: the qualified
/// FeatureId a D06 annotation placement stores. Named features only; unnamed display geometry
/// is no anchor, and the selection switches do not apply to a placement tool.
pub fn feature_pick(
    snapshot: &ViewSnapshot,
    ray: &Ray,
) -> Result<Option<(String, [f64; 3])>, ToolError> {
    let mut query = RayPick::new(ray.origin, ray.direction, vec![FeatureKind::Face]);
    query.max_hits = 1;
    let result = pick(snapshot, &PickQuery::Ray(query)).map_err(|e| ToolError {
        code: e.f04_code().as_str().to_owned(),
        message: format!("the pick was refused ({})", e.code().as_str()),
    })?;
    Ok(result.hits.first().and_then(|hit| {
        hit.feature_id
            .as_ref()
            .map(|id| (id.to_string(), hit.point_world_mm))
    }))
}

/// Where a click lands in 3D (issue #134 placement): the engine's front-face hit point on the
/// snapshot on screen together with the element it names. The selection switches do not apply:
/// placement is a tool's point resolution, not a selection. `None` for empty space; the caller
/// falls back to [`ground_point`] then.
pub fn pick_point_in(
    snapshot: &ViewSnapshot,
    ray: &Ray,
) -> Result<Option<([f64; 3], String)>, ToolError> {
    face_pick(snapshot, ray, SelectionFilter::ALL)
}

fn face_pick(
    snapshot: &ViewSnapshot,
    ray: &Ray,
    selection: SelectionFilter,
) -> Result<Option<([f64; 3], String)>, ToolError> {
    let mut query = RayPick::new(ray.origin, ray.direction, vec![FeatureKind::Face]);
    query.max_hits = 1;
    query.selection = selection;
    let result = pick(snapshot, &PickQuery::Ray(query)).map_err(|e| ToolError {
        code: e.f04_code().as_str().to_owned(),
        message: format!("the pick was refused ({})", e.code().as_str()),
    })?;
    Ok(result
        .hits
        .first()
        .map(|hit| (hit.point_world_mm, hit.element_id.to_string())))
}

/// Where `ray` meets the ground plane `z = 0` ahead of the camera: where a placement click
/// lands when it misses every face. `None` for a parallel ray, a crossing behind the camera or
/// a point beyond the member endpoint cap `COORDINATE_CAP_MM`: such a point would pass no
/// `create-member` at Commit, so it is no placement point to begin with.
pub fn ground_point(ray: &Ray) -> Option<[f64; 3]> {
    if ray.direction[2].abs() < 1e-9 {
        return None;
    }
    let t = -ray.origin[2] / ray.direction[2];
    if !(t.is_finite() && t > 0.0) {
        return None;
    }
    let point = [
        ray.origin[0] + t * ray.direction[0],
        ray.origin[1] + t * ray.direction[1],
        0.0,
    ];
    (point
        .iter()
        .all(|v| v.is_finite() && v.abs() <= COORDINATE_CAP_MM))
    .then_some(point)
}

/// The authored contour of a plate and the placement that puts it in the world (V18): what the
/// contour grips draw, drag and commit through the A12.3 commands. The points stay exactly as
/// `inspect-elements` reported them; the window adds no engineering arithmetic of its own, only
/// the placement composition a drag needs to name a vertex and its in-plane point.
#[derive(Debug, Clone, PartialEq)]
pub struct PlateContour {
    /// The authored contour points, plate-local millimetres.
    pub points: Vec<[f64; 3]>,
    /// The sparse corner treatments of the contour (A12.2), by vertex position: what the corner
    /// editor shows and what a move, insert or delete carries over.
    pub corners: Vec<PlateCorner>,
    /// The placement translation in millimetres.
    pub translation_mm: [f64; 3],
    /// The placement orientation, `xyzw`.
    pub orientation_xyzw: [f64; 4],
}

impl PlateContour {
    /// The treatment authored on `vertex`, if any.
    pub fn corner_of(&self, vertex: usize) -> Option<CornerTreatment> {
        self.corners
            .iter()
            .find(|corner| corner.vertex == vertex)
            .map(|corner| corner.treatment)
    }
}

impl PlateContour {
    /// The contour vertices in world millimetres: the placement applied to every authored point.
    pub fn placed_points(&self) -> Vec<[f64; 3]> {
        self.points
            .iter()
            .map(|p| {
                let placed = rotate_vector(*p, self.orientation_xyzw);
                std::array::from_fn(|i| {
                    placed.get(i).copied().unwrap_or(0.0)
                        + self.translation_mm.get(i).copied().unwrap_or(0.0)
                })
            })
            .collect()
    }

    /// The plate-local point of a world point: the inverse placement, so a drag that is mapped
    /// through this stays on the plate plane however the camera looks at it. `None` when the
    /// local result is not finite or a coordinate exceeds the cap, because such a point would
    /// pass no contour edit at Commit.
    pub fn local_point(&self, world: [f64; 3]) -> Option<[f64; 2]> {
        let q = self.orientation_xyzw;
        let delta = std::array::from_fn(|i| {
            world.get(i).copied().unwrap_or(0.0)
                - self.translation_mm.get(i).copied().unwrap_or(0.0)
        });
        let local = rotate_vector(delta, [-q[0], -q[1], -q[2], q[3]]);
        (local.iter().all(|v| v.is_finite()) && local.iter().all(|v| v.abs() <= COORDINATE_CAP_MM))
            .then_some([local[0], local[1]])
    }
}

/// What the panel shows about the selected element, as `inspect-elements` reports it.
#[derive(Debug, Clone, PartialEq)]
pub struct ElementInfo {
    /// The element's id.
    pub id: String,
    /// `plate`, `beam` or `column`.
    pub kind: String,
    /// The element's name.
    pub name: String,
    /// Its placement translation in millimetres.
    pub translation_mm: [f64; 3],
    /// The authored contour, when the element is a plate without bends: what the contour grips
    /// need. `None` for members and for bent plates, whose grips are a later slice.
    pub contour: Option<PlateContour>,
}

/// Reads the reply of `inspect-elements` for one element. An id the revision does not hold is
/// `NOT_FOUND`.
#[cfg(test)]
fn parse_element_info(
    id: &str,
    exit_code: Option<i32>,
    stdout: &[u8],
) -> Result<ElementInfo, ToolError> {
    let reply = decode(stdout)?;
    if let Some(error) = rejection(&reply, exit_code) {
        return Err(error);
    }
    let unreadable = || ToolError {
        code: "UNREADABLE_REPLY".into(),
        message: "the CLI reply lacks a field".into(),
    };
    for key in ["plates", "members"] {
        let Ok(list) = reply.get(key).and_then(Json::array) else {
            continue;
        };
        for element in list {
            if text(element, "element_id").as_deref() != Some(id) {
                continue;
            }
            let translation = element
                .get("placement")
                .and_then(|p| p.get("translation_mm"))
                .and_then(Json::array)
                .map_err(|_| unreadable())?;
            let [x, y, z] = translation else {
                return Err(unreadable());
            };
            let value = |v: &Json| v.float().map_err(|_| unreadable());
            let translation_mm = [value(x)?, value(y)?, value(z)?];
            return Ok(ElementInfo {
                id: id.to_owned(),
                kind: text(element, "kind").unwrap_or_else(|| "plate".into()),
                name: text(element, "name").unwrap_or_default(),
                translation_mm,
                contour: plate_contour(element, translation_mm)?,
            });
        }
    }
    Err(ToolError {
        code: "NOT_FOUND".into(),
        // The pick found the element; the reply just has no plate or member to name. Saying
        // "not in the accepted revision" would be false for a bolt group sitting in the head.
        message: "the properties editor reads only plates and straight members; this kind \
                  has no details to show"
            .into(),
    })
}

/// The authored contour of the plate an `inspect-elements` reply reports, when it is one a
/// contour edit can name: `None` for members and for bent plates. A reply without the fields is
/// an unreadable reply, not "no grips": the CLI always reports the contour of a flat plate.
/// Shared by the selection's light report and the properties panel's details, which read the
/// same one-element reply and must agree.
#[cfg(test)]
pub(crate) fn plate_contour(
    element: &Json,
    translation_mm: [f64; 3],
) -> Result<Option<PlateContour>, ToolError> {
    let unreadable = || ToolError {
        code: "UNREADABLE_REPLY".into(),
        message: "the CLI reply lacks a field".into(),
    };
    let value = |v: &Json| v.float().map_err(|_| unreadable());
    // A member (or any other element without a contour) gets no grips; that is not an unreadable
    // reply.
    let Ok(points) = element.get("contour_points_mm").and_then(Json::array) else {
        return Ok(None);
    };
    let mut contour = Vec::new();
    for point in points {
        let triple = point.array().map_err(|_| unreadable())?;
        let [x, y, z] = triple else {
            return Err(unreadable());
        };
        contour.push([value(x)?, value(y)?, value(z)?]);
    }
    // A plate always reports its bend list; a bent plate's grips are a later slice, and a
    // contour that no edit can name (fewer than three points) gets none either.
    let bends_empty = element
        .get("bends")
        .and_then(Json::array)
        .map_err(|_| unreadable())?
        .is_empty();
    if !bends_empty || contour.len() < 3 {
        return Ok(None);
    }
    let orientation = element
        .get("placement")
        .and_then(|p| p.get("orientation_xyzw"))
        .and_then(Json::array)
        .map_err(|_| unreadable())?;
    let [qx, qy, qz, qw] = orientation else {
        return Err(unreadable());
    };
    let Ok(replies) = element.get("corners").and_then(Json::array) else {
        return Err(unreadable());
    };
    let mut corners = Vec::new();
    for record in replies {
        let vertex = record
            .get("vertex")
            .and_then(Json::unsigned)
            .map_err(|_| unreadable())?;
        let vertex = usize::try_from(vertex).map_err(|_| unreadable())?;
        let kind = text(record, "corner").ok_or_else(unreadable)?;
        let values = record
            .get("values_mm")
            .and_then(Json::array)
            .map_err(|_| unreadable())?;
        let numbers = values
            .iter()
            .map(&value)
            .collect::<Result<Vec<_>, ToolError>>()?;
        let style = CornerStyle::parse(&kind).ok_or_else(unreadable)?;
        let dimensions = match (style.dimension_count(), numbers.as_slice()) {
            (0, []) => [0.0; 2],
            (1, [radius]) => [*radius, 0.0],
            (2, [d1]) if style == CornerStyle::Chamfer => [*d1; 2],
            (2, [d1, d2]) => [*d1, *d2],
            _ => return Err(unreadable()),
        };
        let offsets = match record.get("offsets_mm") {
            Ok(offsets) => match offsets.array().map_err(|_| unreadable())? {
                [upper, lower] => [value(upper)?, value(lower)?],
                _ => return Err(unreadable()),
            },
            Err(_) => [0.0; 2],
        };
        let treatment = CornerTreatment::new(style, dimensions, offsets).ok_or_else(unreadable)?;
        corners.push(PlateCorner { vertex, treatment });
    }
    Ok(Some(PlateContour {
        points: contour,
        corners,
        translation_mm,
        orientation_xyzw: [value(qx)?, value(qy)?, value(qz)?, value(qw)?],
    }))
}

/// Editing actions exposed by the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditKind {
    /// Move a part or a member endpoint.
    Move,
    /// Copy a part.
    Copy,
    /// Delete a part.
    Delete,
    /// Undo the last action.
    Undo,
    /// Redo the undone action.
    Redo,
}

impl EditKind {
    /// A past-tense label for the status line.
    pub fn done(self) -> &'static str {
        match self {
            Self::Move => "Moved",
            Self::Copy => "Copied",
            Self::Delete => "Deleted",
            // Complete sentences: an undo has no single element to name.
            Self::Undo => "Undid the last change",
            Self::Redo => "Redid the last undone change",
        }
    }
}

/// Where edits go: the store the window shows and, when it is a personal workspace, its
/// directory (the target of undo and redo).
#[derive(Debug, Clone, Copy)]
pub struct Target<'a> {
    /// The store that every command and the viewport use.
    pub store: &'a Path,
    /// The workspace directory, when the window was opened on one.
    pub workspace: Option<&'a Path>,
}

/// One typed edit ready for the model worker.
#[derive(Debug, Clone, PartialEq)]
pub enum Edit {
    /// Move a part or replace its member axis.
    Move(Box<UpdatePart>),
    /// Copy a part.
    Copy(CopyPart),
    /// Delete one element.
    Delete(DeleteElement),
    /// Undo or redo one revision.
    History(HistoryStep),
}

impl Edit {
    /// The action shown in the window.
    pub fn kind(&self) -> EditKind {
        match self {
            Self::Move(_) => EditKind::Move,
            Self::Copy(_) => EditKind::Copy,
            Self::Delete(_) => EditKind::Delete,
            Self::History(step) => match step.direction {
                Direction::Undo => EditKind::Undo,
                Direction::Redo => EditKind::Redo,
            },
        }
    }
}

fn number(field: &'static str, text: &str) -> Result<f64, FormError> {
    let text = text.trim();
    if text.is_empty() || text.len() > 32 {
        return Err(FormError {
            field,
            message: "enter a number".into(),
        });
    }
    match text.parse::<f64>() {
        Ok(value) if value.is_finite() => Ok(value),
        _ => Err(FormError {
            field,
            message: format!("\"{text}\" is not a finite number"),
        }),
    }
}

fn point(field: &'static str, parts: &[String; 3]) -> Result<[f64; 3], FormError> {
    let [x, y, z] = parts;
    Ok([number(field, x)?, number(field, y)?, number(field, z)?])
}

fn selection_id(id: &str) -> Result<ElementId, FormError> {
    ElementId::parse(id).map_err(|error| FormError {
        field: "Selection",
        message: error.to_string(),
    })
}

/// The edit panel's state: the selection, the two point forms, and the preview / commit state
/// machine of the destructive and placing actions. Undo and redo run directly.
#[derive(Debug, Clone)]
pub struct Editor {
    selected: Option<ElementInfo>,
    action: EditKind,
    /// `--translation` of a move: the new absolute translation.
    pub move_to: [String; 3],
    /// `--offset` of a copy.
    pub copy_offset: [String; 3],
    /// The work plane whose axes the copy offset follows.
    pub work_plane: beamcraft_engine::work_plane::WorkPlane,
    /// Copy as a linked instance of the shared definition.
    pub copy_instance: bool,
    /// The author recorded as `--actor-id` of a move, copy or delete, when the window has one.
    pub actor: Option<String>,
    staged: Option<Edit>,
    busy: bool,
    /// The member end the Move command places instead of the whole element.
    axis_point: Option<(MemberAxis, AxisEnd)>,
}

impl Default for Editor {
    fn default() -> Self {
        Self {
            selected: None,
            action: EditKind::Move,
            move_to: Default::default(),
            copy_offset: Default::default(),
            work_plane: Default::default(),
            copy_instance: false,
            actor: None,
            staged: None,
            busy: false,
            axis_point: None,
        }
    }
}

/// One end of a straight member's axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AxisEnd {
    /// The first axis point.
    Start,
    /// The last axis point.
    End,
}

impl AxisEnd {
    /// The opposite end.
    pub fn other(self) -> Self {
        match self {
            Self::Start => Self::End,
            Self::End => Self::Start,
        }
    }

    /// The end's name in the status line and the Move form.
    pub fn label(self) -> &'static str {
        match self {
            Self::Start => "Start",
            Self::End => "End",
        }
    }
}

/// A straight member's axis as `inspect-elements` reports it: `--axis-point` takes these local
/// points, and the placement carries them into the model.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MemberAxis {
    /// The start and end points, element-local millimetres.
    pub points: [[f64; 3]; 2],
    /// The placement translation, millimetres.
    pub translation_mm: [f64; 3],
    /// The placement rotation as a unit quaternion.
    pub orientation_xyzw: [f64; 4],
}

impl MemberAxis {
    fn index(end: AxisEnd) -> usize {
        match end {
            AxisEnd::Start => 0,
            AxisEnd::End => 1,
        }
    }

    /// The world position of `end`.
    pub fn world(&self, end: AxisEnd) -> [f64; 3] {
        let local = self
            .points
            .get(Self::index(end))
            .copied()
            .unwrap_or([0.0; 3]);
        let [x, y, z] = beamcraft_engine::solid::rotate_vector(local, self.orientation_xyzw);
        let [tx, ty, tz] = self.translation_mm;
        [x + tx, y + ty, z + tz]
    }

    /// The local axis with `end` moved to the world point `to`.
    fn moved(&self, end: AxisEnd, to: [f64; 3]) -> [[f64; 3]; 2] {
        let [x, y, z, w] = self.orientation_xyzw;
        let [tx, ty, tz] = self.translation_mm;
        let [px, py, pz] = to;
        let local =
            beamcraft_engine::solid::rotate_vector([px - tx, py - ty, pz - tz], [-x, -y, -z, w]);
        let mut points = self.points;
        if let Some(point) = points.get_mut(Self::index(end)) {
            *point = local;
        }
        points
    }
}

/// A length or an angle as every form shows it: at most three decimals, no trailing zeros and no
/// minus on a zero. A form sends the exact stored value for a text the user left alone, see
/// [`exact_point`], so the rounding is on the screen only.
pub(crate) fn mm_text(value: f64) -> String {
    // Beyond this size the plain digits outgrow a field, and there are no decimals to round.
    if value.abs() >= 1e15 {
        return format!("{value:?}");
    }
    let text = format!("{value:.3}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" { "0" } else { text }.to_owned()
}

/// The point three fields name, where a field that still shows `stored` as [`mm_text`] wrote it
/// keeps the exact stored coordinate: moving X never rounds Y.
fn exact_point(
    field: &'static str,
    parts: &[String; 3],
    stored: Option<[f64; 3]>,
) -> Result<[f64; 3], FormError> {
    let mut to = point(field, parts)?;
    for ((value, text), stored) in to.iter_mut().zip(parts).zip(stored.into_iter().flatten()) {
        if *text == mm_text(stored) {
            *value = stored;
        }
    }
    Ok(to)
}

/// A picked point's text with every digit, for a field whose value is used as it stands: the
/// plain form, unless it runs long, where the debug exponent form stays short and round-trips
/// for every finite value.
pub(crate) fn coordinate_text(value: f64) -> String {
    let plain = format!("{value}");
    if plain.chars().count() <= 16 {
        plain
    } else {
        format!("{value:?}")
    }
}

impl Editor {
    /// The action the panel is set to (move, copy or delete).
    pub fn action(&self) -> EditKind {
        self.action
    }

    /// Switches the panel to another action. A staged edit was reviewed for the old action, so
    /// switching drops it: the new action needs its own preview.
    pub fn set_action(&mut self, action: EditKind) {
        if self.action != action {
            self.staged = None;
            self.action = action;
        }
    }

    /// The selected element.
    pub fn selected(&self) -> Option<&ElementInfo> {
        self.selected.as_ref()
    }

    /// Selects an element and pre-fills the move form with its present translation, as the
    /// engine reported it. Selecting the already selected element again keeps the typed
    /// coordinates, so a confirming click does not undo the typing. Any staged edit is
    /// dropped: it was for another selection, or the selection was made again.
    pub fn select(&mut self, info: ElementInfo) {
        if self.selected.as_ref() != Some(&info) {
            // The same text the properties panel shows the translation in: one coordinate, one
            // format.
            self.move_to = info.translation_mm.map(mm_text);
            self.axis_point = None;
        }
        if self.copy_offset.iter().all(String::is_empty) {
            self.copy_offset = ["0".into(), "0".into(), "0".into()];
        }
        self.staged = None;
        self.selected = Some(info);
    }

    /// Selects an element whose details could not be read: the move form is left empty rather
    /// than filled with a guess.
    pub fn select_id(&mut self, id: String) {
        self.select_kind(id, "element", "(details unavailable)".into());
    }

    /// Selects an element of a kind the editor reads no details from (a bolt group), named by
    /// what the window already knows of it, so the status line says what is selected instead of
    /// "details unavailable" (issue 562 item 15). The move form stays empty, as for any element
    /// without readable details.
    pub fn select_kind(&mut self, id: String, kind: &str, name: String) {
        self.axis_point = None;
        self.move_to = Default::default();
        if self.copy_offset.iter().all(String::is_empty) {
            self.copy_offset = ["0".into(), "0".into(), "0".into()];
        }
        self.staged = None;
        self.selected = Some(ElementInfo {
            id,
            kind: kind.into(),
            name,
            translation_mm: [0.0; 3],
            contour: None,
        });
    }

    /// Names the selected element when it is still `id`: a name read after the selection
    /// (a bolt group's from the bolt listing). Any other selection is left alone.
    pub fn rename_selected(&mut self, id: &str, name: String) {
        if let Some(info) = self.selected.as_mut().filter(|info| info.id == id) {
            info.name = name;
        }
    }

    /// Clears the selection and any staged edit.
    pub fn deselect(&mut self) {
        self.axis_point = None;
        self.selected = None;
        self.staged = None;
    }

    /// The member end the Move command places, when one is selected.
    pub fn axis_point(&self) -> Option<(MemberAxis, AxisEnd)> {
        self.axis_point
    }

    /// Selects one end of the selected member: the Move form now names that point.
    pub fn select_axis_point(&mut self, axis: MemberAxis, end: AxisEnd) {
        self.move_to = axis.world(end).map(mm_text);
        self.staged = None;
        self.axis_point = Some((axis, end));
    }

    /// Lets go of the selected end: the Move form names the whole element again.
    pub fn clear_axis_point(&mut self) {
        if self.axis_point.take().is_some() {
            self.staged = None;
            if let Some(selected) = &self.selected {
                self.move_to = selected.translation_mm.map(mm_text);
            }
        }
    }

    fn selected_id(&self) -> Result<ElementId, FormError> {
        let selected = self.selected.as_ref().ok_or_else(|| FormError {
            field: "Selection",
            message: "click an element first".into(),
        })?;
        selection_id(&selected.id)
    }

    fn update(&self, id: ElementId, target: Target<'_>, properties: Properties) -> Edit {
        Edit::Move(Box::new(UpdatePart {
            store: target.store.to_owned(),
            id,
            actor: self.actor.clone(),
            properties,
        }))
    }

    fn copy(&self, source: ElementId, target: Target<'_>, offset_mm: [f64; 3]) -> Edit {
        Edit::Copy(CopyPart {
            store: target.store.to_owned(),
            source,
            actor: self.actor.clone(),
            offset_mm,
            instance: self.copy_instance,
        })
    }

    fn move_endpoint(
        &self,
        id: ElementId,
        target: Target<'_>,
        axis: &MemberAxis,
        end: AxisEnd,
        to: [f64; 3],
    ) -> Edit {
        self.update(
            id,
            target,
            Properties {
                axis_points_mm: Some(axis.moved(end, to).into()),
                ..Properties::default()
            },
        )
    }

    /// Takes a released handle drag to run at once and marks the panel busy.
    pub fn begin_axis_move(
        &mut self,
        axis: &MemberAxis,
        end: AxisEnd,
        to: [f64; 3],
        target: Target<'_>,
    ) -> Result<Option<Edit>, FormError> {
        if self.busy {
            return Ok(None);
        }
        let edit = self.move_endpoint(self.selected_id()?, target, axis, end, to);
        self.busy = true;
        self.staged = None;
        Ok(Some(edit))
    }

    /// Moves or copies the selected part by two picked points, as one undo unit.
    pub fn begin_two_point(
        &mut self,
        kind: EditKind,
        from: [f64; 3],
        to: [f64; 3],
        target: Target<'_>,
    ) -> Result<Option<Edit>, FormError> {
        let selected = self.selected.as_ref().ok_or_else(|| FormError {
            field: "Selection",
            message: "click an element first".into(),
        })?;
        let edit = self.two_point_edit(kind, &selected.id, from, to, target)?;
        if self.busy {
            return Ok(None);
        }
        self.busy = true;
        self.staged = None;
        Ok(Some(edit))
    }

    /// Marks the panel busy until the last edit in the selection finishes.
    pub fn begin_batch(&mut self) -> bool {
        if self.busy {
            return false;
        }
        self.busy = true;
        self.staged = None;
        true
    }

    /// The move or copy of one selected identity by two picked points.
    pub fn two_point_edit(
        &self,
        kind: EditKind,
        id: &str,
        from: [f64; 3],
        to: [f64; 3],
        target: Target<'_>,
    ) -> Result<Edit, FormError> {
        let id = selection_id(id)?;
        let offset = translation_between(from, to);
        match kind {
            EditKind::Move => Ok(self.update(
                id,
                target,
                Properties {
                    move_mm: Some(offset),
                    ..Properties::default()
                },
            )),
            EditKind::Copy => Ok(self.copy(id, target, offset)),
            _ => Err(FormError {
                field: "Command",
                message: "only a move or a copy takes two points".into(),
            }),
        }
    }

    /// Prepares an edit for the current selection or a step in the open model's history.
    pub fn prepare(&self, kind: EditKind, target: Target<'_>) -> Result<Edit, FormError> {
        Ok(match kind {
            EditKind::Move => {
                let id = self.selected_id()?;
                let stored = match &self.axis_point {
                    Some((axis, end)) => Some(axis.world(*end)),
                    None => self.selected.as_ref().map(|info| info.translation_mm),
                };
                let to = exact_point("Position", &self.move_to, stored)?;
                match self.axis_point {
                    Some((axis, end)) => self.move_endpoint(id, target, &axis, end, to),
                    None => self.update(
                        id,
                        target,
                        Properties {
                            translation_mm: Some(to),
                            ..Properties::default()
                        },
                    ),
                }
            }
            EditKind::Copy => self.copy(
                self.selected_id()?,
                target,
                self.work_plane
                    .vector_to_world(point("Offset", &self.copy_offset)?),
            ),
            EditKind::Delete => Edit::Delete(DeleteElement {
                store: target.store.to_owned(),
                id: self.selected_id()?,
                actor: self.actor.clone(),
            }),
            EditKind::Undo | EditKind::Redo => Edit::History(HistoryStep {
                scope: match target.workspace {
                    Some(workspace) => HistoryScope::Workspace(workspace.to_owned()),
                    None => HistoryScope::Project(target.store.to_owned()),
                },
                direction: if kind == EditKind::Undo {
                    Direction::Undo
                } else {
                    Direction::Redo
                },
            }),
        })
    }

    /// Stages a move, copy or delete for review; nothing is run or written.
    pub fn preview(&mut self, kind: EditKind, target: Target<'_>) -> Result<&Edit, FormError> {
        let edit = self.prepare(kind, target)?;
        Ok(self.staged.insert(edit))
    }

    /// The staged edit, if any.
    pub fn staged(&self) -> Option<&Edit> {
        self.staged.as_ref()
    }

    /// True while an edit runs.
    pub fn busy(&self) -> bool {
        self.busy
    }

    /// True when an edit is staged and the forms still produce it.
    pub fn can_commit(&self, target: Target<'_>) -> bool {
        !self.busy
            && self
                .staged
                .as_ref()
                .is_some_and(|s| self.prepare(s.kind(), target).is_ok_and(|now| now == *s))
    }

    /// Drops the staged edit. Nothing was run, so nothing is published.
    pub fn cancel(&mut self) {
        self.staged = None;
    }

    /// Takes the staged edit to run and marks the panel busy.
    pub fn begin_commit(&mut self, target: Target<'_>) -> Option<Edit> {
        if !self.can_commit(target) {
            return None;
        }
        self.busy = true;
        self.staged.take()
    }

    /// Takes an undo or redo to run at once (no review: both are themselves undoable) and marks
    /// the panel busy until the worker finishes.
    pub fn begin_direct(
        &mut self,
        kind: EditKind,
        target: Target<'_>,
    ) -> Result<Option<Edit>, FormError> {
        let edit = self.prepare(kind, target)?;
        if self.busy {
            return Ok(None);
        }
        self.busy = true;
        self.staged = None;
        Ok(Some(edit))
    }

    /// Ends the running edit.
    pub fn finish(&mut self) {
        self.busy = false;
    }
}

/// Tells a worker's lookup result whether it is still wanted. Every new lookup, every
/// invalidation (Esc, an accepted edit) moves the epoch on; a result carries the epoch it was
/// asked under and is dropped when that is no longer the current one, so a late reply can neither
/// bring back a cleared selection nor overwrite a newer one with pre-edit details.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Epoch(u64);

impl Epoch {
    /// Starts a new generation and returns it; every earlier result is now stale.
    pub fn advance(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(1);
        self.0
    }

    /// Whether a result asked for under `asked` is still the wanted one.
    pub fn is_current(&self, asked: u64) -> bool {
        self.0 == asked
    }
}

/// What an accepted edit reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edited {
    /// The action.
    pub kind: EditKind,
    /// The element the edit named or created (a copy reports the new one).
    pub element_id: Option<String>,
    /// The accepted revision's manifest digest, which the view snapshot pins.
    pub manifest_digest: String,
    /// The revision's sequence number.
    pub sequence: u64,
    /// True when an already accepted operation was replayed.
    pub replayed: bool,
}

impl Edited {
    pub(crate) fn from_change(
        kind: EditKind,
        change: beamcraft_commands::worker::ChangedElement,
    ) -> Self {
        Self {
            kind,
            element_id: Some(change.id.to_string()),
            manifest_digest: change.revision.manifest,
            sequence: change.revision.sequence,
            replayed: change.replayed,
        }
    }
}

#[cfg(test)]
pub(crate) fn sequence_of(revision: &Json) -> Option<u64> {
    let value = revision.get("sequence").ok()?;
    value
        .string()
        .ok()
        .and_then(|s| s.parse().ok())
        .or_else(|| value.unsigned().ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::Camera;

    fn target() -> Target<'static> {
        Target {
            store: Path::new("S"),
            workspace: None,
        }
    }

    #[test]
    fn a_name_read_later_names_only_the_element_still_selected() {
        // The recheck of issue 562 item 15: a bolt group selected before the bolt listing
        // arrived took no name. The listing names it, but never a selection made since.
        let mut editor = Editor::default();
        editor.select_kind("G1".into(), "bolt group", String::new());
        editor.rename_selected("G2", "BG2".into());
        assert_eq!(editor.selected().map(|info| info.name.as_str()), Some(""));
        editor.rename_selected("G1", "BG1".into());
        assert_eq!(
            editor.selected().map(|info| info.name.as_str()),
            Some("BG1")
        );
    }

    fn workspace() -> Target<'static> {
        Target {
            store: Path::new("W"),
            workspace: Some(Path::new("W")),
        }
    }

    fn info() -> ElementInfo {
        ElementInfo {
            id: "019a7bf0-0000-7000-8000-000000000001".into(),
            kind: "plate".into(),
            name: "P1".into(),
            translation_mm: [100.0, -20.5, 0.0],
            contour: None,
        }
    }

    #[test]
    fn a_click_maps_to_device_coordinates_inside_the_rectangle_only() {
        assert_eq!(
            ndc_of([50.0, 25.0], [0.0, 0.0], [100.0, 50.0]),
            Some([0.0, 0.0])
        );
        assert_eq!(
            ndc_of([0.0, 0.0], [0.0, 0.0], [100.0, 50.0]),
            Some([-1.0, 1.0])
        );
        assert_eq!(
            ndc_of([100.0, 50.0], [0.0, 0.0], [100.0, 50.0]),
            Some([1.0, -1.0])
        );
        assert_eq!(ndc_of([110.0, 25.0], [0.0, 0.0], [100.0, 50.0]), None);
        assert_eq!(ndc_of([f32::NAN, 25.0], [0.0, 0.0], [100.0, 50.0]), None);
        assert_eq!(ndc_of([1.0, 1.0], [0.0, 0.0], [0.0, 50.0]), None);
    }

    #[test]
    fn the_ray_through_a_projected_point_hits_that_point() {
        let origin_mm = [10_000.0, -5_000.0, 200.0];
        // Both projections: the ray through a pixel of a point meets the point (V13).
        for orthographic in [false, true] {
            let mut camera = Camera::new([0.0; 3], 4000.0, 1.6).unwrap();
            camera.navigate([0.3, 0.1], [0.0; 2], 0.0).unwrap();
            camera.set_projection(orthographic);
            let view = camera.view(1.6).unwrap();
            for point in [
                [0.0f32, 0.0, 0.0],
                [300.0, -200.0, 100.0],
                [-500.0, 250.0, 0.0],
            ] {
                let [nx, ny, _] = view.project(point);
                let ray = ray_through(&view, [nx, ny], origin_mm).unwrap();
                // The point, back in model millimetres, lies on the ray.
                let p = [
                    f64::from(point[0]) + origin_mm[0],
                    f64::from(point[1]) + origin_mm[1],
                    f64::from(point[2]) + origin_mm[2],
                ];
                let to = [
                    p[0] - ray.origin[0],
                    p[1] - ray.origin[1],
                    p[2] - ray.origin[2],
                ];
                let along: f64 = (0..3).map(|i| to[i] * ray.direction[i]).sum();
                assert!(along > 0.0);
                for (i, (t, d)) in to.iter().zip(&ray.direction).enumerate() {
                    assert!((t - along * d).abs() < 0.05, "{point:?} axis {i}");
                }
                let length: f64 = ray.direction.iter().map(|v| v * v).sum::<f64>().sqrt();
                assert!((length - 1.0).abs() < 1e-9);
                if orthographic {
                    // Parallel rays: the direction is the view's -back (renormalized, so the
                    // f32 basis being only unit to 1e-7 shows up here, not at 1e-9).
                    for (d, b) in ray.direction.iter().zip(&view.back) {
                        assert!((d + f64::from(*b)).abs() < 1e-5);
                    }
                }
            }
        }
        let view = Camera::new([0.0; 3], 4000.0, 1.6)
            .unwrap()
            .view(1.6)
            .unwrap();
        assert!(ray_through(&view, [1.5, 0.0], origin_mm).is_none());
        assert!(ray_through(&view, [f32::NAN, 0.0], origin_mm).is_none());
    }

    #[test]
    fn element_info_is_read_from_the_inspection() {
        let reply = br#"{"plates":[{"element_id":"A","kind":"plate","name":"P1","placement":{"orientation_xyzw":[0,0,0,1],"translation_mm":[100,-20.5,0]}}],"members":[{"element_id":"B","kind":"beam","name":"B1","placement":{"translation_mm":[0,0,3000]}}],"outcome":"inspected"}"#;
        assert_eq!(
            parse_element_info("A", Some(0), reply).unwrap(),
            ElementInfo {
                id: "A".into(),
                kind: "plate".into(),
                name: "P1".into(),
                translation_mm: [100.0, -20.5, 0.0],
                // The reply named no contour: no grips, and no unreadable-reply error.
                contour: None
            }
        );
        let beam = parse_element_info("B", Some(0), reply).unwrap();
        assert_eq!(
            (beam.kind.as_str(), beam.translation_mm),
            ("beam", [0.0, 0.0, 3000.0])
        );
        assert!(beam.contour.is_none(), "a beam carries no contour");
        assert_eq!(
            parse_element_info("C", Some(0), reply).unwrap_err().code,
            "NOT_FOUND"
        );
    }

    #[test]
    fn a_plate_reply_carries_the_authored_contour_and_placement() {
        let reply = br#"{"plates":[{"element_id":"P","kind":"plate","name":"G","bends":[],"placement":{"orientation_xyzw":[0,0,0,1],"translation_mm":[5,6,7]},"contour_points_mm":[[0,0,0],[400,0,0],[0,300,0]],"corners":[]}],"members":[],"outcome":"inspected"}"#;
        let contour = parse_element_info("P", Some(0), reply)
            .unwrap()
            .contour
            .expect("a flat plate carries its contour");
        assert_eq!(
            contour.points,
            vec![[0.0, 0.0, 0.0], [400.0, 0.0, 0.0], [0.0, 300.0, 0.0]]
        );
        assert_eq!(contour.translation_mm, [5.0, 6.0, 7.0]);
        assert_eq!(contour.orientation_xyzw, [0.0, 0.0, 0.0, 1.0]);
    }

    fn placed_axis() -> MemberAxis {
        // A quarter turn about Z, so local +X runs along world +Y.
        let half = std::f64::consts::FRAC_PI_4;
        MemberAxis {
            points: [[0.0, 0.0, 0.0], [4000.0, 0.0, 0.0]],
            translation_mm: [100.0, 200.0, 300.0],
            orientation_xyzw: [0.0, 0.0, half.sin(), half.cos()],
        }
    }

    fn moved_properties(edit: &Edit) -> &Properties {
        let Edit::Move(request) = edit else {
            panic!("expected a part move")
        };
        &request.properties
    }

    fn axis_value(edit: &Edit) -> Vec<f64> {
        moved_properties(edit)
            .axis_points_mm
            .as_deref()
            .unwrap()
            .iter()
            .flatten()
            .copied()
            .collect()
    }

    fn near(a: &[f64], b: &[f64]) {
        assert_eq!(a.len(), b.len());
        for (a, b) in a.iter().zip(b) {
            assert!((a - b).abs() < 1e-6, "{a} vs {b}");
        }
    }

    fn axis_info(id: &str) -> ElementInfo {
        ElementInfo {
            id: id.into(),
            kind: "beam".into(),
            name: "B".into(),
            translation_mm: [100.0, 200.0, 300.0],
            contour: None,
        }
    }

    #[test]
    fn a_selected_end_is_what_the_move_command_places() {
        let mut editor = Editor::default();
        editor.select(axis_info(&info().id));
        let axis = placed_axis();
        assert!((axis.world(AxisEnd::End)[1] - 4200.0).abs() < 1e-6);

        editor.select_axis_point(axis, AxisEnd::End);
        editor.move_to = ["100".into(), "5200".into(), "300".into()];
        let edit = editor.prepare(EditKind::Move, target()).unwrap();
        assert_eq!(moved_properties(&edit).translation_mm, None);
        near(&axis_value(&edit), &[0.0, 0.0, 0.0, 5000.0, 0.0, 0.0]);

        // Letting go gives the form back to the whole element.
        editor.clear_axis_point();
        let edit = editor.prepare(EditKind::Move, target()).unwrap();
        assert_eq!(
            moved_properties(&edit).translation_mm,
            Some([100.0, 200.0, 300.0])
        );
    }

    #[test]
    fn a_handle_drag_keeps_the_other_end_and_is_one_edit() {
        let mut editor = Editor::default();
        editor.select(axis_info(&info().id));
        let to = [100.0, 700.0, 300.0];
        let edit = editor
            .begin_axis_move(&placed_axis(), AxisEnd::Start, to, target())
            .unwrap()
            .unwrap();
        assert_eq!(edit.kind(), EditKind::Move);
        near(&axis_value(&edit), &[500.0, 0.0, 0.0, 4000.0, 0.0, 0.0]);
        assert!(editor.busy());
        let second = editor.begin_axis_move(&placed_axis(), AxisEnd::Start, to, target());
        assert_eq!(second.unwrap(), None);
    }

    #[test]
    fn two_points_move_by_from_and_to_and_copy_by_their_difference() {
        let mut editor = Editor::default();
        let (from, to) = ([100.0, 200.0, 0.0], [600.0, 200.0, 300.0]);
        assert!(
            editor
                .begin_two_point(EditKind::Move, from, to, target())
                .is_err()
        );
        editor.select(axis_info(&info().id));
        let moved = editor
            .begin_two_point(EditKind::Move, from, to, target())
            .unwrap()
            .unwrap();
        let properties = moved_properties(&moved);
        assert_eq!(properties.move_mm, Some([500.0, 0.0, 300.0]));
        assert_eq!(properties.translation_mm, None);
        assert!(editor.busy());
        editor.finish();
        let copied = editor
            .begin_two_point(EditKind::Copy, from, to, target())
            .unwrap()
            .unwrap();
        let Edit::Copy(request) = copied else {
            panic!("expected a copy")
        };
        assert_eq!(request.offset_mm, [500.0, 0.0, 300.0]);
        assert!(!request.instance);
        editor.finish();
        assert!(
            editor
                .begin_two_point(EditKind::Delete, from, to, target())
                .is_err()
        );
    }

    #[test]
    fn another_selection_lets_go_of_the_point() {
        let mut editor = Editor::default();
        editor.select(axis_info(&info().id));
        editor.select_axis_point(placed_axis(), AxisEnd::Start);
        editor.select(axis_info("019a7bf0-0000-7000-8000-000000000002"));
        assert_eq!(editor.axis_point(), None);
    }

    #[test]
    fn a_bent_plate_reply_carries_no_contour() {
        let reply = br#"{"plates":[{"element_id":"P","kind":"plate","name":"G","bends":[{"angle":90}],"placement":{"orientation_xyzw":[0,0,0,1],"translation_mm":[0,0,0]},"contour_points_mm":[[0,0,0],[400,0,0],[0,300,0]],"corners":[]}],"members":[],"outcome":"inspected"}"#;
        let bent = parse_element_info("P", Some(0), reply).unwrap();
        assert!(
            bent.contour.is_none(),
            "bent plates get grips in a later slice"
        );
    }

    #[test]
    fn the_forms_prepare_typed_part_edits_and_history_steps() {
        let mut editor = Editor::default();
        assert_eq!(
            editor.prepare(EditKind::Move, target()).unwrap_err().field,
            "Selection"
        );
        editor.select(info());
        assert_eq!(editor.move_to, ["100", "-20.5", "0"]);
        editor.move_to[0] = " 250 ".into();
        let moved = editor.prepare(EditKind::Move, target()).unwrap();
        assert_eq!(
            moved_properties(&moved).translation_mm,
            Some([250.0, -20.5, 0.0])
        );
        editor.copy_offset = ["0".into(), "800".into(), "0".into()];
        let Edit::Copy(copied) = editor.prepare(EditKind::Copy, target()).unwrap() else {
            panic!("expected a copy");
        };
        let id = selection_id(&info().id).unwrap();
        assert_eq!(copied.source, id);
        assert_eq!(copied.offset_mm, [0.0, 800.0, 0.0]);
        assert_eq!(
            editor.prepare(EditKind::Delete, target()).unwrap(),
            Edit::Delete(DeleteElement {
                store: "S".into(),
                id,
                actor: None
            })
        );
        for (kind, direction) in [
            (EditKind::Undo, Direction::Undo),
            (EditKind::Redo, Direction::Redo),
        ] {
            for (target, scope) in [
                (target(), HistoryScope::Project("S".into())),
                (workspace(), HistoryScope::Workspace("W".into())),
            ] {
                assert_eq!(
                    editor.prepare(kind, target).unwrap(),
                    Edit::History(HistoryStep { scope, direction })
                );
            }
        }
    }

    #[test]
    fn the_ui_checks_numbers_and_leaves_engineering_to_the_engine() {
        let mut editor = Editor::default();
        editor.select(info());
        for bad in ["", "abc", "NaN", "inf", &"1".repeat(40)] {
            editor.move_to[1] = bad.into();
            assert_eq!(
                editor.prepare(EditKind::Move, target()).unwrap_err().field,
                "Position"
            );
        }
        // A huge or negative value is the engine's to judge.
        editor.move_to = ["-1e12".into(), "0".into(), "0".into()];
        assert!(editor.prepare(EditKind::Move, target()).is_ok());
    }

    #[test]
    fn a_length_shows_at_most_three_decimals() {
        for (value, text) in [
            (0.000_000_000_000_666, "0"),
            (-0.000_01, "0"),
            (-0.0, "0"),
            (4500.0, "4500"),
            (0.1 + 0.2, "0.3"),
            (-12.345_6, "-12.346"),
            (0.5, "0.5"),
        ] {
            assert_eq!(mm_text(value), text);
        }
    }

    #[test]
    fn a_selection_pre_fills_rounded_text_and_a_reclick_keeps_the_typing() {
        let mut editor = Editor::default();
        // Float noise and digits past the third are not shown, but an untouched field keeps the
        // stored coordinate to the last bit.
        let noisy = ElementInfo {
            translation_mm: [5.551115123125783e-17, 1.5e20, 12.345_678_9],
            ..info()
        };
        editor.select(noisy.clone());
        assert_eq!(editor.move_to, ["0", "1.5e20", "12.346"]);
        editor.move_to[0] = "7".into();
        let moved = editor.prepare(EditKind::Move, target()).unwrap();
        assert_eq!(
            moved_properties(&moved).translation_mm,
            Some([7.0, 1.5e20, 12.345_678_9])
        );
        // Selecting the already selected element again keeps the typed coordinates.
        editor.move_to[0] = "250".into();
        editor.select(noisy);
        assert_eq!(editor.move_to[0], "250");
        // Another selection pre-fills its own translation.
        editor.select(info());
        assert_eq!(editor.move_to, ["100", "-20.5", "0"]);
    }

    #[test]
    fn commit_runs_only_what_was_previewed_and_only_while_unchanged() {
        let mut editor = Editor::default();
        editor.select(info());
        assert!(!editor.can_commit(target()));
        assert!(editor.begin_commit(target()).is_none());
        editor.preview(EditKind::Delete, target()).unwrap();
        assert!(editor.can_commit(target()));
        // Another selection drops the staged edit.
        let mut other = info();
        other.id = "019a7bf0-0000-7000-8000-000000000002".into();
        editor.select(other);
        assert!(editor.staged().is_none() && !editor.can_commit(target()));
        editor.move_to[0] = "5".into();
        editor.preview(EditKind::Move, target()).unwrap();
        editor.move_to[0] = "6".into();
        assert!(!editor.can_commit(target()), "edited after the preview");
        editor.move_to[0] = "5".into();
        assert!(editor.can_commit(target()));
        let edit = editor.begin_commit(target()).unwrap();
        assert_eq!(edit.kind(), EditKind::Move);
        assert!(editor.busy() && editor.staged().is_none());
        // No second commit while busy.
        editor.preview(EditKind::Move, target()).unwrap();
        assert!(!editor.can_commit(target()));
        editor.finish();
        assert!(editor.can_commit(target()));
        editor.cancel();
        assert!(editor.staged().is_none());
    }

    #[test]
    fn switching_the_action_drops_the_staged_edit() {
        let mut editor = Editor::default();
        editor.select(info());
        editor.set_action(EditKind::Delete);
        editor.preview(EditKind::Delete, target()).unwrap();
        assert!(editor.can_commit(target()));
        editor.set_action(EditKind::Move);
        assert!(editor.staged().is_none() && !editor.can_commit(target()));
        assert!(editor.begin_commit(target()).is_none());
        // Setting the action it already has keeps the preview.
        editor.preview(EditKind::Move, target()).unwrap();
        editor.set_action(EditKind::Move);
        assert!(editor.can_commit(target()));
    }

    #[test]
    fn a_late_lookup_result_is_dropped() {
        let mut epoch = Epoch::default();
        let asked = epoch.advance();
        assert!(epoch.is_current(asked));
        // Esc, or an accepted edit, invalidates what is in flight.
        epoch.advance();
        assert!(!epoch.is_current(asked));
        let refreshed = epoch.advance();
        assert!(epoch.is_current(refreshed) && !epoch.is_current(asked));
    }

    #[test]
    fn undo_runs_directly_and_not_while_busy() {
        let mut editor = Editor::default();
        let edit = editor
            .begin_direct(EditKind::Undo, workspace())
            .unwrap()
            .unwrap();
        assert_eq!(edit.kind(), EditKind::Undo);
        assert!(editor.busy());
        assert!(
            editor
                .begin_direct(EditKind::Redo, workspace())
                .unwrap()
                .is_none()
        );
        editor.finish();
        assert!(
            editor
                .begin_direct(EditKind::Redo, workspace())
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn a_placement_click_that_misses_every_face_lands_on_the_ground_plane() {
        // Down from 100 mm: the crossing is exactly above the origin.
        let ray = Ray {
            origin: [500.0, -250.0, 100.0],
            direction: [0.0, 0.0, -1.0],
        };
        assert_eq!(ground_point(&ray), Some([500.0, -250.0, 0.0]));
        // An oblique ray crosses where its slope says; a negative t is behind the camera.
        let ray = Ray {
            origin: [0.0, 0.0, 100.0],
            direction: [0.6, 0.0, -0.8],
        };
        assert_eq!(ground_point(&ray), Some([75.0, 0.0, 0.0]));
        assert_eq!(
            ground_point(&Ray {
                origin: [0.0, 0.0, 100.0],
                direction: [0.0, 0.0, 1.0]
            }),
            None
        );
        for parallel in [[1.0, 0.0, 0.0], [0.0, 0.0, 0.0]] {
            assert_eq!(
                ground_point(&Ray {
                    origin: [0.0, 0.0, 100.0],
                    direction: parallel
                }),
                None
            );
        }
    }
}

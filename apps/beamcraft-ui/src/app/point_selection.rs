// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Alt selection of authored points, with atomic moves and plate corner edits.

use super::contour_grips::CornerForm;
use super::{App, TwoPoint, contour_grips::project, workbench::Bench};
use crate::edit::{AxisEnd, EditKind, PlateContour};
use crate::props::{Details, RevisionStamp};
use beamcraft_commands::{
    edit::{ContourEdit, corner_with_saved_offsets},
    worker::{EditContour, Properties, PropertyChange, UpdatePart},
};
use beamcraft_engine::solid::rotate_vector;
use beamcraft_model::id::ElementId;
use egui::{Pos2, Rect, Response, Stroke, Vec2};
use std::collections::{BTreeMap, BTreeSet};
use steel::model::command::CornerTreatment;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct SelectedPoints {
    revision: RevisionStamp,
    by_part: BTreeMap<String, BTreeSet<usize>>,
}

#[derive(Default)]
pub(super) struct State {
    selected: Option<SelectedPoints>,
    press: Option<Pos2>,
    corner_form: Option<CornerForm>,
}

impl State {
    pub(super) fn holds_pointer(&self) -> bool {
        self.press.is_some()
    }

    pub(super) fn accept_corner_edit(&mut self, base: &str, revision: RevisionStamp) {
        if let Some(selection) = &mut self.selected
            && selection.revision.manifest_digest == base
        {
            // A treatment changes the evaluated shape but preserves the authored vertex indices.
            selection.revision = revision;
        }
    }
}

struct CornerTarget<'a> {
    part: &'a Details,
    contour: &'a PlateContour,
    indices: &'a BTreeSet<usize>,
}

impl CornerTarget<'_> {
    fn changed(&self, treatment: Option<CornerTreatment>) -> bool {
        self.indices.iter().any(|&vertex| {
            let saved = self.contour.corner_of(vertex);
            saved != corner_with_saved_offsets(treatment, saved)
        })
    }

    fn shared(&self) -> bool {
        self.part
            .shared_definition
            .as_ref()
            .is_some_and(|(_, count)| *count > 1)
    }
}

fn world_points(part: &Details) -> Vec<[f64; 3]> {
    if let Some(contour) = &part.contour {
        contour.placed_points()
    } else if let Some(axis) = part.member_axis() {
        vec![axis.world(AxisEnd::Start), axis.world(AxisEnd::End)]
    } else {
        Vec::new()
    }
}

fn add([x, y, z]: [f64; 3], [dx, dy, dz]: [f64; 3]) -> [f64; 3] {
    [x + dx, y + dy, z + dz]
}

fn point_patch(
    part: &Details,
    indices: &BTreeSet<usize>,
    delta: [f64; 3],
) -> Result<Properties, String> {
    let (points, orientation, plate) = if let Some(contour) = &part.contour {
        (contour.points.as_slice(), contour.orientation_xyzw, true)
    } else {
        let axis = part
            .axis_points_mm
            .as_ref()
            .ok_or("The selected member has no straight axis.")?;
        (
            axis.as_slice(),
            part.orientation_xyzw.unwrap_or([0.0, 0.0, 0.0, 1.0]),
            false,
        )
    };
    if indices.iter().any(|index| points.get(*index).is_none()) {
        return Err("The selected points changed. Select them again.".into());
    }
    if indices.len() == points.len() {
        return Ok(Properties {
            translation_mm: Some(add(part.translation_mm, delta)),
            ..Properties::default()
        });
    }
    let [x, y, z, w] = orientation;
    let [dx, dy, dz] = rotate_vector(delta, [-x, -y, -z, w]);
    if plate && dz.abs() > 1e-6 {
        return Err(format!("Move points of {} in its plate plane.", part.name));
    }
    let local_delta = [dx, dy, if plate { 0.0 } else { dz }];
    if part
        .shared_definition
        .as_ref()
        .is_some_and(|(_, count)| *count > 1)
    {
        return Err(format!(
            "{} shares its shape. Unlink it before moving individual points.",
            part.name
        ));
    }
    let changed: Vec<_> = points
        .iter()
        .enumerate()
        .map(|(index, &point)| {
            if indices.contains(&index) {
                add(point, local_delta)
            } else {
                point
            }
        })
        .collect();
    Ok(if plate {
        Properties {
            contour_points_mm: Some(changed),
            ..Properties::default()
        }
    } else {
        Properties {
            axis_points_mm: Some(changed),
            ..Properties::default()
        }
    })
}

impl App {
    pub(super) fn clear_point_selection(&mut self) -> bool {
        self.point_selection.press = None;
        self.point_selection.corner_form = None;
        self.point_selection.selected.take().is_some()
    }

    fn selected_corner_targets(&self) -> Option<(&SelectedPoints, Vec<CornerTarget<'_>>)> {
        if !self.point_selection_available() || self.two_point.is_some() {
            return None;
        }
        let selection = self.point_selection.selected.as_ref()?;
        let details = self.point_selection_details()?;
        if self.props.head_stamp() != Some(&selection.revision) {
            return None;
        }
        let targets = selection
            .by_part
            .iter()
            .map(|(id, indices)| {
                let part = details.iter().find(|part| part.id == *id)?;
                let contour = part.contour.as_ref()?;
                if indices
                    .iter()
                    .any(|&index| contour.points.get(index).is_none())
                {
                    return None;
                }
                Some(CornerTarget {
                    part,
                    contour,
                    indices,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        Some((selection, targets))
    }

    pub(super) fn reset_selected_corner_properties(&mut self) {
        self.point_selection.corner_form =
            self.selected_corner_targets().and_then(|(_, targets)| {
                let mut treatments = targets.iter().flat_map(|target| {
                    target.indices.iter().map(|&vertex| {
                        corner_with_saved_offsets(target.contour.corner_of(vertex), None)
                    })
                });
                let first = treatments.next()?;
                let common = treatments
                    .all(|treatment| treatment == first)
                    .then_some(first);
                Some(CornerForm::new(common))
            });
    }

    pub(super) fn has_selected_corner_properties(&self) -> bool {
        self.point_selection.corner_form.is_some() && self.selected_corner_targets().is_some()
    }

    pub(super) fn draw_selected_corner_properties(&mut self, ui: &mut egui::Ui) {
        let Some((_, targets)) = self.selected_corner_targets() else {
            return;
        };
        let count: usize = targets.iter().map(|target| target.indices.len()).sum();
        let shared = targets.iter().any(CornerTarget::shared);
        let editable = !shared && !self.other_command_running() && self.select_job.is_none();
        if let Some(form) = &mut self.point_selection.corner_form {
            let title = if count == 1 {
                "1 plate corner selected".into()
            } else {
                format!("{count} plate corners selected")
            };
            form.draw(ui, &title, editable);
            self.panel_problem = if shared {
                Some(
                    "Unlink the selected plates that share a shape before editing their corners."
                        .into(),
                )
            } else {
                form.problem()
            };
        }
    }

    pub(super) fn selected_corner_properties_changed(&self) -> bool {
        let Some((_, targets)) = self.selected_corner_targets() else {
            return false;
        };
        self.point_selection
            .corner_form
            .as_ref()
            .and_then(|form| form.treatment().ok())
            .is_some_and(|treatment| {
                !targets.iter().any(CornerTarget::shared)
                    && targets.iter().any(|target| target.changed(treatment))
            })
    }

    pub(super) fn apply_selected_corner_properties(&mut self) {
        if !self.selected_corner_properties_changed()
            || self.other_command_running()
            || self.select_job.is_some()
        {
            return;
        }
        let Some((selection, targets)) = self.selected_corner_targets() else {
            return;
        };
        let Some(treatment) = self
            .point_selection
            .corner_form
            .as_ref()
            .and_then(|form| form.treatment().ok())
        else {
            return;
        };
        let count = targets.iter().map(|target| target.indices.len()).sum();
        let edits = targets
            .iter()
            .filter(|target| target.changed(treatment))
            .map(|target| {
                let id = ElementId::parse(&target.part.id).map_err(|error| error.to_string())?;
                Ok(PropertyChange::Contour(EditContour {
                    store: self.source.store.clone(),
                    id,
                    actor: self.source.actor.clone(),
                    expected_manifest: None,
                    edit: ContourEdit::SetCornerOutlines {
                        vertices: target.indices.iter().copied().collect(),
                        treatment,
                    },
                }))
            })
            .collect::<Result<Vec<_>, String>>();
        let edits = match edits {
            Ok(edits) => edits,
            Err(error) => {
                self.props_note = Some(Err(error));
                return;
            }
        };
        let base = selection.revision.manifest_digest.clone();
        let store = self.source.store.clone();
        self.spawn_property_job_with_outcome(move |worker| {
            let revision =
                crate::command::commit_property_batch(worker, &store, base.clone(), edits)?;
            Ok(super::PropertyOutcome::Corners {
                base,
                revision,
                count,
            })
        });
    }

    pub(super) fn has_selected_points(&self) -> bool {
        self.point_selection.selected.is_some()
    }

    pub(super) fn delete_point_selection(&mut self) -> bool {
        if self.has_selected_points() {
            let target = self.selected_corner_targets().and_then(|(_, targets)| {
                let [target] = targets.as_slice() else {
                    return None;
                };
                if target.indices.len() != 1 {
                    return None;
                }
                Some((target.part.id.clone(), *target.indices.first()?))
            });
            if let Some((id, vertex)) = target {
                self.start_contour_commit_for(&id, ContourEdit::DeleteVertex { vertex });
            } else {
                self.props_note = None;
                self.edit_note = Some(Err(
                    "Select one vertex on a current plate to delete it.".into()
                ));
            }
            return true;
        }
        if self.delete_contour_corner() {
            return true;
        }
        if self.editor.axis_point().is_some() {
            self.props_note = None;
            self.edit_note = Some(Err("A member endpoint cannot be deleted.".into()));
            return true;
        }
        false
    }

    fn point_selection_available(&self) -> bool {
        self.bench == Bench::Select
            && !self.source.read_only()
            && !self.beam_mode
            && !self.plate_mode
            && self.views.picking.is_none()
    }

    pub(super) fn paint_selected_part_points(
        &self,
        painter: &egui::Painter,
        rect: Rect,
        view: &crate::camera::View,
        origin: [f64; 3],
    ) {
        if !self.point_selection_available() {
            return;
        }
        let Some(details) = self.point_selection_details() else {
            return;
        };
        let selection = self
            .point_selection
            .selected
            .as_ref()
            .filter(|selection| self.props.head_stamp() == Some(&selection.revision));
        for part in details {
            let picked = selection.and_then(|s| s.by_part.get(&part.id));
            for (index, point) in world_points(part).into_iter().enumerate() {
                let Some(pos) = project(&point, origin, view, rect) else {
                    continue;
                };
                let active = picked.is_some_and(|points| points.contains(&index));
                let square =
                    Rect::from_center_size(pos, Vec2::splat(if active { 10.0 } else { 7.0 }));
                painter.rect_filled(
                    square,
                    1.0,
                    if active {
                        crate::theme::BRAND_LIGHT
                    } else {
                        egui::Color32::WHITE
                    },
                );
                painter.rect_stroke(
                    square,
                    1.0,
                    Stroke::new(1.5, crate::theme::BRAND),
                    egui::StrokeKind::Outside,
                );
            }
        }
    }

    pub(super) fn point_selection_input(
        &mut self,
        ui: &egui::Ui,
        response: &Response,
        view: &crate::camera::View,
    ) -> bool {
        if !self.point_selection_available() || self.two_point.is_some() {
            self.point_selection.press = None;
            return false;
        }
        let (alt, shift, pressed, released, down, pos) = ui.input(|input| {
            (
                input.modifiers.alt,
                input.modifiers.shift,
                input.pointer.primary_pressed(),
                input.pointer.primary_released(),
                input.pointer.primary_down(),
                input.pointer.latest_pos(),
            )
        });
        if alt
            && !shift
            && pressed
            && response.is_pointer_button_down_on()
            && self.editor.selected().is_some()
            && !self.other_command_running()
        {
            self.point_selection.press = response.interact_pointer_pos();
        }
        let Some(start) = self.point_selection.press else {
            if alt
                && !shift
                && self.editor.selected().is_some()
                && !self.other_command_running()
                && response.clicked_by(egui::PointerButton::Primary)
                && let Some(pos) = response.interact_pointer_pos()
            {
                self.pick_part_points(
                    response.rect,
                    view,
                    Rect::from_two_pos(pos, pos),
                    pos,
                    false,
                );
                return true;
            }
            return false;
        };
        let end = pos.unwrap_or(start);
        let area = Rect::from_two_pos(start, end).intersect(response.rect);
        let box_pick = start.distance(end) > 4.0;
        if released || !down {
            self.point_selection.press = None;
            if released {
                self.pick_part_points(response.rect, view, area, end, box_pick);
            }
        } else if box_pick {
            super::work_area::paint_area(ui, response.rect, area, false);
        }
        true
    }

    fn pick_part_points(
        &mut self,
        rect: Rect,
        view: &crate::camera::View,
        area: Rect,
        cursor: Pos2,
        box_pick: bool,
    ) {
        let origin = self
            .loaded
            .as_ref()
            .map_or([0.0; 3], |loaded| loaded.summary.origin_mm);
        let Some((details, revision)) = self
            .point_selection_details()
            .zip(self.props.head_stamp().cloned())
        else {
            self.edit_note = Some(Err(
                "Wait for the selected parts' properties to load.".into()
            ));
            return;
        };
        let mut by_part = BTreeMap::<String, BTreeSet<usize>>::new();
        let mut nearest = None;
        for part in details {
            for (index, point) in world_points(part).into_iter().enumerate() {
                let Some(pos) = project(&point, origin, view, rect).filter(|p| rect.contains(*p))
                else {
                    continue;
                };
                if box_pick {
                    if area.contains(pos) {
                        by_part.entry(part.id.clone()).or_default().insert(index);
                    }
                } else {
                    let distance = pos.distance(cursor);
                    if distance <= 8.0
                        && nearest.as_ref().is_none_or(|(best, _, _)| distance < *best)
                    {
                        nearest = Some((distance, part.id.clone(), index));
                    }
                }
            }
        }
        if !box_pick {
            let Some((_, id, index)) = nearest else {
                return;
            };
            if let Some(previous) = self
                .point_selection
                .selected
                .take()
                .filter(|s| s.revision == revision)
            {
                by_part = previous.by_part;
            }
            let part = by_part.entry(id.clone()).or_default();
            if !part.remove(&index) {
                part.insert(index);
            }
            if part.is_empty() {
                by_part.remove(&id);
            }
        }
        let count: usize = by_part.values().map(BTreeSet::len).sum();
        self.clear_contour_corner();
        self.editor.clear_axis_point();
        self.point_selection.selected =
            (count != 0).then_some(SelectedPoints { revision, by_part });
        self.reset_selected_corner_properties();
        self.edit_note = Some(Ok(format!("{count} points selected. Ctrl+M moves them.")));
    }

    pub(super) fn arm_selected_points_move(&mut self) -> bool {
        let Some(points) = self.point_selection.selected.clone() else {
            return false;
        };
        if !self.point_selection_available()
            || self.props.head_stamp() != Some(&points.revision)
            || self.point_selection_details().is_none()
        {
            self.clear_point_selection();
            self.edit_note = Some(Err("The selected points changed. Select them again.".into()));
            return true;
        }
        self.clear_contour_corner();
        self.editor.clear_axis_point();
        self.distance_input.clear();
        self.distance_aim = None;
        self.ctrl_reference = None;
        self.two_point = Some(TwoPoint {
            kind: EditKind::Move,
            from: None,
            endpoint: None,
            points: Some(points),
            turn: super::turn_panel::Mode::Points,
        });
        self.edit_note = Some(Ok(
            "Move points: pick the origin and destination, or type an axis offset.".into(),
        ));
        true
    }

    pub(super) fn selected_points_reference(&self) -> Option<[f64; 3]> {
        let selection = self.two_point.as_ref()?.points.as_ref()?;
        let (id, indices) = selection.by_part.first_key_value()?;
        let part = self
            .point_selection_details()?
            .iter()
            .find(|part| part.id == *id)?;
        world_points(part).get(*indices.first()?).copied()
    }

    pub(super) fn commit_selected_points_move(
        &mut self,
        selection: &SelectedPoints,
        from: [f64; 3],
        to: [f64; 3],
    ) {
        let [x, y, z] = from;
        let [tx, ty, tz] = to;
        let delta = [tx - x, ty - y, tz - z];
        if delta.iter().all(|v| v.abs() <= 1e-9) {
            return;
        }
        let result = (|| {
            let details = self
                .point_selection_details()
                .filter(|_| self.props.head_stamp() == Some(&selection.revision))
                .ok_or("The model changed. Select the points again.")?;
            selection
                .by_part
                .iter()
                .map(|(id, indices)| {
                    let part = details
                        .iter()
                        .find(|part| part.id == *id)
                        .ok_or("The selected parts changed. Select the points again.")?;
                    let properties = point_patch(part, indices, delta)?;
                    let id = ElementId::parse(id).map_err(|error| error.to_string())?;
                    Ok(PropertyChange::Part(Box::new(UpdatePart {
                        store: self.source.store.clone(),
                        id,
                        actor: self.source.actor.clone(),
                        properties,
                    })))
                })
                .collect::<Result<Vec<_>, String>>()
        })();
        match result {
            Ok(commands) => {
                let count: usize = selection.by_part.values().map(BTreeSet::len).sum();
                self.spawn_selection_move(
                    selection.revision.manifest_digest.clone(),
                    commands,
                    format!("Moved {count} points."),
                );
                self.clear_point_selection();
            }
            Err(error) => self.edit_note = Some(Err(error)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alt_box_opens_shared_corner_properties_and_applies_to_four_vertices() {
        let mut app = crate::app::tests::headless().expect("a graphics adapter is required");
        let store = app
            .source
            .config_dir
            .as_ref()
            .unwrap()
            .join("corner-selection-store");
        std::fs::create_dir(&store).unwrap();
        let cli = crate::app::tests::workspace_cli();
        app.source.store = store.clone();
        let created = std::process::Command::new(&cli)
            .args([
                "create-plate",
                "--contour",
                "0,0;1000,0;1000,1000;500,1600;0,1000",
                "--thickness",
                "10",
                "--corners",
                "0=chamfer:30@2,-1;3=round:25",
                "--store",
            ])
            .arg(&store)
            .output()
            .unwrap();
        assert!(
            created.status.success(),
            "{}",
            String::from_utf8_lossy(&created.stdout)
        );
        let reply = crate::tools::decode(&created.stdout).unwrap();
        let id = crate::tools::text(reply.get("plate").unwrap(), "element_id").unwrap();
        app.editor.select_id(id.clone());
        app.reload();
        app.refresh_selection();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while app.point_selection_details().is_none() && std::time::Instant::now() < deadline {
            app.poll_reload();
            app.poll_select();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let details = app.point_selection_details().unwrap().first().unwrap();
        let before = details.revision.clone();
        let origin = app.view_origin();
        let plane = beamcraft_engine::work_plane::WorkPlane::parallel("xy", 0.0).unwrap();
        let view = crate::camera::Camera::aligned_to(plane, origin, 4200.0, 4200.0)
            .unwrap()
            .view(1.0)
            .unwrap();
        let pane = Rect::from_min_size(Pos2::ZERO, Vec2::splat(750.0));
        let expected = BTreeSet::from([0, 1, 2, 4]);
        let bounds = world_points(details)
            .iter()
            .enumerate()
            .filter(|(index, _)| expected.contains(index))
            .map(|(_, point)| project(point, origin, &view, pane).unwrap())
            .fold(Rect::NOTHING, |bounds, point| {
                bounds.union(Rect::from_pos(point))
            })
            .expand(5.0);
        let ctx = egui::Context::default();
        super::super::inter(&ctx);
        let frame = |app: &mut App, events| {
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(pane),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let response = ui.allocate_rect(pane, egui::Sense::click_and_drag());
                    app.point_selection_input(ui, &response, &view);
                },
            )
            .drop_without_applying_deltas();
        };
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::ALT,
        };
        frame(&mut app, Vec::new());
        frame(
            &mut app,
            vec![
                egui::Event::ModifiersChanged(egui::Modifiers::ALT),
                egui::Event::PointerMoved(bounds.min),
                button(bounds.min, true),
            ],
        );
        frame(&mut app, vec![egui::Event::PointerMoved(bounds.max)]);
        frame(&mut app, vec![button(bounds.max, false)]);
        let selection = app.point_selection.selected.as_ref().unwrap();
        assert_eq!(selection.by_part.get(&id), Some(&expected));
        assert!(app.has_selected_corner_properties());
        assert!(!app.selected_corner_properties_changed());

        let panel_ctx = egui::Context::default();
        super::super::inter(&panel_ctx);
        let panel = |app: &mut App, events| {
            panel_ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(pane),
                    events,
                    ..Default::default()
                },
                |ui| {
                    app.inspector(ui);
                },
            )
        };
        let output = panel(&mut app, Vec::new());
        let labels: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some(text.galley.text()),
                _ => None,
            })
            .collect();
        for label in [
            "4 plate corners selected",
            "Corner treatment",
            "Mixed",
            "Apply",
            "Reset",
        ] {
            assert!(labels.contains(&label), "missing {label} in {labels:?}");
        }
        output.drop_without_applying_deltas();

        let round = |radius_mm| CornerForm::new(Some(Some(CornerTreatment::Round { radius_mm })));
        app.point_selection.corner_form = Some(round(10_000.0));
        app.apply_selected_corner_properties();
        let wait = |app: &mut App| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
            while app.props_job.is_some() && std::time::Instant::now() < deadline {
                app.poll_props();
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert!(app.props_job.is_none());
        };
        wait(&mut app);
        assert!(
            matches!(app.props_note, Some(Err(_))),
            "{:?}",
            app.props_note
        );
        let inspect = || {
            crate::command::element_details(&crate::command::model_worker().unwrap(), &store, &id)
                .unwrap()
        };
        assert_eq!(inspect().revision, before);

        app.point_selection.corner_form = Some(round(50.0));
        let output = panel(&mut app, Vec::new());
        let apply = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.text() == "Apply" => {
                    Some(text.visual_bounding_rect().center())
                }
                _ => None,
            })
            .unwrap();
        output.drop_without_applying_deltas();
        let click = |pressed| egui::Event::PointerButton {
            pos: apply,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        panel(
            &mut app,
            vec![egui::Event::PointerMoved(apply), click(true)],
        )
        .drop_without_applying_deltas();
        panel(&mut app, vec![click(false)]).drop_without_applying_deltas();
        assert!(app.props_job.is_some());
        wait(&mut app);
        assert!(
            matches!(&app.props_note, Some(Ok(note)) if note == "Updated 4 plate corners."),
            "{:?}",
            app.props_note
        );
        let after = inspect();
        assert_eq!(after.revision.sequence, before.sequence + 1);
        assert_eq!(
            app.point_selection.selected.as_ref().unwrap().revision,
            after.revision
        );
        let contour = after.contour.unwrap();
        for vertex in expected {
            let offsets = if vertex == 0 { [2.0, -1.0] } else { [0.0; 2] };
            assert_eq!(
                contour.corner_of(vertex).unwrap().components(),
                (
                    steel::model::command::CornerStyle::Round,
                    [50.0, 0.0],
                    offsets
                )
            );
        }
        assert_eq!(
            contour.corner_of(3),
            Some(CornerTreatment::Round { radius_mm: 25.0 })
        );

        let wait_for_selection = |app: &mut App| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
            while (app.point_selection_details().is_none() || app.select_job.is_some())
                && std::time::Instant::now() < deadline
            {
                app.poll_reload();
                app.poll_select();
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        };
        wait_for_selection(&mut app);
        app.point_selection.corner_form = Some(CornerForm::new(Some(None)));
        app.apply_selected_corner_properties();
        wait(&mut app);
        let cleared = inspect();
        let sharp = cleared.contour.unwrap();
        assert_eq!(sharp.points, contour.points);
        assert_eq!(sharp.corners.len(), 1);
        assert_eq!(sharp.corner_of(3), contour.corner_of(3));

        wait_for_selection(&mut app);
        app.set_bench(Bench::Delete);
        assert_eq!(
            app.bench,
            Bench::Select,
            "several selected points cannot delete the part"
        );
        app.point_selection.selected = Some(SelectedPoints {
            revision: cleared.revision,
            by_part: BTreeMap::from([(id.clone(), BTreeSet::from([3]))]),
        });
        app.set_bench(Bench::Delete);
        assert_eq!(app.bench, Bench::Select);
        assert!(app.contour.running() && app.edit_job.is_none());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while app.contour.running() && std::time::Instant::now() < deadline {
            app.poll_contour();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(!app.has_selected_points());
        let edited = inspect().contour.unwrap();
        let mut expected = contour.points;
        expected.remove(3);
        assert_eq!(edited.points, expected);
        assert!(edited.corners.is_empty());
    }

    #[test]
    fn a_plate_point_batch_preserves_unselected_vertices_and_corner_treatments() {
        let mut app = crate::app::tests::headless().expect("a graphics adapter is required");
        let mut contour = crate::edit::PlateContour {
            points: vec![
                [0., 0., 0.],
                [400., 0., 0.],
                [400., 300., 0.],
                [0., 300., 0.],
            ],
            corners: vec![steel::model::command::PlateCorner {
                vertex: 2,
                treatment: steel::model::command::CornerTreatment::Round { radius_mm: 25. },
            }],
            translation_mm: [10., 20., 4000.],
            orientation_xyzw: [0., 0., 0., 1.],
        };
        crate::app::tests::select_plate_for_grip_test(&mut app, contour.clone());
        let details = app.props.details().unwrap();
        let points = BTreeSet::from([2, 3]);
        let patch = point_patch(details, &points, [0., 500., 0.]).unwrap();
        assert_eq!(
            patch.contour_points_mm,
            Some(vec![
                [0., 0., 0.],
                [400., 0., 0.],
                [400., 800., 0.],
                [0., 800., 0.]
            ])
        );
        assert!(point_patch(details, &points, [0., 0., 500.]).is_err());
        contour.points.get_mut(2).unwrap()[1] = 800.;
        contour.points.get_mut(3).unwrap()[1] = 800.;
        steel::engine::corners::treated_outline(&contour.points, &contour.corners).unwrap();
    }

    #[test]
    fn ctrl_m_translates_full_part_selections_and_full_grip_selections_in_one_revision() {
        let mut app = crate::app::tests::headless().expect("a graphics adapter is required");
        let store = app
            .source
            .config_dir
            .as_ref()
            .unwrap()
            .join("mixed-move-store");
        std::fs::create_dir(&store).unwrap();
        let cli = crate::app::tests::workspace_cli();
        app.source.store = store.clone();
        let run = |args: &[&str]| {
            let output = std::process::Command::new(&cli)
                .args(args)
                .arg("--store")
                .arg(&store)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stdout)
            );
            crate::tools::decode(&output.stdout).unwrap()
        };
        let profile = run(&["define-profile", "--width", "100", "--height", "100"]);
        let digest = crate::tools::text(profile.get("definition").unwrap(), "digest").unwrap();
        let member = |kind, start, end| {
            let created = run(&[
                "create-member",
                "--kind",
                kind,
                "--start",
                start,
                "--end",
                end,
                "--profile-digest",
                &digest,
            ]);
            crate::tools::text(created.get("member").unwrap(), "element_id").unwrap()
        };
        let column = member("column", "0,0,0", "0,0,2000");
        let beam = member("beam", "500,0,1000", "1700,0,1000");
        let created = run(&[
            "create-plate",
            "--width",
            "350",
            "--length",
            "250",
            "--thickness",
            "10",
            "--translation",
            "2000,0,0",
        ]);
        let plate = crate::tools::text(created.get("plate").unwrap(), "element_id").unwrap();
        let second_column = member("column", "2800,0,0", "2800,0,2400");
        let second_beam = member("beam", "2900,0,1200", "3700,0,1200");
        let ids = [column, beam, plate, second_column, second_beam];
        let inspect = || {
            ids.iter()
                .map(|id| {
                    crate::command::element_details(
                        &crate::command::model_worker().unwrap(),
                        &store,
                        id,
                    )
                    .unwrap()
                })
                .collect::<Vec<_>>()
        };
        let mut before = inspect();
        for (parts, use_grips) in [
            (&ids[..1], true),
            (&ids[..1], false),
            (&ids[1..2], true),
            (&ids[..], true),
            (&ids[..2], false),
            (&ids[..], false),
        ] {
            app.reset_part_properties();
            app.edit_note = None;
            app.props_note = None;
            app.selected_many = parts.to_vec();
            app.editor.select_id(parts.last().unwrap().clone());
            app.reload();
            app.refresh_selection();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
            while app.point_selection_details().is_none() && std::time::Instant::now() < deadline {
                app.poll_reload();
                app.poll_select();
                app.poll_part_properties();
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            let current = app.point_selection_details().unwrap();
            if use_grips {
                let pane = Rect::from_min_size(Pos2::ZERO, Vec2::splat(700.0));
                let plane = beamcraft_engine::work_plane::WorkPlane::parallel("xz", 0.0).unwrap();
                let view =
                    crate::camera::Camera::aligned_to(plane, app.view_origin(), 10_000.0, 10_000.0)
                        .unwrap()
                        .view(1.0)
                        .unwrap();
                let expected: usize = current.iter().map(|part| world_points(part).len()).sum();
                app.pick_part_points(pane, &view, pane.shrink(1.0), pane.center(), true);
                let selected = app.point_selection.selected.as_ref().unwrap();
                assert_eq!(selected.by_part.len(), parts.len());
                assert_eq!(
                    selected.by_part.values().map(BTreeSet::len).sum::<usize>(),
                    expected
                );
            }
            egui::Context::default()
                .run_ui(
                    egui::RawInput {
                        events: vec![egui::Event::Key {
                            key: egui::Key::M,
                            physical_key: None,
                            pressed: true,
                            repeat: false,
                            modifiers: egui::Modifiers::COMMAND,
                        }],
                        ..Default::default()
                    },
                    |ui| app.selection_shortcuts(ui.ctx()),
                )
                .drop_without_applying_deltas();
            assert_eq!(app.two_point.as_ref().unwrap().points.is_some(), use_grips);
            app.accept_two_point([0.0; 3]);
            let delta = [100.0, 0.0, 150.0];
            app.accept_two_point(delta);
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
            while (app.props_job.is_some() || app.edit_job.is_some())
                && std::time::Instant::now() < deadline
            {
                app.poll_props();
                app.poll_edit();
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert!(
                app.props_job.is_none()
                    && app.edit_job.is_none()
                    && (matches!(app.props_note, Some(Ok(_)))
                        || matches!(app.edit_note, Some(Ok(_)))),
                "{:?} {:?}",
                app.props_note,
                app.edit_note
            );
            let after = inspect();
            for (old, new) in before.iter().zip(&after) {
                let old_points = world_points(old);
                let expected = if parts.contains(&old.id) {
                    old_points
                        .into_iter()
                        .map(|point| add(point, delta))
                        .collect()
                } else {
                    old_points
                };
                assert_eq!(world_points(new), expected, "{}", old.kind);
                assert_eq!(new.revision.sequence, old.revision.sequence + 1);
            }
            before = after;
        }
    }

    #[test]
    fn alt_box_and_ctrl_m_raise_only_the_upper_points_in_one_revision() {
        let mut app = crate::app::tests::headless().expect("a graphics adapter is required");
        let store = app
            .source
            .config_dir
            .as_ref()
            .unwrap()
            .join("point-selection-store");
        std::fs::create_dir(&store).unwrap();
        let cli = crate::app::tests::workspace_cli();
        app.source.store = store.clone();
        let run = |args: &[&str]| {
            let output = std::process::Command::new(&cli)
                .args(args)
                .arg("--store")
                .arg(&store)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stdout)
            );
            beamcraft_json::decode(&output.stdout, &beamcraft_json::Limits::DEFAULT).unwrap()
        };
        let profile = run(&["define-profile", "--width", "100", "--height", "100"]);
        let digest = profile
            .get("definition")
            .unwrap()
            .get("digest")
            .unwrap()
            .string()
            .unwrap();
        for (x, height) in [(0, 2400), (1000, 3000), (2000, 3800)] {
            run(&[
                "create-member",
                "--kind",
                "column",
                "--start",
                &format!("{x},0,0"),
                "--end",
                &format!("{x},0,{height}"),
                "--profile-digest",
                digest,
            ]);
        }
        let before = run(&["inspect-elements"]);
        let ids = before
            .get("members")
            .unwrap()
            .array()
            .unwrap()
            .iter()
            .map(|member| {
                member
                    .get("element_id")
                    .unwrap()
                    .string()
                    .unwrap()
                    .to_owned()
            })
            .collect::<Vec<_>>();
        app.selected_many = ids.clone();
        app.editor.select_id(ids.last().unwrap().clone());
        app.reload();
        app.refresh_selection();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while app.point_selection_details().is_none() && std::time::Instant::now() < deadline {
            app.poll_reload();
            app.poll_select();
            app.poll_part_properties();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let details = app.point_selection_details().unwrap();
        let revision = details.first().unwrap().revision.sequence;
        let origin = app.view_origin();
        let elevation = beamcraft_engine::work_plane::WorkPlane::parallel("xz", 0.0).unwrap();
        let camera =
            crate::camera::Camera::aligned_to(elevation, origin, 12000.0, 10000.0).unwrap();
        let view = camera.view(1.0).unwrap();
        let pane = Rect::from_min_size(Pos2::ZERO, Vec2::splat(700.0));
        let bounds = details
            .iter()
            .filter_map(|part| part.member_axis())
            .fold(Rect::NOTHING, |bounds, axis| {
                bounds.union(Rect::from_min_max(
                    project(&axis.world(AxisEnd::End), origin, &view, pane).unwrap(),
                    project(&axis.world(AxisEnd::End), origin, &view, pane).unwrap(),
                ))
            })
            .expand(5.0);
        let ctx = egui::Context::default();
        let frame = |app: &mut App, events| {
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(pane),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let response = ui.allocate_rect(pane, egui::Sense::click_and_drag());
                    app.point_selection_input(ui, &response, &view);
                },
            )
            .drop_without_applying_deltas();
        };
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::ALT,
        };
        frame(&mut app, Vec::new());
        frame(
            &mut app,
            vec![
                egui::Event::ModifiersChanged(egui::Modifiers::ALT),
                egui::Event::PointerMoved(bounds.min),
                button(bounds.min, true),
            ],
        );
        frame(&mut app, vec![egui::Event::PointerMoved(bounds.max)]);
        frame(&mut app, vec![button(bounds.max, false)]);
        let picked = app.point_selection.selected.as_ref().unwrap();
        assert_eq!(picked.by_part.len(), 3);
        assert!(
            picked
                .by_part
                .values()
                .all(|points| *points == BTreeSet::from([1]))
        );
        app.views.active_pane_mut().unwrap().camera = camera;
        let key = |key, modifiers| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        let keyboard = egui::Context::default();
        keyboard
            .run_ui(
                egui::RawInput {
                    events: vec![key(egui::Key::M, egui::Modifiers::COMMAND)],
                    ..Default::default()
                },
                |ui| app.selection_shortcuts(ui.ctx()),
            )
            .drop_without_applying_deltas();
        keyboard
            .run_ui(
                egui::RawInput {
                    events: vec![
                        egui::Event::Text("Z+500".into()),
                        key(egui::Key::Enter, egui::Modifiers::NONE),
                    ],
                    ..Default::default()
                },
                |ui| app.construction_keyboard(ui.ctx()),
            )
            .drop_without_applying_deltas();
        assert!(
            app.props_job.is_some(),
            "{:?} {:?}",
            app.edit_note,
            app.tool_note
        );
        let moved = app
            .props_job
            .as_ref()
            .unwrap()
            .recv_timeout(std::time::Duration::from_secs(20))
            .unwrap()
            .unwrap();
        assert!(
            matches!(moved, super::super::PropertyOutcome::SelectionMoved(note) if note == "Moved 3 points.")
        );
        for id in ids {
            let part = before
                .get("members")
                .unwrap()
                .array()
                .unwrap()
                .iter()
                .find(|part| part.get("element_id").unwrap().string().unwrap() == id)
                .unwrap();
            let axis = part.get("axis_points_mm").unwrap().array().unwrap();
            let height = axis
                .get(1)
                .unwrap()
                .array()
                .unwrap()
                .get(2)
                .unwrap()
                .float()
                .unwrap();
            let updated = crate::command::element_details(
                &crate::command::model_worker().unwrap(),
                &store,
                &id,
            )
            .unwrap();
            let member_axis = updated.member_axis().unwrap();
            assert_eq!(member_axis.world(AxisEnd::Start)[2], 0.0);
            assert_eq!(member_axis.world(AxisEnd::End)[2], height + 500.0);
            assert_eq!(updated.revision.sequence, revision + 1);
        }
    }
}

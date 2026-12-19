// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Browse project fasteners without changing the placement form until selection.

use super::{
    App,
    bolt_panel::{Holes, standard_name},
    workbench::Bench,
};
use beamcraft_commands::worker::CatalogueFastener;
use std::collections::BTreeSet;
use steel::model::fastener::FastenerSpec;

#[derive(Default)]
pub(super) struct State {
    pub(super) open: bool,
    query: String,
    standard: Option<String>,
    library: Option<String>,
    selected: String,
    length: Option<f64>,
}

impl State {
    fn rows<'a>(&self, entries: &'a [CatalogueFastener]) -> Vec<&'a CatalogueFastener> {
        let query = self.query.to_lowercase();
        let mut rows: Vec<_> = entries
            .iter()
            .filter(|entry| {
                if self
                    .standard
                    .as_ref()
                    .is_some_and(|s| s != &standard_name(entry))
                    || self
                        .library
                        .as_ref()
                        .is_some_and(|id| id != &entry.library_id)
                {
                    return false;
                }
                let text = format!(
                    "{} {} {} {} {}",
                    entry.designation,
                    standard_name(entry),
                    entry.grade.as_deref().unwrap_or_default(),
                    entry.nominal_diameter_mm,
                    entry.library_id
                )
                .to_lowercase();
                query.split_whitespace().all(|word| text.contains(word))
            })
            .collect();
        rows.sort_by(|a, b| {
            a.standard
                .cmp(&b.standard)
                .then_with(|| a.nominal_diameter_mm.total_cmp(&b.nominal_diameter_mm))
                .then_with(|| a.designation.cmp(&b.designation))
        });
        rows
    }
}

impl App {
    pub(super) fn open_bolt_catalog(&mut self) {
        self.bolt_catalog = State {
            open: true,
            selected: self.bolt.designation.clone(),
            ..Default::default()
        };
        if self.bolt.catalogue_job.is_none()
            && self.bolt.catalogue_for.as_ref() != Some(&self.source.store)
        {
            self.start_catalogue_load();
        }
    }

    pub(super) fn select_catalog_bolt(&mut self, name: &str) {
        if self.source.read_only()
            || self.other_command_running()
            || self.bolt.catalogue_for.as_ref() != Some(&self.source.store)
            || self.bolt.catalogue_job.is_some()
        {
            return;
        }
        let Some(entry) = self.bolt.catalogue.iter().find(|e| e.designation == name) else {
            return;
        };
        let Some(definition) = entry.definition.clone() else {
            return;
        };
        let standard = standard_name(entry);
        let editing = self.bench == Bench::Select
            && self.selection_ids().len() == 1
            && self
                .bolt
                .edit_target
                .as_deref()
                .is_some_and(|id| self.props.selected() == Some(id));
        if !editing && self.bench != Bench::Bolt {
            self.bolt.hole_only_tool = false;
            self.set_bench(Bench::Bolt);
        }
        if self.bolt.holes == Holes::Only {
            self.change_bolt_mode(Holes::Generate);
        }
        self.bolt.library.clear();
        self.bolt.standard = standard;
        self.bolt.designation = name.to_owned();
        self.bolt.fastener_touched = true;
        self.bolt.spec_job = None;
        self.bolt.spec_for = Some((String::new(), name.to_owned()));
        self.bolt.spec = Some(definition);
        self.bolt_catalog.open = false;
    }

    pub(super) fn show_bolt_catalog(&mut self, ctx: &egui::Context) {
        if !self.bolt_catalog.open {
            return;
        }
        if ctx.embed_viewports() {
            let mut open = true;
            crate::kit::tool_window("Bolt Catalogue", &mut open, ctx)
                .default_size([840., 550.])
                .min_size([600., 390.])
                .collapsible(false)
                .show(ctx, |ui| self.bolt_catalog_contents(ui));
            self.bolt_catalog.open &= open;
            return;
        }
        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of("bolt-catalogue"),
            egui::ViewportBuilder::default()
                .with_title("Bolt Catalogue")
                .with_inner_size([840., 550.])
                .with_min_inner_size([600., 390.]),
            |ui, _| {
                if ui.input(|i| i.viewport().close_requested()) {
                    self.bolt_catalog.open = false;
                    return;
                }
                egui::CentralPanel::default().show(ui, |ui| self.bolt_catalog_contents(ui));
            },
        );
    }

    fn bolt_catalog_contents(&mut self, ui: &mut egui::Ui) {
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            self.bolt_catalog.open = false;
            return;
        }
        if self.bolt.catalogue_job.is_some() {
            ui.spinner();
            ui.label("Loading project fasteners…");
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(75));
            return;
        }
        let entries = &self.bolt.catalogue;
        if entries.is_empty() || self.bolt.catalogue_for.as_ref() != Some(&self.source.store) {
            ui.label(match &self.bolt.note {
                Some(Err(e)) => e.as_str(),
                _ => "No bolts found in this project.",
            });
            if ui.button("Retry").clicked() {
                self.start_catalogue_load();
            }
            return;
        }
        let enabled = !self.other_command_running() && !self.source.read_only();
        let state = &mut self.bolt_catalog;
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut state.query)
                    .hint_text("Search size, grade, name…")
                    .char_limit(128)
                    .desired_width(190.),
            );
            filter(
                ui,
                "All standards",
                &mut state.standard,
                entries.iter().map(standard_name).collect(),
            );
            filter(
                ui,
                "All libraries",
                &mut state.library,
                entries.iter().map(|e| e.library_id.clone()).collect(),
            );
            if ui.button("Clear").clicked() {
                state.query.clear();
                state.standard = None;
                state.library = None;
            }
        });
        ui.separator();
        let rows = state.rows(entries);
        if !rows.iter().any(|e| e.designation == state.selected) {
            state.selected = rows
                .first()
                .map(|e| e.designation.clone())
                .unwrap_or_default();
            state.length = None;
        }
        let mut apply = false;
        egui::Panel::bottom("bolt-catalog-actions").show(ui, |ui| {
            ui.horizontal(|ui| {
                apply = crate::theme::button(
                    ui,
                    crate::theme::Kind::Primary,
                    "Select bolt",
                    enabled && !rows.is_empty(),
                )
                .clicked();
                if ui.button("Close").clicked() {
                    state.open = false;
                }
                ui.label(format!("{} of {} fasteners", rows.len(), entries.len()));
            });
        });
        ui.columns(2, |columns| {
            let [left, right] = columns else { return };
            egui::ScrollArea::vertical()
                .id_salt("bolt-list")
                .show(left, |ui| {
                    if rows.is_empty() {
                        ui.label("No matching fasteners.");
                    }
                    let mut last = None;
                    for entry in &rows {
                        let standard = standard_name(entry);
                        if last.as_ref() != Some(&standard) {
                            ui.add_space(5.);
                            ui.strong(&standard);
                            last = Some(standard);
                        }
                        let response = ui.selectable_label(
                            state.selected == entry.designation,
                            format!(
                                "Ø {} mm   ·   {}   ·   {}",
                                entry.nominal_diameter_mm,
                                entry.grade.as_deref().unwrap_or("—"),
                                entry.designation
                            ),
                        );
                        if response.clicked() || response.double_clicked() {
                            state.selected = entry.designation.clone();
                            state.length = None;
                            apply |= response.double_clicked();
                        }
                    }
                });
            egui::ScrollArea::vertical()
                .id_salt("bolt-detail")
                .show(right, |ui| {
                    if let Some(entry) = rows.iter().find(|e| e.designation == state.selected) {
                        ui.heading(&entry.designation);
                        ui.weak(&entry.library_id);
                        if let Some(def) = &entry.definition {
                            details(ui, &def.spec, &mut state.length);
                        } else {
                            ui.label("Definition unavailable.");
                        }
                    }
                });
        });
        if apply && enabled {
            let name = state.selected.clone();
            self.select_catalog_bolt(&name);
        }
    }
}

fn filter(ui: &mut egui::Ui, label: &str, current: &mut Option<String>, choices: BTreeSet<String>) {
    egui::ComboBox::from_id_salt(label)
        .width(145.)
        .truncate()
        .selected_text(current.as_deref().unwrap_or(label))
        .show_ui(ui, |ui| {
            ui.selectable_value(current, None, label);
            for choice in choices {
                ui.selectable_value(current, Some(choice.clone()), choice);
            }
        });
}

fn details(ui: &mut egui::Ui, s: &FastenerSpec, length: &mut Option<f64>) {
    let Some(first) = s.lengths_mm.first().copied() else {
        return;
    };
    let l = length.get_or_insert(first);
    sketch(ui, s, *l);
    ui.horizontal_wrapped(|ui| {
        ui.label("Preview length (mm)");
        egui::ComboBox::from_id_salt("bolt-length")
            .selected_text(l.to_string())
            .show_ui(ui, |ui| {
                for value in &s.lengths_mm {
                    ui.selectable_value(l, *value, value.to_string());
                }
            });
    });
    ui.weak("Placement selects the length from the grip.");
    ui.separator();
    egui::Grid::new("bolt-dimensions")
        .striped(true)
        .show(ui, |ui| {
            let mut row = |key: &str, value: String| {
                ui.label(key);
                ui.label(value);
                ui.end_row();
            };
            row("Standard", s.standard.clone().unwrap_or_else(|| "—".into()));
            row("Grade", s.grade.clone().unwrap_or_else(|| "—".into()));
            row("Diameter", format!("{} mm", s.nominal_diameter_mm));
            row(
                "Head · flats × height",
                format!("{} × {} mm", s.head_across_flats_mm, s.head_height_mm),
            );
            if let (Some(w), Some(h)) = (s.nut_across_flats_mm, s.nut_height_mm) {
                row("Nut · flats × height", format!("{w} × {h} mm"));
            }
            if let Some(w) = &s.washer {
                row(
                    "Washer · OD × ID × t",
                    format!(
                        "{} × {} × {} mm",
                        w.outer_diameter_mm, w.inner_diameter_mm, w.thickness_mm
                    ),
                );
                row(
                    "Default washers",
                    match (s.washer_under_head, s.washer_under_nut) {
                        (true, true) => "Head and nut",
                        (true, false) => "Head",
                        (false, true) => "Nut",
                        _ => "None",
                    }
                    .into(),
                );
            }
            row("Hole clearance", format!("{} mm", s.hole_clearance_mm));
            row("Protrusion", format!("{} mm", s.thread_protrusion_mm));
            if let Some(mass) = s.mass_each_kg {
                row("Mass", format!("{mass} kg"));
            }
        });
}

/// Side elevation using the library's default washer positions.
fn sketch(ui: &mut egui::Ui, s: &FastenerSpec, length: f64) {
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 142.), egui::Sense::hover());
    let width = s.head_height_mm + length;
    let height = s
        .head_across_flats_mm
        .max(s.nut_across_flats_mm.unwrap_or_default())
        .max(s.washer.as_ref().map_or(0., |w| w.outer_diameter_mm));
    let scale = ((rect.width() - 24.).max(1.) as f64 / width).min(104. / height);
    let origin = rect.center() - egui::vec2(((length - s.head_height_mm) * scale * 0.5) as f32, 0.);
    let painter = ui.painter_at(rect);
    let ink = ui.visuals().text_color();
    let accent = ui.visuals().selection.bg_fill;
    let block = |x: f64, w: f64, h: f64, color| {
        let r = egui::Rect::from_center_size(
            origin + egui::vec2(((x + w * 0.5) * scale) as f32, 0.),
            egui::vec2((w * scale) as f32, (h * scale) as f32),
        );
        painter.rect(
            r,
            1.,
            color,
            egui::Stroke::new(1., ink),
            egui::StrokeKind::Inside,
        );
    };
    block(0., length, s.nominal_diameter_mm, ink.gamma_multiply(0.2));
    block(
        -s.head_height_mm,
        s.head_height_mm,
        s.head_across_flats_mm,
        accent,
    );
    let nut_end = length - s.thread_protrusion_mm;
    if let (Some(w), Some(h)) = (s.nut_across_flats_mm, s.nut_height_mm) {
        block(nut_end - h, h, w, accent);
    }
    if let Some(w) = &s.washer {
        if s.washer_under_head {
            block(0., w.thickness_mm, w.outer_diameter_mm, ink);
        }
        if s.washer_under_nut
            && let Some(h) = s.nut_height_mm
        {
            block(
                nut_end - h - w.thickness_mm,
                w.thickness_mm,
                w.outer_diameter_mm,
                ink,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_intersect_and_sizes_sort_numerically() {
        let entry = |d: u32, source: &str| CatalogueFastener {
            designation: format!("M{d}"),
            standard: Some("Example".into()),
            grade: Some("8.8".into()),
            nominal_diameter_mm: d.into(),
            digest: None,
            library_id: source.into(),
            definition: None,
        };
        let entries = [entry(20, "local"), entry(12, "other"), entry(8, "local")];
        let mut state = State {
            query: "EXAMPLE 8.8".into(),
            library: Some("local".into()),
            ..Default::default()
        };
        assert_eq!(
            state
                .rows(&entries)
                .iter()
                .map(|e| e.designation.as_str())
                .collect::<Vec<_>>(),
            ["M8", "M20"]
        );
        state.query = "m20".into();
        assert_eq!(state.rows(&entries).len(), 1);
        state.standard = Some("Other".into());
        assert!(state.rows(&entries).is_empty());
    }
}

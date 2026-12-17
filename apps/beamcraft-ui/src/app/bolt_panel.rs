// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! The Bolt bench (V19): selects parts, a fastener and two points, previews the row on the
//! active plane, and applies the group and its holes in one verified revision.

use super::{App, PointText};
use crate::camera::View;
use crate::command;
use crate::edit::{Ray, pick_in};
use crate::tools::{MAX_TEXT, ToolError};
use beamcraft_commands::bolt::{BoltGroupView, GroupInput, PinnedFastener};
use beamcraft_commands::worker::{
    self, BoltEdit, CatalogueFastener, EditBoltGroup, LibraryFastener,
};
use beamcraft_engine::ViewSnapshot;
use beamcraft_host::control::Cancellation;
use beamcraft_model::command::Placement as PartPlacement;
use beamcraft_model::id::ElementId;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use steel::engine::bolt::Bounds;
use steel::engine::bolt::GeneratedHole;
use steel::model::command::BoltSpacing;
use steel::model::fastener::HoleMode;

/// The longest library path the form accepts.
/// The most parts one group can pick from the bench (the engine admits up to 1024).
const MAX_PICKED_PARTS: usize = 64;
const MAX_PATH: usize = 4096;

/// The most candidate holes the preview decides: past this many fasteners times parts the
/// drawing is noise, and the commit's own caps still govern the real group.
const MAX_PREVIEW_HOLES: usize = 4096;

/// The source of the bolt group's holes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Holes {
    /// One group-owned hole record per crossing fastener on every connected plate.
    #[default]
    Generate,
    /// The group stores no holes.
    Quiet,
}

impl Holes {
    /// The form label.
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Generate => "Generate holes",
            Self::Quiet => "No holes",
        }
    }
}

/// Which spacing pattern the form sends, as the command spells it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Spacing {
    /// An explicit list of gaps between neighbouring fasteners.
    #[default]
    List,
    /// One pitch repeated `count - 1` times.
    Pitch,
    /// The gap from the row's end, back-computed over `count` fasteners.
    OffsetEnd,
}

impl Spacing {
    /// The form label.
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::List => "Bolt dist X",
            Self::Pitch => "Pitch",
            Self::OffsetEnd => "Offset end",
        }
    }
}

/// The Bolt bench's state between frames; everything else is on [`App`].
pub(crate) struct Panel {
    /// The picked parts, main first (`--parts`); create needs two, edit keeps the stored ones.
    pub(crate) parts: Vec<String>,
    /// Part picking is finished (middle click, or a loaded group): the next clicks pick points.
    pub(crate) parts_done: bool,
    /// The project's bolt catalogue: its environment's fastener libraries, the firm's and the
    /// built-in default bolts.
    pub(crate) catalogue: Vec<CatalogueFastener>,
    /// The catalogue listing in flight.
    pub(super) catalogue_job: Option<Receiver<Result<Vec<CatalogueFastener>, ToolError>>>,
    /// The project the catalogue was listed for.
    pub(crate) catalogue_for: Option<PathBuf>,
    /// The standard whose sizes the diameter choice lists.
    pub(crate) standard: String,
    /// The definition digest the loaded group pins.
    pub(crate) pinned_digest: Option<String>,
    /// The catalogue designation of the pinned definition, once the catalogue names it.
    pub(crate) pinned_designation: Option<String>,
    /// The user changed the standard or the diameter of a loaded group: the edit repins.
    pub(crate) fastener_touched: bool,
    /// The group and the listing revision the properties form was filled from.
    pub(crate) form_for: Option<(String, Option<crate::props::RevisionStamp>)>,
    /// The outline of the picked parts, cached by the parts and the snapshot token.
    pub(crate) highlight: (String, Vec<[[f64; 3]; 2]>),
    /// The first point on the work plane: the first fastener's spot.
    pub(crate) point1: Option<[f64; 3]>,
    /// The second point on the work plane: the row runs from point 1 towards it.
    pub(crate) point2: Option<[f64; 3]>,
    /// The group's label (`--name`, required by the command).
    pub(crate) name: String,
    /// The fastener library file (`--fastener-library`), as typed.
    pub(crate) library: String,
    /// The chosen fastener (`--designation`).
    pub(crate) designation: String,
    /// The designations the last listing reported.
    pub(crate) entries: Vec<String>,
    /// The placed groups the last `bolts` listing reported.
    pub(crate) groups: Vec<BoltGroupView>,
    pub(super) groups_job: Option<Receiver<Result<GroupListing, ToolError>>>,
    groups_base: Option<crate::props::RevisionStamp>,
    multiple: Option<MultipleGroups>,
    /// The fetched definition of the form's designation, as the read-only `show-library`
    /// reported it: the digest it pins and the specification the preview draws from.
    pub(crate) spec: Option<PinnedFastener>,
    /// The library and designation the current `spec` answers; a form that names another pair
    /// has no preview yet.
    pub(crate) spec_for: Option<(String, String)>,
    pub(super) spec_job: Option<Receiver<Result<PinnedFastener, ToolError>>>,
    /// The group loaded for editing, as its stored identity; `None` builds a new group.
    pub(crate) edit_target: Option<String>,
    /// The plane normal of the loaded group, kept across the edit (`--plane-normal`); `None`
    /// follows the active work plane, `0,0,1` without one.
    pub(crate) normal: Option<[f64; 3]>,
    /// Whether the update follows a changed library entry (`--repin`).
    pub(crate) repin: bool,
    pub(super) commit_job: Option<Receiver<Result<(), ToolError>>>,
    /// `--washer-under-head`, sent explicitly.
    pub(crate) washer_head: bool,
    /// `--washer-under-nut`, sent explicitly.
    pub(crate) washer_nut: bool,
    /// The hole setting.
    pub(crate) holes: Holes,
    /// The hole clearance as typed; empty sends no `--hole-clearance`.
    pub(crate) clearance: String,
    /// `--on-plane` as typed.
    pub(crate) on_plane: String,
    /// `--rotation-deg` as typed.
    pub(crate) rotation: String,
    /// `--depth` as typed.
    pub(crate) depth: String,
    /// `--offset-start` as typed.
    pub(crate) offset_start: String,
    /// Which spacing pattern the form sends.
    pub(crate) spacing: Spacing,
    /// The `--spacings` list as typed (Bolt dist X).
    pub(crate) spacings: String,
    /// The `--row-spacings` list as typed (Bolt dist Y); empty or 0 is one row.
    pub(crate) row_spacings: String,
    /// The `--pitch` value as typed.
    pub(crate) pitch: String,
    /// The `--offset-end` value as typed.
    pub(crate) offset_end: String,
    /// The `--count` of the generators as typed.
    pub(crate) count: String,
    /// The last outcome, shown under the form.
    pub(crate) note: Option<Result<String, String>>,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            parts: Vec::new(),
            parts_done: false,
            catalogue: Vec::new(),
            catalogue_job: None,
            catalogue_for: None,
            standard: String::new(),
            pinned_digest: None,
            pinned_designation: None,
            fastener_touched: false,
            form_for: None,
            highlight: Default::default(),
            point1: None,
            point2: None,
            name: "Bolt group".into(),
            library: String::new(),
            designation: String::new(),
            entries: Vec::new(),
            groups: Vec::new(),
            groups_job: None,
            groups_base: None,
            multiple: None,
            spec: None,
            spec_for: None,
            spec_job: None,
            edit_target: None,
            normal: None,
            repin: false,
            commit_job: None,
            washer_head: true,
            washer_nut: true,
            holes: Holes::default(),
            clearance: String::new(),
            on_plane: "0".into(),
            rotation: "0".into(),
            depth: "0".into(),
            offset_start: "50".into(),
            spacing: Spacing::default(),
            spacings: "150".into(),
            row_spacings: String::new(),
            pitch: "150".into(),
            offset_end: "50".into(),
            count: "2".into(),
            note: None,
        }
    }
}

type GroupListing = (Vec<BoltGroupView>, Option<crate::props::RevisionStamp>);

struct MultipleGroups {
    ids: Vec<String>,
    base: crate::props::RevisionStamp,
    values: Vec<BoltProperty>,
    pattern: Option<Spacing>,
    pattern_edited: bool,
    spacings: String,
    pitch: String,
    end: String,
    count: String,
    repin: bool,
    library: String,
    designation: String,
}

struct BoltProperty {
    label: &'static str,
    flag: &'static str,
    read: fn(&BoltGroupView) -> String,
    choices: &'static [(&'static str, &'static str)],
    value: String,
    mixed: bool,
    edited: bool,
}

impl MultipleGroups {
    fn new(
        ids: Vec<String>,
        base: crate::props::RevisionStamp,
        groups: &[&BoltGroupView],
    ) -> Option<Self> {
        const SWITCH: &[(&str, &str)] = &[("true", "Yes"), ("false", "No")];
        const HOLES: &[(&str, &str)] = &[("generate", "Generate holes"), ("none", "No holes")];
        let [first, rest @ ..] = groups else {
            return None;
        };
        type Field = (
            &'static str,
            &'static str,
            fn(&BoltGroupView) -> String,
            &'static [(&'static str, &'static str)],
        );
        let fields: [Field; 9] = [
            ("Name", "--name", |row| row.name.clone(), &[]),
            (
                "Clearance, mm",
                "--hole-clearance",
                |row| row.spec.hole_clearance_mm.map_or_else(String::new, clean),
                &[],
            ),
            (
                "On plane, mm",
                "--on-plane",
                |row| clean(row.spec.on_plane_mm),
                &[],
            ),
            (
                "Rotation, °",
                "--rotation-deg",
                |row| clean(row.spec.rotation_rad.to_degrees()),
                &[],
            ),
            ("Depth, mm", "--depth", |row| clean(row.spec.depth_mm), &[]),
            (
                "Offset start, mm",
                "--offset-start",
                |row| clean(row.spec.offset_start_mm),
                &[],
            ),
            (
                "Washer under head",
                "--washer-under-head",
                |row| row.spec.washer_under_head.to_string(),
                SWITCH,
            ),
            (
                "Washer under nut",
                "--washer-under-nut",
                |row| row.spec.washer_under_nut.to_string(),
                SWITCH,
            ),
            (
                "Holes",
                "--hole-mode",
                |row| row.spec.hole_mode.clone(),
                HOLES,
            ),
        ];
        let values = fields
            .into_iter()
            .map(|(label, flag, read, choices)| {
                let value = read(first);
                let mixed = rest.iter().any(|row| read(row) != value);
                BoltProperty {
                    label,
                    flag,
                    read,
                    choices,
                    value: if mixed { String::new() } else { value },
                    mixed,
                    edited: false,
                }
            })
            .collect();
        let pattern = rest
            .iter()
            .all(|row| row.spec.spacing_mode == first.spec.spacing_mode)
            .then_some(match first.spec.spacing_mode.as_str() {
                "pitch" => Spacing::Pitch,
                "offset_end" => Spacing::OffsetEnd,
                _ => Spacing::List,
            });
        let mut panel = Panel::default();
        panel.load_group(first);
        let same_gaps = rest
            .iter()
            .all(|row| row.spec.spacings_mm == first.spec.spacings_mm);
        let same_value = rest
            .iter()
            .all(|row| row.spec.spacing_value_mm == first.spec.spacing_value_mm);
        let same_count = rest
            .iter()
            .all(|row| row.spec.spacings_mm.len() == first.spec.spacings_mm.len());
        Some(Self {
            ids,
            base,
            values,
            pattern,
            pattern_edited: false,
            spacings: if same_gaps && pattern == Some(Spacing::List) {
                panel.spacings
            } else {
                String::new()
            },
            pitch: if same_value && pattern == Some(Spacing::Pitch) {
                panel.pitch
            } else {
                String::new()
            },
            end: if same_value && pattern == Some(Spacing::OffsetEnd) {
                panel.offset_end
            } else {
                String::new()
            },
            count: if same_count {
                panel.count
            } else {
                String::new()
            },
            repin: false,
            library: String::new(),
            designation: String::new(),
        })
    }

    fn form(&mut self, ui: &mut egui::Ui) {
        for field in &mut self.values {
            crate::kit::mark_next_changed(ui, field.edited);
            if field.choices.is_empty() {
                field.edited |= crate::kit::prop_text_edit(
                    ui,
                    field.label,
                    egui::TextEdit::singleline(&mut field.value)
                        .hint_text(if field.mixed && !field.edited {
                            "Mixed"
                        } else {
                            ""
                        })
                        .char_limit(256),
                )
                .changed();
            } else {
                crate::kit::prop_row(ui, field.label, |ui| {
                    let shown = field
                        .choices
                        .iter()
                        .find(|(token, _)| *token == field.value)
                        .map_or("Mixed", |(_, label)| *label);
                    egui::ComboBox::from_id_salt(field.flag)
                        .width(ui.available_width())
                        .selected_text(shown)
                        .show_ui(ui, |ui| {
                            for (token, name) in field.choices {
                                field.edited |= ui
                                    .selectable_value(&mut field.value, (*token).into(), *name)
                                    .changed();
                            }
                        });
                });
            }
        }
        crate::kit::prop_row(ui, "Spacing pattern", |ui| {
            egui::ComboBox::from_id_salt("multi-bolt-spacing")
                .width(ui.available_width())
                .selected_text(self.pattern.map_or("Mixed", Spacing::label))
                .show_ui(ui, |ui| {
                    for spacing in [Spacing::List, Spacing::Pitch, Spacing::OffsetEnd] {
                        self.pattern_edited |= ui
                            .selectable_value(&mut self.pattern, Some(spacing), spacing.label())
                            .changed();
                    }
                });
        });
        if let Some(pattern) = self.pattern {
            let (label, value) = match pattern {
                Spacing::List => ("Bolt dist X, mm", &mut self.spacings),
                Spacing::Pitch => ("Pitch, mm", &mut self.pitch),
                Spacing::OffsetEnd => ("Offset end, mm", &mut self.end),
            };
            self.pattern_edited |= crate::kit::prop_text(ui, label, value).changed();
            if pattern != Spacing::List {
                self.pattern_edited |=
                    crate::kit::prop_text(ui, "Count", &mut self.count).changed();
            }
        }
        crate::kit::prop_check(ui, "Change fastener", &mut self.repin);
        if self.repin {
            crate::kit::prop_text(ui, "Library (path)", &mut self.library);
            crate::kit::prop_text(ui, "Designation", &mut self.designation);
        }
    }

    fn request(
        &self,
        group: &BoltGroupView,
        store: PathBuf,
        actor: Option<String>,
    ) -> Result<Option<EditBoltGroup>, String> {
        let spec = &group.spec;
        let bolt_count = spec.spacings_mm.len().saturating_add(1);
        let original_spacing = match spec.spacing_mode.as_str() {
            "pitch" => BoltSpacing::Pitch {
                pitch_mm: spec.spacing_value_mm,
                count: bolt_count,
            },
            "offset_end" => BoltSpacing::OffsetEnd {
                offset_end_mm: spec.spacing_value_mm,
                count: bolt_count,
            },
            _ => BoltSpacing::Spacings(spec.spacings_mm.clone()),
        };
        let mut input = GroupInput {
            parts: group.parts.clone(),
            point1_mm: spec.point1_mm,
            point2_mm: spec.point2_mm,
            plane_normal_mm: spec.plane_normal_mm,
            rotation_rad: spec.rotation_rad,
            on_plane_mm: spec.on_plane_mm,
            depth_mm: spec.depth_mm,
            offset_start_mm: spec.offset_start_mm,
            spacing: original_spacing.clone(),
            row_spacings_mm: None,
            washer_under_head: Some(spec.washer_under_head),
            washer_under_nut: Some(spec.washer_under_nut),
            length: None,
            hole_mode: HoleMode::from_token(&spec.hole_mode),
            hole_clearance_mm: spec.hole_clearance_mm,
        };
        let original = input.clone();
        let mut name = group.name.clone();
        for field in self.values.iter().filter(|field| field.edited) {
            let value = field.value.trim();
            if (field.read)(group) == value {
                continue;
            }
            let boolean = || {
                value
                    .parse::<bool>()
                    .map_err(|_| format!("Enter Yes or No for {}.", field.label))
            };
            match field.flag {
                "--name" => name = value.into(),
                "--hole-clearance" => input.hole_clearance_mm = Some(number(field.label, value)?),
                "--on-plane" => input.on_plane_mm = number(field.label, value)?,
                "--rotation-deg" => input.rotation_rad = number(field.label, value)?.to_radians(),
                "--depth" => input.depth_mm = number(field.label, value)?,
                "--offset-start" => input.offset_start_mm = number(field.label, value)?,
                "--washer-under-head" => input.washer_under_head = Some(boolean()?),
                "--washer-under-nut" => input.washer_under_nut = Some(boolean()?),
                "--hole-mode" => {
                    input.hole_mode =
                        Some(HoleMode::from_token(value).ok_or("Choose a hole mode.")?)
                }
                _ => return Err("The selected bolt property is unavailable.".into()),
            }
        }
        if self.pattern_edited
            && let Some(pattern) = self.pattern
        {
            let mut panel = Panel::default();
            panel.load_group(group);
            let keep = |typed: &str, previous: &str| -> Result<String, String> {
                if !typed.trim().is_empty() {
                    Ok(typed.trim().into())
                } else if panel.spacing == pattern {
                    Ok(previous.into())
                } else {
                    Err("Enter the values for the new spacing pattern.".into())
                }
            };
            input.spacing = match pattern {
                Spacing::List => {
                    BoltSpacing::Spacings(spacings(&keep(&self.spacings, &panel.spacings)?)?)
                }
                Spacing::Pitch => BoltSpacing::Pitch {
                    pitch_mm: number("Pitch", &keep(&self.pitch, &panel.pitch)?)?,
                    count: count("Count", &keep(&self.count, &panel.count)?)?,
                },
                Spacing::OffsetEnd => BoltSpacing::OffsetEnd {
                    offset_end_mm: number("Offset end", &keep(&self.end, &panel.offset_end)?)?,
                    count: count("Count", &keep(&self.count, &panel.count)?)?,
                },
            };
            if panel.spacing == pattern
                && match pattern {
                    Spacing::List => self.spacings.trim().is_empty(),
                    Spacing::Pitch => self.pitch.trim().is_empty() && self.count.trim().is_empty(),
                    Spacing::OffsetEnd => {
                        self.end.trim().is_empty() && self.count.trim().is_empty()
                    }
                }
            {
                input.spacing = original_spacing;
            }
        }
        if input.hole_mode == Some(HoleMode::None)
            && input.hole_clearance_mm == original.hole_clearance_mm
        {
            input.hole_clearance_mm = None;
        }
        let repin = if self.repin {
            let panel = Panel {
                library: self.library.clone(),
                designation: self.designation.clone(),
                ..Panel::default()
            };
            Some(checked_fastener(&panel)?)
        } else {
            None
        };
        if input == original && name == group.name && repin.is_none() {
            return Ok(None);
        }
        Ok(Some(EditBoltGroup {
            store,
            actor,
            name,
            input,
            edit: BoltEdit::Update {
                target: group.id,
                repin,
            },
        }))
    }
}

impl Panel {
    pub(super) fn empty() -> Self {
        Self::default()
    }

    /// The library and designation pair whose definition the preview needs, when the form
    /// names a complete pair of the loaded listing that the fetched spec does not answer yet.
    /// A designation the listing does not carry fetches nothing, so typing never chases
    /// half-entered names.
    pub(crate) fn spec_query(&self) -> Option<(String, String)> {
        let library = self.library.trim().to_owned();
        let designation = self.designation.trim().to_owned();
        if designation.is_empty() || !self.entries.iter().any(|listed| listed == &designation) {
            return None;
        }
        match &self.spec_for {
            Some((listed_library, listed_designation))
                if listed_library.as_str() == library
                    && listed_designation.as_str() == designation =>
            {
                None
            }
            _ => Some((library, designation)),
        }
    }

    fn busy(&self) -> bool {
        self.commit_job.is_some()
    }

    /// Takes a listed catalogue and keeps the form's choice on it: the chosen designation stays
    /// when the catalogue still has it, else the first size of the first standard is chosen.
    fn set_catalogue(&mut self, catalogue: Vec<CatalogueFastener>) {
        self.entries = catalogue.iter().map(|e| e.designation.clone()).collect();
        self.catalogue = catalogue;
        if self.edit_target.is_some() {
            self.match_pinned();
            return;
        }
        let chosen = self
            .catalogue
            .iter()
            .find(|e| e.designation == self.designation)
            .or_else(|| self.catalogue.first());
        match chosen.map(|e| (e.designation.clone(), standard_name(e))) {
            Some((designation, standard)) => {
                self.designation = designation;
                self.standard = standard;
            }
            None => {
                self.designation.clear();
                self.standard.clear();
                self.note = Some(Err("The project catalogue lists no bolts.".into()));
            }
        }
    }

    /// Shows a loaded group's own fastener in the standard and diameter choices: the catalogue
    /// entry whose definition digest the group pins. A pinned definition the catalogue does not
    /// list leaves the choices empty, and nothing is repinned unless the user picks one.
    fn match_pinned(&mut self) {
        let Some(digest) = self.pinned_digest.as_deref() else {
            return;
        };
        let found = self
            .catalogue
            .iter()
            .find(|e| e.digest.as_deref() == Some(digest))
            .map(|e| (e.designation.clone(), standard_name(e)));
        match found {
            Some((designation, standard)) => {
                self.designation = designation.clone();
                self.standard = standard;
                self.pinned_designation = Some(designation);
            }
            None => {
                self.designation.clear();
                self.standard.clear();
                self.pinned_designation = None;
            }
        }
    }

    /// The standards of the catalogue, in first-listed order.
    fn standards(&self) -> Vec<String> {
        let mut standards: Vec<String> = Vec::new();
        for entry in &self.catalogue {
            let name = standard_name(entry);
            if !standards.contains(&name) {
                standards.push(name);
            }
        }
        standards
    }

    /// The sizes the chosen standard offers, smallest first.
    pub(crate) fn sizes(&self) -> Vec<&CatalogueFastener> {
        let mut sizes: Vec<&CatalogueFastener> = self
            .catalogue
            .iter()
            .filter(|e| standard_name(e) == self.standard)
            .collect();
        sizes.sort_by(|a, b| a.nominal_diameter_mm.total_cmp(&b.nominal_diameter_mm));
        sizes
    }

    /// Forgets the picked parts and points; the form keeps its typed values.
    fn clear_placement(&mut self) {
        self.parts.clear();
        self.parts_done = false;
        self.point1 = None;
        self.point2 = None;
    }

    /// Returns the bench to the create flow: the edit target and the stored plane normal go,
    /// the library fields and their listing stay.
    fn exit_edit(&mut self) {
        self.edit_target = None;
        self.normal = None;
        self.repin = false;
        self.pinned_digest = None;
        self.pinned_designation = None;
        self.fastener_touched = false;
        self.clear_placement();
        let fresh = Self::empty();
        self.name = fresh.name;
        self.on_plane = fresh.on_plane;
        self.rotation = fresh.rotation;
        self.depth = fresh.depth;
        self.offset_start = fresh.offset_start;
        self.spacing = fresh.spacing;
        self.spacings = fresh.spacings;
        self.row_spacings = fresh.row_spacings;
        self.pitch = fresh.pitch;
        self.offset_end = fresh.offset_end;
        self.count = fresh.count;
        self.washer_head = fresh.washer_head;
        self.washer_nut = fresh.washer_nut;
        self.holes = fresh.holes;
        self.clearance = fresh.clearance;
    }

    /// Fills the edit form from a placed group's stored values.
    pub(crate) fn load_group(&mut self, listing: &BoltGroupView) {
        let spec = &listing.spec;
        self.edit_target = Some(listing.id.to_string());
        self.parts = listing.parts.iter().map(ToString::to_string).collect();
        self.parts_done = true;
        self.pinned_digest = Some(spec.fastener.to_string());
        self.fastener_touched = false;
        self.repin = false;
        self.match_pinned();
        self.point1 = Some(spec.point1_mm);
        self.point2 = Some(spec.point2_mm);
        self.normal = Some(spec.plane_normal_mm);
        self.name = listing.name.clone();
        self.rotation = clean(spec.rotation_rad.to_degrees());
        self.on_plane = clean(spec.on_plane_mm);
        self.depth = clean(spec.depth_mm);
        self.offset_start = clean(spec.offset_start_mm);
        self.count = (spec.spacings_mm.len().saturating_add(1)).to_string();
        match spec.spacing_mode.as_str() {
            "pitch" => {
                self.spacing = Spacing::Pitch;
                self.pitch = clean(spec.spacing_value_mm);
            }
            "offset_end" => {
                self.spacing = Spacing::OffsetEnd;
                self.offset_end = clean(spec.spacing_value_mm);
            }
            _ => {
                self.spacing = Spacing::List;
                self.spacings = spec
                    .spacings_mm
                    .iter()
                    .map(|gap| clean(*gap))
                    .collect::<Vec<_>>()
                    .join(" ");
            }
        }
        self.row_spacings = spec
            .row_spacings_mm
            .iter()
            .map(|gap| clean(*gap))
            .collect::<Vec<_>>()
            .join(" ");
        self.washer_head = spec.washer_under_head;
        self.washer_nut = spec.washer_under_nut;
        self.holes = match HoleMode::from_token(&spec.hole_mode) {
            Some(HoleMode::None) => Holes::Quiet,
            _ => Holes::Generate,
        };
        self.clearance = spec.hole_clearance_mm.map_or_else(String::new, clean);
        self.note = None;
    }
}

/// One stored number, back as the form's text: at most six decimals, no trailing zeros.
/// The standard an entry is listed under; an entry without one is listed as unspecified.
fn standard_name(entry: &CatalogueFastener) -> String {
    entry
        .standard
        .clone()
        .unwrap_or_else(|| "Unspecified standard".into())
}

/// The size choice's label: the diameter, the grade and the designation.
fn size_label(entry: &CatalogueFastener) -> String {
    let grade = entry
        .grade
        .as_ref()
        .map_or_else(String::new, |grade| format!(" · {grade}"));
    format!(
        "{} mm{grade} · {}",
        clean(entry.nominal_diameter_mm),
        entry.designation
    )
}

fn clean(value: f64) -> String {
    let text = format!("{value:.6}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned();
    if text.is_empty() || text == "-" {
        "0".into()
    } else {
        text
    }
}

/// One typed number of the form: a finite decimal, as the command takes it.
fn number(label: &'static str, value: &str) -> Result<f64, String> {
    let value = value.trim();
    if value.is_empty() || value.len() > 32 {
        return Err(format!("{label}: enter a number"));
    }
    value.parse::<f64>().map_or_else(
        |_| {
            Err(format!(
                "{label}: \"{value}\" is not a number; use a period as the decimal separator"
            ))
        },
        |parsed| {
            if parsed.is_finite() {
                Ok(parsed)
            } else {
                Err(format!("{label}: \"{value}\" is not a finite number"))
            }
        },
    )
}

/// The `--count` of a generator: a whole number.
fn count(label: &'static str, value: &str) -> Result<usize, String> {
    let value = value.trim();
    if value.is_empty() || value.len() > 32 {
        return Err(format!("{label}: enter a whole number"));
    }
    value
        .parse::<usize>()
        .map_err(|_| format!("{label}: \"{value}\" is not a whole number"))
}

/// The `--spacings` list: comma-separated finite numbers.
/// Parses a distance list as detailers type it: values separated by spaces or commas, and
/// `n*v` for `n` equal distances `v` (`3*100 150`). At most 512 values.
fn distances(label: &str, value: &str) -> Result<Vec<f64>, String> {
    let value = value.trim();
    if value.len() > 256 {
        return Err(format!("{label}: at most 256 characters"));
    }
    let malformed = || format!("{label}: \"{value}\" is not a list like 3*100 150");
    let mut parsed = Vec::new();
    for part in value
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|part| !part.is_empty())
    {
        let (times, distance) = match part.split_once('*') {
            Some((times, distance)) => (
                times.trim().parse::<usize>().map_err(|_| malformed())?,
                distance,
            ),
            None => (1, part),
        };
        let distance = distance.trim().parse::<f64>().map_err(|_| malformed())?;
        if times == 0 || !distance.is_finite() {
            return Err(malformed());
        }
        if parsed.len().saturating_add(times) > 512 {
            return Err(format!("{label}: at most 512 distances"));
        }
        parsed.extend(std::iter::repeat_n(distance, times));
    }
    Ok(parsed)
}

/// The distances along the row line (Bolt dist X): at least one.
fn spacings(value: &str) -> Result<Vec<f64>, String> {
    let parsed = distances("Bolt dist X", value)?;
    if parsed.is_empty() {
        return Err("Bolt dist X: enter the distances between the bolts, like 3*100".into());
    }
    Ok(parsed)
}

/// The distances between the rows across the line (Bolt dist Y): empty or 0 is one row.
fn row_spacings(value: &str) -> Result<Vec<f64>, String> {
    let parsed = distances("Bolt dist Y", value)?;
    Ok(if parsed == [0.0] { Vec::new() } else { parsed })
}

/// The checked name, parts and points of the form.
type Placement = (String, Vec<ElementId>, [f64; 3], [f64; 3]);

fn checked_placement(panel: &Panel) -> Result<Placement, String> {
    let name = panel.name.trim();
    if name.is_empty() {
        return Err("Name: enter a label for the group".into());
    }
    if name.len() > MAX_TEXT {
        return Err(format!("Name: at most {MAX_TEXT} bytes"));
    }
    if panel.parts.len() < 2 {
        return Err("Pick the main part, then the secondary part, in the model view.".into());
    }
    if panel
        .parts
        .windows(2)
        .any(|pair| pair.first() == pair.last())
    {
        return Err("A group connects distinct parts; pick a different secondary part.".into());
    }
    let (Some(point1), Some(point2)) = (panel.point1, panel.point2) else {
        return Err(
            "Pick the two points on the work plane: the first fastener's spot, then the row's direction.".into(),
        );
    };
    if point1
        .iter()
        .zip(point2)
        .all(|(a, b)| (a - b).abs() <= 1e-9)
    {
        return Err("The two points coincide; pick a different second point.".into());
    }
    let parts = panel
        .parts
        .iter()
        .map(|part| {
            ElementId::parse(part)
                .map_err(|_| format!("Part \"{part}\" is not an element identity."))
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok((name.to_owned(), parts, point1, point2))
}

/// The checked fastener entry of the form: the designation, and the library file when one is
/// named (without one the project's catalogue answers).
fn checked_fastener(panel: &Panel) -> Result<LibraryFastener, String> {
    let library = panel.library.trim();
    if library.len() > MAX_PATH {
        return Err(format!("Library: at most {MAX_PATH} bytes"));
    }
    let designation = panel.designation.trim();
    if designation.is_empty() {
        return Err("Fastener: pick a standard and a diameter.".into());
    }
    if designation.len() > MAX_TEXT {
        return Err(format!("Designation: at most {MAX_TEXT} bytes"));
    }
    Ok(LibraryFastener {
        library: library.to_owned(),
        designation: designation.to_owned(),
        store: None,
    })
}

fn group_input(panel: &Panel, normal: [f64; 3]) -> Result<(String, GroupInput), String> {
    let (name, parts, point1_mm, point2_mm) = checked_placement(panel)?;
    let offset_start_mm = number("Offset start", &panel.offset_start)?;
    let on_plane_mm = number("On plane", &panel.on_plane)?;
    let rotation_rad = number("Rotation", &panel.rotation)?.to_radians();
    let depth_mm = number("Depth", &panel.depth)?;
    let hole_clearance_mm = match panel.clearance.trim() {
        "" => None,
        value => Some(number("Clearance", value)?),
    };
    let spacing = match panel.spacing {
        Spacing::List => BoltSpacing::Spacings(spacings(&panel.spacings)?),
        Spacing::Pitch => BoltSpacing::Pitch {
            pitch_mm: number("Pitch", &panel.pitch)?,
            count: count("Count", &panel.count)?,
        },
        Spacing::OffsetEnd => BoltSpacing::OffsetEnd {
            offset_end_mm: number("Offset end", &panel.offset_end)?,
            count: count("Count", &panel.count)?,
        },
    };
    Ok((
        name,
        GroupInput {
            parts,
            point1_mm,
            point2_mm,
            plane_normal_mm: normal,
            rotation_rad,
            on_plane_mm,
            depth_mm,
            offset_start_mm,
            spacing,
            row_spacings_mm: Some(row_spacings(&panel.row_spacings)?),
            washer_under_head: Some(panel.washer_head),
            washer_under_nut: Some(panel.washer_nut),
            length: None,
            hole_mode: Some(match panel.holes {
                Holes::Generate => HoleMode::Generate,
                Holes::Quiet => HoleMode::None,
            }),
            hole_clearance_mm,
        },
    ))
}

fn edit_request(
    panel: &Panel,
    normal: [f64; 3],
    store: PathBuf,
    actor: Option<String>,
) -> Result<EditBoltGroup, String> {
    let (name, input) = group_input(panel, normal)?;
    let edit = match panel.edit_target.as_deref() {
        None => BoltEdit::Create(checked_fastener(panel)?),
        Some(target) => BoltEdit::Update {
            target: ElementId::parse(target)
                .map_err(|_| "The loaded group has an invalid identity.".to_owned())?,
            repin: panel.repin.then(|| checked_fastener(panel)).transpose()?,
        },
    };
    Ok(EditBoltGroup {
        store,
        actor,
        name,
        input,
        edit,
    })
}

/// The preview the Bolt bench draws for the form as filled: the row line, a marker at every
/// fastener bearing and the outline of every generated hole, all world millimetres. The
/// engine decides it over the parts the snapshot shows; it is display only.
pub(crate) struct BoltDraft {
    /// The row's first point.
    pub(crate) point1: [f64; 3],
    /// The row's second point.
    pub(crate) point2: [f64; 3],
    /// The bearing point of every fastener the row places.
    pub(crate) bearings_mm: Vec<[f64; 3]>,
    /// Every generated hole as its world circle polygon at the plate's mid-plane height.
    pub(crate) holes_mm: Vec<Vec<[f64; 3]>>,
}

/// The picked parts' geometry the preview's hole decision reads, as the snapshot on screen
/// reports it.
struct PreviewGeometry {
    /// Every decided part's element-local box (the box of its own mesh before placement: for a
    /// flat plate the contour extents and the material band of its thickness side, the same
    /// box the commit's adapter decides in).
    slabs: BTreeMap<ElementId, Bounds>,
    /// Every shown part's placement.
    placements: BTreeMap<ElementId, PartPlacement>,
    /// The linear members among the parts.
    members: BTreeSet<ElementId>,
    /// The parts whose holes the preview does not decide: ruled-loft plates (bent or lofted).
    /// The commit decides their holes over the authored outline's box (for a bent plate the
    /// developed, unfolded contour), which the shown mesh's box is not and which the snapshot
    /// does not carry; a preview over the mesh box would draw holes the commit does not cut.
    undecided: BTreeSet<ElementId>,
}

/// Reads [`PreviewGeometry`] for the picked parts. The hole decision carries any placement
/// rotation into the element-local frame and refuses a member, as the commit's does (issue 555
/// finding 2). A part whose mesh the snapshot does not carry is left out, so the decision
/// refuses it as unreachable and the preview draws nothing.
fn preview_geometry(snapshot: &ViewSnapshot, parts: &[ElementId]) -> PreviewGeometry {
    let mut geometry = PreviewGeometry {
        slabs: BTreeMap::new(),
        placements: BTreeMap::new(),
        members: BTreeSet::new(),
        undecided: BTreeSet::new(),
    };
    for part in parts {
        let Some(entry) = snapshot.element(part) else {
            continue;
        };
        if steel::kernel::ruled::is_loft_face_table(&entry.full_face_table) {
            geometry.undecided.insert(*part);
        } else if let Some(local) = snapshot
            .mesh(&entry.full.mesh_digest)
            .and_then(|mesh| mesh.local_bounds())
        {
            geometry.slabs.insert(*part, local);
        }
        geometry.placements.insert(
            *part,
            PartPlacement {
                translation_mm: entry.placement_mm,
                orientation_xyzw: entry.orientation_xyzw,
            },
        );
        if entry.kind.is_linear_member() {
            geometry.members.insert(*part);
        }
    }
    geometry
}

/// Lifts the generated holes into world space for the preview: each polygon is the plate's
/// local XY, set on the mid-plane of the plate's local box (where the engine centres it) and
/// carried by the plate's whole placement, rotation included. A hole whose part the decision
/// geometry does not carry is skipped whole.
fn hole_world_rings(
    holes: &[GeneratedHole],
    placements: &BTreeMap<ElementId, PartPlacement>,
    slabs: &BTreeMap<ElementId, Bounds>,
) -> Vec<Vec<[f64; 3]>> {
    holes
        .iter()
        .filter_map(|hole| {
            let placement = placements.get(&hole.part)?;
            let slab = slabs.get(&hole.part)?;
            let mid = (slab[0][2] + slab[1][2]) / 2.0;
            let t = placement.translation_mm;
            Some(
                hole.polygon_mm
                    .iter()
                    .map(|[x, y]| {
                        let turned = beamcraft_engine::solid::rotate_vector(
                            [*x, *y, mid],
                            placement.orientation_xyzw,
                        );
                        [turned[0] + t[0], turned[1] + t[1], turned[2] + t[2]]
                    })
                    .collect::<Vec<_>>(),
            )
        })
        .collect()
}

/// Paints the bolt preview over one pane, as the member draft paints: projection only, the
/// scene beneath untouched. The row line is soft, the bearings are dots, the holes are
/// outlined circles; a ring any point of which does not project is skipped whole.
pub(crate) fn paint_bolt_draft(
    ui: &egui::Ui,
    rect: egui::Rect,
    view: &View,
    origin: [f64; 3],
    draft: &BoltDraft,
) {
    let project = |point: [f64; 3]| {
        let local = std::array::from_fn(|i| {
            (point.get(i).copied().unwrap_or(0.0) - origin.get(i).copied().unwrap_or(0.0)) as f32
        });
        let [x, y, z] = view.project(local);
        (x.is_finite()
            && y.is_finite()
            && x.abs() < 1e5
            && y.abs() < 1e5
            && (0.0..=1.0).contains(&z))
        .then(|| {
            egui::pos2(
                rect.left() + (x + 1.0) * rect.width() / 2.0,
                rect.top() + (1.0 - y) * rect.height() / 2.0,
            )
        })
    };
    let painter = ui.painter_at(rect);
    let color = crate::theme::Palette::current(ui).link;
    if let (Some(a), Some(b)) = (project(draft.point1), project(draft.point2)) {
        painter.line_segment([a, b], egui::Stroke::new(1.5, color.gamma_multiply(0.6)));
    }
    for bearing in &draft.bearings_mm {
        if let Some(pos) = project(*bearing) {
            painter.circle_filled(pos, 4.0, color);
        }
    }
    let stroke = egui::Stroke::new(1.5, color);
    for hole in &draft.holes_mm {
        let mut ring = hole.iter().filter_map(|p| project(*p)).collect::<Vec<_>>();
        if ring.len() == hole.len()
            && ring.len() >= 3
            && let Some(first) = ring.first().copied()
        {
            ring.push(first);
            painter.add(egui::Shape::line(ring, stroke));
        }
    }
}

impl App {
    /// Resolves a placement click on the viewport: the first two clicks pick the main and the
    /// secondary part (as the Weld bench does), the next two pick the points on the work plane.
    /// With an active model view only what the view shows can be picked (V12), as selection does.
    pub(crate) fn bolt_click(&mut self, ray: Ray) {
        if self.other_command_running() || self.bolt.busy() {
            return;
        }
        let Some(loaded) = &self.loaded else {
            return;
        };
        if !self.bolt.parts_done {
            let view = self.views.active_view().cloned();
            let picked = match view.as_ref() {
                Some(view) => beamcraft_engine::views::pick_visible(
                    &loaded.snapshot,
                    view,
                    ray.origin,
                    ray.direction,
                    self.selection.filter(),
                    false,
                )
                .map(|hit| hit.map(|part| part.element_id.to_string()))
                .map_err(|e| ToolError::local("PICK_REFUSED", e.to_string())),
                None => pick_in(&loaded.snapshot, &ray, self.selection.filter()),
            };
            match picked {
                Ok(Some(id)) => {
                    if self.bolt.parts.iter().any(|picked| picked == &id) {
                        self.bolt.note = Some(Err(
                            "Already picked; pick a different part for the other side.".into(),
                        ));
                        return;
                    }
                    if self.bolt.parts.len() >= MAX_PICKED_PARTS {
                        self.bolt.note = Some(Err(format!(
                            "At most {MAX_PICKED_PARTS} parts; finish with a middle click."
                        )));
                        return;
                    }
                    self.bolt.parts.push(id);
                    self.bolt.note = None;
                }
                Ok(None) => {
                    self.bolt.note = Some(Err("No part was hit; aim at a model face.".into()));
                }
                Err(error) => self.bolt.note = Some(Err(error.to_string())),
            }
            return;
        }
        let point = match self.creation_point(ray, false) {
            Ok(point) => point,
            Err(error) => {
                self.bolt.note = Some(Err(error.to_string()));
                return;
            }
        };
        let slot = if self.bolt.point1.is_none() {
            &mut self.bolt.point1
        } else {
            &mut self.bolt.point2
        };
        if slot
            .as_ref()
            .is_some_and(|picked| picked.iter().zip(point).all(|(a, b)| (a - b).abs() <= 1e-9))
        {
            self.bolt.note = Some(Err("The points coincide; pick a different spot.".into()));
            return;
        }
        *slot = Some(point);
        self.bolt.note = None;
    }

    /// Seats a new group on its parts, as a detailer expects: the head bears on the outer face
    /// of the picked parts on the viewer's side of the work plane (the plane normal's side),
    /// and the shank runs through all of them, wherever along that axis the two points were
    /// picked. The shank axis turns against the plane normal, and the depth slides the head to
    /// the first face the parts' bounds give along it; the typed depth offsets from there. An
    /// edit keeps the stored normal and depth as they are.
    pub(crate) fn seat_bolt_input(&self, mut input: GroupInput) -> GroupInput {
        if self.bolt.edit_target.is_some() {
            return input;
        }
        let Some(loaded) = self.loaded.as_ref() else {
            return input;
        };
        let into = input.plane_normal_mm.map(|v| -v);
        let Ok((_, _, z)) = steel::engine::bolt::group_frame(
            input.point1_mm,
            input.point2_mm,
            into,
            input.rotation_rad,
        ) else {
            return input;
        };
        let p = input.point1_mm;
        let along = |corner: [f64; 3]| -> f64 {
            (corner[0] - p[0]) * z[0] + (corner[1] - p[1]) * z[1] + (corner[2] - p[2]) * z[2]
        };
        let mut entry = f64::INFINITY;
        for part in &input.parts {
            let Ok(bounds) = loaded.snapshot.element_bounds(part) else {
                return input;
            };
            let low = bounds.min.map(f64::from);
            let high = bounds.max.map(f64::from);
            for corner in 0..8_u8 {
                let pick = |bit: u8, axis: usize| {
                    let (lo, hi) = (
                        low.get(axis).copied().unwrap_or(0.0),
                        high.get(axis).copied().unwrap_or(0.0),
                    );
                    if corner & bit == 0 { lo } else { hi }
                };
                entry = entry.min(along([pick(1, 0), pick(2, 1), pick(4, 2)]));
            }
        }
        if entry.is_finite() {
            input.plane_normal_mm = into;
            input.depth_mm += entry;
        }
        input
    }

    /// Finishes part picking (the middle click): the bench then picks the two points. Needs the
    /// main part and at least one secondary part. Returns whether the click was consumed.
    pub(crate) fn finish_bolt_parts(&mut self) -> bool {
        if self.bench != super::workbench::Bench::Bolt || self.bolt.parts_done {
            return false;
        }
        if self.bolt.parts.len() < 2 {
            self.bolt.note = Some(Err(
                "Pick the main part and at least one secondary part first.".into(),
            ));
            return true;
        }
        self.bolt.parts_done = true;
        self.bolt.note = None;
        true
    }

    /// A short readable name of a picked part: its kind and the head of its identity.
    fn part_label(&self, id: &str) -> String {
        let kind = self
            .loaded
            .as_ref()
            .zip(ElementId::parse(id).ok())
            .and_then(|(loaded, id)| loaded.snapshot.element(&id).map(|e| e.kind.as_token()));
        // The tail of the identity: a UUIDv7 starts with its creation time, so parts made
        // together share their first characters.
        let head: String = id
            .chars()
            .rev()
            .take(6)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        match kind {
            Some(kind) => {
                let mut chars = kind.chars();
                let name: String = chars
                    .next()
                    .map(|c| c.to_uppercase().chain(chars).collect())
                    .unwrap_or_default();
                format!("{name} · {head}")
            }
            None => head,
        }
    }

    /// Outlines the picked parts on the pane, as a selection is outlined.
    pub(super) fn paint_bolt_parts(&mut self, ui: &egui::Ui, rect: egui::Rect, view: &View) {
        let Some(loaded) = &self.loaded else {
            return;
        };
        let key = format!(
            "{}|{}",
            self.bolt.parts.join(","),
            loaded.snapshot.token().as_str()
        );
        if self.bolt.highlight.0 != key {
            let edges = self
                .bolt
                .parts
                .iter()
                .flat_map(|id| super::work_area::selection_edges(&loaded.snapshot, id))
                .collect();
            self.bolt.highlight = (key, edges);
        }
        super::draw_selection(
            &ui.painter_at(rect),
            rect,
            view,
            loaded.summary.origin_mm,
            &self.bolt.highlight.1,
            None,
        );
    }

    /// Starts the listing of the open project's bolt catalogue.
    pub(crate) fn start_catalogue_load(&mut self) {
        let store = self.source.store.clone();
        self.bolt.catalogue_for = Some(store.clone());
        let (tx, rx) = channel();
        let spawned = std::thread::Builder::new()
            .name("beamcraft-bolt-catalogue".into())
            .spawn(move || {
                let result = (|| {
                    let worker = command::model_worker()?;
                    let control = command::control_for(Cancellation::default())?;
                    Ok(worker::fastener_catalogue_at(&worker, store, &control)?)
                })();
                let _ = tx.send(result);
            });
        match spawned {
            Ok(_) => self.bolt.catalogue_job = Some(rx),
            Err(_) => self.bolt.note = Some(Err("The bolt catalogue could not be listed.".into())),
        }
    }

    /// Starts the listing of placed groups when the operation lane is free.
    pub(crate) fn bolt_load(&mut self) {
        if self.other_command_running() || self.bolt.groups_job.is_some() {
            return;
        }
        let store = self.source.store.clone();
        let (tx, rx) = channel();
        let spawned = std::thread::Builder::new()
            .name("beamcraft-bolt-groups".into())
            .spawn(move || {
                let result = (|| {
                    let worker = command::model_worker()?;
                    let control = command::control_for(Cancellation::default())?;
                    let listing = worker::bolt_groups_at(&worker, store, &control)?;
                    Ok((listing.groups, listing.revision.map(Into::into)))
                })();
                let _ = tx.send(result);
            });
        if spawned.is_ok() {
            self.bolt.groups_job = Some(rx);
        }
    }

    /// The plane normal the bolt commit and the preview share: the loaded group's stored one
    /// in edit mode, else the active work plane's, else world up.
    pub(crate) fn bolt_plane_normal(&self) -> [f64; 3] {
        self.bolt.normal.unwrap_or_else(|| {
            self.tools
                .plane
                .map_or([0.0, 0.0, 1.0], |plane| plane.normal())
        })
    }

    /// Starts a definition fetch for the preview. Tracks the pair so each request runs once.
    pub(crate) fn start_spec_load(&mut self, pair: (String, String)) {
        if self.other_command_running() {
            return;
        }
        let query = LibraryFastener {
            library: pair.0.clone(),
            designation: pair.1.clone(),
            store: Some(self.source.store.clone()),
        };
        self.bolt.spec = None;
        let (tx, rx) = channel();
        let spawned = std::thread::Builder::new()
            .name("beamcraft-bolt-spec".into())
            .spawn(move || {
                let result = (|| {
                    let worker = command::model_worker()?;
                    let control = command::control_for(Cancellation::default())?;
                    Ok(worker::fastener_at(&worker, query, &control)?)
                })();
                let _ = tx.send(result);
            });
        match spawned {
            Ok(_) => self.bolt.spec_job = Some(rx),
            Err(_) => self.bolt.note = Some(Err("The definition could not be loaded.".into())),
        }
        self.bolt.spec_for = Some(pair);
    }

    /// Starts the verified bolt group write.
    pub(crate) fn start_bolt_commit(&mut self) {
        if self.source.read_only() {
            return;
        }
        if self.other_command_running() {
            self.bolt.note = Some(Err(
                "another command is running; wait for it to finish.".into()
            ));
            return;
        }
        // A loaded group whose standard or diameter the user changed takes the new catalogue
        // entry: the edit repins it.
        if self.bolt.edit_target.is_some()
            && self.bolt.fastener_touched
            && self.bolt.pinned_designation.as_deref() != Some(self.bolt.designation.as_str())
        {
            self.bolt.repin = true;
        }
        let request = match edit_request(
            &self.bolt,
            self.bolt_plane_normal(),
            self.source.store.clone(),
            self.source.actor.clone(),
        ) {
            Ok(mut request) => {
                request.input = self.seat_bolt_input(request.input);
                request
            }
            Err(message) => {
                self.bolt.note = Some(Err(message));
                return;
            }
        };
        let (tx, rx) = channel();
        let spawned = std::thread::Builder::new()
            .name("beamcraft-bolt-write".into())
            .spawn(move || {
                let result = (|| {
                    let worker = command::model_worker()?;
                    let control = command::control_for(Cancellation::default())?;
                    worker::edit_bolt_group_at(&worker, request, &control)?;
                    Ok(())
                })();
                let _ = tx.send(result);
            });
        match spawned {
            Ok(_) => {
                self.bolt.commit_job = Some(rx);
                self.bolt.note = None;
            }
            Err(_) => self.bolt.note = Some(Err("The bolt command could not be started.".into())),
        }
    }

    /// Drains the listings, the definition fetch and the commit; a success reloads the model
    /// the viewport shows.
    pub(crate) fn poll_bolt(&mut self) {
        // Fetch the definition once per selected library and designation for the preview.
        if let Some(pair) = self.bolt.spec_query() {
            self.start_spec_load(pair);
        }
        if let Some(rx) = &self.bolt.spec_job {
            let outcome = match rx.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(Err(ToolError::local(
                    "BACKEND_UNAVAILABLE",
                    "The definition fetch ended without a result.",
                ))),
            };
            if outcome.is_some() {
                self.bolt.spec_job = None;
            }
            match outcome {
                Some(Ok(spec)) => self.bolt.spec = Some(spec),
                // A pair the reply does not answer draws no preview; the listings' and the
                // commit's own notes stay the panel's voice.
                Some(Err(_)) => self.bolt.spec = None,
                None => {}
            }
        }
        if let Some(rx) = &self.bolt.groups_job {
            let outcome = match rx.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(Err(ToolError::local(
                    "BACKEND_UNAVAILABLE",
                    "The groups listing ended without a result.",
                ))),
            };
            if outcome.is_some() {
                self.bolt.groups_job = None;
            }
            match outcome {
                Some(Ok((groups, base))) => {
                    // A bolt group selected before its listing arrived takes its name now,
                    // so the panel and the status line say which group is selected.
                    if let Some(group) = self
                        .editor
                        .selected()
                        .filter(|info| info.kind == "bolt group" && info.name.is_empty())
                        .and_then(|info| ElementId::parse(&info.id).ok())
                        .and_then(|id| groups.iter().find(|group| group.id == id))
                    {
                        let (id, name) = (group.id.to_string(), group.name.clone());
                        self.editor.rename_selected(&id, name);
                    }
                    self.bolt.groups = groups;
                    self.bolt.groups_base = base;
                }
                Some(Err(error)) => self.bolt.note = Some(Err(error.to_string())),
                None => {}
            }
        }
        if let Some(rx) = &self.bolt.catalogue_job {
            let outcome = match rx.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => Err(ToolError::local(
                    "BACKEND_UNAVAILABLE",
                    "The bolt catalogue listing ended without a result.",
                )),
            };
            self.bolt.catalogue_job = None;
            match outcome {
                Ok(catalogue) => self.bolt.set_catalogue(catalogue),
                Err(error) => self.bolt.note = Some(Err(error.to_string())),
            }
        }
        let Some(rx) = &self.bolt.commit_job else {
            return;
        };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err(ToolError::local(
                "OUTCOME_UNKNOWN",
                "The bolt command ended without a result.",
            )),
        };
        self.bolt.commit_job = None;
        match result {
            Ok(()) => {
                let updated = self.bolt.edit_target.is_some();
                self.bolt.clear_placement();
                self.bolt.note = Some(Ok(if updated {
                    "Updated bolt group.".into()
                } else {
                    "Created bolt group. Pick new parts, or press Esc to finish.".into()
                }));
                self.bolt_load();
                self.reload();
            }
            Err(error) => {
                if error.code == "OUTCOME_UNKNOWN" {
                    self.reload();
                }
                self.bolt.note = Some(Err(error.to_string()));
            }
        }
    }

    /// The properties of one selected bolt group: the creation form filled with the group's
    /// stored values, applied as one `update-bolt-group` edit. A changed standard or diameter
    /// repins the group to that catalogue entry.
    pub(super) fn bolt_group_properties(&mut self, ui: &mut egui::Ui, id: &str) {
        let listed = ElementId::parse(id)
            .ok()
            .and_then(|wanted| self.bolt.groups.iter().find(|g| g.id == wanted).cloned());
        let current = self.props.head_stamp().is_some()
            && self.bolt.groups_base.as_ref() == self.props.head_stamp();
        let Some(listed) = listed.filter(|_| current) else {
            if self.bolt.groups_job.is_none() && !self.other_command_running() {
                self.bolt_load();
            }
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Reading the bolt group…");
            });
            return;
        };
        let key = (id.to_owned(), self.bolt.groups_base.clone());
        if self.bolt.form_for.as_ref() != Some(&key) || self.bolt.edit_target.as_deref() != Some(id)
        {
            self.bolt.load_group(&listed);
            self.bolt.note = None;
            self.bolt.form_for = Some(key);
        }
        self.bolt_form(ui, true);
        ui.add_space(crate::kit::SPACE_S);
        let busy = self.bolt.busy() || self.other_command_running();
        if crate::theme::button(ui, crate::theme::Kind::Primary, "Apply", !busy).clicked() {
            self.start_bolt_commit();
        }
        if let Some(Err(message)) = &self.bolt.note {
            ui.colored_label(super::RED, message);
        }
    }

    pub(super) fn finish_bulk_bolt_edit(&mut self) {
        self.bolt.multiple = None;
    }

    pub(super) fn multiple_bolt_properties(&mut self, ui: &mut egui::Ui, ids: &[String]) {
        let busy = self.other_command_running() || self.select_job.is_some();
        crate::kit::type_box(
            ui,
            crate::theme::Icon::Bolt,
            &format!("{} bolt groups selected", ids.len()),
        );
        if self.props.head_stamp().is_none()
            || self.bolt.groups_base.as_ref() != self.props.head_stamp()
        {
            if self.bolt.groups_job.is_some() {
                ui.spinner();
            } else if ui
                .add_enabled(!busy, egui::Button::new("Reload properties"))
                .clicked()
            {
                self.bolt_load();
            }
            return;
        }
        let Some(base) = self.bolt.groups_base.clone() else {
            return;
        };
        let groups: Vec<_> = ids
            .iter()
            .filter_map(|id| {
                self.bolt
                    .groups
                    .iter()
                    .find(|group| group.id.to_string() == *id)
            })
            .collect();
        if groups.len() != ids.len() {
            ui.label(
                "The model did not return editable placement data for every selected bolt group.",
            );
            return;
        }
        if self
            .bolt
            .multiple
            .as_ref()
            .is_none_or(|edit| edit.ids != ids || edit.base != base)
        {
            self.bolt.multiple = MultipleGroups::new(ids.to_vec(), base, &groups);
        }
        let Some(edit) = &mut self.bolt.multiple else {
            return;
        };
        ui.add_enabled_ui(!busy, |ui| edit.form(ui));
        let changed =
            edit.pattern_edited || edit.repin || edit.values.iter().any(|field| field.edited);
        let done = crate::kit::actions(ui, "Apply", changed, "Reset", busy);
        if done.cancel {
            self.bolt.multiple = None;
        } else if done.primary {
            let mut commands = Vec::new();
            for group in groups {
                match edit.request(group, self.source.store.clone(), self.source.actor.clone()) {
                    Ok(Some(request)) => {
                        commands.push(worker::PropertyChange::Bolt(Box::new(request)))
                    }
                    Ok(None) => {}
                    Err(error) => {
                        self.props_note = Some(Err(error));
                        return;
                    }
                }
            }
            let base = edit.base.manifest_digest.clone();
            let store = self.source.store.clone();
            self.spawn_property_job(move |worker| {
                command::commit_properties(worker, &store, base, commands)
            });
        }
    }

    /// The preview the Bolt bench draws for the form as filled: the row and the holes the
    /// engine decides over the parts the snapshot shows. `None` draws nothing — a command
    /// running, an incomplete form, a definition the form has not fetched yet, a part the
    /// snapshot does not show, or an engine refusal. Display only: the commit still asks the
    /// engine, like the member ghost.
    pub(crate) fn bolt_draft(&self) -> Option<BoltDraft> {
        if self.bolt.busy() || self.other_command_running() {
            return None;
        }
        let loaded = self.loaded.as_ref()?;
        let library = self.bolt.library.trim().to_owned();
        let designation = self.bolt.designation.trim().to_owned();
        if !self
            .bolt
            .spec_for
            .as_ref()
            .is_some_and(|(listed_library, listed_designation)| {
                listed_library == library.as_str() && listed_designation == designation.as_str()
            })
        {
            return None;
        }
        let fastener = self.bolt.spec.as_ref()?;
        let (_, input) = group_input(&self.bolt, self.bolt_plane_normal()).ok()?;
        let input = self.seat_bolt_input(input);
        let inputs = input.bind(fastener.clone(), None);
        let row = steel::engine::bolt::preview_row(&inputs).ok()?;
        // The display budget: a preview past this many candidate holes is noise, and the
        // commit's own caps still govern the real group.
        if row.bearings_mm.len().saturating_mul(inputs.parts.len()) > MAX_PREVIEW_HOLES {
            return None;
        }
        let geometry = preview_geometry(&loaded.snapshot, &inputs.parts);
        // The row and its bearings still draw over a ruled-loft plate; only its holes, which
        // the commit decides in a box the snapshot does not carry, are left out.
        let mut decided = inputs.clone();
        decided
            .parts
            .retain(|part| !geometry.undecided.contains(part));
        let holes = steel::engine::bolt::generate_holes(
            &decided,
            &row,
            &geometry.slabs,
            &geometry.placements,
            &geometry.members,
        )
        .ok()?;
        let holes_mm = hole_world_rings(&holes, &geometry.placements, &geometry.slabs);
        Some(BoltDraft {
            point1: inputs.point1_mm,
            point2: inputs.point2_mm,
            bearings_mm: row.bearings_mm,
            holes_mm,
        })
    }

    /// The inspector panel of the Bolt bench.
    /// The bolt editor's action bar, pinned under the form by the inspector.
    pub(crate) fn bolt_actions(&mut self, ui: &mut egui::Ui) {
        let busy = self.bolt.busy() || self.other_command_running();
        let editing = self.bolt.edit_target.is_some();
        let done = crate::kit::actions(
            ui,
            if editing {
                "Update group"
            } else {
                "Create bolts"
            },
            true,
            "Cancel",
            busy,
        );
        if done.primary {
            self.start_bolt_commit();
        }
        if done.cancel {
            self.bolt.clear_placement();
            self.bolt.note = None;
            self.set_bench(super::workbench::Bench::Select);
        }
    }

    /// The inspector panel of the Bolt bench.
    pub(crate) fn bolt_panel(&mut self, ui: &mut egui::Ui) {
        self.bolt_form(ui, false);
    }

    /// The bolt group form: the bench's (`in_properties` false: the group list, the picks and
    /// their hints) or a selected group's properties (the same values, no picking).
    pub(crate) fn bolt_form(&mut self, ui: &mut egui::Ui, in_properties: bool) {
        use crate::kit;
        let palette = crate::theme::Palette::current(ui);
        ui.set_max_width(ui.available_width());
        // The catalogue of the open project is listed once per project.
        if self.bolt.library.trim().is_empty()
            && self.bolt.catalogue_job.is_none()
            && self.bolt.catalogue_for.as_ref() != Some(&self.source.store)
            && !self.other_command_running()
        {
            self.start_catalogue_load();
        }
        let editing = self.bolt.edit_target.is_some();
        kit::type_box(
            ui,
            crate::theme::Icon::Bolt,
            if editing {
                "Bolt group"
            } else {
                "New bolt group"
            },
        );
        // The listing is shown from a local copy: picking a row mutates the panel mid-loop.
        let listed_groups = self.bolt.groups.clone();
        let loaded_id = self
            .bolt
            .edit_target
            .as_deref()
            .and_then(|id| ElementId::parse(id).ok());
        kit::section(ui, "bolt", "Group", true, |ui| {
            if !in_properties {
                kit::prop_row(ui, "Groups", |ui| {
                    let loaded = listed_groups
                        .iter()
                        .find(|listed| Some(listed.id) == loaded_id);
                    egui::ComboBox::from_id_salt("bolt-groups")
                        .width((ui.available_width() - kit::SPACE_XS).max(60.0))
                        .truncate()
                        .selected_text(match loaded {
                            Some(listed) => listed.name.as_str(),
                            None if listed_groups.is_empty() => "None in the model yet",
                            None => "Pick a group to edit",
                        })
                        .show_ui(ui, |ui| {
                            for listed in &listed_groups {
                                let label = format!(
                                    "{} · {}",
                                    listed.name,
                                    listed.spec.spacings_mm.len() + 1
                                );
                                if ui
                                    .selectable_label(
                                        loaded.is_some_and(|l| l.id == listed.id),
                                        label,
                                    )
                                    .clicked()
                                {
                                    let loaded = listed.clone();
                                    self.bolt.load_group(&loaded);
                                }
                            }
                        });
                });
                if editing {
                    kit::prop_row(ui, "", |ui| {
                        if ui.button("New group").clicked() {
                            self.bolt.exit_edit();
                        }
                    });
                }
            }
            kit::prop_text(ui, "Name", &mut self.bolt.name);
        });
        kit::section(ui, "bolt", "Parts and points", true, |ui| {
            let parts = self.bolt.parts.clone();
            for (index, part) in parts.iter().enumerate() {
                let label = self.part_label(part);
                let title = if index == 0 {
                    "Main part".to_owned()
                } else {
                    format!("Secondary {index}")
                };
                kit::prop_info(ui, &title, Some(&label), "");
            }
            if !self.bolt.parts_done {
                let (title, hint) = if parts.is_empty() {
                    ("Main part".to_owned(), "Click a part")
                } else {
                    (format!("Secondary {}", parts.len()), "Click a part")
                };
                kit::prop_info(ui, &title, None, hint);
            }
            let point1 = self.bolt.point1.map(|p| PointText(p).to_string());
            let point2 = self.bolt.point2.map(|p| PointText(p).to_string());
            kit::prop_info(ui, "Point 1", point1.as_deref(), "Click a point");
            kit::prop_info(ui, "Point 2", point2.as_deref(), "Click a point");
            if in_properties {
                return;
            }
            kit::prop_row(ui, "", |ui| {
                ui.label(
                    egui::RichText::new(
                        match (
                            self.bolt.parts_done,
                            self.bolt.parts.len(),
                            self.bolt.point1.is_some(),
                            self.bolt.point2.is_some(),
                        ) {
                            (false, 0, _, _) => "Click the main part in the model view.",
                            (false, 1, _, _) => "Click a secondary part in the model view.",
                            (false, _, _, _) => {
                                "Click more secondary parts, or middle-click to go on to the points."
                            }
                            (_, _, false, _) => "Click the first point on the work plane.",
                            (_, _, true, false) => "Click the second point: the row runs towards it.",
                            _ => "Parts and points are picked.",
                        },
                    )
                    .size(11.0)
                    .color(palette.muted),
                );
            });
            kit::prop_row(ui, "", |ui| {
                if ui
                    .add_enabled(
                        !self.bolt.parts.is_empty()
                            || self.bolt.point1.is_some()
                            || self.bolt.point2.is_some(),
                        egui::Button::new("Clear picks"),
                    )
                    .clicked()
                {
                    self.bolt.clear_placement();
                }
            });
        });
        kit::section(ui, "bolt", "Fastener", true, |ui| {
            let standards = self.bolt.standards();
            kit::prop_row(ui, "Standard", |ui| {
                let mut picked = None;
                egui::ComboBox::from_id_salt("bolt-standard")
                    .width((ui.available_width() - kit::SPACE_XS).max(60.0))
                    .truncate()
                    .selected_text(if self.bolt.standard.is_empty() {
                        if editing && self.bolt.catalogue_job.is_none() {
                            "Not in the catalogue"
                        } else {
                            "Listing the catalogue…"
                        }
                    } else {
                        self.bolt.standard.as_str()
                    })
                    .show_ui(ui, |ui| {
                        for standard in &standards {
                            if ui
                                .selectable_label(self.bolt.standard == *standard, standard)
                                .clicked()
                            {
                                picked = Some(standard.clone());
                            }
                        }
                    });
                if let Some(standard) = picked {
                    self.bolt.fastener_touched = true;
                    self.bolt.standard = standard;
                    // The size follows the standard: keep it when it offers the same designation,
                    // else the smallest size.
                    let first = self.bolt.sizes().first().map(|e| e.designation.clone());
                    if !self
                        .bolt
                        .sizes()
                        .iter()
                        .any(|e| e.designation == self.bolt.designation)
                        && let Some(first) = first
                    {
                        self.bolt.designation = first;
                    }
                }
            });
            let sizes: Vec<(String, String)> = self
                .bolt
                .sizes()
                .iter()
                .map(|e| (e.designation.clone(), size_label(e)))
                .collect();
            kit::prop_row(ui, "Diameter", |ui| {
                egui::ComboBox::from_id_salt("bolt-designation")
                    .width((ui.available_width() - kit::SPACE_XS).max(60.0))
                    .truncate()
                    .selected_text(
                        sizes
                            .iter()
                            .find(|(designation, _)| *designation == self.bolt.designation)
                            .map_or("–", |(_, label)| label.as_str()),
                    )
                    .show_ui(ui, |ui| {
                        for (designation, label) in &sizes {
                            if ui
                                .selectable_label(self.bolt.designation == *designation, label)
                                .clicked()
                            {
                                self.bolt.fastener_touched = true;
                                self.bolt.designation = designation.clone();
                            }
                        }
                    });
            });
        });
        kit::section(ui, "bolt", "Holes and washers", true, |ui| {
            kit::prop_choice(
                ui,
                "bolt-holes",
                "Holes",
                &mut self.bolt.holes,
                &[
                    (Holes::Generate, Holes::Generate.label()),
                    (Holes::Quiet, Holes::Quiet.label()),
                ],
            );
            kit::prop_text(ui, "Clearance, mm", &mut self.bolt.clearance);
            kit::prop_check(ui, "Washer under head", &mut self.bolt.washer_head);
            kit::prop_check(ui, "Washer under nut", &mut self.bolt.washer_nut);
        });
        kit::section(ui, "bolt", "Position", true, |ui| {
            kit::prop_text(ui, "On plane, mm", &mut self.bolt.on_plane);
            kit::prop_text(ui, "Rotation, °", &mut self.bolt.rotation);
            kit::prop_text(ui, "Depth, mm", &mut self.bolt.depth);
            kit::prop_text(ui, "Offset start, mm", &mut self.bolt.offset_start);
        });
        kit::section(ui, "bolt", "Spacing", true, |ui| {
            kit::prop_choice(
                ui,
                "bolt-spacing",
                "Spacing",
                &mut self.bolt.spacing,
                &[
                    (Spacing::List, Spacing::List.label()),
                    (Spacing::Pitch, Spacing::Pitch.label()),
                    (Spacing::OffsetEnd, Spacing::OffsetEnd.label()),
                ],
            );
            match self.bolt.spacing {
                Spacing::List => {
                    kit::prop_text(ui, "Bolt dist X, mm", &mut self.bolt.spacings);
                }
                Spacing::Pitch => {
                    kit::prop_text(ui, "Pitch, mm", &mut self.bolt.pitch);
                }
                Spacing::OffsetEnd => {
                    kit::prop_text(ui, "Offset end, mm", &mut self.bolt.offset_end);
                }
            }
            if self.bolt.spacing != Spacing::List {
                kit::prop_text(ui, "Count", &mut self.bolt.count);
            }
            kit::prop_text(ui, "Bolt dist Y, mm", &mut self.bolt.row_spacings);
            kit::prop_row(ui, "", |ui| {
                ui.label(
                    egui::RichText::new(
                        "X runs along the line from point 1 to point 2; Y across it, rows \
                         centred on the line. Type 3*100 150 for repeated distances.",
                    )
                    .size(11.0)
                    .color(palette.muted),
                );
            });
        });
        // Its outcome is told in the status bar (`App::status_note`).
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn a_loaded_group_shows_its_own_catalogue_entry_and_repins_only_when_changed() {
        let entry = |designation: &str, diameter: f64, digest: &str| CatalogueFastener {
            designation: designation.into(),
            standard: Some("ISO 4014".into()),
            grade: Some("8.8".into()),
            nominal_diameter_mm: diameter,
            digest: Some(digest.into()),
        };
        let mut panel = form();
        panel.edit_target = Some(OTHER.into());
        panel.pinned_digest = Some("b".into());
        panel.set_catalogue(vec![
            entry("ISO-M12", 12.0, "a"),
            entry("ISO-M16", 16.0, "b"),
        ]);
        assert_eq!(panel.designation, "ISO-M16");
        assert_eq!(panel.pinned_designation.as_deref(), Some("ISO-M16"));
        assert_eq!(panel.standard, "ISO 4014");
        // A pinned definition the catalogue does not list leaves the choice empty.
        panel.pinned_digest = Some("z".into());
        panel.match_pinned();
        assert!(panel.designation.is_empty() && panel.pinned_designation.is_none());
    }

    #[test]
    fn bolt_dist_y_reaches_the_command_as_row_spacings() {
        let mut panel = form();
        panel.row_spacings = "2*75".into();
        let request = edit_request(&panel, [0.0, 0.0, 1.0], PathBuf::from("S"), None).unwrap();
        assert_eq!(request.input.row_spacings_mm, Some(vec![75.0, 75.0]));
        panel.row_spacings = "0".into();
        let request = edit_request(&panel, [0.0, 0.0, 1.0], PathBuf::from("S"), None).unwrap();
        assert_eq!(request.input.row_spacings_mm, Some(Vec::new()));
    }

    #[test]
    fn distances_read_as_detailers_type_them() {
        assert_eq!(
            spacings("3*100 150").unwrap(),
            vec![100.0, 100.0, 100.0, 150.0]
        );
        assert_eq!(spacings("80, 90").unwrap(), vec![80.0, 90.0]);
        assert_eq!(row_spacings("").unwrap(), Vec::<f64>::new());
        assert_eq!(row_spacings("0").unwrap(), Vec::<f64>::new());
        assert_eq!(row_spacings("2*60").unwrap(), vec![60.0, 60.0]);
        for bad in ["0*100", "a", "3*", "1e999", "600*1"] {
            assert!(spacings(bad).is_err(), "{bad}");
        }
    }

    const MAIN: &str = "0197aabb-ccdd-7ebb-9beb-59df63a5fc11";
    const OTHER: &str = "0197aabb-ccdd-7ebb-9beb-59df63a5fc12";

    fn form() -> Panel {
        let mut panel = Panel::empty();
        panel.parts = vec![MAIN.to_owned(), OTHER.to_owned()];
        panel.point1 = Some([100.0, 250.0, 0.0]);
        panel.point2 = Some([600.0, 250.0, 0.0]);
        panel.library = "fasteners.usda".into();
        panel.designation = "SYN-BOLT-12x50".into();
        panel
    }

    #[test]
    fn the_form_uses_typed_spacing_patterns() {
        for (spacing, expected) in [
            (Spacing::List, BoltSpacing::Spacings(vec![150.0])),
            (
                Spacing::Pitch,
                BoltSpacing::Pitch {
                    count: 2,
                    pitch_mm: 150.0,
                },
            ),
            (
                Spacing::OffsetEnd,
                BoltSpacing::OffsetEnd {
                    count: 2,
                    offset_end_mm: 50.0,
                },
            ),
        ] {
            let mut panel = form();
            panel.spacing = spacing;
            panel.rotation = "45".into();
            panel.depth = "-10".into();
            panel.clearance = "1.5".into();
            panel.holes = Holes::Quiet;
            let normal = [0.0, 1.0, 0.0];
            let request =
                edit_request(&panel, normal, PathBuf::from("S"), Some("actor".into())).unwrap();
            let BoltEdit::Create(entry) = request.edit else {
                panic!("the form should create a group");
            };
            assert_eq!(entry.library, "fasteners.usda");
            assert_eq!(entry.designation, "SYN-BOLT-12x50");
            assert_eq!(request.actor.as_deref(), Some("actor"));
            assert_eq!(request.input.point1_mm, [100.0, 250.0, 0.0]);
            assert_eq!(request.input.point2_mm, [600.0, 250.0, 0.0]);
            assert_eq!(
                request.input.parts,
                [
                    ElementId::parse(MAIN).unwrap(),
                    ElementId::parse(OTHER).unwrap()
                ]
            );
            assert_eq!(request.input.spacing, expected);
            assert_eq!(request.input.plane_normal_mm, normal);
            assert_eq!(request.input.rotation_rad, 45_f64.to_radians());
            assert_eq!(request.input.depth_mm, -10.0);
            assert_eq!(request.input.hole_mode, Some(HoleMode::None));
            assert_eq!(request.input.hole_clearance_mm, Some(1.5));
        }
    }

    #[test]
    fn an_incomplete_or_malformed_form_refuses_without_a_command() {
        let refused = |change: &dyn Fn(&mut Panel)| {
            let mut panel = form();
            change(&mut panel);
            edit_request(&panel, [0.0, 0.0, 1.0], PathBuf::from("S"), None)
                .err()
                .unwrap_or_else(|| panic!("the form must refuse"))
        };
        assert!(refused(&|p| p.name = "  ".into()).contains("Name"));
        assert!(refused(&|p| p.name = "x".repeat(MAX_TEXT + 1)).contains("Name"));
        assert!(refused(&|p| p.parts.clear()).contains("Pick the main part"));
        assert!(refused(&|p| p.parts.truncate(1)).contains("Pick the main part"));
        assert!(
            refused(&|p| p.parts = vec![MAIN.to_owned(), MAIN.to_owned()])
                .contains("distinct parts")
        );
        assert!(refused(&|p| p.point1 = None).contains("two points"));
        assert!(refused(&|p| p.point2 = None).contains("two points"));
        assert!(refused(&|p| p.point2 = Some([100.0, 250.0, 0.0])).contains("coincide"));
        assert!(refused(&|p| p.designation = String::new()).contains("Fastener"));
        assert!(refused(&|p| p.offset_start = "wide".into()).contains("Offset start"));
        assert!(refused(&|p| p.on_plane = "wide".into()).contains("On plane"));
        assert!(refused(&|p| p.rotation = "wide".into()).contains("Rotation"));
        assert!(refused(&|p| p.depth = "wide".into()).contains("Depth"));
        assert!(refused(&|p| p.clearance = "wide".into()).contains("Clearance"));
        assert!(refused(&|p| p.spacings = "150,x".into()).contains("Bolt dist X"));
        assert!(refused(&|p| p.spacings = String::new()).contains("Bolt dist X"));
        assert!(refused(&|p| p.row_spacings = "2*".into()).contains("Bolt dist Y"));
        let pitched = |change: &dyn Fn(&mut Panel)| {
            let mut panel = form();
            panel.spacing = Spacing::Pitch;
            change(&mut panel);
            edit_request(&panel, [0.0, 0.0, 1.0], PathBuf::from("S"), None)
                .err()
                .unwrap_or_else(|| panic!("the form must refuse"))
        };
        assert!(pitched(&|p| p.pitch = "wide".into()).contains("Pitch"));
        assert!(pitched(&|p| p.count = "-1".into()).contains("Count"));
        assert!(pitched(&|p| p.count = "2.5".into()).contains("Count"));
        // An engine-level value (a non-positive spacing) reaches the real command.
        assert!(
            edit_request(
                &{
                    let mut panel = form();
                    panel.spacings = "0".into();
                    panel
                },
                [0.0, 0.0, 1.0],
                PathBuf::from("S"),
                None,
            )
            .is_ok()
        );
    }

    #[test]
    fn the_edit_keeps_the_pinned_definition_and_length_unless_repinning() {
        let mut panel = form();
        let id = ElementId::parse("019a7bf0-0000-7000-8000-00000071c001").unwrap();
        panel.edit_target = Some(id.to_string());
        let request =
            |panel: &Panel| edit_request(panel, [0.0, 0.0, 1.0], PathBuf::from("S"), None);
        let edit = request(&panel).unwrap();
        assert_eq!(
            edit.edit,
            BoltEdit::Update {
                target: id,
                repin: None
            }
        );
        assert!(edit.input.length.is_none());

        panel.repin = true;
        panel.library = "fasteners.usda".into();
        assert_eq!(
            request(&panel).unwrap().edit,
            BoltEdit::Update {
                target: id,
                repin: Some(LibraryFastener {
                    library: "fasteners.usda".into(),
                    designation: "SYN-BOLT-12x50".into(),
                    store: None,
                }),
            }
        );
    }

    #[test]
    fn stored_numbers_come_back_without_trailing_zeros() {
        assert_eq!(clean(0.0), "0");
        assert_eq!(clean(150.0), "150");
        assert_eq!(clean(1.5), "1.5");
        assert_eq!(clean(-10.0), "-10");
        assert_eq!(clean(2.25), "2.25");
    }

    #[test]
    fn spec_query_fetches_only_complete_listed_pairs() {
        let mut panel = Panel::empty();
        assert_eq!(panel.spec_query(), None);
        panel.library = "fasteners.usda".into();
        panel.designation = "SYN-BOLT-12x50".into();
        // A designation the loaded listing does not carry fetches nothing: typing never
        // chases half-entered names.
        assert_eq!(panel.spec_query(), None);
        panel.entries = vec!["SYN-BOLT-12x50".into()];
        assert_eq!(
            panel.spec_query(),
            Some(("fasteners.usda".to_owned(), "SYN-BOLT-12x50".to_owned()))
        );
        panel.spec_for = Some(("fasteners.usda".to_owned(), "SYN-BOLT-12x50".to_owned()));
        assert_eq!(panel.spec_query(), None);
        // The trimmed form answers.
        panel.designation = " SYN-BOLT-12x50 ".into();
        assert_eq!(panel.spec_query(), None);
    }

    #[test]
    fn hole_rings_lift_the_plate_local_polygon_by_the_part_placement() {
        // The polygon is local XY on the mid-plane of the plate's local box (0..10 -> 5),
        // carried by the whole placement: a ring centred on local (0,0) on a plate set down at
        // (40, 30, 12) draws at (40, 30, 17) without rotation.
        let part = ElementId::parse("019a7bf0-0000-7000-8000-000000510001").unwrap();
        let mut placements = BTreeMap::new();
        placements.insert(
            part,
            PartPlacement {
                translation_mm: [40.0, 30.0, 12.0],
                orientation_xyzw: [0.0, 0.0, 0.0, 1.0],
            },
        );
        let mut bounds = BTreeMap::new();
        bounds.insert(part, [[-10.0, -5.0, 0.0], [10.0, 5.0, 10.0]]);
        let hole = GeneratedHole {
            part,
            polygon_mm: vec![[0.0, 0.0], [4.0, 0.0], [0.0, 4.0]],
        };
        let rings = hole_world_rings(std::slice::from_ref(&hole), &placements, &bounds);
        assert_eq!(rings.len(), 1);
        assert_eq!(
            rings[0],
            vec![[40.0, 30.0, 17.0], [44.0, 30.0, 17.0], [40.0, 34.0, 17.0]]
        );
        // A quarter turn about +X (a plate standing in the world XZ plane) maps local y to +Z
        // and the local mid-plane z = 5 to world -Y (issue 555 finding 2).
        let half = core::f64::consts::FRAC_1_SQRT_2;
        placements.insert(
            part,
            PartPlacement {
                translation_mm: [40.0, 30.0, 12.0],
                orientation_xyzw: [half, 0.0, 0.0, half],
            },
        );
        let turned = hole_world_rings(&[hole], &placements, &bounds);
        for (got, want) in
            turned[0]
                .iter()
                .zip([[40.0, 25.0, 12.0], [44.0, 25.0, 12.0], [40.0, 25.0, 16.0]])
        {
            for (g, w) in got.iter().zip(want) {
                assert!((g - w).abs() <= 1e-9, "{got:?} != {want:?}");
            }
        }
        // A hole on a part the decision geometry does not carry is skipped whole.
        let stranger = ElementId::parse("019a7bf0-0000-7000-8000-000000510002").unwrap();
        let rings = hole_world_rings(
            &[GeneratedHole {
                part: stranger,
                polygon_mm: vec![[0.0, 0.0]],
            }],
            &placements,
            &bounds,
        );
        assert!(rings.is_empty());
    }

    #[test]
    fn a_bent_plate_gets_no_preview_holes_from_its_shown_mesh_box() {
        // axisrow/BeamCraft#557 review: the commit decides a plate's holes over the authored contour's box,
        // which for a bent plate is the developed (unfolded) outline, while its shown mesh is
        // folded out of plane; the preview leaves a bent plate's holes undecided instead of
        // drawing holes over a box the commit never uses. A flat plate keeps the mesh box,
        // which is the commit's.
        use steel::engine::command::AuthoredPlate;
        use steel::model::command::{BendRecord, BendSpec};
        let flat_id = ElementId::parse(MAIN).unwrap();
        let bent_id = ElementId::parse(OTHER).unwrap();
        let flat = AuthoredPlate {
            id: flat_id,
            name: "Flat".into(),
            class: 0,
            contour_points_mm: vec![
                [0.0, 0.0, 0.0],
                [100.0, 0.0, 0.0],
                [100.0, 200.0, 0.0],
                [0.0, 200.0, 0.0],
            ],
            thickness_mm: 10.0,
            thickness_side: None,
            corners: Vec::new(),
            placement: PartPlacement {
                translation_mm: [0.0; 3],
                orientation_xyzw: [0.0, 0.0, 0.0, 1.0],
            },
            material: None,
            holes_mm: Vec::new(),
            hole_records: Vec::new(),
            cuts: Vec::new(),
            bends: Vec::new(),
        };
        let mut bent = flat.clone();
        bent.id = bent_id;
        bent.name = "Bent".into();
        bent.bends = vec![BendRecord {
            operation_id: beamcraft_model::id::OpId::parse("0197aabb-ccdd-7ebb-9beb-59df63a5fc13")
                .unwrap(),
            spec: BendSpec::Fold {
                a_mm: [0.0, 100.0, 0.0],
                b_mm: [100.0, 100.0, 0.0],
                radius_mm: 8.0,
                angle_rad: core::f64::consts::FRAC_PI_2,
            },
        }];
        let pin = beamcraft_engine::ViewPin::new(
            beamcraft_model::digest::Sha256::digest(b"revision").unwrap(),
            1,
        );
        // The committed-model path the window's snapshot comes from.
        let records = steel::engine::committed::evaluate_committed(
            &[flat.clone(), bent.clone()],
            &steel::engine::command::no_materials,
        )
        .unwrap();
        let snapshot = ViewSnapshot::build(
            pin,
            steel::engine::committed::scene_elements(&records).unwrap(),
            &beamcraft_engine::Limits::default(),
        )
        .unwrap();
        // The shown bent mesh leaves the contour's box: its box is not the commit's.
        let bent_mesh = snapshot
            .mesh(&snapshot.element(&bent_id).unwrap().full.mesh_digest)
            .and_then(|mesh| mesh.local_bounds())
            .unwrap();
        assert_ne!(Some(bent_mesh), bent.local_box_mm());

        let geometry = preview_geometry(&snapshot, &[flat_id, bent_id]);
        assert_eq!(geometry.undecided, BTreeSet::from([bent_id]));
        assert!(!geometry.slabs.contains_key(&bent_id));
        assert_eq!(geometry.slabs.get(&flat_id).copied(), flat.local_box_mm());
        assert!(geometry.placements.contains_key(&bent_id));
        assert!(geometry.members.is_empty());
    }

    #[test]
    fn the_preview_paints_the_row_the_bearings_and_the_hole_rings() {
        let draft = BoltDraft {
            point1: [0.0, 0.0, 0.0],
            point2: [100.0, 0.0, 0.0],
            bearings_mm: vec![[25.0, 0.0, 0.0], [75.0, 0.0, 0.0]],
            holes_mm: vec![vec![[20.0, 5.0, 0.0], [30.0, 5.0, 0.0], [25.0, -4.0, 0.0]]],
        };
        let view = crate::camera::Camera::new([50.0, 0.0, 0.0], 200.0, 268.0 / 184.0)
            .unwrap()
            .view(268.0 / 184.0)
            .unwrap();
        let context = egui::Context::default();
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(268.0, 184.0));
        let output = context.run_ui(Default::default(), |ui| {
            paint_bolt_draft(ui, rect, &view, [0.0; 3], &draft);
        });
        let mut segments = 0;
        let mut dots = 0;
        let mut rings = 0;
        for shape in &output.shapes {
            match &shape.shape {
                egui::Shape::LineSegment { .. } => segments += 1,
                egui::Shape::Circle(circle) if circle.fill != egui::Color32::TRANSPARENT => {
                    dots += 1
                }
                egui::Shape::Path(_) => rings += 1,
                _ => {}
            }
        }
        output.drop_without_applying_deltas();
        // The soft row line, one dot per bearing, the closed hole ring.
        assert_eq!((segments, dots, rings), (1, 2, 1));
    }
}

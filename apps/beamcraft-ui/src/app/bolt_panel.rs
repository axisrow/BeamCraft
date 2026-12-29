// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! The Bolt bench (V19): selects parts, a fastener and two points, previews the row on the
//! active plane, and applies the group and its holes in one verified revision.

use super::{App, PointText};
use crate::camera::View;
use crate::command;
use crate::edit::{Ray, mm_text, pick_in};
use crate::tools::{MAX_TEXT, ToolError};
use beamcraft_commands::bolt::{BoltGroupView, GroupInput, GroupSpec, PinnedFastener};
use beamcraft_commands::worker::{
    self, BoltEdit, CatalogueFastener, ChangedElement, EditBoltGroup, LibraryFastener,
};
use beamcraft_engine::ViewSnapshot;
use beamcraft_engine::query::pick::SnapKind;
use beamcraft_engine::view_clipping::ClipPlane;
use beamcraft_host::control::Cancellation;
use beamcraft_model::command::Placement as PartPlacement;
use beamcraft_model::id::ElementId;
use beamcraft_model::limits::{DIMENSION_CAP_MM, MAX_BOLT_GROUP_SIZE};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use steel::engine::bolt::Bounds;
use steel::engine::bolt::GeneratedHole;
use steel::model::command::BoltSpacing;
use steel::model::fastener::{HoleMode, HoleType, SlotAxis};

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
    /// One group-owned hole record per crossing fastener on every connected part, with 3D bolts.
    #[default]
    Generate,
    /// A hole group: group-owned holes of their own diameter, without any fastener.
    Only,
    /// 3D bolts without cutting holes in the parts.
    Quiet,
}

impl Holes {
    /// The form label.
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Generate => "Bolts with holes",
            Self::Only => "Holes only",
            Self::Quiet => "Bolts only",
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
    /// The form label; `holes` names the distances of a hole group.
    pub(crate) const fn label(self, holes: bool) -> &'static str {
        match self {
            Self::List if holes => "Hole dist X",
            Self::List => "Bolt dist X",
            Self::Pitch => "Pitch",
            Self::OffsetEnd => "Offset end",
        }
    }
}

/// Which authored endpoint of a bolt group a viewport grip drag moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BoltEnd {
    Point1,
    Point2,
}

/// Active viewport drag of a selected bolt group's start (`1`) or end (`2`) handle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct BoltGripDrag {
    pub(super) end: BoltEnd,
    pub(super) original: [f64; 3],
    pub(super) to: [f64; 3],
    pub(super) snap: Option<SnapKind>,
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
    centres_for: Vec<String>,
    centres: Vec<SelectedBoltOverlay>,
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
    /// The loaded group's stored values: a field left alone sends these, not its rounded text.
    stored: Option<GroupSpec>,
    /// The plane normal of the loaded group, kept across the edit (`--plane-normal`); `None`
    /// follows the active work plane, `0,0,1` without one.
    pub(crate) normal: Option<[f64; 3]>,
    /// Whether the update follows a changed library entry (`--repin`).
    pub(crate) repin: bool,
    pub(super) commit_job: Option<Receiver<Result<ChangedElement, ToolError>>>,
    /// `--washer-under-head`, sent explicitly.
    pub(crate) washer_head: bool,
    /// `--washer-under-nut`, sent explicitly.
    pub(crate) washer_nut: bool,
    /// The hole setting.
    pub(crate) holes: Holes,
    /// The hole clearance as typed; empty sends no `--hole-clearance`.
    pub(crate) clearance: String,
    /// A hole group's hole diameter as typed (`--hole-diameter`).
    pub(crate) hole_diameter: String,
    /// Whether the holes are slotted (`--hole-type slotted`) rather than round.
    pub(crate) slotted: bool,
    /// The overall slot length as typed (`--slot-length`).
    pub(crate) slot_length: String,
    /// The slot direction (`--slot-axis`): along the row or across it.
    pub(crate) slot_axis: SlotAxis,
    /// `--on-plane` as typed.
    pub(crate) on_plane: String,
    /// `--rotation-deg` as typed.
    pub(crate) rotation: String,
    /// `--depth` as typed.
    pub(crate) depth: String,
    /// Reach from the seated face, blank for automatic.
    pub(crate) cut_depth: String,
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
    /// Active drag on one of the selected group's endpoint handles (`1` or `2`).
    pub(super) grip_drag: Option<BoltGripDrag>,
    /// True when the Bolt bench was opened via the `Bolt holes` ribbon tool (holes without bolts).
    pub(crate) hole_only_tool: bool,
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
            centres_for: Vec::new(),
            centres: Vec::new(),
            multiple: None,
            spec: None,
            spec_for: None,
            spec_job: None,
            edit_target: None,
            stored: None,
            normal: None,
            repin: false,
            commit_job: None,
            washer_head: true,
            washer_nut: true,
            holes: Holes::default(),
            clearance: String::new(),
            hole_diameter: "22".into(),
            slotted: false,
            slot_length: "40".into(),
            slot_axis: SlotAxis::X,
            on_plane: "0".into(),
            rotation: "0".into(),
            depth: "0".into(),
            cut_depth: String::new(),
            offset_start: "50".into(),
            spacing: Spacing::default(),
            spacings: "150".into(),
            row_spacings: String::new(),
            pitch: "150".into(),
            offset_end: "50".into(),
            count: "2".into(),
            grip_drag: None,
            hole_only_tool: false,
            note: None,
        }
    }
}

/// The committed geometry markers of one selected bolt group: its authored start and end
/// points and its fastener bearings.
pub(super) struct SelectedBoltOverlay {
    pub(super) id: ElementId,
    pub(super) point1_mm: [f64; 3],
    pub(super) point2_mm: [f64; 3],
    pub(super) bearings_mm: Vec<[f64; 3]>,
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
    /// Every listed group pins a fastener, so the fastener can be changed.
    bolts: bool,
    /// Every selected group is a hole group.
    holes: bool,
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
        const HOLE_TYPES: &[(&str, &str)] = &[("round", "Round"), ("slotted", "Slotted")];
        const SLOT_AXES: &[(&str, &str)] =
            &[("x", "Along the row (X)"), ("y", "Across the row (Y)")];
        let [first, rest @ ..] = groups else {
            return None;
        };
        // Bolt settings show only when every group places bolts, the hole diameter only when
        // every group is a hole group; the shape and the position are common to both.
        let bolts = groups.iter().all(|row| row.spec.fastener.is_some());
        let hole_groups = groups.iter().all(|row| row.spec.fastener.is_none());
        type Field = (
            &'static str,
            &'static str,
            fn(&BoltGroupView) -> String,
            &'static [(&'static str, &'static str)],
        );
        let mut fields: Vec<Field> = vec![("Name", "--name", |row| row.name.clone(), &[])];
        if bolts {
            fields.push((
                "Clearance, mm",
                "--hole-clearance",
                |row| row.spec.hole_clearance_mm.map_or_else(String::new, mm_text),
                &[],
            ));
        }
        if hole_groups {
            fields.push((
                "Hole diameter, mm",
                "--hole-diameter",
                |row| row.spec.hole_diameter_mm.map_or_else(String::new, mm_text),
                &[],
            ));
        }
        fields.extend::<[Field; 5]>([
            (
                "On plane, mm",
                "--on-plane",
                |row| mm_text(row.spec.on_plane_mm),
                &[],
            ),
            (
                "Rotation, °",
                "--rotation-deg",
                |row| mm_text(row.spec.rotation_rad.to_degrees()),
                &[],
            ),
            (
                "Depth, mm",
                "--depth",
                |row| mm_text(row.spec.depth_mm),
                &[],
            ),
            (
                "Cut depth, mm",
                "--cut-depth",
                |row| row.spec.cut_depth_mm.map_or_else(String::new, mm_text),
                &[],
            ),
            (
                "Offset start, mm",
                "--offset-start",
                |row| mm_text(row.spec.offset_start_mm),
                &[],
            ),
        ]);
        if bolts {
            fields.extend::<[Field; 3]>([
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
            ]);
        }
        fields.extend::<[Field; 3]>([
            (
                "Hole type",
                "--hole-type",
                |row| row.spec.hole_type.clone(),
                HOLE_TYPES,
            ),
            (
                "Slot length, mm",
                "--slot-length",
                |row| row.spec.slot_length_mm.map_or_else(String::new, mm_text),
                &[],
            ),
            (
                "Slot direction",
                "--slot-axis",
                |row| row.spec.slot_axis.clone().unwrap_or_default(),
                SLOT_AXES,
            ),
        ]);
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
            bolts,
            holes: hole_groups,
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
                .selected_text(self.pattern.map_or("Mixed", |s| s.label(self.holes)))
                .show_ui(ui, |ui| {
                    for spacing in [Spacing::List, Spacing::Pitch, Spacing::OffsetEnd] {
                        self.pattern_edited |= ui
                            .selectable_value(
                                &mut self.pattern,
                                Some(spacing),
                                spacing.label(self.holes),
                            )
                            .changed();
                    }
                });
        });
        if let Some(pattern) = self.pattern {
            let (label, value) = match pattern {
                Spacing::List if self.holes => ("Hole dist X, mm", &mut self.spacings),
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
        if self.bolts {
            crate::kit::prop_check(ui, "Change fastener", &mut self.repin);
        }
        if self.repin && self.bolts {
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
            cut_depth_mm: spec.cut_depth_mm,
            depth_mm: spec.depth_mm,
            offset_start_mm: spec.offset_start_mm,
            spacing: original_spacing.clone(),
            row_spacings_mm: None,
            washer_under_head: Some(spec.washer_under_head),
            washer_under_nut: Some(spec.washer_under_nut),
            length: None,
            hole_mode: HoleMode::from_token(&spec.hole_mode),
            hole_clearance_mm: spec.hole_clearance_mm,
            hole_diameter_mm: spec.hole_diameter_mm,
            hole_type: Some(spec.hole_type()),
        };
        let original = input.clone();
        let mut name = group.name.clone();
        let (mut typed_type, mut typed_length, mut typed_axis) = (None, None, None);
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
                "--cut-depth" => {
                    input.cut_depth_mm = if value.is_empty() {
                        None
                    } else {
                        Some(number(field.label, value)?)
                    }
                }
                "--offset-start" => input.offset_start_mm = number(field.label, value)?,
                "--washer-under-head" => input.washer_under_head = Some(boolean()?),
                "--washer-under-nut" => input.washer_under_nut = Some(boolean()?),
                "--hole-mode" => {
                    input.hole_mode =
                        Some(HoleMode::from_token(value).ok_or("Choose a hole mode.")?)
                }
                "--hole-diameter" => input.hole_diameter_mm = Some(number(field.label, value)?),
                "--hole-type" => typed_type = Some(value == "slotted"),
                "--slot-length" => typed_length = Some(number(field.label, value)?),
                "--slot-axis" => {
                    typed_axis =
                        Some(SlotAxis::from_token(value).ok_or("Choose a slot direction.")?)
                }
                _ => return Err("The selected bolt property is unavailable.".into()),
            }
        }
        // The shape combines the typed type, length and direction with the stored ones.
        if typed_type.is_some() || typed_length.is_some() || typed_axis.is_some() {
            let (stored_length, stored_axis) = match group.spec.hole_type() {
                HoleType::Slotted { length_mm, axis } => (Some(length_mm), Some(axis)),
                HoleType::Round => (None, None),
            };
            let slotted = typed_type.unwrap_or(stored_length.is_some());
            input.hole_type = Some(if slotted {
                HoleType::Slotted {
                    length_mm: typed_length
                        .or(stored_length)
                        .ok_or("Slot length, mm: enter the overall slot length.")?,
                    axis: typed_axis.or(stored_axis).unwrap_or(SlotAxis::X),
                }
            } else {
                HoleType::Round
            });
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
            // The group's own value stands behind its rounded text, but only in its own pattern.
            let stored = (panel.spacing == pattern).then_some(spec.spacing_value_mm);
            input.spacing = match pattern {
                Spacing::List => {
                    let text = keep(&self.spacings, &panel.spacings)?;
                    BoltSpacing::Spacings(if panel.spacing == pattern && text == panel.spacings {
                        spec.spacings_mm.clone()
                    } else {
                        spacings(&text, self.holes)?
                    })
                }
                Spacing::Pitch => BoltSpacing::Pitch {
                    pitch_mm: typed_or_stored("Pitch", &keep(&self.pitch, &panel.pitch)?, stored)?,
                    count: count("Count", &keep(&self.count, &panel.count)?)?,
                },
                Spacing::OffsetEnd => BoltSpacing::OffsetEnd {
                    offset_end_mm: typed_or_stored(
                        "Offset end",
                        &keep(&self.end, &panel.offset_end)?,
                        stored,
                    )?,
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

    // As for other numeric fields, a displayed list can hide decimals. Both the count
    // controls and the worker request must use the same, unrounded distances.
    fn column_gaps(&self) -> Result<Vec<f64>, String> {
        if let Some(spec) = &self.stored
            && self.spacings.trim() == format_distances(&spec.spacings_mm)
        {
            return Ok(spec.spacings_mm.clone());
        }
        spacings(&self.spacings, self.holes == Holes::Only)
    }

    fn row_gaps(&self) -> Result<Vec<f64>, String> {
        if let Some(spec) = &self.stored
            && self.row_spacings.trim() == format_distances(&spec.row_spacings_mm)
        {
            return Ok(spec.row_spacings_mm.clone());
        }
        row_spacings(&self.row_spacings, self.holes == Holes::Only)
    }

    fn discard_changes(&mut self, id: &str) {
        if !self.busy()
            && self.edit_target.as_deref() == Some(id)
            && let Some(listed) = self.group(id).cloned()
        {
            self.grip_drag = None;
            self.load_group(&listed);
        }
    }

    /// Counts are a view of the command's lists. There is no separate layout to synchronise
    /// after a text edit, a selection change, a refusal, or undo.
    fn layout_controls(&mut self, ui: &mut egui::Ui) {
        let x = self.column_gaps().ok();
        let y = self.row_gaps().ok();
        let columns = axis_count(x.as_deref());
        let rows = axis_count(y.as_deref());
        let next_x = axis_control(ui, "Columns (X)", x.as_deref(), rows);
        let next_y = axis_control(ui, "Rows (Y)", y.as_deref(), columns);
        if let Some(value) = next_x {
            self.spacings = value;
            self.note = None;
        } else if let Some(value) = next_y {
            self.row_spacings = value;
            self.note = None;
        }
        let caption = match (columns, rows) {
            (None, _) => Err("Check X distances"),
            (_, None) => Err("Check Y distances"),
            (Some(nx), Some(ny)) => {
                let total = nx.saturating_mul(ny);
                if total > MAX_BOLT_GROUP_SIZE {
                    Err("Too many bolts")
                } else {
                    Ok(format!("{nx} × {ny} = {total}"))
                }
            }
        };
        let saved = self.stored.as_ref().is_some_and(|s| {
            s.spacing_mode == "spacings"
                && x.as_ref() == Some(&s.spacings_mm)
                && y.as_ref() == Some(&s.row_spacings_mm)
        });
        let label = if saved { "Saved bolts" } else { "Draft bolts" };
        match caption {
            Ok(text) => crate::kit::prop_info(ui, label, Some(&text), ""),
            Err(reason) => crate::kit::prop_row(ui, label, |ui| {
                ui.colored_label(super::RED, reason);
            }),
        }
    }

    /// Whether a bolt endpoint grip holds the primary pointer drag.
    pub(crate) fn holds_pointer(&self) -> bool {
        self.grip_drag.is_some()
    }

    fn group(&self, id: &str) -> Option<&BoltGroupView> {
        let id = ElementId::parse(id).ok()?;
        self.groups.iter().find(|group| group.id == id)
    }

    pub(super) fn has_revision(&self, snapshot: &ViewSnapshot) -> bool {
        self.groups_base
            .as_ref()
            .is_some_and(|base| base.manifest_digest == snapshot.pin().revision().to_string())
    }

    /// The selected groups' committed endpoints and bearings, pinned to the revision being drawn.
    pub(super) fn selected_centres(
        &mut self,
        ids: &[String],
        snapshot: &ViewSnapshot,
    ) -> &[SelectedBoltOverlay] {
        if !self.has_revision(snapshot) {
            return &[];
        }
        if self.centres_for != ids {
            self.centres = ids
                .iter()
                .filter_map(|id| {
                    let group = self.group(id)?;
                    Some(SelectedBoltOverlay {
                        id: group.id,
                        point1_mm: group.spec.point1_mm,
                        point2_mm: group.spec.point2_mm,
                        bearings_mm: group.spec.placed().ok()?.bearings_mm,
                    })
                })
                .collect();
            self.centres_for = ids.to_vec();
        }
        &self.centres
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

    /// Enters clean creation mode on the Bolt bench, discarding any loaded selection edit state.
    pub(super) fn enter_create(&mut self, hole_only: bool) {
        self.exit_edit();
        self.hole_only_tool = hole_only;
        if hole_only {
            self.holes = Holes::Only;
            self.name = "Holes".into();
        } else {
            self.holes = Holes::Generate;
            self.name = "Bolt group".into();
        }
        self.form_for = None;
        self.grip_drag = None;
        self.note = None;
        if self.designation.is_empty()
            && let Some(first) = self.catalogue.first()
        {
            self.designation = first.designation.clone();
            self.standard = standard_name(first);
        }
    }

    /// Returns the bench to the create flow: the edit target and the stored plane normal go,
    /// the library fields and their listing stay.
    fn exit_edit(&mut self) {
        self.edit_target = None;
        self.stored = None;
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
        self.cut_depth.clear();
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
        self.slotted = fresh.slotted;
        self.slot_axis = fresh.slot_axis;
    }

    /// Fills the edit form from a placed group's stored values.
    pub(crate) fn load_group(&mut self, listing: &BoltGroupView) {
        let spec = &listing.spec;
        self.edit_target = Some(listing.id.to_string());
        self.stored = Some(spec.clone());
        self.parts = listing.parts.iter().map(ToString::to_string).collect();
        self.parts_done = true;
        self.pinned_designation = None;
        self.library.clear();
        if spec.fastener.is_none() {
            self.standard.clear();
            self.designation.clear();
        }
        self.pinned_digest = spec.fastener.map(|digest| digest.to_string());
        self.fastener_touched = false;
        self.repin = false;
        self.match_pinned();
        self.point1 = Some(spec.point1_mm);
        self.point2 = Some(spec.point2_mm);
        self.normal = Some(spec.plane_normal_mm);
        self.name = listing.name.clone();
        self.rotation = mm_text(spec.rotation_rad.to_degrees());
        self.on_plane = mm_text(spec.on_plane_mm);
        self.depth = mm_text(spec.depth_mm);
        self.cut_depth = spec.cut_depth_mm.map_or_else(String::new, mm_text);
        self.offset_start = mm_text(spec.offset_start_mm);
        self.count = (spec.spacings_mm.len().saturating_add(1)).to_string();
        self.spacings = format_distances(&spec.spacings_mm);
        match spec.spacing_mode.as_str() {
            "pitch" => {
                self.spacing = Spacing::Pitch;
                self.pitch = mm_text(spec.spacing_value_mm);
            }
            "offset_end" => {
                self.spacing = Spacing::OffsetEnd;
                self.offset_end = mm_text(spec.spacing_value_mm);
            }
            _ => {
                self.spacing = Spacing::List;
            }
        }
        self.row_spacings = format_distances(&spec.row_spacings_mm);
        self.washer_head = spec.washer_under_head;
        self.washer_nut = spec.washer_under_nut;
        self.holes = match HoleMode::from_token(&spec.hole_mode) {
            Some(HoleMode::None) => Holes::Quiet,
            Some(HoleMode::Only) => Holes::Only,
            _ => Holes::Generate,
        };
        self.clearance = spec.hole_clearance_mm.map_or_else(String::new, mm_text);
        if let Some(diameter) = spec.hole_diameter_mm {
            self.hole_diameter = mm_text(diameter);
        }
        match spec.hole_type() {
            HoleType::Round => self.slotted = false,
            HoleType::Slotted { length_mm, axis } => {
                self.slotted = true;
                self.slot_length = mm_text(length_mm);
                self.slot_axis = axis;
            }
        }
        self.note = None;
    }
}

/// The standard an entry is listed under; an entry without one is listed as unspecified.
pub(super) fn standard_name(entry: &CatalogueFastener) -> String {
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
        mm_text(entry.nominal_diameter_mm),
        entry.designation
    )
}

/// Formats stored distances back into compact detailer notation, grouping equal consecutive
/// distances as `n*v` (for example `[80.0, 80.0]` as `2*80`).
fn format_distances(values: &[f64]) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut current: Option<(String, usize)> = None;
    let push_run = |parts: &mut Vec<String>, text: String, run: usize| {
        if run > 1 {
            parts.push(format!("{run}*{text}"));
        } else {
            parts.push(text);
        }
    };
    for &value in values {
        let text = mm_text(value);
        match &mut current {
            Some((prev, run)) if *prev == text => *run = run.saturating_add(1),
            Some((prev, run)) => {
                let finished = std::mem::replace(prev, text);
                let count = std::mem::replace(run, 1);
                push_run(&mut parts, finished, count);
            }
            None => current = Some((text, 1)),
        }
    }
    if let Some((text, run)) = current {
        push_run(&mut parts, text, run);
    }
    parts.join(" ")
}

/// One typed number of the form: a finite decimal, as the command takes it.
pub(super) fn number(label: &'static str, value: &str) -> Result<f64, String> {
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

/// The number a field names. One that still shows `stored` as [`mm_text`] wrote it keeps the
/// exact stored value, so the three decimals on the screen never reach the model.
fn typed_or_stored(label: &'static str, text: &str, stored: Option<f64>) -> Result<f64, String> {
    match stored {
        Some(value) if text.trim() == mm_text(value) => Ok(value),
        _ => number(label, text),
    }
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

/// The distances along the row line (Bolt or Hole dist X, as `holes` says): empty or 0 is
/// one fastener or hole per row.
fn spacings(value: &str, holes: bool) -> Result<Vec<f64>, String> {
    let parsed = distances(if holes { "Hole dist X" } else { "Bolt dist X" }, value)?;
    Ok(if parsed == [0.0] { Vec::new() } else { parsed })
}

/// The distances between the rows across the line (Bolt or Hole dist Y): empty or 0 is one
/// row.
fn row_spacings(value: &str, holes: bool) -> Result<Vec<f64>, String> {
    let parsed = distances(if holes { "Hole dist Y" } else { "Bolt dist Y" }, value)?;
    Ok(if parsed == [0.0] { Vec::new() } else { parsed })
}

fn axis_count(gaps: Option<&[f64]>) -> Option<usize> {
    let gaps = gaps?;
    gaps.iter()
        .all(|&v| v > 0.0 && v <= DIMENSION_CAP_MM)
        .then_some(gaps.len().saturating_add(1))
}

/// Only repeat an explicit, uniform pitch. Never guess a first distance, flatten unequal
/// intervals or round a stored value when changing the number of intervals.
fn stepped_gaps(gaps: &[f64], other: usize, add: bool) -> Option<String> {
    let &pitch = gaps.first()?;
    let count = axis_count(Some(gaps))?;
    if other == 0 || gaps.iter().any(|&v| v != pitch) {
        return None;
    }
    let next = if add {
        count.checked_add(1)?
    } else {
        count.checked_sub(1)?
    };
    if add && next.saturating_mul(other) > MAX_BOLT_GROUP_SIZE {
        return None;
    }
    let step = if pitch < 1e-6 {
        format!("{pitch:e}")
    } else {
        pitch.to_string()
    };
    Some(match next.saturating_sub(1) {
        0 => String::new(),
        1 => step,
        n => format!("{n}*{step}"),
    })
}

fn axis_control(
    ui: &mut egui::Ui,
    label: &str,
    gaps: Option<&[f64]>,
    other: Option<usize>,
) -> Option<String> {
    use crate::theme::Palette;
    let count = axis_count(gaps);
    let step = |add| stepped_gaps(gaps?, other?, add);
    let less = step(false);
    let more = step(true);
    let disabled = match (count, other) {
        (None, _) | (_, None) => "Correct the distances below.".to_owned(),
        (Some(1), _) => "Enter the first distance below to repeat it.".to_owned(),
        _ if less.is_none() => "Edit unequal distances in the list below.".to_owned(),
        _ => format!("The group limit is {MAX_BOLT_GROUP_SIZE} bolts."),
    };
    crate::kit::prop_row(ui, label, |ui| {
        // The inspector can grow to the left as catalogue fields arrive. Keep both
        // targets at the same distance from the window edge while the list loads.
        let width = 32.0;
        let value_width = 40.0;
        ui.add_space((ui.available_width() - 2.0 * width - value_width).max(0.0));
        let button = |ui: &mut egui::Ui, symbol: &str, tip: &str, text: Option<String>| {
            let palette = Palette::current(ui);
            let enabled = text.is_some() && ui.is_enabled();
            let response = ui.add_enabled(
                enabled,
                egui::Button::new(symbol)
                    .min_size(egui::vec2(width, 22.0))
                    .fill(palette.head)
                    .stroke(egui::Stroke::new(1.0, palette.rule)),
            );
            let help = format!("{tip} · {label}");
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, &help));
            response
                .on_hover_text(help)
                .on_disabled_hover_text(&disabled)
                .clicked()
                .then_some(text)
                .flatten()
        };
        let minus = button(ui, "−", "Remove one", less);
        let value = count.map_or_else(|| "—".into(), |n| n.to_string());
        ui.add_sized([value_width, 22.0], egui::Label::new(value));
        let plus = button(ui, "+", "Repeat the spacing", more);
        minus.or(plus)
    })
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
    if panel.parts.is_empty() {
        return Err("Pick the main part in the model view.".into());
    }
    for (index, part) in panel.parts.iter().enumerate() {
        if panel
            .parts
            .iter()
            .skip(index + 1)
            .any(|other| other == part)
        {
            return Err("A group connects distinct parts; pick a different secondary part.".into());
        }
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
    let stored = panel.stored.as_ref();
    let offset_start_mm = typed_or_stored(
        "Offset start",
        &panel.offset_start,
        stored.map(|spec| spec.offset_start_mm),
    )?;
    let on_plane_mm = typed_or_stored(
        "On plane",
        &panel.on_plane,
        stored.map(|spec| spec.on_plane_mm),
    )?;
    let rotation_rad = match stored.map(|spec| spec.rotation_rad) {
        Some(angle) if panel.rotation.trim() == mm_text(angle.to_degrees()) => angle,
        _ => number("Rotation", &panel.rotation)?.to_radians(),
    };
    let depth_mm = typed_or_stored("Depth", &panel.depth, stored.map(|spec| spec.depth_mm))?;
    let hole_group = panel.holes == Holes::Only;
    let hole_clearance_mm = match panel.clearance.trim() {
        _ if hole_group => None,
        "" => None,
        value => Some(typed_or_stored(
            "Clearance",
            value,
            stored.and_then(|spec| spec.hole_clearance_mm),
        )?),
    };
    let hole_diameter_mm = if hole_group {
        Some(typed_or_stored(
            "Hole diameter",
            &panel.hole_diameter,
            stored.and_then(|spec| spec.hole_diameter_mm),
        )?)
    } else {
        None
    };
    let hole_type = if panel.slotted && panel.holes != Holes::Quiet {
        HoleType::Slotted {
            length_mm: typed_or_stored(
                "Slot length",
                &panel.slot_length,
                stored.and_then(|spec| spec.slot_length_mm),
            )?,
            axis: panel.slot_axis,
        }
    } else {
        HoleType::Round
    };
    let spaced = |mode: &str| {
        stored
            .filter(|spec| spec.spacing_mode == mode)
            .map(|spec| spec.spacing_value_mm)
    };
    let spacing = match panel.spacing {
        Spacing::List => BoltSpacing::Spacings(panel.column_gaps()?),
        Spacing::Pitch => BoltSpacing::Pitch {
            pitch_mm: typed_or_stored("Pitch", &panel.pitch, spaced("pitch"))?,
            count: count("Count", &panel.count)?,
        },
        Spacing::OffsetEnd => BoltSpacing::OffsetEnd {
            offset_end_mm: typed_or_stored("Offset end", &panel.offset_end, spaced("offset_end"))?,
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
            cut_depth_mm: match panel.cut_depth.trim() {
                "" => None,
                text => Some(typed_or_stored(
                    "Cut depth",
                    text,
                    stored.and_then(|spec| spec.cut_depth_mm),
                )?),
            },
            offset_start_mm,
            spacing,
            row_spacings_mm: Some(panel.row_gaps()?),
            washer_under_head: Some(panel.washer_head),
            washer_under_nut: Some(panel.washer_nut),
            length: None,
            hole_mode: Some(match panel.holes {
                Holes::Generate => HoleMode::Generate,
                Holes::Only => HoleMode::Only,
                Holes::Quiet => HoleMode::None,
            }),
            hole_clearance_mm,
            hole_diameter_mm,
            hole_type: Some(hole_type),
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
    // A hole group names no fastener.
    let hole_group = panel.holes == Holes::Only;
    let edit = match panel.edit_target.as_deref() {
        None if hole_group => BoltEdit::Create(None),
        None => BoltEdit::Create(Some(checked_fastener(panel)?)),
        Some(target) => BoltEdit::Update {
            target: ElementId::parse(target)
                .map_err(|_| "The loaded group has an invalid identity.".to_owned())?,
            repin: (panel.repin && !hole_group)
                .then(|| checked_fastener(panel))
                .transpose()?,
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

/// The preview the Bolt bench and the bolt properties form draw for the form as filled: the
/// row line, a marker at every fastener bearing and the outline of every candidate hole, all
/// world millimetres. Offending bolts and holes (extending outside a plate, overlapping each
/// other, or missing the connected parts) are flagged so the viewport highlights them in red.
pub(crate) struct BoltDraft {
    /// The row's first point.
    pub(crate) point1: [f64; 3],
    /// The row's second point.
    pub(crate) point2: [f64; 3],
    /// The bearing point of every fastener the row places.
    pub(crate) bearings_mm: Vec<[f64; 3]>,
    /// Per-bearing flag aligned with [`Self::bearings_mm`]: `true` when the fastener misses the
    /// parts or generates an invalid hole.
    pub(crate) invalid_bearings: Vec<bool>,
    /// Every candidate hole as its world circle polygon at the plate's mid-plane height.
    pub(crate) holes_mm: Vec<Vec<[f64; 3]>>,
    /// Per-hole flag aligned with [`Self::holes_mm`]: `true` when the hole protrudes outside its
    /// plate or overlaps another hole.
    pub(crate) invalid_holes: Vec<bool>,
    /// A short diagnostic hint when the preview detects invalid geometry.
    pub(crate) warning: Option<String>,
}

/// The picked parts' geometry the preview's hole decision reads, as the snapshot on screen
/// reports it.
struct PreviewGeometry {
    /// Every decided part's element-local box (the box of its own mesh before placement: for a
    /// flat plate the contour extents and the material band of its thickness side, the same
    /// box the commit's adapter decides in).
    slabs: BTreeMap<ElementId, Bounds>,
    /// Every flat plate's 2D outer outline segments in element-local XY, with interior hole
    /// loops excluded so editing an existing group never collides with its own previous holes.
    outlines: BTreeMap<ElementId, Vec<[[f64; 2]; 2]>>,
    /// Conservative world-space bounds of every shown part, for crossing checks.
    world_bounds: BTreeMap<ElementId, Bounds>,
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

/// Extracts the 2D outer boundary segments of a flat plate from its validated `BCMESH01` blob
/// and face table: boundary edges of the `:f.z1` top cap that are not shared with a hole wall
/// (`cut:f.h*` or `:f.c*`). Falls back to the four sides of `slab` if no cap loop is found.
fn plate_outer_segments(
    mesh: &beamcraft_engine::query::mesh::MeshEntry,
    face_table: &[String],
    slab: Bounds,
) -> Vec<[[f64; 2]; 2]> {
    let fallback = || {
        let [[x0, y0, _], [x1, y1, _]] = slab;
        vec![
            [[x0, y0], [x1, y0]],
            [[x1, y0], [x1, y1]],
            [[x1, y1], [x0, y1]],
            [[x0, y1], [x0, y0]],
        ]
    };
    let parsed = (|| -> Option<Vec<[[f64; 2]; 2]>> {
        let bytes = mesh.bytes();
        let read_u16 = |off: usize| -> Option<u16> {
            Some(u16::from_le_bytes(
                bytes.get(off..off.checked_add(2)?)?.try_into().ok()?,
            ))
        };
        let read_u32 = |off: usize| -> Option<u32> {
            Some(u32::from_le_bytes(
                bytes.get(off..off.checked_add(4)?)?.try_into().ok()?,
            ))
        };
        let read_f64 = |off: usize| -> Option<f64> {
            Some(f64::from_bits(u64::from_le_bytes(
                bytes.get(off..off.checked_add(8)?)?.try_into().ok()?,
            )))
        };
        let v = usize::try_from(mesh.vertex_count()).ok()?;
        let t = usize::try_from(mesh.triangle_count()).ok()?;
        let mut vertices = Vec::with_capacity(v);
        for idx in 0..v {
            let base = 32usize.checked_add(idx.checked_mul(24)?)?;
            vertices.push([read_f64(base)?, read_f64(base.checked_add(8)?)?]);
        }
        let index_start = 32usize.checked_add(v.checked_mul(24)?)?;
        let indices_padded = (t.checked_mul(12)?.checked_add(7)?) & !7;
        let face_start = index_start.checked_add(indices_padded)?;
        let mut hole_edges = BTreeSet::new();
        let mut cap_edges = Vec::new();
        let mut cap_set = BTreeSet::new();
        for tri in 0..t {
            let tri_off = index_start.checked_add(tri.checked_mul(12)?)?;
            let a = read_u32(tri_off)?;
            let b = read_u32(tri_off.checked_add(4)?)?;
            let c = read_u32(tri_off.checked_add(8)?)?;
            let face_idx = usize::from(read_u16(face_start.checked_add(tri.checked_mul(2)?)?)?);
            let face_name = face_table.get(face_idx).map_or("", String::as_str);
            if face_name.starts_with("cut:f.h") || face_name.contains(":f.c") {
                for (u, w) in [(a, b), (b, c), (c, a)] {
                    hole_edges.insert((u.min(w), u.max(w)));
                }
            } else if face_name.ends_with(":f.z1") {
                for edge in [(a, b), (b, c), (c, a)] {
                    cap_edges.push(edge);
                    cap_set.insert(edge);
                }
            }
        }
        let mut segments = Vec::new();
        for (u, w) in cap_edges {
            if !cap_set.contains(&(w, u)) && !hole_edges.contains(&(u.min(w), u.max(w))) {
                let pu = *vertices.get(usize::try_from(u).ok()?)?;
                let pw = *vertices.get(usize::try_from(w).ok()?)?;
                if (pu[0] - pw[0]).hypot(pu[1] - pw[1]) > 1e-9 {
                    segments.push([pu, pw]);
                }
            }
        }
        (!segments.is_empty()).then_some(segments)
    })();
    parsed.unwrap_or_else(fallback)
}

fn point_segment_dist_sq(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let [dx, dy] = [b[0] - a[0], b[1] - a[1]];
    let len_sq = dx * dx + dy * dy;
    let t = if len_sq <= 1e-18 {
        0.0
    } else {
        ((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len_sq
    }
    .clamp(0.0, 1.0);
    let [qx, qy] = [a[0] + t * dx, a[1] + t * dy];
    (p[0] - qx).powi(2) + (p[1] - qy).powi(2)
}

fn segments_intersect_2d(a1: [f64; 2], a2: [f64; 2], b1: [f64; 2], b2: [f64; 2]) -> bool {
    let min_max = |p: [f64; 2], q: [f64; 2], axis: usize| {
        let pv = p.get(axis).copied().unwrap_or(0.0);
        let qv = q.get(axis).copied().unwrap_or(0.0);
        (pv.min(qv), pv.max(qv))
    };
    let (ax0, ax1) = min_max(a1, a2, 0);
    let (bx0, bx1) = min_max(b1, b2, 0);
    let (ay0, ay1) = min_max(a1, a2, 1);
    let (by0, by1) = min_max(b1, b2, 1);
    if ax1 < bx0 - 1e-7 || bx1 < ax0 - 1e-7 || ay1 < by0 - 1e-7 || by1 < ay0 - 1e-7 {
        return false;
    }
    if point_segment_dist_sq(a1, b1, b2) <= 1e-10
        || point_segment_dist_sq(a2, b1, b2) <= 1e-10
        || point_segment_dist_sq(b1, a1, a2) <= 1e-10
        || point_segment_dist_sq(b2, a1, a2) <= 1e-10
    {
        return true;
    }
    let cross = |o: [f64; 2], p: [f64; 2], q: [f64; 2]| {
        (p[0] - o[0]) * (q[1] - o[1]) - (p[1] - o[1]) * (q[0] - o[0])
    };
    let d1 = cross(a1, a2, b1);
    let d2 = cross(a1, a2, b2);
    let d3 = cross(b1, b2, a1);
    let d4 = cross(b1, b2, a2);
    ((d1 > 0.0 && d2 < 0.0) || (d1 < 0.0 && d2 > 0.0))
        && ((d3 > 0.0 && d4 < 0.0) || (d3 < 0.0 && d4 > 0.0))
}

fn point_strictly_inside_outline(p: [f64; 2], outer: &[[[f64; 2]; 2]]) -> bool {
    let mut inside = false;
    let [px, py] = p;
    for &[a, b] in outer {
        if point_segment_dist_sq(p, a, b) <= 1e-8 {
            return false;
        }
        let ([ax, ay], [bx, by]) = (a, b);
        if (ay > py) != (by > py) {
            let x_at = ax + (py - ay) * (bx - ax) / (by - ay);
            if px < x_at {
                inside = !inside;
            }
        }
    }
    inside
}

fn hole_fits_plate(polygon: &[[f64; 2]], outer: &[[[f64; 2]; 2]]) -> bool {
    if polygon.len() < 3 || outer.is_empty() {
        return false;
    }
    if !polygon
        .iter()
        .all(|&pt| point_strictly_inside_outline(pt, outer))
    {
        return false;
    }
    for (idx, &p1) in polygon.iter().enumerate() {
        let Some(&p2) = polygon.get((idx + 1) % polygon.len()) else {
            continue;
        };
        if outer
            .iter()
            .any(|&[a, b]| segments_intersect_2d(p1, p2, a, b))
        {
            return false;
        }
    }
    true
}

fn polygons_overlap_2d(poly_a: &[[f64; 2]], poly_b: &[[f64; 2]]) -> bool {
    let edges = |poly: &[[f64; 2]]| -> Vec<[[f64; 2]; 2]> {
        poly.iter()
            .enumerate()
            .filter_map(|(i, &p1)| poly.get((i + 1) % poly.len()).map(|&p2| [p1, p2]))
            .collect()
    };
    let ea = edges(poly_a);
    let eb = edges(poly_b);
    for &[a1, a2] in &ea {
        for &[b1, b2] in &eb {
            if segments_intersect_2d(a1, a2, b1, b2) {
                return true;
            }
        }
    }
    poly_a
        .first()
        .is_some_and(|&p| point_strictly_inside_outline(p, &eb))
        || poly_b
            .first()
            .is_some_and(|&p| point_strictly_inside_outline(p, &ea))
}

fn local_vector(placement: &PartPlacement, world: [f64; 3]) -> [f64; 3] {
    let [qx, qy, qz, qw] = placement.orientation_xyzw;
    beamcraft_engine::solid::rotate_vector(world, [-qx, -qy, -qz, qw])
}

fn local_point(placement: &PartPlacement, world: [f64; 3]) -> [f64; 3] {
    let [tx, ty, tz] = placement.translation_mm;
    local_vector(placement, [world[0] - tx, world[1] - ty, world[2] - tz])
}

fn ray_crosses_box(
    origin: &[f64; 3],
    axis: &[f64; 3],
    bounds: &Bounds,
    cut_depth: Option<f64>,
) -> bool {
    let [low_axis, high_axis] = *bounds;
    let mut enter = f64::NEG_INFINITY;
    let mut exit = f64::INFINITY;
    for ((d, at), (low, high)) in axis
        .iter()
        .zip(origin.iter())
        .zip(low_axis.iter().zip(high_axis.iter()))
    {
        let (at, low, high, d) = (*at, *low, *high, *d);
        if d.abs() < 1e-12 {
            if at < low || at > high {
                return false;
            }
        } else {
            let mut near = (low - at) / d;
            let mut far = (high - at) / d;
            if near > far {
                core::mem::swap(&mut near, &mut far);
            }
            enter = enter.max(near);
            exit = exit.min(far);
        }
    }
    exit.is_finite()
        && match cut_depth {
            Some(depth) => {
                exit > enter && enter >= -depth * 0.5 - 1e-6 && exit <= depth * 0.5 + 1e-6
            }
            None => exit > enter.max(0.0),
        }
}

/// Reads [`PreviewGeometry`] for the picked parts. The hole decision carries any placement
/// rotation into the element-local frame and refuses a member, as the commit's does (issue 555
/// finding 2). A part whose mesh the snapshot does not carry is left out, so the decision
/// refuses it as unreachable and the preview draws nothing.
fn preview_geometry(snapshot: &ViewSnapshot, parts: &[ElementId]) -> PreviewGeometry {
    let mut geometry = PreviewGeometry {
        slabs: BTreeMap::new(),
        outlines: BTreeMap::new(),
        world_bounds: BTreeMap::new(),
        placements: BTreeMap::new(),
        members: BTreeSet::new(),
        undecided: BTreeSet::new(),
    };
    for part in parts {
        let Some(entry) = snapshot.element(part) else {
            continue;
        };
        if let Ok(bounds) = snapshot.element_bounds(part) {
            geometry.world_bounds.insert(
                *part,
                [bounds.min.map(f64::from), bounds.max.map(f64::from)],
            );
        }
        if steel::kernel::ruled::is_loft_face_table(&entry.full_face_table) {
            geometry.undecided.insert(*part);
        } else if let Some(mesh) = snapshot.mesh(&entry.full.mesh_digest)
            && let Some(local) = mesh.local_bounds()
        {
            if !entry.kind.is_linear_member() {
                geometry.outlines.insert(
                    *part,
                    plate_outer_segments(mesh, &entry.full_face_table, local),
                );
            }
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
/// scene beneath untouched. Valid bearings and holes draw in the link accent; invalid ones
/// (protruding outside a plate, overlapping another hole, or missing the parts) draw in the
/// theme's error red so the user sees which fields to adjust.
pub(crate) fn paint_bolt_draft(
    ui: &egui::Ui,
    rect: egui::Rect,
    view: &View,
    origin: [f64; 3],
    draft: &BoltDraft,
) {
    paint_bolt_draft_clipped(ui, rect, view, origin, draft, &[]);
}

/// Paints [`BoltDraft`] clipped against active view cut planes.
pub(super) fn paint_bolt_draft_clipped(
    ui: &egui::Ui,
    rect: egui::Rect,
    view: &View,
    origin: [f64; 3],
    draft: &BoltDraft,
    planes: &[ClipPlane],
) {
    let visible = |point: [f64; 3]| planes.iter().all(|plane| plane.distance(point) >= 0.0);
    let project = |point: [f64; 3]| {
        visible(point)
            .then(|| crate::grid::project(point, rect, view, origin))
            .flatten()
    };
    let painter = ui.painter_at(rect);
    let palette = crate::theme::Palette::current(ui);
    let ok_color = palette.link;
    let err_color = palette.error;
    let ok_stroke = egui::Stroke::new(1.5, ok_color);
    let err_stroke = egui::Stroke::new(2.0, err_color);
    for (idx, hole) in draft.holes_mm.iter().enumerate() {
        let bad = draft.invalid_holes.get(idx).copied().unwrap_or(false);
        let mut ring = hole.iter().filter_map(|p| project(*p)).collect::<Vec<_>>();
        if ring.len() == hole.len() && ring.len() >= 3 {
            if bad {
                painter.add(egui::Shape::convex_polygon(
                    ring,
                    err_color.gamma_multiply(0.18),
                    err_stroke,
                ));
            } else if let Some(first) = ring.first().copied() {
                ring.push(first);
                painter.add(egui::Shape::line(ring, ok_stroke));
            }
        }
    }
    for (idx, &bearing) in draft.bearings_mm.iter().enumerate() {
        let Some(pos) = project(bearing) else {
            continue;
        };
        if draft.invalid_bearings.get(idx).copied().unwrap_or(false) {
            painter.circle_filled(pos, 4.5, err_color);
            let d = 5.5;
            let cross = egui::Stroke::new(1.8, err_color);
            painter.line_segment([pos - egui::vec2(d, d), pos + egui::vec2(d, d)], cross);
            painter.line_segment([pos + egui::vec2(-d, d), pos + egui::vec2(d, -d)], cross);
        } else {
            painter.circle_filled(pos, 4.0, ok_color);
        }
    }
    paint_bolt_endpoints(
        &painter,
        rect,
        view,
        origin,
        draft.point1,
        draft.point2,
        planes,
        palette,
    );
}

/// Paints the start handle (`Point 1`) at its projected screen spot.
pub(super) fn paint_bolt_start_marker(painter: &egui::Painter, pos: egui::Pos2) {
    let square = egui::Rect::from_center_size(pos, egui::Vec2::splat(8.0));
    painter.add(egui::epaint::RectShape::new(
        square,
        1.0,
        egui::Color32::WHITE,
        egui::Stroke::new(1.5, crate::theme::BRAND),
        egui::StrokeKind::Outside,
    ));
}

/// Paints the authored start (`1`, filled square) and end (`2`, hollow square) points of a bolt
/// group together with the soft reference line between them.
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_bolt_endpoints(
    painter: &egui::Painter,
    rect: egui::Rect,
    view: &View,
    origin: [f64; 3],
    point1: [f64; 3],
    point2: [f64; 3],
    planes: &[ClipPlane],
    palette: crate::theme::Palette,
) {
    let visible = |point: [f64; 3]| planes.iter().all(|plane| plane.distance(point) >= 0.0);
    let p1 = visible(point1)
        .then(|| crate::grid::project(point1, rect, view, origin))
        .flatten();
    let p2 = visible(point2)
        .then(|| crate::grid::project(point2, rect, view, origin))
        .flatten();
    if let (Some(a), Some(b)) = (p1, p2) {
        painter.line_segment(
            [a, b],
            egui::Stroke::new(1.5, palette.link.gamma_multiply(0.6)),
        );
    }
    let (off1, off2) = match (p1, p2) {
        (Some(a), Some(b)) if (b - a).length() > 1.0 => {
            let dir = (b - a).normalized();
            (-dir * 13.0, dir * 13.0)
        }
        _ => (egui::vec2(-11.0, -11.0), egui::vec2(11.0, -11.0)),
    };
    let font = egui::FontId::proportional(11.5);
    if let Some(a) = p1 {
        paint_bolt_start_marker(painter, a);
        painter.text(
            a + off1,
            egui::Align2::CENTER_CENTER,
            "1",
            font.clone(),
            palette.link,
        );
    }
    if let Some(b) = p2 {
        let square = egui::Rect::from_center_size(b, egui::Vec2::splat(8.0));
        painter.add(egui::epaint::RectShape::new(
            square,
            1.0,
            palette.surface,
            egui::Stroke::new(2.0, palette.link),
            egui::StrokeKind::Outside,
        ));
        painter.text(
            b + off2,
            egui::Align2::CENTER_CENTER,
            "2",
            font,
            palette.link,
        );
    }
}

/// Paints the same centre markers for a bolt draft and for placed fasteners.
pub(super) fn paint_bolt_centres(
    painter: &egui::Painter,
    rect: egui::Rect,
    view: &View,
    origin: [f64; 3],
    bearings: &[[f64; 3]],
    planes: &[ClipPlane],
    color: egui::Color32,
) {
    for &bearing in bearings {
        if planes.iter().all(|plane| plane.distance(bearing) >= 0.0)
            && let Some(pos) = crate::grid::project(bearing, rect, view, origin)
        {
            painter.circle_filled(pos, 4.0, color);
        }
    }
}

impl App {
    pub(super) fn bolt_picking_point(&self) -> bool {
        self.bench == super::workbench::Bench::Bolt
            && self.bolt.edit_target.is_none()
            && self.bolt.parts_done
            && self.bolt.point2.is_none()
    }

    /// Short guidance for the status bar while creating a new bolt or hole group on the Bolt bench.
    pub(super) fn bolt_creation_prompt(&self) -> &'static str {
        match (
            self.bolt.parts_done,
            self.bolt.parts.len(),
            self.bolt.point1.is_some(),
            self.bolt.point2.is_some(),
        ) {
            (false, 0, _, _) => "Click the main part in the model view.",
            (false, _, _, _) => {
                "Click another part to include it, or middle-click / Enter to finish picking parts."
            }
            (_, _, false, _) => "Click the first point on the work plane.",
            (_, _, true, false) => "Pick the second point, or aim, type a length and press Enter.",
            _ if self.bolt.hole_only_tool || self.bolt.holes == Holes::Only => {
                "Click Create holes to place the group, or Clear picks to re-pick."
            }
            _ => "Click Create bolts to place the group, or Clear picks to re-pick.",
        }
    }

    /// The part under the pointer, whatever else lies over it: only parts are picked, and with an
    /// active model view only what the view shows.
    pub(super) fn pick_part(&self, ray: Ray) -> Result<Option<String>, ToolError> {
        if let Some((id, _)) = self.offered_part(ray) {
            return Ok(Some(id));
        }
        let Some(loaded) = &self.loaded else {
            return Ok(None);
        };
        let selection = self.parts_filter();
        match self.views.active_view() {
            Some(view) => beamcraft_engine::views::pick_visible(
                &loaded.snapshot,
                view,
                ray.origin,
                ray.direction,
                selection,
                false,
            )
            .map(|hit| hit.map(|part| part.element_id.to_string()))
            .map_err(|e| ToolError::local("PICK_REFUSED", e.to_string())),
            None => pick_in(&loaded.snapshot, &ray, selection),
        }
    }

    /// Resolves a placement click on the viewport during creation: pick parts until confirmed,
    /// then pick the two points on the work plane. Once both points are picked (or while editing
    /// an existing group), viewport clicks never overwrite the line.
    pub(crate) fn bolt_click(&mut self, ray: Ray) {
        if self.other_command_running()
            || self.bolt.busy()
            || self.bolt.edit_target.is_some()
            || self.bolt.point2.is_some()
        {
            return;
        }
        if self.loaded.is_none() {
            return;
        }
        if !self.bolt.parts_done {
            match self.pick_part(ray) {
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
        if let Err(error) = self.accept_bolt_point(point) {
            self.bolt.note = Some(Err(error.into()));
        }
    }

    /// Applies either a snapped click or a point resolved by the shared construction input.
    pub(super) fn accept_bolt_point(&mut self, point: [f64; 3]) -> Result<(), &'static str> {
        if self
            .bolt
            .point1
            .as_ref()
            .is_some_and(|picked| picked.iter().zip(point).all(|(a, b)| (a - b).abs() <= 1e-9))
        {
            return Err("The points coincide; pick a different spot.");
        }
        if self.bolt.point1.is_none() {
            self.bolt.point1 = Some(point);
        } else {
            self.bolt.point2 = Some(point);
        }
        self.ctrl_reference = None;
        self.distance_input.clear();
        self.distance_aim = None;
        self.tool_note = None;
        self.bolt.note = None;
        // Both points are all a new group needs: it is made at once.
        if self.bolt.point2.is_some() && self.bolt.edit_target.is_none() {
            self.start_bolt_commit();
        }
        Ok(())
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

    /// Finishes part picking (middle-click or Enter): the bench then picks the two points. Needs
    /// at least one picked part. Returns whether the gesture was consumed.
    pub(crate) fn finish_bolt_parts(&mut self) -> bool {
        if self.bench != super::workbench::Bench::Bolt || self.bolt.parts_done {
            return false;
        }
        if self.bolt.parts.is_empty() {
            self.bolt.note = Some(Err("Pick at least one part first.".into()));
            return true;
        }
        self.bolt.parts_done = true;
        self.bolt.note = None;
        true
    }

    /// A short readable name of a picked part: its kind and the head of its identity.
    pub(super) fn part_label(&self, id: &str) -> String {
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

    /// Starts the listing of placed groups when no listing is already running.
    pub(crate) fn bolt_load(&mut self) {
        if self.source.read_only() || self.bolt.groups_job.is_some() {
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

    /// Starts a definition fetch for the preview, superseding any earlier fetch for a previous
    /// designation. Tracks the pair so each request runs once.
    pub(crate) fn start_spec_load(&mut self, pair: (String, String)) {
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
                    Ok(worker::edit_bolt_group_at(&worker, request, &control)?)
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
                    if self.props.head_stamp().is_none() {
                        self.props.observe_head(base.clone());
                    }
                    self.bolt.groups_base = base;
                    self.bolt.centres_for.clear();
                    self.bolt.centres.clear();
                }
                // The model moved while the listing ran: read it again, there is nothing to tell.
                Some(Err(error)) if error.code == "BASE_REVISION_MISMATCH" => self.bolt_load(),
                Some(Err(error)) => self.bolt.note = Some(Err(error.to_string())),
                None => {}
            }
        }
        if let Some(rx) = &self.bolt.catalogue_job {
            let outcome = match rx.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(Err(ToolError::local(
                    "BACKEND_UNAVAILABLE",
                    "The bolt catalogue listing ended without a result.",
                ))),
            };
            if let Some(outcome) = outcome {
                self.bolt.catalogue_job = None;
                match outcome {
                    Ok(catalogue) => self.bolt.set_catalogue(catalogue),
                    Err(error) => self.bolt.note = Some(Err(error.to_string())),
                }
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
            Ok(changed) => {
                let updated = self.bolt.edit_target.is_some();
                if !updated {
                    self.bolt.clear_placement();
                }
                self.props.observe_head(Some(changed.revision.into()));
                let hole_only = self.bolt.holes == Holes::Only;
                self.bolt.note = Some(Ok(if updated {
                    if hole_only {
                        "Updated hole group.".into()
                    } else {
                        "Updated bolt group.".into()
                    }
                } else if hole_only {
                    "Created hole group. Pick new parts, or press Esc to finish.".into()
                } else {
                    "Created bolt group. Pick new parts, or press Esc to finish.".into()
                }));
                self.bolt_load();
                self.keep_camera = true;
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
        let current = self.props.head_stamp().is_some()
            && self.bolt.groups_base.as_ref() == self.props.head_stamp();
        if !current {
            if self.bolt.groups_job.is_none() && !self.other_command_running() {
                self.bolt_load();
            }
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Reading the bolt group…");
            });
            return;
        }
        let key = (id.to_owned(), self.bolt.groups_base.clone());
        if self.bolt.form_for.as_ref() != Some(&key) || self.bolt.edit_target.as_deref() != Some(id)
        {
            let Some(listed) = self.bolt.group(id).cloned() else {
                if !self.welds_current() {
                    self.weld_load();
                    ui.spinner();
                    return;
                }
                ui.label("The model did not return editable placement data for this bolt group.");
                return;
            };
            let note = self
                .bolt
                .form_for
                .as_ref()
                .filter(|(target, _)| target == id)
                .and_then(|_| self.bolt.note.take());
            self.bolt.load_group(&listed);
            self.bolt.note = note;
            self.bolt.form_for = Some(key);
        }
        self.bolt_form(ui, true);
    }

    /// Keeps Apply and the last outcome visible while the group's fields scroll.
    pub(super) fn bolt_property_actions(&mut self, ui: &mut egui::Ui, id: &str) {
        let editing = self.bolt.edit_target.as_deref() == Some(id);
        let ready = editing
            && self.props.head_stamp().is_some()
            && self.bolt.groups_base.as_ref() == self.props.head_stamp()
            && self.bolt.form_for.as_ref().is_some_and(|(target, base)| {
                target == id && base.as_ref() == self.props.head_stamp()
            });
        let live_warning = ready
            .then(|| self.previewing_selected_bolt())
            .flatten()
            .filter(|target| *target == id)
            .and_then(|_| self.bolt_draft())
            .and_then(|draft| draft.warning);
        let busy = self.bolt.busy() || self.other_command_running();
        // The footer has its own UI. Disable both actions until the listing is current.
        if !ready {
            ui.disable();
        }
        let changed = ready && !self.source.read_only() && self.bolt_form_dirty(id);
        let actions = crate::kit::actions(ui, "Apply", changed, "Cancel", busy);
        if actions.cancel && ready {
            self.bolt.discard_changes(id);
            return;
        }
        if actions.primary {
            self.start_bolt_commit();
        }
        if editing {
            match &self.bolt.note {
                Some(Err(message)) => {
                    ui.colored_label(super::RED, message);
                    if let Some(warning) = &live_warning {
                        ui.colored_label(super::RED, warning);
                    }
                }
                Some(Ok(message)) => {
                    if let Some(warning) = &live_warning {
                        ui.colored_label(super::RED, warning);
                    } else {
                        ui.label(message);
                    }
                }
                None => {
                    if let Some(warning) = &live_warning {
                        ui.colored_label(super::RED, warning);
                    }
                }
            }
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
            &format!(
                "{} {} selected",
                ids.len(),
                if self.bolt.multiple.as_ref().is_some_and(|m| m.holes) {
                    "hole groups"
                } else {
                    "bolt groups"
                }
            ),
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

    /// Whether the single selected bolt group on the Select bench has unapplied edits or a
    /// failed commit, so the viewport overlays its live preview (including invalid red holes).
    pub(super) fn previewing_selected_bolt(&self) -> Option<&str> {
        if self.bench != super::workbench::Bench::Select || self.selection_ids().len() != 1 {
            return None;
        }
        let id = self.props.selected()?;
        if self.bolt.edit_target.as_deref() != Some(id)
            || !self.bolt.form_for.as_ref().is_some_and(|(target, base)| {
                target == id && base.as_ref() == self.props.head_stamp()
            })
        {
            return None;
        }
        (matches!(self.bolt.note, Some(Err(_))) || self.bolt_form_dirty(id)).then_some(id)
    }

    fn bolt_form_dirty(&self, id: &str) -> bool {
        // A repin is an edit even with unchanged placement. Apply must still
        // validate the requested fastener, including an incomplete choice.
        if self.bolt.grip_drag.is_some() || (self.bolt.repin && self.bolt.holes != Holes::Only) {
            return true;
        }
        let Some(listed) = self.bolt.group(id) else {
            return false;
        };
        if self.bolt.name.trim() != listed.name {
            return true;
        }
        if self.bolt.fastener_touched
            && self.bolt.pinned_designation.as_deref() != Some(self.bolt.designation.as_str())
        {
            return true;
        }
        let Ok((_, input)) = group_input(&self.bolt, self.bolt_plane_normal()) else {
            return true;
        };
        let spec = &listed.spec;
        // Untouched fields use stored values. An explicitly typed small change must
        // still enable Apply even when both values round to the same label.
        input.point1_mm != spec.point1_mm
            || input.point2_mm != spec.point2_mm
            || input.offset_start_mm != spec.offset_start_mm
            || input.on_plane_mm != spec.on_plane_mm
            || input.rotation_rad != spec.rotation_rad
            || input.depth_mm != spec.depth_mm
            || input.cut_depth_mm != spec.cut_depth_mm
            || input.washer_under_head != Some(spec.washer_under_head)
            || input.washer_under_nut != Some(spec.washer_under_nut)
            || input.hole_mode != HoleMode::from_token(&spec.hole_mode)
            || input.hole_diameter_mm != spec.hole_diameter_mm
            || input.hole_type != Some(spec.hole_type())
            || input.hole_clearance_mm != spec.hole_clearance_mm
            || input.row_spacings_mm.as_deref() != Some(spec.row_spacings_mm.as_slice())
            || input.spacing != spec.spacing()
    }

    /// Static warning message for the status bar when the active Bolt bench draft is invalid.
    pub(super) fn bolt_draft_warning(&self) -> Option<&'static str> {
        let draft = self.bolt_draft()?;
        let text = draft.warning.as_deref()?;
        let holes = self.bolt.holes == Holes::Only;
        Some(if text.contains("no hole crosses") {
            "Red preview: no hole crosses every picked part."
        } else if text.contains("no bolt crosses") {
            "Red preview: no bolt crosses every picked part."
        } else if text.contains("60°") && holes {
            "Red preview: hole axis is more than 60° off a plate normal."
        } else if text.contains("60°") {
            "Red preview: bolt axis is more than 60° off a plate normal."
        } else if text.contains("outside") && text.contains("overlap") {
            "Red preview: some holes extend outside the plate and some overlap."
        } else if text.contains("overlap") && holes {
            "Red preview: holes overlap."
        } else if text.contains("overlap") {
            "Red preview: bolt holes overlap."
        } else if text.contains("outside") && holes {
            "Red preview: holes extend outside the plate."
        } else if text.contains("outside") {
            "Red preview: bolts or holes extend outside the plate."
        } else if holes {
            "Preview: check hole spacing and offsets."
        } else {
            "Preview: check bolt spacing and offsets."
        })
    }

    fn bolt_drag_target(
        &self,
        listed: &BoltGroupView,
        end: BoltEnd,
        view: &View,
        rect: egui::Rect,
        origin: [f64; 3],
        pointer: egui::Pos2,
    ) -> Option<([f64; 3], Option<SnapKind>)> {
        let (original, other) = match end {
            BoltEnd::Point1 => (listed.spec.point1_mm, listed.spec.point2_mm),
            BoltEnd::Point2 => (listed.spec.point2_mm, listed.spec.point1_mm),
        };
        let ndc = crate::edit::ndc_of(
            [pointer.x, pointer.y],
            [rect.min.x, rect.min.y],
            [rect.width(), rect.height()],
        )?;
        let ray = crate::edit::ray_through(view, ndc, origin)?;
        let n = listed.spec.plane_normal_mm;
        let denom = ray.direction[0] * n[0] + ray.direction[1] * n[1] + ray.direction[2] * n[2];
        if !denom.is_finite() || denom.abs() <= 1e-9 {
            return None;
        }
        let d = [
            original[0] - ray.origin[0],
            original[1] - ray.origin[1],
            original[2] - ray.origin[2],
        ];
        let t = (d[0] * n[0] + d[1] * n[1] + d[2] * n[2]) / denom;
        let raw = [
            ray.origin[0] + t * ray.direction[0],
            ray.origin[1] + t * ray.direction[1],
            ray.origin[2] + t * ray.direction[2],
        ];
        if !raw.iter().all(|v| v.is_finite()) {
            return None;
        }
        let (to, snap) = self
            .snap_target(
                ray,
                raw,
                self.flat_pick_plane(),
                view,
                rect.height(),
                super::creation_panel::SnapGesture::DragPoint {
                    from: Some(other),
                    exclude: Some(listed.id),
                },
            )
            .unwrap_or((raw, None));
        let span_sq =
            (to[0] - other[0]).powi(2) + (to[1] - other[1]).powi(2) + (to[2] - other[2]).powi(2);
        (to.iter().all(|v| v.is_finite()) && span_sq > 1.0).then_some((to, snap))
    }

    /// Handles dragging the start (`1`) or end (`2`) endpoint grip of a selected bolt group on
    /// the Select bench, committing one `update-bolt-group` edit on release.
    pub(super) fn bolt_grip_input(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        view: &View,
    ) -> bool {
        const GRIP_RADIUS: f32 = 8.0;
        let live = self.bench == super::workbench::Bench::Select
            && !self.source.read_only()
            && !self.beam_mode
            && !self.plate_mode
            && self.views.picking.is_none()
            && self.two_point.is_none()
            && self.selection_ids().len() == 1;
        if !live {
            self.bolt.grip_drag = None;
            return false;
        }
        let Some(id) = self.props.selected().map(str::to_owned) else {
            self.bolt.grip_drag = None;
            return false;
        };
        let Some(origin) = self.loaded.as_ref().and_then(|loaded| {
            self.bolt
                .has_revision(&loaded.snapshot)
                .then_some(loaded.summary.origin_mm)
        }) else {
            self.bolt.grip_drag = None;
            return false;
        };
        let Some(listed) = self.bolt.group(&id).cloned() else {
            self.bolt.grip_drag = None;
            return false;
        };
        let rect = response.rect;

        if let Some(drag) = self.bolt.grip_drag {
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                match drag.end {
                    BoltEnd::Point1 => self.bolt.point1 = Some(drag.original),
                    BoltEnd::Point2 => self.bolt.point2 = Some(drag.original),
                }
                self.bolt.grip_drag = None;
                ui.ctx().request_repaint();
                return true;
            }
            let next = response
                .interact_pointer_pos()
                .and_then(|pos| self.bolt_drag_target(&listed, drag.end, view, rect, origin, pos))
                .map(|(to, snap)| BoltGripDrag {
                    end: drag.end,
                    original: drag.original,
                    to,
                    snap,
                })
                .unwrap_or(drag);
            match next.end {
                BoltEnd::Point1 => self.bolt.point1 = Some(next.to),
                BoltEnd::Point2 => self.bolt.point2 = Some(next.to),
            }
            if response.drag_stopped_by(egui::PointerButton::Primary) {
                self.bolt.grip_drag = None;
                let moved = next
                    .to
                    .iter()
                    .zip(next.original)
                    .any(|(a, b)| (a - b).abs() > 1e-6);
                if moved {
                    self.start_bolt_commit();
                }
                ui.ctx().request_repaint();
                return true;
            }
            if next != drag {
                self.bolt.grip_drag = Some(next);
                ui.ctx().request_repaint();
            }
            return true;
        }

        if response.drag_started_by(egui::PointerButton::Primary)
            && !self.other_command_running()
            && !self.bolt.busy()
            && let Some(press) = ui.input(|i| i.pointer.press_origin())
        {
            let candidates = [
                (BoltEnd::Point1, listed.spec.point1_mm),
                (BoltEnd::Point2, listed.spec.point2_mm),
            ];
            let hit = candidates
                .into_iter()
                .filter_map(|(end, world)| {
                    let screen = crate::grid::project(world, rect, view, origin)?;
                    let dist = screen.distance(press);
                    (dist <= GRIP_RADIUS).then_some((end, world, dist))
                })
                .min_by(|a, b| a.2.total_cmp(&b.2));
            if let Some((end, original, _)) = hit {
                let key = (id.clone(), self.bolt.groups_base.clone());
                if self.bolt.form_for.as_ref() != Some(&key)
                    || self.bolt.edit_target.as_deref() != Some(id.as_str())
                {
                    self.bolt.load_group(&listed);
                    self.bolt.form_for = Some(key);
                }
                let (to, snap) = response
                    .interact_pointer_pos()
                    .and_then(|pos| self.bolt_drag_target(&listed, end, view, rect, origin, pos))
                    .unwrap_or((original, None));
                match end {
                    BoltEnd::Point1 => self.bolt.point1 = Some(to),
                    BoltEnd::Point2 => self.bolt.point2 = Some(to),
                }
                self.bolt.grip_drag = Some(BoltGripDrag {
                    end,
                    original,
                    to,
                    snap,
                });
                ui.ctx().request_repaint();
                return true;
            }
        }
        false
    }

    fn preview_fastener(&self) -> Option<PinnedFastener> {
        if !self.bolt.fastener_touched
            && let Some(id) = self.bolt.edit_target.as_deref()
            && let Some(pinned) = self.bolt.group(id).and_then(|g| g.pinned.as_ref())
        {
            return Some(pinned.clone());
        }
        let library = self.bolt.library.trim();
        let designation = self.bolt.designation.trim();
        if self
            .bolt
            .spec_for
            .as_ref()
            .is_some_and(|(listed_lib, listed_des)| {
                listed_lib == library && listed_des == designation
            })
            && let Some(pinned) = self.bolt.spec.as_ref()
        {
            return Some(pinned.clone());
        }
        if !library.is_empty() {
            return None;
        }
        let entry = self
            .bolt
            .catalogue
            .iter()
            .find(|e| !designation.is_empty() && e.designation == designation)
            .or_else(|| {
                let digest = self.bolt.pinned_digest.as_deref()?;
                self.bolt
                    .catalogue
                    .iter()
                    .find(|e| e.digest.as_deref() == Some(digest))
            })?;
        entry.definition.clone()
    }

    /// The preview the Bolt bench and the bolt properties form draw for the form as filled: the
    /// row and the holes over the parts the snapshot shows, including out-of-bounds or
    /// overlapping holes flagged in red so the user can see which setting caused a refusal.
    pub(crate) fn bolt_draft(&self) -> Option<BoltDraft> {
        if self.bolt.busy() || self.other_command_running() {
            return None;
        }
        let loaded = self.loaded.as_ref()?;
        // A hole group draws from its own diameter; a bolt group needs its fastener.
        let fastener = if self.bolt.holes == Holes::Only {
            None
        } else {
            Some(self.preview_fastener()?)
        };
        let (_, input) = group_input(&self.bolt, self.bolt_plane_normal()).ok()?;
        let input = self.seat_bolt_input(input);
        let inputs = input.bind(fastener, None);
        let row = match steel::engine::bolt::preview_row(&inputs) {
            Ok(row) => row,
            Err(error) => {
                return Some(BoltDraft {
                    point1: inputs.point1_mm,
                    point2: inputs.point2_mm,
                    bearings_mm: Vec::new(),
                    invalid_bearings: Vec::new(),
                    holes_mm: Vec::new(),
                    invalid_holes: Vec::new(),
                    warning: Some(format!("Preview: {}.", error.message)),
                });
            }
        };
        // The display budget: a preview past this many candidate holes is noise, and the
        // commit's own caps still govern the real group.
        if row
            .bearings_mm
            .len()
            .saturating_mul(inputs.parts.len().max(1))
            > MAX_PREVIEW_HOLES
        {
            return None;
        }
        let geometry = preview_geometry(&loaded.snapshot, &inputs.parts);
        let mut invalid_bearings = vec![false; row.bearings_mm.len()];
        let mut bearing_crossed_any = vec![false; row.bearings_mm.len()];
        let mut part_crossed = vec![false; inputs.parts.len()];
        for (b_idx, &bearing) in row.bearings_mm.iter().enumerate() {
            for (p_idx, part) in inputs.parts.iter().enumerate() {
                let crosses = if !geometry.members.contains(part)
                    && !geometry.undecided.contains(part)
                    && let (Some(slab), Some(placement)) =
                        (geometry.slabs.get(part), geometry.placements.get(part))
                {
                    let local = local_point(placement, bearing);
                    let axis = local_vector(placement, row.z);
                    ray_crosses_box(&local, &axis, slab, inputs.cut_depth_mm)
                } else if let Some(bounds) = geometry.world_bounds.get(part) {
                    ray_crosses_box(&bearing, &row.z, bounds, None)
                } else {
                    false
                };
                if crosses {
                    if let Some(flag) = bearing_crossed_any.get_mut(b_idx) {
                        *flag = true;
                    }
                    if let Some(flag) = part_crossed.get_mut(p_idx) {
                        *flag = true;
                    }
                }
            }
        }
        let mut outside_parts = 0usize;
        for (b_idx, &crossed) in bearing_crossed_any.iter().enumerate() {
            if !crossed {
                if let Some(flag) = invalid_bearings.get_mut(b_idx) {
                    *flag = true;
                }
                outside_parts = outside_parts.saturating_add(1);
            }
        }
        let missed_part = inputs.parts.iter().enumerate().any(|(idx, part)| {
            loaded.snapshot.element(part).is_some()
                && !part_crossed.get(idx).copied().unwrap_or(false)
        });
        if missed_part {
            invalid_bearings.fill(true);
        }

        let mut holes_mm = Vec::new();
        let mut invalid_holes = Vec::new();
        let mut outside_holes = 0usize;
        let mut overlap_pairs = 0usize;
        let mut steep_angle = false;

        if inputs.resolved_hole_mode() != HoleMode::None {
            let diameter = inputs.resolved_hole_diameter_mm();
            let round = inputs.hole_type == HoleType::Round;
            let first_flat = inputs
                .parts
                .iter()
                .find(|part| {
                    !geometry.members.contains(part)
                        && !geometry.undecided.contains(part)
                        && geometry.slabs.contains_key(part)
                        && geometry.placements.contains_key(part)
                })
                .copied();

            struct Candidate {
                hole_idx: usize,
                bearing_idx: usize,
                centre: [f64; 2],
                polygon: Vec<[f64; 2]>,
            }

            for part in &inputs.parts {
                if geometry.members.contains(part) || geometry.undecided.contains(part) {
                    continue;
                }
                let (Some(slab), Some(placement)) =
                    (geometry.slabs.get(part), geometry.placements.get(part))
                else {
                    continue;
                };
                let axis = local_vector(placement, row.z);
                if axis[2].abs() < 0.5 {
                    steep_angle = true;
                    invalid_bearings.fill(true);
                    continue;
                }
                let mid_z = (slab[0][2] + slab[1][2]) / 2.0;
                let mut candidates: Vec<Candidate> = Vec::new();
                for (b_idx, &bearing) in row.bearings_mm.iter().enumerate() {
                    let local = local_point(placement, bearing);
                    let crosses_this = ray_crosses_box(&local, &axis, slab, inputs.cut_depth_mm);
                    let diagnostic_off_plate =
                        !bearing_crossed_any.get(b_idx).copied().unwrap_or(false)
                            && first_flat == Some(*part);
                    if !crosses_this && !diagnostic_off_plate {
                        continue;
                    }
                    let along = (mid_z - local[2]) / axis[2];
                    let centre = [local[0] + axis[0] * along, local[1] + axis[1] * along];
                    let Ok(polygon) =
                        steel::engine::bolt::plate_hole_polygon(&inputs, &row, placement, centre)
                    else {
                        continue;
                    };
                    let fits = crosses_this
                        && geometry
                            .outlines
                            .get(part)
                            .is_none_or(|outer| hole_fits_plate(&polygon, outer));
                    let rings = hole_world_rings(
                        &[GeneratedHole {
                            part: *part,
                            polygon_mm: polygon.clone(),
                        }],
                        &geometry.placements,
                        &geometry.slabs,
                    );
                    let Some(ring) = rings.into_iter().next() else {
                        continue;
                    };
                    let hole_idx = holes_mm.len();
                    holes_mm.push(ring);
                    invalid_holes.push(!fits);
                    if !fits {
                        if let Some(flag) = invalid_bearings.get_mut(b_idx) {
                            *flag = true;
                        }
                        outside_holes = outside_holes.saturating_add(1);
                    }
                    candidates.push(Candidate {
                        hole_idx,
                        bearing_idx: b_idx,
                        centre,
                        polygon,
                    });
                }

                for (i, left) in candidates.iter().enumerate() {
                    for right in candidates.iter().skip(i + 1) {
                        let dist = (left.centre[0] - right.centre[0])
                            .hypot(left.centre[1] - right.centre[1]);
                        if (round && dist <= diameter + 1e-4)
                            || polygons_overlap_2d(&left.polygon, &right.polygon)
                        {
                            if let Some(flag) = invalid_holes.get_mut(left.hole_idx) {
                                *flag = true;
                            }
                            if let Some(flag) = invalid_holes.get_mut(right.hole_idx) {
                                *flag = true;
                            }
                            if let Some(flag) = invalid_bearings.get_mut(left.bearing_idx) {
                                *flag = true;
                            }
                            if let Some(flag) = invalid_bearings.get_mut(right.bearing_idx) {
                                *flag = true;
                            }
                            overlap_pairs = overlap_pairs.saturating_add(1);
                        }
                    }
                }
            }
        }

        let holes = self.bolt.holes == Holes::Only;
        let warning = if missed_part && holes {
            Some(
                "Red preview: no hole crosses every picked part — check On plane, Offset start, Depth or the picked points."
                    .into(),
            )
        } else if missed_part {
            Some(
                "Red preview: no bolt crosses every picked part — check On plane, Offset start, Depth or the picked points."
                    .into(),
            )
        } else if steep_angle && holes {
            Some(
                "Red preview: hole axis is more than 60° off a plate normal — check Rotation or the work plane."
                    .into(),
            )
        } else if steep_angle {
            Some(
                "Red preview: bolt axis is more than 60° off a plate normal — check Rotation or the work plane."
                    .into(),
            )
        } else if holes && (outside_holes > 0 || outside_parts > 0) && overlap_pairs > 0 {
            Some(
                "Red preview: some holes extend outside the plate and some overlap — check Hole dist X/Y, Offset start, On plane and Diameter."
                    .into(),
            )
        } else if holes && overlap_pairs > 0 {
            Some(
                "Red preview: holes overlap — increase Hole dist X/Y or reduce Diameter or Slot length."
                    .into(),
            )
        } else if holes && (outside_holes > 0 || outside_parts > 0) {
            Some(
                "Red preview: holes extend outside the plate — check Hole dist X/Y, Offset start, On plane or Diameter."
                    .into(),
            )
        } else if (outside_holes > 0 || outside_parts > 0) && overlap_pairs > 0 {
            Some(
                "Red preview: some holes extend outside the plate and some overlap — check Bolt dist X/Y, Offset start, On plane and Clearance."
                    .into(),
            )
        } else if overlap_pairs > 0 {
            Some(
                "Red preview: bolt holes overlap — increase Bolt dist X/Y or reduce Diameter / Clearance."
                    .into(),
            )
        } else if outside_holes > 0 || outside_parts > 0 {
            Some(
                "Red preview: bolts or holes extend outside the plate — check Bolt dist X/Y, Offset start, On plane or Clearance."
                    .into(),
            )
        } else {
            None
        };

        Some(BoltDraft {
            point1: inputs.point1_mm,
            point2: inputs.point2_mm,
            bearings_mm: row.bearings_mm,
            invalid_bearings,
            holes_mm,
            invalid_holes,
            warning,
        })
    }

    /// The bolt creation action bar, pinned under the form by the inspector.
    pub(crate) fn bolt_actions(&mut self, ui: &mut egui::Ui) {
        let busy = self.bolt.busy() || self.other_command_running();
        let primary = if self.bolt.hole_only_tool || self.bolt.holes == Holes::Only {
            "Create holes"
        } else {
            "Create bolts"
        };
        let done = crate::kit::actions(ui, primary, true, "Cancel", busy);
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

    /// The group form: creation on the Bolt bench (`in_properties` false) or a selected group's
    /// properties on the Select bench (`in_properties` true). A hole group gets a form of its own
    /// that lists hole properties only; a bolt group gets the fastener form. Explanatory guidance
    /// lives in hover tooltips rather than inline prose rows.
    pub(crate) fn bolt_form(&mut self, ui: &mut egui::Ui, in_properties: bool) {
        ui.set_max_width(ui.available_width());
        let editing = in_properties && self.bolt.edit_target.is_some();
        let (icon, title) = match (self.bolt.holes == Holes::Only, editing) {
            (true, true) => (crate::theme::Icon::Hole, "Hole group"),
            (true, false) => (crate::theme::Icon::Hole, "New holes"),
            (false, true) => (crate::theme::Icon::Bolt, "Bolt group"),
            (false, false) => (crate::theme::Icon::Bolt, "New bolt group"),
        };
        crate::kit::type_box(ui, icon, title);
        crate::kit::section(ui, "bolt", "Group", true, |ui| {
            form_text(
                ui,
                "Name",
                &mut self.bolt.name,
                "Display name of the group.",
            );
            let mut mode = self.bolt.holes;
            crate::kit::prop_choice(
                ui,
                "bolt-group-type",
                "Type",
                &mut mode,
                &[
                    (Holes::Generate, Holes::Generate.label()),
                    (Holes::Only, Holes::Only.label()),
                    (Holes::Quiet, Holes::Quiet.label()),
                ],
            );
            if mode != self.bolt.holes {
                self.change_bolt_mode(mode);
            }
        });
        if self.bolt.holes == Holes::Only {
            self.hole_group_form(ui, in_properties);
        } else {
            self.bolt_group_form(ui, in_properties, editing);
        }
    }

    /// Change only the draft. Apply updates the original group in one revision.
    pub(super) fn change_bolt_mode(&mut self, mode: Holes) {
        if mode == Holes::Only {
            if let Some(def) = self.preview_fastener() {
                let clearance = self
                    .bolt
                    .clearance
                    .trim()
                    .parse::<f64>()
                    .unwrap_or(def.spec.hole_clearance_mm);
                self.bolt.hole_diameter = mm_text(def.spec.nominal_diameter_mm + clearance);
            } else {
                self.bolt.hole_diameter.clear();
            }
        } else if self.bolt.holes == Holes::Only
            && self.bolt.edit_target.is_some()
            && self.bolt.pinned_digest.is_none()
        {
            // A stored hole group cannot supply a fastener. Require an explicit choice.
            self.bolt.repin = true;
        }
        if self.bolt.edit_target.is_none() {
            self.bolt.hole_only_tool = mode == Holes::Only;
        }
        self.bolt.holes = mode;
        self.bolt.note = None;
    }

    fn hole_group_form(&mut self, ui: &mut egui::Ui, in_properties: bool) {
        use crate::kit;
        self.group_parts_section(ui, in_properties, true);
        kit::section(ui, "bolt", "Holes", true, |ui| {
            form_text(
                ui,
                "Diameter, mm",
                &mut self.bolt.hole_diameter,
                "Diameter of every hole; the width of a slotted hole.",
            );
            self.hole_type_rows(ui);
        });
        self.group_position_section(ui, true);
        self.group_spacing_section(ui, true);
    }

    /// The form of a bolt group: the fastener, its holes and washers.
    fn bolt_group_form(&mut self, ui: &mut egui::Ui, in_properties: bool, editing: bool) {
        use crate::kit;
        // The catalogue of the open project is listed once per project.
        if self.bolt.library.trim().is_empty()
            && self.bolt.catalogue_job.is_none()
            && self.bolt.catalogue_for.as_ref() != Some(&self.source.store)
            && !self.other_command_running()
        {
            self.start_catalogue_load();
        }
        if let Some(pair) = self.bolt.spec_query() {
            self.start_spec_load(pair);
        }
        // Keep the layout next to the selected group's name, even on a short screen.
        // Creation still follows the order of the picks and the fastener choice.
        if editing {
            self.group_spacing_section(ui, false);
        }
        self.group_parts_section(ui, in_properties, false);
        kit::section(ui, "bolt", "Fastener", true, |ui| {
            let stored = self
                .bolt
                .edit_target
                .as_deref()
                .and_then(|id| self.bolt.group(id))
                .and_then(|group| group.pinned.as_ref())
                .filter(|_| !self.bolt.fastener_touched && self.bolt.designation.is_empty());
            let stored_standard = stored.and_then(|def| def.spec.standard.clone());
            let stored_size = stored.map(|def| {
                format!(
                    "{} mm · {}",
                    mm_text(def.spec.nominal_diameter_mm),
                    def.spec.designation.as_deref().unwrap_or("Model")
                )
            });
            let standards = self.bolt.standards();
            let std_tip = "Fastener standard from the project catalogue.";
            kit::mark_next_tooltip(ui, std_tip);
            let open = super::catalog_row(ui, "Standard", "Open Bolt Catalogue", |ui, width| {
                let mut picked = None;
                egui::ComboBox::from_id_salt("bolt-standard")
                    .width(width)
                    .truncate()
                    .selected_text(if self.bolt.standard.is_empty() {
                        if editing && self.bolt.catalogue_job.is_none() {
                            if self.bolt.pinned_digest.is_none() {
                                "Choose…"
                            } else {
                                stored_standard.as_deref().unwrap_or("Model")
                            }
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
                    })
                    .response
                    .on_hover_text(std_tip);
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
            if open {
                self.open_bolt_catalog();
            }
            let sizes: Vec<(String, String)> = self
                .bolt
                .sizes()
                .iter()
                .map(|e| (e.designation.clone(), size_label(e)))
                .collect();
            let size_tip = "Nominal bolt diameter and grade.";
            kit::mark_next_tooltip(ui, size_tip);
            kit::prop_row(ui, "Diameter", |ui| {
                egui::ComboBox::from_id_salt("bolt-designation")
                    .width((ui.available_width() - kit::SPACE_XS).max(60.0))
                    .truncate()
                    .selected_text(
                        sizes
                            .iter()
                            .find(|(designation, _)| *designation == self.bolt.designation)
                            .map_or_else(
                                || stored_size.as_deref().unwrap_or("–"),
                                |(_, label)| label.as_str(),
                            ),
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
                    })
                    .response
                    .on_hover_text(size_tip);
            });
        });
        kit::section(ui, "bolt", "Holes and washers", true, |ui| {
            if self.bolt.holes == Holes::Generate {
                form_text(
                    ui,
                    "Clearance, mm",
                    &mut self.bolt.clearance,
                    "Extra hole diameter above nominal diameter (leave empty for the standard default).",
                );
                self.hole_type_rows(ui);
            }
            form_check(
                ui,
                "Washer under head",
                &mut self.bolt.washer_head,
                "Place a washer under the bolt head.",
            );
            form_check(
                ui,
                "Washer under nut",
                &mut self.bolt.washer_nut,
                "Place a washer under the nut.",
            );
        });
        self.group_position_section(ui, false);
        if !editing {
            self.group_spacing_section(ui, false);
        }
    }

    /// The hole type rows shared by both forms: round or slotted, and the slot's size and
    /// direction.
    fn hole_type_rows(&mut self, ui: &mut egui::Ui) {
        use crate::kit;
        let type_tip = "Round holes, or slotted holes elongated along or across the row.";
        kit::mark_next_tooltip(ui, type_tip);
        kit::prop_choice(
            ui,
            "bolt-hole-type",
            "Hole type",
            &mut self.bolt.slotted,
            &[(false, "Round"), (true, "Slotted")],
        )
        .on_hover_text(type_tip);
        if self.bolt.slotted {
            form_text(
                ui,
                "Slot length, mm",
                &mut self.bolt.slot_length,
                "Overall length of each slot, end to end; longer than the hole diameter.",
            );
            let axis_tip =
                "Elongate the slots along the Point 1 -> Point 2 line (X) or across it (Y).";
            kit::mark_next_tooltip(ui, axis_tip);
            kit::prop_choice(
                ui,
                "bolt-slot-axis",
                "Slot direction",
                &mut self.bolt.slot_axis,
                &[
                    (SlotAxis::X, "Along the row (X)"),
                    (SlotAxis::Y, "Across the row (Y)"),
                ],
            )
            .on_hover_text(axis_tip);
        }
    }

    /// The picked parts and the two points of the group's line.
    fn group_parts_section(&mut self, ui: &mut egui::Ui, in_properties: bool, holes: bool) {
        use crate::kit;
        kit::section(ui, "bolt", "Parts and points", true, |ui| {
            let parts = self.bolt.parts.clone();
            for (index, part) in parts.iter().enumerate() {
                let label = self.part_label(part);
                let (title, tip) = match (index, holes) {
                    (0, true) => ("Main part".to_owned(), "Primary part the holes cut."),
                    (0, false) => (
                        "Main part".to_owned(),
                        "Primary part joined by the bolt group.",
                    ),
                    (_, true) => (format!("Secondary {index}"), "Another part the holes cut."),
                    (_, false) => (format!("Secondary {index}"), "Connected secondary part."),
                };
                kit::mark_next_tooltip(ui, tip);
                kit::prop_info(ui, &title, Some(&label), "");
            }
            if !in_properties && !self.bolt.parts_done {
                let title = if parts.is_empty() {
                    "Main part".to_owned()
                } else {
                    format!("Secondary {}", parts.len())
                };
                kit::mark_next_tooltip(
                    ui,
                    "Click parts in the model view, then middle-click to pick Point 1 and Point 2.",
                );
                kit::prop_info(ui, &title, None, "—");
            }
            let point1 = self.bolt.point1.map(|p| PointText(p).to_string());
            let point2 = self.bolt.point2.map(|p| PointText(p).to_string());
            kit::mark_next_tooltip(
                ui,
                "Start point (1) of the group axis; drag handle 1 in the view to move it.",
            );
            kit::prop_info(ui, "Point 1", point1.as_deref(), "—");
            kit::mark_next_tooltip(
                ui,
                "End point (2) setting the group X direction; drag handle 2 in the view to move it.",
            );
            kit::prop_info(ui, "Point 2", point2.as_deref(), "—");
            if !in_properties {
                kit::prop_row(ui, "", |ui| {
                    if ui
                        .add_enabled(
                            !self.bolt.parts.is_empty()
                                || self.bolt.point1.is_some()
                                || self.bolt.point2.is_some(),
                            egui::Button::new("Clear picks"),
                        )
                        .on_hover_text("Clear picked parts and points to pick them again.")
                        .clicked()
                    {
                        self.bolt.clear_placement();
                        self.ctrl_reference = None;
                        self.distance_input.clear();
                        self.distance_aim = None;
                        self.tool_note = None;
                    }
                });
            }
        });
    }

    /// Where the group sits relative to its line.
    fn group_position_section(&mut self, ui: &mut egui::Ui, holes: bool) {
        use crate::kit;
        kit::section(ui, "bolt", "Position", true, |ui| {
            form_text(
                ui,
                "On plane, mm",
                &mut self.bolt.on_plane,
                "Sideways offset in the reference plane, perpendicular to the Point 1 -> Point 2 line.",
            );
            form_text(
                ui,
                "Rotation, °",
                &mut self.bolt.rotation,
                if holes {
                    "Rotation of the hole axis around the Point 1 -> Point 2 line."
                } else {
                    "Rotation of the bolt shank axis around the Point 1 -> Point 2 line."
                },
            );
            form_text(
                ui,
                "Depth, mm",
                &mut self.bolt.depth,
                if holes {
                    "Offset along the hole axis from the picked face."
                } else {
                    "Offset along the bolt shank axis from the seated face."
                },
            );
            form_text(
                ui,
                "Cut depth, mm",
                &mut self.bolt.cut_depth,
                "Total search length along the bolt axis, half on each side of the group plane. Leave blank for automatic depth.",
            );
            form_text(
                ui,
                "Offset start, mm",
                &mut self.bolt.offset_start,
                if holes {
                    "Distance along the line from Point 1 to the first hole."
                } else {
                    "Distance along the line from Point 1 to the first bolt row."
                },
            );
        });
    }

    /// How the positions repeat along and across the line.
    fn group_spacing_section(&mut self, ui: &mut egui::Ui, holes: bool) {
        use crate::kit;
        kit::section(ui, "bolt", "Spacing", true, |ui| {
            let spacing_tip = if holes {
                "How hole positions along X (from Point 1 towards Point 2) are specified."
            } else {
                "How bolt positions along X (from Point 1 towards Point 2) are specified."
            };
            kit::mark_next_tooltip(ui, spacing_tip);
            kit::prop_choice(
                ui,
                "bolt-spacing",
                "Spacing",
                &mut self.bolt.spacing,
                &[
                    (Spacing::List, Spacing::List.label(holes)),
                    (Spacing::Pitch, Spacing::Pitch.label(holes)),
                    (Spacing::OffsetEnd, Spacing::OffsetEnd.label(holes)),
                ],
            )
            .on_hover_text(spacing_tip);
            if !holes && self.bolt.edit_target.is_some() && self.bolt.spacing == Spacing::List {
                let editable = !self.source.read_only()
                    && !self.bolt.busy()
                    && !self.other_command_running()
                    && !self.bolt.holds_pointer();
                ui.add_enabled_ui(editable, |ui| self.bolt.layout_controls(ui));
            }
            match self.bolt.spacing {
                Spacing::List => form_text(
                    ui,
                    if holes {
                        "Hole dist X, mm"
                    } else {
                        "Bolt dist X, mm"
                    },
                    &mut self.bolt.spacings,
                    if holes {
                        "Distances between holes along the Point 1 -> Point 2 line (e.g. 2*80 or 3*100 150; 0 or empty = one hole per row)."
                    } else {
                        "Distances between bolts along the Point 1 -> Point 2 line (e.g. 2*80 or 3*100 150; 0 or empty = one bolt per row)."
                    },
                ),
                Spacing::Pitch => form_text(
                    ui,
                    "Pitch, mm",
                    &mut self.bolt.pitch,
                    if holes {
                        "Uniform step between consecutive holes along the Point 1 -> Point 2 line."
                    } else {
                        "Uniform step between consecutive bolts along the Point 1 -> Point 2 line."
                    },
                ),
                Spacing::OffsetEnd => form_text(
                    ui,
                    "Offset end, mm",
                    &mut self.bolt.offset_end,
                    if holes {
                        "Distance left before Point 2; intermediate pitches are divided evenly across Count holes."
                    } else {
                        "Distance left before Point 2; intermediate pitches are divided evenly across Count bolts."
                    },
                ),
            }
            if self.bolt.spacing != Spacing::List {
                form_text(
                    ui,
                    "Count",
                    &mut self.bolt.count,
                    if holes {
                        "Number of holes per row along the Point 1 -> Point 2 line."
                    } else {
                        "Number of bolts per row along the Point 1 -> Point 2 line."
                    },
                );
            }
            form_text(
                ui,
                if holes {
                    "Hole dist Y, mm"
                } else {
                    "Bolt dist Y, mm"
                },
                &mut self.bolt.row_spacings,
                "Distances between rows across the Point 1 -> Point 2 line, centred on the line (0 or empty = single row; e.g. 2*80).",
            );
        });
    }

    /// Draws subtle centre crosshairs for unselected `hole_mode == "only"` groups so they remain
    /// discoverable and clickable in the 3D viewport despite having no 3D fastener solid.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn paint_hole_only_groups(
        &self,
        painter: &egui::Painter,
        rect: egui::Rect,
        view: &View,
        origin: [f64; 3],
        selected_ids: &[String],
        planes: &[ClipPlane],
        palette: crate::theme::Palette,
    ) {
        let stroke = egui::Stroke::new(
            1.25,
            egui::Color32::from_rgba_unmultiplied(
                palette.link.r(),
                palette.link.g(),
                palette.link.b(),
                175,
            ),
        );
        for group in &self.bolt.groups {
            if group.spec.hole_mode != "only" {
                continue;
            }
            let gid = group.id.to_string();
            if selected_ids.iter().any(|s| s == &gid) {
                continue;
            }
            let Ok(placed) = group.spec.placed() else {
                continue;
            };
            for &point in &placed.bearings_mm {
                if !planes.iter().all(|plane| plane.distance(point) >= 0.0) {
                    continue;
                }
                if let Some(at) = crate::grid::project(point, rect, view, origin) {
                    let arm = 4.0;
                    painter.line_segment(
                        [at - egui::vec2(arm, 0.0), at + egui::vec2(arm, 0.0)],
                        stroke,
                    );
                    painter.line_segment(
                        [at - egui::vec2(0.0, arm), at + egui::vec2(0.0, arm)],
                        stroke,
                    );
                }
            }
        }
    }

    /// Hit-tests `hole_mode == "only"` group centre crosshairs on the Select bench so clicking a
    /// hole-group crosshair selects the hole group directly in 3D.
    pub(super) fn hit_hole_only_group(
        &self,
        rect: egui::Rect,
        view: &View,
        origin: [f64; 3],
        pointer: egui::Pos2,
    ) -> Option<(String, String)> {
        use beamcraft_engine::query::pick::SelectionClass;
        if !self.selection.is_on(SelectionClass::Holes)
            && !self.selection.is_on(SelectionClass::Bolts)
        {
            return None;
        }
        const HIT_RADIUS: f32 = 9.0;
        let mut best: Option<(f32, String, String)> = None;
        for group in &self.bolt.groups {
            if group.spec.hole_mode != "only" {
                continue;
            }
            let Ok(placed) = group.spec.placed() else {
                continue;
            };
            for &point in &placed.bearings_mm {
                let Some(screen) = crate::grid::project(point, rect, view, origin) else {
                    continue;
                };
                let dist = screen.distance(pointer);
                if dist <= HIT_RADIUS && best.as_ref().is_none_or(|b| dist < b.0) {
                    best = Some((dist, group.id.to_string(), group.name.clone()));
                }
            }
        }
        best.map(|(_, id, name)| (id, name))
    }
}

/// A text row with its hover tip.
fn form_text(ui: &mut egui::Ui, label: &str, value: &mut String, tip: &'static str) {
    crate::kit::mark_next_tooltip(ui, tip);
    crate::kit::prop_text(ui, label, value).on_hover_text(tip);
}

/// A checkbox row with its hover tip.
fn form_check(ui: &mut egui::Ui, label: &str, value: &mut bool, tip: &'static str) {
    crate::kit::mark_next_tooltip(ui, tip);
    crate::kit::prop_check(ui, label, value).on_hover_text(tip);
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
            library_id: String::new(),
            definition: None,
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
            spacings("3*100 150", false).unwrap(),
            vec![100.0, 100.0, 100.0, 150.0]
        );
        assert_eq!(spacings("80, 90", true).unwrap(), vec![80.0, 90.0]);
        // Empty or 0 along the row is one hole or bolt per row.
        assert_eq!(spacings("0", true).unwrap(), Vec::<f64>::new());
        assert_eq!(spacings("", false).unwrap(), Vec::<f64>::new());
        assert_eq!(row_spacings("", false).unwrap(), Vec::<f64>::new());
        assert_eq!(row_spacings("0", false).unwrap(), Vec::<f64>::new());
        assert_eq!(row_spacings("2*60", false).unwrap(), vec![60.0, 60.0]);
        for bad in ["0*100", "a", "3*", "1e999", "600*1"] {
            assert!(spacings(bad, false).is_err(), "{bad}");
        }
        assert_eq!(format_distances(&[]), "");
        assert_eq!(format_distances(&[80.0]), "80");
        assert_eq!(format_distances(&[80.0, 80.0]), "2*80");
        assert_eq!(format_distances(&[100.0, 100.0, 100.0, 150.0]), "3*100 150");
        assert_eq!(format_distances(&[50.0, 80.0, 80.0, 50.0]), "50 2*80 50");
        assert_eq!(
            format_distances(&[100.0, 100.0, 75.5, 75.5]),
            "2*100 2*75.5"
        );

        let mut panel = Panel::empty();
        panel.load_group(&BoltGroupView {
            pinned: None,
            id: ElementId::parse(MAIN).unwrap(),
            name: "G1".into(),
            parts: vec![
                ElementId::parse(MAIN).unwrap(),
                ElementId::parse(OTHER).unwrap(),
            ],
            spec: beamcraft_commands::bolt::GroupSpec {
                fastener: Some(beamcraft_model::digest::Sha256::digest(b"fastener").unwrap()),
                point1_mm: [0.0, 0.0, 0.0],
                point2_mm: [300.0, 0.0, 0.0],
                plane_normal_mm: [0.0, 0.0, 1.0],
                rotation_rad: 0.0,
                on_plane_mm: 0.0,
                depth_mm: 0.0,
                offset_start_mm: 50.0,
                spacing_mode: "spacings".into(),
                spacing_value_mm: 0.0,
                spacings_mm: vec![80.0, 80.0],
                row_spacings_mm: vec![80.0, 80.0],
                length_mode: "auto".into(),
                length_mm: 50.0,
                washer_under_head: true,
                washer_under_nut: true,
                hole_mode: "generate".into(),
                hole_clearance_mm: Some(2.0),
                cut_depth_mm: None,
                hole_diameter_mm: None,
                hole_type: "slotted".into(),
                slot_length_mm: Some(40.0),
                slot_axis: Some("y".into()),
            },
        });
        assert_eq!(panel.spacings, "2*80");
        assert!(panel.slotted);
        assert_eq!(panel.slot_length, "40");
        assert_eq!(panel.slot_axis, SlotAxis::Y);
        assert_eq!(panel.row_spacings, "2*80");
    }

    #[test]
    fn a_loaded_group_shows_three_decimals_and_sends_untouched_values_exactly() {
        let spec = GroupSpec {
            fastener: Some(beamcraft_model::digest::Sha256::digest(b"fastener").unwrap()),
            point1_mm: [0.0, 0.0, 0.0],
            point2_mm: [300.0, 0.0, 0.0],
            plane_normal_mm: [0.0, 0.0, 1.0],
            rotation_rad: 0.123_456_789,
            on_plane_mm: 1.234_567_8,
            depth_mm: -0.000_04,
            offset_start_mm: 50.000_1,
            spacing_mode: "spacings".into(),
            spacing_value_mm: 0.0,
            spacings_mm: vec![80.000_01, 80.000_02],
            row_spacings_mm: vec![60.123_45],
            length_mode: "auto".into(),
            length_mm: 50.0,
            washer_under_head: true,
            washer_under_nut: true,
            hole_mode: "generate".into(),
            hole_clearance_mm: Some(2.000_3),
            cut_depth_mm: Some(12.345_67),
            hole_diameter_mm: None,
            hole_type: "slotted".into(),
            slot_length_mm: Some(40.000_4),
            slot_axis: Some("y".into()),
        };
        let mut group = BoltGroupView {
            pinned: None,
            id: ElementId::parse(MAIN).unwrap(),
            name: "G1".into(),
            parts: [MAIN, OTHER]
                .map(|id| ElementId::parse(id).unwrap())
                .to_vec(),
            spec: spec.clone(),
        };
        let normal = [0.0, 0.0, 1.0];
        let mut panel = Panel::empty();
        panel.load_group(&group);
        assert_eq!(
            [
                &panel.on_plane,
                &panel.depth,
                &panel.spacings,
                &panel.row_spacings
            ],
            ["1.235", "0", "2*80", "60.123"]
        );
        let (_, sent) = group_input(&panel, normal).unwrap();
        assert_eq!(sent.rotation_rad, spec.rotation_rad);
        assert_eq!(sent.on_plane_mm, spec.on_plane_mm);
        assert_eq!(sent.depth_mm, spec.depth_mm);
        assert_eq!(sent.offset_start_mm, spec.offset_start_mm);
        assert_eq!(
            sent.spacing,
            BoltSpacing::Spacings(spec.spacings_mm.clone())
        );
        assert_eq!(sent.row_spacings_mm, Some(spec.row_spacings_mm.clone()));
        assert_eq!(sent.hole_clearance_mm, spec.hole_clearance_mm);
        assert_eq!(sent.cut_depth_mm, spec.cut_depth_mm);
        assert_eq!(sent.hole_type, Some(spec.hole_type()));

        // Identical rounded labels do not turn distinct intervals into a uniform layout.
        assert!(stepped_gaps(&panel.column_gaps().unwrap(), 2, true).is_none());
        panel.row_spacings = stepped_gaps(&panel.row_gaps().unwrap(), 3, true).unwrap();
        assert_eq!(panel.row_gaps().unwrap(), [60.123_45, 60.123_45]);
        panel.groups.push(group.clone());
        panel.note = Some(Err("Refused".into()));
        panel.discard_changes(OTHER);
        assert!(panel.note.is_some());
        panel.discard_changes(MAIN);
        assert_eq!(panel.edit_target.as_deref(), Some(MAIN));
        assert_eq!(panel.row_gaps().unwrap(), spec.row_spacings_mm);
        assert_eq!(panel.column_gaps().unwrap(), spec.spacings_mm);
        assert!(panel.note.is_none() && panel.commit_job.is_none());

        // A typed value is taken as typed; the others stay exact.
        panel.on_plane = "7.5".into();
        let (_, sent) = group_input(&panel, normal).unwrap();
        assert_eq!((sent.on_plane_mm, sent.depth_mm), (7.5, spec.depth_mm));

        // Several groups: a new count keeps the exact pitch behind the rounded text.
        group.spec.spacing_mode = "pitch".into();
        group.spec.spacing_value_mm = 75.123_456;
        let base = crate::props::RevisionStamp {
            revision_id: String::new(),
            manifest_digest: String::new(),
            sequence: 1,
        };
        let mut several = MultipleGroups::new(vec![MAIN.into()], base, &[&group]).unwrap();
        assert_eq!(several.pitch, "75.123");
        several.count = "5".into();
        several.pattern_edited = true;
        let edit = several
            .request(&group, PathBuf::from("S"), None)
            .unwrap()
            .unwrap();
        assert_eq!(
            edit.input.spacing,
            BoltSpacing::Pitch {
                pitch_mm: 75.123_456,
                count: 5
            }
        );

        // Leaving the group forgets its values.
        panel.exit_edit();
        assert!(panel.stored.is_none());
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
    fn selected_layout_buttons_change_both_axes_of_one_update() {
        let mut panel = form();
        panel.edit_target = Some(MAIN.into());
        panel.spacings = "120".into();
        panel.row_spacings = "80".into();
        let context = egui::Context::default();
        let frame = |panel: &mut Panel, width, events| {
            let out = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 210.),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| panel.layout_controls(ui),
            );
            let labels: Vec<_> = out
                .shapes
                .iter()
                .filter_map(|s| {
                    let egui::Shape::Text(t) = &s.shape else {
                        return None;
                    };
                    Some((t.galley.text().to_owned(), t.pos + t.galley.size() / 2.0))
                })
                .collect();
            out.drop_without_applying_deltas();
            labels
        };
        let wide = frame(&mut panel, 284., vec![]);
        let labels = frame(&mut panel, 265., vec![]);
        for (text, pos) in labels.iter().filter(|(s, _)| s == "+" || s == "−") {
            assert!(wide.iter().any(|(label, p)| {
                label == text && p.y == pos.y && (p.x - pos.x - 19.0).abs() < 0.1
            }));
        }
        let buttons: Vec<_> = labels.iter().filter(|(text, _)| text == "+").collect();
        assert_eq!(buttons.len(), 2);
        for &(_, pos) in buttons {
            assert!(pos.x < 265.);
            let press = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            frame(
                &mut panel,
                265.,
                vec![egui::Event::PointerMoved(pos), press(true), press(false)],
            );
        }
        assert!(
            frame(&mut panel, 265., vec![])
                .iter()
                .any(|(v, _)| v == "3 × 3 = 9")
        );
        assert!(panel.commit_job.is_none());
        let request = edit_request(&panel, [0., 0., 1.], PathBuf::from("S"), None).unwrap();
        assert_eq!(
            request.edit,
            BoltEdit::Update {
                target: ElementId::parse(MAIN).unwrap(),
                repin: None
            }
        );
        assert_eq!(
            request.input.spacing,
            BoltSpacing::Spacings(vec![120., 120.])
        );
        assert_eq!(request.input.row_spacings_mm, Some(vec![80., 80.]));
    }

    #[test]
    fn count_changes_preserve_pitch_and_never_invent_or_regularise_a_gap() {
        let pitch = 60.123_456_7;
        let more = stepped_gaps(&[pitch], 2, true).unwrap();
        assert_eq!(row_spacings(&more, false).unwrap(), [pitch, pitch]);
        assert_eq!(stepped_gaps(&[80., 80.], 3, false).as_deref(), Some("80"));
        assert_eq!(stepped_gaps(&[80.], 3, false).as_deref(), Some(""));
        assert_eq!(axis_count(Some(&[])), Some(1));
        assert_eq!(axis_count(None), None);
        for bad in [
            &[][..],
            &[0.],
            &[-1.],
            &[f64::INFINITY],
            &[f64::NAN],
            &[80.000_01, 80.000_02],
        ] {
            assert_eq!(stepped_gaps(bad, 2, true), None);
            assert_eq!(stepped_gaps(bad, 2, false), None);
        }
        assert!(stepped_gaps(&[80.; 2], MAX_BOLT_GROUP_SIZE / 4, true).is_some());
        assert!(stepped_gaps(&[80.; 2], MAX_BOLT_GROUP_SIZE / 4 + 1, true).is_none());
        assert!(stepped_gaps(&[80.], usize::MAX, true).is_none());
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
            let BoltEdit::Create(Some(entry)) = request.edit else {
                panic!("the form should create a bolt group");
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
        // One part is admitted for single-part bolt or hole groups.
        let mut single = form();
        single.parts.truncate(1);
        single.holes = Holes::Only;
        single.hole_diameter = "26".into();
        let single_req = edit_request(&single, [0.0, 0.0, 1.0], PathBuf::from("S"), None).unwrap();
        assert_eq!(single_req.input.parts.len(), 1);
        assert_eq!(single_req.input.hole_mode, Some(HoleMode::Only));
        // A hole group names no fastener and sends its own diameter, not a clearance.
        assert_eq!(single_req.edit, BoltEdit::Create(None));
        assert_eq!(single_req.input.hole_diameter_mm, Some(26.0));
        assert_eq!(single_req.input.hole_clearance_mm, None);
        assert_eq!(single_req.input.hole_type, Some(HoleType::Round));
        single.slotted = true;
        single.slot_length = "45".into();
        single.slot_axis = SlotAxis::Y;
        let slotted = edit_request(&single, [0.0, 0.0, 1.0], PathBuf::from("S"), None).unwrap();
        assert_eq!(
            slotted.input.hole_type,
            Some(HoleType::Slotted {
                length_mm: 45.0,
                axis: SlotAxis::Y
            })
        );
        let mut no_diameter = form();
        no_diameter.holes = Holes::Only;
        no_diameter.hole_diameter = String::new();
        assert!(
            edit_request(&no_diameter, [0.0, 0.0, 1.0], PathBuf::from("S"), None)
                .unwrap_err()
                .contains("Hole diameter")
        );
        let mut no_length = single;
        no_length.slot_length = "long".into();
        assert!(
            edit_request(&no_length, [0.0, 0.0, 1.0], PathBuf::from("S"), None)
                .unwrap_err()
                .contains("Slot length")
        );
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
        assert_eq!(mm_text(0.0), "0");
        assert_eq!(mm_text(150.0), "150");
        assert_eq!(mm_text(1.5), "1.5");
        assert_eq!(mm_text(-10.0), "-10");
        assert_eq!(mm_text(2.25), "2.25");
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
            invalid_bearings: vec![false, false],
            holes_mm: vec![vec![[20.0, 5.0, 0.0], [30.0, 5.0, 0.0], [25.0, -4.0, 0.0]]],
            invalid_holes: vec![false],
            warning: None,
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
        let mut handles = 0;
        let mut labels = 0;
        let mut rings = 0;
        for shape in &output.shapes {
            match &shape.shape {
                egui::Shape::LineSegment { .. } => segments += 1,
                egui::Shape::Circle(circle) if circle.fill != egui::Color32::TRANSPARENT => {
                    dots += 1
                }
                egui::Shape::Rect(_) => handles += 1,
                egui::Shape::Text(_) => labels += 1,
                egui::Shape::Path(_) => rings += 1,
                _ => {}
            }
        }
        output.drop_without_applying_deltas();
        // The soft row line, one dot per bearing, the two start/end handles and labels, the closed hole ring.
        assert_eq!((segments, dots, handles, labels, rings), (1, 2, 2, 2, 1));

        let bad_draft = BoltDraft {
            invalid_bearings: vec![false, true],
            invalid_holes: vec![true],
            warning: Some("Red preview".into()),
            ..draft
        };
        let bad_output = context.run_ui(Default::default(), |ui| {
            paint_bolt_draft(ui, rect, &view, [0.0; 3], &bad_draft);
        });
        let err_color = crate::theme::Palette::of(context.theme()).error;
        assert!(
            bad_output.shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::Shape::Circle(c) if c.fill == err_color)
            }),
            "invalid bearings paint in error red"
        );
        assert!(
            bad_output.shapes.iter().any(|shape| {
                matches!(
                    &shape.shape,
                    egui::Shape::Path(p)
                        if p.stroke.color == egui::epaint::ColorMode::Solid(err_color)
                )
            }),
            "invalid hole rings paint in error red"
        );
        bad_output.drop_without_applying_deltas();
    }

    #[test]
    fn plate_outline_checks_detect_protruding_and_overlapping_holes() {
        let outer = vec![
            [[0.0, 0.0], [200.0, 0.0]],
            [[200.0, 0.0], [200.0, 200.0]],
            [[200.0, 200.0], [0.0, 200.0]],
            [[0.0, 200.0], [0.0, 0.0]],
        ];
        let hole = |cx: f64, cy: f64| {
            (steel::model::command::HoleSpec::Round {
                centre_mm: [cx, cy],
                diameter_mm: 18.0,
            })
            .polygon()
            .unwrap()
        };
        let inside = hole(50.0, 100.0);
        let protruding = hole(195.0, 100.0);
        let outside = hole(230.0, 100.0);
        let overlapping = hole(60.0, 100.0);
        assert!(hole_fits_plate(&inside, &outer));
        assert!(!hole_fits_plate(&protruding, &outer));
        assert!(!hole_fits_plate(&outside, &outer));
        assert!(polygons_overlap_2d(&inside, &overlapping));
        assert!(!polygons_overlap_2d(&inside, &hole(100.0, 100.0)));
    }
}

// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Plate and member forms, placement input and creation results. The forms prepare typed
//! operations for the model worker. The engine owns geometry admission and returns stable refusals.

pub use beamcraft_commands::part_creation::StraightKind as MemberKind;
use beamcraft_commands::part_creation::{Member, NewPart, Outline, Profile, Shape};
#[cfg(test)]
use beamcraft_json::{Json, Limits};
use std::fmt;
use std::path::Path;

use crate::props::RevisionStamp;

/// The longest accepted text field: the engine counts label bytes, so the same limit is
/// checked in bytes before anything runs (the fields' character limit stays a soft affordance).
pub const MAX_TEXT: usize = 256;

/// The tools of this slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolKind {
    /// A rectangular plate (`create-plate`).
    Plate,
    /// A straight beam or column (`create-member`).
    Member,
}

/// A refused form field: shown next to the tool, nothing is run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormError {
    /// The field label.
    pub field: &'static str,
    /// What is wrong.
    pub message: String,
}

impl fmt::Display for FormError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.field, self.message)
    }
}

/// The plate form, as typed (millimetres).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlateForm {
    /// Optional ordered local XY contour from interactive placement; empty uses a rectangle.
    pub contour: String,
    /// Placement by size: one click sets the centre of a `width` x `length` rectangle,
    /// instead of picking every corner.
    pub by_size: bool,
    /// `--width`.
    pub width: String,
    /// `--length`.
    pub length: String,
    /// `--thickness`.
    pub thickness: String,
    /// `--thickness-side`: `top`, `middle` or `bottom`; empty is the engine's default, `top`.
    pub thickness_side: String,
    /// `--name`, optional.
    pub name: String,
    /// Authored part class, empty means the default zero.
    pub class: String,
    /// `--material-digest`, optional: a material definition of the store.
    pub material: Option<String>,
}

/// The straight-member form, as typed (millimetres).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberForm {
    /// `--kind`.
    pub kind: MemberKind,
    /// `--start X,Y,Z`.
    pub start: [String; 3],
    /// `--end X,Y,Z`.
    pub end: [String; 3],
    /// Optional numeric expression overriding the Cartesian start fields.
    pub start_input: String,
    /// Optional numeric expression overriding the Cartesian end fields.
    pub end_input: String,
    /// Direction constraint through the start, shared with the engine and CLI.
    pub axis_lock: beamcraft_engine::coordinate::AxisLock,
    /// `--profile-digest`: a profile definition of the store (required).
    pub profile: Option<String>,
    /// `--material-digest`, optional.
    pub material: Option<String>,
    /// `--name`, optional.
    pub name: String,
    /// Authored part class, empty means the default zero.
    pub class: String,
    /// The roll in degrees, optional (`--roll` takes radians; empty means the flag is absent).
    pub roll: String,
    /// `--section-plane`: `left`, `centre` or `right`.
    pub plane: String,
    /// `--section-plane-offset`, mm.
    pub plane_offset: String,
    /// `--section-depth`: `front`, `centre` or `back`.
    pub depth: String,
    /// `--section-depth-offset`, mm.
    pub depth_offset: String,
    /// `--start-offset`, mm.
    pub start_offset: String,
    /// `--end-offset`, mm.
    pub end_offset: String,
    /// `--orientation-xyzw X,Y,Z,W`, optional (empty means the flag is absent).
    pub orientation: String,
    /// Column height above its base point, in mm, when no top level is chosen.
    pub height: String,
    /// The level (identity) a column reaches instead of a height.
    pub top_level: Option<String>,
}

/// The column height the form starts with, in millimetres.
pub const DEFAULT_COLUMN_HEIGHT: &str = "3000";

impl MemberForm {
    /// Points an untouched precise end at the kind's own default: a column's top straight
    /// above its base at the form's height, a beam's end 1000 mm along X. A column started
    /// with the beam's horizontal end, which the base-then-height hint contradicted (the 562
    /// recheck). An end the user typed is kept.
    pub fn default_end_for_kind(&mut self) {
        let beam_end = ["1000", "0", "0"];
        let column_end = ["0", "0", self.height.as_str()];
        let untouched = self.start.iter().all(|v| v == "0")
            && (self.end.iter().zip(beam_end).all(|(v, d)| v == d)
                || self.end.iter().zip(column_end).all(|(v, d)| v == d));
        if !untouched {
            return;
        }
        self.end = match self.kind {
            MemberKind::Column => ["0".into(), "0".into(), self.height.clone()],
            MemberKind::Beam => beam_end.map(String::from),
        };
    }
}

impl Default for MemberForm {
    fn default() -> Self {
        Self {
            kind: MemberKind::Beam,
            start: ["0".into(), "0".into(), "0".into()],
            end: ["1000".into(), "0".into(), "0".into()],
            start_input: String::new(),
            end_input: String::new(),
            axis_lock: beamcraft_engine::coordinate::AxisLock::None,
            profile: None,
            material: None,
            name: String::new(),
            class: String::new(),
            roll: String::new(),
            plane: "centre".into(),
            plane_offset: "0".into(),
            depth: "centre".into(),
            depth_offset: "0".into(),
            start_offset: "0".into(),
            end_offset: "0".into(),
            orientation: String::new(),
            height: DEFAULT_COLUMN_HEIGHT.into(),
            top_level: None,
        }
    }
}

/// The placement quaternion a member form's orientation text stands for: an empty field is the
/// identity the commit runs (prepare omits the flag), and `None` is text that would not even
/// reach the engine's validation — the ghost preview draws nothing then.
pub fn orientation_or_identity(text: &str) -> Option<[f64; 4]> {
    let text = text.trim();
    if text.is_empty() {
        return Some([0.0, 0.0, 0.0, 1.0]);
    }
    text.split(',')
        .map(|part| part.trim().parse::<f64>().ok())
        .collect::<Option<Vec<f64>>>()?
        .try_into()
        .ok()
}

/// One typed creation, ready to submit to the model worker.
#[derive(Debug, Clone, PartialEq)]
pub struct Prepared {
    /// The active tool.
    pub kind: ToolKind,
    /// Part parameters and their target store.
    pub request: NewPart,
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
        // Say why the text does not parse: a decimal comma is the usual reason, and the value
        // itself may well be finite.
        Ok(_) => Err(FormError {
            field,
            message: format!("\"{text}\" is not a finite number"),
        }),
        Err(_) => Err(FormError {
            field,
            message: format!("\"{text}\" is not a number; use a period as the decimal separator"),
        }),
    }
}

fn point(field: &'static str, parts: &[String; 3]) -> Result<String, FormError> {
    let [x, y, z] = parts;
    for part in parts {
        number(field, part)?;
    }
    Ok(format!("{},{},{}", x.trim(), y.trim(), z.trim()))
}

fn quaternion(field: &'static str, text: &str) -> Result<[f64; 4], FormError> {
    let parts: Vec<_> = text.split(',').take(5).collect();
    let [x, y, z, w] = parts.as_slice() else {
        return Err(FormError {
            field,
            message: "enter four numbers X,Y,Z,W".into(),
        });
    };
    Ok([
        number(field, x)?,
        number(field, y)?,
        number(field, z)?,
        number(field, w)?,
    ])
}

fn name(text: &str) -> Result<Option<String>, FormError> {
    let text = text.trim();
    if text.len() > MAX_TEXT {
        return Err(FormError {
            field: "Name",
            message: format!("at most {MAX_TEXT} bytes"),
        });
    }
    Ok((!text.is_empty()).then(|| text.to_owned()))
}

fn part_class(text: &str) -> Result<i32, FormError> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(0);
    }
    text.parse().map_err(|_| FormError {
        field: "Class",
        message: "enter an integer in the int32 range".into(),
    })
}

impl PlateForm {
    /// Prepares a plate input from the current form.
    pub fn prepare(&self, store: &Path) -> Result<Prepared, FormError> {
        let outline = if self.contour.is_empty() {
            Outline::Rectangle {
                width_mm: number("Width", &self.width)?,
                length_mm: number("Length", &self.length)?,
            }
        } else {
            if self.contour.len() > 4096 {
                return Err(FormError {
                    field: "Contour",
                    message: "The contour exceeds the supported coordinate text limit (4096 bytes). Use fewer vertices or simpler coordinates.".into(),
                });
            }
            Outline::Contour(self.contour.clone())
        };
        let thickness_mm = number("Thickness", &self.thickness)?;
        let thickness_side = (!matches!(self.thickness_side.as_str(), "" | "top"))
            .then(|| self.thickness_side.clone());
        Ok(Prepared {
            kind: ToolKind::Plate,
            request: NewPart {
                store: store.to_path_buf(),
                actor: None,
                name: name(&self.name)?,
                class: part_class(&self.class)?,
                material: self.material.clone(),
                plane: None,
                shape: Shape::Plate {
                    outline,
                    thickness_mm,
                    thickness_side,
                },
            },
        })
    }
}

impl MemberForm {
    /// The top of a column whose base is `base` (world millimetres): straight up to the chosen
    /// level, or by the typed height. A level at or below the base is refused.
    pub fn column_end(
        &self,
        base: [f64; 3],
        levels: &[LevelChoice],
    ) -> Result<[f64; 3], FormError> {
        let [x, y, z] = base;
        if let Some(id) = &self.top_level {
            let level = levels.iter().find(|l| &l.id == id).ok_or(FormError {
                field: "Top level",
                message: "the level no longer exists".into(),
            })?;
            if level.elevation_mm <= z {
                return Err(FormError {
                    field: "Top level",
                    message: "the level must be above the base point".into(),
                });
            }
            return Ok([x, y, level.elevation_mm]);
        }
        let height = self
            .height
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|h| h.is_finite() && *h > 0.0 && *h <= MAX_COLUMN_HEIGHT_MM)
            .ok_or(FormError {
                field: "Height",
                message: "enter a positive height in millimetres".into(),
            })?;
        Ok([x, y, z + height])
    }

    /// The `create-member` command in global coordinates.
    pub fn prepare(&self, store: &Path) -> Result<Prepared, FormError> {
        self.prepare_in_plane(store, None)
    }

    /// The command with numeric inputs admitted in the active plane's axes when supplied.
    pub fn prepare_in_plane(
        &self,
        store: &Path,
        plane: Option<beamcraft_engine::work_plane::WorkPlane>,
    ) -> Result<Prepared, FormError> {
        let start = if self.start_input.trim().is_empty() {
            point("Start", &self.start)?
        } else {
            self.start_input.trim().to_owned()
        };
        let end = if self.end_input.trim().is_empty() {
            point("End", &self.end)?
        } else {
            self.end_input.trim().to_owned()
        };
        let reject = |e: beamcraft_model::command::CommandError| FormError {
            field: "Coordinates",
            message: e.to_string(),
        };
        let resolve = |text: &str, reference, lock| {
            plane.map_or_else(
                || beamcraft_engine::coordinate::resolve(text, reference, lock),
                |p| p.resolve_coordinate(text, reference, lock),
            )
        };
        let origin = resolve(
            &start,
            [0.0; 3],
            beamcraft_engine::coordinate::AxisLock::None,
        )
        .map_err(reject)?;
        resolve(&end, origin, self.axis_lock).map_err(reject)?;
        let profile = self.profile.as_ref().ok_or_else(|| FormError {
            field: "Profile",
            message: "choose a profile definition of the store".into(),
        })?;
        let profile = match profile.strip_prefix(BY_NAME) {
            Some(name) => Profile::Named(name.to_owned()),
            None => Profile::Pinned(profile.clone()),
        };
        let orientation = self.orientation.trim();
        if plane.is_some() && !orientation.is_empty() {
            return Err(FormError {
                field: "Work plane",
                message: "clear the explicit orientation before using a work plane".into(),
            });
        }
        let orientation_xyzw = (!orientation.is_empty())
            .then(|| quaternion("Orientation", orientation))
            .transpose()?;
        Ok(Prepared {
            kind: ToolKind::Member,
            request: NewPart {
                store: store.to_path_buf(),
                actor: None,
                name: name(&self.name)?,
                class: part_class(&self.class)?,
                material: self.material.clone(),
                plane: plane.map(Into::into),
                shape: Shape::Member(Member {
                    kind: self.kind,
                    start,
                    end,
                    axis_lock: self.axis_lock.token().to_owned(),
                    profile,
                    roll_rad: self.roll_radians()?,
                    orientation_xyzw,
                    position: self.section_placement()?.map(Into::into),
                }),
            },
        })
    }

    /// The typed roll in radians; `None` when the field is empty.
    pub fn roll_radians(&self) -> Result<Option<f64>, FormError> {
        let roll = self.roll.trim();
        if roll.is_empty() {
            return Ok(None);
        }
        let degrees = roll
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite())
            .ok_or_else(|| FormError {
                field: "Rotation",
                message: "enter a finite angle in degrees".into(),
            })?;
        Ok(Some(degrees.to_radians()))
    }

    fn position_fields(&self) -> [&str; 6] {
        [
            self.plane.trim(),
            self.plane_offset.trim(),
            self.depth.trim(),
            self.depth_offset.trim(),
            self.start_offset.trim(),
            self.end_offset.trim(),
        ]
    }

    /// The authored section position. The ghost and the committed part use the same terms.
    pub fn section_placement(
        &self,
    ) -> Result<Option<steel::model::command::SectionPlacement>, FormError> {
        use steel::model::command::{SectionDepthPosition, SectionPlanePosition};
        if self.position_fields() == Self::default().position_fields() {
            return Ok(None);
        }
        let plane = SectionPlanePosition::parse(self.plane.trim()).ok_or_else(|| FormError {
            field: "On plane",
            message: "choose left, centre or right".into(),
        })?;
        let depth = SectionDepthPosition::parse(self.depth.trim()).ok_or_else(|| FormError {
            field: "At depth",
            message: "choose front, centre or back".into(),
        })?;
        Ok(Some(steel::model::command::SectionPlacement {
            plane,
            plane_offset_mm: number("On plane offset", &self.plane_offset)?,
            depth,
            depth_offset_mm: number("At depth offset", &self.depth_offset)?,
            start_offset_mm: number("Start offset", &self.start_offset)?,
            end_offset_mm: number("End offset", &self.end_offset)?,
        }))
    }

    /// Fills both endpoints from resolved world points (the two clicks of the viewport
    /// placement): the shortest decimal text that parses back exactly.
    pub fn set_endpoints(&mut self, start: [f64; 3], end: [f64; 3]) {
        let text = |p: [f64; 3]| {
            let [x, y, z] = p.map(|v| format!("{v}"));
            [x, y, z]
        };
        self.start_input.clear();
        self.end_input.clear();
        self.start = text(start);
        self.end = text(end);
    }
}

/// A refusal or failure of a model operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolError {
    /// A stable operation code such as `INVALID_ARGUMENT`, or a local adapter error code.
    pub code: String,
    /// A displayable diagnostic.
    pub message: String,
}

impl From<beamcraft_commands::worker::Failure> for ToolError {
    fn from(error: beamcraft_commands::worker::Failure) -> Self {
        Self::local(error.code.as_str(), error.message)
    }
}

impl fmt::Display for ToolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl ToolError {
    pub(crate) fn local(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_owned(),
            message: message.into(),
        }
    }
}

/// What a committed command created, as the CLI reported it.
#[derive(Debug, Clone, PartialEq)]
pub struct Created {
    /// The tool.
    pub kind: ToolKind,
    /// The new element's id.
    pub element_id: String,
    /// The element's name.
    pub name: String,
    /// The digest of its mesh (shape key); `None` for a retained degenerate element (A-2
    /// D-7), whose authored geometry the kernel cannot evaluate.
    pub mesh_digest: Option<String>,
    /// Its volume in mm3, when the CLI reports a current one.
    pub volume_mm3: Option<f64>,
    /// The accepted revision that contains it.
    pub revision_id: String,
    /// The revision's manifest digest, which is what the view snapshot pins.
    pub manifest_digest: String,
    /// The revision's sequence number.
    pub sequence: u64,
    /// True when the CLI answered an already applied operation again.
    pub replayed: bool,
}

#[cfg(test)]
pub(crate) fn decode(stdout: &[u8]) -> Result<Json, ToolError> {
    beamcraft_json::decode(stdout, &Limits::DEFAULT)
        .map_err(|_| ToolError::local("UNREADABLE_REPLY", "the CLI reply is not valid JSON"))
}

#[cfg(test)]
pub(crate) fn text(json: &Json, key: &str) -> Option<String> {
    json.get(key)
        .ok()
        .and_then(|v| v.string().ok())
        .map(str::to_owned)
}

/// The refusal in a reply, if the reply is one.
#[cfg(test)]
pub(crate) fn rejection(reply: &Json, exit_code: Option<i32>) -> Option<ToolError> {
    let outcome = text(reply, "outcome");
    let rejected = matches!(outcome.as_deref(), Some("rejected" | "outcome_unknown"));
    if !rejected && exit_code == Some(0) {
        return None;
    }
    let code = text(reply, "code")
        .filter(|c| c.len() <= 48 && c.bytes().all(|b| b.is_ascii_uppercase() || b == b'_'))
        .unwrap_or_else(|| "CLI_FAILED".to_owned());
    let mut message = text(reply, "message").unwrap_or_else(|| match exit_code {
        Some(code) => format!("the CLI exited with status {code}"),
        None => "the CLI ended without a status".to_owned(),
    });
    if outcome.as_deref() == Some("outcome_unknown") {
        message.push_str(" (the result is unknown: reload to see whether it was accepted)");
    }
    message.truncate(message.floor_char_boundary(512));
    Some(ToolError { code, message })
}

impl Created {
    pub(crate) fn from_part(
        kind: ToolKind,
        part: beamcraft_commands::part_creation::CreatedPart,
    ) -> Self {
        Self {
            kind,
            element_id: part.id.to_string(),
            name: part.name,
            mesh_digest: part.mesh_digest,
            volume_mm3: part.volume_mm3,
            revision_id: part.revision.id,
            manifest_digest: part.revision.manifest,
            sequence: part.revision.sequence,
            replayed: part.replayed,
        }
    }
}

/// One definition of the store that a form can choose.
#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    /// The definition's content digest (what the CLI takes).
    pub digest: String,
    /// A short label for the list.
    pub label: String,
    /// Width and height of a rectangle section, when the definition is one: the display-only
    /// ghost preview is drawn for these and only these (the engine builds the real shape).
    pub rect_mm: Option<[f64; 2]>,
}

/// The two-click 3D placement of the member tool (issue #134): the first resolved point arms
/// the start, the second fills the form's endpoints. The points are resolved outside (the
/// engine's pick on the viewed snapshot, else the ground plane); this only remembers them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BeamPlace {
    start: Option<[f64; 3]>,
}

impl BeamPlace {
    /// The armed start point, if any.
    pub fn start(&self) -> Option<[f64; 3]> {
        self.start
    }

    /// Records a click. The first arms the start; the second returns the `(start, end)` pair.
    pub fn click(&mut self, point: [f64; 3]) -> Option<([f64; 3], [f64; 3])> {
        match self.start {
            None => {
                self.start = Some(point);
                None
            }
            Some(start) => {
                self.start = None;
                Some((start, point))
            }
        }
    }

    /// Drops the armed start (Esc, a mode change, a commit).
    pub fn reset(&mut self) {
        self.start = None;
    }
}

/// One part preset of the project's environment: the defaults a new part of `kind` starts from.
#[derive(Debug, Clone, PartialEq)]
pub struct PartPreset {
    /// The preset's id, unique in the environment.
    pub id: String,
    /// `beam`, `column` or `plate`.
    pub kind: String,
    /// The default part name.
    pub name: String,
    /// The default part class.
    pub class: i32,
    /// The display name of the default material.
    pub material: Option<String>,
    /// The designation of the default profile (members only).
    pub profile: Option<String>,
    /// The default thickness in millimetres (plates only).
    pub thickness_mm: Option<f64>,
}

/// The preset kind a tool and member kind stand for.
pub fn preset_kind(tool: ToolKind, member: MemberKind) -> &'static str {
    match (tool, member) {
        (ToolKind::Plate, _) => "plate",
        (ToolKind::Member, MemberKind::Beam) => "beam",
        (ToolKind::Member, MemberKind::Column) => "column",
    }
}

/// A level of the model: the top a column can reach.
#[derive(Debug, Clone, PartialEq)]
pub struct LevelChoice {
    /// The level's identity.
    pub id: String,
    /// Its label.
    pub name: String,
    /// Its elevation in millimetres.
    pub elevation_mm: f64,
    /// How many elements are assigned to it.
    pub elements: usize,
}

/// The tallest column the form builds from a height, in millimetres.
pub const MAX_COLUMN_HEIGHT_MM: f64 = 1_000_000.0;

/// Rich section metadata of a profile in the model or environment catalogue.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProfileMeta {
    /// Human-readable designation (`I-300x150`, `HEB200`, etc.).
    pub designation: String,
    /// Shape family token (`rectangle`, `i_shape`, `channel`, `angle`, `rhs`, `chs`, ...).
    pub family: String,
    /// Optional governing standard label.
    pub standard: Option<String>,
    /// Overall width and height in mm when known.
    pub extent_mm: Option<[f64; 2]>,
    /// Named parametric dimensions in mm (`h`, `b`, `tw`, `tf`, `r`, `t`, `c`, `d`).
    pub parameters_mm: Vec<(String, f64)>,
    /// Declared or kernel area in mm².
    pub area_mm2: Option<f64>,
    /// Linear mass in kg/m.
    pub mass_per_meter_kg: Option<f64>,
    /// `true` when offered from the environment library and not yet pinned into the model.
    pub from_environment: bool,
}

/// The profile and material definitions of the accepted revision.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Definitions {
    /// Profiles, for `--profile-digest`.
    pub profiles: Vec<Choice>,
    /// Section metadata keyed by [`Choice::digest`], for the Profile Catalogue UI.
    pub profile_meta: std::collections::BTreeMap<String, ProfileMeta>,
    /// Materials, for `--material-digest`.
    pub materials: Vec<Choice>,
    /// The part presets of the project's environment, defaults first within a kind.
    pub presets: Vec<PartPreset>,
    /// The view filters the project's environment declares.
    pub view_filters: Vec<beamcraft_engine::views::ViewFilter>,
    /// The view presets the project's environment declares; their overrides name its filters.
    pub view_presets: Vec<beamcraft_engine::presets::ViewPreset>,
    /// The levels of the model, for a column's top.
    pub levels: Vec<LevelChoice>,
    /// The revision the listing was read from: the store's head at that moment.
    pub head: Option<RevisionStamp>,
}

impl Definitions {
    /// Builds the window's choices from the catalogue pinned with its model snapshot.
    pub fn from_catalog(catalog: beamcraft_commands::catalog::Catalog) -> Self {
        let mut definitions = Self {
            view_filters: catalog.filters(),
            view_presets: catalog.view_presets(),
            head: Some(RevisionStamp {
                revision_id: catalog.revision.id,
                manifest_digest: catalog.revision.manifest,
                sequence: catalog.revision.sequence,
            }),
            ..Self::default()
        };
        for profile in catalog.profiles {
            let [width, height] = profile.extent_mm;
            let (digest, label) = if profile.from_environment {
                (
                    format!("{BY_NAME}{}", profile.identity),
                    profile.name.clone(),
                )
            } else {
                let label = format!(
                    "{} {width} x {height} mm ({})",
                    profile.name,
                    short(&profile.identity)
                );
                (profile.identity, label)
            };
            definitions.profile_meta.insert(
                digest.clone(),
                ProfileMeta {
                    designation: profile.name,
                    family: profile.family,
                    standard: profile.standard,
                    extent_mm: Some(profile.extent_mm),
                    parameters_mm: profile.parameters_mm.into_iter().collect(),
                    area_mm2: profile.area_mm2,
                    mass_per_meter_kg: profile.mass_per_meter_kg,
                    from_environment: profile.from_environment,
                },
            );
            definitions.profiles.push(Choice {
                digest,
                label,
                rect_mm: Some(profile.extent_mm),
            });
        }
        definitions.materials = catalog
            .materials
            .into_iter()
            .map(|material| Choice {
                label: format!("{} ({})", material.name, short(&material.digest)),
                digest: material.digest,
                rect_mm: None,
            })
            .collect();
        definitions.presets = catalog
            .part_presets
            .into_iter()
            .map(|preset| PartPreset {
                id: preset.id,
                kind: preset.kind,
                name: preset.name,
                class: preset.class,
                material: preset.material,
                profile: preset.profile,
                thickness_mm: preset.thickness_mm,
            })
            .collect();
        definitions.levels = catalog
            .levels
            .into_iter()
            .map(|level| LevelChoice {
                id: level.id,
                name: level.name,
                elevation_mm: level.elevation_mm,
                elements: 0,
            })
            .collect();
        definitions
    }
}

/// Prefix of a profile choice that is only in the project's environment, not in the model yet:
/// the rest is its designation, resolved when the member is created.
pub const BY_NAME: &str = "name:";

fn short(digest: &str) -> &str {
    digest.get(..8).unwrap_or(digest)
}

/// The tools panel's state machine: edit, preview (stage one command), commit or cancel.
/// Commit runs only what was previewed and only while the form still produces that command.
#[derive(Debug, Clone)]
pub struct Tools {
    /// The selected tool.
    pub active: ToolKind,
    /// The plate form.
    pub plate: PlateForm,
    /// The member form.
    pub member: MemberForm,
    /// The store's definitions, as of the last refresh.
    pub definitions: Definitions,
    /// The author recorded as `--actor-id` of every create command, when the window has one.
    pub actor: Option<String>,
    /// Active session frame; no plane is authored in the model.
    pub plane: Option<beamcraft_engine::work_plane::WorkPlane>,
    /// Per-contour frame inferred from picked world vertices; never replaces the session plane.
    pub plate_plane: Option<beamcraft_engine::work_plane::WorkPlane>,
    /// The preset the active form was last filled from.
    pub chosen_preset: Option<String>,
    pending_preset: Option<&'static str>,
    staged: Option<Prepared>,
    busy: bool,
}

impl Default for Tools {
    fn default() -> Self {
        Self {
            active: ToolKind::Plate,
            plate: PlateForm::default(),
            member: MemberForm::default(),
            definitions: Definitions::default(),
            actor: None,
            plane: None,
            plate_plane: None,
            chosen_preset: None,
            pending_preset: None,
            staged: None,
            busy: false,
        }
    }
}

impl Tools {
    /// Applies a definitions refresh. A failed refresh clears the choices (they would be stale)
    /// and returns the reason to show; a store without a revision has no definitions yet and
    /// is not an error. A selected choice that no longer exists is deselected.
    pub fn apply_definitions(&mut self, result: Result<Definitions, ToolError>) -> Option<String> {
        let (definitions, problem) = match result {
            Ok(definitions) => (definitions, None),
            Err(e) if e.code == "NOT_FOUND" => (Definitions::default(), None),
            Err(e) => (Definitions::default(), Some(format!("definitions: {e}"))),
        };
        let known = |list: &[Choice], digest: &Option<String>| {
            digest
                .as_ref()
                .is_some_and(|d| list.iter().any(|c| &c.digest == d))
        };
        if !known(&definitions.profiles, &self.member.profile) {
            // A profile picked from the environment gets a digest once a member defined it, so
            // the selection follows it by name instead of being dropped.
            self.member.profile = self
                .member
                .profile
                .as_deref()
                .and_then(|key| key.strip_prefix(BY_NAME))
                .and_then(|name| {
                    definitions.profiles.iter().find(|c| {
                        c.label.starts_with(&format!("{name} ")) && !c.digest.starts_with(BY_NAME)
                    })
                })
                .map(|c| c.digest.clone());
        }
        if !known(&definitions.materials, &self.member.material) {
            self.member.material = None;
        }
        if !known(&definitions.materials, &self.plate.material) {
            self.plate.material = None;
        }
        if self
            .member
            .top_level
            .as_ref()
            .is_some_and(|id| !definitions.levels.iter().any(|l| &l.id == id))
        {
            self.member.top_level = None;
        }
        self.definitions = definitions;
        if let Some(kind) = self.pending_preset.take() {
            self.use_preset(kind, None);
        }
        self.fill_empty_choices();
        problem
    }

    /// A tool never opens on an empty profile or material while the model offers some: an
    /// unset choice takes the first one listed (the store's own first, then the environment's),
    /// so a column or beam can be placed at once and changed afterwards.
    fn fill_empty_choices(&mut self) {
        let first = |list: &[Choice]| list.first().map(|c| c.digest.clone());
        if self.member.profile.is_none() {
            self.member.profile = first(&self.definitions.profiles);
        }
        if self.member.material.is_none() {
            self.member.material = first(&self.definitions.materials);
        }
        if self.plate.material.is_none() {
            self.plate.material = first(&self.definitions.materials);
        }
    }

    /// The presets of `kind` the environment offers, the default first.
    pub fn presets_of(&self, kind: &str) -> Vec<&PartPreset> {
        self.definitions
            .presets
            .iter()
            .filter(|p| p.kind == kind)
            .collect()
    }

    /// The kind of preset the active tool and member kind stand for.
    pub fn active_preset_kind(&self) -> &'static str {
        preset_kind(self.active, self.member.kind)
    }

    /// Fills the form of the active tool from the preset `id` of `kind`, or from the default
    /// preset of the kind when `id` is `None`. Without a listing yet (a project that was just
    /// opened) the default is applied as soon as the definitions arrive. A material or profile
    /// the model does not offer is left unselected; every field stays editable afterwards.
    pub fn use_preset(&mut self, kind: &'static str, id: Option<&str>) {
        let preset = self
            .definitions
            .presets
            .iter()
            .find(|p| p.kind == kind && id.is_none_or(|id| p.id == id))
            .cloned();
        let Some(preset) = preset else {
            self.chosen_preset = None;
            if id.is_none() {
                self.pending_preset = Some(kind);
            }
            return;
        };
        self.pending_preset = None;
        let material = preset.material.as_deref().and_then(|name| {
            self.definitions
                .materials
                .iter()
                .find(|c| c.label.starts_with(&format!("{name} (")))
                .map(|c| c.digest.clone())
        });
        if kind == "plate" {
            self.plate.name.clone_from(&preset.name);
            self.plate.class = preset.class.to_string();
            self.plate.material = material;
            if let Some(thickness) = preset.thickness_mm {
                self.plate.thickness = format!("{thickness}");
            }
        } else {
            self.member.name.clone_from(&preset.name);
            self.member.class = preset.class.to_string();
            self.member.material = material;
            self.member.profile = preset.profile.as_deref().and_then(|designation| {
                let profiles = &self.definitions.profiles;
                profiles
                    .iter()
                    .find(|c| {
                        !c.digest.starts_with(BY_NAME)
                            && c.label.starts_with(&format!("{designation} "))
                    })
                    .or_else(|| {
                        profiles
                            .iter()
                            .find(|c| c.digest == format!("{BY_NAME}{designation}"))
                    })
                    .map(|c| c.digest.clone())
            });
        }
        self.chosen_preset = Some(preset.id);
    }
    /// The command of the selected form.
    pub fn prepare(&self, store: &Path) -> Result<Prepared, FormError> {
        let mut prepared = match self.active {
            ToolKind::Plate => self.plate.prepare(store),
            ToolKind::Member => self.member.prepare_in_plane(store, self.plane),
        }?;
        if self.active == ToolKind::Plate {
            prepared.request.plane = self.plate_plane.or(self.plane).map(Into::into);
        }
        prepared.request.actor.clone_from(&self.actor);
        Ok(prepared)
    }

    /// Stages the selected form's command for review; nothing is run or written.
    pub fn preview(&mut self, store: &Path) -> Result<&Prepared, FormError> {
        let prepared = self.prepare(store)?;
        Ok(self.staged.insert(prepared))
    }

    /// The staged command, if any.
    pub fn staged(&self) -> Option<&Prepared> {
        self.staged.as_ref()
    }

    /// True while a committed command runs.
    pub fn busy(&self) -> bool {
        self.busy
    }

    /// True when a command is staged and the form still produces it.
    pub fn can_commit(&self, store: &Path) -> bool {
        !self.busy
            && self
                .staged
                .as_ref()
                .is_some_and(|s| self.prepare(store).is_ok_and(|now| now == *s))
    }

    /// Drops the staged command. Nothing was run, so nothing is published.
    pub fn cancel(&mut self) {
        self.staged = None;
    }

    /// Takes the staged command to run and marks the panel busy; `None` when nothing is staged,
    /// the form changed since the preview, or a command is already running.
    pub fn begin_commit(&mut self, store: &Path) -> Option<Prepared> {
        if !self.can_commit(store) {
            return None;
        }
        self.busy = true;
        self.staged.take()
    }

    /// Ends the running command; the next edit starts from the same form values.
    pub fn finish(&mut self) {
        self.busy = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_column_starts_with_its_top_above_its_base() {
        let mut form = MemberForm {
            kind: MemberKind::Column,
            ..MemberForm::default()
        };
        form.default_end_for_kind();
        assert_eq!(
            form.end,
            ["0", "0", DEFAULT_COLUMN_HEIGHT].map(String::from)
        );
        form.kind = MemberKind::Beam;
        form.default_end_for_kind();
        assert_eq!(form.end, ["1000", "0", "0"].map(String::from));
        // A typed end is the user's and stays.
        form.end = ["5", "6", "7"].map(String::from);
        form.kind = MemberKind::Column;
        form.default_end_for_kind();
        assert_eq!(form.end, ["5", "6", "7"].map(String::from));
    }

    fn store() -> &'static Path {
        Path::new("S")
    }

    fn plate() -> PlateForm {
        PlateForm {
            width: " 1000 ".into(),
            length: "500".into(),
            thickness: "10".into(),
            ..PlateForm::default()
        }
    }

    fn member_input(prepared: Prepared) -> Member {
        let Shape::Member(member) = prepared.request.shape else {
            panic!("expected a prepared member");
        };
        member
    }

    const DIGEST: &str = "5d660dddce23e62c2544f796a80fd32de3725defa13dee514572833f0d886cb1";

    #[test]
    fn numeric_input_preserves_coordinate_expressions_and_uses_engine_validation() {
        use beamcraft_engine::coordinate::{AxisLock, resolve};
        let mut form = MemberForm {
            profile: Some("profile".into()),
            start_input: "100,200,300".into(),
            end_input: "@300,400,50".into(),
            axis_lock: AxisLock::Y,
            ..MemberForm::default()
        };
        let prepared = member_input(form.prepare(Path::new("S")).unwrap());
        let start = resolve(&prepared.start, [0.; 3], AxisLock::None).unwrap();
        assert_eq!(
            resolve(
                &prepared.end,
                start,
                AxisLock::parse(&prepared.axis_lock).unwrap()
            )
            .unwrap(),
            [100., 600., 300.]
        );
        form.end_input = "@5<NaN".into();
        assert!(form.prepare(Path::new("S")).is_err());
        form.set_endpoints([0.; 3], [0., 0., 500.]);
        assert!(form.start_input.is_empty() && form.end_input.is_empty());
    }

    #[test]
    fn review_contour_cannot_exceed_its_text_budget() {
        let mut form = plate();
        form.contour = "0,0;".repeat(1024) + "1";
        assert!(form.prepare(store()).is_err());
    }

    #[test]
    fn a_thickness_side_is_supplied_when_it_differs_from_the_default() {
        let mut form = plate();
        for (side, expected) in [("", None), ("top", None), ("bottom", Some("bottom"))] {
            form.thickness_side = side.into();
            let Shape::Plate { thickness_side, .. } = form.prepare(store()).unwrap().request.shape
            else {
                panic!("expected a plate");
            };
            assert_eq!(thickness_side.as_deref(), expected);
        }
    }

    #[test]
    fn a_plate_maps_to_typed_dimensions_and_material() {
        let mut form = plate();
        form.name = "  P1 ".into();
        form.material = Some(DIGEST.into());
        let request = form.prepare(store()).unwrap().request;
        assert_eq!(request.store, Path::new("S"));
        assert_eq!(request.name.as_deref(), Some("P1"));
        assert_eq!(request.material.as_deref(), Some(DIGEST));
        assert_eq!(
            request.shape,
            Shape::Plate {
                outline: Outline::Rectangle {
                    width_mm: 1000.0,
                    length_mm: 500.0
                },
                thickness_mm: 10.0,
                thickness_side: None,
            }
        );
    }

    #[test]
    fn a_member_maps_to_typed_endpoints_and_profile() {
        let mut form = MemberForm {
            kind: MemberKind::Column,
            end: ["0".into(), "0".into(), "3000.5".into()],
            profile: Some(DIGEST.into()),
            ..MemberForm::default()
        };
        let prepared = form.prepare(store()).unwrap();
        assert_eq!(prepared.kind, ToolKind::Member);
        let member = member_input(prepared);
        assert_eq!(member.kind, MemberKind::Column);
        assert_eq!((&*member.start, &*member.end), ("0,0,0", "0,0,3000.5"));
        assert_eq!(member.profile, Profile::Pinned(DIGEST.into()));
        form.profile = None;
        assert_eq!(form.prepare(store()).unwrap_err().field, "Profile");
    }

    #[test]
    fn the_ghost_orientation_is_identity_for_an_empty_field_and_none_for_garbage() {
        // Empty is the identity the commit runs: prepare omits the flag then.
        assert_eq!(orientation_or_identity("  "), Some([0.0, 0.0, 0.0, 1.0]));
        // The decimal text parses to the nearest f64, which is the constant itself.
        let half = core::f64::consts::FRAC_1_SQRT_2;
        assert_eq!(
            orientation_or_identity("0,0,0.7071067811865476,0.7071067811865476"),
            Some([0.0, 0.0, half, half])
        );
        for bad in ["0,0,1", "0,0,1,2,3", "0,0,x,1", ",,,", "0, 0, 0"] {
            assert_eq!(orientation_or_identity(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn roll_and_orientation_extend_the_member_command_only_when_filled() {
        let mut form = MemberForm {
            profile: Some(DIGEST.into()),
            ..MemberForm::default()
        };
        let defaults = member_input(form.prepare(store()).unwrap());
        assert!(defaults.roll_rad.is_none());
        assert!(defaults.orientation_xyzw.is_none());
        form.roll = " 45 ".into();
        form.orientation = "0,0,0.7071067811865476,0.7071067811865476".into();
        let authored = member_input(form.prepare(store()).unwrap());
        assert!(authored.position.is_none());
        assert_eq!(authored.roll_rad, Some(45.0_f64.to_radians()));
        assert_eq!(
            authored.orientation_xyzw,
            orientation_or_identity(&form.orientation)
        );
        let error_of = |roll: &str, orientation: &str| {
            MemberForm {
                profile: Some(DIGEST.into()),
                roll: roll.into(),
                orientation: orientation.into(),
                ..MemberForm::default()
            }
            .prepare(store())
            .unwrap_err()
        };
        assert_eq!(error_of("x", "").field, "Rotation");
        assert_eq!(error_of("", "0,0,1").field, "Orientation");
        assert_eq!(error_of("", "0,0,1,2,3").field, "Orientation");
    }

    #[test]
    fn a_position_on_the_axis_is_sent_whole_and_only_when_it_differs() {
        let mut form = MemberForm {
            profile: Some(DIGEST.into()),
            ..MemberForm::default()
        };
        form.plane = "left".into();
        form.start_offset = "25.5".into();
        let position = member_input(form.prepare(store()).unwrap())
            .position
            .unwrap();
        assert_eq!(position.plane, "left");
        assert_eq!(position.depth, "centre");
        assert_eq!(position.plane_offset_mm, 0.0);
        assert_eq!(position.start_offset_mm, 25.5);
        form.end_offset = "x".into();
        assert_eq!(form.prepare(store()).unwrap_err().field, "End offset");
    }

    #[test]
    fn the_ghost_takes_the_position_the_command_authors() {
        use steel::model::command::{SectionDepthPosition, SectionPlanePosition};
        let mut form = MemberForm::default();
        assert_eq!(form.section_placement().unwrap(), None);
        form.depth = "front".into();
        form.end_offset = "-150".into();
        let placement = form.section_placement().unwrap().unwrap();
        assert_eq!(placement.depth, SectionDepthPosition::Front);
        assert_eq!(placement.plane, SectionPlanePosition::Centre);
        assert_eq!(placement.end_offset_mm, -150.0);
        assert_eq!(placement.start_offset_mm, 0.0);
        form.depth_offset = "1,5".into();
        assert_eq!(
            form.section_placement().unwrap_err().field,
            "At depth offset"
        );
    }

    #[test]
    fn the_viewport_clicks_fill_the_endpoints_and_the_place_state_remembers_the_start() {
        let mut place = BeamPlace::default();
        assert_eq!(place.start(), None);
        assert_eq!(place.click([0.0, 0.0, 0.0]), None);
        assert_eq!(place.start(), Some([0.0, 0.0, 0.0]));
        assert_eq!(
            place.click([4000.0, 0.0, 4000.0]),
            Some(([0.0, 0.0, 0.0], [4000.0, 0.0, 4000.0]))
        );
        assert_eq!(place.start(), None);
        place.reset();
        assert_eq!(place.start(), None);

        let mut form = MemberForm::default();
        form.set_endpoints([0.0, -0.25, 1e6], [4000.0, 0.0, 4000.0]);
        assert_eq!(
            form.start,
            ["0".to_owned(), "-0.25".to_owned(), "1000000".to_owned()]
        );
        assert_eq!(
            form.end,
            ["4000".to_owned(), "0".to_owned(), "4000".to_owned()]
        );
        form.profile = Some(DIGEST.into());
        let member = member_input(form.prepare(store()).unwrap());
        assert_eq!(member.start, "0,-0.25,1000000");
        assert_eq!(member.end, "4000,0,4000");
    }

    #[test]
    fn bad_numbers_are_refused_before_anything_runs() {
        for bad in ["", "  ", "abc", "1,5", "NaN", "inf", "-inf", "1e999"] {
            let mut form = plate();
            form.width = bad.into();
            let error = form.prepare(store()).unwrap_err();
            assert_eq!(error.field, "Width", "{bad:?}");
        }
        // A decimal comma parses to nothing: the message says what to use, not that the value
        // is infinite.
        let mut form = plate();
        form.thickness = "12,5".into();
        let error = form.prepare(store()).unwrap_err();
        assert!(error.message.contains("period"), "{}", error.message);
        let mut member = MemberForm {
            profile: Some(DIGEST.into()),
            ..MemberForm::default()
        };
        member.end[2] = "x".into();
        assert_eq!(member.prepare(store()).unwrap_err().field, "End");
        // Engineering rules (positive size, caps) are the engine's: the UI forwards them.
        let mut form = plate();
        form.thickness = "-4".into();
        assert!(form.prepare(store()).is_ok());
        form.name = "n".repeat(MAX_TEXT + 1);
        assert_eq!(form.prepare(store()).unwrap_err().field, "Name");
        // The engine counts bytes: 150 Cyrillic letters are 150 characters but 300 bytes.
        form.name = "ы".repeat(MAX_TEXT / 2 + 1);
        assert_eq!(form.prepare(store()).unwrap_err().field, "Name");
        assert!(form.prepare(store()).unwrap_err().message.contains("bytes"));
        form.name = "ы".repeat(100);
        assert!(form.prepare(store()).is_ok());
    }

    #[test]
    fn a_profile_of_the_environment_is_offered_and_created_by_name() {
        let definitions = Definitions {
            profiles: vec![Choice {
                digest: "name:I-300x150".into(),
                label: "I-300x150".into(),
                rect_mm: Some([150.0, 300.0]),
            }],
            ..Definitions::default()
        };

        let mut tools = Tools::default();
        tools.member.profile = Some("name:I-300x150".into());
        assert_eq!(tools.apply_definitions(Ok(definitions)), None);
        assert_eq!(tools.member.profile.as_deref(), Some("name:I-300x150"));
        let member = member_input(tools.member.prepare(store()).unwrap());
        assert_eq!(member.profile, Profile::Named("I-300x150".into()));

        // Once a member defined it, the model lists it with a digest and the selection follows.
        let defined = Definitions {
            profiles: vec![Choice {
                digest: DIGEST.into(),
                label: format!("I-300x150 ({})", short(DIGEST)),
                rect_mm: None,
            }],
            ..Definitions::default()
        };
        assert_eq!(tools.apply_definitions(Ok(defined)), None);
        assert_eq!(tools.member.profile.as_deref(), Some(DIGEST));
    }

    #[test]
    fn a_column_top_follows_the_level_or_the_height() {
        let definitions = Definitions {
            levels: vec![
                LevelChoice {
                    id: "L1".into(),
                    name: "Roof".into(),
                    elevation_mm: 6000.0,
                    elements: 0,
                },
                LevelChoice {
                    id: "L0".into(),
                    name: "Floor".into(),
                    elevation_mm: 0.0,
                    elements: 0,
                },
            ],
            ..Definitions::default()
        };
        let mut form = MemberForm {
            kind: MemberKind::Column,
            ..MemberForm::default()
        };
        // By height: straight up from the base.
        form.height = "2500".into();
        assert_eq!(
            form.column_end([10.0, 20.0, 100.0], &definitions.levels),
            Ok([10.0, 20.0, 2600.0])
        );
        for bad in ["", "0", "-5", "abc", "1e9", "NaN"] {
            form.height = bad.into();
            assert_eq!(
                form.column_end([0.0; 3], &definitions.levels)
                    .unwrap_err()
                    .field,
                "Height",
                "{bad}"
            );
        }
        // By level: the top is the level's elevation, which must lie above the base.
        form.top_level = Some("L1".into());
        assert_eq!(
            form.column_end([10.0, 20.0, 100.0], &definitions.levels),
            Ok([10.0, 20.0, 6000.0])
        );
        assert_eq!(
            form.column_end([0.0, 0.0, 6000.0], &definitions.levels)
                .unwrap_err()
                .field,
            "Top level"
        );
        // A level that is gone from the model is dropped on refresh.
        let mut tools = Tools::default();
        tools.member.top_level = Some("gone".into());
        assert_eq!(tools.apply_definitions(Ok(definitions)), None);
        assert_eq!(tools.member.top_level, None);
    }

    #[test]
    fn a_new_part_starts_from_the_default_preset_of_its_kind() {
        let definitions = Definitions {
            profiles: vec![Choice {
                digest: "name:H-200x200".into(),
                label: "H-200x200".into(),
                rect_mm: None,
            }],
            materials: vec![Choice {
                digest: "m1".into(),
                label: "Steel".into(),
                rect_mm: None,
            }],
            presets: vec![
                PartPreset {
                    id: "Column".into(),
                    kind: "column".into(),
                    name: "Column".into(),
                    class: 1,
                    material: Some("Steel".into()),
                    profile: Some("H-200x200".into()),
                    thickness_mm: None,
                },
                PartPreset {
                    id: "Plate".into(),
                    kind: "plate".into(),
                    name: "Plate".into(),
                    class: 3,
                    material: Some("Steel".into()),
                    profile: None,
                    thickness_mm: Some(12.0),
                },
                PartPreset {
                    id: "Plate_Thin".into(),
                    kind: "plate".into(),
                    name: "Thin".into(),
                    class: 4,
                    material: None,
                    profile: None,
                    thickness_mm: Some(6.0),
                },
            ],
            ..Definitions::default()
        };

        let mut tools = Tools::default();
        // Asked before the listing arrived: applied as soon as it does.
        tools.member.kind = MemberKind::Column;
        tools.active = ToolKind::Member;
        tools.use_preset("column", None);
        assert_eq!(tools.member.name, "");
        assert_eq!(tools.apply_definitions(Ok(definitions)), None);
        assert_eq!(tools.member.name, "Column");
        assert_eq!(tools.member.class, "1");
        assert_eq!(tools.member.profile.as_deref(), Some("name:H-200x200"));
        assert!(tools.member.material.is_some());
        let prepared = tools.member.prepare(store()).unwrap();
        assert_eq!(prepared.request.class, 1);
        assert_eq!(
            member_input(prepared).profile,
            Profile::Named("H-200x200".into())
        );

        tools.active = ToolKind::Plate;
        tools.use_preset("plate", None);
        assert_eq!(
            (tools.plate.name.as_str(), tools.plate.class.as_str()),
            ("Plate", "3")
        );
        assert_eq!(tools.plate.thickness, "12");
        // A chosen preset replaces the defaults; a missing material stays unselected.
        tools.use_preset("plate", Some("Plate_Thin"));
        assert_eq!(tools.plate.thickness, "6");
        assert_eq!(tools.plate.material, None);
        assert_eq!(tools.chosen_preset.as_deref(), Some("Plate_Thin"));
        assert_eq!(tools.presets_of("plate").len(), 2);
        assert!(tools.presets_of("beam").is_empty());
    }

    #[test]
    fn a_tool_opens_on_the_first_listed_profile_and_material_without_a_preset() {
        let choice = |digest: &str| Choice {
            digest: digest.into(),
            label: digest.into(),
            rect_mm: None,
        };
        let mut tools = Tools::default();
        let listed = Definitions {
            profiles: vec![choice("p1"), choice("p2")],
            materials: vec![choice("m1"), choice("m2")],
            ..Definitions::default()
        };
        assert_eq!(tools.apply_definitions(Ok(listed)), None);
        assert_eq!(tools.member.profile.as_deref(), Some("p1"));
        assert_eq!(tools.member.material.as_deref(), Some("m1"));
        assert_eq!(tools.plate.material.as_deref(), Some("m1"));
        // A choice the user made stays.
        tools.member.profile = Some("p2".into());
        let listed = Definitions {
            profiles: vec![choice("p1"), choice("p2")],
            materials: vec![choice("m1")],
            ..Definitions::default()
        };
        assert_eq!(tools.apply_definitions(Ok(listed)), None);
        assert_eq!(tools.member.profile.as_deref(), Some("p2"));
        // Nothing listed: nothing chosen.
        assert!(
            tools
                .apply_definitions(Ok(Definitions::default()))
                .is_none()
        );
        assert_eq!(tools.member.profile, None);
    }

    #[test]
    fn a_failed_definitions_refresh_is_reported_and_clears_stale_choices() {
        let choice = |digest: &str| Choice {
            digest: digest.into(),
            label: digest.into(),
            rect_mm: None,
        };
        let listed = Definitions {
            profiles: vec![choice("p")],
            materials: vec![choice("m")],
            ..Definitions::default()
        };
        let mut tools = Tools::default();
        tools.member.profile = Some("p".into());
        tools.member.material = Some("m".into());
        tools.plate.material = Some("gone".into());
        assert_eq!(tools.apply_definitions(Ok(listed)), None);
        assert_eq!(tools.member.profile.as_deref(), Some("p"));
        assert_eq!(tools.member.material.as_deref(), Some("m"));
        // A stale choice is dropped, and the empty field takes the first listed one.
        assert_eq!(tools.plate.material.as_deref(), Some("m"));
        let failure = ToolError {
            code: "CLI_FAILED".into(),
            message: "boom".into(),
        };
        let problem = tools.apply_definitions(Err(failure)).unwrap();
        assert_eq!(problem, "definitions: boom");
        assert!(tools.definitions.profiles.is_empty());
        assert_eq!(tools.member.profile, None);
        // A store with no revision yet simply has no definitions.
        let empty = ToolError {
            code: "NOT_FOUND".into(),
            message: "no revision".into(),
        };
        assert_eq!(tools.apply_definitions(Err(empty)), None);
    }

    #[test]
    fn commit_runs_only_what_was_previewed() {
        let mut tools = Tools {
            plate: plate(),
            ..Tools::default()
        };
        // Nothing staged: nothing to commit.
        assert!(!tools.can_commit(store()));
        assert!(tools.begin_commit(store()).is_none());
        // A form error stages nothing.
        tools.plate.width.clear();
        assert!(tools.preview(store()).is_err());
        assert!(tools.staged().is_none());
        tools.plate = plate();
        let staged = tools.preview(store()).unwrap().clone();
        assert!(tools.can_commit(store()));
        // Editing after the preview invalidates it.
        tools.plate.length = "600".into();
        assert!(!tools.can_commit(store()));
        assert!(tools.begin_commit(store()).is_none());
        tools.plate.length = "500".into();
        assert!(tools.can_commit(store()));
        // Commit takes the staged command and blocks a second commit until finished.
        assert_eq!(tools.begin_commit(store()), Some(staged));
        assert!(tools.busy());
        assert!(tools.staged().is_none());
        assert!(tools.begin_commit(store()).is_none());
        tools.finish();
        assert!(!tools.busy());
    }

    #[test]
    fn cancel_drops_the_staged_command() {
        let mut tools = Tools {
            plate: plate(),
            ..Tools::default()
        };
        tools.preview(store()).unwrap();
        tools.cancel();
        assert!(tools.staged().is_none());
        assert!(tools.begin_commit(store()).is_none());
    }
}

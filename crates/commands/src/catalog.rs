// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! The choices and presets available at one verified model revision.

use crate::definition::DefinitionRecord;
use crate::library::{LibraryEntry, Lookup};
use crate::plate::Inspection;
use beamcraft_engine::presets::ViewPreset;
use beamcraft_engine::views::ViewFilter;
use beamcraft_json::{Json, Limits};
use beamcraft_model::{digest::ContentDigest, id::ElementId};
use serde::{Deserialize, Serialize};
use session::Refusal;
use std::collections::BTreeMap;
use std::path::Path;
use steel::model::definition::SectionProperties;
use steel::model::section::SectionShape;

/// The first page of definitions used in the viewport.
pub const DEFAULT_PAGE: usize = 64;
const CATALOGUE_CHOICES: usize = 1000;

/// The plates pinning each material definition, in inspection order.
pub fn plate_material_users(inspection: &Inspection) -> BTreeMap<ContentDigest, Vec<ElementId>> {
    let mut users: BTreeMap<ContentDigest, Vec<ElementId>> = BTreeMap::new();
    for plate in &inspection.plates {
        if let Some(material) = plate.authored.material {
            users.entry(material).or_default().push(plate.authored.id);
        }
    }
    users
}

/// Profiles offered by the environment after excluding choices already in the model.
pub fn available_profiles<'a>(
    inspection: &Inspection,
    lookup: &'a Lookup,
) -> Vec<&'a LibraryEntry> {
    let defined: std::collections::BTreeSet<_> = inspection
        .definitions
        .values()
        .filter(|record| record.is_profile())
        .filter_map(DefinitionRecord::display_name)
        .collect();
    lookup
        .effective()
        .into_iter()
        .filter_map(|(_, entry)| (!defined.contains(entry.designation.as_str())).then_some(entry))
        .collect()
}

/// Identity of the head supplying the catalogue.
#[derive(Debug, Serialize, Deserialize)]
pub struct Revision {
    /// Revision UUIDv7.
    pub id: String,
    /// Manifest digest.
    pub manifest: String,
    /// Head-log sequence.
    pub sequence: u64,
}

impl From<&session::pipeline::RevisionSummary> for Revision {
    fn from(revision: &session::pipeline::RevisionSummary) -> Self {
        Self {
            id: revision.revision_id.clone(),
            manifest: revision.manifest_digest.to_string(),
            sequence: revision.sequence,
        }
    }
}

/// Section properties needed to choose and preview a profile.
#[derive(Debug, Serialize, Deserialize)]
pub struct Profile {
    /// Full model digest, or the designation of an environmental offer.
    pub identity: String,
    /// Readable name.
    pub name: String,
    /// Shape family token.
    pub family: String,
    /// Optional governing standard.
    pub standard: Option<String>,
    /// Width and height in mm.
    pub extent_mm: [f64; 2],
    /// Named parameters in mm.
    pub parameters_mm: BTreeMap<String, f64>,
    /// Declared area in square millimetres.
    pub area_mm2: Option<f64>,
    /// Declared linear mass in kg/m.
    pub mass_per_meter_kg: Option<f64>,
    /// Whether this offer comes from a project library.
    pub from_environment: bool,
}

/// Named material of the inspected revision.
#[derive(Debug, Serialize, Deserialize)]
pub struct Material {
    /// Definition digest.
    pub digest: String,
    /// Readable name.
    pub name: String,
}

/// Part defaults supplied by the environment.
#[derive(Debug, Serialize, Deserialize)]
pub struct PartPreset {
    /// Identifies the preset within its environment.
    pub id: String,
    /// Part kind.
    pub kind: String,
    /// Default part name.
    pub name: String,
    /// Default part class.
    pub class: i32,
    /// Default material name.
    pub material: Option<String>,
    /// Default profile designation.
    pub profile: Option<String>,
    /// Default plate thickness.
    pub thickness_mm: Option<f64>,
}

/// A level offered as a modelling reference.
#[derive(Debug, Serialize, Deserialize)]
pub struct Level {
    /// Level UUIDv7.
    pub id: String,
    /// Level label.
    pub name: String,
    /// Elevation in millimetres.
    pub elevation_mm: f64,
}

/// Levels offered by the verified model, in identity order.
pub fn level_choices(inspection: &Inspection) -> impl Iterator<Item = Level> {
    inspection.levels.levels().map(|(id, level)| Level {
        id: id.to_string(),
        name: level.name.clone(),
        elevation_mm: level.elevation_mm,
    })
}

/// Model definitions and environment presets pinned with one accepted snapshot.
#[derive(Debug, Serialize, Deserialize)]
pub struct Catalog {
    /// Revision the choices belong to.
    pub revision: Revision,
    /// Profiles in model order followed by environmental offers.
    pub profiles: Vec<Profile>,
    /// Materials pinned in the model.
    pub materials: Vec<Material>,
    /// Part defaults.
    pub part_presets: Vec<PartPreset>,
    /// Levels in identity order.
    pub levels: Vec<Level>,
    // Reuse the host's persistence codecs for these records in the private wire format.
    filters: Vec<Vec<u8>>,
    presets: Vec<Vec<u8>>,
}

impl Catalog {
    /// Environment view filters decoded through their native codec.
    pub fn filters(&self) -> Vec<ViewFilter> {
        self.filters
            .iter()
            .filter_map(|bytes| beamcraft_json::decode(bytes, &Limits::DEFAULT).ok())
            .filter_map(|json| beamcraft_host::views::filter_from_json(&json).ok())
            .collect()
    }

    /// Environment view presets decoded through their native codec.
    pub fn view_presets(&self) -> Vec<ViewPreset> {
        self.presets
            .iter()
            .filter_map(|bytes| beamcraft_json::decode(bytes, &Limits::DEFAULT).ok())
            .filter_map(|json| beamcraft_host::presets::preset_from_json(&json).ok())
            .collect()
    }
}

/// Builds the choices beside an already opened model revision.
pub fn catalog(store: &Path, inspection: &Inspection) -> Result<Catalog, Refusal> {
    let presets = crate::preset::load_project(store)?;
    let chain = crate::library::project_library_chain(store, None)?;
    let mut profiles = Vec::new();
    let mut materials = Vec::new();
    for (digest, record) in inspection.definitions.iter().take(DEFAULT_PAGE) {
        if let DefinitionRecord::Material {
            display_name,
            grade,
            ..
        } = record
        {
            materials.push(Material {
                digest: digest.to_string(),
                name: display_name
                    .as_ref()
                    .filter(|name| !name.is_empty())
                    .or(grade.as_ref())
                    .map_or_else(|| "material".to_owned(), Clone::clone),
            });
        } else if let Some(profile) = profile(digest.to_string(), record, false) {
            profiles.push(profile);
        }
    }
    profiles.extend(
        available_profiles(inspection, &chain.lookup)
            .into_iter()
            .filter_map(|entry| profile(entry.designation.clone(), &entry.record, true))
            .take(CATALOGUE_CHOICES),
    );
    let encode = |json: Json| {
        json.encode(&Limits::DEFAULT).map_err(|error| {
            Refusal::new(
                error.code(),
                "an environment view record exceeds its bounds",
            )
        })
    };
    Ok(Catalog {
        revision: (&inspection.revision).into(),
        profiles,
        materials,
        part_presets: presets
            .presets
            .into_iter()
            .map(|preset| PartPreset {
                id: preset.id,
                kind: preset.kind.token().to_owned(),
                name: preset.name,
                class: preset.class,
                material: preset.material,
                profile: preset.profile,
                thickness_mm: preset.thickness_mm,
            })
            .collect(),
        levels: level_choices(inspection).take(CATALOGUE_CHOICES).collect(),
        filters: presets
            .filters
            .iter()
            .map(beamcraft_host::views::filter_to_json)
            .map(encode)
            .collect::<Result<_, _>>()?,
        presets: presets
            .views
            .iter()
            .map(|preset| {
                let json = beamcraft_host::presets::preset_to_json(preset).map_err(|error| {
                    Refusal::new(error.code, "an environment view preset cannot be encoded")
                })?;
                encode(json)
            })
            .collect::<Result<_, _>>()?,
    })
}

fn profile(identity: String, record: &DefinitionRecord, from_environment: bool) -> Option<Profile> {
    let rectangle =
        |width, height| BTreeMap::from([("b".to_owned(), width), ("h".to_owned(), height)]);
    let (extent_mm, parameters_mm, section): (_, _, &SectionProperties) = match record {
        DefinitionRecord::RectangleProfile {
            width_mm,
            height_mm,
            section,
        } => (
            [*width_mm, *height_mm],
            rectangle(*width_mm, *height_mm),
            section,
        ),
        DefinitionRecord::SectionProfile { shape, section } => {
            let (width, height) = shape.extent_mm();
            let parameters = match shape {
                SectionShape::Parametric(shape) => shape
                    .family()
                    .parameters()
                    .iter()
                    .copied()
                    .zip(shape.values().iter().copied())
                    .map(|(key, value)| (key.to_owned(), value))
                    .collect(),
                SectionShape::Custom(_) => BTreeMap::new(),
            };
            ([width, height], parameters, section)
        }
        _ => return None,
    };
    let name = if from_environment {
        identity.clone()
    } else {
        section
            .display_name
            .as_ref()
            .filter(|name| !name.is_empty())
            .or(section.designation.as_ref())
            .map_or_else(|| record.kind().to_owned(), Clone::clone)
    };
    Some(Profile {
        identity,
        name,
        family: record.kind().to_owned(),
        standard: section.standard.clone().filter(|text| !text.is_empty()),
        extent_mm,
        parameters_mm,
        area_mm2: section.area_mm2,
        mass_per_meter_kg: section.mass_per_meter_kg,
        from_environment,
    })
}

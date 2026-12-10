// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Plans saved view planes from one verified revision.

use crate::assembly::{AssemblyView, assemblies_revision};
use crate::part_creation::Plane;
use crate::plate::{Inspection, inspect_revision};
use beamcraft_engine::views::{self, AxisPick, LevelChoice, PartSide, Projection};
use beamcraft_engine::work_plane::WorkPlane;
use beamcraft_host::revision::RevisionStore;
use beamcraft_model::{ErrorCode, id::ElementId};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use session::Refusal;
use std::collections::{BTreeSet, VecDeque};

#[derive(Serialize, Deserialize)]
#[serde(remote = "AxisPick")]
enum Axes {
    None,
    First,
    Last,
    All,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "PartSide")]
enum Side {
    Front,
    Back,
    Top,
    Bottom,
    End,
    Spatial,
}

/// One side of an assembly or its standard set of views.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AssemblySides {
    /// One selected side.
    One(#[serde(with = "Side")] PartSide),
    /// Front, top, end and spatial.
    Four,
}

/// A construction that resolves its plane from stored model elements.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum StoreConstruction {
    /// One level by name or identity.
    Level(String),
    /// The selected range of levels.
    Levels(#[serde(with = "Axes")] AxisPick),
    /// One or several assembly views.
    Assembly {
        /// Assembly or a part it contains.
        #[serde(with = "crate::view::identity")]
        part: ElementId,
        /// View side selection.
        sides: AssemblySides,
    },
}

impl StoreConstruction {
    /// Whether names in this construction are generated as a batch.
    pub fn is_batch(&self) -> bool {
        matches!(
            self,
            Self::Levels(_)
                | Self::Assembly {
                    sides: AssemblySides::Four,
                    ..
                }
        )
    }
}

/// One resolved view and its initial frame.
#[derive(Debug, Serialize, Deserialize)]
pub struct PlannedView {
    /// Suggested name.
    pub name: String,
    /// Verified construction plane.
    #[serde(serialize_with = "write_plane", deserialize_with = "read_plane")]
    pub plane: WorkPlane,
    /// Initial visible height, when computed from model parts.
    pub span: Option<f64>,
    /// Projection when given by the construction.
    #[serde(
        serialize_with = "write_projection",
        deserialize_with = "read_projection"
    )]
    pub projection: Option<Projection>,
}

fn write_plane<S: Serializer>(plane: &WorkPlane, writer: S) -> Result<S::Ok, S::Error> {
    Plane::from(*plane).serialize(writer)
}

fn read_plane<'de, D: Deserializer<'de>>(reader: D) -> Result<WorkPlane, D::Error> {
    Plane::deserialize(reader)?
        .admitted()
        .map_err(|error| serde::de::Error::custom(error.message))
}

fn write_projection<S: Serializer>(
    projection: &Option<Projection>,
    writer: S,
) -> Result<S::Ok, S::Error> {
    projection.map(Projection::as_str).serialize(writer)
}

fn read_projection<'de, D: Deserializer<'de>>(reader: D) -> Result<Option<Projection>, D::Error> {
    Option::<String>::deserialize(reader)?
        .as_deref()
        .map(|value| Projection::parse(value).map_err(serde::de::Error::custom))
        .transpose()
}

/// Model facts read from the same verified revision.
pub struct ViewModel {
    /// Inspected geometry, levels and grids.
    pub inspection: Inspection,
    assemblies: Vec<AssemblyView>,
}

impl ViewModel {
    /// Opens one head and reads every construction input from it.
    pub fn read(store: &RevisionStore) -> Result<Self, Refusal> {
        let revision = store.open()?;
        Ok(Self {
            inspection: inspect_revision(&revision)?,
            assemblies: assemblies_revision(&revision)?,
        })
    }

    /// Resolves a grid by its displayed name or identity.
    pub fn grid(&self, selector: &str) -> Result<&beamcraft_model::grid::Grid, Refusal> {
        Ok(beamcraft_engine::grid_query::resolve_grid(
            &self.inspection.grids,
            selector,
        )?)
    }

    fn levels(&self) -> Vec<LevelChoice> {
        self.inspection
            .levels
            .levels()
            .map(|(id, record)| LevelChoice {
                id: *id,
                name: record.name.clone(),
                elevation_mm: record.elevation_mm,
            })
            .collect()
    }

    fn assembly_parts(&self, id: ElementId) -> Result<Vec<ElementId>, Refusal> {
        let root = if self.assemblies.iter().any(|assembly| assembly.id == id) {
            id
        } else {
            self.assemblies
                .iter()
                .find(|assembly| assembly.parts.contains(&id))
                .map(|assembly| assembly.id)
                .ok_or_else(|| Refusal::new(ErrorCode::NotFound, "the element is in no assembly"))?
        };
        let main = self
            .assemblies
            .iter()
            .find(|assembly| assembly.id == root)
            .and_then(|assembly| assembly.main);
        let mut seen = BTreeSet::new();
        let mut parts = BTreeSet::new();
        let mut queue = VecDeque::from([root]);
        while let Some(next) = queue.pop_front() {
            if !seen.insert(next) {
                continue;
            }
            if seen.len() > views::MAX_GROUP_PARTS {
                return Err(Refusal::new(
                    ErrorCode::LimitExceeded,
                    "the assembly has too many members",
                ));
            }
            if let Some(assembly) = self.assemblies.iter().find(|assembly| assembly.id == next) {
                parts.extend(assembly.parts.iter().copied());
                queue.extend(
                    self.assemblies
                        .iter()
                        .filter(|assembly| assembly.parent == Some(next))
                        .map(|assembly| assembly.id),
                );
            }
        }
        let mut ordered: Vec<ElementId> = main
            .into_iter()
            .filter(|part| parts.contains(part))
            .collect();
        ordered.extend(parts.into_iter().filter(|part| Some(*part) != main));
        Ok(ordered)
    }

    /// Plans the shared level and assembly constructions for either front end.
    pub fn plan(
        &self,
        name: &str,
        construction: &StoreConstruction,
    ) -> Result<Vec<PlannedView>, Refusal> {
        let level = |name: String, level: &LevelChoice| -> Result<PlannedView, Refusal> {
            Ok(PlannedView {
                name,
                plane: views::level_plane(level)?,
                span: None,
                projection: None,
            })
        };
        match construction {
            StoreConstruction::Level(selector) => {
                let levels = self.levels();
                Ok(vec![level(
                    name.to_owned(),
                    views::find_level(&levels, selector)?,
                )?])
            }
            StoreConstruction::Levels(pick) => views::level_batch(&self.levels(), *pick)
                .into_iter()
                .map(|record| level(join(name, &record.name), record))
                .collect(),
            StoreConstruction::Assembly { part, sides } => {
                let parts = self.assembly_parts(*part)?;
                let (choices, batch) = match *sides {
                    AssemblySides::One(side) => (vec![side], false),
                    AssemblySides::Four => (PartSide::FOUR.to_vec(), true),
                };
                choices
                    .into_iter()
                    .map(|side| {
                        let (plane, span) =
                            views::group_plane(&self.inspection.snapshot, &parts, side)?;
                        Ok(PlannedView {
                            name: if batch {
                                join(name, side.as_str())
                            } else {
                                name.to_owned()
                            },
                            plane,
                            span: Some(span),
                            projection: Some(if side == PartSide::Spatial {
                                Projection::Perspective
                            } else {
                                Projection::Orthographic
                            }),
                        })
                    })
                    .collect()
            }
        }
    }
}

/// Joins a supplied naming prefix with a view's label.
pub fn join(prefix: &str, label: &str) -> String {
    let prefix = prefix.trim();
    if prefix.is_empty() {
        label.to_owned()
    } else {
        format!("{prefix} {label}")
    }
}

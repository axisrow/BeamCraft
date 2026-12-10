// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Project creation with settings, environment templates and the recent-project list.

use super::{
    ProjectContext, ProjectEnvironmentChoice, ProjectLayout, create_project,
    create_project_in_place, create_project_scoped, create_project_unique, install_environment,
};
use crate::definition::{DefineRequest, DefinitionRecord, define};
use crate::grid::{GridContext, create_grid, input};
use crate::level::{LevelContext, create_level};
use crate::template::{TemplateEntry, TemplateGrid};
use beamcraft_host::ids::IdSource;
use beamcraft_host::revision::{NoFault, RevisionStore};
use beamcraft_host::storage::BlobStore;
use beamcraft_model::ErrorCode;
use beamcraft_model::command::CreateLevel;
use beamcraft_model::grid::{CreateGrid, Grid, GridFamily, GridLabelOrder, RegularGridFamily};
use beamcraft_model::id::{ElementId, OpId, RevisionId, Uuid7};
use session::Refusal;
use session::environment::{environment_folders, find_environment, read_environment_file};
use session::pipeline::host_uuid;
use session::project::ProjectInfo;
use session::settings::{Settings, default_dir};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Where the project's folder is reserved.
pub enum Location<'a> {
    /// A child of an existing directory, with optional automatic name disambiguation.
    Named {
        /// Parent of the new project.
        parent: &'a Path,
        /// Requested folder and model name.
        name: &'a str,
        /// Whether a numbered suffix is allowed.
        unique: bool,
    },
    /// Initialize the given empty directory itself.
    InPlace(&'a Path),
}

/// How the model's environment was selected.
#[derive(Clone, Copy)]
pub enum EnvironmentSource {
    /// Explicit choice by the caller.
    Option,
    /// The active environment in the user's settings.
    Settings,
}

impl EnvironmentSource {
    /// Token of the public CLI contract.
    pub const fn token(self) -> &'static str {
        match self {
            Self::Option => "option",
            Self::Settings => "settings",
        }
    }

    fn missing(self) -> Refusal {
        Refusal::new(
            ErrorCode::NotFound,
            match self {
                Self::Option => "the environment is not among the built-in or user environments",
                Self::Settings => {
                    "the active environment of the settings is not among the built-in or user environments"
                }
            },
        )
    }
}

struct Environment {
    id: String,
    file: PathBuf,
    choice: ProjectEnvironmentChoice,
    source: EnvironmentSource,
}

/// Resolved settings for a new model, checked before reserving its directory.
pub struct Setup {
    /// Author recorded by the operation.
    pub actor: Uuid7,
    config_dir: Option<PathBuf>,
    environment: Option<Environment>,
}

/// What the chosen environment added to the project's initial revisions.
pub struct Seeded {
    /// The selected environment id.
    pub environment: String,
    /// Where it was selected.
    pub source: EnvironmentSource,
    /// Material definitions added.
    pub materials: u64,
    /// Grids added.
    pub grids: u64,
    /// Levels added.
    pub levels: u64,
}

/// The new project and the result of optional seeding and recent-list recording.
pub struct Created {
    /// Published model location and head.
    pub info: ProjectInfo,
    /// Whether the project was recorded in the user's recent list.
    pub recent_recorded: bool,
    /// Seeded content when an environment was chosen.
    pub seeded: Option<Seeded>,
}

/// Generates a new operation or model identity with the common creation refusal.
pub fn fresh_id() -> Result<Uuid7, Refusal> {
    IdSource::system().next_id().map_err(|_| {
        Refusal::new(
            ErrorCode::BackendUnavailable,
            "no identity could be generated",
        )
    })
}

impl Setup {
    /// Resolves the author and environment, reading settings only when they supply a value.
    pub fn resolve(
        config_dir: Option<&Path>,
        actor: Option<Uuid7>,
        environment: Option<&str>,
        sectioned: bool,
    ) -> Result<Self, Refusal> {
        let dir = config_dir.map(Path::to_path_buf).or_else(default_dir);
        let settings = if actor.is_none() || (!sectioned && environment.is_none()) {
            let path = dir.as_deref().ok_or_else(|| {
                Refusal::new(
                    ErrorCode::NotFound,
                    "no configuration directory is known; name one with --config-dir",
                )
            })?;
            Some(Settings::load(path).map_err(|error| Refusal::new(error.code, error.message))?)
        } else {
            None
        };
        let actor = match actor.or_else(|| settings.as_ref()?.profile.as_ref().map(|p| p.actor)) {
            Some(actor) => actor,
            None => fresh_id()?,
        };
        let environment = if sectioned {
            None
        } else {
            let selected = environment
                .map(|id| (id, EnvironmentSource::Option))
                .or_else(|| {
                    settings
                        .as_ref()?
                        .environment
                        .as_deref()
                        .map(|id| (id, EnvironmentSource::Settings))
                });
            selected
                .map(|(id, source)| {
                    let (folders, _) = environment_folders(config_dir);
                    let file = find_environment(&folders, id).ok_or_else(|| source.missing())?;
                    let info = read_environment_file(&file)?;
                    Ok::<_, Refusal>(Environment {
                        id: id.to_owned(),
                        file,
                        source,
                        choice: ProjectEnvironmentChoice {
                            id: info.id,
                            version: info.version,
                        },
                    })
                })
                .transpose()?
        };
        Ok(Self {
            actor,
            config_dir: dir,
            environment,
        })
    }

    /// Creates the project, seeds its environment and records it as recently opened.
    pub fn create(
        &self,
        location: Location<'_>,
        layout: Option<&ProjectLayout>,
        context: &ProjectContext,
    ) -> Result<Created, Refusal> {
        let choice = self
            .environment
            .as_ref()
            .map(|environment| &environment.choice);
        let prepare = |path: &Path| {
            self.environment
                .as_ref()
                .map(|env| seed(path, env, context))
                .transpose()
        };
        let (info, seeded) = match location {
            Location::Named {
                parent,
                name,
                unique,
            } => {
                let info = match layout {
                    Some(layout) => {
                        create_project_scoped(parent, name, unique, layout, context, &mut NoFault)
                    }
                    None if unique => {
                        create_project_unique(parent, name, choice, context, &mut NoFault)
                    }
                    None => create_project(parent, name, choice, context, &mut NoFault),
                }?;
                match prepare(&info.path) {
                    Ok(seeded) => (info, seeded),
                    Err(error) => {
                        // This call reserved the named directory and owns its contents.
                        let _ = std::fs::remove_dir_all(&info.path);
                        return Err(error);
                    }
                }
            }
            Location::InPlace(path) => {
                create_project_in_place(path, layout, context, &mut NoFault, choice, prepare)?
            }
        };
        let recent_recorded = self.config_dir.as_ref().is_some_and(|dir| {
            Settings::update(dir, |settings| {
                let now = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |duration| {
                        u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
                    });
                settings.touch_recent(info.path.clone(), now)?;
                Ok(true)
            })
            .is_ok()
        });
        Ok(Created {
            info,
            recent_recorded,
            seeded,
        })
    }
}

fn seed(dir: &Path, env: &Environment, context: &ProjectContext) -> Result<Seeded, Refusal> {
    install_environment(dir, &env.file)?;
    let blobs = BlobStore::new(dir)
        .map_err(|error| Refusal::new(error.code(), "store root is not usable"))?;
    let store = RevisionStore::new(blobs);
    let actor = host_uuid(&context.actor.to_string())?;
    let mut seeded = Seeded {
        environment: env.id.clone(),
        source: env.source,
        materials: 0,
        grids: 0,
        levels: 0,
    };
    // A density of zero gives the auxiliary material a known zero mass.
    for (name, density) in [("Steel_Undefined", 0.0), ("Steel", 7850.0)] {
        define(
            &store,
            &DefineRequest {
                revision_id: RevisionId::from_uuid(fresh_id()?),
                op_id: OpId::from_uuid(fresh_id()?),
                actor: actor.clone(),
                project: context.project,
                workspace: context.workspace,
                definition: DefinitionRecord::Material {
                    density_kg_m3: Some(density),
                    grade: None,
                    standard: None,
                    display_name: None,
                }
                .named(Some(name)),
            },
            &mut NoFault,
        )?;
        seeded.materials += 1;
    }
    for entry in crate::template::load_environment(&env.file)?.entries {
        let command_context = || -> Result<LevelContext, Refusal> {
            Ok(LevelContext {
                op_id: OpId::from_uuid(fresh_id()?),
                revision_id: RevisionId::from_uuid(fresh_id()?),
                actor: actor.clone(),
                project: context.project,
                workspace: context.workspace,
            })
        };
        match entry {
            TemplateEntry::Level { name, elevation_mm } => {
                create_level(
                    &store,
                    &command_context()?,
                    &CreateLevel {
                        new_id: ElementId::from_uuid(fresh_id()?),
                        name,
                        elevation_mm,
                    },
                    &mut NoFault,
                )?;
                seeded.levels += 1;
            }
            TemplateEntry::Grid(grid) => {
                let grid = template_grid(grid)?;
                let grid_context: GridContext = command_context()?;
                create_grid(&store, &grid_context, &CreateGrid { grid }, &mut NoFault)?;
                seeded.grids += 1;
            }
        }
    }
    Ok(seeded)
}

fn template_grid(template: TemplateGrid) -> Result<Grid, Refusal> {
    let id = ElementId::from_uuid(fresh_id()?);
    let orientation_zw = input::orientation(template.rotation_deg.unwrap_or(0.0))?;
    let translation_mm = input::parse_pair(template.origin.as_deref().unwrap_or("0,0"))?;
    let family = |expression: Option<&str>, labels: Option<&str>, scheme| {
        let Some(expression) = expression else {
            if labels.is_some() {
                return Err(Refusal::invalid("family options require an expression"));
            }
            return Ok(GridFamily::Drawn(Vec::new()));
        };
        let (expression, positions_mm) = input::spacing(expression)?;
        let count = positions_mm.len();
        let labels = input::labels(
            labels.map_or(
                input::Labels::Generated {
                    scheme,
                    start: None,
                    step: None,
                    order: GridLabelOrder::Ascending,
                },
                input::Labels::Explicit,
            ),
            count,
        )?;
        let axis_ids = (0..count)
            .map(|_| fresh_id().map(ElementId::from_uuid))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(GridFamily::Regular(RegularGridFamily {
            expression,
            positions_mm,
            labels,
            axis_ids,
            span_mm: [0.0; 2],
        }))
    };
    let mut grid = Grid {
        id,
        name: template.name,
        translation_mm,
        orientation_zw,
        u: family(
            template.u_expression.as_deref(),
            template.u_labels.as_deref(),
            "numeric",
        )?,
        v: family(
            template.v_expression.as_deref(),
            template.v_labels.as_deref(),
            "alpha",
        )?,
    };
    if let GridFamily::Regular(u) = &mut grid.u {
        u.span_mm = input::default_span(&grid.v);
    }
    if let GridFamily::Regular(v) = &mut grid.v {
        v.span_mm = input::default_span(&grid.u);
    }
    Ok(grid)
}

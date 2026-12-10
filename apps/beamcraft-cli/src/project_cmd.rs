// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Start commands: `create-project` and `list-project`. They call `session::settings` and
//! `beamcraft_commands::project` and print one JSON object with the same error shape and exit codes as
//! the plate commands.
//!
//! The settings live in the user's configuration directory unless `--config-dir` names another.
//! `create-project` takes its author from the settings profile unless `--actor-id` names one, and
//! seeds the environment the settings name as the active one unless `--environment` names one;
//! the reply's `seeded.environment_source` tells which of the two chose. A damaged settings file
//! refuses a creation that needs it (a creation that names both its actor and its environment
//! never reads the settings), and the new project is recorded as recently opened even when that
//! record cannot be written (`recent_recorded` is then false).

use crate::plate_cmd::revision_json;
use beamcraft_commands::project::creation::{Location, Setup, fresh_id};
use beamcraft_commands::project::{ProjectContext, ProjectLayout};
use beamcraft_json::Json;
use beamcraft_model::error::ErrorCode;
use beamcraft_model::id::{OpId, ProjectId, RevisionId, Uuid7, WorkspaceId};
use session::Refusal;
use session::pipeline::summarize;
use session::project::{ProjectInfo, ProjectState, list_projects};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::Path;

type Run<T> = Result<T, Refusal>;

const fn invalid(message: &'static str) -> Refusal {
    Refusal {
        rule_id: None,
        code: ErrorCode::InvalidArgument,
        message,
    }
}

/// Runs one start command and returns the JSON result and the process exit code.
pub fn execute(args: &[OsString]) -> (Json, u8) {
    crate::report::report(run(args))
}

fn run(args: &[OsString]) -> Run<Json> {
    let args: Vec<&str> = args
        .iter()
        .map(|a| {
            a.to_str()
                .filter(|s| s.len() <= 4096)
                .ok_or_else(|| invalid("argument is not bounded UTF-8"))
        })
        .collect::<Run<_>>()?;
    let (command, tail) = args
        .split_first()
        .ok_or_else(|| invalid("missing command"))?;
    let own: &[&str] = match *command {
        "create-project" => &[
            "--config-dir",
            "--parent",
            "--name",
            "--unique-name",
            "--environment",
            "--code",
            "--sections",
            "--op-id",
            "--revision-id",
            "--actor-id",
            "--project-id",
            "--workspace-id",
        ],
        "list-project" => &["--dir"],
        _ => return Err(invalid("unknown command")),
    };
    if tail.len() > 32 {
        return Err(invalid("options are KEY VALUE pairs"));
    }
    let mut options = BTreeMap::new();
    let mut here = false;
    let mut tail = tail.iter().copied();
    while let Some(key) = tail.next() {
        if *command == "create-project" && key == "--here" && !here {
            here = true;
            continue;
        }
        if !own.contains(&key) || options.contains_key(key) {
            return Err(invalid("unknown or repeated option"));
        }
        let value = tail
            .next()
            .ok_or_else(|| invalid("options are KEY VALUE pairs"))?;
        options.insert(key, value);
    }
    let given = |key: &str| options.get(key).copied();
    match *command {
        "create-project" => {
            let named_folder = if here {
                if ["--parent", "--name", "--unique-name"]
                    .iter()
                    .any(|key| given(key).is_some())
                {
                    return Err(invalid(
                        "--here cannot be combined with --parent, --name or --unique-name",
                    ));
                }
                None
            } else {
                let parent = given("--parent").ok_or_else(|| invalid("--parent is required"))?;
                let name = given("--name").ok_or_else(|| invalid("--name is required"))?;
                Some((Path::new(parent), name))
            };
            let sectioned = given("--code").is_some() || given("--sections").is_some();
            let setup = Setup::resolve(
                given("--config-dir").map(Path::new),
                given("--actor-id")
                    .map(|text| Uuid7::parse(text).map_err(crate::plate_cmd::context_id_error))
                    .transpose()?,
                given("--environment"),
                sectioned,
            )?;
            let actor = setup.actor;
            let context = ProjectContext {
                op_id: match given("--op-id") {
                    Some(text) => OpId::parse(text).map_err(crate::plate_cmd::context_id_error)?,
                    None => OpId::from_uuid(fresh_id()?),
                },
                revision_id: match given("--revision-id") {
                    Some(text) => {
                        RevisionId::parse(text).map_err(crate::plate_cmd::context_id_error)?
                    }
                    None => RevisionId::from_uuid(fresh_id()?),
                },
                actor,
                project: match given("--project-id") {
                    Some(text) => {
                        ProjectId::parse(text).map_err(crate::plate_cmd::context_id_error)?
                    }
                    None => ProjectId::from_uuid(fresh_id()?),
                },
                workspace: match given("--workspace-id") {
                    Some(text) => {
                        WorkspaceId::parse(text).map_err(crate::plate_cmd::context_id_error)?
                    }
                    None => WorkspaceId::from_uuid(fresh_id()?),
                },
            };
            let unique = given("--unique-name")
                .map(boolean)
                .transpose()?
                .unwrap_or(false);
            // U19: a sectioned project names its code and its section/zone scopes; both
            // options go together, and environment seeding (shared definitions) is refused.
            let layout = match (given("--code"), given("--sections")) {
                (None, None) => None,
                (Some(code), Some(sections)) => {
                    if given("--environment").is_some() {
                        return Err(invalid(
                            "--environment is not available for sectioned projects yet",
                        ));
                    }
                    Some(ProjectLayout::parse(
                        code,
                        &sections.split(',').collect::<Vec<_>>(),
                    )?)
                }
                _ => {
                    return Err(invalid(
                        "--code and --sections name a sectioned project together",
                    ));
                }
            };
            let current;
            let location = if let Some((parent, name)) = named_folder {
                Location::Named {
                    parent,
                    name,
                    unique,
                }
            } else {
                current = std::env::current_dir()
                    .map_err(|_| invalid("the current directory is not usable"))?;
                Location::InPlace(&current)
            };
            let created = setup.create(location, layout.as_ref(), &context)?;
            let mut reply = Json::object([
                ("outcome", Json::text("project_created")),
                ("actor_id", Json::text(actor.to_string())),
                ("project", project_json(&created.info)?),
                ("recent_recorded", Json::Bool(created.recent_recorded)),
            ]);
            if let (Some(seeded), Json::Object(fields)) = (created.seeded, &mut reply) {
                fields.insert(
                    "seeded".into(),
                    Json::object([
                        ("environment", Json::text(seeded.environment)),
                        ("environment_source", Json::text(seeded.source.token())),
                        ("materials", Json::uint(seeded.materials)),
                        ("grids", Json::uint(seeded.grids)),
                        ("levels", Json::uint(seeded.levels)),
                    ]),
                );
            }
            Ok(reply)
        }
        "list-project" => {
            let dir = given("--dir").ok_or_else(|| invalid("--dir is required"))?;
            let (projects, truncated) = list_projects(Path::new(dir))?;
            Ok(Json::object([
                ("outcome", Json::text("projects")),
                (
                    "dir",
                    path_json(&std::path::absolute(dir).map_err(|_| invalid("--dir"))?)?,
                ),
                ("truncated", Json::Bool(truncated)),
                (
                    "projects",
                    Json::Array(projects.iter().map(project_json).collect::<Run<_>>()?),
                ),
            ]))
        }
        _ => Err(invalid("unknown command")),
    }
}

fn boolean(text: &str) -> Run<bool> {
    match text {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(invalid("a flag is true or false")),
    }
}

fn path_json(path: &Path) -> Run<Json> {
    path.to_str()
        .map(Json::text)
        .ok_or_else(|| invalid("a path is not UTF-8"))
}

fn project_json(info: &ProjectInfo) -> Run<Json> {
    let (state, project_id, created, modified, revision) = match &info.state {
        ProjectState::Ready {
            project_id,
            created_ms,
            modified_ms,
            head,
        } => (
            Json::text("ready"),
            Json::text(project_id.clone()),
            Json::uint(*created_ms),
            Json::uint(*modified_ms),
            revision_json(&summarize(head)),
        ),
        ProjectState::Empty => (
            Json::text("empty"),
            Json::Null,
            Json::Null,
            Json::Null,
            Json::Null,
        ),
        ProjectState::Missing => (
            Json::text("missing"),
            Json::Null,
            Json::Null,
            Json::Null,
            Json::Null,
        ),
        ProjectState::Unreadable(code) => (
            Json::object([("unreadable", Json::text(code.as_str()))]),
            Json::Null,
            Json::Null,
            Json::Null,
            Json::Null,
        ),
    };
    Ok(Json::object([
        ("name", Json::text(info.name.clone())),
        ("path", path_json(&info.path)?),
        ("state", state),
        ("project_id", project_id),
        ("created_ms", created),
        ("modified_ms", modified),
        ("revision", revision),
    ]))
}

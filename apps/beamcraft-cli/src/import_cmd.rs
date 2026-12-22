// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! The `import-ifc` command (issue #857, slice 1): one received steel IFC file becomes
//! native members of an editable project, or a typed refusal. The command takes exactly one
//! destination: an existing store (`--store`), or a new project created beside the source
//! (`--parent` with `--name`; the folder is created like `create-project` creates it, and a
//! refused import leaves that empty project in place, with the first revision the project
//! creation committed). The catalogue the designations answer to is named like
//! `create-member` names it (`--library` or `--environment`, with an optional
//! `--user-library`), so an import is never answered from a hidden global.

use crate::plate_cmd::{Run, context_id_error, revision_json};
use crate::report::report;
use beamcraft_commands::ifc_import::{ImportOutcome, ImportRequest};
use beamcraft_host::ids::IdSource;
use beamcraft_host::revision::{NoFault, RevisionStore};
use beamcraft_host::storage::BlobStore;
use beamcraft_ifc::read::MAX_INPUT_BYTES;
use beamcraft_json::Json;
use beamcraft_model::id::{OpId, ProjectId, RevisionId, WorkspaceId};
use session::Refusal;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::PathBuf;

const IMPORT_OPTIONS: &[&str] = &[
    "--source",
    "--store",
    "--parent",
    "--name",
    "--library",
    "--environment",
    "--user-library",
    "--config-dir",
    "--op-id",
    "--revision-id",
    "--actor-id",
    "--project-id",
    "--workspace-id",
];

/// The largest source the import reads: the same ceiling the reader enforces again inside.
const SOURCE_CAP: usize = MAX_INPUT_BYTES as usize;

/// Runs one `import-ifc` command and returns the JSON result and the process exit code.
pub fn execute(args: &[OsString]) -> (Json, u8) {
    report(run(args))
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
    if *command != "import-ifc" {
        return Err(invalid("missing command"));
    }
    if !tail.len().is_multiple_of(2) {
        return Err(invalid("options are KEY VALUE pairs"));
    }
    let mut options = BTreeMap::new();
    for pair in tail.as_chunks::<2>().0 {
        let [key, value] = pair;
        if !IMPORT_OPTIONS.contains(key) || options.insert(*key, *value).is_some() {
            return Err(invalid("unknown or repeated option"));
        }
    }
    let given = |key: &str| options.get(key).copied();
    let source = given("--source").ok_or_else(|| invalid("--source is required"))?;
    let bytes =
        beamcraft_commands::source_file::read_file(source, SOURCE_CAP).map_err(|code| Refusal {
            rule_id: None,
            code,
            message: "the source file is not readable",
        })?;
    // The identity source produces the model's UUIDv7; the actor id is the host's
    // context identity, parsed from the same fresh UUID.
    let mut source_ids = IdSource::system();
    let mut next = || -> Result<beamcraft_model::id::Uuid7, Refusal> {
        source_ids.next_id().map_err(|_| Refusal {
            rule_id: None,
            code: beamcraft_model::ErrorCode::BackendUnavailable,
            message: "no identity could be generated",
        })
    };
    let actor_of = |uuid: beamcraft_model::id::Uuid7| -> Run<beamcraft_host::revision::Uuid7> {
        beamcraft_host::revision::Uuid7::parse(&uuid.to_string()).map_err(Refusal::from)
    };
    let op_id = match given("--op-id") {
        Some(text) => OpId::parse(text).map_err(context_id_error)?,
        None => OpId::from_uuid(next()?),
    };
    let revision_id = match given("--revision-id") {
        Some(text) => RevisionId::parse(text).map_err(context_id_error)?,
        None => RevisionId::from_uuid(next()?),
    };
    let actor = match given("--actor-id") {
        Some(text) => beamcraft_host::revision::Uuid7::parse(text).map_err(Refusal::from)?,
        None => actor_of(next()?)?,
    };
    let project = match given("--project-id") {
        Some(text) => ProjectId::parse(text).map_err(context_id_error)?,
        None => ProjectId::from_uuid(next()?),
    };
    let workspace = match given("--workspace-id") {
        Some(text) => WorkspaceId::parse(text).map_err(context_id_error)?,
        None => WorkspaceId::from_uuid(next()?),
    };
    let request = ImportRequest {
        op_id,
        revision_id,
        actor,
        project,
        workspace,
        library: given("--library").map(str::to_owned),
        environment: given("--environment").map(str::to_owned),
        user_library: given("--user-library").map(str::to_owned),
        config_dir: given("--config-dir").map(PathBuf::from),
    };
    let hook = &mut NoFault;
    let outcome = match (given("--store"), given("--parent"), given("--name")) {
        (Some(root), None, None) => {
            let store = open_store(root)?;
            beamcraft_commands::ifc_import::import_ifc(&store, &bytes, &request, hook)?
        }
        (None, Some(parent), Some(name)) => {
            // The project creation spends its own fresh identities: the request's operation
            // is the import, not the empty first revision the folder starts with. A folder
            // that already holds a store is opened, not re-created: a retried import with
            // the same --op-id must reach its replay, and a refused import leaves the
            // empty project it created in place.
            let dir = std::path::Path::new(parent).join(name);
            if !dir.exists() {
                let context = beamcraft_commands::project::ProjectContext {
                    op_id: OpId::from_uuid(next()?),
                    revision_id: RevisionId::from_uuid(next()?),
                    actor: next()?,
                    project: ProjectId::from_uuid(next()?),
                    workspace: WorkspaceId::from_uuid(next()?),
                };
                beamcraft_commands::project::create_project(
                    std::path::Path::new(parent),
                    name,
                    None,
                    &context,
                    hook,
                )?;
            } else if !beamcraft_commands::project::is_store(&dir) {
                return Err(Refusal {
                    rule_id: None,
                    code: beamcraft_model::ErrorCode::DuplicateId,
                    message: "a file or folder of that name already exists",
                });
            }
            let store = open_store(
                dir.to_str()
                    .ok_or_else(|| invalid("the project path is not readable UTF-8"))?,
            )?;
            beamcraft_commands::ifc_import::import_ifc(&store, &bytes, &request, hook)?
        }
        _ => {
            return Err(invalid(
                "give --store, or --parent with --name for a new project, not both",
            ));
        }
    };
    reply(outcome)
}

fn open_store(root: &str) -> Run<RevisionStore> {
    let blobs = BlobStore::new(root).map_err(|e| Refusal {
        rule_id: None,
        code: e.code(),
        message: "store root is not usable",
    })?;
    Ok(RevisionStore::new(blobs))
}

fn invalid(message: &'static str) -> Refusal {
    Refusal {
        rule_id: None,
        code: beamcraft_model::ErrorCode::InvalidArgument,
        message,
    }
}

/// The reply of one import: the source facts, the counts, the capped losses, the capped
/// member list and the revision, in the shared envelope shape.
fn reply(outcome: ImportOutcome) -> Run<Json> {
    let losses = outcome
        .losses
        .iter()
        .map(|loss| {
            Json::object([
                ("code", Json::text(loss.code)),
                ("detail", Json::text(loss.detail.clone())),
            ])
        })
        .collect::<Vec<_>>();
    let members = outcome
        .members
        .iter()
        .map(member_json)
        .collect::<Run<Vec<_>>>()?;
    Ok(Json::object([
        (
            "outcome",
            Json::text(if outcome.replayed {
                "ifc_import_replayed"
            } else {
                "ifc_imported"
            }),
        ),
        (
            "source",
            Json::object([
                ("digest", Json::text(outcome.digest.to_string())),
                ("bytes", Json::uint(outcome.bytes)),
                (
                    "schema",
                    outcome
                        .schema
                        .as_ref()
                        .map_or(Json::Null, |s| Json::text(s.clone())),
                ),
                (
                    "entities",
                    Json::Object(
                        outcome
                            .entity_names
                            .iter()
                            .map(|(name, count)| (name.clone(), Json::uint(*count)))
                            .collect(),
                    ),
                ),
            ]),
        ),
        (
            "counts",
            Json::object([
                ("products", Json::uint(outcome.products)),
                ("imported", Json::uint(outcome.imported as u64)),
                ("beams", Json::uint(outcome.beams as u64)),
                ("columns", Json::uint(outcome.columns as u64)),
                ("skipped", Json::uint(outcome.skipped as u64)),
                (
                    "profiles_published",
                    Json::uint(outcome.profiles_published as u64),
                ),
                (
                    "profiles_reused",
                    Json::uint(outcome.profiles_reused as u64),
                ),
            ]),
        ),
        ("losses", Json::Array(losses)),
        ("losses_truncated", Json::Bool(outcome.losses_truncated)),
        ("members", Json::Array(members)),
        ("members_truncated", Json::Bool(outcome.members_truncated)),
        ("revision", revision_json(&outcome.revision)),
    ]))
}

/// One member of the reply: its identity, its section facts and its world axis.
fn member_json(member: &beamcraft_commands::ifc_import::ImportedMember) -> Run<Json> {
    let axis = member
        .axis_world_mm
        .iter()
        .map(|point| crate::plate_cmd::triple(*point))
        .collect::<Run<Vec<_>>>()?;
    Ok(Json::object([
        ("id", Json::text(member.id.to_string())),
        ("name", Json::text(member.name.clone())),
        ("kind", Json::text(member.kind)),
        (
            "designation",
            member
                .designation
                .as_ref()
                .map_or(Json::Null, |d| Json::text(d.clone())),
        ),
        ("profile", Json::text(member.profile.to_string())),
        (
            "profile_from_catalogue",
            Json::Bool(member.profile_from_catalogue),
        ),
        ("axis_world_mm", Json::Array(axis)),
    ]))
}

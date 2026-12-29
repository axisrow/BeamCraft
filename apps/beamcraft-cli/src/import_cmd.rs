// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! The `import-ifc` command (fork issue axisrow/BeamCraft#857, slice 1): one received steel IFC file becomes
//! native members of an editable project, or a typed refusal. The command takes exactly one
//! destination: an existing store (`--store`), or a new project created beside the source
//! (`--parent` with `--name`; the folder is created like `create-project` creates it, and a
//! refused import leaves that empty project in place, with the first revision the project
//! creation committed). The catalogue the designations answer to is named like
//! `create-member` names it (`--library` or `--environment`, with an optional
//! `--user-library`), so an import is never answered from a hidden global.
//!
//! `import-elements` (issue #854, slice 3) takes one JSON document of plates, holes, bolt groups
//! and welds with `--file` and lands it in the store named by `--store` as one revision: the
//! bulk path of the batch authoring. Its reply says what became of every entry; a document
//! whose every entry was refused is a rejection whose `diagnostics` carry that report.

use crate::plate_cmd::{Run, context_id_error, revision_json};
use crate::report::{report, report_with};
use beamcraft_commands::ifc_import::{ImportOutcome, ImportRequest};
use beamcraft_commands::import_elements::{
    self, EntryReport, ImportOutcome as ElementsOutcome, ImportRequest as ElementsRequest,
};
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

/// The options `import-elements` takes, apart from the control options of the seam.
const ELEMENTS_OPTIONS: &[&str] = &[
    "--file",
    "--store",
    "--op-id",
    "--revision-id",
    "--actor-id",
    "--project-id",
    "--workspace-id",
];

/// Runs one `import-ifc` or `import-elements` command and returns the JSON result and the
/// process exit code.
pub fn execute(args: &[OsString]) -> (Json, u8) {
    if args.first().and_then(|arg| arg.to_str()) == Some("import-elements") {
        return match run_elements(args) {
            Ok(Answer::Imported(reply)) => (reply, 0),
            // Nothing was written and the report names why: a rejection whose diagnostics carry
            // the report, as an ambiguous name's diagnostics carry its candidates.
            Ok(Answer::Refused(entries)) => report_with(Err(all_refused()), entries),
            Err(refusal) => report(Err(refusal)),
        };
    }
    report(run(args))
}

/// What one `import-elements` run answered: a revision, or a document whose every entry was
/// refused (its report; nothing was written).
enum Answer {
    Imported(Json),
    Refused(Vec<Json>),
}

fn all_refused() -> Refusal {
    Refusal {
        rule_id: None,
        code: beamcraft_model::ErrorCode::InvalidArgument,
        message: "every entry of the document was refused; nothing was written",
    }
}

fn run_elements(args: &[OsString]) -> Run<Answer> {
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
    if *command != "import-elements" {
        return Err(invalid("missing command"));
    }
    if !tail.len().is_multiple_of(2) {
        return Err(invalid("options are KEY VALUE pairs"));
    }
    let mut options = BTreeMap::new();
    for pair in tail.as_chunks::<2>().0 {
        let [key, value] = pair;
        if !ELEMENTS_OPTIONS.contains(key) || options.insert(*key, *value).is_some() {
            return Err(invalid("unknown or repeated option"));
        }
    }
    let given = |key: &str| options.get(key).copied();
    let file = given("--file").ok_or_else(|| invalid("--file is required"))?;
    let root = given("--store").ok_or_else(|| invalid("--store is required"))?;
    let bytes =
        beamcraft_commands::source_file::read_file(file, import_elements::MAX_DOCUMENT_BYTES)
            .map_err(|code| Refusal {
                rule_id: None,
                code,
                message: "the document file is not readable",
            })?;
    let mut next = fresh_source();
    let (op_id, revision_id, actor, project, workspace) = identities(&options, &mut next)?;
    let store = open_store(root)?;
    let outcome = import_elements::import_elements(
        &store,
        &bytes,
        &ElementsRequest {
            op_id,
            revision_id,
            actor,
            project,
            workspace,
        },
        &mut NoFault,
    )?;
    match &outcome.revision {
        Some(_) => Ok(Answer::Imported(elements_reply(outcome))),
        None => Ok(Answer::Refused(refused_entries(&outcome))),
    }
}

/// The reply of one import: the source facts, the counts, the per-entry report (skipped
/// entries first) and the revision.
fn elements_reply(outcome: ElementsOutcome) -> Json {
    let count = |value: usize| Json::uint(u64::try_from(value).unwrap_or(u64::MAX));
    let skipped = outcome.entries.saturating_sub(outcome.authored);
    Json::object([
        (
            "outcome",
            Json::text(if outcome.replayed {
                "elements_import_replayed"
            } else {
                "elements_imported"
            }),
        ),
        (
            "source",
            Json::object([
                ("digest", Json::text(outcome.digest.to_string())),
                ("bytes", Json::uint(outcome.bytes)),
            ]),
        ),
        (
            "counts",
            Json::object([
                ("entries", count(outcome.entries)),
                ("authored", count(outcome.authored)),
                ("skipped", count(skipped)),
                ("plates", count(outcome.plates)),
                ("holes", count(outcome.holes)),
                ("bolt_groups", count(outcome.bolt_groups)),
                ("welds", count(outcome.welds)),
            ]),
        ),
        (
            "entries",
            Json::Array(outcome.report.iter().map(entry_json).collect()),
        ),
        ("entries_truncated", Json::Bool(outcome.report_truncated)),
        (
            "revision",
            outcome.revision.as_ref().map_or(Json::Null, revision_json),
        ),
    ])
}

fn refused_entries(outcome: &ElementsOutcome) -> Vec<Json> {
    outcome
        .report
        .iter()
        .filter(|entry| entry.refusal.is_some())
        .map(entry_json)
        .collect()
}

/// One entry of the report: its position, kind, identity, whether it is in the revision, and
/// why not when it is not.
fn entry_json(entry: &EntryReport) -> Json {
    let mut fields = vec![
        (
            "index",
            Json::uint(u64::try_from(entry.index).unwrap_or(u64::MAX)),
        ),
        ("kind", Json::text(entry.kind)),
        (
            "id",
            entry.id.map_or(Json::Null, |id| Json::text(id.to_string())),
        ),
        ("authored", Json::Bool(entry.authored)),
    ];
    if let Some(why) = &entry.refusal {
        fields.push(("code", Json::text(why.code.as_str())));
        fields.push(("message", Json::text(why.message)));
        if let Some(rule) = why.rule_id {
            fields.push(("rule", Json::text(rule)));
        }
    }
    Json::Object(
        fields
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    )
}

/// The identity source of an import: the model's UUIDv7, every draw a fresh one.
fn fresh_source() -> impl FnMut() -> Result<beamcraft_model::id::Uuid7, Refusal> {
    let mut source_ids = IdSource::system();
    move || {
        source_ids.next_id().map_err(|_| Refusal {
            rule_id: None,
            code: beamcraft_model::ErrorCode::BackendUnavailable,
            message: "no identity could be generated",
        })
    }
}

/// The five identities of an import: each given on the command line, or fresh from `next`. The
/// actor id is the host's context identity, parsed from the same fresh UUID.
type Identities = (
    OpId,
    RevisionId,
    beamcraft_host::revision::Uuid7,
    ProjectId,
    WorkspaceId,
);

fn identities(
    options: &BTreeMap<&str, &str>,
    next: &mut dyn FnMut() -> Result<beamcraft_model::id::Uuid7, Refusal>,
) -> Run<Identities> {
    let given = |key: &str| options.get(key).copied();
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
    Ok((op_id, revision_id, actor, project, workspace))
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
    let mut next = fresh_source();
    let (op_id, revision_id, actor, project, workspace) = identities(&options, &mut next)?;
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

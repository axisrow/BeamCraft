// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! A01 adapter: `CreateAssembly`, `AttachToAssembly` and `DetachFromAssembly`, each committed as
//! the next revision, plus a read of the assembly hierarchy of the head.
//!
//! An assembly is an element of kind `assembly` with its own UUIDv7, label and identity placement,
//! and no shape, material or derived body. Membership is the one `bim:partOf` relationship that a
//! part (plate, beam, column or nested assembly) authors towards its assembly: the record lives
//! with its source, so attaching or detaching writes only the part. The engine
//! ([`beamcraft_engine::assembly`]) decides kinds, cardinality, self-links and cycles from the head
//! model; the layer engine re-checks the same rules on the candidate and the strict verifier on
//! the committed bytes.
//!
//! Honesty limits: replay of an `op_id` is decided from the revision of that operation, as for
//! bolts, levels and welds: the request is the accepted one only if the state it asks for holds in
//! that revision and did not hold in the one before. The head is not consulted, so a later
//! operation does not break a replay. A revision at or below the compaction floor of a compacted
//! history cannot be checked this way and answers `NOT_FOUND`, not a replay. Copying a part
//! that has a `part-of` record creates a loose duplicate (`DV-REL-011`); a multi-element copy
//! is not implemented. Deleting an assembly that still has parts is `DEPENDENCY_CONFLICT`; there
//! is no cascade. An assembly cannot be moved yet.

use crate::plate::{check_footprint, prior_op_with, property, replay_summary, text};
use crate::publication::{PublishRequest, changed_layers, publish_revision};
use beamcraft_engine::assembly::{Membership, PartKind};
use beamcraft_engine::footprint::Footprint;
use beamcraft_host::revision::{
    CommitHook, CommitOutcome, Revision, RevisionError, RevisionStore, Uuid7,
};
use beamcraft_layer_engine::authored::{
    ASSEMBLY_PREFIX, ASSEMBLY_START, Change, Element, Placement as LayerPlacement, Prepare, Shape,
    schema_identity, validate_layers,
};
use beamcraft_layer_engine::{Control, OpenRequest, Prim, Reader, Value};
use beamcraft_model::command::{
    AttachToAssembly, CommandError, CreateAssembly, DetachFromAssembly, ExplodeAssembly,
    RenameAssembly, SetAssemblyMainPart, SetAssemblySeries,
};
use beamcraft_model::digest::ContentDigest;
use beamcraft_model::error::ErrorCode;
use beamcraft_model::id::{ElementId, OpId, ProjectId, RevisionId, WorkspaceId};
use serde::{Deserialize, Serialize};
use session::Refusal;
use session::pipeline::{
    Base, RevisionSummary, base_of, control, has_head, host_uuid, integrity, load_base, open_base,
    summarize,
};
use std::collections::{BTreeMap, BTreeSet};
use steel::engine::transaction::PriorOp;

/// Identities of one A01 call beyond the command itself.
#[derive(Debug, Clone)]
pub struct AssemblyContext {
    /// The logical operation.
    pub op_id: OpId,
    /// Identity of the revision this call creates.
    pub revision_id: RevisionId,
    /// The acting user (trusted context).
    pub actor: Uuid7,
    /// Project of a store that has no revision yet.
    pub project: ProjectId,
    /// Workspace of a store that has no revision yet.
    pub workspace: WorkspaceId,
}

/// One assembly of the head.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssemblyView {
    /// Identity.
    #[serde(with = "crate::view::identity")]
    pub id: ElementId,
    /// Label.
    pub name: String,
    /// The assembly it is a part of, when nested.
    #[serde(with = "crate::view::identity::optional")]
    pub parent: Option<ElementId>,
    /// Direct parts, in identity order.
    #[serde(with = "crate::view::identity::list")]
    pub parts: Vec<ElementId>,
    /// The main part, when the assembly has named one (A16.1).
    #[serde(with = "crate::view::identity::optional")]
    pub main: Option<ElementId>,
    /// Its own numbering series, as prefix and start number.
    pub series: Option<(String, u32)>,
}

/// One assembly editing operation accepted by both front ends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Edit {
    /// Creates an empty assembly with the supplied label.
    Create {
        /// Identity of the new assembly.
        #[serde(with = "crate::view::identity")]
        id: ElementId,
        /// Assembly label.
        name: String,
    },
    /// Adds a part to an assembly.
    Attach {
        /// Assembly receiving the part.
        #[serde(with = "crate::view::identity")]
        assembly: ElementId,
        /// Part being attached.
        #[serde(with = "crate::view::identity")]
        part: ElementId,
    },
    /// Detaches a member from its assembly.
    Detach {
        /// Part being detached.
        #[serde(with = "crate::view::identity")]
        part: ElementId,
    },
    /// Designates an existing member as the main part.
    SetMain {
        /// Assembly being changed.
        #[serde(with = "crate::view::identity")]
        assembly: ElementId,
        /// Member becoming the main part.
        #[serde(with = "crate::view::identity")]
        part: ElementId,
    },
    /// Replaces the label of an assembly.
    Rename {
        /// Assembly being renamed.
        #[serde(with = "crate::view::identity")]
        id: ElementId,
        /// New label.
        name: String,
    },
    /// Gives an assembly its own numbering series.
    SetSeries {
        /// Assembly being changed.
        #[serde(with = "crate::view::identity")]
        id: ElementId,
        /// Prefix of its mark.
        prefix: String,
        /// First number of the series.
        start: u32,
    },
    /// Dissolves an assembly into its component parts.
    Explode {
        /// Assembly being dissolved.
        #[serde(with = "crate::view::identity")]
        id: ElementId,
    },
}

impl Edit {
    /// The element identity whose assembly state changes.
    pub fn subject(&self) -> ElementId {
        match *self {
            Self::Create { id, .. }
            | Self::Rename { id, .. }
            | Self::SetSeries { id, .. }
            | Self::Explode { id } => id,
            Self::Attach { part, .. } | Self::Detach { part } => part,
            Self::SetMain { assembly, .. } => assembly,
        }
    }

    /// Applies the operation through the assembly validation and revision pipeline.
    pub fn commit(
        &self,
        store: &RevisionStore,
        context: &AssemblyContext,
        hook: &mut dyn CommitHook,
    ) -> Result<AssemblyChange, Refusal> {
        match self {
            Self::Create { id, name } => create_assembly(
                store,
                context,
                &CreateAssembly {
                    new_id: *id,
                    name: name.clone(),
                },
                hook,
            ),
            Self::Attach { assembly, part } => attach(
                store,
                context,
                &AttachToAssembly {
                    assembly_id: *assembly,
                    part_id: *part,
                },
                hook,
            ),
            Self::Detach { part } => {
                detach(store, context, &DetachFromAssembly { part_id: *part }, hook)
            }
            Self::SetMain { assembly, part } => set_main_part(
                store,
                context,
                &SetAssemblyMainPart {
                    assembly_id: *assembly,
                    part_id: *part,
                },
                hook,
            ),
            Self::Rename { id, name } => rename(
                store,
                context,
                &RenameAssembly {
                    assembly_id: *id,
                    name: name.clone(),
                },
                hook,
            ),
            Self::SetSeries { id, prefix, start } => set_series(
                store,
                context,
                &SetAssemblySeries {
                    assembly_id: *id,
                    prefix: prefix.clone(),
                    start: *start,
                },
                hook,
            ),
            Self::Explode { id } => {
                explode(store, context, &ExplodeAssembly { assembly_id: *id }, hook)
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Removal {
    Assembly(Edit),
    Element(ElementId),
}

/// Plans the removals and assembly adjustments that delete the selected elements, once the welds and
/// bolt groups that join them are gone. Dissolve assemblies with at most one remaining part and
/// replace any main part that will go.
pub(crate) fn plan_removal(assemblies: &[AssemblyView], ids: &[ElementId]) -> Vec<Removal> {
    let selected: BTreeSet<_> = ids.iter().copied().collect();
    let mut steps = Vec::new();
    for assembly in assemblies {
        let mut remaining = assembly
            .parts
            .iter()
            .filter(|part| !selected.contains(*part));
        let next_main = remaining.next().copied();
        let parts_left = usize::from(next_main.is_some()) + remaining.count();
        if parts_left < assembly.parts.len() && parts_left <= 1 {
            steps.push(Removal::Assembly(Edit::Explode { id: assembly.id }));
        } else if assembly.main.is_some_and(|main| selected.contains(&main))
            && let Some(part) = next_main
        {
            steps.push(Removal::Assembly(Edit::SetMain {
                assembly: assembly.id,
                part,
            }));
        }
    }
    let mut planned = BTreeSet::new();
    steps.extend(
        ids.iter()
            .filter(|id| planned.insert(**id))
            .copied()
            .map(Removal::Element),
    );
    steps
}

/// Result of one A01 command.
#[derive(Debug, Clone, PartialEq)]
pub struct AssemblyChange {
    /// True when the same operation was already committed and nothing was written.
    pub replayed: bool,
    /// The revision that holds the result.
    pub revision: RevisionSummary,
    /// The declared footprint; `None` for a replay.
    pub footprint: Option<Footprint>,
    /// Names of the layers whose bytes changed (empty for a replay).
    pub changed_layers: Vec<String>,
    /// The assemblies of the resulting head.
    pub assemblies: Vec<AssemblyView>,
}

/// The supported elements, labels of assemblies and membership of a pinned model.
struct Model {
    membership: Membership,
    names: BTreeMap<ElementId, String>,
    /// The assemblies with a numbering series of their own.
    series: BTreeMap<ElementId, (String, u32)>,
    /// Every element identity, whatever its kind.
    ids: Vec<ElementId>,
}

pub(crate) fn read_prims(
    reader: &Reader,
    context: &beamcraft_layer_engine::Context,
    control: &Control,
) -> Result<Vec<Prim>, Refusal> {
    let mut prims = Vec::new();
    let mut cursor = None;
    loop {
        let page = reader.read(context, cursor.as_ref(), control)?;
        prims.extend(page.items);
        match page.next {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    Ok(prims)
}

fn model_of(request: &OpenRequest, control: &Control) -> Result<Model, Refusal> {
    // Stored bytes are verified, not interpreted: the structural rules (A01-V01 among them) run
    // before the hierarchy is read, so a damaged graph is refused rather than reported or replayed.
    validate_layers(request.clone(), schema_identity()?, control)?;
    let mut reader = Reader::default();
    let opened = reader.open(request.clone(), control)?;
    let prims = read_prims(&reader, &opened.context, control)?;
    let by_path: BTreeMap<&str, ElementId> = prims
        .iter()
        .filter_map(|p| {
            let id = ElementId::parse(p.element_id.as_deref()?).ok()?;
            Some((p.path.as_str(), id))
        })
        .collect();
    let mut model = Model {
        membership: Membership::default(),
        names: BTreeMap::new(),
        series: BTreeMap::new(),
        ids: by_path.values().copied().collect(),
    };
    for prim in &prims {
        let Some(id) = by_path.get(prim.path.as_str()).copied() else {
            continue;
        };
        let kind = match property(prim, "bim:elementKind").and_then(text) {
            Some("plate") => PartKind::Plate,
            Some("beam") => PartKind::Beam,
            Some("column") => PartKind::Column,
            Some("assembly") => PartKind::Assembly,
            _ => continue,
        };
        model.membership.insert(id, kind);
        if kind == PartKind::Assembly {
            let name = property(prim, "bim:name")
                .and_then(text)
                .ok_or_else(|| integrity("assembly has no label"))?;
            model.names.insert(id, name.to_owned());
            if let Some(prefix) = property(prim, ASSEMBLY_PREFIX).and_then(text) {
                let start = match property(prim, ASSEMBLY_START) {
                    Some(Value::Int(n)) => u32::try_from(*n).ok(),
                    Some(Value::Uint(n)) => u32::try_from(*n).ok(),
                    _ => None,
                }
                .ok_or_else(|| integrity("the assembly series has no start number"))?;
                model.series.insert(id, (prefix.to_owned(), start));
            }
        }
        if let Some(r) = prim.relationships.iter().find(|r| r.name == "bim:partOf") {
            match r.targets.as_slice() {
                [] => {}
                [target] => {
                    let parent = by_path
                        .get(target.as_str())
                        .copied()
                        .ok_or_else(|| integrity("part-of target is not an element"))?;
                    model.membership.set_parent(id, parent);
                }
                _ => return Err(integrity("element has more than one part-of target")),
            }
        }
        if let Some(r) = prim.relationships.iter().find(|r| r.name == "bim:mainPart") {
            match r.targets.as_slice() {
                [] => {}
                [target] => {
                    let part = by_path
                        .get(target.as_str())
                        .copied()
                        .ok_or_else(|| integrity("main-part target is not an element"))?;
                    model.membership.set_main_part(id, part);
                }
                _ => return Err(integrity("assembly has more than one main part")),
            }
        }
    }
    Ok(model)
}

fn views(model: &Model) -> Vec<AssemblyView> {
    model
        .membership
        .assemblies()
        .map(|id| AssemblyView {
            id,
            name: model.names.get(&id).cloned().unwrap_or_default(),
            parent: model.membership.parent(&id),
            parts: model.membership.parts(&id),
            main: model.membership.main_part(&id),
            series: model.series.get(&id).cloned(),
        })
        .collect()
}

/// Whether the pinned model holds an element that is the main part of its assembly (for
/// `delete-element`).
pub(crate) fn is_main_part(
    request: &OpenRequest,
    id: &ElementId,
    control: &Control,
) -> Result<bool, Refusal> {
    let model = model_of(request, control)?;
    Ok(model
        .membership
        .assemblies()
        .any(|a| model.membership.main_part(&a) == Some(*id)))
}

/// Whether the pinned model holds an assembly of this identity (for `delete-element`).
pub(crate) fn is_assembly(
    request: &OpenRequest,
    id: &ElementId,
    control: &Control,
) -> Result<bool, Refusal> {
    Ok(model_of(request, control)?.membership.kind(id) == Some(PartKind::Assembly))
}

/// The assemblies of the verified head (empty for a store without a revision).
pub fn assemblies(store: &RevisionStore) -> Result<Vec<AssemblyView>, Refusal> {
    let revision = match store.open() {
        Ok(revision) => revision,
        Err(RevisionError::NoRevision) => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    if !session::draft::is_open() {
        return assemblies_revision(&revision);
    }
    Ok(views(&model_of(
        &open_base(&drafted_base(store, &revision)?)?,
        &control(),
    )?))
}

/// The head with what the open batch has drafted over it.
pub(crate) fn drafted_base(store: &RevisionStore, revision: &Revision) -> Result<Base, Refusal> {
    let content = revision.manifest().content();
    let damaged = |_| integrity("head manifest identity is not a UUIDv7");
    let project = ProjectId::parse(content.project().as_str()).map_err(damaged)?;
    let workspace = WorkspaceId::parse(content.workspace().as_str()).map_err(damaged)?;
    Ok(load_base(store, &project, &workspace)?.1)
}

/// Reads the assembly hierarchy of an already opened verified revision.
pub fn assemblies_revision(revision: &Revision) -> Result<Vec<AssemblyView>, Refusal> {
    let base = base_of(revision)?;
    Ok(views(&model_of(&open_base(&base)?, &control())?))
}

/// The planned command of [`apply`]: the layer change, the footprint, and how to recognise its
/// result in the head for a replay.
struct Plan {
    changes: Vec<Change>,
    footprint: Footprint,
}

fn reuse() -> Refusal {
    CommandError::new(
        ErrorCode::OpIdReuse,
        "op_id",
        "operation id was accepted with different content",
    )
    .into()
}

/// Whether `holds` is true in the revision at `sequence` and was not in the one before it.
fn introduced_by(
    store: &RevisionStore,
    sequence: u64,
    holds: &dyn Fn(&Model) -> bool,
    control: &Control,
) -> Result<bool, Refusal> {
    let model_at = |sequence: u64| -> Result<Model, Refusal> {
        let revision = store.open_at(sequence)?;
        model_of(&open_base(&base_of(&revision)?)?, control)
    };
    if !holds(&model_at(sequence)?) {
        return Ok(false);
    }
    Ok(match sequence.checked_sub(1).filter(|s| *s > 0) {
        Some(before) => !holds(&model_at(before)?),
        None => true,
    })
}

/// The shared path of every A01 command: open the head, decide replay from the ledger and the
/// revision of the accepted operation (see [`introduced_by`]), plan against the head model,
/// author, check the footprint, commit.
fn apply(
    store: &RevisionStore,
    context: &AssemblyContext,
    fingerprint: ContentDigest,
    needs_head: bool,
    in_head: &dyn Fn(&Model) -> bool,
    plan: &dyn Fn(&Model, &OpenRequest) -> Result<Plan, Refusal>,
    hook: &mut dyn CommitHook,
) -> Result<AssemblyChange, Refusal> {
    let control = control();
    let (head, base) = load_base(store, &context.project, &context.workspace)?;
    // Under an open draft batch the base is the draft state and `head` is `None` there; the
    // batched attach still resolves its part from that base (the same model the interactive
    // path reads), so only a revision-less store refuses here.
    if needs_head && !has_head(&head) {
        return Err(CommandError::new(
            ErrorCode::NotFound,
            "part_id",
            "the part is not in the head revision",
        )
        .into());
    }
    let before: BTreeMap<String, _> = base
        .assets
        .iter()
        .map(|a| (a.name.clone(), a.digest))
        .collect();
    let base_request = open_base(&base)?;
    let model = model_of(&base_request, &control)?;
    let Base {
        project,
        workspace,
        generation: base_generation,
        expected,
        ..
    } = base;
    let op_host = host_uuid(&context.op_id.to_string())?;
    // The ledger records that the operation committed, not what it asked for. The request is the
    // accepted one only if the revision of that operation is where its effect first appears: the
    // state it asks for holds there and did not hold in the revision before. The head cannot
    // decide this, since it may hold the same state through another operation.
    let (prior, recorded) = prior_op_with(store, &op_host, || Ok(fingerprint))?;
    if let PriorOp::Accepted { .. } = prior {
        let Some((_, sequence, _)) = &recorded else {
            return Err(integrity("replay without a recorded revision"));
        };
        if !introduced_by(store, *sequence, in_head, &control)? {
            return Err(reuse());
        }
        return Ok(AssemblyChange {
            replayed: true,
            revision: replay_summary(&head, recorded)?,
            footprint: None,
            changed_layers: Vec::new(),
            assemblies: views(&model),
        });
    }
    let Plan { changes, footprint } = plan(&model, &base_request)?;
    let schema = schema_identity()?;
    let (mut author, opened) =
        crate::scope::open_author(store, base_request, false, schema, &control)?;
    let prepared = author.prepare(
        Prepare {
            context: opened.context.clone(),
            op_id: context.op_id.to_string(),
            actor: context.actor.to_string(),
            schema,
            resources: Vec::new(),
            changes,
        },
        &control,
    )?;
    check_footprint(&prepared, &footprint)?;
    let changed_layers = changed_layers(&prepared, &before);
    let committed = publish_revision(
        store,
        &PublishRequest {
            footprint: &footprint,
            fingerprint,
            prepared: &prepared,
            schema,
            project: &project,
            workspace: &workspace,
            revision_id: &context.revision_id,
            op: op_host,
            base_generation,
            expected: &expected,
        },
        hook,
    )?;
    if committed.outcome == CommitOutcome::Replayed {
        return Err(integrity("an unseen operation was reported as replayed"));
    }
    Ok(AssemblyChange {
        replayed: false,
        revision: summarize(&committed.info),
        footprint: Some(footprint),
        changed_layers,
        assemblies: assemblies(store)?,
    })
}

/// Creates one assembly and publishes the next revision, or replays the operation.
pub fn create_assembly(
    store: &RevisionStore,
    context: &AssemblyContext,
    command: &CreateAssembly,
    hook: &mut dyn CommitHook,
) -> Result<AssemblyChange, Refusal> {
    let fingerprint = command.content_fingerprint()?;
    apply(
        store,
        context,
        fingerprint,
        false,
        &|m| m.names.get(&command.new_id) == Some(&command.name),
        &|m, _| {
            if m.ids.contains(&command.new_id) {
                return Err(CommandError::new(
                    ErrorCode::DuplicateId,
                    "new_id",
                    "the identity is already in use",
                )
                .into());
            }
            Ok(Plan {
                changes: vec![Change::Create(Element {
                    id: command.new_id.to_string(),
                    name: command.name.clone(),
                    shape: Shape::Assembly,
                    placement: LayerPlacement {
                        translation_mm: [0.0; 3],
                        orientation_xyzw: [0.0, 0.0, 0.0, 1.0],
                    },
                    material: None,
                })],
                footprint: Footprint::for_create(command.new_id, None)?,
            })
        },
        hook,
    )
}

/// Makes a part a member of an assembly and publishes the next revision, or replays.
pub fn attach(
    store: &RevisionStore,
    context: &AssemblyContext,
    command: &AttachToAssembly,
    hook: &mut dyn CommitHook,
) -> Result<AssemblyChange, Refusal> {
    let fingerprint = command.content_fingerprint()?;
    apply(
        store,
        context,
        fingerprint,
        true,
        &|m| m.membership.parent(&command.part_id) == Some(command.assembly_id),
        &|m, _| {
            let decision = m.membership.attach(command)?;
            Ok(Plan {
                changes: vec![Change::PartOf {
                    id: command.part_id.to_string(),
                    assembly: Some(command.assembly_id.to_string()),
                }],
                footprint: decision.footprint,
            })
        },
        hook,
    )
}

/// Ends the membership of a part and publishes the next revision, or replays.
pub fn detach(
    store: &RevisionStore,
    context: &AssemblyContext,
    command: &DetachFromAssembly,
    hook: &mut dyn CommitHook,
) -> Result<AssemblyChange, Refusal> {
    let fingerprint = command.content_fingerprint()?;
    apply(
        store,
        context,
        fingerprint,
        true,
        &|m| {
            m.membership.kind(&command.part_id).is_some()
                && m.membership.parent(&command.part_id).is_none()
        },
        &|m, _| {
            let decision = m.membership.detach(command)?;
            Ok(Plan {
                changes: vec![Change::PartOf {
                    id: command.part_id.to_string(),
                    assembly: None,
                }],
                footprint: decision.footprint,
            })
        },
        hook,
    )
}

/// Names the main part of an assembly and publishes the next revision, or replays. The record
/// lives on the assembly, so only the assembly is written.
pub fn set_main_part(
    store: &RevisionStore,
    context: &AssemblyContext,
    command: &SetAssemblyMainPart,
    hook: &mut dyn CommitHook,
) -> Result<AssemblyChange, Refusal> {
    let fingerprint = command.content_fingerprint()?;
    apply(
        store,
        context,
        fingerprint,
        true,
        &|m| m.membership.main_part(&command.assembly_id) == Some(command.part_id),
        &|m, _| {
            let decision = m.membership.set_main(command)?;
            Ok(Plan {
                changes: vec![Change::MainPart {
                    id: command.assembly_id.to_string(),
                    part: command.part_id.to_string(),
                }],
                footprint: decision.footprint,
            })
        },
        hook,
    )
}

/// Replaces the label of an assembly and publishes the next revision, or replays.
pub fn rename(
    store: &RevisionStore,
    context: &AssemblyContext,
    command: &RenameAssembly,
    hook: &mut dyn CommitHook,
) -> Result<AssemblyChange, Refusal> {
    let fingerprint = command.content_fingerprint()?;
    apply(
        store,
        context,
        fingerprint,
        true,
        &|m| m.names.get(&command.assembly_id) == Some(&command.name),
        &|m, _| {
            let footprint = m.membership.rename(command)?;
            if m.names.get(&command.assembly_id) == Some(&command.name) {
                return Err(CommandError::new(
                    ErrorCode::InvalidArgument,
                    "name",
                    "the assembly has this name already",
                )
                .into());
            }
            Ok(Plan {
                changes: vec![Change::Label {
                    id: command.assembly_id.to_string(),
                    name: command.name.clone(),
                }],
                footprint,
            })
        },
        hook,
    )
}

/// Gives an assembly its own numbering series and publishes the next revision, or replays.
pub fn set_series(
    store: &RevisionStore,
    context: &AssemblyContext,
    command: &SetAssemblySeries,
    hook: &mut dyn CommitHook,
) -> Result<AssemblyChange, Refusal> {
    let fingerprint = command.content_fingerprint()?;
    let stored = |m: &Model| {
        m.series
            .get(&command.assembly_id)
            .is_some_and(|(prefix, start)| *prefix == command.prefix && *start == command.start)
    };
    apply(
        store,
        context,
        fingerprint,
        true,
        &stored,
        &|m, _| {
            let footprint = m.membership.set_series(command)?;
            if stored(m) {
                return Err(CommandError::new(
                    ErrorCode::InvalidArgument,
                    "series",
                    "the assembly has this series already",
                )
                .into());
            }
            Ok(Plan {
                changes: vec![Change::AssemblySeries {
                    id: command.assembly_id.to_string(),
                    prefix: command.prefix.clone(),
                    start: command.start,
                }],
                footprint,
            })
        },
        hook,
    )
}

/// Dissolves one assembly level and publishes the next revision, or replays: the assembly is
/// deleted with the workshop welds that hold it together, and its direct parts become loose. A site
/// weld stays, and so does what is inside a sub-assembly.
pub fn explode(
    store: &RevisionStore,
    context: &AssemblyContext,
    command: &ExplodeAssembly,
    hook: &mut dyn CommitHook,
) -> Result<AssemblyChange, Refusal> {
    let fingerprint = command.content_fingerprint()?;
    apply(
        store,
        context,
        fingerprint,
        true,
        &|m| !m.ids.contains(&command.assembly_id),
        &|m, base| {
            let decision = m.membership.explode(command)?;
            let mut changes: Vec<Change> = decision
                .parts
                .iter()
                .map(|p| Change::PartOf {
                    id: p.to_string(),
                    assembly: None,
                })
                .collect();
            changes.push(Change::Delete {
                id: command.assembly_id.to_string(),
            });
            // A weld inside one direct sub-assembly holds that one, which stays.
            let apart = |a: ElementId, b: ElementId| {
                let of = |part| m.membership.member_holding(&command.assembly_id, part);
                matches!((of(a), of(b)), (Some(a), Some(b)) if a != b)
            };
            let unwelded =
                crate::weld::without_welds_between(base, &control(), context.op_id, &apart)?;
            changes.extend(unwelded.changes);
            Ok(Plan {
                changes,
                footprint: decision.footprint.union(unwelded.footprint)?,
            })
        },
        hook,
    )
}

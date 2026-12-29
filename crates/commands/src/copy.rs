// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! P05 adapter: `CopyElement` for a plate or a member, committed as the next revision.
//!
//! The copy gets a fresh identity and the source's authored inputs, so its element-local body is
//! the source's body: the derived mesh and the stored quantity records are the same bytes and the
//! mesh digest is shared. The source prims are not written (the footprint says so and is checked
//! against the layer engine's own write set).
//!
//! Honesty limits: the mesh is still stored once per element in the derived layer, so "shared" is
//! the equal content digest, not one stored asset; replay of an `op_id` is decided from the head
//! model (the copy is a replay when the head already holds the copy of the source's current
//! state), as in `edit`. The layer engine's `copy_plan` remaps nothing beyond the definition links
//! the copy keeps and the level assignment (D2), which the copy shares: it stays on the level of
//! its source. The duplicate joins no assembly and takes no connections (DV-REL-011).
//! Other unsupported relationships still refuse the copy.

use crate::definition::material_lookup;
use crate::edit::{UpdateRequest, update_element};
use crate::plate::{decode, evaluate_decoded, part_mesh_change, prior_op_with, replay_summary};
use crate::publication::{PublicationTail, prepare_and_publish};
use crate::transform::{SelectionTransform, replayed_batch};
use beamcraft_engine::footprint::Footprint;
use beamcraft_host::revision::{CommitHook, RevisionStore, Uuid7};
use beamcraft_layer_engine::Reader;
use beamcraft_layer_engine::authored::{
    Change, Element, Placement as LayerPlacement, schema_identity,
};
use beamcraft_layer_engine::index::{ElementId as LayerElementId, LinkTarget};
use beamcraft_model::command::CommandError;
use beamcraft_model::digest::Sha256;
use beamcraft_model::error::ErrorCode;
use beamcraft_model::id::{
    ElementId as ModelElementId, OpId, ProjectId, RevisionId, Uuid7 as ModelUuid7, WorkspaceId,
};
use session::Refusal;
use session::pipeline::{
    Base, RevisionSummary, control, digest_of, has_head, host_uuid, integrity, load_base,
    open_base, summarize,
};
pub use steel::engine::part::PartRecord;
use steel::engine::transaction::PriorOp;
use steel::layer as steel_layer;
use steel::model::command::{CopyElement, ElementPatch, UpdateElement};

/// Inputs of one `copy_element` call beyond the command itself.
#[derive(Debug, Clone)]
pub struct CopyRequest {
    /// The logical operation.
    pub op_id: OpId,
    /// Identity of the revision this call creates.
    pub revision_id: RevisionId,
    /// The acting user (trusted context).
    pub actor: Uuid7,
    /// Project of a store that has no revision yet; a copy in such a store is `NOT_FOUND`.
    pub project: ProjectId,
    /// Workspace of a store that has no revision yet.
    pub workspace: WorkspaceId,
    /// The command.
    pub command: CopyElement,
}

/// Result of `copy_element`.
#[derive(Debug, Clone, PartialEq)]
pub struct Copied {
    /// True when the same operation was already committed and nothing was written.
    pub replayed: bool,
    /// The copy as it is in the committed model.
    pub element: PartRecord,
    /// The revision that holds the result.
    pub revision: RevisionSummary,
    /// The declared footprint; `None` for a replay.
    pub footprint: Option<Footprint>,
    /// Names of the layers whose bytes changed (empty for a replay).
    pub changed_layers: Vec<String>,
}

pub(crate) fn not_found() -> Refusal {
    Refusal::from(CommandError::new(
        ErrorCode::NotFound,
        "source_id",
        "the source element is not in the head revision",
    ))
}

/// The authored changes one copied part needs: its class, its create and its mesh. Shared by
/// the single copy (P05) and the array copies (T03), which author the same per-copy records.
pub(crate) fn creation_changes(copy: &PartRecord) -> Result<Vec<Change>, Refusal> {
    let id = copy.id().to_string();
    let placement = copy.placement();
    let [qx, qy, qz, qw] = placement.orientation_xyzw;
    Ok(vec![
        Change::PartClass {
            id: id.clone(),
            class: copy.class(),
        },
        Change::Create(Element {
            id,
            name: copy.name().to_owned(),
            shape: steel_layer::part_shape(copy)?,
            placement: LayerPlacement {
                translation_mm: placement.translation_mm,
                orientation_xyzw: [qx, qy, qz, qw],
            },
            material: copy.material(),
        }),
        part_mesh_change(copy)?,
    ])
}

/// Copies one element and publishes the next revision, or replays the operation.
///
/// Steps, each failing closed: admit the request; open and verify the head; find the source;
/// build the copy's authored state (the body is the source's); decide replay from the host
/// ledger; refuse a copy identity that is already in use; author the new element with U02; check
/// the layer engine's writes against the declared footprint; commit through U06/U07 with the
/// strict verifier.
pub fn copy_element(
    store: &RevisionStore,
    request: &CopyRequest,
    hook: &mut dyn CommitHook,
) -> Result<Copied, Refusal> {
    copy_with_mode(store, request, hook, false)
}

/// Copies a part as an instance of its canonical shared definition (P11).
pub fn copy_instance(
    store: &RevisionStore,
    request: &CopyRequest,
    hook: &mut dyn CommitHook,
) -> Result<Copied, Refusal> {
    copy_with_mode(store, request, hook, true)
}

fn copy_with_mode(
    store: &RevisionStore,
    request: &CopyRequest,
    hook: &mut dyn CommitHook,
    instance: bool,
) -> Result<Copied, Refusal> {
    let command = &request.command;
    command.validate_arguments()?;
    let control = control();
    let (head, base) = load_base(store, &request.project, &request.workspace)?;
    if !has_head(&head) {
        return Err(not_found());
    }
    let before: std::collections::BTreeMap<String, _> = base
        .assets
        .iter()
        .map(|a| (a.name.clone(), a.digest))
        .collect();
    let base_request = open_base(&base)?;
    let Base {
        project,
        workspace,
        generation: base_generation,
        expected,
        ..
    } = base;
    let (plates, members, definitions, levels, instances) = {
        let mut reader = Reader::default();
        let opened = reader.open(base_request.clone(), &control)?;
        let decoded = decode(&reader, &opened, &control)?;
        let (plates, members) = evaluate_decoded(&decoded)?;
        if decoded
            .plates
            .iter()
            .any(|(p, _)| p.id == command.source_id)
            && !plates.iter().any(|p| p.authored.id == command.source_id)
        {
            return Err(CommandError::new(
                ErrorCode::DependencyUnavailable,
                "source_id",
                "the source plate has no evaluated geometry to copy",
            )
            .into());
        }
        (
            plates,
            members,
            decoded.definitions,
            decoded.levels,
            decoded.instances,
        )
    };
    // The copy checks that the pinned definitions still resolve, as every create does.
    let materials = material_lookup(&definitions);

    let canonical = match instances.definition(command.source_id) {
        Ok(id) => id,
        Err(e) if e.code == ErrorCode::NotFound => command.source_id,
        Err(e) => return Err(e.into()),
    };
    let copy = if let Some(source) = PartRecord::find(&plates, &members, command.source_id) {
        source.copied(command, instance, &materials)?
    } else if crate::weld::is_weld(&base_request, &command.source_id, &control)? {
        // A weld always has element links (its `connects` record), so a single-element copy
        // would drop them (DV-REL-011).
        return Err(CommandError::new(
            ErrorCode::DependencyConflict,
            "source_id",
            "a weld has element links that a copy does not carry over",
        )
        .with_rule("DV-REL-011")
        .into());
    } else if crate::bolt::is_bolt(&base_request, &command.source_id, &control)? {
        // Same for a bolt group: its `connects` record is not carried over by a copy.
        return Err(CommandError::new(
            ErrorCode::DependencyConflict,
            "source_id",
            "a bolt group has element links that a copy does not carry over",
        )
        .with_rule("DV-REL-011")
        .into());
    } else if crate::level::is_level(&base_request, &command.source_id, &control)? {
        return Err(CommandError::new(
            ErrorCode::UnsupportedProperty,
            "source_id",
            "a level is not copied",
        )
        .into());
    } else if crate::coordination::pinned_owns_element(store, &command.source_id)? {
        // A pinned coordination grid is foreign bytes: the refusal precedes the local miss
        // (PC-OWN-002), exactly as for the dedicated grid commands.
        return Err(Refusal {
            rule_id: Some("PC-OWN-002"),
            code: ErrorCode::ForeignReadOnly,
            message: "the source belongs to a pinned coordination project and is read-only",
        });
    } else {
        return Err(not_found());
    };
    let (profile, material) = (copy.profile(), copy.material());
    if let Some(digest) = &material {
        materials(digest)?;
    }
    let head_copy = PartRecord::find(&plates, &members, command.new_id);

    let op_host = host_uuid(&request.op_id.to_string())?;
    let fingerprint = if instance {
        steel::model::instance::CopyInstance {
            copy: command.clone(),
        }
        .content_fingerprint()?
    } else {
        command.content_fingerprint()?
    };
    let (prior, recorded) = prior_op_with(store, &op_host, || {
        // The head already holds this copy exactly when the retry is the same request.
        match &head_copy {
            Some(held)
                if held.same_state(&copy)
                    && instances.is_instance(command.new_id) == instance
                    && (!instance || instances.definition(command.new_id)? == canonical) =>
            {
                Ok(fingerprint)
            }
            _ => digest_of(b"no accepted request matches the head state"),
        }
    })?;
    match prior {
        PriorOp::Accepted { fingerprint: seen } if seen == fingerprint => {
            return Ok(Copied {
                replayed: true,
                element: head_copy.ok_or_else(|| {
                    integrity("replayed element is absent from the head revision")
                })?,
                revision: replay_summary(&head, recorded)?,
                footprint: None,
                changed_layers: Vec::new(),
            });
        }
        PriorOp::Accepted { .. } => {
            return Err(CommandError::new(
                ErrorCode::OpIdReuse,
                "op_id",
                "operation id was accepted with different content",
            )
            .into());
        }
        PriorOp::Unseen => {}
    }
    if instance && instances.links().count() >= steel::model::instance::MAX_PART_INSTANCES {
        return Err(CommandError::new(
            ErrorCode::LimitExceeded,
            "instances",
            "too many part instances",
        )
        .into());
    }
    if head_copy.is_some() {
        return Err(CommandError::new(
            ErrorCode::DuplicateId,
            "new_id",
            "the copy identity is already in use",
        )
        .into());
    }

    // The copy stays on the source's level (D2).
    let level = levels.level_of(&command.source_id);
    let mut footprint = Footprint::for_copy(command.source_id, command.new_id, profile, material)?;
    if canonical != command.source_id {
        footprint = footprint.union(Footprint::for_copy(
            canonical,
            command.new_id,
            profile,
            material,
        )?)?;
    }
    if let Some(level) = level {
        footprint = footprint.union(Footprint::for_level(command.new_id, Some(level))?)?;
    }
    let schema = schema_identity()?;
    let (mut author, opened) =
        crate::scope::open_author(store, base_request, false, schema, &control)?;
    // Links the adapter does not carry over must not be dropped silently: the layer engine plans
    // the copy, dropping assembly membership and connections as required by DV-REL-011.
    // Other unsupported links refuse the operation.
    let index = author.element_index(&opened.context, &control)?;
    let plan = index.copy_plan(
        &LayerElementId::parse(&command.source_id.to_string())?,
        &LayerElementId::parse(&command.new_id.to_string())?,
    )?;
    let is_level_link = |l: &beamcraft_layer_engine::index::PlannedLink| {
        l.name == "bim:level" && matches!(l.target, LinkTarget::Element(_))
    };
    if plan
        .links
        .iter()
        .any(|l| !matches!(l.target, LinkTarget::Definition(_)) && !is_level_link(l))
    {
        return Err(CommandError::new(
            ErrorCode::DependencyConflict,
            "source_id",
            "the source has element links that a copy does not carry over yet",
        )
        .with_rule("DV-REL-011")
        .into());
    }
    let planned_level = plan
        .links
        .iter()
        .find(|l| is_level_link(l))
        .map(|l| match &l.target {
            LinkTarget::Element(t) => t.to_string(),
            _ => String::new(),
        });
    if planned_level != level.map(|l| l.to_string()) {
        return Err(integrity("the level of the source differs between readers"));
    }
    let mut changes = creation_changes(&copy)?;
    if instance {
        for change in &mut changes {
            if let Change::Create(element) = change {
                element.shape = steel_layer::instance(copy.instance_kind(), canonical.to_string());
                element.material = None;
            }
        }
    }
    if let Some(level) = level {
        changes.push(Change::Level {
            id: command.new_id.to_string(),
            level: Some(level.to_string()),
        });
    }
    let (committed, changed_layers) = prepare_and_publish(
        &mut author,
        &opened,
        changes,
        &footprint,
        &before,
        PublicationTail {
            store,
            control: &control,
            schema,
            fingerprint,
            project: &project,
            workspace: &workspace,
            revision_id: &request.revision_id,
            op: op_host,
            op_id: request.op_id.to_string(),
            actor: request.actor.to_string(),
            base_generation,
            expected: &expected,
        },
        hook,
    )?;
    Ok(Copied {
        replayed: false,
        element: copy,
        revision: summarize(&committed.info),
        footprint: Some(footprint),
        changed_layers,
    })
}

/// Inputs of one [`copy_selection`] call: one or more source elements copied together by a shared
/// transform, carrying along every A14.3 bolt or hole group whose connected parts are all
/// included in the copied set, committed as one atomic revision.
#[derive(Debug, Clone)]
pub struct CopySelectionRequest {
    /// The logical operation (used as the batch retry key when multiple commands run).
    pub op_id: OpId,
    /// Identity of the revision this call creates.
    pub revision_id: RevisionId,
    /// The acting user (trusted context).
    pub actor: Uuid7,
    /// Project of a store that has no revision yet; a copy in such a store is `NOT_FOUND`.
    pub project: ProjectId,
    /// Workspace of a store that has no revision yet.
    pub workspace: WorkspaceId,
    /// Source element identities (at least one). Connection identities included alongside parts
    /// (for example from a window box-selection) are ignored as independent sources; bolt groups
    /// are copied iff all of their connected parts are copied.
    pub source_ids: Vec<ModelElementId>,
    /// Optional explicit identities for the copied parts (must match the number of copied parts
    /// when supplied); otherwise deterministic identities are derived from `op_id`.
    pub new_ids: Option<Vec<ModelElementId>>,
    /// Optional label applied to copied parts when supplied.
    pub name: Option<String>,
    /// Where the copies stand relative to the sources: displaced, turned or mirrored.
    pub transform: SelectionTransform,
}

/// Result of [`copy_selection`].
#[derive(Debug, Clone, PartialEq)]
pub struct CopiedSelection {
    /// True when the same operation was already committed and nothing was written.
    pub replayed: bool,
    /// The copied parts in source order.
    pub elements: Vec<PartRecord>,
    /// Identities of the dependent bolt or hole groups copied onto `elements`.
    pub bolt_groups: Vec<ModelElementId>,
    /// The revision that holds the result.
    pub revision: RevisionSummary,
    /// The declared footprint when a single part without dependent groups was copied.
    pub footprint: Option<Footprint>,
    /// Names of the layers whose bytes changed (for single-command copies).
    pub changed_layers: Vec<String>,
}

/// The identity a multi-element operation derives from its own operation id: the operation,
/// revision and element identities of its per-element parts, so a retry rebuilds the same
/// request. The tag names what is derived, `index` which element.
pub(crate) fn derived_selection_uuid(
    op_id: OpId,
    tag: &[u8],
    index: usize,
) -> Result<ModelUuid7, Refusal> {
    let mut seed = Vec::with_capacity(48);
    seed.extend_from_slice(b"BeamCraft/P05/CopySelection/v1\0");
    seed.extend_from_slice(op_id.as_bytes());
    seed.extend_from_slice(tag);
    seed.push(0);
    seed.extend_from_slice(&(index as u64).to_le_bytes());
    let digest =
        Sha256::digest(&seed).map_err(|_| integrity("copy selection identity cannot be hashed"))?;
    let mut bytes = [0u8; 16];
    for (slot, value) in bytes.iter_mut().zip(digest.as_bytes()) {
        *slot = *value;
    }
    if let Some(v) = bytes.get_mut(6) {
        *v = (*v & 0x0f) | 0x70;
    }
    if let Some(v) = bytes.get_mut(8) {
        *v = (*v & 0x3f) | 0x80;
    }
    ModelUuid7::from_bytes(bytes).map_err(|_| integrity("copy selection identity is invalid"))
}

/// Copies one or more parts by a shared transform and automatically copies every A14.3 bolt or
/// hole group whose connected parts are all included in the copied set, publishing one atomic
/// revision and one undo step.
///
/// If only a subset of a bolt group's connected parts is copied, only those parts are copied (with
/// group-owned holes stripped) and the bolt group is not copied.
pub fn copy_selection(
    store: &RevisionStore,
    request: &CopySelectionRequest,
    hook: &mut dyn CommitHook,
) -> Result<CopiedSelection, Refusal> {
    if request.source_ids.is_empty() {
        return Err(CommandError::new(
            ErrorCode::InvalidArgument,
            "source_ids",
            "at least one source element is required",
        )
        .into());
    }
    request.transform.validate()?;
    // A turned or mirrored copy is a copy in place and an edit of it in the same revision.
    let (offset_mm, turned) = match request.transform {
        SelectionTransform::Move(offset) => (offset, None),
        SelectionTransform::Rotate(_) | SelectionTransform::Mirror(_) => {
            ([0.0; 3], Some(request.transform.patch()))
        }
    };
    if request.source_ids.len() > beamcraft_engine::limits::MAX_ELEMENTS {
        return Err(CommandError::new(
            ErrorCode::LimitExceeded,
            "source_ids",
            "the selection exceeds the model element limit",
        )
        .into());
    }
    let mut unique_sources = Vec::with_capacity(request.source_ids.len());
    let mut seen_sources = std::collections::BTreeSet::new();
    for &id in &request.source_ids {
        if seen_sources.insert(id) {
            unique_sources.push(id);
        }
    }

    let control = control();
    let (head, base) = load_base(store, &request.project, &request.workspace)?;
    if !has_head(&head) {
        return Err(not_found());
    }
    let base_request = open_base(&base)?;
    let (plates, members, definitions) = {
        let mut reader = Reader::default();
        let opened = reader.open(base_request.clone(), &control)?;
        let decoded = decode(&reader, &opened, &control)?;
        let (plates, members) = evaluate_decoded(&decoded)?;
        (plates, members, decoded.definitions)
    };

    // Filter out connection elements (bolt groups, welds) when parts are also selected so a
    // window box-selection over bolted plates copies the plates and any fully-covered bolt groups.
    let mut part_sources = Vec::with_capacity(unique_sources.len());
    for &id in &unique_sources {
        if PartRecord::find(&plates, &members, id).is_some() {
            part_sources.push(id);
        } else if crate::bolt::is_bolt(&base_request, &id, &control)?
            || crate::weld::is_weld(&base_request, &id, &control)?
        {
            continue;
        } else {
            // Preserve non-part/missing elements so `copy_element` produces the exact refusal.
            part_sources.push(id);
        }
    }
    if part_sources.is_empty() {
        let first = unique_sources.first().copied().ok_or_else(not_found)?;
        let fallback_new = match &request.new_ids {
            Some(ids) => ids.first().copied(),
            None => None,
        };
        let fallback_new = match fallback_new {
            Some(id) => id,
            None => ModelElementId::from_uuid(derived_selection_uuid(
                request.op_id,
                b"fallback_part",
                0,
            )?),
        };
        let single = copy_element(
            store,
            &CopyRequest {
                op_id: request.op_id,
                revision_id: request.revision_id,
                actor: request.actor.clone(),
                project: request.project,
                workspace: request.workspace,
                command: CopyElement {
                    source_id: first,
                    new_id: fallback_new,
                    name: request.name.clone(),
                    offset_mm,
                },
            },
            hook,
        )?;
        return Ok(CopiedSelection {
            replayed: single.replayed,
            elements: vec![single.element],
            bolt_groups: Vec::new(),
            revision: single.revision,
            footprint: single.footprint,
            changed_layers: single.changed_layers,
        });
    }

    if let Some(ids) = &request.new_ids
        && ids.len() != part_sources.len()
    {
        return Err(CommandError::new(
            ErrorCode::InvalidArgument,
            "new_ids",
            "explicit new_ids must match the number of copied parts",
        )
        .into());
    }

    let source_set: std::collections::BTreeSet<ModelElementId> =
        part_sources.iter().copied().collect();
    let dependent_groups: Vec<crate::bolt::BoltGroupView> = crate::bolt::bolt_groups(store)?
        .into_iter()
        .filter(|g| !g.parts.is_empty() && g.parts.iter().all(|p| source_set.contains(p)))
        .collect();

    if part_sources.len() == 1 && dependent_groups.is_empty() && turned.is_none() {
        let source_id = part_sources
            .first()
            .copied()
            .ok_or_else(|| integrity("single-part selection is empty"))?;
        let new_id = match &request.new_ids {
            Some(ids) => ids
                .first()
                .copied()
                .ok_or_else(|| integrity("single-part new_ids is empty"))?,
            None => {
                ModelElementId::from_uuid(derived_selection_uuid(request.op_id, b"part_id", 0)?)
            }
        };
        let single = copy_element(
            store,
            &CopyRequest {
                op_id: request.op_id,
                revision_id: request.revision_id,
                actor: request.actor.clone(),
                project: request.project,
                workspace: request.workspace,
                command: CopyElement {
                    source_id,
                    new_id,
                    name: request.name.clone(),
                    offset_mm,
                },
            },
            hook,
        )?;
        return Ok(CopiedSelection {
            replayed: single.replayed,
            elements: vec![single.element],
            bolt_groups: Vec::new(),
            revision: single.revision,
            footprint: single.footprint,
            changed_layers: single.changed_layers,
        });
    }

    let new_ids = (0..part_sources.len())
        .map(|index| match &request.new_ids {
            Some(ids) => ids
                .get(index)
                .copied()
                .ok_or_else(|| integrity("missing explicit new_id")),
            None => Ok(ModelElementId::from_uuid(derived_selection_uuid(
                request.op_id,
                b"part_id",
                index,
            )?)),
        })
        .collect::<Result<Vec<_>, Refusal>>()?;
    let turn = |index: usize, new_id: ModelElementId, patch: &ElementPatch| {
        Ok::<_, Refusal>(UpdateRequest {
            op_id: OpId::from_uuid(derived_selection_uuid(request.op_id, b"turn_op", index)?),
            revision_id: RevisionId::from_uuid(derived_selection_uuid(
                request.op_id,
                b"turn_rev",
                index,
            )?),
            actor: request.actor.clone(),
            project: request.project,
            workspace: request.workspace,
            command: UpdateElement {
                target_id: new_id,
                patch: patch.clone(),
            },
        })
    };
    if let Some(patch) = &turned {
        let mut commands = Vec::with_capacity(new_ids.len() * 2);
        for (index, (&source_id, &new_id)) in part_sources.iter().zip(&new_ids).enumerate() {
            let copy = CopyElement {
                source_id,
                new_id,
                name: request.name.clone(),
                offset_mm,
            };
            let edit = turn(index, new_id, patch)?;
            commands.push((
                OpId::from_uuid(derived_selection_uuid(request.op_id, b"part_op", index)?),
                copy.content_fingerprint()?,
            ));
            commands.push((edit.op_id, edit.command.content_fingerprint()?));
        }
        if let Some(revision) = replayed_batch(store, &head, &commands)? {
            let elements = new_ids
                .iter()
                .map(|id| {
                    PartRecord::find(&plates, &members, *id)
                        .ok_or_else(|| integrity("replayed element is absent from the head"))
                })
                .collect::<Result<Vec<_>, Refusal>>()?;
            let bolt_groups = (0..dependent_groups.len())
                .map(|index| {
                    derived_selection_uuid(request.op_id, b"bolt_id", index)
                        .map(ModelElementId::from_uuid)
                })
                .collect::<Result<Vec<_>, Refusal>>()?;
            return Ok(CopiedSelection {
                replayed: true,
                elements,
                bolt_groups,
                revision,
                footprint: None,
                changed_layers: Vec::new(),
            });
        }
    }

    let mut owned_batch = if session::draft::is_open() {
        None
    } else {
        let mut session = crate::batch::BatchSession::new(store);
        session.open()?;
        Some(session)
    };

    let mut all_replayed = true;
    let mut copied_map = std::collections::BTreeMap::new();
    let mut copied_ids = Vec::with_capacity(part_sources.len());
    let mut initial_elements = Vec::with_capacity(part_sources.len());
    for (index, (&source_id, &new_id)) in part_sources.iter().zip(&new_ids).enumerate() {
        let sub_op = OpId::from_uuid(derived_selection_uuid(request.op_id, b"part_op", index)?);
        let sub_rev =
            RevisionId::from_uuid(derived_selection_uuid(request.op_id, b"part_rev", index)?);
        let copied = copy_element(
            store,
            &CopyRequest {
                op_id: sub_op,
                revision_id: sub_rev,
                actor: request.actor.clone(),
                project: request.project,
                workspace: request.workspace,
                command: CopyElement {
                    source_id,
                    new_id,
                    name: request.name.clone(),
                    offset_mm,
                },
            },
            &mut beamcraft_host::revision::NoFault,
        )?;
        all_replayed &= copied.replayed;
        if let Some(patch) = &turned {
            update_element(
                store,
                &turn(index, new_id, patch)?,
                &mut beamcraft_host::revision::NoFault,
            )?;
        }
        copied_map.insert(source_id, copied.element.id());
        copied_ids.push(copied.element.id());
        initial_elements.push(copied.element);
    }

    let mut copied_bolt_groups = Vec::with_capacity(dependent_groups.len());
    for (index, group) in dependent_groups.iter().enumerate() {
        let definition = group
            .spec
            .fastener
            .map(|digest| {
                definitions.get(&digest).ok_or_else(|| {
                    integrity("a committed bolt group's fastener definition is missing")
                })
            })
            .transpose()?;
        let mapped_parts = group
            .parts
            .iter()
            .map(|p| {
                copied_map
                    .get(p)
                    .copied()
                    .ok_or_else(|| integrity("dependent bolt group part missing from copy map"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let new_group_id =
            ModelElementId::from_uuid(derived_selection_uuid(request.op_id, b"bolt_id", index)?);
        let sub_op = OpId::from_uuid(derived_selection_uuid(request.op_id, b"bolt_op", index)?);
        let sub_rev =
            RevisionId::from_uuid(derived_selection_uuid(request.op_id, b"bolt_rev", index)?);
        let mut inputs = group.spec.stored_inputs(mapped_parts, &definitions)?;
        request.transform.carry_group(&mut inputs)?;
        let created = crate::bolt::create_bolt_group(
            store,
            &crate::CommandContext {
                op_id: sub_op,
                revision_id: sub_rev,
                actor: request.actor.clone(),
                project: request.project,
                workspace: request.workspace,
            },
            &steel::model::command::CreateBoltGroup {
                new_id: new_group_id,
                name: group.name.clone(),
                inputs,
            },
            definition,
            &mut beamcraft_host::revision::NoFault,
        )?;
        all_replayed &= created.replayed;
        copied_bolt_groups.push(new_group_id);
    }

    let (replayed, revision) = if let Some(mut session) = owned_batch.take() {
        if all_replayed {
            session.abandon();
            let current_head = head
                .as_ref()
                .ok_or_else(|| integrity("replayed selection copy has no head revision"))?;
            (true, summarize(current_head.info()))
        } else {
            let batch_control = beamcraft_host::control::Control::new(
                Some(120_000),
                beamcraft_host::control::Cancellation::default(),
            )
            .map_err(|error| Refusal::new(error.code, error.message()))?;
            let committed =
                session.commit(request.op_id, &request.revision_id, &batch_control, hook)?;
            (
                matches!(
                    committed.committed.outcome,
                    beamcraft_host::revision::CommitOutcome::Replayed
                ),
                summarize(&committed.committed.info),
            )
        }
    } else {
        let (_, draft_base) = load_base(store, &request.project, &request.workspace)?;
        (
            all_replayed,
            RevisionSummary {
                revision_id: request.revision_id.to_string(),
                manifest_digest: draft_base.digest,
                sequence: 0,
                details: None,
            },
        )
    };

    let elements = if copied_bolt_groups.is_empty() && turned.is_none() {
        initial_elements
    } else {
        let (_, post_base) = load_base(store, &request.project, &request.workspace)?;
        let post_req = open_base(&post_base)?;
        let mut reader = Reader::default();
        let opened = reader.open(post_req, &control)?;
        let decoded = decode(&reader, &opened, &control)?;
        let (post_plates, post_members) = evaluate_decoded(&decoded)?;
        copied_ids
            .iter()
            .map(|&id| {
                PartRecord::find(&post_plates, &post_members, id)
                    .ok_or_else(|| integrity("copied part is absent after selection commit"))
            })
            .collect::<Result<Vec<_>, _>>()?
    };

    Ok(CopiedSelection {
        replayed,
        elements,
        bolt_groups: copied_bolt_groups,
        revision,
        footprint: None,
        changed_layers: Vec::new(),
    })
}

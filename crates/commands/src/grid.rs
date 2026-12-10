// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! T01 grid commands through the atomic revision pipeline and verified USD records.
use crate::assembly::read_prims;
use crate::coordination::{pinned_owns_element, pinned_prims_of};
use crate::plate::{check_footprint, prior_op_with, replay_summary};
use crate::publication::{PublishRequest, changed_layers, publish_revision};
use beamcraft_engine::footprint::Footprint;
use beamcraft_host::revision::{CommitHook, CommitOutcome, Revision, RevisionError, RevisionStore};
use beamcraft_layer_engine::authored::{
    Change, Element, Prepare, Shape, grid as storage, schema_identity, validate_layers,
};
use beamcraft_layer_engine::{Control, OpenRequest, Prim, Reader};
use beamcraft_model::command::{CommandError, CreateGrid};
use beamcraft_model::descriptor::ConnectionRecord;
use beamcraft_model::error::ErrorCode;
use beamcraft_model::grid::Grid;
use beamcraft_model::id::{ConnectionId, ElementId};
use session::Refusal;
use session::pipeline::{
    Base, RevisionSummary, base_of, control, host_uuid, integrity, load_base, open_base, summarize,
};
use std::collections::{BTreeMap, BTreeSet};
use steel::engine::transaction::PriorOp;

pub mod input;

/// Trusted context for a grid creation, using the same identities as level creation.
pub type GridContext = crate::level::LevelContext;

/// The committed or replayed result of a grid creation.
#[derive(Debug, Clone, PartialEq)]
pub struct GridChange {
    /// Whether the operation was already committed.
    pub replayed: bool,
    /// Revision holding the result.
    pub revision: RevisionSummary,
    /// Declared writes, absent on replay.
    pub footprint: Option<Footprint>,
    /// Layers whose bytes changed.
    pub changed_layers: Vec<String>,
    /// The verified grids at the resulting head.
    pub grids: Vec<Grid>,
}
fn guide_change(grid: &Grid) -> Result<Change, Refusal> {
    let mesh = beamcraft_engine::grid_geometry::guide_mesh(grid)?;
    Ok(Change::Mesh(beamcraft_layer_engine::authored::Mesh {
        id: grid.id.to_string(),
        shape_key: mesh.digest,
        points_mm: mesh.points_mm,
        face_counts: mesh.face_counts,
        indices: mesh.indices,
        quantities: None,
        reduced: None,
        proxy: None,
        axis: None,
    }))
}
pub(crate) fn snapshot(request: OpenRequest, c: &Control) -> Result<Vec<Prim>, Refusal> {
    validate_layers(request.clone(), schema_identity()?, c)?;
    let mut reader = Reader::default();
    let opened = reader.open(request, c)?;
    read_prims(&reader, &opened.context, c)
}
/// Grids of the verified head, in identity order. Empty for a store with no revision.
pub fn grids(store: &RevisionStore) -> Result<Vec<Grid>, Refusal> {
    let revision = match store.open() {
        Ok(r) => r,
        Err(RevisionError::NoRevision) => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    Ok(storage::read_grids(&snapshot(
        open_base(&base_of(&revision)?)?,
        &control(),
    )?)?)
}
/// Grids pinned to an already inspected immutable revision sequence.
pub fn grids_at(store: &RevisionStore, sequence: u64) -> Result<Vec<Grid>, Refusal> {
    let revision = store.open_at(sequence)?;
    Ok(storage::read_grids(&snapshot(
        open_base(&base_of(&revision)?)?,
        &control(),
    )?)?)
}

/// The refusal for a write aimed at a pinned coordination grid: its bytes are foreign
/// (PC-OWN-002, T01 §9), so no workspace authority of this store can admit the edit.
fn foreign_pinned(message: &'static str) -> Refusal {
    Refusal {
        rule_id: Some("PC-OWN-002"),
        code: ErrorCode::ForeignReadOnly,
        message,
    }
}

/// Parses the pinned form of a grid selector: `CONNECTION:GRID`, two UUIDv7 identities, the
/// coordination connection and the GridId (T01 §9: a pinned grid is identified as
/// `(project, GridId)`). Any other colon form is refused, never silently read locally.
pub fn pinned_selector(selector: &str) -> Result<Option<(ConnectionId, ElementId)>, Refusal> {
    let Some((connection, grid)) = selector.split_once(':') else {
        return Ok(None);
    };
    const BAD: &str = "a pinned grid selector is CONNECTION:GRID, two UUIDv7 identities";
    let bad = || Refusal {
        rule_id: None,
        code: ErrorCode::InvalidArgument,
        message: BAD,
    };
    let connection = ConnectionId::parse(connection).map_err(|_| bad())?;
    let grid = ElementId::parse(grid).map_err(|_| bad())?;
    Ok(Some((connection, grid)))
}

/// The verified grids of one connection's pinned source revision, with the connection record
/// (for its declared frame placement). Read-only use; the records live in the source frame.
pub(crate) fn pinned_grids_at(
    revision: &Revision,
    connection: ConnectionId,
) -> Result<(ConnectionRecord, Vec<Grid>), Refusal> {
    let (record, prims) = pinned_prims_of(revision, connection)?;
    Ok((record, storage::read_grids(&prims)?))
}

/// The verified grids of a pinned coordination connection at the verified head.
pub fn pinned_grids(
    store: &RevisionStore,
    connection: ConnectionId,
) -> Result<(ConnectionRecord, Vec<Grid>), Refusal> {
    pinned_grids_at(&store.open().map_err(Refusal::from)?, connection)
}

/// The parent-frame plan point of a pinned grid intersection: the source-frame point mapped
/// by the connection's declared rigid placement (PC-FRAME-001). A connection without a
/// placement is an explicit unknown alignment, never identity.
pub fn pinned_grid_point(
    record: &ConnectionRecord,
    grid: &Grid,
    first: &str,
    second: &str,
) -> Result<[f64; 2], Refusal> {
    let [x, y] = beamcraft_engine::grid_query::grid_point(grid, first, second)?;
    let placement = record.placement.ok_or(Refusal {
        rule_id: Some("PC-FRAME-001"),
        code: ErrorCode::DependencyUnavailable,
        message: "the connection has no declared placement (unknown alignment)",
    })?;
    let mapped = placement.apply_point([x, y, 0.0]).map_err(Refusal::from)?;
    Ok([mapped[0], mapped[1]])
}
/// Whether a verified snapshot has this owned grid identity.
pub(crate) fn is_grid(request: &OpenRequest, id: &ElementId, c: &Control) -> Result<bool, Refusal> {
    Ok(storage::read_grids(&snapshot(request.clone(), c)?)?
        .iter()
        .any(|g| g.id == *id))
}
fn replay(
    store: &RevisionStore,
    context: &GridContext,
    fingerprint: beamcraft_model::digest::ContentDigest,
) -> Result<Option<GridChange>, Refusal> {
    let (head, base) = load_base(store, &context.project, &context.workspace)?;
    let op = host_uuid(&context.op_id.to_string())?;
    let (prior, recorded) = prior_op_with(store, &op, || Ok(fingerprint))?;
    if let PriorOp::Accepted { .. } = prior {
        let Some((_, sequence, _)) = &recorded else {
            return Err(integrity("accepted grid operation has no revision"));
        };
        let revision = store.open_at(*sequence)?;
        let evidence = crate::command_evidence::read(&revision)?
            .ok_or_else(|| integrity("grid operation has no request evidence"))?;
        if evidence.fingerprint != fingerprint {
            return Err(CommandError::new(
                ErrorCode::OpIdReuse,
                "op_id",
                "operation id was accepted with different content",
            )
            .into());
        }
        return Ok(Some(GridChange {
            replayed: true,
            revision: replay_summary(&head, recorded)?,
            footprint: None,
            changed_layers: Vec::new(),
            grids: storage::read_grids(&snapshot(open_base(&base)?, &control())?)?,
        }));
    }
    Ok(None)
}
/// Create a grid atomically, or replay the exact prior creation under the same operation id.
pub fn create_grid(
    store: &RevisionStore,
    context: &GridContext,
    command: &CreateGrid,
    hook: &mut dyn CommitHook,
) -> Result<GridChange, Refusal> {
    command.validate_arguments()?;
    let fingerprint = command.content_fingerprint()?;
    commit_grid(store, context, command, fingerprint, None, hook)
}
fn commit_grid(
    store: &RevisionStore,
    context: &GridContext,
    command: &CreateGrid,
    fingerprint: beamcraft_model::digest::ContentDigest,
    source: Option<&Grid>,
    hook: &mut dyn CommitHook,
) -> Result<GridChange, Refusal> {
    if let Some(replayed) = replay(store, context, fingerprint)? {
        return Ok(replayed);
    }
    let c = control();
    let (_, base) = load_base(store, &context.project, &context.workspace)?;
    let before: BTreeMap<String, _> = base
        .assets
        .iter()
        .map(|a| (a.name.clone(), a.digest))
        .collect();
    let request = open_base(&base)?;
    let prims = snapshot(request.clone(), &c)?;
    let model = storage::read_grids(&prims)?;
    let Base {
        project,
        workspace,
        generation: base_generation,
        expected,
        ..
    } = base;
    let op_host = host_uuid(&context.op_id.to_string())?;
    let elements = prims
        .iter()
        .filter_map(|p| p.element_id.as_deref())
        .map(ElementId::parse)
        .collect::<Result<BTreeSet<_>, _>>()
        .map_err(|_| integrity("invalid element identity"))?;
    let mut footprint = beamcraft_engine::grid::create(command, &model, &elements)?;
    if let Some(source) = source {
        if model.iter().find(|g| g.id == source.id) != Some(source) {
            return Err(CommandError::new(
                ErrorCode::BaseRevisionMismatch,
                "source_id",
                "source grid changed during copy",
            )
            .into());
        }
        let mut reads = footprint.reads().iter().copied().collect::<Vec<_>>();
        reads.extend(
            [
                beamcraft_engine::footprint::Group::Lifecycle,
                beamcraft_engine::footprint::Group::ShapeInputs,
                beamcraft_engine::footprint::Group::Placement,
                beamcraft_engine::footprint::Group::Label,
            ]
            .into_iter()
            .map(|group| beamcraft_engine::footprint::Entry {
                target: beamcraft_engine::footprint::Target::Element(source.id),
                group,
            }),
        );
        footprint = Footprint::from_entries(
            &reads,
            &footprint.writes().iter().copied().collect::<Vec<_>>(),
        )?;
    }
    let schema = schema_identity()?;
    let (mut author, opened) = crate::scope::open_author(store, request, true, schema, &c)?;
    let prepared = author.prepare(
        Prepare {
            context: opened.context.clone(),
            op_id: context.op_id.to_string(),
            actor: context.actor.to_string(),
            schema,
            resources: Vec::new(),
            changes: vec![
                Change::Create(Element {
                    id: command.grid.id.to_string(),
                    name: command.grid.name.clone(),
                    shape: Shape::Grid(command.grid.clone()),
                    placement: storage::placement(&command.grid),
                    material: None,
                }),
                guide_change(&command.grid)?,
            ],
        },
        &c,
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
        return Err(integrity("unseen grid creation reported as replayed"));
    }
    Ok(GridChange {
        replayed: false,
        revision: summarize(&committed.info),
        footprint: Some(footprint),
        changed_layers,
        grids: grids(store)?,
    })
}

/// Copy one grid independently, preserving expressions and labels and replacing every identity.
pub fn copy_grid(
    store: &RevisionStore,
    context: &GridContext,
    request: &beamcraft_model::grid::CopyGrid,
    hook: &mut dyn CommitHook,
) -> Result<GridChange, Refusal> {
    let fingerprint = request.content_fingerprint()?;
    if let Some(replayed) = replay(store, context, fingerprint)? {
        return Ok(replayed);
    }
    let source = match grids(store)?
        .into_iter()
        .find(|g| g.id == request.source_id)
    {
        Some(grid) => grid,
        None if pinned_owns_element(store, &request.source_id)? => {
            return Err(foreign_pinned(
                "the source grid belongs to a pinned coordination project and is read-only",
            ));
        }
        None => {
            return Err(CommandError::new(
                ErrorCode::NotFound,
                "source_id",
                "source grid not found",
            )
            .into());
        }
    };
    let mut copy = source.clone();
    copy.id = request.new_id;
    if let Some(name) = &request.name {
        copy.name = name.clone();
    }
    let [dx, dy] = request.offset_mm;
    let [x, y] = copy.translation_mm;
    copy.translation_mm = [x + dx, y + dy];
    if request.new_axis_ids.len() != source.axis_ids().count() {
        return Err(CommandError::new(
            ErrorCode::InvalidArgument,
            "new_axis_ids",
            "copy axis id count disagrees with the source",
        )
        .into());
    }
    let mut ids = request.new_axis_ids.iter().copied();
    for family in [&mut copy.u, &mut copy.v] {
        match family {
            beamcraft_model::grid::GridFamily::Regular(f) => {
                for id in &mut f.axis_ids {
                    *id = ids
                        .next()
                        .ok_or_else(|| integrity("copy axis id missing"))?;
                }
            }
            beamcraft_model::grid::GridFamily::Drawn(lines) => {
                for line in lines {
                    line.axis_id = ids
                        .next()
                        .ok_or_else(|| integrity("copy axis id missing"))?;
                }
            }
        }
    }
    copy.validate()?;
    commit_grid(
        store,
        context,
        &CreateGrid { grid: copy },
        fingerprint,
        Some(&source),
        hook,
    )
}

/// Apply one atomic line edit, with index-backed ownership and incoming-reference guards.
pub fn edit_grid(
    store: &RevisionStore,
    context: &GridContext,
    request: &beamcraft_model::grid_edit::GridLineEditRequest,
    hook: &mut dyn CommitHook,
) -> Result<GridChange, Refusal> {
    mutate_grid(
        store,
        context,
        request.target_id,
        request.content_fingerprint()?,
        |source, used, refs| beamcraft_engine::grid_edit::edit(request, source, used, refs),
        hook,
    )
}

/// Atomically update regular families and the grid's label/frame, preserving kept axes by label.
pub fn update_grid(
    store: &RevisionStore,
    context: &GridContext,
    request: &beamcraft_model::grid_update::UpdateGrid,
    hook: &mut dyn CommitHook,
) -> Result<GridChange, Refusal> {
    mutate_grid(
        store,
        context,
        request.target_id,
        request.content_fingerprint()?,
        |source, used, refs| beamcraft_engine::grid_update::update(request, source, used, refs),
        hook,
    )
}
/// The grid's axes count as referenced — every axis removal and grid update refuses with
/// `GRID_IN_USE` — exactly when another element's relationship targets the grid through the
/// element index (the seam a discipline hook writes its relationships with, T01 GR-N14).
/// A frame-following binding (`bim:followsGrid`, T01.8) references the grid's frame, never a
/// line, so it never pins an axis; the delete guard answers to every relationship, bindings
/// included. A store where nothing pins the grid references nothing.
fn referenced_axes(
    index: &beamcraft_layer_engine::index::ElementIndex,
    id: &beamcraft_layer_engine::index::ElementId,
    source: &Grid,
) -> Result<BTreeSet<ElementId>, Refusal> {
    let pins_lines = index
        .delete_blockers(id)?
        .iter()
        .any(|link| link.name != "bim:followsGrid");
    if pins_lines {
        Ok(source.axis_ids().collect())
    } else {
        Ok(BTreeSet::new())
    }
}

fn mutate_grid(
    store: &RevisionStore,
    context: &GridContext,
    target_id: ElementId,
    fingerprint: beamcraft_model::digest::ContentDigest,
    decide: impl FnOnce(
        &Grid,
        &BTreeSet<ElementId>,
        &BTreeSet<ElementId>,
    ) -> Result<beamcraft_engine::grid_edit::EditedGrid, CommandError>,
    hook: &mut dyn CommitHook,
) -> Result<GridChange, Refusal> {
    if let Some(replayed) = replay(store, context, fingerprint)? {
        return Ok(replayed);
    }
    let c = control();
    let (_, base) = load_base(store, &context.project, &context.workspace)?;
    let before: BTreeMap<String, _> = base
        .assets
        .iter()
        .map(|a| (a.name.clone(), a.digest))
        .collect();
    let base_request = open_base(&base)?;
    let prims = snapshot(base_request.clone(), &c)?;
    let model = storage::read_grids(&prims)?;
    // A pinned coordination grid is foreign bytes: its refusal precedes every scope decision,
    // because no authority of this store can reach another project's content (PC-OWN-002).
    if model.iter().all(|g| g.id != target_id) && pinned_owns_element(store, &target_id)? {
        return Err(foreign_pinned(
            "the target grid belongs to a pinned coordination project and is read-only",
        ));
    }
    let schema = schema_identity()?;
    let (mut author, opened) = crate::scope::open_author(store, base_request, true, schema, &c)?;
    let index = author.element_index(&opened.context, &c)?;
    let id = beamcraft_layer_engine::index::ElementId::parse(&target_id.to_string())?;
    author.authorize_write(&index, &id, &c)?;
    let source = model
        .iter()
        .find(|g| g.id == target_id)
        .ok_or(CommandError::new(
            ErrorCode::UnsupportedProperty,
            "target_id",
            "target is not a supported grid",
        ))?;
    let mut used = prims
        .iter()
        .filter_map(|p| p.element_id.as_deref())
        .map(ElementId::parse)
        .collect::<Result<BTreeSet<_>, _>>()
        .map_err(|_| integrity("invalid element identity"))?;
    used.extend(model.iter().flat_map(|g| g.axis_ids()));
    let referenced = referenced_axes(&index, &id, source)?;
    let edited = decide(source, &used, &referenced)?;
    let mut attributes = edited.grid.clone();
    attributes.name = source.name.clone();
    attributes.translation_mm = source.translation_mm;
    attributes.orientation_zw = source.orientation_zw;
    let mut changes = vec![
        Change::Grid {
            id: target_id.to_string(),
            grid: attributes,
        },
        guide_change(&edited.grid)?,
    ];
    if source.name != edited.grid.name {
        changes.push(Change::Label {
            id: target_id.to_string(),
            name: edited.grid.name.clone(),
        });
    }
    if source.translation_mm != edited.grid.translation_mm
        || source.orientation_zw != edited.grid.orientation_zw
    {
        changes.push(Change::Placement {
            id: target_id.to_string(),
            placement: storage::placement(&edited.grid),
        });
    }
    let prepared = author.prepare(
        Prepare {
            context: opened.context.clone(),
            op_id: context.op_id.to_string(),
            actor: context.actor.to_string(),
            schema,
            resources: Vec::new(),
            changes,
        },
        &c,
    )?;
    check_footprint(&prepared, &edited.footprint)?;
    let changed_layers = changed_layers(&prepared, &before);
    let Base {
        project,
        workspace,
        generation: base_generation,
        expected,
        ..
    } = base;
    let committed = publish_revision(
        store,
        &PublishRequest {
            footprint: &edited.footprint,
            fingerprint,
            prepared: &prepared,
            schema,
            project: &project,
            workspace: &workspace,
            revision_id: &context.revision_id,
            op: host_uuid(&context.op_id.to_string())?,
            base_generation,
            expected: &expected,
        },
        hook,
    )?;
    if committed.outcome == CommitOutcome::Replayed {
        return Err(integrity("unseen grid edit reported as replayed"));
    }
    Ok(GridChange {
        replayed: false,
        revision: summarize(&committed.info),
        footprint: Some(edited.footprint),
        changed_layers,
        grids: grids(store)?,
    })
}

/// Resolve a non-magnetic placement point from a grid address and explicit height source.
/// Accepted retries read the immutable revision of that operation before consulting today's grids.
pub fn resolve_placement(
    store: &RevisionStore,
    op: &beamcraft_model::id::OpId,
    address: &str,
    z: Option<f64>,
    level: Option<ElementId>,
    offset: f64,
) -> Result<[f64; 3], Refusal> {
    use beamcraft_host::ledger::Outcome;
    let bad = || {
        CommandError::new(
            ErrorCode::InvalidArgument,
            "grid.placement",
            "grid placement needs an address and exactly one height source",
        )
    };
    if address.len() > 512 || z.is_some() == level.is_some() || (z.is_some() && offset != 0.0) {
        return Err(bad().into());
    }
    if z.is_some_and(|v| !v.is_finite()) || !offset.is_finite() {
        return Err(
            CommandError::new(ErrorCode::NonFiniteNumber, "z", "height is not finite").into(),
        );
    }
    // The labels follow the last colon: labels never contain one, and a selector with a
    // colon is the pinned `CONNECTION:GRID` form.
    let (selector, labels) = address.rsplit_once(':').ok_or_else(bad)?;
    if labels.contains(':') {
        return Err(bad().into());
    }
    let (first, second) = labels
        .split_once(',')
        .filter(|(_, b)| !b.contains(','))
        .ok_or_else(bad)?;
    let revision = match store.query_outcome(&host_uuid(&op.to_string())?)? {
        Outcome::Committed { sequence, .. } => {
            let revision = store.open_at(sequence)?;
            crate::command_evidence::read(&revision)?
                .ok_or_else(|| integrity("accepted placement has no command evidence"))?;
            revision
        }
        Outcome::Unknown => {
            return Err(CommandError::new(
                ErrorCode::OutcomeUnknown,
                "op_id",
                "operation outcome is uncertain",
            )
            .into());
        }
        Outcome::NotFound | Outcome::Aborted { .. } => store.open()?,
    };
    let request = open_base(&base_of(&revision)?)?;
    // A pinned coordination grid answers in the parent frame: the source-frame intersection
    // mapped by the connection's declared placement (T01 §9, PC-FRAME-001). The height stays
    // the caller's (a grid has no elevation), and the stored command keeps plain coordinates.
    let [x, y] = match pinned_selector(selector)? {
        Some((connection, grid_id)) => {
            let (record, pinned) = pinned_grids_at(&revision, connection)?;
            let grid = pinned
                .iter()
                .find(|g| g.id == grid_id)
                .ok_or(CommandError::new(
                    ErrorCode::NotFound,
                    "grid",
                    "the pinned coordination project has no such grid",
                ))?;
            pinned_grid_point(&record, grid, first, second)?
        }
        None => {
            let grids = storage::read_grids(&snapshot(request.clone(), &control())?)?;
            let grid = beamcraft_engine::grid_query::resolve_grid(&grids, selector)?;
            beamcraft_engine::grid_query::grid_point(grid, first, second)?
        }
    };
    let z = match (z, level) {
        (Some(z), None) => z,
        (None, Some(id)) => {
            crate::level::model_of(&request, &control())?
                .level(&id)
                .ok_or_else(|| CommandError::new(ErrorCode::NotFound, "level", "level not found"))?
                .elevation_mm
                + offset
        }
        _ => return Err(bad().into()),
    };
    if !z.is_finite() {
        return Err(
            CommandError::new(ErrorCode::NonFiniteNumber, "z", "height is not finite").into(),
        );
    }
    Ok([x, y, z])
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

    use super::*;
    use beamcraft_layer_engine::{Asset, Budgets, Cancellation, Identity, Profile};
    use beamcraft_model::digest::{ContentDigest, Sha256};
    use beamcraft_model::grid::{DrawnGridLine, GridFamily};
    use std::time::{Duration, Instant};

    const GRID: &str = "0199e7a0-0000-7000-8000-000000000011";
    const OTHER: &str = "0199e7a0-0000-7000-8000-000000000012";

    const HEADER: &str = "#usda 1.0\n(metersPerUnit = 0.001\nupAxis = \"Z\")\n";

    fn control() -> Control {
        Control {
            cancellation: Cancellation::default(),
            deadline: Instant::now() + Duration::from_secs(90),
        }
    }

    fn digest(bytes: &[u8]) -> ContentDigest {
        Sha256::digest(bytes).unwrap()
    }

    fn prim(id: &str, extra: &str) -> String {
        format!(
            " def Xform \"PRT_{}\" {{ custom string bim:id = \"{}\"\n{} }}\n",
            id.replace('-', ""),
            id,
            extra
        )
    }

    fn scene(other_extra: &str) -> String {
        let world = format!(
            "def Xform \"World\" {{ def Scope \"Steel\" {{ def Scope \"Parts\" {{\n{}{}\n}} }} }}",
            prim(GRID, ""),
            prim(OTHER, other_extra)
        );
        format!("{HEADER}{world}\n")
    }

    fn index_of(body: &str) -> beamcraft_layer_engine::index::ElementIndex {
        let bytes = body.as_bytes().to_vec();
        let mut request = OpenRequest {
            identity: Identity {
                project: GRID.into(),
                workspace: "0199e7a0-0000-7000-8000-000000000002".into(),
                revision: digest(b"gr-n14"),
                generation: 1,
            },
            root: "root.usda".into(),
            owned_layers: ["root.usda".to_owned()].into(),
            assets: vec![Asset {
                name: "root.usda".into(),
                digest: digest(&bytes),
                bytes,
            }],
            manifest: digest(b"pending"),
            backend: beamcraft_layer_engine::BACKEND,
            profile: Profile::StaticLocal,
            budgets: Budgets::FIRST_SLICE,
        };
        request.manifest = request.manifest_digest().unwrap();
        let mut reader = Reader::default();
        let opened = reader.open(request, &control()).unwrap();
        reader.element_index(&opened.context, &control()).unwrap()
    }

    fn grid_record() -> Grid {
        let axis = |text: &str| ElementId::parse(text).unwrap();
        let line = |axis_id: ElementId, label: &str| DrawnGridLine {
            axis_id,
            label: label.into(),
            start_mm: [0.0, 0.0],
            end_mm: [6000.0, 0.0],
        };
        Grid {
            id: axis(GRID),
            name: "Grid 1".into(),
            translation_mm: [0.0, 0.0],
            orientation_zw: [0.0, 1.0],
            u: GridFamily::Drawn(vec![
                line(axis("0199e7a0-0000-7000-8000-000000000013"), "A"),
                line(axis("0199e7a0-0000-7000-8000-000000000014"), "B"),
            ]),
            v: GridFamily::Drawn(vec![line(
                axis("0199e7a0-0000-7000-8000-000000000015"),
                "C",
            )]),
        }
    }

    fn grid_element_id() -> beamcraft_layer_engine::index::ElementId {
        beamcraft_layer_engine::index::ElementId::parse(GRID).unwrap()
    }

    /// GR-N14 over the real bounded reader: an element relationship that targets the grid
    /// prim references every axis of the model record, and the engine guard refuses a
    /// removal with `GRID_IN_USE`; nothing targeting the grid references nothing.
    #[test]
    fn a_relationship_targeting_the_grid_references_every_axis_and_blocks_removal() {
        let grid = grid_record();
        let link = format!(
            "custom rel bim:test:to = </World/Steel/Parts/PRT_{}>",
            GRID.replace('-', "")
        );
        let targeted = index_of(&scene(&link));
        let referenced = referenced_axes(&targeted, &grid_element_id(), &grid).unwrap();
        assert_eq!(referenced, grid.axis_ids().collect::<BTreeSet<_>>());

        let untouched = index_of(&scene(""));
        assert!(
            referenced_axes(&untouched, &grid_element_id(), &grid)
                .unwrap()
                .is_empty()
        );

        let request = beamcraft_model::grid_edit::GridLineEditRequest {
            target_id: grid.id,
            edit: beamcraft_model::grid_edit::GridLineEdit::Remove {
                axis_id: ElementId::parse("0199e7a0-0000-7000-8000-000000000013").unwrap(),
            },
        };
        let used = BTreeSet::new();
        let error =
            beamcraft_engine::grid_edit::edit(&request, &grid, &used, &referenced).unwrap_err();
        assert_eq!(error.code, ErrorCode::DependencyConflict);
    }

    /// T01.8 over the real bounded reader: a frame-following binding references the grid's
    /// frame, not a line, so it never pins an axis; any other relationship still does.
    #[test]
    fn a_frame_following_binding_never_pins_a_line() {
        let grid = grid_record();
        let id = grid_element_id();
        let binding = format!(
            "custom rel bim:followsGrid = </World/Steel/Parts/PRT_{}>",
            GRID.replace('-', "")
        );
        let bound = index_of(&scene(&binding));
        assert!(referenced_axes(&bound, &id, &grid).unwrap().is_empty());
        let other = format!(
            "custom rel bim:test:to = </World/Steel/Parts/PRT_{}>",
            GRID.replace('-', "")
        );
        let pinned = index_of(&scene(&other));
        assert_eq!(
            referenced_axes(&pinned, &id, &grid).unwrap(),
            grid.axis_ids().collect::<BTreeSet<_>>()
        );
    }
}

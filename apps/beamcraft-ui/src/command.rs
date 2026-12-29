// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Supervised typed model operations for native tools.

use crate::edit::{Edit, EditKind, Edited, ElementInfo, Ray};
use crate::props::{Details, PropertyEdit};
use crate::publish::{Published, Status};
use crate::tools::{Created, Prepared, ToolError};
use beamcraft_engine::ViewSnapshot;
use beamcraft_engine::query::pick::SelectionFilter;
use beamcraft_host::control::{Cancellation, Control};
use beamcraft_model::id::ElementId;
use std::path::Path;

/// Commits a prepared part through the model worker.
pub fn commit(worker: &Path, prepared: Prepared) -> Result<Created, ToolError> {
    let control = control_for(Cancellation::default())?;
    let part = beamcraft_commands::worker::create_part_at(worker, prepared.request, &control)?;
    Ok(Created::from_part(prepared.kind, part))
}

/// Runs one reviewed part edit or history step through the model worker.
pub fn commit_edit(worker: &Path, edit: Edit) -> Result<Edited, ToolError> {
    use beamcraft_commands::worker::{
        copy_part_at, delete_element_at, step_history_at, update_part_at,
    };

    let control = control_for(Cancellation::default())?;
    let kind = edit.kind();
    let change = match edit {
        Edit::Move(request) => update_part_at(worker, *request, &control)?,
        Edit::Copy(request) => copy_part_at(worker, request, &control)?,
        Edit::Delete(request) => delete_element_at(worker, request, &control)?,
        Edit::History(request) => {
            let step = step_history_at(worker, request, &control)?;
            return Ok(Edited {
                kind,
                element_id: None,
                manifest_digest: step.revision.manifest,
                sequence: step.revision.sequence,
                replayed: step.replayed,
            });
        }
    };
    Ok(Edited::from_change(kind, change))
}

/// Applies selected edits in order, with one revision per accepted edit.
pub fn commit_many(worker: &Path, edits: Vec<Edit>) -> Result<Edited, ToolError> {
    let mut last = None;
    for edit in edits {
        last = Some(commit_edit(worker, edit)?);
    }
    last.ok_or_else(|| ToolError::local("INVALID_ARGUMENT", "nothing is selected"))
}

/// Copies one or more selected elements together (along with any bolt or hole groups whose
/// connected parts are all included) as one atomic revision and one undo step.
pub fn commit_copy_selection(
    worker: &Path,
    request: beamcraft_commands::worker::CopySelection,
) -> Result<Edited, ToolError> {
    let control = control_for(Cancellation::default())?;
    let copied = beamcraft_commands::worker::copy_selection_at(worker, request, &control)?;
    Ok(Edited {
        kind: EditKind::Copy,
        element_id: copied.parts.first().map(ToString::to_string),
        manifest_digest: copied.revision.manifest,
        sequence: copied.revision.sequence,
        replayed: copied.replayed,
    })
}

/// What a click found: the element id the engine's `pick` returned and, apart from it, whether
/// the element's details could be read (a failure there never loses the selection).
#[derive(Debug)]
pub struct Selected {
    /// The picked element.
    pub id: String,
    /// Its kind, name and translation as `inspect-elements` reports them.
    pub info: Result<ElementInfo, ToolError>,
    /// All its reported properties and the revision they were read from.
    pub details: Result<Details, ToolError>,
}

impl Selected {
    /// The selection of `id` from one reading of its details.
    pub fn from_details(id: String, details: Result<Details, ToolError>) -> Self {
        Self {
            id,
            info: details.clone().map(|d| d.info()),
            details,
        }
    }
}

/// Looks up an element of the accepted revision.
pub fn element_info(worker: &Path, store: &Path, id: &str) -> Result<ElementInfo, ToolError> {
    element_details(worker, store, id).map(|details| details.info())
}

/// Reads properties of a part from the accepted revision.
pub fn element_details(worker: &Path, store: &Path, id: &str) -> Result<Details, ToolError> {
    lookup(worker, store, id, &Cancellation::default())
}

/// Reads the selected properties in one cancellable worker request.
pub fn lookup(
    worker: &Path,
    store: &Path,
    id: &str,
    cancel: &Cancellation,
) -> Result<Details, ToolError> {
    let id = ElementId::parse(id).map_err(|_| {
        ToolError::local("NOT_FOUND", "the element is not in the accepted revision")
    })?;
    let control = control_for(cancel.clone())?;
    let part = beamcraft_commands::worker::part_details_at(
        worker,
        &store.to_string_lossy(),
        id,
        &control,
    )?;
    Ok(part.into())
}

/// Picks along `ray` on `snapshot`, the snapshot the window shows, in this process: the
/// element id the engine's pick returned, or `None` for empty space. `selection` carries the
/// window's switches (V11); a class that is off is never selected. With an active model view
/// only what it shows can be picked: geometry clipped by its depth or work area, or of a
/// hidden kind, never masks a visible part behind it (V12); the window's cut hides the same
/// way (issue 569 item 2). `include_reference` lets the foreign display bodies of a received
/// file take part: the read-only window's pick names them, the store window's never does
/// (issue 614; R01 keeps them out of the engineering pick). No lookup follows: a caller adds
/// its own.
pub fn pick_id(
    snapshot: &ViewSnapshot,
    ray: &Ray,
    selection: SelectionFilter,
    view: Option<&beamcraft_engine::views::ModelView>,
    hidden: Option<&std::collections::BTreeSet<beamcraft_engine::ElementId>>,
    cut: Option<&beamcraft_engine::view_clipping::Clipping>,
    include_reference: bool,
) -> Result<Option<String>, ToolError> {
    let none = std::collections::BTreeSet::new();
    let hidden = hidden.unwrap_or(&none);
    let picked = match view {
        Some(view) => beamcraft_engine::views::pick_visible_except(
            snapshot,
            view,
            ray.origin,
            ray.direction,
            selection,
            hidden,
            cut,
            include_reference,
        )
        .map_err(|e| ToolError::local("PICK_REFUSED", e.to_string()))?
        .map(|hit| hit.element_id.to_string()),
        None => beamcraft_engine::views::pick_kept(
            snapshot,
            ray.origin,
            ray.direction,
            selection,
            hidden,
            cut,
            include_reference,
        )
        .map_err(|e| ToolError::local("PICK_REFUSED", e.to_string()))?
        .map(|hit| hit.element_id.to_string()),
    };
    Ok(picked)
}

/// Picks on the visible snapshot, then reads the hit's properties through the worker.
#[allow(clippy::too_many_arguments)]
pub fn select(
    worker: &Path,
    store: &Path,
    snapshot: &ViewSnapshot,
    ray: &Ray,
    cancel: &Cancellation,
    selection: SelectionFilter,
    view: Option<&beamcraft_engine::views::ModelView>,
    hidden: Option<&std::collections::BTreeSet<beamcraft_engine::ElementId>>,
    cut: Option<&beamcraft_engine::view_clipping::Clipping>,
) -> Result<Option<Selected>, ToolError> {
    let Some(id) = pick_id(snapshot, ray, selection, view, hidden, cut, false)? else {
        return Ok(None);
    };
    let details = lookup(worker, store, &id, cancel);
    Ok(Some(Selected::from_details(id, details)))
}

/// Commits the typed changes of a property form.
pub fn commit_property(worker: &Path, edit: PropertyEdit) -> Result<Edited, ToolError> {
    let control = control_for(Cancellation::default())?;
    let update = beamcraft_commands::worker::update_part_at(worker, edit.request, &control)?;
    Ok(Edited::from_change(EditKind::Move, update))
}

pub(crate) fn model_worker() -> Result<std::path::PathBuf, ToolError> {
    crate::source::worker_executable()
        .map_err(|error| ToolError::local("BACKEND_UNAVAILABLE", error.to_string()))
}

pub(crate) fn commit_properties(
    worker: &Path,
    store: &Path,
    base: String,
    changes: Vec<beamcraft_commands::worker::PropertyChange>,
) -> Result<String, ToolError> {
    let count = changes.len();
    if count == 0 {
        return Ok("The selected properties already have these values.".into());
    }
    commit_property_batch(worker, store, base, changes)?;
    Ok(match count {
        1 => "Properties updated on 1 element.".into(),
        count => format!("Properties updated on {count} elements."),
    })
}

pub(crate) fn commit_property_batch(
    worker: &Path,
    store: &Path,
    base: String,
    changes: Vec<beamcraft_commands::worker::PropertyChange>,
) -> Result<crate::props::RevisionStamp, ToolError> {
    let control = control_for(Cancellation::default())?;
    let batch = beamcraft_commands::worker::PropertyBatch {
        store: store.to_path_buf(),
        expected_manifest: base,
        changes,
    };
    Ok(beamcraft_commands::worker::property_batch_at(worker, batch, &control)?.into())
}

pub(crate) fn control_for(cancellation: Cancellation) -> Result<Control, ToolError> {
    Control::new(Some(120_000), cancellation)
        .map_err(beamcraft_commands::worker::Failure::from)
        .map_err(ToolError::from)
}

/// Runs a confirmed workspace publication.
pub fn publish(
    worker: &Path,
    target: beamcraft_commands::workspace::Target,
) -> Result<Published, ToolError> {
    Ok(beamcraft_commands::worker::workspace_publish(
        worker,
        target,
        &control_for(Cancellation::default())?,
    )?
    .into())
}

/// Reads status for a published store and a workspace directory.
pub fn workspace_status(
    worker: &Path,
    target: beamcraft_commands::workspace::Target,
) -> Result<Status, ToolError> {
    Ok(beamcraft_commands::worker::workspace_status(
        worker,
        target,
        &control_for(Cancellation::default())?,
    )?
    .into())
}

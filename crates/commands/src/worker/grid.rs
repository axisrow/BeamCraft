// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

use super::{ChangedElement, Failure, Reply, Request, exchange, unknown_outcome};
use crate::grid::{create_grid, edit_grid, input, update_grid};
use crate::project::creation::fresh_id;
use beamcraft_host::{
    control::Control,
    revision::{NoFault, RevisionStore},
};
use beamcraft_model::grid::{CreateGrid, Grid, GridFamily, GridLabelOrder, RegularGridFamily};
use beamcraft_model::grid_edit::{GridFamilyId, GridLineEdit, GridLineEditRequest};
use beamcraft_model::grid_update::{RegularGridPatch, UpdateGrid};
use beamcraft_model::id::ElementId;
use serde::{Deserialize, Serialize};
use session::Refusal;
use std::path::{Path, PathBuf};

/// A grid change in the active model store.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EditGrid {
    /// Model store.
    pub store: PathBuf,
    /// Acting profile when supplied by the client.
    pub actor: Option<String>,
    /// Requested grid change.
    pub operation: GridOperation,
}

/// Creation, frame or line edit for a grid.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum GridOperation {
    /// Creates a grid with new axis identities.
    Create(Box<NewGrid>),
    /// Updates the grid frame or one of its regular families.
    Update(Box<GridPatch>),
    /// Edits one of the grid's drawn lines.
    Line {
        /// The grid to edit.
        #[serde(with = "crate::view::identity")]
        id: ElementId,
        /// The change to the line.
        edit: DrawnEdit,
    },
}

/// A new grid's label, frame and axis families.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewGrid {
    /// Grid label.
    pub name: String,
    /// Origin in world millimetres.
    pub origin_mm: [f64; 2],
    /// Rotation about world Z in degrees.
    pub rotation_deg: f64,
    /// U family, when it contains lines.
    pub u: Option<NewGridFamily>,
    /// V family, when it contains lines.
    pub v: Option<NewGridFamily>,
}

/// Authored inputs for one new grid family.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum NewGridFamily {
    /// An ordered coordinate expression with generated or supplied labels.
    Regular(RegularFamily),
    /// One drawn line, in world coordinates.
    Drawn(DrawnLine),
}

/// Authoring parameters of a regular family.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegularFamily {
    /// First coordinate and subsequent spacings.
    pub expression: String,
    /// Explicit labels, or the default scheme when absent.
    pub labels: Option<Vec<String>>,
    /// Segment limits, or the default limits derived from the opposite family.
    pub span_mm: Option<[f64; 2]>,
}

/// A new drawn line in world XY millimetres.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DrawnLine {
    /// Axis label.
    pub label: String,
    /// World XY endpoints in millimetres.
    pub points_mm: [[f64; 2]; 2],
}

/// Replacement fields for the current grid.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GridPatch {
    /// The grid being edited.
    #[serde(with = "crate::view::identity")]
    pub id: ElementId,
    /// New grid label.
    pub name: Option<String>,
    /// New world XY origin in millimetres.
    pub origin_mm: Option<[f64; 2]>,
    /// New rotation about world Z in degrees.
    pub rotation_deg: Option<f64>,
    /// Changes to the regular U family.
    pub u: Option<RegularFamilyPatch>,
    /// Changes to the regular V family.
    pub v: Option<RegularFamilyPatch>,
    /// Extend regular families to fit the opposing family.
    pub fit_spans: bool,
}

/// Changed fields of one regular family.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegularFamilyPatch {
    /// New expression when coordinates or labels changed.
    pub expression: Option<String>,
    /// Full labels in expression order when coordinates or labels changed.
    pub labels: Option<Vec<String>>,
    /// New span if provided.
    pub span_mm: Option<[f64; 2]>,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "GridFamilyId")]
enum FamilyId {
    U,
    V,
}

/// Changes to a line of an existing grid.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum DrawnEdit {
    /// Adds one line to a drawn family.
    Draw {
        /// Destination family.
        #[serde(with = "FamilyId")]
        family: GridFamilyId,
        /// Line to add.
        line: DrawnLine,
    },
    /// Moves the endpoints of an existing drawn line.
    Reshape {
        /// Axis to reshape.
        #[serde(with = "crate::view::identity")]
        axis: ElementId,
        /// Replacement world XY endpoints.
        points_mm: [[f64; 2]; 2],
    },
    /// Changes one axis label.
    Relabel {
        /// Axis to relabel.
        #[serde(with = "crate::view::identity")]
        axis: ElementId,
        /// New label.
        label: String,
    },
    /// Removes one drawn line.
    Remove {
        /// Axis to remove.
        #[serde(with = "crate::view::identity")]
        axis: ElementId,
    },
}

/// Applies a typed grid change in the isolated worker.
pub fn edit_grid_at(
    worker: &Path,
    request: EditGrid,
    control: &Control,
) -> Result<ChangedElement, Failure> {
    let target = match &request.operation {
        GridOperation::Create(_) => None,
        GridOperation::Update(patch) => Some(patch.id),
        GridOperation::Line { id, .. } => Some(*id),
    };
    match exchange(worker, Request::EditGrid(Box::new(request)), Some(control))? {
        (Reply::GridChanged(change), bundle)
            if target.is_none_or(|id| id == change.id) && bundle.is_empty() =>
        {
            Ok(change)
        }
        _ => Err(unknown_outcome()),
    }
}

fn fresh_element_id() -> Result<ElementId, Refusal> {
    Ok(ElementId::from_uuid(fresh_id()?))
}

fn new_family(
    frame: &Grid,
    family: Option<NewGridFamily>,
    u: bool,
) -> Result<(GridFamily, bool), Refusal> {
    match family {
        None => Ok((GridFamily::Drawn(Vec::new()), false)),
        Some(NewGridFamily::Drawn(DrawnLine {
            label,
            points_mm: [from, to],
        })) => Ok((
            GridFamily::Drawn(vec![input::drawn_line(
                frame,
                fresh_element_id()?,
                label,
                from,
                to,
            )]),
            false,
        )),
        Some(NewGridFamily::Regular(family)) => {
            let (expression, positions_mm) = input::spacing(&family.expression)?;
            let count = positions_mm.len();
            let labels = match family.labels {
                Some(labels) => labels,
                None => input::labels(
                    input::Labels::Generated {
                        scheme: if u { "numeric" } else { "alpha" },
                        start: None,
                        step: None,
                        order: GridLabelOrder::Ascending,
                    },
                    count,
                )?,
            };
            let axis_ids = (0..count)
                .map(|_| fresh_element_id())
                .collect::<Result<_, _>>()?;
            let record = RegularGridFamily {
                expression,
                positions_mm,
                labels,
                axis_ids,
                span_mm: family.span_mm.unwrap_or_default(),
            };
            Ok((GridFamily::Regular(record), family.span_mm.is_some()))
        }
    }
}

fn new_grid(request: NewGrid) -> Result<Grid, Refusal> {
    let mut grid = Grid {
        id: fresh_element_id()?,
        name: request.name,
        translation_mm: request.origin_mm,
        orientation_zw: input::orientation(request.rotation_deg)?,
        u: GridFamily::Drawn(Vec::new()),
        v: GridFamily::Drawn(Vec::new()),
    };
    let (u, u_explicit) = new_family(&grid, request.u, true)?;
    let (v, v_explicit) = new_family(&grid, request.v, false)?;
    grid.u = u;
    grid.v = v;
    input::apply_default_spans(&mut grid, [u_explicit, v_explicit]);
    Ok(grid)
}

fn regular_patch(
    store: &RevisionStore,
    id: ElementId,
    patch: RegularFamilyPatch,
    u: bool,
) -> Result<RegularGridPatch, Refusal> {
    let new_axis_ids = match patch.labels.as_deref() {
        Some(labels) => input::new_axis_ids(store, id, u, labels, |_| fresh_element_id())?,
        None => Vec::new(),
    };
    Ok(RegularGridPatch {
        expression: patch.expression,
        labels: patch.labels,
        new_axis_ids,
        span_mm: patch.span_mm,
    })
}

pub(super) fn commit(request: EditGrid) -> Result<(Reply, Vec<u8>), Refusal> {
    steel::layer::install();
    let store = crate::view::open_store(&request.store)?;
    let context = super::element::mutation_context(request.actor.as_deref())?;
    let (id, change) = match request.operation {
        GridOperation::Create(input) => {
            let grid = new_grid(*input)?;
            let id = grid.id;
            (
                id,
                create_grid(&store, &context, &CreateGrid { grid }, &mut NoFault)?,
            )
        }
        GridOperation::Update(patch) => {
            let id = patch.id;
            let update = UpdateGrid {
                target_id: id,
                name: patch.name,
                origin_mm: patch.origin_mm,
                orientation_zw: patch
                    .rotation_deg
                    .map(input::updated_orientation)
                    .transpose()?,
                u: patch
                    .u
                    .map(|patch| regular_patch(&store, id, patch, true))
                    .transpose()?,
                v: patch
                    .v
                    .map(|patch| regular_patch(&store, id, patch, false))
                    .transpose()?,
                fit_spans: patch.fit_spans,
            };
            (id, update_grid(&store, &context, &update, &mut NoFault)?)
        }
        GridOperation::Line { id, edit } => {
            let edit = match edit {
                DrawnEdit::Draw {
                    family,
                    line:
                        DrawnLine {
                            label,
                            points_mm: [from_mm, to_mm],
                        },
                } => GridLineEdit::Draw {
                    family,
                    label,
                    from_mm,
                    to_mm,
                    new_axis_id: fresh_element_id()?,
                },
                DrawnEdit::Reshape {
                    axis,
                    points_mm: [from_mm, to_mm],
                } => GridLineEdit::Reshape {
                    axis_id: axis,
                    from_mm,
                    to_mm,
                },
                DrawnEdit::Relabel { axis, label } => GridLineEdit::Relabel {
                    axis_id: axis,
                    label,
                },
                DrawnEdit::Remove { axis } => GridLineEdit::Remove { axis_id: axis },
            };
            let edit = GridLineEditRequest {
                target_id: id,
                edit,
            };
            (id, edit_grid(&store, &context, &edit, &mut NoFault)?)
        }
    };
    Ok((
        Reply::GridChanged(ChangedElement {
            id,
            revision: (&change.revision).into(),
            replayed: change.replayed,
        }),
        Vec::new(),
    ))
}

// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Shared grid input used by interactive tools, command adapters and project templates.

use beamcraft_host::revision::RevisionStore;
use beamcraft_model::error::ErrorCode;
use beamcraft_model::grid::{
    DrawnGridLine, Grid, GridFamily, GridLabelError, GridLabelOrder, generate_grid_labels,
    parse_grid_expression, parse_grid_labels,
};
use beamcraft_model::id::ElementId;
use session::Refusal;

/// Reads a two-dimensional coordinate from comma- or whitespace-separated text.
pub fn parse_pair(text: &str) -> Result<[f64; 2], Refusal> {
    let mut fields = text
        .split(|c: char| c == ',' || c.is_ascii_whitespace())
        .filter(|v| !v.is_empty())
        .map(|v| {
            v.parse::<f64>()
                .map_err(|_| Refusal::invalid("invalid coordinate pair"))
        });
    let x = fields.next().transpose()?;
    let y = fields.next().transpose()?;
    // Consume the other fields to preserve malformed-number refusals before count refusals.
    let mut extra = false;
    for field in fields {
        field?;
        extra = true;
    }
    match (x, y, extra) {
        (Some(x), Some(y), false) => Ok([x, y]),
        _ => Err(Refusal::invalid("expected two coordinates")),
    }
}

/// Validates a rotation in degrees and computes the grid's Z/W quaternion components.
pub fn orientation(rotation_deg: f64) -> Result<[f64; 2], Refusal> {
    let rotation_rad = rotation_deg.to_radians();
    if !rotation_rad.is_finite() {
        return Err(Refusal::new(
            ErrorCode::NonFiniteNumber,
            "grid rotation is not finite",
        ));
    }
    if rotation_rad.abs() > std::f64::consts::TAU {
        return Err(Refusal::invalid("grid rotation exceeds 360 degrees"));
    }
    Ok([(rotation_rad / 2.0).sin(), (rotation_rad / 2.0).cos()])
}

/// Validates a frame update and computes the grid's exact Z/W components.
pub fn updated_orientation(rotation_deg: f64) -> Result<[f64; 2], Refusal> {
    if !rotation_deg.is_finite() {
        return Err(Refusal::new(
            ErrorCode::NonFiniteNumber,
            "grid rotation is not finite",
        ));
    }
    if rotation_deg.abs() > 360.0 {
        return Err(Refusal::invalid("grid rotation exceeds 360 degrees"));
    }
    let (z, w) = (rotation_deg.to_radians() / 2.0).sin_cos();
    Ok([z, w])
}

/// Parses regular grid spacing with the stable grid refusal reasons.
pub fn spacing(expression: &str) -> Result<(String, Vec<f64>), Refusal> {
    use beamcraft_model::grid::GridExpressionError as Error;
    parse_grid_expression(expression).map_err(|error| {
        Refusal::new(
            match error {
                Error::Limit => ErrorCode::LimitExceeded,
                Error::NonFinite => ErrorCode::NonFiniteNumber,
                _ => ErrorCode::InvalidArgument,
            },
            match error {
                Error::Spacing => "GRID_SPACING_INVALID",
                _ => "GRID_EXPRESSION_INVALID",
            },
        )
    })
}

/// The labels of a regular grid family, supplied explicitly or generated in a scheme.
pub enum Labels<'a> {
    /// A comma-separated sequence of labels.
    Explicit(&'a str),
    /// An ordered label scheme.
    Generated {
        /// Label scheme name.
        scheme: &'a str,
        /// Starting label, when supplied.
        start: Option<&'a str>,
        /// Numeric increment, when supplied.
        step: Option<u32>,
        /// Direction of numbering.
        order: GridLabelOrder,
    },
}

/// Resolves labels for `count` grid lines.
pub fn labels(input: Labels<'_>, count: usize) -> Result<Vec<String>, Refusal> {
    match input {
        Labels::Explicit(text) => parse_grid_labels(text, count),
        Labels::Generated {
            scheme,
            start,
            step,
            order,
        } => generate_grid_labels(scheme, count, start, step, order),
    }
    .map_err(|error| {
        Refusal::invalid(match error {
            GridLabelError::Duplicate => "GRID_LABEL_DUPLICATE",
            GridLabelError::Count => "GRID_LABEL_COUNT",
            _ => "GRID_LABEL_INVALID",
        })
    })
}

/// The default extents of a family derived from the positions of the opposite family.
pub fn default_span(opposite: &GridFamily) -> [f64; 2] {
    if let GridFamily::Regular(family) = opposite
        && let (Some(first), Some(last)) = (family.positions_mm.first(), family.positions_mm.last())
    {
        [*first - 2000.0, *last + 2000.0]
    } else {
        [-2000.0, 2000.0]
    }
}

/// Sets omitted spans of a new grid from its opposite families.
pub fn apply_default_spans(grid: &mut Grid, explicit: [bool; 2]) {
    let [u_explicit, v_explicit] = explicit;
    if !u_explicit && let GridFamily::Regular(u) = &mut grid.u {
        u.span_mm = default_span(&grid.v);
    }
    if !v_explicit && let GridFamily::Regular(v) = &mut grid.v {
        v.span_mm = default_span(&grid.u);
    }
}

/// Places a new drawn axis in the local coordinates of its grid frame.
pub fn drawn_line(
    grid: &Grid,
    id: ElementId,
    label: String,
    from: [f64; 2],
    to: [f64; 2],
) -> DrawnGridLine {
    DrawnGridLine {
        axis_id: id,
        label,
        start_mm: beamcraft_engine::grid_edit::world_to_local(grid, from),
        end_mm: beamcraft_engine::grid_edit::world_to_local(grid, to),
    }
}

/// Allocates new axis identities, preserving those whose labels remain in a regular family.
pub fn new_axis_ids(
    store: &RevisionStore,
    target: ElementId,
    u: bool,
    labels: &[String],
    mut fresh: impl FnMut(usize) -> Result<ElementId, Refusal>,
) -> Result<Vec<ElementId>, Refusal> {
    let grid = super::grids(store)?
        .into_iter()
        .find(|grid| grid.id == target)
        .ok_or_else(|| Refusal::new(ErrorCode::NotFound, "grid not found"))?;
    let family = if u { &grid.u } else { &grid.v };
    let GridFamily::Regular(family) = family else {
        return Err(Refusal::new(
            ErrorCode::UnsupportedProperty,
            "GRID_FAMILY_MODE",
        ));
    };
    labels
        .iter()
        .filter(|label| !family.labels.contains(label))
        .enumerate()
        .map(|(index, _)| fresh(index))
        .collect()
}

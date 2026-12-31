// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! `update-end-plate` and `preview-end-plate`: the extensions of an `end_plate_v1` plate beyond
//! its beam, edited through the owner (issue 965). The update writes one revision with the
//! plate's contour, its owner's drilling and the workshop weld; the preview decides the same
//! edit and writes nothing. Both call `beamcraft_commands::end_plate` and print one JSON object
//! with the same error shape and exit codes as the bolt commands.

use crate::command_context::parse as command_context;
use crate::plate_cmd::{footprint_json, id_error, revision_json};
use beamcraft_commands::end_plate::{
    EndPlateExtensions, EndPlateExtensionsSolved, solve_end_plate_extensions,
    update_end_plate_extensions,
};
use beamcraft_host::revision::{NoFault, RevisionStore};
use beamcraft_json::Json;
use beamcraft_model::error::ErrorCode;
use beamcraft_model::id::{ElementId, Uuid7};
use session::Refusal;
use std::collections::BTreeMap;

type Run<T> = Result<T, Refusal>;

fn invalid(message: &'static str) -> Refusal {
    Refusal {
        rule_id: None,
        code: ErrorCode::InvalidArgument,
        message,
    }
}

fn solved_json(solved: &EndPlateExtensionsSolved) -> Json {
    let mm = |value: f64| Json::text(value.to_string());
    let point =
        |point: &[f64; 3]| Json::Array(point.iter().map(|n| Json::text(n.to_string())).collect());
    Json::object([
        ("length_mm", mm(solved.length_mm)),
        (
            "contour_points_mm",
            Json::Array(solved.contour_points_mm.iter().map(point).collect()),
        ),
        ("stations", Json::text(solved.stations.to_string())),
        ("pitch_mm", solved.pitch_mm.map_or(Json::Null, mm)),
        (
            "end_offsets_mm",
            Json::Array(solved.end_offsets_mm.iter().map(|n| mm(*n)).collect()),
        ),
        ("plate_holes", Json::text(solved.plate_holes.to_string())),
        ("member_holes", Json::text(solved.member_holes.to_string())),
    ])
}

/// Runs one end plate command on the store and options `bolt_cmd` parsed.
pub(crate) fn run(
    store: &RevisionStore,
    command: &str,
    options: &BTreeMap<&str, &str>,
    fresh: &mut impl FnMut() -> Result<Uuid7, Refusal>,
) -> Run<Json> {
    let number = |key: &'static str, missing: &'static str| -> Run<f64> {
        options
            .get(key)
            .ok_or_else(|| invalid(missing))?
            .parse::<f64>()
            .map_err(|_| invalid("the extension is a number of millimetres"))
    };
    let target = options
        .get("--target")
        .ok_or_else(|| invalid("--target is required"))?;
    let request = EndPlateExtensions {
        owner: ElementId::parse(target).map_err(id_error)?,
        above_mm: number("--extension-above", "--extension-above is required")?,
        below_mm: number("--extension-below", "--extension-below is required")?,
    };
    let context = command_context(options, fresh)?;
    let owner = Json::text(request.owner.to_string());
    if command == "preview-end-plate" {
        let solved = solve_end_plate_extensions(store, &context, &request)?;
        return Ok(Json::object([
            ("outcome", Json::text("end_plate_extensions_solved")),
            ("owner", owner),
            ("solved", solved_json(&solved)),
        ]));
    }
    let change = update_end_plate_extensions(store, &context, &request, &mut NoFault)?;
    Ok(Json::object([
        (
            "outcome",
            Json::text(if change.replayed {
                "end_plate_extensions_replayed"
            } else {
                "end_plate_extensions_committed"
            }),
        ),
        ("op_id", Json::text(context.op_id.to_string())),
        ("owner", owner),
        (
            "extension_above_mm",
            Json::text(request.above_mm.to_string()),
        ),
        (
            "extension_below_mm",
            Json::text(request.below_mm.to_string()),
        ),
        (
            "solved",
            change.solved.as_ref().map_or(Json::Null, solved_json),
        ),
        (
            "changed_layers",
            Json::Array(change.changed_layers.iter().map(Json::text).collect()),
        ),
        ("revision", revision_json(&change.revision)),
        ("footprint", footprint_json(change.footprint.as_ref())),
    ]))
}

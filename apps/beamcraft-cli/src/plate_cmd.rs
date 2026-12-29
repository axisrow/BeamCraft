// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! P01 headless commands: `create-plate` and `inspect-elements`. They call the engine API through
//! the adapter of `beamcraft_commands::plate` and print one JSON object (same error shape as the other
//! commands; exit 0 success, 2 rejection, 3 backend unavailable, 4 outcome unknown).

use crate::report::report_with;
use beamcraft_commands::array::{
    ArraySelectionRequest, array_distances, array_ids, array_selection,
};
use beamcraft_commands::bend::{
    BendRequest, CutByPassRequest, bend_plate_record, cut_by_pass_record,
};
use beamcraft_commands::copy::{
    CopyRequest, CopySelectionRequest, PartRecord, copy_instance, copy_selection,
};
use beamcraft_commands::cut::{
    A13Command, A13Request, CutElement, CutRequest, a13_record, cut_by_plane_record,
};
use beamcraft_commands::definition::{
    DefineRequest, Defined, DefinitionRecord, ProfileGeometry, define, definition_path,
};
use beamcraft_commands::delete::{DeleteRequest, DeletedKind, delete_element};
use beamcraft_commands::edit::{
    ContourEdit, UpdateRequest, UpdatedPart, edit_contour, translation_between, update_element,
};
use beamcraft_commands::history::{Direction, Step, project_step, step, timeline};
use beamcraft_commands::hole::{AddHoleRequest, add_hole_command};
use beamcraft_commands::library::{
    CreationResolution, EnvironmentCopyLost, Lookup, Namespace, ProjectChain, Resolution, Resolved,
    Shadowed, bind_for_creation, open_fastener_lookup, open_lookup, project_library_chain,
};
use beamcraft_commands::member::{
    CreateCurvedBeamRequest, CreateMemberRequest, CreatePolybeamRequest, create_curved_beam,
    create_member, create_polybeam,
};
pub(crate) use beamcraft_commands::part_creation::digest_option;
use beamcraft_commands::part_creation::parse_contour as contour_points;
use beamcraft_commands::part_view::{definition_name, display_kg, shared_definition};
use beamcraft_commands::plate::{
    AcceptedBinding, CreateRequest, Created, Inspection, QuantityReport, accepted_binding, inspect,
};
use beamcraft_commands::plate_draft::{CreatedDraft, create_plate_draft};
use beamcraft_commands::transform::{SelectionTransform, TransformSelection, transform_selection};
use beamcraft_commands::workspace::{
    CreateWorkspace, WorkspaceStatus, create_workspace, publish_workspace,
    status as workspace_status,
};
use beamcraft_engine::footprint::{Entry, Footprint, Target};
use beamcraft_host::{
    ids::IdSource,
    revision::{NoFault, RevisionStore, Uuid7},
    storage::BlobStore,
};
use beamcraft_json::{Json, Limits};
use beamcraft_model::command::{DeleteElement, Placement};
use beamcraft_model::digest::ContentDigest;
use beamcraft_model::error::ErrorCode;
use beamcraft_model::id::{ElementId, OpId, ProjectId, RevisionId, WorkspaceId};
use beamcraft_model::limits::MAX_MEMBER_PATH_POINTS;
use session::Refusal;
use session::pipeline::{ProjectClaim, RevisionSummary, claim_project, ensure_project};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use steel::engine::command::{Quantities, origin_rectangle_contour};
use steel::engine::committed::MemberRecord;
use steel::engine::committed::PlateRecord;
use steel::engine::plate_draft::UnsupportedPlate;
use steel::engine::quantity::{Freshness, is_superseded_algorithm};
use steel::model::command::{
    AddHole, BendPlate, BendRecord, BendSpec, ChamferPart, CombineParts, CornerStyle,
    CornerTreatment, CreateLoftedPlate, CreatePlate, CreatePolybeam, CreateStraightMember,
    CutByLine, CutByPart, CutByPass, CutByPlane, CutByPolygon, CutRecord, FitEndToLine,
    FitEndToPart, HoleExtent, HoleSpec, KeepSide, MAX_HOLES, MemberKind, PlateCorner, PlateSide,
    SectionDepthPosition, SectionPlacement, SectionPlanePosition, SplitPart,
};
use steel::model::command::{
    ArrayStep, CopyElement, ElementMirror, ElementPatch, ElementRotate, MemberPatch, PlatePatch,
    UpdateElement,
};
use steel::model::definition::SectionProperties;
use steel::model::section::{SectionFamily, SectionShape};

pub(crate) type Run<T> = Result<T, Refusal>;

pub(crate) fn invalid(message: &'static str) -> Refusal {
    Refusal {
        rule_id: None,
        code: ErrorCode::InvalidArgument,
        message,
    }
}

/// Runs one plate command and returns the JSON result and the process exit code.
pub fn execute(args: &[OsString]) -> (Json, u8) {
    let mut candidates = Vec::new();
    let result = run(args, &mut candidates);
    report_with(result, candidates)
}

const CREATE_OPTIONS: &[&str] = &[
    "--class",
    "--plane",
    "--store",
    "--width",
    "--length",
    "--contour",
    "--normalize-winding",
    "--thickness",
    "--thickness-side",
    "--corners",
    "--name",
    "--translation",
    "--orientation-xyzw",
    "--material-digest",
    "--material",
    "--hole-rect",
    "--hole-round",
    "--hole-segments",
    "--new-id",
    "--op-id",
    "--revision-id",
    "--actor-id",
    "--project-id",
    "--workspace-id",
    "--z",
    "--level",
    "--offset",
    "--origin-at-grid",
];

const UPDATE_HOLE_OPTIONS: &[&str] = &[
    "--store",
    "--id",
    "--operation-id",
    "--op-id",
    "--polygon",
    "--hole-rect",
    "--hole-round",
    "--axis-point",
    "--axis-direction",
    "--diameter",
    "--from",
    "--to",
    "--revision-id",
    "--actor-id",
    "--project-id",
    "--workspace-id",
];
const ADD_HOLE_OPTIONS: &[&str] = &[
    "--store",
    "--id",
    "--operation-id",
    "--polygon",
    "--hole-rect",
    "--hole-round",
    "--axis-point",
    "--axis-direction",
    "--diameter",
    "--from",
    "--to",
    "--revision-id",
    "--actor-id",
    "--project-id",
    "--workspace-id",
];

const DEFINE_MATERIAL_OPTIONS: &[&str] = &[
    "--store",
    "--density",
    "--grade",
    "--standard",
    "--name",
    "--library",
    "--environment",
    "--designation",
    "--op-id",
    "--revision-id",
    "--actor-id",
    "--project-id",
    "--workspace-id",
];

const DEFINE_PROFILE_OPTIONS: &[&str] = &[
    "--store",
    "--width",
    "--height",
    "--family",
    "--h",
    "--b",
    "--tw",
    "--tf",
    "--t",
    "--r",
    "--r1",
    "--c",
    "--d",
    "--s",
    "--k",
    "--outer",
    "--cavity",
    "--designation",
    "--standard",
    "--area-mm2",
    "--mass-per-meter-kg",
    "--surface-per-meter-m2",
    "--name",
    "--library",
    "--environment",
    "--user-library",
    "--op-id",
    "--revision-id",
    "--actor-id",
    "--project-id",
    "--workspace-id",
];

/// The `define-profile` options that describe a section family or a custom outline, never a
/// rectangle: without `--family` they would otherwise be ignored.
const SECTION_ONLY_OPTIONS: &[&str] = &[
    "--h", "--b", "--tw", "--tf", "--t", "--r", "--r1", "--c", "--d", "--s", "--k", "--outer",
    "--cavity",
];

/// The `define-fastener` options (A14.1): the definition takes every value from one fastener
/// library entry; there is no explicit-value form and no environment yet.
const DEFINE_FASTENER_OPTIONS: &[&str] = &[
    "--store",
    "--fastener-library",
    "--designation",
    "--name",
    "--op-id",
    "--revision-id",
    "--actor-id",
    "--project-id",
    "--workspace-id",
];

/// The `create-lofted-plate` options (A11): two face contours of the same vertex count; there
/// is no thickness, hole or corner input on a lofted plate.
const CREATE_LOFTED_OPTIONS: &[&str] = &[
    "--class",
    "--store",
    "--start",
    "--end",
    "--name",
    "--translation",
    "--orientation-xyzw",
    "--material-digest",
    "--material",
    "--new-id",
    "--op-id",
    "--revision-id",
    "--actor-id",
    "--project-id",
    "--workspace-id",
];

const CREATE_MEMBER_OPTIONS: &[&str] = &[
    "--class",
    "--plane",
    "--store",
    "--kind",
    "--start",
    "--end",
    "--axis-lock",
    "--profile-digest",
    "--profile",
    "--roll",
    "--section-plane",
    "--section-plane-offset",
    "--section-depth",
    "--section-depth-offset",
    "--start-offset",
    "--end-offset",
    "--name",
    "--translation",
    "--orientation-xyzw",
    "--material-digest",
    "--material",
    "--new-id",
    "--op-id",
    "--revision-id",
    "--actor-id",
    "--project-id",
    "--workspace-id",
    "--z",
    "--level",
    "--offset",
    "--start-at-grid",
    "--end-at-grid",
];

const CREATE_CURVED_OPTIONS: &[&str] = &["--start", "--end", "--radius", "--normal"];

const CREATE_POLYBEAM_OPTIONS: &[&str] = &[
    "--class",
    "--store",
    "--kind",
    "--points",
    "--profile-digest",
    "--profile",
    "--name",
    "--translation",
    "--orientation-xyzw",
    "--material-digest",
    "--material",
    "--new-id",
    "--op-id",
    "--revision-id",
    "--actor-id",
    "--project-id",
    "--workspace-id",
];

const REMOVE_CUT_OPTIONS: &[&str] = &[
    "--store",
    "--id",
    "--operation-id",
    "--op-id",
    "--revision-id",
    "--actor-id",
    "--project-id",
    "--workspace-id",
];

const CUT_OPTIONS: &[&str] = &[
    "--store",
    "--id",
    "--operation-id",
    "--point",
    "--normal",
    "--keep",
    "--op-id",
    "--revision-id",
    "--actor-id",
    "--project-id",
    "--workspace-id",
];

/// The full option lists of the A13 commands: the base ledger options plus the command's own.
macro_rules! a13_options {
    ($name:ident, $($extra:expr),+ $(,)?) => {
        const $name: &[&str] = &[
            "--store",
            "--id",
            "--operation-id",
            "--op-id",
            "--revision-id",
            "--actor-id",
            "--project-id",
            "--workspace-id",
            $($extra,)+
        ];
    };
}

a13_options!(
    A13_LINE_OPTIONS_ALL,
    "--point-a",
    "--point-b",
    "--axis",
    "--keep"
);
a13_options!(A13_FIT_LINE_OPTIONS_ALL, "--point-a", "--point-b", "--axis");
a13_options!(
    A13_POLYGON_OPTIONS_ALL,
    "--polygon",
    "--axis-point",
    "--axis-direction"
);
a13_options!(A13_PART_OPTIONS_ALL, "--tool");
a13_options!(A13_FIT_OPTIONS_ALL, "--tool");
a13_options!(
    BEND_OPTIONS_ALL,
    "--kind",
    "--point-a",
    "--point-b",
    "--radius",
    "--radius-b",
    "--angle-rad"
);
a13_options!(
    CUT_BY_PASS_OPTIONS_ALL,
    "--point",
    "--direction",
    "--depth",
    "--diameter"
);
a13_options!(
    A13_CHAMFER_OPTIONS_ALL,
    "--vertex-index",
    "--first-distance",
    "--second-distance"
);
a13_options!(
    A13_SPLIT_OPTIONS_ALL,
    "--new-id",
    "--new-name",
    "--point",
    "--normal",
    "--keep"
);
a13_options!(
    A13_CHAMFER_EDGE_OPTIONS_ALL,
    "--from",
    "--to",
    "--face",
    "--shape",
    "--distance-x",
    "--distance-y",
    "--from-end",
    "--from-end-length",
    "--to-end",
    "--to-end-length"
);
const A13_COMBINE_OPTIONS_ALL: &[&str] = &[
    "--store",
    "--survivor",
    "--consumed",
    "--operation-id",
    "--op-id",
    "--revision-id",
    "--actor-id",
    "--project-id",
    "--workspace-id",
];

const UPDATE_OPTIONS: &[&str] = &[
    "--class",
    "--profile-digest",
    "--profile",
    "--store",
    "--id",
    "--name",
    "--material-digest",
    "--thickness",
    "--corners",
    "--contour",
    "--thickness-side",
    "--axis-point",
    "--roll",
    "--section-plane",
    "--section-plane-offset",
    "--section-depth",
    "--section-depth-offset",
    "--start-offset",
    "--end-offset",
    "--translation",
    "--orientation-xyzw",
    "--level",
    "--move-from",
    "--move-to",
    "--rotate-about",
    "--rotate-axis",
    "--rotate-angle",
    "--mirror-point",
    "--mirror-normal",
    "--op-id",
    "--revision-id",
    "--actor-id",
    "--project-id",
    "--workspace-id",
];

/// The base ledger options of the five contour-edit commands (A12.3), plus the command's own.
macro_rules! contour_edit_options {
    ($name:ident, $($extra:expr),+ $(,)?) => {
        const $name: &[&str] = &[
            "--store",
            "--id",
            "--op-id",
            "--revision-id",
            "--actor-id",
            "--project-id",
            "--workspace-id",
            $($extra,)+
        ];
    };
}
contour_edit_options!(MOVE_VERTEX_OPTIONS, "--vertex", "--to");
contour_edit_options!(MOVE_EDGE_OPTIONS, "--edge", "--delta");
contour_edit_options!(INSERT_VERTEX_OPTIONS, "--edge", "--point");
contour_edit_options!(DELETE_VERTEX_OPTIONS, "--vertex");
contour_edit_options!(SET_CORNER_OPTIONS, "--vertex", "--corner");

const DELETE_OPTIONS: &[&str] = &[
    "--store",
    "--id",
    "--op-id",
    "--revision-id",
    "--actor-id",
    "--project-id",
    "--workspace-id",
];

const COPY_OPTIONS: &[&str] = &[
    "--new-axis-ids",
    "--store",
    "--id",
    "--name",
    "--offset",
    "--copy-from",
    "--copy-to",
    "--rotate-about",
    "--rotate-axis",
    "--rotate-angle",
    "--mirror-point",
    "--mirror-normal",
    "--new-id",
    "--op-id",
    "--revision-id",
    "--actor-id",
    "--project-id",
    "--workspace-id",
];

const TRANSFORM_OPTIONS: &[&str] = &[
    "--store",
    "--id",
    "--move-from",
    "--move-to",
    "--rotate-about",
    "--rotate-axis",
    "--rotate-angle",
    "--mirror-point",
    "--mirror-normal",
    "--op-id",
    "--revision-id",
    "--actor-id",
    "--project-id",
    "--workspace-id",
];

const ARRAY_LINEAR_OPTIONS: &[&str] = &[
    "--store",
    "--id",
    "--name",
    "--direction",
    "--distances",
    "--op-id",
    "--revision-id",
    "--actor-id",
    "--project-id",
    "--workspace-id",
];

const ARRAY_POLAR_OPTIONS: &[&str] = &[
    "--store",
    "--id",
    "--name",
    "--count",
    "--point",
    "--axis",
    "--angle",
    "--op-id",
    "--revision-id",
    "--actor-id",
    "--project-id",
    "--workspace-id",
];

const WORKSPACE_OPTIONS: &[&str] = &[
    "--store",
    "--workspace-dir",
    "--workspace-id",
    "--user-id",
    "--revision-id",
    "--op-id",
];

/// `create-workspace` also authorizes the U19 section/zone scope once, here.
const CREATE_WORKSPACE_OPTIONS: &[&str] = &[
    "--store",
    "--workspace-dir",
    "--workspace-id",
    "--user-id",
    "--revision-id",
    "--op-id",
    "--scope-code",
    "--scope-section",
    "--scope-zone",
    "--scope-shared",
];

const HISTORY_OPTIONS: &[&str] = &["--workspace-dir", "--revision-id", "--op-id"];

fn run(args: &[OsString], candidates: &mut Vec<Json>) -> Run<Json> {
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
    let allowed: &[&str] = match *command {
        "create-plate" => CREATE_OPTIONS,
        "create-lofted-plate" => CREATE_LOFTED_OPTIONS,
        "inspect-lofted-plates" => &["--store"],
        "create-member" => CREATE_MEMBER_OPTIONS,
        "create-polybeam" | "create-curved-beam" => CREATE_POLYBEAM_OPTIONS,
        "add-hole" => ADD_HOLE_OPTIONS,
        "update-hole" => UPDATE_HOLE_OPTIONS,
        "remove-hole" => REMOVE_CUT_OPTIONS,
        "update-element" => UPDATE_OPTIONS,
        "move-plate-vertex" => MOVE_VERTEX_OPTIONS,
        "move-plate-edge" => MOVE_EDGE_OPTIONS,
        "insert-plate-vertex" => INSERT_VERTEX_OPTIONS,
        "delete-plate-vertex" => DELETE_VERTEX_OPTIONS,
        "set-plate-corner" => SET_CORNER_OPTIONS,
        "delete-element" => DELETE_OPTIONS,
        "copy-element" | "copy-instance" => COPY_OPTIONS,
        "transform-elements" => TRANSFORM_OPTIONS,
        "array-linear" => ARRAY_LINEAR_OPTIONS,
        "array-polar" => ARRAY_POLAR_OPTIONS,
        "cut-by-plane" | "update-cut" => CUT_OPTIONS,
        "cut-by-line" => A13_LINE_OPTIONS_ALL,
        "cut-by-polygon" => A13_POLYGON_OPTIONS_ALL,
        "cut-by-part" => A13_PART_OPTIONS_ALL,
        "fit-end-to-part" => A13_FIT_OPTIONS_ALL,
        "fit-end-to-line" => A13_FIT_LINE_OPTIONS_ALL,
        "chamfer-part" => A13_CHAMFER_OPTIONS_ALL,
        "chamfer-edge" | "update-chamfer" => A13_CHAMFER_EDGE_OPTIONS_ALL,
        "split-part" => A13_SPLIT_OPTIONS_ALL,
        "combine-parts" => A13_COMBINE_OPTIONS_ALL,
        "bend-plate" => BEND_OPTIONS_ALL,
        "cut-by-pass" => CUT_BY_PASS_OPTIONS_ALL,
        "remove-cut" => REMOVE_CUT_OPTIONS,
        "create-workspace" => CREATE_WORKSPACE_OPTIONS,
        "inspect-workspace" | "publish-workspace" => WORKSPACE_OPTIONS,
        "undo-workspace" | "redo-workspace" => HISTORY_OPTIONS,
        "undo-revision" | "redo-revision" => &["--store", "--revision-id", "--op-id"],
        "inspect-workspace-history" => &["--workspace-dir"],
        "define-material" => DEFINE_MATERIAL_OPTIONS,
        "define-profile" => DEFINE_PROFILE_OPTIONS,
        "define-fastener" => DEFINE_FASTENER_OPTIONS,
        "inspect-elements" => &["--store", "--element", "--offset", "--limit"],
        "definitions" => &[
            "--store",
            "--name",
            "--offset",
            "--limit",
            "--used-by-offset",
            "--used-by-limit",
        ],
        _ => return Err(invalid("unknown command")),
    };
    if !tail.len().is_multiple_of(2) {
        return Err(invalid("options are KEY VALUE pairs"));
    }
    let mut options = BTreeMap::new();
    for pair in tail.as_chunks::<2>().0 {
        let [key, value] = pair;
        if !(allowed.contains(key)
            || *command == "create-curved-beam" && CREATE_CURVED_OPTIONS.contains(key))
            || options.insert(*key, *value).is_some()
        {
            return Err(invalid("unknown or repeated option"));
        }
    }
    if matches!(
        *command,
        "undo-workspace" | "redo-workspace" | "inspect-workspace-history"
    ) {
        return history_command(command, &options);
    }
    if matches!(*command, "undo-revision" | "redo-revision") {
        return project_history_command(command, &options);
    }
    // Parsed before the store is opened, so a malformed id reads nothing.
    let element = match options.get("--element") {
        Some(text) => Some(ElementId::parse(text).map_err(id_error)?),
        None => None,
    };
    let store_root = options
        .get("--store")
        .ok_or_else(|| invalid("--store is required"))?;
    let blobs = BlobStore::new(store_root).map_err(|e| Refusal {
        rule_id: None,
        code: e.code(),
        message: "store root is not usable",
    })?;
    let store = RevisionStore::new(blobs);
    let _claim = check_project_option(&store, &options)?;
    match *command {
        "create-plate" => create(&store, &options, candidates),
        "create-lofted-plate" => lofted_create(&store, &options, candidates),
        "inspect-lofted-plates" => lofted_inspect(&store),
        "create-member" => create_member_command(&store, &options, candidates),
        "create-polybeam" => create_polybeam_command(&store, &options, candidates, false),
        "create-curved-beam" => create_polybeam_command(&store, &options, candidates, true),
        "add-hole" => add_hole_cli(&store, &options, false, false),
        "update-hole" => add_hole_cli(&store, &options, true, false),
        "remove-hole" => add_hole_cli(&store, &options, false, true),
        "update-element" => update_command(&store, &options, candidates),
        "move-plate-vertex" => contour_edit_command(&store, &options, "move-plate-vertex"),
        "move-plate-edge" => contour_edit_command(&store, &options, "move-plate-edge"),
        "insert-plate-vertex" => contour_edit_command(&store, &options, "insert-plate-vertex"),
        "delete-plate-vertex" => contour_edit_command(&store, &options, "delete-plate-vertex"),
        "set-plate-corner" => contour_edit_command(&store, &options, "set-plate-corner"),
        "delete-element" => delete_command(&store, &options),
        "copy-element" => copy_command(&store, &options, false),
        "copy-instance" => copy_command(&store, &options, true),
        "transform-elements" => transform_command(&store, &options),
        "array-linear" => array_command(&store, &options, false),
        "array-polar" => array_command(&store, &options, true),
        "cut-by-plane" => cut_command(&store, &options, false, false),
        "update-cut" => cut_command(&store, &options, true, false),
        "remove-cut" => cut_command(&store, &options, false, true),
        "cut-by-line" => a13_command(&store, "cut-by-line", &options),
        "cut-by-polygon" => a13_command(&store, "cut-by-polygon", &options),
        "cut-by-part" => a13_command(&store, "cut-by-part", &options),
        "fit-end-to-part" => a13_command(&store, "fit-end-to-part", &options),
        "fit-end-to-line" => a13_command(&store, "fit-end-to-line", &options),
        "chamfer-part" => a13_command(&store, "chamfer-part", &options),
        "chamfer-edge" => chamfer_edge_command(&store, &options, false),
        "update-chamfer" => chamfer_edge_command(&store, &options, true),
        "split-part" => a13_command(&store, "split-part", &options),
        "combine-parts" => a13_command(&store, "combine-parts", &options),
        "bend-plate" => bend_command(&store, &options),
        "cut-by-pass" => cut_by_pass_command(&store, &options),
        "create-workspace" | "inspect-workspace" | "publish-workspace" => {
            workspace_command(&store, command, &options, candidates)
        }
        "define-material" | "define-profile" | "define-fastener" => {
            define_command(&store, command, &options)
        }
        "definitions" => definitions_json(&inspect(&store)?, &options),
        _ => inspect_elements_json(&inspect(&store)?, element, &options),
    }
}

fn float(options: &BTreeMap<&str, &str>, key: &'static str) -> Run<f64> {
    options
        .get(key)
        .ok_or_else(|| invalid("a required dimension is missing"))?
        .parse::<f64>()
        .map_err(|_| invalid("a number is malformed"))
}

pub(crate) fn translation(text: &str) -> Run<[f64; 3]> {
    let parts: Vec<f64> = text
        .split(',')
        .map(|p| {
            p.parse::<f64>()
                .map_err(|_| invalid("translation is not three numbers"))
        })
        .collect::<Run<_>>()?;
    parts
        .try_into()
        .map_err(|_| invalid("translation is not three numbers"))
}

pub(crate) fn quaternion(text: &str) -> Run<[f64; 4]> {
    let parts: Vec<f64> = text
        .split(',')
        .map(|p| {
            p.parse::<f64>()
                .map_err(|_| invalid("orientation is not four numbers"))
        })
        .collect::<Run<_>>()?;
    parts
        .try_into()
        .map_err(|_| invalid("orientation is not four numbers"))
}

pub(crate) fn id_error(error: beamcraft_model::id::IdError) -> Refusal {
    Refusal {
        rule_id: Some("DV-BASE-001"),
        code: error.code(),
        message: "identity is not a full canonical UUIDv7",
    }
}

/// Command-envelope identities are not the F10 element attribute `bim:id`.
pub(crate) fn context_id_error(error: beamcraft_model::id::IdError) -> Refusal {
    Refusal {
        rule_id: None,
        ..id_error(error)
    }
}

/// D1: an explicit `--project-id` must be the project the store records (a store without a
/// revision takes it). The early check runs here; the returned claim binds the command's base
/// loading to that project until it is dropped, so a store initialised by another writer in
/// between is refused rather than adopted. Shared by every command that authors a revision.
pub(crate) fn check_project_option(
    store: &RevisionStore,
    options: &BTreeMap<&str, &str>,
) -> Run<Option<ProjectClaim>> {
    match options.get("--project-id") {
        Some(text) => {
            let project = ProjectId::parse(text).map_err(crate::plate_cmd::context_id_error)?;
            ensure_project(store, &project)?;
            Ok(Some(claim_project(project)))
        }
        None => Ok(None),
    }
}

/// Most candidates of an ambiguous name that an error response lists; the rest is counted and
/// listed by `definitions --name NAME --offset N`. Sized so the response stays far inside the
/// shared JSON encoder budgets whatever the number of definitions.
const MAX_LISTED_CANDIDATES: usize = 16;

/// The diagnostics of an ambiguous name: at most [`MAX_LISTED_CANDIDATES`] candidates and, when
/// there are more, a final object with the total and how to list the rest.
pub(crate) fn ambiguity_diagnostics(found: &[(ContentDigest, DefinitionRecord)]) -> Vec<Json> {
    let mut diagnostics: Vec<Json> = found
        .iter()
        .take(MAX_LISTED_CANDIDATES)
        .map(|(digest, record)| candidate_json(digest, record))
        .collect();
    if found.len() > MAX_LISTED_CANDIDATES {
        diagnostics.push(Json::object([
            ("candidate_count", Json::uint(found.len() as u64)),
            ("listed", Json::uint(MAX_LISTED_CANDIDATES as u64)),
            (
                "list_rest",
                Json::text(format!(
                    "definitions --store ROOT --name NAME --offset {MAX_LISTED_CANDIDATES}"
                )),
            ),
        ]));
    }
    diagnostics
}

/// A definition chosen by its full digest (`keys.0`) or by a readable name (`keys.1`), never
/// both. A name is resolved by [`bind_for_creation`] in its `namespace`, the model first and then the
/// project's chain; a definition a chain answers is defined in the model when it is first used.
/// No match is `NOT_FOUND`, and a name the model matches to several definitions is
/// `INVALID_ARGUMENT` with the first candidates in `candidates`, never a guess. Every name that
/// went through the layers is noted in `lookups` for the reply. For an operation the ledger
/// already accepted, a name that still describes the definition the element was bound to
/// resolves to that definition (`replay`), so a retry is a replay even after another definition
/// with the same name was published; any other name resolves normally and the engine's content
/// fingerprint rejects the changed request.
fn selected(
    store: &RevisionStore,
    options: &BTreeMap<&str, &str>,
    keys: (&'static str, &'static str),
    namespace: Namespace,
    replay: Option<&AcceptedBinding>,
    candidates: &mut Vec<Json>,
    lookups: &mut Lookups,
) -> Run<Option<ContentDigest>> {
    let (digest_key, name_key) = keys;
    let profiles = namespace == Namespace::Profile;
    match (options.get(digest_key), options.get(name_key)) {
        (Some(_), Some(_)) => Err(invalid("give the digest or the name, not both")),
        (Some(text), None) => digest_option(text).map(Some),
        (None, None) => Ok(None),
        (None, Some(name)) => {
            let bound = bind_for_creation(
                store,
                namespace,
                name,
                replay,
                || project_chain(options),
                || {
                    options
                        .get("--actor-id")
                        .map(|actor| Uuid7::parse(actor).map_err(Refusal::from))
                        .transpose()
                },
            )?;
            match bound {
                CreationResolution::Accepted(digest) => Ok(Some(digest)),
                CreationResolution::Lookup(Resolution::Found(found)) => {
                    lookups.note(name, &found);
                    Ok(Some(found.digest))
                }
                CreationResolution::Lookup(Resolution::NotFound) => Err(Refusal {
                    rule_id: None,
                    code: ErrorCode::NotFound,
                    message: if profiles {
                        "no profile definition in the head or in any library of the lookup has this name"
                    } else {
                        "no material definition in the head or in any library of the lookup has this name"
                    },
                }),
                CreationResolution::Lookup(Resolution::Ambiguous(found)) => {
                    candidates.extend(ambiguity_diagnostics(&found));
                    Err(invalid(
                        "the name matches more than one definition; use a unique name or the digest",
                    ))
                }
            }
        }
    }
}

/// One candidate of an ambiguous name.
fn candidate_json(digest: &ContentDigest, record: &DefinitionRecord) -> Json {
    Json::object([
        ("digest", Json::text(digest.to_string())),
        ("kind", Json::text(record.kind())),
        (
            "display_name",
            record.display_name().map_or(Json::Null, Json::text),
        ),
        (
            "names",
            Json::Array(
                record
                    .selectable_names()
                    .into_iter()
                    .map(Json::text)
                    .collect(),
            ),
        ),
    ])
}

/// The section shape of `define-profile --family`: a family token with one `--<parameter>` per
/// family parameter (millimetres), or `custom` with `--outer "X,Y;X,Y;..."` (counter-clockwise)
/// and optional `--cavity "X,Y;...|X,Y;..."` (each clockwise). The rectangle's `--width` and
/// `--height` do not combine with a family, and no parameter of another family is accepted.
fn section_shape(family: &str, options: &BTreeMap<&str, &str>) -> Run<ProfileGeometry> {
    let parameters = [
        "--h", "--b", "--tw", "--tf", "--t", "--r", "--r1", "--c", "--d", "--s", "--k",
    ];
    if options.contains_key("--width") || options.contains_key("--height") {
        return Err(invalid(
            "--width and --height describe a rectangle, not a family",
        ));
    }
    if family == "custom" {
        if parameters.iter().any(|p| options.contains_key(p)) {
            return Err(invalid("a custom outline takes --outer and --cavity only"));
        }
        let polygon = |text: &str| -> Run<Vec<[f64; 2]>> {
            text.split(';')
                .map(|pair| {
                    let parts: Vec<f64> = pair
                        .split(',')
                        .map(|v| v.trim().parse::<f64>())
                        .collect::<Result<_, _>>()
                        .map_err(|_| invalid("an outline point is not two numbers"))?;
                    <[f64; 2]>::try_from(parts)
                        .map_err(|_| invalid("an outline point is not two numbers"))
                })
                .collect()
        };
        let outer = polygon(
            options
                .get("--outer")
                .ok_or_else(|| invalid("a custom outline needs --outer"))?,
        )?;
        let cavities = match options.get("--cavity") {
            Some(text) => text.split('|').map(polygon).collect::<Run<Vec<_>>>()?,
            None => Vec::new(),
        };
        return Ok(ProfileGeometry::Custom { outer, cavities });
    }
    if options.contains_key("--outer") || options.contains_key("--cavity") {
        return Err(invalid("--outer and --cavity belong to a custom outline"));
    }
    let family =
        SectionFamily::from_token(family).ok_or_else(|| invalid("unknown section family"))?;
    let names = family.parameters();
    if parameters
        .iter()
        .any(|p| options.contains_key(p) && !names.iter().any(|n| p.get(2..) == Some(*n)))
    {
        return Err(invalid(
            "a parameter does not belong to this section family",
        ));
    }
    let dimensions = names
        .iter()
        .map(|name| {
            options
                .get(format!("--{name}").as_str())
                .ok_or_else(|| invalid("a required section parameter is missing"))?
                .parse::<f64>()
                .map_err(|_| invalid("a number is malformed"))
        })
        .collect::<Run<Vec<_>>>()?;
    Ok(ProfileGeometry::Parametric { family, dimensions })
}

/// The profile definition that explicit `define-profile`-style options describe: a rectangle from
/// `--width` and `--height`, a family from `--family` and its parameters, or a custom outline,
/// with the optional `--designation`, `--standard` and declared section numbers. Shared by
/// `define-profile` and `add-library`; the display name is left to the caller.
pub(crate) fn profile_record(options: &BTreeMap<&str, &str>) -> Run<DefinitionRecord> {
    let given = |key: &str| options.get(key).copied();
    let optional_float = |key: &str| {
        given(key)
            .map(|text| {
                text.parse::<f64>()
                    .map_err(|_| invalid("a number is malformed"))
            })
            .transpose()
    };
    let section = SectionProperties {
        designation: given("--designation").map(str::to_owned),
        standard: given("--standard").map(str::to_owned),
        area_mm2: optional_float("--area-mm2")?,
        mass_per_meter_kg: optional_float("--mass-per-meter-kg")?,
        surface_per_meter_m2: optional_float("--surface-per-meter-m2")?,
        display_name: None,
        // The CLI declares against the exact convention; the nominal sharp convention
        // enters through a profile library that cites a standard publishing it.
        area_convention: Default::default(),
    };
    let geometry = match given("--family") {
        None if SECTION_ONLY_OPTIONS
            .iter()
            .any(|option| options.contains_key(option)) =>
        {
            return Err(invalid("section parameters need --family"));
        }
        None => ProfileGeometry::Rectangle {
            width_mm: float(options, "--width")?,
            height_mm: float(options, "--height")?,
        },
        Some(family) => section_shape(family, options)?,
    };
    geometry.record(section)
}

fn define_command(
    store: &RevisionStore,
    command: &str,
    options: &BTreeMap<&str, &str>,
) -> Run<Json> {
    let mut source = IdSource::system();
    let mut fresh = || {
        source.next_id().map_err(|_| Refusal {
            rule_id: None,
            code: ErrorCode::BackendUnavailable,
            message: "no identity could be generated",
        })
    };
    let given = |key: &str| options.get(key).copied();
    let optional_float = |key: &str| {
        given(key)
            .map(|text| {
                text.parse::<f64>()
                    .map_err(|_| invalid("a number is malformed"))
            })
            .transpose()
    };
    let definition = if command == "define-material" {
        if given("--library").is_some() || given("--environment").is_some() {
            // #636: the definition takes every value from one material library entry (a single
            // --library file, or the material libraries of an --environment), so it never needs
            // the file again. Nothing combines with the entry's own values.
            if ["--density", "--grade", "--standard"]
                .iter()
                .any(|option| options.contains_key(option))
            {
                return Err(invalid(
                    "--library and --environment take their values from the entry; only --designation, --name and the ids combine with them",
                ));
            }
            let designation = given("--designation")
                .ok_or_else(|| invalid("a library or environment needs --designation"))?;
            let (lookup, _) = beamcraft_commands::library::open_material_lookup(
                given("--library"),
                given("--environment"),
                None,
            )?;
            // The entry's own display name is part of the catalogue record and is kept (the
            // material's default name would be its grade and density, not the same); only an
            // explicit --name renames it.
            let record = lookup.find(designation)?.1.record.clone();
            match given("--name") {
                Some(name) => record.named(Some(name)),
                None => record,
            }
        } else {
            DefinitionRecord::Material {
                density_kg_m3: optional_float("--density")?,
                grade: given("--grade").map(str::to_owned),
                standard: given("--standard").map(str::to_owned),
                display_name: None,
            }
            .named(given("--name"))
        }
    } else if command == "define-fastener" {
        // A14.1: the definition takes every value from one fastener library entry, so it never
        // depends on the file afterwards. One library, no environment yet (O-B2).
        let path =
            given("--fastener-library").ok_or_else(|| invalid("--fastener-library is required"))?;
        let designation =
            given("--designation").ok_or_else(|| invalid("--designation is required"))?;
        let library = beamcraft_commands::library::load_fastener(path)?;
        library
            .entry(designation)?
            .record
            .clone()
            .named(given("--name"))
    } else if ["--library", "--environment", "--user-library"]
        .iter()
        .any(|option| options.contains_key(option))
    {
        // The definition takes every value from the library entry and stores them itself, so it
        // never depends on the file afterwards.
        const OWN_VALUES: &[&str] = &[
            "--width",
            "--height",
            "--family",
            "--standard",
            "--area-mm2",
            "--mass-per-meter-kg",
            "--surface-per-meter-m2",
        ];
        if OWN_VALUES
            .iter()
            .chain(SECTION_ONLY_OPTIONS)
            .any(|option| options.contains_key(option))
        {
            return Err(invalid(
                "--library and --environment take their values from the entry; only --designation, --user-library and --name combine with them",
            ));
        }
        let designation = given("--designation")
            .ok_or_else(|| invalid("a library or environment needs --designation"))?;
        open_lookup(
            given("--library"),
            given("--environment"),
            given("--user-library"),
            None,
        )?
        .lookup
        .find(designation)?
        .1
        .record
        .clone()
        .named(given("--name"))
    } else {
        profile_record(options)?.named(given("--name"))
    };
    let revision_id = match given("--revision-id") {
        Some(text) => RevisionId::parse(text).map_err(crate::plate_cmd::context_id_error)?,
        None => RevisionId::from_uuid(fresh()?),
    };
    // The operation id is the replay key (#854): a given one makes the definition command
    // addressable, so a retried script or a session batch answers the same operation with
    // the same identity instead of a fresh random one.
    let op_id = match given("--op-id") {
        Some(text) => OpId::parse(text).map_err(crate::plate_cmd::context_id_error)?,
        None => OpId::from_uuid(fresh()?),
    };
    let actor = match given("--actor-id") {
        Some(text) => Uuid7::parse(text).map_err(Refusal::from)?,
        None => Uuid7::parse(&fresh()?.to_string()).map_err(Refusal::from)?,
    };
    let project = match given("--project-id") {
        Some(text) => ProjectId::parse(text).map_err(crate::plate_cmd::context_id_error)?,
        None => ProjectId::from_uuid(fresh()?),
    };
    let workspace = match given("--workspace-id") {
        Some(text) => WorkspaceId::parse(text).map_err(crate::plate_cmd::context_id_error)?,
        None => WorkspaceId::from_uuid(fresh()?),
    };
    let defined = define(
        store,
        &DefineRequest::new(
            beamcraft_commands::CommandContext {
                revision_id,
                op_id,
                actor,
                project,
                workspace,
            },
            definition,
        ),
        &mut NoFault,
    )?;
    defined_json(&defined)
}

fn create(
    store: &RevisionStore,
    options: &BTreeMap<&str, &str>,
    candidates: &mut Vec<Json>,
) -> Run<Json> {
    let mut source = IdSource::system();
    let mut fresh = || {
        source.next_id().map_err(|_| Refusal {
            rule_id: None,
            code: ErrorCode::BackendUnavailable,
            message: "no identity could be generated",
        })
    };
    let given = |key: &str| options.get(key).copied();
    let plane = command_plane(options)?;
    let new_id = match given("--new-id") {
        Some(text) => ElementId::parse(text).map_err(id_error)?,
        None => ElementId::from_uuid(crate::command_context::default_id(
            options.get("--op-id").copied(),
            "new_id/0",
            &mut fresh,
        )?),
    };
    let op_id = match given("--op-id") {
        Some(text) => OpId::parse(text).map_err(crate::plate_cmd::context_id_error)?,
        None => OpId::from_uuid(fresh()?),
    };
    let revision_id = match given("--revision-id") {
        Some(text) => RevisionId::parse(text).map_err(crate::plate_cmd::context_id_error)?,
        None => RevisionId::from_uuid(fresh()?),
    };
    let actor = match given("--actor-id") {
        Some(text) => Uuid7::parse(text).map_err(Refusal::from)?,
        None => Uuid7::parse(&fresh()?.to_string()).map_err(Refusal::from)?,
    };
    let project = match given("--project-id") {
        Some(text) => ProjectId::parse(text).map_err(crate::plate_cmd::context_id_error)?,
        None => ProjectId::from_uuid(fresh()?),
    };
    let workspace = match given("--workspace-id") {
        Some(text) => WorkspaceId::parse(text).map_err(crate::plate_cmd::context_id_error)?,
        None => WorkspaceId::from_uuid(fresh()?),
    };
    let replay = if options.contains_key("--op-id") && options.contains_key("--material") {
        accepted_binding(store, &op_id, &new_id)?
    } else {
        None
    };
    let thickness = float(options, "--thickness")?;
    let thickness_side = thickness_side(options)?;
    let corners = corner_treatments(options)?;
    let contour = match given("--contour") {
        Some(text) => {
            if options.contains_key("--width") || options.contains_key("--length") {
                return Err(invalid(
                    "--contour replaces --width and --length; give one or the other",
                ));
            }
            contour_points(text)?
        }
        None => origin_rectangle_contour(float(options, "--width")?, float(options, "--length")?)
            .map_err(Refusal::from)?,
    };
    let contour = match given("--normalize-winding") {
        None | Some("false") => contour,
        Some("true") => beamcraft_engine::coordinate::normalize_contour_winding(&contour)?,
        _ => return Err(invalid("normalize-winding must be true or false")),
    };
    if given("--normalize-winding") == Some("true") && !corners.is_empty() {
        return Err(invalid(
            "normalize winding before assigning corner treatments",
        ));
    }
    let name = given("--name").unwrap_or("Plate").to_owned();
    let mut lookups = Lookups::default();
    let command = CreatePlate {
        class: given("--class")
            .map(|v| {
                v.parse::<i32>()
                    .map_err(|_| invalid("class must be an int32"))
            })
            .transpose()?
            .unwrap_or(0),
        new_id,
        name,
        contour_points_mm: contour,
        thickness_mm: thickness,
        thickness_side,
        corners,
        placement: if let Some(plane) = plane {
            plane.placement()?
        } else {
            Placement {
                translation_mm: if options.contains_key("--origin-at-grid") {
                    grid_placement(store, options, &op_id, "--origin-at-grid")?
                } else {
                    if ["--z", "--level", "--offset"]
                        .iter()
                        .any(|k| options.contains_key(k))
                    {
                        return Err(invalid("height options require grid placement"));
                    }
                    given("--translation").map_or(Ok([0.0; 3]), translation)?
                },
                orientation_xyzw: given("--orientation-xyzw")
                    .map_or(Ok([0.0, 0.0, 0.0, 1.0]), quaternion)?,
            }
        },
        material_digest: selected(
            store,
            options,
            ("--material-digest", "--material"),
            Namespace::Material,
            replay.as_ref(),
            candidates,
            &mut lookups,
        )?,
        holes_mm: holes(options)?,
    };
    let created = create_plate_draft(
        store,
        &CreateRequest {
            op_id,
            revision_id,
            actor,
            project,
            workspace,
            command,
        },
        &mut NoFault,
    )?;
    let reply = match created {
        CreatedDraft::Evaluated(created) => created_json(&created, op_id)?,
        CreatedDraft::Unsupported(created) => Json::object([
            (
                "outcome",
                Json::text(if created.replayed {
                    "plate_replayed"
                } else {
                    "plate_created"
                }),
            ),
            ("op_id", Json::text(op_id.to_string())),
            ("plate", unsupported_plate_json(&created.plate)?),
            ("revision", revision_json(&created.revision)),
            ("footprint", footprint_json(created.footprint.as_ref())),
            // Kept, but without a body (D-7, K1): say so at create time instead of leaving it
            // to be discovered from a view, total or export later (issue 545).
            ("warning", Json::text(kept_without_geometry(&created.plate))),
        ]),
    };
    Ok(with_lookups(reply, &lookups))
}

/// The create-time notice of a plate saved without geometry.
fn kept_without_geometry(plate: &UnsupportedPlate) -> String {
    if plate.degenerate {
        format!(
            "the plate is saved as degenerate without geometry ({}); views leave it out and \
             numbering, totals and exports refuse until the contour is fixed with update-element \
             or the plate vertex edits",
            plate.reason
        )
    } else {
        format!(
            "the plate is saved without geometry ({}); views leave it out and numbering, totals \
             and exports refuse until its inputs are supported",
            plate.reason
        )
    }
}

/// The through holes of `create-plate`: `--hole-rect "X,Y,W,H;..."` (axis-aligned rectangles from
/// the corner `X,Y`) and `--hole-round "X,Y,D;..."` (a regular polygon inscribed in the circle
/// of centre `X,Y` and diameter `D`). Without `--hole-segments` the round hole follows the
/// model's own round-hole rule (the smallest multiple of four, 16 to 256 sides, whose chord
/// deviation stays within 0.05 mm — the same polygon `add-hole` authors), so a large hole
/// stays smooth instead of freezing at 32 sides (issue 562 item 32). An explicit
/// `--hole-segments` (8 to 256) keeps the plain generator. Both are only generators: the model
/// stores the clockwise polygons, so a "round" hole is that polygon and its volume is the
/// polygon's, exactly. The polygon vertices use the platform sin and cos here, at the input
/// edge, and are authored as the doubles they round to.
fn holes(options: &BTreeMap<&str, &str>) -> Run<Vec<Vec<[f64; 2]>>> {
    let given = |key: &str| options.get(key).copied();
    let segments = match given("--hole-segments") {
        Some(text) => Some(
            text.parse::<usize>()
                .ok()
                .filter(|n| (8..=256).contains(n))
                .ok_or_else(|| invalid("--hole-segments is 8 to 256"))?,
        ),
        None => None,
    };
    // Non-finite values stay the kernel's `NON_FINITE_NUMBER`; only finite non-positive sizes are
    // refused here, because a reversed polygon would otherwise pass as a valid clockwise hole.
    let size_ok = |sizes: &[f64]| sizes.iter().all(|v| !v.is_finite() || *v > 0.0);
    let mut result = Vec::new();
    if let Some(list) = given("--hole-rect") {
        for item in list.split(';').take(MAX_HOLES.saturating_add(1)) {
            if let [x, y, w, h] = numbers_list(item, 4)?[..] {
                if !size_ok(&[w, h]) {
                    return Err(invalid("a hole width and height must be positive"));
                }
                result.push(vec![[x, y], [x, y + h], [x + w, y + h], [x + w, y]]);
            }
        }
    }
    if let Some(list) = given("--hole-round") {
        for item in list.split(';').take(MAX_HOLES.saturating_add(1)) {
            if let [x, y, d] = numbers_list(item, 3)?[..] {
                if !size_ok(&[d]) {
                    return Err(invalid("a hole diameter must be positive"));
                }
                match segments {
                    None => result.push(
                        steel::model::command::HoleSpec::Round {
                            centre_mm: [x, y],
                            diameter_mm: d,
                        }
                        .polygon()
                        .map_err(Refusal::from)?,
                    ),
                    Some(sides) => {
                        let r = d / 2.0;
                        result.push(
                            (0..sides)
                                .map(|k| {
                                    let theta =
                                        -std::f64::consts::TAU * (k as f64) / (sides as f64);
                                    [x + r * theta.cos(), y + r * theta.sin()]
                                })
                                .collect(),
                        );
                    }
                }
            }
        }
    }
    Ok(result)
}

/// The `--thickness-side` option (A12.1): `top`, `middle` or `bottom`; absent means the
/// engine's `top` default.
fn thickness_side(options: &BTreeMap<&str, &str>) -> Run<Option<PlateSide>> {
    options
        .get("--thickness-side")
        .map(|token| {
            PlateSide::parse(token)
                .ok_or_else(|| invalid("--thickness-side is top, middle or bottom"))
        })
        .transpose()
}

/// The `--corners` option (A12.2): `vertex=chamfer:d1[,d2]` or `vertex=round:r`, several
/// separated by `;`, for example `--corners "0=chamfer:100;2=round:50"`. A chamfer with one
/// distance is the symmetric cut (d2 defaults to d1). The order of the entries is the authored
/// order; the engine decides whether each treated corner really turns and fits its edges.
fn corner_treatments(options: &BTreeMap<&str, &str>) -> Run<Vec<PlateCorner>> {
    let Some(text) = options.get("--corners") else {
        return Ok(Vec::new());
    };
    if *text == "none" {
        return Ok(Vec::new());
    }
    if text.split(';').take(1025).count() > 1024 {
        return Err(Refusal {
            rule_id: None,
            code: ErrorCode::LimitExceeded,
            message: "too many corner treatments",
        });
    }
    text.split(';')
        .map(|entry| {
            let bad =
                || invalid("a corner is vertex=chamfer:d1[,d2] or vertex=round:r, `;`-separated");
            let (vertex, rest) = entry.split_once('=').ok_or_else(bad)?;
            let vertex: usize = vertex.trim().parse().map_err(|_| bad())?;
            Ok(PlateCorner {
                vertex,
                treatment: corner_treatment(rest)?,
            })
        })
        .collect()
}

/// One corner treatment of the `--corners` grammar without its `vertex=` prefix, shared with
/// the single treatment of `set-plate-corner --corner` (A12.3).
fn corner_treatment(text: &str) -> Run<CornerTreatment> {
    let bad = || invalid("invalid corner shape, dimensions or @DZ1,DZ2 offsets");
    let (shape, offsets) = text
        .split_once('@')
        .map_or((text, None), |(shape, offsets)| (shape, Some(offsets)));
    let (kind, params) = shape
        .split_once(':')
        .map_or((shape, None), |(kind, params)| (kind, Some(params)));
    let style = CornerStyle::parse(kind.trim()).ok_or_else(bad)?;
    let numbers = |params: &str| -> Run<Vec<f64>> {
        params
            .split(',')
            .take(3)
            .map(|value| value.trim().parse().map_err(|_| bad()))
            .collect()
    };
    let parameters = params.map(numbers).transpose()?.unwrap_or_default();
    let dimensions = match (style.dimension_count(), parameters.as_slice()) {
        (0, []) => [0.0; 2],
        (1, [radius]) => [*radius, 0.0],
        (2, [d1]) if style == CornerStyle::Chamfer => [*d1; 2],
        (2, [d1, d2]) => [*d1, *d2],
        _ => return Err(bad()),
    };
    let offsets = match offsets.map(numbers).transpose()? {
        None => [0.0; 2],
        Some(values) => match values.as_slice() {
            [upper, lower] => [*upper, *lower],
            _ => return Err(bad()),
        },
    };
    CornerTreatment::new(style, dimensions, offsets).ok_or_else(bad)
}

/// The cutting plane of `cut-by-plane`: `--point X,Y,Z --normal X,Y,Z --keep positive|negative`,
/// element-local millimetres; whether the plane crosses the element is the kernel's decision, and
/// a scaled normal describes the same plane.
fn keep_side(options: &BTreeMap<&str, &str>) -> Run<KeepSide> {
    options
        .get("--keep")
        .and_then(|token| KeepSide::parse(token))
        .ok_or_else(|| invalid("--keep is positive or negative"))
}

fn update_command(
    store: &RevisionStore,
    options: &BTreeMap<&str, &str>,
    candidates: &mut Vec<Json>,
) -> Run<Json> {
    let mut source = IdSource::system();
    let mut fresh = || {
        source.next_id().map_err(|_| Refusal {
            rule_id: None,
            code: ErrorCode::BackendUnavailable,
            message: "no identity could be generated",
        })
    };
    let given = |key: &str| options.get(key).copied();
    let target_id = ElementId::parse(given("--id").ok_or_else(|| invalid("--id is required"))?)
        .map_err(id_error)?;
    let op_id = match given("--op-id") {
        Some(text) => OpId::parse(text).map_err(crate::plate_cmd::context_id_error)?,
        None => OpId::from_uuid(fresh()?),
    };
    let revision_id = match given("--revision-id") {
        Some(text) => RevisionId::parse(text).map_err(crate::plate_cmd::context_id_error)?,
        None => RevisionId::from_uuid(fresh()?),
    };
    let actor = match given("--actor-id") {
        Some(text) => Uuid7::parse(text).map_err(Refusal::from)?,
        None => Uuid7::parse(&fresh()?.to_string()).map_err(Refusal::from)?,
    };
    let project = match given("--project-id") {
        Some(text) => ProjectId::parse(text).map_err(crate::plate_cmd::context_id_error)?,
        None => ProjectId::from_uuid(fresh()?),
    };
    let workspace = match given("--workspace-id") {
        Some(text) => WorkspaceId::parse(text).map_err(crate::plate_cmd::context_id_error)?,
        None => WorkspaceId::from_uuid(fresh()?),
    };
    // T03 input forms. The move and copy deltas are two-point forms of the same translation;
    // the relative transforms are passed to the engine as their own patch fields, which refuse
    // any absolute placement field in the same patch.
    let move_from = given("--move-from").map(translation).transpose()?;
    let move_to = given("--move-to").map(translation).transpose()?;
    if move_from.is_some() != move_to.is_some() {
        return Err(invalid("--move-from and --move-to are given together"));
    }
    if move_from.is_some() && given("--translation").is_some() {
        return Err(invalid(
            "--translation and --move-from/--move-to are exclusive",
        ));
    }
    let move_mm = move_from
        .zip(move_to)
        .map(|(from, to)| translation_between(from, to));
    let (rotate, mirror) = turns(options)?;
    if rotate.is_some() || mirror.is_some() || move_mm.is_some() {
        if given("--orientation-xyzw").is_some() {
            return Err(invalid(
                "--orientation-xyzw and a relative transform are exclusive",
            ));
        }
        let named = rotate.is_some() as u8 + mirror.is_some() as u8 + move_mm.is_some() as u8;
        if named > 1 {
            return Err(invalid("relative transforms are separate updates"));
        }
    }
    let mut lookups = Lookups::default();
    let patch = ElementPatch {
        class: given("--class")
            .map(|v| {
                v.parse::<i32>()
                    .map_err(|_| invalid("class must be an int32"))
            })
            .transpose()?,
        name: given("--name").map(str::to_owned),
        material: match given("--material-digest") {
            None => None,
            Some("none") => Some(None),
            Some(text) => Some(Some(digest_option(text)?)),
        },
        translation_mm: given("--translation").map(translation).transpose()?,
        orientation_xyzw: match given("--orientation-xyzw") {
            None => None,
            Some("none") => Some([0.0, 0.0, 0.0, 1.0]),
            Some(text) => Some(quaternion(text)?),
        },
        rotate,
        mirror,
        move_mm,
        level: given("--level")
            .map(|text| match text {
                "none" => Ok(None),
                other => ElementId::parse(other).map(Some).map_err(id_error),
            })
            .transpose()?,
        plate: PlatePatch {
            corners: if given("--corners").is_some() {
                Some(corner_treatments(options)?)
            } else {
                None
            },
            // A whole-contour replacement: the repair path of a degenerate or unsupported
            // plate (P-Degenerate) and a shape edit of an evaluated one. Corner treatments
            // arriving with it are validated against the new contour.
            contour_points_mm: given("--contour").map(contour_points).transpose()?,
            thickness_mm: given("--thickness")
                .map(|text| {
                    text.parse::<f64>()
                        .map_err(|_| invalid("a number is malformed"))
                })
                .transpose()?,
            thickness_side: thickness_side(options)?,
        },
        member: MemberPatch {
            axis_points_mm: given("--axis-point").map(path_points).transpose()?,
            // A member's new section: a digest, or a name looked up in the model and then in
            // the environment of the project, exactly as when a member is created.
            profile: selected(
                store,
                options,
                ("--profile-digest", "--profile"),
                Namespace::Profile,
                None,
                candidates,
                &mut lookups,
            )?,
            // A straight member's roll and section position, with the same flags a new
            // member takes; the section flags replace the position whole (unnamed ones are the
            // centred default).
            roll_rad: given("--roll")
                .map(|text| {
                    text.parse::<f64>()
                        .map_err(|_| invalid("a number is malformed"))
                })
                .transpose()?,
            section_placement: section_placement(options)?,
        },
    };
    let updated = update_element(
        store,
        &UpdateRequest {
            op_id,
            revision_id,
            actor,
            project,
            workspace,
            command: UpdateElement { target_id, patch },
        },
        &mut NoFault,
    )?;
    let element = match &updated.element {
        UpdatedPart::Evaluated(PartRecord::Plate(record)) => plate_json(record)?,
        UpdatedPart::Evaluated(PartRecord::Member(record)) => member_json(record)?,
        // The element stays without evaluated geometry; its authored inputs are the result.
        UpdatedPart::AuthoredOnly(record) => unsupported_plate_json(record)?,
    };
    Ok(with_lookups(
        Json::object([
            (
                "outcome",
                Json::text(if updated.replayed {
                    "element_update_replayed"
                } else {
                    "element_updated"
                }),
            ),
            ("op_id", Json::text(op_id.to_string())),
            (
                "effect",
                Json::object([
                    ("name", Json::Bool(updated.effect.name)),
                    ("class", Json::Bool(updated.effect.class)),
                    ("material", Json::Bool(updated.effect.material)),
                    ("shape", Json::Bool(updated.effect.shape)),
                    ("placement", Json::Bool(updated.effect.placement)),
                    ("orientation", Json::Bool(updated.effect.orientation)),
                    ("level", Json::Bool(updated.effect.level)),
                    ("rotate", Json::Bool(updated.effect.rotate)),
                    ("mirror", Json::Bool(updated.effect.mirror)),
                    ("move", Json::Bool(updated.effect.move_mm)),
                    ("profile", Json::Bool(updated.effect.profile)),
                ]),
            ),
            (
                "changed_layers",
                Json::Array(updated.changed_layers.iter().map(Json::text).collect()),
            ),
            ("element", element),
            ("revision", revision_json(&updated.revision)),
            ("footprint", footprint_json(updated.footprint.as_ref())),
        ]),
        &lookups,
    ))
}

/// One contour edit of a plate (A12.3, `move-plate-vertex`, `move-plate-edge`,
/// `insert-plate-vertex`, `delete-plate-vertex`, `set-plate-corner`). The engine's pure edit
/// functions rewrite the authored contour and its sparse corner list, and the edit commits
/// through `update_element` as one shape-changing patch: the kernel revalidates the new contour,
/// every hole and cut replays, a linked definition group follows and the revision is one undo
/// unit. Retry follows the documented `UpdateElement` contract, decided from the head state.
fn contour_edit_command(
    store: &RevisionStore,
    options: &BTreeMap<&str, &str>,
    command: &'static str,
) -> Run<Json> {
    let mut source = IdSource::system();
    let mut fresh = || {
        source.next_id().map_err(|_| Refusal {
            rule_id: None,
            code: ErrorCode::BackendUnavailable,
            message: "no identity could be generated",
        })
    };
    let given = |key: &str| options.get(key).copied();
    let target_id = ElementId::parse(given("--id").ok_or_else(|| invalid("--id is required"))?)
        .map_err(id_error)?;
    let index = |key: &'static str| -> Run<usize> {
        options
            .get(key)
            .map(|text| {
                text.trim()
                    .parse::<usize>()
                    .map_err(|_| invalid("the index is not a whole number"))
            })
            .transpose()?
            .ok_or_else(|| invalid("a required index is missing"))
    };
    let xy = |key: &'static str| -> Run<[f64; 2]> {
        let [x, y] = numbers_list(
            given(key).ok_or_else(|| invalid("a required point is missing"))?,
            2,
        )?[..] else {
            return Err(invalid("a contour edit point is two numbers"));
        };
        Ok([x, y])
    };
    let context = crate::command_context::parse(options, &mut fresh)?;
    let (edit, done) = match command {
        "move-plate-vertex" => (
            ContourEdit::MoveVertex {
                vertex: index("--vertex")?,
                to: xy("--to")?,
            },
            "plate_vertex_moved",
        ),
        "move-plate-edge" => (
            ContourEdit::MoveEdge {
                edge: index("--edge")?,
                delta: xy("--delta")?,
            },
            "plate_edge_moved",
        ),
        "insert-plate-vertex" => (
            ContourEdit::InsertVertex {
                edge: index("--edge")?,
                at: xy("--point")?,
            },
            "plate_vertex_inserted",
        ),
        "delete-plate-vertex" => (
            ContourEdit::DeleteVertex {
                vertex: index("--vertex")?,
            },
            "plate_vertex_deleted",
        ),
        _ => (
            ContourEdit::SetCorner {
                vertex: index("--vertex")?,
                treatment: match given("--corner")
                    .ok_or_else(|| invalid("--corner is required"))?
                    .trim()
                {
                    "sharp" | "none" => None,
                    text => Some(corner_treatment(text)?),
                },
            },
            "plate_corner_set",
        ),
    };
    let updated = edit_contour(store, &context, target_id, &edit, None, &mut NoFault)?;
    let element = match &updated.element {
        UpdatedPart::Evaluated(PartRecord::Plate(edited)) => plate_json(edited)?,
        // The edit left the plate authored-only; its inputs are the result.
        UpdatedPart::AuthoredOnly(retained) => unsupported_plate_json(retained)?,
        UpdatedPart::Evaluated(PartRecord::Member(_)) => {
            return Err(Refusal {
                rule_id: None,
                code: ErrorCode::IntegrityError,
                message: "a contour edit reported a non-plate element",
            });
        }
    };
    let outcome = if updated.replayed {
        "contour_edit_replayed"
    } else {
        done
    };
    Ok(Json::object([
        ("outcome", Json::text(outcome)),
        ("op_id", Json::text(context.op_id.to_string())),
        (
            "effect",
            Json::object([
                ("name", Json::Bool(updated.effect.name)),
                ("class", Json::Bool(updated.effect.class)),
                ("material", Json::Bool(updated.effect.material)),
                ("shape", Json::Bool(updated.effect.shape)),
                ("placement", Json::Bool(updated.effect.placement)),
                ("orientation", Json::Bool(updated.effect.orientation)),
                ("level", Json::Bool(updated.effect.level)),
            ]),
        ),
        (
            "changed_layers",
            Json::Array(updated.changed_layers.iter().map(Json::text).collect()),
        ),
        ("element", element),
        ("revision", revision_json(&updated.revision)),
        ("footprint", footprint_json(updated.footprint.as_ref())),
    ]))
}

/// The engine's `CutByPlane` (A03, amendment A-2) through the real adapter: appends one
/// `plane_cut` record, rebuilds the mesh and the quantities, and publishes the revision.
fn cut_command(
    store: &RevisionStore,
    options: &BTreeMap<&str, &str>,
    update: bool,
    remove: bool,
) -> Run<Json> {
    let mut source = IdSource::system();
    let mut fresh = || {
        source.next_id().map_err(|_| Refusal {
            rule_id: None,
            code: ErrorCode::BackendUnavailable,
            message: "no identity could be generated",
        })
    };
    let given = |key: &str| options.get(key).copied();
    let target_id = ElementId::parse(given("--id").ok_or_else(|| invalid("--id is required"))?)
        .map_err(id_error)?;
    let operation_id =
        OpId::parse(given("--operation-id").ok_or_else(|| invalid("--operation-id is required"))?)
            .map_err(id_error)?;
    let op_id = match given("--op-id") {
        Some(text) => OpId::parse(text).map_err(crate::plate_cmd::context_id_error)?,
        None => OpId::from_uuid(fresh()?),
    };
    let revision_id = match given("--revision-id") {
        Some(text) => RevisionId::parse(text).map_err(crate::plate_cmd::context_id_error)?,
        None => RevisionId::from_uuid(fresh()?),
    };
    let actor = match given("--actor-id") {
        Some(text) => Uuid7::parse(text).map_err(Refusal::from)?,
        None => Uuid7::parse(&fresh()?.to_string()).map_err(Refusal::from)?,
    };
    let project = match given("--project-id") {
        Some(text) => ProjectId::parse(text).map_err(crate::plate_cmd::context_id_error)?,
        None => ProjectId::from_uuid(fresh()?),
    };
    let workspace = match given("--workspace-id") {
        Some(text) => WorkspaceId::parse(text).map_err(crate::plate_cmd::context_id_error)?,
        None => WorkspaceId::from_uuid(fresh()?),
    };
    let command = CutByPlane {
        target_id,
        operation_id,
        point_mm: if remove {
            [0.0; 3]
        } else {
            translation(given("--point").ok_or_else(|| invalid("--point is required"))?)?
        },
        normal: if remove {
            [1.0, 0.0, 0.0]
        } else {
            translation(given("--normal").ok_or_else(|| invalid("--normal is required"))?)?
        },
        keep: if remove {
            KeepSide::Negative
        } else {
            keep_side(options)?
        },
    };
    if remove {
        let r = beamcraft_commands::cut::remove_cut_record(
            store,
            &beamcraft_commands::cut::RemoveCutRequest {
                op_id,
                revision_id,
                actor,
                project,
                workspace,
                command: steel::model::command::RemoveCut {
                    target_id,
                    operation_id,
                },
            },
            &mut NoFault,
        )?;
        let element = match &r.element {
            CutElement::Plate(p) => plate_json(p)?,
            CutElement::Member(m) => member_json(m)?,
        };
        return Ok(Json::object([
            (
                "outcome",
                Json::text(if r.replayed {
                    "cut_removal_replayed"
                } else {
                    "cut_removed"
                }),
            ),
            ("op_id", Json::text(op_id.to_string())),
            ("removed_record", Json::text(operation_id.to_string())),
            ("element", element),
            ("revision", revision_json(&r.revision)),
            ("footprint", footprint_json(r.footprint.as_ref())),
        ]));
    }
    let apply = if update {
        beamcraft_commands::cut::update_cut_record
    } else {
        cut_by_plane_record
    };
    let cut = apply(
        store,
        &CutRequest {
            op_id,
            revision_id,
            actor,
            project,
            workspace,
            command,
        },
        &mut NoFault,
    )?;
    let element = match &cut.element {
        CutElement::Plate(record) => plate_json(record)?,
        CutElement::Member(record) => member_json(record)?,
    };
    Ok(Json::object([
        (
            "outcome",
            Json::text(if cut.replayed {
                "cut_replayed"
            } else if update {
                "cut_updated"
            } else {
                "cut_applied"
            }),
        ),
        ("op_id", Json::text(op_id.to_string())),
        (
            "record",
            Json::object([
                ("operation_id", Json::text(operation_id.to_string())),
                ("ordinal", Json::uint(u64::from(cut.ordinal))),
            ]),
        ),
        ("element", element),
        ("revision", revision_json(&cut.revision)),
        ("footprint", footprint_json(cut.footprint.as_ref())),
    ]))
}

/// `chamfer-edge` and `update-chamfer` (A13): a chamfer along a straight outer edge.
fn chamfer_edge_command(
    store: &RevisionStore,
    options: &BTreeMap<&str, &str>,
    update: bool,
) -> Run<Json> {
    use steel::model::edge_cut::{ChamferEdge, EdgeEnd, EdgeShape};
    let given = |key: &str| options.get(key).copied();
    let required =
        |key: &'static str, message: &'static str| given(key).ok_or_else(|| invalid(message));
    let target_id = ElementId::parse(required("--id", "--id is required")?).map_err(id_error)?;
    let operation_id =
        OpId::parse(required("--operation-id", "--operation-id is required")?).map_err(id_error)?;
    let length = |key: &str| -> Run<Option<f64>> {
        given(key)
            .map(|text| text.parse::<f64>())
            .transpose()
            .map_err(|_| invalid("a number is malformed"))
    };
    let end = |kind: &str, size: &str| -> Run<EdgeEnd> {
        EdgeEnd::parse(
            given(kind).unwrap_or("full"),
            length(size)?.unwrap_or_default(),
        )
        .ok_or_else(|| invalid("an end is full, straight, or bevelled with a length"))
    };
    let first = length("--distance-x")?.ok_or_else(|| invalid("--distance-x is required"))?;
    let command = ChamferEdge {
        target_id,
        operation_id,
        points_mm: [
            translation(required("--from", "--from is required")?)?,
            translation(required("--to", "--to is required")?)?,
        ],
        first_face: given("--face").map(translation).transpose()?,
        shape: EdgeShape::parse(given("--shape").unwrap_or("straight"))
            .ok_or_else(|| invalid("--shape is straight, round, hollow or square"))?,
        distances_mm: [first, length("--distance-y")?.unwrap_or(first)],
        ends: [
            end("--from-end", "--from-end-length")?,
            end("--to-end", "--to-end-length")?,
        ],
    };
    let mut source = IdSource::system();
    let context = crate::command_context::parse(options, &mut || {
        source.next_id().map_err(|_| Refusal {
            rule_id: None,
            code: ErrorCode::BackendUnavailable,
            message: "no identity could be generated",
        })
    })?;
    let op_id = context.op_id;
    let cut = beamcraft_commands::cut::chamfer_edge_record(
        store,
        &context,
        &command,
        update,
        &mut NoFault,
    )?;
    let element = match &cut.element {
        CutElement::Plate(record) => plate_json(record)?,
        CutElement::Member(record) => member_json(record)?,
    };
    let outcome = match (cut.replayed, update) {
        (true, _) => "chamfer_replayed",
        (false, true) => "chamfer_updated",
        (false, false) => "chamfer_created",
    };
    Ok(Json::object([
        ("outcome", Json::text(outcome)),
        ("op_id", Json::text(op_id.to_string())),
        (
            "record",
            Json::object([
                ("operation_id", Json::text(operation_id.to_string())),
                ("ordinal", Json::uint(u64::from(cut.ordinal))),
            ]),
        ),
        ("element", element),
        ("revision", revision_json(&cut.revision)),
        ("footprint", footprint_json(cut.footprint.as_ref())),
    ]))
}

/// Semicolon-separated `X,Y` pairs, the clockwise polygon of `cut-by-polygon` and `add-hole`.
fn polygon_pairs(text: &str) -> Run<Vec<[f64; 2]>> {
    text.split(';')
        .filter(|p| !p.trim().is_empty())
        .map(|pair| {
            let [x, y] = numbers_list(pair, 2)?[..] else {
                return Err(invalid("a polygon point has the wrong number of values"));
            };
            Ok([x, y])
        })
        .collect()
}

/// One A13 fabrication command (A13): the shared identity and ledger parsing of `cut_command`
/// and the per-command arguments, dispatched to `a13_record`.
fn a13_command(store: &RevisionStore, name: &str, options: &BTreeMap<&str, &str>) -> Run<Json> {
    let mut source = IdSource::system();
    let mut fresh = || {
        source.next_id().map_err(|_| Refusal {
            rule_id: None,
            code: ErrorCode::BackendUnavailable,
            message: "no identity could be generated",
        })
    };
    let given = |key: &str| options.get(key).copied();
    let element = |key: &'static str| -> Run<ElementId> {
        ElementId::parse(given(key).ok_or_else(|| invalid("an element id is required"))?)
            .map_err(id_error)
    };
    let operation_id =
        OpId::parse(given("--operation-id").ok_or_else(|| invalid("--operation-id is required"))?)
            .map_err(id_error)?;
    let op_id = match given("--op-id") {
        Some(text) => OpId::parse(text).map_err(id_error)?,
        None => OpId::from_uuid(fresh()?),
    };
    let revision_id = match given("--revision-id") {
        Some(text) => RevisionId::parse(text).map_err(id_error)?,
        None => RevisionId::from_uuid(fresh()?),
    };
    let actor = match given("--actor-id") {
        Some(text) => Uuid7::parse(text).map_err(Refusal::from)?,
        None => Uuid7::parse(&fresh()?.to_string()).map_err(Refusal::from)?,
    };
    let project = match given("--project-id") {
        Some(text) => ProjectId::parse(text).map_err(id_error)?,
        None => ProjectId::from_uuid(fresh()?),
    };
    let workspace = match given("--workspace-id") {
        Some(text) => WorkspaceId::parse(text).map_err(id_error)?,
        None => WorkspaceId::from_uuid(fresh()?),
    };
    let command = match name {
        "cut-by-line" => A13Command::Line(CutByLine {
            target_id: element("--id")?,
            operation_id,
            point_a_mm: translation(
                given("--point-a").ok_or_else(|| invalid("--point-a is required"))?,
            )?,
            point_b_mm: translation(
                given("--point-b").ok_or_else(|| invalid("--point-b is required"))?,
            )?,
            axis: translation(given("--axis").ok_or_else(|| invalid("--axis is required"))?)?,
            keep: keep_side(options)?,
        }),
        "cut-by-polygon" => {
            // The member form (epic #556 slice 1): `--axis-point "U,V,W"` and
            // `--axis-direction "X,Y,Z"` name the member-hole frame the polygon lives in,
            // through-cut only; the plate form takes neither.
            let member_frame = match (given("--axis-point"), given("--axis-direction")) {
                (None, None) => (None, None),
                (Some(point), Some(direction)) => {
                    let triple = |text: &str| -> Run<[f64; 3]> {
                        match numbers_list(text, 3)?[..] {
                            [a, b, c] => Ok([a, b, c]),
                            _ => Err(invalid("a member cut has the wrong number of values")),
                        }
                    };
                    (Some(triple(point)?), Some(triple(direction)?))
                }
                _ => {
                    return Err(invalid(
                        "--axis-point and --axis-direction are required together",
                    ));
                }
            };
            A13Command::Polygon(CutByPolygon {
                target_id: element("--id")?,
                operation_id,
                polygon_mm: polygon_pairs(
                    given("--polygon").ok_or_else(|| invalid("--polygon is required"))?,
                )?,
                axis_point_mm: member_frame.0,
                axis_direction: member_frame.1,
            })
        }
        "cut-by-part" => A13Command::Part(CutByPart {
            target_id: element("--id")?,
            operation_id,
            tool_id: element("--tool")?,
        }),
        "fit-end-to-part" => A13Command::Fit(FitEndToPart {
            target_id: element("--id")?,
            operation_id,
            tool_id: element("--tool")?,
        }),
        "fit-end-to-line" => A13Command::FitLine(FitEndToLine {
            target_id: element("--id")?,
            operation_id,
            point_a_mm: translation(
                given("--point-a").ok_or_else(|| invalid("--point-a is required"))?,
            )?,
            point_b_mm: translation(
                given("--point-b").ok_or_else(|| invalid("--point-b is required"))?,
            )?,
            axis: translation(given("--axis").ok_or_else(|| invalid("--axis is required"))?)?,
        }),
        "chamfer-part" => {
            let index = given("--vertex-index")
                .ok_or_else(|| invalid("--vertex-index is required"))?
                .parse::<usize>()
                .map_err(|_| invalid("--vertex-index is not a natural number"))?;
            let distance = |key: &'static str| -> Run<f64> {
                given(key)
                    .ok_or_else(|| invalid("a chamfer distance is required"))?
                    .parse::<f64>()
                    .map_err(|_| invalid("a number is malformed"))
            };
            A13Command::Chamfer(ChamferPart {
                target_id: element("--id")?,
                operation_id,
                vertex_index: index,
                first_distance_mm: distance("--first-distance")?,
                second_distance_mm: distance("--second-distance")?,
            })
        }
        "split-part" => A13Command::Split(SplitPart {
            target_id: element("--id")?,
            new_id: element("--new-id")?,
            operation_id,
            new_name: given("--new-name")
                .ok_or_else(|| invalid("--new-name is required"))?
                .to_owned(),
            point_mm: translation(given("--point").ok_or_else(|| invalid("--point is required"))?)?,
            normal: translation(given("--normal").ok_or_else(|| invalid("--normal is required"))?)?,
            keep: keep_side(options)?,
        }),
        "combine-parts" => A13Command::Combine(CombineParts {
            survivor_id: element("--survivor")?,
            consumed_id: element("--consumed")?,
            operation_id,
        }),
        _ => return Err(invalid("unknown command")),
    };
    let result = a13_record(
        store,
        &A13Request {
            op_id,
            revision_id,
            actor,
            project,
            workspace,
            command,
        },
        &mut NoFault,
    )?;
    let outcome = if result.replayed {
        "a13_replayed"
    } else {
        "a13_applied"
    };
    let mut fields = vec![
        ("outcome", Json::text(outcome)),
        ("op_id", Json::text(op_id.to_string())),
    ];
    if let Some(ordinal) = result.ordinal {
        fields.push((
            "record",
            Json::object([("ordinal", Json::uint(u64::from(ordinal)))]),
        ));
    }
    let element_json = |element: &CutElement| match element {
        CutElement::Plate(record) => plate_json(record),
        CutElement::Member(record) => member_json(record),
    };
    match result.elements.as_slice() {
        [kept, created] => {
            fields.push(("kept", element_json(kept)?));
            fields.push(("created", element_json(created)?));
        }
        [single] => fields.push(("element", element_json(single)?)),
        // The canonical element first, then the instance group members it re-authored.
        [single, instances @ ..] => {
            fields.push(("element", element_json(single)?));
            let instances = instances
                .iter()
                .map(element_json)
                .collect::<Result<Vec<_>, _>>()?;
            fields.push(("instances", Json::Array(instances)));
        }
        _ => return Err(invalid("the command produced no element")),
    }
    if let Some(deleted) = result.deleted {
        fields.push(("deleted", Json::text(deleted.to_string())));
    }
    fields.push(("revision", revision_json(&result.revision)));
    fields.push(("footprint", footprint_json(result.footprint.as_ref())));
    Ok(Json::Object(
        fields
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    ))
}

/// Runs `bend-plate` (A10): appends one fold or roll record to a plate and republishes the bent
/// body. The unfolded outline is the plate's authored contour, reported in `contour_points_mm`.
fn bend_command(store: &RevisionStore, options: &BTreeMap<&str, &str>) -> Run<Json> {
    let mut source = IdSource::system();
    let mut fresh = || {
        source.next_id().map_err(|_| Refusal {
            rule_id: None,
            code: ErrorCode::BackendUnavailable,
            message: "no identity could be generated",
        })
    };
    let given = |key: &str| options.get(key).copied();
    let id_text = |key: &str| -> Run<ElementId> {
        ElementId::parse(given(key).ok_or_else(|| invalid("--id is required"))?).map_err(id_error)
    };
    let operation_id =
        OpId::parse(given("--operation-id").ok_or_else(|| invalid("--operation-id is required"))?)
            .map_err(id_error)?;
    let op_id = match given("--op-id") {
        Some(text) => OpId::parse(text).map_err(id_error)?,
        None => OpId::from_uuid(fresh()?),
    };
    let revision_id = match given("--revision-id") {
        Some(text) => RevisionId::parse(text).map_err(id_error)?,
        None => RevisionId::from_uuid(fresh()?),
    };
    let actor = match given("--actor-id") {
        Some(text) => Uuid7::parse(text).map_err(Refusal::from)?,
        None => Uuid7::parse(&fresh()?.to_string()).map_err(Refusal::from)?,
    };
    let project = match given("--project-id") {
        Some(text) => ProjectId::parse(text).map_err(id_error)?,
        None => ProjectId::from_uuid(fresh()?),
    };
    let workspace = match given("--workspace-id") {
        Some(text) => WorkspaceId::parse(text).map_err(id_error)?,
        None => WorkspaceId::from_uuid(fresh()?),
    };
    let point = |key: &'static str| -> Run<[f64; 3]> {
        translation(given(key).ok_or_else(|| invalid("a bend line point is required"))?)
    };
    let positive = |key: &'static str| -> Run<f64> {
        let text = given(key).ok_or_else(|| invalid("a bend radius is required"))?;
        let value = text
            .parse::<f64>()
            .map_err(|_| invalid("a number is malformed"))?;
        if value <= 0.0 || !value.is_finite() {
            return Err(invalid("a bend radius must be positive"));
        }
        Ok(value)
    };
    let kind = given("--kind").ok_or_else(|| invalid("--kind is required"))?;
    let line_a = point("--point-a")?;
    let line_b = point("--point-b")?;
    let radius = positive("--radius")?;
    let spec = match kind {
        "fold" => {
            let angle = given("--angle-rad")
                .ok_or_else(|| invalid("--angle-rad is required for a fold"))?
                .parse::<f64>()
                .map_err(|_| invalid("a number is malformed"))?;
            if !angle.is_finite() || angle.abs() >= core::f64::consts::PI || angle == 0.0 {
                return Err(invalid(
                    "the fold angle must be finite, non-zero and inside (-pi, pi)",
                ));
            }
            BendSpec::Fold {
                a_mm: line_a,
                b_mm: line_b,
                radius_mm: radius,
                angle_rad: angle,
            }
        }
        "roll" => {
            let radius_b = match given("--radius-b") {
                Some(text) => {
                    let value = text
                        .parse::<f64>()
                        .map_err(|_| invalid("a number is malformed"))?;
                    if value <= 0.0 || !value.is_finite() {
                        return Err(invalid("a bend radius must be positive"));
                    }
                    Some(value)
                }
                None => None,
            };
            BendSpec::Roll {
                a_mm: line_a,
                b_mm: line_b,
                radius_mm: radius,
                radius_b_mm: radius_b,
            }
        }
        _ => return Err(invalid("--kind is fold or roll")),
    };
    let result = bend_plate_record(
        store,
        &BendRequest {
            op_id,
            revision_id,
            actor,
            project,
            workspace,
            command: BendPlate {
                target_id: id_text("--id")?,
                operation_id,
                spec,
            },
        },
        &mut NoFault,
    )?;
    let outcome = if result.replayed {
        "bend_replayed"
    } else {
        "bend_applied"
    };
    let mut fields = vec![
        ("outcome", Json::text(outcome)),
        ("op_id", Json::text(op_id.to_string())),
        ("element", plate_json(&result.plate)?),
        ("revision", revision_json(&result.revision)),
        ("footprint", footprint_json(result.footprint.as_ref())),
    ];
    if !result.changed_layers.is_empty() {
        fields.push((
            "changed_layers",
            Json::Array(
                result
                    .changed_layers
                    .iter()
                    .map(|layer| Json::text(layer.clone()))
                    .collect(),
            ),
        ));
    }
    Ok(Json::Object(
        fields
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    ))
}

/// Runs `cut-by-pass` (A10, the directional pass): drills a bent plate with a round pass that
/// starts at `--point`, runs along `--direction` (normalized) over `--depth`, and cuts every
/// flat portion it runs right through, one hole each, authored on the developed blank. The
/// reply lists the cut `portions` with their record identities and developed centres; a
/// replay reports the plate of the accepted revision.
fn cut_by_pass_command(store: &RevisionStore, options: &BTreeMap<&str, &str>) -> Run<Json> {
    let mut source = IdSource::system();
    let mut fresh = || {
        source.next_id().map_err(|_| Refusal {
            rule_id: None,
            code: ErrorCode::BackendUnavailable,
            message: "no identity could be generated",
        })
    };
    let given = |key: &str| options.get(key).copied();
    let operation_id =
        OpId::parse(given("--operation-id").ok_or_else(|| invalid("--operation-id is required"))?)
            .map_err(id_error)?;
    let op_id = match given("--op-id") {
        Some(text) => OpId::parse(text).map_err(id_error)?,
        None => OpId::from_uuid(fresh()?),
    };
    let revision_id = match given("--revision-id") {
        Some(text) => RevisionId::parse(text).map_err(id_error)?,
        None => RevisionId::from_uuid(fresh()?),
    };
    let actor = match given("--actor-id") {
        Some(text) => Uuid7::parse(text).map_err(Refusal::from)?,
        None => Uuid7::parse(&fresh()?.to_string()).map_err(Refusal::from)?,
    };
    let project = match given("--project-id") {
        Some(text) => ProjectId::parse(text).map_err(id_error)?,
        None => ProjectId::from_uuid(fresh()?),
    };
    let workspace = match given("--workspace-id") {
        Some(text) => WorkspaceId::parse(text).map_err(id_error)?,
        None => WorkspaceId::from_uuid(fresh()?),
    };
    let direction =
        translation(given("--direction").ok_or_else(|| invalid("--direction is required"))?)?;
    let squared = direction.iter().map(|v| v * v).sum::<f64>();
    if !squared.is_finite() || squared <= 0.0 {
        return Err(invalid("--direction is a non-zero vector"));
    }
    let norm = squared.sqrt();
    let size = |key: &'static str| -> Run<f64> {
        given(key)
            .ok_or_else(|| invalid("--depth and --diameter are required"))?
            .parse::<f64>()
            .map_err(|_| invalid("a number is malformed"))
    };
    let result = cut_by_pass_record(
        store,
        &CutByPassRequest {
            op_id,
            revision_id,
            actor,
            project,
            workspace,
            command: CutByPass {
                target_id: ElementId::parse(
                    given("--id").ok_or_else(|| invalid("--id is required"))?,
                )
                .map_err(id_error)?,
                operation_id,
                point_mm: translation(
                    given("--point").ok_or_else(|| invalid("--point is required"))?,
                )?,
                direction: direction.map(|v| v / norm),
                depth_mm: size("--depth")?,
                diameter_mm: size("--diameter")?,
            },
        },
        &mut NoFault,
    )?;
    let outcome = if result.replayed {
        "cut_by_pass_replayed"
    } else {
        "cut_by_pass_applied"
    };
    let mut fields = vec![
        ("outcome", Json::text(outcome)),
        ("op_id", Json::text(op_id.to_string())),
        ("element", plate_json(&result.plate)?),
        ("revision", revision_json(&result.revision)),
        ("footprint", footprint_json(result.footprint.as_ref())),
    ];
    if !result.holes.is_empty() {
        let portions = result
            .holes
            .iter()
            .map(|hole| {
                Ok(Json::object([
                    ("portion", Json::uint(hole.portion as u64)),
                    ("operation_id", Json::text(hole.operation_id.to_string())),
                    (
                        "centre_mm",
                        Json::Array(vec![num(hole.centre_mm[0])?, num(hole.centre_mm[1])?]),
                    ),
                ]))
            })
            .collect::<Run<Vec<_>>>()?;
        fields.push(("portions", Json::Array(portions)));
    }
    if !result.changed_layers.is_empty() {
        fields.push((
            "changed_layers",
            Json::Array(
                result
                    .changed_layers
                    .iter()
                    .map(|layer| Json::text(layer.clone()))
                    .collect(),
            ),
        ));
    }
    Ok(Json::Object(
        fields
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    ))
}

/// Comma-separated numbers, exactly `count` of them (the shared shape of every hole option).
fn numbers_list(text: &str, count: usize) -> Run<Vec<f64>> {
    let values: Vec<f64> = text
        .split(',')
        .map(|p| {
            p.trim()
                .parse::<f64>()
                .map_err(|_| invalid("a hole value is not a number"))
        })
        .collect::<Run<_>>()?;
    if values.len() == count {
        Ok(values)
    } else {
        Err(invalid("a hole has the wrong number of values"))
    }
}

/// The one hole of `add-hole` (A04, A04.2): a member target, `--axis-point "U,V,W"`
/// `--axis-direction "X,Y,Z"` `--diameter D` with an optional `--from F --to T` range (the F06
/// member-hole amendment), or a plate generator, `--polygon "X,Y;..."` (the clockwise polygon
/// itself), `--hole-rect "X,Y,W,H"` or `--hole-round "X,Y,D"`, in plate-local millimetres.
/// Exactly one target kind is accepted, and only the shape is parsed here: finiteness,
/// positivity and the caps are the model's admission (`hole` field), and a round hole is the
/// regular inscribed `N`-gon of F06 section 2 (A-2), whose `N` follows the contract's own
/// tolerance, so `--hole-segments` does not apply.
fn hole_spec(options: &BTreeMap<&str, &str>) -> Run<HoleSpec> {
    let given = |key: &str| options.get(key).copied();
    let plate_flags = ["--polygon", "--hole-rect", "--hole-round"]
        .iter()
        .filter(|key| given(key).is_some())
        .count();
    let member_flags = ["--axis-point", "--axis-direction", "--diameter"]
        .iter()
        .filter(|key| given(key).is_some())
        .count();
    if member_flags > 0 {
        if plate_flags > 0 {
            return Err(invalid(
                "a member hole takes --axis-point, --axis-direction and --diameter, without the plate generators",
            ));
        }
        if member_flags != 3 {
            return Err(invalid(
                "--axis-point, --axis-direction and --diameter are required together",
            ));
        }
        let member = |text: &str, count: usize| -> Run<[f64; 3]> {
            match numbers_list(text, count)?[..] {
                [a, b, c] => Ok([a, b, c]),
                _ => Err(invalid("a member hole has the wrong number of values")),
            }
        };
        let axis_point_mm = member(given("--axis-point").unwrap_or_default(), 3)?;
        let axis_direction = member(given("--axis-direction").unwrap_or_default(), 3)?;
        let extent = match (given("--from"), given("--to")) {
            (None, None) => HoleExtent::Through,
            (Some(from), Some(to)) => HoleExtent::Range {
                from_mm: numbers_list(from, 1)?.first().copied().unwrap_or(0.0),
                to_mm: numbers_list(to, 1)?.first().copied().unwrap_or(0.0),
            },
            _ => return Err(invalid("--from and --to are required together")),
        };
        let diameter = numbers_list(given("--diameter").unwrap_or_default(), 1)?;
        return Ok(HoleSpec::Member(steel::model::command::MemberHole {
            axis_point_mm,
            axis_direction,
            extent,
            diameter_mm: diameter.first().copied().unwrap_or(0.0),
        }));
    }
    let given_count = plate_flags;
    if given_count != 1 {
        return Err(invalid(
            "exactly one of --polygon, --hole-rect or --hole-round is required",
        ));
    }
    if let Some(text) = given("--polygon") {
        let points = text
            .split(';')
            .map(|item| match numbers_list(item, 2)?[..] {
                [x, y] => Ok([x, y]),
                _ => Err(invalid("a hole has the wrong number of values")),
            })
            .collect::<Run<Vec<_>>>()?;
        return Ok(HoleSpec::Polygon(points));
    }
    if let Some(text) = given("--hole-rect") {
        return match numbers_list(text, 4)?[..] {
            [x, y, w, h] => Ok(HoleSpec::Rectangle {
                corner_mm: [x, y],
                width_mm: w,
                height_mm: h,
            }),
            _ => Err(invalid("a hole has the wrong number of values")),
        };
    }
    let Some(text) = given("--hole-round") else {
        return Err(invalid(
            "exactly one of --polygon, --hole-rect or --hole-round is required",
        ));
    };
    match numbers_list(text, 3)?[..] {
        [x, y, d] => Ok(HoleSpec::Round {
            centre_mm: [x, y],
            diameter_mm: d,
        }),
        _ => Err(invalid("a hole has the wrong number of values")),
    }
}

/// The `add-hole` element response: a plate or a member, as the hole target decides.
fn hole_element_json(element: &beamcraft_commands::hole::HoleElement) -> Run<Json> {
    match element {
        beamcraft_commands::hole::HoleElement::Plate(record) => plate_json(record),
        beamcraft_commands::hole::HoleElement::Member(record) => member_json(record),
    }
}

/// The `add-hole` command (A04): one through-hole operation record on a plate, committed as
/// the next revision. The `--operation-id` is the record's identity and the logical operation
/// of the command; absent, a fresh id is generated.
fn add_hole_cli(
    store: &RevisionStore,
    options: &BTreeMap<&str, &str>,
    update: bool,
    remove: bool,
) -> Run<Json> {
    let mut source = IdSource::system();
    let mut fresh = || {
        source.next_id().map_err(|_| Refusal {
            rule_id: None,
            code: ErrorCode::BackendUnavailable,
            message: "no identity could be generated",
        })
    };
    let given = |key: &str| options.get(key).copied();
    let target_id = ElementId::parse(given("--id").ok_or_else(|| invalid("--id is required"))?)
        .map_err(id_error)?;
    let operation_id = match given("--operation-id") {
        Some(text) => OpId::parse(text).map_err(crate::plate_cmd::context_id_error)?,
        None if update || remove => return Err(invalid("--operation-id is required")),
        None => OpId::from_uuid(fresh()?),
    };
    let op_id = if update || remove {
        match given("--op-id") {
            Some(id) => OpId::parse(id).map_err(id_error)?,
            None => OpId::from_uuid(fresh()?),
        }
    } else {
        operation_id
    };
    let revision_id = match given("--revision-id") {
        Some(text) => RevisionId::parse(text).map_err(crate::plate_cmd::context_id_error)?,
        None => RevisionId::from_uuid(fresh()?),
    };
    let actor = match given("--actor-id") {
        Some(text) => Uuid7::parse(text).map_err(Refusal::from)?,
        None => Uuid7::parse(&fresh()?.to_string()).map_err(Refusal::from)?,
    };
    let project = match given("--project-id") {
        Some(text) => ProjectId::parse(text).map_err(crate::plate_cmd::context_id_error)?,
        None => ProjectId::from_uuid(fresh()?),
    };
    let workspace = match given("--workspace-id") {
        Some(text) => WorkspaceId::parse(text).map_err(crate::plate_cmd::context_id_error)?,
        None => WorkspaceId::from_uuid(fresh()?),
    };
    if remove {
        let r = beamcraft_commands::hole::remove_hole_command(
            store,
            &beamcraft_commands::hole::RemoveHoleRequest {
                op_id,
                revision_id,
                actor,
                project,
                workspace,
                command: steel::model::command::RemoveHole {
                    target_id,
                    operation_id,
                },
            },
            &mut NoFault,
        )?;
        return Ok(Json::object([
            (
                "outcome",
                Json::text(if r.replayed {
                    "hole_removal_replayed"
                } else {
                    "hole_removed"
                }),
            ),
            ("op_id", Json::text(op_id.to_string())),
            ("removed_record", Json::text(operation_id.to_string())),
            ("element", hole_element_json(&r.element)?),
            ("revision", revision_json(&r.revision)),
            ("footprint", footprint_json(r.footprint.as_ref())),
        ]));
    }
    let apply = if update {
        beamcraft_commands::hole::update_hole_command
    } else {
        add_hole_command
    };
    let added = apply(
        store,
        &AddHoleRequest {
            op_id,
            revision_id,
            actor,
            project,
            workspace,
            command: AddHole {
                target_id,
                operation_id,
                hole: hole_spec(options)?,
            },
        },
        &mut NoFault,
    )?;
    let element = hole_element_json(&added.element)?;
    Ok(Json::object([
        (
            "outcome",
            Json::text(if added.replayed {
                if update {
                    "hole_update_replayed"
                } else {
                    "hole_add_replayed"
                }
            } else if update {
                "hole_updated"
            } else {
                "hole_added"
            }),
        ),
        ("op_id", Json::text(op_id.to_string())),
        (
            "changed_layers",
            Json::Array(added.changed_layers.iter().map(Json::text).collect()),
        ),
        ("element", element),
        ("revision", revision_json(&added.revision)),
        ("footprint", footprint_json(added.footprint.as_ref())),
    ]))
}

fn delete_command(store: &RevisionStore, options: &BTreeMap<&str, &str>) -> Run<Json> {
    let mut source = IdSource::system();
    let mut fresh = || {
        source.next_id().map_err(|_| Refusal {
            rule_id: None,
            code: ErrorCode::BackendUnavailable,
            message: "no identity could be generated",
        })
    };
    let given = |key: &str| options.get(key).copied();
    let target_id = ElementId::parse(given("--id").ok_or_else(|| invalid("--id is required"))?)
        .map_err(id_error)?;
    let op_id = match given("--op-id") {
        Some(text) => OpId::parse(text).map_err(crate::plate_cmd::context_id_error)?,
        None => OpId::from_uuid(fresh()?),
    };
    let revision_id = match given("--revision-id") {
        Some(text) => RevisionId::parse(text).map_err(crate::plate_cmd::context_id_error)?,
        None => RevisionId::from_uuid(fresh()?),
    };
    let actor = match given("--actor-id") {
        Some(text) => Uuid7::parse(text).map_err(Refusal::from)?,
        None => Uuid7::parse(&fresh()?.to_string()).map_err(Refusal::from)?,
    };
    let project = match given("--project-id") {
        Some(text) => ProjectId::parse(text).map_err(crate::plate_cmd::context_id_error)?,
        None => ProjectId::from_uuid(fresh()?),
    };
    let workspace = match given("--workspace-id") {
        Some(text) => WorkspaceId::parse(text).map_err(crate::plate_cmd::context_id_error)?,
        None => WorkspaceId::from_uuid(fresh()?),
    };
    let deleted = delete_element(
        store,
        &DeleteRequest {
            op_id,
            revision_id,
            actor,
            project,
            workspace,
            command: DeleteElement { target_id },
        },
        &mut NoFault,
    )?;
    Ok(Json::object([
        (
            "outcome",
            Json::text(if deleted.replayed {
                "element_delete_replayed"
            } else {
                "element_deleted"
            }),
        ),
        ("op_id", Json::text(op_id.to_string())),
        ("element_id", Json::text(target_id.to_string())),
        (
            "kind",
            deleted.kind.map_or(Json::Null, |k| {
                Json::text(match k {
                    DeletedKind::Plate => "plate",
                    DeletedKind::Member => "member",
                    DeletedKind::Assembly => "assembly",
                    DeletedKind::Weld => "weld",
                    DeletedKind::Bolt => "bolt",
                    DeletedKind::Level => "level",
                    DeletedKind::Grid => "grid",
                    DeletedKind::Construction => "construction",
                    DeletedKind::Annotation => "annotation",
                    DeletedKind::Record => "record",
                })
            }),
        ),
        (
            "changed_layers",
            Json::Array(deleted.changed_layers.iter().map(Json::text).collect()),
        ),
        ("revision", revision_json(&deleted.revision)),
        ("footprint", footprint_json(deleted.footprint.as_ref())),
    ]))
}

fn copy_command(
    store: &RevisionStore,
    options: &BTreeMap<&str, &str>,
    instance: bool,
) -> Run<Json> {
    let raw_ids = options
        .get("--id")
        .copied()
        .ok_or_else(|| invalid("--id is required"))?;
    let source_ids: Vec<ElementId> = if !instance && raw_ids.contains(',') {
        raw_ids
            .split(',')
            .map(|item| ElementId::parse(item.trim()).map_err(id_error))
            .collect::<Run<Vec<_>>>()?
    } else {
        vec![ElementId::parse(raw_ids).map_err(id_error)?]
    };
    if source_ids.len() == 1
        && let Some(&source_id) = source_ids.first()
        && (beamcraft_commands::grid::grids(store)?
            .iter()
            .any(|g| g.id == source_id)
            || options.contains_key("--new-axis-ids"))
    {
        if instance {
            return Err(invalid("a grid cannot be a part instance"));
        }
        return crate::grid_cmd::copy_command(store, options);
    }

    let mut source = IdSource::system();
    let mut fresh = || {
        source.next_id().map_err(|_| Refusal {
            rule_id: None,
            code: ErrorCode::BackendUnavailable,
            message: "no identity could be generated",
        })
    };
    let given = |key: &str| options.get(key).copied();
    let op_id = match given("--op-id") {
        Some(text) => OpId::parse(text).map_err(crate::plate_cmd::context_id_error)?,
        None => OpId::from_uuid(fresh()?),
    };
    let revision_id = match given("--revision-id") {
        Some(text) => RevisionId::parse(text).map_err(crate::plate_cmd::context_id_error)?,
        None => RevisionId::from_uuid(fresh()?),
    };
    let actor = match given("--actor-id") {
        Some(text) => Uuid7::parse(text).map_err(Refusal::from)?,
        None => Uuid7::parse(&fresh()?.to_string()).map_err(Refusal::from)?,
    };
    let project = match given("--project-id") {
        Some(text) => ProjectId::parse(text).map_err(crate::plate_cmd::context_id_error)?,
        None => ProjectId::from_uuid(fresh()?),
    };
    let workspace = match given("--workspace-id") {
        Some(text) => WorkspaceId::parse(text).map_err(crate::plate_cmd::context_id_error)?,
        None => WorkspaceId::from_uuid(fresh()?),
    };
    // T03: the two-point form of the copy offset; exclusive with the explicit offset.
    let copy_from = given("--copy-from").map(translation).transpose()?;
    let copy_to = given("--copy-to").map(translation).transpose()?;
    if copy_from.is_some() != copy_to.is_some() {
        return Err(invalid("--copy-from and --copy-to are given together"));
    }
    if copy_from.is_some() && given("--offset").is_some() {
        return Err(invalid("--offset and --copy-from/--copy-to are exclusive"));
    }
    let offset_mm = if let Some((from, to)) = copy_from.zip(copy_to) {
        translation_between(from, to)
    } else {
        given("--offset").map_or(Ok([0.0; 3]), translation)?
    };
    let displaced = copy_from.is_some() || given("--offset").is_some();
    let transform = match turns(options)? {
        (None, None) => SelectionTransform::Move(offset_mm),
        _ if instance => {
            return Err(invalid(
                "an instance copy is displaced, not turned or mirrored",
            ));
        }
        (Some(rotate), None) if !displaced => SelectionTransform::Rotate(rotate),
        (None, Some(mirror)) if !displaced => SelectionTransform::Mirror(mirror),
        _ => return Err(invalid("give one of an offset, a rotation or a mirror")),
    };
    if instance {
        let source_id = *source_ids
            .first()
            .ok_or_else(|| invalid("--id is required"))?;
        let new_id = match given("--new-id") {
            Some(text) => ElementId::parse(text).map_err(id_error)?,
            None => ElementId::from_uuid(crate::command_context::default_id(
                options.get("--op-id").copied(),
                "new_id/0",
                &mut fresh,
            )?),
        };
        let copied = copy_instance(
            store,
            &CopyRequest {
                op_id,
                revision_id,
                actor,
                project,
                workspace,
                command: CopyElement {
                    source_id,
                    new_id,
                    name: given("--name").map(str::to_owned),
                    offset_mm,
                },
            },
            &mut NoFault,
        )?;
        let element = match &copied.element {
            PartRecord::Plate(record) => plate_json(record)?,
            PartRecord::Member(record) => member_json(record)?,
        };
        return Ok(Json::object([
            (
                "outcome",
                Json::text(if copied.replayed {
                    "element_copy_replayed"
                } else {
                    "element_copied"
                }),
            ),
            ("op_id", Json::text(op_id.to_string())),
            ("source_id", Json::text(source_id.to_string())),
            (
                "changed_layers",
                Json::Array(copied.changed_layers.iter().map(Json::text).collect()),
            ),
            ("element", element),
            ("revision", revision_json(&copied.revision)),
            ("footprint", footprint_json(copied.footprint.as_ref())),
        ]));
    }

    let new_ids = match given("--new-id") {
        Some(text) if text.contains(',') => Some(
            text.split(',')
                .map(|item| ElementId::parse(item.trim()).map_err(id_error))
                .collect::<Run<Vec<_>>>()?,
        ),
        Some(text) => Some(vec![ElementId::parse(text).map_err(id_error)?]),
        None if source_ids.len() == 1 => Some(vec![ElementId::from_uuid(
            crate::command_context::default_id(
                options.get("--op-id").copied(),
                "new_id/0",
                &mut fresh,
            )?,
        )]),
        None => None,
    };
    let copied = copy_selection(
        store,
        &CopySelectionRequest {
            op_id,
            revision_id,
            actor,
            project,
            workspace,
            source_ids: source_ids.clone(),
            new_ids,
            name: given("--name").map(str::to_owned),
            transform,
        },
        &mut NoFault,
    )?;
    let part_json = |part: &PartRecord| match part {
        PartRecord::Plate(record) => plate_json(record),
        PartRecord::Member(record) => member_json(record),
    };
    let first = copied
        .elements
        .first()
        .ok_or_else(|| invalid("no part was copied"))?;
    let element = part_json(first)?;
    let mut fields = vec![
        (
            "outcome",
            Json::text(if copied.replayed {
                "element_copy_replayed"
            } else {
                "element_copied"
            }),
        ),
        ("op_id", Json::text(op_id.to_string())),
    ];
    if let [source_id] = source_ids.as_slice() {
        fields.push(("source_id", Json::text(source_id.to_string())));
    } else {
        fields.push((
            "source_ids",
            Json::Array(
                source_ids
                    .iter()
                    .map(|id| Json::text(id.to_string()))
                    .collect(),
            ),
        ));
    }
    fields.extend([
        (
            "changed_layers",
            Json::Array(copied.changed_layers.iter().map(Json::text).collect()),
        ),
        ("element", element),
    ]);
    if copied.elements.len() > 1 {
        let elements = copied
            .elements
            .iter()
            .map(part_json)
            .collect::<Run<Vec<_>>>()?;
        fields.push(("elements", Json::Array(elements)));
    }
    if !copied.bolt_groups.is_empty() {
        fields.push((
            "bolt_groups",
            Json::Array(
                copied
                    .bolt_groups
                    .iter()
                    .map(|id| Json::text(id.to_string()))
                    .collect(),
            ),
        ));
    }
    fields.extend([
        ("revision", revision_json(&copied.revision)),
        ("footprint", footprint_json(copied.footprint.as_ref())),
    ]);
    Ok(Json::Object(
        fields.into_iter().map(|(k, v)| (k.to_owned(), v)).collect(),
    ))
}

/// The `create-lofted-plate` command (A11): a plate between two contours that need not be
/// coplanar. Both contours parse like `--contour` of `create-plate`; winding, planarity, the
/// equal vertex count and the certified loft are the engine's, and a twisted or
/// self-intersecting correspondence refuses the command before anything is written.
fn lofted_create(
    store: &RevisionStore,
    options: &BTreeMap<&str, &str>,
    candidates: &mut Vec<Json>,
) -> Run<Json> {
    let mut source = IdSource::system();
    let mut fresh = || {
        source.next_id().map_err(|_| Refusal {
            rule_id: None,
            code: ErrorCode::BackendUnavailable,
            message: "no identity could be generated",
        })
    };
    let given = |key: &str| options.get(key).copied();
    let new_id = match given("--new-id") {
        Some(text) => ElementId::parse(text).map_err(id_error)?,
        None => ElementId::from_uuid(crate::command_context::default_id(
            options.get("--op-id").copied(),
            "new_id/0",
            &mut fresh,
        )?),
    };
    let op_id = match given("--op-id") {
        Some(text) => OpId::parse(text).map_err(crate::plate_cmd::context_id_error)?,
        None => OpId::from_uuid(fresh()?),
    };
    let revision_id = match given("--revision-id") {
        Some(text) => RevisionId::parse(text).map_err(crate::plate_cmd::context_id_error)?,
        None => RevisionId::from_uuid(fresh()?),
    };
    let actor = match given("--actor-id") {
        Some(text) => Uuid7::parse(text).map_err(Refusal::from)?,
        None => Uuid7::parse(&fresh()?.to_string()).map_err(Refusal::from)?,
    };
    let project = match given("--project-id") {
        Some(text) => ProjectId::parse(text).map_err(crate::plate_cmd::context_id_error)?,
        None => ProjectId::from_uuid(fresh()?),
    };
    let workspace = match given("--workspace-id") {
        Some(text) => WorkspaceId::parse(text).map_err(crate::plate_cmd::context_id_error)?,
        None => WorkspaceId::from_uuid(fresh()?),
    };
    let start = contour_points(given("--start").ok_or_else(|| invalid("--start is required"))?)?;
    let end = contour_points(given("--end").ok_or_else(|| invalid("--end is required"))?)?;
    let mut lookups = Lookups::default();
    let command = CreateLoftedPlate {
        new_id,
        name: given("--name").unwrap_or("Lofted plate").to_owned(),
        class: given("--class")
            .map(|v| {
                v.parse::<i32>()
                    .map_err(|_| invalid("class must be an int32"))
            })
            .transpose()?
            .unwrap_or(0),
        start_points_mm: start,
        end_points_mm: end,
        placement: Placement {
            translation_mm: given("--translation").map_or(Ok([0.0; 3]), translation)?,
            orientation_xyzw: given("--orientation-xyzw")
                .map_or(Ok([0.0, 0.0, 0.0, 1.0]), quaternion)?,
        },
        material_digest: selected(
            store,
            options,
            ("--material-digest", "--material"),
            Namespace::Material,
            None,
            candidates,
            &mut lookups,
        )?,
    };
    let created = beamcraft_commands::loft::create_lofted(
        store,
        &beamcraft_commands::loft::LoftRequest {
            op_id,
            revision_id,
            actor,
            project,
            workspace,
            command,
        },
        &mut NoFault,
    )?;
    let geometry = Json::object([
        ("volume_mm3", num(created.volume_mm3)?),
        ("volume_m3", num(created.volume_mm3 / 1_000_000_000.0)?),
        ("area_mm2", created.area_mm2.map_or(Ok(Json::Null), num)?),
        ("mesh_digest", Json::text(created.mesh_digest.as_str())),
        ("triangles", Json::uint(created.triangles as u64)),
    ]);
    Ok(with_lookups(
        Json::object([
            (
                "outcome",
                Json::text(if created.replayed {
                    "lofted_plate_replayed"
                } else {
                    "lofted_plate_created"
                }),
            ),
            ("op_id", Json::text(op_id.to_string())),
            (
                "plate",
                Json::object([
                    ("id", Json::text(created.plate.id.to_string())),
                    ("name", Json::text(created.plate.name.as_str())),
                    ("class", num(f64::from(created.plate.class))?),
                ]),
            ),
            (
                "start_points_mm",
                Json::Array(
                    created
                        .plate
                        .start_points_mm
                        .iter()
                        .map(point_json)
                        .collect(),
                ),
            ),
            (
                "end_points_mm",
                Json::Array(created.plate.end_points_mm.iter().map(point_json).collect()),
            ),
            ("geometry", geometry),
            ("revision", revision_json(&created.revision)),
            ("footprint", footprint_json(created.footprint.as_ref())),
        ]),
        &lookups,
    ))
}

/// One authored contour point as a JSON array.
fn point_json(point: &[f64; 3]) -> Json {
    Json::Array(
        point
            .iter()
            .map(|v| num(*v).unwrap_or(Json::Null))
            .collect(),
    )
}

/// The `inspect-lofted-plates` command (A11): the committed lofted plates of the verified
/// head with their stored quantity records.
fn lofted_inspect(store: &RevisionStore) -> Run<Json> {
    let views = beamcraft_commands::loft::lofted_plates(store)?;
    let plates = views
        .iter()
        .map(|view| {
            Ok(Json::object([
                ("id", Json::text(view.id.to_string())),
                ("name", Json::text(view.name.as_str())),
                ("class", num(f64::from(view.class))?),
                ("volume_mm3", view.volume_mm3.map_or(Ok(Json::Null), num)?),
                (
                    "volume_status",
                    view.volume_status.as_deref().map_or(Json::Null, Json::text),
                ),
                ("mass_kg", view.mass_kg.map_or(Ok(Json::Null), num)?),
                (
                    "mass_status",
                    view.mass_status.as_deref().map_or(Json::Null, Json::text),
                ),
                (
                    "algorithm",
                    view.algorithm.as_deref().map_or(Json::Null, Json::text),
                ),
                ("triangles", Json::uint(view.triangles as u64)),
            ]))
        })
        .collect::<Run<Vec<_>>>()?;
    Ok(Json::object([
        ("outcome", Json::text("lofted_plates")),
        ("count", Json::uint(plates.len() as u64)),
        ("plates", Json::Array(plates)),
    ]))
}

/// The relative rotation and mirror a command line names, for one part or a selection.
fn turns(options: &BTreeMap<&str, &str>) -> Run<(Option<ElementRotate>, Option<ElementMirror>)> {
    let given = |key: &str| options.get(key).copied();
    let rotate = match (
        given("--rotate-about"),
        given("--rotate-axis"),
        given("--rotate-angle"),
    ) {
        (None, None, None) => None,
        (about, axis, angle) => {
            let (about, axis, angle) = (
                about.ok_or_else(|| invalid("--rotate-about is required"))?,
                axis.ok_or_else(|| invalid("--rotate-axis is required"))?,
                angle.ok_or_else(|| invalid("--rotate-angle is required"))?,
            );
            Some(ElementRotate {
                pivot_mm: translation(about)?,
                axis: translation(axis)?,
                angle_rad: angle
                    .parse::<f64>()
                    .map_err(|_| invalid("a number is malformed"))?,
            })
        }
    };
    let mirror = match (given("--mirror-point"), given("--mirror-normal")) {
        (None, None) => None,
        (point, normal) => Some(ElementMirror {
            point_mm: translation(point.ok_or_else(|| invalid("--mirror-point is required"))?)?,
            normal: translation(normal.ok_or_else(|| invalid("--mirror-normal is required"))?)?,
        }),
    };
    Ok((rotate, mirror))
}

/// `transform-elements` (T03): several parts moved, turned or mirrored together, with the bolt
/// groups between them, as one revision.
fn transform_command(store: &RevisionStore, options: &BTreeMap<&str, &str>) -> Run<Json> {
    let mut source = IdSource::system();
    let mut fresh = || {
        source.next_id().map_err(|_| Refusal {
            rule_id: None,
            code: ErrorCode::BackendUnavailable,
            message: "no identity could be generated",
        })
    };
    let given = |key: &str| options.get(key).copied();
    let ids = given("--id")
        .ok_or_else(|| invalid("--id is required"))?
        .split(',')
        .map(|item| ElementId::parse(item.trim()).map_err(id_error))
        .collect::<Run<Vec<_>>>()?;
    let context = crate::command_context::parse(options, &mut fresh)?;
    let step = match (given("--move-from"), given("--move-to")) {
        (None, None) => None,
        (Some(from), Some(to)) => Some(translation_between(translation(from)?, translation(to)?)),
        _ => return Err(invalid("--move-from and --move-to are given together")),
    };
    let transform = match (step, turns(options)?) {
        (Some(offset), (None, None)) => SelectionTransform::Move(offset),
        (None, (Some(rotate), None)) => SelectionTransform::Rotate(rotate),
        (None, (None, Some(mirror))) => SelectionTransform::Mirror(mirror),
        _ => {
            return Err(invalid(
                "give exactly one of a move, a rotation or a mirror",
            ));
        }
    };
    let op_id = context.op_id;
    let done = transform_selection(
        store,
        &TransformSelection {
            context,
            ids,
            transform,
        },
        &mut NoFault,
    )?;
    let list =
        |ids: &[ElementId]| Json::Array(ids.iter().map(|id| Json::text(id.to_string())).collect());
    Ok(Json::object([
        (
            "outcome",
            Json::text(if done.replayed {
                "elements_transform_replayed"
            } else {
                "elements_transformed"
            }),
        ),
        ("op_id", Json::text(op_id.to_string())),
        ("parts", list(&done.parts)),
        ("bolt_groups", list(&done.bolt_groups)),
        ("revision", revision_json(&done.revision)),
    ]))
}

/// The engine's `ArrayElements` (T03) through the real adapter: independent copies at the
/// stepped placements, one per distance (linear) or `--count` of them (polar), all authored in one revision so one undo step takes them back.
/// `array-linear` takes several sources (`--id UUID,UUID`, #854): every source is arrayed by the
/// same step and the whole group is one revision; `array-polar` keeps one source.
fn array_command(store: &RevisionStore, options: &BTreeMap<&str, &str>, polar: bool) -> Run<Json> {
    let mut source = IdSource::system();
    let mut fresh = || {
        source.next_id().map_err(|_| Refusal {
            rule_id: None,
            code: ErrorCode::BackendUnavailable,
            message: "no identity could be generated",
        })
    };
    let given = |key: &str| options.get(key).copied();
    let raw_id = given("--id").ok_or_else(|| invalid("--id is required"))?;
    let mut source_ids: Vec<ElementId> = if !polar && raw_id.contains(',') {
        raw_id
            .split(',')
            .map(|item| ElementId::parse(item.trim()).map_err(id_error))
            .collect::<Run<Vec<_>>>()?
    } else {
        vec![ElementId::parse(raw_id).map_err(id_error)?]
    };
    // A source named twice is arrayed once, as a selection copy copies it once.
    let mut named = BTreeSet::new();
    source_ids.retain(|id| named.insert(*id));
    let distances_mm = if polar {
        Vec::new()
    } else {
        array_distances(given("--distances").ok_or_else(|| invalid("--distances is required"))?)?
    };
    let count = if polar {
        let count: usize = given("--count")
            .ok_or_else(|| invalid("--count is required"))?
            .parse()
            .map_err(|_| invalid("count is not a whole number"))?;
        if count == 0 {
            return Err(invalid("count must be at least one"));
        }
        count
    } else {
        distances_mm.len()
    };
    // One array per source. A single source keeps its identity slots, so a retry of an array
    // committed before a group could be named rebuilds the same copies; a group numbers its
    // copies by source and index.
    let new_ids = (0..source_ids.len())
        .map(|source_index| {
            array_ids(count, |index| {
                let slot = if source_ids.len() == 1 {
                    format!("new_id/{index}")
                } else {
                    format!("new_id/{source_index}/{index}")
                };
                crate::command_context::default_id(given("--op-id"), &slot, &mut fresh)
                    .map(ElementId::from_uuid)
            })
        })
        .collect::<Run<Vec<_>>>()?;
    let context = crate::command_context::parse(options, &mut fresh)?;
    let step = if polar {
        ArrayStep::Polar {
            point_mm: translation(given("--point").ok_or_else(|| invalid("--point is required"))?)?,
            axis: translation(given("--axis").ok_or_else(|| invalid("--axis is required"))?)?,
            angle_rad: float(options, "--angle")?,
        }
    } else {
        ArrayStep::Linear {
            direction: translation(
                given("--direction").ok_or_else(|| invalid("--direction is required"))?,
            )?,
            distances_mm,
        }
    };
    let arrayed = array_selection(
        store,
        &ArraySelectionRequest {
            op_id: context.op_id,
            revision_id: context.revision_id,
            actor: context.actor,
            project: context.project,
            workspace: context.workspace,
            source_ids: source_ids.clone(),
            new_ids,
            name: given("--name").map(str::to_owned),
            step,
        },
        &mut NoFault,
    )?;
    let elements = arrayed
        .elements
        .iter()
        .map(|record| match record {
            PartRecord::Plate(record) => plate_json(record),
            PartRecord::Member(record) => member_json(record),
        })
        .collect::<Run<Vec<_>>>()?;
    let mut fields = vec![
        (
            "outcome",
            Json::text(if arrayed.replayed {
                "element_array_replayed"
            } else {
                "element_arrayed"
            }),
        ),
        ("op_id", Json::text(context.op_id.to_string())),
    ];
    if let [source_id] = source_ids.as_slice() {
        fields.push(("source_id", Json::text(source_id.to_string())));
    } else {
        fields.push((
            "source_ids",
            Json::Array(
                source_ids
                    .iter()
                    .map(|id| Json::text(id.to_string()))
                    .collect(),
            ),
        ));
    }
    fields.extend([
        (
            "changed_layers",
            Json::Array(arrayed.changed_layers.iter().map(Json::text).collect()),
        ),
        ("elements", Json::Array(elements)),
        ("revision", revision_json(&arrayed.revision)),
        ("footprint", footprint_json(arrayed.footprint.as_ref())),
    ]);
    Ok(Json::Object(
        fields.into_iter().map(|(k, v)| (k.to_owned(), v)).collect(),
    ))
}

fn workspace_json(status: &WorkspaceStatus) -> Json {
    Json::object([
        (
            "workspace_id",
            Json::text(status.meta.workspace_id.as_str()),
        ),
        ("user_id", Json::text(status.meta.user_id.as_str())),
        (
            "base_revision",
            Json::text(status.meta.base_revision.as_str()),
        ),
        ("base_is_current", Json::Bool(status.base_is_current)),
        (
            "rebase_sequence",
            Json::text(status.meta.rebase_sequence.to_string()),
        ),
        (
            "unsent_revisions",
            Json::text(status.unsent_revisions.to_string()),
        ),
        ("draft_head", revision_json(&status.draft_head)),
        ("published_head", revision_json(&status.published_head)),
        (
            "pending_conflicts",
            Json::Array(
                status
                    .pending_conflicts
                    .iter()
                    .map(beamcraft_commands::workspace::conflicts::conflict_json)
                    .collect(),
            ),
        ),
    ])
}

/// `undo-revision` / `redo-revision`: one step of the project store's own history, as Ctrl+Z in a
/// project opened without a personal workspace.
fn project_history_command(command: &str, options: &BTreeMap<&str, &str>) -> Run<Json> {
    let dir = std::path::Path::new(
        options
            .get("--store")
            .ok_or_else(|| invalid("--store is required"))?,
    );
    let blobs = BlobStore::new(dir).map_err(|e| Refusal {
        rule_id: None,
        code: e.code(),
        message: "store directory is not usable",
    })?;
    let store = RevisionStore::new(blobs);
    let mut source = IdSource::system();
    let mut uuid = |key: &str| -> Run<Uuid7> {
        match options.get(key) {
            Some(text) => Uuid7::parse(text).map_err(Refusal::from),
            None => source
                .next_id()
                .map_err(|_| Refusal {
                    rule_id: None,
                    code: ErrorCode::BackendUnavailable,
                    message: "no identity could be generated",
                })
                .and_then(|id| Uuid7::parse(&id.to_string()).map_err(Refusal::from)),
        }
    };
    let (direction, done, replayed) = if command == "undo-revision" {
        (Direction::Undo, "revision_undone", "revision_undo_replayed")
    } else {
        (Direction::Redo, "revision_redone", "revision_redo_replayed")
    };
    let stepped = project_step(
        &store,
        dir,
        direction,
        &Step {
            revision_id: uuid("--revision-id")?,
            op_id: uuid("--op-id")?,
        },
        &mut NoFault,
    )?;
    Ok(Json::object([
        (
            "outcome",
            Json::text(if stepped.replayed { replayed } else { done }),
        ),
        ("revision", revision_json(&stepped.revision)),
        (
            "restored_sequence",
            stepped
                .restored_sequence
                .map_or(Json::Null, |s| Json::text(s.to_string())),
        ),
        ("undo_units", Json::text(stepped.undo_units.to_string())),
        ("redo_units", Json::text(stepped.redo_units.to_string())),
    ]))
}

fn history_command(command: &str, options: &BTreeMap<&str, &str>) -> Run<Json> {
    let dir = std::path::Path::new(
        options
            .get("--workspace-dir")
            .ok_or_else(|| invalid("--workspace-dir is required"))?,
    );
    let blobs = BlobStore::new(dir).map_err(|e| Refusal {
        rule_id: None,
        code: e.code(),
        message: "workspace directory is not usable",
    })?;
    let workspace = RevisionStore::new(blobs);
    let units = |sequences: &[u64]| {
        Json::Array(
            sequences
                .iter()
                .map(|s| Json::text(s.to_string()))
                .collect(),
        )
    };
    if command == "inspect-workspace-history" {
        let line = timeline(&workspace, dir)?;
        return Ok(Json::object([
            ("outcome", Json::text("workspace_history")),
            ("draft_head", revision_json(&line.head_summary())),
            ("undo_units", Json::text(line.undo.len().to_string())),
            ("redo_units", Json::text(line.redo.len().to_string())),
            ("undo_restores_sequences", units(&line.undo)),
            ("redo_restores_sequences", units(&line.redo)),
        ]));
    }
    let mut source = IdSource::system();
    let mut uuid = |key: &str| -> Run<Uuid7> {
        match options.get(key) {
            Some(text) => Uuid7::parse(text).map_err(Refusal::from),
            None => source
                .next_id()
                .map_err(|_| Refusal {
                    rule_id: None,
                    code: ErrorCode::BackendUnavailable,
                    message: "no identity could be generated",
                })
                .and_then(|id| Uuid7::parse(&id.to_string()).map_err(Refusal::from)),
        }
    };
    let (direction, done, replayed) = if command == "undo-workspace" {
        (
            Direction::Undo,
            "workspace_undone",
            "workspace_undo_replayed",
        )
    } else {
        (
            Direction::Redo,
            "workspace_redone",
            "workspace_redo_replayed",
        )
    };
    let stepped = step(
        &workspace,
        dir,
        direction,
        &Step {
            revision_id: uuid("--revision-id")?,
            op_id: uuid("--op-id")?,
        },
        &mut NoFault,
    )?;
    Ok(Json::object([
        (
            "outcome",
            Json::text(if stepped.replayed { replayed } else { done }),
        ),
        ("revision", revision_json(&stepped.revision)),
        (
            "restored_sequence",
            stepped
                .restored_sequence
                .map_or(Json::Null, |s| Json::text(s.to_string())),
        ),
        ("undo_units", Json::text(stepped.undo_units.to_string())),
        ("redo_units", Json::text(stepped.redo_units.to_string())),
    ]))
}

fn workspace_command(
    store: &RevisionStore,
    command: &str,
    options: &BTreeMap<&str, &str>,
    candidates: &mut Vec<Json>,
) -> Run<Json> {
    let mut source = IdSource::system();
    let mut fresh = || -> Run<String> {
        source
            .next_id()
            .map(|id| id.to_string())
            .map_err(|_| Refusal {
                rule_id: None,
                code: ErrorCode::BackendUnavailable,
                message: "no identity could be generated",
            })
    };
    let given = |key: &str| options.get(key).copied();
    let dir = std::path::Path::new(
        given("--workspace-dir").ok_or_else(|| invalid("--workspace-dir is required"))?,
    );
    if command == "publish-workspace" && given("--revision-id").is_some() {
        return Err(invalid(
            "publish-workspace takes its revision id from the draft head",
        ));
    }
    let workspace = if command == "create-workspace" {
        beamcraft_commands::workspace::open_workspace_for_creation(store.blobs().root(), dir)?
    } else {
        beamcraft_commands::workspace::open_workspace(store.blobs().root(), dir)?
    };
    let uuid = |key: &str, fresh: &mut dyn FnMut() -> Run<String>| -> Run<Uuid7> {
        match given(key) {
            Some(text) => Uuid7::parse(text).map_err(Refusal::from),
            None => Uuid7::parse(&fresh()?).map_err(Refusal::from),
        }
    };
    match command {
        "create-workspace" => {
            // The zone and shared flags authorize partitions of a section scope (U19); without
            // the section pair they name nothing, so they are refused instead of ignored.
            if (given("--scope-zone").is_some() || given("--scope-shared").is_some())
                && (given("--scope-code").is_none() || given("--scope-section").is_none())
            {
                return Err(invalid(
                    "--scope-zone and --scope-shared need --scope-code and --scope-section",
                ));
            }
            let scope = match (given("--scope-code"), given("--scope-section")) {
                (None, None) => None,
                (Some(code), Some(section)) => {
                    let mut zones = std::collections::BTreeSet::new();
                    for zone in given("--scope-zone").unwrap_or_default().split(',') {
                        if !zone.is_empty() {
                            zones.insert(zone.to_owned());
                        }
                    }
                    let shared = match given("--scope-shared") {
                        None => false,
                        Some("true") => true,
                        Some("false") => false,
                        Some(_) => return Err(invalid("--scope-shared is true or false")),
                    };
                    Some(beamcraft_engine::scope::WorkspaceScope {
                        code: code.to_owned(),
                        section: section.to_owned(),
                        zones,
                        shared,
                    })
                }
                _ => {
                    return Err(invalid(
                        "--scope-code and --scope-section name the authorized scope together",
                    ));
                }
            };
            let created = create_workspace(
                store,
                &workspace,
                dir,
                &CreateWorkspace {
                    workspace_id: uuid("--workspace-id", &mut fresh)?,
                    user_id: uuid("--user-id", &mut fresh)?,
                    revision_id: uuid("--revision-id", &mut fresh)?,
                    op_id: uuid("--op-id", &mut fresh)?,
                    scope,
                },
                &mut NoFault,
            )?;
            Ok(Json::object([
                ("outcome", Json::text("workspace_created")),
                ("workspace", workspace_json(&created)),
            ]))
        }
        "inspect-workspace" => Ok(Json::object([
            ("outcome", Json::text("workspace_status")),
            (
                "workspace",
                workspace_json(&workspace_status(store, &workspace, dir)?),
            ),
        ])),
        _ => {
            let published = match publish_workspace(store, &workspace, dir, &mut NoFault) {
                Ok(published) => published,
                Err(error) if error.code == ErrorCode::DependencyConflict => {
                    // C04: the refusal names every pending conflict in its diagnostics.
                    candidates.extend(
                        beamcraft_commands::workspace::pending_conflicts(&workspace, dir)?
                            .iter()
                            .map(beamcraft_commands::workspace::conflicts::conflict_json),
                    );
                    return Err(error);
                }
                Err(error) => return Err(error),
            };
            Ok(Json::object([
                (
                    "outcome",
                    Json::text(if published.replayed {
                        "workspace_publish_replayed"
                    } else {
                        "workspace_published"
                    }),
                ),
                ("revision", revision_json(&published.revision)),
                ("workspace", workspace_json(&published.status)),
            ]))
        }
    }
}

fn create_member_command(
    store: &RevisionStore,
    options: &BTreeMap<&str, &str>,
    candidates: &mut Vec<Json>,
) -> Run<Json> {
    let mut source = IdSource::system();
    let mut fresh = || {
        source.next_id().map_err(|_| Refusal {
            rule_id: None,
            code: ErrorCode::BackendUnavailable,
            message: "no identity could be generated",
        })
    };
    let given = |key: &str| options.get(key).copied();
    let plane = command_plane(options)?;
    let new_id = match given("--new-id") {
        Some(text) => ElementId::parse(text).map_err(id_error)?,
        None => ElementId::from_uuid(crate::command_context::default_id(
            options.get("--op-id").copied(),
            "new_id/0",
            &mut fresh,
        )?),
    };
    let op_id = match given("--op-id") {
        Some(text) => OpId::parse(text).map_err(crate::plate_cmd::context_id_error)?,
        None => OpId::from_uuid(fresh()?),
    };
    let revision_id = match given("--revision-id") {
        Some(text) => RevisionId::parse(text).map_err(crate::plate_cmd::context_id_error)?,
        None => RevisionId::from_uuid(fresh()?),
    };
    let actor = match given("--actor-id") {
        Some(text) => Uuid7::parse(text).map_err(Refusal::from)?,
        None => Uuid7::parse(&fresh()?.to_string()).map_err(Refusal::from)?,
    };
    let project = match given("--project-id") {
        Some(text) => ProjectId::parse(text).map_err(crate::plate_cmd::context_id_error)?,
        None => ProjectId::from_uuid(fresh()?),
    };
    let workspace = match given("--workspace-id") {
        Some(text) => WorkspaceId::parse(text).map_err(crate::plate_cmd::context_id_error)?,
        None => WorkspaceId::from_uuid(fresh()?),
    };
    let kind = match given("--kind") {
        Some("beam") | None => MemberKind::Beam,
        Some("column") => MemberKind::Column,
        Some(_) => return Err(invalid("--kind is beam or column")),
    };
    use beamcraft_engine::coordinate::AxisLock;
    if !options.contains_key("--start-at-grid")
        && !options.contains_key("--end-at-grid")
        && ["--z", "--level", "--offset"]
            .iter()
            .any(|k| options.contains_key(k))
    {
        return Err(invalid("height options require grid placement"));
    }
    let coordinate = |key: &'static str, grid, origin, lock: AxisLock| -> Run<[f64; 3]> {
        if options.contains_key(grid) {
            if options.contains_key(key) {
                return Err(invalid("point and grid address are mutually exclusive"));
            }
            return lock
                .constrain(origin, grid_placement(store, options, &op_id, grid)?)
                .map_err(Refusal::from);
        }
        let text = options
            .get(key)
            .ok_or_else(|| invalid("--start and --end are required"))?;
        plane
            .map_or_else(
                || beamcraft_engine::coordinate::resolve(text, origin, lock),
                |p| p.resolve_coordinate(text, origin, lock),
            )
            .map_err(Refusal::from)
    };
    let lock = AxisLock::parse(given("--axis-lock").unwrap_or("none")).map_err(Refusal::from)?;
    let start = coordinate("--start", "--start-at-grid", [0.0; 3], AxisLock::None)?;
    let end = coordinate("--end", "--end-at-grid", start, lock)?;
    let replay = if options.contains_key("--op-id")
        && (options.contains_key("--profile") || options.contains_key("--material"))
    {
        accepted_binding(store, &op_id, &new_id)?
    } else {
        None
    };
    let mut lookups = Lookups::default();
    let profile_digest = selected(
        store,
        options,
        ("--profile-digest", "--profile"),
        Namespace::Profile,
        replay.as_ref(),
        candidates,
        &mut lookups,
    )?
    .ok_or_else(|| invalid("--profile-digest or --profile is required"))?;
    let material_digest = selected(
        store,
        options,
        ("--material-digest", "--material"),
        Namespace::Material,
        replay.as_ref(),
        candidates,
        &mut lookups,
    )?;
    let command = CreateStraightMember {
        new_id,
        kind,
        name: given("--name").unwrap_or(kind.as_str()).to_owned(),
        class: given("--class")
            .map(|v| {
                v.parse::<i32>()
                    .map_err(|_| invalid("class must be an int32"))
            })
            .transpose()?
            .unwrap_or(0),
        axis_points_mm: match plane {
            Some(p) => [p.to_world(start)?, p.to_world(end)?],
            None => [start, end],
        },
        profile_digest,
        placement: Placement {
            translation_mm: given("--translation").map_or(Ok([0.0; 3]), translation)?,
            orientation_xyzw: given("--orientation-xyzw")
                .map_or(Ok([0.0, 0.0, 0.0, 1.0]), quaternion)?,
        },
        roll_rad: given("--roll")
            .map(|text| {
                text.parse::<f64>()
                    .map_err(|_| invalid("a number is malformed"))
            })
            .transpose()?,
        section_placement: section_placement(options)?,
        material_digest,
    };
    let created = create_member(
        store,
        &CreateMemberRequest {
            op_id,
            revision_id,
            actor,
            project,
            workspace,
            command,
        },
        &mut NoFault,
    )?;
    Ok(with_lookups(
        Json::object([
            (
                "outcome",
                Json::text(if created.replayed {
                    "member_replayed"
                } else {
                    "member_created"
                }),
            ),
            ("op_id", Json::text(op_id.to_string())),
            ("member", member_json(&created.member)?),
            ("revision", revision_json(&created.revision)),
            ("footprint", footprint_json(created.footprint.as_ref())),
        ]),
        &lookups,
    ))
}

/// The member path of `--points "X,Y,Z;X,Y,Z;..."`: at least three three-component points in
/// the order given. Chord floors, mitres and the mesh budget are the kernel's to decide.
fn path_points(text: &str) -> Run<Vec<[f64; 3]>> {
    if text.split(';').count() > MAX_MEMBER_PATH_POINTS {
        return Err(Refusal {
            rule_id: None,
            code: ErrorCode::LimitExceeded,
            message: "more than 1024 path points",
        });
    }
    text.split(';')
        .map(|point| {
            let bad = || invalid("a path point is not three numbers");
            let mut parts = point.split(',').map(|v| v.trim().parse::<f64>());
            let mut next = || parts.next().transpose().map_err(|_| bad());
            let (x, y, z) = (next()?, next()?, next()?);
            match (x, y, z, next()?) {
                (Some(x), Some(y), Some(z), None) => Ok([x, y, z]),
                _ => Err(bad()),
            }
        })
        .collect()
}

fn create_polybeam_command(
    store: &RevisionStore,
    options: &BTreeMap<&str, &str>,
    candidates: &mut Vec<Json>,
    curved: bool,
) -> Run<Json> {
    let mut source = IdSource::system();
    let mut fresh = || {
        source.next_id().map_err(|_| Refusal {
            rule_id: None,
            code: ErrorCode::BackendUnavailable,
            message: "no identity could be generated",
        })
    };
    let given = |key: &str| options.get(key).copied();
    let new_id = match given("--new-id") {
        Some(text) => ElementId::parse(text).map_err(id_error)?,
        None => ElementId::from_uuid(crate::command_context::default_id(
            options.get("--op-id").copied(),
            "new_id/0",
            &mut fresh,
        )?),
    };
    let op_id = match given("--op-id") {
        Some(text) => OpId::parse(text).map_err(crate::plate_cmd::context_id_error)?,
        None => OpId::from_uuid(fresh()?),
    };
    let revision_id = match given("--revision-id") {
        Some(text) => RevisionId::parse(text).map_err(crate::plate_cmd::context_id_error)?,
        None => RevisionId::from_uuid(fresh()?),
    };
    let actor = match given("--actor-id") {
        Some(text) => Uuid7::parse(text).map_err(Refusal::from)?,
        None => Uuid7::parse(&fresh()?.to_string()).map_err(Refusal::from)?,
    };
    let project = match given("--project-id") {
        Some(text) => ProjectId::parse(text).map_err(crate::plate_cmd::context_id_error)?,
        None => ProjectId::from_uuid(fresh()?),
    };
    let workspace = match given("--workspace-id") {
        Some(text) => WorkspaceId::parse(text).map_err(crate::plate_cmd::context_id_error)?,
        None => WorkspaceId::from_uuid(fresh()?),
    };
    let kind = match given("--kind") {
        Some("beam") | None => MemberKind::Beam,
        Some("column") => MemberKind::Column,
        Some(_) => return Err(invalid("--kind is beam or column")),
    };
    let radius_mode = ["--start", "--end", "--radius", "--normal"]
        .iter()
        .any(|key| options.contains_key(key));
    let points = if curved && radius_mode {
        if given("--points").is_some() {
            return Err(invalid(
                "use either --points or --start/--end/--radius/--normal",
            ));
        }
        let required = |k| {
            given(k).ok_or_else(|| {
                invalid("radius mode requires --start, --end, --radius and --normal")
            })
        };
        steel::engine::member::arc_from_radius(
            translation(required("--start")?)?,
            translation(required("--end")?)?,
            float(options, "--radius")?,
            translation(required("--normal")?)?,
        )?
        .to_vec()
    } else {
        path_points(given("--points").ok_or_else(|| invalid("--points is required"))?)?
    };
    let replay = if options.contains_key("--op-id")
        && (options.contains_key("--profile") || options.contains_key("--material"))
    {
        accepted_binding(store, &op_id, &new_id)?
    } else {
        None
    };
    let mut lookups = Lookups::default();
    let profile_digest = selected(
        store,
        options,
        ("--profile-digest", "--profile"),
        Namespace::Profile,
        replay.as_ref(),
        candidates,
        &mut lookups,
    )?
    .ok_or_else(|| invalid("--profile-digest or --profile is required"))?;
    let material_digest = selected(
        store,
        options,
        ("--material-digest", "--material"),
        Namespace::Material,
        replay.as_ref(),
        candidates,
        &mut lookups,
    )?;
    let command = CreatePolybeam {
        new_id,
        kind,
        name: given("--name").unwrap_or(kind.as_str()).to_owned(),
        class: given("--class")
            .map(|v| {
                v.parse::<i32>()
                    .map_err(|_| invalid("class must be an int32"))
            })
            .transpose()?
            .unwrap_or(0),
        path_points_mm: points,
        profile_digest,
        placement: Placement {
            translation_mm: given("--translation").map_or(Ok([0.0; 3]), translation)?,
            orientation_xyzw: given("--orientation-xyzw")
                .map_or(Ok([0.0, 0.0, 0.0, 1.0]), quaternion)?,
        },
        material_digest,
    };
    let created = if curved {
        create_curved_beam(
            store,
            &CreateCurvedBeamRequest {
                op_id,
                revision_id,
                actor,
                project,
                workspace,
                command: steel::model::command::CreateCurvedBeam { member: command },
            },
            &mut NoFault,
        )?
    } else {
        create_polybeam(
            store,
            &CreatePolybeamRequest {
                op_id,
                revision_id,
                actor,
                project,
                workspace,
                command,
            },
            &mut NoFault,
        )?
    };
    Ok(with_lookups(
        Json::object([
            (
                "outcome",
                Json::text(if created.replayed {
                    if curved {
                        "curved_beam_replayed"
                    } else {
                        "polybeam_replayed"
                    }
                } else {
                    if curved {
                        "curved_beam_created"
                    } else {
                        "polybeam_created"
                    }
                }),
            ),
            ("op_id", Json::text(op_id.to_string())),
            ("member", member_json(&created.member)?),
            ("revision", revision_json(&created.revision)),
            ("footprint", footprint_json(created.footprint.as_ref())),
        ]),
        &lookups,
    ))
}

/// The P14 section-placement flags of `create-member`: absence of every flag is `None` (the
/// centred default); any flag present authors a full `SectionPlacement` with the remaining
/// values at their defaults. An unknown position token or a malformed number is refused.
fn section_placement(options: &BTreeMap<&str, &str>) -> Run<Option<SectionPlacement>> {
    let keys = [
        "--section-plane",
        "--section-plane-offset",
        "--section-depth",
        "--section-depth-offset",
        "--start-offset",
        "--end-offset",
    ];
    if !keys.iter().any(|k| options.contains_key(k)) {
        return Ok(None);
    }
    let offset = |key: &str| -> Run<f64> {
        let Some(text) = options.get(key) else {
            return Ok(0.0);
        };
        text.parse::<f64>()
            .map_err(|_| invalid("a number is malformed"))
    };
    let plane = match options.get("--section-plane") {
        Some(token) => SectionPlanePosition::parse(token)
            .ok_or_else(|| invalid("--section-plane is left, centre or right"))?,
        None => SectionPlanePosition::Centre,
    };
    let depth = match options.get("--section-depth") {
        Some(token) => SectionDepthPosition::parse(token)
            .ok_or_else(|| invalid("--section-depth is front, centre or back"))?,
        None => SectionDepthPosition::Centre,
    };
    Ok(Some(SectionPlacement {
        plane,
        plane_offset_mm: offset("--section-plane-offset")?,
        depth,
        depth_offset_mm: offset("--section-depth-offset")?,
        start_offset_mm: offset("--start-offset")?,
        end_offset_mm: offset("--end-offset")?,
    }))
}

fn command_plane(
    options: &BTreeMap<&str, &str>,
) -> Run<Option<beamcraft_engine::work_plane::WorkPlane>> {
    let Some(text) = options.get("--plane") else {
        return Ok(None);
    };
    if [
        "--translation",
        "--orientation-xyzw",
        "--origin-at-grid",
        "--start-at-grid",
        "--end-at-grid",
        "--z",
        "--level",
        "--offset",
    ]
    .iter()
    .any(|key| options.contains_key(key))
    {
        return Err(invalid(
            "--plane cannot be combined with explicit placement or grid placement",
        ));
    }
    beamcraft_engine::work_plane::WorkPlane::parse(text)
        .map(Some)
        .map_err(Refusal::from)
}

fn grid_placement(
    store: &RevisionStore,
    options: &BTreeMap<&str, &str>,
    op: &OpId,
    key: &str,
) -> Run<[f64; 3]> {
    let address = options
        .get(key)
        .ok_or_else(|| invalid("missing grid address"))?;
    let z = options
        .get("--z")
        .map(|s| s.parse::<f64>().map_err(|_| invalid("invalid height")))
        .transpose()?;
    let level = options
        .get("--level")
        .map(|s| ElementId::parse(s).map_err(id_error))
        .transpose()?;
    let offset = options
        .get("--offset")
        .map(|s| s.parse::<f64>().map_err(|_| invalid("invalid offset")))
        .transpose()?
        .unwrap_or(0.0);
    if options.contains_key("--translation")
        || options.contains_key("--orientation-xyzw")
        || (options.contains_key("--offset") && level.is_none())
    {
        return Err(invalid(
            "grid placement conflicts with translation, orientation or an offset without level",
        ));
    }
    beamcraft_commands::grid::resolve_placement(store, op, address, z, level, offset)
}

fn member_json(record: &MemberRecord) -> Run<Json> {
    let mesh = &record.body.solid;
    let a = &record.authored;
    Ok(Json::object([
        ("element_id", Json::text(a.id.to_string())),
        (
            "prim_path",
            Json::text(a.id.prim_path(beamcraft_model::prim::ElementCategory::Part)),
        ),
        ("kind", Json::text(a.kind.as_str())),
        ("name", Json::text(a.name.clone())),
        ("class", num(f64::from(a.class))?),
        ("profile_digest", Json::text(a.profile.to_string())),
        (
            "material_digest",
            a.material.map_or(Json::Null, |d| Json::text(d.to_string())),
        ),
        (
            "section_mm",
            Json::object([
                ("width", num(record.body.width_mm)?),
                ("height", num(record.body.height_mm)?),
            ]),
        ),
        (
            "axis_points_mm",
            Json::Array(
                a.axis_points_mm
                    .iter()
                    .map(|point| triple(*point))
                    .collect::<Run<Vec<_>>>()?,
            ),
        ),
        (
            "path_type",
            Json::text(if a.curved { "arc" } else { "polyline" }),
        ),
        ("axis_length_mm", num(record.body.axis_length_mm)?),
        (
            "arc_deviation_mm",
            record.body.arc_deviation_mm.map_or(Ok(Json::Null), num)?,
        ),
        ("roll_rad", a.roll_rad.map_or(Ok(Json::Null), num)?),
        (
            "section_placement",
            match a.section_placement {
                None => Json::Null,
                Some(p) => Json::object([
                    ("plane", Json::text(p.plane.as_str())),
                    ("plane_offset_mm", num(p.plane_offset_mm)?),
                    ("depth", Json::text(p.depth.as_str())),
                    ("depth_offset_mm", num(p.depth_offset_mm)?),
                    ("start_offset_mm", num(p.start_offset_mm)?),
                    ("end_offset_mm", num(p.end_offset_mm)?),
                ]),
            },
        ),
        (
            "placement",
            Json::object([
                ("translation_mm", triple(a.placement.translation_mm)?),
                (
                    "orientation_xyzw",
                    Json::Array(
                        a.placement
                            .orientation_xyzw
                            .into_iter()
                            .map(num)
                            .collect::<Run<Vec<_>>>()?,
                    ),
                ),
            ]),
        ),
        ("quantities", quantities_json(&record.quantities)?),
        ("mesh_digest", Json::text(mesh.digest().to_string())),
        ("vertices", Json::uint(mesh.vertices().len() as u64)),
        ("triangles", Json::uint(mesh.triangles().len() as u64)),
        ("cuts", cuts_json(&record.authored.cuts)?),
        (
            "hole_records",
            Json::Array(
                record
                    .authored
                    .hole_records
                    .iter()
                    .map(|r| {
                        Json::object([
                            ("operation_id", Json::text(r.operation_id.to_string())),
                            ("ordinal", Json::uint(r.ordinal as u64)),
                            ("extent", Json::text(r.extent.as_str())),
                            // The record kind: a fastener hole (A04.2) or a member polygon
                            // cut (A13).
                            ("kind", Json::text(r.kind.as_str())),
                            // The generating bolt group (the F06 member-hole amendment);
                            // null for a hand-placed hole.
                            (
                                "generated_by",
                                r.owner
                                    .as_ref()
                                    .map(|group| Json::text(group.to_string()))
                                    .unwrap_or(Json::Null),
                            ),
                        ])
                    })
                    .collect(),
            ),
        ),
    ]))
}

/// The owned plane-cut records of an element as JSON; empty means an uncut element.
fn cuts_json(cuts: &[CutRecord]) -> Run<Json> {
    let records = cuts
        .iter()
        .map(|cut| {
            let mut record = vec![
                ("operation_id", Json::text(cut.operation_id.to_string())),
                ("ordinal", Json::uint(u64::from(cut.ordinal))),
                ("point_mm", triple(cut.point_mm)?),
                ("normal", triple(cut.normal)?),
                ("keep", Json::text(cut.keep.as_str())),
            ];
            if let Some(edge) = &cut.edge {
                record.push(("edge", edge_json(edge)?));
            }
            Ok(Json::Object(
                record.into_iter().map(|(k, v)| (k.to_owned(), v)).collect(),
            ))
        })
        .collect::<Run<Vec<_>>>()?;
    Ok(Json::Array(records))
}

/// What makes a cut record a chamfer or the groove of a weld (A13): the point of the record is
/// where it starts on the edge and the normal its first direction.
fn edge_json(edge: &steel::model::edge_cut::EdgeCut) -> Run<Json> {
    let pair = |[a, b]: [f64; 2]| -> Run<Json> { Ok(Json::Array(vec![num(a)?, num(b)?])) };
    let ends = edge.ends.map(|end| Json::text(end.as_str()));
    Ok(Json::object([
        ("shape", Json::text(edge.shape.as_str())),
        ("end_mm", triple(edge.end_mm)?),
        ("across", triple(edge.across)?),
        ("distances_mm", pair(edge.distances_mm())?),
        ("ends", Json::Array(ends.to_vec())),
        (
            "end_lengths_mm",
            pair(edge.ends.map(steel::model::edge_cut::EdgeEnd::run_out_mm))?,
        ),
        (
            "weld",
            edge.owner
                .map_or(Json::Null, |id| Json::text(id.to_string())),
        ),
    ]))
}

/// The authored corner treatments (A12.2) as authored, vertex position included.
fn corners_json(corners: &[PlateCorner]) -> Run<Json> {
    let records = corners
        .iter()
        .map(|corner| {
            let (style, dimensions, offsets) = corner.treatment.components();
            let mut record = vec![
                ("vertex", Json::uint(corner.vertex as u64)),
                ("corner", Json::text(style.token())),
                (
                    "values_mm",
                    Json::Array(
                        dimensions
                            .into_iter()
                            .take(style.dimension_count())
                            .map(num)
                            .collect::<Run<Vec<_>>>()?,
                    ),
                ),
            ];
            if offsets != [0.0; 2] {
                record.push((
                    "offsets_mm",
                    Json::Array(offsets.into_iter().map(num).collect::<Run<Vec<_>>>()?),
                ));
            }
            Ok(Json::Object(
                record
                    .into_iter()
                    .map(|(key, value)| (key.to_owned(), value))
                    .collect(),
            ))
        })
        .collect::<Run<Vec<_>>>()?;
    Ok(Json::Array(records))
}

/// The bend records of a plate (A10): kind, identity, line and kind-specific parameters.
fn bends_json(bends: &[BendRecord]) -> Run<Json> {
    let records = bends
        .iter()
        .map(|bend| {
            let (values, angle) = match bend.spec {
                BendSpec::Fold {
                    radius_mm,
                    angle_rad,
                    ..
                } => (vec![radius_mm], Some(angle_rad)),
                BendSpec::Roll {
                    radius_mm,
                    radius_b_mm,
                    ..
                } => (
                    match radius_b_mm {
                        Some(radius_b) => vec![radius_mm, radius_b],
                        None => vec![radius_mm],
                    },
                    None,
                ),
            };
            Ok(Json::object([
                ("bend", Json::text(bend.spec.kind())),
                ("operation_id", Json::text(bend.operation_id.to_string())),
                (
                    "values_mm",
                    Json::Array(values.into_iter().map(num).collect::<Run<Vec<_>>>()?),
                ),
                match angle {
                    Some(angle) => ("angle_rad", num(angle)?),
                    None => ("angle_rad", Json::Null),
                },
            ]))
        })
        .collect::<Run<Vec<_>>>()?;
    Ok(Json::Array(records))
}

pub(crate) fn num(value: f64) -> Run<Json> {
    Json::number(value).map_err(|_| Refusal {
        rule_id: None,
        code: ErrorCode::NonFiniteNumber,
        message: "a result is not finite",
    })
}

pub(crate) fn triple(values: [f64; 3]) -> Run<Json> {
    Ok(Json::Array(
        values.into_iter().map(num).collect::<Run<Vec<_>>>()?,
    ))
}

/// The quantities of a plate or a member.
///
/// `volume.mm3`, `volume.m3` and `mass.kg` are the NET values and keep the names of the first
/// quantity slices, so existing readers do not change. The explicit gross and net figures are
/// next to them at full precision, and `mass.kg_display` and friends are the same masses at the
/// human reports' shared display precision (the BOM's two decimals). `section_area_mm2` and
/// `area_source` describe a member's effective area.
fn quantities_json(q: &Quantities) -> Run<Json> {
    let optional = |value: Option<f64>| value.map_or(Ok(Json::Null), num);
    let display = |value: Option<f64>| value.map(display_kg).map_or(Ok(Json::Null), num);
    Ok(Json::object([
        (
            "volume",
            Json::object([
                ("mm3", num(q.volume_mm3)?),
                ("m3", num(q.volume_m3)?),
                ("status", Json::text(q.volume_status.as_str())),
                ("algorithm", Json::text(q.algorithm)),
            ]),
        ),
        (
            "mass",
            Json::object([
                ("kg", optional(q.mass_kg)?),
                ("kg_display", display(q.mass_kg)?),
                ("density_kg_m3", optional(q.density_kg_m3)?),
                ("status", Json::text(q.mass_status.as_str())),
            ]),
        ),
        ("volume_gross_mm3", num(q.volume_gross_mm3)?),
        ("volume_net_mm3", num(q.volume_mm3)?),
        ("removed_volume_mm3", num(q.removed_volume_mm3)?),
        ("mass_gross_kg", optional(q.mass_gross_kg)?),
        ("mass_net_kg", optional(q.mass_kg)?),
        ("mass_gross_kg_display", display(q.mass_gross_kg)?),
        ("mass_net_kg_display", display(q.mass_kg)?),
        ("section_area_mm2", optional(q.section_area_mm2)?),
        (
            "area_source",
            q.area_source.map_or(Json::Null, |s| Json::text(s.as_str())),
        ),
    ]))
}

pub(crate) fn definition_json(digest: &ContentDigest, record: &DefinitionRecord) -> Run<Json> {
    let mut fields = vec![
        ("digest", Json::text(digest.to_string())),
        (
            "prim_path",
            Json::text(definition_path(digest, record.kind())),
        ),
        ("kind", Json::text(record.kind())),
        ("units", Json::text("mm")),
        ("schema_version", Json::text("0.1.0")),
        (
            "display_name",
            record.display_name().map_or(Json::Null, Json::text),
        ),
    ];
    match record {
        DefinitionRecord::Material {
            density_kg_m3,
            grade,
            standard,
            ..
        } => {
            fields.push(("density_kg_m3", density_kg_m3.map_or(Ok(Json::Null), num)?));
            fields.push(("grade", grade.as_ref().map_or(Json::Null, Json::text)));
            fields.push(("standard", standard.as_ref().map_or(Json::Null, Json::text)));
        }
        DefinitionRecord::RectangleProfile {
            width_mm,
            height_mm,
            section,
        } => {
            fields.push(("width_mm", num(*width_mm)?));
            fields.push(("height_mm", num(*height_mm)?));
            section_fields(&mut fields, section)?;
        }
        DefinitionRecord::SectionProfile { shape, section } => {
            profile_shape_fields(&mut fields, shape, section)?;
            fields.push((
                "declared_area_warning",
                match record.declared_area_warning() {
                    Some(w) => Json::object([
                        ("declared_mm2", num(w.declared_mm2)?),
                        ("kernel_mm2", num(w.kernel_mm2)?),
                        ("exact_mm2", num(w.kernel_mm2)?),
                        ("relative_difference", num(w.relative_difference)?),
                        ("threshold", num(w.threshold)?),
                        ("threshold_percent", num(w.threshold * 100.0)?),
                    ]),
                    None => Json::Null,
                },
            ));
        }
        DefinitionRecord::Fastener { spec } => {
            let optional = |value: Option<f64>| -> Run<Json> { value.map_or(Ok(Json::Null), num) };
            fields.push(("fastener_kind", Json::text(spec.kind.token())));
            fields.push(("head_kind", Json::text(spec.head_kind.token())));
            fields.push(("nominal_diameter_mm", num(spec.nominal_diameter_mm)?));
            fields.push(("head_across_flats_mm", num(spec.head_across_flats_mm)?));
            fields.push(("head_height_mm", num(spec.head_height_mm)?));
            fields.push(("nut_across_flats_mm", optional(spec.nut_across_flats_mm)?));
            fields.push(("nut_height_mm", optional(spec.nut_height_mm)?));
            match &spec.washer {
                Some(w) => {
                    fields.push(("washer_outer_diameter_mm", num(w.outer_diameter_mm)?));
                    fields.push(("washer_inner_diameter_mm", num(w.inner_diameter_mm)?));
                    fields.push(("washer_thickness_mm", num(w.thickness_mm)?));
                }
                None => fields.push(("washer", Json::Null)),
            }
            fields.push(("hole_clearance_mm", num(spec.hole_clearance_mm)?));
            fields.push((
                "lengths_mm",
                Json::Array(
                    spec.lengths_mm
                        .iter()
                        .map(|v| num(*v))
                        .collect::<Run<Vec<_>>>()?,
                ),
            ));
            fields.push(("thread_protrusion_mm", num(spec.thread_protrusion_mm)?));
            fields.push(("mass_each_kg", optional(spec.mass_each_kg)?));
            fields.push(("washer_under_head", Json::Bool(spec.washer_under_head)));
            fields.push(("washer_under_nut", Json::Bool(spec.washer_under_nut)));
            fields.push(("hole_mode", Json::text(spec.hole_mode.token())));
            fields.push((
                "designation",
                spec.designation.as_ref().map_or(Json::Null, Json::text),
            ));
            fields.push((
                "standard",
                spec.standard.as_ref().map_or(Json::Null, Json::text),
            ));
            fields.push(("grade", spec.grade.as_ref().map_or(Json::Null, Json::text)));
        }
    }
    Ok(Json::Object(
        fields
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    ))
}

/// The declared designation, standard and section numbers of any profile definition.
fn profile_shape_fields(
    fields: &mut Vec<(&'static str, Json)>,
    shape: &SectionShape,
    section: &SectionProperties,
) -> Run<()> {
    let (width, height) = shape.extent_mm();
    fields.push(("width_mm", num(width)?));
    fields.push(("height_mm", num(height)?));
    match shape {
        SectionShape::Parametric(p) => {
            let names = p.family().parameters();
            let values = names
                .iter()
                .zip(p.values())
                .map(|(n, v)| Ok(((*n).to_owned(), num(*v)?)))
                .collect::<Run<BTreeMap<_, _>>>()?;
            fields.push(("parameters_mm", Json::Object(values)));
        }
        SectionShape::Custom(c) => {
            let polygon = |points: &[[f64; 2]]| -> Run<Json> {
                Ok(Json::Array(
                    points
                        .iter()
                        .map(|[x, y]| Ok(Json::Array(vec![num(*x)?, num(*y)?])))
                        .collect::<Run<_>>()?,
                ))
            };
            fields.push(("outer_mm", polygon(&c.outer)?));
            fields.push((
                "cavities_mm",
                Json::Array(c.cavities.iter().map(|v| polygon(v)).collect::<Run<_>>()?),
            ));
        }
    }
    section_fields(fields, section)
}

fn section_fields(fields: &mut Vec<(&'static str, Json)>, section: &SectionProperties) -> Run<()> {
    fields.push((
        "designation",
        section.designation.as_ref().map_or(Json::Null, Json::text),
    ));
    fields.push((
        "standard",
        section.standard.as_ref().map_or(Json::Null, Json::text),
    ));
    fields.push(("area_mm2", section.area_mm2.map_or(Ok(Json::Null), num)?));
    fields.push((
        "mass_per_meter_kg",
        section.mass_per_meter_kg.map_or(Ok(Json::Null), num)?,
    ));
    fields.push((
        "surface_per_meter_m2",
        section.surface_per_meter_m2.map_or(Ok(Json::Null), num)?,
    ));
    Ok(())
}

fn defined_json(defined: &Defined) -> Run<Json> {
    Ok(Json::object([
        (
            "outcome",
            Json::text(if defined.already_defined {
                "definition_exists"
            } else {
                "definition_created"
            }),
        ),
        (
            "definition",
            definition_json(&defined.digest, &defined.record)?,
        ),
        ("revision", revision_json(&defined.revision)),
    ]))
}

/// Items per page of a listing when `--limit` is not given.
pub(crate) const DEFAULT_PAGE: usize = beamcraft_commands::catalog::DEFAULT_PAGE;
/// Largest `--limit` of a listing.
pub(crate) const MAX_PAGE: usize = 256;

/// `--offset` (default 0) and `--limit` (default 64, at most 256, at least 1) of a listing.
pub(crate) fn page_of(options: &BTreeMap<&str, &str>) -> Run<(usize, usize)> {
    page_under(
        options,
        ("--offset", "--limit"),
        (
            "--offset and --limit are unsigned integers",
            "--limit is between 1 and 256",
        ),
    )
}

/// The offset (default 0) and the limit (default 64, at most 256, at least 1) of one paged
/// list, read under its own option names and refused with its own messages.
fn page_under(
    options: &BTreeMap<&str, &str>,
    (offset_key, limit_key): (&str, &str),
    (not_a_number, out_of_range): (&'static str, &'static str),
) -> Run<(usize, usize)> {
    let number = |key: &str, default: usize| {
        options.get(key).map_or(Ok(default), |text| {
            text.parse::<usize>().map_err(|_| invalid(not_a_number))
        })
    };
    let (offset, limit) = (number(offset_key, 0)?, number(limit_key, DEFAULT_PAGE)?);
    if limit == 0 || limit > MAX_PAGE {
        return Err(invalid(out_of_range));
    }
    Ok((offset, limit))
}

/// The page of the users of one definition that a `definitions` listing shows: `None` when
/// neither `--used-by-offset` nor `--used-by-limit` is given, and every user is listed.
fn used_by_page_of(options: &BTreeMap<&str, &str>) -> Run<Option<(usize, usize)>> {
    if !options.contains_key("--used-by-offset") && !options.contains_key("--used-by-limit") {
        return Ok(None);
    }
    page_under(
        options,
        ("--used-by-offset", "--used-by-limit"),
        (
            "--used-by-offset and --used-by-limit are unsigned integers",
            "--used-by-limit is between 1 and 256",
        ),
    )
    .map(Some)
}

/// The users of one definition as a `definitions` entry carries them (issue 865). Unpaged, the
/// entry lists every user, as it always did. Paged, it lists that page of the users in
/// element-id order with the exact `used_by_count` and the `used_by_next_offset` of the page
/// that follows (null on the last one): the pattern of `inspect-elements --offset/--limit`. A
/// material pinned by about 26,760 plates is over the output budget as one entry, and no page
/// of definitions can split an entry; a page of users always fits.
fn used_by_fields(users: &[ElementId], page: Option<(usize, usize)>) -> Vec<(&'static str, Json)> {
    let listed = |shown: &[ElementId]| {
        Json::Array(shown.iter().map(|id| Json::text(id.to_string())).collect())
    };
    match page {
        None => vec![("used_by", listed(users))],
        Some((offset, limit)) => {
            let shown: Vec<ElementId> = users.iter().skip(offset).take(limit).copied().collect();
            let next = offset.saturating_add(shown.len());
            vec![
                ("used_by", listed(&shown)),
                ("used_by_count", Json::uint(users.len() as u64)),
                (
                    "used_by_next_offset",
                    if next < users.len() {
                        Json::uint(next as u64)
                    } else {
                        Json::Null
                    },
                ),
            ]
        }
    }
}

/// The refusal of a listing page whose one remaining entry does not fit the output budget.
const ENTRY_TOO_LARGE: &str = "one listing entry exceeds the output budget";

/// The response of a listing page that fits the shared JSON encoder budgets (1 MiB of text and
/// the token scratch of the parser): `build(count)` makes the complete response for the first
/// `count` items of the page, and `count` is halved until the response encodes. A page is never
/// empty while items remain; one item that alone exceeds the budgets is `LIMIT_EXCEEDED`.
pub(crate) fn fit_page(
    available: usize,
    limit: usize,
    build: impl Fn(usize) -> Run<Json>,
) -> Run<Json> {
    let mut count = available.min(limit);
    loop {
        let json = build(count)?;
        if json.encode(&Limits::DEFAULT).is_ok() {
            return Ok(json);
        }
        if count <= 1 {
            return Err(Refusal {
                rule_id: None,
                code: ErrorCode::LimitExceeded,
                message: ENTRY_TOO_LARGE,
            });
        }
        count = count.div_ceil(2);
    }
}

/// A `definitions` page that does not fit keeps its refusal; when the users are not paged the
/// refusal names their way out, because only the users of a definition grow with the store.
fn users_way_out(refusal: Refusal, unpaged: bool) -> Refusal {
    if unpaged && refusal.message == ENTRY_TOO_LARGE {
        Refusal {
            message: "one listing entry exceeds the output budget: page the users of a \
                      definition with the --used-by-offset and --used-by-limit options of \
                      definitions",
            ..refusal
        }
    } else {
        refusal
    }
}

/// The legacy full reply of a listing (no paging options given): returned as is when it fits
/// the output budget, refused with the way out named when it does not — never truncated.
pub(crate) fn whole_listing(reply: Json, message: &'static str) -> Run<Json> {
    if reply.encode(&Limits::DEFAULT).is_err() {
        return Err(Refusal {
            rule_id: None,
            code: ErrorCode::LimitExceeded,
            message,
        });
    }
    Ok(reply)
}

/// The `definitions` reply for `inspection` (also framed by `export-view --with-definitions`).
/// Every definition lists the plates that pin it in `used_by`; `--used-by-offset` and
/// `--used-by-limit` page that list instead, with `used_by_count` and `used_by_next_offset`.
pub(crate) fn definitions_json(
    inspection: &Inspection,
    options: &BTreeMap<&str, &str>,
) -> Run<Json> {
    let (offset, limit) = page_of(options)?;
    let users_page = used_by_page_of(options)?;
    let name = options.get("--name");
    let matching: Vec<_> = inspection
        .definitions
        .iter()
        .filter(|(_, record)| name.is_none_or(|n| record.selectable_names().contains(n)))
        .collect();
    let total = matching.len();
    let available = total.saturating_sub(offset);
    let users = beamcraft_commands::catalog::plate_material_users(inspection);
    let presets = environment_presets(options)?;
    fit_page(available, limit, |count| {
        let definitions = matching
            .iter()
            .skip(offset)
            .take(count)
            .map(|(digest, record)| {
                let Json::Object(mut object) = definition_json(digest, record)? else {
                    return Err(invalid("definition result is not an object"));
                };
                object.extend(
                    used_by_fields(
                        users.get(*digest).map_or(&[][..], Vec::as_slice),
                        users_page,
                    )
                    .into_iter()
                    .map(|(key, value)| (key.to_owned(), value)),
                );
                Ok(Json::Object(object))
            })
            .collect::<Run<Vec<_>>>()?;
        let next = offset.saturating_add(count);
        Ok(Json::object([
            ("outcome", Json::text("definitions")),
            ("revision", revision_json(&inspection.revision)),
            ("definition_count", Json::uint(total as u64)),
            ("offset", Json::uint(offset as u64)),
            ("page_size", Json::uint(definitions.len() as u64)),
            (
                "next_offset",
                if next < total {
                    Json::uint(next as u64)
                } else {
                    Json::Null
                },
            ),
            ("definitions", Json::Array(definitions)),
            (
                "environment_profiles",
                environment_profiles_json(inspection, options)?,
            ),
            (
                "environment_materials",
                environment_materials_json(inspection, options)?,
            ),
            ("environment_presets", environment_presets_json(&presets)?),
            (
                "environment_view_filters",
                Json::Array(
                    presets
                        .filters
                        .iter()
                        .map(beamcraft_host::views::filter_to_json)
                        .collect(),
                ),
            ),
            (
                "environment_view_presets",
                Json::Array(
                    presets
                        .views
                        .iter()
                        .map(beamcraft_host::presets::preset_to_json)
                        .collect::<Result<Vec<_>, _>>()
                        .map_err(|e| Refusal {
                            rule_id: None,
                            code: e.code,
                            message: "a view preset of the environment does not encode",
                        })?,
                ),
            ),
            ("levels", level_choices_json(inspection)?),
        ]))
    })
    .map_err(|refusal| users_way_out(refusal, users_page.is_none()))
}

/// The levels of the model as pickers need them: identity, name and elevation.
fn level_choices_json(inspection: &Inspection) -> Run<Json> {
    beamcraft_commands::catalog::level_choices(inspection)
        .map(|level| {
            Ok(Json::object([
                ("id", Json::text(level.id)),
                ("name", Json::text(level.name)),
                ("elevation_mm", num(level.elevation_mm)?),
            ]))
        })
        .collect::<Run<Vec<_>>>()
        .map(Json::Array)
}

/// The presets of the project's environment (`steel:preset:*`): none without a `--store`.
fn environment_presets(options: &BTreeMap<&str, &str>) -> Run<beamcraft_commands::preset::Presets> {
    match options.get("--store") {
        Some(store) => Ok(beamcraft_commands::preset::load_project(
            std::path::Path::new(store),
        )?),
        None => Ok(beamcraft_commands::preset::Presets::default()),
    }
}

/// The part presets of the project's environment, for pickers and defaults.
fn environment_presets_json(loaded: &beamcraft_commands::preset::Presets) -> Run<Json> {
    let listed = loaded
        .presets
        .iter()
        .map(|preset| {
            let optional = |text: &Option<String>| text.clone().map_or(Json::Null, Json::text);
            Ok(Json::object([
                ("id", Json::text(preset.id.clone())),
                ("kind", Json::text(preset.kind.token())),
                ("name", Json::text(preset.name.clone())),
                ("class", Json::Number(preset.class.to_string())),
                ("material", optional(&preset.material)),
                ("profile", optional(&preset.profile)),
                (
                    "thickness_mm",
                    preset.thickness_mm.map_or(Ok(Json::Null), num)?,
                ),
            ]))
        })
        .collect::<Run<Vec<_>>>()?;
    Ok(Json::Array(listed))
}

fn unsupported_plate_json(record: &UnsupportedPlate) -> Run<Json> {
    let authored = &record.authored;
    // A degenerate record carries wrongly built authored geometry (A-2 D-7): the refusal code
    // of its class is `INVALID_ARGUMENT`, and the label says so instead of claiming validity.
    let (validity, status, code) = if record.degenerate {
        ("degenerate", "degenerate", "INVALID_ARGUMENT")
    } else {
        ("valid", "unsupported", "UNSUPPORTED_GEOMETRY")
    };
    let quantity = |unit| {
        Json::object([
            (unit, Json::Null),
            ("status", Json::text(status)),
            ("reason", Json::text(record.reason)),
            ("input_signature", Json::Null),
            ("algorithm", Json::Null),
        ])
    };
    Ok(Json::object([
        ("element_id", Json::text(authored.id.to_string())),
        (
            "prim_path",
            Json::text(
                authored
                    .id
                    .prim_path(beamcraft_model::prim::ElementCategory::Part),
            ),
        ),
        ("kind", Json::text("plate")),
        ("name", Json::text(&authored.name)),
        ("validity", Json::text(validity)),
        ("geometry_status", Json::text(status)),
        ("geometry_code", Json::text(code)),
        ("geometry_reason", Json::text(record.reason)),
        (
            "material_digest",
            authored
                .material
                .map_or(Json::Null, |d| Json::text(d.to_string())),
        ),
        (
            "contour_points_mm",
            Json::Array(
                authored
                    .contour_points_mm
                    .iter()
                    .map(|p| triple(*p))
                    .collect::<Run<Vec<_>>>()?,
            ),
        ),
        ("thickness_mm", num(authored.thickness_mm)?),
        (
            "thickness_side",
            Json::text(authored.thickness_side.unwrap_or(PlateSide::Top).as_str()),
        ),
        (
            "placement",
            Json::object([
                ("translation_mm", triple(authored.placement.translation_mm)?),
                (
                    "orientation_xyzw",
                    Json::Array(
                        authored
                            .placement
                            .orientation_xyzw
                            .into_iter()
                            .map(num)
                            .collect::<Run<Vec<_>>>()?,
                    ),
                ),
            ]),
        ),
        (
            "quantities",
            Json::object([("volume", quantity("mm3")), ("mass", quantity("kg"))]),
        ),
        ("mesh_digest", Json::Null),
        ("shape_key", Json::Null),
        ("world_bounds_mm", Json::Null),
    ]))
}

fn plate_json(record: &PlateRecord) -> Run<Json> {
    let mesh = &record.body.solid;
    Ok(Json::object([
        ("element_id", Json::text(record.authored.id.to_string())),
        (
            "prim_path",
            Json::text(
                record
                    .authored
                    .id
                    .prim_path(beamcraft_model::prim::ElementCategory::Part),
            ),
        ),
        ("kind", Json::text("plate")),
        ("name", Json::text(record.authored.name.clone())),
        ("class", num(f64::from(record.authored.class))?),
        (
            "material_digest",
            record
                .authored
                .material
                .map_or(Json::Null, |d| Json::text(d.to_string())),
        ),
        (
            "dimensions_mm",
            Json::object([
                ("width", num(record.body.width_mm)?),
                ("length", num(record.body.length_mm)?),
                ("thickness", num(record.body.thickness_mm)?),
            ]),
        ),
        (
            "thickness_side",
            Json::text(
                record
                    .authored
                    .thickness_side
                    .unwrap_or(PlateSide::Top)
                    .as_str(),
            ),
        ),
        (
            "contour_points_mm",
            Json::Array(
                record
                    .authored
                    .contour_points_mm
                    .iter()
                    .map(|p| triple(*p))
                    .collect::<Run<Vec<_>>>()?,
            ),
        ),
        (
            "outline",
            Json::text(if record.body.is_rectangular_box() {
                "rectangle"
            } else {
                "contour"
            }),
        ),
        ("corners", corners_json(&record.authored.corners)?),
        ("bends", bends_json(&record.authored.bends)?),
        (
            "arc_deviation_mm",
            if record.body.arc_deviation_mm == 0.0 {
                Json::Null
            } else {
                num(record.body.arc_deviation_mm)?
            },
        ),
        (
            "placement",
            Json::object([
                (
                    "translation_mm",
                    triple(record.authored.placement.translation_mm)?,
                ),
                (
                    "orientation_xyzw",
                    Json::Array(
                        record
                            .authored
                            .placement
                            .orientation_xyzw
                            .into_iter()
                            .map(num)
                            .collect::<Run<Vec<_>>>()?,
                    ),
                ),
            ]),
        ),
        ("quantities", quantities_json(&record.quantities)?),
        ("mesh_digest", Json::text(mesh.digest().to_string())),
        ("vertices", Json::uint(mesh.vertices().len() as u64)),
        ("triangles", Json::uint(mesh.triangles().len() as u64)),
        (
            "hole_count",
            Json::uint(
                (record.authored.holes_mm.len() + record.authored.hole_records.len()) as u64,
            ),
        ),
        ("cuts", cuts_json(&record.authored.cuts)?),
        (
            "holes_mm",
            Json::Array(
                record
                    .authored
                    .hole_polygons_in_replay_order()
                    .iter()
                    .map(|hole| {
                        Ok(Json::Array(
                            hole.iter()
                                .map(|[x, y]| Ok(Json::Array(vec![num(*x)?, num(*y)?])))
                                .collect::<Run<Vec<_>>>()?,
                        ))
                    })
                    .collect::<Run<Vec<_>>>()?,
            ),
        ),
        (
            "hole_records",
            Json::Array(
                record
                    .authored
                    .hole_records
                    .iter()
                    .map(|r| {
                        Json::object([
                            ("operation_id", Json::text(r.operation_id.to_string())),
                            ("ordinal", Json::uint(r.ordinal as u64)),
                            // The generating bolt group (A14.4); null for a hand-placed hole.
                            (
                                "generated_by",
                                r.owner
                                    .as_ref()
                                    .map(|group| Json::text(group.to_string()))
                                    .unwrap_or(Json::Null),
                            ),
                        ])
                    })
                    .collect(),
            ),
        ),
    ]))
}

pub(crate) fn revision_json(revision: &RevisionSummary) -> Json {
    let details = revision.details.as_ref().map_or(Json::Null, |d| {
        Json::object([
            ("project_id", Json::text(d.project.clone())),
            ("workspace_id", Json::text(d.workspace.clone())),
            ("op_id", Json::text(d.op.clone())),
            ("workspace_generation", Json::text(d.generation.to_string())),
            (
                "index",
                d.index.map_or(Json::Null, |(structure, prims)| {
                    Json::object([
                        ("structure_digest", Json::text(structure.to_string())),
                        ("prim_count", Json::text(prims.to_string())),
                    ])
                }),
            ),
            // The compact revision (issue 865): the layer list grows with the element
            // count and pushed every large write over the reply budget, so a reply names
            // the count; the full list is the `open-revision` answer.
            ("layer_count", Json::text(d.layers.len().to_string())),
        ])
    });
    Json::object([
        ("revision_id", Json::text(revision.revision_id.clone())),
        ("sequence", Json::text(revision.sequence.to_string())),
        (
            "manifest_digest",
            Json::text(revision.manifest_digest.to_string()),
        ),
        ("manifest", details),
    ])
}

pub(crate) fn footprint_json(footprint: Option<&Footprint>) -> Json {
    let entries = |set: &std::collections::BTreeSet<Entry>| {
        Json::Array(
            set.iter()
                .map(|e| {
                    let (kind, id) = match e.target {
                        Target::Element(id) => ("element", id.to_string()),
                        Target::Definition(digest) => ("definition", digest.to_string()),
                        Target::AttrSchema => (
                            "schema",
                            beamcraft_layer_engine::authored::ATTR_SCHEMA_IDENTITY.to_string(),
                        ),
                    };
                    Json::object([
                        ("target_kind", Json::text(kind)),
                        ("target", Json::text(id)),
                        ("group", Json::text(e.group.as_str())),
                    ])
                })
                .collect(),
        )
    };
    footprint.map_or(Json::Null, |f| {
        Json::object([
            ("reads", entries(f.reads())),
            ("writes", entries(f.writes())),
        ])
    })
}

fn created_json(created: &Created, op_id: OpId) -> Run<Json> {
    Ok(Json::object([
        (
            "outcome",
            Json::text(if created.replayed {
                "plate_replayed"
            } else {
                "plate_created"
            }),
        ),
        ("op_id", Json::text(op_id.to_string())),
        ("plate", plate_json(&created.plate)?),
        ("revision", revision_json(&created.revision)),
        ("footprint", footprint_json(created.footprint.as_ref())),
    ]))
}

fn freshness_json(
    freshness: Freshness,
    stored_value: Option<f64>,
    stored_status: Option<&str>,
) -> Run<Json> {
    Ok(Json::object([
        ("freshness", Json::text(freshness.as_str())),
        ("stored_value", stored_value.map_or(Ok(Json::Null), num)?),
        (
            "stored_status",
            stored_status.map_or(Json::Null, Json::text),
        ),
    ]))
}

/// The stored quantity record of one element against what the engine computes now. A `stale`
/// stored value is shown as a previous value, never as the current one.
fn stored_json(report: &QuantityReport) -> Run<Json> {
    let stored = report.stored.as_ref();
    Ok(Json::object([
        (
            "volume",
            freshness_json(
                report.assessment.volume,
                stored.map(|s| s.volume_mm3),
                stored.map(|s| s.volume_status.as_str()),
            )?,
        ),
        (
            "mass",
            freshness_json(
                report.assessment.mass,
                stored.and_then(|s| s.mass_kg),
                stored.map(|s| s.mass_status.as_str()),
            )?,
        ),
        (
            "expected_shape_signature",
            Json::text(report.expected.shape_signature.to_string()),
        ),
        (
            "expected_gross_signature",
            Json::text(report.expected.gross_signature.to_string()),
        ),
        (
            "expected_mass_signature",
            Json::text(report.expected.mass_signature.to_string()),
        ),
        (
            "stored_algorithm",
            stored.map_or(Json::Null, |s| Json::text(s.algorithm.as_str())),
        ),
        (
            "superseded_algorithm",
            Json::Bool(stored.is_some_and(|s| is_superseded_algorithm(&s.algorithm))),
        ),
        (
            "stored_shape_signature",
            stored.map_or(Json::Null, |s| Json::text(s.shape_signature.to_string())),
        ),
        (
            "stored_mass_signature",
            stored.map_or(Json::Null, |s| Json::text(s.mass_signature.to_string())),
        ),
    ]))
}

/// The element JSON with its stored-quantity report and its level (D2) attached.
fn with_stored(element: Json, id: ElementId, inspection: &Inspection) -> Run<Json> {
    let Json::Object(mut object) = element else {
        return Ok(element);
    };
    let shared = shared_definition(inspection, id)?;
    object.insert(
        "shared_definition".into(),
        shared.map_or(Json::Null, |shared| {
            Json::object([
                ("id", Json::text(shared.owner.to_string())),
                ("part_count", Json::uint(shared.part_count as u64)),
            ])
        }),
    );
    if let Some(report) = inspection.quantities.get(&id) {
        object.insert("stored_quantities".into(), stored_json(report)?);
    }
    object.insert(
        "level".into(),
        inspection
            .levels
            .level_of(&id)
            .map_or(Json::Null, |l| Json::text(l.to_string())),
    );
    Ok(Json::Object(object))
}

/// Adds the readable names of the definitions an element pins (`profile_name` for a member,
/// `material_name`), or null when the definition has no name (published before A07.2).
fn with_names(
    element: Json,
    profile: Option<ContentDigest>,
    material: Option<ContentDigest>,
    inspection: &Inspection,
) -> Json {
    let Json::Object(mut object) = element else {
        return element;
    };
    let name = |digest: Option<ContentDigest>| {
        digest
            .and_then(|digest| definition_name(inspection, digest))
            .map_or(Json::Null, Json::text)
    };
    if profile.is_some() {
        object.insert("profile_name".into(), name(profile));
    }
    object.insert("material_name".into(), name(material));
    Json::Object(object)
}

/// The `inspect-elements` reply for `inspection` (also framed by `export-view --with-element`).
/// `only` keeps one element in the lists (plates, members, the snapshot's elements and their
/// meshes), none when the revision does not hold it, and names it as `element_filter`; the
/// counts still describe the whole revision. Without it the reply lists everything.
pub(crate) fn inspection_json(inspection: &Inspection, only: Option<ElementId>) -> Run<Json> {
    let mut reply = match only {
        Some(id) => inspection_listing(inspection, Some(&BTreeSet::from([id])))?,
        None => inspection_listing(inspection, None)?,
    };
    if let (Some(id), Json::Object(fields)) = (only, &mut reply) {
        fields.insert("element_filter".into(), Json::text(id.to_string()));
    }
    Ok(reply)
}

/// The `inspect-elements` command: one element (`--element`), one page of elements
/// (`--offset`/`--limit`) or the whole revision. The whole revision that does not fit the
/// output budget is refused with the way out named, never truncated.
fn inspect_elements_json(
    inspection: &Inspection,
    element: Option<ElementId>,
    options: &BTreeMap<&str, &str>,
) -> Run<Json> {
    let paged = options.contains_key("--offset") || options.contains_key("--limit");
    if paged && element.is_some() {
        return Err(invalid("--element and --offset/--limit cannot be combined"));
    }
    if paged {
        return inspection_page_json(inspection, options);
    }
    let reply = inspection_json(inspection, element)?;
    if element.is_none() && reply.encode(&Limits::DEFAULT).is_err() {
        return Err(Refusal {
            rule_id: None,
            code: ErrorCode::LimitExceeded,
            message: "the whole revision exceeds the output budget: page it with --offset and \
                      --limit, or name one --element",
        });
    }
    Ok(reply)
}

/// One page of the `inspect-elements` reply: the elements of the revision in element-id order
/// (plates, members, grids and every other element of the snapshot), `--offset` first and at
/// most `--limit` (64 by default, at most 256) of them, shrunk until the reply fits the output
/// budget. Counts and levels describe the whole revision; `element_count`, `offset`,
/// `page_size` and `next_offset` (null on the last page) frame the page.
fn inspection_page_json(inspection: &Inspection, options: &BTreeMap<&str, &str>) -> Run<Json> {
    let (offset, limit) = page_of(options)?;
    let ids: Vec<ElementId> = inspection
        .snapshot
        .elements()
        .iter()
        .map(|e| e.id)
        .chain(inspection.plates.iter().map(|p| p.authored.id))
        .chain(inspection.unsupported_plates.iter().map(|p| p.authored.id))
        .chain(inspection.members.iter().map(|m| m.authored.id))
        .chain(inspection.grids.iter().map(|g| g.id))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let total = ids.len();
    let available = total.saturating_sub(offset);
    fit_page(available, limit, |count| {
        let keep: BTreeSet<ElementId> = ids.iter().skip(offset).take(count).copied().collect();
        let mut reply = inspection_listing(inspection, Some(&keep))?;
        let next = offset.saturating_add(count);
        if let Json::Object(fields) = &mut reply {
            fields.insert("element_count".into(), Json::uint(total as u64));
            fields.insert("offset".into(), Json::uint(offset as u64));
            fields.insert("page_size".into(), Json::uint(keep.len() as u64));
            fields.insert(
                "next_offset".into(),
                if next < total {
                    Json::uint(next as u64)
                } else {
                    Json::Null
                },
            );
        }
        Ok(reply)
    })
}

/// The `inspect-elements` reply keeping only the elements in `keep` in the lists (plates,
/// members, grids, the snapshot's elements and their meshes); `None` keeps everything. The
/// counts always describe the whole revision.
fn inspection_listing(inspection: &Inspection, keep: Option<&BTreeSet<ElementId>>) -> Run<Json> {
    let snapshot = &inspection.snapshot;
    let wanted = |id: ElementId| keep.is_none_or(|k| k.contains(&id));
    let shown: Vec<_> = snapshot
        .elements()
        .iter()
        .filter(|e| wanted(e.id))
        .collect();
    let mut plates = inspection
        .plates
        .iter()
        .filter(|p| wanted(p.authored.id))
        .map(|p| {
            Ok(with_names(
                with_stored(plate_json(p)?, p.authored.id, inspection)?,
                None,
                p.authored.material,
                inspection,
            ))
        })
        .collect::<Run<Vec<_>>>()?;
    for p in &inspection.unsupported_plates {
        if wanted(p.authored.id) {
            plates.push(with_names(
                with_stored(unsupported_plate_json(p)?, p.authored.id, inspection)?,
                None,
                p.authored.material,
                inspection,
            ));
        }
    }
    plates.sort_by_key(|p| {
        p.get("element_id")
            .ok()
            .and_then(|id| id.string().ok())
            .unwrap_or("")
            .to_owned()
    });
    let members = inspection
        .members
        .iter()
        .filter(|m| wanted(m.authored.id))
        .map(|m| {
            Ok(with_names(
                with_stored(member_json(m)?, m.authored.id, inspection)?,
                Some(m.authored.profile),
                m.authored.material,
                inspection,
            ))
        })
        .collect::<Run<Vec<_>>>()?;
    let meshes = snapshot
        .meshes()
        .iter()
        .filter(|m| {
            keep.is_none()
                || shown.iter().any(|e| {
                    e.full.mesh_digest == m.digest() || e.simplified.mesh_digest == m.digest()
                })
        })
        .map(|m| {
            Json::object([
                ("digest", Json::text(m.digest().to_string())),
                ("bytes", Json::uint(m.bytes().len() as u64)),
                ("vertices", Json::uint(u64::from(m.vertex_count()))),
                ("triangles", Json::uint(u64::from(m.triangle_count()))),
            ])
        })
        .collect();
    let mut entries = shown
        .iter()
        .map(|e| {
            Ok(Json::object([
                ("id", Json::text(e.id.to_string())),
                ("instance", Json::uint(u64::from(e.index))),
                ("mesh_digest", Json::text(e.full.mesh_digest.to_string())),
                ("placement_mm", triple(e.placement_mm)?),
                (
                    "orientation_xyzw",
                    Json::Array(
                        e.orientation_xyzw
                            .into_iter()
                            .map(num)
                            .collect::<Run<Vec<_>>>()?,
                    ),
                ),
                ("world_min_mm", triple(e.full.world_bounds.min)?),
                ("world_max_mm", triple(e.full.world_bounds.max)?),
            ]))
        })
        .collect::<Run<Vec<_>>>()?;
    for p in &inspection.unsupported_plates {
        if wanted(p.authored.id) {
            entries.push(Json::object([
                ("id", Json::text(p.authored.id.to_string())),
                ("instance", Json::Null),
                ("mesh_digest", Json::Null),
                ("shape_key", Json::Null),
                ("geometry_status", Json::text("unsupported")),
                ("placement_mm", triple(p.authored.placement.translation_mm)?),
                ("world_min_mm", Json::Null),
                ("world_max_mm", Json::Null),
            ]));
        }
    }
    entries.sort_by_key(|p| {
        p.get("id")
            .ok()
            .and_then(|id| id.string().ok())
            .unwrap_or("")
            .to_owned()
    });
    let reply = Json::object([
        ("outcome", Json::text("plate_inspection")),
        ("revision", revision_json(&inspection.revision)),
        (
            "plate_count",
            Json::uint(
                inspection
                    .plates
                    .len()
                    .saturating_add(inspection.unsupported_plates.len()) as u64,
            ),
        ),
        ("member_count", Json::uint(inspection.members.len() as u64)),
        (
            "grids",
            crate::grid_cmd::views_json(
                &inspection
                    .grids
                    .iter()
                    .filter(|g| wanted(g.id))
                    .cloned()
                    .collect::<Vec<_>>(),
            )?,
        ),
        (
            "other_element_count",
            Json::uint(inspection.other_elements as u64),
        ),
        ("plates", Json::Array(plates)),
        ("members", Json::Array(members)),
        (
            "project_id_record",
            inspection
                .project_record
                .as_deref()
                .map_or(Json::Null, Json::text),
        ),
        (
            "levels",
            crate::level_cmd::views_json(&beamcraft_commands::level::views(&inspection.levels))?,
        ),
        (
            "snapshot",
            Json::object([
                ("synthetic", Json::Bool(false)),
                ("token", Json::text(snapshot.token().as_str())),
                (
                    "pin_revision",
                    Json::text(snapshot.pin().revision().to_string()),
                ),
                (
                    "pin_generation",
                    Json::text(snapshot.pin().generation().to_string()),
                ),
                ("elements", Json::Array(entries)),
                ("meshes", Json::Array(meshes)),
            ]),
        ),
    ]);
    Ok(reply)
}

/// Domain failures retain the exact F10 rule through CLI adapters.
pub(crate) fn domain_diagnostics(error: &Refusal) -> Vec<Json> {
    error
        .rule_id
        .into_iter()
        .map(|rule| {
            Json::object([
                ("rule_id", Json::text(rule)),
                ("severity", Json::text("error")),
                ("code", Json::text(error.code.as_str())),
                ("message", Json::text(error.message)),
            ])
        })
        .collect()
}

/// The layered lookup of the project: the project's own copy of its environment (the project
/// layer), then the user-owned firm libraries of the application data, then the built-in
/// neutral environment. The model layer answers before any of them: a designation the head
/// already defines never reaches this chain. `None` when no layer of the chain declares a
/// profile library.
fn project_lookup(options: &BTreeMap<&str, &str>) -> Run<Option<Lookup>> {
    let Some(store) = options.get("--store") else {
        return Ok(None);
    };
    let chain = project_library_chain(std::path::Path::new(store), None)?;
    if chain.lookup.sources().is_empty() {
        return Ok(None);
    }
    Ok(Some(chain.lookup))
}

/// The project's chain for the names of a creation command ([`selected`]): the project's own
/// copy of its environment (the project layer), then the user-owned firm libraries of the
/// application data, then the built-in neutral environment. It is built when a name reaches the
/// libraries: the model layer answers before this chain, so a name the head already defines
/// never builds it.
fn project_chain(options: &BTreeMap<&str, &str>) -> Run<ProjectChain> {
    let store = options
        .get("--store")
        .ok_or_else(|| invalid("--store is required"))?;
    project_library_chain(std::path::Path::new(store), None)
}

/// The fastener chain of `create-bolt-group` and `update-bolt-group`: the one
/// `--fastener-library` file the command names, a chain of a single `library` layer that answers
/// alone, or else the fastener libraries of the project's chain (BC-ENV-002: bolts ride the
/// environment the project was created with).
pub(crate) fn fastener_chain(options: &BTreeMap<&str, &str>) -> Run<ProjectChain> {
    let Some(path) = options.get("--fastener-library") else {
        return project_chain(options);
    };
    Ok(ProjectChain {
        lookup: Lookup::default(),
        fastener_lookup: Some(open_fastener_lookup(path)?),
        material_lookup: None,
        environment: None,
        environment_lost: None,
        firm_refused: Vec::new(),
    })
}

/// A shadow record of a reply: the name, the library and layer that answer it, and the weaker
/// library and layer it shadows.
pub(crate) fn shadow_json(records: impl IntoIterator<Item = Shadowed>) -> Json {
    Json::Array(
        records
            .into_iter()
            .map(|s| {
                Json::object([
                    ("designation", Json::text(s.designation)),
                    ("used_library", Json::text(s.used_library)),
                    ("used_layer", Json::text(s.used_layer)),
                    ("shadowed_library", Json::text(s.shadowed_library)),
                    ("shadowed_layer", Json::text(s.shadowed_layer)),
                ])
            })
            .collect(),
    )
}

/// The lost environment copy of a project, as a reply reports it beside the chain's answer.
pub(crate) fn environment_lost_json(lost: &EnvironmentCopyLost) -> Json {
    Json::object([
        ("path", Json::text(lost.path.clone())),
        ("message", Json::text(lost.message.clone())),
    ])
}

/// What the names of a command resolved through, for its reply: one record per name that went
/// through the layers, and the lost environment a consulted chain reported (#628).
#[derive(Default)]
pub(crate) struct Lookups {
    records: Vec<Json>,
    environment_lost: Option<Json>,
}

impl Lookups {
    /// Notes that `name` of its namespace answered through the layers with `found`.
    pub(crate) fn note(&mut self, name: &str, found: &Resolved) {
        if self.environment_lost.is_none() {
            self.environment_lost = found.environment_lost.as_ref().map(environment_lost_json);
        }
        self.records.push(Json::object([
            ("namespace", Json::text(found.record.namespace().token())),
            ("name", Json::text(name)),
            ("layer", Json::text(found.layer)),
            (
                "library",
                found
                    .library
                    .as_ref()
                    .map_or(Json::Null, |info| Json::text(info.id.clone())),
            ),
            ("shadowed", shadow_json(found.shadowed.iter().cloned())),
        ]));
    }
}

/// The reply of a command that resolved names through the layers: its `lookups`, and the
/// `environment_lost` a consulted chain reported, beside the command's own fields. A command
/// that gave digests, or no name, keeps its reply as it was.
pub(crate) fn with_lookups(reply: Json, lookups: &Lookups) -> Json {
    let mut fields = match reply {
        Json::Object(fields) => fields,
        _ => return reply,
    };
    if !lookups.records.is_empty() {
        fields.insert("lookups".into(), Json::Array(lookups.records.clone()));
    }
    if let Some(lost) = &lookups.environment_lost {
        fields.insert("environment_lost".into(), lost.clone());
    }
    Json::Object(fields)
}

/// The material resolver over the same layered chain. A project whose environment copy
/// declares no material libraries keeps the seeded-constants behaviour — a grade the model does
/// not define stays `NOT_FOUND`, never a substitute — unless the firm layer of the application
/// data provides one.
fn project_material_lookup(options: &BTreeMap<&str, &str>) -> Run<Option<Lookup>> {
    let Some(store) = options.get("--store") else {
        return Ok(None);
    };
    Ok(project_library_chain(std::path::Path::new(store), None)?.material_lookup)
}

/// The designations of the project's environment that the model does not define yet, for
/// pickers: what `definitions` lists beside the profiles already in the model.
fn environment_profiles_json(inspection: &Inspection, options: &BTreeMap<&str, &str>) -> Run<Json> {
    let Some(lookup) = project_lookup(options)? else {
        return Ok(Json::Array(Vec::new()));
    };
    let mut listed = Vec::new();
    for entry in beamcraft_commands::catalog::available_profiles(inspection, &lookup) {
        let mut object = BTreeMap::from([
            ("designation".into(), Json::text(entry.designation.clone())),
            ("kind".into(), Json::text(entry.record.kind())),
        ]);
        let mut extra = Vec::new();
        match &entry.record {
            DefinitionRecord::RectangleProfile {
                width_mm,
                height_mm,
                section,
            } => {
                extra.push(("width_mm", num(*width_mm)?));
                extra.push(("height_mm", num(*height_mm)?));
                section_fields(&mut extra, section)?;
            }
            DefinitionRecord::SectionProfile { shape, section } => {
                profile_shape_fields(&mut extra, shape, section)?;
            }
            _ => {}
        }
        for (key, value) in extra {
            object.insert(key.into(), value);
        }
        listed.push(Json::Object(object));
    }
    Ok(Json::Array(listed))
}

/// The grades of the project's environment that the model does not define yet, for pickers
/// (#636): what `definitions` lists beside the profiles. A grade is spent once the model holds
/// the catalogue material under any of its selectable names.
fn environment_materials_json(
    inspection: &Inspection,
    options: &BTreeMap<&str, &str>,
) -> Run<Json> {
    let Some(lookup) = project_material_lookup(options)? else {
        return Ok(Json::Array(Vec::new()));
    };
    let defined: Vec<&str> = inspection
        .definitions
        .values()
        .filter(|record| record.kind() == "material")
        .flat_map(DefinitionRecord::selectable_names)
        .collect();
    let mut listed = Vec::new();
    for (_, entry) in lookup.effective() {
        if defined.contains(&entry.designation.as_str()) {
            continue;
        }
        listed.push(Json::object([
            ("grade", Json::text(entry.designation.clone())),
            ("kind", Json::text(entry.record.kind())),
        ]));
    }
    Ok(Json::Array(listed))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn steel(density: f64) -> (ContentDigest, DefinitionRecord) {
        let record = DefinitionRecord::Material {
            density_kg_m3: Some(density),
            grade: None,
            standard: None,
            display_name: Some("Steel".into()),
        };
        (record.resource().unwrap().digest, record)
    }

    #[test]
    fn a_large_ambiguous_set_is_capped_counted_and_still_encodes_with_its_code() {
        let found: Vec<_> = (1..=4096).map(|i| steel(f64::from(i))).collect();
        let diagnostics = ambiguity_diagnostics(&found);
        assert_eq!(diagnostics.len(), MAX_LISTED_CANDIDATES + 1);
        let summary = diagnostics.last().unwrap();
        assert_eq!(summary.get("candidate_count").unwrap().float(), Ok(4096.0));
        assert_eq!(summary.get("listed").unwrap().float(), Ok(16.0));
        let (json, exit) = report_with(Err(invalid("ambiguous")), diagnostics);
        assert_eq!(exit, 2);
        // The shared encoder accepts it and keeps the error code.
        let bytes = json.encode(&Limits::DEFAULT).unwrap();
        let back = beamcraft_json::decode(&bytes, &Limits::DEFAULT).unwrap();
        assert_eq!(back.get("code").unwrap().string(), Ok("INVALID_ARGUMENT"));
        // A small set lists everything and adds no summary.
        assert_eq!(ambiguity_diagnostics(&found[..3]).len(), 3);
    }

    #[test]
    fn a_page_shrinks_until_its_response_fits_the_encoder_budgets() {
        // 256 strings of 4096 bytes are just over the 1 MiB output limit.
        let page = |count: usize| {
            Ok(Json::object([(
                "items",
                Json::Array(vec![Json::text("a".repeat(4096)); count]),
            )]))
        };
        let json = fit_page(256, 256, page).unwrap();
        let shown = json.get("items").unwrap().array().unwrap().len();
        assert!(shown > 0 && shown < 256, "{shown}");
        assert!(json.encode(&Limits::DEFAULT).is_ok());
        let one = fit_page(1, 256, page).unwrap();
        assert_eq!(one.get("items").unwrap().array().unwrap().len(), 1);
        let none = fit_page(0, 256, page).unwrap();
        assert!(none.get("items").unwrap().array().unwrap().is_empty());
    }

    #[test]
    fn page_options_are_bounded() {
        let options = |pairs: &[(&'static str, &'static str)]| pairs.iter().copied().collect();
        assert_eq!(page_of(&options(&[])).unwrap(), (0, DEFAULT_PAGE));
        assert_eq!(
            page_of(&options(&[("--offset", "5"), ("--limit", "256")])).unwrap(),
            (5, 256)
        );
        for bad in [("--limit", "0"), ("--limit", "257"), ("--offset", "-1")] {
            assert!(page_of(&options(&[bad])).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn used_by_page_options_are_bounded_and_absent_means_every_user() {
        let options = |pairs: &[(&'static str, &'static str)]| pairs.iter().copied().collect();
        assert_eq!(used_by_page_of(&options(&[])).unwrap(), None);
        // The page of definitions does not page the users.
        assert_eq!(
            used_by_page_of(&options(&[("--offset", "5")])).unwrap(),
            None
        );
        assert_eq!(
            used_by_page_of(&options(&[
                ("--used-by-offset", "5"),
                ("--used-by-limit", "256")
            ]))
            .unwrap(),
            Some((5, 256))
        );
        assert_eq!(
            used_by_page_of(&options(&[("--used-by-limit", "4")])).unwrap(),
            Some((0, 4))
        );
        for bad in [
            ("--used-by-limit", "0"),
            ("--used-by-limit", "257"),
            ("--used-by-offset", "-1"),
            ("--used-by-offset", "x"),
        ] {
            assert!(used_by_page_of(&options(&[bad])).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_definition_lists_every_user_until_the_users_are_paged() {
        // Issue 865: one entry of about 26,760 users is over the output budget, and no page of
        // definitions can split an entry; a page of users always fits.
        let id = |n: usize| ElementId::parse(&format!("019a7bf0-0000-7000-8000-{n:012x}")).unwrap();
        let users: Vec<ElementId> = (0..27_000).map(id).collect();
        let entry = |page: Option<(usize, usize)>| {
            Json::Object(
                used_by_fields(&users, page)
                    .into_iter()
                    .map(|(key, value)| (key.to_owned(), value))
                    .collect(),
            )
        };
        // Unpaged: every user and no paging field; the entry alone is over the budget.
        let whole = entry(None);
        assert_eq!(whole.get("used_by").unwrap().array().unwrap().len(), 27_000);
        assert!(whole.get("used_by_count").is_err());
        assert!(whole.encode(&Limits::DEFAULT).is_err());
        // That refusal names the way out only while the users are not paged.
        let too_large = || Refusal {
            rule_id: None,
            code: ErrorCode::LimitExceeded,
            message: ENTRY_TOO_LARGE,
        };
        let named = users_way_out(too_large(), true);
        assert_eq!(named.code, ErrorCode::LimitExceeded);
        assert!(
            named
                .message
                .contains("--used-by-offset and --used-by-limit"),
            "{}",
            named.message
        );
        assert_eq!(users_way_out(too_large(), false).message, ENTRY_TOO_LARGE);
        // The first page, the last one, and an offset past the end.
        let first = entry(Some((0, DEFAULT_PAGE)));
        assert!(first.encode(&Limits::DEFAULT).is_ok());
        assert_eq!(
            first.get("used_by").unwrap().array().unwrap().len(),
            DEFAULT_PAGE
        );
        assert_eq!(first.get("used_by_count").unwrap().unsigned(), Ok(27_000));
        assert_eq!(
            first.get("used_by_next_offset").unwrap().unsigned(),
            Ok(DEFAULT_PAGE as u64)
        );
        let last = entry(Some((26_944, 64)));
        assert_eq!(last.get("used_by").unwrap().array().unwrap().len(), 56);
        assert_eq!(*last.get("used_by_next_offset").unwrap(), Json::Null);
        let beyond = entry(Some((27_000, 64)));
        assert!(beyond.get("used_by").unwrap().array().unwrap().is_empty());
        assert_eq!(*beyond.get("used_by_next_offset").unwrap(), Json::Null);
        // A page follows the element ids, as the whole list does.
        let second = entry(Some((1, 1)));
        let shown = second.get("used_by").unwrap().array().unwrap()[0]
            .string()
            .unwrap();
        assert_eq!(shown, id(1).to_string());
    }
}

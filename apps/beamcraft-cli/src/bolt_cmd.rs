// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! A14.3 headless commands: `create-bolt-group` and `update-bolt-group` place a row of
//! identical fasteners of a pinned library definition between two or more parts and edit one
//! group as one atomic edit (`--repin` follows the current library; an A05 group is upgraded
//! by supplying the placement inputs and a fastener). With `--hole-mode generate` the group
//! also writes one group-owned hole record per crossing fastener on every connected plate
//! (A14.4); `--hole-mode none` (a screw's default) writes no part. The A05 `create-bolt` token
//! is retired: stored annotation groups stay readable and upgradable, `bolts` lists them. A
//! fastener is named by designation, which resolves through the one creation resolver of #628
//! (`beamcraft_commands::library::resolve`), the model first and then the project's chain, or by
//! `--fastener-digest`. The commands call the engine API through `beamcraft_commands::bolt` and
//! print one JSON object with the same error shape and exit codes as the weld commands.

use crate::command_context::{self, CONTEXT_OPTIONS};
use crate::plate_cmd::{
    Lookups, ambiguity_diagnostics, digest_option, fastener_chain, footprint_json, id_error,
    revision_json, with_lookups,
};
use crate::report::report_with;
use beamcraft_commands::bolt::{
    BoltGroupView, BoltView, GroupChange, GroupInput, PinnedFastener, bolt_groups, bolt_listing,
    bolts, create_bolt_group, fastener_by_digest, normalize_group_plane, pinned_fastener,
    update_bolt_group,
};
use beamcraft_commands::definition::{DefinitionRecord, head_definitions};
use beamcraft_commands::library::{Namespace, Resolution, resolve};
use beamcraft_host::{
    ids::IdSource,
    revision::{NoFault, RevisionStore},
    storage::BlobStore,
};
use beamcraft_json::Json;
use beamcraft_model::error::ErrorCode;
use beamcraft_model::id::{ElementId, OpId};
use session::Refusal;
use std::collections::BTreeMap;
use std::ffi::OsString;
use steel::model::command::{BoltLength, BoltSpacing, CreateBoltGroup, UpdateBoltGroup};
use steel::model::fastener::{HoleMode, HoleType, SlotAxis};

type Run<T> = Result<T, Refusal>;

fn invalid(message: &'static str) -> Refusal {
    Refusal {
        rule_id: None,
        code: ErrorCode::InvalidArgument,
        message,
    }
}

/// Runs one bolt command and returns the JSON result and the process exit code.
pub fn execute(args: &[OsString]) -> (Json, u8) {
    let mut candidates = Vec::new();
    let result = run(args, &mut candidates);
    report_with(result, candidates)
}

/// Parses `X,Y,Z` as three finite numbers of millimetres.
fn vec3(text: &str) -> Run<[f64; 3]> {
    let parts: Option<Vec<f64>> = text
        .split(',')
        .map(|p| p.trim().parse::<f64>().ok())
        .collect();
    let Some(values) = parts else {
        return Err(invalid("the vector is three comma-separated numbers"));
    };
    let v: [f64; 3] = <[f64; 3]>::try_from(values.as_slice())
        .map_err(|_| invalid("the vector is three comma-separated numbers"))?;
    if v.iter().any(|n| !n.is_finite()) {
        return Err(Refusal {
            rule_id: None,
            code: ErrorCode::NonFiniteNumber,
            message: "the vector is three comma-separated numbers",
        });
    }
    Ok(v)
}

/// Parses `a,b,c` as a non-empty list of finite numbers.
fn f64_list(text: &str, what: &'static str) -> Run<Vec<f64>> {
    let values = text
        .split(',')
        .map(|p| p.trim().parse::<f64>().map_err(|_| invalid(what)))
        .collect::<Run<Vec<_>>>()?;
    if values.is_empty() || values.iter().any(|n| !n.is_finite()) {
        return Err(invalid(what));
    }
    Ok(values)
}

/// `--row-spacings`: absent keeps the stored rows (one row on a creation), `none` is one row,
/// else the distances between neighbouring rows across the row line.
fn row_spacings(options: &BTreeMap<&str, &str>) -> Run<Option<Vec<f64>>> {
    match options.get("--row-spacings").map(|t| t.trim()) {
        None => Ok(None),
        Some("none") => Ok(Some(Vec::new())),
        Some(text) => f64_list(
            text,
            "--row-spacings is none or a comma-separated list of positive numbers",
        )
        .map(Some),
    }
}

fn boolean(text: &str) -> Run<bool> {
    match text {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(invalid(
            "--washer-under-head and --washer-under-nut are true or false",
        )),
    }
}

/// Normalizes a plane normal: the model stores a unit vector, so the CLI normalizes its input
/// and refuses zero as degenerate.
fn unit_normal(text: &str) -> Run<[f64; 3]> {
    normalize_group_plane(vec3(text)?)
}

/// The stored record of one group: the row inputs, the authoritative spacings and the resolved
/// length. The bearing point of fastener `i` is `point1 + on_plane*y + depth*z + s_i*x`, with
/// `s_0` the offset start and `s_{k+1} = s_k + spacings[k]`.
fn spec_fields(view: &BoltGroupView) -> Vec<(&'static str, Json)> {
    let doubles = |name: &'static str, values: &[f64]| {
        (
            name,
            Json::Array(values.iter().map(|n| Json::text(n.to_string())).collect()),
        )
    };
    vec![
        doubles("point1_mm", &view.spec.point1_mm),
        doubles("point2_mm", &view.spec.point2_mm),
        doubles("plane_normal_mm", &view.spec.plane_normal_mm),
        (
            "rotation_rad",
            Json::text(view.spec.rotation_rad.to_string()),
        ),
        ("on_plane_mm", Json::text(view.spec.on_plane_mm.to_string())),
        ("cut_depth_mm", optional(view.spec.cut_depth_mm)),
        ("depth_mm", Json::text(view.spec.depth_mm.to_string())),
        (
            "offset_start_mm",
            Json::text(view.spec.offset_start_mm.to_string()),
        ),
        ("spacing_mode", Json::text(view.spec.spacing_mode.clone())),
        (
            "spacing_value_mm",
            Json::text(view.spec.spacing_value_mm.to_string()),
        ),
        doubles("spacings_mm", &view.spec.spacings_mm),
        doubles("row_spacings_mm", &view.spec.row_spacings_mm),
        ("length_mode", Json::text(view.spec.length_mode.clone())),
        ("length_mm", Json::text(view.spec.length_mm.to_string())),
        (
            "washer_under_head",
            Json::text(view.spec.washer_under_head.to_string()),
        ),
        (
            "washer_under_nut",
            Json::text(view.spec.washer_under_nut.to_string()),
        ),
        ("hole_mode", Json::text(view.spec.hole_mode.clone())),
        ("hole_clearance_mm", optional(view.spec.hole_clearance_mm)),
        ("hole_diameter_mm", optional(view.spec.hole_diameter_mm)),
        ("hole_type", Json::text(view.spec.hole_type.clone())),
        ("slot_length_mm", optional(view.spec.slot_length_mm)),
        (
            "slot_axis",
            match &view.spec.slot_axis {
                Some(axis) => Json::text(axis.clone()),
                None => Json::Null,
            },
        ),
    ]
}

/// An optional stored number: its text, or `null` when the record carries none.
fn optional(value: Option<f64>) -> Json {
    match value {
        Some(value) => Json::text(value.to_string()),
        None => Json::Null,
    }
}

/// The `--hole-type`, `--slot-length` and `--slot-axis` options: `None` when none is given (an
/// edit then keeps the stored shape, a creation is round). A slotted hole needs its length; the
/// axis defaults to `x`, along the row.
fn hole_type(options: &BTreeMap<&str, &str>) -> Run<Option<HoleType>> {
    let slot_length = options
        .get("--slot-length")
        .map(|v| {
            v.parse::<f64>()
                .map_err(|_| invalid("--slot-length is a number of millimetres"))
        })
        .transpose()?;
    let slot_axis = options
        .get("--slot-axis")
        .map(|v| SlotAxis::from_token(v).ok_or_else(|| invalid("--slot-axis is x or y")))
        .transpose()?;
    match options.get("--hole-type").copied() {
        None if slot_length.is_none() && slot_axis.is_none() => Ok(None),
        None => Err(invalid(
            "--slot-length and --slot-axis need --hole-type slotted",
        )),
        Some("round") if slot_length.is_none() && slot_axis.is_none() => Ok(Some(HoleType::Round)),
        Some("round") => Err(invalid(
            "a round hole takes no --slot-length or --slot-axis",
        )),
        Some("slotted") => Ok(Some(HoleType::Slotted {
            length_mm: slot_length
                .ok_or_else(|| invalid("--hole-type slotted needs --slot-length"))?,
            axis: slot_axis.unwrap_or(SlotAxis::X),
        })),
        Some(_) => Err(invalid("--hole-type is round or slotted")),
    }
}

/// The `--hole-mode` option: the amendment tokens, or the definition's preference when absent.
fn hole_mode(text: &str) -> Run<HoleMode> {
    match text {
        "generate" => Ok(HoleMode::Generate),
        "only" => Ok(HoleMode::Only),
        "none" => Ok(HoleMode::None),
        _ => Err(invalid("--hole-mode is generate, only or none")),
    }
}

fn views_json(views: &[BoltView]) -> Json {
    Json::Array(views.iter().map(bolt_entry).collect())
}

fn bolt_entry(v: &BoltView) -> Json {
    Json::object([
        ("id", Json::text(v.id.to_string())),
        ("name", Json::text(v.name.clone())),
        ("main", Json::text(v.main.to_string())),
        ("secondary", Json::text(v.secondary.to_string())),
        ("diameter_mm", Json::text(v.spec.diameter_mm.to_string())),
        ("count", Json::text(v.spec.count.to_string())),
        ("pitch_mm", Json::text(v.spec.pitch_mm.to_string())),
        (
            "origin_mm",
            Json::Array(
                v.spec
                    .origin_mm
                    .iter()
                    .map(|n| Json::text(n.to_string()))
                    .collect(),
            ),
        ),
        (
            "direction_mm",
            Json::Array(
                v.spec
                    .direction_mm
                    .iter()
                    .map(|n| Json::text(n.to_string()))
                    .collect(),
            ),
        ),
    ])
}

fn group_views_json(views: &[BoltGroupView]) -> Vec<Json> {
    views.iter().map(group_entry).collect()
}

fn group_entry(v: &BoltGroupView) -> Json {
    let mut fields = BTreeMap::new();
    fields.insert("id".to_owned(), Json::text(v.id.to_string()));
    fields.insert("name".to_owned(), Json::text(v.name.clone()));
    fields.insert(
        "parts".to_owned(),
        Json::Array(v.parts.iter().map(|p| Json::text(p.to_string())).collect()),
    );
    fields.insert(
        "fastener".to_owned(),
        match v.spec.fastener {
            Some(digest) => Json::text(digest.to_string()),
            None => Json::Null,
        },
    );
    fields.insert(
        "count".to_owned(),
        Json::text(
            (v.spec.spacings_mm.len() + 1)
                .saturating_mul(v.spec.row_spacings_mm.len() + 1)
                .to_string(),
        ),
    );
    for (name, value) in spec_fields(v) {
        fields.insert(name.to_owned(), value);
    }
    Json::Object(fields)
}

fn change_json(subject: ElementId, op_id: OpId, change: &GroupChange) -> Json {
    let outcome = if change.replayed {
        "bolt_group_replayed"
    } else {
        "bolt_group_committed"
    };
    Json::object([
        ("outcome", Json::text(outcome)),
        ("op_id", Json::text(op_id.to_string())),
        ("element_id", Json::text(subject.to_string())),
        (
            "changed_layers",
            Json::Array(change.changed_layers.iter().map(Json::text).collect()),
        ),
        ("bolt_groups", Json::Array(group_views_json(&change.groups))),
        ("revision", revision_json(&change.revision)),
        ("footprint", footprint_json(change.footprint.as_ref())),
    ])
}

/// The fastener definition a designation names, through the one creation resolver of #628
/// (`beamcraft_commands::library::resolve`). With `model`, a fastener the head already defines
/// answers first, then the fastener libraries of the project's own environment copy
/// (`create-project --environment`, BC-ENV-002), the firm layer and the neutral environment. A
/// `--fastener-library` file the command names answers alone, whatever the model holds: it is
/// the user's override of the chain. A repin follows the current library entry and passes
/// `model` false. The entry carries every value, so the model never needs the library again; the
/// answering layer is noted in `lookups` for the reply.
fn designated(
    store: &RevisionStore,
    options: &BTreeMap<&str, &str>,
    candidates: &mut Vec<Json>,
    model: bool,
    lookups: &mut Lookups,
) -> Run<DefinitionRecord> {
    let designation = options
        .get("--designation")
        .ok_or_else(|| invalid("--designation is required"))?;
    let model = if model && !options.contains_key("--fastener-library") {
        Some(head_definitions(store)?)
    } else {
        None
    };
    // A project whose chain declares no fastener library keeps the explicit `--fastener-library`
    // file requirement.
    let mut no_library = false;
    let chain = || {
        let chain = fastener_chain(options)?;
        no_library = chain.fastener_lookup.is_none();
        Ok(chain)
    };
    let found = match resolve(model.as_ref(), chain, Namespace::Fastener, designation)? {
        Resolution::Found(found) => found,
        Resolution::NotFound if no_library => {
            return Err(invalid("--fastener-library is required"));
        }
        Resolution::NotFound => {
            return Err(Refusal {
                rule_id: None,
                code: ErrorCode::NotFound,
                message: "no fastener definition in the head or in any library of the lookup has this designation",
            });
        }
        Resolution::Ambiguous(found) => {
            candidates.extend(ambiguity_diagnostics(&found));
            return Err(invalid(
                "the designation matches more than one fastener definition in the head; the diagnostics name their digests, give --fastener-digest",
            ));
        }
    };
    if !matches!(found.record, DefinitionRecord::Fastener { .. }) {
        return Err(invalid("the designation does not name a fastener"));
    }
    lookups.note(designation, &found);
    Ok(found.record)
}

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
    let mut create_options = vec![
        "--store",
        "--name",
        "--new-id",
        "--parts",
        "--fastener-library",
        "--fastener-digest",
        "--designation",
        "--point1",
        "--point2",
        "--plane-normal",
        "--rotation-deg",
        "--on-plane",
        "--depth",
        "--cut-depth",
        "--offset-start",
        "--spacings",
        "--row-spacings",
        "--count",
        "--pitch",
        "--offset-end",
        "--washer-under-head",
        "--washer-under-nut",
        "--length-mode",
        "--length",
        "--hole-mode",
        "--hole-clearance",
        "--hole-diameter",
        "--hole-type",
        "--slot-length",
        "--slot-axis",
    ];
    let own: &[&str] = match *command {
        "create-bolt-group" => create_options.leak(),
        "update-bolt-group" => {
            create_options.push("--target");
            create_options.push("--repin");
            create_options.leak()
        }
        "bolts" => &["--store", "--offset", "--limit"],
        "update-end-plate" | "preview-end-plate" => &[
            "--store",
            "--target",
            "--extension-above",
            "--extension-below",
        ],
        _ => return Err(invalid("unknown command")),
    };
    if !tail.len().is_multiple_of(2) || tail.len() > 64 {
        return Err(invalid("options are KEY VALUE pairs"));
    }
    let mut options = BTreeMap::new();
    for pair in tail.as_chunks::<2>().0 {
        let [key, value] = pair;
        let allowed = own.contains(key) || CONTEXT_OPTIONS.contains(key);
        if !allowed || options.insert(*key, *value).is_some() {
            return Err(invalid("unknown or repeated option"));
        }
    }
    let store_root = options
        .get("--store")
        .ok_or_else(|| invalid("--store is required"))?;
    let blobs = BlobStore::new(store_root).map_err(|e| Refusal {
        rule_id: None,
        code: e.code(),
        message: "store root is not usable",
    })?;
    let store = RevisionStore::new(blobs);
    let _claim = crate::plate_cmd::check_project_option(&store, &options)?;
    if *command == "bolts" {
        // Both collections come from one verified revision, so a page ranges over one
        // snapshot; the shared page range runs over the bolts first, then the A14.3 groups,
        // each in its element-id order.
        let (bolt_views, group_views) = bolt_listing(&store)?;
        let (bolt_total, group_total) = (bolt_views.len(), group_views.len());
        let paged = options.contains_key("--offset") || options.contains_key("--limit");
        if !paged {
            return crate::plate_cmd::whole_listing(
                Json::object([
                    ("outcome", Json::text("bolts")),
                    ("bolts", views_json(&bolt_views)),
                    ("bolt_groups", Json::Array(group_views_json(&group_views))),
                ]),
                "the whole bolt listing exceeds the output budget: page it with --offset and --limit",
            );
        }
        let (offset, limit) = crate::plate_cmd::page_of(&options)?;
        let total = bolt_total.saturating_add(group_total);
        let available = total.saturating_sub(offset);
        return crate::plate_cmd::fit_page(available, limit, |count| {
            let bolt_take = count.min(bolt_total.saturating_sub(offset));
            let group_take = count - bolt_take;
            let group_skip = offset.saturating_add(bolt_take).saturating_sub(bolt_total);
            let next = offset.saturating_add(count);
            Ok(Json::object([
                ("outcome", Json::text("bolts")),
                ("bolt_count", Json::uint(bolt_total as u64)),
                ("bolt_group_count", Json::uint(group_total as u64)),
                ("offset", Json::uint(offset as u64)),
                ("page_size", Json::uint(count as u64)),
                (
                    "next_offset",
                    if next < total {
                        Json::uint(next as u64)
                    } else {
                        Json::Null
                    },
                ),
                (
                    "bolts",
                    Json::Array(
                        bolt_views
                            .iter()
                            .skip(offset)
                            .take(bolt_take)
                            .map(bolt_entry)
                            .collect(),
                    ),
                ),
                (
                    "bolt_groups",
                    Json::Array(
                        group_views
                            .iter()
                            .skip(group_skip)
                            .take(group_take)
                            .map(group_entry)
                            .collect(),
                    ),
                ),
            ]))
        });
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
    // The end plate commands share this adapter and parse their own two extensions.
    if matches!(*command, "update-end-plate" | "preview-end-plate") {
        return crate::end_plate_cmd::run(&store, command, &options, &mut fresh);
    }
    let required = |key: &str, missing: &'static str| given(key).ok_or_else(|| invalid(missing));
    let number = |key: &'static str, missing: &'static str| -> Run<f64> {
        required(key, missing)?
            .parse::<f64>()
            .map_err(|_| invalid("the value is a number"))
    };
    let optional_number = |key: &str| -> Run<Option<f64>> {
        given(key)
            .map(|v| {
                v.parse::<f64>()
                    .map_err(|_| invalid("the value is a number"))
            })
            .transpose()
    };
    let optional_flag = |key: &str| -> Run<Option<bool>> { given(key).map(boolean).transpose() };
    // The definition is named one way: by digest, or by designation (through the model and the
    // chain, or the named file).
    if options.contains_key("--fastener-digest")
        && (options.contains_key("--designation") || options.contains_key("--fastener-library"))
    {
        return Err(invalid(
            "give --fastener-digest, or --designation with --fastener-library, not both",
        ));
    }
    let named = ["--fastener-library", "--designation", "--fastener-digest"]
        .iter()
        .any(|key| options.contains_key(*key));
    let element = |key: &str, missing: &'static str| -> Run<ElementId> {
        ElementId::parse(required(key, missing)?).map_err(id_error)
    };
    let parts = |options: &BTreeMap<&str, &str>| -> Run<Vec<ElementId>> {
        let text = options
            .get("--parts")
            .ok_or_else(|| invalid("--parts is one or more comma-separated part identities"))?;
        let parsed = text
            .split(',')
            .map(|p| ElementId::parse(p.trim()).map_err(id_error))
            .collect::<Run<Vec<_>>>()?;
        if parsed.is_empty() {
            return Err(invalid(
                "--parts is one or more comma-separated part identities",
            ));
        }
        Ok(parsed)
    };
    // The spacing pattern: an explicit list, or one of the two generators. Exactly one form is
    // given; the generators need --count.
    let spacing = |options: &BTreeMap<&str, &str>| -> Run<BoltSpacing> {
        let count = |options: &BTreeMap<&str, &str>| -> Run<usize> {
            options
                .get("--count")
                .map(|v| {
                    v.parse::<usize>()
                        .map_err(|_| invalid("--count is a whole number"))
                })
                .transpose()?
                .ok_or_else(|| invalid("--count is required with a generator"))
        };
        match (
            options.get("--spacings"),
            options.get("--pitch"),
            options.get("--offset-end"),
        ) {
            (Some(text), None, None) => Ok(BoltSpacing::Spacings(if text.trim() == "none" {
                Vec::new()
            } else {
                f64_list(
                    text,
                    "--spacings is none or a comma-separated list of positive numbers",
                )?
            })),
            (None, Some(pitch), None) => Ok(BoltSpacing::Pitch {
                count: count(options)?,
                pitch_mm: pitch
                    .parse::<f64>()
                    .map_err(|_| invalid("--pitch is a number of millimetres"))?,
            }),
            (None, None, Some(end)) => Ok(BoltSpacing::OffsetEnd {
                count: count(options)?,
                offset_end_mm: end
                    .parse::<f64>()
                    .map_err(|_| invalid("--offset-end is a number of millimetres"))?,
            }),
            _ => Err(invalid(
                "give exactly one of --spacings, --count with --pitch, or --count with --offset-end",
            )),
        }
    };
    let length_choice = |options: &BTreeMap<&str, &str>| -> Run<BoltLength> {
        match options.get("--length-mode").copied() {
            None => Ok(BoltLength::Auto),
            Some("auto") => Ok(BoltLength::Auto),
            Some("fixed") => Ok(BoltLength::Fixed(number(
                "--length",
                "--length is required with --length-mode fixed",
            )?)),
            Some(_) => Err(invalid("--length-mode is auto or fixed")),
        }
    };
    let opt_hole_mode = |options: &BTreeMap<&str, &str>| -> Run<Option<HoleMode>> {
        options.get("--hole-mode").map(|v| hole_mode(v)).transpose()
    };
    let context = command_context::parse(&options, &mut fresh)?;
    if *command == "create-bolt-group" {
        let point1 = vec3(required("--point1", "--point1 is required")?)?;
        let point2 = vec3(required("--point2", "--point2 is required")?)?;
        let normal = unit_normal(required("--plane-normal", "--plane-normal is required")?)?;
        let rotation = optional_number("--rotation-deg")?
            .unwrap_or(0.0)
            .to_radians();
        let on_plane = optional_number("--on-plane")?.unwrap_or(0.0);
        let depth = optional_number("--depth")?.unwrap_or(0.0);
        let offset_start = number("--offset-start", "--offset-start is required")?;
        let name = required("--name", "--name is required")?.to_owned();
        let new_id = match given("--new-id") {
            Some(text) => ElementId::parse(text).map_err(id_error)?,
            None => ElementId::from_uuid(crate::command_context::default_id(
                options.get("--op-id").copied(),
                "new_id/0",
                &mut fresh,
            )?),
        };
        let mut lookups = Lookups::default();
        // A hole group (`--hole-mode only`) names no fastener: its holes take --hole-diameter.
        let hole_group = opt_hole_mode(&options)? == Some(HoleMode::Only);
        let definition = match given("--fastener-digest") {
            _ if hole_group => {
                if named {
                    return Err(invalid(
                        "a hole group (--hole-mode only) names no fastener; give --hole-diameter",
                    ));
                }
                None
            }
            Some(text) => Some(fastener_by_digest(&store, &digest_option(text)?)?),
            None => Some(designated(
                &store,
                &options,
                candidates,
                true,
                &mut lookups,
            )?),
        };
        let fastener = definition
            .as_ref()
            .map(PinnedFastener::from_record)
            .transpose()?;
        let command = CreateBoltGroup {
            new_id,
            name,
            inputs: GroupInput {
                parts: parts(&options)?,
                point1_mm: point1,
                point2_mm: point2,
                plane_normal_mm: normal,
                rotation_rad: rotation,
                on_plane_mm: on_plane,
                cut_depth_mm: match given("--cut-depth") {
                    Some("auto") => None,
                    _ => optional_number("--cut-depth")?,
                },
                depth_mm: depth,
                offset_start_mm: offset_start,
                spacing: spacing(&options)?,
                row_spacings_mm: row_spacings(&options)?,
                washer_under_head: optional_flag("--washer-under-head")?,
                washer_under_nut: optional_flag("--washer-under-nut")?,
                length: Some(length_choice(&options)?),
                hole_mode: opt_hole_mode(&options)?,
                hole_clearance_mm: optional_number("--hole-clearance")?,
                hole_diameter_mm: optional_number("--hole-diameter")?,
                hole_type: hole_type(&options)?,
            }
            .bind(fastener, None),
        };
        let subject = command.new_id;
        let change = create_bolt_group(
            &store,
            &context,
            &command,
            definition.as_ref(),
            &mut NoFault,
        )?;
        return Ok(with_lookups(
            change_json(subject, context.op_id, &change),
            &lookups,
        ));
    }
    // update-bolt: the complete new inputs replace the stored ones; an absent input keeps the
    // stored value, and a stored A05 group is upgraded from its parts plus the given inputs.
    let target = element("--target", "--target is required")?;
    let groups = bolt_groups(&store)?;
    let mut current = groups.iter().find(|g| g.id == target).cloned();
    if current.is_none() {
        for record in beamcraft_commands::record::records_for_edit(&store, &context)? {
            if record.id == target {
                let group = match record.payload {
                    beamcraft_model::record::RecordPayload::EndPlate(ep) => ep.group,
                    beamcraft_model::record::RecordPayload::BasePlate(bp) => bp.anchors,
                    _ => continue,
                };
                current = groups.into_iter().find(|g| g.id == group);
                break;
            }
        }
    }
    let annotation = if current.is_none() {
        bolts(&store)?.into_iter().find(|b| b.id == target)
    } else {
        None
    };
    let repin = match given("--repin") {
        None => false,
        Some("true") => true,
        Some("false") => false,
        Some(_) => return Err(invalid("--repin is true or false")),
    };
    // A repin always names the definition it follows, a library entry or a digest of the head; a
    // library without a repin on a stored group would silently follow a changed definition,
    // which only --repin may do. The upgrade of an A05 annotation group is different: it has no
    // definition yet, so naming a fastener is the only way. A retry of an already accepted
    // operation skips the guard and reaches the adapter's replay comparison, whose verdict names
    // the real state.
    // A hole group pins nothing to repin: naming a fastener turns it into a bolt group.
    let pins = current.as_ref().is_some_and(|g| g.spec.fastener.is_some());
    if repin != named && pins && !beamcraft_commands::bolt::op_accepted(&store, &context.op_id)? {
        return Err(invalid(
            "--repin needs --designation (through the project environment or --fastener-library) or --fastener-digest",
        ));
    }
    let mut lookups = Lookups::default();
    let hole_mode = opt_hole_mode(&options)?;
    let definition = if hole_mode == Some(HoleMode::Only) {
        // `only` makes the group a hole group, which pins no definition.
        if named {
            return Err(invalid(
                "a hole group (--hole-mode only) names no fastener; give --hole-diameter",
            ));
        }
        None
    } else if let Some(text) = given("--fastener-digest") {
        Some(fastener_by_digest(&store, &digest_option(text)?)?)
    } else {
        match (&current, repin || named) {
            // A repin follows the current library entry, so it never consults the model; the
            // upgrade of an A05 annotation group is a creation and resolves the model first.
            (_, true) => Some(designated(
                &store,
                &options,
                candidates,
                !repin,
                &mut lookups,
            )?),
            (Some(group), false) => {
                // No repin: the group keeps its pinned definition, whatever the library says
                // now; a hole group stays one.
                if group.spec.fastener.is_none() && hole_mode.is_some() {
                    return Err(invalid(
                        "a hole group becomes a bolt group with --designation (through the project environment or --fastener-library) or --fastener-digest",
                    ));
                }
                pinned_fastener(&store, &group.spec)?
            }
            (None, false) => {
                return Err(invalid(
                    "upgrading an A05 annotation group needs --designation (through the project environment or --fastener-library) or --fastener-digest",
                ));
            }
        }
    };
    let fastener = definition
        .as_ref()
        .map(PinnedFastener::from_record)
        .transpose()?;
    // Each placement input is read on its own: an absent one keeps the stored value, and a
    // stored A05 group has no placement, so the upgrade must name every required one.
    let upgrade_needs = |key: &str| -> &'static str {
        match key {
            "--point1" => "upgrading an A05 annotation group needs --point1",
            "--point2" => "upgrading an A05 annotation group needs --point2",
            "--plane-normal" => "upgrading an A05 annotation group needs --plane-normal",
            "--offset-start" => "upgrading an A05 annotation group needs --offset-start",
            _ => "the value is required",
        }
    };
    let vec3_or = |key: &'static str, stored: Option<[f64; 3]>| -> Run<[f64; 3]> {
        match given(key) {
            Some(text) => vec3(text),
            None => stored.ok_or_else(|| invalid(upgrade_needs(key))),
        }
    };
    let number_or = |key: &'static str, stored: Option<f64>| -> Run<f64> {
        match given(key) {
            Some(text) => text
                .parse::<f64>()
                .map_err(|_| invalid("the value is a number")),
            None => stored.ok_or_else(|| invalid(upgrade_needs(key))),
        }
    };
    let stored = current.as_ref().map(|g| &g.spec);
    let point1 = vec3_or("--point1", stored.map(|s| s.point1_mm))?;
    let point2 = vec3_or("--point2", stored.map(|s| s.point2_mm))?;
    let normal = match given("--plane-normal") {
        Some(text) => unit_normal(text)?,
        None => stored
            .map(|s| s.plane_normal_mm)
            .ok_or_else(|| invalid("upgrading an A05 annotation group needs --plane-normal"))?,
    };
    let rotation = match given("--rotation-deg") {
        Some(text) => text
            .parse::<f64>()
            .map_err(|_| invalid("the value is a number"))?
            .to_radians(),
        // The stored radians stay; an upgrade takes the amendment's zero default.
        None => stored.map(|s| s.rotation_rad).unwrap_or(0.0),
    };
    // The position values default to the amendment's zero when absent and nothing is stored.
    let on_plane = match given("--on-plane") {
        Some(text) => text
            .parse::<f64>()
            .map_err(|_| invalid("the value is a number"))?,
        None => stored.map(|s| s.on_plane_mm).unwrap_or(0.0),
    };
    let depth = match given("--depth") {
        Some(text) => text
            .parse::<f64>()
            .map_err(|_| invalid("the value is a number"))?,
        None => stored.map(|s| s.depth_mm).unwrap_or(0.0),
    };
    let offset_start = number_or("--offset-start", stored.map(|s| s.offset_start_mm))?;
    let spacing = match given("--spacings")
        .or_else(|| given("--pitch"))
        .or_else(|| given("--offset-end"))
    {
        Some(_) => spacing(&options)?,
        None => match &current {
            Some(group) => group.spec.spacing(),
            None => {
                return Err(invalid(
                    "upgrading an A05 annotation group needs a spacing pattern",
                ));
            }
        },
    };
    let length = match given("--length-mode") {
        Some(_) => Some(length_choice(&options)?),
        None => None,
    };
    let hole_clearance_mm = optional_number("--hole-clearance")?;
    let command = UpdateBoltGroup {
        target_id: target,
        // An absent --name keeps the stored label; the given one renames the group.
        name: given("--name").map(|v| v.to_owned()),
        inputs: GroupInput {
            parts: match given("--parts") {
                Some(_) => parts(&options)?,
                None => match (&current, &annotation) {
                    (Some(group), _) => group.parts.clone(),
                    (None, Some(bolt)) => vec![bolt.main, bolt.secondary],
                    (None, None) => {
                        return Err(invalid(
                            "no bolt group of this identity is in the head revision",
                        ));
                    }
                },
            },
            point1_mm: point1,
            point2_mm: point2,
            plane_normal_mm: normal,
            rotation_rad: rotation,
            on_plane_mm: on_plane,
            cut_depth_mm: match given("--cut-depth") {
                None => stored.and_then(|s| s.cut_depth_mm),
                Some("auto") => None,
                Some(_) => optional_number("--cut-depth")?,
            },
            depth_mm: depth,
            offset_start_mm: offset_start,
            spacing,
            row_spacings_mm: row_spacings(&options)?,
            washer_under_head: optional_flag("--washer-under-head")?,
            washer_under_nut: optional_flag("--washer-under-nut")?,
            length,
            hole_mode,
            hole_clearance_mm,
            hole_diameter_mm: optional_number("--hole-diameter")?,
            hole_type: hole_type(&options)?,
        }
        .bind(fastener, stored),
    };
    let change = update_bolt_group(
        &store,
        &context,
        &command,
        definition.as_ref(),
        &mut NoFault,
    )?;
    Ok(with_lookups(
        change_json(target, context.op_id, &change),
        &lookups,
    ))
}

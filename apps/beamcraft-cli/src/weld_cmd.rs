// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Headless weld commands (A06, A15): `create-weld`, `update-weld` and `welds`. They call the engine API through
//! `beamcraft_commands::weld` and print one JSON object with the same error shape and exit codes as
//! the plate commands.

use crate::command_context::{self, CONTEXT_OPTIONS};
use crate::plate_cmd::{footprint_json, id_error, revision_json};
use beamcraft_commands::weld::{WeldChange, WeldView, create_weld, update_weld, welds};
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
use steel::engine::weld::AssemblyWork;
use steel::model::command::{
    CreateWeld, GrooveEdit, UpdateWeld, WeldAssemble, WeldContour, WeldGeometry, WeldLine,
    WeldLineEdit, WeldLocation, WeldSide, WeldSizeEdit, WeldSpec, WeldSymbol, WeldType,
};

type Run<T> = Result<T, Refusal>;

fn invalid(message: &'static str) -> Refusal {
    Refusal {
        rule_id: None,
        code: ErrorCode::InvalidArgument,
        message,
    }
}

/// Runs one weld command and returns the JSON result and the process exit code.
pub fn execute(args: &[OsString]) -> (Json, u8) {
    crate::report::report(run(args))
}

/// Parses `x,y,z;x,y,z;...` world points of a weld path.
fn path(text: &str) -> Run<Vec<[f64; 3]>> {
    let mut points = Vec::new();
    for triple in text.split(';') {
        let mut coordinates = triple.split(',');
        let mut point = [0.0; 3];
        for slot in &mut point {
            *slot = coordinates
                .next()
                .and_then(|c| c.parse::<f64>().ok())
                .ok_or_else(|| invalid("--path is X,Y,Z;X,Y,Z;... world points"))?;
        }
        if coordinates.next().is_some() {
            return Err(invalid("--path is X,Y,Z;X,Y,Z;... world points"));
        }
        points.push(point);
    }
    Ok(points)
}

/// Parses the line of a weld: `contact` or world points.
fn line(text: &str) -> Run<WeldLine> {
    match text {
        "contact" => Ok(WeldLine::Contact),
        points => path(points).map(WeldLine::Manual),
    }
}

fn weld_type(text: &str) -> Run<WeldType> {
    WeldType::parse(text).ok_or(Refusal {
        rule_id: None,
        code: ErrorCode::UnsupportedGeometry,
        message: "--type is fillet, square, v, bevel, u or j",
    })
}

fn size(text: &str) -> Run<WeldSizeEdit> {
    if text == "full" {
        return Ok(WeldSizeEdit::Full);
    }
    text.parse()
        .map(WeldSizeEdit::Mm)
        .map_err(|_| invalid("--size is a number of millimetres or full"))
}

/// The groove dimensions the options state.
fn groove(options: &BTreeMap<&str, &str>) -> Run<GrooveEdit> {
    let number = |key: &str, message: &'static str| {
        options
            .get(key)
            .map(|text| text.parse::<f64>().map_err(|_| invalid(message)))
            .transpose()
    };
    Ok(GrooveEdit {
        gap_mm: number("--gap", "--gap is a number of millimetres")?,
        root_face_mm: number("--root-face", "--root-face is a number of millimetres")?,
        angle_rad: number("--angle-rad", "--angle-rad is a number of radians")?,
        radius_mm: number("--radius", "--radius is a number of millimetres")?,
        prepare: match options.get("--prepare").copied() {
            None => None,
            Some("auto") => Some(true),
            Some("none") => Some(false),
            Some(_) => return Err(invalid("--prepare is auto or none")),
        },
    })
}

fn location(text: &str) -> Run<WeldLocation> {
    WeldLocation::parse(text).ok_or_else(|| invalid("--location is workshop or site"))
}

fn side(text: &str) -> Run<WeldSide> {
    WeldSide::parse(text).ok_or_else(|| invalid("--side is arrow, other or both"))
}

fn all_around(text: &str) -> Run<bool> {
    match text {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(invalid("--all-around is true or false")),
    }
}

fn contour(text: &str) -> Run<WeldContour> {
    WeldContour::parse(text).ok_or_else(|| invalid("--contour is none, flush, concave or convex"))
}

/// The patch `update-weld` states: an option that is not given keeps its value.
fn patch(options: &BTreeMap<&str, &str>) -> Run<UpdateWeld> {
    let given = |key: &str| options.get(key).copied();
    let target = given("--target").ok_or_else(|| invalid("--target is required"))?;
    Ok(UpdateWeld {
        target_id: ElementId::parse(target).map_err(id_error)?,
        name: given("--name").map(str::to_owned),
        weld_type: given("--type").map(weld_type).transpose()?,
        size: given("--size").map(size).transpose()?,
        groove: groove(options)?,
        location: given("--location").map(location).transpose()?,
        side: given("--side").map(side).transpose()?,
        all_around: given("--all-around").map(all_around).transpose()?,
        contour: given("--contour").map(contour).transpose()?,
        line: match given("--path") {
            None => None,
            Some("none") => Some(WeldLineEdit::Remove),
            Some(text) => Some(WeldLineEdit::Set(line(text)?)),
        },
    })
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
    let own: &[&str] = match *command {
        "create-weld" => &[
            "--store",
            "--name",
            "--new-id",
            "--main",
            "--secondary",
            "--type",
            "--size",
            "--gap",
            "--root-face",
            "--angle-rad",
            "--radius",
            "--prepare",
            "--location",
            "--side",
            "--assemble",
            "--path",
            "--all-around",
            "--contour",
        ],
        "update-weld" => &[
            "--store",
            "--target",
            "--name",
            "--type",
            "--size",
            "--gap",
            "--root-face",
            "--angle-rad",
            "--radius",
            "--prepare",
            "--location",
            "--side",
            "--path",
            "--all-around",
            "--contour",
        ],
        "welds" => &["--store", "--offset", "--limit"],
        _ => return Err(invalid("unknown command")),
    };
    if !tail.len().is_multiple_of(2) || tail.len() > 50 {
        return Err(invalid("options are KEY VALUE pairs"));
    }
    let mut options = BTreeMap::new();
    for pair in tail.as_chunks::<2>().0 {
        let [key, value] = pair;
        let allowed = own.contains(key) || (*command != "welds" && CONTEXT_OPTIONS.contains(key));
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
    if *command == "welds" {
        let weld_views = welds(&store)?;
        let weld_total = weld_views.len();
        let paged = options.contains_key("--offset") || options.contains_key("--limit");
        if !paged {
            return crate::plate_cmd::whole_listing(
                Json::object([
                    ("outcome", Json::text("welds")),
                    ("welds", views_json(&weld_views)),
                ]),
                "the whole weld listing exceeds the output budget: page it with --offset and --limit",
            );
        }
        let (offset, limit) = crate::plate_cmd::page_of(&options)?;
        let available = weld_total.saturating_sub(offset);
        return crate::plate_cmd::fit_page(available, limit, |count| {
            let next = offset.saturating_add(count);
            Ok(Json::object([
                ("outcome", Json::text("welds")),
                ("weld_count", Json::uint(weld_total as u64)),
                ("offset", Json::uint(offset as u64)),
                ("page_size", Json::uint(count as u64)),
                (
                    "next_offset",
                    if next < weld_total {
                        Json::uint(next as u64)
                    } else {
                        Json::Null
                    },
                ),
                (
                    "welds",
                    Json::Array(
                        weld_views
                            .iter()
                            .skip(offset)
                            .take(count)
                            .map(weld_entry)
                            .collect(),
                    ),
                ),
            ]))
        });
    }
    let given = |key: &str| options.get(key).copied();
    let required = |key: &str, missing: &'static str| given(key).ok_or_else(|| invalid(missing));
    let mut source = IdSource::system();
    let mut fresh = || {
        source.next_id().map_err(|_| Refusal {
            rule_id: None,
            code: ErrorCode::BackendUnavailable,
            message: "no identity could be generated",
        })
    };
    if *command == "update-weld" {
        let command = patch(&options)?;
        let context = command_context::parse(&options, &mut fresh)?;
        let change = update_weld(&store, &context, &command, &mut NoFault)?;
        return Ok(change_json(
            command.target_id,
            context.op_id,
            &change,
            ["weld_updated", "weld_updated_replayed"],
        ));
    }
    // Every weld property is authored explicitly: no option has a default except the type and the
    // groove, which starts from the usual one of its type.
    let weld_type = given("--type").map_or(Ok(WeldType::Fillet), weld_type)?;
    let weld = WeldSpec {
        weld_type,
        size_mm: match size(required("--size", "--size is required")?)? {
            WeldSizeEdit::Mm(size) => Some(size),
            WeldSizeEdit::Full => None,
        },
        groove: groove(&options)?.apply(weld_type.usual_groove())?,
        location: location(required("--location", "--location is required")?)?,
        side: side(required("--side", "--side is required")?)?,
    };
    // The assembly behaviour of the amendment: `auto` (the default) lets a workshop weld join
    // its parts into one assembly; `off` never touches assemblies.
    let assemble = match given("--assemble") {
        None | Some("auto") => WeldAssemble::Auto,
        Some("off") => WeldAssemble::Off,
        Some(_) => return Err(invalid("--assemble is auto or off")),
    };
    // The optional A15 geometry: a line switches the solid and its symbol data on; the symbol
    // options alone have no supported meaning.
    let geometry = match given("--path") {
        Some(text) => Some(WeldGeometry {
            line: line(text)?,
            symbol: WeldSymbol {
                all_around: given("--all-around").map_or(Ok(false), all_around)?,
                contour: given("--contour").map_or(Ok(WeldContour::None), contour)?,
            },
        }),
        None => {
            if options.contains_key("--all-around") || options.contains_key("--contour") {
                return Err(invalid("--all-around and --contour need --path"));
            }
            None
        }
    };
    let element = |key: &str, missing: &'static str| -> Run<ElementId> {
        ElementId::parse(required(key, missing)?).map_err(id_error)
    };
    let (main_id, secondary_id) = (
        element("--main", "--main is required")?,
        element("--secondary", "--secondary is required")?,
    );
    let name = required("--name", "--name is required")?.to_owned();
    let context = command_context::parse(&options, &mut fresh)?;
    let new_id = match given("--new-id") {
        Some(text) => ElementId::parse(text).map_err(id_error)?,
        None => ElementId::from_uuid(crate::command_context::default_id(
            options.get("--op-id").copied(),
            "new_id/0",
            &mut fresh,
        )?),
    };
    let command = CreateWeld {
        new_id,
        name,
        main_id,
        secondary_id,
        weld,
        geometry,
        assemble,
    };
    let change = create_weld(&store, &context, &command, &mut NoFault)?;
    Ok(change_json(
        new_id,
        context.op_id,
        &change,
        ["weld_created", "weld_created_replayed"],
    ))
}

fn views_json(views: &[WeldView]) -> Json {
    Json::Array(views.iter().map(weld_entry).collect())
}

fn number_json(value: f64) -> Json {
    Json::text(value.to_string())
}

fn weld_entry(v: &WeldView) -> Json {
    let mut fields = vec![
        ("id", Json::text(v.id.to_string())),
        ("name", Json::text(v.name.clone())),
        ("main", Json::text(v.main.to_string())),
        ("secondary", Json::text(v.secondary.to_string())),
        ("type", Json::text(v.spec.weld_type.as_token())),
        ("size_mm", v.spec.size_mm.map_or(Json::Null, number_json)),
        (
            "penetration",
            v.spec.full_penetration().map_or(Json::Null, |full| {
                Json::text(if full { "full" } else { "partial" })
            }),
        ),
        (
            "groove",
            v.spec.groove.map_or(Json::Null, |groove| {
                Json::object([
                    ("gap_mm", number_json(groove.gap_mm)),
                    ("root_face_mm", number_json(groove.root_face_mm)),
                    ("angle_rad", number_json(groove.angle_rad)),
                    ("radius_mm", number_json(groove.radius_mm)),
                    (
                        "preparation",
                        Json::text(if groove.prepare { "auto" } else { "none" }),
                    ),
                ])
            }),
        ),
        (
            "cut_parts",
            Json::Array(
                v.cut_parts
                    .iter()
                    .map(|id| Json::text(id.to_string()))
                    .collect(),
            ),
        ),
        ("uncut", Json::Bool(v.uncut())),
        ("location", Json::text(v.spec.location.as_token())),
        ("side", Json::text(v.spec.side.as_token())),
    ];
    match &v.line {
        None => fields.push(("path_source", Json::Null)),
        Some(line) => {
            let symbol = &line.geometry.symbol;
            let point =
                |p: &[f64; 3]| Json::Array(p.iter().map(|c| Json::text(c.to_string())).collect());
            let runs = line
                .runs
                .iter()
                .map(|run| Json::Array(run.points_mm.iter().map(point).collect()))
                .collect();
            // The penetration of a groove weld on each segment, run by run.
            let depths = line
                .runs
                .iter()
                .map(|run| {
                    Json::Array(
                        run.grooves
                            .iter()
                            .map(|groove| number_json(groove.depth_mm))
                            .collect(),
                    )
                })
                .collect();
            fields.extend([
                ("path_source", Json::text(line.geometry.line.as_token())),
                ("runs_mm", Json::Array(runs)),
                ("depths_mm", Json::Array(depths)),
                ("all_around", Json::Bool(symbol.all_around)),
                ("contour", Json::text(symbol.contour.as_token())),
                ("length_mm", Json::text(line.length_mm.to_string())),
                ("volume_mm3", Json::text(line.volume_mm3.to_string())),
            ]);
        }
    }
    Json::Object(
        fields
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
    )
}

fn change_json(
    subject: ElementId,
    op_id: OpId,
    change: &WeldChange,
    [committed, replayed]: [&'static str; 2],
) -> Json {
    let outcome = if change.replayed { replayed } else { committed };
    // The assembly work the amendment performed: the created assembly with its name, or the
    // existing assembly the secondary part joined.
    let assembly = match &change.assembly {
        None => Json::Null,
        Some(AssemblyWork::Create { assembly_id, name }) => Json::object([
            ("role", Json::text("created")),
            ("id", Json::text(assembly_id.to_string())),
            ("name", Json::text(name.clone())),
        ]),
        Some(AssemblyWork::Join { assembly_id }) => Json::object([
            ("role", Json::text("joined")),
            ("id", Json::text(assembly_id.to_string())),
        ]),
    };
    Json::object([
        ("outcome", Json::text(outcome)),
        ("op_id", Json::text(op_id.to_string())),
        ("element_id", Json::text(subject.to_string())),
        ("assembly", assembly),
        (
            "changed_layers",
            Json::Array(change.changed_layers.iter().map(Json::text).collect()),
        ),
        ("welds", views_json(&change.welds)),
        ("revision", revision_json(&change.revision)),
        ("footprint", footprint_json(change.footprint.as_ref())),
    ])
}

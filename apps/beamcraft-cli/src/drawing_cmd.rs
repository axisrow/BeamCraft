// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Read-only D02 drawing preview over one strictly inspected committed source revision.

use crate::plate_cmd::num;
use beamcraft_commands::drawing::document::{DocumentRevision, DocumentStore};
use beamcraft_commands::drawing::operations::{
    DocumentContext, DocumentEdit, Format, capture_drawing, edit_drawing, inspect_drawing,
    published_drawings, resolve_published,
};
use beamcraft_commands::plate::inspect_revision;
use beamcraft_engine::drawing::projection::{
    self, BodyProjection, DimensionProjection, Projection,
};
use beamcraft_engine::drawing::{
    CutSide, DEFAULT_SCALE_DENOMINATOR, DetailSpec, DimensionSpec, DraftingGeometry, DraftingSpec,
    Drawing, DrawingFont, DrawingSpec, LayerSpec, LineType, MAX_SUBJECTS, Plane, SectionSpec,
    SheetFrame, SheetSpec, SourceModelPin, TitleBlock, ViewSpec, print,
};
use beamcraft_engine::query::feature::FeatureId;
use beamcraft_host::revision::{ExpectedBase, RevisionStore};
use beamcraft_host::storage::BlobStore;
use beamcraft_json::Json;
use beamcraft_model::digest::ContentDigest;
use beamcraft_model::error::ErrorCode;
use beamcraft_model::id::{
    ActorId, DimensionId, DocumentVersionId, DraftingEntityId, DrawingId, DrawingViewId, ElementId,
    OpId, ProjectId, RevisionId, Uuid7,
};
use beamcraft_model::sheet::{DEFAULT_FRAME_INSET_MM, Sheet};
use session::Refusal;
use session::settings::{Settings, default_dir};
use std::io::Write;
use std::{collections::BTreeMap, collections::BTreeSet, ffi::OsString};

type Run<T> = Result<T, Refusal>;

fn invalid(message: &'static str) -> Refusal {
    Refusal {
        rule_id: None,
        code: ErrorCode::InvalidArgument,
        message,
    }
}

/// Resolves the drawing font of an export or a print: an explicit `--font` wins; otherwise
/// the settings' choice (the bundled Liberation Sans by default) is read from
/// `--config-dir` or the user's configuration directory, exactly as `create-project` reads
/// its settings. An export that names its font never reads the settings, so a damaged
/// settings file cannot block it.
fn drawing_font(options: &BTreeMap<&str, &str>) -> Run<DrawingFont> {
    match options.get("--font").copied() {
        Some(text) => {
            DrawingFont::parse(text).map_err(|_| invalid("--font must be liberation or arial"))
        }
        None => {
            let dir = options
                .get("--config-dir")
                .map(|dir| std::path::PathBuf::from(*dir))
                .or_else(default_dir);
            let path = dir.as_deref().ok_or_else(|| {
                Refusal::new(
                    ErrorCode::NotFound,
                    "no configuration directory is known; name one with --config-dir",
                )
            })?;
            let settings =
                Settings::load(path).map_err(|error| Refusal::new(error.code, error.message))?;
            Ok(settings.drawing_font)
        }
    }
}

/// Runs the headless adapter; successful unresolved geometry is explicit in the JSON result.
pub fn execute(args: &[OsString]) -> (Json, u8) {
    match run(args) {
        Ok(value) => (value, 0),
        Err(e) => (
            Json::object([
                ("outcome", Json::text("rejected")),
                ("code", Json::text(e.code.as_str())),
                ("message", Json::text(e.message)),
                ("observed_context", Json::Null),
                (
                    "diagnostics",
                    Json::Array(crate::plate_cmd::domain_diagnostics(&e)),
                ),
            ]),
            if e.code == ErrorCode::BackendUnavailable {
                3
            } else {
                2
            },
        ),
    }
}

fn point([x, y]: [f64; 2]) -> Run<Json> {
    Ok(Json::Array(vec![num(x)?, num(y)?]))
}
fn segment([a, b]: [[f64; 2]; 2]) -> Run<Json> {
    Ok(Json::Array(vec![point(a)?, point(b)?]))
}

/// Parses one exactly-two-component paper origin.
fn parse_origin(text: &str) -> Run<[f64; 2]> {
    let mut parts = text.split(',');
    let mut next = || {
        parts
            .next()
            .ok_or_else(|| invalid("origin requires X,Y"))?
            .parse::<f64>()
            .map_err(|_| invalid("invalid origin number"))
    };
    let value = [next()?, next()?];
    if parts.next().is_some() {
        return Err(invalid("origin requires exactly X,Y"));
    }
    Ok(value)
}

fn geometry_json(result: Projection) -> Run<(Json, Json)> {
    let body = match result.body {
        BodyProjection::Unresolved(reason) => Json::object([
            ("state", Json::text("unresolved")),
            ("reason", Json::text(reason.as_str())),
            ("edges", Json::Array(vec![])),
        ]),
        BodyProjection::Resolved(edges) => Json::object([
            ("state", Json::text("resolved")),
            ("reason", Json::Null),
            (
                "edges",
                Json::Array(
                    edges
                        .into_iter()
                        .map(|edge| {
                            Ok(Json::object([
                                ("feature_id", Json::text(edge.feature.to_string())),
                                ("paper_mm", segment(edge.paper_mm)?),
                            ]))
                        })
                        .collect::<Run<_>>()?,
                ),
            ),
        ]),
    };
    let dimension = match result.dimension {
        DimensionProjection::Unresolved(reason) => Json::object([
            ("state", Json::text("unresolved")),
            ("reason", Json::text(reason.as_str())),
            ("projected_length_mm", Json::Null),
            ("label_mm", Json::Null),
            ("anchors_paper_mm", Json::Null),
            ("line_paper_mm", Json::Null),
        ]),
        DimensionProjection::Resolved(d) => Json::object([
            ("state", Json::text("resolved")),
            ("reason", Json::Null),
            ("projected_length_mm", num(d.projected_length_mm)?),
            ("label_mm", Json::text(d.label_mm)),
            ("anchors_paper_mm", segment(d.anchors_paper_mm)?),
            ("line_paper_mm", segment(d.line_paper_mm)?),
        ]),
    };
    Ok((body, dimension))
}

/// Single-value options plus the repeatable `--drafting`, `--layer`, `--placed-view`,
/// `--placed-section`, `--placed-detail` and `--subject` values, in caller order.
struct DocumentOptions<'a> {
    options: BTreeMap<&'a str, &'a str>,
    drafting: Vec<&'a str>,
    layers: Vec<&'a str>,
    views: Vec<&'a str>,
    sections: Vec<&'a str>,
    details: Vec<&'a str>,
    subjects: Vec<&'a str>,
}

fn document_options(args: &[OsString]) -> Run<DocumentOptions<'_>> {
    if args.len() > 159 {
        return Err(invalid("too many drawing document options"));
    }
    let args = args
        .iter()
        .skip(1)
        .map(|arg| {
            arg.to_str()
                .filter(|text| text.len() <= 4096)
                .ok_or_else(|| invalid("argument must be bounded UTF-8"))
        })
        .collect::<Run<Vec<_>>>()?;
    if !args.len().is_multiple_of(2) {
        return Err(invalid("options must be KEY VALUE pairs"));
    }
    let mut options = BTreeMap::new();
    let mut drafting = Vec::new();
    let mut layers = Vec::new();
    let mut views = Vec::new();
    let mut sections = Vec::new();
    let mut details = Vec::new();
    let mut subjects = Vec::new();
    for [key, value] in args.as_chunks::<2>().0 {
        match *key {
            "--drafting" => drafting.push(*value),
            "--layer" => layers.push(*value),
            "--placed-view" => views.push(*value),
            "--placed-section" => sections.push(*value),
            "--placed-detail" => details.push(*value),
            "--subject" => subjects.push(*value),
            _ if matches!(
                *key,
                "--store"
                    | "--document-dir"
                    | "--expected-head"
                    | "--id"
                    | "--drawing-id"
                    | "--view-id"
                    | "--dimension-id"
                    | "--anchor-a"
                    | "--anchor-b"
                    | "--name"
                    | "--view-title"
                    | "--views-file"
                    | "--view"
                    | "--plane"
                    | "--scale"
                    | "--origin"
                    | "--offset"
                    | "--decimals"
                    | "--sheet-size"
                    | "--sheet-frame"
                    | "--sheet-project"
                    | "--sheet-author"
                    | "--sheet-remove"
                    | "--op-id"
                    | "--revision-id"
                    | "--actor-id"
                    | "--version-id"
                    | "--model-store"
                    | "--out"
                    | "--format"
                    | "--sheet"
                    | "--printer"
                    | "--dry-run"
                    | "--font"
                    | "--config-dir"
            ) && options.insert(*key, *value).is_none() => {}
            _ => return Err(invalid("unknown or repeated drawing document option")),
        }
    }
    Ok(DocumentOptions {
        options,
        drafting,
        layers,
        views,
        sections,
        details,
        subjects,
    })
}

/// Parses repeatable `--drafting UUID:kind:x,y:layer:linetype[:payload]` values into drawn
/// objects. The layer and stroke segments are required; the sixth segment is the string payload
/// (`text`, `pattern` or `symbol`) the kind requires. Engine admission still owns every bound;
/// this only builds the typed values.
fn drafting_specs(values: &[&str]) -> Run<Vec<DraftingSpec>> {
    values
        .iter()
        .map(|value| {
            // The first five segments never contain a colon, so the split is exact even for a
            // text payload holding colons: the payload is the whole remainder.
            let mut parts = value.splitn(6, ':');
            let id = parts.next().ok_or_else(|| {
                invalid("drafting spec requires UUID:kind:x,y:layer:linetype[:payload]")
            })?;
            let kind = parts.next().ok_or_else(|| {
                invalid("drafting spec requires UUID:kind:x,y:layer:linetype[:payload]")
            })?;
            let coords = parts.next().ok_or_else(|| {
                invalid("drafting spec requires UUID:kind:x,y:layer:linetype[:payload]")
            })?;
            let layer = parts.next().ok_or_else(|| {
                invalid("drafting spec requires UUID:kind:x,y:layer:linetype[:payload]")
            })?;
            let line_type = parts.next().ok_or_else(|| {
                invalid("drafting spec requires UUID:kind:x,y:layer:linetype[:payload]")
            })?;
            let payload = parts.next();
            let id = DraftingEntityId::parse(id)
                .map_err(|_| invalid("drafting identity must be a full canonical UUIDv7"))?;
            let layer = DraftingEntityId::parse(layer)
                .map_err(|_| invalid("drafting layer must be a full canonical UUIDv7"))?;
            let line_type = LineType::parse(line_type).ok_or_else(|| {
                invalid("drafting line type must be continuous, dashed, dotted or dashdot")
            })?;
            let coords = coords
                .split(',')
                .map(|number| {
                    number
                        .parse::<f64>()
                        .map_err(|_| invalid("invalid drafting coordinate"))
                })
                .collect::<Run<Vec<f64>>>()?;
            let geometry =
                DraftingGeometry::from_parts(kind, &coords, payload).ok_or_else(|| {
                    invalid(
                        "drafting kind must be line, polyline, arc, circle, rectangle, text, \
                         hatch, symbol or free_dimension with matching coordinates and payload",
                    )
                })?;
            Ok(DraftingSpec {
                id,
                geometry,
                layer,
                line_type,
            })
        })
        .collect()
}

/// Parses repeatable `--layer UUID:name:visible` values into document layers, where the visible
/// flag is `on` or `off`. Engine admission still owns every bound; this only builds the values.
fn layer_specs(values: &[&str]) -> Run<Vec<LayerSpec>> {
    values
        .iter()
        .map(|value| {
            let mut parts = value.splitn(3, ':');
            let id = parts
                .next()
                .ok_or_else(|| invalid("layer requires UUID:name:on|off"))?;
            let name = parts
                .next()
                .ok_or_else(|| invalid("layer requires UUID:name:on|off"))?;
            let visible = parts
                .next()
                .ok_or_else(|| invalid("layer requires UUID:name:on|off"))?;
            Ok(LayerSpec {
                id: DraftingEntityId::parse(id)
                    .map_err(|_| invalid("layer identity must be a full canonical UUIDv7"))?,
                name: name.to_owned(),
                visible: match visible {
                    "on" => true,
                    "off" => false,
                    _ => return Err(invalid("layer visibility must be on or off")),
                },
            })
        })
        .collect()
}

/// Parses repeatable `--placed-view UUID:plane:scale:x,y[:title]` values into placed views;
/// the title is the whole remainder, so it may contain colons, and an empty segment is the
/// unannotated default. Engine admission still owns every bound; this only builds the values.
fn placed_view_specs(values: &[&str]) -> Run<Vec<ViewSpec>> {
    values
        .iter()
        .map(|value| {
            let mut parts = value.splitn(5, ':');
            let id = parts
                .next()
                .ok_or_else(|| invalid("placed view requires UUID:plane:scale:x,y[:title]"))?;
            let plane = parts
                .next()
                .ok_or_else(|| invalid("placed view requires UUID:plane:scale:x,y[:title]"))?;
            let scale = parts
                .next()
                .ok_or_else(|| invalid("placed view requires UUID:plane:scale:x,y[:title]"))?;
            let origin = parts
                .next()
                .ok_or_else(|| invalid("placed view requires UUID:plane:scale:x,y[:title]"))?;
            Ok(ViewSpec {
                id: DrawingViewId::parse(id)
                    .map_err(|_| invalid("placed view identity must be a full canonical UUIDv7"))?,
                plane: Plane::parse(plane)
                    .ok_or_else(|| invalid("placed view plane must be front, top or right"))?,
                scale_denominator: scale
                    .parse::<f64>()
                    .map_err(|_| invalid("invalid placed view scale"))?,
                paper_origin_mm: parse_origin(origin)?,
                title: optional_title(parts.next())?,
            })
        })
        .collect()
}

/// The optional title segment of one placed-view spec: absent or empty is the unannotated
/// default; anything else passes through engine admission.
fn optional_title(segment: Option<&str>) -> Run<Option<String>> {
    match segment {
        None => Ok(None),
        Some("") => Ok(None),
        Some(title) => Ok(Some(title.to_owned())),
    }
}

/// Parses repeatable `--placed-section UUID:plane:cut:side:scale:x,y[:title]` values into
/// section views; the title is the whole remainder and an empty segment is the unannotated
/// default. Engine admission still owns every bound; this only builds the typed values.
fn placed_section_specs(values: &[&str]) -> Run<Vec<SectionSpec>> {
    values
        .iter()
        .map(|value| {
            let mut parts = value.splitn(7, ':');
            let fail = || invalid("placed section requires UUID:plane:cut:side:scale:x,y[:title]");
            let id = parts.next().ok_or_else(fail)?;
            let plane = parts.next().ok_or_else(fail)?;
            let cut = parts.next().ok_or_else(fail)?;
            let side = parts.next().ok_or_else(fail)?;
            let scale = parts.next().ok_or_else(fail)?;
            let origin = parts.next().ok_or_else(fail)?;
            Ok(SectionSpec {
                id: DrawingViewId::parse(id).map_err(|_| {
                    invalid("placed section identity must be a full canonical UUIDv7")
                })?,
                plane: Plane::parse(plane)
                    .ok_or_else(|| invalid("placed section plane must be front, top or right"))?,
                cut_mm: cut
                    .parse::<f64>()
                    .map_err(|_| invalid("invalid placed section cut"))?,
                side: CutSide::parse(side)
                    .ok_or_else(|| invalid("placed section side must be positive or negative"))?,
                scale_denominator: scale
                    .parse::<f64>()
                    .map_err(|_| invalid("invalid placed section scale"))?,
                paper_origin_mm: parse_origin(origin)?,
                title: optional_title(parts.next())?,
            })
        })
        .collect()
}

/// Parses repeatable `--placed-detail UUID:parent:x,y:radius:scale:x,y[:title]` values into
/// detail views, where center is `x,y` in the parent's paper millimetres and the title is
/// the whole remainder. Engine admission still owns every bound; this only builds values.
fn placed_detail_specs(values: &[&str]) -> Run<Vec<DetailSpec>> {
    values
        .iter()
        .map(|value| {
            let mut parts = value.splitn(7, ':');
            let fail =
                || invalid("placed detail requires UUID:parent:x,y:radius:scale:x,y[:title]");
            let id = parts.next().ok_or_else(fail)?;
            let parent = parts.next().ok_or_else(fail)?;
            let center = parts.next().ok_or_else(fail)?;
            let radius = parts.next().ok_or_else(fail)?;
            let scale = parts.next().ok_or_else(fail)?;
            let origin = parts.next().ok_or_else(fail)?;
            Ok(DetailSpec {
                id: DrawingViewId::parse(id).map_err(|_| {
                    invalid("placed detail identity must be a full canonical UUIDv7")
                })?,
                parent: DrawingViewId::parse(parent)
                    .map_err(|_| invalid("placed detail parent must be a full canonical UUIDv7"))?,
                center_paper_mm: parse_origin(center)?,
                radius_mm: radius
                    .parse::<f64>()
                    .map_err(|_| invalid("invalid placed detail radius"))?,
                scale_denominator: scale
                    .parse::<f64>()
                    .map_err(|_| invalid("invalid placed detail scale"))?,
                paper_origin_mm: parse_origin(origin)?,
                title: optional_title(parts.next())?,
            })
        })
        .collect()
}
/// Builds the sheet intent from `--sheet-size` and its companion options. A `--sheet-size`
/// requires the project and author fields; every bound is re-checked by engine admission.
fn document_sheet(options: &BTreeMap<&str, &str>) -> Run<Option<SheetSpec>> {
    let Some(size) = options.get("--sheet-size") else {
        return Ok(None);
    };
    let required = |key: &str| {
        options
            .get(key)
            .copied()
            .ok_or_else(|| invalid("required drawing option is missing"))
    };
    let size = Sheet::parse(size).ok_or_else(|| invalid("sheet must be a4, a3, a2, a1 or a0"))?;
    let inset = options
        .get("--sheet-frame")
        .map_or(Ok(DEFAULT_FRAME_INSET_MM), |value| {
            value
                .parse::<f64>()
                .map_err(|_| invalid("invalid sheet frame inset"))
        })?;
    Ok(Some(SheetSpec {
        size,
        frame: SheetFrame { inset_mm: inset },
        title: TitleBlock {
            project: required("--sheet-project")?.to_owned(),
            author: required("--sheet-author")?.to_owned(),
        },
    }))
}

/// Parses repeatable `--subject UUID` values into the document's assembly subjects. A
/// malformed identity is an `INVALID_ID` refusal at the CLI parse; existence and kind (a
/// member or a plate draws) are the resolution-time contract, and every bound is
/// re-checked by engine admission.
fn subject_ids(values: &[&str]) -> Run<Vec<ElementId>> {
    values
        .iter()
        .map(|value| {
            ElementId::parse(value).map_err(|_| Refusal {
                rule_id: None,
                code: ErrorCode::InvalidId,
                message: "subject identities must be full canonical UUIDv7",
            })
        })
        .collect()
}

/// Resolves the drawing's subject set from a model view's filter (fork issue 825, epic 899
/// item 1). The named view of the views session file admits what the drawn scene shows: kinds
/// it hides are out, the first override whose filter matches an element decides visibility,
/// and an element no override matches stays visible. Every override's filter is evaluated over
/// the store head through the shared filter path — `filter_rule`, `decode_rule`, `Dataset` —
/// so there is no second evaluation to keep in step. The primary member must be admitted, the
/// admitted rest must fit the subject cap, and the dataset's manifest digest rides along so
/// the caller can refuse when the capture pins another head than the filter read.
fn view_subjects(
    model_store: &str,
    views_file: &str,
    view_selector: &str,
    primary: &str,
) -> Run<(Vec<ElementId>, Option<ContentDigest>)> {
    let primary = ElementId::parse(primary).map_err(|_| Refusal {
        rule_id: None,
        code: ErrorCode::InvalidId,
        message: "the primary member identity must be a full canonical UUIDv7",
    })?;
    let book = crate::views_cmd::load(views_file, false)?;
    let view = book.find(view_selector).ok_or_else(|| {
        Refusal::new(
            ErrorCode::NotFound,
            "no model view of the views file carries that name or identity",
        )
    })?;
    let blobs = BlobStore::new(model_store).map_err(|e| Refusal {
        rule_id: None,
        code: e.code(),
        message: "store root is not usable",
    })?;
    let store = RevisionStore::new(blobs);
    let model = beamcraft_commands::filters::read(&store)?;
    let mut matched = BTreeMap::new();
    for override_rule in &view.overrides {
        let filter = book.filter(&override_rule.filter).ok_or_else(|| {
            Refusal::new(
                ErrorCode::NotFound,
                "an override names a filter the views file does not have",
            )
        })?;
        if matched.contains_key(&filter.name) {
            continue;
        }
        let json = beamcraft_host::views::filter_rule(filter);
        let rule = beamcraft_commands::filters::decode_rule(&json, &model.schema)?;
        let ids = beamcraft_commands::filters::query(&model, &rule)?;
        matched.insert(
            filter.name.clone(),
            ids.into_iter().collect::<BTreeSet<_>>(),
        );
    }
    let admitted = beamcraft_engine::views::admitted_by(view, &book, &model.dataset, &matched)
        .map_err(Refusal::from)?;
    if admitted.is_empty() {
        return Err(Refusal::new(
            ErrorCode::NotFound,
            "the view admits no element the model carries",
        ));
    }
    if !admitted.contains(&primary) {
        return Err(Refusal::new(
            ErrorCode::InvalidArgument,
            "the primary member is not admitted by the view",
        ));
    }
    let subjects: Vec<ElementId> = admitted.into_iter().filter(|id| *id != primary).collect();
    if subjects.len() > MAX_SUBJECTS {
        return Err(Refusal::new(
            ErrorCode::LimitExceeded,
            "the view admits more members than a drawing carries beside its primary member",
        ));
    }
    Ok((subjects, model.manifest))
}

fn document_drawing(
    options: &BTreeMap<&str, &str>,
    subjects: Vec<ElementId>,
    source: SourceModelPin,
) -> Run<Drawing> {
    let required = |key| {
        options
            .get(key)
            .copied()
            .ok_or_else(|| invalid("required drawing option is missing"))
    };
    let id_error = |_| Refusal {
        rule_id: None,
        code: ErrorCode::InvalidId,
        message: "drawing and member identities must be full canonical UUIDv7",
    };
    let id = DrawingId::parse(required("--drawing-id")?).map_err(id_error)?;
    let view_id = DrawingViewId::parse(required("--view-id")?).map_err(id_error)?;
    let dimension_id = DimensionId::parse(required("--dimension-id")?).map_err(id_error)?;
    let member = ElementId::parse(required("--id")?).map_err(id_error)?;
    let anchor = |key| {
        FeatureId::parse(required(key)?).map_err(|error| Refusal {
            rule_id: None,
            code: error.f04_code(),
            message: "anchor must be a full semantic FeatureId, never an index",
        })
    };
    let number = |key, default| {
        options.get(key).map_or(Ok(default), |value| {
            value
                .parse::<f64>()
                .map_err(|_| invalid("invalid drawing number"))
        })
    };
    let origin = options
        .get("--origin")
        .map_or(Ok([0.0, 0.0]), |text| parse_origin(text))?;
    Drawing::admit(DrawingSpec {
        id,
        name: options
            .get("--name")
            .copied()
            .unwrap_or("Member drawing")
            .to_owned(),
        source,
        member,
        subjects,
        view: ViewSpec {
            id: view_id,
            plane: Plane::parse(options.get("--plane").copied().unwrap_or("front"))
                .ok_or_else(|| invalid("plane must be front, top or right"))?,
            scale_denominator: number("--scale", DEFAULT_SCALE_DENOMINATOR)?,
            paper_origin_mm: origin,
            title: options.get("--view-title").map(|title| (*title).to_owned()),
        },
        dimension: DimensionSpec {
            id: dimension_id,
            anchors: [anchor("--anchor-a")?, anchor("--anchor-b")?],
            paper_offset_mm: number("--offset", 10.0)?,
            decimal_places: options.get("--decimals").map_or(Ok(0), |value| {
                value
                    .parse::<u8>()
                    .map_err(|_| invalid("invalid decimal count"))
            })?,
        },
        drafting: Vec::new(),
        views: Vec::new(),
        sections: Vec::new(),
        details: Vec::new(),
        sheet: document_sheet(options)?,
        layers: Vec::new(),
    })
    .map_err(Into::into)
}

/// One view's optional title as inspect JSON: a string or null.
fn title_json(title: &Option<String>) -> Json {
    match title {
        Some(title) => Json::text(title.clone()),
        None => Json::Null,
    }
}

fn document_json(revision: &DocumentRevision) -> Run<Json> {
    Ok(Json::object([
        (
            "revision_id",
            Json::text(revision.info.revision().to_string()),
        ),
        ("sequence", Json::text(revision.info.sequence().to_string())),
        (
            "drawing_id",
            Json::text(revision.drawing.spec().id.to_string()),
        ),
        ("name", Json::text(revision.drawing.spec().name.clone())),
        (
            "subjects",
            Json::Array(
                revision
                    .drawing
                    .spec()
                    .subjects
                    .iter()
                    .map(|subject| Json::text(subject.to_string()))
                    .collect(),
            ),
        ),
        (
            "view",
            Json::object([
                (
                    "id",
                    Json::text(revision.drawing.spec().view.id.to_string()),
                ),
                (
                    "plane",
                    Json::text(revision.drawing.spec().view.plane.as_str()),
                ),
                (
                    "scale_denominator",
                    num(revision.drawing.spec().view.scale_denominator)?,
                ),
                (
                    "paper_origin_mm",
                    point(revision.drawing.spec().view.paper_origin_mm)?,
                ),
                ("title", title_json(&revision.drawing.spec().view.title)),
            ]),
        ),
        (
            "sheet",
            match revision.drawing.sheet() {
                None => Json::Null,
                Some(sheet) => Json::object([
                    ("size", Json::text(sheet.size.as_str())),
                    ("frame_inset_mm", num(sheet.frame.inset_mm)?),
                    ("project", Json::text(sheet.title.project.clone())),
                    ("author", Json::text(sheet.title.author.clone())),
                ]),
            },
        ),
        ("state", Json::text(revision.state.as_str())),
        (
            "version_id",
            revision
                .version
                .map_or(Json::Null, |id| Json::text(id.to_string())),
        ),
        (
            "latest_published_version_id",
            revision
                .latest_published
                .map_or(Json::Null, |id| Json::text(id.to_string())),
        ),
        (
            "source_revision_id",
            Json::text(revision.source.pin().revision.to_string()),
        ),
        (
            "source_manifest",
            Json::text(revision.source.pin().manifest.to_string()),
        ),
        ("request_digest", Json::text(revision.request.to_string())),
        (
            "placed_views",
            Json::Array(
                revision
                    .drawing
                    .views()
                    .iter()
                    .map(|view| {
                        Ok(Json::object([
                            ("id", Json::text(view.id.to_string())),
                            ("plane", Json::text(view.plane.as_str())),
                            ("scale_denominator", num(view.scale_denominator)?),
                            ("paper_origin_mm", point(view.paper_origin_mm)?),
                            ("title", title_json(&view.title)),
                        ]))
                    })
                    .collect::<Run<Vec<_>>>()?,
            ),
        ),
        (
            "placed_sections",
            Json::Array(
                revision
                    .drawing
                    .sections()
                    .iter()
                    .map(|section| {
                        Ok(Json::object([
                            ("id", Json::text(section.id.to_string())),
                            ("plane", Json::text(section.plane.as_str())),
                            ("cut_mm", num(section.cut_mm)?),
                            ("side", Json::text(section.side.as_str())),
                            ("scale_denominator", num(section.scale_denominator)?),
                            ("paper_origin_mm", point(section.paper_origin_mm)?),
                            ("title", title_json(&section.title)),
                        ]))
                    })
                    .collect::<Run<Vec<_>>>()?,
            ),
        ),
        (
            "placed_details",
            Json::Array(
                revision
                    .drawing
                    .details()
                    .iter()
                    .map(|detail| {
                        Ok(Json::object([
                            ("id", Json::text(detail.id.to_string())),
                            ("parent", Json::text(detail.parent.to_string())),
                            ("center_paper_mm", point(detail.center_paper_mm)?),
                            ("radius_mm", num(detail.radius_mm)?),
                            ("scale_denominator", num(detail.scale_denominator)?),
                            ("paper_origin_mm", point(detail.paper_origin_mm)?),
                            ("title", title_json(&detail.title)),
                        ]))
                    })
                    .collect::<Run<Vec<_>>>()?,
            ),
        ),
        (
            "layers",
            Json::Array(
                revision
                    .drawing
                    .layers()
                    .iter()
                    .map(|layer| {
                        Ok(Json::object([
                            ("id", Json::text(layer.id.to_string())),
                            ("name", Json::text(&layer.name)),
                            ("visible", Json::Bool(layer.visible)),
                        ]))
                    })
                    .collect::<Run<Vec<_>>>()?,
            ),
        ),
        // The paper-visible subset of the drawn objects: hiding a layer changes this list and
        // never the stored document.
        (
            "visible_drafting",
            Json::Array(
                revision
                    .drawing
                    .visible_drafting()
                    .map(|entity| Json::text(entity.id.to_string()))
                    .collect(),
            ),
        ),
        (
            "drafting",
            Json::Array(
                revision
                    .drawing
                    .drafting()
                    .iter()
                    .map(|entity| {
                        let geometry_mm = Json::Array(
                            entity
                                .geometry
                                .clone()
                                .coordinates()
                                .iter()
                                .map(|value| num(*value))
                                .collect::<Run<Vec<_>>>()?,
                        );
                        let mut fields = vec![
                            ("id", Json::text(entity.id.to_string())),
                            ("kind", Json::text(entity.geometry.kind())),
                            ("layer", Json::text(entity.layer.to_string())),
                            ("line_type", Json::text(entity.line_type.as_str())),
                            ("geometry_mm", geometry_mm),
                        ];
                        if let Some((name, value)) = entity.geometry.string_payload() {
                            let name = name.strip_prefix("drawing:").unwrap_or(name);
                            fields.push((name, Json::text(value)));
                        }
                        Ok(Json::Object(
                            fields
                                .into_iter()
                                .map(|(key, value)| (key.into(), value))
                                .collect(),
                        ))
                    })
                    .collect::<Run<Vec<_>>>()?,
            ),
        ),
    ]))
}

fn requested_sheet(options: &BTreeMap<&str, &str>) -> Run<Option<Sheet>> {
    options
        .get("--sheet")
        .map(|token| {
            Sheet::parse(token).ok_or_else(|| invalid("sheet must be a4, a3, a2, a1 or a0"))
        })
        .transpose()
}

fn run_document(args: &[OsString]) -> Run<Json> {
    let command = args
        .first()
        .and_then(|value| value.to_str())
        .ok_or_else(|| invalid("drawing command is missing"))?;
    let parsed = document_options(args)?;
    let options = &parsed.options;
    let required = |key| {
        options
            .get(key)
            .copied()
            .ok_or_else(|| invalid("required drawing document option is missing"))
    };
    match command {
        "create-drawing" | "refresh-drawing" => {
            let model_path = required("--store")?;
            let document_path = required("--document-dir")?;
            let op = OpId::parse(required("--op-id")?)
                .map_err(|_| invalid("operation id must be UUIDv7"))?;
            let revision = Uuid7::parse(required("--revision-id")?)
                .map_err(|_| invalid("revision id must be UUIDv7"))?;
            let actor = ActorId::parse(required("--actor-id")?)
                .map_err(|_| invalid("actor id must be UUIDv7"))?;
            let expected = if command == "create-drawing" {
                ExpectedBase::Initial
            } else {
                ExpectedBase::Revision(
                    beamcraft_host::revision::Uuid7::parse(required("--expected-head")?)
                        .map_err(|_| invalid("expected head must be UUIDv7"))?,
                )
            };
            let resolved = match options.get("--view") {
                Some(selector) => {
                    if !parsed.subjects.is_empty() {
                        return Err(invalid(
                            "choose either --subject or --view as the drawing's subject source",
                        ));
                    }
                    let views_file = options.get("--views-file").ok_or_else(|| {
                        invalid("--view needs the views file named with --views-file")
                    })?;
                    let primary = options
                        .get("--id")
                        .ok_or_else(|| invalid("required drawing document option is missing"))?;
                    Some(view_subjects(model_path, views_file, selector, primary)?)
                }
                None if options.contains_key("--views-file") => {
                    return Err(invalid("--views-file needs the view named with --view"));
                }
                None => None,
            };
            let subjects = resolved
                .as_ref()
                .map_or_else(|| subject_ids(&parsed.subjects), |(ids, _)| Ok(ids.clone()))?;
            let expected_filter_head = resolved.map(|(_, manifest)| manifest);
            let revised = capture_drawing(
                std::path::Path::new(document_path),
                std::path::Path::new(model_path),
                DocumentContext {
                    expected,
                    revision,
                    operation: op,
                    actor,
                },
                |pin| {
                    if let Some(expected) = expected_filter_head
                        && expected != Some(pin.manifest)
                    {
                        return Err(Refusal::new(
                            ErrorCode::StaleWorkspace,
                            "the model view's filter was read at another head than the \
                             captured source",
                        ));
                    }
                    document_drawing(options, subjects, pin)
                },
            )?;
            document_json(&revised)
        }
        "edit-drafting" | "edit-views" | "edit-sheet" | "publish-drawing" => {
            let documents = DocumentStore::open(std::path::Path::new(required("--document-dir")?))?;
            let expected = ExpectedBase::Revision(
                beamcraft_host::revision::Uuid7::parse(required("--expected-head")?)
                    .map_err(|_| invalid("expected head must be UUIDv7"))?,
            );
            let operation = OpId::parse(required("--op-id")?)
                .map_err(|_| invalid("operation id must be UUIDv7"))?;
            let revision = Uuid7::parse(required("--revision-id")?)
                .map_err(|_| invalid("revision id must be UUIDv7"))?;
            let actor = ActorId::parse(required("--actor-id")?)
                .map_err(|_| invalid("actor id must be UUIDv7"))?;
            let edit = match command {
                "edit-drafting" => DocumentEdit::Drafting(
                    layer_specs(&parsed.layers)?,
                    drafting_specs(&parsed.drafting)?,
                ),
                "edit-views" => DocumentEdit::Views(
                    placed_view_specs(&parsed.views)?,
                    placed_section_specs(&parsed.sections)?,
                    placed_detail_specs(&parsed.details)?,
                ),
                "edit-sheet" => match options.get("--sheet-remove") {
                    Some(value) if *value != "true" => {
                        return Err(invalid("--sheet-remove must be true"));
                    }
                    Some(_) if options.contains_key("--sheet-size") => {
                        return Err(invalid("choose either --sheet-remove true or a new sheet"));
                    }
                    Some(_) => DocumentEdit::RemoveSheet,
                    None => document_sheet(options)?
                        .map_or(DocumentEdit::MissingSheet, DocumentEdit::SetSheet),
                },
                _ => {
                    let version = DocumentVersionId::parse(required("--version-id")?)
                        .map_err(|_| invalid("document version id must be UUIDv7"))?;
                    DocumentEdit::Publish(version)
                }
            };
            let context = DocumentContext {
                expected,
                revision,
                operation,
                actor,
            };
            document_json(&edit_drawing(&documents, context, edit)?)
        }
        "export-drawing" => {
            let documents = DocumentStore::open(std::path::Path::new(required("--document-dir")?))?;
            let version = DocumentVersionId::parse(required("--version-id")?)
                .map_err(|_| invalid("document version id must be UUIDv7"))?;
            let destination = required("--out")?;
            let published = resolve_published(&documents, version)?;
            let (format, sheet) = match options.get("--format").copied().unwrap_or("svg") {
                "svg" => (Format::Svg, None),
                "pdf" => (Format::Pdf, requested_sheet(options)?),
                _ => return Err(invalid("format must be svg or pdf")),
            };
            let font = drawing_font(options)?;
            let bytes = published.export(format, sheet, std::path::Path::new(destination), font)?;
            Ok(Json::object([
                ("outcome", Json::text("drawing_export")),
                ("format", Json::text(format.as_str())),
                ("font", Json::text(font.as_str())),
                (
                    "drawing_id",
                    Json::text(published.revision.drawing.spec().id.to_string()),
                ),
                ("version_id", Json::text(version.to_string())),
                (
                    "source_revision_id",
                    Json::text(published.revision.source.pin().revision.to_string()),
                ),
                (
                    "source_manifest",
                    Json::text(published.revision.source.pin().manifest.to_string()),
                ),
                ("bytes", num(bytes as f64)?),
            ]))
        }
        "print-drawing" => {
            let documents = DocumentStore::open(std::path::Path::new(required("--document-dir")?))?;
            let version = DocumentVersionId::parse(required("--version-id")?)
                .map_err(|_| invalid("document version id must be UUIDv7"))?;
            let dry_run = match options.get("--dry-run").copied() {
                None => false,
                Some("true") => true,
                Some("false") => false,
                Some(_) => return Err(invalid("--dry-run must be true or false")),
            };
            let published = resolve_published(&documents, version)?;
            let font = drawing_font(options)?;
            let pdf = published.pdf(requested_sheet(options)?, font)?;
            let spec = published.revision.drawing.spec();
            let job = print::PrintJob {
                pdf,
                name: format!("{} ({version})", spec.name),
                printer: options.get("--printer").map(|value| (*value).to_owned()),
            };
            // The invocation is validated before anything is submitted, so a dry run and a
            // real submission refuse on the same shape.
            let arguments = print::lp_arguments(&job)?;
            let printer_json = match &job.printer {
                Some(printer) => Json::text(printer),
                None => Json::Null,
            };
            let mut fields = vec![
                ("outcome", Json::text("drawing_print")),
                ("dry_run", Json::Bool(dry_run)),
                ("printer", printer_json),
                ("font", Json::text(font.as_str())),
                ("drawing_id", Json::text(spec.id.to_string())),
                ("version_id", Json::text(version.to_string())),
                (
                    "source_revision_id",
                    Json::text(published.revision.source.pin().revision.to_string()),
                ),
                (
                    "source_manifest",
                    Json::text(published.revision.source.pin().manifest.to_string()),
                ),
                ("bytes", num(job.pdf.len() as f64)?),
            ];
            if dry_run {
                fields.push((
                    "arguments",
                    Json::Array(arguments.iter().map(Json::text).collect()),
                ));
            } else {
                let submitted = print::submit(&job)?;
                fields.push(("request", Json::text(&submitted.request)));
            }
            Ok(Json::Object(
                fields.into_iter().map(|(k, v)| (k.to_owned(), v)).collect(),
            ))
        }
        "inspect-drawing" => {
            let documents = DocumentStore::open(std::path::Path::new(required("--document-dir")?))?;
            let model = options.get("--model-store").map(std::path::Path::new);
            let (current, freshness) = inspect_drawing(&documents, model)?;
            let mut fields = match document_json(&current)? {
                Json::Object(fields) => fields,
                _ => {
                    return Err(Refusal {
                        rule_id: None,
                        code: ErrorCode::IntegrityError,
                        message: "drawing inspect response is malformed",
                    });
                }
            };
            fields.insert("freshness".to_owned(), Json::text(freshness.as_str()));
            Ok(Json::Object(fields))
        }
        "inspect-drawing-versions" => {
            let documents = DocumentStore::open(std::path::Path::new(required("--document-dir")?))?;
            Ok(Json::object([
                ("outcome", Json::text("drawing_versions")),
                (
                    "versions",
                    Json::Array(
                        published_drawings(&documents)?
                            .iter()
                            .map(document_json)
                            .collect::<Run<Vec<_>>>()?,
                    ),
                ),
            ]))
        }
        _ => Err(invalid("unknown drawing command")),
    }
}

fn run(args: &[OsString]) -> Run<Json> {
    if args.first().is_some_and(|arg| arg != "preview-drawing") {
        return run_document(args);
    }
    if args.len() > 31 {
        return Err(invalid("too many drawing options"));
    }
    let args = args
        .iter()
        .skip(1)
        .map(|arg| {
            arg.to_str()
                .filter(|s| s.len() <= 4096)
                .ok_or_else(|| invalid("argument must be bounded UTF-8"))
        })
        .collect::<Run<Vec<_>>>()?;
    if !args.len().is_multiple_of(2) {
        return Err(invalid("options must be KEY VALUE pairs"));
    }
    let mut options = BTreeMap::new();
    for [key, value] in args.as_chunks::<2>().0 {
        if !matches!(
            *key,
            "--store"
                | "--id"
                | "--drawing-id"
                | "--view-id"
                | "--dimension-id"
                | "--anchor-a"
                | "--anchor-b"
                | "--name"
                | "--plane"
                | "--scale"
                | "--origin"
                | "--offset"
                | "--decimals"
                | "--intent-out"
        ) || options.insert(*key, *value).is_some()
        {
            return Err(invalid("unknown or repeated drawing option"));
        }
    }
    let required = |key| {
        options
            .get(key)
            .copied()
            .ok_or_else(|| invalid("required drawing option is missing"))
    };
    let id_error = |_| Refusal {
        rule_id: None,
        code: ErrorCode::InvalidId,
        message: "drawing and member identities must be full canonical UUIDv7",
    };
    let id = DrawingId::parse(required("--drawing-id")?).map_err(id_error)?;
    let view_id = DrawingViewId::parse(required("--view-id")?).map_err(id_error)?;
    let dimension_id = DimensionId::parse(required("--dimension-id")?).map_err(id_error)?;
    let member = ElementId::parse(required("--id")?).map_err(id_error)?;
    let anchor = |key| {
        FeatureId::parse(required(key)?).map_err(|e| Refusal {
            rule_id: None,
            code: e.f04_code(),
            message: "anchor must be a full semantic FeatureId, never an index",
        })
    };
    let anchors = [anchor("--anchor-a")?, anchor("--anchor-b")?];
    let number = |key, default| {
        options.get(key).map_or(Ok(default), |text| {
            text.parse::<f64>()
                .map_err(|_| invalid("invalid drawing number"))
        })
    };
    let origin = options
        .get("--origin")
        .map_or(Ok([0.0, 0.0]), |text| parse_origin(text))?;
    let view = ViewSpec {
        id: view_id,
        plane: Plane::parse(options.get("--plane").copied().unwrap_or("front"))
            .ok_or_else(|| invalid("plane must be front, top or right"))?,
        scale_denominator: number("--scale", DEFAULT_SCALE_DENOMINATOR)?,
        paper_origin_mm: origin,
        // The single-view preview is unannotated: view titles are sheet annotations.
        title: None,
    };
    let dimension = DimensionSpec {
        id: dimension_id,
        anchors,
        paper_offset_mm: number("--offset", 10.0)?,
        decimal_places: options.get("--decimals").map_or(Ok(0), |text| {
            text.parse::<u8>()
                .map_err(|_| invalid("invalid decimal count"))
        })?,
    };
    let blobs = BlobStore::new(required("--store")?).map_err(|e| Refusal {
        rule_id: None,
        code: e.code(),
        message: "store root is not usable",
    })?;
    let revision = RevisionStore::new(blobs).open()?;
    let content = revision.manifest().content();
    let source = SourceModelPin {
        project: ProjectId::parse(content.project().as_str())
            .map_err(crate::plate_cmd::context_id_error)?,
        revision: RevisionId::parse(revision.info().revision().as_str())
            .map_err(crate::plate_cmd::context_id_error)?,
        manifest: revision.info().manifest_digest(),
        schema: content.schema(),
        generation: content.workspace_generation(),
    };
    let drawing = Drawing::admit(DrawingSpec {
        id,
        name: options
            .get("--name")
            .copied()
            .unwrap_or("Member drawing")
            .into(),
        source,
        member,
        subjects: Vec::new(),
        view,
        dimension,
        drafting: Vec::new(),
        views: Vec::new(),
        sections: Vec::new(),
        details: Vec::new(),
        sheet: None,
        layers: Vec::new(),
    })?;
    // Admission precedes the strict kernel-derived inspection. The same opened revision supplies
    // both the complete source pin and the snapshot; a concurrent model head never mixes them.
    let inspection = inspect_revision(&revision)?;
    let (body, dimension_geometry) =
        geometry_json(projection::resolve(&drawing, &inspection.snapshot)?)?;
    let spec = drawing.spec();
    let intent = options
        .get("--intent-out")
        .map(|_| beamcraft_commands::drawing::codec::encode(&drawing))
        .transpose()?;
    let result = Json::object([
        ("outcome", Json::text("drawing_preview")),
        ("drawing_id", Json::text(id.to_string())),
        ("view_id", Json::text(view_id.to_string())),
        ("dimension_id", Json::text(dimension_id.to_string())),
        ("name", Json::text(&spec.name)),
        ("member_id", Json::text(member.to_string())),
        ("algorithm", Json::text(projection::ALGORITHM)),
        ("plane", Json::text(spec.view.plane.as_str())),
        ("scale_denominator", num(spec.view.scale_denominator)?),
        ("paper_origin_mm", point(spec.view.paper_origin_mm)?),
        ("paper_offset_mm", num(spec.dimension.paper_offset_mm)?),
        (
            "anchor_ids",
            Json::Array(
                spec.dimension
                    .anchors
                    .iter()
                    .map(|a| Json::text(a.to_string()))
                    .collect(),
            ),
        ),
        (
            "source",
            Json::object([
                ("project_id", Json::text(source.project.to_string())),
                ("revision_id", Json::text(source.revision.to_string())),
                ("manifest", Json::text(source.manifest.to_string())),
                ("schema", Json::text(source.schema.to_string())),
                ("generation", Json::text(source.generation.to_string())),
            ]),
        ),
        (
            "snapshot_token",
            Json::text(inspection.snapshot.token().as_str()),
        ),
        ("body", body),
        ("dimension", dimension_geometry),
        (
            "intent_digest",
            intent
                .as_ref()
                .map_or(Json::Null, |asset| Json::text(asset.digest.to_string())),
        ),
    ]);
    if let (Some(path), Some(asset)) = (options.get("--intent-out"), intent) {
        // Reserve after all admission, source inspection, geometry and serialization succeed.
        // An existing destination is never opened for writing or removed.
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(|_| invalid("drawing intent destination exists or cannot be created"))?;
        if file
            .write_all(&asset.bytes)
            .and_then(|()| file.sync_all())
            .is_err()
        {
            drop(file);
            let _ = std::fs::remove_file(path);
            return Err(Refusal {
                rule_id: None,
                code: ErrorCode::BackendUnavailable,
                message: "drawing intent could not be written",
            });
        }
    }
    Ok(result)
}

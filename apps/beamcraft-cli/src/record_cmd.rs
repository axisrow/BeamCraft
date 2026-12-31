// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Q03 headless commands: `record-create`, `record-list` and `edit-rib`. They call the engine API
//! through `beamcraft_commands::record` and `beamcraft_commands::rib` and print one JSON object
//! with the same error shape and exit codes as the annotation commands. A derived requirement
//! (issue 858) — a size of the target's body, or a point of it — is checked by the calculator
//! before it is stored, and the calculator's refusal is the reply's own message.

use crate::command_context::{self, CONTEXT_OPTIONS};
use crate::plate_cmd::{check_project_option, footprint_json, id_error, revision_json};
use beamcraft_commands::record::{
    RecordChange, RecordContext, camera_json, create_record, note, review_report,
};
use beamcraft_commands::rib::{EditRib, RibShape, edit_rib};
use beamcraft_host::{
    ids::IdSource,
    revision::{NoFault, RevisionStore},
    storage::BlobStore,
};
use beamcraft_json::Json;
use beamcraft_model::error::ErrorCode;
use beamcraft_model::id::{ElementId, OpId};
use beamcraft_model::record::review::{Review, Status};
use beamcraft_model::record::{
    ConnectionKind, CornerCutRequirement, CutPurpose, DeclaredConnection, DerivedMeasure,
    DerivedRequirement, ExtentAxis, GapRequirement, JointIntent, MAX_DERIVED_INPUTS, PointOf,
    Record, RecordPayload, Rib, Sides,
};
use session::Refusal;
use std::collections::BTreeMap;
use std::ffi::OsString;

type Run<T> = Result<T, Refusal>;

/// Why the command answered nothing: the ordinary refusal path, or the calculator refusing the
/// derivation a derived requirement rests on, whose own words the reply carries.
enum Step {
    /// An option, the store or the engine API refused.
    Refused(Refusal),
    /// The calculator refused the recorded derivation.
    Derivation {
        /// The recorded rule.
        rule: String,
        /// What the calculator refused.
        refused: steel::engine::calc::Refused,
    },
}

impl From<Refusal> for Step {
    fn from(refusal: Refusal) -> Self {
        Self::Refused(refusal)
    }
}

fn invalid(message: &'static str) -> Refusal {
    Refusal {
        rule_id: None,
        code: ErrorCode::InvalidArgument,
        message,
    }
}

/// The `--scope` of a binding of the end plate family: exactly `N` element ids.
fn scope<const N: usize>(text: &str, usage: &'static str) -> Run<[ElementId; N]> {
    let roles = text
        .split(',')
        .map(|value| ElementId::parse(value.trim()).map_err(id_error))
        .collect::<Run<Vec<_>>>()?;
    <[ElementId; N]>::try_from(roles).map_err(|_| invalid(usage))
}

/// `edit-rib`: one typed owner edit of a rib, or of the rib of each side of a joint.
fn edit_rib_command(
    store: &RevisionStore,
    options: &BTreeMap<&str, &str>,
    context: &RecordContext,
) -> Result<Json, Step> {
    let target_id = ElementId::parse(
        options
            .get("--target")
            .ok_or_else(|| invalid("--target is required"))?,
    )
    .map_err(id_error)?;
    let leg = |key: &'static str| -> Run<Option<f64>> {
        options
            .get(key)
            .map(|text| {
                text.parse::<f64>()
                    .map_err(|_| invalid("a rib leg is a number"))
            })
            .transpose()
    };
    let shape = match options.get("--shape") {
        None => None,
        Some(token) => Some(
            RibShape::of_token(token).ok_or_else(|| invalid("--shape is triangle or rectangle"))?,
        ),
    };
    let command = EditRib {
        target_id,
        length_mm: leg("--length")?,
        depth_mm: leg("--depth")?,
        shape,
    };
    let change = edit_rib(store, context, &command, &mut NoFault)?;
    let ribs = change
        .ribs
        .iter()
        .map(|rib| {
            Json::object([
                ("id", Json::text(rib.id.to_string())),
                ("owner", Json::text(rib.owner.to_string())),
                ("plate", Json::text(rib.plate.to_string())),
                ("weld", Json::text(rib.weld.to_string())),
                ("shape", Json::text(rib.shape.token())),
                ("length_mm", Json::text(rib.length_mm.to_string())),
                ("depth_mm", Json::text(rib.depth_mm.to_string())),
            ])
        })
        .collect();
    Ok(Json::object([
        (
            "outcome",
            Json::text(if change.replayed {
                "rib_replayed"
            } else {
                "rib_committed"
            }),
        ),
        ("op_id", Json::text(context.op_id.to_string())),
        ("element_id", Json::text(target_id.to_string())),
        (
            "changed_layers",
            Json::Array(change.changed_layers.iter().map(Json::text).collect()),
        ),
        ("ribs", Json::Array(ribs)),
        ("revision", revision_json(&change.revision)),
        ("footprint", footprint_json(change.footprint.as_ref())),
    ]))
}

/// The same refusal where the command's step is the error.
fn refuse(message: &'static str) -> Step {
    Step::Refused(invalid(message))
}

/// Runs one record command and returns the JSON result and the process exit code.
pub fn execute(args: &[OsString]) -> (Json, u8) {
    match run(args) {
        Ok(reply) => (reply, 0),
        Err(Step::Refused(refusal)) => crate::report::report(Err(refusal)),
        Err(Step::Derivation { rule, refused }) => crate::calc_cmd::rule_refusal(rule, refused),
    }
}

fn run(args: &[OsString]) -> Result<Json, Step> {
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
        "record-create" => &[
            "--store",
            "--name",
            "--kind",
            "--new-id",
            "--scope",
            "--connection",
            "--gap-a",
            "--gap-b",
            "--gap-min",
            "--gap-max",
            "--gap-tolerance",
            "--target",
            "--neighbours",
            "--required-mm",
            "--tolerance-mm",
            "--upper-bound-mm",
            "--upper-bound-tolerance-mm",
            "--purpose",
            "--axis",
            "--measure",
            "--rule",
            "--input",
            "--result",
            "--read-from",
            "--point",
            "--views-file",
            "--view",
            "--missing",
            "--source",
            "--reason",
            "--elements",
            "--thread",
            "--previous",
            "--status",
            "--evidence",
        ],
        "record-list" => &["--store", "--scope", "--elements"],
        "edit-rib" => &["--store", "--target", "--length", "--depth", "--shape"],
        _ => return Err(refuse("unknown command")),
    };
    // `--input` repeats, once per input of a derived requirement.
    if !tail.len().is_multiple_of(2) || tail.len() > 2 * (MAX_DERIVED_INPUTS + 20) {
        return Err(refuse("options are KEY VALUE pairs"));
    }
    let mut options = BTreeMap::new();
    let mut inputs = Vec::new();
    for pair in tail.as_chunks::<2>().0 {
        let [key, value] = pair;
        if *key == "--input" && *command == "record-create" {
            if inputs.len() >= MAX_DERIVED_INPUTS {
                return Err(refuse("a derived requirement takes at most 24 inputs"));
            }
            inputs.push(*value);
            continue;
        }
        let allowed =
            own.contains(key) || (*command != "record-list" && CONTEXT_OPTIONS.contains(key));
        if !allowed || options.insert(*key, *value).is_some() {
            return Err(refuse("unknown or repeated option"));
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
    if *command == "record-list" {
        let report = review_report(&store)?;
        let mut fields = BTreeMap::from([
            ("outcome".into(), Json::text("records")),
            ("records".into(), list_json(&report.records)?),
        ]);
        if !report.threads.is_empty() {
            fields.insert(
                "reviews".into(),
                Json::Array(
                    report
                        .threads
                        .iter()
                        .map(|(id, t)| {
                            Json::object([
                                ("id", Json::text(id.to_string())),
                                ("status", Json::text(t.status.token())),
                                (
                                    "target_state",
                                    match t.target {
                                        None => Json::Null,
                                        Some(target) if target.resolved() => Json::text("resolved"),
                                        Some(_) => Json::text("unresolved"),
                                    },
                                ),
                                (
                                    "target_reason",
                                    t.target
                                        .filter(|target| !target.resolved())
                                        .map_or(Json::Null, |target| Json::text(target.token())),
                                ),
                                (
                                    "blocked_scope",
                                    t.blocked_scope.as_ref().map_or(Json::Null, Json::text),
                                ),
                                (
                                    "blocked_elements",
                                    Json::Array(
                                        t.blocked_elements
                                            .iter()
                                            .map(|id| Json::text(id.to_string()))
                                            .collect(),
                                    ),
                                ),
                                (
                                    "history",
                                    Json::Array(
                                        t.history
                                            .iter()
                                            .map(|id| Json::text(id.to_string()))
                                            .collect(),
                                    ),
                                ),
                            ])
                        })
                        .collect(),
                ),
            );
            // What is blocked; everything not named here can proceed.
            fields.insert(
                "blocking".into(),
                Json::object([
                    (
                        "scopes",
                        Json::Array(
                            report
                                .blocked_scopes()
                                .into_iter()
                                .map(|scope| Json::text(scope.to_owned()))
                                .collect(),
                        ),
                    ),
                    (
                        "elements",
                        Json::Array(
                            report
                                .blocked_elements()
                                .into_iter()
                                .map(|id| Json::text(id.to_string()))
                                .collect(),
                        ),
                    ),
                ]),
            );
        }
        if let Some(scope) = options.get("--scope") {
            if scope.trim() != *scope || !beamcraft_model::command::label_is_valid(scope) {
                return Err(refuse("invalid scope"));
            }
            fields.insert("scope".into(), Json::text(*scope));
            fields.insert(
                "missing_input_blocked".into(),
                Json::Bool(report.blocked(scope)),
            );
        }
        if let Some(list) = options.get("--elements") {
            let (blocked, proceedable): (Vec<ElementId>, Vec<ElementId>) = ids(list)?
                .into_iter()
                .partition(|id| report.blocks_element(id));
            let names = |ids: &[ElementId]| {
                Json::Array(ids.iter().map(|id| Json::text(id.to_string())).collect())
            };
            fields.insert(
                "elements".into(),
                Json::object([
                    ("blocked", names(&blocked)),
                    ("proceedable", names(&proceedable)),
                ]),
            );
        }
        return Ok(Json::Object(fields));
    }
    let _claim = check_project_option(&store, &options)?;
    let mut source = IdSource::system();
    let mut fresh = || {
        source.next_id().map_err(|_| Refusal {
            rule_id: None,
            code: ErrorCode::BackendUnavailable,
            message: "no identity could be generated",
        })
    };
    let given = |key: &str| options.get(key).copied();
    let common = command_context::parse(&options, &mut fresh)?;
    let context = RecordContext {
        op_id: common.op_id,
        revision_id: common.revision_id,
        actor: common.actor,
        project: common.project,
        workspace: common.workspace,
    };
    if *command == "edit-rib" {
        return edit_rib_command(&store, &options, &context);
    }
    let new_id = match given("--new-id") {
        Some(text) => ElementId::parse(text).map_err(id_error)?,
        None => ElementId::from_uuid(crate::command_context::default_id(
            options.get("--op-id").copied(),
            "new_id/0",
            &mut fresh,
        )?),
    };
    let name = given("--name")
        .ok_or_else(|| invalid("--name is required"))?
        .to_owned();
    let kind = given("--kind").ok_or_else(|| invalid("--kind is required"))?;
    if !inputs.is_empty() && kind != "derived_requirement" {
        return Err(refuse("--input belongs to a derived requirement"));
    }
    let note_options: &[&str] = &["--target", "--point", "--views-file", "--view"];
    let missing_options: &[&str] = &["--scope", "--missing", "--source", "--reason", "--elements"];
    let status_options: &[&str] = &["--thread", "--previous", "--status", "--evidence"];
    let specific = match kind {
        "end_plate_v1" | "base_plate_v1" | "rib_v1" | "end_plate_sides_v1" => {
            Some(&["--scope"][..])
        }
        "review_note" => Some(note_options),
        "missing_input" => Some(missing_options),
        "review_status" => Some(status_options),
        _ => None,
    };
    for key in options.keys() {
        if CONTEXT_OPTIONS.contains(key)
            || ["--store", "--new-id", "--name", "--kind"].contains(key)
        {
            continue;
        }
        let invalid = match specific {
            Some(allowed) => !allowed.contains(key),
            None => {
                !["--scope", "--target"].contains(key)
                    && (note_options.contains(key)
                        || missing_options.contains(key)
                        || status_options.contains(key))
            }
        };
        if invalid {
            return Err(refuse("option does not belong to this record kind"));
        }
    }
    let required = |key: &str| given(key).ok_or_else(|| invalid("missing required review option"));
    let identity = |key: &str| ElementId::parse(required(key)?).map_err(id_error);
    let payload = match kind {
        "review_note" => {
            let book = crate::views_cmd::load(required("--views-file")?, false)?;
            let view = book
                .find(required("--view")?)
                .ok_or_else(|| invalid("unknown saved view"))?;
            let point = point_of(required("--point")?).ok_or_else(|| invalid("expected X,Y,Z"))?;
            RecordPayload::Review(note(&store, new_id, identity("--target")?, point, view)?)
        }
        "missing_input" => {
            // A blocker names a stage, the elements it affects, or both; never neither.
            let scope = given("--scope").unwrap_or_default().to_owned();
            let elements = match given("--elements") {
                Some(list) => ids(list)?,
                None => Vec::new(),
            };
            if scope.is_empty() && elements.is_empty() {
                return Err(refuse(
                    "a missing input names a stage with --scope or elements with --elements",
                ));
            }
            RecordPayload::Review(Review::MissingInput {
                scope,
                missing: required("--missing")?.into(),
                source: required("--source")?.into(),
                reason: required("--reason")?.into(),
                elements,
            })
        }
        "review_status" => RecordPayload::Review(Review::Decision {
            thread: identity("--thread")?,
            previous: identity("--previous")?,
            status: Status::parse(required("--status")?)
                .ok_or_else(|| invalid("unknown status"))?,
            evidence: given("--evidence").unwrap_or_default().into(),
        }),
        "end_plate_v1" => {
            let roles = required("--scope")?
                .split(',')
                .map(|value| ElementId::parse(value.trim()).map_err(id_error))
                .collect::<Run<Vec<_>>>()?;
            let &[column, beam, plate, weld, group] = roles.as_slice() else {
                return Err(refuse(
                    "end plate needs --scope COLUMN,BEAM,PLATE,WELD,BOLT_GROUP",
                ));
            };
            RecordPayload::EndPlate(beamcraft_model::record::EndPlate {
                column,
                beam,
                plate,
                weld,
                group,
            })
        }
        "rib_v1" => {
            let [owner, plate, weld] =
                scope(required("--scope")?, "a rib needs --scope OWNER,PLATE,WELD")?;
            RecordPayload::Rib(Rib { owner, plate, weld })
        }
        "end_plate_sides_v1" => {
            let [first, second] = scope(
                required("--scope")?,
                "the sides of a joint need --scope OWNER,OWNER",
            )?;
            RecordPayload::Sides(Sides { first, second })
        }
        "base_plate_v1" => {
            let roles = required("--scope")?
                .split(',')
                .map(|value| ElementId::parse(value.trim()).map_err(id_error))
                .collect::<Run<Vec<_>>>()?;
            let &[column, plate, anchors] = roles.as_slice() else {
                return Err(refuse("base plate needs --scope COLUMN,PLATE,ANCHORS"));
            };
            RecordPayload::BasePlate(beamcraft_model::record::BasePlate {
                column,
                plate,
                anchors,
            })
        }
        "joint_intent" => {
            let scope = given("--scope")
                .ok_or_else(|| invalid("a joint intent needs --scope UUID,UUID,..."))?
                .split(',')
                .map(|text| ElementId::parse(text.trim()).map_err(id_error))
                .collect::<Run<Vec<_>>>()?;
            let mut connections = Vec::new();
            if let Some(texts) = given("--connection") {
                // The declared kind travels inside one option value, and several
                // connections ride one `--connection` value comma-separated
                // (`UUID:weld:UUID,UUID:contact:UUID`): the option parser refuses a
                // repeated flag, and the triples themselves carry no commas.
                let mut text_list = texts.split(',').peekable();
                if text_list.peek().is_some() {
                    for text in text_list {
                        let parts: Vec<&str> = text.split(':').collect();
                        let [a, kind, b] = parts.as_slice() else {
                            return Err(refuse("--connection takes UUID:weld|contact:UUID"));
                        };
                        let kind = match *kind {
                            "weld" => ConnectionKind::Weld,
                            "contact" => ConnectionKind::Contact,
                            _ => return Err(refuse("--connection takes UUID:weld|contact:UUID")),
                        };
                        connections.push(DeclaredConnection {
                            a: ElementId::parse(a).map_err(id_error)?,
                            b: ElementId::parse(b).map_err(id_error)?,
                            kind,
                        });
                    }
                }
            }
            RecordPayload::JointIntent(JointIntent { scope, connections })
        }
        "gap_requirement" => {
            let number = |key: &'static str| -> Run<f64> {
                given(key)
                    .map(|text| text.parse::<f64>())
                    .transpose()
                    .map_err(|_| invalid("a gap value is a number"))?
                    .ok_or_else(|| {
                        invalid("a gap requirement needs --gap-min, --gap-max and --gap-tolerance")
                    })
            };
            let a = given("--gap-a")
                .ok_or_else(|| invalid("a gap requirement needs --gap-a and --gap-b"))?;
            let b = given("--gap-b")
                .ok_or_else(|| invalid("a gap requirement needs --gap-a and --gap-b"))?;
            RecordPayload::GapRequirement(GapRequirement {
                a: ElementId::parse(a).map_err(id_error)?,
                b: ElementId::parse(b).map_err(id_error)?,
                permitted_min_mm: number("--gap-min")?,
                permitted_max_mm: number("--gap-max")?,
                tolerance_mm: number("--gap-tolerance")?,
            })
        }
        "corner_cut" => {
            let target = given("--target")
                .ok_or_else(|| invalid("a corner-cut requirement needs --target"))?;
            let neighbours_text = given("--neighbours")
                .ok_or_else(|| invalid("a corner-cut requirement needs --neighbours UUID,UUID (the two elements whose surfaces sandwich the corner)"))?;
            let mut neighbours = neighbours_text
                .split(',')
                .map(|text| ElementId::parse(text.trim()).map_err(id_error));
            let (Some(first), Some(second), None) =
                (neighbours.next(), neighbours.next(), neighbours.next())
            else {
                return Err(refuse(
                    "--neighbours takes exactly two comma-separated element ids",
                ));
            };
            let number = |key: &'static str, what: &'static str| -> Run<f64> {
                given(key)
                    .map(|text| text.parse::<f64>())
                    .transpose()
                    .map_err(|_| invalid(what))?
                    .ok_or_else(|| invalid(what))
            };
            let upper_bound = match given("--upper-bound-mm") {
                None => None,
                Some(text) => Some(beamcraft_model::record::UpperBound {
                    max_mm: text
                        .parse::<f64>()
                        .map_err(|_| invalid("--upper-bound-mm is a number"))?,
                    tolerance_mm: match given("--upper-bound-tolerance-mm") {
                        None => 0.0,
                        Some(text) => text
                            .parse::<f64>()
                            .map_err(|_| invalid("--upper-bound-tolerance-mm is a number"))?,
                    },
                }),
            };
            let purpose = match given("--purpose") {
                None | Some("clearance") => CutPurpose::Clearance,
                Some("access") => CutPurpose::Access,
                Some(_) => {
                    return Err(refuse("--purpose is one of clearance or access"));
                }
            };
            RecordPayload::CornerCut(CornerCutRequirement {
                target: ElementId::parse(target).map_err(id_error)?,
                neighbours: [first?, second?],
                required_mm: number(
                    "--required-mm",
                    "a corner-cut requirement needs --required-mm",
                )?,
                tolerance_mm: number(
                    "--tolerance-mm",
                    "a corner-cut requirement needs --tolerance-mm",
                )?,
                upper_bound,
                purpose,
            })
        }
        "derived_requirement" => {
            let number = |key: &'static str, what: &'static str| -> Run<f64> {
                given(key)
                    .map(|text| text.parse::<f64>())
                    .transpose()
                    .map_err(|_| invalid(what))?
                    .ok_or_else(|| invalid(what))
            };
            let text = |key: &'static str, what: &'static str| -> Run<String> {
                given(key).map(str::to_owned).ok_or_else(|| invalid(what))
            };
            let required = given("--required-mm").ok_or_else(|| {
                invalid(
                    "a derived requirement needs --required-mm, the size or the point the \
                     calculator gave",
                )
            })?;
            // Without --measure the requirement is a size: the extent of the body along a world
            // axis. With it the value is a point of the body that --measure names.
            let measure = match given("--measure") {
                None => DerivedMeasure::Extent {
                    axis: ExtentAxis::of_token(&text(
                        "--axis",
                        "a derived requirement needs --axis x|y|z, the world axis of the measured extent",
                    )?)
                    .ok_or_else(|| {
                        invalid("--axis is one of x, y or z, the world axis the extent is measured along")
                    })?,
                    required_mm: required.parse::<f64>().map_err(|_| {
                        invalid("--required-mm is a number: the size the calculator gave")
                    })?,
                },
                Some(token) => {
                    if options.contains_key("--axis") {
                        return Err(refuse(
                            "--axis names the world axis of a size; a point measure takes no --axis",
                        ));
                    }
                    let of = PointOf::of_token(token).ok_or_else(|| {
                        invalid(
                            "--measure is one of axis-start, axis-end, top or underside, the \
                             point of the target's final evaluated body that must meet the \
                             recorded point",
                        )
                    })?;
                    let [x, y, z] = point_of(required).ok_or_else(|| {
                        invalid("--required-mm is a point X,Y,Z: the point the calculator gave")
                    })?;
                    DerivedMeasure::Point {
                        of,
                        required: [x, y, z],
                    }
                }
            };
            RecordPayload::DerivedRequirement(DerivedRequirement {
                target: ElementId::parse(&text(
                    "--target",
                    "a derived requirement needs --target, the element whose body carries the \
                     derived value",
                )?)
                .map_err(id_error)?,
                rule: text(
                    "--rule",
                    "a derived requirement needs --rule ID, a pinned calculator rule",
                )?,
                inputs: inputs.iter().map(|input| (*input).to_owned()).collect(),
                result: text(
                    "--result",
                    "a derived requirement needs --result NAME, the rule's result that is recorded",
                )?,
                measure,
                tolerance_mm: number(
                    "--tolerance-mm",
                    "a derived requirement needs --tolerance-mm",
                )?,
                read_from: text(
                    "--read-from",
                    "a derived requirement needs --read-from TEXT, what its inputs were read from",
                )?,
            })
        }
        _ => {
            return Err(refuse("unknown record kind"));
        }
    };
    let command = beamcraft_model::record::CreateRecord {
        record: Record {
            id: new_id,
            name,
            payload,
        },
    };
    command.validate_arguments().map_err(Refusal::from)?;
    // The derivation is checked by the calculator before anything is written (issue 858). The
    // engine API refuses it again with a fixed message; here the reply carries the calculator's
    // own words.
    let derivation = beamcraft_commands::record::derivation(&command.record);
    if let (RecordPayload::DerivedRequirement(derived), Err(refused)) =
        (&command.record.payload, derivation)
    {
        return Err(Step::Derivation {
            rule: derived.rule.clone(),
            refused,
        });
    }
    let change = create_record(&store, &context, &command, &mut NoFault)?;
    change_json(new_id, context.op_id, &change).map_err(Step::Refused)
}

/// The records as JSON.
fn list_json(stored: &[Record]) -> Run<Json> {
    Ok(Json::Array(
        stored
            .iter()
            .map(|record| {
                let mut fields = vec![
                    ("id", Json::text(record.id.to_string())),
                    ("name", Json::text(record.name.clone())),
                ];
                match &record.payload {
                    RecordPayload::Review(r) => {
                        fields.push(("kind", Json::text(r.kind())));
                        match r {
                            Review::Note {
                                target,
                                revision,
                                mesh,
                                point,
                                camera,
                            } => fields.extend([
                                ("target", Json::text(target.to_string())),
                                ("revision", Json::text(revision.to_string())),
                                ("body_pin", Json::text(mesh.to_string())),
                                (
                                    "point_mm",
                                    Json::Array(
                                        point
                                            .iter()
                                            .copied()
                                            .map(number)
                                            .collect::<Run<Vec<_>>>()?,
                                    ),
                                ),
                                ("camera", camera_json(camera)?),
                            ]),
                            Review::MissingInput {
                                scope,
                                missing,
                                source,
                                reason,
                                elements,
                            } => {
                                fields.extend([
                                    ("scope", Json::text(scope)),
                                    ("missing", Json::text(missing)),
                                    ("source", Json::text(source)),
                                    ("reason", Json::text(reason)),
                                ]);
                                fields.push((
                                    "elements",
                                    Json::Array(
                                        elements
                                            .iter()
                                            .map(|id| Json::text(id.to_string()))
                                            .collect(),
                                    ),
                                ));
                            }
                            Review::Decision {
                                thread,
                                previous,
                                status,
                                evidence,
                            } => fields.extend([
                                ("thread", Json::text(thread.to_string())),
                                ("previous", Json::text(previous.to_string())),
                                ("status", Json::text(status.token())),
                                ("evidence", Json::text(evidence)),
                            ]),
                        }
                    }
                    RecordPayload::EndPlate(ep) => {
                        fields.push(("kind", Json::text(record.payload_token())));
                        for (key, id) in ["column", "beam", "plate", "weld", "bolt_group"]
                            .into_iter()
                            .zip(ep.roles())
                        {
                            fields.push((key, Json::text(id.to_string())));
                        }
                    }
                    RecordPayload::Rib(rib) => {
                        fields.push(("kind", Json::text(record.payload_token())));
                        for (key, id) in ["owner", "plate", "weld"].into_iter().zip(rib.roles()) {
                            fields.push((key, Json::text(id.to_string())));
                        }
                    }
                    RecordPayload::Sides(sides) => {
                        fields.push(("kind", Json::text(record.payload_token())));
                        for (key, id) in ["first", "second"].into_iter().zip(sides.roles()) {
                            fields.push((key, Json::text(id.to_string())));
                        }
                    }
                    RecordPayload::BasePlate(bp) => {
                        fields.push(("kind", Json::text(record.payload_token())));
                        for (key, id) in ["column", "plate", "anchors"].into_iter().zip(bp.roles())
                        {
                            fields.push((key, Json::text(id.to_string())));
                        }
                    }
                    RecordPayload::JointIntent(intent) => {
                        fields.push(("kind", Json::text("joint_intent")));
                        fields.push((
                            "scope",
                            Json::Array(
                                intent
                                    .scope
                                    .iter()
                                    .map(|id| Json::text(id.to_string()))
                                    .collect(),
                            ),
                        ));
                        fields.push((
                            "connections",
                            Json::Array(
                                intent
                                    .connections
                                    .iter()
                                    .map(|connection| {
                                        Json::object([
                                            ("a", Json::text(connection.a.to_string())),
                                            ("b", Json::text(connection.b.to_string())),
                                            ("kind", Json::text(connection.kind.token())),
                                        ])
                                    })
                                    .collect(),
                            ),
                        ));
                    }
                    RecordPayload::GapRequirement(gap) => {
                        fields.push(("kind", Json::text("gap_requirement")));
                        fields.push(("a", Json::text(gap.a.to_string())));
                        fields.push(("b", Json::text(gap.b.to_string())));
                        fields.push(("permitted_min_mm", number(gap.permitted_min_mm)?));
                        fields.push(("permitted_max_mm", number(gap.permitted_max_mm)?));
                        fields.push(("tolerance_mm", number(gap.tolerance_mm)?));
                    }
                    RecordPayload::CornerCut(corner) => {
                        fields.push(("kind", Json::text("corner_cut")));
                        fields.push(("target", Json::text(corner.target.to_string())));
                        fields.push((
                            "neighbours",
                            Json::Array(
                                corner
                                    .neighbours
                                    .iter()
                                    .map(|id| Json::text(id.to_string()))
                                    .collect(),
                            ),
                        ));
                        fields.push(("required_mm", number(corner.required_mm)?));
                        fields.push(("tolerance_mm", number(corner.tolerance_mm)?));
                        fields.push((
                            "upper_bound_mm",
                            match &corner.upper_bound {
                                None => Json::Null,
                                Some(bound) => number(bound.max_mm)?,
                            },
                        ));
                        fields.push((
                            "upper_bound_tolerance_mm",
                            match &corner.upper_bound {
                                None => Json::Null,
                                Some(bound) => number(bound.tolerance_mm)?,
                            },
                        ));
                        fields.push(("purpose", Json::text(corner.purpose.token())));
                    }
                    RecordPayload::DerivedRequirement(derived) => {
                        fields.push(("kind", Json::text("derived_requirement")));
                        fields.push(("target", Json::text(derived.target.to_string())));
                        fields.push(("rule", Json::text(derived.rule.clone())));
                        fields.push((
                            "inputs",
                            Json::Array(
                                derived
                                    .inputs
                                    .iter()
                                    .map(|input| Json::text(input.clone()))
                                    .collect(),
                            ),
                        ));
                        fields.push(("result", Json::text(derived.result.clone())));
                        // A size names its axis and its value; a point, which has no axis,
                        // its measure and its coordinates.
                        let (measure, axis, size, point) = match derived.measure {
                            DerivedMeasure::Extent { axis, required_mm } => (
                                "extent",
                                Json::text(axis.token()),
                                number(required_mm)?,
                                Json::Null,
                            ),
                            DerivedMeasure::Point { of, required } => (
                                of.token(),
                                Json::Null,
                                Json::Null,
                                Json::Array(
                                    required.into_iter().map(number).collect::<Run<Vec<_>>>()?,
                                ),
                            ),
                        };
                        fields.push(("measure", Json::text(measure)));
                        fields.push(("axis", axis));
                        fields.push(("required_mm", size));
                        fields.push(("required_point_mm", point));
                        fields.push(("tolerance_mm", number(derived.tolerance_mm)?));
                        fields.push(("read_from", Json::text(derived.read_from.clone())));
                    }
                }
                Ok(Json::Object(
                    fields.into_iter().map(|(k, v)| (k.to_owned(), v)).collect(),
                ))
            })
            .collect::<Run<Vec<_>>>()?,
    ))
}

/// A finite measurement; an unfittable value fails the command rather than a guessed null.
fn number(value: f64) -> Run<Json> {
    Json::number(value).map_err(|_| invalid("a gap value is not representable"))
}

/// The point of a `X,Y,Z` text in millimetres; `None` for any other text.
fn point_of(text: &str) -> Option<[f64; 3]> {
    let mut coordinates = text.split(',').map(str::parse::<f64>);
    let [Some(Ok(x)), Some(Ok(y)), Some(Ok(z)), None] = [
        coordinates.next(),
        coordinates.next(),
        coordinates.next(),
        coordinates.next(),
    ] else {
        return None;
    };
    Some([x, y, z])
}

/// The comma-separated element identities of one option.
fn ids(text: &str) -> Run<Vec<ElementId>> {
    text.split(',')
        .map(|text| ElementId::parse(text.trim()).map_err(id_error))
        .collect()
}

fn change_json(subject: ElementId, op_id: OpId, change: &RecordChange) -> Run<Json> {
    let outcome = if change.replayed {
        "record_created_replayed"
    } else {
        "record_created"
    };
    Ok(Json::object([
        ("outcome", Json::text(outcome)),
        ("op_id", Json::text(op_id.to_string())),
        ("element_id", Json::text(subject.to_string())),
        (
            "changed_layers",
            Json::Array(change.changed_layers.iter().map(Json::text).collect()),
        ),
        ("records", list_json(&change.records)?),
        ("revision", revision_json(&change.revision)),
        ("footprint", footprint_json(change.footprint.as_ref())),
    ]))
}

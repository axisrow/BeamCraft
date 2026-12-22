// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! `calc`, the read-only dimension calculator (issue 858). The rules, their bases and their
//! refusals are the engine's (`steel::engine::calc`); this adapter parses the command, lets a
//! catalogue designation answer the section size from the project's library chain, and prints
//! the reply.

use beamcraft_commands::definition::DefinitionRecord;
use beamcraft_commands::library::{Namespace, Resolution, project_library_chain, resolve};
use beamcraft_json::Json;
use beamcraft_model::error::ErrorCode;
use session::Refusal;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::Path;
use steel::engine::calc::{self, Basis, RULES, Value};
use steel::model::section::{SectionFamily, SectionShape};

/// The section families whose material reaches +h/2 and -h/2 on the vertical through the axis,
/// as the member rules assume: all but an angle, a Z, an omega section and a custom outline.
const WITH_FACES: [SectionFamily; 8] = [
    SectionFamily::IShape,
    SectionFamily::Channel,
    SectionFamily::TaperedI,
    SectionFamily::TaperedC,
    SectionFamily::Rhs,
    SectionFamily::Chs,
    SectionFamily::LippedC,
    SectionFamily::PlainC,
];
const NO_FACE: &str = "the member rules take a section as its centred b by h rectangle with a face \
     at +h/2 and at -h/2 across the axis; this profile has no such face (an angle, a Z, an \
     omega section or a custom outline), so --profile is refused for it here, while \
     section-frame still gives its box";

/// Why the command answered nothing: an option the adapter refused, or a rule that refused.
enum Step {
    Option(Refusal),
    Rule { id: String, refused: calc::Refused },
}

fn invalid(message: &'static str) -> Step {
    Step::Option(Refusal::invalid(message))
}

/// Runs `calc` and returns the JSON reply and the process exit code.
pub fn execute(args: &[OsString]) -> (Json, u8) {
    match run(args) {
        Ok(reply) => (reply, 0),
        Err(Step::Option(refusal)) => crate::report::report(Err(refusal)),
        // A rule's refusal carries its rule and its missing inputs in the diagnostics, where an
        // agent reads them; its message names the values that led there.
        Err(Step::Rule { id, refused }) => rule_refusal(id, refused),
    }
}

/// The rejected reply of a rule's refusal. The reply carries the rule and its missing inputs in
/// the diagnostics, where an agent reads them; its message names the values that led there.
/// `record-create` answers the same way when the calculator refuses a recorded derivation.
pub(crate) fn rule_refusal(id: String, refused: calc::Refused) -> (Json, u8) {
    let mut diagnostic = vec![("rule".to_owned(), Json::text(id))];
    if !refused.missing_inputs.is_empty() {
        let missing = refused
            .missing_inputs
            .iter()
            .map(|m| Json::text(m.clone()))
            .collect();
        diagnostic.push(("missing_inputs".to_owned(), Json::Array(missing)));
    }
    let exit = match refused.code {
        ErrorCode::OutcomeUnknown => 4,
        ErrorCode::BackendUnavailable => 3,
        _ => 2,
    };
    let reply = Json::object([
        ("outcome", Json::text("rejected")),
        ("code", Json::text(refused.code.as_str())),
        ("message", Json::text(refused.message)),
        ("observed_context", Json::Null),
        (
            "diagnostics",
            Json::Array(vec![Json::Object(diagnostic.into_iter().collect())]),
        ),
    ]);
    (reply, exit)
}

#[rustfmt::skip]
fn run(args: &[OsString]) -> Result<Json, Step> {
    let args: Vec<&str> = args.iter().map(|a| {
        a.to_str().filter(|s| s.len() <= 4096).ok_or_else(|| invalid("argument is not bounded UTF-8"))
    }).collect::<Result<_, _>>()?;
    let (_, tail) = args.split_first().ok_or_else(|| invalid("missing command"))?;
    if !tail.len().is_multiple_of(2) || tail.len() > 2 * (calc::MAX_INPUTS + 4) {
        return Err(invalid("options are KEY VALUE pairs"));
    }
    let mut options = BTreeMap::new();
    let mut inputs = Vec::new();
    for [key, value] in tail.as_chunks::<2>().0 {
        // `--input` repeats, once per input; every other option is given once.
        if *key == "--input" {
            if inputs.len() >= calc::MAX_INPUTS {
                return Err(invalid("a calculation takes at most 24 inputs"));
            }
            inputs.push(*value);
        } else if !["--rule", "--store", "--profile"].contains(key)
            || options.insert(*key, *value).is_some()
        {
            return Err(invalid("unknown or repeated option"));
        }
    }
    let Some(id) = options.get("--rule") else {
        let rules = Json::Array(RULES.iter().map(rule_json).collect());
        return Ok(Json::object([("outcome", Json::text("rules_listed")), ("rules", rules)]));
    };
    let mut given: Vec<(String, Value, Option<String>)> = Vec::new();
    for text in &inputs {
        let Some((name, value)) = text.split_once('=') else {
            return Err(invalid("--input takes NAME=VALUE"));
        };
        let parsed = Value::parse(value).ok_or_else(|| invalid("an input value is not bounded"));
        given.push((name.to_owned(), parsed?, None));
    }
    if let Some(designation) = options.get("--profile") {
        let store = options
            .get("--store")
            .ok_or_else(|| invalid("--profile is read from the libraries of a --store ROOT"))?;
        let (h, b, faces, source) = catalogue(store, designation)?;
        // The size enters where the rule declares it and the caller gave none; a section
        // without the faces the member rules assume is refused before it answers them.
        if let Some(rule) = calc::rule(id) {
            if rule.id != "section-frame" && !faces {
                return Err(Step::Option(Refusal::new(
                    ErrorCode::UnsupportedGeometry,
                    NO_FACE,
                )));
            }
            for (name, value) in [("h", h), ("b", b)] {
                let declared = rule.inputs().iter().any(|(n, _, _)| *n == name);
                let given_already = given.iter().any(|(n, _, _)| n == name);
                if declared && !given_already {
                    given.push((name.to_owned(), Value::Scalar(value), Some(source.clone())));
                }
            }
        }
    }
    let reply = calc::calculate(id, given)
        .map_err(|refused| Step::Rule { id: (*id).to_owned(), refused })?;
    reply_json(&reply)
}

/// The section a catalogue designation answers with: its height and width in millimetres,
/// whether its material has the faces the member rules assume, and the library, standard and
/// designation they were read from.
#[rustfmt::skip]
fn catalogue(store: &str, designation: &str) -> Result<(f64, f64, bool, String), Step> {
    let chain = || project_library_chain(Path::new(store), None);
    let resolution =
        resolve(None, chain, Namespace::Profile, designation).map_err(Step::Option)?;
    let Resolution::Found(found) = resolution else {
        return Err(Step::Option(Refusal::new(
            ErrorCode::NotFound,
            "no profile in any library of the project's chain has this name; a profile \
             defined only in the model's head is not read here, so give h and b as inputs",
        )));
    };
    let (h, b, faces, section) = match &found.record {
        DefinitionRecord::RectangleProfile { width_mm, height_mm, section, .. } => {
            (*height_mm, *width_mm, true, section)
        }
        DefinitionRecord::SectionProfile { shape, section } => {
            let faces = match shape {
                SectionShape::Parametric(p) => WITH_FACES.contains(&p.family()),
                SectionShape::Custom(_) => false,
            };
            let (width, height) = shape.extent_mm();
            (height, width, faces, section)
        }
        _ => {
            return Err(Step::Option(Refusal::new(
                ErrorCode::InvalidArgument,
                "the designation names no section profile",
            )));
        }
    };
    let library = found.library.map_or_else(|| found.layer.to_owned(), |info| info.id.clone());
    let standard = section.standard.as_deref().unwrap_or("catalogue");
    let place = format!("{standard} {designation} (library {library}, {} layer)", found.layer);
    Ok((h, b, faces, place))
}

/// A JSON object from static keys.
fn object(fields: Vec<(&'static str, Json)>) -> Json {
    Json::Object(fields.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

#[rustfmt::skip]
fn rule_json(rule: &calc::Rule) -> Json {
    let inputs = rule
        .inputs()
        .into_iter()
        .map(|(name, unit, meaning)| {
            object(vec![
                ("name", Json::text(name)),
                ("unit", Json::text(unit)),
                ("meaning", Json::text(meaning)),
            ])
        })
        .collect();
    object(vec![
        ("id", Json::text(rule.id)),
        ("title", Json::text(rule.title)),
        ("basis", basis_json(&rule.basis)),
        ("inputs", Json::Array(inputs)),
    ])
}

#[rustfmt::skip]
fn basis_json(basis: &Basis) -> Json {
    match basis {
        Basis::Geometry { statement } => {
            object(vec![("kind", Json::text("geometry")), ("statement", Json::text(*statement))])
        }
        Basis::Standard { document, edition, clause, retrieved } => object(vec![
            ("kind", Json::text("standard")),
            ("document", Json::text(*document)),
            ("edition", Json::text(*edition)),
            ("clause", Json::text(*clause)),
            ("retrieved", Json::text(*retrieved)),
        ]),
    }
}

fn number(value: f64) -> Result<Json, Step> {
    Json::number(value).map_err(|_| invalid("a value of the reply is not representable"))
}

/// One value as the reply prints it.
#[rustfmt::skip]
fn value_json(value: &Value) -> Result<Json, Step> {
    Ok(match value {
        Value::Scalar(v) => number(*v)?,
        Value::Point([x, y, z]) => {
            Json::Array([x, y, z].into_iter().map(|v| number(*v)).collect::<Result<_, _>>()?)
        }
        Value::Text(t) => Json::text(t.clone()),
    })
}

#[rustfmt::skip]
fn reply_json(reply: &calc::Reply) -> Result<Json, Step> {
    let results = reply.results.iter()
        .map(|r| {
            Ok(object(vec![
                ("name", Json::text(r.name)),
                ("value", value_json(&r.value)?),
                ("unit", Json::text(r.unit)),
                ("formula", Json::text(r.formula)),
            ]))
        })
        .collect::<Result<Vec<Json>, Step>>()?;
    let inputs = reply.inputs.iter()
        .map(|(name, value, source)| {
            let source = source.as_ref().map(|s| Json::text(s.clone())).unwrap_or(Json::Null);
            Ok(object(vec![
                ("name", Json::text(*name)),
                ("value", value_json(value)?),
                ("source", source),
            ]))
        })
        .collect::<Result<Vec<Json>, Step>>()?;
    Ok(object(vec![
        ("outcome", Json::text("calculated")),
        ("rule", Json::text(reply.rule.id)),
        ("basis", basis_json(&reply.rule.basis)),
        ("inputs", Json::Array(inputs)),
        ("results", Json::Array(results)),
    ]))
}

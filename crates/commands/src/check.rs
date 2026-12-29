// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Q03 slices 2–4: collect and check one identified revision (`check-model`).
//!
//! The command is a read: it opens the verified head revision (the committed
//! head at the moment the check starts, named in the reply), re-evaluates its
//! parts with the same kernel path as every other reader, runs the supported
//! checks of `docs/contracts/q03-model-checks-draft-v0.1.md` — the geometric
//! `PART_CLASH` rule, the three completeness rules, the connectivity rules
//! `PART_UNCONNECTED`, `WELD_WITHOUT_CONTACT` and `CONTACT_WITHOUT_CONNECTION`
//! over the recorded inputs, and since slice 4 the corner-cut rules
//! `CORNER_NOT_CUT` and `CORNER_OVERCUT` over the recorded corner-cut
//! requirements — and reports the findings with the whole-scope counts and
//! coverage. Since the slice of issue 858 the derived rule `DERIVED_MISMATCH`
//! judges each recorded derived requirement: what its measure reads of the
//! target's final evaluated body — the extent along a world axis, or a point of
//! it — against the value a recorded calculator rule derived (contract section
//! 15.5). Partial evaluation is explicit: evaluated and unevaluated
//! elements are collected separately and every element of the scope lands in
//! exactly one coverage bucket, so a model that cannot be fully evaluated is
//! never silently green. A model with no recorded requirements still checks
//! everything that does not need them; the coverage paragraph states the
//! applicability of the rule groups that need recorded inputs.
//!
//! `check-calculations` is the audit of the recorded calculations (issue 858, contract section
//! 15.6): the calculator computes every recorded derivation of the scope again, and the derived
//! rule judges each recorded value on its target's final evaluated body, as it does under
//! `check-model`. No other rule runs there.

use crate::plate::Inspection;
use beamcraft_model::error::ErrorCode;
use beamcraft_model::id::ElementId;
use session::Refusal;
use std::collections::BTreeMap;
use steel::engine::check;
use steel::engine::check::{CONTACT_TOLERANCE_MM, ClashState, ElementBody};
use steel::engine::quantity::is_superseded_algorithm;
use steel::engine::transform::placement_to_local;

type Run<T> = Result<T, Refusal>;

/// The supported rule tokens of this slice, in report order.
pub const RULES: [&str; 11] = [
    "PART_CLASH",
    "PART_UNCONNECTED",
    "WELD_WITHOUT_CONTACT",
    "CONTACT_WITHOUT_CONNECTION",
    "CORNER_NOT_CUT",
    "CORNER_OVERCUT",
    "DERIVED_MISMATCH",
    "PART_WITHOUT_MATERIAL",
    "PART_DEGENERATE",
    "QUANTITY_STALE",
    "BOLT_TOO_SHORT",
];

/// The rule tokens of the audit of the recorded calculations, in report order.
pub const CALCULATION_RULES: [&str; 2] = ["DERIVED_VALUE_STALE", "DERIVED_MISMATCH"];

/// A supported repair named by a finding (contract section 9): the command, its
/// arguments and the effect it states. A finding carries a fix only when the intended
/// repair and all its inputs are unambiguous; otherwise the fix is absent with an
/// explanation.
#[derive(Debug, Clone, PartialEq)]
pub struct FixHint {
    /// The repair command.
    pub command: &'static str,
    /// The command's arguments, ready to replay.
    pub arguments: Vec<String>,
    /// What the repair does to the model.
    pub effect: String,
}

/// One finding of the report (`fail` or `unknown`; a pass is no finding).
#[derive(Debug, Clone, PartialEq)]
pub struct Finding {
    /// The rule token.
    pub rule: &'static str,
    /// `fail` or `unknown`.
    pub status: &'static str,
    /// The element ids and labels the finding is about.
    pub elements: Vec<(ElementId, String)>,
    /// What was found.
    pub message: String,
    /// The basis of the result: the geometric identity or the rule reference.
    pub basis: String,
    /// The measured value in millimetres, where the rule measures one.
    pub measured_mm: Option<f64>,
    /// The bound the measurement was compared against, where one applies.
    pub required_mm: Option<f64>,
    /// The tolerance the comparison used, where one applies.
    pub tolerance_mm: Option<f64>,
    /// The named bounds of a range comparison, where one measurement is
    /// judged against several recorded bounds (contract section 8.1).
    pub bounds: Vec<check::NamedBound>,
    /// The mesh approximation bound the measurement read, in millimetres: the
    /// largest chord deviation among the evaluated bodies the measurement
    /// used (contract section 7.2); absent where nothing was measured.
    pub mesh_bound_mm: Option<f64>,
    /// The effective comparison tolerance the comparison applied, in
    /// millimetres: `max(mesh bound, contact tolerance / 2)` (contract
    /// section 7.3); absent where no comparison ran.
    pub effective_tolerance_mm: Option<f64>,
    /// The inputs whose absence kept the check from deciding.
    pub missing_inputs: Vec<&'static str>,
    /// The unambiguous repair, when one exists (contract section 9); absent
    /// with the finding's message explaining what is missing otherwise.
    pub fix: Option<FixHint>,
}

/// One element's coverage bucket: every element of the scope lands in
/// exactly one.
#[derive(Debug, Clone, PartialEq)]
pub enum Bucket {
    /// The supported checks that apply to the element were decided for it.
    Checked,
    /// An established absence: the element is outside the supported checks
    /// (a weld or bolt of a later slice, a deactivated element).
    NotApplicable(&'static str),
    /// The element could not be checked.
    Unknown(&'static str),
}

/// The coverage row of one element.
#[derive(Debug, Clone, PartialEq)]
pub struct Coverage {
    /// The element.
    pub id: ElementId,
    /// The stable kind token of the element (`plate`, `beam`, `column`,
    /// `weld`, ...).
    pub kind: String,
    /// The bucket the element landed in.
    pub bucket: Bucket,
}

/// Per-rule counts over the whole checked scope, not only the returned page.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RuleCounts {
    /// Findings with status `fail`.
    pub fail: usize,
    /// Findings with status `unknown`.
    pub unknown: usize,
}

/// The whole check report for one identified revision.
#[derive(Debug, Clone)]
pub struct CheckReport {
    /// The revision the check identified (the committed head when it started).
    pub revision_id: String,
    /// The scope: the whole model, or one element's subtree.
    pub scope_mode: &'static str,
    /// The scope root when the scope is one element's subtree.
    pub scope_element: Option<ElementId>,
    /// The number of elements in the scope.
    pub scope_elements: usize,
    /// `green`, `red`, or `unknown`: red when a checked applicable rule
    /// fails, otherwise unknown when a requested applicable check could not
    /// complete, otherwise green.
    pub status: &'static str,
    /// The contact tolerance the checks used, reported with every result.
    pub tolerance_mm: f64,
    /// Per-rule counts over the whole scope.
    pub counts: BTreeMap<&'static str, RuleCounts>,
    /// Every element of the scope, in element-id order, in one bucket.
    pub coverage: Vec<Coverage>,
    /// The limitations of the supported set (what is not covered), stating
    /// the applicability of the connectivity rules for this run.
    pub limitations: String,
    /// The total number of findings, before pagination.
    pub findings_total: usize,
    /// One page of findings.
    pub findings: Vec<Finding>,
}

/// Where one recorded derivation landed in the audit of the recorded calculations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordBucket {
    /// The stored value is the one its rule derives from the recorded inputs.
    Recomputed,
    /// Its rule derives another value: one `DERIVED_VALUE_STALE` finding.
    Stale,
    /// Its rule does not answer the record: one `unknown` finding, whose `missing_inputs`
    /// token is carried here.
    Unjudged(&'static str),
}

/// The coverage row of one recorded derivation: every record of the scope lands in exactly
/// one bucket.
#[derive(Debug, Clone, PartialEq)]
pub struct RecordCoverage {
    /// The record.
    pub id: ElementId,
    /// The element whose dimension the record derives.
    pub target: ElementId,
    /// Where the record landed.
    pub bucket: RecordBucket,
}

/// The audit report of one identified revision (`check-calculations`).
#[derive(Debug, Clone)]
pub struct CalculationReport {
    /// The revision the audit identified (the committed head when it started).
    pub revision_id: String,
    /// The scope: the whole model, or one element's subtree.
    pub scope_mode: &'static str,
    /// The scope root when the scope is one element's subtree.
    pub scope_element: Option<ElementId>,
    /// The recorded derived requirements of the scope.
    pub scope_records: usize,
    /// `green`, `red`, or `unknown`: red when a stored value is stale or a body misses its
    /// record, otherwise unknown when a record could not be judged, otherwise green.
    pub status: &'static str,
    /// The contact tolerance the comparisons used, reported with every result.
    pub tolerance_mm: f64,
    /// Per-rule counts over the whole scope.
    pub counts: BTreeMap<&'static str, RuleCounts>,
    /// The records whose stored value is the one their rule derives.
    pub recomputed: usize,
    /// The records whose rule derives another value.
    pub stale: usize,
    /// The records whose rule does not answer.
    pub unjudged: usize,
    /// Every record of the scope, in record order, in one bucket.
    pub records: Vec<RecordCoverage>,
    /// What the audit does not cover.
    pub limitations: String,
    /// The total number of findings, before pagination.
    pub findings_total: usize,
    /// One page of findings.
    pub findings: Vec<Finding>,
}

/// The scope of a check: every element of the model, or the subtree of one element — the
/// element itself, or its assembly, and that assembly's parts — in element-id order.
fn scope_of(inspection: &Inspection, element: Option<ElementId>) -> Run<Vec<ElementId>> {
    let meta = &inspection.elements;
    Ok(match element {
        None => meta.keys().copied().collect(),
        Some(target) => {
            if !meta.contains_key(&target) {
                return Err(Refusal::new(
                    ErrorCode::NotFound,
                    "the checked revision has no such element",
                ));
            }
            let root = meta.get(&target).and_then(|m| m.part_of).unwrap_or(target);
            meta.iter()
                .filter(|(id, m)| **id == root || m.part_of == Some(root))
                .map(|(id, _)| *id)
                .collect()
        }
    })
}

/// The world body of one part of the checked revision; a body the kernel cannot place is
/// `None`.
fn body_of(inspection: &Inspection, id: &ElementId, plate: bool) -> Option<ElementBody> {
    if plate {
        inspection
            .plates
            .iter()
            .find(|r| r.authored.id == *id)
            .and_then(|r| ElementBody::of_plate(r).ok())
    } else {
        inspection
            .members
            .iter()
            .find(|r| r.authored.id == *id)
            .and_then(|r| ElementBody::of_member(r).ok())
    }
}

/// The per-rule counts of the findings, one entry for each supported rule.
fn rule_counts(rules: &[&'static str], findings: &[Finding]) -> BTreeMap<&'static str, RuleCounts> {
    let mut counts: BTreeMap<&'static str, RuleCounts> =
        rules.iter().map(|r| (*r, RuleCounts::default())).collect();
    for finding in findings {
        if let Some(entry) = counts.get_mut(finding.rule) {
            if finding.status == "fail" {
                entry.fail += 1;
            } else {
                entry.unknown += 1;
            }
        }
    }
    counts
}

/// `red` when a finding fails, otherwise `unknown` when a finding or `unknown_elements` stays
/// undecided, otherwise `green`.
fn status_of(findings: &[Finding], unknown_elements: usize) -> &'static str {
    if findings.iter().any(|f| f.status == "fail") {
        "red"
    } else if unknown_elements > 0 || findings.iter().any(|f| f.status == "unknown") {
        "unknown"
    } else {
        "green"
    }
}

/// The limitations paragraph of the supported set, stating what the run
/// covered and the applicability of the connectivity rules: with no joint
/// intent they are not applicable for any element — an established absence
/// (contract section 5), which the coverage of every report names.
fn limitations_text(inputs: &check::RecordedInputs) -> String {
    let connectivity = match &inputs.intent {
        None => "no joint intent is recorded, so the connectivity rules \
                 (PART_UNCONNECTED, WELD_WITHOUT_CONTACT, CONTACT_WITHOUT_CONNECTION) are \
                 not applicable for any element"
            .to_owned(),
        Some(intent) => format!(
            "the connectivity rules ran under the declared joint intent with {} \
             declared connections; recorded gap requirements judge only the connections \
             they name and a declared weld connection without one stays unknown \
             (no_supported_rule)",
            intent.connections.len(),
        ),
    };
    let corner = match inputs.corner_cuts.len() {
        0 => "no corner-cut requirement is recorded, so the corner-cut rules \
              (CORNER_NOT_CUT, CORNER_OVERCUT) are not applicable for any element"
            .to_owned(),
        count => format!(
            "the corner-cut rules ran over {count} recorded requirement(s), each judged \
             at the corner re-derived from the final evaluated geometry against its \
             recorded neighbours; a requirement whose target or corner does not resolve \
             stays unknown (target_unresolved); the dependent weld-clearance judgement \
             (contract 4.4) rides the corner token for a requirement only where a \
             validated weld's path passes the derived corner, and is not applicable for \
             a requirement when no weld sits between its recorded neighbours"
        ),
    };
    let derived = match inputs.derived.len() {
        0 => "no derived requirement is recorded, so the derived rule (DERIVED_MISMATCH) is \
              not applicable for any element"
            .to_owned(),
        count => format!(
            "the derived rule ran over {count} recorded requirement(s), each judging what its \
             measure reads of its target's final evaluated body — the extent along a recorded \
             world axis, or a point of it: the end of a member's axis, or a top or underside \
             surface on a vertical line — against the value its recorded calculator rule \
             derived; a target that does not resolve stays unknown (target_unresolved), a \
             point the body does not give stays unknown (measure_unresolved), and the recorded \
             value is the requirement, which the check does not recompute"
        ),
    };
    format!(
        "the supported set covers the geometric clash rule, the completeness rules, the bolt \
         length rule over the placed bolt groups whose parts can be measured, the \
         connectivity rules under recorded joint intent, the corner-cut rules under recorded \
         requirements and the derived rule under recorded derived requirements; \
         {connectivity}; {corner}; {derived}; weld adequacy is not validated, \
         welds and bolt groups are not clash subjects yet, lofted plates and bent plates \
         outside the evaluated sets are not re-evaluated here, and the checks decide \
         contact and clearance, not structural adequacy"
    )
}

/// Checks one identified revision: the verified head of the store, or a
/// caller that already opened one passes the inspection it read. `inputs`
/// carries the recorded inputs of the run (contract sections 4-5): the joint
/// intent, the recorded gap requirements and the weld facts; a caller
/// without recorded inputs passes the default, and the connectivity rules
/// stay not applicable for every element.
///
/// `element` narrows the scope to that element's subtree (the element and the
/// parts of its assembly). `offset` and `limit` paginate the findings only;
/// the status, counts and coverage always cover the whole scope.
pub fn check_model(
    inspection: &Inspection,
    inputs: &check::RecordedInputs,
    element: Option<ElementId>,
    offset: usize,
    limit: usize,
) -> Run<CheckReport> {
    let revision_id = inspection.revision.revision_id.clone();
    let meta = &inspection.elements;
    let scope = scope_of(inspection, element)?;
    let in_scope = |id: &ElementId| scope.binary_search(id).is_ok();
    let scope_elements = scope.len();

    // The evaluated parts in world coordinates, and the explicit remainder.
    let mut bodies: Vec<ElementBody> = Vec::new();
    let mut coverage = Vec::new();
    let mut findings: Vec<Finding> = Vec::new();
    let mut unknown_elements = 0usize;
    let mut covered: std::collections::BTreeSet<ElementId> = std::collections::BTreeSet::new();

    // Every finding is kept: the counts and the total below cover the whole
    // scope, and only the returned page is a slice of this list.
    let mut push = |finding: Finding| {
        findings.push(finding);
    };

    // The parts the checks run on, in element-id order, with their
    // completeness verdicts.
    let mut parts: Vec<(ElementId, String, &'static str)> = Vec::new();
    for record in &inspection.plates {
        parts.push((record.authored.id, record.authored.name.clone(), "plate"));
    }
    for record in &inspection.members {
        let kind = match record.authored.kind {
            steel::model::command::MemberKind::Beam => "beam",
            steel::model::command::MemberKind::Column => "column",
        };
        parts.push((record.authored.id, record.authored.name.clone(), kind));
    }
    parts.sort();
    parts.dedup();
    let part_ids: std::collections::BTreeSet<ElementId> = parts.iter().map(|p| p.0).collect();

    for (id, name, kind) in &parts {
        if !in_scope(id) {
            continue;
        }
        if meta.get(id).is_some_and(|m| m.deactivated) {
            covered.insert(*id);
            coverage.push(Coverage {
                id: *id,
                kind: (*kind).to_owned(),
                bucket: Bucket::NotApplicable("deactivated"),
            });
            continue;
        }
        // The world body; a body the kernel cannot place stays explicit.
        let body = body_of(inspection, id, *kind == "plate");
        let Some(body) = body else {
            covered.insert(*id);
            coverage.push(Coverage {
                id: *id,
                kind: (*kind).to_owned(),
                bucket: Bucket::Unknown("body_not_placeable"),
            });
            unknown_elements += 1;
            continue;
        };
        bodies.push(body);
        // PART_WITHOUT_MATERIAL: the part lacks a material, so its mass is
        // unknown (rule basis: the completeness rule of the contract 2.1).
        if !material_of(inspection, id) {
            push(Finding {
                rule: "PART_WITHOUT_MATERIAL",
                status: "fail",
                elements: vec![(*id, name.clone())],
                message: "the part has no material, so its mass is unknown".into(),
                basis: "completeness rule PART_WITHOUT_MATERIAL (contract 2.1)".into(),
                measured_mm: None,
                required_mm: None,
                tolerance_mm: None,
                bounds: Vec::new(),
                mesh_bound_mm: None,
                effective_tolerance_mm: None,
                missing_inputs: Vec::new(),
                fix: None,
            });
        }
        covered.insert(*id);
        coverage.push(Coverage {
            id: *id,
            kind: (*kind).to_owned(),
            bucket: Bucket::Checked,
        });
    }

    // PART_CLASH over the evaluated pairs, streamed: the pairs are visited
    // in place and pruned by the cached corner extents, never materialized
    // (a store at the engine's element cap would not fit them in memory).
    // The bounds prefilter stays on this thread (it costs microseconds over
    // the whole model); the exact verdicts are the cost that dominates a
    // write reply at scale (issue 865), so they run on a bounded pool of
    // scoped threads over fixed chunks. The chunk is small, because a pair
    // verdict can cost tens of milliseconds on overlapping bodies and the
    // per-chunk pieces should stay near-balanced across the workers; on a
    // model whose bounds never overlap the chunk never fills and nothing
    // spawns. Each verdict lands in a slot of its chunk and the findings
    // below are pushed back in chunk order, so the report is identical to
    // the serial walk, element by element.
    const CLASH_CHUNK: usize = 64;
    let verdict_threads = std::thread::available_parallelism()
        .map_or(1usize, std::num::NonZeroUsize::get)
        .max(1);
    let mut chunk: Vec<(usize, usize)> = Vec::new();
    let flush =
        |chunk: &[(usize, usize)], bodies: &[ElementBody], push: &mut dyn FnMut(Finding)| {
            let mut verdicts: Vec<Option<check::ClashOutcome>> = Vec::new();
            if chunk.len() > 1 && verdict_threads > 1 {
                verdicts.resize(chunk.len(), None);
                let workers = verdict_threads.min(chunk.len());
                std::thread::scope(|scope| {
                    let size = chunk.len().div_ceil(workers);
                    let mut at = 0usize;
                    let mut slots: &mut [Option<check::ClashOutcome>] = &mut verdicts;
                    while at < chunk.len() && !slots.is_empty() {
                        let take = size.min(chunk.len() - at);
                        let Some(piece) = chunk.get(at..at + take) else {
                            break;
                        };
                        let (piece_slots, rest_slots) = slots.split_at_mut(take);
                        slots = rest_slots;
                        at += take;
                        scope.spawn(move || {
                            for (position, (ai, bi)) in piece.iter().enumerate() {
                                let Some(a) = bodies.get(*ai) else {
                                    continue;
                                };
                                let Some(b) = bodies.get(*bi) else {
                                    continue;
                                };
                                if let Some(slot) = piece_slots.get_mut(position) {
                                    *slot = check::clash_verdict(a, b, CONTACT_TOLERANCE_MM).ok();
                                }
                            }
                        });
                    }
                });
            } else {
                verdicts.extend(chunk.iter().map(|(ai, bi)| {
                    bodies
                        .get(*ai)
                        .zip(bodies.get(*bi))
                        .and_then(|(a, b)| check::clash_verdict(a, b, CONTACT_TOLERANCE_MM).ok())
                }));
            }
            for (position, (ai, bi)) in chunk.iter().enumerate() {
                let Some(a) = bodies.get(*ai) else {
                    continue;
                };
                let Some(b) = bodies.get(*bi) else {
                    continue;
                };
                let Some(outcome) = verdicts.get(position).and_then(|v| *v) else {
                    push(Finding {
                        rule: "PART_CLASH",
                        status: "unknown",
                        elements: vec![(a.id, a.name.clone()), (b.id, b.name.clone())],
                        message: "the contact decision could not be completed for this pair".into(),
                        basis: "geometric identity: solid interior overlap".into(),
                        measured_mm: None,
                        required_mm: None,
                        tolerance_mm: Some(CONTACT_TOLERANCE_MM),
                        bounds: Vec::new(),
                        mesh_bound_mm: None,
                        effective_tolerance_mm: None,
                        missing_inputs: vec!["unresolved contact predicates"],
                        fix: None,
                    });
                    continue;
                };
                push_clash_finding(a, b, outcome, push);
            }
        };
    for index in 0..bodies.len() {
        let Some(a) = bodies.get(index) else {
            break;
        };
        for (offset, b) in bodies.iter().enumerate().skip(index + 1) {
            if !pair_bounds_overlap(a, b) {
                continue;
            }
            chunk.push((index, offset));
            if chunk.len() == CLASH_CHUNK {
                flush(&chunk, &bodies, &mut push);
                chunk.clear();
            }
        }
    }
    if !chunk.is_empty() {
        flush(&chunk, &bodies, &mut push);
    }

    // The connectivity rules over the recorded inputs (contract sections
    // 2.1 and 5). With no recorded joint intent they produce nothing — an
    // established absence the coverage paragraph names; with intent, each
    // declared connection is judged and every finding carries the element
    // labels of its parts.
    // The model's element vocabulary: a declared member absent from it is the
    // unresolved ghost, while one the model carries but the checked scope
    // omits is simply outside the scope (a subtree check of one joint member
    // never reports findings about its other members).
    let model_elements: Vec<ElementId> = inspection.elements.keys().copied().collect();
    for finding in check::connectivity_findings(
        inputs,
        &bodies,
        &scope,
        &model_elements,
        CONTACT_TOLERANCE_MM,
    ) {
        push(recorded_finding(finding, inspection));
    }

    // The corner-cut rules over the recorded corner-cut requirements (contract
    // sections 2.1, 4.1 and 7.3). With no recorded requirement they produce nothing —
    // an established absence the coverage paragraph names. Each resolved requirement
    // is judged at the corner re-derived from the final evaluated geometry, and its
    // finding may carry the one unambiguous repair the contract allows: setting the
    // required chamfer at the authored corner vertex.
    for corner in check::corner_cut_findings(
        inputs,
        &bodies,
        &inspection.plates,
        &scope,
        &model_elements,
        CONTACT_TOLERANCE_MM,
    ) {
        let fix = corner_fix(&corner, inspection);
        let mut finding = recorded_finding(corner.finding, inspection);
        finding.fix = fix;
        push(finding);
    }

    // The derived rule over the recorded derived requirements (contract section
    // 15.5). With no recorded requirement it produces nothing — an established absence
    // the coverage paragraph names. The recorded value is the requirement: a finding
    // carries the rule, the inputs and both values, and no fix, because whether the
    // geometry or the inputs are wrong is not the check's to decide.
    for finding in check::derived_findings(
        inputs,
        &bodies,
        &scope,
        &model_elements,
        CONTACT_TOLERANCE_MM,
    ) {
        push(recorded_finding(finding, inspection));
    }

    // PART_DEGENERATE over the established degenerate states, and the
    // explicit unknown bucket of every unevaluated part.
    for unsupported in &inspection.unsupported_plates {
        if !in_scope(&unsupported.authored.id) {
            continue;
        }
        let name = unsupported.authored.name.clone();
        let id = unsupported.authored.id;
        if unsupported.degenerate {
            push(Finding {
                rule: "PART_DEGENERATE",
                status: "fail",
                elements: vec![(id, name.clone())],
                message: format!("the part is degenerate: {}", unsupported.reason),
                basis: "completeness rule PART_DEGENERATE (contract 2.1)".into(),
                measured_mm: None,
                required_mm: None,
                tolerance_mm: None,
                bounds: Vec::new(),
                mesh_bound_mm: None,
                effective_tolerance_mm: None,
                missing_inputs: Vec::new(),
                fix: None,
            });
        }
        covered.insert(id);
        coverage.push(Coverage {
            id,
            kind: "plate".to_owned(),
            bucket: Bucket::Unknown("geometry_unsupported"),
        });
        unknown_elements += 1;
    }

    // QUANTITY_STALE over the existing assessments. A stale record is an
    // accepted snapshot for a grid-bound member (its stored values lag until
    // the release re-materializes them) and for a superseded algorithm the
    // engine recomputes; any other stale value is an integrity failure.
    let bound_members: std::collections::BTreeSet<ElementId> = inspection
        .members
        .iter()
        .filter(|r| r.authored.follow.is_some())
        .map(|r| r.authored.id)
        .collect();
    for (id, report) in &inspection.quantities {
        if !in_scope(id) {
            continue;
        }
        let stale_volume = report.assessment.volume.as_str() == "stale";
        let stale_mass = report.assessment.mass.as_str() == "stale";
        if !stale_volume && !stale_mass {
            continue;
        }
        let superseded = report
            .stored
            .as_ref()
            .is_some_and(|s| is_superseded_algorithm(&s.algorithm));
        let accepted = superseded || bound_members.contains(id);
        let sides = match (stale_volume, stale_mass) {
            (true, true) => "volume and mass",
            (true, false) => "volume",
            _ => "mass",
        };
        push(Finding {
            rule: "QUANTITY_STALE",
            status: if accepted { "unknown" } else { "fail" },
            elements: vec![(
                *id,
                id_name(id, inspection).unwrap_or_else(|| id.to_string()),
            )],
            message: format!(
                "the stored {sides} of the element is stale ({})",
                if accepted {
                    "an accepted snapshot the product recomputes or re-materializes"
                } else {
                    "an integrity failure: the stored record disagrees with the inputs"
                }
            ),
            basis: "existing quantity assessment (P04), reused (contract 2.1)".into(),
            measured_mm: None,
            required_mm: None,
            tolerance_mm: None,
            bounds: Vec::new(),
            mesh_bound_mm: None,
            effective_tolerance_mm: None,
            missing_inputs: Vec::new(),
            fix: None,
        });
    }

    // BOLT_TOO_SHORT: the length each placed group has against the pack it clamps now.
    for short in &inspection.short_bolts {
        if !in_scope(&short.id) || meta.get(&short.id).is_some_and(|m| m.deactivated) {
            continue;
        }
        push(Finding {
            rule: "BOLT_TOO_SHORT",
            status: "fail",
            elements: vec![(short.id, short.name.clone())],
            message: format!(
                "the bolts are {:.1} mm long and the pack they clamp needs {:.1} mm, so the nut \
                 does not reach the thread; choose a longer bolt",
                short.length_mm, short.required_mm
            ),
            basis: "geometric identity: head, washers, clamped pack, nut and thread protrusion"
                .into(),
            measured_mm: Some(short.length_mm),
            required_mm: Some(short.required_mm),
            tolerance_mm: None,
            bounds: Vec::new(),
            mesh_bound_mm: None,
            effective_tolerance_mm: None,
            missing_inputs: Vec::new(),
            fix: None,
        });
    }

    // The coverage of every other scope element: established absences of the
    // supported set are named, never silently skipped, and a solid part the
    // checks cannot evaluate stays unknown — non-applicability must be
    // established, not used to hide missing inputs (contract sections 6 and
    // 8.1).
    for id in &scope {
        if part_ids.contains(id) || covered.contains(id) {
            continue;
        }
        let kind = meta
            .get(id)
            .map(|m| m.kind.clone())
            .unwrap_or_else(|| "unknown".to_owned());
        let bucket = if meta.get(id).is_some_and(|m| m.deactivated) {
            Bucket::NotApplicable("deactivated")
        } else {
            match kind.as_str() {
                // Every plate-form element reaching this loop is a real part
                // the check has no evaluated body for: a lofted plate, or a
                // future part form outside the evaluated sets. Its geometry
                // is unsupported here, so the model is unknown, not green.
                "plate" => {
                    unknown_elements += 1;
                    Bucket::Unknown("geometry_unsupported")
                }
                // Welds and bolt groups are connection elements; the report's
                // limitations paragraph names them as future clash subjects.
                "connection" => Bucket::NotApplicable("not_a_clash_subject_yet"),
                // Records, assemblies, annotations, grids, constructions and
                // references are not model parts and never become check
                // subjects — an established absence, not a hidden input.
                _ => Bucket::NotApplicable("not_a_part"),
            }
        };
        covered.insert(*id);
        coverage.push(Coverage {
            id: *id,
            kind,
            bucket,
        });
    }
    coverage.sort_by_key(|row| row.id);

    // The rule counts over the whole scope, and the overall status.
    let counts = rule_counts(&RULES, &findings);
    let status = status_of(&findings, unknown_elements);
    let findings_total = findings.len();
    let page = findings
        .into_iter()
        .skip(offset)
        .take(limit)
        .collect::<Vec<_>>();
    Ok(CheckReport {
        revision_id,
        scope_mode: if element.is_some() {
            "element_subtree"
        } else {
            "model"
        },
        scope_element: element,
        scope_elements,
        status,
        tolerance_mm: CONTACT_TOLERANCE_MM,
        counts,
        coverage,
        limitations: limitations_text(inputs),
        findings_total,
        findings: page,
    })
}

/// The limitations paragraph of the audit: what it ran, what it leaves to `check-model`, and
/// what it cannot list.
fn audit_limitations(scope_records: usize) -> String {
    let records = if scope_records == 0 {
        "no derived requirement is in the scope, so nothing was recomputed or judged"
    } else {
        "each of them was recomputed by its recorded rule over its recorded inputs and judged \
         on its target's final evaluated body"
    };
    format!(
        "the audit covers the recorded derived requirements of the scope; {records}; no clash, \
         completeness, connectivity or corner-cut rule runs here, which check-model gives; a \
         dimension with no record is not listed; a stale value is reported and never replaced; \
         the audit detects, it does not block export or publication, and a green audit is not a \
         structural design approval"
    )
}

/// Audits the recorded calculations of one identified revision (`check-calculations`, issue 858,
/// contract section 15.6). Every recorded derived requirement of the scope is computed again by
/// its recorded rule over its recorded inputs, and its value is judged on the target's final
/// evaluated body as [`check_model`] judges it. No other rule runs. `element`, `offset` and
/// `limit` mean what they mean there.
pub fn check_calculations(
    inspection: &Inspection,
    inputs: &check::RecordedInputs,
    element: Option<ElementId>,
    offset: usize,
    limit: usize,
) -> Run<CalculationReport> {
    let revision_id = inspection.revision.revision_id.clone();
    let scope = scope_of(inspection, element)?;
    let model_elements: Vec<ElementId> = inspection.elements.keys().copied().collect();
    let judged = |requirement: &check::DerivedRequirement| {
        check::judged(&requirement.target, &scope, &model_elements)
    };
    // The world bodies of the audited records' targets, for the measures of the derived rule. A
    // deactivated target has none, and its records stay unknown, as under `check_model`.
    let targets: std::collections::BTreeSet<ElementId> = inputs
        .derived
        .iter()
        .filter(|(_, requirement)| judged(requirement))
        .map(|(_, requirement)| requirement.target)
        .collect();
    let deactivated = |id: &ElementId| {
        inspection
            .elements
            .get(id)
            .is_some_and(|meta| meta.deactivated)
    };
    let bodies: Vec<ElementBody> = targets
        .iter()
        .filter(|target| !deactivated(target))
        .filter_map(|target| {
            body_of(inspection, target, true).or_else(|| body_of(inspection, target, false))
        })
        .collect();
    // What the rule derives now, then what the body measures against it. A finding about a
    // stored value (`DERIVED_VALUE_STALE`) names the target and then its record, which places
    // that record in one bucket below. A `DERIVED_MISMATCH` finding is the derived rule's own,
    // as under `check_model`: the target alone, with the record in its basis.
    let mut findings: Vec<Finding> = check::stored_value_findings(inputs, &scope, &model_elements)
        .into_iter()
        .map(|finding| audited_finding(finding, inspection))
        .collect();
    findings.extend(
        check::derived_findings(
            inputs,
            &bodies,
            &scope,
            &model_elements,
            CONTACT_TOLERANCE_MM,
        )
        .into_iter()
        .map(|finding| recorded_finding(finding, inspection)),
    );
    let buckets: BTreeMap<ElementId, RecordBucket> = findings
        .iter()
        .filter(|finding| finding.rule == "DERIVED_VALUE_STALE")
        .filter_map(|finding| {
            let bucket = if finding.status == "fail" {
                RecordBucket::Stale
            } else {
                RecordBucket::Unjudged(finding.missing_inputs.first().copied()?)
            };
            Some((finding.elements.last()?.0, bucket))
        })
        .collect();
    let records: Vec<RecordCoverage> = inputs
        .derived
        .iter()
        .filter(|(_, requirement)| judged(requirement))
        .map(|(record, requirement)| RecordCoverage {
            id: *record,
            target: requirement.target,
            bucket: buckets
                .get(record)
                .copied()
                .unwrap_or(RecordBucket::Recomputed),
        })
        .collect();
    let stale = records
        .iter()
        .filter(|row| row.bucket == RecordBucket::Stale)
        .count();
    let unjudged = records
        .iter()
        .filter(|row| matches!(row.bucket, RecordBucket::Unjudged(_)))
        .count();
    let scope_records = records.len();
    let status = status_of(&findings, 0);
    let counts = rule_counts(&CALCULATION_RULES, &findings);
    let findings_total = findings.len();
    let page = findings
        .into_iter()
        .skip(offset)
        .take(limit)
        .collect::<Vec<_>>();
    Ok(CalculationReport {
        revision_id,
        scope_mode: if element.is_some() {
            "element_subtree"
        } else {
            "model"
        },
        scope_element: element,
        scope_records,
        status,
        tolerance_mm: CONTACT_TOLERANCE_MM,
        counts,
        recomputed: scope_records - stale - unjudged,
        stale,
        unjudged,
        records,
        limitations: audit_limitations(scope_records),
        findings_total,
        findings: page,
    })
}

/// A finding about a stored value as the report carries it: an element the checked revision
/// names by a label keeps it, so the record shows its own beside its target.
fn audited_finding(finding: check::ConnectivityFinding, inspection: &Inspection) -> Finding {
    let mut finding = recorded_finding(finding, inspection);
    for (id, name) in &mut finding.elements {
        if let Some(label) = inspection
            .elements
            .get(id)
            .and_then(|meta| meta.name.clone())
        {
            *name = label;
        }
    }
    finding
}

/// The PART_CLASH finding of one decided pair: the serial walk pushed it right
/// after the verdict, and the chunked pool pushes it from the same position.
fn push_clash_finding(
    a: &ElementBody,
    b: &ElementBody,
    outcome: check::ClashOutcome,
    push: &mut dyn FnMut(Finding),
) {
    match outcome.state {
        ClashState::Clear => {}
        ClashState::Indeterminate => {
            let depth_text = outcome.measured_mm.map_or_else(
                || "the measured depth is unmeasured".to_owned(),
                |m| format!("the measured depth {m:.3} mm sits at the tolerance band edge"),
            );
            push(Finding {
                rule: "PART_CLASH",
                status: "unknown",
                elements: vec![(a.id, a.name.clone()), (b.id, b.name.clone())],
                message: format!(
                    "the parts overlap ({}) but {}, so the pair stays undecidable",
                    outcome.contact, depth_text,
                ),
                basis: "geometric identity: solid interior overlap".into(),
                measured_mm: outcome.measured_mm,
                required_mm: Some(CONTACT_TOLERANCE_MM),
                tolerance_mm: Some(CONTACT_TOLERANCE_MM),
                bounds: Vec::new(),
                mesh_bound_mm: Some(outcome.mesh_bound_mm),
                effective_tolerance_mm: Some(outcome.delta_mm),
                missing_inputs: vec!["indeterminate"],
                fix: None,
            });
        }
        ClashState::Penetrated => {
            push(Finding {
                rule: "PART_CLASH",
                status: "fail",
                elements: vec![(a.id, a.name.clone()), (b.id, b.name.clone())],
                message: format!(
                    "the parts penetrate each other ({}) beyond the contact tolerance",
                    outcome.contact,
                ),
                basis: "geometric identity: solid interior overlap".into(),
                measured_mm: outcome.measured_mm,
                required_mm: Some(CONTACT_TOLERANCE_MM),
                tolerance_mm: Some(CONTACT_TOLERANCE_MM),
                bounds: Vec::new(),
                mesh_bound_mm: Some(outcome.mesh_bound_mm),
                effective_tolerance_mm: Some(outcome.delta_mm),
                missing_inputs: Vec::new(),
                fix: None,
            });
        }
    }
}

fn material_of(inspection: &Inspection, id: &ElementId) -> bool {
    inspection
        .plates
        .iter()
        .any(|r| r.authored.id == *id && r.authored.material.is_some())
        || inspection
            .members
            .iter()
            .any(|r| r.authored.id == *id && r.authored.material.is_some())
}

/// A finding of the engine's recorded-input rules as the report carries it: the engine's
/// finding with the element labels of the checked revision, and no fix.
fn recorded_finding(finding: check::ConnectivityFinding, inspection: &Inspection) -> Finding {
    Finding {
        elements: finding
            .elements
            .iter()
            .map(|id| {
                (
                    *id,
                    id_name(id, inspection).unwrap_or_else(|| id.to_string()),
                )
            })
            .collect(),
        rule: finding.rule,
        status: finding.status,
        message: finding.message,
        basis: finding.basis,
        measured_mm: finding.measured_mm,
        required_mm: finding.required_mm,
        tolerance_mm: finding.tolerance_mm,
        bounds: finding.bounds,
        mesh_bound_mm: finding.mesh_bound_mm,
        effective_tolerance_mm: finding.delta_mm,
        missing_inputs: finding.missing_inputs,
        fix: None,
    }
}

/// The one unambiguous repair a `CORNER_NOT_CUT` finding may carry (contract section
/// 9): `set-plate-corner` with the required chamfer at the authored vertex the derived
/// corner maps back to — the derived corner is a kept sharp contour point, so the
/// vertex must exist at it. Offered only when the vertex's existing treatment is absent
/// or a chamfer (a rounding is not an equivalent repair), the adjacent vertices carry
/// no treatments (so the chamfer's fit is plain), the corner really turns, and the
/// required leg fits both adjacent edges. Everything else needs contour
/// reconstruction or a decision the harness does not make: no fix.
fn corner_fix(corner: &check::CornerCutFinding, inspection: &Inspection) -> Option<FixHint> {
    let finding = &corner.finding;
    // The dependent weld-clearance finding (contract 4.4) never carries a fix: a
    // larger cut and a smaller weld both repair it, and the chamfer of the weld leg
    // can overcut the recorded requirement (#723).
    if corner.clearance || finding.rule != "CORNER_NOT_CUT" || finding.status != "fail" {
        return None;
    }
    let rib = finding.elements.first()?;
    let corner_point = corner.corner_point_mm?;
    let plate = inspection.plates.iter().find(|p| p.authored.id == *rib)?;
    // A plane cut (A03) already removes material the authored contour keeps: setting
    // the chamfer at the vertex would not produce the required final shape, so it is
    // not a safe complete repair (contract section 9) and the fix stays absent.
    if !plate.authored.cuts.is_empty() {
        return None;
    }
    let local = placement_to_local(&plate.authored.placement, corner_point);
    // The authored vertex at the derived corner: its kept sharp point maps back
    // exactly. Two matches would be an ambiguous mapping.
    let count = plate.authored.contour_points_mm.len();
    let mut vertex: Option<usize> = None;
    for (index, point) in plate.authored.contour_points_mm.iter().enumerate() {
        if (point[0] - local[0]).abs() <= 1e-6 && (point[1] - local[1]).abs() <= 1e-6 {
            if vertex.is_some() {
                return None;
            }
            vertex = Some(index);
        }
    }
    let vertex = vertex?;
    let treatment_at = |index: usize| {
        plate
            .authored
            .corners
            .iter()
            .find(|c| c.vertex == index)
            .map(|c| &c.treatment)
    };
    match treatment_at(vertex) {
        None | Some(steel::model::command::CornerTreatment::Chamfer { .. }) => {}
        // A rounding with equal setbacks is not an equivalent repair (contract 9).
        Some(_) => return None,
    }
    let prev = (vertex + count - 1) % count;
    let next = (vertex + 1) % count;
    if treatment_at(prev).is_some() || treatment_at(next).is_some() {
        return None;
    }
    let xy = |i: usize| -> Option<[f64; 2]> {
        plate
            .authored
            .contour_points_mm
            .get(i)
            .map(|p| [p[0], p[1]])
    };
    let v = xy(vertex)?;
    let previous = xy(prev)?;
    let next_point = xy(next)?;
    let unit = |from: [f64; 2], to: [f64; 2]| -> Option<[f64; 2]> {
        let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
        let len = (dx * dx + dy * dy).sqrt();
        if len > 0.0 && len.is_finite() {
            Some([dx / len, dy / len])
        } else {
            None
        }
    };
    let arriving = unit(previous, v)?;
    let leaving = unit(v, next_point)?;
    // A treatment applies only to a corner that really turns (the same near-exact
    // guard the corner evaluation keeps).
    let cross = arriving[0] * leaving[1] - arriving[1] * leaving[0];
    if cross.abs() <= 1e-12 {
        return None;
    }
    let edge_len = |from: [f64; 2], to: [f64; 2]| -> f64 {
        ((to[0] - from[0]).powi(2) + (to[1] - from[1]).powi(2)).sqrt()
    };
    let required = finding.required_mm?;
    // The fit rule of the corner evaluation: the consumed lengths at the two ends of
    // one edge must stay below the edge length; the adjacent slots are empty here, so
    // the required leg alone must fit each adjacent edge.
    if required >= edge_len(previous, v) || required >= edge_len(v, next_point) {
        return None;
    }
    Some(FixHint {
        command: "set-plate-corner",
        arguments: vec![
            "--id".into(),
            rib.to_string(),
            "--vertex".into(),
            vertex.to_string(),
            "--corner".into(),
            format!("chamfer:{required}"),
        ],
        effect: format!(
            "sets a chamfer of {required} mm on both legs at the corner vertex, which \
             produces the required final shape"
        ),
    })
}

/// The cheap world-bounds overlap of two bodies, before the exact decision.
fn pair_bounds_overlap(a: &ElementBody, b: &ElementBody) -> bool {
    a.bounds_overlap(b)
}

/// The label of an evaluated part, or nothing.
fn id_name(id: &ElementId, inspection: &Inspection) -> Option<String> {
    inspection
        .plates
        .iter()
        .find(|r| r.authored.id == *id)
        .map(|r| r.authored.name.clone())
        .or_else(|| {
            inspection
                .members
                .iter()
                .find(|r| r.authored.id == *id)
                .map(|r| r.authored.name.clone())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_supported_rules_are_the_slice_scope() {
        assert_eq!(RULES.len(), 11);
        assert_eq!(RULES[0], "PART_CLASH");
        assert_eq!(RULES[1], "PART_UNCONNECTED");
        assert_eq!(RULES[2], "WELD_WITHOUT_CONTACT");
        assert_eq!(RULES[3], "CONTACT_WITHOUT_CONNECTION");
        assert_eq!(RULES[4], "CORNER_NOT_CUT");
        assert_eq!(RULES[5], "CORNER_OVERCUT");
        assert_eq!(RULES[6], "DERIVED_MISMATCH");
    }

    #[test]
    fn the_limitations_name_the_derived_rule_in_both_cases() {
        let none = limitations_text(&check::RecordedInputs::default());
        assert!(
            none.contains(
                "no derived requirement is recorded, so the derived rule \
                           (DERIVED_MISMATCH) is not applicable"
            ),
            "{none}"
        );
        let one = limitations_text(&check::RecordedInputs {
            derived: vec![(
                ElementId::parse("019a7bf0-0000-7000-8000-0000000000f0").unwrap(),
                check::DerivedRequirement {
                    target: ElementId::parse("019a7bf0-0000-7000-8000-000000000001").unwrap(),
                    rule: "section-frame".to_owned(),
                    inputs: vec!["h=180".to_owned()],
                    result: "x_extent_mm".to_owned(),
                    measure: check::DerivedMeasure::Extent {
                        axis: check::ExtentAxis::X,
                        required_mm: 140.0,
                    },
                    tolerance_mm: 1.0,
                    read_from: "catalogue".to_owned(),
                },
            )],
            ..check::RecordedInputs::default()
        });
        assert!(
            one.contains("the derived rule ran over 1 recorded requirement"),
            "{one}"
        );
    }

    #[test]
    fn the_audit_counts_two_rules_and_names_what_it_leaves_to_check_model() {
        assert_eq!(
            CALCULATION_RULES,
            ["DERIVED_VALUE_STALE", "DERIVED_MISMATCH"]
        );
        let empty = audit_limitations(0);
        assert!(
            empty.contains("no derived requirement is in the scope"),
            "{empty}"
        );
        let some = audit_limitations(4);
        for part in [
            "no clash, completeness, connectivity or corner-cut rule runs here",
            "a dimension with no record is not listed",
        ] {
            assert!(some.contains(part), "{part} is missing from {some}");
        }
    }
}

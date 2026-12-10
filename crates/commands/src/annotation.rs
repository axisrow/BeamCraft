// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! D06 headless annotation creation, listing and binding resolution, through the same atomic
//! revision pipeline as the construction object commands.
use crate::assembly::read_prims;
use crate::attribute::attr_model_of;
use crate::plate::{check_footprint, inspect, inspect_revision, prior_op_with, replay_summary};
use crate::publication::{PublishRequest, changed_layers, publish_revision};
use beamcraft_engine::footprint::Footprint;
use beamcraft_host::revision::{CommitHook, CommitOutcome, RevisionError, RevisionStore};
use beamcraft_layer_engine::authored::{
    Change, Element, Prepare, Shape, annotation as storage, schema_identity, validate_layers,
};
use beamcraft_layer_engine::{Control, OpenRequest, Prim, Reader};
use beamcraft_model::annotation::{
    Annotation, AnnotationPayload, CreateAnnotation, FeatureRef, MAX_FEATURE_REF_BYTES,
};
use beamcraft_model::attribute::AttrValue;
use beamcraft_model::command::CommandError;
use beamcraft_model::digest::ContentDigest;
use beamcraft_model::error::ErrorCode;
use beamcraft_model::id::ElementId;
use serde::{Deserialize, Serialize};
use session::Refusal;
use session::pipeline::{
    Base, RevisionSummary, base_of, control, host_uuid, integrity, load_base, open_base, summarize,
};
use std::collections::BTreeSet;
use std::path::PathBuf;
use steel::engine::transaction::PriorOp;

/// Trusted context for an annotation creation, using the same identities as level creation.
pub type AnnotationContext = crate::level::LevelContext;

/// The committed or replayed result of an annotation creation.
#[derive(Debug, Clone, PartialEq)]
pub struct AnnotationChange {
    /// Whether the operation was already committed.
    pub replayed: bool,
    /// Revision holding the result.
    pub revision: RevisionSummary,
    /// Declared writes, absent on replay.
    pub footprint: Option<Footprint>,
    /// Layers whose bytes changed.
    pub changed_layers: Vec<String>,
    /// The annotations at the resulting head, in identity order.
    pub annotations: Vec<Annotation>,
}

/// A feature anchor admitted under the shared annotation input limits.
pub fn feature_ref(text: &str) -> Result<FeatureRef, Refusal> {
    if text.len() > MAX_FEATURE_REF_BYTES || !text.is_ascii() {
        return Err(Refusal::invalid(
            "a feature id is bounded ASCII of at most 64 bytes",
        ));
    }
    FeatureRef::parse(text).map_err(|_| Refusal::invalid("the feature anchor is malformed"))
}

/// Builds the creation command. The verifier supplies each anchor's accepted mesh digest.
pub fn placement(id: ElementId, name: String, payload: AnnotationPayload) -> CreateAnnotation {
    let pins = payload
        .anchors()
        .map(|_| ContentDigest::from_bytes([0; 32]))
        .collect();
    CreateAnnotation {
        annotation: Annotation {
            id,
            name,
            payload,
            pins,
        },
    }
}

/// Placement picked by the window.
#[derive(Debug, Serialize, Deserialize)]
pub enum Placement {
    /// A linear dimension between two features.
    Dimension {
        /// First anchor.
        from: String,
        /// Second anchor.
        to: String,
    },
    /// A mark showing an attribute of a feature's element.
    Mark {
        /// Attached feature.
        anchor: String,
        /// Attribute name.
        attribute: String,
    },
    /// Text with a leader attached to a feature.
    Leader {
        /// Attached feature.
        anchor: String,
        /// Authored label.
        text: String,
        /// Free endpoint in world millimetres.
        end_mm: [f64; 3],
    },
}

impl Placement {
    /// The annotation payload kind.
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::Dimension { .. } => "dimension",
            Self::Mark { .. } => "mark",
            Self::Leader { .. } => "leader",
        }
    }

    pub(crate) fn payload(self) -> Result<AnnotationPayload, Refusal> {
        Ok(match self {
            Self::Dimension { from, to } => AnnotationPayload::Dimension {
                from: feature_ref(&from)?,
                to: feature_ref(&to)?,
            },
            Self::Mark { anchor, attribute } => AnnotationPayload::Mark {
                anchor: feature_ref(&anchor)?,
                attribute,
            },
            Self::Leader {
                anchor,
                text,
                end_mm,
            } => AnnotationPayload::Leader {
                anchor: feature_ref(&anchor)?,
                text,
                end_mm,
            },
        })
    }
}

/// Named annotation to create in an open model.
#[derive(Debug, Serialize, Deserialize)]
pub struct CreatePlacement {
    /// Model store.
    pub store: PathBuf,
    /// Authored name.
    pub name: String,
    /// Feature anchors and geometry of the placement.
    pub placement: Placement,
}

fn snapshot(request: OpenRequest, c: &Control) -> Result<Vec<Prim>, Refusal> {
    validate_layers(request.clone(), schema_identity()?, c)?;
    let mut reader = Reader::default();
    let opened = reader.open(request, c)?;
    read_prims(&reader, &opened.context, c)
}

/// Annotations of the verified head, in identity order. Empty for a store with no revision.
pub fn annotations(store: &RevisionStore) -> Result<Vec<Annotation>, Refusal> {
    let revision = match store.open() {
        Ok(r) => r,
        Err(RevisionError::NoRevision) => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    Ok(storage::read_annotations(&snapshot(
        open_base(&session::pipeline::base_of(&revision)?)?,
        &control(),
    )?)?)
}

/// Whether a verified snapshot has this owned annotation identity (for `delete-element`).
pub(crate) fn is_annotation(
    request: &OpenRequest,
    id: &ElementId,
    c: &Control,
) -> Result<bool, Refusal> {
    Ok(storage::read_annotations(&snapshot(request.clone(), c)?)?
        .iter()
        .any(|a| a.id == *id))
}

fn replay(
    store: &RevisionStore,
    context: &AnnotationContext,
    fingerprint: beamcraft_model::digest::ContentDigest,
) -> Result<Option<AnnotationChange>, Refusal> {
    let (head, base) = load_base(store, &context.project, &context.workspace)?;
    let op = host_uuid(&context.op_id.to_string())?;
    let (prior, recorded) = prior_op_with(store, &op, || Ok(fingerprint))?;
    if let PriorOp::Accepted { .. } = prior {
        let Some((_, sequence, _)) = &recorded else {
            return Err(integrity("accepted annotation operation has no revision"));
        };
        let revision = store.open_at(*sequence)?;
        let evidence = crate::command_evidence::read(&revision)?
            .ok_or_else(|| integrity("annotation operation has no request evidence"))?;
        if evidence.fingerprint != fingerprint {
            return Err(CommandError::new(
                ErrorCode::OpIdReuse,
                "op_id",
                "operation id was accepted with different content",
            )
            .into());
        }
        let listed = storage::read_annotations(&snapshot(open_base(&base)?, &control())?)?;
        return Ok(Some(AnnotationChange {
            replayed: true,
            revision: replay_summary(&head, recorded)?,
            footprint: None,
            changed_layers: Vec::new(),
            annotations: listed,
        }));
    }
    Ok(None)
}

/// Create an annotation atomically, or replay the exact prior creation under the same
/// operation id. The placement pin is the head workspace generation at this moment.
pub fn create_annotation(
    store: &RevisionStore,
    context: &AnnotationContext,
    command: &CreateAnnotation,
    hook: &mut dyn CommitHook,
) -> Result<AnnotationChange, Refusal> {
    command.validate_arguments()?;
    let fingerprint = command.content_fingerprint()?;
    if let Some(replayed) = replay(store, context, fingerprint)? {
        return Ok(replayed);
    }
    let c = control();
    let (_, base) = load_base(store, &context.project, &context.workspace)?;
    let before: std::collections::BTreeMap<String, _> = base
        .assets
        .iter()
        .map(|a| (a.name.clone(), a.digest))
        .collect();
    let request = open_base(&base)?;
    let prims = snapshot(request.clone(), &c)?;
    let model = storage::read_annotations(&prims)?;
    let Base {
        project,
        workspace,
        generation: base_generation,
        expected,
        ..
    } = base;
    let op_host = host_uuid(&context.op_id.to_string())?;
    let elements = prims
        .iter()
        .filter_map(|p| p.element_id.as_deref())
        .map(ElementId::parse)
        .collect::<Result<BTreeSet<_>, _>>()
        .map_err(|_| integrity("invalid element identity"))?;
    let footprint = beamcraft_engine::annotation::create(command, &model, &elements)?;
    let schema = schema_identity()?;
    let (mut author, opened) = crate::scope::open_author(store, request, false, schema, &c)?;
    let mut placed = command.clone();
    // The pins are the addressed bodies' full-mesh digests in the verified head: placement
    // needs every anchor live, and any later change of an addressed body marks the annotation
    // stale, so a renumbered feature address is never silently presented as the placed one.
    let inspection = inspect(store)?;
    placed.annotation.pins = command
        .annotation
        .payload
        .anchors()
        .map(|anchor| {
            let owner = beamcraft_engine::query::feature::FeatureId::parse(anchor.as_str())
                .map_err(|_| integrity("an admitted anchor stopped parsing during placement"))?
                .element();
            inspection
                .snapshot
                .element(&owner)
                .map(|entry| entry.full.mesh_digest)
                .ok_or_else(|| {
                    Refusal::from(CommandError::new(
                        ErrorCode::NotFound,
                        "feature",
                        "the anchored element is not in the head revision",
                    ))
                })
        })
        .collect::<Result<Vec<_>, _>>()?;
    let prepared = author.prepare(
        Prepare {
            context: opened.context.clone(),
            op_id: context.op_id.to_string(),
            actor: context.actor.to_string(),
            schema,
            resources: Vec::new(),
            changes: vec![Change::Create(Element {
                id: placed.annotation.id.to_string(),
                name: placed.annotation.name.clone(),
                shape: Shape::Annotation(placed.annotation.clone()),
                placement: beamcraft_layer_engine::authored::Placement {
                    translation_mm: [0.0; 3],
                    orientation_xyzw: [0.0, 0.0, 0.0, 1.0],
                },
                material: None,
            })],
        },
        &c,
    )?;
    check_footprint(&prepared, &footprint)?;
    let changed_layers = changed_layers(&prepared, &before);
    let committed = publish_revision(
        store,
        &PublishRequest {
            footprint: &footprint,
            fingerprint,
            prepared: &prepared,
            schema,
            project: &project,
            workspace: &workspace,
            revision_id: &context.revision_id,
            op: op_host,
            base_generation,
            expected: &expected,
        },
        hook,
    )?;
    if committed.outcome == CommitOutcome::Replayed {
        return Err(integrity("unseen annotation creation reported as replayed"));
    }
    Ok(AnnotationChange {
        replayed: false,
        revision: summarize(&committed.info),
        footprint: Some(footprint),
        changed_layers,
        annotations: annotations(store)?,
    })
}

/// One resolved annotation of the head revision: the stored record and its binding state.
#[derive(Debug, Clone, PartialEq)]
pub struct AnnotationReport {
    /// The stored annotation.
    pub annotation: Annotation,
    /// The engine's binding decision against the pinned view snapshot.
    pub status: beamcraft_engine::annotation::AnnotationStatus,
}

/// The text of an `AttrValue`, the form a mark shows.
fn value_text(value: &AttrValue) -> String {
    match value {
        AttrValue::Text(text) | AttrValue::Choice(text) => text.clone(),
        AttrValue::Number(v) => format!("{v}"),
        AttrValue::Integer(v) => format!("{v}"),
        AttrValue::Boolean(v) => format!("{v}"),
    }
}

/// Resolves every annotation of the verified head against its pinned view snapshot, with mark
/// text from the anchored elements' user attributes (I04).
pub fn status(store: &RevisionStore) -> Result<Vec<AnnotationReport>, Refusal> {
    Ok(resolved(store)?.1)
}

fn resolved(store: &RevisionStore) -> Result<(String, Vec<AnnotationReport>), Refusal> {
    let revision = store.open()?;
    let inspection = inspect_revision(&revision)?;
    let model = attr_model_of(&open_base(&base_of(&revision)?)?, &control())?;
    let text = |id: &ElementId, name: &str| model.values.value_of(id, name).map(value_text);
    let statuses =
        beamcraft_engine::annotation::resolve(&inspection.snapshot, &inspection.annotations, &text);
    let reports = inspection
        .annotations
        .iter()
        .cloned()
        .zip(statuses)
        .map(|(annotation, status)| AnnotationReport { annotation, status })
        .collect();
    Ok((inspection.snapshot.token().as_str().to_owned(), reports))
}

/// Element identities addressed by an annotation's anchors, in stored order.
pub fn host_elements(payload: &AnnotationPayload) -> impl Iterator<Item = ElementId> + '_ {
    payload.anchors().filter_map(|anchor| {
        beamcraft_engine::query::feature::FeatureId::parse(anchor.as_str())
            .ok()
            .map(|feature| feature.element())
    })
}

/// Annotation data for a list or viewport overlay.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ViewRecord {
    /// Annotation identity.
    pub id: String,
    /// Authored name.
    pub name: String,
    /// Annotation kind.
    pub kind: String,
    /// Current, stale or unresolved binding state.
    pub status: String,
    /// Why an anchor could not resolve.
    pub reason: Option<String>,
    /// Resolved distance in millimetres for a dimension.
    pub value_mm: Option<f64>,
    /// Label displayed in a mark or leader.
    pub text: Option<String>,
    /// Resolved world anchors in millimetres.
    pub anchors: Vec<[f64; 3]>,
    /// Free endpoint of a leader.
    pub end_mm: Option<[f64; 3]>,
    /// Elements addressed by the stored anchors, in order.
    pub hosts: Vec<String>,
}

impl From<AnnotationReport> for ViewRecord {
    fn from(report: AnnotationReport) -> Self {
        use beamcraft_engine::annotation::Resolution;
        let annotation = report.annotation;
        let (status, bound, reason) = match report.status.resolution {
            Resolution::Current(bound) => ("current", Some(bound), None),
            Resolution::Stale(bound) => ("stale", Some(bound), None),
            Resolution::Unresolved(reason) => ("unresolved", None, Some(reason.as_str().into())),
        };
        let (value_mm, text, anchors) = bound.map_or((None, None, Vec::new()), |bound| {
            (bound.value_mm, bound.text, bound.anchors_mm)
        });
        let kind = annotation.payload.as_str().to_owned();
        let hosts = host_elements(&annotation.payload)
            .map(|id| id.to_string())
            .collect();
        let (text, end_mm) = match annotation.payload {
            AnnotationPayload::Leader {
                text: label,
                end_mm,
                ..
            } => (text.or(Some(label)), Some(end_mm)),
            _ => (text, None),
        };
        Self {
            id: annotation.id.to_string(),
            name: annotation.name,
            kind,
            status: status.into(),
            reason,
            value_mm,
            text,
            anchors,
            end_mm,
            hosts,
        }
    }
}

/// Resolved annotations and the exact viewport snapshot they describe.
#[derive(Debug, Serialize, Deserialize)]
pub struct View {
    /// Snapshot token of the inspected model.
    pub token: String,
    /// Records in identity order.
    pub rows: Vec<ViewRecord>,
}

/// Reads one verified head for the annotation overlay.
pub fn view(store: &RevisionStore) -> Result<View, Refusal> {
    let (token, reports) = resolved(store)?;
    Ok(View {
        token,
        rows: reports.into_iter().map(ViewRecord::from).collect(),
    })
}

/// The payload kind token of a stored record.
pub fn payload_of(annotation: &Annotation) -> &'static str {
    annotation.payload.as_str()
}

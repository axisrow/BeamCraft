// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

use super::{Failure, Reply, Request, exchange, malformed, unknown_outcome};
use crate::drawing::document::{DocumentRevision, DocumentStore, State};
use crate::drawing::operations::{
    DocumentContext, DocumentEdit, Format, ViewOrigin, edit_drawing, inspect_drawing,
    published_drawings, resolve_published, view_id,
};
use crate::project::creation::fresh_id;
use beamcraft_engine::drawing::DrawingFont;
use beamcraft_host::{control::Control, revision::ExpectedBase};
use beamcraft_model::ErrorCode;
use beamcraft_model::drawing::Freshness;
use beamcraft_model::id::{ActorId, DocumentVersionId, DrawingViewId, OpId, RevisionId};
use beamcraft_model::sheet::{Sheet, SheetFrame, SheetSpec, TitleBlock};
use serde::{Deserialize, Serialize};
use session::{Refusal, pipeline::integrity};
use std::path::{Path, PathBuf};

macro_rules! uuid_wire {
    ($module:ident, $id:ident) => {
        mod $module {
            use super::$id;
            use serde::{Deserialize, Deserializer, Serializer, de::Error};

            pub(super) fn serialize<S: Serializer>(id: &$id, s: S) -> Result<S::Ok, S::Error> {
                s.collect_str(id)
            }

            pub(super) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<$id, D::Error> {
                $id::parse(&String::deserialize(d)?).map_err(D::Error::custom)
            }
        }
    };
}

uuid_wire!(revision_id, RevisionId);
uuid_wire!(version_id, DocumentVersionId);

mod optional_version {
    use super::{DocumentVersionId, version_id};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize, Deserialize)]
    struct Version(#[serde(with = "version_id")] DocumentVersionId);

    pub(super) fn serialize<S: Serializer>(
        id: &Option<DocumentVersionId>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        id.map(Version).serialize(s)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<DocumentVersionId>, D::Error> {
        Ok(Option::<Version>::deserialize(d)?.map(|id| id.0))
    }
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "State")]
enum StateWire {
    Draft,
    Published,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "Freshness")]
enum FreshnessWire {
    Current,
    Stale,
    Unavailable,
    Unknown,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "Sheet")]
enum SheetWire {
    A4,
    A3,
    A2,
    A1,
    A0,
}

/// Sheet furniture and size for the drawing editor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Paper {
    /// Fixed catalogue size.
    #[serde(with = "SheetWire")]
    pub size: Sheet,
    /// Frame inset in paper millimetres.
    pub frame_inset_mm: f64,
    /// Title block project.
    pub project: String,
    /// Title block author.
    pub author: String,
}

impl From<&SheetSpec> for Paper {
    fn from(sheet: &SheetSpec) -> Self {
        Self {
            size: sheet.size,
            frame_inset_mm: sheet.frame.inset_mm,
            project: sheet.title.project.clone(),
            author: sheet.title.author.clone(),
        }
    }
}

impl From<Paper> for SheetSpec {
    fn from(paper: Paper) -> Self {
        Self {
            size: paper.size,
            frame: SheetFrame {
                inset_mm: paper.frame_inset_mm,
            },
            title: TitleBlock {
                project: paper.project,
                author: paper.author,
            },
        }
    }
}

/// One projection's marker on a sheet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PaperView {
    /// Projection identity used to move it.
    #[serde(with = "view_id")]
    pub id: DrawingViewId,
    /// Orthographic basis label, absent for a detail.
    pub plane: Option<String>,
    /// Displayed paper/model scale.
    pub scale_denominator: f64,
    /// Authored origin in paper millimetres.
    pub origin: [f64; 2],
}

/// Drawing lifecycle summary and sheet layout at one verified head.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DrawingHead {
    /// Expected revision for the next edit.
    #[serde(with = "revision_id")]
    pub revision_id: RevisionId,
    /// Drawing name.
    pub name: String,
    /// Lifecycle state.
    #[serde(with = "StateWire")]
    pub state: State,
    /// Immutable version published by the head, if any.
    #[serde(with = "optional_version")]
    pub version: Option<DocumentVersionId>,
    /// Newest published version, retained across draft edits.
    #[serde(with = "optional_version")]
    pub latest_published: Option<DocumentVersionId>,
    /// Comparison with the requested live model.
    #[serde(with = "FreshnessWire")]
    pub freshness: Freshness,
    /// Sheet furniture on a sheet document.
    pub furniture: Option<Paper>,
    /// Fixed primary projection.
    pub primary: PaperView,
    /// Placed views in document order.
    pub placed: Vec<PaperView>,
    /// Placed sections in document order.
    pub sections: Vec<PaperView>,
    /// Placed details in document order.
    pub details: Vec<PaperView>,
}

impl DrawingHead {
    fn read(revision: &DocumentRevision, freshness: Freshness) -> Result<Self, Refusal> {
        let summary = revision.drawing.spec();
        let marker = |id, plane: Option<&str>, scale_denominator, origin| PaperView {
            id,
            plane: plane.map(str::to_owned),
            scale_denominator,
            origin,
        };
        let primary = &summary.view;
        Ok(Self {
            revision_id: RevisionId::parse(revision.info.revision().as_str())
                .map_err(|_| integrity("the document revision identity is unreadable"))?,
            name: summary.name.clone(),
            state: revision.state,
            version: revision.version,
            latest_published: revision.latest_published,
            freshness,
            furniture: revision.drawing.sheet().map(Paper::from),
            primary: marker(
                primary.id,
                Some(primary.plane.as_str()),
                primary.scale_denominator,
                primary.paper_origin_mm,
            ),
            placed: revision
                .drawing
                .views()
                .iter()
                .map(|view| {
                    marker(
                        view.id,
                        Some(view.plane.as_str()),
                        view.scale_denominator,
                        view.paper_origin_mm,
                    )
                })
                .collect(),
            sections: revision
                .drawing
                .sections()
                .iter()
                .map(|section| {
                    marker(
                        section.id,
                        Some(section.plane.as_str()),
                        section.scale_denominator,
                        section.paper_origin_mm,
                    )
                })
                .collect(),
            details: revision
                .drawing
                .details()
                .iter()
                .map(|detail| {
                    marker(
                        detail.id,
                        None,
                        detail.scale_denominator,
                        detail.paper_origin_mm,
                    )
                })
                .collect(),
        })
    }
}

/// One immutable published version and the source revision it archives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DrawingVersion {
    /// Published version identity.
    #[serde(with = "version_id")]
    pub id: DocumentVersionId,
    /// Archived model revision.
    #[serde(with = "revision_id")]
    pub source_revision_id: RevisionId,
}

/// Changes made by the native drawing and sheet windows.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum DrawingChange {
    /// Publishes the loaded head as a new version.
    Publish,
    /// Updates selected placements.
    MoveViews(Vec<ViewOrigin>),
    /// Applies a sheet, or removes it when absent.
    Sheet(Option<Paper>),
}

/// One document edit with the revision the user reviewed.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EditDrawing {
    /// Document directory.
    pub directory: PathBuf,
    /// Revision the user loaded.
    #[serde(with = "revision_id")]
    pub expected: RevisionId,
    /// Acting profile when supplied by the client.
    pub actor: Option<String>,
    /// Requested edit.
    pub change: DrawingChange,
}

/// Export of one exact published version.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DrawingExport {
    /// Document directory.
    pub directory: PathBuf,
    /// Version to reopen.
    #[serde(with = "version_id")]
    pub version: DocumentVersionId,
    /// Output format.
    pub format: Format,
    /// New file path.
    pub destination: PathBuf,
}

/// Reads a document and its optional live-model comparison in the worker.
pub fn drawing_at(
    worker: &Path,
    directory: PathBuf,
    model_store: Option<PathBuf>,
    control: &Control,
) -> Result<DrawingHead, Failure> {
    match exchange(
        worker,
        Request::InspectDrawing {
            directory,
            model_store,
        },
        Some(control),
    )? {
        (Reply::DrawingHead(head), bundle) if bundle.is_empty() => Ok(*head),
        _ => Err(malformed()),
    }
}

/// Lists published drawing versions in journal order through the worker.
pub fn drawing_versions_at(
    worker: &Path,
    directory: PathBuf,
    control: &Control,
) -> Result<Vec<DrawingVersion>, Failure> {
    match exchange(
        worker,
        Request::DrawingVersions { directory },
        Some(control),
    )? {
        (Reply::DrawingVersions(versions), bundle) if bundle.is_empty() => Ok(versions),
        _ => Err(malformed()),
    }
}

/// Commits a drawing edit and returns the verified resulting head.
pub fn edit_drawing_at(
    worker: &Path,
    request: EditDrawing,
    control: &Control,
) -> Result<DrawingHead, Failure> {
    match exchange(worker, Request::EditDrawing(request), Some(control))? {
        (Reply::DrawingHead(head), bundle) if bundle.is_empty() => Ok(*head),
        _ => Err(unknown_outcome()),
    }
}

/// Exports an immutable drawing through the worker and reports the byte count.
pub fn export_drawing_at(
    worker: &Path,
    request: DrawingExport,
    control: &Control,
) -> Result<usize, Failure> {
    match exchange(worker, Request::ExportDrawing(request), Some(control))? {
        (Reply::DrawingExported(bytes), bundle) if bundle.is_empty() => Ok(bytes),
        _ => Err(unknown_outcome()),
    }
}

pub(super) fn inspect(
    directory: &Path,
    model_store: Option<&Path>,
) -> Result<(Reply, Vec<u8>), Refusal> {
    steel::layer::install();
    let store = DocumentStore::open(directory)?;
    let (head, freshness) = inspect_drawing(&store, model_store)?;
    Ok((
        Reply::DrawingHead(Box::new(DrawingHead::read(&head, freshness)?)),
        Vec::new(),
    ))
}

pub(super) fn versions(directory: &Path) -> Result<(Reply, Vec<u8>), Refusal> {
    steel::layer::install();
    let store = DocumentStore::open(directory)?;
    let entries = published_drawings(&store)?
        .iter()
        .map(|entry| {
            Ok(DrawingVersion {
                id: entry
                    .version
                    .ok_or_else(|| integrity("published version identity is missing"))?,
                source_revision_id: entry.source.pin().revision,
            })
        })
        .collect::<Result<_, Refusal>>()?;
    Ok((Reply::DrawingVersions(entries), Vec::new()))
}

pub(super) fn commit(request: EditDrawing) -> Result<(Reply, Vec<u8>), Refusal> {
    steel::layer::install();
    let store = DocumentStore::open(&request.directory)?;
    let context = DocumentContext {
        expected: ExpectedBase::Revision(session::pipeline::host_uuid(
            &request.expected.to_string(),
        )?),
        revision: fresh_id()?,
        operation: OpId::from_uuid(fresh_id()?),
        actor: match request.actor.as_deref() {
            Some(actor) => ActorId::parse(actor)
                .map_err(|_| Refusal::new(ErrorCode::InvalidArgument, "actor id must be UUIDv7"))?,
            None => ActorId::from_uuid(fresh_id()?),
        },
    };
    let edit = match request.change {
        DrawingChange::Publish => DocumentEdit::Publish(DocumentVersionId::from_uuid(fresh_id()?)),
        DrawingChange::MoveViews(origins) => DocumentEdit::Origins(origins),
        DrawingChange::Sheet(Some(paper)) => DocumentEdit::SetSheet(paper.into()),
        DrawingChange::Sheet(None) => DocumentEdit::RemoveSheet,
    };
    let head = edit_drawing(&store, context, edit)?;
    Ok((
        Reply::DrawingHead(Box::new(DrawingHead::read(&head, Freshness::Unknown)?)),
        Vec::new(),
    ))
}

pub(super) fn export(request: &DrawingExport) -> Result<(Reply, Vec<u8>), Refusal> {
    steel::layer::install();
    let store = DocumentStore::open(&request.directory)?;
    let drawing = resolve_published(&store, request.version)?;
    // The worker protocol carries no font choice yet, so the window's exports draw with
    // the bundled default; the CLI names its font explicitly.
    let count = drawing.export(
        request.format,
        None,
        &request.destination,
        DrawingFont::default(),
    )?;
    Ok((Reply::DrawingExported(count), Vec::new()))
}

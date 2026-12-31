// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Shared drawing lifecycle and immutable version export.

use super::archive::SourceArchive;
use super::document::{
    DocumentRevision, DocumentStore, DocumentWrite, State, store::request_fingerprint,
};
use beamcraft_engine::drawing::projection::{
    self, MembersDetailProjection, MembersProjection, MembersSectionProjection, Projection,
};
use beamcraft_engine::drawing::{
    DetailSpec, DraftingSpec, Drawing, DrawingFont, LayerSpec, SectionSpec, ViewSpec, print, sheet,
    svg,
};
use beamcraft_engine::numbering::{GroupKind, PartKind};
use beamcraft_engine::numbering_approval::StoredMark;
use beamcraft_host::revision::ExpectedBase;
use beamcraft_model::drawing::{Freshness, LiveSource, SourceModelPin};
use beamcraft_model::error::ErrorCode;
use beamcraft_model::id::{ActorId, DocumentVersionId, DrawingViewId, ElementId, OpId, Uuid7};
use beamcraft_model::sheet::{Sheet, SheetSpec};
use serde::{Deserialize, Serialize};
use session::Refusal;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;

fn invalid(message: &'static str) -> Refusal {
    Refusal::new(ErrorCode::InvalidArgument, message)
}

/// Attribution and compare-and-swap identities for one drawing operation.
pub struct DocumentContext {
    /// Revision the caller intends to replace, or an empty journal for creation.
    pub expected: ExpectedBase,
    /// Identity of the new document revision.
    pub revision: Uuid7,
    /// Identity of the logical operation, retained for replay.
    pub operation: OpId,
    /// Authored attribution.
    pub actor: ActorId,
}

/// Captures the exact model revision and saves newly admitted drawing intent. A refresh keeps
/// the paper objects of the document head where they are: the placed views, sections and
/// details, the layers and the drawn objects.
pub fn capture_drawing(
    document_dir: &Path,
    model_store: &Path,
    context: DocumentContext,
    make_drawing: impl FnOnce(SourceModelPin) -> Result<Drawing, Refusal>,
) -> Result<DocumentRevision, Refusal> {
    let source = SourceArchive::capture(model_store)?;
    let mut drawing = make_drawing(source.pin())?;
    let initial = matches!(context.expected, ExpectedBase::Initial);
    let documents = if initial && !document_dir.exists() {
        DocumentStore::create(document_dir)?
    } else {
        DocumentStore::open(document_dir)?
    };
    let latest_published = if initial {
        None
    } else {
        let head = documents.head()?;
        // The placements belong to the document as its layers and drawn objects do: a refresh
        // rebinds them to the new source and keeps them where they were, which is the
        // retention `Drawing::refreshed` gives every object. A detail names a placed view as
        // its parent, so the views come first.
        drawing = drawing
            .with_views(head.drawing.views().to_vec())?
            .with_sections(head.drawing.sections().to_vec())?
            .with_details(head.drawing.details().to_vec())?
            .with_drafting(
                head.drawing.layers().to_vec(),
                head.drawing.drafting().to_vec(),
            )?;
        match documents.query(&context.operation)? {
            Some(previous) => previous.latest_published,
            None => head.latest_published,
        }
    };
    let (_, revised) = documents.commit(
        &context.expected,
        DocumentWrite {
            revision: context.revision,
            operation: context.operation,
            actor: context.actor,
            drawing: &drawing,
            source: &source,
            state: State::Draft,
            version: None,
            latest_published,
        },
    )?;
    Ok(revised)
}

/// A paper-space edit to one placed view, section, or detail.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ViewOrigin {
    /// Identity in the specified document revision.
    #[serde(with = "view_id")]
    pub id: DrawingViewId,
    /// Replacement origin in paper millimetres.
    pub paper_origin_mm: [f64; 2],
}

pub(crate) mod view_id {
    use beamcraft_model::id::DrawingViewId;
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub(crate) fn serialize<S: Serializer>(id: &DrawingViewId, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(id)
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<DrawingViewId, D::Error> {
        DrawingViewId::parse(&String::deserialize(d)?).map_err(D::Error::custom)
    }
}

/// Changes to an existing document without recapturing its source.
pub enum DocumentEdit {
    /// Replaces all drawing layers and drafting entities together.
    Drafting(Vec<LayerSpec>, Vec<DraftingSpec>),
    /// Replaces all placed projections.
    Views(Vec<ViewSpec>, Vec<SectionSpec>, Vec<DetailSpec>),
    /// Moves selected placed projections while retaining all other intent.
    Origins(Vec<ViewOrigin>),
    /// Replaces the sheet.
    SetSheet(SheetSpec),
    /// Removes the sheet.
    RemoveSheet,
    /// An absent sheet edit may only match a previously accepted request.
    MissingSheet,
    /// Publishes an immutable version of the document head.
    Publish(DocumentVersionId),
}

fn moved_views(drawing: Drawing, origins: Vec<ViewOrigin>) -> Result<Drawing, Refusal> {
    let count = origins.len();
    let mut origins: BTreeMap<_, _> = origins
        .into_iter()
        .map(|origin| (origin.id, origin.paper_origin_mm))
        .collect();
    if origins.len() != count {
        return Err(invalid("a placed view occurs more than once in the edit"));
    }
    let mut views = drawing.views().to_vec();
    let mut sections = drawing.sections().to_vec();
    let mut details = drawing.details().to_vec();
    let mut move_view = |id, origin: &mut [f64; 2]| {
        if let Some(new) = origins.remove(&id) {
            *origin = new;
        }
    };
    for view in &mut views {
        move_view(view.id, &mut view.paper_origin_mm);
    }
    for section in &mut sections {
        move_view(section.id, &mut section.paper_origin_mm);
    }
    for detail in &mut details {
        move_view(detail.id, &mut detail.paper_origin_mm);
    }
    if !origins.is_empty() {
        return Err(Refusal::new(
            ErrorCode::NotFound,
            "a placed view is absent from the document",
        ));
    }
    drawing
        .with_views(views)?
        .with_sections(sections)?
        .with_details(details)
        .map_err(Refusal::from)
}

/// Verifies a document edit or its exact replay, then publishes through the host journal.
pub fn edit_drawing(
    documents: &DocumentStore,
    context: DocumentContext,
    edit: DocumentEdit,
) -> Result<DocumentRevision, Refusal> {
    let (current, replay) = match documents.query(&context.operation)? {
        Some(previous) => (previous, true),
        None => (documents.head()?, false),
    };
    if matches!(edit, DocumentEdit::Origins(_))
        && !replay
        && !matches!(&context.expected, ExpectedBase::Revision(id) if id == current.info.revision())
    {
        return Err(Refusal::new(
            ErrorCode::BaseRevisionMismatch,
            "the document head differs from the edited revision",
        ));
    }
    let drawing = current.drawing.clone();
    let (drawing, version) = match edit {
        DocumentEdit::Drafting(layers, drafting) => {
            (drawing.with_drafting(layers, drafting)?, None)
        }
        DocumentEdit::Views(views, sections, details) => (
            drawing
                .with_views(views)?
                .with_sections(sections)?
                .with_details(details)?,
            None,
        ),
        DocumentEdit::Origins(origins) => (moved_views(drawing, origins)?, None),
        DocumentEdit::SetSheet(sheet) => (drawing.with_sheet(sheet)?, None),
        DocumentEdit::RemoveSheet => (drawing.without_sheet(), None),
        DocumentEdit::MissingSheet if replay => (drawing, None),
        DocumentEdit::MissingSheet => {
            return Err(invalid(
                "edit-sheet requires --sheet-size with its fields or --sheet-remove true",
            ));
        }
        DocumentEdit::Publish(version) => (drawing, Some(version)),
    };
    let state = if version.is_some() {
        State::Published
    } else {
        State::Draft
    };
    let latest = version.or(current.latest_published);
    if replay {
        let request = request_fingerprint(
            &drawing,
            state,
            version,
            latest,
            context.actor,
            &context.expected,
        )?;
        if current.request == request {
            return Ok(current);
        }
        return Err(Refusal::new(
            ErrorCode::OpIdReuse,
            "document operation id was already used for another request",
        ));
    }
    let (_, revised) = documents.commit(
        &context.expected,
        DocumentWrite {
            revision: context.revision,
            operation: context.operation,
            actor: context.actor,
            drawing: &drawing,
            source: &current.source,
            state,
            version,
            latest_published: latest,
        },
    )?;
    Ok(revised)
}

/// Reads the verified head and compares its archived pin with a requested live model.
pub fn inspect_drawing(
    documents: &DocumentStore,
    model_store: Option<&Path>,
) -> Result<(DocumentRevision, Freshness), Refusal> {
    let (current, freshness, _) = inspect_with_source(documents, model_store)?;
    Ok((current, freshness))
}

/// Keep the same capture for the worker preview and freshness comparison.
pub(crate) fn inspect_with_source(
    documents: &DocumentStore,
    model_store: Option<&Path>,
) -> Result<(DocumentRevision, Freshness, Option<SourceArchive>), Refusal> {
    let current = documents.head()?;
    let source = model_store.and_then(|path| SourceArchive::capture(path).ok());
    let live = match model_store {
        None => LiveSource::Unknown,
        Some(_) => source.as_ref().map_or(LiveSource::Unavailable, |archive| {
            LiveSource::Available(archive.pin())
        }),
    };
    let freshness = current.source.pin().freshness(live);
    Ok((current, freshness, source))
}

/// Reads every retained published revision in journal order.
pub fn published_drawings(documents: &DocumentStore) -> Result<Vec<DocumentRevision>, Refusal> {
    let mut versions = documents.history()?;
    versions.retain(|revision| revision.state == State::Published);
    Ok(versions)
}

/// Supported file format of a published drawing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Format {
    /// Vector drawing.
    Svg,
    /// Print-ready page.
    Pdf,
}

impl Format {
    /// The public file format token.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Svg => "svg",
            Self::Pdf => "pdf",
        }
    }
}

/// A verified immutable version with projections resolved from its own source archive.
/// Every view carries the whole document subject: the primary member first, then the
/// assembly subjects. `marks` holds the member position marks resolved from the same
/// archive at export time, never cached in the document and never read from a live head; an
/// empty table draws no marks.
pub struct PublishedDrawing {
    /// The revision that published the version.
    pub revision: DocumentRevision,
    version: DocumentVersionId,
    projection: Projection,
    primary_members: MembersProjection,
    placed_members: Vec<MembersProjection>,
    section_members: Vec<MembersSectionProjection>,
    detail_members: Vec<MembersDetailProjection>,
    marks: BTreeMap<ElementId, String>,
}

/// The member position marks of a pinned source (fork issue 825): every stored mark in the
/// part form, keyed by element. All part kinds share that form, and an assembly is never a
/// member body, so no assembly mark is ever looked up.
fn member_marks(stored: &[StoredMark]) -> BTreeMap<ElementId, String> {
    stored
        .iter()
        .map(|mark| (mark.id, mark.mark.text(GroupKind::Part(PartKind::Beam))))
        .collect()
}

/// Resolves all geometry and the member position marks needed to render an exact published
/// version.
pub fn resolve_published(
    documents: &DocumentStore,
    version: DocumentVersionId,
) -> Result<PublishedDrawing, Refusal> {
    let revision = published_drawings(documents)?
        .into_iter()
        .find(|revision| revision.version == Some(version))
        .ok_or_else(|| {
            Refusal::new(
                ErrorCode::NotFound,
                "no published document version carries this id",
            )
        })?;
    // One strict open of the pinned source serves the geometry and the marks alike: a mark
    // approved after the document's capture stays out of its export until a refresh moves
    // the pin.
    let inspection = revision.source.inspect()?;
    let snapshot = inspection.snapshot;
    let drawing = &revision.drawing;
    let projection = projection::resolve(drawing, &snapshot)?;
    let primary_members = projection::resolve_members(drawing, &drawing.spec().view, &snapshot)?;
    let mut placed_members = Vec::new();
    let mut section_members = Vec::new();
    let mut detail_members = Vec::new();
    if drawing.sheet().is_some() {
        for view in drawing.views() {
            placed_members.push(projection::resolve_members(drawing, view, &snapshot)?);
        }
        for section in drawing.sections() {
            section_members.push(projection::resolve_members_section(
                drawing, section, &snapshot,
            )?);
        }
        for detail in drawing.details() {
            detail_members.push(projection::resolve_members_detail(
                drawing, detail, &snapshot,
            )?);
        }
    }
    Ok(PublishedDrawing {
        revision,
        version,
        projection,
        primary_members,
        placed_members,
        section_members,
        detail_members,
        marks: member_marks(&inspection.marks),
    })
}

impl PublishedDrawing {
    /// Renders the print-ready page with the same page choice used by PDF export, drawing
    /// its text from `font`.
    pub fn pdf(&self, requested: Option<Sheet>, font: DrawingFont) -> Result<Vec<u8>, Refusal> {
        let drawing = &self.revision.drawing;
        if let Some(spec) = drawing.sheet() {
            if requested.is_some_and(|size| size != spec.size) {
                return Err(invalid("--sheet contradicts the document's own sheet"));
            }
            Ok(sheet::export_pdf(
                drawing,
                self.version,
                &self.projection,
                &self.primary_members,
                &self.placed_members,
                &self.section_members,
                &self.detail_members,
                &self.marks,
                font,
            )?)
        } else {
            Ok(print::export(
                drawing,
                self.version,
                &self.projection,
                requested.unwrap_or(Sheet::A4),
                font,
            )?)
        }
    }

    /// Renders and writes a file without replacing an existing destination, drawing its
    /// text from `font`.
    pub fn export(
        &self,
        format: Format,
        requested: Option<Sheet>,
        destination: &Path,
        font: DrawingFont,
    ) -> Result<usize, Refusal> {
        let drawing = &self.revision.drawing;
        let bytes = match format {
            Format::Svg if drawing.sheet().is_some() => sheet::export_svg(
                drawing,
                self.version,
                &self.projection,
                &self.primary_members,
                &self.placed_members,
                &self.section_members,
                &self.detail_members,
                &self.marks,
                font,
            )?,
            Format::Svg => svg::export(drawing, self.version, &self.projection, font)?,
            Format::Pdf => self.pdf(requested, font)?,
        };
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(destination)
            .map_err(|_| invalid("drawing export destination exists or cannot be created"))?;
        if file
            .write_all(&bytes)
            .and_then(|()| file.sync_all())
            .is_err()
        {
            drop(file);
            let _ = std::fs::remove_file(destination);
            return Err(Refusal::new(
                ErrorCode::BackendUnavailable,
                "drawing export could not be written",
            ));
        }
        Ok(bytes.len())
    }
}

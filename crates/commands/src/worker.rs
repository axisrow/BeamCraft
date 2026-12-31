// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Typed client and private pipe protocol for isolated application operations.

use crate::ifc_view::{Facts, ForeignBody};
use crate::view::construction::{PlannedView, StoreConstruction, ViewModel};
use beamcraft_engine::query::bundle::max_bundle_bytes;
use beamcraft_engine::{ElementId, Limits, ViewSnapshot};
use beamcraft_host::control::{Control, HostError};
use beamcraft_host::revision::RevisionError;
use beamcraft_host::worker;
use beamcraft_model::ErrorCode;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

mod annotation;
mod array;
mod assembly;
mod bolt;
mod contour;
mod definition;
mod drawing;
mod element;
mod end_plate;
mod fabrication;
mod filters;
mod grid;
mod history;
mod ifc_export;
mod level;
mod numbering;
mod pass;
mod property_batch;
mod reference;
pub mod review;
mod update;
mod weld;
pub use annotation::{annotations_at, create_annotation_at};
pub use array::{ArrayParts, array_parts_at};
pub use assembly::{EditAssembly, MAX_ASSEMBLY_EDITS, assemblies_at, edit_assembly_at};
pub use bolt::{
    BoltEdit, BoltGroupListing, CatalogueFastener, EditBoltGroup, LibraryFastener, bolt_groups_at,
    edit_bolt_group_at, fastener_at, fastener_catalogue_at, list_fasteners_at,
};
pub use contour::{EditContour, edit_contour_at};
pub use definition::{NewProfile, define_profile_at};
pub use drawing::{
    DrawingChange, DrawingExport, DrawingHead, DrawingVersion, EditDrawing, Paper, PaperView,
    drawing_at, drawing_versions_at, edit_drawing_at, export_drawing_at,
};
pub use element::{
    ChangedElement, CopyPart, CopySelection, DeleteElement, DeleteSelection, SelectionCopied,
    TransformParts, copy_part_at, copy_selection_at, delete_element_at, delete_selection_at,
    transform_parts_at,
};
pub use end_plate::{
    EndPlateEdit, EndPlatePreview, EndPlateQuery, EndPlateValues, EndPlateView, RibEdit, RibSize,
    SolvedHole, edit_end_plate_at, edit_rib_at, end_plate_preview_at, end_plates_at,
};
pub use fabrication::{
    CuttingLine, CuttingPlane, CuttingPolygon, EdgeChamfer, FabricatePart, FabricationEdit,
    FittingLine, HoleInput, PartFabrication, fabricate_part_at,
};
pub use filters::matching_elements_at;
pub use grid::{
    DrawnEdit, DrawnLine, EditGrid, GridOperation, GridPatch, NewGrid, NewGridFamily,
    RegularFamily, RegularFamilyPatch, edit_grid_at,
};
pub use history::{HistoryChange, HistoryScope, HistoryStep, step_history_at};
pub use ifc_export::{ExportedIfc, IfcExport, export_ifc_at};
pub use level::{EditLevel, LevelEdit, edit_level_at};
pub use numbering::{
    ApprovalCounts, NumberingApproval, NumberingGroup, NumberingPreview, approve_numbering_at,
    preview_numbering_at,
};
pub use pass::{CutPassEdit, PassCut, PassPortion, cut_by_pass_at};
pub use property_batch::{PropertyBatch, PropertyChange, property_batch_at};
pub use reference::{
    EditReference, ReferenceEdit, ReferencePosition, ReferenceUnits, edit_reference_at,
    references_at,
};
pub use update::{Properties, Replace, UpdatePart, update_part_at};
pub use weld::{
    NewWeld, WeldGrooveValues, WeldListing, WeldPatch, WeldPath, WeldRow, WeldSize, create_weld_at,
    update_weld_at, welds_at,
};

const MAGIC: [u8; 8] = *b"BCWORK26";
const MAX_REQUEST: usize = 32 * 1024;
// Rule text uses its persistence codec inside the typed envelope. Escaping it can double
// its byte length. Ordinary operations keep the smaller request budget.
const MAX_FILTER_REQUEST: usize = MAX_REQUEST + 2 * crate::filters::MAX_RULE_BYTES;
// Each selected identity is a UUID string plus JSON delimiters.
const MAX_SELECTION_REQUEST: usize = MAX_REQUEST + 40 * beamcraft_engine::limits::MAX_ELEMENTS;
const MAX_PROPERTY_REQUEST: usize = 1024 * 1024;
const MAX_REPLY_METADATA: usize = 8 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
enum Request {
    StoreView {
        store: String,
        include_guides: bool,
    },
    RefreshStore {
        store: String,
    },
    PartDetails {
        store: String,
        #[serde(with = "crate::view::identity")]
        id: ElementId,
    },
    WorkspaceStatus(crate::workspace::Target),
    WorkspacePublish(crate::workspace::Target),
    CreateProject(NewProject),
    CreatePart(Box<crate::part_creation::NewPart>),
    ListAnnotations {
        store: String,
    },
    CreateAnnotation(crate::annotation::CreatePlacement),
    Reviews(PathBuf),
    EditReview(PathBuf, Box<review::Edit>),
    DeleteElement(DeleteElement),
    DeleteSelection(DeleteSelection),
    CopyPart(CopyPart),
    CopySelection(CopySelection),
    TransformParts(TransformParts),
    ArrayParts(ArrayParts),
    CreateWeld(Box<NewWeld>),
    UpdateWeld(Box<WeldPatch>),
    ListWelds {
        store: PathBuf,
    },
    FabricatePart(Box<FabricatePart>),
    StepHistory(HistoryStep),
    ExportIfc(IfcExport),
    UpdatePart(Box<UpdatePart>),
    ListAssemblies {
        store: PathBuf,
    },
    EditAssembly(EditAssembly),
    EditContour(EditContour),
    EditLevel(EditLevel),
    EditGrid(Box<EditGrid>),
    EditReference(EditReference),
    ListReferences {
        store: PathBuf,
    },
    PreviewNumbering {
        store: PathBuf,
        #[serde(with = "numbering::SettingsWire")]
        settings: beamcraft_engine::numbering::Settings,
    },
    ApproveNumbering(NumberingApproval),
    DefineProfile(NewProfile),
    ListFasteners {
        library: String,
    },
    LibraryFastener(LibraryFastener),
    FastenerCatalogue {
        store: PathBuf,
    },
    EndPlates {
        store: PathBuf,
        #[serde(with = "crate::digest_wire")]
        manifest: beamcraft_model::digest::ContentDigest,
        query: EndPlateQuery,
    },
    /// Decides an end plate owner edit on the displayed revision; reads only.
    EndPlatePreview {
        store: PathBuf,
        #[serde(with = "crate::digest_wire")]
        manifest: beamcraft_model::digest::ContentDigest,
        #[serde(with = "crate::view::identity")]
        owner: ElementId,
        values: EndPlateValues,
    },
    EndPlateEdit(Box<EndPlateEdit>),
    RibEdit(Box<RibEdit>),
    ListBoltGroups {
        store: PathBuf,
    },
    EditBoltGroup(Box<EditBoltGroup>),
    CutByPass(Box<CutPassEdit>),
    PropertyBatch(PropertyBatch),
    InspectDrawing {
        directory: PathBuf,
        model_store: Option<PathBuf>,
    },
    DrawingVersions {
        directory: PathBuf,
    },
    EditDrawing(EditDrawing),
    ExportDrawing(DrawingExport),
    MatchFilter {
        store: String,
        rule: String,
        manifest: Option<String>,
    },
    PlanViews {
        store: PathBuf,
        name: String,
        construction: StoreConstruction,
    },
    ForeignView {
        source: String,
        include_bodies: bool,
    },
}

impl Request {
    fn byte_limit(&self) -> usize {
        match self {
            Self::MatchFilter { .. } => MAX_FILTER_REQUEST,
            Self::DeleteSelection(_)
            | Self::CopySelection(_)
            | Self::TransformParts(_)
            | Self::EditAssembly(_) => MAX_SELECTION_REQUEST,
            Self::PropertyBatch(_) => MAX_PROPERTY_REQUEST,
            _ => MAX_REQUEST,
        }
    }
}

#[derive(Serialize, Deserialize)]
enum Reply {
    StoreView {
        facts: StoreViewFacts,
        guides: Option<crate::view::ViewGuides>,
    },
    StoreRefresh(Box<RefreshReply>),
    EmptyStore,
    PartDetails(Box<crate::part_view::Part>),
    WorkspaceStatus(WorkspaceStatus),
    WorkspacePublished(WorkspacePublished),
    CreatedProject(PathBuf),
    CreatedPart(crate::part_creation::CreatedPart),
    WeldChanged(ChangedElement),
    Welds(WeldListing),
    PartFabricated(ChangedElement),
    Annotations(crate::annotation::View),
    CreatedAnnotation,
    Reviews(Vec<review::Row>),
    ReviewSaved,
    DeletedElement(ChangedElement),
    SelectionDeleted(ChangedElement),
    CopiedPart(ChangedElement),
    SelectionCopied(SelectionCopied),
    PartsTransformed(ChangedElement),
    ArrayCreated {
        copies: usize,
    },
    HistoryStepped(HistoryChange),
    ExportedIfc(ExportedIfc),
    UpdatedElement(ChangedElement),
    Assemblies(Vec<crate::assembly::AssemblyView>),
    AssemblyChanged(ChangedElement),
    ContourChanged(ChangedElement),
    GridChanged(ChangedElement),
    ReferenceEdited(ChangedElement),
    References(Vec<crate::reference::Summary>),
    NumberingPreview(NumberingPreview),
    NumberingApproved(ApprovalCounts),
    DefinedProfile(#[serde(with = "crate::digest_wire")] beamcraft_model::digest::ContentDigest),
    FastenerNames(Vec<String>),
    FastenerCatalogue(Vec<CatalogueFastener>),
    PinnedFastener(Box<crate::bolt::PinnedFastener>),
    EndPlates(Vec<EndPlateView>),
    EndPlatePreview(EndPlatePreview),
    EndPlateChanged(ChangedElement),
    BoltGroups(bolt::BoltGroupListing),
    BoltGroupChanged(ChangedElement),
    PassCut(PassCut),
    PropertyBatch(crate::catalog::Revision),
    DrawingHead(Box<DrawingHead>),
    DrawingVersions(Vec<DrawingVersion>),
    DrawingExported(usize),
    LevelEdited {
        moved: usize,
    },
    FilterMatches(Vec<filters::Match>),
    PlannedViews(Vec<PlannedView>),
    ForeignView {
        facts: Facts,
        bodies: Vec<(usize, ForeignBody)>,
    },
    Refusal(WireRefusal),
}

#[derive(Serialize, Deserialize)]
struct WireRefusal {
    code: String,
    message: String,
    rule_id: Option<String>,
}

impl From<session::Refusal> for WireRefusal {
    fn from(refusal: session::Refusal) -> Self {
        Self {
            code: refusal.code.as_str().to_owned(),
            message: refusal.message.to_owned(),
            rule_id: refusal.rule_id.map(str::to_owned),
        }
    }
}

impl WireRefusal {
    fn failure(self) -> Failure {
        self.checked().unwrap_or_else(malformed)
    }

    fn checked(self) -> Option<Failure> {
        Some(Failure {
            code: ErrorCode::parse(&self.code)?,
            message: (self.message.len() <= 1024).then_some(self.message)?,
            rule_id: self.rule_id,
        })
    }
}

#[derive(Serialize, Deserialize)]
struct RefreshReply {
    snapshot: Result<(), WireRefusal>,
    catalog: Result<crate::catalog::Catalog, WireRefusal>,
    guides: Result<crate::view::ViewGuides, WireRefusal>,
}

/// A refusal from the operation or from its isolated execution.
#[derive(Debug)]
pub struct Failure {
    /// Stable operation code.
    pub code: ErrorCode,
    /// Safe diagnostic text.
    pub message: String,
    /// A domain rule associated with the refusal, when available.
    pub rule_id: Option<String>,
}

impl From<HostError> for Failure {
    fn from(error: HostError) -> Self {
        Self {
            code: error.code,
            rule_id: None,
            message: if error.deadline {
                "the model worker did not finish in time"
            } else if error.code == ErrorCode::OutcomeUnknown {
                "the worker lost the result of a write; reload or retry the same operation to resolve it"
            } else {
                error.message()
            }
            .to_owned(),
        }
    }
}

fn malformed() -> Failure {
    Failure {
        code: ErrorCode::BackendUnavailable,
        rule_id: None,
        message: "the model worker returned an unreadable reply".to_owned(),
    }
}

/// Resolves saved views from one verified model revision in the isolated worker.
pub fn plan_views_at(
    executable: &Path,
    store: PathBuf,
    name: String,
    construction: StoreConstruction,
    control: &Control,
) -> Result<Vec<PlannedView>, Failure> {
    let request = Request::PlanViews {
        store,
        name,
        construction,
    };
    match exchange(executable, request, Some(control))? {
        (Reply::PlannedViews(planned), bundle) if bundle.is_empty() => Ok(planned),
        _ => Err(malformed()),
    }
}

/// A read-only IFC view and the facts from the same read.
#[derive(Debug)]
pub struct ForeignView {
    /// Engine bundle bytes, also used by the CLI's binary output.
    pub bundle: Vec<u8>,
    /// Source and snapshot summary.
    pub facts: Facts,
    /// Facts keyed by synthetic element identity, when requested.
    pub bodies: BTreeMap<ElementId, ForeignBody>,
}

/// Builds the IFC view in the installed worker, under the caller's control and display limits.
pub fn foreign_view(
    source: &str,
    include_bodies: bool,
    control: Option<&Control>,
) -> Result<ForeignView, Failure> {
    foreign_view_at(&worker::sibling_worker()?, source, include_bodies, control)
}

/// Builds an IFC view with the worker from a specific installation.
pub fn foreign_view_at(
    executable: &Path,
    source: &str,
    include_bodies: bool,
    control: Option<&Control>,
) -> Result<ForeignView, Failure> {
    if source.len() > MAX_REQUEST {
        return Err(request_limit());
    }
    let (reply, bundle) = exchange(
        executable,
        Request::ForeignView {
            source: source.to_owned(),
            include_bodies,
        },
        control,
    )?;
    let Reply::ForeignView { facts, bodies } = reply else {
        return Err(malformed());
    };
    if facts.bundle_bytes != bundle.len() {
        return Err(malformed());
    }
    let digest = facts
        .digest
        .parse::<beamcraft_model::digest::ContentDigest>()
        .map_err(|_| malformed())?;
    let mut by_id = BTreeMap::new();
    for (ordinal, body) in bodies {
        let id = beamcraft_engine::scene::foreign_display_id(digest.as_bytes(), ordinal)
            .ok_or_else(malformed)?;
        if by_id.insert(id, body).is_some() {
            return Err(malformed());
        }
    }
    if include_bodies && by_id.len() != facts.elements {
        return Err(malformed());
    }
    Ok(ForeignView {
        bundle,
        facts,
        bodies: by_id,
    })
}

fn request_limit() -> Failure {
    Failure {
        code: ErrorCode::LimitExceeded,
        rule_id: None,
        message: "the worker request exceeds its size limit".into(),
    }
}

fn exchange(
    executable: &Path,
    request: Request,
    control: Option<&Control>,
) -> Result<(Reply, Vec<u8>), Failure> {
    let writes = matches!(
        request,
        Request::WorkspacePublish(_)
            | Request::CreateProject(_)
            | Request::CreatePart(_)
            | Request::CreateAnnotation(_)
            | Request::EditReview(..)
            | Request::DeleteElement(_)
            | Request::DeleteSelection(_)
            | Request::CopyPart(_)
            | Request::CopySelection(_)
            | Request::TransformParts(_)
            | Request::ArrayParts(_)
            | Request::CreateWeld(_)
            | Request::UpdateWeld(_)
            | Request::FabricatePart(_)
            | Request::StepHistory(_)
            | Request::ExportIfc(_)
            | Request::UpdatePart(_)
            | Request::EditAssembly(_)
            | Request::EditContour(_)
            | Request::EditLevel(_)
            | Request::EditGrid(_)
            | Request::EditReference(_)
            | Request::ApproveNumbering(_)
            | Request::DefineProfile(_)
            | Request::EditBoltGroup(_)
            | Request::EndPlateEdit(_)
            | Request::RibEdit(_)
            | Request::CutByPass(_)
            | Request::PropertyBatch(_)
            | Request::EditDrawing(_)
            | Request::ExportDrawing(_)
    );
    let mut bytes = MAGIC.to_vec();
    serde_json::to_writer(&mut bytes, &request).map_err(|_| malformed())?;
    if bytes.len() > request.byte_limit() {
        return Err(request_limit());
    }
    let bundle_limit = if matches!(
        request,
        Request::StoreView { .. } | Request::RefreshStore { .. } | Request::ForeignView { .. }
    ) {
        max_bundle_bytes(&Limits::MAXIMA)
    } else {
        0
    };
    let response_cap = MAGIC.len() + 4 + MAX_REPLY_METADATA + bundle_limit;
    let response = if writes {
        worker::write(executable, bytes, response_cap, control)
    } else {
        worker::read(executable, bytes, response_cap, control)
    }?;
    let lost_reply = || {
        if writes {
            unknown_outcome()
        } else {
            malformed()
        }
    };
    let (reply, bundle) = decode_reply(response, bundle_limit).map_err(|_| lost_reply())?;
    if let Reply::Refusal(refusal) = reply {
        return Err(refusal.checked().unwrap_or_else(lost_reply));
    }
    Ok((reply, bundle))
}

fn unknown_outcome() -> Failure {
    Failure {
        code: ErrorCode::OutcomeUnknown,
        rule_id: None,
        message: "the worker lost the result of a write; reload or retry the same operation to resolve it".to_owned(),
    }
}

fn decode_reply(mut response: Vec<u8>, bundle_limit: usize) -> Result<(Reply, Vec<u8>), Failure> {
    let mut input = response.strip_prefix(&MAGIC).ok_or_else(malformed)?;
    let mut length = [0; 4];
    input.read_exact(&mut length).map_err(|_| malformed())?;
    let length = usize::try_from(u32::from_le_bytes(length)).map_err(|_| malformed())?;
    if length > MAX_REPLY_METADATA {
        return Err(malformed());
    }
    let (metadata, bundle) = input.split_at_checked(length).ok_or_else(malformed)?;
    let reply = serde_json::from_slice::<Reply>(metadata).map_err(|_| malformed())?;
    if matches!(reply, Reply::Refusal(_)) && !bundle.is_empty() {
        return Err(malformed());
    }
    if bundle.len() > bundle_limit {
        return Err(malformed());
    }
    let offset = response.len().saturating_sub(bundle.len());
    response.drain(..offset);
    Ok((reply, response))
}

/// Head and draft sequences for displaying publication status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceStatus {
    /// Whether the published head is still the workspace's base.
    pub base_is_current: bool,
    /// Number of local revisions not yet published.
    pub unsent_revisions: u64,
    /// Sequence of the local draft.
    pub draft_sequence: u64,
    /// Sequence of the published head.
    pub published_sequence: u64,
}

/// The durable acknowledgement of a workspace publication.
#[derive(Debug, Serialize, Deserialize)]
pub struct WorkspacePublished {
    /// Published revision and its verified manifest.
    pub revision: crate::catalog::Revision,
    /// Whether the result replayed an already committed publication.
    pub replayed: bool,
}

/// Reads publication status in an isolated worker.
pub fn workspace_status(
    executable: &Path,
    target: crate::workspace::Target,
    control: &Control,
) -> Result<WorkspaceStatus, Failure> {
    match exchange(executable, Request::WorkspaceStatus(target), Some(control))? {
        (Reply::WorkspaceStatus(status), bundle) if bundle.is_empty() => Ok(status),
        _ => Err(malformed()),
    }
}

/// Publishes the current workspace with its durable replay identity.
pub fn workspace_publish(
    executable: &Path,
    target: crate::workspace::Target,
    control: &Control,
) -> Result<WorkspacePublished, Failure> {
    match exchange(executable, Request::WorkspacePublish(target), Some(control))? {
        (Reply::WorkspacePublished(published), bundle) if bundle.is_empty() => Ok(published),
        _ => Err(unknown_outcome()),
    }
}

fn build_workspace_status(
    target: &crate::workspace::Target,
) -> Result<(Reply, Vec<u8>), session::Refusal> {
    steel::layer::install();
    let status = target.status()?;
    Ok((
        Reply::WorkspaceStatus(WorkspaceStatus {
            base_is_current: status.base_is_current,
            unsent_revisions: status.unsent_revisions,
            draft_sequence: status.draft_head.sequence,
            published_sequence: status.published_head.sequence,
        }),
        Vec::new(),
    ))
}

fn build_workspace_publication(
    target: &crate::workspace::Target,
) -> Result<(Reply, Vec<u8>), session::Refusal> {
    steel::layer::install();
    let published = target.publish()?;
    Ok((
        Reply::WorkspacePublished(WorkspacePublished {
            revision: crate::catalog::Revision {
                id: published.revision.revision_id,
                manifest: published.revision.manifest_digest.to_string(),
                sequence: published.revision.sequence,
            },
            replayed: published.replayed,
        }),
        Vec::new(),
    ))
}

/// Inputs of a named project creation from the model library.
#[derive(Debug, Serialize, Deserialize)]
pub struct NewProject {
    /// Existing directory where the new project will be created.
    pub parent: PathBuf,
    /// Initial model and folder name.
    pub name: String,
    /// Reserve a numbered name when the requested one is in use.
    pub unique: bool,
    /// Configuration directory, when explicitly selected.
    pub config_dir: Option<PathBuf>,
    /// The author from the window, when supplied.
    #[serde(serialize_with = "write_actor", deserialize_with = "read_actor")]
    pub actor: Option<beamcraft_model::id::Uuid7>,
    /// Project environment, or the active environment from settings.
    pub environment: Option<String>,
}

fn write_actor<S: serde::Serializer>(
    actor: &Option<beamcraft_model::id::Uuid7>,
    writer: S,
) -> Result<S::Ok, S::Error> {
    actor.as_ref().map(ToString::to_string).serialize(writer)
}

fn read_actor<'de, D: serde::Deserializer<'de>>(
    reader: D,
) -> Result<Option<beamcraft_model::id::Uuid7>, D::Error> {
    Option::<String>::deserialize(reader)?
        .map(|text| beamcraft_model::id::Uuid7::parse(&text).map_err(serde::de::Error::custom))
        .transpose()
}

/// Creates and seeds a project in the model worker and returns its directory.
pub fn create_project_at(
    executable: &Path,
    request: NewProject,
    control: &Control,
) -> Result<PathBuf, Failure> {
    match exchange(executable, Request::CreateProject(request), Some(control))? {
        (Reply::CreatedProject(path), bundle) if path.is_absolute() && bundle.is_empty() => {
            Ok(path)
        }
        _ => Err(unknown_outcome()),
    }
}

fn create_project(request: &NewProject) -> Result<(Reply, Vec<u8>), session::Refusal> {
    use crate::project::ProjectContext;
    use crate::project::creation::{Location, Setup, fresh_id};
    use beamcraft_model::id::{OpId, ProjectId, RevisionId, WorkspaceId};

    steel::layer::install();
    let setup = Setup::resolve(
        request.config_dir.as_deref(),
        request.actor,
        request.environment.as_deref(),
        false,
    )?;
    let context = ProjectContext {
        op_id: OpId::from_uuid(fresh_id()?),
        revision_id: RevisionId::from_uuid(fresh_id()?),
        actor: setup.actor,
        project: ProjectId::from_uuid(fresh_id()?),
        workspace: WorkspaceId::from_uuid(fresh_id()?),
    };
    let project = setup.create(
        Location::Named {
            parent: &request.parent,
            name: &request.name,
            unique: request.unique,
        },
        None,
        &context,
    )?;
    Ok((Reply::CreatedProject(project.info.path), Vec::new()))
}

/// Authors a plate or member in the isolated model worker.
pub fn create_part_at(
    executable: &Path,
    request: crate::part_creation::NewPart,
    control: &Control,
) -> Result<crate::part_creation::CreatedPart, Failure> {
    let request = Request::CreatePart(Box::new(request));
    match exchange(executable, request, Some(control))? {
        (Reply::CreatedPart(part), bundle) if bundle.is_empty() => Ok(part),
        _ => Err(unknown_outcome()),
    }
}

fn create_part(
    input: &crate::part_creation::NewPart,
) -> Result<(Reply, Vec<u8>), session::Refusal> {
    steel::layer::install();
    let part = crate::part_creation::create(input)?;
    Ok((Reply::CreatedPart(part), Vec::new()))
}

/// Facts of the verified head that supplied a store snapshot.
#[derive(Debug, Serialize, Deserialize)]
pub struct StoreViewFacts {
    /// Revision identity.
    pub revision_id: String,
    /// Snapshot token.
    pub token: String,
    /// Number of displayed elements.
    pub elements: usize,
    /// Number of distinct meshes.
    pub meshes: usize,
    /// Authored plates without supported geometry.
    pub skipped_plates: Vec<String>,
    /// The coordination connections of the head, with whether each is drawn (issue 855).
    pub connections: Vec<crate::plate::ConnectionView>,
}

/// The bundle and facts of one verified store head.
#[derive(Debug)]
pub struct StoreView {
    /// Engine bundle tracing back to the verified revision.
    pub bundle: Vec<u8>,
    /// Summary of the revision and snapshot.
    pub facts: StoreViewFacts,
    /// Optional native viewport guides from the same inspection.
    pub guides: Option<crate::view::ViewGuides>,
}

/// Loads a verified store snapshot in the installed worker.
pub fn store_view(store: &str, control: Option<&Control>) -> Result<StoreView, Failure> {
    store_view_at(&worker::sibling_worker()?, store, false, control)
}

/// Reads a store from a specific worker installation, optionally including viewport guides.
pub fn store_view_at(
    executable: &Path,
    store: &str,
    include_guides: bool,
    control: Option<&Control>,
) -> Result<StoreView, Failure> {
    if store.len() > MAX_REQUEST {
        return Err(request_limit());
    }
    let (reply, bundle) = exchange(
        executable,
        Request::StoreView {
            store: store.to_owned(),
            include_guides,
        },
        control,
    )?;
    let Reply::StoreView { facts, guides } = reply else {
        return Err(malformed());
    };
    Ok(StoreView {
        bundle,
        facts,
        guides,
    })
}

fn build_store_view(
    store: &str,
    include_guides: bool,
) -> Result<(Reply, Vec<u8>), session::Refusal> {
    steel::layer::install();
    let inspection = crate::view::inspect_store(store)?;
    let bundle = crate::view::bundle(&inspection)?;
    let facts = StoreViewFacts {
        revision_id: inspection.revision.revision_id.clone(),
        token: inspection.snapshot.token().as_str().to_owned(),
        elements: inspection.snapshot.len(),
        meshes: inspection.snapshot.meshes().len(),
        skipped_plates: inspection
            .unsupported_plates
            .iter()
            .map(|plate| plate.authored.id.to_string())
            .collect(),
        connections: inspection.connections.clone(),
    };
    let guides = include_guides
        .then(|| crate::view::guides(&inspection))
        .transpose()?;
    Ok((Reply::StoreView { facts, guides }, bundle))
}

/// Independent results read from one verified head for an interactive viewport.
#[derive(Debug)]
pub struct StoreRefresh {
    /// Engine view decoded under the display budgets.
    pub snapshot: Result<ViewSnapshot, Failure>,
    /// Model and environment choices of the same head.
    pub catalog: Result<crate::catalog::Catalog, Failure>,
    /// Grid guides, member axes and classes of the same inspection.
    pub guides: Result<crate::view::ViewGuides, Failure>,
}

/// Reads a complete native viewport in one supervised worker request.
pub fn refresh_store_at(
    executable: &Path,
    store: &str,
    control: &Control,
) -> Result<Option<StoreRefresh>, Failure> {
    if store.len() > MAX_REQUEST {
        return Err(request_limit());
    }
    let (reply, bundle) = exchange(
        executable,
        Request::RefreshStore {
            store: store.to_owned(),
        },
        Some(control),
    )?;
    let refresh = match reply {
        Reply::StoreRefresh(refresh) => refresh,
        Reply::EmptyStore if bundle.is_empty() => return Ok(None),
        _ => return Err(malformed()),
    };
    if refresh.snapshot.is_err() && !bundle.is_empty() {
        return Err(malformed());
    }
    let snapshot = refresh
        .snapshot
        .map_err(WireRefusal::failure)
        .and_then(|()| {
            ViewSnapshot::from_bundle(&bundle, &Limits::default()).map_err(|error| Failure {
                code: error.f04_code(),
                message: "the view snapshot was refused".to_owned(),
                rule_id: None,
            })
        });
    let catalog = refresh.catalog.map_err(WireRefusal::failure);
    if let (Ok(snapshot), Ok(catalog)) = (&snapshot, &catalog)
        && snapshot.pin().revision().to_string() != catalog.revision.manifest
    {
        return Err(malformed());
    }
    Ok(Some(StoreRefresh {
        snapshot,
        catalog,
        guides: refresh.guides.map_err(WireRefusal::failure),
    }))
}

fn build_store_refresh(store: &str) -> Result<(Reply, Vec<u8>), session::Refusal> {
    steel::layer::install();
    let revision = match crate::view::open_store(store)?.open() {
        Ok(revision) => revision,
        Err(RevisionError::NoRevision) => return Ok((Reply::EmptyStore, Vec::new())),
        Err(error) => return Err(error.into()),
    };
    let inspection = crate::plate::inspect_revision(&revision)?;
    let (snapshot, bundle) = match crate::view::bundle(&inspection) {
        Ok(bundle) => (Ok(()), bundle),
        Err(refusal) => (Err(refusal.into()), Vec::new()),
    };
    let guide_result = crate::view::guides(&inspection).map_err(WireRefusal::from);
    let catalog = crate::catalog::catalog(Path::new(store), &inspection).map_err(WireRefusal::from);
    let reply = RefreshReply {
        snapshot,
        catalog,
        guides: guide_result,
    };
    Ok((Reply::StoreRefresh(Box::new(reply)), bundle))
}

/// Reads the requested part from one verified revision in the model worker.
pub fn part_details_at(
    executable: &Path,
    store: &str,
    id: ElementId,
    control: &Control,
) -> Result<crate::part_view::Part, Failure> {
    if store.len() > MAX_REQUEST {
        return Err(request_limit());
    }
    match exchange(
        executable,
        Request::PartDetails {
            store: store.to_owned(),
            id,
        },
        Some(control),
    )? {
        (Reply::PartDetails(part), bundle) if part.id == id && bundle.is_empty() => Ok(*part),
        _ => Err(malformed()),
    }
}

fn build_part_details(store: &str, id: ElementId) -> Result<(Reply, Vec<u8>), session::Refusal> {
    steel::layer::install();
    let inspection = crate::view::inspect_store(store)?;
    let part = crate::part_view::read(&inspection, id)?;
    Ok((Reply::PartDetails(Box::new(part)), Vec::new()))
}

impl ForeignView {
    /// Reopens and verifies the bundle and its association with the source facts.
    pub fn snapshot(&self, limits: &Limits) -> Result<ViewSnapshot, Failure> {
        let snapshot =
            ViewSnapshot::from_bundle(&self.bundle, limits).map_err(|error| Failure {
                code: error.f04_code(),
                rule_id: None,
                message: "the view snapshot was refused".to_owned(),
            })?;
        if snapshot.pin().revision().to_string() != self.facts.digest
            || snapshot.token().as_str() != self.facts.token
            || (!self.bodies.is_empty()
                && (self.bodies.len() != snapshot.len()
                    || snapshot
                        .elements()
                        .iter()
                        .any(|element| !self.bodies.contains_key(&element.id))))
        {
            return Err(malformed());
        }
        Ok(snapshot)
    }
}

/// Serves one private pipe request. The parent supervises the lifetime of the process.
pub fn serve(input: impl Read, mut output: impl Write) -> io::Result<()> {
    let invalid = || io::Error::from(io::ErrorKind::InvalidData);
    let mut bytes = Vec::new();
    input
        .take((MAX_SELECTION_REQUEST + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_SELECTION_REQUEST {
        return Err(invalid());
    }
    let request = bytes.strip_prefix(&MAGIC).ok_or_else(invalid)?;
    let request: Request = serde_json::from_slice(request).map_err(|_| invalid())?;
    if bytes.len() > request.byte_limit() {
        return Err(invalid());
    }
    let result = match request {
        Request::StoreView {
            store,
            include_guides,
        } => build_store_view(&store, include_guides),
        Request::RefreshStore { store } => build_store_refresh(&store),
        Request::PartDetails { store, id } => build_part_details(&store, id),
        Request::WorkspaceStatus(target) => build_workspace_status(&target),
        Request::WorkspacePublish(target) => build_workspace_publication(&target),
        Request::CreateProject(request) => create_project(&request),
        Request::CreatePart(request) => create_part(&request),
        Request::ListAnnotations { store } => annotation::read(&store),
        Request::CreateAnnotation(request) => annotation::create(request),
        Request::Reviews(path) => review::list(&path),
        Request::EditReview(path, edit) => review::save(&path, *edit),
        Request::DeleteElement(request) => element::delete(&request),
        Request::DeleteSelection(request) => element::delete_selection(&request),
        Request::CopyPart(request) => element::copy_part(&request),
        Request::CopySelection(request) => element::copy_selection(&request),
        Request::TransformParts(request) => element::transform_parts(request),
        Request::ArrayParts(request) => array::commit(request),
        Request::CreateWeld(request) => weld::commit(*request),
        Request::UpdateWeld(request) => weld::update(*request),
        Request::ListWelds { store } => weld::list(&store),
        Request::FabricatePart(request) => fabrication::commit(*request),
        Request::StepHistory(request) => history::run(&request),
        Request::ExportIfc(request) => ifc_export::export(&request),
        Request::UpdatePart(request) => update::update(*request),
        Request::ListAssemblies { store } => assembly::list(&store),
        Request::EditAssembly(request) => assembly::edit(&request),
        Request::EditContour(request) => contour::commit(&request),
        Request::EditLevel(request) => level::commit(request),
        Request::EditGrid(request) => grid::commit(*request),
        Request::EditReference(request) => reference::commit(request),
        Request::ListReferences { store } => reference::list(&store),
        Request::PreviewNumbering { store, settings } => numbering::preview(&store, &settings),
        Request::ApproveNumbering(request) => numbering::approve(&request),
        Request::DefineProfile(request) => definition::commit(request),
        Request::ListFasteners { library } => bolt::list_fasteners(&library),
        Request::LibraryFastener(query) => bolt::read_fastener(&query),
        Request::FastenerCatalogue { store } => bolt::fastener_catalogue(&store),
        Request::EndPlates {
            store,
            manifest,
            query,
        } => end_plate::read(&store, manifest, query),
        Request::EndPlatePreview {
            store,
            manifest,
            owner,
            values,
        } => end_plate::solve(&store, manifest, owner, values),
        Request::RibEdit(request) => end_plate::commit_rib(*request),
        Request::EndPlateEdit(request) => end_plate::commit(*request),
        Request::ListBoltGroups { store } => bolt::list_groups(&store),
        Request::EditBoltGroup(request) => bolt::commit(*request),
        Request::CutByPass(request) => pass::commit(*request),
        Request::PropertyBatch(request) => property_batch::commit(request),
        Request::InspectDrawing {
            directory,
            model_store,
        } => drawing::inspect(&directory, model_store.as_deref()),
        Request::DrawingVersions { directory } => drawing::versions(&directory),
        Request::EditDrawing(request) => drawing::commit(request),
        Request::ExportDrawing(request) => drawing::export(&request),
        Request::MatchFilter {
            store,
            rule,
            manifest,
        } => filters::matches(&store, &rule, manifest.as_deref()),
        Request::PlanViews {
            store,
            name,
            construction,
        } => {
            steel::layer::install();
            crate::view::open_store(&store)
                .and_then(|store| ViewModel::read(&store))
                .and_then(|model| model.plan(&name, &construction))
                .map(|planned| (Reply::PlannedViews(planned), Vec::new()))
        }
        Request::ForeignView {
            source,
            include_bodies,
        } => crate::ifc_view::bundle(&source).map(|(bundle, facts, bodies)| {
            (
                Reply::ForeignView {
                    facts,
                    bodies: if include_bodies { bodies } else { Vec::new() },
                },
                bundle,
            )
        }),
    };
    let (reply, bundle) = result.unwrap_or_else(|error| (Reply::Refusal(error.into()), Vec::new()));
    let metadata = serde_json::to_vec(&reply).map_err(|_| invalid())?;
    if metadata.len() > MAX_REPLY_METADATA {
        return Err(invalid());
    }
    let length = u32::try_from(metadata.len()).map_err(|_| invalid())?;
    output.write_all(&MAGIC)?;
    output.write_all(&length.to_le_bytes())?;
    output.write_all(&metadata)?;
    output.write_all(&bundle)?;
    output.flush()
}

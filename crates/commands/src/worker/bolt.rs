// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

use super::{ChangedElement, Failure, Reply, Request, exchange, malformed, unknown_outcome};
use crate::bolt::{
    BoltGroupView, GroupInput, PinnedFastener, bolt_groups, create_bolt_group,
    normalize_group_plane, pinned_fastener, update_bolt_group,
};
use crate::definition::DefinitionRecord;
use crate::library::{open_fastener_lookup, project_library_chain};
use crate::project::creation::fresh_id;
use beamcraft_host::{
    control::Control,
    revision::{NoFault, RevisionError, RevisionStore},
};
use beamcraft_model::{ErrorCode, id::ElementId};
use serde::{Deserialize, Serialize};
use session::Refusal;
use std::path::{Path, PathBuf};
use steel::model::command::{CreateBoltGroup, UpdateBoltGroup};
use steel::model::fastener::HoleMode;

// Preserve the limits of the native fastener and group selectors.
const LIST_LIMIT: usize = 200;

/// One fastener library entry by its exact designation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryFastener {
    /// Local library file; empty resolves the designation through the project's catalogue
    /// (its environment's fastener libraries, the firm's and the built-in default bolts).
    pub library: String,
    /// Designation as written in the library.
    pub designation: String,
    /// The project that owns the catalogue an empty `library` resolves through.
    #[serde(default)]
    pub store: Option<PathBuf>,
}

/// One bolt of the project's catalogue, as the bench's standard and size choices list it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CatalogueFastener {
    /// Library that won the project lookup.
    #[serde(default)]
    pub library_id: String,
    /// Validated dimensions from the same snapshot as the designation.
    #[serde(default)]
    pub definition: Option<PinnedFastener>,
    /// The designation the group is created with.
    pub designation: String,
    /// The standard the entry follows, when it names one.
    pub standard: Option<String>,
    /// The strength grade, when the entry names one.
    pub grade: Option<String>,
    /// The nominal thread diameter in millimetres.
    pub nominal_diameter_mm: f64,
    /// The content digest of the definition the entry pins, so a placed group finds its entry.
    pub digest: Option<String>,
}

/// Whether to place a group or edit a placed group.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BoltEdit {
    /// Place a group with a definition from the named library, or a hole group (`None`), which
    /// names no fastener and cuts holes of its own diameter.
    Create(Option<LibraryFastener>),
    /// Edit a placed group, optionally replacing its pinned definition.
    Update {
        /// Placed group identity.
        #[serde(with = "crate::view::identity")]
        target: ElementId,
        /// Replacement library entry, when repinning.
        repin: Option<LibraryFastener>,
    },
}

/// The authored change requested by the native bolt bench.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EditBoltGroup {
    /// Model store.
    pub store: PathBuf,
    /// Acting profile when supplied by the client.
    pub actor: Option<String>,
    /// Group label.
    pub name: String,
    /// Placement and fastener overrides.
    pub input: GroupInput,
    /// Creation or edit.
    pub edit: BoltEdit,
}

/// Reads the designations offered by a named fastener library.
pub fn list_fasteners_at(
    worker: &Path,
    library: String,
    control: &Control,
) -> Result<Vec<String>, Failure> {
    match exchange(worker, Request::ListFasteners { library }, Some(control))? {
        (Reply::FastenerNames(names), bundle) if bundle.is_empty() => Ok(names),
        _ => Err(malformed()),
    }
}

/// Lists the bolts of a project's catalogue: its environment's fastener libraries, the firm's
/// and the built-in default bolts, one entry per designation.
pub fn fastener_catalogue_at(
    worker: &Path,
    store: PathBuf,
    control: &Control,
) -> Result<Vec<CatalogueFastener>, Failure> {
    match exchange(worker, Request::FastenerCatalogue { store }, Some(control))? {
        (Reply::FastenerCatalogue(entries), bundle) if bundle.is_empty() => Ok(entries),
        _ => Err(malformed()),
    }
}

/// Reads the pinned values of one fastener definition for the preview.
pub fn fastener_at(
    worker: &Path,
    query: LibraryFastener,
    control: &Control,
) -> Result<PinnedFastener, Failure> {
    match exchange(worker, Request::LibraryFastener(query), Some(control))? {
        (Reply::PinnedFastener(fastener), bundle) if bundle.is_empty() => Ok(*fastener),
        _ => Err(malformed()),
    }
}

/// Placed bolt groups with the verified revision supplying their properties.
#[derive(Debug, Serialize, Deserialize)]
pub struct BoltGroupListing {
    /// Groups available in the property selector.
    pub groups: Vec<BoltGroupView>,
    /// Revision that supplied the group values.
    pub revision: Option<crate::catalog::Revision>,
}

/// Lists placed bolt groups of the verified head for editing.
pub fn bolt_groups_at(
    worker: &Path,
    store: PathBuf,
    control: &Control,
) -> Result<BoltGroupListing, Failure> {
    match exchange(worker, Request::ListBoltGroups { store }, Some(control))? {
        (Reply::BoltGroups(groups), bundle) if bundle.is_empty() => Ok(groups),
        _ => Err(malformed()),
    }
}

/// Places or updates a bolt group and its owned holes in one revision.
pub fn edit_bolt_group_at(
    worker: &Path,
    request: EditBoltGroup,
    control: &Control,
) -> Result<ChangedElement, Failure> {
    let target = match request.edit {
        BoltEdit::Create(_) => None,
        BoltEdit::Update { target, .. } => Some(target),
    };
    match exchange(
        worker,
        Request::EditBoltGroup(Box::new(request)),
        Some(control),
    )? {
        (Reply::BoltGroupChanged(change), bundle)
            if target.is_none_or(|id| id == change.id) && bundle.is_empty() =>
        {
            Ok(change)
        }
        _ => Err(unknown_outcome()),
    }
}

pub(super) fn list_fasteners(library: &str) -> Result<(Reply, Vec<u8>), Refusal> {
    steel::layer::install();
    let lookup = open_fastener_lookup(library)?;
    let names = lookup
        .effective()
        .into_iter()
        .take(LIST_LIMIT)
        .map(|(_, entry)| entry.designation.clone())
        .collect();
    Ok((Reply::FastenerNames(names), Vec::new()))
}

pub(super) fn fastener_catalogue(store: &Path) -> Result<(Reply, Vec<u8>), Refusal> {
    steel::layer::install();
    let chain = project_library_chain(store, None)?;
    let entries = chain
        .fastener_lookup
        .iter()
        .flat_map(|lookup| lookup.effective())
        .filter_map(|(source, entry)| match &entry.record {
            DefinitionRecord::Fastener { spec } => {
                let definition = PinnedFastener::from_record(&entry.record).ok();
                Some(CatalogueFastener {
                    library_id: source.library.info.id.clone(),
                    digest: definition.as_ref().map(|value| value.digest.to_string()),
                    definition,
                    designation: entry.designation.clone(),
                    standard: spec.standard.clone(),
                    grade: spec.grade.clone(),
                    nominal_diameter_mm: spec.nominal_diameter_mm,
                })
            }
            _ => None,
        })
        .take(LIST_LIMIT)
        .collect();
    Ok((Reply::FastenerCatalogue(entries), Vec::new()))
}

fn library_definition(
    query: &LibraryFastener,
    store: Option<&Path>,
) -> Result<DefinitionRecord, Refusal> {
    if query.library.trim().is_empty() {
        let store = query.store.as_deref().or(store).ok_or_else(|| {
            Refusal::new(ErrorCode::InvalidArgument, "name a library or a project")
        })?;
        let chain = project_library_chain(store, None)?;
        let lookup = chain.fastener_lookup.ok_or_else(|| {
            Refusal::new(ErrorCode::NotFound, "the project catalogue lists no bolts")
        })?;
        let (_, entry) = lookup.find(&query.designation)?;
        return Ok(entry.record.clone());
    }
    let lookup = open_fastener_lookup(&query.library)?;
    let (_, entry) = lookup.find(&query.designation)?;
    Ok(entry.record.clone())
}

pub(super) fn read_fastener(query: &LibraryFastener) -> Result<(Reply, Vec<u8>), Refusal> {
    steel::layer::install();
    let fastener = PinnedFastener::from_record(&library_definition(query, None)?)?;
    Ok((Reply::PinnedFastener(Box::new(fastener)), Vec::new()))
}

/// Reads a listing and the revision that supplied it; refuses when the head moved in between.
pub(super) fn at_one_revision<T>(
    store: &RevisionStore,
    read: impl FnOnce(&RevisionStore) -> Result<T, Refusal>,
) -> Result<(T, Option<crate::catalog::Revision>), Refusal> {
    let stamp = || match store.open() {
        Ok(revision) => {
            let info = revision.info();
            Ok(Some(crate::catalog::Revision {
                id: info.revision().to_string(),
                manifest: info.manifest_digest().to_string(),
                sequence: info.sequence(),
            }))
        }
        Err(RevisionError::NoRevision) => Ok(None),
        Err(error) => Err(Refusal::from(error)),
    };
    let revision = stamp()?;
    let listed = read(store)?;
    let key = |revision: &Option<crate::catalog::Revision>| {
        revision.as_ref().map(|r| (r.manifest.clone(), r.sequence))
    };
    if key(&revision) != key(&stamp()?) {
        return Err(Refusal::new(
            ErrorCode::BaseRevisionMismatch,
            "the model changed; reload the properties",
        ));
    }
    Ok((listed, revision))
}

pub(super) fn list_groups(store: &Path) -> Result<(Reply, Vec<u8>), Refusal> {
    steel::layer::install();
    let store = crate::view::open_store(store)?;
    let (groups, revision) = at_one_revision(&store, |store| {
        let mut groups = bolt_groups(store)?;
        groups.truncate(LIST_LIMIT);
        if groups.iter().any(|group| group.spec.fastener.is_some()) {
            let definitions = crate::definition::head_definitions(store)?;
            for group in &mut groups {
                group.pinned = group
                    .spec
                    .fastener
                    .and_then(|digest| definitions.get(&digest))
                    .map(PinnedFastener::from_record)
                    .transpose()?;
            }
        }
        Ok(groups)
    })?;
    Ok((
        Reply::BoltGroups(BoltGroupListing { groups, revision }),
        Vec::new(),
    ))
}

pub(super) fn commit(mut request: EditBoltGroup) -> Result<(Reply, Vec<u8>), Refusal> {
    steel::layer::install();
    let store = crate::view::open_store(&request.store)?;
    let context = super::element::mutation_context(request.actor.as_deref())?;
    request.input.plane_normal_mm = normalize_group_plane(request.input.plane_normal_mm)?;
    let (id, change) = match request.edit {
        BoltEdit::Create(query) => {
            let definition = query
                .map(|query| library_definition(&query, Some(&request.store)))
                .transpose()?;
            let fastener = definition
                .as_ref()
                .map(PinnedFastener::from_record)
                .transpose()?;
            let id = ElementId::from_uuid(fresh_id()?);
            let command = CreateBoltGroup {
                new_id: id,
                name: request.name,
                inputs: request.input.bind(fastener, None),
            };
            (
                id,
                create_bolt_group(
                    &store,
                    &context,
                    &command,
                    definition.as_ref(),
                    &mut NoFault,
                )?,
            )
        }
        BoltEdit::Update { target, repin } => {
            let group = bolt_groups(&store)?
                .into_iter()
                .find(|group| group.id == target)
                .ok_or_else(|| {
                    Refusal::new(ErrorCode::NotFound, "no bolt group has this identity")
                })?;
            // `only` turns the group into a hole group, which pins no definition.
            let definition = match repin {
                _ if request.input.hole_mode == Some(HoleMode::Only) => None,
                Some(query) => Some(library_definition(&query, Some(&request.store))?),
                None => pinned_fastener(&store, &group.spec)?,
            };
            let fastener = definition
                .as_ref()
                .map(PinnedFastener::from_record)
                .transpose()?;
            let command = UpdateBoltGroup {
                target_id: target,
                name: Some(request.name),
                inputs: request.input.bind(fastener, Some(&group.spec)),
            };
            (
                target,
                update_bolt_group(
                    &store,
                    &context,
                    &command,
                    definition.as_ref(),
                    &mut NoFault,
                )?,
            )
        }
    };
    Ok((
        Reply::BoltGroupChanged(ChangedElement {
            id,
            revision: (&change.revision).into(),
            replayed: change.replayed,
        }),
        Vec::new(),
    ))
}

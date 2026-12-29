// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! The steel IFC import (fork issue axisrow/BeamCraft#857, slice 1): one received IFC file becomes native members
//! of an editable project, or is refused as a whole.
//!
//! The reader ([`beamcraft_ifc::members`]) pins the member candidates: beam and column
//! products over extruded parametric or polyline profiles, with their placements in
//! millimetres and their designations. This adapter decides what they become:
//!
//! * A section whose designation answers in the catalogue named on the request
//!   ([`crate::library::open_lookup`], the same layered lookup `create-member` uses) becomes
//!   that catalogue profile, published as an immutable definition when the model does not
//!   hold it yet. When the catalogue dimensions and the file dimensions disagree beyond one
//!   millimetre the catalogue still wins and the disagreement is a listed loss.
//! * Without a catalogue answer the section is built from the file's own dimensions: a
//!   parametric family for an I-shape or a circular hollow, a centred rectangle for a
//!   rectangle profile, a custom section for an arbitrary polyline. No declared area or mass
//!   is invented: only a catalogue entry carries declared values.
//! * Every member is authored through the straight-member engine path, so the kernel
//!   evaluates exactly what a `create-member` would. All members and all new profile
//!   definitions of one import are published as ONE revision.
//!
//! Honesty limits of this slice: members import without a material binding; members carried
//! only as tessellations, skewed extrusions and profile-level placement offsets are reader
//! losses, not members; the reply lists losses capped like `ifc-inspect` and members capped
//! for the reply budget, while the store holds the full truth. Element identities are
//! derived from the file digest and the member's file order, so the same file always
//! resolves to the same identities and re-importing imported bytes refuses the members it
//! would duplicate instead of silently doubling them. A replay re-derives its reply from the
//! accepted revision with the catalogue as it answers now; the fingerprint check pins the
//! request, not the catalogue files.

use crate::definition::{DefinitionRecord, material_lookup, profile_lookup};
use crate::library::{Lookup, open_lookup};
use crate::plate::{check_footprint, decode, evaluate_decoded, part_mesh_change, prior_op_with};
use crate::publication::{PublishRequest, publish_revision};
use beamcraft_engine::footprint::Footprint;
use beamcraft_host::revision::{CommitHook, CommitOutcome, Committed, RevisionStore, Uuid7};
use beamcraft_ifc::members::{MemberCandidate, MemberFrame, MemberKind as FileKind, MemberProfile};
use beamcraft_ifc::read::{Loss, MAX_LOSSES as MAX_LISTED_LOSSES};
use beamcraft_layer_engine::OpenRequest;
use beamcraft_layer_engine::Reader;
use beamcraft_layer_engine::authored::{
    Change, Element, Placement as LayerPlacement, Prepare, schema_identity,
};
use beamcraft_model::command::Placement;
use beamcraft_model::command::label_is_valid;
use beamcraft_model::digest::ContentDigest;
use beamcraft_model::error::ErrorCode;
use beamcraft_model::id::{ElementId, OpId, ProjectId, RevisionId, WorkspaceId};
use beamcraft_model::limits::MAX_FOOTPRINT_ENTRIES;
use session::Refusal;
use session::pipeline::{
    Base, RevisionSummary, control, digest_of, host_uuid, load_base, open_base, summarize,
};
use std::collections::{BTreeMap, BTreeSet};
use steel::engine::committed::{MemberRecord, ids};
use steel::engine::member::create_straight_member;
use steel::engine::transaction::PriorOp;
use steel::layer as steel_layer;
use steel::layer::MemberKind as LayerKind;
use steel::model::command::{CreateStraightMember, MemberKind};
use steel::model::definition::SectionProperties;
use steel::model::section::{CustomSection, ParametricSection, SectionFamily, SectionShape};

/// The tolerance in millimetres within which a catalogue extent and the file's dimensions
/// count as the same section.
const DIMENSION_TOLERANCE_MM: f64 = 1.0;

/// Members listed in the reply; the store holds the full truth beyond it.
const MAX_MEMBERS_LISTED: usize = 256;

/// Members one import admits at most, whatever their sections: the layer engine bounds the
/// footprint of one prepare at 4096 entries, and a member costs eight of them (the read of its
/// own lifecycle and its seven written groups) beside the two of every profile definition the
/// import publishes. A delivery reaches the other bound of one prepare first, its 1 MiB of
/// input: a member with a catalogue I-section mesh costs about 3.5 KB of it, so about 300.
pub const MAX_MEMBERS_PER_IMPORT: usize = (MAX_FOOTPRINT_ENTRIES - 2) / 8;

// The refusal spells the bound out; this keeps the number and the constant together.
const _: () = assert!(MAX_MEMBERS_PER_IMPORT == 511);

/// The refusal of a delivery that does not fit one revision. Nothing is written: the delivery
/// is split and imported in parts.
fn over_one_revision() -> Refusal {
    refusal(
        ErrorCode::LimitExceeded,
        "the file holds more members than one revision admits (511 by its footprint, fewer \
         by the 1 MiB of input one revision takes); split the delivery and import it in parts",
    )
}

/// Inputs of one `import-ifc` call beyond the file bytes themselves.
#[derive(Debug, Clone)]
pub struct ImportRequest {
    /// The logical operation. A retry with the same id and identical content is a replay.
    pub op_id: OpId,
    /// Identity of the revision this call creates.
    pub revision_id: RevisionId,
    /// The creating actor (trusted context, `bim:createdBy`).
    pub actor: Uuid7,
    /// Project of a store that has no revision yet. Ignored otherwise.
    pub project: ProjectId,
    /// Workspace of a store that has no revision yet. Ignored otherwise.
    pub workspace: WorkspaceId,
    /// A single profile library file; an alternative to `environment`.
    pub library: Option<String>,
    /// An environment file whose profile libraries answer, weakest last.
    pub environment: Option<String>,
    /// A user library consulted before both of the above.
    pub user_library: Option<String>,
    /// The configuration directory whose firm libraries join an environment lookup; the
    /// application data when `None`.
    pub config_dir: Option<std::path::PathBuf>,
}

/// One imported member as the reply names it.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportedMember {
    /// The element identity, derived from the file digest and the member's file order.
    pub id: ElementId,
    /// The label the member carries: the product name, else the designation, else the kind.
    pub name: String,
    /// `beam` or `column`.
    pub kind: &'static str,
    /// The profile designation the file declared, when it did.
    pub designation: Option<String>,
    /// The pinned profile definition.
    pub profile: ContentDigest,
    /// Whether the profile came from the catalogue (`true`) or was built from the file's
    /// own dimensions (`false`).
    pub profile_from_catalogue: bool,
    /// The world axis points in millimetres: the placement origin and the extrusion end.
    pub axis_world_mm: [[f64; 3]; 2],
}

/// The result of one `import-ifc` call.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportOutcome {
    /// True when the same operation was already committed and nothing was written.
    pub replayed: bool,
    /// The revision that holds the import (or held it, on a replay).
    pub revision: RevisionSummary,
    /// SHA-256 of the exact source bytes.
    pub digest: ContentDigest,
    /// Size of the source bytes.
    pub bytes: u64,
    /// The declared `FILE_SCHEMA` token.
    pub schema: Option<String>,
    /// Beams, columns and plates seen, including products skipped with a loss.
    pub products: u64,
    /// Members authored (or re-derived, on a replay).
    pub imported: usize,
    /// How many of them are beams.
    pub beams: usize,
    /// How many of them are columns.
    pub columns: usize,
    /// Products skipped with a loss. Omitted features do not add to this count.
    pub skipped: usize,
    /// New profile definitions this import publishes (or published, on a replay).
    pub profiles_published: usize,
    /// Profile definitions the stage already held.
    pub profiles_reused: usize,
    /// The losses, capped like `ifc-inspect` lists them.
    pub losses: Vec<Loss>,
    /// True when losses beyond the cap were dropped.
    pub losses_truncated: bool,
    /// Instances per entity name over the whole file: what the delivery carried besides
    /// the members this slice imports.
    pub entity_names: BTreeMap<String, u64>,
    /// The imported members, capped at `MAX_MEMBERS_LISTED` for the reply.
    pub members: Vec<ImportedMember>,
    /// True when members beyond the reply cap were imported but not listed.
    pub members_truncated: bool,
}

/// One member resolved far enough to author, before the engine runs.
#[derive(Debug, Clone, PartialEq)]
struct Planned {
    id: ElementId,
    name: String,
    kind: MemberKind,
    designation: Option<String>,
    profile: ContentDigest,
    profile_from_catalogue: bool,
    placement: Placement,
    depth_mm: f64,
    axis_world_mm: [[f64; 3]; 2],
}

/// What the derivation resolved from the bytes, a lookup and a definition set: the same
/// inputs always give the same answer, so a replay can re-derive it against the accepted
/// revision.
#[derive(Debug, Default)]
struct Derivation {
    /// The profiles the members pin, deduplicated by digest.
    profiles: BTreeMap<ContentDigest, DefinitionRecord>,
    /// The stage's definitions merged with the pinned profiles: what the engine resolves a
    /// member's section against.
    merged: BTreeMap<ContentDigest, DefinitionRecord>,
    published: usize,
    reused: usize,
    planned: Vec<Planned>,
    losses: Vec<Loss>,
    beams: usize,
    columns: usize,
}

impl Derivation {
    fn push_loss(&mut self, loss: Loss) {
        self.losses.push(loss);
    }
}

/// Why one member of the derivation was skipped.
struct Skip {
    code: &'static str,
    detail: String,
}

fn skip(code: &'static str, detail: String) -> Skip {
    Skip { code, detail }
}

fn refusal(code: ErrorCode, message: &'static str) -> Refusal {
    Refusal::new(code, message)
}

/// The request fingerprint of one import attempt: the file digest and the catalogue choice.
/// An identical request under the same operation id replays; a different one is reuse.
fn import_fingerprint(
    members: &beamcraft_ifc::members::Members,
    request: &ImportRequest,
) -> Result<ContentDigest, Refusal> {
    let mut text = Vec::new();
    text.extend_from_slice(b"beamcraft-ifc-import 1");
    text.extend_from_slice(members.digest.as_bytes());
    for path in [
        request.library.as_deref(),
        request.environment.as_deref(),
        request.user_library.as_deref(),
    ] {
        text.push(0);
        text.extend_from_slice(path.unwrap_or("").as_bytes());
    }
    digest_of(&text)
}

/// Imports the steel members of one received IFC file into the store as one revision, or
/// replays an identical earlier attempt.
pub fn import_ifc(
    store: &RevisionStore,
    bytes: &[u8],
    request: &ImportRequest,
    hook: &mut dyn CommitHook,
) -> Result<ImportOutcome, Refusal> {
    let members = beamcraft_ifc::members::read_for_import(bytes).map_err(|error| match error {
        beamcraft_ifc::read::ReadError::NotAStepFile(_) => refusal(
            ErrorCode::InvalidArgument,
            "the source file is not an IFC STEP file",
        ),
        beamcraft_ifc::read::ReadError::TooLarge => refusal(
            ErrorCode::LimitExceeded,
            "the source file is larger than the 32 MiB input cap",
        ),
    })?;
    if !members.schema_recognized {
        return Err(refusal(
            ErrorCode::InvalidArgument,
            "the declared schema is outside the studied IFC4 subset; the import reads IFC4 \
             steel deliveries",
        ));
    }
    if members.members_truncated {
        return Err(refusal(
            ErrorCode::LimitExceeded,
            "the file holds more members than one import admits",
        ));
    }
    if members.members.is_empty() {
        return Err(refusal(
            ErrorCode::InvalidArgument,
            "the file holds no importable steel member; ifc-inspect and ifc-shapes report \
             what it does hold",
        ));
    }
    if members.members.len() > MAX_MEMBERS_PER_IMPORT {
        return Err(over_one_revision());
    }
    let fingerprint = import_fingerprint(&members, request)?;
    let op_host = host_uuid(&request.op_id.to_string())?;
    let (prior, recorded) = prior_op_with(store, &op_host, || Ok(fingerprint))?;
    let lookup = open_the_lookup(request)?;
    if let PriorOp::Accepted { fingerprint: bound } = prior {
        if bound != fingerprint {
            return Err(Refusal::new(
                ErrorCode::OpIdReuse,
                "this operation id was accepted with a different import request",
            ));
        }
        let Some((revision_id, sequence, manifest)) = recorded else {
            return Err(session::pipeline::integrity(
                "an accepted import has no recorded revision",
            ));
        };
        let revision = store.open_at(sequence)?;
        if revision.info().manifest_digest() != manifest
            || revision.info().revision().as_str() != revision_id
        {
            return Err(session::pipeline::integrity(
                "the accepted import revision does not match the ledger record",
            ));
        }
        let inspection = crate::plate::inspect_revision(&revision)?;
        // The accepted revision already holds the import's members and definitions, so the
        // existing-id check would refuse everything; the derivation runs without it and the
        // counts answer from the accepted stage.
        let derived = derive(
            &members.members,
            &members.digest,
            &lookup,
            &inspection.definitions,
            &BTreeSet::new(),
        );
        return Ok(outcome(members, derived, summarize(revision.info()), true));
    }
    let control = control();
    let (_head, base) = load_base(store, &request.project, &request.workspace)?;
    let base_request = open_base(&base)?;
    let (head_plates, head_members, definitions) = {
        let mut reader = Reader::default();
        let opened = reader.open(base_request.clone(), &control)?;
        let decoded = decode(&reader, &opened, &control)?;
        let (plates, members) = evaluate_decoded(&decoded)?;
        (plates, members, decoded.definitions)
    };
    let mut existing = ids(&head_plates);
    existing.extend(head_members.iter().map(|m| m.authored.id));
    let derived = derive(
        &members.members,
        &members.digest,
        &lookup,
        &definitions,
        &existing,
    );
    if derived.planned.is_empty() {
        return Err(refusal(
            ErrorCode::InvalidArgument,
            "every member of the file was refused; the loss list names why",
        ));
    }
    let committed = author_and_publish(
        store,
        base,
        base_request,
        request,
        &derived,
        &mut existing,
        fingerprint,
        op_host,
        hook,
    )?;
    if committed.outcome == CommitOutcome::Replayed {
        return Err(session::pipeline::integrity(
            "an unseen import was reported as replayed",
        ));
    }
    Ok(outcome(members, derived, summarize(&committed.info), false))
}

fn open_the_lookup(request: &ImportRequest) -> Result<Lookup, Refusal> {
    match (
        request.library.as_deref(),
        request.environment.as_deref(),
        request.user_library.as_deref(),
    ) {
        // No catalogue named: every section is built from the file's own dimensions.
        (None, None, None) => Ok(Lookup::new(Vec::new())),
        (Some(_), Some(_), _) => Err(refusal(
            ErrorCode::InvalidArgument,
            "--library and --environment are alternatives",
        )),
        (None, None, Some(_)) => Err(refusal(
            ErrorCode::InvalidArgument,
            "--user-library needs --library or --environment",
        )),
        (library, environment, user_library) => Ok(open_lookup(
            library,
            environment,
            user_library,
            request.config_dir.as_deref(),
        )?
        .lookup),
    }
}

/// The identity of one imported member: the file digest's leading bytes over the ordinal,
/// in the engine's fixed synthetic shape, so the same file always resolves to the same
/// identities and one ordinal is one member.
fn member_id(digest: &ContentDigest, ordinal: usize) -> Option<ElementId> {
    let bytes = digest.as_bytes();
    let mut high: u64 = 0;
    for byte in bytes.get(0..4)?.iter() {
        high = (high << 8) | u64::from(*byte);
    }
    let ordinal = u64::try_from(ordinal).ok()?;
    let low = (high << 16) | (ordinal & 0xFFFF);
    ElementId::parse(&format!("01990000-0000-7000-8000-{low:012x}")).ok()
}

/// Derives what the import would author, without touching the store. The same candidates,
/// lookup, definitions and existing ids always give the same derivation.
fn derive(
    candidates: &[MemberCandidate],
    digest: &ContentDigest,
    lookup: &Lookup,
    definitions: &BTreeMap<ContentDigest, DefinitionRecord>,
    existing: &BTreeSet<ElementId>,
) -> Derivation {
    let mut derived = Derivation::default();
    // The merged definition set the engine resolves against: the stage's own definitions
    // plus every profile this import publishes.
    let mut merged = definitions.clone();
    for (ordinal, candidate) in candidates.iter().enumerate() {
        let Some(id) = member_id(digest, ordinal) else {
            derived.push_loss(Loss {
                code: "IDENTITY_UNAVAILABLE",
                detail: format!(
                    "#{}: no element identity could be derived",
                    candidate.instance
                ),
            });
            continue;
        };
        if existing.contains(&id) {
            derived.push_loss(Loss {
                code: "MEMBER_ALREADY_PRESENT",
                detail: format!(
                    "#{instance}: this file's member {ordinal} is already in the model as \
                     {id}",
                    instance = candidate.instance
                ),
            });
            continue;
        }
        let planned = match plan(
            candidate,
            id,
            lookup,
            definitions,
            &mut derived,
            &mut merged,
        ) {
            Ok(planned) => planned,
            Err(why) => {
                derived.push_loss(Loss {
                    code: why.code,
                    detail: why.detail,
                });
                continue;
            }
        };
        match planned.kind {
            MemberKind::Beam => derived.beams += 1,
            MemberKind::Column => derived.columns += 1,
        }
        derived.planned.push(planned);
    }
    derived.merged = merged;
    derived
}

/// Resolves one candidate into a planned member: the section record (catalogue first, the
/// file's own dimensions second), the merged definition set and the rigid placement.
fn plan(
    candidate: &MemberCandidate,
    id: ElementId,
    lookup: &Lookup,
    definitions: &BTreeMap<ContentDigest, DefinitionRecord>,
    derived: &mut Derivation,
    merged: &mut BTreeMap<ContentDigest, DefinitionRecord>,
) -> Result<Planned, Skip> {
    let (record, from_catalogue) = section_record(candidate, lookup, derived)?;
    let resource = record.resource().map_err(|error| {
        skip(
            "PROFILE_REFUSED",
            format!(
                "#{instance}: the section is not representable ({message})",
                instance = candidate.instance,
                message = error.message
            ),
        )
    })?;
    let digest = resource.digest;
    if derived.profiles.contains_key(&digest) {
        // Already counted for this import.
    } else if definitions.contains_key(&digest) {
        derived.reused += 1;
    } else {
        derived.published += 1;
    }
    derived
        .profiles
        .entry(digest)
        .or_insert_with(|| record.clone());
    merged.insert(digest, record);
    let placement = placement_of(&candidate.placement).map_err(|why| {
        skip(
            "MEMBER_PLACEMENT_UNREADABLE",
            format!("#{}: {why}", candidate.instance),
        )
    })?;
    let name = candidate
        .name
        .clone()
        .filter(|text| label_is_valid(text))
        .or_else(|| {
            candidate
                .designation
                .clone()
                .filter(|text| label_is_valid(text))
        })
        .unwrap_or_else(|| candidate.kind.token().to_owned());
    // The local axis runs from the section plane's origin along the extrusion; the world
    // axis is that line placed.
    let frame = &candidate.placement;
    let axis_world = [
        frame.origin_mm,
        [
            frame.origin_mm[0] + frame.z[0] * candidate.depth_mm,
            frame.origin_mm[1] + frame.z[1] * candidate.depth_mm,
            frame.origin_mm[2] + frame.z[2] * candidate.depth_mm,
        ],
    ];
    Ok(Planned {
        id,
        name,
        kind: match candidate.kind {
            FileKind::Beam => MemberKind::Beam,
            FileKind::Column => MemberKind::Column,
        },
        designation: candidate.designation.clone(),
        profile: digest,
        profile_from_catalogue: from_catalogue,
        placement,
        depth_mm: candidate.depth_mm,
        axis_world_mm: axis_world,
    })
}

/// The definition record of one candidate's section: the catalogue entry for its
/// designation, else a parametric or custom section from the file's own dimensions. No
/// declared area or mass is invented.
fn section_record(
    candidate: &MemberCandidate,
    lookup: &Lookup,
    derived: &mut Derivation,
) -> Result<(DefinitionRecord, bool), Skip> {
    if let Some(designation) = candidate.designation.as_deref() {
        match lookup.find(designation) {
            Ok((_source, entry)) => {
                // The catalogue wins; a disagreement with the file's dimensions beyond the
                // tolerance is disclosed, never silently flattened.
                if extent_disagrees(&entry.record, &candidate.profile) {
                    derived.push_loss(Loss {
                        code: "DESIGNATION_DIMENSION_MISMATCH",
                        detail: format!(
                            "#{instance}: the catalogue dimensions of {designation} disagree \
                             with the file's beyond {DIMENSION_TOLERANCE_MM} mm; the \
                             catalogue profile is used",
                            instance = candidate.instance
                        ),
                    });
                }
                return Ok((entry.record.clone(), true));
            }
            Err(error) if error.code == ErrorCode::NotFound => {}
            Err(error) => {
                return Err(skip(
                    "CATALOGUE_ENTRY_REFUSED",
                    format!(
                        "#{instance}: the catalogue refused the designation {designation}: \
                         {message}",
                        instance = candidate.instance,
                        message = error.message
                    ),
                ));
            }
        }
    }
    let designation = candidate
        .designation
        .clone()
        .filter(|text| label_is_valid(text));
    let section = SectionProperties {
        designation,
        standard: None,
        area_mm2: None,
        mass_per_meter_kg: None,
        surface_per_meter_m2: None,
        display_name: None,
        area_convention: Default::default(),
    };
    let record = match &candidate.profile {
        MemberProfile::IShape {
            h_mm,
            b_mm,
            tw_mm,
            tf_mm,
            r_mm,
        } => DefinitionRecord::SectionProfile {
            shape: SectionShape::Parametric(
                ParametricSection::new(
                    SectionFamily::IShape,
                    vec![*h_mm, *b_mm, *tw_mm, *tf_mm, *r_mm],
                )
                .map_err(|error| {
                    skip(
                        "PROFILE_REFUSED",
                        format!(
                            "#{instance}: the file's I-shape dimensions are not a \
                             representable section ({field})",
                            instance = candidate.instance,
                            field = error.field
                        ),
                    )
                })?,
            ),
            section,
        },
        MemberProfile::Rectangle {
            width_mm,
            height_mm,
        } => DefinitionRecord::RectangleProfile {
            width_mm: *width_mm,
            height_mm: *height_mm,
            section,
        },
        MemberProfile::Chs {
            diameter_mm,
            wall_mm,
        } => DefinitionRecord::SectionProfile {
            shape: SectionShape::Parametric(
                ParametricSection::new(SectionFamily::Chs, vec![*diameter_mm, *wall_mm]).map_err(
                    |error| {
                        skip(
                            "PROFILE_REFUSED",
                            format!(
                                "#{instance}: the file's circular hollow dimensions are not \
                                 a representable section ({field})",
                                instance = candidate.instance,
                                field = error.field
                            ),
                        )
                    },
                )?,
            ),
            section,
        },
        MemberProfile::Custom {
            outer_mm,
            cavities_mm,
        } => DefinitionRecord::SectionProfile {
            shape: SectionShape::Custom(CustomSection {
                outer: without_closing_point(outer_mm).to_vec(),
                cavities: cavities_mm
                    .iter()
                    .map(|cavity| without_closing_point(cavity).to_vec())
                    .collect(),
            }),
            section,
        },
    };
    Ok((record, false))
}

/// A contour's points without its closing point: a closed polyline repeats the first point
/// last (`IfcPolyline` is closed exactly then), and a section keeps that point once. A contour
/// whose last point differs is returned as it is.
fn without_closing_point(points: &[[f64; 2]]) -> &[[f64; 2]] {
    match points.split_last() {
        Some((last, head)) if head.first() == Some(last) => head,
        _ => points,
    }
}

/// Whether the extent of a catalogue record disagrees with the file's declared dimensions
/// beyond [`DIMENSION_TOLERANCE_MM`]. A record without a comparable extent (a custom
/// outline, a material or fastener entry) never disagrees here.
fn extent_disagrees(record: &DefinitionRecord, profile: &MemberProfile) -> bool {
    let Some((catalogue_width, catalogue_height)) = catalogue_extent(record) else {
        return false;
    };
    let Some((file_width, file_height)) = file_extent(profile) else {
        return false;
    };
    (catalogue_width - file_width).abs() > DIMENSION_TOLERANCE_MM
        || (catalogue_height - file_height).abs() > DIMENSION_TOLERANCE_MM
}

/// The width and height a catalogue profile record declares, in millimetres; the leading
/// family dimensions, which is what the file's extents can be compared against.
fn catalogue_extent(record: &DefinitionRecord) -> Option<(f64, f64)> {
    match record {
        DefinitionRecord::RectangleProfile {
            width_mm,
            height_mm,
            ..
        } => Some((*width_mm, *height_mm)),
        DefinitionRecord::SectionProfile { shape, .. } => match shape {
            SectionShape::Parametric(parametric) => {
                let values = parametric.values();
                let height = *values.first()?;
                let width = *values.get(1)?;
                if parametric.family() == SectionFamily::Chs {
                    Some((height, height))
                } else {
                    Some((width, height))
                }
            }
            SectionShape::Custom(_) => None,
        },
        DefinitionRecord::Material { .. } | DefinitionRecord::Fastener { .. } => None,
    }
}

/// The width and height the file declares for one member profile.
fn file_extent(profile: &MemberProfile) -> Option<(f64, f64)> {
    match profile {
        MemberProfile::IShape { h_mm, b_mm, .. } => Some((*b_mm, *h_mm)),
        MemberProfile::Rectangle {
            width_mm,
            height_mm,
        } => Some((*width_mm, *height_mm)),
        MemberProfile::Chs { diameter_mm, .. } => Some((*diameter_mm, *diameter_mm)),
        // A polyline profile's bounding box is not what a designation comparison can judge,
        // so a custom profile never disagrees here.
        MemberProfile::Custom { .. } => None,
    }
}

/// The rigid placement of a member frame as the engine commands carry it: the translation
/// and the quaternion of the frame's rotation. The reader's frames are orthonormal and
/// proper by construction; a frame that fails the rotation test is refused, not normalized
/// into a lie.
fn placement_of(frame: &MemberFrame) -> Result<Placement, &'static str> {
    let orientation =
        quaternion_of(&frame.x, &frame.y, &frame.z).ok_or("the frame is not a rotation")?;
    Ok(Placement {
        translation_mm: frame.origin_mm,
        orientation_xyzw: orientation,
    })
}

/// The `(x, y, z, w)` quaternion of the rotation matrix whose columns are `x`, `y`, `z`.
/// `None` when the columns are not a proper rotation.
fn quaternion_of(x: &[f64; 3], y: &[f64; 3], z: &[f64; 3]) -> Option<[f64; 4]> {
    let m = [[x[0], y[0], z[0]], [x[1], y[1], z[1]], [x[2], y[2], z[2]]];
    let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    if !det.is_finite() || (det - 1.0).abs() > 1e-6 {
        return None;
    }
    let trace = m[0][0] + m[1][1] + m[2][2];
    let mut q = if trace > 0.0 {
        let w = (trace + 1.0).sqrt() / 2.0;
        [
            (m[2][1] - m[1][2]) / (4.0 * w),
            (m[0][2] - m[2][0]) / (4.0 * w),
            (m[1][0] - m[0][1]) / (4.0 * w),
            w,
        ]
    } else if m[0][0] > m[1][1] && m[0][0] > m[2][2] {
        let s = (1.0 + m[0][0] - m[1][1] - m[2][2]).sqrt();
        [
            s / 2.0,
            (m[0][1] + m[1][0]) / (2.0 * s),
            (m[0][2] + m[2][0]) / (2.0 * s),
            (m[2][1] - m[1][2]) / (2.0 * s),
        ]
    } else if m[1][1] > m[2][2] {
        let s = (1.0 + m[1][1] - m[0][0] - m[2][2]).sqrt();
        [
            (m[0][1] + m[1][0]) / (2.0 * s),
            s / 2.0,
            (m[1][2] + m[2][1]) / (2.0 * s),
            (m[0][2] - m[2][0]) / (2.0 * s),
        ]
    } else {
        let s = (1.0 + m[2][2] - m[0][0] - m[1][1]).sqrt();
        [
            (m[0][2] + m[2][0]) / (2.0 * s),
            (m[1][2] + m[2][1]) / (2.0 * s),
            s / 2.0,
            (m[1][0] - m[0][1]) / (2.0 * s),
        ]
    };
    // Normalize; a proper rotation's quaternion is unit up to floating point, and the
    // placement contract wants the norm within 1e-6 of one.
    let norm = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if !norm.is_finite() || norm <= 0.0 {
        return None;
    }
    for value in &mut q {
        *value /= norm;
    }
    Some(q)
}

/// Authors every planned member and publishes the whole import as one revision: the new
/// profile definitions as resources, one create per member, the engine's per-member outcome
/// for the derived meshes, and the union footprint. The commit fingerprint is the request
/// fingerprint, so the ledger pins the same identity the replay check compares.
#[allow(clippy::too_many_arguments)]
fn author_and_publish(
    store: &RevisionStore,
    base: Base,
    base_request: OpenRequest,
    request: &ImportRequest,
    derived: &Derivation,
    existing: &mut BTreeSet<ElementId>,
    fingerprint: ContentDigest,
    op_host: Uuid7,
    hook: &mut dyn CommitHook,
) -> Result<Committed, Refusal> {
    let Base {
        project,
        workspace,
        generation: base_generation,
        expected,
        ..
    } = base;
    let merged = derived.merged.clone();
    let mut changes: Vec<Change> = Vec::new();
    let mut footprint: Option<Footprint> = None;
    for planned in &derived.planned {
        let command = CreateStraightMember {
            new_id: planned.id,
            kind: planned.kind,
            name: planned.name.clone(),
            class: 0,
            axis_points_mm: [[0.0, 0.0, 0.0], [0.0, 0.0, planned.depth_mm]],
            profile_digest: planned.profile,
            placement: planned.placement,
            roll_rad: None,
            section_placement: None,
            material_digest: None,
        };
        let outcome = create_straight_member(
            &command,
            &|id: &ElementId| existing.contains(id),
            &profile_lookup(&merged),
            &material_lookup(&merged),
        )
        .map_err(|error| {
            Refusal::new(
                error.code,
                "a planned member was refused by the engine; the derivation and the stage \
                 disagree",
            )
        })?;
        footprint = Some(match footprint.take() {
            Some(previous) => previous
                .union(outcome.footprint.clone())
                .map_err(|_| over_one_revision())?,
            None => outcome.footprint.clone(),
        });
        let record = MemberRecord {
            authored: outcome.authored.clone(),
            body: outcome.body.clone(),
            quantities: outcome.quantities,
        };
        let [qx, qy, qz, qw] = record.authored.placement.orientation_xyzw;
        changes.push(Change::PartClass {
            id: record.authored.id.to_string(),
            class: record.authored.class,
        });
        changes.push(Change::Create(Element {
            id: record.authored.id.to_string(),
            name: record.authored.name.clone(),
            shape: steel_layer::member(steel_layer::MemberShape {
                kind: match record.authored.kind {
                    MemberKind::Beam => LayerKind::Beam,
                    MemberKind::Column => LayerKind::Column,
                },
                curved: record.authored.curved,
                axis_mm: record.authored.axis_points_mm.clone(),
                profile: record.authored.profile,
                roll_rad: record.authored.roll_rad,
                placement: record.authored.section_placement,
                cuts: Vec::new(),
            }),
            placement: LayerPlacement {
                translation_mm: record.authored.placement.translation_mm,
                orientation_xyzw: [qx, qy, qz, qw],
            },
            material: record.authored.material,
        }));
        changes.push(part_mesh_change(&record)?);
        existing.insert(record.authored.id);
    }
    for record in derived.profiles.values() {
        let define = Footprint::for_define(record.resource()?.digest);
        footprint = Some(match footprint.take() {
            Some(previous) => previous.union(define).map_err(|_| over_one_revision())?,
            None => define,
        });
    }
    let resources = derived
        .profiles
        .values()
        .map(|record| record.resource())
        .collect::<Result<Vec<_>, _>>()?;
    let footprint = footprint.ok_or_else(|| {
        session::pipeline::integrity("an import without members reached authoring")
    })?;
    let schema = schema_identity()?;
    let (mut author, opened) =
        crate::scope::open_author(store, base_request, false, schema, &control())?;
    // One prepare refuses the input it cannot charge before anything is written; the refusal
    // then names the delivery's remedy, not the engine's budget.
    let prepared = author
        .prepare(
            Prepare {
                context: opened.context.clone(),
                op_id: request.op_id.to_string(),
                actor: request.actor.to_string(),
                schema,
                resources,
                changes,
            },
            &control(),
        )
        .map_err(|error| match error.code {
            ErrorCode::LimitExceeded => over_one_revision(),
            _ => Refusal::from(error),
        })?;
    check_footprint(&prepared, &footprint)?;
    publish_revision(
        store,
        &PublishRequest {
            footprint: &footprint,
            fingerprint,
            prepared: &prepared,
            schema,
            project: &project,
            workspace: &workspace,
            revision_id: &request.revision_id,
            op: op_host,
            base_generation,
            expected: &expected,
        },
        hook,
    )
}

/// The reply facts from the reader, the derivation and the revision.
fn outcome(
    members: beamcraft_ifc::members::Members,
    derived: Derivation,
    revision: RevisionSummary,
    replayed: bool,
) -> ImportOutcome {
    let mut losses = members.losses;
    let mut losses_truncated = members.losses_truncated;
    for loss in derived.losses {
        if losses.len() < MAX_LISTED_LOSSES {
            losses.push(loss);
        } else {
            losses_truncated = true;
        }
    }
    let members_listed = derived
        .planned
        .iter()
        .take(MAX_MEMBERS_LISTED)
        .map(|planned| ImportedMember {
            id: planned.id,
            name: planned.name.clone(),
            kind: planned.kind.as_str(),
            designation: planned.designation.clone(),
            profile: planned.profile,
            profile_from_catalogue: planned.profile_from_catalogue,
            axis_world_mm: planned.axis_world_mm,
        })
        .collect::<Vec<_>>();
    ImportOutcome {
        replayed,
        revision,
        digest: members.digest,
        bytes: members.bytes,
        schema: members.schema_token,
        products: members.product_count,
        imported: derived.planned.len(),
        beams: derived.beams,
        columns: derived.columns,
        // Every beam, column or plate seen either imported or was skipped:
        // the reader's own refusals and the mapping's skips both land here, and their
        // loss entries say which.
        skipped: members
            .product_count
            .saturating_sub(derived.planned.len() as u64) as usize,
        profiles_published: derived.published,
        profiles_reused: derived.reused,
        losses,
        losses_truncated,
        entity_names: members.entity_names,
        members: members_listed,
        members_truncated: derived.planned.len() > MAX_MEMBERS_LISTED,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

    use super::*;
    use crate::plate::inspect;
    use crate::project::{ProjectContext, create_project};
    use beamcraft_host::ids::IdSource;
    use beamcraft_host::revision::{NoFault, RevisionStore};
    use beamcraft_host::storage::BlobStore;
    use beamcraft_ifc::{
        ElementData, Entity, ExportModel, Limits, Mesh, Pose, ProfileData, ProfileShape,
        SectionSolid, write_ifc,
    };
    use beamcraft_model::digest::Sha256;
    use beamcraft_model::id::Uuid7 as ModelUuid7;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    static NEXT: AtomicU32 = AtomicU32::new(0);

    /// A contributor-original synthetic IFC4 steel file: one column over an I-shape
    /// profile and one rotated beam over a circular hollow profile.
    fn steel_file(width: f64, depth: f64) -> String {
        [
            "ISO-10303-21;",
            "HEADER;",
            "FILE_SCHEMA(('IFC4'));",
            "ENDSEC;",
            "DATA;",
            "#1=IFCPROJECT('0YvucVMOX9kw8jhtQ9abcd',*,$,$,$,$,$,(#2),#3);",
            "#2=IFCGEOMETRICREPRESENTATIONCONTEXT($,'Model',3,1.E-05,#4,$);",
            "#3=IFCUNITASSIGNMENT((#5));",
            "#4=IFCAXIS2PLACEMENT3D(#6,$,$);",
            "#5=IFCSIUNIT(*,.LENGTHUNIT.,.MILLI.,.METRE.);",
            "#6=IFCCARTESIANPOINT((0.,0.,0.));",
            "#20=IFCCOLUMN('1Anr5VMOX0PO8jvHqZabcd',*,'C-1',$,$,#21,#22,$,.NOTDEFINED.);",
            "#21=IFCLOCALPLACEMENT($,#23);",
            "#22=IFCPRODUCTDEFINITIONSHAPE($,$,(#24));",
            "#23=IFCAXIS2PLACEMENT3D(#6,$,$);",
            "#24=IFCSHAPEREPRESENTATION(#2,'Body','SweptSolid',(#25));",
            "#25=IFCEXTRUDEDAREASOLID(#26,$,#27,3000.);",
            &format!("#26=IFCISHAPEPROFILEDEF(.AREA.,'HEA200',$,{width},{depth},6.5,10.,8.);"),
            "#27=IFCDIRECTION((0.,0.,1.));",
            "#30=IFCBEAM('2Bnr5VMOX0PO8jvHqZabcd',*,'B-1',$,$,#31,#32,$,.NOTDEFINED.);",
            "#31=IFCLOCALPLACEMENT($,#33);",
            "#32=IFCPRODUCTDEFINITIONSHAPE($,$,(#34));",
            "#33=IFCAXIS2PLACEMENT3D(#35,#36,#37);",
            "#34=IFCSHAPEREPRESENTATION(#2,'Body','SweptSolid',(#38));",
            "#38=IFCEXTRUDEDAREASOLID(#39,$,#27,2500.);",
            "#39=IFCCIRCLEHOLLOWPROFILEDEF(.AREA.,'CHS219',$,109.5,8.);",
            "#35=IFCCARTESIANPOINT((10.,20.,30.));",
            "#36=IFCDIRECTION((0.,0.,1.));",
            "#37=IFCDIRECTION((0.,1.,0.));",
            "ENDSEC;",
            "END-ISO-10303-21;",
            "",
        ]
        .join("\n")
    }

    /// A project created in a fresh temporary folder, opened as a store.
    fn fresh_project() -> (PathBuf, RevisionStore) {
        let root = std::env::temp_dir().join(format!(
            "beamcraft-ifc-import-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let parent = root.join("projects");
        std::fs::create_dir_all(&parent).unwrap();
        let mut ids = IdSource::system();
        let mut fresh = || ids.next_id().unwrap().to_string();
        let context = ProjectContext {
            op_id: OpId::parse(&fresh()).unwrap(),
            revision_id: RevisionId::parse(&fresh()).unwrap(),
            actor: ModelUuid7::parse(&fresh()).unwrap(),
            project: ProjectId::from_uuid(ids.next_id().unwrap()),
            workspace: WorkspaceId::from_uuid(ids.next_id().unwrap()),
        };
        create_project(&parent, "proj", None, &context, &mut NoFault).unwrap();
        let dir = parent.join("proj");
        let store = RevisionStore::new(BlobStore::new(dir.clone()).unwrap());
        (root, store)
    }

    fn request() -> ImportRequest {
        let mut ids = IdSource::system();
        let mut fresh = || ids.next_id().unwrap().to_string();
        ImportRequest {
            op_id: OpId::parse(&fresh()).unwrap(),
            revision_id: RevisionId::parse(&fresh()).unwrap(),
            actor: Uuid7::parse(&fresh()).unwrap(),
            project: ProjectId::from_uuid(ids.next_id().unwrap()),
            workspace: WorkspaceId::from_uuid(ids.next_id().unwrap()),
            library: None,
            environment: None,
            user_library: None,
            config_dir: None,
        }
    }

    fn with_library(request: &mut ImportRequest, path: &std::path::Path) {
        request.library = Some(path.to_string_lossy().into_owned());
    }

    fn import(store: &RevisionStore, file: &str, request: &ImportRequest) -> ImportOutcome {
        import_ifc(store, file.as_bytes(), request, &mut NoFault).unwrap()
    }

    #[test]
    fn a_steel_file_imports_its_members_as_one_revision() {
        let (_root, store) = fresh_project();
        let file = steel_file(200.0, 190.0);
        let outcome = import(&store, &file, &request());
        assert!(!outcome.replayed);
        assert_eq!(outcome.imported, 2);
        assert_eq!(outcome.beams, 1);
        assert_eq!(outcome.columns, 1);
        assert_eq!(outcome.skipped, 0);
        assert_eq!(outcome.profiles_published, 2);
        assert_eq!(outcome.profiles_reused, 0);
        assert!(outcome.losses.is_empty(), "{:?}", outcome.losses);
        assert_eq!(outcome.revision.sequence, 2);
        assert_eq!(outcome.members.len(), 2);
        // The column: identity placement, axis from the section plane's origin along the
        // extrusion, exactly what the file declared.
        let column = &outcome.members[0];
        assert_eq!(column.kind, "column");
        assert_eq!(column.designation.as_deref(), Some("HEA200"));
        assert!(!column.profile_from_catalogue);
        assert_eq!(column.axis_world_mm, [[0.0; 3], [0.0, 0.0, 3000.0]]);
        // The beam: rotated about Z by a quarter turn and translated; the world axis runs
        // along the frame's z column, which the rotation keeps at world z.
        let beam = &outcome.members[1];
        assert_eq!(beam.kind, "beam");
        assert_eq!(beam.designation.as_deref(), Some("CHS219"));
        assert_eq!(beam.axis_world_mm[0], [10.0, 20.0, 30.0]);
        assert_eq!(beam.axis_world_mm[1], [10.0, 20.0, 2530.0]);
        // The store holds both members, evaluated like any created member.
        let inspection = inspect(&store).unwrap();
        assert_eq!(inspection.members.len(), 2);
        let authored = &inspection.members[0].authored;
        assert_eq!(authored.axis_points_mm, [[0.0; 3], [0.0, 0.0, 3000.0]]);
        assert_eq!(authored.placement.translation_mm, [0.0; 3]);
        // The same identities answer on a second read: they derive from the file digest.
        assert_eq!(inspection.members[0].authored.id, column.id);
        assert_eq!(inspection.members[1].authored.id, beam.id);
        // The quantities are live like any created member's.
        assert_eq!(
            inspection.members[0].quantities.volume_status,
            steel::engine::command::QuantityStatus::Current
        );
    }

    #[test]
    fn a_re_import_of_the_same_bytes_refuses_its_duplicates() {
        let (_root, store) = fresh_project();
        let file = steel_file(200.0, 190.0);
        import(&store, &file, &request());
        let second = import_ifc(&store, file.as_bytes(), &request(), &mut NoFault);
        let error = second.unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidArgument);
        assert!(
            error
                .message
                .contains("every member of the file was refused"),
            "{error}"
        );
    }

    #[test]
    fn a_retried_import_with_the_same_operation_replays() {
        let (_root, store) = fresh_project();
        let file = steel_file(200.0, 190.0);
        let first = request();
        let outcome = import(&store, &file, &first);
        let replay = import(&store, &file, &first);
        assert!(replay.replayed);
        assert_eq!(replay.revision.revision_id, outcome.revision.revision_id);
        assert_eq!(replay.imported, outcome.imported);
    }

    #[test]
    fn a_file_with_no_importable_member_is_refused_as_a_whole() {
        let (_root, store) = fresh_project();
        let file = [
            "ISO-10303-21;",
            "HEADER;",
            "FILE_SCHEMA(('IFC4'));",
            "ENDSEC;",
            "DATA;",
            "#1=IFCPROJECT('0YvucVMOX9kw8jhtQ9abcd',*,$,$,$,$,$,(#2),#3);",
            "#2=IFCUNITASSIGNMENT((#3));",
            "#3=IFCSIUNIT(*,.LENGTHUNIT.,.MILLI.,.METRE.);",
            "ENDSEC;",
            "END-ISO-10303-21;",
            "",
        ]
        .join("\n");
        let error = import_ifc(&store, file.as_bytes(), &request(), &mut NoFault).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidArgument);
        assert!(
            error.message.contains("no importable steel member"),
            "{error}"
        );
    }

    #[test]
    fn a_refused_member_is_a_listed_loss_and_the_rest_imports() {
        let (_root, store) = fresh_project();
        let mut file = steel_file(200.0, 190.0);
        // A third member over a tapered-flange I profile: refused, not flattened.
        file = file.replace(
            "ENDSEC;\nEND-ISO-10303-21;",
            "#50=IFCBEAM('0YvucVMOX9kw8jhtQ9abcd',*,'B-2',$,$,#51,#52,$,.NOTDEFINED.);\n\
             #51=IFCLOCALPLACEMENT($,#23);\n\
             #52=IFCPRODUCTDEFINITIONSHAPE($,$,(#53));\n\
             #53=IFCSHAPEREPRESENTATION(#2,'Body','SweptSolid',(#54));\n\
             #54=IFCEXTRUDEDAREASOLID(#55,$,#27,2000.);\n\
             #55=IFCISHAPEPROFILEDEF(.AREA.,'INP200',$,200.,200.,8.5,12.,$,$,14.);\n\
             ENDSEC;\nEND-ISO-10303-21;",
        );
        let outcome = import(&store, &file, &request());
        assert_eq!(outcome.imported, 2);
        assert_eq!(outcome.skipped, 1);
        assert!(
            outcome
                .losses
                .iter()
                .any(|l| l.code == "PROFILE_SLOPE_UNSUPPORTED"),
            "{:?}",
            outcome.losses
        );
    }

    /// A one-entry profile library, as the A07 library format writes it.
    fn library_file(dir: &std::path::Path, designation: &str) -> PathBuf {
        let text = format!(
            "#usda 1.0\n(\n    metersPerUnit = 0.001\n    upAxis = \"Z\"\n    \
             customLayerData = {{\n        string \"bim:library:id\" = \"ifc-import-test\"\n \
             \x20   }}\n)\ndef Scope \"Library\" {{\n    def Scope \"Profiles\" {{\n        \
             def Scope \"A\" {{\n            string steel:profile:designation = \
             \"{designation}\"\n            token steel:profile:family = \"i_shape\"\n     \
             \x20      double steel:profile:hMm = 190\n            double \
             steel:profile:bMm = 200\n            double steel:profile:twMm = 6.5\n     \
             \x20      double steel:profile:tfMm = 10\n            double \
             steel:profile:rMm = 8\n            string steel:profile:standard = \
             \"Synthetic\"\n        }}\n    }}\n}}\n"
        );
        let path = dir.join("profiles.usda");
        std::fs::write(&path, text).unwrap();
        path
    }

    #[test]
    fn a_catalogue_designation_publishes_the_library_profile() {
        let (root, store) = fresh_project();
        let path = library_file(&root, "HEA200");
        let mut request = request();
        with_library(&mut request, &path);
        let file = steel_file(200.0, 190.0);
        let outcome = import(&store, &file, &request);
        // The column's designation answers in the catalogue and its dimensions agree with
        // the library row: the catalogue profile is published and pinned. The beam's CHS
        // has no catalogue row, so it keeps the file's own dimensions.
        let column = &outcome.members[0];
        assert!(column.profile_from_catalogue);
        assert!(!outcome.members[1].profile_from_catalogue);
        assert_ne!(column.profile, outcome.members[1].profile);
        assert_eq!(outcome.profiles_published, 2);
        assert!(
            !outcome
                .losses
                .iter()
                .any(|l| l.code == "DESIGNATION_DIMENSION_MISMATCH")
        );
        // The library definition is in the store with its designation.
        let inspection = inspect(&store).unwrap();
        let named = inspection
            .definitions
            .values()
            .find(|record| record.display_name() == Some("HEA200"))
            .expect("the catalogue profile is published");
        assert_eq!(named.display_name(), Some("HEA200"));
        // The store's pinned digest is the catalogue entry's own content digest.
        let entry = crate::library::load_bytes(std::fs::read(&path).unwrap()).unwrap();
        let expected = entry.entry("HEA200").unwrap();
        let resource = expected.record.resource().unwrap();
        assert_eq!(column.profile, resource.digest);
    }

    #[test]
    fn a_designation_dimension_disagreement_wins_the_catalogue_and_a_loss() {
        let (root, store) = fresh_project();
        let path = library_file(&root, "HEA200");
        let mut request = request();
        with_library(&mut request, &path);
        // The file draws a 400 by 500 section but calls it HEA200: the catalogue wins and
        // the disagreement is listed.
        let file = steel_file(400.0, 500.0);
        let outcome = import(&store, &file, &request);
        let column = &outcome.members[0];
        assert!(column.profile_from_catalogue);
        assert!(
            outcome
                .losses
                .iter()
                .any(|l| l.code == "DESIGNATION_DIMENSION_MISMATCH"),
            "{:?}",
            outcome.losses
        );
    }

    /// The catalogue rows of the `russia` environment (GOST 26020-83) the round trip uses:
    /// designation, depth, width, web, flange and root radius, in millimetres.
    const ROWS: [(&str, f64, f64, f64, f64, f64); 10] = [
        ("20B1", 200.0, 100.0, 5.6, 8.5, 12.0),
        ("23B1", 230.0, 110.0, 5.6, 9.0, 12.0),
        ("26B1", 258.0, 120.0, 5.8, 8.5, 12.0),
        ("26B2", 261.0, 120.0, 6.0, 10.0, 12.0),
        ("30B1", 296.0, 140.0, 5.8, 8.5, 15.0),
        ("30B2", 299.0, 140.0, 6.0, 10.0, 15.0),
        ("35B1", 346.0, 155.0, 6.2, 8.5, 18.0),
        ("40B1", 392.0, 165.0, 7.0, 9.5, 21.0),
        ("45B1", 443.0, 180.0, 7.8, 11.0, 21.0),
        ("50B1", 492.0, 200.0, 8.8, 12.0, 21.0),
    ];

    /// Members of the round trip at scale: the ten rows arrayed by 25. One revision takes at
    /// most 1 MiB of input and a member with these meshes about 3.5 KB of it (296 import and
    /// 299 are refused), so this is the acceptance's thousand members as far as one import
    /// goes.
    const SCALE: usize = 250;

    /// The catalogue rows of the round trip as profile definitions, in row order.
    fn row_profiles() -> Vec<ProfileData> {
        ROWS.iter()
            .enumerate()
            .map(|(i, (name, h, b, tw, tf, r))| ProfileData {
                digest: Sha256::digest(format!("row-{i}").as_bytes()).unwrap(),
                designation: Some((*name).into()),
                shape: ProfileShape::IShape {
                    b_mm: *b,
                    h_mm: *h,
                    tw_mm: *tw,
                    tf_mm: *tf,
                    r_mm: *r,
                },
            })
            .collect()
    }

    /// The file `export-ifc` writes for a store of `count` members over `rows`: the writer over
    /// a plain model, member `i` over row `i` modulo the rows, a six-metre beam along +X from
    /// the frame the engine gives that axis (the section's x along +Y, the extrusion along +X).
    fn exported_store(rows: Vec<ProfileData>, count: usize) -> Vec<u8> {
        let mut profiles = rows.clone();
        profiles.sort_by_key(|p| *p.digest.as_bytes());
        let mesh = Mesh {
            points: vec![[0.0; 3], [6000.0, 0.0, 0.0], [0.0, 100.0, 0.0]],
            triangles: vec![[0, 1, 2]],
            closed: false,
        };
        let elements = (0..count)
            .map(|i| {
                let [y, z] = [
                    (i % rows.len()) as f64 * 2000.0,
                    (i / rows.len()) as f64 * 500.0,
                ];
                ElementData {
                    id: ModelUuid7::parse(&format!("019a7bf0-0000-7000-8000-{i:012x}")).unwrap(),
                    entity: Entity::Beam,
                    kind_token: "beam".into(),
                    name: format!("B{}", i + 1),
                    schema_version: "1".into(),
                    geometry_mode: "parametric".into(),
                    pose: Some(Pose {
                        translation_mm: [0.0; 3],
                        axis: [0.0, 0.0, 1.0],
                        ref_direction: [1.0, 0.0, 0.0],
                    }),
                    mesh: Some(mesh.clone()),
                    section: Some(SectionSolid {
                        position: Pose {
                            translation_mm: [0.0, y, z],
                            axis: [1.0, 0.0, 0.0],
                            ref_direction: [0.0, 1.0, 0.0],
                        },
                        depth_mm: 6000.0,
                    }),
                    level: None,
                    material: None,
                    profile: Some(rows[i % rows.len()].digest),
                    hole_count: None,
                    quantities: None,
                    declared: None,
                    assembly: None,
                }
            })
            .collect();
        let model = ExportModel {
            project_id: ModelUuid7::parse("019a7bf0-0000-7000-8000-0000000000ff").unwrap(),
            project_name: None,
            revision_unix_ms: 0,
            levels: Vec::new(),
            materials: Vec::new(),
            profiles,
            elements,
        };
        write_ifc(&model, &Limits::DEFAULT, Vec::new()).unwrap().0
    }

    #[test]
    fn a_written_catalogue_store_imports_back_member_for_member() {
        let (root, store) = fresh_project();
        let mut request = request();
        request.environment = Some(format!(
            "{}/../../environments/russia/environment.usda",
            env!("CARGO_MANIFEST_DIR")
        ));
        // No firm library of the machine that runs the test joins the lookup.
        let config = root.join("config");
        std::fs::create_dir_all(&config).unwrap();
        request.config_dir = Some(config);
        let outcome = import_ifc(
            &store,
            &exported_store(row_profiles(), SCALE),
            &request,
            &mut NoFault,
        )
        .unwrap();
        assert_eq!(outcome.imported, SCALE);
        assert_eq!(outcome.skipped, 0);
        assert!(outcome.losses.is_empty(), "{:?}", outcome.losses);
        assert_eq!(outcome.profiles_published, ROWS.len());
        // The reply lists its first members with the world axis the file declared.
        let close = |a: [f64; 3], b: [f64; 3]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-6);
        for (i, member) in outcome.members.iter().enumerate() {
            let [y, z] = [
                (i % ROWS.len()) as f64 * 2000.0,
                (i / ROWS.len()) as f64 * 500.0,
            ];
            assert!(member.profile_from_catalogue, "member {i}");
            assert_eq!(member.designation.as_deref(), Some(ROWS[i % ROWS.len()].0));
            assert!(
                close(member.axis_world_mm[0], [0.0, y, z])
                    && close(member.axis_world_mm[1], [6000.0, y, z]),
                "member {i}: {:?}",
                member.axis_world_mm
            );
        }
        // The store holds every member over a catalogue profile, with its local axis.
        let inspection = inspect(&store).unwrap();
        assert_eq!(inspection.members.len(), SCALE);
        for member in &inspection.members {
            let record = &inspection.definitions[&member.authored.profile];
            assert!(ROWS.iter().any(|row| record.display_name() == Some(row.0)));
            assert_eq!(
                member.authored.axis_points_mm,
                [[0.0; 3], [0.0, 0.0, 6000.0]]
            );
        }
    }

    #[test]
    fn an_outline_comes_back_as_the_custom_section_of_the_same_points() {
        // Every family but the I-shape and the circular hollow, and a custom section, leave as
        // the outline of the section over closed `IfcPolyline` curves, which repeat their first
        // point last. Where no catalogue row answers for the designation, the outline is what
        // returns: a custom section of the same points, the closing points gone.
        let (_root, store) = fresh_project();
        let custom = DefinitionRecord::SectionProfile {
            shape: SectionShape::Custom(CustomSection {
                outer: vec![[-60.0, -40.0], [60.0, -40.0], [60.0, 40.0], [-60.0, 40.0]],
                cavities: vec![vec![
                    [-40.0, -20.0],
                    [-40.0, 20.0],
                    [40.0, 20.0],
                    [40.0, -20.0],
                ]],
            }),
            section: Default::default(),
        };
        let hollow = DefinitionRecord::SectionProfile {
            shape: SectionShape::Parametric(
                ParametricSection::new(SectionFamily::Rhs, vec![100.0, 60.0, 4.0, 8.0]).unwrap(),
            ),
            section: Default::default(),
        };
        let profiles = [&custom, &hollow]
            .iter()
            .enumerate()
            .map(|(i, record)| ProfileData {
                digest: Sha256::digest(format!("profile-{i}").as_bytes()).unwrap(),
                designation: None,
                shape: crate::export::profile_shape(record).unwrap(),
            })
            .collect();
        let outcome = import_ifc(
            &store,
            &exported_store(profiles, 2),
            &request(),
            &mut NoFault,
        )
        .unwrap();
        assert_eq!(outcome.imported, 2, "{:?}", outcome.losses);
        assert_eq!(outcome.profiles_published, 2);
        let inspection = inspect(&store).unwrap();
        let returned = |i: usize| &inspection.definitions[&inspection.members[i].authored.profile];
        // The custom section returns as it was.
        assert_eq!(returned(0), &custom);
        // A family's outline returns as the custom section of the same outline: as many
        // points, each where it was.
        let contours = |record: &DefinitionRecord| match crate::export::profile_shape(record) {
            Some(ProfileShape::Outline {
                outer_mm,
                cavities_mm,
            }) => {
                let mut all = vec![outer_mm];
                all.extend(cavities_mm);
                all
            }
            _ => panic!("an outline, got {record:?}"),
        };
        let (before, after) = (contours(&hollow), contours(returned(1)));
        assert_eq!(before.len(), after.len());
        for (written, read) in before.iter().zip(&after) {
            assert_eq!(written.len(), read.len());
            assert!(
                written
                    .iter()
                    .flatten()
                    .zip(read.iter().flatten())
                    .all(|(x, y)| (x - y).abs() < 1e-9),
                "{written:?} against {read:?}"
            );
        }
    }

    #[test]
    fn a_delivery_beyond_one_revision_is_refused_whole_with_the_bound_named() {
        // Three hundred members need more than the 1 MiB of input one revision takes, and
        // 521 more than its footprint: both are refused before anything is written, and the
        // refusal names the bound and the remedy.
        for count in [300, MAX_MEMBERS_PER_IMPORT + 10] {
            let (_root, store) = fresh_project();
            let refused = import_ifc(
                &store,
                &exported_store(row_profiles(), count),
                &request(),
                &mut NoFault,
            );
            let error = refused.unwrap_err();
            assert_eq!(error.code, ErrorCode::LimitExceeded);
            assert!(error.message.contains("split the delivery"), "{error}");
            assert!(inspect(&store).unwrap().members.is_empty());
        }
    }

    #[test]
    fn an_unreadable_schema_is_refused() {
        let (_root, store) = fresh_project();
        let file = steel_file(200.0, 190.0).replace("IFC4", "IFC2X3");
        let error = import_ifc(&store, file.as_bytes(), &request(), &mut NoFault).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidArgument);
        assert!(error.message.contains("IFC4 subset"), "{error}");
    }

    #[test]
    fn bytes_that_are_not_a_step_file_are_refused() {
        let (_root, store) = fresh_project();
        let error = import_ifc(&store, b"junk", &request(), &mut NoFault).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidArgument);
        assert!(error.message.contains("not an IFC STEP file"), "{error}");
    }

    #[test]
    fn the_library_and_environment_options_are_alternatives() {
        let (_root, store) = fresh_project();
        let mut request = request();
        request.library = Some("a.usda".to_owned());
        request.environment = Some("b.env".to_owned());
        let error = import_ifc(
            &store,
            steel_file(200.0, 190.0).as_bytes(),
            &request,
            &mut NoFault,
        )
        .unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidArgument);
    }
}

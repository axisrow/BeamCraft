// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! `import-elements` (issue #854, slice 3): one JSON document of plates, holes, bolt groups and
//! welds becomes one revision of a store, and the result says what became of every entry.
//!
//! This is the bulk path of the batch authoring: one document, one `prepare`, one revision,
//! whatever the number of entries. A session batch drafts one command at a time, and every
//! drafted command re-opens the accumulated draft; here the stage is composed once.
//!
//! * An entry is decided in document order against the head plus the entries before it, so a
//!   bolt group or a weld can name a plate of the same document.
//! * Every entry is decided by the engine function of its single command (`admit_create_plate`,
//!   `create_bolt_group_with_members` with the hole decisions, `Parts::plan`, `add_hole_after`),
//!   so their rules, caps and refusals hold unchanged.
//! * A refused entry is skipped and reported with its index, kind, identity, code and message.
//!   The others are authored. Nothing is written only for an unreadable or empty document, a
//!   document that names one element id twice, a document beyond the bound of one revision, or
//!   one whose every entry was refused (that one answers with the report and no revision).
//! * One revision is bounded by the F04 footprint of [`MAX_FOOTPRINT_ENTRIES`] entries, 8 for a
//!   created element: a document that creates more than [`MAX_CREATED_PER_IMPORT`] elements is
//!   refused before any work.
//! * Two bounds of the layer engine hold a document under that one, and each refuses it whole
//!   after its entries were decided, with the remedy named. Its observed footprint of one batch
//!   holds 4,096 entries, and a plate costs 12 of them where the import declares 8, so 341 plates
//!   land; plates that share one body cost 10 each, so 409 such plates land. And one batch of
//!   authored change holds 1 MiB, which holes and bolt groups spend much faster than plates.
//! * A plate of the document is created with the hole records later entries gave it, as a copy
//!   of a drilled plate is.
//! * The operation id is the retry key. The identities an import derives (one operation per
//!   entry, the hole records, the assembly of a workshop weld) are functions of it, so a retry
//!   rebuilds the same request; other bytes under the same id are `OP_ID_REUSE`.

use crate::bolt::{self, GroupInput, PinnedFastener};
use crate::copy::creation_changes;
use crate::definition::{material_lookup, profile_lookup};
use crate::plate::{
    Decoded, Inspection, check_footprint, decode, evaluate_decoded, inspect_revision, kernel_mesh,
    part_mesh_change, prior_op_with,
};
use crate::publication::{PublishRequest, publish_revision};
use crate::weld;
use beamcraft_engine::assembly::PartKind as MemberKind;
use beamcraft_engine::coordinate::normalize_contour_winding;
use beamcraft_engine::footprint::Footprint;
use beamcraft_host::revision::{CommitHook, CommitOutcome, RevisionStore, Uuid7};
use beamcraft_layer_engine::Reader;
use beamcraft_layer_engine::authored::cut_history::CutHistory;
use beamcraft_layer_engine::authored::{Change, Prepare, schema_identity};
use beamcraft_model::command::Placement;
use beamcraft_model::digest::ContentDigest;
use beamcraft_model::error::ErrorCode;
use beamcraft_model::id::{ElementId, OpId, ProjectId, RevisionId, WorkspaceId};
use beamcraft_model::limits::{CONTOUR_POINT_CAP, MAX_FOOTPRINT_ENTRIES, MIN_CONTOUR_POINTS};
use serde::Deserialize;
use session::Refusal;
use session::pipeline::{
    RevisionSummary, control, default_command_id, digest_of, host_uuid, integrity, load_base,
    open_base, summarize,
};
use std::collections::{BTreeMap, BTreeSet};
use steel::engine::bolt::{generate_holes, generate_member_holes};
use steel::engine::command::{add_hole_after, evaluate_plate, origin_rectangle_contour};
use steel::engine::committed::{MemberRecord, PlateRecord};
use steel::engine::member::member_quantities;
use steel::engine::member_hole::MemberReplay;
use steel::engine::part::PartRecord;
use steel::engine::transaction::{Admission, PriorOp, admit_create_plate};
use steel::engine::weld::{AssemblyWork, PartKind, Parts, WeldPlan};
use steel::layer as steel_layer;
use steel::model::command::{
    AddHole, BoltLength, BoltSpacing, CreateBoltGroup, CreatePlate, CreateWeld, HoleKind,
    HoleRecord, HoleSpec, MAX_HOLES, MemberHoleKind, MemberHoleRecord, PlateSide, WeldAssemble,
    WeldContour, WeldGeometry, WeldLocation, WeldSide, WeldSpec, WeldSymbol, WeldType,
    derived_op_id,
};
use steel::model::fastener::{HoleMode, HoleType, SlotAxis};

/// Entries the result lists; the counts cover the whole document.
pub const MAX_ENTRIES_LISTED: usize = 256;

/// The largest document the import reads.
pub const MAX_DOCUMENT_BYTES: usize = 8 * 1024 * 1024;

/// Entries one document holds at most, the engine's own element budget. Every entry is kept
/// while the document is decided, so their number is bounded as well as their bytes: past this
/// a document is refused before anything is built for an entry.
pub const MAX_ENTRIES_PER_DOCUMENT: usize = 65_536;

/// Entries of the footprint one created element costs: its lifecycle read and the 7 groups
/// `Footprint::for_create` writes.
const FOOTPRINT_OF_A_CREATED_ELEMENT: usize = 8;

/// Elements one document may create. The footprint of one revision holds at most
/// [`MAX_FOOTPRINT_ENTRIES`] entries and a created element costs 8, so a document beyond this
/// bound can never land; it is refused as a whole before any work, never silently truncated.
/// Holes are not counted: they write into parts the document or the head already holds. The
/// layer engine holds a document under this bound as well: it observes 12 footprint entries for
/// a plate where this bound counts 8, 10 for plates that share one body, so 341 plates land and
/// 409 only when they are all alike; and it bounds one batch of authored change by bytes too.
pub const MAX_CREATED_PER_IMPORT: usize = MAX_FOOTPRINT_ENTRIES / FOOTPRINT_OF_A_CREATED_ELEMENT;

/// Inputs of one `import-elements` call beyond the document bytes.
#[derive(Debug, Clone)]
pub struct ImportRequest {
    /// The logical operation: the retry key and the seed of every identity the import derives.
    pub op_id: OpId,
    /// Identity of the revision this call creates.
    pub revision_id: RevisionId,
    /// The creating actor (trusted context, `bim:createdBy`).
    pub actor: Uuid7,
    /// Project of a store that has no revision yet. Ignored otherwise.
    pub project: ProjectId,
    /// Workspace of a store that has no revision yet. Ignored otherwise.
    pub workspace: WorkspaceId,
}

/// What became of one entry of the document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryReport {
    /// Position of the entry in the document, from zero.
    pub index: usize,
    /// `plate`, `hole`, `bolt_group`, `weld`, or `unknown` for an entry whose kind is not one
    /// of them.
    pub kind: &'static str,
    /// The element the entry creates, or the part a hole goes into.
    pub id: Option<ElementId>,
    /// True when the entry is in the revision (or was, on a replay).
    pub authored: bool,
    /// Why the entry was skipped. `None` for an authored entry, and for a skipped one on a
    /// replay, which does not decide the entries again.
    pub refusal: Option<Refusal>,
}

/// The result of one `import-elements` call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportOutcome {
    /// True when the same operation was already committed and nothing was written.
    pub replayed: bool,
    /// The revision that holds the import. `None` when every entry was refused: nothing was
    /// written, and `report` names why.
    pub revision: Option<RevisionSummary>,
    /// SHA-256 of the document bytes.
    pub digest: ContentDigest,
    /// Size of the document bytes.
    pub bytes: u64,
    /// Entries of the document.
    pub entries: usize,
    /// Entries in the revision (or re-derived, on a replay).
    pub authored: usize,
    /// Plates among them.
    pub plates: usize,
    /// Holes among them.
    pub holes: usize,
    /// Bolt groups among them.
    pub bolt_groups: usize,
    /// Welds among them.
    pub welds: usize,
    /// The entries, skipped ones first, each in document order; capped for the reply.
    pub report: Vec<EntryReport>,
    /// True when entries beyond [`MAX_ENTRIES_LISTED`] are counted but not listed.
    pub report_truncated: bool,
}

/// The kinds of entry a document holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Plate,
    Hole,
    BoltGroup,
    Weld,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Plate => "plate",
            Self::Hole => "hole",
            Self::BoltGroup => "bolt_group",
            Self::Weld => "weld",
        }
    }

    fn parse(token: &str) -> Option<Self> {
        match token {
            "plate" => Some(Self::Plate),
            "hole" => Some(Self::Hole),
            "bolt_group" => Some(Self::BoltGroup),
            "weld" => Some(Self::Weld),
            _ => None,
        }
    }
}

/// One entry as it was read: typed, or not readable.
struct Read {
    kind: Option<Kind>,
    id: Option<ElementId>,
    entry: Option<Entry>,
}

/// The hole records and the cut records of one family, by element.
type Histories = BTreeMap<ElementId, CutHistory>;

/// The record identities a family of records retired.
fn retired(history: &Histories) -> impl Iterator<Item = OpId> + '_ {
    history
        .values()
        .flat_map(|entry| entry.retired.iter().copied())
}

/// The current record of a part the import has touched: a plate or a member.
#[derive(Clone)]
enum Part {
    Plate(Box<PlateRecord>),
    Member(Box<MemberRecord>),
}

impl Part {
    /// Whether the part's new body stores as a mesh. Checked where a record is produced, so a
    /// body that does not store refuses its entry alone and `finish` fails for no record.
    fn stores(&self) -> Result<(), Refusal> {
        let solid = match self {
            Self::Plate(record) => &record.body.solid,
            Self::Member(record) => &record.body.solid,
        };
        kernel_mesh(solid).map(|_| ())
    }
}

#[derive(Default)]
struct Counts {
    authored: usize,
    plates: usize,
    holes: usize,
    bolt_groups: usize,
    welds: usize,
}

impl Counts {
    fn record(&mut self, kind: Kind) {
        self.authored += 1;
        match kind {
            Kind::Plate => self.plates += 1,
            Kind::Hole => self.holes += 1,
            Kind::BoltGroup => self.bolt_groups += 1,
            Kind::Weld => self.welds += 1,
        }
    }
}

fn refusal(code: ErrorCode, message: &'static str) -> Refusal {
    Refusal::new(code, message)
}

fn invalid(message: &'static str) -> Refusal {
    refusal(ErrorCode::InvalidArgument, message)
}

fn missing(message: &'static str) -> Refusal {
    refusal(ErrorCode::NotFound, message)
}

fn limited(message: &'static str) -> Refusal {
    refusal(ErrorCode::LimitExceeded, message)
}

fn unreadable() -> Refusal {
    invalid("the document is not a JSON object whose elements key holds an array of entries")
}

fn not_staged() -> Refusal {
    integrity("an element the import staged is not in its staged records")
}

/// An identity derived from the import's operation id and a slot, never a fresh one: a retry
/// rebuilds the same request.
fn derived(op_id: OpId, slot: &str) -> Result<beamcraft_model::id::Uuid7, Refusal> {
    let mut no_fresh = || -> Result<beamcraft_model::id::Uuid7, Refusal> {
        Err(refusal(
            ErrorCode::BackendUnavailable,
            "no identity could be generated",
        ))
    };
    default_command_id(Some(op_id), slot, &mut no_fresh)
}

/// The operation id of entry `index`. For a hole entry it is also the record's identity.
fn entry_op(op_id: OpId, index: usize) -> Result<OpId, Refusal> {
    Ok(OpId::from_uuid(derived(
        op_id,
        &format!("import-elements/entry/{index}"),
    )?))
}

/// The footprint of a part that gains hole records: its shape inputs are read and written,
/// with the derived group.
fn drilled(part: ElementId) -> Result<Footprint, Refusal> {
    Ok(Footprint::for_update(
        part, false, false, true, false, None,
    )?)
}

/// Imports one JSON document into the store as one revision, answers with the report of a
/// document whose every entry was refused, or replays an identical earlier attempt.
pub fn import_elements(
    store: &RevisionStore,
    bytes: &[u8],
    request: &ImportRequest,
    hook: &mut dyn CommitHook,
) -> Result<ImportOutcome, Refusal> {
    if bytes.len() > MAX_DOCUMENT_BYTES {
        return Err(limited("the document is larger than the 8 MiB input cap"));
    }
    let entries = read(bytes)?;
    if entries.is_empty() {
        return Err(invalid("the document holds no element"));
    }
    let created = entries
        .iter()
        .filter(|read| {
            read.entry
                .as_ref()
                .is_some_and(|entry| !matches!(entry, Entry::Hole(_)))
        })
        .count();
    if created > MAX_CREATED_PER_IMPORT {
        return Err(limited(
            "the document creates more elements than one revision admits (512); split it and \
             import it in parts",
        ));
    }
    once_per_element(&entries)?;
    let digest = digest_of(bytes)?;
    let size = u64::try_from(bytes.len()).map_err(|_| limited("the document is too large"))?;
    let op_host = host_uuid(&request.op_id.to_string())?;
    // The fingerprint of the accepted request is the one its revision's evidence pinned, not a
    // digest of the bytes this call carries: the two differ exactly when the id is reused.
    let (prior, recorded) = prior_op_with(store, &op_host, || {
        let (evidence, _) = crate::command_evidence::accepted(store, &op_host)?
            .ok_or_else(|| integrity("an accepted import has no request evidence"))?;
        Ok(evidence.fingerprint)
    })?;
    if let PriorOp::Accepted { fingerprint: bound } = prior {
        if bound != digest {
            return Err(refusal(
                ErrorCode::OpIdReuse,
                "this operation id was accepted with a different document",
            ));
        }
        let Some((revision_id, sequence, manifest)) = recorded else {
            return Err(integrity("an accepted import has no recorded revision"));
        };
        let revision = store.open_at(sequence)?;
        if revision.info().manifest_digest() != manifest
            || revision.info().revision().as_str() != revision_id
        {
            return Err(integrity(
                "the accepted import revision does not match the ledger record",
            ));
        }
        return replayed(store, &revision, &entries, request.op_id, digest, size);
    }
    let control = control();
    let (_, base) = load_base(store, &request.project, &request.workspace)?;
    let base_request = open_base(&base)?;
    let decoded = {
        let mut reader = Reader::default();
        let opened = reader.open(base_request.clone(), &control)?;
        decode(&reader, &opened, &control)?
    };
    let (head_plates, head_members) = evaluate_decoded(&decoded)?;
    let parts = weld::parts_of(&base_request, &control)?;
    let mut staged = Staged::new(parts, &decoded, &head_plates, &head_members);
    let mut report: Vec<EntryReport> = Vec::with_capacity(entries.len());
    let mut counts = Counts::default();
    for (index, read) in entries.iter().enumerate() {
        let op = entry_op(request.op_id, index)?;
        let (kind, id) = facts(read);
        let mut entry = EntryReport {
            index,
            kind,
            id,
            authored: false,
            refusal: None,
        };
        let outcome = match &read.entry {
            None => Err(invalid("the entry is not a readable entry of its kind")),
            Some(entry) => staged.apply(entry, op),
        };
        match outcome {
            Ok(footprint) => {
                // The bound of one revision: beyond it nothing is written, whatever was staged.
                staged.footprint = staged.footprint.union(footprint).map_err(|_| {
                    limited(
                        "the document exceeds the footprint of one revision (4096 entries); \
                         split it and import it in parts",
                    )
                })?;
                entry.authored = true;
                if let Some(typed) = &read.entry {
                    counts.record(typed.kind());
                }
            }
            Err(why) => entry.refusal = Some(why),
        }
        report.push(entry);
    }
    let (report, report_truncated) = capped(report);
    let mut outcome = ImportOutcome {
        replayed: false,
        revision: None,
        digest,
        bytes: size,
        entries: entries.len(),
        authored: counts.authored,
        plates: counts.plates,
        holes: counts.holes,
        bolt_groups: counts.bolt_groups,
        welds: counts.welds,
        report,
        report_truncated,
    };
    if counts.authored == 0 {
        return Ok(outcome);
    }
    let (changes, footprint) = staged.finish()?;
    let schema = schema_identity()?;
    let (mut author, opened) =
        crate::scope::open_author(store, base_request, false, schema, &control)?;
    let prepared = author
        .prepare(
            Prepare {
                context: opened.context.clone(),
                op_id: request.op_id.to_string(),
                actor: request.actor.to_string(),
                schema,
                resources: Vec::new(),
                changes,
            },
            &control,
        )
        .map_err(stage_budget)?;
    check_footprint(&prepared, &footprint)?;
    let committed = publish_revision(
        store,
        &PublishRequest {
            footprint: &footprint,
            fingerprint: digest,
            prepared: &prepared,
            schema,
            project: &base.project,
            workspace: &base.workspace,
            revision_id: &request.revision_id,
            op: op_host,
            base_generation: base.generation,
            expected: &base.expected,
        },
        hook,
    )?;
    if committed.outcome == CommitOutcome::Replayed {
        return Err(integrity("an unseen import was reported as replayed"));
    }
    outcome.revision = Some(summarize(&committed.info));
    Ok(outcome)
}

/// The elements and the plate hole records one revision holds, by identity.
#[derive(Default)]
struct Held {
    elements: BTreeSet<ElementId>,
    records: BTreeSet<OpId>,
}

fn held_by(inspection: &Inspection) -> Held {
    Held {
        elements: inspection.elements.keys().copied().collect(),
        records: inspection
            .plates
            .iter()
            .flat_map(|plate| plate.authored.hole_records.iter())
            .map(|record| record.operation_id)
            .collect(),
    }
}

/// The report of a retry: an entry is authored exactly when the accepted revision holds what it
/// creates and the revision before it did not, as `created_by` in the bolt and weld adapters
/// decides. An element the head already held under the entry's id was refused and stays
/// refused. A replay does not decide the entries again, so a skipped entry carries no reason.
fn replayed(
    store: &RevisionStore,
    revision: &beamcraft_host::revision::Revision,
    entries: &[Read],
    op_id: OpId,
    digest: ContentDigest,
    bytes: u64,
) -> Result<ImportOutcome, Refusal> {
    let held = held_by(&inspect_revision(revision)?);
    let before = match revision.info().sequence().checked_sub(1).filter(|s| *s > 0) {
        Some(sequence) => held_by(&inspect_revision(&store.open_at(sequence)?)?),
        None => Held::default(),
    };
    let mut report = Vec::with_capacity(entries.len());
    let mut counts = Counts::default();
    for (index, read) in entries.iter().enumerate() {
        let (kind, id) = facts(read);
        let authored = match &read.entry {
            None => false,
            Some(Entry::Hole(_)) => {
                let record = entry_op(op_id, index)?;
                held.records.contains(&record) && !before.records.contains(&record)
            }
            Some(typed) => {
                let id = typed.id();
                held.elements.contains(&id) && !before.elements.contains(&id)
            }
        };
        if let Some(typed) = read.entry.as_ref().filter(|_| authored) {
            counts.record(typed.kind());
        }
        report.push(EntryReport {
            index,
            kind,
            id,
            authored,
            refusal: None,
        });
    }
    let (report, report_truncated) = capped(report);
    Ok(ImportOutcome {
        replayed: true,
        revision: Some(summarize(revision.info())),
        digest,
        bytes,
        entries: entries.len(),
        authored: counts.authored,
        plates: counts.plates,
        holes: counts.holes,
        bolt_groups: counts.bolt_groups,
        welds: counts.welds,
        report,
        report_truncated,
    })
}

/// Skipped entries first, each group in document order; at most [`MAX_ENTRIES_LISTED`].
fn capped(mut report: Vec<EntryReport>) -> (Vec<EntryReport>, bool) {
    report.sort_by_key(|entry| entry.authored);
    let truncated = report.len() > MAX_ENTRIES_LISTED;
    report.truncate(MAX_ENTRIES_LISTED);
    (report, truncated)
}

/// The kind and the identity the report names for one entry as it was read.
fn facts(read: &Read) -> (&'static str, Option<ElementId>) {
    (read.kind.map_or("unknown", Kind::as_str), read.id)
}

// The document.

/// The document as its bytes declare it: one key, `elements`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    elements: Vec<serde_json::Value>,
}

/// One entry of the document, told apart by its `kind`.
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Entry {
    Plate(PlateEntry),
    Hole(HoleEntry),
    BoltGroup(BoltGroupEntry),
    Weld(WeldEntry),
}

impl Entry {
    fn kind(&self) -> Kind {
        match self {
            Self::Plate(_) => Kind::Plate,
            Self::Hole(_) => Kind::Hole,
            Self::BoltGroup(_) => Kind::BoltGroup,
            Self::Weld(_) => Kind::Weld,
        }
    }

    /// The element the entry creates, or the part a hole goes into.
    fn id(&self) -> ElementId {
        match self {
            Self::Plate(entry) => entry.id,
            Self::Hole(entry) => entry.element,
            Self::BoltGroup(entry) => entry.id,
            Self::Weld(entry) => entry.id,
        }
    }
}

fn identity_orientation() -> [f64; 4] {
    Placement::IDENTITY.orientation_xyzw
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlateEntry {
    #[serde(with = "crate::view::identity")]
    id: ElementId,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    class: i32,
    #[serde(default)]
    contour_mm: Vec<[f64; 3]>,
    #[serde(default)]
    width_mm: Option<f64>,
    #[serde(default)]
    length_mm: Option<f64>,
    thickness_mm: f64,
    #[serde(default)]
    thickness_side: Option<String>,
    #[serde(default)]
    translation_mm: [f64; 3],
    #[serde(default = "identity_orientation")]
    orientation_xyzw: [f64; 4],
    #[serde(default, with = "crate::digest_wire::option")]
    material: Option<ContentDigest>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HoleEntry {
    #[serde(with = "crate::view::identity")]
    element: ElementId,
    hole: HoleWire,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum HoleWire {
    Round {
        centre_mm: [f64; 2],
        diameter_mm: f64,
    },
    Rectangle {
        corner_mm: [f64; 2],
        width_mm: f64,
        height_mm: f64,
    },
    Polygon {
        points_mm: Vec<[f64; 2]>,
    },
}

impl HoleWire {
    /// The hole the entry authors, as the engine's `add-hole` takes it.
    fn spec(&self) -> HoleSpec {
        match self {
            Self::Round {
                centre_mm,
                diameter_mm,
            } => HoleSpec::Round {
                centre_mm: *centre_mm,
                diameter_mm: *diameter_mm,
            },
            Self::Rectangle {
                corner_mm,
                width_mm,
                height_mm,
            } => HoleSpec::Rectangle {
                corner_mm: *corner_mm,
                width_mm: *width_mm,
                height_mm: *height_mm,
            },
            Self::Polygon { points_mm } => HoleSpec::Polygon(points_mm.clone()),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum SpacingWire {
    Pitch { count: usize, pitch_mm: f64 },
    OffsetEnd { count: usize, offset_end_mm: f64 },
    Spacings { spacings_mm: Vec<f64> },
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum LengthWire {
    Auto,
    Fixed { mm: f64 },
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum HoleTypeWire {
    #[default]
    Round,
    Slotted {
        length_mm: f64,
        axis: String,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BoltGroupEntry {
    #[serde(with = "crate::view::identity")]
    id: ElementId,
    name: String,
    #[serde(with = "crate::view::identity::list")]
    parts: Vec<ElementId>,
    #[serde(default, with = "crate::digest_wire::option")]
    fastener: Option<ContentDigest>,
    point1_mm: [f64; 3],
    point2_mm: [f64; 3],
    plane_normal_mm: [f64; 3],
    #[serde(default)]
    rotation_rad: f64,
    #[serde(default)]
    on_plane_mm: f64,
    #[serde(default)]
    depth_mm: f64,
    #[serde(default)]
    offset_start_mm: f64,
    spacing: SpacingWire,
    #[serde(default)]
    row_spacings_mm: Option<Vec<f64>>,
    #[serde(default)]
    washer_under_head: Option<bool>,
    #[serde(default)]
    washer_under_nut: Option<bool>,
    #[serde(default)]
    length: Option<LengthWire>,
    #[serde(default)]
    hole_mode: Option<String>,
    #[serde(default)]
    hole_clearance_mm: Option<f64>,
    #[serde(default)]
    hole_diameter_mm: Option<f64>,
    #[serde(default)]
    cut_depth_mm: Option<f64>,
    #[serde(default)]
    hole_type: HoleTypeWire,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WeldEntry {
    #[serde(with = "crate::view::identity")]
    id: ElementId,
    #[serde(with = "crate::view::identity")]
    main: ElementId,
    #[serde(with = "crate::view::identity")]
    secondary: ElementId,
    size_mm: f64,
    location: String,
    side: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    assemble: Option<String>,
    #[serde(default)]
    path_mm: Option<Vec<[f64; 3]>>,
    #[serde(default)]
    all_around: bool,
    #[serde(default)]
    contour: Option<String>,
}

/// The document with every entry skipped where it stands: its shape and the number of its
/// entries, and nothing built for an entry.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EntryCount {
    elements: Vec<serde::de::IgnoredAny>,
}

/// Reads the document: every entry on its own, so one entry that is not readable is reported
/// and the others are still decided. The entries are counted first; a document past
/// [`MAX_ENTRIES_PER_DOCUMENT`] is refused before anything is kept for an entry.
fn read(bytes: &[u8]) -> Result<Vec<Read>, Refusal> {
    let count: EntryCount = serde_json::from_slice(bytes).map_err(|_| unreadable())?;
    if count.elements.len() > MAX_ENTRIES_PER_DOCUMENT {
        return Err(limited(
            "the document holds more entries than one import reads (65536); split it and \
             import it in parts",
        ));
    }
    let document: Document = serde_json::from_slice(bytes).map_err(|_| unreadable())?;
    Ok(document
        .elements
        .into_iter()
        .map(|value| {
            let kind = value
                .get("kind")
                .and_then(serde_json::Value::as_str)
                .and_then(Kind::parse);
            let id = ["id", "element"]
                .into_iter()
                .filter_map(|key| value.get(key))
                .find_map(|value| value.as_str())
                .and_then(|text| ElementId::parse(text).ok());
            let entry = serde_json::from_value::<Entry>(value).ok();
            Read {
                kind: entry.as_ref().map_or(kind, |entry| Some(entry.kind())),
                id: entry.as_ref().map_or(id, |entry| Some(entry.id())),
                entry,
            }
        })
        .collect())
}

/// A document names each element it creates once. The report of a retry goes by the elements
/// the accepted revision holds, which cannot tell two entries under one id apart, so a second
/// entry under an id refuses the document before any work. A hole names the part it goes into
/// and an entry that is not readable creates nothing: neither counts. The bound of created
/// elements was checked first, so the set holds at most that many identities.
fn once_per_element(entries: &[Read]) -> Result<(), Refusal> {
    let mut created = BTreeSet::new();
    for read in entries {
        if let Some(entry) = read
            .entry
            .as_ref()
            .filter(|entry| !matches!(entry, Entry::Hole(_)))
            && !created.insert(entry.id())
        {
            return Err(invalid(
                "the document names one element id twice; every element it creates needs its \
                 own id",
            ));
        }
    }
    Ok(())
}

/// The refusal of a document beyond the stage budget of one revision: a bound the layer engine
/// keeps on one batch, its observed footprint of 4,096 entries or its 1 MiB of authored change.
/// Either binds before the footprint bound above does: the document is then refused whole after
/// its entries were decided, and the remedy is named as the bounds above name theirs. Any other
/// refusal of `prepare` passes as it is.
fn stage_budget(why: beamcraft_layer_engine::Diagnostic) -> Refusal {
    if why == beamcraft_layer_engine::limit() {
        limited(
            "the document exceeds the stage budget of one revision; split it and import it in \
             parts",
        )
    } else {
        why.into()
    }
}

fn shared_instance() -> Refusal {
    refusal(
        ErrorCode::UnsupportedGeometry,
        "the part shares its definition with other instances; add its holes with add-hole",
    )
}

/// The head plus everything the entries before the current one authored.
struct Staged<'a> {
    /// The kinds, labels and membership of every element: the head's and those staged so far.
    parts: Parts,
    decoded: &'a Decoded,
    head_plates: &'a [PlateRecord],
    head_members: &'a [MemberRecord],
    /// Plates of the document, in document order.
    new_plates: Vec<ElementId>,
    /// Every part whose record differs from the head's: a plate of the document, or a part of
    /// the head that gained hole records.
    touched: BTreeMap<ElementId, Part>,
    /// Hole records the import added to a part so far; its ordinals continue after them.
    added: BTreeMap<ElementId, usize>,
    /// Every record identity of the head, and those the import derived.
    record_ids: BTreeSet<OpId>,
    /// The world geometry a bolt group is decided against: built at the first group, then
    /// extended by every later plate.
    geometry: Option<bolt::Geometry>,
    /// Consecutive member holes may extend the same certified prefix within this import.
    member_replay: MemberReplay,
    /// The creates of the bolt groups and of the welds.
    changes: Vec<Change>,
    footprint: Footprint,
}

impl<'a> Staged<'a> {
    fn new(
        parts: Parts,
        decoded: &'a Decoded,
        head_plates: &'a [PlateRecord],
        head_members: &'a [MemberRecord],
    ) -> Self {
        // Every record identity of the head, used or retired, so a derived one never collides.
        let mut record_ids: BTreeSet<OpId> = retired(&decoded.hole_history)
            .chain(retired(&decoded.member_hole_history))
            .chain(retired(&decoded.cut_history))
            .collect();
        record_ids.extend(head_plates.iter().flat_map(|plate| {
            let authored = &plate.authored;
            authored
                .hole_records
                .iter()
                .map(|hole| hole.operation_id)
                .chain(authored.cuts.iter().map(|cut| cut.operation_id))
        }));
        record_ids.extend(head_members.iter().flat_map(|member| {
            let authored = &member.authored;
            authored
                .hole_records
                .iter()
                .map(|hole| hole.operation_id)
                .chain(authored.cuts.iter().map(|cut| cut.operation_id))
        }));
        Self {
            parts,
            decoded,
            head_plates,
            head_members,
            new_plates: Vec::new(),
            touched: BTreeMap::new(),
            added: BTreeMap::new(),
            record_ids,
            geometry: None,
            member_replay: MemberReplay::default(),
            changes: Vec::new(),
            footprint: Footprint::default(),
        }
    }

    /// Decides one entry as its single command would, under the operation `op`, and stages what
    /// it authors. A refusal stages nothing of the entry.
    fn apply(&mut self, entry: &Entry, op: OpId) -> Result<Footprint, Refusal> {
        match entry {
            Entry::Plate(plate) => self.stage_plate(plate, op),
            Entry::Hole(hole) => self.stage_hole(hole, op),
            Entry::BoltGroup(group) => self.stage_group(group, op),
            Entry::Weld(weld) => self.stage_weld(weld, op),
        }
    }

    fn stage_plate(&mut self, entry: &PlateEntry, op: OpId) -> Result<Footprint, Refusal> {
        let contour = match (&entry.contour_mm, (entry.width_mm, entry.length_mm)) {
            (points, (None, None)) => {
                if points.iter().any(|point| point[2] != 0.0) {
                    return Err(invalid(
                        "a plate entry's contour_mm lies in the plate's own plane, z = 0; turn \
                         the plate with orientation_xyzw instead",
                    ));
                }
                // A contour of the wrong size reaches the engine, which names the count; a
                // well-sized one is normalized here.
                if (MIN_CONTOUR_POINTS..=CONTOUR_POINT_CAP).contains(&points.len()) {
                    normalize_contour_winding(points)?
                } else {
                    points.clone()
                }
            }
            (points, (Some(width), Some(length))) if points.is_empty() => {
                origin_rectangle_contour(width, length)?
            }
            _ => {
                return Err(invalid(
                    "a plate entry gives contour_mm, or width_mm with length_mm, not both",
                ));
            }
        };
        let side = entry
            .thickness_side
            .as_deref()
            .map(|token| {
                PlateSide::parse(token)
                    .ok_or_else(|| invalid("thickness_side is top, middle or bottom"))
            })
            .transpose()?;
        let materials = material_lookup(&self.decoded.definitions);
        let existing = |id: &ElementId| self.parts.kind(id).is_some();
        let command = CreatePlate {
            new_id: entry.id,
            name: entry.name.clone().unwrap_or_else(|| "Plate".to_owned()),
            class: entry.class,
            contour_points_mm: contour,
            thickness_mm: entry.thickness_mm,
            thickness_side: side,
            corners: Vec::new(),
            placement: Placement {
                translation_mm: entry.translation_mm,
                orientation_xyzw: entry.orientation_xyzw,
            },
            material_digest: entry.material,
            holes_mm: Vec::new(),
        };
        let transaction =
            match admit_create_plate(op, &command, PriorOp::Unseen, &existing, &materials)? {
                Admission::Apply(transaction) => *transaction,
                Admission::Replay => {
                    return Err(integrity(
                        "an entry of an unseen import was reported as replayed",
                    ));
                }
            };
        let outcome = transaction.outcome;
        let record = PlateRecord {
            authored: outcome.authored,
            body: outcome.body,
            quantities: outcome.quantities,
        };
        // Decided before anything is staged, so a plate whose body does not store as a mesh is
        // refused here, alone, and stages nothing. The same mesh serves a group placed after it.
        let mesh = kernel_mesh(&record.body.solid)?;
        self.parts.insert(entry.id, PartKind::Part);
        self.parts.insert_member(entry.id, MemberKind::Plate);
        self.parts.set_name(entry.id, record.authored.name.clone());
        if let Some(geometry) = &mut self.geometry {
            geometry.extend(&[(record.authored.clone(), Some(mesh))])?;
        }
        self.new_plates.push(entry.id);
        self.touched.insert(entry.id, Part::Plate(Box::new(record)));
        Ok(outcome.footprint)
    }

    fn stage_hole(&mut self, entry: &HoleEntry, op: OpId) -> Result<Footprint, Refusal> {
        if self.shared(&entry.element) {
            return Err(shared_instance());
        }
        let head = match self.current(&[], &entry.element) {
            Some(Part::Plate(record)) => record,
            Some(Part::Member(_)) => {
                return Err(refusal(
                    ErrorCode::UnsupportedGeometry,
                    "a hole entry drills a plate; add a member hole with add-hole",
                ));
            }
            None => {
                return Err(missing(
                    "the element is not in the head revision or earlier in the document",
                ));
            }
        };
        let command = AddHole {
            target_id: entry.element,
            operation_id: op,
            hole: entry.hole.spec(),
        };
        let used = |id: OpId| self.record_ids.contains(&id);
        let next_ordinal = self.ordinal_of(&self.decoded.hole_history, &entry.element, &[]);
        let (authored, body) = add_hole_after(&head.authored, &command, &used, next_ordinal)?;
        let materials = material_lookup(&self.decoded.definitions);
        let quantities =
            body.quantities_for(authored.material.as_ref().map(&materials).transpose()?)?;
        let part = Part::Plate(Box::new(PlateRecord {
            authored,
            body,
            quantities,
        }));
        part.stores()?;
        self.touched.insert(entry.element, part);
        *self.added.entry(entry.element).or_default() += 1;
        self.record_ids.insert(op);
        drilled(entry.element)
    }

    /// Decides one bolt group against the staged model and stages the group with the holes it
    /// generates. The holes land whole or not at all: one that does not fit skips the group.
    fn stage_group(&mut self, entry: &BoltGroupEntry, op: OpId) -> Result<Footprint, Refusal> {
        let fastener = match entry.fastener {
            Some(digest) => {
                let Some(record) = self.decoded.definitions.get(&digest) else {
                    return Err(missing(
                        "no fastener definition in the head has this digest",
                    ));
                };
                Some(PinnedFastener::from_record(record)?)
            }
            None => None,
        };
        let hole_mode = entry
            .hole_mode
            .as_deref()
            .map(|token| {
                HoleMode::from_token(token)
                    .ok_or_else(|| invalid("hole_mode is generate, none or only"))
            })
            .transpose()?;
        let hole_type = match &entry.hole_type {
            HoleTypeWire::Round => None,
            HoleTypeWire::Slotted { length_mm, axis } => Some(HoleType::Slotted {
                length_mm: *length_mm,
                axis: SlotAxis::from_token(axis)
                    .ok_or_else(|| invalid("the slot axis is x or y"))?,
            }),
        };
        let input = GroupInput {
            parts: entry.parts.clone(),
            point1_mm: entry.point1_mm,
            point2_mm: entry.point2_mm,
            plane_normal_mm: bolt::normalize_group_plane(entry.plane_normal_mm)?,
            rotation_rad: entry.rotation_rad,
            on_plane_mm: entry.on_plane_mm,
            depth_mm: entry.depth_mm,
            offset_start_mm: entry.offset_start_mm,
            spacing: match &entry.spacing {
                SpacingWire::Pitch { count, pitch_mm } => BoltSpacing::Pitch {
                    count: *count,
                    pitch_mm: *pitch_mm,
                },
                SpacingWire::OffsetEnd {
                    count,
                    offset_end_mm,
                } => BoltSpacing::OffsetEnd {
                    count: *count,
                    offset_end_mm: *offset_end_mm,
                },
                SpacingWire::Spacings { spacings_mm } => BoltSpacing::Spacings(spacings_mm.clone()),
            },
            row_spacings_mm: entry.row_spacings_mm.clone(),
            washer_under_head: entry.washer_under_head,
            washer_under_nut: entry.washer_under_nut,
            length: entry.length.as_ref().map(|length| match length {
                LengthWire::Auto => BoltLength::Auto,
                LengthWire::Fixed { mm } => BoltLength::Fixed(*mm),
            }),
            hole_mode,
            hole_clearance_mm: entry.hole_clearance_mm,
            hole_diameter_mm: entry.hole_diameter_mm,
            cut_depth_mm: entry.cut_depth_mm,
            hole_type,
        };
        let command = CreateBoltGroup {
            new_id: entry.id,
            name: entry.name.clone(),
            inputs: input.bind(fastener, None),
        };
        let (placed, group_footprint, holes, member_holes) = {
            self.ensure_geometry()?;
            let geometry = self.staged_geometry()?;
            let (placed, footprint) = self.parts.create_bolt_group_with_members(
                &command,
                &geometry.bounds,
                &geometry.faces,
                &geometry.member_inputs,
            )?;
            bolt::admit_drilled(&geometry.folded, &command.inputs)?;
            let row = placed.row();
            let holes = generate_holes(
                &command.inputs,
                &row,
                &geometry.slabs,
                &geometry.placements,
                &geometry.members,
            )?;
            let member_holes = generate_member_holes(
                &command.inputs,
                &row,
                &placed.seats_mm,
                &geometry.member_inputs,
            )?;
            (placed, footprint, holes, member_holes)
        };
        let mut pending: Vec<(ElementId, Part)> = Vec::new();
        let mut serial = 0usize;
        for hole in &holes {
            let record = derived_op_id(op, serial)?;
            serial += 1;
            let part = self.plate_with_record(
                &pending,
                &hole.part,
                entry.id,
                hole.polygon_mm.clone(),
                record,
            )?;
            pending.push((hole.part, part));
        }
        for hole in &member_holes {
            let record = derived_op_id(op, serial)?;
            serial += 1;
            let part = self.member_with_record(&pending, &hole.part, entry.id, hole, record)?;
            pending.push((hole.part, part));
        }
        let mut footprint = group_footprint;
        for (part, record) in pending {
            *self.added.entry(part).or_default() += 1;
            self.touched.insert(part, record);
            footprint = footprint.union(drilled(part)?)?;
        }
        self.changes.push(bolt::created_group(&command, &placed));
        self.parts.insert(entry.id, PartKind::Other);
        Ok(footprint)
    }

    fn stage_weld(&mut self, entry: &WeldEntry, op: OpId) -> Result<Footprint, Refusal> {
        let location = WeldLocation::parse(&entry.location)
            .ok_or_else(|| invalid("location is workshop or site"))?;
        let side =
            WeldSide::parse(&entry.side).ok_or_else(|| invalid("side is arrow, other or both"))?;
        let assemble = match entry.assemble.as_deref() {
            None => WeldAssemble::Auto,
            Some(token) => {
                WeldAssemble::parse(token).ok_or_else(|| invalid("assemble is auto or off"))?
            }
        };
        let geometry = match &entry.path_mm {
            None => None,
            Some(path) => {
                let contour = match entry.contour.as_deref() {
                    None => WeldContour::None,
                    Some(token) => WeldContour::parse(token)
                        .ok_or_else(|| invalid("contour is none, flush, concave or convex"))?,
                };
                Some(WeldGeometry {
                    path_mm: path.clone(),
                    symbol: WeldSymbol {
                        all_around: entry.all_around,
                        contour,
                    },
                })
            }
        };
        let command = CreateWeld {
            new_id: entry.id,
            name: entry.name.clone().unwrap_or_else(|| "Weld".to_owned()),
            main_id: entry.main,
            secondary_id: entry.secondary,
            weld: WeldSpec {
                weld_type: WeldType::Fillet,
                size_mm: entry.size_mm,
                location,
                side,
            },
            geometry,
            assemble,
        };
        let assembly_id = ElementId::from_uuid(derived(op, "assembly_id/0")?);
        let WeldPlan {
            footprint,
            assembly,
        } = self.parts.plan(&command, assembly_id)?;
        let solid = match &command.geometry {
            Some(geometry) => Some(steel::engine::weld::solid(command.weld.size_mm, geometry)?),
            None => None,
        };
        let changes = weld::created_weld(&command, &assembly, &solid)?;
        self.changes.extend(changes);
        self.parts.insert(entry.id, PartKind::Other);
        // The membership the amendment authors, as the revision will hold it: a later weld of
        // the document reads it.
        match &assembly {
            Some(AssemblyWork::Create { assembly_id, name }) => {
                self.parts.insert(*assembly_id, PartKind::Assembly);
                self.parts.insert_member(*assembly_id, MemberKind::Assembly);
                self.parts.set_name(*assembly_id, name.clone());
                for part in [entry.main, entry.secondary] {
                    self.parts.set_parent(part, *assembly_id);
                }
                self.parts.set_main_part(*assembly_id, entry.main);
            }
            Some(AssemblyWork::Join { assembly_id }) => {
                self.parts.set_parent(entry.secondary, *assembly_id);
            }
            None => {}
        }
        Ok(footprint)
    }

    /// The world geometry a bolt group is decided against: the head's, extended by the plates
    /// staged so far. Built once, at the first group; a plate staged later extends it.
    fn ensure_geometry(&mut self) -> Result<(), Refusal> {
        if self.geometry.is_none() {
            let mut geometry = bolt::world_geometry(self.decoded)?;
            let mut plates = Vec::new();
            for id in &self.new_plates {
                let Part::Plate(record) = self.touched.get(id).ok_or_else(not_staged)? else {
                    return Err(not_staged());
                };
                plates.push((
                    record.authored.clone(),
                    Some(kernel_mesh(&record.body.solid)?),
                ));
            }
            geometry.extend(&plates)?;
            self.geometry = Some(geometry);
        }
        Ok(())
    }

    fn staged_geometry(&self) -> Result<&bolt::Geometry, Refusal> {
        self.geometry.as_ref().ok_or_else(not_staged)
    }

    /// The record of part `id` as it stands: the last one waiting in `pending`, then what an
    /// earlier entry staged, then the head's.
    fn current(&self, pending: &[(ElementId, Part)], id: &ElementId) -> Option<Part> {
        let staged = pending
            .iter()
            .rev()
            .find(|(part_id, _)| part_id == id)
            .map(|(_, part)| part.clone())
            .or_else(|| self.touched.get(id).cloned());
        staged.or_else(|| {
            self.head_plates
                .iter()
                .find(|record| record.authored.id == *id)
                .map(|record| Part::Plate(Box::new(record.clone())))
                .or_else(|| {
                    self.head_members
                        .iter()
                        .find(|record| record.authored.id == *id)
                        .map(|record| Part::Member(Box::new(record.clone())))
                })
        })
    }

    /// Whether `part` shares its definition with other instances (P11): its records are not
    /// written here.
    fn shared(&self, part: &ElementId) -> bool {
        self.decoded
            .instances
            .group(*part)
            .is_ok_and(|group| group.len() > 1)
    }

    /// The ordinal the next hole record of `part` takes: after the head's counter, the records
    /// the import added and those waiting in `pending`.
    fn ordinal_of(
        &self,
        history: &Histories,
        part: &ElementId,
        pending: &[(ElementId, Part)],
    ) -> usize {
        history
            .get(part)
            .map_or(0, |entry| usize::from(entry.next_ordinal))
            + self.added.get(part).copied().unwrap_or(0)
            + pending.iter().filter(|(id, _)| id == part).count()
    }

    /// The plate `part` as it stands, with one more group-owned record. The replay is the
    /// refusal gate, as for a single group. Nothing is staged here.
    fn plate_with_record(
        &self,
        pending: &[(ElementId, Part)],
        part: &ElementId,
        owner: ElementId,
        polygon_mm: Vec<[f64; 2]>,
        operation_id: OpId,
    ) -> Result<Part, Refusal> {
        if self.shared(part) {
            return Err(shared_instance());
        }
        let Some(Part::Plate(head)) = self.current(pending, part) else {
            return Err(integrity(
                "a generating group named a plate the model does not hold",
            ));
        };
        let mut next = head.authored.clone();
        let ordinal = self.ordinal_of(&self.decoded.hole_history, part, pending);
        if next.hole_records.len() >= MAX_HOLES {
            return Err(limited("more than 64 holes on one plate"));
        }
        if ordinal > 999 {
            return Err(limited("hole ordinal capacity exhausted"));
        }
        next.hole_records.push(HoleRecord {
            operation_id,
            ordinal,
            polygon_mm,
            kind: HoleKind::Hole,
            axis_direction_mm: [0.0, 0.0, 1.0],
            owner: Some(owner),
        });
        next.hole_records.sort_by_key(|record| record.ordinal);
        let body = evaluate_plate(&next).map_err(bolt::generated_hole_refusal)?;
        let materials = material_lookup(&self.decoded.definitions);
        let quantities =
            body.quantities_for(next.material.as_ref().map(&materials).transpose()?)?;
        let part = Part::Plate(Box::new(PlateRecord {
            authored: next,
            body,
            quantities,
        }));
        part.stores()?;
        Ok(part)
    }

    /// The member `part` as it stands, with one more group-owned record.
    fn member_with_record(
        &mut self,
        pending: &[(ElementId, Part)],
        part: &ElementId,
        owner: ElementId,
        hole: &steel::engine::bolt::GeneratedMemberHole,
        operation_id: OpId,
    ) -> Result<Part, Refusal> {
        if self.shared(part) {
            return Err(shared_instance());
        }
        let Some(Part::Member(head)) = self.current(pending, part) else {
            return Err(integrity(
                "a generating group named a member the model does not hold",
            ));
        };
        let mut next = head.authored.clone();
        let ordinal = self.ordinal_of(&self.decoded.member_hole_history, part, pending);
        if next.hole_records.len() >= MAX_HOLES {
            return Err(limited("more than 64 holes on one member"));
        }
        if ordinal > 999 {
            return Err(limited("hole ordinal capacity exhausted"));
        }
        next.hole_records.push(MemberHoleRecord {
            operation_id,
            ordinal,
            kind: MemberHoleKind::Hole,
            axis_point_mm: hole.axis_point_mm,
            axis_direction: hole.axis_direction,
            extent: hole.extent,
            polygon_mm: hole.polygon_mm.clone(),
            owner: Some(owner),
        });
        next.hole_records.sort_by_key(|record| record.ordinal);
        let body = self.member_replay.evaluate(
            &next,
            profile_lookup(&self.decoded.definitions)(&next.profile)?,
        )?;
        let materials = material_lookup(&self.decoded.definitions);
        let quantities =
            member_quantities(&body, next.material.as_ref().map(&materials).transpose()?)?;
        let part = Part::Member(Box::new(MemberRecord {
            authored: next,
            body,
            quantities,
        }));
        part.stores()?;
        Ok(part)
    }

    /// The changes of everything staged, and the footprint they declared.
    fn finish(self) -> Result<(Vec<Change>, Footprint), Refusal> {
        let mut changes = Vec::new();
        // A plate of the document is created with the records later entries gave it, as a copy
        // of a drilled plate is.
        for id in &self.new_plates {
            let Part::Plate(record) = self.touched.get(id).ok_or_else(not_staged)? else {
                return Err(not_staged());
            };
            changes.extend(creation_changes(&PartRecord::Plate(record.clone()))?);
        }
        for (id, part) in &self.touched {
            if self.new_plates.contains(id) {
                continue;
            }
            match part {
                Part::Plate(record) => {
                    changes.push(steel_layer::hole_records(
                        id.to_string(),
                        record.authored.hole_records.clone(),
                    ));
                    changes.push(part_mesh_change(record)?);
                }
                Part::Member(record) => {
                    changes.push(steel_layer::member_holes(
                        id.to_string(),
                        record.authored.hole_records.clone(),
                    ));
                    changes.push(part_mesh_change(record)?);
                }
            }
        }
        changes.extend(self.changes);
        Ok((changes, self.footprint))
    }
}

#[cfg(test)]
// The tests below keep one assertion or one table row a line, as written.
#[rustfmt::skip]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

    use super::*;
    use crate::definition::{DefineRequest, DefinitionRecord, define};
    use crate::plate::inspect;
    use beamcraft_host::ids::IdSource;
    use beamcraft_host::revision::{NoFault, Uuid7 as HostUuid7};
    use beamcraft_host::storage::BlobStore;
    use beamcraft_model::id::Uuid7 as ModelUuid7;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};
    use steel::model::fastener::{FastenerKind, FastenerSpec, HeadKind, HoleMode, WasherSpec};

    static NEXT: AtomicU32 = AtomicU32::new(0);

    /// Entries the layer engine observes for a plate of a body of its own: the 10 of a plate
    /// that shares one body, and a read and a write under the digest of its mesh.
    const OWN_BODY_ENTRIES: usize = 12;

    const LOW: &str = "019a7bf0-0000-7000-8000-00000000a001";
    const HIGH: &str = "019a7bf0-0000-7000-8000-00000000a002";
    const GROUP: &str = "019a7bf0-0000-7000-8000-00000000a003";

    /// A project created in a fresh temporary folder, opened as a store. The steel discipline is
    /// installed first, as the binary installs it: nextest runs every test in its own process.
    fn fresh_project() -> (PathBuf, RevisionStore) {
        steel::layer::install();
        let root = std::env::temp_dir().join(format!(
            "beamcraft-import-elements-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let parent = root.join("projects");
        std::fs::create_dir_all(&parent).unwrap();
        let (op_id, revision_id, actor, project, workspace) = five();
        let context = crate::project::ProjectContext {
            op_id,
            revision_id,
            actor: ModelUuid7::parse(&actor.to_string()).unwrap(),
            project,
            workspace,
        };
        crate::project::create_project(&parent, "proj", None, &context, &mut NoFault).unwrap();
        let dir = parent.join("proj");
        let store = RevisionStore::new(BlobStore::new(dir.clone()).unwrap());
        (root, store)
    }

    /// Five fresh identities, in the order every request takes them.
    fn five() -> (OpId, RevisionId, HostUuid7, ProjectId, WorkspaceId) {
        let mut source = IdSource::system();
        let mut next = || source.next_id().unwrap().to_string();
        (
            OpId::parse(&next()).unwrap(),
            RevisionId::parse(&next()).unwrap(),
            HostUuid7::parse(&next()).unwrap(),
            ProjectId::parse(&next()).unwrap(),
            WorkspaceId::parse(&next()).unwrap(),
        )
    }

    fn request() -> ImportRequest {
        let (op_id, revision_id, actor, project, workspace) = five();
        ImportRequest { op_id, revision_id, actor, project, workspace }
    }

    /// A contributor-original bolt definition: it follows no national standard.
    fn bolt() -> DefinitionRecord {
        DefinitionRecord::Fastener {
            spec: FastenerSpec {
                kind: FastenerKind::Bolt,
                head_kind: HeadKind::Hex,
                nominal_diameter_mm: 16.0,
                head_across_flats_mm: 24.0,
                head_height_mm: 10.0,
                nut_across_flats_mm: Some(24.0),
                nut_height_mm: Some(13.0),
                washer: Some(WasherSpec {
                    outer_diameter_mm: 30.0,
                    inner_diameter_mm: 17.0,
                    thickness_mm: 3.0,
                }),
                hole_clearance_mm: 2.0,
                lengths_mm: vec![30.0, 40.0, 50.0, 60.0, 80.0],
                thread_protrusion_mm: 5.0,
                washer_under_head: true,
                washer_under_nut: true,
                hole_mode: HoleMode::Generate,
                designation: Some("TEST-BOLT-16".to_owned()),
                standard: None,
                grade: None,
                display_name: None,
                mass_each_kg: None,
            },
        }
    }

    /// Publishes the bolt definition and answers its digest.
    fn define_bolt(store: &RevisionStore) -> ContentDigest {
        let (op_id, revision_id, actor, project, workspace) = five();
        define(store, &DefineRequest { op_id, revision_id, actor, project, workspace, definition: bolt() }, &mut NoFault)
            .unwrap()
            .digest
    }

    fn document(entries: &[&str]) -> String {
        format!("{{\"elements\":[{}]}}", entries.join(","))
    }

    /// The entries as one document, the fastener digest named where an entry asks for it.
    fn document_of(entries: &[&str], fastener: &ContentDigest) -> String {
        document(entries).replace("{FASTENER}", &fastener.to_string())
    }

    /// `count` tiny plates of the given thickness, each its own entry.
    fn tiny_plates(count: u32, thickness_mm: u32) -> Vec<String> {
        (0..count)
            .map(|index| {
                format!(
                    "{{\"kind\":\"plate\",\"id\":\"019a7bf0-0000-7000-8000-{:012x}\",\"width_mm\":10,\"length_mm\":10,\"thickness_mm\":{thickness_mm}}}",
                    0x1000 + index
                )
            })
            .collect()
    }

    /// A document of `count` tiny plates.
    fn plates(count: u32) -> String {
        document(&tiny_plates(count, 1).iter().map(String::as_str).collect::<Vec<_>>())
    }

    /// A document of `count` tiny plates of distinct bodies: each has a width of its own.
    fn distinct_plates(count: u32) -> String {
        let entries: Vec<String> = (0..count)
            .map(|index| {
                format!(
                    r#"{{"kind":"plate","id":"019a7bf0-0000-7000-8000-{:012x}","width_mm":{},"length_mm":10,"thickness_mm":1}}"#,
                    0x3000 + index,
                    10 + index
                )
            })
            .collect();
        document(&entries.iter().map(String::as_str).collect::<Vec<_>>())
    }

    fn import(store: &RevisionStore, text: &str, request: &ImportRequest) -> ImportOutcome {
        import_elements(store, text.as_bytes(), request, &mut NoFault).unwrap()
    }

    fn head_sequence(store: &RevisionStore) -> u64 {
        inspect(store).unwrap().revision.sequence
    }

    fn hole_count(store: &RevisionStore, id: &str) -> usize {
        let plate = inspect(store).unwrap().plates.into_iter().find(|p| p.authored.id.to_string() == id);
        plate.expect("the plate is in the store").authored.hole_records.len()
    }

    /// What the reply says of each entry, in its order: index, kind, the refusal's code, and
    /// whether the entry is in the revision.
    type Reported = (usize, &'static str, Option<ErrorCode>, bool);

    fn report(outcome: &ImportOutcome) -> Vec<Reported> {
        outcome.report.iter().map(|e| (e.index, e.kind, e.refusal.map(|why| why.code), e.authored)).collect()
    }

    // Entries of the tests below.
    const LOW_ENTRY: &str = r#"{"kind":"plate","id":"019a7bf0-0000-7000-8000-00000000a001","name":"Low","width_mm":1000,"length_mm":500,"thickness_mm":10}"#;
    const HIGH_ENTRY: &str = r#"{"kind":"plate","id":"019a7bf0-0000-7000-8000-00000000a002","name":"High","contour_mm":[[0,0,0],[1000,0,0],[1000,500,0],[0,500,0]],"thickness_mm":10,"translation_mm":[0,0,10]}"#;
    const HOLE_ENTRY: &str = r#"{"kind":"hole","element":"019a7bf0-0000-7000-8000-00000000a001","hole":{"round":{"centre_mm":[500,250],"diameter_mm":22}}}"#;
    const GROUP_ENTRY: &str = r#"{"kind":"bolt_group","id":"019a7bf0-0000-7000-8000-00000000a003","name":"G1","parts":["019a7bf0-0000-7000-8000-00000000a001","019a7bf0-0000-7000-8000-00000000a002"],"fastener":"{FASTENER}","point1_mm":[0,250,0],"point2_mm":[600,250,0],"plane_normal_mm":[0,0,1],"offset_start_mm":100,"spacing":{"spacings":{"spacings_mm":[150]}}}"#;
    const WELD_ENTRY: &str = r#"{"kind":"weld","id":"019a7bf0-0000-7000-8000-00000000a004","main":"019a7bf0-0000-7000-8000-00000000a001","secondary":"019a7bf0-0000-7000-8000-00000000a002","size_mm":6,"location":"workshop","side":"both"}"#;
    const BAD_PLATE: &str = r#"{"kind":"plate","id":"019a7bf0-0000-7000-8000-00000000a001","width_mm":100,"length_mm":100,"thickness_mm":0}"#;
    const SMALL_PLATE: &str = r#"{"kind":"plate","id":"019a7bf0-0000-7000-8000-00000000a005","width_mm":100,"length_mm":100,"thickness_mm":10}"#;
    const LOW_SMALL: &str = r#"{"kind":"plate","id":"019a7bf0-0000-7000-8000-00000000a001","width_mm":100,"length_mm":100,"thickness_mm":10}"#;
    const SMALL_HOLE: &str = r#"{"kind":"hole","element":"019a7bf0-0000-7000-8000-00000000a001","hole":{"round":{"centre_mm":[50,50],"diameter_mm":10}}}"#;
    const LOST_GROUP: &str = r#"{"kind":"bolt_group","id":"019a7bf0-0000-7000-8000-00000000a003","name":"G1","parts":["019a7bf0-0000-7000-8000-00000000a001"],"fastener":"{FASTENER}","point1_mm":[0,0,0],"point2_mm":[0,0,100],"plane_normal_mm":[1,0,0],"spacing":{"spacings":{"spacings_mm":[]}}}"#;
    const LOST_WELD: &str = r#"{"kind":"weld","id":"019a7bf0-0000-7000-8000-00000000a004","main":"019a7bf0-0000-7000-8000-00000000a001","secondary":"019a7bf0-0000-7000-8000-00000000a005","size_mm":6,"location":"site","side":"both"}"#;

    #[test]
    fn a_document_lands_as_one_revision_and_names_its_entries() {
        let (_root, store) = fresh_project();
        let fastener = define_bolt(&store);
        let head = head_sequence(&store);
        // Two stacked plates of the document, a hand-placed hole, a bolt group of two fasteners
        // through both plates and a workshop weld between them: one joint in five entries.
        let outcome = import(&store, &document_of(&[LOW_ENTRY, HIGH_ENTRY, HOLE_ENTRY, GROUP_ENTRY, WELD_ENTRY], &fastener), &request());
        assert!(!outcome.replayed);
        assert_eq!(outcome.entries, 5);
        assert_eq!((outcome.authored, outcome.plates, outcome.holes, outcome.bolt_groups, outcome.welds), (5, 2, 1, 1, 1));
        assert_eq!(report(&outcome), [(0, "plate", None, true), (1, "plate", None, true), (2, "hole", None, true), (3, "bolt_group", None, true), (4, "weld", None, true)]);
        assert_eq!(outcome.revision.unwrap().sequence, head + 1);
        // Each plate carries the holes the later entries gave it: the lower one its hand-placed
        // record and the two the group generated, the upper one the two generated ones.
        assert_eq!(hole_count(&store, LOW), 3);
        assert_eq!(hole_count(&store, HIGH), 2);
        let low = inspect(&store).unwrap().plates.into_iter().find(|p| p.authored.id.to_string() == LOW).unwrap();
        let mut owners: Vec<Option<String>> = low.authored.hole_records.iter().map(|r| r.owner.map(|o| o.to_string())).collect();
        owners.sort();
        assert_eq!(owners, [None, Some(GROUP.to_owned()), Some(GROUP.to_owned())]);
        assert_eq!(crate::weld::welds(&store).unwrap().len(), 1);
        assert_eq!(crate::bolt::bolt_groups(&store).unwrap().len(), 1);
        // The workshop weld joined the two plates of the document into one assembly, in the same
        // revision.
        let assemblies = inspect(&store).unwrap().elements.values().filter(|meta| meta.kind == "assembly").count();
        assert_eq!(assemblies, 1);
    }

    #[test]
    fn a_later_import_edits_the_parts_of_the_head() {
        let (_root, store) = fresh_project();
        let fastener = define_bolt(&store);
        import(&store, &document_of(&[LOW_ENTRY, HIGH_ENTRY], &fastener), &request());
        let head = head_sequence(&store);
        let outcome = import(&store, &document_of(&[HOLE_ENTRY, GROUP_ENTRY, WELD_ENTRY], &fastener), &request());
        assert_eq!(report(&outcome), [(0, "hole", None, true), (1, "bolt_group", None, true), (2, "weld", None, true)]);
        assert_eq!(outcome.revision.unwrap().sequence, head + 1);
        assert_eq!((hole_count(&store, LOW), hole_count(&store, HIGH)), (3, 2));
        assert_eq!(crate::weld::welds(&store).unwrap().len(), 1);
        assert_eq!(crate::bolt::bolt_groups(&store).unwrap().len(), 1);
    }

    #[test]
    fn a_refused_entry_is_reported_and_the_rest_are_authored() {
        use ErrorCode::{InvalidArgument, NotFound};
        // (the case, the entries, what the reply says of each, the plates the revision holds)
        for (case, entries, expected, plates_left) in [
            ("an engine refusal", vec![BAD_PLATE, LOST_GROUP, LOST_WELD, SMALL_PLATE],
                vec![(0, "plate", Some(InvalidArgument), false), (1, "bolt_group", Some(NotFound), false), (2, "weld", Some(NotFound), false), (3, "plate", None, true)], 1),
            ("an entry that is not readable", vec![
                r#"{"kind":"plate","id":"019a7bf0-0000-7000-8000-00000000a001","width_mm":100}"#,
                r#"{"kind":"weld","id":"019a7bf0-0000-7000-8000-00000000a004"}"#,
                r#"{"kind":"plate","id":"019a7bf0-0000-7000-8000-00000000a005","width_mm":100,"length_mm":100,"thickness_mm":10,"no-such-field":1}"#,
                r#"{"kind":"no-such-kind","id":"019a7bf0-0000-7000-8000-00000000a006"}"#,
                SMALL_PLATE,
            ], vec![
                (0, "plate", Some(InvalidArgument), false),
                (1, "weld", Some(InvalidArgument), false),
                (2, "plate", Some(InvalidArgument), false),
                (3, "unknown", Some(InvalidArgument), false),
                (4, "plate", None, true),
            ], 1),
        ] {
            let (_root, store) = fresh_project();
            let fastener = define_bolt(&store);
            let head = head_sequence(&store);
            let outcome = import(&store, &document_of(&entries, &fastener), &request());
            assert_eq!(outcome.entries, entries.len(), "{case}");
            assert_eq!(report(&outcome), expected, "{case}");
            assert_eq!(outcome.revision.unwrap().sequence, head + 1, "{case}");
            assert_eq!(inspect(&store).unwrap().plates.len(), plates_left, "{case}");
        }
    }

    #[test]
    fn an_identity_of_the_head_skips_only_its_entry() {
        let (_root, store) = fresh_project();
        import(&store, &document(&[LOW_SMALL]), &request());
        // The first entry names the plate the head holds; the second is new.
        let request = request();
        let second = document(&[LOW_SMALL, SMALL_PLATE]);
        let outcome = import(&store, &second, &request);
        assert_eq!(report(&outcome), [(0, "plate", Some(ErrorCode::DuplicateId), false), (1, "plate", None, true)]);
        // A retry answers the same: the plate the head held is not the second import's work.
        let again = import(&store, &second, &request);
        assert!(again.replayed);
        assert_eq!(report(&again), [(0, "plate", None, false), (1, "plate", None, true)]);
        assert_eq!(again.authored, 1);
    }

    #[test]
    fn a_plate_entry_names_what_is_wrong_with_its_contour() {
        use ErrorCode::{InvalidArgument, LimitExceeded};
        const ID: &str = r#"{"kind":"plate","id":"019a7bf0-0000-7000-8000-00000000a001","contour_mm":"#;
        let (_root, store) = fresh_project();
        let head = head_sequence(&store);
        let long = format!(r#"{ID}[{}],"thickness_mm":10}}"#, vec!["[0,0,0]"; 1025].join(","));
        // (the entry, the code, the words of the message). A document whose every entry is
        // refused answers with the report and writes nothing.
        for (text, code, words) in [
            (format!(r#"{ID}[[0,0,0],[100,0,0]],"thickness_mm":10}}"#), InvalidArgument, "contour needs at least 3 points"),
            (long, LimitExceeded, "contour has more than 1024 points"),
            (format!(r#"{ID}[[0,0,0],[100,0,0],[100,0,100]],"thickness_mm":10}}"#), InvalidArgument, "lies in the plate's own plane"),
        ] {
            let outcome = import(&store, &document(&[&text]), &request());
            assert_eq!(outcome.authored, 0, "{words}");
            assert!(outcome.revision.is_none(), "{words}");
            let why = outcome.report[0].refusal.expect("the entry is refused");
            assert_eq!(why.code, code, "{words}: {}", why.message);
            assert!(why.message.contains(words), "{}", why.message);
        }
        assert_eq!(head_sequence(&store), head);
    }

    /// A straight bar of the head above the two plates: 100 by 20 along X at y = 250, its wall
    /// from z = 35 to z = 55. Answers the bar's identity.
    fn define_bar(store: &RevisionStore) -> String {
        use steel::model::command::{CreateStraightMember, MemberKind};
        let (op_id, revision_id, actor, project, workspace) = five();
        let profile = define(store, &DefineRequest {
            op_id, revision_id, actor, project, workspace,
            definition: DefinitionRecord::RectangleProfile {
                width_mm: 100.0,
                height_mm: 20.0,
                section: steel::model::definition::SectionProperties {
                    designation: Some("BAR 100x20".to_owned()),
                    standard: None,
                    area_mm2: None,
                    mass_per_meter_kg: None,
                    surface_per_meter_m2: None,
                    display_name: None,
                    area_convention: Default::default(),
                },
            },
        }, &mut NoFault).unwrap().digest;
        let bar = "019a7bf0-0000-7000-8000-00000000a010";
        let (op_id, revision_id, actor, project, workspace) = five();
        crate::member::create_member(store, &crate::member::CreateMemberRequest {
            op_id, revision_id, actor, project, workspace,
            command: CreateStraightMember {
                new_id: ElementId::parse(bar).unwrap(),
                kind: MemberKind::Beam,
                name: "Bar".to_owned(),
                class: 0,
                axis_points_mm: [[0.0, 250.0, 45.0], [3000.0, 250.0, 45.0]],
                profile_digest: profile,
                placement: Placement::IDENTITY,
                roll_rad: None,
                section_placement: None,
                material_digest: None,
            },
        }, &mut NoFault).unwrap();
        bar.to_owned()
    }

    const TOP_ENTRY: &str = r#"{"kind":"plate","id":"019a7bf0-0000-7000-8000-00000000a006","name":"Top","width_mm":1000,"length_mm":500,"thickness_mm":10,"translation_mm":[0,0,20]}"#;
    const GROUP2_ENTRY: &str = r#"{"kind":"bolt_group","id":"019a7bf0-0000-7000-8000-00000000a007","name":"G2","parts":["019a7bf0-0000-7000-8000-00000000a001","019a7bf0-0000-7000-8000-00000000a002","019a7bf0-0000-7000-8000-00000000a006"],"fastener":"{FASTENER}","point1_mm":[0,100,0],"point2_mm":[600,100,0],"plane_normal_mm":[0,0,1],"offset_start_mm":100,"spacing":{"spacings":{"spacings_mm":[150]}}}"#;

    /// The first group builds the staged geometry over the plates of the head; the top plate
    /// comes after it, and the second group is placed through all three plates.
    #[test]
    fn a_group_sees_a_plate_staged_after_the_geometry_was_built() {
        let (_root, store) = fresh_project();
        let fastener = define_bolt(&store);
        import(&store, &document_of(&[LOW_ENTRY, HIGH_ENTRY], &fastener), &request());
        let outcome = import(&store, &document_of(&[GROUP_ENTRY, TOP_ENTRY, GROUP2_ENTRY], &fastener), &request());
        assert_eq!(report(&outcome), [(0, "bolt_group", None, true), (1, "plate", None, true), (2, "bolt_group", None, true)]);
        assert_eq!((hole_count(&store, LOW), hole_count(&store, HIGH), hole_count(&store, "019a7bf0-0000-7000-8000-00000000a006")), (4, 4, 2));
    }

    /// The shank crosses the two plates and then the bar's wall: the bar takes one record per
    /// fastener, owned by the group, beside the records of the plates.
    #[test]
    fn a_group_drills_a_member_of_the_head_as_well_as_the_plates() {
        let (_root, store) = fresh_project();
        let fastener = define_bolt(&store);
        import(&store, &document_of(&[LOW_ENTRY, HIGH_ENTRY], &fastener), &request());
        let bar = define_bar(&store);
        let group = GROUP_ENTRY.replace(r#"a002"],"fastener""#, &format!(r#"a002","{bar}"],"fastener""#));
        let outcome = import(&store, &document_of(&[&group], &fastener), &request());
        assert_eq!(report(&outcome), [(0, "bolt_group", None, true)]);
        let members = inspect(&store).unwrap().members;
        let records = &members[0].authored.hole_records;
        assert_eq!(records.len(), 2);
        assert!(records.iter().all(|record| record.owner.is_some()));
        assert_eq!((hole_count(&store, LOW), hole_count(&store, HIGH)), (2, 2));
    }

    #[test]
    fn a_retried_import_replays_and_other_bytes_under_the_id_are_reuse() {
        let (_root, store) = fresh_project();
        let fastener = define_bolt(&store);
        let request = request();
        let joint = document_of(&[LOW_ENTRY, HIGH_ENTRY, HOLE_ENTRY, GROUP_ENTRY, WELD_ENTRY], &fastener);
        let first = import(&store, &joint, &request);
        let landed = first.revision.clone().unwrap().sequence;
        let again = import(&store, &joint, &request);
        assert!(again.replayed);
        assert_eq!(again.revision, first.revision);
        assert_eq!((again.authored, again.entries), (5, 5));
        assert_eq!(report(&again), [(0, "plate", None, true), (1, "plate", None, true), (2, "hole", None, true), (3, "bolt_group", None, true), (4, "weld", None, true)]);
        // The same operation id over other bytes is reuse, and nothing moves.
        let other = import_elements(&store, document(&[SMALL_PLATE]).as_bytes(), &request, &mut NoFault).unwrap_err();
        assert_eq!(other.code, ErrorCode::OpIdReuse);
        assert_eq!(head_sequence(&store), landed);
    }

    #[test]
    fn a_document_that_names_one_element_id_twice_is_refused_whole() {
        let (_root, store) = fresh_project();
        let head = head_sequence(&store);
        // The report of a retry goes by the elements the accepted revision holds, which could
        // not tell the second plate under one id from the first: refused before any work.
        let twice = document(&[SMALL_PLATE, SMALL_PLATE]);
        let error = import_elements(&store, twice.as_bytes(), &request(), &mut NoFault).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidArgument);
        assert!(error.message.contains("names one element id twice"), "{}", error.message);
        assert_eq!(head_sequence(&store), head);
        // A hole names the part it goes into, which an earlier entry created: it creates
        // nothing, so the document lands.
        let outcome = import(&store, &document(&[LOW_SMALL, SMALL_HOLE]), &request());
        assert_eq!(report(&outcome), [(0, "plate", None, true), (1, "hole", None, true)]);
        assert_eq!(hole_count(&store, LOW), 1);
    }

    #[test]
    fn the_bound_of_one_revision_is_the_footprint_of_512_created_elements() {
        // A created element costs its lifecycle read and the seven groups a create writes.
        let footprint = Footprint::for_create(ElementId::parse(HIGH).unwrap(), None).unwrap();
        assert_eq!(footprint.reads().len() + footprint.writes().len(), FOOTPRINT_OF_A_CREATED_ELEMENT);
        let (_root, store) = fresh_project();
        let head = head_sequence(&store);
        // Well inside the bounds, plates land in one revision.
        let outcome = import(&store, &plates(64), &request());
        assert_eq!(outcome.authored, 64);
        assert_eq!(outcome.revision.unwrap().sequence, head + 1);
        assert_eq!(inspect(&store).unwrap().plates.len(), 64);
        // The layer engine observes 10 footprint entries for a plate of one shared body where
        // the import declares 8, and 12 for a plate of a body of its own, so its 4,096 stop a
        // document at 409 such plates and at 341 distinct ones: plates never reach the
        // footprint bound. A document at that bound is refused whole after its entries were
        // decided, the remedy named, and nothing is written.
        let at_bound = plates(u32::try_from(MAX_CREATED_PER_IMPORT).unwrap());
        let error = import_elements(&store, at_bound.as_bytes(), &request(), &mut NoFault).unwrap_err();
        assert_eq!(error.code, ErrorCode::LimitExceeded);
        assert!(error.message.contains("split it"), "{}", error.message);
        assert_eq!(head_sequence(&store), head + 1);
        // One created element past the footprint bound: refused whole before any work, the
        // bound named.
        let oversized = plates(u32::try_from(MAX_CREATED_PER_IMPORT + 1).unwrap());
        let error = import_elements(&store, oversized.as_bytes(), &request(), &mut NoFault).unwrap_err();
        assert_eq!(error.code, ErrorCode::LimitExceeded);
        assert!(error.message.contains("512"), "{}", error.message);
        assert_eq!(head_sequence(&store), head + 1);
        // More entries than one import reads, whatever they hold: refused before anything is
        // kept for an entry.
        let many = format!("{{\"elements\":[{}]}}", vec!["{}"; MAX_ENTRIES_PER_DOCUMENT + 1].join(","));
        let error = import_elements(&store, many.as_bytes(), &request(), &mut NoFault).unwrap_err();
        assert_eq!(error.code, ErrorCode::LimitExceeded);
        assert!(error.message.contains("65536"), "{}", error.message);
        assert_eq!(head_sequence(&store), head + 1);
        // A plate of a body of its own costs the layer engine 12 entries, not 10: 341 land in
        // one revision, and the 342nd is refused the same way, with nothing written.
        let (_root, store) = fresh_project();
        let head = head_sequence(&store);
        let distinct = u32::try_from(MAX_FOOTPRINT_ENTRIES / OWN_BODY_ENTRIES).unwrap();
        let error = import_elements(&store, distinct_plates(distinct + 1).as_bytes(), &request(), &mut NoFault).unwrap_err();
        assert_eq!(error.code, ErrorCode::LimitExceeded);
        assert!(error.message.contains("split it"), "{}", error.message);
        assert_eq!(head_sequence(&store), head);
        let outcome = import(&store, &distinct_plates(distinct), &request());
        assert_eq!(outcome.authored, usize::try_from(distinct).unwrap());
        assert_eq!(outcome.revision.unwrap().sequence, head + 1);
    }

    #[test]
    fn the_report_lists_the_first_256_entries_and_the_counts_cover_the_document() {
        let (_root, store) = fresh_project();
        // More refused entries than the reply lists, then one that lands: every entry is
        // counted, the refused ones are listed up to the cap in document order, and the flag
        // names the rest.
        let mut entries = tiny_plates(u32::try_from(MAX_ENTRIES_LISTED).unwrap() + 1, 0);
        entries.push(SMALL_PLATE.to_owned());
        let entries = entries.iter().map(String::as_str).collect::<Vec<_>>();
        let outcome = import(&store, &document(&entries), &request());
        assert_eq!((outcome.entries, outcome.authored), (MAX_ENTRIES_LISTED + 2, 1));
        assert!(outcome.report_truncated);
        let listed = (0..MAX_ENTRIES_LISTED)
            .map(|index| (index, "plate", Some(ErrorCode::InvalidArgument), false))
            .collect::<Vec<_>>();
        assert_eq!(report(&outcome), listed);
        assert_eq!(inspect(&store).unwrap().plates.len(), 1);
    }

    #[test]
    fn a_document_that_is_not_a_document_is_refused() {
        let (_root, store) = fresh_project();
        let head = head_sequence(&store);
        for (text, message) in [
            ("not json", "not a JSON object"),
            ("{\"elements\":{}}", "not a JSON object"),
            ("[]", "not a JSON object"),
            ("{\"entries\":[]}", "not a JSON object"),
            ("{\"elements\":[]}", "holds no element"),
        ] {
            let error = import_elements(&store, text.as_bytes(), &request(), &mut NoFault).unwrap_err();
            assert_eq!(error.code, ErrorCode::InvalidArgument, "{text}");
            assert!(error.message.contains(message), "{text}: {}", error.message);
        }
        let huge = vec![b' '; MAX_DOCUMENT_BYTES + 1];
        let error = import_elements(&store, &huge, &request(), &mut NoFault).unwrap_err();
        assert_eq!(error.code, ErrorCode::LimitExceeded);
        assert_eq!(head_sequence(&store), head);
    }
}

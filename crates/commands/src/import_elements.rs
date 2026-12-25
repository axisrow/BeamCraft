// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! `import-elements` (issue #854, slice 3, part 1): one JSON document of plates, holes and welds
//! becomes one revision of a store, and the result says what became of every entry. Bolt groups
//! are the second part of the slice.
//!
//! This is the bulk path of the batch authoring: one document, one `prepare`, one revision,
//! whatever the number of entries. A session batch drafts one command at a time, and every
//! drafted command re-opens the accumulated draft; here the stage is composed once.
//!
//! * An entry is decided in document order against the head plus the entries before it, so a
//!   weld can name a plate of the same document.
//! * Every entry is decided by the engine function of its single command (`admit_create_plate`,
//!   `add_hole_after`, `Parts::plan`), so their rules, caps and refusals hold unchanged.
//! * A refused entry is skipped and reported with its index, kind, identity, code and message.
//!   The others are authored. Nothing is written only for an unreadable or empty document, a
//!   document beyond the bound of one revision, or one whose every entry was refused (that one
//!   answers with the report and no revision).
//! * One revision is bounded by the F04 footprint of [`MAX_FOOTPRINT_ENTRIES`] entries, 8 for a
//!   created element: a document that creates more than [`MAX_CREATED_PER_IMPORT`] elements is
//!   refused before any work.
//! * A plate of the document is created with the hole records later entries gave it, as a copy
//!   of a drilled plate is.
//! * The operation id is the retry key. The identities an import derives (one operation per
//!   entry, the hole records, the assembly of a workshop weld) are functions of it, so a retry
//!   rebuilds the same request; other bytes under the same id are `OP_ID_REUSE`.

use crate::copy::creation_changes;
use crate::definition::material_lookup;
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
use steel::engine::command::{add_hole_after, origin_rectangle_contour};
use steel::engine::committed::{MemberRecord, PlateRecord};
use steel::engine::part::PartRecord;
use steel::engine::transaction::{Admission, PriorOp, admit_create_plate};
use steel::engine::weld::{AssemblyWork, PartKind, Parts, WeldPlan};
use steel::layer as steel_layer;
use steel::model::command::{
    AddHole, CreatePlate, CreateWeld, HoleSpec, PlateSide, WeldAssemble, WeldContour, WeldGeometry,
    WeldLocation, WeldSide, WeldSpec, WeldSymbol, WeldType,
};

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
/// Holes are not counted: they write into parts the document or the head already holds.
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
    /// `plate`, `hole`, `weld`, or `unknown` for an entry whose kind is not one of them.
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
    Weld,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Plate => "plate",
            Self::Hole => "hole",
            Self::Weld => "weld",
        }
    }

    fn parse(token: &str) -> Option<Self> {
        match token {
            "plate" => Some(Self::Plate),
            "hole" => Some(Self::Hole),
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

/// Whether a plate's new body stores as a mesh. Checked where a record is produced, so a body
/// that does not store refuses its entry alone and `finish` fails for no record.
fn stores(record: &PlateRecord) -> Result<(), Refusal> {
    kernel_mesh(&record.body.solid).map(|_| ())
}

/// What an identity names in the head plus what the document staged so far.
enum Named<'a> {
    /// A plate, as it stands.
    Plate(&'a PlateRecord),
    /// A beam or a column.
    Member,
    /// Nothing the head or the document holds.
    Nothing,
}

#[derive(Default)]
struct Counts {
    authored: usize,
    plates: usize,
    holes: usize,
    welds: usize,
}

impl Counts {
    fn record(&mut self, kind: Kind) {
        self.authored += 1;
        match kind {
            Kind::Plate => self.plates += 1,
            Kind::Hole => self.holes += 1,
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
    let prepared = author.prepare(
        Prepare {
            context: opened.context.clone(),
            op_id: request.op_id.to_string(),
            actor: request.actor.to_string(),
            schema,
            resources: Vec::new(),
            changes,
        },
        &control,
    )?;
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
    Weld(WeldEntry),
}

impl Entry {
    fn kind(&self) -> Kind {
        match self {
            Self::Plate(_) => Kind::Plate,
            Self::Hole(_) => Kind::Hole,
            Self::Weld(_) => Kind::Weld,
        }
    }

    /// The element the entry creates, or the part a hole goes into.
    fn id(&self) -> ElementId {
        match self {
            Self::Plate(entry) => entry.id,
            Self::Hole(entry) => entry.element,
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
    /// Every plate whose record differs from the head's: a plate of the document, or a plate
    /// of the head that gained hole records.
    touched: BTreeMap<ElementId, PlateRecord>,
    /// Hole records the import added to a plate so far; its ordinals continue after them.
    added: BTreeMap<ElementId, usize>,
    /// Every record identity of the head, and those the import derived.
    record_ids: BTreeSet<OpId>,
    /// The creates of the welds.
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
        // refused here, alone, and stages nothing.
        stores(&record)?;
        self.parts.insert(entry.id, PartKind::Part);
        self.parts.insert_member(entry.id, MemberKind::Plate);
        self.parts.set_name(entry.id, record.authored.name.clone());
        self.new_plates.push(entry.id);
        self.touched.insert(entry.id, record);
        Ok(outcome.footprint)
    }

    /// The plate an entry names as it stands: what an earlier entry staged, else the head's.
    fn named(&self, id: &ElementId) -> Named<'_> {
        if let Some(record) = self.touched.get(id) {
            return Named::Plate(record);
        }
        if let Some(record) = self
            .head_plates
            .iter()
            .find(|record| record.authored.id == *id)
        {
            return Named::Plate(record);
        }
        if self
            .head_members
            .iter()
            .any(|record| record.authored.id == *id)
        {
            return Named::Member;
        }
        Named::Nothing
    }

    fn stage_hole(&mut self, entry: &HoleEntry, op: OpId) -> Result<Footprint, Refusal> {
        if self.shared(&entry.element) {
            return Err(shared_instance());
        }
        let head = match self.named(&entry.element) {
            Named::Plate(record) => record.authored.clone(),
            Named::Member => {
                return Err(refusal(
                    ErrorCode::UnsupportedGeometry,
                    "a hole entry drills a plate; add a member hole with add-hole",
                ));
            }
            Named::Nothing => {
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
        // The ordinal continues after the head's counter and the records the import added.
        let next_ordinal = self
            .decoded
            .hole_history
            .get(&entry.element)
            .map_or(0, |entry| usize::from(entry.next_ordinal))
            + self.added.get(&entry.element).copied().unwrap_or(0);
        let (authored, body) = add_hole_after(&head, &command, &used, next_ordinal)?;
        let materials = material_lookup(&self.decoded.definitions);
        let quantities =
            body.quantities_for(authored.material.as_ref().map(&materials).transpose()?)?;
        let record = PlateRecord {
            authored,
            body,
            quantities,
        };
        stores(&record)?;
        self.touched.insert(entry.element, record);
        *self.added.entry(entry.element).or_default() += 1;
        self.record_ids.insert(op);
        drilled(entry.element)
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

    /// Whether `part` shares its definition with other instances (P11): its records are not
    /// written here.
    fn shared(&self, part: &ElementId) -> bool {
        self.decoded
            .instances
            .group(*part)
            .is_ok_and(|group| group.len() > 1)
    }

    /// The changes of everything staged, and the footprint they declared.
    fn finish(self) -> Result<(Vec<Change>, Footprint), Refusal> {
        let mut changes = Vec::new();
        // A plate of the document is created with the records later entries gave it, as a copy
        // of a drilled plate is.
        for id in &self.new_plates {
            let record = self.touched.get(id).ok_or_else(not_staged)?;
            changes.extend(creation_changes(&PartRecord::Plate(Box::new(
                record.clone(),
            )))?);
        }
        for (id, record) in &self.touched {
            if self.new_plates.contains(id) {
                continue;
            }
            changes.push(steel_layer::hole_records(
                id.to_string(),
                record.authored.hole_records.clone(),
            ));
            changes.push(part_mesh_change(record)?);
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
    use crate::plate::inspect;
    use beamcraft_host::ids::IdSource;
    use beamcraft_host::revision::{NoFault, Uuid7 as HostUuid7};
    use beamcraft_host::storage::BlobStore;
    use beamcraft_model::id::Uuid7 as ModelUuid7;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    static NEXT: AtomicU32 = AtomicU32::new(0);

    const LOW: &str = "019a7bf0-0000-7000-8000-00000000a001";
    const HIGH: &str = "019a7bf0-0000-7000-8000-00000000a002";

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

    fn document(entries: &[&str]) -> String {
        format!("{{\"elements\":[{}]}}", entries.join(","))
    }

    /// A document of `count` tiny plates.
    fn plates(count: u32) -> String {
        let entries: Vec<String> = (0..count)
            .map(|index| {
                format!(
                    "{{\"kind\":\"plate\",\"id\":\"019a7bf0-0000-7000-8000-{:012x}\",\"width_mm\":10,\"length_mm\":10,\"thickness_mm\":1}}",
                    0x1000 + index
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
    const WELD_ENTRY: &str = r#"{"kind":"weld","id":"019a7bf0-0000-7000-8000-00000000a004","main":"019a7bf0-0000-7000-8000-00000000a001","secondary":"019a7bf0-0000-7000-8000-00000000a002","size_mm":6,"location":"workshop","side":"both"}"#;
    const BAD_PLATE: &str = r#"{"kind":"plate","id":"019a7bf0-0000-7000-8000-00000000a001","width_mm":100,"length_mm":100,"thickness_mm":0}"#;
    const SMALL_PLATE: &str = r#"{"kind":"plate","id":"019a7bf0-0000-7000-8000-00000000a005","width_mm":100,"length_mm":100,"thickness_mm":10}"#;
    const LOW_SMALL: &str = r#"{"kind":"plate","id":"019a7bf0-0000-7000-8000-00000000a001","width_mm":100,"length_mm":100,"thickness_mm":10}"#;
    const LOST_WELD: &str = r#"{"kind":"weld","id":"019a7bf0-0000-7000-8000-00000000a004","main":"019a7bf0-0000-7000-8000-00000000a001","secondary":"019a7bf0-0000-7000-8000-00000000a005","size_mm":6,"location":"site","side":"both"}"#;

    #[test]
    fn a_document_lands_as_one_revision_and_names_its_entries() {
        let (_root, store) = fresh_project();
        let head = head_sequence(&store);
        // Two stacked plates of the document, a hand-placed hole in the lower one and a workshop
        // weld between them.
        let outcome = import(&store, &document(&[LOW_ENTRY, HIGH_ENTRY, HOLE_ENTRY, WELD_ENTRY]), &request());
        assert!(!outcome.replayed);
        assert_eq!(outcome.entries, 4);
        assert_eq!((outcome.authored, outcome.plates, outcome.holes, outcome.welds), (4, 2, 1, 1));
        assert_eq!(report(&outcome), [(0, "plate", None, true), (1, "plate", None, true), (2, "hole", None, true), (3, "weld", None, true)]);
        assert_eq!(outcome.revision.unwrap().sequence, head + 1);
        // The lower plate is created with the record the later entry gave it, as a copy of a
        // drilled plate is; the upper plate holds none.
        assert_eq!((hole_count(&store, LOW), hole_count(&store, HIGH)), (1, 0));
        assert_eq!(crate::weld::welds(&store).unwrap().len(), 1);
        // The workshop weld joined the two plates of the document into one assembly, in the same
        // revision.
        let assemblies = inspect(&store).unwrap().elements.values().filter(|meta| meta.kind == "assembly").count();
        assert_eq!(assemblies, 1);
    }

    #[test]
    fn a_later_import_edits_the_parts_of_the_head() {
        let (_root, store) = fresh_project();
        import(&store, &document(&[LOW_ENTRY, HIGH_ENTRY]), &request());
        let head = head_sequence(&store);
        let outcome = import(&store, &document(&[HOLE_ENTRY, WELD_ENTRY]), &request());
        assert_eq!(report(&outcome), [(0, "hole", None, true), (1, "weld", None, true)]);
        assert_eq!(outcome.revision.unwrap().sequence, head + 1);
        // The lower plate of the head keeps its hand-placed record and takes the welded assembly.
        assert_eq!((hole_count(&store, LOW), hole_count(&store, HIGH)), (1, 0));
        assert_eq!(crate::weld::welds(&store).unwrap().len(), 1);
    }

    #[test]
    fn a_refused_entry_is_reported_and_the_rest_are_authored() {
        use ErrorCode::{InvalidArgument, NotFound};
        // (the case, the entries, what the reply says of each, the plates the revision holds)
        for (case, entries, expected, plates_left) in [
            ("an engine refusal", vec![BAD_PLATE, LOST_WELD, SMALL_PLATE],
                vec![(0, "plate", Some(InvalidArgument), false), (1, "weld", Some(NotFound), false), (2, "plate", None, true)], 1),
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
            let head = head_sequence(&store);
            let outcome = import(&store, &document(&entries), &request());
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

    #[test]
    fn a_retried_import_replays_and_other_bytes_under_the_id_are_reuse() {
        let (_root, store) = fresh_project();
        let request = request();
        let joint = document(&[LOW_ENTRY, HIGH_ENTRY, HOLE_ENTRY, WELD_ENTRY]);
        let first = import(&store, &joint, &request);
        let landed = first.revision.clone().unwrap().sequence;
        let again = import(&store, &joint, &request);
        assert!(again.replayed);
        assert_eq!(again.revision, first.revision);
        assert_eq!((again.authored, again.entries), (4, 4));
        assert_eq!(report(&again), [(0, "plate", None, true), (1, "plate", None, true), (2, "hole", None, true), (3, "weld", None, true)]);
        // The same operation id over other bytes is reuse, and nothing moves.
        let other = import_elements(&store, document(&[SMALL_PLATE]).as_bytes(), &request, &mut NoFault).unwrap_err();
        assert_eq!(other.code, ErrorCode::OpIdReuse);
        assert_eq!(head_sequence(&store), landed);
    }

    #[test]
    fn the_bound_of_one_revision_is_the_footprint_of_512_created_elements() {
        // A created element costs its lifecycle read and the seven groups a create writes.
        let footprint = Footprint::for_create(ElementId::parse(HIGH).unwrap(), None).unwrap();
        assert_eq!(footprint.reads().len() + footprint.writes().len(), FOOTPRINT_OF_A_CREATED_ELEMENT);
        let (_root, store) = fresh_project();
        let head = head_sequence(&store);
        let outcome = import(&store, &plates(64), &request());
        assert_eq!(outcome.authored, 64);
        assert_eq!(outcome.revision.unwrap().sequence, head + 1);
        assert_eq!(inspect(&store).unwrap().plates.len(), 64);
        // One created element past the bound: refused whole before any work, the bound named.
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

// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Weld adapter (A06, A15): `CreateWeld` and `UpdateWeld`, each committed as the next revision,
//! a read of the welds of the head, and the welds that follow an edited part.
//!
//! A weld is an element of kind `connection` with its own UUIDv7, label and identity placement,
//! explicitly authored weld properties and one `bim:connects` record naming the main part, then
//! the part welded to it. It has no material. A weld with a line (A15) also has a derived solid;
//! the engine ([`steel::engine::weld_joint`]) finds the line where the two parts meet or takes
//! the user's points. The record lives with the weld; the engine ([`steel::engine::weld`])
//! decides the identity, the parts' kinds and the assembly step of the weld assembly amendment
//! from the head model; the layer engine re-checks the same rules on the candidate and the strict
//! verifier on the committed bytes.
//!
//! Under the amendment a workshop weld (`assemble = auto`, the default) also joins its two parts
//! into one assembly in the same revision: one transaction and one undo unit for the weld and
//! the assembly work. Deleting the weld takes the parts it alone joined out of the assembly again
//! (`without_weld`); an edit of its location changes no assembly.
//!
//! Replay of an `op_id` is decided from the revision the host ledger recorded for it: a creation
//! is a replay only when that revision created exactly this weld (present there, absent from the
//! revision before), an edit only when the patch leads from the weld before that revision to the
//! weld in it, whatever the head holds now. Deleting a welded part is `DEPENDENCY_CONFLICT` while
//! the weld connects it (no cascade); deleting the weld is `delete-element`. Copying a weld is
//! refused (`DV-REL-011`).

use crate::assembly::read_prims;
use crate::plate::{
    Decoded, DerivedMesh, check_footprint, kernel_mesh, number, numbers, plain_mesh_change,
    prior_op_with, property, published_mesh, replay_summary, text,
};
use crate::publication::{PublishRequest, changed_layers, publish_revision};
use beamcraft_engine::assembly::PartKind as MemberKind;
use beamcraft_engine::footprint::Footprint;
use beamcraft_host::revision::{CommitHook, CommitOutcome, RevisionError, RevisionStore};
use beamcraft_layer_engine::authored::{
    Change, Element, Placement as LayerPlacement, Prepare, Shape, schema_identity, validate_layers,
};
use beamcraft_layer_engine::{Control, OpenRequest, Prim, Reader, Value};
use beamcraft_model::command::{CommandError, Placement};
use beamcraft_model::digest::{ContentDigest, Sha256};
use beamcraft_model::error::ErrorCode;
use beamcraft_model::id::{ElementId, OpId};
use session::Refusal;
use session::pipeline::{
    RevisionSummary, base_of, control, default_command_id, digest_of, host_uuid, integrity,
    load_base, open_base, summarize,
};
use std::collections::{BTreeMap, BTreeSet};
use steel::engine::command::MaterialInfo;
use steel::engine::edge_cut::{groove_cuts, is_owned};
use steel::engine::part::PartRecord;
use steel::engine::quantity::QuantityRecord;
use steel::engine::transaction::PriorOp;
use steel::engine::weld::{AssemblyWork, PartKind, Parts, Unweld, WeldPlan};
use steel::engine::weld_joint::{JointLine, PartBody, joint_line, welds_overlap};
use steel::layer as steel_layer;
use steel::layer::{GrooveRecord, Weld, WeldPath};
use steel::model::command::{
    CreateWeld, Groove, UpdateWeld, WeldContour, WeldGeometry, WeldLine, WeldLocation, WeldRun,
    WeldSide, WeldSpec, WeldSymbol, WeldType,
};
use steel::model::command::{CutRecord, KeepSide};

/// The metal left between two grooves that would meet in one line, in millimetres.
const ROOT_LAND_MM: f64 = 0.02;
/// Where the generated identities of grooves start, past the bolt holes the same edit may write.
const GROOVE_SERIALS: usize = 1 << 20;
/// Ordinals a part has for its cut records.
const MAX_CUT_ORDINALS: u16 = 1000;

/// Identities of one A06 call beyond the command itself.
pub type WeldContext = crate::CommandContext;

/// One weld of the head.
#[derive(Debug, Clone, PartialEq)]
pub struct WeldView {
    /// Identity.
    pub id: ElementId,
    /// Label.
    pub name: String,
    /// The main part.
    pub main: ElementId,
    /// The part welded to it.
    pub secondary: ElementId,
    /// The authored properties.
    pub spec: WeldSpec,
    /// The line, symbol data and stored solid facts (A15); `None` for a weld without a line.
    pub line: Option<WeldLineView>,
    /// The parts whose edges this weld has cut to its groove.
    pub cut_parts: Vec<ElementId>,
}

impl WeldView {
    /// Whether the weld should bevel or round the edges of its parts and has cut none of them: the parts of a
    /// long curved line, a lofted plate or a shared instance definition stay whole.
    pub fn uncut(&self) -> bool {
        self.spec.groove.is_some_and(|groove| groove.prepare)
            // A square groove needs no cut where the parts already stand at its gap.
            && self.spec.weld_type.has_angle()
            && self.cut_parts.is_empty()
            && self.line.as_ref().is_some_and(|l| !l.runs.is_empty())
    }

    /// The geometry a command would ask for to get this weld.
    pub fn geometry(&self) -> Option<WeldGeometry> {
        self.line.as_ref().map(|line| line.geometry.clone())
    }
}

/// The line, symbol data and stored volume of one weld (A15).
#[derive(Debug, Clone, PartialEq)]
pub struct WeldLineView {
    /// Where the line comes from and the symbol data.
    pub geometry: WeldGeometry,
    /// The placed runs. Empty for a line from the contact of two parts that do not meet now; the
    /// weld then has no solid.
    pub runs: Vec<WeldRun>,
    /// World length of all runs in millimetres.
    pub length_mm: f64,
    /// The stored analytic volume of the weld solid in mm3; zero without a solid.
    pub volume_mm3: f64,
}

/// Result of `create_weld` and `update_weld`.
#[derive(Debug, Clone, PartialEq)]
pub struct WeldChange {
    /// True when the same operation was already committed and nothing was written.
    pub replayed: bool,
    /// The revision that holds the result.
    pub revision: RevisionSummary,
    /// The declared footprint; `None` for a replay.
    pub footprint: Option<Footprint>,
    /// Names of the layers whose bytes changed (empty for a replay).
    pub changed_layers: Vec<String>,
    /// The assembly work the amendment performed; `None` for an edit, a replay, a site weld,
    /// `off`, or parts already in one assembly.
    pub assembly: Option<AssemblyWork>,
    /// The welds of the resulting head.
    pub welds: Vec<WeldView>,
}

/// The kinds of a pinned model's elements and its welds.
struct Model {
    parts: Parts,
    welds: Vec<WeldView>,
}

pub(crate) fn weld_of(
    prim: &Prim,
    id: ElementId,
    by_path: &BTreeMap<&str, ElementId>,
    prims: &[Prim],
) -> Result<WeldView, Refusal> {
    let damaged = || integrity("weld record is not readable");
    let token = |name| property(prim, name).and_then(text).ok_or_else(damaged);
    let spec = WeldSpec {
        weld_type: WeldType::parse(token("steel:weld:type")?).ok_or_else(damaged)?,
        size_mm: match property(prim, "steel:weld:sizeMm") {
            None => None,
            Some(value) => Some(number(value).ok_or_else(damaged)?),
        },
        groove: match property(prim, "steel:weld:penetration") {
            None => None,
            Some(_) => {
                let value = |name| property(prim, name).and_then(number).ok_or_else(damaged);
                Some(Groove {
                    gap_mm: value("steel:weld:gapMm")?,
                    root_face_mm: value("steel:weld:rootFaceMm")?,
                    angle_rad: value("steel:weld:grooveAngleRad")?,
                    radius_mm: value("steel:weld:grooveRadiusMm")?,
                    prepare: token("steel:weld:preparation")? == "auto",
                })
            }
        },
        location: WeldLocation::parse(token("steel:weld:location")?).ok_or_else(damaged)?,
        side: WeldSide::parse(token("steel:weld:side")?).ok_or_else(damaged)?,
    };
    let line = match property(prim, "steel:weld:pathSource").and_then(text) {
        None => None,
        Some(source) => Some(line_of(prim, source, prims).ok_or_else(damaged)?),
    };
    let targets = prim
        .relationships
        .iter()
        .find(|r| r.name == "bim:connects")
        .map(|r| r.targets.as_slice())
        .unwrap_or_default();
    let [main, secondary] = targets else {
        return Err(damaged());
    };
    let part = |path: &String| by_path.get(path.as_str()).copied().ok_or_else(damaged);
    Ok(WeldView {
        id,
        name: token("bim:name")?.to_owned(),
        main: part(main)?,
        secondary: part(secondary)?,
        spec,
        line,
        cut_parts: Vec::new(),
    })
}

/// The stored line of a weld and the volume of its solid; `None` for a damaged record.
fn line_of(prim: &Prim, source: &str, prims: &[Prim]) -> Option<WeldLineView> {
    let items = |name| match property(prim, name) {
        None => Some(&[][..]),
        Some(Value::Array(items)) => Some(items.as_slice()),
        Some(_) => None,
    };
    let vectors = |name| {
        items(name)?
            .iter()
            .map(numbers::<3>)
            .collect::<Option<Vec<_>>>()
    };
    let counts = items("steel:weld:pathCounts")?
        .iter()
        .map(|count| match count {
            Value::Int(n) => usize::try_from(*n).ok(),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()?;
    let runs = WeldPath::runs_of(
        &vectors("steel:weld:pathMm")?,
        &counts,
        &vectors("steel:weld:legsMm")?,
        match property(prim, "steel:weld:groovesMm") {
            None => None,
            Some(_) => Some(vectors("steel:weld:groovesMm")?),
        }
        .as_deref(),
    )?;
    let line = match (source, runs.as_slice()) {
        ("contact", _) => WeldLine::Contact,
        ("manual", [run]) => WeldLine::Manual(run.points_mm.clone()),
        _ => return None,
    };
    let symbol = WeldSymbol {
        all_around: property(prim, "steel:weld:allAround").and_then(text)? == "true",
        contour: WeldContour::parse(property(prim, "steel:weld:contour").and_then(text)?)?,
    };
    let volume_mm3 = if runs.is_empty() {
        0.0
    } else {
        let geometry_path = format!("{}/Geometry", prim.path);
        prims
            .iter()
            .find(|p| p.path == geometry_path)
            .and_then(|g| property(g, "bim:volumeMm3"))
            .and_then(number)?
    };
    Some(WeldLineView {
        length_mm: steel::engine::weld::runs_length(&runs),
        volume_mm3,
        runs,
        geometry: WeldGeometry { line, symbol },
    })
}

fn model_of(request: &OpenRequest, control: &Control) -> Result<Model, Refusal> {
    // The structural rules (A06-V01 among them) run before the welds are read, so a damaged
    // record is refused rather than reported or replayed.
    validate_layers(request.clone(), schema_identity()?, control)?;
    let mut reader = Reader::default();
    let opened = reader.open(request.clone(), control)?;
    let prims = read_prims(&reader, &opened.context, control)?;
    let by_path: BTreeMap<&str, ElementId> = prims
        .iter()
        .filter_map(|p| {
            let id = ElementId::parse(p.element_id.as_deref()?).ok()?;
            Some((p.path.as_str(), id))
        })
        .collect();
    let mut model = Model {
        parts: Parts::default(),
        welds: Vec::new(),
    };
    for prim in &prims {
        let Some(id) = by_path.get(prim.path.as_str()).copied() else {
            continue;
        };
        // Only owned 0.1.0 parametric elements are interpreted, as the structural validator does;
        // newer, foreign or other-mode content stays inert and is never decoded as a weld.
        let supported = !prim.sources.is_empty()
            && prim.sources.iter().all(|s| s.owned)
            && property(prim, "bim:schemaVersion").and_then(text) == Some("0.1.0")
            && property(prim, "bim:geometryMode").and_then(text) == Some("parametric");
        let element_kind = property(prim, "bim:elementKind")
            .and_then(text)
            .filter(|_| supported);
        let kind = match element_kind {
            Some("plate" | "beam" | "column") => PartKind::Part,
            Some("assembly") => PartKind::Assembly,
            Some("connection")
                if property(prim, "steel:connection:type").and_then(text) != Some("weld") =>
            {
                PartKind::Other
            }
            Some("connection") => {
                model.welds.push(weld_of(prim, id, &by_path, &prims)?);
                PartKind::Other
            }
            _ => PartKind::Other,
        };
        model.parts.insert(id, kind);
        // The amendment reads the membership facts of the supported elements: the kind, the
        // label, the `part-of` target and, for an assembly, the main part. The structural
        // validator has verified the records, so an unreadable one is a damaged store.
        let member = element_kind.and_then(|kind| match kind {
            "plate" => Some(MemberKind::Plate),
            "beam" => Some(MemberKind::Beam),
            "column" => Some(MemberKind::Column),
            "assembly" => Some(MemberKind::Assembly),
            _ => None,
        });
        if let Some(member) = member {
            model.parts.insert_member(id, member);
            let name = property(prim, "bim:name")
                .and_then(text)
                .ok_or_else(|| integrity("a supported element has no label"))?;
            model.parts.set_name(id, name.to_owned());
            if let Some(r) = prim.relationships.iter().find(|r| r.name == "bim:partOf") {
                match r.targets.as_slice() {
                    [] => {}
                    [target] => {
                        let parent = by_path
                            .get(target.as_str())
                            .copied()
                            .ok_or_else(|| integrity("part-of target is not an element"))?;
                        model.parts.set_parent(id, parent);
                    }
                    _ => return Err(integrity("element has more than one part-of target")),
                }
            }
            if let Some(r) = prim.relationships.iter().find(|r| r.name == "bim:mainPart") {
                match r.targets.as_slice() {
                    [] => {}
                    [target] => {
                        let part = by_path
                            .get(target.as_str())
                            .copied()
                            .ok_or_else(|| integrity("main-part target is not an element"))?;
                        model.parts.set_main_part(id, part);
                    }
                    _ => return Err(integrity("assembly has more than one main part")),
                }
            }
        }
    }
    model.welds.sort_by_key(|w| w.id);
    for prim in &prims {
        let (Some(Value::Array(owners)), Some(part)) = (
            property(prim, "steel:cut:generatedBy"),
            by_path.get(prim.path.as_str()),
        ) else {
            continue;
        };
        for owner in owners.iter().filter_map(text) {
            let weld = model.welds.iter_mut().find(|w| w.id.to_string() == owner);
            if let Some(weld) = weld.filter(|w| !w.cut_parts.contains(part)) {
                weld.cut_parts.push(*part);
            }
        }
    }
    Ok(model)
}

/// The kinds, labels and membership of every element of one head, and its welds: what a weld and
/// a bolt group are decided against. An import that stages new elements in the same revision
/// extends the result with them as it goes.
pub(crate) fn parts_and_welds_of(
    request: &OpenRequest,
    control: &Control,
) -> Result<(Parts, Vec<WeldView>), Refusal> {
    let model = model_of(request, control)?;
    Ok((model.parts, model.welds))
}

/// The weld `command` creates along `runs`, as the revision will list it. An import reads it for
/// the later welds of the same document.
pub(crate) fn staged_view(command: &CreateWeld, runs: Vec<WeldRun>) -> Result<WeldView, Refusal> {
    let line = match &command.geometry {
        Some(geometry) => Some(WeldLineView {
            geometry: geometry.clone(),
            length_mm: steel::engine::weld::runs_length(&runs),
            volume_mm3: steel::engine::weld::solid(&command.weld, &runs)?.volume_mm3(),
            runs,
        }),
        None => None,
    };
    Ok(WeldView {
        id: command.new_id,
        name: command.name.clone(),
        main: command.main_id,
        secondary: command.secondary_id,
        spec: command.weld,
        line,
        cut_parts: Vec::new(),
    })
}

/// The identity of the assembly a weld command would create, derived from its operation id: a
/// verbatim retry names the same assembly. The derivation from a present operation id never asks
/// the source, so the refusal is unreachable.
fn derived_assembly_id(op_id: OpId) -> Result<ElementId, Refusal> {
    let mut no_fresh = || -> Result<beamcraft_model::id::Uuid7, Refusal> {
        Err(Refusal {
            rule_id: None,
            code: ErrorCode::BackendUnavailable,
            message: "no identity could be generated",
        })
    };
    Ok(ElementId::from_uuid(default_command_id(
        Some(op_id),
        "assembly_id/0",
        &mut no_fresh,
    )?))
}

/// The create of an assembly of this identity and label, still without parts.
fn new_assembly(id: &ElementId, name: &str) -> Change {
    Change::Create(Element {
        id: id.to_string(),
        name: name.to_owned(),
        shape: Shape::Assembly,
        placement: LayerPlacement {
            translation_mm: [0.0; 3],
            orientation_xyzw: [0.0, 0.0, 0.0, 1.0],
        },
        material: None,
    })
}

/// The authored changes that take parts out of their assembly after a deleted weld.
fn unweld_changes(gone: &Unweld) -> Vec<Change> {
    let mut changes = Vec::new();
    let mut target = None;
    if let Some((AssemblyWork::Create { assembly_id, name }, _)) = &gone.regroup {
        changes.push(new_assembly(assembly_id, name));
        target = Some(assembly_id.to_string());
    }
    changes.extend(gone.leaving.iter().map(|part| Change::PartOf {
        id: part.to_string(),
        assembly: target.clone(),
    }));
    if let (Some(id), Some((_, main))) = (target, &gone.regroup) {
        changes.push(Change::MainPart {
            id,
            part: main.to_string(),
        });
    }
    if let Some(released) = &gone.dissolved {
        changes.extend(released.iter().map(|part| Change::PartOf {
            id: part.to_string(),
            assembly: None,
        }));
        changes.push(Change::Delete {
            id: gone.assembly.to_string(),
        });
    }
    changes
}

/// The authored changes one weld needs: its create, the mesh of its solid when it has one, and
/// the assembly step of the amendment. Shared by `create_weld` and the elements import, which
/// collects them into one revision.
///
/// The assembly step of the amendment lands in the same revision as the weld: one transaction,
/// one undo unit.
pub(crate) fn created_weld(
    command: &CreateWeld,
    assembly: &Option<AssemblyWork>,
    runs: &[WeldRun],
) -> Result<Vec<Change>, Refusal> {
    let mut changes = vec![Change::Create(Element {
        id: command.new_id.to_string(),
        name: command.name.clone(),
        shape: steel_layer::weld(layer_weld(
            [command.main_id, command.secondary_id],
            &command.weld,
            command.geometry.as_ref(),
            runs,
        )),
        placement: LayerPlacement {
            translation_mm: [0.0; 3],
            orientation_xyzw: [0.0, 0.0, 0.0, 1.0],
        },
        material: None,
    })];
    changes.extend(solid_change(&command.new_id, &command.weld, runs)?);
    match assembly {
        Some(AssemblyWork::Create { assembly_id, name }) => {
            changes.push(new_assembly(assembly_id, name));
            for part in [command.main_id, command.secondary_id] {
                changes.push(Change::PartOf {
                    id: part.to_string(),
                    assembly: Some(assembly_id.to_string()),
                });
            }
            changes.push(Change::MainPart {
                id: assembly_id.to_string(),
                part: command.main_id.to_string(),
            });
        }
        Some(AssemblyWork::Join { assembly_id }) => {
            changes.push(Change::PartOf {
                id: command.secondary_id.to_string(),
                assembly: Some(assembly_id.to_string()),
            });
        }
        None => {}
    }
    Ok(changes)
}

/// The weld `id` as the operation committed at `sequence` created it: present in that revision
/// and absent (as any element) from the revision before it. `None` when that revision did not
/// create such a weld, so the operation id belongs to another request.
fn created_by(
    store: &RevisionStore,
    sequence: u64,
    id: &ElementId,
    control: &Control,
) -> Result<Option<WeldView>, Refusal> {
    let at = store.open_at(sequence)?;
    let model = model_of(&open_base(&base_of(&at)?)?, control)?;
    let Some(weld) = model.welds.into_iter().find(|w| w.id == *id) else {
        return Ok(None);
    };
    if sequence > 1 {
        let before = store.open_at(sequence - 1)?;
        if model_of(&open_base(&base_of(&before)?)?, control)?
            .parts
            .kind(id)
            .is_some()
        {
            return Ok(None);
        }
    }
    Ok(Some(weld))
}

/// Whether the pinned model holds a weld of this identity (for `delete-element`).
pub(crate) fn is_weld(
    request: &OpenRequest,
    id: &ElementId,
    control: &Control,
) -> Result<bool, Refusal> {
    Ok(model_of(request, control)?
        .welds
        .iter()
        .any(|w| w.id == *id))
}

/// The quantity record of a weld solid (A15): the analytic volume with its shape signature; a
/// weld has no material, so its mass is unknown and that absence is part of the mass inputs.
fn weld_record(solid: &steel::engine::weld::WeldSolid) -> Result<QuantityRecord, Refusal> {
    let damaged = || integrity("the weld solid signature could not be extended");
    let shape = solid.shape_signature();
    let mass = |tag: &[u8]| {
        let mut bytes = tag.to_vec();
        bytes.extend_from_slice(shape.as_bytes());
        Sha256::digest(&bytes).map_err(|_| damaged())
    };
    let volume = solid.volume_mm3();
    Ok(QuantityRecord {
        volume_mm3: volume,
        volume_gross_mm3: volume,
        removed_volume_mm3: 0.0,
        volume_status: "current",
        mass_kg: None,
        mass_gross_kg: None,
        mass_status: "unknown",
        shape_signature: shape,
        gross_signature: shape,
        mass_signature: mass(b"BeamCraft/A15/WeldMass/v1\0")?,
        mass_gross_signature: mass(b"BeamCraft/A15/WeldMass/v1\0")?,
        algorithm: "weld-prism-v2".into(),
        section_area_mm2: None,
        area_source: None,
    })
}

/// The welds of the verified head, with what an open batch has drafted over it (empty for a store
/// without a revision).
pub fn welds(store: &RevisionStore) -> Result<Vec<WeldView>, Refusal> {
    let revision = match store.open() {
        Ok(revision) => revision,
        Err(RevisionError::NoRevision) => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    if session::draft::is_open() {
        let base = crate::assembly::drafted_base(store, &revision)?;
        return Ok(model_of(&open_base(&base)?, &control())?.welds);
    }
    welds_revision(&revision)
}

/// The welds of one already verified revision, without reopening the head.
pub fn welds_revision(
    revision: &beamcraft_host::revision::Revision,
) -> Result<Vec<WeldView>, Refusal> {
    Ok(model_of(&open_base(&base_of(revision)?)?, &control())?.welds)
}

/// The welds of the head an open request pins, draft included.
pub(crate) fn welds_of(request: &OpenRequest, control: &Control) -> Result<Vec<WeldView>, Refusal> {
    Ok(model_of(request, control)?.welds)
}

/// The weld `id` before and after the operation committed at `sequence`; `None` when the weld is
/// not in both revisions, so the operation did not edit it.
fn edited_by(
    store: &RevisionStore,
    sequence: u64,
    id: &ElementId,
    control: &Control,
) -> Result<Option<(WeldView, WeldView)>, Refusal> {
    let Some(before) = sequence.checked_sub(1).filter(|s| *s > 0) else {
        return Ok(None);
    };
    let weld_at = |sequence| -> Result<Option<WeldView>, Refusal> {
        let at = store.open_at(sequence)?;
        let model = model_of(&open_base(&base_of(&at)?)?, control)?;
        Ok(model.welds.into_iter().find(|w| w.id == *id))
    };
    Ok(weld_at(before)?.zip(weld_at(sequence)?))
}

/// The world bodies of parts without the grooves of welds: a joint is found, and the thickness to
/// weld through measured, on the parts as they are before they are welded.
pub(crate) struct PartBodies {
    bodies: BTreeMap<ElementId, PartBody>,
}

impl PartBodies {
    /// The bodies of `ids`. A part without a usable stored mesh is left out.
    fn of_head(
        request: &OpenRequest,
        control: &Control,
        ids: &[ElementId],
    ) -> Result<Self, Refusal> {
        let mut reader = Reader::default();
        let opened = reader.open(request.clone(), control)?;
        Self::of_decoded(&crate::plate::decode(&reader, &opened, control)?, ids)
    }

    /// The same bodies from a head that is decoded already.
    pub(crate) fn of_decoded(decoded: &Decoded, ids: &[ElementId]) -> Result<Self, Refusal> {
        let profiles = crate::definition::profile_lookup(&decoded.definitions);
        let mut bodies = BTreeMap::new();
        let mut keep = |id, body: Option<PartBody>| {
            if let Some(body) = body {
                bodies.insert(id, body);
            }
        };
        for (plate, mesh) in decoded.plates.iter().filter(|(p, _)| ids.contains(&p.id)) {
            let body = match without_grooves(&plate.cuts) {
                Some(cuts) => {
                    let mut plate = plate.clone();
                    plate.cuts = cuts;
                    let body = steel::engine::command::evaluate_plate(&plate)?;
                    world_body(&kernel_mesh(&body.solid)?, &plate.placement)
                }
                None => mesh.as_ref().and_then(|m| world_body(m, &plate.placement)),
            };
            keep(plate.id, body);
        }
        for (member, mesh) in decoded.members.iter().filter(|(m, _)| ids.contains(&m.id)) {
            let body = match without_grooves(&member.cuts) {
                Some(cuts) => {
                    let mut member = member.clone();
                    member.cuts = cuts;
                    let profile = profiles(&member.profile)?;
                    let body = steel::engine::member::evaluate_member(&member, profile)?;
                    world_body(&kernel_mesh(&body.solid)?, &member.placement)
                }
                None => mesh.as_ref().and_then(|m| world_body(m, &member.placement)),
            };
            keep(member.id, body);
        }
        for (plate, mesh) in decoded.lofted.iter().filter(|(p, _)| ids.contains(&p.id)) {
            keep(
                plate.id,
                mesh.as_ref().and_then(|m| world_body(m, &plate.placement)),
            );
        }
        Ok(Self { bodies })
    }

    /// Takes the body of an edited part in place of the committed one, rounded as a stored mesh
    /// is, so the same part gives the same line before and after it is committed.
    pub(crate) fn replace(&mut self, record: &PartRecord) -> Result<(), Refusal> {
        let stock = match without_grooves(record.cuts()) {
            Some(cuts) => Some(record.with_cuts(cuts, no_material)?),
            None => None,
        };
        let solid = stock.as_ref().unwrap_or(record).solid();
        match world_body(&kernel_mesh(solid)?, &record.placement()) {
            Some(body) => self.bodies.insert(record.id(), body),
            None => self.bodies.remove(&record.id()),
        };
        Ok(())
    }

    /// The line of a weld between two of the parts.
    pub(crate) fn line(
        &self,
        main: ElementId,
        secondary: ElementId,
        spec: &WeldSpec,
        geometry: &WeldGeometry,
    ) -> Result<JointLine, Refusal> {
        let body = |id: ElementId| {
            self.bodies.get(&id).ok_or_else(|| {
                Refusal::new(
                    ErrorCode::UnsupportedGeometry,
                    "a welded part has no body to find the weld line on",
                )
            })
        };
        Ok(joint_line(body(main)?, body(secondary)?, spec, geometry)?)
    }
}

/// The cuts of a part without the grooves of welds; `None` when it has none of those.
pub(crate) fn without_grooves(cuts: &[CutRecord]) -> Option<Vec<CutRecord>> {
    cuts.iter().any(is_owned).then(|| {
        let kept = cuts.iter().filter(|cut| !is_owned(cut));
        kept.cloned().collect()
    })
}

/// The mass of a body that only stands in for a part does not matter.
#[expect(clippy::unnecessary_wraps, reason = "the shape of a material lookup")]
fn no_material(_: &ContentDigest) -> Result<MaterialInfo, CommandError> {
    Ok(MaterialInfo {
        density_kg_m3: None,
    })
}

/// A weld whose grooves in its parts are cut again.
pub(crate) struct Regroove<'a> {
    /// The weld.
    pub(crate) id: ElementId,
    /// Its main and secondary part.
    pub(crate) parts: [ElementId; 2],
    /// Its properties and its line as they are now; no runs when the weld is gone.
    pub(crate) spec: &'a WeldSpec,
    /// The line.
    pub(crate) runs: &'a [WeldRun],
}

/// What cutting the grooves again changed.
pub(crate) struct Grooved {
    /// The cut records and the bodies of the changed parts.
    pub(crate) changes: Vec<Change>,
    /// What those changes write.
    pub(crate) footprint: Footprint,
    /// The changed parts as they are now.
    pub(crate) parts: Vec<PartRecord>,
}

/// Cuts the grooves of these welds in their parts, in place of the ones they had (A15).
///
/// `edited` are the parts the same command has changed already, and `written` is the one whose
/// cut records it writes itself from [`Grooved::parts`]. A groove that is where it was
/// keeps its records. A part that cannot take the cut stays whole and the weld is made anyway:
/// a long curved line, a lofted plate, a part that shares its definition with other instances, or
/// an edge the kernel refuses to cut. [`WeldView::uncut`] tells of it.
pub(crate) fn regroove(
    base_request: &OpenRequest,
    control: &Control,
    op_id: OpId,
    welds: &[Regroove<'_>],
    edited: &[PartRecord],
    written: Option<ElementId>,
) -> Result<Grooved, Refusal> {
    let mut out = Grooved {
        changes: Vec::new(),
        footprint: Footprint::from_entries(&[], &[])?,
        parts: Vec::new(),
    };
    if !welds.iter().any(|weld| weld.spec.groove.is_some()) {
        return Ok(out);
    }
    let ids: BTreeSet<ElementId> = welds.iter().flat_map(|weld| weld.parts).collect();
    let mut reader = Reader::default();
    let opened = reader.open(base_request.clone(), control)?;
    let decoded = crate::plate::decode(&reader, &opened, control)?;
    let (plates, members) = crate::plate::evaluate_decoded(&decoded)?;
    let materials = crate::definition::material_lookup(&decoded.definitions);
    let ids: Vec<ElementId> = ids.into_iter().collect();
    let mut stock = PartBodies::of_head(base_request, control, &ids)?;
    for part in edited.iter().filter(|part| ids.contains(&part.id())) {
        stock.replace(part)?;
    }
    let head = |id: ElementId| PartRecord::find(&plates, &members, id);
    let current = |id: ElementId| {
        let edited = edited.iter().find(|part| part.id() == id);
        edited.cloned().or_else(|| head(id))
    };
    let placement = |id: ElementId| {
        let known = current(id).map(|part| part.placement());
        known.unwrap_or(Placement::IDENTITY)
    };
    // The cuts of every weld in both its parts, full and with a hair of metal left at the root.
    let mut wanted = Vec::with_capacity(welds.len());
    for weld in welds {
        let [main, secondary] = weld.parts;
        let frames = [placement(main), placement(secondary)];
        let [on_main, on_secondary] = &frames;
        let bodies = [
            (stock.bodies.get(&main), on_main),
            (stock.bodies.get(&secondary), on_secondary),
        ];
        wanted.push([0.0, ROOT_LAND_MM].map(|land| {
            groove_cuts(weld.id, weld.spec, weld.runs, bodies, land).unwrap_or_default()
        }));
    }
    let mut serial = 0;
    for id in ids {
        let Some(part) = current(id) else { continue };
        let before = head(id);
        let old = before.as_ref().map_or(&[][..], PartRecord::cuts);
        let shared = decoded.instances.group_size(id)? > 1;
        let of = |cut: &CutRecord| cut.edge.as_ref().and_then(|edge| edge.owner);
        let ours = |cut: &CutRecord| of(cut).is_some_and(|o| welds.iter().any(|w| w.id == o));
        let mut next: Option<PartRecord> = None;
        let mut cuts: Vec<CutRecord> = part.cuts().iter().filter(|c| !ours(c)).cloned().collect();
        let history = decoded.cut_history.get(&id);
        let mut ordinal = history.map_or(0, |h| h.next_ordinal);
        for (weld, wanted) in welds.iter().zip(&wanted) {
            let Some(side) = weld.parts.iter().position(|part| *part == id) else {
                continue;
            };
            let kept: Vec<CutRecord> = old
                .iter()
                .filter(|cut| of(cut) == Some(weld.id))
                .cloned()
                .collect();
            for wanted in wanted {
                let Some(wanted) = wanted.get(side).filter(|w| !w.is_empty() && !shared) else {
                    break;
                };
                let same = kept.len() == wanted.len()
                    && kept.iter().zip(wanted).all(|(cut, (point, normal, edge))| {
                        cut.point_mm == *point
                            && cut.normal == *normal
                            && cut.edge.as_ref() == Some(edge)
                    });
                let from = ordinal;
                let mut tried = cuts.clone();
                if same {
                    tried.extend(kept.iter().cloned());
                    tried.sort_by_key(|cut| cut.ordinal);
                } else {
                    for (point_mm, normal, edge) in wanted {
                        tried.push(CutRecord {
                            operation_id: steel::model::command::derived_op_id(
                                op_id,
                                GROOVE_SERIALS + serial,
                            )
                            .map_err(|_| integrity("the groove identity is not a UUIDv7"))?,
                            ordinal,
                            point_mm: *point_mm,
                            normal: *normal,
                            keep: KeepSide::Negative,
                            edge: Some(edge.clone()),
                        });
                        serial += 1;
                        ordinal = ordinal.saturating_add(1);
                    }
                }
                if ordinal <= MAX_CUT_ORDINALS
                    && let Ok(cut) = part.with_cuts(tried.clone(), &materials)
                {
                    cuts = tried;
                    next = Some(cut);
                    break;
                }
                ordinal = from;
            }
        }
        let next = match next {
            _ if cuts == part.cuts() => part.clone(),
            Some(next) => next,
            None => part.with_cuts(cuts, &materials)?,
        };
        if next.cuts() == old && next == part {
            continue;
        }
        if next.cuts() != old && written != Some(id) {
            out.changes
                .push(steel_layer::cuts(id.to_string(), next.cuts().to_vec()));
        }
        out.changes.push(crate::plate::part_mesh_change(&next)?);
        out.footprint = out
            .footprint
            .union(Footprint::for_update(id, false, false, true, false, None)?)?;
        out.parts.push(next);
    }
    Ok(out)
}

fn world_body(mesh: &DerivedMesh, placement: &Placement) -> Option<PartBody> {
    let mesh = published_mesh(mesh)?;
    PartBody::placed(&mesh.points, &mesh.triangles, placement)
}

/// The layer record of a weld.
fn layer_weld(
    connects: [ElementId; 2],
    spec: &WeldSpec,
    geometry: Option<&WeldGeometry>,
    runs: &[WeldRun],
) -> Weld {
    Weld {
        connects: connects.map(|id| id.to_string()),
        weld_type: spec.weld_type.as_token().into(),
        size_mm: spec.size_mm,
        groove: spec.groove.map(|g| GrooveRecord {
            gap_mm: g.gap_mm,
            root_face_mm: g.root_face_mm,
            angle_rad: g.angle_rad,
            radius_mm: g.radius_mm,
            prepare: g.prepare,
        }),
        location: spec.location.as_token().into(),
        side: spec.side.as_token().into(),
        geometry: geometry.map(|g| WeldPath {
            source: g.line.as_token().into(),
            runs: runs.to_vec(),
            all_around: g.symbol.all_around,
            contour: g.symbol.contour.as_token().into(),
        }),
    }
}

/// The mesh change of the solid along the runs; `None` without runs.
fn solid_change(
    id: &ElementId,
    spec: &WeldSpec,
    runs: &[WeldRun],
) -> Result<Option<Change>, Refusal> {
    if runs.is_empty() {
        return Ok(None);
    }
    let solid = steel::engine::weld::solid(spec, runs)?;
    plain_mesh_change(id, solid.mesh(), &weld_record(&solid)?).map(Some)
}

/// The changes that give an existing weld these properties, this line and the solid of it.
fn replace_changes(
    weld: &WeldView,
    spec: &WeldSpec,
    geometry: Option<&WeldGeometry>,
    runs: &[WeldRun],
) -> Result<Vec<Change>, Refusal> {
    let record = layer_weld([weld.main, weld.secondary], spec, geometry, runs);
    let mut changes = vec![steel_layer::replace_weld(weld.id.to_string(), record)];
    changes.extend(solid_change(&weld.id, spec, runs)?);
    Ok(changes)
}

/// The welds over edited parts, derived again in the transaction of the edit (A15).
///
/// `edited` are the parts after the edit; `moved` names the one whose placement changed, with
/// its placement before and after. A line from the contact follows the parts as they are now: a
/// weld whose parts no longer meet keeps its link and loses its line and solid, and the edit
/// goes on. A line given by points travels rigidly with its main part and stays where it is when
/// only the other part changes; a mirror is not rigid, so mirroring the main part of such a weld
/// is refused.
pub(crate) fn follow_edited_parts(
    base_request: &OpenRequest,
    control: &Control,
    edited: &[&PartRecord],
    moved: ElementId,
    [old, new]: [&Placement; 2],
    mirrored: bool,
    op_id: OpId,
) -> Result<Grooved, Refusal> {
    use steel::engine::transform::{placement_to_local, placement_to_world};
    let touches = |id: ElementId| edited.iter().any(|part| part.id() == id);
    let welds: Vec<WeldView> = model_of(base_request, control)?
        .welds
        .into_iter()
        .filter(|w| w.line.is_some() && (touches(w.main) || touches(w.secondary)))
        .collect();
    let mut changes = Vec::new();
    let mut footprint = Footprint::from_entries(&[], &[])?;
    let mut bodies = None;
    let mut placed: Vec<Vec<WeldRun>> = Vec::with_capacity(welds.len());
    for weld in &welds {
        let Some(line) = &weld.line else { continue };
        let runs = match &line.geometry.line {
            WeldLine::Manual(_) => {
                if weld.main != moved || (old == new && !mirrored) {
                    placed.push(line.runs.clone());
                    continue;
                }
                if mirrored {
                    return Err(CommandError::new(
                        ErrorCode::DependencyConflict,
                        "target_id",
                        "the part carries a weld whose line was given by points; a mirror cannot \
                         carry it, so give that weld its contact line or delete it first",
                    )
                    .into());
                }
                let carry = |p: [f64; 3]| placement_to_world(new, placement_to_local(old, p));
                let [ox, oy, oz] = carry([0.0; 3]);
                let turn = |v: [f64; 3]| {
                    let [x, y, z] = carry(v);
                    [x - ox, y - oy, z - oz]
                };
                line.runs
                    .iter()
                    .map(|run| WeldRun {
                        points_mm: run.points_mm.iter().copied().map(carry).collect(),
                        legs: run.legs.iter().map(|pair| pair.map(turn)).collect(),
                        grooves: run.grooves.clone(),
                    })
                    .collect()
            }
            WeldLine::Contact => {
                let bodies = match &mut bodies {
                    Some(bodies) => bodies,
                    None => {
                        let parts: Vec<ElementId> =
                            welds.iter().flat_map(|w| [w.main, w.secondary]).collect();
                        let mut found = PartBodies::of_head(base_request, control, &parts)?;
                        for part in edited {
                            found.replace(part)?;
                        }
                        bodies.insert(found)
                    }
                };
                bodies
                    .line(weld.main, weld.secondary, &weld.spec, &line.geometry)?
                    .followed()
            }
        };
        footprint = footprint.union(Footprint::for_weld_line(&[weld.main, weld.secondary])?)?;
        if runs == line.runs {
            placed.push(runs);
            continue;
        }
        footprint = footprint.union(Footprint::for_weld_edit(weld.id, true, false)?)?;
        changes.extend(replace_changes(
            weld,
            &weld.spec,
            Some(&line.geometry),
            &runs,
        )?);
        placed.push(runs);
    }
    let grooves: Vec<Regroove<'_>> = welds
        .iter()
        .zip(&placed)
        .map(|(weld, runs)| Regroove {
            id: weld.id,
            parts: [weld.main, weld.secondary],
            spec: &weld.spec,
            runs,
        })
        .collect();
    let edited: Vec<PartRecord> = edited.iter().map(|part| (*part).clone()).collect();
    let grooved = regroove(
        base_request,
        control,
        op_id,
        &grooves,
        &edited,
        mirrored.then_some(moved),
    )?;
    changes.extend(grooved.changes);
    Ok(Grooved {
        changes,
        footprint: footprint.union(grooved.footprint)?,
        parts: grooved.parts,
    })
}

/// The parts of a weld that goes away, with the edges it had cut whole again.
pub(crate) fn without_weld(
    base_request: &OpenRequest,
    control: &Control,
    op_id: OpId,
    id: ElementId,
) -> Result<Grooved, Refusal> {
    let model = model_of(base_request, control)?;
    let gone: Vec<Regroove<'_>> = model
        .welds
        .iter()
        .filter(|weld| weld.id == id)
        .map(|weld| Regroove {
            id,
            parts: [weld.main, weld.secondary],
            spec: &weld.spec,
            runs: &[],
        })
        .collect();
    let mut grooved = regroove(base_request, control, op_id, &gone, &[], None)?;
    let workshop = |weld: &&WeldView| weld.spec.location == WeldLocation::Workshop;
    if let Some(weld) = model.welds.iter().filter(workshop).find(|w| w.id == id) {
        let others: Vec<_> = model
            .welds
            .iter()
            .filter(workshop)
            .filter(|w| w.id != id)
            .map(|w| (w.main, w.secondary))
            .collect();
        let new_assembly = derived_assembly_id(op_id)?;
        if let Some(left) = model
            .parts
            .unweld(weld.main, weld.secondary, &others, new_assembly)?
        {
            grooved.changes.extend(unweld_changes(&left));
            grooved.footprint = grooved.footprint.union(left.footprint)?;
        }
    }
    Ok(grooved)
}

/// The deletion of every workshop weld between two parts that come `apart`, with the edges those
/// welds had cut whole again.
pub(crate) fn without_welds_between(
    base_request: &OpenRequest,
    control: &Control,
    op_id: OpId,
    apart: &dyn Fn(ElementId, ElementId) -> bool,
) -> Result<Grooved, Refusal> {
    let model = model_of(base_request, control)?;
    let gone: Vec<Regroove<'_>> = model
        .welds
        .iter()
        .filter(|weld| weld.spec.location == WeldLocation::Workshop)
        .filter(|weld| apart(weld.main, weld.secondary))
        .map(|weld| Regroove {
            id: weld.id,
            parts: [weld.main, weld.secondary],
            spec: &weld.spec,
            runs: &[],
        })
        .collect();
    let mut out = regroove(base_request, control, op_id, &gone, &[], None)?;
    for weld in &gone {
        out.changes.push(Change::Delete {
            id: weld.id.to_string(),
        });
        out.footprint = out.footprint.union(Footprint::for_delete(weld.id)?)?;
    }
    Ok(out)
}

/// Adds the solids of the committed welds to the scene of a decoded head.
pub(crate) fn attach_weld_scene(decoded: &mut Decoded, views: &[WeldView]) -> Result<(), Refusal> {
    for view in views {
        let Some(line) = view.line.as_ref().filter(|line| !line.runs.is_empty()) else {
            continue;
        };
        let element = steel::engine::weld::scene_element(view.id, &view.spec, &line.runs)?;
        decoded.connection_scene.push(element);
    }
    Ok(())
}

/// Refuses a line that lies on another fillet, or for a groove weld on another groove weld, between the same two parts.
///
/// `edited` is the weld an edit replaces. A weld it already lies on does not hold the edit back,
/// so a model that has such a pair can still be put right.
pub(crate) fn refuse_overlap(
    welds: &[WeldView],
    parts: [ElementId; 2],
    weld_type: WeldType,
    runs: &[WeldRun],
    edited: Option<&WeldView>,
) -> Result<(), Refusal> {
    let [main, secondary] = parts;
    let runs_of = |weld: &WeldView| weld.line.as_ref().map_or(Vec::new(), |l| l.runs.clone());
    let overlaps = welds
        .iter()
        .filter(|w| edited.is_none_or(|edited| edited.id != w.id))
        .filter(|w| w.spec.weld_type.is_groove() == weld_type.is_groove())
        .filter(|w| [w.main, w.secondary] == parts || [w.main, w.secondary] == [secondary, main])
        .any(|w| {
            let there = runs_of(w);
            let already = edited.is_some_and(|edited| {
                edited.spec.weld_type.is_groove() == weld_type.is_groove()
                    && welds_overlap(weld_type, &runs_of(edited), &there)
            });
            !already && welds_overlap(weld_type, runs, &there)
        });
    if overlaps {
        return Err(CommandError::new(
            ErrorCode::DependencyConflict,
            "path_mm",
            "these parts are already welded along this line; select that weld to change it",
        )
        .into());
    }
    Ok(())
}

/// Creates one weld between two existing parts and publishes the next revision, or replays the
/// operation.
///
/// Steps, each failing closed: open and verify the head; decide replay from the host ledger and
/// the head state; decide the identity and the parts' kinds with the engine; author with U02;
/// check the layer engine's writes against the declared footprint; commit through U06/U07 with
/// the strict verifier.
pub fn create_weld(
    store: &RevisionStore,
    context: &WeldContext,
    command: &CreateWeld,
    hook: &mut dyn CommitHook,
) -> Result<WeldChange, Refusal> {
    command.validate_arguments()?;
    let control = control();
    let (head, base) = load_base(store, &context.project, &context.workspace)?;
    let before: BTreeMap<String, _> = base
        .assets
        .iter()
        .map(|a| (a.name.clone(), a.digest))
        .collect();
    let base_request = open_base(&base)?;
    let model = model_of(&base_request, &control)?;
    let op_host = host_uuid(&context.op_id.to_string())?;
    // The ledger proves that the operation committed; what it committed is read from its own
    // revision, never from the head, so another weld that happens to match is not a replay.
    let (prior, recorded) = prior_op_with(store, &op_host, || {
        digest_of(b"the accepted request is decided from the operation's revision")
    })?;
    let accepted = match (&prior, &recorded) {
        (PriorOp::Accepted { .. }, Some((_, sequence, _))) => {
            created_by(store, *sequence, &command.new_id, &control)?
        }
        _ => None,
    };
    let same = accepted.as_ref().is_some_and(|w| {
        w.name == command.name
            && w.main == command.main_id
            && w.secondary == command.secondary_id
            && w.spec == command.weld
            && w.geometry() == command.geometry
    });
    match prior {
        PriorOp::Accepted { .. } if same => {
            return Ok(WeldChange {
                replayed: true,
                revision: replay_summary(&head, recorded)?,
                footprint: None,
                changed_layers: Vec::new(),
                assembly: None,
                welds: model.welds,
            });
        }
        PriorOp::Accepted { .. } => {
            return Err(CommandError::new(
                ErrorCode::OpIdReuse,
                "op_id",
                "operation id was accepted with different content",
            )
            .into());
        }
        PriorOp::Unseen => {}
    }
    let assembly_id = derived_assembly_id(context.op_id)?;
    let WeldPlan {
        footprint,
        assembly,
    } = model.parts.plan(command, assembly_id)?;
    // The optional A15 line and solid: decided by the engine from the parts as they are, so a
    // joint without a usable line refuses the command before anything is written.
    let runs = match &command.geometry {
        Some(geometry) => {
            let parts = [command.main_id, command.secondary_id];
            PartBodies::of_head(&base_request, &control, &parts)?
                .line(
                    command.main_id,
                    command.secondary_id,
                    &command.weld,
                    geometry,
                )?
                .required(command.weld.weld_type)?
        }
        None => Vec::new(),
    };
    refuse_overlap(
        &model.welds,
        [command.main_id, command.secondary_id],
        command.weld.weld_type,
        &runs,
        None,
    )?;
    let schema = schema_identity()?;
    let (mut author, opened) =
        crate::scope::open_author(store, base_request.clone(), false, schema, &control)?;
    let mut changes = created_weld(command, &assembly, &runs)?;
    let groove = Regroove {
        id: command.new_id,
        parts: [command.main_id, command.secondary_id],
        spec: &command.weld,
        runs: &runs,
    };
    let grooved = regroove(&base_request, &control, context.op_id, &[groove], &[], None)?;
    changes.extend(grooved.changes);
    let footprint = footprint.union(grooved.footprint)?;
    let prepared = author.prepare(
        Prepare {
            context: opened.context.clone(),
            op_id: context.op_id.to_string(),
            actor: context.actor.to_string(),
            schema,
            resources: Vec::new(),
            changes,
        },
        &control,
    )?;
    check_footprint(&prepared, &footprint)?;
    let changed_layers = changed_layers(&prepared, &before);
    let committed = publish_revision(
        store,
        &PublishRequest {
            footprint: &footprint,
            fingerprint: command.content_fingerprint()?,
            prepared: &prepared,
            schema,
            project: &base.project,
            workspace: &base.workspace,
            revision_id: &context.revision_id,
            op: op_host,
            base_generation: base.generation,
            expected: &base.expected,
        },
        hook,
    )?;
    if committed.outcome == CommitOutcome::Replayed {
        return Err(integrity("an unseen operation was reported as replayed"));
    }
    Ok(WeldChange {
        replayed: false,
        revision: summarize(&committed.info),
        footprint: Some(footprint),
        changed_layers,
        assembly,
        welds: welds(store)?,
    })
}

/// Edits one weld and publishes the next revision as one undo unit, or replays the operation.
///
/// The parts of the weld and any assembly stay as they are. Unless only the label changes, the
/// line and the solid are derived again from the parts, and a joint that gives no line for the
/// edited weld refuses the edit with nothing written.
pub fn update_weld(
    store: &RevisionStore,
    context: &WeldContext,
    command: &UpdateWeld,
    hook: &mut dyn CommitHook,
) -> Result<WeldChange, Refusal> {
    command.validate_arguments()?;
    let control = control();
    let (head, base) = load_base(store, &context.project, &context.workspace)?;
    let before: BTreeMap<String, _> = base
        .assets
        .iter()
        .map(|a| (a.name.clone(), a.digest))
        .collect();
    let base_request = open_base(&base)?;
    let model = model_of(&base_request, &control)?;
    let weld = model
        .welds
        .iter()
        .find(|w| w.id == command.target_id)
        .ok_or_else(|| {
            CommandError::new(
                ErrorCode::NotFound,
                "target_id",
                "no weld of this identity is in the head revision",
            )
        })?;
    let op_host = host_uuid(&context.op_id.to_string())?;
    let (prior, recorded) = prior_op_with(store, &op_host, || {
        digest_of(b"the accepted request is decided from the operation's revision")
    })?;
    if let PriorOp::Accepted { .. } = prior {
        let edited = match &recorded {
            Some((_, sequence, _)) => edited_by(store, *sequence, &command.target_id, &control)?,
            None => None,
        };
        let same = edited.is_some_and(|(old, new)| {
            command
                .apply(&old.spec, old.geometry().as_ref())
                .is_ok_and(|(spec, geometry)| spec == new.spec && geometry == new.geometry())
                && command.name.as_ref().unwrap_or(&old.name) == &new.name
        });
        if !same {
            return Err(CommandError::new(
                ErrorCode::OpIdReuse,
                "op_id",
                "operation id was accepted with different content",
            )
            .into());
        }
        return Ok(WeldChange {
            replayed: true,
            revision: replay_summary(&head, recorded)?,
            footprint: None,
            changed_layers: Vec::new(),
            assembly: None,
            welds: model.welds,
        });
    }
    let (spec, geometry) = command.apply(&weld.spec, weld.geometry().as_ref())?;
    let renamed = command.name.as_ref().is_some_and(|name| *name != weld.name);
    // A patch of the label alone reads neither part, so it also renames a weld whose parts came
    // apart.
    let label_only = *command
        == UpdateWeld {
            name: command.name.clone(),
            ..UpdateWeld::new(command.target_id)
        };
    let old_runs = weld.line.as_ref().map_or(&[][..], |line| &line.runs);
    let runs = match &geometry {
        Some(geometry) if !label_only => {
            PartBodies::of_head(&base_request, &control, &[weld.main, weld.secondary])?
                .line(weld.main, weld.secondary, &spec, geometry)?
                .required(spec.weld_type)?
        }
        Some(_) => old_runs.to_vec(),
        None => Vec::new(),
    };
    let properties = spec != weld.spec || geometry != weld.geometry() || runs != old_runs;
    if !properties && !renamed {
        return Err(CommandError::new(
            ErrorCode::InvalidArgument,
            "changes",
            "the patch changes nothing",
        )
        .into());
    }
    refuse_overlap(
        &model.welds,
        [weld.main, weld.secondary],
        spec.weld_type,
        &runs,
        Some(weld),
    )?;
    let mut footprint = Footprint::for_weld_edit(weld.id, properties, renamed)?;
    let mut changes = Vec::new();
    if properties {
        changes.extend(replace_changes(weld, &spec, geometry.as_ref(), &runs)?);
        if geometry.is_some() {
            footprint = footprint.union(Footprint::for_weld_line(&[weld.main, weld.secondary])?)?;
        }
    }
    if properties {
        // A weld that was a groove and is a fillet now gives its parts their edges back.
        let grooved_spec = if spec.groove.is_some() {
            &spec
        } else {
            &weld.spec
        };
        let groove = Regroove {
            id: weld.id,
            parts: [weld.main, weld.secondary],
            spec: grooved_spec,
            runs: if spec.groove.is_some() { &runs } else { &[] },
        };
        let grooved = regroove(&base_request, &control, context.op_id, &[groove], &[], None)?;
        changes.extend(grooved.changes);
        footprint = footprint.union(grooved.footprint)?;
    }
    if let Some(name) = command.name.as_ref().filter(|_| renamed) {
        changes.push(Change::Label {
            id: weld.id.to_string(),
            name: name.clone(),
        });
    }
    let schema = schema_identity()?;
    let (mut author, opened) =
        crate::scope::open_author(store, base_request, false, schema, &control)?;
    let prepared = author.prepare(
        Prepare {
            context: opened.context.clone(),
            op_id: context.op_id.to_string(),
            actor: context.actor.to_string(),
            schema,
            resources: Vec::new(),
            changes,
        },
        &control,
    )?;
    check_footprint(&prepared, &footprint)?;
    let changed_layers = changed_layers(&prepared, &before);
    let committed = publish_revision(
        store,
        &PublishRequest {
            footprint: &footprint,
            fingerprint: command.content_fingerprint()?,
            prepared: &prepared,
            schema,
            project: &base.project,
            workspace: &base.workspace,
            revision_id: &context.revision_id,
            op: op_host,
            base_generation: base.generation,
            expected: &base.expected,
        },
        hook,
    )?;
    if committed.outcome == CommitOutcome::Replayed {
        return Err(integrity("an unseen operation was reported as replayed"));
    }
    Ok(WeldChange {
        replayed: false,
        revision: summarize(&committed.info),
        footprint: Some(footprint),
        changed_layers,
        assembly: None,
        welds: welds(store)?,
    })
}

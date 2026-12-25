// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! A06 adapter: `CreateWeld`, committed as the next revision, plus a read of the welds of the
//! head.
//!
//! A weld is an element of kind `connection` with its own UUIDv7, label and identity placement,
//! explicitly authored weld properties (type, size, workshop or site, side) and one
//! `bim:connects` record naming the main part, then the part welded to it. It has no material and
//! no derived body: no solid weld geometry is promised. The record lives with the weld; the
//! engine ([`steel::engine::weld`]) decides the identity, the parts' kinds and the assembly step
//! of the weld assembly amendment from the head model; the layer engine re-checks the same rules
//! on the candidate and the strict verifier on the committed bytes.
//!
//! Under the amendment a workshop weld (`assemble = auto`, the default) also joins its two parts
//! into one assembly in the same revision: one transaction and one undo unit for the weld and
//! the assembly work. Deleting the weld later keeps the assembly.
//!
//! Replay of an `op_id` is decided from the revision the host ledger recorded for it: the
//! operation is a replay only when that revision created exactly this weld (present there, absent
//! from the revision before), whatever the head holds now. No command renames, edits or
//! moves a weld yet; its placement is the identity. Deleting a welded part is `DEPENDENCY_CONFLICT` while the weld connects it (no cascade); deleting the weld
//! is `delete-element`. Copying a weld is refused (`DV-REL-011`).

use crate::assembly::read_prims;
use crate::plate::{
    check_footprint, number, numbers, plain_mesh_change, prior_op_with, property, replay_summary,
    text,
};
use crate::publication::{PublishRequest, changed_layers, publish_revision};
use beamcraft_engine::assembly::PartKind as MemberKind;
use beamcraft_engine::footprint::Footprint;
use beamcraft_host::revision::{CommitHook, CommitOutcome, RevisionError, RevisionStore};
use beamcraft_layer_engine::authored::{
    Change, Element, Placement as LayerPlacement, Prepare, Shape, schema_identity, validate_layers,
};
use beamcraft_layer_engine::{Control, OpenRequest, Prim, Reader, Value};
use beamcraft_model::command::CommandError;
use beamcraft_model::digest::Sha256;
use beamcraft_model::error::ErrorCode;
use beamcraft_model::id::ElementId;
use session::Refusal;
use session::pipeline::{
    RevisionSummary, base_of, control, default_command_id, digest_of, host_uuid, integrity,
    load_base, open_base, summarize,
};
use std::collections::BTreeMap;
use steel::engine::quantity::QuantityRecord;
use steel::engine::transaction::PriorOp;
use steel::engine::weld::{AssemblyWork, PartKind, Parts, WeldPlan, WeldSolid};
use steel::layer as steel_layer;
use steel::layer::{Weld, WeldPath};
use steel::model::command::{
    CreateWeld, WeldContour, WeldGeometry, WeldLocation, WeldSide, WeldSpec, WeldSymbol, WeldType,
};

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
    /// The authored geometry and the stored solid facts (A15); `None` for an A06 weld without
    /// a path.
    pub solid: Option<WeldSolidView>,
}

/// The path, symbol data and stored volume of one geometric weld (A15).
#[derive(Debug, Clone, PartialEq)]
pub struct WeldSolidView {
    /// The authored path and symbol data.
    pub geometry: WeldGeometry,
    /// World length of the path in millimetres.
    pub length_mm: f64,
    /// The stored analytic volume of the weld solid in mm3.
    pub volume_mm3: f64,
}

/// Result of `create_weld`.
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
    /// The assembly work the amendment performed; `None` for a replay, a site weld, `off`, or
    /// parts already in one assembly.
    pub assembly: Option<AssemblyWork>,
    /// The welds of the resulting head.
    pub welds: Vec<WeldView>,
}

/// The kinds of a pinned model's elements and its welds.
struct Model {
    parts: Parts,
    welds: Vec<WeldView>,
}

fn weld_of(
    prim: &Prim,
    id: ElementId,
    by_path: &BTreeMap<&str, ElementId>,
    prims: &[Prim],
) -> Result<WeldView, Refusal> {
    let damaged = || integrity("weld record is not readable");
    let token = |name| property(prim, name).and_then(text).ok_or_else(damaged);
    let spec = WeldSpec {
        weld_type: WeldType::parse(token("steel:weld:type")?).ok_or_else(damaged)?,
        size_mm: property(prim, "steel:weld:sizeMm")
            .and_then(number)
            .ok_or_else(damaged)?,
        location: WeldLocation::parse(token("steel:weld:location")?).ok_or_else(damaged)?,
        side: WeldSide::parse(token("steel:weld:side")?).ok_or_else(damaged)?,
    };
    // The optional A15 geometry: the path, the symbol flag and token, and the stored volume of
    // the derived solid. An absent symbol attribute reads as its authored absence (unset flag,
    // no contour symbol); a path weld without a stored volume is a damaged record.
    let solid = match property(prim, "steel:weld:pathMm") {
        None => None,
        Some(Value::Array(items)) => {
            let path_mm = items
                .iter()
                .map(numbers::<3>)
                .collect::<Option<Vec<_>>>()
                .ok_or_else(damaged)?;
            let all_around = matches!(
                property(prim, "steel:weld:allAround").and_then(text),
                Some("true")
            );
            let contour = WeldContour::parse(
                property(prim, "steel:weld:contour")
                    .and_then(text)
                    .unwrap_or("none"),
            )
            .ok_or_else(damaged)?;
            let geometry_path = format!("{}/Geometry", prim.path);
            let volume_mm3 = prims
                .iter()
                .find(|p| p.path == geometry_path)
                .and_then(|g| property(g, "bim:volumeMm3"))
                .and_then(number)
                .ok_or_else(damaged)?;
            Some(WeldSolidView {
                length_mm: steel::engine::weld::path_length(&path_mm),
                volume_mm3,
                geometry: WeldGeometry {
                    path_mm,
                    symbol: WeldSymbol {
                        all_around,
                        contour,
                    },
                },
            })
        }
        Some(_) => return Err(damaged()),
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
        solid,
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
    Ok(model)
}

/// The kinds, labels and membership of every element of one head: what a weld and a bolt group
/// are decided against. An import that stages new elements in the same revision extends the
/// result with them as it goes.
pub(crate) fn parts_of(request: &OpenRequest, control: &Control) -> Result<Parts, Refusal> {
    Ok(model_of(request, control)?.parts)
}

/// The authored changes one weld needs: its create, the mesh of its solid when it has one, and
/// the assembly step of the amendment. Shared by `create_weld` and the elements import, which
/// collects them into one revision.
///
/// The assembly step of the amendment lands in the same revision as the weld: one transaction,
/// one undo unit. Deleting the weld later keeps the assembly; only an explicit detach or
/// explode removes it.
pub(crate) fn created_weld(
    command: &CreateWeld,
    assembly: &Option<AssemblyWork>,
    solid: &Option<WeldSolid>,
) -> Result<Vec<Change>, Refusal> {
    let mut changes = vec![Change::Create(Element {
        id: command.new_id.to_string(),
        name: command.name.clone(),
        shape: steel_layer::weld(Weld {
            connects: [
                command.main_id.to_string(),
                command.secondary_id.to_string(),
            ],
            weld_type: command.weld.weld_type.as_token().into(),
            size_mm: command.weld.size_mm,
            location: command.weld.location.as_token().into(),
            side: command.weld.side.as_token().into(),
            geometry: command.geometry.as_ref().map(|g| WeldPath {
                points_mm: g.path_mm.clone(),
                all_around: g.symbol.all_around,
                contour: g.symbol.contour.as_token().into(),
            }),
        }),
        placement: LayerPlacement {
            translation_mm: [0.0; 3],
            orientation_xyzw: [0.0, 0.0, 0.0, 1.0],
        },
        material: None,
    })];
    if let Some(solid) = solid {
        changes.push(plain_mesh_change(
            &command.new_id,
            solid.mesh(),
            &weld_record(solid)?,
        )?);
    }
    match assembly {
        Some(AssemblyWork::Create { assembly_id, name }) => {
            changes.push(Change::Create(Element {
                id: assembly_id.to_string(),
                name: name.clone(),
                shape: Shape::Assembly,
                placement: LayerPlacement {
                    translation_mm: [0.0; 3],
                    orientation_xyzw: [0.0, 0.0, 0.0, 1.0],
                },
                material: None,
            }));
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
        algorithm: "weld-fillet-prism-v1".into(),
        section_area_mm2: None,
        area_source: None,
    })
}

/// The welds of the verified head (empty for a store without a revision).
pub fn welds(store: &RevisionStore) -> Result<Vec<WeldView>, Refusal> {
    let revision = match store.open() {
        Ok(revision) => revision,
        Err(RevisionError::NoRevision) => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    welds_revision(&revision)
}

/// The welds of one already verified revision, without reopening the head.
pub fn welds_revision(
    revision: &beamcraft_host::revision::Revision,
) -> Result<Vec<WeldView>, Refusal> {
    Ok(model_of(&open_base(&base_of(revision)?)?, &control())?.welds)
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
            && w.solid.as_ref().map(|s| &s.geometry) == command.geometry.as_ref()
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
    // The identity of the assembly a workshop weld would create is derived from the operation
    // id, so a verbatim retry names the same assembly; the engine decides whether it is created.
    // The derivation from a present op id never asks the source, so the refusal is unreachable.
    let mut no_fresh = || -> Result<beamcraft_model::id::Uuid7, Refusal> {
        Err(Refusal {
            rule_id: None,
            code: ErrorCode::BackendUnavailable,
            message: "no identity could be generated",
        })
    };
    let assembly_id = ElementId::from_uuid(default_command_id(
        Some(context.op_id),
        "assembly_id/0",
        &mut no_fresh,
    )?);
    let WeldPlan {
        footprint,
        assembly,
    } = model.parts.plan(command, assembly_id)?;
    // The optional A15 solid: built by the engine from the same authored inputs, so a segment
    // the kernel refuses refuses the command before anything is written.
    let solid = match &command.geometry {
        Some(geometry) => Some(steel::engine::weld::solid(command.weld.size_mm, geometry)?),
        None => None,
    };
    let schema = schema_identity()?;
    let (mut author, opened) =
        crate::scope::open_author(store, base_request, false, schema, &control)?;
    let changes = created_weld(command, &assembly, &solid)?;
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

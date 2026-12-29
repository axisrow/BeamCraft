// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! The BeamCraft IFC4 writer (E02, on the E01 contract `docs/contracts/e01-ifc-export-v0.1.md`).
//!
//! A pure, std-only crate: the caller resolves every value into an [`ExportModel`] and the writer
//! emits one clear-text STEP file through a bounded sink. It reads no store, calls no kernel,
//! touches no file system and reads no clock. The same model gives the same bytes.
//!
//! * [`guid`]: the 22-character `IfcGloballyUniqueId` of an identity, its decoder and the
//!   synthetic ids of entities that are not elements.
//! * [`step`]: REAL numbers, strings, the UTC time stamp and the bounded hashing sink.
//! * [`model`]: the plain input structures and the bounds.
//! * [`write_ifc`]: the fixed entity templates in the order of section 11.2. A member may carry
//!   a section solid beside its tessellation (issue #857): a second representation, type
//!   `SweptSolid`, with one `IfcExtrudedAreaSolid` over a profile definition, so the crate's
//!   own [`members`] reader and other tools read the member's section back.
//! * [`read`]: a bounded scanner of a received IFC file (the E04 study input contract). It
//!   inventories and pins what the bytes declare; it builds no elements and converts nothing.
//! * [`placement`]: the instance index and the placement frames the readers share; it
//!   interprets structure only.
//! * [`shapes`]: a bounded reader of the placed triangle bodies of a received file: products,
//!   placement chains, tessellations, units — in millimetres, with explicit losses. It also
//!   builds no elements; what a converter admits stays an owner decision.
//! * [`members`]: a bounded reader of the steel members of a received file (fork issue axisrow/BeamCraft#857): the
//!   `IfcBeam`/`IfcColumn` products whose body is an `IfcExtrudedAreaSolid` over an admitted
//!   profile definition, with their placement chains, profile dimensions and designations, in
//!   millimetres and with explicit losses. It reads candidates only; the mapping into an
//!   editable project is the importer's decision above this crate.
//! * [`convert`]: the read-only IFC4 reference conversion (E04/X05 slice 1): the admitted
//!   IFClite exporter turns one IFC4 delivery into one read-only USD layer and a report of
//!   the loaded and skipped content, under the workflow's 500 MiB caps. Nothing becomes a
//!   native element and nothing is editable.
//! * [`verify`]: a structural reader used by tests to check a written file. It is a test
//!   harness (E01 section 1.3), not an importer: nothing in BeamCraft builds elements from it.

pub mod convert;
mod emit;
pub mod guid;
pub mod members;
pub mod model;
pub mod placement;
pub mod read;
pub mod shapes;
pub mod step;
pub mod verify;

pub use emit::{
    EXPORTER_VERSION, Subject, Truncation, WriteError, WriteOutcome, global_id, storey_global_id,
    write_ifc,
};
pub use model::{
    Declared, ElementData, Entity, ExportModel, LevelData, Limits, MaterialData, Mesh, Pose,
    ProfileData, ProfileShape, QuantityData, SectionSolid,
};

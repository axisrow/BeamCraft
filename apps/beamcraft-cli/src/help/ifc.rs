// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Help owned by the ifc input command family.

pub(super) const HELP: &str = concat!(
    "IFC input, read-only (E04 study; the reference workflow contract XR-SOURCE-002): ",
    "ifc-inspect --source FILE (pins what one received IFC file declares, from the bytes ",
    "alone: the SHA-256 and size of the original bytes, the declared FILE_SCHEMA, the ",
    "descriptive FILE_NAME header, the entity inventory, the GlobalId inventory with its ",
    "duplicates, the declared project length unit in metres per unit, the conversion-based ",
    "length units and an explicit loss list of everything not interpreted; refuses bytes ",
    "that are not an ISO 10303-21 physical file or larger than 32 MiB; opens no store and ",
    "writes nothing; this measures the input, it converts and imports nothing). ",
    "ifc-shapes --source FILE (reads the placed triangle bodies of the same file: every ",
    "product whose representation is a tessellated IfcProductDefinitionShape, with its ",
    "resolved IfcLocalPlacement chain, the declared length unit, per-body vertex, triangle ",
    "and bounds facts in millimetres and its own loss list; a file without a usable SI ",
    "length unit counts its products but reads no body; nothing is converted into a ",
    "BeamCraft element and no store is opened). ",
    "ifc-convert --source FILE --output FILE [--overwrite true|false] (converts one IFC4 ",
    "delivery into one read-only USD reference layer written to the output path, plus a ",
    "report of the loaded and skipped content: the input facts, the prim, mesh, material ",
    "and class counts of the converted layer with the GlobalIds it carries, and the input ",
    "entity classes that never yield a prim; the input and the converted layer are each ",
    "capped at 500 MiB; a declared schema outside IFC4, bytes that are not an ISO 10303-21 ",
    "physical file and a file with no renderable geometry are refused; nothing becomes a ",
    "native BeamCraft element and no store is opened; the converted layer attaches through ",
    "attach-reference like any foreign source, in metres and Z up)",
);

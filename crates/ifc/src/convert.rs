// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! The read-only IFC4 reference conversion (E04/X05 slice 1, owner decision of 2026-12-12).
//!
//! One IFC4 delivery becomes one read-only USD layer and one report of the loaded and skipped
//! content. The conversion is [`convert`]: it pins the input facts with the same bounded
//! scanner [`crate::read`] uses, refuses anything outside the owner-approved IFC4 subset, hands
//! the bytes to the admitted IFClite exporter (`ifc-lite-export` 33.0.0, the MPL-2.0 exception
//! in `AGENTS.md` §5 and `ATTRIBUTION.md`), and scans the emitted layer with bounded budgets so
//! the report can say what was loaded and what of the input never appeared in it.
//!
//! Budgets: the input is capped at [`MAX_CONVERSION_BYTES`] (500 MiB, owner decision of
//! 2026-12-12) before any read; the converted layer is capped at the same value, checked
//! after the exporter has emitted it — the 33.0.0 exporter builds the complete layer as
//! one string, so peak memory scales with the emitted layer, and a layer over the ceiling
//! is refused and dropped only after that. The workflow's ceilings are met; the tighter
//! resource bound (emission that stops at the ceiling) is follow-up work for the
//! stored-reference slice, recorded in the study note. The converted layer authors
//! `metersPerUnit = 1` and `upAxis = "Z"` — metres in BeamCraft's own Z-up frame; a wrapper
//! that reads it at millimetre scale applies the explicit units correction of the reference
//! workflow (R01), never an edit of the layer.
//!
//! What this is not: no store is opened, no native element is built (XR-READ-001), nothing is
//! editable, and cross-delivery matching (XR-IDENTITY-001) is out of the MVP workflow. The
//! report is class-granular as the converter emits it: an input class whose entities only feed
//! geometry or hierarchy never yields a prim of its own and counts as skipped at that level.

use crate::read::{self, Inspection, ReadError};
use beamcraft_model::digest::ContentDigest;

/// Largest input the conversion accepts, and largest converted layer it returns: 500 MiB
/// (524,288,000 bytes) each, measured separately — the owner decision of 2026-12-12. One
/// constant names both ceilings because the workflow pins them to the same value.
pub const MAX_CONVERSION_BYTES: u64 = 500 * 1024 * 1024;

/// Largest number of distinct `ifc:class` values kept from the converted layer; further
/// classes are counted into [`ConversionOutput::classes_beyond_cap`] without naming them.
pub const MAX_CLASSES: usize = read::MAX_DISTINCT_NAMES;

/// Largest number of skipped input classes listed. The list is a subset of the input
/// inventory, so it shares the inventory's own distinct-name budget and cannot exceed it:
/// the inventory caps its named classes at the same value and counts the rest as unnamed
/// instances. The truncation flag stays as the divergence guard for the day the two
/// budgets drift apart.
pub const MAX_SKIPPED_LISTED: usize = read::MAX_DISTINCT_NAMES;

/// The metres-per-unit value the admitted converter version authors on every layer
/// (metres; pinned by the unit test on the emitted text).
pub const DECLARED_METERS_PER_UNIT: f64 = 1.0;

/// The up axis the admitted converter version authors on every layer (IFC's own Z-up
/// frame, unchanged; pinned by the unit test on the emitted text).
pub const DECLARED_UP_AXIS: &str = "Z";

/// Why the conversion refused before a layer exists. Every variant carries a fixed
/// safe message: no paths, no OS text, no converter-internal text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConvertError {
    /// The input is larger than [`MAX_CONVERSION_BYTES`].
    TooLarge,
    /// The bytes are not an ISO 10303-21 physical file; nothing is converted or pinned.
    NotAStepFile(&'static str),
    /// The declared schema is outside the owner-approved IFC4 subset (for example IFC2X3);
    /// `ifc-inspect` reports the exact declared token.
    SchemaOutsideSubset,
    /// The converter found no emittable mesh and no instance occurrence in an otherwise
    /// readable file: the units and hierarchy are there, but there is nothing to reference.
    NoRenderGeometry,
    /// The converter refused the input for another reason.
    Converter,
    /// The converted layer is larger than [`MAX_CONVERSION_BYTES`]; nothing is returned.
    OutputTooLarge,
}

impl ConvertError {
    /// The fixed safe message of this refusal, for a typed failure reply.
    #[must_use]
    pub fn message(&self) -> &'static str {
        match self {
            Self::TooLarge => "the file is larger than the 500 MiB conversion cap",
            Self::NotAStepFile(why) => why,
            Self::SchemaOutsideSubset => "the declared schema is outside the IFC4 reference subset",
            Self::NoRenderGeometry => "the file holds no renderable geometry for a reference",
            Self::Converter => "the converter refused the input",
            Self::OutputTooLarge => "the converted layer is over the 500 MiB output cap",
        }
    }
}

impl core::fmt::Display for ConvertError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.message())
    }
}

impl core::error::Error for ConvertError {}

impl From<ReadError> for ConvertError {
    fn from(err: ReadError) -> Self {
        match err {
            ReadError::NotAStepFile(why) => Self::NotAStepFile(why),
            ReadError::TooLarge => Self::TooLarge,
        }
    }
}

/// What the conversion loaded: the emitted layer counts, scanned with bounded budgets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversionOutput {
    /// Size of the emitted layer in bytes.
    pub bytes: u64,
    /// All `def` prims of the layer, whatever their type.
    pub prim_count: u64,
    /// `def Mesh` prims: the renderable bodies of the reference.
    pub mesh_count: u64,
    /// `def Material` prims: the emitted surface styles.
    pub material_count: u64,
    /// `def Xform` prims: the grouping and placement nodes.
    pub xform_count: u64,
    /// Prim counts per `ifc:class` attribute, capped at [`MAX_CLASSES`]; the converter
    /// writes one classed prim per loaded element and spatial node.
    pub classes: std::collections::BTreeMap<String, u64>,
    /// Distinct classes beyond [`MAX_CLASSES`], counted but not named.
    pub classes_beyond_cap: u64,
    /// `ifc:GlobalId` attributes in the layer: the loaded identities.
    pub global_id_count: u64,
}

/// One conversion result: the input facts, the converted layer, the loaded counts and the
/// skipped content.
#[derive(Debug, Clone, PartialEq)]
pub struct Conversion {
    /// SHA-256 of the exact input bytes.
    pub digest: ContentDigest,
    /// Size of the input bytes.
    pub source_bytes: u64,
    /// The full input inventory from the bounded scanner: header facts, entity counts,
    /// GlobalId inventory, unit chain and explicit losses.
    pub input: Inspection,
    /// The converted USD layer itself: a self-contained ASCII (`#usda 1.0`) stage authored
    /// `metersPerUnit = 1`, `upAxis = "Z"`, with a `defaultPrim`; at most
    /// [`MAX_CONVERSION_BYTES`] bytes.
    pub layer: String,
    /// The loaded side: what the converted layer holds.
    pub output: ConversionOutput,
    /// Input entity classes with no prim of that class in the layer, with their input
    /// counts, capped at [`MAX_SKIPPED_LISTED`]. Helper entities (units, point lists,
    /// placements) and hierarchy the converter folds away legitimately land here: the
    /// report is class-granular as the layer emits it.
    pub skipped_classes: Vec<(String, u64)>,
    /// True when skipped classes beyond the cap were dropped.
    pub skipped_truncated: bool,
}

/// Converts one received IFC4 file into a read-only USD reference layer and its report.
/// The same bytes answer with the same layer and the same report. Linear in the input and
/// output sizes. The input side is capped before any read; the output side is checked
/// *after* the exporter has built the whole layer, so peak memory scales with the emitted
/// layer, not only with [`MAX_CONVERSION_BYTES`] — the exporter of 33.0.0 meshes the model
/// and serializes the complete layer before returning it. The stored-reference slice owes
/// a tighter bound (a pre-flight size projection or an upstream writer that stops at the
/// ceiling); recorded in the study note.
pub fn convert(bytes: &[u8]) -> Result<Conversion, ConvertError> {
    convert_within(bytes, MAX_CONVERSION_BYTES, MAX_CONVERSION_BYTES)
}

/// The conversion with caller-named ceilings; [`convert`] is the workflow's own caps. The
/// ceilings are test hooks: a caller cannot name one larger than [`MAX_CONVERSION_BYTES`].
pub fn convert_within(
    bytes: &[u8],
    input_cap: u64,
    output_cap: u64,
) -> Result<Conversion, ConvertError> {
    let input_cap = input_cap.min(MAX_CONVERSION_BYTES);
    let output_cap = output_cap.min(MAX_CONVERSION_BYTES);
    // The input gate runs before the converter: our own framing and schema reading refuses
    // bytes the exporter would answer with a bare "no geometry", and pins the inventory the
    // report needs either way.
    let input = read::inspect_within(bytes, input_cap)?;
    if !input.schema_recognized {
        return Err(ConvertError::SchemaOutsideSubset);
    }
    let digest = input.digest;
    let source_bytes = input.bytes;
    let layer = export(bytes)?;
    // The output ceiling is enforced after emission: the exporter of 33.0.0 returns the
    // complete layer as one string, so an oversized delivery is fully meshed and
    // serialized here before it is refused and dropped (peak memory scales with the
    // emitted layer; the study note records the follow-up that closes this gap).
    let layer_bytes = u64::try_from(layer.len()).unwrap_or(u64::MAX);
    if layer_bytes > output_cap {
        return Err(ConvertError::OutputTooLarge);
    }
    let output = scan_layer(&layer);
    // The input names entities in STEP's upper case, the layer renders the same schema
    // names in mixed case (`IfcPlate`); the join between the two sides of the report is
    // case-insensitive on those names.
    let loaded: std::collections::BTreeSet<String> = output
        .classes
        .keys()
        .map(|name| name.to_uppercase())
        .collect();
    let mut skipped_classes = Vec::new();
    let mut skipped_truncated = false;
    for (name, count) in &input.entity_names {
        if !loaded.contains(&name.to_uppercase()) {
            if skipped_classes.len() < MAX_SKIPPED_LISTED {
                skipped_classes.push((name.clone(), *count));
            } else {
                skipped_truncated = true;
            }
        }
    }
    Ok(Conversion {
        digest,
        source_bytes,
        input,
        layer,
        output,
        skipped_classes,
        skipped_truncated,
    })
}

/// Calls the admitted IFClite exporter: the plain all-baked path (no prototypes, no
/// material-layer slicing), authored `upAxis = "Z"`, `metersPerUnit = 1`.
fn export(bytes: &[u8]) -> Result<String, ConvertError> {
    let options = ifc_lite_export::UsdOptions {
        layer_slicing: false,
        author: "BeamCraft".to_owned(),
        instancing: false,
    };
    match ifc_lite_export::export_usd(bytes, &options) {
        Ok(layer) => Ok(layer),
        Err(err) => Err(match err {
            ifc_lite_export::ExportError::NoRenderGeometry => ConvertError::NoRenderGeometry,
            _ => ConvertError::Converter,
        }),
    }
}

/// One bounded linear pass over the emitted layer. The writer puts every prim and every
/// `ifc:` attribute on its own line, so the scan reads lines and needs no parser; a layer
/// that deviates only undercounts, it never miscounts beyond its own lines.
fn scan_layer(layer: &str) -> ConversionOutput {
    let mut out = ConversionOutput {
        bytes: u64::try_from(layer.len()).unwrap_or(u64::MAX),
        prim_count: 0,
        mesh_count: 0,
        material_count: 0,
        xform_count: 0,
        classes: std::collections::BTreeMap::new(),
        classes_beyond_cap: 0,
        global_id_count: 0,
    };
    const CLASS_MARKER: &str = r#"ifc:class = ""#;
    for line in layer.split('\n') {
        let line = line.trim_start();
        let mut rest = line;
        if let Some(after) = line.strip_prefix("def ") {
            out.prim_count += 1;
            rest = after;
            if rest.starts_with("Mesh ") {
                out.mesh_count += 1;
            } else if rest.starts_with("Material ") {
                out.material_count += 1;
            } else if rest.starts_with("Xform ") {
                out.xform_count += 1;
            }
        }
        if let Some(after) = rest
            .find(CLASS_MARKER)
            .map(|at| &rest[at + CLASS_MARKER.len()..])
            && let Some(end) = after.find('"')
        {
            let class = &after[..end];
            if out.classes.len() < MAX_CLASSES {
                out.classes
                    .entry(class.to_owned())
                    .and_modify(|count| *count += 1)
                    .or_insert(1);
            } else {
                out.classes_beyond_cap += 1;
            }
        }
        // An attribute line is `custom string <name> = "<escaped value>"; the identity
        // count reads the attribute's own name, so a value that merely embeds the marker
        // text (a crafted `ifc:Name`) can never raise the count, and a value that holds an
        // empty or quoted string does not count as an identity either.
        if let Some(after) = rest.strip_prefix("custom string ")
            && let Some((name, value)) = after.split_once(" = \"")
            && name == "ifc:GlobalId"
            && !value.is_empty()
            && !value.starts_with('"')
        {
            out.global_id_count += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// The minimal synthetic plate file of the shapes reader tests: one project, one site,
    /// one plate with a two-triangle body, millimetres.
    fn plate_ifc() -> String {
        [
            "ISO-10303-21;",
            "HEADER;",
            "FILE_DESCRIPTION(('synthetic shapes file'),'2;1');",
            "FILE_NAME('plate.ifc','2026-11-12T00:00:00',('study'),('apibim'),'none',\
             'beamcraft shape tests','');",
            "FILE_SCHEMA(('IFC4'));",
            "ENDSEC;",
            "DATA;",
            "#1=IFCPROJECT('0YvucVMOX9kw8jhtQ9abcd',*,$,$,$,$,$,(#2),#3);",
            "#2=IFCGEOMETRICREPRESENTATIONCONTEXT($,'Model',3,1.E-05,#4,$);",
            "#3=IFCUNITASSIGNMENT((#5));",
            "#4=IFCAXIS2PLACEMENT3D(#6,$,$);",
            "#5=IFCSIUNIT(*,.LENGTHUNIT.,.MILLI.,.METRE.);",
            "#6=IFCCARTESIANPOINT((0.,0.,0.));",
            "#10=IFCSITE('2Bnr5VMOX0PO8jvHqZabcd',*,'Site',$,$,#11,$,$,.ELEMENT.,$,$,$,$,$);",
            "#11=IFCLOCALPLACEMENT($,#12);",
            "#12=IFCAXIS2PLACEMENT3D(#6,$,$);",
            "#20=IFCPLATE('1Anr5VMOX0PO8jvHqZabcd',*,'PL-A',$,$,#21,#22,$,.NOTDEFINED.);",
            "#21=IFCLOCALPLACEMENT(#11,#12);",
            "#22=IFCPRODUCTDEFINITIONSHAPE($,$,(#23));",
            "#23=IFCSHAPEREPRESENTATION(#2,'Body','Tessellation',(#24));",
            "#24=IFCTRIANGULATEDFACESET(#25,$,.T.,((1,2,3),(1,3,4)),$);",
            "#25=IFCCARTESIANPOINTLIST3D(((0.,0.,0.),(100.,0.,0.),(100.,80.,0.),(0.,80.,0.)));",
            "ENDSEC;",
            "END-ISO-10303-21;",
            "",
        ]
        .join("\n")
    }

    /// An IFC4 file with units and a project but no product: readable, but nothing to
    /// reference.
    fn units_only_ifc() -> String {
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
            "ENDSEC;",
            "END-ISO-10303-21;",
            "",
        ]
        .join("\n")
    }

    #[test]
    fn a_plate_file_converts_with_loaded_and_skipped_counts() {
        let file = plate_ifc();
        let out = convert(file.as_bytes()).ok().unwrap();
        assert_eq!(out.source_bytes, file.len() as u64);
        assert_eq!(out.input.schema_token.as_deref(), Some("IFC4"));
        // The loaded side: one classed plate prim with its GlobalId and its mesh.
        assert_eq!(out.output.classes.get("IfcPlate"), Some(&1));
        assert_eq!(out.output.global_id_count, 1);
        assert!(out.output.mesh_count >= 1, "{:?}", out.output);
        assert!(out.output.prim_count > out.output.mesh_count);
        assert!(out.output.bytes > 0);
        // The skipped side: the plate's helper entities never yield a classed prim, while
        // the project and the plate itself join their mixed-case prim classes.
        let skipped: BTreeMap<&str, u64> = out
            .skipped_classes
            .iter()
            .map(|(name, count)| (name.as_str(), *count))
            .collect();
        assert_eq!(skipped.get("IFCUNITASSIGNMENT"), Some(&1));
        assert_eq!(skipped.get("IFCLOCALPLACEMENT"), Some(&2));
        assert_eq!(skipped.get("IFCPROJECT"), None);
        assert_eq!(skipped.get("IFCPLATE"), None);
        assert!(!out.skipped_truncated);
        // The converted layer is a self-contained USD layer in the workflow's frame.
        assert!(out.layer.starts_with("#usda 1.0"));
        assert!(out.layer.contains(r#"metersPerUnit = 1"#));
        assert!(out.layer.contains(r#"upAxis = "Z""#));
        assert!(out.layer.contains(r#"defaultPrim = "World""#));
        assert_eq!(out.layer.len() as u64, out.output.bytes);
        // The same bytes answer with the same conversion.
        assert_eq!(out, convert(file.as_bytes()).ok().unwrap());
    }

    #[test]
    fn a_declared_ifc2x3_file_is_refused_outside_the_subset() {
        let file = plate_ifc().replace("IFC4", "IFC2X3");
        assert_eq!(
            convert(file.as_bytes()).err(),
            Some(ConvertError::SchemaOutsideSubset)
        );
    }

    #[test]
    fn bytes_that_are_not_a_step_file_are_refused() {
        assert_eq!(
            convert(b"not a step file at all")
                .err()
                .map(|e| matches!(e, ConvertError::NotAStepFile(_))),
            Some(true)
        );
    }

    #[test]
    fn a_file_without_renderable_geometry_refuses() {
        assert_eq!(
            convert(units_only_ifc().as_bytes()).err(),
            Some(ConvertError::NoRenderGeometry)
        );
    }

    #[test]
    fn the_skipped_list_shares_the_inventory_budget() {
        // A real delivery carries more helper classes than a diagnostic-sample budget:
        // 2049 distinct fake classes beside the plate's own entities. The input inventory
        // caps its named classes at the same budget the list rides, so the list carries
        // every named class the layer never emitted and the truncation flag stays false;
        // the named-input overflow is the inventory's `unclassified_instances`.
        let mut extra = String::new();
        for n in 0..2049 {
            extra.push_str(&format!("#{0}=IFCFAKECLASS{0}(*);\n", 100 + n));
        }
        let file = plate_ifc().replace(
            "ENDSEC;\nEND-ISO-10303-21;\n",
            &format!("{extra}ENDSEC;\nEND-ISO-10303-21;\n"),
        );
        let out = convert(file.as_bytes()).ok().unwrap();
        assert!(out.input.unclassified_instances > 0, "{:?}", out.input);
        assert!(out.input.entity_names.len() <= MAX_SKIPPED_LISTED);
        let loaded: std::collections::BTreeSet<String> = out
            .output
            .classes
            .keys()
            .map(|name| name.to_uppercase())
            .collect();
        let expected: Vec<(String, u64)> = out
            .input
            .entity_names
            .iter()
            .filter(|(name, _)| !loaded.contains(&name.to_uppercase()))
            .map(|(name, count)| (name.clone(), *count))
            .collect();
        assert!(!expected.is_empty());
        assert_eq!(out.skipped_classes, expected);
        assert!(!out.skipped_truncated);
    }

    #[test]
    fn the_layer_scan_caps_classes_and_counts_global_ids_by_attribute_name() {
        let mut layer = String::from("#usda 1.0\n");
        for n in 0..(MAX_CLASSES + 2) {
            layer.push_str(&format!("custom string ifc:class = \"IfcFake{n}\"\n"));
        }
        // One real identity; the crafted values that embed the marker text, the empty
        // value and the quoted-empty value must never raise the count.
        layer.push_str("custom string ifc:GlobalId = \"1Anr5VMOX0PO8jvHqZabcd\"\n");
        layer.push_str("custom string ifc:Name = \"ifc:GlobalId = \"\n");
        layer.push_str("custom string ifc:Name = \"ifc:GlobalId = 1\"\n");
        layer.push_str("custom string ifc:GlobalId = \"\"\n");
        let out = scan_layer(&layer);
        assert_eq!(out.classes.len(), MAX_CLASSES);
        assert_eq!(out.classes_beyond_cap, 2);
        assert_eq!(out.global_id_count, 1);
    }

    #[test]
    fn the_caps_bind() {
        let file = plate_ifc();
        assert_eq!(
            convert_within(file.as_bytes(), 10, MAX_CONVERSION_BYTES).err(),
            Some(ConvertError::TooLarge)
        );
        assert_eq!(
            convert_within(file.as_bytes(), MAX_CONVERSION_BYTES, 10).err(),
            Some(ConvertError::OutputTooLarge)
        );
        // A caller cannot raise a ceiling past the workflow's own cap.
        assert!(convert_within(file.as_bytes(), u64::MAX, u64::MAX).is_ok());
    }
}

// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! A bounded reader of the *placed triangle bodies* of a received IFC STEP file: the readable
//! half of the MVP IFC input workflows (X05 reference conversion, native steel import), and
//! the answer to "what geometry does this file hold".
//!
//! From the file alone it reads every product whose representation is an
//! `IfcProductDefinitionShape` over `IfcTriangulatedFaceSet` tessellations, resolves each
//! product's `IfcLocalPlacement` chain, honours the declared length unit, and returns the
//! placed bodies in millimetres. Everything it cannot read is an explicit loss, never a
//! guess and never a crash. It builds no elements, writes nothing and converts nothing into
//! BeamCraft's own model: the supported schema subset and the entity families a converter
//! admits remain owner decisions (E04, upstream Apibim-com/BeamCraft#527).
//!
//! Lexically it accepts what [`crate::read`] accepts (CRLF, gaps in instance numbers, blank
//! lines) and refuses the same framing breaks. One instance per DATA line: a real exporter
//! keeps instances on one line, and a line whose arguments cannot be split is a loss. The
//! placement frames follow `IfcAxis2Placement3D` (ISO 10303-21 and buildingSMART IFC4):
//! Z from `Axis` (default 0,0,1), X from `RefDirection` orthogonalized against Z (default
//! 1,0,0), Y = Z x X; a degenerate frame is a loss.

use crate::placement::{
    Frame, Resolver, arg_spans, first_global_id, parse_real, ref_list, ref_of, span_text,
};
use crate::read::{self, Loss, ReadError, UnitsReading, raw_string, strip_dots};
use beamcraft_model::digest::ContentDigest;
use std::collections::BTreeSet;

/// Largest number of instances indexed for reference resolution; shared with the member
/// reader through [`crate::placement`].
pub use crate::placement::MAX_INDEXED_INSTANCES;

/// Largest total number of vertices kept over all bodies. A hostile file is stopped instead
/// of allocating past the budget; the bodies read before the stop are kept.
pub const MAX_TOTAL_VERTICES: usize = 1_000_000;

/// Largest total number of triangles kept over all bodies.
pub const MAX_TOTAL_TRIANGLES: usize = 2_000_000;

/// Largest number of bodies kept in the report. Further bodies are counted in the totals
/// but not listed.
pub const MAX_SHAPES_LISTED: usize = 4096;

/// Largest number of losses listed; further losses collapse into the truncation flag.
pub const MAX_LOSSES: usize = 64;

/// Longest product name kept as a fact; a longer one is omitted as a loss.
const MAX_NAME_BYTES: usize = 256;

/// Why one body or placement was refused; the caller records it as a loss.
struct Fail {
    code: &'static str,
    detail: String,
}

fn fail(code: &'static str, detail: String) -> Fail {
    Fail { code, detail }
}

/// A placed triangle body read from the file, in millimetres.
#[derive(Debug, Clone, PartialEq)]
pub struct ShapeBody {
    /// The instance number `#n` of the product.
    pub instance: u64,
    /// The STEP entity name, for example `IFCPLATE`.
    pub entity: String,
    /// The product's valid 22-character `IfcGloballyUniqueId`, when its first attribute
    /// decodes as one.
    pub global_id: Option<String>,
    /// The product's `Name` label, when readable and within 256 bytes.
    pub name: Option<String>,
    /// Whether the face set declares itself closed (`.T.`).
    pub closed: bool,
    /// Placed vertex positions in millimetres, in the face set's stored order.
    pub vertices_mm: Vec<[f32; 3]>,
    /// Triangles as zero-based vertex indices, in the face set's stored order.
    pub triangles: Vec<[u32; 3]>,
    /// Component-wise bounds of `vertices_mm`.
    pub bounds_mm: Bounds,
}

/// Component-wise bounds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bounds {
    /// The smallest coordinate per axis.
    pub min: [f32; 3],
    /// The largest coordinate per axis.
    pub max: [f32; 3],
}

/// What one scan read from the file.
#[derive(Debug, Clone, PartialEq)]
pub struct Shapes {
    /// SHA-256 of the exact bytes scanned.
    pub digest: ContentDigest,
    /// Size of the scanned bytes.
    pub bytes: u64,
    /// The declared `FILE_SCHEMA` token, upper case, for example `IFC4`.
    pub schema_token: Option<String>,
    /// Whether the declared schema is the IFC4 subset this crate writes and studies. A
    /// file outside it still reads: the reader is name-driven, and the schema fact stays
    /// a loss of the study scan.
    pub schema_recognized: bool,
    /// The declared project length unit in metres per file unit, as the study scan
    /// resolves it. Without it no body is read: the millimetre contract cannot be honoured.
    pub length_unit: Option<UnitsReading>,
    /// Instances whose seventh attribute resolves to an `IfcProductDefinitionShape`.
    pub product_count: u64,
    /// Bodies read over all products.
    pub shape_count: u64,
    /// Total vertices over the read bodies, in millimetres.
    pub vertex_total: u64,
    /// Total triangles over the read bodies.
    pub triangle_total: u64,
    /// The read bodies, in file order, capped at [`MAX_SHAPES_LISTED`].
    pub shapes: Vec<ShapeBody>,
    /// True when bodies beyond the cap were read but not listed.
    pub shapes_truncated: bool,
    /// The losses, capped at [`MAX_LOSSES`].
    pub losses: Vec<Loss>,
    /// True when losses beyond the cap were dropped.
    pub losses_truncated: bool,
}

/// Why a list scan stopped.
enum ScanStop {
    /// A token the grammar does not admit; the list is unreadable.
    Malformed,
    /// The caller's budget is exhausted; the whole scan stops.
    Budget,
}

/// Reads one token up to the next `,` or `)` and steps past a following comma.
fn token_at<'a>(bytes: &[u8], at: &mut usize, text: &'a str) -> Option<&'a str> {
    let start = *at;
    while !matches!(bytes.get(*at), None | Some(b',') | Some(b')')) {
        *at += 1;
    }
    let token = text.get(start..*at)?;
    if bytes.get(*at) == Some(&b',') {
        *at += 1;
    }
    Some(token)
}

/// Shifts `value` into `point` as its next slot: an unfinished tuple is left-shifted so
/// the first three values win.
fn shift_point(point: [f64; 3], value: f64) -> [f64; 3] {
    [point[1], point[2], value]
}

/// Runs `sink` over every `(a, b, c)` triple of a STEP nested coordinate list, without
/// materializing the list. The sink returns `false` to stop with [`ScanStop::Budget`].
fn for_each_point(list: &str, sink: &mut dyn FnMut([f64; 3]) -> bool) -> Result<(), ScanStop> {
    let inner = list
        .trim()
        .strip_prefix('(')
        .and_then(|rest| rest.strip_suffix(')'))
        .ok_or(ScanStop::Malformed)?;
    let bytes = inner.as_bytes();
    let mut i = 0usize;
    loop {
        while matches!(bytes.get(i), Some(b' ') | Some(b'\t') | Some(b',')) {
            i += 1;
        }
        if bytes.get(i).is_none() {
            return Ok(());
        }
        if bytes.get(i) != Some(&b'(') {
            return Err(ScanStop::Malformed);
        }
        i += 1;
        let mut point = [0.0; 3];
        for _ in 0..3 {
            let Some(token) = token_at(bytes, &mut i, inner) else {
                return Err(ScanStop::Malformed);
            };
            let Some(value) = parse_real(token) else {
                return Err(ScanStop::Malformed);
            };
            point = shift_point(point, value);
        }
        if bytes.get(i) != Some(&b')') {
            return Err(ScanStop::Malformed);
        }
        i += 1;
        if !sink(point) {
            return Err(ScanStop::Budget);
        }
    }
}

/// Runs `sink` over every `(i, j, k)` triangle of a STEP nested index list. The sink
/// returns `false` to stop with [`ScanStop::Budget`].
fn for_each_triangle(list: &str, sink: &mut dyn FnMut([u32; 3]) -> bool) -> Result<(), ScanStop> {
    let inner = list
        .trim()
        .strip_prefix('(')
        .and_then(|rest| rest.strip_suffix(')'))
        .ok_or(ScanStop::Malformed)?;
    let bytes = inner.as_bytes();
    let mut i = 0usize;
    loop {
        while matches!(bytes.get(i), Some(b' ') | Some(b'\t') | Some(b',')) {
            i += 1;
        }
        if bytes.get(i).is_none() {
            return Ok(());
        }
        if bytes.get(i) != Some(&b'(') {
            return Err(ScanStop::Malformed);
        }
        i += 1;
        let mut triangle = [0u32; 3];
        for _ in 0..3 {
            let Some(token) = token_at(bytes, &mut i, inner) else {
                return Err(ScanStop::Malformed);
            };
            let Ok(value) = token.trim().parse::<u32>() else {
                return Err(ScanStop::Malformed);
            };
            triangle = shift_triangle(triangle, value);
        }
        if bytes.get(i) != Some(&b')') {
            return Err(ScanStop::Malformed);
        }
        i += 1;
        if !sink(triangle) {
            return Err(ScanStop::Budget);
        }
    }
}

/// Shifts `value` into `triangle` as its next slot.
fn shift_triangle(triangle: [u32; 3], value: u32) -> [u32; 3] {
    [triangle[1], triangle[2], value]
}

/// The mutable state of one shape scan.
struct Scan<'a> {
    resolver: Resolver<'a>,
    out: Shapes,
    /// The vertex or triangle budget is exhausted; everything after is skipped.
    stopped: bool,
    /// The codes whose first occurrence only is listed (the per-product repeats carry no
    /// new information).
    sampled: BTreeSet<&'static str>,
}

/// The raw, still-unplaced body of one `IfcTriangulatedFaceSet`.
struct RawBody {
    vertices: Vec<[f64; 3]>,
    triangles: Vec<[u32; 3]>,
    closed: bool,
}

/// Reads the placed triangle bodies of one received IFC file. Linear in the input size;
/// every allocation is bounded by the module constants. The framing, digest, schema and
/// unit facts are the study scan's ([`read::inspect`]), so both commands answer identically
/// about the same bytes.
pub fn read(bytes: &[u8]) -> Result<Shapes, ReadError> {
    let study = read::inspect(bytes)?;
    // The study scan accepted the bytes as UTF-8 text, so this conversion cannot fail;
    // the unreachable empty fallback would only skip the (already refused) scan.
    let text = core::str::from_utf8(bytes).unwrap_or("");
    let mut indexed = Vec::new();
    let resolver = Resolver::index(text, &mut |code, detail| indexed.push((code, detail)));
    let mut scan = Scan {
        resolver,
        out: Shapes {
            digest: study.digest,
            bytes: study.bytes,
            schema_token: study.schema_token.clone(),
            schema_recognized: study.schema_recognized,
            length_unit: study.length_unit,
            product_count: 0,
            shape_count: 0,
            vertex_total: 0,
            triangle_total: 0,
            shapes: Vec::new(),
            shapes_truncated: false,
            losses: Vec::new(),
            losses_truncated: false,
        },
        stopped: false,
        sampled: BTreeSet::new(),
    };
    for (code, detail) in indexed {
        scan.loss(code, detail);
    }
    scan.resolve();
    Ok(scan.out)
}

impl<'a> Scan<'a> {
    fn loss(&mut self, code: &'static str, detail: String) {
        if self.out.losses.len() < MAX_LOSSES {
            self.out.losses.push(Loss { code, detail });
        } else {
            self.out.losses_truncated = true;
        }
    }

    /// A loss whose repeats carry no new information: only its first occurrence is listed,
    /// so one homogeneous file cannot flood the list.
    fn sampled_loss(&mut self, code: &'static str, detail: String) {
        if self.sampled.insert(code) {
            self.loss(code, detail);
        }
    }

    fn resolve(&mut self) {
        if !self.resolver.unique() {
            self.loss(
                "REFERENCE_RESOLUTION_DISABLED",
                "instance numbers or DATA sections are not unique enough to resolve \
                 references; shapes are not read"
                    .to_owned(),
            );
            return;
        }
        if self.out.length_unit.is_none() {
            self.loss(
                "GEOMETRY_WITHOUT_LENGTH_UNIT",
                "the file declares no SI length unit, so no body can be placed in \
                 millimetres; no shape is read"
                    .to_owned(),
            );
        }
        let indexed: Vec<(u64, &'a str)> = self
            .resolver
            .instances()
            .iter()
            .map(|(id, _, body)| (*id, *body))
            .collect();
        for (id, body) in indexed {
            if self.stopped {
                break;
            }
            let Some(spans) = arg_spans(body) else {
                self.loss(
                    "INSTANCE_ARGS_UNREADABLE",
                    format!(
                        "the arguments of #{id} do not split into arguments, so the \
                         instance is not read"
                    ),
                );
                continue;
            };
            // An IfcProduct keeps GlobalId..Representation in attributes 1..7: its
            // Representation attribute is the seventh. Only an instance whose seventh
            // attribute resolves to an IfcProductDefinitionShape counts as a product, so
            // nothing is guessed from a name table.
            let Some(shape_ref) = ref_of(span_text(body, &spans, 6).trim()) else {
                continue;
            };
            let Some((shape_name, shape_body)) = self.resolver.lookup(shape_ref) else {
                continue;
            };
            if shape_name != "IFCPRODUCTDEFINITIONSHAPE" {
                continue;
            }
            self.out.product_count += 1;
            if self.out.length_unit.is_none() {
                continue;
            }
            let Some((entity, _)) = self.resolver.lookup(id) else {
                continue;
            };
            let global_id = first_global_id(span_text(body, &spans, 0).trim());
            let raw_name = raw_string(span_text(body, &spans, 2).trim());
            let name = raw_name.clone().filter(|text| text.len() <= MAX_NAME_BYTES);
            if raw_name.is_some() && name.is_none() {
                self.loss(
                    "PRODUCT_NAME_OMITTED",
                    format!("the Name of #{id} is longer than {MAX_NAME_BYTES} bytes"),
                );
            }
            let placement = match span_text(body, &spans, 5).trim() {
                "$" => Frame::identity(),
                text => match ref_of(text).map(|at| self.resolver.frame_of(at, &mut Vec::new())) {
                    Some(Ok(frame)) => frame,
                    Some(Err(why)) => {
                        self.loss("PLACEMENT_UNRESOLVED", format!("#{id}: {why}"));
                        continue;
                    }
                    None => {
                        self.loss(
                            "PLACEMENT_UNREADABLE",
                            format!(
                                "the ObjectPlacement of #{id} is neither $ nor one instance \
                                 reference"
                            ),
                        );
                        continue;
                    }
                },
            };
            self.read_shape(id, &entity, global_id, name, &placement, shape_body);
        }
    }

    /// Reads every tessellation of one product's shape, applies `placement` and the unit
    /// scale, and keeps what survives the budgets.
    #[allow(clippy::too_many_arguments)]
    fn read_shape(
        &mut self,
        id: u64,
        entity: &str,
        global_id: Option<String>,
        name: Option<String>,
        placement: &Frame,
        shape_body: &'a str,
    ) {
        let Some(spans) = arg_spans(shape_body) else {
            self.loss(
                "INSTANCE_ARGS_UNREADABLE",
                format!("the arguments of #{id} do not split into arguments"),
            );
            return;
        };
        // IfcProductDefinitionShape(Name, Description, Representations).
        let Some(reps) = ref_list(span_text(shape_body, &spans, 2).trim()) else {
            self.loss(
                "SHAPE_REFERENCE_UNREADABLE",
                format!(
                    "the Representations attribute of #{id} is not a list of instance \
                     references"
                ),
            );
            return;
        };
        let mut bodies: Vec<ShapeBody> = Vec::new();
        for at in reps {
            if self.stopped {
                break;
            }
            let Some((rep_name, rep_body)) = self.resolver.lookup(at) else {
                self.loss(
                    "SHAPE_REFERENCE_DANGLING",
                    format!("#{at} in the Representations of #{id} refers to a missing instance"),
                );
                continue;
            };
            if rep_name != "IFCSHAPEREPRESENTATION" {
                self.loss(
                    "SHAPE_REFERENCE_NOT_REPRESENTATION",
                    format!("#{at} in the Representations of #{id} is a {rep_name}"),
                );
                continue;
            }
            let Some(rep_spans) = arg_spans(rep_body) else {
                self.loss(
                    "INSTANCE_ARGS_UNREADABLE",
                    format!("the arguments of #{at} do not split into arguments"),
                );
                continue;
            };
            // IfcShapeRepresentation(Context, RepresentationIdentifier,
            // RepresentationType, Items).
            let rep_type =
                raw_string(span_text(rep_body, &rep_spans, 2).trim()).unwrap_or_default();
            if rep_type != "Tessellation" {
                self.sampled_loss(
                    "REPRESENTATION_NOT_TESSELLATED",
                    format!(
                        "the representation type {rep_type:?} is not read here; only \
                         'Tessellation' face sets are"
                    ),
                );
                continue;
            }
            let Some(items) = ref_list(span_text(rep_body, &rep_spans, 3).trim()) else {
                self.loss(
                    "SHAPE_REFERENCE_UNREADABLE",
                    format!("the Items attribute of #{at} is not a list of instance references"),
                );
                continue;
            };
            for item in items {
                if self.stopped {
                    break;
                }
                let Some((item_name, item_body)) = self.resolver.lookup(item) else {
                    self.loss(
                        "SHAPE_REFERENCE_DANGLING",
                        format!("#{item} in the Items of #{at} refers to a missing instance"),
                    );
                    continue;
                };
                if item_name != "IFCTRIANGULATEDFACESET" {
                    self.sampled_loss(
                        "SHAPE_ITEM_NOT_FACE_SET",
                        format!(
                            "an {item_name} item in a tessellation representation is not \
                             read; only IfcTriangulatedFaceSet items are"
                        ),
                    );
                    continue;
                }
                match self.read_face_set(item_body) {
                    Ok(Some(raw)) => {
                        if let Some(body) = self.place_body(
                            id,
                            entity,
                            global_id.clone(),
                            name.clone(),
                            placement,
                            raw,
                        ) {
                            bodies.push(body);
                        }
                    }
                    Ok(None) => {}
                    Err(why) => self.loss(why.code, why.detail),
                }
            }
        }
        if bodies.is_empty() {
            self.sampled_loss(
                "SHAPE_NOT_TESSELLATED",
                "a resolved product carries no readable tessellated body".to_owned(),
            );
            return;
        }
        for body in bodies {
            self.out.vertex_total += body.vertices_mm.len() as u64;
            self.out.triangle_total += body.triangles.len() as u64;
            if self.out.shapes.len() < MAX_SHAPES_LISTED {
                self.out.shapes.push(body);
            } else {
                self.out.shapes_truncated = true;
            }
            self.out.shape_count += 1;
        }
    }

    /// Reads one `IfcTriangulatedFaceSet(Coordinates, Normals, Closed, Triangles, Unit)`
    /// body in file units. `Ok(None)` means the body was refused and the loss is already
    /// recorded.
    fn read_face_set(&mut self, body: &'a str) -> Result<Option<RawBody>, Fail> {
        let Some(spans) = arg_spans(body) else {
            return Err(fail(
                "INSTANCE_ARGS_UNREADABLE",
                "the arguments of a face set do not split into arguments".to_owned(),
            ));
        };
        // IfcTriangulatedFaceSet(Coordinates, Normals, Closed, Triangles, Unit).
        let closed = matches!(strip_dots(span_text(body, &spans, 2).trim()), "T");
        // IfcTriangulatedFaceSet(..., Unit): a per-body unit would rescale the body against
        // the project declaration, and none is interpreted here, so a declared one refuses
        // the body instead of leaving it mis-scaled.
        match span_text(body, &spans, 4).trim() {
            "$" | "" | "*" => {}
            _ => {
                return Err(fail(
                    "FACE_SET_UNIT_NOT_READ",
                    "a face set declares its own Unit, which is not interpreted here; the \
                     body would not be in the project's millimetres"
                        .to_owned(),
                ));
            }
        }
        let Some(coordinates) = ref_of(span_text(body, &spans, 0).trim()) else {
            return Err(fail(
                "SHAPE_COORDINATES_DANGLING",
                "the Coordinates attribute of a face set is not one instance reference".to_owned(),
            ));
        };
        let Some((list_name, list_body)) = self.resolver.lookup(coordinates) else {
            return Err(fail(
                "SHAPE_COORDINATES_DANGLING",
                format!("#{coordinates} in a face set refers to a missing instance"),
            ));
        };
        if list_name != "IFCCARTESIANPOINTLIST3D" {
            return Err(fail(
                "SHAPE_COORDINATES_DANGLING",
                format!("#{coordinates} is a {list_name}, not an IfcCartesianPointList3D"),
            ));
        }
        let Some(list_spans) = arg_spans(list_body) else {
            return Err(fail(
                "INSTANCE_ARGS_UNREADABLE",
                format!("the arguments of #{coordinates} do not split into arguments"),
            ));
        };
        let points_text = span_text(list_body, &list_spans, 0);
        let triangles_text = span_text(body, &spans, 3).trim().to_owned();
        let mut vertices: Vec<[f64; 3]> = Vec::new();
        {
            let budget = self.out.vertex_total;
            let mut sink = |point: [f64; 3]| {
                if budget.saturating_add(vertices.len() as u64) + 1 > MAX_TOTAL_VERTICES as u64 {
                    return false;
                }
                vertices.push(point);
                true
            };
            if let Err(stop) = for_each_point(points_text, &mut sink) {
                return match stop {
                    ScanStop::Malformed => Err(fail(
                        "COORDINATE_LIST_UNREADABLE",
                        format!(
                            "the coordinate list #{coordinates} is not a list of three-real \
                             points"
                        ),
                    )),
                    ScanStop::Budget => {
                        self.stopped = true;
                        Err(fail(
                            "SHAPE_BUDGET_EXCEEDED",
                            format!(
                                "the vertex budget of {MAX_TOTAL_VERTICES} is exhausted; \
                                 the remaining bodies are not read"
                            ),
                        ))
                    }
                };
            }
        }
        let point_count = vertices.len();
        let mut triangles: Vec<[u32; 3]> = Vec::new();
        {
            let budget = self.out.triangle_total;
            let mut bad: Option<u32> = None;
            let mut sink = |triangle: [u32; 3]| {
                if budget.saturating_add(triangles.len() as u64) + 1 > MAX_TOTAL_TRIANGLES as u64 {
                    return false;
                }
                // IFC indices are one-based; zero-based here. An index the vertex list
                // does not hold refuses the whole body, never a crash.
                if triangle
                    .iter()
                    .any(|i| *i == 0 || u64::from(*i) > point_count as u64)
                {
                    bad = Some(triangle.iter().copied().fold(0u32, u32::max));
                    return false;
                }
                triangles.push([triangle[0] - 1, triangle[1] - 1, triangle[2] - 1]);
                true
            };
            if let Err(stop) = for_each_triangle(&triangles_text, &mut sink) {
                return match stop {
                    ScanStop::Malformed => Err(fail(
                        "TRIANGLE_LIST_UNREADABLE",
                        "the triangle list of a face set is not a list of three-index \
                         triangles"
                            .to_owned(),
                    )),
                    // The sink stops either on the budget or on a bad index; the captured
                    // flag says which.
                    ScanStop::Budget => {
                        if let Some(index) = bad {
                            return Err(fail(
                                "TRIANGLE_INDEX_OUT_OF_RANGE",
                                format!(
                                    "a triangle of a face set names index {index}, which \
                                     the vertex list of {point_count} points does not hold"
                                ),
                            ));
                        }
                        self.stopped = true;
                        Err(fail(
                            "SHAPE_BUDGET_EXCEEDED",
                            format!(
                                "the triangle budget of {MAX_TOTAL_TRIANGLES} is exhausted; \
                                 the remaining bodies are not read"
                            ),
                        ))
                    }
                };
            }
        }
        if triangles.is_empty() {
            return Err(fail(
                "TRIANGLE_LIST_UNREADABLE",
                "a face set holds no triangle".to_owned(),
            ));
        }
        Ok(Some(RawBody {
            vertices,
            triangles,
            closed,
        }))
    }

    /// Applies the placement and the unit scale to a raw body and keeps it in millimetres.
    #[allow(clippy::too_many_arguments)]
    fn place_body(
        &mut self,
        id: u64,
        entity: &str,
        global_id: Option<String>,
        name: Option<String>,
        placement: &Frame,
        raw: RawBody,
    ) -> Option<ShapeBody> {
        let unit = self.out.length_unit?;
        let scale = unit.meters_per_unit * 1000.0;
        let mut vertices = Vec::with_capacity(raw.vertices.len());
        let mut bounds = Bounds {
            min: [f32::MAX; 3],
            max: [f32::MIN; 3],
        };
        let clean = |v: f64| (v * scale) as f32 + 0.0;
        for point in &raw.vertices {
            let world = placement.apply(*point);
            let mm = [clean(world[0]), clean(world[1]), clean(world[2])];
            if !mm.iter().all(|v| v.is_finite()) {
                self.loss(
                    "COORDINATE_OVERFLOW",
                    format!(
                        "a vertex of #{id} leaves the finite millimetre range after the \
                         placement and the unit scale"
                    ),
                );
                return None;
            }
            bounds.min[0] = bounds.min[0].min(mm[0]);
            bounds.min[1] = bounds.min[1].min(mm[1]);
            bounds.min[2] = bounds.min[2].min(mm[2]);
            bounds.max[0] = bounds.max[0].max(mm[0]);
            bounds.max[1] = bounds.max[1].max(mm[1]);
            bounds.max[2] = bounds.max[2].max(mm[2]);
            vertices.push(mm);
        }
        Some(ShapeBody {
            instance: id,
            entity: entity.to_owned(),
            global_id,
            name,
            closed: raw.closed,
            vertices_mm: vertices,
            triangles: raw.triangles,
            bounds_mm: bounds,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ElementData, Entity, ExportModel, Limits, Mesh, Pose};
    use beamcraft_model::id::Uuid7;

    fn read_str(text: &str) -> Shapes {
        read(text.as_bytes()).ok().unwrap()
    }

    /// A contributor-original synthetic IFC4 file: one project in millimetres, a site
    /// placement chain, one plate product and a two-triangle body.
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

    #[test]
    fn a_plate_with_an_identity_chain_reads_back_placed() {
        let file = plate_ifc();
        let out = read_str(&file);
        assert_eq!(out.schema_token.as_deref(), Some("IFC4"));
        assert_eq!(
            out.length_unit,
            Some(UnitsReading {
                meters_per_unit: 0.001,
                origin: "project_units",
            })
        );
        assert_eq!(out.product_count, 1);
        assert_eq!(out.shape_count, 1);
        assert_eq!(out.vertex_total, 4);
        assert_eq!(out.triangle_total, 2);
        assert!(out.losses.is_empty(), "{:?}", out.losses);
        let shape = out.shapes.first().unwrap();
        assert_eq!(shape.instance, 20);
        assert_eq!(shape.entity, "IFCPLATE");
        assert_eq!(shape.global_id.as_deref(), Some("1Anr5VMOX0PO8jvHqZabcd"));
        assert_eq!(shape.name.as_deref(), Some("PL-A"));
        assert!(shape.closed);
        assert_eq!(
            shape.vertices_mm.as_slice(),
            &[
                [0.0, 0.0, 0.0],
                [100.0, 0.0, 0.0],
                [100.0, 80.0, 0.0],
                [0.0, 80.0, 0.0]
            ]
        );
        assert_eq!(shape.triangles, vec![[0, 1, 2], [0, 2, 3]]);
        assert_eq!(
            shape.bounds_mm,
            Bounds {
                min: [0.0, 0.0, 0.0],
                max: [100.0, 80.0, 0.0],
            }
        );
        // The same bytes answer with the same shapes.
        assert_eq!(out, read_str(&file));
    }

    /// The product's local placement now rotates 90 degrees about Z (axis Z, ref Y) and
    /// translates by (10, 20, 30).
    fn rotated_ifc() -> String {
        plate_ifc().replace(
            "#21=IFCLOCALPLACEMENT(#11,#12);",
            "#21=IFCLOCALPLACEMENT(#11,#27);\
             \n#27=IFCAXIS2PLACEMENT3D(#28,#29,#30);\
             \n#28=IFCCARTESIANPOINT((10.,20.,30.));\
             \n#29=IFCDIRECTION((0.,0.,1.));\
             \n#30=IFCDIRECTION((0.,1.,0.));",
        )
    }

    #[test]
    fn a_rotated_placement_places_the_vertices() {
        let out = read_str(&rotated_ifc());
        assert!(out.losses.is_empty(), "{:?}", out.losses);
        let shape = out.shapes.first().unwrap();
        // X = (0,1,0) orthogonalized, Y = Z x X = (-1,0,0): the local x axis points along
        // world y, plus the translation (10, 20, 30).
        assert_eq!(
            shape.vertices_mm.as_slice(),
            &[
                [10.0, 20.0, 30.0],
                [10.0, 120.0, 30.0],
                [-70.0, 120.0, 30.0],
                [-70.0, 20.0, 30.0]
            ]
        );
        assert_eq!(
            shape.bounds_mm,
            Bounds {
                min: [-70.0, 20.0, 30.0],
                max: [10.0, 120.0, 30.0],
            }
        );
    }

    #[test]
    fn a_spatial_chain_lifts_the_body() {
        // The site placement lifts to z = 1000; the plate rides on it.
        let file = plate_ifc()
            .replace(
                "#11=IFCLOCALPLACEMENT($,#12);",
                "#11=IFCLOCALPLACEMENT($,#13);",
            )
            .replace(
                "#12=IFCAXIS2PLACEMENT3D(#6,$,$);",
                "#12=IFCAXIS2PLACEMENT3D(#6,$,$);\n\
                 #13=IFCAXIS2PLACEMENT3D(#14,$,$);\n\
                 #14=IFCCARTESIANPOINT((0.,0.,1000.));",
            );
        let out = read_str(&file);
        assert!(out.losses.is_empty(), "{:?}", out.losses);
        let shape = out.shapes.first().unwrap();
        assert!(
            shape.vertices_mm.iter().all(|v| v[2] == 1000.0),
            "{:?}",
            shape.vertices_mm
        );
    }

    #[test]
    fn a_dangling_placement_skips_the_product_with_a_loss() {
        let file = plate_ifc().replace(
            "#21=IFCLOCALPLACEMENT(#11,#12);",
            "#21=IFCLOCALPLACEMENT(#11,#99);",
        );
        let out = read_str(&file);
        assert_eq!(out.product_count, 1);
        assert_eq!(out.shape_count, 0);
        assert!(
            out.losses.iter().any(|l| l.code == "PLACEMENT_UNRESOLVED"),
            "{:?}",
            out.losses
        );
    }

    #[test]
    fn a_looping_placement_chain_is_a_loss_never_a_hang() {
        let file = plate_ifc().replace(
            "#11=IFCLOCALPLACEMENT($,#12);",
            "#11=IFCLOCALPLACEMENT(#21,#12);",
        );
        let out = read_str(&file);
        assert_eq!(out.shape_count, 0);
        assert!(
            out.losses
                .iter()
                .any(|l| l.code == "PLACEMENT_UNRESOLVED" && l.detail.contains("loops")),
            "{:?}",
            out.losses
        );
    }

    #[test]
    fn a_swept_solid_representation_is_a_loss_not_a_crash() {
        let file = plate_ifc().replace(
            "#23=IFCSHAPEREPRESENTATION(#2,'Body','Tessellation',(#24));",
            "#23=IFCSHAPEREPRESENTATION(#2,'Body','SweptSolid',(#24));",
        );
        let out = read_str(&file);
        assert_eq!(out.product_count, 1);
        assert_eq!(out.shape_count, 0);
        assert!(
            out.losses
                .iter()
                .any(|l| l.code == "REPRESENTATION_NOT_TESSELLATED"),
            "{:?}",
            out.losses
        );
    }

    #[test]
    fn an_out_of_range_triangle_index_refuses_the_body() {
        let file = plate_ifc().replace("((1,2,3),(1,3,4))", "((1,2,3),(1,3,9))");
        let out = read_str(&file);
        assert_eq!(out.shape_count, 0);
        assert!(
            out.losses
                .iter()
                .any(|l| l.code == "TRIANGLE_INDEX_OUT_OF_RANGE"),
            "{:?}",
            out.losses
        );
    }

    #[test]
    fn a_declared_face_set_unit_refuses_the_body_with_a_loss() {
        // A per-body Unit would rescale the body against the project declaration; the
        // reader refuses it instead of guessing a scale.
        let file = plate_ifc().replace(
            "#24=IFCTRIANGULATEDFACESET(#25,$,.T.,((1,2,3),(1,3,4)),$);",
            "#24=IFCTRIANGULATEDFACESET(#25,$,.T.,((1,2,3),(1,3,4)),#27);\
             \n#27=IFCSIUNIT(*,.LENGTHUNIT.,.MILLI.,.METRE.);",
        );
        let out = read_str(&file);
        assert_eq!(out.product_count, 1);
        assert_eq!(out.shape_count, 0);
        assert!(
            out.losses
                .iter()
                .any(|l| l.code == "FACE_SET_UNIT_NOT_READ"),
            "{:?}",
            out.losses
        );
    }

    #[test]
    fn an_unreadable_coordinate_list_is_a_loss() {
        let file = plate_ifc().replace(
            "#25=IFCCARTESIANPOINTLIST3D(((0.,0.,0.),(100.,0.,0.),(100.,80.,0.),(0.,80.,0.)));",
            "#25=IFCCARTESIANPOINTLIST3D(((0.,0.,0.),(100.,0.,0.),junk));",
        );
        let out = read_str(&file);
        assert_eq!(out.shape_count, 0);
        assert!(
            out.losses
                .iter()
                .any(|l| l.code == "COORDINATE_LIST_UNREADABLE"),
            "{:?}",
            out.losses
        );
    }

    #[test]
    fn a_fragmented_instance_is_a_loss_never_a_panic() {
        // A point list split over two lines: the second line is not an instance, so the
        // arguments of the instance do not split and the body is refused.
        let file = plate_ifc().replace(
            "#25=IFCCARTESIANPOINTLIST3D(((0.,0.,0.),(100.,0.,0.),(100.,80.,0.),(0.,80.,0.)));",
            "#25=IFCCARTESIANPOINTLIST3D(((0.,0.,0.),\n(100.,0.,0.)));",
        );
        let out = read_str(&file);
        assert_eq!(out.shape_count, 0);
        assert!(
            out.losses
                .iter()
                .any(|l| l.code == "INSTANCE_ARGS_UNREADABLE"),
            "{:?}",
            out.losses
        );
    }

    #[test]
    fn a_file_without_a_si_length_unit_counts_products_but_reads_no_shapes() {
        let file = plate_ifc().replace(
            "#5=IFCSIUNIT(*,.LENGTHUNIT.,.MILLI.,.METRE.);",
            "#5=IFCCONVERSIONBASEDUNIT(*,.LENGTHUNIT.,'INCH',#27);",
        );
        let out = read_str(&file);
        assert_eq!(out.length_unit, None);
        assert_eq!(out.product_count, 1);
        assert_eq!(out.shape_count, 0);
        assert!(
            out.losses
                .iter()
                .any(|l| l.code == "GEOMETRY_WITHOUT_LENGTH_UNIT"),
            "{:?}",
            out.losses
        );
    }

    #[test]
    fn a_repeated_instance_number_disables_the_read() {
        let file = plate_ifc().replace(
            "ENDSEC;\nEND-ISO-10303-21;",
            "#20=IFCWALL('1Anr5VMOX0PO8jvHqZabcd',*,'dup',$,$,$,$,$,$);\n\
             ENDSEC;\nEND-ISO-10303-21;",
        );
        let out = read_str(&file);
        assert_eq!(out.shape_count, 0);
        assert!(
            out.losses
                .iter()
                .any(|l| l.code == "REPEATED_INSTANCE_NUMBER"),
            "{:?}",
            out.losses
        );
        assert!(
            out.losses
                .iter()
                .any(|l| l.code == "REFERENCE_RESOLUTION_DISABLED"),
            "{:?}",
            out.losses
        );
    }

    #[test]
    fn several_data_sections_disable_the_read() {
        let file = plate_ifc().replace(
            "ENDSEC;\nEND-ISO-10303-21;",
            "ENDSEC;\nDATA;\n#99=IFCWALL('1Anr5VMOX0PO8jvHqZabcd',*,'x',$,$,$,$,$,$);\n\
             ENDSEC;\nEND-ISO-10303-21;",
        );
        let out = read_str(&file);
        assert_eq!(out.shape_count, 0);
        assert!(
            out.losses
                .iter()
                .any(|l| l.code == "MULTIPLE_DATA_SECTIONS"),
            "{:?}",
            out.losses
        );
    }

    #[test]
    fn a_degenerate_axis_frame_is_a_loss() {
        let file = plate_ifc().replace(
            "#21=IFCLOCALPLACEMENT(#11,#12);",
            "#21=IFCLOCALPLACEMENT(#11,#27);\
             \n#27=IFCAXIS2PLACEMENT3D(#28,#29,#30);\
             \n#28=IFCCARTESIANPOINT((0.,0.,0.));\
             \n#29=IFCDIRECTION((1.,0.,0.));\
             \n#30=IFCDIRECTION((1.,0.,0.));",
        );
        let out = read_str(&file);
        assert_eq!(out.shape_count, 0);
        assert!(
            out.losses
                .iter()
                .any(|l| l.code == "PLACEMENT_UNRESOLVED" && l.detail.contains("degenerate")),
            "{:?}",
            out.losses
        );
    }

    #[test]
    fn a_metre_file_scales_to_millimetres() {
        let file = plate_ifc().replace(
            "#5=IFCSIUNIT(*,.LENGTHUNIT.,.MILLI.,.METRE.);",
            "#5=IFCSIUNIT(*,.LENGTHUNIT.,$,.METRE.);",
        );
        let out = read_str(&file);
        let shape = out.shapes.first().unwrap();
        assert_eq!(shape.vertices_mm[1], [100000.0, 0.0, 0.0]);
    }

    #[test]
    fn a_long_product_name_is_omitted_with_a_loss() {
        let long = "N".repeat(MAX_NAME_BYTES + 1);
        let file = plate_ifc().replace("'PL-A'", &format!("'{long}'"));
        let out = read_str(&file);
        assert!(out.shapes.first().unwrap().name.is_none());
        assert!(
            out.losses.iter().any(|l| l.code == "PRODUCT_NAME_OMITTED"),
            "{:?}",
            out.losses
        );
    }

    #[test]
    fn an_invalid_global_id_reads_as_none_without_a_loss() {
        let file = plate_ifc().replace("'1Anr5VMOX0PO8jvHqZabcd'", "'not a global id at all'");
        let out = read_str(&file);
        let shape = out.shapes.first().unwrap();
        assert_eq!(shape.global_id, None);
        assert_eq!(out.shape_count, 1);
    }

    #[test]
    fn framing_breaks_stay_refusals() {
        assert_eq!(
            read(b"not a step file\n"),
            Err(ReadError::NotAStepFile(
                "the first line is not ISO-10303-21;"
            ))
        );
    }

    #[test]
    fn the_vertex_budget_stops_the_scan() {
        // A long but readable list parses first; the probe pins the list grammar: the
        // argument is one outer paren over the point tuples.
        let mut list = String::from("(");
        for _ in 0..1000 {
            list.push_str("(1.,2.,3.),");
        }
        list.push_str("(4.,5.,6.))");
        let mut count = 0usize;
        let result = for_each_point(&list, &mut |_| {
            count += 1;
            true
        });
        assert!(result.is_ok(), "the probe list must parse");
        assert_eq!(count, 1001);
        // More points than the budget: the scan stops with the budget loss, and the
        // unread bodies are never read.
        let mut list = String::from("(");
        for _ in 0..=MAX_TOTAL_VERTICES {
            list.push_str("(1.,2.,3.),");
        }
        list.push_str("(4.,5.,6.))");
        let file = plate_ifc().replace(
            "#25=IFCCARTESIANPOINTLIST3D(((0.,0.,0.),(100.,0.,0.),(100.,80.,0.),(0.,80.,0.)));",
            &format!("#25=IFCCARTESIANPOINTLIST3D({list});"),
        );
        let out = read_str(&file);
        assert!(
            out.losses.iter().any(|l| l.code == "SHAPE_BUDGET_EXCEEDED"),
            "{:?}",
            out.losses
        );
        assert_eq!(out.shape_count, 0);
    }

    /// The writer round trip: what `write_ifc` emits, `read` reads back placed.
    #[test]
    fn the_own_export_reads_back_placed() {
        let id = Uuid7::parse("01990000-0000-7000-8000-00000000a001").unwrap();
        let mesh = Mesh {
            points: vec![
                [0.0, 0.0, 0.0],
                [100.0, 0.0, 0.0],
                [100.0, 80.0, 0.0],
                [0.0, 80.0, 10.0],
            ],
            triangles: vec![[0, 1, 2], [0, 2, 3]],
            closed: true,
        };
        let model = ExportModel {
            project_id: id,
            project_name: None,
            revision_unix_ms: 0,
            levels: Vec::new(),
            materials: Vec::new(),
            elements: vec![ElementData {
                id,
                entity: Entity::Plate,
                kind_token: "plate".to_owned(),
                name: "PL-1".to_owned(),
                schema_version: "0.1.0".to_owned(),
                geometry_mode: "exact".to_owned(),
                pose: Some(Pose {
                    translation_mm: [1000.0, 0.0, 0.0],
                    axis: [0.0, 0.0, 1.0],
                    ref_direction: [1.0, 0.0, 0.0],
                }),
                mesh: Some(mesh.clone()),
                section: None,
                level: None,
                material: None,
                profile: None,
                hole_count: None,
                quantities: None,
                declared: None,
                assembly: None,
            }],
            profiles: Vec::new(),
        };
        let (bytes, _) = crate::write_ifc(&model, &Limits::DEFAULT, Vec::new()).unwrap();
        let out = read(&bytes).ok().unwrap();
        assert!(out.losses.is_empty(), "{:?}", out.losses);
        assert_eq!(out.product_count, 1);
        assert_eq!(out.shape_count, 1);
        let shape = out.shapes.first().unwrap();
        assert_eq!(shape.entity, "IFCPLATE");
        assert!(shape.closed);
        assert_eq!(shape.triangles, mesh.triangles);
        // The placement chain (site, building) is identity; the element pose translation
        // is the only offset, so the placed vertices are the local ones plus (1000, 0, 0).
        assert_eq!(
            shape.vertices_mm.as_slice(),
            &[
                [1000.0, 0.0, 0.0],
                [1100.0, 0.0, 0.0],
                [1100.0, 80.0, 0.0],
                [1000.0, 80.0, 10.0]
            ]
        );
        assert_eq!(
            shape.bounds_mm,
            Bounds {
                min: [1000.0, 0.0, 0.0],
                max: [1100.0, 80.0, 10.0],
            }
        );
    }
}

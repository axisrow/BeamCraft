// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! A bounded reader of the *steel members* of a received IFC STEP file (issue #857, slice 1):
//! the `IfcBeam` and `IfcColumn` products whose body is an `IfcExtrudedAreaSolid` over an
//! admitted profile definition.
//!
//! From the file alone it reads, per member, the resolved `IfcLocalPlacement` chain composed
//! with the solid's own `IfcAxis2Placement3D`, the extrusion depth, and the profile: its
//! designation (`ProfileName`) and its dimensions in millimetres, honouring the declared
//! length unit. The admitted profile definitions are the ones BeamCraft can build a parametric
//! or custom section from: `IfcIShapeProfileDef`, `IfcRectangleProfileDef`,
//! `IfcRoundedRectangleProfileDef` (rounding radius zero), `IfcCircleHollowProfileDef`,
//! `IfcArbitraryClosedProfileDef` and `IfcArbitraryProfileDefWithVoids` over `IfcPolyline`
//! curves. Everything else is an explicit per-member loss and the member is skipped, never a
//! guess and never a crash. It reads candidates only: what becomes a native element, which
//! catalogue answers a designation and which losses the import tolerates are decisions of the
//! importer above this crate.
//!
//! Lexically it accepts what [`crate::read`] accepts (CRLF, gaps in instance numbers, blank
//! lines) and refuses the same framing breaks; the placement frames follow
//! [`crate::placement`]. The extrusion must run along the solid position's own Z axis; a
//! skewed direction, a profile-level placement offset and a tapered flange are refused as
//! losses in this slice. The reader is name-driven and positional; the import admits only the
//! studied IFC4 subset ([`Members::schema_recognized`]).

use crate::placement::{
    Frame, Resolver, arg_spans, first_global_id, parse_real, ref_list, ref_of, span_text,
};
use crate::read::{self, Loss, ReadError, UnitsReading, raw_string};
use beamcraft_model::digest::ContentDigest;
use std::collections::{BTreeMap, BTreeSet};

/// Largest number of member candidates kept. It matches the engine's element budget, so a
/// file that reads past it can never be imported as a whole; the reader stops with an
/// explicit truncation instead of keeping a partial list.
pub const MAX_MEMBERS: usize = 65_536;

/// Largest number of losses listed; further losses collapse into the truncation flag.
pub const MAX_LOSSES: usize = 64;

/// Largest total number of points of one custom profile, outer and cavities together; it
/// matches the kernel's own custom-section bound, so a profile that reads here can be built.
pub const MAX_PROFILE_POINTS: usize = 2048;

/// Largest number of cavity polygons of one custom profile.
pub const MAX_PROFILE_CAVITIES: usize = 256;

/// Longest product or profile name kept as a fact; a longer one is omitted as a loss.
const MAX_NAME_BYTES: usize = 256;

/// The tolerance a floating comparison must beat to count as zero.
const EPSILON: f64 = 1e-9;

/// Why one member was refused; the caller records it as a loss and skips the member.
struct Fail {
    code: &'static str,
    detail: String,
}

fn fail(code: &'static str, detail: String) -> Fail {
    Fail { code, detail }
}

/// Beam or column, from the product entity name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemberKind {
    /// An `IfcBeam` product.
    Beam,
    /// An `IfcColumn` product.
    Column,
}

impl MemberKind {
    /// The stable token the engine's member kinds use.
    #[must_use]
    pub const fn token(self) -> &'static str {
        match self {
            Self::Beam => "beam",
            Self::Column => "column",
        }
    }

    /// The STEP entity name of this kind.
    #[must_use]
    pub const fn entity(self) -> &'static str {
        match self {
            Self::Beam => "IFCBEAM",
            Self::Column => "IFCCOLUMN",
        }
    }
}

/// The section of one member, in millimetres, as the file declares it.
#[derive(Debug, Clone, PartialEq)]
pub enum MemberProfile {
    /// An `IfcIShapeProfileDef`: depth `h`, width `b`, web `tw`, flange `tf`, fillet `r`
    /// (zero when the file declares none).
    IShape {
        /// Overall depth (the Y extent).
        h_mm: f64,
        /// Overall width (the X extent).
        b_mm: f64,
        /// Web thickness.
        tw_mm: f64,
        /// Flange thickness.
        tf_mm: f64,
        /// Root fillet radius; zero when absent.
        r_mm: f64,
    },
    /// An `IfcRectangleProfileDef`, or a rounded rectangle with rounding radius zero.
    Rectangle {
        /// The X extent (`XDim`).
        width_mm: f64,
        /// The Y extent (`YDim`).
        height_mm: f64,
    },
    /// An `IfcCircleHollowProfileDef`.
    Chs {
        /// Outer diameter, twice the declared radius.
        diameter_mm: f64,
        /// Wall thickness.
        wall_mm: f64,
    },
    /// An `IfcArbitraryClosedProfileDef` or `IfcArbitraryProfileDefWithVoids` over
    /// `IfcPolyline` curves: the outer polygon and the cavities, in the profile plane's own
    /// coordinates. Closure is implicit; a repeated closing point is the file's business and
    /// the importer's to drop.
    Custom {
        /// The outer polygon.
        outer_mm: Vec<[f64; 2]>,
        /// The cavity polygons.
        cavities_mm: Vec<Vec<[f64; 2]>>,
    },
}

/// The world placement of one member's local frame, in millimetres: the composed
/// `IfcLocalPlacement` chain of the product further composed with the solid position, so a
/// point of the section plane or of the axis at those local coordinates lands at
/// `X*x + Y*y + Z*z + origin`.
#[derive(Debug, Clone, PartialEq)]
pub struct MemberFrame {
    /// The origin of the local frame in world millimetres; the start of the extrusion.
    pub origin_mm: [f64; 3],
    /// The local X direction in world coordinates.
    pub x: [f64; 3],
    /// The local Y direction in world coordinates.
    pub y: [f64; 3],
    /// The local Z direction in world coordinates; the extrusion runs along it.
    pub z: [f64; 3],
}

/// One member candidate read from the file.
#[derive(Debug, Clone, PartialEq)]
pub struct MemberCandidate {
    /// The instance number `#n` of the product.
    pub instance: u64,
    /// The STEP entity name, `IFCBEAM` or `IFCCOLUMN`.
    pub entity: &'static str,
    /// Beam or column, from the entity.
    pub kind: MemberKind,
    /// The product's valid 22-character `IfcGloballyUniqueId`, when its first attribute
    /// decodes as one.
    pub global_id: Option<String>,
    /// The product's `Name` label, when readable and within 256 bytes.
    pub name: Option<String>,
    /// The profile's `ProfileName`, when readable and within 256 bytes; the designation a
    /// catalogue lookup answers.
    pub designation: Option<String>,
    /// The section, in millimetres.
    pub profile: MemberProfile,
    /// The world placement of the member's local frame.
    pub placement: MemberFrame,
    /// The extrusion depth in millimetres; the local axis runs from the origin to
    /// `z * depth_mm`.
    pub depth_mm: f64,
}

/// What one scan read from the file.
#[derive(Debug, Clone, PartialEq)]
pub struct Members {
    /// SHA-256 of the exact bytes scanned.
    pub digest: ContentDigest,
    /// Size of the scanned bytes.
    pub bytes: u64,
    /// The declared `FILE_SCHEMA` token, upper case, for example `IFC4`.
    pub schema_token: Option<String>,
    /// Whether the declared schema is the IFC4 subset this crate writes and studies. The
    /// reader is name-driven and reads outside it; the import admits only the studied
    /// subset, where the attribute positions are pinned.
    pub schema_recognized: bool,
    /// The declared project length unit in metres per file unit, as the study scan
    /// resolves it. Without it no member is read: the millimetre contract cannot be honoured.
    pub length_unit: Option<UnitsReading>,
    /// Beam and column products seen. [`read_for_import`] also counts skipped plates,
    /// assemblies and proxies.
    pub product_count: u64,
    /// The member candidates read, capped at [`MAX_MEMBERS`].
    pub members: Vec<MemberCandidate>,
    /// True when members beyond the cap were skipped; the bytes cannot be imported as a
    /// whole.
    pub members_truncated: bool,
    /// Instances per entity name over the whole file, capped as the study scan caps them.
    /// The import report joins on it, so a delivery whose non-member classes the import
    /// does not read yet is disclosed rather than silent.
    pub entity_names: BTreeMap<String, u64>,
    /// The losses, capped at [`MAX_LOSSES`].
    pub losses: Vec<Loss>,
    /// True when losses beyond the cap were dropped.
    pub losses_truncated: bool,
}

/// The mutable state of one member scan.
struct Scan<'a> {
    resolver: Resolver<'a>,
    out: Members,
    /// The codes whose first occurrence only is listed (the per-product repeats carry no
    /// new information).
    sampled: BTreeSet<&'static str>,
    /// The total profile points read so far, across the outer curve and the cavities of
    /// the member currently being read.
    profile_points: usize,
}

/// Reads the steel member candidates of one received IFC file. Linear in the input size;
/// every allocation is bounded by the module constants. The framing, digest, schema, unit
/// and inventory facts are the study scan's ([`read::inspect`]), so every command answers
/// identically about the same bytes.
pub fn read(bytes: &[u8]) -> Result<Members, ReadError> {
    read_members(bytes, false)
}

/// Reads the same candidates as [`read()`], also accounting for products and features
/// omitted by the editable import. Skipped products do not change member ordinals.
pub fn read_for_import(bytes: &[u8]) -> Result<Members, ReadError> {
    read_members(bytes, true)
}

fn read_members(bytes: &[u8], for_import: bool) -> Result<Members, ReadError> {
    let study = read::inspect(bytes)?;
    // The study scan accepted the bytes as UTF-8 text, so this conversion cannot fail;
    // the unreachable empty fallback would only skip the (already refused) scan.
    let text = core::str::from_utf8(bytes).unwrap_or("");
    let mut indexed = Vec::new();
    let resolver = Resolver::index(text, &mut |code, detail| indexed.push((code, detail)));
    let mut scan = Scan {
        resolver,
        out: Members {
            digest: study.digest,
            bytes: study.bytes,
            schema_token: study.schema_token.clone(),
            schema_recognized: study.schema_recognized,
            length_unit: study.length_unit,
            product_count: 0,
            members: Vec::new(),
            members_truncated: false,
            entity_names: study.entity_names,
            losses: Vec::new(),
            losses_truncated: false,
        },
        sampled: BTreeSet::new(),
        profile_points: 0,
    };
    for (code, detail) in indexed {
        scan.loss(code, detail);
    }
    scan.resolve(for_import);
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

    fn resolve(&mut self, for_import: bool) {
        if !self.resolver.unique() {
            self.loss(
                "REFERENCE_RESOLUTION_DISABLED",
                "instance numbers or DATA sections are not unique enough to resolve \
                 references; no member is read"
                    .to_owned(),
            );
            return;
        }
        let Some(unit) = self.out.length_unit else {
            self.loss(
                "GEOMETRY_WITHOUT_LENGTH_UNIT",
                "the file declares no SI length unit, so no member can be placed in \
                 millimetres; no member is read"
                    .to_owned(),
            );
            return;
        };
        let scale = unit.meters_per_unit * 1000.0;
        let indexed: Vec<(u64, String, &'a str)> = self.resolver.instances().to_vec();
        for &(id, ref name, body) in &indexed {
            let kind = match name.as_str() {
                "IFCBEAM" => MemberKind::Beam,
                "IFCCOLUMN" => MemberKind::Column,
                _ => continue,
            };
            self.out.product_count += 1;
            if self.out.members.len() >= MAX_MEMBERS {
                self.out.members_truncated = true;
                self.loss(
                    "MEMBERS_BEYOND_CAP",
                    format!(
                        "more than {MAX_MEMBERS} members exist; the rest is not read and the \
                         file cannot be imported as a whole"
                    ),
                );
                break;
            }
            match self.member(id, kind, body, scale) {
                Ok(member) => self.out.members.push(member),
                Err(why) => self.loss(why.code, why.detail),
            }
        }
        if for_import {
            self.import_losses(&indexed);
        }
    }

    /// Plates, assemblies and proxies are skipped products. A material assignment or
    /// a fabrication loss does not skip a product. List each affected member once, even with multiple openings.
    fn import_losses(&mut self, indexed: &[(u64, String, &str)]) {
        let mut pending: BTreeSet<_> = self.out.members.iter().map(|m| m.instance).collect();
        let sets = operation_sets(indexed);
        for (id, name, body) in indexed {
            let targets = match name.as_str() {
                "IFCPLATE" => {
                    self.out.product_count += 1;
                    self.loss(
                        "PLATE_NOT_IMPORTED",
                        format!("#{id} (IFCPLATE) and any holes in it are not imported"),
                    );
                    continue;
                }
                "IFCELEMENTASSEMBLY" | "IFCBUILDINGELEMENTPROXY" => {
                    // E01 §2.2 also emits these products. The parts of an assembly
                    // are separate products and keep their own import outcomes.
                    self.out.product_count += 1;
                    let code = if name == "IFCELEMENTASSEMBLY" {
                        "ASSEMBLY_NOT_IMPORTED"
                    } else {
                        "PROXY_NOT_IMPORTED"
                    };
                    self.loss(code, format!("#{id} ({name}) is not imported"));
                    continue;
                }
                "IFCRELASSOCIATESMATERIAL" => {
                    self.loss(
                        "MATERIAL_NOT_IMPORTED",
                        format!(
                            "material assignment #{id} (IFCRELASSOCIATESMATERIAL) is not imported"
                        ),
                    );
                    continue;
                }
                "IFCRELVOIDSELEMENT" => arg_spans(body).and_then(|args| {
                    let host = ref_of(span_text(body, &args, 4))?;
                    let opening = ref_of(span_text(body, &args, 5))?;
                    let (kind, _) = self.resolver.lookup(opening)?;
                    match kind.as_str() {
                        "IFCOPENINGELEMENT" | "IFCOPENINGSTANDARDCASE" | "IFCVOIDINGFEATURE" => {
                            Some(vec![host])
                        }
                        _ => None,
                    }
                }),
                "IFCRELDEFINESBYPROPERTIES" if !sets.is_empty() => {
                    arg_spans(body).and_then(|args| {
                        let set = ref_of(span_text(body, &args, 5))?;
                        if !sets.contains(&set) {
                            return None;
                        }
                        ref_list(span_text(body, &args, 4))
                    })
                }
                _ => continue,
            };
            for id in targets.into_iter().flatten() {
                if pending.remove(&id) {
                    self.loss(
                        "MEMBER_FABRICATION_NOT_IMPORTED",
                        format!("holes or cuts on member #{id} are not imported with the section"),
                    );
                }
            }
        }
    }

    /// Reads one beam or column product into a member candidate, or refuses it with the
    /// loss the caller lists.
    fn member(
        &mut self,
        id: u64,
        kind: MemberKind,
        body: &'a str,
        scale: f64,
    ) -> Result<MemberCandidate, Fail> {
        let entity = kind.entity();
        let Some(spans) = arg_spans(body) else {
            return Err(fail(
                "INSTANCE_ARGS_UNREADABLE",
                format!("the arguments of #{id} do not split into arguments"),
            ));
        };
        // An IfcProduct keeps GlobalId..Representation in attributes 1..7; its
        // Representation attribute is the seventh and its ObjectPlacement the sixth.
        let global_id = first_global_id(span_text(body, &spans, 0).trim());
        let raw_name = raw_string(span_text(body, &spans, 2).trim());
        let name = raw_name.clone().filter(|text| text.len() <= MAX_NAME_BYTES);
        if raw_name.is_some() && name.is_none() {
            self.loss(
                "PRODUCT_NAME_OMITTED",
                format!("the Name of #{id} is longer than {MAX_NAME_BYTES} bytes"),
            );
        }
        let shape_ref = match span_text(body, &spans, 6).trim() {
            "$" | "" => {
                return Err(fail(
                    "MEMBER_BODY_UNREADABLE",
                    format!("#{id} ({entity}) declares no representation"),
                ));
            }
            text => ref_of(text).ok_or_else(|| {
                fail(
                    "MEMBER_BODY_UNREADABLE",
                    format!("the Representation of #{id} ({entity}) is not one instance reference"),
                )
            })?,
        };
        let Some((shape_name, shape_body)) = self.resolver.lookup(shape_ref) else {
            return Err(fail(
                "MEMBER_BODY_UNREADABLE",
                format!("#{shape_ref} in the Representation of #{id} refers to a missing instance"),
            ));
        };
        if shape_name != "IFCPRODUCTDEFINITIONSHAPE" {
            return Err(fail(
                "MEMBER_BODY_UNREADABLE",
                format!("the Representation of #{id} ({entity}) is a {shape_name}"),
            ));
        }
        let shape_spans = arg_spans(shape_body).ok_or_else(|| {
            fail(
                "INSTANCE_ARGS_UNREADABLE",
                format!("the arguments of #{shape_ref} do not split into arguments"),
            )
        })?;
        // IfcProductDefinitionShape(Name, Description, Representations).
        let reps = ref_list(span_text(shape_body, &shape_spans, 2).trim()).ok_or_else(|| {
            fail(
                "MEMBER_BODY_UNREADABLE",
                format!(
                    "the Representations attribute of #{id} is not a list of instance \
                     references"
                ),
            )
        })?;
        for rep in reps {
            let Some((rep_name, rep_body)) = self.resolver.lookup(rep) else {
                self.sampled_loss(
                    "MEMBER_BODY_UNREADABLE",
                    format!("a representation of #{id} refers to a missing instance"),
                );
                continue;
            };
            if rep_name != "IFCSHAPEREPRESENTATION" {
                self.sampled_loss(
                    "MEMBER_BODY_UNREADABLE",
                    format!("a representation of #{id} is a {rep_name}"),
                );
                continue;
            }
            let Some(rep_spans) = arg_spans(rep_body) else {
                self.sampled_loss(
                    "INSTANCE_ARGS_UNREADABLE",
                    format!("the arguments of #{rep} do not split into arguments"),
                );
                continue;
            };
            // IfcShapeRepresentation(Context, RepresentationIdentifier,
            // RepresentationType, Items): only a swept-solid body carries an extruded
            // profile this reader admits.
            let rep_type =
                raw_string(span_text(rep_body, &rep_spans, 2).trim()).unwrap_or_default();
            if rep_type != "SweptSolid" {
                self.sampled_loss(
                    "MEMBER_REPRESENTATION_NOT_SWEPT",
                    format!(
                        "the representation type {rep_type:?} is not read here; only \
                         'SweptSolid' bodies are"
                    ),
                );
                continue;
            }
            let Some(items) = ref_list(span_text(rep_body, &rep_spans, 3).trim()) else {
                self.sampled_loss(
                    "MEMBER_BODY_UNREADABLE",
                    format!("the Items attribute of #{rep} is not a list of instance references"),
                );
                continue;
            };
            for item in items {
                let Some((item_name, item_body)) = self.resolver.lookup(item) else {
                    self.sampled_loss(
                        "MEMBER_BODY_UNREADABLE",
                        format!("an item of #{rep} refers to a missing instance"),
                    );
                    continue;
                };
                if item_name != "IFCEXTRUDEDAREASOLID" {
                    self.sampled_loss(
                        "MEMBER_BODY_NOT_EXTRUDED_SOLID",
                        format!("a {item_name} body is not read; only an IfcExtrudedAreaSolid is"),
                    );
                    continue;
                }
                return self
                    .extruded_solid(id, entity, kind, global_id, name, item, item_body, scale);
            }
        }
        Err(fail(
            "MEMBER_BODY_UNREADABLE",
            format!("#{id} ({entity}) carries no readable swept-solid body"),
        ))
    }

    /// Reads one `IfcExtrudedAreaSolid(SweptArea, Position, ExtrudedDirection, Depth)` into
    /// a member candidate.
    #[allow(clippy::too_many_arguments)]
    fn extruded_solid(
        &mut self,
        id: u64,
        entity: &'static str,
        kind: MemberKind,
        global_id: Option<String>,
        name: Option<String>,
        solid_ref: u64,
        solid_body: &'a str,
        scale: f64,
    ) -> Result<MemberCandidate, Fail> {
        let Some(spans) = arg_spans(solid_body) else {
            return Err(fail(
                "INSTANCE_ARGS_UNREADABLE",
                format!("the arguments of #{solid_ref} do not split into arguments"),
            ));
        };
        // The extrusion must run along the solid position's own Z; a skewed direction
        // would need a section frame this slice does not build.
        let direction = match ref_of(span_text(solid_body, &spans, 2).trim()) {
            Some(at) => self.direction(at)?,
            None => {
                return Err(fail(
                    "EXTRUSION_NOT_ALONG_Z",
                    format!("the ExtrudedDirection of #{solid_ref} is not one instance reference"),
                ));
            }
        };
        if direction[0].abs() > EPSILON || direction[1].abs() > EPSILON || direction[2] <= 0.0 {
            return Err(fail(
                "EXTRUSION_NOT_ALONG_Z",
                format!(
                    "the ExtrudedDirection of #{solid_ref} is ({:e},{:e},{:e}); only the \
                     position's own +Z extrudes here",
                    direction[0], direction[1], direction[2]
                ),
            ));
        }
        let depth = match parse_real(span_text(solid_body, &spans, 3).trim()) {
            Some(value) if value > 0.0 => value,
            _ => {
                return Err(fail(
                    "EXTRUSION_DEPTH_UNREADABLE",
                    format!("the Depth of #{solid_ref} is not a positive real number"),
                ));
            }
        };
        let area_ref = ref_of(span_text(solid_body, &spans, 0).trim()).ok_or_else(|| {
            fail(
                "PROFILE_NOT_ADMITTED",
                format!("the SweptArea of #{solid_ref} is not one instance reference"),
            )
        })?;
        let Some((area_name, area_body)) = self.resolver.lookup(area_ref) else {
            return Err(fail(
                "PROFILE_NOT_ADMITTED",
                format!(
                    "#{area_ref} in the SweptArea of #{solid_ref} refers to a missing instance"
                ),
            ));
        };
        self.profile_points = 0;
        let (profile, designation) = self
            .profile(id, area_ref, &area_name, area_body, scale)
            .map_err(|why| fail(why.code, format!("#{id} ({entity}): {}", why.detail)))?;
        // The member's local frame is the product's placement chain composed with the
        // solid position. A `$` on either side is the identity.
        let solid_frame = match span_text(solid_body, &spans, 1).trim() {
            "$" | "" | "*" => Frame::identity(),
            text => match ref_of(text).map(|at| self.resolver.axis_placement_frame(at)) {
                Some(Ok(frame)) => frame,
                Some(Err(why)) => {
                    return Err(fail(
                        "MEMBER_PLACEMENT_UNRESOLVED",
                        format!("#{id} ({entity}): the solid position: {why}"),
                    ));
                }
                None => {
                    return Err(fail(
                        "MEMBER_PLACEMENT_UNREADABLE",
                        format!(
                            "the Position of the solid of #{id} ({entity}) is neither $ nor \
                             one instance reference"
                        ),
                    ));
                }
            },
        };
        let placement = match self.product_placement(id, entity)? {
            Some(frame) => frame.compose(&solid_frame),
            None => solid_frame,
        };
        Ok(MemberCandidate {
            instance: id,
            entity,
            kind,
            global_id,
            name,
            designation,
            profile,
            placement: placed_mm(&placement, scale),
            depth_mm: depth * scale,
        })
    }

    /// The composed world frame of the product's `ObjectPlacement` attribute, or `None`
    /// when the attribute is `$` (the identity). The attribute is the sixth of the product.
    fn product_placement(&mut self, id: u64, entity: &str) -> Result<Option<Frame>, Fail> {
        let Some((_, body)) = self.resolver.lookup(id) else {
            return Err(fail(
                "MEMBER_PLACEMENT_UNREADABLE",
                format!("#{id} is no longer indexed"),
            ));
        };
        let Some(spans) = arg_spans(body) else {
            return Err(fail(
                "INSTANCE_ARGS_UNREADABLE",
                format!("the arguments of #{id} do not split into arguments"),
            ));
        };
        match span_text(body, &spans, 5).trim() {
            "$" | "" => Ok(None),
            text => match ref_of(text).map(|at| self.resolver.frame_of(at, &mut Vec::new())) {
                Some(Ok(frame)) => Ok(Some(frame)),
                Some(Err(why)) => Err(fail(
                    "MEMBER_PLACEMENT_UNRESOLVED",
                    format!("#{id} ({entity}): the ObjectPlacement: {why}"),
                )),
                None => Err(fail(
                    "MEMBER_PLACEMENT_UNREADABLE",
                    format!(
                        "the ObjectPlacement of #{id} ({entity}) is neither $ nor one \
                         instance reference"
                    ),
                )),
            },
        }
    }

    /// The two or three reals of an `IfcDirection` at `#at`.
    fn direction(&self, at: u64) -> Result<[f64; 3], Fail> {
        let Some((name, body)) = self.resolver.lookup(at) else {
            return Err(fail(
                "EXTRUSION_NOT_ALONG_Z",
                format!("#{at} in an ExtrudedDirection refers to a missing instance"),
            ));
        };
        if name != "IFCDIRECTION" {
            return Err(fail(
                "EXTRUSION_NOT_ALONG_Z",
                format!("#{at} in an ExtrudedDirection is a {name}"),
            ));
        }
        let Some(spans) = arg_spans(body) else {
            return Err(fail(
                "INSTANCE_ARGS_UNREADABLE",
                format!("the arguments of #{at} do not split into arguments"),
            ));
        };
        let raw = span_text(body, &spans, 0);
        let Some(inner) = raw
            .trim()
            .strip_prefix('(')
            .and_then(|rest| rest.strip_suffix(')'))
        else {
            return Err(fail(
                "EXTRUSION_NOT_ALONG_Z",
                format!("the ExtrudedDirection #{at} is not a list of real numbers"),
            ));
        };
        let mut parts = inner.split(',');
        let mut read = || -> Option<f64> { parts.next().and_then(parse_real) };
        let Some(x) = read() else {
            return Err(fail(
                "EXTRUSION_NOT_ALONG_Z",
                format!("the ExtrudedDirection #{at} is not a list of real numbers"),
            ));
        };
        let Some(y) = read() else {
            return Err(fail(
                "EXTRUSION_NOT_ALONG_Z",
                format!("the ExtrudedDirection #{at} is not a list of real numbers"),
            ));
        };
        let z = match parts.next() {
            None => 0.0,
            Some(text) => {
                if parts.next().is_some() {
                    return Err(fail(
                        "EXTRUSION_NOT_ALONG_Z",
                        format!("the ExtrudedDirection #{at} holds more than three reals"),
                    ));
                }
                match parse_real(text) {
                    Some(value) => value,
                    None => {
                        return Err(fail(
                            "EXTRUSION_NOT_ALONG_Z",
                            format!("the ExtrudedDirection #{at} is not a list of real numbers"),
                        ));
                    }
                }
            }
        };
        Ok([x, y, z])
    }

    /// The profile of one swept area: its shape and its designation (`ProfileName`), in
    /// millimetres.
    fn profile(
        &mut self,
        member_id: u64,
        area_ref: u64,
        area_name: &str,
        area_body: &'a str,
        scale: f64,
    ) -> Result<(MemberProfile, Option<String>), Fail> {
        let Some(spans) = arg_spans(area_body) else {
            return Err(fail(
                "INSTANCE_ARGS_UNREADABLE",
                format!("the arguments of #{area_ref} do not split into arguments"),
            ));
        };
        // IfcProfileDef(ProfileType, ProfileName).
        let designation = match raw_string(span_text(area_body, &spans, 1).trim()) {
            Some(text) if text.len() <= MAX_NAME_BYTES => Some(text),
            Some(_) => {
                self.loss(
                    "PROFILE_NAME_OMITTED",
                    format!("the ProfileName of #{area_ref} is longer than {MAX_NAME_BYTES} bytes"),
                );
                None
            }
            None => None,
        };
        // A parameterized profile dimension in millimetres: a bare positive real at `at`,
        // scaled from the declared unit.
        let dim = |body: &str, spans: &[(usize, usize)], at: usize, what: &'static str| {
            parse_real(span_text(body, spans, at).trim())
                .filter(|value| *value > 0.0)
                .map(|value| value * scale)
                .ok_or_else(|| {
                    fail(
                        "PROFILE_DIMENSION_UNREADABLE",
                        format!("the {what} of #{area_ref} is not a positive real number"),
                    )
                })
        };
        // A bare optional real at `at`, in file units: `$`, an empty text and an
        // out-of-range position are all the absence the schema means by OPTIONAL. A
        // caller that reads a length multiplies by the unit scale itself; the flange
        // slope is dimensionless.
        let opt_real = |body: &str, spans: &[(usize, usize)], at: usize| -> Option<f64> {
            let text = span_text(body, spans, at).trim();
            if text == "$" || text.is_empty() {
                return None;
            }
            parse_real(text)
        };
        let profile = match area_name {
            "IFCISHAPEPROFILEDEF" => {
                // IfcParameterizedProfileDef adds Position at 2; then OverallWidth(3),
                // OverallDepth(4), WebThickness(5), FlangeThickness(6), FilletRadius(7),
                // FlangeEdgeRadius(8), FlangeSlope(9). A tapered flange or a rounded edge
                // is geometry the admitted I-shape does not have: refused, not flattened.
                self.profile_position(area_body, &spans, 2)?;
                let slope = opt_real(area_body, &spans, 9).unwrap_or(0.0);
                if slope.abs() > EPSILON {
                    return Err(fail(
                        "PROFILE_SLOPE_UNSUPPORTED",
                        format!("the FlangeSlope of #{area_ref} is not zero"),
                    ));
                }
                let edge = opt_real(area_body, &spans, 8).unwrap_or(0.0);
                if edge.abs() > EPSILON {
                    return Err(fail(
                        "PROFILE_EDGE_RADIUS_UNSUPPORTED",
                        format!("the FlangeEdgeRadius of #{area_ref} is not zero"),
                    ));
                }
                let b = dim(area_body, &spans, 3, "OverallWidth")?;
                let h = dim(area_body, &spans, 4, "OverallDepth")?;
                let tw = dim(area_body, &spans, 5, "WebThickness")?;
                let tf = dim(area_body, &spans, 6, "FlangeThickness")?;
                // A missing fillet radius is a sharp corner, which the admitted
                // parametric section represents exactly. parse_real refuses non-finite
                // values, so a negative radius is the only refusal here.
                let r = opt_real(area_body, &spans, 7).unwrap_or(0.0);
                if r < 0.0 {
                    return Err(fail(
                        "PROFILE_DIMENSION_UNREADABLE",
                        format!("the FilletRadius of #{area_ref} is not a non-negative real"),
                    ));
                }
                MemberProfile::IShape {
                    h_mm: h,
                    b_mm: b,
                    tw_mm: tw,
                    tf_mm: tf,
                    r_mm: r * scale,
                }
            }
            "IFCRECTANGLEPROFILEDEF" => {
                self.profile_position(area_body, &spans, 2)?;
                // XDim(3), YDim(4).
                let width = dim(area_body, &spans, 3, "XDim")?;
                let height = dim(area_body, &spans, 4, "YDim")?;
                MemberProfile::Rectangle {
                    width_mm: width,
                    height_mm: height,
                }
            }
            "IFCROUNDEDRECTANGLEPROFILEDEF" => {
                self.profile_position(area_body, &spans, 2)?;
                // XDim(3), YDim(4), RoundingRadius(5). Only the sharp rectangle is
                // admitted: a real rounding radius is refused, not approximated.
                let rounding = opt_real(area_body, &spans, 5).unwrap_or(0.0);
                if rounding > EPSILON {
                    return Err(fail(
                        "PROFILE_ROUNDING_UNSUPPORTED",
                        format!("the RoundingRadius of #{area_ref} is not zero"),
                    ));
                }
                let width = dim(area_body, &spans, 3, "XDim")?;
                let height = dim(area_body, &spans, 4, "YDim")?;
                MemberProfile::Rectangle {
                    width_mm: width,
                    height_mm: height,
                }
            }
            "IFCCIRCLEHOLLOWPROFILEDEF" => {
                self.profile_position(area_body, &spans, 2)?;
                // Radius(3), WallThickness(4).
                let radius = dim(area_body, &spans, 3, "Radius")?;
                let wall = dim(area_body, &spans, 4, "WallThickness")?;
                MemberProfile::Chs {
                    diameter_mm: radius * 2.0,
                    wall_mm: wall,
                }
            }
            "IFCARBITRARYCLOSEDPROFILEDEF" => {
                // IfcArbitraryClosedProfileDef extends IfcProfileDef directly: no
                // Position attribute; OuterCurve(2).
                let outer = self.polyline(
                    member_id,
                    area_ref,
                    span_text(area_body, &spans, 2).trim(),
                    scale,
                )?;
                MemberProfile::Custom {
                    outer_mm: outer,
                    cavities_mm: Vec::new(),
                }
            }
            "IFCARBITRARYPROFILEDEFWITHVOIDS" => {
                // OuterCurve(2), InnerCurves(3).
                let outer = self.polyline(
                    member_id,
                    area_ref,
                    span_text(area_body, &spans, 2).trim(),
                    scale,
                )?;
                let curves = ref_list(span_text(area_body, &spans, 3).trim()).ok_or_else(|| {
                    fail(
                        "PROFILE_CURVE_UNREADABLE",
                        format!(
                            "the InnerCurves of #{area_ref} is not a list of instance references"
                        ),
                    )
                })?;
                if curves.len() > MAX_PROFILE_CAVITIES {
                    return Err(fail(
                        "PROFILE_CURVE_TOO_LONG",
                        format!(
                            "#{area_ref} declares {} cavities; more than \
                             {MAX_PROFILE_CAVITIES} is not read here",
                            curves.len()
                        ),
                    ));
                }
                let mut cavities = Vec::new();
                for curve in curves {
                    let points =
                        self.polyline(member_id, area_ref, format!("#{curve}").as_str(), scale)?;
                    cavities.push(points);
                }
                MemberProfile::Custom {
                    outer_mm: outer,
                    cavities_mm: cavities,
                }
            }
            other => {
                return Err(fail(
                    "PROFILE_NOT_ADMITTED",
                    format!("the profile of #{area_ref} is a {other}, which is not admitted here"),
                ));
            }
        };
        Ok((profile, designation))
    }

    /// The profile-level `Position` of a parameterized profile at argument `at`: `$` is
    /// accepted, and so is a reference to an `IfcAxis2Placement2D` at the origin with the
    /// default axes. Anything else shifts or rotates the section against the axis, which
    /// this slice does not carry: refused, not baked in.
    fn profile_position(
        &mut self,
        area_body: &str,
        spans: &[(usize, usize)],
        at: usize,
    ) -> Result<(), Fail> {
        let text = span_text(area_body, spans, at).trim();
        if text == "$" || text.is_empty() {
            return Ok(());
        }
        let Some(at) = ref_of(text) else {
            return Err(fail(
                "PROFILE_POSITION_UNSUPPORTED",
                "the profile Position is neither $ nor one instance reference".to_owned(),
            ));
        };
        let Some((name, body)) = self.resolver.lookup(at) else {
            return Err(fail(
                "PROFILE_POSITION_UNSUPPORTED",
                format!("the profile Position #{at} refers to a missing instance"),
            ));
        };
        if name != "IFCAXIS2PLACEMENT2D" {
            return Err(fail(
                "PROFILE_POSITION_UNSUPPORTED",
                format!("the profile Position #{at} is a {name}"),
            ));
        }
        let Some(spans) = arg_spans(body) else {
            return Err(fail(
                "INSTANCE_ARGS_UNREADABLE",
                format!("the arguments of #{at} do not split into arguments"),
            ));
        };
        // IfcAxis2Placement2D(Location, Axis, RefDirection): identity at the origin with
        // the default axes. The location is a point, the two directions are directions;
        // each accepts `$` as its default.
        let two_reals = |body: &str, what: &'static str| -> Result<(f64, f64), Fail> {
            let Some(spans) = arg_spans(body) else {
                return Err(fail(
                    "INSTANCE_ARGS_UNREADABLE",
                    "the arguments of a profile Position attribute do not split".to_owned(),
                ));
            };
            let raw = span_text(body, &spans, 0).trim();
            let Some(inner) = raw
                .strip_prefix('(')
                .and_then(|rest| rest.strip_suffix(')'))
            else {
                return Err(fail(
                    "PROFILE_POSITION_UNSUPPORTED",
                    format!("the profile Position {what} is not a list of real numbers"),
                ));
            };
            let mut parts = inner.split(',');
            let mut read = || parts.next().and_then(parse_real);
            let (Some(x), Some(y)) = (read(), read()) else {
                return Err(fail(
                    "PROFILE_POSITION_UNSUPPORTED",
                    format!("the profile Position {what} is not a two-real value"),
                ));
            };
            Ok((x, y))
        };
        let location_ok = match span_text(body, &spans, 0).trim() {
            "$" | "" => true,
            text => {
                let Some(point) = ref_of(text) else {
                    return Err(fail(
                        "PROFILE_POSITION_UNSUPPORTED",
                        "the profile Position location is not one instance reference".to_owned(),
                    ));
                };
                let Some((name, point_body)) = self.resolver.lookup(point) else {
                    return Err(fail(
                        "PROFILE_POSITION_UNSUPPORTED",
                        format!("the profile Position point #{point} refers to a missing instance"),
                    ));
                };
                if name != "IFCCARTESIANPOINT" {
                    return Err(fail(
                        "PROFILE_POSITION_UNSUPPORTED",
                        format!("the profile Position point #{point} is a {name}"),
                    ));
                }
                let (x, y) = two_reals(point_body, "location")?;
                x.abs() <= EPSILON && y.abs() <= EPSILON
            }
        };
        let direction_default = |text: &str, default: [f64; 2]| -> Result<bool, Fail> {
            match text.trim() {
                "$" | "" => Ok(true),
                text => {
                    let Some(at) = ref_of(text) else {
                        return Err(fail(
                            "PROFILE_POSITION_UNSUPPORTED",
                            "a profile Position direction is not one instance reference".to_owned(),
                        ));
                    };
                    let Some((name, direction_body)) = self.resolver.lookup(at) else {
                        return Err(fail(
                            "PROFILE_POSITION_UNSUPPORTED",
                            format!(
                                "the profile Position direction #{at} refers to a missing instance"
                            ),
                        ));
                    };
                    if name != "IFCDIRECTION" {
                        return Err(fail(
                            "PROFILE_POSITION_UNSUPPORTED",
                            format!("the profile Position direction #{at} is a {name}"),
                        ));
                    }
                    let (x, y) = two_reals(direction_body, "direction")?;
                    Ok((x - default[0]).abs() <= EPSILON && (y - default[1]).abs() <= EPSILON)
                }
            }
        };
        let axis = span_text(body, &spans, 1).trim();
        let axis_ok = direction_default(axis, [0.0, 1.0])?;
        let ref_direction = span_text(body, &spans, 2).trim();
        let ref_ok = direction_default(ref_direction, [1.0, 0.0])?;
        if location_ok && axis_ok && ref_ok {
            Ok(())
        } else {
            Err(fail(
                "PROFILE_POSITION_UNSUPPORTED",
                format!("the profile Position #{at} is not the identity placement"),
            ))
        }
    }

    /// The points of the `IfcPolyline` at the reference text `reference`, as `[x, y]`
    /// pairs in millimetres. A third coordinate must be zero. The member's own
    /// `member_id` and the profile's `area_ref` name the loss.
    fn polyline(
        &mut self,
        member_id: u64,
        area_ref: u64,
        reference: &str,
        scale: f64,
    ) -> Result<Vec<[f64; 2]>, Fail> {
        let Some(at) = ref_of(reference) else {
            return Err(fail(
                "PROFILE_CURVE_UNREADABLE",
                format!("the outer curve of #{area_ref} is not one instance reference"),
            ));
        };
        let Some((name, body)) = self.resolver.lookup(at) else {
            return Err(fail(
                "PROFILE_CURVE_UNREADABLE",
                format!("the curve #{at} of #{area_ref} refers to a missing instance"),
            ));
        };
        if name != "IFCPOLYLINE" {
            return Err(fail(
                "PROFILE_CURVE_UNREADABLE",
                format!("the curve #{at} of #{area_ref} is a {name}; only an IfcPolyline is"),
            ));
        }
        let Some(spans) = arg_spans(body) else {
            return Err(fail(
                "INSTANCE_ARGS_UNREADABLE",
                format!("the arguments of #{at} do not split into arguments"),
            ));
        };
        let points = ref_list(span_text(body, &spans, 0).trim()).ok_or_else(|| {
            fail(
                "PROFILE_CURVE_UNREADABLE",
                format!("the Points of the curve #{at} is not a list of instance references"),
            )
        })?;
        let mut out = Vec::new();
        for point_ref in points {
            if self.profile_points >= MAX_PROFILE_POINTS {
                return Err(fail(
                    "PROFILE_CURVE_TOO_LONG",
                    format!(
                        "the curve of #{area_ref} of member #{member_id} holds more than \
                         {MAX_PROFILE_POINTS} points, which no custom section can be built from"
                    ),
                ));
            }
            let Some((name, body)) = self.resolver.lookup(point_ref) else {
                return Err(fail(
                    "PROFILE_CURVE_UNREADABLE",
                    format!("#{point_ref} in the curve #{at} refers to a missing instance"),
                ));
            };
            if name != "IFCCARTESIANPOINT" {
                return Err(fail(
                    "PROFILE_CURVE_UNREADABLE",
                    format!("#{point_ref} in the curve #{at} is a {name}"),
                ));
            }
            let Some(spans) = arg_spans(body) else {
                return Err(fail(
                    "INSTANCE_ARGS_UNREADABLE",
                    format!("the arguments of #{point_ref} do not split into arguments"),
                ));
            };
            let raw = span_text(body, &spans, 0).trim();
            let Some(inner) = raw
                .strip_prefix('(')
                .and_then(|rest| rest.strip_suffix(')'))
            else {
                return Err(fail(
                    "PROFILE_CURVE_UNREADABLE",
                    format!("the point #{point_ref} is not a list of real numbers"),
                ));
            };
            let mut parts = inner.split(',');
            let mut read = || parts.next().and_then(parse_real);
            let (Some(x), Some(y)) = (read(), read()) else {
                return Err(fail(
                    "PROFILE_CURVE_UNREADABLE",
                    format!("the point #{point_ref} is not a two-real point"),
                ));
            };
            if let Some(text) = parts.next()
                && parse_real(text).is_none_or(|z| z.abs() > EPSILON)
            {
                return Err(fail(
                    "PROFILE_CURVE_UNREADABLE",
                    format!("the point #{point_ref} is not in the section plane"),
                ));
            }
            out.push([x * scale, y * scale]);
            self.profile_points += 1;
        }
        if out.len() < 3 {
            return Err(fail(
                "PROFILE_CURVE_UNREADABLE",
                format!(
                    "the curve #{at} of #{area_ref} holds {} points; a closed outline needs \
                     at least three",
                    out.len()
                ),
            ));
        }
        Ok(out)
    }
}

/// In BeamCraft exports only plates have HoleCount. A current member quantity computed
/// with the cut algorithm identifies holes or cuts, without distinguishing the two.
/// Match the writer's known v2 marker only. Join by STEP references in passes so forward
/// references and shared sets cost one scan per entity kind. Intact members also have a
/// tessellation alongside their section.
fn operation_sets(indexed: &[(u64, String, &str)]) -> BTreeSet<u64> {
    let mut current = BTreeSet::new();
    let mut operated = BTreeSet::new();
    for (id, name, body) in indexed {
        if name != "IFCPROPERTYSINGLEVALUE" {
            continue;
        }
        let Some(args) = arg_spans(body) else {
            continue;
        };
        let key = span_text(body, &args, 0).trim();
        let value = span_text(body, &args, 2).trim();
        if key == "'VolumeStatus'" && value == "IFCLABEL('current')" {
            current.insert(*id);
        } else if key == "'QuantityAlgorithm'"
            && value == "IFCTEXT('kernel-a03-plane-cut-volume/2;ops-signed;tolerance-policy-4')"
        {
            operated.insert(*id);
        }
    }
    let mut sets = BTreeSet::new();
    if operated.is_empty() {
        return sets;
    }
    for (id, name, body) in indexed {
        if name == "IFCPROPERTYSET"
            && let Some(args) = arg_spans(body)
            && span_text(body, &args, 2).trim() == "'BeamCraft_Element'"
            && let Some(properties) = ref_list(span_text(body, &args, 4))
            && properties.iter().any(|p| current.contains(p))
            && properties.iter().any(|p| operated.contains(p))
        {
            sets.insert(*id);
        }
    }
    sets
}

/// Scales a resolved frame into millimetres: the translation follows the unit scale, the
/// direction columns are unitless.
fn placed_mm(frame: &Frame, scale: f64) -> MemberFrame {
    MemberFrame {
        origin_mm: [frame.t[0] * scale, frame.t[1] * scale, frame.t[2] * scale],
        x: frame.x,
        y: frame.y,
        z: frame.z,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    fn read_str(text: &str) -> Members {
        read(text.as_bytes()).ok().unwrap()
    }

    /// A contributor-original synthetic IFC4 file: one project in millimetres, one column
    /// over an I-shape profile with the designation `HEA200`, identity placement.
    fn member_file(body: &str) -> String {
        [
            "ISO-10303-21;",
            "HEADER;",
            "FILE_DESCRIPTION(('synthetic members file'),'2;1');",
            "FILE_NAME('steel.ifc','2026-12-21T00:00:00',('study'),('apibim'),'none',\
             'beamcraft member tests','');",
            "FILE_SCHEMA(('IFC4'));",
            "ENDSEC;",
            "DATA;",
            "#1=IFCPROJECT('0YvucVMOX9kw8jhtQ9abcd',*,$,$,$,$,$,(#2),#3);",
            "#2=IFCGEOMETRICREPRESENTATIONCONTEXT($,'Model',3,1.E-05,#4,$);",
            "#3=IFCUNITASSIGNMENT((#5));",
            "#4=IFCAXIS2PLACEMENT3D(#6,$,$);",
            "#5=IFCSIUNIT(*,.LENGTHUNIT.,.MILLI.,.METRE.);",
            "#6=IFCCARTESIANPOINT((0.,0.,0.));",
            body,
            "ENDSEC;",
            "END-ISO-10303-21;",
            "",
        ]
        .join("\n")
    }

    /// One column over an I-shape profile: identity placement, 3000 mm deep.
    fn icolumn() -> String {
        member_file(
            "#20=IFCCOLUMN('1Anr5VMOX0PO8jvHqZabcd',*,'C-1',$,$,#21,#22,$,.NOTDEFINED.);\n\
             #21=IFCLOCALPLACEMENT($,#23);\n\
             #22=IFCPRODUCTDEFINITIONSHAPE($,$,(#24));\n\
             #23=IFCAXIS2PLACEMENT3D(#6,$,$);\n\
             #24=IFCSHAPEREPRESENTATION(#2,'Body','SweptSolid',(#25));\n\
             #25=IFCEXTRUDEDAREASOLID(#26,$,#27,3000.);\n\
             #26=IFCISHAPEPROFILEDEF(.AREA.,'HEA200',#28,200.,190.,6.5,10.,8.);\n\
             #28=IFCAXIS2PLACEMENT2D(#29,$);\n\
             #29=IFCCARTESIANPOINT((0.,0.));\n\
             #27=IFCDIRECTION((0.,0.,1.));",
        )
    }

    #[test]
    fn a_column_over_an_i_shape_reads_with_its_designation_and_dimensions() {
        let file = icolumn();
        let out = read_str(&file);
        assert_eq!(out.schema_token.as_deref(), Some("IFC4"));
        assert!(out.schema_recognized);
        assert_eq!(
            out.length_unit,
            Some(UnitsReading {
                meters_per_unit: 0.001,
                origin: "project_units",
            })
        );
        assert_eq!(out.product_count, 1);
        assert_eq!(out.members.len(), 1);
        let member = out.members.first().unwrap();
        assert_eq!(member.instance, 20);
        assert_eq!(member.entity, "IFCCOLUMN");
        assert_eq!(member.kind, MemberKind::Column);
        assert_eq!(member.global_id.as_deref(), Some("1Anr5VMOX0PO8jvHqZabcd"));
        assert_eq!(member.name.as_deref(), Some("C-1"));
        assert_eq!(member.designation.as_deref(), Some("HEA200"));
        assert_eq!(
            member.profile,
            MemberProfile::IShape {
                h_mm: 190.0,
                b_mm: 200.0,
                tw_mm: 6.5,
                tf_mm: 10.0,
                r_mm: 8.0,
            }
        );
        assert!((member.depth_mm - 3000.0).abs() < 1e-9);
        assert_eq!(member.placement.origin_mm, [0.0; 3]);
        assert_eq!(member.placement.z, [0.0, 0.0, 1.0]);
        assert_eq!(member.placement.x, [1.0, 0.0, 0.0]);
        assert!(out.losses.is_empty(), "{:?}", out.losses);
        assert_eq!(out.entity_names.get("IFCCOLUMN"), Some(&1));
        // The same bytes answer with the same members.
        assert_eq!(out, read_str(&file));
    }

    #[test]
    fn a_rotated_beam_places_its_local_frame() {
        let file = member_file(
            "#20=IFCBEAM('2Bnr5VMOX0PO8jvHqZabcd',*,'B-1',$,$,#21,#22,$,.NOTDEFINED.);\n\
             #21=IFCLOCALPLACEMENT($,#23);\n\
             #22=IFCPRODUCTDEFINITIONSHAPE($,$,(#24));\n\
             #23=IFCAXIS2PLACEMENT3D(#30,#31,#32);\n\
             #24=IFCSHAPEREPRESENTATION(#2,'Body','SweptSolid',(#25));\n\
             #25=IFCEXTRUDEDAREASOLID(#26,$,#27,2500.);\n\
             #26=IFCISHAPEPROFILEDEF(.AREA.,'IPE300',$,150.,300.,7.1,10.7,$);\n\
             #27=IFCDIRECTION((0.,0.,1.));\n\
             #30=IFCCARTESIANPOINT((10.,20.,30.));\n\
             #31=IFCDIRECTION((0.,0.,1.));\n\
             #32=IFCDIRECTION((0.,1.,0.));",
        );
        let out = read_str(&file);
        assert!(out.losses.is_empty(), "{:?}", out.losses);
        let member = out.members.first().unwrap();
        assert_eq!(member.kind, MemberKind::Beam);
        assert_eq!(member.entity, "IFCBEAM");
        // X = (0,1,0) orthogonalized, Y = Z x X = (-1,0,0): the section's local x points
        // along world y, and the placement origin carries the translation.
        assert_eq!(member.placement.origin_mm, [10.0, 20.0, 30.0]);
        assert_eq!(member.placement.x, [0.0, 1.0, 0.0]);
        assert_eq!(member.placement.y, [-1.0, 0.0, 0.0]);
        assert_eq!(member.placement.z, [0.0, 0.0, 1.0]);
        // A fillet radius the file omits is a sharp corner.
        assert_eq!(
            member.profile,
            MemberProfile::IShape {
                h_mm: 300.0,
                b_mm: 150.0,
                tw_mm: 7.1,
                tf_mm: 10.7,
                r_mm: 0.0,
            }
        );
    }

    #[test]
    fn a_placed_solid_position_composes_with_the_product_chain() {
        // The product placement lifts to z = 1000; the solid position shifts its section
        // plane by (5, 0, 0) in the product's local frame.
        let file = member_file(
            "#20=IFCCOLUMN('1Anr5VMOX0PO8jvHqZabcd',*,'C-2',$,$,#21,#22,$,.NOTDEFINED.);\n\
             #21=IFCLOCALPLACEMENT($,#40);\n\
             #22=IFCPRODUCTDEFINITIONSHAPE($,$,(#24));\n\
             #40=IFCAXIS2PLACEMENT3D(#41,$,$);\n\
             #41=IFCCARTESIANPOINT((0.,0.,1000.));\n\
             #24=IFCSHAPEREPRESENTATION(#2,'Body','SweptSolid',(#25));\n\
             #25=IFCEXTRUDEDAREASOLID(#26,#42,#27,500.);\n\
             #42=IFCAXIS2PLACEMENT3D(#43,$,$);\n\
             #43=IFCCARTESIANPOINT((5.,0.,0.));\n\
             #26=IFCISHAPEPROFILEDEF(.AREA.,'HEA200',$,200.,190.,6.5,10.,8.);\n\
             #27=IFCDIRECTION((0.,0.,1.));",
        );
        let out = read_str(&file);
        assert!(out.losses.is_empty(), "{:?}", out.losses);
        let member = out.members.first().unwrap();
        // The solid position shifts the section plane inside the lifted product frame: the
        // extrusion starts at (5, 0, 1000) and runs 500 deep.
        assert_eq!(member.placement.origin_mm, [5.0, 0.0, 1000.0]);
        assert!((member.depth_mm - 500.0).abs() < 1e-9);
    }

    #[test]
    fn a_metre_file_scales_the_dimensions() {
        let file = member_file(
            "#20=IFCBEAM('1Anr5VMOX0PO8jvHqZabcd',*,'B-3',$,$,#21,#22,$,.NOTDEFINED.);\n\
             #21=IFCLOCALPLACEMENT($,#23);\n\
             #22=IFCPRODUCTDEFINITIONSHAPE($,$,(#24));\n\
             #23=IFCAXIS2PLACEMENT3D(#6,$,$);\n\
             #24=IFCSHAPEREPRESENTATION(#2,'Body','SweptSolid',(#25));\n\
             #25=IFCEXTRUDEDAREASOLID(#26,$,#27,3.);\n\
             #26=IFCCIRCLEHOLLOWPROFILEDEF(.AREA.,'CHS219',#28,0.1095,0.008);\n\
             #28=IFCAXIS2PLACEMENT2D(#29,$);\n\
             #29=IFCCARTESIANPOINT((0.,0.));\n\
             #27=IFCDIRECTION((0.,0.,1.));",
        )
        .replace(
            "#5=IFCSIUNIT(*,.LENGTHUNIT.,.MILLI.,.METRE.);",
            "#5=IFCSIUNIT(*,.LENGTHUNIT.,$,.METRE.);",
        );
        let out = read_str(&file);
        assert!(out.losses.is_empty(), "{:?}", out.losses);
        let member = out.members.first().unwrap();
        assert_eq!(
            member.profile,
            MemberProfile::Chs {
                diameter_mm: 219.0,
                wall_mm: 8.0,
            }
        );
        assert!((member.depth_mm - 3000.0).abs() < 1e-6);
    }

    #[test]
    fn a_custom_profile_reads_its_outline_and_cavities() {
        let file = member_file(
            "#20=IFCBEAM('1Anr5VMOX0PO8jvHqZabcd',*,'B-4',$,$,#21,#22,$,.NOTDEFINED.);\n\
             #21=IFCLOCALPLACEMENT($,#23);\n\
             #22=IFCPRODUCTDEFINITIONSHAPE($,$,(#24));\n\
             #23=IFCAXIS2PLACEMENT3D(#6,$,$);\n\
             #24=IFCSHAPEREPRESENTATION(#2,'Body','SweptSolid',(#25));\n\
             #25=IFCEXTRUDEDAREASOLID(#26,$,#27,120.);\n\
             #26=IFCARBITRARYPROFILEDEFWITHVOIDS(.AREA.,$,#40,(#44));\n\
             #40=IFCPOLYLINE((#41,#42,#43));\n\
             #41=IFCCARTESIANPOINT((0.,0.));\n\
             #42=IFCCARTESIANPOINT((200.,0.));\n\
             #43=IFCCARTESIANPOINT((200.,100.));\n\
             #44=IFCPOLYLINE((#45,#46,#47));\n\
             #45=IFCCARTESIANPOINT((90.,30.));\n\
             #46=IFCCARTESIANPOINT((110.,30.));\n\
             #47=IFCCARTESIANPOINT((100.,70.));\n\
             #27=IFCDIRECTION((0.,0.,1.));",
        );
        let out = read_str(&file);
        assert!(out.losses.is_empty(), "{:?}", out.losses);
        let member = out.members.first().unwrap();
        assert_eq!(
            member.profile,
            MemberProfile::Custom {
                outer_mm: vec![[0.0, 0.0], [200.0, 0.0], [200.0, 100.0]],
                cavities_mm: vec![vec![[90.0, 30.0], [110.0, 30.0], [100.0, 70.0]]],
            }
        );
        assert_eq!(member.designation, None);
    }

    #[test]
    fn a_tapered_flange_is_refused_not_flattened() {
        let file = member_file(
            "#20=IFCCOLUMN('1Anr5VMOX0PO8jvHqZabcd',*,'C-5',$,$,#21,#22,$,.NOTDEFINED.);\n\
             #21=IFCLOCALPLACEMENT($,#23);\n\
             #22=IFCPRODUCTDEFINITIONSHAPE($,$,(#24));\n\
             #23=IFCAXIS2PLACEMENT3D(#6,$,$);\n\
             #24=IFCSHAPEREPRESENTATION(#2,'Body','SweptSolid',(#25));\n\
             #25=IFCEXTRUDEDAREASOLID(#26,$,#27,3000.);\n\
             #26=IFCISHAPEPROFILEDEF(.AREA.,'INP200',$,200.,200.,8.5,12.,$,$,14.);\n\
             #27=IFCDIRECTION((0.,0.,1.));",
        );
        let out = read_str(&file);
        assert_eq!(out.product_count, 1);
        assert!(out.members.is_empty());
        assert!(
            out.losses
                .iter()
                .any(|l| l.code == "PROFILE_SLOPE_UNSUPPORTED"),
            "{:?}",
            out.losses
        );
    }

    #[test]
    fn an_edge_radius_is_refused_not_dropped() {
        let file = icolumn().replace(
            "#26=IFCISHAPEPROFILEDEF(.AREA.,'HEA200',#28,200.,190.,6.5,10.,8.);",
            "#26=IFCISHAPEPROFILEDEF(.AREA.,'HEA200',#28,200.,190.,6.5,10.,8.,12.,$);",
        );
        let out = read_str(&file);
        assert!(out.members.is_empty());
        assert!(
            out.losses
                .iter()
                .any(|l| l.code == "PROFILE_EDGE_RADIUS_UNSUPPORTED"),
            "{:?}",
            out.losses
        );
    }

    #[test]
    fn an_unadmitted_profile_is_a_loss() {
        let file = icolumn().replace(
            "#26=IFCISHAPEPROFILEDEF(.AREA.,'HEA200',#28,200.,190.,6.5,10.,8.);",
            "#26=IFCTRAPEZIUMPROFILEDEF(.AREA.,'TRP',#28,100.,200.,50.,70.);",
        );
        let out = read_str(&file);
        assert!(out.members.is_empty());
        assert!(
            out.losses.iter().any(|l| l.code == "PROFILE_NOT_ADMITTED"),
            "{:?}",
            out.losses
        );
    }

    #[test]
    fn a_tessellated_body_is_not_read_as_a_member() {
        let file = icolumn().replace(
            "#24=IFCSHAPEREPRESENTATION(#2,'Body','SweptSolid',(#25));\n\
             #25=IFCEXTRUDEDAREASOLID(#26,$,#27,3000.);\n\
             #26=IFCISHAPEPROFILEDEF(.AREA.,'HEA200',#28,200.,190.,6.5,10.,8.);\n\
             #28=IFCAXIS2PLACEMENT2D(#29,$);\n\
             #29=IFCCARTESIANPOINT((0.,0.));\n\
             #27=IFCDIRECTION((0.,0.,1.));",
            "#24=IFCSHAPEREPRESENTATION(#2,'Body','Tessellation',(#25));\n\
             #25=IFCTRIANGULATEDFACESET(#50,$,.T.,((1,2,3)),$);\n\
             #50=IFCCARTESIANPOINTLIST3D(((0.,0.,0.),(100.,0.,0.),(0.,100.,0.)));",
        );
        let out = read_str(&file);
        assert!(out.members.is_empty());
        assert!(
            out.losses
                .iter()
                .any(|l| l.code == "MEMBER_REPRESENTATION_NOT_SWEPT"),
            "{:?}",
            out.losses
        );
    }

    #[test]
    fn a_skewed_extrusion_is_a_loss() {
        let file = icolumn().replace(
            "#27=IFCDIRECTION((0.,0.,1.));",
            "#27=IFCDIRECTION((1.,0.,1.));",
        );
        let out = read_str(&file);
        assert!(out.members.is_empty());
        assert!(
            out.losses.iter().any(|l| l.code == "EXTRUSION_NOT_ALONG_Z"),
            "{:?}",
            out.losses
        );
    }

    #[test]
    fn a_shifted_profile_position_is_a_loss() {
        let file = icolumn().replace(
            "#28=IFCAXIS2PLACEMENT2D(#29,$);",
            "#28=IFCAXIS2PLACEMENT2D(#30,$);\n#30=IFCCARTESIANPOINT((50.,50.));",
        );
        let out = read_str(&file);
        assert!(out.members.is_empty());
        assert!(
            out.losses
                .iter()
                .any(|l| l.code == "PROFILE_POSITION_UNSUPPORTED"),
            "{:?}",
            out.losses
        );
    }

    #[test]
    fn an_explicit_identity_profile_position_is_accepted() {
        // The location sits at the origin and the direction attributes name the defaults:
        // the same section an absent Position would declare.
        let file = icolumn().replace(
            "#28=IFCAXIS2PLACEMENT2D(#29,$);",
            "#28=IFCAXIS2PLACEMENT2D(#29,#31,#32);\n\
             #31=IFCDIRECTION((0.,1.));\n\
             #32=IFCDIRECTION((1.,0.));",
        );
        let out = read_str(&file);
        assert!(out.losses.is_empty(), "{:?}", out.losses);
        assert_eq!(out.members.len(), 1);
    }

    #[test]
    fn non_member_products_are_counted_but_not_read() {
        let file = icolumn().replace(
            "ENDSEC;",
            "#60=IFCPLATE('1Anr5VMOX0PO8jvHqZabcd',*,'PL-9',$,$,$,$,$,$);\nENDSEC;",
        );
        let out = read_str(&file);
        assert_eq!(out.product_count, 1);
        assert_eq!(out.members.len(), 1);
        assert_eq!(out.entity_names.get("IFCPLATE"), Some(&1));
        assert!(out.losses.is_empty(), "{:?}", out.losses);
    }

    #[test]
    fn import_counts_plates_even_when_the_loss_list_is_full() {
        for count in [MAX_LOSSES, MAX_LOSSES + 1] {
            let plates = (100..100 + count)
                .map(|id| format!("#{id}=IFCPLATE($,$,$,$,$,$,$,$,$);\n"))
                .collect::<String>();
            let file = icolumn().replace("DATA;\n", &format!("DATA;\n{plates}"));
            let out = read_for_import(file.as_bytes()).unwrap();
            assert_eq!(out.product_count, 1 + count as u64);
            assert_eq!(out.members.len(), 1);
            assert_eq!(out.losses.len(), MAX_LOSSES);
            assert_eq!(out.losses_truncated, count > MAX_LOSSES);
            assert!(out.losses.iter().all(|l| l.code == "PLATE_NOT_IMPORTED"));
        }
    }

    #[test]
    fn openings_are_one_loss_on_their_member_and_do_not_skip_it() {
        let file = icolumn().replace(
            "DATA;\n",
            "DATA;\n\
             #70=IFCRELVOIDSELEMENT($,$,$,$,#20,#72);\n\
             #71=IFCRELVOIDSELEMENT($,$,$,$,#20,#73);\n\
             #72=IFCOPENINGELEMENT($,$,$,$,$,$,$,$,$);\n\
             #73=IFCOPENINGELEMENT($,$,$,$,$,$,$,$,$);\n",
        );
        let out = read_for_import(file.as_bytes()).unwrap();
        assert_eq!((out.product_count, out.members.len()), (1, 1));
        assert_eq!(out.losses.len(), 1);
        let loss = out.losses.first().unwrap();
        assert_eq!(loss.code, "MEMBER_FABRICATION_NOT_IMPORTED");
        assert!(loss.detail.contains("#20"));
        let broken = file
            .replace("#20,#72", "#20,#999")
            .replace("#20,#73", "#20,#21");
        assert!(
            read_for_import(broken.as_bytes())
                .unwrap()
                .losses
                .is_empty()
        );
    }

    #[test]
    fn unused_material_and_stale_or_unrelated_properties_are_not_member_losses() {
        let file = icolumn().replace(
            "DATA;\n",
            "DATA;\n\
             #60=IFCMATERIAL('S355',$,$);\n\
             #61=IFCRELDEFINESBYPROPERTIES($,$,$,$,(#20),#62);\n\
             #62=IFCPROPERTYSET($,$,'BeamCraft_Element',$,(#63,#64));\n\
             #63=IFCPROPERTYSINGLEVALUE('VolumeStatus',$,IFCLABEL('stale'),$);\n\
             #64=IFCPROPERTYSINGLEVALUE('QuantityAlgorithm',$,\
             IFCTEXT('kernel-a03-plane-cut-volume/2;ops-signed;tolerance-policy-4'),$);\n",
        );
        let current = file.replace("'stale'", "'current'");
        for text in [
            file,
            current.replace("(#20),#62", "(#60),#62"),
            current.replace("BeamCraft_Element", "Other"),
        ] {
            assert!(read_for_import(text.as_bytes()).unwrap().losses.is_empty());
        }
        let out = read_for_import(current.as_bytes()).unwrap();
        assert_eq!(out.losses.len(), 1);
        assert_eq!(
            out.losses.first().unwrap().code,
            "MEMBER_FABRICATION_NOT_IMPORTED"
        );
    }

    #[test]
    fn a_member_without_a_body_is_a_loss() {
        let file = icolumn().replace("#21,#22", "$,$");
        let out = read_str(&file);
        assert!(out.members.is_empty());
        assert!(
            out.losses
                .iter()
                .any(|l| l.code == "MEMBER_BODY_UNREADABLE"),
            "{:?}",
            out.losses
        );
    }

    #[test]
    fn a_file_without_a_si_length_unit_reads_no_members() {
        let file = icolumn().replace(
            "#5=IFCSIUNIT(*,.LENGTHUNIT.,.MILLI.,.METRE.);",
            "#5=IFCCONVERSIONBASEDUNIT(*,.LENGTHUNIT.,'INCH',#70);",
        );
        let out = read_str(&file);
        assert!(out.members.is_empty());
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
        let file = icolumn().replace(
            "ENDSEC;\nEND-ISO-10303-21;",
            "#20=IFCWALL('1Anr5VMOX0PO8jvHqZabcd',*,'dup',$,$,$,$,$,$);\n\
             ENDSEC;\nEND-ISO-10303-21;",
        );
        let out = read_str(&file);
        assert!(out.members.is_empty());
        assert!(
            out.losses
                .iter()
                .any(|l| l.code == "REPEATED_INSTANCE_NUMBER"),
            "{:?}",
            out.losses
        );
    }

    #[test]
    fn framing_breaks_stay_refusals() {
        assert!(matches!(
            read(b"not a step file\n"),
            Err(ReadError::NotAStepFile(_))
        ));
    }

    #[test]
    fn a_zero_depth_and_a_nonpositive_dimension_are_refusals() {
        let file = icolumn().replace(
            "#25=IFCEXTRUDEDAREASOLID(#26,$,#27,3000.);",
            "#25=IFCEXTRUDEDAREASOLID(#26,$,#27,0.);",
        );
        let out = read_str(&file);
        assert!(out.members.is_empty());
        assert!(
            out.losses
                .iter()
                .any(|l| l.code == "EXTRUSION_DEPTH_UNREADABLE"),
            "{:?}",
            out.losses
        );
        let file = icolumn().replace("200.,190.,6.5,10.,8.", "200.,190.,6.5,10.,-1.");
        let out = read_str(&file);
        assert!(out.members.is_empty());
        assert!(
            out.losses
                .iter()
                .any(|l| l.code == "PROFILE_DIMENSION_UNREADABLE"),
            "{:?}",
            out.losses
        );
    }

    #[test]
    fn a_long_designation_is_omitted_with_a_loss() {
        let long = "X".repeat(MAX_NAME_BYTES + 1);
        let file = icolumn().replace("'HEA200'", &format!("'{long}'"));
        let out = read_str(&file);
        let member = out.members.first().unwrap();
        assert_eq!(member.designation, None);
        assert!(
            out.losses.iter().any(|l| l.code == "PROFILE_NAME_OMITTED"),
            "{:?}",
            out.losses
        );
    }
}

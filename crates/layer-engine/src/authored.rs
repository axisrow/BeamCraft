// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! Codeless U02 schema and isolated layer authoring for a trusted command engine.
//! This is a library boundary, not an F04 command validator or acceptance ledger.

pub mod annotation;
/// The U08 portable appearance: class looks, bindings and the display-colour fallback.
mod appearance;
pub mod construction;
pub mod coordination;
/// Persistent cut ordinal and retired-record identities.
pub mod cut_history;
mod derive;
/// The F12 project descriptor record of the root layer (descriptor, registries, pins).
pub mod descriptor;
pub mod disciplines;
mod edit;
pub mod grid;
mod guard;
pub mod hook;
pub mod instance;
pub mod rebase;
pub mod record;
mod reference;
/// The surface a discipline crate's hooks use to author and validate through this platform.
pub mod seam;
mod validate;
/// W01 saved views: the camera prims of a views layer and their provenance.
pub mod views;

pub use disciplines::{Discipline, is_part_kind};
pub use edit::{GEOMETRY_ASSETS, mesh_asset_digest, stored_schema_pins};
pub use guard::WriteGrant;
pub use hook::{
    AuthorCx, ChangeAuthorCx, ChangeHook, ChangeValidateCx, DefinitionHook, HookedChange,
    HookedDefinition, HookedShape, ShapeHook, ValidateCx,
};
pub use reference::{
    ForeignPrim, Reference, ReferenceView, SourceFormat, SourcePin, UnitsInterpretation, UpAxis,
    read_references,
};
/// Reads the `subLayers` list of a USDA layer's bytes; U19 publication compares the root
/// composition between revisions with it (`DV-SCOPE-003`).
pub fn layer_sublayers(bytes: &[u8]) -> Result<Vec<String>, Diagnostic> {
    edit::layer_sublayers(bytes)
}

use crate::*;
use beamcraft_model::command::label_is_valid;
use beamcraft_model::prim::{DefinitionCategory, ElementCategory};
use std::collections::BTreeMap;

/// Canonical UTF-8 schema descriptor. Its exact bytes commit the mapping and item profile.
/// No generated schema, plugin, fallback values or external schema resources are required.
pub const SCHEMA_DESCRIPTOR: &str = concat!(
    "BeamCraft/U02/codeless/1\nmodel=0.1.0;backend=openusd=0.8.0;features=none;save=usda-owned-v1\n",
    "root:metersPerUnit=0.001;upAxis=Z;customLayerData:bimSchemaDigest=sha256;",
    "bimProjectId=string(uuid7,optional,root layer only,written once with the first revision);",
    "bimProjectEnvironmentId=string(optional,root layer only,written once with the first revision);",
    "bimProjectEnvironmentVersion=string(optional,root layer only,only with the id)\n",
    "part=/World/Steel/Parts/PRT_<uuid7-32>;kinds=plate|beam|column;type=Xform\n",
    "assembly=/World/Steel/Assemblies/ASM_<uuid7-32>;connection=/World/Steel/Connections/CON_<uuid7-32>;",
    "level=/World/Levels/LVL_<uuid7-32>;reference=/World/References/REF_<uuid7-32>;type=Xform\n",
    "bim:id=string;bim:name=string;steel:class=int;bim:elementKind=token;bim:geometryMode=token(parametric);",
    "bim:isDeactivated=bool(optional,default=false);bim:schemaVersion=string(0.1.0);bim:createdBy=string(uuid7);bim:revision=string(uuid7,optional)\n",
    "steel:plate:contourPointsMm=double3[];steel:plate:thicknessMm=double;",
    "steel:plate:thicknessSide=token(optional,top|middle|bottom;absent=top);",
    "steel:plate:cornerVertex=int[](optional);steel:plate:cornerKind=token[](optional,sharp|chamfer|round|arc|arc-point|square|square-parallel|line-arc);",
    "steel:plate:cornerD1Mm=double[](optional);steel:plate:cornerD2Mm=double[](optional);steel:plate:cornerRadiusMm=double[](optional);",
    "steel:plate:cornerDz1Mm=double[](optional);steel:plate:cornerDz2Mm=double[](optional);",
    "five shape arrays together or absent, two offset arrays together or absent, equal lengths, one vertex at most once, unshifted sharp corners store nothing\n",
    "steel:plate:bendOperationId=string[](optional,uuid7);steel:plate:bendKind=token[](optional,fold|roll);",
    "steel:plate:bendLineAMm=double3[](optional);steel:plate:bendLineBMm=double3[](optional);",
    "steel:plate:bendRadiusMm=double[](optional);steel:plate:bendRadiusBMm=double[](optional);steel:plate:bendAngleRad=double[](optional);",
    "all seven steel:plate:bend attributes or none, equal lengths, at most 16 records, a fold states its radius twice and a cone roll its two radii\n",
    "steel:plate:holePointsMm=double3[](optional,z=0);steel:plate:holeVertexCounts=int[](optional,>=3 each);",
    "steel:plate:form=token(lofted,optional);steel:plate:loftStartMm=double3[](lofted,3..=1024);steel:plate:loftEndMm=double3[](lofted,same vertex count);",
    "all three loft attributes or none;an extruded plate stores none\n",
    "steel:cut:operationId=string[](optional,uuid7);steel:cut:ordinal=int[](optional,<=999);",
    "steel:cut:pointMm=double3[](optional);steel:cut:normal=double3[](optional,nonzero each);",
    "steel:cut:keep=token[](optional,positive|negative);all five or none,equal lengths,ascending ordinals\n",
    "steel:cut:edgeShape=token[](plane|straight|round|hollow|square|groove);steel:cut:edgeEndMm=double3[];steel:cut:edgeAcross=double3[](unit);",
    "steel:cut:edgeEnds=token[](full|straight|bevelled,start then end per record);steel:cut:edgeRunOutMm=double[](two per record);",
    "steel:cut:profileCounts=int[](0 for a plane,else 2..=64);steel:cut:profileMm=double3[](z=0);steel:cut:generatedBy=string[](uuid7 of the weld of a groove or empty);",
    "all eight or none,one entry per record;with an edge shape pointMm is the start on the edge and normal the first direction,unit,keep negative (A13)\n",
    "steel:cut:nextOrdinal=int(optional,0..1000);steel:cut:retiredOperationIds=string[](optional,sorted unique uuid7,<=1000);retired ids never reactivate\n",
    "steel:hole:pointsMm=double3[](optional,z=0);steel:hole:vertexCounts=int[](optional,>=3 each);",
    "steel:hole:operationIds=string[](uuid7 each);steel:hole:ordinals=int[](strictly increasing);",
    "steel:hole:kinds=token[](hole|polygon_cut|part_cut);",
    "steel:hole:axisDirections=double3[](unit each,z>0);",
    "steel:hole:generatedBy=string[](uuid7 or empty,generating bolt group per record,A14.4);",
    "all seven steel:hole attributes or none, equal lengths,",
    "ordinals are engine-assigned and never reused\n",
    "steel:hole:nextOrdinal=int(optional,0..1000);steel:hole:retiredOperationIds=string[](optional,sorted unique uuid7,<=1000)\n",
    "steel:mhole:pointsMm=double3[](optional,z=0);steel:mhole:vertexCounts=int[](optional,>=3 each);",
    "steel:mhole:operationIds=string[](uuid7 each);steel:mhole:ordinals=int[](strictly increasing);",
    "steel:mhole:kinds=token[](hole|polygon_cut|part_cut,fastener hole, A13 member polygon cut or part cut per record);",
    "steel:mhole:axisPointsMm=double3[](member frame);steel:mhole:axisDirections=double3[](nonzero each,section plane unless part_cut);",
    "steel:mhole:extents=token[](through|range);steel:mhole:extentFromMm=double[];steel:mhole:extentToMm=double[];",
    "steel:mhole:generatedBy=string[](uuid7 or empty,generating bolt group per record,F06 member-hole amendment);",
    "all eleven steel:mhole attributes or none, equal lengths, ordinals are engine-assigned and never reused (A04.2,A13)\n",
    "steel:mhole:nextOrdinal=int(optional,0..1000);steel:mhole:retiredOperationIds=string[](optional,sorted unique uuid7,<=1000)\n",
    "bim:axisPointsMm=double3[];steel:member:pathType=token(arc,optional);steel:member:rollRad=double(optional);\n",
    "steel:member:planePosition=token(left|centre|right);steel:member:planeOffsetMm=double;\n",
    "steel:member:depthPosition=token(front|centre|back);steel:member:depthOffsetMm=double;\n",
    "steel:member:startOffsetMm=double;steel:member:endOffsetMm=double;",
    "all six section-placement attributes or none;absent=centred,unshifted (P14)\n",
    "memberBody=element-local-v2;placement rotation excluded from shape and mass keys\n",
    "assembly=element;bim:elementKind=assembly;kind=assembly;no shape inputs, material or Geometry;placement=identity\n",
    "bim:instanceOf=rel(1 canonical owned plate|beam|column of same kind;source instance);shared shape/profile/material/operations;no chains or shadow fields\n",
    "bim:partOf=rel(0..1 element target of kind assembly;source plate|beam|column|assembly;no self;acyclic)\n",
    "bim:mainPart=rel(0..1 element target that is a direct part of the assembly;source assembly;one main per assembly)\n",
    "steel:assembly:prefix=string(<=16 letters,digits,_ or -);steel:assembly:startNumber=int(0..=2147483647);both or none;source assembly;absent=the assembly series of the numbering settings\n",
    "connection=element;bim:elementKind=connection;kind=component;a weld (A06) or bolt group (A05);no material;placement=identity;",
    "no authored Geometry except a weld with steel:weld:pathMm\n",
    "steel:connection:type=token(weld|bolt_group);steel:weld:type=token(fillet|square|v|bevel|u|j);steel:weld:sizeMm=double(>0,<=1000,absent for full penetration);steel:weld:penetration=token(full|partial);steel:weld:gapMm,rootFaceMm,grooveRadiusMm=double(>=0,<=1000);steel:weld:grooveAngleRad=double;steel:weld:preparation=token(auto|none);the last six together and not on a fillet;steel:weld:location=token(workshop|site);",
    "steel:weld:side=token(arrow|other|both);",
    "steel:weld:pathSource=token(contact|manual,optional);steel:weld:pathMm=double3[](optional,2..=1024 world points);",
    "steel:weld:pathCounts=int[](points per run,>=2 each);steel:weld:legsMm=double3[](two unit directions per segment);steel:weld:groovesMm=double3[](depth, root face and root start per segment, not on a fillet);",
    "pathMm,pathCounts and legsMm together or none,a manual line always has them;steel:weld:allAround=token(true|false,optional);",
    "steel:weld:contour=token(none|flush|concave|convex,optional)\n",
    "steel:bolt:diameterMm=double(>0,<=1000);steel:bolt:count=int(1..=512);steel:bolt:pitchMm=double(>0,<=1e6);",
    "steel:bolt:originMm=double3;steel:bolt:directionMm=double3(unit);\n",
    "bolt group (A14.3)=steel:bolt:fastener=string(sha256,optional,absent when holeMode only);steel:bolt:point1Mm=double3;steel:bolt:point2Mm=double3;",
    "steel:bolt:planeNormalMm=double3(unit);steel:bolt:rotationRad=double;steel:bolt:onPlaneMm=double;steel:bolt:depthMm=double;",
    "steel:bolt:offsetStartMm=double;steel:bolt:spacingMode=token(spacings|pitch|offset_end);steel:bolt:spacingValueMm=double;",
    "steel:bolt:spacingsMm=double[](>0 each);steel:bolt:lengthMode=token(auto|fixed);steel:bolt:lengthMm=double(0 when holeMode only);",
    "steel:bolt:washerUnderHead=bool;steel:bolt:washerUnderNut=bool;",
    "steel:bolt:holeMode=token(generate|none|only);steel:bolt:holeClearanceMm=double(optional,present when generate);",
    "steel:bolt:cutDepthMm=double(optional,>0,<=1000000);",
    "steel:bolt:holeDiameterMm=double(optional,present when only);steel:bolt:holeType=token(round|slotted);",
    "steel:bolt:slotLengthMm=double(optional,present when slotted);steel:bolt:slotAxis=token(x|y,optional,present when slotted);",
    "steel:bolt:rowSpacingsMm=double[](optional,>0 each,present when more than one row;rows centred on the line);",
    "the seventeen steel:bolt:fastener attributes or none,",
    "never mixed with the five A05 attributes;spacings times rows give 2..=512 fasteners\n",
    "bim:connects=rel(2 distinct ordered element targets of kind plate|beam|column, main part first;",
    "1..=1024 for an A14.3 bolt group;source connection)\n",
    "grid=/World/Grids/GRD_<uuid7-32>;bim:discipline=token(steel);bim:grid:u|v:mode=token(regular|drawn);expression=string;spanMm=double[];ids=string[];labels=string[];shapes=token[];pointsMm=double[];no authored Geometry or material\n",
    "level=element;bim:elementKind=level;kind=component;bim:elevationMm=double(finite,abs<=1e9);no material or Geometry;placement=identity\n",
    "construction=/World/Construction/CNS_<uuid7-32>;bim:elementKind=construction;kind=component;bim:discipline=token(steel);",
    "bim:construction:kind=token(point|line|circle|plane);bim:construction:aMm=double3;bim:construction:bMm=double3;bim:construction:radiusMm=double;",
    "geometry in world mm;line ends distinct;circle axis nonzero radius>0;plane normal nonzero;no material or Geometry;placement=identity\n",
    "annotation=/World/Annotations/ANN_<uuid7-32>;bim:elementKind=annotation;kind=component;bim:discipline=token(steel);",
    "bim:annotation:kind=token(dimension|mark|leader);bim:annotation:from=string;bim:annotation:to=string;bim:annotation:anchor=string;",
    "bim:annotation:attribute=string;bim:annotation:text=string;bim:annotation:endMm=double3;bim:annotation:pinDigest=string[](sha256 each);",
    "a dimension stores from+to;a mark anchor+attribute;a leader anchor+text+endMm;one pinDigest per anchor is the",
    "addressed body's full-mesh digest at placement;anchors are verbatim feature ids, never re-numbered or re-bound;",
    "no material or Geometry;placement=identity\n",
    "record=/World/Records/REC_<uuid7-32>;bim:elementKind=record;kind=component;bim:discipline=token(steel);",
    "bim:record:type=token(joint_intent|gap_requirement);bim:record:scope=string[](uuid7 each,2..=256,distinct);",
    "bim:record:weldConnections=string[](optional,<a>|<b>|weld per declared connection);",
    "bim:record:contactConnections=string[](optional,<a>|<b>|contact per declared connection);",
    "bim:record:a=string;bim:record:b=string;bim:record:permittedMinMm=double;bim:record:permittedMaxMm=double;bim:record:toleranceMm=double;",
    "an intent stores its scope and declared pairs,each unordered pair at most once,connections per kind stored separately;",
    "a gap requirement stores its judged pair with min<=max,all values bounded and non-negative;",
    "no material or Geometry;placement=identity\n",
    "bim:level=rel(0..1 element target of kind level;source plate|beam|column)\n",
    "numbering=approved mark of a plate|beam|column|assembly (A09);steel:numbering:series=string(<=16 of A-Z a-z 0-9 _ -);",
    "steel:numbering:number=int(0..=2147483647);steel:numbering:basis=string(printable ASCII,<=512);",
    "all three or none;never on a connection, level or reference\n",
    "xformOp:translate=double3;xformOp:orient=quatd;xformOpOrder=token[](translate,orient)\n",
    "kind:/World=assembly;/World/Steel=group;element category folders=group;element=component;element/Geometry=subcomponent;",
    "displayName(element)=bim:name\n",
    "bim:profile=rel;bim:material=rel;material=/World/Definitions/Materials/MAT_<sha256-64>;profile=/World/Definitions/Profiles/PRF_<sha256-64>\n",
    "definition:bim:contentDigest=string;bim:schemaVersion=string(0.1.0);bim:units=token(mm);",
    "bim:definitionKind=token;steel:profile:widthMm=double;steel:profile:heightMm=double;",
    "steel:profile:designation=string(optional);steel:profile:standard=string(optional);",
    "steel:profile:areaConvention=string(optional,exact_filleted|nominal_sharp;absent=exact_filleted);",
    "steel:profile:areaMm2=double(optional);steel:profile:massPerMeterKg=double(optional);",
    "steel:profile:surfacePerMeterM2=double(optional);",
    "section profile=bim:definitionKind=token(i_shape|channel|tapered_i|tapered_c|angle|rhs|chs|lipped_c|plain_c|lipped_z|omega);",
    "steel:profile:<parameter>Mm=double for each family parameter in order (h,b,tw,tf,r|h,b,s,t,r,r1|k is dimensionless as steel:profile:k|h,b,t,r|d,t|h,b,c,t,r);",
    "custom profile=bim:definitionKind=token(custom);steel:profile:outerPointsMm=double3[](z=0);",
    "steel:profile:cavityPointsMm=double3[](optional,z=0);steel:profile:cavityVertexCounts=int[](optional,>=3 each);",
    "bim:densityKgM3=double(optional);bim:materialGrade=string(optional);",
    "bim:materialStandard=string(optional)\n",
    "fastener definition=bim:definitionKind=token(fastener);steel:fastener:kind=token(bolt|screw);steel:fastener:headKind=token(hex);",
    "steel:fastener:nominalDiameterMm=double;steel:fastener:headAcrossFlatsMm=double;steel:fastener:headHeightMm=double;",
    "steel:fastener:nutAcrossFlatsMm=double(optional);steel:fastener:nutHeightMm=double(optional);",
    "steel:fastener:washerOuterDiameterMm=double(optional);steel:fastener:washerInnerDiameterMm=double(optional);",
    "steel:fastener:washerThicknessMm=double(optional);",
    "steel:fastener:holeClearanceMm=double;steel:fastener:lengthsMm=double[](strictly ascending);",
    "steel:fastener:threadProtrusionMm=double;steel:fastener:massEachKg=double(optional);",
    "steel:fastener:washerUnderHead=bool;steel:fastener:washerUnderNut=bool;",
    "steel:fastener:holeMode=token(generate|none);steel:fastener:designation=string(optional);",
    "steel:fastener:standard=string(optional);steel:fastener:grade=string(optional)\n",
    "attributes=/World/Definitions/Attributes/<name>;bim:attr:type=token(text|number|integer|boolean|choice);",
    "bim:attr:unit=string(optional);bim:attr:options=string[](choice only);bim:attr:set=string(optional);",
    "definitions are mutable schema metadata with no element identity\n",
    "element values=bim:attr:<name>=string|double|int|bool on any element;a value may outlive its",
    "definition and is then an unknown attribute: shown, never dropped\n",
    "schedules=/World/Definitions/Schedules/<name>;steel:schedule:template=string(the version-1",
    "template JSON as admitted at define time);a shared owned definition with no element identity\n",
    "definition displayName=prim metadata string(optional,any definition kind;part of the definition content)\n",
    "geometry asset=/World/Definitions/Geometry/GEO_<sha256-64 of the canonical buffers>:Mesh;no bim:id,",
    "no model kind, no quantities;points=point3f[];faceVertexCounts=int[];faceVertexIndices=int[];",
    "subdivisionScheme=token(none);orientation=token(rightHanded);",
    "extent=float3[](min,max of points);normals=normal3f[](uniform,one unit Newell normal per face);",
    "bim:shapeKey=string(sha256);immutable: never rewritten, stays after its last referent is deleted\n",
    "derived=<element>/Geometry:Mesh;instanceable=true;references=</World/Definitions/Geometry/GEO_<sha256>>;",
    "the mesh buffers compose from the asset;local opinions=purpose=token(render,guide on a grid guide mesh);",
    "quantities(optional,all or none)=bim:volumeMm3=double;bim:volumeStatus=token;bim:massKg=double(optional);",
    "bim:massStatus=token;bim:shapeSignature=string(sha256);bim:massSignature=string(sha256);",
    "bim:quantityAlgorithm=string;kind=subcomponent\n",
    "representations(U12,each only where its body differs from the full one,never quantities)=",
    "<part>/Reduced:Mesh(cuts kept,holes dropped;purpose=default);<part>/Proxy:Mesh(no cuts,no holes;purpose=proxy);",
    "<part>/Axis:BasisCurves(member axis points;element-local;type=token(linear,uniform);wrap=token(nonperiodic,uniform);",
    "curveVertexCounts=int[](one polyline);purpose=token(guide));",
    "every representation carries bim:exact=bool(false) and no bim:shapeKey record beyond its own body's;",
    "a plate authors no Axis;a part without holes and cuts authors no level prims\n",
    "reference=/World/References/REF_<uuid7-32>;type=Xform;kind=group;bim:elementKind=reference;bim:geometryMode=reference;",
    "bim:reference:sourceDigest=string(sha256);bim:reference:sourceBytes=int;bim:reference:sourceFormat=token(usda|usdc);",
    "bim:reference:sourceVersion=int;bim:reference:sourceLabel=string;bim:reference:sourceDefaultPrim=string;",
    "bim:reference:declaredMetersPerUnit=double(optional);bim:reference:declaredUpAxis=token(Y|Z,optional)\n",
    "reference/Correction=Xform;kind=group;bim:reference:correctionMetersPerUnit=double;bim:reference:correctionUpAxis=token(Y|Z);",
    "bim:reference:correctionSourceDigest=string(sha256);xformOp:rotateX:bimUpAxis=double(degrees,Y up only);",
    "xformOp:scale:bimUnits=double3(metersPerUnit*1000);xformOpOrder=token[](rotateX,scale;empty without correction)\n",
    "reference/Correction/Source=def without type;references=@external/<sha256>.<usda|usdc>@</defaultPrim>;nothing else owned at or below\n",
    "appearance=U08;colour comes from presentation (steel:class through the P15 class palette),never from the engineering material;\n",
    "classed part=prepend apiSchemas=[MaterialBindingAPI];rel material:binding=/World/Looks/PartClass<i> (one target);",
    "color3f[] primvars:displayColor=[one linear sRGB->linear palette triple];i=unsigned|class| mod 8;both properties replaced together with steel:class\n",
    "looks=/World/Looks=Scope;PartClass0..7=Material;outputs:surface=token connected to the child shader;child=Shader PreviewSurface;",
    "info:id=token(UsdPreviewSurface);inputs:diffuseColor=color3f(palette entry,linear);outputs:surface=token;no other owned prim under /World/Looks\n",
    "changes=Create|Label|Contour|Thickness|ThicknessSide|Corners|Bends|Axis|Roll|Profile|Material|Placement|Mesh|AttachReference|ReferenceUnits|ReferenceSource|PartOf|MainPart|AssemblySeries|Level|Mark|Cuts|HoleRecords|Delete;",
    "opinion=Absent|Block|Value|Remove;relationship=Targets|Empty|Remove\n",
    "snapshot=Prim(path,element_id,type_name,active,properties,relationships,sources);",
    "property=(name,type_name,optional-value);relationship=(name,ordered-targets)\n",
    "prepare=(context,op_id,actor,schema,resources,changes);resource=(digest,definition);",
    "element=(id,name,shape,placement,optional-material);placement=(translation_mm[3],orientation_xyzw[4]);",
    "mesh=(id,shape_key,points_mm,face_counts,indices,reduced?,proxy?,axis?);",
    "authored-item=(element_id,attribute,type_name,opinion);install=(context,token,op_id,Accepted);",
    "discard=(context,token,op_id,Undecided|Rejected);unknown=OUTCOME_UNKNOWN\n",
);

/// Exact mapping identity, separate from U01's backend/static-reader pin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SchemaIdentity {
    /// Frozen F04 version.
    pub model: &'static str,
    /// SHA-256 of [`SCHEMA_DESCRIPTOR`].
    pub digest: ContentDigest,
}

/// Computes the admitted mapping identity without consulting files or environment.
pub fn schema_identity() -> Result<SchemaIdentity, Diagnostic> {
    Ok(SchemaIdentity {
        model: "0.1.0",
        digest: Sha256::digest(SCHEMA_DESCRIPTOR.as_bytes()).map_err(|_| limit())?,
    })
}

/// Whether a layer pin uses the current mapping or the preceding mapping with plain corners.
pub fn pin_accepted(pin: &str) -> Result<bool, Diagnostic> {
    // The two new attributes default to zero on older layers.
    const BEFORE_CORNER_PROFILES: &str =
        "1adf2e03017362cb58d315db3daec11d67f0b3ed0083b7274f560c89c59e86e1";
    const BEFORE_CUT_DEPTH: &str =
        "aa6731f71f8df989a83d6cef31487f6227d6845201c6e84e76d99489ec06c720";
    // An assembly without its own series is numbered as before.
    const BEFORE_ASSEMBLY_SERIES: &str =
        "c886fffc76c4a6460c969011973e6d67ebf019f0be9922bbe6901e6082db109a";
    Ok(pin == BEFORE_ASSEMBLY_SERIES
        || pin == BEFORE_CUT_DEPTH
        || pin == BEFORE_CORNER_PROFILES
        || pin == schema_identity()?.digest.to_string())
}

/// Key of the D1 project record in the root layer's `customLayerData`.
pub const PROJECT_RECORD_KEY: &str = "bimProjectId";

/// The reserved footprint identity of the user-attribute schema (I04): neither a UUIDv7 nor a
/// digest, so it can never name an element or an immutable definition.
pub const ATTR_SCHEMA_IDENTITY: &str = "bim:attr-schema";

/// The authored-layer scope holding the user-attribute definitions (I04).
pub const ATTR_SCHEMA_PATH: &str = "/World/Definitions/Attributes";

/// The authored-layer scope holding the stored schedule templates (I05).
pub const SCHEDULE_SCHEMA_PATH: &str = "/World/Definitions/Schedules";

/// The ProjectId recorded in the metadata of the root layer (D1), or `None` for a store that has
/// none. A record that is not a text holding a full UUIDv7 is `INVALID_ID`: it is never read as
/// "absent" and never repaired.
pub fn project_record(metadata: &BTreeMap<String, Value>) -> Result<Option<String>, Diagnostic> {
    let Some(Value::Dictionary(data)) = metadata.get("customLayerData") else {
        return Ok(None);
    };
    match data.get(PROJECT_RECORD_KEY) {
        None => Ok(None),
        Some(Value::Text(id)) if uuid7(id) => Ok(Some(id.clone())),
        Some(_) => Err(fail(ErrorCode::InvalidId, "invalid project record")),
    }
}

/// Key of the environment record in the root layer's `customLayerData` (#628): the id of the
/// environment the project was created with, so a project whose `environment/` copy folder is
/// gone entirely is still distinguishable from a plain project that never had one.
pub const PROJECT_ENVIRONMENT_ID_KEY: &str = "bimProjectEnvironmentId";
/// Key of the recorded environment's declared version, written only when the environment
/// declares one; it never appears without [`PROJECT_ENVIRONMENT_ID_KEY`].
pub const PROJECT_ENVIRONMENT_VERSION_KEY: &str = "bimProjectEnvironmentVersion";

/// The environment identity recorded in the metadata of the root layer (#628).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectEnvironmentRecord {
    /// `bimProjectEnvironmentId`: the environment the project was created with.
    pub id: String,
    /// The environment's declared version, when it declared one.
    pub version: Option<String>,
}

/// The environment record of the root layer's metadata (#628), or `None` for a store that has
/// none — a plain project, or one created before the record existed. A record whose id is not a
/// valid label, a version that is not one, or a version without an id (which no build writes)
/// is `INVALID_ID`: it is never read as "absent" and never repaired.
pub fn project_environment_record(
    metadata: &BTreeMap<String, Value>,
) -> Result<Option<ProjectEnvironmentRecord>, Diagnostic> {
    let Some(Value::Dictionary(data)) = metadata.get("customLayerData") else {
        return Ok(None);
    };
    match data.get(PROJECT_ENVIRONMENT_ID_KEY) {
        None if data.contains_key(PROJECT_ENVIRONMENT_VERSION_KEY) => Err(fail(
            ErrorCode::InvalidId,
            "invalid project environment record: a version without an id",
        )),
        None => Ok(None),
        Some(Value::Text(id)) if label_is_valid(id) => {
            let version = match data.get(PROJECT_ENVIRONMENT_VERSION_KEY) {
                None => None,
                Some(Value::Text(version)) if label_is_valid(version) => Some(version.clone()),
                Some(_) => Err(fail(
                    ErrorCode::InvalidId,
                    "invalid project environment record",
                ))?,
            };
            Ok(Some(ProjectEnvironmentRecord {
                id: id.clone(),
                version,
            }))
        }
        Some(_) => Err(fail(
            ErrorCode::InvalidId,
            "invalid project environment record",
        )),
    }
}

/// The environment record of the bytes of a root layer (#628): the reader the library chain
/// uses for a store whose revision it has verified, so the recorded identity is read without
/// composing the whole stage.
pub use edit::project_environment_record_bytes;

/// Explicit property opinion in the owned edit layer, distinct from composition results.
#[derive(Debug, Clone, PartialEq)]
pub enum Opinion<T> {
    /// Keep the property declaration but erase its default (reveals weaker defaults).
    Absent,
    /// Author a USD value block (suppresses weaker defaults).
    Block,
    /// Author this exact typed value.
    Value(T),
    /// Remove the property spec from the selected layer (reveals weaker opinions).
    Remove,
}

/// The numbering prefix of one assembly, stored with [`ASSEMBLY_START`]. An assembly without the
/// two takes the assembly series of the numbering settings.
pub const ASSEMBLY_PREFIX: &str = "steel:assembly:prefix";
/// The number the series of one assembly starts with; see [`ASSEMBLY_PREFIX`].
pub const ASSEMBLY_START: &str = "steel:assembly:startNumber";

/// Names of the A09 numbering properties of a plate, beam, column or assembly. A reader outside
/// this crate (IFC and BOM export) reads exactly these three: the mark of an element is its
/// series prefix followed by its number, with a `-` between them for an assembly.
pub const MARK_SERIES: &str = "steel:numbering:series";
/// See [`MARK_SERIES`].
pub const MARK_NUMBER: &str = "steel:numbering:number";
/// The record of the approval that wrote the mark (settings and preview token), stored with every
/// mark so a later read can tell whether the model still matches what was approved.
pub const MARK_BASIS: &str = "steel:numbering:basis";
/// Longest series prefix in characters.
pub const MARK_MAX_SERIES: usize = 16;
/// Longest approval record in bytes.
pub const MARK_MAX_BASIS: usize = 512;

/// The approved mark of one element (A09): where it stands in its numbering series and the
/// record of the approval. The engine decides the values; this library stores and bounds them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mark {
    /// Series prefix: at most 16 of letters, digits, `_` and `-`. May be empty.
    pub series: String,
    /// Number in the series, at most `i32::MAX`.
    pub number: u32,
    /// Approval record: printable ASCII, at most 512 bytes.
    pub basis: String,
}

/// Explicit optional material relationship edit; omission of a change means no edit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MaterialOpinion {
    /// Set one immutable definition target, identified by its full content digest.
    Target(ContentDigest),
    /// Explicit empty target list, masking a weaker relationship.
    Empty,
    /// Remove the relationship spec from the edit layer.
    Remove,
}

/// Rigid F04 placement, with no normalization or implicit identity fallback.
#[derive(Debug, Clone, PartialEq)]
pub struct Placement {
    /// Translation in millimetres.
    pub translation_mm: [f64; 3],
    /// Quaternion in F04 x,y,z,w order; mapped to USD real-first storage.
    pub orientation_xyzw: [f64; 4],
}

/// Supported authored shapes; all engineering validation must already have run in the engine.
#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    /// A01 assembly: a grouping target of `bim:partOf` with no shape inputs, no material and no
    /// derived body. Its placement must be the identity in this slice.
    Assembly,
    /// An element whose shape belongs to a discipline (#795): its kind, attributes and bounds
    /// are answered by the shape's own hook. The weld, the A05 bolt group and the A14.3 bolt
    /// group are built with the steel discipline facade's `weld`, `bolt` and `bolt_group`
    /// constructors.
    Discipline(HookedShape),
    /// T01 grid, with no authored engineering body.
    Grid(beamcraft_model::grid::Grid),
    /// T02 construction object: a helper point, line, circle or plane with no engineering body,
    /// authored in world millimetres. Its placement must be the identity.
    Construction(beamcraft_model::construction::ConstructionObject),
    /// D06 annotation: a hand-placed dimension, mark or leader whose anchors are stored
    /// qualified FeatureId texts. No engineering body; its placement must be the identity.
    Annotation(beamcraft_model::annotation::Annotation),
    /// Q03 recorded input: a declared joint intent or a recorded gap requirement. No
    /// engineering body; its placement must be the identity.
    Record(beamcraft_model::record::Record),
    /// D2 level (a storey): an element of kind `level` with a stored elevation, no material and no
    /// derived body. Plates, beams and columns are assigned to it by [`Change::Level`]. Its
    /// placement must be the identity: the elevation is a value, never a pose.
    Level {
        /// Elevation in millimetres, finite and at most 1,000,000,000 in magnitude.
        elevation_mm: f64,
    },
}

/// Complete initial element, after host authorization and F04/F06 engineering validation.
#[derive(Debug, Clone, PartialEq)]
pub struct Element {
    /// Full UUIDv7, never a caller-controlled USD path.
    pub id: String,
    /// Explicit user label.
    pub name: String,
    /// Authored parameters.
    pub shape: Shape,
    /// Explicit rigid placement.
    pub placement: Placement,
    /// Optional immutable material; absence means unknown.
    pub material: Option<ContentDigest>,
}

/// Contributor/engine-supplied immutable definitions, never a vendor catalogue.
#[derive(Debug, Clone, PartialEq)]
pub enum Definition {
    /// Material with explicitly optional density.
    Material {
        /// Density in kg/m3; None remains unknown.
        density_kg_m3: Option<f64>,
        /// Declared grade, a label only.
        grade: Option<String>,
        /// Declared standard of the grade, a label only.
        standard: Option<String>,
        /// Readable name (prim `displayName` metadata), part of the definition content.
        display_name: Option<String>,
    },
    /// A definition whose content belongs to a discipline (#795): its kind token, its category,
    /// its attributes, their bounds and its readable name are answered by the definition's own
    /// hook, so the platform never matches on a discipline's definition kind.
    Discipline(HookedDefinition),
}

/// Pinned definition with verified canonical USD bytes, not a second persisted model.
#[derive(Debug, Clone, PartialEq)]
pub struct Resource {
    /// Full SHA-256 of the isolated definition layer returned by [`Self::bytes`].
    pub digest: ContentDigest,
    /// Complete logical definition.
    pub definition: Definition,
}
impl Resource {
    /// Validates and pins a definition to its canonical codeless USD layer bytes.
    pub fn new(definition: Definition) -> Result<Self, Diagnostic> {
        let bytes = edit::definition_bytes(&definition)?;
        Ok(Self {
            digest: Sha256::digest(&bytes).map_err(|_| limit())?,
            definition,
        })
    }
    /// Recomputes exact identity bytes; callers must not substitute a different definition.
    pub fn bytes(&self) -> Result<Vec<u8>, Diagnostic> {
        let bytes = edit::definition_bytes(&self.definition)?;
        if Sha256::digest(&bytes).map_err(|_| limit())? != self.digest {
            return Err(corrupt());
        }
        Ok(bytes)
    }
}

/// Quantity records stored beside a derived mesh (F04 section 5): each has a status, an optional
/// value and the signature of the inputs it was computed from, so a reader can tell a current
/// record from a stale one without trusting it. Computed by the engine; this library only stores,
/// bounds and reads them.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredQuantities {
    /// Volume in mm3.
    pub volume_mm3: f64,
    /// `current`, `stale` or `unknown`.
    pub volume_status: String,
    /// Mass in kg, present exactly for a `current` mass.
    pub mass_kg: Option<f64>,
    /// `current`, `stale` or `unknown`.
    pub mass_status: String,
    /// Signature of the shape inputs of the volume.
    pub shape_signature: ContentDigest,
    /// Signature of the mass inputs: the shape signature and the density or its absence.
    pub mass_signature: ContentDigest,
    /// Algorithm label of the volume record, at most 128 bytes.
    pub algorithm: String,
}

/// Already computed F06 mesh data; no geometry or quantity algorithm runs in this crate.
#[derive(Debug, Clone, PartialEq)]
pub struct Mesh {
    /// Owning element UUIDv7.
    pub id: String,
    /// Verified engine shape signature, not a certification by this library.
    pub shape_key: ContentDigest,
    /// Standard USD point3f buffer, element-local millimetres.
    pub points_mm: Vec<[f32; 3]>,
    /// Polygon sizes.
    pub face_counts: Vec<i32>,
    /// Flattened point indices.
    pub indices: Vec<i32>,
    /// Optional stored quantity records of this body. A rewrite replaces them as a whole.
    pub quantities: Option<StoredQuantities>,
    /// The U12 reduced level: cuts kept, holes dropped. Authored as `<part>/Reduced`
    /// (`purpose = default`, `bim:exact = false`) when its body differs from the full one.
    /// Never carries quantities: engineering reads the full mesh only.
    pub reduced: Option<Box<Mesh>>,
    /// The U12 simplified level: no cuts and no holes. Authored as `<part>/Proxy`
    /// (`purpose = proxy`, `bim:exact = false`) when its body differs from the full and the
    /// reduced one. Never carries quantities.
    pub proxy: Option<Box<Mesh>>,
    /// The U12 axis level of a member: the element-local axis points, authored as
    /// `<part>/Axis` (linear `BasisCurves`, `purpose = guide`, `bim:exact = false`).
    /// A plate has no axis data in storage and authors none.
    pub axis: Option<Vec<[f64; 3]>>,
}

/// One explicit grid binding of a placed element (T01.8): the element follows the named
/// grid's frame and stores its geometry in the grid's local frame, so the world geometry is
/// derived at read time and a shared-grid edit never rewrites the follower.
#[derive(Debug, Clone, PartialEq)]
pub struct FollowRecord {
    /// Full UUIDv7 of the followed grid.
    pub grid: String,
    /// The element's axis points in the grid's local frame; `z` is kept as authored.
    pub local_axis_mm: Vec<[f64; 3]>,
    /// The grid frame at bind time, stored with the binding so every read derives the rigid
    /// motion the follower made from this frame to the grid's current one (issue 569 item 7).
    pub frame: beamcraft_model::grid::GridFrameSnapshot,
}

/// The payload of [`Change::Follow`]: bind to a grid, or release with the world state the
/// element carries from now on.
#[derive(Debug, Clone, PartialEq)]
pub enum FollowBinding {
    /// Bind to the grid: the record is authored and the stored world axis points stay as the
    /// frozen snapshot of the binding event, untouched until the release overwrites them.
    Bind(FollowRecord),
    /// Release: the record is erased and the derived world pose — the axis points and the
    /// placement the world was derived with — is restored as the plain storage truth (issue
    /// 569 item 7). One semantic operation: the pose lands with the record erase, so the
    /// bound-element edit guard never sees a hand placement rewrite.
    Release {
        /// The element-local axis points for the released placement.
        axis_mm: Vec<[f64; 3]>,
        /// The released rigid pose (the followed placement the axis is local to).
        placement: Placement,
    },
}

/// Closed batch items, produced by a trusted engine, never raw USD setters.
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    /// Author a new complete element.
    Create(Element),
    /// Replace validated grid-family attributes without changing its frame or identity.
    Grid {
        /// Existing GridId.
        id: String,
        /// Complete replacement record from the grid engine.
        grid: beamcraft_model::grid::Grid,
    },
    /// Update only the user label.
    Label {
        /// Full target UUIDv7.
        id: String,
        /// Exact new label.
        name: String,
    },
    /// Replace the elevation of a level; its label is a separate [`Change::Label`].
    LevelElevation {
        /// Full target UUIDv7.
        id: String,
        /// New elevation in millimetres.
        elevation_mm: f64,
    },
    /// Set the authored integer class of a steel part.
    PartClass {
        /// Full target UUIDv7.
        id: String,
        /// Class from the engine's typed command.
        class: i32,
    },
    /// An edit that belongs to a discipline (#795): its target kind, groups, bounds and
    /// attribute writes are answered by the change's own hook. The replacement of an A14.3 bolt
    /// group is built with the steel discipline facade's `replace_bolt_group`.
    Discipline(HookedChange),
    /// Change the optional material relationship.
    Material {
        /// Full target UUIDv7.
        id: String,
        /// Exact authored relationship opinion.
        opinion: MaterialOpinion,
    },
    /// Replace rigid placement, preserving shape inputs.
    Placement {
        /// Full target UUIDv7.
        id: String,
        /// Explicit rigid pose.
        placement: Placement,
    },
    /// Transfer a complete validated engine result to the derived layer.
    Mesh(Mesh),
    /// Remove the whole element: its authored prim in the authored layer and its result prims in
    /// the derived layer. The caller proves with [`Author::check_delete`] that nothing links to
    /// it; the definitions it pinned are immutable and stay.
    Delete {
        /// Full target UUIDv7.
        id: String,
    },
    /// R01: author a new wrapper around a foreign source whose layer is already a non-owned entry
    /// of the manifest. The only foreign-facing opinion written is the reference arc.
    AttachReference(Reference),
    /// R01: write or clear the explicit units and up-axis interpretation on the owned units level
    /// of a wrapper. The foreign content is never touched.
    ReferenceUnits {
        /// Full target UUIDv7 of the wrapper.
        id: String,
        /// The interpretation to store, or `None` to clear it.
        interpretation: Option<UnitsInterpretation>,
    },
    /// R03: replace the pinned snapshot of an existing wrapper with a newer version of its
    /// source. The pin attributes and the arc are replaced as a whole; the units interpretation
    /// is cleared (it is stored with the digest it was made for); the placement, the label and
    /// the foreign content are not touched. The new source layer must already be a non-owned
    /// manifest entry with exactly the pinned bytes.
    ReferenceSource {
        /// Full target UUIDv7 of the wrapper.
        id: String,
        /// The new snapshot, at its new version.
        source: SourcePin,
    },
    /// Set or remove the one `bim:partOf` record of an element (A01). The target must be an owned
    /// assembly; kinds, cardinality, self-links and cycles are re-checked on the candidate.
    PartOf {
        /// Full source UUIDv7: the part.
        id: String,
        /// Full UUIDv7 of the assembly, or `None` for an explicit empty record (a detach).
        assembly: Option<String>,
    },
    /// Name the one main part of an assembly (A16.1). The record lives on the assembly; the
    /// target must be a direct part of it, re-checked on the candidate. There is no clear: the
    /// record is replaced by naming another part, and detaching the main part is refused.
    MainPart {
        /// Full source UUIDv7: the assembly.
        id: String,
        /// Full UUIDv7 of the main part.
        part: String,
    },
    /// Set the numbering series of one assembly: its own prefix and start number.
    AssemblySeries {
        /// Full target UUIDv7: the assembly.
        id: String,
        /// The prefix of its mark; may be empty.
        prefix: String,
        /// The first number of the series.
        start: u32,
    },
    /// Set or remove the one `bim:level` record of a plate, beam or column (D2). The target must
    /// be an active owned level; kind, cardinality and dangling targets are re-checked on the
    /// candidate.
    Level {
        /// Full source UUIDv7: the plate, beam or column.
        id: String,
        /// Full UUIDv7 of the level, or `None` for an explicit empty record (an unassignment).
        level: Option<String>,
    },
    /// Bind a placed element to a grid or release the binding (T01.8). Binding authors the
    /// follow record and keeps the stored world axis points as the frozen snapshot of the
    /// binding event; releasing erases the record and restores the given world axis points.
    /// The world geometry of a bound element is derived at read time, so a shared-grid edit
    /// never rewrites the follower.
    Follow {
        /// Full source UUIDv7: the bound element.
        id: String,
        /// The binding to store, or the release with the current world axis points.
        binding: FollowBinding,
    },
    /// Write the approved mark of a plate, beam, column or assembly (A09): three optional
    /// properties of the element in the authored layer, replaced as a whole. Nothing derived
    /// depends on a mark, so no result is invalidated.
    Mark {
        /// Full target UUIDv7.
        id: String,
        /// The mark to store.
        mark: Mark,
    },
    /// Define one user attribute in the schema scope (I04): the complete definition prim
    /// `/World/Definitions/Attributes/<name>`. The engine has refused a duplicate name.
    AttrDefine {
        /// The complete definition, admitted by the model crate.
        def: beamcraft_model::attribute::AttrDef,
    },
    /// Remove one user-attribute definition (I04); stored values are never touched, so an
    /// unknown attribute stays stored and shown.
    AttrUndefine {
        /// The attribute name.
        name: String,
    },
    /// Store or remove one user-attribute value of one element (I04): one targeted
    /// `bim:attr:<name>` property, never a rewrite of the prim's property set, so unknown
    /// attributes survive every edit.
    AttrSet {
        /// Full target UUIDv7.
        id: String,
        /// The attribute name.
        name: String,
        /// The value, or `None` to remove the property.
        value: Option<beamcraft_model::attribute::AttrValue>,
    },
    /// Save one schedule template (I05): the complete definition prim
    /// `/World/Definitions/Schedules/<name>` whose one property carries the admitted
    /// version-1 template JSON. The engine has refused a duplicate name.
    ScheduleDefine {
        /// The template name.
        name: String,
        /// The template document, admitted against the pinned attribute state.
        template: String,
    },
    /// Remove one stored schedule template (I05). Nothing references a template
    /// structurally, so the removal never touches elements or attribute values.
    ScheduleUndefine {
        /// The template name.
        name: String,
    },
}
impl Change {
    pub(super) fn key(&self) -> (&str, &'static str) {
        match self {
            Self::Create(e) => (&e.id, "lifecycle"),
            Self::Delete { id } => (id, "lifecycle"),
            Self::PartClass { id, .. } => (id, "steel:class"),
            Self::Label { id, .. } => (id, "bim:name"),
            Self::Grid { id, .. } => (id, "bim:grid"),
            Self::LevelElevation { id, .. } => (id, "bim:elevationMm"),
            Self::Discipline(hook) => (hook.0.target(), hook.0.group_key()),
            Self::Material { id, .. } => (id, "bim:material"),
            Self::Placement { id, .. } => (id, "placement"),
            Self::Mesh(m) => (&m.id, "derived"),
            Self::AttachReference(r) => (&r.id, "lifecycle"),
            Self::ReferenceUnits { id, .. } => (id, "reference:units"),
            Self::ReferenceSource { id, .. } => (id, "reference:source"),
            Self::PartOf { id, .. } => (id, "bim:partOf"),
            Self::MainPart { id, .. } => (id, "bim:mainPart"),
            Self::AssemblySeries { id, .. } => (id, "steel:assembly"),
            Self::Level { id, .. } => (id, "bim:level"),
            Self::Follow { id, .. } => (id, "steel:grid:follows"),
            Self::Mark { id, .. } => (id, "steel:numbering"),
            Self::AttrDefine { .. } | Self::AttrUndefine { .. } => {
                (ATTR_SCHEMA_IDENTITY, "bim:attr:schema")
            }
            // Schedule templates share the definition-scope conflict domain (I05): one schema
            // edit at a time, never a conflict with an element edit.
            Self::ScheduleDefine { .. } | Self::ScheduleUndefine { .. } => {
                (ATTR_SCHEMA_IDENTITY, "bim:attr:schema")
            }
            Self::AttrSet { id, .. } => (id, "bim:attr"),
        }
    }
}

/// Semantic dependency groups. Property-name inequality is never sufficient for independence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    /// Existence and identity.
    Lifecycle,
    /// User label.
    Label,
    /// Complete authored shape inputs and profile.
    ShapeInputs,
    /// Rigid placement and world-measurement dependencies.
    Placement,
    /// Material relationship and definition.
    Material,
    /// Geometry, quantities and dependent signatures.
    Derived,
    /// Links to immutable definitions.
    Relationship,
    /// The user-attribute values of an element (I04).
    Attributes,
}
/// Engine-derived conservative footprint entry.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Footprint {
    /// Complete element UUIDv7 or immutable content digest.
    pub identity: String,
    /// Semantic dependency group.
    pub group: Group,
}

/// Complete isolated prepare request. The host retains logical command/canonical replay bytes.
pub struct Prepare {
    /// Still-live complete context.
    pub context: Context,
    /// Logical F04 UUIDv7.
    pub op_id: String,
    /// Trusted creation actor, never taken from model bytes.
    pub actor: String,
    /// Exact mapping pin.
    pub schema: SchemaIdentity,
    /// New immutable resources; their identities are recomputed before use.
    pub resources: Vec<Resource>,
    /// Closed changes, at most the smaller of 4096 and the stage value budget.
    pub changes: Vec<Change>,
}
/// The host-authorized write scope of one batch, derived from the workspace's trusted scope
/// state, never from client claims (U19). Layer names are authored layer names of the store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditScope {
    /// The authored layer new elements are created in (the active section/zone scope).
    pub write_layer: String,
    /// Authored layers whose existing elements this batch may edit, including `write_layer`.
    pub allowed: BTreeSet<String>,
    /// Common-data layers (grids/levels): edits only with `shared_authorized` (`DV-SCOPE-004`).
    pub shared: BTreeSet<String>,
    /// Whether this batch is an explicitly authorized shared command.
    pub shared_authorized: bool,
}
/// Host-selected edit targets; ownership must also be proved from composition provenance.
#[derive(Debug, Clone)]
pub struct EditTargets {
    /// Existing owned USDA authored layer.
    pub authored: String,
    /// Existing, distinct owned USDA derived layer.
    pub derived: String,
}
/// Opaque candidate incarnation, scoped to one owner and one pinned live view.
#[derive(Debug, Clone)]
pub struct CandidateToken(Arc<()>);
/// Bounded prepare result; it proves neither acceptance nor publication.
#[derive(Debug, Clone)]
pub struct Prepared {
    /// Opaque candidate token.
    pub token: CandidateToken,
    /// Matching logical operation.
    pub op_id: String,
    /// Admitted schema pin.
    pub schema: SchemaIdentity,
    /// Exact owned layer bytes and digests (unchanged source layers are retained verbatim).
    pub layers: Vec<Asset>,
    /// The layers the host did not select as owned (foreign sources), byte for byte as they were
    /// supplied. They are never rewritten; a revision keeps them as external entries.
    pub retained: Vec<Asset>,
    /// Exact local authored opinions for changed supported fields, ordered by UUID/attribute.
    /// These describe the selected edit layer, not resolved weaker defaults.
    pub opinions: Vec<AuthoredItem>,
    /// Conservative semantic read set.
    pub reads: BTreeSet<Footprint>,
    /// Conservative semantic write set.
    pub writes: BTreeSet<Footprint>,
    /// Separate structural validator result; no external usdchecker claim.
    pub validation: Validation,
}
/// Closed supported-field authored snapshot item, produced by the wrapper, never a setter.
#[derive(Debug, Clone, PartialEq)]
pub struct AuthoredItem {
    /// Full matching element UUIDv7.
    pub element_id: String,
    /// Fixed schema field name from the supported mapping.
    pub attribute: &'static str,
    /// Fixed USD type name; relationships use `rel`.
    pub type_name: &'static str,
    /// Exact local opinion; missing property specs are reported as Remove.
    pub opinion: Opinion<Value>,
}
/// Trusted host decision gate. This library cannot authenticate a durable ledger claim.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Proven durable host acceptance, required for install.
    Accepted,
    /// Proven durable host rejection, permits discard.
    Rejected,
    /// Host has not started recording a decision, permits discard.
    Undecided,
    /// Recording may have occurred: preserve the candidate and query the host ledger.
    Unknown,
}
/// Fixed-rule structural validation receipt, bounded independently of model strings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Validation {
    /// Exact rule profile and implementation version.
    pub profile: &'static str,
    /// Fixed rules successfully checked.
    pub rules: &'static [&'static str],
    /// Complete snapshot prim count checked.
    pub prims: usize,
}

struct Pending {
    token: CandidateToken,
    op_id: String,
    request: OpenRequest,
    candidate: backend::Candidate,
}
/// One stage owner, one isolated candidate; no shared mutable stage or transport implementation.
pub struct Author {
    reader: Reader,
    request: OpenRequest,
    targets: EditTargets,
    /// The authorized section/zone write scope of this authoring session (U19, F10 0.2
    /// `DV-SCOPE-001..004`), or `None` for the unscoped 0.1 behaviour.
    scope: Option<EditScope>,
    pending: Option<Pending>,
}
impl Author {
    /// Opens verified bytes and checks edit-target participation/ownership and schema compatibility.
    /// `scope` is the host-authorized write scope; when present, the edit target must name
    /// its write layer and every admission check of [`Self::prepare`] becomes scope-aware.
    pub fn open(
        request: OpenRequest,
        targets: EditTargets,
        scope: Option<EditScope>,
        schema: SchemaIdentity,
        control: &Control,
    ) -> Result<(Self, Opened), Diagnostic> {
        validate::schema(schema)?;
        let mut reader = Reader::default();
        let mut opened = reader.open(request.clone(), control)?;
        opened.capabilities.mutations = true;
        edit::targets(&request, &targets)?;
        let prims = &reader.pinned(&opened.context)?.prims;
        validate::snapshot(prims, &opened.metadata)?;
        reference::layers(&request, prims)?;
        Ok((
            Self {
                reader,
                request,
                targets,
                scope,
                pending: None,
            },
            opened,
        ))
    }
    /// Reads the pinned composed snapshot, including inert unknown attributes/relationships.
    pub fn read(
        &self,
        context: &Context,
        cursor: Option<&Cursor>,
        control: &Control,
    ) -> Result<Page, Diagnostic> {
        self.reader.read(context, cursor, control)
    }
    /// Validates privately and retains at most one candidate; failure leaves all live bytes intact.
    pub fn prepare(
        &mut self,
        mut input: Prepare,
        control: &Control,
    ) -> Result<Prepared, Diagnostic> {
        control.check()?;
        validate::schema(input.schema)?;
        if let Some(scope) = &self.scope
            && scope.write_layer != self.targets.authored
        {
            return Err(fail(
                ErrorCode::InvalidArgument,
                "the edit target is not the authorized write layer",
            ));
        }
        let live = self.reader.pinned(&input.context)?;
        if self.pending.is_some() {
            return Err(fail(
                ErrorCode::DependencyConflict,
                "candidate already prepared",
            ));
        }
        if !uuid7(&input.op_id) || !uuid7(&input.actor) {
            return Err(fail(
                ErrorCode::InvalidId,
                "invalid operation or actor identity",
            ));
        }
        let b = self.request.budgets;
        if input.changes.is_empty() && input.resources.is_empty() {
            return Err(fail(ErrorCode::InvalidArgument, "empty authored batch"));
        }
        if input.changes.len() > b.values.min(4096) || input.resources.len() > b.prims {
            return Err(limit());
        }
        validate::input_bounds(&input, b)?;
        input.changes.sort_by(|a, b| a.key().cmp(&b.key()));
        if input
            .changes
            .windows(2)
            .any(|v| matches!(v, [a,b] if a.key() == b.key()))
        {
            return Err(fail(
                ErrorCode::MalformedCommand,
                "duplicate normalized change key",
            ));
        }
        let (reads, writes) = validate::changes(&input, self.scope.as_ref(), &live.prims, b)?;
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let apply_started = std::time::Instant::now();
            let (mut request, opinions) =
                edit::apply(&self.request, &self.targets, &input, &live.prims, control)?;
            crate::backend::s1probe(&format!(
                "AUTH apply_ms={}",
                apply_started.elapsed().as_millis()
            ));
            request.identity.generation = request
                .identity
                .generation
                .checked_add(1)
                .ok_or_else(limit)?;
            request.manifest = request.manifest_digest()?;
            let open_started = std::time::Instant::now();
            let candidate = backend::open(request.clone(), control)?;
            crate::backend::s1probe(&format!(
                "AUTH open_ms={}",
                open_started.elapsed().as_millis()
            ));
            let snap_started = std::time::Instant::now();
            let validation = validate::snapshot(&candidate.prims, &candidate.metadata)?;
            crate::backend::s1probe(&format!(
                "AUTH snap_ms={}",
                snap_started.elapsed().as_millis()
            ));
            let ref_started = std::time::Instant::now();
            reference::layers(&request, &candidate.prims)?;
            crate::backend::s1probe(&format!(
                "AUTH ref_ms={}",
                ref_started.elapsed().as_millis()
            ));
            control.check()?;
            Ok::<_, Diagnostic>((request, candidate, opinions, validation))
        }))
        .map_err(|_| {
            fail(
                ErrorCode::BackendUnavailable,
                "backend unwound while preparing authored layers",
            )
        })??;
        let (request, candidate, opinions, validation) = result;
        let token = CandidateToken(Arc::new(()));
        let output = Prepared {
            token: token.clone(),
            op_id: input.op_id.clone(),
            schema: input.schema,
            layers: request
                .assets
                .iter()
                .filter(|a| request.owned_layers.contains(&a.name))
                .cloned()
                .collect(),
            retained: request
                .assets
                .iter()
                .filter(|a| !request.owned_layers.contains(&a.name))
                .cloned()
                .collect(),
            opinions,
            reads,
            writes,
            validation,
        };
        control.check()?;
        self.pending = Some(Pending {
            token,
            op_id: input.op_id,
            request,
            candidate,
        });
        Ok(output)
    }
    fn candidate(
        &self,
        context: &Context,
        token: &CandidateToken,
        op_id: &str,
    ) -> Result<(), Diagnostic> {
        self.reader.pinned(context)?;
        if !self
            .pending
            .as_ref()
            .is_some_and(|p| Arc::ptr_eq(&p.token.0, &token.0) && p.op_id == op_id)
        {
            return Err(fail(
                ErrorCode::StaleWorkspace,
                "candidate is no longer live",
            ));
        }
        Ok(())
    }
    /// Installs only after host acceptance. No ledger record or durable publication is created here.
    /// Cancellation after proven acceptance returns OUTCOME_UNKNOWN and retains the candidate.
    pub fn install(
        &mut self,
        context: &Context,
        token: &CandidateToken,
        op_id: &str,
        decision: Decision,
        control: &Control,
    ) -> Result<Opened, Diagnostic> {
        self.candidate(context, token, op_id)?;
        if decision != Decision::Accepted || control.check().is_err() {
            return Err(fail(
                ErrorCode::OutcomeUnknown,
                "installation requires proven host acceptance and recovery",
            ));
        }
        // No fallible upstream work remains after this acceptance/cancellation gate.
        // A cancellation racing after it cannot undo proven acceptance or fabricate rollback.
        let pending = self.pending.take().ok_or_else(corrupt)?;
        let mut opened = self.reader.install_checked(pending.candidate);
        opened.capabilities.mutations = true;
        self.request = pending.request;
        Ok(opened)
    }
    /// Discards before recording or after proven rejection; uncertainty/acceptance retains the candidate.
    pub fn discard(
        &mut self,
        context: &Context,
        token: &CandidateToken,
        op_id: &str,
        decision: Decision,
        control: &Control,
    ) -> Result<(), Diagnostic> {
        control.check()?;
        self.candidate(context, token, op_id)?;
        if !matches!(decision, Decision::Undecided | Decision::Rejected) {
            return Err(fail(
                ErrorCode::OutcomeUnknown,
                "candidate decision must be resolved by host",
            ));
        }
        self.pending = None;
        Ok(())
    }
    /// Complete immutable manifest for host-owned storage; this is never an atomic save operation.
    pub fn export(&self, context: &Context, control: &Control) -> Result<Vec<Asset>, Diagnostic> {
        control.check()?;
        self.reader.pinned(context)?;
        Ok(self.request.assets.clone())
    }
}

/// Separate offline structural validator using the real bounded reader, not external usdchecker.
/// F04/F06 engineering admission and platform/SDK conformance remain separate gates.
pub fn validate_layers(
    request: OpenRequest,
    schema: SchemaIdentity,
    control: &Control,
) -> Result<Validation, Diagnostic> {
    validated(&request, schema, control).map(|(_, validation)| validation)
}

/// The rules of [`validate_layers`], in one place, with the candidate that passed them:
/// [`Reader::open_validated`] installs that candidate, so a rule added here applies to both.
fn validated(
    request: &OpenRequest,
    schema: SchemaIdentity,
    control: &Control,
) -> Result<(backend::Candidate, Validation), Diagnostic> {
    validate::schema(schema)?;
    let candidate = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let candidate = backend::open(request.clone(), control)?;
        edit::schema_pins(request)?;
        reference::layers(request, &candidate.prims)?;
        Ok::<_, Diagnostic>(candidate)
    }))
    .map_err(|_| {
        fail(
            ErrorCode::BackendUnavailable,
            "backend unwound during validation",
        )
    })??;
    let validation = validate::snapshot(&candidate.prims, &candidate.metadata)?;
    Ok((candidate, validation))
}

impl Reader {
    /// [`validate_layers`] and then [`Reader::open`] of the same request, in one pass: the
    /// structural rules run on the very candidate that is then installed, so the stage is parsed
    /// and composed once instead of twice. The checks, their order, codes and messages are those
    /// of the two calls in sequence, and nothing is installed unless every rule passed.
    pub fn open_validated(
        &mut self,
        request: OpenRequest,
        schema: SchemaIdentity,
        control: &Control,
    ) -> Result<(Opened, Validation), Diagnostic> {
        let (candidate, validation) = validated(&request, schema, control)?;
        let opened = self.install(candidate, control)?;
        Ok((opened, validation))
    }
}

/// The derived layer of one element (U15): the manifest name of the owned USDA file whose
/// sublayer carries exactly this element's `/Geometry` result prims. The engine creates the
/// file on the element's first mesh write and drops it with the element; every other edit of
/// the element rewrites this file alone, so unchanged elements are never re-serialized. The
/// instanceable reference composes the shared U11 body asset from the sibling
/// [`GEOMETRY_ASSET_LAYER`] with an explicit external target.
pub fn element_layer(id: &str) -> Result<String, Diagnostic> {
    let uuid = beamcraft_model::id::ElementId::parse(id)
        .map_err(|_| fail(ErrorCode::InvalidId, "invalid full element identity"))?;
    Ok(format!("derived/{}.usda", uuid.uuid().hex32()))
}

/// The owned layer holding the immutable U11 geometry assets of a project (U15): the bodies
/// live here once per distinct body, and every element file composes them by explicit
/// external reference. Referenced, never sublayered: the composition stays acyclic.
pub const GEOMETRY_ASSET_LAYER: &str = "derived/geometry.usda";

/// Whether `name` is an [`element_layer`] file, and the canonical hyphenated id of the element
/// it belongs to. The reversed seam the host, the rebase and the publication use to classify
/// per-element derived layers.
pub fn element_layer_id(name: &str) -> Option<String> {
    let hex = name.strip_prefix("derived/")?.strip_suffix(".usda")?;
    if hex.len() != 32 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    ))
}

/// The authored prim path of an element identity in a category; the seam a discipline hook
/// resolves target paths with.
pub fn element_path(id: &str, category: ElementCategory) -> Result<String, Diagnostic> {
    beamcraft_model::id::ElementId::parse(id)
        .map(|id| id.prim_path(category))
        .map_err(|_| {
            fail(ErrorCode::InvalidId, "invalid full element identity").with_rule("DV-BASE-001")
        })
}
fn shape_category(shape: &Shape) -> ElementCategory {
    match shape {
        Shape::Assembly => ElementCategory::Assembly,
        Shape::Discipline(hook) => hook.0.category(),
        Shape::Level { .. } => ElementCategory::Level,
        Shape::Grid(_) => ElementCategory::Grid,
        Shape::Construction(_) => ElementCategory::Construction,
        Shape::Annotation(_) => ElementCategory::Annotation,
        Shape::Record(_) => ElementCategory::Record,
    }
}
fn change_path(id: &str, input: &Prepare, prims: &[Prim]) -> Result<String, Diagnostic> {
    if let Some(p) = prims.iter().find(|p| p.element_id.as_deref() == Some(id)) {
        return Ok(p.path.clone());
    }
    for change in &input.changes {
        match change {
            Change::Create(e) if e.id == id => return element_path(id, shape_category(&e.shape)),
            Change::AttachReference(r) if r.id == id => {
                return element_path(id, ElementCategory::Reference);
            }
            _ => (),
        }
    }
    Err(fail(ErrorCode::NotFound, "element not found"))
}
/// Resolve a relationship by identity before checking its semantic kind. A missing identity
/// retains its expected-category path so the candidate reports a dangling relationship.
pub fn target_path(
    id: &str,
    category: ElementCategory,
    input: &Prepare,
    prims: &[Prim],
) -> Result<String, Diagnostic> {
    change_path(id, input, prims).or_else(|error| {
        if error.code == ErrorCode::NotFound {
            element_path(id, category)
        } else {
            Err(error)
        }
    })
}
fn definition_category(definition: &Definition) -> DefinitionCategory {
    match definition {
        Definition::Material { .. } => DefinitionCategory::Material,
        Definition::Discipline(hook) => hook.0.category(),
    }
}
pub(super) fn definition_path(digest: ContentDigest, category: DefinitionCategory) -> String {
    category.path(digest)
}
/// The refusal for an invalid authored field value; the seam's generic rejection.
pub fn invalid() -> Diagnostic {
    fail(ErrorCode::InvalidArgument, "invalid authored field value")
}

#[cfg(test)]
mod pin_tests {
    use super::*;
    #[test]
    fn current_and_compatible_corner_mappings_are_accepted() {
        assert!(pin_accepted(&schema_identity().unwrap().digest.to_string()).unwrap());
        assert!(
            pin_accepted("1adf2e03017362cb58d315db3daec11d67f0b3ed0083b7274f560c89c59e86e1")
                .unwrap()
        );
        let before_p13 =
            SCHEMA_DESCRIPTOR.replace("steel:member:pathType=token(arc,optional);", "");
        assert!(
            !pin_accepted(&Sha256::digest(before_p13.as_bytes()).unwrap().to_string()).unwrap()
        );
        let before_corner_edits = SCHEMA_DESCRIPTOR.replace("|Corners|", "|");
        assert!(
            !pin_accepted(
                &Sha256::digest(before_corner_edits.as_bytes())
                    .unwrap()
                    .to_string()
            )
            .unwrap()
        );
        let before_f10 = SCHEMA_DESCRIPTOR
            .replace("bim:isDeactivated=bool(optional,default=false);", "")
            .replace("steel:connection:type=token(weld|bolt_group);", "");
        let old_pin = Sha256::digest(before_f10.as_bytes()).unwrap();
        assert!(!pin_accepted(&old_pin.to_string()).unwrap());
        for pin in [
            "f351bf3e2d6f52dc65605dd48c44dae4fbee940b3c69ffcf8e558792b2a7ce37",
            "0311df71b2f7a4bd7b19e87ca7daef1884e989bd099bca24ee165de8e6bc310c",
            "085a4f27db4ba0e60eea1a88630df1ab9984930a8e4e4a9bd4f3eb31f812d012",
            "70fc49a1d81314a6599284532bd2d45c18f77b4318266238cc6923b25c05f28e",
            "74580523c1bbf5ed0f440d6c054e705586970128feb0bb6b973951f69955cbcd",
            "960c23cae54987cab86028cde90e360eb44ed64f8b6847f3c4f98b02d630ef56",
            "b799ae17004c22a5c2eaf7512367f919aec4b82b9b4b223166310286e1414b5b",
            "b8c4a0cbfcb62a1bc9662d74965d5cc6f3cb945870a461af3fe8a8bc89352978",
            "cf6afbdfecf652ea85f9b89319a4cda389b64ce3bd71ca63e268ea4c1007ec86",
            "fdaf890401a7bf4d8d17eb84ad1901b461ff21f1e7cec1e93f9e71203b83865b",
            "",
            "unknown",
        ] {
            assert!(!pin_accepted(pin).unwrap(), "{pin}");
        }
    }
}

// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! The dimension calculator: the rules an agent calls to derive a dimension that a source
//! does not show, and never a guess.
//!
//! "I cannot read it" is not a result: an unreadable dimension is the start of a calculation.
//! Every rule states its basis — a geometric identity, or a clause of a public standard pinned
//! by document, edition and clause — and a rule that is not pinned here is refused, never
//! inferred. The member rules place the section in the engine's own member frame
//! ([`MemberFrame`]), so the answer is the frame the kernel builds, not a second convention. A
//! number a standard leaves to the design calculation is refused with that named. A length or
//! a point an agent records as a derived requirement is re-derived here from the recorded rule
//! and inputs before it is stored ([`verified`]), and audited the same way when a check reads the
//! record back ([`audited`]). The design note is `docs/design/calc.md`;
//! the pinned clauses and their retrieval are in section 15 of
//! `docs/contracts/q03-model-checks-draft-v0.1.md`.

use beamcraft_geom::{MemberFrame, Point3, Vec3};
use beamcraft_model::error::ErrorCode;
use beamcraft_model::limits::{COORDINATE_CAP_MM, DIMENSION_CAP_MM};

/// The most inputs one calculation takes, and so one recorded derivation carries.
pub const MAX_INPUTS: usize = beamcraft_model::record::MAX_DERIVED_INPUTS;

/// Where and when the SP 16.13330.2017 clauses of this module were read.
const SP16_RETRIEVED: &str =
    "2026-12-18, public text mirror named in section 3.1 of the Q03 contract";

/// Below this the member's flange planes count as vertical, or its axis as vertical.
const FLOOR: f64 = 1e-12;
const VERTICAL_AXIS: &str = "the axis is vertical: no station or plane lies across its run";
const FLANGES_VERTICAL: &str = "the flange planes are vertical for this axis and roll, so no point above or below the \
     axis lies on them; section-frame gives the extents";
const AXIS_NOT_ADMITTED: &str =
    "the axis is not admitted: its two points must differ and lie inside the coordinate range";
const ZERO_VECTOR: &str = "the two points coincide: a zero-length vector has no direction";

/// One value of an input or of a result: a number, a world point, or a token.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    /// A number, in the unit its input or result names.
    Scalar(f64),
    /// A world point `X,Y,Z` in millimetres, or a unit direction where the unit says so.
    Point([f64; 3]),
    /// A choice among the tokens a rule names.
    Text(String),
}

impl Value {
    /// The value of one `NAME=VALUE` text: a number, a point `X,Y,Z`, or a lower-case token.
    pub fn parse(text: &str) -> Option<Self> {
        if let Ok(number) = text.parse::<f64>() {
            return Some(Self::Scalar(number));
        }
        let mut numbers = text.split(',').map(str::parse::<f64>);
        match (
            numbers.next(),
            numbers.next(),
            numbers.next(),
            numbers.next(),
        ) {
            (Some(Ok(x)), Some(Ok(y)), Some(Ok(z)), None) => Some(Self::Point([x, y, z])),
            _ => Some(Self::Text(text.to_owned())),
        }
    }

    /// Whether the value may enter a calculation or leave one: finite, inside the coordinate
    /// range, and a bounded lower-case token.
    fn admitted(&self) -> bool {
        match self {
            Self::Scalar(v) => v.is_finite() && v.abs() <= COORDINATE_CAP_MM,
            Self::Point(p) => p
                .iter()
                .all(|c| c.is_finite() && c.abs() <= COORDINATE_CAP_MM),
            Self::Text(t) => {
                !t.is_empty()
                    && t.len() <= 32
                    && t.bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            }
        }
    }
}

/// What a rule rests on (Q03 contract section 1, rule 4: every result names its basis).
#[derive(Debug, Clone, PartialEq)]
pub enum Basis {
    /// A geometric identity; the statement says which.
    Geometry {
        /// The identity the results are computed from.
        statement: &'static str,
    },
    /// A clause of a public standard, pinned by document, edition and clause.
    Standard {
        /// The document, for example `SP 16.13330`.
        document: &'static str,
        /// The edition the clause was read in.
        edition: &'static str,
        /// The clause, with its tables and notes where they carry the numbers.
        clause: &'static str,
        /// When and where the clause text was read.
        retrieved: &'static str,
    },
}

/// One derived dimension: its value, its unit and the formula or rule it came from.
#[derive(Debug, Clone, PartialEq)]
pub struct Quantity {
    /// The stable name of the result.
    pub name: &'static str,
    /// The derived value.
    pub value: Value,
    /// `mm`, `rad`, `deg`, `ratio`, `unit`, or the unit of an input.
    pub unit: &'static str,
    /// The formula, for a geometric rule, or what the clause says, for a standard.
    pub formula: &'static str,
}

/// Why a rule did not answer. `missing_inputs` names what is absent — an input not given, or
/// the data a standard leaves to a design calculation — and is never "unreadable".
#[derive(Debug, Clone, PartialEq)]
pub struct Refused {
    /// The refusal code: `NOT_FOUND` for a rule that is not pinned, `INVALID_ARGUMENT` for an
    /// input, `UNSUPPORTED_GEOMETRY` for geometry the rule cannot decide,
    /// `DEPENDENCY_UNAVAILABLE` when the answer needs data the model does not hold.
    pub code: ErrorCode,
    /// What was refused, with the values that led there.
    pub message: String,
    /// The inputs or data whose absence kept the rule from answering.
    pub missing_inputs: Vec<String>,
}

impl Refused {
    fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            missing_inputs: Vec::new(),
        }
    }
    fn invalid(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::InvalidArgument, message)
    }
    fn geometry(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::UnsupportedGeometry, message)
    }
    fn undecided(message: impl Into<String>, missing: &[&str]) -> Self {
        Self {
            code: ErrorCode::DependencyUnavailable,
            message: message.into(),
            missing_inputs: missing.iter().map(|m| m.to_string()).collect(),
        }
    }
}

/// One pinned rule of the calculator.
#[derive(Debug)]
pub struct Rule {
    /// The stable id passed as `--rule`.
    pub id: &'static str,
    /// What the rule derives.
    pub title: &'static str,
    /// What it rests on.
    pub basis: Basis,
    /// The inputs, each `name (unit): meaning`, separated by `; `. Every input is required
    /// unless its meaning says it is optional.
    pub inputs: &'static str,
    compute: fn(&Inputs) -> Result<Vec<Quantity>, Refused>,
}

impl Rule {
    /// The declared inputs of the rule: name, unit and meaning.
    pub fn inputs(&self) -> Vec<(&'static str, &'static str, &'static str)> {
        self.inputs
            .split("; ")
            .map(|entry| {
                let (head, meaning) = entry.split_once(": ").unwrap_or((entry, ""));
                let (name, unit) = head.split_once(" (").unwrap_or((head, ""));
                (name, unit.strip_suffix(')').unwrap_or(unit), meaning)
            })
            .collect()
    }
}

/// Every pinned rule.
pub static RULES: &[Rule] = &[
    Rule {
        id: "points",
        title: "Length, run, rise, slope and angle between two points",
        basis: geometry("the vector between two world points"),
        inputs: "p1 (mm): first point X,Y,Z; p2 (mm): second point X,Y,Z",
        compute: points,
    },
    Rule {
        id: "member-station",
        title: "Axis, top and underside of a sloped or rolled member at a station",
        basis: geometry(
            "the member frame of geom::MemberFrame: the section's height axis is the \
             projection of world Z onto the plane normal to the axis, turned by the roll",
        ),
        inputs: "p1 (mm): start of the member axis X,Y,Z; p2 (mm): second point of the member axis X,Y,Z; h (mm): depth of the section along the member's height axis, the section being taken as its centred rectangle with a face at +h/2 and at -h/2 across the axis; station (mm): point X,Y,Z whose vertical plane, square to the horizontal run, fixes the station; roll (rad): roll about the axis, optional, 0 when absent",
        compute: member_station,
    },
    Rule {
        id: "member-intersection",
        title: "Point where a line meets the top, underside or axis line of a member",
        basis: geometry(
            "the member's fibre line is its axis moved along world Z by the flange offset; \
             two lines meet where their closest points coincide",
        ),
        inputs: "a1 (mm): start of the member axis X,Y,Z; b1 (mm): second point of the member axis X,Y,Z; h (mm): depth of the section along the member's height axis, the section being taken as its centred rectangle with a face at +h/2 and at -h/2 across the axis; a2 (mm): start of the line that meets the member X,Y,Z; b2 (mm): second point of that line X,Y,Z; side (token): the line of the member that is met, top, underside or axis; roll (rad): roll about the axis, optional, 0 when absent",
        compute: member_intersection,
    },
    Rule {
        id: "end-cut",
        title: "Square or plumb cut of a member end: the corners of the end face",
        basis: geometry(
            "a square cut is the section normal to the axis; a plumb cut is the vertical plane \
             square to the horizontal run; the corners sit half the depth along the height axis",
        ),
        inputs: "p1 (mm): start of the member axis X,Y,Z; p2 (mm): the axis point at the end, the vertical plane through it being square to the run; h (mm): depth of the section along the member's height axis, the section being taken as its centred rectangle with a face at +h/2 and at -h/2 across the axis; cut (token): square, normal to the axis, or plumb, vertical; corner (token): with a square cut, top or underside, the corner of the end face that lies in the plane through p2, optional; roll (rad): roll about the axis, optional, 0 when absent",
        compute: end_cut,
    },
    Rule {
        id: "section-frame",
        title: "Orientation and world extents of a section on any member axis",
        basis: geometry(
            "the certified member frame of geom::MemberFrame (F06 section 4), the frame the \
             kernel sweeps the section in",
        ),
        inputs: "p1 (mm): start of the member axis X,Y,Z; p2 (mm): end of the member axis X,Y,Z; h (mm): height of the section, along the member's height axis; b (mm): width of the section, across it; roll (rad): roll about the axis, optional, 0 when absent",
        compute: section_frame,
    },
    Rule {
        id: "plate-outline",
        title: "Length and width of a plate from its bolt rows, pitches and edge distances",
        basis: geometry("a rectangular bolt pattern: the edge distances bound each row"),
        inputs: "edge_along (mm): distance from a bolt centre to the plate edge along the row; edge_across (mm): distance from a bolt centre to the plate edge across the rows; pitch (mm): distance between the bolts of a row; count (count): bolts in a row, a whole number of at least 1; rows (count): rows of bolts, a whole number of at least 1, optional, 1 when absent; gauge (mm): distance between the rows, required when rows is above 1",
        compute: plate_outline,
    },
    Rule {
        id: "sp16-2017-bolt-spacing",
        title: "Least and greatest distances between bolts and from a bolt to an edge",
        basis: sp16("14.2.2; Table 40, items 1 and 2, as amended by Changes No. 5 and No. 6"),
        inputs: "d (mm): diameter of the bolt hole; ryn (N/mm2): nominal yield strength of the joined steel; edge (token): cut or rolled, the edge across the force, for the least distance across it, optional; t (mm): thickness of the thinnest outer element, for the greatest distances, optional",
        compute: sp16_bolt_spacing,
    },
    Rule {
        id: "sp16-2017-hole-diameter",
        title: "Diameter of a bolt hole from the bolt and its accuracy class",
        basis: sp16("14.2.8; Table 40, note 1"),
        inputs: "db (mm): diameter of the bolt; class (token): a or b, the accuracy class of the bolt; clearance (mm): hole diameter minus bolt diameter, 1, 2 or 3 for class b",
        compute: sp16_hole_diameter,
    },
    Rule {
        id: "sp16-2017-fillet-weld",
        title: "Greatest and least leg of a fillet weld, and the least lap",
        basis: sp16(
            "14.1.7 a), b) and d); Table 38 in the edition of Change No. 2, with its notes",
        ),
        inputs: "t (mm): thickness of the thinner welded element; T (mm): thickness of the thicker welded element; joint (token): double for a T-joint with two-sided fillets, a lap or a corner joint, single for a one-sided joint",
        compute: sp16_fillet_weld,
    },
    Rule {
        id: "sp16-2017-truss-gap",
        title: "Gap between a lattice member and the chord at a node of a welded truss",
        basis: sp16("15.2.3"),
        inputs: "t (mm): thickness of the gusset",
        compute: sp16_truss_gap,
    },
];

const fn geometry(statement: &'static str) -> Basis {
    Basis::Geometry { statement }
}

/// The basis of a rule of SP 16.13330.2017.
const fn sp16(clause: &'static str) -> Basis {
    Basis::Standard {
        document: "SP 16.13330",
        edition: "2017 with Amendments No. 1 to No. 6",
        clause,
        retrieved: SP16_RETRIEVED,
    }
}

/// The rule pinned under `id`.
pub fn rule(id: &str) -> Option<&'static Rule> {
    RULES.iter().find(|r| r.id == id)
}

/// The given inputs of one calculation, each with the source it was read from when a catalogue
/// answered it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Inputs {
    declared: Vec<(&'static str, &'static str, &'static str)>,
    given: Vec<(&'static str, Value, Option<String>)>,
}

impl Inputs {
    fn found(&self, name: &str) -> Option<&Value> {
        self.given
            .iter()
            .find(|(n, _, _)| *n == name)
            .map(|(_, value, _)| value)
    }
    fn missing(&self, name: &str) -> Refused {
        let (_, unit, meaning) = self
            .declared
            .iter()
            .find(|(n, _, _)| *n == name)
            .copied()
            .unwrap_or((name, "", ""));
        Refused {
            code: ErrorCode::InvalidArgument,
            message: format!("input {name} is required ({unit}): {meaning}"),
            missing_inputs: vec![name.to_owned()],
        }
    }
    fn scalar(&self, name: &str) -> Result<Option<f64>, Refused> {
        match self.found(name) {
            None => Ok(None),
            Some(Value::Scalar(v)) => Ok(Some(*v)),
            Some(_) => Err(Refused::invalid(format!("input {name} is a number"))),
        }
    }
    fn number(&self, name: &str) -> Result<f64, Refused> {
        self.scalar(name)?.ok_or_else(|| self.missing(name))
    }
    fn size(&self, name: &str, value: f64) -> Result<f64, Refused> {
        if value > 0.0 && value <= DIMENSION_CAP_MM {
            Ok(value)
        } else {
            Err(Refused::invalid(format!(
                "input {name} is a positive size in millimetres, at most {DIMENSION_CAP_MM}"
            )))
        }
    }
    fn dimension(&self, name: &str) -> Result<f64, Refused> {
        self.size(name, self.number(name)?)
    }
    /// A whole count of at least one.
    fn whole(&self, name: &str) -> Result<f64, Refused> {
        let value = self.number(name)?;
        if (1.0..=65_536.0).contains(&value) && value.fract() == 0.0 {
            Ok(value)
        } else {
            Err(Refused::invalid(format!(
                "input {name} is a whole number of at least 1"
            )))
        }
    }
    fn point(&self, name: &str) -> Result<[f64; 3], Refused> {
        match self.found(name) {
            None => Err(self.missing(name)),
            Some(Value::Point(p)) => Ok(*p),
            Some(_) => Err(Refused::invalid(format!("input {name} is a point X,Y,Z"))),
        }
    }
    fn text(&self, name: &str) -> Result<Option<&str>, Refused> {
        match self.found(name) {
            None => Ok(None),
            Some(Value::Text(t)) => Ok(Some(t)),
            Some(_) => Err(Refused::invalid(format!(
                "input {name} is one of the tokens the rule names"
            ))),
        }
    }
    fn choice<'a>(&'a self, name: &str, allowed: &[&str]) -> Result<&'a str, Refused> {
        self.text(name)?
            .ok_or_else(|| self.missing(name))
            .and_then(|token| Self::one_of(name, token, allowed))
    }
    fn optional_choice<'a>(
        &'a self,
        name: &str,
        allowed: &[&str],
    ) -> Result<Option<&'a str>, Refused> {
        self.text(name)?
            .map(|token| Self::one_of(name, token, allowed))
            .transpose()
    }
    fn one_of<'a>(name: &str, token: &'a str, allowed: &[&str]) -> Result<&'a str, Refused> {
        allowed.contains(&token).then_some(token).ok_or_else(|| {
            Refused::invalid(format!("input {name} is one of {}", allowed.join(", ")))
        })
    }
    /// The roll about the axis, absent when zero or not given.
    fn roll(&self) -> Result<Option<f64>, Refused> {
        Ok(match self.scalar("roll")? {
            None | Some(0.0) => None,
            Some(roll) => Some(roll),
        })
    }
}

/// The answer of one rule: the rule, the inputs as read, and the derived quantities.
#[derive(Debug, Clone)]
pub struct Reply {
    /// The rule that answered.
    pub rule: &'static Rule,
    /// The inputs in the order they were given.
    pub inputs: Vec<(&'static str, Value, Option<String>)>,
    /// The derived quantities.
    pub results: Vec<Quantity>,
}

/// Runs one rule over the given inputs, each with the source it was read from when a catalogue
/// answered it. An input the rule does not declare, an unadmitted value and a value the rule
/// cannot use are refused before or inside the rule.
pub fn calculate(id: &str, given: Vec<(String, Value, Option<String>)>) -> Result<Reply, Refused> {
    let Some(rule) = rule(id) else {
        return Err(Refused::new(
            ErrorCode::NotFound,
            format!("no rule is pinned as {id}; the pinned rules are {}", ids()),
        ));
    };
    if given.len() > MAX_INPUTS {
        return Err(Refused::new(
            ErrorCode::LimitExceeded,
            format!("a calculation takes at most {MAX_INPUTS} inputs"),
        ));
    }
    let mut inputs = Inputs {
        declared: rule.inputs(),
        given: Vec::new(),
    };
    for (name, value, source) in given {
        if !value.admitted() {
            return Err(Refused::invalid(format!(
                "input {name} is not an admitted value: a finite number, a point X,Y,Z \
                 inside the coordinate range, or a lower-case token"
            )));
        }
        let Some((declared, _, _)) = inputs.declared.iter().find(|(n, _, _)| *n == name) else {
            let names: Vec<&str> = inputs.declared.iter().map(|(n, _, _)| *n).collect();
            return Err(Refused::invalid(format!(
                "rule {} takes no input named {name}; its inputs are {}",
                rule.id,
                names.join(", ")
            )));
        };
        if inputs.found(declared).is_some() {
            return Err(Refused::invalid(format!("input {name} is given twice")));
        }
        inputs.given.push((*declared, value, source));
    }
    let results = (rule.compute)(&inputs)?;
    if results.iter().any(|r| !r.value.admitted()) {
        return Err(Refused::geometry(
            "the rule cannot give a finite result for these inputs",
        ));
    }
    Ok(Reply {
        rule,
        inputs: inputs.given,
        results,
    })
}

/// The largest gap between a recorded value and the one its rule derives, in millimetres.
pub const RECORDED_VALUE_MM: f64 = 1e-6;

/// The value a rule derives for one named result, in the form a record stores it (contract
/// section 15.5).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Derived {
    /// A length in millimetres.
    Length(f64),
    /// A world point in millimetres.
    Point([f64; 3]),
}

impl Derived {
    fn place([x, y, z]: [f64; 3]) -> String {
        format!("{x},{y},{z}")
    }

    fn shown(self) -> String {
        match self {
            Self::Length(value) => value.to_string(),
            Self::Point(point) => Self::place(point),
        }
    }
}

/// The calculator's verdict on a recorded derivation, for a check that reports it instead of
/// refusing it (contract section 15.6).
#[derive(Debug, Clone, PartialEq)]
pub enum Audited {
    /// The recorded value is the one the rule derives from the recorded inputs.
    Current,
    /// The rule derives another value, or one of the other form: the recorded one is not its own.
    Stale(Derived),
    /// The rule does not answer the recorded derivation: it is not pinned, or it refuses the
    /// recorded inputs or the result. A value the rule does not derive is `Stale`, never this.
    Unanswered(Refused),
}

/// Audits a recorded derivation (contract section 15.6): [`verified`] as a verdict instead of a
/// refusal, for a check that reads records back. The calculator verified the value when the
/// record was created; this says whether the stored value is still the rule's own.
pub fn audited(rule: &str, inputs: &[String], result: &str, recorded: Derived) -> Audited {
    if verified(rule, inputs, result, recorded).is_ok() {
        return Audited::Current;
    }
    match rederive(rule, inputs, result) {
        Ok(derived) => Audited::Stale(derived),
        Err(refused) => Audited::Unanswered(refused),
    }
}

/// The value a pinned rule derives for one named result from inputs given as `NAME=VALUE`
/// texts: the derivation a recorded requirement rests on (contract section 15.5). The result
/// must be one of the rule's lengths in millimetres or one of its world points.
pub fn rederive(rule: &str, inputs: &[String], result: &str) -> Result<Derived, Refused> {
    if inputs.len() > MAX_INPUTS {
        return Err(Refused::new(
            ErrorCode::LimitExceeded,
            format!("a calculation takes at most {MAX_INPUTS} inputs"),
        ));
    }
    let mut given: Vec<(String, Value, Option<String>)> = Vec::with_capacity(inputs.len());
    for text in inputs {
        let Some((name, value)) = text.split_once('=') else {
            return Err(Refused::invalid("an input is NAME=VALUE"));
        };
        let parsed =
            Value::parse(value).ok_or_else(|| Refused::invalid("an input value is not bounded"))?;
        given.push((name.to_owned(), parsed, None));
    }
    let reply = calculate(rule, given)?;
    let Some(found) = reply.results.iter().find(|q| q.name == result) else {
        let names: Vec<&str> = reply.results.iter().map(|q| q.name).collect();
        return Err(Refused::invalid(format!(
            "rule {rule} gives no result named {result}; its results are {}",
            names.join(", ")
        )));
    };
    match (&found.value, found.unit) {
        (Value::Scalar(value), "mm") => Ok(Derived::Length(*value)),
        (Value::Scalar(_), unit) => Err(Refused::invalid(format!(
            "result {result} of rule {rule} is in {unit}, not a length in millimetres"
        ))),
        (Value::Point(point), "mm") => Ok(Derived::Point(*point)),
        (Value::Point(_), unit) => Err(Refused::invalid(format!(
            "result {result} of rule {rule} is a direction in {unit}s, not a world point in \
             millimetres"
        ))),
        _ => Err(Refused::invalid(format!(
            "result {result} of rule {rule} is a token, not a length or a point in millimetres"
        ))),
    }
}

/// Admits the derivation a recorded requirement rests on (contract section 15.5): the rule is
/// pinned, the inputs are its own and complete, the result is one of its lengths or points,
/// the recorded value has the same form, and it is the value the rule derives. A value
/// computed by hand, or transcribed from another calculation, is refused with both values
/// named (issue 858): the product re-checks the number the agent computed.
pub fn verified(
    rule: &str,
    inputs: &[String],
    result: &str,
    recorded: Derived,
) -> Result<(), Refused> {
    let derived = rederive(rule, inputs, result)?;
    let hand_made = |derived: &Derived| {
        Refused::invalid(format!(
            "rule {rule} derives {} for {result} from these inputs, not the recorded {}: \
             record the value the calculator gives",
            derived.shown(),
            recorded.shown()
        ))
    };
    match (derived, recorded) {
        (Derived::Length(a), Derived::Length(b))
            if b.is_finite() && (a - b).abs() <= RECORDED_VALUE_MM =>
        {
            Ok(())
        }
        (Derived::Point(a), Derived::Point(b))
            if b.iter().all(|c| c.is_finite())
                && sub(a, b).iter().all(|d| d.abs() <= RECORDED_VALUE_MM) =>
        {
            Ok(())
        }
        (Derived::Length(_), Derived::Length(_)) => Err(hand_made(&derived)),
        (Derived::Point(_), Derived::Point(_)) => Err(hand_made(&derived)),
        (Derived::Point(_), Derived::Length(_)) => Err(Refused::invalid(format!(
            "result {result} of rule {rule} is a point, not a length: record it with --measure \
             axis-start, axis-end, top or underside and --required-mm X,Y,Z"
        ))),
        (Derived::Length(_), Derived::Point(_)) => Err(Refused::invalid(format!(
            "result {result} of rule {rule} is a length in millimetres, not a point: record it \
             with --axis and --required-mm MM"
        ))),
    }
}

fn ids() -> String {
    RULES.iter().map(|r| r.id).collect::<Vec<_>>().join(", ")
}

fn q(name: &'static str, value: f64, unit: &'static str, formula: &'static str) -> Quantity {
    Quantity {
        name,
        value: Value::Scalar(value),
        unit,
        formula,
    }
}

/// A world point in millimetres.
fn p(name: &'static str, value: [f64; 3], formula: &'static str) -> Quantity {
    Quantity {
        name,
        value: Value::Point(value),
        unit: "mm",
        formula,
    }
}

/// A unit direction.
fn v(name: &'static str, value: [f64; 3], formula: &'static str) -> Quantity {
    Quantity {
        unit: "unit",
        ..p(name, value, formula)
    }
}

fn sub([ax, ay, az]: [f64; 3], [bx, by, bz]: [f64; 3]) -> [f64; 3] {
    [ax - bx, ay - by, az - bz]
}

fn add([ax, ay, az]: [f64; 3], [bx, by, bz]: [f64; 3]) -> [f64; 3] {
    [ax + bx, ay + by, az + bz]
}

/// A point moved along world Z.
fn lift([x, y, z]: [f64; 3], dz: f64) -> [f64; 3] {
    [x, y, z + dz]
}

fn scale([x, y, z]: [f64; 3], k: f64) -> [f64; 3] {
    [x * k, y * k, z * k]
}

fn dot([ax, ay, az]: [f64; 3], [bx, by, bz]: [f64; 3]) -> f64 {
    ax * bx + ay * by + az * bz
}

fn norm(v: [f64; 3]) -> f64 {
    dot(v, v).sqrt()
}

fn axes(v: Vec3) -> [f64; 3] {
    [v.x(), v.y(), v.z()]
}

fn point([x, y, z]: [f64; 3]) -> Point3 {
    Point3::new(x, y, z)
}

/// The world size of the section rectangle: each axis takes b times the width axis and h times
/// the height axis.
fn section_size([xx, xy, xz]: [f64; 3], [yx, yy, yz]: [f64; 3], b: f64, h: f64) -> [f64; 3] {
    [
        b * xx.abs() + h * yx.abs(),
        b * xy.abs() + h * yy.abs(),
        b * xz.abs() + h * yz.abs(),
    ]
}

/// The engine's member frame of an axis. The default frame depends on the axis direction and
/// the roll alone, so the unit section only satisfies the scale admission.
fn axis_frame(p1: [f64; 3], p2: [f64; 3], roll: Option<f64>) -> Result<MemberFrame, Refused> {
    MemberFrame::new(point(p1), point(p2), 1.0, 1.0, roll)
        .map_err(|_| Refused::geometry(AXIS_NOT_ADMITTED))
}

/// The vertical distance from the axis to a flange plane.
fn flange_offset(y: Vec3, h: f64) -> Result<f64, Refused> {
    let rise = y.z().abs();
    if rise <= FLOOR {
        return Err(Refused::geometry(FLANGES_VERTICAL));
    }
    Ok(h / (2.0 * rise))
}

fn angle_deg([zx, zy, zz]: [f64; 3]) -> f64 {
    zz.atan2(zx.hypot(zy)).to_degrees()
}

// The rules below are tables of results: one result per line, kept as written.
#[rustfmt::skip]
fn points(i: &Inputs) -> Result<Vec<Quantity>, Refused> {
    let [dx, dy, dz] = sub(i.point("p2")?, i.point("p1")?);
    let run = dx.hypot(dy);
    if run == 0.0 && dz == 0.0 {
        return Err(Refused::geometry(ZERO_VECTOR));
    }
    let angle = dz.atan2(run);
    let mut out = vec![
        q("length_mm", dz.hypot(run), "mm", "|p2 - p1|"),
        q("run_mm", run, "mm", "hypot(dx, dy)"),
        q("rise_mm", dz, "mm", "dz"),
        q("angle_deg", angle.to_degrees(), "deg", "atan2(dz, run)"),
        q("angle_rad", angle, "rad", "atan2(dz, run)"),
        q("cos", angle.cos(), "ratio", "cos(a)"),
        q("sin", angle.sin(), "ratio", "sin(a)"),
    ];
    if run > 0.0 {
        out.push(q("slope", dz / run, "ratio", "dz / run"));
        out.push(q("tan", angle.tan(), "ratio", "tan(a)"));
    }
    Ok(out)
}

#[rustfmt::skip]
fn member_station(i: &Inputs) -> Result<Vec<Quantity>, Refused> {
    let p1 = i.point("p1")?;
    let h = i.dimension("h")?;
    let frame = axis_frame(p1, i.point("p2")?, i.roll()?)?;
    let z = axes(frame.frame().z());
    let [zx, zy, _] = z;
    let run = zx.hypot(zy);
    if run <= FLOOR {
        return Err(Refused::geometry(VERTICAL_AXIS));
    }
    // The station plane is vertical and square to the horizontal run, through the station point.
    let [sx, sy, _] = sub(i.point("station")?, p1);
    let along = (sx * zx + sy * zy) / (run * run);
    let axis = add(p1, scale(z, along));
    let offset = flange_offset(frame.frame().y(), h)?;
    Ok(vec![
        q("angle_deg", angle_deg(z), "deg", "atan2(dz, run)"),
        q("along_mm", along, "mm", "distance from p1 along the axis"),
        q("offset_mm", offset, "mm", "h / (2 cos r cos a)"),
        q("depth_mm", 2.0 * offset, "mm", "h / (cos r cos a)"),
        p("axis", axis, "p1 + along * axis direction"),
        p("top", lift(axis, offset), "axis + offset along Z"),
        p("underside", lift(axis, -offset), "axis - offset along Z"),
    ])
}

#[rustfmt::skip]
fn member_intersection(i: &Inputs) -> Result<Vec<Quantity>, Refused> {
    let a1 = i.point("a1")?;
    let b1 = i.point("b1")?;
    let h = i.dimension("h")?;
    let side = i.choice("side", &["top", "underside", "axis"])?;
    let frame = axis_frame(a1, b1, i.roll()?)?;
    let shift = match side {
        "axis" => 0.0,
        other => flange_offset(frame.frame().y(), h)? * if other == "top" { 1.0 } else { -1.0 },
    };
    // The member's fibre line is its axis lifted by the offset; the line a2-b2 meets it where
    // their closest points coincide.
    let u = sub(lift(b1, shift), lift(a1, shift));
    let a2 = i.point("a2")?;
    let v = sub(i.point("b2")?, a2);
    let w = sub(lift(a1, shift), a2);
    let (uu, uv, vv, uw, vw) = (dot(u, u), dot(u, v), dot(v, v), dot(u, w), dot(v, w));
    let det = uu * vv - uv * uv;
    if det <= 1e-12 * uu * vv {
        return Err(Refused::geometry(
            "the lines are parallel, or one of them has no length: they do not meet in one point",
        ));
    }
    let s = (uv * vw - vv * uw) / det;
    let t = (uu * vw - uv * uw) / det;
    let on_member = add(lift(a1, shift), scale(u, s));
    let on_line = add(a2, scale(v, t));
    let gap = norm(sub(on_member, on_line));
    if gap > 1e-9 * (1.0 + uu.max(vv).sqrt()) {
        return Err(Refused::geometry(format!(
            "the {side} line of the member and the line a2-b2 do not meet: their closest \
             approach is {gap} mm"
        )));
    }
    Ok(vec![
        q("offset_mm", shift, "mm", "signed vertical offset of the member line"),
        p("point", on_member, "the member line meets the line a2-b2"),
        q("along_member_mm", s * norm(u), "mm", "distance from a1 along the member"),
        q("along_line_mm", t * norm(v), "mm", "distance from a2 along the line"),
    ])
}

#[rustfmt::skip]
fn end_cut(i: &Inputs) -> Result<Vec<Quantity>, Refused> {
    let p1 = i.point("p1")?;
    let p2 = i.point("p2")?;
    let h = i.dimension("h")?;
    let cut = i.choice("cut", &["square", "plumb"])?;
    let corner = i.optional_choice("corner", &["top", "underside"])?;
    let frame = axis_frame(p1, p2, i.roll()?)?;
    let y = frame.frame().y();
    let z = axes(frame.frame().z());
    let half = scale(axes(y), h / 2.0);
    if cut == "plumb" {
        if corner.is_some() {
            return Err(Refused::invalid("corner anchors a square cut only"));
        }
        let offset = flange_offset(y, h)?;
        return Ok(vec![
            q("face_height_mm", 2.0 * offset, "mm", "h / (cos r cos a)"),
            p("axis_end", p2, "p2"),
            p("top", lift(p2, offset), "axis_end + offset along Z"),
            p("underside", lift(p2, -offset), "axis_end - offset along Z"),
        ]);
    }
    let mut end = p2;
    let mut out = Vec::new();
    if let Some(which) = corner {
        // The named corner of the end face lies in the vertical plane through p2.
        let [zx, zy, _] = z;
        let [yx, yy, yz] = axes(y);
        let run = zx.hypot(zy);
        if run <= FLOOR {
            return Err(Refused::geometry(VERTICAL_AXIS));
        }
        if yz <= FLOOR {
            return Err(Refused::geometry(
                "the section's height axis does not point up at this roll, so the end face \
                 has no lower corner to anchor",
            ));
        }
        let lean = (yx * zx + yy * zy) / run;
        let setback = h / 2.0 * lean / run;
        let setback = if which == "underside" { setback } else { -setback };
        end = add(p2, scale(z, setback));
        out.push(q("setback_along_axis_mm", setback.abs(), "mm", "(h/2) cos r tan a"));
        out.push(q("setback_horizontal_mm", h / 2.0 * lean.abs(), "mm", "(h/2) cos r sin a"));
    }
    out.extend([
        q("face_height_mm", h, "mm", "h, the cut being square to the axis"),
        p("axis_end", end, "p2 + setback * axis direction"),
        p("top", add(end, half), "axis_end + (h/2) height direction"),
        p("underside", sub(end, half), "axis_end - (h/2) height direction"),
    ]);
    Ok(out)
}

#[rustfmt::skip]
fn section_frame(i: &Inputs) -> Result<Vec<Quantity>, Refused> {
    let p1 = i.point("p1")?;
    let p2 = i.point("p2")?;
    let h = i.dimension("h")?;
    let b = i.dimension("b")?;
    let frame = MemberFrame::new(point(p1), point(p2), b, h, i.roll()?)
        .map_err(|_| Refused::geometry(AXIS_NOT_ADMITTED))?;
    let (x, y, z) = (frame.frame().x(), frame.frame().y(), frame.frame().z());
    // The body's box is the section rectangle at both ends, around the axis between them.
    let section = section_size(axes(x), axes(y), b, h);
    let [ex, ey, ez] = add(sub(p2, p1).map(f64::abs), section);
    let [px, py, pz] = p1;
    let [qx, qy, qz] = p2;
    let low = [px.min(qx), py.min(qy), pz.min(qz)];
    let high = [px.max(qx), py.max(qy), pz.max(qz)];
    let half = scale(section, 0.5);
    let mut out = vec![
        q("x_extent_mm", ex, "mm", "|p2 - p1| + b |Xx| + h |Yx|"),
        q("y_extent_mm", ey, "mm", "|p2 - p1| + b |Xy| + h |Yy|"),
        q("z_extent_mm", ez, "mm", "|p2 - p1| + b |Xz| + h |Yz|"),
        p("world_min", sub(low, half), "min(p1, p2) - half the section"),
        p("world_max", add(high, half), "max(p1, p2) + half the section"),
        v("width_dir", axes(x), "unit direction of the width b"),
        v("height_dir", axes(y), "unit direction of the height h"),
        v("axis_dir", axes(z), "unit direction of the axis, p1 to p2"),
    ];
    if let Ok(offset) = flange_offset(y, h) {
        out.push(q("offset_mm", offset, "mm", "h / (2 cos r cos a)"));
    }
    Ok(out)
}

#[rustfmt::skip]
fn plate_outline(i: &Inputs) -> Result<Vec<Quantity>, Refused> {
    let along = i.dimension("edge_along")?;
    let across = i.dimension("edge_across")?;
    let pitch = i.dimension("pitch")?;
    let count = i.whole("count")? - 1.0;
    let rows = i.scalar("rows")?.unwrap_or(1.0);
    if !(1.0..=65_536.0).contains(&rows) || rows.fract() != 0.0 {
        return Err(Refused::invalid("input rows is a whole number of at least 1"));
    }
    let gauge = if rows > 1.0 { i.dimension("gauge")? } else { 0.0 };
    Ok(vec![
        q("length_mm", 2.0 * along + pitch * count, "mm", "2 edge_along + pitch (count - 1)"),
        q("width_mm", 2.0 * across + gauge * (rows - 1.0), "mm", "2 edge_across + gauge (rows - 1)"),
    ])
}

#[rustfmt::skip]
fn sp16_bolt_spacing(i: &Inputs) -> Result<Vec<Quantity>, Refused> {
    let d = i.dimension("d")?;
    let (pitch, along) = if i.dimension("ryn")? >= 540.0 { (3.0, 2.5) } else { (2.5, 2.0) };
    let mut out = vec![
        q("min_pitch_mm", pitch * d, "mm", "2,5 d, 3 d from Ryn of 540 N/mm2"),
        q("min_edge_along_mm", along * d, "mm", "2 d, 2,5 d from Ryn of 540 N/mm2"),
    ];
    if let Some(edge) = i.optional_choice("edge", &["cut", "rolled"])? {
        let across = if edge == "cut" { 1.5 } else { 1.2 };
        out.push(q("min_edge_across_mm", across * d, "mm", "1,5 d at a cut edge, 1,2 d rolled"));
    }
    if let Some(t) = i.scalar("t")? {
        let t = i.size("t", t)?;
        let lesser = |k: f64, m: f64| (k * d).min(m * t);
        out.extend([
            q("max_pitch_outer_mm", lesser(8.0, 12.0), "mm", "the smaller of 8 d and 12 t"),
            q("max_pitch_tension_mm", lesser(16.0, 24.0), "mm", "smaller of 16 d, 24 t, middle rows"),
            q("max_pitch_compression_mm", lesser(12.0, 18.0), "mm", "smaller of 12 d, 18 t, middle"),
            q("max_edge_mm", lesser(4.0, 8.0), "mm", "the smaller of 4 d and 8 t"),
        ]);
    }
    Ok(out)
}

#[rustfmt::skip]
fn sp16_hole_diameter(i: &Inputs) -> Result<Vec<Quantity>, Refused> {
    let db = i.dimension("db")?;
    let clearance = match i.choice("class", &["a", "b"])? {
        "a" => {
            if i.scalar("clearance")?.is_some() {
                return Err(Refused::invalid("a class A bolt takes the hole d = db: no clearance"));
            }
            0.0
        }
        _ => {
            let clearance = i.number("clearance")?;
            if ![1.0, 2.0, 3.0].contains(&clearance) {
                return Err(Refused::invalid(format!(
                    "a class B bolt takes a clearance of 1, 2 or 3 mm: {clearance} is outside \
                     that set"
                )));
            }
            clearance
        }
    };
    Ok(vec![
        q("hole_mm", db + clearance, "mm", "db + clearance"),
        q("clearance_mm", clearance, "mm", "the clearance the note gives the class"),
    ])
}

/// Table 38: the upper thickness bound of each column, in millimetres; the first column starts
/// at 4 mm and the last ends below 41 mm.
const T38_HIGH: [f64; 6] = [6.0, 11.0, 17.0, 23.0, 33.0, 41.0];
/// Table 38: the least leg of each joint type in each column, in millimetres; the first row
/// is the T-joint with two-sided fillets, the lap and the corner joint, the second the
/// one-sided joint.
const T38_LEG: [[f64; 6]; 2] = [
    [3.0, 4.0, 6.0, 10.0, 12.0, 16.0],
    [3.0, 5.0, 8.0, 12.0, 16.0, 22.0],
];
const DESIGN_CALCULATION: &str =
    "the design calculation of the fillet weld (SP 16.13330.2017, 14.1.7 b and Table 38)";

#[rustfmt::skip]
fn sp16_fillet_weld(i: &Inputs) -> Result<Vec<Quantity>, Refused> {
    let t = i.dimension("t")?;
    let big = i.dimension("T")?;
    let joint = i.choice("joint", &["double", "single"])?;
    if big < t {
        return Err(Refused::invalid("T is the thicker element: give the thinner thickness as t"));
    }
    let column = T38_HIGH.iter().filter(|&&high| big >= high).count();
    let least = T38_LEG
        .get(usize::from(joint == "single"))
        .and_then(|row| row.get(column))
        .copied()
        .filter(|_| big >= 4.0 && t >= 0.6 * big);
    let Some(least) = least else {
        return Err(Refused::undecided(
            format!(
                "Table 38 gives no least leg for T = {big} mm and t = {t} mm: the clause \
                 leaves it to the design calculation"
            ),
            &[DESIGN_CALCULATION],
        ));
    };
    let most = 1.2 * t;
    if least > most {
        return Err(Refused::undecided(
            format!(
                "Table 38 asks at least {least} mm and 1,2 t allows {most} mm: the leg \
                 needs a design decision"
            ),
            &[DESIGN_CALCULATION],
        ));
    }
    Ok(vec![
        q("max_leg_mm", most, "mm", "1,2 t"),
        q("min_leg_mm", least, "mm", "Table 38 by T and joint, while t is at least 0,6 T"),
        q("min_lap_mm", 5.0 * t, "mm", "5 t"),
    ])
}

#[rustfmt::skip]
fn sp16_truss_gap(i: &Inputs) -> Result<Vec<Quantity>, Refused> {
    let t = i.dimension("t")?;
    let gap = 6.0 * t - 20.0;
    if gap <= 0.0 {
        return Err(Refused::invalid(
            "the clause gives a positive gap only for a gusset thicker than 3,33 mm",
        ));
    }
    Ok(vec![q("gap_mm", gap.min(80.0), "mm", "6 t - 20, at most 80")])
}

#[rustfmt::skip]
#[cfg(test)]
mod tests {
    use super::*;

    /// The hall chord of the issue: depth 346 mm, from the eave to the ridge on the 2800/12000
    /// slope. The expected numbers come from an independent script on the same formulas.
    const CHORD: &str = "p1=12000,0,15025 p2=0,0,17825 h=346";

    fn run(id: &str, given: &str) -> Result<Reply, Refused> {
        let given = given
            .split_whitespace()
            .filter_map(|text| text.split_once('='))
            .map(|(name, value)| ((*name).to_owned(), Value::parse(value).unwrap(), None))
            .collect();
        calculate(id, given)
    }
    fn results(id: &str, given: &str) -> Vec<Quantity> {
        run(id, given).unwrap().results
    }
    fn refused(id: &str, given: &str) -> Refused {
        run(id, given).unwrap_err()
    }
    fn scalar(out: &[Quantity], name: &str) -> f64 {
        match &out.iter().find(|r| r.name == name).unwrap().value {
            Value::Scalar(v) => *v,
            other => panic!("{name} is not a scalar: {other:?}"),
        }
    }
    fn coordinates(out: &[Quantity], name: &str) -> [f64; 3] {
        match &out.iter().find(|r| r.name == name).unwrap().value {
            Value::Point(p) => *p,
            other => panic!("{name} is not a point: {other:?}"),
        }
    }
    fn gives(id: &str, given: &str, name: &str, want: f64) {
        let got = scalar(&results(id, given), name);
        assert!((got - want).abs() < 1e-3, "{id} {name}: {got} vs {want}");
    }
    fn gives_point(id: &str, given: &str, name: &str, want: [f64; 3]) {
        let got = coordinates(&results(id, given), name);
        assert!(norm(sub(got, want)) < 1e-3, "{id} {name}: {got:?} vs {want:?}");
    }

    #[test]
    fn points_give_the_slope_and_its_angle() {
        let slope = "p1=0,0,15025 p2=12000,0,17825";
        gives("points", slope, "length_mm", 12322.3374);
        gives("points", slope, "angle_deg", 13.134022);
        gives("points", slope, "cos", 0.973841);
        gives("points", slope, "slope", 0.233333);
        gives("points", "p1=0,0,0 p2=0,0,1", "angle_deg", 90.0);
        assert!(results("points", "p1=0,0,0 p2=0,0,1").iter().all(|r| r.name != "slope"));
        let same = refused("points", "p1=12000,0,15025 p2=12000,0,15025");
        assert_eq!(same.code, ErrorCode::UnsupportedGeometry);
        assert!(same.missing_inputs.is_empty(), "{same:?}");
    }

    #[test]
    fn a_sloped_member_offsets_by_the_inverse_cosine() {
        let station = "p1=0,0,15025 p2=12000,0,17825 h=346 station=6000,5000,0";
        gives("member-station", station, "offset_mm", 177.647);
        gives("member-station", station, "depth_mm", 355.294);
        gives("member-station", station, "along_mm", 6161.168);
        gives_point("member-station", station, "axis", [6000.0, 0.0, 16425.0]);
        gives_point("member-station", station, "top", [6000.0, 0.0, 16602.647]);
        gives_point("member-station", station, "underside", [6000.0, 0.0, 16247.353]);
        for given in [
            "h=180 station=0,0,0 p1=0,0,0 p2=0,0,3000",
            "h=180 station=0,0,0 p1=0,0,0 p2=3000,0,0 roll=1.5707963267948966",
        ] {
            assert_eq!(refused("member-station", given).code, ErrorCode::UnsupportedGeometry);
        }
    }

    #[test]
    fn a_line_meets_the_underside_not_the_top() {
        const MEMBER: &str = "a1=0,0,15025 b1=12000,0,17825 h=346 a2=6000,0,12000 b2=6000,0,17000";
        let (low, high) = (format!("{MEMBER} side=underside"), format!("{MEMBER} side=top"));
        gives_point("member-intersection", &low, "point", [6000.0, 0.0, 16247.353]);
        gives("member-intersection", &low, "along_member_mm", 6161.168);
        gives_point("member-intersection", &high, "point", [6000.0, 0.0, 16602.647]);
        let axis = format!("{MEMBER} side=axis");
        gives_point("member-intersection", &axis, "point", [6000.0, 0.0, 16425.0]);
        // The 355 mm of the issue is the chord's vertical depth: its top fibre against its underside.
        let top = coordinates(&results("member-intersection", &high), "point")[2];
        let bottom = coordinates(&results("member-intersection", &low), "point")[2];
        assert!((top - bottom - 355.294).abs() < 1e-3);
        for given in [
            "a1=0,0,15025 b1=12000,0,17825 h=346 a2=6000,100,12000 b2=6000,100,17000 side=axis",
            "a1=0,0,15025 b1=12000,0,17825 h=346 a2=0,100,15025 b2=12000,100,17825 side=axis",
        ] {
            assert_eq!(
                refused("member-intersection", given).code,
                ErrorCode::UnsupportedGeometry
            );
        }
        let short = refused("member-intersection", "a1=0,0,15025 b1=12000,0,17825 h=346 side=axis");
        assert_eq!(short.missing_inputs, ["a2"]);
    }

    #[test]
    fn a_square_cut_at_the_ridge_keeps_its_lower_corner_under_the_axis_point() {
        let anchored = format!("{CHORD} cut=square corner=underside");
        gives_point("end-cut", &anchored, "axis_end", [39.3107, 0.0, 17815.8275]);
        gives_point("end-cut", &anchored, "underside", [0.0, 0.0, 17647.353]);
        gives_point("end-cut", &anchored, "top", [78.6214, 0.0, 17984.302]);
        gives("end-cut", &anchored, "setback_along_axis_mm", 40.3668);
        gives("end-cut", &anchored, "setback_horizontal_mm", 39.3107);
        // Without the anchor the same square cut reaches past the ridge plane below the axis.
        let bare = format!("{CHORD} cut=square");
        gives_point("end-cut", &bare, "underside", [-39.3107, 0.0, 17656.5255]);
        gives_point("end-cut", &bare, "top", [39.3107, 0.0, 17993.4745]);
        let plumb = format!("{CHORD} cut=plumb");
        gives_point("end-cut", &plumb, "top", [0.0, 0.0, 18002.647]);
        gives_point("end-cut", &plumb, "underside", [0.0, 0.0, 17647.353]);
        let both = format!("{CHORD} cut=plumb corner=top");
        assert_eq!(refused("end-cut", &both).code, ErrorCode::InvalidArgument);
    }

    #[test]
    fn the_section_takes_the_engine_frame_on_every_axis() {
        let up = "p1=0,0,0 p2=0,0,3000 h=180 b=140";
        gives("section-frame", up, "x_extent_mm", 140.0);
        gives("section-frame", up, "y_extent_mm", 180.0);
        gives("section-frame", up, "z_extent_mm", 3000.0);
        gives_point("section-frame", up, "world_min", [-70.0, -90.0, 0.0]);
        gives_point("section-frame", up, "world_max", [70.0, 90.0, 3000.0]);
        let sloped = format!("{CHORD} b=155");
        gives("section-frame", &sloped, "x_extent_mm", 12078.6214);
        gives("section-frame", &sloped, "z_extent_mm", 3136.949);
        gives_point("section-frame", &sloped, "world_min", [-39.3107, -77.5, 14856.5255]);
        gives_point("section-frame", &sloped, "world_max", [12039.3107, 77.5, 17993.4745]);
        let rolled = "p1=0,0,0 p2=3000,0,0 h=180 b=140 roll=1.5707963267948966";
        gives("section-frame", rolled, "y_extent_mm", 180.0);
        gives("section-frame", rolled, "z_extent_mm", 140.0);
        assert!(results("section-frame", rolled).iter().all(|r| r.name != "offset_mm"));
    }

    #[test]
    fn a_plate_outline_adds_the_edges_to_the_pattern() {
        let one_row = "edge_along=40 edge_across=30 pitch=60 count=4";
        let two_rows = format!("{one_row} rows=2 gauge=80");
        gives("plate-outline", &two_rows, "length_mm", 260.0);
        gives("plate-outline", &two_rows, "width_mm", 140.0);
        gives("plate-outline", one_row, "width_mm", 60.0);
        let no_gauge = refused("plate-outline", &format!("{one_row} rows=2"));
        assert_eq!(no_gauge.missing_inputs, ["gauge"]);
        let half = refused("plate-outline", "edge_along=40 edge_across=30 pitch=60 count=2.5");
        assert_eq!(half.code, ErrorCode::InvalidArgument);
    }

    #[test]
    fn the_standard_rules_give_the_values_of_their_clauses() {
        let (bolts, weld, gap) = ("sp16-2017-bolt-spacing", "sp16-2017-fillet-weld", "sp16-2017-truss-gap");
        let with_edge = "d=22 ryn=245 edge=rolled t=10";
        gives(bolts, with_edge, "min_pitch_mm", 55.0);
        gives(bolts, with_edge, "min_edge_along_mm", 44.0);
        gives(bolts, with_edge, "min_edge_across_mm", 26.4);
        gives(bolts, with_edge, "max_pitch_outer_mm", 120.0);
        gives(bolts, with_edge, "max_pitch_tension_mm", 240.0);
        gives(bolts, with_edge, "max_pitch_compression_mm", 180.0);
        gives(bolts, with_edge, "max_edge_mm", 80.0);
        gives(bolts, "d=22 ryn=540", "min_pitch_mm", 66.0);
        gives("sp16-2017-hole-diameter", "db=20 class=b clearance=2", "hole_mm", 22.0);
        gives(weld, "t=6 T=10 joint=double", "max_leg_mm", 7.2);
        gives(weld, "t=6 T=10 joint=double", "min_leg_mm", 4.0);
        gives(weld, "t=6 T=10 joint=double", "min_lap_mm", 30.0);
        gives(weld, "t=5 T=8 joint=single", "min_leg_mm", 5.0);
        gives(gap, "t=10", "gap_mm", 40.0);
        gives(gap, "t=20", "gap_mm", 80.0);
        assert_eq!(refused(gap, "t=3").code, ErrorCode::InvalidArgument);
    }

    #[test]
    fn what_a_standard_leaves_to_the_design_calculation_is_named() {
        for given in ["t=10 T=50 joint=double", "t=3 T=8 joint=double"] {
            let refused = refused("sp16-2017-fillet-weld", given);
            assert_eq!(refused.code, ErrorCode::DependencyUnavailable);
            assert_eq!(refused.missing_inputs, [DESIGN_CALCULATION]);
        }
        let outside = refused("sp16-2017-hole-diameter", "db=20 class=b clearance=4");
        assert_eq!(outside.code, ErrorCode::InvalidArgument);
        assert!(outside.message.contains("1, 2 or 3"));
        let class_a = refused("sp16-2017-hole-diameter", "db=20 class=a clearance=1");
        assert_eq!(class_a.code, ErrorCode::InvalidArgument);
    }

    #[test]
    fn only_pinned_rules_and_declared_inputs_are_admitted() {
        let unpinned = refused("sp16-2017-stiffener-thickness", "");
        assert_eq!(unpinned.code, ErrorCode::NotFound);
        assert!(unpinned.message.contains("sp16-2017-truss-gap"));
        assert_eq!(unpinned.message.matches(',').count() + 1, RULES.len());
        let missing = refused("member-station", "p1=0,0,0 p2=1,0,0 station=0,0,0");
        assert_eq!(missing.missing_inputs, ["h"]);
        let mut seen = std::collections::BTreeSet::new();
        for r in RULES {
            assert!(seen.insert(r.id), "{} is pinned twice", r.id);
            assert!(!r.title.is_empty() && !r.inputs().is_empty(), "{}", r.id);
            assert!(
                r.inputs().iter().all(|(name, unit, _)| !name.is_empty() && !unit.is_empty()),
                "{}",
                r.id
            );
        }
        for given in ["p1=0,0,0 h=5", "p1=0,0,0 p1=1,0,0", "p1=0,0,0 p2=NaN", "p1=0,0,0 p2=1e12,0,0"] {
            assert_eq!(refused("points", given).code, ErrorCode::InvalidArgument);
        }
    }

    #[test]
    fn a_recorded_size_is_the_value_its_rule_derives() {
        let inputs = |text: &str| text.split_whitespace().map(str::to_owned).collect::<Vec<_>>();
        let (size, tube) = (Derived::Length, inputs("p1=0,0,0 p2=0,0,3000 h=180 b=140"));
        assert_eq!(
            rederive("section-frame", &tube, "x_extent_mm"),
            Ok(size(140.0))
        );
        assert_eq!(verified("section-frame", &tube, "x_extent_mm", size(140.0)), Ok(()));
        assert_eq!(verified("section-frame", &tube, "x_extent_mm", size(140.0000005)), Ok(()));
        // The hand-made 180 of the issue: refused with both values named.
        let hand_made = verified("section-frame", &tube, "x_extent_mm", size(180.0)).unwrap_err();
        assert_eq!(hand_made.code, ErrorCode::InvalidArgument);
        assert!(hand_made.message.contains("140") && hand_made.message.contains("180"));
        assert!(hand_made.missing_inputs.is_empty());
        assert_eq!(
            verified("section-frame", &tube, "x_extent_mm", size(f64::NAN))
                .unwrap_err()
                .code,
            ErrorCode::InvalidArgument
        );
        // A standard rule records the same way.
        let weld = inputs("t=6 T=10 joint=double");
        assert_eq!(verified("sp16-2017-fillet-weld", &weld, "min_leg_mm", size(4.0)), Ok(()));
        assert_eq!(
            verified("sp16-2017-fillet-weld", &weld, "min_lap_mm", size(4.0))
                .unwrap_err()
                .code,
            ErrorCode::InvalidArgument
        );
    }

    #[test]
    fn a_recorded_point_is_the_one_its_rule_derives() {
        let inputs = |text: &str| text.split_whitespace().map(str::to_owned).collect::<Vec<_>>();
        let anchored = format!("{CHORD} cut=square corner=underside");
        for (id, given, name) in [
            ("member-station", "p1=0,0,15025 p2=12000,0,17825 h=346 station=6000,5000,0", "top"),
            (
                "member-intersection",
                "a1=0,0,15025 b1=12000,0,17825 h=346 a2=6000,0,12000 b2=6000,0,17000 side=underside",
                "point",
            ),
            ("end-cut", anchored.as_str(), "axis_end"),
        ] {
            let given = inputs(given);
            let Ok(Derived::Point(point)) = rederive(id, &given, name) else {
                panic!("{id} {name} is not a point");
            };
            assert_eq!(verified(id, &given, name, Derived::Point(point)), Ok(()));
            // The point rounded to a millimetre, or moved along Z, is not the rule's own.
            let moved = add(point, [9.0, 0.0, 0.0]);
            let hand_made = verified(id, &given, name, Derived::Point(moved)).unwrap_err();
            assert_eq!(hand_made.code, ErrorCode::InvalidArgument);
            for shown in [Derived::place(point), Derived::place(moved)] {
                assert!(hand_made.message.contains(&shown), "{hand_made:?}");
            }
            // A point is recorded as a point, never as a size.
            let as_size = verified(id, &given, name, Derived::Length(point[2])).unwrap_err();
            assert!(as_size.message.contains("is a point, not a length"), "{as_size:?}");
        }
        let tube = inputs("p1=0,0,0 p2=0,0,3000 h=180 b=140");
        let as_point = verified("section-frame", &tube, "x_extent_mm", Derived::Point([140.0; 3]))
            .unwrap_err();
        assert!(
            as_point.message.contains("is a length in millimetres, not a point"),
            "{as_point:?}"
        );
        // A direction is neither, and a coordinate that is no number is not the rule's own.
        let direction = rederive("section-frame", &tube, "width_dir").unwrap_err();
        assert!(direction.message.contains("is a direction"), "{direction:?}");
        let end = inputs(&anchored);
        let Ok(Derived::Point(top)) = rederive("end-cut", &end, "top") else {
            panic!("top is not a point");
        };
        let nan = [top[0], f64::NAN, top[2]];
        assert_eq!(
            verified("end-cut", &end, "top", Derived::Point(nan))
                .unwrap_err()
                .code,
            ErrorCode::InvalidArgument
        );
    }

    #[test]
    fn a_recorded_value_is_audited_as_current_stale_or_unanswered() {
        let inputs = |text: &str| text.split_whitespace().map(str::to_owned).collect::<Vec<_>>();
        let (size, point) = (Derived::Length, Derived::Point);
        let tube = inputs("p1=0,0,0 p2=0,0,3000 h=180 b=140");
        assert_eq!(
            audited("section-frame", &tube, "x_extent_mm", size(140.0)),
            Audited::Current
        );
        assert_eq!(
            audited("section-frame", &tube, "x_extent_mm", size(140.0000005)),
            Audited::Current
        );
        // The hand-made 180 of the issue, and a point where the rule derives a size.
        assert_eq!(
            audited("section-frame", &tube, "x_extent_mm", size(180.0)),
            Audited::Stale(size(140.0))
        );
        assert_eq!(
            audited("section-frame", &tube, "x_extent_mm", point([140.0; 3])),
            Audited::Stale(size(140.0))
        );
        let station = inputs("p1=0,0,15025 p2=12000,0,17825 h=346 station=6000,0,0");
        let Ok(Derived::Point(top)) = rederive("member-station", &station, "top") else {
            panic!("top is not a point");
        };
        assert_eq!(
            audited("member-station", &station, "top", point(top)),
            Audited::Current
        );
        assert_eq!(
            audited("member-station", &station, "top", point(add(top, [9.0, 0.0, 0.0]))),
            Audited::Stale(point(top))
        );
        // A rule that is not pinned, and a number the standard leaves to a design calculation.
        for (rule, given, code) in [
            ("stiffener", "t=10", ErrorCode::NotFound),
            (
                "sp16-2017-fillet-weld",
                "t=10 T=50 joint=double",
                ErrorCode::DependencyUnavailable,
            ),
            ("plate-outline", "edge_along=50", ErrorCode::InvalidArgument),
        ] {
            let Audited::Unanswered(refused) =
                audited(rule, &inputs(given), "min_leg_mm", size(10.0))
            else {
                panic!("{rule} answers");
            };
            assert_eq!(refused.code, code, "{rule}");
        }
    }

    #[test]
    fn what_a_rule_does_not_derive_is_refused_with_the_reason() {
        let inputs = |text: &str| text.split_whitespace().map(str::to_owned).collect::<Vec<_>>();
        let size = Derived::Length;
        assert_eq!(
            verified("stiffener", &inputs("t=10"), "thickness_mm", size(10.0))
                .unwrap_err()
                .code,
            ErrorCode::NotFound
        );
        let short = verified(
            "member-station",
            &inputs("p1=0,0,15025 p2=12000,0,17825 station=6000,0,0"),
            "offset_mm",
            size(177.647),
        )
        .unwrap_err();
        assert_eq!(short.missing_inputs, ["h"]);
        let design = verified(
            "sp16-2017-fillet-weld",
            &inputs("t=10 T=50 joint=double"),
            "min_leg_mm",
            size(10.0),
        )
        .unwrap_err();
        assert_eq!(design.code, ErrorCode::DependencyUnavailable);
        // An angle is no size, and neither is a point.
        let angle = verified("points", &inputs("p1=0,0,0 p2=1,0,0"), "angle_deg", size(0.0))
            .unwrap_err();
        assert!(angle.message.contains("deg, not a length"), "{angle:?}");
        let point = verified(
            "member-station",
            &inputs("p1=0,0,15025 p2=12000,0,17825 h=346 station=6000,0,0"),
            "top",
            size(16602.647),
        )
        .unwrap_err();
        assert!(point.message.contains("is a point, not a length"), "{point:?}");
        let absent = verified("points", &inputs("p1=0,0,0 p2=1,0,0"), "x_extent_mm", size(1.0))
            .unwrap_err();
        assert!(absent.message.contains("gives no result named x_extent_mm"));
        let malformed = verified("points", &["p1".to_owned()], "length_mm", size(1.0)).unwrap_err();
        assert_eq!(malformed.message, "an input is NAME=VALUE");
        let many = vec!["p1=0,0,0".to_owned(); MAX_INPUTS + 1];
        assert_eq!(
            verified("points", &many, "length_mm", size(1.0))
                .unwrap_err()
                .code,
            ErrorCode::LimitExceeded
        );
    }
}

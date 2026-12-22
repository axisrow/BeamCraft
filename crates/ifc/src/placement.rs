// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! The instance index and the placement frames shared by the readers of a received file
//! ([`crate::shapes`] and [`crate::members`]). Both readers index the same DATA lines, resolve
//! the same `IfcLocalPlacement` chains and split the same instance arguments, so the machinery
//! lives here once. It interprets structure only: no element, profile or mesh is built here.

use crate::guid;
use crate::read::{self, instance_head};
use std::collections::BTreeMap;

/// Largest number of instances indexed for reference resolution. A file under the input cap
/// cannot hold many more; beyond it the rest is not indexed and shapes are not read,
/// instead of growing the index without bound.
pub const MAX_INDEXED_INSTANCES: usize = 1_000_000;

/// Deepest `IfcLocalPlacement` chain resolved; deeper chains are a loss.
pub const MAX_PLACEMENT_DEPTH: usize = 64;

/// One rigid placement frame: the columns `x`, `y`, `z` and the translation `t`, so
/// `world = X*vx + Y*vy + Z*vz + t` in file units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    /// The local X direction, in world coordinates.
    pub x: [f64; 3],
    /// The local Y direction, in world coordinates.
    pub y: [f64; 3],
    /// The local Z direction, in world coordinates.
    pub z: [f64; 3],
    /// The origin, in world coordinates.
    pub t: [f64; 3],
}

impl Frame {
    /// No rotation and no translation.
    #[must_use]
    pub fn identity() -> Self {
        Self {
            x: [1.0, 0.0, 0.0],
            y: [0.0, 1.0, 0.0],
            z: [0.0, 0.0, 1.0],
            t: [0.0; 3],
        }
    }

    /// Maps a local point into this frame's coordinates.
    #[must_use]
    pub fn apply(&self, v: [f64; 3]) -> [f64; 3] {
        [
            self.x[0] * v[0] + self.y[0] * v[1] + self.z[0] * v[2] + self.t[0],
            self.x[1] * v[0] + self.y[1] * v[1] + self.z[1] * v[2] + self.t[1],
            self.x[2] * v[0] + self.y[2] * v[1] + self.z[2] * v[2] + self.t[2],
        ]
    }

    /// The frame of a space placed inside this one: a point in `inner`'s local space lands
    /// in this frame's coordinates. `self` is the outer frame. The columns are directions,
    /// so the outer translation never reaches them.
    #[must_use]
    pub fn compose(&self, inner: &Frame) -> Frame {
        let linear = |v: [f64; 3]| {
            [
                self.x[0] * v[0] + self.y[0] * v[1] + self.z[0] * v[2],
                self.x[1] * v[0] + self.y[1] * v[1] + self.z[1] * v[2],
                self.x[2] * v[0] + self.y[2] * v[1] + self.z[2] * v[2],
            ]
        };
        Frame {
            x: linear(inner.x),
            y: linear(inner.y),
            z: linear(inner.z),
            t: self.apply(inner.t),
        }
    }
}

/// The unit form of a direction, or `None` for a degenerate one.
#[must_use]
pub fn normalize(v: [f64; 3]) -> Option<[f64; 3]> {
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if !len.is_finite() || len <= 0.0 {
        return None;
    }
    Some([v[0] / len, v[1] / len, v[2] / len])
}

/// The cross product of two directions.
#[must_use]
pub fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// The dot product of two directions.
#[must_use]
pub fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// The `IfcAxis2Placement3D` frame of `location`, `axis` and `ref_direction` (each `None`
/// for `$`). `None` when a direction is degenerate: the frame is then not defined.
pub fn axis_frame(
    location: [f64; 3],
    axis: Option<[f64; 3]>,
    ref_direction: Option<[f64; 3]>,
) -> Option<Frame> {
    let z = normalize(axis.unwrap_or([0.0, 0.0, 1.0]))?;
    let x0 = normalize(ref_direction.unwrap_or([1.0, 0.0, 0.0]))?;
    // X orthogonalized against Z; a RefDirection parallel to Z leaves X undefined.
    let x = normalize([
        x0[0] - dot(x0, z) * z[0],
        x0[1] - dot(x0, z) * z[1],
        x0[2] - dot(x0, z) * z[2],
    ])?;
    let y = cross(z, x);
    if !y.iter().all(|v| v.is_finite()) {
        return None;
    }
    Some(Frame {
        x,
        y,
        z,
        t: location,
    })
}

/// A STEP REAL: decimal forms like `1.`, `-2.5` and `1.E-5` (a mantissa may end on the
/// dot). `None` for anything else, including a non-finite value.
pub fn parse_real(raw: &str) -> Option<f64> {
    let text = raw.trim();
    if text.is_empty() {
        return None;
    }
    let mut normalized = String::with_capacity(text.len() + 1);
    let mut previous = '\0';
    for c in text.chars() {
        if (c == 'e' || c == 'E') && previous == '.' {
            normalized.push('0');
        }
        normalized.push(c);
        previous = c;
    }
    normalized.parse::<f64>().ok().filter(|v| v.is_finite())
}

/// The exactly three reals of one inner list like `(1.,2.,3.)`.
pub fn parse_point(raw: &str) -> Option<[f64; 3]> {
    let inner = raw.trim().strip_prefix('(')?.strip_suffix(')')?;
    let mut parts = inner.split(',');
    let x = parse_real(parts.next()?)?;
    let y = parse_real(parts.next()?)?;
    let z = parse_real(parts.next()?)?;
    if parts.next().is_some() {
        return None;
    }
    Some([x, y, z])
}

/// The byte spans of the top-level arguments of an instance body, or `None` when the body
/// does not split (a multi-line fragment, an unbalanced string). Nothing is copied.
pub fn arg_spans(body: &str) -> Option<Vec<(usize, usize)>> {
    let bytes = body.as_bytes();
    let mut spans = Vec::new();
    let mut start = 0usize;
    let mut depth = 0usize;
    let mut in_string = false;
    let mut i = 0usize;
    while let Some(&b) = bytes.get(i) {
        if in_string {
            if b == b'\'' {
                if bytes.get(i.wrapping_add(1)) == Some(&b'\'') {
                    i += 1;
                } else {
                    in_string = false;
                }
            }
        } else {
            match b {
                b'\'' => in_string = true,
                b'(' => depth = depth.checked_add(1)?,
                b')' => depth = depth.checked_sub(1)?,
                b',' if depth == 0 => {
                    spans.push((start, i));
                    start = i + 1;
                }
                _ => {}
            }
        }
        i += 1;
    }
    if in_string || depth != 0 {
        return None;
    }
    spans.push((start, bytes.len()));
    Some(spans)
}

/// The text of one argument span within its instance body.
pub fn span_text<'a>(body: &'a str, spans: &[(usize, usize)], at: usize) -> &'a str {
    spans
        .get(at)
        .and_then(|(start, end)| body.get(*start..*end))
        .unwrap_or_default()
}

/// The `#n` of one reference argument, or `None` for `$` and anything else.
pub fn ref_of(text: &str) -> Option<u64> {
    let digits = text.trim().strip_prefix('#')?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// The `#n` list of one reference-list argument like `(#7,#9)`.
pub fn ref_list(text: &str) -> Option<Vec<u64>> {
    let inner = text
        .trim()
        .strip_prefix('(')
        .and_then(|rest| rest.strip_suffix(')'))?;
    let mut out = Vec::new();
    for item in inner.split(',') {
        out.push(ref_of(item)?);
    }
    Some(out)
}

/// The valid 22-character GlobalId of a product's first attribute, when it decodes.
pub fn first_global_id(attributes: &str) -> Option<String> {
    let text = read::first_string(attributes)?;
    guid::decode(text).ok()?;
    Some(text.to_owned())
}

/// The instance index and the memoized placement frames of one scan. The index answers
/// `#n` by instance name and attribute text; the frames resolve `IfcLocalPlacement` chains
/// over it. Reference resolution requires unique instance numbers and one DATA section;
/// the caller decides what a disabled resolution means for its own read.
pub struct Resolver<'a> {
    instances: Vec<(u64, String, &'a str)>,
    index: BTreeMap<u64, usize>,
    unique: bool,
    frames: BTreeMap<u64, Result<Frame, &'static str>>,
}

impl<'a> Resolver<'a> {
    /// Indexes every instance head of the DATA sections of `text`. Diagnostic events (a
    /// second DATA section, a repeated instance number, the instance cap) go to `loss` as
    /// `(code, detail)`; the caller owns their wording and their budget.
    pub fn index(text: &'a str, loss: &mut dyn FnMut(&'static str, String)) -> Self {
        let mut resolver = Self {
            instances: Vec::new(),
            index: BTreeMap::new(),
            unique: true,
            frames: BTreeMap::new(),
        };
        let mut sections = 0usize;
        let mut in_data = false;
        for raw in text.split('\n') {
            let line = raw.strip_suffix('\r').unwrap_or(raw);
            match (in_data, line) {
                (_, "DATA;") => {
                    in_data = true;
                    sections += 1;
                    if sections > 1 {
                        resolver.unique = false;
                        loss(
                            "MULTIPLE_DATA_SECTIONS",
                            "instance numbers may repeat across sections; the file is not \
                             resolved"
                                .to_owned(),
                        );
                    }
                }
                (true, "ENDSEC;") => in_data = false,
                (true, line) => {
                    if line.is_empty() || !line.starts_with('#') {
                        continue;
                    }
                    if let Some((id, name, attributes)) = instance_head(line) {
                        if resolver.instances.len() >= MAX_INDEXED_INSTANCES {
                            loss(
                                "INSTANCE_CAP",
                                format!(
                                    "more than {MAX_INDEXED_INSTANCES} instances exist; \
                                     further instances are not indexed"
                                ),
                            );
                            return resolver;
                        }
                        if resolver.index.contains_key(&id) {
                            resolver.unique = false;
                            loss(
                                "REPEATED_INSTANCE_NUMBER",
                                format!("#{id} occurs more than once; the file is not resolved"),
                            );
                        } else {
                            resolver.index.insert(id, resolver.instances.len());
                        }
                        resolver.instances.push((id, name, attributes));
                    }
                }
                (false, _) => {}
            }
        }
        resolver
    }

    /// Whether instance numbers are unique and one DATA section was seen, so a `#n` is
    /// unambiguous and references resolve.
    pub fn unique(&self) -> bool {
        self.unique
    }

    /// The (entity name, attribute text) of an indexed instance, copied out so no borrow
    /// of the resolver crosses a mutation.
    pub fn lookup(&self, id: u64) -> Option<(String, &'a str)> {
        self.index
            .get(&id)
            .and_then(|at| self.instances.get(*at))
            .map(|(_, name, body)| (name.clone(), *body))
    }

    /// Every indexed instance in file order, as `(#id, NAME, attribute text)`.
    pub fn instances(&self) -> &[(u64, String, &'a str)] {
        &self.instances
    }

    /// The composed world frame of the `IfcLocalPlacement` at `#at`, memoized. The stack
    /// guards loops and depth; both failures are fixed messages.
    pub fn frame_of(&mut self, at: u64, stack: &mut Vec<u64>) -> Result<Frame, &'static str> {
        if let Some(cached) = self.frames.get(&at) {
            return *cached;
        }
        let computed = if stack.contains(&at) {
            Err("the placement chain loops")
        } else if stack.len() >= MAX_PLACEMENT_DEPTH {
            Err("the placement chain is deeper than 64 steps")
        } else {
            stack.push(at);
            let computed = self.compute_frame(at, stack);
            stack.pop();
            computed
        };
        self.frames.insert(at, computed);
        computed
    }

    /// The frame of one bare `IfcAxis2Placement3D` instance at `#at`, without a surrounding
    /// `IfcLocalPlacement`; a swept solid carries its position this way.
    pub fn axis_placement_frame(&mut self, at: u64) -> Result<Frame, &'static str> {
        self.axes_frame(at)
    }

    /// The frame of one `IfcLocalPlacement(PlacementRelTo, RelativePlacement)`.
    fn compute_frame(&mut self, at: u64, stack: &mut Vec<u64>) -> Result<Frame, &'static str> {
        let Some((name, body)) = self.lookup(at) else {
            return Err("the placement refers to a missing instance");
        };
        if name != "IFCLOCALPLACEMENT" {
            return Err("the placement is not an IfcLocalPlacement");
        }
        let Some(spans) = arg_spans(body) else {
            return Err("the arguments of the placement do not split");
        };
        let local = match ref_of(span_text(body, &spans, 1).trim()) {
            Some(axes) => self.axes_frame(axes)?,
            None => return Err("the relative placement is not one instance reference"),
        };
        match span_text(body, &spans, 0).trim() {
            "$" => Ok(local),
            text => match ref_of(text) {
                Some(rel) => Ok(self.frame_of(rel, stack)?.compose(&local)),
                None => Err("the PlacementRelTo is neither $ nor one instance reference"),
            },
        }
    }

    /// The frame of one `IfcAxis2Placement3D(Location, Axis, RefDirection)`.
    fn axes_frame(&mut self, at: u64) -> Result<Frame, &'static str> {
        let Some((name, body)) = self.lookup(at) else {
            return Err("the relative placement refers to a missing instance");
        };
        if name != "IFCAXIS2PLACEMENT3D" {
            return Err("the relative placement is not an IfcAxis2Placement3D");
        }
        let Some(spans) = arg_spans(body) else {
            return Err("the arguments of the relative placement do not split");
        };
        let location = match ref_of(span_text(body, &spans, 0).trim()) {
            Some(point) => self.point_of(point)?,
            None => return Err("the location is not one instance reference"),
        };
        let direction =
            |resolver: &mut Self, text: &str| -> Result<Option<[f64; 3]>, &'static str> {
                match text.trim() {
                    "$" | "*" => Ok(None),
                    text => match ref_of(text) {
                        Some(at) => Ok(Some(resolver.direction_of(at)?)),
                        None => Err("a direction attribute is not one instance reference"),
                    },
                }
            };
        let axis = direction(self, span_text(body, &spans, 1))?;
        let ref_direction = direction(self, span_text(body, &spans, 2))?;
        axis_frame(location, axis, ref_direction).ok_or("the axis frame is degenerate")
    }

    /// The three reals of an `IfcCartesianPoint` at `#at`.
    fn point_of(&self, at: u64) -> Result<[f64; 3], &'static str> {
        let Some((name, body)) = self.lookup(at) else {
            return Err("the location refers to a missing instance");
        };
        if name != "IFCCARTESIANPOINT" {
            return Err("the location is not an IfcCartesianPoint");
        }
        let Some(spans) = arg_spans(body) else {
            return Err("the arguments of the location do not split");
        };
        parse_point(span_text(body, &spans, 0))
            .filter(|p| p.iter().all(|v| v.is_finite()))
            .ok_or("the location is not three real numbers")
    }

    /// The two or three reals of an `IfcDirection` at `#at`; a missing third is 0.
    fn direction_of(&self, at: u64) -> Result<[f64; 3], &'static str> {
        let Some((name, body)) = self.lookup(at) else {
            return Err("a direction refers to a missing instance");
        };
        if name != "IFCDIRECTION" {
            return Err("a direction is not an IfcDirection");
        }
        let Some(spans) = arg_spans(body) else {
            return Err("the arguments of a direction do not split");
        };
        let raw = span_text(body, &spans, 0);
        let inner = raw
            .trim()
            .strip_prefix('(')
            .and_then(|rest| rest.strip_suffix(')'))
            .ok_or("a direction is not a list of real numbers")?;
        let mut parts = inner.split(',');
        let x = parse_real(parts.next().ok_or("a direction holds no real number")?)
            .ok_or("a direction is not a list of real numbers")?;
        let y = parse_real(
            parts
                .next()
                .ok_or("a direction holds fewer than two reals")?,
        )
        .ok_or("a direction is not a list of real numbers")?;
        let z = match parts.next() {
            None => 0.0,
            Some(text) => {
                if parts.next().is_some() {
                    return Err("a direction holds more than three real numbers");
                }
                parse_real(text).ok_or("a direction is not a list of real numbers")?
            }
        };
        Ok([x, y, z])
    }
}

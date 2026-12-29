// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! V17 colour sets: saved representation sets and the temporary colouring overlay.
//!
//! A representation set is an ordered list of filter rules with a colour and a transparency
//! each. The V14 rules are evaluated by the shared model query used by `query-elements`. Sets live in `colour-sets.json` in the per-user configuration directory — the
//! personal display state of the user, next to the shortcuts — and never in the model store;
//! migrating them into the V12 view book's per-store sidecar is a later slice. The overlay is
//! the result of evaluating one set against the store head: a display-side map from element
//! id to colour. It is window state only; no part of it reaches the snapshot, the store or
//! any revision.

use crate::command;
use crate::tools::ToolError;
use beamcraft_engine::ElementId;
use beamcraft_host::control::Cancellation;
use beamcraft_json::{Json, Limits};
use beamcraft_model::digest::ContentDigest;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// File name of the saved sets in the configuration directory.
pub const FILE_NAME: &str = "colour-sets.json";
/// Format version this module reads.
pub const VERSION: u64 = 1;
/// Largest colour-sets file, in bytes.
pub const MAX_BYTES: usize = 65_536;
/// Most sets in one file, the built-in presets included.
pub const MAX_SETS: usize = 16;
/// Most rules in one set.
pub const MAX_RULES: usize = 32;
/// Name of the built-in class set, reserved so set names stay unique.
pub const CLASS_SET_NAME: &str = "Part classes";
/// Name of the built-in catalogue set (issue 526), reserved so set names stay unique.
pub const CATALOGUE_SET_NAME: &str = "Catalogue";

/// One rule of a set: the V14 rule JSON with the display colour and transparency to apply to
/// everything it matches.
#[derive(Debug, Clone, PartialEq)]
pub struct RuleAppearance {
    /// The persisted V14 rule evaluated against the verified store head.
    pub rule: Json,
    /// Display RGB bytes (the P15 palette is one source; any RGB is allowed).
    pub colour: [u8; 3],
    /// 0.0 opaque to 1.0 invisible, applied where the pipeline blends.
    pub transparency: f32,
}

/// The one reason a colour-sets file is refused; the wording stays the defaults-kept message's.
fn invalid<E>(_: E) -> &'static str {
    "the colour-sets file is not valid"
}

/// A saved, ordered list of rules with colours. The first matching rule wins.
#[derive(Debug, Clone, PartialEq)]
pub struct Set {
    /// Unique readable name.
    pub name: String,
    /// The ordered rules.
    pub rules: Vec<RuleAppearance>,
}

impl Set {
    /// The tint of one rule: colour bytes as display f32, transparency folded into alpha.
    pub fn tint(rule: &RuleAppearance) -> [f32; 4] {
        let transparency = rule.transparency.clamp(0.0, 1.0);
        [
            f32::from(rule.colour[0]) / 255.0,
            f32::from(rule.colour[1]) / 255.0,
            f32::from(rule.colour[2]) / 255.0,
            1.0 - transparency,
        ]
    }

    /// One-line description of a rule for the legend: the field, the operator and the value.
    /// A composite rule (`any` / `all`) describes as its branches joined; a branch nest past
    /// the depth cap, a shape the legend cannot read, says `?`.
    pub fn describe(rule: &Json) -> String {
        Self::describe_at(rule, 0)
    }

    fn describe_at(rule: &Json, depth: u8) -> String {
        if depth > 4 {
            return "?".into();
        }
        for (key, joiner) in [("any", " or "), ("all", " and ")] {
            if let Ok(branches) = rule.get(key).and_then(Json::array) {
                return branches
                    .iter()
                    .map(|branch| Self::describe_at(branch, depth + 1))
                    .collect::<Vec<_>>()
                    .join(joiner);
            }
        }
        let field = rule.get("field").and_then(Json::string).unwrap_or("?");
        let attribute = match rule.get("attribute") {
            Ok(name) => format!(" {}", name.string().unwrap_or("?")),
            Err(_) => String::new(),
        };
        let op = rule.get("op").and_then(Json::string).unwrap_or("?");
        let value = match rule.get("value") {
            Ok(Json::String(text)) => text.clone(),
            Ok(other) => match other {
                Json::Number(text) => text.clone(),
                Json::Bool(value) => value.to_string(),
                _ => "?".into(),
            },
            Err(_) => "?".into(),
        };
        format!("{field}{attribute} {op} {value}")
    }
}

/// The saved sets of one user: the built-in presets first, then the file's sets.
#[derive(Debug, Clone, PartialEq)]
pub struct Sets(Vec<Set>);

/// The built-in class set: one rule per default palette entry (P15), classes 0 to 7 opaque.
/// It gives colour-by-class without authoring anything; a custom set replaces it in effect by
/// listing its own class rules first.
pub fn class_set() -> Set {
    Set {
        name: CLASS_SET_NAME.into(),
        rules: beamcraft_engine::class_palette::DEFAULT_CLASS_PALETTE
            .iter()
            .enumerate()
            .map(|(class, colour)| RuleAppearance {
                rule: Json::object([
                    ("field", Json::text("class")),
                    ("op", Json::text("eq")),
                    ("value", Json::uint(class as u64)),
                ]),
                colour: *colour,
                transparency: 0.0,
            })
            .collect(),
    }
}

/// The built-in catalogue set (issue 526): the drawing convention colour-codes the element
/// classes — members, plates and fittings, bolt groups — and everything else stays
/// uncoloured. A bolt group reaches the scene as one merged mesh of one element (kind
/// `connection`), so the whole stack paints as the bolt class. The hues are the owner's
/// decision recorded in issue 526 on 2026-11-06: member `#7A93A8`, plate `#E6C346`, bolt
/// `#8E4E3C`. The tint multiplies the shaded base colour (V17).
pub fn catalogue_set() -> Set {
    let kind = |value: &str| {
        Json::object([
            ("field", Json::text("type")),
            ("op", Json::text("eq")),
            ("value", Json::text(value)),
        ])
    };
    let mut rules = Vec::new();
    let mut push = |rule: Json, colour: [u8; 3]| {
        rules.push(RuleAppearance {
            rule,
            colour,
            transparency: 0.0,
        });
    };
    push(
        Json::object([("any", Json::Array(vec![kind("beam"), kind("column")]))]),
        [122, 147, 168], // #7A93A8
    );
    push(kind("plate"), [230, 195, 70]); // #E6C346
    push(kind("connection"), [142, 78, 60]); // #8E4E3C
    Set {
        name: CATALOGUE_SET_NAME.into(),
        rules,
    }
}

/// The built-in presets in display order: the catalogue set first, the P15 class set second.
fn presets() -> Vec<Set> {
    vec![catalogue_set(), class_set()]
}

/// The catalogue overlay of a snapshot: the set's three rules are `type eq` rules, so the
/// kinds the snapshot carries answer them — the same elements the engine's rule evaluation
/// colours, derived where the kinds already are (issue 562 items 20 and 34). The model then
/// colours as it is delivered, with no CLI round trip, and elements another process added
/// colour with the next refresh like the rest.
pub fn catalogue_overlay(entries: &[beamcraft_engine::ElementEntry]) -> Overlay {
    let set = catalogue_set();
    let mut tints = set.rules.iter().map(Set::tint);
    let Some(member) = tints.next() else {
        return Overlay::default();
    };
    let Some(plate) = tints.next() else {
        return Overlay::default();
    };
    let Some(bolt) = tints.next() else {
        return Overlay::default();
    };
    let mut map = BTreeMap::new();
    for entry in entries {
        let tint = match entry.kind {
            beamcraft_engine::ElementKind::Beam | beamcraft_engine::ElementKind::Column => member,
            beamcraft_engine::ElementKind::Plate => plate,
            beamcraft_engine::ElementKind::Connection => bolt,
            // Everything else of the set stays uncoloured.
            _ => continue,
        };
        map.insert(entry.id, tint);
    }
    Overlay(map, BTreeSet::new())
}

/// Maps an integer part class through the P15 palette, matching the USD `primvars:displayColor`
/// and `/World/Looks/PartClass*` convention (`unsigned |class| mod 8`).
pub fn class_rgb(class: i32) -> [u8; 3] {
    beamcraft_engine::class_palette::class_colour(
        class,
        &beamcraft_engine::class_palette::DEFAULT_CLASS_PALETTE,
    )
    .unwrap_or([126, 143, 159])
}

/// The class-based overlay of a snapshot using each element's authored `steel:class` read
/// from the same verified inspection. Mirrors U08 USD `primvars:displayColor` and Tekla-style
/// part class colouring without running eight `query-elements` subprocesses.
pub fn class_overlay(
    entries: &[beamcraft_engine::ElementEntry],
    classes: &BTreeMap<ElementId, i32>,
) -> Overlay {
    let mut map = BTreeMap::new();
    for entry in entries {
        let Some(&class) = classes.get(&entry.id) else {
            continue;
        };
        let [r, g, b] = class_rgb(class);
        map.insert(
            entry.id,
            [
                f32::from(r) / 255.0,
                f32::from(g) / 255.0,
                f32::from(b) / 255.0,
                1.0,
            ],
        );
    }
    Overlay(map, BTreeSet::new())
}

impl Default for Sets {
    fn default() -> Self {
        Self(presets())
    }
}

impl Sets {
    /// The sets in display order.
    pub fn list(&self) -> &[Set] {
        &self.0
    }

    /// The set of `name`, if saved.
    pub fn find(&self, name: &str) -> Option<&Set> {
        self.0.iter().find(|set| set.name == name)
    }

    /// Whether the user keeps a set of their own beyond the built-in presets. While they do
    /// not, the window applies the catalogue set on its own (issue 526); a set in
    /// `colour-sets.json` is that choice and turns the automatic default off.
    pub fn has_own(&self) -> bool {
        self.0
            .iter()
            .any(|set| set.name != CLASS_SET_NAME && set.name != CATALOGUE_SET_NAME)
    }

    /// The sets of `config_dir` (`None` is the user's default directory): the presets
    /// always; a missing file is a normal first run, a damaged one keeps the presets and is
    /// reported, never overwritten.
    pub fn load(config_dir: Option<&Path>) -> (Self, Option<String>) {
        let Some(dir) =
            config_dir.map_or_else(crate::shortcuts::default_dir, |d| Some(d.to_path_buf()))
        else {
            return (Self::default(), None);
        };
        let bytes = match std::fs::read(dir.join(FILE_NAME)) {
            Ok(bytes) if bytes.len() <= MAX_BYTES => bytes,
            Ok(_) => {
                return (
                    Self::default(),
                    Some("the colour-sets file is larger than 64 KiB; the preset is kept".into()),
                );
            }
            // A missing file is a normal first run, not a failure.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Self::default(), None),
            Err(e) => {
                return (
                    Self::default(),
                    Some(format!(
                        "the colour-sets file could not be read ({e}); the preset is kept"
                    )),
                );
            }
        };
        match Self::decode(&bytes) {
            Ok(sets) => (sets, None),
            Err(reason) => (
                Self::default(),
                Some(format!("{reason}; the preset is kept")),
            ),
        }
    }

    /// Reads sets bytes: the class preset plus every complete version-1 set.
    pub fn decode(bytes: &[u8]) -> Result<Self, &'static str> {
        let json = beamcraft_json::decode(bytes, &limits())
            .map_err(|_| "the colour-sets file is not valid")?;
        json.closed(&["version", "sets"])
            .map_err(|_| "the colour-sets file is not valid")?;
        let version = json
            .get("version")
            .and_then(Json::unsigned)
            .map_err(|_| "the colour-sets file is not valid")?;
        if version != VERSION {
            return Err("the colour-sets file has another version");
        }
        let mut sets = presets();
        for entry in json.get("sets").and_then(Json::array).map_err(invalid)? {
            if sets.len() >= MAX_SETS {
                return Err("the colour-sets file holds too many sets");
            }
            entry.closed(&["name", "rules"]).map_err(invalid)?;
            let name = entry
                .get("name")
                .and_then(Json::string)
                .map_err(invalid)?
                .to_owned();
            if name.is_empty() || name.len() > 64 {
                return Err("a set name is empty or longer than 64 bytes");
            }
            if sets.iter().any(|set| set.name == name) {
                return Err("two sets share one name");
            }
            let rules = entry.get("rules").and_then(Json::array).map_err(invalid)?;
            if rules.is_empty() || rules.len() > MAX_RULES {
                return Err("a set holds no rules or too many");
            }
            let mut appearances = Vec::new();
            for rule in rules {
                rule.closed(&["rule", "colour", "transparency"])
                    .map_err(invalid)?;
                let colour = rule
                    .get("colour")
                    .and_then(Json::array)
                    .map_err(invalid)?
                    .iter()
                    .map(|c| {
                        c.unsigned().map_err(invalid).and_then(|v| {
                            u8::try_from(v).map_err(|_| "a colour byte is outside 0 to 255")
                        })
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let colour =
                    <[u8; 3]>::try_from(colour).map_err(|_| "a colour is not three bytes")?;
                let transparency = rule
                    .get("transparency")
                    .and_then(Json::float)
                    .map_err(|_| "a transparency is not a number")?;
                if !(0.0..=1.0).contains(&transparency) {
                    return Err("a transparency is outside 0.0 to 1.0");
                }
                appearances.push(RuleAppearance {
                    rule: rule.get("rule").map_err(invalid)?.clone(),
                    colour,
                    transparency: transparency as f32,
                });
            }
            sets.push(Set {
                name,
                rules: appearances,
            });
        }
        Ok(Self(sets))
    }
}

fn limits() -> Limits {
    Limits {
        bytes: MAX_BYTES,
        // A set adds three levels over a V14 rule's depth eight.
        depth: 12,
        tokens: 4_096,
        string_bytes: 256,
        scratch_bytes: 4_096 * 256,
    }
}

/// The display colour of everything a set matched: element id to tint, first rule wins. A
/// view's filter overrides also hide elements: those are not drawn at all.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Overlay(BTreeMap<ElementId, [f32; 4]>, BTreeSet<ElementId>);

/// The elements one filter matched and the tint it gives them (`None` hides them).
pub type OverrideMatch = (std::sync::Arc<BTreeSet<ElementId>>, Option<[f32; 4]>);

/// The neutral tint: no overlay at all, the pipeline's own colours.
pub const WHITE: [f32; 4] = [1.0, 1.0, 1.0, 1.0];

/// The tint of an element with an error, the red of the refused bolt preview.
pub const FAULT: [f32; 4] = [0.9, 0.12, 0.12, 1.0];

impl Overlay {
    /// Builds the overlay of rules in order: an element takes the first rule that matched it.
    pub fn from_rules(matches: Vec<(BTreeSet<ElementId>, [f32; 4])>) -> Self {
        let mut map = BTreeMap::new();
        for (ids, tint) in matches {
            for id in ids {
                map.entry(id).or_insert(tint);
            }
        }
        Self(map, BTreeSet::new())
    }

    /// The overlay of a view's filter overrides in order, over `base` (the colour set shown in
    /// the window, if any): an element takes the first override whose filter matched it, a
    /// `None` tint hides it, and an element no override matched keeps its `base` colour.
    pub fn from_overrides(matches: Vec<OverrideMatch>, base: Option<&Self>) -> Self {
        let mut map = BTreeMap::new();
        let mut hidden = BTreeSet::new();
        for (ids, tint) in matches {
            for id in ids.iter() {
                if map.contains_key(id) || hidden.contains(id) {
                    continue;
                }
                match tint {
                    Some(tint) => {
                        map.insert(*id, tint);
                    }
                    None => {
                        hidden.insert(*id);
                    }
                }
            }
        }
        if let Some(base) = base {
            for (id, tint) in &base.0 {
                if !hidden.contains(id) {
                    map.entry(*id).or_insert(*tint);
                }
            }
        }
        Self(map, hidden)
    }

    /// The overlay with the elements that carry an error in [`FAULT`], over any other colour;
    /// `None` when there is nothing to colour or hide.
    pub fn with_faults<'a>(
        base: Option<&'a Self>,
        faults: impl IntoIterator<Item = ElementId>,
    ) -> Option<std::borrow::Cow<'a, Self>> {
        let mut faults = faults.into_iter().peekable();
        if faults.peek().is_none() {
            return base.map(std::borrow::Cow::Borrowed);
        }
        let mut overlay = base.cloned().unwrap_or_default();
        overlay.0.extend(faults.map(|id| (id, FAULT)));
        Some(std::borrow::Cow::Owned(overlay))
    }

    /// The tint of `id`: the matching rule's colour, or [`WHITE`].
    pub fn tint_of(&self, id: ElementId) -> [f32; 4] {
        self.0.get(&id).copied().unwrap_or(WHITE)
    }

    /// Whether `id` carries a colour.
    pub fn contains(&self, id: ElementId) -> bool {
        self.0.contains_key(&id)
    }

    /// Whether `id` is hidden by a view's filter override.
    pub fn hides(&self, id: ElementId) -> bool {
        self.1.contains(&id)
    }

    /// The elements hidden by a view's filter overrides.
    pub fn hidden(&self) -> &BTreeSet<ElementId> {
        &self.1
    }

    /// The coloured elements with their tints, in id order.
    pub fn entries(&self) -> impl Iterator<Item = (ElementId, [f32; 4])> + '_ {
        self.0.iter().map(|(id, tint)| (*id, *tint))
    }

    /// How many elements carry a colour.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether nothing is coloured or hidden.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty() && self.1.is_empty()
    }
}

/// Evaluates a set using the same verified head for every rule when a manifest is supplied.
pub fn evaluate(
    worker: &Path,
    store: &Path,
    set: &Set,
    manifest: Option<ContentDigest>,
    cancel: &Cancellation,
) -> Result<Overlay, ToolError> {
    let mut matches = Vec::new();
    for rule in &set.rules {
        let ids = matching_ids(worker, store, &rule.rule, manifest, cancel)?;
        matches.push((ids.into_iter().collect(), Set::tint(rule)));
    }
    Ok(Overlay::from_rules(matches))
}

/// Reads all element identities that match one persisted V14 rule.
pub(crate) fn matching_ids(
    worker: &Path,
    store: &Path,
    rule: &Json,
    manifest: Option<ContentDigest>,
    cancel: &Cancellation,
) -> Result<Vec<ElementId>, ToolError> {
    if cancel.is_cancelled() {
        return Err(ToolError::local(
            "CANCELLED",
            "the evaluation was cancelled",
        ));
    }
    let store = store.to_str().ok_or_else(|| {
        ToolError::local("INVALID_ARGUMENT", "the filter store path is not UTF-8")
    })?;
    let bytes = rule.encode(&limits()).map_err(|error| {
        ToolError::local(
            "INVALID_ARGUMENT",
            format!("the filter rule does not encode ({error:?})"),
        )
    })?;
    let rule = String::from_utf8(bytes)
        .map_err(|_| ToolError::local("INVALID_ARGUMENT", "the filter rule is not UTF-8"))?;
    let control = command::control_for(cancel.clone())?;
    Ok(beamcraft_commands::worker::matching_elements_at(
        worker, store, rule, manifest, &control,
    )?)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
    use super::*;

    fn id(n: u64) -> ElementId {
        ElementId::parse(&format!("019a7bf0-0000-7000-8000-{n:012x}")).unwrap()
    }

    fn rule_json(field: &str, value: u64) -> Json {
        Json::object([
            ("field", Json::text(field)),
            ("op", Json::text("eq")),
            ("value", Json::uint(value)),
        ])
    }

    fn file_bytes(sets: &Set) -> Vec<u8> {
        Json::object([
            ("version", Json::uint(VERSION)),
            (
                "sets",
                Json::Array(vec![Json::object([
                    ("name", Json::text(sets.name.clone())),
                    (
                        "rules",
                        Json::Array(
                            sets.rules
                                .iter()
                                .map(|r| {
                                    Json::object([
                                        ("rule", r.rule.clone()),
                                        (
                                            "colour",
                                            Json::Array(
                                                r.colour
                                                    .iter()
                                                    .map(|c| Json::uint(u64::from(*c)))
                                                    .collect(),
                                            ),
                                        ),
                                        ("transparency", Json::Number(r.transparency.to_string())),
                                    ])
                                })
                                .collect(),
                        ),
                    ),
                ])]),
            ),
        ])
        .encode(&limits())
        .unwrap()
    }

    #[test]
    fn the_preset_has_one_rule_per_palette_class_and_loads_without_a_file() {
        let preset = class_set();
        assert_eq!(preset.name, CLASS_SET_NAME);
        assert_eq!(preset.rules.len(), 8);
        for (class, rule) in preset.rules.iter().enumerate() {
            assert_eq!(
                rule.colour,
                beamcraft_engine::class_palette::DEFAULT_CLASS_PALETTE[class]
            );
            assert_eq!(rule.transparency, 0.0);
            assert_eq!(
                rule.rule.get("value").and_then(Json::unsigned).unwrap(),
                class as u64
            );
        }
        // A scratch directory, so a colour-sets file the user really saved never decides
        // what "no file" means here.
        let scratch = std::env::temp_dir().join(format!(
            "beamcraft-colour-sets-{}-{}",
            std::process::id(),
            line!()
        ));
        let _ = std::fs::remove_dir_all(&scratch);
        let (sets, note) = Sets::load(Some(&scratch));
        assert_eq!(sets, Sets::default());
        assert!(note.is_none(), "a missing file is a normal first run");
        assert!(!sets.has_own(), "the presets alone are not the user's own");
    }

    #[test]
    fn an_error_colours_its_element_over_any_set_and_leaves_hidden_ones_hidden() {
        let id = |n: u8| {
            ElementId::parse(&format!("019a7bf0-0000-7000-8000-0000000000{n:02x}")).unwrap()
        };
        let green = [0.0, 1.0, 0.0, 1.0];
        let base = Overlay::from_overrides(
            vec![
                (std::sync::Arc::new([id(1), id(2)].into()), Some(green)),
                (std::sync::Arc::new([id(3)].into()), None),
            ],
            None,
        );
        let marked = Overlay::with_faults(Some(&base), [id(1), id(3)]).unwrap();
        assert_eq!(marked.tint_of(id(1)), FAULT);
        assert_eq!(marked.tint_of(id(2)), green);
        assert!(marked.hides(id(3)));
        // With no set shown the error still has its colour, and without errors nothing changes.
        let alone = Overlay::with_faults(None, [id(1)]).unwrap();
        assert_eq!((alone.tint_of(id(1)), alone.tint_of(id(2))), (FAULT, WHITE));
        assert_eq!(
            Overlay::with_faults(Some(&base), []).as_deref(),
            Some(&base)
        );
        assert!(Overlay::with_faults(None, []).is_none());
    }

    #[test]
    fn the_catalogue_set_colours_the_element_classes_by_kind() {
        let set = catalogue_set();
        assert_eq!(set.name, CATALOGUE_SET_NAME);
        assert_eq!(
            set.rules.len(),
            3,
            "member, plate/fitting and bolt, everything else uncoloured"
        );
        let kinds = |rule: &RuleAppearance| -> Vec<String> {
            match rule.rule.get("any") {
                Ok(group) => group
                    .array()
                    .unwrap()
                    .iter()
                    .map(|r| r.get("value").unwrap().string().unwrap().to_owned())
                    .collect(),
                Err(_) => vec![rule.rule.get("value").unwrap().string().unwrap().to_owned()],
            }
        };
        let member = &set.rules[0];
        assert_eq!(kinds(member), ["beam", "column"], "the linear members");
        let plate = &set.rules[1];
        assert_eq!(kinds(plate), ["plate"], "plates and fittings");
        let bolt = &set.rules[2];
        assert_eq!(kinds(bolt), ["connection"], "the merged fastener stack");
        // The hues recorded in issue 526 (owner decision, 2026-11-06): member #7A93A8,
        // plate #E6C346, bolt #8E4E3C — three distinct, opaque class colours.
        assert_eq!(member.colour, [122, 147, 168]);
        assert_eq!(plate.colour, [230, 195, 70]);
        assert_eq!(bolt.colour, [142, 78, 60]);
        for rule in &set.rules {
            assert_eq!(rule.transparency, 0.0);
        }
        assert!(member.rule.get("any").is_ok(), "members are a kind group");
        assert_eq!(
            plate.rule.get("field").and_then(Json::string).unwrap(),
            "type"
        );
        assert_eq!(
            bolt.rule.get("field").and_then(Json::string).unwrap(),
            "type"
        );
        // The legend reads every catalogue rule as field/operator/value (issue 562 item 16).
        assert_eq!(
            Set::describe(&member.rule),
            "type eq beam or type eq column"
        );
        assert_eq!(Set::describe(&plate.rule), "type eq plate");
        assert_eq!(Set::describe(&bolt.rule), "type eq connection");
        // Both presets ride in every load; a file set cannot take a preset's name. The
        // scratch directory keeps the user's real colour-sets file out of the assertion.
        let scratch = std::env::temp_dir().join(format!(
            "beamcraft-colour-sets-{}-{}",
            std::process::id(),
            line!()
        ));
        let _ = std::fs::remove_dir_all(&scratch);
        let (sets, note) = Sets::load(Some(&scratch));
        assert!(note.is_none());
        assert_eq!(sets.find(CATALOGUE_SET_NAME), Some(&catalogue_set()));
        assert_eq!(sets.find(CLASS_SET_NAME), Some(&class_set()));
        assert!(!sets.has_own());
        let clash = Set {
            name: CATALOGUE_SET_NAME.into(),
            rules: vec![RuleAppearance {
                rule: rule_json("class", 1),
                colour: [1, 2, 3],
                transparency: 0.0,
            }],
        };
        assert!(Sets::decode(&file_bytes(&clash)).is_err());
    }

    #[test]
    fn sets_round_trip_through_the_file_shape_and_names_stay_unique() {
        let set = Set {
            name: "Bold plates".into(),
            rules: vec![
                RuleAppearance {
                    rule: rule_json("class", 2),
                    colour: [225, 157, 65],
                    transparency: 0.25,
                },
                RuleAppearance {
                    rule: Json::object([("any", Json::Array(vec![rule_json("class", 3)]))]),
                    colour: [112, 139, 220],
                    transparency: 0.5,
                },
            ],
        };
        let bytes = file_bytes(&set);
        let sets = Sets::decode(&bytes).unwrap();
        assert_eq!(sets.list().len(), 3, "the presets plus the file's one set");
        assert_eq!(sets.find("Bold plates"), Some(&set));
        assert_eq!(sets.find(CLASS_SET_NAME), Some(&class_set()));
        assert!(sets.has_own(), "a file set is the user's own");
        // The presets' names are reserved, and two file sets cannot share one name.
        let clash = Set {
            name: CLASS_SET_NAME.into(),
            rules: vec![RuleAppearance {
                rule: rule_json("class", 1),
                colour: [1, 2, 3],
                transparency: 0.0,
            }],
        };
        assert!(Sets::decode(&file_bytes(&clash)).is_err());
    }

    #[test]
    fn damaged_bounds_and_other_versions_are_refused_with_the_preset_kept() {
        for bytes in [
            &b"{"[..],
            b"{}",
            br#"{"version":2,"sets":[]}"#,
            br#"{"version":1,"sets":[{"name":"","rules":[{"rule":{},"colour":[1,2,3],"transparency":0.0}]}]}"#,
            br#"{"version":1,"sets":[{"name":"A","rules":[]}]}"#,
            br#"{"version":1,"sets":[{"name":"A","rules":[{"rule":{},"colour":[1,2],"transparency":0.0}]}]}"#,
            br#"{"version":1,"sets":[{"name":"A","rules":[{"rule":{},"colour":[1,2,3],"transparency":1.5}]}]}"#,
            br#"{"version":1,"sets":[{"name":"A","rules":[{"rule":{},"colour":[1,2,3],"transparency":0.0,"extra":1}]}]}"#,
        ] {
            assert!(Sets::decode(bytes).is_err(), "{:?}", String::from_utf8_lossy(bytes));
        }
        // A damaged file loads the preset and reports, like the shortcuts file.
        let dir = std::env::temp_dir().join(format!(
            "beamcraft-views-{}-{}",
            std::process::id(),
            line!()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(FILE_NAME), b"{").unwrap();
        let (sets, note) = Sets::load(Some(&dir));
        assert_eq!(sets, Sets::default());
        assert!(note.is_some());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn tints_fold_transparency_and_the_first_matching_rule_wins() {
        let rule = RuleAppearance {
            rule: rule_json("class", 1),
            colour: [225, 157, 65],
            transparency: 0.5,
        };
        assert_eq!(
            Set::tint(&rule),
            [225.0 / 255.0, 157.0 / 255.0, 65.0 / 255.0, 0.5]
        );
        let overlay = Overlay::from_rules(vec![
            ([id(1), id(2)].into_iter().collect(), [1.0, 0.0, 0.0, 1.0]),
            ([id(2), id(3)].into_iter().collect(), [0.0, 1.0, 0.0, 1.0]),
        ]);
        assert_eq!(overlay.len(), 3);
        assert_eq!(overlay.tint_of(id(1)), [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(
            overlay.tint_of(id(2)),
            [1.0, 0.0, 0.0, 1.0],
            "first rule wins"
        );
        assert_eq!(overlay.tint_of(id(3)), [0.0, 1.0, 0.0, 1.0]);
        assert_eq!(overlay.tint_of(id(9)), WHITE, "unmatched stays neutral");
        assert!(!overlay.is_empty());
        assert!(Overlay::default().is_empty());
    }

    #[test]
    fn rules_describe_their_field_operator_and_value() {
        assert_eq!(Set::describe(&rule_json("class", 3)), "class eq 3");
        assert_eq!(
            Set::describe(&Json::object([
                ("field", Json::text("attribute")),
                ("attribute", Json::text("Mark")),
                ("op", Json::text("starts-with")),
                ("value", Json::text("B")),
            ])),
            "attribute Mark starts-with B"
        );
    }

    #[test]
    fn a_cancelled_evaluation_reports_cancellation_before_spawning() {
        let missing = Path::new("beamcraft-missing-worker");
        let cancel = Cancellation::default();
        cancel.cancel();
        let error = evaluate(missing, missing, &class_set(), None, &cancel).unwrap_err();
        assert_eq!(error.code, "CANCELLED");
    }
}

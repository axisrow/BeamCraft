// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

//! The fold of a per-element derived stack for one read (U15).
//!
//! `derived.usda` sublayers one layer per element, and an element layer nests its results under
//! `over` specs of its whole ancestor chain. For every property it reads, the composer probes
//! every sublayer of the prim's layer stack and every site of every ancestor's stack, so a read
//! costs (elements × layers): it grew with the square of the element count.
//!
//! A read composes the stack folded: the element layers a stack layer sublayers first are merged
//! into that stack layer, which keeps only its other sublayers. Nothing is written. The folded
//! stack is served to the composer of this read alone, and the provenance of its sites is
//! expanded back to the layers that author them ([`Fold::authors`]).
//!
//! The fold is taken only where it composes exactly what the stored stack composes
//! ([`Fold::plan`]):
//!
//! * An element layer sublayers nothing, authors no internal reference and, at its pseudo-root,
//!   holds nothing that composes.
//! * A path an element layer shares with others (the ancestor chain, the pseudo-root) is, in
//!   every element layer but the strongest, nothing but child names and an `over` specifier.
//!   The strongest opinion there is kept and the child names are united; the weaker sublayers
//!   stay where they were.
//! * A path an element layer owns is authored by that layer alone: not by the stack layer, not
//!   by another element layer and not by a weaker sublayer. Merged, it stays between the stack
//!   layer's own opinions and the weaker sublayers', where it was.
//! * An element layer's only asset paths are its external references, the one asset-valued
//!   field `load_asset` admits in an owned layer; they are re-anchored from the element layer's
//!   folder to the stack layer's.

use crate::authored::element_layer_id;
use crate::preflight;
use crate::*;
use openusd::sdf::{self, AbstractData};
use openusd::usda::TextWriter;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// The pseudo-root fields of an element layer that compose nothing.
const INERT: [&str; 6] = [
    "comment",
    "customLayerData",
    "defaultPrim",
    "documentation",
    "metersPerUnit",
    "upAxis",
];

/// A stack layer served folded to the composer, and the layers its sites stand for.
#[derive(Default)]
pub(crate) struct Fold {
    stack: String,
    bytes: Arc<[u8]>,
    /// By spec path: the layers that author a spec there, strongest first. A layer's own
    /// opinion is stronger than its sublayers, so the stack layer comes before the element
    /// layers it sublayers, and those in sublayer order.
    origins: BTreeMap<sdf::Path, Vec<String>>,
}

impl Fold {
    /// The bytes composed in place of the stored `name`: the folded stack, or `None`.
    pub(crate) fn served(&self, name: &str) -> Option<Arc<[u8]>> {
        (name == self.stack).then(|| Arc::clone(&self.bytes))
    }

    /// The layers a site of the folded `stack` at `path` stands for. `None` when `layer` is not
    /// the folded stack, or when the stack authors the spec itself.
    pub(crate) fn authors(&self, layer: &str, path: &sdf::Path) -> Option<&[String]> {
        (layer == self.stack)
            .then(|| self.origins.get(path))
            .flatten()
            .map(Vec::as_slice)
    }

    /// The fold of the first stack layer whose leading sublayers are element layers, or the
    /// empty fold where none can be taken.
    pub(crate) fn plan(
        request: &OpenRequest,
        assets: &BTreeMap<String, &Asset>,
        parsed: &BTreeMap<String, Box<dyn AbstractData>>,
        graph: &BTreeMap<String, Vec<String>>,
        control: &Control,
    ) -> Result<Fold, Diagnostic> {
        let root = sdf::Path::abs_root();
        for name in assets.keys() {
            control.check()?;
            let owned = |layer: &str| request.owned_layers.contains(layer);
            let Some(data) = parsed.get(name) else {
                continue;
            };
            if !owned(name) || !name.ends_with(".usda") {
                continue;
            }
            let list = match data.try_field(&root, "subLayers") {
                Ok(Some(value)) => value,
                Ok(None) => continue,
                Err(_) => return Err(corrupt()),
            };
            let sdf::Value::StringVec(list) = list.as_ref() else {
                return Err(corrupt());
            };
            let offsets = match data.try_field(&root, "subLayerOffsets") {
                Ok(Some(value)) => {
                    let sdf::Value::LayerOffsetVec(offsets) = value.as_ref() else {
                        return Err(corrupt());
                    };
                    Some(offsets.clone())
                }
                Ok(None) => None,
                Err(_) => return Err(corrupt()),
            };
            if offsets
                .as_ref()
                .is_some_and(|offsets| offsets.len() != list.len())
            {
                continue;
            }
            // The element layers open the list, strongest first; a layer that is not one ends
            // the block.
            let mut members: Vec<String> = Vec::new();
            let mut rest: Vec<String> = Vec::new();
            for target in list {
                let target = preflight::anchored(target, name)?;
                if rest.is_empty() && element_layer_id(&target).is_some() && owned(&target) {
                    members.push(target);
                } else {
                    rest.push(target);
                }
            }
            let distinct = BTreeSet::from_iter(&members).len() == members.len();
            if members.len() < 2 || !distinct {
                continue;
            }
            let split = list.split_at(members.len()).1;
            let offsets = offsets
                .map(|offsets| offsets.split_at(members.len()).1.to_vec())
                .unwrap_or_default();
            let block = Block {
                kept: split.to_vec(),
                kept_offsets: offsets,
                members,
                rest,
            };
            if let Some(fold) = fold(name, &**data, &block, parsed, graph, control)? {
                return Ok(fold);
            }
        }
        Ok(Fold::default())
    }
}

/// The element layers a stack layer sublayers first, the sublayers that follow them and the
/// authored spellings and offsets of the latter.
struct Block {
    members: Vec<String>,
    rest: Vec<String>,
    kept: Vec<String>,
    kept_offsets: Vec<sdf::LayerOffset>,
}

/// The child names of a shared path, strongest first: those the stack layer lists, then one
/// per element layer that the list does not hold yet.
#[derive(Default)]
struct ChildNames {
    names: Vec<openusd::tf::Token>,
    known: BTreeSet<String>,
}

impl ChildNames {
    /// Takes over the list the merged layer authors at `path`, or starts an empty one.
    fn take(merged: &sdf::Data, path: &sdf::Path) -> Result<Self, Diagnostic> {
        let names = match merged
            .try_field(path, "primChildren")
            .map_err(|_| corrupt())?
        {
            Some(value) => {
                let sdf::Value::TokenVec(known) = value.as_ref() else {
                    return Err(corrupt());
                };
                known.clone()
            }
            None => Vec::new(),
        };
        let known = names.iter().map(|name| name.as_str().to_owned()).collect();
        Ok(Self { names, known })
    }

    /// Appends the child names of a weaker opinion.
    fn add(&mut self, added: &[openusd::tf::Token]) {
        for name in added {
            if self.known.insert(name.as_str().to_owned()) {
                self.names.push(name.clone());
            }
        }
    }
}

/// Merges the block into the stack layer (`data`, its parsed specs) and emits the folded stack
/// with the kept sublayers. `None` keeps the stack unfolded.
fn fold(
    stack: &str,
    data: &dyn AbstractData,
    block: &Block,
    parsed: &BTreeMap<String, Box<dyn AbstractData>>,
    graph: &BTreeMap<String, Vec<String>>,
    control: &Control,
) -> Result<Option<Fold>, Diagnostic> {
    let root = sdf::Path::abs_root();
    // The spec paths of the weaker sublayers: an element layer's own path may not be one, and
    // no element layer may be sublayered a second time below the stack.
    let mut below = BTreeSet::new();
    let mut weaker = BTreeSet::new();
    let mut pending: Vec<&str> = block.rest.iter().map(String::as_str).collect();
    while let Some(name) = pending.pop() {
        control.check()?;
        if weaker.insert(name)
            && let Some(data) = parsed.get(name)
        {
            below.extend(data.spec_paths());
            pending.extend(graph.get(name).into_iter().flatten().map(String::as_str));
        }
    }
    if block
        .members
        .iter()
        .any(|member| weaker.contains(member.as_str()))
    {
        return Ok(None);
    }
    let mut merged = sdf::Data::from_abstract(data).map_err(|_| corrupt())?;
    if block.kept.is_empty() {
        merged.erase_field(&root, "subLayers");
        merged.erase_field(&root, "subLayerOffsets");
    } else {
        merged.set_field(
            &root,
            "subLayers",
            sdf::Value::StringVec(block.kept.clone()),
        );
        if !block.kept_offsets.is_empty() {
            merged.set_field(
                &root,
                "subLayerOffsets",
                sdf::Value::LayerOffsetVec(block.kept_offsets.clone()),
            );
        }
    }
    let mut origins: BTreeMap<sdf::Path, Vec<String>> = BTreeMap::new();
    let mut child_names: BTreeMap<sdf::Path, ChildNames> = BTreeMap::new();
    for member in &block.members {
        control.check()?;
        let data = parsed.get(member).ok_or_else(corrupt)?;
        for path in data.spec_paths() {
            let kind = data.spec_type(&path).ok_or_else(corrupt)?;
            let fields: Vec<(String, sdf::Value)> = data
                .list_fields(&path)
                .ok_or_else(corrupt)?
                .into_iter()
                .map(|field| {
                    let value = data
                        .get_field(&path, &field)
                        .map_err(|_| corrupt())?
                        .into_owned();
                    Ok((field, value))
                })
                .collect::<Result<_, Diagnostic>>()?;
            // A shared spec contributes nothing but its place in the ancestor chain.
            let shared = fields.iter().all(|(field, value)| match field.as_str() {
                "primChildren" => matches!(value, sdf::Value::TokenVec(_)),
                "specifier" => *value == sdf::Value::Specifier(sdf::Specifier::Over),
                _ => false,
            });
            if path == root {
                if fields
                    .iter()
                    .any(|(field, _)| field != "primChildren" && !INERT.contains(&field.as_str()))
                {
                    return Ok(None);
                }
                if merged.spec(&root).is_none() {
                    merged.create_spec(root.clone(), sdf::SpecType::PseudoRoot);
                }
                unite(&merged, &mut child_names, &root, &fields)?;
                continue;
            }
            match merged.spec(&path).map(|spec| spec.ty) {
                None => {
                    if !shared && below.contains(&path) {
                        return Ok(None);
                    }
                    let spec = merged.create_spec(path.clone(), kind);
                    for (field, value) in fields {
                        let Some(value) = reanchored(&field, value, member, stack)? else {
                            return Ok(None);
                        };
                        spec.add(field, value);
                    }
                    origins.insert(path, vec![member.clone()]);
                }
                Some(existing) => {
                    if !shared || existing != kind {
                        return Ok(None);
                    }
                    unite(&merged, &mut child_names, &path, &fields)?;
                    origins
                        .entry(path)
                        .or_insert_with(|| vec![stack.to_owned()])
                        .push(member.clone());
                }
            }
        }
    }
    for (path, names) in child_names {
        merged.set_field(&path, "primChildren", sdf::Value::TokenVec(names.names));
    }
    let mut bytes = Vec::new();
    let written = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        TextWriter::write(&merged, &mut bytes)
    }));
    if !matches!(written, Ok(Ok(()))) {
        return Ok(None);
    }
    Ok(Some(Fold {
        stack: stack.to_owned(),
        bytes: Arc::from(bytes),
        origins,
    }))
}

/// Unites the child names of a weaker opinion at `path` into the list the folded stack authors.
fn unite(
    merged: &sdf::Data,
    child_names: &mut BTreeMap<sdf::Path, ChildNames>,
    path: &sdf::Path,
    fields: &[(String, sdf::Value)],
) -> Result<(), Diagnostic> {
    use std::collections::btree_map::Entry;
    let added = fields
        .iter()
        .find(|(field, _)| field == "primChildren")
        .map(|(_, value)| value);
    let Some(sdf::Value::TokenVec(added)) = added else {
        return Ok(());
    };
    let names = match child_names.entry(path.clone()) {
        Entry::Occupied(entry) => entry.into_mut(),
        Entry::Vacant(entry) => entry.insert(ChildNames::take(merged, path)?),
    };
    names.add(added);
    Ok(())
}

/// The `value` of `field` as the stack layer authors it in place of `member`: an external
/// reference is re-anchored from the member's folder to the stack layer's. `None` keeps the
/// stack unfolded.
fn reanchored(
    field: &str,
    value: sdf::Value,
    member: &str,
    stack: &str,
) -> Result<Option<sdf::Value>, Diagnostic> {
    if field != "references" {
        return Ok(Some(value));
    }
    let sdf::Value::ReferenceListOp(mut list) = value else {
        return Err(corrupt());
    };
    let folder = stack
        .rsplit_once('/')
        .map(|(folder, _)| format!("{folder}/"));
    let items = [
        &mut list.explicit_items,
        &mut list.added_items,
        &mut list.prepended_items,
        &mut list.appended_items,
        &mut list.deleted_items,
        &mut list.ordered_items,
    ];
    for reference in items.into_iter().flatten() {
        // An internal reference resolves where its layer says it does: merged, that is the
        // whole stack.
        if reference.asset_path.is_empty() {
            return Ok(None);
        }
        let target = preflight::anchored(&reference.asset_path, member)?;
        reference.asset_path = match folder.as_deref() {
            None => target,
            Some(prefix) => match target.strip_prefix(prefix) {
                Some(relative) if preflight::name(relative) => relative.to_owned(),
                _ => return Ok(None),
            },
        };
    }
    Ok(Some(sdf::Value::ReferenceListOp(list)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::Counters;
    use std::time::{Duration, Instant};

    const IDS: [&str; 3] = [
        "0199e7a0-0000-7000-8000-000000000001",
        "0199e7a0-0000-7000-8000-000000000002",
        "0199e7a0-0000-7000-8000-000000000003",
    ];
    const BODY: &str = "a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1";
    const STACK: &str = "derived.usda";
    const GEOMETRY: &str = "derived/geometry.usda";

    fn control() -> Control {
        Control {
            cancellation: Cancellation::default(),
            deadline: Instant::now() + Duration::from_secs(90),
        }
    }

    /// The identity as a prim name spells it: the 32 digits without hyphens.
    fn part(id: &str) -> String {
        format!("PRT_{}", id.replace('-', ""))
    }

    fn member(id: &str) -> String {
        crate::authored::element_layer(id).unwrap()
    }

    fn asset(name: &str, text: String) -> Asset {
        Asset {
            name: name.into(),
            digest: Sha256::digest(text.as_bytes()).unwrap(),
            bytes: text.into_bytes(),
        }
    }

    fn header(sublayers: &[String]) -> String {
        let list = sublayers
            .iter()
            .map(|name| format!("@{name}@"))
            .collect::<Vec<_>>()
            .join(", ");
        format!("#usda 1.0\n(metersPerUnit=0.001\nupAxis=\"Z\"\nsubLayers=[{list}])\n")
    }

    /// One element layer: the derived result of element `id` under the ancestor chain, with
    /// `parts` authored on the `Parts` over, `extra` beside the element and `root` in the
    /// layer metadata.
    fn element(id: &str, parts: &str, extra: &str, root: &str) -> String {
        format!(
            concat!(
                "#usda 1.0\n(metersPerUnit=0.001\nupAxis=\"Z\"\n{root})\n",
                "over \"World\"\n{{\n    over \"Steel\"\n    {{\n        over \"Parts\"\n        {{\n{parts}",
                "            over \"{part}\"\n            {{\n",
                "                def Mesh \"Geometry\" (\n                    instanceable = true\n",
                "                    references = @geometry.usda@</World/Definitions/Geometry/GEO_{BODY}>\n",
                "                )\n                {{\n                    custom token purpose = \"render\"\n",
                "                    custom double bim:volumeMm3 = 7.0\n                }}\n            }}\n{extra}",
                "        }}\n    }}\n}}\n"
            ),
            root = root,
            parts = parts,
            part = part(id),
            BODY = BODY,
            extra = extra,
        )
    }

    /// The geometry asset layer, with `extra` beside the definitions under `World`.
    fn geometry(extra: &str) -> String {
        format!(
            concat!(
                "#usda 1.0\n(metersPerUnit=0.001\nupAxis=\"Z\")\nover \"World\"\n{{\n",
                "    over \"Definitions\"\n    {{\n        def Scope \"Geometry\"\n        {{\n",
                "            def Mesh \"GEO_{BODY}\"\n            {{\n",
                "                int[] faceVertexCounts = [3]\n",
                "                int[] faceVertexIndices = [0, 1, 2]\n",
                "                point3f[] points = [(0, 0, 0), (1, 0, 0), (0, 1, 0)]\n",
                "            }}\n        }}\n    }}\n{extra}}}\n"
            ),
            BODY = BODY,
            extra = extra,
        )
    }

    /// An opinion on the `Geometry` of element 0: no layer but its own may author one.
    fn foreign_opinion(indent: &str) -> String {
        format!(
            "{indent}over \"{}\"\n{indent}{{\n{indent}    over \"Geometry\"\n{indent}    {{\n{indent}        custom double bim:massKg = 1.0\n{indent}    }}\n{indent}}}\n",
            part(IDS[0])
        )
    }

    /// A project of three members over a per-element derived stack (U15).
    struct Store {
        root: Vec<String>,
        stack_name: String,
        stack: String,
        sublayers: Vec<String>,
        elements: Vec<String>,
        geometry: String,
    }

    impl Store {
        fn new() -> Self {
            Self {
                root: vec!["authored.usda".to_owned(), STACK.to_owned()],
                stack_name: STACK.to_owned(),
                stack: String::new(),
                sublayers: vec![
                    member(IDS[0]),
                    member(IDS[1]),
                    member(IDS[2]),
                    GEOMETRY.to_owned(),
                ],
                elements: (0..3)
                    .map(|index| element(IDS[index], "", "", ""))
                    .collect(),
                geometry: geometry(""),
            }
        }

        fn assets(&self) -> Vec<Asset> {
            let mut authored = String::from(concat!(
                "#usda 1.0\n(metersPerUnit=0.001\nupAxis=\"Z\")\n",
                "def Xform \"World\"\n{\n    def Scope \"Steel\"\n    {\n        def Scope \"Parts\"\n        {\n",
            ));
            for id in IDS {
                authored.push_str(&format!(
                    concat!(
                        "            def Xform \"{part}\"\n            {{\n",
                        "                token bim:elementKind = \"beam\"\n",
                        "                string bim:id = \"{id}\"\n            }}\n"
                    ),
                    part = part(id),
                    id = id
                ));
            }
            authored.push_str("        }\n    }\n}\n");
            let mut assets = vec![
                asset("root.usda", header(&self.root)),
                asset("authored.usda", authored),
                asset(
                    &self.stack_name,
                    format!("{}{}", header(&self.sublayers), self.stack),
                ),
            ];
            assets.extend(
                self.elements
                    .iter()
                    .enumerate()
                    .map(|(index, text)| asset(&member(IDS[index]), text.clone())),
            );
            assets.push(asset(GEOMETRY, self.geometry.clone()));
            assets
        }
    }

    fn request(assets: &[Asset]) -> OpenRequest {
        let mut request = OpenRequest {
            identity: Identity {
                project: "0199e7a0-0000-7000-8000-000000000001".into(),
                workspace: "0199e7a0-0000-7000-8000-000000000002".into(),
                revision: Sha256::digest(b"fold base").unwrap(),
                generation: 1,
            },
            root: "root.usda".into(),
            assets: assets.to_vec(),
            owned_layers: assets.iter().map(|asset| asset.name.clone()).collect(),
            backend: BACKEND,
            profile: Profile::StaticLocal,
            budgets: Budgets::default(),
            manifest: Sha256::digest(b"fold").unwrap(),
        };
        request.manifest = request.manifest_digest().unwrap();
        request
    }

    /// The fold planned over the assets exactly as the backend loads them.
    fn plan(assets: &[Asset]) -> Fold {
        let owned = assets
            .iter()
            .map(|asset| (asset.name.clone(), asset))
            .collect();
        let mut parsed = BTreeMap::new();
        let mut graph = BTreeMap::new();
        let mut counters = Counters::default();
        for asset in assets {
            let (data, dependencies) = crate::backend::load_asset(
                &asset.name,
                asset,
                Budgets::default(),
                &control(),
                &mut counters,
                false,
            )
            .expect(&asset.name);
            graph.insert(asset.name.clone(), dependencies);
            parsed.insert(asset.name.clone(), data);
        }
        Fold::plan(&request(assets), &owned, &parsed, &graph, &control()).unwrap()
    }

    fn path(text: &str) -> sdf::Path {
        sdf::Path::new(text).unwrap()
    }

    fn prim<'a>(prims: &'a [Prim], path: &str) -> &'a Prim {
        prims.iter().find(|prim| prim.path == path).unwrap()
    }

    fn layers(prim: &Prim) -> Vec<&str> {
        prim.sources
            .iter()
            .map(|source| source.layer.as_str())
            .collect()
    }

    fn property<'a>(prim: &'a Prim, name: &str) -> &'a Option<Value> {
        prim.properties
            .iter()
            .find(|property| property.name == name)
            .map(|property| &property.value)
            .unwrap()
    }

    fn geometry_of(index: usize) -> String {
        format!("/World/Steel/Parts/{}/Geometry", part(IDS[index]))
    }

    #[test]
    fn the_fold_composes_the_stored_stack() {
        let assets = Store::new().assets();
        let folded = crate::backend::open(request(&assets), &control()).unwrap();
        let stored = crate::backend::unfolded(request(&assets), &control()).unwrap();
        assert_eq!(folded.prims, stored.prims);
        assert_eq!(folded.layers, stored.layers);
        let served = plan(&assets)
            .served(STACK)
            .expect("the stack is served folded");
        let text = String::from_utf8(served.to_vec()).unwrap();
        assert!(text.contains("subLayers = [@derived/geometry.usda@]"));
        assert!(
            text.contains("references = @derived/geometry.usda@</World/Definitions/Geometry/GEO_")
        );
        for id in IDS {
            assert!(!text.contains(&member(id)));
        }
    }

    #[test]
    fn a_folded_site_stands_for_the_layers_that_author_its_spec() {
        let assets = Store::new().assets();
        let fold = plan(&assets);
        assert_eq!(
            fold.authors(STACK, &path(&geometry_of(1))),
            Some([member(IDS[1])].as_slice())
        );
        assert_eq!(
            fold.authors(STACK, &path("/World/Steel/Parts")),
            Some([member(IDS[0]), member(IDS[1]), member(IDS[2])].as_slice())
        );
        let prims = crate::backend::open(request(&assets), &control())
            .unwrap()
            .prims;
        assert_eq!(
            layers(prim(&prims, &geometry_of(1))),
            vec![member(IDS[1]).as_str(), GEOMETRY]
        );
        assert_eq!(
            layers(prim(&prims, "/World/Steel/Parts")),
            vec![
                "authored.usda",
                member(IDS[0]).as_str(),
                member(IDS[1]).as_str(),
                member(IDS[2]).as_str()
            ]
        );
        let mesh = prim(&prims, &geometry_of(1));
        assert!(mesh.instanceable);
        assert_eq!(
            property(mesh, "purpose"),
            &Some(Value::Text("render".into()))
        );
        assert!(matches!(property(mesh, "points"), Some(Value::Array(_))));
    }

    #[test]
    fn the_fold_is_not_taken_where_it_would_compose_something_else() {
        let mut stores: Vec<(&str, Store)> = Vec::new();

        let mut store = Store::new();
        store.elements[1] = element(IDS[1], "", &foreign_opinion("            "), "");
        stores.push(("another element layer on an element path", store));

        let mut store = Store::new();
        store.geometry = geometry(&format!(
            "    over \"Steel\"\n    {{\n        over \"Parts\"\n        {{\n{}        }}\n    }}\n",
            foreign_opinion("            ")
        ));
        stores.push(("a weaker sublayer on an element path", store));

        let mut store = Store::new();
        store.stack = format!(
            "over \"World\"\n{{\n    over \"Steel\"\n    {{\n        over \"Parts\"\n        {{\n{}        }}\n    }}\n}}\n",
            foreign_opinion("            ")
        );
        stores.push(("the stack layer itself on an element path", store));

        let reference = format!("@geometry.usda@</World/Definitions/Geometry/GEO_{BODY}>");
        let mut store = Store::new();
        store.elements[1] = element(IDS[1], "", "", "").replace(&reference, "</World>");
        stores.push(("an internal reference", store));

        let mut store = Store::new();
        let leaf = format!("{}.usda", IDS[2].replace('-', ""));
        store.elements[1] = element(IDS[1], "", "", &format!("\n    subLayers=[@{leaf}@]"));
        stores.push(("an element layer with sublayers", store));

        let mut store = Store::new();
        store.elements[1] = element(
            IDS[1],
            "            custom string bim:note = \"weaker\"\n",
            "",
            "",
        );
        stores.push(("a weaker element layer's opinion on a shared path", store));

        let mut store = Store::new();
        store.sublayers = vec![
            GEOMETRY.to_owned(),
            member(IDS[0]),
            member(IDS[1]),
            member(IDS[2]),
        ];
        stores.push(("element layers behind another sublayer", store));

        let mut store = Store::new();
        store.sublayers.truncate(2);
        store.elements.truncate(1);
        stores.push(("a single element layer", store));

        for (what, store) in stores {
            let assets = store.assets();
            assert!(plan(&assets).served(STACK).is_none(), "{what}");
        }
    }

    #[test]
    fn the_strongest_element_layer_keeps_its_opinion_on_a_shared_path() {
        let mut store = Store::new();
        store.elements[0] = element(
            IDS[0],
            "            custom string bim:note = \"strongest\"\n",
            "",
            "",
        );
        let assets = store.assets();
        let folded = crate::backend::open(request(&assets), &control()).unwrap();
        let stored = crate::backend::unfolded(request(&assets), &control()).unwrap();
        assert_eq!(folded.prims, stored.prims);
        assert!(plan(&assets).served(STACK).is_some());
        let parts = prim(&folded.prims, "/World/Steel/Parts");
        assert_eq!(
            property(parts, "bim:note"),
            &Some(Value::Text("strongest".into()))
        );
        assert_eq!(layers(parts).len(), 4);
    }

    #[test]
    fn a_stack_layer_with_its_own_opinions_composes_the_stored_stack() {
        // The layout between the legacy one and U15: the stack layer keeps the `over`s of the
        // ancestor chain and the emptied `over` of the element whose mesh moved to its layer.
        let mut store = Store::new();
        store.stack = format!(
            concat!(
                "over \"World\"\n{{\n    over \"Steel\"\n    {{\n        over \"Parts\"\n        {{\n",
                "            over \"{part}\"\n            {{\n            }}\n        }}\n    }}\n}}\n"
            ),
            part = part(IDS[0])
        );
        let assets = store.assets();
        let folded = crate::backend::open(request(&assets), &control()).unwrap();
        let stored = crate::backend::unfolded(request(&assets), &control()).unwrap();
        assert_eq!(folded.prims, stored.prims);
        assert!(plan(&assets).served(STACK).is_some());
        // A layer's own opinion is the strongest in its stack, ahead of its sublayers.
        assert_eq!(
            layers(prim(&folded.prims, "/World/Steel/Parts")),
            vec![
                "authored.usda",
                STACK,
                member(IDS[0]).as_str(),
                member(IDS[1]).as_str(),
                member(IDS[2]).as_str()
            ]
        );
        assert_eq!(
            layers(prim(
                &folded.prims,
                &format!("/World/Steel/Parts/{}", part(IDS[0]))
            )),
            vec!["authored.usda", STACK, member(IDS[0]).as_str()]
        );
    }

    #[test]
    fn a_stack_in_a_folder_reanchors_the_references() {
        let mut store = Store::new();
        let leaf = |id: &str| format!("{}.usda", id.replace('-', ""));
        store.root = vec!["authored.usda".to_owned(), "derived/stack.usda".to_owned()];
        store.stack_name = "derived/stack.usda".to_owned();
        store.sublayers = vec![
            leaf(IDS[0]),
            leaf(IDS[1]),
            leaf(IDS[2]),
            "geometry.usda".to_owned(),
        ];
        let assets = store.assets();
        let folded = crate::backend::open(request(&assets), &control()).unwrap();
        let stored = crate::backend::unfolded(request(&assets), &control()).unwrap();
        assert_eq!(folded.prims, stored.prims);
        let fold = plan(&assets);
        assert!(fold.served("derived/stack.usda").is_some());
        assert_eq!(
            fold.authors("derived/stack.usda", &path(&geometry_of(1))),
            Some([member(IDS[1])].as_slice())
        );
    }
}

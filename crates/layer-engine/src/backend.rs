// SPDX-License-Identifier: MPL-2.0
// SPDX-FileCopyrightText: 2026 Apibim

use crate::{
    preflight::{self, charge},
    *,
};
use beamcraft_model::{digest::Sha256, error::ErrorCode};
use openusd::{
    ar,
    sdf::{self, AbstractData},
    usd,
};
use std::sync::PoisonError;
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    io,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::SystemTime,
};

#[derive(Clone)]
pub(crate) struct Candidate {
    pub identity: Identity,
    pub prims: Vec<Prim>,
    pub budgets: Budgets,
    pub meters_per_unit: f64,
    pub up_axis: String,
    pub metadata: BTreeMap<String, Value>,
    /// Every supplied layer and whether the host selected it as owned.
    pub layers: BTreeMap<String, bool>,
}

/// An entirely virtual byte resolver: no default resolver delegation, file or URL opens.
struct Resolver {
    assets: BTreeMap<String, Arc<[u8]>>,
    identity: String,
}
struct MemoryAsset(io::Cursor<Arc<[u8]>>);
impl io::Read for MemoryAsset {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        io::Read::read(&mut self.0, out)
    }
}
impl io::Seek for MemoryAsset {
    fn seek(&mut self, pos: io::SeekFrom) -> io::Result<u64> {
        io::Seek::seek(&mut self.0, pos)
    }
}
impl ar::Asset for MemoryAsset {
    fn size(&self) -> io::Result<u64> {
        Ok(self.0.get_ref().len() as u64)
    }
    fn into_buffer(self: Box<Self>) -> io::Result<ar::AssetBuffer> {
        Ok(self.0.into_inner().into())
    }
}
impl ar::Resolver for Resolver {
    fn create_identifier(&self, asset: &str, anchor: Option<&ar::ResolvedPath>) -> String {
        let parent = anchor.and_then(|p| p.to_str()).unwrap_or("");
        // Failing identifiers cannot collide with any allowed manifest name.
        preflight::anchored(asset, parent).unwrap_or_else(|_| "!denied".to_owned())
    }
    fn resolve(&self, asset: &str) -> Option<ar::ResolvedPath> {
        self.assets
            .contains_key(asset)
            .then(|| ar::ResolvedPath::new(asset))
    }
    fn resolve_for_new_asset(&self, _: &str) -> Option<ar::ResolvedPath> {
        None
    }
    fn open_asset(&self, resolved: &ar::ResolvedPath) -> io::Result<Box<dyn ar::Asset>> {
        let bytes = resolved
            .to_str()
            .and_then(|s| self.assets.get(s))
            .ok_or_else(|| io::Error::from(io::ErrorKind::PermissionDenied))?;
        Ok(Box::new(MemoryAsset(io::Cursor::new(bytes.clone()))))
    }
    fn get_modification_timestamp(&self, _: &str, _: &ar::ResolvedPath) -> Option<SystemTime> {
        None
    }
    fn identity(&self) -> String {
        self.identity.clone()
    }
}

/// Stack reserved for the upstream parser and composer. The text parser recurses once per escape
/// sequence in a string literal, so a long escaped string (a baked preview, a serialised blob)
/// needs far more than a default thread stack, in unoptimised builds above all. Reserving address
/// space costs nothing until it is used, and the string ceiling bounds the recursion.
const PARSER_STACK_BYTES: usize = 256 * 1024 * 1024;

/// Runs one parse-and-compose call on a short-lived thread with [`PARSER_STACK_BYTES`] of stack.
fn on_parser_stack<T: Send>(
    work: impl FnOnce() -> Result<T, Diagnostic> + Send,
) -> Result<T, Diagnostic> {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(PARSER_STACK_BYTES)
            .spawn_scoped(scope, work)
            .map_err(|_| {
                fail(
                    ErrorCode::BackendUnavailable,
                    "parser thread could not be started",
                )
            })?
            .join()
            .map_err(|_| {
                fail(
                    ErrorCode::BackendUnavailable,
                    "backend unwound while preparing read view",
                )
            })?
    })
}

/// The compositions of the process: the last one built is kept for the next open of the same
/// stage. A write reads the head, opens it again to author, composes the candidate and composes
/// the committed bytes once more, and the reply of a CLI command inspects the same head several
/// times; each of those opens parsed and composed every layer again for an identical result.
/// The composition is a function of the verified bytes, the layers by name, the owned layers,
/// the root, the backend pin and the budgets, so an open that agrees with the previous one on
/// all of them reuses its snapshot. The bytes are still verified against their digests on every
/// open, and only the last composition is kept.
static MEMO: Memo = Memo::new();

// scratch probe (bench branch only): per-open trace of delta engagement on stderr.
pub(crate) fn s1probe(what: &str) {
    eprintln!("S1PROBE {what}");
}

/// The bytes of one kept layer and the digest they verify against.
type KeptLayer = (ContentDigest, Arc<[u8]>);
/// The kept composition's layers by name.
type KeptLayers = Arc<BTreeMap<String, KeptLayer>>;

/// The kept composition and everything a delta open needs beside it: the root, and every
/// layer of it by name, with the digest its bytes verify against and the bytes themselves.
/// The backend pin needs no entry: an open under another pin refuses before the memo is
/// asked.
struct Kept {
    key: ContentDigest,
    root: String,
    candidate: Arc<Candidate>,
    layers: KeptLayers,
}

/// The last composition of a group of opens, and how many were built rather than reused, and
/// how many prims a delta open served from the kept composition.
pub(crate) struct Memo {
    last: Mutex<Option<Kept>>,
    built: AtomicUsize,
    reused_prims: AtomicUsize,
}

impl Memo {
    pub(crate) const fn new() -> Self {
        Self {
            last: Mutex::new(None),
            built: AtomicUsize::new(0),
            reused_prims: AtomicUsize::new(0),
        }
    }

    /// The composition remembered for `key`, under the identity of the request that asks now.
    fn reused(&self, key: &ContentDigest, identity: &Identity) -> Option<Candidate> {
        let kept = {
            let last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
            last.as_ref()
                .filter(|kept| kept.key == *key)
                .map(|kept| Arc::clone(&kept.candidate))
        };
        if kept.is_some() {
            let key_text = key.to_string();
            s1probe(&format!("R full-reuse hit key={}", &key_text[..16]));
        }
        kept.map(|candidate| Candidate {
            identity: identity.clone(),
            ..candidate.as_ref().clone()
        })
    }

    fn remember(&self, key: ContentDigest, candidate: &Candidate, root: &str, assets: Vec<Asset>) {
        self.built.fetch_add(1, Ordering::Relaxed);
        let key_text = key.to_string();
        s1probe(&format!(
            "K remember key={} assets={}",
            &key_text[..16],
            assets.len()
        ));
        let layers = assets
            .into_iter()
            .map(|asset| {
                (
                    asset.name,
                    (asset.digest, Arc::from(asset.bytes.into_boxed_slice())),
                )
            })
            .collect();
        *self.last.lock().unwrap_or_else(PoisonError::into_inner) = Some(Kept {
            key,
            root: root.to_owned(),
            candidate: Arc::new(candidate.clone()),
            layers: Arc::new(layers),
        });
    }

    /// The delta an open that missed its key may reuse, and `None` for a full open. Any doubt
    /// is a full open: the delta must never compose something a full open would not.
    ///
    /// Admissible when the root and the budgets equal the kept one (the pin cannot differ, an
    /// open under another pin refuses earlier), the owned status of shared layers is
    /// unchanged, every kept layer is present with the same digest (unchanged), with a
    /// different one (changed) or absent (removed), the other request layers are added, and
    /// changed, added and removed layers are project layers, never displayed or foreign
    /// sources. The old bytes of changed and removed layers parse here, once, for the
    /// semantic diff; a refusal is a full open. An unchanged displayed layer whose arc starts
    /// or stops naming an added or removed layer is a full open too: no delta condition
    /// tracks such a remapping.
    fn delta(
        &self,
        request: &OpenRequest,
        assets: &BTreeMap<String, &Asset>,
        parsed: &BTreeMap<String, Box<dyn AbstractData>>,
        graph: &BTreeMap<String, Vec<String>>,
        b: Budgets,
        control: &Control,
    ) -> Option<Delta> {
        let kept = {
            let last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
            last.as_ref().map(|kept| Kept {
                key: kept.key,
                root: kept.root.clone(),
                candidate: Arc::clone(&kept.candidate),
                layers: Arc::clone(&kept.layers),
            })
        };
        let kept = match kept {
            Some(kept) => kept,
            None => {
                s1probe("D drop P0 no kept composition");
                return None;
            }
        };
        if kept.root != request.root || !budgets_equal(&request.budgets, &kept.candidate.budgets) {
            if kept.root != request.root {
                s1probe("D drop P1 root mismatch");
            } else {
                let l = &request.budgets;
                let r = &kept.candidate.budgets;
                let mut diff = String::new();
                if l.layer_bytes != r.layer_bytes {
                    diff.push_str(" layer_bytes");
                }
                if l.total_bytes != r.total_bytes {
                    diff.push_str(" total_bytes");
                }
                if l.layers != r.layers {
                    diff.push_str(" layers");
                }
                if l.depth != r.depth {
                    diff.push_str(" depth");
                }
                if l.prims != r.prims {
                    diff.push_str(" prims");
                }
                if l.values != r.values {
                    diff.push_str(" values");
                }
                if l.array_items != r.array_items {
                    diff.push_str(" array_items");
                }
                if l.text_bytes != r.text_bytes {
                    diff.push_str(" text_bytes");
                }
                if l.decoded_bytes != r.decoded_bytes {
                    diff.push_str(" decoded_bytes");
                }
                if l.snapshot_bytes != r.snapshot_bytes {
                    diff.push_str(" snapshot_bytes");
                }
                if l.page_items != r.page_items {
                    diff.push_str(" page_items");
                }
                s1probe(&format!("D drop P1 budgets differ:{diff}"));
            }
            return None;
        }
        let mut unchanged = Vec::new();
        let mut changed: Vec<(&str, ContentDigest, &Arc<[u8]>)> = Vec::new();
        let mut removed: Vec<(&str, ContentDigest, &Arc<[u8]>)> = Vec::new();
        for (name, (digest, bytes)) in kept.layers.iter() {
            let kept_owned = kept.candidate.layers.get(name).copied().unwrap_or_default();
            match assets.get(name) {
                Some(asset) if asset.digest == *digest => {
                    if request.owned_layers.contains(name) != kept_owned {
                        s1probe(&format!(
                            "D drop P2 owned-status changed on unchanged layer {name}"
                        ));
                        return None;
                    }
                    unchanged.push(name.as_str());
                }
                Some(_) => {
                    // A shared layer keeps its owned status, so it is displayed here exactly
                    // when it was in the kept composition.
                    if request.owned_layers.contains(name) != kept_owned
                        || displayed(name, &request.owned_layers)
                    {
                        s1probe(&format!("D drop P3 changed layer {name} owned/displayed"));
                        return None;
                    }
                    changed.push((name.as_str(), *digest, bytes));
                }
                None => {
                    if displayed(name, &request.owned_layers) || (!kept_owned && is_external(name))
                    {
                        s1probe(&format!("D drop P4 removed layer {name} displayed/external"));
                        return None;
                    }
                    removed.push((name.as_str(), *digest, bytes));
                }
            }
        }
        let added: Vec<&str> = assets
            .keys()
            .map(String::as_str)
            .filter(|name| !kept.layers.contains_key(*name))
            .collect();
        let added_set: BTreeSet<&str> = added.iter().copied().collect();
        let removed_set: BTreeSet<&str> = removed.iter().map(|(name, _, _)| *name).collect();
        for name in &added {
            if displayed(name, &request.owned_layers) {
                s1probe(&format!("D drop P5 added layer {name} displayed"));
                return None;
            }
        }
        let absent: BTreeSet<&str> = added_set.union(&removed_set).copied().collect();
        for name in &unchanged {
            if displayed(name, &request.owned_layers)
                && graph
                    .get(*name)
                    .into_iter()
                    .flatten()
                    .any(|dependency| absent.contains(dependency.as_str()))
            {
                let dependency = graph
                    .get(*name)
                    .into_iter()
                    .flatten()
                    .find(|dependency| absent.contains(dependency.as_str()));
                s1probe(&format!(
                    "D drop P6 unchanged displayed layer {name} names absent {:?}",
                    dependency
                ));
                return None;
            }
        }
        let mut per_layer: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        let mut added_sites = BTreeSet::new();
        let mut added_deep = BTreeSet::new();
        let mut removed_deep = BTreeSet::new();
        let mut removed_sites = BTreeSet::new();
        for name in &added {
            control.check().ok()?;
            let data = parsed.get(*name)?;
            for path in data.spec_paths() {
                mark_spec(&path, data.as_ref(), &mut added_sites, &mut added_deep);
            }
        }
        for (name, digest, bytes) in changed.iter().chain(removed.iter()) {
            control.check().ok()?;
            let old = load_asset(
                name,
                &Asset {
                    name: (*name).to_owned(),
                    digest: *digest,
                    bytes: (*bytes).to_vec(),
                },
                b,
                control,
                &mut Counters::default(),
                false,
            )
            .map_err(|error| {
                s1probe(&format!("D drop P9 old bytes of {name} refuse"));
                error
            })
            .ok()?;
            let new = parsed.get(*name);
            let mut changes = match new {
                Some(new) => {
                    semantic_changes(old.0.as_ref(), new.as_ref(), &added_set, &removed_set)
                }
                None => {
                    // A removed layer's inert-shared prim specs drop sites only; their
                    // other specs change what their prims compose. The layer's own
                    // pseudo-root metadata composes nothing for any prim.
                    let root = sdf::Path::abs_root();
                    let mut relevant = BTreeSet::new();
                    for path in old.0.spec_paths() {
                        if path == root
                            || (old.0.spec_type(&path) == Some(sdf::SpecType::Prim)
                                && is_inert_shared(old.0.as_ref(), &path))
                        {
                            continue;
                        }
                        relevant.insert(path.to_string());
                    }
                    relevant
                }
            };
            // A property or relationship-target spec authors on its prim.
            let prim_paths: Vec<String> = changes
                .iter()
                .map(|path| prim_of_spec(path).to_owned())
                .collect();
            changes.extend(prim_paths);
            per_layer.insert((*name).to_owned(), changes);
            if new.is_none() {
                // A removed layer's inert-shared specs (child names and an `over`) drop a
                // contributing site of the prim at their own path and change nothing else;
                // only their non-inert specs reach the provenance check.
                for path in old.0.spec_paths() {
                    removed_sites.insert(path.to_string());
                    if old.0.spec_type(&path) != Some(sdf::SpecType::Prim) {
                        let text = path.to_string();
                        removed_sites.insert(prim_of_spec(&text).to_owned());
                    } else if !is_inert_shared(old.0.as_ref(), &path) {
                        removed_deep.insert(path.to_string());
                    }
                }
            }
        }
        let mut sites = added_sites;
        sites.extend(removed_sites);
        let mut deep = added_deep;
        deep.extend(removed_deep);
        for (name, changes) in &per_layer {
            if !removed_set.contains(name.as_str()) {
                deep.extend(changes.iter().cloned());
            }
        }
        s1probe(&format!(
            "D ok unchanged={} changed={} added={} removed={} sites={} deep={}",
            unchanged.len(),
            changed.len(),
            added.len(),
            removed.len(),
            sites.len(),
            deep.len()
        ));
        Some(Delta {
            kept: Arc::clone(&kept.candidate),
            sites,
            deep,
            per_layer,
            walked: RefCell::new(BTreeMap::new()),
        })
    }
}

/// What a delta open reuses: the kept composition, the prim paths an added or removed layer
/// authors on, the paths whose change pulls their subtree in, and the changed paths of every
/// changed or removed layer for the provenance check.
struct Delta {
    kept: Arc<Candidate>,
    /// A prim at such a path gains or loses a contributing site of an added or removed layer.
    sites: BTreeSet<String>,
    /// A change on such a path or an ancestor recomputes the prim and its subtree: the
    /// semantic changes of changed layers, and an added or removed prim spec that carries
    /// more than child names and an `over` specifier.
    deep: BTreeSet<String>,
    /// Per changed or removed layer: the paths its change touches, checked against the paths
    /// of the provenance sites that name the layer.
    per_layer: BTreeMap<String, BTreeSet<String>>,
    /// Whether a walked node pulls a recompute through its own provenance (the `deep` and
    /// provenance judgements are the same for every prim that walks the node, and sibling
    /// walks share the whole ancestor chain), so each node is judged once per delta.
    walked: RefCell<BTreeMap<String, bool>>,
}

impl Delta {
    /// Whether the stored prim at `path` can differ: it or an ancestor gains or loses a site
    /// of an added or removed layer, a change touches its path or an ancestor, or one of its
    /// or an ancestor's sources lies on or under a change of its own layer.
    fn affected(&self, path: &str) -> bool {
        // A site marks only the prim at its own path: an ancestor gaining or losing a site
        // changes nothing for the prim under it.
        if self.sites.contains(path) {
            return true;
        }
        let mut cur = path;
        loop {
            if self.walked_affected(cur) {
                return true;
            }
            let parent = parent_of(cur);
            if parent == cur {
                break;
            }
            cur = parent;
        }
        false
    }

    /// Whether a change on `node` or a change of the provenance of the kept prim at `node`
    /// recomputes a prim at or under it. The same for every prim that walks the node.
    fn walked_affected(&self, node: &str) -> bool {
        if let Some(hit) = self.walked.borrow().get(node) {
            return *hit;
        }
        let verdict = self.deep.contains(node) || self.provenance(node);
        self.walked
            .borrow_mut()
            .insert(node.to_owned(), verdict);
        verdict
    }

    /// Whether one of the kept prim's sources at `node` lies on or under a change of its own
    /// layer. The kept prims are sorted by path, so the prim is found by binary search.
    fn provenance(&self, node: &str) -> bool {
        let Ok(position) = self
            .kept
            .prims
            .binary_search_by(|prim| prim.path.as_str().cmp(node))
        else {
            return false;
        };
        for source in &self.kept.prims[position].sources {
            if let Some(changes) = self.per_layer.get(source.layer.as_str()) {
                let mut site: &str = &source.path;
                loop {
                    if changes.contains(site) {
                        return true;
                    }
                    let parent = parent_of(site);
                    if parent == site {
                        break;
                    }
                    site = parent;
                }
            }
        }
        false
    }
}

/// The parent of a prim path; the pseudo-root maps to itself, so a walk stops there.
fn parent_of(path: &str) -> &str {
    match path.rsplit_once('/') {
        Some((parent, _)) if !parent.is_empty() => parent,
        _ => "/",
    }
}

/// The prim a spec path authors on: a property or relationship-target spec authors on its
/// prim, a prim path authors on itself.
fn prim_of_spec(path: &str) -> &str {
    let stripped = match path.rsplit_once('[') {
        Some((prim, _)) => prim,
        None => path,
    };
    match stripped.rsplit_once('.') {
        Some((prim, _)) => prim,
        None => stripped,
    }
}

/// Marks one authored spec of an added or removed layer: the prim at the path, and for a
/// property or target spec the prim it authors on, gains or loses a contributing site; a
/// prim spec that carries more than child names and an `over` specifier pulls its whole
/// subtree in.
fn mark_spec(
    path: &sdf::Path,
    data: &dyn AbstractData,
    sites: &mut BTreeSet<String>,
    deep: &mut BTreeSet<String>,
) {
    sites.insert(path.to_string());
    if data.spec_type(path) != Some(sdf::SpecType::Prim) {
        let text = path.to_string();
        sites.insert(prim_of_spec(&text).to_owned());
        return;
    }
    if !is_inert_shared(data, path) {
        deep.insert(path.to_string());
    }
}

/// Whether a prim spec authors nothing but its child names and an `over` specifier — the
/// shape of a shared ancestor chain, where an added or removed layer changes nothing beside
/// the site list of the prim itself.
fn is_inert_shared(data: &dyn AbstractData, path: &sdf::Path) -> bool {
    for field in data.list_fields(path).unwrap_or_default() {
        match field.as_str() {
            "primChildren" => {
                if !matches!(
                    data.try_field(path, "primChildren")
                        .ok()
                        .flatten()
                        .as_deref(),
                    Some(sdf::Value::TokenVec(_))
                ) {
                    return false;
                }
            }
            "specifier" => {
                if !matches!(
                    data.try_field(path, "specifier").ok().flatten().as_deref(),
                    Some(sdf::Value::Specifier(sdf::Specifier::Over))
                ) {
                    return false;
                }
            }
            _ => return false,
        }
    }
    true
}

/// The paths a changed layer's semantic changes touch: a spec whose type or any field except
/// `primChildren` differs. A `subLayers` list that only gains added layers or loses removed
/// ones, with the common layers in their order, moves strength through those layers' own
/// specs alone, which the delta tracks by their specs — such a change does not make the
/// pseudo-root a blanket change.
fn semantic_changes(
    old: &dyn AbstractData,
    new: &dyn AbstractData,
    added: &BTreeSet<&str>,
    removed: &BTreeSet<&str>,
) -> BTreeSet<String> {
    let old_paths: BTreeSet<sdf::Path> = old.spec_paths().into_iter().collect();
    let new_paths: BTreeSet<sdf::Path> = new.spec_paths().into_iter().collect();
    let mut changed = BTreeSet::new();
    for path in old_paths.union(&new_paths) {
        if old.spec_type(path) != new.spec_type(path)
            || fields_differ(old, path, new, added, removed)
        {
            changed.insert(path.to_string());
        }
    }
    changed
}

/// Whether any field of the spec at `path` but `primChildren` differs between the old and
/// the new bytes of one layer.
fn fields_differ(
    old: &dyn AbstractData,
    path: &sdf::Path,
    new: &dyn AbstractData,
    added: &BTreeSet<&str>,
    removed: &BTreeSet<&str>,
) -> bool {
    let old_fields = old.list_fields(path).unwrap_or_default();
    let new_fields = new.list_fields(path).unwrap_or_default();
    let mut fields: BTreeSet<&str> = old_fields.iter().map(String::as_str).collect();
    fields.extend(new_fields.iter().map(String::as_str));
    let root = sdf::Path::abs_root();
    let sublayer_pair = *path == root;
    for field in fields {
        // Child names are not part of what the prim itself composes.
        if field == "primChildren" {
            continue;
        }
        let left = old.try_field(path, field).ok().flatten();
        let right = new.try_field(path, field).ok().flatten();
        let same = match (&left, &right) {
            (Some(left), Some(right)) => left == right,
            _ => false,
        };
        if same {
            continue;
        }
        // The pseudo-root's sublayer list and the identity offsets the parser
        // materializes beside it change together with the layer set; one check covers
        // both fields.
        let tracked = sublayer_pair
            && matches!(field, "subLayers" | "subLayerOffsets")
            && sublayer_change_is_tracked(
                old.try_field(path, "subLayers").ok().flatten().as_deref(),
                new.try_field(path, "subLayers").ok().flatten().as_deref(),
                old.try_field(path, "subLayerOffsets")
                    .ok()
                    .flatten()
                    .as_deref(),
                new.try_field(path, "subLayerOffsets")
                    .ok()
                    .flatten()
                    .as_deref(),
                added,
                removed,
            );
        if tracked {
            continue;
        }
        return true;
    }
    false
}

/// Whether a `subLayers` difference — with the identity offsets the parser materializes
/// beside it — only adds `added` layers and drops `removed` ones, with the common layers
/// in their order. Strength between the common layers is untouched then, and what the
/// added or removed layers contribute is found by their own specs.
fn sublayer_change_is_tracked(
    old: Option<&sdf::Value>,
    new: Option<&sdf::Value>,
    old_offsets: Option<&sdf::Value>,
    new_offsets: Option<&sdf::Value>,
    added: &BTreeSet<&str>,
    removed: &BTreeSet<&str>,
) -> bool {
    let (Some(sdf::Value::StringVec(old)), Some(sdf::Value::StringVec(new))) = (old, new) else {
        return false;
    };
    let old_names: Vec<&str> = old.iter().map(String::as_str).collect();
    let new_names: Vec<&str> = new.iter().map(String::as_str).collect();
    let identity_offsets = |offsets: Option<&sdf::Value>, names: usize| -> bool {
        match offsets {
            None => true,
            Some(sdf::Value::LayerOffsetVec(list)) => {
                list.len() == names
                    && list
                        .iter()
                        .all(|offset| *offset == sdf::LayerOffset::IDENTITY)
            }
            Some(_) => false,
        }
    };
    if !identity_offsets(old_offsets, old_names.len())
        || !identity_offsets(new_offsets, new_names.len())
    {
        return false;
    }
    if old_names
        .iter()
        .any(|name| !new_names.contains(name) && !removed.contains(name))
    {
        return false;
    }
    if new_names
        .iter()
        .any(|name| !old_names.contains(name) && !added.contains(name))
    {
        return false;
    }
    let common_old: Vec<&str> = old_names
        .iter()
        .copied()
        .filter(|name| new_names.contains(name))
        .collect();
    let common_new: Vec<&str> = new_names
        .iter()
        .copied()
        .filter(|name| old_names.contains(name))
        .collect();
    common_old == common_new
}

/// The same ceilings, field by field: the budgets refuse, and the delta reuses nothing under
/// different ones.
fn budgets_equal(left: &Budgets, right: &Budgets) -> bool {
    left.layer_bytes == right.layer_bytes
        && left.total_bytes == right.total_bytes
        && left.layers == right.layers
        && left.depth == right.depth
        && left.prims == right.prims
        && left.values == right.values
        && left.array_items == right.array_items
        && left.text_bytes == right.text_bytes
        && left.decoded_bytes == right.decoded_bytes
        && left.snapshot_bytes == right.snapshot_bytes
        && left.page_items == right.page_items
}

/// The charges composing the prim would have made, over the cloned prim: the sources, the
/// relationships and their targets, the attributes and their values, the display name, the
/// kind and the path.
fn charge_cloned(
    prim: &Prim,
    output_bytes: &mut usize,
    output_values: &mut usize,
    b: Budgets,
) -> Result<(), Diagnostic> {
    for source in &prim.sources {
        charge(
            output_bytes,
            source
                .layer
                .len()
                .saturating_add(source.path.len())
                .saturating_add(128),
            b.snapshot_bytes,
        )?;
    }
    for relationship in &prim.relationships {
        charge(output_values, 1, b.values)?;
        charge(
            output_bytes,
            relationship.name.len().saturating_add(128),
            b.snapshot_bytes,
        )?;
        for target in &relationship.targets {
            charge(
                output_bytes,
                target.len().saturating_add(32),
                b.snapshot_bytes,
            )?;
        }
    }
    for property in &prim.properties {
        charge(output_values, 1, b.values)?;
        if let Some(value) = &property.value {
            value_size(value, output_bytes, b.snapshot_bytes)?;
        }
        charge(
            output_bytes,
            property
                .name
                .len()
                .saturating_add(property.type_name.len())
                .saturating_add(property.interpolation.as_ref().map_or(0, String::len))
                .saturating_add(128),
            b.snapshot_bytes,
        )?;
    }
    if let Some(name) = &prim.display_name {
        charge(
            output_bytes,
            name.len().saturating_add(32),
            b.snapshot_bytes,
        )?;
    }
    if let Some(kind) = &prim.kind {
        charge(
            output_bytes,
            kind.len().saturating_add(32),
            b.snapshot_bytes,
        )?;
    }
    charge(
        output_bytes,
        prim.path.len().saturating_add(256),
        b.snapshot_bytes,
    )
}

/// What a composition depends on besides the bytes (whose digests this commits to): the layers
/// by name (a stage is composed from them by name, whatever order the request lists them in: the
/// candidate of an edit appends its new element file after the geometry asset, the manifest of
/// the committed revision lists it in its place), which are owned, the root, the backend pin
/// and every budget, the page size included: the open hands the request's budgets back, and
/// the pages are read by them.
fn composition_key(request: &OpenRequest) -> Result<ContentDigest, Diagnostic> {
    let mut h = Sha256::new();
    let mut add = |bytes: &[u8]| -> Result<(), Diagnostic> {
        h.update(&(bytes.len() as u64).to_le_bytes())
            .map_err(|_| limit())?;
        h.update(bytes).map_err(|_| limit())
    };
    let b = request.budgets;
    add(b"BeamCraft/U01/composition/v1")?;
    add(request.root.as_bytes())?;
    add(request.backend.version.as_bytes())?;
    add(request.backend.archive.as_bytes())?;
    add(request.backend.features.as_bytes())?;
    add(request.backend.schema.as_bytes())?;
    let mut assets: Vec<&Asset> = request.assets.iter().collect();
    assets.sort_by(|a, other| a.name.cmp(&other.name));
    add(&(assets.len() as u64).to_le_bytes())?;
    for asset in assets {
        add(asset.name.as_bytes())?;
        add(asset.digest.as_bytes())?;
        add(&(asset.bytes.len() as u64).to_le_bytes())?;
    }
    add(&(request.owned_layers.len() as u64).to_le_bytes())?;
    for name in &request.owned_layers {
        add(name.as_bytes())?;
    }
    for budget in [
        b.layer_bytes,
        b.total_bytes,
        b.layers,
        b.depth,
        b.prims,
        b.values,
        b.array_items,
        b.text_bytes,
        b.decoded_bytes,
        b.snapshot_bytes,
        b.page_items,
    ] {
        add(&budget.to_le_bytes())?;
    }
    Ok(h.finalize())
}

pub(crate) fn open(request: OpenRequest, control: &Control) -> Result<Candidate, Diagnostic> {
    on_parser_stack(|| open_on_stack(request, control, true, &MEMO))
}

/// [`open`] with the per-element derived stack composed as it is stored: what a test compares
/// the folded read with. Over a private [`Memo`], so that it composes.
#[cfg(test)]
pub(crate) fn unfolded(request: OpenRequest, control: &Control) -> Result<Candidate, Diagnostic> {
    on_parser_stack(|| open_on_stack(request, control, false, &Memo::new()))
}

/// [`open`] over a private [`Memo`]: the seam the reuse is tested through.
#[cfg(test)]
pub(crate) fn open_into(
    request: OpenRequest,
    control: &Control,
    memo: &Memo,
) -> Result<Candidate, Diagnostic> {
    on_parser_stack(|| open_on_stack(request, control, true, memo))
}

fn open_on_stack(
    request: OpenRequest,
    control: &Control,
    fold: bool,
    memo: &Memo,
) -> Result<Candidate, Diagnostic> {
    let b = request.budgets;
    b.validate()?;
    if request.backend != BACKEND {
        return Err(fail(
            ErrorCode::UnsupportedVersion,
            "backend pin or snapshot schema mismatch",
        ));
    }
    if !uuid7(&request.identity.project) || !uuid7(&request.identity.workspace) {
        return Err(fail(
            ErrorCode::InvalidId,
            "invalid project or workspace identity",
        ));
    }
    if request.manifest_digest()? != request.manifest {
        return Err(corrupt());
    }
    let mut assets = BTreeMap::new();
    let mut bytes_total = 0usize;
    for asset in &request.assets {
        control.check()?;
        if !preflight::name(&asset.name) {
            return Err(fail(
                ErrorCode::PermissionDenied,
                "asset identifier is not contained",
            ));
        }
        if asset.bytes.len() > b.layer_bytes {
            return Err(limit());
        }
        charge(&mut bytes_total, asset.bytes.len(), b.total_bytes)?;
        if Sha256::digest(&asset.bytes).map_err(|_| limit())? != asset.digest {
            return Err(corrupt());
        }
        if assets.insert(asset.name.clone(), asset).is_some() {
            return Err(corrupt());
        }
    }
    // Verify ALL integrity and ownership declarations before the first parser call.
    if !assets.contains_key(&request.root)
        || request.owned_layers.iter().any(|s| !assets.contains_key(s))
    {
        return Err(corrupt());
    }
    // The bytes are verified: a stage composed from the same ones is this one.
    let key = composition_key(&request)?;
    {
        let key_text = key.to_string();
        s1probe(&format!(
            "OPEN key={} assets={} owned={} gen={}",
            &key_text[..16],
            request.assets.len(),
            request.owned_layers.len(),
            request.identity.generation
        ));
    }
    if let Some(candidate) = memo.reused(&key, &request.identity) {
        control.check()?;
        return Ok(candidate);
    }
    let mut parsed = BTreeMap::new();
    let parse_started = std::time::Instant::now();
    let mut graph = BTreeMap::new();
    let mut counters = Counters::default();
    for (name, asset) in &assets {
        let foreign = displayed(name, &request.owned_layers);
        let (data, mut dependencies) = load_asset(name, asset, b, control, &mut counters, foreign)?;
        if foreign {
            // An arc to a layer that was not supplied is inert: nothing is ever resolved.
            dependencies.retain(|dependency| assets.contains_key(dependency));
        }
        graph.insert((*name).clone(), dependencies);
        parsed.insert((*name).clone(), data);
    }
    let mut work = 0usize;
    for name in graph.keys() {
        walk(name, &graph, &mut BTreeSet::new(), b, &mut work, control)?;
    }
    let root = parsed.get(&request.root).ok_or_else(corrupt)?;
    let root_path = sdf::Path::abs_root();
    let meters_per_unit = match root
        .get_field(&root_path, "metersPerUnit")
        .map_err(|_| corrupt())?
        .as_ref()
    {
        sdf::Value::Double(n) => *n,
        _ => return Err(corrupt()),
    };
    let up_axis = match root
        .get_field(&root_path, "upAxis")
        .map_err(|_| corrupt())?
        .as_ref()
    {
        sdf::Value::Token(s) => s.to_string(),
        _ => return Err(corrupt()),
    };
    if meters_per_unit != 0.001 || up_axis != "Z" {
        return Err(fail(
            ErrorCode::InvalidArgument,
            "stage units must be millimetres and Z up",
        ));
    }
    let mut metadata = BTreeMap::new();
    let mut metadata_bytes = 0usize;
    for key in root.list_fields(&root_path).ok_or_else(corrupt)? {
        if matches!(
            key.as_str(),
            "primChildren" | "subLayers" | "subLayerOffsets"
        ) {
            continue;
        }
        let value = typed(
            root.get_field(&root_path, &key)
                .map_err(|_| corrupt())?
                .as_ref(),
            b,
        )?;
        charge(
            &mut metadata_bytes,
            key.len().saturating_add(64),
            b.snapshot_bytes,
        )?;
        value_size(&value, &mut metadata_bytes, b.snapshot_bytes)?;
        metadata.insert(key, value);
    }
    // The per-element derived stack is composed folded (U15): the same opinions, a layer stack
    // the composer answers in constant time.
    let fold_started = std::time::Instant::now();
    let fold = if fold {
        crate::sublayer_fold::Fold::plan(&request, &assets, &parsed, &graph, control)?
    } else {
        crate::sublayer_fold::Fold::default()
    };
    s1probe(&format!("PHASE fold_ms={}", fold_started.elapsed().as_millis()));
    let stage_started = std::time::Instant::now();
    control.check()?;
    let resolver = Resolver {
        identity: request.manifest.to_string(),
        assets: assets
            .iter()
            .map(|(n, a)| {
                (
                    n.clone(),
                    fold.served(n)
                        .unwrap_or_else(|| Arc::from(a.bytes.as_slice())),
                )
            })
            .collect(),
    };
    let stage = usd::Stage::builder()
        .resolver(resolver)
        .open(&request.root)
        .map_err(|_| {
            fail(
                ErrorCode::BackendUnavailable,
                "backend could not compose read view",
            )
        })?;
    let mut paths = Vec::new();
    s1probe(&format!(
        "PHASE stage_ms={}",
        stage_started.elapsed().as_millis()
    ));
    let traverse_started = std::time::Instant::now();
    let mut excess = false;
    stage
        .traverse(usd::PrimPredicate::ALL, |p| {
            if paths.len() < b.prims {
                paths.push(p.to_string());
            } else {
                excess = true;
            }
        })
        .map_err(|_| corrupt())?;
    if excess {
        return Err(limit());
    }
    if stage
        .composition_errors()
        .iter()
        .any(|error| !tolerated_composition_error(error, &request.owned_layers))
    {
        return Err(fail(
            ErrorCode::DependencyUnavailable,
            "composition dependency is unavailable",
        ));
    }
    // The delta is computed after the stage composes: a refusal above is a full open that
    // never reached the prim loop.
    s1probe(&format!(
        "PHASE traverse_ms={}",
        traverse_started.elapsed().as_millis()
    ));
    s1probe(&format!("PHASE parse_ms={}", parse_started.elapsed().as_millis()));
    let delta_started = std::time::Instant::now();
    let delta = memo.delta(&request, &assets, &parsed, &graph, b, control);
    s1probe(&format!(
        "PHASE delta_ms={} engaged={}",
        delta_started.elapsed().as_millis(),
        delta.is_some()
    ));
    let loop_started = std::time::Instant::now();
    paths.sort();
    let mut prims = Vec::new();
    let mut output_bytes = metadata_bytes;
    let mut output_values = 0usize;
    let mut stored_pos = 0usize;
    let mut reused = 0usize;
    for path in paths {
        control.check()?;
        if let Some(delta) = &delta
            && let Some(prim) = clone_unaffected(
                delta,
                &mut stored_pos,
                &path,
                &request,
                &assets,
                &mut output_bytes,
                &mut output_values,
            )
        {
            reused += 1;
            prims.push(prim);
            continue;
        }
        let prim = stage.prim(path.as_str()).map_err(|_| corrupt())?;
        let mut sources = Vec::new();
        for site in prim.prim_stack().map_err(|_| corrupt())? {
            let source_path = site.path.to_string();
            // A site of the folded stack stands for every element layer that authors the spec.
            let layers = fold
                .authors(&site.layer, &site.path)
                .unwrap_or(std::slice::from_ref(&site.layer));
            for layer in layers {
                let asset = assets.get(layer).ok_or_else(|| {
                    fail(
                        ErrorCode::DependencyUnavailable,
                        "unverified composition provenance",
                    )
                })?;
                charge(
                    &mut output_bytes,
                    layer
                        .len()
                        .saturating_add(source_path.len())
                        .saturating_add(128),
                    b.snapshot_bytes,
                )?;
                sources.push(Provenance {
                    layer: layer.clone(),
                    path: source_path.clone(),
                    digest: asset.digest,
                    owned: request.owned_layers.contains(layer),
                });
            }
        }
        if sources.is_empty() {
            return Err(fail(
                ErrorCode::DependencyUnavailable,
                "missing composition provenance",
            ));
        }
        // The arc holder of a reference wrapper has an owned site too, but never a property of its own.
        let foreign_prim = sources
            .iter()
            .any(|source| !source.owned && is_external(&source.layer));
        let mut properties = Vec::new();
        let mut relationships = Vec::new();
        for property in prim.property_names().map_err(|_| corrupt())? {
            control.check()?;
            charge(&mut output_values, 1, b.values)?;
            let full = format!("{path}.{property}");
            let attr = stage.attribute(full.as_str()).map_err(|_| corrupt())?;
            let ty = attr
                .get_metadata::<sdf::Value>("typeName")
                .map_err(|_| corrupt())?
                .and_then(|v| match v {
                    sdf::Value::Token(s) => Some(s.to_string()),
                    _ => None,
                });
            let Some(type_name) = ty else {
                let relationship = stage.relationship(full.as_str()).map_err(|_| corrupt())?;
                if !relationship.is_defined().map_err(|_| corrupt())? {
                    if foreign_prim {
                        continue;
                    }
                    return Err(unsupported());
                }
                let targets = relationship.targets().map_err(|_| corrupt())?;
                if targets.len() > b.array_items {
                    return Err(limit());
                }
                let targets = targets
                    .into_iter()
                    .map(|p| p.to_string())
                    .collect::<Vec<_>>();
                charge(
                    &mut output_bytes,
                    property.len().saturating_add(128),
                    b.snapshot_bytes,
                )?;
                for target in &targets {
                    if target.len() > 1024 {
                        return Err(limit());
                    }
                    charge(
                        &mut output_bytes,
                        target.len().saturating_add(32),
                        b.snapshot_bytes,
                    )?;
                }
                relationships.push(Relationship {
                    name: property.to_string(),
                    targets,
                });
                continue;
            };
            let value = if attr
                .resolve_info()
                .map_err(|_| corrupt())?
                .value_is_blocked()
            {
                Some(Value::Block)
            } else {
                match attr
                    .get::<sdf::Value>()
                    .map_err(|_| corrupt())?
                    .map(|v| typed_depth(&v, b, 0, scalar_budget(&property)))
                    .transpose()
                {
                    Ok(value) => value,
                    // A displayed source may hold values the snapshot cannot represent; the
                    // property is left out of it, never the whole source refused.
                    Err(error) if foreign_prim && droppable(&error) => {
                        continue;
                    }
                    Err(error) => return Err(error),
                }
            };
            if let Some(v) = &value {
                value_size(v, &mut output_bytes, b.snapshot_bytes)?;
            }
            let interpolation = match attr
                .get_metadata::<sdf::Value>("interpolation")
                .map_err(|_| corrupt())?
            {
                Some(sdf::Value::Token(s)) => Some(s.to_string()),
                Some(_) if !foreign_prim => return Err(unsupported()),
                _ => None,
            };
            charge(
                &mut output_bytes,
                property
                    .len()
                    .saturating_add(type_name.len())
                    .saturating_add(interpolation.as_ref().map_or(0, String::len))
                    .saturating_add(128),
                b.snapshot_bytes,
            )?;
            properties.push(Property {
                name: property.to_string(),
                type_name,
                value,
                interpolation,
            });
        }
        properties.sort_by(|a, b| a.name.cmp(&b.name));
        relationships.sort_by(|a, b| a.name.cmp(&b.name));
        let element_id = properties
            .iter()
            .find(|p| p.name == "bim:id")
            .map(|p| match &p.value {
                Some(Value::Text(s)) if uuid7(s) => Ok(s.clone()),
                _ => Err(fail(ErrorCode::InvalidId, "invalid full element identity")
                    .with_rule("DV-BASE-001")),
            })
            .transpose()?;
        let leaf = path.rsplit('/').next().ok_or_else(corrupt)?;
        let reserved_leaf =
            beamcraft_model::prim::ElementCategory::ALL
                .into_iter()
                .any(|category| {
                    category
                        .prefix()
                        .rsplit_once('/')
                        .is_some_and(|(_, code)| leaf.starts_with(code))
                });
        if let Some(id) = &element_id {
            if crate::index::ElementId::from_path(&path).ok()
                != crate::index::ElementId::parse(id).ok()
                || properties
                    .iter()
                    .find(|p| p.name == "bim:elementKind")
                    .and_then(|p| match &p.value {
                        Some(Value::Text(kind)) => {
                            beamcraft_model::prim::ElementCategory::from_kind(kind)
                        }
                        _ => None,
                    })
                    .is_some_and(|category| !path.starts_with(category.prefix()))
            {
                return Err(fail(
                    ErrorCode::InvalidId,
                    "element path and identity differ",
                ));
            }
        } else if reserved_leaf || leaf.starts_with("E_") {
            return Err(fail(
                ErrorCode::InvalidId,
                "element path lacks full identity",
            ));
        }
        let definition_leaf = [
            beamcraft_model::prim::DefinitionCategory::Material,
            beamcraft_model::prim::DefinitionCategory::Profile,
        ]
        .into_iter()
        .any(|category| {
            path.strip_prefix(category.prefix())
                .is_some_and(|rest| !rest.contains('/'))
        });
        if path.starts_with("/World/Definitions/D_")
            || (definition_leaf
                && beamcraft_model::prim::DefinitionCategory::parse_path(&path).is_none())
        {
            return Err(fail(
                ErrorCode::InvalidId,
                "definition path lacks its category and full SHA-256",
            ));
        }
        let display_name = match prim
            .get_metadata::<sdf::Value>("displayName")
            .map_err(|_| corrupt())?
        {
            Some(sdf::Value::String(s)) => Some(s),
            Some(_) if !foreign_prim => return Err(unsupported()),
            _ => None,
        };
        if let Some(name) = &display_name {
            charge(
                &mut output_bytes,
                name.len().saturating_add(32),
                b.snapshot_bytes,
            )?;
        }
        let kind = prim.kind().map_err(|_| corrupt())?.map(|k| k.to_string());
        if let Some(kind) = &kind {
            charge(
                &mut output_bytes,
                kind.len().saturating_add(32),
                b.snapshot_bytes,
            )?;
        }
        charge(
            &mut output_bytes,
            path.len().saturating_add(256),
            b.snapshot_bytes,
        )?;
        prims.push(Prim {
            path,
            element_id,
            type_name: prim
                .type_name()
                .map_err(|_| corrupt())?
                .map(|s| s.to_string()),
            active: prim.is_active().map_err(|_| corrupt())?,
            kind,
            display_name,
            instanceable: matches!(
                prim.get_metadata::<sdf::Value>("instanceable"),
                Ok(Some(sdf::Value::Bool(true)))
            ),
            properties,
            relationships,
            sources,
        });
    }
    control.check()?;
    let candidate = Candidate {
        identity: request.identity,
        prims,
        budgets: b,
        meters_per_unit,
        up_axis,
        metadata,
        layers: assets
            .keys()
            .map(|n| (n.clone(), request.owned_layers.contains(n)))
            .collect(),
    };
    memo.reused_prims.fetch_add(reused, Ordering::Relaxed);
    s1probe(&format!(
        "PHASE loop_ms={} reused={reused} total={}",
        loop_started.elapsed().as_millis(),
        candidate.prims.len()
    ));
    memo.remember(key, &candidate, &request.root, request.assets);
    Ok(candidate)
}

/// The stored prim at `path` when the delta proves it unaffected: the merge walk advances
/// over stored prims the stage no longer lists, the clone substitutes the digests of
/// changed-layer sites, and the same charges run that composing the prim would have made.
fn clone_unaffected(
    delta: &Delta,
    stored_pos: &mut usize,
    path: &str,
    request: &OpenRequest,
    assets: &BTreeMap<String, &Asset>,
    output_bytes: &mut usize,
    output_values: &mut usize,
) -> Option<Prim> {
    while let Some(stored) = delta.kept.prims.get(*stored_pos) {
        if stored.path.as_str() < path {
            *stored_pos += 1;
        } else {
            break;
        }
    }
    let stored = delta.kept.prims.get(*stored_pos)?;
    if stored.path.as_str() != path
        || delta.affected(path)
        || !stored
            .sources
            .iter()
            .all(|source| assets.contains_key(&source.layer))
    {
        return None;
    }
    let mut prim = stored.clone();
    *stored_pos += 1;
    for source in &mut prim.sources {
        if let Some(asset) = assets.get(&source.layer) {
            source.digest = asset.digest;
            source.owned = request.owned_layers.contains(&source.layer);
        }
    }
    charge_cloned(&prim, output_bytes, output_values, request.budgets).ok()?;
    Some(prim)
}

fn is_external(name: &str) -> bool {
    name.starts_with(beamcraft_model::reference::EXTERNAL_LAYER_PREFIX)
}

/// A layer is a displayed source when the host did not select it as owned and it is stored as a
/// foreign reference source. Every other layer, owned or not, keeps the strict profile.
fn displayed(name: &str, owned: &BTreeSet<String>) -> bool {
    !owned.contains(name) && is_external(name)
}

/// A value of a displayed source that the snapshot cannot represent (an unknown type, a number
/// outside the stage scalar budget, a non-finite number) costs that property, not the source.
fn droppable(error: &Diagnostic) -> bool {
    matches!(
        error.code,
        ErrorCode::UnsupportedProperty | ErrorCode::LimitExceeded | ErrorCode::NonFiniteNumber
    )
}

/// A foreign layer is displayed, not validated: an arc of its own that cannot be composed (a
/// layer that was not supplied, a missing prim) is dropped by the composer and the rest of the
/// prim still composes. An arc authored by an owned layer stays a refusal.
fn tolerated_composition_error(
    error: &openusd::pcp::CompositionDiagnostic,
    owned: &BTreeSet<String>,
) -> bool {
    use openusd::pcp::CompositionDiagnostic as D;
    match error {
        D::UnresolvedLayer { introduced_by, .. }
        | D::MalformedLayer { introduced_by, .. }
        | D::MutedAssetPath { introduced_by, .. }
        | D::UnresolvedPrimPath { introduced_by, .. }
        | D::UnresolvedSublayer { introduced_by, .. } => displayed(introduced_by, owned),
        _ => false,
    }
}

/// Running totals charged against the stage budgets while layers are loaded.
#[derive(Default)]
pub(crate) struct Counters {
    decoded: usize,
    values: usize,
    prim_count: usize,
}

/// Preflights, parses and scans one layer: the byte-level and field-level admission that every
/// supplied asset passes, whether it is owned or foreign. Returns the parsed spec data and the
/// local assets it depends on (sublayers and explicit external references).
pub(crate) fn load_asset(
    name: &str,
    asset: &Asset,
    b: Budgets,
    control: &Control,
    counters: &mut Counters,
    foreign: bool,
) -> Result<(Box<dyn AbstractData>, Vec<String>), Diagnostic> {
    control.check()?;
    let data: Box<dyn AbstractData> = if name.ends_with(".usda") {
        preflight::text(&asset.bytes, b, control, foreign)?;
        Box::new(
            openusd::usda::parse(std::str::from_utf8(&asset.bytes).map_err(|_| corrupt())?)
                .map_err(|_| corrupt())?,
        )
    } else {
        preflight::binary(&asset.bytes, b, &mut counters.decoded, foreign)?;
        let file = openusd::usdc::CrateFile::open(asset.bytes.clone()).map_err(|_| corrupt())?;
        file.validate().map_err(|_| corrupt())?;
        if file.tokens.iter().any(|s| s.len() > b.text_bytes) {
            return Err(limit());
        }
        preflight::binary_values(&file, &asset.bytes, b, &mut counters.decoded, foreign)?;
        Box::new(openusd::usdc::CrateData::from_file(file, true).map_err(|_| corrupt())?)
    };
    control.check()?;
    let mut dependencies = Vec::new();
    for path in data.spec_paths() {
        control.check()?;
        if path.to_string().len() > 1024
            || path
                .to_string()
                .split('/')
                .filter(|p| !p.is_empty())
                .count()
                > if foreign {
                    preflight::FOREIGN_PRIM_DEPTH
                } else {
                    b.depth
                }
        {
            return Err(limit());
        }
        match data.spec_type(&path) {
            Some(sdf::SpecType::Prim) => charge(&mut counters.prim_count, 1, b.prims)?,
            Some(
                sdf::SpecType::PseudoRoot
                | sdf::SpecType::Attribute
                | sdf::SpecType::Relationship
                | sdf::SpecType::RelationshipTarget,
            ) => (),
            _ if foreign => continue,
            _ => return Err(unsupported()),
        }
        for field in data.list_fields(&path).ok_or_else(corrupt)? {
            charge(&mut counters.values, 1, b.values)?;
            let value = data.get_field(&path, &field).map_err(|_| corrupt())?;
            match field.as_str() {
                "payload"
                | "inheritPaths"
                | "specializes"
                | "variantSelection"
                | "variantSetNames"
                | "variantChildren"
                | "relocates"
                | "clips"
                | "timeSamples"
                | "expressionVariables" => {
                    if !foreign {
                        return Err(unsupported());
                    }
                }
                // U11 instancing metadata: an owned layer may mark a prim instanceable, which
                // changes prototype sharing in ordinary USD tools, never composition results.
                "instanceable" => {
                    if !foreign && !matches!(value.as_ref(), sdf::Value::Bool(_)) {
                        return Err(corrupt());
                    }
                }
                "subLayerOffsets" => {
                    let sdf::Value::LayerOffsetVec(offsets) = value.as_ref() else {
                        return Err(corrupt());
                    };
                    if offsets.len() > b.array_items {
                        return Err(limit());
                    }
                    for offset in offsets {
                        number(offset.offset, SCALAR_MAX)?;
                        number(offset.scale, SCALAR_MAX)?;
                        if *offset != sdf::LayerOffset::IDENTITY && !foreign {
                            return Err(unsupported());
                        }
                    }
                }
                "subLayers" => {
                    let sdf::Value::StringVec(names) = value.as_ref() else {
                        return Err(corrupt());
                    };
                    for target in names {
                        match preflight::anchored(target, name) {
                            Ok(dependency) => dependencies.push(dependency),
                            Err(_) if foreign => (),
                            Err(error) => return Err(error),
                        }
                    }
                }
                "references" => {
                    let sdf::Value::ReferenceListOp(list) = value.as_ref() else {
                        return Err(corrupt());
                    };
                    // No deleted/reordered references in this read profile.
                    if (!list.deleted_items.is_empty() || !list.ordered_items.is_empty())
                        && !foreign
                    {
                        return Err(unsupported());
                    }
                    for reference in list
                        .explicit_items
                        .iter()
                        .chain(&list.added_items)
                        .chain(&list.prepended_items)
                        .chain(&list.appended_items)
                    {
                        if (reference.layer_offset != sdf::LayerOffset::IDENTITY
                            || !reference.custom_data.is_empty()
                            || reference.prim_path.is_empty())
                            && !foreign
                        {
                            return Err(unsupported());
                        }
                        if reference.asset_path.is_empty() {
                            // U11: an internal arc targets a prim of the same layer. It adds no
                            // external dependency; the target must compose, and a dangling one
                            // fails in the composer like any other unresolvable owned opinion.
                            let text = reference.prim_path.to_string();
                            if !foreign
                                && (text.len() > 1024
                                    || text.split('/').filter(|p| !p.is_empty()).count() > b.depth)
                            {
                                return Err(limit());
                            }
                            continue;
                        }
                        match preflight::anchored(&reference.asset_path, name) {
                            Ok(dependency) => dependencies.push(dependency),
                            Err(_) if foreign => (),
                            Err(error) => return Err(error),
                        }
                    }
                }
                _ => {
                    // An attribute's value fields follow the attribute's own scalar budget
                    // (the stored quantities have theirs, see `scalar_budget`); every other
                    // spec keeps the generic one.
                    let max = if data.spec_type(&path) == Some(sdf::SpecType::Attribute) {
                        scalar_budget(path.to_string().rsplit('.').next().unwrap_or_default())
                    } else {
                        SCALAR_MAX
                    };
                    match validate_as(value.as_ref(), b, 0, max) {
                        // A displayed source may hold values the snapshot cannot represent;
                        // they are left out of it, not refused.
                        Err(error) if foreign && droppable(&error) => (),
                        other => other?,
                    }
                }
            }
        }
    }
    Ok((data, dependencies))
}

fn walk(
    name: &str,
    graph: &BTreeMap<String, Vec<String>>,
    chain: &mut BTreeSet<String>,
    b: Budgets,
    work: &mut usize,
    control: &Control,
) -> Result<(), Diagnostic> {
    control.check()?;
    if chain.contains(name) {
        return Err(fail(
            ErrorCode::DependencyConflict,
            "cyclic layer dependency",
        ));
    }
    if chain.len() >= b.depth {
        return Err(limit());
    }
    charge(work, 1, b.values)?;
    let edges = graph.get(name).ok_or_else(|| {
        fail(
            ErrorCode::DependencyUnavailable,
            "missing declared local asset",
        )
    })?;
    chain.insert(name.to_owned());
    for edge in edges {
        walk(edge, graph, chain, b, work, control)?;
    }
    chain.remove(name);
    Ok(())
}

fn validate_as(value: &sdf::Value, b: Budgets, depth: usize, max: f64) -> Result<(), Diagnostic> {
    if depth >= b.depth {
        return Err(limit());
    }
    match value {
        sdf::Value::Specifier(_) | sdf::Value::Permission(_) | sdf::Value::Variability(_) => Ok(()),
        sdf::Value::Dictionary(map) => {
            if map.len() > b.array_items {
                return Err(limit());
            }
            for (key, v) in map {
                if key.len() > 1024 {
                    return Err(limit());
                }
                validate_as(v, b, depth + 1, max)?;
            }
            Ok(())
        }
        sdf::Value::AssetPath(_) | sdf::Value::AssetPathVec(_) => Err(unsupported()),
        sdf::Value::PathVec(v) => {
            if v.len() > b.array_items {
                return Err(limit());
            }
            Ok(())
        }
        sdf::Value::PathListOp(list) => {
            let count = list
                .explicit_items
                .len()
                .saturating_add(list.added_items.len())
                .saturating_add(list.prepended_items.len())
                .saturating_add(list.appended_items.len())
                .saturating_add(list.deleted_items.len())
                .saturating_add(list.ordered_items.len());
            if count > b.array_items {
                return Err(limit());
            }
            for path in list
                .explicit_items
                .iter()
                .chain(&list.added_items)
                .chain(&list.prepended_items)
                .chain(&list.appended_items)
                .chain(&list.deleted_items)
                .chain(&list.ordered_items)
            {
                if path.to_string().len() > 1024 {
                    return Err(limit());
                }
            }
            Ok(())
        }
        // A token list op is bounded prim metadata such as `apiSchemas` (U08 applies the
        // MaterialBindingAPI of a classed part); its items are text-bounded.
        sdf::Value::TokenListOp(list) => {
            let count = list
                .explicit_items
                .len()
                .saturating_add(list.added_items.len())
                .saturating_add(list.prepended_items.len())
                .saturating_add(list.appended_items.len())
                .saturating_add(list.deleted_items.len())
                .saturating_add(list.ordered_items.len());
            if count > b.array_items {
                return Err(limit());
            }
            for token in list
                .explicit_items
                .iter()
                .chain(&list.added_items)
                .chain(&list.prepended_items)
                .chain(&list.appended_items)
                .chain(&list.deleted_items)
                .chain(&list.ordered_items)
            {
                if token.as_str().len() > b.text_bytes {
                    return Err(limit());
                }
            }
            Ok(())
        }
        _ => {
            typed_depth(value, b, depth, max)?;
            Ok(())
        }
    }
}

/// The generic scalar budget of the bounded read, sized for millimetre coordinates; the
/// domain rules cap each kind of value tighter.
const SCALAR_MAX: f64 = 1_000_000_000.0;
/// The budget of the stored-quantity doubles, which the quantity rules validate on their own
/// (`authored::validate::quantities`): a volume above one cubic metre is a legitimate value
/// above 1e9 mm3 and must not read as a stage-budget breach.
const QUANTITY_MAX: f64 = 1e30;

/// The scalar budget of one attribute's numbers. Only the two stored quantities carry the
/// wider budget; coordinates, dimensions and unknown attributes keep the generic one.
fn scalar_budget(property: &str) -> f64 {
    if matches!(property, "bim:volumeMm3" | "bim:massKg") {
        QUANTITY_MAX
    } else {
        SCALAR_MAX
    }
}

/// Converts a value read back from a layer under the scalar budget of the named attribute:
/// the capture of existing opinions must not refuse the quantities it itself stored.
pub(crate) fn typed_attribute(
    value: &sdf::Value,
    b: Budgets,
    property: &str,
) -> Result<Value, Diagnostic> {
    typed_depth(value, b, 0, scalar_budget(property))
}

fn number(n: f64, max: f64) -> Result<Value, Diagnostic> {
    if !n.is_finite() {
        return Err(fail(ErrorCode::NonFiniteNumber, "non-finite numeric value"));
    }
    if n.abs() > max {
        return Err(limit());
    }
    Ok(Value::Number(n))
}
pub(crate) fn typed(value: &sdf::Value, b: Budgets) -> Result<Value, Diagnostic> {
    typed_depth(value, b, 0, SCALAR_MAX)
}
fn typed_depth(
    value: &sdf::Value,
    b: Budgets,
    depth: usize,
    max: f64,
) -> Result<Value, Diagnostic> {
    if depth >= b.depth {
        return Err(limit());
    }
    use sdf::Value as V;
    let array = |values: Vec<Value>| -> Result<Value, Diagnostic> {
        if values.len() > b.array_items {
            return Err(limit());
        }
        Ok(Value::Array(values))
    };
    match value {
        V::Dictionary(map) => {
            if map.len() > b.array_items || map.keys().any(|s| s.len() > 1024) {
                return Err(limit());
            }
            Ok(Value::Dictionary(
                map.iter()
                    .map(|(k, v)| Ok((k.clone(), typed_depth(v, b, depth + 1, max)?)))
                    .collect::<Result<_, Diagnostic>>()?,
            ))
        }
        V::ValueBlock => Ok(Value::Block),
        V::Bool(v) => Ok(Value::Bool(*v)),
        V::Uchar(v) => Ok(Value::Uint((*v).into())),
        V::Int(v) => Ok(Value::Int((*v).into())),
        V::Int64(v) => Ok(Value::Int(*v)),
        V::Uint(v) => Ok(Value::Uint((*v).into())),
        V::Uint64(v) => Ok(Value::Uint(*v)),
        V::Half(v) => number(v.to_f64(), max),
        V::Float(v) => number((*v).into(), max),
        V::Double(v) => number(*v, max),
        V::String(v) => {
            if v.len() > b.text_bytes {
                return Err(limit());
            }
            Ok(Value::Text(v.clone()))
        }
        V::Token(v) => {
            if v.len() > b.text_bytes {
                return Err(limit());
            }
            Ok(Value::Text(v.to_string()))
        }
        V::DoubleVec(v) => {
            if v.len() > b.array_items {
                return Err(limit());
            }
            array(
                v.iter()
                    .map(|n| number(*n, max))
                    .collect::<Result<_, _>>()?,
            )
        }
        V::FloatVec(v) => {
            if v.len() > b.array_items {
                return Err(limit());
            }
            array(
                v.iter()
                    .map(|n| number((*n).into(), max))
                    .collect::<Result<_, _>>()?,
            )
        }
        V::IntVec(v) => {
            if v.len() > b.array_items {
                return Err(limit());
            }
            array(v.iter().map(|n| Value::Int((*n).into())).collect())
        }
        V::StringVec(v) => {
            if v.len() > b.array_items || v.iter().any(|s| s.len() > b.text_bytes) {
                return Err(limit());
            }
            array(v.iter().map(|s| Value::Text(s.clone())).collect())
        }
        V::TokenVec(v) => {
            if v.len() > b.array_items || v.iter().any(|s| s.len() > b.text_bytes) {
                return Err(limit());
            }
            array(v.iter().map(|s| Value::Text(s.to_string())).collect())
        }
        V::Vec3d(v) => array(
            [v.x, v.y, v.z]
                .into_iter()
                .map(|n| number(n, max))
                .collect::<Result<_, _>>()?,
        ),
        V::Quatd(v) => array(
            [v.w, v.x, v.y, v.z]
                .into_iter()
                .map(|n| number(n, max))
                .collect::<Result<_, _>>()?,
        ),
        V::Quatf(v) => array(
            [v.w, v.x, v.y, v.z]
                .into_iter()
                .map(|n| number(n.into(), max))
                .collect::<Result<_, _>>()?,
        ),
        // Row-major, as USD stores it: the translation is the last row.
        V::Matrix4d(m) => array(
            m.0.iter()
                .map(|n| number(*n, max))
                .collect::<Result<_, _>>()?,
        ),
        V::Vec3f(v) => array(
            [v.x, v.y, v.z]
                .into_iter()
                .map(|n| number(n.into(), max))
                .collect::<Result<_, _>>()?,
        ),
        V::Vec3fVec(v) => {
            if v.len().saturating_mul(3) > b.array_items {
                return Err(limit());
            }
            array(
                v.iter()
                    .map(|v| typed_depth(&V::Vec3f(*v), b, 0, max))
                    .collect::<Result<_, _>>()?,
            )
        }
        V::Vec3dVec(v) => {
            if v.len() > b.array_items {
                return Err(limit());
            }
            array(
                v.iter()
                    .map(|v| typed_depth(&V::Vec3d(*v), b, 0, max))
                    .collect::<Result<_, _>>()?,
            )
        }
        _ => Err(unsupported()),
    }
}
fn value_size(v: &Value, bytes: &mut usize, max: usize) -> Result<(), Diagnostic> {
    charge(bytes, 32, max)?;
    match v {
        Value::Text(s) => charge(bytes, s.len(), max)?,
        Value::Array(values) => {
            for value in values {
                value_size(value, bytes, max)?;
            }
        }
        Value::Dictionary(values) => {
            for (key, value) in values {
                charge(bytes, key.len().saturating_add(64), max)?;
                value_size(value, bytes, max)?;
            }
        }
        _ => (),
    }
    Ok(())
}

/// What a foreign layer states about itself, read without composing it.
#[derive(Debug, Clone, PartialEq)]
pub struct ForeignLayer {
    /// Storage format, decided from the leading bytes.
    pub format: beamcraft_model::reference::SourceFormat,
    /// Name of the `defaultPrim`, if the layer states one.
    pub default_prim: Option<String>,
    /// `metersPerUnit`, if the layer states one.
    pub meters_per_unit: Option<f64>,
    /// `upAxis`, if the layer states one.
    pub up_axis: Option<String>,
    /// Prim specs in the layer.
    pub prim_count: usize,
}

/// Admits a foreign layer under the byte and budget rules of a displayed source and reports what
/// it declares. Nothing is composed and nothing is resolved. The layer is displayed, not
/// validated: encodings, metadata and arcs the profile cannot use (payloads, variants, sublayers,
/// references to other assets, URLs and escaping identifiers) are inert, never refused, because
/// the resolver only ever serves the supplied layers; what such an arc would have contributed is
/// absent from the composed view. The layer's own units are reported, not required: only the
/// project's root layer must be millimetres and Z up.
pub(crate) fn inspect_foreign(
    bytes: &[u8],
    b: Budgets,
    control: &Control,
) -> Result<ForeignLayer, Diagnostic> {
    on_parser_stack(|| inspect_foreign_on_stack(bytes, b, control))
}

fn inspect_foreign_on_stack(
    bytes: &[u8],
    b: Budgets,
    control: &Control,
) -> Result<ForeignLayer, Diagnostic> {
    use beamcraft_model::reference::SourceFormat;
    b.validate()?;
    control.check()?;
    if bytes.is_empty() || bytes.len() > b.layer_bytes {
        return Err(if bytes.is_empty() { corrupt() } else { limit() });
    }
    let (format, name) = if bytes.starts_with(b"#usda 1.0") {
        (SourceFormat::Usda, "probe.usda")
    } else if bytes.starts_with(b"PXR-USDC") {
        (SourceFormat::Usdc, "probe.usdc")
    } else if bytes.starts_with(b"PK\x03\x04") {
        return Err(unsupported());
    } else {
        return Err(corrupt());
    };
    let asset = Asset {
        name: name.to_owned(),
        digest: Sha256::digest(bytes).map_err(|_| limit())?,
        bytes: bytes.to_vec(),
    };
    let (data, _) = load_asset(name, &asset, b, control, &mut Counters::default(), true)?;
    let root = sdf::Path::abs_root();
    let field = |key: &str| -> Result<Option<sdf::Value>, Diagnostic> {
        Ok(data
            .try_field(&root, key)
            .map_err(|_| corrupt())?
            .map(|v| v.as_ref().clone()))
    };
    let text_of = |value: Option<sdf::Value>| -> Result<Option<String>, Diagnostic> {
        match value {
            None => Ok(None),
            Some(sdf::Value::Token(s)) => Ok(Some(s.to_string())),
            Some(sdf::Value::String(s)) => Ok(Some(s)),
            Some(_) => Err(unsupported()),
        }
    };
    let meters_per_unit = match field("metersPerUnit")? {
        None => None,
        Some(sdf::Value::Double(n)) => Some(n),
        Some(sdf::Value::Float(n)) => Some(f64::from(n)),
        Some(_) => return Err(unsupported()),
    };
    if let Some(n) = meters_per_unit {
        number(n, SCALAR_MAX)?;
    }
    let default_prim = text_of(field("defaultPrim")?)?;
    let up_axis = text_of(field("upAxis")?)?;
    let mut prim_count = 0usize;
    for path in data.spec_paths() {
        if data.spec_type(&path) == Some(sdf::SpecType::Prim) {
            prim_count = prim_count.saturating_add(1);
        }
    }
    if let Some(prim) = &default_prim {
        let path = sdf::Path::new(&format!("/{prim}")).map_err(|_| corrupt())?;
        let defined = data.spec_type(&path) == Some(sdf::SpecType::Prim)
            && matches!(
                data.try_field(&path, "specifier")
                    .map_err(|_| corrupt())?
                    .as_deref(),
                Some(sdf::Value::Specifier(sdf::Specifier::Def))
            );
        if !defined {
            return Err(fail(
                ErrorCode::NotFound,
                "default prim is not defined in the foreign layer",
            ));
        }
    }
    Ok(ForeignLayer {
        format,
        default_prim,
        meters_per_unit,
        up_axis,
        prim_count,
    })
}

#[cfg(test)]
mod memo_tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use std::time::Duration;

    const A: &str = "#usda 1.0\n(metersPerUnit=0.001\nupAxis=\"Z\")\ndef Xform \"A\" {}\n";
    const B: &str = "#usda 1.0\n(metersPerUnit=0.001\nupAxis=\"Z\")\ndef Xform \"B\" {}\n";
    const ROOT: &str =
        "#usda 1.0\n(\n    metersPerUnit=0.001\n    upAxis=\"Z\"\n    subLayers=[@a.usda@]\n)\n";
    const ROOT_AB: &str = "#usda 1.0\n(\n    metersPerUnit=0.001\n    upAxis=\"Z\"\n    subLayers=[@a.usda@, @b.usda@]\n)\n";

    fn control() -> Control {
        Control {
            cancellation: Cancellation::default(),
            deadline: Instant::now() + Duration::from_secs(5),
        }
    }

    fn asset(name: &str, text: &str) -> Asset {
        Asset {
            name: name.into(),
            digest: Sha256::digest(text.as_bytes()).unwrap(),
            bytes: text.as_bytes().to_vec(),
        }
    }

    /// A stage of the layers `layers`, every one owned, at the revision identity `tag`.
    fn stage(layers: Vec<Asset>, tag: &str) -> OpenRequest {
        let mut request = OpenRequest {
            identity: Identity {
                project: "0199e7a0-0000-7000-8000-000000000001".into(),
                workspace: "0199e7a0-0000-7000-8000-000000000002".into(),
                revision: Sha256::digest(tag.as_bytes()).unwrap(),
                generation: 7,
            },
            root: "root.usda".into(),
            owned_layers: layers.iter().map(|a| a.name.clone()).collect(),
            manifest: Sha256::digest(b"placeholder").unwrap(),
            backend: BACKEND,
            profile: Profile::StaticLocal,
            budgets: Budgets::default(),
            assets: layers,
        };
        request.manifest = request.manifest_digest().unwrap();
        request
    }

    /// A one-layer stage with the bytes `text`, at the revision identity `tag`.
    fn request(text: &str, tag: &str) -> OpenRequest {
        stage(vec![asset("root.usda", text)], tag)
    }

    fn built(memo: &Memo) -> usize {
        memo.built.load(Ordering::Relaxed)
    }

    #[test]
    fn the_same_stage_is_composed_once() {
        let memo = Memo::new();
        let first = open_into(request(A, "a"), &control(), &memo).unwrap();
        let again = open_into(request(A, "a"), &control(), &memo).unwrap();
        assert_eq!(built(&memo), 1);
        assert_eq!(again.prims, first.prims);
        assert_eq!(again.identity, first.identity);
    }

    /// The delta regression: an open past the head composes the new layer and serves the prims
    /// of the unchanged one from the kept composition. The counter stays zero until the delta
    /// path lands, so this runs red first (issue 851, slice S1).
    #[test]
    fn a_delta_open_counts_the_prims_it_reuses() {
        let memo = Memo::new();
        let head = stage(vec![asset("root.usda", ROOT), asset("a.usda", A)], "a");
        open_into(head, &control(), &memo).unwrap();
        let candidate = stage(
            vec![
                asset("root.usda", ROOT_AB),
                asset("a.usda", A),
                asset("b.usda", B),
            ],
            "b",
        );
        let opened = open_into(candidate, &control(), &memo).unwrap();
        assert_eq!(opened.prims.len(), 2);
        assert!(memo.reused_prims.load(Ordering::Relaxed) > 0);
    }

    #[test]
    fn the_same_layers_in_another_order_are_the_same_stage() {
        // The candidate of an edit appends its new element file after the geometry asset; the
        // verifier reads the committed revision, whose manifest lists the layers in their order.
        let memo = Memo::new();
        let first = stage(vec![asset("root.usda", ROOT), asset("a.usda", A)], "a");
        let other = stage(vec![asset("a.usda", A), asset("root.usda", ROOT)], "b");
        let composed = open_into(first, &control(), &memo).unwrap();
        let again = open_into(other, &control(), &memo).unwrap();
        assert_eq!(built(&memo), 1);
        assert_eq!(again.prims, composed.prims);
        assert_eq!(again.prims.len(), 1);
    }

    #[test]
    fn another_identity_reuses_another_stage_composes_and_only_the_last_is_kept() {
        let memo = Memo::new();
        open_into(request(A, "a"), &control(), &memo).unwrap();
        // The identity of the revision is not part of what a composition resolves.
        let other = open_into(request(A, "b"), &control(), &memo).unwrap();
        assert_eq!(built(&memo), 1);
        assert_eq!(other.identity.revision, Sha256::digest(b"b").unwrap());
        open_into(request(B, "a"), &control(), &memo).unwrap();
        assert_eq!(built(&memo), 2);
        open_into(request(A, "a"), &control(), &memo).unwrap();
        assert_eq!(built(&memo), 3);
    }

    #[test]
    fn reused_bytes_are_verified_and_other_budgets_compose_again() {
        let memo = Memo::new();
        open_into(request(A, "a"), &control(), &memo).unwrap();
        // Bytes that do not match the digest the key commits to are refused, not reused.
        let mut lying = request(A, "a");
        lying.assets.first_mut().unwrap().bytes = B.as_bytes().to_vec();
        let refused = open_into(lying, &control(), &memo).err().unwrap();
        assert_eq!(refused.code, ErrorCode::IntegrityError);
        assert_eq!(built(&memo), 1);
        // The page size refuses nothing, but the open hands it back and the pages are read by
        // it. Asked right after the open with the default budgets, only the page size tells
        // this request apart, so a reused snapshot would answer with the page size of that one.
        let mut paged = request(A, "a");
        paged.budgets.page_items = 3;
        paged.manifest = paged.manifest_digest().unwrap();
        let opened = open_into(paged, &control(), &memo).unwrap();
        assert_eq!(opened.budgets.page_items, 3);
        assert_eq!(built(&memo), 2);
        let mut tighter = request(A, "a");
        tighter.budgets.values /= 2;
        tighter.manifest = tighter.manifest_digest().unwrap();
        open_into(tighter, &control(), &memo).unwrap();
        assert_eq!(built(&memo), 3);
    }

    const IDS: [&str; 4] = [
        "0199e7a0-0000-7000-8000-000000000001",
        "0199e7a0-0000-7000-8000-000000000002",
        "0199e7a0-0000-7000-8000-000000000003",
        "0199e7a0-0000-7000-8000-000000000004",
    ];
    const STACK: &str = "derived.usda";
    const GEOMETRY: &str = "derived/geometry.usda";

    /// The identity as a prim name spells it: the 32 digits without hyphens.
    fn part(id: &str) -> String {
        format!("PRT_{}", id.replace('-', ""))
    }

    fn member(id: &str) -> String {
        crate::authored::element_layer(id).unwrap()
    }

    fn header(sublayers: &[String]) -> String {
        let list = sublayers
            .iter()
            .map(|name| format!("@{name}@"))
            .collect::<Vec<_>>()
            .join(", ");
        format!("#usda 1.0\n(metersPerUnit=0.001\nupAxis=\"Z\"\nsubLayers=[{list}])\n")
    }

    /// One element layer: the ancestor chain as `over`s, the element with its mesh, and the
    /// mesh references the element's geometry definition (the copies share the distinct
    /// bodies, as the store's arrays do).
    fn element(index: usize) -> String {
        format!(
            concat!(
                "#usda 1.0\n(metersPerUnit=0.001\nupAxis=\"Z\")\n",
                "over \"World\"\n{{\n    over \"Steel\"\n    {{\n        over \"Parts\"\n        {{\n",
                "            over \"{part}\"\n            {{\n",
                "                def Mesh \"Geometry\" (\n                    instanceable = true\n",
                "                    references = @geometry.usda@</World/Definitions/Geometry/GEO_{definition}>\n",
                "                )\n                {{\n                    custom token purpose = \"render\"\n",
                "                    custom double bim:volumeMm3 = {volume}\n                }}\n",
                "            }}\n        }}\n    }}\n}}\n"
            ),
            part = part(IDS[index]),
            definition = index % 3,
            volume = 7.0 + index as f64,
        )
    }

    /// The geometry asset layer: one mesh definition per element.
    fn geometry() -> String {
        let mut text = String::from(
            "#usda 1.0\n(metersPerUnit=0.001\nupAxis=\"Z\")\nover \"World\"\n{\n    over \"Definitions\"\n    {\n        def Scope \"Geometry\"\n        {\n",
        );
        for index in 0..3 {
            text.push_str(&format!(
                concat!(
                    "            def Mesh \"GEO_{index}\"\n            {{\n",
                    "                int[] faceVertexCounts = [3]\n",
                    "                int[] faceVertexIndices = [0, 1, 2]\n",
                    "                point3f[] points = [(0, 0, 0), ({x}, 0, 0), (0, 1, 0)]\n",
                    "            }}\n"
                ),
                index = index,
                x = index + 1,
            ));
        }
        text.push_str("        }\n    }\n}\n");
        text
    }

    /// The authored layer: the element roots with their identities.
    fn authored() -> String {
        let mut text = String::from(
            "#usda 1.0\n(metersPerUnit=0.001\nupAxis=\"Z\")\ndef Xform \"World\"\n{\n    def Scope \"Steel\"\n    {\n        def Scope \"Parts\"\n        {\n",
        );
        for id in IDS {
            text.push_str(&format!(
                concat!(
                    "            def Xform \"{part}\"\n            {{\n",
                    "                token bim:elementKind = \"beam\"\n",
                    "                string bim:id = \"{id}\"\n            }}\n"
                ),
                part = part(id),
                id = id,
            ));
        }
        text.push_str("        }\n    }\n}\n");
        text
    }

    /// A project of three members over a per-element derived stack: the shape a write
    /// composes, with the fold taken.
    struct Rig {
        elements: Vec<String>,
        geometry: String,
        authored: String,
        sublayers: Vec<String>,
    }

    impl Rig {
        fn new() -> Self {
            Self {
                elements: (0..3).map(element).collect(),
                geometry: geometry(),
                authored: authored(),
                sublayers: (0..3)
                    .map(|index| member(IDS[index]))
                    .chain([GEOMETRY.to_owned()])
                    .collect(),
            }
        }

        fn assets(&self) -> Vec<Asset> {
            let roots = ["authored.usda".to_owned(), STACK.to_owned()];
            let mut assets = vec![
                asset("root.usda", &header(&roots)),
                asset("authored.usda", &self.authored),
                asset(STACK, &header(&self.sublayers)),
            ];
            for (index, text) in self.elements.iter().enumerate() {
                assets.push(asset(&member(IDS[index]), text));
            }
            assets.push(asset(GEOMETRY, &self.geometry));
            assets
        }

        fn request(&self) -> OpenRequest {
            stage(self.assets(), "rig")
        }

        /// Rewrites one property of element 1's mesh, the single-element edit.
        fn edit_element_1(&mut self) {
            self.elements[1] = self.elements[1].replace("bim:volumeMm3 = 8", "bim:volumeMm3 = 9");
        }
    }

    /// The delta answer of `request` over the warm memo equals the full compose of the same
    /// request on a fresh one.
    fn delta_equals_full(warm: &Memo, request: &OpenRequest) {
        let full = open_into(request.clone(), &control(), &Memo::new()).unwrap();
        let served = open_into(request.clone(), &control(), warm).unwrap();
        assert_eq!(served.prims, full.prims);
        assert_eq!(served.layers, full.layers);
        assert_eq!(served.metadata, full.metadata);
        assert_eq!(served.meters_per_unit, full.meters_per_unit);
        assert_eq!(served.up_axis, full.up_axis);
    }

    /// R1: the head unchanged, a new element layer added. The shared ancestor prims gain the
    /// new layer's site, the other elements' prims are cloned.
    #[test]
    fn r1_a_new_element_layer_reuses_the_other_elements() {
        let mut rig = Rig::new();
        let memo = Memo::new();
        open_into(rig.request(), &control(), &memo).unwrap();
        let name = member(IDS[3]);
        rig.sublayers.insert(rig.sublayers.len() - 1, name);
        rig.elements.push(element(3));
        delta_equals_full(&memo, &rig.request());
        assert_eq!(built(&memo), 2);
        assert!(memo.reused_prims.load(Ordering::Relaxed) > 0);
    }

    /// R2: a single-element edit. The element's subtree recomposes, the other elements'
    /// prims are cloned.
    #[test]
    fn r2_a_single_element_edit_reuses_the_others() {
        let mut rig = Rig::new();
        let memo = Memo::new();
        open_into(rig.request(), &control(), &memo).unwrap();
        rig.edit_element_1();
        delta_equals_full(&memo, &rig.request());
        assert!(memo.reused_prims.load(Ordering::Relaxed) > 0);
    }

    /// R3: an ancestor spec of one element changes — `active`, the specifier or a reference
    /// arc. The subtree recomposes; the other elements are cloned.
    #[test]
    fn r3_an_ancestor_change_recomputes_the_subtree() {
        let element_root = format!("over \"{}\"", part(IDS[1]));
        let variants: [(&str, String); 3] = [
            ("active", format!("{element_root} (active = false)")),
            ("specifier", format!("def \"{}\"", part(IDS[1]))),
            (
                "references",
                format!(
                    "{element_root} (prepend references = @geometry.usda@</World/Definitions/Geometry/GEO_0>)"
                ),
            ),
        ];
        for (what, replacement) in &variants {
            let mut rig = Rig::new();
            let memo = Memo::new();
            open_into(rig.request(), &control(), &memo).unwrap();
            rig.elements[1] = rig.elements[1].replace(&element_root, replacement);
            delta_equals_full(&memo, &rig.request());
            assert!(
                memo.reused_prims.load(Ordering::Relaxed) > 0,
                "{what} recomposed nothing else"
            );
        }
    }

    /// R4: a changed asset in the geometry layer. The affected element's mesh recomposes
    /// through its provenance; the other elements are cloned, with the new digest
    /// substituted into their sources.
    #[test]
    fn r4_a_changed_asset_reuses_the_unaffected_elements() {
        let mut rig = Rig::new();
        let memo = Memo::new();
        open_into(rig.request(), &control(), &memo).unwrap();
        rig.geometry = rig.geometry.replace(
            "point3f[] points = [(0, 0, 0), (2, 0, 0), (0, 1, 0)]",
            "point3f[] points = [(0, 0, 0), (5, 0, 0), (0, 1, 0)]",
        );
        let request = rig.request();
        let new_digest = request
            .assets
            .iter()
            .find(|asset| asset.name == GEOMETRY)
            .unwrap()
            .digest;
        delta_equals_full(&memo, &request);
        assert!(memo.reused_prims.load(Ordering::Relaxed) > 0);
        let served = open_into(request, &control(), &memo).unwrap();
        let mesh = served
            .prims
            .iter()
            .find(|prim| prim.path == format!("/World/Steel/Parts/{}/Geometry", part(IDS[0])))
            .unwrap();
        assert!(
            mesh.sources
                .iter()
                .any(|source| source.layer == GEOMETRY && source.digest == new_digest)
        );
    }

    /// R5: a mismatched root, budget or owned status composes again; the delta never runs.
    #[test]
    fn r5_a_mismatched_root_budget_or_ownership_composes_again() {
        let memo = Memo::new();
        let head = stage(vec![asset("root.usda", ROOT), asset("a.usda", A)], "a");
        open_into(head, &control(), &memo).unwrap();
        let before = memo.reused_prims.load(Ordering::Relaxed);
        // The root is another layer of the same assets.
        let mut rooted = stage(
            vec![
                asset("root.usda", ROOT),
                asset("a.usda", A),
                asset("b.usda", B),
            ],
            "b",
        );
        rooted.root = "a.usda".into();
        rooted.manifest = rooted.manifest_digest().unwrap();
        delta_equals_full(&memo, &rooted);
        assert_eq!(memo.reused_prims.load(Ordering::Relaxed), before);
        // The page budget differs.
        let mut paged = stage(
            vec![
                asset("root.usda", ROOT),
                asset("a.usda", A),
                asset("b.usda", B),
            ],
            "c",
        );
        paged.budgets.page_items = 3;
        paged.manifest = paged.manifest_digest().unwrap();
        delta_equals_full(&memo, &paged);
        assert_eq!(memo.reused_prims.load(Ordering::Relaxed), before);
        // One shared layer loses its owned status.
        let mut unowned = stage(
            vec![
                asset("root.usda", ROOT),
                asset("a.usda", A),
                asset("b.usda", B),
            ],
            "d",
        );
        unowned.owned_layers.remove("a.usda");
        unowned.manifest = unowned.manifest_digest().unwrap();
        delta_equals_full(&memo, &unowned);
        assert_eq!(memo.reused_prims.load(Ordering::Relaxed), before);
    }

    /// R6: bytes that do not match their digest are refused before any reuse, delta included.
    #[test]
    fn r6_lying_bytes_are_refused_before_any_reuse() {
        let memo = Memo::new();
        let head = stage(vec![asset("root.usda", ROOT), asset("a.usda", A)], "a");
        open_into(head, &control(), &memo).unwrap();
        let before = memo.reused_prims.load(Ordering::Relaxed);
        let mut lying = stage(
            vec![
                asset("root.usda", ROOT_AB),
                asset("a.usda", A),
                asset("b.usda", B),
            ],
            "b",
        );
        lying
            .assets
            .iter_mut()
            .find(|asset| asset.name == "a.usda")
            .unwrap()
            .bytes = B.as_bytes().to_vec();
        let refused = open_into(lying, &control(), &memo).err().unwrap();
        assert_eq!(refused.code, ErrorCode::IntegrityError);
        assert_eq!(memo.reused_prims.load(Ordering::Relaxed), before);
    }

    /// R7a: a deleted element layer. The shared ancestors and the authored layer recompose,
    /// the remaining elements are cloned.
    #[test]
    fn r7a_a_deleted_element_layer_reuses_the_rest() {
        let mut rig = Rig::new();
        let memo = Memo::new();
        open_into(rig.request(), &control(), &memo).unwrap();
        let name = member(IDS[2]);
        rig.sublayers.retain(|entry| entry != &name);
        rig.elements.truncate(2);
        let block = format!(
            "            def Xform \"{part}\"\n            {{\n                token bim:elementKind = \"beam\"\n                string bim:id = \"{id}\"\n            }}\n",
            part = part(IDS[2]),
            id = IDS[2],
        );
        assert!(rig.authored.contains(&block));
        rig.authored = rig.authored.replace(&block, "");
        delta_equals_full(&memo, &rig.request());
        assert!(memo.reused_prims.load(Ordering::Relaxed) > 0);
    }

    /// R7b: a changed displayed source composes again; the delta never runs on it. The
    /// source is sublayered, so its prim composes and the change is observable.
    #[test]
    fn r7b_a_changed_displayed_layer_composes_again() {
        const ROOT_SHOWN: &str = "#usda 1.0\n(\n    metersPerUnit=0.001\n    upAxis=\"Z\"\n    subLayers=[@a.usda@, @external/source.usda@]\n)\n";
        let shown = |text: &str, tag: &str| {
            let mut request = stage(
                vec![
                    asset("root.usda", ROOT_SHOWN),
                    asset("a.usda", A),
                    asset("external/source.usda", text),
                ],
                tag,
            );
            request.owned_layers.remove("external/source.usda");
            request.manifest = request.manifest_digest().unwrap();
            request
        };
        let memo = Memo::new();
        let plain = "#usda 1.0\n(metersPerUnit=0.01\nupAxis=\"Y\")\ndef Xform \"Site\" {}\n";
        open_into(shown(plain, "a"), &control(), &memo).unwrap();
        let before = memo.reused_prims.load(Ordering::Relaxed);
        let changed = "#usda 1.0\n(metersPerUnit=0.01\nupAxis=\"Y\")\ndef Xform \"Site\"\n{\n    string note = \"x\"\n}\n";
        delta_equals_full(&memo, &shown(changed, "b"));
        assert_eq!(memo.reused_prims.load(Ordering::Relaxed), before);
    }

    /// R7c: an unchanged displayed layer whose inert arc starts naming an added layer
    /// composes again; the delta never runs over such a remapping. The layer is sublayered,
    /// so its prim composes, and the arc is a sublayer of the displayed layer.
    #[test]
    fn r7c_a_displayed_arc_into_an_added_layer_composes_again() {
        const ROOT_WATCHER: &str = "#usda 1.0\n(\n    metersPerUnit=0.001\n    upAxis=\"Z\"\n    subLayers=[@a.usda@, @external/watcher.usda@]\n)\n";
        let watcher = "#usda 1.0\n(metersPerUnit=0.001\nupAxis=\"Z\"\nsubLayers=[@added.usda@])\ndef Xform \"Watcher\"\n{\n    def \"Mark\"\n    {\n    }\n}\n";
        let pulled = "#usda 1.0\n(metersPerUnit=0.001\nupAxis=\"Z\")\nover \"Watcher\"\n{\n    token bim:tag = \"pulled\"\n}\n";
        let shown = |added: bool, tag: &str| {
            let mut assets = vec![
                asset("root.usda", ROOT_WATCHER),
                asset("a.usda", A),
                asset("external/watcher.usda", watcher),
            ];
            if added {
                assets.push(asset("external/added.usda", pulled));
            }
            let mut request = stage(assets, tag);
            request.owned_layers.remove("external/watcher.usda");
            request.manifest = request.manifest_digest().unwrap();
            request
        };
        let memo = Memo::new();
        open_into(shown(false, "a"), &control(), &memo).unwrap();
        let before = memo.reused_prims.load(Ordering::Relaxed);
        delta_equals_full(&memo, &shown(true, "b"));
        assert_eq!(memo.reused_prims.load(Ordering::Relaxed), before);
    }

    /// R8: a cancelled control aborts a delta open; nothing is served from the kept side.
    #[test]
    fn r8_a_cancelled_control_aborts_a_delta_open() {
        let mut rig = Rig::new();
        let memo = Memo::new();
        open_into(rig.request(), &control(), &memo).unwrap();
        let before = memo.reused_prims.load(Ordering::Relaxed);
        rig.edit_element_1();
        let cancelled = control();
        cancelled.cancellation.cancel();
        let refused = open_into(rig.request(), &cancelled, &memo).err().unwrap();
        assert_eq!(refused.code, ErrorCode::Cancelled);
        assert_eq!(memo.reused_prims.load(Ordering::Relaxed), before);
    }
}

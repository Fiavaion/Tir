//! Pull-based cook engine with content-addressed caching and cancellation (PRD §5.4).
//!
//! A node's cache key is a hash of its type, parameters (except display-only ones such as a
//! brush size), bypass flag (its own, or a hidden
//! group it sits in), the keys of its connected inputs, and the target resolution and
//! extent. Dirty propagation therefore falls out of key changes: editing a parameter changes
//! the key of that node and every node downstream, and nothing else.
//!
//! Two more things a cook depends on are in the key only when present, so a CPU cook of a
//! graph that reads no files keys exactly as it always has: the compute backend's name (CPU
//! and GPU results are only guaranteed identical per backend), and, for each file or text
//! setting that names a file in the project folder (DEM In's elevation file), that file's size and
//! modification time, so a file exported again over the same name cooks again.
//!
//! A frozen node (`Node::frozen`) keeps the result it had when it was frozen. The app hands the
//! engine its project graph with [`Engine::sync_frozen`]; each newly frozen node then gets a
//! hold: a copy of the graph as it was at that moment. The frozen node's key and result come
//! from its hold at every resolution, so edits upstream never recook it, nodes downstream key
//! off the held key, and nothing upstream of it is cooked for it. Its cache entries are pinned
//! against eviction; if one is dropped anyway (Clear cache), it cooks again from the hold and
//! comes out the same. A frozen node with no hold cooks as an ordinary node; the next sync
//! holds it as it is then.
//!
//! A project saves its frozen nodes' results ([`Engine::held_results`]) and gives them back
//! when it is opened, in the app or a headless build ([`Engine::restore_frozen`]): at each
//! saved cook target the node then gives exactly its saved result. A result is saved at the
//! size it was cooked at, so at any other size or area the node cooks again from the project
//! as opened and the cook warns, naming the node; a result is never resized. Such a cook is
//! never saved as the frozen result: only a saved result, or a cook from the graph the node
//! was frozen from in this session, is.
//!
//! Holds belong to one project: the app calls [`Engine::clear_holds`] whenever it replaces the
//! project. A hold let go by an unfreeze or a delete is kept aside, so undoing that step (or
//! redoing an undone freeze) gives back the very result the node held; the app passes the
//! steps as [`HoldEvent`]s to [`Engine::sync_frozen_after`].

use crate::action::Action;
use crate::field::{Extent, Value};
use crate::graph::{Graph, NodeId, Wire};
use crate::hash::Fnv64;
use crate::node::{Backend, CancelToken, CookCtx, CookError, Registry};
use crate::schema::{ParamKind, ParamValue};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::Hasher;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, UNIX_EPOCH};

/// Lock `m`, taking the data back from a lock poisoned by a panic elsewhere: the cache, holds
/// and keys stay consistent between statements, so a panic never leaves them half-written, and
/// one panic must not turn every later call from the UI thread into another.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Inputs of each node, in pin order (see [`Graph::inputs_by_node`]).
type Inputs = HashMap<NodeId, Vec<Wire>>;

fn inputs(ins: &Inputs, id: NodeId) -> &[Wire] {
    ins.get(&id).map_or(&[], Vec::as_slice)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CookTarget {
    pub w: u32,
    pub h: u32,
    pub extent: Extent,
}

impl CookTarget {
    pub fn square(res: u32, extent: Extent) -> Self {
        CookTarget {
            w: res,
            h: res,
            extent,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct EngineStats {
    pub cooked: usize,
    pub cache_hits: usize,
    /// Per-node cook time for the last request, in cook order.
    pub timings: Vec<(NodeId, Duration)>,
    /// What nodes warned while cooking (see `CancelToken::warn`), per node, in cook order.
    /// A node answered from the cache reports the warnings it had when it was cooked, and so
    /// does a node the cook did not visit because a result made from it was in the cache.
    pub warnings: Vec<(NodeId, Vec<String>)>,
}

/// What nodes said while a result was made, by cache key, each key once.
type Said = Vec<(u64, Vec<String>)>;

struct CacheEntry {
    values: Vec<Value>,
    warnings: Vec<String>,
    /// What the nodes this result was made from said. A cook that stops at this result never
    /// visits them, and their own entries may be gone, so the result carries it.
    upstream: Arc<Said>,
    bytes: usize,
    last_used: u64,
}

/// A result taken from the cache.
struct Hit {
    values: Vec<Value>,
    warnings: Vec<String>,
    upstream: Arc<Said>,
}

#[derive(Default)]
struct Cache {
    entries: HashMap<u64, CacheEntry>,
    bytes: usize,
    tick: u64,
}

impl Cache {
    fn get(&mut self, key: u64) -> Option<Hit> {
        self.tick += 1;
        let tick = self.tick;
        self.entries.get_mut(&key).map(|e| {
            e.last_used = tick;
            Hit {
                values: e.values.clone(),
                warnings: e.warnings.clone(),
                upstream: e.upstream.clone(),
            }
        })
    }
    /// Insert, then evict the least recently used entries while over `budget`, never `key` or
    /// a `pinned` one (a frozen node's result), so pinned entries may hold the cache over budget.
    fn insert(
        &mut self,
        key: u64,
        values: Vec<Value>,
        warnings: Vec<String>,
        upstream: Arc<Said>,
        budget: usize,
        pinned: &HashSet<u64>,
    ) {
        let bytes: usize = values.iter().map(Value::bytes).sum();
        self.tick += 1;
        self.bytes += bytes;
        if let Some(old) = self.entries.insert(
            key,
            CacheEntry {
                values,
                warnings,
                upstream,
                bytes,
                last_used: self.tick,
            },
        ) {
            self.bytes -= old.bytes;
        }
        while self.bytes > budget {
            let Some((&victim, _)) = self
                .entries
                .iter()
                .filter(|(k, _)| **k != key && !pinned.contains(k))
                .min_by_key(|(_, e)| e.last_used)
            else {
                break;
            };
            let e = self.entries.remove(&victim).unwrap();
            self.bytes -= e.bytes;
        }
    }
}

/// What a frozen node holds: the graph as it was when the node was frozen, with the holds of
/// the frozen nodes in it at that time (so a hold never changes after it is made).
struct Hold {
    graph: Graph,
    holds: HashMap<NodeId, Arc<Hold>>,
    /// The frozen node's key per cook target, worked out once each, least recently used first.
    keys: Mutex<Vec<(TargetSig, u64)>>,
    /// Results saved with the project ([`Engine::restore_frozen`]), per cook target: at these
    /// targets the node gives exactly them. Empty for a hold made in this session.
    saved: Vec<(TargetSig, Vec<Value>)>,
    /// Made when the node was frozen, so `graph` is the graph it was frozen from. False for a
    /// hold of a node that was already frozen when the project opened (or after the holds were
    /// cleared): its graph is only the project as opened, so what it cooks is not the frozen
    /// result and is never saved as one.
    at_freeze: bool,
}

impl Hold {
    fn new(graph: &Graph, holds: &HashMap<NodeId, Arc<Hold>>, at_freeze: bool) -> Arc<Hold> {
        Arc::new(Hold {
            graph: graph.clone(),
            holds: holds.clone(),
            keys: Mutex::new(Vec::new()),
            saved: Vec::new(),
            at_freeze,
        })
    }

    /// A hold of node `id` with the results a project saved for it. Each result's key is made
    /// from its content, so nodes downstream cook again only when the saved result differs.
    fn restored(
        graph: &Graph,
        holds: &HashMap<NodeId, Arc<Hold>>,
        id: NodeId,
        results: &[FrozenResult],
    ) -> Arc<Hold> {
        let mut saved: Vec<(TargetSig, Vec<Value>)> = Vec::new();
        let mut keys = Vec::new();
        for r in results.iter().filter(|r| r.fits()) {
            let sig = target_sig(&r.target);
            if saved.iter().any(|(s, _)| *s == sig) {
                continue;
            }
            let mut h = Fnv64::default();
            h.write(b"frozen-result\0");
            h.write_u64(id.0);
            h.write_u32(sig.0);
            h.write_u32(sig.1);
            for b in sig.2 {
                h.write_u32(b);
            }
            for v in &r.values {
                h.write_u8(v.kind() as u8);
                for x in value_data(v) {
                    h.write_u32(x.to_bits());
                }
            }
            keys.push((sig, h.finish()));
            saved.push((sig, r.values.clone()));
        }
        Arc::new(Hold {
            graph: graph.clone(),
            holds: holds.clone(),
            keys: Mutex::new(keys),
            saved,
            at_freeze: false,
        })
    }

    /// The saved result at `target`, if this hold has one.
    fn saved_at(&self, target: &CookTarget) -> Option<&Vec<Value>> {
        let sig = target_sig(target);
        self.saved.iter().find(|(s, _)| *s == sig).map(|(_, v)| v)
    }

    /// Why node `id` (`label`) cooks again at `target`: it has saved results, none at `target`.
    fn misses(&self, id: NodeId, label: &str, target: &CookTarget) -> Option<String> {
        if self.saved.is_empty() || self.saved_at(target).is_some() {
            return None;
        }
        let same_size = self
            .saved
            .iter()
            .any(|((w, h, _), _)| (*w, *h) == (target.w, target.h));
        let what = if same_size {
            "this cook covers a different area than its saved result".to_string()
        } else {
            let mut sizes: Vec<(u32, u32)> =
                self.saved.iter().map(|((w, h, _), _)| (*w, *h)).collect();
            sizes.sort_unstable();
            let sizes: Vec<String> = sizes.iter().map(|(w, h)| format!("{w} × {h}")).collect();
            format!(
                "this cook is {} × {} and its result is saved only at {}",
                target.w,
                target.h,
                sizes.join(", ")
            )
        };
        Some(format!(
            "{label} (node {}) is frozen, but {what}, so it was cooked again and may not match \
             what was frozen.",
            id.0
        ))
    }
}

/// A frozen node's result at one cook target, as a project saves it: every output, in pin
/// order. See [`Engine::restore_frozen`] and [`Engine::held_results`].
#[derive(Clone, Debug)]
pub struct FrozenResult {
    pub target: CookTarget,
    pub values: Vec<Value>,
}

impl FrozenResult {
    /// Every output is the target's size: a result of the wrong size is never given back.
    pub fn fits(&self) -> bool {
        self.values
            .iter()
            .all(|v| v.resolution() == (self.target.w, self.target.h))
    }
}

/// The numbers a value holds, in storage order.
pub fn value_data(v: &Value) -> &[f32] {
    match v {
        Value::Height(f) | Value::Mask(f) => &f.data,
        Value::Colour(c) => c.data.as_flattened(),
        Value::Direction(d) => d.data.as_flattened(),
    }
}

/// How many of a held node's most recent cook targets stay pinned in the cache: the preview,
/// the thumbnails, a quick brush cook and the mask view.
const PINNED_TARGETS: usize = 4;
/// Targets larger than this on a side (a full-size build) are never pinned: they may be
/// evicted, and cook again from the hold, byte for byte, when asked for.
const PIN_MAX_SIDE: u32 = 2049;

/// How a node came to be frozen or unfrozen in the project's history.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoldStep {
    Edit,
    Undo,
    Redo,
}

/// A change to which nodes are frozen, in the order the project's history made it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoldEvent {
    /// The node is frozen now (frozen, or a frozen node added back).
    Frozen(NodeId, HoldStep),
    /// The node is no longer frozen (unfrozen, or a frozen node removed).
    Unfrozen(NodeId, HoldStep),
    /// A new edit cleared the redo stack.
    RedoCleared,
}

impl HoldEvent {
    /// The freeze changes `action` made when applied as `step` (an undo passes the inverse it
    /// applied), appended to `out`. `after` is the graph it left: adding and removing a node
    /// are one action that toggles, so whether a frozen node came or went is read from it.
    pub fn of(action: &Action, step: HoldStep, after: &Graph, out: &mut Vec<HoldEvent>) {
        let here = |id: NodeId| {
            if after.nodes.contains_key(&id) {
                HoldEvent::Frozen(id, step)
            } else {
                HoldEvent::Unfrozen(id, step)
            }
        };
        match action {
            Action::SetFrozen { node, old, new } if old != new => out.push(if *new {
                HoldEvent::Frozen(*node, step)
            } else {
                HoldEvent::Unfrozen(*node, step)
            }),
            Action::AddNode { node }
            | Action::RemoveNode { node, .. }
            | Action::RestoreNode { node, .. }
                if node.frozen =>
            {
                out.push(here(node.id))
            }
            Action::Group { actions, .. } => {
                for a in actions {
                    HoldEvent::of(a, step, after, out);
                }
            }
            _ => {}
        }
    }
}

/// Holds let go, kept for the step that gives them back.
#[derive(Default)]
struct Released {
    /// Let go by an unfreeze or delete (an edit or a redo): back when that step is undone.
    undo: HashMap<NodeId, Vec<Arc<Hold>>>,
    /// Let go by undoing a freeze or an added frozen node: back when that undo is redone.
    redo: HashMap<NodeId, Vec<Arc<Hold>>>,
}

type TargetSig = (u32, u32, [u32; 4]);

fn target_sig(t: &CookTarget) -> TargetSig {
    let e = &t.extent;
    (
        t.w,
        t.h,
        [e.origin_m[0], e.origin_m[1], e.size_m[0], e.size_m[1]].map(f32::to_bits),
    )
}

/// True when hold `h` of node `id` gives its true frozen result at `target`: a saved one
/// there, or a cook from the graph it was frozen from in which every frozen node it reads
/// does too.
fn true_at(h: &Hold, id: NodeId, target: &CookTarget) -> bool {
    if h.saved_at(target).is_some() {
        return true;
    }
    if !h.at_freeze {
        return false;
    }
    let scope = Scope {
        graph: &h.graph,
        holds: &h.holds,
        own: Some(id),
    };
    let ins = h.graph.inputs_by_node();
    scope
        .order(&[id], &ins)
        .into_iter()
        .filter(|n| *n != id)
        .all(|n| scope.hold(n).is_none_or(|nh| true_at(nh, n, target)))
}

fn sig_target((w, h, e): TargetSig) -> CookTarget {
    let e = e.map(f32::from_bits);
    CookTarget {
        w,
        h,
        extent: Extent {
            origin_m: [e[0], e[1]],
            size_m: [e[2], e[3]],
        },
    }
}

/// The graph a cook reads, the holds of the frozen nodes in it, and the one frozen node (if
/// any) that cooks normally here because this is its own hold.
#[derive(Clone, Copy)]
struct Scope<'a> {
    graph: &'a Graph,
    holds: &'a HashMap<NodeId, Arc<Hold>>,
    own: Option<NodeId>,
}

impl<'a> Scope<'a> {
    fn hold(&self, id: NodeId) -> Option<&'a Arc<Hold>> {
        if self.own == Some(id) || !self.graph.nodes.get(&id).is_some_and(|n| n.frozen) {
            return None;
        }
        self.holds.get(&id)
    }

    /// The nodes cooking `nodes` needs, in cook order: their ancestors, without going past a
    /// held frozen node (it never reads its inputs here). `ins` is the graph's inputs.
    fn order(&self, nodes: &[NodeId], ins: &Inputs) -> Vec<NodeId> {
        let mut needed = HashSet::new();
        let mut stack: Vec<NodeId> = nodes.to_vec();
        while let Some(id) = stack.pop() {
            if !needed.insert(id) || self.hold(id).is_some() {
                continue;
            }
            stack.extend(inputs(ins, id).iter().map(|w| w.from.node));
        }
        let mut order = Vec::new();
        self.graph
            .post_order(nodes.iter().copied(), ins, &mut BTreeSet::new(), &mut order);
        order.retain(|id| needed.contains(id));
        order
    }
}

pub struct Engine {
    pub registry: Arc<Registry>,
    cache: Mutex<Cache>,
    pub budget_bytes: usize,
    pub backend: Option<Arc<dyn Backend>>,
    /// The holds of the project's frozen nodes (see the module notes).
    holds: Mutex<HashMap<NodeId, Arc<Hold>>>,
    /// Holds let go that undo or redo may give back.
    released: Mutex<Released>,
}

impl Engine {
    pub fn new(registry: Arc<Registry>) -> Self {
        Engine {
            registry,
            cache: Mutex::new(Cache::default()),
            budget_bytes: 2 << 30,
            backend: None,
            holds: Mutex::new(HashMap::new()),
            released: Mutex::new(Released::default()),
        }
    }

    pub fn with_backend(mut self, backend: Option<Arc<dyn Backend>>) -> Self {
        self.backend = backend;
        self
    }

    pub fn clear_cache(&self) {
        *lock(&self.cache) = Cache::default();
    }

    pub fn cache_bytes(&self) -> usize {
        lock(&self.cache).bytes
    }

    /// Let go of every hold, kept-aside ones too: the project was replaced, and its node ids
    /// mean other nodes now.
    pub fn clear_holds(&self) {
        lock(&self.holds).clear();
        *lock(&self.released) = Released::default();
    }

    /// Bring the frozen nodes' holds in line with the project graph `graph`: a node frozen
    /// since the last sync is held as `graph` has it now, and a node no longer frozen (or gone)
    /// lets go. Only the app's project graph belongs here: any other graph would drop or make
    /// holds for nodes it happens to share ids with.
    pub fn sync_frozen(&self, graph: &Graph) {
        self.sync_frozen_after(graph, &[]);
    }

    /// [`Self::sync_frozen`] after the history `events` since the last sync, in order: an
    /// unfreeze keeps its hold aside, and undoing it (or redoing an undone freeze) gives that
    /// hold back instead of holding the graph as it is now.
    pub fn sync_frozen_after(&self, graph: &Graph, events: &[HoldEvent]) {
        let mut holds = lock(&self.holds);
        let mut released = lock(&self.released);
        for e in events {
            match *e {
                HoldEvent::RedoCleared => released.redo.clear(),
                HoldEvent::Unfrozen(id, step) => {
                    if let Some(h) = holds.remove(&id) {
                        let aside = match step {
                            HoldStep::Undo => &mut released.redo,
                            HoldStep::Edit | HoldStep::Redo => &mut released.undo,
                        };
                        aside.entry(id).or_default().push(h);
                    }
                }
                HoldEvent::Frozen(id, step) => {
                    let back = match step {
                        HoldStep::Undo => released.undo.get_mut(&id).and_then(Vec::pop),
                        HoldStep::Redo => released.redo.get_mut(&id).and_then(Vec::pop),
                        HoldStep::Edit => None,
                    };
                    match back {
                        Some(h) => {
                            holds.insert(id, h);
                        }
                        // Frozen by an edit: held as the graph is now, so a later step in
                        // these events can keep it aside.
                        None if !holds.contains_key(&id) && graph.nodes.contains_key(&id) => {
                            let h = Hold::new(graph, &holds, true);
                            holds.insert(id, h);
                        }
                        None => {}
                    }
                }
            }
        }
        holds.retain(|id, _| graph.nodes.get(id).is_some_and(|n| n.frozen));
        let fresh: Vec<NodeId> = graph
            .nodes
            .values()
            .filter(|n| n.frozen && !holds.contains_key(&n.id))
            .map(|n| n.id)
            .collect();
        if fresh.is_empty() {
            return;
        }
        // Holds made together see only the older holds, which comes to the same as seeing each
        // other: they all hold this very graph. No step froze these nodes (they were frozen
        // already: a project just opened, or the holds were cleared), so this graph is not
        // necessarily the one they were frozen from.
        let older = holds.clone();
        for id in fresh {
            holds.insert(id, Hold::new(graph, &older, false));
        }
    }

    /// True when node `id` is held frozen (it was frozen at the last [`Self::sync_frozen`]).
    pub fn is_held(&self, id: NodeId) -> bool {
        lock(&self.holds).contains_key(&id)
    }

    /// True when node `id` was frozen in this session ([`HoldEvent::Frozen`] by an edit, or
    /// given back by undo or redo): saving it may cook its result from what it holds (see
    /// [`Self::held_results`]).
    pub fn held_since_freeze(&self, id: NodeId) -> bool {
        lock(&self.holds).get(&id).is_some_and(|h| h.at_freeze)
    }

    /// Hold the frozen nodes of `graph` (the project graph) that a project saved results for,
    /// before any other sync: at each saved target such a node gives exactly its saved result.
    /// At any other target it cooks from `graph` as it is now (the project as opened) and the
    /// cook warns, naming the node. A node already held, not frozen in `graph`, or whose
    /// results are none of them the right size is left for the next sync to hold as usual.
    pub fn restore_frozen(&self, graph: &Graph, saved: &BTreeMap<NodeId, Vec<FrozenResult>>) {
        let mut holds = lock(&self.holds);
        // Upstream first, so a hold sees the restored holds of the frozen nodes it reads.
        for id in graph.topo_order() {
            let Some(results) = saved.get(&id) else {
                continue;
            };
            let frozen = graph.nodes.get(&id).is_some_and(|n| n.frozen);
            if !frozen || holds.contains_key(&id) || !results.iter().any(FrozenResult::fits) {
                continue;
            }
            let h = Hold::restored(graph, &holds, id, results);
            holds.insert(id, h);
        }
    }

    /// What frozen node `id` holds, for saving with the project, and why any size it should
    /// have could not be made (each "W × H: reason"). `graph` is the project graph; nothing
    /// when `id` is not held.
    ///
    /// Every saved result the hold has comes back untouched, whatever its size, with no cook.
    /// A node frozen in this session also gives its few most recent preview-sized results and
    /// one at each of `also` (the preview and build sizes), cooked from what it holds where not
    /// at hand. Only a true frozen result is given: nothing is cooked for a node that was
    /// frozen when the project opened (it holds only the project as opened), nor at a size
    /// where a frozen node it reads would itself cook again. A size whose cook fails is left
    /// out and the others are kept.
    pub fn held_results(
        &self,
        graph: &Graph,
        id: NodeId,
        also: &[CookTarget],
        cancel: &CancelToken,
        project_dir: Option<&Path>,
    ) -> (Vec<FrozenResult>, Vec<String>) {
        let Some(h) = lock(&self.holds).get(&id).cloned() else {
            return (vec![], vec![]);
        };
        let mut out: Vec<FrozenResult> = h
            .saved
            .iter()
            .map(|(sig, values)| FrozenResult {
                target: sig_target(*sig),
                values: values.clone(),
            })
            .collect();
        let mut failed = Vec::new();
        if !h.at_freeze {
            return (out, failed);
        }
        let mut sigs: Vec<TargetSig> = lock(&h.keys)
            .iter()
            .rev()
            .map(|(s, _)| *s)
            .filter(|(w, h, _)| (*w).max(*h) <= PIN_MAX_SIDE)
            .take(PINNED_TARGETS)
            .collect();
        for s in also.iter().map(target_sig) {
            if !sigs.contains(&s) {
                sigs.push(s);
            }
        }
        for sig in sigs {
            let target = sig_target(sig);
            if !true_at(&h, id, &target) {
                continue;
            }
            match self.cook(graph, id, &target, cancel, project_dir) {
                Ok((values, _)) => out.push(FrozenResult { target, values }),
                Err(e) => failed.push(format!("{} × {}: {e}", target.w, target.h)),
            }
        }
        (out, failed)
    }

    /// Cache keys for every node cooking `node` reads (inclusive), in cook order: its
    /// ancestors, stopping at held frozen nodes. `project_dir` is the one the cook is given:
    /// files a node reads from it are part of its key.
    pub fn keys(
        &self,
        graph: &Graph,
        node: NodeId,
        target: &CookTarget,
        project_dir: Option<&Path>,
    ) -> BTreeMap<NodeId, u64> {
        let holds = lock(&self.holds).clone();
        let scope = Scope {
            graph,
            holds: &holds,
            own: None,
        };
        let ins = graph.inputs_by_node();
        self.scope_keys(
            scope,
            &ins,
            &scope.order(&[node], &ins),
            target,
            project_dir,
        )
    }

    fn scope_keys(
        &self,
        scope: Scope,
        ins: &Inputs,
        order: &[NodeId],
        target: &CookTarget,
        project_dir: Option<&Path>,
    ) -> BTreeMap<NodeId, u64> {
        let mut keys = BTreeMap::new();
        for &id in order {
            let key = match scope.hold(id) {
                Some(h) => self.held_key(h, id, target, project_dir),
                None => self.key_for(scope.graph, inputs(ins, id), id, target, &keys, project_dir),
            };
            keys.insert(id, key);
        }
        keys
    }

    /// Frozen node `id`'s key at `target`: its key in the graph it holds, worked out once per
    /// target, so a file it reads changing later does not change it (it is frozen).
    fn held_key(&self, h: &Hold, id: NodeId, target: &CookTarget, dir: Option<&Path>) -> u64 {
        let sig = target_sig(target);
        {
            let mut keys = lock(&h.keys);
            if let Some(i) = keys.iter().position(|(s, _)| *s == sig) {
                // Most recently used last.
                let entry = keys.remove(i);
                keys.push(entry);
                return entry.1;
            }
        }
        let scope = Scope {
            graph: &h.graph,
            holds: &h.holds,
            own: Some(id),
        };
        let ins = h.graph.inputs_by_node();
        let k = self.scope_keys(scope, &ins, &scope.order(&[id], &ins), target, dir)[&id];
        lock(&h.keys).push((sig, k));
        k
    }

    /// The keys of the live frozen nodes' results that eviction keeps: each one's few most
    /// recent preview-sized targets. Others (a build's) may go and cook again from the hold.
    fn pinned(&self) -> HashSet<u64> {
        let holds: Vec<Arc<Hold>> = lock(&self.holds).values().cloned().collect();
        holds
            .iter()
            .flat_map(|h| {
                lock(&h.keys)
                    .iter()
                    .rev()
                    .filter(|((w, h, _), _)| (*w).max(*h) <= PIN_MAX_SIDE)
                    .take(PINNED_TARGETS)
                    .map(|(_, k)| *k)
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    fn key_for(
        &self,
        graph: &Graph,
        wires: &[Wire],
        id: NodeId,
        target: &CookTarget,
        keys: &BTreeMap<NodeId, u64>,
        project_dir: Option<&Path>,
    ) -> u64 {
        let Some(node) = graph.nodes.get(&id) else {
            return 0;
        };
        let mut h = Fnv64::default();
        h.write(node.type_id.as_bytes());
        h.write_u8(graph.is_bypassed(id) as u8);
        let mut buf = Vec::new();
        let mut files = Vec::new();
        if let Some(schema) = self.registry.schema(&node.type_id) {
            for (k, v) in schema.normalise_params(&node.params) {
                let Some(p) = schema.param_schema(&k) else {
                    continue;
                };
                if p.display_only {
                    continue;
                }
                buf.extend_from_slice(k.as_bytes());
                buf.push(0);
                v.cook_bytes(&mut buf);
                if let (
                    ParamKind::Text { .. } | ParamKind::File { .. },
                    ParamValue::Text(path),
                    Some(dir),
                ) = (&p.kind, &v, project_dir)
                {
                    file_identity(dir, path, &mut files);
                }
            }
        }
        h.write(&buf);
        if !files.is_empty() {
            h.write(b"files\0");
            h.write(&files);
        }
        if let Some(b) = &self.backend {
            h.write(b"backend\0");
            h.write(b.name().as_bytes());
        }
        h.write_u32(target.w);
        h.write_u32(target.h);
        for v in target
            .extent
            .origin_m
            .iter()
            .chain(target.extent.size_m.iter())
        {
            h.write_u32(v.to_bits());
        }
        for w in wires {
            h.write_u16(w.to.pin);
            h.write_u16(w.from.pin);
            h.write_u64(keys.get(&w.from.node).copied().unwrap_or(0));
        }
        h.finish()
    }

    /// Cook `node` at `target`, returning all of its outputs. Only nodes whose keys are not
    /// cached are evaluated, and none behind a result that is cached.
    pub fn cook(
        &self,
        graph: &Graph,
        node: NodeId,
        target: &CookTarget,
        cancel: &CancelToken,
        project_dir: Option<&std::path::Path>,
    ) -> Result<(Vec<Value>, EngineStats), CookError> {
        let (mut out, stats) = self.cook_nodes(graph, &[node], target, cancel, project_dir)?;
        Ok((out.remove(&node).unwrap_or_default(), stats))
    }

    /// Cook several nodes in one pass and return each one's outputs. Shared ancestors cook
    /// once even when they do not fit the cache, which a full-size build relies on (one
    /// 8129² field is 264 MB; the cache holds a few).
    pub fn cook_nodes(
        &self,
        graph: &Graph,
        nodes: &[NodeId],
        target: &CookTarget,
        cancel: &CancelToken,
        project_dir: Option<&std::path::Path>,
    ) -> Result<(HashMap<NodeId, Vec<Value>>, EngineStats), CookError> {
        let holds = lock(&self.holds).clone();
        let scope = Scope {
            graph,
            holds: &holds,
            own: None,
        };
        self.cook_scope(scope, nodes, target, cancel, project_dir, false)
    }

    /// Cook `nodes` in `scope`. `counted`: the caller has already counted `nodes` in the
    /// token's progress total (a held node cooking from its hold), so each node counts once.
    fn cook_scope(
        &self,
        scope: Scope,
        nodes: &[NodeId],
        target: &CookTarget,
        cancel: &CancelToken,
        project_dir: Option<&Path>,
        counted: bool,
    ) -> Result<(HashMap<NodeId, Vec<Value>>, EngineStats), CookError> {
        let graph = scope.graph;
        let ins = graph.inputs_by_node();
        let order = scope.order(nodes, &ins);
        let keys = self.scope_keys(scope, &ins, &order, target, project_dir);
        // What this cook visits: walk back from the nodes asked for and stop at a result the
        // cache has, or at a held frozen node. A node behind a cached result is not visited,
        // so it does not cook again because its own result has left the cache. The hits are
        // taken now: none can be evicted between this walk and the cook that reads it.
        let mut hits: HashMap<NodeId, Hit> = HashMap::new();
        let mut visit: HashSet<NodeId> = HashSet::new();
        {
            let mut cache = lock(&self.cache);
            let mut stack = nodes.to_vec();
            while let Some(id) = stack.pop() {
                if !visit.insert(id) {
                    continue;
                }
                if let Some(hit) = keys.get(&id).and_then(|k| cache.get(*k)) {
                    hits.insert(id, hit);
                } else if scope.hold(id).is_none() {
                    stack.extend(inputs(&ins, id).iter().map(|w| w.from.node));
                }
            }
        }
        // What the nodes behind those results said when the results were made.
        let mut behind: HashMap<u64, Vec<String>> = HashMap::new();
        for (k, w) in hits.values().flat_map(|h| h.upstream.iter()) {
            behind.entry(*k).or_insert_with(|| w.clone());
        }
        let visited = order.iter().filter(|id| visit.contains(id)).count();
        let already = if counted { nodes.len() } else { 0 };
        cancel.add_total(visited.saturating_sub(already));
        let mut stats = EngineStats::default();
        let mut results: HashMap<NodeId, Vec<Value>> = HashMap::new();
        // Readers left per node: an output is dropped once every node that reads it has
        // cooked, so a full-size build holds only the live frontier, not the whole graph.
        // Only a node that cooks here reads its inputs.
        let mut readers: HashMap<NodeId, usize> = HashMap::new();
        for &id in &order {
            if !visit.contains(&id) || hits.contains_key(&id) || scope.hold(id).is_some() {
                continue;
            }
            for w in inputs(&ins, id) {
                *readers.entry(w.from.node).or_default() += 1;
            }
        }
        // Per visited node, what it and the nodes behind it said: what a reader's cache entry
        // carries as its `upstream`.
        let mut said: HashMap<NodeId, Arc<Said>> = HashMap::new();
        // Frozen nodes whose saved results do not include this target: they cook again, and
        // say so every time (this is not kept with any cached result).
        let missed: Vec<(NodeId, String)> = order
            .iter()
            .filter_map(|&id| {
                let h = scope.hold(id)?;
                let n = graph.nodes.get(&id)?;
                let label = self
                    .registry
                    .schema(&n.type_id)
                    .map_or(n.type_id.as_str(), |s| s.label.as_str());
                h.misses(id, label, target).map(|m| (id, m))
            })
            .collect();

        for id in order {
            let key = keys[&id];
            if !visit.contains(&id) {
                if let Some(warns) = behind.get(&key) {
                    tell(cancel, &mut stats, id, warns.clone());
                }
                continue;
            }
            cancel.check()?;
            let held = scope.hold(id);
            let wires = inputs(&ins, id);
            if let Some(hit) = hits.remove(&id) {
                stats.cache_hits += 1;
                cancel.add_done();
                said.insert(id, with_own(&hit.upstream, key, &hit.warnings));
                tell(cancel, &mut stats, id, hit.warnings);
                results.insert(id, hit.values);
                continue;
            }
            // A frozen node with a saved result at this target gives exactly that.
            if let Some(values) = held.and_then(|h| h.saved_at(target)) {
                stats.cache_hits += 1;
                cancel.add_done();
                said.insert(id, with_own(&Arc::default(), key, &[]));
                results.insert(id, values.clone());
                continue;
            }
            // A frozen node not in the cache cooks from the graph it holds (the same key); that
            // cook counts it done.
            if let Some(h) = held {
                let own = Scope {
                    graph: &h.graph,
                    holds: &h.holds,
                    own: Some(id),
                };
                let (mut out, st) =
                    self.cook_scope(own, &[id], target, cancel, project_dir, true)?;
                stats.cooked += st.cooked;
                stats.cache_hits += st.cache_hits;
                stats.timings.extend(st.timings);
                let own = st.warnings.iter().find(|(n, _)| *n == id);
                let own = own.map(|(_, w)| w.as_slice()).unwrap_or_default();
                said.insert(id, with_own(&Arc::default(), key, own));
                stats.warnings.extend(st.warnings);
                results.insert(id, out.remove(&id).unwrap_or_default());
                continue;
            }
            let n = graph.nodes.get(&id).ok_or(CookError::MissingNode(id))?;
            let imp = self
                .registry
                .get(&n.type_id)
                .ok_or_else(|| CookError::UnknownType(n.type_id.clone()))?;
            let schema = imp.schema();

            // Gather inputs, coercing Height → Mask where allowed.
            let mut inputs: Vec<Option<Value>> = vec![None; schema.inputs.len()];
            for w in wires {
                let pin = w.to.pin as usize;
                if pin >= inputs.len() {
                    return Err(CookError::Node(format!(
                        "{} has no input {} (a wire in the file points past its inputs)",
                        schema.label,
                        pin + 1
                    )));
                }
                let up = results
                    .get(&w.from.node)
                    .and_then(|v| v.get(w.from.pin as usize))
                    .cloned();
                if let Some(v) = up {
                    let want = &schema.inputs[pin];
                    let wrong = || CookError::WrongType(want.name.clone());
                    if !want.accepts(v.kind()) {
                        return Err(wrong());
                    }
                    // A Mask into a Height input that takes one stays as it is.
                    inputs[pin] = Some(
                        if want.takes_mask && v.kind() == crate::field::DataKind::Mask {
                            v
                        } else {
                            v.coerce(want.kind).ok_or_else(wrong)?
                        },
                    );
                }
            }
            for (i, pin) in schema.inputs.iter().enumerate() {
                if !pin.optional && inputs[i].is_none() {
                    return Err(CookError::MissingInput(pin.name.clone()));
                }
            }

            // The node sees only its own inputs; the engine applies its Effect mask after.
            let effect = schema.effect_mask_pin().and_then(|i| inputs[i].clone());
            let inputs = &inputs[..schema.own_inputs()];
            let bypassed = graph.is_bypassed(id);
            cancel.set_current(id.0);
            let t0 = Instant::now();
            let (node_cancel, raised) = cancel.collecting();
            let values = if bypassed {
                bypass(schema, inputs, target)
            } else {
                let params = schema.normalise_params(&n.params);
                let ctx = CookCtx {
                    w: target.w,
                    h: target.h,
                    extent: target.extent,
                    cancel: &node_cancel,
                    backend: self.backend.as_ref(),
                    project_dir,
                };
                let made = cook_guarded(&schema.label, || imp.cook(&ctx, inputs, &params))?;
                match &effect {
                    Some(m) => effect_blend(schema, inputs, made, m)?,
                    None => made,
                }
            };
            stats.timings.push((id, t0.elapsed()));
            stats.cooked += 1;
            let pinned = self.pinned();
            let warns = std::mem::take(&mut *lock(&raised));
            if !warns.is_empty() {
                stats.warnings.push((id, warns.clone()));
            }
            let upstream = upstream_of(wires, &said);
            said.insert(id, with_own(&upstream, key, &warns));
            lock(&self.cache).insert(
                key,
                values.clone(),
                warns,
                upstream,
                self.budget_bytes,
                &pinned,
            );
            results.insert(id, values);
            cancel.add_done();
            release_inputs(wires, nodes, &mut readers, &mut results);
        }
        for (id, m) in missed {
            cancel.warn(m.clone());
            match stats.warnings.iter_mut().find(|(n, _)| *n == id) {
                Some((_, w)) if w.contains(&m) => {}
                Some((_, w)) => w.push(m),
                None => stats.warnings.push((id, vec![m])),
            }
        }
        results.retain(|id, _| nodes.contains(id));
        Ok((results, stats))
    }
}

/// Report what node `id` said when its result was made, to the token and the stats.
fn tell(cancel: &CancelToken, stats: &mut EngineStats, id: NodeId, warns: Vec<String>) {
    if warns.is_empty() {
        return;
    }
    for w in &warns {
        cancel.warn(w.clone());
    }
    stats.warnings.push((id, warns));
}

/// What a node's inputs, and the nodes behind them, said: each key once.
fn upstream_of(wires: &[Wire], said: &HashMap<NodeId, Arc<Said>>) -> Arc<Said> {
    let mut out = Said::new();
    for (k, w) in wires
        .iter()
        .filter_map(|w| said.get(&w.from.node))
        .flat_map(|s| s.iter())
    {
        if !out.iter().any(|(o, _)| o == k) {
            out.push((*k, w.clone()));
        }
    }
    Arc::new(out)
}

/// `upstream` followed by a node's own warnings (`upstream` itself when it said nothing).
fn with_own(upstream: &Arc<Said>, key: u64, warns: &[String]) -> Arc<Said> {
    if warns.is_empty() {
        return upstream.clone();
    }
    let mut all = Said::clone(upstream);
    all.push((key, warns.to_vec()));
    Arc::new(all)
}

/// Run one node's cook, turning a panic inside it (a bug: an index out of range, an
/// unexpected size) into an error for that node, so the cook thread carries on and the app
/// shows the node as failed instead of losing every later cook.
fn cook_guarded(
    label: &str,
    cook: impl FnOnce() -> Result<Vec<Value>, CookError>,
) -> Result<Vec<Value>, CookError> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(cook)).unwrap_or_else(|payload| {
        let why = payload
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| payload.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "no details".into());
        Err(CookError::Node(format!(
            "{label} stopped with an internal error ({why}). This is a bug in Tír; the rest \
             of the graph still works."
        )))
    })
}

/// Size and modification time of the file `path` names in `dir`, appended to `out` with the
/// path, when it is a file there: a node reading it cooks again once it changes. A path that
/// is absolute or names no file adds nothing (the node reports that itself when it cooks).
fn file_identity(dir: &Path, path: &str, out: &mut Vec<u8>) {
    let rel = Path::new(path);
    if path.is_empty() || rel.is_absolute() || rel.has_root() {
        return;
    }
    let full = dir.join(rel);
    let Ok(meta) = std::fs::metadata(&full) else {
        return;
    };
    if !meta.is_file() {
        return;
    }
    out.extend_from_slice(full.to_string_lossy().as_bytes());
    out.push(0);
    out.extend_from_slice(&meta.len().to_le_bytes());
    let since = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok());
    if let Some(d) = since {
        out.extend_from_slice(&d.as_secs().to_le_bytes());
        out.extend_from_slice(&d.subsec_nanos().to_le_bytes());
    }
}

/// A node with input `wires` has cooked: drop each input whose last reader it was (never a
/// requested node).
fn release_inputs(
    wires: &[Wire],
    keep: &[NodeId],
    readers: &mut HashMap<NodeId, usize>,
    results: &mut HashMap<NodeId, Vec<Value>>,
) {
    for w in wires {
        let from = w.from.node;
        if let Some(n) = readers.get_mut(&from) {
            *n -= 1;
            if *n == 0 && !keep.contains(&from) {
                results.remove(&from);
            }
        }
    }
}

/// Apply a node's Effect mask `m` (clamped to 0..1, pointwise) to what the node made.
///
/// Each Height output is blended back towards the node's first Height input, `a + (b - a) * m`,
/// in the order Layer With Mask uses, so 0 gives the land it was given and 1 what the node made.
/// Each Mask output marked as a description of the change (deposits, wear, scree, lakes) is
/// multiplied by `m`, so it reports no change where the mask kept the land as it was. Other
/// outputs describe the land rather than the node's action (Erosion's flow is where water
/// gathers on the land it was given) and are left as the node made them.
fn effect_blend(
    schema: &crate::schema::NodeSchema,
    inputs: &[Option<Value>],
    values: Vec<Value>,
    m: &Value,
) -> Result<Vec<Value>, CookError> {
    use crate::field::DataKind;
    let land = schema
        .inputs
        .iter()
        .zip(inputs)
        .find(|(p, _)| p.kind == DataKind::Height)
        .and_then(|(_, v)| v.as_ref())
        .and_then(Value::field);
    let (Some(a), Some(m)) = (land, m.field()) else {
        return Ok(values);
    };
    let size = |f: &crate::field::Field| (f.w, f.h);
    let wrong_size = || CookError::Node("The effect mask is not the same size as the land.".into());
    values
        .into_iter()
        .zip(&schema.outputs)
        .map(|(v, pin)| match v {
            Value::Height(b) => {
                if size(&b) != size(a) || size(m) != size(a) {
                    return Err(wrong_size());
                }
                let mut out = Arc::unwrap_or_clone(b);
                for ((o, &a), &m) in out.data.iter_mut().zip(&a.data).zip(&m.data) {
                    *o = a + (*o - a) * m.clamp(0.0, 1.0);
                }
                Ok(Value::Height(Arc::new(out)))
            }
            Value::Mask(b) if pin.follows_effect_mask => {
                if size(&b) != size(m) {
                    return Err(wrong_size());
                }
                let mut out = Arc::unwrap_or_clone(b);
                for (o, &m) in out.data.iter_mut().zip(&m.data) {
                    *o *= m.clamp(0.0, 1.0);
                }
                Ok(Value::Mask(Arc::new(out)))
            }
            other => Ok(other),
        })
        .collect()
}

/// Bypass passes the first input of each output's kind straight through, to every output; a
/// Mask output also takes a Height, scaled to 0..1 over its own range as it was before project
/// format 2 (a bypassed Slope Mask shows the land, lowest black and highest white; a bypassed
/// Normalize's Mask output is its input as a mask), not clamped as a wire does. Outputs with no
/// matching input become flat fields.
fn bypass(
    schema: &crate::schema::NodeSchema,
    inputs: &[Option<Value>],
    target: &CookTarget,
) -> Vec<Value> {
    use crate::field::{ColourField, DataKind, DirectionField, Field};
    schema
        .outputs
        .iter()
        .map(|out| {
            inputs
                .iter()
                .flatten()
                .find(|v| {
                    v.kind() == out.kind
                        || (out.kind == DataKind::Mask && v.kind() == DataKind::Height)
                })
                .cloned()
                .and_then(|v| match v {
                    Value::Height(f) if out.kind == DataKind::Mask => {
                        Some(Value::Mask(Arc::new(f.normalised())))
                    }
                    v => v.coerce(out.kind),
                })
                .unwrap_or_else(|| match out.kind {
                    DataKind::Height => {
                        Value::Height(Arc::new(Field::new(target.w, target.h, target.extent)))
                    }
                    DataKind::Mask => {
                        Value::Mask(Arc::new(Field::new(target.w, target.h, target.extent)))
                    }
                    DataKind::Colour => Value::Colour(Arc::new(ColourField::new(
                        target.w,
                        target.h,
                        target.extent,
                    ))),
                    DataKind::Direction => Value::Direction(Arc::new(DirectionField::new(
                        target.w,
                        target.h,
                        target.extent,
                    ))),
                })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::field::{DataKind, Field};
    use crate::graph::PinRef;
    use crate::node::NodeImpl;
    use crate::schema::{NodeSchema, ParamSchema, ParamValue, Params, PinSchema, Unit};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Const {
        schema: NodeSchema,
        cooks: Arc<AtomicUsize>,
    }
    impl NodeImpl for Const {
        fn schema(&self) -> &NodeSchema {
            &self.schema
        }
        fn cook(
            &self,
            ctx: &CookCtx,
            _: &[Option<Value>],
            p: &Params,
        ) -> Result<Vec<Value>, CookError> {
            self.cooks.fetch_add(1, Ordering::SeqCst);
            // A cook that fails at one size, for the tests of what a save keeps.
            if (ctx.w, ctx.h) == (3, 7) {
                return Err(CookError::Node("Const cannot cook at 3 × 7".into()));
            }
            let v = p["v"].as_f32();
            Ok(vec![Value::Height(Arc::new(Field::from_fn(
                ctx.w,
                ctx.h,
                ctx.extent,
                |_, _| v,
            )))])
        }
    }
    struct Add {
        schema: NodeSchema,
        cooks: Arc<AtomicUsize>,
    }
    impl NodeImpl for Add {
        fn schema(&self) -> &NodeSchema {
            &self.schema
        }
        fn cook(
            &self,
            ctx: &CookCtx,
            i: &[Option<Value>],
            _: &Params,
        ) -> Result<Vec<Value>, CookError> {
            self.cooks.fetch_add(1, Ordering::SeqCst);
            for _ in 0..1000 {
                ctx.cancel.check()?;
            }
            let a = i[0].as_ref().unwrap().field().unwrap();
            let b = i[1].as_ref().unwrap().field().unwrap();
            Ok(vec![Value::Height(Arc::new(Field::from_fn(
                ctx.w,
                ctx.h,
                ctx.extent,
                |x, y| a.get(x, y) + b.get(x, y),
            )))])
        }
    }

    fn setup() -> (
        Engine,
        Graph,
        NodeId,
        NodeId,
        NodeId,
        Arc<AtomicUsize>,
        Arc<AtomicUsize>,
    ) {
        let cc = Arc::new(AtomicUsize::new(0));
        let ac = Arc::new(AtomicUsize::new(0));
        let mut reg = Registry::new();
        reg.register(Const {
            schema: NodeSchema::new("const", "Const", "Test", "")
                .output(PinSchema::new("out", DataKind::Height))
                .param(ParamSchema::float(
                    "v",
                    "v",
                    "",
                    Unit::Metres,
                    -1e9,
                    1e9,
                    1.0,
                )),
            cooks: cc.clone(),
        });
        reg.register(Add {
            schema: NodeSchema::new("add", "Add", "Test", "")
                .input(PinSchema::new("a", DataKind::Height))
                .input(PinSchema::new("b", DataKind::Height))
                .output(PinSchema::new("out", DataKind::Height)),
            cooks: ac.clone(),
        });
        let engine = Engine::new(Arc::new(reg));
        let mut g = Graph::new();
        let a = g.add_node(
            "const",
            Params::from([("v".to_string(), ParamValue::Float(2.0))]),
            [0.0; 2],
        );
        let b = g.add_node(
            "const",
            Params::from([("v".to_string(), ParamValue::Float(3.0))]),
            [0.0; 2],
        );
        let s = g.add_node("add", Params::new(), [0.0; 2]);
        g.connect(PinRef { node: a, pin: 0 }, PinRef { node: s, pin: 0 })
            .unwrap();
        g.connect(PinRef { node: b, pin: 0 }, PinRef { node: s, pin: 1 })
            .unwrap();
        (engine, g, a, b, s, cc, ac)
    }

    #[test]
    fn only_dirty_ancestors_recook() {
        let (engine, mut g, a, _b, s, cc, ac) = setup();
        let t = CookTarget::square(8, Extent::square(8.0));
        let tok = CancelToken::new();
        let (v, st) = engine.cook(&g, s, &t, &tok, None).unwrap();
        assert_eq!(v[0].field().unwrap().get(0, 0), 5.0);
        assert_eq!((st.cooked, st.cache_hits), (3, 0));
        // Same graph: s is in the cache, so a and b are not visited.
        let (_, st) = engine.cook(&g, s, &t, &tok, None).unwrap();
        assert_eq!((st.cooked, st.cache_hits), (0, 1));
        // Change a: a and s recook, b hits.
        g.node_mut(a)
            .unwrap()
            .params
            .insert("v".into(), ParamValue::Float(10.0));
        let (v, st) = engine.cook(&g, s, &t, &tok, None).unwrap();
        assert_eq!(v[0].field().unwrap().get(0, 0), 13.0);
        assert_eq!((st.cooked, st.cache_hits), (2, 1));
        assert_eq!(cc.load(Ordering::SeqCst), 3);
        assert_eq!(ac.load(Ordering::SeqCst), 2);
        // Different resolution: everything recooks.
        let t2 = CookTarget::square(4, Extent::square(8.0));
        let (_, st) = engine.cook(&g, s, &t2, &tok, None).unwrap();
        assert_eq!(st.cooked, 3);
    }

    #[test]
    fn cook_nodes_shares_ancestors_without_the_cache() {
        let (mut engine, g, a, b, s, cc, ac) = setup();
        engine.budget_bytes = 0; // nothing survives in the cache between cooks
        let t = CookTarget::square(8, Extent::square(8.0));
        let (out, st) = engine
            .cook_nodes(&g, &[s, a, b], &t, &CancelToken::new(), None)
            .unwrap();
        assert_eq!(st.cooked, 3);
        assert_eq!(
            (cc.load(Ordering::SeqCst), ac.load(Ordering::SeqCst)),
            (2, 1)
        );
        assert_eq!(out.len(), 3);
        assert_eq!(out[&s][0].field().unwrap().get(0, 0), 5.0);
        assert_eq!(out[&a][0].field().unwrap().get(0, 0), 2.0);
        assert_eq!(out[&b][0].field().unwrap().get(0, 0), 3.0);
    }

    #[test]
    fn cancellation_stops_the_cook() {
        let (engine, g, _, _, s, _, _) = setup();
        let t = CookTarget::square(8, Extent::square(8.0));
        let tok = CancelToken::new();
        tok.cancel();
        assert_eq!(
            engine.cook(&g, s, &t, &tok, None).unwrap_err(),
            CookError::Cancelled
        );
    }

    #[test]
    fn a_cook_reports_nodes_done_out_of_total() {
        let (engine, g, _, _, s, _, _) = setup();
        let t = CookTarget::square(8, Extent::square(8.0));
        let tok = CancelToken::new();
        assert_eq!(tok.progress(), (0, 0));
        engine.cook(&g, s, &t, &tok, None).unwrap();
        assert_eq!(tok.progress(), (3, 3));
        // A second cook finds s in the cache and counts only the node it visits.
        engine.cook(&g, s, &t, &tok, None).unwrap();
        assert_eq!(tok.progress(), (4, 4));
    }

    #[test]
    fn bypass_passes_input_through() {
        let (engine, mut g, a, _, s, _, _) = setup();
        g.node_mut(s).unwrap().bypass = true;
        let t = CookTarget::square(8, Extent::square(8.0));
        let (v, _) = engine.cook(&g, s, &t, &CancelToken::new(), None).unwrap();
        assert_eq!(v[0].field().unwrap().get(0, 0), 2.0);
        let _ = a;
    }

    #[test]
    fn a_bypassed_height_to_mask_node_passes_the_height_scaled_to_its_range() {
        let schema = NodeSchema::new("slope", "Slope", "Test", "")
            .input(PinSchema::new("height", DataKind::Height))
            .output(PinSchema::new("mask", DataKind::Mask));
        let t = CookTarget::square(4, Extent::square(4.0));
        // Heights in metres: 100 m … 400 m.
        let land = Field::from_fn(4, 4, t.extent, |x, _| 100.0 * (x + 1) as f32);
        let out = bypass(&schema, &[Some(Value::Height(Arc::new(land.clone())))], &t);
        assert_eq!(out[0].kind(), DataKind::Mask);
        assert_eq!(out[0].field().unwrap().data, land.normalised().data);
        let row: Vec<f32> = (0..4).map(|x| out[0].field().unwrap().get(x, 0)).collect();
        assert_eq!(row, vec![0.0, 1.0 / 3.0, 2.0 / 3.0, 1.0]);
    }

    #[test]
    fn a_bypassed_node_passes_its_height_to_every_output() {
        let t = CookTarget::square(4, Extent::square(4.0));
        let land = Field::from_fn(4, 4, t.extent, |x, _| 100.0 * (x + 1) as f32);
        let input = [Some(Value::Height(Arc::new(land.clone())))];
        // Normalize's shape: the height as it is, then the height as a mask.
        let normalize = NodeSchema::new("normalize", "Normalize", "Test", "")
            .input(PinSchema::new("height", DataKind::Height))
            .output(PinSchema::new("height", DataKind::Height))
            .output(PinSchema::new("mask", DataKind::Mask));
        let out = bypass(&normalize, &input, &t);
        assert_eq!(out[0].kind(), DataKind::Height);
        assert_eq!(out[0].field().unwrap().data, land.data);
        assert_eq!(out[1].kind(), DataKind::Mask);
        assert_eq!(out[1].field().unwrap().data, land.normalised().data);
        // Two Mask outputs: both filled, neither flat.
        let two = NodeSchema::new("two", "Two", "Test", "")
            .input(PinSchema::new("height", DataKind::Height))
            .output(PinSchema::new("a", DataKind::Mask))
            .output(PinSchema::new("b", DataKind::Mask));
        let out = bypass(&two, &input, &t);
        assert_eq!(out.len(), 2);
        for v in &out {
            assert_eq!(v.kind(), DataKind::Mask);
            assert_eq!(v.field().unwrap().data, land.normalised().data);
        }
    }

    #[test]
    fn a_hidden_group_cooks_as_if_its_nodes_were_bypassed() {
        let (engine, g, _, _, s, _, _) = setup();
        let t = CookTarget::square(8, Extent::square(8.0));
        let cook = |g: &Graph| {
            let (v, _) = engine.cook(g, s, &t, &CancelToken::new(), None).unwrap();
            v[0].field().unwrap().get(0, 0)
        };
        let mut grouped = g.clone();
        let gid = grouped.next_group_id();
        grouped
            .create_group(crate::Group::new(gid, "Sum", [s]))
            .unwrap();
        let shown = cook(&grouped);
        assert_eq!(shown, cook(&g), "grouping changes nothing");
        assert_eq!(
            engine.keys(&grouped, s, &t, None),
            engine.keys(&g, s, &t, None)
        );
        grouped.groups.get_mut(&gid).unwrap().hidden = true;
        let mut bypassed = g.clone();
        bypassed.node_mut(s).unwrap().bypass = true;
        assert!(grouped.is_bypassed(s) && !grouped.nodes[&s].bypass);
        assert_eq!(cook(&grouped), cook(&bypassed));
        assert_ne!(cook(&grouped), shown);
        assert_eq!(
            engine.keys(&grouped, s, &t, None),
            engine.keys(&bypassed, s, &t, None)
        );
    }

    #[test]
    fn missing_required_input_is_an_error() {
        let (engine, mut g, _, _, s, _, _) = setup();
        g.disconnect(PinRef { node: s, pin: 1 }).unwrap();
        let t = CookTarget::square(8, Extent::square(8.0));
        assert_eq!(
            engine
                .cook(&g, s, &t, &CancelToken::new(), None)
                .unwrap_err(),
            CookError::MissingInput("b".into())
        );
    }

    fn set_v(g: &mut Graph, id: NodeId, v: f32) {
        g.node_mut(id)
            .unwrap()
            .params
            .insert("v".into(), ParamValue::Float(v));
    }

    fn data(v: &[Value]) -> Vec<u32> {
        v[0].field()
            .unwrap()
            .data
            .iter()
            .map(|x| x.to_bits())
            .collect()
    }

    #[test]
    fn a_frozen_node_holds_its_result_while_upstream_changes_until_unfrozen() {
        let (mut engine, mut g, a, b, s, cc, ac) = setup();
        let t = CookTarget::square(8, Extent::square(8.0));
        let tok = CancelToken::new();
        let (before, _) = engine.cook(&g, s, &t, &tok, None).unwrap();
        g.node_mut(s).unwrap().frozen = true;
        engine.sync_frozen(&g);
        assert!(engine.is_held(s));
        let cooks = (cc.load(Ordering::SeqCst), ac.load(Ordering::SeqCst));
        // Freezing changes no key: nothing cooks again.
        let (v, st) = engine.cook(&g, s, &t, &tok, None).unwrap();
        assert_eq!((st.cooked, data(&v)), (0, data(&before)));
        // Upstream edits: the frozen node keeps its result, and nothing upstream cooks.
        for x in [10.0, 20.0, 30.0] {
            set_v(&mut g, a, x);
            let (v, st) = engine.cook(&g, s, &t, &tok, None).unwrap();
            assert_eq!(data(&v), data(&before), "held at {x}");
            assert_eq!(st.cooked, 0);
        }
        assert_eq!(
            (cc.load(Ordering::SeqCst), ac.load(Ordering::SeqCst)),
            cooks
        );
        // Under cache pressure (room for one field) its entry stays: still no cook.
        engine.budget_bytes = 8 * 8 * 4;
        for x in [1.0, 2.0, 3.0] {
            set_v(&mut g, b, x);
            engine.cook(&g, b, &t, &tok, None).unwrap();
        }
        let (v, st) = engine.cook(&g, s, &t, &tok, None).unwrap();
        assert_eq!((st.cooked, data(&v)), (0, data(&before)));
        assert_eq!(ac.load(Ordering::SeqCst), cooks.1, "never recooked");
        // Unfrozen, it cooks the new inputs: 30 + 3.
        g.node_mut(s).unwrap().frozen = false;
        engine.sync_frozen(&g);
        assert!(!engine.is_held(s));
        let (v, _) = engine.cook(&g, s, &t, &tok, None).unwrap();
        assert_eq!(v[0].field().unwrap().get(0, 0), 33.0);
    }

    #[test]
    fn a_frozen_node_cooks_from_what_it_holds_at_any_size_and_after_a_cleared_cache() {
        let (engine, mut g, a, b, s, _, _) = setup();
        let t = CookTarget::square(8, Extent::square(8.0));
        let tok = CancelToken::new();
        g.node_mut(s).unwrap().frozen = true;
        engine.sync_frozen(&g);
        set_v(&mut g, a, 10.0);
        // Never cooked before the edit, at two sizes, and again with the cache cleared: 2 + 3.
        for res in [8, 4, 8] {
            let tr = CookTarget::square(res, Extent::square(8.0));
            let (v, _) = engine.cook(&g, s, &tr, &tok, None).unwrap();
            assert_eq!(v[0].field().unwrap().get(0, 0), 5.0, "at {res}");
            engine.clear_cache();
        }
        // Nodes downstream key off the held key: a's edit does not reach them.
        let d = g.add_node("add", Params::new(), [0.0; 2]);
        g.connect(PinRef { node: s, pin: 0 }, PinRef { node: d, pin: 0 })
            .unwrap();
        g.connect(PinRef { node: a, pin: 0 }, PinRef { node: d, pin: 1 })
            .unwrap();
        let k = engine.keys(&g, d, &t, None);
        assert!(!k.contains_key(&b), "nothing upstream of the frozen node");
        set_v(&mut g, a, 11.0);
        let k2 = engine.keys(&g, d, &t, None);
        assert_eq!(k[&s], k2[&s]);
        assert_ne!(k[&d], k2[&d], "d reads a directly too");
        let (v, _) = engine.cook(&g, d, &t, &tok, None).unwrap();
        assert_eq!(v[0].field().unwrap().get(0, 0), 16.0);
    }

    #[test]
    fn a_frozen_node_without_a_hold_cooks_normally_then_holds_from_the_next_sync() {
        // As after reopening a project: frozen in the file, nothing held yet.
        let (engine, mut g, a, _, s, _, _) = setup();
        let t = CookTarget::square(8, Extent::square(8.0));
        let tok = CancelToken::new();
        g.node_mut(s).unwrap().frozen = true;
        set_v(&mut g, a, 4.0);
        let (v, _) = engine.cook(&g, s, &t, &tok, None).unwrap();
        assert_eq!(v[0].field().unwrap().get(0, 0), 7.0, "cooks as it is");
        engine.sync_frozen(&g);
        set_v(&mut g, a, 9.0);
        let (v, _) = engine.cook(&g, s, &t, &tok, None).unwrap();
        assert_eq!(v[0].field().unwrap().get(0, 0), 7.0, "then holds");
        // Unfrozen graphs key exactly as before (goldens rely on it).
        let (fresh, mut plain, ..) = setup();
        let (with_holds, ..) = setup();
        plain.node_mut(s).unwrap().frozen = false;
        with_holds.sync_frozen(&plain);
        assert_eq!(
            fresh.keys(&plain, s, &t, None),
            with_holds.keys(&plain, s, &t, None)
        );
    }

    #[test]
    fn only_true_frozen_results_are_given_for_saving_and_a_failed_size_keeps_the_rest() {
        use HoldEvent::Frozen;
        let (engine, mut g, a, _, s, _, ac) = setup();
        let e = Extent::square(8.0);
        let (t8, t4, t3) = (
            CookTarget::square(8, e),
            CookTarget::square(4, e),
            CookTarget {
                w: 3,
                h: 7,
                extent: e,
            },
        );
        let big = CookTarget::square(2100, e);
        let tok = CancelToken::new();
        g.node_mut(s).unwrap().frozen = true;
        engine.sync_frozen_after(&g, &[Frozen(s, HoldStep::Edit)]);
        set_v(&mut g, a, 10.0);
        // Frozen this session: a size that fails is left out, the others are kept.
        let (got, failed) = engine.held_results(&g, s, &[t8, t3, t4], &tok, None);
        let sizes: Vec<u32> = got.iter().map(|r| r.target.w).collect();
        assert_eq!(sizes, [8, 4]);
        assert_eq!(failed.len(), 1);
        assert!(failed[0].starts_with("3 × 7: "), "{failed:?}");

        // Reopened with results at 8 (and a large one): exactly those come back, untouched and
        // without a cook, whatever else is asked for; 4 is never saved as if it were frozen.
        let big_result = FrozenResult {
            target: big,
            values: vec![Value::Height(Arc::new(Field::from_fn(
                2100,
                2100,
                e,
                |_, _| 5.0,
            )))],
        };
        let map = BTreeMap::from([(s, vec![got[0].clone(), big_result])]);
        let (opened, ..) = setup();
        opened.restore_frozen(&g, &map);
        opened.sync_frozen(&g);
        opened.cook(&g, s, &t4, &tok, None).unwrap();
        let adds = ac.load(Ordering::SeqCst);
        let (back, failed) = opened.held_results(&g, s, &[t4, t8], &tok, None);
        assert!(failed.is_empty());
        assert_eq!(ac.load(Ordering::SeqCst), adds, "nothing cooked");
        let sizes: Vec<u32> = back.iter().map(|r| r.target.w).collect();
        assert_eq!(sizes, [8, 2100]);
        assert_eq!(data(&back[0].values), data(&got[0].values));

        // Frozen when the project opened, with no saved result: nothing to save as frozen.
        let (plain, ..) = setup();
        plain.sync_frozen(&g);
        assert!(plain.is_held(s));
        assert!(plain.held_results(&g, s, &[t8], &tok, None).0.is_empty());

        // A node frozen this session on top of one that would cook again at 4: kept at 8 only.
        let d = g.add_node("add", Params::new(), [0.0; 2]);
        g.connect(PinRef { node: s, pin: 0 }, PinRef { node: d, pin: 0 })
            .unwrap();
        g.connect(PinRef { node: a, pin: 0 }, PinRef { node: d, pin: 1 })
            .unwrap();
        opened.sync_frozen(&g);
        g.node_mut(d).unwrap().frozen = true;
        opened.sync_frozen_after(&g, &[Frozen(d, HoldStep::Edit)]);
        let (got, _) = opened.held_results(&g, d, &[t8, t4], &tok, None);
        let sizes: Vec<u32> = got.iter().map(|r| r.target.w).collect();
        assert_eq!(sizes, [8]);
        assert_eq!(got[0].values[0].field().unwrap().get(0, 0), 15.0);
    }

    #[test]
    fn a_saved_frozen_result_comes_back_exactly_at_its_size_and_elsewhere_cooks_again_saying_so() {
        use HoldEvent::{Frozen, Unfrozen};
        let (engine, mut g, a, _, s, _, ac) = setup();
        let (t8, t4) = (
            CookTarget::square(8, Extent::square(8.0)),
            CookTarget::square(4, Extent::square(8.0)),
        );
        let tok = CancelToken::new();
        g.node_mut(s).unwrap().frozen = true;
        engine.sync_frozen_after(&g, &[Frozen(s, HoldStep::Edit)]);
        set_v(&mut g, a, 10.0);
        let (saved, failed) = engine.held_results(&g, s, &[t8], &tok, None);
        assert!(failed.is_empty());
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].values[0].field().unwrap().get(0, 0), 5.0);
        assert!(engine.held_results(&g, a, &[t8], &tok, None).0.is_empty());

        // A fresh engine, as after reopening: the saved result comes back bit for bit.
        let (fresh, ..) = setup();
        let map = BTreeMap::from([(s, saved.clone())]);
        fresh.restore_frozen(&g, &map);
        fresh.sync_frozen(&g);
        assert!(fresh.is_held(s));
        let adds = ac.load(Ordering::SeqCst);
        let (v, st) = fresh.cook(&g, s, &t8, &tok, None).unwrap();
        assert_eq!(data(&v), data(&saved[0].values));
        assert!(st.warnings.is_empty());
        assert_eq!(st.cooked, 0, "nothing cooks for it");
        assert_eq!(ac.load(Ordering::SeqCst), adds);
        // The same content keys the same, so downstream caches stay good across reopens.
        let (again, ..) = setup();
        again.restore_frozen(&g, &map);
        assert_eq!(fresh.keys(&g, s, &t8, None), again.keys(&g, s, &t8, None));

        // Another size cooks again from the project as opened (a = 10), and says so.
        let tok4 = CancelToken::new();
        let (v, st) = fresh.cook(&g, s, &t4, &tok4, None).unwrap();
        assert_eq!(v[0].field().unwrap().get(0, 0), 13.0);
        let said = &st.warnings.iter().find(|(n, _)| *n == s).unwrap().1[0];
        assert!(
            said.starts_with(&format!("Add (node {}) is frozen", s.0)),
            "{said}"
        );
        assert!(said.contains("4 × 4") && said.contains("8 × 8"), "{said}");
        assert_eq!(tok4.warnings(), vec![said.clone()]);
        // A different area at the same size says that instead.
        let elsewhere = CookTarget::square(8, Extent::square(16.0));
        let (_, st) = fresh.cook(&g, s, &elsewhere, &tok, None).unwrap();
        assert!(st.warnings[0].1[0].contains("different area"));

        // Undoing an unfreeze gives back the saved result too.
        g.node_mut(s).unwrap().frozen = false;
        fresh.sync_frozen_after(&g, &[Unfrozen(s, HoldStep::Edit)]);
        let (v, _) = fresh.cook(&g, s, &t8, &tok, None).unwrap();
        assert_eq!(v[0].field().unwrap().get(0, 0), 13.0);
        g.node_mut(s).unwrap().frozen = true;
        fresh.sync_frozen_after(&g, &[Frozen(s, HoldStep::Undo)]);
        let (v, _) = fresh.cook(&g, s, &t8, &tok, None).unwrap();
        assert_eq!(data(&v), data(&saved[0].values));

        // A result of the wrong size is never given back: the node is held as usual instead.
        let wrong = FrozenResult {
            target: t4,
            values: saved[0].values.clone(),
        };
        assert!(!wrong.fits());
        let (odd, ..) = setup();
        odd.restore_frozen(&g, &BTreeMap::from([(s, vec![wrong])]));
        assert!(!odd.is_held(s));
        let (v, _) = odd.cook(&g, s, &t4, &tok, None).unwrap();
        assert_eq!(v[0].field().unwrap().get(0, 0), 13.0);
    }

    #[test]
    fn an_undone_unfreeze_gets_its_hold_back_until_the_holds_are_cleared() {
        use HoldEvent::{Frozen, Unfrozen};
        let (engine, mut g, a, _, s, _, _) = setup();
        let t = CookTarget::square(8, Extent::square(8.0));
        let tok = CancelToken::new();
        let at_0 = |g: &Graph| {
            engine.cook(g, s, &t, &tok, None).unwrap().0[0]
                .field()
                .unwrap()
                .get(0, 0)
        };
        let freeze = |g: &mut Graph, on: bool, e: HoldEvent| {
            g.node_mut(s).unwrap().frozen = on;
            engine.sync_frozen_after(g, &[e]);
        };
        freeze(&mut g, true, Frozen(s, HoldStep::Edit));
        set_v(&mut g, a, 10.0);
        freeze(&mut g, false, Unfrozen(s, HoldStep::Edit));
        assert_eq!(at_0(&g), 13.0);
        freeze(&mut g, true, Frozen(s, HoldStep::Undo));
        assert_eq!(at_0(&g), 5.0, "the hold the unfreeze let go");
        freeze(&mut g, false, Unfrozen(s, HoldStep::Redo));
        engine.clear_holds();
        freeze(&mut g, true, Frozen(s, HoldStep::Undo));
        assert_eq!(at_0(&g), 13.0, "nothing kept after clear_holds");
    }

    #[test]
    fn a_frozen_node_pins_only_its_recent_preview_sized_results() {
        let (mut engine, mut g, _, b, s, _, _) = setup();
        let tok = CancelToken::new();
        let at = |w: u32, h: u32| CookTarget {
            w,
            h,
            extent: Extent::square(8.0),
        };
        g.node_mut(s).unwrap().frozen = true;
        engine.sync_frozen(&g);
        let (build, preview) = (at(4096, 1), at(8, 8));
        let (want, _) = engine.cook(&g, s, &build, &tok, None).unwrap();
        engine.cook(&g, s, &preview, &tok, None).unwrap();
        // Room for one build-sized field: other cooks push the build's result out.
        engine.budget_bytes = 4096 * 4 + 1000;
        for x in [1.0, 2.0, 3.0] {
            set_v(&mut g, b, x);
            engine.cook(&g, b, &build, &tok, None).unwrap();
        }
        let (_, st) = engine.cook(&g, s, &preview, &tok, None).unwrap();
        assert_eq!(st.cooked, 0, "the preview stays pinned");
        let (v, st) = engine.cook(&g, s, &build, &tok, None).unwrap();
        assert!(st.cooked > 0, "the build's result was let go");
        assert_eq!(data(&v), data(&want), "and cooks again the same");
        // Of many preview sizes, only the most recent few stay.
        engine.clear_cache();
        engine.budget_bytes = 0;
        for res in 2..=6 {
            engine.cook(&g, s, &at(res, res), &tok, None).unwrap();
        }
        let (_, newest) = engine.cook(&g, s, &at(5, 5), &tok, None).unwrap();
        let (_, oldest) = engine.cook(&g, s, &at(2, 2), &tok, None).unwrap();
        assert_eq!(newest.cooked, 0);
        assert!(oldest.cooked > 0);
    }

    #[test]
    fn nested_freezes_keep_each_held_result() {
        let (engine, mut g, a, b, s, _, _) = setup();
        let t = CookTarget::square(8, Extent::square(8.0));
        let tok = CancelToken::new();
        // d = s + b, with s frozen at 2 + 3 first; then a and b change and d is frozen too.
        let d = g.add_node("add", Params::new(), [0.0; 2]);
        g.connect(PinRef { node: s, pin: 0 }, PinRef { node: d, pin: 0 })
            .unwrap();
        g.connect(PinRef { node: b, pin: 0 }, PinRef { node: d, pin: 1 })
            .unwrap();
        g.node_mut(s).unwrap().frozen = true;
        engine.sync_frozen(&g);
        set_v(&mut g, a, 100.0);
        set_v(&mut g, b, 1.0);
        g.node_mut(d).unwrap().frozen = true;
        engine.sync_frozen(&g);
        engine.clear_cache();
        // d = (held 5) + 1, even after s is unfrozen and its own result moves on.
        g.node_mut(s).unwrap().frozen = false;
        engine.sync_frozen(&g);
        set_v(&mut g, b, 50.0);
        let (v, _) = engine.cook(&g, d, &t, &tok, None).unwrap();
        assert_eq!(v[0].field().unwrap().get(0, 0), 6.0);
        let (v, _) = engine.cook(&g, s, &t, &tok, None).unwrap();
        assert_eq!(v[0].field().unwrap().get(0, 0), 150.0);
    }

    #[test]
    fn cache_evicts_under_budget() {
        let (mut engine, mut g, a, _, s, _, _) = setup();
        engine.budget_bytes = 8 * 8 * 4 * 2; // room for two fields
        let t = CookTarget::square(8, Extent::square(8.0));
        engine.cook(&g, s, &t, &CancelToken::new(), None).unwrap();
        assert!(engine.cache_bytes() <= engine.budget_bytes);
        g.node_mut(a)
            .unwrap()
            .params
            .insert("v".into(), ParamValue::Float(7.0));
        engine.cook(&g, s, &t, &CancelToken::new(), None).unwrap();
        assert!(engine.cache_bytes() <= engine.budget_bytes);
    }

    /// Panics when `v` is negative, as a node with a bug would.
    struct Fragile;
    static FRAGILE: std::sync::LazyLock<NodeSchema> = std::sync::LazyLock::new(|| {
        NodeSchema::new("fragile", "Fragile", "Test", "")
            .output(PinSchema::new("out", DataKind::Height))
            .param(ParamSchema::float(
                "v",
                "v",
                "",
                Unit::Metres,
                -9.0,
                9.0,
                1.0,
            ))
    });
    impl NodeImpl for Fragile {
        fn schema(&self) -> &NodeSchema {
            &FRAGILE
        }
        fn cook(
            &self,
            ctx: &CookCtx,
            _: &[Option<Value>],
            p: &Params,
        ) -> Result<Vec<Value>, CookError> {
            let v = p["v"].as_f32();
            let f = Field::from_fn(ctx.w, ctx.h, ctx.extent, |_, _| v);
            // Out of range when v < 0, like a node indexing past its field.
            let i = if v < 0.0 { f.data.len() } else { 0 };
            Ok(vec![Value::Height(Arc::new(Field::from_fn(
                ctx.w,
                ctx.h,
                ctx.extent,
                |_, _| f.data[i],
            )))])
        }
    }

    /// Reads the file named by its `path` setting: its length is the height.
    struct ReadsFile;
    static READS_FILE: std::sync::LazyLock<NodeSchema> = std::sync::LazyLock::new(|| {
        NodeSchema::new("reads_file", "Reads File", "Test", "")
            .output(PinSchema::new("out", DataKind::Height))
            .param(ParamSchema::file("path", "File", "", &["bin"]))
            .param(ParamSchema::text("note", "Note", "", ""))
            .param(ParamSchema::text("label", "Label", "", "").display_only())
    });
    impl NodeImpl for ReadsFile {
        fn schema(&self) -> &NodeSchema {
            &READS_FILE
        }
        fn cook(
            &self,
            ctx: &CookCtx,
            _: &[Option<Value>],
            p: &Params,
        ) -> Result<Vec<Value>, CookError> {
            let dir = ctx.project_dir.ok_or(CookError::Node("unsaved".into()))?;
            let len = std::fs::read(dir.join(p["path"].as_str()))
                .map_err(|e| CookError::Node(e.to_string()))?
                .len();
            Ok(vec![Value::Height(Arc::new(Field::from_fn(
                ctx.w,
                ctx.h,
                ctx.extent,
                |_, _| len as f32,
            )))])
        }
    }

    struct FakeGpu;
    impl Backend for FakeGpu {
        fn name(&self) -> &str {
            "fake gpu"
        }
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
    }

    #[test]
    fn a_node_behind_a_cached_result_does_not_cook_again_when_its_own_result_is_evicted() {
        let (mut engine, g, a, b, s, cc, ac) = setup();
        engine.budget_bytes = 8 * 8 * 4; // room for one field: only s stays
        let t = CookTarget::square(8, Extent::square(8.0));
        engine.cook(&g, s, &t, &CancelToken::new(), None).unwrap();
        let (v, st) = engine.cook(&g, s, &t, &CancelToken::new(), None).unwrap();
        assert_eq!(v[0].field().unwrap().get(0, 0), 5.0);
        assert_eq!((st.cooked, st.cache_hits), (0, 1));
        assert_eq!(
            (cc.load(Ordering::SeqCst), ac.load(Ordering::SeqCst)),
            (2, 1)
        );
        // Asked for by name, an evicted input does cook, alone.
        let (out, st) = engine
            .cook_nodes(&g, &[s, a], &t, &CancelToken::new(), None)
            .unwrap();
        assert_eq!((st.cooked, st.cache_hits), (1, 1));
        assert_eq!(out[&a][0].field().unwrap().get(0, 0), 2.0);
        assert!(!out.contains_key(&b));
    }

    fn one_node_engine(node: impl NodeImpl + 'static, params: Params) -> (Engine, Graph, NodeId) {
        let mut reg = Registry::new();
        let type_id = node.schema().type_id.clone();
        reg.register(node);
        let mut g = Graph::new();
        let n = g.add_node(&type_id, params, [0.0; 2]);
        (Engine::new(Arc::new(reg)), g, n)
    }

    /// Warns when its `v` setting is above 5.
    struct Warns;
    static WARNS: std::sync::LazyLock<NodeSchema> = std::sync::LazyLock::new(|| {
        NodeSchema::new("warns", "Warns", "Test", "")
            .output(PinSchema::new("out", DataKind::Height))
            .param(ParamSchema::float(
                "v",
                "v",
                "",
                Unit::Metres,
                0.0,
                9.0,
                1.0,
            ))
    });
    impl NodeImpl for Warns {
        fn schema(&self) -> &NodeSchema {
            &WARNS
        }
        fn cook(
            &self,
            ctx: &CookCtx,
            _: &[Option<Value>],
            p: &Params,
        ) -> Result<Vec<Value>, CookError> {
            let v = p["v"].as_f32();
            if v > 5.0 {
                ctx.cancel.warn("v is too big");
            }
            Ok(vec![Value::Height(Arc::new(Field::from_fn(
                ctx.w,
                ctx.h,
                ctx.extent,
                |_, _| v,
            )))])
        }
    }

    #[test]
    fn a_nodes_warnings_come_with_its_result_and_again_from_the_cache() {
        let (engine, mut g, n) = one_node_engine(Warns, Params::new());
        let t = CookTarget::square(4, Extent::square(4.0));
        set_v(&mut g, n, 7.0);
        let said = vec![(n, vec!["v is too big".to_string()])];
        let tok = CancelToken::new();
        let (_, st) = engine.cook(&g, n, &t, &tok, None).unwrap();
        assert_eq!((st.cooked, st.warnings), (1, said.clone()));
        // The recook is a cache hit and says it again, to the stats and the token.
        let tok = CancelToken::new();
        let (_, st) = engine.cook(&g, n, &t, &tok, None).unwrap();
        assert_eq!((st.cooked, st.cache_hits, st.warnings), (0, 1, said));
        assert_eq!(tok.warnings(), vec!["v is too big".to_string()]);
        // Fixing the cause cooks again, and says nothing.
        set_v(&mut g, n, 2.0);
        let (_, st) = engine.cook(&g, n, &t, &CancelToken::new(), None).unwrap();
        assert!(st.warnings.is_empty());
    }

    /// Warns feeding Double feeding Double: `(engine, graph, warns, last)`.
    fn warns_chain() -> (Engine, Graph, NodeId, NodeId) {
        let mut reg = Registry::new();
        reg.register(Warns);
        reg.register(Double);
        let mut g = Graph::new();
        let w = g.add_node("warns", Params::new(), [0.0; 2]);
        let d1 = g.add_node("double", Params::new(), [0.0; 2]);
        let d2 = g.add_node("double", Params::new(), [0.0; 2]);
        for (from, to) in [(w, d1), (d1, d2)] {
            g.connect(PinRef { node: from, pin: 0 }, PinRef { node: to, pin: 0 })
                .unwrap();
        }
        set_v(&mut g, w, 7.0);
        (Engine::new(Arc::new(reg)), g, w, d2)
    }

    #[test]
    fn a_node_not_visited_because_a_later_result_is_cached_still_says_what_it_said() {
        let (mut engine, g, w, last) = warns_chain();
        // Room for the last node's two fields only: the warning node's own entry is evicted.
        engine.budget_bytes = 4 * 4 * 4 * 2;
        let t = CookTarget::square(4, Extent::square(4.0));
        let said = vec![(w, vec!["v is too big".to_string()])];
        let (_, st) = engine
            .cook(&g, last, &t, &CancelToken::new(), None)
            .unwrap();
        assert_eq!((st.cooked, st.warnings), (3, said.clone()));
        let tok = CancelToken::new();
        let (_, st) = engine.cook(&g, last, &t, &tok, None).unwrap();
        assert_eq!((st.cooked, st.cache_hits, st.warnings), (0, 1, said));
        assert_eq!(tok.warnings(), vec!["v is too big".to_string()]);
    }

    #[test]
    fn a_warning_from_two_nodes_back_is_carried_by_each_result_made_from_it() {
        let (engine, mut g, w, last) = warns_chain();
        let t = CookTarget::square(4, Extent::square(4.0));
        let said = vec![(w, vec!["v is too big".to_string()])];
        engine
            .cook(&g, last, &t, &CancelToken::new(), None)
            .unwrap();
        // A node added after the chain cooks from the cached last node, two nodes from the
        // warning, and the warning is still reported, once.
        let d3 = g.add_node("double", Params::new(), [0.0; 2]);
        g.connect(PinRef { node: last, pin: 0 }, PinRef { node: d3, pin: 0 })
            .unwrap();
        let (_, st) = engine.cook(&g, d3, &t, &CancelToken::new(), None).unwrap();
        assert_eq!(
            (st.cooked, st.cache_hits, st.warnings),
            (1, 1, said.clone())
        );
        // And the new node's own result carries it too.
        let (_, st) = engine.cook(&g, d3, &t, &CancelToken::new(), None).unwrap();
        assert_eq!((st.cooked, st.cache_hits, st.warnings), (0, 1, said));
        // Fixing the cause recooks the chain and says nothing.
        set_v(&mut g, w, 2.0);
        let (_, st) = engine.cook(&g, d3, &t, &CancelToken::new(), None).unwrap();
        assert_eq!((st.cooked, st.warnings.is_empty()), (4, true));
    }

    #[test]
    fn a_panicking_node_is_an_error_for_that_node_and_the_engine_carries_on() {
        let (engine, mut g, n) = one_node_engine(Fragile, Params::new());
        let t = CookTarget::square(4, Extent::square(4.0));
        let tok = CancelToken::new();
        set_v(&mut g, n, -1.0);
        let e = engine.cook(&g, n, &t, &tok, None).unwrap_err();
        assert!(
            matches!(&e, CookError::Node(m) if m.starts_with("Fragile stopped with an internal error")),
            "{e:?}"
        );
        set_v(&mut g, n, 2.0);
        let (v, _) = engine.cook(&g, n, &t, &tok, None).unwrap();
        assert_eq!(v[0].field().unwrap().get(0, 0), 2.0);
        assert!(engine.cache_bytes() > 0);
    }

    #[test]
    fn a_poisoned_lock_still_gives_its_data() {
        let m = Arc::new(Mutex::new(5));
        let m2 = m.clone();
        let _ = std::thread::spawn(move || {
            let _g = m2.lock().unwrap();
            panic!("poison it");
        })
        .join();
        assert!(m.is_poisoned());
        assert_eq!(*lock(&m), 5);
    }

    #[test]
    fn the_backend_is_in_the_key_only_when_there_is_one() {
        let (cpu, g, _, _, s, _, _) = setup();
        let (plain, ..) = setup();
        let t = CookTarget::square(8, Extent::square(8.0));
        let gpu = Engine::new(cpu.registry.clone()).with_backend(Some(Arc::new(FakeGpu)));
        assert_eq!(cpu.keys(&g, s, &t, None), plain.keys(&g, s, &t, None));
        let (c, k) = (cpu.keys(&g, s, &t, None), gpu.keys(&g, s, &t, None));
        assert!(c.keys().all(|id| c[id] != k[id]), "every node keys apart");
    }

    #[test]
    fn a_file_read_from_the_project_folder_is_in_the_key() {
        let dir = std::env::temp_dir().join(format!("tir-core-file-key-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("dem.bin");
        std::fs::write(&file, [0u8; 3]).unwrap();
        let params = Params::from([("path".to_string(), ParamValue::Text("dem.bin".into()))]);
        let (engine, mut g, n) = one_node_engine(ReadsFile, params);
        let t = CookTarget::square(4, Extent::square(4.0));
        let tok = CancelToken::new();
        let at_0 = |g: &Graph| {
            engine.cook(g, n, &t, &tok, Some(&dir)).unwrap().0[0]
                .field()
                .unwrap()
                .get(0, 0)
        };
        assert_eq!(at_0(&g), 3.0);
        let k = engine.keys(&g, n, &t, Some(&dir))[&n];
        assert_eq!(k, engine.keys(&g, n, &t, Some(&dir))[&n], "stable");
        // A display-only text setting never reads as a file.
        g.node_mut(n)
            .unwrap()
            .params
            .insert("label".into(), ParamValue::Text("dem.bin".into()));
        assert_eq!(engine.keys(&g, n, &t, Some(&dir))[&n], k);
        // The same name written again with new contents cooks again.
        std::fs::write(&file, [0u8; 5]).unwrap();
        assert_ne!(engine.keys(&g, n, &t, Some(&dir))[&n], k);
        assert_eq!(at_0(&g), 5.0);
        // Without a project folder, or with no such file, nothing about files is keyed.
        let no_dir = engine.keys(&g, n, &t, None)[&n];
        std::fs::remove_file(&file).unwrap();
        assert_eq!(engine.keys(&g, n, &t, Some(&dir))[&n], no_dir);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_frozen_node_cooking_from_its_hold_counts_each_node_once() {
        let (engine, mut g, a, _, s, _, _) = setup();
        let t = CookTarget::square(8, Extent::square(8.0));
        g.node_mut(s).unwrap().frozen = true;
        engine.sync_frozen(&g);
        set_v(&mut g, a, 10.0);
        let tok = CancelToken::new();
        engine.cook(&g, s, &t, &tok, None).unwrap();
        // s, and the a and b it holds.
        assert_eq!(tok.progress(), (3, 3));
    }

    /// Doubles its input; the Effect mask is the engine's, so the node sees one input.
    struct Double;
    static DOUBLE: std::sync::LazyLock<NodeSchema> = std::sync::LazyLock::new(|| {
        NodeSchema::new("double", "Double", "Test", "Doubles the land.")
            .input(PinSchema::new("height", DataKind::Height))
            .output(PinSchema::new("height", DataKind::Height))
            .output(PinSchema::new("mask", DataKind::Mask))
            .effect_mask()
    });
    impl NodeImpl for Double {
        fn schema(&self) -> &NodeSchema {
            &DOUBLE
        }
        fn cook(
            &self,
            ctx: &CookCtx,
            i: &[Option<Value>],
            _: &Params,
        ) -> Result<Vec<Value>, CookError> {
            assert_eq!(i.len(), 1, "the node never sees its Effect mask");
            let a = i[0].as_ref().unwrap().field().unwrap();
            Ok(vec![
                Value::Height(Arc::new(a.map(|v| v * 2.0))),
                Value::Mask(Arc::new(Field::from_fn(
                    ctx.w,
                    ctx.h,
                    ctx.extent,
                    |_, _| 0.25,
                ))),
            ])
        }
    }
    /// Double without an Effect mask, under the same type id: what the node was before.
    struct PlainDouble(NodeSchema);
    impl NodeImpl for PlainDouble {
        fn schema(&self) -> &NodeSchema {
            &self.0
        }
        fn cook(
            &self,
            ctx: &CookCtx,
            i: &[Option<Value>],
            p: &Params,
        ) -> Result<Vec<Value>, CookError> {
            Double.cook(ctx, i, p)
        }
    }
    /// A Mask that is `v` on the left half and `w` on the right.
    struct Halves;
    static HALVES: std::sync::LazyLock<NodeSchema> = std::sync::LazyLock::new(|| {
        NodeSchema::new("halves", "Halves", "Test", "")
            .output(PinSchema::new("mask", DataKind::Mask))
            .param(ParamSchema::float(
                "v",
                "v",
                "",
                Unit::Ratio,
                -9.0,
                9.0,
                0.0,
            ))
            .param(ParamSchema::float(
                "w",
                "w",
                "",
                Unit::Ratio,
                -9.0,
                9.0,
                1.0,
            ))
    });
    impl NodeImpl for Halves {
        fn schema(&self) -> &NodeSchema {
            &HALVES
        }
        fn cook(
            &self,
            ctx: &CookCtx,
            _: &[Option<Value>],
            p: &Params,
        ) -> Result<Vec<Value>, CookError> {
            let (v, w) = (p["v"].as_f32(), p["w"].as_f32());
            Ok(vec![Value::Mask(Arc::new(Field::from_fn(
                ctx.w,
                ctx.h,
                ctx.extent,
                |x, _| if x < ctx.w / 2 { v } else { w },
            )))])
        }
    }

    /// Const 3 → Double, with Halves (0 | 1) ready to wire into Double's Effect mask (pin 1).
    fn effect_setup(plain: bool) -> (Engine, Graph, NodeId, NodeId) {
        let mut reg = Registry::new();
        reg.register(Const {
            schema: NodeSchema::new("const", "Const", "Test", "")
                .output(PinSchema::new("out", DataKind::Height))
                .param(ParamSchema::float(
                    "v",
                    "v",
                    "",
                    Unit::Metres,
                    -1e9,
                    1e9,
                    3.0,
                )),
            cooks: Arc::new(AtomicUsize::new(0)),
        });
        if plain {
            let mut s = DOUBLE.clone();
            s.inputs.truncate(1);
            reg.register(PlainDouble(s));
        } else {
            reg.register(Double);
        }
        reg.register(Halves);
        let mut g = Graph::new();
        let c = g.add_node("const", Params::new(), [0.0; 2]);
        let d = g.add_node("double", Params::new(), [0.0; 2]);
        let m = g.add_node("halves", Params::new(), [0.0; 2]);
        g.connect(PinRef { node: c, pin: 0 }, PinRef { node: d, pin: 0 })
            .unwrap();
        (Engine::new(Arc::new(reg)), g, d, m)
    }

    fn wire_effect(g: &mut Graph, d: NodeId, m: NodeId) {
        g.connect(PinRef { node: m, pin: 0 }, PinRef { node: d, pin: 1 })
            .unwrap();
    }

    fn bits(v: &[Value]) -> Vec<Vec<u32>> {
        v.iter()
            .map(|v| {
                v.field()
                    .unwrap()
                    .data
                    .iter()
                    .map(|x| x.to_bits())
                    .collect()
            })
            .collect()
    }

    #[test]
    fn the_effect_mask_blends_the_node_back_towards_its_land() {
        let (engine, mut g, d, m) = effect_setup(false);
        assert_eq!(DOUBLE.effect_mask_pin(), Some(1));
        assert_eq!(DOUBLE.own_inputs(), 1);
        assert!(DOUBLE.help.ends_with(crate::EFFECT_MASK_HELP));
        wire_effect(&mut g, d, m);
        let t = CookTarget::square(8, Extent::square(8.0));
        let cook = |g: &Graph| engine.cook(g, d, &t, &CancelToken::new(), None).unwrap().0;
        // Black keeps the land (3), white what the node made (6).
        let v = cook(&g);
        let h = v[0].field().unwrap();
        assert_eq!((h.get(0, 0), h.get(7, 0)), (3.0, 6.0));
        // Masks the node makes are its own.
        assert_eq!(v[1].field().unwrap().get(0, 0), 0.25);
        // 0.5 is half way; a mask outside 0..1 is clamped.
        let set = |g: &mut Graph, v: f32, w: f32| {
            let p = &mut g.node_mut(m).unwrap().params;
            p.insert("v".into(), ParamValue::Float(v));
            p.insert("w".into(), ParamValue::Float(w));
        };
        set(&mut g, 0.5, 4.0);
        let v = cook(&g);
        let h = v[0].field().unwrap();
        assert_eq!((h.get(0, 0), h.get(7, 0)), (4.5, 6.0));
        set(&mut g, -2.0, 0.25);
        let v = cook(&g);
        let h = v[0].field().unwrap();
        assert_eq!((h.get(0, 0), h.get(7, 0)), (3.0, 3.0 + 3.0 * 0.25));
    }

    #[test]
    fn an_unwired_effect_mask_changes_neither_bytes_nor_keys() {
        let t = CookTarget::square(8, Extent::square(8.0));
        let (with, g, d, _) = effect_setup(false);
        let (plain, _, _, _) = effect_setup(true);
        let tok = CancelToken::new();
        assert_eq!(with.keys(&g, d, &t, None), plain.keys(&g, d, &t, None));
        let a = with.cook(&g, d, &t, &tok, None).unwrap().0;
        let b = plain.cook(&g, d, &t, &tok, None).unwrap().0;
        assert_eq!(bits(&a), bits(&b));
        assert_eq!(a[0].field().unwrap().get(3, 3), 6.0);
    }

    #[test]
    fn a_bypassed_node_ignores_its_effect_mask() {
        let (engine, mut g, d, m) = effect_setup(false);
        wire_effect(&mut g, d, m);
        g.node_mut(d).unwrap().bypass = true;
        let t = CookTarget::square(8, Extent::square(8.0));
        let v = engine.cook(&g, d, &t, &CancelToken::new(), None).unwrap().0;
        assert!(v[0].field().unwrap().data.iter().all(|&x| x == 3.0));
        // The bypassed mask output is flat, never the Effect mask passed through.
        assert!(v[1].field().unwrap().data.iter().all(|&x| x == 0.0));
    }

    #[test]
    fn the_effect_mask_wire_is_in_the_cache_key_and_cooks_the_same_twice() {
        let (engine, mut g, d, m) = effect_setup(false);
        let t = CookTarget::square(8, Extent::square(8.0));
        let unwired = engine.keys(&g, d, &t, None)[&d];
        wire_effect(&mut g, d, m);
        let wired = engine.keys(&g, d, &t, None)[&d];
        assert_ne!(unwired, wired);
        g.node_mut(m)
            .unwrap()
            .params
            .insert("w".into(), ParamValue::Float(0.5));
        assert_ne!(
            engine.keys(&g, d, &t, None)[&d],
            wired,
            "the mask's own edits"
        );
        let once = engine.cook(&g, d, &t, &CancelToken::new(), None).unwrap().0;
        let (fresh, _, _, _) = effect_setup(false);
        let again = fresh.cook(&g, d, &t, &CancelToken::new(), None).unwrap().0;
        assert_eq!(bits(&once), bits(&again));
    }
}

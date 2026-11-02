//! Pull-based cook engine with content-addressed caching and cancellation (PRD §5.4).
//!
//! A node's cache key is a hash of its type, parameters (except display-only ones such as a
//! brush size), bypass flag (its own, or a hidden
//! group it sits in), the keys of its connected inputs, and the target resolution and
//! extent. Dirty propagation therefore falls out of key changes: editing a parameter changes
//! the key of that node and every node downstream, and nothing else.
//!
//! A frozen node (`Node::frozen`) keeps the result it had when it was frozen. The app hands the
//! engine its project graph with [`Engine::sync_frozen`]; each newly frozen node then gets a
//! hold: a copy of the graph as it was at that moment. The frozen node's key and result come
//! from its hold at every resolution, so edits upstream never recook it, nodes downstream key
//! off the held key, and nothing upstream of it is cooked for it. Its cache entries are pinned
//! against eviction; if one is dropped anyway (Clear cache), it cooks again from the hold and
//! comes out the same. A frozen node with no hold (a project just opened, or a headless build)
//! cooks as an ordinary node; the next sync holds it as it is then.
//!
//! Holds belong to one project: the app calls [`Engine::clear_holds`] whenever it replaces the
//! project. A hold let go by an unfreeze or a delete is kept aside, so undoing that step (or
//! redoing an undone freeze) gives back the very result the node held; the app passes the
//! steps as [`HoldEvent`]s to [`Engine::sync_frozen_after`].

use crate::action::Action;
use crate::field::{Extent, Value};
use crate::graph::{Graph, NodeId};
use crate::hash::Fnv64;
use crate::node::{Backend, CancelToken, CookCtx, CookError, Registry};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::Hasher;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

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
}

struct CacheEntry {
    values: Vec<Value>,
    bytes: usize,
    last_used: u64,
}

#[derive(Default)]
struct Cache {
    entries: HashMap<u64, CacheEntry>,
    bytes: usize,
    tick: u64,
}

impl Cache {
    fn get(&mut self, key: u64) -> Option<Vec<Value>> {
        self.tick += 1;
        let tick = self.tick;
        self.entries.get_mut(&key).map(|e| {
            e.last_used = tick;
            e.values.clone()
        })
    }
    /// Insert, then evict the least recently used entries while over `budget`, never `key` or
    /// a `pinned` one (a frozen node's result), so pinned entries may hold the cache over budget.
    fn insert(&mut self, key: u64, values: Vec<Value>, budget: usize, pinned: &HashSet<u64>) {
        let bytes: usize = values.iter().map(Value::bytes).sum();
        self.tick += 1;
        self.bytes += bytes;
        if let Some(old) = self.entries.insert(
            key,
            CacheEntry {
                values,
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
}

impl Hold {
    fn new(graph: &Graph, holds: &HashMap<NodeId, Arc<Hold>>) -> Arc<Hold> {
        Arc::new(Hold {
            graph: graph.clone(),
            holds: holds.clone(),
            keys: Mutex::new(Vec::new()),
        })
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
            Action::AddNode { node } | Action::RemoveNode { node, .. } if node.frozen => {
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
    /// held frozen node (it never reads its inputs here).
    fn order(&self, nodes: &[NodeId]) -> Vec<NodeId> {
        let mut needed = HashSet::new();
        let mut stack: Vec<NodeId> = nodes.to_vec();
        while let Some(id) = stack.pop() {
            if !needed.insert(id) || self.hold(id).is_some() {
                continue;
            }
            stack.extend(self.graph.inputs_of(id).map(|w| w.from.node));
        }
        let mut seen = HashSet::new();
        let mut order = Vec::new();
        for &n in nodes {
            order.extend(
                self.graph
                    .ancestors_topo(n)
                    .into_iter()
                    .filter(|id| needed.contains(id) && seen.insert(*id)),
            );
        }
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
        *self.cache.lock().unwrap() = Cache::default();
    }

    pub fn cache_bytes(&self) -> usize {
        self.cache.lock().unwrap().bytes
    }

    /// Let go of every hold, kept-aside ones too: the project was replaced, and its node ids
    /// mean other nodes now.
    pub fn clear_holds(&self) {
        self.holds.lock().unwrap().clear();
        *self.released.lock().unwrap() = Released::default();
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
        let mut holds = self.holds.lock().unwrap();
        let mut released = self.released.lock().unwrap();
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
                            let h = Hold::new(graph, &holds);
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
        // other: they all hold this very graph.
        let older = holds.clone();
        for id in fresh {
            holds.insert(id, Hold::new(graph, &older));
        }
    }

    /// True when node `id` is held frozen (it was frozen at the last [`Self::sync_frozen`]).
    pub fn is_held(&self, id: NodeId) -> bool {
        self.holds.lock().unwrap().contains_key(&id)
    }

    /// Cache keys for every node cooking `node` reads (inclusive), in cook order: its
    /// ancestors, stopping at held frozen nodes.
    pub fn keys(&self, graph: &Graph, node: NodeId, target: &CookTarget) -> BTreeMap<NodeId, u64> {
        let holds = self.holds.lock().unwrap().clone();
        let scope = Scope {
            graph,
            holds: &holds,
            own: None,
        };
        self.scope_keys(scope, &scope.order(&[node]), target)
    }

    fn scope_keys(
        &self,
        scope: Scope,
        order: &[NodeId],
        target: &CookTarget,
    ) -> BTreeMap<NodeId, u64> {
        let mut keys = BTreeMap::new();
        for &id in order {
            let key = match scope.hold(id) {
                Some(h) => self.held_key(h, id, target),
                None => self.key_for(scope.graph, id, target, &keys),
            };
            keys.insert(id, key);
        }
        keys
    }

    /// Frozen node `id`'s key at `target`: its key in the graph it holds.
    fn held_key(&self, h: &Hold, id: NodeId, target: &CookTarget) -> u64 {
        let sig = target_sig(target);
        {
            let mut keys = h.keys.lock().unwrap();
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
        let k = self.scope_keys(scope, &scope.order(&[id]), target)[&id];
        h.keys.lock().unwrap().push((sig, k));
        k
    }

    /// The keys of the live frozen nodes' results that eviction keeps: each one's few most
    /// recent preview-sized targets. Others (a build's) may go and cook again from the hold.
    fn pinned(&self) -> HashSet<u64> {
        let holds: Vec<Arc<Hold>> = self.holds.lock().unwrap().values().cloned().collect();
        holds
            .iter()
            .flat_map(|h| {
                h.keys
                    .lock()
                    .unwrap()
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
        id: NodeId,
        target: &CookTarget,
        keys: &BTreeMap<NodeId, u64>,
    ) -> u64 {
        let Some(node) = graph.nodes.get(&id) else {
            return 0;
        };
        let mut h = Fnv64::default();
        h.write(node.type_id.as_bytes());
        h.write_u8(graph.is_bypassed(id) as u8);
        let mut buf = Vec::new();
        if let Some(schema) = self.registry.schema(&node.type_id) {
            for (k, v) in schema.normalise_params(&node.params) {
                if schema.param_schema(&k).is_some_and(|p| p.display_only) {
                    continue;
                }
                buf.extend_from_slice(k.as_bytes());
                buf.push(0);
                v.cook_bytes(&mut buf);
            }
        }
        h.write(&buf);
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
        let mut ins: Vec<_> = graph.inputs_of(id).collect();
        ins.sort_by_key(|w| w.to.pin);
        for w in ins {
            h.write_u16(w.to.pin);
            h.write_u16(w.from.pin);
            h.write_u64(keys.get(&w.from.node).copied().unwrap_or(0));
        }
        h.finish()
    }

    /// Cook `node` at `target`, returning all of its outputs. Only nodes whose keys are not
    /// cached are evaluated.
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
        let holds = self.holds.lock().unwrap().clone();
        let scope = Scope {
            graph,
            holds: &holds,
            own: None,
        };
        self.cook_scope(scope, nodes, target, cancel, project_dir)
    }

    fn cook_scope(
        &self,
        scope: Scope,
        nodes: &[NodeId],
        target: &CookTarget,
        cancel: &CancelToken,
        project_dir: Option<&std::path::Path>,
    ) -> Result<(HashMap<NodeId, Vec<Value>>, EngineStats), CookError> {
        let graph = scope.graph;
        let order = scope.order(nodes);
        let keys = self.scope_keys(scope, &order, target);
        cancel.add_total(order.len());
        let mut stats = EngineStats::default();
        let mut results: HashMap<NodeId, Vec<Value>> = HashMap::new();
        // Readers left per node: an output is dropped once every node that reads it has
        // cooked, so a full-size build holds only the live frontier, not the whole graph.
        // A held frozen node reads nothing here.
        let mut readers: HashMap<NodeId, usize> = HashMap::new();
        for &id in &order {
            if scope.hold(id).is_some() {
                continue;
            }
            for w in graph.inputs_of(id) {
                *readers.entry(w.from.node).or_default() += 1;
            }
        }

        for id in order {
            cancel.check()?;
            let key = keys[&id];
            let held = scope.hold(id);
            if let Some(v) = self.cache.lock().unwrap().get(key) {
                stats.cache_hits += 1;
                cancel.add_done();
                results.insert(id, v);
                if held.is_none() {
                    release_inputs(graph, id, nodes, &mut readers, &mut results);
                }
                continue;
            }
            // A frozen node not in the cache cooks from the graph it holds (the same key).
            if let Some(h) = held {
                let own = Scope {
                    graph: &h.graph,
                    holds: &h.holds,
                    own: Some(id),
                };
                let (mut out, st) = self.cook_scope(own, &[id], target, cancel, project_dir)?;
                stats.cooked += st.cooked;
                stats.cache_hits += st.cache_hits;
                stats.timings.extend(st.timings);
                results.insert(id, out.remove(&id).unwrap_or_default());
                cancel.add_done();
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
            for w in graph.inputs_of(id) {
                let pin = w.to.pin as usize;
                if pin >= inputs.len() {
                    continue;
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
                    inputs[pin] = Some(v.coerce(want.kind).ok_or_else(wrong)?);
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
            let t0 = Instant::now();
            let values = if bypassed {
                bypass(schema, inputs, target)
            } else {
                let params = schema.normalise_params(&n.params);
                let ctx = CookCtx {
                    w: target.w,
                    h: target.h,
                    extent: target.extent,
                    cancel,
                    backend: self.backend.as_ref(),
                    project_dir,
                };
                let made = imp.cook(&ctx, inputs, &params)?;
                match &effect {
                    Some(m) => effect_blend(schema, inputs, made, m)?,
                    None => made,
                }
            };
            stats.timings.push((id, t0.elapsed()));
            stats.cooked += 1;
            let pinned = self.pinned();
            self.cache
                .lock()
                .unwrap()
                .insert(key, values.clone(), self.budget_bytes, &pinned);
            results.insert(id, values);
            cancel.add_done();
            release_inputs(graph, id, nodes, &mut readers, &mut results);
        }
        results.retain(|id, _| nodes.contains(id));
        Ok((results, stats))
    }
}

/// `id` has cooked: drop each input whose last reader it was (never a requested node).
fn release_inputs(
    graph: &Graph,
    id: NodeId,
    keep: &[NodeId],
    readers: &mut HashMap<NodeId, usize>,
    results: &mut HashMap<NodeId, Vec<Value>>,
) {
    for w in graph.inputs_of(id) {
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

/// Bypass passes the first input of each output's kind straight through; outputs with no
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
        .enumerate()
        .map(|(i, out)| {
            inputs
                .iter()
                .flatten()
                .find(|v| {
                    v.kind() == out.kind
                        || (i == 0 && out.kind == DataKind::Mask && v.kind() == DataKind::Height)
                })
                .cloned()
                .and_then(|v| v.coerce(out.kind))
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
        // Same graph: all hits.
        let (_, st) = engine.cook(&g, s, &t, &tok, None).unwrap();
        assert_eq!((st.cooked, st.cache_hits), (0, 3));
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
        // A second cook is all cache hits and still counts every node.
        engine.cook(&g, s, &t, &tok, None).unwrap();
        assert_eq!(tok.progress(), (6, 6));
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
        assert_eq!(engine.keys(&grouped, s, &t), engine.keys(&g, s, &t));
        grouped.groups.get_mut(&gid).unwrap().hidden = true;
        let mut bypassed = g.clone();
        bypassed.node_mut(s).unwrap().bypass = true;
        assert!(grouped.is_bypassed(s) && !grouped.nodes[&s].bypass);
        assert_eq!(cook(&grouped), cook(&bypassed));
        assert_ne!(cook(&grouped), shown);
        assert_eq!(engine.keys(&grouped, s, &t), engine.keys(&bypassed, s, &t));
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
        let k = engine.keys(&g, d, &t);
        assert!(!k.contains_key(&b), "nothing upstream of the frozen node");
        set_v(&mut g, a, 11.0);
        let k2 = engine.keys(&g, d, &t);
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
        assert_eq!(fresh.keys(&plain, s, &t), with_holds.keys(&plain, s, &t));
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
        assert_eq!(with.keys(&g, d, &t), plain.keys(&g, d, &t));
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
        let unwired = engine.keys(&g, d, &t)[&d];
        wire_effect(&mut g, d, m);
        let wired = engine.keys(&g, d, &t)[&d];
        assert_ne!(unwired, wired);
        g.node_mut(m)
            .unwrap()
            .params
            .insert("w".into(), ParamValue::Float(0.5));
        assert_ne!(engine.keys(&g, d, &t)[&d], wired, "the mask's own edits");
        let once = engine.cook(&g, d, &t, &CancelToken::new(), None).unwrap().0;
        let (fresh, _, _, _) = effect_setup(false);
        let again = fresh.cook(&g, d, &t, &CancelToken::new(), None).unwrap().0;
        assert_eq!(bits(&once), bits(&again));
    }
}

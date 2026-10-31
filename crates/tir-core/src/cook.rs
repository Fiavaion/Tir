//! Pull-based cook engine with content-addressed caching and cancellation (PRD §5.4).
//!
//! A node's cache key is a hash of its type, parameters (except display-only ones such as a
//! brush size), bypass flag (its own, or a hidden
//! group it sits in), the keys of its connected inputs, and the target resolution and
//! extent. Dirty propagation therefore falls out of key changes: editing a parameter changes
//! the key of that node and every node downstream, and nothing else.

use crate::field::{Extent, Value};
use crate::graph::{Graph, NodeId};
use crate::hash::Fnv64;
use crate::node::{Backend, CancelToken, CookCtx, CookError, Registry};
use std::collections::{BTreeMap, HashMap};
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
    fn insert(&mut self, key: u64, values: Vec<Value>, budget: usize) {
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
        while self.bytes > budget && self.entries.len() > 1 {
            let (&victim, _) = self
                .entries
                .iter()
                .min_by_key(|(_, e)| e.last_used)
                .unwrap();
            if victim == key {
                break;
            }
            let e = self.entries.remove(&victim).unwrap();
            self.bytes -= e.bytes;
        }
    }
}

pub struct Engine {
    pub registry: Arc<Registry>,
    cache: Mutex<Cache>,
    pub budget_bytes: usize,
    pub backend: Option<Arc<dyn Backend>>,
}

impl Engine {
    pub fn new(registry: Arc<Registry>) -> Self {
        Engine {
            registry,
            cache: Mutex::new(Cache::default()),
            budget_bytes: 2 << 30,
            backend: None,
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

    /// Cache keys for every ancestor of `node` (inclusive), in cook order.
    pub fn keys(&self, graph: &Graph, node: NodeId, target: &CookTarget) -> BTreeMap<NodeId, u64> {
        let mut keys = BTreeMap::new();
        for id in graph.ancestors_topo(node) {
            let key = self.key_for(graph, id, target, &keys);
            keys.insert(id, key);
        }
        keys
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
        let mut keys = HashMap::new();
        let mut order = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for &n in nodes {
            keys.extend(self.keys(graph, n, target));
            order.extend(
                graph
                    .ancestors_topo(n)
                    .into_iter()
                    .filter(|&id| seen.insert(id)),
            );
        }
        let mut stats = EngineStats::default();
        let mut results: HashMap<NodeId, Vec<Value>> = HashMap::new();
        // Readers left per node: an output is dropped once every node that reads it has
        // cooked, so a full-size build holds only the live frontier, not the whole graph.
        let mut readers: HashMap<NodeId, usize> = HashMap::new();
        for &id in &order {
            for w in graph.inputs_of(id) {
                *readers.entry(w.from.node).or_default() += 1;
            }
        }

        for id in order {
            cancel.check()?;
            let key = keys[&id];
            if let Some(v) = self.cache.lock().unwrap().get(key) {
                stats.cache_hits += 1;
                results.insert(id, v);
                release_inputs(graph, id, nodes, &mut readers, &mut results);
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

            let t0 = Instant::now();
            let values = if graph.is_bypassed(id) {
                bypass(schema, &inputs, target)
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
                imp.cook(&ctx, &inputs, &params)?
            };
            stats.timings.push((id, t0.elapsed()));
            stats.cooked += 1;
            self.cache
                .lock()
                .unwrap()
                .insert(key, values.clone(), self.budget_bytes);
            results.insert(id, values);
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
}

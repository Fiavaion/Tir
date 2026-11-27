//! Node implementation trait, cook context, cancellation and the schema registry.

use crate::field::{Extent, Value};
use crate::schema::{NodeSchema, Params};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use thiserror::Error;

#[derive(Clone, Debug, Default)]
pub struct CancelToken(
    Arc<AtomicBool>,
    Arc<CookProgress>,
    /// When set, [`CancelToken::warn`] also records here: the engine's per-node collector.
    Option<Arc<std::sync::Mutex<Vec<String>>>>,
);

/// Nodes the engine has finished (done) and nodes it has been asked to cook (total) under one
/// token, so the UI can show a progress bar for a long cook.
#[derive(Debug, Default)]
struct CookProgress {
    done: AtomicU32,
    total: AtomicU32,
    /// The node being cooked now, as its id plus one (0 = none yet).
    current: AtomicU64,
    /// Plain-language warnings nodes raised while cooking (see [`CancelToken::warn`]).
    warnings: std::sync::Mutex<Vec<String>>,
}

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }
    /// The engine is about to cook `n` more nodes under this token.
    pub fn add_total(&self, n: usize) {
        self.1.total.fetch_add(n as u32, Ordering::Relaxed);
    }
    /// The engine finished one node (cooked, cached or held).
    pub fn add_done(&self) {
        self.1.done.fetch_add(1, Ordering::Relaxed);
    }
    /// The engine is about to run node `id`'s own cook (not a cache hit).
    pub fn set_current(&self, id: u64) {
        self.1
            .current
            .store(id.saturating_add(1), Ordering::Relaxed);
    }
    /// The id of the node being cooked now, if any has started under this token.
    pub fn current(&self) -> Option<u64> {
        self.1.current.load(Ordering::Relaxed).checked_sub(1)
    }
    /// `(nodes done, nodes to cook)` so far under this token.
    pub fn progress(&self) -> (u32, u32) {
        let total = self.1.total.load(Ordering::Relaxed);
        (self.1.done.load(Ordering::Relaxed).min(total), total)
    }
    /// A node cooked but had to compromise (e.g. a simulation hit its step cap): one
    /// plain-language sentence for the UI or CLI to show. Repeats are kept once, in order.
    pub fn warn(&self, msg: impl Into<String>) {
        let msg = msg.into();
        if let Some(own) = &self.2 {
            let mut o = own.lock().unwrap_or_else(|e| e.into_inner());
            if !o.contains(&msg) {
                o.push(msg.clone());
            }
        }
        let mut w = self.1.warnings.lock().unwrap_or_else(|e| e.into_inner());
        if !w.contains(&msg) {
            w.push(msg);
        }
    }
    /// A token that shares this one's cancel flag, progress and warnings, and also collects
    /// the warnings raised through it (returned alongside), so the engine can tell which node
    /// raised what.
    pub fn collecting(&self) -> (CancelToken, Arc<std::sync::Mutex<Vec<String>>>) {
        let own = Arc::new(std::sync::Mutex::new(Vec::new()));
        (
            CancelToken(self.0.clone(), self.1.clone(), Some(own.clone())),
            own,
        )
    }
    /// The warnings raised under this token so far, in the order they were first raised.
    pub fn warnings(&self) -> Vec<String> {
        self.1
            .warnings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }
    #[inline]
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
    /// Return `Err(CookError::Cancelled)` if cancelled.
    #[inline]
    pub fn check(&self) -> Result<(), CookError> {
        if self.is_cancelled() {
            Err(CookError::Cancelled)
        } else {
            Ok(())
        }
    }
}

#[derive(Debug, Error, Clone, PartialEq)]
pub enum CookError {
    #[error("cancelled")]
    Cancelled,
    #[error("unknown node type `{0}`")]
    UnknownType(String),
    #[error("node {} is missing (dangling wire)", .0.0)]
    MissingNode(crate::graph::NodeId),
    #[error("input `{0}` is not connected")]
    MissingInput(String),
    #[error("input `{0}` has the wrong type")]
    WrongType(String),
    #[error("{0}")]
    Node(String),
}

/// Opaque handle to a compute backend (the wgpu device lives in `tir-hal`). Nodes downcast it.
pub trait Backend: Send + Sync + std::any::Any {
    fn name(&self) -> &str;
    fn as_any(&self) -> &dyn std::any::Any;
}

/// What a node is asked to produce.
pub struct CookCtx<'a> {
    pub w: u32,
    pub h: u32,
    pub extent: Extent,
    pub cancel: &'a CancelToken,
    /// Optional GPU backend; nodes fall back to their CPU reference when `None`.
    pub backend: Option<&'a Arc<dyn Backend>>,
    /// Project root for nodes that read assets (Image In); `None` for unsaved projects.
    pub project_dir: Option<&'a std::path::Path>,
}

impl CookCtx<'_> {
    pub fn metres_per_px(&self) -> f32 {
        self.extent.metres_per_px(self.w)
    }
    /// The cell size to divide by (see [`Extent::cell_m`]).
    pub fn cell_m(&self) -> f32 {
        self.extent.cell_m(self.w)
    }
    /// Pixels per metre, used to convert world distances to kernel radii.
    pub fn px_per_metre(&self) -> f32 {
        self.w as f32 / self.extent.size_m[0]
    }
}

pub trait NodeImpl: Send + Sync {
    fn schema(&self) -> &NodeSchema;
    /// `inputs[i]` corresponds to `schema().inputs[i]`, already coerced to the pin kind.
    fn cook(
        &self,
        ctx: &CookCtx,
        inputs: &[Option<Value>],
        params: &Params,
    ) -> Result<Vec<Value>, CookError>;
}

#[derive(Default)]
pub struct Registry {
    nodes: BTreeMap<String, Arc<dyn NodeImpl>>,
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn register(&mut self, node: impl NodeImpl + 'static) {
        let id = node.schema().type_id.clone();
        self.nodes.insert(id, Arc::new(node));
    }
    pub fn get(&self, type_id: &str) -> Option<&Arc<dyn NodeImpl>> {
        self.nodes.get(type_id)
    }
    pub fn schema(&self, type_id: &str) -> Option<&NodeSchema> {
        self.nodes.get(type_id).map(|n| n.schema())
    }
    pub fn schemas(&self) -> impl Iterator<Item = &NodeSchema> {
        self.nodes.values().map(|n| n.schema())
    }
    pub fn len(&self) -> usize {
        self.nodes.len()
    }
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }
    /// Palette search, best first.
    pub fn search(&self, query: &str, beginner_only: bool) -> Vec<&NodeSchema> {
        let mut hits: Vec<(u32, &NodeSchema)> = self
            .schemas()
            .filter(|s| !beginner_only || s.beginner)
            .map(|s| (s.search_score(query), s))
            .filter(|(score, _)| *score > 0)
            .collect();
        hits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.label.cmp(&b.1.label)));
        hits.into_iter().map(|(_, s)| s).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_node_being_cooked_is_shared_by_clones() {
        let t = CancelToken::new();
        assert_eq!(t.current(), None);
        let c = t.clone();
        c.set_current(0);
        assert_eq!(t.current(), Some(0));
        t.set_current(7);
        assert_eq!(c.current(), Some(7));
    }

    #[test]
    fn warnings_are_shared_by_clones_and_kept_once_in_order() {
        let t = CancelToken::new();
        let c = t.clone();
        c.warn("a");
        t.warn("b");
        c.warn("a");
        assert_eq!(t.warnings(), vec!["a".to_string(), "b".to_string()]);
    }
}

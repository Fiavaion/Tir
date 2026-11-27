//! Background cook worker. The UI never waits on a cook (PRD §5.1): it sends a request, cancels
//! the previous one, and picks up the newest result when it arrives.
//!
//! A cook that panics is answered with an error instead of silence, and a worker thread that
//! is gone is started again on the next request, so the view never says "cooking…" for ever.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;
use tir_core::{
    CancelToken, CookError, CookTarget, Engine, EngineStats, Field, Graph, NodeId, Value,
};
use tir_viewport::ViewBudget;

pub struct CookRequest {
    pub rev: u64,
    pub graph: Graph,
    pub node: NodeId,
    pub target: CookTarget,
    pub project_dir: Option<PathBuf>,
    /// Nodes to render 64² thumbnails for, after the main cook.
    pub thumbs: Vec<NodeId>,
    pub thumb_res: u32,
    /// A colour-producing node to cook at preview resolution for the viewport.
    pub colour_node: Option<NodeId>,
    /// A node with a `water` output (rivers, lakes) and that output's pin index.
    pub water_node: Option<(NodeId, usize)>,
    /// Cook a quick low-resolution pass first and send it as a partial response, so the view
    /// moves at once while the full-resolution cook runs.
    pub coarse_res: Option<u32>,
    /// The selected group's mask to show in the Mask view, cooked beside the result.
    pub mask_overlay: Option<crate::masks_ui::MaskOverlay>,
    /// `MaskView::rev` when the request was made.
    pub overlay_rev: u64,
    /// The project's landscape material: its blended mean colours replace the colour node's.
    pub material: Option<MaterialRequest>,
    /// A quick look while a brush stroke is painted: the graph has the stroke so far, and the
    /// result is never taken for the project's finished cook.
    pub live: bool,
}

/// A material's textured look and the per-pixel layer weights it is blended by.
pub type MaterialLook = (
    Arc<tir_viewport::MaterialLook>,
    Arc<tir_viewport::PackedWeights>,
);

pub struct MaterialRequest {
    pub materials: tir_core::Materials,
    /// Layer whose weight to send back for "Show on terrain", with
    /// `MaterialsState`'s view revision when it was asked for.
    pub show: Option<(usize, u64)>,
    /// View ▸ Textured preview is on: decode the textures (off: mean colours only).
    pub textured: bool,
}

pub struct CookResponse {
    pub rev: u64,
    pub result: Result<Vec<Value>, CookError>,
    pub stats: EngineStats,
    pub thumbs: Vec<(NodeId, Value)>,
    pub colour: Option<Value>,
    pub water: Option<Value>,
    /// The effective mask of `CookRequest::mask_overlay`.
    pub mask: Option<Arc<Field>>,
    /// The overlay and overlay revision `mask` was cooked for, so a mask for another group
    /// or other settings is never shown.
    pub overlay: Option<crate::masks_ui::MaskOverlay>,
    pub overlay_rev: u64,
    /// The weight of the material layer `MaterialRequest::show`, and the layer and view
    /// revision it was cooked for.
    pub material_mask: Option<Arc<Field>>,
    pub material_show: Option<(usize, u64)>,
    /// The material's textured look and its weights, for the textured preview.
    pub material_look: Option<MaterialLook>,
    /// What the colour, water, mask and material cooks beside the result could not make, in
    /// words ("Colour: …"); the view falls back for each, and the app says so.
    pub side_errors: Vec<String>,
    pub millis: f64,
    /// True for the quick low-resolution pass; the full result follows with the same `rev`.
    pub partial: bool,
    /// From a request made while a brush stroke was painted (`CookRequest::live`).
    pub live: bool,
}

impl CookResponse {
    /// The answer to a request that could not be cooked at all (the cook panicked, or the
    /// worker is gone): the error, and nothing else.
    pub(crate) fn failed(rev: u64, live: bool, why: String) -> CookResponse {
        CookResponse {
            rev,
            result: Err(CookError::Node(why)),
            stats: EngineStats::default(),
            thumbs: vec![],
            colour: None,
            water: None,
            mask: None,
            overlay: None,
            overlay_rev: 0,
            material_mask: None,
            material_show: None,
            material_look: None,
            side_errors: vec![],
            millis: 0.0,
            partial: false,
            live,
        }
    }

    fn from_pass(req: &CookRequest, pass: Pass, millis: f64, partial: bool) -> CookResponse {
        CookResponse {
            rev: req.rev,
            result: pass.result,
            stats: pass.stats,
            thumbs: vec![],
            colour: pass.colour,
            water: pass.water,
            mask: pass.mask,
            overlay: req.mask_overlay.clone(),
            overlay_rev: req.overlay_rev,
            material_mask: pass.material_mask,
            material_show: req.material.as_ref().and_then(|m| m.show),
            material_look: pass.material_look,
            side_errors: pass.side_errors,
            millis,
            partial,
            live: req.live,
        }
    }
}

/// Height, colour, water, mask and material for one target resolution.
struct Pass {
    result: Result<Vec<Value>, CookError>,
    stats: EngineStats,
    colour: Option<Value>,
    water: Option<Value>,
    mask: Option<Arc<Field>>,
    material_mask: Option<Arc<Field>>,
    material_look: Option<MaterialLook>,
    side_errors: Vec<String>,
}

/// One pass of `req` at `target`; `None` when it was cancelled.
fn cook_pass(
    engine: &Engine,
    req: &CookRequest,
    token: &CancelToken,
    target: &CookTarget,
    budget: ViewBudget,
) -> Option<Pass> {
    let dir = req.project_dir.as_deref();
    // Warnings of the colour and water cooks beside the result, for nodes it did not read.
    let side_warnings = RefCell::new(Vec::new());
    let cook = |n: NodeId| engine.cook(&req.graph, n, target, token, dir);
    let (result, mut stats) = match cook(req.node) {
        Ok((v, s)) => (Ok(v), s),
        Err(e) => (Err(e), EngineStats::default()),
    };
    if matches!(result, Err(CookError::Cancelled)) {
        return None;
    }
    let mut side_errors = vec![];
    // A side cook that fails is said, not dropped; a cancelled one says nothing.
    let mut side = |what: &str, r: Result<Option<Value>, CookError>| match r {
        Ok(v) => v,
        Err(CookError::Cancelled) => None,
        Err(e) => {
            side_errors.push(format!("{what}: {e}"));
            None
        }
    };
    let mut colour = req.colour_node.and_then(|cn| {
        side(
            "Colour",
            cook(cn).map(|(v, s)| {
                side_warnings.borrow_mut().extend(s.warnings);
                v.into_iter().find(|v| matches!(v, Value::Colour(_)))
            }),
        )
    });
    let water = req.water_node.and_then(|(wn, pin)| {
        side(
            "Water",
            cook(wn).map(|(v, s)| {
                side_warnings.borrow_mut().extend(s.warnings);
                v.into_iter().nth(pin)
            }),
        )
    });
    let mask = req.mask_overlay.as_ref().and_then(|o| {
        let v = side(
            "Mask",
            cook(o.source.node).map(|(v, _)| v.into_iter().nth(o.source.pin as usize)),
        )?;
        let px_per_metre = target.w as f32 / target.extent.size_m[0];
        crate::masks_ui::effective_mask(v, o, px_per_metre).map(Arc::new)
    });
    // A material paints the preview with its layers' mean colours.
    let mut material_mask = None;
    let mut material_look = None;
    if let (Some(mr), Ok(v)) = (&req.material, &result)
        && let Some(h) = v.first().and_then(|v| v.field())
    {
        match tir_cli::materials::preview(
            &req.graph,
            engine,
            &mr.materials,
            req.colour_node,
            h,
            target,
            token,
            dir,
            mr.textured,
        ) {
            Ok(pv) => {
                colour = Some(Value::Colour(pv.colour));
                material_mask = mr.show.and_then(|(i, _)| pv.weights.get(i).cloned());
                // Weights too big for the viewport are averaged down here, not on the UI.
                let packed = pv.packed.fitted(budget).map(Arc::new).unwrap_or(pv.packed);
                material_look = Some((pv.look, packed));
            }
            Err(_) if token.is_cancelled() => {}
            Err(e) => side_errors.push(format!("Material: {e:#}")),
        }
    }
    for (id, w) in side_warnings.into_inner() {
        if !stats.warnings.iter().any(|(n, _)| *n == id) {
            stats.warnings.push((id, w));
        }
    }
    Some(Pass {
        result,
        stats,
        colour,
        water,
        mask,
        material_mask,
        material_look,
        side_errors,
    })
}

/// Cook `req` and send its answers: the quick pass (if asked for), then the full one with the
/// thumbnails. Nothing is sent for a request that was cancelled.
fn cook_request(
    engine: &Engine,
    req: &CookRequest,
    token: &CancelToken,
    tx: &Sender<CookResponse>,
    budget: ViewBudget,
) {
    let t0 = Instant::now();
    let ms = || t0.elapsed().as_secs_f64() * 1000.0;
    if let Some(c) = req.coarse_res.filter(|&c| c < req.target.w) {
        let coarse = CookTarget::square(c, req.target.extent);
        let Some(pass) = cook_pass(engine, req, token, &coarse, budget) else {
            return;
        };
        let _ = tx.send(CookResponse::from_pass(req, pass, ms(), true));
    }
    let Some(pass) = cook_pass(engine, req, token, &req.target, budget) else {
        return;
    };
    let millis = ms();
    let mut thumbs = Vec::new();
    let tt = CookTarget::square(req.thumb_res, req.target.extent);
    for id in &req.thumbs {
        if token.is_cancelled() {
            break;
        }
        // Best effort: a node whose thumbnail cannot be cooked shows none; its error is the
        // main cook's to report.
        if let Ok((v, _)) = engine.cook(&req.graph, *id, &tt, token, req.project_dir.as_deref())
            && let Some(first) = v.into_iter().next()
        {
            thumbs.push((*id, first));
        }
    }
    let mut resp = CookResponse::from_pass(req, pass, millis, req.live);
    resp.thumbs = thumbs;
    let _ = tx.send(resp);
}

type Current = Arc<Mutex<Option<CancelToken>>>;

fn lock(c: &Current) -> MutexGuard<'_, Option<CancelToken>> {
    c.lock().unwrap_or_else(|e| e.into_inner())
}

/// The worker thread: cooks each newest request, answering a panic with an error.
fn spawn_thread(
    engine: Arc<Engine>,
    current: Current,
    budget: ViewBudget,
) -> std::io::Result<(Sender<CookRequest>, Receiver<CookResponse>)> {
    let (tx, req_rx) = channel::<CookRequest>();
    let (resp_tx, rx) = channel::<CookResponse>();
    std::thread::Builder::new()
        .name("tir-cook".into())
        .spawn(move || {
            while let Ok(mut req) = req_rx.recv() {
                // Skip straight to the newest queued request.
                while let Ok(newer) = req_rx.try_recv() {
                    req = newer;
                }
                let token = CancelToken::new();
                *lock(&current) = Some(token.clone());
                let run = std::panic::AssertUnwindSafe(|| {
                    cook_request(&engine, &req, &token, &resp_tx, budget);
                });
                if let Err(p) = std::panic::catch_unwind(run) {
                    let why = format!("the cook {}", crate::jobs::panic_text(p.as_ref()));
                    let _ = resp_tx.send(CookResponse::failed(req.rev, req.live, why));
                }
            }
        })?;
    Ok((tx, rx))
}

pub struct CookWorker {
    engine: Arc<Engine>,
    /// How big the viewport's textures may be; material weights are fitted to it here.
    budget: ViewBudget,
    /// The worker's channels; `None` while it could not be started. Inside a cell so that
    /// asking and polling need only `&self`, as they always have.
    chan: RefCell<Option<(Sender<CookRequest>, Receiver<CookResponse>)>>,
    current: Current,
    /// The newest request sent, `(rev, live)`, until it is answered.
    waiting: Cell<Option<(u64, bool)>>,
    /// A request that could not be sent at all, answered by the next poll.
    unsent: RefCell<Option<CookResponse>>,
}

impl CookWorker {
    /// A worker whose material weights fit wgpu's default limits (tests).
    #[cfg(test)]
    pub fn spawn(engine: Arc<Engine>) -> Self {
        Self::spawn_for(engine, ViewBudget::for_limits(&wgpu::Limits::default()))
    }

    /// A worker that fits material weights to `budget` (the viewport device's).
    pub fn spawn_for(engine: Arc<Engine>, budget: ViewBudget) -> Self {
        let current: Current = Arc::new(Mutex::new(None));
        let chan = spawn_thread(engine.clone(), current.clone(), budget).ok();
        CookWorker {
            engine,
            budget,
            chan: RefCell::new(chan),
            current,
            waiting: Cell::new(None),
            unsent: RefCell::new(None),
        }
    }

    /// Cancel the cook in progress and ask for `req`. The worker is started again when it is
    /// gone; when it cannot be, the next [`Self::poll`] answers `req` with the reason.
    pub fn request(&self, req: CookRequest) {
        let (rev, live) = (req.rev, req.live);
        if let Err(e) = self.send(req) {
            *self.unsent.borrow_mut() = Some(CookResponse::failed(rev, live, e));
        }
    }

    fn send(&self, req: CookRequest) -> Result<(), String> {
        if let Some(t) = lock(&self.current).as_ref() {
            t.cancel();
        }
        let id = (req.rev, req.live);
        let mut chan = self.chan.borrow_mut();
        let req = match chan.as_ref() {
            Some((tx, _)) => match tx.send(req) {
                Ok(()) => {
                    self.waiting.set(Some(id));
                    return Ok(());
                }
                Err(e) => e.0,
            },
            None => req,
        };
        let (tx, rx) = spawn_thread(self.engine.clone(), self.current.clone(), self.budget)
            .map_err(|e| format!("the cook could not start ({e})"))?;
        let sent = tx
            .send(req)
            .map_err(|_| "the cook stopped at once".to_string());
        *chan = Some((tx, rx));
        sent?;
        self.waiting.set(Some(id));
        Ok(())
    }

    /// How big the viewport's textures may be, as this worker fits material weights.
    pub fn budget(&self) -> ViewBudget {
        self.budget
    }

    /// `(nodes done, nodes to cook)` of the request being cooked now; `None` when the newest
    /// request was cancelled or nothing has started.
    pub fn progress(&self) -> Option<(u32, u32)> {
        lock(&self.current)
            .as_ref()
            .filter(|t| !t.is_cancelled())
            .map(|t| t.progress())
    }

    /// The node the cook in progress is working on now; `None` when nothing has started yet,
    /// the cook was cancelled, or it is only reading cached results.
    pub fn current_node(&self) -> Option<NodeId> {
        lock(&self.current)
            .as_ref()
            .filter(|t| !t.is_cancelled())
            .and_then(|t| t.current())
            .map(NodeId)
    }

    /// Stop the cook in progress and forget the request it was for: no answer comes.
    pub fn cancel(&self) {
        if let Some(t) = lock(&self.current).as_ref() {
            t.cancel();
        }
        self.waiting.set(None);
    }

    /// The newest answer, if any arrived. A worker that is gone while a request waits is
    /// answered with an error for that request.
    pub fn poll(&self) -> Option<CookResponse> {
        if let Some(r) = self.unsent.borrow_mut().take() {
            return Some(r);
        }
        let mut chan = self.chan.borrow_mut();
        let (_, rx) = chan.as_ref()?;
        let mut got = vec![];
        let gone = loop {
            match rx.try_recv() {
                Ok(r) => got.push(r),
                Err(TryRecvError::Empty) => break false,
                Err(TryRecvError::Disconnected) => break true,
            }
        };
        let mut last = newest(got);
        if let Some(r) = &last
            && !r.partial
            && self.waiting.get() == Some((r.rev, r.live))
        {
            self.waiting.set(None);
        }
        if gone {
            *chan = None;
            if last.is_none()
                && let Some((rev, live)) = self.waiting.take()
            {
                last = Some(CookResponse::failed(
                    rev,
                    live,
                    "the cook stopped unexpectedly; change anything to try again".into(),
                ));
            }
        }
        last
    }
}
impl Drop for CookWorker {
    /// Nobody will read the answer: the cook in progress stops, and the thread ends with it
    /// (its request channel closes), instead of cooking on with the GPU for nothing.
    fn drop(&mut self) {
        if let Some(t) = lock(&self.current).as_ref() {
            t.cancel();
        }
    }
}

/// The answer to show from the ones that arrived together: the last, except that a partial
/// pass never replaces a complete result of the same revision.
fn newest(got: impl IntoIterator<Item = CookResponse>) -> Option<CookResponse> {
    let mut last: Option<CookResponse> = None;
    for r in got {
        let keep_old = last
            .as_ref()
            .is_some_and(|l| l.rev == r.rev && !l.partial && r.partial);
        if !keep_old {
            last = Some(r);
        }
    }
    last
}

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::{CookCtx, DataKind, Extent, NodeImpl, NodeSchema, Params, PinSchema, Registry};

    /// A test node: makes a flat height, a colour, fails or panics, as its type says.
    struct Stub {
        schema: NodeSchema,
    }

    impl NodeImpl for Stub {
        fn schema(&self) -> &NodeSchema {
            &self.schema
        }
        fn cook(
            &self,
            ctx: &CookCtx,
            _: &[Option<Value>],
            _: &Params,
        ) -> Result<Vec<Value>, CookError> {
            match self.schema.type_id.as_str() {
                "panics" => panic!("a bug in a node"),
                "fails" => Err(CookError::Node("no colour today".into())),
                _ => Ok(vec![Value::Height(Arc::new(Field::new(
                    ctx.w, ctx.h, ctx.extent,
                )))]),
            }
        }
    }

    fn stub(type_id: &str, kind: DataKind) -> Stub {
        Stub {
            schema: NodeSchema::new(type_id, type_id, "Test", "")
                .output(PinSchema::new("out", kind)),
        }
    }

    fn engine() -> Arc<Engine> {
        let mut r = Registry::new();
        r.register(stub("flat", DataKind::Height));
        r.register(stub("panics", DataKind::Height));
        r.register(stub("fails", DataKind::Colour));
        Arc::new(Engine::new(Arc::new(r)))
    }

    fn request(graph: &Graph, node: NodeId, rev: u64) -> CookRequest {
        CookRequest {
            rev,
            graph: graph.clone(),
            node,
            target: CookTarget::square(16, Extent::default()),
            project_dir: None,
            thumbs: vec![],
            thumb_res: 8,
            colour_node: None,
            water_node: None,
            coarse_res: None,
            mask_overlay: None,
            overlay_rev: 0,
            material: None,
            live: false,
        }
    }

    fn answer(w: &CookWorker) -> CookResponse {
        let t0 = Instant::now();
        loop {
            if let Some(r) = w.poll() {
                return r;
            }
            assert!(t0.elapsed().as_secs() < 60, "no answer");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[test]
    fn a_panicking_cook_is_answered_with_an_error_and_the_worker_carries_on() {
        let mut g = Graph::new();
        let bad = g.add_node("panics", Params::new(), [0.0; 2]);
        let good = g.add_node("flat", Params::new(), [0.0; 2]);
        let w = CookWorker::spawn(engine());
        w.request(request(&g, bad, 1));
        let r = answer(&w);
        assert_eq!(r.rev, 1);
        let e = r.result.expect_err("an error").to_string();
        assert!(e.contains("a bug in a node"), "{e}");
        w.request(request(&g, good, 2));
        let r = answer(&w);
        assert!(r.rev == 2 && r.result.is_ok());
    }

    #[test]
    fn a_failing_colour_cook_is_said_beside_a_good_height() {
        let mut g = Graph::new();
        let h = g.add_node("flat", Params::new(), [0.0; 2]);
        let c = g.add_node("fails", Params::new(), [0.0; 2]);
        let w = CookWorker::spawn(engine());
        let mut req = request(&g, h, 3);
        req.colour_node = Some(c);
        w.request(req);
        let r = answer(&w);
        assert!(r.result.is_ok() && r.colour.is_none());
        assert_eq!(r.side_errors, ["Colour: no colour today"]);
    }

    #[test]
    fn a_gone_worker_answers_the_waiting_request_and_starts_again() {
        let mut g = Graph::new();
        let good = g.add_node("flat", Params::new(), [0.0; 2]);
        let w = CookWorker::spawn(engine());
        // The worker's thread is gone (its channels dropped) with request 5 waiting.
        *w.chan.borrow_mut() = Some((channel().0, channel().1));
        w.waiting.set(Some((5, false)));
        let r = w.poll().expect("an answer for the waiting request");
        assert!(r.rev == 5 && r.result.is_err());
        assert!(w.poll().is_none());
        w.request(request(&g, good, 6));
        assert!(answer(&w).result.is_ok(), "a new worker cooks");
    }

    #[test]
    fn a_partial_pass_never_replaces_a_complete_result_of_its_revision() {
        let mk = |rev, partial| {
            let mut r = CookResponse::failed(rev, false, String::new());
            r.partial = partial;
            r
        };
        let pick = |v: Vec<CookResponse>| newest(v).map(|r| (r.rev, r.partial));
        assert_eq!(pick(vec![mk(1, false), mk(1, true)]), Some((1, false)));
        assert_eq!(pick(vec![mk(1, true), mk(1, false)]), Some((1, false)));
        assert_eq!(pick(vec![mk(1, false), mk(2, true)]), Some((2, true)));
        assert_eq!(pick(vec![]), None);
    }

    /// Material weights bigger than the viewport may hold are shrunk on the cook worker, so
    /// the UI thread never averages them down.
    #[test]
    fn material_weights_arrive_fitted_to_the_view_budget() {
        let engine = Arc::new(Engine::new(tir_nodes::shared_registry()));
        let mut g = Graph::new();
        let n = g.add_node(
            "fractal_noise",
            tir_nodes::shared_registry()
                .schema("fractal_noise")
                .unwrap()
                .default_params(),
            [0.0; 2],
        );
        let budget = ViewBudget {
            max_side: 16,
            max_bytes: 1 << 30,
        };
        let w = CookWorker::spawn_for(engine, budget);
        let mut req = request(&g, n, 1);
        req.target = CookTarget::square(64, Extent::default());
        req.material = Some(MaterialRequest {
            materials: tir_core::Materials::starter(),
            show: None,
            textured: false,
        });
        w.request(req);
        let r = answer(&w);
        let (_, packed) = r.material_look.expect("a material look");
        assert!(
            packed.w <= 16 && packed.h <= 16,
            "{}x{}",
            packed.w,
            packed.h
        );
    }
}

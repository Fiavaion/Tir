//! Background cook worker. The UI never waits on a cook (PRD §5.1): it sends a request, cancels
//! the previous one, and picks up the newest result when it arrives.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tir_core::{
    CancelToken, CookError, CookTarget, Engine, EngineStats, Field, Graph, NodeId, Value,
};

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
    pub millis: f64,
    /// True for the quick low-resolution pass; the full result follows with the same `rev`.
    pub partial: bool,
    /// From a request made while a brush stroke was painted (`CookRequest::live`).
    pub live: bool,
}

pub struct CookWorker {
    tx: Sender<CookRequest>,
    rx: Receiver<CookResponse>,
    current: Arc<Mutex<Option<CancelToken>>>,
}

impl CookWorker {
    pub fn spawn(engine: Arc<Engine>) -> Self {
        let (tx, req_rx) = channel::<CookRequest>();
        let (resp_tx, rx) = channel::<CookResponse>();
        let current: Arc<Mutex<Option<CancelToken>>> = Arc::new(Mutex::new(None));
        let cur2 = current.clone();
        std::thread::Builder::new()
            .name("tir-cook".into())
            .spawn(move || {
                while let Ok(mut req) = req_rx.recv() {
                    // Skip straight to the newest queued request.
                    while let Ok(newer) = req_rx.try_recv() {
                        req = newer;
                    }
                    let token = CancelToken::new();
                    *cur2.lock().unwrap() = Some(token.clone());
                    let t0 = Instant::now();
                    // Height, colour and water for one target resolution.
                    let pass = |target: &CookTarget| {
                        let (result, stats) = match engine.cook(
                            &req.graph,
                            req.node,
                            target,
                            &token,
                            req.project_dir.as_deref(),
                        ) {
                            Ok((v, s)) => (Ok(v), s),
                            Err(e) => (Err(e), EngineStats::default()),
                        };
                        if matches!(result, Err(CookError::Cancelled)) {
                            return None;
                        }
                        let colour = req
                            .colour_node
                            .and_then(|cn| {
                                engine
                                    .cook(
                                        &req.graph,
                                        cn,
                                        target,
                                        &token,
                                        req.project_dir.as_deref(),
                                    )
                                    .ok()
                            })
                            .and_then(|(v, _)| {
                                v.into_iter().find(|v| matches!(v, Value::Colour(_)))
                            });
                        let water = req.water_node.and_then(|(wn, pin)| {
                            engine
                                .cook(&req.graph, wn, target, &token, req.project_dir.as_deref())
                                .ok()
                                .and_then(|(v, _)| v.into_iter().nth(pin))
                        });
                        let mask = req.mask_overlay.as_ref().and_then(|o| {
                            let (v, _) = engine
                                .cook(
                                    &req.graph,
                                    o.source.node,
                                    target,
                                    &token,
                                    req.project_dir.as_deref(),
                                )
                                .ok()?;
                            let v = v.into_iter().nth(o.source.pin as usize)?;
                            let px_per_metre = target.w as f32 / target.extent.size_m[0];
                            crate::masks_ui::effective_mask(v, o, px_per_metre).map(Arc::new)
                        });
                        // A material paints the preview with its layers' mean colours.
                        let mut colour = colour;
                        let mut material_mask = None;
                        let mut material_look = None;
                        if let (Some(mr), Ok(v)) = (&req.material, &result)
                            && let Some(h) = v.first().and_then(|v| v.field())
                            && let Ok(pv) = tir_cli::materials::preview(
                                &req.graph,
                                &engine,
                                &mr.materials,
                                req.colour_node,
                                h,
                                target,
                                &token,
                                req.project_dir.as_deref(),
                                mr.textured,
                            )
                        {
                            colour = Some(Value::Colour(pv.colour));
                            material_mask = mr.show.and_then(|(i, _)| pv.weights.get(i).cloned());
                            material_look = Some((pv.look, pv.packed));
                        }
                        Some((
                            result,
                            stats,
                            colour,
                            water,
                            (mask, material_mask, material_look),
                        ))
                    };
                    if let Some(c) = req.coarse_res.filter(|&c| c < req.target.w) {
                        let coarse = CookTarget::square(c, req.target.extent);
                        match pass(&coarse) {
                            None => continue,
                            Some((
                                result,
                                stats,
                                colour,
                                water,
                                (mask, material_mask, material_look),
                            )) => {
                                let _ = resp_tx.send(CookResponse {
                                    rev: req.rev,
                                    result,
                                    stats,
                                    thumbs: Vec::new(),
                                    colour,
                                    water,
                                    mask,
                                    overlay: req.mask_overlay.clone(),
                                    overlay_rev: req.overlay_rev,
                                    material_mask,
                                    material_show: req.material.as_ref().and_then(|m| m.show),
                                    material_look,
                                    millis: t0.elapsed().as_secs_f64() * 1000.0,
                                    partial: true,
                                    live: req.live,
                                });
                            }
                        }
                    }
                    let Some((result, stats, colour, water, (mask, material_mask, material_look))) =
                        pass(&req.target)
                    else {
                        continue;
                    };
                    let millis = t0.elapsed().as_secs_f64() * 1000.0;
                    let mut thumbs = Vec::new();
                    let tt = CookTarget::square(req.thumb_res, req.target.extent);
                    for id in &req.thumbs {
                        if token.is_cancelled() {
                            break;
                        }
                        if let Ok((v, _)) =
                            engine.cook(&req.graph, *id, &tt, &token, req.project_dir.as_deref())
                            && let Some(first) = v.into_iter().next()
                        {
                            thumbs.push((*id, first));
                        }
                    }
                    let _ = resp_tx.send(CookResponse {
                        rev: req.rev,
                        result,
                        stats,
                        thumbs,
                        colour,
                        water,
                        mask,
                        overlay: req.mask_overlay.clone(),
                        overlay_rev: req.overlay_rev,
                        material_mask,
                        material_show: req.material.as_ref().and_then(|m| m.show),
                        material_look,
                        millis,
                        partial: req.live,
                        live: req.live,
                    });
                }
            })
            .expect("cook thread");
        CookWorker { tx, rx, current }
    }

    pub fn request(&self, req: CookRequest) {
        if let Some(t) = self.current.lock().unwrap().as_ref() {
            t.cancel();
        }
        let _ = self.tx.send(req);
    }

    /// `(nodes done, nodes to cook)` of the request being cooked now; `None` when the newest
    /// request was cancelled or nothing has started.
    pub fn progress(&self) -> Option<(u32, u32)> {
        self.current
            .lock()
            .unwrap()
            .as_ref()
            .filter(|t| !t.is_cancelled())
            .map(|t| t.progress())
    }

    pub fn poll(&self) -> Option<CookResponse> {
        let mut last: Option<CookResponse> = None;
        while let Ok(r) = self.rx.try_recv() {
            // A partial pass never replaces a complete result of the same revision.
            let keep_old = last
                .as_ref()
                .is_some_and(|l| l.rev == r.rev && !l.partial && r.partial);
            if !keep_old {
                last = Some(r);
            }
        }
        last
    }
}

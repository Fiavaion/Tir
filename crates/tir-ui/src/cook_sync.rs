//! Keeping the view in step with the project: what to ask the cook worker for, when, and what
//! to do with its answers. The UI only sends requests and reads answers; it never waits.

use crate::cook::{self, CookRequest};
use crate::notices::Level;
use crate::{BIG_PREVIEW_RES, TirApp, canvas, tool_ui};
use std::sync::Arc;
use tir_core::{CookTarget, DataKind, Graph, NodeId, Value};

/// The size of the quick terrain cooks while a brush stroke is painted.
pub(crate) const LIVE_RES: u32 = 256;

/// The notice key for a cook that failed (or a colour, water, mask or material beside it).
pub(crate) const COOK_NOTICE: &str = "cook";

/// The notice key for what nodes warned while cooking; it stands while the warnings do.
pub(crate) const WARN_NOTICE: &str = "cook-warnings";

/// A one-off high-resolution look at the current graph ("Preview at 8K"), shown until the
/// graph next changes. The saved preview size is not touched.
#[derive(Clone, Copy)]
pub(crate) struct BigPreview {
    pub(crate) res: u32,
    /// The `cook_rev` it was asked for; any other revision means the graph changed.
    pub(crate) rev: u64,
}

/// The nodes a cook request names, found in one walk of the graph.
struct Plan {
    node: NodeId,
    thumbs: Vec<NodeId>,
    colour_node: Option<NodeId>,
    water_node: Option<(NodeId, usize)>,
}

/// The node whose result the viewport shows for viewed node `n`, and the colour node that
/// paints it when `n` is one: `n` itself, except that a Foliage Scatter shows the terrain its
/// plants stand on (its height input), with the plants on it, rather than its preview mask as
/// if it were ground; and a colour node (Surface Colour) shows the land it paints, painted by
/// it, rather than nothing (T-019). Both take that land on pin 0.
fn ground(graph: &Graph, reg: &tir_core::Registry, n: NodeId) -> (NodeId, Option<NodeId>) {
    let Some(node) = graph.nodes.get(&n) else {
        return (n, None);
    };
    let colour = reg
        .schema(&node.type_id)
        .and_then(|s| s.outputs.first())
        .is_some_and(|o| o.kind == DataKind::Colour);
    if (colour || node.type_id == tir_nodes::foliage::FOLIAGE_SCATTER)
        && let Some(w) = graph.input_wire(tir_core::PinRef { node: n, pin: 0 })
    {
        return (w.from.node, colour.then_some(n));
    }
    (n, None)
}

/// What to cook in `graph`: the solo or result node when it is fully wired, else the last
/// fully wired height or mask node; the newest colour node; the newest water output among the
/// nodes wired to the land shown; and (for a full cook) every node with an output for its
/// thumbnail. `None` when nothing can cook.
fn plan(graph: &Graph, reg: &tir_core::Registry, solo: Option<NodeId>, live: bool) -> Option<Plan> {
    let schema = |id: &NodeId| reg.schema(&graph.nodes[id].type_id);
    let wired: Vec<NodeId> = graph.cookable_in_order(|n, pin| {
        reg.schema(&n.type_id)
            .and_then(|s| s.inputs.get(pin as usize))
            .is_some_and(|p| !p.optional)
    });
    let (preferred, painted) = solo
        .filter(|n| graph.nodes.contains_key(n))
        .or_else(|| graph.result_node())
        .map(|n| ground(graph, reg, n))
        .unzip();
    let painted = painted.flatten();
    // Fall back to the last fully wired height-producing node when the preferred one cannot cook.
    let fallback = wired.iter().rev().copied().find(|id| {
        schema(id)
            .and_then(|s| s.outputs.first())
            .is_some_and(|o| matches!(o.kind, DataKind::Height | DataKind::Mask))
    });
    let node = preferred.filter(|n| wired.contains(n)).or(fallback)?;
    let thumbs = if live {
        vec![]
    } else {
        graph
            .nodes
            .keys()
            .copied()
            .filter(|id| schema(id).is_some_and(|s| !s.outputs.is_empty()))
            .collect()
    };
    let order = graph.topo_order();
    // The colour node viewed, when its land is what is shown; else the newest.
    let colour_node = painted.filter(|_| preferred == Some(node)).or_else(|| {
        order.iter().rev().copied().find(|id| {
            schema(id).is_some_and(|s| {
                s.outputs
                    .first()
                    .is_some_and(|o| o.kind == DataKind::Colour)
            })
        })
    });
    // The newest water output among the nodes wired to the land shown, through any chain of
    // wires: Rivers under it, or a lake fill beside it fed by the same Rivers. A node with no
    // wires to it, such as a Scene just inserted as a group, changes nothing on screen (T-018).
    let mut linked = std::collections::BTreeSet::from([node]);
    let mut todo = vec![node];
    while let Some(n) = todo.pop() {
        for w in &graph.wires {
            let other = match (w.from.node == n, w.to.node == n) {
                (true, _) => w.to.node,
                (_, true) => w.from.node,
                _ => continue,
            };
            if linked.insert(other) {
                todo.push(other);
            }
        }
    }
    let water_node = order
        .iter()
        .rev()
        .filter(|id| linked.contains(id))
        .find_map(|id| {
            schema(id)
                .and_then(|s| s.outputs.iter().position(|o| o.name == "water"))
                .map(|pin| (*id, pin))
        });
    Some(Plan {
        node,
        thumbs,
        colour_node,
        water_node,
    })
}

impl TirApp {
    /// The size cooks are asked for: the one-off big preview while it is on, else the saved one.
    pub(crate) fn cook_res(&self) -> u32 {
        self.big_preview.map_or(self.preview_res, |b| b.res)
    }

    /// "Preview at 8K": cook the current graph once at [`BIG_PREVIEW_RES`] and show it until the
    /// graph next changes. Refuses, in words, when this computer cannot hold it.
    pub(crate) fn start_big_preview(&mut self) {
        let graph = self.core.graph();
        if let Err(msg) = tir_cli::check_build_memory(graph, &self.engine, BIG_PREVIEW_RES, false) {
            self.core.status = format!("Not enough memory for an 8K preview. {msg}");
            return;
        }
        self.big_preview = Some(BigPreview {
            res: BIG_PREVIEW_RES,
            rev: self.core.cook_rev,
        });
        self.force_cook = true;
        self.core.status = "Cooking an 8K preview. Change anything to stop it.".into();
    }

    /// Stop the 8K preview, or drop it, and go back to the normal preview size.
    pub(crate) fn end_big_preview(&mut self) {
        if self.big_preview.take().is_some() {
            self.force_cook = true;
        }
    }

    /// Stop the cook in progress, whatever its size. The 8K preview goes back to the normal
    /// size; any other cook stays stopped until the project changes or `cook_again`.
    pub(crate) fn cancel_cook(&mut self) {
        self.worker.cancel();
        self.cook_started = None;
        if self.big_preview.is_some() {
            self.end_big_preview();
            return;
        }
        self.cook_cancelled = Some(self.core.cook_rev);
        self.core.status = "Cook stopped. Change anything, or press Cook again.".into();
    }

    /// Cook again after [`Self::cancel_cook`].
    pub(crate) fn cook_again(&mut self) {
        self.cook_cancelled = None;
        self.force_cook = true;
    }

    pub(crate) fn request_cook(&mut self) {
        self.send_cook(self.core.graph().clone(), false);
    }

    /// Cook the terrain at low resolution with the brush stroke painted or sculpted so far, or
    /// the path point or shape where it is dragged to: the view keeps up while the edit is made, and the full
    /// cook follows when it is added.
    pub(crate) fn request_live_cook(&mut self) {
        let live = self
            .paint
            .live_graph(&self.core)
            .or_else(|| self.paths.live_graph(&self.core))
            .or_else(|| self.shapes.live_graph(&self.core))
            .or_else(|| self.sculpt.live_graph(&self.core));
        if let Some(g) = live {
            self.big_preview = None;
            self.send_cook(g, true);
        }
    }

    /// Bring the engine's holds in line with the project: none from a project replaced since
    /// the last sync but the results it saved for its frozen nodes, then the freezes,
    /// unfreezes, undos and redos since, in order.
    pub(crate) fn sync_holds(&mut self) {
        if self.held_load != self.core.load_count {
            self.engine.clear_holds();
            self.held_load = self.core.load_count;
            // The engine keeps them from here on (a save takes them back from it), and so
            // does the app, for a new engine; the project does not, so its copies (recovery,
            // presets) stay small.
            let load = self.core.load_count;
            if self.opened_frozen.0 != load {
                self.opened_frozen = (load, std::mem::take(&mut self.core.project.frozen));
            }
            self.engine
                .restore_frozen(&self.core.project.graph, &self.opened_frozen.1);
        }
        let events = std::mem::take(&mut self.core.hold_events);
        self.engine
            .sync_frozen_after(&self.core.project.graph, &events);
    }

    /// Nothing in the graph can cook (it is empty, or no node has all it needs wired in): the
    /// view shows no terrain, a cook still running for the old graph is stopped and its answer
    /// is not waited for.
    fn nothing_to_cook(&mut self) {
        self.worker.cancel();
        self.result = None;
        self.colour_result = None;
        self.water_result = None;
        self.material_look = None;
        self.cooked_rev = self.core.cook_rev;
        self.cook_partial = false;
        self.cook_started = None;
        self.viewport.dirty = true;
        self.core.notices.clear(COOK_NOTICE);
        self.take_warnings(&[]);
    }

    fn send_cook(&mut self, graph: Graph, live: bool) {
        self.sync_holds();
        let Some(plan) = plan(&graph, &self.core.registry, self.core.solo, live) else {
            if !live {
                self.nothing_to_cook();
            }
            return;
        };
        let res = self.cook_res();
        if !live {
            self.cook_started = Some(crate::clock::now());
        }
        self.worker.request(CookRequest {
            rev: self.core.cook_rev,
            graph,
            node: plan.node,
            target: CookTarget::square(
                if live { LIVE_RES.min(res) } else { res },
                self.core.project.meta.extent,
            ),
            // An untitled copy reads its assets from the staging folder until it is saved.
            project_dir: self
                .core
                .project
                .dir
                .clone()
                .or_else(|| self.presets.staging_dir(self.core.load_count)),
            thumbs: plan.thumbs,
            thumb_res: 64,
            colour_node: plan.colour_node,
            water_node: plan.water_node,
            // The 8K look goes straight to its one pass: the bar then counts a single run.
            coarse_res: (res > 256 && !live && self.big_preview.is_none()).then_some(256),
            mask_overlay: self.mask_view.overlay.clone().filter(|_| !live),
            overlay_rev: self.mask_view.rev,
            material: self
                .core
                .project
                .materials
                .clone()
                .map(|materials| cook::MaterialRequest {
                    materials,
                    show: self.materials.shown_request().filter(|_| !live),
                    textured: self.viewport.settings.textured,
                }),
            live,
        });
    }

    /// Node `n`'s Paint Mask as cooked for the Mask view at the preview size, when that cook
    /// is complete and current.
    pub(crate) fn cooked_paint_mask(&self, n: NodeId) -> Option<Arc<tir_core::Field>> {
        let current = self.cooked_rev == self.core.cook_rev
            && !self.cook_partial
            && self.mask_view.cooked == self.mask_view.rev
            && self
                .mask_view
                .overlay
                .as_ref()
                .is_some_and(|o| o.source.node == n && o.source.pin == 0);
        self.mask_view.mask.clone().filter(|_| current)
    }

    /// Take the cook worker's newest answer. A failed cook (or a colour, water, mask or
    /// material beside it) is a notice that stays until a cook succeeds; the status line is
    /// never touched, so what it says is not wiped by every cook.
    pub(crate) fn poll_cook(&mut self, ctx: &egui::Context) {
        let Some(resp) = self.worker.poll() else {
            return;
        };
        if !tool_ui::take_cook_result(
            &mut self.paint,
            &mut self.paths,
            &mut self.shapes,
            &mut self.sculpt,
            resp.rev,
            self.cooked_rev,
            resp.live,
        ) {
            return;
        }
        self.cooked_rev = resp.rev;
        if !resp.partial {
            self.cook_started = None;
        }
        self.last_cook_ms = resp.millis;
        self.last_nodes_cooked = resp.stats.cooked;
        self.cook_partial = resp.partial;
        self.mask_view
            .accept(resp.overlay_rev, &resp.overlay, resp.mask, resp.partial);
        self.materials
            .accept(resp.material_show, resp.material_mask, resp.partial);
        if !resp.partial && !resp.live {
            self.take_warnings(&resp.stats.warnings);
        }
        match resp.result {
            Ok(v) => {
                self.colour_result = match resp.colour {
                    Some(Value::Colour(c)) => Some(c),
                    _ => None,
                };
                self.water_result = resp.water.as_ref().and_then(|v| v.field().cloned());
                self.material_look = resp.material_look;
                self.result = Some(v);
                self.viewport.dirty = true;
                match resp.side_errors.is_empty() {
                    true => self.core.notices.clear(COOK_NOTICE),
                    false => self.core.notices.set(
                        COOK_NOTICE,
                        Level::Warning,
                        format!(
                            "Part of the preview could not be made, so it is left out. {}",
                            resp.side_errors.join(" ")
                        ),
                    ),
                }
            }
            Err(e) => self
                .core
                .notices
                .set(COOK_NOTICE, Level::Error, format!("Cook error: {e}")),
        }
        for (id, v) in resp.thumbs {
            let img = canvas::thumbnail_image(&v);
            match self.core.thumbs.get_mut(&id) {
                Some(t) => t.set(img, egui::TextureOptions::LINEAR),
                None => {
                    let t = ctx.load_texture(
                        format!("thumb-{}", id.0),
                        img,
                        egui::TextureOptions::LINEAR,
                    );
                    self.core.thumbs.insert(id, t);
                }
            }
        }
        ctx.request_repaint();
    }

    /// Show what nodes warned in a complete cook: a badge on each, and one notice that stands
    /// until a cook has none.
    pub(crate) fn take_warnings(&mut self, warnings: &[(NodeId, Vec<String>)]) {
        self.core.node_warnings = warnings.iter().cloned().collect();
        let text: Vec<&str> = warnings
            .iter()
            .flat_map(|(_, w)| w.iter().map(String::as_str))
            .collect();
        if text.is_empty() {
            self.core.notices.clear(WARN_NOTICE);
        } else {
            self.core.notices.set(
                WARN_NOTICE,
                Level::Warning,
                format!("The result is not what you asked for. {}", text.join(" ")),
            );
        }
    }

    /// Ask for a cook when the view is behind the project (one request per revision), and keep
    /// frames coming until the answer is in.
    pub(crate) fn keep_cook_current(&mut self, ctx: &egui::Context) {
        // Any change to the graph ends the 8K look; the normal preview comes back.
        if self
            .big_preview
            .is_some_and(|b| b.rev != self.core.cook_rev)
        {
            self.big_preview = None;
        }
        if self.cook_cancelled != Some(self.core.cook_rev) {
            self.cook_cancelled = None;
        } else if !self.force_cook {
            return;
        }
        let stale = self.cooked_rev != self.core.cook_rev
            || self.force_cook
            || self.mask_view.needs_cook()
            || self.materials.needs_cook()
            || self.viewport.textured_requested != self.viewport.textured_rev;
        if !stale {
            return;
        }
        // Only one request per rev: remember the revs we asked for.
        if self.viewport.requested_rev != self.core.cook_rev
            || self.mask_view.requested != self.mask_view.rev
            || self.materials.requested != self.materials.view_rev
            || self.viewport.textured_requested != self.viewport.textured_rev
            || self.force_cook
        {
            self.force_cook = false;
            self.viewport.textured_requested = self.viewport.textured_rev;
            self.viewport.requested_rev = self.core.cook_rev;
            self.mask_view.requested = self.mask_view.rev;
            self.materials.requested = self.materials.view_rev;
            self.request_cook();
        }
        // Nothing could cook: there is no answer to keep frames coming for.
        if self.result.is_none()
            && self.cook_started.is_none()
            && self.cooked_rev == self.core.cook_rev
        {
            return;
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(30));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panels::tests::app;
    use tir_core::{CancelToken, Engine, Extent, ParamValue, PinRef};

    /// A Mountain into a Thermal Erode; on a 1 m patch a long Age needs far more steps than
    /// the cap allows.
    fn erosion(age: f32) -> (Graph, NodeId) {
        let mut g = Graph::new();
        let m = g.add_node("mountain", Default::default(), [0.0, 0.0]);
        let mut params = tir_core::Params::new();
        params.insert("age".into(), ParamValue::Float(age));
        let t = g.add_node("thermal_erode", params, [1.0, 0.0]);
        g.connect(PinRef { node: m, pin: 0 }, PinRef { node: t, pin: 0 })
            .unwrap();
        (g, t)
    }

    fn cook(engine: &Engine, g: &Graph, n: NodeId) -> Vec<(NodeId, Vec<String>)> {
        let target = CookTarget::square(8, Extent::square(1.0));
        engine
            .cook(g, n, &target, &CancelToken::new(), None)
            .unwrap()
            .1
            .warnings
    }

    #[test]
    fn a_cook_that_warns_shows_it_again_from_the_cache_until_the_cause_is_fixed() {
        let Some((_one, mut app)) = app() else {
            return;
        };
        let (g, t) = erosion(20000.0);
        let engine = Engine::new(app.core.registry.clone());

        let warnings = cook(&engine, &g, t);
        assert_eq!(warnings.len(), 1, "the cap warns: {warnings:?}");
        app.take_warnings(&warnings);
        assert!(app.core.node_warnings[&t][0].starts_with("Thermal Erode: "));
        let notice = app.core.notices.get(WARN_NOTICE).expect("a notice stands");
        assert_eq!(notice.level, Level::Warning);
        assert!(notice.text.contains("Thermal Erode: "), "{}", notice.text);

        // The same cook again is answered from the cache and still says it.
        let again = cook(&engine, &g, t);
        assert_eq!(again, warnings);
        app.take_warnings(&again);
        assert!(app.core.node_warnings.contains_key(&t));

        // Fixing the cause clears the badge and the notice.
        let (fixed_graph, t) = erosion(1.0);
        let fixed = cook(&engine, &fixed_graph, t);
        assert!(fixed.is_empty());
        app.take_warnings(&fixed);
        assert!(app.core.node_warnings.is_empty());
        assert!(app.core.notices.get(WARN_NOTICE).is_none());
    }

    #[test]
    fn a_new_project_has_no_warnings_left_over() {
        let Some((_one, mut app)) = app() else {
            return;
        };
        app.take_warnings(&[(NodeId(1), vec!["Thermal Erode: too many steps.".into()])]);
        app.core.load_project(tir_project::Project::new("Untitled"));
        assert!(app.core.node_warnings.is_empty());
        assert!(app.core.notices.get(WARN_NOTICE).is_none());
    }

    /// Viewing a Foliage Scatter shows the terrain under it (its height input), not its preview
    /// mask; any other node shows itself.
    #[test]
    fn a_viewed_foliage_scatter_shows_the_terrain_it_stands_on() {
        let reg = tir_nodes::registry();
        let mut g = Graph::new();
        let add = |g: &mut Graph, t: &str| {
            g.add_node(t, reg.schema(t).unwrap().default_params(), [0.0, 0.0])
        };
        let hills = add(&mut g, "mountain");
        let scatter = add(&mut g, tir_nodes::foliage::FOLIAGE_SCATTER);
        g.connect(
            PinRef {
                node: hills,
                pin: 0,
            },
            PinRef {
                node: scatter,
                pin: 0,
            },
        )
        .unwrap();
        assert_eq!(plan(&g, &reg, Some(scatter), true).unwrap().node, hills);
        assert_eq!(plan(&g, &reg, Some(hills), true).unwrap().node, hills);
        // A scatter with no height wired in stays itself.
        let lone = add(&mut g, tir_nodes::foliage::FOLIAGE_SCATTER);
        assert_eq!(ground(&g, &reg, lone), (lone, None));
    }

    /// With no Output set, Surface Colour wired last is the result; the view shows the land it
    /// paints, painted by it, not nothing (T-019: "Add a node to see terrain").
    #[test]
    fn a_colour_node_as_the_result_shows_the_land_it_paints() {
        let reg = tir_nodes::registry();
        let mut g = Graph::new();
        let mut last = None;
        let mut chain = vec![];
        for t in [
            "fractal_noise",
            "warp",
            "erosion",
            "rivers",
            "surface_colour",
        ] {
            let n = g.add_node(t, reg.schema(t).unwrap().default_params(), [0.0, 0.0]);
            if let Some(from) = last {
                g.connect(PinRef { node: from, pin: 0 }, PinRef { node: n, pin: 0 })
                    .unwrap();
            }
            last = Some(n);
            chain.push(n);
        }
        let (rivers, colour) = (chain[3], chain[4]);
        assert_eq!(g.output, None);
        assert_eq!(g.result_node(), Some(colour), "the last sink is the result");
        let p = plan(&g, &reg, None, false).expect("the chain cooks");
        assert_eq!(p.node, rivers, "the land Surface Colour paints");
        assert_eq!(p.colour_node, Some(colour));
        assert_eq!(p.water_node, Some((rivers, 1)), "Rivers' water");
        // Viewing it shows the same; viewing Rivers shows Rivers, still painted.
        let viewed = plan(&g, &reg, Some(colour), false).unwrap();
        assert_eq!((viewed.node, viewed.colour_node), (rivers, Some(colour)));
        let viewed = plan(&g, &reg, Some(rivers), false).unwrap();
        assert_eq!((viewed.node, viewed.colour_node), (rivers, Some(colour)));
    }

    fn rolling_hills() -> Graph {
        let dir = tempfile::tempdir().unwrap();
        let p = tir_learn::build_recipe("rolling-hills", &dir.path().join("r.tir")).unwrap();
        p.graph
    }

    /// The view's water and colour before the rule followed the wires: the newest anywhere.
    fn newest(g: &Graph, reg: &tir_core::Registry) -> (Option<NodeId>, Option<(NodeId, usize)>) {
        let schema = |id: &NodeId| reg.schema(&g.nodes[id].type_id);
        let order = g.topo_order();
        let colour = order.iter().rev().copied().find(|id| {
            schema(id).is_some_and(|s| {
                s.outputs
                    .first()
                    .is_some_and(|o| o.kind == DataKind::Colour)
            })
        });
        let water = order.iter().rev().find_map(|id| {
            schema(id)
                .and_then(|s| s.outputs.iter().position(|o| o.name == "water"))
                .map(|pin| (*id, pin))
        });
        (colour, water)
    }

    /// A Scene inserted as a group, its exit wired to nothing, leaves the view's water and
    /// colour as they were (T-018: Caldera's lake was drawn over Rolling Hills).
    #[test]
    fn a_scene_inserted_as_a_group_leaves_the_views_water_and_colour_alone() {
        let reg = tir_nodes::registry();
        let mut g = rolling_hills();
        let before = plan(&g, &reg, None, false).expect("Rolling Hills cooks");
        assert!(before.water_node.is_some(), "Rolling Hills has water");
        let insert = tir_learn::insert_scene_as_group(&g, "caldera", [900.0, 0.0]).unwrap();
        insert.apply(&mut g).unwrap();
        let after = plan(&g, &reg, None, false).unwrap();
        assert_eq!(after.node, before.node, "the result is the same node");
        assert_eq!(after.water_node, before.water_node, "the host's water");
        assert_eq!(after.colour_node, before.colour_node, "the host's colour");
        // Viewing a node inside the group shows that node's own water.
        let (_, caldera_water) = newest(&g, &reg);
        let (lake, _) = caldera_water.expect("Caldera brings its water");
        assert_ne!(Some(lake), before.water_node.map(|w| w.0));
        let viewed = plan(&g, &reg, Some(lake), false).unwrap();
        assert_eq!(viewed.water_node.map(|w| w.0), Some(lake));
    }

    /// No shipped Scene or Recipe looks different: the water and colour shown with nothing
    /// soloed are the ones the old rule picked.
    #[test]
    fn every_shipped_landscape_keeps_its_water_and_colour() {
        let reg = tir_nodes::registry();
        let dir = tempfile::tempdir().unwrap();
        let mut graphs: Vec<(String, Graph)> = tir_learn::all_scenes()
            .into_iter()
            .map(|s| {
                let g = tir_project::graph_from_toml(s.graph_toml).unwrap();
                (s.slug.to_string(), g)
            })
            .collect();
        for r in tir_learn::all_recipes() {
            let p = tir_learn::build_recipe(r.slug, &dir.path().join(r.slug)).unwrap();
            graphs.push((r.slug.to_string(), p.graph));
        }
        assert!(graphs.len() > 30, "{} landscapes", graphs.len());
        for (slug, g) in graphs {
            let Some(p) = plan(&g, &reg, None, false) else {
                continue;
            };
            assert_eq!((p.colour_node, p.water_node), newest(&g, &reg), "{slug}");
        }
    }
}

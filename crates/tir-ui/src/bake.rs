//! Bake to image: a node's height cooked at the project's build size on a worker, written into
//! the project's `assets` folder as a 16-bit picture spanning its own lowest to highest height,
//! then, as one undo step, an Image In reading that picture and an empty Sculpt node take over
//! the node's height wires, so painting on the terrain no longer recooks everything above it.
//!
//! The graph change is [`bake_step`], a pure function of the graph, and the cook and write is
//! [`cook_and_write`], so both are tested without a window. Esc or opening another project
//! stops a bake, and nothing is written.

use crate::jobs::{Job, Poll};
use crate::{Mode, TirApp};
use std::path::{Path, PathBuf};
use tir_core::{
    Action, CancelToken, CookTarget, DataKind, Engine, Field, Graph, Node, NodeId, ParamKind,
    ParamValue, PinRef, Registry, Wire,
};

/// The menu entry, the button and the undo step's name.
pub(crate) const BAKE: &str = "Bake to image";
/// The button's and the menu entry's help line.
pub(crate) const HELP: &str = "Freezes this node's height into a picture in the project folder and puts an Image In and a Sculpt node in its place, so you can paint on it without recooking everything above.";
/// What a stopped bake says.
pub(crate) const STOPPED: &str = "Bake stopped; nothing was written.";
const IMAGE_IN: &str = "image_in";
/// How far right of the baked node Image In goes, and Sculpt right of that, on the canvas.
const STEP_X: f32 = 260.0;
/// A little below the baked node's row, so the new nodes do not land on the one it fed.
const DROP_Y: f32 = 120.0;

/// A picture written by a bake: its path in the project (as Image In keeps it), where it is on
/// disk, and the heights its black and white stand for.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Baked {
    pub rel: String,
    pub path: PathBuf,
    pub lo: f32,
    pub hi: f32,
}

/// A bake in progress.
pub(crate) struct BakeJob {
    node: NodeId,
    label: String,
    res: u32,
    /// The project load (`Core::load_count`) it was started in.
    load: u64,
    /// The folder the picture is written into: the project's, or the staging folder.
    dir: PathBuf,
    /// What the cook read: when the graph above the node changes during the bake, the
    /// picture is out of date and is dropped.
    upstream: Upstream,
    started: std::time::Instant,
    job: Job<Result<Baked, String>>,
}

/// Everything above node `id` that its height depends on: each node it reads (with how it
/// cooks, bypassed or not), the wires between them, and the map's extent. Canvas places, notes
/// and locks are left out, so moving or locking a node above does not make a bake stale.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Upstream {
    nodes: Vec<(Node, bool)>,
    wires: Vec<Wire>,
    extent: tir_core::Extent,
}

/// What node `id`'s cook reads in `project`.
pub(crate) fn upstream(project: &tir_project::Project, id: NodeId) -> Upstream {
    let g = &project.graph;
    let ids = g.ancestors_topo(id);
    let set: std::collections::BTreeSet<NodeId> = ids.iter().copied().collect();
    let nodes = ids
        .iter()
        .filter_map(|n| g.nodes.get(n).map(|node| (node.clone(), g.is_bypassed(*n))))
        .map(|(mut node, bypassed)| {
            node.pos = [0.0, 0.0];
            node.note.clear();
            node.locked = false;
            (node, bypassed)
        })
        .collect();
    let mut wires: Vec<Wire> = g
        .wires
        .iter()
        .filter(|w| set.contains(&w.to.node))
        .copied()
        .collect();
    wires.sort();
    Upstream {
        nodes,
        wires,
        extent: project.meta.extent,
    }
}

/// True when nodes of `type_id` have a height output (pin 0), so they can be baked.
pub(crate) fn has_height_output(reg: &Registry, type_id: &str) -> bool {
    reg.schema(type_id)
        .and_then(|s| s.outputs.first())
        .is_some_and(|o| o.kind == DataKind::Height)
}

/// Why node `id` cannot be baked, or `None` when it can. A node in a group is refused: the new
/// nodes would have to join the group and its entry and exit pins follow, so it is taken out
/// first. A locked or frozen node can be baked: it is not changed, only read (a frozen one
/// bakes the result it holds), and a wire into a locked node refuses the step as any edit is.
pub(crate) fn refusal(g: &Graph, reg: &Registry, id: NodeId) -> Option<String> {
    let Some(node) = g.nodes.get(&id) else {
        return Some("That node is not in the project any more.".into());
    };
    if !has_height_output(reg, &node.type_id) {
        return Some("Only a node with a height output can be baked to an image.".into());
    }
    let in_group = g.group_of(id).is_some()
        || g.groups.values().any(|grp| {
            grp.entry.is_some_and(|p| p.node == id) || grp.exit.is_some_and(|p| p.node == id)
        });
    if in_group {
        return Some(
            "Bake works on nodes outside groups: take this node out of its group first.".into(),
        );
    }
    None
}

/// A new node of `type_id` with its default settings and `set` on top.
fn new_node(
    reg: &Registry,
    type_id: &str,
    id: NodeId,
    pos: [f32; 2],
    set: &[(&str, ParamValue)],
) -> Result<Node, String> {
    let schema = reg
        .schema(type_id)
        .ok_or_else(|| format!("This Tír has no {type_id} node."))?;
    let mut params = schema.default_params();
    for (k, v) in set {
        params.insert((*k).to_string(), v.clone());
    }
    Ok(Node {
        id,
        type_id: type_id.into(),
        params,
        pos,
        bypass: false,
        note: String::new(),
        locked: false,
        frozen: false,
    })
}

/// The "Bake to image" step for node `id` baked into the project file `rel` spanning `lo`..`hi`
/// metres, and the new Sculpt node's id. Image In (reading `rel` over the whole map) goes to
/// the right of the baked node and Sculpt to the right of that, Image In wired into Sculpt.
/// Every wire from the baked node's height output (pin 0) moves to Sculpt's output; wires
/// from its other outputs (flow, masks) stay. If the baked node was the project's output, the
/// output moves to Sculpt; otherwise the output stays what it was.
pub(crate) fn bake_step(
    g: &Graph,
    reg: &Registry,
    id: NodeId,
    rel: &str,
    lo: f32,
    hi: f32,
) -> Result<(Action, NodeId), String> {
    if let Some(why) = refusal(g, reg, id) {
        return Err(why);
    }
    let at = g.nodes[&id].pos;
    let (img, sculpt) = (NodeId(g.next_id), NodeId(g.next_id + 1));
    let image = new_node(
        reg,
        IMAGE_IN,
        img,
        [at[0] + STEP_X, at[1] + DROP_Y],
        &[
            ("path", ParamValue::Text(rel.into())),
            ("low", ParamValue::Float(lo)),
            ("high", ParamValue::Float(hi)),
        ],
    )?;
    let sculpt_node = new_node(
        reg,
        tir_nodes::sculpt::SCULPT,
        sculpt,
        [at[0] + 2.0 * STEP_X, at[1] + DROP_Y],
        &[],
    )?;
    let pin = |node, pin| PinRef { node, pin };
    let mut actions = vec![
        Action::AddNode { node: image },
        Action::AddNode { node: sculpt_node },
        Action::Connect {
            wire: Wire {
                from: pin(img, 0),
                to: pin(sculpt, 0),
            },
        },
    ];
    let moved: Vec<Wire> = g
        .outputs_of(id)
        .filter(|w| w.from.pin == 0)
        .copied()
        .collect();
    for w in moved {
        actions.push(Action::Disconnect { wire: w });
        actions.push(Action::Connect {
            wire: Wire {
                from: pin(sculpt, 0),
                to: w.to,
            },
        });
    }
    let want = if g.result_node() == Some(id) {
        Some(sculpt)
    } else {
        g.result_node()
    };
    let mut after = g.clone();
    let step = Action::Group {
        label: BAKE.into(),
        actions: actions.clone(),
    };
    step.apply(&mut after).map_err(|e| e.to_string())?;
    if after.result_node() != want {
        actions.push(Action::SetOutput {
            old: g.output,
            new: want,
        });
    }
    let step = Action::Group {
        label: BAKE.into(),
        actions,
    };
    step.apply(&mut g.clone()).map_err(|e| e.to_string())?;
    Ok((step, sculpt))
}

/// The heights Image In's Black and White heights take.
fn image_in_range(reg: &Registry) -> (f32, f32) {
    let range = |name: &str| match reg
        .schema(IMAGE_IN)
        .and_then(|s| s.param_schema(name))
        .map(|p| &p.kind)
    {
        Some(ParamKind::Float { min, max, .. }) => (*min, *max),
        _ => (f32::NEG_INFINITY, f32::INFINITY),
    };
    let (lo, _) = range("low");
    let (_, hi) = range("high");
    (lo, hi)
}

/// `assets/baked-<node>-<n>.png` in `dir` with the first `n` from 1 not taken: its project path
/// and its place on disk.
fn next_free(dir: &Path, node: NodeId) -> (String, PathBuf) {
    let folder = dir.join(crate::details::files::ASSETS);
    let mut n = 1u32;
    loop {
        let name = format!("baked-{}-{n}.png", node.0);
        let path = folder.join(&name);
        if !path.exists() {
            return (format!("{}/{name}", crate::details::files::ASSETS), path);
        }
        n += 1;
    }
}

/// Write `field`, the height of node `node`, into `dir`'s assets as a 16-bit grey PNG over its
/// own lowest to highest height (a flat field gets black for its one height). Nothing is
/// written, or what was is removed, when `cancel` is set.
pub(crate) fn write_baked(
    dir: &Path,
    reg: &Registry,
    node: NodeId,
    field: &Field,
    cancel: &CancelToken,
) -> Result<Baked, String> {
    let (lo, hi) = field.min_max();
    if !lo.is_finite() || !hi.is_finite() {
        return Err("This node's height has no numbers to bake.".into());
    }
    let (min, max) = image_in_range(reg);
    if lo < min || hi > max {
        return Err(format!(
            "This node's height runs from {lo:.0} m to {hi:.0} m; a picture can only hold \
             heights from {min:.0} m to {max:.0} m."
        ));
    }
    if cancel.is_cancelled() {
        return Err(STOPPED.into());
    }
    let (rel, path) = next_free(dir, node);
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)
            .map_err(|e| format!("Could not make {}: {e}", folder.display()))?;
    }
    tir_io::export_png16(field, tir_io::HeightRange { lo_m: lo, hi_m: hi }, &path)
        .map_err(|e| format!("Could not write {}: {e:#}", path.display()))?;
    if cancel.is_cancelled() {
        let _ = std::fs::remove_file(&path);
        return Err(STOPPED.into());
    }
    Ok(Baked { rel, path, lo, hi })
}

/// Cook node `node` of `project` at `res`² and write its height into `dir` (the project's
/// folder, or the staging folder of one not saved yet). Runs on a worker.
pub(crate) fn cook_and_write(
    project: &tir_project::Project,
    engine: &Engine,
    node: NodeId,
    res: u32,
    dir: &Path,
    cancel: &CancelToken,
) -> Result<Baked, String> {
    let target = CookTarget::square(res, project.meta.extent);
    let (cooked, _) = engine
        .cook_nodes(&project.graph, &[node], &target, cancel, Some(dir))
        .map_err(|e| match e {
            tir_core::CookError::Cancelled => STOPPED.to_string(),
            e => format!("The node could not be cooked: {e}"),
        })?;
    let field = cooked
        .get(&node)
        .and_then(|v| v.first())
        .and_then(|v| v.field())
        .ok_or("The node gave no height to bake.")?
        .clone();
    write_baked(dir, &engine.registry, node, &field, cancel)
}

/// Start baking node `id`, or say in the status line why not.
pub(crate) fn start(app: &mut TirApp, id: NodeId) {
    if app.bake.is_some() {
        app.core.status = "A bake is already running; wait for it or press Esc.".into();
        return;
    }
    if app.core.replay.is_some() {
        app.core.status = "Replay is showing; exit it to bake.".into();
        return;
    }
    let g = &app.core.project.graph;
    // The step with a stand-in file: refused now (a group, a locked node downstream) rather
    // than after the cook.
    let (step, _) = match bake_step(g, &app.core.registry, id, "assets/baked.png", 0.0, 0.0) {
        Ok(s) => s,
        Err(why) => {
            app.core.status = why;
            return;
        }
    };
    if step.edits_locked(g) {
        app.core.status = crate::locked_message(app.core.mode).into();
        return;
    }
    let Some(dir) = crate::details::project_dir(app) else {
        app.core.status = "Save the project first: the baked picture is kept in its folder.".into();
        return;
    };
    let project = crate::unreal::build_copy(&app.core.project, Some(dir.clone()));
    let upstream = upstream(&app.core.project, id);
    let engine = app.engine.clone();
    let res = app.core.project.meta.build_res.clamp(16, 16384);
    let label = crate::names::node_label(&app.core, id);
    app.core.status = format!("Baking {label} at {res}²… Esc stops it.");
    app.bake = Some(BakeJob {
        node: id,
        label,
        res,
        load: app.core.load_count,
        dir: dir.clone(),
        upstream,
        started: crate::clock::now(),
        job: Job::spawn("tir-bake", move |cancel| {
            cook_and_write(&project, &engine, id, res, &dir, cancel)
        }),
    });
}

/// Each frame: Esc or another project stops the bake; a finished one is put into the graph.
pub(crate) fn tick(app: &mut TirApp, ctx: &egui::Context) {
    let Some(b) = &app.bake else {
        return;
    };
    let esc = esc_stops_bake(app, ctx) && ctx.input(|i| i.key_pressed(egui::Key::Escape));
    if !b.job.cancelled() && (esc || b.load != app.core.load_count) {
        b.job.cancel();
        app.core.status = "Stopping the bake…".into();
    }
    poll(app, ctx);
}

/// True when an Esc this frame is for the bake: not while typing in a box, with a menu or a
/// question open, in Play, or while a stroke or a drag in the 3D view (which Esc cancels) is
/// going on.
fn esc_stops_bake(app: &TirApp, ctx: &egui::Context) -> bool {
    !ctx.egui_wants_keyboard_input()
        && !egui::Popup::is_any_open(ctx)
        && app.confirm.is_none()
        && app.play.is_none()
        && !app.sculpt.painting()
        && !app.paint.painting()
        && !app.paths.dragging()
        && !app.shapes.dragging()
}

/// Take the bake's answer, if it has one.
fn poll(app: &mut TirApp, ctx: &egui::Context) {
    let Some(b) = &app.bake else {
        return;
    };
    // A save in progress may be moving the project to another folder: the picture is taken
    // once it has, so it lands in the folder the project ends up in.
    if matches!(app.io, Some(crate::project_io::Io::Saving { .. })) {
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
        return;
    }
    let done = match b.job.poll() {
        Poll::Pending => {
            if !b.job.cancelled() {
                app.core.status = format!(
                    "Baking {} at {}²… {:.0} s. Esc stops it.",
                    b.label,
                    b.res,
                    crate::clock::since(b.started).as_secs_f32()
                );
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
            return;
        }
        Poll::Done(r) => r,
        Poll::Stopped(e) => Err(format!("The bake {e}.")),
    };
    let Some(b) = app.bake.take() else {
        return;
    };
    match done {
        Ok(baked) if b.job.cancelled() || b.load != app.core.load_count => {
            let _ = std::fs::remove_file(&baked.path);
            app.core.status = STOPPED.into();
        }
        Ok(baked) => finish(app, &b, baked),
        Err(_) if b.job.cancelled() => app.core.status = STOPPED.into(),
        Err(e) => app.core.status = format!("Bake failed: {e}"),
    }
}

/// Move a written picture from `from` (the folder it was baked into) into the project folder
/// `to`, under the next free name there.
pub(crate) fn move_into(baked: Baked, to: &Path, node: NodeId) -> Result<Baked, String> {
    let (rel, path) = next_free(to, node);
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)
            .map_err(|e| format!("Could not make {}: {e}", folder.display()))?;
    }
    std::fs::copy(&baked.path, &path)
        .map_err(|e| format!("Could not copy the picture into {}: {e}", to.display()))?;
    let _ = std::fs::remove_file(&baked.path);
    Ok(Baked { rel, path, ..baked })
}

/// Put a written bake into the graph as one undo step and select its Sculpt node. When the
/// step cannot be made now (the node went, the graph above it changed, Replay is on), the
/// picture is removed again. When the project moved to another folder during the bake (a
/// first save or Save As), the picture moves with it.
fn finish(app: &mut TirApp, b: &BakeJob, baked: Baked) {
    let (node, label) = (b.node, b.label.as_str());
    let drop_file = |app: &mut TirApp, baked: &Baked, why: String| {
        let _ = std::fs::remove_file(&baked.path);
        app.core.status = format!("{why} Nothing was baked.");
    };
    if app.core.replay.is_some() {
        return drop_file(app, &baked, "Replay is showing.".into());
    }
    if upstream(&app.core.project, node) != b.upstream {
        return drop_file(
            app,
            &baked,
            "The graph above the node changed while it was baking; bake it again.".into(),
        );
    }
    let baked = match crate::details::project_dir(app) {
        Some(dir) if dir != b.dir => match move_into(baked.clone(), &dir, node) {
            Ok(moved) => moved,
            Err(why) => return drop_file(app, &baked, why),
        },
        Some(_) => baked,
        None => return drop_file(app, &baked, "The project has no folder now.".into()),
    };
    let step = bake_step(
        &app.core.project.graph,
        &app.core.registry,
        node,
        &baked.rel,
        baked.lo,
        baked.hi,
    );
    let (step, sculpt) = match step {
        Ok(s) => s,
        Err(why) => return drop_file(app, &baked, why),
    };
    let before = app.core.revision;
    crate::actions::apply_alone(&mut app.core, step);
    if app.core.revision == before {
        let why = std::mem::take(&mut app.core.status);
        return drop_file(app, &baked, why);
    }
    app.core.selected = Some(sculpt);
    app.canvas.selected_group = None;
    let paint = if app.core.mode.advanced() {
        "Paint on the terrain to sculpt it."
    } else {
        "Switch to Advanced mode to sculpt it."
    };
    app.core.status = format!(
        "Baked {label} into {}: an Image In and a Sculpt node take its place. {paint}",
        baked.rel
    );
}

/// Whether Bake is offered for node `id`: a node with a height output, outside Learning mode.
pub(crate) fn offered(core: &crate::Core, id: NodeId) -> bool {
    core.mode != Mode::Learning
        && core
            .graph()
            .nodes
            .get(&id)
            .is_some_and(|n| has_height_output(&core.registry, &n.type_id))
}

/// Why the button or menu entry is off, or `None` when it is on.
pub(crate) fn disabled_reason(app: &TirApp, id: NodeId) -> Option<String> {
    if app.core.replay.is_some() {
        return Some("Exit Replay to change the project".into());
    }
    if app.bake.is_some() {
        return Some("A bake is running".into());
    }
    refusal(app.core.graph(), &app.core.registry, id)
}

/// The details panel's Bake to image button, for a node with a height output.
pub(crate) fn details_button(app: &mut TirApp, ui: &mut egui::Ui, id: NodeId) {
    if !offered(&app.core, id) {
        return;
    }
    let why = disabled_reason(app, id);
    if ui
        .add_enabled(why.is_none(), egui::Button::new(BAKE))
        .on_hover_text(HELP)
        .on_disabled_hover_text(why.unwrap_or_default())
        .clicked()
    {
        start(app, id);
    }
}

#[cfg(test)]
mod tests;

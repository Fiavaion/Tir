//! Headless build pipeline shared by the CLI and the app's Build dialog.

use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;
use tir_core::{CancelToken, CookTarget, Engine, NodeId, ParamValue, Value};
use tir_project::Project;

pub mod ai;
pub mod ai_bench;
pub mod foliage;
pub mod layers;
pub mod materials;
pub mod memory;
pub mod snapshot;
pub mod thumbs;
pub mod ue_scale;
pub mod ue_splines;
pub mod water;

pub struct BuildOptions {
    pub res: u32,
    pub out: PathBuf,
    pub format: String,
    pub overrides: Vec<(NodeId, String, ParamValue)>,
    pub cpu: bool,
    pub name: Option<String>,
    /// Also write paint-layer weightmaps for the landscape material.
    pub layers: bool,
    /// Refuse, with a plain message, a build that will not fit in this computer's memory.
    pub memory_check: bool,
}

pub struct BuildReport {
    pub height_path: PathBuf,
    pub sidecar_path: PathBuf,
    pub colour_path: Option<PathBuf>,
    /// The forest maps written beside the heightmap (`forest-conifer.png`,
    /// `forest-broadleaf.png`) when the graph plants Surface Colour's woods, each only where
    /// that kind of tree grows somewhere.
    pub forest_maps: Vec<PathBuf>,
    pub cheat_sheet_path: PathBuf,
    pub python_path: PathBuf,
    /// Paint layers written as `<name>.layer-<layer>.png` (empty when not asked for).
    pub layers: Vec<String>,
    /// Drawn paths sent as Landscape Splines (their names).
    pub splines: Vec<String>,
    pub seconds: f64,
    pub backend: String,
    pub nodes_cooked: usize,
    /// What was left out of an otherwise good build (a texture that could not be read).
    pub warnings: Vec<String>,
}

/// Why `tir ai --apply` applied nothing.
pub const PLAN_LOCKED: &str = "The plan changes something locked, so nothing was applied. \
     Unlock it in the app's Outliner (Advanced mode) first.";

/// Apply an assistant plan to `p`, each action its own undo step, after the same lock check
/// the app's Assistant panel makes: a plan that changes anything locked is applied not at all.
/// Every action is first checked against the node schemas in turn
/// ([`tir_core::Action::validated`], numbers brought into range) on a copy of the graph, so a
/// plan with a setting a node lacks, a value of the wrong kind or a wire to a pin that is not
/// there is likewise applied not at all.
pub fn apply_assistant_plan(p: &mut Project, actions: Vec<tir_core::Action>) -> Result<()> {
    if tir_core::plan_edits_locked(&p.graph, &actions) {
        bail!(PLAN_LOCKED);
    }
    let reg = tir_nodes::registry();
    let mut scratch = p.graph.clone();
    let mut checked = Vec::with_capacity(actions.len());
    for a in &actions {
        let a = a
            .validated(&scratch, &reg)
            .map_err(|e| anyhow::anyhow!("the plan does not fit the node library: {e}"))?;
        a.apply(&mut scratch)?;
        checked.push(a);
    }
    for a in checked {
        p.history
            .apply_in(&mut p.graph, &mut p.promoted, &mut p.materials, a, "")?;
    }
    Ok(())
}

pub fn make_engine(cpu: bool) -> Engine {
    let reg = tir_nodes::shared_registry();
    let backend = if cpu {
        None
    } else {
        tir_hal::GpuBackend::new()
            .ok()
            .map(|g| Arc::new(g) as Arc<dyn tir_core::node::Backend>)
    };
    Engine::new(reg).with_backend(backend)
}

/// Give `engine` the frozen nodes' results `project` saved, so they come out as they were
/// frozen (see [`Engine::restore_frozen`]). Call it once, before the first cook. Returns why
/// any saved result could not be used (those nodes cook again).
pub fn hold_frozen<'a>(project: &'a Project, engine: &Engine) -> &'a [String] {
    engine.restore_frozen(&project.graph, &project.frozen);
    &project.frozen_warnings
}

/// Parse `node.param=value`, e.g. `3.height=1200` or `3.mode=max`.
pub fn parse_override(s: &str) -> Result<(NodeId, String, ParamValue)> {
    let (lhs, rhs) = s
        .split_once('=')
        .context("override needs `node.param=value`")?;
    let (node, param) = lhs
        .split_once('.')
        .context("override needs `node.param=value`")?;
    let id: u64 = node.trim().parse().context("node id must be a number")?;
    let v = if let Ok(f) = rhs.trim().parse::<f32>() {
        ParamValue::Float(f)
    } else if rhs.trim() == "true" || rhs.trim() == "false" {
        ParamValue::Bool(rhs.trim() == "true")
    } else {
        ParamValue::Enum(rhs.trim().to_string())
    };
    Ok((NodeId(id), param.trim().to_string(), v))
}

/// Put `--set` values into `graph`. A node that is not there, a setting the node does not have
/// and a value of the wrong kind are errors: a mistyped name used to be stored and ignored, so
/// the build ran and wrote the unchanged terrain.
pub fn apply_overrides(
    graph: &mut tir_core::Graph,
    registry: &tir_core::Registry,
    sets: &[(NodeId, String, ParamValue)],
) -> Result<()> {
    use tir_core::ParamKind as K;
    for (id, param, v) in sets {
        let node = graph
            .node_mut(*id)
            .with_context(|| format!("--set: there is no node {}", id.0))?;
        let schema = registry
            .schema(&node.type_id)
            .with_context(|| format!("--set: node {} is of an unknown kind", id.0))?;
        let what = format!("node {} ({})", id.0, schema.label);
        let Some(ps) = schema.param_schema(param) else {
            let names: Vec<&str> = schema.params.iter().map(|p| p.name.as_str()).collect();
            bail!(
                "--set: {what} has no setting `{param}`. It has: {}",
                names.join(", ")
            );
        };
        let v = match (&ps.kind, v) {
            (K::Float { .. } | K::Int { .. } | K::Seed { .. }, ParamValue::Float(_)) => v.clone(),
            (K::Bool { .. }, ParamValue::Bool(_)) => v.clone(),
            (K::Enum { options, .. }, ParamValue::Enum(s)) if options.contains(s) => v.clone(),
            (K::Enum { options, .. }, _) => bail!(
                "--set: `{param}` of {what} takes one of: {}",
                options.join(", ")
            ),
            // Text and file names: whatever was typed, as text.
            (K::Text { .. } | K::File { .. }, ParamValue::Enum(s)) => ParamValue::Text(s.clone()),
            (K::Text { .. } | K::File { .. }, ParamValue::Float(f)) => {
                ParamValue::Text(f.to_string())
            }
            (K::Text { .. } | K::File { .. }, ParamValue::Bool(b)) => {
                ParamValue::Text(b.to_string())
            }
            (K::Float { .. } | K::Int { .. } | K::Seed { .. }, _) => {
                bail!("--set: `{param}` of {what} takes a number")
            }
            (K::Bool { .. }, _) => bail!("--set: `{param}` of {what} takes true or false"),
            _ => bail!("--set: `{param}` of {what} cannot be set from the command line"),
        };
        node.params.insert(param.clone(), v);
    }
    Ok(())
}

/// The node whose first output is the colour preview: the last one in the graph.
pub fn colour_node(graph: &tir_core::Graph, engine: &Engine) -> Option<NodeId> {
    graph.topo_order().into_iter().rev().find(|id| {
        let n = &graph.nodes[id];
        engine.registry.schema(&n.type_id).is_some_and(|s| {
            s.outputs
                .first()
                .is_some_and(|o| o.kind == tir_core::DataKind::Colour)
        })
    })
}

/// What a build cooks: the result node, the colour preview node if any, and every node whose
/// outputs the build reads (result first, then the paint-layer sources and the material's
/// graph masks).
fn build_request(
    graph: &tir_core::Graph,
    engine: &Engine,
    layers: bool,
    materials: Option<&tir_core::Materials>,
) -> Result<(NodeId, Option<NodeId>, Vec<NodeId>)> {
    let out_node = graph.result_node().context("the graph has no nodes")?;
    let colour_node = colour_node(graph, engine);
    let mut nodes = vec![out_node];
    if layers {
        nodes.extend(layers::layer_sources(graph, colour_node));
        if let Some(m) = materials {
            nodes.extend(materials::mask_sources(graph, m));
        }
        nodes.dedup();
    }
    Ok((out_node, colour_node, nodes))
}

/// Peak memory, in bytes, a build of `graph` at `res`² needs on this engine.
pub fn estimate_build_bytes(
    graph: &tir_core::Graph,
    engine: &Engine,
    res: u32,
    layers: bool,
) -> Result<u64> {
    let (_, colour_node, mut nodes) = build_request(graph, engine, layers, None)?;
    nodes.extend(colour_node);
    let layer_count = if layers {
        tir_nodes::colour::SURFACE_LAYERS.len() as u64 + 2
    } else {
        0
    };
    Ok(memory::estimate_build_bytes(
        engine,
        graph,
        &nodes,
        res,
        layer_count,
    ))
}

/// `Err` with a plain-language message (and a smaller size to try) when a build at `res`² will
/// not fit in this computer's memory. `Ok` when it fits or the memory size is unknown.
pub fn check_build_memory(
    graph: &tir_core::Graph,
    engine: &Engine,
    res: u32,
    layers: bool,
) -> Result<(), String> {
    let (Some(machine), Ok(need)) = (
        memory::machine_memory_bytes(),
        estimate_build_bytes(graph, engine, res, layers),
    ) else {
        return Ok(());
    };
    memory::check_fits(res, need, machine, |s| {
        estimate_build_bytes(graph, engine, s, layers).unwrap_or(u64::MAX)
    })
}

/// The material a build sends: the project's own, else Tír's starter Grass, Rock and Snow
/// (their textures are built into the app, so nothing is written into the project). A project
/// whose `materials.toml` could not be read keeps no material: the error is shown, and the
/// surface colours paint plain layers, as before.
pub fn effective_materials(project: &Project) -> Option<tir_core::Materials> {
    match (&project.materials, &project.materials_error) {
        (Some(m), _) => Some(m.clone()),
        (None, None) => Some(tir_core::Materials::starter()),
        (None, Some(_)) => None,
    }
}

pub fn build(
    project: &Project,
    engine: &Engine,
    opts: &BuildOptions,
    cancel: &CancelToken,
) -> Result<BuildReport> {
    let t0 = Instant::now();
    let mut graph = project.graph.clone();
    apply_overrides(&mut graph, &engine.registry, &opts.overrides)?;
    anyhow::ensure!(
        (16..=16384).contains(&opts.res),
        "--res must be between 16 and 16384"
    );
    anyhow::ensure!(
        ue_scale::valid(project.meta.ue.scale),
        "Size in Unreal must be between {} and {} times real size",
        tir_project::MIN_UE_SCALE,
        tir_project::MAX_UE_SCALE
    );
    if opts.memory_check {
        check_build_memory(&graph, engine, opts.res, opts.layers).map_err(anyhow::Error::msg)?;
    }
    let target = CookTarget::square(opts.res, project.meta.extent);
    // One cook for the height, the paint-layer sources and the colour preview: at full size
    // the cache holds only a few fields, and separate cooks would run the erosion again.
    let material = effective_materials(project);
    let (out_node, colour_node, nodes) =
        build_request(&graph, engine, opts.layers, material.as_ref())?;
    let dir = project.dir.as_deref();
    let (mut cooked, stats) = match colour_node {
        Some(cn) => {
            let mut with_colour = nodes.clone();
            with_colour.push(cn);
            // The colour preview is optional: a graph whose colour node cannot cook still builds.
            match engine.cook_nodes(&graph, &with_colour, &target, cancel, dir) {
                Ok(r) => r,
                Err(tir_core::CookError::Cancelled) => {
                    return Err(tir_core::CookError::Cancelled.into());
                }
                Err(_) => engine.cook_nodes(&graph, &nodes, &target, cancel, dir)?,
            }
        }
        None => engine.cook_nodes(&graph, &nodes, &target, cancel, dir)?,
    };
    let colour_out = colour_node.and_then(|cn| cooked.remove(&cn));
    let colour = match colour_out.as_deref().and_then(|v| v.first()) {
        Some(Value::Colour(c)) => Some(c.clone()),
        _ => None,
    };
    let height = cooked
        .get(&out_node)
        .and_then(|v| v.first())
        .and_then(|v| v.field())
        .context("result node has no scalar output")?
        .clone();
    let height = &*height;
    std::fs::create_dir_all(&opts.out)?;
    // Forest maps beside the heightmap when the graph plants the colour's woods: its Conifers
    // and Broadleaves outputs, cooked at the height's size with it (a kind that grows nowhere
    // gets no map).
    let planted = colour_node.is_some_and(|cn| foliage::plants_woods(&graph, cn));
    let woods_map = |pin: usize| {
        let f = colour_out.as_ref()?.get(pin)?.field()?;
        (planted && f.data.iter().any(|v| *v > 0.0)).then_some(&**f)
    };
    let forest_maps = foliage::write_forest_maps(woods_map(1), woods_map(2), &opts.out)?;
    let base = opts
        .name
        .clone()
        .unwrap_or_else(|| slug(&project.meta.name));
    let (height_path, mut sidecar) = tir_io::export_height(
        height,
        &opts.format,
        &opts.out.join(&base),
        &project.meta.attribution,
    )?;
    let mut imp = tir_ue::plan_import(
        height.w,
        height.h,
        project.meta.extent.size_m[0],
        sidecar.height_min_m,
        sidecar.height_max_m,
        &project.meta.ue.edit_layer,
    );
    imp.scale = project.meta.ue.scale;
    let (paths, mut warnings) = ue_splines::wired_paths(
        &graph,
        &engine.registry,
        out_node,
        height,
        // `tir_import` stretches the height image edge to edge, so its width is the grid the
        // splines must match, not the landscape's vertex count.
        height.w,
    );
    imp.spline_meshes = project.meta.ue.road_meshes && !paths.is_empty();
    imp.paths = paths;
    if opts.layers {
        // A material's layers replace the surface model's; its extra masks still go.
        let images = match &material {
            Some(m) => {
                let surface = layers::surface_layers(&graph, engine, &cooked, colour_node, height)?;
                let w = materials::weights(m, &surface, &cooked, height.data.len());
                let (spec, left_out) = materials::export(m, dir, &opts.out)?;
                imp.material = Some(spec);
                warnings.extend(left_out);
                materials::paint_layers(m, &w, surface)
            }
            None => layers::paint_layers(&graph, engine, &cooked, colour_node, height)?,
        };
        for l in images {
            let file = format!("{base}.layer-{}.png", l.name);
            tir_io::export_gray8(height.w, height.h, &l.bytes, &opts.out.join(&file))?;
            imp.layers.push(tir_ue::PaintLayer {
                name: l.name,
                file,
                weight_blend: l.weight_blend,
            });
        }
    }
    sidecar.ue = Some(serde_json::to_value(&imp)?);
    let sidecar_path = tir_io::sidecar_path(&height_path);
    tir_io::write_sidecar(&sidecar, &sidecar_path)?;
    let cheat_sheet_path = opts.out.join(format!("{base}.unreal-import.md"));
    std::fs::write(
        &cheat_sheet_path,
        tir_ue::cheat_sheet(&imp, &height_path.file_name().unwrap().to_string_lossy()),
    )?;
    let python_path = tir_ue::write_python_fallback(&opts.out)?;

    drop(cooked);
    // Colour preview: the last Colour-producing node, if there is one.
    let mut colour_path = None;
    if let Some(c) = colour {
        let p = opts.out.join(format!("{base}.colour.png"));
        tir_io::export_colour_png8(&c, &p)?;
        colour_path = Some(p);
    }
    // Compromises nodes made while cooking (a simulation that hit its step cap).
    warnings.extend(cancel.warnings());
    Ok(BuildReport {
        height_path,
        sidecar_path,
        colour_path,
        forest_maps,
        cheat_sheet_path,
        python_path,
        layers: imp.layers.iter().map(|l| l.name.clone()).collect(),
        splines: imp.paths.iter().map(|p| p.name.clone()).collect(),
        seconds: t0.elapsed().as_secs_f64(),
        backend: engine
            .backend
            .as_ref()
            .map(|b| b.name().to_string())
            .unwrap_or_else(|| "cpu".into()),
        nodes_cooked: stats.cooked,
        warnings,
    })
}

pub struct PushReport {
    pub seq: u64,
    pub bridge_dir: PathBuf,
    pub height_path: PathBuf,
    pub seconds: f64,
    pub res: u32,
    /// Paint layers sent with the push.
    pub layers: Vec<String>,
    /// Drawn paths sent as Landscape Splines (their names).
    pub splines: Vec<String>,
    /// What was left out of the push (see [`BuildReport::warnings`]).
    pub warnings: Vec<String>,
    /// Foliage layers sent with the push (the graph's Foliage Scatter), and their instance count.
    pub foliage_layers: Vec<String>,
    pub foliage_instances: usize,
}

/// A node's params as its cook reads them: migrated from an older version, missing ones filled
/// with their defaults, each clamped. Saved params are only what was there when the project was
/// saved, so reading them raw misses every setting added since (a path's `falloff_m`, say) and
/// every migration. A node type the library does not know keeps its saved params.
pub fn node_params(reg: &tir_core::Registry, n: &tir_core::Node) -> tir_core::Params {
    match reg.schema(&n.type_id) {
        Some(s) => s.normalise_params(&n.params),
        None => n.params.clone(),
    }
}

/// The node library, made once, for [`node_params`] where no registry is at hand.
pub fn library() -> &'static tir_core::Registry {
    static REG: std::sync::OnceLock<tir_core::Registry> = std::sync::OnceLock::new();
    REG.get_or_init(tir_nodes::registry)
}

/// The `send_to_unreal` node's settings, if the graph has one: (layer, resolution).
pub fn unreal_node_settings(project: &Project) -> Option<(String, u32)> {
    project.graph.nodes.values().find_map(|n| {
        if n.type_id != "send_to_unreal" {
            return None;
        }
        let p = node_params(library(), n);
        let layer = match p.get("layer") {
            Some(ParamValue::Text(s)) if !s.is_empty() => s.clone(),
            _ => "Tir".to_string(),
        };
        let res = tir_nodes::output::landscape_size(p.get("resolution"));
        Some((layer, res))
    })
}

/// Whether a push sends the graph's foliage: the Send to Unreal node's "Send foliage" (on by default,
/// and on when the graph has no such node).
pub fn send_foliage(project: &Project) -> bool {
    project
        .graph
        .nodes
        .values()
        .find(|n| n.type_id == "send_to_unreal")
        .and_then(|n| match node_params(library(), n).get("send_foliage") {
            Some(ParamValue::Bool(b)) => Some(*b),
            _ => None,
        })
        .unwrap_or(true)
}

/// Above this many foliage instances a push warns: Unreal's editor slows down well before PCG's limits.
pub const FOLIAGE_WARN_INSTANCES: usize = 5_000_000;

/// Build the terrain at `res` and hand it to a running Unreal editor through the file bridge
/// (`tir_ue::bridge`). The UE side picks it up within a second when `tir_bridge.py` is
/// running there. With `paint_layers`, the material layers (weightmaps) go too. `landscape`
/// names the Landscape actor to write to; `None` leaves the choice to the editor (one landscape:
/// that one; several: the first, with a warning).
#[allow(clippy::too_many_arguments)]
pub fn push(
    project: &Project,
    engine: &Engine,
    res: u32,
    layer: &str,
    fit: bool,
    paint_layers: bool,
    landscape: Option<&str>,
    foliage: bool,
    cancel: &CancelToken,
) -> Result<PushReport> {
    let t0 = Instant::now();
    let dir = tir_ue::bridge_dir(layer);
    std::fs::create_dir_all(&dir)?;
    let seq = tir_ue::next_seq(&dir);
    let sub = format!("push-{seq}");
    let out = dir.join(&sub);
    let rep = build(
        project,
        engine,
        &BuildOptions {
            res,
            out: out.clone(),
            format: "png16".into(),
            overrides: vec![],
            cpu: false,
            name: Some("terrain".into()),
            layers: paint_layers,
            memory_check: true,
        },
        cancel,
    )?;
    let mut warnings = rep.warnings;
    // Foliage goes too when the graph has a Foliage Scatter: the bundle of `tir foliage`,
    // cooked at the push's size so its instances sit on the pushed height field.
    let foliage = match foliage::find_scatter(&project.graph, None) {
        _ if !foliage => None,
        Err(_) if !has_scatter(project) => None,
        Err(e) => {
            warnings.push(format!("foliage left out: {e}"));
            None
        }
        Ok(id) => match foliage::export_foliage(
            &project.graph,
            engine,
            project.meta.extent,
            project.dir.as_deref(),
            &foliage::FoliageOptions {
                res,
                density_res: None,
                out: out.join("foliage"),
                scatter: Some(id),
                ue_scale: project.meta.ue.scale,
                edit_layer: project.meta.ue.edit_layer.clone(),
            },
            cancel,
        ) {
            Ok(f) => {
                if f.instance_count > FOLIAGE_WARN_INSTANCES {
                    warnings.push(foliage_count_warning(f.instance_count));
                }
                Some(f)
            }
            Err(e) => {
                warnings.push(format!("foliage left out: {e:#}"));
                None
            }
        },
    };
    tir_ue::write_bridge_scripts(&dir)?;
    let rel = |p: &Path| tir_ue::manifest_path(&dir, p);
    tir_ue::write_latest(
        &dir,
        &tir_ue::PushManifest {
            version: tir_ue::PROTOCOL_VERSION,
            seq,
            dir: sub,
            png: rel(&rep.height_path),
            sidecar: rel(&rep.sidecar_path),
            layer: layer.to_string(),
            fit,
            project: project.meta.name.clone(),
            time: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0),
            paint_layers: rep.layers.clone(),
            landscape: landscape
                .map(str::trim)
                .filter(|n| !n.is_empty())
                .map(String::from),
            foliage: foliage.as_ref().map(|f| rel(&f.manifest_path)),
        },
    )?;
    tir_ue::prune_pushes(&dir, 3);
    Ok(PushReport {
        seq,
        bridge_dir: dir,
        height_path: rep.height_path,
        seconds: t0.elapsed().as_secs_f64(),
        res,
        layers: rep.layers,
        splines: rep.splines,
        warnings,
        foliage_layers: foliage
            .as_ref()
            .map(|f| f.layers.clone())
            .unwrap_or_default(),
        foliage_instances: foliage.as_ref().map_or(0, |f| f.instance_count),
    })
}

/// The warning for a push with more than [`FOLIAGE_WARN_INSTANCES`] foliage instances.
pub fn foliage_count_warning(count: usize) -> String {
    format!(
        "{count} foliage instances were sent; above {FOLIAGE_WARN_INSTANCES} Unreal's editor gets slow. \
         Raise the Foliage Scatter's spacing, lower its Most instances, or untick Send foliage \
         (tir push --no-foliage) to send the ground only"
    )
}

/// True when the graph has any Foliage Scatter node.
fn has_scatter(project: &Project) -> bool {
    project
        .graph
        .nodes
        .values()
        .any(|n| n.type_id == tir_nodes::foliage::FOLIAGE_SCATTER)
}

/// A file-name stem from a project name: lower-case letters, digits and `-`, never a Windows
/// device name (`con` becomes `con_`), "terrain" when nothing is left.
pub fn slug(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let s = tir_core::folders::windows_safe_name(s.trim_matches('-'));
    if s.is_empty() { "terrain".into() } else { s }
}

/// Validate every lesson in a project. A project with none passes unless `require` is set.
pub fn lesson_check(dir: &Path, require: bool) -> Result<Vec<String>> {
    let project = Project::load(dir)?;
    let reg = tir_nodes::registry();
    let lessons = tir_learn::load_lessons(&project)?;
    if lessons.is_empty() && require {
        bail!("no lessons in {}", dir.join("lessons").display());
    }
    let mut ok = vec![];
    let engine = make_engine(true);
    for (name, l) in &lessons {
        tir_learn::check_lesson(&project, l, &reg).with_context(|| name.clone())?;
        lesson_steps_show(&engine, &project, l).with_context(|| name.clone())?;
        ok.push(name.clone());
    }
    Ok(ok)
}

/// No predict step takes away what a later modify step shows: a predict's bypass or
/// disconnection stays done, so a step whose change shows on the project as shipped must still
/// show with the earlier predictions' changes in place (a Stretch after its Direction wire was
/// taken away, say, changes nothing). Cooked small on the CPU: only whether anything changes
/// matters, and a change too small to show at that size is not judged.
pub fn lesson_steps_show(
    engine: &tir_core::Engine,
    project: &Project,
    lesson: &tir_learn::Lesson,
) -> Result<()> {
    use tir_core::{CancelToken, CookTarget, Value};
    let target = CookTarget::square(129, project.meta.extent);
    let bits = |g: &tir_core::Graph, n: tir_core::NodeId| -> Result<Vec<u32>> {
        let (v, _) = engine.cook(g, n, &target, &CancelToken::new(), project.dir.as_deref())?;
        Ok(v.iter()
            .flat_map(|v| -> Vec<u32> {
                match v {
                    Value::Height(f) | Value::Mask(f) => {
                        f.data.iter().map(|x| x.to_bits()).collect()
                    }
                    Value::Colour(c) => c.data.iter().flatten().map(|x| x.to_bits()).collect(),
                    Value::Direction(d) => d.data.iter().flatten().map(|x| x.to_bits()).collect(),
                }
            })
            .collect())
    };
    let mut g = project.graph.clone();
    let mut done: Option<usize> = None;
    let shows = |g: &tir_core::Graph, sol: &tir_learn::lesson::Solution| -> Result<bool> {
        let mut after = g.clone();
        after
            .node_mut(sol.node)?
            .params
            .insert(sol.param.clone(), sol.value.clone());
        Ok(bits(g, sol.node)? != bits(&after, sol.node)?)
    };
    // A lesson's own changes pass the same checks as any edit, so a step that names a setting
    // or pin the node does not have is a lesson error here, not a silent no-op.
    let reg = tir_nodes::registry();
    for (i, s) in lesson.steps.iter().enumerate() {
        if let Some(a) = &s.action {
            let a = a
                .validated(&g, &reg)
                .map_err(|e| anyhow::anyhow!("step {}: {e}", i + 1))?;
            a.apply(&mut g)?;
            done = Some(i + 1);
        }
        let (Some(sol), Some(m)) = (&s.solution, done) else {
            continue;
        };
        if !shows(&g, sol)? && shows(&project.graph, sol)? {
            bail!(
                "step {}: after step {m}'s change, setting {} changes nothing; put that step \
                 later or have the lesson undo its change first",
                i + 1,
                sol.param
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::slug;

    #[test]
    fn slugs_are_plain_and_never_windows_device_names() {
        assert_eq!(slug("River Gorge"), "river-gorge");
        assert_eq!(slug("  !! "), "terrain");
        assert_eq!(slug("CON"), "con_");
        assert_eq!(slug("Nul"), "nul_");
        assert_eq!(slug("com9"), "com9_");
        assert_eq!(slug("LPT1!"), "lpt1_");
        assert_eq!(slug("Console"), "console");
    }
}

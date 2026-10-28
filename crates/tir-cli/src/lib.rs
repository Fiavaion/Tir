//! Headless build pipeline shared by the CLI and the app's Build dialog.

use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;
use tir_core::{CancelToken, CookTarget, Engine, NodeId, ParamValue, Value};
use tir_project::Project;

pub struct BuildOptions {
    pub res: u32,
    pub out: PathBuf,
    pub format: String,
    pub overrides: Vec<(NodeId, String, ParamValue)>,
    pub cpu: bool,
    pub name: Option<String>,
}

pub struct BuildReport {
    pub height_path: PathBuf,
    pub sidecar_path: PathBuf,
    pub colour_path: Option<PathBuf>,
    pub cheat_sheet_path: PathBuf,
    pub python_path: PathBuf,
    pub seconds: f64,
    pub backend: String,
    pub nodes_cooked: usize,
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

pub fn build(
    project: &Project,
    engine: &Engine,
    opts: &BuildOptions,
    cancel: &CancelToken,
) -> Result<BuildReport> {
    let t0 = Instant::now();
    let mut graph = project.graph.clone();
    for (id, param, v) in &opts.overrides {
        graph
            .node_mut(*id)
            .with_context(|| format!("override: node {} not found", id.0))?
            .params
            .insert(param.clone(), v.clone());
    }
    let out_node = graph.result_node().context("the graph has no nodes")?;
    anyhow::ensure!(
        (16..=16384).contains(&opts.res),
        "--res must be between 16 and 16384"
    );
    let target = CookTarget::square(opts.res, project.meta.extent);
    let (values, stats) = engine.cook(&graph, out_node, &target, cancel, project.dir.as_deref())?;
    let height = values
        .first()
        .and_then(|v| v.field())
        .context("result node has no scalar output")?;
    std::fs::create_dir_all(&opts.out)?;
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
    let imp = tir_ue::plan_import(
        height.w,
        height.h,
        project.meta.extent.size_m[0],
        sidecar.height_min_m,
        sidecar.height_max_m,
        &project.meta.ue.edit_layer,
    );
    sidecar.ue = Some(serde_json::to_value(&imp)?);
    let sidecar_path = tir_io::sidecar_path(&height_path);
    tir_io::write_sidecar(&sidecar, &sidecar_path)?;
    let cheat_sheet_path = opts.out.join(format!("{base}.unreal-import.md"));
    std::fs::write(
        &cheat_sheet_path,
        tir_ue::cheat_sheet(&imp, &height_path.file_name().unwrap().to_string_lossy()),
    )?;
    let python_path = tir_ue::write_python_fallback(&opts.out)?;

    // Colour preview: cook the first Colour-producing node if there is one.
    let mut colour_path = None;
    let colour_node = graph.topo_order().into_iter().rev().find(|id| {
        let n = &graph.nodes[id];
        engine.registry.schema(&n.type_id).is_some_and(|s| {
            s.outputs
                .first()
                .is_some_and(|o| o.kind == tir_core::DataKind::Colour)
        })
    });
    if let Some(cn) = colour_node
        && let Ok((cv, _)) = engine.cook(&graph, cn, &target, cancel, project.dir.as_deref())
        && let Some(Value::Colour(c)) = cv.first()
    {
        let p = opts.out.join(format!("{base}.colour.png"));
        tir_io::export_colour_png8(c, &p)?;
        colour_path = Some(p);
    }
    Ok(BuildReport {
        height_path,
        sidecar_path,
        colour_path,
        cheat_sheet_path,
        python_path,
        seconds: t0.elapsed().as_secs_f64(),
        backend: engine
            .backend
            .as_ref()
            .map(|b| b.name().to_string())
            .unwrap_or_else(|| "cpu".into()),
        nodes_cooked: stats.cooked,
    })
}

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
    let s = s.trim_matches('-').to_string();
    if s.is_empty() { "terrain".into() } else { s }
}

/// Validate every lesson in a project.
pub fn lesson_check(dir: &Path) -> Result<Vec<String>> {
    let project = Project::load(dir)?;
    let reg = tir_nodes::registry();
    let lessons = tir_learn::load_lessons(&project)?;
    if lessons.is_empty() {
        bail!("no lessons in {}", dir.join("lessons").display());
    }
    let mut ok = vec![];
    for (name, l) in &lessons {
        tir_learn::check_lesson(&project, l, &reg).with_context(|| name.clone())?;
        ok.push(name.clone());
    }
    Ok(ok)
}

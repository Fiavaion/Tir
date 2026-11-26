//! `tir foliage`: cook a project's Foliage Scatter node and write the foliage bundle (one
//! density map per layer, the instance file and `foliage.json`; see `docs/foliage/format.md`).
//! Also the forest maps a build writes when the graph plants Surface Colour's woods.

use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::time::Instant;
use tir_core::{
    CancelToken, CookTarget, DataKind, Engine, Extent, Field, Graph, NodeId, ParamValue, PinRef,
};
use tir_io::foliage::{
    DensityMaps, FOLIAGE_FORMAT_VERSION, FoliageLayerInfo, FoliageManifest, INSTANCE_HEADER_BYTES,
    INSTANCE_RECORD_BYTES, InstanceFile,
};
use tir_nodes::foliage::{
    FOLIAGE_LAYER, FOLIAGE_MIX, FOLIAGE_SCATTER, FoliageKind, LAYER_SLOTS, scatter_from_params,
};

/// The manifest's file name inside the output folder.
pub const MANIFEST: &str = "foliage.json";
/// The instance file's name inside the output folder.
pub const INSTANCES: &str = "instances.bin";
/// The forest maps a build writes beside its heightmap when the graph plants Surface Colour's
/// woods (wires its Conifers or Broadleaves output somewhere): those two outputs.
pub const FOREST_CONIFER: &str = "forest-conifer.png";
pub const FOREST_BROADLEAF: &str = "forest-broadleaf.png";
/// The Surface Colour node, whose Conifers, Broadleaves and Scree outputs (pins 1 to 3) can
/// feed a scatter.
const SURFACE_COLOUR: &str = "surface_colour";

pub struct FoliageOptions {
    /// Cook resolution (cells per side) for the height and the instances.
    pub res: u32,
    /// Density map resolution; `None` = `res`. Densities are cooked again at this size.
    pub density_res: Option<u32>,
    /// The folder the bundle is written to (created if missing).
    pub out: PathBuf,
    /// Which Foliage Scatter node; `None` = the graph's only one.
    pub scatter: Option<NodeId>,
    /// Size in Unreal (the project's `ue.scale`), recorded in the manifest's `ue` plan.
    pub ue_scale: f32,
    /// The Unreal edit layer name for the import plan.
    pub edit_layer: String,
}

#[derive(Debug)]
pub struct FoliageReport {
    pub manifest_path: PathBuf,
    pub instances_path: PathBuf,
    pub maps: Vec<PathBuf>,
    pub layers: Vec<String>,
    pub instance_count: usize,
    pub seconds: f32,
}

/// The Foliage Scatter node to export.
pub fn find_scatter(graph: &Graph, chosen: Option<NodeId>) -> Result<NodeId> {
    if let Some(id) = chosen {
        let n = graph
            .node(id)
            .with_context(|| format!("node {} not found", id.0))?;
        if n.type_id != FOLIAGE_SCATTER {
            bail!("node {} is a {}, not a Foliage Scatter", id.0, n.type_id);
        }
        return Ok(id);
    }
    let all: Vec<NodeId> = graph
        .nodes
        .values()
        .filter(|n| n.type_id == FOLIAGE_SCATTER)
        .map(|n| n.id)
        .collect();
    match all.as_slice() {
        [one] => Ok(*one),
        [] => bail!("the project has no Foliage Scatter node"),
        _ => bail!(
            "the project has {} Foliage Scatter nodes; choose one with --node",
            all.len()
        ),
    }
}

/// A layer's name and kind, from the Foliage Layer feeding the slot (through a Foliage Mix), or
/// from the Surface Colour output feeding it: Conifers, Broadleaves, or Rocks on its scree.
fn layer_identity(graph: &Graph, mut from: PinRef, slot: usize) -> (String, String) {
    for _ in 0..8 {
        let Ok(n) = graph.node(from.node) else { break };
        match n.type_id.as_str() {
            SURFACE_COLOUR => {
                let (name, kind) = match from.pin {
                    1 => ("Conifers", FoliageKind::Conifer),
                    2 => ("Broadleaves", FoliageKind::Broadleaf),
                    3 => ("Rocks", FoliageKind::Rocks),
                    _ => break,
                };
                return (name.into(), kind.id().into());
            }
            FOLIAGE_MIX => match graph.input_wire(PinRef {
                node: from.node,
                pin: from.pin,
            }) {
                Some(w) => from = w.from,
                None => break,
            },
            FOLIAGE_LAYER => {
                let p = crate::node_params(crate::library(), n);
                let kind = match p.get("kind") {
                    Some(ParamValue::Enum(s) | ParamValue::Text(s)) => FoliageKind::parse(s),
                    _ => FoliageKind::Conifer,
                };
                let name = match p.get("name") {
                    Some(ParamValue::Text(s) | ParamValue::Enum(s)) if !s.trim().is_empty() => {
                        s.trim().to_string()
                    }
                    _ => kind.label().to_string(),
                };
                return (name, kind.id().to_string());
            }
            _ => break,
        }
    }
    (
        format!("Layer {}", slot + 1),
        FoliageKind::Custom.id().into(),
    )
}

/// The kind of the Foliage Layer wired into each of `scatter`'s slots (through any Foliage
/// Mix), as the export's manifest names it; `None` for an empty slot. A slot fed by something
/// else is Custom.
pub fn slot_kinds(graph: &Graph, scatter: NodeId) -> Vec<Option<FoliageKind>> {
    (0..LAYER_SLOTS)
        .map(|slot| {
            graph
                .input_wire(PinRef {
                    node: scatter,
                    pin: slot as u16 + 1,
                })
                .map(|w| FoliageKind::parse(&layer_identity(graph, w.from, slot).1))
        })
        .collect()
}

/// A file-name-safe lower-case form of a layer name.
fn file_slug(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    let s = s
        .split('_')
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join("_");
    if s.is_empty() { "layer".into() } else { s }
}

/// Cook the scatter's wired inputs at `res`: the height and each slot's density (or `None`).
fn cook_inputs(
    graph: &Graph,
    engine: &Engine,
    scatter: NodeId,
    extent: Extent,
    res: u32,
    project_dir: Option<&Path>,
    cancel: &CancelToken,
) -> Result<(Field, Vec<Option<Field>>)> {
    let wires: Vec<Option<PinRef>> = (0..=LAYER_SLOTS as u16)
        .map(|pin| {
            graph
                .input_wire(PinRef { node: scatter, pin })
                .map(|w| w.from)
        })
        .collect();
    let mut nodes: Vec<NodeId> = wires.iter().flatten().map(|p| p.node).collect();
    nodes.sort();
    nodes.dedup();
    let target = CookTarget::square(res, extent);
    let (cooked, _) = engine.cook_nodes(graph, &nodes, &target, cancel, project_dir)?;
    let value = |p: &PinRef, kind: DataKind| -> Option<Field> {
        let v = cooked.get(&p.node)?.get(p.pin as usize)?.clone();
        Some((**v.coerce(kind)?.field()?).clone())
    };
    let height = wires[0]
        .as_ref()
        .and_then(|p| value(p, DataKind::Height))
        .context("the Foliage Scatter node has no height wired in")?;
    let densities = wires[1..]
        .iter()
        .map(|w| w.as_ref().and_then(|p| value(p, DataKind::Mask)))
        .collect();
    Ok((height, densities))
}

/// The instances Foliage Scatter node `scatter` places, its inputs cooked at `res` (the
/// viewport's foliage and Play here use this; the export below does the same).
pub fn scatter_instances(
    graph: &Graph,
    engine: &Engine,
    scatter: NodeId,
    extent: Extent,
    res: u32,
    project_dir: Option<&Path>,
    cancel: &CancelToken,
) -> Result<Vec<tir_io::foliage::FoliageInstance>> {
    let node = graph.node(scatter)?;
    let schema = engine
        .registry
        .schema(FOLIAGE_SCATTER)
        .context("Foliage Scatter is not in the node library")?;
    let params = schema.normalise_params(&node.params);
    let (height, densities) =
        cook_inputs(graph, engine, scatter, extent, res, project_dir, cancel)?;
    let refs: Vec<Option<&Field>> = densities.iter().map(Option::as_ref).collect();
    Ok(scatter_from_params(
        &height, &refs, &params, extent, cancel,
    )?)
}

/// Cook the scatter node's inputs and write the bundle into `opts.out`.
pub fn export_foliage(
    graph: &Graph,
    engine: &Engine,
    extent: Extent,
    project_dir: Option<&Path>,
    opts: &FoliageOptions,
    cancel: &CancelToken,
) -> Result<FoliageReport> {
    let t0 = Instant::now();
    anyhow::ensure!(
        (16..=16384).contains(&opts.res),
        "--res must be between 16 and 16384"
    );
    let scatter = find_scatter(graph, opts.scatter)?;
    let node = graph.node(scatter)?;
    let schema = engine
        .registry
        .schema(FOLIAGE_SCATTER)
        .context("Foliage Scatter is not in the node library")?;
    let params = schema.normalise_params(&node.params);
    let (height, densities) = cook_inputs(
        graph,
        engine,
        scatter,
        extent,
        opts.res,
        project_dir,
        cancel,
    )?;
    if densities.iter().all(Option::is_none) {
        bail!("the Foliage Scatter node has no layers wired in");
    }
    let refs: Vec<Option<&Field>> = densities.iter().map(Option::as_ref).collect();
    let instances = scatter_from_params(&height, &refs, &params, extent, cancel)?;
    let maps = match opts.density_res {
        Some(r) if r != opts.res => {
            anyhow::ensure!(
                (16..=16384).contains(&r),
                "--density-res must be between 16 and 16384"
            );
            cook_inputs(graph, engine, scatter, extent, r, project_dir, cancel)?.1
        }
        _ => densities,
    };
    std::fs::create_dir_all(&opts.out)
        .with_context(|| format!("creating {}", opts.out.display()))?;
    let slots = tir_nodes::foliage::scatter::slot_settings(&params);
    let mut layers = Vec::new();
    let mut map_paths = Vec::new();
    let mut map_size = (0, 0);
    for (slot, map) in maps.iter().enumerate() {
        let Some(map) = map else { continue };
        let from = graph
            .input_wire(PinRef {
                node: scatter,
                pin: slot as u16 + 1,
            })
            .expect("a cooked slot is wired")
            .from;
        let (name, kind) = layer_identity(graph, from, slot);
        let file = format!("layer{}_{}_density.png", slot + 1, file_slug(&name));
        let path = opts.out.join(&file);
        tir_io::foliage::export_density_png16(map, &path)?;
        map_size = (map.w, map.h);
        map_paths.push(path);
        layers.push(FoliageLayerInfo {
            index: slot as u32,
            name,
            kind,
            map: file,
            spacing_m: slots[slot].0,
            clearance_m: slots[slot].1,
            instance_count: instances.iter().filter(|i| i.layer == slot as u32).count() as u64,
        });
    }
    let instances_path = opts.out.join(INSTANCES);
    tir_io::foliage::write_instances(&instances_path, &instances)?;
    // The same height range the heightmap export records for this field.
    let (lo, hi) = height.min_max();
    let (lo, hi) = if lo.is_finite() { (lo, hi) } else { (0.0, 0.0) };
    let hi = if hi > lo { hi } else { lo + 1.0 };
    let mut imp = tir_ue::plan_import(
        height.w,
        height.h,
        extent.size_m[0],
        lo,
        hi,
        &opts.edit_layer,
    );
    imp.scale = opts.ue_scale;
    let manifest = FoliageManifest {
        generator: format!("tir {}", env!("CARGO_PKG_VERSION")),
        format_version: FOLIAGE_FORMAT_VERSION,
        extent,
        height_min_m: lo,
        height_max_m: hi,
        height_res: [height.w, height.h],
        ue: Some(serde_json::to_value(&imp)?),
        density_maps: DensityMaps {
            width: map_size.0,
            height: map_size.1,
            encoding: "linear16".into(),
            metres_per_pixel: extent.size_m[0] / map_size.0.max(1) as f32,
        },
        layers: layers.clone(),
        instances: InstanceFile {
            file: INSTANCES.into(),
            count: instances.len() as u64,
            encoding: "tirfol01-le".into(),
            header_bytes: INSTANCE_HEADER_BYTES as u32,
            record_bytes: INSTANCE_RECORD_BYTES as u32,
        },
        seed: tir_nodes::util::p_seed(&params, "seed"),
    };
    let manifest_path = opts.out.join(MANIFEST);
    tir_io::foliage::write_manifest(&manifest, &manifest_path)?;
    Ok(FoliageReport {
        manifest_path,
        instances_path,
        maps: map_paths,
        layers: layers.into_iter().map(|l| l.name).collect(),
        instance_count: instances.len(),
        seconds: t0.elapsed().as_secs_f32(),
    })
}

/// True when the graph wires Surface Colour node `colour`'s Conifers or Broadleaves output
/// into anything.
pub fn plants_woods(graph: &Graph, colour: NodeId) -> bool {
    graph
        .wires
        .iter()
        .any(|w| w.from.node == colour && matches!(w.from.pin, 1 | 2))
}

/// Write the forest maps that are not `None` into `out`; their paths. A map that is `None`
/// removes the file an earlier build left there, so a folder never holds woods the build no
/// longer plants.
pub fn write_forest_maps(
    conifer: Option<&Field>,
    broadleaf: Option<&Field>,
    out: &Path,
) -> Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    for (map, file) in [(conifer, FOREST_CONIFER), (broadleaf, FOREST_BROADLEAF)] {
        let path = out.join(file);
        match map {
            Some(map) => {
                tir_io::foliage::export_density_png16(map, &path)?;
                paths.push(path);
            }
            None => match std::fs::remove_file(&path) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e).context(format!("removing the old {file}")),
            },
        }
    }
    Ok(paths)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_are_file_safe() {
        assert_eq!(file_slug("Rocks & debris"), "rocks_debris");
        assert_eq!(file_slug("  "), "layer");
        assert_eq!(file_slug("Ash 2"), "ash_2");
    }
}

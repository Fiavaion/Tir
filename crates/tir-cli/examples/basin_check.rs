//! Closed basins left by erosion, and how deep Rivers has to breach them.
//!
//! `cargo run --release -p tir-cli --example basin_check -- [--res 1009] [--cpu] [--all]
//! <project | scene:slug | recipe:slug>...` (`--all`: every shipped Scene and Recipe)
//!
//! Per project, on the output of the last Erosion node:
//! - basin max / mean: depth of `fill_sinks(eroded) − eroded`, deepest and averaged over the
//!   map,
//! - >10m: share of the map under more than 10 m of fill (a lake, or a rim Rivers must cut),
//!
//! and on the input of the last Rivers node, the course Rivers routes over
//! (`breached_surface`): how far below its input that course is cut through rims:
//! - breach max, and the number of cells cut more than 5 m.

use anyhow::Result;
use tir_core::{CancelToken, CookTarget, Field};
use tir_nodes::simulate::flow::{DRAINAGE_SEED, breached_surface, fill_sinks};
use tir_project::Project;

fn main() -> Result<()> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut res = 1009u32;
    if let Some(k) = args.iter().position(|a| a == "--res") {
        res = args[k + 1].parse()?;
        args.drain(k..k + 2);
    }
    let cpu = args.iter().any(|a| a == "--cpu");
    args.retain(|a| a != "--cpu");
    if args.iter().any(|a| a == "--all") {
        args.retain(|a| a != "--all");
        args.extend(
            tir_learn::all_scenes()
                .iter()
                .map(|s| format!("scene:{}", s.slug)),
        );
        args.extend(
            tir_learn::all_recipes()
                .iter()
                .map(|r| format!("recipe:{}", r.slug)),
        );
    }
    let engine = tir_cli::make_engine(cpu);
    let tmp = std::env::temp_dir().join("tir-basin-check");
    for a in args {
        let p = if let Some(s) = a.strip_prefix("scene:") {
            tir_learn::build_scene(s, &tmp.join(s))?
        } else if let Some(s) = a.strip_prefix("recipe:") {
            tir_learn::build_recipe(s, &tmp.join(s))?
        } else {
            Project::load(std::path::Path::new(&a))?
        };
        let target = CookTarget::square(res, p.meta.extent);
        let cancel = CancelToken::new();
        let dir = p.dir.as_deref();
        let order = p.graph.topo_order();
        let last = |t: &str| {
            order
                .iter()
                .rev()
                .find(|id| p.graph.nodes[id].type_id == t && !p.graph.nodes[id].bypass)
                .copied()
        };
        let cook = |id, pin: usize| -> Result<Field> {
            let (v, _) = engine.cook(&p.graph, id, &target, &cancel, dir)?;
            Ok(v[pin]
                .field()
                .ok_or_else(|| anyhow::anyhow!("not a field"))?
                .as_ref()
                .clone())
        };
        let Some(er) = last("erosion") else { continue };
        // Cook the input first so the time is the erosion's own.
        let before = match p.graph.inputs_of(er).find(|wi| wi.to.pin == 0).copied() {
            Some(wire) => Some(cook(wire.from.node, wire.from.pin as usize)?),
            None => None,
        };
        let t0 = std::time::Instant::now();
        let eroded = cook(er, 0)?;
        let secs = t0.elapsed().as_secs_f32();
        let (bmax, bmean, b10) = basins(&eroded);
        let (_, top) = eroded.min_max();
        let mean_h = eroded.data.iter().sum::<f32>() / eroded.data.len() as f32;
        let mut line = format!(
            "{a:<28} erosion {secs:>5.2}s  top {top:>5.0} mean {mean_h:>5.0}  basin max {bmax:>6.1} m mean {bmean:>6.2} m >10m {b10:>5.1}%"
        );
        if let Some(before) = before {
            let (m, a, _) = basins(&before);
            line += &format!(" (input max {m:>6.1} mean {a:>6.2})");
        }
        if let Some(rv) = last("rivers")
            && let Some(wire) = p.graph.inputs_of(rv).find(|wi| wi.to.pin == 0).copied()
        {
            let input = cook(wire.from.node, wire.from.pin as usize)?;
            let route = breached_surface(&input, DRAINAGE_SEED);
            let cut: Vec<f32> = input
                .data
                .iter()
                .zip(&route.data)
                .map(|(i, r)| i - r)
                .collect();
            let cmax = cut.iter().cloned().fold(0.0f32, f32::max);
            let c5 = cut.iter().filter(|&&c| c > 5.0).count();
            line += &format!("  | breach max {cmax:>6.1} m cells>5m {c5:>6}");
        }
        println!("{line}");
    }
    Ok(())
}

/// Deepest fill, mean fill over the map, and the share of the map (%) under more than 10 m.
fn basins(f: &Field) -> (f32, f32, f32) {
    let filled = fill_sinks(f, 0.0);
    let depth: Vec<f32> = filled
        .data
        .iter()
        .zip(&f.data)
        .map(|(a, b)| a - b)
        .collect();
    let n = depth.len() as f32;
    (
        depth.iter().cloned().fold(0.0f32, f32::max),
        depth.iter().sum::<f32>() / n,
        100.0 * depth.iter().filter(|&&d| d > 10.0).count() as f32 / n,
    )
}

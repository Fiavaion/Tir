//! Groove anisotropy metric: how strongly the fine relief an Erosion node carves is locked to
//! the grid axes and diagonals (the signature of single-direction steepest-descent routing:
//! parallel grooves along 0°, 45° and 90°, combs and faceted flats).
//!
//! `cargo run --release -p tir-cli --example groove_aniso -- [--res 1009] [--cpu] [--all]
//! <project | scene:slug>...` (`--all`: every shipped Scene)
//!
//! For each Erosion node: the fine relief is the eroded height minus a Gaussian blur of it
//! (sigma 3 cells). Its gradient (central differences) has orientation θ; weighted by the
//! squared gradient, the 8-fold harmonic A8 = mean cos(8θ) is 0 for relief with no preferred
//! direction and 1 for relief whose slopes all face along the axes or diagonals. Printed:
//! - a8: over every cell, a8_steep: over cells whose broad slope exceeds 15°,
//! - band: share of gradient energy within ±5° of an axis or diagonal (uniform = 22.2%),
//! - src: a8 of the Erosion node's input, the same measure before any erosion,
//! - cut: mean and 99th percentile of the lowering (input minus output), metres.
//!
//! `--set node.param=value` overrides a parameter (as `tir snapshot --set`), every project.
//! `--png <dir>` also writes a top-down hillshade of each Erosion node's height there.

use anyhow::{Context, Result};
use tir_core::{CancelToken, CookTarget, Field};
use tir_project::Project;

struct Aniso {
    a8: f64,
    a8_steep: f64,
    band: f64,
}

fn measure(f: &Field) -> Aniso {
    let (w, h) = (f.w as usize, f.h as usize);
    let mpp = f.extent.metres_per_px(f.w).max(1e-6);
    let blur = tir_nodes::util::gaussian_blur(f, 3.0);
    let fine: Vec<f32> = f.data.iter().zip(&blur.data).map(|(a, b)| a - b).collect();
    let (mut sw, mut s8, mut sws, mut s8s, mut band) = (0.0f64, 0.0f64, 0.0f64, 0.0f64, 0.0f64);
    let tol = 5f64.to_radians();
    for y in 4..h - 4 {
        for x in 4..w - 4 {
            let i = y * w + x;
            let gx = (fine[i + 1] - fine[i - 1]) as f64;
            let gy = (fine[i + w] - fine[i - w]) as f64;
            let wgt = gx * gx + gy * gy;
            if wgt <= 0.0 {
                continue;
            }
            let th = gy.atan2(gx);
            let c8 = (8.0 * th).cos();
            sw += wgt;
            s8 += wgt * c8;
            // Distance to the nearest multiple of 45°.
            let q = std::f64::consts::FRAC_PI_4;
            let r = th.rem_euclid(q);
            if r.min(q - r) <= tol {
                band += wgt;
            }
            let bx = (blur.data[i + 3] - blur.data[i - 3]) / (6.0 * mpp);
            let by = (blur.data[i + 3 * w] - blur.data[i - 3 * w]) / (6.0 * mpp);
            if (bx * bx + by * by).sqrt().atan().to_degrees() > 15.0 {
                sws += wgt;
                s8s += wgt * c8;
            }
        }
    }
    Aniso {
        a8: s8 / sw.max(1e-30),
        a8_steep: if sws > 0.0 { s8s / sws } else { f64::NAN },
        band: 100.0 * band / sw.max(1e-30),
    }
}

/// Grey hillshade, sun from the north-west at 35°, north up.
fn hillshade_png(f: &Field, path: &std::path::Path) -> Result<()> {
    let (w, h) = (f.w as usize, f.h as usize);
    let mpp = f.extent.metres_per_px(f.w).max(1e-6);
    let at = |x: i64, y: i64| {
        f.data[y.clamp(0, h as i64 - 1) as usize * w + x.clamp(0, w as i64 - 1) as usize]
    };
    let (az, alt) = (315f32.to_radians(), 35f32.to_radians());
    // A compass bearing: north is −y, the image's top row.
    let sun = [az.sin() * alt.cos(), -az.cos() * alt.cos(), alt.sin()];
    let mut px = Vec::with_capacity(w * h);
    for row in 0..h {
        // Row 0 of the image is the north edge, field row 0.
        let y = row as i64;
        for x in 0..w as i64 {
            let gx = (at(x + 1, y) - at(x - 1, y)) / (2.0 * mpp);
            let gy = (at(x, y + 1) - at(x, y - 1)) / (2.0 * mpp);
            let n = [-gx, -gy, 1.0];
            let l = (n[0] * n[0] + n[1] * n[1] + 1.0).sqrt();
            let d = (n[0] * sun[0] + n[1] * sun[1] + n[2] * sun[2]) / l;
            px.push((d.clamp(0.0, 1.0) * 255.0) as u8);
        }
    }
    std::fs::create_dir_all(path.parent().context("png dir")?)?;
    let file = std::fs::File::create(path)?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), f.w, f.h);
    enc.set_color(png::ColorType::Grayscale);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()?.write_image_data(&px)?;
    Ok(())
}

fn main() -> Result<()> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut res = 1009u32;
    let mut cpu = false;
    if let Some(k) = args.iter().position(|a| a == "--res") {
        res = args[k + 1].parse()?;
        args.drain(k..k + 2);
    }
    if let Some(k) = args.iter().position(|a| a == "--cpu") {
        cpu = true;
        args.remove(k);
    }
    let mut png_dir = None;
    if let Some(k) = args.iter().position(|a| a == "--png") {
        png_dir = Some(std::path::PathBuf::from(&args[k + 1]));
        args.drain(k..k + 2);
    }
    let mut sets = Vec::new();
    while let Some(k) = args.iter().position(|a| a == "--set") {
        sets.push(tir_cli::parse_override(&args[k + 1])?);
        args.drain(k..k + 2);
    }
    if args.iter().any(|a| a == "--all") {
        args.retain(|a| a != "--all");
        args.extend(
            tir_learn::all_scenes()
                .iter()
                .map(|s| format!("scene:{}", s.slug)),
        );
    }
    let engine = tir_cli::make_engine(cpu);
    let tmp = std::env::temp_dir().join("tir-groove-aniso");
    for a in args {
        let p = if let Some(s) = a.strip_prefix("scene:") {
            tir_learn::build_scene(s, &tmp.join(s))?
        } else {
            Project::load(std::path::Path::new(&a))?
        };
        let mut p = p;
        for (id, name, v) in &sets {
            p.graph
                .node_mut(*id)?
                .params
                .insert(name.clone(), v.clone());
        }
        let target = CookTarget::square(res, p.meta.extent);
        let cancel = CancelToken::new();
        for id in p.graph.topo_order() {
            if p.graph.nodes[&id].type_id != "erosion" {
                continue;
            }
            let (values, _) = engine.cook(&p.graph, id, &target, &cancel, p.dir.as_deref())?;
            let out = values.first().and_then(|v| v.field()).context("height")?;
            let src = p
                .graph
                .inputs_of(id)
                .find(|w| w.to.pin == 0)
                .map(|w| -> Result<(f64, f64, f64)> {
                    let (v, _) =
                        engine.cook(&p.graph, w.from.node, &target, &cancel, p.dir.as_deref())?;
                    let f = v
                        .get(w.from.pin as usize)
                        .and_then(|v| v.field())
                        .context("src")?;
                    // Mean and 99th percentile of the lowering.
                    let mut cut: Vec<f32> =
                        f.data.iter().zip(&out.data).map(|(a, b)| a - b).collect();
                    let mean = cut.iter().map(|&v| v as f64).sum::<f64>() / cut.len() as f64;
                    cut.sort_by(f32::total_cmp);
                    let p99 = cut[cut.len() * 99 / 100] as f64;
                    Ok((measure(f).a8, mean, p99))
                })
                .transpose()?
                .unwrap_or((f64::NAN, f64::NAN, f64::NAN));
            let m = measure(out);
            if let Some(dir) = &png_dir {
                let name = a.rsplit(['/', ':']).next().unwrap_or(&a);
                hillshade_png(out, &dir.join(format!("{name}-{}.png", id.0)))?;
            }
            println!(
                "{:<24} node {:>3}  a8={:>6.3}  a8_steep={:>6.3}  band={:>5.1}%  src a8={:>6.3}  cut mean={:>6.1} m p99={:>6.1} m",
                a.rsplit(['/', ':']).next().unwrap_or(&a),
                id.0,
                m.a8,
                m.a8_steep,
                m.band,
                src.0,
                src.1,
                src.2
            );
        }
    }
    Ok(())
}

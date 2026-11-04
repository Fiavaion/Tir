//! River straightness metric: how much of the drawn rivers and erosion channels lie on dead
//! straight lines along the grid axes or diagonals (the signature of steepest-descent routing
//! across flat ground: straight runs joined by 45° and 90° turns).
//!
//! `cargo run --release -p tir-cli --example river_lines -- [--res 1009] [--cpu] [--all]
//! <project | scene:slug | recipe:slug>...` (`--all`: every shipped Scene and Recipe)
//!
//! Channel cells: a Rivers node's `rivers` mask at full strength, an Erosion or Landscape
//! Erosion node's `flow` mask at 0.5 or more (the larger streams), thinned to one-cell
//! centrelines. For each centreline cell the longest unbroken run of centreline cells through
//! it along each of the four grid lines (east-west, north-south and the two diagonals) is
//! measured. Printed per node:
//! - line24 / line48: share of centreline cells on such a run of at least 24 / 48 cells,
//! - low: line24 for centreline cells on low ground (local slope under 5°).
//!
//! A meandering channel almost never holds a 24-cell run along one grid line.

use anyhow::{Context, Result};
use tir_core::{CancelToken, CookTarget, Field};
use tir_project::Project;

const DIRS: [(i64, i64); 4] = [(1, 0), (0, 1), (1, 1), (1, -1)];

#[derive(Default, Clone, Copy)]
struct Stats {
    cells: usize,
    l24: usize,
    l48: usize,
}

impl Stats {
    fn line(&self) -> String {
        let pct = |a: usize| {
            if self.cells == 0 {
                f32::NAN
            } else {
                100.0 * a as f32 / self.cells as f32
            }
        };
        format!(
            "n={:>6} line24={:>5.1}% line48={:>5.1}%",
            self.cells,
            pct(self.l24),
            pct(self.l48)
        )
    }
}

/// Zhang & Suen (CACM 1984) thinning: reduce the channel mask to a one-cell centreline, so a
/// wide river counts its course, not its breadth.
fn thin(mask: &[bool], w: usize, h: usize) -> Vec<bool> {
    let mut m = mask.to_vec();
    loop {
        let mut changed = false;
        for pass in 0..2 {
            let mut del = vec![];
            for y in 1..h - 1 {
                for x in 1..w - 1 {
                    let i = y * w + x;
                    if !m[i] {
                        continue;
                    }
                    let at = |dx: i64, dy: i64| {
                        m[(y as i64 + dy) as usize * w + (x as i64 + dx) as usize] as u32
                    };
                    // P2..P9 clockwise from north.
                    let p = [
                        at(0, -1),
                        at(1, -1),
                        at(1, 0),
                        at(1, 1),
                        at(0, 1),
                        at(-1, 1),
                        at(-1, 0),
                        at(-1, -1),
                    ];
                    let b: u32 = p.iter().sum();
                    let a = (0..8).filter(|&k| p[k] == 0 && p[(k + 1) % 8] == 1).count();
                    let ok = if pass == 0 {
                        p[0] * p[2] * p[4] == 0 && p[2] * p[4] * p[6] == 0
                    } else {
                        p[0] * p[2] * p[6] == 0 && p[0] * p[4] * p[6] == 0
                    };
                    if (2..=6).contains(&b) && a == 1 && ok {
                        del.push(i);
                    }
                }
            }
            changed |= !del.is_empty();
            for i in del {
                m[i] = false;
            }
        }
        if !changed {
            return m;
        }
    }
}

/// Longest axis or diagonal run of `chan` cells through every cell.
fn runs(chan: &[bool], w: usize, h: usize) -> Vec<u32> {
    let mut best = vec![0u32; w * h];
    for (dx, dy) in DIRS {
        // Walk each line from its start; a run's length is written back to all its cells.
        let mut run = vec![0u32; w * h];
        for i in 0..w * h {
            if !chan[i] || run[i] != 0 {
                continue;
            }
            let (mut x, mut y) = ((i % w) as i64, (i / w) as i64);
            // Back up to the start of the run.
            while {
                let (px, py) = (x - dx, y - dy);
                px >= 0
                    && py >= 0
                    && px < w as i64
                    && py < h as i64
                    && chan[py as usize * w + px as usize]
            } {
                x -= dx;
                y -= dy;
            }
            let mut cells = vec![];
            while x >= 0
                && y >= 0
                && x < w as i64
                && y < h as i64
                && chan[y as usize * w + x as usize]
            {
                cells.push(y as usize * w + x as usize);
                x += dx;
                y += dy;
            }
            let n = cells.len() as u32;
            for c in cells {
                run[c] = n;
            }
        }
        for i in 0..w * h {
            best[i] = best[i].max(run[i]);
        }
    }
    best
}

fn measure(height: &Field, chan: &[bool]) -> (Stats, Stats) {
    let (w, h) = (height.w as usize, height.h as usize);
    let mpp = height.extent.metres_per_px(height.w).max(1e-6);
    let best = runs(chan, w, h);
    let slope_deg = |i: usize| {
        let at = |xx: i64, yy: i64| {
            height.data[yy.clamp(0, h as i64 - 1) as usize * w + xx.clamp(0, w as i64 - 1) as usize]
        };
        let (x, y) = ((i % w) as i64, (i / w) as i64);
        let gx = (at(x + 3, y) - at(x - 3, y)) / (6.0 * mpp);
        let gy = (at(x, y + 3) - at(x, y - 3)) / (6.0 * mpp);
        (gx * gx + gy * gy).sqrt().atan().to_degrees()
    };
    let (mut all, mut low) = (Stats::default(), Stats::default());
    for i in 0..w * h {
        if !chan[i] {
            continue;
        }
        let s = Stats {
            cells: 1,
            l24: (best[i] >= 24) as usize,
            l48: (best[i] >= 48) as usize,
        };
        for t in [&mut all]
            .into_iter()
            .chain((slope_deg(i) < 5.0).then_some(&mut low))
        {
            t.cells += s.cells;
            t.l24 += s.l24;
            t.l48 += s.l48;
        }
    }
    (all, low)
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
    let tmp = std::env::temp_dir().join("tir-river-lines");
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
        for id in p.graph.topo_order() {
            let node = &p.graph.nodes[&id];
            let (pin, cut) = match node.type_id.as_str() {
                "erosion" | "landscape_erosion" => (1, 0.5),
                "rivers" => (2, 0.99),
                _ => continue,
            };
            let (values, _) = engine.cook(&p.graph, id, &target, &cancel, p.dir.as_deref())?;
            let height = values.first().and_then(|v| v.field()).context("height")?;
            let mask = values.get(pin).and_then(|v| v.field()).context("mask")?;
            let chan: Vec<bool> = mask.data.iter().map(|&v| v >= cut).collect();
            let chan = thin(&chan, mask.w as usize, mask.h as usize);
            let (all, low) = measure(height, &chan);
            println!(
                "{:<26} {:<8} all {}   low {}",
                a.rsplit('/').next().unwrap_or(&a),
                node.type_id,
                all.line(),
                low.line()
            );
        }
    }
    Ok(())
}

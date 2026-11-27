//! Test-only relief measures, after the Phase 1a audit's `metrics.py`: steep cells, the largest
//! neighbour step, fine axis-lock, anisotropy and flat facets. Each works on a field's own cell
//! size, so a test can hold a node to the audit's gates without leaving Rust.

use crate::util::gaussian_blur;
use tir_core::Field;

fn cell(f: &Field) -> f32 {
    f.extent.metres_per_px(f.w)
}

/// The steeper of the steps to the right and below, for every cell that has both.
fn steps(f: &Field) -> impl Iterator<Item = f32> + '_ {
    let (w, h) = (f.w, f.h);
    (0..h - 1).flat_map(move |y| {
        (0..w - 1).map(move |x| {
            let c = f.get(x, y);
            (f.get(x + 1, y) - c).abs().max((f.get(x, y + 1) - c).abs())
        })
    })
}

/// Percent of cells whose steeper neighbour step is over `deg`.
pub fn pct_steeper_than(f: &Field, deg: f32) -> f32 {
    let lim = deg.to_radians().tan() * cell(f);
    let (mut n, mut over) = (0usize, 0usize);
    for s in steps(f) {
        n += 1;
        over += usize::from(s > lim);
    }
    100.0 * over as f32 / n.max(1) as f32
}

/// The largest step between neighbours along x or y, metres.
pub fn max_step(f: &Field) -> f32 {
    steps(f).fold(0.0, f32::max)
}

/// Gradients of the field high-passed at `sigma_m`, weighted by their squared length.
fn hp_gradients(f: &Field, sigma_m: f32) -> Vec<(f32, f32)> {
    let low = gaussian_blur(f, sigma_m / cell(f));
    let hp: Vec<f32> = f.data.iter().zip(&low.data).map(|(a, b)| a - b).collect();
    let (w, h) = (f.w as usize, f.h as usize);
    let at = |x: usize, y: usize| hp[y * w + x];
    let mut g = Vec::with_capacity(w * h);
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            g.push((
                0.5 * (at(x + 1, y) - at(x - 1, y)),
                0.5 * (at(x, y + 1) - at(x, y - 1)),
            ));
        }
    }
    g
}

/// Share of gradient energy within ±3° of the grid axes, over the share a uniform spread puts
/// there (1 = isotropic, the audit gate is ≤ 1.15).
pub fn axis_lock(f: &Field, sigma_m: f32) -> f32 {
    let (mut tot, mut on) = (0.0f64, 0.0f64);
    for (gx, gy) in hp_gradients(f, sigma_m) {
        let w = (gx * gx + gy * gy) as f64;
        let th = gy.atan2(gx).to_degrees().rem_euclid(180.0);
        let d = (th % 90.0).min(90.0 - th % 90.0);
        tot += w;
        if d < 3.0 {
            on += w;
        }
    }
    (on / tot.max(1e-30) / (12.0 / 180.0)) as f32
}

/// |Σ w e^{2iθ}| / Σ w over the gradients high-passed at `sigma_m`: 0 isotropic, 1 combed.
pub fn aniso(f: &Field, sigma_m: f32) -> f32 {
    let (mut c, mut s, mut tot) = (0.0f64, 0.0f64, 0.0f64);
    for (gx, gy) in hp_gradients(f, sigma_m) {
        let w = (gx * gx + gy * gy) as f64;
        let th = 2.0 * (gy as f64).atan2(gx as f64);
        c += w * th.cos();
        s += w * th.sin();
        tot += w;
    }
    ((c * c + s * s).sqrt() / tot.max(1e-30)) as f32
}

/// The field at (x, y) in cell coordinates, bilinear between the four cells around it.
fn bilinear(f: &Field, x: f32, y: f32) -> f32 {
    let (x, y) = (
        x.clamp(0.0, (f.w - 1) as f32),
        y.clamp(0.0, (f.h - 1) as f32),
    );
    let (x0, y0) = (x.floor() as u32, y.floor() as u32);
    let (x1, y1) = ((x0 + 1).min(f.w - 1), (y0 + 1).min(f.h - 1));
    let (tx, ty) = (x - x0 as f32, y - y0 as f32);
    let top = f.get(x0, y0) + (f.get(x1, y0) - f.get(x0, y0)) * tx;
    let bot = f.get(x0, y1) + (f.get(x1, y1) - f.get(x0, y1)) * tx;
    top + (bot - top) * ty
}

/// How far the `level` contour of `f` lies from the straight line through `o` (cell
/// coordinates) with unit normal `n`, in cells along `n`. Per row (or per column, whichever
/// runs closer to `n`), the crossing is placed to a fraction of a cell by linear interpolation
/// and the one nearest the line within `search` cells is taken; rows with no crossing there, or
/// whose search would leave the grid, are skipped.
pub fn edge_offsets(f: &Field, level: f32, o: [f32; 2], n: [f32; 2], search: f32) -> Vec<f32> {
    let along_x = n[0].abs() >= n[1].abs();
    let (len, lines) = if along_x { (f.w, f.h) } else { (f.h, f.w) };
    let at = |s: u32, l: u32| if along_x { f.get(s, l) } else { f.get(l, s) };
    // Coordinates (along the scan, across it) of o and n.
    let (o_s, o_l, n_s, n_l) = if along_x {
        (o[0], o[1], n[0], n[1])
    } else {
        (o[1], o[0], n[1], n[0])
    };
    let mut out = Vec::new();
    for l in 0..lines {
        let ideal = o_s - (l as f32 - o_l) * n_l / n_s;
        let (lo, hi) = ((ideal - search).floor(), (ideal + search).ceil());
        if lo < 0.0 || hi > (len - 1) as f32 {
            continue;
        }
        let mut best: Option<f32> = None;
        for s in lo as u32..hi as u32 {
            let (a, b) = (at(s, l), at(s + 1, l));
            if a == b || (a - level) * (b - level) > 0.0 {
                continue;
            }
            let c = s as f32 + (level - a) / (b - a);
            let d = (c - o_s) * n_s + (l as f32 - o_l) * n_l;
            if best.is_none_or(|e| d.abs() < e.abs()) {
                best = Some(d);
            }
        }
        out.extend(best);
    }
    out
}

/// The most any cell within `band` cells of the straight line through `o` with unit normal `n`
/// stands above both of its neighbours one cell along the line either way (sampled
/// bilinearly): the height of the single-cell teeth of an edge that stair-steps across the
/// grid. Bilinear sampling itself rounds a smooth edge's profile by a little of its step.
pub fn edge_tooth(f: &Field, o: [f32; 2], n: [f32; 2], band: f32) -> f32 {
    let t = [-n[1], n[0]];
    let mut tooth = 0.0f32;
    for y in 1..f.h - 1 {
        for x in 1..f.w - 1 {
            let (px, py) = (x as f32, y as f32);
            if ((px - o[0]) * n[0] + (py - o[1]) * n[1]).abs() > band {
                continue;
            }
            let c = f.get(x, y);
            let a = bilinear(f, px + t[0], py + t[1]);
            let b = bilinear(f, px - t[0], py - t[1]);
            tooth = tooth.max(c - a.max(b));
        }
    }
    tooth
}

/// Percent of cells steeper than 10° whose curvature is under 5e-4 /m: flat facets, measured
/// after a one-cell blur as the audit does.
pub fn planar_pct(f: &Field) -> f32 {
    let z = gaussian_blur(f, 1.0);
    let c = cell(f);
    let (w, h) = (f.w as usize, f.h as usize);
    let at = |x: usize, y: usize| z.data[y * w + x];
    let mut n = 0usize;
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let gx = (at(x + 1, y) - at(x - 1, y)) / (2.0 * c);
            let gy = (at(x, y + 1) - at(x, y - 1)) / (2.0 * c);
            if (gx * gx + gy * gy).sqrt() <= 10f32.to_radians().tan() {
                continue;
            }
            let zxx = (at(x + 1, y) - 2.0 * at(x, y) + at(x - 1, y)) / (c * c);
            let zyy = (at(x, y + 1) - 2.0 * at(x, y) + at(x, y - 1)) / (c * c);
            let zxy = (at(x + 1, y + 1) - at(x - 1, y + 1) - at(x + 1, y - 1) + at(x - 1, y - 1))
                / (4.0 * c * c);
            if (zxx * zxx + zyy * zyy + zxy * zxy).sqrt() < 5e-4 {
                n += 1;
            }
        }
    }
    100.0 * n as f32 / (w * h) as f32
}

//! Glacial Carve: U-shaped troughs where glaciers flowed.
//!
//! A trough follows centre-lines: the node's own drawn paths, or, with none drawn, the valleys
//! of the land above an elevation threshold, found by routing flow over a coarse copy of the
//! land (a cell a quarter of the trough wide) and smoothing the D8 courses into polylines.
//!
//! The cross-section comes from the exact distance to each straight piece of a centre-line, not
//! from a nearest-cell lookup, so it is the same at any angle and resolution. Each piece offers
//! a parabolic trough surface, floor `z - D` rising as `D (d / hw)²`; a cell is lowered to it
//! where the land stands higher, eased in over a few metres (a soft ramp) and faded out from two
//! to three half-widths so the cut ends with the land. The deepest cut of all pieces wins. The
//! cut is never negative, so the node only lowers the land, and every term is continuous in
//! world position, so it leaves no one-cell walls.

use crate::noise::Fractal;
use crate::shapes::node;
use crate::simulate::flow::{breached_surface, drainage_seed};
use crate::util::*;
use rayon::prelude::*;
use tir_core::{
    CancelToken, CookCtx, CookError, DataKind, Field, NodeImpl, NodeSchema, PATHS_PARAM,
    ParamSchema, ParamValue, Params, Path, PinSchema, Registry, Unit, Value,
};

pub const GLACIAL_CARVE: &str = "glacial_carve";

pub fn register(r: &mut Registry) {
    r.register(GlacialCarve);
}

/// The cut fades out between these multiples of the half-width from the centre-line.
const FADE_FROM: f32 = 2.0;
const FADE_TO: f32 = 3.0;
/// The cut is at most this many times the local depth.
const MAX_CUT: f32 = 2.0;
/// Coarse routing cells per trough width.
const CELLS_PER_WIDTH: f32 = 4.0;
/// Coarse routing grids are never larger than this along a side.
const MAX_COARSE: u32 = 512;
/// A valley holds a glacier where at least (this × trough width)² of land drains into it.
const CATCHMENT_WIDTHS: f32 = 2.5;

/// One vertex of a centre-line: where it is, the height of the ice surface reference there,
/// and the trough's half-width and depth.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Vertex {
    pos: [f32; 2],
    z: f32,
    hw: f32,
    depth: f32,
}

impl Vertex {
    fn lerp(&self, b: &Vertex, t: f32) -> Vertex {
        let l = |x: f32, y: f32| x + (y - x) * t;
        Vertex {
            pos: [l(self.pos[0], b.pos[0]), l(self.pos[1], b.pos[1])],
            z: l(self.z, b.z),
            hw: l(self.hw, b.hw),
            depth: l(self.depth, b.depth),
        }
    }
}

/// A straight piece of a centre-line and the world box outside which it cuts nothing.
struct Seg {
    a: Vertex,
    b: Vertex,
    bounds: [f32; 4],
}

impl Seg {
    fn new(a: Vertex, b: Vertex) -> Seg {
        let r = FADE_TO * a.hw.max(b.hw) + 1.0;
        Seg {
            a,
            b,
            bounds: [
                a.pos[0].min(b.pos[0]) - r,
                a.pos[1].min(b.pos[1]) - r,
                a.pos[0].max(b.pos[0]) + r,
                a.pos[1].max(b.pos[1]) + r,
            ],
        }
    }

    /// Distance from `p` to the piece and how far along it the closest point lies (0..1).
    #[inline]
    fn closest(&self, p: [f32; 2]) -> (f32, f32) {
        let (a, b) = (self.a.pos, self.b.pos);
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let len2 = dx * dx + dy * dy;
        let t = if len2 > 0.0 {
            (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let (cx, cy) = (a[0] + t * dx, a[1] + t * dy);
        ((p[0] - cx).hypot(p[1] - cy), t)
    }
}

/// Settings shared by both ways of finding centre-lines.
struct Trough {
    width: f32,
    depth: f32,
    overdeepening: f32,
    seed: u32,
}

/// Smooth a polyline's positions with a moving average `k` vertices either side, keeping its
/// two ends where they are (a tributary still meets its trunk), twice.
fn smooth_positions(v: &mut [Vertex], k: usize) {
    let n = v.len();
    if n < 3 || k == 0 {
        return;
    }
    for _ in 0..2 {
        let src: Vec<[f32; 2]> = v.iter().map(|x| x.pos).collect();
        for i in 1..n - 1 {
            // A window that shrinks near the ends, so the ends stay put and the line stays smooth.
            let r = k.min(i).min(n - 1 - i);
            let (mut sx, mut sy) = (0.0f32, 0.0f32);
            for p in &src[i - r..=i + r] {
                sx += p[0];
                sy += p[1];
            }
            let m = (2 * r + 1) as f32;
            v[i].pos = [sx / m, sy / m];
        }
    }
}

/// Centre-lines from drawn paths: each path's curve, the reference height being the land along
/// it smoothed over one trough width.
fn path_lines(paths: &[Path], src: &Field, t: &Trough) -> Vec<Vec<Vertex>> {
    paths
        .iter()
        .filter_map(|p| {
            let c = p.curve();
            if c.is_empty() {
                return None;
            }
            let z: Vec<f32> = c
                .iter()
                .map(|s| src.sample_world(s.pos[0], s.pos[1]))
                .collect();
            let half = 0.5 * t.width;
            let mut lo = 0usize;
            let mut hi = 0usize;
            let line = c
                .iter()
                .enumerate()
                .map(|(i, s)| {
                    while c[lo].s_m < s.s_m - half {
                        lo += 1;
                    }
                    while hi + 1 < c.len() && c[hi + 1].s_m <= s.s_m + half {
                        hi += 1;
                    }
                    let hi = hi.max(i);
                    let zm = z[lo..=hi].iter().sum::<f32>() / (hi - lo + 1) as f32;
                    Vertex {
                        pos: s.pos,
                        z: zm,
                        hw: 0.5 * t.width,
                        depth: t.depth,
                    }
                })
                .collect();
            Some(line)
        })
        .collect()
}

/// The ice fades in over this many metres either side of the elevation threshold.
fn ice_band(t: &Trough) -> f32 {
    t.depth.max(50.0)
}

/// Centre-lines from the land's valleys above `threshold`: D8 courses over a coarse, breached
/// copy of the land where enough drains through, smoothed into polylines. With `hanging`, a
/// tributary is cut shallower than its trunk in proportion to its catchment, so its floor
/// hangs above the main trough where they meet.
fn flow_lines(src: &Field, t: &Trough, threshold: f32, hanging: bool) -> Vec<Vec<Vertex>> {
    let ext = src.extent;
    let target = (t.width / CELLS_PER_WIDTH).max(ext.metres_per_px(src.w));
    let gw = ((ext.size_m[0] / target).round() as u32).clamp(8, MAX_COARSE);
    let gh = ((ext.size_m[1] / target).round() as u32).clamp(8, MAX_COARSE);
    let (cx, cy) = (ext.size_m[0] / gw as f32, ext.size_m[1] / gh as f32);
    // Average the land over each coarse cell from a fixed sub-grid of world points, so the
    // coarse land is the same whatever the cook resolution.
    let sub = ((cx.max(cy) / ext.metres_per_px(src.w)).ceil() as u32).clamp(1, 6);
    let coarse = Field::from_fn(gw, gh, ext, |x, y| {
        let mut s = 0.0;
        for j in 0..sub {
            for i in 0..sub {
                let wx = ext.origin_m[0] + (x as f32 + (i as f32 + 0.5) / sub as f32) * cx;
                let wy = ext.origin_m[1] + (y as f32 + (j as f32 + 0.5) / sub as f32) * cy;
                s += src.sample_world(wx, wy);
            }
        }
        s / (sub * sub) as f32
    });
    let filled = breached_surface(&coarse, drainage_seed(t.seed));
    let (w, h) = (gw as usize, gh as usize);
    let n = w * h;
    let z = &filled.data;
    // Steepest descent; ties go to the first neighbour in a fixed order.
    let rcv: Vec<usize> = (0..n)
        .into_par_iter()
        .map(|i| {
            let (x, y) = ((i % w) as i64, (i / w) as i64);
            let mut best = i;
            let mut drop = 0.0f32;
            for (dx, dy) in [
                (-1i64, -1i64),
                (0, -1),
                (1, -1),
                (-1, 0),
                (1, 0),
                (-1, 1),
                (0, 1),
                (1, 1),
            ] {
                let (nx, ny) = (x + dx, y + dy);
                if nx < 0 || ny < 0 || nx >= w as i64 || ny >= h as i64 {
                    continue;
                }
                let j = ny as usize * w + nx as usize;
                let d = (z[i] - z[j]) / ((dx * dx + dy * dy) as f32).sqrt();
                if d > drop {
                    drop = d;
                    best = j;
                }
            }
            best
        })
        .collect();
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| z[b].total_cmp(&z[a]).then(a.cmp(&b)));
    let mut acc = vec![cx * cy; n];
    for &i in &order {
        if rcv[i] != i {
            acc[rcv[i]] += acc[i];
        }
    }
    let a_min = (CATCHMENT_WIDTHS * t.width).powi(2);
    let band = ice_band(t);
    let ice = |i: usize| smoothstep(threshold - band, threshold + band, coarse.data[i]);
    let channel: Vec<bool> = (0..n).map(|i| acc[i] >= a_min && ice(i) > 0.0).collect();
    let acc_max = (0..n)
        .filter(|&i| channel[i])
        .map(|i| acc[i])
        .fold(0.0f32, f32::max);
    if acc_max <= 0.0 {
        return vec![];
    }
    let mut donors = vec![0u32; n];
    for i in 0..n {
        if channel[i] && rcv[i] != i && channel[rcv[i]] {
            donors[rcv[i]] += 1;
        }
    }
    let vertex = |i: usize| {
        let size = (acc[i] / acc_max).sqrt().clamp(0.0, 1.0);
        let wide = 0.55 + 0.45 * size;
        let deep = if hanging { 0.35 + 0.65 * size } else { 1.0 };
        Vertex {
            pos: ext.world_at((i % w) as u32, (i / w) as u32, gw, gh),
            z: z[i],
            hw: 0.5 * t.width * wide,
            depth: t.depth * deep * ice(i),
        }
    };
    let mut seen = vec![false; n];
    let mut lines = vec![];
    for head in 0..n {
        if !channel[head] || donors[head] != 0 {
            continue;
        }
        let mut line = vec![vertex(head)];
        seen[head] = true;
        let mut c = head;
        loop {
            let next = rcv[c];
            if next == c {
                break;
            }
            // Below the ice the trough ends over one more piece; at a trunk it joins it.
            line.push(vertex(next));
            if seen[next] || !channel[next] {
                break;
            }
            seen[next] = true;
            c = next;
        }
        if line.len() >= 2 {
            smooth_positions(&mut line, (CELLS_PER_WIDTH * 0.5) as usize);
            lines.push(line);
        }
    }
    lines
}

/// Lower `src` into the troughs along `lines`. Returns the land and the cut as a 0..1 mask.
/// With `ice` (low, high), the cut fades out with the land's own height from `high` down to
/// `low`, so land below `low` is left exactly as it was.
fn carve(
    src: &Field,
    lines: &[Vec<Vertex>],
    t: &Trough,
    ice: Option<(f32, f32)>,
    cancel: &CancelToken,
) -> Result<(Field, Field), CookError> {
    let segs: Vec<Seg> = lines
        .iter()
        .flat_map(|l| {
            let one = (l.len() == 1).then(|| Seg::new(l[0], l[0]));
            l.windows(2).map(|p| Seg::new(p[0], p[1])).chain(one)
        })
        .collect();
    let mut out = src.clone();
    let mut cut = Field::new(src.w, src.h, src.extent);
    if segs.is_empty() || t.depth <= 0.0 {
        return Ok((out, cut));
    }
    let basins = Fractal {
        octaves: 2,
        lacunarity: 2.0,
        gain: 0.5,
        seed: tir_core::hash::hash_u32(t.seed ^ 0x6c61_6369),
    };
    let basin_m = 1.5 * t.width.max(1.0);
    let (w, h, ext) = (src.w, src.h, src.extent);
    out.data
        .par_chunks_mut(w as usize)
        .zip(cut.data.par_chunks_mut(w as usize))
        .enumerate()
        .for_each(|(row, (ol, cl))| {
            if cancel.is_cancelled() {
                return;
            }
            let wy = ext.world_at(0, row as u32, w, h)[1];
            let near: Vec<&Seg> = segs
                .iter()
                .filter(|s| wy >= s.bounds[1] && wy <= s.bounds[3])
                .collect();
            if near.is_empty() {
                return;
            }
            for x in 0..w as usize {
                let p = ext.world_at(x as u32, row as u32, w, h);
                let land = ol[x];
                let mut best = 0.0f32;
                let mut frac = 0.0f32;
                for s in &near {
                    if p[0] < s.bounds[0] || p[0] > s.bounds[2] {
                        continue;
                    }
                    let (d, tt) = s.closest(p);
                    let v = s.a.lerp(&s.b, tt);
                    if v.depth <= 0.0 || d >= FADE_TO * v.hw {
                        continue;
                    }
                    // Basins and bars along the floor: deeper by up to `overdeepening`, as a
                    // smooth function of the closest point on the centre-line.
                    let od = if t.overdeepening > 0.0 {
                        let n = basins.fbm(v.pos[0] / basin_m, v.pos[1] / basin_m);
                        1.0 + t.overdeepening * smoothstep(-0.35, 0.35, n)
                    } else {
                        1.0
                    };
                    let depth = v.depth * od;
                    let u = d / v.hw;
                    let surface = v.z - depth + depth * u * u;
                    let k = 0.05 * depth;
                    let x_ = land - surface;
                    let soft = if x_ >= k {
                        x_
                    } else if x_ <= -k {
                        0.0
                    } else {
                        (x_ + k) * (x_ + k) / (4.0 * k)
                    };
                    // Never more than twice the ice's depth here, so where the ice thins out
                    // (or the coarse reference sits low) the cut thins out with it.
                    let c = soft.min(MAX_CUT * depth)
                        * (1.0 - smoothstep(FADE_FROM * v.hw, FADE_TO * v.hw, d));
                    if c > best {
                        best = c;
                        frac = (c / depth.max(1e-3)).clamp(0.0, 1.0);
                    }
                }
                if let Some((lo, hi)) = ice {
                    let k = smoothstep(lo, hi, land);
                    best *= k;
                    frac *= k;
                }
                if best > 0.0 {
                    ol[x] = land - best;
                    cl[x] = frac;
                }
            }
        });
    cancel.check()?;
    Ok((out, cut))
}

node!(
    GlacialCarve,
    NodeSchema::new(
        GLACIAL_CARVE,
        "Glacial Carve",
        "Simulate",
        "Carves the U-shaped troughs glaciers leave: along paths you give it, or, with none, down the valleys above a chosen height."
    )
    .synonyms(&[
        "glacier",
        "glacial",
        "u-valley",
        "u-shaped valley",
        "trough",
        "fjord",
        "glen",
        "ice",
        "cirque",
        "hanging valley"
    ])
    .input(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("trough", DataKind::Mask).change())
    .param(ParamSchema::paths(
        PATHS_PARAM,
        "Centre lines",
        "Lines the glaciers flowed along, as points in metres. With none, the valleys above Elevation threshold are carved."
    ))
    .param(
        ParamSchema::float(
            "width",
            "Trough width",
            "Width of a main trough from wall to wall at its floor's shoulders.",
            Unit::Metres,
            50.0,
            20000.0,
            1200.0
        )
        .key()
        .log()
    )
    .param(ParamSchema::float(
        "depth",
        "Depth",
        "How far the ice cut the trough floor below the valley it followed.",
        Unit::Metres,
        0.0,
        3000.0,
        300.0
    ).key())
    .param(ParamSchema::float(
        "threshold",
        "Elevation threshold",
        "With no centre lines drawn, valleys are carved where they lie above this height; the ice fades out over a band about one depth either side.",
        Unit::Metres,
        -1000.0,
        9000.0,
        0.0
    ).key())
    .param(ParamSchema::float(
        "overdeepening",
        "Overdeepening",
        "How much deeper the ice dug in places along the floor, leaving basins that hold lakes.",
        Unit::Ratio,
        0.0,
        1.0,
        0.3
    ))
    .param(ParamSchema::boolean(
        "hanging",
        "Hanging valleys",
        "Side valleys are cut shallower than the main trough, so they end high on its wall.",
        true
    ))
    .param(ParamSchema::seed_with("seed", "Where the floor basins lie and how valleys drain across flats.", 1)),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        let t = Trough {
            width: p_f32(p, "width").max(1.0),
            depth: p_f32(p, "depth").max(0.0),
            overdeepening: p_f32(p, "overdeepening").clamp(0.0, 1.0),
            seed: p_seed_or(p, "seed", 1),
        };
        let paths = p
            .get(PATHS_PARAM)
            .and_then(ParamValue::paths)
            .map_or(&[][..], |l| l.0.as_slice());
        let (lines, ice) = if paths.iter().any(|p| !p.points.is_empty()) {
            (path_lines(paths, src, &t), None)
        } else {
            let thr = p_f32(p, "threshold");
            let band = ice_band(&t);
            (
                flow_lines(src, &t, thr, p_bool(p, "hanging")),
                Some((thr - band, thr + band)),
            )
        };
        let (out, cut) = carve(src, &lines, &t, ice, ctx.cancel)?;
        Ok(vec![height(out), mask(cut)])
    }
);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::relief_metrics::{axis_lock, max_step};
    use tir_core::{Extent, PathList, PathPoint};

    const N: u32 = 256;
    const SIZE: f32 = 6000.0;

    fn cook(src: &Field, paths: Vec<Vec<[f32; 2]>>, set: &[(&str, ParamValue)]) -> Vec<Value> {
        let cancel = CancelToken::new();
        let ctx = CookCtx {
            w: src.w,
            h: src.h,
            extent: src.extent,
            cancel: &cancel,
            backend: None,
            project_dir: None,
        };
        let mut p = GlacialCarve.schema().default_params();
        let list: Vec<Path> = paths
            .into_iter()
            .map(|pts| Path {
                name: "Ice".into(),
                points: pts
                    .into_iter()
                    .map(|q| PathPoint::new(q, 300.0, 0.0))
                    .collect(),
            })
            .collect();
        p.insert(PATHS_PARAM.into(), ParamValue::Paths(PathList::new(list)));
        for (k, v) in set {
            p.insert((*k).into(), v.clone());
        }
        let inputs = [Some(height(src.clone()))];
        let a = GlacialCarve.cook(&ctx, &inputs, &p).unwrap();
        let b = GlacialCarve.cook(&ctx, &inputs, &p).unwrap();
        for (x, y) in a.iter().zip(&b) {
            let (x, y) = (x.field().unwrap(), y.field().unwrap());
            assert!(
                x.data
                    .iter()
                    .zip(&y.data)
                    .all(|(u, v)| u.to_bits() == v.to_bits())
            );
        }
        a
    }

    fn plane(z: f32) -> Field {
        Field::from_fn(N, N, Extent::square(SIZE), |_, _| z)
    }

    fn only_lowers(src: &Field, out: &Field) {
        assert!(
            src.data.iter().zip(&out.data).all(|(s, o)| o <= s),
            "raised the land"
        );
    }

    /// Depth below the plane at distance `d` either side of the point `c` across direction `n`.
    fn depth_at(src: f32, f: &Field, c: [f32; 2], n: [f32; 2], d: f32) -> f32 {
        let a = src - f.sample_world(c[0] + n[0] * d, c[1] + n[1] * d);
        let b = src - f.sample_world(c[0] - n[0] * d, c[1] - n[1] * d);
        0.5 * (a + b)
    }

    /// A trough along a straight path at 45° and along a curve is U-shaped (a quarter of the
    /// width out from the centre it is still three quarters as deep, where a V would be half),
    /// only lowers the land, steps smoothly, and is not locked to the grid axes.
    #[test]
    fn a_trough_along_a_path_is_u_shaped() {
        let src = plane(1000.0);
        let set = [("overdeepening", ParamValue::Float(0.0))];
        let diag = cook(&src, vec![vec![[800.0, 800.0], [5200.0, 5200.0]]], &set);
        let f = diag[0].field().unwrap();
        only_lowers(&src, f);
        let n = [
            -std::f32::consts::FRAC_1_SQRT_2,
            std::f32::consts::FRAC_1_SQRT_2,
        ];
        let mid = depth_at(1000.0, f, [3000.0, 3000.0], n, 0.0);
        let quarter = depth_at(1000.0, f, [3000.0, 3000.0], n, 300.0);
        assert!((mid - 300.0).abs() < 8.0, "floor {mid} m deep");
        assert!(quarter / mid > 0.68, "V not U: {quarter} / {mid}");
        assert!(depth_at(1000.0, f, [3000.0, 3000.0], n, 1900.0).abs() < 1e-3);
        let cell = SIZE / N as f32;
        assert!(max_step(f) < cell * 1.2, "a {} m step", max_step(f));
        let lock = axis_lock(f, 40.0);
        assert!(lock <= 1.15, "axis-lock {lock}");
        // A bend: an arc of radius 2000 m about (1000, 1000).
        let arc: Vec<[f32; 2]> = (0..=8)
            .map(|k| {
                let a = (k as f32 * 11.25).to_radians();
                [
                    1000.0 + 2000.0 * a.cos() + 1000.0,
                    1000.0 + 2000.0 * a.sin(),
                ]
            })
            .collect();
        let bent = cook(&src, vec![arc], &set);
        let g = bent[0].field().unwrap();
        only_lowers(&src, g);
        let a = 45f32.to_radians();
        let c = [2000.0 + 2000.0 * a.cos(), 1000.0 + 2000.0 * a.sin()];
        let mid = depth_at(1000.0, g, c, [a.cos(), a.sin()], 0.0);
        let quarter = depth_at(1000.0, g, c, [a.cos(), a.sin()], 300.0);
        assert!(mid > 280.0 && quarter / mid > 0.68, "{quarter} / {mid}");
        assert!(max_step(g) < cell * 1.2);
        let mask = bent[1].field().unwrap();
        assert!(mask.data.iter().all(|v| (0.0..=1.0).contains(v)));
        assert!(mask.sample_world(c[0], c[1]) > 0.9);
    }

    /// Overdeepening digs basins: the floor along the trough is deeper in places, and another
    /// seed puts them elsewhere.
    #[test]
    fn overdeepening_leaves_basins_along_the_floor() {
        let src = plane(1000.0);
        let line = vec![vec![[300.0, 3000.0], [5700.0, 3000.0]]];
        let set = |seed: i32| {
            [
                ("overdeepening", ParamValue::Float(1.0)),
                ("seed", ParamValue::Int(seed)),
            ]
        };
        let floor = |v: &[Value]| -> Vec<f32> {
            (0..40)
                .map(|k| {
                    v[0].field()
                        .unwrap()
                        .sample_world(1000.0 + k as f32 * 100.0, 3000.0)
                })
                .collect()
        };
        let a = floor(&cook(&src, line.clone(), &set(1)));
        let (lo, hi) = a
            .iter()
            .fold((f32::MAX, f32::MIN), |(l, h), &z| (l.min(z), h.max(z)));
        assert!(hi - lo > 40.0, "a flat floor: {lo}..{hi}");
        assert!(hi <= 1000.0 - 300.0 + 1.0, "never shallower than the depth");
        assert_ne!(a, floor(&cook(&src, line, &set(2))));
    }

    /// With no paths, valleys above the threshold are carved and the land below it is left
    /// exactly as it was; tributaries hang above the trunk.
    #[test]
    fn with_no_paths_the_high_valleys_are_carved() {
        let ext = Extent::square(SIZE);
        // A tilted valley system: high in the north (y large), a trunk down the middle and
        // side valleys from east and west.
        let src = Field::from_fn(N, N, ext, |x, y| {
            let p = ext.world_at(x, y, N, N);
            let (dx, yy) = ((p[0] - 3000.0).abs(), p[1]);
            let trunk = 0.25 * dx;
            let side = 160.0 * (yy / 700.0).sin().abs();
            400.0 + 0.35 * yy + trunk + side
        });
        let out = cook(
            &src,
            vec![],
            &[
                ("threshold", ParamValue::Float(1000.0)),
                ("width", ParamValue::Float(800.0)),
            ],
        );
        let f = out[0].field().unwrap();
        only_lowers(&src, f);
        // High up the trunk is cut; far below the threshold nothing changes.
        let cut_hi = src.sample_world(3000.0, 2800.0) - f.sample_world(3000.0, 2800.0);
        assert!(cut_hi > 100.0, "high trunk cut by {cut_hi}");
        let low: Vec<usize> = (0..src.data.len())
            .filter(|&i| src.data[i] < 1000.0 - 300.0 - 50.0)
            .collect();
        assert!(!low.is_empty());
        assert!(
            low.iter()
                .all(|&i| f.data[i].to_bits() == src.data[i].to_bits())
        );
        let cell = SIZE / N as f32;
        let steepest = (0..N - 1)
            .flat_map(|y| (0..N - 1).map(move |x| (x, y)))
            .map(|(x, y)| {
                let d = |g: &Field| {
                    (g.get(x + 1, y) - g.get(x, y))
                        .abs()
                        .max((g.get(x, y + 1) - g.get(x, y)).abs())
                };
                d(f) - d(&src)
            })
            .fold(0.0f32, f32::max);
        assert!(
            steepest < cell * 80f32.to_radians().tan() * 0.5,
            "a wall {steepest} m"
        );
    }
}

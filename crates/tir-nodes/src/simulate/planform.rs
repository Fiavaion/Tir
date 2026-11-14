//! Geometry shared by the channel-form nodes (Meanders, Braided River, Delta, Tidal Creeks):
//! the main stems of the rivers Rivers will draw, smooth lines in world metres along them, and
//! the distance from every cell to such a line, for carving channels and floodplains.
//!
//! Lines are kept in world metres, not cells, so a channel's shape is the same at every
//! resolution; only finding the rivers works on the grid.

use crate::noise::Fractal;
use crate::simulate::flow::ROUTING_DEFAULT_SEED;
use crate::simulate::rivers::{Guide, route_courses, stream_seeds};
use rayon::prelude::*;
use tir_core::Field;

/// A point in world metres.
pub type P2 = [f32; 2];

/// World position of cell `i`'s centre.
pub fn cell_world(f: &Field, i: usize) -> P2 {
    let w = f.w as usize;
    f.extent.world_at((i % w) as u32, (i / w) as u32, f.w, f.h)
}

/// Continuous cell coordinates of a world point (cell centres at whole numbers).
pub fn to_cell(f: &Field, p: P2) -> P2 {
    let mx = f.extent.size_m[0] / f.w as f32;
    let my = f.extent.size_m[1] / f.h as f32;
    [
        (p[0] - f.extent.origin_m[0]) / mx - 0.5,
        (p[1] - f.extent.origin_m[1]) / my - 0.5,
    ]
}

/// The cell holding world point `p`, if it is on the map.
pub fn cell_at(f: &Field, p: P2) -> Option<usize> {
    let c = to_cell(f, p);
    let (x, y) = (c[0].round(), c[1].round());
    (x >= 0.0 && y >= 0.0 && x < f.w as f32 && y < f.h as f32)
        .then(|| y as usize * f.w as usize + x as usize)
}

/// Fractal noise in about -1..1 at world point `p`, features about `scale_m` across. The seed
/// mixes the node's seed with `salt`, so one node draws several unrelated patterns.
pub fn fbm(seed: u32, salt: u32, p: P2, scale_m: f32) -> f32 {
    Fractal {
        octaves: 3,
        lacunarity: 2.0,
        gain: 0.5,
        seed: tir_core::hash::hash_u32(seed ^ salt.wrapping_mul(0x9e37_79b9)),
    }
    .fbm(p[0] / scale_m.max(1e-3), p[1] / scale_m.max(1e-3))
}

/// A river's main stem: its line (world metres, cell by cell), upstream first, and the area
/// draining through each point (m²).
pub type Stem = (Vec<P2>, Vec<f32>);

/// The channel nodes plan their channels (find the rivers, the shore, where creeks grow) on a
/// grid this many cells across the map's longer side, whatever size the map is cooked at, so a
/// preview and a full build plan the same channels; only drawing them uses the cooked grid.
pub const PLAN_CELLS: u32 = 1024;

/// Size of the planning grid for a map of `w` × `h` cells (the same aspect).
fn plan_size(w: u32, h: u32) -> (u32, u32) {
    let s = PLAN_CELLS as f32 / w.max(h) as f32;
    (
        ((w as f32 * s).round() as u32).max(1),
        ((h as f32 * s).round() as u32).max(1),
    )
}

/// `f` on the planning grid ([`PLAN_CELLS`] across, the same extent): itself when it is that
/// size already.
pub fn plan_grid(f: &Field) -> std::borrow::Cow<'_, Field> {
    let (w, h) = plan_size(f.w, f.h);
    if (w, h) == (f.w, f.h) {
        std::borrow::Cow::Borrowed(f)
    } else {
        std::borrow::Cow::Owned(f.resampled(w, h))
    }
}

/// Cell size of the planning grid (metres) for a map like `f`.
pub fn plan_cell_m(f: &Field) -> f32 {
    f.extent.cell_m(plan_size(f.w, f.h).0)
}

/// A draw in 0..1 belonging to a feature (`key`: a channel's number, a branch's place in a
/// tree that grows from a point in the world), not to a cell or a thread: it stays put when
/// the feature's place moves a little.
pub fn draw(seed: u32, salt: u32, key: u32) -> f32 {
    tir_core::hash::hash2(
        key as i32,
        salt as i32,
        seed ^ salt.wrapping_mul(0x85eb_ca6b),
    )
}

/// The main stems of the rivers on `src`, as Rivers routes them (at its default seed, with the
/// guide if one is given): for every river reaching the border or a sink with at least `a0` m²
/// draining through it, the cells from where it starts (the upstream branch that drains most at
/// every confluence) down to its mouth. Biggest river first. Also the ground with its hollows
/// filled to their spill (a lake's surface), the level a valley floor's profile is read from.
/// Both come from the planning grid ([`plan_grid`]; sample the ground in world coordinates), so
/// the stems are the same at every map size.
pub fn trunks(src: &Field, a0: f32, guide: Option<&Guide>) -> (Vec<Stem>, Field) {
    let (w, h) = plan_size(src.w, src.h);
    if (w, h) != (src.w, src.h) {
        let small = src.resampled(w, h);
        let mask = guide.map(|g| g.mask.resampled(w, h));
        let g = guide.zip(mask.as_ref()).map(|(g, m)| Guide {
            mask: m,
            width: g.width,
            strength: g.strength,
        });
        return trunks(&small, a0, g.as_ref());
    }
    let (drainage, _) = stream_seeds(ROUTING_DEFAULT_SEED);
    let c = route_courses(src, a0, drainage, guide);
    let n = c.rcv.len();
    // For every cell, its river donor draining most (ties to the lower index).
    let mut best = vec![u32::MAX; n];
    for i in 0..n {
        let r = c.rcv[i] as usize;
        if r == i || !c.inside[i] {
            continue;
        }
        let b = best[r];
        if b == u32::MAX || c.area[i] > c.area[b as usize] {
            best[r] = i as u32;
        }
    }
    let mut mouths: Vec<usize> = (0..n)
        .filter(|&i| c.inside[i] && c.rcv[i] as usize == i)
        .collect();
    mouths.sort_by(|&a, &b| c.area[b].total_cmp(&c.area[a]).then(a.cmp(&b)));
    let stems = mouths
        .into_iter()
        .map(|m| {
            let mut chain = vec![m];
            let mut i = m;
            while best[i] != u32::MAX {
                i = best[i] as usize;
                chain.push(i);
            }
            chain.reverse();
            let area = chain.iter().map(|&i| c.area[i]).collect();
            (chain.iter().map(|&i| cell_world(src, i)).collect(), area)
        })
        .collect();
    (stems, c.filled)
}

/// Length of a line (metres).
pub fn length(pts: &[P2]) -> f32 {
    pts.windows(2).map(|s| dist(s[0], s[1])).sum()
}

pub fn dist(a: P2, b: P2) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// The line through `pts` with points every `step` metres along it (the ends kept). Each new
/// point also carries the position along the old line it came from, as an index plus a fraction.
pub fn resample(pts: &[P2], step: f32) -> (Vec<P2>, Vec<f32>) {
    if pts.len() < 2 {
        return (pts.to_vec(), (0..pts.len()).map(|i| i as f32).collect());
    }
    let step = step.max(1e-3);
    let (mut out, mut src) = (vec![pts[0]], vec![0.0]);
    let mut carry = 0.0f32;
    for (k, s) in pts.windows(2).enumerate() {
        let len = dist(s[0], s[1]);
        let mut at = step - carry;
        while at <= len {
            let t = at / len.max(1e-6);
            out.push([
                s[0][0] + (s[1][0] - s[0][0]) * t,
                s[0][1] + (s[1][1] - s[0][1]) * t,
            ]);
            src.push(k as f32 + t);
            at += step;
        }
        carry = len - (at - step);
    }
    if carry > 1e-3 {
        out.push(*pts.last().unwrap());
        src.push((pts.len() - 1) as f32);
    }
    (out, src)
}

/// Gaussian smoothing of an evenly spaced line, `sigma[k]` points wide at point `k`; the window
/// shrinks towards the ends, so they stay where they are.
pub fn smooth(pts: &[P2], sigma: &[f32]) -> Vec<P2> {
    let n = pts.len();
    (0..n)
        .into_par_iter()
        .map(|i| {
            let s = sigma[i].max(1e-3);
            let k = ((2.5 * s).ceil() as usize).min(i).min(n - 1 - i);
            let (mut x, mut y, mut wsum) = (0.0f64, 0.0f64, 0.0f64);
            for (j, q) in pts.iter().enumerate().take(i + k + 1).skip(i - k) {
                let d = j as f32 - i as f32;
                let wt = (-(d * d) / (2.0 * s * s)).exp() as f64;
                x += q[0] as f64 * wt;
                y += q[1] as f64 * wt;
                wsum += wt;
            }
            [(x / wsum) as f32, (y / wsum) as f32]
        })
        .collect()
}

/// Running lowest value from the first: a profile that never rises downstream.
pub fn running_min(v: &mut [f32]) {
    for k in 1..v.len() {
        v[k] = v[k].min(v[k - 1]);
    }
}

/// Unit direction of the line at each point (central differences).
pub fn tangents(pts: &[P2]) -> Vec<P2> {
    let n = pts.len();
    (0..n)
        .map(|i| {
            let (a, b) = (pts[i.saturating_sub(1)], pts[(i + 1).min(n - 1)]);
            let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
            let l = dx.hypot(dy).max(1e-6);
            [dx / l, dy / l]
        })
        .collect()
}

/// Distance along the line to each point (metres).
pub fn arc(pts: &[P2]) -> Vec<f32> {
    let mut s = vec![0.0f32; pts.len()];
    for k in 1..pts.len() {
        s[k] = s[k - 1] + dist(pts[k - 1], pts[k]);
    }
    s
}

/// Linear interpolation of per-point values at a fractional point index.
pub fn at_index(v: &[f32], t: f32) -> f32 {
    let n = v.len();
    if n == 0 {
        return 0.0;
    }
    let t = t.clamp(0.0, (n - 1) as f32);
    let k = (t.floor() as usize).min(n - 1);
    let k1 = (k + 1).min(n - 1);
    let f = t - k as f32;
    v[k] * (1.0 - f) + v[k1] * f
}

/// Fractional point index at distance `s` along a line whose points lie at distances `arc`.
pub fn index_at(arc: &[f32], s: f32) -> f32 {
    let n = arc.len();
    if n < 2 {
        return 0.0;
    }
    let k = arc.partition_point(|&a| a <= s).clamp(1, n - 1);
    let (a, b) = (arc[k - 1], arc[k]);
    (k - 1) as f32 + ((s - a) / (b - a).max(1e-6)).clamp(0.0, 1.0)
}

/// For every cell within `reach` metres of a line: the distance to it (metres; infinite beyond
/// the reach), where along it the nearest point lies (a fractional point index), and which side
/// of it the cell is on (+1 left of the line's direction, -1 right). Ties go to the earlier
/// segment, so the answer never depends on threads.
pub struct Near {
    pub d: Vec<f32>,
    pub t: Vec<f32>,
    pub side: Vec<f32>,
}

pub fn nearest(f: &Field, pts: &[P2], reach: f32) -> Near {
    nearest_many(f, &[pts], reach, |_| reach).0
}

/// [`nearest`] for several lines at once, each with its own reach (`reach_of(line)`, at most
/// `reach`); also returns which line each cell is nearest to.
pub fn nearest_many(
    f: &Field,
    lines: &[&[P2]],
    reach: f32,
    reach_of: impl Fn(usize) -> f32 + Sync,
) -> (Near, Vec<u32>) {
    let (w, h) = (f.w as usize, f.h as usize);
    let n = w * h;
    let mx = f.extent.size_m[0] / f.w as f32;
    let my = f.extent.size_m[1] / f.h as f32;
    // Segments as (line, point index), bucketed by the rows their reach covers.
    let mut rows: Vec<Vec<(u32, u32)>> = vec![Vec::new(); h];
    for (l, pts) in lines.iter().enumerate() {
        let r = reach_of(l).min(reach);
        let ry = r / my;
        for k in 0..pts.len().saturating_sub(1).max(usize::from(pts.len() == 1)) {
            let a = to_cell(f, pts[k]);
            let b = to_cell(f, pts[(k + 1).min(pts.len() - 1)]);
            let y0 = (a[1].min(b[1]) - ry).floor().max(0.0) as usize;
            let y1 = (a[1].max(b[1]) + ry).ceil().min(h as f32 - 1.0);
            if y1 < 0.0 {
                continue;
            }
            for row in rows.iter_mut().take(y1 as usize + 1).skip(y0) {
                row.push((l as u32, k as u32));
            }
        }
    }
    // Per row: distance, position along, side and which line.
    type Row = (Vec<f32>, Vec<f32>, Vec<f32>, Vec<u32>);
    let per_row: Vec<Row> = rows
        .par_iter()
        .enumerate()
        .map(|(y, segs)| {
            let mut d = vec![f32::INFINITY; w];
            let mut t = vec![0.0f32; w];
            let mut side = vec![0.0f32; w];
            let mut which = vec![u32::MAX; w];
            for &(l, k) in segs {
                let pts = lines[l as usize];
                let r = reach_of(l as usize).min(reach);
                let k = k as usize;
                let a = pts[k];
                let b = pts[(k + 1).min(pts.len() - 1)];
                let ca = to_cell(f, a);
                let cb = to_cell(f, b);
                let rx = r / mx;
                let x0 = (ca[0].min(cb[0]) - rx).floor().max(0.0) as usize;
                let x1 = (ca[0].max(cb[0]) + rx).ceil();
                if x1 < 0.0 {
                    continue;
                }
                let x1 = (x1 as usize).min(w - 1);
                let (ux, uy) = (b[0] - a[0], b[1] - a[1]);
                let len2 = ux * ux + uy * uy;
                for x in x0..=x1 {
                    let p = f.extent.world_at(x as u32, y as u32, f.w, f.h);
                    let s = if len2 > 0.0 {
                        (((p[0] - a[0]) * ux + (p[1] - a[1]) * uy) / len2).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let q = [a[0] + ux * s, a[1] + uy * s];
                    let dd = dist(p, q);
                    if dd <= r && dd < d[x] {
                        d[x] = dd;
                        t[x] = k as f32 + s;
                        let cross = ux * (p[1] - a[1]) - uy * (p[0] - a[0]);
                        side[x] = if cross >= 0.0 { 1.0 } else { -1.0 };
                        which[x] = l;
                    }
                }
            }
            (d, t, side, which)
        })
        .collect();
    let mut near = Near {
        d: Vec::with_capacity(n),
        t: Vec::with_capacity(n),
        side: Vec::with_capacity(n),
    };
    let mut which = Vec::with_capacity(n);
    for (d, t, s, wh) in per_row {
        near.d.extend(d);
        near.t.extend(t);
        near.side.extend(s);
        which.extend(wh);
    }
    (near, which)
}

/// Bessel function J0 (an integral over half a turn): the share of its own length a
/// sine-generated meander advances down its valley.
pub fn bessel_j0(x: f32) -> f32 {
    const N: usize = 96;
    let mut s = 0.0f32;
    for k in 0..N {
        let t = (k as f32 + 0.5) / N as f32 * std::f32::consts::PI;
        s += (x * t.sin()).cos();
    }
    s / N as f32
}

/// The largest angle (radians) a sine-generated meander turns from its valley's direction for a
/// sinuosity (channel length over valley length): sinuosity = 1 / J0(angle) (Langbein and
/// Leopold, "River meanders: theory of minimum variance", USGS Prof. Paper 422-H, 1966).
pub fn meander_angle(sinuosity: f32) -> f32 {
    let target = 1.0 / sinuosity.max(1.0);
    let (mut lo, mut hi) = (0.0f32, 2.3f32);
    for _ in 0..40 {
        let mid = 0.5 * (lo + hi);
        if bessel_j0(mid) > target {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    0.5 * (lo + hi)
}

/// Measures for the "same landscape at every map size" tests of the channel nodes: a node cooked
/// over one extent at two sizes, both reduced to the coarser grid, must agree.
#[cfg(test)]
pub mod agree {
    use super::*;

    /// A mask (`on(cell)`) on `f` reduced to a `w` × `h` grid over the same extent: a coarse cell
    /// is on when any fine cell inside it is.
    pub fn reduce(f: &Field, w: u32, h: u32, on: impl Fn(usize) -> bool) -> Vec<bool> {
        let (fx, fy) = (f.w / w, f.h / h);
        assert!(fx >= 1 && fy >= 1 && fx * w == f.w && fy * h == f.h);
        let mut out = vec![false; (w * h) as usize];
        for c in 0..f.data.len() {
            if on(c) {
                let (x, y) = (c as u32 % f.w / fx, c as u32 / f.w / fy);
                out[(y * w + x) as usize] = true;
            }
        }
        out
    }

    /// Agreement of two masks on one `w`-wide grid allowing `tol` cells of slack: the share of
    /// both masks' cells lying within `tol` cells (chessboard) of the other mask. 1 when they
    /// match, 0 when they never come near each other.
    pub fn overlap(a: &[bool], b: &[bool], w: usize, tol: usize) -> f32 {
        let h = a.len() / w;
        let near = |m: &[bool], c: usize| {
            let (x, y) = (c % w, c / w);
            (y.saturating_sub(tol)..=(y + tol).min(h - 1))
                .any(|yy| (x.saturating_sub(tol)..=(x + tol).min(w - 1)).any(|xx| m[yy * w + xx]))
        };
        let (mut hit, mut all) = (0usize, 0usize);
        for c in 0..a.len() {
            if a[c] {
                all += 1;
                hit += usize::from(near(b, c));
            }
            if b[c] {
                all += 1;
                hit += usize::from(near(a, c));
            }
        }
        if all == 0 {
            1.0
        } else {
            hit as f32 / all as f32
        }
    }

    /// Share of the points along lines `a` (resampled every half `tol_m`) that lie within
    /// `tol_m` metres of some line in `b`, and the other way round: the smaller of the two.
    pub fn lines_within(a: &[Vec<P2>], b: &[Vec<P2>], tol_m: f32) -> f32 {
        let one_way = |a: &[Vec<P2>], b: &[Vec<P2>]| {
            let pts = |ls: &[Vec<P2>]| -> Vec<P2> {
                ls.iter().flat_map(|l| resample(l, 0.5 * tol_m).0).collect()
            };
            let (pa, pb) = (pts(a), pts(b));
            if pa.is_empty() || pb.is_empty() {
                return if pa.len() == pb.len() { 1.0 } else { 0.0 };
            }
            let key = |q: P2| ((q[0] / tol_m).floor() as i64, (q[1] / tol_m).floor() as i64);
            let mut grid: std::collections::HashMap<(i64, i64), Vec<P2>> = Default::default();
            for &q in &pb {
                grid.entry(key(q)).or_default().push(q);
            }
            let ok = pa
                .iter()
                .filter(|&&q| {
                    let (kx, ky) = key(q);
                    (-1..=1).any(|dy| {
                        (-1..=1).any(|dx| {
                            grid.get(&(kx + dx, ky + dy))
                                .is_some_and(|v| v.iter().any(|&r| dist(q, r) <= tol_m))
                        })
                    })
                })
                .count();
            ok as f32 / pa.len() as f32
        };
        one_way(a, b).min(one_way(b, a))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::Extent;

    #[test]
    fn the_meander_angle_gives_the_sinuosity_asked() {
        // A sine-generated curve with that angle, integrated over many wavelengths.
        for s in [1.2f32, 1.6, 2.2, 3.0] {
            let om = meander_angle(s);
            let (mut x, mut len) = (0.0f32, 0.0f32);
            let n = 20000;
            for k in 0..n {
                let phi = (k as f32 + 0.5) / n as f32 * 10.0 * std::f32::consts::TAU;
                let th = om * phi.sin();
                x += th.cos();
                len += 1.0;
            }
            assert!(((len / x) - s).abs() < 0.02 * s, "{s}: {}", len / x);
        }
        assert!(meander_angle(1.0) < 0.01);
    }

    #[test]
    fn nearest_measures_distance_side_and_position_along_a_line() {
        let f = Field::new(50, 50, Extent::square(500.0));
        // A line along y = 255 m from x = 50 m to x = 450 m, east-going.
        let line = [[50.0, 255.0], [250.0, 255.0], [450.0, 255.0]];
        let near = nearest(&f, &line, 60.0);
        let at = |x: u32, y: u32| (y * 50 + x) as usize;
        // Cell (25, 30): centre (255, 305), 50 m to the south-going side (+y is left of east
        // in these axes: cross = ux * dy > 0).
        let c = at(25, 30);
        assert!((near.d[c] - 50.0).abs() < 1e-3);
        assert_eq!(near.side[c], 1.0);
        assert!((near.t[c] - 1.025).abs() < 1e-3);
        assert_eq!(near.side[at(25, 20)], -1.0);
        assert!(near.d[at(25, 45)].is_infinite());
        let (rs, src) = resample(&line, 30.0);
        assert!((length(&rs) - 400.0).abs() < 1e-3);
        assert!((src[1] - 0.15).abs() < 1e-4);
        let a = arc(&rs);
        assert!((at_index(&a, index_at(&a, 123.0)) - 123.0).abs() < 1e-3);
    }
}

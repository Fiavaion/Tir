// Shared header of the Thermal Erode kernels over hard rock with loose debris. Mirrors
// tir_nodes::simulate::thermal (shares, edge_coef, thermal_step_loose, collapse). `talus` is the
// repose drop of loose debris. With `per_cell` the bedrock rests at its own drop per cell: the
// rock buffer holds it after the w × h hardness values, the share buffer holds the bedrock's
// shares and then those drops after the debris' shares, and the give buffer the bedrock's
// mobility after the share of the debris outflow the loose layer fills.
struct P { w: u32, h: u32, talus: f32, rate: f32, cliff: f32, per_cell: u32, _p1: u32, _p2: u32 }
@group(0) @binding(0) var<uniform> p: P;
@group(0) @binding(1) var<storage, read> hin: array<f32>;

const WK = array<f32, 8>(0.2, 0.2, 0.2, 0.2, 0.05, 0.05, 0.05, 0.05);

fn at(x: i32, y: i32) -> f32 {
    let xx = clamp(x, 0, i32(p.w) - 1);
    let yy = clamp(y, 0, i32(p.h) - 1);
    return hin[u32(yy * i32(p.w) + xx)];
}

fn dn(x: i32, y: i32, c: f32) -> f32 {
    return min(at(x, y), c);
}

// Share of the downhill slope above the repose drop `t` (see thermal.wgsl).
fn excess_share(x: i32, y: i32, t: f32) -> f32 {
    let c = at(x, y);
    let gx = (3.0 * (dn(x + 1, y - 1, c) - dn(x - 1, y - 1, c))
        + 10.0 * (dn(x + 1, y, c) - dn(x - 1, y, c))
        + 3.0 * (dn(x + 1, y + 1, c) - dn(x - 1, y + 1, c))) / 32.0;
    let gy = (3.0 * (dn(x - 1, y + 1, c) - dn(x - 1, y - 1, c))
        + 10.0 * (dn(x, y + 1, c) - dn(x, y - 1, c))
        + 3.0 * (dn(x + 1, y + 1, c) - dn(x + 1, y - 1, c))) / 32.0;
    let g = 2.0 * sqrt(gx * gx + gy * gy);
    if (g > t) { return 1.0 - t / g; }
    return 0.0;
}

fn edge_dist(k: i32) -> f32 {
    if (D8_DX[k] != 0 && D8_DY[k] != 0) { return 1.41421354; }
    return 1.0;
}

// One edge's share of its drop that moves, `t` the repose drop of its upper end; symmetric in
// its two ends.
fn edge_coef(si: f32, sj: f32, dh: f32, k: i32, t: f32) -> f32 {
    let limit = t * edge_dist(k);
    let a = abs(dh);
    var own = 0.0;
    if (a > limit) { own = 1.0 - limit / a; }
    return max(0.5 * (si + sj), own);
}

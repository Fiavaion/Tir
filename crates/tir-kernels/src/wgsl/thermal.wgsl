// One isotropic thermal step, gather formulation. Mirrors tir_nodes::simulate::thermal::thermal_step:
// the excess share of each cell from its downhill Scharr gradient, one flux per 9-point
// Laplacian edge. With `per_cell` the hardness buffer carries each cell's repose drop after its
// w × h hardness values (an edge is judged by its upper end's), else every cell rests at `talus`.
struct P { w: u32, h: u32, talus: f32, rate: f32, has_hardness: u32, per_cell: u32, _p1: u32, _p2: u32 }
@group(0) @binding(0) var<uniform> p: P;
@group(0) @binding(1) var<storage, read> hin: array<f32>;
@group(0) @binding(2) var<storage, read> hardness: array<f32>;
@group(0) @binding(3) var<storage, read_write> hout: array<f32>;

const WK = array<f32, 8>(0.2, 0.2, 0.2, 0.2, 0.05, 0.05, 0.05, 0.05);

fn at(x: i32, y: i32) -> f32 {
    let xx = clamp(x, 0, i32(p.w) - 1);
    let yy = clamp(y, 0, i32(p.h) - 1);
    return hin[u32(yy * i32(p.w) + xx)];
}

fn talus_at(x: i32, y: i32) -> f32 {
    if (p.per_cell == 0u) { return p.talus; }
    let xx = clamp(x, 0, i32(p.w) - 1);
    let yy = clamp(y, 0, i32(p.h) - 1);
    return hardness[p.w * p.h + u32(yy * i32(p.w) + xx)];
}

// Neighbour height capped at the centre's: only ground below the cell counts towards its slope.
fn dn(x: i32, y: i32, c: f32) -> f32 {
    return min(at(x, y), c);
}

// Share of the downhill slope above the angle of repose: 1 − talus/|∇h|, 0 below it. |∇h| is
// twice Scharr's gradient over neighbours capped at the cell's height (the full gradient on a
// plane), so a hard cliff above a soft foot does not make the foot shed material.
fn excess_share(x: i32, y: i32) -> f32 {
    let c = at(x, y);
    let gx = (3.0 * (dn(x + 1, y - 1, c) - dn(x - 1, y - 1, c))
        + 10.0 * (dn(x + 1, y, c) - dn(x - 1, y, c))
        + 3.0 * (dn(x + 1, y + 1, c) - dn(x - 1, y + 1, c))) / 32.0;
    let gy = (3.0 * (dn(x - 1, y + 1, c) - dn(x - 1, y - 1, c))
        + 10.0 * (dn(x, y + 1, c) - dn(x, y - 1, c))
        + 3.0 * (dn(x + 1, y + 1, c) - dn(x + 1, y - 1, c))) / 32.0;
    let g = 2.0 * sqrt(gx * gx + gy * gy);
    let t = talus_at(x, y);
    if (g > t) { return 1.0 - t / g; }
    return 0.0;
}

// Share of one edge's drop above the repose drop `limit`, 0 below it.
fn edge_share(dh: f32, limit: f32) -> f32 {
    let a = abs(dh);
    if (a > limit) { return 1.0 - limit / a; }
    return 0.0;
}

fn soft(i: u32) -> f32 {
    if (p.has_hardness != 0u) { return 1.0 - hardness[i]; }
    return 1.0;
}

@compute @workgroup_size(16, 16, 1)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= p.w || id.y >= p.h) { return; }
    let x = i32(id.x);
    let y = i32(id.y);
    let w = i32(p.w);
    let h = i32(p.h);
    let i = id.y * p.w + id.x;
    let c = hin[i];
    let si = excess_share(x, y);
    var flux = 0.0;
    for (var k = 0; k < 8; k++) {
        let nx = x + D8_DX[k];
        let ny = y + D8_DY[k];
        if (nx < 0 || ny < 0 || nx >= w || ny >= h) { continue; }
        let j = u32(ny * w + nx);
        let dh = hin[j] - c;
        var give = soft(i);
        var t = talus_at(x, y);
        if (dh > 0.0) {
            give = soft(j);
            t = talus_at(nx, ny);
        }
        var dist = 1.0;
        if (D8_DX[k] != 0 && D8_DY[k] != 0) { dist = 1.41421354; }
        let s = max(0.5 * (si + excess_share(nx, ny)), edge_share(dh, t * dist));
        flux += WK[k] * s * give * dh;
    }
    hout[i] = c + p.rate * flux;
}

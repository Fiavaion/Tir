// One thermal step, gather formulation. Mirrors tir_nodes::simulate::thermal::thermal_step.
struct P { w: u32, h: u32, talus: f32, rate: f32, has_hardness: u32, _p0: u32, _p1: u32, _p2: u32 }
@group(0) @binding(0) var<uniform> p: P;
@group(0) @binding(1) var<storage, read> hin: array<f32>;
@group(0) @binding(2) var<storage, read> hardness: array<f32>;
@group(0) @binding(3) var<storage, read_write> hout: array<f32>;

const DX = array<i32, 8>(1, -1, 0, 0, 1, -1, 1, -1);
const DY = array<i32, 8>(0, 0, 1, -1, 1, 1, -1, -1);
const OPPOSITE = array<i32, 8>(1, 0, 3, 2, 7, 6, 5, 4);
const DIST = array<f32, 8>(1.0, 1.0, 1.0, 1.0, 1.41421354, 1.41421354, 1.41421354, 1.41421354);

fn send(x: i32, y: i32, dir: i32) -> vec2<f32> {
    // Returns (amount sent in direction `dir`, total lost). dir < 0 → only total.
    let w = i32(p.w);
    let h = i32(p.h);
    let c = hin[u32(y * w + x)];
    var excess = array<f32, 8>(0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
    var total = 0.0;
    var maxd = 0.0;
    for (var i = 0; i < 8; i++) {
        let nx = x + DX[i];
        let ny = y + DY[i];
        if (nx < 0 || ny < 0 || nx >= w || ny >= h) { continue; }
        let d = c - hin[u32(ny * w + nx)] - p.talus * DIST[i];
        if (d > 0.0) { excess[i] = d; total += d; maxd = max(maxd, d); }
    }
    if (total <= 0.0) { return vec2<f32>(0.0, 0.0); }
    var hard = 1.0;
    if (p.has_hardness != 0u) { hard = 1.0 - hardness[u32(y * w + x)]; }
    let amount = maxd * 0.5 * p.rate * hard;
    var part = 0.0;
    if (dir >= 0) { part = amount * excess[dir] / total; }
    return vec2<f32>(part, amount);
}

@compute @workgroup_size(16, 16, 1)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= p.w || id.y >= p.h) { return; }
    let x = i32(id.x);
    let y = i32(id.y);
    let w = i32(p.w);
    let h = i32(p.h);
    let lost = send(x, y, -1).y;
    var gained = 0.0;
    for (var i = 0; i < 8; i++) {
        let nx = x + DX[i];
        let ny = y + DY[i];
        if (nx < 0 || ny < 0 || nx >= w || ny >= h) { continue; }
        gained += send(nx, ny, OPPOSITE[i]).x;
    }
    hout[id.y * p.w + id.x] = hin[id.y * p.w + id.x] - lost + gained;
}

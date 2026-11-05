// Virtual-pipes hydraulic erosion (Mei et al. 2007), pass 1 of 4: pipe flux.
// Mirrors tir_nodes::simulate::hydraulic::PipeState::step. Metres and seconds.
// Flux order: L, R, T(y-1), B(y+1).
struct P {
    w: u32, h: u32, dt: f32, rain: f32,
    capacity: f32, erosion: f32, deposition: f32, evaporation: f32,
    min_tilt: f32, has_hardness: u32, cell: f32, pipe: f32,
    v_max: f32, dry: f32, max_conc: f32, _p1: u32,
}
@group(0) @binding(0) var<uniform> p: P;
@group(0) @binding(1) var<storage, read> terrain: array<f32>;
@group(0) @binding(2) var<storage, read> water: array<f32>;
@group(0) @binding(3) var<storage, read> flux_in: array<vec4<f32>>;
@group(0) @binding(4) var<storage, read_write> flux_out: array<vec4<f32>>;

fn inb(x: i32, y: i32) -> bool { return x >= 0 && y >= 0 && x < i32(p.w) && y < i32(p.h); }
fn at(x: i32, y: i32) -> u32 { return u32(y) * p.w + u32(x); }

@compute @workgroup_size(16, 16, 1)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= p.w || id.y >= p.h) { return; }
    let x = i32(id.x);
    let y = i32(id.y);
    let i = at(x, y);
    let d1 = water[i] + p.dt * p.rain;
    let hc = terrain[i] + d1;
    let old = flux_in[i];
    var f = vec4<f32>(0.0);
    let nx = array<i32, 4>(x - 1, x + 1, x, x);
    let ny = array<i32, 4>(y, y, y - 1, y + 1);
    var sum = 0.0;
    for (var k = 0; k < 4; k++) {
        if (inb(nx[k], ny[k])) {
            let j = at(nx[k], ny[k]);
            let hn = terrain[j] + (water[j] + p.dt * p.rain);
            f[k] = max(old[k] + p.pipe * (hc - hn), 0.0);
        }
        sum += f[k];
    }
    if (sum > 0.0) { f *= min(d1 * (p.cell * p.cell) / (sum * p.dt), 1.0); }
    flux_out[i] = f;
}

// Virtual-pipes hydraulic erosion (Mei et al. 2007), pass 2 of 4: water depth and velocity.
// Mirrors tir_nodes::simulate::hydraulic::PipeState::step. Metres and seconds.
// Flux order: L, R, T(y-1), B(y+1).
struct P {
    w: u32, h: u32, dt: f32, rain: f32,
    capacity: f32, erosion: f32, deposition: f32, evaporation: f32,
    min_tilt: f32, has_hardness: u32, cell: f32, pipe: f32,
    v_max: f32, dry: f32, max_conc: f32, _p1: u32,
}
@group(0) @binding(0) var<uniform> p: P;
@group(0) @binding(1) var<storage, read> water: array<f32>;
@group(0) @binding(2) var<storage, read> flux_in: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read_write> water_out: array<f32>;
@group(0) @binding(4) var<storage, read_write> vel: array<vec2<f32>>;

fn inb(x: i32, y: i32) -> bool { return x >= 0 && y >= 0 && x < i32(p.w) && y < i32(p.h); }
fn at(x: i32, y: i32) -> u32 { return u32(y) * p.w + u32(x); }

@compute @workgroup_size(16, 16, 1)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= p.w || id.y >= p.h) { return; }
    let x = i32(id.x);
    let y = i32(id.y);
    let i = at(x, y);
    let d1 = water[i] + p.dt * p.rain;
    let f = flux_in[i];
    let out = f.x + f.y + f.z + f.w;
    var in_l = 0.0; var in_r = 0.0; var in_t = 0.0; var in_b = 0.0;
    if (inb(x - 1, y)) { in_l = flux_in[at(x - 1, y)].y; }
    if (inb(x + 1, y)) { in_r = flux_in[at(x + 1, y)].x; }
    if (inb(x, y - 1)) { in_t = flux_in[at(x, y - 1)].w; }
    if (inb(x, y + 1)) { in_b = flux_in[at(x, y + 1)].z; }
    let dv = p.dt * (in_l + in_r + in_t + in_b - out);
    let d2 = max(d1 + dv / (p.cell * p.cell), 0.0);
    water_out[i] = d2;
    let davg = (d1 + d2) * 0.5;
    let wx = (in_l - f.x + f.y - in_r) * 0.5;
    let wy = (in_t - f.z + f.w - in_b) * 0.5;
    if (davg > p.dry) {
        vel[i] = vec2<f32>(wx / (p.cell * davg), wy / (p.cell * davg));
    } else {
        vel[i] = vec2<f32>(0.0);
    }
}

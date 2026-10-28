// Virtual-pipes hydraulic erosion (Mei et al. 2007), pass 4 of 4.
// Mirrors tir_nodes::simulate::hydraulic::PipeState::step. Flux order: L, R, T(y-1), B(y+1).
struct P {
    w: u32, h: u32, dt: f32, rain: f32,
    capacity: f32, erosion: f32, deposition: f32, evaporation: f32,
    min_tilt: f32, has_hardness: u32, _p1: u32, _p0: u32,
}
@group(0) @binding(0) var<uniform> p: P;
@group(0) @binding(1) var<storage, read> sediment: array<f32>;
@group(0) @binding(2) var<storage, read> vel: array<vec2<f32>>;
@group(0) @binding(3) var<storage, read_write> water_out: array<f32>;
@group(0) @binding(4) var<storage, read_write> sediment_out: array<f32>;
@group(0) @binding(5) var<storage, read_write> flow_acc: array<f32>;

fn inb(x: i32, y: i32) -> bool { return x >= 0 && y >= 0 && x < i32(p.w) && y < i32(p.h); }
fn at(x: i32, y: i32) -> u32 { return u32(y) * p.w + u32(x); }

@compute @workgroup_size(16, 16, 1)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= p.w || id.y >= p.h) { return; }
    let x = i32(id.x);
    let y = i32(id.y);
    let i = at(x, y);
    let v = vel[i];
    let w = i32(p.w);
    let h = i32(p.h);
    let sx = clamp(f32(x) - v.x * p.dt, 0.0, f32(w - 1));
    let sy = clamp(f32(y) - v.y * p.dt, 0.0, f32(h - 1));
    let x0 = i32(floor(sx));
    let y0 = i32(floor(sy));
    let tx = sx - f32(x0);
    let ty = sy - f32(y0);
    let x1 = min(x0 + 1, w - 1);
    let y1 = min(y0 + 1, h - 1);
    let a = sediment[at(x0, y0)] * (1.0 - tx) + sediment[at(x1, y0)] * tx;
    let bq = sediment[at(x0, y1)] * (1.0 - tx) + sediment[at(x1, y1)] * tx;
    sediment_out[i] = a * (1.0 - ty) + bq * ty;
    let d2 = water_out[i];
    flow_acc[i] += sqrt(v.x * v.x + v.y * v.y) * d2;
    water_out[i] = d2 * (1.0 - p.evaporation * p.dt);
}

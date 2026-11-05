// Virtual-pipes hydraulic erosion (Mei et al. 2007), pass 4 of 4: sediment transport in flux
// form (each pipe carries the share of its cell's sediment that it carries of the cell's
// water, so what leaves one cell arrives in the next), the flow and sediment sums, and
// evaporation. Mirrors tir_nodes::simulate::hydraulic::PipeState::step and out_shares.
// Flux order: L, R, T(y-1), B(y+1).
struct P {
    w: u32, h: u32, dt: f32, rain: f32,
    capacity: f32, erosion: f32, deposition: f32, evaporation: f32,
    min_tilt: f32, has_hardness: u32, cell: f32, pipe: f32,
    v_max: f32, dry: f32, max_conc: f32, _p1: u32,
}
@group(0) @binding(0) var<uniform> p: P;
@group(0) @binding(1) var<storage, read> sediment: array<f32>;
@group(0) @binding(2) var<storage, read> flux: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read> water_before: array<f32>;
@group(0) @binding(4) var<storage, read> vel: array<vec2<f32>>;
@group(0) @binding(5) var<storage, read_write> water_out: array<f32>;
@group(0) @binding(6) var<storage, read_write> sediment_out: array<f32>;
@group(0) @binding(7) var<storage, read_write> acc: array<vec2<f32>>;

fn inb(x: i32, y: i32) -> bool { return x >= 0 && y >= 0 && x < i32(p.w) && y < i32(p.h); }
fn at(x: i32, y: i32) -> u32 { return u32(y) * p.w + u32(x); }

// Share of cell j's water each of its pipes carries out this step.
fn shares(j: u32) -> vec4<f32> {
    let f = flux[j];
    let volume = (water_before[j] + p.dt * p.rain) * (p.cell * p.cell);
    let out = (f.x + f.y + f.z + f.w) * p.dt;
    let d = max(volume, out);
    if (d > 0.0) {
        return vec4<f32>(f.x * p.dt / d, f.y * p.dt / d, f.z * p.dt / d, f.w * p.dt / d);
    }
    return vec4<f32>(0.0);
}

@compute @workgroup_size(16, 16, 1)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= p.w || id.y >= p.h) { return; }
    let x = i32(id.x);
    let y = i32(id.y);
    let i = at(x, y);
    let sh = shares(i);
    var s = sediment[i] * (1.0 - (sh.x + sh.y + sh.z + sh.w));
    if (inb(x - 1, y)) { let j = at(x - 1, y); s += sediment[j] * shares(j).y; }
    if (inb(x + 1, y)) { let j = at(x + 1, y); s += sediment[j] * shares(j).x; }
    if (inb(x, y - 1)) { let j = at(x, y - 1); s += sediment[j] * shares(j).w; }
    if (inb(x, y + 1)) { let j = at(x, y + 1); s += sediment[j] * shares(j).z; }
    sediment_out[i] = s;
    let v = vel[i];
    let d2 = water_out[i];
    acc[i] += vec2<f32>(sqrt(v.x * v.x + v.y * v.y) * d2, s);
    water_out[i] = d2 * (1.0 - p.evaporation * p.dt);
}

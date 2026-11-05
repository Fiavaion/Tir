// Virtual-pipes hydraulic erosion (Mei et al. 2007), pass 3 of 4: erosion and deposition.
// Mirrors tir_nodes::simulate::hydraulic::PipeState::step. Metres and seconds.
struct P {
    w: u32, h: u32, dt: f32, rain: f32,
    capacity: f32, erosion: f32, deposition: f32, evaporation: f32,
    min_tilt: f32, has_hardness: u32, cell: f32, pipe: f32,
    v_max: f32, dry: f32, max_conc: f32, _p1: u32,
}
@group(0) @binding(0) var<uniform> p: P;
@group(0) @binding(1) var<storage, read> terrain: array<f32>;
@group(0) @binding(2) var<storage, read> sediment: array<f32>;
@group(0) @binding(3) var<storage, read> vel: array<vec2<f32>>;
@group(0) @binding(4) var<storage, read> hardness: array<f32>;
@group(0) @binding(5) var<storage, read_write> terrain_out: array<f32>;
@group(0) @binding(6) var<storage, read_write> sediment_out: array<f32>;
@group(0) @binding(7) var<storage, read> water: array<f32>;

fn inb(x: i32, y: i32) -> bool { return x >= 0 && y >= 0 && x < i32(p.w) && y < i32(p.h); }
fn at(x: i32, y: i32) -> u32 { return u32(y) * p.w + u32(x); }

@compute @workgroup_size(16, 16, 1)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= p.w || id.y >= p.h) { return; }
    let x = i32(id.x);
    let y = i32(id.y);
    let i = at(x, y);
    let b = terrain[i];
    var bl = b; var br = b; var bt = b; var bb = b;
    if (inb(x - 1, y)) { bl = terrain[at(x - 1, y)]; }
    if (inb(x + 1, y)) { br = terrain[at(x + 1, y)]; }
    if (inb(x, y - 1)) { bt = terrain[at(x, y - 1)]; }
    if (inb(x, y + 1)) { bb = terrain[at(x, y + 1)]; }
    let dx = (br - bl) / (2.0 * p.cell);
    let dy = (bb - bt) / (2.0 * p.cell);
    let sin_tilt = max(sqrt((dx * dx + dy * dy) / (1.0 + dx * dx + dy * dy)), p.min_tilt);
    let v = vel[i];
    let speed = sqrt(v.x * v.x + v.y * v.y);
    let cap = min(p.capacity * sin_tilt * min(speed, p.v_max), p.max_conc * water[i]);
    let s = sediment[i];
    var hard = 1.0;
    if (p.has_hardness != 0u) { hard = 1.0 - hardness[i]; }
    let lo = min(min(bl, br), min(bt, bb));
    let hi = max(max(bl, br), max(bt, bb));
    if (cap > s) {
        let e = min(p.dt * p.erosion * (cap - s) * hard, max(b - lo, 0.0) * 0.5);
        terrain_out[i] = b - e;
        sediment_out[i] = s + e;
    } else {
        let d = max(min(p.dt * p.deposition * (s - cap), max(hi - b, 0.0) * 0.5), 0.0);
        terrain_out[i] = b + d;
        sediment_out[i] = s - d;
    }
}

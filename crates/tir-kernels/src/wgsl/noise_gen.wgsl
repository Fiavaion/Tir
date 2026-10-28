// Generator kernel for Fractal Noise / Ridged / Billow / Cells. Mirrors tir_nodes::noise_nodes.
struct P {
    w: u32, h: u32, octaves: u32, seed: u32,
    ox: f32, oy: f32, sx: f32, sy: f32,
    scale: f32, height: f32, lacunarity: f32, gain: f32,
    mode: u32, jitter: f32, _p0: u32, _p1: u32,
}
@group(0) @binding(0) var<uniform> p: P;
@group(0) @binding(1) var<storage, read_write> out: array<f32>;

fn cells_f(x: f32, y: f32, seed: u32, jitter: f32) -> vec2<f32> {
    let ix = i32(floor(x));
    let iy = i32(floor(y));
    var f1 = 1e30;
    var f2 = 1e30;
    for (var oy = -1; oy <= 1; oy++) {
        for (var ox = -1; ox <= 1; ox++) {
            let cx = ix + ox;
            let cy = iy + oy;
            let jx = hash2(cx, cy, seed);
            let jy = hash2(cx, cy, seed ^ 0x5bd1e995u);
            let px = f32(cx) + 0.5 + (jx - 0.5) * jitter;
            let py = f32(cy) + 0.5 + (jy - 0.5) * jitter;
            let d = sqrt((px - x) * (px - x) + (py - y) * (py - y));
            if (d < f1) { f2 = f1; f1 = d; } else if (d < f2) { f2 = d; }
        }
    }
    return vec2<f32>(f1, f2);
}

@compute @workgroup_size(16, 16, 1)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= p.w || id.y >= p.h) { return; }
    let wx = p.ox + (f32(id.x) + 0.5) / f32(p.w) * p.sx;
    let wy = p.oy + (f32(id.y) + 0.5) / f32(p.h) * p.sy;
    let x = wx / p.scale;
    let y = wy / p.scale;
    var v = 0.0;
    switch p.mode {
        case 0u: { v = fbm(x, y, p.octaves, p.lacunarity, p.gain, p.seed) * 0.5 + 0.5; }
        case 1u: { v = ridged(x, y, p.octaves, p.lacunarity, p.gain, p.seed); }
        case 2u: { v = billow(x, y, p.octaves, p.lacunarity, p.gain, p.seed); }
        case 3u: { v = clamp(cells_f(x, y, p.seed, p.jitter).x, 0.0, 1.0); }
        case 4u: { let c = cells_f(x, y, p.seed, p.jitter); v = clamp(c.y - c.x, 0.0, 1.0); }
        default: { v = 1.0 - clamp(cells_f(x, y, p.seed, p.jitter).x, 0.0, 1.0); }
    }
    out[id.y * p.w + id.x] = v * p.height;
}

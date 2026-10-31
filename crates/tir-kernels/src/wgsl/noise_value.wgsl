// The noise generators' parameters and pattern, shared by noise_gen.wgsl (round) and
// noise_gen_dir.wgsl (stretched along a Direction). Mirrors tir_nodes::noise_nodes.
struct P {
    w: u32, h: u32, octaves: u32, seed: u32,
    ox: f32, oy: f32, sx: f32, sy: f32,
    scale: f32, height: f32, lacunarity: f32, gain: f32,
    mode: u32, jitter: f32, stretch: f32, _p1: u32,
}
@group(0) @binding(0) var<uniform> p: P;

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

// The pattern at noise coordinates (x, y), 0..1.
fn noise_value(x: f32, y: f32) -> f32 {
    var v = 0.0;
    switch p.mode {
        case 0u: { v = fbm(x, y, p.octaves, p.lacunarity, p.gain, p.seed) * 0.5 + 0.5; }
        case 1u: { v = ridged(x, y, p.octaves, p.lacunarity, p.gain, p.seed); }
        case 2u: { v = billow(x, y, p.octaves, p.lacunarity, p.gain, p.seed); }
        case 3u: { v = clamp(cells_f(x, y, p.seed, p.jitter).x, 0.0, 1.0); }
        case 4u: { let c = cells_f(x, y, p.seed, p.jitter); v = clamp(c.y - c.x, 0.0, 1.0); }
        default: { v = 1.0 - clamp(cells_f(x, y, p.seed, p.jitter).x, 0.0, 1.0); }
    }
    return v;
}

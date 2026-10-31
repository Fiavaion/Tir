// The noise generators stretched along a Direction input. Mirrors tir_nodes::direction::stretched:
// fixed axes 15 degrees apart, each one constant squeeze for the whole map, blended by angle and
// strength and rescaled about the pattern's typical value.
@group(0) @binding(1) var<storage, read> dir: array<f32>;
@group(0) @binding(2) var<storage, read_write> out: array<f32>;

const BINS: u32 = 12u;
const PI: f32 = 3.14159265358979;

// Typical value of each pattern (tir_nodes::noise_nodes::pattern_mean).
fn pattern_mean(mode: u32) -> f32 {
    switch mode {
        case 0u: { return 0.5; }
        case 1u: { return 0.68; }
        case 2u: { return 0.18; }
        case 3u: { return 0.43; }
        case 4u: { return 0.27; }
        default: { return 0.57; }
    }
}

// The pattern at (x, y) squeezed by inv along fixed axis k.
fn squeezed_value(x: f32, y: f32, k: u32, inv: f32) -> f32 {
    let a = f32(k) * (PI / f32(BINS));
    let c = cos(a);
    let s = sin(a);
    let along = (x * c + y * s) * inv;
    let across = -x * s + y * c;
    return noise_value(along * c - across * s, along * s + across * c);
}

@compute @workgroup_size(16, 16, 1)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= p.w || id.y >= p.h) { return; }
    let i = id.y * p.w + id.x;
    let wx = p.ox + (f32(id.x) + 0.5) / f32(p.w) * p.sx;
    let wy = p.oy + (f32(id.y) + 0.5) / f32(p.h) * p.sy;
    let x = wx / p.scale;
    let y = wy / p.scale;
    let st = clamp(dir[3u * i + 2u], 0.0, 1.0);
    var a = atan2(dir[3u * i + 1u], dir[3u * i]);
    if (a < 0.0) { a += PI; }
    let t = a * (f32(BINS) / PI);
    let k0f = floor(t);
    let f = t - k0f;
    let k0 = u32(((i32(k0f) % i32(BINS)) + i32(BINS)) % i32(BINS));
    let k1 = (k0 + 1u) % BINS;
    let w_round = 1.0 - st;
    let w0 = st * (1.0 - f);
    let w1 = st * f;
    var v = 0.0;
    if (w_round >= 1.0 || p.stretch <= 1.0) {
        v = noise_value(x, y);
    } else {
        let inv = 1.0 / p.stretch;
        let m = pattern_mean(p.mode);
        var sum = 0.0;
        var sq = 0.0;
        if (w0 > 0.0) { sum += w0 * (squeezed_value(x, y, k0, inv) - m); sq += w0 * w0; }
        if (w1 > 0.0) { sum += w1 * (squeezed_value(x, y, k1, inv) - m); sq += w1 * w1; }
        if (w_round > 0.0) { sum += w_round * (noise_value(x, y) - m); sq += w_round * w_round; }
        v = clamp(m + sum / sqrt(sq), 0.0, 1.0);
    }
    out[i] = v * p.height;
}

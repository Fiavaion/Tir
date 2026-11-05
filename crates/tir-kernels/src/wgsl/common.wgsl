// Shared helpers. Mirrors tir_core::hash and tir_nodes::noise exactly.

// The eight neighbours: the four cardinal (0..4), then the four diagonal (4..8). The order is
// part of every kernel's summation order, so it never changes.
const D8_DX = array<i32, 8>(1, -1, 0, 0, 1, -1, 1, -1);
const D8_DY = array<i32, 8>(0, 0, 1, -1, 1, 1, -1, -1);

fn hash_u32(v: u32) -> u32 {
    var x = v;
    x ^= x >> 16u;
    x *= 0x7feb352du;
    x ^= x >> 15u;
    x *= 0x846ca68bu;
    x ^= x >> 16u;
    return x;
}

fn hash2(x: i32, y: i32, seed: u32) -> f32 {
    let h = hash_u32((u32(x) * 0x9e3779b1u) ^ (u32(y) * 0x85ebca77u) ^ (seed * 0xc2b2ae3du));
    return f32(h >> 8u) / 16777216.0;
}

fn fade(t: f32) -> f32 {
    return t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
}

// 16 gradients at (k + 1/2) x 22.5 degrees, length sqrt(2): none along an axis or diagonal.
// Mirrors tir_nodes::noise::GRADS.
const GRAD_X = array<f32, 16>(1.3870399, 1.1758756, 0.785695, 0.2758994, -0.2758994, -0.785695,
    -1.1758756, -1.3870399, -1.3870399, -1.1758756, -0.785695, -0.2758994, 0.2758994, 0.785695,
    1.1758756, 1.3870399);
const GRAD_Y = array<f32, 16>(0.2758994, 0.785695, 1.1758756, 1.3870399, 1.3870399, 1.1758756,
    0.785695, 0.2758994, -0.2758994, -0.785695, -1.1758756, -1.3870399, -1.3870399, -1.1758756,
    -0.785695, -0.2758994);

fn grad(ix: i32, iy: i32, seed: u32, dx: f32, dy: f32) -> f32 {
    let h = hash_u32((u32(ix) * 0x9e3779b1u) ^ (u32(iy) * 0x85ebca77u) ^ (seed * 0xc2b2ae3du)) & 15u;
    return GRAD_X[h] * dx + GRAD_Y[h] * dy;
}

fn gradient_noise(x: f32, y: f32, seed: u32) -> f32 {
    let fx = floor(x);
    let fy = floor(y);
    let ix = i32(fx);
    let iy = i32(fy);
    let tx = x - fx;
    let ty = y - fy;
    let u = fade(tx);
    let v = fade(ty);
    let n00 = grad(ix, iy, seed, tx, ty);
    let n10 = grad(ix + 1, iy, seed, tx - 1.0, ty);
    let n01 = grad(ix, iy + 1, seed, tx, ty - 1.0);
    let n11 = grad(ix + 1, iy + 1, seed, tx - 1.0, ty - 1.0);
    return mix(mix(n00, n10, u), mix(n01, n11, u), v) * 0.70710678;
}

fn fbm(x: f32, y: f32, octaves: u32, lacunarity: f32, gain: f32, seed: u32) -> f32 {
    var sum = 0.0;
    var amp = 1.0;
    var norm = 0.0;
    var px = x;
    var py = y;
    for (var o = 0u; o < octaves; o++) {
        sum += gradient_noise(px, py, seed + o * 1013u) * amp;
        norm += amp;
        amp *= gain;
        px *= lacunarity;
        py *= lacunarity;
    }
    return sum / norm;
}

fn ridged(x: f32, y: f32, octaves: u32, lacunarity: f32, gain: f32, seed: u32) -> f32 {
    var sum = 0.0;
    var amp = 1.0;
    var norm = 0.0;
    var weight = 1.0;
    var px = x;
    var py = y;
    for (var o = 0u; o < octaves; o++) {
        var n = 1.0 - abs(gradient_noise(px, py, seed + o * 1013u));
        n = n * n * weight;
        weight = clamp(n * 2.0, 0.0, 1.0);
        sum += n * amp;
        norm += amp;
        amp *= gain;
        px *= lacunarity;
        py *= lacunarity;
    }
    return clamp(sum / norm, 0.0, 1.0);
}

fn billow(x: f32, y: f32, octaves: u32, lacunarity: f32, gain: f32, seed: u32) -> f32 {
    var sum = 0.0;
    var amp = 1.0;
    var norm = 0.0;
    var px = x;
    var py = y;
    for (var o = 0u; o < octaves; o++) {
        sum += abs(gradient_noise(px, py, seed + o * 1013u)) * amp;
        norm += amp;
        amp *= gain;
        px *= lacunarity;
        py *= lacunarity;
    }
    return clamp(sum / norm, 0.0, 1.0);
}

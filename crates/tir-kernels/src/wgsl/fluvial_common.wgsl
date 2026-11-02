// Shared header for the stream-power erosion kernels (tir_nodes::simulate::fluvial).
// Drainage area and the implicit incision solve run by pointer jumping over the receiver
// forest (after Jain et al., "FastFlow", 2024): log2(longest flow path) passes, no float
// atomics. Area is a cell count summed with integer atomics, which are order-independent.
struct FP {
    w: u32, h: u32, level: u32, has_hardness: u32,
    mpp: f32, cell_area: f32, k: f32, m: f32,
    dt: f32, uplift: f32, talus_rad: f32, deposition: f32,
    c: f32, seed: u32, ox: i32, oy: i32,
}
@group(0) @binding(0) var<uniform> p: FP;

// "No limit" for the clamp term of an outlet's map; finite so no kernel ever produces inf.
const FL_BIG: f32 = 1.0e30;

// Fixed-point scale of the drainage sums (hillslope water arrives in fractions of a cell):
// the largest power of two that keeps the whole map's water, in cells, within 2^31.
fn fl_scale() -> f32 {
    let n = max(p.w * p.h, 2u);
    let bits = 32u - countLeadingZeros(n - 1u);
    return f32(1u << (31u - min(bits, 31u)));
}

fn fl_smooth(e0: f32, e1: f32, x: f32) -> f32 {
    let t = clamp((x - e0) / max(e1 - e0, 1e-9), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

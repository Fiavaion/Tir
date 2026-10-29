// Wear/deposit bookkeeping for a height change made by another kernel (talus relaxation).
@group(0) @binding(1) var<storage, read> prev: array<f32>;
@group(0) @binding(2) var<storage, read> next: array<f32>;
@group(0) @binding(3) var<storage, read_write> wear: array<f32>;
@group(0) @binding(4) var<storage, read_write> deposit: array<f32>;

@compute @workgroup_size(16, 16, 1)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= p.w || id.y >= p.h) { return; }
    let i = id.y * p.w + id.x;
    let d = next[i] - prev[i];
    if (d > 0.0) { deposit[i] += d; } else { wear[i] -= d; }
}

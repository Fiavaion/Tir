// One explicit hillslope-diffusion sub-step (clamped edges, 9-point isotropic Laplacian as
// fluvial::laplacian9), with wear/deposit accounting.
@group(0) @binding(1) var<storage, read> prev: array<f32>;
@group(0) @binding(2) var<storage, read_write> next: array<f32>;
@group(0) @binding(3) var<storage, read_write> wear: array<f32>;
@group(0) @binding(4) var<storage, read_write> deposit: array<f32>;

fn at(x: i32, y: i32) -> f32 {
    let xx = u32(clamp(x, 0, i32(p.w) - 1));
    let yy = u32(clamp(y, 0, i32(p.h) - 1));
    return prev[yy * p.w + xx];
}

@compute @workgroup_size(16, 16, 1)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= p.w || id.y >= p.h) { return; }
    let i = id.y * p.w + id.x;
    let x = i32(id.x);
    let y = i32(id.y);
    let c0 = prev[i];
    let card = at(x + 1, y) + at(x - 1, y) + at(x, y + 1) + at(x, y - 1);
    let diag = at(x + 1, y + 1) + at(x - 1, y + 1) + at(x + 1, y - 1) + at(x - 1, y - 1);
    let lap = (4.0 * card + diag - 20.0 * at(x, y)) / 6.0;
    let v = c0 + p.c * lap;
    next[i] = v;
    let d = v - c0;
    if (d > 0.0) { deposit[i] += d; } else { wear[i] -= d; }
}

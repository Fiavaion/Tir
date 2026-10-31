// Generator kernel for Fractal Noise / Ridged / Billow / Cells. Mirrors tir_nodes::noise_nodes.
@group(0) @binding(1) var<storage, read_write> out: array<f32>;

@compute @workgroup_size(16, 16, 1)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= p.w || id.y >= p.h) { return; }
    let wx = p.ox + (f32(id.x) + 0.5) / f32(p.w) * p.sx;
    let wy = p.oy + (f32(id.y) + 0.5) / f32(p.h) * p.sy;
    let x = wx / p.scale;
    let y = wy / p.scale;
    out[id.y * p.w + id.x] = noise_value(x, y) * p.height;
}

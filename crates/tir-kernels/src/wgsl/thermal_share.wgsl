// Excess share of every cell.
@group(0) @binding(2) var<storage, read_write> share: array<f32>;

@compute @workgroup_size(16, 16, 1)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= p.w || id.y >= p.h) { return; }
    share[id.y * p.w + id.x] = excess_share(i32(id.x), i32(id.y));
}

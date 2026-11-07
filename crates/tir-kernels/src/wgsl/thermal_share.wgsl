// Excess share of every cell at the debris' repose; with per-cell bedrock repose, then its share
// at that repose and the repose itself.
@group(0) @binding(2) var<storage, read> rock: array<f32>;
@group(0) @binding(3) var<storage, read_write> share: array<f32>;

@compute @workgroup_size(16, 16, 1)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= p.w || id.y >= p.h) { return; }
    let x = i32(id.x);
    let y = i32(id.y);
    let i = id.y * p.w + id.x;
    share[i] = excess_share(x, y, p.talus);
    if (p.per_cell != 0u) {
        let n = p.w * p.h;
        let t = rock[n + i];
        share[n + i] = excess_share(x, y, t);
        share[2u * n + i] = t;
    }
}

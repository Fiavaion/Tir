// One pointer-jumping pass of h_i = a_i + min(c_i · h_up(i), g_i) (c_i >= 0): compose each
// cell's map with its ancestor's,
//   a_i + min(c_i·(a_q + min(c_q·x, g_q)), g_i) = (a_i + c_i·a_q) + min(c_i·c_q·x, min(c_i·g_q, g_i − c_i·a_q)).
// No division, so no overflow. Pure gather into fresh buffers, so it is deterministic. Once the
// pointer has passed the outlet (c = 0) the height is a_i + min(0, g_i).
@group(0) @binding(1) var<storage, read> a_in: array<f32>;
@group(0) @binding(2) var<storage, read> c_in: array<f32>;
@group(0) @binding(3) var<storage, read> g_in: array<f32>;
@group(0) @binding(4) var<storage, read> up_in: array<u32>;
@group(0) @binding(5) var<storage, read_write> a_out: array<f32>;
@group(0) @binding(6) var<storage, read_write> c_out: array<f32>;
@group(0) @binding(7) var<storage, read_write> g_out: array<f32>;
@group(0) @binding(8) var<storage, read_write> up_out: array<u32>;

@compute @workgroup_size(16, 16, 1)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= p.w || id.y >= p.h) { return; }
    let i = id.y * p.w + id.x;
    let q = up_in[i];
    let ci = c_in[i];
    let aq = a_in[q];
    a_out[i] = a_in[i] + ci * aq;
    c_out[i] = ci * c_in[q];
    g_out[i] = min(ci * g_in[q], g_in[i] - ci * aq);
    up_out[i] = up_in[q];
}

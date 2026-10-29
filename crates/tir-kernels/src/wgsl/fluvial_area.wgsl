// One doubling level of drainage accumulation. After level k, cnt[i] + dcur[i] counts every
// cell whose flow path reaches i in fewer than 2^(k+1) steps. `up_in`/`len_in` are the 2^k-th
// ancestor and the distance to it (clamped at the outlet). Each cell hands its partial sum to
// its exact 2^k-th ancestor; integer atomics make the sum independent of thread order.
@group(0) @binding(1) var<storage, read_write> cnt: array<u32>;
@group(0) @binding(2) var<storage, read_write> dprev: array<atomic<u32>>;
@group(0) @binding(3) var<storage, read_write> dcur: array<atomic<u32>>;
@group(0) @binding(4) var<storage, read> up_in: array<u32>;
@group(0) @binding(5) var<storage, read> len_in: array<u32>;
@group(0) @binding(6) var<storage, read_write> up_out: array<u32>;
@group(0) @binding(7) var<storage, read_write> len_out: array<u32>;
@group(0) @binding(8) var<storage, read_write> counter: array<atomic<u32>>;

@compute @workgroup_size(16, 16, 1)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= p.w || id.y >= p.h) { return; }
    let i = id.y * p.w + id.x;
    let s = cnt[i] + atomicLoad(&dprev[i]);
    cnt[i] = s;
    atomicStore(&dprev[i], 0u);
    let q = up_in[i];
    let l = len_in[i];
    let stride = 1u << p.level;
    if (l == stride) { atomicAdd(&dcur[q], s); }
    up_out[i] = up_in[q];
    let ln = l + len_in[q];
    len_out[i] = ln;
    if (ln == stride * 2u) { atomicAdd(&counter[p.level], 1u); }
}

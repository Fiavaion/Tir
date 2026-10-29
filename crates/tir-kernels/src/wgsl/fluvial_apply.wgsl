// Write the solved heights (a + min(0, g) once fluvial_jump has resolved every chain), drop a
// share of the loosened rock where the channel flattens, and accumulate wear and deposit.
// Mirrors the tail of the per-cell loop in fluvial::fluvial.
@group(0) @binding(1) var<storage, read> hgt: array<f32>;
@group(0) @binding(2) var<storage, read> a: array<f32>;
@group(0) @binding(3) var<storage, read> g: array<f32>;
@group(0) @binding(4) var<storage, read> rcv: array<u32>;
@group(0) @binding(5) var<storage, read> dist: array<f32>;
@group(0) @binding(6) var<storage, read_write> hout: array<f32>;
@group(0) @binding(7) var<storage, read_write> wear: array<f32>;
@group(0) @binding(8) var<storage, read_write> deposit: array<f32>;

// Height of a cell once its map has been composed down to the outlet.
fn solved_at(j: u32) -> f32 { return a[j] + min(0.0, g[j]); }

@compute @workgroup_size(16, 16, 1)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= p.w || id.y >= p.h) { return; }
    let i = id.y * p.w + id.x;
    let b = hgt[i];
    let r = rcv[i];
    if (r == i) {
        // An outlet: its own map (uplift, or a hollow's edge sill cut towards its floor).
        let o = solved_at(i);
        if (b > o) { wear[i] += b - o; }
        hout[i] = o;
        return;
    }
    let target_h = min(solved_at(r), b);
    let solved = solved_at(i);
    let removed = max(b - solved, 0.0);
    var hi = max(solved, target_h);
    let carry = removed * p.deposition;
    let slope = max((hi - target_h) / dist[i], 0.0);
    let drop = carry * (1.0 - min(slope / 0.08, 1.0));
    hi += drop * 0.25;
    deposit[i] += drop * 0.25;
    let d = b - hi;
    if (d > 0.0) { wear[i] += d; }
    hout[i] = hi;
}

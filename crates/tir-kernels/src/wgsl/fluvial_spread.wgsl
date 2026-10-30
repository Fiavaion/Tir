// Spread the change of a step over each cell's footprint with the 3x3 binomial kernel
// (renormalised at the map edge) and accumulate wear. Mirrors fluvial::spread and the wear
// accounting after it in fluvial::fluvial (same neighbour order).
@group(0) @binding(1) var<storage, read> before: array<f32>;
@group(0) @binding(2) var<storage, read> solved: array<f32>;
@group(0) @binding(3) var<storage, read_write> hout: array<f32>;
@group(0) @binding(4) var<storage, read_write> wear: array<f32>;

@compute @workgroup_size(16, 16, 1)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= p.w || id.y >= p.h) { return; }
    let i = id.y * p.w + id.x;
    var acc = 0.0;
    var ws = 0.0;
    for (var dy = -1; dy <= 1; dy++) {
        for (var dx = -1; dx <= 1; dx++) {
            let nx = i32(id.x) + dx;
            let ny = i32(id.y) + dy;
            if (nx < 0 || ny < 0 || nx >= i32(p.w) || ny >= i32(p.h)) { continue; }
            let k = f32((2 - abs(dx)) * (2 - abs(dy)));
            let j = u32(ny) * p.w + u32(nx);
            acc += k * (before[j] - solved[j]);
            ws += k;
        }
    }
    let out = before[i] - acc / ws;
    let d = before[i] - out;
    if (d > 0.0) { wear[i] += d; }
    hout[i] = out;
}

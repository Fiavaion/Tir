// One flux per edge, judged by its upper end's mobility; what a cell receives is loose. With
// per-cell bedrock repose an edge carries its upper end's loose layer at the debris' repose and
// its bedrock at the upper end's own.
@group(0) @binding(2) var<storage, read> share: array<f32>;
@group(0) @binding(3) var<storage, read> give: array<f32>;
@group(0) @binding(4) var<storage, read_write> loose: array<f32>;
@group(0) @binding(5) var<storage, read_write> hout: array<f32>;

@compute @workgroup_size(16, 16, 1)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= p.w || id.y >= p.h) { return; }
    let x = i32(id.x);
    let y = i32(id.y);
    let i = id.y * p.w + id.x;
    let n = p.w * p.h;
    let c = hin[i];
    var gained = 0.0;
    var lost = 0.0;
    for (var k = 0; k < 8; k++) {
        let nx = x + D8_DX[k];
        let ny = y + D8_DY[k];
        if (nx < 0 || ny < 0 || nx >= i32(p.w) || ny >= i32(p.h)) { continue; }
        let j = u32(ny * i32(p.w) + nx);
        let dh = hin[j] - c;
        var u = i;
        if (dh > 0.0) { u = j; }
        var f = 0.0;
        if (p.per_cell != 0u) {
            let cb = edge_coef(share[i], share[j], dh, k, p.talus);
            let cr = edge_coef(share[n + i], share[n + j], dh, k, share[2u * n + u]);
            f = p.rate * (WK[k] * (cb * give[u] + cr * give[n + u]) * dh);
        } else {
            f = p.rate * (WK[k] * edge_coef(share[i], share[j], dh, k, p.talus) * give[u] * dh);
        }
        if (f > 0.0) { gained += f; } else { lost -= f; }
    }
    hout[i] = c + (gained - lost);
    loose[i] = max(loose[i] - lost, 0.0) + gained;
}

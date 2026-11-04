// One flux per edge, judged by its upper end's mobility; what a cell receives is loose.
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
    let c = hin[i];
    var gained = 0.0;
    var lost = 0.0;
    for (var k = 0; k < 8; k++) {
        let nx = x + D8_DX[k];
        let ny = y + D8_DY[k];
        if (nx < 0 || ny < 0 || nx >= i32(p.w) || ny >= i32(p.h)) { continue; }
        let j = u32(ny * i32(p.w) + nx);
        let dh = hin[j] - c;
        var g = give[i];
        if (dh > 0.0) { g = give[j]; }
        let f = p.rate * (WK[k] * edge_coef(share[i], share[j], dh, k) * g * dh);
        if (f > 0.0) { gained += f; } else { lost -= f; }
    }
    hout[i] = c + (gained - lost);
    loose[i] = max(loose[i] - lost, 0.0) + gained;
}

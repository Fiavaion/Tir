// How much of each cell's outflow at full mobility leaves: its loose layer first, then the
// bedrock's soft share.
@group(0) @binding(2) var<storage, read> share: array<f32>;
@group(0) @binding(3) var<storage, read> hardness: array<f32>;
@group(0) @binding(4) var<storage, read> loose: array<f32>;
@group(0) @binding(5) var<storage, read_write> give: array<f32>;

@compute @workgroup_size(16, 16, 1)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= p.w || id.y >= p.h) { return; }
    let x = i32(id.x);
    let y = i32(id.y);
    let i = id.y * p.w + id.x;
    let c = hin[i];
    var outflow = 0.0;
    for (var k = 0; k < 8; k++) {
        let nx = x + D8_DX[k];
        let ny = y + D8_DY[k];
        if (nx < 0 || ny < 0 || nx >= i32(p.w) || ny >= i32(p.h)) { continue; }
        let j = u32(ny * i32(p.w) + nx);
        let dh = hin[j] - c;
        if (dh < 0.0) {
            outflow -= p.rate * (WK[k] * edge_coef(share[i], share[j], dh, k) * dh);
        }
    }
    let soft = 1.0 - hardness[i];
    var g = soft;
    if (outflow > 0.0) {
        let m = min(outflow, loose[i]);
        g = (m + soft * (outflow - m)) / outflow;
    }
    give[i] = g;
}

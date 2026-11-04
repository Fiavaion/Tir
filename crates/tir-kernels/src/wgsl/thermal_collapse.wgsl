// Rock standing more than `cliff` above the talus envelope gives way and becomes loose; only an
// exposed face fails, by at most its drop to the lowest neighbour.
@group(0) @binding(2) var<storage, read> env: array<f32>;
@group(0) @binding(3) var<storage, read_write> loose: array<f32>;

@compute @workgroup_size(16, 16, 1)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= p.w || id.y >= p.h) { return; }
    let x = i32(id.x);
    let y = i32(id.y);
    let i = id.y * p.w + id.x;
    var low = hin[i];
    for (var k = 0; k < 8; k++) {
        let nx = x + D8_DX[k];
        let ny = y + D8_DY[k];
        if (nx < 0 || ny < 0 || nx >= i32(p.w) || ny >= i32(p.h)) { continue; }
        low = min(low, hin[u32(ny * i32(p.w) + nx)]);
    }
    let fail = min(hin[i] - env[i] - p.cliff, hin[i] - low);
    loose[i] = max(loose[i], fail);
}

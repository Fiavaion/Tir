// One relaxation sweep of the talus envelope: the lowest of a cell and each neighbour's value
// plus the talus drop over the edge. `hin` is the previous sweep (the heights at first).
@group(0) @binding(2) var<storage, read_write> gout: array<f32>;

@compute @workgroup_size(16, 16, 1)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= p.w || id.y >= p.h) { return; }
    let x = i32(id.x);
    let y = i32(id.y);
    let i = id.y * p.w + id.x;
    var m = hin[i];
    for (var k = 0; k < 8; k++) {
        let nx = x + D8_DX[k];
        let ny = y + D8_DY[k];
        if (nx < 0 || ny < 0 || nx >= i32(p.w) || ny >= i32(p.h)) { continue; }
        m = min(m, hin[u32(ny * i32(p.w) + nx)] + p.talus * edge_dist(k));
    }
    gout[i] = m;
}

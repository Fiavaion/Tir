// Steepest-descent (D8) receiver over the routing surface among the neighbours that come
// before the cell on the last refreshed surface (`key`), and the initial state of the
// drainage-area pointer jumping. Mirrors fluvial::receivers_ordered (same neighbour order and
// ties).
@group(0) @binding(1) var<storage, read> hgt: array<f32>;
@group(0) @binding(2) var<storage, read> lake: array<f32>;
@group(0) @binding(3) var<storage, read_write> rcv: array<u32>;
@group(0) @binding(4) var<storage, read_write> dist: array<f32>;
@group(0) @binding(5) var<storage, read_write> cnt: array<u32>;
@group(0) @binding(6) var<storage, read_write> d0: array<u32>;
@group(0) @binding(7) var<storage, read_write> d1: array<u32>;
@group(0) @binding(8) var<storage, read_write> up: array<u32>;
@group(0) @binding(9) var<storage, read_write> len: array<u32>;
@group(0) @binding(10) var<storage, read_write> counter: array<u32>;
@group(0) @binding(11) var<storage, read> key: array<f32>;

const NBX = array<i32, 8>(1, -1, 0, 0, 1, -1, 1, -1);
const NBY = array<i32, 8>(0, 0, 1, -1, 1, 1, -1, -1);

@compute @workgroup_size(16, 16, 1)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= p.w || id.y >= p.h) { return; }
    let i = id.y * p.w + id.x;
    let hc = hgt[i] + lake[i];
    let kc = key[i];
    var best = i;
    var best_s = -FL_BIG;
    var best_d = p.mpp;
    for (var k = 0; k < 8; k++) {
        let nx = i32(id.x) + NBX[k];
        let ny = i32(id.y) + NBY[k];
        if (nx < 0 || ny < 0 || nx >= i32(p.w) || ny >= i32(p.h)) { continue; }
        let j = u32(ny) * p.w + u32(nx);
        if (key[j] > kc || (key[j] == kc && j > i)) { continue; }
        var d = p.mpp;
        if (k >= 4) { d = p.mpp * 1.41421356; }
        let s = (hc - (hgt[j] + lake[j])) / d;
        if (s > best_s) { best_s = s; best = j; best_d = d; }
    }
    rcv[i] = best;
    dist[i] = best_d;
    cnt[i] = 1u;
    d0[i] = 0u;
    d1[i] = 0u;
    up[i] = best;
    len[i] = select(0u, 1u, best != i);
    if (i < arrayLength(&counter)) { counter[i] = 0u; }
}

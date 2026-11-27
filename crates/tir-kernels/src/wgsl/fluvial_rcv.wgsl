// Receiver over the routing surface: the neighbour drawn from the steepest D-infinity facet
// (diagonal with probability tan α, scattered by world cell + seed), else steepest descent
// among the neighbours that come before the cell on the last refreshed surface (`key`), and
// the initial state of the drainage-area pointer jumping: each channel cell starts with the
// hillslope water it gathers (fluvial::hillslope_water, positive on channel cells), in
// fixed-point cells. Mirrors fluvial::receivers_ordered and fluvial::steepest_facet
// (same facet and neighbour order, ties and draw).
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
@group(0) @binding(12) var<storage, read> water: array<f32>;


// fluvial::FACETS: (cardinal, diagonal) pairs as indices into D8_DX/D8_DY.
const FC = array<i32, 8>(0, 0, 1, 1, 2, 2, 3, 3);
const FD = array<i32, 8>(4, 6, 5, 7, 4, 5, 6, 7);

// Index of neighbour k of (x, y), or -1 off the map.
fn nb_at(x: u32, y: u32, k: i32) -> i32 {
    let nx = i32(x) + D8_DX[k];
    let ny = i32(y) + D8_DY[k];
    if (nx < 0 || ny < 0 || nx >= i32(p.w) || ny >= i32(p.h)) { return -1; }
    return ny * i32(p.w) + nx;
}

// The neighbour drawn from the steepest D-infinity facet around (x, y) of height `hc` (index
// into D8_DX/D8_DY), or -1 where no facet falls. Mirrors fluvial::steepest_facet.
fn steepest_facet(x: u32, y: u32, hc: f32, u: f32) -> i32 {
    var drawn = -1;
    var best_s2 = 0.0;
    for (var f = 0; f < 8; f++) {
        let j1 = nb_at(x, y, FC[f]);
        let j2 = nb_at(x, y, FD[f]);
        if (j1 < 0 || j2 < 0) { continue; }
        let h1 = hgt[j1] + lake[j1];
        let h2 = hgt[j2] + lake[j2];
        let e1 = hc - h1;
        let e2 = h1 - h2;
        var s2 = 0.0;
        var pick = FC[f];
        if (e2 <= 0.0) {
            if (e1 > 0.0) { s2 = e1 * e1; }
        } else if (e2 >= e1) {
            let dd = hc - h2;
            if (dd > 0.0) { s2 = 0.5 * dd * dd; }
            pick = FD[f];
        } else {
            s2 = e1 * e1 + e2 * e2;
            if (u * e1 < e2) { pick = FD[f]; }
        }
        if (s2 > best_s2) { best_s2 = s2; drawn = pick; }
    }
    return drawn;
}

@compute @workgroup_size(16, 16, 1)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= p.w || id.y >= p.h) { return; }
    let i = id.y * p.w + id.x;
    let hc = hgt[i] + lake[i];
    let kc = key[i];
    // The steepest facet by squared drop per cell, and the neighbour drawn from it.
    let u = hash2(i32(id.x) + p.ox, i32(id.y) + p.oy, p.seed);
    let drawn = steepest_facet(id.x, id.y, hc, u);
    var best = i;
    var best_d = p.mpp;
    if (drawn >= 0) {
        let j = u32(nb_at(id.x, id.y, drawn));
        if (key[j] < kc || (key[j] == kc && j < i)) {
            best = j;
            if (drawn >= 4) { best_d = p.mpp * 1.41421356; }
        }
    }
    if (best == i) {
        var best_s = -FL_BIG;
        for (var k = 0; k < 8; k++) {
            let jj = nb_at(id.x, id.y, k);
            if (jj < 0) { continue; }
            let j = u32(jj);
            if (key[j] > kc || (key[j] == kc && j > i)) { continue; }
            var d = p.mpp;
            if (k >= 4) { d = p.mpp * 1.41421356; }
            let s = (hc - (hgt[j] + lake[j])) / d;
            if (s > best_s) { best_s = s; best = j; best_d = d; }
        }
    }
    rcv[i] = best;
    dist[i] = best_d;
    cnt[i] = u32(round(max(water[i], 0.0) / p.cell_area * fl_scale()));
    d0[i] = 0u;
    d1[i] = 0u;
    up[i] = best;
    len[i] = select(0u, 1u, best != i);
    if (i < arrayLength(&counter)) { counter[i] = 0u; }
}

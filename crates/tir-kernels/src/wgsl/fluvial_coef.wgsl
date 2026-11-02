// Drainage area, then the implicit stream-power update of fluvial::fluvial,
//   h_i = (h0_i + U·dt + F_i · min(h_rcv, h0_i)) / (1 + F_i),
// written as h_i = a_i + min(c_i · h_rcv, g_i) with c_i = F/(1+F) and g_i = c_i · h0_i. The
// min is the reference's "under a lake nothing is cut" rule. Maps of this form stay of this
// form under composition, so the whole solve is pointer jumping (fluvial_jump).
@group(0) @binding(1) var<storage, read> hgt: array<f32>;
@group(0) @binding(2) var<storage, read> rcv: array<u32>;
@group(0) @binding(3) var<storage, read> dist: array<f32>;
@group(0) @binding(4) var<storage, read> hardness: array<f32>;
@group(0) @binding(5) var<storage, read> cnt: array<u32>;
@group(0) @binding(6) var<storage, read> dlast: array<u32>;
@group(0) @binding(7) var<storage, read_write> area: array<f32>;
@group(0) @binding(8) var<storage, read_write> a: array<f32>;
@group(0) @binding(9) var<storage, read_write> c: array<f32>;
@group(0) @binding(10) var<storage, read_write> g: array<f32>;
@group(0) @binding(11) var<storage, read_write> up: array<u32>;
@group(0) @binding(12) var<storage, read> key: array<f32>;

// fluvial::EDGE_SPILL_M
const EDGE_SPILL_M: f32 = 12.0;

@compute @workgroup_size(16, 16, 1)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= p.w || id.y >= p.h) { return; }
    let i = id.y * p.w + id.x;
    let cells = f32(cnt[i] + dlast[i]) / fl_scale();
    let ar = cells * p.cell_area;
    area[i] = ar;
    let r = rcv[i];
    let b = hgt[i];
    let bp = b + p.uplift * p.dt;
    up[i] = r;
    var hard = 1.0;
    if (p.has_hardness != 0u) { hard = clamp(1.0 - hardness[i], 0.0, 1.0); }
    if (r == i) {
        // An outlet; a hollow spilling over the map edge drains off the map to its floor.
        let edge = id.x == 0u || id.y == 0u || id.x == p.w - 1u || id.y == p.h - 1u;
        var out = bp;
        if (edge && b - key[i] > EDGE_SPILL_M) {
            let f = p.k * hard * pow(ar, p.m) * p.dt / p.mpp;
            out = (bp + f * key[i]) / (1.0 + f);
        }
        a[i] = out; c[i] = 0.0; g[i] = FL_BIG; return;
    }
    let face = atan((b - hgt[r]) / dist[i]);
    let channel = fl_smooth(20.0, 200.0, cells);
    let roll = 1.0 - (1.0 - channel) * fl_smooth(p.talus_rad + 0.09, p.talus_rad + 0.44, face);
    let f = p.k * hard * roll * pow(ar, p.m) * p.dt / dist[i];
    let ci = f / (1.0 + f);
    a[i] = bp / (1.0 + f);
    c[i] = ci;
    g[i] = ci * b;
}

// After the drainage sums: a hillslope cell (negative fluvial::hillslope_water) adds its own
// drainage area, which spreads over the hillslope instead of running down one receiver.
// Mirrors the last line of fluvial::area_from_water.
@group(0) @binding(1) var<storage, read> water: array<f32>;
@group(0) @binding(2) var<storage, read_write> dlast: array<u32>;

@compute @workgroup_size(16, 16, 1)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= p.w || id.y >= p.h) { return; }
    let i = id.y * p.w + id.x;
    dlast[i] += u32(round(max(-water[i], 0.0) / p.cell_area * fl_scale()));
}

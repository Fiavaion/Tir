// Shared header of the virtual-pipes hydraulic erosion kernels (Mei et al. 2007), mirroring
// tir_nodes::simulate::hydraulic::PipeState::step in metres and seconds.
// Flux order: L, R, T(y-1), B(y+1).
struct P {
    w: u32, h: u32, dt: f32, rain: f32,
    capacity: f32, erosion: f32, deposition: f32, evaporation: f32,
    min_tilt: f32, has_hardness: u32, cell: f32, pipe: f32,
    v_max: f32, dry: f32, max_conc: f32, _p1: u32,
}
@group(0) @binding(0) var<uniform> p: P;

fn inb(x: i32, y: i32) -> bool { return x >= 0 && y >= 0 && x < i32(p.w) && y < i32(p.h); }
fn at(x: i32, y: i32) -> u32 { return u32(y) * p.w + u32(x); }

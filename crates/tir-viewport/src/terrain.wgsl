// Terrain and water passes. Prefixed by atmosphere.wgsl (group 0: view and atmosphere) and
// field.wgsl (height reads). Group 1 is the terrain, group 2 its landscape material; group 3
// is left free for instanced foliage.
//
// Lighting: sun (Lambert × baked shadow, reddened by a low sun's air) + skylight (the dome's
// colour from the face's facing, cut by the sky the horizon AO says it sees) + ground bounce,
// then aerial perspective, valley mist, ACES tone map, sRGB output (atmosphere.wgsl). Under
// water the bottom is seen through the water's depth; beyond the map, ground or sea runs to
// the horizon and the map's sides show as cut faces. Colour comes from a cooked
// colour field when one exists, otherwise from slope, height, AO and a biome palette, which is
// the same model as the Surface Colour node. With a landscape material and the textured
// preview on, each layer's tiled textures replace the colour (material_surface).
//
// Frames: positions are in the viewport's frame (x and z across the extent from its corner,
// y up in drawn metres = height × exaggeration). Anything seeded by position (noise, tiling)
// uses world coordinates, the frame plus the extent's origin, so it stays put on the ground.
// Water depth and the under-water tint are in real metres, so exaggeration changes the shape
// only, never the colour.

struct Terrain {
    extent: vec4<f32>,  // size x, size y (m), lowest and highest height (m)
    place: vec4<f32>,   // world x and y of the extent's corner (m), exaggeration, water field (0/1)
    grid: vec4<f32>,    // mesh cells along x and z, cells per patch side, patches along x
    params: vec4<f32>,  // overlay, contour interval (m, 0 = none), sea level (m, −1e9 = none), use colour (0/1)
    look: vec4<f32>,    // biome, snow line (m, ≤ −1e8 = the biome's), mask present (0/1), ao (0/1)
    // Ground level (Play here): ring count, ground detail on (0/1), base mesh hole (uv rect).
    detail: vec4<f32>,
    base_hole: vec4<f32>,
    // Per ring: origin in ring cells (x, z), ring cells per mesh cell, unused; and the uv rect
    // the next finer ring draws instead (no hole for ring 0).
    rings: array<vec4<f32>, 8>,
    holes: array<vec4<f32>, 8>,
    water: vec4<f32>,        // deep water's colour (linear), depth its bottom fades out at (m)
    shore: vec4<f32>,        // surf (0..1), height of the ground beyond the map (m), it is sea (0/1)
    edge_colour: vec4<f32>,  // mean colour of the map's border (linear), present (0/1)
};
@group(1) @binding(0) var<uniform> t: Terrain;
@group(1) @binding(1) var height_tex: texture_2d<f32>;
@group(1) @binding(2) var colour_tex: texture_2d<f32>;
@group(1) @binding(3) var mask_tex: texture_2d<f32>;
@group(1) @binding(4) var samp: sampler;
@group(1) @binding(5) var csamp: sampler;
@group(1) @binding(6) var ao_tex: texture_2d<f32>;      // r = openness, g = hollow depth
@group(1) @binding(7) var water_tex: texture_2d<f32>;
@group(1) @binding(8) var slope_tex: texture_2d<f32>;   // dh/dx, dh/dz (m per m)
@group(1) @binding(9) var shadow_tex: texture_2d<f32>;  // 1 = sunlit

// Landscape material (textured preview). Weights: two RGBA slices, layers 0–3 and 4–7.
struct MatLayer {
    tint_tiling: vec4<f32>,  // tint (linear), 1 / tiling in metres
    mean: vec4<f32>,         // mean colour × tint (linear), w = has colour texture
    params: vec4<f32>,       // roughness scale, height blend, sharpness, normal (1) + roughness (2) + triplanar (4)
    off_near: vec4<f32>,     // fract(eye / tiling) per axis: the camera's place within one tile; w = 1 / tiling
    off_far: vec4<f32>,      // the same for the far tiling; w = 1 / far tiling
};
struct Mat {
    info: vec4<f32>,         // layer count, textured (0/1)
    dist: vec4<f32>,         // far start (m), far end (m), macro size (m), macro strength
    layers: array<MatLayer, 8>,
};
@group(2) @binding(0) var weights_tex: texture_2d_array<f32>;
@group(2) @binding(1) var albedo_arr: texture_2d_array<f32>;
@group(2) @binding(2) var normal_arr: texture_2d_array<f32>;
@group(2) @binding(3) var rough_arr: texture_2d_array<f32>;
@group(2) @binding(4) var<uniform> mat: Mat;
@group(2) @binding(5) var msamp: sampler;

// Water levels at or below this are dry (prepare.rs DRY).
const DRY: f32 = -1.0e8;
// Hollow depth range of the AO texture's second channel (prepare.rs HOLLOW_RANGE_M).
const HOLLOW_RANGE_M: f32 = 30.0;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) world: vec3<f32>,
    // Position relative to the camera, interpolated from small numbers so texture
    // coordinates near the camera stay precise on large maps.
    @location(2) rel: vec3<f32>,
    // The uv rect a finer piece of ground draws instead (fs_clip discards inside it).
    @location(3) @interpolate(flat) hole: vec4<f32>,
};

const NO_HOLE: vec4<f32> = vec4<f32>(2.0, 2.0, -1.0, -1.0);

// World position of a point in the viewport's frame (x and z offset by the extent's origin).
fn world_pos(p: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(p.x + t.place.x, p.y, p.z + t.place.y);
}

// Mesh vertex: the patch is a (cells + 1)² vertex grid drawn once per instance; vertices past
// the mesh's far edges fold onto it (zero-area triangles).
fn grid_uv(vi: u32, ii: u32) -> vec2<f32> {
    let pc = u32(t.grid.z);
    let px = u32(t.grid.w);
    let local = vec2<u32>(vi % (pc + 1u), vi / (pc + 1u));
    let tile = vec2<u32>(ii % px, ii / px);
    let n = vec2<u32>(u32(t.grid.x), u32(t.grid.y));
    let g = min(tile * pc + local, n);
    return vec2<f32>(g) / vec2<f32>(n);
}

fn vertex_out(uv: vec2<f32>, y: f32) -> VsOut {
    let world = vec3<f32>(uv.x * t.extent.x, y, uv.y * t.extent.y);
    var o: VsOut;
    o.rel = world - view.eye.xyz;
    o.pos = view.view_proj_rel * vec4<f32>(o.rel, 1.0);
    o.uv = uv;
    o.world = world;
    o.hole = NO_HOLE;
    return o;
}

// ---------- ground level (Play here) ----------
//
// Near the eye the mesh is refined by camera-centred rings (a geometry clipmap): ring k has
// 128 × 128 cells of 2^(k − rings) mesh cells, drawn as 4 × 4 patches, snapped to every
// other cell of its own grid so the rings never swim. Each ring reproduces the mesh's own
// triangles exactly (`mesh_height`, the same split as the patches), so rings, mesh and the
// walker's ground (walk/ground.rs) agree; the only addition is a small world-anchored
// micro-relief within MICRO_FADE_END_M of the eye. In each ring's outer cells the odd
// vertices slide onto the even ones (geomorphing), so a ring's edge is exactly the next
// ring's triangles: no cracks. Each coarser piece discards what a finer ring covers.

const RING_CELLS: f32 = 128.0;
const RING_PATCH_SIDE: u32 = 4u;
// Morphing: complete within MORPH_FULL cells of a ring's edge, none from MORPH_START in.
const MORPH_FULL: f32 = 2.0;
const MORPH_START: f32 = 24.0;
// Micro-relief: full to MICRO_FADE_START_M from the eye, gone by MICRO_FADE_END_M.
const MICRO_FADE_START_M: f32 = 20.0;
const MICRO_FADE_END_M: f32 = 60.0;

// The mesh's surface at uv (metres, not exaggerated): its vertices' bilinear heights,
// interpolated over the patch triangles (a, b, c) and (b, d, c).
fn mesh_height(uv_in: vec2<f32>) -> f32 {
    let n = t.grid.xy;
    let gp = clamp(uv_in, vec2<f32>(0.0), vec2<f32>(1.0)) * n;
    let i = min(floor(gp), n - 1.0);
    let f = gp - i;
    let b = height_lin((i + vec2<f32>(1.0, 0.0)) / n);
    let c = height_lin((i + vec2<f32>(0.0, 1.0)) / n);
    if (f.x + f.y <= 1.0) {
        let a = height_lin(i / n);
        return a + (b - a) * f.x + (c - a) * f.y;
    }
    let d = height_lin((i + vec2<f32>(1.0)) / n);
    return d + (c - d) * (1.0 - f.x) + (b - d) * (1.0 - f.y);
}

// 2-D gradient noise (about −0.7..0.7), quintic fade. Unlike value noise its slope does not
// vanish along the lattice lines, so normals made from it show no grid.
fn gnoise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = p - i;
    let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    let g = fn_grad(i);
    let a = dot(g, f);
    let b = dot(fn_grad(i + vec2<f32>(1.0, 0.0)), f - vec2<f32>(1.0, 0.0));
    let c = dot(fn_grad(i + vec2<f32>(0.0, 1.0)), f - vec2<f32>(0.0, 1.0));
    let d = dot(fn_grad(i + vec2<f32>(1.0, 1.0)), f - vec2<f32>(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

fn fn_grad(i: vec2<f32>) -> vec2<f32> {
    let a = hash2(i) * 6.2831853;
    return vec2<f32>(cos(a), sin(a));
}

// Micro-relief. Only its broad octave (MICRO_GEO_FREQ) moves the ground; it is faded out
// before the rings' vertices would be too far apart to follow it (the worst ring spacing at a
// distance is about dist / 32), since an under-sampled octave aliases into long moiré lines
// along the rings' grids. The finer octaves only tilt the shading normal, each faded by the
// pixel's footprint for the same reason.
const MICRO_GEO_FREQ: f32 = 0.35;
// The finest ring's largest cell, metres (RING0_CELL_M in lib.rs).
const RING0_CELL_M: f32 = 0.3;
// The angle one pixel spans at ground level (a 65° view about 1000 pixels high), radians.
const PIXEL_ANGLE: f32 = 0.0013;
// Cycles per sample above which an octave is faded out (Nyquist is 0.5).
const ALIAS_START: f32 = 0.12;
const ALIAS_END: f32 = 0.25;

// How much of an octave of `freq` (cycles per metre) samples `spacing` metres apart can show.
fn octave_weight(freq: f32, spacing: f32) -> f32 {
    return 1.0 - smoothstep(ALIAS_START, ALIAS_END, freq * spacing);
}

// The rings' vertex spacing at `dist` from the eye, at worst (metres).
fn ring_spacing(dist: f32) -> f32 {
    return max(RING0_CELL_M, dist / 32.0);
}

// The micro-relief's height shape (about ±0.7) at world point q, metres, at `dist`.
fn micro_geo(q: vec2<f32>, dist: f32) -> f32 {
    return gnoise(q * MICRO_GEO_FREQ) * octave_weight(MICRO_GEO_FREQ, ring_spacing(dist));
}

// The finer octaves, for the normal only, at a pixel footprint of `fp` metres. Rotated
// against each other so no direction lines up.
fn micro_fine(q: vec2<f32>, fp: f32) -> f32 {
    let r1 = vec2<f32>(q.x * 0.8 - q.y * 0.6, q.x * 0.6 + q.y * 0.8);
    let r2 = vec2<f32>(q.x * 0.28 + q.y * 0.96, -q.x * 0.96 + q.y * 0.28);
    return gnoise(r1 * 1.1 + vec2<f32>(3.7, 1.9)) * 0.45 * octave_weight(1.1, fp)
        + gnoise(r2 * 3.1 + vec2<f32>(9.1, 4.3)) * 0.2 * octave_weight(3.1, fp)
        + gnoise(q * 7.0) * 0.06 * octave_weight(7.0, fp);
}

// Half the span the micro-relief reads the ground's slope over, metres.
const BROAD_SLOPE_M: f32 = 6.0;

// The ground's slope (rise per metre, drawn) at uv, averaged over about 12 m: a one-cell
// channel or ridge does not change it, so the micro-relief does not switch on and off along
// every narrow channel (which drew thin lines).
fn broad_grade(uv: vec2<f32>) -> f32 {
    let o = vec2<f32>(BROAD_SLOPE_M) / t.extent.xy;
    var s = vec2<f32>(0.0);
    for (var k = 0; k < 5; k++) {
        let d = array<vec2<f32>, 5>(
            vec2<f32>(0.0), vec2<f32>(1.0, 1.0), vec2<f32>(-1.0, 1.0),
            vec2<f32>(1.0, -1.0), vec2<f32>(-1.0, -1.0),
        )[k];
        s += textureSampleLevel(slope_tex, csamp, uv + d * o, 0.0).rg;
    }
    return length(s / 5.0) * t.place.z;
}

// Micro-relief height scale (drawn metres) at `dist` from the eye, at uv: bumpier where the
// ground is broadly steep.
fn micro_amp(dist: f32, uv: vec2<f32>) -> f32 {
    if (t.detail.y < 0.5) { return 0.0; }
    let fade = 1.0 - smoothstep(MICRO_FADE_START_M, MICRO_FADE_END_M, dist);
    if (fade <= 0.0) { return 0.0; }
    return fade * (0.07 + 0.22 * smoothstep(0.25, 1.0, broad_grade(uv)));
}

fn off_screen() -> VsOut {
    var o: VsOut;
    o.pos = vec4<f32>(2.0, 2.0, 2.0, 1.0);
    o.uv = vec2<f32>(0.0);
    o.world = vec3<f32>(0.0);
    o.rel = vec3<f32>(0.0);
    o.hole = NO_HOLE;
    return o;
}

fn inside(a0: vec2<f32>, a1: vec2<f32>, hole: vec4<f32>) -> bool {
    return all(a0 >= hole.xy) && all(a1 <= hole.zw);
}

@vertex
fn vs_ring(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> VsOut {
    let k = ii / (RING_PATCH_SIDE * RING_PATCH_SIDE);
    let p = ii % (RING_PATCH_SIDE * RING_PATCH_SIDE);
    let r = t.rings[k];
    let pc = u32(t.grid.z);
    let n = t.grid.xy * r.z;
    let tile = vec2<u32>(p % RING_PATCH_SIDE, p / RING_PATCH_SIDE);
    let hole = t.holes[k];
    // A patch the finer ring covers entirely is not drawn.
    let p0 = (r.xy + vec2<f32>(tile * pc)) / n;
    let p1 = (r.xy + vec2<f32>(tile * pc + pc)) / n;
    if (inside(p0, p1, hole)) { return off_screen(); }
    var c = vec2<f32>(tile * pc + vec2<u32>(vi % (pc + 1u), vi / (pc + 1u)));
    let edge = min(min(c.x, c.y), min(RING_CELLS - c.x, RING_CELLS - c.y));
    let m = clamp((MORPH_START - edge) / (MORPH_START - MORPH_FULL), 0.0, 1.0);
    c = c - (c - 2.0 * floor(c * 0.5)) * m;
    let uv = clamp((r.xy + c) / n, vec2<f32>(0.0), vec2<f32>(1.0));
    let ex = t.place.z;
    var y = mesh_height(uv) * ex;
    let world = vec3<f32>(uv.x * t.extent.x, y, uv.y * t.extent.y);
    let amp = micro_amp(length(world - view.eye.xyz), uv);
    if (amp > 0.0) {
        y += micro_geo(world_pos(world).xz, length(world - view.eye.xyz)) * amp;
    }
    var o = vertex_out(uv, y);
    o.hole = hole;
    return o;
}

// The whole-map mesh at ground level: the rings draw near the eye instead.
@vertex
fn vs_base(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> VsOut {
    let pc = u32(t.grid.z);
    let px = u32(t.grid.w);
    let tile = vec2<u32>(ii % px, ii / px);
    let n = t.grid.xy;
    let p0 = vec2<f32>(tile * pc) / n;
    let p1 = vec2<f32>(tile * pc + pc) / n;
    if (inside(p0, min(p1, vec2<f32>(1.0)), t.base_hole)) { return off_screen(); }
    let uv = grid_uv(vi, ii);
    var o = vertex_out(uv, height_lin(uv) * t.place.z);
    o.hole = t.base_hole;
    return o;
}

// Ground the sun cannot see near the eye: a short march towards the sun over the height
// field (sharper than the baked shadow up close). 1 = lit.
fn near_shadow(uv: vec2<f32>, ns: vec3<f32>) -> f32 {
    let l = sun_dir();
    if (l.y <= 0.02) { return 1.0; }
    let ex = t.place.z;
    let start = vec3<f32>(uv.x * t.extent.x, height_lin(uv) * ex, uv.y * t.extent.y) + ns * 0.2;
    var s = 1.0;
    var d = 0.5;
    for (var k = 0; k < 20; k++) {
        let q = start + l * d;
        let quv = vec2<f32>(q.x / t.extent.x, q.z / t.extent.y);
        if (any(quv < vec2<f32>(0.0)) || any(quv > vec2<f32>(1.0)) || q.y > t.extent.w * ex) { break; }
        let gap = q.y - height_lin(quv) * ex;
        if (gap < 0.0) { return 0.0; }
        s = min(s, 8.0 * gap / d);
        d *= 1.45;
    }
    return clamp(s, 0.0, 1.0);
}

// Water surface height (bilinear over the wet texels only, so a dry neighbour never drags the
// surface down); the flat sea level, if any, wins. ≤ DRY where no water is near.
fn water_lin(uv: vec2<f32>) -> f32 {
    if (t.place.w < 0.5) { return t.params.z; }
    let dims = vec2<f32>(textureDimensions(water_tex));
    let p = uv * dims - 0.5;
    let p0 = floor(p);
    let f = p - p0;
    let i0 = vec2<i32>(clamp(p0, vec2<f32>(0.0), dims - 1.0));
    let i1 = vec2<i32>(clamp(p0 + 1.0, vec2<f32>(0.0), dims - 1.0));
    let v = vec4<f32>(
        textureLoad(water_tex, vec2<i32>(i0.x, i0.y), 0).r,
        textureLoad(water_tex, vec2<i32>(i1.x, i0.y), 0).r,
        textureLoad(water_tex, vec2<i32>(i0.x, i1.y), 0).r,
        textureLoad(water_tex, vec2<i32>(i1.x, i1.y), 0).r,
    );
    let wts = vec4<f32>((1.0 - f.x) * (1.0 - f.y), f.x * (1.0 - f.y), (1.0 - f.x) * f.y, f.x * f.y);
    let wet = select(vec4<f32>(0.0), vec4<f32>(1.0), v > vec4<f32>(DRY));
    let wv = select(vec4<f32>(0.0), v, v > vec4<f32>(DRY));
    var level = -1.0e9;
    let sw = dot(wts, wet);
    if (sw > 1e-6) {
        level = dot(wts * wet, wv) / sw;
    } else {
        let n = dot(wet, vec4<f32>(1.0));
        if (n > 0.0) { level = dot(wv, vec4<f32>(1.0)) / n; }
    }
    return max(level, t.params.z);
}

// ---------- terrain ----------

@vertex
fn vs_main(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> VsOut {
    let uv = grid_uv(vi, ii);
    return vertex_out(uv, height_lin(uv) * t.place.z);
}

fn hash2(p: vec2<f32>) -> f32 {
    let q = fract(p * vec2<f32>(0.1031, 0.1030));
    let r = q + dot(q, q.yx + 33.33);
    return fract((r.x + r.y) * r.x);
}

// Value noise, used only to break up flat colour.
fn vnoise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let s = f * f * (3.0 - 2.0 * f);
    let a = hash2(i);
    let b = hash2(i + vec2<f32>(1.0, 0.0));
    let c = hash2(i + vec2<f32>(0.0, 1.0));
    let d = hash2(i + vec2<f32>(1.0, 1.0));
    return mix(mix(a, b, s.x), mix(c, d, s.x), s.y);
}

// Triplanar weights from a surface normal: |n|^4 normalised, with faces under 2 % faded out
// rather than cut. On flat ground this is exactly (0, 1, 0), so top-down results are unchanged.
fn tri_weights(n: vec3<f32>) -> vec3<f32> {
    var w = pow(abs(n), vec3<f32>(4.0));
    w = w / (w.x + w.y + w.z);
    w = max(w - 0.02, vec3<f32>(0.0));
    return w / (w.x + w.y + w.z);
}

// Value noise projected from above and, on steep faces only, from the two sides, so noise on
// a cliff is not stretched into vertical streaks. The side samples are skipped where their
// weight is negligible, so flat ground costs one lookup as before.
fn tri_noise(p: vec3<f32>, n: vec3<f32>, scale: f32) -> f32 {
    let w = tri_weights(n);
    var v = w.y * vnoise(p.xz * scale);
    if (w.x > 0.001) { v += w.x * vnoise(vec2<f32>(p.z, p.y) * scale); }
    if (w.z > 0.001) { v += w.z * vnoise(vec2<f32>(p.x, p.y) * scale); }
    return v;
}

struct Biome {
    low: vec3<f32>,    // flat, low ground (grass / sand / ash)
    mid: vec3<f32>,    // dry upland
    scree: vec3<f32>,
    rock: vec3<f32>,
    dark: vec3<f32>,   // wet / shaded rock
    snow_line: f32,    // metres; <= -1e8 disables snow
};

fn biome(id: u32, hmin: f32, hmax: f32) -> Biome {
    var b: Biome;
    let span = max(hmax - hmin, 1.0);
    switch id {
        case 1u: { // alpine
            b.low = vec3<f32>(0.30, 0.38, 0.17);
            b.mid = vec3<f32>(0.47, 0.42, 0.26);
            b.scree = vec3<f32>(0.50, 0.47, 0.43);
            b.rock = vec3<f32>(0.36, 0.33, 0.30);
            b.dark = vec3<f32>(0.20, 0.19, 0.18);
            b.snow_line = hmin + span * 0.74;
        }
        case 2u: { // desert
            b.low = vec3<f32>(0.78, 0.66, 0.46);
            b.mid = vec3<f32>(0.70, 0.50, 0.32);
            b.scree = vec3<f32>(0.62, 0.42, 0.28);
            b.rock = vec3<f32>(0.55, 0.30, 0.19);
            b.dark = vec3<f32>(0.33, 0.20, 0.14);
            b.snow_line = -1e9;
        }
        case 3u: { // volcanic
            b.low = vec3<f32>(0.26, 0.30, 0.16);
            b.mid = vec3<f32>(0.30, 0.26, 0.20);
            b.scree = vec3<f32>(0.22, 0.20, 0.18);
            b.rock = vec3<f32>(0.15, 0.13, 0.12);
            b.dark = vec3<f32>(0.08, 0.07, 0.07);
            b.snow_line = -1e9;
        }
        case 4u: { // arctic
            b.low = vec3<f32>(0.55, 0.58, 0.60);
            b.mid = vec3<f32>(0.45, 0.45, 0.44);
            b.scree = vec3<f32>(0.40, 0.40, 0.40);
            b.rock = vec3<f32>(0.28, 0.27, 0.27);
            b.dark = vec3<f32>(0.15, 0.15, 0.16);
            b.snow_line = hmin + span * 0.15;
        }
        default: { // temperate
            b.low = vec3<f32>(0.24, 0.36, 0.14);
            b.mid = vec3<f32>(0.45, 0.42, 0.22);
            b.scree = vec3<f32>(0.47, 0.44, 0.38);
            b.rock = vec3<f32>(0.34, 0.31, 0.28);
            b.dark = vec3<f32>(0.19, 0.18, 0.17);
            b.snow_line = -1e9;
        }
    }
    if (t.look.y > -1e8) { b.snow_line = t.look.y; }
    // Palette entries are sRGB; light in linear.
    b.low = srgb_decode(b.low);
    b.mid = srgb_decode(b.mid);
    b.scree = srgb_decode(b.scree);
    b.rock = srgb_decode(b.rock);
    b.dark = srgb_decode(b.dark);
    return b;
}

fn surface_albedo(h: f32, n: vec3<f32>, ao: f32, hollow: f32, wp: vec3<f32>) -> vec3<f32> {
    let b = biome(u32(t.look.x), t.extent.z, t.extent.w);
    let slope = acos(clamp(n.y, 0.0, 1.0));
    let tt = clamp((h - t.extent.z) / max(t.extent.w - t.extent.z, 1.0), 0.0, 1.0);
    let n1 = tri_noise(wp, n, 0.004) * 0.6 + tri_noise(wp, n, 0.02) * 0.4;
    // Flats: low colour grading to the dry upland with height, broken by noise.
    var c = mix(b.low, b.mid, smoothstep(0.15, 0.75, tt + (n1 - 0.5) * 0.18));
    c = mix(c, b.scree, smoothstep(0.42, 0.62, slope + (n1 - 0.5) * 0.15));   // ~24°..36°
    c = mix(c, b.rock, smoothstep(0.60, 0.85, slope));                        // ~34°..49°
    c = mix(c, b.dark, (1.0 - ao) * 0.6);
    // Snow (the Surface Colour node's snow_cover): bare ground near the line, then snow lower
    // on shaded faces and in hollows, patchy below the line, a crisp edge, shed by steep rock.
    if (b.snow_line > -1e8) {
        c = mix(c, b.scree, smoothstep(b.snow_line - 300.0, b.snow_line - 50.0, h) * 0.7);
        c = mix(c, srgb_decode(vec3<f32>(0.90, 0.92, 0.96)), snow_cover(h, n, slope, hollow, wp, b.snow_line));
    }
    return c * (0.9 + 0.2 * tri_noise(wp, n, 0.08));
}

// `hollow`: how far the ground lies below the mean of its surroundings 60 m away (metres,
// baked with the AO).
fn snow_cover(h: f32, n: vec3<f32>, slope: f32, hollow: f32, wp: vec3<f32>, snow_line: f32) -> f32 {
    // Facing north (towards -z, the map's -y): about sin(slope).
    let north = -n.z;
    let q = wp.xz;
    let patches = vnoise(q / 700.0) * 0.5 + vnoise(q / 180.0 + 3.1) * 0.3 + vnoise(q / 45.0 + 7.7) * 0.2;
    let line = snow_line - max(north, 0.0) * 300.0 + max(-north, 0.0) * 60.0
        - hollow * select(2.0, 4.0, hollow > 0.0)
        + 40.0 - 220.0 * clamp(patches, 0.0, 1.0);
    let lies = smoothstep(line - 6.0, line + 6.0, h);
    let steepest = 0.62 + 0.15 * smoothstep(0.0, 500.0, h - line);
    let fine = (vnoise(q / 25.0 + 1.3) - 0.5) * 0.12;
    return lies * (1.0 - smoothstep(steepest, steepest + 0.1, slope + fine));
}

// ---------- textured material ----------

struct Surface {
    albedo: vec3<f32>,
    normal: vec3<f32>,
    roughness: f32,
};

fn layer_weight(uv: vec2<f32>, k: u32) -> f32 {
    let s = textureSampleLevel(weights_tex, csamp, uv, i32(k / 4u), 0.0);
    return s[k % 4u];
}

fn luma(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

// One tiling of one layer, sampled triplanar.
struct TileSample {
    albedo: vec3<f32>,
    pert: vec3<f32>,   // world-space tilt from the normal map
    rough: f32,
};

// Sample layer `k` tiled every 1 / inv_t metres. Coordinates are taken relative to the camera
// (`r`) plus the camera's own position within one tile (`off` = fract(eye / tiling), worked out
// in double precision on the CPU from the eye's world position), so fine tilings stay sharp and
// still on large maps while remaining anchored to the world. Normals are DirectX convention:
// decoded green points along +v, which is +z from above and down the face on the sides, so no
// flip is needed.
fn tile_sample(k: u32, inv_t: f32, off: vec3<f32>, r: vec3<f32>, bp: vec3<f32>,
               gx3: vec3<f32>, gy3: vec3<f32>, flags: u32, has_alb: bool) -> TileSample {
    // flags: 1 = normal, 2 = roughness (the caller clears what it does not want).
    var o: TileSample;
    o.albedo = vec3<f32>(0.0);
    o.pert = vec3<f32>(0.0);
    o.rough = 0.0;
    for (var j = 0u; j < 3u; j++) {
        let b = bp[j];
        if (b <= 0.0) { continue; }
        var c: vec2<f32>; var co: vec2<f32>; var gx: vec2<f32>; var gy: vec2<f32>;
        var tn: vec3<f32>; var bt: vec3<f32>;
        if (j == 1u) {
            c = r.xz; co = off.xz; gx = gx3.xz; gy = gy3.xz;
            tn = vec3<f32>(1.0, 0.0, 0.0); bt = vec3<f32>(0.0, 0.0, 1.0);
        } else if (j == 0u) {
            c = vec2<f32>(r.z, -r.y); co = vec2<f32>(off.z, -off.y);
            gx = vec2<f32>(gx3.z, -gx3.y); gy = vec2<f32>(gy3.z, -gy3.y);
            tn = vec3<f32>(0.0, 0.0, 1.0); bt = vec3<f32>(0.0, -1.0, 0.0);
        } else {
            c = vec2<f32>(r.x, -r.y); co = vec2<f32>(off.x, -off.y);
            gx = vec2<f32>(gx3.x, -gx3.y); gy = vec2<f32>(gy3.x, -gy3.y);
            tn = vec3<f32>(1.0, 0.0, 0.0); bt = vec3<f32>(0.0, -1.0, 0.0);
        }
        let st = c * inv_t + co;
        let sx = gx * inv_t;
        let sy = gy * inv_t;
        if (has_alb) {
            o.albedo += b * textureSampleGrad(albedo_arr, msamp, st, i32(k), sx, sy).rgb;
        }
        if ((flags & 1u) != 0u) {
            let nxy = textureSampleGrad(normal_arr, msamp, st, i32(k), sx, sy).rg * 2.0 - 1.0;
            o.pert += b * (tn * nxy.x + bt * nxy.y);
        }
        if ((flags & 2u) != 0u) {
            o.rough += b * textureSampleGrad(rough_arr, msamp, st, i32(k), sx, sy).r;
        }
    }
    return o;
}

// Each layer's textures, as the Unreal material draws them: projected from above, and for a
// triplanar layer also from the sides so cliffs are not smeared. Explicit gradients keep mips
// and seams right inside the per-layer branches. Colour and normal also sample a far tiling,
// faded in linearly from Far Start to Far End camera distance; roughness uses the near tiling
// only. The blend gets a world-anchored brightness variation (Macro Size, Macro Strength), so
// repeats do not read as a grid.
fn material_surface(wp: vec3<f32>, r: vec3<f32>, ng: vec3<f32>, uv: vec2<f32>, gx3: vec3<f32>, gy3: vec3<f32>) -> Surface {
    let count = min(u32(mat.info.x), 8u);
    // Triplanar weights (|n|⁴), with faces under 2 % faded out rather than cut, renormalised.
    let tri = tri_weights(ng);
    let far = clamp((length(r) - mat.dist.x) / max(mat.dist.y - mat.dist.x, 1.0), 0.0, 1.0);
    var w: array<f32, 8>;
    var alb: array<vec3<f32>, 8>;
    var pert: array<vec3<f32>, 8>;
    var rgh: array<f32, 8>;
    var hgt: array<f32, 8>;
    for (var k = 0u; k < count; k++) {
        let wk = layer_weight(uv, k);
        w[k] = wk;
        alb[k] = vec3<f32>(0.0);
        pert[k] = vec3<f32>(0.0);
        rgh[k] = 1.0;
        hgt[k] = 0.5;
        if (wk <= 0.001) { continue; }
        let l = mat.layers[k];
        let inv_t = l.tint_tiling.w;
        let flags = u32(l.params.w);
        let has_alb = l.mean.w > 0.5;
        let has_rgh = (flags & 2u) != 0u;
        let bp = select(vec3<f32>(0.0, 1.0, 0.0), tri, (flags & 4u) != 0u);
        var s: TileSample;
        s.albedo = vec3<f32>(0.0);
        s.pert = vec3<f32>(0.0);
        s.rough = 0.0;
        // Near tiling: colour and normal while it still shows, roughness always.
        let near_shows = far < 0.999;
        let near_flags = select(flags & 2u, flags & 3u, near_shows);
        if (near_flags != 0u || (near_shows && has_alb)) {
            let n = tile_sample(k, inv_t, l.off_near.xyz, r, bp, gx3, gy3, near_flags, has_alb && near_shows);
            s.albedo += n.albedo * (1.0 - far);
            s.pert += n.pert * (1.0 - far);
            s.rough = n.rough;
        }
        if (far > 0.001) {
            let f = tile_sample(k, l.off_far.w, l.off_far.xyz, r, bp, gx3, gy3, flags & 1u, has_alb);
            s.albedo += f.albedo * far;
            s.pert += f.pert * far;
        }
        if (has_alb) {
            alb[k] = s.albedo * l.tint_tiling.rgb;
            hgt[k] = luma(s.albedo);
        } else {
            alb[k] = l.mean.rgb;
        }
        pert[k] = s.pert;
        // Without a roughness map Unreal uses 0.85 × the layer's roughness.
        rgh[k] = clamp(select(0.85, s.rough, has_rgh) * l.params.x, 0.03, 1.0);
    }
    // Height blend (blend_weights in material.rs): only when a height-blend layer shows here.
    var sharp = -1.0;
    for (var k = 0u; k < count; k++) {
        if (w[k] > 0.001 && mat.layers[k].params.y > 0.5) {
            sharp = max(sharp, mat.layers[k].params.z);
        }
    }
    if (sharp >= 0.0) {
        var score: array<f32, 8>;
        var top = -1e9;
        for (var k = 0u; k < count; k++) {
            let h = select(0.5, hgt[k], mat.layers[k].params.y > 0.5);
            score[k] = w[k] + (h - 0.5) * 0.5;
            if (w[k] > 0.001) { top = max(top, score[k]); }
        }
        let band = mix(0.5, 0.04, clamp(sharp, 0.0, 1.0));
        var sum = 0.0;
        for (var k = 0u; k < count; k++) {
            let b = select(0.0, max(score[k] - top + band, 0.0), w[k] > 0.001);
            w[k] = b;
            sum += b;
        }
        for (var k = 0u; k < count; k++) {
            w[k] = w[k] / max(sum, 1e-6);
        }
    }
    var s: Surface;
    s.albedo = vec3<f32>(0.0);
    var dn = vec3<f32>(0.0);
    s.roughness = 0.0;
    var total = 0.0;
    for (var k = 0u; k < count; k++) {
        s.albedo += w[k] * alb[k];
        dn += w[k] * pert[k];
        s.roughness += w[k] * rgh[k];
        total += w[k];
    }
    let inv = 1.0 / max(total, 1e-6);
    s.albedo *= inv * macro_variation(wp, ng);
    s.roughness *= inv;
    dn *= inv;
    // Tilt the terrain normal by the texture's slope, within the surface's own plane.
    s.normal = normalize(ng + (dn - ng * dot(dn, ng)));
    return s;
}

// Brightness multiplier 1 ± Macro Strength from value noise on a Macro Size lattice, anchored
// to the world.
fn macro_variation(wp: vec3<f32>, n: vec3<f32>) -> f32 {
    return 1.0 + mat.dist.w * (tri_noise(wp, n, 1.0 / max(mat.dist.z, 1.0)) * 2.0 - 1.0);
}

// Sun specular for the textured preview (GGX, F0 = 0.04 as for rock and soil).
fn sun_specular(n: vec3<f32>, v: vec3<f32>, l: vec3<f32>, roughness: f32) -> f32 {
    let ndl = max(dot(n, l), 0.0);
    let ndv = max(dot(n, v), 1e-3);
    if (ndl <= 0.0) { return 0.0; }
    let h = normalize(l + v);
    let a = max(roughness * roughness, 0.002);
    let a2 = a * a;
    let ndh = max(dot(n, h), 0.0);
    let d = ndh * ndh * (a2 - 1.0) + 1.0;
    let dist = a2 / (3.14159 * d * d);
    let k = a * 0.5;
    let g = (ndl / (ndl * (1.0 - k) + k)) * (ndv / (ndv * (1.0 - k) + k));
    let f = 0.04 + 0.96 * pow(1.0 - max(dot(h, v), 0.0), 5.0);
    return dist * g * f / (4.0 * ndv);
}

@fragment
fn fs_main(i: VsOut) -> @location(0) vec4<f32> {
    return shade(i);
}

// The terrain where no finer ring draws instead.
@fragment
fn fs_clip(i: VsOut) -> @location(0) vec4<f32> {
    if (all(i.uv > i.hole.xy) && all(i.uv < i.hole.zw)) { discard; }
    return shade(i);
}

fn shade(i: VsOut) -> vec4<f32> {
    let ex = t.place.z;
    // Drawn slopes along x and z, from the baked slope texture: central differences of the
    // bilinear height, filtered, so the shading is smooth across the mesh's facets.
    let sl = textureSample(slope_tex, csamp, i.uv).rg * ex;
    var dx = sl.x;
    var dy = sl.y;
    let h = height_lin(i.uv);
    let wp = world_pos(i.world);
    let dist = length(i.rel);
    // The editor's bumps below grow with the ground's own slope.
    let g0 = sqrt(dx * dx + dy * dy);
    // Ground level: the micro-relief's own slope, plus its finer octaves as detail normals,
    // each faded by the pixel's footprint before it would alias.
    let ddx_p = dpdx(i.rel);
    let ddy_p = dpdy(i.rel);
    let amp = micro_amp(dist, i.uv);
    // The micro-relief's tilt, kept apart: it lights the ground but never chooses its colour
    // (colour by slope flips at its thresholds, which drew streaks along every channel).
    var mdx = 0.0;
    var mdy = 0.0;
    if (amp > 0.0) {
        // The pixel's footprint on the ground, from distance and viewing angle against the
        // smooth ground normal: continuous across the mesh's triangles (screen derivatives
        // jump at every triangle edge, and so would the octaves faded by them).
        let n0 = normalize(vec3<f32>(-sl.x, 1.0, -sl.y));
        let facing = max(abs(dot(n0, i.rel)) / max(dist, 1e-3), 0.15);
        let fp = dist * PIXEL_ANGLE / facing;
        let e = 0.05;
        let q0 = wp.xz;
        let mx = micro_geo(q0 + vec2<f32>(e, 0.0), dist) + micro_fine(q0 + vec2<f32>(e, 0.0), fp)
            - micro_geo(q0 - vec2<f32>(e, 0.0), dist) - micro_fine(q0 - vec2<f32>(e, 0.0), fp);
        let mz = micro_geo(q0 + vec2<f32>(0.0, e), dist) + micro_fine(q0 + vec2<f32>(0.0, e), fp)
            - micro_geo(q0 - vec2<f32>(0.0, e), dist) - micro_fine(q0 - vec2<f32>(0.0, e), fp);
        mdx = mx / (2.0 * e) * amp;
        mdy = mz / (2.0 * e) * amp;
    }
    // Micro-relief: procedural bump that grows with slope, so rock faces read as rock at any
    // heightmap resolution while plains stay smooth.
    let rough = smoothstep(0.25, 1.0, g0) * 0.35 + 0.02;
    let e = 1.5;
    let q = wp.xz;
    let b1 = (vnoise((q + vec2<f32>(e, 0.0)) * 0.12) - vnoise((q - vec2<f32>(e, 0.0)) * 0.12)) / (2.0 * e);
    let b2 = (vnoise((q + vec2<f32>(0.0, e)) * 0.12) - vnoise((q - vec2<f32>(0.0, e)) * 0.12)) / (2.0 * e);
    let c1 = (vnoise((q + vec2<f32>(e, 0.0)) * 0.035) - vnoise((q - vec2<f32>(e, 0.0)) * 0.035)) / (2.0 * e);
    let c2 = (vnoise((q + vec2<f32>(0.0, e)) * 0.035) - vnoise((q - vec2<f32>(0.0, e)) * 0.035)) / (2.0 * e);
    dx += (b1 * 2.5 + c1 * 6.0) * rough;
    dy += (b2 * 2.5 + c2 * 6.0) * rough;
    // `n_look` picks colours and textures; `n` (with the micro-relief) is lit.
    let n_look = normalize(vec3<f32>(-dx, 1.0, -dy));
    let n = normalize(vec3<f32>(-(dx + mdx), 1.0, -(dy + mdy)));
    let sun = sun_dir();
    let ao_h = textureSample(ao_tex, csamp, i.uv);
    let ao = select(1.0, ao_h.r, t.look.w > 0.5);
    let hollow = (ao_h.g * 2.0 - 1.0) * HOLLOW_RANGE_M;
    var shadow = textureSample(shadow_tex, csamp, i.uv).r;
    // Ground level, near the eye: a sharper shadow marched per pixel.
    if (t.detail.y > 0.5 && dist < 400.0 && shadow > 0.0) {
        let near = near_shadow(i.uv, n);
        shadow = min(shadow, mix(near, 1.0, smoothstep(250.0, 400.0, dist)));
    }

    var albedo: vec3<f32>;
    // Shading normal: the terrain's, tilted by the material's normal maps when textured.
    var ns = n;
    var roughness = 1.0;
    let textured = mat.info.y > 0.5;
    if (textured) {
        let s = material_surface(wp, i.rel, n_look, i.uv, ddx_p, ddy_p);
        albedo = s.albedo;
        ns = normalize(s.normal + (n - n_look));
        roughness = s.roughness;
    } else if (t.params.w > 0.5) {
        // An sRGB texture: the sampler hands back linear colour.
        albedo = textureSample(colour_tex, csamp, i.uv).rgb;
    } else {
        albedo = surface_albedo(h, n_look, ao, hollow, wp);
    }
    // Steep faces: the colour texture is stretched over the cliff, so break it up with
    // horizontal bedding bands and 3-D grain keyed to height. This is what stops cliffs
    // looking brushed. Real textures are projected onto cliffs from the side instead.
    if (!textured) {
        let steep = smoothstep(0.55, 1.1, acos(clamp(n_look.y, 0.0, 1.0)));
        // The bands are bent by slow warps, so they dip and wander from face to face and
        // their spacing changes, never ruler-straight lines repeated over every ridge; and
        // each set fades where one band would be under about three pixels tall, before it
        // aliases into fine stripes and swirls.
        let hb = h + (vnoise(wp.xz * 0.0021) - 0.5) * 70.0
                   + (vnoise(wp.xz * 0.0093 + vec2<f32>(7.3, 1.9)) - 0.5) * 16.0;
        let n0b = normalize(vec3<f32>(-sl.x, 1.0, -sl.y));
        let facing_b = max(abs(dot(n0b, i.rel)) / max(dist, 1e-3), 0.15);
        // Metres of height a pixel spans on this face.
        let px_h = dist * PIXEL_ANGLE / facing_b * g0 / sqrt(1.0 + g0 * g0);
        let fade_c = 1.0 - smoothstep(0.1, 0.3, px_h * 0.11);
        let fade_f = 1.0 - smoothstep(0.1, 0.3, px_h * 0.35);
        let band = 0.5
            + (vnoise(vec2<f32>(hb * 0.11 + vnoise(wp.xz * 0.003) * 1.7, (wp.x + wp.z) * 0.006)) - 0.5) * 0.5 * fade_c
            + (vnoise(vec2<f32>(hb * 0.35, (wp.x - wp.z) * 0.02)) - 0.5) * 0.5 * fade_f;
        let grain = tri_noise(wp, n_look, 0.09);
        // Bedding shows in patches, not everywhere, or every cliff reads as brushed metal.
        let bedding = smoothstep(0.35, 0.75, vnoise(wp.xz * 0.0025 + vec2<f32>(h * 0.001, 0.0)));
        let tone = 1.0 + ((band - 0.5) * 0.55 * bedding + (grain - 0.5) * 0.3);
        albedo = albedo * mix(1.0, tone, steep);
    }

    let ndl = max(dot(n, sun), 0.0);
    let ndl_s = max(dot(ns, sun), 0.0);
    let sun_col = atmos.sun_colour.rgb;
    // Sky light reaches gullies and lee faces only through the sky they see (the AO texture's
    // openness, already weighted towards the horizon).
    var col = albedo * (sun_col * ndl_s * shadow + ambient_light(ns, ao));
    // The floor of a deep valley in shadow is lit by its sunlit walls, rock and snow: more
    // fill where the ground sees little sky and no sun, so a shaded forest reads dark green,
    // not black. Sunlit ground keeps its look.
    let in_shade = 1.0 - clamp(ndl_s * shadow * 3.0, 0.0, 1.0);
    let wall_fill = sun_col * max(sun.y, 0.0) * BOUNCE_ALBEDO * 0.8 * (1.0 - ao) * in_shade;
    col += albedo * wall_fill * clamp(ns.y, 0.0, 1.0);
    if (textured) {
        let v = normalize(-i.rel);
        col += sun_col * shadow * sun_specular(ns, v, sun, roughness);
    }

    let overlay = u32(t.params.x);
    if (overlay == 1u) {
        let s = atan(sqrt(dx * dx + dy * dy)) / 1.5708;
        col = mix(col, vec3<f32>(1.0, 0.2, 0.1), clamp(s * 1.3, 0.0, 1.0) * 0.8);
    } else if (overlay == 2u && t.look.z > 0.5) {
        // The Mask view shows the mask itself in grey, white = 1 and black = 0, as display
        // values (no tone map or fog; the water pass is not drawn in this view), lit just
        // enough that the land's shape reads.
        let m = clamp(textureSample(mask_tex, samp, i.uv).r, 0.0, 1.0);
        let light = 0.65 + 0.35 * clamp(ndl * shadow * 0.85 + 0.15 * ao, 0.0, 1.0);
        return vec4<f32>(display_out(vec3<f32>((0.04 + 0.96 * m) * light)), 1.0);
    } else if (overlay == 3u) {
        col = vec3<f32>(0.9) * (ndl * shadow * 0.85 + 0.15 * ao);
    }
    if (t.params.y > 0.0) {
        let f = fract(h / t.params.y);
        let wline = fwidth(h / t.params.y) * 1.5;
        let line = 1.0 - smoothstep(0.0, wline, min(f, 1.0 - f));
        col = mix(col, vec3<f32>(0.08, 0.08, 0.08), line * 0.6);
    }
    // Under water: seen through the water's depth (real metres); the water pass draws the
    // surface's reflection and surf on top.
    let wl = water_lin(i.uv);
    if (h < wl) {
        col = through_water(col, wl - h);
    }
    col = apply_fog(col, i.rel);
    return vec4<f32>(to_output(col), 1.0);
}

// ---------- water ----------
//
// The bottom shows through clear shallows and fades into the water's own colour with depth
// (Beer–Lambert, down and back up): an atoll's sandy lagoon reads pale turquoise, the ocean
// beyond it deep blue, an estuary's mud brown within a metre. Per channel, water the colour of
// `t.water` lets that colour through furthest. Clarity is the depth where the bottom fades out.

fn water_extinction() -> vec3<f32> {
    let c = t.water.rgb;
    let m = max(max(c.r, c.g), max(c.b, 1e-4));
    // Strongly selective, as real water is: clear blue water takes the red out within a few
    // metres while blue goes on, so a sandy floor reads turquoise.
    return (1.7 / max(t.water.w, 0.05)) * (1.7 - 1.3 * c / m);
}

// Light scattered back out of deep water.
fn water_body() -> vec3<f32> {
    return t.water.rgb * (atmos.sun_colour.rgb * max(sun_dir().y, 0.0) + ambient_light(vec3<f32>(0.0, 1.0, 0.0), 1.0));
}

// Lit ground `col` seen from above through `depth` metres of water.
fn through_water(col: vec3<f32>, depth: f32) -> vec3<f32> {
    let tr = exp(-water_extinction() * depth * 2.0);
    return col * tr + water_body() * (1.0 - tr);
}

// Surf on the shore at `depth` metres: the swash at the water's edge and a line of breakers
// further out, broken into streaks. Calm water keeps only a thin edge.
fn surf_foam(depth: f32, q: vec2<f32>) -> f32 {
    let s = t.shore.x;
    let band = 0.3 + 2.2 * s;
    let streak = vnoise(q * 0.06) * 0.55 + vnoise(q * 0.23 + vec2<f32>(5.1, 2.3)) * 0.45;
    let swash = 1.0 - smoothstep(0.0, band * 0.5, depth);
    let x = (depth - band) / (0.35 * band);
    let breaker = exp(-x * x) * s;
    let f = max(swash * 0.9, breaker * 0.8) * smoothstep(0.3, 0.7, streak + swash * 0.3);
    return clamp(f, 0.0, 1.0) * (0.35 + 0.65 * s);
}

// ---------- the water's surface ----------

// The surface: wet vertices at their level, dry ones on the ground, so the triangles always
// cover the shore; each fragment then decides from the level itself whether it is water.
@vertex
fn vs_water(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> VsOut {
    let uv = grid_uv(vi, ii);
    let wl = water_lin(uv);
    let ground = height_lin(uv);
    return vertex_out(uv, select(ground, max(wl, ground), wl > DRY) * t.place.z);
}

@fragment
fn fs_water(i: VsOut) -> @location(0) vec4<f32> {
    // Water where the level stands above the ground: the shore follows the ground's contour
    // at the level, not the cells. Depth in real metres, whatever the exaggeration.
    let level = water_lin(i.uv);
    let depth = level - height_lin(i.uv);
    if (level <= DRY || depth <= 0.0) { discard; }
    let sun = sun_dir();
    let v = normalize(-i.rel);
    let wp = world_pos(i.world);
    // Small ripples via noise-perturbed normal.
    let r = vnoise(wp.xz * 0.05) - 0.5;
    let n = normalize(vec3<f32>(r * 0.06, 1.0, (vnoise(wp.xz * 0.05 + 7.3) - 0.5) * 0.06));
    // The terrain pass already drew the bottom seen through the water; the surface adds the
    // sky's reflection, the sun's glint and the surf, as coverage over it.
    // Murky water (an estuary, a silty river) still reads as water: a stronger reflection
    // and a broad sheen of the sun over its opaque body.
    let murk = 1.0 - smoothstep(1.0, 6.0, t.water.w);
    let fres = mix(0.02, 0.06, murk) + 0.98 * pow(1.0 - max(dot(n, v), 0.0), 5.0);
    let refl = reflect(-v, n);
    let sky = sky_colour(vec3<f32>(refl.x, abs(refl.y), refl.z));
    let sheen = pow(max(dot(refl, sun), 0.0), 12.0) * 0.18 * murk;
    let glint = atmos.sun_colour.rgb * (pow(max(dot(refl, sun), 0.0), 200.0) * 0.65 + sheen);
    let foam = surf_foam(depth, wp.xz);
    let foam_col = (atmos.sun_colour.rgb * max(sun.y, 0.0) + ambient_light(vec3<f32>(0.0, 1.0, 0.0), 1.0)) * 0.8;
    let a = clamp(fres + foam + luma(glint), 0.0, 1.0);
    if (a <= 1e-4) { discard; }
    var col = (sky * fres + glint + foam_col * foam) / a;
    col = apply_fog(col, i.rel);
    return vec4<f32>(to_output(col), a);
}

// ---------- beyond the map ----------
//
// Seen in perspective, the map does not float on a void: flat ground at the border's low
// height (or the sea, where the border is under water) runs out to the horizon and fades into
// the haze, and the map's sides are drawn as dark cut faces down to it. The ground beyond
// takes the mean colour of the map's border cells, muted a little, so the map's extent stays
// readable, and fades into the haze with distance from the map.

// The colour of the ground beyond the map: the border's mean, a little darker and greyer.
fn beyond_albedo() -> vec3<f32> {
    var mean = biome(u32(t.look.x), t.extent.z, t.extent.w).low;
    if (t.edge_colour.w > 0.5) { mean = t.edge_colour.rgb; }
    return mix(mean, vec3<f32>(luma(mean)), 0.2) * 0.9;
}

// Deep, open water out to the horizon, seen along `dir`.
fn open_sea(dir: vec3<f32>) -> vec3<f32> {
    let v = -dir;
    let fres = 0.02 + 0.98 * pow(1.0 - max(v.y, 0.0), 5.0);
    let refl = vec3<f32>(dir.x, abs(dir.y), dir.z);
    let glint = atmos.sun_colour.rgb * pow(max(dot(refl, sun_dir()), 0.0), 200.0) * 0.65;
    return mix(water_body(), sky_colour(refl), fres) + glint;
}

struct PlaneOut {
    @location(0) colour: vec4<f32>,
    @builtin(frag_depth) depth: f32,
};

@fragment
fn fs_backdrop(i: SkyOut) -> PlaneOut {
    let dir = view_ray(i.ndc);
    let eye = view.eye.xyz;
    let y0 = t.shore.y * t.place.z;
    if (dir.y > -1e-6 || eye.y <= y0 || eye_under_water()) { discard; }
    let rel = dir * ((y0 - eye.y) / dir.y);
    let p = eye + rel;
    let size = t.extent.xy;
    // A ray that meets the plane's height over the map may still pass under the map's far
    // edge (where the map lies lower). Its depth is where it leaves the map, so any terrain
    // on the way wins and only the gap behind takes the ground beyond.
    var at = rel;
    if (p.x >= 0.0 && p.z >= 0.0 && p.x <= size.x && p.z <= size.y) {
        let d = vec2<f32>(dir.x, dir.z);
        let edge = select(-eye.xz, size - eye.xz, d > vec2<f32>(0.0));
        let ok = abs(d) > vec2<f32>(1e-9);
        let far = select(vec2<f32>(1e30), edge / select(vec2<f32>(1.0), d, ok), ok);
        at = dir * max(min(far.x, far.y), 0.0);
    }
    var o: PlaneOut;
    let clip = view.view_proj_rel * vec4<f32>(at, 1.0);
    o.depth = clamp(clip.z / clip.w, 0.0, 1.0);
    var col: vec3<f32>;
    if (t.shore.z > 0.5) {
        col = open_sea(dir);
    } else {
        let inside = clamp(p.xz, vec2<f32>(0.0), size);
        // Map widths out from the map's edge.
        let far = length(p.xz - inside) / max(size.x, size.y);
        let wp = world_pos(p);
        // Broad, soft patches only: finer noise aliases into stripes at grazing angles.
        let alb = beyond_albedo() * (0.92 + 0.16 * vnoise(wp.xz / 2500.0));
        let up = vec3<f32>(0.0, 1.0, 0.0);
        col = alb * (atmos.sun_colour.rgb * max(sun_dir().y, 0.0) + ambient_light(up, 1.0));
        // It fades into the haze away from the map, so it never reads as a slab.
        if (atmos.air.x > 0.5) {
            col = mix(fog_colour(dir), col, exp(-far * 2.5));
        }
    }
    o.colour = vec4<f32>(to_output(apply_fog(col, rel)), 1.0);
    return o;
}

// The map's four cut sides, from its border down to the ground beyond: per side, one quad per
// mesh cell along it, its top on the mesh's own edge vertices.
@vertex
fn vs_skirt(@builtin(vertex_index) vi: u32) -> VsOut {
    let n = t.grid.xy;
    let per_side = u32(max(n.x, n.y));
    let quad = vi / 6u;
    let side = quad / per_side;
    let k = quad % per_side;
    let cells = select(n.x, n.y, side == 1u || side == 3u);
    if (side > 3u || f32(k) >= cells) { return off_screen(); }
    let c = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0), vec2<f32>(0.0, 1.0),
    )[vi % 6u];
    let s = (f32(k) + c.x) / cells;
    var uv: vec2<f32>;
    switch side {
        case 0u: { uv = vec2<f32>(s, 0.0); }
        case 1u: { uv = vec2<f32>(1.0, s); }
        case 2u: { uv = vec2<f32>(s, 1.0); }
        default: { uv = vec2<f32>(0.0, s); }
    }
    let top = height_lin(uv) * t.place.z;
    let bottom = min(t.shore.y * t.place.z, top);
    return vertex_out(uv, select(top, bottom, c.y > 0.5));
}

@fragment
fn fs_skirt(i: VsOut) -> @location(0) vec4<f32> {
    let ex = max(t.place.z, 1e-3);
    // Metres below the border's top: older, darker rock lower down.
    let below = height_lin(i.uv) - i.world.y / ex;
    var nrm = vec3<f32>(1.0, 0.0, 0.0);
    if (i.uv.y < 1e-4) {
        nrm = vec3<f32>(0.0, 0.0, -1.0);
    } else if (i.uv.y > 1.0 - 1e-4) {
        nrm = vec3<f32>(0.0, 0.0, 1.0);
    } else if (i.uv.x < 1e-4) {
        nrm = vec3<f32>(-1.0, 0.0, 0.0);
    }
    let wp = world_pos(i.world);
    let grain = 0.85 + 0.3 * vnoise(vec2<f32>(wp.x + wp.z, wp.y * 4.0) * 0.02);
    let alb = beyond_albedo() * 0.6 * mix(1.0, 0.65, smoothstep(0.0, 300.0, below)) * grain;
    var col = alb * (atmos.sun_colour.rgb * max(dot(nrm, sun_dir()), 0.0) * 0.8 + ambient_light(nrm, 0.7));
    // Below the sea beyond the map, the side is seen through it.
    let h = i.world.y / ex;
    if (t.shore.z > 0.5 && h < t.shore.y) { col = through_water(col, t.shore.y - h); }
    return vec4<f32>(to_output(apply_fog(col, i.rel)), 1.0);
}

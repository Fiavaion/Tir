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
    // Ground level (Play here): ring count, ground detail on (0/1); then the angle one pixel
    // spans in perspective (radians, else 0) and the metres one pixel spans top-down (else 0).
    detail: vec4<f32>,
    // Ground level: the base mesh's hole (uv rect).
    base_hole: vec4<f32>,
    // Per ring: origin in ring cells (x, z), ring cells per mesh cell, unused; and the uv rect
    // the next finer ring draws instead (no hole for ring 0).
    rings: array<vec4<f32>, 8>,
    holes: array<vec4<f32>, 8>,
    water: vec4<f32>,        // deep water's colour (linear), depth its bottom fades out at (m)
    shore: vec4<f32>,        // surf (0..1), height of the ground beyond the map (m), it is sea (0/1), its depth at the map (m)
    edge_colour: vec4<f32>,  // mean colour of the map's border (linear), present (0/1)
    cover: vec4<f32>,        // tree crown width (m), the colour's alpha is the woods share (0/1),
                             // lifted_tex holds lifted crowns (0/1)
    sea_floor: vec4<f32>,    // mean colour of the border's wet cells (linear), present (0/1)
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
@group(1) @binding(10) var lifted_tex: texture_2d<f32>; // share under lifted crowns (t.cover.z)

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
    let a = lattice_hash(i) * 6.2831853;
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
    // Steps grow by 45% but never past two cells or a tenth of the way out: a step 100 m out
    // was 30 m long and hopped over rims, so whether a rim shaded the ground changed pixel to
    // pixel (teeth along the shadow's edge). It still reaches some 600 m, so far ridges keep
    // the soft shade they cast.
    let cell = min(t.extent.x / t.grid.x, t.extent.y / t.grid.y);
    for (var k = 0; k < 64; k++) {
        let q = start + l * d;
        let quv = vec2<f32>(q.x / t.extent.x, q.z / t.extent.y);
        if (any(quv < vec2<f32>(0.0)) || any(quv > vec2<f32>(1.0)) || q.y > t.extent.w * ex) { break; }
        let gap = q.y - height_lin(quv) * ex;
        if (gap < 0.0) { return 0.0; }
        s = min(s, 8.0 * gap / d);
        d += min(0.45 * d, max(2.0 * cell, 0.1 * d));
    }
    return clamp(s, 0.0, 1.0);
}

// Whether the sun reaches drawn point `p` on a wall of smooth normal `n` (1 = lit): a march
// towards the sun over the mesh's own triangles, steps growing from about a cell, softened
// by how near the ray passes the ground.
fn wall_shadow(p: vec3<f32>, n: vec3<f32>) -> f32 {
    let l = sun_dir();
    if (l.y <= 0.02) { return 1.0; }
    // A wall turned away from the sun is in its own shadow. Called lit, it let the face
    // detail's lean catch the sun in specks all over shaded walls; faded, so the turn
    // shows no line.
    let facing = smoothstep(-0.25, -0.05, dot(n, l));
    if (facing <= 0.0) { return 0.0; }
    let ex = t.place.z;
    let cell = min(t.extent.x / t.grid.x, t.extent.y / t.grid.y);
    let start = p + n * (0.5 * cell);
    let top = t.extent.w * ex;
    var s = 1.0;
    var d = cell;
    // Steps grow by a fifth, so 40 of them reach thousands of cells: a far peak's shadow
    // falls on the wall too.
    for (var k = 0; k < 40; k++) {
        let q = start + l * d;
        let quv = q.xz / t.extent.xy;
        if (q.y > top || any(quv < vec2<f32>(0.0)) || any(quv > vec2<f32>(1.0))) { break; }
        s = min(s, 8.0 * (q.y - mesh_height(quv) * ex) / d);
        if (s <= 0.0) { return 0.0; }
        d += max(0.75 * cell, 0.2 * d);
    }
    return clamp(s, 0.0, 1.0) * facing;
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

// A noise lattice corner's random value (0..1), from its whole-number coordinates `i`.
// The noises reach each corner from every cell around it (floor(p) + 1 in one, floor(p) in
// the next), and a float hash of `i` thousands of metres out turns the last-bit difference the
// compiler leaves between those two sums into a different value: the cells on either side of
// a lattice line disagreed about its corners and the noise jumped there, which the micro-relief
// and surface detail drew as thin bright and dark slivers. Hashed as integers (PCG2D: Jarzynski
// and Olano, "Hash Functions for GPU Rendering", JCGT 9(3), 2020) every cell agrees exactly.
fn lattice_hash(i: vec2<f32>) -> f32 {
    var v = bitcast<vec2<u32>>(vec2<i32>(round(i)));
    v = v * 1664525u + 1013904223u;
    v.x += v.y * 1664525u;
    v.y += v.x * 1664525u;
    v = v ^ (v >> vec2<u32>(16u));
    v.x += v.y * 1664525u;
    v.y += v.x * 1664525u;
    v = v ^ (v >> vec2<u32>(16u));
    return f32(v.x >> 8u) / 16777216.0;
}

fn hash2(p: vec2<f32>) -> f32 {
    let q = fract(p * vec2<f32>(0.1031, 0.1030));
    let r = q + dot(q, q.yx + 33.33);
    return fract((r.x + r.y) * r.x);
}

// ---------- surface detail ----------
//
// A photo of a landscape shows detail down to its pixels: tree crowns, boulders, rills,
// scree. The height field has none below its cells and the colour field is smooth within each
// cover, so the ground read flat. This adds it back as world-anchored gradient noise in
// octaves from DETAIL_FINEST_M up, each with the same slope, that shades the ground and tilts
// its lit normal. How strong depends on what the ground is: mottled crowns on dark vegetation,
// a stronger grain on steep rock, a little on soil and grass, hardly any on sand and snow.
// Each octave fades out before it is under about three pixels across, so it does not shimmer.
// It never chooses colours (colour by slope keeps the smooth normal).
//
// It is grain only: soft, round, with no direction of its own. Nothing here draws a line
// (creases, rills, streaks): the height field handed to Unreal has none of them, and lines
// drawn here ran straight along a few fixed axes over whole hillsides, which no land does.

const DETAIL_OCTAVES: u32 = 6u;
const DETAIL_FINEST_M: f32 = 2.5;
// Cycles per pixel over which an octave fades out (Nyquist is 0.5).
const DETAIL_FADE_START: f32 = 0.2;
const DETAIL_FADE_END: f32 = 0.42;
// RMS of one octave of gnoise_d: its value, and its derivative along one axis.
const DETAIL_RMS: vec2<f32> = vec2<f32>(0.22, 0.62);

// Gradient noise (as gnoise) and its derivative: (value, d/dx, d/dy).
fn gnoise_d(p: vec2<f32>) -> vec3<f32> {
    let i = floor(p);
    let f = p - i;
    let u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    let du = 30.0 * f * f * (f * (f - 2.0) + 1.0);
    let ga = fn_grad(i);
    let gb = fn_grad(i + vec2<f32>(1.0, 0.0));
    let gc = fn_grad(i + vec2<f32>(0.0, 1.0));
    let gd = fn_grad(i + vec2<f32>(1.0, 1.0));
    let va = dot(ga, f);
    let vb = dot(gb, f - vec2<f32>(1.0, 0.0));
    let vc = dot(gc, f - vec2<f32>(0.0, 1.0));
    let vd = dot(gd, f - vec2<f32>(1.0, 1.0));
    let k = va - vb - vc + vd;
    let v = va + u.x * (vb - va) + u.y * (vc - va) + u.x * u.y * k;
    let d = ga + u.x * (gb - ga) + u.y * (gc - ga) + u.x * u.y * (ga - gb - gc + gd)
        + du * (vec2<f32>(vb - va, vc - va) + u.yx * k);
    return vec3<f32>(v, d);
}

struct Detail {
    tone: f32,         // albedo multiplier
    slope: vec2<f32>,  // added rise per metre along x and z
};

// One octave of wind ripples across the fall line along axis `j` at wavelength `lambda`:
// smooth swells, long along the contour, as sand ripples and small dunes lie on a dune's back.
// Drawn along RIPPLE_AXES fixed axes (a line, not a direction, so a slope facing the other way
// uses the same swells) and blended between the two nearest the fall line, since turning the
// noise's own coordinates with the slope would swirl them.
const RIPPLE_AXES: f32 = 6.0;
const RIPPLE_STRETCH: f32 = 7.0;
const RIPPLE_FINEST_M: f32 = 5.0;
const RIPPLE_COARSEST_M: f32 = 80.0;
fn ripple_octave(q: vec2<f32>, j: f32, lambda: f32, k: u32) -> vec3<f32> {
    let phi = j * 3.14159265 / RIPPLE_AXES;
    let a = vec2<f32>(cos(phi), sin(phi));
    let b = vec2<f32>(-a.y, a.x);
    let p = vec2<f32>(dot(q, a) / lambda, dot(q, b) / (lambda * RIPPLE_STRETCH))
        + vec2<f32>(f32(k) * 3.37 + j * 5.9, j * 2.7);
    let n = gnoise_d(p);
    return vec3<f32>(n.x, n.y * a + n.z * b / RIPPLE_STRETCH);
}

// The detail at world point q (metres) for a pixel footprint of `fp` metres, on ground of
// `albedo` (linear) whose smooth slope is `fall` (rise per metre along x and z), `woods` of it
// under tree crowns (drawn by `canopy` instead).
fn surface_detail(q: vec2<f32>, fp: f32, albedo: vec3<f32>, fall: vec2<f32>, woods: f32) -> Detail {
    let grade = length(fall);
    // What the ground is, from its colour and slope.
    let steep = smoothstep(0.5, 1.0, grade);
    let sum = albedo.r + albedo.g + albedo.b + 1e-4;
    let green = smoothstep(0.02, 0.1, (albedo.g - max(albedo.r, albedo.b)) / sum);
    let lum = luma(albedo);
    let dark = 1.0 - smoothstep(0.03, 0.12, lum);
    // Loose dry sand lies smooth: hardly any crisp rock grain on its slip faces.
    let rock = steep * (1.0 - green) * mix(0.15, 1.0, atmos.air.z);
    let flat = 1.0 - steep;
    // Pale sand and then snow, on gentle ground.
    let pale = smoothstep(0.25, 0.45, lum) * flat;
    let snow = smoothstep(0.5, 0.7, lum) * flat;
    // Contrast (RMS) of the grain: albedo, and slope along each axis. Open grass and soil
    // are nearly even at these scales (a photo's fields are smooth); crowns, rock and scree
    // are not.
    var a = vec2<f32>(0.06, 0.05);
    a = mix(a, mix(vec2<f32>(0.03, 0.03), vec2<f32>(0.13, 0.06), dark), green);
    // Under crowns the canopy is the grain.
    a = mix(a, vec2<f32>(0.02, 0.02), woods);
    a = mix(a, vec2<f32>(0.16, 0.22), rock);
    a = mix(a, vec2<f32>(0.04, 0.03), pale);
    a = mix(a, vec2<f32>(0.02, 0.02), snow);
    // A dry sand sea: wind-laid sand is smooth, with ripples across the slope on the dunes'
    // backs and none on the slip faces.
    let sand = (1.0 - atmos.air.z) * (1.0 - green);
    a = mix(a, vec2<f32>(0.025, 0.012), sand);
    let ripple = sand * smoothstep(0.02, 0.1, grade) * (1.0 - smoothstep(0.42, 0.58, grade));
    // The fall line's axis, in steps of the ripple axes (0 ..< RIPPLE_AXES).
    let theta = atan2(fall.y, fall.x);
    let ax = fract(theta / 3.14159265 + 1.0) * RIPPLE_AXES;
    let j0 = floor(ax);
    let t1 = ax - j0;
    let j1 = select(j0 + 1.0, 0.0, j0 + 1.0 >= RIPPLE_AXES);
    let rw = vec2<f32>(1.0 - t1, t1) / sqrt((1.0 - t1) * (1.0 - t1) + t1 * t1);
    var tone = 0.0;
    var slope = vec2<f32>(0.0);
    var w2 = 0.0;
    var ripples = vec3<f32>(0.0);
    var wp2 = 0.0;
    var lambda = DETAIL_FINEST_M;
    for (var k = 0u; k < DETAIL_OCTAVES; k++) {
        let w = 1.0 - smoothstep(DETAIL_FADE_START, DETAIL_FADE_END, fp / lambda);
        w2 += w * w;
        if (w > 0.0) {
            // Each octave turned (golden angle) and shifted, so no direction or lattice repeats.
            let ang = f32(k) * 2.39996;
            let c = cos(ang);
            let s = sin(ang);
            let p = vec2<f32>(c * q.x - s * q.y, s * q.x + c * q.y) / lambda
                + vec2<f32>(f32(k) * 17.31, f32(k) * 5.13);
            let n = gnoise_d(p);
            // Height λ·noise(p): its slope is the noise's derivative turned back.
            tone += w * n.x;
            slope += w * vec2<f32>(c * n.y + s * n.z, -s * n.y + c * n.z);
            if (ripple > 0.0 && lambda >= RIPPLE_FINEST_M && lambda <= RIPPLE_COARSEST_M) {
                wp2 += w * w;
                ripples += w * (rw.x * ripple_octave(q, j0, lambda, k) + rw.y * ripple_octave(q, j1, lambda, k));
            }
        }
        lambda *= 2.0;
    }
    // A photo's contrast is much the same at every distance: whatever octaves still show
    // carry the whole of it (one octave's RMS is about DETAIL_RMS), fading only as the last
    // one does.
    let norm = min(sqrt(w2), 1.0) / max(sqrt(w2), 1e-4);
    var d: Detail;
    d.tone = max(1.0 + a.x * tone * norm / DETAIL_RMS.x, 0.25);
    d.slope = slope * norm * a.y / DETAIL_RMS.y;
    let pnorm = min(sqrt(wp2), 1.0) / max(sqrt(wp2), 1e-4) * ripple;
    d.tone = max(d.tone + 0.02 * ripples.x * pnorm / DETAIL_RMS.x, 0.25);
    d.slope += ripples.yz * pnorm * 0.11 / DETAIL_RMS.y;
    return d;
}

// ---------- tree canopy ----------
//
// Seen from a few hundred metres up or more, a wood is crowns: rounded tops lit on the sun's
// side, shade in the gaps between them and behind them, the odd taller tree standing out of
// the canopy with its shadow, and crowns of slightly different greens. The colour field says
// how much of each cell is under crowns (the Surface Colour node's woods share, in its alpha)
// and how wide a crown is (t.cover); the crowns are drawn here per pixel from the world
// position, so they stay put and come out the same at any resolution. They sit on a jittered
// grid one crown apart, and each stands or not by the woods share at its centre, so a wood's
// edge breaks into single trees and clumps instead of a soft blend. Where a crown spans less
// than about three pixels it fades to its average: darker than the colour field, since the
// gaps and shaded sides are still there, only unresolved. Groups of crowns, as rounded domes
// a few crowns and tens of crowns across, carry the texture on into the distance and fade in
// turn the same way. They are smooth, with no creases (the billowed noise they replace drew
// hair-thin creases that, foreshortened, read as squiggles), so the canopy grows calm with
// distance instead.
// Small woods among fields come lifted (their colour is already the wood seen from above):
// their crowns are drawn about that colour, and where they thin out the ground between them
// is open grass, not the shade of the floor.

// Tone of the floor between crowns, which sees little sky, against a crown's top.
const CANOPY_GAP_TONE: f32 = 0.4;
// Crowns per pixel over which single crowns fade to their average.
const CROWN_FADE_START: f32 = 0.14;
const CROWN_FADE_END: f32 = 0.34;
// Emergent trees: their grid spacing (in crowns), the share of its cells that hold one, and
// how far they stand above the canopy (in their own radii).
const EMERGENT_SPACING: f32 = 2.6;
const EMERGENT_KEEP: f32 = 0.3;
const EMERGENT_LIFT: f32 = 0.5;
// The average of the crowns once they are too small to see: ambient tone and the share of
// direct sun the canopy's surface catches (its own shaded sides and the shadows in it) at a
// high and at a low sun. Measured by drawing the crowns sharp and averaging them.
const CANOPY_FAR_TONE: f32 = 0.86;
const CANOPY_FAR_SUN_HIGH: f32 = 0.80;
const CANOPY_FAR_SUN_LOW: f32 = 0.72;
// Groups of crowns: the finest is clusters of branches half a crown apart as smooth domes
// (which hold still further off than the sharp crowns), each next level GROUP_STEP times
// wider; their relief (height against width) and tone contrast.
const GROUP_FINEST: f32 = 0.5;
const GROUP_STEP: f32 = 2.5;
const GROUP_LEVELS: u32 = 6u;
const GROUP_RELIEF: f32 = 0.15;
const GROUP_TONE: f32 = 0.4;
// Mean of the summed domes of one level (see `bumps`), so the canopy's average tone holds.
const BUMP_MEAN: f32 = 0.6;
// Footprint per group spacing over which a level fades: gone as a group shrinks to about two
// pixels. The domes are smooth, so they hold still that small.
const GROUP_FADE_START: f32 = 0.32;
const GROUP_FADE_END: f32 = 0.56;
// A level is strongest while a group spans no more than about seven pixels, and only this
// strong once it spans twenty or more: the grain a photo shows is the finest it resolves,
// so a near wood is crowns, not broad blotches, and a far one still has its grain.
const GROUP_BROAD: f32 = 0.25;
// How far the canopy's colour is greyed: shade among the crowns, lit by the sky, dulls it.
const CANOPY_GREY: f32 = 0.3;
// Open ground against canopy at a wood's edge: how much lighter.
const OPEN_OVER_CANOPY: f32 = 2.0;
// Lifted woods: their mean against their colour, and open grass at their thinned edge.
const LIFTED_TONE: f32 = 0.82;
const LIFTED_OPEN: f32 = 1.5;
const LIFTED_OPEN_GREY: f32 = 0.25;
// Open ground's tint against the canopy: yellower.
const OPEN_TINT: vec3<f32> = vec3<f32>(1.08, 1.0, 0.85);

struct Crown {
    z: f32,           // canopy top (m) above the ground
    grad: vec2<f32>,  // its slope (rise per metre along x and z)
    id: f32,          // which crown (0..1), or −1 in a gap
    top: f32,         // 0 at a crown's rim .. 1 at its top
};

// The woods share at world point q.
fn woods_at(q: vec2<f32>) -> f32 {
    return textureSampleLevel(colour_tex, csamp, (q - t.place.xy) / t.extent.xy, 0.0).a;
}

// One layer of crowns at world point q: one per cell of a jittered grid `cell` metres apart,
// of radius rad_lo..rad_hi cells, standing `lift` radii above the canopy; `keep` of the cells
// hold a crown at all, and each stands by the woods share at its centre, or by `share` when
// that is not negative (cheaper, for the shadow probe).
fn crown_layer(q: vec2<f32>, cell: f32, rad_lo: f32, rad_hi: f32, lift: f32, keep: f32, salt: f32, share: f32) -> Crown {
    var best: Crown;
    best.z = 0.0;
    best.grad = vec2<f32>(0.0);
    best.id = -1.0;
    best.top = 0.0;
    let base = floor(q / cell);
    for (var j = -1; j <= 1; j++) {
        for (var i = -1; i <= 1; i++) {
            let id = base + vec2<f32>(f32(i), f32(j));
            let k = id + vec2<f32>(salt * 71.3, salt * 37.9);
            let h1 = hash2(k + vec2<f32>(13.1, 7.7));
            let h2 = hash2(k + vec2<f32>(3.9, 29.3));
            let h3 = hash2(k + vec2<f32>(41.7, 17.1));
            let h4 = hash2(k + vec2<f32>(23.3, 53.9));
            let h5 = hash2(k + vec2<f32>(61.1, 5.3));
            let c = (id + vec2<f32>(0.2) + 0.6 * vec2<f32>(h1, h2)) * cell;
            let rad = cell * mix(rad_lo, rad_hi, h3);
            let d = q - c;
            let u2 = dot(d, d) / (rad * rad);
            if (u2 >= 1.0 || h4 >= keep) { continue; }
            var s = share;
            if (s < 0.0) { s = woods_at(c); }
            // Stands by the share: hashed again so that standing does not follow the keep.
            if (hash2(k + vec2<f32>(7.3, 83.1)) >= clamp(s * 1.15 - 0.05, 0.0, 1.0)) { continue; }
            // A rounded crown on a trunk of its own height.
            let z = rad * (lift + 0.35 * (h5 - 0.5)) + rad * 0.8 * (1.0 - u2);
            if (z > best.z) {
                best.z = z;
                best.grad = d * (-1.6 / rad);
                best.id = h5;
                best.top = 1.0 - u2;
            }
        }
    }
    return best;
}

// The canopy's top over world point q: the crowns and the emergent trees standing above them.
fn canopy_top(q: vec2<f32>, cell: f32, share: f32) -> Crown {
    let a = crown_layer(q, cell, 0.5, 0.72, 0.0, 1.0, 1.0, share);
    let e = crown_layer(q, cell * EMERGENT_SPACING, 0.36, 0.46, EMERGENT_LIFT, EMERGENT_KEEP, 2.0, share);
    if (e.z > a.z) { return e; }
    return a;
}

// Rounded domes on a jittered grid `cell` metres apart, one per cell, each 0.6..0.9 cells in
// radius and 0.4..1.6 high, summed: (height, d/dx, d/dz) with height per unit of radius.
// Smooth everywhere, so it has no creases to alias.
fn bumps(q: vec2<f32>, cell: f32, salt: f32) -> vec3<f32> {
    var s = vec3<f32>(0.0);
    let base = floor(q / cell);
    for (var j = -1; j <= 1; j++) {
        for (var i = -1; i <= 1; i++) {
            let id = base + vec2<f32>(f32(i), f32(j));
            let k = id + vec2<f32>(salt * 71.3, salt * 37.9);
            let c = (id + vec2<f32>(0.2) + 0.6 * vec2<f32>(hash2(k + vec2<f32>(13.1, 7.7)),
                                                          hash2(k + vec2<f32>(3.9, 29.3)))) * cell;
            let rad = cell * mix(0.6, 0.9, hash2(k + vec2<f32>(41.7, 17.1)));
            let d = q - c;
            let u2 = dot(d, d) / (rad * rad);
            if (u2 < 1.0) {
                let a = 1.0 - u2;
                let tall = mix(0.4, 1.6, hash2(k + vec2<f32>(61.1, 5.3)));
                s += tall * vec3<f32>(a * a, d * (-4.0 * a / (rad * rad)));
            }
        }
    }
    return s;
}

struct Canopy {
    tone: vec3<f32>,   // albedo multiplier
    sun: f32,          // direct sun multiplier
    slope: vec2<f32>,  // added rise per metre along x and z
    grey: f32,         // how far the colour is greyed first (0..1)
};

// The canopy at world point q, where `woods` of the ground is under crowns, `lift` of them
// lifted woods, in light from `sun`. The sharp-rimmed crowns fade by the pixel's longer side
// on the ground (`fp`, metres), the smooth domes of the groups by its geometric mean (`fpg`).
fn canopy(q: vec2<f32>, fp: f32, fpg: f32, woods: f32, lift: f32, sun: vec3<f32>) -> Canopy {
    let cell = t.cover.x;
    let w = 1.0 - smoothstep(CROWN_FADE_START, CROWN_FADE_END, fp / cell);
    let far_sun = mix(CANOPY_FAR_SUN_LOW, CANOPY_FAR_SUN_HIGH, smoothstep(0.2, 0.8, sun.y));
    // Lifted woods keep their colour's tone on average: the crowns' shade is scaled out.
    let k_tone = mix(1.0, LIFTED_TONE / CANOPY_FAR_TONE, lift);
    let k_sun = mix(1.0, 1.0 / far_sun, lift);
    var c: Canopy;
    // Unresolved: the canopy's share of the ground at its average, the rest open (grass,
    // paler and duller than a lifted wood's colour). Only inside a lifted wood's thinned
    // edge, where the colour is still the wood's: a lifted wood never thins below a quarter,
    // so less than that is the colour texture's blend into the field beside it.
    let lift_open = lift * smoothstep(0.1, 0.22, woods);
    let open_far = mix(vec3<f32>(1.0), LIFTED_OPEN * OPEN_TINT, lift_open);
    c.tone = mix(open_far, vec3<f32>(CANOPY_FAR_TONE * k_tone), woods);
    c.sun = mix(1.0, far_sun * k_sun, woods);
    c.slope = vec2<f32>(0.0);
    c.grey = CANOPY_GREY * woods * (1.0 - 0.6 * lift) + LIFTED_OPEN_GREY * lift_open * (1.0 - woods);
    if (w > 0.0) {
        // Inside a wood every crown stands: the share is read at each crown only near an edge.
        let top = canopy_top(q, cell, select(-1.0, woods, woods > 0.97));
        var tone = vec3<f32>(1.0);
        var lit = 1.0;
        // Canopy and open ground at a wood's edge split the field's blended colour between
        // them: crowns darker, the ground between lighter and yellower, the same on average.
        // A lifted wood's colour is its crowns' already.
        let kc = mix(1.0 / (woods + (1.0 - woods) * OPEN_OVER_CANOPY), 1.0, lift) * k_tone;
        if (top.id >= 0.0) {
            // Shade from the crowns towards the sun: probe the canopy one step that way.
            let horiz = max(length(sun.xz), 1e-3);
            let step = 0.6 * cell;
            let probe = canopy_top(q + sun.xz / horiz * step, cell, woods);
            let over = probe.z - top.z - step * sun.y / horiz;
            lit = (1.0 - smoothstep(0.0, 0.2 * cell, over)) * k_sun;
            // A crown's rim and the gaps see less sky than its top; crowns differ a little in
            // shade and hue (yellower, bluer).
            let amb = mix(CANOPY_GAP_TONE + 0.3, 1.0, smoothstep(0.0, 0.6, top.top));
            let h = hash2(vec2<f32>(top.id * 113.7, top.id * 57.1));
            let hue = (top.id - 0.5) * 2.0;
            // Each crown is lumpy: clusters of branches a third of a crown across.
            let lw = 1.0 - smoothstep(DETAIL_FADE_START, DETAIL_FADE_END, fp / (0.33 * cell));
            let lump = gnoise_d(q / (0.33 * cell) + vec2<f32>(top.id * 31.0, top.id * 17.0)) * lw;
            tone = amb * (0.86 + 0.28 * h) * (1.0 + 0.25 * lump.x)
                * vec3<f32>(1.0 + 0.1 * hue, 1.0, 1.0 - 0.14 * hue) * kc;
            c.slope = (top.grad + lump.yz * 0.5) * w;
        } else {
            // A gap: the floor in the shade of the crowns round it, or open ground at an edge.
            let open = 1.0 - smoothstep(0.6, 0.95, woods);
            let open_tone = mix(kc * OPEN_OVER_CANOPY, mix(1.0, LIFTED_OPEN, lift_open), lift);
            tone = mix(vec3<f32>(CANOPY_GAP_TONE) * kc, OPEN_TINT * open_tone, open);
            lit = mix(0.35 * k_sun, 1.0, open);
        }
        c.tone = mix(c.tone, tone, w);
        c.sun = mix(c.sun, lit, w);
    }
    // Groups of crowns, as rounded domes of the canopy, lighter where they stand higher and
    // lit or shaded by their slope; the finest resolved groups strongest, since a canopy's
    // contrast is mostly in its finer parts.
    var lambda = cell * GROUP_FINEST;
    var v = 0.0;
    var g = vec2<f32>(0.0);
    for (var k = 0u; k < GROUP_LEVELS; k++) {
        let px = fpg / lambda;
        let wk = 1.0 - smoothstep(GROUP_FADE_START, GROUP_FADE_END, px);
        if (wk > 0.0) {
            let amp = wk * mix(GROUP_BROAD, 1.2, smoothstep(0.05, 0.15, px));
            let b = bumps(q, lambda, 3.0 + f32(k));
            v += amp * (b.x - BUMP_MEAN);
            g += amp * b.yz * (GROUP_RELIEF * 0.75 * lambda);
        }
        lambda *= GROUP_STEP;
    }
    c.tone *= max(1.0 + GROUP_TONE * woods * v, 0.3);
    c.slope += g * woods;
    return c;
}

// ---------- open grass, meadow and moor ----------
//
// Seen from the air, grass is not one green and its changes are not blots: it is darker and
// greener where water gathers (hollows), paler and yellower where it drains (crests, convex
// ground), and duller than lawn green. Applied where the colour field carries its cover (so a
// Surface Colour's ground), to the green ground that is not under crowns. It follows the
// land's own shape only: streaks drawn down the slope ran straight along a few fixed axes.

// How far open green ground is greyed, and the tone of wet and dry ground against it.
const GRASS_GREY: f32 = 0.14;
const GRASS_WET_TONE: f32 = 0.86;
const GRASS_DRY_TONE: f32 = 1.04;

// Colour multiplier for open green ground that lies `hollow` metres below the ground around it.
fn open_ground(hollow: f32) -> vec3<f32> {
    // Wet in hollows, dry on crests.
    let wet = smoothstep(0.0, 6.0, hollow);
    let dry = smoothstep(0.0, 6.0, -hollow);
    let tone = mix(1.0, GRASS_WET_TONE, wet) * mix(1.0, GRASS_DRY_TONE, dry * (1.0 - wet));
    let hue = mix(vec3<f32>(1.0), vec3<f32>(0.94, 1.0, 1.02), wet)
        * mix(vec3<f32>(1.0), vec3<f32>(1.06, 1.0, 0.88), dry * (1.0 - wet));
    return tone * hue;
}

// Value noise, used only to break up flat colour.
fn vnoise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let s = f * f * (3.0 - 2.0 * f);
    let a = lattice_hash(i);
    let b = lattice_hash(i + vec2<f32>(1.0, 0.0));
    let c = lattice_hash(i + vec2<f32>(0.0, 1.0));
    let d = lattice_hash(i + vec2<f32>(1.0, 1.0));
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

// ---------- rock faces ----------
//
// A height field has few samples on a near-vertical face, and everything projected onto the
// ground from above (the colour field, the surface detail) is drawn out down such a face into
// long vertical streaks: a cliff read as smooth brushed stone. Rock faces get their own detail
// instead, projected from the side: soft weathering swells and a fine grain, nothing more.
// Beds, joints, partings and ledges are not drawn: the height field handed to Unreal holds
// none of them, and drawn here they ruled level and upright lines over every steep slope.
// What breaks a wall into beds and blocks is the graph (Strata, Crags), so the view shows
// what is exported. Ground gentler than FACE_START is untouched.

// Angle from flat (radians) where the face detail starts (about 40°) and is whole (about 56°).
// The two projections are stretched alike near 45°, so the hand-over is centred there: the
// detail from above, held on to the steeper rounded rims of cliffs, was drawn out into hairs.
const FACE_START: f32 = 0.7;
const FACE_FULL: f32 = 0.98;

struct FaceDetail {
    tone: f32,         // albedo multiplier
    tilt: vec2<f32>,   // lean of the shading normal along the face (horizontal) and up it
};

// One side projection: s runs along the face, y up it (metres); fp is the pixel's footprint.
// Returns tone and lean (along, up).
fn face_plane(s: f32, y: f32, fp: f32) -> vec3<f32> {
    var tone = 0.0;
    var tilt = vec2<f32>(0.0);
    // Weathering several metres across: soft swells, the same along the face as up it (drawn
    // out along the beds, and lit as relief, they read as rows of ripples).
    let wb = 1.0 - smoothstep(0.2, 0.42, fp / 8.0);
    if (wb > 0.0) {
        let g = gnoise_d(vec2<f32>(s, y) / 8.0 + vec2<f32>(4.3, 7.9));
        tone += wb * g.x * 0.2;
        tilt += wb * g.yz * 0.06;
    }
    // Grain: gradient noise in the face's own plane, three octaves, the same in every
    // direction and mostly as tone: lit as relief, grain reads as a hammered, dimpled sheet,
    // or as corrugations if it is drawn out. Each octave faded by the footprint.
    var lambda = 5.0;
    for (var k = 0u; k < 3u; k++) {
        let w = 1.0 - smoothstep(0.2, 0.42, fp / lambda);
        if (w > 0.0) {
            let g = gnoise_d(vec2<f32>(s, y) / lambda + vec2<f32>(f32(k) * 9.7, 2.1 + f32(k) * 4.3));
            tone += w * g.x * 0.3;
            tilt += w * g.yz * 0.03;
        }
        lambda = lambda * 0.42;
    }
    return vec3<f32>(tone, tilt);
}

// How much of the face detail a surface of smooth normal `n` takes (0 below FACE_START).
fn face_weight(n: vec3<f32>) -> f32 {
    return smoothstep(FACE_START, FACE_FULL, acos(clamp(n.y, 0.0, 1.0)));
}

// The face detail at world point `wp` (height `h`, metres) on a face of smooth normal `n`,
// blended between the two side projections by how squarely the face looks along each axis.
fn face_detail(wp: vec3<f32>, h: f32, n: vec3<f32>, fp: f32) -> FaceDetail {
    var wx = pow(abs(n.x), 6.0);
    var wz = pow(abs(n.z), 6.0);
    let sw = max(wx + wz, 1e-6);
    wx = wx / sw;
    wz = wz / sw;
    var v = vec3<f32>(0.0);
    // A face looking along x runs along z, and the other way about; flip s with the facing
    // so a lean along the face keeps its sense on either side of a ridge.
    if (wx > 0.01) { v += wx * face_plane(wp.z * sign(n.x), h, fp); }
    if (wz > 0.01) { v += wz * face_plane(-wp.x * sign(n.z), h, fp); }
    var f: FaceDetail;
    f.tone = max(1.0 + v.x, 0.3);
    f.tilt = v.yz;
    return f;
}

// ---------- walls ----------
//
// A wall steeper than about 60° is only a cell or two across in the height field however
// tall it is, so everything read by ground position (slope, colour, sky, shadow) holds one
// value per column of cells all the way down it: heavy vertical streaks, and dark and light
// teeth along every rim where the cells step. On a wall these are read instead as a weighted
// average along its contour, WALL_REACH cells either way, which keeps changes down the wall
// and along it at more than a few cells but not the cell-by-cell columns; the face detail
// (face_detail, keyed to the drawn height) supplies the grain. Ground gentler than WALL_START
// reads its own cell as before.

// Angle from flat (radians) where the wall reads start (about 40°) and are whole (about 54°):
// a cliff's rounded rim steps from cell to cell too, and read cell by cell its slope drew a
// comb of lit and shaded teeth along the rim.
const WALL_START: f32 = 0.70;
const WALL_FULL: f32 = 0.95;
// Cells either way along the contour.
const WALL_REACH: f32 = 2.0;
// Smooth slope (radians) over which tree crowns give way to bare ground: about 40° to 50°.
const TREE_SLOPE_START: f32 = 0.70;
const TREE_SLOPE_END: f32 = 0.87;

// How far the reads at a point of slope `sl` (rise per metre, drawn) are wall reads.
fn wall_weight(sl: vec2<f32>) -> f32 {
    return smoothstep(WALL_START, WALL_FULL, atan(length(sl)));
}

// One cell along the contour at uv, in uv. The contour's direction is taken from the slope
// over a few cells round uv, since a cell's own swings from cell to cell along a stepped rim
// (and averaging along a direction that swings draws the streaks again, finer).
fn wall_along(uv: vec2<f32>) -> vec2<f32> {
    let cell = t.extent.xy / vec2<f32>(textureDimensions(height_tex));
    let o = 1.5 * cell / t.extent.xy;
    let sl = textureSampleLevel(slope_tex, csamp, uv, 0.0).rg
        + textureSampleLevel(slope_tex, csamp, uv + o, 0.0).rg
        + textureSampleLevel(slope_tex, csamp, uv - o, 0.0).rg
        + textureSampleLevel(slope_tex, csamp, uv + vec2<f32>(o.x, -o.y), 0.0).rg
        + textureSampleLevel(slope_tex, csamp, uv + vec2<f32>(-o.x, o.y), 0.0).rg;
    let g = length(sl);
    let c = select(vec2<f32>(1.0, 0.0), vec2<f32>(-sl.y, sl.x) / g, g > 1e-6);
    return c * min(cell.x, cell.y) / t.extent.xy;
}

// `tex` at uv averaged along the contour (`along` from wall_along): weights 1, 2, 3, 2, 1
// over steps of WALL_REACH / 2 cells.
fn wall_avg(tex: texture_2d<f32>, uv: vec2<f32>, along: vec2<f32>) -> vec4<f32> {
    let s = along * (WALL_REACH * 0.5);
    return (3.0 * textureSampleLevel(tex, csamp, uv, 0.0)
        + 2.0 * (textureSampleLevel(tex, csamp, uv + s, 0.0) + textureSampleLevel(tex, csamp, uv - s, 0.0))
        + textureSampleLevel(tex, csamp, uv + 2.0 * s, 0.0) + textureSampleLevel(tex, csamp, uv - 2.0 * s, 0.0)) / 9.0;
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
    // bilinear height, filtered, so the shading is smooth across the mesh's facets. On a wall,
    // read along its contour instead (see "walls" above).
    let sl_here = textureSample(slope_tex, csamp, i.uv).rg * ex;
    let along = wall_along(i.uv);
    let sl_wall = wall_avg(slope_tex, i.uv, along).rg * ex;
    let wall = wall_weight(sl_wall);
    let sl = mix(sl_here, sl_wall, wall);
    var dx = sl.x;
    var dy = sl.y;
    let h = height_lin(i.uv);
    let wp = world_pos(i.world);
    let dist = length(i.rel);
    // The ground's own slope (rise per metre, drawn).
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
    // `n_look` picks colours and textures; `n` (with the micro-relief and, once the ground's
    // colour is known, the surface detail) is lit.
    let n_look = normalize(vec3<f32>(-dx, 1.0, -dy));
    var n = normalize(vec3<f32>(-(dx + mdx), 1.0, -(dy + mdy)));
    let sun = sun_dir();
    var ao_h = textureSample(ao_tex, csamp, i.uv);
    var shadow = textureSample(shadow_tex, csamp, i.uv).r;
    // On a wall: its drawn height (the triangle's, which the bilinear height under it only
    // follows between cells), and sky and shadow read along its contour.
    var hw = h;
    if (wall > 0.0) {
        hw = mix(h, i.world.y / max(ex, 1e-3), wall);
        ao_h = mix(ao_h, wall_avg(ao_tex, i.uv, along), wall);
        // The baked shadow holds one value per column of cells, so on a wall a shadow cast
        // by the rim ran the wall's whole height as a dark stain. Marched from the drawn
        // point instead, it falls where it should, changing down the wall.
        shadow = mix(shadow, wall_shadow(i.world, n_look), wall);
    }
    let ao = select(1.0, ao_h.r, t.look.w > 0.5);
    let hollow = (ao_h.g * 2.0 - 1.0) * HOLLOW_RANGE_M;
    // Ground level, near the eye: a sharper shadow marched per pixel.
    if (t.detail.y > 0.5 && dist < 400.0 && shadow > 0.0) {
        let near = near_shadow(i.uv, n);
        shadow = min(shadow, mix(near, 1.0, smoothstep(250.0, 400.0, dist)));
    }

    var albedo: vec3<f32>;
    // Share of the ground under tree crowns, when the colour field carries it.
    var woods = 0.0;
    // How much of those crowns are lifted woods (0..1).
    var lift = 0.0;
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
        var cs = textureSample(colour_tex, csamp, i.uv);
        var lifted = textureSample(lifted_tex, csamp, i.uv).r;
        if (wall > 0.0) {
            cs = mix(cs, wall_avg(colour_tex, i.uv, along), wall);
            lifted = mix(lifted, wall_avg(lifted_tex, i.uv, along).r, wall);
        }
        albedo = cs.rgb;
        woods = select(0.0, cs.a, t.cover.y > 0.5);
        if (t.cover.z > 0.5) {
            lift = clamp(lifted / max(woods, 1e-3), 0.0, 1.0);
        }
        // No trees stand in water: where the colour field's woods reach under a river or a
        // lake (the river spread wider than the land the colour was painted on), the crowns
        // showed through the water as a drowned wood.
        if (woods > 0.0 && t.place.w > 0.5) {
            woods *= 1.0 - smoothstep(0.0, 0.3, water_lin(i.uv) - height_lin(i.uv));
        }
        // No trees stand on a bare face too steep to hold them. The colour field is only a
        // cell or two across a cliff, so its woods at the foot bleed onto the face; there the
        // face takes the colour from up it, where fewer trees stand (the bare rock or scree
        // the woods hide).
        if (woods > 0.0) {
            let hold = 1.0 - smoothstep(TREE_SLOPE_START, TREE_SLOPE_END, atan(g0));
            if (hold < 1.0) {
                let cell = min(t.extent.x, t.extent.y) / f32(textureDimensions(colour_tex).x);
                let up = sl / max(g0, 1e-6) * cell / t.extent.xy;
                var bare = cs;
                for (var k = 0; k < 5; k++) {
                    let reach = array<f32, 5>(1.5, 3.0, 5.0, 8.0, 12.0)[k];
                    let c = wall_avg(colour_tex, i.uv + up * reach, along);
                    if (c.a < bare.a) { bare = c; }
                }
                // Only where the colour up the face is barer and not green: a face green all
                // the way up (karst towers, rainforest) keeps its crowns, since stripping them
                // leaves the field's green as a smooth, flat sheet.
                let bs = bare.r + bare.g + bare.b + 1e-4;
                let bare_green = smoothstep(0.02, 0.1, (bare.g - max(bare.r, bare.b)) / bs);
                let bared = (1.0 - hold) * smoothstep(0.02, 0.15, cs.a - bare.a) * (1.0 - bare_green);
                albedo = mix(albedo, bare.rgb, bared);
                woods *= 1.0 - bared;
            }
        }
    } else {
        albedo = surface_albedo(hw, n_look, ao, hollow, wp);
    }
    // Steep faces: the colour texture is stretched over the cliff, so break it up with a 3-D
    // grain. This is what stops cliffs looking brushed. Real textures are projected onto
    // cliffs from the side instead. (No bedding bands: beds the height and colour fields do
    // not hold are not drawn.)
    if (!textured) {
        let steep = smoothstep(0.55, 1.1, acos(clamp(n_look.y, 0.0, 1.0)));
        let grain = tri_noise(wp, n_look, 0.09);
        albedo = albedo * mix(1.0, 1.0 + (grain - 0.5) * 0.3, steep);
    }
    // Surface detail (not with a material's own textures, nor over an overlay that shows the
    // height field itself). The pixel's footprint on the ground: the geometric mean of its
    // width and its foreshortened length, from the smooth normal so it is continuous across
    // the mesh's triangles.
    if (!textured && t.params.x < 0.5) {
        let n0 = normalize(vec3<f32>(-sl.x, 1.0, -sl.y));
        let facing = max(abs(dot(n0, i.rel)) / max(dist, 1e-3), 0.05);
        let fp = t.detail.w + dist * t.detail.z / sqrt(facing);
        let d = surface_detail(wp.xz, fp, albedo, vec2<f32>(dx, dy), woods);
        var tilt = d.slope;
        if (t.cover.y > 0.5) {
            // Open green ground (not under crowns): duller, wetter and drier by the land.
            let s0 = albedo.r + albedo.g + albedo.b + 1e-4;
            let veg = smoothstep(0.02, 0.1, (albedo.g - max(albedo.r, albedo.b)) / s0)
                * (1.0 - woods);
            if (veg > 0.0) {
                let grass = mix(vec3<f32>(luma(albedo)), albedo, 1.0 - GRASS_GREY)
                    * open_ground(hollow);
                albedo = mix(albedo, grass, veg);
            }
        }
        if (woods > 0.004) {
            // Crowns have sharp rims: faded by the pixel's foreshortened length on the ground,
            // or seen at a glancing angle they alias into streaks and squiggles. The groups'
            // domes are smooth and keep the usual footprint, so a far wood keeps its grain.
            let fpc = t.detail.w + dist * t.detail.z / facing;
            let cp = canopy(wp.xz, fpc, fp, woods, lift, sun);
            albedo = mix(albedo, vec3<f32>(luma(albedo)), cp.grey) * cp.tone;
            shadow *= cp.sun;
            tilt += cp.slope;
        }
        n = normalize(vec3<f32>(-(dx + mdx + tilt.x), 1.0, -(dy + mdy + tilt.y)));
        // Bare rock faces: detail projected from the side replaces the detail from above,
        // which a face draws out into streaks. Not on green cover, nor on snow lying on a
        // steep slope (bright and a little blue, unlike chalk), which has no beds to show.
        let sum = albedo.r + albedo.g + albedo.b + 1e-4;
        let green = smoothstep(0.02, 0.1, (albedo.g - max(albedo.r, albedo.b)) / sum);
        let snowy = smoothstep(0.45, 0.65, luma(albedo)) * smoothstep(-0.01, 0.02, (albedo.b - albedo.r) / sum);
        let fw = face_weight(n_look) * (1.0 - green) * (1.0 - woods) * (1.0 - snowy);
        if (fw > 0.0) {
            // The pixel's own footprint on the face (the view's pixel angle), so a 4K picture
            // shows the finer grain a smaller one fades out.
            let f = face_detail(wp, hw, n_look, t.detail.w + dist * t.detail.z / facing);
            // The face's own frame: horizontal along it, and up it. The detail from above
            // (projected down the face it is streaks) does not tilt it.
            let side = normalize(cross(vec3<f32>(0.0, 1.0, 0.0), n_look) + vec3<f32>(1e-5, 0.0, 0.0));
            let up = normalize(vec3<f32>(0.0, 1.0, 0.0) - n_look * n_look.y);
            let nb = normalize(vec3<f32>(-(dx + mdx + tilt.x * (1.0 - wall)), 1.0, -(dy + mdy + tilt.y * (1.0 - wall))));
            let nf = normalize(nb + side * f.tilt.x + up * f.tilt.y);
            albedo *= mix(d.tone, f.tone, fw);
            n = normalize(mix(n, nf, fw));
        } else {
            albedo *= d.tone;
        }
        ns = n;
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
// further out, broken into streaks, for surf `s` (0 calm, 1 open-ocean breakers). Calm water
// keeps only a thin edge.
fn surf_foam(depth: f32, q: vec2<f32>, s: f32) -> f32 {
    let band = 0.15 + 2.35 * s;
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
    // The surf breaks on the sea only. Rivers and lakes are calm: the sea's surf drew a white
    // rim down both banks of every river in a Scene with a rough coast, and turned a stream
    // a few metres wide white from bank to bank.
    let on_sea = t.shore.z > 0.5 && level <= t.shore.y + 0.5;
    let foam = surf_foam(depth, wp.xz, select(0.0, t.shore.x, on_sea));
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

// How fast the sea beyond the map deepens away from it: metres per map width.
const BEYOND_SHELF_M: f32 = 400.0;

// The sea beyond the map, `far` map widths out from its edge, seen below its surface: it starts
// as the map's own border does, its floor (the border's wet cells' colour) seen through the
// border's depth, so the map's sea runs on without a square edge, and deepens into open ocean
// away from the map.
fn beyond_sea_below(far: f32) -> vec3<f32> {
    let up = vec3<f32>(0.0, 1.0, 0.0);
    // The sea floor along the border (its wet cells), else the ground beyond's colour.
    var floor_alb = beyond_albedo();
    if (t.sea_floor.w > 0.5) { floor_alb = mix(t.sea_floor.rgb, vec3<f32>(luma(t.sea_floor.rgb)), 0.2) * 0.9; }
    let floor_lit = floor_alb * (atmos.sun_colour.rgb * max(sun_dir().y, 0.0) + ambient_light(up, 1.0));
    return through_water(floor_lit, t.shore.w + far * BEYOND_SHELF_M);
}

// The sea's surface beyond the map seen along `dir` at world point `wp`, as `fs_water` draws
// the map's: the sky's reflection and the sun's glint as a colour and its coverage, the
// ripples fading away from the map (finer than the pixels far out, they would only shimmer).
fn beyond_sea_surface(dir: vec3<f32>, wp: vec2<f32>, far: f32) -> vec4<f32> {
    let v = -dir;
    let amp = 0.06 * exp(-far * 4.0);
    let n = normalize(vec3<f32>(
        (vnoise(wp * 0.05) - 0.5) * amp,
        1.0,
        (vnoise(wp * 0.05 + 7.3) - 0.5) * amp,
    ));
    let murk = 1.0 - smoothstep(1.0, 6.0, t.water.w);
    let fres = mix(0.02, 0.06, murk) + 0.98 * pow(1.0 - max(dot(n, v), 0.0), 5.0);
    let refl = reflect(-v, n);
    let sun = sun_dir();
    let sky = sky_colour(vec3<f32>(refl.x, abs(refl.y), refl.z));
    let sheen = pow(max(dot(refl, sun), 0.0), 12.0) * 0.18 * murk;
    let glint = atmos.sun_colour.rgb * (pow(max(dot(refl, sun), 0.0), 200.0) * 0.65 + sheen);
    let a = clamp(fres + luma(glint), 1e-4, 1.0);
    return vec4<f32>((sky * fres + glint) / a, a);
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
    let over_map = p.x >= 0.0 && p.z >= 0.0 && p.x <= size.x && p.z <= size.y;
    if (over_map) {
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
    let inside = clamp(p.xz, vec2<f32>(0.0), size);
    // Map widths out from the map's edge.
    let far = length(p.xz - inside) / max(size.x, size.y);
    if (t.shore.z > 0.5) {
        let below = to_output(apply_fog(beyond_sea_below(far), rel));
        // Under the map's own water only the water below is drawn: the map's water pass lays
        // its surface over it (a second reflection under it drew a pale band along the map's
        // far edges). Elsewhere the surface is laid on as the water pass lays the map's, after
        // the tone map, so the two seas meet without a seam.
        if (over_map) {
            o.colour = vec4<f32>(below, 1.0);
        } else {
            let s = beyond_sea_surface(dir, world_pos(p).xz, far);
            o.colour = vec4<f32>(mix(below, to_output(apply_fog(s.rgb, rel)), s.a), 1.0);
        }
        return o;
    } else {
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

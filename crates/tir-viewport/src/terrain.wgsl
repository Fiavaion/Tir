// Terrain preview shading. One uniform block shared by the sky, terrain and water passes.
//
// Lighting: sun (Lambert × ray-marched soft shadow) + sky ambient (hemisphere, × horizon AO)
// + ground bounce, aerial perspective fog, ACES tone map, sRGB output. Colour comes from a
// cooked colour field when one exists, otherwise from slope, height, flow-free AO and a biome
// palette, which is the same model as the Surface Colour node. With a landscape material and
// the textured preview on, each layer's tiled textures replace the colour (material_surface).

struct Uniforms {
    view_proj: mat4x4<f32>,
    inv_view_proj: mat4x4<f32>,
    sun: vec4<f32>,          // xyz direction (towards sun), w = ambient strength
    extent: vec4<f32>,       // size_x, size_y, height_min, height_max
    params: vec4<f32>,       // grid_n, overlay_mode, contour_interval_m, water_level_m
    flags: vec4<f32>,        // use_colour, is_2d, mask_present, exaggeration
    eye: vec4<f32>,          // camera position, w = fog density (per metre)
    look: vec4<f32>,         // biome, snow_line_m, shadows (0/1), ao (0/1)
};
@group(0) @binding(0) var<uniform> u: Uniforms;
@group(0) @binding(1) var height_tex: texture_2d<f32>;
@group(0) @binding(2) var colour_tex: texture_2d<f32>;
@group(0) @binding(3) var mask_tex: texture_2d<f32>;
@group(0) @binding(4) var samp: sampler;
@group(0) @binding(5) var csamp: sampler;
@group(0) @binding(6) var ao_tex: texture_2d<f32>;
@group(0) @binding(7) var water_tex: texture_2d<f32>;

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
@group(0) @binding(8) var weights_tex: texture_2d_array<f32>;
@group(0) @binding(9) var albedo_arr: texture_2d_array<f32>;
@group(0) @binding(10) var normal_arr: texture_2d_array<f32>;
@group(0) @binding(11) var rough_arr: texture_2d_array<f32>;
@group(0) @binding(12) var<uniform> mat: Mat;
@group(0) @binding(13) var msamp: sampler;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) world: vec3<f32>,
    // Position relative to the camera, interpolated from small numbers so texture
    // coordinates near the camera stay precise on large maps.
    @location(2) rel: vec3<f32>,
};

fn height_at(uv: vec2<f32>) -> f32 {
    return textureSampleLevel(height_tex, samp, uv, 0.0).r;
}

// Bilinear height from the (non-filterable) R32 texture, for normals and shadows.
fn height_lin(uv: vec2<f32>) -> f32 {
    let dims = vec2<f32>(textureDimensions(height_tex));
    let p = uv * dims - 0.5;
    let f = fract(p);
    let b = (floor(p) + 0.5) / dims;
    let t = 1.0 / dims;
    let h00 = height_at(b);
    let h10 = height_at(b + vec2<f32>(t.x, 0.0));
    let h01 = height_at(b + vec2<f32>(0.0, t.y));
    let h11 = height_at(b + t);
    return mix(mix(h00, h10, f.x), mix(h01, h11, f.x), f.y);
}

// Water surface height (bilinear) from the rivers/lakes field; the flat level, if any, wins.
fn water_lin(uv: vec2<f32>) -> f32 {
    let dims = vec2<f32>(textureDimensions(water_tex));
    let p = uv * dims - 0.5;
    let p0 = floor(p);
    let f = p - p0;
    let i0 = vec2<i32>(clamp(p0, vec2<f32>(0.0), dims - 1.0));
    let i1 = vec2<i32>(clamp(p0 + 1.0, vec2<f32>(0.0), dims - 1.0));
    let a = textureLoad(water_tex, vec2<i32>(i0.x, i0.y), 0).r;
    let b = textureLoad(water_tex, vec2<i32>(i1.x, i0.y), 0).r;
    let c = textureLoad(water_tex, vec2<i32>(i0.x, i1.y), 0).r;
    let d = textureLoad(water_tex, vec2<i32>(i1.x, i1.y), 0).r;
    let w = mix(mix(a, b, f.x), mix(c, d, f.x), f.y);
    return max(w, u.params.w);
}

fn world_to_uv(p: vec3<f32>) -> vec2<f32> {
    return vec2<f32>(p.x / u.extent.x, p.z / u.extent.y);
}

// ---------- sky ----------

@vertex
fn vs_sky(@builtin(vertex_index) vi: u32) -> VsOut {
    var o: VsOut;
    let x = f32(i32(vi & 1u) * 4 - 1);
    let y = f32(i32(vi >> 1u) * 4 - 1);
    o.pos = vec4<f32>(x, y, 0.999999, 1.0);
    o.uv = vec2<f32>(x, y);
    o.world = vec3<f32>(0.0);
    o.rel = vec3<f32>(0.0);
    return o;
}

fn sky_colour(dir: vec3<f32>, sun: vec3<f32>) -> vec3<f32> {
    let up = clamp(dir.y, -0.1, 1.0);
    let horizon = vec3<f32>(0.46, 0.58, 0.78);
    let zenith = vec3<f32>(0.12, 0.28, 0.62);
    var c = mix(horizon, zenith, pow(max(up, 0.0), 0.55));
    let sd = max(dot(dir, sun), 0.0);
    c += vec3<f32>(1.0, 0.85, 0.6) * (pow(sd, 48.0) * 0.6 + pow(sd, 6.0) * 0.08);
    // Below the horizon: a neutral ground haze so the slab of terrain sits on something.
    if (dir.y < 0.0) {
        c = mix(c, vec3<f32>(0.46, 0.52, 0.60), clamp(-dir.y * 3.0, 0.0, 1.0));
    }
    return c;
}

@fragment
fn fs_sky(i: VsOut) -> @location(0) vec4<f32> {
    if (u.flags.y > 0.5) {
        return vec4<f32>(0.11, 0.12, 0.14, 1.0);
    }
    let near = u.inv_view_proj * vec4<f32>(i.uv, 0.0, 1.0);
    let far = u.inv_view_proj * vec4<f32>(i.uv, 1.0, 1.0);
    let dir = normalize(far.xyz / far.w - near.xyz / near.w);
    let c = sky_colour(dir, normalize(u.sun.xyz));
    return vec4<f32>(to_srgb(aces(c)), 1.0);
}

// ---------- terrain ----------

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> VsOut {
    let n = u32(u.params.x);
    let cell = vi / 6u;
    let corner = vi % 6u;
    let cx = cell % n;
    let cy = cell / n;
    var ox = 0u; var oy = 0u;
    switch corner {
        case 0u: { ox = 0u; oy = 0u; }
        case 1u: { ox = 1u; oy = 0u; }
        case 2u: { ox = 0u; oy = 1u; }
        case 3u: { ox = 1u; oy = 0u; }
        case 4u: { ox = 1u; oy = 1u; }
        default: { ox = 0u; oy = 1u; }
    }
    let gx = f32(cx + ox) / f32(n);
    let gy = f32(cy + oy) / f32(n);
    let uv = vec2<f32>(gx, gy);
    let h = height_lin(uv) * u.flags.w;
    let world = vec3<f32>(gx * u.extent.x, h, gy * u.extent.y);
    var o: VsOut;
    o.pos = u.view_proj * vec4<f32>(world, 1.0);
    o.uv = uv;
    o.world = world;
    o.rel = world - u.eye.xyz;
    return o;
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
    var t = pow(abs(n), vec3<f32>(4.0));
    t = t / (t.x + t.y + t.z);
    t = max(t - 0.02, vec3<f32>(0.0));
    return t / (t.x + t.y + t.z);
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

// Soft shadow: march towards the sun over the height field (Quilez-style penumbra).
fn sun_shadow(p: vec3<f32>, l: vec3<f32>) -> f32 {
    if (u.look.z < 0.5 || l.y <= 0.02) { return 1.0; }
    let mpp = u.extent.x / f32(textureDimensions(height_tex).x);
    var t = mpp * 1.5;
    var s = 1.0;
    let hmax = u.extent.w * u.flags.w;
    for (var k = 0; k < 64; k++) {
        let q = p + l * t;
        if (q.y > hmax) { break; }
        let uv = world_to_uv(q);
        if (uv.x < 0.0 || uv.y < 0.0 || uv.x > 1.0 || uv.y > 1.0) { break; }
        let d = q.y - height_lin(uv) * u.flags.w;
        if (d < 0.0) { return 0.0; }
        s = min(s, 6.0 * d / t);
        t += clamp(d * 0.6, mpp, mpp * 24.0);
    }
    return clamp(s, 0.0, 1.0);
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
    if (u.look.y > -1e8) { b.snow_line = u.look.y; }
    // Palette entries are sRGB; light in linear.
    b.low = pow(b.low, vec3<f32>(2.2));
    b.mid = pow(b.mid, vec3<f32>(2.2));
    b.scree = pow(b.scree, vec3<f32>(2.2));
    b.rock = pow(b.rock, vec3<f32>(2.2));
    b.dark = pow(b.dark, vec3<f32>(2.2));
    return b;
}

fn surface_albedo(h: f32, n: vec3<f32>, ao: f32, world: vec3<f32>) -> vec3<f32> {
    let b = biome(u32(u.look.x), u.extent.z, u.extent.w);
    let slope = acos(clamp(n.y, 0.0, 1.0));
    let t = clamp((h - u.extent.z) / max(u.extent.w - u.extent.z, 1.0), 0.0, 1.0);
    let n1 = tri_noise(world, n, 0.004) * 0.6 + tri_noise(world, n, 0.02) * 0.4;
    // Flats: low colour grading to the dry upland with height, broken by noise.
    var c = mix(b.low, b.mid, smoothstep(0.15, 0.75, t + (n1 - 0.5) * 0.18));
    c = mix(c, b.scree, smoothstep(0.42, 0.62, slope + (n1 - 0.5) * 0.15));   // ~24°..36°
    c = mix(c, b.rock, smoothstep(0.60, 0.85, slope));                        // ~34°..49°
    c = mix(c, b.dark, (1.0 - ao) * 0.6);
    // Snow (the Surface Colour node's snow_cover): bare ground near the line, then snow lower
    // on shaded faces and in hollows, patchy below the line, a crisp edge, shed by steep rock.
    if (b.snow_line > -1e8) {
        c = mix(c, b.scree, smoothstep(b.snow_line - 300.0, b.snow_line - 50.0, h) * 0.7);
        c = mix(c, pow(vec3<f32>(0.90, 0.92, 0.96), vec3<f32>(2.2)), snow_cover(h, n, slope, world, b.snow_line));
    }
    return c * (0.9 + 0.2 * tri_noise(world, n, 0.08));
}

fn snow_cover(h: f32, n: vec3<f32>, slope: f32, world: vec3<f32>, snow_line: f32) -> f32 {
    // Facing north (towards -z, the map's -y): about sin(slope).
    let north = -n.z;
    let r = 60.0;
    let uv = world_to_uv(world);
    let du = vec2<f32>(r / u.extent.x, 0.0);
    let dv = vec2<f32>(0.0, r / u.extent.y);
    let around = (height_lin(uv + du) + height_lin(uv - du) + height_lin(uv + dv) + height_lin(uv - dv)) * 0.25;
    let hollow = clamp(around - h, -30.0, 30.0);
    let q = world.xz;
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
// in double precision on the CPU), so fine tilings stay sharp and still on large maps while
// remaining anchored to the world. Normals are DirectX convention: decoded green points along
// +v, which is +z from above and down the face on the sides, so no flip is needed.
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
        var t: vec3<f32>; var bt: vec3<f32>;
        if (j == 1u) {
            c = r.xz; co = off.xz; gx = gx3.xz; gy = gy3.xz;
            t = vec3<f32>(1.0, 0.0, 0.0); bt = vec3<f32>(0.0, 0.0, 1.0);
        } else if (j == 0u) {
            c = vec2<f32>(r.z, -r.y); co = vec2<f32>(off.z, -off.y);
            gx = vec2<f32>(gx3.z, -gx3.y); gy = vec2<f32>(gy3.z, -gy3.y);
            t = vec3<f32>(0.0, 0.0, 1.0); bt = vec3<f32>(0.0, -1.0, 0.0);
        } else {
            c = vec2<f32>(r.x, -r.y); co = vec2<f32>(off.x, -off.y);
            gx = vec2<f32>(gx3.x, -gx3.y); gy = vec2<f32>(gy3.x, -gy3.y);
            t = vec3<f32>(1.0, 0.0, 0.0); bt = vec3<f32>(0.0, -1.0, 0.0);
        }
        let st = c * inv_t + co;
        let sx = gx * inv_t;
        let sy = gy * inv_t;
        if (has_alb) {
            o.albedo += b * textureSampleGrad(albedo_arr, msamp, st, i32(k), sx, sy).rgb;
        }
        if ((flags & 1u) != 0u) {
            let nxy = textureSampleGrad(normal_arr, msamp, st, i32(k), sx, sy).rg * 2.0 - 1.0;
            o.pert += b * (t * nxy.x + bt * nxy.y);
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
fn material_surface(p: vec3<f32>, r: vec3<f32>, ng: vec3<f32>, uv: vec2<f32>, gx3: vec3<f32>, gy3: vec3<f32>) -> Surface {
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
    s.albedo *= inv * macro_variation(p, ng);
    s.roughness *= inv;
    dn *= inv;
    // Tilt the terrain normal by the texture's slope, within the surface's own plane.
    s.normal = normalize(ng + (dn - ng * dot(dn, ng)));
    return s;
}

// Brightness multiplier 1 ± Macro Strength from value noise on a Macro Size lattice, anchored
// to the world.
fn macro_variation(p: vec3<f32>, n: vec3<f32>) -> f32 {
    return 1.0 + mat.dist.w * (tri_noise(p, n, 1.0 / max(mat.dist.z, 1.0)) * 2.0 - 1.0);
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

fn aces(x: vec3<f32>) -> vec3<f32> {
    let a = 2.51; let b = 0.03; let c = 2.43; let d = 0.59; let e = 0.14;
    return clamp((x * (a * x + b)) / (x * (c * x + d) + e), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn to_srgb(c: vec3<f32>) -> vec3<f32> {
    return pow(c, vec3<f32>(1.0 / 2.2));
}

fn fog(col: vec3<f32>, p: vec3<f32>, sun: vec3<f32>) -> vec3<f32> {
    if (u.flags.y > 0.5) { return col; }
    let d = length(p - u.eye.xyz);
    let ext = exp(-d * u.eye.w);
    let v = normalize(p - u.eye.xyz);
    let sunamt = pow(max(dot(v, sun), 0.0), 8.0);
    let fogc = mix(vec3<f32>(0.50, 0.60, 0.76), vec3<f32>(0.90, 0.80, 0.65), sunamt);
    return mix(fogc, col, ext);
}

@fragment
fn fs_main(i: VsOut) -> @location(0) vec4<f32> {
    let dims = vec2<f32>(textureDimensions(height_tex));
    let texel = 1.0 / dims;
    let mpp = u.extent.x / dims.x;
    let ex = u.flags.w;
    let hl = height_lin(i.uv - vec2<f32>(texel.x, 0.0)) * ex;
    let hr = height_lin(i.uv + vec2<f32>(texel.x, 0.0)) * ex;
    let hd = height_lin(i.uv - vec2<f32>(0.0, texel.y)) * ex;
    let hu = height_lin(i.uv + vec2<f32>(0.0, texel.y)) * ex;
    var dx = (hr - hl) / (2.0 * mpp);
    var dy = (hu - hd) / (2.0 * mpp);
    let h = height_lin(i.uv);
    // Micro-relief: procedural bump that grows with slope, so rock faces read as rock at any
    // heightmap resolution while plains stay smooth.
    let g0 = sqrt(dx * dx + dy * dy);
    let rough = smoothstep(0.25, 1.0, g0) * 0.35 + 0.02;
    let e = 1.5;
    let q = i.world.xz;
    let b1 = (vnoise((q + vec2<f32>(e, 0.0)) * 0.12) - vnoise((q - vec2<f32>(e, 0.0)) * 0.12)) / (2.0 * e);
    let b2 = (vnoise((q + vec2<f32>(0.0, e)) * 0.12) - vnoise((q - vec2<f32>(0.0, e)) * 0.12)) / (2.0 * e);
    let c1 = (vnoise((q + vec2<f32>(e, 0.0)) * 0.035) - vnoise((q - vec2<f32>(e, 0.0)) * 0.035)) / (2.0 * e);
    let c2 = (vnoise((q + vec2<f32>(0.0, e)) * 0.035) - vnoise((q - vec2<f32>(0.0, e)) * 0.035)) / (2.0 * e);
    dx += (b1 * 2.5 + c1 * 6.0) * rough;
    dy += (b2 * 2.5 + c2 * 6.0) * rough;
    let n = normalize(vec3<f32>(-dx, 1.0, -dy));
    let sun = normalize(u.sun.xyz);
    let ao = select(1.0, textureSample(ao_tex, csamp, i.uv).r, u.look.w > 0.5);
    let ddx_p = dpdx(i.rel);
    let ddy_p = dpdy(i.rel);

    var albedo: vec3<f32>;
    // Shading normal: the terrain's, tilted by the material's normal maps when textured.
    var ns = n;
    var roughness = 1.0;
    let textured = mat.info.y > 0.5;
    if (textured) {
        let s = material_surface(i.world, i.rel, n, i.uv, ddx_p, ddy_p);
        albedo = s.albedo;
        ns = s.normal;
        roughness = s.roughness;
    } else if (u.flags.x > 0.5) {
        let c = textureSample(colour_tex, csamp, i.uv).rgb;
        albedo = pow(c, vec3<f32>(2.2));
    } else {
        albedo = surface_albedo(h, n, ao, i.world);
    }
    // Steep faces: the colour texture is stretched over the cliff, so break it up with
    // horizontal bedding bands and 3-D grain keyed to height. This is what stops cliffs
    // looking brushed. Real textures are projected onto cliffs from the side instead.
    if (!textured) {
        let steep = smoothstep(0.55, 1.1, acos(clamp(n.y, 0.0, 1.0)));
        let band = vnoise(vec2<f32>(h * 0.11, (i.world.x + i.world.z) * 0.006)) * 0.5
                 + vnoise(vec2<f32>(h * 0.35, (i.world.x - i.world.z) * 0.02)) * 0.5;
        let grain = tri_noise(i.world, n, 0.09);
        // Bedding shows in patches, not everywhere, or every cliff reads as brushed metal.
        let bedding = smoothstep(0.35, 0.75, vnoise(i.world.xz * 0.0025 + vec2<f32>(h * 0.001, 0.0)));
        let tone = 1.0 + ((band - 0.5) * 0.55 * bedding + (grain - 0.5) * 0.3);
        albedo = albedo * mix(1.0, tone, steep);
    }

    let shadow = sun_shadow(i.world + n * mpp * 0.5, sun);
    let ndl = max(dot(n, sun), 0.0);
    let ndl_s = max(dot(ns, sun), 0.0);
    let sun_col = vec3<f32>(1.0, 0.96, 0.88) * 2.3;
    let sky_amb = vec3<f32>(0.36, 0.50, 0.74) * (0.5 + 0.5 * ns.y) * 0.9;
    let ground_amb = vec3<f32>(0.26, 0.22, 0.17) * (0.5 - 0.5 * ns.y) * 0.6;
    let ambient = (sky_amb + ground_amb) * mix(1.0, ao, 0.9) * (0.6 + 1.6 * u.sun.w);
    var col = albedo * (sun_col * ndl_s * shadow + ambient);
    if (textured) {
        let v = normalize(u.eye.xyz - i.world);
        col += sun_col * shadow * sun_specular(ns, v, sun, roughness);
    }

    let overlay = u32(u.params.y);
    if (overlay == 1u) {
        let s = atan(sqrt(dx * dx + dy * dy)) / 1.5708;
        col = mix(col, vec3<f32>(1.0, 0.2, 0.1), clamp(s * 1.3, 0.0, 1.0) * 0.8);
    } else if (overlay == 2u && u.flags.z > 0.5) {
        // The Mask view shows the mask itself in grey, white = 1 and black = 0, as display
        // values (no tone map or fog; the water pass is not drawn in this view), lit just
        // enough that the land's shape reads.
        let m = clamp(textureSample(mask_tex, samp, i.uv).r, 0.0, 1.0);
        let light = 0.65 + 0.35 * clamp(ndl * shadow * 0.85 + 0.15 * ao, 0.0, 1.0);
        return vec4<f32>(vec3<f32>((0.04 + 0.96 * m) * light), 1.0);
    } else if (overlay == 3u) {
        col = vec3<f32>(0.9) * (ndl * shadow * 0.85 + 0.15 * ao);
    }
    if (u.params.z > 0.0) {
        let f = fract(h / u.params.z);
        let wline = fwidth(h / u.params.z) * 1.5;
        let line = 1.0 - smoothstep(0.0, wline, min(f, 1.0 - f));
        col = mix(col, vec3<f32>(0.08, 0.08, 0.08), line * 0.6);
    }
    // Under water: darken with depth; the water pass draws the surface.
    let wl = water_lin(i.uv);
    if (h < wl) {
        let depth = clamp((wl - h) / 60.0, 0.0, 1.0);
        col = mix(col, vec3<f32>(0.02, 0.07, 0.10), 0.3 + 0.6 * depth);
    }
    col = fog(col, i.world, sun);
    return vec4<f32>(to_srgb(aces(col)), 1.0);
}

// ---------- water ----------

@vertex
fn vs_water(@builtin(vertex_index) vi: u32) -> VsOut {
    let n = u32(u.params.x);
    let cell = vi / 6u;
    let corner = vi % 6u;
    let cx = cell % n;
    let cy = cell / n;
    var ox = 0u; var oy = 0u;
    switch corner {
        case 0u: { ox = 0u; oy = 0u; }
        case 1u: { ox = 1u; oy = 0u; }
        case 2u: { ox = 0u; oy = 1u; }
        case 3u: { ox = 1u; oy = 0u; }
        case 4u: { ox = 1u; oy = 1u; }
        default: { ox = 0u; oy = 1u; }
    }
    let gx = f32(cx + ox) / f32(n);
    let gy = f32(cy + oy) / f32(n);
    let uv = vec2<f32>(gx, gy);
    let wl = water_lin(uv) * u.flags.w;
    let world = vec3<f32>(gx * u.extent.x, wl, gy * u.extent.y);
    var o: VsOut;
    o.pos = u.view_proj * vec4<f32>(world, 1.0);
    o.uv = uv;
    o.world = world;
    o.rel = world - u.eye.xyz;
    return o;
}

@fragment
fn fs_water(i: VsOut) -> @location(0) vec4<f32> {
    let ground = height_lin(i.uv) * u.flags.w;
    let depth = max(i.world.y - ground, 0.0);
    if (depth <= 0.0) { discard; }
    let sun = normalize(u.sun.xyz);
    let v = normalize(u.eye.xyz - i.world);
    // Small ripples via noise-perturbed normal.
    let r = vnoise(i.world.xz * 0.05) - 0.5;
    let n = normalize(vec3<f32>(r * 0.06, 1.0, (vnoise(i.world.xz * 0.05 + 7.3) - 0.5) * 0.06));
    let fres = 0.02 + 0.98 * pow(1.0 - max(dot(n, v), 0.0), 5.0);
    let refl = reflect(-v, n);
    let sky = sky_colour(refl, sun);
    let deep = vec3<f32>(0.02, 0.09, 0.13);
    let shallow = vec3<f32>(0.10, 0.32, 0.34);
    let body = mix(shallow, deep, 1.0 - exp(-depth * 0.08));
    let spec = pow(max(dot(refl, sun), 0.0), 200.0) * 1.5;
    var col = mix(body, sky, fres) + vec3<f32>(spec);
    let alpha = clamp(0.55 + depth * 0.1, 0.55, 0.92);
    // Shoreline foam.
    let foam = (1.0 - smoothstep(0.0, 1.5, depth)) * 0.5;
    col = mix(col, vec3<f32>(0.85), foam);
    col = fog(col, i.world, sun);
    return vec4<f32>(to_srgb(aces(col)), select(alpha, 1.0, u.flags.y > 0.5));
}

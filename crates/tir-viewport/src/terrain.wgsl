struct Uniforms {
    view_proj: mat4x4<f32>,
    sun: vec4<f32>,          // xyz direction (towards sun), w = ambient
    extent: vec4<f32>,       // size_x, size_y, height_min, height_max
    params: vec4<f32>,       // grid_n, overlay_mode, contour_interval_m, water_level_m
    flags: vec4<f32>,        // use_colour, is_2d, mask_present, exaggeration
};
@group(0) @binding(0) var<uniform> u: Uniforms;
@group(0) @binding(1) var height_tex: texture_2d<f32>;
@group(0) @binding(2) var colour_tex: texture_2d<f32>;
@group(0) @binding(3) var mask_tex: texture_2d<f32>;
@group(0) @binding(4) var samp: sampler;
@group(0) @binding(5) var csamp: sampler;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) world: vec3<f32>,
};

fn height_at(uv: vec2<f32>) -> f32 {
    return textureSampleLevel(height_tex, samp, uv, 0.0).r;
}

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> VsOut {
    // Two triangles per cell over an n×n grid; derive grid coords from the vertex index.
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
    let h = height_at(uv) * u.flags.w;
    let world = vec3<f32>(gx * u.extent.x, h, gy * u.extent.y);
    var o: VsOut;
    o.pos = u.view_proj * vec4<f32>(world, 1.0);
    o.uv = uv;
    o.world = world;
    return o;
}

fn palette(t: f32) -> vec3<f32> {
    // Default look: a terrain ramp by normalised height.
    let c0 = vec3<f32>(0.20, 0.42, 0.20);
    let c1 = vec3<f32>(0.48, 0.44, 0.32);
    let c2 = vec3<f32>(0.62, 0.60, 0.58);
    let c3 = vec3<f32>(0.97, 0.97, 1.0);
    if (t < 0.33) { return mix(c0, c1, t / 0.33); }
    if (t < 0.66) { return mix(c1, c2, (t - 0.33) / 0.33); }
    return mix(c2, c3, (t - 0.66) / 0.34);
}

@fragment
fn fs_main(i: VsOut) -> @location(0) vec4<f32> {
    let dims = vec2<f32>(textureDimensions(height_tex));
    let texel = 1.0 / dims;
    let mpp = u.extent.x / dims.x;
    let hl = height_at(i.uv - vec2<f32>(texel.x, 0.0));
    let hr = height_at(i.uv + vec2<f32>(texel.x, 0.0));
    let hd = height_at(i.uv - vec2<f32>(0.0, texel.y));
    let hu = height_at(i.uv + vec2<f32>(0.0, texel.y));
    let dx = (hr - hl) / (2.0 * mpp);
    let dy = (hu - hd) / (2.0 * mpp);
    let n = normalize(vec3<f32>(-dx, 1.0, -dy));
    let light = max(dot(n, normalize(u.sun.xyz)), 0.0);
    let shade = u.sun.w + (1.0 - u.sun.w) * light;
    let h = height_at(i.uv);
    let range = max(u.extent.w - u.extent.z, 1e-3);
    let t = clamp((h - u.extent.z) / range, 0.0, 1.0);
    var base = palette(t);
    if (u.flags.x > 0.5) { base = textureSample(colour_tex, csamp, i.uv).rgb; }
    var col = base * shade;
    let overlay = u32(u.params.y);
    if (overlay == 1u) {
        // slope overlay: steeper = redder
        let s = atan(sqrt(dx * dx + dy * dy)) / 1.5708;
        col = mix(col, vec3<f32>(1.0, 0.2, 0.1), clamp(s * 1.3, 0.0, 1.0) * 0.8);
    } else if (overlay == 2u && u.flags.z > 0.5) {
        let m = textureSample(mask_tex, samp, i.uv).r;
        col = mix(col, vec3<f32>(1.0, 0.85, 0.1), m * 0.85);
    } else if (overlay == 3u) {
        col = vec3<f32>(shade);
    }
    // Contours (2D view, or when interval > 0).
    if (u.params.z > 0.0) {
        let f = fract(h / u.params.z);
        let wline = fwidth(h / u.params.z) * 1.5;
        let line = 1.0 - smoothstep(0.0, wline, min(f, 1.0 - f));
        col = mix(col, vec3<f32>(0.1, 0.1, 0.1), line * 0.6);
    }
    // Water plane tint below the water level.
    if (h < u.params.w) {
        let depth = clamp((u.params.w - h) / 50.0, 0.0, 1.0);
        col = mix(col, vec3<f32>(0.05, 0.25, 0.45), 0.35 + 0.5 * depth);
    }
    return vec4<f32>(col, 1.0);
}

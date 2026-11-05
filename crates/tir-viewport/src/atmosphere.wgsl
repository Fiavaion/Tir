// The frame, group 0: the camera (View) and the air (Atmosphere), shared by every pass that
// draws into the picture (sky, terrain, water, and later foliage). Prepend this file to a
// pass's own WGSL. Mirrors atmosphere.rs and camera.rs.
//
// Sky: an analytic gradient from the horizon to the zenith plus the sun's glow, both set by
// turbidity on the CPU. Fog: exponential height fog integrated exactly along the view ray,
// fading towards the sky's colour in the same direction, so far terrain meets the sky without
// a band. Output: ACES tone map, then the exact sRGB curve unless the target encodes itself.

struct View {
    view_proj_rel: mat4x4<f32>, // projection × view rotation: takes positions relative to the eye
    eye: vec4<f32>,             // eye (drawn metres), w = 1 for the top-down view
    forward: vec4<f32>,         // unit view direction, w = 1 when the target stores sRGB itself
    ray_x: vec4<f32>,           // view-ray step per unit of normalised screen x (perspective)
    ray_y: vec4<f32>,           // ... and of screen y
    background: vec4<f32>,      // top-down backdrop, display sRGB; w = 1 when the eye is under water
};

// Seen from under water: everything fades to murky blue-green within a few metres.
const UNDERWATER_FOG: vec3<f32> = vec3<f32>(0.015, 0.075, 0.085);
const UNDERWATER_DENSITY: f32 = 0.18;

fn eye_under_water() -> bool {
    return view.background.w > 0.5;
}

struct Atmosphere {
    sun: vec4<f32>,            // unit direction towards the sun, w = ambient strength
    sun_colour: vec4<f32>,     // linear, strength included
    sky_ambient: vec4<f32>,
    ground_ambient: vec4<f32>,
    horizon: vec4<f32>,
    zenith: vec4<f32>,
    ground_haze: vec4<f32>,
    glow: vec4<f32>,           // sharp strength, sharp exponent, wide strength, wide exponent
    glow_colour: vec4<f32>,
    fog: vec4<f32>,            // density per metre at the base (0 = off), 1 / scale height, base height (m)
};

@group(0) @binding(0) var<uniform> view: View;
@group(0) @binding(1) var<uniform> atmos: Atmosphere;

fn top_down() -> bool {
    return view.eye.w > 0.5;
}

fn sun_dir() -> vec3<f32> {
    return atmos.sun.xyz;
}

// Sky radiance (linear) looking along unit `dir`.
fn sky_colour(dir: vec3<f32>) -> vec3<f32> {
    let up = max(dir.y, 0.0);
    var c = mix(atmos.horizon.rgb, atmos.zenith.rgb, pow(up, 0.55));
    let sd = max(dot(dir, sun_dir()), 0.0);
    let g = atmos.glow;
    c += atmos.glow_colour.rgb * (pow(sd, g.y) * g.x + pow(sd, g.w) * g.z);
    // Below the horizon: a neutral ground haze so the slab of terrain sits on something.
    if (dir.y < 0.0) {
        c = mix(c, atmos.ground_haze.rgb, clamp(-dir.y * 3.0, 0.0, 1.0));
    }
    return c;
}

// Fill light for a surface facing `n` (unit) with ambient occlusion `ao` (1 = open), given
// how much direct sun it gets (`direct`, Lambert × shadow, 0..1): the sky dome's own colour
// seen from that facing, plus sunlight bounced off the ground around it. Mostly where the sun
// does not reach, so slopes in shadow read as shaded ground, not black, while sunlit ground
// keeps its look.
const SKY_FILL: f32 = 0.7;
const BOUNCE_ALBEDO: f32 = 0.25;
fn shade_fill(n: vec3<f32>, ao: f32, direct: f32) -> vec3<f32> {
    let up = clamp(n.y * 0.5 + 0.5, 0.0, 1.0);
    let sky = mix(atmos.horizon.rgb, atmos.zenith.rgb, up) * up * SKY_FILL;
    // The lit ground a tilted face sees: more the steeper it is.
    let bounce = atmos.sun_colour.rgb * max(atmos.sun.y, 0.0) * BOUNCE_ALBEDO * (1.0 - up) * 2.0;
    return (sky * mix(1.0, ao, 0.4) + bounce) * (1.0 - 0.8 * clamp(direct, 0.0, 1.0));
}

// What fog fades to looking along `dir`: the sky just above the horizon there.
fn fog_colour(dir: vec3<f32>) -> vec3<f32> {
    let d = vec3<f32>(dir.x, max(dir.y, 0.0), dir.z);
    let l = length(d);
    if (l < 1e-6) { return sky_colour(vec3<f32>(1.0, 0.0, 0.0)); }
    return sky_colour(d / l);
}

// (1 − e^(−x)) / x: how the fog's density changes along a line climbing x scale heights.
fn fog_line_factor(x_in: f32) -> f32 {
    let x = clamp(x_in, -30.0, 30.0);
    if (abs(x) < 1e-3) { return 1.0 - 0.5 * x; }
    return (1.0 - exp(-x)) / x;
}

// Share of light from a point `rel` away from the eye that reaches it through the fog.
fn fog_transmittance(rel: vec3<f32>) -> f32 {
    let d0 = atmos.fog.x;
    if (d0 <= 0.0) { return 1.0; }
    let inv_h = atmos.fog.y;
    let at_eye = exp(clamp(-(view.eye.y - atmos.fog.z) * inv_h, -30.0, 30.0));
    return exp(-d0 * length(rel) * at_eye * fog_line_factor(rel.y * inv_h));
}

// `col` (linear) seen through the fog from the eye, at `rel` from it.
fn apply_fog(col: vec3<f32>, rel: vec3<f32>) -> vec3<f32> {
    if (top_down()) { return col; }
    if (eye_under_water()) {
        return mix(UNDERWATER_FOG, col * vec3<f32>(0.55, 0.8, 0.85), exp(-UNDERWATER_DENSITY * length(rel)));
    }
    let t = fog_transmittance(rel);
    if (t >= 1.0) { return col; }
    return mix(fog_colour(normalize(rel)), col, t);
}

fn aces(x: vec3<f32>) -> vec3<f32> {
    let a = 2.51; let b = 0.03; let c = 2.43; let d = 0.59; let e = 0.14;
    return clamp((x * (a * x + b)) / (x * (c * x + d) + e), vec3<f32>(0.0), vec3<f32>(1.0));
}

fn srgb_encode(c: vec3<f32>) -> vec3<f32> {
    return select(1.055 * pow(c, vec3<f32>(1.0 / 2.4)) - 0.055, c * 12.92, c <= vec3<f32>(0.0031308));
}

fn srgb_decode(c: vec3<f32>) -> vec3<f32> {
    return select(pow((c + 0.055) / 1.055, vec3<f32>(2.4)), c / 12.92, c <= vec3<f32>(0.04045));
}

// Display value (0..1, already as it should look) to what the target stores.
fn display_out(c: vec3<f32>) -> vec3<f32> {
    if (view.forward.w > 0.5) { return srgb_decode(c); }
    return c;
}

// Scene colour (linear light) to what the target stores: tone map, then encode unless the
// target is sRGB and encodes on write.
fn to_output(c: vec3<f32>) -> vec3<f32> {
    let d = aces(c);
    if (view.forward.w > 0.5) { return d; }
    return srgb_encode(d);
}

// ---------- sky ----------

struct SkyOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) ndc: vec2<f32>,
};

@vertex
fn vs_sky(@builtin(vertex_index) vi: u32) -> SkyOut {
    var o: SkyOut;
    let x = f32(i32(vi & 1u) * 4 - 1);
    let y = f32(i32(vi >> 1u) * 4 - 1);
    // Reverse-Z: 0 is infinitely far.
    o.pos = vec4<f32>(x, y, 0.0, 1.0);
    o.ndc = vec2<f32>(x, y);
    return o;
}

@fragment
fn fs_sky(i: SkyOut) -> @location(0) vec4<f32> {
    if (top_down()) {
        return vec4<f32>(display_out(view.background.rgb), 1.0);
    }
    if (eye_under_water()) {
        return vec4<f32>(to_output(UNDERWATER_FOG), 1.0);
    }
    let dir = normalize(view.forward.xyz + i.ndc.x * view.ray_x.xyz + i.ndc.y * view.ray_y.xyz);
    return vec4<f32>(to_output(sky_colour(dir)), 1.0);
}

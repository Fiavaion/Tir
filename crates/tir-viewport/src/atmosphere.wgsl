// The frame, group 0: the camera (View) and the air (Atmosphere), shared by every pass that
// draws into the picture (sky, terrain, water, and later foliage). Prepend this file to a
// pass's own WGSL. Mirrors atmosphere.rs and camera.rs.
//
// Sky: an analytic gradient from the horizon to the zenith, a paler band along the horizon,
// plus the sun's glow, all set by turbidity on the CPU (black for an airless sky). Fog:
// exponential height fog integrated exactly along the view ray, fading towards the sky's
// colour in the same direction, so far terrain meets the sky without a band and distant
// ridges layer into pale blue; under it, an optional thin valley mist. Output: ACES tone map,
// then the exact sRGB curve unless the target encodes itself.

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
    sun: vec4<f32>,            // unit direction towards the sun, w = skylight strength
    sun_colour: vec4<f32>,     // sunlight at the ground, linear, strength included
    horizon: vec4<f32>,
    zenith: vec4<f32>,
    ground_haze: vec4<f32>,
    glow: vec4<f32>,           // sharp strength, sharp exponent, wide strength, wide exponent
    glow_colour: vec4<f32>,
    fog: vec4<f32>,            // density per metre at the base (0 = off), 1 / scale height, base height (m)
    mist: vec4<f32>,           // the valley mist, as fog
    mist_colour: vec4<f32>,
    air: vec4<f32>,            // 1 = air, 0 = airless; the horizon band's strength; 1 = rain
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
    let horizon = atmos.horizon.rgb;
    var c = mix(horizon, atmos.zenith.rgb, pow(up, 0.5));
    // A paler band along the horizon, where the eye looks through the most air.
    c = mix(c, horizon * 1.08 + vec3<f32>(0.03), exp(-up * 18.0) * atmos.air.y);
    let sd = max(dot(dir, sun_dir()), 0.0);
    let g = atmos.glow;
    c += atmos.glow_colour.rgb * (pow(sd, g.y) * g.x + pow(sd, g.w) * g.z);
    // Well below the horizon, where no ground is drawn: a dim ground haze.
    if (dir.y < 0.0) {
        c = mix(c, atmos.ground_haze.rgb, clamp(-dir.y * 3.0, 0.0, 1.0));
    }
    return c;
}

// Light from the sky dome and the sunlit ground around on a surface facing `n` (unit) that
// sees `sky_open` (0..1) of the sky: the dome's own colour seen from that facing, plus
// sunlight bounced off the ground it sees instead: below it when it is tilted, and the
// slopes that hide the sky from it in a valley. Gullies and lee faces, which see less sky,
// darken and take on the ground's warmer light; without air only the bounce is left.
const BOUNCE_ALBEDO: f32 = 0.22;
fn ambient_light(n: vec3<f32>, sky_open: f32) -> vec3<f32> {
    let up = clamp(n.y * 0.5 + 0.5, 0.0, 1.0);
    let dome = mix(atmos.horizon.rgb, atmos.zenith.rgb, 0.35 + 0.35 * up);
    let sky = dome * up * sky_open * atmos.sun.w;
    let ground_seen = 2.0 * (1.0 - up) + 0.8 * up * (1.0 - sky_open);
    let bounce = atmos.sun_colour.rgb * max(atmos.sun.y, 0.0) * BOUNCE_ALBEDO * ground_seen;
    return sky + bounce;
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

// Share of light from a point `rel` away from the eye that reaches it through an exponential
// layer `f` (density at the base, 1 / scale height, base height).
fn layer_transmittance(rel: vec3<f32>, f: vec4<f32>) -> f32 {
    if (f.x <= 0.0) { return 1.0; }
    let at_eye = exp(clamp(-(view.eye.y - f.z) * f.y, -30.0, 30.0));
    return exp(-f.x * length(rel) * at_eye * fog_line_factor(rel.y * f.y));
}

// As layer_transmittance, for the valley mist, whose scale height is only tens of metres: the
// eye is then often more than 30 scale heights above the mist's base, where the clamped
// exponents above stop cancelling and the mist would veil the whole picture. The density
// integrated along the line is written as (e^−a − e^−b) / (b − a), with a and b the eye's
// and the point's heights in scale heights over the base, which never overflows.
fn mist_transmittance(rel: vec3<f32>, f: vec4<f32>) -> f32 {
    if (f.x <= 0.0) { return 1.0; }
    let a = max((view.eye.y - f.z) * f.y, -30.0);
    let b = max((view.eye.y + rel.y - f.z) * f.y, -30.0);
    var along: f32;
    if (abs(b - a) < 1e-3) {
        along = exp(-a) * (1.0 - 0.5 * (b - a));
    } else {
        along = (exp(-a) - exp(-b)) / (b - a);
    }
    return exp(-f.x * length(rel) * along);
}

// Share of light from a point `rel` away from the eye that reaches it through the fog.
fn fog_transmittance(rel: vec3<f32>) -> f32 {
    return layer_transmittance(rel, atmos.fog);
}

// `col` (linear) seen through the mist and the fog from the eye, at `rel` from it.
fn apply_fog(col: vec3<f32>, rel: vec3<f32>) -> vec3<f32> {
    if (top_down()) { return col; }
    if (eye_under_water()) {
        return mix(UNDERWATER_FOG, col * vec3<f32>(0.55, 0.8, 0.85), exp(-UNDERWATER_DENSITY * length(rel)));
    }
    var c = col;
    let tm = mist_transmittance(rel, atmos.mist);
    if (tm < 1.0) { c = mix(atmos.mist_colour.rgb, c, tm); }
    let t = fog_transmittance(rel);
    if (t >= 1.0) { return c; }
    // Light scattered in over a shorter path is a little bluer than the horizon sky it tends
    // to, never darker: middle-distance ridges layer pale blue, the farthest meet the sky.
    let inscatter = fog_colour(normalize(rel)) * mix(vec3<f32>(1.0), AERIAL_TINT, t);
    return mix(inscatter, c, t);
}

const AERIAL_TINT: vec3<f32> = vec3<f32>(0.92, 0.97, 1.03);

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

// The view ray through a point of the screen (normalised device x, y).
fn view_ray(ndc: vec2<f32>) -> vec3<f32> {
    return normalize(view.forward.xyz + ndc.x * view.ray_x.xyz + ndc.y * view.ray_y.xyz);
}

@fragment
fn fs_sky(i: SkyOut) -> @location(0) vec4<f32> {
    if (top_down()) {
        return vec4<f32>(display_out(view.background.rgb), 1.0);
    }
    if (eye_under_water()) {
        return vec4<f32>(to_output(UNDERWATER_FOG), 1.0);
    }
    return vec4<f32>(to_output(sky_colour(view_ray(i.ndc))), 1.0);
}

// Foliage: instanced placeholder plants and rocks on the terrain. Prefixed by atmosphere.wgsl,
// field.wgsl and terrain.wgsl (groups 0–2: frame, terrain, material); group 3 holds the
// instances and the per-layer draw distances (foliage.rs).
//
// Each instance is vec4(x, z (viewport frame, m), yaw + 8 × layer, scale). Plants stand on the
// drawn ground (`mesh_height` plus the near-eye micro-relief), so they never float or sink.
// Placeholder shapes per layer slot: conifer, broadleaf and shrubs as three crossed cards,
// grass and flowers as two, rocks as a jittered low-poly octahedron. Card silhouettes are
// worked out in the fragment shader. Far plants fade out with a screen-space dither.

struct Foliage {
    // Per layer: farthest drawn (m), height (m), half width (m), cards (0 = rock).
    layers: array<vec4<f32>, 8>,
};
@group(3) @binding(0) var<storage, read> plants: array<vec4<f32>>;
@group(3) @binding(1) var<uniform> fol: Foliage;

struct PlantOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) card: vec2<f32>,                       // u −1..1 across, v 0..1 up
    @location(1) rel: vec3<f32>,
    @location(2) @interpolate(flat) info: vec4<f32>,    // layer, fade, colour variation, shape seed
    @location(3) normal: vec3<f32>,
    @location(4) @interpolate(flat) tuv: vec2<f32>,     // terrain uv under the plant
};

fn plant_off() -> PlantOut {
    var o: PlantOut;
    o.pos = vec4<f32>(2.0, 2.0, 2.0, 1.0);
    o.card = vec2<f32>(0.0);
    o.rel = vec3<f32>(0.0);
    o.info = vec4<f32>(0.0);
    o.normal = vec3<f32>(0.0, 1.0, 0.0);
    o.tuv = vec2<f32>(0.0);
    return o;
}

@vertex
fn vs_plant(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> PlantOut {
    let d = plants[ii];
    let layer = u32(floor(d.z / 8.0));
    let yaw = d.z - f32(layer) * 8.0;
    let scale = d.w;
    let lp = fol.layers[min(layer, 7u)];
    let uv = clamp(d.xy / t.extent.xy, vec2<f32>(0.0), vec2<f32>(1.0));
    let ex = t.place.z;
    var y = mesh_height(uv) * ex;
    let base0 = vec3<f32>(d.x, y, d.y);
    let dist = length(base0 - view.eye.xyz);
    if (dist > lp.x) { return plant_off(); }
    let grade = length(textureSampleLevel(slope_tex, csamp, uv, 0.0).rg * ex);
    let amp = micro_amp(dist, grade);
    if (amp > 0.0) { y += micro_shape(world_pos(base0).xz) * amp; }
    let base = vec3<f32>(d.x, y, d.y);
    let seed = hash2(world_pos(base).xz * 0.731);
    var o: PlantOut;
    o.info = vec4<f32>(f32(layer), 1.0 - smoothstep(lp.x * 0.75, lp.x, dist), hash2(world_pos(base).xz * 1.37 + 5.0), seed);
    o.tuv = uv;
    var p: vec3<f32>;
    if (lp.w < 0.5) {
        // Rock: an octahedron with jittered corners, flat faces, sunk a little.
        let face = vi / 3u;
        let corner = vi % 3u;
        let r = lp.z * scale;
        var ring: array<vec3<f32>, 4>;
        for (var k = 0u; k < 4u; k++) {
            let a = yaw + f32(k) * 1.5708;
            let j = 0.75 + 0.5 * hash2(vec2<f32>(seed * 31.0 + f32(k), seed * 7.0));
            ring[k] = vec3<f32>(cos(a) * r * j, 0.15 * r, sin(a) * r * j * 0.8);
        }
        let top = vec3<f32>(0.1 * r * (seed - 0.5), lp.y * scale * (0.6 + 0.6 * seed), 0.0);
        let bottom = vec3<f32>(0.0, -0.5 * r, 0.0);
        var tri: array<vec3<f32>, 3>;
        if (face < 4u) {
            tri = array<vec3<f32>, 3>(ring[face], ring[(face + 1u) % 4u], top);
        } else {
            let f = face - 4u;
            tri = array<vec3<f32>, 3>(ring[(f + 1u) % 4u], ring[f], bottom);
        }
        var n = normalize(cross(tri[1] - tri[0], tri[2] - tri[0]));
        let mid = (tri[0] + tri[1] + tri[2]) / 3.0 - vec3<f32>(0.0, 0.1 * r, 0.0);
        if (dot(n, mid) < 0.0) { n = -n; }
        o.normal = n;
        o.card = vec2<f32>(0.0, f32(corner) * 0.5);
        p = base + tri[corner];
    } else {
        // Cards crossing at the plant's centre.
        let cards = u32(lp.w);
        let card = vi / 6u;
        let k = vi % 6u;
        var cu = array<f32, 6>(-1.0, 1.0, 1.0, -1.0, 1.0, -1.0);
        var cv = array<f32, 6>(0.0, 0.0, 1.0, 0.0, 1.0, 1.0);
        let u = cu[k];
        let v = cv[k];
        let a = yaw + f32(card) * 3.14159 / f32(max(cards, 1u));
        let across = vec3<f32>(cos(a), 0.0, sin(a));
        let h = lp.y * scale;
        let w = lp.z * scale;
        // Plants lean their normals outwards and up, so a crown is lit like a rounded mass.
        o.normal = normalize(vec3<f32>(-across.z, 0.0, across.x) * 0.3 + across * u * 0.6 + vec3<f32>(0.0, 0.4 + 0.6 * v, 0.0));
        o.card = vec2<f32>(u, v);
        p = base + across * (u * w) + vec3<f32>(0.0, v * h - 0.05 * h, 0.0);
    }
    o.rel = p - view.eye.xyz;
    o.pos = view.view_proj_rel * vec4<f32>(o.rel, 1.0);
    return o;
}

// Card silhouettes: true where the card shows plant.
fn plant_shape(layer: u32, c: vec2<f32>, seed: f32) -> vec2<f32> {
    // Returns (inside 0/1, part: 0 = foliage, 1 = trunk / stem, 2 = flower).
    let u = c.x;
    let v = c.y;
    let au = abs(u);
    let jag = vnoise(vec2<f32>(v * 18.0 + seed * 40.0, u * 4.0)) - 0.5;
    switch layer {
        case 0u: { // conifer: a tiered cone on a short trunk
            if (v < 0.12 && au < 0.07) { return vec2<f32>(1.0, 1.0); }
            let tier = fract(v * 6.0 + seed);
            let wdt = (1.0 - v) * (0.75 + 0.25 * (1.0 - tier)) + jag * 0.12;
            return vec2<f32>(select(0.0, 1.0, v >= 0.08 && au < wdt), 0.0);
        }
        case 1u: { // broadleaf: a lumpy crown on a trunk
            if (v < 0.4 && au < 0.06 + 0.02 * (0.4 - v)) { return vec2<f32>(1.0, 1.0); }
            let e = (u / 0.95) * (u / 0.95) + ((v - 0.62) / 0.38) * ((v - 0.62) / 0.38);
            let lump = vnoise(c * 5.0 + seed * 13.0) * 0.45;
            return vec2<f32>(select(0.0, 1.0, e < 0.75 + lump), 0.0);
        }
        case 2u: { // shrubs: a low rounded bush
            let e = u * u + ((v - 0.45) / 0.55) * ((v - 0.45) / 0.55);
            return vec2<f32>(select(0.0, 1.0, e < 0.7 + vnoise(c * 6.0 + seed * 9.0) * 0.4), 0.0);
        }
        case 3u: { // grass: a tuft of blades
            let b = fract(u * 2.5 + seed * 3.0);
            let blade = abs(b - 0.5) * 2.0;
            return vec2<f32>(select(0.0, 1.0, blade < (1.0 - v) * 0.9), 0.0);
        }
        default: { // flowers: stems with a bloom at the top
            let b = fract(u * 1.5 + seed * 3.0);
            let stem = abs(b - 0.5) * 2.0;
            if (v > 0.7) {
                let dy = (v - 0.85) / 0.15;
                let dx = (b - 0.5) / 0.22;
                return vec2<f32>(select(0.0, 1.0, dx * dx + dy * dy < 1.0), 2.0);
            }
            return vec2<f32>(select(0.0, 1.0, stem < 0.12), 1.0);
        }
    }
}

fn plant_colour(layer: u32, part: f32, tone: f32) -> vec3<f32> {
    if (part > 1.5) {
        // Blooms: yellow, white or violet.
        if (tone < 0.4) { return vec3<f32>(0.75, 0.6, 0.08); }
        if (tone < 0.7) { return vec3<f32>(0.8, 0.8, 0.75); }
        return vec3<f32>(0.35, 0.15, 0.55);
    }
    if (part > 0.5) { return vec3<f32>(0.12, 0.08, 0.05); }
    var c: vec3<f32>;
    switch layer {
        case 0u: { c = vec3<f32>(0.035, 0.075, 0.04); }
        case 1u: { c = vec3<f32>(0.07, 0.13, 0.035); }
        case 2u: { c = vec3<f32>(0.09, 0.12, 0.045); }
        case 3u: { c = vec3<f32>(0.12, 0.17, 0.045); }
        case 4u: { c = vec3<f32>(0.08, 0.14, 0.04); }
        default: { c = vec3<f32>(0.20, 0.19, 0.17); }
    }
    return c * (0.8 + 0.4 * tone);
}

@fragment
fn fs_plant(i: PlantOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    // Fade out far away with a stable screen-space dither.
    if (hash2(floor(i.pos.xy)) > i.info.y) { discard; }
    let layer = u32(i.info.x);
    var n = normalize(i.normal);
    var albedo: vec3<f32>;
    var wrap = 0.0;
    if (layer >= 5u) {
        let wp = world_pos(i.rel + view.eye.xyz);
        albedo = plant_colour(layer, 0.0, i.info.z) * (0.8 + 0.4 * vnoise(wp.xz * 3.0 + wp.y * 2.0));
    } else {
        let s = plant_shape(layer, i.card, i.info.w);
        if (s.x < 0.5) { discard; }
        albedo = plant_colour(layer, s.y, i.info.z);
        // Darker low in the crown, where less light gets in.
        albedo *= 0.55 + 0.45 * clamp(i.card.y * 1.3, 0.0, 1.0);
        if (!front) { n = vec3<f32>(-n.x, n.y, -n.z); }
        wrap = 0.35;
    }
    let sun = sun_dir();
    let shadow = textureSampleLevel(shadow_tex, csamp, i.tuv, 0.0).r;
    let ndl = max(dot(n, sun), 0.0) * (1.0 - wrap) + wrap * abs(dot(n, sun));
    let sky_amb = atmos.sky_ambient.rgb * (0.5 + 0.5 * n.y);
    let ground_amb = atmos.ground_ambient.rgb * (0.5 - 0.5 * n.y);
    let ambient = (sky_amb + ground_amb) * (0.6 + 1.6 * atmos.sun.w);
    var col = albedo * (atmos.sun_colour.rgb * ndl * shadow + ambient);
    col = apply_fog(col, i.rel);
    return vec4<f32>(to_output(col), 1.0);
}

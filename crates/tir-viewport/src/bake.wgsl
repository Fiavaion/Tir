// Baked terrain data, drawn into textures with a full-screen triangle so the frame's shading
// reads one filtered texel instead of marching per pixel:
// - fs_slopes: the height's slope along x and z (m per m, not exaggerated), once per view;
// - fs_shadow: soft sun shadow (1 = lit), again whenever the sun or exaggeration changes.
// Prefixed by field.wgsl.

struct Bake {
    extent: vec4<f32>,  // size x, size y (m), highest height (m), exaggeration
    sun: vec4<f32>,     // unit direction towards the sun, w = shadows on (0/1)
};
@group(0) @binding(0) var<uniform> b: Bake;
@group(0) @binding(1) var height_tex: texture_2d<f32>;
@group(0) @binding(2) var samp: sampler;
@group(0) @binding(3) var slope_tex: texture_2d<f32>;
@group(0) @binding(4) var lsamp: sampler;

struct FullOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_full(@builtin(vertex_index) vi: u32) -> FullOut {
    var o: FullOut;
    let x = f32(i32(vi & 1u) * 4 - 1);
    let y = f32(i32(vi >> 1u) * 4 - 1);
    o.pos = vec4<f32>(x, y, 0.0, 1.0);
    // Texture rows run down the screen.
    o.uv = vec2<f32>(x * 0.5 + 0.5, 0.5 - y * 0.5);
    return o;
}

// Metres per height texel along x and z.
fn cell_m() -> vec2<f32> {
    return b.extent.xy / vec2<f32>(textureDimensions(height_tex));
}

// Fourth-order central differences (−h₊₂ + 8h₊₁ − 8h₋₁ + h₋₂) / 12: features three to four
// cells across keep about 0.6–0.85 of their slope, where the plain two-cell difference kept
// 0.4–0.65, so the shading shows the detail the height field holds. Exact on a plane.
// Beside a step the stencil rings: on the flat a cell behind a cliff's rim, or in front of its
// foot, it reads a slope the wrong way, as steep as the cliff is tall over twelve cells (a
// 40 m wall on 1 m cells: 73° facing away), which drew dark specks along every rim. Its
// sharpening is held to at most the two-cell difference's own size, so it never turns the
// slope round; elsewhere it is the same.
fn sharpened(a2: f32, a1: f32, b1: f32, b2: f32) -> f32 {
    let g2 = (a1 - b1) * 0.5;
    let extra = (g2 - (a2 - b2) * 0.25) / 3.0;
    return g2 + clamp(extra, -abs(g2), abs(g2));
}

@fragment
fn fs_slopes(i: FullOut) -> @location(0) vec4<f32> {
    let texel = 1.0 / vec2<f32>(textureDimensions(height_tex));
    let m = cell_m();
    let ox = vec2<f32>(texel.x, 0.0);
    let oy = vec2<f32>(0.0, texel.y);
    let gx = sharpened(height_lin(i.uv + 2.0 * ox), height_lin(i.uv + ox),
        height_lin(i.uv - ox), height_lin(i.uv - 2.0 * ox));
    let gy = sharpened(height_lin(i.uv + 2.0 * oy), height_lin(i.uv + oy),
        height_lin(i.uv - oy), height_lin(i.uv - 2.0 * oy));
    return vec4<f32>(gx / m.x, gy / m.y, 0.0, 1.0);
}

const SHADOW_SHARPNESS: f32 = 14.0;

// Soft shadow: march towards the sun over the height field (Quilez-style penumbra), in drawn
// metres, starting half a cell off the surface along its normal.
@fragment
fn fs_shadow(i: FullOut) -> @location(0) vec4<f32> {
    let l = b.sun.xyz;
    if (b.sun.w < 0.5 || l.y <= 0.02) { return vec4<f32>(1.0); }
    let ex = b.extent.w;
    let m = cell_m();
    let step = min(m.x, m.y);
    let sl = textureSampleLevel(slope_tex, lsamp, i.uv, 0.0).rg * ex;
    let n = normalize(vec3<f32>(-sl.x, 1.0, -sl.y));
    let p = vec3<f32>(i.uv.x * b.extent.x, height_lin(i.uv) * ex, i.uv.y * b.extent.y) + n * step * 0.5;
    var t = step * 1.5;
    var s = 1.0;
    let hmax = b.extent.z * ex;
    // Steps of at least a quarter cell where the ray passes close: at a whole cell a ray could
    // step over the very top of a sharp rim, and whether it did changed from one texel to the
    // next, so a rim's shadow had teeth along its edge. The shortest step grows by 1% of the
    // way out, so a ray grazing a long slope still reaches some 64 cells, as it did.
    for (var k = 0; k < 192; k++) {
        let q = p + l * t;
        if (q.y > hmax) { break; }
        let uv = vec2<f32>(q.x / b.extent.x, q.z / b.extent.y);
        if (uv.x < 0.0 || uv.y < 0.0 || uv.x > 1.0 || uv.y > 1.0) { break; }
        let d = q.y - height_lin(uv) * ex;
        if (d < 0.0) { return vec4<f32>(0.0); }
        // Penumbra width: a narrow one, so shaded faces read as shadow, not a soft smudge.
        s = min(s, SHADOW_SHARPNESS * d / t);
        t += clamp(d * 0.6, max(step * 0.25, t * 0.01), step * 24.0);
    }
    return vec4<f32>(clamp(s, 0.0, 1.0));
}

// Height-field reads shared by the terrain and bake passes. The including module declares
// `height_tex` (R32Float, not filterable) and `samp` (a non-filtering, clamp-to-edge sampler).

fn height_at(uv: vec2<f32>) -> f32 {
    return textureSampleLevel(height_tex, samp, uv, 0.0).r;
}

// Bilinear height (metres, not exaggerated) from the non-filterable R32 texture.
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

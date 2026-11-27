//! The ground a walker stands on: the exact surface the viewport draws, worked out on the CPU.
//!
//! The terrain mesh has one vertex per mesh grid point (`uv = g / n`), each placed at the
//! height texture's bilinear height there (`height_lin` in field.wgsl), and splits every cell
//! into the triangles (a, b, c) and (b, d, c), with a, b, c, d the cell's corners at
//! (0, 0), (1, 0), (0, 1) and (1, 1). [`Ground::height`] interpolates over those same
//! triangles, so the walker's feet meet the drawn ground (the near-eye rings refine the same
//! triangles, see `terrain.wgsl` `mesh_height`).
//!
//! Positions are in the viewport's frame: x and z across the extent from its corner (metres),
//! y up in drawn metres (heights times the exaggeration).

use glam::{Vec2, Vec3};
use std::sync::Arc;
use tir_core::Field;

/// Water levels at or below this are dry (prepare.rs `DRY`).
const DRY: f32 = -1.0e8;

/// The drawn surface and the water on it.
#[derive(Clone)]
pub struct Ground {
    /// The height texture's texels (the field itself unless it was averaged down for display).
    texels: Arc<Field>,
    /// Mesh cells along x and z.
    cells: (u32, u32),
    size: [f32; 2],
    exaggeration: f32,
    /// Water levels (metres) at any resolution, ≤ `DRY` where dry.
    water: Option<Arc<Field>>,
    /// A flat sea level (metres), or `NEG_INFINITY`.
    sea_m: f32,
}

impl Ground {
    /// The surface of `texels` drawn on a mesh of `cells` (see [`crate::mesh_dims`]) at
    /// `exaggeration`.
    pub fn new(texels: Arc<Field>, cells: (u32, u32), exaggeration: f32) -> Self {
        let size = texels.extent.size_m;
        Ground {
            texels,
            cells: (cells.0.max(1), cells.1.max(1)),
            size,
            exaggeration,
            water: None,
            sea_m: f32::NEG_INFINITY,
        }
    }

    /// The surface as a full-resolution field draws it (mesh cells from its size).
    pub fn from_field(field: Arc<Field>, exaggeration: f32) -> Self {
        let cells = crate::mesh_dims(field.w, field.h);
        Self::new(field, cells, exaggeration)
    }

    /// With water: per-texel levels (metres, ≤ −1e8 dry) and a flat sea level (or
    /// `NEG_INFINITY`).
    pub fn with_water(mut self, water: Option<Arc<Field>>, sea_m: f32) -> Self {
        self.water = water;
        self.sea_m = sea_m;
        self
    }

    /// Width and depth of the ground, metres.
    pub fn size(&self) -> [f32; 2] {
        self.size
    }

    pub fn exaggeration(&self) -> f32 {
        self.exaggeration
    }

    /// Mesh cells along x and z.
    pub fn cells(&self) -> (u32, u32) {
        self.cells
    }

    /// Bilinear height of the texels at `uv` (metres), as `height_lin` reads it.
    fn texel_bilinear(&self, u: f32, v: f32) -> f32 {
        let f = &*self.texels;
        let px = u * f.w as f32 - 0.5;
        let py = v * f.h as f32 - 0.5;
        let (x0, y0) = (px.floor(), py.floor());
        let (fx, fy) = (px - x0, py - y0);
        let ix = |i: f32| (i as i64).clamp(0, f.w as i64 - 1) as u32;
        let iy = |i: f32| (i as i64).clamp(0, f.h as i64 - 1) as u32;
        let h00 = f.get(ix(x0), iy(y0));
        let h10 = f.get(ix(x0 + 1.0), iy(y0));
        let h01 = f.get(ix(x0), iy(y0 + 1.0));
        let h11 = f.get(ix(x0 + 1.0), iy(y0 + 1.0));
        let a = h00 + (h10 - h00) * fx;
        let b = h01 + (h11 - h01) * fx;
        a + (b - a) * fy
    }

    /// Drawn height of mesh vertex (gx, gz).
    pub fn vertex(&self, gx: u32, gz: u32) -> f32 {
        let (nx, nz) = self.cells;
        let u = gx.min(nx) as f32 / nx as f32;
        let v = gz.min(nz) as f32 / nz as f32;
        self.texel_bilinear(u, v) * self.exaggeration
    }

    /// Drawn height (metres) of the mesh at (x, z), clamped to the extent.
    pub fn height(&self, x: f32, z: f32) -> f32 {
        let (nx, nz) = self.cells;
        let gx = (x / self.size[0] * nx as f32).clamp(0.0, nx as f32);
        let gz = (z / self.size[1] * nz as f32).clamp(0.0, nz as f32);
        let i = (gx.floor() as u32).min(nx - 1);
        let j = (gz.floor() as u32).min(nz - 1);
        let fx = gx - i as f32;
        let fz = gz - j as f32;
        let b = self.vertex(i + 1, j);
        let c = self.vertex(i, j + 1);
        if fx + fz <= 1.0 {
            let a = self.vertex(i, j);
            a + (b - a) * fx + (c - a) * fz
        } else {
            let d = self.vertex(i + 1, j + 1);
            d + (c - d) * (1.0 - fx) + (b - d) * (1.0 - fz)
        }
    }

    /// The highest ground under a disc of `radius` around (x, z): the centre and four points
    /// on its rim.
    pub fn support(&self, x: f32, z: f32, radius: f32) -> f32 {
        self.support_point(x, z, radius).1
    }

    /// The point of the five that the body rests on, and its height.
    pub fn support_point(&self, x: f32, z: f32, radius: f32) -> (Vec2, f32) {
        let mut best = (Vec2::new(x, z), self.height(x, z));
        for (dx, dz) in [(1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
            let p = Vec2::new(x + dx * radius, z + dz * radius);
            let h = self.height(p.x, p.y);
            if h > best.1 {
                best = (p, h);
            }
        }
        best
    }

    /// Rise of the ground per metre along x and z at (x, z), over `half` metres either side.
    pub fn gradient(&self, x: f32, z: f32, half: f32) -> Vec2 {
        Vec2::new(
            (self.height(x + half, z) - self.height(x - half, z)) / (2.0 * half),
            (self.height(x, z + half) - self.height(x, z - half)) / (2.0 * half),
        )
    }

    /// Drawn water level at (x, z), or `None` where dry: the wet texels around it averaged
    /// bilinearly (a dry neighbour never pulls the level down), and the sea level, whichever
    /// is higher. Mirrors `water_lin` in terrain.wgsl.
    pub fn water_level(&self, x: f32, z: f32) -> Option<f32> {
        let mut level = f32::NEG_INFINITY;
        if let Some(w) = &self.water {
            let px = (x / self.size[0]) * w.w as f32 - 0.5;
            let py = (z / self.size[1]) * w.h as f32 - 0.5;
            let (x0, y0) = (px.floor(), py.floor());
            let (fx, fy) = (px - x0, py - y0);
            let ix = |i: f32| (i as i64).clamp(0, w.w as i64 - 1) as u32;
            let iy = |i: f32| (i as i64).clamp(0, w.h as i64 - 1) as u32;
            let v = [
                w.get(ix(x0), iy(y0)),
                w.get(ix(x0 + 1.0), iy(y0)),
                w.get(ix(x0), iy(y0 + 1.0)),
                w.get(ix(x0 + 1.0), iy(y0 + 1.0)),
            ];
            let wts = [
                (1.0 - fx) * (1.0 - fy),
                fx * (1.0 - fy),
                (1.0 - fx) * fy,
                fx * fy,
            ];
            let (mut sw, mut sv, mut n, mut sum) = (0.0, 0.0, 0.0, 0.0);
            for k in 0..4 {
                if v[k] > DRY {
                    sw += wts[k];
                    sv += wts[k] * v[k];
                    n += 1.0;
                    sum += v[k];
                }
            }
            if sw > 1e-6 {
                level = sv / sw;
            } else if n > 0.0 {
                level = sum / n;
            }
        }
        level = level.max(self.sea_m);
        level
            .is_finite()
            .then_some(level * self.exaggeration)
            .filter(|_| level > DRY)
    }

    /// Water depth over the ground at (x, z), drawn metres (0 where dry).
    pub fn water_depth(&self, x: f32, z: f32) -> f32 {
        self.water_level(x, z)
            .map(|l| (l - self.height(x, z)).max(0.0))
            .unwrap_or(0.0)
    }

    /// Whether a point is under the water surface.
    pub fn under_water(&self, p: Vec3) -> bool {
        self.water_level(p.x, p.z)
            .is_some_and(|l| p.y < l && self.height(p.x, p.z) < l)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::Extent;

    /// An independent reading of the mesh: build the triangles as the renderer indexes them
    /// and find the one under the point by its barycentric coordinates.
    fn mesh_height(g: &Ground, x: f32, z: f32) -> f32 {
        let (nx, nz) = g.cells();
        let s = g.size();
        // In double precision, so the reference is exact to well under the tolerance.
        let vpos = |gx: u32, gz: u32| {
            glam::DVec3::new(
                gx as f64 / nx as f64 * s[0] as f64,
                g.vertex(gx, gz) as f64,
                gz as f64 / nz as f64 * s[1] as f64,
            )
        };
        let i = ((x / s[0] * nx as f32) as u32).min(nx - 1);
        let j = ((z / s[1] * nz as f32) as u32).min(nz - 1);
        let (a, b, c, d) = (
            vpos(i, j),
            vpos(i + 1, j),
            vpos(i, j + 1),
            vpos(i + 1, j + 1),
        );
        let (x, z) = (x as f64, z as f64);
        for [p, q, r] in [[a, b, c], [b, d, c]] {
            let v0 = glam::DVec2::new(q.x - p.x, q.z - p.z);
            let v1 = glam::DVec2::new(r.x - p.x, r.z - p.z);
            let v2 = glam::DVec2::new(x - p.x, z - p.z);
            let den = v0.x * v1.y - v1.x * v0.y;
            let l1 = (v2.x * v1.y - v1.x * v2.y) / den;
            let l2 = (v0.x * v2.y - v2.x * v0.y) / den;
            let l0 = 1.0 - l1 - l2;
            if l0 >= -1e-6 && l1 >= -1e-6 && l2 >= -1e-6 {
                return (p.y * l0 + q.y * l1 + r.y * l2) as f32;
            }
        }
        panic!("no triangle under {x} {z}");
    }

    fn rough(w: u32, h: u32, size: f32) -> Field {
        Field::from_fn(w, h, Extent::square(size), |x, y| {
            let (x, y) = (x as f32, y as f32);
            // Steep, rough ground: up to about 4 m of rise per cell.
            40.0 * (x * 0.07).sin() * (y * 0.05).cos()
                + 4.0 * ((x * 0.3 + y * 0.2).sin())
                + 1.5 * (x * y * 0.01).cos()
        })
    }

    #[test]
    fn the_ground_matches_the_drawn_mesh_within_a_tenth_of_a_millimetre() {
        // One mesh cell per texel, and a mesh coarser than the texels (MESH_MAX-style).
        for (field, cells) in [
            (rough(64, 64, 256.0), None),
            (rough(96, 80, 500.0), Some((48, 40))),
        ] {
            let f = Arc::new(field);
            let g = match cells {
                Some(c) => Ground::new(f.clone(), c, 1.5),
                None => Ground::from_field(f.clone(), 1.5),
            };
            let s = g.size();
            let mut seed = 12345u32;
            let mut rnd = || {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed >> 8) as f32 / (1u32 << 24) as f32
            };
            for _ in 0..5000 {
                let (x, z) = (rnd() * s[0], rnd() * s[1]);
                let (a, b) = (g.height(x, z), mesh_height(&g, x, z));
                assert!(
                    (a - b).abs() < 1e-4 * a.abs().max(1.0),
                    "{x} {z}: {a} vs {b}"
                );
            }
        }
    }

    #[test]
    fn mesh_vertices_read_the_texels_as_the_shader_does() {
        let f = Arc::new(rough(32, 32, 128.0));
        let g = Ground::from_field(f.clone(), 1.0);
        // A vertex at a texel corner: the mean of the four texels around it.
        let want = (f.get(4, 6) + f.get(5, 6) + f.get(4, 7) + f.get(5, 7)) / 4.0;
        assert!((g.vertex(5, 7) - want).abs() < 1e-4);
        // Corners of the map: the corner texel.
        assert!((g.vertex(0, 0) - f.get(0, 0)).abs() < 1e-5);
        assert!((g.vertex(32, 32) - f.get(31, 31)).abs() < 1e-5);
    }

    #[test]
    fn water_depth_reads_wet_texels_and_the_sea() {
        let f = Arc::new(Field::from_fn(16, 16, Extent::square(160.0), |x, _| {
            x as f32 - 4.0
        }));
        let water = Arc::new(Field::from_fn(16, 16, Extent::square(160.0), |x, _| {
            if x < 8 { 2.0 } else { -1.0e9 }
        }));
        let g = Ground::from_field(f, 1.0).with_water(Some(water), f32::NEG_INFINITY);
        // Deep near x = 0 (ground about −4 m), dry far east.
        assert!(g.water_depth(5.0, 80.0) > 4.0);
        assert_eq!(g.water_depth(150.0, 80.0), 0.0);
        assert!(g.under_water(Vec3::new(5.0, 0.0, 80.0)));
        assert!(!g.under_water(Vec3::new(5.0, 3.0, 80.0)));
    }
}

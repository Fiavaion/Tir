//! Picking the terrain under the pointer: a ray from the camera marched against the cooked
//! height field on the CPU, in the viewport's frame (x and z across the extent from 0, y up,
//! heights times the view's exaggeration). The brush and the path tools both start here.
//! World coordinates are the frame's plus the extent's origin ([`Surface::world_xz`]).

use crate::{SceneBounds, ViewCamera};
use glam::Vec3;
use tir_core::Field;

/// The surface the viewport draws: a height field shown at `exaggeration`.
pub struct Surface<'a> {
    pub field: &'a Field,
    /// Lowest and highest height in the field, metres (the renderer keeps this).
    pub range: (f32, f32),
    pub exaggeration: f32,
}

impl<'a> Surface<'a> {
    pub fn new(field: &'a Field, exaggeration: f32) -> Self {
        Surface {
            field,
            range: field.min_max(),
            exaggeration,
        }
    }

    /// Drawn height at the viewport point (x, z), metres (bilinear, clamped to the edges),
    /// as the vertex shader places it.
    pub fn height_at(&self, x: f32, z: f32) -> f32 {
        let f = self.field;
        let px = x / f.extent.size_m[0] * f.w as f32;
        let pz = z / f.extent.size_m[1] * f.h as f32;
        f.sample(px, pz) * self.exaggeration
    }

    /// The drawn heights the surface spans.
    pub fn bounds(&self) -> SceneBounds {
        let e = self.exaggeration;
        SceneBounds::new(self.range.0 * e, self.range.1 * e)
    }

    /// World position (metres) of a point in the viewport's frame.
    pub fn world_xz(&self, p: Vec3) -> [f32; 2] {
        let o = self.field.extent.origin_m;
        [p.x + o[0], p.z + o[1]]
    }

    /// The first point where the ray `origin + t·dir` (t ≥ 0) meets the surface inside the
    /// extent, if it does.
    pub fn hit(&self, origin: Vec3, dir: Vec3) -> Option<Vec3> {
        let f = self.field;
        let size = f.extent.size_m;
        let e = self.exaggeration;
        let (lo, hi) = (self.range.0 * e, self.range.1 * e);
        let (lo, hi) = (lo.min(hi) - 1.0, lo.max(hi) + 1.0);
        let dir = dir.normalize_or_zero();
        if dir == Vec3::ZERO {
            return None;
        }
        // Clip the ray to the box around the surface.
        let (mut t0, mut t1) = (0.0f32, f32::INFINITY);
        for (o, d, a, b) in [
            (origin.x, dir.x, 0.0, size[0]),
            (origin.y, dir.y, lo, hi),
            (origin.z, dir.z, 0.0, size[1]),
        ] {
            if d.abs() < 1e-9 {
                if o < a || o > b {
                    return None;
                }
                continue;
            }
            let (ta, tb) = ((a - o) / d, (b - o) / d);
            t0 = t0.max(ta.min(tb));
            t1 = t1.min(ta.max(tb));
        }
        if t0 > t1 {
            return None;
        }
        // March in steps of half a pixel across the ground (or an eighth of the box's height
        // for a ray looking straight down), then bisect the step where the ray goes under.
        let mpp = (size[0] / f.w as f32).min(size[1] / f.h as f32);
        let across = (dir.x * dir.x + dir.z * dir.z).sqrt();
        let step = (0.5 * mpp / across.max(1e-6))
            .min((hi - lo) / 8.0 / dir.y.abs().max(1e-6))
            .max((t1 - t0) / 20_000.0);
        let below = |t: f32| {
            let p = origin + dir * t;
            p.y <= self.height_at(p.x, p.z)
        };
        if below(t0) {
            return Some(origin + dir * t0);
        }
        let mut a = t0;
        while a < t1 {
            let b = (a + step).min(t1);
            if below(b) {
                let (mut l, mut r) = (a, b);
                for _ in 0..24 {
                    let m = 0.5 * (l + r);
                    if below(m) {
                        r = m;
                    } else {
                        l = m;
                    }
                }
                let p = origin + dir * r;
                return Some(Vec3::new(p.x, self.height_at(p.x, p.z), p.z));
            }
            a = b;
        }
        None
    }

    /// The surface under a screen point (`ndc` −1..1, y up) seen through `camera`.
    pub fn pick(&self, camera: &dyn ViewCamera, ndc: [f32; 2], aspect: f32) -> Option<Vec3> {
        let (origin, dir) = camera.frame(aspect, self.bounds()).ray(ndc);
        self.hit(origin, dir)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Camera;
    use tir_core::Extent;

    fn ramp() -> Field {
        // Heights rise 0.25 m per metre east: 0 at x = 0, 250 m at x = 1000.
        Field::from_fn(200, 200, Extent::square(1000.0), |x, _| {
            (x as f32 + 0.5) * 5.0 * 0.25
        })
    }

    #[test]
    fn looking_straight_down_hits_the_ramp_under_the_pointer() {
        let f = ramp();
        let s = Surface::new(&f, 1.0);
        let mut cam = Camera::for_extent(1000.0);
        cam.two_d = true;
        for (nx, ny) in [(0.0, 0.0), (0.5, -0.3), (-0.8, 0.6)] {
            let p = s.pick(&cam, [nx, ny], 1.0).unwrap();
            let ground = cam.ground_point(nx, ny, 1.0).unwrap();
            assert!((p.x - ground.0).abs() < 0.5 && (p.z - ground.1).abs() < 0.5);
            assert!((p.y - 0.25 * p.x).abs() < 1.0, "{p}");
        }
    }

    #[test]
    fn a_perspective_ray_lands_on_the_surface_and_projects_back_to_the_pointer() {
        let f = Field::from_fn(256, 256, Extent::square(4000.0), |x, y| {
            let (u, v) = (x as f32 / 256.0 - 0.5, y as f32 / 256.0 - 0.5);
            900.0 * (-(u * u + v * v) * 12.0).exp()
        });
        for e in [1.0, 2.0] {
            let s = Surface::new(&f, e);
            let cam = Camera::for_terrain(4000.0, 300.0);
            for (nx, ny) in [(0.0, 0.0), (0.3, -0.2), (-0.4, -0.5), (0.1, 0.25)] {
                let p = s.pick(&cam, [nx, ny], 1.5).expect("hits the terrain");
                assert!((p.y - s.height_at(p.x, p.z)).abs() < 0.5, "on the surface");
                let back = cam.project(p, 1.5).unwrap();
                assert!(
                    (back[0] - nx).abs() < 2e-3 && (back[1] - ny).abs() < 2e-3,
                    "{back:?} vs {nx} {ny}"
                );
            }
        }
    }

    #[test]
    fn world_positions_add_the_extents_origin() {
        let f = Field::new(
            4,
            4,
            Extent {
                origin_m: [1000.0, -500.0],
                size_m: [40.0, 40.0],
            },
        );
        let s = Surface::new(&f, 1.0);
        assert_eq!(s.world_xz(Vec3::new(10.0, 3.0, 20.0)), [1010.0, -480.0]);
    }

    #[test]
    fn a_hill_in_front_hides_the_ground_behind_it() {
        // A wall 600 m high across x = 500..520; the camera looks along +x from x < 0.
        let f = Field::from_fn(200, 200, Extent::square(1000.0), |x, _| {
            if (100..104).contains(&x) { 600.0 } else { 0.0 }
        });
        let s = Surface::new(&f, 1.0);
        let origin = Vec3::new(-200.0, 300.0, 500.0);
        let towards = Vec3::new(900.0, 0.0, 500.0) - origin;
        let p = s.hit(origin, towards).unwrap();
        assert!((490.0..=505.0).contains(&p.x), "stops at the wall: {p}");
        // Over the wall, the ray reaches the ground behind it.
        let p = s
            .hit(Vec3::new(200.0, 1100.0, 500.0), Vec3::new(1.0, -1.5, 0.0))
            .unwrap();
        assert!(p.x > 520.0 && p.y.abs() < 1.0, "{p}");
        // Pointing at the sky misses.
        assert!(s.hit(origin, Vec3::new(1.0, 1.0, 0.0)).is_none());
    }
}

//! Cameras. A camera turns into a [`CameraFrame`] for one picture: its view and projection,
//! its eye and basis, and the rays through the screen. The renderer, picking and the sky all
//! read the frame, so a new camera (the first-person walker) only has to implement
//! [`ViewCamera`].
//!
//! Depth is reverse-Z: the near plane maps to 1 and the far plane (or infinity, for
//! perspective) to 0, with a `Greater` depth test and a clear to 0. That keeps depth precise
//! from a 0.1 m near plane at eye height out to the horizon.
//!
//! The frame's world is the viewport's: x and z across the extent from its corner (0..size,
//! metres), y up in drawn metres (heights times the exaggeration).

use glam::camera::rh::{proj::directx as proj, view};
use glam::{Mat4, Vec3};

/// Vertical field of view of the perspective camera, degrees.
pub const FOV_Y_DEG: f32 = 45.0;
/// Near plane, metres: close enough for a walker's eye 1.7 m above the ground.
pub const NEAR_M: f32 = 0.1;
/// Orbit turn per dragged pixel, radians.
pub const ORBIT_RAD_PER_PX: f32 = 0.01;
/// Pan per dragged pixel, as a share of the camera's distance.
pub const PAN_PER_PX: f32 = 0.0015;
/// Lowest and highest orbit pitch, radians above the horizon.
pub const PITCH_MIN: f32 = 0.05;
pub const PITCH_MAX: f32 = 1.5;
/// Nearest and farthest orbit distance, metres.
pub const DISTANCE_MIN_M: f32 = 10.0;
pub const DISTANCE_MAX_M: f32 = 1.0e6;
/// Room kept above and below the scene's height range by the top-down view's depth range.
const ORTHO_MARGIN_M: f32 = 1.0;

/// The lowest and highest drawn height in the scene (metres, exaggeration applied). The
/// top-down view keeps the whole range between its near and far planes. Empty when unknown.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SceneBounds {
    pub y_min: f32,
    pub y_max: f32,
}

impl SceneBounds {
    /// Nothing known about the scene.
    pub const UNKNOWN: SceneBounds = SceneBounds {
        y_min: f32::INFINITY,
        y_max: f32::NEG_INFINITY,
    };

    pub fn new(y_min: f32, y_max: f32) -> Self {
        SceneBounds {
            y_min: y_min.min(y_max),
            y_max: y_min.max(y_max),
        }
    }

    pub fn is_known(&self) -> bool {
        self.y_min.is_finite() && self.y_max.is_finite() && self.y_min <= self.y_max
    }
}

/// How a frame projects.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Projection {
    /// Infinite reverse-Z perspective.
    Perspective { fov_y: f32, aspect: f32, near: f32 },
    /// Reverse-Z orthographic, `half_w` × `half_h` metres either side of the centre.
    Orthographic {
        half_w: f32,
        half_h: f32,
        near: f32,
        far: f32,
    },
}

/// Everything one picture needs from its camera.
#[derive(Clone, Copy, Debug)]
pub struct CameraFrame {
    pub view: Mat4,
    pub proj: Mat4,
    pub view_proj: Mat4,
    pub eye: Vec3,
    /// Unit vectors: where the camera looks, its right and its up.
    pub forward: Vec3,
    pub right: Vec3,
    pub up: Vec3,
    pub projection: Projection,
}

impl CameraFrame {
    /// A frame looking from `eye` along `forward` (`up_hint` picks the roll).
    pub fn look(eye: Vec3, forward: Vec3, up_hint: Vec3, projection: Projection) -> Self {
        let forward = forward.normalize();
        let right = forward.cross(up_hint).normalize();
        let up = right.cross(forward);
        let view = view::look_to_mat4(eye, forward, up);
        let proj = match projection {
            Projection::Perspective {
                fov_y,
                aspect,
                near,
            } => proj::perspective_infinite_reverse(fov_y, aspect, near),
            // Reverse-Z: near and far swapped, so the near plane maps to 1.
            Projection::Orthographic {
                half_w,
                half_h,
                near,
                far,
            } => proj::orthographic(-half_w, half_w, -half_h, half_h, far, near),
        };
        CameraFrame {
            view,
            proj,
            view_proj: proj * view,
            eye,
            forward,
            right,
            up,
            projection,
        }
    }

    /// The projection times the view's rotation alone: positions relative to the eye go in,
    /// so large worlds keep their precision near the camera.
    pub fn view_proj_relative(&self) -> Mat4 {
        self.proj * view::look_to_mat4(Vec3::ZERO, self.forward, self.up)
    }

    pub fn is_orthographic(&self) -> bool {
        matches!(self.projection, Projection::Orthographic { .. })
    }

    /// The ray through a normalised screen point (−1..1, y up): its start and unit direction.
    /// Perspective rays start at the eye; orthographic ones on the near plane.
    pub fn ray(&self, ndc: [f32; 2]) -> (Vec3, Vec3) {
        match self.projection {
            Projection::Perspective { fov_y, aspect, .. } => {
                let t = (fov_y * 0.5).tan();
                let dir =
                    self.forward + self.right * (ndc[0] * t * aspect) + self.up * (ndc[1] * t);
                (self.eye, dir.normalize())
            }
            Projection::Orthographic {
                half_w,
                half_h,
                near,
                ..
            } => {
                let o = self.eye
                    + self.right * (ndc[0] * half_w)
                    + self.up * (ndc[1] * half_h)
                    + self.forward * near;
                (o, self.forward)
            }
        }
    }

    /// The screen-space step of a ray per unit of normalised screen x and y, for shaders that
    /// build view rays directly: `dir = forward + ndc.x * ray_x + ndc.y * ray_y`.
    pub fn ray_steps(&self) -> (Vec3, Vec3) {
        match self.projection {
            Projection::Perspective { fov_y, aspect, .. } => {
                let t = (fov_y * 0.5).tan();
                (self.right * (t * aspect), self.up * t)
            }
            Projection::Orthographic { .. } => (Vec3::ZERO, Vec3::ZERO),
        }
    }

    /// Where a point lands on the screen (−1..1, y up), if it is in front of the camera.
    pub fn project(&self, p: Vec3) -> Option<[f32; 2]> {
        let c = self.view_proj * p.extend(1.0);
        (c.w > 1e-6).then(|| [c.x / c.w, c.y / c.w])
    }

    /// Where the ray through a screen point meets the plane y = 0, if it does (in front).
    pub fn ground_point(&self, ndc: [f32; 2]) -> Option<(f32, f32)> {
        let (o, d) = self.ray(ndc);
        if d.y.abs() < 1e-6 {
            return None;
        }
        let t = -o.y / d.y;
        if t < 0.0 {
            return None;
        }
        let p = o + d * t;
        Some((p.x, p.z))
    }
}

/// Anything the viewport can look through.
pub trait ViewCamera {
    /// The frame for a picture `aspect` wide per unit high, of a scene spanning `scene`.
    fn frame(&self, aspect: f32, scene: SceneBounds) -> CameraFrame;
}

impl ViewCamera for CameraFrame {
    fn frame(&self, _aspect: f32, _scene: SceneBounds) -> CameraFrame {
        *self
    }
}

/// The editing camera: orbits a target point, or looks straight down on it (2D).
#[derive(Clone, Debug)]
pub struct Camera {
    pub yaw: f32,
    pub pitch: f32,
    pub distance: f32,
    pub target: Vec3,
    pub two_d: bool,
}

impl Camera {
    pub fn for_extent(size_m: f32) -> Self {
        Self::for_terrain(size_m, 0.0)
    }

    /// Look at the centre of the extent at the given height (use the terrain's mid height).
    pub fn for_terrain(size_m: f32, mid_height_m: f32) -> Self {
        Camera {
            yaw: 0.8,
            pitch: 0.42,
            distance: size_m * 0.95,
            target: Vec3::new(size_m * 0.5, mid_height_m, size_m * 0.5),
            two_d: false,
        }
    }

    /// Where the orbit puts the eye (the top-down view lifts it above the scene if needed).
    pub fn eye(&self) -> Vec3 {
        if self.two_d {
            return self.target + Vec3::new(0.0, self.distance, 0.0);
        }
        let d = Vec3::new(
            self.yaw.cos() * self.pitch.cos(),
            self.pitch.sin(),
            self.yaw.sin() * self.pitch.cos(),
        );
        self.target + d * self.distance
    }

    /// The view-projection with nothing known about the scene (screen positions and rays are
    /// the same whatever the scene; only the top-down depth range depends on it).
    pub fn view_proj(&self, aspect: f32) -> Mat4 {
        self.frame(aspect, SceneBounds::UNKNOWN).view_proj
    }

    pub fn orbit(&mut self, dx: f32, dy: f32) {
        self.yaw += dx * ORBIT_RAD_PER_PX;
        self.pitch = (self.pitch + dy * ORBIT_RAD_PER_PX).clamp(PITCH_MIN, PITCH_MAX);
    }

    pub fn zoom(&mut self, factor: f32) {
        self.distance = (self.distance * factor).clamp(DISTANCE_MIN_M, DISTANCE_MAX_M);
    }

    pub fn pan(&mut self, dx: f32, dy: f32) {
        let scale = self.distance * PAN_PER_PX;
        if self.two_d {
            self.target += Vec3::new(-dx * scale, 0.0, -dy * scale);
        } else {
            let right = Vec3::new(-self.yaw.sin(), 0.0, self.yaw.cos());
            let fwd = Vec3::new(-self.yaw.cos(), 0.0, -self.yaw.sin());
            self.target += right * (-dx * scale) + fwd * (dy * scale);
        }
    }

    /// Keep the orbiting eye at least `clearance_m` above the ground (`ground_at(x, z)`, drawn
    /// metres) by raising the pitch, then the target if the pitch runs out. No effect in 2D.
    pub fn keep_above(&mut self, ground_at: impl Fn(f32, f32) -> f32, clearance_m: f32) {
        if self.two_d {
            return;
        }
        // The ground under the eye moves as the pitch changes; a few rounds settle it.
        for _ in 0..8 {
            let eye = self.eye();
            let floor = ground_at(eye.x, eye.z) + clearance_m;
            if eye.y >= floor - 1e-3 {
                return;
            }
            let want = ((floor - self.target.y) / self.distance)
                .clamp(-1.0, 1.0)
                .asin();
            self.pitch = want.max(self.pitch).clamp(PITCH_MIN, PITCH_MAX);
            let short = floor - self.eye().y;
            if short > 1e-3 && self.pitch >= PITCH_MAX {
                self.target.y += short;
            }
        }
    }

    /// The ray through a normalised screen point (−1..1, y up): its start and unit direction.
    pub fn ray(&self, ndc: [f32; 2], aspect: f32) -> (Vec3, Vec3) {
        self.frame(aspect, SceneBounds::UNKNOWN).ray(ndc)
    }

    /// Where a viewport point lands on the screen (−1..1, y up), if it is in front of the camera.
    pub fn project(&self, p: Vec3, aspect: f32) -> Option<[f32; 2]> {
        self.frame(aspect, SceneBounds::UNKNOWN).project(p)
    }

    /// Unproject a normalised screen point (−1..1) onto the terrain plane y=0 in world metres.
    pub fn ground_point(&self, ndc_x: f32, ndc_y: f32, aspect: f32) -> Option<(f32, f32)> {
        self.frame(aspect, SceneBounds::UNKNOWN)
            .ground_point([ndc_x, ndc_y])
    }
}

impl ViewCamera for Camera {
    fn frame(&self, aspect: f32, scene: SceneBounds) -> CameraFrame {
        if self.two_d {
            let half = self.distance * 0.5;
            let mut eye = self.eye();
            // Keep the whole scene between the planes: the eye above its top, the far plane
            // below its bottom.
            let (near, far) = if scene.is_known() {
                eye.y = eye.y.max(scene.y_max + 2.0 * ORTHO_MARGIN_M);
                (
                    (eye.y - scene.y_max - ORTHO_MARGIN_M).max(0.0),
                    eye.y - scene.y_min + ORTHO_MARGIN_M,
                )
            } else {
                (0.0, self.distance * 4.0)
            };
            CameraFrame::look(
                eye,
                Vec3::NEG_Y,
                Vec3::new(0.0, 0.0, -1.0),
                Projection::Orthographic {
                    half_w: half * aspect,
                    half_h: half,
                    near,
                    far,
                },
            )
        } else {
            let eye = self.eye();
            CameraFrame::look(
                eye,
                self.target - eye,
                Vec3::Y,
                Projection::Perspective {
                    fov_y: FOV_Y_DEG.to_radians(),
                    aspect,
                    near: NEAR_M,
                },
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn depth(f: &CameraFrame, p: Vec3) -> f32 {
        let c = f.view_proj * p.extend(1.0);
        c.z / c.w
    }

    #[test]
    fn ground_point_hits_the_centre() {
        let c = Camera::for_extent(1000.0);
        let (x, z) = c.ground_point(0.0, 0.0, 1.0).unwrap();
        assert!(
            (x - 500.0).abs() < 5.0 && (z - 500.0).abs() < 5.0,
            "{x} {z}"
        );
    }

    #[test]
    fn rays_project_back_to_their_screen_point() {
        let mut c = Camera::for_terrain(4000.0, 300.0);
        for two_d in [false, true] {
            c.two_d = two_d;
            let f = c.frame(1.6, SceneBounds::new(0.0, 900.0));
            for ndc in [[0.0, 0.0], [0.7, -0.4], [-0.9, 0.8]] {
                let (o, d) = f.ray(ndc);
                let back = f.project(o + d * 1500.0).unwrap();
                assert!(
                    (back[0] - ndc[0]).abs() < 1e-4 && (back[1] - ndc[1]).abs() < 1e-4,
                    "{two_d}: {back:?} vs {ndc:?}"
                );
            }
        }
    }

    #[test]
    fn perspective_depth_is_reversed_and_keeps_a_walkers_near_plane() {
        let c = Camera::for_terrain(4000.0, 300.0);
        let f = c.frame(1.5, SceneBounds::UNKNOWN);
        // 0.2 m in front of the eye is drawn (between the near plane and infinity).
        let close = depth(&f, f.eye + f.forward * 0.2);
        assert!(close > 0.0 && close <= 1.0, "{close}");
        // Nearer is greater.
        let mid = depth(&f, f.eye + f.forward * 50.0);
        let far = depth(&f, f.eye + f.forward * 50_000.0);
        assert!(close > mid && mid > far && far > 0.0, "{close} {mid} {far}");
        // Two points a metre apart 5 km away still get different depths.
        let a = depth(&f, f.eye + f.forward * 5_000.0);
        let b = depth(&f, f.eye + f.forward * 5_001.0);
        assert!(a > b, "{a} {b}");
    }

    /// The top view draws the map north up, as an exported heightmap and Unreal lay it out:
    /// field row 0 (world −z, north) at the top of the screen, east (+x) on the right.
    #[test]
    fn the_top_down_view_puts_north_at_the_top_and_east_on_the_right() {
        let mut c = Camera::for_terrain(4000.0, 0.0);
        c.two_d = true;
        let f = c.frame(1.0, SceneBounds::new(0.0, 10.0));
        let at = |x: f32, z: f32| f.project(Vec3::new(x, 0.0, z)).unwrap();
        let (north, south) = (at(2000.0, 100.0), at(2000.0, 3900.0));
        assert!(north[1] > 0.5 && south[1] < -0.5, "{north:?} {south:?}");
        let (west, east) = (at(100.0, 2000.0), at(3900.0, 2000.0));
        assert!(east[0] > 0.5 && west[0] < -0.5, "{west:?} {east:?}");
    }

    #[test]
    fn the_top_down_view_never_clips_high_ground_when_zoomed_in() {
        let mut c = Camera::for_terrain(4000.0, 100.0);
        c.two_d = true;
        c.zoom(1e-6); // as close as it goes: 10 m
        assert_eq!(c.distance, DISTANCE_MIN_M);
        let scene = SceneBounds::new(-200.0, 2500.0);
        let f = c.frame(1.0, scene);
        for y in [-200.0, 0.0, 100.0, 1800.0, 2500.0] {
            let z = depth(&f, Vec3::new(c.target.x, y, c.target.z));
            assert!((0.0..=1.0).contains(&z), "height {y} clipped: depth {z}");
        }
        // Higher ground is nearer, so it wins the depth test.
        let hi = depth(&f, Vec3::new(c.target.x, 2500.0, c.target.z));
        let lo = depth(&f, Vec3::new(c.target.x, -200.0, c.target.z));
        assert!(hi > lo);
        // The picture is the same size whatever the scene.
        let plain = c.frame(1.0, SceneBounds::UNKNOWN);
        let p = Vec3::new(c.target.x + 3.0, 50.0, c.target.z - 2.0);
        let (a, b) = (f.project(p).unwrap(), plain.project(p).unwrap());
        assert!((a[0] - b[0]).abs() < 1e-5 && (a[1] - b[1]).abs() < 1e-5);
    }

    #[test]
    fn the_orbit_eye_is_kept_above_the_ground() {
        let mut c = Camera::for_terrain(2000.0, 0.0);
        c.pitch = PITCH_MIN;
        // A plateau 300 m high everywhere: the low orbit would be inside it.
        c.keep_above(|_, _| 300.0, 2.0);
        assert!(c.eye().y >= 302.0 - 0.01, "{}", c.eye().y);
        // Ground already below: nothing changes.
        let before = c.clone();
        c.keep_above(|_, _| -50.0, 2.0);
        assert_eq!((c.pitch, c.target), (before.pitch, before.target));
        // Ground above even the steepest orbit: the target rises.
        let mut c = Camera::for_terrain(2000.0, 0.0);
        c.distance = 100.0;
        c.keep_above(|_, _| 5000.0, 2.0);
        assert!(c.eye().y >= 5002.0 - 0.01, "{}", c.eye().y);
    }
}

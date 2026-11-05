//! First-person play: the walker's physics on the drawn ground ([`Ground`], [`Walker`]) and
//! the camera that looks through its eyes ([`WalkCamera`]). Pure CPU code: the renderer only
//! sees the camera.

mod ground;
#[cfg(test)]
mod tests;
mod walker;

pub use ground::Ground;
pub use walker::*;

use crate::{CameraFrame, NEAR_M, Projection, SceneBounds, ViewCamera};
use glam::Vec3;

/// Vertical field of view at eye level, degrees: wider than the editing camera's.
pub const WALK_FOV_Y_DEG: f32 = 65.0;

/// A first-person camera: an eye and where it looks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WalkCamera {
    pub eye: Vec3,
    /// Radians: 0 looks along +x, π/2 along +z.
    pub yaw: f32,
    /// Radians above the horizon.
    pub pitch: f32,
    pub fov_y_deg: f32,
}

impl WalkCamera {
    pub fn new(eye: Vec3, yaw: f32, pitch: f32) -> Self {
        WalkCamera {
            eye,
            yaw,
            pitch: pitch.clamp(-PITCH_LIMIT, PITCH_LIMIT),
            fov_y_deg: WALK_FOV_Y_DEG,
        }
    }

    /// The camera looking through `walker`'s eyes.
    pub fn of(walker: &Walker) -> Self {
        Self::new(walker.eye(), walker.yaw, walker.pitch)
    }

    pub fn forward(&self) -> Vec3 {
        let h = heading(self.yaw);
        let c = self.pitch.cos();
        Vec3::new(h.x * c, self.pitch.sin(), h.y * c)
    }

    /// Compass heading, degrees clockwise from north (north is −z, the map's −y; east +x).
    pub fn compass_deg(&self) -> f32 {
        let h = heading(self.yaw);
        h.x.atan2(-h.y).to_degrees().rem_euclid(360.0)
    }
}

impl ViewCamera for WalkCamera {
    fn frame(&self, aspect: f32, _scene: SceneBounds) -> CameraFrame {
        CameraFrame::look(
            self.eye,
            self.forward(),
            Vec3::Y,
            Projection::Perspective {
                fov_y: self.fov_y_deg.to_radians(),
                aspect,
                near: NEAR_M,
            },
        )
    }
}

//! The first-person walker: a 1.8 m person on the [`Ground`], or a free-flying camera.
//!
//! Physics runs at a fixed [`STEP_S`] with an accumulator, so how far the walker goes does not
//! depend on the frame rate; a frame's time is capped at [`MAX_FRAME_S`]. The eye is drawn
//! between the last two steps, so motion stays smooth at any frame rate. Looking (yaw and
//! pitch) is applied per frame, outside the fixed step.
//!
//! On foot:
//! - the ground under the body is the highest of five points (its centre and four on a
//!   [`RADIUS_M`] rim);
//! - ground ahead rising more than [`STEP_UP_M`] above the feet blocks, and so does a rise
//!   steeper than [`SLOPE_LIMIT_DEG`] over the next [`SLOPE_LOOK_M`]; a blocked step slides
//!   along the slope's contour instead;
//! - standing on ground steeper than the limit slides down it, and cannot jump;
//! - jumping: [`JUMP_MPS`] up, allowed for [`COYOTE_S`] after leaving the ground, and a press
//!   up to [`JUMP_BUFFER_S`] before landing still counts;
//! - water: wading under [`WADE_DEEP_M`] slows to ×0.7, deeper to ×0.5; over [`SWIM_DEPTH_M`]
//!   the walker swims, floating with the eye just above the surface (jump goes up, crouch
//!   dives);
//! - the map edge: the walker slows over the last [`EDGE_SOFT_M`] and stops [`EDGE_MARGIN_M`]
//!   from it.
//!
//! Flying: moves where the camera looks, Space up and crouch down, run ×[`FLY_FAST`]; the eye
//! keeps [`FLY_FLOOR_M`] above the ground. Landing again snaps the feet to the ground.

use super::Ground;
use glam::{Vec2, Vec3};

/// Physics step, seconds (120 Hz).
pub const STEP_S: f32 = 1.0 / 120.0;
/// The longest frame the walker takes in one go, seconds.
pub const MAX_FRAME_S: f32 = 0.05;
/// Body: radius, height and eye height, metres.
pub const RADIUS_M: f32 = 0.35;
pub const HEIGHT_M: f32 = 1.8;
pub const EYE_M: f32 = 1.65;
/// Walking and running speed, metres per second.
pub const WALK_MPS: f32 = 1.4;
pub const RUN_MPS: f32 = 6.0;
/// Steepest walkable ground, degrees.
pub const SLOPE_LIMIT_DEG: f32 = 45.0;
/// How far ahead the slope is measured, metres.
pub const SLOPE_LOOK_M: f32 = 0.5;
/// Highest step walked up without jumping, metres.
pub const STEP_UP_M: f32 = 0.4;
/// Farthest drop the feet follow the ground down instead of falling, per step, metres.
pub const SNAP_DOWN_M: f32 = 0.3;
pub const GRAVITY: f32 = 9.81;
/// Jump speed, metres per second (about 1.27 m high).
pub const JUMP_MPS: f32 = 5.0;
pub const COYOTE_S: f32 = 0.1;
pub const JUMP_BUFFER_S: f32 = 0.1;
/// Steering in the air, metres per second squared.
pub const AIR_ACCEL: f32 = 8.0;
/// Fastest slide down ground too steep to stand on, metres per second.
pub const SLIDE_MAX_MPS: f32 = 12.0;
/// Water: wading deeper than this is slower; deeper than the swim depth is swimming.
pub const WADE_DEEP_M: f32 = 0.4;
pub const SWIM_DEPTH_M: f32 = 1.4;
/// Wading again once the water is shallower than this (so the change does not flicker).
pub const SWIM_LEAVE_M: f32 = 1.3;
pub const WADE_SHALLOW_FACTOR: f32 = 0.7;
pub const WADE_DEEP_FACTOR: f32 = 0.5;
/// Swimming speed, and with run held, metres per second; rising and diving speed.
pub const SWIM_MPS: f32 = 1.0;
pub const SWIM_FAST_MPS: f32 = 1.8;
pub const SWIM_VERTICAL_MPS: f32 = 1.2;
/// Where a floating swimmer's eye rests above the surface, metres.
pub const SWIM_EYE_ABOVE_M: f32 = 0.2;
/// The map edge: the walker stops this far inside it, and slows over the last stretch.
pub const EDGE_MARGIN_M: f32 = 1.0;
pub const EDGE_SOFT_M: f32 = 20.0;
/// Flying: the eye's floor above the ground, the run multiplier, and the speed range.
pub const FLY_FLOOR_M: f32 = 0.5;
pub const FLY_FAST: f32 = 5.0;
pub const FLY_SPEED_DEFAULT: f32 = 15.0;
pub const FLY_SPEED_MIN: f32 = 1.0;
pub const FLY_SPEED_MAX: f32 = 500.0;
/// Fly speed change per mouse-wheel notch.
pub const FLY_WHEEL_FACTOR: f32 = 1.2;
/// Looking up or down stops this short of straight, radians.
pub const PITCH_LIMIT: f32 = 1.55;

/// What the player holds down this frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WalkInput {
    /// −1..1: back to forward.
    pub forward: f32,
    /// −1..1: left to right.
    pub right: f32,
    pub run: bool,
    /// Space: swim up, fly up.
    pub up: bool,
    /// Crouch (Ctrl or C): dive, fly down.
    pub down: bool,
}

/// What the walker stands in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Medium {
    Dry,
    /// Water under [`WADE_DEEP_M`].
    Shallow,
    /// Wading deeper.
    Deep,
    Swimming,
}

#[derive(Clone, Debug)]
pub struct Walker {
    /// Feet: the bottom of the body (viewport frame, drawn metres).
    pub feet: Vec3,
    prev_feet: Vec3,
    pub velocity: Vec3,
    /// Heading, radians: 0 looks along +x, π/2 along +z.
    pub yaw: f32,
    /// Radians above the horizon.
    pub pitch: f32,
    pub flying: bool,
    /// Fly speed, metres per second (the mouse wheel sets it).
    pub fly_speed: f32,
    grounded: bool,
    sliding: bool,
    coyote: f32,
    jump_buffer: f32,
    accumulator: f32,
    medium: Medium,
}

/// The horizontal unit vector a heading looks along.
pub fn heading(yaw: f32) -> Vec2 {
    Vec2::new(yaw.cos(), yaw.sin())
}

impl Walker {
    /// A walker standing on the ground at (x, z) (clamped inside the map), looking along `yaw`.
    pub fn spawn(ground: &Ground, x: f32, z: f32, yaw: f32) -> Self {
        let p = clamp_inside(ground, Vec2::new(x, z));
        let feet = Vec3::new(p.x, ground.support(p.x, p.y, RADIUS_M), p.y);
        let mut w = Walker {
            feet,
            prev_feet: feet,
            velocity: Vec3::ZERO,
            yaw,
            pitch: 0.0,
            flying: false,
            fly_speed: FLY_SPEED_DEFAULT,
            grounded: true,
            sliding: false,
            coyote: 0.0,
            jump_buffer: 0.0,
            accumulator: 0.0,
            medium: Medium::Dry,
        };
        w.medium = w.classify(ground);
        if w.medium == Medium::Swimming {
            let level = ground.water_level(p.x, p.y).unwrap_or(feet.y);
            w.feet.y = (level + SWIM_EYE_ABOVE_M - EYE_M).max(feet.y);
            w.prev_feet = w.feet;
            w.grounded = false;
        }
        w
    }

    /// Where the eye is drawn: between the last two physics steps.
    pub fn eye(&self) -> Vec3 {
        let t = (self.accumulator / STEP_S).clamp(0.0, 1.0);
        self.prev_feet.lerp(self.feet, t) + Vec3::Y * EYE_M
    }

    /// Unit vector the eye looks along.
    pub fn forward(&self) -> Vec3 {
        let h = heading(self.yaw);
        let c = self.pitch.cos();
        Vec3::new(h.x * c, self.pitch.sin(), h.y * c)
    }

    pub fn medium(&self) -> Medium {
        self.medium
    }

    pub fn on_ground(&self) -> bool {
        self.grounded
    }

    /// Current speed over the ground (or through the air when flying), metres per second.
    pub fn speed(&self) -> f32 {
        if self.flying {
            self.velocity.length()
        } else {
            Vec2::new(self.velocity.x, self.velocity.z).length()
        }
    }

    /// Turn the view: `yaw` and `pitch` in radians (positive pitch looks up).
    pub fn look(&mut self, d_yaw: f32, d_pitch: f32) {
        self.yaw = (self.yaw + d_yaw).rem_euclid(std::f32::consts::TAU);
        self.pitch = (self.pitch + d_pitch).clamp(-PITCH_LIMIT, PITCH_LIMIT);
    }

    /// Jump was pressed (counts for [`JUMP_BUFFER_S`]).
    pub fn press_jump(&mut self) {
        self.jump_buffer = JUMP_BUFFER_S;
    }

    /// Mouse wheel while flying: `notches` up speeds up, down slows down.
    pub fn wheel(&mut self, notches: f32) {
        self.fly_speed =
            (self.fly_speed * FLY_WHEEL_FACTOR.powf(notches)).clamp(FLY_SPEED_MIN, FLY_SPEED_MAX);
    }

    /// Start or stop flying. Landing puts the feet on the ground below the eye.
    pub fn toggle_fly(&mut self, ground: &Ground) {
        self.set_flying(ground, !self.flying);
    }

    pub fn set_flying(&mut self, ground: &Ground, on: bool) {
        if self.flying == on {
            return;
        }
        self.flying = on;
        self.velocity = Vec3::ZERO;
        self.jump_buffer = 0.0;
        if !on {
            let p = clamp_inside(ground, Vec2::new(self.feet.x, self.feet.z));
            self.feet = Vec3::new(p.x, ground.support(p.x, p.y, RADIUS_M), p.y);
            self.grounded = true;
            self.medium = self.classify(ground);
            if self.medium == Medium::Swimming {
                let level = ground.water_level(p.x, p.y).unwrap_or(self.feet.y);
                self.feet.y = (level + SWIM_EYE_ABOVE_M - EYE_M).max(self.feet.y);
                self.grounded = false;
            }
        }
        self.prev_feet = self.feet;
    }

    /// Advance by one frame of `dt` seconds.
    pub fn update(&mut self, ground: &Ground, input: WalkInput, dt: f32) {
        let dt = if dt.is_finite() {
            dt.clamp(0.0, MAX_FRAME_S)
        } else {
            0.0
        };
        self.accumulator += dt;
        while self.accumulator >= STEP_S {
            self.prev_feet = self.feet;
            self.step(ground, input, STEP_S);
            self.accumulator -= STEP_S;
        }
    }

    /// One fixed physics step.
    pub fn step(&mut self, ground: &Ground, input: WalkInput, h: f32) {
        if self.flying {
            self.fly_step(ground, input, h);
        } else {
            self.medium = self.classify(ground);
            if self.medium == Medium::Swimming {
                self.swim_step(ground, input, h);
            } else {
                self.walk_step(ground, input, h);
            }
        }
        self.jump_buffer = (self.jump_buffer - h).max(0.0);
    }

    fn classify(&self, ground: &Ground) -> Medium {
        let depth = ground.water_depth(self.feet.x, self.feet.z);
        let swim_from = if self.medium == Medium::Swimming {
            SWIM_LEAVE_M
        } else {
            SWIM_DEPTH_M
        };
        if depth > swim_from {
            Medium::Swimming
        } else if depth > WADE_DEEP_M {
            Medium::Deep
        } else if depth > 0.02 {
            Medium::Shallow
        } else {
            Medium::Dry
        }
    }

    /// The wished horizontal direction (length ≤ 1).
    fn wish(&self, input: WalkInput) -> Vec2 {
        let f = heading(self.yaw);
        let r = Vec2::new(-f.y, f.x);
        let w = f * input.forward.clamp(-1.0, 1.0) + r * input.right.clamp(-1.0, 1.0);
        if w.length_squared() > 1.0 {
            w.normalize()
        } else {
            w
        }
    }

    fn walk_step(&mut self, ground: &Ground, input: WalkInput, h: f32) {
        let factor = match self.medium {
            Medium::Shallow => WADE_SHALLOW_FACTOR,
            Medium::Deep => WADE_DEEP_FACTOR,
            _ => 1.0,
        };
        let speed = if input.run { RUN_MPS } else { WALK_MPS } * factor;
        let target = self.wish(input) * speed;
        // The slope where the body rests (a rim point on a ledge's top, not the drop beyond).
        let (rest, _) = ground.support_point(self.feet.x, self.feet.z, RADIUS_M);
        let grad = ground.gradient(rest.x, rest.y, SLOPE_LOOK_M * 0.5);
        let limit = SLOPE_LIMIT_DEG.to_radians().tan();
        self.sliding = self.grounded && grad.length() > limit;
        let mut v = Vec2::new(self.velocity.x, self.velocity.z);
        if self.grounded && !self.sliding {
            v = target;
        } else if self.sliding {
            // Down the slope at g·sinθ·cosθ (seen from above), steering a little.
            let tan = grad.length();
            let (s, c) = (tan.atan().sin(), tan.atan().cos());
            v += -grad.normalize() * GRAVITY * s * c * h
                + target.normalize_or_zero() * AIR_ACCEL * 0.25 * h;
            v = v.clamp_length_max(SLIDE_MAX_MPS);
        } else {
            v += (target - v).clamp_length_max(AIR_ACCEL * h);
        }
        // Jump: on walkable ground, or just after leaving it.
        if self.grounded && !self.sliding {
            self.coyote = COYOTE_S;
        } else {
            self.coyote = (self.coyote - h).max(0.0);
        }
        if self.jump_buffer > 0.0 && (self.coyote > 0.0) && !self.sliding {
            self.velocity.y = JUMP_MPS;
            self.grounded = false;
            self.coyote = 0.0;
            self.jump_buffer = 0.0;
        }
        // Steep rises block on foot; in the air only what is too high to clear does.
        let on_foot = self.grounded;
        let moved = self.try_move(ground, v * h, on_foot);
        // Keep the velocity the move actually made (a blocked walk does not build up speed).
        v = moved / h;
        self.velocity.x = v.x;
        self.velocity.z = v.y;
        let floor = ground.support(self.feet.x, self.feet.z, RADIUS_M);
        if self.grounded {
            if floor >= self.feet.y - SNAP_DOWN_M {
                self.feet.y = floor;
                self.velocity.y = 0.0;
            } else {
                // Walked off a ledge.
                self.grounded = false;
                self.velocity.y = 0.0;
            }
        }
        if !self.grounded {
            self.fall(h, floor);
        }
        self.feet.y = self.feet.y.max(floor);
    }

    /// Exact ballistic step, landing on `floor`.
    fn fall(&mut self, h: f32, floor: f32) {
        self.feet.y += self.velocity.y * h - 0.5 * GRAVITY * h * h;
        self.velocity.y -= GRAVITY * h;
        if self.feet.y <= floor {
            self.feet.y = floor;
            if self.velocity.y <= 0.0 {
                self.velocity.y = 0.0;
                self.grounded = true;
            }
        }
    }

    fn swim_step(&mut self, ground: &Ground, input: WalkInput, h: f32) {
        self.grounded = false;
        self.sliding = false;
        let speed = if input.run { SWIM_FAST_MPS } else { SWIM_MPS };
        let target = self.wish(input) * speed;
        let mut v = Vec2::new(self.velocity.x, self.velocity.z);
        v += (target - v) * (h * 4.0).min(1.0);
        let moved = self.try_move(ground, v * h, false);
        v = moved / h;
        self.velocity.x = v.x;
        self.velocity.z = v.y;
        let level = ground
            .water_level(self.feet.x, self.feet.z)
            .unwrap_or(self.feet.y + EYE_M);
        let float = level + SWIM_EYE_ABOVE_M - EYE_M;
        let want = if input.up && !input.down {
            SWIM_VERTICAL_MPS
        } else if input.down && !input.up {
            -SWIM_VERTICAL_MPS
        } else {
            // Buoyancy: drift back to floating.
            ((float - self.feet.y) * 2.0).clamp(-SWIM_VERTICAL_MPS, SWIM_VERTICAL_MPS)
        };
        self.velocity.y += (want - self.velocity.y) * (h * 6.0).min(1.0);
        self.feet.y += self.velocity.y * h;
        // Not out of the water by swimming up, never into the ground.
        if self.feet.y > float {
            self.feet.y = float;
            self.velocity.y = self.velocity.y.min(0.0);
        }
        let floor = ground.support(self.feet.x, self.feet.z, RADIUS_M);
        if self.feet.y < floor {
            self.feet.y = floor;
            self.velocity.y = self.velocity.y.max(0.0);
        }
        self.jump_buffer = 0.0;
    }

    fn fly_step(&mut self, ground: &Ground, input: WalkInput, h: f32) {
        let f = self.forward();
        let r = {
            let hd = heading(self.yaw);
            Vec3::new(-hd.y, 0.0, hd.x)
        };
        let vertical = (input.up as i32 - input.down as i32) as f32;
        let mut dir = f * input.forward.clamp(-1.0, 1.0)
            + r * input.right.clamp(-1.0, 1.0)
            + Vec3::Y * vertical;
        if dir.length_squared() > 1.0 {
            dir = dir.normalize();
        }
        let speed = self.fly_speed * if input.run { FLY_FAST } else { 1.0 };
        self.velocity = dir * speed;
        let mut eye = self.feet + Vec3::Y * EYE_M + self.velocity * h;
        let p = clamp_inside(ground, Vec2::new(eye.x, eye.z));
        eye.x = p.x;
        eye.z = p.y;
        eye.y = eye.y.max(ground.height(eye.x, eye.z) + FLY_FLOOR_M);
        self.feet = eye - Vec3::Y * EYE_M;
        self.grounded = false;
        self.medium = Medium::Dry;
    }

    /// Move the feet by `d` across the ground, blocked by walls, high steps, steep rises and
    /// the map edge; a blocked move slides along the slope instead. Returns the move made.
    fn try_move(&mut self, ground: &Ground, d: Vec2, slope_check: bool) -> Vec2 {
        let from = Vec2::new(self.feet.x, self.feet.z);
        let d = soften_at_edge(ground, from, d);
        if d.length_squared() < 1e-14 {
            return Vec2::ZERO;
        }
        let mut to = from + d;
        if self.blocked(ground, from, to, slope_check) {
            // Slide along the contour: drop the uphill part of the move.
            let grad = ground.gradient(to.x, to.y, SLOPE_LOOK_M * 0.5);
            let up = grad.normalize_or_zero();
            let along = d - up * d.dot(up).max(0.0);
            to = from + along;
            if along.length_squared() < 1e-12 || self.blocked(ground, from, to, slope_check) {
                return Vec2::ZERO;
            }
        }
        let to = clamp_inside(ground, to);
        self.feet.x = to.x;
        self.feet.z = to.y;
        to - from
    }

    fn blocked(&self, ground: &Ground, from: Vec2, to: Vec2, slope_check: bool) -> bool {
        let rise = ground.support(to.x, to.y, RADIUS_M) - self.feet.y;
        if rise > STEP_UP_M {
            return true;
        }
        if !slope_check {
            return false;
        }
        let dir = (to - from).normalize_or_zero();
        let ahead = from + dir * SLOPE_LOOK_M;
        let grade =
            (ground.height(ahead.x, ahead.y) - ground.height(from.x, from.y)) / SLOPE_LOOK_M;
        grade > SLOPE_LIMIT_DEG.to_radians().tan()
    }
}

/// The nearest point inside the walkable part of the map.
fn clamp_inside(ground: &Ground, p: Vec2) -> Vec2 {
    let s = ground.size();
    let m = EDGE_MARGIN_M + RADIUS_M;
    let c = |v: f32, size: f32| {
        if size <= 2.0 * m {
            size * 0.5
        } else {
            v.clamp(m, size - m)
        }
    };
    Vec2::new(c(p.x, s[0]), c(p.y, s[1]))
}

/// Slow a move heading out of the map over the last [`EDGE_SOFT_M`].
fn soften_at_edge(ground: &Ground, from: Vec2, mut d: Vec2) -> Vec2 {
    let s = ground.size();
    let m = EDGE_MARGIN_M + RADIUS_M;
    let scale = |room: f32| (room / EDGE_SOFT_M).clamp(0.1, 1.0);
    if d.x > 0.0 {
        d.x *= scale(s[0] - m - from.x);
    } else if d.x < 0.0 {
        d.x *= scale(from.x - m);
    }
    if d.y > 0.0 {
        d.y *= scale(s[1] - m - from.y);
    } else if d.y < 0.0 {
        d.y *= scale(from.y - m);
    }
    d
}

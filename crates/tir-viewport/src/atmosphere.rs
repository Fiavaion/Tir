//! The sky and the air: one analytic sky, exponential height fog (aerial perspective) and an
//! optional low valley mist, shared by every pass (sky, terrain, water, foliage) through
//! `atmosphere.wgsl`. Fog fades towards the sky's own colour in the same direction, so far
//! terrain meets the horizon without a band, and distant ridges layer into pale blue.
//!
//! Everything is in world units: the sun by azimuth and altitude in degrees, fog density per
//! metre at a base height, thinning by e every scale height (metres). Turbidity is the usual
//! sky-model haze number: 2 is a clear day, 10 a hazy one. Sunlight reddens through the air
//! mass of a low sun; an airless sky (a moon) is black, with no haze and no skylight.
//!
//! [`Atmosphere::sky_colour`] and [`Atmosphere::transmittance`] are CPU copies of the WGSL, for
//! tests and for code that needs the same answer outside a shader.

use bytemuck::{Pod, Zeroable};
use glam::Vec3;

/// Sunlight colour (linear) and strength, above the air.
pub const SUN_COLOUR: [f32; 3] = [1.0, 0.96, 0.88];
pub const SUN_INTENSITY: f32 = 2.3;
/// Skylight strength on open ground under a clear sky (× the sky dome's colour).
pub const AMBIENT: f32 = 0.7;
/// Extra skylight at turbidity 10: hazy air scatters more light into the shadows.
const HAZY_AMBIENT: f32 = 0.6;
/// Sky at the horizon and the zenith on a clear day, and on a hazy one (linear).
pub const CLEAR_HORIZON: [f32; 3] = [0.40, 0.55, 0.78];
pub const CLEAR_ZENITH: [f32; 3] = [0.07, 0.20, 0.55];
pub const HAZY_HORIZON: [f32; 3] = [0.66, 0.70, 0.74];
pub const HAZY_ZENITH: [f32; 3] = [0.30, 0.42, 0.62];
/// What the sky fades to well below the horizon (where no ground is drawn).
pub const GROUND_HAZE: [f32; 3] = [0.24, 0.29, 0.36];
/// Colour of the glow around the sun.
pub const SUN_GLOW: [f32; 3] = [1.0, 0.85, 0.6];
/// Turbidity of a clear day; the glow and haze below are tuned for it.
pub const CLEAR_TURBIDITY: f32 = 2.0;
/// The default scale height of the fog, metres.
pub const FOG_SCALE_HEIGHT_M: f32 = 2000.0;
/// Valley mist density per metre at the lowest ground (visibility about 1 km).
pub const MIST_DENSITY: f32 = 3.0e-3;
/// The top-down view's backdrop (display sRGB).
pub const BACKGROUND_2D: [f32; 3] = [0.11, 0.12, 0.14];
/// Optical depth of the air straight up, red, green and blue: a low sun is redder.
const AIR_DEPTH: [f32; 3] = [0.03, 0.07, 0.16];
/// Air mass of a sun 60° up: sunlight there keeps [`SUN_COLOUR`].
const REFERENCE_AIR_MASS: f32 = 1.154;
/// The sun's disc in an airless sky: strength and sharpness.
const AIRLESS_DISC: [f32; 2] = [3.0, 4000.0];

/// The sky and the fog for one picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Atmosphere {
    /// Unit vector towards the sun (y up, in the viewport's frame).
    pub sun_dir: Vec3,
    /// Sunlight above the air, linear, strength included.
    pub sun_colour: Vec3,
    /// Skylight strength under a clear sky.
    pub ambient: f32,
    /// 2 = clear, 10 = hazy.
    pub turbidity: f32,
    /// Fog density per metre at `fog_base_m` (0 = no fog).
    pub fog_density: f32,
    /// Height over which the fog thins by e, metres.
    pub fog_scale_height_m: f32,
    /// Height (drawn metres) where the fog has `fog_density`.
    pub fog_base_m: f32,
    /// Valley mist: density per metre at `mist_base_m` (0 = none), the height over which it
    /// thins by e, and its base (drawn metres).
    pub mist_density: f32,
    pub mist_scale_height_m: f32,
    pub mist_base_m: f32,
    /// No air: a black sky, no haze, no skylight, white sunlight.
    pub airless: bool,
    /// No rain to speak of (loose sand): the bare ground is smooth, wind-rippled sand.
    pub dry: bool,
}

impl Default for Atmosphere {
    fn default() -> Self {
        Atmosphere {
            sun_dir: sun_direction(150.0, 30.0),
            sun_colour: Vec3::from(SUN_COLOUR) * SUN_INTENSITY,
            ambient: AMBIENT,
            turbidity: CLEAR_TURBIDITY,
            fog_density: 0.0,
            fog_scale_height_m: FOG_SCALE_HEIGHT_M,
            fog_base_m: 0.0,
            mist_density: 0.0,
            mist_scale_height_m: 100.0,
            mist_base_m: 0.0,
            airless: false,
            dry: false,
        }
    }
}

/// Unit vector towards a sun at compass bearing `bearing_deg` (clockwise from north, which is
/// −z, the map's −y and the top of the 2D view; east is +x) and `altitude_deg` above the
/// horizon. Worked through the azimuth from east the view once saved, so old projects light
/// exactly as before.
pub fn sun_direction(bearing_deg: f32, altitude_deg: f32) -> Vec3 {
    let az = tir_core::migrate::bearing_from_azimuth(bearing_deg);
    let (az, alt) = (az.to_radians(), altitude_deg.to_radians());
    Vec3::new(az.cos() * alt.cos(), alt.sin(), -az.sin() * alt.cos()).normalize()
}

/// Relative air mass towards a sun `altitude_deg` up (Kasten and Young 1989): 1 overhead,
/// about 38 at the horizon.
pub fn air_mass(altitude_deg: f32) -> f32 {
    let a = altitude_deg.max(-1.0);
    1.0 / (a.to_radians().sin().max(0.0) + 0.50572 * (a + 6.07995).powf(-1.6364))
}

fn mix3(a: [f32; 3], b: [f32; 3], t: f32) -> Vec3 {
    Vec3::from(a).lerp(Vec3::from(b), t)
}

impl Atmosphere {
    /// 0 on a clear day, 1 at turbidity 10.
    fn haze(&self) -> f32 {
        ((self.turbidity - CLEAR_TURBIDITY) / (10.0 - CLEAR_TURBIDITY)).clamp(0.0, 1.0)
    }

    /// Sky colour at the horizon: hazier skies are paler; a low sun warms it.
    pub fn horizon(&self) -> Vec3 {
        if self.airless {
            return Vec3::ZERO;
        }
        let warm = 1.0 - smoothstep(0.0, 0.35, self.sun_dir.y);
        mix3(CLEAR_HORIZON, HAZY_HORIZON, self.haze())
            * Vec3::new(1.0, 1.0 - 0.1 * warm, 1.0 - 0.25 * warm)
    }

    pub fn zenith(&self) -> Vec3 {
        if self.airless {
            return Vec3::ZERO;
        }
        mix3(CLEAR_ZENITH, HAZY_ZENITH, self.haze())
    }

    /// The sun's glow: sharp strength and exponent, wide strength and exponent. Haze widens it.
    /// Without air only the sun's disc shows.
    pub fn glow(&self) -> [f32; 4] {
        if self.airless {
            return [AIRLESS_DISC[0], AIRLESS_DISC[1], 0.0, 1.0];
        }
        let t = (self.turbidity / CLEAR_TURBIDITY).max(0.25);
        [0.6, 48.0 / t, 0.08 * t, 6.0 / t.sqrt()]
    }

    /// Sunlight at the ground: reddened and dimmed by the air a low sun shines through, more
    /// so in haze. A sun 60° up keeps `sun_colour`.
    pub fn sun_light(&self) -> Vec3 {
        if self.airless {
            return self.sun_colour;
        }
        let alt = self.sun_dir.y.clamp(-1.0, 1.0).asin().to_degrees();
        let extra = air_mass(alt) - REFERENCE_AIR_MASS;
        let k = (self.turbidity / CLEAR_TURBIDITY).max(0.5).sqrt();
        self.sun_colour * Vec3::from(AIR_DEPTH.map(|d| (-(d * k * extra).min(60.0)).exp()))
    }

    /// Skylight strength: weaker in clear air, stronger in haze, and fading as the sun sinks
    /// (a low sun casts deep shadows). None without air.
    pub fn sky_light(&self) -> f32 {
        if self.airless {
            return 0.0;
        }
        let day = 0.35 + 0.65 * smoothstep(-0.02, 0.5, self.sun_dir.y);
        self.ambient * (1.0 + HAZY_AMBIENT * self.haze()) * day
    }

    /// Sky radiance (linear) looking along unit `dir`. Mirrors `sky_colour` in atmosphere.wgsl.
    pub fn sky_colour(&self, dir: Vec3) -> Vec3 {
        let up = dir.y.max(0.0);
        let horizon = self.horizon();
        let mut c = horizon.lerp(self.zenith(), up.powf(0.5));
        // A paler band along the horizon, where the eye looks through the most air.
        c = c.lerp(
            horizon * 1.08 + Vec3::splat(0.03),
            (-up * 18.0).exp() * 0.6 * (!self.airless as u32 as f32),
        );
        let sd = dir.dot(self.sun_dir).max(0.0);
        let g = self.glow();
        c += Vec3::from(SUN_GLOW) * (sd.powf(g[1]) * g[0] + sd.powf(g[3]) * g[2]);
        if dir.y < 0.0 {
            c = c.lerp(self.ground_haze(), (-dir.y * 3.0).clamp(0.0, 1.0));
        }
        c
    }

    fn ground_haze(&self) -> Vec3 {
        if self.airless {
            Vec3::ZERO
        } else {
            Vec3::from(GROUND_HAZE)
        }
    }

    /// The colour fog fades to looking along `dir`: the sky just above the horizon there.
    pub fn fog_colour(&self, dir: Vec3) -> Vec3 {
        self.sky_colour(Vec3::new(dir.x, dir.y.max(0.0), dir.z).normalize_or(Vec3::X))
    }

    /// The valley mist's colour: pale sky lit by the sun.
    pub fn mist_colour(&self) -> Vec3 {
        self.horizon() * 0.85 + self.sun_light() * self.sun_dir.y.max(0.0) * 0.3
    }

    /// Share of light from `p` that reaches `eye` through the height fog. Mirrors
    /// `fog_transmittance` in atmosphere.wgsl: density `d0·exp(−(y − base)/H)` integrated
    /// exactly along the straight line.
    pub fn transmittance(&self, eye: Vec3, p: Vec3) -> f32 {
        if self.fog_density <= 0.0 || self.airless {
            return 1.0;
        }
        let inv_h = 1.0 / self.fog_scale_height_m.max(1.0);
        let len = (p - eye).length();
        let at_eye = (-(eye.y - self.fog_base_m) * inv_h)
            .clamp(-30.0, 30.0)
            .exp();
        let depth = self.fog_density * len * at_eye * line_factor((p.y - eye.y) * inv_h);
        (-depth).exp()
    }

    /// Share of light from `p` that reaches `eye` through the valley mist. Mirrors
    /// `mist_transmittance` in atmosphere.wgsl: the density integrated along the line as
    /// (e^−a − e^−b) / (b − a), a and b the ends' heights over the base in scale heights, which
    /// stays exact when the eye is hundreds of scale heights above a thin mist.
    pub fn mist_transmittance(&self, eye: Vec3, p: Vec3) -> f32 {
        if self.mist_density <= 0.0 || self.airless {
            return 1.0;
        }
        let inv_h = 1.0 / self.mist_scale_height_m.max(1e-3);
        let a = ((eye.y - self.mist_base_m) * inv_h).max(-30.0);
        let b = ((p.y - self.mist_base_m) * inv_h).max(-30.0);
        let along = if (b - a).abs() < 1e-3 {
            (-a).exp() * (1.0 - 0.5 * (b - a))
        } else {
            ((-a).exp() - (-b).exp()) / (b - a)
        };
        (-self.mist_density * (p - eye).length() * along).exp()
    }

    pub(crate) fn uniform(&self, fog_on: bool) -> AtmosphereU {
        let v = |c: Vec3| [c.x, c.y, c.z, 0.0];
        let on = fog_on && !self.airless;
        AtmosphereU {
            sun: [
                self.sun_dir.x,
                self.sun_dir.y,
                self.sun_dir.z,
                self.sky_light(),
            ],
            sun_colour: v(self.sun_light()),
            horizon: v(self.horizon()),
            zenith: v(self.zenith()),
            ground_haze: v(self.ground_haze()),
            glow: self.glow(),
            glow_colour: v(Vec3::from(SUN_GLOW)),
            fog: [
                if on { self.fog_density.max(0.0) } else { 0.0 },
                1.0 / self.fog_scale_height_m.max(1.0),
                self.fog_base_m,
                0.0,
            ],
            mist: [
                if on { self.mist_density.max(0.0) } else { 0.0 },
                1.0 / self.mist_scale_height_m.max(1.0),
                self.mist_base_m,
                0.0,
            ],
            mist_colour: v(self.mist_colour()),
            air: [
                (!self.airless) as u32 as f32,
                if self.airless { 0.0 } else { 0.6 },
                (!self.airless && !self.dry) as u32 as f32,
                0.0,
            ],
        }
    }
}

/// `(1 − e^(−x)) / x`, the mean of `e^(−s)` over `0..x`: how the fog's density changes along a
/// line climbing `x` scale heights. 1 for a level line.
fn line_factor(x: f32) -> f32 {
    let x = x.clamp(-30.0, 30.0);
    if x.abs() < 1e-3 {
        1.0 - 0.5 * x
    } else {
        (1.0 - (-x).exp()) / x
    }
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// `Atmosphere` in the shader (`Atmosphere` in atmosphere.wgsl).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
pub(crate) struct AtmosphereU {
    /// Direction towards the sun, w = skylight strength.
    pub sun: [f32; 4],
    /// Sunlight at the ground.
    pub sun_colour: [f32; 4],
    pub horizon: [f32; 4],
    pub zenith: [f32; 4],
    pub ground_haze: [f32; 4],
    /// Sharp strength, sharp exponent, wide strength, wide exponent.
    pub glow: [f32; 4],
    pub glow_colour: [f32; 4],
    /// Density per metre at the base (0 = off), 1 / scale height, base height (m).
    pub fog: [f32; 4],
    /// The valley mist, as `fog`.
    pub mist: [f32; 4],
    pub mist_colour: [f32; 4],
    /// Air (1) or none (0); the horizon band's strength.
    pub air: [f32; 4],
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn height_fog_matches_a_numeric_integral() {
        let a = Atmosphere {
            fog_density: 2e-4,
            fog_scale_height_m: 800.0,
            fog_base_m: 100.0,
            ..Default::default()
        };
        let eye = Vec3::new(0.0, 1500.0, 0.0);
        for p in [
            Vec3::new(9000.0, 120.0, 3000.0),
            Vec3::new(4000.0, 1500.0, 0.0),
            Vec3::new(100.0, 3500.0, -900.0),
        ] {
            let n = 20_000;
            let len = (p - eye).length();
            let mut depth = 0.0f64;
            for k in 0..n {
                let y = eye.y + (p.y - eye.y) * (k as f32 + 0.5) / n as f32;
                let d = a.fog_density * (-(y - a.fog_base_m) / a.fog_scale_height_m).exp();
                depth += f64::from(d) * f64::from(len) / n as f64;
            }
            let want = (-depth).exp() as f32;
            let got = a.transmittance(eye, p);
            assert!((got - want).abs() < 1e-4, "{p}: {got} vs {want}");
        }
        // Thinner up high: the same distance through the air is clearer above the base.
        let low = a.transmittance(Vec3::new(0.0, 100.0, 0.0), Vec3::new(5000.0, 100.0, 0.0));
        let high = a.transmittance(Vec3::new(0.0, 2500.0, 0.0), Vec3::new(5000.0, 2500.0, 0.0));
        assert!(high > low, "{high} {low}");
        // No fog, no change.
        let clear = Atmosphere::default();
        assert_eq!(clear.transmittance(eye, Vec3::splat(1e5)), 1.0);
    }

    #[test]
    fn fog_fades_to_the_sky_at_the_horizon() {
        let a = Atmosphere::default();
        for az in [0.0f32, 90.0, 200.0, 300.0] {
            let d = Vec3::new(az.to_radians().cos(), 0.0, az.to_radians().sin());
            assert!((a.fog_colour(d) - a.sky_colour(d)).abs().max_element() < 1e-6);
            // Looking down, fog still fades to the horizon's colour, not the ground haze.
            let down = Vec3::new(d.x, -0.3, d.z).normalize();
            assert!((a.fog_colour(down) - a.sky_colour(d)).abs().max_element() < 0.02);
        }
    }

    #[test]
    fn haze_pales_the_sky_and_a_clear_day_keeps_the_old_colours() {
        let clear = Atmosphere {
            sun_dir: sun_direction(90.0, 60.0),
            ..Default::default()
        };
        assert!(
            (clear.horizon() - Vec3::from(CLEAR_HORIZON))
                .abs()
                .max_element()
                < 1e-6
        );
        assert!(
            (clear.zenith() - Vec3::from(CLEAR_ZENITH))
                .abs()
                .max_element()
                < 1e-6
        );
        let hazy = Atmosphere {
            turbidity: 8.0,
            ..clear
        };
        let sat = |c: Vec3| c.max_element() - c.min_element();
        assert!(sat(hazy.zenith()) < sat(clear.zenith()));
        assert!(hazy.horizon().min_element() > clear.horizon().min_element());
        // Haze fills the shadows with more skylight.
        assert!(hazy.sky_light() > clear.sky_light());
    }

    #[test]
    fn a_low_sun_is_warmer_dimmer_and_casts_deeper_shadows() {
        let at = |alt: f32| Atmosphere {
            sun_dir: sun_direction(90.0, alt),
            ..Default::default()
        };
        let (high, low) = (at(60.0), at(6.0));
        // 60° up keeps the sun's own colour.
        assert!((high.sun_light() - high.sun_colour).abs().max_element() < 1e-3);
        let l = low.sun_light();
        assert!(l.x < high.sun_light().x, "dimmer");
        // Red over blue grows as the sun sinks: an orange low sun.
        assert!(l.x / l.z > 1.6 * (SUN_COLOUR[0] / SUN_COLOUR[2]), "{l}");
        assert!(low.sky_light() < high.sky_light());
        // The blue sky over a clear horizon.
        let z = high.sky_colour(Vec3::Y);
        assert!(z.z > 2.0 * z.x, "{z}");
    }

    #[test]
    fn an_airless_sky_is_black_with_no_haze_or_skylight() {
        let a = Atmosphere {
            airless: true,
            fog_density: 1e-3,
            turbidity: 6.0,
            sun_dir: sun_direction(90.0, 5.0),
            ..Default::default()
        };
        let away = Vec3::new(-1.0, 0.2, 0.0).normalize();
        assert_eq!(a.sky_colour(away), Vec3::ZERO);
        assert_eq!(a.sky_light(), 0.0);
        assert_eq!(a.transmittance(Vec3::ZERO, Vec3::splat(1e5)), 1.0);
        // White sunlight even near the horizon.
        assert_eq!(a.sun_light(), a.sun_colour);
        assert_eq!(a.uniform(true).fog[0], 0.0);
    }

    /// A 20 m valley mist seen from 1.5 km up: a ray to the plain through it is veiled, one to
    /// a cliff 300 m above the mist is clear, and the integral matches a numerical one.
    #[test]
    fn thin_valley_mist_veils_only_the_low_ground() {
        let a = Atmosphere {
            mist_density: MIST_DENSITY,
            mist_scale_height_m: 20.0,
            mist_base_m: 0.0,
            ..Default::default()
        };
        let eye = Vec3::new(0.0, 1500.0, 0.0);
        let low = Vec3::new(6000.0, 0.0, 0.0);
        let cliff = Vec3::new(6000.0, 300.0, 0.0);
        let numeric = |p: Vec3| {
            let n = 200_000;
            let step = (p - eye).length() / n as f32;
            let depth: f32 = (0..n)
                .map(|i| {
                    let y = eye.y + (p.y - eye.y) * (i as f32 + 0.5) / n as f32;
                    MIST_DENSITY * (-(y / 20.0)).exp() * step
                })
                .sum();
            (-depth).exp()
        };
        for p in [low, cliff] {
            let (t, want) = (a.mist_transmittance(eye, p), numeric(p));
            assert!((t - want).abs() < 2e-3, "{p}: {t} vs {want}");
        }
        assert!(a.mist_transmittance(eye, low) < 0.8);
        assert!(a.mist_transmittance(eye, cliff) > 0.99);
    }
}

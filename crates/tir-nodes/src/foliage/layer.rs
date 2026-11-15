//! Foliage Layer: how suitable each spot is for one kind of plant (or rock), as a 0..1
//! density. The rules multiply: height band and treeline, slope, sun, water, soil and snow.
//!
//! Treeline fade (density falls from 100 % at treeline − fade to 0 at the treeline), the aspect
//! shift of the treeline, the slope bands per layer and snow over 0.3 clearing trees follow the
//! ecologist notes in `docs/research/foliage-and-terrain-tools.md` (after Körner on treelines).

use super::float;
use crate::shapes::node;
use crate::util::*;
use rayon::prelude::*;
use tir_core::{
    CookCtx, CookError, DataKind, Field, NodeImpl, NodeSchema, ParamSchema, ParamValue, Params,
    PinSchema, Unit, Value,
};

pub const FOLIAGE_LAYER: &str = "foliage_layer";

/// The layer kinds offered by the Kind dropdown, as stored (the last one keeps its rules).
pub const KINDS: [&str; 7] = [
    "conifer",
    "broadleaf",
    "shrubs",
    "grass",
    "flowers",
    "rocks",
    "custom",
];

/// A named layer kind with its preset rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FoliageKind {
    Conifer,
    Broadleaf,
    Shrubs,
    Grass,
    Flowers,
    Rocks,
    Custom,
}

impl FoliageKind {
    pub fn parse(s: &str) -> Self {
        match s {
            "conifer" => Self::Conifer,
            "broadleaf" => Self::Broadleaf,
            "shrubs" => Self::Shrubs,
            "grass" => Self::Grass,
            "flowers" => Self::Flowers,
            "rocks" => Self::Rocks,
            _ => Self::Custom,
        }
    }
    /// The stored id (one of [`KINDS`]).
    pub fn id(self) -> &'static str {
        KINDS[self as usize]
    }
    /// The plain name shown to people and used for an unnamed layer.
    pub fn label(self) -> &'static str {
        [
            "Conifer",
            "Broadleaf",
            "Shrubs",
            "Grass",
            "Flowers",
            "Rocks & debris",
            "Custom",
        ][self as usize]
    }
    /// The preset rule values, in [`RULES`] order; `None` for Custom.
    fn preset(self) -> Option<&'static [f32; RULE_COUNT]> {
        PRESETS.get(self as usize)
    }
}

const RULE_COUNT: usize = 18;

/// The rule settings, in the order of the [`PRESETS`] rows.
const RULES: [&str; RULE_COUNT] = [
    "density",
    "min_height_m",
    "low_fade_m",
    "treeline_m",
    "treeline_fade_m",
    "sun_bearing",
    "treeline_shift_m",
    "sun_pref",
    "slope_full_deg",
    "slope_zero_deg",
    "water_dist_m",
    "riparian_boost",
    "shore_gap_m",
    "wetness_pref",
    "deposition_pref",
    "wear_pref",
    "snow_cutoff",
    "contrast",
];

/// Judgement-call defaults per kind, to be tuned with the snapshot loop. Columns as [`RULES`].
/// Sun direction is a compass bearing (0 north at the top of the map, 90 east, 180 south). The
/// presets' 0 keeps the sun the kinds have always had, which lights the north-facing slopes.
#[rustfmt::skip]
const PRESETS: [[f32; RULE_COUNT]; 6] = [
    // dens  min_h  lfade  tline  tfade  sun   shift spref sfull szero wdist boost shore  wet   dep   wear  snow  contr
    [0.8, -100.0, 50.0, 1800.0, 300.0, 0.0, 100.0, 0.0, 25.0, 40.0, 30.0, 0.0, 3.0, -0.2, 0.3, -1.0, 0.3, 1.0], // conifer
    [0.7, -100.0, 50.0, 1400.0, 300.0, 0.0, 100.0, 0.2, 20.0, 35.0, 30.0, 1.0, 2.0, 0.5, 0.5, -1.0, 0.3, 1.0],  // broadleaf
    [0.6, -100.0, 50.0, 2000.0, 200.0, 0.0, 100.0, 0.2, 30.0, 45.0, 20.0, 0.3, 1.0, 0.0, 0.2, -0.6, 0.3, 1.0],  // shrubs (krummholz above the treeline)
    [0.9, -100.0, 20.0, 2800.0, 300.0, 0.0, 100.0, 0.3, 35.0, 50.0, 0.0, 0.0, 0.5, 0.2, 0.2, -0.8, 0.5, 1.0],   // grass, up to the snowline
    [0.4, -100.0, 20.0, 2600.0, 300.0, 0.0, 100.0, 0.5, 30.0, 45.0, 0.0, 0.0, 1.0, 0.3, 0.1, -0.8, 0.4, 1.0],   // flowers
    [0.5, -1000.0, 0.0, 9000.0, 0.0, 0.0, 0.0, 0.0, 30.0, 0.0, 0.0, 0.0, 0.0, -0.5, -0.5, 0.8, 1.0, 1.0],       // rocks: denser the steeper
];

/// The rule settings a kind fills in when chosen (applied through the node's `on_change` hook,
/// [`NodeSchema::params_after_change`]). `None` for Custom (and unknown ids): the rules stay.
pub fn preset_params(kind: &str) -> Option<Vec<(&'static str, ParamValue)>> {
    let p = FoliageKind::parse(kind).preset()?;
    Some(RULES.iter().zip(p).map(|(n, v)| (*n, float(*v))).collect())
}

fn conifer(name: &str) -> f32 {
    let i = RULES.iter().position(|r| *r == name).expect("a rule");
    PRESETS[0][i]
}

/// A float rule setting whose default is the Conifer preset's.
/// The sun's compass bearing. Projects saved before 15 Nov 2026 kept it under `sun_dir_deg` as
/// a maths angle (0 east, 90 towards +y, which is south).
const SUN_BEARING: &str = "sun_bearing";
const OLD_SUN: &str = "sun_dir_deg";

fn migrate_foliage_layer(old: &Params) -> Params {
    let mut p = old.clone();
    tir_core::migrate::move_maths_angle(&mut p, OLD_SUN, SUN_BEARING);
    p
}

fn migrate_foliage_layer_slider(old: &str) -> Option<tir_core::SliderRename> {
    (old == OLD_SUN).then_some(tir_core::migrate::maths_angle_slider(SUN_BEARING))
}

fn rule(name: &str, label: &str, help: &str, unit: Unit, min: f32, max: f32) -> ParamSchema {
    ParamSchema::float(name, label, help, unit, min, max, conifer(name))
}

fn schema() -> NodeSchema {
    NodeSchema::new(
        FOLIAGE_LAYER,
        "Foliage Layer",
        "Foliage",
        "Shows where one kind of plant or rock grows, from height, slope, sun, water, soil and snow.",
    )
    .synonyms(&[
        "trees", "forest", "vegetation", "plants", "biome", "suitability", "conifer",
        "broadleaf", "grass", "shrubs", "flowers", "rocks", "treeline", "habitat",
    ])
    .input(PinSchema::new("height", DataKind::Height))
    .input(PinSchema::optional("wetness", DataKind::Mask))
    .input(PinSchema::optional("deposition", DataKind::Mask))
    .input(PinSchema::optional("wear", DataKind::Mask))
    .input(PinSchema::optional("snow", DataKind::Mask))
    .input(PinSchema::optional("water", DataKind::Mask))
    .input(PinSchema::optional("mask", DataKind::Mask))
    .output(PinSchema::new("density", DataKind::Mask))
    .param(
        ParamSchema::enumeration(
            "kind",
            "Kind",
            "Which plants this layer is; choosing one fills the rules below with sensible values.",
            &KINDS,
            0,
        )
        .key(),
    )
    .param(
        ParamSchema::text(
            "name",
            "Layer name",
            "The name this layer is exported under (empty: the kind's name).",
            "",
        )
        .display_only(),
    )
    .param(
        rule(
            "density",
            "Density",
            "How dense the layer is where everything suits it.",
            Unit::Ratio,
            0.0,
            1.0,
        )
        .key(),
    )
    .param(
        rule(
            "min_height_m",
            "Lowest height",
            "Nothing grows below this height.",
            Unit::Metres,
            -1000.0,
            9000.0,
        )
        .slider(-500.0, 5000.0)
        .group("Height"),
    )
    .param(
        rule(
            "low_fade_m",
            "Lower fade",
            "How far above the lowest height the layer reaches full density.",
            Unit::Metres,
            0.0,
            2000.0,
        )
        .slider(0.0, 500.0)
        .group("Height"),
    )
    .param(
        rule(
            "treeline_m",
            "Treeline",
            "Nothing grows above this height (the treeline for trees, the snowline for grass).",
            Unit::Metres,
            -1000.0,
            9000.0,
        )
        .slider(0.0, 5000.0)
        .key(),
    )
    .param(
        rule(
            "treeline_fade_m",
            "Treeline fade",
            "How far below the treeline the layer starts to thin out.",
            Unit::Metres,
            0.0,
            2000.0,
        )
        .slider(0.0, 800.0)
        .group("Height"),
    )
    .param(
        rule(
            SUN_BEARING,
            "Sun direction",
            "Compass bearing the sun shines from, clockwise from north at the top of the map (0 north, 90 east, 180 south, 270 west).",
            Unit::Degrees,
            0.0,
            360.0,
        )
        .group("Sun"),
    )
    .param(
        rule(
            "treeline_shift_m",
            "Treeline shift",
            "How much higher the treeline climbs on slopes facing the sun (and lower facing away).",
            Unit::Metres,
            0.0,
            1000.0,
        )
        .slider(0.0, 400.0)
        .group("Sun"),
    )
    .param(
        rule(
            "sun_pref",
            "Sunny or shady",
            "Above 0 favours slopes facing the sun, below 0 the shaded side.",
            Unit::None,
            -1.0,
            1.0,
        )
        .group("Sun"),
    )
    .param(
        rule(
            "slope_full_deg",
            "Full density to",
            "Slopes gentler than this grow at full density.",
            Unit::Degrees,
            0.0,
            90.0,
        )
        .group("Slope"),
    )
    .param(
        rule(
            "slope_zero_deg",
            "None from",
            "Slopes steeper than this grow nothing. Set it below the first to favour steep ground.",
            Unit::Degrees,
            0.0,
            90.0,
        )
        .group("Slope"),
    )
    .param(
        rule(
            "water_dist_m",
            "Riverside band",
            "Ground this close to water counts as riverside.",
            Unit::Metres,
            0.0,
            500.0,
        )
        .slider(0.0, 200.0)
        .group("Water"),
    )
    .param(
        rule(
            "riparian_boost",
            "Riverside boost",
            "How much denser the layer grows in the riverside band (0 = no change).",
            Unit::Ratio,
            0.0,
            2.0,
        )
        .group("Water"),
    )
    .param(
        rule(
            "shore_gap_m",
            "Shore gap",
            "Bare ground left between the water's edge and the layer.",
            Unit::Metres,
            0.0,
            100.0,
        )
        .slider(0.0, 20.0)
        .group("Water"),
    )
    .param(
        rule(
            "wetness_pref",
            "Wet or dry",
            "Above 0 favours wet ground (the Wetness input), below 0 dry ground.",
            Unit::None,
            -1.0,
            1.0,
        )
        .group("Water"),
    )
    .param(
        rule(
            "deposition_pref",
            "Deep soil",
            "Above 0 favours deep soil where sediment settled (the Deposition input), below 0 avoids it.",
            Unit::None,
            -1.0,
            1.0,
        )
        .group("Soil"),
    )
    .param(
        rule(
            "wear_pref",
            "Bare rock",
            "Above 0 favours worn, rocky ground (the Wear input), below 0 avoids it.",
            Unit::None,
            -1.0,
            1.0,
        )
        .group("Soil"),
    )
    .param(
        rule(
            "snow_cutoff",
            "Snow limit",
            "Nothing grows where the Snow input is above this (1 = grows through snow).",
            Unit::Ratio,
            0.0,
            1.0,
        )
        .group("Snow"),
    )
    .param(
        rule(
            "contrast",
            "Contrast",
            "Above 1 keeps the layer to the best spots; below 1 spreads it more evenly.",
            Unit::Ratio,
            0.25,
            4.0,
        )
        .log()
        .advanced(),
    )
    .reach(500.0)
    .on_change(kind_changed)
    .migrate(migrate_foliage_layer)
    .migrate_slider(migrate_foliage_layer_slider)
}

/// Choosing a Kind fills the rules with its preset (Custom keeps them as they are).
fn kind_changed(changed: &str, p: &Params) -> Option<Params> {
    if changed != "kind" {
        return None;
    }
    let kind = p.get("kind")?.as_str();
    Some(
        preset_params(kind)?
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect(),
    )
}

/// The rules read from a node's params.
#[derive(Clone, Copy, Debug)]
pub struct Rules {
    pub density: f32,
    pub min_height_m: f32,
    pub low_fade_m: f32,
    pub treeline_m: f32,
    pub treeline_fade_m: f32,
    /// Compass bearing the sun shines from (0 north, −y).
    pub sun_bearing: f32,
    pub treeline_shift_m: f32,
    pub sun_pref: f32,
    pub slope_full_deg: f32,
    pub slope_zero_deg: f32,
    pub water_dist_m: f32,
    pub riparian_boost: f32,
    pub shore_gap_m: f32,
    pub wetness_pref: f32,
    pub deposition_pref: f32,
    pub wear_pref: f32,
    pub snow_cutoff: f32,
    pub contrast: f32,
}

impl Rules {
    pub fn from_params(p: &Params) -> Self {
        let f = |n| p_f32(p, n);
        Rules {
            density: f("density"),
            min_height_m: f("min_height_m"),
            low_fade_m: f("low_fade_m"),
            treeline_m: f("treeline_m"),
            treeline_fade_m: f("treeline_fade_m"),
            sun_bearing: f(SUN_BEARING),
            treeline_shift_m: f("treeline_shift_m"),
            sun_pref: f("sun_pref"),
            slope_full_deg: f("slope_full_deg"),
            slope_zero_deg: f("slope_zero_deg"),
            water_dist_m: f("water_dist_m"),
            riparian_boost: f("riparian_boost"),
            shore_gap_m: f("shore_gap_m"),
            wetness_pref: f("wetness_pref"),
            deposition_pref: f("deposition_pref"),
            wear_pref: f("wear_pref"),
            snow_cutoff: f("snow_cutoff"),
            contrast: f("contrast"),
        }
    }
}

/// 1 below `full`, 0 above `zero`, smooth between; reversed (rising with slope) when
/// `zero < full`.
fn slope_ramp(s: f32, full: f32, zero: f32) -> f32 {
    if zero >= full {
        1.0 - smoothstep(full, zero, s)
    } else {
        smoothstep(zero, full, s)
    }
}

/// A preference `p` in -1..1 for a 0..1 mask `m`: favouring (p > 0) thins the layer where the
/// mask is low, avoiding (p < 0) thins it where the mask is high; 0 ignores the mask.
fn preference(p: f32, m: f32) -> f32 {
    if p >= 0.0 {
        1.0 - p * (1.0 - m)
    } else {
        1.0 + p * m
    }
}

/// Exact Euclidean distance (metres) from each cell centre to the nearest cell where `mask`
/// is above one half, or `None` when there is no such cell. Two 1D passes after Felzenszwalb
/// & Huttenlocher (2012), "Distance Transforms of Sampled Functions", with each axis's own
/// cell size.
pub fn distance_to(mask: &Field) -> Option<Vec<f32>> {
    const FAR: f32 = 1e20;
    let (w, h) = (mask.w as usize, mask.h as usize);
    let mx = mask.extent.size_m[0] / w as f32;
    let my = mask.extent.size_m[1] / h as f32;
    if !mask.data.iter().any(|&v| v > 0.5) {
        return None;
    }
    let mut d: Vec<f32> = mask
        .data
        .iter()
        .map(|&v| if v > 0.5 { 0.0 } else { FAR })
        .collect();
    d.par_chunks_mut(w).for_each(|row| dt1d(row, mx));
    let mut col = vec![0.0; h];
    let mut out = vec![0.0; w * h];
    for x in 0..w {
        for y in 0..h {
            col[y] = d[y * w + x];
        }
        dt1d(&mut col, my);
        for y in 0..h {
            out[y * w + x] = col[y].sqrt();
        }
    }
    Some(out)
}

/// In-place 1D squared distance transform of `f` (squared metres) with sample spacing `step`.
fn dt1d(f: &mut [f32], step: f32) {
    let n = f.len();
    let src = f.to_vec();
    let pos = |i: usize| i as f32 * step;
    let mut v = vec![0usize; n];
    let mut z = vec![0f32; n + 1];
    let mut k = 0usize;
    z[0] = f32::NEG_INFINITY;
    z[1] = f32::INFINITY;
    let cross = |q: usize, p: usize| {
        ((src[q] + pos(q) * pos(q)) - (src[p] + pos(p) * pos(p))) / (2.0 * (pos(q) - pos(p)))
    };
    for q in 1..n {
        let mut s = cross(q, v[k]);
        while s <= z[k] {
            k -= 1;
            s = cross(q, v[k]);
        }
        k += 1;
        v[k] = q;
        z[k] = s;
        z[k + 1] = f32::INFINITY;
    }
    k = 0;
    for (q, out) in f.iter_mut().enumerate() {
        while z[k + 1] < pos(q) {
            k += 1;
        }
        let dx = pos(q) - pos(v[k]);
        *out = dx * dx + src[v[k]];
    }
}

/// The density of a layer with `rules` over `height`, with the optional masks (each already
/// at the height's resolution).
pub struct Masks<'a> {
    pub wetness: Option<&'a Field>,
    pub deposition: Option<&'a Field>,
    pub wear: Option<&'a Field>,
    pub snow: Option<&'a Field>,
    pub water: Option<&'a Field>,
    pub user: Option<&'a Field>,
}

pub fn suitability(height: &Field, m: &Masks, r: &Rules) -> Field {
    let water_dist = m.water.and_then(distance_to);
    let mx = height.extent.size_m[0] / height.w as f32;
    let my = height.extent.size_m[1] / height.h as f32;
    // Worked through the maths angle (from +x towards +y) the node once saved, so projects
    // cook exactly as before.
    let sun = tir_core::migrate::maths_from_bearing(r.sun_bearing).to_radians();
    let (sx, sy) = (sun.cos(), sun.sin());
    let w = height.w;
    let at = |f: Option<&Field>, i: usize| f.map(|f| f.data[i].clamp(0.0, 1.0));
    Field::from_fn(height.w, height.h, height.extent, |x, y| {
        let i = y as usize * w as usize + x as usize;
        let h = height.get(x, y);
        let (xi, yi) = (x as i64, y as i64);
        let gx = (height.get_clamped(xi + 1, yi) - height.get_clamped(xi - 1, yi)) / (2.0 * mx);
        let gy = (height.get_clamped(xi, yi + 1) - height.get_clamped(xi, yi - 1)) / (2.0 * my);
        let grad = (gx * gx + gy * gy).sqrt();
        let slope = grad.atan().to_degrees();
        // How squarely the slope faces the sun (-1 away .. 1 towards), fading out on flat
        // ground, which faces nowhere.
        let sunny = if grad > 1e-6 {
            (-gx * sx - gy * sy) / grad * smoothstep(2.0, 10.0, slope)
        } else {
            0.0
        };
        let treeline = r.treeline_m + r.treeline_shift_m * sunny;
        let mut d = r.density
            * smoothstep(r.min_height_m - r.low_fade_m, r.min_height_m, h)
            * (1.0 - smoothstep(treeline - r.treeline_fade_m, treeline, h))
            * slope_ramp(slope, r.slope_full_deg, r.slope_zero_deg)
            * (1.0 + 0.5 * r.sun_pref * sunny);
        if let Some(v) = at(m.wetness, i) {
            d *= preference(r.wetness_pref, v);
        }
        if let Some(v) = at(m.deposition, i) {
            d *= preference(r.deposition_pref, v);
        }
        if let Some(v) = at(m.wear, i) {
            d *= preference(r.wear_pref, v);
        }
        if let Some(v) = at(m.snow, i)
            && r.snow_cutoff < 1.0
        {
            d *= 1.0 - smoothstep(r.snow_cutoff - 0.15, r.snow_cutoff, v);
        }
        if let Some(v) = at(m.water, i) {
            d *= 1.0 - v;
        }
        if let Some(dist) = &water_dist {
            let dist = dist[i];
            if r.shore_gap_m > 0.0 {
                d *= smoothstep(0.0, r.shore_gap_m, dist);
            }
            if r.water_dist_m > 0.0 {
                let near = 1.0 - smoothstep(0.5 * r.water_dist_m, r.water_dist_m, dist);
                d *= 1.0 + r.riparian_boost * near;
            }
        }
        if let Some(v) = at(m.user, i) {
            d *= v;
        }
        d.clamp(0.0, 1.0).powf(r.contrast)
    })
}

node!(FoliageLayer, schema(), |ctx, inputs, p| {
    let height = input_field(inputs, 0, "height")?;
    let height = fit(ctx, height);
    let fitted: Vec<Option<Field>> = (1..7)
        .map(|i| opt_field(inputs, i).map(|f| fit(ctx, f)))
        .collect();
    let m = Masks {
        wetness: fitted[0].as_ref(),
        deposition: fitted[1].as_ref(),
        wear: fitted[2].as_ref(),
        snow: fitted[3].as_ref(),
        water: fitted[4].as_ref(),
        user: fitted[5].as_ref(),
    };
    ctx.cancel.check()?;
    Ok(vec![mask(suitability(&height, &m, &Rules::from_params(p)))])
});

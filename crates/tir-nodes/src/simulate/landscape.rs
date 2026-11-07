//! The layered erosion stack: Uplift turns guides into an uplift rate and a rock hardness,
//! Landscape Erosion grows the valley network and the ridges between them on a fixed coarse
//! grid (independent of the output resolution) and lays it smoothly over the output grid, and
//! Surface Erosion wears rills into the result at the output resolution.
//!
//! Landscape Erosion is the stream-power law with hillslope diffusion and talus
//! (`fluvial::fluvial_with`: Braun & Willett, Geomorphology 180–181, 2013, implicit and O(n) per
//! step, over the breached Priority-Flood routing surface, multiple flow directions on
//! hillslopes and one receiver in channels) run with a spatial uplift towards steady state,
//! where incision balances uplift. The coarse grid's heights stand at warped and jittered
//! points, one per cell (`jitter`): routed between their true positions, the valleys have no
//! preferred direction, where on the square grid they ran ruler-straight along its axes and
//! diagonals.
//! Closed hollows fill with sediment as lakes do, as valley
//! floors graded down towards their outlet, never flat (`fluvial::fill_hollows`), so the node
//! makes no lakes: those are the graph's choice. On the
//! coarse grid one-cell channels are 30–60 m wide, as
//! real valley floors are; laid over the output grid with a cubic B-spline (C², never
//! overshoots), their centre lines curve instead of stepping from cell to cell.

use crate::shapes::node;
use crate::simulate::flow::ROUTING_DEFAULT_SEED;
use crate::simulate::fluvial::{
    CHANNEL_AREA_M2, EdgeMode, FluvialExtra, FluvialParams, FluvialResult, HOLLOW_FILL_RISE_M,
    fluvial_with,
};
use crate::simulate::jitter::{GATHER_SIGMA, Jitter};
use crate::simulate::maps::{DRAINAGE, MapScale, data_map};
use crate::util::*;
use std::borrow::Cow;
use tir_core::{
    CookCtx, CookError, DataKind, Extent, Field, NodeImpl, NodeSchema, ParamSchema, Params,
    PinSchema, Registry, Unit, Value,
};

pub fn register(r: &mut Registry) {
    r.register(Uplift);
    r.register(LandscapeErosion);
    r.register(SurfaceErosion);
}

/// An uplift wire carries metres of rise per million years; the solver works in metres a year.
const PER_MYR: f32 = 1.0e-6;

/// Coarse cells of Landscape Erosion (metres): the sensible range of the setting.
pub const LANDSCAPE_CELL_M: (f32, f32) = (30.0, 60.0);

/// Most coarse cells along a side; on larger maps the coarse cell grows past the setting.
const LANDSCAPE_MAX_CELLS: f32 = 1024.0;

/// Years per step of Landscape Erosion. The incision is implicit (stable at any step) and the
/// steps do not depend on the output resolution, so a preview and a build grow the same land.
const LANDSCAPE_YEARS_PER_STEP: f32 = 2000.0;

/// Incision coefficient K at "River cutting" 1 (m^(1−2m)/yr at m = 0.5), rescaled for other m
/// so that a 1 km² catchment cuts at the same rate whatever the concavity.
const LANDSCAPE_K: f32 = 2.0e-5;

/// Depth (m) of the input's closed hollows, which the solve fills with sediment, over which the
/// input's fine relief fades out.
const BURIED_M: (f32, f32) = (1.0, 10.0);

/// Drainage area (m²) at which K is the same for every concavity.
const K_REFERENCE_AREA_M2: f32 = 1.0e6;

/// Cubic B-spline weights for the four samples around fractional offset `t` (0..1).
fn bspline_weights(t: f32) -> [f32; 4] {
    let (t2, t3) = (t * t, t * t * t);
    let s = 1.0 - t;
    [
        s * s * s / 6.0,
        (3.0 * t3 - 6.0 * t2 + 4.0) / 6.0,
        (-3.0 * t3 + 3.0 * t2 + 3.0 * t + 1.0) / 6.0,
        t3 / 6.0,
    ]
}

/// `f` at continuous pixel coordinates (pixel centres at i + 0.5), smoothed by the cubic
/// B-spline: continuous to the second derivative, so slopes and their changes have no seams,
/// and a weighted mean of its samples, so it never overshoots them. Edges are clamped.
pub(crate) fn sample_bspline(f: &Field, px: f32, py: f32) -> f32 {
    let (u, v) = (px - 0.5, py - 0.5);
    let (x0, y0) = (u.floor(), v.floor());
    let (wx, wy) = (bspline_weights(u - x0), bspline_weights(v - y0));
    let (x0, y0) = (x0 as i64 - 1, y0 as i64 - 1);
    let mut acc = 0.0f32;
    for (j, wyj) in wy.iter().enumerate() {
        let mut row = 0.0f32;
        for (i, wxi) in wx.iter().enumerate() {
            row += wxi * f.get_clamped(x0 + i as i64, y0 + j as i64);
        }
        acc += wyj * row;
    }
    acc
}

/// `src` on a `w`×`h` grid over the same extent, sampled with [`sample_bspline`]. Onto a
/// coarser grid it is first blurred over the new cell (Gaussian, σ half a new cell), so
/// nothing finer than a cell aliases.
pub(crate) fn regrid(src: &Field, w: u32, h: u32) -> Field {
    regrid_at(src, w, h, None)
}

/// [`regrid`] sampled at the points of `jitter` (one per cell) instead of the cell centres.
fn regrid_at(src: &Field, w: u32, h: u32, jitter: Option<&Jitter>) -> Field {
    let (sx, sy) = (src.w as f32 / w as f32, src.h as f32 / h as f32);
    let ratio = sx.max(sy);
    let pre = if ratio > 1.0 {
        Cow::Owned(gaussian_blur(src, 0.5 * ratio))
    } else {
        Cow::Borrowed(src)
    };
    Field::from_fn(w, h, src.extent, |x, y| {
        let o = jitter.map_or([0.0; 2], |j| j.offset((y * w + x) as usize));
        sample_bspline(
            &pre,
            (x as f32 + 0.5 + o[0]) * sx,
            (y as f32 + 0.5 + o[1]) * sy,
        )
    })
}

/// Size of the coarse grid of Landscape Erosion over `extent` for a coarse cell of `cell_m`
/// metres (clamped to [`LANDSCAPE_CELL_M`], and grown on very large maps).
pub fn coarse_dims(extent: Extent, cell_m: f32) -> (u32, u32) {
    let side = extent.size_m[0].max(extent.size_m[1]);
    let cell = cell_m
        .clamp(LANDSCAPE_CELL_M.0, LANDSCAPE_CELL_M.1)
        .max(side / LANDSCAPE_MAX_CELLS);
    let n = |s: f32| ((s / cell).round() as u32).max(8);
    (n(extent.size_m[0]), n(extent.size_m[1]))
}

/// Settings of Landscape Erosion in solver units.
pub struct LandscapeParams {
    /// Coarse cell (m).
    pub cell_m: f32,
    pub years: f32,
    /// "River cutting", 0..1.
    pub strength: f32,
    /// Concavity m/n (n = 1).
    pub concavity: f32,
    /// Hillslope diffusivity D (m²/yr).
    pub diffusion: f32,
    /// Steepest slope hillslopes hold (degrees).
    pub talus_deg: f32,
    /// Share of the input's relief finer than a coarse cell laid back on the hillslopes.
    pub keep_detail: f32,
    pub seed: u32,
    /// What the map edge does.
    pub edge: EdgeMode,
}

/// The "edge" options of Landscape Erosion, in the order of [`EdgeMode`]'s choices there.
const EDGE_OPTIONS: [&str; 3] = ["outlets", "lowered", "fixed"];

fn edge_mode(name: &str) -> EdgeMode {
    match name {
        "lowered" => EdgeMode::Lowered,
        "fixed" => EdgeMode::Fixed,
        _ => EdgeMode::Outlets,
    }
}

pub struct LandscapeResult {
    /// At the input's resolution.
    pub height: Vec<f32>,
    /// Drainage area (m²), at the input's resolution.
    pub area: Vec<f32>,
    /// Lowering (m), at the input's resolution.
    pub wear: Vec<f32>,
    /// The coarse solve.
    pub coarse: Field,
    pub coarse_area: Vec<f32>,
}

/// Landscape Erosion of `src`: uplift (`uplift`, metres per million years, none if absent)
/// and stream-power incision with hillslope diffusion and talus for `years` on the coarse
/// grid, laid smoothly over `src`'s grid with some of `src`'s finer relief kept on the
/// hillslopes. `hardness` 1 does not erode.
pub fn landscape_erosion(
    src: &Field,
    uplift: Option<&Field>,
    hardness: Option<&Field>,
    p: &LandscapeParams,
    tick: impl FnMut() -> Result<(), CookError>,
) -> Result<LandscapeResult, CookError> {
    let (cw, ch) = coarse_dims(src.extent, p.cell_m);
    // The coarse ground at one point per cell, off the cell centres (see `jitter`).
    let jitter = Jitter::new(cw, ch, src.extent, p.seed);
    let coarse_in = regrid_at(src, cw, ch, Some(&jitter));
    // A fixed edge is the base level everywhere: it does not rise. Otherwise the edge rises
    // with the land and the solver holds the base level just beyond the map where water leaves.
    let held = p.edge == EdgeMode::Fixed;
    let edge = |i: usize| {
        let (x, y) = (i as u32 % cw, i as u32 / cw);
        held && (x == 0 || y == 0 || x == cw - 1 || y == ch - 1)
    };
    let rate: Vec<f32> = match uplift {
        Some(u) => regrid_at(u, cw, ch, Some(&jitter))
            .data
            .iter()
            .enumerate()
            .map(|(i, &v)| if edge(i) { 0.0 } else { v * PER_MYR })
            .collect(),
        None => vec![0.0; (cw * ch) as usize],
    };
    let hard = hardness.map(|m| regrid_at(m, cw, ch, Some(&jitter)).map(|v| v.clamp(0.0, 1.0)));
    let m = p.concavity.clamp(0.2, 0.8);
    let fp = FluvialParams {
        k: p.strength * LANDSCAPE_K * K_REFERENCE_AREA_M2.powf(0.5 - m),
        m,
        diffusion: p.diffusion,
        talus_deg: p.talus_deg,
        deposition: 0.0,
        uplift: 0.0,
        seed: p.seed,
    };
    let steps = if p.years > 0.0 {
        (p.years / LANDSCAPE_YEARS_PER_STEP)
            .round()
            .clamp(10.0, 1000.0) as u32
    } else {
        0
    };
    let extra = FluvialExtra {
        uplift: Some(&rate),
        channel_area: CHANNEL_AREA_M2,
        edge: p.edge,
        fill_hollows: true,
        jitter: Some(&jitter),
        repose: None,
    };
    let FluvialResult {
        height, area, wear, ..
    } = fluvial_with(&coarse_in, &fp, p.years, steps, hard.as_ref(), &extra, tick)?;
    // From the points back to the cell centres.
    let coarse = Field {
        data: jitter.to_grid(&height),
        ..coarse_in.clone()
    };
    // Areas are laid over the output grid as logarithms: they span orders of magnitude.
    let ln_area = jitter.to_grid_max(&area.iter().map(|a| a.max(1.0).ln()).collect::<Vec<_>>());
    // Coarse fields on the output grid. Any reconstruction from a square lattice carries the
    // lattice's own directions at the scale of a cell (a tensor-product spline turns a
    // diagonal ridge into a row of bumps); an isotropic Gaussian over one coarse cell removes
    // them, and nothing finer than two cells is real on that grid anyway. Laying the points on
    // the centres has spread the values by `GATHER_SIGMA` already: the blur makes up the rest.
    let post_px = src.w as f32 / cw as f32 * (1.0 - GATHER_SIGMA * GATHER_SIGMA).sqrt();
    let on_grid = |data: &[f32]| {
        let f = regrid(
            &Field {
                data: data.to_vec(),
                ..coarse_in.clone()
            },
            src.w,
            src.h,
        );
        gaussian_blur(&f, post_px).data
    };
    let area_out: Vec<f32> = on_grid(&ln_area).iter().map(|v| v.exp()).collect();
    let smooth_out = on_grid(&coarse.data);
    let smooth_in = on_grid(&jitter.to_grid(&coarse_in.data));
    // The input's relief finer than a coarse cell, kept on bare hillslopes only: on a valley
    // floor it would dam the water the coarse solve led through, and where the solve laid
    // sediment it lies buried: the solve fills the input's closed hollows first of all (with no
    // time, nothing is filled or buried).
    let (lo, hi) = (CHANNEL_AREA_M2.ln(), (10.0 * CHANNEL_AREA_M2).ln());
    let buried = if steps > 0 {
        let lake_fill: Vec<f32> = crate::simulate::flow::fill_sinks(&coarse_in, 0.0)
            .data
            .iter()
            .zip(&coarse_in.data)
            .map(|(f, g)| f - g)
            .collect();
        on_grid(&jitter.to_grid(&lake_fill))
    } else {
        vec![0.0; src.data.len()]
    };
    let mut height: Vec<f32> = (0..src.data.len())
        .map(|i| {
            let hill = 1.0 - smoothstep(lo, hi, area_out[i].max(1.0).ln());
            let hill = hill * (1.0 - smoothstep(BURIED_M.0, BURIED_M.1, buried[i]));
            smooth_out[i] + p.keep_detail * hill * (src.data[i] - smooth_in[i])
        })
        .collect();
    // The coarse land drains everywhere, but laying it over a finer grid does not keep that:
    // the blur raises a narrow gorge where it cuts through a ridge, and the kept detail can
    // dam a small valley. Those hollows, all finer than a coarse cell, are filled level (the
    // coarse floors they lie in are graded already; grading them again would make the land
    // depend on the output resolution and could raise a dammed channel over its banks).
    if steps > 0 {
        height = crate::simulate::flow::fill_sinks(
            &Field {
                w: src.w,
                h: src.h,
                extent: src.extent,
                data: height,
            },
            HOLLOW_FILL_RISE_M,
        )
        .data;
    }
    Ok(LandscapeResult {
        height,
        area: area_out,
        wear: on_grid(&jitter.to_grid(&wear)),
        coarse,
        coarse_area: ln_area.iter().map(|v| v.exp()).collect(),
    })
}

/// A data map of `v` (one value per cell of the cook) through `scale`.
fn map(ctx: &CookCtx, v: &[f32], scale: MapScale) -> Value {
    mask(data_map(ctx.w, ctx.h, ctx.extent, v, scale))
}

/// Landscape Erosion's Wear map: 1 at this many metres of ground worn away.
pub const LANDSCAPE_WEAR_FULL_M: f32 = 300.0;
/// Surface Erosion's Wear map: 1 at this many metres of ground cut away.
pub const SURFACE_WEAR_FULL_M: f32 = 50.0;
/// Surface Erosion's Deposit map: 1 at this many metres of sediment laid down.
pub const SURFACE_DEPOSIT_FULL_M: f32 = 10.0;

node!(
    Uplift,
    NodeSchema::new(
        "uplift",
        "Uplift",
        "Simulate",
        "Turns a height guide into how fast the ground rises and how hard its rock is, for Landscape Erosion."
    )
    .synonyms(&[
        "tectonics",
        "rise",
        "uplift rate",
        "mountain building",
        "rock hardness",
        "erodibility",
        "guide"
    ])
    // A height is read as a shape (stretched from its lowest to its highest point while
    // "Stretch guide" is on); a mask wired in is an absolute share of the rate.
    .input(PinSchema::new("guide", DataKind::Height).and_mask())
    .input(PinSchema::optional("hardness", DataKind::Mask))
    .input(PinSchema::optional("mask", DataKind::Mask))
    .output(PinSchema::new("uplift", DataKind::Height))
    .output(PinSchema::new("hardness", DataKind::Mask))
    .param(
        ParamSchema::float(
            "rate",
            "Uplift per million years",
            "How many metres the highest part of the guide rises in a million years (the Alps rise about 1000).",
            Unit::Metres,
            0.0,
            10000.0,
            1000.0
        )
        .key()
    )
    .param(
        ParamSchema::float(
            "hardness",
            "Rock hardness",
            "How hard the rock is where no hardness is wired in: hard rock wears slowly and stands higher.",
            Unit::Ratio,
            0.0,
            1.0,
            0.3
        )
        .key()
    )
    .param(ParamSchema::boolean(
        "normalise",
        "Stretch guide",
        "On: the lowest point of the guide does not rise and its highest rises at the full rate. Off: a guide of 1 rises at the full rate and 0.5 at half, so a flat block rises evenly.",
        true
    )),
    |ctx, inputs, p| {
        let guide = fit(ctx, input_field(inputs, 0, "guide")?);
        let (lo, range) = if p_bool(p, "normalise") {
            let (lo, hi) = guide.min_max();
            (lo, (hi - lo).max(1e-6))
        } else {
            (0.0, 1.0)
        };
        let rate = p_f32(p, "rate").max(0.0);
        let within = opt_field(inputs, 2).map(|m| fit(ctx, m));
        let uplift: Vec<f32> = guide
            .data
            .iter()
            .enumerate()
            .map(|(i, &g)| {
                let m = within.as_ref().map_or(1.0, |m| m.data[i].clamp(0.0, 1.0));
                ((g - lo) / range).clamp(0.0, 1.0) * rate * m
            })
            .collect();
        let hardness = match opt_field(inputs, 1) {
            Some(h) => fit(ctx, h).map(|v| v.clamp(0.0, 1.0)),
            None => {
                let c = p_f32(p, "hardness").clamp(0.0, 1.0);
                Field {
                    w: ctx.w,
                    h: ctx.h,
                    extent: ctx.extent,
                    data: vec![c; (ctx.w * ctx.h) as usize],
                }
            }
        };
        Ok(vec![
            height(Field {
                data: uplift,
                ..guide
            }),
            mask(hardness),
        ])
    }
);

node!(
    LandscapeErosion,
    NodeSchema::new(
        "landscape_erosion",
        "Landscape Erosion",
        "Simulate",
        "Rivers and rising rock shape whole mountain ranges over hundreds of thousands of years: branching valleys and the ridges between them. Its maps are in fixed units: Flow runs from a hillside's own water (1000 m² draining through) to a big river (100 km²), and Wear is 1 at 300 m worn away."
    )
    .synonyms(&[
        "landscape evolution",
        "steady state",
        "stream power",
        "valley network",
        "drainage",
        "mountain range",
        "fluvial",
        "uplift",
        "erosion"
    ])
    .input(PinSchema::new("height", DataKind::Height))
    .input(PinSchema::optional("uplift", DataKind::Height))
    .input(PinSchema::optional("hardness", DataKind::Mask))
    .output(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("flow", DataKind::Mask))
    .output(PinSchema::new("wear", DataKind::Mask))
    .param(
        ParamSchema::float(
            "age",
            "Duration",
            "How long the rivers cut while the ground rises. Half a million years brings most ranges close to balance.",
            Unit::Years,
            0.0,
            5_000_000.0,
            500_000.0
        )
        .key()
    )
    .param(
        ParamSchema::float(
            "strength",
            "River cutting",
            "How easily running water cuts rock (0.5 is average rock).",
            Unit::Ratio,
            0.0,
            1.0,
            0.5
        )
        .key()
    )
    .param(ParamSchema::float(
        "smoothing",
        "Slope softening",
        "How fast soil creeps downhill and rounds the ridges (0 keeps ridges sharp).",
        Unit::Ratio,
        0.0,
        1.0,
        0.2
    ))
    .param(ParamSchema::float(
        "talus",
        "Steepest slope",
        "Hillsides steeper than this shed rock until they settle at it.",
        Unit::Degrees,
        20.0,
        60.0,
        38.0
    ))
    .param(ParamSchema::float(
        "concavity",
        "Valley concavity",
        "How quickly river beds flatten downstream (stream-power m/n; 0.45 is typical).",
        Unit::None,
        0.3,
        0.7,
        0.45
    ))
    .param(ParamSchema::float(
        "cell",
        "Landscape cell",
        "Size of the grid the valleys are grown on. It does not change with the output resolution.",
        Unit::Metres,
        LANDSCAPE_CELL_M.0,
        LANDSCAPE_CELL_M.1,
        40.0
    ))
    .param(
        ParamSchema::float(
            "detail",
            "Keep fine detail",
            "How much of the input's small bumps stay on the hillsides (valley floors stay smooth).",
            Unit::Ratio,
            0.0,
            1.0,
            0.3
        )
        .key()
    )
    .param(ParamSchema::enumeration(
        "edge",
        "Map edge",
        "Outlets: rivers leave the map where big valleys reach it and the rest of the edge rises with the land. Lowered: the whole edge rises and wears down wherever water runs off. Fixed: the edge stays at its starting height (can leave a raised rim).",
        &EDGE_OPTIONS,
        0
    ))
    .param(ParamSchema::seed_with(
        "seed",
        "Changes which way the small valleys wander, without changing how much the land wears down.",
        ROUTING_DEFAULT_SEED
    ))
    .reach(100000.0)
    .approximate(),
    |ctx, inputs, p| {
        let src = fit(ctx, input_field(inputs, 0, "height")?);
        let uplift = opt_field(inputs, 1).map(|f| fit(ctx, f));
        let hardness = opt_field(inputs, 2).map(|f| fit(ctx, f));
        let params = LandscapeParams {
            cell_m: p_f32(p, "cell"),
            years: p_f32(p, "age"),
            strength: p_f32(p, "strength"),
            concavity: p_f32(p, "concavity"),
            diffusion: p_f32(p, "smoothing") * 0.05,
            talus_deg: p_f32(p, "talus"),
            keep_detail: p_f32(p, "detail").clamp(0.0, 1.0),
            seed: p_seed_or(p, "seed", ROUTING_DEFAULT_SEED),
            edge: edge_mode(p_str(p, "edge")),
        };
        ctx.cancel.check()?;
        let r = landscape_erosion(
            &src,
            uplift.as_ref(),
            hardness.as_ref(),
            &params,
            || ctx.cancel.check(),
        )?;
        Ok(vec![
            height(Field {
                data: r.height,
                ..src
            }),
            map(ctx, &r.area, DRAINAGE),
            map(
                ctx,
                &r.wear,
                MapScale::Linear {
                    full: LANDSCAPE_WEAR_FULL_M,
                },
            ),
        ])
    }
);

/// Hillslope diffusivity (m²/yr) that spaces rills `spacing` metres apart against incision
/// coefficient `k` (m = 0.5): valley spacing grows as √(D/K) (Perron, Kirchner & Dietrich,
/// "Formation of evenly spaced ridges and valleys", Nature 460, 2009).
pub fn rill_diffusion(k: f32, spacing_m: f32) -> f32 {
    0.5 * k * spacing_m * spacing_m
}

/// Largest change of erodibility from place to place in Surface Erosion (±20 %).
const RILL_JITTER: f32 = 0.2;

/// Surface Erosion's incision coefficient and hardness for `k` and the wired `hardness`.
///
/// With one K and one D everywhere the rills settle at the single wavelength where incision
/// balances diffusion (√(D/K), Perron et al. 2009) and comb the slopes at a regular pitch.
/// Real ground varies in how easily it cuts, so the rock's erodibility here varies by up to
/// ±[`RILL_JITTER`] in smooth patches about half a rill spacing across (world position and the
/// node's seed): the local spacing then wanders by about ±10 % and the comb loses its single
/// pitch. The mean erodibility is unchanged. Folded into the hardness (1 − erodibility) so the
/// CPU and GPU solvers see the same rock.
fn rill_rock(
    ctx: &CookCtx,
    k: f32,
    hardness: Option<&Field>,
    spacing_m: f32,
    seed: u32,
) -> (f32, Field) {
    let f = crate::noise::Fractal {
        octaves: 2,
        lacunarity: 2.0,
        gain: 0.5,
        seed: seed ^ 0x7241_11a5,
    };
    // Patches of about half a rill spacing (measured: broader patches leave the comb nearly as
    // regular, rib p90 3.75 → 3.62 at two spacings against 3.14 at half a spacing).
    let scale = 0.5 * spacing_m.max(1.0);
    let jitter = from_world(ctx, |x, y| {
        1.0 + RILL_JITTER * (2.0 * f.fbm(x / scale, y / scale)).clamp(-1.0, 1.0)
    });
    let top = 1.0 + RILL_JITTER;
    let rock = Field {
        data: jitter
            .data
            .iter()
            .enumerate()
            .map(|(i, &j)| {
                let soft = hardness.map_or(1.0, |m| 1.0 - m.data[i].clamp(0.0, 1.0));
                1.0 - soft * j / top
            })
            .collect(),
        ..jitter
    };
    (k * top, rock)
}

node!(
    SurfaceErosion,
    NodeSchema::new(
        "surface_erosion",
        "Surface Erosion",
        "Simulate",
        "Rain wears rills and gullies into the slopes at full detail: use it after Landscape Erosion. Its maps are in fixed units: Flow runs from a hillside's own water (1000 m² draining through) to a big river (100 km²), Wear is 1 at 50 m cut away and Deposit 1 at 10 m laid down."
    )
    .synonyms(&[
        "rills",
        "gullies",
        "fine erosion",
        "weathering",
        "detail erosion",
        "wear",
        "stream power"
    ])
    .input(PinSchema::new("height", DataKind::Height))
    .input(PinSchema::optional("hardness", DataKind::Mask))
    .output(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("flow", DataKind::Mask))
    .output(PinSchema::new("wear", DataKind::Mask))
    .output(PinSchema::new("deposit", DataKind::Mask))
    .param(
        ParamSchema::float(
            "age",
            "Age",
            "How long the rain has been wearing the slopes.",
            Unit::Years,
            0.0,
            500_000.0,
            30_000.0
        )
        .key()
    )
    .param(
        ParamSchema::float(
            "strength",
            "Cutting",
            "How easily running water cuts the surface (0.5 is average rock).",
            Unit::Ratio,
            0.0,
            1.0,
            0.5
        )
        .key()
    )
    .param(
        ParamSchema::float(
            "spacing",
            "Rill spacing",
            "Typical distance between neighbouring rills and gullies.",
            Unit::Metres,
            5.0,
            300.0,
            40.0
        )
        .key()
    )
    .param(
        ParamSchema::float(
            "channel_area",
            "Channel start (m²)",
            "Area of slope, in square metres, that drains into a spot before its water runs in one channel.",
            Unit::None,
            2_000.0,
            2_000_000.0,
            CHANNEL_AREA_M2
        )
        .log()
    )
    .param(ParamSchema::float(
        "talus",
        "Scree angle",
        "Slopes steeper than this crumble into scree. 0 turns it off.",
        Unit::Degrees,
        0.0,
        89.0,
        38.0
    ))
    .param(ParamSchema::float(
        "deposition",
        "Deposition",
        "How much of the loosened rock settles in the valley floors instead of washing away.",
        Unit::Ratio,
        0.0,
        1.0,
        0.4
    ))
    .param(ParamSchema::float(
        "detail",
        "Detail",
        "Number of simulation steps: more gives finer rills and takes longer.",
        Unit::Ratio,
        0.0,
        1.0,
        0.5
    ))
    .param(ParamSchema::seed_with(
        "seed",
        "Changes which way the rills wander, without changing how much the land wears down.",
        ROUTING_DEFAULT_SEED
    ))
    .param(ParamSchema::float(
        "hard_steepen",
        "Hard rock steepening",
        "How much steeper than the Scree angle hard rock stands: fully hard rock up to this many degrees steeper (85° at most), softer rock in between, so hard layers keep their cliffs. Needs a hardness input. 0 = hardness only slows the wear.",
        Unit::Degrees,
        0.0,
        60.0,
        0.0
    ))
    .reach(100000.0)
    .approximate(),
    |ctx, inputs, p| {
        let src = fit(ctx, input_field(inputs, 0, "height")?);
        let hardness = opt_field(inputs, 1).map(|m| fit(ctx, m));
        let age = p_f32(p, "age");
        let steps = (20.0 + 100.0 * p_f32(p, "detail")).round() as u32;
        let steps = if age > 0.0 { steps } else { 0 };
        let k = p_f32(p, "strength") * 4e-5;
        let spacing = p_f32(p, "spacing");
        let seed = p_seed_or(p, "seed", ROUTING_DEFAULT_SEED);
        // The wired hardness sets the talus angle; the rill jitter folded into the rock below
        // only varies how readily it wears.
        let repose = crate::simulate::thermal::repose_per_cell(
            p_f32(p, "talus"),
            p_f32(p, "hard_steepen"),
            ctx.cell_m(),
            hardness.as_ref(),
        );
        let (k_top, rock) = rill_rock(ctx, k, hardness.as_ref(), spacing, seed);
        let hardness = Some(rock);
        let params = FluvialParams {
            k: k_top,
            m: 0.5,
            // The spacing is set by the mean erodibility.
            diffusion: rill_diffusion(k, spacing),
            talus_deg: p_f32(p, "talus"),
            deposition: p_f32(p, "deposition"),
            uplift: 0.0,
            seed,
        };
        let channel_area = p_f32(p, "channel_area").max(1.0);
        // The GPU solver spreads hillslope water up to Erosion's channel area; any other area
        // runs on the CPU reference.
        let gpu = if channel_area == CHANNEL_AREA_M2 {
            let rock = hardness.as_ref();
            crate::gpu::erosion(ctx, &src, &params, age, steps, rock, repose.as_deref())
        } else {
            None
        };
        let r = match gpu {
            Some(r) => r,
            None => {
                ctx.cancel.check()?;
                let extra = FluvialExtra {
                    uplift: None,
                    channel_area,
                    edge: EdgeMode::Fixed,
                    fill_hollows: false,
                    jitter: None,
                    repose: repose.as_deref(),
                };
                fluvial_with(
                    &src,
                    &params,
                    age,
                    steps,
                    hardness.as_ref(),
                    &extra,
                    || ctx.cancel.check(),
                )?
            }
        };
        Ok(vec![
            height(Field {
                data: r.height,
                ..src
            }),
            map(ctx, &r.area, DRAINAGE),
            map(
                ctx,
                &r.wear,
                MapScale::Linear {
                    full: SURFACE_WEAR_FULL_M,
                },
            ),
            map(
                ctx,
                &r.deposit,
                MapScale::Linear {
                    full: SURFACE_DEPOSIT_FULL_M,
                },
            ),
        ])
    }
);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::simulate::flow::fill_sinks;
    use crate::simulate::fluvial::tests::fine_orientation;
    use tir_core::{CancelToken, ParamValue};

    fn cook(
        imp: &dyn NodeImpl,
        n: u32,
        extent: Extent,
        inputs: &[Option<Value>],
        set: &[(&str, f32)],
    ) -> Vec<Value> {
        let mut p = imp.schema().default_params();
        for (k, v) in set {
            p.insert((*k).into(), ParamValue::Float(*v));
        }
        let cancel = CancelToken::new();
        let ctx = CookCtx {
            w: n,
            h: n,
            extent,
            cancel: &cancel,
            backend: None,
            project_dir: None,
        };
        imp.cook(&ctx, inputs, &p).unwrap()
    }

    /// A low rough plain over a round block that rises 1 mm a year, falling to nothing towards
    /// the map edge: the classic landscape-evolution experiment, made round so the shape of
    /// the block has no preferred direction (a square block's main valleys run square to its
    /// sides, along the grid, whatever the solver does).
    fn block(n: u32, size: f32) -> (Field, Field) {
        let e = Extent::square(size);
        let f = crate::noise::Fractal {
            octaves: 5,
            lacunarity: 2.0,
            gain: 0.5,
            seed: 4,
        };
        let ground = crate::util::from_world(
            &CookCtx {
                w: n,
                h: n,
                extent: e,
                cancel: &CancelToken::new(),
                backend: None,
                project_dir: None,
            },
            |x, y| 20.0 + 8.0 * f.fbm(x / 400.0, y / 400.0),
        );
        let uplift = Field::from_fn(n, n, e, |x, y| {
            let p = e.world_at(x, y, n, n);
            let r = (p[0] - 0.5 * size).hypot(p[1] - 0.5 * size) / size;
            1000.0 * (1.0 - smoothstep(0.36, 0.48, r))
        });
        (ground, uplift)
    }

    fn params(years: f32) -> LandscapeParams {
        LandscapeParams {
            cell_m: 40.0,
            years,
            strength: 0.5,
            concavity: 0.45,
            diffusion: 0.01,
            talus_deg: 38.0,
            keep_detail: 0.3,
            seed: 1,
            edge: EdgeMode::Outlets,
        }
    }

    #[test]
    fn b_spline_regrid_keeps_a_plane_and_a_constant() {
        let e = Extent::square(1000.0);
        let plane = Field::from_fn(25, 25, e, |x, y| 3.0 * x as f32 - 2.0 * y as f32 + 7.0);
        let up = regrid(&plane, 100, 100);
        // Away from the clamped edge a plane comes back exactly (the B-spline reproduces
        // linear functions), and nothing overshoots the samples.
        let at = |f: &Field, wx: f32, wy: f32| {
            let px = wx / 1000.0 * f.w as f32;
            let py = wy / 1000.0 * f.h as f32;
            sample_bspline(f, px, py)
        };
        for (wx, wy) in [(300.0, 410.0), (512.0, 733.0), (620.0, 280.0)] {
            let want = 3.0 * (wx / 40.0 - 0.5) - 2.0 * (wy / 40.0 - 0.5) + 7.0;
            assert!((at(&up, wx, wy) - want).abs() < 0.05, "{wx},{wy}");
        }
        let (lo, hi) = plane.min_max();
        assert!(up.data.iter().all(|&v| v >= lo - 1e-3 && v <= hi + 1e-3));
        let flat = regrid(&Field::from_fn(30, 30, e, |_, _| 5.0), 7, 7);
        assert!(flat.data.iter().all(|&v| (v - 5.0).abs() < 1e-4));
    }

    #[test]
    fn coarse_grid_follows_the_extent_not_the_output() {
        assert_eq!(coarse_dims(Extent::square(10_000.0), 40.0), (250, 250));
        assert_eq!(coarse_dims(Extent::square(10_000.0), 10.0), (333, 333));
        assert_eq!(coarse_dims(Extent::square(100_000.0), 40.0), (1024, 1024));
    }

    #[test]
    fn a_height_guide_rises_as_it_did_through_a_mask_pin() {
        // The guide was a Mask pin, and a Height wired in arrived scaled to 0–1 over its range.
        // As a Height pin, "Stretch guide" scales it the same way: the same uplift to the bit.
        let e = Extent::square(2000.0);
        let f = crate::noise::Fractal {
            octaves: 4,
            lacunarity: 2.0,
            gain: 0.5,
            seed: 2,
        };
        let guide = Field::from_fn(48, 48, e, |x, y| {
            900.0 + 700.0 * f.fbm(x as f32 / 9.0, y as f32 / 9.0)
        });
        let new = cook(
            &Uplift,
            48,
            e,
            &[Some(Value::Height(guide.clone().into())), None, None],
            &[("rate", 1300.0)],
        );
        let old = cook(
            &Uplift,
            48,
            e,
            &[Some(Value::Mask(guide.normalised().into())), None, None],
            &[("rate", 1300.0)],
        );
        let bits = |v: &Value| -> Vec<u32> {
            v.field()
                .unwrap()
                .data
                .iter()
                .map(|x| x.to_bits())
                .collect()
        };
        assert_eq!(bits(&new[0]), bits(&old[0]));
        assert!(Uplift.schema().inputs[0].accepts(DataKind::Height));
        assert!(Uplift.schema().inputs[0].accepts(DataKind::Mask));
    }

    #[test]
    fn uplift_scales_the_guide_and_passes_hardness_on() {
        let e = Extent::square(2000.0);
        let guide = Field::from_fn(32, 32, e, |x, _| 100.0 + 10.0 * x as f32);
        let out = cook(
            &Uplift,
            32,
            e,
            &[Some(Value::Height(guide.into())), None, None],
            &[("rate", 800.0), ("hardness", 0.6)],
        );
        let u = out[0].field().unwrap();
        assert_eq!(u.get(0, 5), 0.0);
        assert!((u.get(31, 5) - 800.0).abs() < 1e-3);
        assert!(out[1].field().unwrap().data.iter().all(|&v| v == 0.6));
    }

    /// Cells where at least two channel cells drain in (confluences) on the breached routing
    /// of `f`, channels gathering `cells` cells or more.
    fn confluences(f: &Field, cells: f32) -> usize {
        let acc = crate::simulate::flow::flow_accumulation(f, false, 1);
        let route = crate::simulate::flow::breached_surface(f, 1);
        let (w, h) = (f.w as usize, f.h as usize);
        let mut inflow = vec![0u8; w * h];
        for y in 1..h - 1 {
            for x in 1..w - 1 {
                let i = y * w + x;
                if acc.data[i] < cells {
                    continue;
                }
                let mut best = (i, 0.0f32);
                for dy in -1i64..=1 {
                    for dx in -1i64..=1 {
                        let j = (y as i64 + dy) as usize * w + (x as i64 + dx) as usize;
                        let d = if dx != 0 && dy != 0 { 2f32.sqrt() } else { 1.0 };
                        let s = (route.data[i] - route.data[j]) / d;
                        if s > best.1 {
                            best = (j, s);
                        }
                    }
                }
                if best.0 != i {
                    inflow[best.0] += 1;
                }
            }
        }
        inflow.iter().filter(|&&c| c >= 2).count()
    }

    #[test]
    fn an_uplifted_block_grows_a_branching_network_not_locked_to_the_grid() {
        // 4 km at 8 m: the coarse grid is 100² cells of 40 m.
        let (n, size) = (512u32, 4096.0f32);
        let (ground, uplift) = block(n, size);
        let r =
            landscape_erosion(&ground, Some(&uplift), None, &params(500_000.0), || Ok(())).unwrap();
        // Relief grew, and valleys branch: many confluences on the coarse grid.
        let (lo, hi) = r.coarse.min_max();
        assert!(hi - lo > 150.0, "relief {:.0} m", hi - lo);
        let joins = confluences(&r.coarse, 20.0);
        assert!(joins >= 20, "{joins} confluences");
        // The output at 8 m: the fine relief (below 40 m) runs every way.
        let cell = size / n as f32;
        let [lock, _, rms] =
            fine_orientation(&r.height, n as usize, n as usize, 16, 40.0 / cell, 0.0);
        // Without the input's own detail, what is left is the solve's own fine relief.
        let mut p = params(500_000.0);
        p.keep_detail = 0.0;
        let bare = landscape_erosion(&ground, Some(&uplift), None, &p, || Ok(())).unwrap();
        let [lock0, _, rms0] =
            fine_orientation(&bare.height, n as usize, n as usize, 16, 40.0 / cell, 0.0);
        let [lockg, _, rmsg] =
            fine_orientation(&ground.data, n as usize, n as usize, 16, 40.0 / cell, 0.0);
        eprintln!(
            "block: relief {:.0} m, {joins} confluences, axis-lock {lock:.3} (fine relief {rms:.2} m), \
             without detail {lock0:.3} ({rms0:.2} m), input {lockg:.3} ({rmsg:.2} m)",
            hi - lo
        );
        assert!(lock <= 1.15, "axis-lock {lock:.3}");
        assert!(lock0 <= 1.15, "axis-lock without detail {lock0:.3}");
    }

    #[test]
    fn valleys_on_a_plane_a_little_off_the_grid_do_not_run_along_it() {
        // A smooth plane falling 6 % towards 4° from the x axis, rising evenly. On the square
        // grid the receivers drew the diagonal one step in fourteen and incision kept whichever
        // course formed: the valleys ran dead straight along the x axis for most of the map.
        let (n, size) = (256u32, 4096.0f32);
        let e = Extent::square(size);
        let a = 4f32.to_radians();
        let ground = Field::from_fn(n, n, e, |x, y| {
            let p = e.world_at(x, y, n, n);
            400.0 - 0.06 * (p[0] * a.cos() + p[1] * a.sin())
        });
        let uplift = Field::from_fn(n, n, e, |_, _| 500.0);
        let mut p = params(300_000.0);
        p.edge = EdgeMode::Lowered;
        let r = landscape_erosion(&ground, Some(&uplift), None, &p, || Ok(())).unwrap();
        // Valley centre lines on the output: the cells of a large drainage area that hold more
        // than the cells either side of them across the fall line.
        let (w, cell) = (n as usize, (size / 102.0).powi(2));
        let at = |x: usize, y: usize| r.area[y * w + x];
        let centre = |x: usize, y: usize| {
            at(x, y) >= 30.0 * cell && at(x, y) > at(x, y - 1) && at(x, y) >= at(x, y + 1)
        };
        // The longest stretch of a centre line along one row, away from the map edge.
        let (mut longest, mut lines) = (0usize, 0usize);
        for y in 8..w - 8 {
            let mut run = 0usize;
            for x in 8..w - 8 {
                run = if centre(x, y) { run + 1 } else { 0 };
                longest = longest.max(run);
                lines += (run == 1) as usize;
            }
        }
        eprintln!("plane: {lines} centre-line pieces, longest along a row {longest} of {w} cells");
        assert!(lines > 50, "{lines} centre-line pieces");
        // A straight valley at 4° keeps to a row for 14 cells of the coarse grid, 36 of the
        // output's. Measured: 199 with the points on the cell centres, 51 warped and jittered.
        assert!(
            longest <= 80,
            "a valley runs {longest} cells straight along the grid"
        );
    }

    #[test]
    fn the_result_drains_and_no_water_runs_uphill() {
        let (n, size) = (256u32, 4096.0f32);
        let (ground, uplift) = block(n, size);
        let r =
            landscape_erosion(&ground, Some(&uplift), None, &params(500_000.0), || Ok(())).unwrap();
        // The coarse land has no closed hollows to speak of: water leaves every cell downhill.
        let filled = fill_sinks(&r.coarse, 0.0);
        let deepest = filled
            .data
            .iter()
            .zip(&r.coarse.data)
            .map(|(a, b)| a - b)
            .fold(0.0f32, f32::max);
        assert!(deepest < 2.0, "coarse hollow {deepest:.2} m deep");
        // Nor has the output: hollows deeper than half a metre cover almost nothing.
        let out = Field {
            data: r.height.clone(),
            ..ground.clone()
        };
        let filled = fill_sinks(&out, 0.0);
        let wet = filled
            .data
            .iter()
            .zip(&out.data)
            .filter(|(a, b)| *a - *b > 0.5)
            .count();
        let share = wet as f32 / out.data.len() as f32;
        eprintln!("coarse deepest hollow {deepest:.2} m, output cells in hollows {share:.4}");
        assert!(
            share < 0.01,
            "{:.2}% of the output in hollows",
            100.0 * share
        );
    }

    #[test]
    fn long_runs_come_to_steady_state() {
        // Each run is the start of the next (fixed years per step), so the change between
        // them is what the last stretch of time did. At steady state erosion balances uplift.
        let (n, size) = (128u32, 4096.0f32);
        let (ground, uplift) = block(n, size);
        let run = |years| {
            let mut p = params(years);
            p.strength = 1.0;
            landscape_erosion(&ground, Some(&uplift), None, &p, || Ok(())).unwrap()
        };
        let (a, b) = (run(1_500_000.0), run(1_700_000.0));
        let inner = |f: &Field| {
            let (w, h) = (f.w as usize, f.h as usize);
            (h / 5..4 * h / 5).flat_map(move |y| (w / 5..4 * w / 5).map(move |x| y * w + x))
        };
        let (mut change, mut cells) = (0.0f64, 0.0f64);
        for i in inner(&a.coarse) {
            change += (b.coarse.data[i] - a.coarse.data[i]).abs() as f64;
            cells += 1.0;
        }
        let change = change / cells;
        let rise = 1000.0 * PER_MYR as f64 * 200_000.0;
        eprintln!("mean change {change:.2} m against {rise:.0} m of uplift");
        assert!(
            change < 0.15 * rise,
            "{change:.1} m of change, {rise:.0} m uplift"
        );
    }

    #[test]
    fn the_coarse_land_does_not_depend_on_the_output_resolution() {
        let size = 4096.0f32;
        let (g1, u1) = block(256, size);
        let (g2, u2) = block(512, size);
        let p = params(300_000.0);
        let a = landscape_erosion(&g1, Some(&u1), None, &p, || Ok(())).unwrap();
        let b = landscape_erosion(&g2, Some(&u2), None, &p, || Ok(())).unwrap();
        // Compared at the coarse scale: both outputs blurred over a coarse cell.
        let blur = |data: Vec<f32>, n: u32| {
            gaussian_blur(
                &Field {
                    w: n,
                    h: n,
                    extent: Extent::square(size),
                    data,
                },
                40.0 / (size / n as f32),
            )
        };
        let (fa, fb) = (blur(a.height, 256), blur(b.height, 512));
        let (lo, hi) = fb.min_max();
        let mut err = 0.0f32;
        let k = 64;
        for y in 0..k {
            for x in 0..k {
                let wp = Extent::square(size).world_at(x, y, k, k);
                err += (fa.sample_world(wp[0], wp[1]) - fb.sample_world(wp[0], wp[1])).abs();
            }
        }
        let mean = err / (k * k) as f32 / (hi - lo);
        eprintln!(
            "mean difference {:.2}% of {:.0} m relief",
            100.0 * mean,
            hi - lo
        );
        assert!(
            mean < 0.03,
            "mean difference {:.2}% of relief",
            100.0 * mean
        );
    }

    #[test]
    fn landscape_erosion_cooks_byte_for_byte_again() {
        let (n, size) = (96u32, 3000.0f32);
        let (ground, uplift) = block(n, size);
        let inputs = [
            Some(Value::Height(ground.into())),
            Some(Value::Height(uplift.into())),
            None,
        ];
        let e = Extent::square(size);
        let a = cook(&LandscapeErosion, n, e, &inputs, &[("age", 200_000.0)]);
        let b = cook(&LandscapeErosion, n, e, &inputs, &[("age", 200_000.0)]);
        for (x, y) in a.iter().zip(&b) {
            let (x, y) = (x.field().unwrap(), y.field().unwrap());
            assert!(
                x.data
                    .iter()
                    .zip(&y.data)
                    .all(|(p, q)| p.to_bits() == q.to_bits())
            );
        }
        // No time: the input comes back (all of its detail kept).
        let same = cook(
            &LandscapeErosion,
            n,
            e,
            &inputs,
            &[("age", 0.0), ("detail", 1.0)],
        );
        let src = inputs[0].as_ref().unwrap().field().unwrap();
        let out = same[0].field().unwrap();
        let worst = src
            .data
            .iter()
            .zip(&out.data)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        assert!(worst < 1e-3, "{worst} m");
    }

    #[test]
    fn surface_erosion_is_erosion_with_rill_spacing_and_a_channel_area() {
        let e = Extent::square(2400.0);
        let f = crate::noise::Fractal {
            octaves: 5,
            lacunarity: 2.0,
            gain: 0.5,
            seed: 9,
        };
        let src = Field::from_fn(96, 96, e, |x, y| {
            200.0 * f.fbm(x as f32 / 30.0, y as f32 / 30.0) + 3.0 * y as f32
        });
        let inputs = [Some(Value::Height(src.clone().into())), None];
        let out = cook(&SurfaceErosion, 96, e, &inputs, &[]);
        // The default is the Erosion solver with diffusion from the rill spacing, on rock whose
        // erodibility varies a little from place to place.
        let k = 0.5 * 4e-5;
        let cancel = CancelToken::new();
        let ctx = CookCtx {
            w: 96,
            h: 96,
            extent: e,
            cancel: &cancel,
            backend: None,
            project_dir: None,
        };
        let (k_top, rock) = rill_rock(&ctx, k, None, 40.0, ROUTING_DEFAULT_SEED);
        let (lo, hi) = rock.min_max();
        assert!(
            lo >= -1e-6 && hi > lo && hi <= 1.0 - 0.8 / 1.2 + 1e-6,
            "{lo}..{hi}"
        );
        let p = FluvialParams {
            k: k_top,
            m: 0.5,
            diffusion: rill_diffusion(k, 40.0),
            talus_deg: 38.0,
            deposition: 0.4,
            uplift: 0.0,
            seed: ROUTING_DEFAULT_SEED,
        };
        let r = crate::simulate::fluvial::fluvial(&src, &p, 30_000.0, 70, Some(&rock), || Ok(()))
            .unwrap();
        assert_eq!(out[0].field().unwrap().data, r.height);
        // A larger channel area spreads the hillslope water further: other land.
        let wide = cook(&SurfaceErosion, 96, e, &inputs, &[("channel_area", 2.0e5)]);
        assert_ne!(wide[0].field().unwrap().data, r.height);
        assert!(wide[0].field().unwrap().data.iter().all(|v| v.is_finite()));
    }

    /// Concentric ripples round a centre: the ring-averaged height's rms difference from its
    /// own smooth trend (a Gaussian over `trend_m` metres), for rings `r0`..`r1` metres out.
    /// Ribs and gullies that run across the rings average out; bands that follow them do not.
    fn ring_ripple(f: &Field, r0: f32, r1: f32, trend_m: f32) -> f32 {
        let c = 0.5 * f.extent.size_m[0];
        let cell = f.cell_m();
        const N: usize = 360;
        let step = 10.0;
        let rings: Vec<f32> = (0..((r1 - r0) / step) as usize)
            .map(|k| {
                let r = r0 + k as f32 * step;
                (0..N)
                    .map(|i| {
                        let a = i as f32 / N as f32 * std::f32::consts::TAU;
                        let (x, y) = (c + r * a.cos(), c + r * a.sin());
                        sample_bspline(f, x / cell - 0.5, y / cell - 0.5)
                    })
                    .sum::<f32>()
                    / N as f32
            })
            .collect();
        let sigma = trend_m / step;
        let trend: Vec<f32> = (0..rings.len())
            .map(|i| {
                let (mut s, mut w) = (0.0, 0.0);
                for (j, v) in rings.iter().enumerate() {
                    let d = (i as f32 - j as f32) / sigma;
                    let g = (-0.5 * d * d).exp();
                    s += g * v;
                    w += g;
                }
                s / w
            })
            .collect();
        // Skip the ends, where the trend has only one side to average.
        let m = (2.0 * sigma) as usize;
        let body = &rings[m..rings.len() - m];
        let sq: f32 = body
            .iter()
            .zip(&trend[m..])
            .map(|(a, b)| (a - b) * (a - b))
            .sum();
        (sq / body.len() as f32).sqrt()
    }

    #[test]
    fn a_plateaus_scree_apron_shows_no_rock_layers_so_it_has_no_ripples() {
        // A round mesa 1000 m across on a plain: the Table Mountain scene's profile (cliff 60 %
        // of a 1000 m rise, 30° scree apron), layered with 50 m strata and eroded for 300 000
        // years. Horizontal layers outcrop as bands that follow the contours: on bare cliffs
        // that is right, but on a scree apron they cut ledges in a loose slope, ripples round
        // the foot of the cliff. With the plateau's hardness wired in as the strata's
        // exposure the layers show on the caprock and cliff only.
        let n = 300u32;
        let size = 5000.0;
        let e = Extent::square(size);
        let mask = Field::from_fn(n, n, e, |x, y| {
            let p = e.world_at(x, y, n, n);
            let r = (p[0] - 0.5 * size).hypot(p[1] - 0.5 * size);
            1.0 - smoothstep(1000.0, 1100.0, r)
        });
        let plateau = cook(
            &crate::geology::Plateau,
            n,
            e,
            &[Some(Value::Mask(mask.into()))],
            &[
                ("top", 1250.0),
                ("floor", 250.0),
                ("cliff", 0.6),
                ("apron", 30.0),
            ],
        );
        let ground = plateau[0].field().unwrap().clone();
        let eroded_with = |exposure: Option<Value>, contrast: f32| {
            let strata = cook(
                &crate::geology::Strata,
                n,
                e,
                &[Some(Value::Height(ground.clone())), exposure],
                &[
                    ("thickness", 50.0),
                    ("variation", 0.4),
                    ("contrast", contrast),
                    ("roughness", 0.2),
                    ("seed", 7.0),
                ],
            );
            let p = LandscapeParams {
                cell_m: 30.0,
                years: 300_000.0,
                strength: 0.5,
                concavity: 0.45,
                diffusion: 0.1 * 0.05,
                talus_deg: 40.0,
                keep_detail: 0.9,
                seed: ROUTING_DEFAULT_SEED,
                edge: EdgeMode::Outlets,
            };
            let r = landscape_erosion(
                &ground,
                None,
                strata[0].field().map(|h| &**h),
                &p,
                || Ok(()),
            )
            .unwrap();
            Field {
                data: r.height,
                ..(*ground).clone()
            }
        };
        let plain = ring_ripple(&eroded_with(None, 0.0), 1250.0, 2100.0, 150.0);
        let bare = ring_ripple(&eroded_with(None, 0.8), 1250.0, 2100.0, 150.0);
        let covered = ring_ripple(
            &eroded_with(Some(Value::Mask(plateau[1].field().unwrap().clone())), 0.8),
            1250.0,
            2100.0,
            150.0,
        );
        eprintln!(
            "ripples: no layers {plain:.3} m, layers everywhere {bare:.3} m, exposure from the plateau {covered:.3} m"
        );
        // Layers everywhere add ripples (about 9 m rms) to what the apron's own profile has;
        // with the plateau's exposure they add under a metre.
        assert!(bare > plain + 3.0, "layers add {} m", bare - plain);
        assert!(covered < plain + 1.0, "layers add {} m", covered - plain);
    }
}

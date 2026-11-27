//! Shape nodes: simple generators that are functions of world space.

use crate::util::*;
use tir_core::{
    CookCtx, CookError, DataKind, Field, NodeImpl, NodeSchema, ParamSchema, Params, PinSchema,
    Registry, Unit, Value,
};

pub fn register(r: &mut Registry) {
    r.register(Plane);
    r.register(Mountain);
    r.register(RidgeLine);
    r.register(Crater);
    r.register(Dome);
    r.register(SlopeRamp);
    r.register(IslandFalloff);
    r.register(crate::image_in::ImageIn);
}

fn world_centre(ctx: &CookCtx) -> (f32, f32) {
    let e = ctx.extent;
    (
        e.origin_m[0] + e.size_m[0] * 0.5,
        e.origin_m[1] + e.size_m[1] * 0.5,
    )
}

fn half_size(ctx: &CookCtx) -> f32 {
    ctx.extent.size_m[0].min(ctx.extent.size_m[1]) * 0.5
}

macro_rules! node {
    ($t:ident, $schema:expr, |$ctx:ident, $inputs:ident, $p:ident| $body:expr) => {
        pub struct $t;
        impl NodeImpl for $t {
            fn schema(&self) -> &NodeSchema {
                static S: std::sync::OnceLock<NodeSchema> = std::sync::OnceLock::new();
                S.get_or_init(|| $schema)
            }
            #[allow(unused_variables)]
            fn cook(
                &self,
                $ctx: &CookCtx,
                $inputs: &[Option<Value>],
                $p: &Params,
            ) -> Result<Vec<Value>, CookError> {
                $body
            }
        }
    };
}
pub(crate) use node;

node!(
    Plane,
    NodeSchema::new(
        "plane",
        "Plane",
        "Generate",
        "A flat surface at a chosen height."
    )
    .beginner()
    .synonyms(&["flat", "ground", "base", "constant"])
    .output(PinSchema::new("height", DataKind::Height))
    .param(
        ParamSchema::float(
            "height",
            "Height",
            "Elevation of the plane.",
            Unit::Metres,
            -1000.0,
            9000.0,
            0.0
        )
        .key()
    ),
    |ctx, inputs, p| {
        let h = p_f32(p, "height");
        Ok(vec![height(Field::from_fn(
            ctx.w,
            ctx.h,
            ctx.extent,
            |_, _| h,
        ))])
    }
);

node!(
    Mountain,
    NodeSchema::new(
        "mountain",
        "Mountain",
        "Generate",
        "A single peak you can place and size."
    )
    .beginner()
    .synonyms(&["cone", "peak", "hill", "bump", "massif"])
    .input(PinSchema::optional("direction", DataKind::Direction))
    .output(PinSchema::new("height", DataKind::Height))
    .param(ParamSchema::float(
        "height",
        "Height",
        "Peak height above the base.",
        Unit::Metres,
        0.0,
        9000.0,
        1500.0
    ).key())
    .param(ParamSchema::float(
        "radius",
        "Radius",
        "Distance from the summit to where the slope reaches the base.",
        Unit::Metres,
        10.0,
        50000.0,
        1500.0
    ).key())
    .param(ParamSchema::float(
        "x",
        "Centre X",
        "Summit position across the terrain, 0–100 %.",
        Unit::Percent,
        0.0,
        100.0,
        50.0
    ))
    .param(ParamSchema::float(
        "y",
        "Centre Y",
        "Summit position up the terrain, 0–100 %.",
        Unit::Percent,
        0.0,
        100.0,
        50.0
    ))
    .param(ParamSchema::float(
        "sharpness",
        "Sharpness",
        "0 = rounded dome, 1 = pointed cone.",
        Unit::Ratio,
        0.0,
        1.0,
        0.5
    ).key())
    .param(ParamSchema::float(
        "stretch",
        "Stretch",
        "How many times longer than wide the peak grows along a wired Direction (from a Path), so it becomes a ridge that follows it. With nothing wired it does nothing.",
        Unit::None,
        1.0,
        16.0,
        3.0
    )),
    |ctx, inputs, p| {
        let (hgt, r, sharp) = (
            p_f32(p, "height"),
            p_f32(p, "radius"),
            p_f32(p, "sharpness"),
        );
        let e = ctx.extent;
        let cx = e.origin_m[0] + e.size_m[0] * p_f32(p, "x") / 100.0;
        let cy = e.origin_m[1] + e.size_m[1] * p_f32(p, "y") / 100.0;
        let shape = |d: f32| {
            let cone = (1.0 - d).max(0.0);
            let dome = (1.0 - d * d).max(0.0);
            hgt * (cone * sharp + dome * (1.0 - sharp))
        };
        let Some(dir) = crate::direction::opt_direction(inputs, 0) else {
            return Ok(vec![height(from_world(ctx, |x, y| {
                shape(((x - cx).powi(2) + (y - cy).powi(2)).sqrt() / r)
            }))]);
        };
        // Along a Direction the distance to the summit counts `stretch` times less, so the
        // peak draws out into a ridge along the local axis (blended with the round peak by the
        // Direction's strength; the sign of the axis does not matter).
        let inv = 1.0 / p_f32(p, "stretch").max(1.0);
        Ok(vec![height(crate::direction::from_world_dir(
            ctx,
            dir,
            |x, y, d| {
                let (dx, dy) = (x - cx, y - cy);
                let round = (dx * dx + dy * dy).sqrt() / r;
                let s = d[2].clamp(0.0, 1.0);
                if s <= 0.0 {
                    return shape(round);
                }
                let along = (dx * d[0] + dy * d[1]) * inv;
                let across = -dx * d[1] + dy * d[0];
                let long = (along * along + across * across).sqrt() / r;
                shape(round + (long - round) * s)
            },
        ))])
    }
);

node!(
    RidgeLine,
    NodeSchema::new(
        "ridge_line",
        "Ridge Line",
        "Generate",
        "A straight mountain ridge across the terrain."
    )
    .synonyms(&["range", "spine", "line", "wall"])
    .output(PinSchema::new("height", DataKind::Height))
    .param(
        ParamSchema::float(
            "height",
            "Height",
            "Crest height.",
            Unit::Metres,
            0.0,
            9000.0,
            1200.0
        )
        .key()
    )
    .param(
        ParamSchema::float(
            "width",
            "Width",
            "Distance from the crest to the foot of the ridge.",
            Unit::Metres,
            10.0,
            50000.0,
            1200.0
        )
        .key()
    )
    .param(
        ParamSchema::float(
            "angle",
            "Angle",
            "Direction of the ridge.",
            Unit::Degrees,
            0.0,
            180.0,
            30.0
        )
        .key()
    )
    .param(ParamSchema::float(
        "offset",
        "Offset",
        "Shift the ridge sideways, as a share of the terrain.",
        Unit::Percent,
        -50.0,
        50.0,
        0.0
    )),
    |ctx, inputs, p| {
        let (hgt, w, off) = (
            p_f32(p, "height"),
            p_f32(p, "width"),
            p_f32(p, "offset") / 100.0,
        );
        let a = p_f32(p, "angle").to_radians();
        let (nx, ny) = (-a.sin(), a.cos());
        let (cx, cy) = world_centre(ctx);
        let shift = off * ctx.extent.size_m[0];
        Ok(vec![height(from_world(ctx, |x, y| {
            let d = ((x - cx) * nx + (y - cy) * ny - shift).abs() / w;
            hgt * (1.0 - d * d).max(0.0)
        }))])
    }
);

node!(
    Crater,
    NodeSchema::new(
        "crater",
        "Crater",
        "Generate",
        "A bowl with a raised rim, like an impact crater. Give it a Rim cliff for a fresh simple crater: a sheer rock band under the rim, a scree slope and a flat floor, with an ejecta blanket outside. Wire land into Ground to sink a volcano's caldera into it: a level floor, a sheer scarp that curves out into a scree apron (Wall flare), collapse benches and a long outline."
    )
    .synonyms(&[
        "bowl", "impact", "caldera", "hole", "meteor", "ejecta", "rim", "pit", "collapse",
        "summit crater",
    ])
    .input(PinSchema::optional("ground", DataKind::Height))
    .output(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("hardness", DataKind::Mask))
    // Broken rock: the ejecta blanket outside, the scree and floor inside (none without an
    // Ejecta blanket).
    .output(PinSchema::new("ejecta", DataKind::Mask))
    // The height each point's rock lay at before the impact: the beds bent up into the rim.
    // Wire it into Strata to colour the upturned beds.
    .output(PinSchema::new("bedrock", DataKind::Height))
    // The level floor inside, where silt and playa clay settle.
    .output(PinSchema::new("floor", DataKind::Mask))
    .param(
        ParamSchema::float(
            "depth",
            "Depth",
            "How far the floor sits below the surroundings.",
            Unit::Metres,
            0.0,
            5000.0,
            300.0
        )
        .key()
    )
    .param(
        ParamSchema::float(
            "rim",
            "Rim height",
            "Height of the raised rim.",
            Unit::Metres,
            0.0,
            5000.0,
            120.0
        )
        .key()
    )
    .param(
        ParamSchema::float(
            "radius",
            "Radius",
            "Distance from the centre to the rim crest.",
            Unit::Metres,
            10.0,
            50000.0,
            1000.0
        )
        .key()
    )
    .param(ParamSchema::float(
        "x",
        "Centre X",
        "Centre position across the terrain.",
        Unit::Percent,
        0.0,
        100.0,
        50.0
    ))
    .param(ParamSchema::float(
        "y",
        "Centre Y",
        "Centre position up the terrain.",
        Unit::Percent,
        0.0,
        100.0,
        50.0
    ))
    .param(ParamSchema::float(
        "variation",
        "Variation",
        "How far this crater strays from the settings, up to about ±20% at 0.2: its depth, rim, size, floor shape and a rim that is not a perfect circle (with a Wall flare, scalloped where blocks slumped in). 0 = exactly as set.",
        Unit::Ratio,
        0.0,
        1.0,
        0.2
    ))
    .param(ParamSchema::float(
        "complexity",
        "Complexity",
        "Large impact craters have a flat floor, a central peak and slumped terraces on their walls. 0 = a simple bowl.",
        Unit::Ratio,
        0.0,
        1.0,
        0.0
    ))
    .param(ParamSchema::seed_with("seed", "How this crater strays from the settings.", 1))
    .param(ParamSchema::float(
        "wall",
        "Rim cliff",
        "Height of the sheer rock band just under the rim crest; below it a scree slope runs down to a flat floor. 0 = a smooth bowl.",
        Unit::Metres,
        0.0,
        2000.0,
        0.0
    ))
    .param(ParamSchema::float(
        "talus",
        "Scree angle",
        "Slope of the scree below the rim cliff (with a Rim cliff). It steepens if the crater is too small for it to reach the floor.",
        Unit::Degrees,
        20.0,
        45.0,
        33.0
    ))
    .param(ParamSchema::float(
        "ejecta",
        "Ejecta blanket",
        "Thickness at the rim of the hummocky blanket of rock thrown out by the impact; it thins away to about two and a half radii. 0 = none.",
        Unit::Metres,
        0.0,
        1000.0,
        0.0
    ))
    .param(ParamSchema::float(
        "flare",
        "Wall flare",
        "With a Rim cliff: how far out from the cliff foot the scree apron runs before it lies flat on the floor. The wall then curves, sheer at the top and easing out onto the floor, like a volcano's caldera. 0 = a straight scree slope.",
        Unit::Metres,
        0.0,
        5000.0,
        0.0
    ))
    .param(ParamSchema::float(
        "bench",
        "Bench width",
        "With a Rim cliff: width of a ledge part way down the wall where an outer ring of the floor slumped less, as in a caldera's nested collapses. It is wide on some sides and gone on others. 0 = none.",
        Unit::Metres,
        0.0,
        5000.0,
        0.0
    ))
    .param(ParamSchema::float(
        "elongation",
        "Elongation",
        "How many times longer than wide the crater is, along Long axis. 1 = round.",
        Unit::None,
        1.0,
        4.0,
        1.0
    ))
    .param(ParamSchema::float(
        "axis",
        "Long axis",
        "Direction of the crater's long axis (with an Elongation over 1), as Ridge Line's Angle.",
        Unit::Degrees,
        0.0,
        180.0,
        0.0
    ))
    .param(ParamSchema::float(
        "squareness",
        "Squareness",
        "How far the outline is squared off with rounded corners, as where joints in the rock guided the blast. 0 = round.",
        Unit::Ratio,
        0.0,
        1.0,
        0.0
    ))
    .param(ParamSchema::float(
        "joint_angle",
        "Joint direction",
        "Direction of one side of the squared outline (with a Squareness over 0).",
        Unit::Degrees,
        0.0,
        90.0,
        0.0
    ))
    .param(ParamSchema::float(
        "flank",
        "Rim flank",
        "Width of the rim's outer slope. Over 0 the rim rises to a sharp crest, steepest just outside it, as the rock bent up by a fresh impact does. 0 = a rounded rim that fades out over about 0.6 radii.",
        Unit::Metres,
        0.0,
        5000.0,
        0.0
    ))
    .param(ParamSchema::float(
        "ledges",
        "Wall ledges",
        "With a Rim cliff: height of rock between one ledge and the next down the upper wall, where harder beds stand out. The ledges wander and break off round the crater. 0 = none.",
        Unit::Metres,
        0.0,
        500.0,
        0.0
    ))
    .param(ParamSchema::float(
        "gullies",
        "Wall gullies",
        "With a Rim cliff: how deep the gullies cut into the scree below the cliff. They run straight down to the floor, notch the cliff and are unevenly spaced. 0 = none.",
        Unit::Metres,
        0.0,
        200.0,
        0.0
    ))
    .param(ParamSchema::float(
        "blocks",
        "Ejecta blocks",
        "Size of the biggest boulders thrown out onto the ground round the rim; they are thickest near the crest and thin out away from it. 0 = none.",
        Unit::Metres,
        0.0,
        200.0,
        0.0
    )),
    |ctx, inputs, p| {
        let e = ctx.extent;
        let cx = e.origin_m[0] + e.size_m[0] * p_f32(p, "x") / 100.0;
        let cy = e.origin_m[1] + e.size_m[1] * p_f32(p, "y") / 100.0;
        let seed = p_seed_or(p, "seed", 1);
        let ground = opt_field(inputs, 0).map(|g| fit(ctx, g));
        let c = CraterShape::new(
            p_f32(p, "depth"),
            p_f32(p, "rim"),
            p_f32(p, "radius"),
            [cx, cy],
            p_f32(p, "variation").clamp(0.0, 1.0),
            p_f32(p, "complexity").clamp(0.0, 1.0),
            seed,
        )
        .with_wall(
            p_f32(p, "wall").max(0.0),
            p_f32(p, "talus"),
            p_f32(p, "ejecta").max(0.0),
            ctx.cell_m(),
            seed,
        )
        .with_caldera(
            p_f32(p, "flare").max(0.0),
            p_f32(p, "bench").max(0.0),
            p_f32(p, "elongation"),
            p_f32(p, "axis"),
        )
        .with_joints(p_f32(p, "squareness"), p_f32(p, "joint_angle"))
        .with_fresh(
            p_f32(p, "flank").max(0.0),
            p_f32(p, "ledges").max(0.0),
            p_f32(p, "gullies").max(0.0),
            p_f32(p, "blocks").max(0.0),
        );
        let ks = from_world(ctx, |x, y| c.hardness(x, y));
        let es = from_world(ctx, |x, y| c.blanket(x, y));
        let (hs, floor) = match ground {
            None => (from_world(ctx, |x, y| c.at(x, y)), -c.depth),
            Some(g) => {
                let floor = c.floor_in(&g);
                let hs = Field::from_fn(ctx.w, ctx.h, e, |i, j| {
                    let q = e.world_at(i, j, ctx.w, ctx.h);
                    c.sunk_into(&g, g.get(i, j), q[0], q[1], floor)
                });
                (hs, floor)
            }
        };
        let bs = Field::from_fn(ctx.w, ctx.h, e, |i, j| {
            let q = e.world_at(i, j, ctx.w, ctx.h);
            hs.get(i, j) - c.uplift(q[0], q[1])
        });
        let fs = Field::from_fn(ctx.w, ctx.h, e, |i, j| {
            let q = e.world_at(i, j, ctx.w, ctx.h);
            c.on_floor(q[0], q[1], hs.get(i, j), floor)
        });
        Ok(vec![height(hs), mask(ks), mask(es), height(bs), mask(fs)])
    }
);

/// Rounded-square outline's corner exponent: |cos|ⁿ + |sin|ⁿ = 1 with this n.
const CRATER_SQUARE_N: f32 = 4.0;
/// Root-mean-square radius of that unit superellipse, so squaring keeps the crater's area.
const CRATER_SQUARE_MEAN: f32 = 1.0864;
/// The Ejecta mask over the scree and floor inside a crater: broken rock, part covered by silt
/// washed in from the plain.
const CRATER_FALLEN_SHARE: f32 = 0.5;

/// The steepest a Crater's rim cliff runs, degrees (as Plateau's cliffs).
const CRATER_FACE_DEG: f32 = 72.0;
/// Share of the scree slope's drop that eases out onto the floor.
const CRATER_TOE: f32 = 0.25;
/// Share of a caldera wall's drop above its collapse bench.
const CRATER_BENCH_SHARE: f32 = 0.4;

/// One crater's shape, its variation drawn from its centre's world position and the seed.
pub(crate) struct CraterShape {
    centre: [f32; 2],
    depth: f32,
    rim: f32,
    /// Distance from the centre to the rim crest (m), after variation.
    pub(crate) radius: f32,
    /// Floor exponent: higher is a flatter floor with steeper walls.
    power: f32,
    /// Where the rim starts to rise, as a share of the radius.
    lip: f32,
    /// Harmonics (k, amplitude of the radius, amplitude of the rim, phases) round the crater.
    waves: [(f32, f32, f32, f32, f32); 3],
    complexity: f32,
    peak: f32,
    /// The rim cliff and scree slope, when the crater has a Rim cliff.
    wall: Option<Wall>,
    /// Thickness of the ejecta blanket at the rim (m), and its hummocks.
    ejecta: f32,
    hummocks: crate::noise::Fractal,
    /// Widest collapse bench (m; 0 = none) and the phases of how it widens and narrows round
    /// the wall.
    bench: f32,
    bench_phase: [f32; 2],
    /// How many times longer than wide (1 = round), and the long axis as a unit vector.
    elong: f32,
    axis: [f32; 2],
    /// A caldera's slump scallops round the rim: (k, amplitude of the radius, phase); flat
    /// until it has a Wall flare.
    scallops: [(f32, f32, f32); 2],
    /// How far the outline is squared off (0 = round) and the direction of one side (radians).
    square: f32,
    joint: f32,
    /// The Variation the shape was made with.
    var: f32,
    /// A fresh crater's finer form, each off at 0 (m): the rim's outer flank, the height
    /// between wall ledges, the gullies' depth and the biggest ejecta block.
    flank: f32,
    ledges: f32,
    gullies: f32,
    blocks: f32,
    /// Hashes the ledges, gullies and blocks from the centre's world position and the seed.
    salt: u32,
    roughs: crate::noise::Fractal,
}

/// Wall gullies round a crater: about this many radii apart on average.
const CRATER_GULLY_SPACING: f32 = 0.1;
/// Share of a crater's ledge and gully sites left plain, so they come and go.
const CRATER_GULLY_GAPS: f32 = 0.2;
/// Share of the rim's height that is bedrock bent up (the rest is the overturned flap and
/// ejecta on top of it; Shoemaker 1963).
const CRATER_UPLIFT: f32 = 0.6;

/// A fresh simple crater's wall below the crest: a cliff `height` m tall over `width` m, then
/// scree falling at `tan` (eased level over its last [`CRATER_TOE`]) to the floor. With a
/// `flare` (m) the wall is a caldera's instead: the cliff is sheer (`face`, a tangent) at the
/// crest and eases to the scree's angle at its foot, and the scree apron curves out over
/// `flare` m until it lies level on the floor.
struct Wall {
    height: f32,
    width: f32,
    tan: f32,
    flare: f32,
    face: f32,
}

impl CraterShape {
    pub(crate) fn new(
        depth: f32,
        rim: f32,
        radius: f32,
        centre: [f32; 2],
        var: f32,
        complexity: f32,
        seed: u32,
    ) -> Self {
        use tir_core::hash::hash2;
        let (qx, qy) = (centre[0].round() as i32, centre[1].round() as i32);
        let r = |k: u32| 2.0 * hash2(qx, qy, seed.wrapping_mul(0x9e37_79b9) ^ k) - 1.0;
        let mut waves = [(0.0, 0.0, 0.0, 0.0, 0.0); 3];
        for (i, wv) in waves.iter_mut().enumerate() {
            let k = i as u32 * 4 + 10;
            *wv = (
                (i + 2) as f32,
                var * 0.12 * r(k) / (i + 1) as f32,
                var * 0.9 * r(k + 1) / (i + 1) as f32,
                std::f32::consts::PI * r(k + 2),
                std::f32::consts::PI * r(k + 3),
            );
        }
        CraterShape {
            centre,
            depth: depth * (1.0 + var * r(1)),
            rim: rim * (1.0 + var * r(2)),
            radius: radius.max(1.0) * (1.0 + 0.5 * var * r(3)),
            power: 4.0 * (1.0 + var * r(4)),
            lip: 0.6 + 0.5 * var * r(5),
            waves,
            complexity,
            peak: 0.45 * (1.0 + var * r(6)),
            wall: None,
            ejecta: 0.0,
            hummocks: crate::noise::Fractal {
                octaves: 3,
                lacunarity: 2.0,
                gain: 0.5,
                seed,
            },
            bench: 0.0,
            bench_phase: [std::f32::consts::PI * r(30), std::f32::consts::PI * r(31)],
            elong: 1.0,
            axis: [1.0, 0.0],
            scallops: [
                (6.0, 0.0, std::f32::consts::PI * r(32)),
                (9.0, 0.0, std::f32::consts::PI * r(33)),
            ],
            square: 0.0,
            joint: 0.0,
            var,
            flank: 0.0,
            ledges: 0.0,
            gullies: 0.0,
            blocks: 0.0,
            salt: (hash2(qx, qy, seed ^ 0x2c1b_3c6d) * 16_777_216.0) as u32 ^ seed,
            roughs: crate::noise::Fractal {
                octaves: 2,
                lacunarity: 2.0,
                gain: 0.5,
                seed: seed ^ 0x3d4e_5f60,
            },
        }
    }

    /// A fresh simple crater's finer form (each off at 0, m): a rim that rises to a sharp crest
    /// with an outer flank `flank` wide; with a rim cliff, ledges every `ledges` of the upper
    /// wall's height and gullies `gullies` deep down the scree; ejecta blocks up to `blocks`
    /// across round the rim.
    pub(crate) fn with_fresh(mut self, flank: f32, ledges: f32, gullies: f32, blocks: f32) -> Self {
        self.flank = flank;
        self.ledges = ledges;
        self.gullies = gullies;
        self.blocks = blocks;
        self
    }

    /// The rim's height `d` radii out (d ≥ 1) as a share of its crest's: with a flank, falling
    /// steepest just outside the crest and level by the flank's foot.
    fn outer(&self, d: f32, rr: f32) -> f32 {
        if self.flank > 0.0 {
            let t = ((d - 1.0) * rr / self.flank).clamp(0.0, 1.0);
            (1.0 - t) * (1.0 - t)
        } else {
            1.0 - smoothstep(1.0, 1.6, d)
        }
    }

    /// How far the beds at (`x`, `y`) were lifted by the impact (m): most at the crest, bending
    /// down into the wall and out under the flank.
    pub(crate) fn uplift(&self, x: f32, y: f32) -> f32 {
        let (d, rr, lift) = self.polar(x, y);
        let up = CRATER_UPLIFT * self.rim * lift.max(0.0);
        if d >= 1.0 {
            up * self.outer(d, rr)
        } else {
            up * smoothstep(0.55, 1.0, d)
        }
    }

    /// How much of (`x`, `y`), `h` m high, is fine silt and playa clay on the crater's level
    /// floor at `floor` m (0..1): most in the middle, where the finest silt settles, less
    /// towards the foot of the wall, none up it.
    fn on_floor(&self, x: f32, y: f32, h: f32, floor: f32) -> f32 {
        let (d, _, lift) = self.polar(x, y);
        if d >= 1.0 {
            return 0.0;
        }
        let total = (self.rim * lift.max(0.0) + self.depth).max(1e-3);
        let level = 1.0 - smoothstep(0.01 * total, 0.06 * total, h - floor);
        level * (0.65 - 0.4 * smoothstep(0.05, 0.45, d))
    }

    /// The wall `h` m high at (`x`, `y`), `d` radii out, with its ledges and gullies: `top` is
    /// the crest's height and `floor` the floor's on this ray. `h` itself without them.
    fn fresh_wall(&self, x: f32, y: f32, d: f32, h: f32, top: f32, floor: f32) -> f32 {
        use tir_core::hash::hash2;
        let Some(w) = &self.wall else { return h };
        if d >= 1.0 || (self.ledges <= 0.0 && self.gullies <= 0.0) {
            return h;
        }
        let total = (top - floor).max(1e-3);
        let scree = (total - w.height).max(0.0);
        let mut drop = (top - h).max(0.0);
        if self.ledges > 0.0 {
            // Harder beds stand out as ledges: the drop held level over part of each bed and
            // steepened over the rest, the beds' levels wandering round the rim, and each
            // ledge only in places.
            let l = self.ledges;
            let s = 6.0 * l;
            let jit = 0.7 * self.roughs.fbm(x / s + 3.1, y / s - 1.7);
            let t = drop / l + jit;
            let k = t.floor();
            let stepped = (k + smoothstep(0.35, 0.8, t - k) - jit) * l;
            let patch = smoothstep(
                -0.1,
                0.25,
                self.roughs
                    .fbm(x / (4.0 * l) + 1.7 * k, y / (4.0 * l) - 0.9 * k),
            );
            let keep = smoothstep(0.0, 0.5 * l, drop)
                * (1.0 - smoothstep(w.height, w.height + 0.2 * scree, drop));
            drop = (drop + (stepped - drop) * patch * keep).max(0.0);
        }
        if self.gullies > 0.0 {
            // Gullies down the fall line, unevenly spaced round the crater, each its own
            // width and depth, some missing. They wander a little as they run down, notch the
            // foot of the cliff, cut deepest in the scree and fill in at the floor.
            let (dx, dy) = (x - self.centre[0], y - self.centre[1]);
            let n = (std::f32::consts::TAU / CRATER_GULLY_SPACING).round();
            let sp = CRATER_GULLY_SPACING * self.radius;
            let a = (dy.atan2(dx) / std::f32::consts::TAU).rem_euclid(1.0) * n
                + 0.9 * self.roughs.fbm(x / (2.0 * sp) + 11.3, y / (2.0 * sp) - 4.1);
            // How far down the scree (0 at the cliff's foot, 1 at the floor): the gullies
            // widen as they run down, and drop their load as a fan at the foot.
            let down = ((drop - w.height) / scree.max(1e-3)).clamp(0.0, 1.0);
            let base = a.floor() as i32;
            let (mut cut, mut fan) = (0.0f32, 0.0f32);
            for c in base - 2..=base + 2 {
                let id = c.rem_euclid(n as i32);
                let r = |k: u32| hash2(id, k as i32, self.salt ^ 0x6e11_7f0d);
                if r(1) < CRATER_GULLY_GAPS {
                    continue;
                }
                let centre = c as f32 + 0.5 + 0.9 * (r(2) - 0.5);
                let deep = 0.2 + 0.8 * r(4) * r(4);
                let half = (0.12 + 0.35 * r(3) * r(3)) * (1.0 + 0.8 * down);
                let off = (a - centre).abs();
                let v = (1.0 - off / half).max(0.0);
                cut = cut.max(deep * v * v.sqrt());
                // The fan spreads to three times the gully's width.
                let f = (1.0 - off / (3.0 * half)).max(0.0);
                fan = fan.max(deep * f * f);
            }
            let along =
                smoothstep(0.3 * w.height, w.height, drop) * (1.0 - smoothstep(0.55, 0.85, down));
            let foot = smoothstep(0.6, 0.85, down) * (1.0 - smoothstep(0.9, 1.0, down));
            drop += self.gullies * (cut * along - 0.6 * fan * foot);
            drop = drop.max(0.0);
        }
        (top - drop).max(floor)
    }

    /// Ejecta blocks at (`x`, `y`), `d` radii out: boulders scattered round the rim, thickest
    /// near the crest and thinning out to about two radii (m of height).
    fn ejecta_blocks(&self, x: f32, y: f32, d: f32) -> f32 {
        use tir_core::hash::hash2;
        if self.blocks <= 0.0 || !(0.97..2.2).contains(&d) {
            return 0.0;
        }
        let cs = 2.5 * self.blocks;
        let (gx, gy) = ((x / cs).floor() as i32, (y / cs).floor() as i32);
        let ps = 0.25 * self.radius;
        let mut top = 0.0f32;
        for j in gy - 1..=gy + 1 {
            for i in gx - 1..=gx + 1 {
                let r = |k: u32| hash2(i, j, self.salt.wrapping_add(k.wrapping_mul(0x9e37_79b9)));
                let (px, py) = ((i as f32 + r(3)) * cs, (j as f32 + r(4)) * cs);
                // Thickest near the crest, thinning out by two radii, and strewn in rays and
                // patches rather than evenly.
                let (db, _, _) = self.polar(px, py);
                let patch = smoothstep(-0.3, 0.3, self.roughs.fbm(px / ps + 5.3, py / ps + 2.2));
                let density = 0.9 * (1.0 - smoothstep(1.0, 1.6, db)).powi(2) * (0.1 + 0.9 * patch);
                if db < 0.98 || r(1) >= density {
                    continue;
                }
                let size = self.blocks * (0.25 + 0.75 * r(2) * r(2) * r(2));
                // An angular block: a rounded box turned to its own angle.
                let ang = std::f32::consts::PI * r(5);
                let (ca, sa) = (ang.cos(), ang.sin());
                let (u, v) = ((x - px) * ca + (y - py) * sa, (y - py) * ca - (x - px) * sa);
                let (hu, hv) = (0.5 * size, 0.5 * size * (0.55 + 0.45 * r(6)));
                let q = ((u / hu).abs().powi(4) + (v / hv).abs().powi(4)).powf(0.25);
                if q < 1.0 {
                    top = top.max(0.55 * size * (1.0 - q * q).sqrt());
                }
            }
        }
        top
    }

    /// Square the outline off by `square` (0 = round, 1 = a square with rounded corners), one
    /// side along `joint_deg`, as joints in the target rock square a simple crater.
    pub(crate) fn with_joints(mut self, square: f32, joint_deg: f32) -> Self {
        self.square = square.clamp(0.0, 1.0);
        self.joint = joint_deg.to_radians();
        self
    }

    /// Give the crater a rim cliff `wall` m tall over scree at `talus_deg` (none at 0) and an
    /// ejecta blanket `ejecta` m thick at the rim, on cells `cell` m across.
    pub(crate) fn with_wall(
        mut self,
        wall: f32,
        talus_deg: f32,
        ejecta: f32,
        cell: f32,
        seed: u32,
    ) -> Self {
        if wall > 0.0 {
            let height = wall.min(0.9 * (self.rim + self.depth).max(0.0));
            let width = (1.5 * height / CRATER_FACE_DEG.to_radians().tan()).max(2.5 * cell);
            self.wall = Some(Wall {
                height,
                width,
                tan: talus_deg.clamp(5.0, 80.0).to_radians().tan(),
                flare: 0.0,
                face: 0.0,
            });
        }
        self.ejecta = ejecta;
        self.hummocks.seed = seed ^ 0x6a3c_e7a1;
        self
    }

    /// Make it a caldera: with a rim cliff, a wall that curves out over a scree apron `flare` m
    /// wide (0 = the straight scree) and a collapse bench up to `bench` m wide (0 = none); and
    /// an outline `elong` times longer than wide along `axis_deg`.
    pub(crate) fn with_caldera(
        mut self,
        flare: f32,
        bench: f32,
        elong: f32,
        axis_deg: f32,
    ) -> Self {
        if let Some(w) = self.wall.as_mut() {
            if flare > 0.0 {
                w.flare = flare;
                // Over the cliff's width the slope eases linearly from `face` to the scree's,
                // so the cliff drops its height there: (face + tan) / 2 × width.
                w.face = (2.0 * w.height / w.width - w.tan).max(w.tan);
                // A caldera's rim is scalloped by the arcs of the blocks that slumped in.
                self.scallops[0].1 = self.var * 0.25;
                self.scallops[1].1 = self.var * 0.15;
            }
            self.bench = bench;
        }
        self.elong = elong.clamp(1.0, 4.0);
        let a = axis_deg.to_radians();
        self.axis = [a.cos(), a.sin()];
        self
    }

    /// The radius (m) and the rim's lift towards (`dx`, `dy`) from the centre.
    fn ray(&self, dx: f32, dy: f32) -> (f32, f32) {
        let (mut stretch, mut lift) = (1.0f32, 1.0f32);
        if self.waves.iter().any(|w| w.1 != 0.0 || w.2 != 0.0) {
            let a = dy.atan2(dx);
            for &(k, ar, ah, pr, ph) in &self.waves {
                stretch += ar * (k * a + pr).cos();
                lift += ah * (k * a + ph).cos();
            }
        }
        if self.scallops.iter().any(|s| s.1 != 0.0) {
            // Arcs slumped in between cusps: |cos| peaks sharply where two arcs meet.
            let a = dy.atan2(dx);
            for &(k, amp, ph) in &self.scallops {
                stretch += amp * ((0.5 * k * a + ph).cos().abs() - std::f32::consts::FRAC_2_PI);
            }
        }
        if self.square > 0.0 {
            // A rounded square (superellipse) of the same area as the circle.
            let a = dy.atan2(dx) - self.joint;
            let n = CRATER_SQUARE_N;
            let sq = (a.cos().abs().powf(n) + a.sin().abs().powf(n)).powf(-1.0 / n);
            stretch *= 1.0 + self.square * (sq / CRATER_SQUARE_MEAN - 1.0);
        }
        let mut rr = self.radius * stretch;
        let len = (dx * dx + dy * dy).sqrt();
        if self.elong != 1.0 && len > 0.0 {
            // An ellipse √e radii long and 1/√e wide.
            let along = (dx * self.axis[0] + dy * self.axis[1]) / len;
            let across = (dy * self.axis[0] - dx * self.axis[1]) / len;
            rr /= (along * along / self.elong + across * across * self.elong).sqrt();
        }
        (rr, lift)
    }

    /// Distance from the centre over the radius there, and the radius there (m).
    pub(crate) fn polar(&self, x: f32, y: f32) -> (f32, f32, f32) {
        let (dx, dy) = (x - self.centre[0], y - self.centre[1]);
        let (rr, lift) = self.ray(dx, dy);
        ((dx * dx + dy * dy).sqrt() / rr, rr, lift)
    }

    /// The collapse bench's width (m) towards (`x`, `y`): wide on some sides, gone on others;
    /// `None` without one.
    fn bench_at(&self, x: f32, y: f32) -> Option<f32> {
        if self.bench <= 0.0 || self.wall.is_none() {
            return None;
        }
        let a = (y - self.centre[1]).atan2(x - self.centre[0]);
        let [p1, p2] = self.bench_phase;
        let m = 0.5 + 0.35 * (a + p1).cos() + 0.25 * (2.0 * a + p2).cos();
        Some(self.bench * smoothstep(0.45, 0.85, m))
    }

    /// The ejecta blanket at (`x`, `y`), `d` radii out: hummocky, thinning as d⁻³ (McGetchin
    /// et al. 1973) to nothing by 2.8 radii; it caps the rim cliff and fades over the face.
    fn ejecta_at(&self, x: f32, y: f32, d: f32, rr: f32) -> f32 {
        if self.ejecta <= 0.0 || d > 2.8 {
            return 0.0;
        }
        let face = self.wall.as_ref().map_or(0.05 * rr, |w| w.width);
        let inner = smoothstep(1.0 - face / rr, 1.0, d);
        if inner <= 0.0 {
            return 0.0;
        }
        let scale = 0.15 * self.radius;
        let hum = (0.65 + 0.6 * self.hummocks.fbm(x / scale, y / scale)).max(0.0);
        let fall = d.max(1.0).powi(-3) * (1.0 - smoothstep(2.0, 2.8, d));
        self.ejecta * hum * fall * inner
    }

    /// The Ejecta mask at (`x`, `y`): broken rock. Outside the crest, the blanket's thickness
    /// over its thickness at the rim (0..1), hummocky and thinning away from the crater; inside,
    /// the scree and floor below the hard rim rock. 0 everywhere without a blanket.
    fn blanket(&self, x: f32, y: f32) -> f32 {
        if self.ejecta <= 0.0 {
            return 0.0;
        }
        let (d, rr, lift) = self.polar(x, y);
        let thrown = (self.ejecta_at(x, y, d, rr) / self.ejecta).clamp(0.0, 1.0);
        if d >= 1.0 {
            return thrown;
        }
        let fallen = 1.0 - self.hardness_benched(d, rr, lift, self.bench_at(x, y));
        thrown.max(CRATER_FALLEN_SHARE * fallen)
    }

    /// Height drop below the crest `s` m inside it, and the scree's own share of it, for a
    /// crater with a rim cliff; `total` is the crest's height over the floor, `rr` the radius
    /// there and `bench` the collapse bench's width there, if it has one.
    fn wall_drop(&self, w: &Wall, s: f32, total: f32, rr: f32, bench: Option<f32>) -> (f32, f32) {
        let Some(bench) = bench else {
            return self.wall_profile(w, s, total, rr);
        };
        // An outer ring slumped only the top share of the drop: its own scarp, a level bench,
        // then the main wall below it.
        let hb = CRATER_BENCH_SHARE * total;
        let outer = if w.flare > 0.0 {
            let wb = 2.0 * hb / w.face.max(1e-3);
            let t = (1.0 - s / wb.max(1e-3)).clamp(0.0, 1.0);
            hb * (1.0 - t * t)
        } else {
            hb * smoothstep(0.0, w.width * hb / w.height.max(1e-3), s)
        };
        let off = if w.flare > 0.0 {
            2.0 * hb / w.face.max(1e-3)
        } else {
            w.width * hb / w.height.max(1e-3)
        } + bench;
        let (inner, scree) = self.wall_profile(w, s - off, total - hb, (rr - off).max(1.0));
        (outer + inner, scree)
    }

    /// The wall's drop `s` m inside its crest, `total` m down to the floor (see [`Wall`]).
    fn wall_profile(&self, w: &Wall, s: f32, total: f32, rr: f32) -> (f32, f32) {
        if w.flare > 0.0 {
            let h = w.height.min(total.max(0.0));
            let scree = (total - h).max(0.0);
            let wc = 2.0 * h / (w.face + w.tan);
            let cliff = if s <= 0.0 {
                0.0
            } else if s < wc {
                w.face * s - (w.face - w.tan) * s * s / (2.0 * wc)
            } else {
                h
            };
            // The apron leaves the cliff at the scree's angle and flattens as (1 - u)ⁿ onto the
            // floor; it steepens (n = 1, straight) where the crater is too small for its flare.
            let room = (0.85 * rr - wc).max(1.0);
            let len = w.flare.max(scree / w.tan).min(room).max(1e-3);
            let n = (w.tan * len / scree.max(1e-6)).max(1.0);
            let u = ((s - wc) / len).clamp(0.0, 1.0);
            return (cliff + scree * (1.0 - (1.0 - u).powf(n)), scree);
        }
        let scree = (total - w.height).max(0.0);
        // The scree runs (1 + toe) × its drop / tan; it steepens to leave a floor.
        let room = (0.85 * rr - 0.5 * w.width).max(1.0);
        let tan = w.tan.max(scree * (1.0 + CRATER_TOE) / room);
        let l1 = scree * (1.0 - CRATER_TOE) / tan;
        let l2 = 2.0 * scree * CRATER_TOE / tan;
        let u = (s - 0.5 * w.width).max(0.0);
        let apron = if u < l1 {
            tan * u
        } else if u < l1 + l2 {
            let v = u - l1;
            scree * (1.0 - CRATER_TOE) + tan * v - tan * v * v / (2.0 * l2)
        } else {
            scree
        };
        (w.height * smoothstep(0.0, w.width, s) + apron, scree)
    }

    /// The rock's hardness: the rim cliff and crest hard, the scree, floor and ejecta soft.
    fn hardness(&self, x: f32, y: f32) -> f32 {
        let (d, rr, lift) = self.polar(x, y);
        self.hardness_benched(d, rr, lift, self.bench_at(x, y))
    }

    /// [`CraterShape::hardness`] `d` radii out, where the radius is `rr` and the rim's lift `lift`.
    pub(crate) fn hardness_radial(&self, d: f32, rr: f32, lift: f32) -> f32 {
        self.hardness_benched(d, rr, lift, None)
    }

    fn hardness_benched(&self, d: f32, rr: f32, lift: f32, bench: Option<f32>) -> f32 {
        if d >= 1.0 {
            return 1.0 - smoothstep(1.0, 1.08, d);
        }
        match &self.wall {
            Some(w) => {
                let total = self.rim * lift + self.depth;
                let (drop, scree) = self.wall_drop(w, (1.0 - d) * rr, total, rr, bench);
                1.0 - smoothstep(0.8 * w.height, w.height + 0.1 * scree, drop)
            }
            None => smoothstep(self.lip, 1.0, d),
        }
    }

    fn at(&self, x: f32, y: f32) -> f32 {
        let (d, rr, lift) = self.polar(x, y);
        let h = self.radial_benched(d, rr, lift, self.bench_at(x, y));
        let h = self.fresh_wall(x, y, d, h, self.rim * lift.max(0.0), -self.depth);
        let h = h + self.ejecta_at(x, y, d, rr);
        if self.blocks > 0.0 {
            h + self.ejecta_blocks(x, y, d)
        } else {
            h
        }
    }

    /// The crater's height `d` radii out, where the radius is `rr` and the rim's lift `lift`,
    /// without its ejecta blanket.
    pub(crate) fn radial(&self, d: f32, rr: f32, lift: f32) -> f32 {
        self.radial_benched(d, rr, lift, None)
    }

    fn radial_benched(&self, d: f32, rr: f32, lift: f32, bench: Option<f32>) -> f32 {
        let rim = self.rim * lift.max(0.0);
        if d >= 1.0 {
            return rim * self.outer(d, rr);
        }
        let c = self.complexity;
        let peak = c * self.depth * self.peak * (-(d / 0.15).powi(2)).exp();
        if let Some(w) = &self.wall {
            // Below the crest: the rim cliff, then scree down to a flat floor.
            let (drop, _) = self.wall_drop(w, (1.0 - d) * rr, rim + self.depth, rr, bench);
            return (rim - drop).max(-self.depth) + peak;
        }
        // A complex crater: a flat floor out to `f0`, then terraced walls.
        let f0 = 0.45 * c;
        let q = ((d - f0) / (1.0 - f0)).max(0.0);
        let q = if c > 0.0 {
            let x = q * 3.0;
            let stair = (x.floor() + smoothstep(0.25, 0.75, x.fract())) / 3.0;
            q + (stair - q) * 0.6 * c
        } else {
            q
        };
        let floor = -self.depth * (1.0 - q.powf(self.power));
        let lip = rim * smoothstep(self.lip, 1.0, d);
        floor + lip + peak
    }

    /// The level of the crater's floor sunk into `ground`: `depth` below the mean height of the
    /// ground along the crest, and never less than a quarter of it below the lowest point there.
    fn floor_in(&self, ground: &Field) -> f32 {
        const N: usize = 180;
        let (mut sum, mut low) = (0.0f64, f32::INFINITY);
        for k in 0..N {
            let a = (k as f32 * 2.0).to_radians();
            let (ux, uy) = (a.cos(), a.sin());
            let (rr, _) = self.ray(ux, uy);
            let g = ground.sample_world(self.centre[0] + rr * ux, self.centre[1] + rr * uy);
            sum += g as f64;
            low = low.min(g);
        }
        ((sum / N as f64) as f32 - self.depth).min(low - 0.25 * self.depth)
    }

    /// The ground `here` at (`x`, `y`) with the crater sunk into it down to `floor`: inside the
    /// crest the wall hangs from the ground at the crest on this ray (a caldera only takes rock
    /// away, so it never stands above the ground); outside, the rim and ejecta lie on top.
    fn sunk_into(&self, ground: &Field, here: f32, x: f32, y: f32, floor: f32) -> f32 {
        let (dx, dy) = (x - self.centre[0], y - self.centre[1]);
        let (rr, lift) = self.ray(dx, dy);
        let d = (dx * dx + dy * dy).sqrt() / rr;
        let rim = self.rim * lift.max(0.0);
        let mut ej = self.ejecta_at(x, y, d, rr);
        if self.blocks > 0.0 {
            ej += self.ejecta_blocks(x, y, d);
        }
        if d >= 1.0 {
            return here + rim * self.outer(d, rr) + ej;
        }
        let crest = if d > 1e-6 {
            ground.sample_world(self.centre[0] + dx / d, self.centre[1] + dy / d)
        } else {
            here
        };
        let c = self.complexity;
        let peak = c * self.depth * self.peak * (-(d / 0.15).powi(2)).exp();
        let inside = match &self.wall {
            Some(w) => {
                let top = crest + rim;
                let total = (top - floor).max(0.0);
                let bench = self.bench_at(x, y);
                let (drop, _) = self.wall_drop(w, (1.0 - d) * rr, total, rr, bench);
                self.fresh_wall(x, y, d, (top - drop).max(floor), top, floor) + peak
            }
            None => {
                // The bowl hangs from the crest at the rim and from the floor's own surroundings
                // at the centre.
                let base = floor + self.depth;
                base + (crest - base) * d + self.radial_benched(d, rr, lift, None)
            }
        };
        (here + rim).min(inside) + ej
    }
}

node!(
    Dome,
    NodeSchema::new("dome", "Dome", "Generate", "A smooth rounded hill.")
        .synonyms(&["hill", "mound", "bulge", "round"])
        .output(PinSchema::new("height", DataKind::Height))
        .param(
            ParamSchema::float(
                "height",
                "Height",
                "Height of the dome.",
                Unit::Metres,
                0.0,
                9000.0,
                500.0
            )
            .key()
        )
        .param(
            ParamSchema::float(
                "radius",
                "Radius",
                "Footprint radius.",
                Unit::Metres,
                10.0,
                50000.0,
                1500.0
            )
            .key()
        )
        .param(ParamSchema::float(
            "x",
            "Centre X",
            "Dome position across the terrain, 0-100 %.",
            Unit::Percent,
            0.0,
            100.0,
            50.0
        ))
        .param(ParamSchema::float(
            "y",
            "Centre Y",
            "Dome position up the terrain, 0-100 %.",
            Unit::Percent,
            0.0,
            100.0,
            50.0
        )),
    |ctx, inputs, p| {
        // A radius under a metre is no dome at all; the schema's own floor is 10 m.
        let (hgt, r) = (p_f32(p, "height"), p_f32(p, "radius").max(1.0));
        let e = ctx.extent;
        let cx = e.origin_m[0] + e.size_m[0] * p_f32(p, "x") / 100.0;
        let cy = e.origin_m[1] + e.size_m[1] * p_f32(p, "y") / 100.0;
        Ok(vec![height(from_world(ctx, |x, y| {
            let d2 = ((x - cx).powi(2) + (y - cy).powi(2)) / (r * r);
            hgt * (1.0 - d2).max(0.0).sqrt()
        }))])
    }
);

node!(
    SlopeRamp,
    NodeSchema::new(
        "slope_ramp",
        "Slope Ramp",
        "Generate",
        "A tilted plane rising in one direction."
    )
    .synonyms(&["gradient", "tilt", "incline", "ramp"])
    .output(PinSchema::new("height", DataKind::Height))
    .param(
        ParamSchema::float(
            "rise",
            "Rise",
            "Height gained from the low edge to the high edge.",
            Unit::Metres,
            -9000.0,
            9000.0,
            500.0
        )
        .key()
    )
    .param(
        ParamSchema::float(
            "angle",
            "Direction",
            "Which way the ramp rises.",
            Unit::Degrees,
            0.0,
            360.0,
            0.0
        )
        .key()
    ),
    |ctx, inputs, p| {
        let rise = p_f32(p, "rise");
        let a = p_f32(p, "angle").to_radians();
        let (dx, dy) = (a.cos(), a.sin());
        let (cx, cy) = world_centre(ctx);
        let half = half_size(ctx);
        Ok(vec![height(from_world(ctx, |x, y| {
            let t = (((x - cx) * dx + (y - cy) * dy) / half).clamp(-1.0, 1.0);
            rise * (t + 1.0) * 0.5
        }))])
    }
);

node!(
    IslandFalloff,
    NodeSchema::new(
        "island_falloff",
        "Island Falloff",
        "Generate",
        "A mask that fades to zero towards the edges, so land becomes an island."
    )
    .beginner()
    .synonyms(&["island", "edge", "fade", "vignette", "coast", "border"])
    .output(PinSchema::new("mask", DataKind::Mask))
    .param(
        ParamSchema::float(
            "radius",
            "Island radius",
            "Distance from the centre where the fade begins.",
            Unit::Metres,
            10.0,
            100000.0,
            1400.0
        )
        .key()
    )
    .param(
        ParamSchema::float(
            "falloff",
            "Falloff width",
            "Width of the fade from land to sea.",
            Unit::Metres,
            1.0,
            50000.0,
            800.0
        )
        .key()
    )
    .param(ParamSchema::enumeration(
        "shape",
        "Shape",
        "Round or square island outline.",
        &["round", "square"],
        0
    )),
    |ctx, inputs, p| {
        let (r, f) = (p_f32(p, "radius"), p_f32(p, "falloff"));
        let square = p_str(p, "shape") == "square";
        let (cx, cy) = world_centre(ctx);
        Ok(vec![mask(from_world(ctx, |x, y| {
            let d = if square {
                (x - cx).abs().max((y - cy).abs())
            } else {
                ((x - cx).powi(2) + (y - cy).powi(2)).sqrt()
            };
            1.0 - smoothstep(r, r + f, d)
        }))])
    }
);

/// The neighbour offsets of a 5 × 5 chamfer, the half a forward raster sweep looks back on.
const CHAMFER: [(i64, i64); 8] = [
    (-1, 0),
    (-1, -1),
    (0, -1),
    (1, -1),
    (-2, -1),
    (-1, -2),
    (1, -2),
    (2, -1),
];

/// `f` with no slope steeper than `tan`: the mean of its lowest cover from above and highest
/// from below by cones of that slope (each the max or min over the field of a cone set on every
/// cell), so a slope already gentler is untouched and a steeper one is laid back about its
/// middle. The cones are measured with a 5 × 5 chamfer (16 directions, within 3% of
/// Euclidean) in two raster sweeps, so the cost is linear and the result exact for that metric.
pub(crate) fn avalanche(f: &Field, tan: f32) -> Field {
    let (w, h) = (f.w as i64, f.h as i64);
    let cell = f.extent.metres_per_px(f.w);
    let limit: Vec<f32> = CHAMFER
        .iter()
        .map(|&(dx, dy)| tan * cell * ((dx * dx + dy * dy) as f32).sqrt())
        .collect();
    // `sign` 1: highest field below `f` (cut the brinks); -1: lowest above (fill the toes).
    let sweep = |sign: f32| -> Vec<f32> {
        let mut g = f.data.clone();
        let at = |x: i64, y: i64| (y * w + x) as usize;
        for pass in 0..2 {
            for k in 0..w * h {
                let k = if pass == 0 { k } else { w * h - 1 - k };
                let (x, y) = (k % w, k / w);
                let mut v = g[k as usize];
                for (&(dx, dy), &lim) in CHAMFER.iter().zip(&limit) {
                    let (dx, dy) = if pass == 0 { (dx, dy) } else { (-dx, -dy) };
                    let (nx, ny) = (x + dx, y + dy);
                    if nx < 0 || ny < 0 || nx >= w || ny >= h {
                        continue;
                    }
                    let n = g[at(nx, ny)];
                    v = if sign > 0.0 {
                        v.min(n + lim)
                    } else {
                        v.max(n - lim)
                    };
                }
                g[k as usize] = v;
            }
        }
        g
    };
    let (below, above) = (sweep(1.0), sweep(-1.0));
    Field {
        w: f.w,
        h: f.h,
        extent: f.extent,
        data: below
            .iter()
            .zip(&above)
            .map(|(a, b)| 0.5 * (a + b))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::{CancelToken, Extent};

    #[test]
    fn mountain_peaks_at_centre() {
        let cancel = CancelToken::new();
        let ctx = CookCtx {
            w: 33,
            h: 33,
            extent: Extent::square(3000.0),
            cancel: &cancel,
            backend: None,
            project_dir: None,
        };
        let out = Mountain
            .cook(&ctx, &[], &Mountain.schema().default_params())
            .unwrap();
        let f = out[0].field().unwrap();
        let (lo, hi) = f.min_max();
        assert_eq!(lo, 0.0);
        assert!((hi - 1500.0).abs() < 1.0, "peak {hi}");
        assert_eq!(f.get(16, 16), hi);
    }

    fn mountain_ctx(cancel: &CancelToken) -> CookCtx<'_> {
        CookCtx {
            w: 161,
            h: 161,
            extent: Extent::square(8000.0),
            cancel,
            backend: None,
            project_dir: None,
        }
    }

    #[test]
    fn an_unwired_mountain_is_byte_identical_to_before() {
        let cancel = CancelToken::new();
        let ctx = mountain_ctx(&cancel);
        let mut p = Mountain.schema().default_params();
        p.insert("x".into(), tir_core::ParamValue::Float(41.0));
        p.insert("stretch".into(), tir_core::ParamValue::Float(7.0));
        let (hgt, r, sharp) = (1500.0f32, 1500.0f32, 0.5f32);
        let (cx, cy) = (8000.0 * 41.0 / 100.0, 8000.0 * 50.0 / 100.0);
        let before = from_world(&ctx, |x, y| {
            let d = ((x - cx).powi(2) + (y - cy).powi(2)).sqrt() / r;
            let cone = (1.0 - d).max(0.0);
            let dome = (1.0 - d * d).max(0.0);
            hgt * (cone * sharp + dome * (1.0 - sharp))
        });
        for inputs in [vec![], vec![None]] {
            let out = Mountain.cook(&ctx, &inputs, &p).unwrap();
            let f = out[0].field().unwrap();
            assert!(
                f.data
                    .iter()
                    .zip(&before.data)
                    .all(|(a, b)| a.to_bits() == b.to_bits())
            );
        }
    }

    #[test]
    fn a_wired_mountain_draws_out_into_a_ridge_along_the_direction() {
        use crate::direction::testing::uniform;
        let cancel = CancelToken::new();
        let ctx = mountain_ctx(&cancel);
        let p = Mountain.schema().default_params();
        // How far from the summit the slope reaches half height, along the axis at `deg`.
        let reach = |f: &Field, deg: f32| {
            let a = deg.to_radians();
            (0..4000)
                .map(|k| k as f32)
                .find(|k| f.sample_world(4000.0 + k * a.cos(), 4000.0 + k * a.sin()) < 750.0)
                .unwrap()
        };
        let round = Mountain.cook(&ctx, &[None], &p).unwrap();
        let round = round[0].field().unwrap();
        for deg in [0.0, 30.0, 115.0] {
            let d = Value::Direction(std::sync::Arc::new(uniform(161, ctx.extent, deg, 1.0)));
            let out = Mountain.cook(&ctx, &[Some(d)], &p).unwrap();
            let f = out[0].field().unwrap();
            let (along, across) = (reach(f, deg), reach(f, deg + 90.0));
            let (back, other) = (reach(f, deg + 180.0), reach(f, deg - 90.0));
            // Stretch 3: three times as long as wide, the same both ways along the axis.
            let ratio = along / across;
            assert!(
                ratio > 2.7 && ratio < 3.3,
                "{deg}°: {along} m along, {across} m across"
            );
            assert!((along - back).abs() < 60.0 && (across - other).abs() < 60.0);
            assert!(
                (across - reach(round, deg + 90.0)).abs() < 60.0,
                "as wide as before"
            );
            assert_eq!(f.min_max().1, round.min_max().1, "as high as before");
        }
        // At half strength it is between the two.
        let d = Value::Direction(std::sync::Arc::new(uniform(161, ctx.extent, 0.0, 0.5)));
        let out = Mountain.cook(&ctx, &[Some(d)], &p).unwrap();
        let half = reach(out[0].field().unwrap(), 0.0);
        assert!(
            half > reach(round, 0.0) * 1.2 && half < reach(round, 0.0) * 2.5,
            "{half}"
        );
    }

    use tir_core::ParamValue;

    /// Every output of `node` cooked at `n` × `n` over `size_m` with `set` over its defaults.
    fn cook_outputs(
        node: &dyn NodeImpl,
        n: u32,
        size_m: f32,
        set: &[(&str, ParamValue)],
    ) -> Vec<Value> {
        let cancel = CancelToken::new();
        let ctx = CookCtx {
            w: n,
            h: n,
            extent: Extent::square(size_m),
            cancel: &cancel,
            backend: None,
            project_dir: None,
        };
        let mut p = node.schema().default_params();
        for (k, v) in set {
            p.insert((*k).into(), v.clone());
        }
        node.cook(&ctx, &[], &p).unwrap()
    }

    fn cook_at(
        node: &dyn NodeImpl,
        n: u32,
        size_m: f32,
        set: &[(&str, ParamValue)],
    ) -> std::sync::Arc<Field> {
        let cancel = CancelToken::new();
        let ctx = CookCtx {
            w: n,
            h: n,
            extent: Extent::square(size_m),
            cancel: &cancel,
            backend: None,
            project_dir: None,
        };
        let mut p = node.schema().default_params();
        for (k, v) in set {
            p.insert((*k).into(), v.clone());
        }
        let a = node.cook(&ctx, &[], &p).unwrap();
        let b = node.cook(&ctx, &[], &p).unwrap();
        let (a, b) = (a[0].field().unwrap(), b[0].field().unwrap());
        assert!(
            a.data
                .iter()
                .zip(&b.data)
                .all(|(x, y)| x.to_bits() == y.to_bits()),
            "{}: not byte-identical",
            node.schema().type_id
        );
        a.clone()
    }

    fn f(v: f32) -> ParamValue {
        ParamValue::Float(v)
    }

    /// Mean height on a ring of radius `r` about `c`, and how much it varies round the ring.
    fn ring(f: &Field, c: [f32; 2], r: f32) -> (f32, f32) {
        let v: Vec<f32> = (0..90)
            .map(|k| {
                let a = (k as f32 * 4.0).to_radians();
                f.sample_world(c[0] + r * a.cos(), c[1] + r * a.sin())
            })
            .collect();
        let mean = v.iter().sum::<f32>() / v.len() as f32;
        let sd = (v.iter().map(|x| (x - mean).powi(2)).sum::<f32>() / v.len() as f32).sqrt();
        (mean, sd)
    }

    /// Two craters with the same settings in different places, or with another seed, are not
    /// the same stamp: their depth, rim and profile differ, by at most about a fifth, and the
    /// rim is not a perfect circle. Variation 0 gives the settings exactly.
    #[test]
    fn craters_vary_with_place_and_seed() {
        let size = 8000.0;
        let crater = |x: f32, y: f32, seed: i32, var: f32| {
            cook_at(
                &Crater,
                256,
                size,
                &[
                    ("x", f(x)),
                    ("y", f(y)),
                    ("seed", ParamValue::Int(seed)),
                    ("variation", f(var)),
                ],
            )
        };
        let profile = |fl: &Field, x: f32, y: f32| -> Vec<f32> {
            let c = [size * x / 100.0, size * y / 100.0];
            (0..16).map(|k| ring(fl, c, k as f32 * 100.0).0).collect()
        };
        let differ = |a: &[f32], b: &[f32]| {
            a.iter()
                .zip(b)
                .fold(0.0f32, |m, (x, y)| m.max((x - y).abs()))
        };
        let a = crater(30.0, 30.0, 1, 0.2);
        let b = crater(70.0, 65.0, 1, 0.2);
        let (pa, pb) = (profile(&a, 30.0, 30.0), profile(&b, 70.0, 65.0));
        assert!(differ(&pa, &pb) > 12.0, "same stamp in two places: {pa:?}");
        let c = crater(30.0, 30.0, 2, 0.2);
        assert!(
            differ(&pa, &profile(&c, 30.0, 30.0)) > 12.0,
            "the seed changes nothing"
        );
        // Within about a fifth of the 300 m depth.
        for p in [&pa, &pb] {
            assert!(
                p[0] < -300.0 * 0.75 && p[0] > -300.0 * 1.25,
                "floor {}",
                p[0]
            );
        }
        // The rim crest is not the same height all round.
        let (rim, sd) = ring(&a, [2400.0, 2400.0], 1000.0);
        assert!(sd > 0.03 * rim.abs().max(10.0), "rim {rim} ± {sd}");
        // No variation: the bowl exactly as set, round and 300 m deep.
        let exact = crater(30.0, 30.0, 1, 0.0);
        let (floor, sd0) = ring(&exact, [2400.0, 2400.0], 0.0);
        assert!((floor + 300.0).abs() < 1.0 && sd0 < 1e-3);
        assert!(ring(&exact, [2400.0, 2400.0], 700.0).1 < 0.5);
    }

    /// A crater with a rim cliff: a steep band under the crest, scree at about the set angle
    /// below it, a flat floor, a hard rim and soft scree, and an ejecta skirt that thins out.
    #[test]
    fn a_rim_cliff_stands_over_scree_and_a_flat_floor() {
        let size = 4000.0;
        let n = 400; // 10 m cells
        let set = [
            ("radius", f(600.0)),
            ("depth", f(170.0)),
            ("rim", f(45.0)),
            ("variation", f(0.0)),
            ("wall", f(50.0)),
            ("talus", f(33.0)),
            ("ejecta", f(20.0)),
        ];
        let outs = cook_outputs(&Crater, n, size, &set);
        let (hf, kf) = (outs[0].field().unwrap(), outs[1].field().unwrap());
        let c = [2000.0, 2000.0];
        let at = |r: f32| ring(hf, c, r).0;
        // Floor flat and at depth out to a third of the radius.
        for r in [0.0, 100.0, 200.0] {
            assert!((at(r) + 170.0).abs() < 2.0, "floor at {r} m: {}", at(r));
        }
        // The face just under the crest is steep (over 60° somewhere), the scree below it near
        // 33° (25..40°), measured 10 m apart.
        let slope = |r: f32| ((at(r + 5.0) - at(r - 5.0)) / 10.0).atan().to_degrees();
        let steepest = (540..600).map(|r| slope(r as f32)).fold(0.0f32, f32::max);
        assert!(steepest > 60.0, "the rim cliff is only {steepest:.0}°");
        let scree = slope(400.0);
        assert!(
            (25.0..40.0).contains(&scree),
            "the scree slope is {scree:.0}°"
        );
        // The rim rock is hard, the scree and floor soft.
        assert!(ring(kf, c, 590.0).0 > 0.8 && ring(kf, c, 400.0).0 < 0.2);
        assert!(ring(kf, c, 0.0).0 < 0.2);
        // Ejecta: thicker near the rim than far out, gone by three radii.
        let skirt = |r: f32| ring(hf, c, r).0;
        assert!(skirt(800.0) > skirt(1300.0) + 2.0, "no ejecta skirt");
        assert!(
            skirt(1900.0).abs() < 0.5,
            "ejecta reaches {}",
            skirt(1900.0)
        );
    }

    /// A complex crater has a central peak standing above its floor.
    #[test]
    fn a_complex_crater_has_a_central_peak() {
        let fl = cook_at(
            &Crater,
            256,
            12000.0,
            &[
                ("radius", f(3000.0)),
                ("depth", f(600.0)),
                ("complexity", f(1.0)),
            ],
        );
        let c = [6000.0, 6000.0];
        let centre = ring(&fl, c, 0.0).0;
        let floor = ring(&fl, c, 1000.0).0;
        assert!(centre > floor + 60.0, "peak {centre} over floor {floor}");
        let simple = cook_at(
            &Crater,
            256,
            12000.0,
            &[("radius", f(3000.0)), ("depth", f(600.0))],
        );
        assert!(ring(&simple, c, 0.0).0 < ring(&simple, c, 1000.0).0 + 1.0);
    }

    /// A caldera's settings: a 180 m deep crater 800 m across with no raised rim, a 60 m
    /// scarp over scree at 34°, round and exactly as set, on 10 m cells.
    fn caldera(extra: &[(&str, ParamValue)]) -> Vec<(String, ParamValue)> {
        let mut set: Vec<(String, ParamValue)> = [
            ("radius", f(800.0)),
            ("depth", f(180.0)),
            ("rim", f(0.0)),
            ("variation", f(0.0)),
            ("wall", f(60.0)),
            ("talus", f(34.0)),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        set.extend(extra.iter().map(|(k, v)| (k.to_string(), v.clone())));
        set
    }

    fn cook_caldera(set: &[(String, ParamValue)], ground: Option<Field>) -> Field {
        let cancel = CancelToken::new();
        let ctx = CookCtx {
            w: 400,
            h: 400,
            extent: Extent::square(4000.0),
            cancel: &cancel,
            backend: None,
            project_dir: None,
        };
        let mut p = Crater.schema().default_params();
        for (k, v) in set {
            p.insert(k.as_str().into(), v.clone());
        }
        let inputs = [ground.map(height)];
        let a = Crater.cook(&ctx, &inputs, &p).unwrap();
        let b = Crater.cook(&ctx, &inputs, &p).unwrap();
        let (a, b) = (a[0].field().unwrap(), b[0].field().unwrap());
        assert!(
            a.data
                .iter()
                .zip(&b.data)
                .all(|(x, y)| x.to_bits() == y.to_bits()),
            "caldera: not byte-identical"
        );
        (**a).clone()
    }

    /// Height on the ray at `deg` from the centre of a 4 km square, `r` m out.
    fn ray_point(fl: &Field, deg: f32, r: f32) -> f32 {
        let a = deg.to_radians();
        fl.sample_world(2000.0 + r * a.cos(), 2000.0 + r * a.sin())
    }

    /// Slope (degrees) on the ray at `deg`, `r` m out, measured 10 m apart.
    fn ray_slope(fl: &Field, deg: f32, r: f32) -> f32 {
        ((ray_point(fl, deg, r + 5.0) - ray_point(fl, deg, r - 5.0)) / 10.0)
            .abs()
            .atan()
            .to_degrees()
    }

    /// With a Wall flare the caldera wall is concave: sheer under the crest, then a scree
    /// apron whose slope eases steadily out onto a level floor, where the straight scree keeps
    /// its angle all the way down.
    #[test]
    fn a_flared_caldera_wall_curves_out_onto_a_level_floor() {
        let curved = cook_caldera(&caldera(&[("flare", f(300.0))]), None);
        let straight = cook_caldera(&caldera(&[]), None);
        let c = [2000.0, 2000.0];
        for r in [0.0, 200.0, 440.0] {
            let h = ring(&curved, c, r).0;
            assert!((h + 180.0).abs() < 0.5, "floor at {r} m: {h}");
        }
        let steepest = (770..800)
            .map(|r| ray_slope(&curved, 0.0, r as f32))
            .fold(0.0f32, f32::max);
        assert!(steepest > 60.0, "the scarp is only {steepest:.0}°");
        // Down the apron (60, 150 and 250 m inside the crest) the slope keeps easing.
        let s: Vec<f32> = [740.0, 650.0, 550.0]
            .iter()
            .map(|&r| ray_slope(&curved, 0.0, r))
            .collect();
        assert!(
            s[0] <= 36.0 && s[0] > s[1] + 5.0 && s[1] > s[2] + 5.0 && s[2] < 18.0,
            "apron slopes {s:?}"
        );
        let flat = ray_slope(&straight, 0.0, 650.0);
        assert!(
            (25.0..40.0).contains(&flat) && s[1] < flat - 5.0,
            "straight scree {flat:.0}°, curved {:.0}°",
            s[1]
        );
    }

    /// A collapse bench is a level ledge part way down the wall, on some sides only.
    #[test]
    fn a_collapse_bench_is_a_ledge_on_some_sides() {
        let fl = cook_caldera(&caldera(&[("flare", f(300.0)), ("bench", f(200.0))]), None);
        let ledge = |deg: f32| {
            let (mut run, mut best) = (0.0f32, 0.0f32);
            for k in 0..80 {
                let r = 800.0 - 5.0 * k as f32;
                let h = ray_point(&fl, deg, r);
                let level = (-100.0..-50.0).contains(&h) && ray_slope(&fl, deg, r) < 5.0;
                run = if level { run + 5.0 } else { 0.0 };
                best = best.max(run);
            }
            best
        };
        let runs: Vec<f32> = (0..36).map(|k| ledge(k as f32 * 10.0)).collect();
        let with = runs.iter().filter(|&&w| w >= 100.0).count();
        let without = runs.iter().filter(|&&w| w < 20.0).count();
        assert!(with >= 3 && without >= 3, "bench runs {runs:?}");
    }

    /// Elongation stretches the outline along its axis and narrows it across.
    #[test]
    fn elongation_stretches_the_crater_along_its_axis() {
        let along_x = cook_caldera(&caldera(&[("elongation", f(2.0)), ("wall", f(0.0))]), None);
        // √2 × 800 m long, 800 / √2 m wide.
        assert!(ray_point(&along_x, 0.0, 1000.0) < -1.0);
        assert_eq!(ray_point(&along_x, 90.0, 1000.0), 0.0);
        let along_y = cook_caldera(
            &caldera(&[("elongation", f(2.0)), ("axis", f(90.0)), ("wall", f(0.0))]),
            None,
        );
        assert!(ray_point(&along_y, 90.0, 1000.0) < -1.0);
        assert_eq!(ray_point(&along_y, 0.0, 1000.0), 0.0);
    }

    /// Squareness squares the outline off along the joint direction: the corners reach further
    /// out than the sides; at 0 the crater is exactly as before.
    /// A fresh crater (Barringer-sized, 10 m cells) with each finer setting on its own against
    /// all of them off.
    fn fresh(extra: &[(&str, ParamValue)]) -> Vec<Value> {
        let mut set = vec![
            ("radius", f(600.0)),
            ("depth", f(170.0)),
            ("rim", f(50.0)),
            ("variation", f(0.0)),
            ("wall", f(50.0)),
            ("talus", f(34.0)),
        ];
        set.extend_from_slice(extra);
        cook_outputs(&Crater, 400, 4000.0, &set)
    }

    /// With a Rim flank the rim rises to a sharp crest: steepest just outside it and level
    /// past the flank, where the rounded rim still stands well above the plain.
    #[test]
    fn a_rim_flank_raises_a_sharp_crest() {
        let c = [2000.0, 2000.0];
        let round = fresh(&[]);
        let sharp = fresh(&[("flank", f(200.0))]);
        let (r, s) = (round[0].field().unwrap(), sharp[0].field().unwrap());
        let slope = |fl: &Field, a: f32, b: f32| (ring(fl, c, a).0 - ring(fl, c, b).0) / (b - a);
        assert!(
            slope(s, 610.0, 640.0) > 0.3,
            "flank {}",
            slope(s, 610.0, 640.0)
        );
        assert!(slope(s, 610.0, 640.0) > 3.0 * slope(r, 610.0, 640.0));
        assert!(ring(s, c, 820.0).0.abs() < 0.5, "{}", ring(s, c, 820.0).0);
        assert!(ring(r, c, 820.0).0 > 10.0);
        // Inside the crest the two are the same.
        assert!((ring(s, c, 300.0).0 - ring(r, c, 300.0).0).abs() < 1e-3);
    }

    /// Wall ledges and gullies vary the wall round the crater and leave the floor level;
    /// ledges hold level treads in the upper wall; gullies cut down into the scree.
    #[test]
    fn wall_ledges_and_gullies_break_the_wall_round_the_crater() {
        let c = [2000.0, 2000.0];
        let plain = fresh(&[]);
        let ledged = fresh(&[("ledges", f(15.0))]);
        let gullied = fresh(&[("gullies", f(15.0))]);
        let (p, l, g) = (
            plain[0].field().unwrap(),
            ledged[0].field().unwrap(),
            gullied[0].field().unwrap(),
        );
        // Round the upper scree (480 m out) the plain wall is the same all round.
        assert!(ring(p, c, 480.0).1 < 0.5);
        assert!(ring(g, c, 480.0).1 > 1.5, "gullies {}", ring(g, c, 480.0).1);
        assert!(
            ring(g, c, 480.0).0 < ring(p, c, 480.0).0 - 0.5,
            "gullies cut down"
        );
        let changed = |fl: &Field| {
            (0..400u32)
                .flat_map(|y| (0..400u32).map(move |x| (x, y)))
                .filter(|&(x, y)| (fl.get(x, y) - p.get(x, y)).abs() > 1.0)
                .count()
        };
        // Ledges only in the cliff band and the top of the scree, a ring about 60 m wide.
        assert!(changed(l) > 250, "ledges changed {}", changed(l));
        assert!(changed(g) > 1500, "gullies changed {}", changed(g));
        for fl in [l, g] {
            assert!((ring(fl, c, 0.0).0 + 170.0).abs() < 0.5, "floor moved");
            assert_eq!(ring(fl, c, 1500.0).0, ring(p, c, 1500.0).0);
        }
        // Ledges step the upper wall (inside the crest, down to 70 m under it): on 2 m cells,
        // treads flatter than the plain wall and risers steeper.
        let fine = |extra: &[(&str, ParamValue)]| {
            let mut set = vec![
                ("radius", f(600.0)),
                ("depth", f(170.0)),
                ("rim", f(50.0)),
                ("variation", f(0.0)),
                ("wall", f(50.0)),
                ("talus", f(34.0)),
                ("x", f(50.0)),
                ("y", f(50.0)),
            ];
            set.extend_from_slice(extra);
            cook_outputs(&Crater, 700, 1400.0, &set)[0]
                .field()
                .unwrap()
                .clone()
        };
        let (fp, fl) = (fine(&[]), fine(&[("ledges", f(15.0))]));
        let mid = [700.0, 700.0];
        let slope = |g: &Field, x: u32, y: u32| {
            let gx = (g.get(x + 1, y) - g.get(x - 1, y)) / 4.0;
            let gy = (g.get(x, y + 1) - g.get(x, y - 1)) / 4.0;
            gx.hypot(gy)
        };
        let upper: Vec<(u32, u32)> = (1..699u32)
            .flat_map(|y| (1..699u32).map(move |x| (x, y)))
            .filter(|&(x, y)| {
                let q = fp.extent.world_at(x, y, 700, 700);
                (q[0] - mid[0]).hypot(q[1] - mid[1]) < 595.0
                    && (-20.0..40.0).contains(&fp.get(x, y))
            })
            .collect();
        let flatter = upper
            .iter()
            .filter(|&&(x, y)| slope(&fl, x, y) < 0.7 * slope(&fp, x, y));
        let steeper = upper
            .iter()
            .filter(|&&(x, y)| slope(&fl, x, y) > 1.3 * slope(&fp, x, y));
        let (a, b) = (flatter.count(), steeper.count());
        assert!(
            a > 300 && b > 300,
            "{a} flatter, {b} steeper of {}",
            upper.len()
        );
    }

    /// Ejecta blocks stand on the ground round the rim, more near it, none past two radii;
    /// the Bedrock output bends the beds up into the rim; the Floor mask marks the level floor.
    #[test]
    fn blocks_bedrock_and_floor_outputs() {
        let c = [2000.0, 2000.0];
        let none = fresh(&[]);
        let strewn = fresh(&[("blocks", f(30.0))]);
        let (a, b) = (none[0].field().unwrap(), strewn[0].field().unwrap());
        let lift = |r0: f32, r1: f32| {
            (0..400u32)
                .flat_map(|y| (0..400u32).map(move |x| (x, y)))
                .filter(|&(x, y)| {
                    let q = a.extent.world_at(x, y, 400, 400);
                    let r = (q[0] - c[0]).hypot(q[1] - c[1]);
                    (r0..r1).contains(&r)
                })
                .filter(|&(x, y)| b.get(x, y) - a.get(x, y) > 3.0)
                .count()
        };
        assert!(
            lift(600.0, 800.0) > 20,
            "{} block cells near the rim",
            lift(600.0, 800.0)
        );
        assert!(lift(600.0, 800.0) > 2 * lift(800.0, 1000.0));
        assert_eq!(lift(1350.0, 1950.0), 0);
        assert!(b.data.iter().zip(&a.data).all(|(p, q)| p >= q));
        let (bed, floor) = (none[3].field().unwrap(), none[4].field().unwrap());
        // The crest stands 50 m up, of which 60 % is bedrock bent up: the beds there lie
        // 30 m lower than the ground; far out and on the floor they are not lifted.
        assert!((ring(a, c, 600.0).0 - ring(bed, c, 600.0).0 - 30.0).abs() < 2.0);
        assert!((ring(bed, c, 1800.0).0 - ring(a, c, 1800.0).0).abs() < 1e-3);
        assert!((ring(bed, c, 0.0).0 - ring(a, c, 0.0).0).abs() < 1e-3);
        assert!(ring(floor, c, 0.0).0 > 0.5 && ring(floor, c, 500.0).0 == 0.0);
        assert!(ring(floor, c, 900.0).0 == 0.0);
    }

    #[test]
    fn squareness_squares_the_outline_along_the_joints() {
        let round = cook_caldera(&caldera(&[("wall", f(0.0))]), None);
        let zero = cook_caldera(&caldera(&[("wall", f(0.0)), ("squareness", f(0.0))]), None);
        assert_eq!(round.data, zero.data);
        let square = cook_caldera(
            &caldera(&[
                ("wall", f(0.0)),
                ("squareness", f(1.0)),
                ("joint_angle", f(0.0)),
            ]),
            None,
        );
        // Corners (45°) lie out past 800 m, sides (0°) inside it.
        assert!(ray_point(&square, 45.0, 830.0) < -1.0);
        assert_eq!(ray_point(&square, 0.0, 830.0), 0.0);
        let turned = cook_caldera(
            &caldera(&[
                ("wall", f(0.0)),
                ("squareness", f(1.0)),
                ("joint_angle", f(45.0)),
            ]),
            None,
        );
        assert!(ray_point(&turned, 0.0, 830.0) < -1.0);
        assert_eq!(ray_point(&turned, 45.0, 830.0), 0.0);
    }

    /// The Ejecta mask is 0 everywhere without a blanket; with one it is 0..1, highest just
    /// outside the rim, fading out by three radii, and covers the scree and floor at half.
    #[test]
    fn the_ejecta_mask_marks_the_blanket_and_the_fallen_rock() {
        let cancel = CancelToken::new();
        let ctx = CookCtx {
            w: 400,
            h: 400,
            extent: Extent::square(4000.0),
            cancel: &cancel,
            backend: None,
            project_dir: None,
        };
        let cook = |ejecta: f32| {
            let mut p = Crater.schema().default_params();
            for (k, v) in caldera(&[("ejecta", f(ejecta)), ("radius", f(500.0))]) {
                p.insert(k.as_str().into(), v);
            }
            let out = Crater.cook(&ctx, &[None], &p).unwrap();
            (*out[2].field().unwrap()).clone()
        };
        assert!(cook(0.0).data.iter().all(|&v| v == 0.0));
        let m = cook(40.0);
        assert!(m.data.iter().all(|&v| (0.0..=1.0).contains(&v)));
        let near = (0..8)
            .map(|k| ray_point(&m, k as f32 * 45.0, 560.0))
            .sum::<f32>()
            / 8.0;
        let far = (0..8)
            .map(|k| ray_point(&m, k as f32 * 45.0, 1100.0))
            .sum::<f32>()
            / 8.0;
        assert!(near > 0.3 && far < 0.5 * near, "near {near}, far {far}");
        assert_eq!(ray_point(&m, 0.0, 1450.0), 0.0);
        assert!((ray_point(&m, 0.0, 0.0) - CRATER_FALLEN_SHARE).abs() < 1e-3);
    }

    /// Sunk into a sloping dome through Ground, a caldera has a level floor `depth` below the
    /// mean height of its crest, only takes rock away, and leaves the land outside untouched.
    #[test]
    fn a_caldera_sinks_into_its_ground_with_a_level_floor() {
        let xy = |k: usize| ((k % 400) as f32 * 10.0 + 5.0, (k / 400) as f32 * 10.0 + 5.0);
        let ground = Field::from_fn(400, 400, Extent::square(4000.0), |i, j| {
            let (x, y) = (i as f32 * 10.0 + 5.0, j as f32 * 10.0 + 5.0);
            let d2 = ((x - 2000.0).powi(2) + (y - 2000.0).powi(2)) / 1500.0f32.powi(2);
            500.0 + 0.05 * (x - 2000.0) + 100.0 * (1.0 - d2).max(0.0)
        });
        let set = caldera(&[("flare", f(300.0)), ("bench", f(150.0))]);
        let out = cook_caldera(&set, Some(ground.clone()));
        let crest = ring(&ground, [2000.0, 2000.0], 800.0).0;
        let (lo, hi) = (0..out.data.len())
            .filter(|&k| {
                let (x, y) = xy(k);
                (x - 2000.0).hypot(y - 2000.0) < 300.0
            })
            .map(|k| out.data[k])
            .fold((f32::INFINITY, f32::NEG_INFINITY), |(a, b), v| {
                (a.min(v), b.max(v))
            });
        assert!(hi - lo < 1e-3, "floor {lo}..{hi}");
        assert!(
            (lo - (crest - 180.0)).abs() < 2.0,
            "floor {lo}, crest {crest}"
        );
        for (k, (&o, &g)) in out.data.iter().zip(&ground.data).enumerate() {
            let (x, y) = xy(k);
            assert!(o <= g + 1e-3, "{o} over the ground {g}");
            if (x - 2000.0).hypot(y - 2000.0) > 820.0 {
                assert_eq!(o.to_bits(), g.to_bits(), "outside at ({x}, {y})");
            }
        }
        // The uphill wall is taller than the downhill one: each hangs from its own crest.
        let wall = |deg: f32| ray_point(&out, deg, 790.0) - lo;
        assert!(wall(0.0) > wall(180.0) + 50.0);
    }
}

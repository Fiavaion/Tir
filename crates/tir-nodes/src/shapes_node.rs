//! The Shapes node (Phase D): simple shapes (spheres, cones, boxes, cylinders, wedges, rings)
//! laid on the ground wired into it, as a starting point for erosion and the rest of a graph.
//!
//! The shapes are a list of numbers in world metres ([`tir_core::shapes`]), placed in the 3D
//! view. Each one is laid in list order on the result so far: its profile over its footprint,
//! faded in over a soft edge inside the footprint that is never sharper than about 2.5 cells,
//! and met with the ground by its mode (Add, Raise to, Lower to, Flatten). Irregularity bends
//! the outline and roughens the profile with gradient noise anchored to the world and seeded
//! by the shape's own seed, so every cell depends only on its world position, its own ground
//! height and the list: a tile cooks the same as that part of the whole map.

use crate::noise::gradient;
use crate::shapes::node;
use crate::util::*;
use tir_core::hash::hash_u32;
use tir_core::{
    CookCtx, CookError, DataKind, Extent, Field, NodeImpl, NodeSchema, ParamSchema, ParamValue,
    Params, PinSchema, Registry, SHAPES_PARAM, Shape, ShapeMode, Value,
};

/// The Shapes node's type id.
pub const SHAPES: &str = "shapes";

/// The narrowest soft edge, in cells: an edge is never sharper than this.
pub const MIN_EDGE_CELLS: f32 = 2.5;
/// How far irregularity bends the outline, as a share of the smaller half axis (at 1).
const WARP_SHARE: f32 = 0.15;
/// How much irregularity roughens the profile (at 1): up and down by this share.
const BUMP_SHARE: f32 = 0.2;
/// The bumps are this many times smaller than the bends.
const BUMP_FREQUENCY: f32 = 4.0;

/// Salts for a shape's three noise streams (two bends and the bumps).
const SALT_WARP_X: u32 = 0x5348_5758;
const SALT_WARP_Y: u32 = 0x5348_5759;
const SALT_BUMP: u32 = 0x5348_4250;

pub fn register(r: &mut Registry) {
    r.register(ShapesNode);
}

node!(
    ShapesNode,
    NodeSchema::new(
        SHAPES,
        "Shapes",
        "Generate",
        "Lays simple shapes (spheres, cones, boxes, cylinders, wedges, rings) on the ground wired into it, for erosion and the rest of the graph to work on. Place and size them in the 3D view."
    )
    .beginner()
    .synonyms(&[
        "primitives",
        "sphere",
        "cone",
        "box",
        "cylinder",
        "wedge",
        "ring",
        "block",
        "blob",
        "base shape",
        "start shape"
    ])
    .input(PinSchema::optional("height", DataKind::Height))
    .output(PinSchema::new("height", DataKind::Height))
    .param(
        ParamSchema::shapes(
            SHAPES_PARAM,
            "Shapes",
            "The shapes you have placed, kept as numbers in metres so they stay sharp at any size."
        )
        .key()
    ),
    |ctx, inputs, p| {
        let shapes = p
            .get(SHAPES_PARAM)
            .and_then(ParamValue::shapes)
            .map_or(&[][..], |l| l.0.as_slice());
        let ground = opt_field(inputs, 0).map(|f| fit(ctx, f));
        Ok(vec![height(lay(
            shapes,
            ground.as_ref(),
            ctx.w,
            ctx.h,
            ctx.extent,
        ))])
    }
);

/// Lay `shapes` in order on `ground` (flat at 0 m when there is none) over `extent` at
/// `w` × `h`, as the node does.
pub fn lay(shapes: &[Shape], ground: Option<&Field>, w: u32, h: u32, extent: Extent) -> Field {
    let cell = (extent.size_m[0] / w.max(1) as f32).max(extent.size_m[1] / h.max(1) as f32);
    let laid: Vec<Laid> = shapes.iter().map(|s| Laid::new(*s, cell)).collect();
    Field::from_fn(w, h, extent, |x, y| {
        let p = extent.world_at(x, y, w, h);
        let b = ground.map_or(0.0, |g| g.get(x, y));
        laid.iter().fold(b, |b, s| s.apply(p, b))
    })
}

/// One shape ready to lay: the shape and what follows from it and the cell size.
struct Laid {
    s: Shape,
    /// Soft edge width, metres.
    edge_m: f32,
    /// Farther than this from the centre (squared, metres²) the shape changes nothing.
    reach2: f32,
    /// Bend amplitude, metres (0 when the shape is exact).
    warp_m: f32,
    /// One over the bends' scale, per metre.
    inv_scale: f32,
    seeds: [u32; 3],
}

impl Laid {
    fn new(s: Shape, cell_m: f32) -> Self {
        let [a, b] = s.half_axes();
        let small = a.min(b).max(1e-3);
        let irr = s.irregularity.clamp(0.0, 1.0);
        let warp_m = irr * WARP_SHARE * small;
        // The footprint lies within `hypot(a, b)` of the centre (a box's corners reach that far;
        // a round bound cut them off). Gradient noise stays within about ±0.71, so the bend
        // moves a point by less than the amplitude; twice it is a safe margin.
        let reach = a.hypot(b) + 2.0 * warp_m + 1.0;
        Laid {
            s,
            edge_m: s.edge_m.max(MIN_EDGE_CELLS * cell_m),
            reach2: reach * reach,
            warp_m,
            inv_scale: 1.0 / small,
            seeds: [SALT_WARP_X, SALT_WARP_Y, SALT_BUMP].map(|k| hash_u32(s.seed ^ k)),
        }
    }

    /// The height at world point `p` once this shape is laid on ground height `b`.
    fn apply(&self, p: [f32; 2], b: f32) -> f32 {
        let s = &self.s;
        let (dx, dy) = (p[0] - s.pos[0], p[1] - s.pos[1]);
        if dx * dx + dy * dy > self.reach2 {
            return b;
        }
        let irr = s.irregularity;
        let (q, bump) = if irr > 0.0 {
            let (nx, ny) = (p[0] * self.inv_scale, p[1] * self.inv_scale);
            let wx = self.warp_m * gradient(nx, ny, self.seeds[0]);
            let wy = self.warp_m * gradient(nx, ny, self.seeds[1]);
            let n = gradient(BUMP_FREQUENCY * nx, BUMP_FREQUENCY * ny, self.seeds[2]);
            ([p[0] + wx, p[1] + wy], 1.0 + irr * BUMP_SHARE * n)
        } else {
            (p, 1.0)
        };
        let uv = s.local(q);
        let d = s.edge_distance_m(uv);
        if d >= 0.0 {
            return b;
        }
        let w = smoothstep(0.0, 1.0, -d / self.edge_m);
        let raw = s.profile(uv);
        let prof = raw * bump;
        let lerp = |to: f32| b + (to - b) * w;
        match s.mode {
            // The lower of the profile and the edge ramp, not their product: a profile that
            // already falls to 0 at the edge (cone, wedge, ring) keeps its own slope, where the
            // product made a steeper band round its foot.
            ShapeMode::Add => b + s.height_m * raw.min(w) * bump,
            ShapeMode::Raise => lerp(b.max(s.foot_m + s.height_m * prof)),
            ShapeMode::Lower => lerp(b.min(s.foot_m + s.height_m * prof)),
            ShapeMode::Flatten => lerp(s.foot_m + s.height_m * prof),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::{CancelToken, ShapeKind, ShapeList};

    /// 8 km at 20 m cells; a cell centre sits on (4010, 4010).
    const N: u32 = 400;
    const MAP: Extent = Extent::square(8000.0);
    const C: [f32; 2] = [4010.0, 4010.0];

    fn exact(kind: ShapeKind) -> Shape {
        Shape {
            irregularity: 0.0,
            edge_m: 0.0,
            ..Shape::default_at(kind, C, 0.0, 3)
        }
    }

    fn at(f: &Field, p: [f32; 2]) -> f32 {
        let cell = MAP.size_m[0] / N as f32;
        f.get((p[0] / cell) as u32, (p[1] / cell) as u32)
    }

    fn flat(z: f32) -> Field {
        Field::from_fn(N, N, MAP, |_, _| z)
    }

    #[test]
    fn a_box_reaches_its_corners() {
        // Deep inside each corner of a square box (beyond the round bound of its half-width)
        // the box stands at full height.
        let bx = Shape {
            form: 0.0,
            ..exact(ShapeKind::Box)
        };
        let f = lay(&[bx], None, N, N, MAP);
        let [a, b] = bx.half_axes();
        for (sx, sy) in [(1.0, 1.0), (-1.0, 1.0), (1.0, -1.0), (-1.0, -1.0)] {
            let p = [C[0] + sx * 0.9 * a, C[1] + sy * 0.9 * b];
            assert_eq!(at(&f, p), bx.height_m, "corner {sx},{sy}");
        }
    }

    #[test]
    fn the_soft_edge_keeps_a_cone_s_flank_down_to_its_foot() {
        // A cone 2000 m across and 600 m high falls 0.6 m per metre. A linear flank cannot be
        // softened inside its footprint without some steeper fall at the very foot, but that
        // must stay within a cell or two (multiplying by the edge ramp made a 200 m band about
        // 1.7 times as steep as the flank).
        let cone = Shape {
            form: 0.0,
            irregularity: 0.0,
            ..Shape::default_at(ShapeKind::Cone, C, 0.0, 3)
        };
        assert_eq!(cone.edge_m, 200.0);
        let f = lay(&[cone], None, N, N, MAP);
        let cell = MAP.size_m[0] / N as f32;
        let flank = cone.height_m / (cone.width_m / 2.0);
        let steeper = (0..(1100.0 / cell) as u32)
            .filter(|&i| {
                let x = C[0] + i as f32 * cell;
                (at(&f, [x, C[1]]) - at(&f, [x + cell, C[1]])) / cell > flank * 1.01
            })
            .count();
        assert!(steeper <= 2, "{steeper} cells fall faster than the flank");
    }

    #[test]
    fn each_kind_peaks_at_its_height_and_stays_on_its_footprint() {
        for kind in ShapeKind::ALL {
            let s = exact(kind);
            let f = lay(&[s], None, N, N, MAP);
            let (lo, hi) = f.min_max();
            let want = match kind {
                // The crater's rim is 1 - form of the cone's height.
                ShapeKind::Cone => 600.0 * (1.0 - s.form),
                _ => 600.0,
            };
            assert!(lo == 0.0, "{kind:?}: {lo}");
            assert!(
                (hi - want).abs() < 0.02 * want,
                "{kind:?}: peak {hi}, want {want}"
            );
            for y in 0..N {
                for x in 0..N {
                    let p = MAP.world_at(x, y, N, N);
                    if !s.contains(p) {
                        assert_eq!(f.get(x, y), 0.0, "{kind:?} off its footprint at {p:?}");
                    }
                }
            }
            let centre = at(&f, C);
            match kind {
                ShapeKind::Ring => assert_eq!(centre, 0.0, "a ring's floor is flat"),
                ShapeKind::Cone => {
                    let rim = 600.0 * (1.0 - s.form);
                    assert!((centre - 0.6 * rim).abs() < 1.0, "crater floor {centre}");
                }
                _ => assert!((centre - 600.0).abs() < 0.01, "{kind:?} centre {centre}"),
            }
        }
        // Without a crater a cone comes to a point.
        let cone = Shape {
            form: 0.0,
            ..exact(ShapeKind::Cone)
        };
        let f = lay(&[cone], None, N, N, MAP);
        assert!((at(&f, C) - 600.0).abs() < 0.01);
        let half = at(&f, [C[0] + 500.0, C[1]]);
        assert!((half - 300.0).abs() < 1.0, "half way down: {half}");
    }

    #[test]
    fn size_and_turn_set_the_footprint() {
        let s = Shape {
            length_m: 4000.0,
            width_m: 1000.0,
            turn_deg: 90.0,
            ..exact(ShapeKind::Box)
        };
        let f = lay(&[s], None, N, N, MAP);
        // Turned to the east, the box is 4 km east-west and 1 km north-south.
        assert_eq!(at(&f, [C[0] + 1900.0, C[1]]), 600.0);
        assert_eq!(at(&f, [C[0] - 1900.0, C[1]]), 600.0);
        assert_eq!(at(&f, [C[0], C[1] + 600.0]), 0.0);
        assert_eq!(at(&f, [C[0] + 2100.0, C[1]]), 0.0);
    }

    #[test]
    fn each_mode_meets_the_ground_its_own_way() {
        let ground = flat(100.0);
        let cook = |mode: ShapeMode, foot_m: f32| {
            let s = Shape {
                mode,
                foot_m,
                height_m: 300.0,
                ..exact(ShapeKind::Cylinder)
            };
            at(&lay(&[s], Some(&ground), N, N, MAP), C)
        };
        assert_eq!(cook(ShapeMode::Add, 5000.0), 400.0, "Add ignores the foot");
        assert_eq!(cook(ShapeMode::Raise, 200.0), 500.0);
        assert_eq!(cook(ShapeMode::Raise, -500.0), 100.0, "never lowers");
        assert_eq!(cook(ShapeMode::Lower, -500.0), -200.0);
        assert_eq!(cook(ShapeMode::Lower, 200.0), 100.0, "never raises");
        assert_eq!(cook(ShapeMode::Flatten, -500.0), -200.0);
        assert_eq!(cook(ShapeMode::Flatten, 200.0), 500.0);
        // Off the footprint every mode leaves the ground alone.
        for mode in ShapeMode::ALL {
            let s = Shape {
                mode,
                foot_m: 900.0,
                ..exact(ShapeKind::Cylinder)
            };
            let f = lay(&[s], Some(&ground), N, N, MAP);
            assert_eq!(at(&f, [500.0, 500.0]), 100.0, "{mode:?}");
        }
    }

    #[test]
    fn shapes_are_laid_in_order_and_a_negative_height_digs() {
        let pit = Shape {
            height_m: -300.0,
            ..exact(ShapeKind::Cylinder)
        };
        let f = lay(&[pit], Some(&flat(50.0)), N, N, MAP);
        assert_eq!(at(&f, C), -250.0);
        assert!(f.min_max().0 < 0.0);
        // A Flatten after an Add levels it; the other way round the Add sits on the level.
        let add = exact(ShapeKind::Cylinder);
        let level = Shape {
            mode: ShapeMode::Flatten,
            foot_m: 50.0,
            height_m: 0.0,
            ..exact(ShapeKind::Cylinder)
        };
        assert_eq!(at(&lay(&[add, level], None, N, N, MAP), C), 50.0);
        assert_eq!(at(&lay(&[level, add], None, N, N, MAP), C), 650.0);
    }

    #[test]
    fn without_irregularity_a_shape_is_exact_and_mirror_symmetric() {
        let (n, e) = (401, Extent::square(8020.0));
        // Cell 200's centre is at 4010 m, so cells 200 ± k mirror each other.
        let mid = [4010.0, 4010.0];
        for kind in ShapeKind::ALL {
            let s = Shape {
                pos: mid,
                length_m: 3000.0,
                edge_m: 300.0,
                ..exact(kind)
            };
            let f = lay(&[s], None, n, n, e);
            for y in 0..n {
                for x in 0..n {
                    let v = f.get(x, y);
                    for m in [f.get(n - 1 - x, y), f.get(x, n - 1 - y)] {
                        assert!((v - m).abs() < 1e-2, "{kind:?} at ({x}, {y}): {v} vs {m}");
                    }
                }
            }
            // Irregularity breaks the symmetry.
            let rough = Shape {
                irregularity: 0.5,
                ..s
            };
            let g = lay(&[rough], None, n, n, e);
            assert!(
                (0..n).any(|x| (g.get(x, 200) - g.get(n - 1 - x, 200)).abs() > 1.0),
                "{kind:?}"
            );
        }
    }

    #[test]
    fn the_soft_edge_is_never_sharper_than_about_two_and_a_half_cells() {
        // A cylinder with no edge of its own: along the row through its centre, the cells
        // between ground and top span the minimum edge.
        let partial = |cells: u32, edge_m: f32| {
            let e = Extent::square(8000.0);
            let s = Shape {
                pos: e.world_at(cells / 2, cells / 2, cells, cells),
                edge_m,
                ..exact(ShapeKind::Cylinder)
            };
            let f = lay(&[s], None, cells, cells, e);
            (0..cells / 2)
                .filter(|&x| {
                    let v = f.get(x, cells / 2);
                    v > 0.0 && v < 600.0
                })
                .count()
        };
        for cells in [100, 400, 1600] {
            let k = partial(cells, 0.0);
            assert!((2..=3).contains(&k), "{cells} cells: {k} on the edge");
        }
        // A wider edge of its own is kept: 1000 m at 20 m cells is about 50 cells.
        let k = partial(400, 1000.0);
        assert!((48..=51).contains(&k), "{k}");
    }

    #[test]
    fn a_tile_cooks_the_same_as_that_part_of_the_whole_map() {
        let shapes: Vec<Shape> = ShapeKind::ALL
            .into_iter()
            .enumerate()
            .map(|(i, kind)| Shape {
                turn_deg: 25.0 * i as f32,
                irregularity: 0.6,
                ..Shape::default_at(
                    kind,
                    [900.0 + 500.0 * i as f32, 1300.0 + 300.0 * i as f32],
                    40.0,
                    i as u32,
                )
            })
            .collect();
        let ground = Field::from_fn(512, 512, Extent::square(4096.0), |x, y| {
            (x as f32 * 0.37).sin() * 30.0 + y as f32
        });
        let whole = lay(&shapes, Some(&ground), 512, 512, Extent::square(4096.0));
        let tile = Extent {
            origin_m: [1024.0, 1536.0],
            size_m: [2048.0, 2048.0],
        };
        let part_ground = Field::from_fn(256, 256, tile, |x, y| ground.get(x + 128, y + 192));
        let part = lay(&shapes, Some(&part_ground), 256, 256, tile);
        for y in 0..256 {
            for x in 0..256 {
                assert_eq!(part.get(x, y), whole.get(x + 128, y + 192), "({x}, {y})");
            }
        }
    }

    #[test]
    fn the_node_is_deterministic_at_any_thread_count_and_each_seed_differs() {
        let shapes = ShapeList::new(vec![
            Shape::default_at(ShapeKind::Sphere, [3000.0, 3500.0], 0.0, 1),
            Shape::default_at(ShapeKind::Ring, [5000.0, 4500.0], 0.0, 2),
        ]);
        let cancel = CancelToken::new();
        let ctx = CookCtx {
            w: 256,
            h: 256,
            extent: MAP,
            cancel: &cancel,
            backend: None,
            project_dir: None,
        };
        let cook = |list: &ShapeList| {
            let p = Params::from([(SHAPES_PARAM.into(), ParamValue::Shapes(list.clone()))]);
            let v = ShapesNode.cook(&ctx, &[None], &p).unwrap();
            let bits: Vec<u32> = v[0]
                .field()
                .unwrap()
                .data
                .iter()
                .map(|x| x.to_bits())
                .collect();
            bits
        };
        let a = cook(&shapes);
        assert_eq!(a, cook(&shapes));
        let one = rayon::ThreadPoolBuilder::new()
            .num_threads(1)
            .build()
            .unwrap()
            .install(|| lay(&shapes.0, None, 256, 256, MAP));
        assert_eq!(a, one.data.iter().map(|x| x.to_bits()).collect::<Vec<_>>());
        let mut reseeded = (*shapes.0).clone();
        reseeded[0].seed = 9;
        assert_ne!(a, cook(&ShapeList::new(reseeded)));
        // No shapes and no ground: flat at 0 m.
        assert!(cook(&ShapeList::default()).iter().all(|&b| b == 0));
    }
}

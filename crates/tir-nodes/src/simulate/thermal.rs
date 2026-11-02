//! Thermal (talus) erosion after Musgrave, Kolb & Mace (SIGGRAPH 1989): material above the
//! angle of repose slides to lower neighbours. Gather formulation so it is deterministic and
//! parallel: each cell computes what it loses and what each neighbour sends it.

use crate::shapes::node;
use crate::simulate::steps_for_age;
use crate::util::*;
use rayon::prelude::*;
use tir_core::{
    CookCtx, CookError, DataKind, Field, NodeImpl, NodeSchema, ParamSchema, Params, PinSchema,
    Unit, Value,
};

const NB: [(i64, i64, f32); 8] = [
    (1, 0, 1.0),
    (-1, 0, 1.0),
    (0, 1, 1.0),
    (0, -1, 1.0),
    (1, 1, std::f32::consts::SQRT_2),
    (-1, 1, std::f32::consts::SQRT_2),
    (1, -1, std::f32::consts::SQRT_2),
    (-1, -1, std::f32::consts::SQRT_2),
];

/// Index of the neighbour direction opposite to `NB[i]` (the diagonals are not `i ^ 1`).
const OPPOSITE: [usize; 8] = [1, 0, 3, 2, 7, 6, 5, 4];

/// One thermal step. `talus` is tan(angle) × metres per pixel, i.e. the height drop per cell at
/// the angle of repose. `rate` is the share of the excess moved per step.
pub fn thermal_step(h: &Field, talus: f32, rate: f32, hardness: Option<&Field>) -> Field {
    let (w, hh) = (h.w as i64, h.h as i64);
    // Outflow of cell (x,y): total sent and the per-neighbour share.
    let send = |x: i64, y: i64| -> ([f32; 8], f32) {
        let c = h.get(x as u32, y as u32);
        let mut excess = [0.0f32; 8];
        let mut total = 0.0;
        let mut maxd = 0.0f32;
        for (i, (dx, dy, dist)) in NB.iter().enumerate() {
            let (nx, ny) = (x + dx, y + dy);
            if nx < 0 || ny < 0 || nx >= w || ny >= hh {
                continue;
            }
            let d = c - h.get(nx as u32, ny as u32) - talus * dist;
            if d > 0.0 {
                excess[i] = d;
                total += d;
                maxd = maxd.max(d);
            }
        }
        if total <= 0.0 {
            return ([0.0; 8], 0.0);
        }
        let hard = hardness
            .map(|m| 1.0 - m.get(x as u32, y as u32))
            .unwrap_or(1.0);
        let amount = maxd * 0.5 * rate * hard;
        let mut out = [0.0f32; 8];
        for i in 0..8 {
            out[i] = amount * excess[i] / total;
        }
        (out, amount)
    };
    let mut out = h.clone();
    out.data
        .par_chunks_mut(h.w as usize)
        .enumerate()
        .for_each(|(y, row)| {
            for (x, v) in row.iter_mut().enumerate() {
                let (xi, yi) = (x as i64, y as i64);
                let (_, lost) = send(xi, yi);
                let mut gained = 0.0;
                for (i, (dx, dy, _)) in NB.iter().enumerate() {
                    let (nx, ny) = (xi + dx, yi + dy);
                    if nx < 0 || ny < 0 || nx >= w || ny >= hh {
                        continue;
                    }
                    // Neighbour n sends to us through its opposite direction index.
                    let (s, _) = send(nx, ny);
                    let opposite = OPPOSITE[i];
                    gained += s[opposite];
                }
                *v = *v - lost + gained;
            }
        });
    out
}

node!(
    ThermalErode,
    NodeSchema::new(
        "thermal_erode",
        "Thermal Erode",
        "Simulate",
        "Loose rock slides down steep slopes until they settle at a natural angle, forming scree."
    )
    .beginner()
    .synonyms(&[
        "talus", "scree", "slide", "slope", "crumble", "weather", "cliff"
    ])
    .input(PinSchema::new("height", DataKind::Height))
    .input(PinSchema::optional("hardness", DataKind::Mask))
    .effect_mask()
    .output(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("scree", DataKind::Mask).change())
    .param(
        ParamSchema::float(
            "angle",
            "Repose angle",
            "Slopes steeper than this crumble. Sand rests near 30°, rock nearer 45°.",
            Unit::Degrees,
            5.0,
            85.0,
            35.0
        )
        .key()
    )
    .param(
        ParamSchema::float(
            "age",
            "Age",
            "How long the weathering has been going on.",
            Unit::Years,
            0.0,
            20000.0,
            500.0
        )
        .key()
        .log()
    )
    .param(ParamSchema::float(
        "rate",
        "Rate",
        "How readily material moves each step.",
        Unit::Ratio,
        0.05,
        1.0,
        0.5
    ))
    .reach(2000.0)
    .approximate(),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        let hardness = opt_field(inputs, 1);
        let talus = p_f32(p, "angle").to_radians().tan() * ctx.metres_per_px();
        let steps = steps_for_age(p_f32(p, "age"), 10.0, ctx.w);
        let rate = p_f32(p, "rate");
        let h = match crate::gpu::thermal(ctx, src, talus, rate, steps, hardness.map(|v| &**v)) {
            Some(g) => g,
            None => {
                // No GPU, GPU refused (e.g. buffer too large) or cancelled: CPU reference.
                ctx.cancel.check()?;
                let mut h = (**src).clone();
                for _ in 0..steps {
                    ctx.cancel.check()?;
                    h = thermal_step(&h, talus, rate, hardness.map(|v| &**v));
                }
                h
            }
        };
        ctx.cancel.check()?;
        let deposits = zip(&h, src, |a, b| (a - b).max(0.0));
        let (_, mx) = deposits.min_max();
        let scree = deposits.map(move |v| {
            if mx > 0.0 {
                (v / mx).clamp(0.0, 1.0)
            } else {
                0.0
            }
        });
        Ok(vec![height(h), mask(scree)])
    }
);

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::Extent;

    #[test]
    fn thermal_conserves_mass_and_flattens_a_spike() {
        let e = Extent::square(32.0);
        let mut h = Field::new(32, 32, e);
        h.set(16, 16, 100.0);
        let total: f32 = h.data.iter().sum();
        let mut cur = h.clone();
        for _ in 0..50 {
            cur = thermal_step(&cur, 0.5, 0.5, None);
        }
        let total2: f32 = cur.data.iter().sum();
        assert!((total - total2).abs() < 1e-2, "mass {total} → {total2}");
        assert!(cur.get(16, 16) < 50.0);
        assert!(cur.get(17, 16) > 0.0);
    }

    #[test]
    fn thermal_conserves_mass_on_asymmetric_terrain() {
        let e = Extent::square(32.0);
        let h = Field::from_fn(32, 32, e, |x, y| {
            (x as f32 * 0.7).sin() * 9.0
                + (y as f32 * 0.31).cos() * 5.0
                + x as f32 * 0.4
                + if x > 20 && y < 9 { 25.0 } else { 0.0 }
        });
        let total: f32 = h.data.iter().sum();
        let mut cur = h;
        for _ in 0..50 {
            cur = thermal_step(&cur, 0.5, 0.5, None);
        }
        let total2: f32 = cur.data.iter().sum();
        assert!((total - total2).abs() < 0.05, "mass {total} → {total2}");
    }
}

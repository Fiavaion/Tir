//! Foliage Mix: layers share the ground. Layers are taken in priority order (slot 1 first);
//! each one that casts shade (a crown radius above 0) spreads its cover over its crown radius,
//! and every later layer grows only in the room left, plus the understory share under cover.

use super::{LAYER_SLOTS, slot_param, slot_pin};
use crate::shapes::node;
use crate::util::*;
use tir_core::{
    CookCtx, CookError, DataKind, Field, NodeImpl, NodeSchema, ParamSchema, Params, PinSchema,
    Unit, Value,
};

pub const FOLIAGE_MIX: &str = "foliage_mix";

/// Default crown radius per slot: conifer, broadleaf, shrubs; grass, flowers and rocks cast
/// no shade.
const CROWNS: [f32; LAYER_SLOTS] = [4.0, 5.0, 1.5, 0.0, 0.0, 0.0];

fn schema() -> NodeSchema {
    let mut s = NodeSchema::new(
        FOLIAGE_MIX,
        "Foliage Mix",
        "Foliage",
        "Lets foliage layers share the ground: layers higher in the list shade out the ones below.",
    )
    .synonyms(&[
        "competition",
        "priority",
        "canopy",
        "understory",
        "shade",
        "forest mix",
        "biome mix",
    ]);
    for i in 0..LAYER_SLOTS {
        s = s.input(PinSchema::optional(slot_pin(i), DataKind::Mask));
    }
    for i in 0..LAYER_SLOTS {
        s = s.output(PinSchema::new(slot_pin(i), DataKind::Mask));
    }
    s = s.param(
        ParamSchema::float(
            "understory",
            "Understory",
            "How much of a lower layer still grows under the cover of higher ones (0 = none).",
            Unit::Ratio,
            0.0,
            1.0,
            0.5,
        )
        .key(),
    );
    for (i, crown) in CROWNS.iter().enumerate() {
        let mut p = ParamSchema::float(
            &slot_param("crown", i),
            &format!("Layer {} crown", i + 1),
            &format!(
                "Crown radius of layer {}: how far its cover shades the layers below (0 = casts no shade).",
                i + 1
            ),
            Unit::Metres,
            0.0,
            30.0,
            *crown,
        )
        .slider(0.0, 12.0)
        .group("Crowns");
        if i < 2 {
            p = p.key();
        }
        s = s.param(p);
    }
    s.reach(60.0)
}

/// Adjusted densities for `layers` in priority order; a missing layer stays missing.
pub fn compete(
    ctx: &CookCtx,
    layers: &[Option<Field>],
    crowns_m: &[f32],
    understory: f32,
) -> Result<Vec<Option<Field>>, CookError> {
    // Ground already covered by higher layers, 0..1.
    let mut cover: Option<Field> = None;
    let mut out = Vec::with_capacity(layers.len());
    for (d, &crown) in layers.iter().zip(crowns_m) {
        ctx.cancel.check()?;
        let Some(d) = d else {
            out.push(None);
            continue;
        };
        let adjusted = match &cover {
            Some(c) => zip(d, c, |v, c| v * (1.0 - c * (1.0 - understory))),
            None => d.clone(),
        };
        if crown > 0.0 {
            let spread = gaussian_blur(&adjusted, crown * ctx.px_per_metre() / 2.0);
            cover = Some(match &cover {
                Some(c) => zip(c, &spread, |c, s| {
                    1.0 - (1.0 - c) * (1.0 - s.clamp(0.0, 1.0))
                }),
                None => spread.map(|s| s.clamp(0.0, 1.0)),
            });
        }
        out.push(Some(adjusted));
    }
    Ok(out)
}

fn crowns(p: &Params) -> Vec<f32> {
    (0..LAYER_SLOTS)
        .map(|i| p_f32(p, &slot_param("crown", i)))
        .collect()
}

node!(FoliageMix, schema(), |ctx, inputs, p| {
    let layers: Vec<Option<Field>> = (0..LAYER_SLOTS)
        .map(|i| opt_field(inputs, i).map(|f| fit(ctx, f)))
        .collect();
    let mixed = compete(ctx, &layers, &crowns(p), p_f32(p, "understory"))?;
    Ok(mixed
        .into_iter()
        .map(|f| mask(f.unwrap_or_else(|| Field::new(ctx.w, ctx.h, ctx.extent))))
        .collect())
});

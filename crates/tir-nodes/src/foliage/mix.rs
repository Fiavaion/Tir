//! Foliage Mix: layers share the ground. Layers are taken in priority order (slot 1 first);
//! each one that casts shade (a crown radius above 0) spreads its cover over its crown radius,
//! and every later layer grows only in the room left, plus its shade-tolerant share under cover.

use super::{LAYER_SLOTS, slot_param, slot_pin};
use crate::shapes::node;
use crate::util::*;
use tir_core::{
    CookCtx, CookError, DataKind, Field, NodeImpl, NodeSchema, ParamSchema, ParamValue, Params,
    PinSchema, Unit, Value,
};

pub const FOLIAGE_MIX: &str = "foliage_mix";

/// Default crown radius per slot: conifer, broadleaf, shrubs; grass, flowers and rocks cast
/// no shade.
const CROWNS: [f32; LAYER_SLOTS] = [4.0, 5.0, 1.5, 0.0, 0.0, 0.0];
/// Default shade tolerance per slot (0 = needs open sky, 1 = ignores shade). Broadleaf and
/// shrubs grow partly under conifers, grass and flowers thin out in deep shade, rocks do not care.
const SHADES: [f32; LAYER_SLOTS] = [0.3, 0.4, 0.5, 0.4, 0.3, 1.0];

/// The single "understory" setting of the first version, before each layer had its own.
const OLD_UNDERSTORY: &str = "understory";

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
    for (i, shade) in SHADES.iter().enumerate() {
        let mut p = ParamSchema::float(
            &slot_param("shade", i),
            &format!("Layer {} shade", i + 1),
            &format!(
                "How much of layer {} still grows under the cover of higher layers (0 = needs open sky, 1 = ignores shade).",
                i + 1
            ),
            Unit::Ratio,
            0.0,
            1.0,
            *shade,
        )
        .group("Shade");
        if i == 3 {
            p = p.key();
        }
        s = s.param(p);
    }
    s.reach(60.0).migrate(migrate_understory)
}

/// A Mix saved with the one "understory" share gives it to every layer.
fn migrate_understory(old: &Params) -> Params {
    let mut p = old.clone();
    let Some(u) = p.remove(OLD_UNDERSTORY) else {
        return p;
    };
    if (0..LAYER_SLOTS).any(|i| p.contains_key(&slot_param("shade", i))) {
        return p;
    }
    for i in 0..LAYER_SLOTS {
        p.insert(slot_param("shade", i), ParamValue::Float(u.as_f32()));
    }
    p
}

/// Adjusted densities for `layers` in priority order; a missing layer stays missing.
/// `shade[i]` is layer `i`'s share that still grows under full cover.
pub fn compete(
    ctx: &CookCtx,
    layers: &[Option<Field>],
    crowns_m: &[f32],
    shade: &[f32],
) -> Result<Vec<Option<Field>>, CookError> {
    // Ground already covered by higher layers, 0..1.
    let mut cover: Option<Field> = None;
    let mut out = Vec::with_capacity(layers.len());
    for ((d, &crown), &tolerance) in layers.iter().zip(crowns_m).zip(shade) {
        ctx.cancel.check()?;
        let Some(d) = d else {
            out.push(None);
            continue;
        };
        let adjusted = match &cover {
            Some(c) => zip(d, c, |v, c| v * (1.0 - c * (1.0 - tolerance))),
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

fn per_slot(p: &Params, prefix: &str) -> Vec<f32> {
    (0..LAYER_SLOTS)
        .map(|i| p_f32(p, &slot_param(prefix, i)))
        .collect()
}

node!(FoliageMix, schema(), |ctx, inputs, p| {
    let layers: Vec<Option<Field>> = (0..LAYER_SLOTS)
        .map(|i| opt_field(inputs, i).map(|f| fit(ctx, f)))
        .collect();
    let mixed = compete(ctx, &layers, &per_slot(p, "crown"), &per_slot(p, "shade"))?;
    Ok(mixed
        .into_iter()
        .map(|f| mask(f.unwrap_or_else(|| Field::new(ctx.w, ctx.h, ctx.extent))))
        .collect())
});

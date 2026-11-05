//! Combine nodes.

use crate::shapes::node;
use crate::util::*;
use tir_core::{
    CookCtx, CookError, DataKind, NodeImpl, NodeSchema, ParamSchema, Params, PinSchema, Registry,
    Unit, Value,
};

pub fn register(r: &mut Registry) {
    r.register(Blend);
    r.register(LayerWithMask);
    r.register(ChooseByMask);
    r.register(Switch);
}

/// How Blend combines B with A, resolved once per cook and not per sample.
#[derive(Clone, Copy)]
enum BlendMode {
    Add,
    Subtract,
    Max,
    Min,
    Multiply,
    Screen,
    Average,
}

impl BlendMode {
    fn parse(name: &str) -> Self {
        match name {
            "subtract" => Self::Subtract,
            "max" => Self::Max,
            "min" => Self::Min,
            "multiply" => Self::Multiply,
            "screen" => Self::Screen,
            "average" => Self::Average,
            _ => Self::Add,
        }
    }
}

node!(
    Blend,
    NodeSchema::new(
        "blend",
        "Blend",
        "Combine",
        "Mixes two heights together: add them, keep the higher, multiply, and more."
    )
    .beginner()
    .synonyms(&[
        "add", "combine", "mix", "merge", "max", "min", "multiply", "subtract", "lighten",
        "darken", "layer"
    ])
    .input(PinSchema::new("a", DataKind::Height))
    .input(PinSchema::new("b", DataKind::Height))
    .input(PinSchema::optional("mask", DataKind::Mask))
    .output(PinSchema::new("height", DataKind::Height))
    .param(
        ParamSchema::enumeration(
            "mode",
            "Mode",
            "How B is combined with A. Max keeps the higher of the two, like a Lighten layer.",
            &[
                "add", "subtract", "max", "min", "multiply", "screen", "average"
            ],
            0
        )
        .key()
    )
    .param(
        ParamSchema::float(
            "amount",
            "Amount",
            "How much of B to apply.",
            Unit::Ratio,
            0.0,
            1.0,
            1.0
        )
        .key()
    ),
    |ctx, inputs, p| {
        let a = input_field(inputs, 0, "a")?;
        let b = input_field(inputs, 1, "b")?;
        let amount = p_f32(p, "amount");
        let (bl, bh) = b.min_max();
        let brange = (bh - bl).max(1e-6);
        let (al, ah) = a.min_max();
        let arange = (ah - al).max(1e-6);
        let mode = BlendMode::parse(p_str(p, "mode"));
        let op = move |x: f32, y: f32| -> f32 {
            match mode {
                BlendMode::Subtract => x - y,
                BlendMode::Max => x.max(y),
                BlendMode::Min => x.min(y),
                BlendMode::Multiply => x * ((y - bl) / brange),
                BlendMode::Screen => x + (y - bl) * (1.0 - ((x - al) / arange).clamp(0.0, 1.0)),
                BlendMode::Average => (x + y) * 0.5,
                BlendMode::Add => x + y,
            }
        };
        let out = match opt_field(inputs, 2) {
            Some(m) => zip3(a, b, m, |x, y, mv| x + (op(x, y) - x) * amount * mv),
            None => zip(a, b, |x, y| x + (op(x, y) - x) * amount),
        };
        Ok(vec![height(out)])
    }
);

node!(
    LayerWithMask,
    NodeSchema::new(
        "layer_with_mask",
        "Layer With Mask",
        "Combine",
        "Puts B on top of A wherever the mask is white, like a masked layer; with no mask, everywhere."
    )
    .beginner()
    .synonyms(&["mask", "layer", "composite", "overlay", "paint", "where"])
    .input(PinSchema::new("a", DataKind::Height))
    .input(PinSchema::new("b", DataKind::Height))
    .input(PinSchema::optional("mask", DataKind::Mask))
    .output(PinSchema::new("height", DataKind::Height))
    .param(ParamSchema::boolean(
        "invert",
        "Invert mask",
        "Swap where A and B show. Ignored while nothing is wired into the mask.",
        false
    ).key())
    .param(ParamSchema::float(
        "strength",
        "Strength",
        "How much of B shows where the mask is white: 1 is all of it, 0 leaves A.",
        Unit::Ratio,
        0.0,
        1.0,
        1.0
    ).key())
    .param(ParamSchema::float(
        "soften_m",
        "Soften edge",
        "Blurs the mask's edge over this distance, so B fades into A.",
        Unit::Metres,
        0.0,
        2000.0,
        0.0
    ).key())
    .reach(2000.0),
    |ctx, inputs, p| {
        let a = input_field(inputs, 0, "a")?;
        let b = input_field(inputs, 1, "b")?;
        let inv = p_bool(p, "invert");
        let strength = p_f32(p, "strength");
        // Nothing wired into the mask: unmasked, B everywhere, and Invert is ignored (an
        // inverted empty mask would hide B everywhere, which no one means).
        let Some(m) = opt_field(inputs, 2) else {
            return Ok(vec![height(zip(a, b, |x, y| x + (y - x) * strength))]);
        };
        // Soften the mask itself (it arrives normalised), in world units like Blur.
        let soften = p_f32(p, "soften_m");
        let softened;
        let m = if soften > 0.0 {
            softened = gaussian_blur(m, soften * ctx.px_per_metre() / 2.0);
            &softened
        } else {
            m.as_ref()
        };
        Ok(vec![height(zip3(a, b, m, |x, y, mv| {
            let t = if inv { 1.0 - mv } else { mv };
            x + (y - x) * (t * strength)
        }))])
    }
);

node!(
    ChooseByMask,
    NodeSchema::new(
        "choose_by_mask",
        "Choose By Mask",
        "Combine",
        "Picks A where the mask is black and B where it is white, with a hard edge."
    )
    .synonyms(&["select", "if", "either", "hard mask", "cut"])
    .input(PinSchema::new("a", DataKind::Height))
    .input(PinSchema::new("b", DataKind::Height))
    .input(PinSchema::new("mask", DataKind::Mask))
    .output(PinSchema::new("height", DataKind::Height))
    .param(
        ParamSchema::float(
            "threshold",
            "Threshold",
            "Mask value above which B is chosen.",
            Unit::Ratio,
            0.0,
            1.0,
            0.5
        )
        .key()
    ),
    |ctx, inputs, p| {
        let a = input_field(inputs, 0, "a")?;
        let b = input_field(inputs, 1, "b")?;
        let m = input_field(inputs, 2, "mask")?;
        let t = p_f32(p, "threshold");
        Ok(vec![height(zip3(
            a,
            b,
            m,
            |x, y, mv| if mv > t { y } else { x },
        ))])
    }
);

node!(
    Switch,
    NodeSchema::new(
        "switch",
        "Switch",
        "Combine",
        "Passes through either A or B, chosen by a setting. Handy for comparing two versions."
    )
    .synonyms(&["toggle", "compare", "either", "ab"])
    .input(PinSchema::new("a", DataKind::Height))
    .input(PinSchema::optional("b", DataKind::Height))
    .output(PinSchema::new("height", DataKind::Height))
    .param(ParamSchema::boolean("use_b", "Use B", "Off shows A, on shows B.", false).key()),
    |ctx, inputs, p| {
        let a = input_field(inputs, 0, "a")?;
        // Use B with nothing wired into B is a mistake to show, not a quiet A.
        let out = if p_bool(p, "use_b") {
            opt_field(inputs, 1).ok_or_else(|| CookError::MissingInput("b".into()))?
        } else {
            a
        };
        Ok(vec![Value::Height(out.clone())])
    }
);

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tir_core::{CancelToken, Extent, Field};

    #[test]
    fn blend_modes() {
        let cancel = CancelToken::new();
        let e = Extent::square(4.0);
        let ctx = CookCtx {
            w: 2,
            h: 2,
            extent: e,
            cancel: &cancel,
            backend: None,
            project_dir: None,
        };
        let a = Value::Height(Arc::new(Field::from_fn(2, 2, e, |x, _| x as f32 * 10.0)));
        let b = Value::Height(Arc::new(Field::from_fn(2, 2, e, |_, y| {
            y as f32 * 5.0 + 1.0
        })));
        let mut p = Blend.schema().default_params();
        for (mode, expect) in [
            ("add", 16.0),
            ("max", 10.0),
            ("min", 6.0),
            ("subtract", 4.0),
            ("average", 8.0),
        ] {
            p.insert("mode".into(), tir_core::ParamValue::Enum(mode.into()));
            let out = Blend
                .cook(&ctx, &[Some(a.clone()), Some(b.clone()), None], &p)
                .unwrap();
            assert_eq!(out[0].field().unwrap().get(1, 1), expect, "mode {mode}");
        }
    }

    /// A = 0, B = 100 on a 64 m square at 1 m cells; the mask is white on the right half.
    fn layer(p: &tir_core::Params) -> Field {
        layer_masked(p, true)
    }

    /// `layer`, with or without its mask wired.
    fn layer_masked(p: &tir_core::Params, wired: bool) -> Field {
        let cancel = CancelToken::new();
        let e = Extent::square(64.0);
        let ctx = CookCtx {
            w: 64,
            h: 64,
            extent: e,
            cancel: &cancel,
            backend: None,
            project_dir: None,
        };
        let a = Value::Height(Arc::new(Field::from_fn(64, 64, e, |x, y| {
            (x * 7 + y) as f32 * 0.37
        })));
        let b = Value::Height(Arc::new(Field::from_fn(64, 64, e, |_, _| 100.0)));
        let m = Value::Mask(Arc::new(Field::from_fn(64, 64, e, |x, _| {
            if x >= 32 {
                1.0
            } else {
                (x as f32 / 40.0).sin().abs() * 0.5
            }
        })));
        LayerWithMask
            .cook(&ctx, &[Some(a), Some(b), wired.then_some(m)], p)
            .unwrap()[0]
            .field()
            .unwrap()
            .as_ref()
            .clone()
    }

    #[test]
    fn layer_with_mask_defaults_match_the_plain_blend_bit_for_bit() {
        let p = LayerWithMask.schema().default_params();
        let out = layer(&p);
        // What the node computed before it had strength and softness, written out.
        for y in 0..64 {
            for x in 0..64 {
                let a = (x * 7 + y) as f32 * 0.37;
                let mv = if x >= 32 {
                    1.0
                } else {
                    (x as f32 / 40.0).sin().abs() * 0.5
                };
                let want = a + (100.0 - a) * mv;
                assert_eq!(out.get(x, y).to_bits(), want.to_bits(), "({x}, {y})");
            }
        }
    }

    #[test]
    fn layer_with_mask_strength_and_soften() {
        use tir_core::ParamValue::Float;
        let mut p = LayerWithMask.schema().default_params();
        p.insert("strength".into(), Float(0.0));
        let none = layer(&p);
        assert_eq!(
            none.get(50, 10),
            (50 * 7 + 10) as f32 * 0.37,
            "strength 0 is A"
        );
        p.insert("strength".into(), Float(0.5));
        let half = layer(&p);
        let a = (50 * 7 + 10) as f32 * 0.37;
        assert!((half.get(50, 10) - (a + (100.0 - a) * 0.5)).abs() < 1e-4);
        // Softening fades B in across the edge at x = 32 and leaves the far side alone.
        let mut p = LayerWithMask.schema().default_params();
        let hard = layer(&p);
        p.insert("soften_m".into(), Float(8.0));
        let soft = layer(&p);
        assert_eq!(hard.get(33, 5), 100.0);
        assert!(soft.get(33, 5) < 99.0, "edge softened: {}", soft.get(33, 5));
        assert!(
            (soft.get(63, 5) - 100.0).abs() < 1e-3,
            "far side is still B"
        );
    }

    #[test]
    fn layer_with_mask_without_a_mask_applies_b_everywhere_even_inverted() {
        use tir_core::ParamValue::{Bool, Float};
        assert!(LayerWithMask.schema().inputs[2].optional);
        let mut p = LayerWithMask.schema().default_params();
        let a = |x: u32, y: u32| (x * 7 + y) as f32 * 0.37;
        assert!(
            layer_masked(&p, false).data.iter().all(|v| *v == 100.0),
            "all of B"
        );
        p.insert("strength".into(), Float(0.5));
        let half = layer_masked(&p, false);
        assert_eq!(half.get(3, 9), a(3, 9) + (100.0 - a(3, 9)) * 0.5);
        p.insert("invert".into(), Bool(true));
        assert_eq!(
            layer_masked(&p, false).data,
            half.data,
            "Invert is ignored with no mask"
        );
        // Wired, Invert still swaps.
        assert_ne!(
            layer_masked(&p, true).data,
            layer(&{
                let mut q = p.clone();
                q.insert("invert".into(), Bool(false));
                q
            })
            .data
        );
    }
}

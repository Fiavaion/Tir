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
    .param(ParamSchema::enumeration(
        "mode",
        "Mode",
        "How B is combined with A. Max keeps the higher of the two, like a Lighten layer.",
        &[
            "add", "subtract", "max", "min", "multiply", "screen", "average"
        ],
        0
    ))
    .param(ParamSchema::float(
        "amount",
        "Amount",
        "How much of B to apply.",
        Unit::Ratio,
        0.0,
        1.0,
        1.0
    )),
    |ctx, inputs, p| {
        let a = input_field(inputs, 0, "a")?;
        let b = input_field(inputs, 1, "b")?;
        let amount = p_f32(p, "amount");
        let mode = p_str(p, "mode").to_string();
        let (bl, bh) = b.min_max();
        let brange = (bh - bl).max(1e-6);
        let (al, ah) = a.min_max();
        let arange = (ah - al).max(1e-6);
        let op = move |x: f32, y: f32| -> f32 {
            match mode.as_str() {
                "subtract" => x - y,
                "max" => x.max(y),
                "min" => x.min(y),
                "multiply" => x * ((y - bl) / brange),
                "screen" => x + (y - bl) * (1.0 - ((x - al) / arange).clamp(0.0, 1.0)),
                "average" => (x + y) * 0.5,
                _ => x + y,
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
        "Puts B on top of A wherever the mask is white, like a masked layer."
    )
    .beginner()
    .synonyms(&["mask", "layer", "composite", "overlay", "paint", "where"])
    .input(PinSchema::new("a", DataKind::Height))
    .input(PinSchema::new("b", DataKind::Height))
    .input(PinSchema::new("mask", DataKind::Mask))
    .output(PinSchema::new("height", DataKind::Height))
    .param(ParamSchema::boolean(
        "invert",
        "Invert mask",
        "Swap where A and B show.",
        false
    )),
    |ctx, inputs, p| {
        let a = input_field(inputs, 0, "a")?;
        let b = input_field(inputs, 1, "b")?;
        let m = input_field(inputs, 2, "mask")?;
        let inv = p_bool(p, "invert");
        Ok(vec![height(zip3(a, b, m, |x, y, mv| {
            let t = if inv { 1.0 - mv } else { mv };
            x + (y - x) * t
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
    .param(ParamSchema::float(
        "threshold",
        "Threshold",
        "Mask value above which B is chosen.",
        Unit::Ratio,
        0.0,
        1.0,
        0.5
    )),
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
    .param(ParamSchema::boolean(
        "use_b",
        "Use B",
        "Off shows A, on shows B.",
        false
    )),
    |ctx, inputs, p| {
        let a = input_field(inputs, 0, "a")?;
        let out = if p_bool(p, "use_b") {
            opt_field(inputs, 1).unwrap_or(a)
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
}

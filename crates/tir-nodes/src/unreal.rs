//! Reading the Unreal landscape back through the file bridge (PRD FR-U6, "UE Landscape In").

use crate::shapes::node;
use crate::util::*;
use std::path::Path;
use tir_core::{
    CookCtx, CookError, DataKind, Field, NodeImpl, NodeSchema, ParamSchema, Params, PinSchema,
    Registry, Value,
};

pub fn register(r: &mut Registry) {
    r.register(UnrealLandscapeIn);
}

/// Decode the editor's last pull (`<bridge>/pull/landscape.exr` + `landscape.json`) into a
/// height field in metres, with the landscape's own extent, both at real size: a landscape
/// pushed at a "Size in Unreal" below or above 1 is scaled back by its size in Unreal now, on
/// each axis (the factor the bridge recorded on it, times any rescale since). A rescale in Z
/// stretches heights about the actor's own Z, so it is undone there before the push factor.
pub fn decode_pull(bridge_dir: &Path) -> anyhow::Result<Field> {
    let side = tir_ue::read_landscape_sidecar(bridge_dir)?;
    let ([sx, sy, sz], pushed) = side.checked_size_in_unreal()?;
    // The landscape as the push left it: its Z scale before any rescale in Unreal.
    let at_push = tir_ue::LandscapeSidecar {
        scale_z: side.scale_z * pushed / sz,
        ..side.clone()
    };
    let (w, h, channels) =
        tir_io::import_exr_channels(&bridge_dir.join("pull").join("landscape.exr"))?;
    let find = |name: &str| {
        channels
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, d)| d)
    };
    let (r, g) = match (find("R"), find("G")) {
        (Some(r), Some(g)) => (r, g),
        _ => anyhow::bail!("landscape.exr has no R and G channels"),
    };
    let data: Vec<f32> = r
        .iter()
        .zip(g)
        .map(|(&r, &g)| tir_ue::decode_ue_height_m(r, g, &at_push) / pushed)
        .collect();
    let e = side.extent;
    Ok(Field {
        w,
        h,
        extent: tir_core::Extent {
            origin_m: [e.origin_m[0] / sx, e.origin_m[1] / sy],
            size_m: [e.size_m[0] / sx, e.size_m[1] / sy],
        },
        data,
    })
}

node!(
    UnrealLandscapeIn,
    NodeSchema::new(
        "unreal_landscape_in",
        "Unreal Landscape In",
        "Input",
        "The landscape as it is in Unreal right now (after Pull in the Send to Unreal window), stretched over this project's extent, in metres. Sculpt there, erode here, send it back on its own layer."
    )
    .synonyms(&["unreal", "ue", "landscape", "pull", "import", "read back", "sculpt"])
    .output(PinSchema::new("height", DataKind::Height))
    .param(ParamSchema::text(
        "layer",
        "Edit layer",
        "Which bridge folder to read (the edit layer name used when sending).",
        "Tir"
    ).key()),
    |ctx, _inputs, p| {
        let layer = p_str(p, "layer");
        let dir = tir_ue::bridge_dir(if layer.is_empty() { "Tir" } else { layer });
        if !dir.join("pull").join("landscape.json").exists() {
            return Err(CookError::Node(format!(
                "Unreal Landscape In: Pull from Unreal first. Open Send to Unreal and press Pull, then this node reads the landscape (edit layer `{}`).",
                if layer.is_empty() { "Tir" } else { layer }
            )));
        }
        let src = decode_pull(&dir)
            .map_err(|e| CookError::Node(format!("Unreal Landscape In: {e}")))?;
        let src = Field {
            extent: ctx.extent,
            ..src
        };
        Ok(vec![height(fit(ctx, &src))])
    }
);

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::{CancelToken, Extent};

    #[test]
    fn without_a_pull_the_node_asks_for_one_and_is_registered() {
        let dir = std::env::temp_dir().join(format!("tir-no-pull-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // SAFETY: tests in this module are the only readers of this variable.
        unsafe { std::env::set_var("TIR_BRIDGE_DIR", &dir) };
        let cancel = CancelToken::new();
        let ctx = CookCtx {
            w: 9,
            h: 9,
            extent: Extent::square(900.0),
            cancel: &cancel,
            backend: None,
            project_dir: None,
        };
        let err = UnrealLandscapeIn
            .cook(&ctx, &[], &UnrealLandscapeIn.schema().default_params())
            .unwrap_err();
        assert!(err.to_string().contains("Pull from Unreal first"), "{err}");
        let reg = crate::registry();
        let s = reg.schema("unreal_landscape_in").expect("registered");
        assert!(!s.help.is_empty() && !s.synonyms.is_empty());
        unsafe { std::env::remove_var("TIR_BRIDGE_DIR") };
    }
}

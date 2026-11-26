//! Output and utility nodes. Export nodes are markers: the engine cooks their input and the
//! CLI / UI perform the file write or UE push with the node's parameters.

use crate::shapes::node;
use crate::util::*;
use tir_core::{
    CookCtx, CookError, DataKind, NodeImpl, NodeSchema, ParamSchema, ParamValue, Params, PinSchema,
    Registry, Value,
};

/// The landscape sizes (sample points a side) Unreal accepts as a single-section-per-component
/// square landscape.
pub const LANDSCAPE_SIZES: [u32; 5] = [505, 1009, 2017, 4033, 8129];
/// The size a Send to Unreal node has unless it says otherwise.
pub const DEFAULT_LANDSCAPE_SIZE: u32 = 2017;

/// The landscape size a Send to Unreal node's `resolution` setting names, whatever form the
/// project stored it in: the choice (`"2017"`), or the whole number older projects saved
/// (any value, snapped to the nearest size Unreal accepts). Missing or unreadable gives the
/// default.
pub fn landscape_size(v: Option<&ParamValue>) -> u32 {
    let n = match v {
        Some(ParamValue::Enum(s) | ParamValue::Text(s)) => s.trim().parse::<f32>().ok(),
        Some(ParamValue::Int(i)) => Some(*i as f32),
        Some(ParamValue::Float(f)) => Some(*f),
        _ => None,
    };
    match n {
        Some(n) if n.is_finite() => *LANDSCAPE_SIZES
            .iter()
            .min_by(|a, b| (**a as f32 - n).abs().total_cmp(&(**b as f32 - n).abs()))
            .expect("sizes are not empty"),
        _ => DEFAULT_LANDSCAPE_SIZE,
    }
}

/// Projects saved before the landscape size was a choice kept any whole number in
/// `resolution`; it becomes the nearest size Unreal accepts.
fn migrate_landscape_size(old: &Params) -> Params {
    let mut p = old.clone();
    if let Some(v @ (ParamValue::Int(_) | ParamValue::Float(_))) = p.get("resolution") {
        let size = landscape_size(Some(v));
        p.insert("resolution".into(), ParamValue::Enum(size.to_string()));
    }
    p
}

pub fn register(r: &mut Registry) {
    r.register(ExportHeight);
    r.register(SendToUnreal);
    r.register(Note);
}

node!(
    ExportHeight,
    NodeSchema::new(
        "export_height",
        "Export Height",
        "Output",
        "Saves the height as an image file with a sidecar that records its size in metres."
    )
    .synonyms(&["save", "write", "png", "exr", "r16", "file", "output"])
    .input(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("height", DataKind::Height))
    .param(
        ParamSchema::text(
            "name",
            "File name",
            "Name of the exported file, without extension.",
            "terrain"
        )
        .key()
    )
    .param(
        ParamSchema::enumeration(
            "format",
            "Format",
            "PNG16 and R16 are what game engines import; EXR keeps exact metres.",
            &["png16", "r16", "exr"],
            0
        )
        .key()
    ),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        Ok(vec![Value::Height(src.clone())])
    }
);

node!(
    SendToUnreal,
    NodeSchema::new(
        "send_to_unreal",
        "Send to Unreal",
        "Output",
        "Sends the terrain to an Unreal Engine landscape, at the right scale, onto its own layer."
    )
    .beginner()
    .synonyms(&[
        "unreal",
        "ue",
        "engine",
        "landscape",
        "push",
        "live",
        "game",
        "foliage",
        "trees"
    ])
    .input(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("height", DataKind::Height))
    .param(ParamSchema::text(
        "layer",
        "Edit layer",
        "Name of the landscape edit layer to write into. Your own sculpting stays untouched.",
        "Tir"
    ).key())
    .param(ParamSchema::enumeration(
        "resolution",
        "Landscape size",
        "How many sample points the landscape has along each side; more means finer detail but a slower editor. These are the only sizes Unreal accepts.",
        &["505", "1009", "2017", "4033", "8129"],
        2
    ).key())
    .param(ParamSchema::boolean(
        "send_foliage",
        "Send foliage",
        "Also send the trees, plants and rocks from the graph's Foliage Scatter, shown in Unreal with the meshes chosen in its Tír tab. Turn off to send only the ground.",
        true
    ))
    .migrate(migrate_landscape_size),
    |ctx, inputs, p| {
        let src = input_field(inputs, 0, "height")?;
        Ok(vec![Value::Height(src.clone())])
    }
);

node!(
    Note,
    NodeSchema::new(
        "note",
        "Note",
        "Utility",
        "A sticky note for comments on the canvas."
    )
    .synonyms(&["comment", "text", "sticky", "label"])
    .param(ParamSchema::text("text", "Text", "Your note.", "").key()),
    |ctx, inputs, p| Ok(vec![])
);

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::{CancelToken, Extent, Field};

    #[test]
    fn the_size_choices_are_exactly_the_sizes_unreal_accepts() {
        let s = SendToUnreal;
        let ps = s.schema().param_schema("resolution").unwrap();
        let tir_core::ParamKind::Enum { options, default } = &ps.kind else {
            panic!("a choice")
        };
        let sizes: Vec<u32> = options.iter().map(|o| o.parse().unwrap()).collect();
        assert_eq!(sizes, LANDSCAPE_SIZES);
        assert_eq!(sizes[*default], DEFAULT_LANDSCAPE_SIZE);
    }

    #[test]
    fn old_whole_number_sizes_snap_to_the_nearest_valid_size() {
        let s = SendToUnreal;
        for (old, want) in [
            (505, "505"),
            (700, "505"),
            (800, "1009"),
            (2017, "2017"),
            (3000, "2017"),
            (3100, "4033"),
            (8129, "8129"),
        ] {
            let mut p = Params::new();
            p.insert("resolution".into(), ParamValue::Int(old));
            let n = s.schema().normalise_params(&p);
            assert_eq!(n["resolution"], ParamValue::Enum(want.into()), "{old}");
            assert_eq!(
                landscape_size(p.get("resolution")),
                want.parse::<u32>().unwrap()
            );
        }
        // A project that saved nothing, or text that is not a number, gets the default.
        assert_eq!(landscape_size(None), 2017);
        assert_eq!(landscape_size(Some(&ParamValue::Text("big".into()))), 2017);
        assert_eq!(landscape_size(Some(&ParamValue::Enum("4033".into()))), 4033);
    }

    #[test]
    fn the_markers_pass_their_input_through() {
        let cancel = CancelToken::new();
        let extent = Extent::square(1000.0);
        let ctx = CookCtx {
            w: 4,
            h: 4,
            extent,
            cancel: &cancel,
            backend: None,
            project_dir: None,
        };
        let input = Field::from_fn(4, 4, extent, |x, y| (x + 4 * y) as f32 * 10.0);
        let inputs = [Some(height(input.clone()))];
        for node in [&ExportHeight as &dyn NodeImpl, &SendToUnreal] {
            let out = node
                .cook(&ctx, &inputs, &node.schema().default_params())
                .unwrap();
            assert_eq!(out[0].field().unwrap().data, input.data);
            assert!(
                node.cook(&ctx, &[None], &node.schema().default_params())
                    .is_err()
            );
        }
    }
}

//! Output and utility nodes. Export nodes are markers: the engine cooks their input and the
//! CLI / UI perform the file write or UE push with the node's parameters.

use crate::shapes::node;
use crate::util::*;
use tir_core::{
    CookCtx, CookError, DataKind, NodeImpl, NodeSchema, ParamSchema, Params, PinSchema, Registry,
    Value,
};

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
        "game"
    ])
    .input(PinSchema::new("height", DataKind::Height))
    .output(PinSchema::new("height", DataKind::Height))
    .param(ParamSchema::text(
        "layer",
        "Edit layer",
        "Name of the landscape edit layer to write into. Your own sculpting stays untouched.",
        "Tir"
    ).key())
    .param(ParamSchema::int(
        "resolution",
        "Landscape size",
        "How many sample points the landscape has along each side; more means finer detail but a slower editor. Unreal only accepts certain sizes: 505, 1009, 2017, 4033 or 8129.",
        505,
        8129,
        2017
    ).key()),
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

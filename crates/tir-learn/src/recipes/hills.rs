//! Gentle, rounded land: rolling hills and the highland moor.

use super::builder::*;
use crate::lesson::{Lesson, Solution};
use tir_core::{Action, ParamValue, Unit};

pub(super) fn rolling_hills(b: &mut Builder) -> Vec<(String, Lesson)> {
    b.view(32.0, 150.0, 1.1, 22.0, 40.0, 0.85);
    let noise = b.add(
        "fractal_noise",
        &[
            ("scale", f(2500.0)),
            ("height", f(800.0)),
            ("octaves", ParamValue::Int(6)),
            ("roughness", f(0.5)),
        ],
        "Start with soft random hills. Fractal Noise stacks big bumps and smaller bumps.",
    );
    let warp = b.add(
        "warp",
        &[("strength", f(250.0)), ("scale", f(2500.0))],
        "Warp pushes the hills around so nothing looks like a grid.",
    );
    b.wire(
        noise,
        0,
        warp,
        0,
        "Wire the noise into the warp. Data flows left to right along the blue wire.",
    );
    let erosion = b.add(
        "erosion",
        &[
            ("age", f(150000.0)),
            ("strength", f(0.6)),
            ("smoothing", f(0.2)),
            ("talus", f(35.0)),
            ("deposition", f(0.5)),
            ("detail", f(0.6)),
        ],
        "Erosion lets streams carve little valleys and rounds the hills, the way real land weathers.",
    );
    b.wire(warp, 0, erosion, 0, "");
    let (_, blend) = fine_detail(b, erosion, 250.0, 6.0);
    let rivers = b.add(
        "rivers",
        &[
            ("min_area", f(0.5)),
            ("start_width", f(3.0)),
            ("mouth_width", f(50.0)),
            ("depth", f(4.0)),
            ("valley", f(0.5)),
        ],
        "Rivers finds where enough land drains through and gives those streams a real channel and water.",
    );
    b.wire(blend, 0, rivers, 0, "Rivers goes last, after every node that changes the height, so its water lies on exactly the ground you see.");
    let colour = colour_from(
        b,
        rivers,
        erosion,
        "temperate",
        None,
        None,
        "Surface Colour paints grass on the flats and darker soil in the stream beds.",
    );
    let send = b.add(
        "send_to_unreal",
        &[],
        "Send to Unreal pushes the height to a landscape. 1 m here is 1 m there.",
    );
    b.wire(rivers, 0, send, 0, "");
    b.output(rivers, "The viewport shows the eroded hills.");
    let _ = colour;
    b.promote(
        noise,
        "height",
        "Hill height",
        50.0,
        1500.0,
        Unit::Metres,
        "How tall the biggest hills are.",
    );
    b.promote(
        noise,
        "scale",
        "Hill size",
        500.0,
        6000.0,
        Unit::Metres,
        "How wide each hill is.",
    );
    b.promote(
        erosion,
        "age",
        "Weathering",
        0.0,
        300000.0,
        Unit::Years,
        "How long rain has worked on the hills.",
    );
    b.promote(
        erosion,
        "smoothing",
        "Softness",
        0.0,
        1.0,
        Unit::Ratio,
        "More softness rounds the hilltops.",
    );
    b.pattern(noise);
    vec![
        (
            "01-predict.toml".into(),
            Lesson {
                title: "Rolling Hills: what does each node do?".into(),
                advanced: false,
                steps: vec![
                    predict(
                        "What will happen if you bypass Warp?",
                        &[
                            "The hills line up in a visible grid pattern",
                            "The hills get much taller",
                            "The colours change",
                        ],
                        0,
                        "Warp only moves things around; without it the noise lattice shows through.",
                        bypass(warp),
                    ),
                    predict(
                        "What will happen if you bypass Erosion?",
                        &[
                            "The stream valleys vanish and the hills look like raw noise",
                            "The terrain becomes flat",
                            "The hills move",
                        ],
                        0,
                        "Erosion is the only node that carves valleys.",
                        bypass(erosion),
                    ),
                ],
            },
        ),
        (
            "02-modify.toml".into(),
            Lesson {
                title: "Rolling Hills: make it yours".into(),
                advanced: false,
                steps: vec![
                    modify(
                        "Make the hills about twice as tall (900 m or more).",
                        &[
                            "Look for the Hill height slider in the Project tab of the right panel.",
                            "Hill height is the Height parameter on Fractal Noise.",
                        ],
                        param_check(noise, "height", Some(850.0), None),
                        Solution {
                            node: noise,
                            param: "height".into(),
                            value: f(900.0),
                        },
                    ),
                    modify(
                        "Make the hills wider: Hill size 4000 m or more.",
                        &["Hill size is the Feature size on Fractal Noise."],
                        param_check(noise, "scale", Some(4000.0), None),
                        Solution {
                            node: noise,
                            param: "scale".into(),
                            value: f(4500.0),
                        },
                    ),
                ],
            },
        ),
        (
            "03-wire.toml".into(),
            Lesson {
                title: "Rolling Hills: wire it up".into(),
                advanced: false,
                steps: vec![wire_step()],
            },
        ),
    ]
}

pub(super) fn highland_moor(b: &mut Builder) -> Vec<(String, Lesson)> {
    b.view(24.0, 170.0, 1.3, 22.0, 40.0, 0.85);
    let noise = b.add(
        "fractal_noise",
        &[
            ("scale", f(3200.0)),
            ("height", f(700.0)),
            ("octaves", ParamValue::Int(5)),
            ("roughness", f(0.55)),
            ("seed", ParamValue::Int(21)),
        ],
        "Broad upland noise.",
    );
    let warp = b.add(
        "warp",
        &[("strength", f(350.0)), ("scale", f(2500.0))],
        "Warp breaks the grid.",
    );
    b.wire(noise, 0, warp, 0, "");
    let erosion = b.add(
        "erosion",
        &[
            ("age", f(250000.0)),
            ("strength", f(0.5)),
            ("smoothing", f(0.45)),
            ("talus", f(33.0)),
            ("deposition", f(0.7)),
            ("detail", f(0.6)),
        ],
        "A long, gentle weathering: lots of smoothing rounds the tops the way ice and peat do.",
    );
    b.wire(warp, 0, erosion, 0, "");
    let (_, blend) = fine_detail(b, erosion, 180.0, 4.0);
    let rivers = b.add(
        "rivers",
        &[
            ("min_area", f(0.6)),
            ("start_width", f(3.0)),
            ("mouth_width", f(45.0)),
            ("depth", f(3.0)),
            ("valley", f(0.6)),
        ],
        "Becks in the hollows, with boggy flat floors.",
    );
    b.wire(blend, 0, rivers, 0, "Rivers goes last, after every node that changes the height, so its water lies on exactly the ground you see.");
    let colour = colour_from(
        b,
        rivers,
        erosion,
        "temperate",
        None,
        None,
        "Moor colours: olive grass, darker in the wet hollows.",
    );
    b.apply(
        Action::SetParam {
            node: colour,
            name: "variation".into(),
            old: None,
            new: f(1.6),
        },
        "More variation breaks the grass into patches of heather and rush.",
    );
    b.output(rivers, "");
    b.promote(
        noise,
        "height",
        "Relief",
        200.0,
        1500.0,
        Unit::Metres,
        "Height difference between tops and valleys.",
    );
    b.promote(
        erosion,
        "smoothing",
        "Roundness",
        0.0,
        1.0,
        Unit::Ratio,
        "How rounded the tops are.",
    );
    b.promote(
        rivers,
        "min_area",
        "Becks",
        0.2,
        10.0,
        Unit::Ratio,
        "Smaller numbers mean more, smaller streams.",
    );
    b.pattern(noise);
    short_lessons(
        "Highland Moor",
        "What will happen if you bypass Rivers?",
        &[
            "The becks and their water vanish; the hollows stay dry",
            "The tops become pointed",
            "The colours turn grey",
        ],
        "Rivers is the node that adds water and the flat floors.",
        rivers,
        (
            erosion,
            "smoothing",
            "Make the tops rounder: Roundness 0.7 or more.",
            "Roundness is the Smoothing on Erosion.",
            0.7,
            0.8,
        ),
    )
}

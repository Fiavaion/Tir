//! Recipes built around rivers and the sea: the river valley and the archipelago.

use super::builder::*;
use crate::lesson::{Lesson, Solution};
use tir_core::{Extent, ParamValue, Unit};

pub(super) fn river_valley(b: &mut Builder) -> Vec<(String, Lesson)> {
    b.view(30.0, 150.0, 1.1, 24.0, 40.0, 0.85);
    let noise = b.add(
        "fractal_noise",
        &[
            ("scale", f(2800.0)),
            ("height", f(700.0)),
            ("octaves", ParamValue::Int(7)),
            ("roughness", f(0.5)),
        ],
        "Hills to start.",
    );
    let ramp = b.add_below(
        "slope_ramp",
        &[("rise", f(500.0)), ("angle", f(0.0))],
        "A ramp tilts the whole land so water has somewhere to go.",
    );
    let blend = b.add("blend", &[("mode", e("add"))], "Add the tilt to the hills.");
    b.wire(noise, 0, blend, 0, "");
    b.wire(ramp, 0, blend, 1, "");
    let warp = b.add(
        "warp",
        &[("strength", f(300.0)), ("scale", f(2000.0))],
        "Bend it.",
    );
    b.wire(blend, 0, warp, 0, "");
    let erosion = b.add(
        "erosion",
        &[
            ("age", f(120000.0)),
            ("strength", f(0.4)),
            ("smoothing", f(0.25)),
            ("talus", f(38.0)),
            ("deposition", f(0.6)),
            ("detail", f(0.7)),
        ],
        "Long erosion carves a valley network that drains downhill.",
    );
    b.wire(warp, 0, erosion, 0, "");
    let (_, blend) = fine_detail(b, erosion, 250.0, 6.0);
    let rivers = b.add(
        "rivers",
        &[
            ("min_area", f(0.5)),
            ("start_width", f(4.0)),
            ("mouth_width", f(90.0)),
            ("depth", f(8.0)),
            ("valley", f(0.5)),
        ],
        "Rivers turns the biggest flow lines into a river with water and a flat valley floor.",
    );
    b.wire(blend, 0, rivers, 0, "Rivers goes last, after every node that changes the height, so its water lies on exactly the ground you see.");
    colour_from(
        b,
        rivers,
        erosion,
        "temperate",
        None,
        None,
        "Surface Colour uses the flow map to darken the rivers.",
    );
    b.output(rivers, "");
    b.promote(
        ramp,
        "rise",
        "Valley tilt",
        0.0,
        1500.0,
        Unit::Metres,
        "How much the land drops across the map.",
    );
    b.promote(
        erosion,
        "age",
        "Erosion age",
        0.0,
        600000.0,
        Unit::Years,
        "How long the rivers have been carving.",
    );
    b.promote(
        erosion,
        "strength",
        "River cutting",
        0.0,
        1.0,
        Unit::Ratio,
        "How easily the rivers cut down.",
    );
    b.promote(
        noise,
        "height",
        "Hill height",
        50.0,
        2000.0,
        Unit::Metres,
        "Height of the starting hills.",
    );
    b.pattern(noise);
    vec![
        (
            "01-predict.toml".into(),
            Lesson {
                title: "River Valley: predict".into(),
                advanced: false,
                steps: vec![
                    predict(
                        "What will happen if you bypass Slope Ramp?",
                        &[
                            "Water has no overall direction, so the valleys no longer all drain one way",
                            "The hills disappear",
                            "Nothing changes",
                        ],
                        0,
                        "The ramp is what gives the whole map a downhill direction.",
                        bypass(ramp),
                    ),
                    predict(
                        "What will happen if you bypass Erosion?",
                        &[
                            "The valley network vanishes; only the tilted noise remains",
                            "The valley fills with water",
                            "The hills get taller",
                        ],
                        0,
                        "Erosion carves the valleys.",
                        bypass(erosion),
                    ),
                ],
            },
        ),
        (
            "02-modify.toml".into(),
            Lesson {
                title: "River Valley: modify".into(),
                advanced: false,
                steps: vec![
                    modify(
                        "Let the rivers cut harder (River cutting 0.9 or more).",
                        &["River cutting is the Strength on Erosion."],
                        param_check(erosion, "strength", Some(0.9), None),
                        Solution {
                            node: erosion,
                            param: "strength".into(),
                            value: f(0.95),
                        },
                    ),
                    modify(
                        "Tilt the valley harder: 1000 m of drop or more.",
                        &["Valley tilt is the Rise on Slope Ramp."],
                        param_check(ramp, "rise", Some(1000.0), None),
                        Solution {
                            node: ramp,
                            param: "rise".into(),
                            value: f(1100.0),
                        },
                    ),
                ],
            },
        ),
        (
            "03-wire.toml".into(),
            Lesson {
                title: "River Valley: wire it up".into(),
                advanced: false,
                steps: vec![wire_step()],
            },
        ),
    ]
}

pub(super) fn archipelago(b: &mut Builder) -> Vec<(String, Lesson)> {
    b.view(40.0, 150.0, 0.9, 28.0, 30.0, 0.9);
    b.project.meta.extent = Extent::square(8000.0);
    let noise = b.add(
        "fractal_noise",
        &[
            ("scale", f(2200.0)),
            ("height", f(900.0)),
            ("octaves", ParamValue::Int(5)),
            ("roughness", f(0.5)),
            ("seed", ParamValue::Int(11)),
        ],
        "Lumpy noise: the high lumps will be islands.",
    );
    let remap = b.add(
        "remap",
        &[("low", f(-260.0)), ("high", f(620.0)), ("curve", f(1.3))],
        "Remap pushes most of the noise below sea level, so only the tops stay dry.",
    );
    b.wire(noise, 0, remap, 0, "");
    let warp = b.add(
        "warp",
        &[("strength", f(400.0)), ("scale", f(1800.0))],
        "Warp bends the coastlines.",
    );
    b.wire(remap, 0, warp, 0, "");
    let erosion = b.add(
        "erosion",
        &[
            ("age", f(80000.0)),
            ("strength", f(0.6)),
            ("smoothing", f(0.2)),
            ("talus", f(34.0)),
            ("deposition", f(0.5)),
            ("detail", f(0.6)),
        ],
        "Rain carves the islands and spreads sand around their feet.",
    );
    b.wire(warp, 0, erosion, 0, "");
    let (_, blend) = fine_detail(b, erosion, 150.0, 4.0);
    let sea = b.add(
        "sea",
        &[("level", f(0.0)), ("shore", f(15.0))],
        "Sea floods everything below 0 m. The viewport draws it.",
    );
    b.wire(blend, 0, sea, 0, "");
    colour_from(
        b,
        blend,
        erosion,
        "temperate",
        None,
        Some(0.0),
        "Green islands with sandy shores.",
    );
    b.output(blend, "");
    b.promote(
        remap,
        "high",
        "Island height",
        100.0,
        1500.0,
        Unit::Metres,
        "How tall the islands are.",
    );
    b.promote(
        remap,
        "low",
        "Sea depth",
        -800.0,
        -50.0,
        Unit::Metres,
        "Lower is more sea and fewer islands.",
    );
    b.promote(
        noise,
        "scale",
        "Island size",
        800.0,
        5000.0,
        Unit::Metres,
        "Size of each island.",
    );
    b.pattern(noise);
    short_lessons(
        "Archipelago",
        "What will happen if you bypass Remap?",
        &[
            "The sea disappears: the noise sits above sea level and becomes one landmass",
            "The islands shrink",
            "The beaches get wider",
        ],
        "Remap is what sinks most of the noise under the water.",
        remap,
        (
            remap,
            "high",
            "Make the islands taller: Island height 900 m or more.",
            "Island height is the High value on Remap.",
            900.0,
            950.0,
        ),
    )
}

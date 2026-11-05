//! Mountains and volcanoes: the volcanic island, alpine range and fjord coast.

use super::builder::*;
use crate::lesson::{Lesson, Solution};
use tir_core::{Extent, ParamValue, Unit};

pub(super) fn volcanic_island(b: &mut Builder) -> Vec<(String, Lesson)> {
    b.view(30.0, 300.0, 1.0, 26.0, 30.0, 0.9);
    b.project.meta.extent = Extent::square(7000.0);
    let cone = b.add(
        "mountain",
        &[
            ("height", f(1900.0)),
            ("radius", f(3000.0)),
            ("sharpness", f(0.7)),
        ],
        "One big cone in the middle: the volcano. Sharpness makes the profile concave like a real stratovolcano.",
    );
    let side1 = b.add_below(
        "mountain",
        &[
            ("height", f(350.0)),
            ("radius", f(700.0)),
            ("sharpness", f(0.4)),
            ("x", f(34.0)),
            ("y", f(62.0)),
        ],
        "A parasitic cone on the flank.",
    );
    let m1 = b.add("blend", &[("mode", e("add"))], "Add it to the main cone.");
    b.wire(cone, 0, m1, 0, "");
    b.wire(side1, 0, m1, 1, "");
    let rough = b.add_below(
        "ridged_noise",
        &[
            ("scale", f(900.0)),
            ("height", f(380.0)),
            ("octaves", ParamValue::Int(5)),
            ("seed", ParamValue::Int(4)),
        ],
        "Ridged noise ribs the flanks so the rain has valleys to follow.",
    );
    let rg = b.add(
        "blend",
        &[("mode", e("add")), ("amount", f(0.7))],
        "Blend the ribs onto the volcano.",
    );
    b.wire(m1, 0, rg, 0, "");
    b.wire(rough, 0, rg, 1, "");
    let warp = b.add(
        "warp",
        &[
            ("strength", f(400.0)),
            ("scale", f(2600.0)),
            ("octaves", ParamValue::Int(2)),
        ],
        "A big slow warp so the island is not a perfect circle.",
    );
    b.wire(rg, 0, warp, 0, "");
    let apron = b.add_below(
        "mountain",
        &[
            ("height", f(260.0)),
            ("radius", f(3600.0)),
            ("sharpness", f(0.0)),
        ],
        "A wide low rise under everything: the apron of lava and ash that makes the coastal plain where people would live.",
    );
    let ap = b.add("blend", &[("mode", e("add"))], "");
    b.wire(warp, 0, ap, 0, "");
    b.wire(apron, 0, ap, 1, "");
    let sea = b.add_below(
        "plane",
        &[("height", f(-200.0))],
        "Sink the whole island by 200 m so its foot is under the sea.",
    );
    let sink = b.add("blend", &[("mode", e("add"))], "");
    b.wire(ap, 0, sink, 0, "");
    b.wire(sea, 0, sink, 1, "");
    let uplift = b.add_below(
        "uplift",
        &[("rate", f(400.0)), ("hardness", f(0.5))],
        "Uplift: new lava keeps building the island, fastest at the summit.",
    );
    b.wire(sink, 0, uplift, 0, "");
    let erosion = b.add(
        "landscape_erosion",
        &[
            ("age", f(150000.0)),
            ("strength", f(0.6)),
            ("smoothing", f(0.2)),
            ("talus", f(34.0)),
            ("detail", f(0.25)),
            ("edge", e("lowered")),
        ],
        "Landscape Erosion: rain carves radial gullies down the flanks and spreads fans on the coastal plain.",
    );
    b.wire(sink, 0, erosion, 0, "");
    b.wire(uplift, 0, erosion, 1, "");
    b.wire(uplift, 1, erosion, 2, "");
    let crater = b.add_below(
        "crater",
        &[
            ("depth", f(320.0)),
            ("rim", f(60.0)),
            ("radius", f(400.0)),
            ("variation", f(0.3)),
        ],
        "A crater at the summit, younger than the gullies: the volcano is still active.",
    );
    let cr = b.add(
        "blend",
        &[("mode", e("add"))],
        "Blend adds the crater (negative in the middle) onto the worn cone.",
    );
    b.wire(erosion, 0, cr, 0, "");
    b.wire(crater, 0, cr, 1, "");
    let scree = b.add(
        "thermal_erode",
        &[("angle", f(34.0)), ("age", f(600.0)), ("rate", f(0.5))],
        "Thermal Erode: loose rock slides off the crater walls and settles as scree.",
    );
    b.wire(cr, 0, scree, 0, "");
    let (_, blend) = fine_detail(b, scree, 60.0, 6.0);
    let rivers = b.add(
        "rivers",
        &[
            ("min_area", f(0.7)),
            ("start_width", f(2.0)),
            ("mouth_width", f(40.0)),
            ("depth", f(1.5)),
            ("valley", f(0.15)),
            ("fill", f(0.8)),
            ("lake_depth", f(0.0)),
        ],
        "Narrow streams run down the gullies. Rivers goes last, after every node that changes the height.",
    );
    b.wire(blend, 0, rivers, 0, "");
    let colour = b.add(
        "surface_colour",
        &surface_params("volcanic", None, Some(0.0)),
        "Green lowlands, dark rock up the cone, sand where the land meets the sea.",
    );
    b.wire(rivers, 0, colour, 0, "");
    b.wire(erosion, 1, colour, 1, "The flow map darkens the gullies.");
    b.wire(
        scree,
        1,
        colour,
        2,
        "The scree map lightens loose rock below the crater rim.",
    );
    b.output(
        rivers,
        "Turn on Water at 0 m in the viewport to see the sea.",
    );
    b.promote(
        cone,
        "height",
        "Volcano height",
        600.0,
        3500.0,
        Unit::Metres,
        "Height of the summit.",
    );
    b.promote(
        crater,
        "radius",
        "Crater size",
        100.0,
        1200.0,
        Unit::Metres,
        "Width of the crater.",
    );
    b.promote(
        apron,
        "radius",
        "Island size",
        2000.0,
        5000.0,
        Unit::Metres,
        "How far the coastal plain reaches.",
    );
    b.promote(
        erosion,
        "age",
        "Rain",
        0.0,
        300000.0,
        Unit::Years,
        "How long it has rained.",
    );
    b.pattern(rough);
    vec![
        (
            "01-predict.toml".into(),
            Lesson {
                title: "Volcanic Island: predict".into(),
                advanced: false,
                steps: vec![
                    predict(
                        "What will happen if you bypass Crater?",
                        &[
                            "The summit becomes a plain peak",
                            "The island sinks",
                            "The gullies vanish",
                        ],
                        0,
                        "Crater only digs the summit.",
                        bypass(crater),
                    ),
                    predict(
                        "What will happen if you bypass the wide, low Mountain under the island (the apron)?",
                        &[
                            "The coastal plain drops under the sea and the island shrinks to the cone",
                            "The volcano gets taller",
                            "The crater fills in",
                        ],
                        0,
                        "The apron holds the lowlands above sea level.",
                        bypass(apron),
                    ),
                ],
            },
        ),
        (
            "02-modify.toml".into(),
            Lesson {
                title: "Volcanic Island: modify".into(),
                advanced: false,
                steps: vec![
                    modify(
                        "Make the crater at least 800 m wide.",
                        &["Crater size is the Radius on Crater."],
                        param_check(crater, "radius", Some(800.0), None),
                        Solution {
                            node: crater,
                            param: "radius".into(),
                            value: f(850.0),
                        },
                    ),
                    modify(
                        "Rain for longer: 200 000 years or more.",
                        &["Rain is the Duration on Landscape Erosion."],
                        param_check(erosion, "age", Some(200000.0), None),
                        Solution {
                            node: erosion,
                            param: "age".into(),
                            value: f(220000.0),
                        },
                    ),
                ],
            },
        ),
        (
            "03-wire.toml".into(),
            Lesson {
                title: "Volcanic Island: wire it up".into(),
                advanced: false,
                steps: vec![wire_step()],
            },
        ),
    ]
}

pub(super) fn alpine_range(b: &mut Builder) -> Vec<(String, Lesson)> {
    b.view(26.0, 290.0, 1.1, 24.0, 40.0, 0.9);
    b.project.meta.extent = Extent::square(8000.0);
    let ridges = b.add(
        "ridged_noise",
        &[
            ("scale", f(2800.0)),
            ("height", f(2000.0)),
            ("octaves", ParamValue::Int(7)),
            ("roughness", f(0.5)),
        ],
        "Ridged Noise makes sharp crests: the skeleton of a mountain range.",
    );
    let warp = b.add(
        "warp",
        &[("strength", f(500.0)), ("scale", f(3000.0))],
        "Warp bends the ridges into curves.",
    );
    b.wire(ridges, 0, warp, 0, "");
    let remap = b.add(
        "remap",
        &[("low", f(200.0)), ("high", f(2200.0)), ("curve", f(1.0))],
        "Remap sets the valley floors and the ridge tops to real heights.",
    );
    b.wire(warp, 0, remap, 0, "");
    let dome = b.add_below(
        "dome",
        &[("height", f(1300.0)), ("radius", f(5500.0))],
        "A broad dome lifts the middle of the range, so its valleys fall outwards to the edges.",
    );
    let base = b.add(
        "blend",
        &[("mode", e("add"))],
        "Add the dome under the ridges.",
    );
    b.wire(remap, 0, base, 0, "");
    b.wire(dome, 0, base, 1, "");
    let uplift = b.add(
        "uplift",
        &[("rate", f(1400.0)), ("hardness", f(0.3))],
        "Uplift turns the shape into how fast the rock rises: fastest under the high ridges.",
    );
    b.wire(base, 0, uplift, 0, "");
    let erosion = b.add(
        "landscape_erosion",
        &[
            ("age", f(1_000_000.0)),
            ("strength", f(1.0)),
            ("smoothing", f(0.3)),
            ("talus", f(38.0)),
            ("detail", f(0.15)),
            ("edge", e("fixed")),
        ],
        "Landscape Erosion lets rivers cut into the rising rock for a million years: a branching valley network between the ridges, which is what makes mountains look real.",
    );
    b.wire(base, 0, erosion, 0, "");
    b.wire(
        uplift,
        0,
        erosion,
        1,
        "The uplift rate goes into the second input.",
    );
    b.wire(
        uplift,
        1,
        erosion,
        2,
        "And the rock hardness into the third.",
    );
    let glacier = b.add_below(
        "glacial_carve",
        &[
            ("width", f(1200.0)),
            ("depth", f(120.0)),
            ("threshold", f(1900.0)),
            ("overdeepening", f(0.1)),
        ],
        "Glacial Carve gives the high valleys the U shape the ice left in them.",
    );
    b.wire(erosion, 0, glacier, 0, "");
    let scree = b.add(
        "thermal_erode",
        &[("angle", f(40.0)), ("age", f(2000.0)), ("rate", f(0.5))],
        "Thermal Erode crumbles the steepest faces into scree.",
    );
    b.wire(glacier, 0, scree, 0, "");
    let rivers = b.add(
        "rivers",
        &[
            ("min_area", f(0.4)),
            ("start_width", f(2.0)),
            ("mouth_width", f(50.0)),
            ("depth", f(4.0)),
            ("valley", f(0.3)),
            ("lake_depth", f(0.0)),
        ],
        "Rivers puts water in the valley bottoms: thin streams high up, wider rivers lower down.",
    );
    b.wire(scree, 0, rivers, 0, "Rivers goes last, after every node that changes the height, so its water lies on exactly the ground you see.");
    let colour = b.add(
        "surface_colour",
        &surface_params("alpine", Some(2200.0), None),
        "Alpine colours: meadow low down, scree and rock on the faces, snow above the snow line.",
    );
    b.wire(rivers, 0, colour, 0, "");
    b.wire(
        erosion,
        1,
        colour,
        1,
        "The flow map darkens the river channels.",
    );
    b.wire(
        scree,
        1,
        colour,
        2,
        "The scree map greys the foot of the faces.",
    );
    b.wire(
        erosion,
        2,
        colour,
        3,
        "The wear map shows where the rock is freshly cut.",
    );
    let send = b.add(
        "send_to_unreal",
        &[("resolution", ParamValue::Enum("2017".into()))],
        "Send the range to Unreal.",
    );
    b.wire(rivers, 0, send, 0, "");
    b.output(rivers, "");
    b.promote(
        remap,
        "high",
        "Ridge height",
        500.0,
        5000.0,
        Unit::Metres,
        "Height of the ridge tops before the dome lifts the middle of the range.",
    );
    b.promote(
        erosion,
        "age",
        "Erosion age",
        0.0,
        2_000_000.0,
        Unit::Years,
        "How long rivers have carved while the range rose.",
    );
    b.promote(
        colour,
        "snow_line",
        "Snow line",
        500.0,
        4000.0,
        Unit::Metres,
        "Height above which snow lies.",
    );
    b.promote(
        warp,
        "strength",
        "Curviness",
        0.0,
        1500.0,
        Unit::Metres,
        "How much the ridges bend.",
    );
    b.pattern(ridges);
    vec![
        (
            "01-predict.toml".into(),
            Lesson {
                title: "Alpine Range: predict".into(),
                advanced: false,
                steps: vec![
                    predict(
                        "What will happen if you bypass Landscape Erosion?",
                        &[
                            "No valley network; the ridges stay as the noise made them",
                            "The peaks get higher",
                            "Snow disappears",
                        ],
                        0,
                        "Landscape Erosion is the node that grows the branching valleys; the glacier and the scree only touch up what is already there.",
                        bypass(erosion),
                    ),
                    predict(
                        "What will happen if you bypass Warp?",
                        &[
                            "The ridges run straighter and more regular",
                            "The mountains vanish",
                            "The snow line moves",
                        ],
                        0,
                        "Warp only bends the pattern.",
                        bypass(warp),
                    ),
                ],
            },
        ),
        (
            "02-modify.toml".into(),
            Lesson {
                title: "Alpine Range: modify".into(),
                advanced: false,
                steps: vec![
                    modify(
                        "Lower the snow line so snow starts at 1000 m or below.",
                        &["Snow line is on Surface Colour."],
                        param_check(colour, "snow_line", None, Some(1000.0)),
                        Solution {
                            node: colour,
                            param: "snow_line".into(),
                            value: f(900.0),
                        },
                    ),
                    modify(
                        "Raise the ridges to at least 3500 m.",
                        &["Ridge height is the High on the Remap node."],
                        param_check(remap, "high", Some(3500.0), None),
                        Solution {
                            node: remap,
                            param: "high".into(),
                            value: f(3600.0),
                        },
                    ),
                ],
            },
        ),
        (
            "03-wire.toml".into(),
            Lesson {
                title: "Alpine Range: wire it up".into(),
                advanced: false,
                steps: vec![wire_step()],
            },
        ),
    ]
}

pub(super) fn fjord_coast(b: &mut Builder) -> Vec<(String, Lesson)> {
    b.view(26.0, 290.0, 1.1, 20.0, 40.0, 0.9);
    b.project.meta.extent = Extent::square(9000.0);
    let ridges = b.add(
        "ridged_noise",
        &[
            ("scale", f(3800.0)),
            ("height", f(1900.0)),
            ("octaves", ParamValue::Int(6)),
            ("roughness", f(0.5)),
            ("seed", ParamValue::Int(17)),
        ],
        "Sharp ridges.",
    );
    let warp = b.add(
        "warp",
        &[("strength", f(500.0)), ("scale", f(3000.0))],
        "Warp.",
    );
    b.wire(ridges, 0, warp, 0, "");
    let sink = b.add(
        "remap",
        &[("low", f(-100.0)), ("high", f(1500.0)), ("curve", f(1.5))],
        "Remap sets the mountains' height; the lowest valleys at the coast start just below the sea.",
    );
    b.wire(warp, 0, sink, 0, "");
    let tilt = b.add(
        "slope_ramp",
        &[("rise", f(900.0)), ("angle", f(0.0))],
        "Slope Ramp lifts the land inland, away from the coast on the left.",
    );
    let land = b.add("blend", &[("mode", e("add"))], "");
    b.wire(sink, 0, land, 0, "");
    b.wire(tilt, 0, land, 1, "");
    let course = b.add_below(
        "path",
        &[
            (
                tir_core::PATHS_PARAM,
                winding_course(9000.0, 0.0, 500.0, 1.5, 300.0),
            ),
            ("profile", e("Valley")),
            ("edge_m", f(900.0)),
            ("roughness", f(0.4)),
            ("roughness_size_m", f(800.0)),
            ("seed", ParamValue::Int(3)),
        ],
        "A Path draws the main fjord, from the mountains down to the sea.",
    );
    let floor = b.add(
        "remap",
        &[("low", f(-200.0)), ("high", f(500.0)), ("curve", f(1.0))],
        "Remap turns the same tilt into the floor of the old river valley: just below the sea at the coast, rising inland.",
    );
    b.wire(tilt, 0, floor, 0, "");
    let cut = b.add(
        "blend",
        &[("mode", e("min"))],
        "Along the Path the land drops to that floor: the valley the glacier later followed.",
    );
    b.wire(land, 0, cut, 0, "");
    b.wire(floor, 0, cut, 1, "");
    b.wire(course, 1, cut, 2, "The Path's mask says where.");
    let uplift = b.add_below(
        "uplift",
        &[("rate", f(600.0)), ("hardness", f(0.5))],
        "Uplift: the mountains rise slowly, fastest where they are highest.",
    );
    b.wire(cut, 0, uplift, 0, "");
    let landscape = b.add(
        "landscape_erosion",
        &[
            ("age", f(1000000.0)),
            ("strength", f(1.0)),
            ("smoothing", f(0.3)),
            ("talus", f(38.0)),
            ("detail", f(0.15)),
            ("edge", e("fixed")),
        ],
        "Landscape Erosion: before the ice ages, rivers cut branching valleys down to the sea.",
    );
    b.wire(cut, 0, landscape, 0, "");
    b.wire(uplift, 0, landscape, 1, "");
    b.wire(uplift, 1, landscape, 2, "");
    let ice = b.add(
        "glacial_carve",
        &[
            (
                tir_core::PATHS_PARAM,
                winding_course(9000.0, 0.0, 500.0, 1.5, 300.0),
            ),
            ("width", f(1200.0)),
            ("depth", f(500.0)),
            ("overdeepening", f(0.2)),
            ("seed", ParamValue::Int(4)),
        ],
        "Glacial Carve: a glacier ground the main valley into a deep U-shaped trough, far below today's sea level.",
    );
    b.wire(landscape, 0, ice, 0, "");
    let scree = b.add(
        "thermal_erode",
        &[("angle", f(40.0)), ("age", f(500.0)), ("rate", f(0.5))],
        "Thermal Erode: rock falls from the steep trough walls and settles as scree.",
    );
    b.wire(ice, 0, scree, 0, "");
    let (_, blend) = fine_detail(b, scree, 120.0, 4.0);
    let rivers = b.add(
        "rivers",
        &[
            ("min_area", f(0.8)),
            ("start_width", f(3.0)),
            ("mouth_width", f(60.0)),
            ("depth", f(2.0)),
            ("valley", f(0.3)),
            ("fill", f(0.8)),
            ("lake_depth", f(30.0)),
            ("guide_width", f(600.0)),
            ("guide_strength", f(1.0)),
        ],
        "Rivers run down the valleys into the fjord. Rivers goes last, after every node that changes the height, so its water lies on exactly the ground you see.",
    );
    b.wire(blend, 0, rivers, 0, "");
    b.wire(
        course,
        1,
        rivers,
        1,
        "The Path's mask leads the main river.",
    );
    let sea = b.add(
        "sea",
        &[("level", f(0.0)), ("shore", f(12.0))],
        "The sea floods the trough: a fjord.",
    );
    b.wire(rivers, 0, sea, 0, "");
    b.wire(rivers, 1, sea, 1, "River water joins the sea.");
    let colour = b.add(
        "surface_colour",
        &surface_params("alpine", Some(1000.0), Some(0.0)),
        "Alpine colours, snow above 1000 m.",
    );
    b.wire(rivers, 0, colour, 0, "");
    b.wire(
        landscape,
        1,
        colour,
        1,
        "The flow map darkens the river channels.",
    );
    b.wire(
        scree,
        1,
        colour,
        2,
        "The scree map colours the loose rock under the walls.",
    );
    b.output(rivers, "");
    b.promote(
        ice,
        "depth",
        "Sea depth",
        200.0,
        1200.0,
        Unit::Metres,
        "How deep the glacier cut the fjord: the deeper, the further the sea reaches inland.",
    );
    b.promote(
        sink,
        "high",
        "Mountain height",
        600.0,
        3500.0,
        Unit::Metres,
        "Height of the ridges.",
    );
    b.promote(
        landscape,
        "age",
        "Weathering",
        100000.0,
        2000000.0,
        Unit::Years,
        "How long rivers cut the valleys before the ice came.",
    );
    b.pattern(ridges);
    short_lessons(
        "Fjord Coast",
        "What will happen if you bypass Glacial Carve?",
        &[
            "The sea leaves the valley: only a river valley is left above the sea",
            "The mountains get sharper",
            "The snow line rises",
        ],
        "The glacier dug the trough far below sea level; when the ice melted, the sea flowed in.",
        ice,
        (
            sink,
            "high",
            "Raise the mountains to 2500 m or more.",
            "Mountain height is the New highest on the Remap after Warp.",
            2500.0,
            2600.0,
        ),
    )
}

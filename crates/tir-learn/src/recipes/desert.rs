//! Dry-land recipes: mesas, sand sea, canyonlands and badlands.

use super::builder::*;
use crate::lesson::{Lesson, Solution};
use tir_core::{Action, Extent, ParamValue, PinRef, Unit, Wire};

pub(super) fn desert_mesas(b: &mut Builder) -> Vec<(String, Lesson)> {
    b.view(30.0, 300.0, 0.8, 20.0, 35.0, 0.85);
    let base = b.add(
        "fractal_noise",
        &[
            ("scale", f(2800.0)),
            ("height", f(1000.0)),
            ("octaves", ParamValue::Int(3)),
            ("seed", ParamValue::Int(5)),
        ],
        "Big soft noise decides where the plateau remnants will stand.",
    );
    let warp = b.add(
        "warp",
        &[
            ("strength", f(600.0)),
            ("scale", f(1200.0)),
            ("octaves", ParamValue::Int(3)),
        ],
        "Warp twists the blobs into irregular outlines with bays and headlands.",
    );
    b.wire(base, 0, warp, 0, "");
    let foot = b.add(
        "height_select",
        &[("min", f(560.0)), ("max", f(9000.0)), ("softness", f(1.0))],
        "Height Select turns the high parts of the noise into a mask: the footprint of each mesa.",
    );
    b.wire(warp, 0, foot, 0, "");
    let plateau = b.add(
        "plateau",
        &[
            ("top", f(420.0)),
            ("floor", f(100.0)),
            ("cliff", f(0.4)),
            ("apron", f(30.0)),
        ],
        "Plateau raises the footprint into a flat top with a steep caprock cliff and a scree apron below it. Its second output marks the hard caprock.",
    );
    b.wire(foot, 0, plateau, 0, "");
    let plain = b.add_below(
        "fractal_noise",
        &[
            ("scale", f(1200.0)),
            ("height", f(90.0)),
            ("octaves", ParamValue::Int(4)),
            ("seed", ParamValue::Int(9)),
        ],
        "Gentle noise so the plain is not a snooker table.",
    );
    let sum = b.add("blend", &[("mode", e("add"))], "Add the plain noise.");
    b.wire(plateau, 0, sum, 0, "");
    b.wire(plain, 0, sum, 1, "");
    let tilt = b.add_below(
        "slope_ramp",
        &[("rise", f(60.0)), ("angle", f(20.0))],
        "A slight tilt across the whole scene gives the washes somewhere to drain to.",
    );
    let tilted = b.add("blend", &[("mode", e("add"))], "Add the tilt.");
    b.wire(sum, 0, tilted, 0, "");
    b.wire(tilt, 0, tilted, 1, "");
    let strata = b.add_below(
        "strata",
        &[
            ("thickness", f(30.0)),
            ("variation", f(0.6)),
            ("contrast", f(0.4)),
            ("roughness", f(0.3)),
            ("seed", ParamValue::Int(3)),
        ],
        "Strata describes the rock layers: some hard, some soft. The soft ones weather back into benches.",
    );
    b.wire(tilted, 0, strata, 0, "");
    let uplift = b.add(
        "uplift",
        &[("rate", f(150.0)), ("hardness", f(0.3))],
        "Uplift raises the land slowly, fastest under the mesas. Its hardness comes from the caprock.",
    );
    b.wire(
        plateau,
        0,
        uplift,
        0,
        "The Plateau's height is the uplift guide.",
    );
    b.wire(
        plateau,
        1,
        uplift,
        1,
        "The caprock is the hard rock: it keeps the mesa tops flat while the plain wears down.",
    );
    let landscape = b.add(
        "landscape_erosion",
        &[
            ("age", f(200000.0)),
            ("strength", f(0.5)),
            ("smoothing", f(0.1)),
            ("talus", f(40.0)),
            ("cell", f(30.0)),
            ("edge", e("outlets")),
            ("detail", f(0.9)),
        ],
        "Landscape Erosion cuts washes across the plain while the caprock holds the mesas up: the cliffs retreat, they do not melt.",
    );
    b.wire(tilted, 0, landscape, 0, "");
    b.wire(
        uplift,
        0,
        landscape,
        1,
        "The uplift rate goes into the second input.",
    );
    b.wire(
        uplift,
        1,
        landscape,
        2,
        "And the caprock hardness into the third.",
    );
    let scree = b.add(
        "thermal_erode",
        &[("angle", f(45.0)), ("age", f(2000.0)), ("rate", f(0.5))],
        "Thermal Erode crumbles the soft layers on the cliffs into scree; Strata says which layers are soft.",
    );
    b.wire(landscape, 0, scree, 0, "");
    b.wire(
        strata,
        0,
        scree,
        1,
        "Hardness from Strata: hard layers stand as cliff bands.",
    );
    let (_, blend) = fine_detail(b, scree, 60.0, 3.0);
    let colour = b.add(
        "surface_colour",
        &surface_params("desert", None, None),
        "Desert colours: sand on the flats, red rock on the cliffs.",
    );
    b.wire(blend, 0, colour, 0, "");
    b.wire(landscape, 1, colour, 1, "The flow map darkens the washes.");
    b.wire(
        scree,
        1,
        colour,
        2,
        "The scree map greys the foot of the cliffs.",
    );
    b.wire(
        landscape,
        2,
        colour,
        3,
        "The wear map shows freshly cut rock.",
    );
    b.output(blend, "");
    b.promote(
        plateau,
        "top",
        "Mesa height",
        200.0,
        900.0,
        Unit::Metres,
        "Height of the flat tops.",
    );
    b.promote(
        base,
        "scale",
        "Mesa spacing",
        1200.0,
        6000.0,
        Unit::Metres,
        "Distance between mesas.",
    );
    b.promote(
        strata,
        "thickness",
        "Rock layer thickness",
        8.0,
        120.0,
        Unit::Metres,
        "Vertical distance between the rock layers.",
    );
    b.promote(
        landscape,
        "age",
        "Weathering",
        0.0,
        500000.0,
        Unit::Years,
        "How long rain and washes have worn the plain between the mesas.",
    );
    b.pattern(base);
    vec![
        (
            "01-predict.toml".into(),
            Lesson {
                title: "Desert Mesas: predict".into(),
                advanced: false,
                steps: vec![
                    predict(
                        "What will happen if you bypass Plateau?",
                        &[
                            "The mesas vanish: the mask passes straight through as a flat sheet",
                            "The mesas become wider",
                            "The colour changes",
                        ],
                        0,
                        "Plateau is what turns the footprint mask into tall flat-topped rock.",
                        bypass(plateau),
                    ),
                    predict(
                        "What will happen if you disconnect Strata from Thermal Erode?",
                        &[
                            "The cliff bands fade: every layer crumbles the same way",
                            "The mesas become taller",
                            "The plains get bumpy",
                        ],
                        0,
                        "Strata only tells Thermal Erode which layers are hard; without it the rock weathers alike.",
                        Action::Disconnect {
                            wire: Wire {
                                from: PinRef {
                                    node: strata,
                                    pin: 0,
                                },
                                to: PinRef {
                                    node: scree,
                                    pin: 1,
                                },
                            },
                        },
                    ),
                ],
            },
        ),
        (
            "02-modify.toml".into(),
            Lesson {
                title: "Desert Mesas: modify".into(),
                advanced: false,
                steps: vec![modify(
                    "Make the rock layers thicker: 60 m or more.",
                    &["Rock layer thickness is the Layer thickness on Strata."],
                    param_check(strata, "thickness", Some(60.0), None),
                    Solution {
                        node: strata,
                        param: "thickness".into(),
                        value: f(70.0),
                    },
                )],
            },
        ),
        (
            "03-wire.toml".into(),
            Lesson {
                title: "Desert Mesas: wire it up".into(),
                advanced: false,
                steps: vec![wire_step()],
            },
        ),
    ]
}

pub(super) fn sand_sea(b: &mut Builder) -> Vec<(String, Lesson)> {
    b.view(16.0, 240.0, 0.7, 16.0, 30.0, 0.75);
    b.project.meta.extent = Extent::square(8000.0);
    let big = b.add(
        "dunes",
        &[
            ("wavelength", f(1500.0)),
            ("height", f(110.0)),
            ("wind_bearing", f(120.0)),
            ("wind_spread", f(30.0)),
            ("form", e("transverse")),
            ("seed", ParamValue::Int(2)),
            ("variation", f(0.45)),
        ],
        "Big crescentic dunes, over a kilometre apart, their crests lying across the wind.",
    );
    let small = b.add_below(
        "dunes",
        &[
            ("wavelength", f(260.0)),
            ("height", f(7.0)),
            ("wind_bearing", f(114.0)),
            ("wind_spread", f(35.0)),
            ("form", e("transverse")),
            ("seed", ParamValue::Int(5)),
            ("variation", f(0.4)),
        ],
        "Small dunes, to climb the backs of the big ones.",
    );
    let on_big = b.add(
        "blend",
        &[("mode", e("multiply"))],
        "Multiply scales the small dunes by the big dunes' height, so they fade out in the hollows.",
    );
    b.wire(small, 0, on_big, 0, "");
    b.wire(big, 0, on_big, 1, "");
    let gentle = b.add_below(
        "slope_select",
        &[("min", f(0.0)), ("max", f(16.0)), ("softness", f(6.0))],
        "Gentle ground only: keeps the small dunes off the big dunes' steep slip faces.",
    );
    b.wire(big, 0, gentle, 0, "");
    let sum = b.add(
        "blend",
        &[("mode", e("add"))],
        "Add the small dunes on the big dunes' windward backs.",
    );
    b.wire(big, 0, sum, 0, "");
    b.wire(on_big, 0, sum, 1, "");
    b.wire(gentle, 0, sum, 2, "");
    let sand = b.add_below(
        "height_select",
        &[
            ("min", f(-1000.0)),
            ("max", f(100000.0)),
            ("softness", f(1.0)),
        ],
        "All of it is loose sand.",
    );
    b.wire(sum, 0, sand, 0, "");
    let colour = b.add(
        "surface_colour",
        &{
            let mut p = surface_params("desert", None, None);
            p.push(("variation", f(0.5)));
            p
        },
        "Sand colours: warm ochre, darker on the slip faces and in the hollows.",
    );
    b.wire(sum, 0, colour, 0, "");
    b.wire(sand, 0, colour, 4, "");
    b.output(sum, "");
    b.promote(
        big,
        "height",
        "Dune height",
        10.0,
        300.0,
        Unit::Metres,
        "Height of the big dunes.",
    );
    b.promote(
        big,
        "wind_bearing",
        "Wind direction",
        0.0,
        360.0,
        Unit::Degrees,
        "Which way the wind blows; the steep faces are downwind.",
    );
    b.promote(
        small,
        "wavelength",
        "Small dune spacing",
        50.0,
        800.0,
        Unit::Metres,
        "Distance between the small dunes.",
    );
    b.pattern(big);
    short_lessons(
        "Sand Sea",
        "What will happen if you bypass the small Dunes node?",
        &[
            "Only the big smooth dunes remain",
            "The dunes get taller",
            "The wind changes direction",
        ],
        "The small dunes are a separate layer added on top.",
        small,
        (
            big,
            "height",
            "Make the big dunes at least 200 m tall.",
            "Dune height is the Height on the first Dunes node.",
            200.0,
            220.0,
        ),
    )
}

pub(super) fn canyonlands(b: &mut Builder) -> Vec<(String, Lesson)> {
    b.view(34.0, 300.0, 0.8, 22.0, 35.0, 0.8);
    b.project.meta.extent = Extent::square(8000.0);
    let base = b.add(
        "fractal_noise",
        &[
            ("scale", f(2600.0)),
            ("height", f(160.0)),
            ("octaves", ParamValue::Int(8)),
            ("seed", ParamValue::Int(6)),
        ],
        "A high, almost flat plateau.",
    );
    let lift = b.add(
        "remap",
        &[("low", f(700.0)), ("high", f(860.0)), ("curve", f(1.0))],
        "Remap puts the plateau between 700 m and 860 m.",
    );
    b.wire(base, 0, lift, 0, "");
    let tilt = b.add_below(
        "slope_ramp",
        &[("rise", f(260.0)), ("angle", f(35.0))],
        "A tilt so the rivers all run one way, off the plateau.",
    );
    let sum = b.add("blend", &[("mode", e("add"))], "");
    b.wire(lift, 0, sum, 0, "");
    b.wire(tilt, 0, sum, 1, "");
    let course = b.add_below(
        "path",
        &[
            (
                tir_core::PATHS_PARAM,
                winding_course(8000.0, 35.0, 700.0, 2.5, 100.0),
            ),
            ("profile", e("Valley")),
            ("edge_m", f(250.0)),
            ("roughness", f(0.6)),
            ("roughness_size_m", f(500.0)),
            ("seed", ParamValue::Int(7)),
        ],
        "A Path draws the main river's course down the tilt: the line the big canyon follows.",
    );
    let walls = b.add(
        "remap",
        &[("low", f(450.0)), ("high", f(0.0)), ("curve", f(1.0))],
        "Remap turns the path into how deep the river had cut when the plateau began to rise.",
    );
    b.wire(course, 0, walls, 0, "");
    let cut = b.add(
        "blend",
        &[("mode", e("subtract"))],
        "The river's old valley is taken out of the plateau.",
    );
    b.wire(sum, 0, cut, 0, "");
    b.wire(walls, 0, cut, 1, "");
    let drain = b.add(
        "fill_sinks",
        &[("max_depth", f(9000.0))],
        "Fill Sinks lets every hollow drain, so the river runs downhill all the way.",
    );
    b.wire(cut, 0, drain, 0, "");
    let uplift = b.add_below(
        "uplift",
        &[("rate", f(450.0)), ("hardness", f(0.45))],
        "Uplift lifts the whole plateau slowly while the river holds its course, as the Colorado Plateau rose around the Colorado River.",
    );
    b.wire(
        course,
        0,
        uplift,
        0,
        "The river line is the low point of the uplift: it stays put.",
    );
    let landscape = b.add(
        "landscape_erosion",
        &[
            ("age", f(650000.0)),
            ("strength", f(0.5)),
            ("smoothing", f(0.1)),
            ("talus", f(60.0)),
            ("detail", f(0.8)),
        ],
        "Landscape Erosion lets the rivers cut down as the land rises: side canyons grow back into the plateau from the main gorge.",
    );
    b.wire(drain, 0, landscape, 0, "");
    b.wire(uplift, 0, landscape, 1, "");
    b.wire(
        uplift,
        1,
        landscape,
        2,
        "Hardness from Uplift: harder rock keeps more of the plateau.",
    );
    let strata = b.add_below(
        "strata",
        &[
            ("thickness", f(45.0)),
            ("variation", f(0.9)),
            ("contrast", f(0.9)),
            ("roughness", f(0.25)),
            ("seed", ParamValue::Int(9)),
        ],
        "Rock layers for the canyon walls.",
    );
    b.wire(landscape, 0, strata, 0, "");
    let erosion = b.add(
        "surface_erosion",
        &[
            ("age", f(20000.0)),
            ("strength", f(0.5)),
            ("spacing", f(80.0)),
            ("talus", f(60.0)),
            ("deposition", f(0.4)),
            ("detail", f(0.6)),
        ],
        "Surface Erosion wears the walls into steps along the hard layers and gullies the rim.",
    );
    b.wire(landscape, 0, erosion, 0, "");
    b.wire(strata, 0, erosion, 1, "Hardness from Strata.");
    let (_, blend) = fine_detail(b, erosion, 80.0, 5.0);
    let river = b.add(
        "rivers",
        &[
            ("min_area", f(1.2)),
            ("start_width", f(4.0)),
            ("mouth_width", f(80.0)),
            ("depth", f(3.0)),
            ("valley", f(0.3)),
            ("fill", f(0.6)),
            ("lake_depth", f(0.0)),
            ("guide_width", f(300.0)),
            ("guide_strength", f(1.0)),
        ],
        "Rivers lays the river on the finished canyon floor, led by the Path. Rivers goes last, after every node that changes the height, so its water lies on exactly the ground you see.",
    );
    b.wire(blend, 0, river, 0, "");
    b.wire(course, 1, river, 1, "The Path's mask is the river's guide.");
    colour_from(
        b,
        river,
        erosion,
        "desert",
        None,
        None,
        "Red rock, pale sand on the rim.",
    );
    b.output(river, "");
    b.promote(
        walls,
        "low",
        "Canyon depth",
        150.0,
        800.0,
        Unit::Metres,
        "How deep the main canyon is cut below the plateau; rising land deepens it further.",
    );
    b.promote(
        landscape,
        "strength",
        "Gorge density",
        0.1,
        1.0,
        Unit::Ratio,
        "Higher numbers mean more and deeper side canyons.",
    );
    b.promote(
        strata,
        "thickness",
        "Layer thickness",
        10.0,
        150.0,
        Unit::Metres,
        "Thickness of the rock layers in the walls.",
    );
    b.pattern(base);
    short_lessons(
        "Canyonlands",
        "What will happen if you bypass Landscape Erosion?",
        &[
            "The side canyons vanish and only the main gorge is left",
            "The plateau turns into mountains",
            "The river dries up",
        ],
        "The side canyons are cut by the streams that run into the main gorge while the plateau rises; Strata and Surface Erosion only dress their walls.",
        landscape,
        (
            walls,
            "low",
            "Cut the main canyon deeper: Canyon depth 600 m or more.",
            "Canyon depth is the New lowest on the Remap after the Path.",
            600.0,
            650.0,
        ),
    )
}

pub(super) fn badlands(b: &mut Builder) -> Vec<(String, Lesson)> {
    b.view(28.0, 290.0, 0.8, 20.0, 40.0, 0.8);
    let base = b.add(
        "fractal_noise",
        &[
            ("scale", f(1600.0)),
            ("height", f(700.0)),
            ("octaves", ParamValue::Int(4)),
            ("seed", ParamValue::Int(14)),
        ],
        "Low soft hills of mudstone.",
    );
    let tilt = b.add_below(
        "slope_ramp",
        &[("rise", f(150.0)), ("angle", f(300.0))],
        "A tilt gives the gullies somewhere to drain.",
    );
    let sum = b.add("blend", &[("mode", e("add"))], "");
    b.wire(base, 0, sum, 0, "");
    b.wire(tilt, 0, sum, 1, "");
    let strata = b.add_below(
        "strata",
        &[
            ("thickness", f(12.0)),
            ("variation", f(0.4)),
            ("contrast", f(0.45)),
            ("roughness", f(0.2)),
            ("seed", ParamValue::Int(4)),
        ],
        "Thin striped layers, some much softer than others.",
    );
    b.wire(sum, 0, strata, 0, "");
    let uplift = b.add(
        "uplift",
        &[("rate", f(1500.0)), ("hardness", f(0.3))],
        "Uplift raises the hills while the streams cut down into them.",
    );
    b.wire(base, 0, uplift, 0, "The hills are the uplift guide.");
    b.wire(strata, 0, uplift, 1, "Hardness from Strata.");
    let landscape = b.add(
        "landscape_erosion",
        &[
            ("age", f(300000.0)),
            ("strength", f(1.0)),
            ("smoothing", f(0.02)),
            ("talus", f(45.0)),
            ("cell", f(30.0)),
            ("edge", e("outlets")),
            ("detail", f(1.0)),
        ],
        "Landscape Erosion cuts the branching valley network: soft rock, almost no soil creep.",
    );
    b.wire(sum, 0, landscape, 0, "");
    b.wire(uplift, 0, landscape, 1, "");
    b.wire(uplift, 1, landscape, 2, "");
    let erosion = b.add(
        "erosion",
        &[
            ("age", f(60000.0)),
            ("strength", f(1.0)),
            ("smoothing", f(0.06)),
            ("talus", f(50.0)),
            ("deposition", f(0.1)),
            ("detail", f(1.0)),
        ],
        "Heavy rain cuts dense gullies into the valley sides: the knife-edge ridges between them stay sharp.",
    );
    b.wire(landscape, 0, erosion, 0, "");
    b.wire(strata, 0, erosion, 1, "Hard stripes hold out as ledges.");
    let scree = b.add(
        "thermal_erode",
        &[("angle", f(45.0)), ("age", f(1000.0)), ("rate", f(0.5))],
        "Thermal Erode lets loose mud slide off the steepest walls.",
    );
    b.wire(erosion, 0, scree, 0, "");
    let (_, blend) = fine_detail(b, scree, 120.0, 3.0);
    let colour = b.add(
        "surface_colour",
        &surface_params("desert", None, None),
        "Grey-red mudstone stripes.",
    );
    b.wire(blend, 0, colour, 0, "");
    b.wire(
        erosion,
        1,
        colour,
        1,
        "The flow map darkens the gully floors.",
    );
    b.wire(scree, 1, colour, 2, "The scree map marks the slumped mud.");
    b.wire(
        landscape,
        2,
        colour,
        3,
        "The wear map shows freshly cut rock.",
    );
    b.output(blend, "");
    b.promote(
        erosion,
        "age",
        "Rain",
        0.0,
        600000.0,
        Unit::Years,
        "How long the storms have been cutting gullies.",
    );
    b.promote(
        strata,
        "thickness",
        "Stripe thickness",
        4.0,
        60.0,
        Unit::Metres,
        "Thickness of the rock stripes.",
    );
    b.promote(
        base,
        "height",
        "Relief",
        100.0,
        800.0,
        Unit::Metres,
        "Height of the hills before the rain.",
    );
    b.pattern(base);
    short_lessons(
        "Badlands",
        "What will happen if you bypass Erosion?",
        &[
            "The dense gullies vanish and only the broad valleys are left",
            "The hills get taller",
            "The stripes change colour",
        ],
        "Landscape Erosion cuts the main valleys; Erosion cuts the dense gullies into their soft sides.",
        erosion,
        (
            erosion,
            "age",
            "Rain for longer: 150 000 years or more.",
            "Rain is the Age on Erosion.",
            150000.0,
            160000.0,
        ),
    )
}

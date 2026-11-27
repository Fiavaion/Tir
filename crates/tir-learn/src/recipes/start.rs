//! Start from Shapes: a flat plain with one sphere on it, eroded, with rivers, colour and woods.
//! The student moves, resizes or adds shapes in the 3D view and watches the erosion follow.

use super::builder::*;
use crate::lesson::Lesson;
use tir_core::{ParamValue, SHAPES_PARAM, Shape, ShapeKind, ShapeList, Unit};

/// The map's side, metres.
const SIZE: f32 = 8000.0;

pub(super) fn start_shapes(b: &mut Builder) -> Vec<(String, Lesson)> {
    b.project.meta.extent = tir_core::Extent::square(SIZE);
    b.view(30.0, 150.0, 1.1, 26.0, 40.0, 0.6);
    let plane = b.add(
        "plane",
        &[("height", f(100.0))],
        "Start with flat ground 100 m above the sea.",
    );
    let mut sphere = Shape::default_at(ShapeKind::Sphere, [SIZE / 2.0, SIZE / 2.0], 100.0, 1);
    sphere.width_m = 3000.0;
    sphere.length_m = 3000.0;
    sphere.height_m = 1200.0;
    let shapes = b.add(
        "shapes",
        &[(
            SHAPES_PARAM,
            ParamValue::Shapes(ShapeList::new(vec![sphere])),
        )],
        "Shapes lays simple shapes on the ground: here one sphere, 3 km across and 1200 m high. Select this node in Advanced mode to move it, resize it or add more in the 3D view.",
    );
    b.wire(
        plane,
        0,
        shapes,
        0,
        "Wire the plane into Shapes, so the sphere sits on it.",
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
        "Erosion lets rain work on the sphere: streams cut gullies down its sides and ridges stand between them.",
    );
    b.wire(shapes, 0, erosion, 0, "");
    let rivers = b.add(
        "rivers",
        &[
            ("min_area", f(0.6)),
            ("start_width", f(2.0)),
            ("mouth_width", f(30.0)),
            ("depth", f(3.0)),
            ("valley", f(0.3)),
        ],
        "Rivers gives the streams running off the hill a real channel and water.",
    );
    b.wire(
        erosion,
        0,
        rivers,
        0,
        "Rivers goes last, after every node that changes the height.",
    );
    let colour = colour_from(
        b,
        rivers,
        erosion,
        "temperate",
        None,
        None,
        "Surface Colour paints grass, woods, rock on the steep sides and wet ground along the streams.",
    );
    let scatter = b.add(
        "foliage_scatter",
        &[
            ("spacing_1", f(6.0)),
            ("clearance_1", f(3.0)),
            ("spacing_2", f(8.0)),
            ("clearance_2", f(4.0)),
            ("spacing_6", f(5.0)),
            ("max_instances", ParamValue::Int(400000)),
        ],
        "Foliage Scatter plants trees and rocks where Surface Colour paints woods and scree.",
    );
    b.wire(rivers, 0, scatter, 0, "");
    b.wire(
        colour,
        1,
        scatter,
        1,
        "Surface Colour's Conifers output says where the conifers grow.",
    );
    b.wire(
        colour,
        2,
        scatter,
        2,
        "Its Broadleaves output, the broadleaf trees.",
    );
    b.wire(colour, 3, scatter, 6, "Its Scree output, the rocks.");
    let send = b.add(
        "send_to_unreal",
        &[],
        "Send to Unreal pushes the height to a landscape, with the trees and rocks.",
    );
    b.wire(rivers, 0, send, 0, "");
    b.output(rivers, "The viewport shows the eroded hill.");
    b.promote(
        plane,
        "height",
        "Ground level",
        0.0,
        1000.0,
        Unit::Metres,
        "How high the flat ground stands above the sea.",
    );
    b.promote(
        erosion,
        "age",
        "Weathering",
        0.0,
        400_000.0,
        Unit::Years,
        "How long rain has worked on the shapes.",
    );
    b.promote(
        erosion,
        "strength",
        "Erosion strength",
        0.0,
        1.0,
        Unit::Ratio,
        "How hard the streams cut.",
    );
    b.pattern(erosion);
    short_lessons(
        "Start from Shapes",
        "What will happen if you bypass Erosion?",
        &[
            "The hill turns back into a smooth sphere with no valleys",
            "The hill disappears",
            "The ground turns to water",
        ],
        "Shapes only lays the sphere down; Erosion is what carves the valleys into it.",
        erosion,
        (
            erosion,
            "age",
            "Let the rain work longer: Weathering 300,000 years or more.",
            "Weathering is the Age parameter on Erosion.",
            300_000.0,
            350_000.0,
        ),
    )
}

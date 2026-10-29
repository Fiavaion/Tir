//! Shipped Recipes (FR-L1). Each is built through the construction log with captions so Replay
//! shows it assembling, carries promoted sliders for the Simple view, and ships lesson scripts.

use crate::lesson::{Check, Lesson, Solution, Step, StepKind};
use anyhow::Result;
use std::path::Path;
use tir_core::{Action, Extent, Node, NodeId, ParamValue, PinRef, Unit, Wire};
use tir_project::{Project, Promoted};

#[derive(Clone, Debug)]
pub struct Recipe {
    pub slug: &'static str,
    pub name: &'static str,
    pub grade: &'static str,
    pub description: &'static str,
}

pub fn all_recipes() -> Vec<Recipe> {
    vec![
        Recipe {
            slug: "rolling-hills",
            name: "Rolling Hills",
            grade: "starter",
            description: "Gentle green hills: noise, a warp and a little erosion.",
        },
        Recipe {
            slug: "desert-mesas",
            name: "Desert Mesas",
            grade: "starter",
            description: "Flat-topped mesas with layered cliffs, gullied by erosion.",
        },
        Recipe {
            slug: "volcanic-island",
            name: "Volcanic Island",
            grade: "explorer",
            description: "A cone with a crater, faded to the sea by an island mask, then rained on.",
        },
        Recipe {
            slug: "alpine-range",
            name: "Alpine Range",
            grade: "explorer",
            description: "Ridged peaks carved by rivers, snow above the snow line.",
        },
        Recipe {
            slug: "river-valley",
            name: "River Valley",
            grade: "builder",
            description: "A tilted plain carved by long rain, with wetness driving the colours.",
        },
    ]
}

/// Build a Recipe into `dir` (a `*.tir/` folder) and return the saved project.
pub fn build_recipe(slug: &str, dir: &Path) -> Result<Project> {
    let recipe = all_recipes()
        .into_iter()
        .find(|r| r.slug == slug)
        .ok_or_else(|| anyhow::anyhow!("no recipe `{slug}`"))?;
    let mut b = Builder::new(&recipe);
    let lessons = match slug {
        "rolling-hills" => rolling_hills(&mut b),
        "desert-mesas" => desert_mesas(&mut b),
        "volcanic-island" => volcanic_island(&mut b),
        "alpine-range" => alpine_range(&mut b),
        "river-valley" => river_valley(&mut b),
        _ => unreachable!(),
    };
    let mut p = b.project;
    p.save(dir)?;
    for (name, lesson) in lessons {
        std::fs::write(dir.join("lessons").join(name), lesson.to_toml()?)?;
    }
    Ok(p)
}

struct Builder {
    project: Project,
    cursor: [f32; 2],
}

fn f(v: f32) -> ParamValue {
    ParamValue::Float(v)
}
fn e(s: &str) -> ParamValue {
    ParamValue::Enum(s.into())
}

impl Builder {
    fn new(r: &Recipe) -> Self {
        let mut project = Project::new(r.name);
        project.meta.description = r.description.into();
        project.meta.grade = r.grade.into();
        project.meta.extent = Extent::square(6000.0);
        Builder {
            project,
            cursor: [40.0, 120.0],
        }
    }

    /// Add a node to the right of the previous one.
    fn add(&mut self, type_id: &str, params: &[(&str, ParamValue)], caption: &str) -> NodeId {
        let id = self.project.graph.alloc_id();
        let node = Node {
            id,
            type_id: type_id.into(),
            params: params
                .iter()
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect(),
            pos: self.cursor,
            bypass: false,
            note: String::new(),
        };
        self.cursor[0] += 240.0;
        self.project
            .history
            .apply_captioned(&mut self.project.graph, Action::AddNode { node }, caption)
            .unwrap();
        id
    }

    /// Add a node on a new row below.
    fn add_below(&mut self, type_id: &str, params: &[(&str, ParamValue)], caption: &str) -> NodeId {
        self.cursor[1] += 220.0;
        self.cursor[0] -= 240.0;
        self.add(type_id, params, caption)
    }

    fn wire(&mut self, from: NodeId, out: u16, to: NodeId, input: u16, caption: &str) {
        let wire = Wire {
            from: PinRef {
                node: from,
                pin: out,
            },
            to: PinRef {
                node: to,
                pin: input,
            },
        };
        self.project
            .history
            .apply_captioned(&mut self.project.graph, Action::Connect { wire }, caption)
            .unwrap();
    }

    fn output(&mut self, node: NodeId, caption: &str) {
        let old = self.project.graph.output;
        self.project
            .history
            .apply_captioned(
                &mut self.project.graph,
                Action::SetOutput {
                    old,
                    new: Some(node),
                },
                caption,
            )
            .unwrap();
    }

    #[allow(clippy::too_many_arguments)]
    fn promote(
        &mut self,
        node: NodeId,
        param: &str,
        label: &str,
        min: f32,
        max: f32,
        unit: Unit,
        help: &str,
    ) {
        self.project.promoted.push(Promoted {
            node,
            param: param.into(),
            label: label.into(),
            min,
            max,
            unit,
            help: help.into(),
        });
    }
}

fn predict(prompt: &str, options: &[&str], answer: usize, explain: &str, action: Action) -> Step {
    Step {
        kind: StepKind::Predict,
        prompt: prompt.into(),
        options: options.iter().map(|s| s.to_string()).collect(),
        answer: Some(answer),
        explain: explain.into(),
        action: Some(action),
        hints: vec![],
        check: None,
        solution: None,
    }
}

fn modify(prompt: &str, hints: &[&str], check: Check, solution: Solution) -> Step {
    Step {
        kind: StepKind::Modify,
        prompt: prompt.into(),
        options: vec![],
        answer: None,
        explain: String::new(),
        action: None,
        hints: hints.iter().map(|s| s.to_string()).collect(),
        check: Some(check),
        solution: Some(solution),
    }
}

fn wire_step() -> Step {
    Step { kind: StepKind::Wire, prompt: "All the wires have been removed. Reconnect the nodes so the terrain comes back. Any wiring that gives the same result counts.".into(), options: vec![], answer: None, explain: String::new(), action: None, hints: vec!["Start from the noise on the left and follow the colours of the pins.".into(), "Height pins are blue; mask pins are grey.".into()], check: None, solution: None }
}

fn bypass(node: NodeId) -> Action {
    Action::SetBypass {
        node,
        old: false,
        new: true,
    }
}

fn param_check(node: NodeId, param: &str, min: Option<f32>, max: Option<f32>) -> Check {
    Check {
        node: Some(node),
        param: Some(param.into()),
        min,
        max,
        ..Default::default()
    }
}

/// Wire an Erosion node's height, flow and deposit outputs into a Surface Colour node.
fn colour_from(
    b: &mut Builder,
    erosion: NodeId,
    biome: &str,
    snow_line: f32,
    caption: &str,
) -> NodeId {
    let colour = b.add(
        "surface_colour",
        &[("biome", e(biome)), ("snow_line", f(snow_line))],
        caption,
    );
    b.wire(erosion, 0, colour, 0, "");
    b.wire(
        erosion,
        1,
        colour,
        1,
        "The flow map darkens the river channels.",
    );
    b.wire(
        erosion,
        3,
        colour,
        2,
        "The deposit map keeps soil colours on the valley floors.",
    );
    colour
}

/// Add low-amplitude fine noise after erosion (erosion would smooth it away if added before).
fn fine_detail(b: &mut Builder, from: NodeId, scale: f32, height: f32) -> (NodeId, NodeId) {
    let detail = b.add_below(
        "fractal_noise",
        &[
            ("scale", f(scale)),
            ("height", f(height)),
            ("octaves", ParamValue::Int(4)),
            ("seed", ParamValue::Int(31)),
        ],
        "A little fine noise so the surface is not perfectly smooth. It goes in after erosion, or the rivers would wash it away.",
    );
    let blend = b.add(
        "blend",
        &[("mode", e("add"))],
        "Blend adds the detail on top.",
    );
    b.wire(from, 0, blend, 0, "");
    b.wire(detail, 0, blend, 1, "The detail goes into input B.");
    (detail, blend)
}

fn rolling_hills(b: &mut Builder) -> Vec<(String, Lesson)> {
    let noise = b.add(
        "fractal_noise",
        &[
            ("scale", f(2500.0)),
            ("height", f(450.0)),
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
            ("age", f(60000.0)),
            ("strength", f(0.4)),
            ("smoothing", f(0.5)),
            ("talus", f(35.0)),
            ("deposition", f(0.5)),
            ("detail", f(0.6)),
        ],
        "Erosion lets streams carve little valleys and rounds the hills, the way real land weathers.",
    );
    b.wire(warp, 0, erosion, 0, "");
    let (_, blend) = fine_detail(b, erosion, 250.0, 6.0);
    let colour = colour_from(
        b,
        erosion,
        "temperate",
        9000.0,
        "Surface Colour paints grass on the flats and darker soil in the stream beds.",
    );
    let send = b.add(
        "send_to_unreal",
        &[],
        "Send to Unreal pushes the height to a landscape. 1 m here is 1 m there.",
    );
    b.wire(blend, 0, send, 0, "");
    b.output(blend, "The viewport shows the eroded hills.");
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
    b.promote(
        noise,
        "seed",
        "Seed",
        1.0,
        999.0,
        Unit::None,
        "A different random pattern.",
    );
    vec![
        (
            "01-predict.toml".into(),
            Lesson {
                title: "Rolling Hills: what does each node do?".into(),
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
                steps: vec![
                    modify(
                        "Make the hills about twice as tall (900 m or more).",
                        &[
                            "Look for the Hill height slider.",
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
                steps: vec![wire_step()],
            },
        ),
    ]
}

fn desert_mesas(b: &mut Builder) -> Vec<(String, Lesson)> {
    let cells = b.add(
        "cells",
        &[
            ("scale", f(2600.0)),
            ("height", f(1400.0)),
            ("mode", e("inverted")),
            ("jitter", f(0.9)),
        ],
        "Cells makes a pattern of plates. Inverted, each plate is high in the middle.",
    );
    let remap = b.add(
        "remap",
        &[("low", f(0.0)), ("high", f(1400.0)), ("curve", f(3.0))],
        "Remap bends the profile: a curve above 1 flattens the plains and makes the plate sides steep.",
    );
    b.wire(cells, 0, remap, 0, "");
    let clamp = b.add(
        "clamp",
        &[("min", f(100.0)), ("max", f(450.0))],
        "Clamp slices the tops off at 450 m: that is what makes a mesa flat.",
    );
    b.wire(remap, 0, clamp, 0, "");
    let terrace = b.add(
        "terrace",
        &[
            ("step", f(40.0)),
            ("sharpness", f(0.6)),
            ("min_slope", f(25.0)),
        ],
        "Terrace cuts the cliff faces into rock layers, but only where it is steep, so the plains stay flat.",
    );
    b.wire(clamp, 0, terrace, 0, "");
    let erosion = b.add(
        "erosion",
        &[
            ("age", f(150000.0)),
            ("strength", f(0.7)),
            ("smoothing", f(0.06)),
            ("talus", f(50.0)),
            ("deposition", f(0.6)),
            ("detail", f(0.8)),
        ],
        "Erosion gullies the cliffs and piles scree at their feet. A high scree angle keeps the cliffs steep.",
    );
    b.wire(terrace, 0, erosion, 0, "");
    let (_, blend) = fine_detail(b, erosion, 300.0, 10.0);
    colour_from(
        b,
        erosion,
        "desert",
        9000.0,
        "Desert colours: sand on the flats, red rock on the cliffs.",
    );
    b.output(blend, "");
    b.promote(
        clamp,
        "max",
        "Mesa height",
        150.0,
        1200.0,
        Unit::Metres,
        "Height of the flat tops.",
    );
    b.promote(
        cells,
        "scale",
        "Mesa spacing",
        800.0,
        5000.0,
        Unit::Metres,
        "Distance between mesas.",
    );
    b.promote(
        terrace,
        "step",
        "Rock layer thickness",
        10.0,
        150.0,
        Unit::Metres,
        "Vertical distance between the rock layers.",
    );
    b.promote(
        erosion,
        "age",
        "Weathering",
        0.0,
        500000.0,
        Unit::Years,
        "How long the cliffs have crumbled.",
    );
    vec![
        (
            "01-predict.toml".into(),
            Lesson {
                title: "Desert Mesas: predict".into(),
                steps: vec![
                    predict(
                        "What will happen if you bypass Clamp?",
                        &[
                            "The flat tops vanish and the mesas become pointed hills",
                            "The mesas become wider",
                            "The colour changes",
                        ],
                        0,
                        "Clamp is what slices the tops flat.",
                        bypass(clamp),
                    ),
                    predict(
                        "What will happen if you bypass Terrace?",
                        &[
                            "The rock layers on the cliffs disappear",
                            "The mesas become taller",
                            "The plains get bumpy",
                        ],
                        0,
                        "Terrace only adds the layered steps on the steep faces.",
                        bypass(terrace),
                    ),
                ],
            },
        ),
        (
            "02-modify.toml".into(),
            Lesson {
                title: "Desert Mesas: modify".into(),
                steps: vec![modify(
                    "Make the rock layers thicker: 80 m or more.",
                    &["Rock layer thickness is the Step height on Terrace."],
                    param_check(terrace, "step", Some(80.0), None),
                    Solution {
                        node: terrace,
                        param: "step".into(),
                        value: f(90.0),
                    },
                )],
            },
        ),
        (
            "03-wire.toml".into(),
            Lesson {
                title: "Desert Mesas: wire it up".into(),
                steps: vec![wire_step()],
            },
        ),
    ]
}

fn volcanic_island(b: &mut Builder) -> Vec<(String, Lesson)> {
    let cone = b.add(
        "mountain",
        &[
            ("height", f(2000.0)),
            ("radius", f(3400.0)),
            ("sharpness", f(0.85)),
        ],
        "One big cone in the middle: the volcano. Sharpness makes the profile concave like a real stratovolcano.",
    );
    let crater = b.add_below(
        "crater",
        &[("depth", f(350.0)), ("rim", f(80.0)), ("radius", f(420.0))],
        "A crater dug at the summit.",
    );
    let sum = b.add(
        "blend",
        &[("mode", e("add"))],
        "Blend adds the crater (negative in the middle) onto the cone.",
    );
    b.wire(cone, 0, sum, 0, "");
    b.wire(crater, 0, sum, 1, "");
    let noise = b.add_below(
        "ridged_noise",
        &[
            ("scale", f(1400.0)),
            ("height", f(300.0)),
            ("octaves", ParamValue::Int(6)),
        ],
        "Ridged noise roughens the flanks so erosion has something to work on.",
    );
    let rough = b.add(
        "blend",
        &[("mode", e("add")), ("amount", f(0.8))],
        "Blend the noise onto the volcano.",
    );
    b.wire(sum, 0, rough, 0, "");
    b.wire(noise, 0, rough, 1, "");
    let sea = b.add_below(
        "plane",
        &[("height", f(-120.0))],
        "The sea floor: a flat plane below sea level.",
    );
    let island = b.add(
        "island_falloff",
        &[("radius", f(2600.0)), ("falloff", f(1200.0))],
        "Island Falloff is a mask: white on the island, black at sea.",
    );
    let layer = b.add(
        "layer_with_mask",
        &[],
        "Layer With Mask shows the volcano where the mask is white and the sea floor elsewhere.",
    );
    b.wire(sea, 0, layer, 0, "Sea floor into A.");
    b.wire(rough, 0, layer, 1, "Volcano into B.");
    b.wire(island, 0, layer, 2, "Mask decides which shows.");
    let erosion = b.add(
        "erosion",
        &[
            ("age", f(60000.0)),
            ("strength", f(0.6)),
            ("smoothing", f(0.15)),
            ("talus", f(36.0)),
            ("deposition", f(0.4)),
            ("detail", f(0.7)),
        ],
        "Rain carves radial gullies down the flanks.",
    );
    b.wire(layer, 0, erosion, 0, "");
    colour_from(
        b,
        erosion,
        "volcanic",
        9000.0,
        "Dark volcanic rock, with green where soil has settled.",
    );
    b.output(erosion, "Turn on Water in the viewport to see the sea.");
    b.promote(
        cone,
        "height",
        "Volcano height",
        300.0,
        4000.0,
        Unit::Metres,
        "Height of the summit.",
    );
    b.promote(
        crater,
        "radius",
        "Crater size",
        100.0,
        1500.0,
        Unit::Metres,
        "Width of the crater.",
    );
    b.promote(
        island,
        "radius",
        "Island size",
        500.0,
        3000.0,
        Unit::Metres,
        "Where the land starts fading into the sea.",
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
    vec![
        (
            "01-predict.toml".into(),
            Lesson {
                title: "Volcanic Island: predict".into(),
                steps: vec![
                    predict(
                        "What will happen if you bypass Island Falloff?",
                        &[
                            "The sea floor shows everywhere: the island disappears",
                            "The volcano gets taller",
                            "The crater fills in",
                        ],
                        0,
                        "With the mask bypassed, Layer With Mask shows only input A, the sea floor.",
                        bypass(island),
                    ),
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
                ],
            },
        ),
        (
            "02-modify.toml".into(),
            Lesson {
                title: "Volcanic Island: modify".into(),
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
                        "Rain for longer: 150 000 years or more.",
                        &["Rain is the Age on Erosion."],
                        param_check(erosion, "age", Some(150000.0), None),
                        Solution {
                            node: erosion,
                            param: "age".into(),
                            value: f(160000.0),
                        },
                    ),
                ],
            },
        ),
        (
            "03-wire.toml".into(),
            Lesson {
                title: "Volcanic Island: wire it up".into(),
                steps: vec![wire_step()],
            },
        ),
    ]
}

fn alpine_range(b: &mut Builder) -> Vec<(String, Lesson)> {
    b.project.meta.extent = Extent::square(8000.0);
    let ridges = b.add(
        "ridged_noise",
        &[
            ("scale", f(4000.0)),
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
    let erosion = b.add(
        "erosion",
        &[
            ("age", f(100000.0)),
            ("strength", f(0.9)),
            ("smoothing", f(0.1)),
            ("talus", f(38.0)),
            ("deposition", f(0.4)),
            ("detail", f(1.0)),
        ],
        "Erosion carves a branching valley network between the ridges: this is what makes mountains look real.",
    );
    b.wire(warp, 0, erosion, 0, "");
    let (_, blend) = fine_detail(b, erosion, 200.0, 8.0);
    let colour = colour_from(
        b,
        erosion,
        "alpine",
        1500.0,
        "Alpine colours: meadow low down, scree and rock on the faces, snow above the snow line.",
    );
    let send = b.add(
        "send_to_unreal",
        &[("resolution", ParamValue::Int(2017))],
        "Send the range to Unreal.",
    );
    b.wire(blend, 0, send, 0, "");
    b.output(blend, "");
    b.promote(
        ridges,
        "height",
        "Peak height",
        500.0,
        5000.0,
        Unit::Metres,
        "Height of the highest ridges.",
    );
    b.promote(
        erosion,
        "age",
        "Erosion age",
        0.0,
        400000.0,
        Unit::Years,
        "How long rivers have carved.",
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
    vec![
        (
            "01-predict.toml".into(),
            Lesson {
                title: "Alpine Range: predict".into(),
                steps: vec![
                    predict(
                        "What will happen if you bypass Erosion?",
                        &[
                            "No valleys; the ridges stay as the noise made them",
                            "The peaks get higher",
                            "Snow disappears",
                        ],
                        0,
                        "Erosion is the only node that carves valleys.",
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
                        "Make the peaks at least 3500 m tall.",
                        &["Peak height is the Height on Ridged Noise."],
                        param_check(ridges, "height", Some(3500.0), None),
                        Solution {
                            node: ridges,
                            param: "height".into(),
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
                steps: vec![wire_step()],
            },
        ),
    ]
}

fn river_valley(b: &mut Builder) -> Vec<(String, Lesson)> {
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
            ("age", f(200000.0)),
            ("strength", f(0.7)),
            ("smoothing", f(0.25)),
            ("talus", f(38.0)),
            ("deposition", f(0.6)),
            ("detail", f(0.7)),
        ],
        "Long erosion carves a valley network that drains downhill.",
    );
    b.wire(warp, 0, erosion, 0, "");
    let (_, detail_blend) = fine_detail(b, erosion, 250.0, 6.0);
    colour_from(
        b,
        erosion,
        "temperate",
        9000.0,
        "Surface Colour uses the flow map to darken the rivers.",
    );
    b.output(detail_blend, "");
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
    vec![
        (
            "01-predict.toml".into(),
            Lesson {
                title: "River Valley: predict".into(),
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
                steps: vec![wire_step()],
            },
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lesson::{check_lesson, load_lessons};
    use tir_core::{CancelToken, CookTarget, Engine, History};

    #[test]
    fn every_recipe_builds_replays_cooks_and_passes_lesson_check() {
        let reg = tir_nodes::shared_registry();
        let engine = Engine::new(reg.clone());
        for r in all_recipes() {
            let dir = tempfile::tempdir().unwrap();
            let p = build_recipe(r.slug, dir.path()).unwrap();
            let loaded = Project::load(dir.path()).unwrap();
            assert_eq!(loaded.graph, p.graph, "{}", r.slug);
            assert_eq!(
                History::replay(&loaded.history.log, None).unwrap(),
                loaded.graph,
                "{} replay",
                r.slug
            );
            assert!(
                loaded.history.log.iter().any(|e| !e.caption.is_empty()),
                "{} has captions",
                r.slug
            );
            let limit = match r.grade {
                "starter" => 8,
                "explorer" => 20,
                _ => 40,
            };
            assert!(
                loaded.graph.nodes.len() <= limit,
                "{}: {} nodes exceeds {limit}",
                r.slug,
                loaded.graph.nodes.len()
            );
            assert!(!loaded.promoted.is_empty());
            for pr in &loaded.promoted {
                let n = loaded.graph.node(pr.node).unwrap();
                assert!(
                    reg.schema(&n.type_id)
                        .unwrap()
                        .param_schema(&pr.param)
                        .is_some(),
                    "{}: promoted {}.{}",
                    r.slug,
                    n.type_id,
                    pr.param
                );
            }
            // Every node's params are valid for its schema (names exist).
            for n in loaded.graph.nodes.values() {
                let s = reg
                    .schema(&n.type_id)
                    .unwrap_or_else(|| panic!("{}: unknown type {}", r.slug, n.type_id));
                for k in n.params.keys() {
                    assert!(
                        s.param_schema(k).is_some(),
                        "{}: {} has no param {k}",
                        r.slug,
                        n.type_id
                    );
                }
            }
            let out = loaded.graph.result_node().unwrap();
            let t = CookTarget::square(48, loaded.meta.extent);
            let (v, _) = engine
                .cook(
                    &loaded.graph,
                    out,
                    &t,
                    &CancelToken::new(),
                    Some(dir.path()),
                )
                .unwrap_or_else(|e| panic!("{}: {e}", r.slug));
            assert!(v[0].field().unwrap().data.iter().all(|x| x.is_finite()));
            let lessons = load_lessons(&loaded).unwrap();
            assert_eq!(lessons.len(), 3, "{}", r.slug);
            for (name, l) in &lessons {
                check_lesson(&loaded, l, &reg).unwrap_or_else(|e| panic!("{}/{name}: {e}", r.slug));
            }
        }
    }
}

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
            description: "Gentle green hills: noise, a warp and a little weathering.",
        },
        Recipe {
            slug: "desert-mesas",
            name: "Desert Mesas",
            grade: "starter",
            description: "Flat-topped mesas from a cell pattern cut into terraces.",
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
            description: "Ridged peaks, hydraulic and thermal erosion, snow above the snow line.",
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

fn rolling_hills(b: &mut Builder) -> Vec<(String, Lesson)> {
    let noise = b.add(
        "fractal_noise",
        &[
            ("scale", f(2500.0)),
            ("height", f(450.0)),
            ("octaves", ParamValue::Int(5)),
            ("roughness", f(0.45)),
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
    let thermal = b.add(
        "thermal_erode",
        &[("angle", f(32.0)), ("age", f(300.0))],
        "Thermal Erode lets loose soil slide down the steep bits.",
    );
    b.wire(warp, 0, thermal, 0, "");
    let colour = b.add_below(
        "gradient_map",
        &[
            ("palette", e("temperate")),
            ("low", f(0.0)),
            ("high", f(600.0)),
        ],
        "Gradient Map paints by height: low is green, high is grey.",
    );
    b.wire(thermal, 0, colour, 0, "");
    let send = b.add(
        "send_to_unreal",
        &[],
        "Send to Unreal pushes the height to a landscape. 1 m here is 1 m there.",
    );
    b.wire(thermal, 0, send, 0, "");
    b.output(thermal, "The viewport shows the eroded hills.");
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
        noise,
        "roughness",
        "Roughness",
        0.0,
        1.0,
        Unit::Ratio,
        "More roughness adds small bumps.",
    );
    b.promote(
        thermal,
        "age",
        "Weathering",
        0.0,
        3000.0,
        Unit::Years,
        "How long the slopes have been crumbling.",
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
                        "What will happen if you bypass Thermal Erode?",
                        &[
                            "Steep slopes stay sharp; no scree at the bottom",
                            "The terrain becomes flat",
                            "The hills move",
                        ],
                        0,
                        "Thermal Erode is the only node that changes slopes.",
                        bypass(thermal),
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
            ("scale", f(1800.0)),
            ("height", f(500.0)),
            ("mode", e("inverted")),
            ("jitter", f(0.9)),
        ],
        "Cells makes a pattern of plates. Inverted, each plate is high in the middle.",
    );
    let terrace = b.add(
        "terrace",
        &[("step", f(90.0)), ("sharpness", f(0.9))],
        "Terrace cuts the slopes into flat steps, like layered rock.",
    );
    b.wire(cells, 0, terrace, 0, "");
    let detail = b.add_below(
        "fractal_noise",
        &[
            ("scale", f(300.0)),
            ("height", f(40.0)),
            ("octaves", ParamValue::Int(4)),
        ],
        "A little fine noise so the rock is not perfectly smooth.",
    );
    let blend = b.add(
        "blend",
        &[("mode", e("add"))],
        "Blend adds the detail onto the mesas.",
    );
    b.wire(terrace, 0, blend, 0, "");
    b.wire(detail, 0, blend, 1, "The detail goes into input B.");
    let thermal = b.add(
        "thermal_erode",
        &[("angle", f(40.0)), ("age", f(400.0))],
        "Thermal Erode piles scree at the foot of each cliff.",
    );
    b.wire(blend, 0, thermal, 0, "");
    let colour = b.add(
        "gradient_map",
        &[
            ("palette", e("desert")),
            ("low", f(0.0)),
            ("high", f(520.0)),
        ],
        "Desert colours by height.",
    );
    b.wire(thermal, 0, colour, 0, "");
    b.output(thermal, "");
    b.promote(
        cells,
        "height",
        "Mesa height",
        50.0,
        1500.0,
        Unit::Metres,
        "How high the plateaus rise.",
    );
    b.promote(
        cells,
        "scale",
        "Mesa size",
        400.0,
        5000.0,
        Unit::Metres,
        "How wide each mesa is.",
    );
    b.promote(
        terrace,
        "step",
        "Rock layer thickness",
        10.0,
        300.0,
        Unit::Metres,
        "Vertical distance between the steps.",
    );
    b.promote(
        thermal,
        "age",
        "Weathering",
        0.0,
        3000.0,
        Unit::Years,
        "How long the cliffs have crumbled.",
    );
    vec![
        (
            "01-predict.toml".into(),
            Lesson {
                title: "Desert Mesas: predict".into(),
                steps: vec![predict(
                    "What will happen if you bypass Terrace?",
                    &[
                        "The steps vanish and the mesas become smooth cones",
                        "The mesas become taller",
                        "The colour changes",
                    ],
                    0,
                    "Terrace is what makes the steps; the rest of the graph is untouched.",
                    bypass(terrace),
                )],
            },
        ),
        (
            "02-modify.toml".into(),
            Lesson {
                title: "Desert Mesas: modify".into(),
                steps: vec![modify(
                    "Make the rock layers thicker: 150 m or more.",
                    &["Rock layer thickness is the Step height on Terrace."],
                    param_check(terrace, "step", Some(150.0), None),
                    Solution {
                        node: terrace,
                        param: "step".into(),
                        value: f(160.0),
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
            ("height", f(2200.0)),
            ("radius", f(2600.0)),
            ("sharpness", f(0.75)),
        ],
        "One big cone in the middle: the volcano.",
    );
    let crater = b.add_below(
        "crater",
        &[("depth", f(450.0)), ("rim", f(120.0)), ("radius", f(450.0))],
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
            ("scale", f(900.0)),
            ("height", f(350.0)),
            ("octaves", ParamValue::Int(6)),
        ],
        "Ridged noise gives the flanks their gullies.",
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
        &[("height", f(-80.0))],
        "The sea floor: a flat plane below sea level.",
    );
    let island = b.add(
        "island_falloff",
        &[("radius", f(2200.0)), ("falloff", f(900.0))],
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
    let hydro = b.add(
        "hydraulic_erode",
        &[("age", f(600.0)), ("rain", f(0.35)), ("strength", f(0.5))],
        "Rain carves gullies down the flanks.",
    );
    b.wire(layer, 0, hydro, 0, "");
    let clamp = b.add(
        "clamp",
        &[("min", f(0.0)), ("max", f(9000.0))],
        "Clamp flattens everything below sea level.",
    );
    b.wire(hydro, 0, clamp, 0, "");
    let colour = b.add(
        "gradient_map",
        &[
            ("palette", e("volcanic")),
            ("low", f(0.0)),
            ("high", f(2300.0)),
        ],
        "Dark volcanic colours.",
    );
    b.wire(clamp, 0, colour, 0, "");
    b.output(clamp, "");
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
        hydro,
        "age",
        "Rain",
        0.0,
        3000.0,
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
                            "The volcano spreads to the edges; no sea around it",
                            "The crater disappears",
                            "The volcano gets taller",
                        ],
                        0,
                        "Bypassing a mask node passes an empty mask, so Layer With Mask shows only the sea floor... except Bypass passes the first input through, so the mask becomes flat and the land covers everything.",
                        bypass(island),
                    ),
                    predict(
                        "What will happen if you bypass Hydraulic Erode?",
                        &[
                            "The gullies vanish and the flanks are smooth noise again",
                            "The island sinks",
                            "Nothing",
                        ],
                        0,
                        "Only the erosion node carves gullies.",
                        bypass(hydro),
                    ),
                ],
            },
        ),
        (
            "02-modify.toml".into(),
            Lesson {
                title: "Volcanic Island: modify".into(),
                steps: vec![modify(
                    "Make a much bigger crater: 900 m across or more.",
                    &["Crater size is the Radius on the Crater node."],
                    param_check(crater, "radius", Some(900.0), None),
                    Solution {
                        node: crater,
                        param: "radius".into(),
                        value: f(1000.0),
                    },
                )],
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
    let ridges = b.add(
        "ridged_noise",
        &[
            ("scale", f(3200.0)),
            ("height", f(2600.0)),
            ("octaves", ParamValue::Int(8)),
            ("roughness", f(0.55)),
        ],
        "Ridged Noise makes sharp crests: the skeleton of a mountain range.",
    );
    let detail = b.add_below(
        "fractal_noise",
        &[
            ("scale", f(700.0)),
            ("height", f(250.0)),
            ("octaves", ParamValue::Int(6)),
        ],
        "Softer noise for the lower slopes.",
    );
    let blend = b.add("blend", &[("mode", e("add"))], "Add them together.");
    b.wire(ridges, 0, blend, 0, "");
    b.wire(detail, 0, blend, 1, "");
    let warp = b.add(
        "warp",
        &[("strength", f(400.0)), ("scale", f(3000.0))],
        "Warp bends the ridges into curves.",
    );
    b.wire(blend, 0, warp, 0, "");
    let hydro = b.add(
        "hydraulic_erode",
        &[
            ("age", f(900.0)),
            ("rain", f(0.3)),
            ("strength", f(0.6)),
            ("capacity", f(0.6)),
        ],
        "Rain carves valleys between the ridges and dumps sediment below.",
    );
    b.wire(warp, 0, hydro, 0, "");
    let thermal = b.add(
        "thermal_erode",
        &[("angle", f(38.0)), ("age", f(250.0))],
        "Then scree settles on the steepest faces.",
    );
    b.wire(hydro, 0, thermal, 0, "");
    let snow = b.add_below(
        "height_select",
        &[
            ("min", f(1900.0)),
            ("max", f(9000.0)),
            ("softness", f(200.0)),
        ],
        "Height Select picks everything above the snow line.",
    );
    b.wire(thermal, 0, snow, 0, "");
    let colour = b.add(
        "gradient_map",
        &[
            ("palette", e("arctic")),
            ("low", f(0.0)),
            ("high", f(2800.0)),
        ],
        "Cold colours by height.",
    );
    b.wire(thermal, 0, colour, 0, "");
    let send = b.add(
        "send_to_unreal",
        &[("resolution", ParamValue::Int(2017))],
        "Send the range to Unreal.",
    );
    b.wire(thermal, 0, send, 0, "");
    b.output(thermal, "");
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
        hydro,
        "age",
        "Rain age",
        0.0,
        3000.0,
        Unit::Years,
        "How long rivers have carved.",
    );
    b.promote(
        snow,
        "min",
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
                        "What will happen if you bypass Hydraulic Erode?",
                        &[
                            "No valleys or sediment fans; the ridges stay as the noise made them",
                            "The peaks get higher",
                            "Snow disappears",
                        ],
                        0,
                        "Hydraulic Erode is the only node that carves valleys.",
                        bypass(hydro),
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
                        "Lower the snow line so snow starts at 1200 m or below.",
                        &["Snow line is the From value on Height Select."],
                        param_check(snow, "min", None, Some(1200.0)),
                        Solution {
                            node: snow,
                            param: "min".into(),
                            value: f(1100.0),
                        },
                    ),
                    modify(
                        "Make the peaks at least 4000 m tall.",
                        &["Peak height is the Height on Ridged Noise."],
                        param_check(ridges, "height", Some(4000.0), None),
                        Solution {
                            node: ridges,
                            param: "height".into(),
                            value: f(4200.0),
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
    let fill = b.add(
        "fill_sinks",
        &[("max_depth", f(60.0))],
        "Fill Sinks removes small pits so rivers can reach the edge; deep ones stay as lakes.",
    );
    b.wire(warp, 0, fill, 0, "");
    let hydro = b.add(
        "hydraulic_erode",
        &[
            ("age", f(1500.0)),
            ("rain", f(0.5)),
            ("strength", f(0.6)),
            ("deposition", f(0.4)),
        ],
        "Long rain carves a valley network.",
    );
    b.wire(fill, 0, hydro, 0, "");
    let wet = b.add_below(
        "flow_wetness",
        &[("strength", f(2.5))],
        "Flow / Wetness shows where water collects: the rivers.",
    );
    b.wire(hydro, 0, wet, 0, "");
    let colour = b.add(
        "gradient_map",
        &[
            ("palette", e("temperate")),
            ("low", f(0.0)),
            ("high", f(1300.0)),
        ],
        "Colour by height, with the river mask as alpha.",
    );
    b.wire(hydro, 0, colour, 0, "");
    b.wire(
        wet,
        0,
        colour,
        1,
        "The wetness mask feeds the colour's mask input.",
    );
    let steep = b.add_below(
        "slope_select",
        &[("min", f(35.0)), ("softness", f(8.0))],
        "Slope Select finds the cliffs.",
    );
    b.wire(hydro, 0, steep, 0, "");
    let splat = b.add(
        "splat_mixer",
        &[],
        "Splat Mixer turns masks into paint layers for a game engine.",
    );
    b.wire(hydro, 0, splat, 0, "");
    b.wire(steep, 0, splat, 2, "Cliffs become the rock layer.");
    b.wire(wet, 0, splat, 4, "Rivers become the sand layer.");
    b.output(hydro, "");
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
        hydro,
        "age",
        "Rain age",
        0.0,
        4000.0,
        Unit::Years,
        "How long the rivers have been carving.",
    );
    b.promote(
        hydro,
        "rain",
        "Rainfall",
        0.0,
        1.0,
        Unit::Ratio,
        "How much rain falls.",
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
                        "What will happen if you bypass Fill Sinks?",
                        &[
                            "Rivers end in small pits instead of reaching the edge",
                            "The valley fills with water",
                            "The hills get taller",
                        ],
                        0,
                        "Without filling, every small hollow traps the flow.",
                        bypass(fill),
                    ),
                    predict(
                        "What will happen if you bypass Slope Ramp (set Blend's B to flat)?",
                        &[
                            "Water has no overall direction, so rivers wander and pool",
                            "The hills disappear",
                            "Nothing changes",
                        ],
                        0,
                        "The ramp is what gives the whole map a downhill direction.",
                        bypass(ramp),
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
                        "Double the rainfall (0.9 or more).",
                        &["Rainfall is the Rain parameter on Hydraulic Erode."],
                        param_check(hydro, "rain", Some(0.9), None),
                        Solution {
                            node: hydro,
                            param: "rain".into(),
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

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
            grade: "explorer",
            description: "Flat-topped mesas: caprock cliffs over scree aprons, layered rock, washes across the plain.",
        },
        Recipe {
            slug: "volcanic-island",
            name: "Volcanic Island",
            grade: "explorer",
            description: "A stratovolcano with parasitic cones and a crater, standing on a green coastal plain in a shallow sea.",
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
            description: "A tilted plain carved by long rain, with a river and lakes in the valley floor.",
        },
        Recipe {
            slug: "archipelago",
            name: "Archipelago",
            grade: "starter",
            description: "A scatter of green islands with beaches in a shallow sea.",
        },
        Recipe {
            slug: "sand-sea",
            name: "Sand Sea",
            grade: "starter",
            description: "Big dunes with smaller dunes riding on them, all lined up with the wind.",
        },
        Recipe {
            slug: "highland-moor",
            name: "Highland Moor",
            grade: "starter",
            description: "Rounded upland, dark wet hollows, becks running off the tops.",
        },
        Recipe {
            slug: "canyonlands",
            name: "Canyonlands",
            grade: "explorer",
            description: "A high desert plateau cut by deep gorges, with layered walls and a river at the bottom.",
        },
        Recipe {
            slug: "badlands",
            name: "Badlands",
            grade: "explorer",
            description: "Soft striped rock gullied into knife-edge ridges by heavy rain.",
        },
        Recipe {
            slug: "fjord-coast",
            name: "Fjord Coast",
            grade: "builder",
            description: "Glacier-cut valleys drowned by the sea, snow on the tops.",
        },
    ]
}

/// Build a Recipe into `dir` (a `*.tir/` folder) and return the saved project.
pub fn build_recipe(slug: &str, dir: &Path) -> Result<Project> {
    let (mut p, lessons) = recipe_in_memory(slug)?;
    p.save(dir)?;
    for (name, lesson) in lessons {
        std::fs::write(dir.join("lessons").join(name), lesson.to_toml()?)?;
    }
    Ok(p)
}

/// One undoable step that copies Recipe `slug` into `host` as a collapsed group at `pos`
/// (named `name`), without its colour and output nodes. Built in memory: nothing is written.
pub fn insert_recipe_as_group(
    host: &tir_core::Graph,
    slug: &str,
    name: &str,
    pos: [f32; 2],
) -> std::result::Result<Action, String> {
    let (p, _) = recipe_in_memory(slug).map_err(|e| format!("{e:#}"))?;
    tir_core::groups::insert_as_group(host, &p.graph, &tir_core::groups::SCENE_SINKS, name, pos)
}

/// A Recipe's project and lessons, built in memory.
fn recipe_in_memory(slug: &str) -> Result<(Project, Vec<(String, Lesson)>)> {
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
        "archipelago" => archipelago(&mut b),
        "sand-sea" => sand_sea(&mut b),
        "highland-moor" => highland_moor(&mut b),
        "canyonlands" => canyonlands(&mut b),
        "badlands" => badlands(&mut b),
        "fjord-coast" => fjord_coast(&mut b),
        other => anyhow::bail!("recipe `{other}` has no builder"),
    };
    if let Some(e) = b.error {
        anyhow::bail!("recipe `{slug}` could not be built: {e}");
    }
    Ok((b.project, lessons))
}

struct Builder {
    project: Project,
    cursor: [f32; 2],
    /// The first action a recipe step could not apply. Later steps are skipped, and
    /// `recipe_in_memory` reports it, so a broken recipe is an error and never a panic.
    error: Option<String>,
}

fn f(v: f32) -> ParamValue {
    ParamValue::Float(v)
}
fn e(s: &str) -> ParamValue {
    ParamValue::Enum(s.into())
}

impl Builder {
    /// The light and camera the Recipe opens with (sun altitude and azimuth in degrees, haze
    /// multiplier, camera pitch and yaw in degrees, distance as a multiple of the extent).
    fn view(&mut self, alt: f32, az: f32, haze: f32, pitch: f32, yaw: f32, dist: f32) {
        self.project.meta.view = tir_project::ViewMeta {
            sun_altitude: Some(alt),
            sun_azimuth: Some(az),
            haze: Some(haze),
            yaw: Some(yaw),
            pitch: Some(pitch),
            distance: Some(dist),
        };
    }
    fn new(r: &Recipe) -> Self {
        let mut project = Project::new(r.name);
        project.meta.description = r.description.into();
        project.meta.grade = r.grade.into();
        project.meta.extent = Extent::square(6000.0);
        Builder {
            project,
            cursor: [40.0, 120.0],
            error: None,
        }
    }

    /// Apply one captioned action to the recipe's graph; the first failure is kept for
    /// `recipe_in_memory`, and nothing is applied after it.
    fn apply(&mut self, action: Action, caption: &str) {
        if self.error.is_some() {
            return;
        }
        if let Err(e) =
            self.project
                .history
                .apply_captioned(&mut self.project.graph, action, caption)
        {
            self.error = Some(format!("{e}"));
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
            locked: false,
            frozen: false,
        };
        self.cursor[0] += 240.0;
        self.apply(Action::AddNode { node }, caption);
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
        self.apply(Action::Connect { wire }, caption);
    }

    fn output(&mut self, node: NodeId, caption: &str) {
        let old = self.project.graph.output;
        self.apply(
            Action::SetOutput {
                old,
                new: Some(node),
            },
            caption,
        );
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
            section: None,
        });
    }

    /// The Pattern slider: the seed of the recipe's main shape, first in the Simple view.
    fn pattern(&mut self, node: NodeId) {
        self.promote(
            node,
            "seed",
            crate::scenes::PATTERN_LABEL,
            1.0,
            9999.0,
            Unit::None,
            crate::scenes::PATTERN_HELP,
        );
        if let Some(last) = self.project.promoted.pop() {
            self.project.promoted.insert(0, last);
        }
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
    height_node: NodeId,
    erosion: NodeId,
    biome: &str,
    snow_line: f32,
    sea_level: f32,
    caption: &str,
) -> NodeId {
    let colour = b.add(
        "surface_colour",
        &[
            ("biome", e(biome)),
            ("snow_line", f(snow_line)),
            ("sea_level", f(sea_level)),
        ],
        caption,
    );
    b.wire(height_node, 0, colour, 0, "");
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
        "A little fine noise so the surface is not perfectly smooth. It goes in after erosion, which would wash it away, and before Rivers.",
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
    b.view(32.0, 300.0, 1.1, 22.0, 40.0, 0.85);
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
        9000.0,
        -9999.0,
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

fn desert_mesas(b: &mut Builder) -> Vec<(String, Lesson)> {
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
        &[
            ("biome", e("desert")),
            ("snow_line", f(9000.0)),
            ("sea_level", f(-9999.0)),
        ],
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

fn volcanic_island(b: &mut Builder) -> Vec<(String, Lesson)> {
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
        &[
            ("biome", e("volcanic")),
            ("snow_line", f(9000.0)),
            ("sea_level", f(0.0)),
        ],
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

fn alpine_range(b: &mut Builder) -> Vec<(String, Lesson)> {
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
        &[
            ("biome", e("alpine")),
            ("snow_line", f(2200.0)),
            ("sea_level", f(-9999.0)),
        ],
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

fn river_valley(b: &mut Builder) -> Vec<(String, Lesson)> {
    b.view(30.0, 300.0, 1.1, 24.0, 40.0, 0.85);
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
        9000.0,
        -9999.0,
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

/// One predict question plus the wire-it-up lesson, for the shorter Recipes.
/// `task` is (node, param, prompt, hint, minimum that passes, value the solution sets).
fn short_lessons(
    name: &str,
    question: &str,
    options: &[&str],
    explain: &str,
    node: NodeId,
    task: (NodeId, &str, &str, &str, f32, f32),
) -> Vec<(String, Lesson)> {
    let (tn, param, prompt, hint, min, solution) = task;
    vec![
        (
            "01-predict.toml".into(),
            Lesson {
                title: format!("{name}: predict"),
                advanced: false,
                steps: vec![predict(question, options, 0, explain, bypass(node))],
            },
        ),
        (
            "02-modify.toml".into(),
            Lesson {
                title: format!("{name}: modify"),
                advanced: false,
                steps: vec![modify(
                    prompt,
                    &[hint],
                    param_check(tn, param, Some(min), None),
                    Solution {
                        node: tn,
                        param: param.into(),
                        value: f(solution),
                    },
                )],
            },
        ),
        (
            "03-wire.toml".into(),
            Lesson {
                title: format!("{name}: wire it up"),
                advanced: false,
                steps: vec![wire_step()],
            },
        ),
    ]
}

fn archipelago(b: &mut Builder) -> Vec<(String, Lesson)> {
    b.view(40.0, 300.0, 0.9, 28.0, 30.0, 0.9);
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
        9000.0,
        0.0,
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

fn sand_sea(b: &mut Builder) -> Vec<(String, Lesson)> {
    b.view(20.0, 240.0, 0.8, 16.0, 30.0, 0.75);
    b.project.meta.extent = Extent::square(8000.0);
    let big = b.add(
        "dunes",
        &[
            ("wavelength", f(1500.0)),
            ("height", f(110.0)),
            ("direction", f(60.0)),
            ("sinuosity", f(0.5)),
            ("form", e("transverse")),
            ("seed", ParamValue::Int(2)),
        ],
        "Big transverse dunes, over a kilometre apart, lined up across the wind.",
    );
    let small = b.add_below(
        "dunes",
        &[
            ("wavelength", f(320.0)),
            ("height", f(18.0)),
            ("direction", f(70.0)),
            ("sinuosity", f(0.6)),
            ("form", e("barchan")),
            ("seed", ParamValue::Int(5)),
            ("variation", f(0.1)),
        ],
        "Small crescent dunes climb the backs of the big ones.",
    );
    let soften = b.add(
        "blur",
        &[("radius", f(12.0))],
        "Blur rounds the small dunes' crests, so they ride on the big ones instead of scoring them.",
    );
    b.wire(small, 0, soften, 0, "");
    let sum = b.add("blend", &[("mode", e("add"))], "Add the two dune fields.");
    b.wire(big, 0, sum, 0, "");
    b.wire(soften, 0, sum, 1, "");
    let floor = b.add_below(
        "fractal_noise",
        &[
            ("scale", f(4000.0)),
            ("height", f(60.0)),
            ("octaves", ParamValue::Int(3)),
            ("seed", ParamValue::Int(8)),
        ],
        "Slow undulation under the whole sand sea.",
    );
    let sum2 = b.add("blend", &[("mode", e("add"))], "");
    b.wire(sum, 0, sum2, 0, "");
    b.wire(floor, 0, sum2, 1, "");
    let settle = b.add(
        "thermal_erode",
        &[("angle", f(31.0)), ("age", f(4000.0)), ("rate", f(1.0))],
        "Where a small dune sits on a big one's slip face the two slopes add up; Thermal Erode lets that sand avalanche back to the angle it rests at.",
    );
    b.wire(sum2, 0, settle, 0, "");
    let colour = b.add(
        "surface_colour",
        &[
            ("biome", e("desert")),
            ("snow_line", f(9000.0)),
            ("variation", f(0.6)),
        ],
        "Sand colours.",
    );
    b.wire(settle, 0, colour, 0, "");
    b.output(settle, "");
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
        "direction",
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

fn highland_moor(b: &mut Builder) -> Vec<(String, Lesson)> {
    b.view(24.0, 280.0, 1.3, 22.0, 40.0, 0.85);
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
        9000.0,
        -9999.0,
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

/// A winding river line across a square map of side `size`, down the slope of a Slope Ramp
/// rising towards `angle_deg`: edge to edge through the centre, swinging up to `amp` metres
/// either side in about `waves` bends, with the bends easing out towards both ends.
fn winding_course(size: f32, angle_deg: f32, amp: f32, waves: f32, width: f32) -> ParamValue {
    let a = angle_deg.to_radians();
    let c = 0.5 * size;
    let s = c / a.cos().abs().max(a.sin().abs());
    let (x0, y0) = (c + s * a.cos(), c + s * a.sin());
    let (dx, dy) = (-2.0 * s * a.cos(), -2.0 * s * a.sin());
    let len = (dx * dx + dy * dy).sqrt();
    let (ux, uy) = (dx / len, dy / len);
    let (nx, ny) = (-uy, ux);
    // Run 300 m past both edges so the river leaves the map cleanly.
    let ext = 300.0;
    let n = ((len + 2.0 * ext) / 200.0) as usize;
    let tau = std::f32::consts::TAU;
    let points = (0..=n)
        .map(|i| {
            let along = -ext + i as f32 * (len + 2.0 * ext) / n as f32;
            let t = (along / len).clamp(0.0, 1.0);
            let ease = 1.0f32.min(4.0 * t).min(4.0 * (1.0 - t));
            let off = amp
                * ease
                * (0.8 * (tau * waves * t + 0.4).sin()
                    + 0.35 * (tau * waves * 1.7 * t + 2.5).sin());
            let x = x0 + ux * along + nx * off;
            let y = y0 + uy * along + ny * off;
            // Whole decimetres, so the saved text reads back to the same numbers.
            let r = |v: f32| (v * 10.0).round() / 10.0;
            tir_core::PathPoint::new([r(x), r(y)], width, 100.0)
        })
        .collect();
    ParamValue::Paths(tir_core::PathList::new(vec![tir_core::Path {
        name: "River".into(),
        points,
    }]))
}

fn canyonlands(b: &mut Builder) -> Vec<(String, Lesson)> {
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
        9000.0,
        -9999.0,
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

fn badlands(b: &mut Builder) -> Vec<(String, Lesson)> {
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
        &[
            ("biome", e("desert")),
            ("snow_line", f(9000.0)),
            ("sea_level", f(-9999.0)),
        ],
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

fn fjord_coast(b: &mut Builder) -> Vec<(String, Lesson)> {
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
        &[
            ("biome", e("alpine")),
            ("snow_line", f(1000.0)),
            ("sea_level", f(0.0)),
        ],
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lesson::{check_lesson, load_lessons};
    use tir_core::{CancelToken, CookTarget, Engine, History};

    #[test]
    fn a_recipe_inserts_as_a_group_built_in_memory() {
        let tmp = std::env::temp_dir().join("tir-insert-rolling-hills.tir");
        let existed = tmp.exists();
        let host = tir_core::Graph::new();
        let a = insert_recipe_as_group(&host, "rolling-hills", "Rolling Hills", [0.0; 2]).unwrap();
        let mut g = host.clone();
        a.apply(&mut g).unwrap();
        assert_eq!(g.groups.len(), 1);
        assert!(!g.nodes.is_empty());
        assert!(existed || !tmp.exists(), "nothing is written to disk");
        assert!(insert_recipe_as_group(&host, "no-such", "x", [0.0; 2]).is_err());
    }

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
            let patterns: Vec<_> = loaded
                .promoted
                .iter()
                .filter(|pr| pr.param == "seed")
                .collect();
            assert_eq!(patterns.len(), 1, "{}: one Pattern slider", r.slug);
            assert_eq!(
                loaded.promoted[0].param, "seed",
                "{}: Pattern first",
                r.slug
            );
            assert_eq!(
                patterns[0].label,
                crate::scenes::PATTERN_LABEL,
                "{}",
                r.slug
            );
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

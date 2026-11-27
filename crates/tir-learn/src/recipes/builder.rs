//! The shared builder and step helpers every recipe family uses.

use super::Recipe;
use crate::lesson::{Check, Lesson, Solution, Step, StepKind};
use tir_core::{Action, Extent, Node, NodeId, ParamValue, PinRef, Unit, Wire};
use tir_project::{Project, Promoted};

/// Canvas points from one node to the next in a row. A node is up to about 260 wide, so 320
/// (what Scenes and the app's Auto-arrange use) leaves room for the wires; at 240 nodes touched.
const COLUMN: f32 = 320.0;
/// Canvas points from one row to the next.
const ROW: f32 = 220.0;

pub(super) struct Builder {
    pub(super) project: Project,
    pub(super) cursor: [f32; 2],
    /// The first action a recipe step could not apply. Later steps are skipped, and
    /// `recipe_in_memory` reports it, so a broken recipe is an error and never a panic.
    pub(super) error: Option<String>,
}

pub(super) fn f(v: f32) -> ParamValue {
    ParamValue::Float(v)
}

pub(super) fn e(s: &str) -> ParamValue {
    ParamValue::Enum(s.into())
}

impl Builder {
    /// The light and camera the Recipe opens with (sun altitude and compass bearing in degrees,
    /// haze multiplier, camera pitch and yaw in degrees, distance as a multiple of the extent).
    pub(super) fn view(&mut self, alt: f32, sun: f32, haze: f32, pitch: f32, yaw: f32, dist: f32) {
        self.project.meta.view = tir_project::ViewMeta {
            sun_altitude: Some(alt),
            sun_bearing: Some(sun),
            haze: Some(haze),
            yaw: Some(yaw),
            pitch: Some(pitch),
            distance: Some(dist),
            ..Default::default()
        };
    }
    pub(super) fn new(r: &Recipe) -> Self {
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
    pub(super) fn apply(&mut self, action: Action, caption: &str) {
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
    pub(super) fn add(
        &mut self,
        type_id: &str,
        params: &[(&str, ParamValue)],
        caption: &str,
    ) -> NodeId {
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
        self.cursor[0] += COLUMN;
        self.apply(Action::AddNode { node }, caption);
        id
    }

    /// Add a node on a new row below.
    pub(super) fn add_below(
        &mut self,
        type_id: &str,
        params: &[(&str, ParamValue)],
        caption: &str,
    ) -> NodeId {
        self.cursor[1] += ROW;
        self.cursor[0] -= COLUMN;
        self.add(type_id, params, caption)
    }

    pub(super) fn wire(&mut self, from: NodeId, out: u16, to: NodeId, input: u16, caption: &str) {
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

    pub(super) fn output(&mut self, node: NodeId, caption: &str) {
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
    pub(super) fn promote(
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
    pub(super) fn pattern(&mut self, node: NodeId) {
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

pub(super) fn predict(
    prompt: &str,
    options: &[&str],
    answer: usize,
    explain: &str,
    action: Action,
) -> Step {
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

pub(super) fn modify(prompt: &str, hints: &[&str], check: Check, solution: Solution) -> Step {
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

pub(super) fn wire_step() -> Step {
    Step { kind: StepKind::Wire, prompt: "All the wires have been removed. Reconnect the nodes so the terrain comes back. Any wiring that gives the same result counts.".into(), options: vec![], answer: None, explain: String::new(), action: None, hints: vec!["Start from the noise on the left and follow the colours of the pins.".into(), "Height pins are blue; mask pins are grey.".into()], check: None, solution: None }
}

pub(super) fn bypass(node: NodeId) -> Action {
    Action::SetBypass {
        node,
        old: false,
        new: true,
    }
}

pub(super) fn param_check(node: NodeId, param: &str, min: Option<f32>, max: Option<f32>) -> Check {
    Check {
        node: Some(node),
        param: Some(param.into()),
        min,
        max,
        ..Default::default()
    }
}

/// The params of a Surface Colour node: its biome, and Snow and Sea switched on with their
/// line or level in metres, or off when `None`. The midday sun is in the south, which is what
/// the recipes were tuned with (shaded faces facing north, the top of the map).
pub(super) fn surface_params(
    biome: &str,
    snow_line: Option<f32>,
    sea_level: Option<f32>,
) -> Vec<(&'static str, ParamValue)> {
    let mut p = vec![
        ("biome", ParamValue::Enum(biome.into())),
        ("midday_sun", ParamValue::Enum("south".into())),
    ];
    p.push(("snow", ParamValue::Bool(snow_line.is_some())));
    if let Some(line) = snow_line {
        p.push(("snow_line", f(line)));
    }
    p.push(("sea", ParamValue::Bool(sea_level.is_some())));
    if let Some(level) = sea_level {
        p.push(("sea_level", f(level)));
    }
    p
}

/// Wire an Erosion node's height, flow and deposit outputs into a Surface Colour node.
pub(super) fn colour_from(
    b: &mut Builder,
    height_node: NodeId,
    erosion: NodeId,
    biome: &str,
    snow_line: Option<f32>,
    sea_level: Option<f32>,
    caption: &str,
) -> NodeId {
    let colour = b.add(
        "surface_colour",
        &surface_params(biome, snow_line, sea_level),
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
pub(super) fn fine_detail(
    b: &mut Builder,
    from: NodeId,
    scale: f32,
    height: f32,
) -> (NodeId, NodeId) {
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

/// One predict question plus the wire-it-up lesson, for the shorter Recipes.
/// `task` is (node, param, prompt, hint, minimum that passes, value the solution sets).
pub(super) fn short_lessons(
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

/// A winding river line across a square map of side `size`, down the slope of a Slope Ramp
/// rising towards `angle_deg`: edge to edge through the centre, swinging up to `amp` metres
/// either side in about `waves` bends, with the bends easing out towards both ends.
pub(super) fn winding_course(
    size: f32,
    angle_deg: f32,
    amp: f32,
    waves: f32,
    width: f32,
) -> ParamValue {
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

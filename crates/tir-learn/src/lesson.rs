//! Lesson scripts: `lessons/*.toml`.
//!
//! ```toml
//! title = "Rolling Hills: predict"
//! [[steps]]
//! kind = "predict"
//! prompt = "What happens if you bypass Terrace?"
//! options = ["The steps disappear", "The hills get taller", "Nothing"]
//! answer = 0
//! explain = "Terrace is what cuts the slopes into steps."
//! [steps.action]
//! op = "set_bypass"
//! node = 2
//! old = false
//! new = true
//!
//! [[steps]]
//! kind = "modify"
//! prompt = "Make the hills twice as tall (about 1600 m)."
//! hints = ["Find the slider called Hill height.", "Drag it to 1600."]
//! [steps.check]
//! node = 1
//! param = "height"
//! min = 1500.0
//! [steps.solution]
//! node = 1
//! param = "height"
//! value = 1600.0
//!
//! [[steps]]
//! kind = "wire"
//! prompt = "All the wires have been removed. Reconnect the graph."
//! ```

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use tir_core::{Action, Graph, NodeId, ParamValue, Registry};
use tir_project::Project;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StepKind {
    Predict,
    Modify,
    Wire,
}

/// A rule on the graph: a parameter in a range, a node type present, or a bypass state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct Check {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<NodeId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub param: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub equals: Option<ParamValue>,
    /// A node of this type must exist in the graph.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bypass: Option<bool>,
}

impl Check {
    /// Evaluate against a graph whose params have been filled with schema defaults
    /// (see `normalised_graph`), so an untouched slider still has a value.
    pub fn passes(&self, g: &Graph) -> bool {
        if let Some(t) = &self.has_type
            && !g.nodes.values().any(|n| &n.type_id == t)
        {
            return false;
        }
        let Some(id) = self.node else { return true };
        let Some(n) = g.nodes.get(&id) else {
            return false;
        };
        if let Some(b) = self.bypass
            && n.bypass != b
        {
            return false;
        }
        if let Some(p) = &self.param {
            let Some(v) = n.params.get(p) else {
                return false;
            };
            if let Some(e) = &self.equals
                && v != e
            {
                return false;
            }
            let x = v.as_f32();
            if self.min.is_some_and(|m| x < m) || self.max.is_some_and(|m| x > m) {
                return false;
            }
        }
        true
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Solution {
    pub node: NodeId,
    pub param: String,
    pub value: ParamValue,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Step {
    pub kind: StepKind,
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<usize>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub explain: String,
    /// Predict: the change performed after the student commits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<Action>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hints: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<Check>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub solution: Option<Solution>,
}

impl Step {
    /// The node and setting a Modify step asks the student to change, if its check names one.
    pub fn target(&self) -> Option<(NodeId, &str)> {
        let c = self.check.as_ref()?;
        (self.kind == StepKind::Modify).then_some((c.node?, c.param.as_deref()?))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Lesson {
    pub title: String,
    /// Uses Advanced mode's tools (the Outliner, the tool palette, masks on groups), so it is
    /// shown in Advanced mode as well as in Learning. Written only when set.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub advanced: bool,
    #[serde(default)]
    pub steps: Vec<Step>,
}

impl Lesson {
    pub fn to_toml(&self) -> Result<String> {
        Ok(toml::to_string_pretty(self)?)
    }
    pub fn from_toml(s: &str) -> Result<Lesson> {
        Ok(toml::from_str(s)?)
    }
}

pub fn load_lessons(project: &Project) -> Result<Vec<(String, Lesson)>> {
    let registry = tir_nodes::registry();
    project
        .lesson_files()
        .into_iter()
        .map(|p| {
            let s = std::fs::read_to_string(&p).with_context(|| p.display().to_string())?;
            let mut l = Lesson::from_toml(&s).with_context(|| p.display().to_string())?;
            migrate_lesson(&mut l, &project.graph, &registry);
            Ok((p.file_name().unwrap().to_string_lossy().into_owned(), l))
        })
        .collect()
}

/// A lesson written before a setting it names was replaced (see `tir_core::migrate`) follows
/// the setting, as the project's promoted sliders do: its checks, solutions and set-param
/// actions move to the new name, their values mapped the same way.
pub fn migrate_lesson(lesson: &mut Lesson, g: &Graph, registry: &Registry) {
    let rename = |node: NodeId, param: &str| {
        let n = g.nodes.get(&node)?;
        registry.schema(&n.type_id)?.migrate_slider_for(param)
    };
    let value = |r: &tir_core::SliderRename, v: &ParamValue| match v {
        ParamValue::Float(x) => ParamValue::Float(r.value(*x)),
        ParamValue::Int(i) => ParamValue::Float(r.value(*i as f32)),
        other => other.clone(),
    };
    for s in &mut lesson.steps {
        if let Some(c) = &mut s.check
            && let (Some(id), Some(p)) = (c.node, c.param.clone())
            && let Some(r) = rename(id, &p)
        {
            c.param = Some(r.param.into());
            (c.min, c.max) = match (c.min, c.max, r.wrap) {
                (None, None, _) => (None, None),
                (Some(lo), Some(hi), _) => {
                    let (lo, hi) = r.range(lo, hi);
                    (Some(lo), Some(hi))
                }
                // An open end of a compass range runs to the end of the old circle.
                (lo, hi, Some(period)) => {
                    let (lo, hi) = r.range(lo.unwrap_or(0.0), hi.unwrap_or(period));
                    (Some(lo), Some(hi))
                }
                (lo, hi, None) => {
                    let (lo, hi) = (lo.map(|v| r.value(v)), hi.map(|v| r.value(v)));
                    if r.scale < 0.0 { (hi, lo) } else { (lo, hi) }
                }
            };
            if let Some(e) = &c.equals {
                c.equals = Some(value(&r, e));
            }
        }
        if let Some(sol) = &mut s.solution
            && let Some(r) = rename(sol.node, &sol.param)
        {
            sol.param = r.param.into();
            sol.value = value(&r, &sol.value);
        }
        if let Some(Action::SetParam {
            node,
            name,
            old,
            new,
        }) = &mut s.action
            && let Some(r) = rename(*node, name)
        {
            *name = r.param.into();
            *new = value(&r, new);
            if let Some(o) = old {
                *o = value(&r, o);
            }
        }
    }
}

/// Validate a lesson against its project (FR-L11 `tir lesson-check`):
/// - every referenced node and parameter exists;
/// - predict steps have a valid answer and an applicable action;
/// - modify steps have a check that fails on the reference graph and passes once the solution
///   is applied (otherwise the task is trivial or impossible);
/// - wire steps need a graph with at least one wire.
pub fn check_lesson(project: &Project, lesson: &Lesson, registry: &Registry) -> Result<()> {
    let g = &project.graph;
    // A lesson file whose steps are under a mistyped name (`[[step]]`) reads as a lesson with
    // none: it used to pass every check and show an empty lesson.
    if lesson.steps.is_empty() {
        bail!("the lesson has no steps (they are written as [[steps]])");
    }
    for (i, s) in lesson.steps.iter().enumerate() {
        let n = i + 1;
        if s.prompt.trim().is_empty() {
            bail!("step {n}: empty prompt");
        }
        match s.kind {
            StepKind::Predict => {
                if s.options.len() < 2 {
                    bail!("step {n}: predict needs at least two options");
                }
                let Some(a) = s.answer else {
                    bail!("step {n}: predict needs an answer")
                };
                if a >= s.options.len() {
                    bail!("step {n}: answer index out of range");
                }
                let Some(action) = &s.action else {
                    bail!("step {n}: predict needs an action")
                };
                let mut copy = g.clone();
                action
                    .apply(&mut copy)
                    .with_context(|| format!("step {n}: action does not apply"))?;
            }
            StepKind::Modify => {
                let Some(check) = &s.check else {
                    bail!("step {n}: modify needs a check")
                };
                if let (Some(id), Some(p)) = (check.node, &check.param) {
                    let node = g
                        .nodes
                        .get(&id)
                        .with_context(|| format!("step {n}: node {} not in graph", id.0))?;
                    let schema = registry
                        .schema(&node.type_id)
                        .with_context(|| format!("step {n}: unknown node type {}", node.type_id))?;
                    if schema.param_schema(p).is_none() {
                        bail!("step {n}: {} has no parameter `{p}`", node.type_id);
                    }
                }
                if check.param.is_some()
                    && check.min.is_none()
                    && check.max.is_none()
                    && check.equals.is_none()
                {
                    bail!("step {n}: a parameter check needs min, max or equals");
                }
                let g = &normalised_graph(g, registry);
                if check.passes(g) {
                    bail!(
                        "step {n}: check already passes on the reference graph; the task is trivial"
                    );
                }
                let Some(sol) = &s.solution else {
                    bail!("step {n}: modify needs a solution")
                };
                let mut copy = g.clone();
                let node = copy
                    .node_mut(sol.node)
                    .with_context(|| format!("step {n}: solution node missing"))?;
                let value = registry
                    .schema(&node.type_id)
                    .and_then(|s| s.param_schema(&sol.param))
                    .map(|ps| ps.clamp(sol.value.clone()))
                    .unwrap_or_else(|| sol.value.clone());
                node.params.insert(sol.param.clone(), value);
                if !check.passes(&copy) {
                    bail!("step {n}: solution does not satisfy the check");
                }
            }
            StepKind::Wire => {
                if g.wires.is_empty() {
                    bail!("step {n}: wire-it-up needs a graph with wires");
                }
            }
        }
    }
    Ok(())
}

/// A copy of the graph with every node's params normalised (defaults filled, values clamped).
pub fn normalised_graph(g: &Graph, registry: &Registry) -> Graph {
    let mut c = g.clone();
    for n in c.nodes.values_mut() {
        if let Some(s) = registry.schema(&n.type_id) {
            n.params = s.normalise_params(&n.params);
        }
    }
    c
}

/// A Wire-it-up variant of a graph: every wire removed (FR-L7).
pub fn unwired(g: &Graph) -> Graph {
    let mut c = g.clone();
    c.wires.clear();
    c
}

/// Output similarity in [0, 1] between two scalar fields of the same size: 1 − normalised mean
/// absolute difference. Used to grade Wire-it-up by result, not by wire identity.
pub fn similarity(a: &tir_core::Field, b: &tir_core::Field) -> f32 {
    if a.data.len() != b.data.len() {
        return 0.0;
    }
    let (lo, hi) = a.min_max();
    let range = (hi - lo).max(1e-6);
    let mad = a
        .data
        .iter()
        .zip(&b.data)
        .map(|(x, y)| (x - y).abs())
        .sum::<f32>()
        / a.data.len() as f32;
    (1.0 - mad / range).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fictional lesson written for the Thaw Lakes and Dunes bearings of 14 Nov 2026 (from
    /// +y) and for Aspect's maths angle follows them to today's keys, its numbers turned the
    /// same way the saved values are. One written before 14 Nov (from −y, as now) is left alone.
    #[test]
    fn a_lesson_on_an_old_compass_setting_follows_it() {
        let registry = tir_nodes::registry();
        let mut g = Graph::new();
        let lakes = g.add_node("thaw_lakes", Default::default(), [0.0, 0.0]);
        let dunes = g.add_node("dunes", Default::default(), [0.0, 0.0]);
        let aspect = g.add_node("aspect", Default::default(), [0.0, 0.0]);
        let step = |node, param: &str, min, max, value: f32| Step {
            kind: StepKind::Modify,
            prompt: "Turn it.".into(),
            options: vec![],
            answer: None,
            explain: String::new(),
            action: Some(Action::SetParam {
                node,
                name: param.into(),
                old: Some(ParamValue::Float(20.0)),
                new: ParamValue::Float(value),
            }),
            hints: vec![],
            check: Some(Check {
                node: Some(node),
                param: Some(param.into()),
                min,
                max,
                ..Default::default()
            }),
            solution: Some(Solution {
                node,
                param: param.into(),
                value: ParamValue::Float(value),
            }),
        };
        let mut l = Lesson {
            title: "T".into(),
            advanced: false,
            steps: vec![
                step(lakes, "bearing", Some(140.0), Some(170.0), 150.0),
                step(dunes, "wind_bearing", Some(180.0), None, 290.0),
                step(lakes, "direction", Some(10.0), Some(40.0), 30.0),
                step(aspect, "direction", Some(60.0), Some(120.0), 90.0),
            ],
        };
        migrate_lesson(&mut l, &g, &registry);
        let [a, b, older, asp] = &l.steps[..] else {
            panic!()
        };
        let c = a.check.as_ref().unwrap();
        assert_eq!(c.param.as_deref(), Some("direction"));
        assert_eq!((c.min, c.max), (Some(10.0), Some(40.0)));
        assert_eq!(a.solution.as_ref().unwrap().value, ParamValue::Float(30.0));
        let Some(Action::SetParam { name, old, new, .. }) = &a.action else {
            panic!()
        };
        // The step's old value (20) was a +y bearing too: 160 from −y.
        assert_eq!(
            (name.as_str(), old, new),
            (
                "direction",
                &Some(ParamValue::Float(160.0)),
                &ParamValue::Float(30.0)
            )
        );
        // Wind at 180° or more from +y: 180° to 360° from north at −y.
        let c = b.check.as_ref().unwrap();
        assert_eq!(c.param.as_deref(), Some("direction"));
        assert_eq!((c.min, c.max), (Some(180.0), Some(360.0)));
        assert_eq!(b.solution.as_ref().unwrap().value, ParamValue::Float(250.0));
        // Written before 14 Nov: already today's convention.
        let c = older.check.as_ref().unwrap();
        assert_eq!(c.param.as_deref(), Some("direction"));
        assert_eq!((c.min, c.max), (Some(10.0), Some(40.0)));
        // Aspect's maths 60..120 (towards +y, south) is the bearing 150..210.
        let c = asp.check.as_ref().unwrap();
        assert_eq!(c.param.as_deref(), Some("bearing"));
        assert_eq!((c.min, c.max), (Some(150.0), Some(210.0)));
        assert_eq!(
            asp.solution.as_ref().unwrap().value,
            ParamValue::Float(180.0)
        );
        // Migrating again changes nothing.
        let once = l.clone();
        migrate_lesson(&mut l, &g, &registry);
        assert_eq!(l, once);
    }

    #[test]
    fn lesson_toml_round_trips() {
        let l = Lesson {
            title: "T".into(),
            advanced: false,
            steps: vec![Step {
                kind: StepKind::Predict,
                prompt: "Q?".into(),
                options: vec!["a".into(), "b".into()],
                answer: Some(1),
                explain: "because".into(),
                action: Some(Action::SetBypass {
                    node: NodeId(2),
                    old: false,
                    new: true,
                }),
                hints: vec![],
                check: None,
                solution: None,
            }],
        };
        let s = l.to_toml().unwrap();
        assert!(s.contains("kind = \"predict\""), "{s}");
        assert_eq!(Lesson::from_toml(&s).unwrap(), l);
    }

    #[test]
    fn a_lesson_whose_steps_were_not_read_fails_the_check() {
        // `[[step]]` for `[[steps]]`: the file reads, with no steps in it.
        let l = Lesson::from_toml(
            r#"title = "T"

[[step]]
kind = "predict"
prompt = "Q?"
"#,
        )
        .unwrap();
        assert!(l.steps.is_empty());
        let err = check_lesson(&Project::new("P"), &l, &tir_nodes::registry()).unwrap_err();
        assert!(err.to_string().contains("no steps"), "{err}");
    }

    #[test]
    fn similarity_is_one_for_identical_fields() {
        let f = tir_core::Field::from_fn(4, 4, tir_core::Extent::square(4.0), |x, _| x as f32);
        assert_eq!(similarity(&f, &f), 1.0);
        let g = f.map(|v| v + 1.5);
        assert!(similarity(&f, &g) < 1.0 && similarity(&f, &g) > 0.0);
    }
}

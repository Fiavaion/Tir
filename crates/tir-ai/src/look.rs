//! Looking at the result: after a plan, render the terrain it leaves, show the picture to a
//! vision model, and when the picture does not match the request run exactly one correction
//! round, then look once more for the final verdict.

use crate::{
    ChatMessage, Job, Plan, PlanFormat, Provider, Reply, apply_checked, describe, plan_round,
    system_prompt_for,
};
use anyhow::{Result, anyhow};
use serde::Deserialize;
use std::time::Instant;
use tir_core::{Action, Graph, Registry};

/// Graph → PNG of the lit terrain.
pub type Render<'a> = dyn Fn(&Graph) -> Result<Vec<u8>> + 'a;

/// What the vision model said about one picture.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Verdict {
    #[serde(default = "yes")]
    pub matches: bool,
    #[serde(default)]
    pub verdict: String,
    #[serde(default)]
    pub fix: String,
}

fn yes() -> bool {
    true
}

/// The picture that was judged and the judgement.
#[derive(Clone, Debug)]
pub struct Look {
    pub png: Vec<u8>,
    pub verdict: Verdict,
    /// A correction round ran before this picture.
    pub corrected: bool,
    pub model: String,
}

pub struct Outcome {
    pub reply: Reply,
    /// All actions to apply, against the original graph (first plan plus any correction).
    pub plan: Plan,
    pub look: Option<Look>,
    pub notes: Vec<String>,
    /// Seconds per stage, in order.
    pub timings: Vec<(String, f32)>,
}

pub fn verdict_schema() -> serde_json::Value {
    serde_json::json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["matches", "verdict", "fix"],
        "properties": {
            "matches": {"type": "boolean"},
            "verdict": {"type": "string"},
            "fix": {"type": "string"}
        }
    })
}

const JUDGE: &str = "You check renders from Tír, a terrain generator. The picture is a lit 3D view of a heightfield seen from above at an angle, coloured by slope, height and water (snow white, rock grey or brown, vegetation green, sand pale, water blue). You are told what the user asked for and what was changed. Judge only what the picture shows. Answer with JSON only: {\"matches\": true|false, \"verdict\": \"<one short sentence: what the picture shows compared with the request>\", \"fix\": \"<if it does not match: the single most important change, in plain terrain words (e.g. 'the peaks are still rounded: increase ridge sharpness'); empty if it matches>\"}. Split the request into its parts (for example 'sharper peaks' and 'snow lower down') and check each part in the picture on its own; do not trust the list of changes, a change can be too small to show. matches=true only when every part is clearly visible; if any part is missing or too faint to notice, matches=false and the fix names that part.";

fn parse_verdict(text: &str) -> Result<Verdict> {
    if let Ok(v) = serde_json::from_str::<Verdict>(text) {
        return Ok(v);
    }
    let s = text
        .find('{')
        .ok_or_else(|| anyhow!("no JSON verdict: {text}"))?;
    let e = text
        .rfind('}')
        .filter(|e| *e > s)
        .ok_or_else(|| anyhow!("no JSON verdict: {text}"))?;
    serde_json::from_str::<Verdict>(&text[s..=e]).map_err(|e| anyhow!("bad verdict ({e}): {text}"))
}

/// Ask the eye about one picture.
pub fn judge(eye: &dyn Provider, request: &str, changes: &[String], png: &[u8]) -> Result<Verdict> {
    let msg = ChatMessage::user(format!(
        "The user asked: \"{request}\"\nChanges made:\n{}\nDoes this render show what the user asked for?",
        if changes.is_empty() {
            "  (none)".to_string()
        } else {
            changes.iter().map(|c| format!("  - {c}")).collect::<Vec<_>>().join("\n")
        }
    ))
    .with_png(png);
    let text = eye.chat(JUDGE, &[msg], &verdict_schema())?;
    parse_verdict(&text)
}

fn apply_all(graph: &Graph, registry: &Registry, actions: &[Action]) -> Result<Graph> {
    Ok(apply_checked(graph, registry, actions)?.1)
}

/// Plan, then look and correct at most once. Without an eye or a renderer this is just the
/// planning round. Rendering or looking failures never fail the request: the plan stands and
/// a note says why there is no verdict. `format` is the reply shape the prompt teaches
/// (Edits or Graph, already resolved); `examples` must be in the same shape.
#[allow(clippy::too_many_arguments)]
pub fn run(
    planner: &dyn Provider,
    eye: Option<&dyn Provider>,
    planner_sees: bool,
    render: Option<&Render<'_>>,
    job: &Job,
    examples: &str,
    history: &[ChatMessage],
    format: PlanFormat,
) -> Result<Outcome> {
    let mut notes = Vec::new();
    let mut timings = Vec::new();
    let mut clock = Instant::now();
    let mut lap = |name: &str, timings: &mut Vec<(String, f32)>| {
        timings.push((name.to_string(), clock.elapsed().as_secs_f32()));
        clock = Instant::now();
    };
    let request = history
        .iter()
        .rev()
        .find(|m| m.role == "user")
        .map(|m| m.content.clone())
        .unwrap_or_default();
    let system_for = |g: &Graph| {
        system_prompt_for(
            job.registry,
            g,
            job.extent_m,
            job.height_range,
            job.teaching,
            examples,
            format,
        )
    };

    // A planner that can see gets the current picture with the request ("this looks too
    // smooth" needs it).
    let mut hist = history.to_vec();
    if let (Some(_), true, Some(r)) = (eye, planner_sees, render)
        && !job.graph.nodes.is_empty()
        && let Some(last) = hist.iter_mut().rev().find(|m| m.role == "user")
    {
        match r(job.graph) {
            Ok(png) => {
                *last = last.clone().with_png(&png);
                last.content
                    .push_str("\n(The attached picture is how the terrain looks now.)");
            }
            Err(e) => notes.push(format!("could not render the current terrain: {e:#}")),
        }
        lap("render before", &mut timings);
    }

    let (reply, plan) = plan_round(
        planner,
        &system_for(job.graph),
        job,
        job.graph,
        &hist,
        format,
    )?;
    lap("plan", &mut timings);
    let (Some(eye), Some(render)) = (eye, render) else {
        return Ok(Outcome {
            reply,
            plan,
            look: None,
            notes,
            timings,
        });
    };
    if plan.actions.is_empty() {
        return Ok(Outcome {
            reply,
            plan,
            look: None,
            notes,
            timings,
        });
    }
    let eye_name = eye.name();
    let g1 = apply_all(job.graph, job.registry, &plan.actions)?;
    let png1 = match render(&g1) {
        Ok(p) => p,
        Err(e) => {
            notes.push(format!("could not render the result to look at it: {e:#}"));
            return Ok(Outcome {
                reply,
                plan,
                look: None,
                notes,
                timings,
            });
        }
    };
    lap("render", &mut timings);
    let changes1: Vec<String> = plan.actions.iter().map(describe).collect();
    let v1 = match judge(eye, &request, &changes1, &png1) {
        Ok(v) => v,
        Err(e) => {
            notes.push(format!("{eye_name} could not judge the picture: {e:#}"));
            return Ok(Outcome {
                reply,
                plan,
                look: None,
                notes,
                timings,
            });
        }
    };
    lap("look", &mut timings);
    let first = Look {
        png: png1.clone(),
        verdict: v1.clone(),
        corrected: false,
        model: eye_name.clone(),
    };
    if v1.matches {
        return Ok(Outcome {
            reply,
            plan,
            look: Some(first),
            notes,
            timings,
        });
    }

    // The single correction round, planned against the graph the first plan left.
    let mut again = hist.clone();
    again.push(ChatMessage::assistant(
        serde_json::to_string(&reply).unwrap_or_default(),
    ));
    let reply_with = if format == PlanFormat::Graph {
        "Reply with JSON giving the whole graph with the fix (the current graph unchanged if you think it is right)."
    } else {
        "Reply with JSON listing only the further edits that fix this (an empty list if you think it is right)."
    };
    let mut ask = ChatMessage::user(format!(
        "I rendered the result and looked at it. Verdict: {} What to change: {} The CURRENT GRAPH now includes your changes. {reply_with}",
        v1.verdict,
        if v1.fix.is_empty() {
            "(no suggestion)"
        } else {
            &v1.fix
        }
    ));
    if planner_sees {
        ask = ask.with_png(&png1);
    }
    again.push(ask);
    let (reply2, plan2) = match plan_round(planner, &system_for(&g1), job, &g1, &again, format) {
        Ok(r) => r,
        Err(e) => {
            notes.push(format!("the correction round failed: {e:#}"));
            return Ok(Outcome {
                reply,
                plan,
                look: Some(first),
                notes,
                timings,
            });
        }
    };
    lap("correct", &mut timings);
    if plan2.actions.is_empty() {
        let why = reply2.say.trim();
        notes.push(if why.is_empty() {
            "after looking, the assistant proposed no further change".to_string()
        } else {
            format!("after looking, the assistant proposed no further change: {why}")
        });
        return Ok(Outcome {
            reply,
            plan,
            look: Some(first),
            notes,
            timings,
        });
    }
    let g2 = apply_all(&g1, job.registry, &plan2.actions)?;
    let mut all = plan;
    all.actions.extend(plan2.actions);
    all.warnings.extend(plan2.warnings);
    all.replies.extend(plan2.replies);
    let reply = Reply {
        say: format!("{} {}", reply.say, reply2.say).trim().to_string(),
        edits: reply.edits.into_iter().chain(reply2.edits).collect(),
        ..Default::default()
    };
    // Final look: verdict only, no further correction.
    let look = match render(&g2) {
        Ok(png2) => {
            lap("render", &mut timings);
            let changes: Vec<String> = all.actions.iter().map(describe).collect();
            match judge(eye, &request, &changes, &png2) {
                Ok(v2) => {
                    lap("look", &mut timings);
                    Look {
                        png: png2,
                        verdict: v2,
                        corrected: true,
                        model: eye_name,
                    }
                }
                Err(e) => {
                    notes.push(format!(
                        "{eye_name} could not judge the corrected picture: {e:#}"
                    ));
                    first
                }
            }
        }
        Err(e) => {
            notes.push(format!("could not render the corrected result: {e:#}"));
            first
        }
    };
    Ok(Outcome {
        reply,
        plan: all,
        look: Some(look),
        notes,
        timings,
    })
}

/// The verdict line for the panel and the CLI.
pub fn verdict_line(l: &Look) -> String {
    let mark = if l.verdict.matches {
        "looks right"
    } else {
        "not quite"
    };
    let after = if l.corrected {
        " after one correction"
    } else {
        ""
    };
    let fix = if !l.verdict.matches && !l.verdict.fix.is_empty() {
        format!(" Still to do: {}", l.verdict.fix)
    } else {
        String::new()
    };
    format!(
        "Looked at the result{after} ({mark}): {}{fix}",
        l.verdict.verdict
    )
}

#[cfg(test)]
mod tests {
    use super::parse_verdict;

    #[test]
    fn a_reply_that_is_not_a_verdict_is_an_error_not_a_crash() {
        // The closing brace before the opening one used to cut the text backwards and panic.
        for text in ["} and then {", "}{", "no braces at all", "{", "}"] {
            assert!(parse_verdict(text).is_err(), "{text}");
        }
        let v =
            parse_verdict("Sure: {\"matches\": true, \"verdict\": \"snow\", \"fix\": \"\"} done")
                .unwrap();
        assert!(v.matches);
    }
}

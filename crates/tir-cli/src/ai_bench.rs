//! `tir ai-bench`: run the fixed layout/material briefs (crates/tir-ai/bench/layout-briefs.toml)
//! through the assistant from an empty project, cook what it built, and run the machine checks
//! from `tir_ai::bench` on the result. `--repeats N` runs each brief N times and reports the
//! pass rate per brief (k/N) and overall (mean ± spread across the repeats). Writes
//! `<out>/ai-bench-<provider>-<model>.json` and `.md`, and each result project under
//! `<out>/ai-bench-<provider>-<model>/<brief id>/` (`…/<brief id>/r<k>/` with repeats) so it
//! can be rendered with `tir snapshot`. The model's raw replies and the planner's repairs are
//! kept in the JSON, so `--rescore` can plan them again offline with the current harness.

use anyhow::{Context, Result, bail};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::time::Instant;
use tir_ai::bench::{self, Brief, CheckResult, Cooked};
use tir_ai::{AiSettings, ChatMessage, PlanFormat, ProviderKind};
use tir_core::{CancelToken, CookTarget, DataKind, Value};
use tir_project::Project;

/// Cook resolution for the checks: coarse, but the layouts under test are large features.
const RES: u32 = 257;

pub struct Options {
    pub provider: Option<String>,
    pub model: Option<String>,
    /// Claude effort: low (default), medium or high.
    pub effort: Option<String>,
    /// Keep only briefs whose id contains one of these comma-separated words.
    pub filter: Option<String>,
    pub out: PathBuf,
    /// Score the saved result projects again with the current checks instead of asking the
    /// model (no network, no spend). Latency and tokens come from the saved JSON. A saved
    /// raw reply is planned again with the current parser, planner and repairs; an older
    /// result without one gets the graph-level repairs on its saved project. Each row then
    /// records whether it passed before the repairs.
    pub rescore: bool,
    /// Runs per brief (at least 1).
    pub repeats: usize,
    /// Reply format: edits | graph | auto. Defaults to the saved assistant settings.
    pub plan_format: Option<String>,
}

#[derive(Clone)]
struct Row {
    id: String,
    repeat: usize,
    text: String,
    seconds: f32,
    tokens: (u64, u64),
    actions: usize,
    warnings: Vec<String>,
    /// Repairs the planner (or, on rescore, the graph-level repair) made.
    repairs: Vec<String>,
    /// The model's raw replies, in order.
    replies: Vec<String>,
    error: Option<String>,
    universal: Vec<CheckResult>,
    checks: Vec<CheckResult>,
    graph: String,
    /// On rescore: whether the same result passed without the repairs.
    passed_before_repair: Option<bool>,
    /// The Spark model was not loaded, so this run measured nothing about the model.
    not_loaded: bool,
}

/// After this many `ModelNotLoaded` errors in a row the benchmark stops.
const ABORT_AFTER_NOT_LOADED: usize = 3;

impl Row {
    fn universal_ok(&self) -> bool {
        self.universal.iter().all(|c| c.pass)
    }
    fn passed(&self) -> bool {
        self.universal_ok() && self.checks.iter().all(|c| c.pass)
    }
    fn universal_pass(&self, kind: &str) -> bool {
        self.universal.iter().any(|c| c.kind == kind && c.pass)
    }
    /// "yes", "NO", or "-" when the check never ran (an earlier step failed).
    fn universal_mark(&self, kind: &str) -> &'static str {
        match self.universal.iter().find(|c| c.kind == kind) {
            Some(c) if c.pass => "yes",
            Some(_) => "NO",
            None => "-",
        }
    }
}

fn fail(kind: &str, detail: impl Into<String>) -> CheckResult {
    CheckResult {
        kind: kind.into(),
        pass: false,
        detail: detail.into(),
    }
}

fn ok(kind: &str, detail: impl Into<String>) -> CheckResult {
    CheckResult {
        kind: kind.into(),
        pass: true,
        detail: detail.into(),
    }
}

fn slug(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// Provider and model from the flags over the saved settings, as `tir ask` does.
fn configure(settings: &mut AiSettings, o: &Options) -> Result<(String, String)> {
    settings.look = false;
    if let Some(pr) = &o.provider {
        settings.provider = match pr.as_str() {
            "claude" => ProviderKind::Claude,
            "spark" => ProviderKind::Spark,
            "local" => ProviderKind::Local,
            other => bail!("provider must be local, claude or spark, not {other}"),
        };
    }
    if settings.provider == ProviderKind::Claude
        && settings.claude_api_key.is_empty()
        && let Ok(k) = std::env::var("ANTHROPIC_API_KEY")
    {
        settings.claude_api_key = k;
    }
    if let Some(e) = &o.effort {
        if !["low", "medium", "high"].contains(&e.as_str()) {
            bail!("effort must be low, medium or high, not {e}");
        }
        settings.claude_effort = e.clone();
    }
    if let Some(m) = &o.model {
        match settings.provider {
            ProviderKind::Local => settings.ollama_model = m.clone(),
            ProviderKind::Claude => settings.claude_model = m.clone(),
            ProviderKind::Spark => settings.spark_plan_model = m.clone(),
        }
    }
    if let Some(f) = &o.plan_format {
        settings.plan_format = PlanFormat::parse(f)?;
    }
    Ok(match settings.provider {
        ProviderKind::Local => ("local".into(), settings.ollama_model.clone()),
        ProviderKind::Claude => ("claude".into(), settings.claude_model.clone()),
        ProviderKind::Spark => (
            "spark".into(),
            settings.spark_model(tir_ai::SparkRole::Plan),
        ),
    })
}

fn empty_row(brief: &Brief, repeat: usize) -> Row {
    Row {
        id: brief.id.clone(),
        repeat,
        text: brief.text.clone(),
        seconds: 0.0,
        tokens: (0, 0),
        actions: 0,
        warnings: vec![],
        repairs: vec![],
        replies: vec![],
        error: None,
        universal: vec![],
        checks: vec![],
        graph: String::new(),
        passed_before_repair: None,
        not_loaded: false,
    }
}

fn run_brief(settings: &AiSettings, brief: &Brief, repeat: usize, project_dir: &Path) -> Row {
    let mut row = empty_row(brief, repeat);
    let p = Project::new(&brief.id);
    let reg = tir_nodes::shared_registry();
    let job = tir_ai::Job {
        registry: &reg,
        graph: &p.graph,
        extent_m: p.meta.extent.size_m[0],
        height_range: None,
        teaching: false,
    };
    let history = vec![ChatMessage::user(brief.text.clone())];
    let before = tir_ai::claude_tokens();
    let t = Instant::now();
    let asked = tir_ai::ask(settings, &job, &history, None);
    row.seconds = t.elapsed().as_secs_f32();
    let after = tir_ai::claude_tokens();
    row.tokens = (after.0 - before.0, after.1 - before.1);
    let out = match asked {
        Ok(o) => o,
        Err(e) => {
            if let Some(f) = e.downcast_ref::<tir_ai::PlanFailed>() {
                row.replies = f.replies.clone();
            }
            // The typed error when it survives, else the client's own wording.
            let full = format!("{e:#}");
            row.not_loaded = e.chain().any(|c| {
                matches!(
                    c.downcast_ref::<tir_ai::spark::SparkError>(),
                    Some(tir_ai::spark::SparkError::ModelNotLoaded(_))
                )
            }) || full.contains("not loaded on the Spark server");
            let msg = full.chars().take(300).collect::<String>();
            row.universal.push(fail("plan_valid", msg.clone()));
            row.error = Some(msg);
            return row;
        }
    };
    row.replies = out.plan.replies.clone();
    apply_and_check(&mut row, p, &out.plan, brief, project_dir);
    row
}

/// Apply a plan to the empty project `p`, save it, cook and check it.
fn apply_and_check(row: &mut Row, mut p: Project, plan: &tir_ai::Plan, brief: &Brief, dir: &Path) {
    let reg = tir_nodes::shared_registry();
    row.actions = plan.actions.len();
    row.warnings = plan.warnings.clone();
    row.repairs = plan.repairs().map(str::to_string).collect();
    if let Err(e) = crate::apply_assistant_plan(&mut p, plan.actions.clone()) {
        let msg = format!("the plan did not apply: {e:#}");
        row.universal.push(fail("plan_valid", msg.clone()));
        row.error = Some(msg);
        return;
    }
    row.universal.push(ok(
        "plan_valid",
        format!(
            "{} actions, {} warnings, {} repairs",
            row.actions,
            row.warnings.len(),
            row.repairs.len()
        ),
    ));
    row.graph = tir_ai::graph_prompt(&p.graph);
    let _ = std::fs::remove_dir_all(dir);
    let _ = p.save(dir);
    cook_and_check(row, &p, &reg, brief);
}

/// A row for `brief` rebuilt from a previous run's JSON row and its saved project, with the
/// current harness: a saved raw reply is planned again offline (parser, planner, repairs);
/// without one, the saved project gets the graph-level repairs. `passed_before_repair` says
/// whether the result passed the current checks without them.
fn rescore_brief(prior: &serde_json::Value, brief: &Brief, repeat: usize, dir: &Path) -> Row {
    let get = |k: &str| prior[k].clone();
    let results =
        |k: &str| -> Vec<CheckResult> { serde_json::from_value(get(k)).unwrap_or_default() };
    let mut row = empty_row(brief, repeat);
    row.seconds = prior["seconds"].as_f64().unwrap_or(0.0) as f32;
    row.tokens = (
        prior["claude_tokens"]["input"].as_u64().unwrap_or(0),
        prior["claude_tokens"]["output"].as_u64().unwrap_or(0),
    );
    row.actions = prior["actions"].as_u64().unwrap_or(0) as usize;
    row.warnings = serde_json::from_value(get("warnings")).unwrap_or_default();
    row.replies = serde_json::from_value(get("replies")).unwrap_or_default();
    row.error = prior["error"].as_str().map(str::to_string);
    row.universal = results("universal");
    row.checks = results("checks");
    row.graph = prior["graph"].as_str().unwrap_or("").to_string();
    let reg = tir_nodes::shared_registry();
    let plan_ok = row
        .universal
        .iter()
        .any(|c| c.kind == "plan_valid" && c.pass);
    let saved = if plan_ok {
        Project::load(dir).ok()
    } else {
        None
    };
    // Before: the saved result as it was, under the current checks.
    let before = saved.as_ref().map(|p| {
        let mut b = row.clone();
        b.universal.retain(|c| c.kind == "plan_valid");
        b.checks.clear();
        cook_and_check(&mut b, p, &reg, brief);
        b.passed()
    });
    row.passed_before_repair = Some(before.unwrap_or(false));
    if let Some(text) = row.replies.last().cloned() {
        // Plan the last reply again, offline, from an empty project.
        let p = Project::new(&brief.id);
        let job = tir_ai::Job {
            registry: &reg,
            graph: &p.graph,
            extent_m: p.meta.extent.size_m[0],
            height_range: None,
            teaching: false,
        };
        let replies = std::mem::take(&mut row.replies);
        let mut fresh = empty_row(brief, repeat);
        fresh.seconds = row.seconds;
        fresh.tokens = row.tokens;
        fresh.replies = replies;
        match tir_ai::replan(&text, &job) {
            Ok((_, plan)) => {
                apply_and_check(&mut fresh, Project::new(&brief.id), &plan, brief, dir);
            }
            Err(e) => {
                let msg = format!("{e:#}").chars().take(300).collect::<String>();
                fresh.universal.push(fail("plan_valid", msg.clone()));
                fresh.error = Some(msg);
            }
        }
        fresh.passed_before_repair = row.passed_before_repair;
        return fresh;
    }
    let Some(mut p) = saved else {
        return row;
    };
    row.universal.retain(|c| c.kind == "plan_valid");
    row.warnings
        .retain(|w| !w.starts_with("the plan set material"));
    row.checks.clear();
    // Graph-level repairs on the saved result (everything in it was the plan's).
    let mut g = p.graph.clone();
    match tir_ai::repair::repair_graph(&tir_core::Graph::new(), &mut g, &reg) {
        Ok(rep) => {
            row.repairs = rep.notes;
            p.graph = g;
        }
        Err(e) => row.repairs = vec![format!("repair failed: {e:#}")],
    }
    row.graph = tir_ai::graph_prompt(&p.graph);
    cook_and_check(&mut row, &p, &reg, brief);
    row
}

fn cook_and_check(row: &mut Row, p: &Project, reg: &tir_core::Registry, brief: &Brief) {
    let g = &p.graph;
    let Some(result) = g.result_node() else {
        row.universal.push(fail("cook_ok", "the graph is empty"));
        return;
    };
    let is_colour = |t: &str| {
        reg.schema(t).is_some_and(|s| {
            s.outputs
                .first()
                .is_some_and(|o| o.kind == DataKind::Colour)
        })
    };
    // Sea draws water over the terrain and feeds nothing: a sink like the colour nodes.
    let dangling = bench::dangling_nodes(g, result, |t| is_colour(t) || t == "sea");
    row.universal.push(if dangling.is_empty() {
        ok("no_dangling", "every node feeds the result")
    } else {
        fail(
            "no_dangling",
            format!(
                "{} not connected to the result: {}",
                dangling.len(),
                dangling
                    .iter()
                    .map(|id| format!("{}#{}", g.nodes[id].type_id, id.0))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        )
    });
    let engine = crate::make_engine(true);
    let target = CookTarget::square(RES, p.meta.extent);
    let cancel = CancelToken::new();
    let values = match engine.cook(g, result, &target, &cancel, None) {
        Ok((v, _)) => v,
        Err(e) => {
            row.universal
                .push(fail("cook_ok", format!("cook error: {e}")));
            return;
        }
    };
    let height = match values.first() {
        Some(Value::Height(f)) => f.clone(),
        Some(other) => {
            row.universal.push(fail(
                "cook_ok",
                format!(
                    "the output ({}#{}) is a {:?}, not a height",
                    g.nodes[&result].type_id,
                    result.0,
                    other.kind()
                ),
            ));
            return;
        }
        None => {
            row.universal
                .push(fail("cook_ok", "the output node gave nothing"));
            return;
        }
    };
    let (lo, hi) = height.min_max();
    if (hi - lo).is_nan() || hi - lo < 20.0 {
        row.universal.push(fail(
            "cook_ok",
            format!("cooks, but the relief is only {:.1} m", hi - lo),
        ));
    } else {
        row.universal.push(ok(
            "cook_ok",
            format!("height output, relief {:.0} m", hi - lo),
        ));
    }
    // The colour the project would show: the last Colour node, cooked at the same size.
    let colour = g
        .topo_order()
        .into_iter()
        .rev()
        .find(|id| is_colour(&g.nodes[id].type_id))
        .and_then(|id| engine.cook(g, id, &target, &cancel, None).ok())
        .and_then(|(v, _)| v.first().and_then(|x| x.colour().cloned()));
    let cooked = Cooked {
        height: &height,
        colour: colour.as_deref(),
    };
    row.checks = brief
        .checks
        .iter()
        .map(|c| bench::run_check(c, g, result, &cooked))
        .collect();
    if p.materials.is_some() {
        row.warnings
            .push("the plan set material layers; colour checks do not see them".into());
    }
}

fn median(v: &mut [f32]) -> f32 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(|a, b| a.total_cmp(b));
    let m = v.len() / 2;
    if v.len() % 2 == 1 {
        v[m]
    } else {
        (v[m - 1] + v[m]) / 2.0
    }
}

fn mark(b: bool) -> &'static str {
    if b { "yes" } else { "NO" }
}

/// Pass counts per brief (id, passed, runs) in first-seen order, and the overall pass rate
/// per repeat as mean and standard deviation across the repeats (0 spread with one repeat).
fn pass_rates(rows: &[Row]) -> (Vec<(String, usize, usize)>, f32, f32) {
    let mut per: Vec<(String, usize, usize)> = Vec::new();
    for r in rows {
        match per.iter_mut().find(|p| p.0 == r.id) {
            Some(p) => {
                p.1 += r.passed() as usize;
                p.2 += 1;
            }
            None => per.push((r.id.clone(), r.passed() as usize, 1)),
        }
    }
    let repeats: std::collections::BTreeSet<usize> = rows.iter().map(|r| r.repeat).collect();
    let rates: Vec<f32> = repeats
        .iter()
        .map(|k| {
            let these: Vec<&Row> = rows.iter().filter(|r| r.repeat == *k).collect();
            these.iter().filter(|r| r.passed()).count() as f32 / these.len().max(1) as f32
        })
        .collect();
    if rates.is_empty() {
        return (per, 0.0, 0.0);
    }
    let mean = rates.iter().sum::<f32>() / rates.len() as f32;
    let sd = (rates.iter().map(|x| (x - mean).powi(2)).sum::<f32>() / rates.len() as f32).sqrt();
    (per, mean, sd)
}

struct Run<'a> {
    provider: &'a str,
    model: &'a str,
    effort: Option<&'a str>,
    plan_format: &'a str,
    repeats: usize,
}

/// Runs in order until done or until `ABORT_AFTER_NOT_LOADED` not-loaded runs in a row.
/// `one` returns None to skip a (brief, repeat); `after_row` sees the rows so far (to write
/// the partial results). Returns the rows and whether it aborted.
fn run_rows(
    briefs: &[Brief],
    repeats: usize,
    mut one: impl FnMut(usize, &Brief, usize) -> Option<Row>,
    mut after_row: impl FnMut(&[Row]) -> Result<()>,
) -> Result<(Vec<Row>, bool)> {
    let mut rows: Vec<Row> = Vec::new();
    let mut streak = 0;
    for (i, b) in briefs.iter().enumerate() {
        for k in 0..repeats {
            let Some(row) = one(i, b, k) else { continue };
            streak = if row.not_loaded { streak + 1 } else { 0 };
            rows.push(row);
            after_row(&rows)?;
            if streak >= ABORT_AFTER_NOT_LOADED {
                return Ok((rows, true));
            }
        }
    }
    Ok((rows, false))
}

fn report(run: &Run, rows: &[Row], aborted: bool) -> (serde_json::Value, String) {
    let Run {
        provider,
        model,
        effort,
        plan_format,
        repeats,
    } = *run;
    // Runs that hit a model that was not loaded measured nothing: keep them out of the numbers.
    let not_loaded_runs = rows.iter().filter(|r| r.not_loaded).count();
    let valid_rows: Vec<Row> = rows.iter().filter(|r| !r.not_loaded).cloned().collect();
    let rows = &valid_rows[..];
    let total = rows.len();
    let passed = rows.iter().filter(|r| r.passed()).count();
    let cook_failures = rows.iter().filter(|r| !r.universal_pass("cook_ok")).count();
    let plan_failures = rows
        .iter()
        .filter(|r| !r.universal_pass("plan_valid"))
        .count();
    let dangling = rows
        .iter()
        .filter(|r| {
            r.universal
                .iter()
                .any(|c| c.kind == "no_dangling" && !c.pass)
        })
        .count();
    let repaired = rows.iter().filter(|r| !r.repairs.is_empty()).count();
    let before: Vec<bool> = rows.iter().filter_map(|r| r.passed_before_repair).collect();
    let passed_before = (!before.is_empty()).then(|| before.iter().filter(|b| **b).count());
    let (per, mean, sd) = pass_rates(rows);
    let mut secs: Vec<f32> = rows.iter().map(|r| r.seconds).collect();
    let med = median(&mut secs);
    let tin: u64 = rows.iter().map(|r| r.tokens.0).sum();
    let tout: u64 = rows.iter().map(|r| r.tokens.1).sum();
    let summary = json!({
        "briefs": per.len(), "runs": total, "repeats": repeats, "plan_format": plan_format,
        "passed": passed, "pass_rate_mean": mean, "pass_rate_sd": sd,
        "passed_before_repair": passed_before, "repaired_runs": repaired,
        "cook_failures": cook_failures, "plan_failures": plan_failures, "dangling_graphs": dangling,
        "not_loaded_runs": not_loaded_runs,
        "aborted": aborted.then(|| format!("aborted: model not loaded after run {total}")),
        "median_latency_s": med, "claude_effort": effort, "claude_input_tokens": tin, "claude_output_tokens": tout,
        "per_brief": per.iter().map(|(id, k, n)| json!({"id": id, "passed": k, "runs": n})).collect::<Vec<_>>(),
    });
    let json_rows: Vec<_> = rows
        .iter()
        .map(|r| {
            json!({
                "id": r.id, "repeat": r.repeat, "brief": r.text, "passed": r.passed(),
                "passed_before_repair": r.passed_before_repair, "seconds": r.seconds,
                "claude_tokens": {"input": r.tokens.0, "output": r.tokens.1},
                "actions": r.actions, "warnings": r.warnings, "repairs": r.repairs,
                "error": r.error, "universal": r.universal, "checks": r.checks, "graph": r.graph,
                "replies": r.replies,
            })
        })
        .collect();
    let doc =
        json!({"provider": provider, "model": model, "summary": summary, "briefs": json_rows});

    let mut md = format!(
        "# ai-bench: {provider} / {model}\n\n{passed}/{total} runs pass every check ({} briefs × {repeats}; pass rate {:.0} % ± {:.0} % across repeats; reply format {plan_format}).{} Repairs made in {repaired} runs. Cook failures {cook_failures}, plan failures {plan_failures}, graphs with dangling nodes {dangling}. Median latency {med:.1} s.{}\n\n",
        per.len(),
        mean * 100.0,
        sd * 100.0,
        match passed_before {
            Some(b) => format!(" Without the repairs {b}/{total} would pass."),
            None => String::new(),
        },
        if provider == "claude" {
            format!(
                " Effort {}. Tokens in/out: {tin}/{tout}.",
                effort.unwrap_or("?")
            )
        } else {
            String::new()
        }
    );
    if aborted {
        md.push_str(&format!(
            "**Aborted: model not loaded after run {total}.** {not_loaded_runs} run(s) hit a model that was not loaded; they are left out of every count above.

"
        ));
    }
    if repeats > 1 {
        md.push_str("| brief | passed |\n|---|---|\n");
        for (id, k, n) in &per {
            md.push_str(&format!("| {id} | {k}/{n} |\n"));
        }
        md.push('\n');
    }
    md.push_str("| brief | run | pass | plan | cook | no dangling | repairs | layout/material checks | s |\n|---|---|---|---|---|---|---|---|---|\n");
    for r in rows {
        let checks = if r.checks.is_empty() {
            "-".to_string()
        } else {
            r.checks
                .iter()
                .map(|c| format!("{} {}", c.kind, if c.pass { "ok" } else { "FAIL" }))
                .collect::<Vec<_>>()
                .join(", ")
        };
        md.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | {} | {} | {:.0} |\n",
            r.id,
            r.repeat + 1,
            mark(r.passed()),
            r.universal_mark("plan_valid"),
            r.universal_mark("cook_ok"),
            r.universal_mark("no_dangling"),
            r.repairs.len(),
            checks,
            r.seconds
        ));
    }
    md.push_str("\n## Failures\n");
    for r in rows.iter().filter(|r| !r.passed()) {
        md.push_str(&format!("\n- **{}** (run {})\n", r.id, r.repeat + 1));
        for c in r.universal.iter().chain(&r.checks).filter(|c| !c.pass) {
            md.push_str(&format!("  - {}: {}\n", c.kind, c.detail));
        }
    }
    md.push_str("\n## Repairs\n");
    for r in rows.iter().filter(|r| !r.repairs.is_empty()) {
        md.push_str(&format!("\n- **{}** (run {})\n", r.id, r.repeat + 1));
        for n in &r.repairs {
            md.push_str(&format!("  - {n}\n"));
        }
    }
    (doc, md)
}

pub fn run(base: &AiSettings, o: &Options) -> Result<()> {
    let mut settings = base.clone();
    let (provider, model) = configure(&mut settings, o)?;
    if provider == "local" && model.is_empty() {
        bail!("pass --model for the local provider");
    }
    // A paid run never picks its own model: the saved setting may name the largest one.
    if provider == "claude" && o.model.is_none() && !o.rescore {
        bail!("pass --model for Claude, for example claude-haiku-5-5 or claude-sonnet-5-5");
    }
    if provider == "spark" && !o.rescore {
        // One small request first: a model that is not loaded stops the run with a clear line.
        let client = settings
            .spark_client()
            .context("Spark is not set up (SPARK_BASE_URL / SPARK_API_KEY)")?;
        let c = client.test_connection(&model)?;
        eprintln!("{}", tir_ai::spark::connection_line(&Ok(c)));
    }
    let repeats = o.repeats.max(1);
    let mut briefs = bench::layout_briefs()?;
    if let Some(f) = &o.filter {
        let words: Vec<&str> = f
            .split(',')
            .map(str::trim)
            .filter(|w| !w.is_empty())
            .collect();
        briefs.retain(|b| words.iter().any(|w| b.id.contains(w)));
    }
    if briefs.is_empty() {
        bail!("no brief matches the filter");
    }
    let effort = (provider == "claude").then_some(settings.claude_effort.as_str());
    let think = provider == "spark"
        && tir_ai::spark::is_large(&model)
        && settings.spark_client().is_some_and(|c| c.cfg.reasoning);
    // Low effort keeps the plain name; other efforts get a suffix so runs do not overwrite,
    // and so does a reply format chosen on the command line.
    let mut suffix = match effort {
        Some(e) if e != "low" => format!("-{e}"),
        _ if think => "-think".to_string(),
        _ => String::new(),
    };
    if o.plan_format.is_some() && settings.plan_format != PlanFormat::Auto {
        suffix.push('-');
        suffix.push_str(settings.plan_format.label());
    }
    let name = format!("ai-bench-{}-{}{suffix}", slug(&provider), slug(&model));
    std::fs::create_dir_all(&o.out).with_context(|| format!("creating {}", o.out.display()))?;
    let prior: Option<serde_json::Value> = if o.rescore {
        let f = o.out.join(format!("{name}.json"));
        Some(serde_json::from_str(
            &std::fs::read_to_string(&f).with_context(|| format!("reading {}", f.display()))?,
        )?)
    } else {
        None
    };
    let format_label = settings.plan_format.label().to_string();
    let run = Run {
        provider: &provider,
        model: &model,
        effort,
        plan_format: &format_label,
        repeats,
    };
    let (rows, aborted) = run_rows(
        &briefs,
        repeats,
        |i, b, k| {
            eprintln!(
                "[{}/{}] {}{} ({provider}/{model})…",
                i + 1,
                briefs.len(),
                b.id,
                if repeats > 1 {
                    format!(" run {}/{repeats}", k + 1)
                } else {
                    String::new()
                }
            );
            let mut dir = o.out.join(&name).join(&b.id);
            if repeats > 1 {
                dir = dir.join(format!("r{}", k + 1));
            }
            let row = if let Some(prior) = &prior {
                let saved = prior["briefs"].as_array().and_then(|a| {
                    a.iter().find(|r| {
                        r["id"] == b.id.as_str() && r["repeat"].as_u64().unwrap_or(0) == k as u64
                    })
                });
                let Some(saved) = saved else {
                    eprintln!("  no saved result; skipped");
                    return None;
                };
                rescore_brief(saved, b, k, &dir)
            } else {
                run_brief(&settings, b, k, &dir)
            };
            eprintln!(
                "  {} in {:.0} s",
                if row.not_loaded {
                    "model not loaded"
                } else if row.passed() {
                    "pass"
                } else {
                    "fail"
                },
                row.seconds
            );
            Some(row)
        },
        |rows| {
            let (doc, md) = report(&run, rows, false);
            std::fs::write(
                o.out.join(format!("{name}.json")),
                serde_json::to_string_pretty(&doc)?,
            )?;
            std::fs::write(o.out.join(format!("{name}.md")), &md)?;
            Ok(())
        },
    )?;
    let (doc, md) = report(&run, &rows, aborted);
    std::fs::write(
        o.out.join(format!("{name}.json")),
        serde_json::to_string_pretty(&doc)?,
    )?;
    std::fs::write(o.out.join(format!("{name}.md")), &md)?;
    print!("{md}");
    if aborted {
        // A failed exit, so a script that chains runs does not take half a run for a whole one.
        bail!("aborted: the model is not loaded; results so far are saved");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, repeat: usize, pass: bool) -> Row {
        let brief = Brief {
            id: id.into(),
            text: String::new(),
            checks: vec![],
        };
        let mut r = empty_row(&brief, repeat);
        r.universal.push(if pass {
            ok("plan_valid", "")
        } else {
            fail("plan_valid", "")
        });
        r
    }

    #[test]
    fn pass_rates_count_per_brief_and_spread_across_repeats() {
        // Repeat 0: 2/2 pass, repeat 1: 0/2, repeat 2: 1/2.
        let rows = vec![
            row("a", 0, true),
            row("b", 0, true),
            row("a", 1, false),
            row("b", 1, false),
            row("a", 2, true),
            row("b", 2, false),
        ];
        let (per, mean, sd) = pass_rates(&rows);
        assert_eq!(per, vec![("a".to_string(), 2, 3), ("b".to_string(), 1, 3)]);
        assert!((mean - 0.5).abs() < 1e-6);
        assert!((sd - (1.0f32 / 6.0).sqrt()).abs() < 1e-5, "{sd}");
        let (_, m1, s1) = pass_rates(&rows[..2]);
        assert_eq!((m1, s1), (1.0, 0.0));
    }

    #[test]
    fn the_report_carries_repeats_repairs_and_the_before_repair_count() {
        let mut a = row("a", 0, true);
        a.repairs = vec!["removed 1 node that fed nothing: plane#3".into()];
        a.passed_before_repair = Some(false);
        let mut b = row("a", 1, false);
        b.passed_before_repair = Some(false);
        let run = Run {
            provider: "spark",
            model: "chat",
            effort: None,
            plan_format: "graph",
            repeats: 2,
        };
        let (doc, md) = report(&run, &[a, b], false);
        assert_eq!(doc["summary"]["passed_before_repair"], 0);
        assert_eq!(doc["summary"]["repaired_runs"], 1);
        assert_eq!(doc["summary"]["per_brief"][0]["passed"], 1);
        assert_eq!(doc["briefs"][1]["repeat"], 1);
        assert!(md.contains("| a | 1/2 |"), "{md}");
        assert!(md.contains("Without the repairs 0/2 would pass"), "{md}");
        assert!(md.contains("plane#3"), "{md}");
    }

    #[test]
    fn three_not_loaded_runs_in_a_row_abort_and_stay_out_of_the_numbers() {
        let briefs: Vec<Brief> = ["a", "b", "c", "d"]
            .iter()
            .map(|id| Brief {
                id: (*id).into(),
                text: String::new(),
                checks: vec![],
            })
            .collect();
        let mut calls = 0;
        let (rows, aborted) = run_rows(
            &briefs,
            2,
            |_, b, k| {
                calls += 1;
                let mut r = row(&b.id, k, true);
                // The stub model answers twice, then is unloaded.
                if calls > 2 {
                    r.universal.clear();
                    r.universal.push(fail("plan_valid", "not loaded"));
                    r.not_loaded = true;
                }
                Some(r)
            },
            |_| Ok(()),
        )
        .unwrap();
        assert!(aborted);
        assert_eq!(calls, 5, "stops after the third not-loaded run");
        assert_eq!(rows.len(), 5);
        let run = Run {
            provider: "spark",
            model: "large-x",
            effort: None,
            plan_format: "graph",
            repeats: 2,
        };
        let (doc, md) = report(&run, &rows, true);
        assert_eq!(doc["summary"]["runs"], 2);
        assert_eq!(doc["summary"]["passed"], 2);
        assert_eq!(doc["summary"]["plan_failures"], 0);
        assert_eq!(doc["summary"]["not_loaded_runs"], 3);
        assert_eq!(
            doc["summary"]["aborted"],
            "aborted: model not loaded after run 2"
        );
        assert!(md.contains("Aborted: model not loaded after run 2"), "{md}");
    }

    #[test]
    fn a_single_not_loaded_run_does_not_abort() {
        let briefs = vec![Brief {
            id: "a".into(),
            text: String::new(),
            checks: vec![],
        }];
        let (rows, aborted) = run_rows(
            &briefs,
            5,
            |_, b, k| {
                let mut r = row(&b.id, k, true);
                r.not_loaded = k == 1;
                Some(r)
            },
            |_| Ok(()),
        )
        .unwrap();
        assert!(!aborted);
        assert_eq!(rows.len(), 5);
    }
}

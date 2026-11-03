//! `tir ai-bench`: run the fixed layout/material briefs (crates/tir-ai/bench/layout-briefs.toml)
//! through the assistant from an empty project, cook what it built, and run the machine checks
//! from `tir_ai::bench` on the result. One run per brief, no repeats. Writes
//! `<out>/ai-bench-<provider>-<model>.json` and `.md`, and each result project under
//! `<out>/ai-bench-<provider>-<model>/<brief id>/` so it can be rendered with `tir snapshot`.

use anyhow::{Context, Result, bail};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::time::Instant;
use tir_ai::bench::{self, Brief, CheckResult, Cooked};
use tir_ai::{AiSettings, ChatMessage, ProviderKind};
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
    /// model (no network, no spend). Latency, tokens and plan validity come from the saved JSON.
    pub rescore: bool,
}

struct Row {
    id: String,
    text: String,
    seconds: f32,
    tokens: (u64, u64),
    actions: usize,
    warnings: Vec<String>,
    error: Option<String>,
    universal: Vec<CheckResult>,
    checks: Vec<CheckResult>,
    graph: String,
}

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
    Ok(match settings.provider {
        ProviderKind::Local => ("local".into(), settings.ollama_model.clone()),
        ProviderKind::Claude => ("claude".into(), settings.claude_model.clone()),
        ProviderKind::Spark => (
            "spark".into(),
            settings.spark_model(tir_ai::SparkRole::Plan),
        ),
    })
}

fn run_brief(settings: &AiSettings, brief: &Brief, project_dir: &Path) -> Row {
    let mut row = Row {
        id: brief.id.clone(),
        text: brief.text.clone(),
        seconds: 0.0,
        tokens: (0, 0),
        actions: 0,
        warnings: vec![],
        error: None,
        universal: vec![],
        checks: vec![],
        graph: String::new(),
    };
    let mut p = Project::new(&brief.id);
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
            let msg = format!("{e:#}").chars().take(300).collect::<String>();
            row.universal.push(fail("plan_valid", msg.clone()));
            row.error = Some(msg);
            return row;
        }
    };
    row.actions = out.plan.actions.len();
    row.warnings = out.plan.warnings.clone();
    if let Err(e) = crate::apply_assistant_plan(&mut p, out.plan.actions) {
        let msg = format!("the plan did not apply: {e:#}");
        row.universal.push(fail("plan_valid", msg.clone()));
        row.error = Some(msg);
        return row;
    }
    row.universal.push(ok(
        "plan_valid",
        format!("{} actions, {} warnings", row.actions, row.warnings.len()),
    ));
    row.graph = tir_ai::graph_prompt(&p.graph);
    let _ = std::fs::remove_dir_all(project_dir);
    let _ = p.save(project_dir);
    cook_and_check(&mut row, &p, &reg, brief);
    row
}

/// A row for `brief` rebuilt from a previous run's JSON row and its saved project.
fn rescore_brief(prior: &serde_json::Value, brief: &Brief, project_dir: &Path) -> Row {
    let get = |k: &str| prior[k].clone();
    let results =
        |k: &str| -> Vec<CheckResult> { serde_json::from_value(get(k)).unwrap_or_default() };
    let mut row = Row {
        id: brief.id.clone(),
        text: brief.text.clone(),
        seconds: prior["seconds"].as_f64().unwrap_or(0.0) as f32,
        tokens: (
            prior["claude_tokens"]["input"].as_u64().unwrap_or(0),
            prior["claude_tokens"]["output"].as_u64().unwrap_or(0),
        ),
        actions: prior["actions"].as_u64().unwrap_or(0) as usize,
        warnings: serde_json::from_value(get("warnings")).unwrap_or_default(),
        error: prior["error"].as_str().map(str::to_string),
        universal: results("universal"),
        checks: results("checks"),
        graph: prior["graph"].as_str().unwrap_or("").to_string(),
    };
    let plan_ok = row
        .universal
        .iter()
        .any(|c| c.kind == "plan_valid" && c.pass);
    if !plan_ok {
        return row;
    }
    let Ok(p) = Project::load(project_dir) else {
        return row;
    };
    row.universal.retain(|c| c.kind == "plan_valid");
    row.warnings
        .retain(|w| !w.starts_with("the plan set material"));
    row.checks.clear();
    cook_and_check(&mut row, &p, &tir_nodes::shared_registry(), brief);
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

fn report(
    provider: &str,
    model: &str,
    effort: Option<&str>,
    rows: &[Row],
) -> (serde_json::Value, String) {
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
    let mut secs: Vec<f32> = rows.iter().map(|r| r.seconds).collect();
    let med = median(&mut secs);
    let tin: u64 = rows.iter().map(|r| r.tokens.0).sum();
    let tout: u64 = rows.iter().map(|r| r.tokens.1).sum();
    let summary = json!({
        "briefs": total, "passed": passed, "cook_failures": cook_failures,
        "plan_failures": plan_failures, "dangling_graphs": dangling,
        "median_latency_s": med, "claude_effort": effort, "claude_input_tokens": tin, "claude_output_tokens": tout,
    });
    let json_rows: Vec<_> = rows
        .iter()
        .map(|r| {
            json!({
                "id": r.id, "brief": r.text, "passed": r.passed(), "seconds": r.seconds,
                "claude_tokens": {"input": r.tokens.0, "output": r.tokens.1},
                "actions": r.actions, "warnings": r.warnings, "error": r.error,
                "universal": r.universal, "checks": r.checks, "graph": r.graph,
            })
        })
        .collect();
    let doc =
        json!({"provider": provider, "model": model, "summary": summary, "briefs": json_rows});

    let mut md = format!(
        "# ai-bench: {provider} / {model}\n\n{passed}/{total} briefs pass every check. Cook failures {cook_failures}, plan failures {plan_failures}, graphs with dangling nodes {dangling}. Median latency {med:.1} s.{}\n\n",
        if provider == "claude" {
            format!(
                " Effort {}. Tokens in/out: {tin}/{tout}.",
                effort.unwrap_or("?")
            )
        } else {
            String::new()
        }
    );
    md.push_str("| brief | pass | plan | cook | no dangling | layout/material checks | s |\n|---|---|---|---|---|---|---|\n");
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
            "| {} | {} | {} | {} | {} | {} | {:.0} |\n",
            r.id,
            mark(r.passed()),
            r.universal_mark("plan_valid"),
            r.universal_mark("cook_ok"),
            r.universal_mark("no_dangling"),
            checks,
            r.seconds
        ));
    }
    md.push_str("\n## Failures\n");
    for r in rows.iter().filter(|r| !r.passed()) {
        md.push_str(&format!("\n- **{}**\n", r.id));
        for c in r.universal.iter().chain(&r.checks).filter(|c| !c.pass) {
            md.push_str(&format!("  - {}: {}\n", c.kind, c.detail));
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
    if provider == "spark" && !o.rescore {
        // One small request first: a model that is not loaded stops the run with a clear line.
        let client = settings
            .spark_client()
            .context("Spark is not set up (SPARK_BASE_URL / SPARK_API_KEY)")?;
        let c = client.test_connection(&model)?;
        eprintln!("{}", tir_ai::spark::connection_line(&Ok(c)));
    }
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
    // Low effort keeps the plain name; other efforts get a suffix so runs do not overwrite.
    let think = provider == "spark"
        && tir_ai::spark::is_large(&model)
        && settings.spark_client().is_some_and(|c| c.cfg.reasoning);
    let suffix = match effort {
        Some(e) if e != "low" => format!("-{e}"),
        _ if think => "-think".to_string(),
        _ => String::new(),
    };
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
    let mut rows: Vec<Row> = Vec::new();
    for (i, b) in briefs.iter().enumerate() {
        eprintln!(
            "[{}/{}] {} ({provider}/{model})…",
            i + 1,
            briefs.len(),
            b.id
        );
        let dir = o.out.join(&name).join(&b.id);
        if let Some(prior) = &prior {
            let row = prior["briefs"]
                .as_array()
                .and_then(|a| a.iter().find(|r| r["id"] == b.id.as_str()))
                .with_context(|| format!("no saved result for {}", b.id))?;
            rows.push(rescore_brief(row, b, &dir));
        } else {
            rows.push(run_brief(&settings, b, &dir));
        }
        let last = rows.last().unwrap();
        eprintln!(
            "  {} in {:.0} s",
            if last.passed() { "pass" } else { "fail" },
            last.seconds
        );
        let (doc, md) = report(&provider, &model, effort, &rows);
        std::fs::write(
            o.out.join(format!("{name}.json")),
            serde_json::to_string_pretty(&doc)?,
        )?;
        std::fs::write(o.out.join(format!("{name}.md")), &md)?;
    }
    let (_, md) = report(&provider, &model, effort, &rows);
    print!("{md}");
    Ok(())
}

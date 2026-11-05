//! `tir ai-test`, `ai-probe`, `ai-index` and `ai-eval`: the Spark connection check, a model
//! probe, the retrieval index and the retrieval eval. Spark's address and key come from
//! `SPARK_*` (environment or `.env`); nothing here prints or stores the key.

use anyhow::{Context, Result, bail};
use std::path::Path;
use std::time::Instant;
use tir_ai::spark::{self, ChatRequest, SparkClient};
use tir_ai::{AiSettings, ChatMessage, ProviderKind, retrieve};
use tir_core::{CancelToken, CookTarget};
use tir_project::Project;

fn client(settings: &AiSettings) -> Result<SparkClient> {
    settings.spark_client().with_context(|| {
        format!(
            "Spark is not set up on this computer. {}",
            spark::env_hint()
        )
    })
}

/// Say "hello" to `chat` and print the result line. Fails (exit 1) when Spark does not answer.
pub fn test(settings: &AiSettings) -> Result<()> {
    let c = client(settings)?;
    let r = c.test_connection("chat");
    println!("{}", spark::connection_line(&r));
    match r {
        Ok(_) => Ok(()),
        Err(_) => bail!("connection test failed"),
    }
}

/// Bring the retrieval index up to date and say what it holds.
pub fn index(settings: &AiSettings) -> Result<()> {
    let c = client(settings)?;
    let embedder = spark::SparkEmbedder {
        client: c,
        model: settings.spark_model(tir_ai::SparkRole::Embed),
    };
    let t = Instant::now();
    let r = retrieve::build_index(
        &tir_ai::examples(),
        &embedder,
        retrieve::default_cache_dir().as_deref(),
    )?;
    println!(
        "index for {}: {} briefs ({} embedded now, {} stale dropped), {} numbers each, library hash {}, {:.1}s",
        r.model,
        r.briefs,
        r.embedded,
        r.dropped,
        r.dimension,
        r.library_hash,
        t.elapsed().as_secs_f32()
    );
    if let Some(f) = r.file {
        println!("index file: {}", f.display());
    }
    Ok(())
}

/// hit@3 of word overlap, embeddings and embeddings + rerank on the fixed eval set.
pub fn eval(settings: &AiSettings, out_dir: &Path) -> Result<()> {
    let c = client(settings)?;
    let embedder = spark::SparkEmbedder {
        client: c.clone(),
        model: settings.spark_model(tir_ai::SparkRole::Embed),
    };
    let reranker = spark::SparkReranker {
        client: c,
        model: settings.spark_model(tir_ai::SparkRole::Rerank),
    };
    let examples = tir_ai::examples();
    let cases = retrieve::eval_cases();
    let cache = retrieve::default_cache_dir();
    // One ranking per query and method, scored at 1 and at 3.
    type Ranks = std::collections::BTreeMap<String, Vec<usize>>;
    let mut by_words = Ranks::new();
    let mut by_embed = Ranks::new();
    let mut by_rerank = Ranks::new();
    for c in &cases {
        by_words.insert(
            c.query.clone(),
            retrieve::rank_by_words(&examples, &c.query, 3),
        );
        by_embed.insert(
            c.query.clone(),
            retrieve::ranked(&examples, &c.query, &embedder, cache.as_deref())?
                .into_iter()
                .map(|(_, i)| i)
                .collect(),
        );
        by_rerank.insert(
            c.query.clone(),
            retrieve::ranked_reranked(&examples, &c.query, &embedder, &reranker, cache.as_deref())?,
        );
    }
    let score = |r: &Ranks, n: usize| retrieve::hit_at(&cases, &examples, n, |q| Ok(r[q].clone()));
    let methods = [
        ("word overlap", &by_words),
        ("embed", &by_embed),
        ("embed + rerank", &by_rerank),
    ];
    let mut md = String::from("| method | hit@1 | hit@3 |\n|---|---|---|\n");
    let mut json = serde_json::Map::new();
    json.insert("embed_model".into(), embedder.model.clone().into());
    json.insert("rerank_model".into(), reranker.model.clone().into());
    let mut misses = String::new();
    let mut skipped = 0;
    for (name, r) in methods {
        let (one, three) = (score(r, 1)?, score(r, 3)?);
        md.push_str(&format!(
            "| {name} | {}/{} ({:.0}%) | {}/{} ({:.0}%) |\n",
            one.hits,
            one.scored,
            one.rate() * 100.0,
            three.hits,
            three.scored,
            three.rate() * 100.0
        ));
        skipped = three.skipped;
        for (q, top) in &three.misses {
            misses.push_str(&format!("- {name} missed \"{q}\": {}\n", top.join(", ")));
        }
        json.insert(
            name.replace([' ', '+'], "_"),
            serde_json::json!({
                "hit_at_1": one.hits, "hit_at_3": three.hits, "scored": three.scored,
                "misses_at_3": three.misses.iter().map(|(q, t)| serde_json::json!({"query": q, "top": t})).collect::<Vec<_>>()
            }),
        );
    }
    md.push_str(&format!(
        "\n{skipped} of {} cases skipped (their Scene is not in the library).\n{misses}",
        cases.len()
    ));
    print!("{md}");
    std::fs::create_dir_all(out_dir)?;
    std::fs::write(out_dir.join("spark-retrieval-eval.md"), &md)?;
    std::fs::write(
        out_dir.join("spark-retrieval-eval.json"),
        serde_json::to_string_pretty(&serde_json::Value::Object(json))?,
    )?;
    Ok(())
}

pub const PROBE_MODELS: &[&str] = &[
    "chat",
    "chat-think",
    "agent",
    "code",
    "chat-balanced",
    "chat-open",
    "code-lightning",
];

pub const PROBE_BRIEF: &str = "a small volcanic island with one crater lake";

#[derive(Clone, Debug, Default)]
pub struct ProbeRow {
    pub model: String,
    pub hello_seconds: Option<f32>,
    pub hello_error: Option<String>,
    pub plan_seconds: Option<f32>,
    pub plan_valid: bool,
    pub plan_actions: usize,
    pub cooks: Option<bool>,
    pub plan_error: Option<String>,
    /// "yes", "no (reason)" or "not sent".
    pub image: String,
}

impl ProbeRow {
    fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "model": self.model, "hello_seconds": self.hello_seconds, "hello_error": self.hello_error,
            "plan_seconds": self.plan_seconds, "plan_valid": self.plan_valid,
            "plan_actions": self.plan_actions, "cooks": self.cooks, "plan_error": self.plan_error,
            "image": self.image,
        })
    }
}

fn probe_plan(settings: &AiSettings, model: &str) -> ProbeRow {
    let mut row = ProbeRow {
        model: model.into(),
        ..Default::default()
    };
    let mut s = settings.clone();
    s.provider = ProviderKind::Spark;
    s.spark_plan_model = model.into();
    s.look = false;
    let p = Project::new("probe");
    let reg = tir_nodes::shared_registry();
    let job = tir_ai::Job {
        registry: &reg,
        graph: &p.graph,
        extent_m: p.meta.extent.size_m[0],
        height_range: None,
        teaching: false,
    };
    let history = vec![ChatMessage::user(PROBE_BRIEF)];
    let t = Instant::now();
    match tir_ai::ask(&s, &job, &history, None) {
        Ok(out) => {
            row.plan_seconds = Some(t.elapsed().as_secs_f32());
            row.plan_valid = true;
            row.plan_actions = out.plan.actions.len();
            let mut q = p.clone();
            let applied = crate::apply_assistant_plan(&mut q, out.plan.actions);
            row.cooks = Some(match (applied, q.graph.output) {
                (Ok(()), Some(o)) => make_cpu_cook(&q.graph, o, &p),
                _ => false,
            });
        }
        Err(e) => {
            row.plan_seconds = Some(t.elapsed().as_secs_f32());
            row.plan_error = Some(format!("{e:#}").chars().take(300).collect());
        }
    }
    row
}

fn make_cpu_cook(g: &tir_core::Graph, out: tir_core::NodeId, p: &Project) -> bool {
    let engine = crate::make_engine(true);
    engine
        .cook(
            g,
            out,
            &CookTarget::square(129, p.meta.extent),
            &CancelToken::new(),
            None,
        )
        .is_ok()
}

fn probe_hello(c: &SparkClient, model: &str, row: &mut ProbeRow) {
    let msgs = [ChatMessage::user("hello")];
    // Reasoning counts toward the cap on some models, so leave room.
    match c.chat(&ChatRequest {
        model,
        system: "",
        messages: &msgs,
        max_tokens: Some(2000),
        temperature: None,
        timeout: None,
    }) {
        Ok(r) => row.hello_seconds = Some(r.seconds),
        Err(e) => row.hello_error = Some(e.to_string().chars().take(200).collect()),
    }
}

fn probe_image(c: &SparkClient, model: &str) -> String {
    if !spark::accepts_images(model) {
        return "not sent (no pictures on this model)".into();
    }
    let msgs =
        [ChatMessage::user("Describe this picture in a few words.").with_png(&spark::tiny_png())];
    match c.chat(&ChatRequest {
        model,
        system: "",
        messages: &msgs,
        max_tokens: Some(2000),
        temperature: None,
        timeout: None,
    }) {
        Ok(_) => "yes".into(),
        Err(e) => format!(
            "no ({})",
            e.to_string().chars().take(120).collect::<String>()
        ),
    }
}

/// Probe every model: latency for "hello", the fixed brief through the assistant's plan path
/// on an empty project (valid? cooks?) and a picture where the model takes one. Results go to
/// `<out_dir>/spark-probe.json` and `.md`.
pub fn probe(settings: &AiSettings, out_dir: &Path) -> Result<()> {
    let c = client(settings)?;
    let mut rows: Vec<ProbeRow> = PROBE_MODELS
        .iter()
        .map(|m| ProbeRow {
            model: (*m).into(),
            ..Default::default()
        })
        .collect();
    // Hello and picture one at a time so the latencies are clean.
    for r in rows.iter_mut() {
        eprintln!("hello {}…", r.model);
        let m = r.model.clone();
        probe_hello(&c, &m, r);
        r.image = probe_image(&c, &m);
    }
    // The plans run side by side (different servers; the client holds each to its capacity).
    eprintln!("planning \"{PROBE_BRIEF}\" on every model…");
    let planned: Vec<ProbeRow> = std::thread::scope(|sc| {
        let handles: Vec<_> = PROBE_MODELS
            .iter()
            .map(|m| sc.spawn(|| probe_plan(settings, m)))
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap_or_default())
            .collect()
    });
    for (r, p) in rows.iter_mut().zip(planned) {
        r.plan_seconds = p.plan_seconds;
        r.plan_valid = p.plan_valid;
        r.plan_actions = p.plan_actions;
        r.cooks = p.cooks;
        r.plan_error = p.plan_error;
    }
    write_probe(&rows, out_dir)
}

fn write_probe(rows: &[ProbeRow], out_dir: &Path) -> Result<()> {
    std::fs::create_dir_all(out_dir)?;
    let f = |x: Option<f32>| x.map(|v| format!("{v:.1}")).unwrap_or_else(|| "-".into());
    let mut md = format!(
        "Brief: \"{PROBE_BRIEF}\" on an empty project.\n\n| model | hello (s) | plan (s) | plan valid | actions | cooks | image |\n|---|---|---|---|---|---|---|\n"
    );
    for r in rows {
        md.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | {} |\n",
            r.model,
            r.hello_error
                .as_ref()
                .map(|_| "failed".into())
                .unwrap_or_else(|| f(r.hello_seconds)),
            f(r.plan_seconds),
            if r.plan_valid { "yes" } else { "no" },
            r.plan_actions,
            match r.cooks {
                Some(true) => "yes",
                Some(false) => "no",
                None => "-",
            },
            r.image
        ));
    }
    for r in rows {
        if let Some(e) = &r.hello_error {
            md.push_str(&format!("\n- {} hello: {e}", r.model));
        }
        if let Some(e) = &r.plan_error {
            md.push_str(&format!("\n- {} plan: {e}", r.model));
        }
    }
    md.push('\n');
    print!("{md}");
    std::fs::write(out_dir.join("spark-probe.md"), &md)?;
    std::fs::write(
        out_dir.join("spark-probe.json"),
        serde_json::to_string_pretty(
            &serde_json::json!({"brief": PROBE_BRIEF, "models": rows.iter().map(ProbeRow::json).collect::<Vec<_>>()}),
        )?,
    )?;
    Ok(())
}

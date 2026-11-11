//! One request end to end: planning rounds with one correction, model choice, and `ask`.

use crate::{
    AiSettings, ChatMessage, Claude, Ollama, OllamaModel, Plan, PlanFailed, PlanFormat, Provider,
    ProviderKind, Reply, SparkRole, apply_checked, examples, examples_prompt_for,
    graph_reply_schema, look, ollama_model_list, parse_reply, plan, provider, repair, reply_edits,
    reply_schema, retrieve, sanity, spark, spark_provider,
};
use anyhow::{Result, anyhow};
use tir_core::{Graph, Registry};

/// A reply that did not plan: the parsed reply (if it parsed) and why.
type Failed = (Option<Box<Reply>>, anyhow::Error);

/// Parse, turn into edits, plan (with repairs) and check one reply. `strict` (the first
/// round) also refuses a sea level outside the terrain and a flat result; after the
/// correction round those are only notes.
fn attempt(
    text: &str,
    job: &Job,
    graph: &Graph,
    before_relief: Option<f32>,
    strict: bool,
) -> std::result::Result<(Reply, Plan), Failed> {
    let r = parse_reply(text).map_err(|e| (None, e))?;
    let edits = reply_edits(&r, graph, job.registry).map_err(|e| (Some(Box::new(r.clone())), e))?;
    let mut pl = plan(&edits, graph, job.registry).map_err(|e| (Some(Box::new(r.clone())), e))?;
    if strict {
        sanity(&pl, job.height_range).map_err(|e| (Some(Box::new(r.clone())), e))?;
    }
    let (_, g) = apply_checked(graph, job.registry, &pl.actions)
        .map_err(|e| (Some(Box::new(r.clone())), e))?;
    if !pl.actions.is_empty()
        && let Some(msg) = repair::flat_error(&g, job.extent_m, before_relief)
    {
        if strict {
            return Err((Some(Box::new(r)), anyhow!(msg)));
        }
        pl.warnings.push(msg);
    }
    let reply = Reply {
        say: r.say,
        edits,
        ..Default::default()
    };
    Ok((reply, pl))
}

/// One planning round against `graph`: ask, parse, plan and repair, and on a plan that
/// repair could not make valid one automatic correction round with the precise error shown to
/// the model. The reply comes back as the edits that were planned (a whole-graph reply is
/// turned into edits). A plan that fails after the correction is a [`PlanFailed`].
pub fn plan_round(
    p: &dyn Provider,
    system: &str,
    job: &Job,
    graph: &Graph,
    history: &[ChatMessage],
    format: PlanFormat,
) -> Result<(Reply, Plan)> {
    let schema = if format == PlanFormat::Graph {
        graph_reply_schema()
    } else {
        reply_schema()
    };
    // A result that was already flat is the user's; an empty graph was not flat.
    let before_relief = if graph.nodes.is_empty() {
        None
    } else {
        repair::relief(graph, job.extent_m).ok()
    };
    let mut replies = Vec::new();
    let text = p.chat(system, history, &schema)?;
    replies.push(text.clone());
    let (reply, err) = match attempt(&text, job, graph, before_relief, true) {
        Ok((r, mut pl)) => {
            pl.replies = replies;
            return Ok((r, pl));
        }
        Err(x) => x,
    };
    let mut again = history.to_vec();
    again.push(ChatMessage::assistant(
        reply
            .as_ref()
            .and_then(|r| serde_json::to_string(r).ok())
            .unwrap_or(text),
    ));
    let how = if format == PlanFormat::Graph {
        "Reply again with the whole corrected graph as JSON ({\"say\", \"nodes\", \"wires\", \"output\"}), using only node types, parameter names and port names from the library."
    } else {
        "Reply again with a corrected JSON plan that uses only node types and parameter names from the library."
    };
    again.push(ChatMessage::user(format!(
        "That plan has a problem: {err:#}. {how}"
    )));
    let text = p.chat(system, &again, &schema)?;
    replies.push(text.clone());
    match attempt(&text, job, graph, before_relief, false) {
        Ok((r, mut pl)) => {
            pl.replies = replies;
            Ok((r, pl))
        }
        Err((_, e)) => Err(anyhow::Error::new(PlanFailed {
            message: format!("{e:#}"),
            replies,
        })),
    }
}

/// Plan one saved model reply again, offline (no model, no correction round): what the
/// current parser, planner and repairs make of it. For benchmarks.
pub fn replan(text: &str, job: &Job) -> Result<(Reply, Plan)> {
    let before = if job.graph.nodes.is_empty() {
        None
    } else {
        repair::relief(job.graph, job.extent_m).ok()
    };
    attempt(text, job, job.graph, before, false).map_err(|(_, e)| e)
}

/// The provider that plans, the provider that looks (if any), and whether the planner can
/// take pictures itself, chosen from the settings and what the local server offers.
pub struct Models {
    pub planner: Box<dyn Provider + Send>,
    pub eye: Option<Box<dyn Provider + Send>>,
    pub planner_sees: bool,
    pub embedder: Option<Box<dyn retrieve::Embedder>>,
    pub reranker: Option<Box<dyn retrieve::Reranker>>,
    /// Why looking is off, in plain words.
    pub notes: Vec<String>,
}

/// The vision model to suggest when none is installed.
pub const VISION_PULL: &str = "ollama pull qwen2.5vl:7b";

pub fn choose_models(settings: &AiSettings) -> Models {
    let mut notes = Vec::new();
    // Embeddings always come from the local server (localhost only), whichever provider plans.
    let local = ollama_model_list(&settings.ollama_url);
    let list: &[OllamaModel] = local.as_ref().map(|l| l.as_slice()).unwrap_or(&[]);
    let embedder = if !settings.embed_model.is_empty() {
        list.iter().find(|m| m.name == settings.embed_model)
    } else {
        list.iter().find(|m| m.can("embedding"))
    }
    .map(|m| {
        Box::new(retrieve::OllamaEmbedder {
            url: settings.ollama_url.clone(),
            model: m.name.clone(),
        }) as Box<dyn retrieve::Embedder>
    });
    let (embedder, reranker) = match (&settings.provider, settings.spark_client()) {
        // On Spark the retrieval models are Spark's too (no mixing with a local Ollama).
        (ProviderKind::Spark, Some(client)) => (
            Some(Box::new(spark::SparkEmbedder {
                client: client.clone(),
                model: settings.spark_model(SparkRole::Embed),
            }) as Box<dyn retrieve::Embedder>),
            Some(Box::new(spark::SparkReranker {
                client,
                model: settings.spark_model(SparkRole::Rerank),
            }) as Box<dyn retrieve::Reranker>),
        ),
        (ProviderKind::Spark, None) => (None, None),
        _ => (embedder, None),
    };
    // While a large model is loaded the retrieval models are down: word overlap, said aloud.
    let (embedder, reranker) = if settings.provider == ProviderKind::Spark
        && spark::is_large(&settings.spark_model(SparkRole::Plan))
    {
        notes.push(
            "Spark retrieval (embed/rerank) is unavailable while a large model is loaded, so examples are picked by word overlap."
                .into(),
        );
        (None, None)
    } else {
        (embedder, reranker)
    };
    let planner = provider(settings);
    let (eye, planner_sees): (Option<Box<dyn Provider + Send>>, bool) = match settings.provider {
        ProviderKind::Claude if settings.look => (
            Some(Box::new(Claude {
                api_key: settings.claude_api_key.clone(),
                model: settings.claude_model.clone(),
                effort: settings.claude_effort.clone(),
            })),
            true,
        ),
        ProviderKind::Claude => (None, false),
        ProviderKind::Spark => {
            let plan_model = settings.spark_model(SparkRole::Plan);
            let look_model = settings.spark_model(SparkRole::Look);
            if settings.look && spark::is_large(&plan_model) {
                // The server holds one large model at a time: a second model for looking
                // would unload it or fail, so the look step is left out and said aloud.
                notes.push(format!(
                    "Spark is running the large model `{plan_model}`, which leaves no room for a second model, so the assistant will not look at the result."
                ));
                (None, false)
            } else if settings.look && !spark::accepts_images(&look_model) {
                notes.push(format!(
                    "Spark model `{look_model}` cannot look at pictures, so the assistant will not look at the result. Use chat, chat-think or agent for looking."
                ));
                (None, false)
            } else if settings.look {
                (
                    Some(Box::new(spark_provider(settings, SparkRole::Look))),
                    spark::accepts_images(&plan_model),
                )
            } else {
                (None, false)
            }
        }
        ProviderKind::Local => {
            let planner_sees = list
                .iter()
                .any(|m| m.name == settings.ollama_model && m.can("vision"));
            let eye_name = if !settings.vision_model.is_empty() {
                list.iter()
                    .find(|m| m.name == settings.vision_model)
                    .map(|m| m.name.clone())
            } else if planner_sees {
                Some(settings.ollama_model.clone())
            } else {
                list.iter()
                    .find(|m| m.can("vision"))
                    .map(|m| m.name.clone())
            };
            match (settings.look, eye_name) {
                (false, _) => (None, false),
                (true, Some(name)) => (
                    Some(Box::new(Ollama {
                        url: settings.ollama_url.clone(),
                        model: name,
                    })),
                    planner_sees,
                ),
                (true, None) => {
                    notes.push(format!(
                        "No vision model is installed, so the assistant cannot look at the result. `{VISION_PULL}` adds one (about 6 GB)."
                    ));
                    (None, false)
                }
            }
        }
    };
    Models {
        planner,
        eye,
        planner_sees,
        embedder,
        reranker,
        notes,
    }
}

/// Everything about the project one request needs.
pub struct Job<'a> {
    pub registry: &'a Registry,
    pub graph: &'a Graph,
    pub extent_m: f32,
    pub height_range: Option<(f32, f32)>,
    pub teaching: bool,
}

/// The whole request: pick examples (by meaning when a local embedding model exists), plan,
/// and, when a renderer and a vision model are available, look at the result and correct it
/// once. `render` turns a graph into a PNG of the lit terrain; it runs on the caller's
/// (background) thread.
pub fn ask(
    settings: &AiSettings,
    job: &Job,
    history: &[ChatMessage],
    render: Option<&look::Render<'_>>,
) -> Result<look::Outcome> {
    let models = choose_models(settings);
    let request = history
        .iter()
        .rev()
        .find(|m| m.role == "user")
        .map(|m| m.content.as_str())
        .unwrap_or("");
    let t = std::time::Instant::now();
    let all = examples();
    let (picked, how) = retrieve::pick_with(
        &all,
        request,
        3,
        models.embedder.as_deref(),
        models.reranker.as_deref(),
        retrieve::default_cache_dir().as_deref(),
    );
    let format = settings.plan_format.resolve(&settings.provider, job.graph);
    let examples = examples_prompt_for(&picked, format, job.registry);
    let names = picked
        .iter()
        .map(|e| e.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let mut notes = models.notes;
    notes.push(match how {
        retrieve::Retrieval::Meaning(m) => format!("examples by meaning ({m}): {names}"),
        retrieve::Retrieval::Words(why) => format!("examples by word overlap ({why}): {names}"),
    });
    notes.push(format!("reply format: {}", format.label()));
    let retrieval_s = t.elapsed().as_secs_f32();
    let mut out = look::run(
        models.planner.as_ref(),
        models.eye.as_deref().map(|e| e as &dyn Provider),
        models.planner_sees,
        render,
        job,
        &examples,
        history,
        format,
    )?;
    out.timings.insert(0, ("examples".into(), retrieval_s));
    notes.append(&mut out.notes);
    out.notes = notes;
    Ok(out)
}

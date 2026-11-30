//! Example retrieval by meaning: embed each Scene/Recipe brief once with an embedding model
//! (Spark `embed`, or a local Ollama one), cache the vectors on disk, pick the briefs nearest
//! the request and, on Spark, let `rerank` order the best few. Anything missing (no provider
//! configured, or the embedder fails) uses word overlap instead.

use crate::spark::{EmbedKind, SparkEmbedder, SparkReranker};
use crate::{Example, check_local_url, pick_examples};
use anyhow::{Context, Result, bail};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub trait Embedder {
    /// One vector per text, same order.
    fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>>;
    /// Like [`Embedder::embed`] for texts that are a search query or a document. Models that
    /// want a marker in front (Spark's `embed`) add it here.
    fn embed_as(&self, texts: &[String], _kind: EmbedKind) -> Result<Vec<Vec<f32>>> {
        self.embed(texts)
    }
    /// Model name: part of the cache key, and decides the query/document prefixes.
    fn model(&self) -> String;
}

/// Orders candidate documents by how well they answer a request.
pub trait Reranker {
    /// Indices into `docs`, best first, at most `top_n`.
    fn rerank(&self, query: &str, docs: &[String], top_n: usize) -> Result<Vec<usize>>;
    fn model(&self) -> String;
}

impl Embedder for SparkEmbedder {
    fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        self.embed_as(texts, EmbedKind::Passage)
    }
    fn embed_as(&self, texts: &[String], kind: EmbedKind) -> Result<Vec<Vec<f32>>> {
        Ok(self.client.embed(&self.model, texts, kind)?)
    }
    fn model(&self) -> String {
        format!("spark:{}", self.model)
    }
}

impl Reranker for SparkReranker {
    fn rerank(&self, query: &str, docs: &[String], top_n: usize) -> Result<Vec<usize>> {
        Ok(self
            .client
            .rerank(&self.model, query, docs, top_n)?
            .into_iter()
            .map(|h| h.index)
            .collect())
    }
    fn model(&self) -> String {
        format!("spark:{}", self.model)
    }
}

pub struct OllamaEmbedder {
    pub url: String,
    pub model: String,
}

impl Embedder for OllamaEmbedder {
    fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        check_local_url(&self.url)?;
        let url = format!("{}/api/embed", self.url.trim_end_matches('/'));
        // Briefs are short; a small context keeps the model small next to the planner.
        let body =
            serde_json::json!({"model": self.model, "input": texts, "options": {"num_ctx": 2048}});
        #[cfg(feature = "film")]
        crate::offline::refuse().with_context(|| format!("no embeddings from Ollama at {url}"))?;
        let v: serde_json::Value = ureq::post(&url)
            .config()
            .timeout_global(Some(std::time::Duration::from_secs(120)))
            .max_redirects(0)
            .build()
            .send_json(&body)
            .with_context(|| format!("no embeddings from Ollama at {url}"))?
            .body_mut()
            .read_json()?;
        let out: Vec<Vec<f32>> = v["embeddings"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|e| {
                        e.as_array()
                            .map(|x| {
                                x.iter()
                                    .filter_map(|f| f.as_f64())
                                    .map(|f| f as f32)
                                    .collect()
                            })
                            .unwrap_or_default()
                    })
                    .collect()
            })
            .unwrap_or_default();
        if out.len() != texts.len() {
            bail!(
                "{} returned {} embeddings for {} texts",
                self.model,
                out.len(),
                texts.len()
            );
        }
        Ok(out)
    }
    fn model(&self) -> String {
        self.model.clone()
    }
}

/// Retrieval-tuned embedding models want the query and the documents marked differently.
fn query_text(model: &str, request: &str) -> String {
    if model.contains("qwen3-embedding") {
        format!(
            "Instruct: Given a request for a landscape, find the description of the landscape that best matches it\nQuery: {request}"
        )
    } else if model.contains("nomic-embed") {
        format!("search_query: {request}")
    } else {
        request.to_string()
    }
}

fn document_text(model: &str, e: &Example) -> String {
    let t = format!("{}: {}", e.name, e.description);
    if model.contains("nomic-embed") {
        format!("search_document: {t}")
    } else {
        t
    }
}

/// FNV-1a: stable across Rust releases (the std hasher is not), so cache keys stay valid.
pub fn text_hash(s: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// Vectors of example briefs on disk, one file per model, keyed by a hash of the text.
pub struct EmbedCache {
    path: Option<PathBuf>,
    map: BTreeMap<String, Vec<f32>>,
    dirty: bool,
}

impl EmbedCache {
    /// `dir` None keeps the cache in memory only.
    pub fn open(dir: Option<&Path>, model: &str) -> EmbedCache {
        let path = dir.map(|d| {
            let safe: String = model
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                .collect();
            d.join(format!("embeddings-{safe}.json"))
        });
        let map = path
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        EmbedCache {
            path,
            map,
            dirty: false,
        }
    }

    fn save(&self) {
        if let (true, Some(p)) = (self.dirty, &self.path) {
            let write = || -> Result<()> {
                if let Some(d) = p.parent() {
                    std::fs::create_dir_all(d)?;
                }
                std::fs::write(p, serde_json::to_string(&self.map)?)?;
                Ok(())
            };
            if let Err(e) = write() {
                eprintln!("embedding cache {}: {e:#}", p.display());
            }
        }
    }
}

fn cosine(a: &[f32], b: &[f32]) -> f32 {
    let (mut d, mut na, mut nb) = (0.0f64, 0.0f64, 0.0f64);
    for (x, y) in a.iter().zip(b) {
        d += (*x as f64) * (*y as f64);
        na += (*x as f64).powi(2);
        nb += (*y as f64).powi(2);
    }
    if na == 0.0 || nb == 0.0 {
        0.0
    } else {
        (d / (na.sqrt() * nb.sqrt())) as f32
    }
}

/// Brief texts for the cache, their keys, and the vectors (embedding the ones not cached).
struct Library {
    docs: Vec<String>,
    keys: Vec<String>,
    cache: EmbedCache,
    /// How many briefs had to be embedded just now.
    embedded: usize,
}

fn load_library(
    examples: &[Example],
    embedder: &dyn Embedder,
    cache_dir: Option<&Path>,
) -> Result<Library> {
    let model = embedder.model();
    let mut cache = EmbedCache::open(cache_dir, &model);
    let docs: Vec<String> = examples.iter().map(|e| document_text(&model, e)).collect();
    let keys: Vec<String> = docs
        .iter()
        .map(|d| text_hash(&format!("{model}\n{d}")))
        .collect();
    let missing: Vec<usize> = (0..docs.len())
        .filter(|i| !cache.map.contains_key(&keys[*i]))
        .collect();
    if !missing.is_empty() {
        let texts: Vec<String> = missing.iter().map(|i| docs[*i].clone()).collect();
        let vecs = embedder.embed_as(&texts, EmbedKind::Passage)?;
        for (i, v) in missing.iter().zip(vecs) {
            cache.map.insert(keys[*i].clone(), v);
        }
        cache.dirty = true;
        cache.save();
    }
    Ok(Library {
        docs,
        keys,
        cache,
        embedded: missing.len(),
    })
}

/// Every example by cosine similarity to `request`, best first: `(score, index)`. Ties keep
/// library order, so the result is deterministic for a given model.
pub fn ranked(
    examples: &[Example],
    request: &str,
    embedder: &dyn Embedder,
    cache_dir: Option<&Path>,
) -> Result<Vec<(f32, usize)>> {
    let lib = load_library(examples, embedder, cache_dir)?;
    let q = embedder
        .embed_as(&[query_text(&embedder.model(), request)], EmbedKind::Query)?
        .pop()
        .context("no query embedding")?;
    let mut scored: Vec<(f32, usize)> = lib
        .keys
        .iter()
        .enumerate()
        .map(|(i, k)| (cosine(&q, &lib.cache.map[k]), i))
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    Ok(scored)
}

/// The `n` examples nearest `request` by cosine similarity. Brief vectors come from the
/// cache when present; missing ones are embedded in one batch and stored.
pub fn nearest<'a>(
    examples: &'a [Example],
    request: &str,
    n: usize,
    embedder: &dyn Embedder,
    cache_dir: Option<&Path>,
) -> Result<Vec<&'a Example>> {
    Ok(ranked(examples, request, embedder, cache_dir)?
        .into_iter()
        .take(n)
        .map(|(_, i)| &examples[i])
        .collect())
}

/// How many embedding candidates the reranker sees.
pub const RERANK_POOL: usize = 8;

/// [`ranked`], then the best [`RERANK_POOL`] reordered by the reranker; the rest keep their
/// embedding order behind them. Returns indices into `examples`.
pub fn ranked_reranked(
    examples: &[Example],
    request: &str,
    embedder: &dyn Embedder,
    reranker: &dyn Reranker,
    cache_dir: Option<&Path>,
) -> Result<Vec<usize>> {
    let by_embedding: Vec<usize> = ranked(examples, request, embedder, cache_dir)?
        .into_iter()
        .map(|(_, i)| i)
        .collect();
    let pool: Vec<usize> = by_embedding.iter().copied().take(RERANK_POOL).collect();
    let model = embedder.model();
    let docs: Vec<String> = pool
        .iter()
        .map(|i| document_text(&model, &examples[*i]))
        .collect();
    let order = reranker.rerank(request, &docs, pool.len())?;
    let mut out: Vec<usize> = Vec::new();
    for o in order {
        if let Some(i) = pool.get(o).filter(|i| !out.contains(i)) {
            out.push(*i);
        }
    }
    for i in by_embedding {
        if !out.contains(&i) {
            out.push(i);
        }
    }
    Ok(out)
}

/// What `tir ai-index` reports.
#[derive(Clone, Debug, PartialEq)]
pub struct IndexReport {
    pub model: String,
    pub briefs: usize,
    /// Briefs embedded by this run (the rest were already in the index file).
    pub embedded: usize,
    /// Entries dropped because their brief no longer exists.
    pub dropped: usize,
    pub dimension: usize,
    /// Hash of every brief and the model: changes when the library does.
    pub library_hash: String,
    pub file: Option<PathBuf>,
}

/// Bring the index file up to date with the library: embed new or changed briefs in one
/// batch, drop entries of briefs that are gone. Cheap when nothing changed (no request).
pub fn build_index(
    examples: &[Example],
    embedder: &dyn Embedder,
    cache_dir: Option<&Path>,
) -> Result<IndexReport> {
    let mut lib = load_library(examples, embedder, cache_dir)?;
    let live: std::collections::BTreeSet<&String> = lib.keys.iter().collect();
    let before = lib.cache.map.len();
    lib.cache.map.retain(|k, _| live.contains(k));
    let dropped = before - lib.cache.map.len();
    if dropped > 0 {
        lib.cache.dirty = true;
        lib.cache.save();
    }
    let model = embedder.model();
    Ok(IndexReport {
        briefs: lib.docs.len(),
        embedded: lib.embedded,
        dropped,
        dimension: lib
            .keys
            .first()
            .map(|k| lib.cache.map[k].len())
            .unwrap_or(0),
        library_hash: text_hash(&format!("{model}\n{}", lib.keys.join(","))),
        file: lib.cache.path.clone(),
        model,
    })
}

/// How the examples were chosen, for the log.
#[derive(Clone, Debug, PartialEq)]
pub enum Retrieval {
    Meaning(String),
    Words(String),
}

/// Nearest by meaning when an embedder works, else word overlap (with the reason).
pub fn pick<'a>(
    examples: &'a [Example],
    request: &str,
    n: usize,
    embedder: Option<&dyn Embedder>,
    cache_dir: Option<&Path>,
) -> (Vec<&'a Example>, Retrieval) {
    pick_with(examples, request, n, embedder, None, cache_dir)
}

/// [`pick`] with an optional reranker over the embedding's best few. A reranker that fails
/// leaves the embedding order (and the log says so); an embedder that fails means words.
pub fn pick_with<'a>(
    examples: &'a [Example],
    request: &str,
    n: usize,
    embedder: Option<&dyn Embedder>,
    reranker: Option<&dyn Reranker>,
    cache_dir: Option<&Path>,
) -> (Vec<&'a Example>, Retrieval) {
    let Some(e) = embedder else {
        return (
            pick_examples(examples, request, n),
            Retrieval::Words(
                "no embedding model configured (Spark `embed`, or `ollama pull nomic-embed-text`)"
                    .into(),
            ),
        );
    };
    let order: Result<(Vec<usize>, String)> = match reranker {
        Some(r) => match ranked_reranked(examples, request, e, r, cache_dir) {
            Ok(o) => Ok((o, format!("{} + {} rerank", e.model(), r.model()))),
            Err(rerank_err) => ranked(examples, request, e, cache_dir).map(|v| {
                (
                    v.into_iter().map(|(_, i)| i).collect(),
                    format!("{}, rerank failed: {rerank_err:#}", e.model()),
                )
            }),
        },
        None => ranked(examples, request, e, cache_dir)
            .map(|v| (v.into_iter().map(|(_, i)| i).collect(), e.model())),
    };
    match order {
        Ok((o, how)) => (
            o.into_iter().take(n).map(|i| &examples[i]).collect(),
            Retrieval::Meaning(how),
        ),
        Err(err) => (
            pick_examples(examples, request, n),
            Retrieval::Words(format!("embeddings unavailable ({err:#})")),
        ),
    }
}

/// Where the cache lives: `~/Documents/Tir/cache`.
#[cfg(not(test))]
pub fn default_cache_dir() -> Option<PathBuf> {
    tir_core::folders::tir_dir().map(|d| d.join("cache"))
}

/// This crate's tests never write the owner's cache.
#[cfg(test)]
pub fn default_cache_dir() -> Option<PathBuf> {
    Some(
        std::env::temp_dir()
            .join(format!("tir-ai-tests-{}", std::process::id()))
            .join("cache"),
    )
}

/// The fixed query → expected Scene set for measuring retrieval (`docs/ai/retrieval-eval.json`).
pub const EVAL_SET: &str = include_str!("../../../docs/ai/retrieval-eval.json");

#[derive(Clone, Debug, serde::Deserialize)]
pub struct EvalCase {
    pub query: String,
    /// Any of these names in the top results counts as a hit.
    pub expect: Vec<String>,
}

pub fn eval_cases() -> Vec<EvalCase> {
    serde_json::from_str(EVAL_SET).unwrap_or_default()
}

/// How a ranking did on the eval set.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EvalScore {
    pub hits: usize,
    /// Cases whose expected Scene exists in the library.
    pub scored: usize,
    /// Cases left out because their Scene is not in the library (Scenes get renamed and
    /// rebuilt).
    pub skipped: usize,
    /// `(query, top results)` for each miss.
    pub misses: Vec<(String, Vec<String>)>,
}

impl EvalScore {
    pub fn rate(&self) -> f32 {
        if self.scored == 0 {
            0.0
        } else {
            self.hits as f32 / self.scored as f32
        }
    }
}

/// hit@`n`: for each case, whether an expected name is among the first `n` indices `rank`
/// returns for the query.
pub fn hit_at(
    cases: &[EvalCase],
    examples: &[Example],
    n: usize,
    mut rank: impl FnMut(&str) -> Result<Vec<usize>>,
) -> Result<EvalScore> {
    let mut score = EvalScore::default();
    for c in cases {
        if !c
            .expect
            .iter()
            .any(|x| examples.iter().any(|e| &e.name == x))
        {
            score.skipped += 1;
            continue;
        }
        score.scored += 1;
        let top: Vec<String> = rank(&c.query)?
            .into_iter()
            .take(n)
            .map(|i| examples[i].name.clone())
            .collect();
        if top.iter().any(|t| c.expect.contains(t)) {
            score.hits += 1;
        } else {
            score.misses.push((c.query.clone(), top));
        }
    }
    Ok(score)
}

/// Word-overlap ranking as indices into `examples` (what the offline path would pick).
pub fn rank_by_words(examples: &[Example], request: &str, n: usize) -> Vec<usize> {
    pick_examples(examples, request, n)
        .into_iter()
        .filter_map(|p| examples.iter().position(|e| std::ptr::eq(e, p)))
        .collect()
}

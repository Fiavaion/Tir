//! Example retrieval by meaning: embed each Scene/Recipe brief once with a local embedding
//! model (Ollama), cache the vectors on disk, and pick the briefs nearest the request.
//! Anything missing (no Ollama, no embedding model) falls back to word overlap.

use crate::{Example, check_local_url, pick_examples};
use anyhow::{Context, Result, bail};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub trait Embedder {
    /// One vector per text, same order.
    fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>>;
    /// Model name: part of the cache key, and decides the query/document prefixes.
    fn model(&self) -> String;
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
        let v: serde_json::Value = ureq::post(&url)
            .config()
            .timeout_global(Some(std::time::Duration::from_secs(120)))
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

/// The `n` examples nearest `request` by cosine similarity. Brief vectors come from the
/// cache when present; missing ones are embedded in one batch and stored. Ties keep library
/// order, so the result is deterministic for a given model.
pub fn nearest<'a>(
    examples: &'a [Example],
    request: &str,
    n: usize,
    embedder: &dyn Embedder,
    cache_dir: Option<&Path>,
) -> Result<Vec<&'a Example>> {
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
        let vecs = embedder.embed(&texts)?;
        for (i, v) in missing.iter().zip(vecs) {
            cache.map.insert(keys[*i].clone(), v);
        }
        cache.dirty = true;
        cache.save();
    }
    let q = embedder
        .embed(&[query_text(&model, request)])?
        .pop()
        .context("no query embedding")?;
    let mut scored: Vec<(f32, usize)> = keys
        .iter()
        .enumerate()
        .map(|(i, k)| (cosine(&q, &cache.map[k]), i))
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    Ok(scored
        .into_iter()
        .take(n)
        .map(|(_, i)| &examples[i])
        .collect())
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
    match embedder {
        Some(e) => match nearest(examples, request, n, e, cache_dir) {
            Ok(v) => (v, Retrieval::Meaning(e.model())),
            Err(err) => (
                pick_examples(examples, request, n),
                Retrieval::Words(format!("embeddings unavailable ({err:#})")),
            ),
        },
        None => (
            pick_examples(examples, request, n),
            Retrieval::Words(
                "no local embedding model (`ollama pull nomic-embed-text` adds one)".into(),
            ),
        ),
    }
}

/// Where the cache lives: `~/Documents/Tir/cache`.
#[cfg(not(test))]
pub fn default_cache_dir() -> Option<PathBuf> {
    std::env::var("HOME")
        .ok()
        .map(|h| PathBuf::from(h).join("Documents").join("Tir").join("cache"))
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

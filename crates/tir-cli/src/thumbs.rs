//! The start-up picker thumbnails: `tir thumbs`. One 480x300 JPEG per shipped Scene, Recipe
//! and Advanced lesson, rendered from the project's own saved view and encoded with the
//! `image` crate, so the same build writes the same bytes on macOS and Windows.

use crate::snapshot::{SnapshotOptions, render_rgba};
use anyhow::{Context, Result};
use image::{ExtendedColorType, codecs::jpeg::JpegEncoder};
use std::path::Path;
use tir_core::Engine;

pub const WIDTH: u32 = 480;
pub const HEIGHT: u32 = 300;
/// Cook size of the heightfield behind the picture.
pub const COOK_RES: u32 = 505;
pub const DEFAULT_QUALITY: u8 = 72;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Scene,
    Recipe,
    Lesson,
}

/// The file stem the picker looks the thumbnail up by (`crates/tir-ui/src/picker.rs`).
pub fn file_stem(kind: Kind, slug: &str) -> String {
    match kind {
        Kind::Scene => slug.to_string(),
        Kind::Recipe => format!("recipe-{slug}"),
        Kind::Lesson => format!("lesson-{slug}"),
    }
}

/// Every shipped thumbnail as (kind, slug).
pub fn all() -> Vec<(Kind, String)> {
    let mut v = Vec::new();
    v.extend(
        tir_learn::all_scenes()
            .iter()
            .map(|s| (Kind::Scene, s.slug.to_string())),
    );
    v.extend(
        tir_learn::all_recipes()
            .iter()
            .map(|r| (Kind::Recipe, r.slug.to_string())),
    );
    v.extend(
        tir_learn::all_advanced_lessons()
            .iter()
            .map(|l| (Kind::Lesson, l.slug.to_string())),
    );
    v
}

/// Encode RGBA8 as a baseline JPEG (alpha dropped).
pub fn jpeg(rgba: &[u8], width: u32, height: u32, quality: u8) -> Result<Vec<u8>> {
    let mut rgb = Vec::with_capacity(rgba.len() / 4 * 3);
    for px in rgba.chunks(4) {
        rgb.extend_from_slice(&px[..3]);
    }
    let mut out = Vec::new();
    JpegEncoder::new_with_quality(&mut out, quality).encode(
        &rgb,
        width,
        height,
        ExtendedColorType::Rgb8,
    )?;
    Ok(out)
}

/// Build the project in a scratch folder (the shipped one is never written) and render it.
pub fn render(engine: &Engine, kind: Kind, slug: &str, quality: u8) -> Result<Vec<u8>> {
    let scratch = tempfile::tempdir().context("scratch folder")?;
    let dir = scratch.path().join(format!("{slug}.tir"));
    let project = match kind {
        Kind::Scene => tir_learn::build_scene(slug, &dir)?,
        Kind::Recipe => tir_learn::build_recipe(slug, &dir)?,
        Kind::Lesson => tir_learn::build_advanced_lesson(slug, &dir)?,
    };
    let opts = SnapshotOptions {
        res: COOK_RES,
        width: WIDTH,
        height: HEIGHT,
        materials: project.materials.clone(),
        ..Default::default()
    };
    let rgba = render_rgba(
        engine,
        &project.graph,
        &project.meta,
        project.dir.as_deref(),
        &opts,
    )?;
    jpeg(&rgba, WIDTH, HEIGHT, quality)
}

/// Render the named slugs (all when empty) into `out`; returns the files written.
pub fn write_all(
    engine: &Engine,
    out: &Path,
    only: &[String],
    quality: u8,
) -> Result<Vec<(String, usize)>> {
    // A name that matches nothing is a mistake to report, not a run that writes nothing.
    let known = all();
    if let Some(wrong) = only.iter().find(|o| !known.iter().any(|(_, s)| s == *o)) {
        anyhow::bail!("there is no Recipe or Scene called `{wrong}`");
    }
    std::fs::create_dir_all(out)?;
    let mut written = Vec::new();
    for (kind, slug) in known {
        if !only.is_empty() && !only.contains(&slug) {
            continue;
        }
        let stem = file_stem(kind, &slug);
        let bytes = render(engine, kind, &slug, quality).with_context(|| stem.clone())?;
        std::fs::write(out.join(format!("{stem}.jpg")), &bytes)?;
        written.push((stem, bytes.len()));
    }
    Ok(written)
}

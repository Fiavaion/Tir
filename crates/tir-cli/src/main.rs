use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use std::path::{Path, PathBuf};
use tir_cli::{
    BuildOptions, build, lesson_check, make_engine, parse_override, push, unreal_node_settings,
};
use tir_core::{CancelToken, CookTarget, Engine};
use tir_project::Project;

#[derive(Parser)]
#[command(name = "tir", version, about = "Tír: node-based terrain, headless")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Create a project folder, empty or from a Recipe.
    New {
        dir: PathBuf,
        #[arg(long)]
        recipe: Option<String>,
        /// Start from a shipped Scene (see `tir scenes`).
        #[arg(long)]
        scene: Option<String>,
    },
    /// List shipped Recipes.
    Recipes,
    /// List shipped Scenes (finished landscapes, grouped by kind).
    Scenes,
    /// Build a project headless: height image + sidecar + Unreal import notes.
    Build {
        project: PathBuf,
        #[arg(long, default_value_t = 1009)]
        res: u32,
        #[arg(long, default_value = "out")]
        out: PathBuf,
        #[arg(long, default_value = "png16")]
        format: String,
        /// Override a parameter: `node.param=value` (repeatable).
        #[arg(long = "set")]
        set: Vec<String>,
        /// Force the CPU reference kernels.
        #[arg(long)]
        cpu: bool,
        #[arg(long)]
        name: Option<String>,
        /// Skip the material-layer weightmaps (`<name>.layer-<layer>.png`).
        #[arg(long)]
        no_layers: bool,
        /// Use the starter landscape material (grass, rock, snow) when the project has no
        /// materials.toml.
        #[arg(long)]
        starter_material: bool,
        /// Build even when the size looks too big for this computer's memory.
        #[arg(long)]
        ignore_memory: bool,
        /// Size in Unreal: a factor of real size (0.25), a width (4km, 1500m) or `real`.
        /// Shrinks the landscape evenly, heights included; default: the project's setting.
        #[arg(long)]
        scale: Option<String>,
    },
    /// Write the foliage bundle: a density map per layer, the placed instances and
    /// foliage.json (see docs/foliage/format.md), from the project's Foliage Scatter node.
    Foliage {
        project: PathBuf,
        #[arg(long, default_value_t = 1009)]
        res: u32,
        /// Density map size (cells per side); default the same as --res. Up to twice --res
        /// gives Unreal finer maps to re-scatter from.
        #[arg(long)]
        density_res: Option<u32>,
        #[arg(long, default_value = "out/foliage")]
        out: PathBuf,
        /// The Foliage Scatter node's id, when the project has more than one.
        #[arg(long)]
        node: Option<u64>,
        /// Override a parameter: `node.param=value` (repeatable).
        #[arg(long = "set")]
        set: Vec<String>,
        /// Force the CPU reference kernels.
        #[arg(long)]
        cpu: bool,
    },
    /// Build and hand the terrain to a running Unreal editor through the file bridge
    /// (~/Documents/Tir/Bridge/<layer>; run tir_bridge.py in Unreal to receive it).
    Push {
        project: PathBuf,
        /// Landscape vertices per side (default: the Send to Unreal node's setting, else 1009).
        #[arg(long)]
        res: Option<u32>,
        /// Edit layer name (default: the node's setting, else Tir).
        #[arg(long)]
        layer: Option<String>,
        /// Move and scale the landscape to the terrain (changes the landscape's transform).
        #[arg(long)]
        fit: bool,
        /// Send the height only, without the material layers (paint-layer weightmaps).
        #[arg(long)]
        no_layers: bool,
        /// Use the starter landscape material (grass, rock, snow) when the project has no
        /// materials.toml.
        #[arg(long)]
        starter_material: bool,
        /// Size in Unreal: a factor of real size (0.25), a width (4km, 1500m) or `real`.
        /// Shrinks the landscape evenly, heights included; default: the project's setting.
        #[arg(long)]
        scale: Option<String>,
        /// Lay Unreal's basic flat mesh along each drawn path's spline (the project's Road
        /// meshes setting, for this push).
        #[arg(long)]
        road_meshes: bool,
        /// Send the ground only, without the Foliage Scatter's trees, plants and rocks (the
        /// Send to Unreal node's Send foliage, for this push).
        #[arg(long)]
        no_foliage: bool,
        /// Name of the Landscape actor to write to (default: the level's only landscape; with
        /// several, the editor uses the first and warns).
        #[arg(long)]
        landscape: Option<String>,
    },
    /// Ask the running Unreal editor for its landscape heights (answered through the bridge;
    /// read with an Unreal Landscape In node or `tir pull-show`).
    Pull {
        #[arg(long, default_value = "Tir")]
        layer: String,
        #[arg(long, default_value_t = 1009)]
        res: u32,
    },
    /// Decode the last pulled landscape and print its size and height range, at real size.
    PullShow {
        #[arg(long, default_value = "Tir")]
        layer: String,
    },
    /// Time every Recipe at preview and build resolution; writes JSON.
    Bench {
        #[arg(long, default_value = "bench.json")]
        out: PathBuf,
        #[arg(long)]
        cpu: bool,
        #[arg(long, default_value_t = 512)]
        res: u32,
    },
    /// Validate a project's lesson scripts against its graph.
    LessonCheck {
        project: PathBuf,
        /// Fail when the project has no lessons.
        #[arg(long)]
        require: bool,
    },
    /// Write the zero-install Unreal Python script to a folder.
    UeScript { dir: PathBuf },
    /// Tile PNGs into one contact sheet (for reviewing many renders at once).
    Contact {
        #[arg(long)]
        out: PathBuf,
        /// Width of each tile in pixels.
        #[arg(long, default_value_t = 800)]
        tile: u32,
        #[arg(long, default_value_t = 2)]
        columns: u32,
        images: Vec<PathBuf>,
    },
    /// Render the start-up picker thumbnails (480x300 JPEG per Scene, Recipe and Advanced
    /// lesson, from each project's saved view) into a folder, named as the picker expects.
    Thumbs {
        #[arg(long, default_value = "scenes/thumbs")]
        out: PathBuf,
        #[arg(long, default_value_t = tir_cli::thumbs::DEFAULT_QUALITY)]
        quality: u8,
        /// Only these slugs (Scene, Recipe or lesson); default every one.
        slugs: Vec<String>,
    },
    /// Print a project's graph in the assistant's compact form.
    Graph { project: PathBuf },
    /// Write every Scene and Recipe as brief → graph → edit-list examples (JSON lines) for
    /// fine-tuning or evaluating assistant models.
    Corpus {
        #[arg(long, default_value = "tir-corpus.jsonl")]
        out: PathBuf,
    },
    /// Print the node library (`--full` adds pins and parameters with their ranges).
    Nodes {
        #[arg(long)]
        full: bool,
    },
    /// Ask the assistant to change a project in plain language (local Ollama by default).
    Ask {
        project: PathBuf,
        /// What to do, e.g. "add erosion after the warp and make the valleys deeper".
        request: String,
        /// Apply the plan to the project and save it (otherwise just print it).
        #[arg(long)]
        apply: bool,
        /// Provider: local | claude | spark. Defaults to the saved assistant settings.
        #[arg(long)]
        provider: Option<String>,
        /// Model name (an Ollama tag or a Claude model id).
        #[arg(long)]
        model: Option<String>,
        /// Do not render the result for a vision model to judge.
        #[arg(long)]
        no_look: bool,
        /// Save the picture the vision model judged to this PNG.
        #[arg(long)]
        look_out: Option<PathBuf>,
        /// Reply format the model is taught: edits | graph | auto (default: the saved setting;
        /// auto is the whole graph for an empty project on Spark or Ollama, else edits).
        #[arg(long)]
        plan_format: Option<String>,
    },
    /// Say hello to the Spark server (model `chat`) and print whether it answered.
    AiTest,
    /// Probe the Spark models: latency, a fixed brief through the assistant, picture input.
    /// Writes target/spark-probe.json and .md.
    AiProbe {
        #[arg(long, default_value = "target")]
        out: PathBuf,
    },
    /// Bring the Spark retrieval index (embeddings of Scenes and Recipes) up to date.
    AiIndex,
    /// hit@3 of word overlap, embeddings and embeddings + rerank on the fixed eval set.
    AiEval {
        #[arg(long, default_value = "target")]
        out: PathBuf,
    },
    /// Run the fixed layout/material briefs through the assistant from an empty project and
    /// check the cooked results. Writes ai-bench-<provider>-<model>.json/.md.
    AiBench {
        /// local | claude | spark. Defaults to the saved assistant settings.
        #[arg(long)]
        provider: Option<String>,
        /// Model name (an Ollama tag, a Claude model id, or a Spark model).
        #[arg(long)]
        model: Option<String>,
        /// Claude effort: low (default) | medium | high.
        #[arg(long)]
        effort: Option<String>,
        /// Only briefs whose id contains one of these comma-separated words.
        #[arg(long)]
        briefs: Option<String>,
        /// Folder for the result files and the result projects.
        #[arg(long, default_value = "target/bench")]
        out: PathBuf,
        /// Score the saved results again with the current checks and repairs (no model calls).
        #[arg(long)]
        rescore: bool,
        /// Runs per brief; the report gives k/N per brief and the mean ± spread.
        #[arg(long, default_value_t = 1)]
        repeats: usize,
        /// Reply format: edits | graph | auto (default: the saved setting).
        #[arg(long)]
        plan_format: Option<String>,
    },
    /// Render a project with the viewport renderer to a PNG (headless screenshot).
    Snapshot {
        project: PathBuf,
        #[arg(long, default_value = "snapshot.png")]
        out: PathBuf,
        #[arg(long, default_value_t = 512)]
        res: u32,
        #[arg(long, default_value_t = 1600)]
        width: u32,
        #[arg(long, default_value_t = 1000)]
        height: u32,
        /// temperate | alpine | desert | volcanic | arctic (used when no colour node exists).
        #[arg(long)]
        biome: Option<String>,
        /// Camera yaw in degrees around the centre (default: the project's view, else 45).
        #[arg(long)]
        yaw: Option<f32>,
        /// Camera pitch in degrees above the horizon (default: the project's view, else 30).
        #[arg(long)]
        pitch: Option<f32>,
        /// Camera distance as a multiple of the extent (default: the project's view, else 1.1).
        #[arg(long)]
        distance: Option<f32>,
        /// Sun height above the horizon in degrees (default: the project's view, else 30).
        #[arg(long)]
        sun_alt: Option<f32>,
        /// Compass bearing the sun shines from, degrees clockwise from north at the top of the
        /// map (default: the project's view, else 150).
        #[arg(long)]
        sun_bearing: Option<f32>,
        /// Haze: 0 clear, 1 default, 2 thick (default: the project's view, else 1).
        #[arg(long)]
        haze: Option<f32>,
        #[arg(long)]
        water: Option<f32>,
        #[arg(long)]
        no_colour: bool,
        /// Paint the project's material with each layer's mean colour, not its textures.
        #[arg(long)]
        no_textures: bool,
        /// Show this node's mask on the terrain in grey (node id), as the Mask view does.
        #[arg(long)]
        mask: Option<u64>,
        #[arg(long = "set")]
        set: Vec<String>,
        /// Orbit this point instead of the centre: "x,y" in metres east and south of the
        /// map's north-west corner. With a short --distance, a close look at one place.
        #[arg(long, value_parser = parse_xy)]
        at: Option<[f32; 2]>,
        /// Draw as Play mode does at ground level (fine detail, sharper shadows near the eye).
        #[arg(long)]
        ground: bool,
    },
}

fn parse_xy(s: &str) -> Result<[f32; 2], String> {
    let (x, y) = s.split_once(',').ok_or("expected x,y in metres")?;
    let num = |v: &str| v.trim().parse::<f32>().map_err(|e| e.to_string());
    Ok([num(x)?, num(y)?])
}

/// `--scale` overrides the project's "Size in Unreal" for this run (the project is not saved).
/// Tír's folder (where `settings.toml` lives). Unknown is an error: an empty path would read
/// and rewrite settings in the current directory.
fn tir_folder() -> Result<PathBuf> {
    tir_core::folders::tir_dir().ok_or_else(|| {
        anyhow::anyhow!("Tír's folder is unknown on this computer; set TIR_HOME to it")
    })
}

fn set_scale(p: &mut Project, scale: Option<&str>) -> Result<()> {
    if let Some(s) = scale {
        p.meta.ue.scale = tir_cli::ue_scale::parse(s, p.meta.extent.size_m[0])?;
    }
    Ok(())
}

fn main() -> Result<()> {
    match Cli::parse().cmd {
        Cmd::Snapshot {
            project,
            out,
            res,
            width,
            height,
            biome,
            yaw,
            pitch,
            distance,
            sun_alt,
            sun_bearing,
            haze,
            water,
            no_colour,
            no_textures,
            mask,
            set,
            at,
            ground,
        } => {
            let p = Project::load(&project)?;
            let engine = make_engine(false);
            warn_all(tir_cli::hold_frozen(&p, &engine));
            let mut graph = p.graph.clone();
            let sets = set
                .iter()
                .map(|s| parse_override(s))
                .collect::<Result<Vec<_>>>()?;
            tir_cli::apply_overrides(&mut graph, &tir_nodes::shared_registry(), &sets)?;
            let opts = tir_cli::snapshot::SnapshotOptions {
                res,
                width,
                height,
                biome,
                yaw,
                pitch,
                distance,
                sun_alt,
                sun_bearing,
                haze,
                water,
                no_colour,
                materials: p.materials.clone(),
                no_textures,
                mask: mask.map(tir_core::NodeId),
                at,
                ground_level: ground,
            };
            let bytes =
                tir_cli::snapshot::render_png(&engine, &graph, &p.meta, p.dir.as_deref(), &opts)?;
            std::fs::write(&out, bytes)?;
            println!("wrote {}", out.display());
        }
        Cmd::New { dir, recipe, scene } => {
            if let Some(r) = recipe {
                tir_learn::build_recipe(&r, &dir)?;
            } else if let Some(sc) = scene {
                tir_learn::build_scene(&sc, &dir)?;
            } else {
                Project::new(
                    dir.file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                        .as_deref()
                        .unwrap_or("Untitled"),
                )
                .save(&dir)?;
            }
            println!("created {}", dir.display());
        }
        Cmd::Scenes => {
            for s in tir_learn::all_scenes() {
                println!("{:<20} {:<16} {}", s.slug, s.group, s.description);
            }
        }
        Cmd::Recipes => {
            for r in tir_learn::all_recipes() {
                println!("{:<18} {:<9} {}", r.slug, r.grade, r.description);
            }
        }
        Cmd::Build {
            project,
            res,
            out,
            format,
            set,
            cpu,
            name,
            no_layers,
            starter_material,
            ignore_memory,
            scale,
        } => {
            let mut p = Project::load(&project)?;
            set_scale(&mut p, scale.as_deref())?;
            if let Some(e) = &p.materials_error {
                eprintln!(
                    "warning: the landscape material could not be read and is left out ({e})"
                );
            }
            if starter_material && p.materials.is_none() {
                p.materials = Some(tir_core::Materials::starter());
            }
            let mut engine = make_engine(cpu);
            // One build per process: the build keeps what it needs, a cache would only hold
            // full-size copies of fields nobody reads again.
            engine.budget_bytes = 0;
            warn_all(tir_cli::hold_frozen(&p, &engine));
            let overrides = set
                .iter()
                .map(|s| parse_override(s))
                .collect::<Result<Vec<_>>>()?;
            let rep = build(
                &p,
                &engine,
                &BuildOptions {
                    res,
                    out,
                    format,
                    overrides,
                    cpu,
                    name,
                    layers: !no_layers,
                    memory_check: !ignore_memory,
                },
                &CancelToken::new(),
            )?;
            println!(
                "built {} ({} nodes, {:.2} s, {})",
                rep.height_path.display(),
                rep.nodes_cooked,
                rep.seconds,
                rep.backend
            );
            println!("sidecar {}", rep.sidecar_path.display());
            if let Some(c) = rep.colour_path {
                println!("colour  {}", c.display());
            }
            for f in &rep.forest_maps {
                println!("forest  {}", f.display());
            }
            if !rep.layers.is_empty() {
                println!("layers  {}", rep.layers.join(", "));
            }
            for w in &rep.warnings {
                eprintln!("warning: {w}");
            }
            println!("notes   {}", rep.cheat_sheet_path.display());
            if let Ok(b) = tir_cli::estimate_build_bytes(&p.graph, &engine, res, !no_layers) {
                println!(
                    "memory  about {:.1} GB estimated",
                    b as f64 / (1u64 << 30) as f64
                );
            }
            println!("python  {}", rep.python_path.display());
        }
        Cmd::Foliage {
            project,
            res,
            density_res,
            out,
            node,
            set,
            cpu,
        } => {
            let p = Project::load(&project)?;
            let mut graph = p.graph.clone();
            let sets = set
                .iter()
                .map(|s| parse_override(s))
                .collect::<Result<Vec<_>>>()?;
            tir_cli::apply_overrides(&mut graph, &tir_nodes::shared_registry(), &sets)?;
            let mut engine = make_engine(cpu);
            engine.budget_bytes = 0; // one build per process, as in `build`
            warn_all(tir_cli::hold_frozen(&p, &engine));
            let rep = tir_cli::foliage::export_foliage(
                &graph,
                &engine,
                p.meta.extent,
                p.dir.as_deref(),
                &tir_cli::foliage::FoliageOptions {
                    res,
                    density_res,
                    out,
                    scatter: node.map(tir_core::NodeId),
                    ue_scale: p.meta.ue.scale,
                    edit_layer: p.meta.ue.edit_layer.clone(),
                },
                &CancelToken::new(),
            )?;
            println!(
                "foliage {} instances in {} layers ({}), {:.2} s",
                rep.instance_count,
                rep.layers.len(),
                rep.layers.join(", "),
                rep.seconds
            );
            println!("manifest  {}", rep.manifest_path.display());
            println!("instances {}", rep.instances_path.display());
            for m in &rep.maps {
                println!("density   {}", m.display());
            }
        }
        Cmd::Push {
            project,
            res,
            layer,
            fit,
            no_layers,
            starter_material,
            scale,
            road_meshes,
            no_foliage,
            landscape,
        } => {
            let mut p = Project::load(&project)?;
            set_scale(&mut p, scale.as_deref())?;
            p.meta.ue.road_meshes |= road_meshes;
            if let Some(e) = &p.materials_error {
                eprintln!(
                    "warning: the landscape material could not be read and is left out ({e})"
                );
            }
            if starter_material && p.materials.is_none() {
                p.materials = Some(tir_core::Materials::starter());
            }
            let mut engine = make_engine(false);
            engine.budget_bytes = 0; // one build per process, as in `build`
            warn_all(tir_cli::hold_frozen(&p, &engine));
            let (node_layer, node_res) =
                unreal_node_settings(&p).unwrap_or_else(|| ("Tir".into(), 1009));
            let layer = layer.unwrap_or(node_layer);
            let res = res.unwrap_or(node_res);
            let rep = push(
                &p,
                &engine,
                res,
                &layer,
                fit,
                !no_layers,
                landscape.as_deref(),
                !no_foliage && tir_cli::send_foliage(&p),
                &CancelToken::new(),
            )?;
            println!(
                "push {} ({}²) written in {:.1} s to {}",
                rep.seq,
                rep.res,
                rep.seconds,
                rep.bridge_dir.display()
            );
            if p.meta.ue.scale != 1.0 {
                println!(
                    "size in Unreal: {}",
                    tir_cli::ue_scale::describe(p.meta.ue.scale, p.meta.extent.size_m[0])
                );
            }
            if !rep.layers.is_empty() {
                println!("material layers: {}", rep.layers.join(", "));
            }
            if !rep.foliage_layers.is_empty() {
                println!(
                    "foliage: {} instances in {}",
                    rep.foliage_instances,
                    rep.foliage_layers.join(", ")
                );
            }
            if !rep.splines.is_empty() {
                println!(
                    "paths as Landscape Splines (guides; the ground's shape comes from Tír): {}",
                    rep.splines.join(", ")
                );
            }
            for w in &rep.warnings {
                eprintln!("warning: {w}");
            }
            println!("in Unreal's Python console once:");
            println!("  {}", tir_ue::console_command(&rep.bridge_dir));
        }
        Cmd::Pull { layer, res } => {
            let dir = tir_ue::bridge_dir(&layer);
            let seq = tir_ue::read_pull_request(&dir)
                .map(|r| r.seq + 1)
                .unwrap_or(1);
            tir_ue::write_pull_request(&dir, seq, res)?;
            println!("pull request {seq} ({res}²) written to {}", dir.display());
        }
        Cmd::PullShow { layer } => {
            let dir = tir_ue::bridge_dir(&layer);
            let f = tir_nodes::unreal::decode_pull(&dir)?;
            let (lo, hi) = f.min_max();
            // Summed in f64: an f32 sum over ~250k heights drifts enough to print below the minimum.
            let mean =
                f.data.iter().map(|&v| f64::from(v)).sum::<f64>() / f.data.len().max(1) as f64;
            println!(
                "landscape {}x{} over {:.0} m, heights {lo:.1}..{hi:.1} m (mean {mean:.1})",
                f.w, f.h, f.extent.size_m[0]
            );
            let side = tir_ue::read_landscape_sidecar(&dir)?;
            let ([x, y, z], _) = side.checked_size_in_unreal()?;
            if let Some(pushed) = side.rescaled_since_push() {
                println!(
                    "sent at {pushed} × real size, then rescaled in Unreal (now {x} × across X, \
                     {y} × across Y, {z} × up); scaled back to real size"
                );
            } else if side.size_in_unreal != 1.0 {
                println!("sent at {x} × real size; scaled back to real size");
            }
            // The editor's warnings about this pull (its ack names the same pull as the sidecar).
            if let Some(ack) = tir_ue::read_pull_ack(&dir).filter(|a| a.seq == side.seq) {
                for w in &ack.warnings {
                    eprintln!("warning: {w}");
                }
            }
        }
        Cmd::Bench { out, cpu, res } => {
            let engine = make_engine(cpu);
            let mut results = serde_json::Map::new();
            for r in tir_learn::all_recipes() {
                let dir = std::env::temp_dir().join(format!("tir-bench-{}", r.slug));
                let _ = std::fs::remove_dir_all(&dir);
                let p = tir_learn::build_recipe(r.slug, &dir)?;
                let node = p.graph.result_node().context("no output")?;
                let mut row = serde_json::Map::new();
                for &rr in &[res, res * 2] {
                    engine.clear_cache();
                    let t = std::time::Instant::now();
                    engine.cook(
                        &p.graph,
                        node,
                        &CookTarget::square(rr, p.meta.extent),
                        &CancelToken::new(),
                        None,
                    )?;
                    row.insert(
                        format!("{rr}"),
                        serde_json::json!(t.elapsed().as_secs_f64()),
                    );
                }
                println!("{:<18} {}", r.slug, serde_json::to_string(&row)?);
                results.insert(r.slug.into(), row.into());
            }
            let doc = serde_json::json!({ "backend": engine.backend.as_ref().map(|b| b.name().to_string()).unwrap_or_else(|| "cpu".into()), "seconds": results });
            std::fs::write(&out, serde_json::to_string_pretty(&doc)?)?;
            println!("wrote {}", out.display());
        }
        Cmd::LessonCheck { project, require } => {
            let checked = lesson_check(&project, require)?;
            if checked.is_empty() {
                println!("This project has no lessons yet.");
            }
            for name in checked {
                println!("ok  {name}");
            }
        }
        Cmd::UeScript { dir } => {
            std::fs::create_dir_all(&dir)?;
            println!("wrote {}", tir_ue::write_python_fallback(&dir)?.display());
        }
        Cmd::Ask {
            project,
            request,
            apply,
            provider,
            model,
            no_look,
            look_out,
            plan_format,
        } => {
            let mut p = Project::load(&project)?;
            let reg = tir_nodes::shared_registry();
            let tir = tir_folder()?;
            let mut settings = tir_ai::AiSettings::load(&tir.join("settings.toml"));
            if let Some(pr) = provider {
                // A mistyped name is an error: it used to mean the local provider, so a run
                // meant for one server quietly went to another.
                settings.provider = match pr.as_str() {
                    "claude" => tir_ai::ProviderKind::Claude,
                    "spark" => tir_ai::ProviderKind::Spark,
                    "local" => tir_ai::ProviderKind::Local,
                    other => {
                        anyhow::bail!("--provider must be local, spark or claude, not {other}")
                    }
                };
            }
            if settings.provider == tir_ai::ProviderKind::Claude
                && let Ok(k) = std::env::var("ANTHROPIC_API_KEY")
                && settings.claude_api_key.is_empty()
            {
                settings.claude_api_key = k;
            }
            if let Some(m) = model {
                match settings.provider {
                    tir_ai::ProviderKind::Local => settings.ollama_model = m,
                    tir_ai::ProviderKind::Claude => settings.claude_model = m,
                    tir_ai::ProviderKind::Spark => settings.spark_plan_model = m,
                }
            }
            if settings.provider == tir_ai::ProviderKind::Local && settings.ollama_model.is_empty()
            {
                let models = tir_ai::ollama_models(&settings.ollama_url)?;
                settings.ollama_model = models
                    .first()
                    .cloned()
                    .context("Ollama has no models; `ollama pull` one first")?;
            }
            eprintln!("asking {}…", tir_ai::provider(&settings).name());
            let history = vec![tir_ai::ChatMessage::user(request)];
            let extent = p.meta.extent.size_m[0];
            // A quick low-resolution cook gives the model the height range it is working in.
            let range = p.graph.output.and_then(|out| {
                let engine = Engine::new(reg.clone());
                engine
                    .cook(
                        &p.graph,
                        out,
                        &CookTarget::square(129, p.meta.extent),
                        &CancelToken::new(),
                        p.dir.as_deref(),
                    )
                    .ok()
                    .and_then(|(v, _)| v.first().and_then(|x| x.field().map(|f| f.min_max())))
            });
            if no_look {
                settings.look = false;
            }
            if let Some(f) = plan_format {
                settings.plan_format = tir_ai::PlanFormat::parse(&f)?;
            }
            let job = tir_ai::Job {
                registry: &reg,
                graph: &p.graph,
                extent_m: extent,
                height_range: range,
                teaching: false,
            };
            let engine = make_engine(false);
            let opts = tir_cli::snapshot::SnapshotOptions::assistant();
            let render = |g: &tir_core::Graph| {
                tir_cli::snapshot::render_png(&engine, g, &p.meta, p.dir.as_deref(), &opts)
            };
            let started = std::time::Instant::now();
            let outcome = tir_ai::ask(&settings, &job, &history, Some(&render))?;
            let (reply, plan) = (outcome.reply, outcome.plan);
            for n in &outcome.notes {
                eprintln!("note: {n}");
            }
            println!("{}", reply.say);
            if let Some(l) = &outcome.look {
                println!("{} [{}]", tir_ai::look::verdict_line(l), l.model);
                if let Some(path) = &look_out {
                    std::fs::write(path, &l.png)?;
                    println!("judged picture: {}", path.display());
                }
            }
            let stages: Vec<String> = outcome
                .timings
                .iter()
                .map(|(s, t)| format!("{s} {t:.1}s"))
                .collect();
            eprintln!(
                "timings: {} (total {:.1}s)",
                stages.join(", "),
                started.elapsed().as_secs_f32()
            );
            for w in &plan.warnings {
                println!("warning: {w}");
            }
            for a in &plan.actions {
                println!("  {}", tir_ai::describe(a));
            }
            if apply {
                tir_cli::apply_assistant_plan(&mut p, plan.actions)?;
                let dir = p.dir.clone().context("project has no directory")?;
                p.save(&dir)?;
                println!("applied and saved {}", dir.display());
            }
        }
        Cmd::AiTest => {
            let tir = tir_folder()?;
            tir_cli::ai::test(&tir_ai::AiSettings::load(&tir.join("settings.toml")))?;
        }
        Cmd::AiProbe { out } => {
            let tir = tir_folder()?;
            tir_cli::ai::probe(&tir_ai::AiSettings::load(&tir.join("settings.toml")), &out)?;
        }
        Cmd::AiBench {
            provider,
            model,
            effort,
            briefs,
            out,
            rescore,
            repeats,
            plan_format,
        } => {
            let tir = tir_folder()?;
            tir_cli::ai_bench::run(
                &tir_ai::AiSettings::load(&tir.join("settings.toml")),
                &tir_cli::ai_bench::Options {
                    provider,
                    model,
                    effort,
                    filter: briefs,
                    out,
                    rescore,
                    repeats,
                    plan_format,
                },
            )?;
        }
        Cmd::AiIndex => {
            let tir = tir_folder()?;
            tir_cli::ai::index(&tir_ai::AiSettings::load(&tir.join("settings.toml")))?;
        }
        Cmd::AiEval { out } => {
            let tir = tir_folder()?;
            tir_cli::ai::eval(&tir_ai::AiSettings::load(&tir.join("settings.toml")), &out)?;
        }
        Cmd::Corpus { out } => {
            let mut lines = Vec::new();
            for e in tir_ai::examples() {
                let edits = tir_ai::edits_for_graph(&e.graph_obj);
                let row = serde_json::json!({
                    "name": e.name,
                    "brief": e.description,
                    "extent_m": e.extent_m,
                    "graph": e.graph,
                    "reply": {"say": format!("Built {}.", e.name), "edits": edits},
                });
                lines.push(row.to_string());
            }
            std::fs::write(&out, lines.join("\n") + "\n")?;
            println!("wrote {} examples to {}", lines.len(), out.display());
        }
        Cmd::Graph { project } => {
            let p = Project::load(&project)?;
            println!(
                "extent {} m, output {:?}",
                p.meta.extent.size_m[0], p.graph.output
            );
            print!("{}", tir_ai::graph_prompt(&p.graph));
        }
        Cmd::Contact {
            out,
            tile,
            columns,
            images,
        } => contact_sheet(&out, tile, columns, &images)?,
        Cmd::Thumbs {
            out,
            quality,
            slugs,
        } => {
            let engine = make_engine(false);
            for (stem, bytes) in tir_cli::thumbs::write_all(&engine, &out, &slugs, quality)? {
                println!("{stem}: {bytes} bytes");
            }
        }
        Cmd::Nodes { full } => {
            let reg = tir_nodes::registry();
            if full {
                print!("{}", tir_ai::library_prompt(&reg));
                return Ok(());
            }
            for s in reg.schemas() {
                println!(
                    "{}{:<18} {:<10} {}",
                    if s.beginner { "★ " } else { "  " },
                    s.type_id,
                    s.family,
                    s.help
                );
            }
        }
    }
    Ok(())
}

/// Print each of `warnings` to stderr.
fn warn_all(warnings: &[String]) {
    for w in warnings {
        eprintln!("warning: {w}");
    }
}

/// Tile PNG files into a grid, each scaled to `tile` pixels wide (nearest neighbour).
fn contact_sheet(out: &Path, tile: u32, columns: u32, images: &[PathBuf]) -> Result<()> {
    let mut tiles: Vec<(u32, u32, Vec<u8>)> = Vec::new();
    for path in images {
        let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path)?));
        let mut reader = decoder.read_info()?;
        let mut buf = vec![0; reader.output_buffer_size().unwrap_or(0)];
        let info = reader.next_frame(&mut buf)?;
        let bpp = info.color_type.samples();
        // Grey and 16-bit files have other pixel sizes: the copy below would read past the end.
        anyhow::ensure!(
            bpp >= 3 && info.bit_depth == png::BitDepth::Eight,
            "{}: only 8-bit colour PNG files can be tiled",
            path.display()
        );
        let (w, h) = (info.width, info.height);
        let th = (tile as u64 * h as u64 / w as u64) as u32;
        let mut px = vec![0u8; (tile * th * 3) as usize];
        for y in 0..th {
            let sy = (y as u64 * h as u64 / th as u64) as usize;
            for x in 0..tile {
                let sx = (x as u64 * w as u64 / tile as u64) as usize;
                let s = (sy * w as usize + sx) * bpp;
                let d = ((y * tile + x) * 3) as usize;
                px[d..d + 3].copy_from_slice(&buf[s..s + 3]);
            }
        }
        tiles.push((tile, th, px));
    }
    let columns = columns.max(1);
    let rows = (tiles.len() as u32).div_ceil(columns);
    let th = tiles.iter().map(|t| t.1).max().unwrap_or(1);
    let (sw, sh) = (tile * columns, th * rows);
    let mut sheet = vec![0u8; (sw * sh * 3) as usize];
    for (i, (tw, h, px)) in tiles.iter().enumerate() {
        let (cx, cy) = ((i as u32 % columns) * tile, (i as u32 / columns) * th);
        for y in 0..*h {
            let s = (y * tw * 3) as usize;
            let d = (((cy + y) * sw + cx) * 3) as usize;
            sheet[d..d + (*tw * 3) as usize].copy_from_slice(&px[s..s + (*tw * 3) as usize]);
        }
    }
    let file = std::fs::File::create(out)?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), sw, sh);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()?.write_image_data(&sheet)?;
    println!("wrote {}", out.display());
    Ok(())
}

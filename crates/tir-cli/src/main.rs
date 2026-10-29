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
    },
    /// Ask the running Unreal editor for its landscape heights (answered through the bridge;
    /// read with an Unreal Landscape In node or `tir pull-show`).
    Pull {
        #[arg(long, default_value = "Tir")]
        layer: String,
        #[arg(long, default_value_t = 1009)]
        res: u32,
    },
    /// Decode the last pulled landscape and print its size and height range.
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
        /// Provider: local | claude. Defaults to the saved assistant settings.
        #[arg(long)]
        provider: Option<String>,
        /// Model name (an Ollama tag or a Claude model id).
        #[arg(long)]
        model: Option<String>,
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
        /// Compass direction the sun shines from (default: the project's view, else 300).
        #[arg(long)]
        sun_az: Option<f32>,
        /// Haze: 0 clear, 1 default, 2 thick (default: the project's view, else 1).
        #[arg(long)]
        haze: Option<f32>,
        #[arg(long)]
        water: Option<f32>,
        #[arg(long)]
        no_colour: bool,
        #[arg(long = "set")]
        set: Vec<String>,
    },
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
            sun_az,
            haze,
            water,
            no_colour,
            set,
        } => {
            let p = Project::load(&project)?;
            let view = &p.meta.view;
            let yaw = yaw.or(view.yaw).unwrap_or(45.0);
            let pitch = pitch.or(view.pitch).unwrap_or(30.0);
            let distance = distance.or(view.distance).unwrap_or(1.1);
            let sun_alt = sun_alt.or(view.sun_altitude).unwrap_or(30.0);
            let sun_az = sun_az.or(view.sun_azimuth).unwrap_or(300.0);
            let haze = haze.or(view.haze).unwrap_or(1.0);
            let engine = make_engine(false);
            let mut graph = p.graph.clone();
            for s in &set {
                let (id, name, v) = parse_override(s)?;
                graph
                    .node_mut(id)
                    .context("override node")?
                    .params
                    .insert(name, v);
            }
            let node = graph.result_node().context("no nodes")?;
            let target = CookTarget::square(res, p.meta.extent);
            let cancel = CancelToken::new();
            let (values, _) = engine.cook(&graph, node, &target, &cancel, p.dir.as_deref())?;
            let field = values
                .first()
                .and_then(|v| v.field())
                .context("no height")?;
            let colour_node = graph.topo_order().into_iter().rev().find(|id| {
                engine
                    .registry
                    .schema(&graph.nodes[id].type_id)
                    .is_some_and(|s| {
                        s.outputs
                            .first()
                            .is_some_and(|o| o.kind == tir_core::DataKind::Colour)
                    })
            });
            let colour = match colour_node {
                Some(cn) if !no_colour => engine
                    .cook(&graph, cn, &target, &cancel, p.dir.as_deref())
                    .ok()
                    .and_then(|(cv, _)| cv.into_iter().next())
                    .and_then(|v| v.colour().cloned()),
                _ => None,
            };
            let gpu = engine
                .backend
                .as_ref()
                .and_then(|b| b.as_any().downcast_ref::<tir_hal::GpuBackend>())
                .context("snapshot needs a GPU")?;
            let (device, queue) = (&gpu.device, &gpu.queue);
            let mut r = tir_viewport::TerrainRenderer::new(
                device,
                tir_viewport::wgpu::TextureFormat::Rgba8Unorm,
            );
            let water_node = graph.topo_order().into_iter().rev().find(|id| {
                engine
                    .registry
                    .schema(&graph.nodes[id].type_id)
                    .is_some_and(|s| s.outputs.iter().any(|o| o.name == "water"))
            });
            let water_field = water_node.and_then(|wn| {
                let schema = engine.registry.schema(&graph.nodes[&wn].type_id)?;
                let pin = schema.outputs.iter().position(|o| o.name == "water")?;
                engine
                    .cook(&graph, wn, &target, &cancel, p.dir.as_deref())
                    .ok()
                    .and_then(|(v, _)| v.into_iter().nth(pin))
                    .and_then(|v| v.field().cloned())
            });
            r.upload(
                device,
                queue,
                field,
                colour.as_deref(),
                None,
                water_field.as_deref(),
            );
            let size = p.meta.extent.size_m[0];
            let (lo, hi) = field.min_max();
            let mut cam = tir_viewport::Camera::for_terrain(size, (lo + hi) * 0.5);
            cam.yaw = yaw.to_radians();
            cam.pitch = pitch.to_radians();
            cam.distance = size * distance;
            let mut settings = tir_viewport::ViewSettings {
                sun_altitude_deg: sun_alt,
                sun_azimuth_deg: sun_az,
                ..Default::default()
            };
            settings.fog *= haze;
            if let Some(b) = biome {
                settings.biome = tir_viewport::Biome::ALL
                    .into_iter()
                    .find(|x| x.label().eq_ignore_ascii_case(&b))
                    .context("unknown biome")?;
            }
            if let Some(w) = water {
                settings.water_level_m = w;
            }
            let img = r.render_to_image(device, queue, width, height, &cam, &settings)?;
            let mut enc = png::Encoder::new(std::fs::File::create(&out)?, width, height);
            enc.set_color(png::ColorType::Rgba);
            enc.write_header()?.write_image_data(&img)?;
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
        } => {
            let p = Project::load(&project)?;
            let engine = make_engine(cpu);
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
            if !rep.layers.is_empty() {
                println!("layers  {}", rep.layers.join(", "));
            }
            println!("notes   {}", rep.cheat_sheet_path.display());
            println!("python  {}", rep.python_path.display());
        }
        Cmd::Push {
            project,
            res,
            layer,
            fit,
            no_layers,
        } => {
            let p = Project::load(&project)?;
            let engine = make_engine(false);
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
                &CancelToken::new(),
            )?;
            println!(
                "push {} ({}²) written in {:.1} s to {}",
                rep.seq,
                rep.res,
                rep.seconds,
                rep.bridge_dir.display()
            );
            if !rep.layers.is_empty() {
                println!("material layers: {}", rep.layers.join(", "));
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
            let mean = f.data.iter().sum::<f32>() / f.data.len().max(1) as f32;
            println!(
                "landscape {}x{} over {:.0} m, heights {lo:.1}..{hi:.1} m (mean {mean:.1})",
                f.w, f.h, f.extent.size_m[0]
            );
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
        } => {
            let mut p = Project::load(&project)?;
            let reg = tir_nodes::shared_registry();
            let home = std::env::var("HOME").map(PathBuf::from).unwrap_or_default();
            let mut settings =
                tir_ai::AiSettings::load(&home.join("Documents").join("Tir").join("settings.toml"));
            if let Some(pr) = provider {
                settings.provider = match pr.as_str() {
                    "claude" => tir_ai::ProviderKind::Claude,
                    _ => tir_ai::ProviderKind::Local,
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
            let history = vec![tir_ai::ChatMessage {
                role: "user".into(),
                content: request,
            }];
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
            let (reply, plan) =
                tir_ai::ask(&settings, &reg, &p.graph, extent, range, false, &history)?;
            println!("{}", reply.say);
            for w in &plan.warnings {
                println!("warning: {w}");
            }
            for a in &plan.actions {
                println!("  {}", tir_ai::describe(a));
            }
            if apply {
                for a in plan.actions {
                    p.history.apply(&mut p.graph, a)?;
                }
                let dir = p.dir.clone().context("project has no directory")?;
                p.save(&dir)?;
                println!("applied and saved {}", dir.display());
            }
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

/// Tile PNG files into a grid, each scaled to `tile` pixels wide (nearest neighbour).
fn contact_sheet(out: &Path, tile: u32, columns: u32, images: &[PathBuf]) -> Result<()> {
    let mut tiles: Vec<(u32, u32, Vec<u8>)> = Vec::new();
    for path in images {
        let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path)?));
        let mut reader = decoder.read_info()?;
        let mut buf = vec![0; reader.output_buffer_size().unwrap_or(0)];
        let info = reader.next_frame(&mut buf)?;
        let bpp = info.color_type.samples();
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

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use std::path::PathBuf;
use tir_cli::{BuildOptions, build, lesson_check, make_engine, parse_override};
use tir_core::{CancelToken, CookTarget};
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
    },
    /// List shipped Recipes.
    Recipes,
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
    LessonCheck { project: PathBuf },
    /// Write the zero-install Unreal Python script to a folder.
    UeScript { dir: PathBuf },
    /// Print the node library.
    Nodes,
}

fn main() -> Result<()> {
    match Cli::parse().cmd {
        Cmd::New { dir, recipe } => {
            if let Some(r) = recipe {
                tir_learn::build_recipe(&r, &dir)?;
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
            println!("notes   {}", rep.cheat_sheet_path.display());
            println!("python  {}", rep.python_path.display());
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
        Cmd::LessonCheck { project } => {
            for name in lesson_check(&project)? {
                println!("ok  {name}");
            }
        }
        Cmd::UeScript { dir } => {
            std::fs::create_dir_all(&dir)?;
            println!("wrote {}", tir_ue::write_python_fallback(&dir)?.display());
        }
        Cmd::Nodes => {
            let reg = tir_nodes::registry();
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

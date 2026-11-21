//! Water consistency check (see `tir_cli::water`): does the drawn water agree with the drawn
//! ground, and do rivers run down valley floors?
//!
//! `cargo run --release -p tir-cli --example water_check -- [--res 1009] [--all] [--cells] <project | scene:slug | recipe:slug>...`
//! (`--cells`: also print where the uphill, sheet and perched cells are, in metres east and south
//! of the map's north-west corner, as `tir snapshot --at` takes them)

use anyhow::Result;
use tir_project::Project;

fn main() -> Result<()> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut res = 1009u32;
    if let Some(k) = args.iter().position(|a| a == "--res") {
        res = args[k + 1].parse()?;
        args.drain(k..k + 2);
    }
    let cells = args.iter().any(|a| a == "--cells");
    args.retain(|a| a != "--cells");
    if args.iter().any(|a| a == "--all") {
        args.retain(|a| a != "--all");
        args.extend(
            tir_learn::all_scenes()
                .iter()
                .map(|s| format!("scene:{}", s.slug)),
        );
        args.extend(
            tir_learn::all_recipes()
                .iter()
                .map(|r| format!("recipe:{}", r.slug)),
        );
    }
    let engine = tir_cli::make_engine(false);
    let tmp = std::env::temp_dir().join("tir-water-check");
    for a in args {
        let p = if let Some(s) = a.strip_prefix("scene:") {
            tir_learn::build_scene(s, &tmp.join(s))?
        } else if let Some(s) = a.strip_prefix("recipe:") {
            tir_learn::build_recipe(s, &tmp.join(s))?
        } else {
            Project::load(std::path::Path::new(&a))?
        };
        if let Some(r) = tir_cli::water::water_check(&engine, &p, res)? {
            println!("{a:<28} {r}");
            if cells {
                let cell = [
                    p.meta.extent.size_m[0] / res as f32,
                    p.meta.extent.size_m[1] / res as f32,
                ];
                for (what, list) in [
                    ("uphill", &r.uphill_cells),
                    ("sheet", &r.sheet_cells),
                    ("perched", &r.perched_cells),
                ] {
                    for &i in list.iter() {
                        let (x, y) = ((i as u32 % res) as f32 + 0.5, (i as u32 / res) as f32 + 0.5);
                        println!("  {what} {:.0},{:.0}", x * cell[0], y * cell[1]);
                    }
                }
            }
        }
    }
    Ok(())
}

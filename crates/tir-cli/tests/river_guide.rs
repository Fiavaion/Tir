//! Rivers led by a Guide mask (Advanced phase 5C). The Drawn River Scene's river keeps to the
//! line drawn as a Path; guides drawn straight up a slope and over a hill give no uphill water;
//! the guided cook is deterministic and agrees between a 505² preview and a 2017² build; the
//! Guide takes only a Mask; with nothing wired, or at strength 0, Rivers is unchanged; and
//! wiring the Guide is one undo step.

use std::sync::Arc;
use tir_core::{
    Action, CancelToken, CookError, CookTarget, Engine, Extent, Field, Graph, GroupId, NodeId,
    PATHS_PARAM, ParamValue, Path, PathList, PathPoint, PinRef, Wire, groups,
};

fn pin(node: NodeId, pin: u16) -> PinRef {
    PinRef { node, pin }
}

fn add(g: &mut Graph, t: &str, params: &[(&str, ParamValue)]) -> NodeId {
    let reg = tir_nodes::registry();
    let mut p = reg.schema(t).unwrap().default_params();
    for (k, v) in params {
        p.insert((*k).into(), v.clone());
    }
    g.add_node(t, p, [0.0, 0.0])
}

fn node_of(g: &Graph, ty: &str) -> NodeId {
    *g.nodes.iter().find(|(_, n)| n.type_id == ty).unwrap().0
}

fn cook(engine: &Engine, g: &Graph, n: NodeId, res: u32, e: Extent, out: usize) -> Arc<Field> {
    let t = CookTarget::square(res, e);
    let (v, _) = engine.cook(g, n, &t, &CancelToken::new(), None).unwrap();
    v[out].field().unwrap().clone()
}

/// River channel cells (the Rivers `rivers` mask at full strength) as world positions.
fn channel(chan: &Field) -> Vec<[f32; 2]> {
    let w = chan.w as usize;
    (0..chan.data.len())
        .filter(|&i| chan.data[i] >= 0.99)
        .map(|i| {
            chan.extent
                .world_at((i % w) as u32, (i / w) as u32, chan.w, chan.h)
        })
        .collect()
}

/// Distance from each sample of `path` (every 50 m) to the nearest river channel cell, over
/// the stretch of the line between its first and last samples within `start_m` of the river:
/// beyond that the line runs where too little land drains for a river yet (its source; a Mask
/// has no direction, so the source may be at either end). Also returns the share of the line
/// that stretch covers.
fn line_to_river(chan: &Field, path: &Path, start_m: f32) -> (Vec<f32>, f32) {
    let cells = channel(chan);
    assert!(!cells.is_empty(), "no river");
    let curve = path.curve();
    let len = curve.last().unwrap().s_m;
    let (mut all, mut s, mut k) = (Vec::new(), 0.0, 0);
    while s <= len {
        while k + 1 < curve.len() && curve[k + 1].s_m < s {
            k += 1;
        }
        let p = curve[k].pos;
        all.push(
            cells
                .iter()
                .map(|c| (c[0] - p[0]).hypot(c[1] - p[1]))
                .fold(f32::INFINITY, f32::min),
        );
        s += 50.0;
    }
    let first = all
        .iter()
        .position(|&d| d <= start_m)
        .expect("no river near the line");
    let last = all.iter().rposition(|&d| d <= start_m).unwrap();
    let covered = (last - first) as f32 / (all.len() - 1).max(1) as f32;
    (all[first..=last].to_vec(), covered)
}

/// The river courses of `rivers` (one cell wide, each cell draining to the next) as a mask.
fn courses(engine: &Engine, g: &Graph, rivers: NodeId, res: u32, e: Extent) -> Field {
    let input = |p: u16| {
        g.input_wire(pin(rivers, p))
            .map(|w| cook(engine, g, w.from.node, res, e, w.from.pin as usize))
    };
    let src = input(0).unwrap();
    let guide = input(1);
    let reg = tir_nodes::registry();
    let params = reg
        .schema("rivers")
        .unwrap()
        .normalise_params(&g.nodes[&rivers].params);
    let r = tir_nodes::simulate::rivers::rivers_with(&src, guide.as_deref(), &params);
    Field {
        data: r
            .course
            .iter()
            .map(|&c| if c { 1.0 } else { 0.0 })
            .collect(),
        ..(*src).clone()
    }
}

fn mean_worst(v: &[f32]) -> (f32, f32) {
    (
        v.iter().sum::<f32>() / v.len().max(1) as f32,
        v.iter().cloned().fold(0.0f32, f32::max),
    )
}

/// Longest run of channel cells along one grid line (rows, columns, diagonals) among the
/// channel cells within `near` metres of `path`: a river that meanders never holds one long.
fn longest_grid_run(chan: &Field, path: &Path, near: f32) -> usize {
    let curve = path.curve();
    let (w, h) = (chan.w as i64, chan.h as i64);
    let on = |x: i64, y: i64| {
        x >= 0 && y >= 0 && x < w && y < h && chan.data[(y * w + x) as usize] >= 0.99 && {
            let p = chan.extent.world_at(x as u32, y as u32, chan.w, chan.h);
            curve
                .iter()
                .any(|c| (c.pos[0] - p[0]).hypot(c.pos[1] - p[1]) <= near)
        }
    };
    let mut best = 0;
    for (dx, dy) in [(1i64, 0i64), (0, 1), (1, 1), (1, -1)] {
        for y in 0..h {
            for x in 0..w {
                if !on(x, y) || on(x - dx, y - dy) {
                    continue;
                }
                let mut n = 0;
                while on(x + n * dx, y + n * dy) {
                    n += 1;
                }
                best = best.max(n as usize);
            }
        }
    }
    best
}

fn drawn_river() -> (tir_project::Project, Vec<Path>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let p = tir_learn::build_scene("drawn-river", &dir.path().join("d.tir")).unwrap();
    let line = &p.graph.nodes[&node_of(&p.graph, "path")];
    let paths = line.params[PATHS_PARAM].paths().unwrap().0.to_vec();
    (p, paths, dir)
}

/// How well a guided river keeps to `path`, at `res`: (share of the line with a river along
/// it, mean and worst distance from the line to the river in metres, longest straight grid
/// run of its course near the line in metres).
fn guided_stats(g: &Graph, rivers: NodeId, path: &Path, res: u32, e: Extent) -> [f32; 4] {
    let engine = tir_cli::make_engine(true);
    let chan = cook(&engine, g, rivers, res, e, 2);
    let (along, covered) = line_to_river(&chan, path, 100.0);
    let (mean, worst) = mean_worst(&along);
    let run = longest_grid_run(&courses(&engine, g, rivers, res, e), path, 300.0);
    [covered, mean, worst, run as f32 * e.size_m[0] / res as f32]
}

/// Bounds for [`guided_stats`] on the Drawn River, whatever its seeds. Over Pattern and path
/// seeds 1–16 at 505 and 1009 the river runs along at least 68% of the line (above that is its
/// source), at most 26 m from it on average and 121 m at worst, and its longest straight run is
/// 515 m at 505 and 387 m at 1009 (where a stretch of the drawn line runs nearly due north,
/// straight down the slope, or crosses a filled flat).
const MIN_COVERED: f32 = 0.65;
const MAX_MEAN_M: f32 = 60.0;
const MAX_WORST_M: f32 = 300.0;
const MAX_RUN_M: f32 = 550.0;

/// The Drawn River with its hills' seed (the Pattern slider) or its path's seed set, measured
/// at each resolution; returns the failures, printing every line.
fn sweep(which: &str, seeds: &[i32], res: &[u32]) -> Vec<String> {
    let (p, paths, _dir) = drawn_river();
    let rivers = node_of(&p.graph, "rivers");
    let node = match which {
        "pattern" => node_of(&p.graph, "fractal_noise"),
        _ => node_of(&p.graph, "path"),
    };
    let mut bad = Vec::new();
    for &seed in seeds {
        let mut g = p.graph.clone();
        g.nodes
            .get_mut(&node)
            .unwrap()
            .params
            .insert("seed".into(), ParamValue::Int(seed));
        for &r in res {
            let [covered, mean, worst, run] = guided_stats(&g, rivers, &paths[0], r, p.meta.extent);
            let line = format!(
                "{which} seed {seed:>2} @{r:>4}: along {:>3.0}%, mean {mean:>3.0} m, worst {worst:>4.0} m, straight run {run:>4.0} m",
                100.0 * covered
            );
            eprintln!("{line}");
            if covered < MIN_COVERED || mean > MAX_MEAN_M || worst > MAX_WORST_M || run > MAX_RUN_M
            {
                bad.push(line);
            }
        }
    }
    bad
}

/// Other Patterns and other path seeds: the river keeps to the line and rules no long straight
/// run. A few seeds here; `every_seed_of_the_drawn_river_follows_its_line` sweeps them all.
#[test]
fn other_seeds_of_the_drawn_river_follow_the_line() {
    let mut bad = sweep("pattern", &[2, 13], &[505]);
    bad.extend(sweep("path", &[11], &[505]));
    bad.extend(sweep("path", &[8], &[1009]));
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// Pattern seeds 1–16 and path seeds 1–16 at 505 and 1009 (a few minutes in release):
/// `cargo test --release -p tir-cli --test river_guide -- --ignored`.
#[test]
#[ignore]
fn every_seed_of_the_drawn_river_follows_its_line() {
    let seeds: Vec<i32> = (1..=16).collect();
    let mut bad = sweep("pattern", &seeds, &[505, 1009]);
    bad.extend(sweep("path", &seeds, &[505, 1009]));
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// The Drawn River Scene: from where enough land drains for a river, the river lies within a
/// few tens of metres of the drawn line on average and never a few hundred metres off it,
/// without straight grid-ruled runs. Unguided, it takes its own course far from the line.
#[test]
fn the_drawn_river_follows_its_line() {
    let (p, paths, _dir) = drawn_river();
    let engine = tir_cli::make_engine(true);
    let rivers = node_of(&p.graph, "rivers");
    let e = p.meta.extent;
    let [covered, mean, worst, run] = guided_stats(&p.graph, rivers, &paths[0], 505, e);
    eprintln!(
        "drawn river: along {:.0}% of the line; line to river mean {mean:.0} m, worst {worst:.0} m; longest straight run {run:.0} m",
        100.0 * covered
    );
    assert!(
        covered >= MIN_COVERED,
        "a river along {:.0}% of the line",
        100.0 * covered
    );
    assert!(
        mean < 50.0 && worst < 250.0,
        "mean {mean:.0} m, worst {worst:.0} m"
    );
    assert!(run <= MAX_RUN_M, "a straight run of {run:.0} m");

    let mut g = p.graph.clone();
    g.disconnect(pin(rivers, 1)).unwrap();
    let free = cook(&engine, &g, rivers, 505, e, 2);
    let (along, _) = line_to_river(&free, &paths[0], f32::INFINITY);
    let (fmean, fworst) = mean_worst(&along);
    eprintln!("unguided: line to river mean {fmean:.0} m, worst {fworst:.0} m");
    assert!(
        fmean > 4.0 * mean,
        "unguided {fmean:.0} m against {mean:.0} m"
    );
}

const SIZE: f32 = 8000.0;

fn line_path(name: &str, pts: &[[f32; 2]]) -> Path {
    Path {
        name: name.into(),
        points: pts.iter().map(|p| PathPoint::new(*p, 60.0, 0.0)).collect(),
    }
}

/// Gentle hills on land rising 400 m towards +x, a Path, and Rivers led by the path's Mask.
fn guided_graph(paths: Vec<Path>) -> (Graph, NodeId, NodeId) {
    let mut g = Graph::new();
    let ramp = add(
        &mut g,
        "slope_ramp",
        &[
            ("rise", ParamValue::Float(400.0)),
            ("angle", ParamValue::Float(0.0)),
        ],
    );
    let hills = add(
        &mut g,
        "fractal_noise",
        &[
            ("height", ParamValue::Float(60.0)),
            ("scale", ParamValue::Float(1800.0)),
            ("seed", ParamValue::Int(4)),
        ],
    );
    let land = add(&mut g, "blend", &[("mode", ParamValue::Enum("add".into()))]);
    let path = add(
        &mut g,
        "path",
        &[
            (PATHS_PARAM, ParamValue::Paths(PathList::new(paths))),
            ("edge_m", ParamValue::Float(120.0)),
        ],
    );
    let rivers = add(
        &mut g,
        "rivers",
        &[
            ("min_area", ParamValue::Float(4.0)),
            ("guide_depth", ParamValue::Float(40.0)),
            ("guide_width", ParamValue::Float(600.0)),
        ],
    );
    g.connect(pin(ramp, 0), pin(land, 0)).unwrap();
    g.connect(pin(hills, 0), pin(land, 1)).unwrap();
    g.connect(pin(land, 0), pin(rivers, 0)).unwrap();
    g.connect(pin(path, 1), pin(rivers, 1)).unwrap();
    g.output = Some(rivers);
    (g, path, rivers)
}

/// Straight up the slope, from the low side to the high side, as a student might draw it.
fn up_the_slope() -> Path {
    line_path(
        "Up the slope",
        &[
            [600.0, 4000.0],
            [3000.0, 4300.0],
            [5200.0, 3800.0],
            [7600.0, 4100.0],
        ],
    )
}

fn project(g: Graph) -> tir_project::Project {
    let mut p = tir_project::Project::new("guided");
    p.meta.extent = Extent::square(SIZE);
    p.graph = g;
    p
}

/// A Mask has no direction, so a guide drawn up a slope leads the river down it: the water
/// runs from the high end of the line to the low end and never climbs (water.rs metrics), and
/// the river lies along the line. A guide drawn across a rise, up one side and down the other,
/// splits at the crest: each side drains away from it, and no water climbs over it.
#[test]
fn a_guide_drawn_up_a_slope_gives_no_uphill_water() {
    let engine = tir_cli::make_engine(true);
    let over = line_path(
        "Over the rise",
        &[
            [1500.0, 600.0],
            [3500.0, 1700.0],
            [4000.0, 3000.0],
            [3600.0, 7400.0],
        ],
    );
    for paths in [vec![up_the_slope()], vec![over]] {
        let name = paths[0].name.clone();
        let (g, _, rivers) = guided_graph(paths.clone());
        let p = project(g.clone());
        let r = tir_cli::water::water_check(&engine, &p, 505)
            .unwrap()
            .unwrap();
        eprintln!("{name}: {r}");
        assert!(r.wet > 500, "{name}: a river forms");
        assert_eq!(r.uphill, 0, "{name}: {r}");
        assert_eq!(r.climbs, 0, "{name}: {r}");
        assert!(r.sheet as f32 <= 0.005 * r.wet as f32, "{name}: {r}");
        if name == "Up the slope" {
            let chan = cook(&engine, &g, rivers, 505, Extent::square(SIZE), 2);
            let (along, covered) = line_to_river(&chan, &paths[0], 100.0);
            let (mean, worst) = mean_worst(&along);
            eprintln!(
                "{name}: river along {:.0}% of the line, mean {mean:.0} m, worst {worst:.0} m",
                100.0 * covered
            );
            // The river starts where 4 km² drains into the valley, a little under half way
            // down; above that the guided valley is dry.
            assert!(covered > 0.4, "{name}: along {:.0}%", 100.0 * covered);
            assert!(
                mean < 50.0 && worst < 200.0,
                "mean {mean:.0} m, worst {worst:.0} m"
            );
            // It runs down the line: the water at the low end lies below the water at the high.
            let water = cook(&engine, &g, rivers, 505, Extent::square(SIZE), 1);
            let at = |x: f32, y: f32| {
                let c = |v: f32| ((v / SIZE * 505.0) as u32).min(504);
                water.get(c(x), c(y))
            };
            // The river's surface near a point: the highest water within 100 m of it.
            let near = |x: f32, y: f32| {
                let mut best = f32::NEG_INFINITY;
                for dy in -6..=6 {
                    for dx in -6..=6 {
                        let (dx, dy) = (dx as f32 * 16.0, dy as f32 * 16.0);
                        if dx.hypot(dy) <= 100.0 {
                            best = best.max(at(x + dx, y + dy));
                        }
                    }
                }
                best
            };
            assert!(near(900.0, 4030.0) < near(2800.0, 4275.0));
        }
    }
}

/// Same graph, same bytes; and the 505² preview and the 2017² build carve the same valley and
/// lay the river along the same line.
#[test]
fn a_guided_river_is_deterministic_and_matches_between_preview_and_build() {
    let engine = tir_cli::make_engine(true);
    let (g, _, rivers) = guided_graph(vec![up_the_slope()]);
    let e = Extent::square(SIZE);
    let a = cook(&engine, &g, rivers, 505, e, 0);
    let b = cook(&tir_cli::make_engine(true), &g, rivers, 505, e, 0);
    assert_eq!(a.data, b.data, "same graph, same bytes");
    let build = cook(&engine, &g, rivers, 2017, e, 0);
    // Heights at the preview's cell centres, read from the build (2017 = 4 × 504 + 1 cells).
    let mut diffs = Vec::new();
    for y in 0..505u32 {
        for x in 0..505u32 {
            let p = e.world_at(x, y, 505, 505);
            let (bx, by) = (
                (p[0] / SIZE * 2017.0 - 0.5).round() as u32,
                (p[1] / SIZE * 2017.0 - 0.5).round() as u32,
            );
            diffs.push((a.get(x, y) - build.get(bx.min(2016), by.min(2016))).abs());
        }
    }
    diffs.sort_by(f32::total_cmp);
    let mean = diffs.iter().sum::<f32>() / diffs.len() as f32;
    let p99 = diffs[diffs.len() * 99 / 100];
    let chan_a = cook(&engine, &g, rivers, 505, e, 2);
    let chan_b = cook(&engine, &g, rivers, 2017, e, 2);
    let (la, _) = line_to_river(&chan_a, &up_the_slope(), 100.0);
    let (lb, _) = line_to_river(&chan_b, &up_the_slope(), 100.0);
    let ((ma, wa), (mb, wb)) = (mean_worst(&la), mean_worst(&lb));
    eprintln!(
        "505 vs 2017: height mean {mean:.2} m, 99th percentile {p99:.2} m; line to river 505 mean {ma:.0} worst {wa:.0}, 2017 mean {mb:.0} worst {wb:.0}"
    );
    assert!(mean < 1.0 && p99 < 8.0, "mean {mean:.2} m, p99 {p99:.2} m");
    assert!(mb < 50.0 && wb < 200.0 && (ma - mb).abs() < 25.0);
}

/// The Guide takes a Mask and nothing else: a Path's Height or Direction wired into it does
/// not cook, a Path's Mask does.
#[test]
fn the_guide_takes_only_a_mask() {
    let engine = tir_cli::make_engine(true);
    let (mut g, path, rivers) = guided_graph(vec![up_the_slope()]);
    let t = CookTarget::square(64, Extent::square(SIZE));
    let schema = tir_nodes::registry().schema("rivers").unwrap().clone();
    let guide = &schema.inputs[1];
    assert!(guide.optional && guide.mask_only);
    use tir_core::DataKind::*;
    assert!(guide.accepts(Mask));
    assert!(!guide.accepts(Height) && !guide.accepts(Direction) && !guide.accepts(Colour));
    assert!(
        engine
            .cook(&g, rivers, &t, &CancelToken::new(), None)
            .is_ok()
    );
    for out in [0u16, 2] {
        g.disconnect(pin(rivers, 1)).unwrap();
        g.connect(pin(path, out), pin(rivers, 1)).unwrap();
        let r = engine.cook(&g, rivers, &t, &CancelToken::new(), None);
        assert!(
            matches!(r, Err(CookError::WrongType(ref n)) if n == "guide"),
            "{r:?}"
        );
    }
}

/// Unwired, or wired at strength 0, Rivers gives exactly what it gave before it had a Guide.
#[test]
fn an_unwired_or_zero_strength_guide_changes_nothing() {
    let engine = tir_cli::make_engine(true);
    let e = Extent::square(SIZE);
    let (g, _, rivers) = guided_graph(vec![up_the_slope()]);
    let mut free = g.clone();
    free.disconnect(pin(rivers, 1)).unwrap();
    let mut zero = g.clone();
    zero.nodes
        .get_mut(&rivers)
        .unwrap()
        .params
        .insert("guide_strength".into(), ParamValue::Float(0.0));
    let wired = cook(&engine, &g, rivers, 257, e, 0);
    for out in 0..4 {
        let a = cook(&engine, &free, rivers, 257, e, out);
        let b = cook(&engine, &zero, rivers, 257, e, out);
        assert_eq!(a.data, b.data, "output {out}");
    }
    assert_ne!(wired.data, cook(&engine, &free, rivers, 257, e, 0).data);
}

/// Guided water must pass the gates tests/water.rs puts on every shipped graph, plus no
/// climbs, and no more perched river than the same graph shows unguided (some shipped Scenes
/// perch 1–2% of their course cells on their own; River Gorge and Alpine Massif do at 505)
/// plus this share of the course cells.
const MORE_PERCHED: f32 = 0.0025;

/// The graph `p` with its Rivers' Guide disconnected.
fn unguided(p: &tir_project::Project) -> tir_project::Project {
    let mut q = p.clone();
    let rivers = node_of(&q.graph, "rivers");
    q.graph.disconnect(pin(rivers, 1)).unwrap();
    q
}

fn gate(name: &str, p: &tir_project::Project, res: u32, bad: &mut Vec<String>) {
    let engine = tir_cli::make_engine(true);
    let r = tir_cli::water::water_check(&engine, p, res)
        .unwrap()
        .unwrap();
    let base = tir_cli::water::water_check(&engine, &unguided(p), res)
        .unwrap()
        .map_or(0.0, |b| b.perched_share());
    eprintln!(
        "{name:<34} @{res:>4}: {r} (unguided perched {:.2}%)",
        100.0 * base
    );
    if r.uphill > 0
        || r.climbs > 0
        || r.sea_above > 0
        || r.sheet as f32 > 0.005 * r.wet as f32
        || r.perched_share() > base + MORE_PERCHED
    {
        bad.push(format!("{name} @{res}: {r}"));
    }
}

/// A stress case: the test land (with a ridge or a crater laid on it) and a guide.
struct Stress {
    name: &'static str,
    rise: f32,
    hills: f32,
    guide: Vec<[f32; 2]>,
    ridge: Option<f32>,
    crater: Option<(f32, f32)>,
    depth: f32,
    width: f32,
}

fn stress_project(s: &Stress) -> tir_project::Project {
    let (mut g, path, rivers) = guided_graph(vec![line_path(s.name, &s.guide)]);
    let land = g.input_wire(pin(rivers, 0)).unwrap().from;
    let ramp = node_of(&g, "slope_ramp");
    g.nodes
        .get_mut(&ramp)
        .unwrap()
        .params
        .insert("rise".into(), ParamValue::Float(s.rise));
    let hills = node_of(&g, "fractal_noise");
    g.nodes
        .get_mut(&hills)
        .unwrap()
        .params
        .insert("height".into(), ParamValue::Float(s.hills));
    let extra = match (s.ridge, s.crater) {
        (Some(h), _) => Some(add(
            &mut g,
            "path",
            &[
                (
                    PATHS_PARAM,
                    ParamValue::Paths(PathList::new(vec![Path {
                        name: "Ridge".into(),
                        points: [[4000.0, 300.0], [4000.0, 7700.0]]
                            .iter()
                            .map(|p| PathPoint::new(*p, 400.0, h))
                            .collect(),
                    }])),
                ),
                ("profile", ParamValue::Enum("Ridge".into())),
                ("edge_m", ParamValue::Float(600.0)),
            ],
        )),
        (_, Some((depth, radius))) => Some(add(
            &mut g,
            "crater",
            &[
                ("depth", ParamValue::Float(depth)),
                ("rim", ParamValue::Float(20.0)),
                ("radius", ParamValue::Float(radius)),
            ],
        )),
        _ => None,
    };
    if let Some(extra) = extra {
        let sum = add(&mut g, "blend", &[("mode", ParamValue::Enum("add".into()))]);
        g.disconnect(pin(rivers, 0)).unwrap();
        g.connect(land, pin(sum, 0)).unwrap();
        g.connect(pin(extra, 0), pin(sum, 1)).unwrap();
        g.connect(pin(sum, 0), pin(rivers, 0)).unwrap();
    }
    let _ = path;
    let n = g.nodes.get_mut(&rivers).unwrap();
    n.params
        .insert("guide_depth".into(), ParamValue::Float(s.depth));
    n.params
        .insert("guide_width".into(), ParamValue::Float(s.width));
    project(g)
}

fn stress_cases() -> Vec<Stress> {
    let across = vec![[600.0, 4000.0], [4000.0, 4100.0], [7600.0, 3900.0]];
    let contour = vec![[4000.0, 600.0], [4000.0, 4000.0], [4000.0, 7400.0]];
    let case = |name, guide: &Vec<[f32; 2]>| Stress {
        name,
        rise: 400.0,
        hills: 60.0,
        guide: guide.clone(),
        ridge: None,
        crater: None,
        depth: 40.0,
        width: 600.0,
    };
    vec![
        Stress {
            ridge: Some(200.0),
            ..case("over a 200 m ridge", &across)
        },
        Stress {
            ridge: Some(200.0),
            depth: 25.0,
            width: 400.0,
            ..case("over a 200 m ridge, defaults", &across)
        },
        case(
            "a loop crossing itself",
            &vec![
                [1000.0, 4000.0],
                [4000.0, 4000.0],
                [5000.0, 5500.0],
                [3500.0, 6500.0],
                [2500.0, 5000.0],
                [4000.0, 3000.0],
                [6500.0, 2500.0],
            ],
        ),
        case(
            "a closed ring",
            &vec![
                [4000.0, 2000.0],
                [6000.0, 4000.0],
                [4000.0, 6000.0],
                [2000.0, 4000.0],
                [4000.0, 2000.0],
            ],
        ),
        case("along the contour", &contour),
        Stress {
            rise: 2500.0,
            depth: 200.0,
            width: 3000.0,
            ..case("along a steep contour, deep, wide", &contour)
        },
        Stress {
            hills: 0.0,
            ..case("along the contour, no hills", &contour)
        },
        case(
            "off the map's edge",
            &vec![[3000.0, 4000.0], [6000.0, 4200.0], [8600.0, 4000.0]],
        ),
        case(
            "along the map's edge",
            &vec![[300.0, 20.0], [4000.0, 30.0], [7700.0, 20.0]],
        ),
        case(
            "corner to corner",
            &vec![[-300.0, -300.0], [8300.0, 8300.0]],
        ),
        Stress {
            crater: Some((200.0, 900.0)),
            ..case("across a 200 m crater", &across)
        },
        Stress {
            crater: Some((200.0, 900.0)),
            depth: 200.0,
            width: 1500.0,
            ..case("across a crater, deep cut", &across)
        },
        Stress {
            depth: 200.0,
            width: 3000.0,
            ..case("up the slope, 200 m deep, 3 km wide", &across)
        },
        Stress {
            depth: 100.0,
            width: 20.0,
            ..case("up the slope, 20 m wide", &across)
        },
    ]
}

/// Guides drawn over ridges, round loops and rings, along contours, off and along the map's
/// edge, across a deep crater, and at the extremes of depth and width: the water passes the
/// gates at 505 and 1009. Across the crater the river runs into it and out through a gorge,
/// as it would without the guide; the cut never leaves a shelf on the crater's wall.
#[test]
fn stressed_guides_keep_the_water_on_the_ground() {
    let mut bad = Vec::new();
    for s in stress_cases() {
        let p = stress_project(&s);
        for res in [505, 1009] {
            gate(s.name, &p, res, &mut bad);
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// Shipped graphs with lakes and real valleys, with a guide wired into their Rivers: Scottish
/// Glen, Alpine Massif, River Gorge and the River Valley Recipe pass the gates at 505 and
/// 1009, shallow and deep cuts.
#[test]
fn guides_on_shipped_landscapes_keep_the_water_on_the_ground() {
    let mut bad = Vec::new();
    for slug in [
        "scottish-glen",
        "alpine-massif",
        "river-gorge",
        "recipe:river-valley",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut p = match slug.strip_prefix("recipe:") {
            Some(r) => tir_learn::build_recipe(r, &dir.path().join("p.tir")).unwrap(),
            None => tir_learn::build_scene(slug, &dir.path().join("p.tir")).unwrap(),
        };
        let rivers = node_of(&p.graph, "rivers");
        let (s, o) = (p.meta.extent.size_m[0], p.meta.extent.origin_m);
        let pts: Vec<[f32; 2]> = [[0.08, 0.5], [0.35, 0.42], [0.6, 0.6], [0.92, 0.5]]
            .iter()
            .map(|q| [o[0] + q[0] * s, o[1] + q[1] * s])
            .collect();
        let path = add(
            &mut p.graph,
            "path",
            &[(
                PATHS_PARAM,
                ParamValue::Paths(PathList::new(vec![line_path("Guide", &pts)])),
            )],
        );
        p.graph.connect(pin(path, 1), pin(rivers, 1)).unwrap();
        for (depth, width) in [(25.0f32, 400.0f32), (100.0, 1200.0)] {
            let n = p.graph.nodes.get_mut(&rivers).unwrap();
            n.params
                .insert("guide_depth".into(), ParamValue::Float(depth));
            n.params
                .insert("guide_width".into(), ParamValue::Float(width));
            for res in [505, 1009] {
                gate(&format!("{slug} {depth:.0} m"), &p, res, &mut bad);
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// Wiring the Guide is one undo step and undoes cleanly; grouping Rivers enters the group by
/// its land, never by the Guide.
#[test]
fn wiring_the_guide_undoes_and_the_group_enters_by_the_land() {
    let (g, path, rivers) = guided_graph(vec![up_the_slope()]);
    let mut p = project(g);
    p.graph.disconnect(pin(rivers, 1)).unwrap();
    let before = p.graph.clone();
    let wire = Wire {
        from: pin(path, 1),
        to: pin(rivers, 1),
    };
    p.history
        .apply(&mut p.graph, Action::Connect { wire })
        .unwrap();
    assert_eq!(p.graph.input_wire(pin(rivers, 1)), Some(wire));
    p.history.undo(&mut p.graph).unwrap();
    assert_eq!(p.graph.wires, before.wires);
    p.history.redo(&mut p.graph).unwrap();
    assert_eq!(p.graph.input_wire(pin(rivers, 1)), Some(wire));

    let reg = tir_nodes::registry();
    groups::group_nodes(&p.graph, &reg, "Water", &[rivers])
        .unwrap()
        .apply(&mut p.graph)
        .unwrap();
    assert_eq!(p.graph.groups[&GroupId(1)].entry, Some(pin(rivers, 0)));
}

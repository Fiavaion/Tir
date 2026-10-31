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

/// The Drawn River Scene: from where enough land drains for a river, the river lies within a
/// few tens of metres of the drawn line on average and never a few hundred metres off it,
/// without straight grid-ruled runs. Unguided, it takes its own course far from the line.
#[test]
fn the_drawn_river_follows_its_line() {
    let (p, paths, _dir) = drawn_river();
    let engine = tir_cli::make_engine(true);
    let rivers = node_of(&p.graph, "rivers");
    let e = p.meta.extent;
    let chan = cook(&engine, &p.graph, rivers, 505, e, 2);
    let (along, covered) = line_to_river(&chan, &paths[0], 100.0);
    let (mean, worst) = mean_worst(&along);
    let run = longest_grid_run(
        &courses(&engine, &p.graph, rivers, 505, e),
        &paths[0],
        300.0,
    );
    eprintln!(
        "drawn river: along {:.0}% of the line; line to river mean {mean:.0} m, worst {worst:.0} m; longest grid run {run} cells",
        100.0 * covered
    );
    assert!(
        covered > 0.8,
        "a river along {:.0}% of the line",
        100.0 * covered
    );
    assert!(
        mean < 50.0 && worst < 250.0,
        "mean {mean:.0} m, worst {worst:.0} m"
    );
    assert!(run < 24, "a straight run of {run} cells");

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
        assert!(r.wet > 1000, "{name}: a river forms");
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
            assert!(covered > 0.8, "{name}: along {:.0}%", 100.0 * covered);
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
            assert!(at(900.0, 4030.0) < at(6000.0, 3900.0));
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

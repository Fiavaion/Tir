use super::*;
use crate::{Core, Mode};
use std::sync::Arc;
use tir_core::{Extent, Group, GroupId};

const RES: u32 = 64;

fn core(dir: &Path) -> Core {
    let mut p = tir_project::Project::new("Bake");
    p.dir = Some(dir.to_path_buf());
    p.meta.build_res = RES;
    p.meta.extent = Extent::square(2000.0);
    Core::new(p, tir_nodes::shared_registry(), Mode::Advanced)
}

fn engine() -> Engine {
    Engine::new(tir_nodes::shared_registry())
}

fn wire(core: &mut Core, from: (NodeId, u16), to: (NodeId, u16)) {
    let before = core.revision;
    core.apply(Action::Connect {
        wire: Wire {
            from: PinRef {
                node: from.0,
                pin: from.1,
            },
            to: PinRef {
                node: to.0,
                pin: to.1,
            },
        },
    });
    assert_ne!(core.revision, before, "{}", core.status);
}

fn cook(project: &tir_project::Project, node: NodeId) -> Arc<Field> {
    let target = CookTarget::square(RES, project.meta.extent);
    let (out, _) = engine()
        .cook_nodes(
            &project.graph,
            &[node],
            &target,
            &CancelToken::new(),
            project.dir.as_deref(),
        )
        .unwrap();
    out[&node][0].field().unwrap().clone()
}

/// The graph as it stands, without the id counter (ids are never given out twice, so undo
/// leaves it where it was).
fn shape(g: &Graph) -> Graph {
    Graph {
        next_id: 0,
        ..g.clone()
    }
}

/// Dome into Remap, Remap the result.
fn dome_remap(core: &mut Core) -> (NodeId, NodeId) {
    let dome = core.add_node("dome", [0.0, 0.0]).unwrap();
    let remap = core.add_node("remap", [260.0, 0.0]).unwrap();
    wire(core, (dome, 0), (remap, 0));
    core.set_param(remap, "high", ParamValue::Float(1234.5));
    (dome, remap)
}

#[test]
fn a_bake_reads_back_within_one_step_and_the_project_cooks_the_same() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = core(dir.path());
    let (_, remap) = dome_remap(&mut core);
    let before = cook(&core.project, remap);
    let baked = cook_and_write(
        &core.project,
        &engine(),
        remap,
        RES,
        dir.path(),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(baked.rel, format!("assets/baked-{}-1.png", remap.0));
    assert!(dir.path().join(&baked.rel).is_file());
    assert_eq!((baked.lo, baked.hi), before.min_max());
    let (step, sculpt) = bake_step(
        &core.project.graph,
        &core.registry,
        remap,
        &baked.rel,
        baked.lo,
        baked.hi,
    )
    .unwrap();
    crate::actions::apply_alone(&mut core, step);
    assert_eq!(core.project.graph.result_node(), Some(sculpt));
    let after = cook(&core.project, sculpt);
    let one_step = (baked.hi - baked.lo) / 65535.0;
    let worst = before
        .data
        .iter()
        .zip(&after.data)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0f32, f32::max);
    assert!(worst <= one_step * 1.01, "{worst} > {one_step}");
    // A second bake of the same node takes the next free name.
    let again = cook_and_write(
        &core.project,
        &engine(),
        remap,
        RES,
        dir.path(),
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(again.rel, format!("assets/baked-{}-2.png", remap.0));
}

#[test]
fn height_wires_and_the_output_move_to_sculpt_other_outputs_stay_and_undo_restores() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = core(dir.path());
    // Image In has a height and a mask output: its height feeds two Remaps, its mask a
    // third's Effect mask.
    let img = core.add_node("image_in", [0.0, 0.0]).unwrap();
    let a = core.add_node("remap", [300.0, 0.0]).unwrap();
    let b = core.add_node("remap", [300.0, 200.0]).unwrap();
    let c = core.add_node("remap", [300.0, 400.0]).unwrap();
    let d = core.add_node("dome", [0.0, 400.0]).unwrap();
    wire(&mut core, (img, 0), (a, 0));
    wire(&mut core, (img, 0), (b, 0));
    wire(&mut core, (d, 0), (c, 0));
    wire(&mut core, (img, 1), (c, 1));
    core.apply(Action::SetOutput {
        old: None,
        new: Some(img),
    });
    let old = shape(&core.project.graph);
    let depth = core.project.history.undo_depth();
    let (step, sculpt) = bake_step(
        &core.project.graph,
        &core.registry,
        img,
        "assets/baked-1-1.png",
        -12.0,
        840.0,
    )
    .unwrap();
    crate::actions::apply_alone(&mut core, step);
    assert_eq!(core.project.history.undo_depth(), depth + 1, "one step");
    let g = &core.project.graph;
    let new_img = NodeId(sculpt.0 - 1);
    let n = &g.nodes[&new_img];
    assert_eq!(n.type_id, "image_in");
    assert_eq!(
        n.params["path"],
        ParamValue::Text("assets/baked-1-1.png".into())
    );
    assert_eq!(n.params["low"], ParamValue::Float(-12.0));
    assert_eq!(n.params["high"], ParamValue::Float(840.0));
    assert_eq!(n.params["placement"], ParamValue::Enum("fit to map".into()));
    assert_eq!(g.nodes[&sculpt].type_id, tir_nodes::sculpt::SCULPT);
    assert!(n.pos[0] > g.nodes[&img].pos[0] && g.nodes[&sculpt].pos[0] > n.pos[0]);
    let from = |to: NodeId, pin: u16| {
        g.wires
            .iter()
            .find(|w| w.to == PinRef { node: to, pin })
            .map(|w| w.from)
    };
    let p = |node, pin| Some(PinRef { node, pin });
    assert_eq!(from(sculpt, 0), p(new_img, 0));
    assert_eq!(from(a, 0), p(sculpt, 0));
    assert_eq!(from(b, 0), p(sculpt, 0));
    assert_eq!(from(c, 1), p(img, 1), "the mask wire stays");
    assert_eq!(from(c, 0), p(d, 0));
    assert!(g.outputs_of(img).all(|w| w.from.pin != 0));
    assert_eq!(g.output, Some(sculpt), "the output moves to Sculpt");
    core.undo();
    assert_eq!(
        shape(&core.project.graph),
        old,
        "undo gives the old graph back"
    );
}

#[test]
fn baking_a_node_that_is_not_the_output_leaves_the_output_where_it_was() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = core(dir.path());
    // A lone Dome first (a sink with a lower id), then Dome into Remap: Remap is the result.
    let lone = core.add_node("dome", [0.0, 600.0]).unwrap();
    let (_, remap) = dome_remap(&mut core);
    assert_eq!(core.project.graph.result_node(), Some(remap));
    let (step, sculpt) = bake_step(
        &core.project.graph,
        &core.registry,
        lone,
        "assets/x.png",
        0.0,
        1.0,
    )
    .unwrap();
    crate::actions::apply_alone(&mut core, step);
    let g = &core.project.graph;
    assert!(g.nodes.contains_key(&sculpt));
    assert_eq!(g.result_node(), Some(remap), "a new end never takes over");
}

#[test]
fn a_node_in_a_group_or_without_a_height_is_not_baked() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = core(dir.path());
    let (dome, remap) = dome_remap(&mut core);
    let select = core.add_node("height_select", [500.0, 0.0]).unwrap();
    wire(&mut core, (remap, 0), (select, 0));
    let reg = core.registry.clone();
    let e = bake_step(&core.project.graph, &reg, select, "a.png", 0.0, 1.0).unwrap_err();
    assert!(e.contains("height output"), "{e}");
    core.apply(Action::CreateGroup {
        group: Group::new(GroupId(1), "Hills", [dome]),
    });
    let e = bake_step(&core.project.graph, &reg, dome, "a.png", 0.0, 1.0).unwrap_err();
    assert!(e.contains("group"), "{e}");
    assert!(bake_step(&core.project.graph, &reg, remap, "a.png", 0.0, 1.0).is_ok());
}

#[test]
fn a_cancelled_bake_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = core(dir.path());
    let (_, remap) = dome_remap(&mut core);
    let cancel = CancelToken::new();
    cancel.cancel();
    let e = cook_and_write(&core.project, &engine(), remap, RES, dir.path(), &cancel).unwrap_err();
    assert_eq!(e, STOPPED);
    // Cancelled after the cook, before the write.
    let f = Field::from_fn(4, 4, Extent::square(10.0), |x, _| x as f32);
    let e = write_baked(dir.path(), &core.registry, remap, &f, &cancel).unwrap_err();
    assert_eq!(e, STOPPED);
    let assets = dir.path().join("assets");
    let written = std::fs::read_dir(&assets).map_or(0, |d| d.count());
    assert_eq!(written, 0, "nothing in {}", assets.display());
}

#[test]
fn a_flat_field_bakes_to_one_height_and_reads_back() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = core(dir.path());
    let (dome, _) = dome_remap(&mut core);
    let flat = Field::from_fn(RES, RES, core.project.meta.extent, |_, _| 250.0);
    let baked = write_baked(dir.path(), &core.registry, dome, &flat, &CancelToken::new()).unwrap();
    assert_eq!((baked.lo, baked.hi), (250.0, 250.0));
    let (step, sculpt) = bake_step(
        &core.project.graph,
        &core.registry,
        dome,
        &baked.rel,
        baked.lo,
        baked.hi,
    )
    .unwrap();
    crate::actions::apply_alone(&mut core, step);
    let img = NodeId(sculpt.0 - 1);
    let n = &core.project.graph.nodes[&img];
    assert_eq!(
        n.params["low"], n.params["high"],
        "Black height = White height"
    );
    let back = cook(&core.project, img);
    assert!(back.data.iter().all(|v| *v == 250.0));
}

/// A baked project saved and opened again builds headless, as `tir build` does (through
/// `tir_cli::build`, the same call the command line makes).
#[test]
fn a_baked_project_builds_headless() {
    let dir = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let mut core = core(dir.path());
    let (_, remap) = dome_remap(&mut core);
    let baked = cook_and_write(
        &core.project,
        &engine(),
        remap,
        RES,
        dir.path(),
        &CancelToken::new(),
    )
    .unwrap();
    let (step, _) = bake_step(
        &core.project.graph,
        &core.registry,
        remap,
        &baked.rel,
        baked.lo,
        baked.hi,
    )
    .unwrap();
    crate::actions::apply_alone(&mut core, step);
    core.project.save(dir.path()).unwrap();
    let project = tir_project::Project::load(dir.path()).unwrap();
    let opts = tir_cli::BuildOptions {
        res: RES,
        out: out.path().to_path_buf(),
        format: "png16".into(),
        overrides: vec![],
        cpu: true,
        name: None,
        layers: true,
        memory_check: false,
    };
    let rep = tir_cli::build(&project, &engine(), &opts, &CancelToken::new()).unwrap();
    assert!(rep.height_path.is_file());
    let side = tir_io::read_sidecar(&rep.sidecar_path).unwrap();
    assert!(
        (side.height_min_m - baked.lo).abs() < 0.5,
        "{}",
        side.height_min_m
    );
    assert!(
        (side.height_max_m - baked.hi).abs() < 0.5,
        "{}",
        side.height_max_m
    );
}

#[test]
fn the_snapshot_sees_settings_and_wires_above_but_not_moves_or_nodes_below() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = core(dir.path());
    let (dome, remap) = dome_remap(&mut core);
    let before = upstream(&core.project, remap);
    core.apply(Action::MoveNode {
        node: dome,
        old: [0.0, 0.0],
        new: [40.0, -90.0],
    });
    let below = core.add_node("terrace", [520.0, 0.0]).unwrap();
    wire(&mut core, (remap, 0), (below, 0));
    assert_eq!(
        upstream(&core.project, remap),
        before,
        "moved, or a node below"
    );
    core.set_param(remap, "high", ParamValue::Float(900.0));
    assert_ne!(
        upstream(&core.project, remap),
        before,
        "a setting of the node"
    );
    core.set_param(remap, "high", ParamValue::Float(1234.5));
    assert_eq!(upstream(&core.project, remap), before);
    core.apply(Action::SetBypass {
        node: dome,
        old: false,
        new: true,
    });
    assert_ne!(
        upstream(&core.project, remap),
        before,
        "a node above bypassed"
    );
}

/// Start a bake of `node` in `app` and wait for its answer, `change` run while it cooks.
fn bake_in_app(app: &mut TirApp, node: NodeId, change: impl FnOnce(&mut TirApp)) {
    let ctx = egui::Context::default();
    start(app, node);
    assert!(app.bake.is_some(), "{}", app.core.status);
    change(app);
    let t = std::time::Instant::now();
    while app.bake.is_some() {
        assert!(t.elapsed().as_secs() < 120, "the bake never finished");
        poll(app, &ctx);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

fn baked_files(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir.join(crate::details::files::ASSETS))
        .map(|d| {
            d.filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.starts_with("baked-"))
                .collect()
        })
        .unwrap_or_default()
}

fn app_with(dir: &Path) -> Option<(TirApp, NodeId)> {
    let mut app = crate::test_support::test_app()?;
    app.core = core(dir);
    let (_, remap) = dome_remap(&mut app.core);
    Some((app, remap))
}

#[test]
fn a_bake_the_graph_above_changed_under_is_dropped() {
    let _one = crate::test_support::one_app_at_a_time();
    let dir = tempfile::tempdir().unwrap();
    let Some((mut app, remap)) = app_with(dir.path()) else {
        return;
    };
    bake_in_app(&mut app, remap, |app| {
        app.core.set_param(remap, "high", ParamValue::Float(800.0));
    });
    assert!(app.core.status.contains("changed"), "{}", app.core.status);
    assert!(baked_files(dir.path()).is_empty());
    assert!(
        !app.core
            .graph()
            .nodes
            .values()
            .any(|n| n.type_id == tir_nodes::sculpt::SCULPT),
        "no Sculpt node was added"
    );
}

#[test]
fn a_bake_follows_the_project_to_the_folder_it_was_saved_into_meanwhile() {
    let _one = crate::test_support::one_app_at_a_time();
    let (old, new) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let Some((mut app, remap)) = app_with(old.path()) else {
        return;
    };
    let to = new.path().to_path_buf();
    bake_in_app(&mut app, remap, |app| app.core.project.dir = Some(to));
    assert!(baked_files(old.path()).is_empty(), "nothing left behind");
    assert_eq!(
        baked_files(new.path()),
        vec![format!("baked-{}-1.png", remap.0)]
    );
    let image = app
        .core
        .graph()
        .nodes
        .values()
        .find(|n| n.type_id == IMAGE_IN)
        .expect("the bake was put into the graph");
    assert_eq!(
        image.params.get("path"),
        Some(&ParamValue::Text(format!("assets/baked-{}-1.png", remap.0)))
    );
}

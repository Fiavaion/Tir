//! A frozen node's result is saved with the project, so `tir build` gives what was frozen,
//! not a fresh cook, after its upstream changed.

use std::path::Path;
use std::process::Command;
use tir_core::{CancelToken, CookTarget, NodeId, ParamValue, Params, PinRef};
use tir_project::Project;

fn tir() -> Command {
    Command::new(env!("CARGO_BIN_EXE_tir"))
}

/// `tir build` at `res` into `out` as EXR (exact numbers); returns the image's bytes and stderr.
fn build(proj: &Path, res: u32, out: &Path) -> (Vec<u8>, String) {
    let o = tir()
        .args([
            "build",
            proj.to_str().unwrap(),
            "--res",
            &res.to_string(),
            "--format",
            "exr",
            "--cpu",
            "--no-layers",
            "--name",
            "t",
            "--out",
            out.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(o.status.success(), "{err}");
    (std::fs::read(out.join("t.exr")).unwrap(), err)
}

fn set_height(p: &mut Project, m: NodeId, h: f32) {
    p.graph
        .node_mut(m)
        .unwrap()
        .params
        .insert("height".into(), ParamValue::Float(h));
}

#[test]
fn a_build_gives_the_saved_frozen_result_not_a_fresh_cook() {
    let tmp = tempfile::tempdir().unwrap();
    let proj = tmp.path().join("frozen.tir");
    let res = 64;
    let mut p = Project::new("Frozen");
    let m = p.graph.add_node("mountain", Params::new(), [0.0, 0.0]);
    let t = p.graph.add_node("terrace", Params::new(), [200.0, 0.0]);
    p.graph
        .connect(PinRef { node: m, pin: 0 }, PinRef { node: t, pin: 0 })
        .unwrap();
    p.graph.output = Some(t);
    set_height(&mut p, m, 1200.0);
    p.save(&proj).unwrap();
    let (frozen_image, _) = build(&proj, res, &tmp.path().join("before"));

    // Frozen, as the app does it: held, then the mountain raised, then saved with its result.
    p.graph.node_mut(t).unwrap().frozen = true;
    let engine = tir_cli::make_engine(true);
    let froze = tir_core::HoldEvent::Frozen(t, tir_core::HoldStep::Edit);
    engine.sync_frozen_after(&p.graph, &[froze]);
    set_height(&mut p, m, 2500.0);
    let target = CookTarget::square(res, p.meta.extent);
    let (results, failed) = engine.held_results(&p.graph, t, &[target], &CancelToken::new(), None);
    assert!(failed.is_empty(), "{failed:?}");
    p.frozen.insert(t, results);
    p.save(&proj).unwrap();

    let (image, err) = build(&proj, res, &tmp.path().join("after"));
    assert!(image == frozen_image, "the build is the frozen result");
    assert!(!err.contains("warning"), "{err}");

    // Unfrozen, the raised mountain shows: the frozen result really was a different one.
    let fresh_dir = tmp.path().join("fresh.tir");
    let mut fresh = Project::load(&proj).unwrap();
    fresh.graph.node_mut(t).unwrap().frozen = false;
    fresh.save(&fresh_dir).unwrap();
    let (fresh_image, _) = build(&fresh_dir, res, &tmp.path().join("fresh"));
    assert!(fresh_image != frozen_image);

    // Another size cooks again and says so, naming the node.
    let (_, err) = build(&proj, 32, &tmp.path().join("small"));
    assert!(
        err.contains(&format!("Terrace (node {}) is frozen", t.0)) && err.contains("32 × 32"),
        "{err}"
    );

    // A damaged saved result: the build still runs, warns, and cooks the node afresh.
    let file = proj.join("frozen").join(format!("{}.bin", t.0));
    let mut bytes = std::fs::read(&file).unwrap();
    bytes.truncate(bytes.len() / 2);
    std::fs::write(&file, bytes).unwrap();
    let (image, err) = build(&proj, res, &tmp.path().join("damaged"));
    assert!(err.contains("could not be used"), "{err}");
    assert!(image == fresh_image, "cooked afresh");
}

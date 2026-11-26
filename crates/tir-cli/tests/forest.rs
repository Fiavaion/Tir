//! Woods as nodes: Surface Colour's Conifers, Broadleaves and Scree outputs feed a Foliage
//! Scatter, a build writes forest maps when the graph plants the woods, and a push sends the
//! scatter's trees and rocks (and nothing without a scatter).

use std::path::{Path, PathBuf};
use tir_cli::foliage::{FOREST_BROADLEAF, FOREST_CONIFER, INSTANCES, MANIFEST};
use tir_core::CancelToken;
use tir_nodes::foliage::FOLIAGE_SCATTER;
use tir_project::Project;

/// A starter Scene copied into `dir` (so nothing is written next to the shipped one).
fn scene(name: &str, dir: &Path) -> (Project, PathBuf) {
    let src = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../scenes")
        .join(format!("{name}.tir"));
    let mut p = Project::load(&src).unwrap();
    let to = dir.join(format!("{name}.tir"));
    p.save(&to).unwrap();
    (Project::load(&to).unwrap(), to)
}

/// The project without its Foliage Scatter nodes, saved over itself.
fn without_scatter(p: &mut Project, at: &Path) {
    let scatters: Vec<_> = p
        .graph
        .nodes
        .values()
        .filter(|n| n.type_id == FOLIAGE_SCATTER)
        .map(|n| n.id)
        .collect();
    assert!(
        !scatters.is_empty(),
        "the Scene ships with a Foliage Scatter"
    );
    for id in scatters {
        p.graph.remove_node(id).unwrap();
    }
    p.save(at).unwrap();
}

fn build(p: &Project, out: &Path) -> tir_cli::BuildReport {
    let engine = tir_cli::make_engine(true);
    tir_cli::build(
        p,
        &engine,
        &tir_cli::BuildOptions {
            res: 65,
            out: out.to_path_buf(),
            format: "png16".into(),
            overrides: vec![],
            cpu: true,
            name: Some("terrain".into()),
            layers: false,
            memory_check: false,
        },
        &CancelToken::new(),
    )
    .unwrap()
}

#[test]
fn a_build_writes_forest_maps_when_the_graph_plants_the_woods() {
    let work = tempfile::tempdir().unwrap();
    let (mut p, at) = scene("rainforest-hills", work.path());
    let out = work.path().join("woods");
    let rep = build(&p, &out);
    let conifer = out.join(FOREST_CONIFER);
    let broadleaf = out.join(FOREST_BROADLEAF);
    assert_eq!(rep.forest_maps, vec![conifer.clone(), broadleaf.clone()]);
    for path in [&conifer, &broadleaf] {
        let m = tir_io::foliage::import_density_png16(path, p.meta.extent).unwrap();
        assert_eq!((m.w, m.h), (65, 65), "the heightmap's size");
        assert!(m.data.iter().all(|v| (0.0..=1.0).contains(v)));
        assert!(
            m.data.iter().any(|v| *v > 0.0),
            "{} is not empty",
            path.display()
        );
    }

    // Without the scatter nothing plants the woods: no maps, and the old ones go.
    without_scatter(&mut p, &at);
    let rep = build(&p, &out);
    assert!(rep.forest_maps.is_empty());
    assert!(
        !conifer.exists() && !broadleaf.exists(),
        "stale maps removed"
    );
}

/// `tir push` of a project into a bridge folder; the push's latest.json.
fn push(project: &Path, bridge: &Path, home: &Path, extra: &[&str]) -> tir_ue::PushManifest {
    let mut args = vec![
        "push",
        project.to_str().unwrap(),
        "--res",
        "129",
        "--layer",
        "Tir",
        "--no-layers",
    ];
    args.extend_from_slice(extra);
    let o = std::process::Command::new(env!("CARGO_BIN_EXE_tir"))
        .args(&args)
        .env("TIR_BRIDGE_DIR", bridge)
        .env("TIR_HOME", home)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    tir_ue::read_latest(&bridge.join("Tir")).unwrap()
}

#[test]
fn a_push_sends_the_trees_and_rocks_the_scatter_plants_from_the_surface_colour() {
    let work = tempfile::tempdir().unwrap();
    let (mut p, dir) = scene("alpine-massif", work.path());
    let bridge = work.path().join("bridge");
    let home = work.path().join("home");
    let tir = bridge.join("Tir");
    let bundle = |m: &tir_ue::PushManifest| {
        let rel = m.foliage.clone().expect("latest.json names the bundle");
        let manifest = tir.join(rel);
        assert!(manifest.ends_with(Path::new("foliage").join(MANIFEST)));
        manifest
    };

    let first = push(&dir, &bridge, &home, &[]);
    let manifest_path = bundle(&first);
    let m = tir_io::foliage::read_manifest(&manifest_path).unwrap();
    assert_eq!(m.height_res, [129, 129]);
    assert_eq!(
        m.layers
            .iter()
            .map(|l| (l.index, l.name.as_str(), l.kind.as_str()))
            .collect::<Vec<_>>(),
        [
            (0, "Conifers", "conifer"),
            (1, "Broadleaves", "broadleaf"),
            (5, "Rocks", "rocks")
        ],
        "named from the Surface Colour outputs feeding the slots"
    );
    let folder = manifest_path.parent().unwrap();
    let instances = tir_io::foliage::read_instances(&folder.join(INSTANCES)).unwrap();
    assert_eq!(m.instances.count as usize, instances.len());
    for l in &m.layers {
        let n = instances.iter().filter(|i| i.layer == l.index).count();
        assert_eq!(l.instance_count as usize, n, "{}", l.name);
        assert!(n > 0, "{} placed", l.name);
    }
    // The pushed build carries the forest maps too.
    let push_dir = tir.join(format!("push-{}", first.seq));
    assert!(push_dir.join(FOREST_CONIFER).exists());

    // The same Scene pushed again places the same plants, byte for byte.
    let bytes = std::fs::read(folder.join(INSTANCES)).unwrap();
    let second = push(&dir, &bridge, &home, &[]);
    assert_ne!(second.seq, first.seq);
    let again = std::fs::read(bundle(&second).parent().unwrap().join(INSTANCES)).unwrap();
    assert!(bytes == again, "the scatter is deterministic");

    // --no-foliage sends the ground only.
    let bare = push(&dir, &bridge, &home, &["--no-foliage"]);
    assert_eq!(bare.foliage, None);
    assert!(
        !tir.join(format!("push-{}", bare.seq))
            .join("foliage")
            .exists()
    );

    // Without a Foliage Scatter there is no foliage to send, and no forest maps.
    without_scatter(&mut p, &dir);
    let ground = push(&dir, &bridge, &home, &[]);
    assert_eq!(ground.foliage, None);
    let ground_dir = tir.join(format!("push-{}", ground.seq));
    assert!(!ground_dir.join("foliage").exists());
    assert!(!ground_dir.join(FOREST_CONIFER).exists());
}

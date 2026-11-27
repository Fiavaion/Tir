//! The whole foliage chain on a small synthetic terrain, built the way a student would wire it:
//! Mountain → Flow / Wetness and a lake (Height Select) → three Foliage Layers (conifer named
//! "Pines", broadleaf, rocks) → Foliage Mix → Foliage Scatter, then `tir foliage`'s export.
//! The bundle reads back to what the nodes cooked.

use tir_core::{CancelToken, CookTarget, Engine, Extent, Graph, NodeId, ParamValue, PinRef};
use tir_nodes::foliage::{FOLIAGE_LAYER, FOLIAGE_MIX, FOLIAGE_SCATTER, preset_params};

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

fn layer(g: &mut Graph, kind: &str, name: &str) -> NodeId {
    let mut set: Vec<(&str, ParamValue)> = preset_params(kind).unwrap();
    set.push(("kind", ParamValue::Enum(kind.into())));
    set.push(("name", ParamValue::Text(name.into())));
    add(g, FOLIAGE_LAYER, &set)
}

const EXTENT: Extent = Extent::square(3000.0);

/// The chain; returns the graph, the Mix and the Scatter.
fn chain(engine: &Engine) -> (Graph, NodeId, NodeId) {
    let mut g = Graph::new();
    // A broad hill whose foot reaches the corners, so the lake fills only the lowest ground.
    let hills = add(
        &mut g,
        "mountain",
        &[
            ("height", ParamValue::Float(1200.0)),
            ("radius", ParamValue::Float(2500.0)),
        ],
    );
    let (v, _) = engine
        .cook(
            &g,
            hills,
            &CookTarget::square(64, EXTENT),
            &CancelToken::new(),
            None,
        )
        .unwrap();
    let (lo, hi) = v[0].field().unwrap().min_max();
    let wet = add(&mut g, "flow_wetness", &[]);
    let lake = add(
        &mut g,
        "height_select",
        &[
            ("min", ParamValue::Float(-5000.0)),
            ("max", ParamValue::Float(lo + 0.03 * (hi - lo))),
            ("softness", ParamValue::Float(5.0)),
        ],
    );
    g.connect(pin(hills, 0), pin(wet, 0)).unwrap();
    g.connect(pin(hills, 0), pin(lake, 0)).unwrap();
    let mix = add(&mut g, FOLIAGE_MIX, &[]);
    for (slot, (kind, name)) in [("conifer", "Pines"), ("broadleaf", ""), ("rocks", "")]
        .into_iter()
        .enumerate()
    {
        let l = layer(&mut g, kind, name);
        g.connect(pin(hills, 0), pin(l, 0)).unwrap();
        g.connect(pin(wet, 0), pin(l, 1)).unwrap();
        g.connect(pin(lake, 0), pin(l, 5)).unwrap();
        g.connect(pin(l, 0), pin(mix, slot as u16)).unwrap();
    }
    let scatter = add(&mut g, FOLIAGE_SCATTER, &[]);
    g.connect(pin(hills, 0), pin(scatter, 0)).unwrap();
    for slot in 0..3u16 {
        g.connect(pin(mix, slot), pin(scatter, slot + 1)).unwrap();
    }
    (g, mix, scatter)
}

fn export(engine: &Engine, g: &Graph, out: &std::path::Path) -> tir_cli::foliage::FoliageReport {
    tir_cli::foliage::export_foliage(
        g,
        engine,
        EXTENT,
        None,
        &tir_cli::foliage::FoliageOptions {
            res: 128,
            density_res: Some(256),
            out: out.to_path_buf(),
            scatter: None,
            ue_scale: 1.0,
            edit_layer: "Tir".into(),
        },
        &CancelToken::new(),
    )
    .unwrap()
}

/// Each slot's kind comes from the Foliage Layer wired into it, through the Mix.
#[test]
fn slot_kinds_follow_the_wired_layers() {
    use tir_nodes::foliage::FoliageKind;
    let engine = tir_cli::make_engine(true);
    let (g, _, scatter) = chain(&engine);
    assert_eq!(
        tir_cli::foliage::slot_kinds(&g, scatter),
        vec![
            Some(FoliageKind::Conifer),
            Some(FoliageKind::Broadleaf),
            Some(FoliageKind::Rocks),
            None,
            None,
            None
        ]
    );
}

#[test]
fn the_foliage_bundle_reads_back_to_what_the_nodes_cooked() {
    let engine = tir_cli::make_engine(true);
    let (g, mix, scatter) = chain(&engine);
    let dir = tempfile::tempdir().unwrap();
    let rep = export(&engine, &g, dir.path());
    let m = tir_io::foliage::read_manifest(&rep.manifest_path).unwrap();
    assert_eq!(m.format_version, 1);
    assert_eq!(m.extent, EXTENT);
    assert_eq!(m.height_res, [128, 128]);
    let names: Vec<(&str, &str)> = m
        .layers
        .iter()
        .map(|l| (l.name.as_str(), l.kind.as_str()))
        .collect();
    assert_eq!(
        names,
        [
            ("Pines", "conifer"),
            ("Broadleaf", "broadleaf"),
            ("Rocks & debris", "rocks")
        ]
    );
    assert_eq!((m.density_maps.width, m.density_maps.height), (256, 256));

    // Each map is the Mix output at 256², to within one 16-bit step.
    let (mixed, _) = engine
        .cook(
            &g,
            mix,
            &CookTarget::square(256, EXTENT),
            &CancelToken::new(),
            None,
        )
        .unwrap();
    for l in &m.layers {
        let back = tir_io::foliage::import_density_png16(&dir.path().join(&l.map), EXTENT).unwrap();
        let cooked = mixed[l.index as usize].field().unwrap();
        let worst = back
            .data
            .iter()
            .zip(&cooked.data)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max);
        assert!(worst <= 1.0 / 65535.0, "{}: {worst}", l.name);
        assert!(cooked.data.iter().any(|&v| v > 0.05), "{} is empty", l.name);
    }

    // The instance file is the scatter of the 128² cook, every layer present, on the ground.
    let list = tir_io::foliage::read_instances(&rep.instances_path).unwrap();
    assert_eq!(list.len() as u64, m.instances.count);
    for l in &m.layers {
        let n = list.iter().filter(|i| i.layer == l.index).count() as u64;
        assert_eq!(n, l.instance_count);
        assert!(n > 0, "{} placed nothing", l.name);
    }
    for i in &list {
        assert!((0.0..3000.0).contains(&i.x_m) && (0.0..3000.0).contains(&i.y_m));
        assert!(i.z_m >= m.height_min_m - 1e-3 && i.z_m <= m.height_max_m + 1e-3);
    }
    let t = CookTarget::square(128, EXTENT);
    let wired = |p: u16| g.input_wire(pin(scatter, p)).unwrap().from;
    let (h, _) = engine
        .cook(&g, wired(0).node, &t, &CancelToken::new(), None)
        .unwrap();
    let (d, _) = engine.cook(&g, mix, &t, &CancelToken::new(), None).unwrap();
    let height = h[0].field().unwrap();
    let densities: Vec<Option<&tir_core::Field>> = (0..6)
        .map(|i| (i < 3).then(|| &**d[i].field().unwrap()))
        .collect();
    let params = tir_nodes::registry()
        .schema(FOLIAGE_SCATTER)
        .unwrap()
        .normalise_params(&g.nodes[&scatter].params);
    let again = tir_nodes::foliage::scatter_from_params(
        height,
        &densities,
        &params,
        EXTENT,
        &CancelToken::new(),
    )
    .unwrap();
    assert_eq!(again, list);
    // The heightmap export's range: the height field's own minimum and maximum.
    let (lo, hi) = height.min_max();
    assert_eq!((m.height_min_m, m.height_max_m), (lo, hi));
    assert!(m.ue.as_ref().unwrap().get("z_scale").is_some());

    // A second export writes the same bytes.
    let dir2 = tempfile::tempdir().unwrap();
    export(&engine, &g, dir2.path());
    for f in std::iter::once(tir_cli::foliage::INSTANCES.to_string())
        .chain(m.layers.iter().map(|l| l.map.clone()))
    {
        assert_eq!(
            std::fs::read(dir.path().join(&f)).unwrap(),
            std::fs::read(dir2.path().join(&f)).unwrap(),
            "{f} differs between exports"
        );
    }
}

#[test]
fn tir_foliage_writes_the_bundle_for_a_saved_project() {
    let engine = tir_cli::make_engine(true);
    let (g, _, _) = chain(&engine);
    let dir = tempfile::tempdir().unwrap();
    let mut p = tir_project::Project::new("Forest");
    p.meta.extent = EXTENT;
    p.graph = g;
    p.save(&dir.path().join("forest")).unwrap();
    let out = dir.path().join("bundle");
    let status = std::process::Command::new(env!("CARGO_BIN_EXE_tir"))
        .args(["foliage", "--cpu", "--res", "64", "--out"])
        .arg(&out)
        .arg(dir.path().join("forest"))
        .status()
        .unwrap();
    assert!(status.success());
    let m = tir_io::foliage::read_manifest(&out.join(tir_cli::foliage::MANIFEST)).unwrap();
    assert_eq!(m.layers.len(), 3);
    assert!(out.join(&m.instances.file).exists());
    assert!(m.layers.iter().all(|l| out.join(&l.map).exists()));
}

/// `tir push` sends the foliage bundle with the height when the graph has a Foliage Scatter, and
/// names it in `latest.json` (an optional manifest entry that the plugin reads).
#[test]
fn push_carries_the_foliage_bundle() {
    let engine = tir_cli::make_engine(true);
    let (g, _, scatter) = chain(&engine);
    let work = tempfile::tempdir().unwrap();
    let mut p = tir_project::Project::new("foliage push");
    p.meta.extent = EXTENT;
    p.graph = g;
    p.graph.output = Some(scatter_height(&p.graph, scatter));
    let dir = work.path().join("p.tir");
    p.save(&dir).unwrap();
    let bridge = work.path().join("bridge");
    let o = std::process::Command::new(env!("CARGO_BIN_EXE_tir"))
        .args([
            "push",
            dir.to_str().unwrap(),
            "--res",
            "129",
            "--layer",
            "Tir",
            "--no-layers",
        ])
        .env("TIR_BRIDGE_DIR", &bridge)
        .env("TIR_HOME", work.path().join("home"))
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(out.contains("foliage:"), "{out}");
    let layer = bridge.join("Tir");
    let m = tir_ue::read_latest(&layer).unwrap();
    let rel = m.foliage.expect("latest.json names the foliage bundle");
    assert_eq!(rel, format!("push-{}/foliage/foliage.json", m.seq));
    let f = tir_io::foliage::read_manifest(&layer.join(&rel)).unwrap();
    assert_eq!(f.height_res, [129, 129], "cooked at the push's size");
    assert_eq!(f.layers.len(), 3);
    assert!(
        layer
            .join(format!("push-{}/foliage/instances.bin", m.seq))
            .exists()
    );
}

/// The node wired into the scatter's height pin (the terrain).
fn scatter_height(g: &Graph, scatter: NodeId) -> NodeId {
    g.input_wire(pin(scatter, 0)).unwrap().from.node
}

/// Foliage can be left out of a push: `tir push --no-foliage`, or the Send to Unreal node's Send
/// foliage unticked. The ground still goes.
#[test]
fn push_leaves_foliage_out_when_asked() {
    let engine = tir_cli::make_engine(true);
    let (g, _, scatter) = chain(&engine);
    let work = tempfile::tempdir().unwrap();
    let mut p = tir_project::Project::new("no foliage");
    p.meta.extent = EXTENT;
    p.graph = g;
    p.graph.output = Some(scatter_height(&p.graph, scatter));
    let dir = work.path().join("p.tir");
    p.save(&dir).unwrap();
    let bridge = work.path().join("bridge");
    let push = |extra: &[&str]| {
        let mut args = vec![
            "push",
            dir.to_str().unwrap(),
            "--res",
            "129",
            "--layer",
            "Tir",
            "--no-layers",
        ];
        args.extend_from_slice(extra);
        let o = std::process::Command::new(env!("CARGO_BIN_EXE_tir"))
            .args(&args)
            .env("TIR_BRIDGE_DIR", &bridge)
            .env("TIR_HOME", work.path().join("home"))
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        tir_ue::read_latest(&bridge.join("Tir")).unwrap()
    };
    let m = push(&["--no-foliage"]);
    assert_eq!(m.foliage, None, "--no-foliage sends the ground only");
    assert!(
        bridge
            .join("Tir")
            .join(format!("push-{}", m.seq))
            .join("terrain.png")
            .exists()
    );

    // The node's Send foliage, unticked, does the same without the flag.
    let reg = tir_nodes::registry();
    let mut params = reg.schema("send_to_unreal").unwrap().default_params();
    assert_eq!(
        params.get("send_foliage"),
        Some(&ParamValue::Bool(true)),
        "on by default"
    );
    params.insert("send_foliage".into(), ParamValue::Bool(false));
    let mut p = tir_project::Project::load(&dir).unwrap();
    p.graph.add_node("send_to_unreal", params, [0.0, 0.0]);
    p.save(&dir).unwrap();
    assert!(!tir_cli::send_foliage(&p));
    assert_eq!(push(&[]).foliage, None, "Send foliage off");
}

#[test]
fn a_huge_foliage_push_says_how_to_reduce_it() {
    let w = tir_cli::foliage_count_warning(tir_cli::FOLIAGE_WARN_INSTANCES + 1);
    assert!(
        w.contains("5000001") && w.contains("spacing") && w.contains("--no-foliage"),
        "{w}"
    );
}

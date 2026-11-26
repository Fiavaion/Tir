//! A project with a landscape material: the build writes one weight-blended paint layer per
//! material layer, the textures by content hash and the sidecar's `material` block (the
//! contract with `tir_import.py`, kept as a sample in docs/spikes/ue-headless), and the preview
//! colour is the layers' mean colours blended by their weights.

use std::path::Path;
use tir_core::{
    Blend, CancelToken, CookTarget, Extent, Graph, LayerMask, MaterialLayer, Materials, NodeId,
    ParamValue, PinRef,
};
use tir_project::Project;

const SAMPLE: &str = "../../docs/spikes/ue-headless/material_sidecar_sample.json";

fn add(g: &mut Graph, t: &str, params: &[(&str, ParamValue)]) -> NodeId {
    let reg = tir_nodes::registry();
    let mut p = reg.schema(t).unwrap().default_params();
    for (k, v) in params {
        p.insert((*k).into(), v.clone());
    }
    g.add_node(t, p, [0.0, 0.0])
}

/// A mountain painted by a Surface Colour node, with a Height Select the material can use.
fn graph() -> (Graph, NodeId) {
    let mut g = Graph::new();
    let m = add(&mut g, "mountain", &[]);
    let c = add(
        &mut g,
        "surface_colour",
        &[("snow_line", ParamValue::Float(900.0))],
    );
    let sel = add(
        &mut g,
        "height_select",
        &[
            ("min", ParamValue::Float(800.0)),
            ("softness", ParamValue::Float(200.0)),
        ],
    );
    let pin = |node, pin| PinRef { node, pin };
    g.connect(pin(m, 0), pin(c, 0)).unwrap();
    g.connect(pin(m, 0), pin(sel, 0)).unwrap();
    g.output = Some(m);
    (g, sel)
}

fn project(dir: &Path) -> Project {
    let mut p = Project::new("Material Sample");
    p.meta.extent = Extent::square(2000.0);
    p.graph = graph().0;
    let mut m = Materials::starter();
    m.layers[1].blend = Blend::Height;
    p.materials = Some(m);
    p.save(dir).unwrap();
    p
}

fn build(p: &Project, out: &Path) -> tir_cli::BuildReport {
    let engine = tir_cli::make_engine(true);
    tir_cli::build(
        p,
        &engine,
        &tir_cli::BuildOptions {
            res: 33,
            out: out.to_path_buf(),
            format: "png16".into(),
            overrides: vec![],
            cpu: true,
            name: Some("terrain".into()),
            layers: true,
            memory_check: false,
        },
        &CancelToken::new(),
    )
    .unwrap()
}

#[test]
fn build_sends_material_layers_textures_and_the_contract_sample() {
    let tmp = tempfile::tempdir().unwrap();
    let proj = tmp.path().join("sample.tir");
    let p = project(&proj);
    let out = tmp.path().join("out");
    let rep = build(&p, &out);
    // The material's layers replace the seven surface layers.
    assert_eq!(rep.layers, vec!["Grass", "Rock", "Snow"]);
    let side = tir_io::read_sidecar(&rep.sidecar_path).unwrap();
    let imp: tir_ue::UeImport = serde_json::from_value(side.ue.clone().unwrap()).unwrap();
    let mat = imp.material.as_ref().unwrap();
    // Contract points the Unreal side relies on: version 1, DirectX normals, sRGB fallback.
    assert_eq!(
        (mat.version, mat.normal_convention.as_str()),
        (1, "directx")
    );
    let lin = tir_cli::materials::fallback(&p.materials.as_ref().unwrap().layers[0], Some(&proj));
    assert!((mat.layers[0].fallback[0] - tir_cli::materials::linear_to_srgb(lin[0])).abs() < 1e-6);
    let blended: Vec<&str> = imp
        .layers
        .iter()
        .filter(|l| l.weight_blend)
        .map(|l| l.name.as_str())
        .collect();
    let names: Vec<&str> = mat.layers.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(blended, names, "every material layer is a paint layer");
    // Weightmaps add up to 255 at every pixel.
    let images: Vec<Vec<u8>> = imp
        .layers
        .iter()
        .map(|l| {
            image::open(out.join(&l.file))
                .unwrap()
                .to_luma8()
                .into_raw()
        })
        .collect();
    for i in 0..images[0].len() {
        let s: u32 = images.iter().map(|b| u32::from(b[i])).sum();
        assert_eq!(s, 255, "pixel {i}");
    }
    // Each texture is in the push folder, named by its content.
    for l in &mat.layers {
        for t in [&l.albedo, &l.normal, &l.roughness].into_iter().flatten() {
            let b = std::fs::read(out.join(t)).unwrap();
            assert_eq!(*t, tir_cli::materials::texture_file_name(&b, t));
        }
    }
    let notes = std::fs::read_to_string(&rep.cheat_sheet_path).unwrap();
    assert!(notes.contains("## Landscape material"), "{notes}");

    // The same build again is byte-identical.
    let again = build(&p, &tmp.path().join("again"));
    assert_eq!(
        std::fs::read(&rep.sidecar_path).unwrap(),
        std::fs::read(&again.sidecar_path).unwrap()
    );

    // The contract sample Unreal's side is written against (TIR_BLESS=1 rewrites it).
    let mut sample = serde_json::to_value(&side).unwrap();
    sample["generator"] = "tir".into();
    let text = serde_json::to_string_pretty(&sample).unwrap() + "\n";
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(SAMPLE);
    if std::env::var_os("TIR_BLESS").is_some() {
        std::fs::write(&path, &text).unwrap();
    }
    assert_eq!(
        std::fs::read_to_string(&path).unwrap_or_default(),
        text,
        "the sidecar contract changed; check it with the Unreal side, then rerun with TIR_BLESS=1"
    );
}

/// "Size in Unreal" changes the landscape transform only: the height image, weightmaps,
/// textures and material are the same bytes, the sidecar gains one `scale` field (tiling stays
/// in real metres), and a real-size push writes no `scale` at all.
#[test]
fn size_in_unreal_changes_only_the_transform() {
    let tmp = tempfile::tempdir().unwrap();
    let proj = tmp.path().join("sized.tir");
    let mut p = project(&proj);
    let real = build(&p, &tmp.path().join("real"));
    p.meta.ue.scale = tir_cli::ue_scale::parse("500m", p.meta.extent.size_m[0]).unwrap();
    assert_eq!(p.meta.ue.scale, 0.25);
    let small = build(&p, &tmp.path().join("small"));
    for (a, b) in std::fs::read_dir(tmp.path().join("real"))
        .unwrap()
        .flatten()
        .map(|e| (e.path(), tmp.path().join("small").join(e.file_name())))
    {
        let ext = a.extension().and_then(|e| e.to_str()).unwrap_or("");
        if ["png", "jpg", "py"].contains(&ext) {
            assert_eq!(
                std::fs::read(&a).unwrap(),
                std::fs::read(&b).unwrap(),
                "{a:?}"
            );
        }
    }
    let read = |r: &tir_cli::BuildReport| -> serde_json::Value {
        serde_json::from_str(&std::fs::read_to_string(&r.sidecar_path).unwrap()).unwrap()
    };
    let (r, mut s) = (read(&real), read(&small));
    assert!(r["ue"].get("scale").is_none(), "real size writes no scale");
    assert_eq!(s["ue"]["scale"], serde_json::json!(0.25));
    s["ue"].as_object_mut().unwrap().remove("scale");
    assert_eq!(r, s, "nothing else in the sidecar changes, tiling included");
    let imp: tir_ue::UeImport = serde_json::from_value(read(&small)["ue"].clone()).unwrap();
    let span = imp.ue_xy_scale() / 100.0 * (imp.layout.vertices - 1) as f32;
    assert!((span - 500.0).abs() < 0.01, "{span}");
    let notes = std::fs::read_to_string(&small.cheat_sheet_path).unwrap();
    assert!(notes.contains("25 % of real size"), "{notes}");
    // An out-of-range factor is refused before anything is cooked.
    p.meta.ue.scale = 0.0;
    let engine = tir_cli::make_engine(true);
    let err = tir_cli::build(
        &p,
        &engine,
        &tir_cli::BuildOptions {
            res: 33,
            out: tmp.path().join("bad"),
            format: "png16".into(),
            overrides: vec![],
            cpu: true,
            name: None,
            layers: true,
            memory_check: false,
        },
        &CancelToken::new(),
    );
    assert!(err.is_err() && !tmp.path().join("bad").exists());
}

/// The extreme sizes `tir build --scale` accepts reach Unreal and are accepted there: a float32
/// 0.01 widens to 0.0099999998 in the JSON, which `tir_import.py`'s `world_meta` must not refuse.
#[test]
fn the_smallest_and_largest_size_in_unreal_are_accepted_by_unreal() {
    let tmp = tempfile::tempdir().unwrap();
    let proj = tmp.path().join("bounds.tir");
    project(&proj);
    let py = tmp.path().join("py");
    tir_ue::write_python_fallback(&py).unwrap();
    let mut sidecars = vec![];
    for (i, scale) in ["0.01", "10"].iter().enumerate() {
        let out = tmp.path().join(format!("out{i}"));
        let run = std::process::Command::new(env!("CARGO_BIN_EXE_tir"))
            .args([
                "build",
                proj.to_str().unwrap(),
                "--res",
                "33",
                "--cpu",
                "--no-layers",
            ])
            .args([
                "--name",
                "terrain",
                "--scale",
                scale,
                "--out",
                out.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        sidecars.push(out.join("terrain.json"));
    }
    let script = r#"
import json, sys
sys.path.insert(0, sys.argv[1])
import tir_import as t
for path, want in zip(sys.argv[2:], (0.01, 10.0)):
    meta = json.load(open(path))
    w = t.world_meta(meta)
    assert abs(w["ue"]["size_in_unreal"] - want) < 1e-6 * want, w["ue"]
    assert abs(w["extent"]["size_m"][0] - 2000.0 * want) < 1e-3 * want, w["extent"]
print("ok")
"#;
    let mut args = vec![py.into_os_string()];
    args.extend(sidecars.into_iter().map(|p| p.into_os_string()));
    if let Some(out) = tir_ue::testing::run_python(script, &args) {
        assert_eq!(out.trim(), "ok");
    }
    // Just outside the range, the CLI refuses before building.
    for bad in ["0.0099", "10.01"] {
        let run = std::process::Command::new(env!("CARGO_BIN_EXE_tir"))
            .args([
                "build",
                proj.to_str().unwrap(),
                "--res",
                "33",
                "--cpu",
                "--scale",
                bad,
            ])
            .args(["--out", tmp.path().join("bad").to_str().unwrap()])
            .output()
            .unwrap();
        assert!(!run.status.success(), "{bad}");
    }
}

#[test]
fn a_missing_texture_leaves_out_only_that_texture() {
    let tmp = tempfile::tempdir().unwrap();
    let proj = tmp.path().join("gone.tir");
    let mut p = project(&proj);
    p.materials.as_mut().unwrap().layers[1].albedo = Some("materials/deleted.png".into());
    let rep = build(&p, &tmp.path().join("out"));
    assert_eq!(rep.layers, vec!["Grass", "Rock", "Snow"]);
    assert_eq!(rep.warnings.len(), 1, "{:?}", rep.warnings);
    assert!(rep.warnings[0].contains("Rock"), "{:?}", rep.warnings);
    let side = tir_io::read_sidecar(&rep.sidecar_path).unwrap();
    let imp: tir_ue::UeImport = serde_json::from_value(side.ue.unwrap()).unwrap();
    let mat = imp.material.unwrap();
    assert_eq!(mat.layers[1].albedo, None);
    assert!(mat.layers[1].normal.is_some() && mat.layers[0].albedo.is_some());
}

#[test]
fn a_project_without_a_material_sends_the_three_starter_layers() {
    let tmp = tempfile::tempdir().unwrap();
    let proj = tmp.path().join("plain.tir");
    let mut p = project(&proj);
    p.materials = None;
    p.save(&proj).unwrap();
    // `project` saved the starter textures; take them away again.
    std::fs::remove_dir_all(proj.join("materials")).unwrap();
    assert!(!proj.join("materials.toml").exists());
    let rep = build(&p, &tmp.path().join("out"));
    assert_eq!(rep.layers, vec!["Grass", "Rock", "Snow"]);
    let side = tir_io::read_sidecar(&rep.sidecar_path).unwrap();
    let imp: tir_ue::UeImport = serde_json::from_value(side.ue.unwrap()).unwrap();
    let mat = imp.material.unwrap();
    assert_eq!(mat.layers.len(), 3);
    // The starter textures come with the app: they are in the push, none is in the project.
    for l in &mat.layers {
        for t in [&l.albedo, &l.normal, &l.roughness] {
            assert!(tmp.path().join("out").join(t.as_ref().unwrap()).exists());
        }
    }
    assert!(
        !proj.join("materials").exists(),
        "nothing written to the project"
    );
    assert!(!proj.join("materials.toml").exists());
}

#[test]
fn a_broken_materials_file_keeps_the_plain_surface_layers() {
    let tmp = tempfile::tempdir().unwrap();
    let proj = tmp.path().join("broken.tir");
    project(&proj);
    std::fs::write(
        proj.join("materials.toml"),
        "layer = 7
",
    )
    .unwrap();
    let p = Project::load(&proj).unwrap();
    assert!(p.materials.is_none() && p.materials_error.is_some());
    let rep = build(&p, &tmp.path().join("out"));
    assert!(rep.layers.contains(&"Soil".to_string()), "{:?}", rep.layers);
    let side = tir_io::read_sidecar(&rep.sidecar_path).unwrap();
    assert!(side.ue.unwrap().get("material").is_none());
}

#[test]
fn height_and_roughness_channel_reach_the_spec_and_the_push_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let proj = tmp.path().join("orm.tir");
    let mut p = project(&proj);
    std::fs::create_dir_all(proj.join("materials")).unwrap();
    let height = image::GrayImage::from_fn(4, 4, |x, y| image::Luma([(x * 40 + y * 10) as u8]));
    height.save(proj.join("materials/rock-height.png")).unwrap();
    {
        let m = p.materials.as_mut().unwrap();
        m.layers[1].height = Some("materials/rock-height.png".into());
        m.layers[1].roughness_channel = tir_core::RoughnessChannel::G;
    }
    p.save(&proj).unwrap();
    // The fields survive the file.
    let text = std::fs::read_to_string(proj.join("materials.toml")).unwrap();
    assert!(text.contains("roughness_channel = \"g\""), "{text}");
    let p = Project::load(&proj).unwrap();
    let out = tmp.path().join("out");
    let rep = build(&p, &out);
    let side = tir_io::read_sidecar(&rep.sidecar_path).unwrap();
    let imp: tir_ue::UeImport = serde_json::from_value(side.ue.unwrap()).unwrap();
    let mat = imp.material.unwrap();
    let rock = &mat.layers[1];
    assert_eq!(rock.roughness_channel, tir_core::RoughnessChannel::G);
    let h = rock.height.as_ref().unwrap();
    let bytes = std::fs::read(out.join(h)).unwrap();
    assert_eq!(*h, tir_cli::materials::texture_file_name(&bytes, h));
    assert!(h.starts_with("tex-") && h.ends_with(".png"));
    // The other layers send neither field.
    assert!(mat.layers[0].height.is_none());
    assert_eq!(
        mat.layers[0].roughness_channel,
        tir_core::RoughnessChannel::R
    );
    let raw: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&rep.sidecar_path).unwrap()).unwrap();
    let layers = &raw["ue"]["material"]["layers"];
    assert!(layers[0].get("height").is_none() && layers[0].get("roughness_channel").is_none());
    assert_eq!(layers[1]["roughness_channel"], "g");
}

#[test]
fn preview_colour_is_the_weighted_mean_colours() {
    let (g, sel) = graph();
    let mut m = Materials {
        layers: vec![MaterialLayer::starter("Grass", &[], 4.0), {
            let mut l = MaterialLayer::starter("Snow", &[], 6.0);
            l.mask = LayerMask::Node { node: sel, pin: 0 };
            l.tint = [0.5, 0.8, 1.0];
            l
        }],
    };
    m.layers[0].tint = [1.0, 0.9, 0.7];
    let engine = tir_cli::make_engine(true);
    let target = CookTarget::square(24, Extent::square(2000.0));
    let token = CancelToken::new();
    let (h, _) = engine
        .cook(&g, g.output.unwrap(), &target, &token, None)
        .unwrap();
    let h = h[0].field().unwrap();
    let (mask, _) = engine.cook(&g, sel, &target, &token, None).unwrap();
    let mask = mask[0].field().unwrap();
    let pv =
        tir_cli::materials::preview(&g, &engine, &m, None, h, &target, &token, None, true).unwrap();
    let col = |i: usize| {
        let f = tir_cli::materials::fallback(&m.layers[i], None);
        [0, 1, 2].map(|k| f[k] * m.layers[i].tint[k])
    };
    let (c0, c1) = (col(0), col(1));
    assert!(mask.data.iter().any(|&v| v > 0.5) && mask.data.iter().any(|&v| v < 0.5));
    for (i, px) in pv.colour.data.iter().enumerate() {
        let w1 = mask.data[i].clamp(0.0, 1.0);
        for k in 0..3 {
            let want = (1.0 - w1) * c0[k] + w1 * c1[k];
            assert!((px[k] - want).abs() < 1e-4, "pixel {i}: {px:?}");
        }
        assert!((pv.weights[1].data[i] - w1).abs() < 1e-6);
    }
}

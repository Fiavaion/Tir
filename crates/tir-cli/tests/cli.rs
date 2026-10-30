use std::path::Path;
use std::process::Command;

fn tir() -> Command {
    Command::new(env!("CARGO_BIN_EXE_tir"))
}

fn sha(p: &Path) -> u64 {
    let b = std::fs::read(p).unwrap();
    tir_core::hash::fnv64(&b)
}

#[test]
fn new_build_twice_is_byte_identical_and_lessons_check() {
    let tmp = tempfile::tempdir().unwrap();
    let proj = tmp.path().join("hills.tir");
    let st = tir()
        .args(["new", proj.to_str().unwrap(), "--recipe", "rolling-hills"])
        .status()
        .unwrap();
    assert!(st.success());
    assert!(proj.join("graph.toml").exists());

    for out in ["a", "b"] {
        let o = tir()
            .args([
                "build",
                proj.to_str().unwrap(),
                "--res",
                "128",
                "--out",
                tmp.path().join(out).to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    }
    let a = tmp.path().join("a").join("rolling-hills.png");
    let b = tmp.path().join("b").join("rolling-hills.png");
    assert!(a.exists() && b.exists());
    assert_eq!(sha(&a), sha(&b), "two builds differ");
    let side = tir_io::read_sidecar(&tmp.path().join("a").join("rolling-hills.json")).unwrap();
    assert_eq!((side.width, side.height), (128, 128));
    let ue = side.ue.unwrap();
    assert!(ue.get("z_scale").is_some());
    assert!(
        tmp.path()
            .join("a")
            .join("rolling-hills.unreal-import.md")
            .exists()
    );
    assert!(tmp.path().join("a").join("tir_import.py").exists());
    assert!(
        tmp.path()
            .join("a")
            .join("rolling-hills.colour.png")
            .exists()
    );

    let o = tir()
        .args(["lesson-check", proj.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(String::from_utf8_lossy(&o.stdout).lines().count(), 3);

    // CPU and GPU builds agree closely.
    let o = tir()
        .args([
            "build",
            proj.to_str().unwrap(),
            "--res",
            "128",
            "--cpu",
            "--out",
            tmp.path().join("c").to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(o.status.success());
    let sa = tir_io::read_sidecar(&tmp.path().join("a").join("rolling-hills.json")).unwrap();
    let sc = tir_io::read_sidecar(&tmp.path().join("c").join("rolling-hills.json")).unwrap();
    assert!(
        (sa.height_max_m - sc.height_max_m).abs() < 2.0,
        "gpu {} vs cpu {}",
        sa.height_max_m,
        sc.height_max_m
    );
}

#[test]
fn overrides_change_the_output() {
    let tmp = tempfile::tempdir().unwrap();
    let proj = tmp.path().join("m.tir");
    assert!(
        tir()
            .args(["new", proj.to_str().unwrap(), "--recipe", "desert-mesas"])
            .status()
            .unwrap()
            .success()
    );
    let o = tir()
        .args([
            "build",
            proj.to_str().unwrap(),
            "--res",
            "64",
            "--out",
            tmp.path().join("o").to_str().unwrap(),
            "--set",
            "4.top=1200",
            "--set",
            "4.floor=900",
        ])
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let s = tir_io::read_sidecar(&tmp.path().join("o").join("desert-mesas.json")).unwrap();
    // A 1200 m plateau top instead of the Recipe's 420 m.
    assert!(s.height_max_m > 900.0, "{}", s.height_max_m);
}

#[test]
fn lesson_check_passes_a_scene_and_is_friendly_on_a_project_without_lessons() {
    let tmp = tempfile::tempdir().unwrap();
    let scene = tmp.path().join("massif.tir");
    let st = tir()
        .args(["new", scene.to_str().unwrap(), "--scene", "alpine-massif"])
        .status()
        .unwrap();
    assert!(st.success());
    let o = tir()
        .args(["lesson-check", scene.to_str().unwrap(), "--require"])
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(
        String::from_utf8_lossy(&o.stdout).trim(),
        "ok  01-lesson.toml"
    );

    let empty = tmp.path().join("empty.tir");
    let st = tir()
        .args(["new", empty.to_str().unwrap()])
        .status()
        .unwrap();
    assert!(st.success());
    let o = tir()
        .args(["lesson-check", empty.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(
        String::from_utf8_lossy(&o.stdout).trim(),
        "This project has no lessons yet."
    );
    let o = tir()
        .args(["lesson-check", empty.to_str().unwrap(), "--require"])
        .output()
        .unwrap();
    assert!(!o.status.success());
}

#[test]
fn snapshot_draws_the_material_textured_and_deterministically() {
    let tmp = tempfile::tempdir().unwrap();
    let proj = tmp.path().join("hills.tir");
    let st = tir()
        .args(["new", proj.to_str().unwrap(), "--recipe", "rolling-hills"])
        .status()
        .unwrap();
    assert!(st.success());
    let shot = |name: &str, extra: &[&str]| {
        let out = tmp.path().join(name);
        let mut args = vec![
            "snapshot",
            proj.to_str().unwrap(),
            "--res",
            "128",
            "--width",
            "160",
            "--height",
            "100",
            "--distance",
            "0.05",
            "--out",
            out.to_str().unwrap(),
        ];
        args.extend_from_slice(extra);
        let o = tir().args(&args).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        std::fs::read(out).unwrap()
    };
    // Without a material the textures switch changes nothing.
    let plain = shot("plain.png", &[]);
    assert_eq!(plain, shot("plain-flat.png", &["--no-textures"]));
    // The starter material: textured twice is byte-identical, mean colours differ.
    let toml = tir_project::materials_to_toml(&tir_core::Materials::starter()).unwrap();
    std::fs::write(proj.join("materials.toml"), toml).unwrap();
    let a = shot("a.png", &[]);
    assert_eq!(a, shot("b.png", &[]));
    let flat = shot("flat.png", &["--no-textures"]);
    assert_ne!(a, flat);
    assert_ne!(a, plain);
}

#[test]
fn snapshot_draws_without_a_material_it_cannot_preview() {
    let tmp = tempfile::tempdir().unwrap();
    let proj = tmp.path().join("hills.tir");
    assert!(
        tir()
            .args(["new", proj.to_str().unwrap(), "--recipe", "rolling-hills"])
            .status()
            .unwrap()
            .success()
    );
    // The second layer's mask is a picture node whose file is missing, so cooking the
    // material's masks fails.
    let mut graph = std::fs::read_to_string(proj.join("graph.toml")).unwrap();
    graph.push_str(
        "\n[[nodes]]\nid = 9000\ntype = \"image_in\"\npos = [0.0, 0.0]\n\n[nodes.params]\npath = \"missing.png\"\n",
    );
    std::fs::write(proj.join("graph.toml"), graph).unwrap();
    std::fs::write(
        proj.join("materials.toml"),
        "[[layer]]\nname = \"Grass\"\n\n[[layer]]\nname = \"Moss\"\nmask = { node = 9000, pin = 0 }\n",
    )
    .unwrap();
    let out = tmp.path().join("shot.png");
    let o = tir()
        .args([
            "snapshot",
            proj.to_str().unwrap(),
            "--res",
            "64",
            "--width",
            "80",
            "--height",
            "50",
            "--out",
            out.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(o.status.success(), "{err}");
    assert!(out.exists());
    assert!(
        err.contains("the material could not be previewed"),
        "no warning: {err}"
    );
}

//! A landscape pushed to Unreal at a "Size in Unreal" below 1 comes back at real size when it is
//! pulled (owner decision 31 Oct 2026). The editor is played by this test: it holds what a fitted
//! import of the push leaves in Unreal (`tir_import.world_meta` + `fit_landscape`) and answers the
//! pull as `tir_bridge.export_landscape` does, with the size the bridge recorded on the landscape
//! (checked against a stub editor in tir-ue's `tests/tir_bridge_stub.py`, and for real by
//! `scripts/ue-bridge-test.sh`).

use std::path::Path;
use std::process::Command;
use tir_io::{HeightRange, Sidecar};
use tir_ue::UeImport;

fn tir(args: &[&str], bridge: &Path, home: &Path) -> String {
    let o = Command::new(env!("CARGO_BIN_EXE_tir"))
        .args(args)
        .env("TIR_BRIDGE_DIR", bridge)
        .env("HOME", home)
        // Windows ignores HOME; TIR_HOME keeps the sandbox there too.
        .env("TIR_HOME", home.join("Documents").join("Tir"))
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "tir {args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout).into_owned()
}

/// Write `<bridge>/pull/landscape.exr` + `landscape.json` for a landscape holding `real`
/// (metres, at real size) after a fitted import of a push at size `s` (`None`: a bridge that
/// records no size), then the actor scaled by `rescale` (X, Y, Z) in Unreal.
fn answer_pull(
    dir: &Path,
    real: &tir_core::Field,
    imp: &UeImport,
    s: Option<f32>,
    rescale: [f32; 3],
) {
    use exr::prelude::*;
    let size = s.unwrap_or(1.0);
    // What the push left in Unreal: everything `size` times real, across and up.
    let z_cm = imp.ue_location_z_cm();
    let scale_z = imp.ue_z_scale();
    let raw: Vec<u16> = real
        .data
        .iter()
        .map(|h| (32768.0 + (h * size * 100.0 - z_cm) / scale_z * 128.0).round() as u16)
        .collect();
    let out = dir.join("pull");
    std::fs::create_dir_all(&out).unwrap();
    let w = real.w as usize;
    let channels = SpecificChannels::build()
        .with_channel("R")
        .with_channel("G")
        .with_pixel_fn(|p: Vec2<usize>| {
            let v = raw[p.y() * w + p.x()];
            ((v >> 8) as f32 / 255.0, (v & 0xff) as f32 / 255.0)
        });
    let mut image = Image::from_channels((w, real.h as usize), channels);
    image.layer_data.encoding.compression = Compression::Uncompressed;
    image.write().to_file(out.join("landscape.exr")).unwrap();
    // The rescale keeps the raw heights and the actor's location: Unreal stretches the heights
    // about the actor's Z and the extent with the scale.
    let [rx, ry, rz] = rescale;
    let e = real.extent;
    let mut side = serde_json::json!({
        "generator": "unreal-landscape", "format": "exr-rg16", "width": real.w, "height": real.h,
        // Where the landscape sits in the level is Unreal's business; it is scaled back too.
        "extent": {"origin_m": [-300.0, 120.0],
                   "size_m": [e.size_m[0] * size * rx, e.size_m[1] * size * ry]},
        "z_cm": z_cm, "scale_z": scale_z * rz, "xy_scale": imp.ue_xy_scale() * rx,
        "landscape": "Landscape", "seq": 1, "layers": ["Tir"],
    });
    if let Some(s) = s {
        // As tir_bridge.py reports it: the pushed factor times the rescale since.
        side["size_in_unreal"] = serde_json::json!(s * rx);
        side["size_in_unreal_axes"] = serde_json::json!([s * rx, s * ry, s * rz]);
        side["pushed_size_in_unreal"] = serde_json::json!(s);
    }
    std::fs::write(out.join("landscape.json"), side.to_string()).unwrap();
}

/// A fitted push of the rolling-hills recipe through a bridge under `tmp`, with `extra` push
/// arguments: the bridge, the home folder, the layer's folder, the terrain as pushed (at real
/// size) and the push's import settings.
struct Pushed {
    bridge: std::path::PathBuf,
    home: std::path::PathBuf,
    dir: std::path::PathBuf,
    real: tir_core::Field,
    imp: UeImport,
}

fn push_hills(tmp: &Path, extra: &[&str]) -> Pushed {
    let (bridge, home) = (tmp.join("Bridge"), tmp.join("home"));
    std::fs::create_dir_all(&home).unwrap();
    let proj = tmp.join("hills.tir");
    let p = proj.to_str().unwrap();
    tir(&["new", p, "--recipe", "rolling-hills"], &bridge, &home);
    let mut args = vec![
        "push",
        p,
        "--res",
        "505",
        "--layer",
        "Tir",
        "--fit",
        "--no-layers",
    ];
    args.extend_from_slice(extra);
    let said = tir(&args, &bridge, &home);
    if !extra.is_empty() {
        assert!(said.contains("size in Unreal"), "{said}");
    }
    // The terrain as pushed, at real size.
    let dir = bridge.join("Tir");
    let latest = tir_ue::read_latest(&dir).unwrap();
    let sidecar: Sidecar =
        serde_json::from_str(&std::fs::read_to_string(dir.join(&latest.sidecar)).unwrap()).unwrap();
    let imp: UeImport = serde_json::from_value(sidecar.ue.clone().unwrap()).unwrap();
    let range = HeightRange {
        lo_m: sidecar.height_min_m,
        hi_m: sidecar.height_max_m,
    };
    let (real, _) = tir_io::import_png(&dir.join(&latest.png), range, sidecar.extent).unwrap();
    let (lo, hi) = real.min_max();
    assert!(hi - lo > 50.0, "a terrain with relief: {lo}..{hi}");
    Pushed {
        bridge,
        home,
        dir,
        real,
        imp,
    }
}

/// The largest height difference between `f` and `real`, in metres.
fn worst_diff(f: &tir_core::Field, real: &tir_core::Field) -> f32 {
    f.data
        .iter()
        .zip(&real.data)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0f32, f32::max)
}

#[test]
fn a_landscape_pushed_at_a_quarter_size_pulls_back_at_real_size() {
    let tmp = tempfile::tempdir().unwrap();
    let Pushed {
        bridge,
        home,
        dir,
        real,
        imp,
    } = push_hills(tmp.path(), &["--scale", "0.25"]);
    assert_eq!(imp.scale, 0.25);

    // Unreal answers the pull with its quarter-size landscape and the recorded size.
    answer_pull(&dir, &real, &imp, Some(0.25), [1.0; 3]);
    let back = tir_nodes::unreal::decode_pull(&dir).unwrap();
    assert_eq!((back.w, back.h), (real.w, real.h));
    for k in 0..2 {
        assert!(
            (back.extent.size_m[k] - real.extent.size_m[k]).abs() < 0.01,
            "real-size extent: {:?} against {:?}",
            back.extent,
            real.extent
        );
    }
    assert_eq!(back.extent.origin_m, [-1200.0, 480.0]);
    // Within one 16-bit step of Unreal's landscape, at real size (a few millimetres).
    let step_m = imp.z_scale / 128.0 / 100.0;
    let worst = |f: &tir_core::Field| worst_diff(f, &real);
    assert!(
        worst(&back) <= step_m + 1e-3,
        "heights within {step_m} m: worst {}",
        worst(&back)
    );
    let shown = tir(&["pull-show", "--layer", "Tir"], &bridge, &home);
    assert!(
        shown.contains(&format!("over {:.0} m", real.extent.size_m[0])),
        "{shown}"
    );
    assert!(shown.contains("scaled back to real size"), "{shown}");

    // The student then scales the landscape 4 times across and 2 times up in Unreal: the pull
    // still comes back at real size, and pull-show says the landscape was rescaled.
    answer_pull(&dir, &real, &imp, Some(0.25), [4.0, 4.0, 2.0]);
    let rescaled = tir_nodes::unreal::decode_pull(&dir).unwrap();
    for k in 0..2 {
        assert!(
            (rescaled.extent.size_m[k] - real.extent.size_m[k]).abs() < 0.01,
            "{:?}",
            rescaled.extent
        );
    }
    assert!(
        worst(&rescaled) <= step_m + 1e-3,
        "heights after a rescale: worst {}",
        worst(&rescaled)
    );
    let shown = tir(&["pull-show", "--layer", "Tir"], &bridge, &home);
    assert!(
        shown.contains("rescaled in Unreal") && shown.contains("sent at 0.25"),
        "{shown}"
    );
    // The editor's ack for this pull warns that Tír's height patch no longer lines up: pull-show
    // passes it on. An ack for another pull is not this pull's business.
    let warned = |ack_seq: u64| {
        std::fs::write(
            dir.join("pull-ack.json"),
            serde_json::json!({"seq": ack_seq, "ok": true, "message": "exported", "res": 505,
                "warnings": ["The landscape was rescaled in Unreal after sending; send again."]})
            .to_string(),
        )
        .unwrap();
        let o = Command::new(env!("CARGO_BIN_EXE_tir"))
            .args(["pull-show", "--layer", "Tir"])
            .env("TIR_BRIDGE_DIR", &bridge)
            .env("HOME", &home)
            .output()
            .unwrap();
        assert!(o.status.success());
        String::from_utf8_lossy(&o.stderr).into_owned()
    };
    let err = warned(1);
    assert!(
        err.contains("warning: The landscape was rescaled in Unreal after sending; send again."),
        "{err}"
    );
    assert!(!warned(2).contains("warning:"));
    std::fs::remove_file(dir.join("pull-ack.json")).unwrap();

    // A real-size landscape, or one from a bridge before the size was recorded, is read as is.
    answer_pull(&dir, &real, &imp, None, [1.0; 3]);
    let same = tir_nodes::unreal::decode_pull(&dir).unwrap();
    assert!((same.extent.size_m[0] - real.extent.size_m[0]).abs() < 0.01);
    let shown = tir(&["pull-show", "--layer", "Tir"], &bridge, &home);
    assert!(!shown.contains("scaled back"), "{shown}");

    // A size Tír never sends is refused rather than guessed at.
    let side = dir.join("pull").join("landscape.json");
    let mut j: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&side).unwrap()).unwrap();
    j["size_in_unreal"] = serde_json::json!(0.0);
    std::fs::write(&side, j.to_string()).unwrap();
    let err = tir_nodes::unreal::decode_pull(&dir).unwrap_err();
    assert!(err.to_string().contains("size_in_unreal"), "{err}");
}

/// A real-size push is recorded on the landscape too (31 Oct review): the student pushes at 1×,
/// scales the landscape 2 times across and 4 times up in Unreal, and the pull still comes back at
/// real size.
#[test]
fn a_real_size_push_rescaled_in_unreal_pulls_back_at_real_size() {
    let tmp = tempfile::tempdir().unwrap();
    let Pushed {
        bridge,
        home,
        dir,
        real,
        imp,
    } = push_hills(tmp.path(), &[]);
    assert_eq!(imp.scale, 1.0);
    let step_m = imp.z_scale / 128.0 / 100.0;

    // As tir_bridge.py answers: the 1× push recorded, times the rescale since.
    answer_pull(&dir, &real, &imp, Some(1.0), [2.0, 2.0, 4.0]);
    let back = tir_nodes::unreal::decode_pull(&dir).unwrap();
    for k in 0..2 {
        assert!(
            (back.extent.size_m[k] - real.extent.size_m[k]).abs() < 0.01,
            "real-size extent: {:?} against {:?}",
            back.extent,
            real.extent
        );
    }
    assert!(
        worst_diff(&back, &real) <= step_m + 1e-3,
        "heights after a rescale: worst {}",
        worst_diff(&back, &real)
    );
    let shown = tir(&["pull-show", "--layer", "Tir"], &bridge, &home);
    assert!(
        shown.contains("rescaled in Unreal") && shown.contains("sent at 1 "),
        "{shown}"
    );

    // Not rescaled: read as is, and nothing is said about scaling.
    answer_pull(&dir, &real, &imp, Some(1.0), [1.0; 3]);
    let same = tir_nodes::unreal::decode_pull(&dir).unwrap();
    assert!((same.extent.size_m[0] - real.extent.size_m[0]).abs() < 0.01);
    assert!(worst_diff(&same, &real) <= step_m + 1e-3);
    let shown = tir(&["pull-show", "--layer", "Tir"], &bridge, &home);
    assert!(!shown.contains("scaled back"), "{shown}");
}

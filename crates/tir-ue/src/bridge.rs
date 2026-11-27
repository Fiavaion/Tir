//! The file bridge between Tír and a running Unreal editor (PRD §7.5, fallback (b), made live).
//!
//! Tír writes each push into `<bridge>/push-<seq>/` (height PNG16, sidecar, colour) and then
//! replaces `<bridge>/latest.json` atomically. Inside Unreal, `tir_bridge.py` polls that file
//! from the editor tick, imports a new sequence number onto the Tír edit layer through a
//! `LandscapeTexturePatch`, and answers with `<bridge>/ack.json`. Nothing is compiled and
//! nothing but files crosses between the two programs.
//!
//! The wire format (every field, who writes it, how it is versioned) is in
//! `docs/ue/bridge-protocol.md`; any other reader of these files (a C++ plugin, say) follows that
//! document. [`PROTOCOL_VERSION`] changes only when a field is added, removed or changes meaning.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Version of the manifest and ack files. 1 is the original, unversioned format (no `version`
/// field); 2 added `version` and the optional `landscape` target. A reader accepts any version
/// it knows and refuses a newer one with a message, so an old editor script never half-reads a
/// new push.
pub const PROTOCOL_VERSION: u32 = 2;

/// What Tír wrote last. The UE side acts when `seq` changes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PushManifest {
    /// [`PROTOCOL_VERSION`] when written; 0 when read from a manifest older than versioning.
    #[serde(default)]
    pub version: u32,
    pub seq: u64,
    /// Folder of this push, relative to the bridge folder.
    pub dir: String,
    pub png: String,
    pub sidecar: String,
    pub layer: String,
    /// Move and scale the landscape so it spans the terrain's extent and height range
    /// (an explicit choice: it changes the student's landscape transform).
    pub fit: bool,
    pub project: String,
    /// Seconds since the Unix epoch.
    pub time: u64,
    /// Paint layers sent with this push (their files are listed in the sidecar).
    #[serde(default)]
    pub paint_layers: Vec<String>,
    /// The Landscape actor to write to, by actor name or label. Absent: the editor uses the one
    /// landscape in the level, and with several it uses the first and warns.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub landscape: Option<String>,
    /// The push's foliage bundle (`foliage.json`, `docs/foliage/format.md`), relative to the
    /// bridge folder like `sidecar`. Absent: the project has no Foliage Scatter. Optional, so
    /// readers that do not know it (`tir_bridge.py`) ignore it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foliage: Option<String>,
}

/// What Unreal answered.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Ack {
    pub seq: u64,
    pub ok: bool,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub layers: Vec<String>,
    /// Paint layers the editor applied to the landscape (material layers).
    #[serde(default)]
    pub paint_layers: Vec<String>,
    /// Drawn paths the editor made as Landscape Splines (their names).
    #[serde(default)]
    pub splines: Vec<String>,
    /// Foliage layers the editor placed (absent from editors that do not import foliage).
    #[serde(default)]
    pub foliage: Vec<String>,
    /// Name of the Landscape actor the push went to (and the next pull reads from).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub landscape: Option<String>,
    #[serde(default)]
    pub time: u64,
}

/// Ask the editor for its current landscape heights.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PullRequest {
    pub seq: u64,
    /// Vertices per side of the export.
    pub res: u32,
    pub time: u64,
}

/// The editor's answer to a pull; the files are in `<bridge>/pull/`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PullAck {
    pub seq: u64,
    pub ok: bool,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub res: u32,
    #[serde(default)]
    pub time: u64,
    /// Things the student should know about the pulled landscape (e.g. it was rescaled in Unreal after the
    /// push). Absent in acks from older bridges.
    #[serde(default)]
    pub warnings: Vec<String>,
}

/// Sidecar the editor writes next to `landscape.exr`: Unreal's own R/G 16-bit height encoding
/// plus the actor transform, so Tír can decode metres. Extent and transform are Unreal's own,
/// at the landscape's size in Unreal; [`LandscapeSidecar::size_in_unreal`] brings them back to
/// real size.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LandscapeSidecar {
    pub width: u32,
    pub height: u32,
    pub extent: tir_core::Extent,
    pub z_cm: f32,
    pub scale_z: f32,
    pub xy_scale: f32,
    #[serde(default)]
    pub landscape: String,
    #[serde(default)]
    pub seq: u64,
    #[serde(default)]
    pub layers: Vec<String>,
    /// "Size in Unreal" of the landscape across X (1 m in Tír is this many metres in Unreal):
    /// the factor of the last push the bridge imported, which it records on the landscape actor
    /// (`tir_bridge.py`), times any rescale of the actor since. 1 for a real-size push, a
    /// landscape Tír never pushed to, and sidecars from bridges before it was recorded.
    #[serde(default = "crate::real_size")]
    pub size_in_unreal: f32,
    /// The same on each axis (X, Y, Z), for a landscape rescaled unevenly after the push.
    /// Absent: `size_in_unreal` on every axis.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_in_unreal_axes: Option<[f32; 3]>,
    /// The factor the last push was sent at. Absent: `size_in_unreal`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pushed_size_in_unreal: Option<f32>,
}

/// Size factors accepted from the editor: the factors Tír sends (0.01 to 10) times a rescale
/// of the actor in Unreal of up to 1000 either way.
const SIZE_IN_UNREAL: std::ops::RangeInclusive<f32> = 1e-5..=1e4;

impl LandscapeSidecar {
    /// The landscape's size in Unreal on each axis (X, Y, Z) and the factor it was pushed at,
    /// refused when a factor is not one Tír could have caused (the file is written by the
    /// editor, so it is checked, not trusted).
    pub fn checked_size_in_unreal(&self) -> Result<([f32; 3], f32)> {
        let axes = self.size_in_unreal_axes.unwrap_or([self.size_in_unreal; 3]);
        let pushed = self.pushed_size_in_unreal.unwrap_or(self.size_in_unreal);
        for s in axes.into_iter().chain([pushed]) {
            anyhow::ensure!(
                s.is_finite() && SIZE_IN_UNREAL.contains(&s),
                "landscape.json: size_in_unreal {s} is not a size Tír sends"
            );
        }
        Ok((axes, pushed))
    }

    /// The factor the last push was sent at, when the landscape has been rescaled in Unreal
    /// since (its size now differs from it on some axis).
    pub fn rescaled_since_push(&self) -> Option<f32> {
        let pushed = self.pushed_size_in_unreal.unwrap_or(self.size_in_unreal);
        let axes = self.size_in_unreal_axes.unwrap_or([self.size_in_unreal; 3]);
        axes.iter().any(|a| *a != pushed).then_some(pushed)
    }
}

/// Unreal stores landscape height as a 16-bit value split over R (high byte) and G (low
/// byte), 0..1 each; 32768 is the actor's Z and 128 steps are one unit of Z scale (cm).
pub fn decode_ue_height_m(r: f32, g: f32, side: &LandscapeSidecar) -> f32 {
    let raw = r * 255.0 * 256.0 + g * 255.0;
    (side.z_cm + (raw - 32768.0) / 128.0 * side.scale_z) / 100.0
}

pub fn write_pull_request(dir: &Path, seq: u64, res: u32) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let req = PullRequest {
        seq,
        res,
        time: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0),
    };
    let tmp = dir.join("pull.json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(&req)?)?;
    std::fs::rename(&tmp, dir.join("pull.json"))?;
    Ok(())
}

pub fn read_pull_request(dir: &Path) -> Option<PullRequest> {
    serde_json::from_str(&std::fs::read_to_string(dir.join("pull.json")).ok()?).ok()
}

pub fn read_pull_ack(dir: &Path) -> Option<PullAck> {
    serde_json::from_str(&std::fs::read_to_string(dir.join("pull-ack.json")).ok()?).ok()
}

/// The sequence number for the next pull request: past both the last request and the editor's
/// last answer, so a damaged `pull.json` cannot start again at 1 and have the answer ignored.
pub fn next_pull_seq(dir: &Path) -> u64 {
    let asked = read_pull_request(dir).map_or(0, |r| r.seq);
    let answered = read_pull_ack(dir).map_or(0, |a| a.seq);
    asked.max(answered) + 1
}

pub fn read_landscape_sidecar(dir: &Path) -> Result<LandscapeSidecar> {
    let p = dir.join("pull").join("landscape.json");
    let s = std::fs::read_to_string(&p).with_context(|| format!("reading {}", p.display()))?;
    serde_json::from_str(&s).context("landscape.json")
}

pub const BRIDGE_SCRIPT: &str = include_str!("tir_bridge.py");

#[cfg(not(test))]
fn default_bridge_root() -> PathBuf {
    tir_core::folders::tir_dir()
        .unwrap_or_else(|| std::env::temp_dir().join("Documents").join("Tir"))
        .join("Bridge")
}

/// This crate's tests never reach the owner's bridge folder.
#[cfg(test)]
fn default_bridge_root() -> PathBuf {
    std::env::temp_dir()
        .join(format!("tir-ue-tests-{}", std::process::id()))
        .join("Bridge")
}

/// `~/Documents/Tir/Bridge/<layer>` (or `$TIR_BRIDGE_DIR/<layer>` for tests).
pub fn bridge_dir(layer: &str) -> PathBuf {
    // Set but empty means not set: an empty root would put the bridge in the working folder.
    let root = std::env::var_os("TIR_BRIDGE_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(default_bridge_root);
    bridge_dir_in(&root, layer)
}

/// The layer's folder under the bridge folder `root`.
pub fn bridge_dir_in(root: &Path, layer: &str) -> PathBuf {
    let slug: String = layer
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect();
    root.join(if slug.is_empty() { "Tir".into() } else { slug })
}

pub fn read_latest(dir: &Path) -> Option<PushManifest> {
    let s = std::fs::read_to_string(dir.join("latest.json")).ok()?;
    serde_json::from_str(&s).ok()
}

/// The next push number: one past the highest of `latest.json`, the `push-<n>` folders and the
/// last ack, so a missing or unreadable `latest.json` never reuses a number the editor has
/// already acked.
pub fn next_seq(dir: &Path) -> u64 {
    let latest = read_latest(dir).map(|m| m.seq).unwrap_or(0);
    let folders = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            e.file_name()
                .to_string_lossy()
                .strip_prefix("push-")?
                .parse::<u64>()
                .ok()
        })
        .max()
        .unwrap_or(0);
    let acked = read_ack(dir).map(|a| a.seq).unwrap_or(0);
    latest.max(folders).max(acked).saturating_add(1)
}

/// A path inside the bridge folder as the manifest writes it: relative, with `/` separators on
/// every system, so the editor side (and a plugin) read one form.
pub fn manifest_path(dir: &Path, p: &Path) -> String {
    p.strip_prefix(dir)
        .unwrap_or(p)
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

/// Replace `latest.json` in one step so the watcher never sees a half-written file.
pub fn write_latest(dir: &Path, m: &PushManifest) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join("latest.json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(m)?)
        .with_context(|| format!("writing {}", tmp.display()))?;
    std::fs::rename(&tmp, dir.join("latest.json"))?;
    Ok(())
}

pub fn read_ack(dir: &Path) -> Option<Ack> {
    let s = std::fs::read_to_string(dir.join("ack.json")).ok()?;
    serde_json::from_str(&s).ok()
}

/// Write both Unreal-side scripts next to the pushes, so the student only has to point the
/// editor at one folder.
pub fn write_bridge_scripts(dir: &Path) -> Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    super::write_python_fallback(dir)?;
    let p = dir.join("tir_bridge.py");
    std::fs::write(&p, BRIDGE_SCRIPT).with_context(|| format!("writing {}", p.display()))?;
    Ok(p)
}

/// Keep the newest `keep` push folders; older pushes are deleted.
pub fn prune_pushes(dir: &Path, keep: usize) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut pushes: Vec<(u64, PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let seq: u64 = name.strip_prefix("push-")?.parse().ok()?;
            Some((seq, e.path()))
        })
        .collect();
    pushes.sort_by_key(|(s, _)| std::cmp::Reverse(*s));
    for (_, p) in pushes.into_iter().skip(keep) {
        let _ = std::fs::remove_dir_all(p);
    }
}

/// The one line to paste into Unreal's Python console.
pub fn console_command(dir: &Path) -> String {
    format!(
        "import sys; sys.path.insert(0, r\"{}\"); import tir_bridge; tir_bridge.start()",
        dir.display()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_round_trip_and_sequence() {
        let d = std::env::temp_dir().join(format!("tir-bridge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        assert_eq!(next_seq(&d), 1);
        let m = PushManifest {
            version: PROTOCOL_VERSION,
            seq: 1,
            dir: "push-1".into(),
            png: "push-1/terrain.png".into(),
            sidecar: "push-1/terrain.json".into(),
            layer: "Tir".into(),
            fit: false,
            project: "x".into(),
            time: 0,
            paint_layers: vec!["Grass".into()],
            landscape: Some("Landscape_2".into()),
            foliage: Some("push-1/foliage/foliage.json".into()),
        };
        write_latest(&d, &m).unwrap();
        assert_eq!(read_latest(&d).unwrap(), m);
        assert_eq!(next_seq(&d), 2);
        assert!(!d.join("latest.json.tmp").exists());
        for s in [1u64, 2, 3, 4] {
            std::fs::create_dir_all(d.join(format!("push-{s}"))).unwrap();
        }
        prune_pushes(&d, 2);
        assert!(!d.join("push-1").exists() && !d.join("push-2").exists());
        assert!(d.join("push-3").exists() && d.join("push-4").exists());
        std::fs::write(
            d.join("ack.json"),
            r#"{"seq": 1, "ok": true, "message": "m", "warnings": ["w"], "layers": ["a"], "paint_layers": ["Grass", "Rock"], "splines": ["Tír road"]}"#,
        )
        .unwrap();
        let a = read_ack(&d).unwrap();
        assert!(a.ok && a.seq == 1 && a.warnings == vec!["w"]);
        assert_eq!(a.paint_layers, vec!["Grass", "Rock"]);
        assert_eq!(a.splines, vec!["Tír road"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A manifest from before versioning and landscape targets still reads.
    #[test]
    fn old_manifests_and_acks_still_read() {
        let d = std::env::temp_dir().join(format!("tir-bridge-old-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(
            d.join("latest.json"),
            r#"{"seq": 5, "dir": "push-5", "png": "push-5/terrain.png", "sidecar": "push-5/terrain.json", "layer": "Tir", "fit": true, "project": "p", "time": 9}"#,
        )
        .unwrap();
        let m = read_latest(&d).unwrap();
        assert_eq!((m.version, m.landscape.clone(), m.seq), (0, None, 5));
        std::fs::write(d.join("ack.json"), r#"{"seq": 5, "ok": true}"#).unwrap();
        assert_eq!(read_ack(&d).unwrap().landscape, None);
        // A missing target is not written.
        let json = serde_json::to_string(&m).unwrap();
        assert!(!json.contains("landscape"), "{json}");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// An unreadable `pull.json` must not reset the pull sequence to 1.
    #[test]
    fn next_pull_seq_survives_a_damaged_request() {
        let d = std::env::temp_dir().join(format!("tir-bridge-pull-seq-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        assert_eq!(next_pull_seq(&d), 1);
        write_pull_request(&d, 4, 1009).unwrap();
        assert_eq!(next_pull_seq(&d), 5);
        std::fs::write(d.join("pull-ack.json"), r#"{"seq": 4, "ok": true}"#).unwrap();
        std::fs::write(d.join("pull.json"), "{ not json").unwrap();
        assert_eq!(next_pull_seq(&d), 5);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// An unreadable `latest.json` must not reset the sequence to 1.
    #[test]
    fn next_seq_survives_a_damaged_latest() {
        let d = std::env::temp_dir().join(format!("tir-bridge-seq-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("push-7")).unwrap();
        std::fs::create_dir_all(d.join("push-9")).unwrap();
        std::fs::write(d.join("latest.json"), "{ not json").unwrap();
        assert_eq!(next_seq(&d), 10);
        std::fs::write(d.join("ack.json"), r#"{"seq": 12, "ok": true}"#).unwrap();
        assert_eq!(next_seq(&d), 13);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn manifest_paths_use_forward_slashes() {
        let dir = Path::new("bridge").join("Tir");
        let p = dir.join("push-3").join("terrain.png");
        assert_eq!(manifest_path(&dir, &p), "push-3/terrain.png");
    }

    #[test]
    fn pull_ack_warnings_parse_with_and_without_the_field() {
        let d = std::env::temp_dir().join(format!("tir-pull-ack-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        // An older bridge writes no warnings.
        std::fs::write(
            d.join("pull-ack.json"),
            r#"{"seq": 2, "ok": true, "message": "exported", "res": 505, "time": 1}"#,
        )
        .unwrap();
        let a = read_pull_ack(&d).unwrap();
        assert!(a.ok && a.seq == 2 && a.warnings.is_empty(), "{a:?}");
        std::fs::write(
            d.join("pull-ack.json"),
            r#"{"seq": 3, "ok": true, "message": "exported", "res": 505, "warnings": ["rescaled; send again"], "time": 1}"#,
        )
        .unwrap();
        let a = read_pull_ack(&d).unwrap();
        assert_eq!(a.warnings, vec!["rescaled; send again"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn pull_round_trip_and_decoding() {
        let d = std::env::temp_dir().join(format!("tir-pull-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        write_pull_request(&d, 3, 505).unwrap();
        let r = read_pull_request(&d).unwrap();
        assert_eq!((r.seq, r.res), (3, 505));
        let side = LandscapeSidecar {
            width: 4,
            height: 4,
            extent: tir_core::Extent::square(100.0),
            z_cm: 41243.67,
            scale_z: 43.2056,
            xy_scale: 1190.0,
            landscape: "L".into(),
            seq: 3,
            layers: vec![],
            size_in_unreal: 1.0,
            size_in_unreal_axes: None,
            pushed_size_in_unreal: None,
        };
        // raw 32768 is the actor's Z; one Z-scale unit is 128 raw steps.
        let mid = decode_ue_height_m(128.0 / 255.0, 0.0, &side);
        assert!((mid - 412.4367).abs() < 0.01, "{mid}");
        let up = decode_ue_height_m(128.0 / 255.0, 128.0 / 255.0, &side);
        assert!((up - (412.4367 + 43.2056 / 100.0)).abs() < 0.01, "{up}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn scripts_and_names() {
        assert!(BRIDGE_SCRIPT.contains("register_slate_post_tick_callback"));
        assert!(BRIDGE_SCRIPT.contains("process_once"));
        assert!(BRIDGE_SCRIPT.contains("process_pull"));
        assert!(bridge_dir("Tir").ends_with("Tir"));
        assert!(bridge_dir("my layer").ends_with("my-layer"));
        if std::env::var_os("TIR_BRIDGE_DIR").is_none() {
            assert!(
                bridge_dir("Tir").starts_with(std::env::temp_dir()),
                "tests never use the owner's bridge folder"
            );
        }
        let d = std::env::temp_dir().join(format!("tir-bridge-s-{}", std::process::id()));
        let p = write_bridge_scripts(&d).unwrap();
        assert!(p.exists() && d.join("tir_import.py").exists());
        assert!(console_command(&d).contains("tir_bridge.start()"));
        // Both scripts must at least parse as Python when an interpreter is around.
        if let Some(py) = crate::testing::python3() {
            let out = std::process::Command::new(py)
                .args(["-m", "py_compile"])
                .arg(&p)
                .arg(d.join("tir_import.py"))
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        let _ = std::fs::remove_dir_all(&d);
    }
}

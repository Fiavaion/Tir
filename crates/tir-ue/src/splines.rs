//! Drawn paths as Unreal Landscape Splines (docs/spikes/ue-splines/FINDINGS.md).
//!
//! A push carries each drawn path that shapes the result as spline data in the sidecar's `ue`
//! block; `tir_import.py` turns it into a `LandscapeSplineActor` on the imported landscape. The
//! splines are guides only: they do not raise, lower or paint the landscape in Unreal (Python
//! cannot put a splines edit layer above Tír's patch), because Tír's heightfield already carries
//! the path's shape.
//!
//! Frame and units, the contract with `tir_import.py`:
//! - `pos_m` is metres from the landscape's first vertex, in the landscape's frame. Tír's x and y
//!   run the same way as Unreal's X and Y (north, Tír's −y, is Unreal's −Y), but Unreal lays the height image's texel centres from edge to edge (texel
//!   `i` of `n` at `i / (n - 1)` of the span) where Tír's are pixel centres (`(i + 0.5) / n`), so
//!   a point is moved by up to half a cell to land where Unreal shows the ground Tír made there
//!   ([`landscape_m`]; measured in UE 5.8: the median height miss under the points halved).
//! - `z_m` is the final terrain's height under the point, metres, absolute like the patch.
//! - Everything is at real size; Unreal multiplies lengths by the push's "Size in Unreal"
//!   (`ue.scale`), as it does for the rest of the sidecar ([`spline_point_cm`]).

use serde::{Deserialize, Serialize};
use tir_core::{CurveSample, Field};

/// Control points are the drawn points plus curve samples at least this far apart between them,
/// metres, so the spline follows Tír's curve and the ground under it (closer for a wandering
/// path with short bends: see `tir_cli::ue_splines`).
pub const SPLINE_POINT_SPACING_M: f32 = 100.0;

/// Most control points one push sends, all paths together (`tir_import.py` refuses more, as
/// `MAX_TOTAL_POINTS`). At the 100 m spacing that is 2000 km of paths.
pub const MAX_SPLINE_POINTS: usize = 20_000;

/// Metres from the landscape's first vertex for `rel_m` metres from the terrain's corner, on a
/// side `size_m` long whose height image is `n` texels wide (see the module notes).
pub fn landscape_m(rel_m: f32, size_m: f32, n: u32) -> f32 {
    let n = n.max(2) as f32;
    (rel_m / size_m * n - 0.5) / (n - 1.0) * size_m
}

/// One path as Landscape Spline data.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SplinePath {
    /// Stable within a graph: `n<node>-p<index>`.
    pub id: String,
    /// The path's name as the student typed it.
    pub name: String,
    /// The Path node's edge softness, metres: Unreal's side and end falloff.
    pub falloff_m: f32,
    pub points: Vec<SplinePoint>,
}

/// One Landscape Spline control point.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SplinePoint {
    /// Metres from the landscape's first vertex (see the module notes).
    pub pos_m: [f32; 2],
    /// The final terrain's height here, metres.
    pub z_m: f32,
    /// Full width of the path here, metres.
    pub width_m: f32,
    /// Unit direction of travel, rising with the ground (x, y, z).
    pub dir: [f32; 3],
}

/// The spline data for one drawn path called `name`, along `c` (the line its Path node
/// makes, wander and all), with control points at least `spacing_m` apart besides the drawn
/// ones, over the final terrain `height`, sent as a height image `vertices` texels wide, or
/// `None` for a path with fewer than two distinct points (nothing for a spline to join).
pub fn spline_path(
    id: String,
    name: &str,
    c: &[CurveSample],
    spacing_m: f32,
    falloff_m: f32,
    height: &Field,
    vertices: u32,
) -> Option<SplinePath> {
    if c.len() < 2 {
        return None;
    }
    let last = c.len() - 1;
    let mut keep: Vec<usize> = vec![0];
    for i in 1..=last {
        let drawn = c[i].knot.fract() == 0.0;
        let far = c[i].s_m - c[*keep.last().unwrap()].s_m >= spacing_m;
        if drawn || far || i == last {
            keep.push(i);
        }
    }
    let (o, size) = (height.extent.origin_m, height.extent.size_m);
    let z: Vec<f32> = keep
        .iter()
        .map(|&i| height.sample_world(c[i].pos[0], c[i].pos[1]))
        .collect();
    let n = keep.len();
    let points = (0..n)
        .map(|k| {
            let s = &c[keep[k]];
            let (a, b) = (k.saturating_sub(1), (k + 1).min(n - 1));
            let run = c[keep[b]].s_m - c[keep[a]].s_m;
            let slope = if run > 0.0 { (z[b] - z[a]) / run } else { 0.0 };
            let len = (1.0 + slope * slope).sqrt();
            SplinePoint {
                pos_m: [
                    landscape_m(s.pos[0] - o[0], size[0], vertices),
                    landscape_m(s.pos[1] - o[1], size[1], vertices),
                ],
                z_m: z[k],
                width_m: s.width_m,
                dir: [s.tangent[0] / len, s.tangent[1] / len, slope / len],
            }
        })
        .collect();
    Some(SplinePath {
        id,
        name: name.into(),
        falloff_m,
        points,
    })
}

/// Where Unreal puts a control point, centimetres: the landscape's first vertex `corner_cm`
/// plus the point at the push's size. Mirrors `tir_import.py` (`parse_paths` scales the
/// points, `spline_t3d` adds the corner).
pub fn spline_point_cm(p: &SplinePoint, scale: f32, corner_cm: [f32; 2]) -> [f32; 3] {
    [
        corner_cm[0] + p.pos_m[0] * 100.0 * scale,
        corner_cm[1] + p.pos_m[1] * 100.0 * scale,
        p.z_m * 100.0 * scale,
    ]
}

/// The splines part of the cheat sheet; empty when the push has none.
pub(crate) fn splines_section(paths: &[SplinePath]) -> String {
    if paths.is_empty() {
        return String::new();
    }
    let rows: String = paths
        .iter()
        .map(|p| format!("- **{}**: {} control points\n", p.name, p.points.len()))
        .collect();
    format!(
        "\n## Drawn paths as Landscape Splines\n\n{rows}\n\
**With the Tír bridge** each path becomes a Landscape Spline on the landscape, sitting on the \
ground. They are guides: use them to place meshes along a road or river, or with PCG. They do not \
shape or paint the ground in Unreal; the ground's shape comes from Tír, which has already carved \
the path into the heights. Sending again replaces them.\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::{Extent, Path, PathPoint};

    /// A tilted plane over a terrain whose corner is not at the world origin.
    fn terrain() -> Field {
        let ext = Extent {
            origin_m: [1000.0, -500.0],
            size_m: [4000.0, 4000.0],
        };
        Field::from_fn(257, 257, ext, |x, y| {
            let p = ext.world_at(x, y, 257, 257);
            100.0 + 0.05 * p[0] + 0.02 * p[1]
        })
    }

    /// Texels across the height image in these tests.
    const N: u32 = 401;

    /// Back from the landscape's frame to metres from the terrain's corner.
    fn tir_m(u: f32) -> f32 {
        ((u / 4000.0) * (N - 1) as f32 + 0.5) / N as f32 * 4000.0
    }

    fn near(a: [f32; 2], b: [f32; 2]) -> bool {
        (a[0] - b[0]).abs() < 1e-3 && (a[1] - b[1]).abs() < 1e-3
    }

    fn road() -> Path {
        Path {
            name: "Ridge Road".into(),
            points: vec![
                PathPoint::new([1500.0, 0.0], 20.0, 5.0),
                PathPoint::new([2500.0, 400.0], 30.0, 5.0),
                PathPoint::new([3500.0, 300.0], 40.0, 5.0),
            ],
        }
    }

    #[test]
    fn texel_centres_land_on_the_landscape_vertices() {
        let n = 505;
        let size = 12_000.0;
        for i in [0u32, 1, 252, 503, 504] {
            let tir = (i as f32 + 0.5) / n as f32 * size;
            let want = i as f32 / (n - 1) as f32 * size;
            assert!((landscape_m(tir, size, n) - want).abs() < 1e-2, "{i}");
        }
        // The middle stays put; the edges move by half a cell at most.
        assert!((landscape_m(6000.0, size, n) - 6000.0).abs() < 1e-3);
        let half = 0.5 * size / (n - 1) as f32;
        assert!((landscape_m(0.0, size, n) + half).abs() < 1e-2);
    }

    #[test]
    fn points_are_in_the_landscape_frame_on_the_ground() {
        let h = terrain();
        let s = spline_path(
            "n1-p0".into(),
            "Ridge Road",
            &road().curve(),
            SPLINE_POINT_SPACING_M,
            250.0,
            &h,
            N,
        )
        .unwrap();
        assert_eq!((s.id.as_str(), s.name.as_str()), ("n1-p0", "Ridge Road"));
        let (first, end) = (s.points[0], *s.points.last().unwrap());
        // Relative to the terrain's corner, not the world origin, in the landscape's frame.
        let l = |x: f32, y: f32| [landscape_m(x, 4000.0, N), landscape_m(y, 4000.0, N)];
        assert!(near(first.pos_m, l(500.0, 500.0)), "{:?}", first.pos_m);
        assert!(near(end.pos_m, l(2500.0, 800.0)));
        // Every drawn point is a control point, at its own width.
        for (want, w) in [(l(500.0, 500.0), 20.0), (l(1500.0, 900.0), 30.0)] {
            let p = s
                .points
                .iter()
                .find(|p| near(p.pos_m, want))
                .expect("drawn point");
            assert_eq!(p.width_m, w);
        }
        assert_eq!(end.width_m, 40.0);
        // Points between are at most a curve step beyond the spacing apart, never closer than
        // the curve's own step.
        for w in s.points.windows(2) {
            let d = (w[1].pos_m[0] - w[0].pos_m[0]).hypot(w[1].pos_m[1] - w[0].pos_m[1]);
            assert!(
                (15.0..SPLINE_POINT_SPACING_M + 30.0).contains(&d),
                "{d} m between control points"
            );
        }
        for p in &s.points {
            // Heights sit on the final terrain.
            let (wx, wy) = (tir_m(p.pos_m[0]) + 1000.0, tir_m(p.pos_m[1]) - 500.0);
            let ground = 100.0 + 0.05 * wx + 0.02 * wy;
            assert!((p.z_m - ground).abs() < 0.05, "{} vs {ground}", p.z_m);
            // The direction is a unit vector that rises with the ground.
            let len = (p.dir[0] * p.dir[0] + p.dir[1] * p.dir[1] + p.dir[2] * p.dir[2]).sqrt();
            assert!((len - 1.0).abs() < 1e-4);
            let along = 0.05 * p.dir[0] + 0.02 * p.dir[1];
            assert!((p.dir[2] - along).abs() < 0.01, "{:?}", p.dir);
        }
        // The first point heads east-south-east (+y is south), towards the second.
        assert!(first.dir[0] > 0.8 && first.dir[1] > 0.2, "{:?}", first.dir);
        // The same path gives the same bytes every time.
        assert_eq!(
            serde_json::to_string(&s).unwrap(),
            serde_json::to_string(
                &spline_path(
                    "n1-p0".into(),
                    "Ridge Road",
                    &road().curve(),
                    SPLINE_POINT_SPACING_M,
                    250.0,
                    &h,
                    N
                )
                .unwrap()
            )
            .unwrap()
        );
    }

    #[test]
    fn size_in_unreal_scales_the_points_from_the_landscape_corner() {
        let h = terrain();
        let s = spline_path(
            "n1-p0".into(),
            "Ridge Road",
            &road().curve(),
            SPLINE_POINT_SPACING_M,
            250.0,
            &h,
            N,
        )
        .unwrap();
        let p = s.points[0];
        let corner = [-25_000.0, 40_000.0];
        let real = spline_point_cm(&p, 1.0, corner);
        let u = p.pos_m[0] * 100.0;
        assert_eq!(real, [-25_000.0 + u, 40_000.0 + u, p.z_m * 100.0]);
        let half = spline_point_cm(&p, 0.5, corner);
        assert_eq!(
            half,
            [-25_000.0 + u * 0.5, 40_000.0 + u * 0.5, p.z_m * 50.0]
        );
    }

    #[test]
    fn a_dot_or_an_empty_path_is_no_spline() {
        let h = terrain();
        let mut p = road();
        p.points.truncate(1);
        assert!(
            spline_path(
                "a".into(),
                &p.name,
                &p.curve(),
                SPLINE_POINT_SPACING_M,
                0.0,
                &h,
                N
            )
            .is_none()
        );
        p.points.clear();
        assert!(
            spline_path(
                "a".into(),
                &p.name,
                &p.curve(),
                SPLINE_POINT_SPACING_M,
                0.0,
                &h,
                N
            )
            .is_none()
        );
        // Two points on top of one another are one.
        p.points = vec![PathPoint::new([1500.0, 0.0], 20.0, 5.0); 2];
        assert!(
            spline_path(
                "a".into(),
                &p.name,
                &p.curve(),
                SPLINE_POINT_SPACING_M,
                0.0,
                &h,
                N
            )
            .is_none()
        );
    }

    /// `tir_import.py` reads Tír's own spline data (scaled for Size in Unreal, placed from the
    /// landscape's corner, as [`spline_point_cm`] does), writes guide-only T3D, and refuses bad
    /// blocks. Plain python3, no editor (see [`crate::testing::python3`]).
    #[test]
    fn python_reads_the_spline_data() {
        let d = std::env::temp_dir().join(format!("tir_ue_spl_{}", std::process::id()));
        crate::write_python_fallback(&d).unwrap();
        let mut s = spline_path(
            "n1-p0".into(),
            "Ridge Road",
            &road().curve(),
            SPLINE_POINT_SPACING_M,
            250.0,
            &terrain(),
            N,
        )
        .unwrap();
        s.name = "Ridge \"Road\"\nEnd Map".into();
        let json = serde_json::to_string(&vec![s.clone()]).unwrap();
        let p = s.points[1];
        let want = spline_point_cm(&p, 0.5, [-1000.0, 2000.0]);
        let script = r#"
import json, sys
sys.path.insert(0, sys.argv[1])
import tir_import as t
raw = json.loads(sys.argv[2])
want = [float(v) for v in sys.argv[3].split(",")]
paths = t.parse_paths(raw, 0.5)
assert len(paths) == 1 and len(paths[0]["points"]) == len(raw[0]["points"])
assert t.parse_paths(None) == []
text = t.splines_t3d(paths, (-1000.0, 2000.0), "/Game/M.M:PersistentLevel.Landscape_0")
assert "bRaiseTerrain=False" in text and "bRaiseTerrain=True" not in text and "LayerName" not in text
# The name cannot break out of its quoted value; the label set after the import keeps it as typed.
assert 'ActorLabel="TirPath Ridge  Road End Map"' in text, text
assert text.count("\nEnd Map") == 1 and text.endswith("\nEnd Map\n")
assert paths[0]["name"] == 'Ridge "Road"End Map', paths[0]["name"]
# Accents come off for the T3D text only.
assert t.t3d_text(u"T\u00edr") == "Tir" and t.t3d_text(u"Rivi\u00e8re") == "Riviere"
irish = dict(raw[0], name=u"B\u00f3thar na T\u00edre")
both = t.parse_paths([irish, dict(raw[0], id="n1-p1")])
assert both[0]["name"] == u"B\u00f3thar na T\u00edre" and both[0]["t3d_name"] == "Bothar na Tire", both[0]["name"]
two = t.splines_t3d(both, (0.0, 0.0), "/Game/M.M:PersistentLevel.Landscape_0")
# One level, one actor per path, each under its own short name.
names = [l.split("Name=")[1] for l in two.splitlines() if "Begin Actor" in l]
assert len(names) == 2 and len(set(names)) == 2 and all(len(n) <= 17 for n in names), names
assert two.count("Begin Level") == 1 and 'ActorLabel="TirPath Bothar na Tire"' in two
assert text.count("Begin Object Class=/Script/Landscape.LandscapeSplineControlPoint") == len(raw[0]["points"])
loc = [l for l in text.splitlines() if "Location=" in l][1]
xyz = [float(v.split("=")[1]) for v in loc.strip()[len("Location=("):-1].split(",")]
assert all(abs(a - b) < 0.01 for a, b in zip(xyz, want)), (xyz, want)
half = paths[0]["points"][1]["width_m"] * 50.0
assert "Width=%.2f" % half in text
def bad(**kw):
    p = json.loads(sys.argv[2])[0]
    p.update(kw)
    return [p]
for b in ["x", [1], bad(points=[]), bad(points=raw[0]["points"][:1]), bad(name=3), bad(falloff_m=-1),
          bad(points=[{"pos_m": [0, 0], "z_m": float("nan"), "width_m": 1, "dir": [1, 0, 0]}] * 2),
          bad(points=[{"pos_m": [0], "z_m": 0, "width_m": 1, "dir": [1, 0, 0]}] * 2),
          bad(points=[{"pos_m": [0, 0], "z_m": 0, "width_m": True, "dir": [1, 0, 0]}] * 2),
          bad(points=raw[0]["points"][:1] * (t.MAX_TOTAL_POINTS + 1)),
          [bad(points=raw[0]["points"][:1] * (t.MAX_TOTAL_POINTS // 2 + 1))[0]] * 2]:
    try:
        t.parse_paths(b)
    except ValueError:
        continue
    raise AssertionError("accepted %r" % (b,))
print("ok")
"#;
        let want = format!("{},{},{}", want[0], want[1], want[2]);
        let ran = crate::testing::run_python(
            script,
            &[
                d.as_os_str(),
                std::ffi::OsStr::new(&json),
                std::ffi::OsStr::new(&want),
            ],
        );
        let _ = std::fs::remove_dir_all(&d);
        if let Some(out) = ran {
            assert_eq!(out.trim(), "ok");
        }
    }

    /// A push replaces only the spline actors Tír made: one whose owner tag names itself. A
    /// student's own spline and a copy of Tír's (same tags, new name) stay, and the student's
    /// selection is cleared only when something is deleted. Plain python3 with a stub editor.
    #[test]
    fn python_replaces_only_tirs_own_splines() {
        let d = std::env::temp_dir().join(format!("tir_ue_own_{}", std::process::id()));
        crate::write_python_fallback(&d).unwrap();
        let script = r#"
import sys, types
sys.path.insert(0, sys.argv[1])
import tir_import as t
class Actor:
    def __init__(self, name, tags):
        self.name, self.tags = name, list(tags)
    def get_name(self):
        return self.name
    def get_editor_property(self, k):
        assert k == "tags"
        return self.tags
class Spline(Actor):
    pass
class Subsystem:
    def __init__(self):
        self.actors, self.cleared = [], 0
    def get_all_level_actors(self):
        return list(self.actors)
    def select_nothing(self):
        self.cleared += 1
    def destroy_actor(self, a):
        self.actors.remove(a)
sub = Subsystem()
t.unreal = types.SimpleNamespace(LandscapeSplineActor=Spline, EditorActorSubsystem=Subsystem,
                                 get_editor_subsystem=lambda cls: sub)
mine = Spline("TirSabcdefgaab_0", ["TirPath", "TirPathId:n1-p0", "TirPathActor:TirSabcdefgaab_0"])
copy = Spline("TirSabcdefgaab_1", ["TirPath", "TirPathId:n1-p0", "TirPathActor:TirSabcdefgaab_0"])
student = Spline("LandscapeSplineActor_3", [])
other = Actor("TirSabcdefgaac_0", ["TirPath", "TirPathActor:TirSabcdefgaac_0"])
sub.actors = [student, mine, copy, other]
assert t.remove_tir_splines() == 1 and sub.cleared == 1
assert sub.actors == [student, copy, other], [a.name for a in sub.actors]
# Nothing of Tir's left: nothing deleted, and the selection is left alone.
assert t.remove_tir_splines() == 0 and sub.cleared == 1
print("ok")
"#;
        let ran = crate::testing::run_python(script, &[d.as_os_str()]);
        let _ = std::fs::remove_dir_all(&d);
        if let Some(out) = ran {
            assert_eq!(out.trim(), "ok");
        }
    }

    #[test]
    fn the_cheat_sheet_says_splines_are_guides() {
        assert!(splines_section(&[]).is_empty());
        let s = spline_path(
            "n1-p0".into(),
            "Ridge Road",
            &road().curve(),
            SPLINE_POINT_SPACING_M,
            250.0,
            &terrain(),
            N,
        )
        .unwrap();
        let text = splines_section(&[s]);
        assert!(text.contains("**Ridge Road**") && text.contains("guides"));
        assert!(text.contains("do not shape or paint the ground"));
    }
}

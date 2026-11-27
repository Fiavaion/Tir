//! `*.tir/` project folders (PRD §5.5). Every file is text with deterministic ordering so a
//! project diffs cleanly in Git, except the frozen nodes' results, which are exact binary.
//! Format versions migrate forward in `migrate`.
//!
//! ```text
//! my-island.tir/
//!   project.toml    metadata, units, extent, UE target, attribution
//!   graph.toml      nodes (stable ids), params, wires
//!   promoted.toml   Simple-view sliders
//!   materials.toml  optional landscape material for Unreal (absent: none)
//!   materials/      texture files the material uses
//!   history.jsonl   construction log (one JSON entry per line, rewritten whole on save)
//!   lessons/*.toml  optional lesson scripts (read by tir-learn)
//!   assets/         imported images
//!   frozen/*.bin    frozen nodes' results, exact binary (see [`frozen`]); absent when none
//!   cache/          binary caches; git-ignored
//! ```

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use tir_core::{
    BrushSettings, Extent, Graph, Group, History, LogEntry, Node, NodeId, ParamValue, Registry,
    Wire,
};
pub use tir_core::{Materials, Promoted, Section};

pub mod frozen;
/// Frozen nodes' saved results, per node (see [`Project::frozen`]).
pub type FrozenResults = BTreeMap<NodeId, Vec<tir_core::FrozenResult>>;
pub mod starter;

/// 2: a Height wired into a Mask input is clamped to 0..1, no longer scaled to its own range;
/// projects saved before get a Normalize on each such wire as they load.
pub const FORMAT_VERSION: u32 = 2;

/// The first format in which a Height wired into a Mask input is not scaled to its own range.
pub const EXPLICIT_HEIGHT_MASKS: u32 = 2;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UeTarget {
    pub edit_layer: String,
    pub landscape_size: u32,
    /// "Size in Unreal": the landscape is this factor of the real size, heights included
    /// (1 = 1 m in Tír is 1 m in Unreal). Absent in project.toml means real size.
    #[serde(default = "real_size", skip_serializing_if = "is_real_size")]
    pub scale: f32,
    /// Lay Unreal's basic plane along each drawn path's Landscape Spline, as wide as the path
    /// ("Road meshes" in Send to Unreal). Off, and absent in project.toml, by default.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub road_meshes: bool,
}

/// The smallest and largest "Size in Unreal" factor.
pub const MIN_UE_SCALE: f32 = 0.01;
pub const MAX_UE_SCALE: f32 = 10.0;

fn real_size() -> f32 {
    1.0
}

fn is_real_size(s: &f32) -> bool {
    *s == 1.0
}

impl Default for UeTarget {
    fn default() -> Self {
        UeTarget {
            edit_layer: "Tir".into(),
            landscape_size: 2017,
            scale: 1.0,
            road_meshes: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProjectMeta {
    pub format: u32,
    pub name: String,
    #[serde(default = "default_units")]
    pub units: String,
    pub extent: Extent,
    #[serde(default = "default_preview")]
    pub preview_res: u32,
    #[serde(default = "default_build")]
    pub build_res: u32,
    /// The height image format Build / Export last used: "png16", "r16" or "exr".
    #[serde(default = "default_format", skip_serializing_if = "is_default_format")]
    pub build_format: String,
    #[serde(default)]
    pub ue: UeTarget,
    #[serde(default)]
    pub attribution: Vec<String>,
    /// Optional description shown in the Recipe browser.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Recipe difficulty: "starter" | "explorer" | "builder" | "" for user projects.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub grade: String,
    /// Preferred light and camera.
    #[serde(default, skip_serializing_if = "ViewMeta::is_empty")]
    pub view: ViewMeta,
    /// The shipped Scene, Recipe or My Preset this project was started from. Absent on
    /// projects made from scratch and on every project saved before it existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub based_on: Option<BasedOn>,
    /// Each Paint Mask's brush, by node id: what it paints with next. Kept with the view, not
    /// in the graph, so changing the brush is not an undo step. An entry that cannot be read
    /// (from a newer Tír, or edited by hand) is left out rather than stopping the project
    /// opening; entries for nodes no longer in the graph are dropped on save.
    #[serde(
        default,
        deserialize_with = "readable_brushes",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub brushes: BTreeMap<String, BrushSettings>,
}

/// Where a project started: `kind` is "scene", "recipe" or "preset"; `slug` names it (a
/// preset's folder name); `version` is the Tír version that made the copy and `hash` a content
/// hash of the starting graph and sliders, so a later Tír can tell which edition it was.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BasedOn {
    pub kind: String,
    pub slug: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub version: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hash: String,
}

/// The brushes that can be read; each one that cannot is left out (`Project::load` reports
/// it, see [`unreadable_brushes`]).
fn readable_brushes<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<BTreeMap<String, BrushSettings>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Entry {
        Brush(BrushSettings),
        Unreadable(serde::de::IgnoredAny),
    }
    let all = BTreeMap::<String, Entry>::deserialize(d)?;
    Ok(all
        .into_iter()
        .filter_map(|(k, e)| match e {
            Entry::Brush(b) => Some((k, b)),
            Entry::Unreadable(_) => None,
        })
        .collect())
}

/// A warning for each brush in `project.toml`'s text that [`readable_brushes`] left out of
/// `meta`.
fn unreadable_brushes(text: &str, meta: &ProjectMeta) -> Vec<String> {
    let Ok(raw) = text.parse::<toml::Table>() else {
        return vec![];
    };
    let Some(saved) = raw.get("brushes").and_then(toml::Value::as_table) else {
        return vec![];
    };
    saved
        .keys()
        .filter(|k| !meta.brushes.contains_key(*k))
        .map(|k| format!("project.toml: the brush for node {k} could not be read and was left out"))
        .collect()
}

fn default_units() -> String {
    "m".into()
}
fn default_preview() -> u32 {
    512
}
fn default_build() -> u32 {
    2017
}
/// The height formats a build can write.
pub const BUILD_FORMATS: [&str; 3] = ["png16", "r16", "exr"];
fn default_format() -> String {
    BUILD_FORMATS[0].into()
}
fn is_default_format(f: &String) -> bool {
    f == BUILD_FORMATS[0]
}

impl Default for ProjectMeta {
    fn default() -> Self {
        ProjectMeta {
            format: FORMAT_VERSION,
            name: "Untitled".into(),
            units: "m".into(),
            extent: Extent::square(4096.0),
            preview_res: 512,
            build_res: 2017,
            build_format: default_format(),
            ue: UeTarget::default(),
            attribution: vec![],
            description: String::new(),
            grade: String::new(),
            view: ViewMeta::default(),
            based_on: None,
            brushes: BTreeMap::new(),
        }
    }
}

/// How the project likes to be looked at: light, air, water and camera. Every field is
/// optional so a project without a `[view]` table keeps the viewer's defaults.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ViewMeta {
    /// Sun height above the horizon, degrees.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sun_altitude: Option<f32>,
    /// Compass bearing the sun shines from, degrees clockwise from north (the top of the map).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sun_bearing: Option<f32>,
    /// Read only, from projects saved before 15 Nov 2026: the sun as an angle from east
    /// turning towards north. Opening the project turns it into `sun_bearing`.
    #[serde(default, skip_serializing)]
    pub sun_azimuth: Option<f32>,
    /// Haze density, 0 = clear, 1 = the viewer's default, 2 = thick.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub haze: Option<f32>,
    /// Camera yaw around the centre, degrees.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yaw: Option<f32>,
    /// Camera pitch above the horizon, degrees.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pitch: Option<f32>,
    /// Camera distance as a multiple of the extent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distance: Option<f32>,
    /// Depth of a low mist lying in the valleys, metres (0 = none).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valley_fog: Option<f32>,
    /// How far you can see through the haze, metres: land this far off fades almost into the
    /// sky. Overrides the haze's density; none = the haze sets it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visibility: Option<f32>,
    /// No air (a moon): a black sky, no haze.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub airless: Option<bool>,
    /// No rain to speak of (a sand sea): the bare ground is smooth, wind-rippled sand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dry: Option<bool>,
    /// Colour of deep water, sRGB 0..1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub water_colour: Option<[f32; 3]>,
    /// Depth at which the bottom fades out of sight under the water, metres.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub water_clarity: Option<f32>,
    /// Surf on the shores, 0 = calm, 1 = open-ocean breakers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub surf: Option<f32>,
}

impl ViewMeta {
    pub fn is_empty(&self) -> bool {
        *self == ViewMeta::default()
    }
}

/// graph.toml on disk: arrays instead of id-keyed maps so TOML stays readable.
#[derive(Serialize, Deserialize)]
struct GraphDoc {
    next_id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    output: Option<NodeId>,
    #[serde(default)]
    nodes: Vec<Node>,
    #[serde(default)]
    wires: Vec<Wire>,
    /// Absent when there are none, so graphs without groups keep their exact text.
    #[serde(default, rename = "group", skip_serializing_if = "Vec::is_empty")]
    groups: Vec<Group>,
}

impl From<&Graph> for GraphDoc {
    fn from(g: &Graph) -> Self {
        GraphDoc {
            next_id: g.next_id,
            output: g.output,
            nodes: g.nodes.values().cloned().collect(),
            wires: g.wires.iter().copied().collect(),
            groups: g.groups.values().cloned().collect(),
        }
    }
}

/// Parse a `graph.toml` string into a graph (used for the compiled-in Scenes, which are
/// trusted). Anything dropped on the way is ignored; see [`graph_from_toml_with_warnings`].
pub fn graph_from_toml(text: &str) -> Result<Graph> {
    Ok(graph_from_toml_with_warnings(text)?.0)
}

/// Parse a `graph.toml` string, with a plain-language line for everything that was dropped or
/// replaced to make the graph valid (a wire to a missing node, a node id used twice, ...).
pub fn graph_from_toml_with_warnings(text: &str) -> Result<(Graph, Vec<String>)> {
    let doc: GraphDoc = toml::from_str(text).context("graph.toml")?;
    let mut warnings = unreadable_list_entries(text, &doc.nodes);
    let (g, repairs) = graph_from_doc(doc, None);
    warnings.extend(repairs);
    Ok((g, warnings))
}

/// Painted strokes, drawn paths, shapes and sculpt strokes that cannot be read are left out by
/// their lists' own
/// readers in tir-core, which have no way to tell the project. Counting each list's entries in
/// the file's text against what was read turns every such loss into a warning. `nodes` are
/// the nodes as read from `text`, in file order.
fn unreadable_list_entries(text: &str, nodes: &[Node]) -> Vec<String> {
    let Ok(raw) = text.parse::<toml::Table>() else {
        return vec![];
    };
    let Some(raw_nodes) = raw.get("nodes").and_then(toml::Value::as_array) else {
        return vec![];
    };
    let mut out = Vec::new();
    for (n, raw) in nodes.iter().zip(raw_nodes) {
        let Some(params) = raw.get("params").and_then(toml::Value::as_table) else {
            continue;
        };
        for (name, v) in &n.params {
            let saved = params.get(name);
            let (written, read, what) = match v {
                ParamValue::Strokes(l) => (
                    saved.and_then(toml::Value::as_array).map_or(0, Vec::len),
                    l.len(),
                    "painted stroke(s)",
                ),
                ParamValue::Paths(l) => (
                    saved
                        .and_then(|t| t.get("path"))
                        .and_then(toml::Value::as_array)
                        .map_or(0, Vec::len),
                    l.len(),
                    "drawn path(s)",
                ),
                ParamValue::Shapes(l) => (
                    saved
                        .and_then(|t| t.get("shape"))
                        .and_then(toml::Value::as_array)
                        .map_or(0, Vec::len),
                    l.len(),
                    "shape(s)",
                ),
                ParamValue::Sculpt(l) => (
                    saved
                        .and_then(|t| t.get("sculpt"))
                        .and_then(toml::Value::as_array)
                        .map_or(0, Vec::len),
                    l.len(),
                    "sculpt stroke(s)",
                ),
                _ => continue,
            };
            if written > read {
                out.push(format!(
                    "graph.toml: {} {what} in node {}'s {name} could not be read and were left out",
                    written - read,
                    n.id.0
                ));
            }
        }
    }
    out
}

/// Build the graph from its file form, repairing what cannot be kept. Every repair is returned
/// as a warning so a damaged file never loses work silently. With a `registry`, wires are also
/// checked against the node schemas ([`tir_core::wire_problem`]): one from an output or into
/// an input the node does not have, or carrying data the input cannot take, is dropped.
fn graph_from_doc(d: GraphDoc, registry: Option<&Registry>) -> (Graph, Vec<String>) {
    let mut warnings = Vec::new();
    let mut g = Graph {
        next_id: d.next_id.max(1),
        output: d.output,
        ..Default::default()
    };
    for n in d.nodes {
        let id = n.id;
        if g.try_insert_node(n).is_err() {
            warnings.push(format!(
                "graph.toml: node {} appears more than once; the first copy was kept",
                id.0
            ));
        }
    }
    for w in d.wires {
        let dropped = |why: &dyn std::fmt::Display| {
            format!(
                "graph.toml: the wire from node {} to node {} (input {}) was dropped: {why}",
                w.from.node.0, w.to.node.0, w.to.pin
            )
        };
        if let Some(why) = registry.and_then(|r| tir_core::wire_problem(&g, r, &w)) {
            warnings.push(dropped(&why));
            continue;
        }
        // Drop wires that reference missing nodes, double-connect an input or form a cycle.
        if let Err(e) = g.connect(w.from, w.to) {
            warnings.push(dropped(&e));
        }
    }
    if let Some(out) = g.output
        && !g.nodes.contains_key(&out)
    {
        warnings.push(format!(
            "graph.toml: the output node {} does not exist",
            out.0
        ));
    }
    // Drop references to missing nodes or groups, and members already in another group.
    let ids: std::collections::BTreeSet<_> = d.groups.iter().map(|gr| gr.id).collect();
    let mut claimed = std::collections::BTreeSet::new();
    for mut gr in d.groups {
        let before = gr.members.len();
        gr.members
            .retain(|n| g.nodes.contains_key(n) && claimed.insert(*n));
        if gr.members.len() != before {
            warnings.push(format!(
                "graph.toml: group {} lost {} member(s) that are missing or already in another group",
                gr.id.0,
                before - gr.members.len()
            ));
        }
        let parent = gr.parent;
        gr.parent = gr.parent.filter(|p| ids.contains(p) && *p != gr.id);
        if gr.parent != parent {
            warnings.push(format!(
                "graph.toml: group {} was inside a group that does not exist, so it was moved out",
                gr.id.0
            ));
        }
        for pin in [&mut gr.entry, &mut gr.exit] {
            *pin = pin.filter(|p| g.nodes.contains_key(&p.node));
        }
        g.groups.insert(gr.id, gr);
    }
    (g, warnings)
}

#[derive(Serialize, Deserialize, Default)]
struct PromotedDoc {
    #[serde(default)]
    sliders: Vec<Promoted>,
}

/// Parse a `promoted.toml` string (used for the compiled-in Scenes).
pub fn promoted_from_toml(text: &str) -> Result<Vec<Promoted>> {
    let doc: PromotedDoc = toml::from_str(text).context("promoted.toml")?;
    Ok(doc.sliders)
}

/// The `promoted.toml` text for `sliders`.
pub fn promoted_to_toml(sliders: &[Promoted]) -> Result<String> {
    Ok(toml::to_string_pretty(&PromotedDoc {
        sliders: sliders.to_vec(),
    })?)
}

#[derive(Clone, Debug, Default)]
pub struct Project {
    pub dir: Option<PathBuf>,
    pub meta: ProjectMeta,
    pub graph: Graph,
    pub promoted: Vec<Promoted>,
    /// The landscape material (`materials.toml`); `None` when the project has none.
    pub materials: Option<Materials>,
    /// Why `materials.toml` could not be read at load. The project opens without a material,
    /// and saving leaves the file alone until a new material replaces it.
    pub materials_error: Option<String>,
    /// Why `promoted.toml` could not be read at load. The project opens without sliders, and
    /// saving leaves the file alone until sliders are added again.
    pub promoted_error: Option<String>,
    pub history: History,
    /// Plain-language notes about what `load` had to repair or leave out: wires dropped from
    /// a damaged `graph.toml`, a node id used twice, `history.jsonl` lines that could not be
    /// read. Empty for a healthy project and for one made in memory. The UI shows these when a
    /// project opens (and may clear the list once shown); `save` writes the damaged originals
    /// to `<file>.damaged` first, so the repair never destroys what was on disk.
    pub load_warnings: Vec<String>,
    /// Frozen nodes' saved results (`frozen/`), per node: what `load` read and `save` writes.
    /// A frozen node without an entry has its file removed by the next save. The app hands
    /// these to its engine when the project opens and fills them from it when saving.
    pub frozen: FrozenResults,
    /// Why a frozen node's saved result could not be used at load (it cooks again), in words.
    pub frozen_warnings: Vec<String>,
    /// Bookkeeping `load` hands to `save`; not for callers (build with `..Default::default()`).
    pub keep: LoadKeep,
}

/// What `Project::load` leaves for `Project::save`. Opaque on purpose, so `Project` can still
/// be built with `..Default::default()` outside this crate.
#[derive(Clone, Debug, Default)]
pub struct LoadKeep {
    /// Originals of files `load` repaired, as `(file name, bytes)`; written beside the project
    /// as `<name>.damaged` by the next save in place.
    damaged_originals: Vec<(&'static str, Vec<u8>)>,
    /// `history.jsonl` could not be read at all; saving leaves the file alone.
    history_unreadable: bool,
}

/// Parse a `materials.toml` string; a file with no layers reads as no material.
pub fn materials_from_toml(text: &str) -> Result<Option<Materials>> {
    let m: Materials = toml::from_str(text).context("materials.toml")?;
    Ok(m.sanitised())
}

/// The `materials.toml` text for `m`.
pub fn materials_to_toml(m: &Materials) -> Result<String> {
    Ok(toml::to_string_pretty(m)?)
}

impl Project {
    pub fn new(name: &str) -> Self {
        Project {
            meta: ProjectMeta {
                name: name.into(),
                ..Default::default()
            },
            graph: Graph::new(),
            history: History::new(),
            ..Default::default()
        }
    }

    pub fn graph_toml(&self) -> Result<String> {
        Ok(toml::to_string_pretty(&GraphDoc::from(&self.graph))?)
    }

    pub fn project_toml(&self) -> Result<String> {
        Ok(toml::to_string_pretty(&self.meta)?)
    }

    pub fn promoted_toml(&self) -> Result<String> {
        promoted_to_toml(&self.promoted)
    }

    pub fn history_jsonl(&self) -> Result<String> {
        let mut s = String::new();
        for e in &self.history.log {
            s.push_str(&serde_json::to_string(e)?);
            s.push('\n');
        }
        Ok(s)
    }

    /// Write every file. Creates the folder (and `assets/`, `lessons/`, `.gitignore`) if needed.
    ///
    /// Every text is serialised before the first byte is written, and each file is written
    /// to a temporary name in the same folder, flushed and renamed over the old one
    /// ([`tir_io::write_atomic`]), so a failure at any point leaves each file either entirely
    /// old or entirely new. `project.toml` goes last: it is the file that marks a folder as a
    /// project.
    pub fn save(&mut self, dir: &Path) -> Result<()> {
        self.meta.format = FORMAT_VERSION;
        // Brushes of nodes since removed (an undo that brings one back gives it a new brush).
        let nodes = &self.graph.nodes;
        self.meta
            .brushes
            .retain(|k, _| k.parse().is_ok_and(|id| nodes.contains_key(&NodeId(id))));
        let in_place = self.dir.as_deref() == Some(dir);
        let project = self.project_toml()?;
        let graph = self.graph_toml()?;
        let promoted = self.promoted_toml()?;
        let history = self.history_jsonl()?;
        let materials = self.materials.as_ref().map(materials_to_toml).transpose()?;

        std::fs::create_dir_all(dir.join("assets"))?;
        std::fs::create_dir_all(dir.join("lessons"))?;
        std::fs::create_dir_all(dir.join("cache"))?;
        let gi = dir.join(".gitignore");
        if !gi.exists() {
            tir_io::write_atomic(&gi, b"cache/\n")?;
        }
        // What load repaired is kept beside the project before the repair is saved over it.
        if in_place {
            for (name, bytes) in &self.keep.damaged_originals {
                let to = dir.join(format!("{name}.damaged"));
                if !to.exists() {
                    tir_io::write_atomic(&to, bytes)?;
                }
            }
            self.keep.damaged_originals.clear();
        }
        if let Some(m) = &self.materials {
            starter::install(dir, m)?;
        }
        // A promoted.toml that could not be read is kept for the student to fix, until
        // sliders are added again.
        if !(in_place && self.promoted_error.is_some() && self.promoted.is_empty()) {
            tir_io::write_atomic(&dir.join("promoted.toml"), promoted.as_bytes())?;
            self.promoted_error = None;
        }
        // Likewise a history.jsonl that could not be read at all. The log is written whole
        // and atomically rather than appended to: an append torn by a crash or a full disk
        // leaves a half line that cuts the log short at the next open, while a whole write
        // leaves either the old file or the new one. The log grows only with the student's
        // own edits (undo is capped, the log is not), so rewriting it stays cheap.
        if !(in_place && self.keep.history_unreadable) {
            tir_io::write_atomic(&dir.join("history.jsonl"), history.as_bytes())?;
            self.keep.history_unreadable = false;
        }
        // The frozen results go before the graph that names their nodes; a file no longer
        // wanted goes only once project.toml is written.
        let frozen_files = frozen::write_all(dir, &self.graph, &self.frozen)?;
        tir_io::write_atomic(&dir.join("graph.toml"), graph.as_bytes())?;
        let mat = dir.join("materials.toml");
        match &materials {
            Some(text) => {
                tir_io::write_atomic(&mat, text.as_bytes())?;
                self.materials_error = None;
            }
            // A file that could not be read is kept for the student to fix.
            None if self.materials_error.is_some() && in_place => {}
            // Removing the material removes its file; the textures stay in materials/.
            None if mat.exists() => std::fs::remove_file(&mat)?,
            None => {}
        }
        tir_io::write_atomic(&dir.join("project.toml"), project.as_bytes())?;
        frozen::remove_others(dir, &frozen_files);
        self.dir = Some(dir.to_path_buf());
        Ok(())
    }

    /// Open the project in `dir`, checking its wires against the full node library. What had
    /// to be repaired or left out is in [`Self::load_warnings`].
    pub fn load(dir: &Path) -> Result<Self> {
        Self::load_with(dir, &tir_nodes::registry())
    }

    /// [`Self::load`] with the wires checked against `registry`'s node schemas.
    pub fn load_with(dir: &Path, registry: &Registry) -> Result<Self> {
        let meta_s = std::fs::read_to_string(dir.join("project.toml"))
            .with_context(|| format!("reading {}", dir.join("project.toml").display()))?;
        let mut meta: ProjectMeta = toml::from_str(&meta_s).context("project.toml")?;
        let saved_format = meta.format;
        migrate(&mut meta)?;
        let graph_s = std::fs::read_to_string(dir.join("graph.toml")).context("graph.toml")?;
        let graph: GraphDoc = toml::from_str(&graph_s).context("graph.toml")?;
        let mut load_warnings = Vec::new();
        let mut damaged_originals: Vec<(&'static str, Vec<u8>)> = Vec::new();
        let brush_warnings = unreadable_brushes(&meta_s, &meta);
        if !brush_warnings.is_empty() {
            load_warnings.extend(brush_warnings);
            damaged_originals.push(("project.toml", meta_s.as_bytes().to_vec()));
        }
        // A broken promoted.toml must not lock the student out of their terrain either: the
        // project opens without sliders and the file stays as it is.
        let (promoted, promoted_error) = match std::fs::read_to_string(dir.join("promoted.toml")) {
            Ok(s) => match toml::from_str::<PromotedDoc>(&s) {
                Ok(doc) => (doc, None),
                Err(e) => (
                    PromotedDoc::default(),
                    Some(format!(
                        "{:#}",
                        anyhow::Error::new(e).context("promoted.toml")
                    )),
                ),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (PromotedDoc::default(), None),
            Err(e) => (PromotedDoc::default(), Some(format!("promoted.toml: {e}"))),
        };
        if let Some(e) = &promoted_error {
            load_warnings.push(format!(
                "The sliders could not be read, so the project opened without them (the file is kept): {e}"
            ));
        }
        // A broken material must not lock the student out of their terrain.
        let (materials, materials_error) = match std::fs::read_to_string(dir.join("materials.toml"))
            .map(|s| materials_from_toml(&s))
        {
            Ok(Ok(m)) => (m, None),
            Ok(Err(e)) => (None, Some(format!("{e:#}"))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (None, None),
            Err(e) => (None, Some(format!("materials.toml: {e}"))),
        };
        // Params saved by an older Tír take their current names here, so the panel, sliders,
        // lessons and undo all see them (cooking migrates too, for graphs built in memory).
        let mut graph_warnings = unreadable_list_entries(&graph_s, &graph.nodes);
        let (mut graph, repairs) = graph_from_doc(graph, Some(registry));
        graph_warnings.extend(repairs);
        if !graph_warnings.is_empty() {
            damaged_originals.push(("graph.toml", graph_s.into_bytes()));
            load_warnings.extend(graph_warnings);
        }
        let mut promoted = promoted.sliders;
        tir_core::migrate::project(&mut graph, &mut promoted, &tir_nodes::registry());
        // Before format 2 a Height wired into a Mask input was scaled to 0..1 over its own
        // range: a Normalize now does that on the canvas, so the mask means what it did.
        if saved_format < EXPLICIT_HEIGHT_MASKS {
            load_warnings.extend(tir_core::height_mask::explicit_height_masks(
                &mut graph, registry,
            ));
        }
        let mut log: Vec<LogEntry> = Vec::new();
        let mut history_unreadable = false;
        match std::fs::read(dir.join("history.jsonl")) {
            Ok(bytes) => {
                // A torn or hand-edited line must not lock the student out of their project.
                // The log is a sequence of steps, so only the lines before the first bad one
                // are kept: a log with a hole replays to a different graph.
                let text = String::from_utf8_lossy(&bytes);
                let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
                for (i, line) in lines.iter().enumerate() {
                    match serde_json::from_str::<LogEntry>(line) {
                        Ok(e) => log.push(e),
                        Err(e) => {
                            load_warnings.push(format!(
                                "history.jsonl: line {} could not be read ({e}), so it and the {} line(s) after it were left out of the history",
                                i + 1,
                                lines.len() - i - 1
                            ));
                            damaged_originals.push(("history.jsonl", bytes.clone()));
                            break;
                        }
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                history_unreadable = true;
                load_warnings.push(format!(
                    "history.jsonl could not be read, so the history starts empty (the file is kept): {e}"
                ));
            }
        }
        // New entries are timed on from the last loaded one, so `t` keeps rising across reopens.
        let history = History::resume(log);
        let (frozen, frozen_warnings) = frozen::read_all(dir, &graph, registry);
        Ok(Project {
            dir: Some(dir.to_path_buf()),
            meta,
            graph,
            promoted,
            materials,
            materials_error,
            promoted_error,
            history,
            load_warnings,
            frozen,
            frozen_warnings,
            keep: LoadKeep {
                damaged_originals,
                history_unreadable,
            },
        })
    }

    /// Lesson files in `lessons/`, sorted by name.
    pub fn lesson_files(&self) -> Vec<PathBuf> {
        let Some(dir) = &self.dir else { return vec![] };
        let mut v: Vec<PathBuf> = std::fs::read_dir(dir.join("lessons"))
            .map(|rd| {
                rd.flatten()
                    .map(|e| e.path())
                    .filter(|p| p.extension().is_some_and(|e| e == "toml"))
                    .collect()
            })
            .unwrap_or_default();
        v.sort();
        v
    }
}

fn migrate(meta: &mut ProjectMeta) -> Result<()> {
    if meta.format > FORMAT_VERSION {
        bail!(
            "project format {} is newer than this build supports ({FORMAT_VERSION})",
            meta.format
        );
    }
    let e = meta.extent;
    if !(e.size_m[0].is_finite()
        && e.size_m[1].is_finite()
        && e.size_m[0] > 0.0
        && e.size_m[1] > 0.0)
        || !(e.origin_m[0].is_finite() && e.origin_m[1].is_finite())
    {
        bail!("project.toml: extent must be finite and larger than zero");
    }
    meta.preview_res = meta.preview_res.clamp(16, 4096);
    meta.build_res = meta.build_res.clamp(16, 16384);
    if !BUILD_FORMATS.contains(&meta.build_format.as_str()) {
        meta.build_format = default_format();
    }
    meta.ue.scale = if meta.ue.scale.is_finite() {
        meta.ue.scale.clamp(MIN_UE_SCALE, MAX_UE_SCALE)
    } else {
        1.0
    };
    if let Some(a) = meta.view.sun_azimuth.take() {
        meta.view
            .sun_bearing
            .get_or_insert(tir_core::migrate::bearing_from_azimuth(a));
    }
    // Future: step through versions here.
    meta.format = FORMAT_VERSION;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::{Action, ParamValue, Params, PinRef, Unit};

    /// A project saved before 15 Nov 2026 kept its sun as `sun_azimuth` (from east towards
    /// north); it opens as a compass bearing, is saved only as one, and opens the same again.
    #[test]
    fn an_old_view_sun_azimuth_opens_as_a_compass_bearing() {
        let mut old = Project::new("T").meta;
        old.view = toml::from_str("sun_altitude = 20.0\nsun_azimuth = 300.0\n").unwrap();
        migrate(&mut old).unwrap();
        assert_eq!(
            (old.view.sun_bearing, old.view.sun_azimuth),
            (Some(150.0), None)
        );
        let saved = toml::to_string(&old).unwrap();
        assert!(!saved.contains("sun_azimuth") && saved.contains("sun_bearing = 150"));
        let mut again: ProjectMeta = toml::from_str(&saved).unwrap();
        migrate(&mut again).unwrap();
        assert_eq!(again.view, old.view);
    }

    #[test]
    fn a_project_keeps_a_4k_preview_size_and_clamps_larger_ones() {
        let mut m = Project::new("T").meta;
        m.preview_res = 4096;
        migrate(&mut m).unwrap();
        assert_eq!(m.preview_res, 4096);
        m.preview_res = 8192;
        migrate(&mut m).unwrap();
        assert_eq!(m.preview_res, 4096);
    }

    #[test]
    fn the_view_keeps_its_air_and_water() {
        let v: ViewMeta = toml::from_str(
            "haze = 0.9\nvalley_fog = 80.0\nairless = true\nvisibility = 12000.0\n\
             water_colour = [0.03, 0.22, 0.42]\nwater_clarity = 25.0\nsurf = 0.9\n",
        )
        .unwrap();
        assert_eq!(v.visibility, Some(12000.0));
        assert_eq!(v.water_colour, Some([0.03, 0.22, 0.42]));
        assert_eq!(v.water_clarity, Some(25.0));
        assert_eq!(
            (v.surf, v.valley_fog, v.airless),
            (Some(0.9), Some(80.0), Some(true))
        );
        assert_eq!(
            toml::from_str::<ViewMeta>(&toml::to_string(&v).unwrap()).unwrap(),
            v
        );
        // Left out, they stay out.
        let plain: ViewMeta = toml::from_str("haze = 1.0\n").unwrap();
        assert!(!toml::to_string(&plain).unwrap().contains("water"));
        assert!(!toml::to_string(&plain).unwrap().contains("visibility"));
    }

    fn sample() -> Project {
        let mut p = Project::new("Test Island");
        let g = &mut p.graph;
        let h = &mut p.history;
        let a = Node {
            id: g.alloc_id(),
            type_id: "fractal_noise".into(),
            params: Params::from([
                ("height".to_string(), ParamValue::Float(800.0)),
                ("seed".to_string(), ParamValue::Int(3)),
            ]),
            pos: [10.0, 20.0],
            bypass: false,
            note: String::new(),
            locked: false,
            frozen: false,
        };
        let b = Node {
            id: g.alloc_id(),
            type_id: "terrace".into(),
            params: Params::from([("step".to_string(), ParamValue::Float(100.0))]),
            pos: [300.0, 20.0],
            bypass: true,
            note: "steps".into(),
            locked: false,
            frozen: false,
        };
        let (ai, bi) = (a.id, b.id);
        h.apply_captioned(g, Action::AddNode { node: a }, "Start with hills")
            .unwrap();
        h.apply(g, Action::AddNode { node: b }).unwrap();
        h.apply(
            g,
            Action::Connect {
                wire: Wire {
                    from: PinRef { node: ai, pin: 0 },
                    to: PinRef { node: bi, pin: 0 },
                },
            },
        )
        .unwrap();
        h.apply(
            g,
            Action::SetOutput {
                old: None,
                new: Some(bi),
            },
        )
        .unwrap();
        p.promoted.push(Promoted {
            node: ai,
            param: "height".into(),
            label: "Hill height".into(),
            min: 0.0,
            max: 2000.0,
            unit: Unit::Metres,
            help: String::new(),
            section: None,
        });
        p.meta.attribution.push("Test data".into());
        p
    }

    #[test]
    fn a_project_saved_with_one_river_width_loads_with_start_and_mouth_width() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = sample();
        let mut params = tir_core::Params::new();
        params.insert("width".into(), tir_core::ParamValue::Float(25.0));
        let rivers = p.graph.add_node("rivers", params, [0.0, 0.0]);
        for param in ["width", "depth"] {
            p.promoted.push(Promoted {
                node: rivers,
                param: param.into(),
                label: "River".into(),
                min: 1.0,
                max: 100.0,
                unit: Unit::Metres,
                help: String::new(),
                section: None,
            });
        }
        p.save(dir.path()).unwrap();
        let q = Project::load(dir.path()).unwrap();
        let n = &q.graph.nodes[&rivers];
        assert!(!n.params.contains_key("width"));
        assert_eq!(n.params["start_width"].as_f32(), 25.0);
        assert_eq!(n.params["mouth_width"].as_f32(), 125.0);
        let names: Vec<_> = q
            .promoted
            .iter()
            .filter(|s| s.node == rivers)
            .map(|s| s.param.as_str())
            .collect();
        assert_eq!(names, ["mouth_width", "depth"]);
    }

    #[test]
    fn round_trip_is_identical() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = sample();
        p.save(dir.path()).unwrap();
        let q = Project::load(dir.path()).unwrap();
        assert_eq!(p.graph, q.graph);
        assert_eq!(p.meta, q.meta);
        assert_eq!(p.promoted, q.promoted);
        assert_eq!(p.history.log, q.history.log);
        // Replaying the loaded log rebuilds the same graph.
        assert_eq!(History::replay(&q.history.log, None).unwrap(), q.graph);
        assert!(dir.path().join(".gitignore").exists());
        // Saving twice gives byte-identical files (deterministic ordering).
        let g1 = std::fs::read_to_string(dir.path().join("graph.toml")).unwrap();
        let mut q = q;
        q.save(dir.path()).unwrap();
        let g2 = std::fs::read_to_string(dir.path().join("graph.toml")).unwrap();
        assert_eq!(g1, g2);
    }

    #[test]
    fn the_build_format_and_size_are_kept_with_the_project() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = sample();
        p.meta.build_res = 4033;
        p.meta.build_format = "exr".into();
        p.save(dir.path()).unwrap();
        let q = Project::load(dir.path()).unwrap();
        assert_eq!(
            (q.meta.build_res, q.meta.build_format.as_str()),
            (4033, "exr")
        );
        // A project with the default format does not write the line at all.
        let mut plain = sample();
        plain.save(dir.path()).unwrap();
        let text = std::fs::read_to_string(dir.path().join("project.toml")).unwrap();
        assert!(!text.contains("build_format"));
    }

    #[test]
    fn painted_strokes_round_trip_through_graph_toml_and_history() {
        use tir_core::{Falloff, Stroke, StrokeList, StrokeMode};
        let mut p = sample();
        let id = p.graph.alloc_id();
        let node = Node {
            id,
            type_id: "paint_mask".into(),
            params: Params::from([
                (
                    "strokes".to_string(),
                    ParamValue::Strokes(StrokeList::default()),
                ),
                ("radius_m".to_string(), ParamValue::Float(150.0)),
            ]),
            pos: [0.0, 300.0],
            bypass: false,
            note: String::new(),
            locked: false,
            frozen: false,
        };
        p.history
            .apply(&mut p.graph, Action::AddNode { node })
            .unwrap();
        let strokes = [
            Stroke {
                mode: StrokeMode::Paint,
                radius_m: 150.0,
                strength: 1.0,
                hardness: 0.3,
                falloff: Falloff::Smooth,
                points: vec![[1200.25, 800.5], [1300.0, 812.75], [1410.5, 840.0]],
                breaks: vec![],
            },
            Stroke {
                mode: StrokeMode::Erase,
                radius_m: 60.0,
                strength: 0.5,
                hardness: 0.0,
                falloff: Falloff::Sharp,
                points: vec![[1300.0, 812.75]],
                breaks: vec![],
            },
        ];
        for s in strokes.clone() {
            p.history
                .apply(
                    &mut p.graph,
                    Action::AddStroke {
                        node: id,
                        stroke: s,
                    },
                )
                .unwrap();
        }
        let dir = tempfile::tempdir().unwrap();
        p.save(dir.path()).unwrap();
        let text = std::fs::read_to_string(dir.path().join("graph.toml")).unwrap();
        assert!(text.contains("mode = \"erase\""), "{text}");
        assert!(
            text.contains(r#"points = "1200.25,800.5 1300,812.75 1410.5,840""#),
            "one line per stroke: {text}"
        );
        let q = Project::load(dir.path()).unwrap();
        assert_eq!(q.graph, p.graph);
        assert_eq!(
            q.graph.nodes[&id].params["strokes"],
            ParamValue::Strokes(StrokeList::new(strokes.to_vec()))
        );
        // The log holds each stroke once, not the whole list again, and replays.
        let ops = std::fs::read_to_string(dir.path().join("history.jsonl")).unwrap();
        assert_eq!(ops.matches(r#""op":"add_stroke""#).count(), 2);
        assert_eq!(History::replay(&q.history.log, None).unwrap(), q.graph);
        // Saving again is byte-identical.
        let mut q = q;
        q.save(dir.path()).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("graph.toml")).unwrap(),
            text
        );
        // A graph from before Paint Mask loads unchanged and still has no strokes anywhere.
        let old = sample().graph_toml().unwrap();
        assert!(!old.contains("strokes"));
        assert_eq!(graph_from_toml(&old).unwrap(), sample().graph);
    }

    #[test]
    fn drawn_paths_round_trip_through_graph_toml_and_history() {
        use tir_core::{PATHS_PARAM, Path, PathList, PathPoint};
        let mut p = sample();
        let id = p.graph.alloc_id();
        let node = Node {
            id,
            type_id: "path".into(),
            params: Params::from([(
                PATHS_PARAM.to_string(),
                ParamValue::Paths(PathList::default()),
            )]),
            pos: [0.0, 300.0],
            bypass: false,
            note: String::new(),
            locked: false,
            frozen: false,
        };
        p.history
            .apply(&mut p.graph, Action::AddNode { node })
            .unwrap();
        let paths = PathList::new(vec![
            Path {
                name: "Main ridge".into(),
                points: vec![
                    PathPoint::new([1200.25, 800.5], 600.0, 450.0),
                    PathPoint::new([2300.0, 1812.75], 900.5, 300.0),
                ],
            },
            Path::named("Spur"),
        ]);
        p.history
            .apply(
                &mut p.graph,
                Action::SetParam {
                    node: id,
                    name: PATHS_PARAM.into(),
                    old: Some(ParamValue::Paths(PathList::default())),
                    new: ParamValue::Paths(paths.clone()),
                },
            )
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        p.save(dir.path()).unwrap();
        let text = std::fs::read_to_string(dir.path().join("graph.toml")).unwrap();
        assert!(
            text.contains(r#"points = "1200.25,800.5,600,450 2300,1812.75,900.5,300""#),
            "one line per path: {text}"
        );
        assert!(text.contains(r#"name = "Spur""#), "{text}");
        let q = Project::load(dir.path()).unwrap();
        assert_eq!(q.graph, p.graph);
        assert_eq!(
            q.graph.nodes[&id].params[PATHS_PARAM],
            ParamValue::Paths(paths)
        );
        assert_eq!(History::replay(&q.history.log, None).unwrap(), q.graph);
        let mut q = q;
        q.save(dir.path()).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("graph.toml")).unwrap(),
            text,
            "saving again is byte-identical"
        );
        // A graph from before paths loads unchanged and has none.
        let old = sample().graph_toml().unwrap();
        assert!(!old.contains("paths"));
        assert_eq!(graph_from_toml(&old).unwrap(), sample().graph);
    }

    #[test]
    fn shapes_round_trip_through_graph_toml_and_unreadable_ones_are_counted() {
        use tir_core::{SHAPES_PARAM, Shape, ShapeKind, ShapeList, ShapeMode};
        let mut p = sample();
        let mut ring = Shape::default_at(ShapeKind::Ring, [1200.25, 800.5], 35.5, 2);
        ring.mode = ShapeMode::Raise;
        ring.turn_deg = 45.0;
        let shapes = ShapeList::new(vec![
            Shape::default_at(ShapeKind::Sphere, [4000.0, 4000.0], 0.0, 1),
            ring,
        ]);
        let id = p.graph.add_node(
            "shapes",
            Params::from([(SHAPES_PARAM.into(), ParamValue::Shapes(shapes.clone()))]),
            [0.0; 2],
        );
        let empty = p.graph.add_node(
            "shapes",
            Params::from([(
                SHAPES_PARAM.into(),
                ParamValue::Shapes(ShapeList::default()),
            )]),
            [0.0; 2],
        );
        let dir = tempfile::tempdir().unwrap();
        p.save(dir.path()).unwrap();
        let text = std::fs::read_to_string(dir.path().join("graph.toml")).unwrap();
        assert!(text.contains("[[nodes.params.shapes.shape]]"), "{text}");
        assert!(text.contains(r#"kind = "ring""#), "{text}");
        assert!(text.contains(r#"mode = "raise""#), "{text}");
        assert!(text.contains("width_m = 2000.0"), "{text}");
        let q = Project::load(dir.path()).unwrap();
        assert!(q.load_warnings.is_empty(), "{:?}", q.load_warnings);
        assert_eq!(q.graph, p.graph);
        assert_eq!(
            q.graph.nodes[&id].params[SHAPES_PARAM],
            ParamValue::Shapes(shapes)
        );
        assert_eq!(
            q.graph.nodes[&empty].params[SHAPES_PARAM],
            ParamValue::Shapes(ShapeList::default()),
            "an empty list reads back as shapes, not paths"
        );
        let mut q = q;
        q.save(dir.path()).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("graph.toml")).unwrap(),
            text,
            "saving again is byte-identical"
        );
        // A shape of an unknown kind is left out and counted in the warnings.
        let mut raw: toml::Table = text.parse().unwrap();
        for n in raw["nodes"].as_array_mut().unwrap() {
            if n["id"].as_integer().unwrap() as u64 == id.0 {
                let list = n["params"]["shapes"]["shape"].as_array_mut().unwrap();
                list[0]["kind"] = "pyramid".into();
            }
        }
        let text = toml::to_string(&raw).unwrap();
        std::fs::write(dir.path().join("graph.toml"), &text).unwrap();
        let r = Project::load(dir.path()).unwrap();
        let w = &r.load_warnings;
        assert_eq!(w.len(), 1, "{w:?}");
        assert!(w[0].contains("1 shape(s)"), "{w:?}");
        let list = r.graph.nodes[&id].params[SHAPES_PARAM].shapes().unwrap();
        assert_eq!(list.len(), 1, "the readable shape is kept");
        assert_eq!(list.0[0].kind, ShapeKind::Ring);
    }

    #[test]
    fn sculpt_strokes_round_trip_through_graph_toml_beside_every_other_list() {
        use tir_core::{
            Falloff, PATHS_PARAM, Path, PathList, PathPoint, SCULPT_PARAM, SHAPES_PARAM,
            SculptList, SculptStroke, SculptTool, Shape, ShapeKind, ShapeList, Stroke, StrokeList,
        };
        let mut p = sample();
        let mut flat = SculptStroke {
            points: vec![[100.5, 200.25], [300.0, 400.0]],
            ..SculptStroke::new(SculptTool::Flatten)
        };
        flat.level_m = 42.5;
        flat.falloff = Falloff::Linear;
        let sculpt = SculptList::new(vec![
            flat,
            SculptStroke {
                points: vec![[1.0, 2.0]],
                ..SculptStroke::new(SculptTool::Push)
            },
        ]);
        let stroke: Stroke = serde_json::from_str(r#"{"points":"1,2 3,4"}"#).unwrap();
        // One node of each list kind, each full and empty: none may read back as another.
        let lists = [
            ("sculpt", SCULPT_PARAM, ParamValue::Sculpt(sculpt.clone())),
            (
                "sculpt",
                SCULPT_PARAM,
                ParamValue::Sculpt(SculptList::default()),
            ),
            (
                "paint_mask",
                "strokes",
                ParamValue::Strokes(StrokeList::new(vec![stroke])),
            ),
            (
                "paint_mask",
                "strokes",
                ParamValue::Strokes(StrokeList::default()),
            ),
            (
                "shapes",
                SHAPES_PARAM,
                ParamValue::Shapes(ShapeList::new(vec![Shape::default_at(
                    ShapeKind::Box,
                    [5.0, 6.0],
                    0.0,
                    1,
                )])),
            ),
            (
                "shapes",
                SHAPES_PARAM,
                ParamValue::Shapes(ShapeList::default()),
            ),
            (
                "path",
                PATHS_PARAM,
                ParamValue::Paths(PathList::new(vec![Path {
                    name: "Ridge".into(),
                    points: vec![PathPoint::new([1.0, 2.0], 300.0, 400.0)],
                }])),
            ),
            ("path", PATHS_PARAM, ParamValue::Paths(PathList::default())),
        ];
        let ids: Vec<_> = lists
            .iter()
            .map(|(ty, name, v)| {
                p.graph
                    .add_node(ty, Params::from([((*name).into(), v.clone())]), [0.0; 2])
            })
            .collect();
        let dir = tempfile::tempdir().unwrap();
        p.save(dir.path()).unwrap();
        let text = std::fs::read_to_string(dir.path().join("graph.toml")).unwrap();
        assert!(text.contains("[[nodes.params.strokes.sculpt]]"), "{text}");
        assert!(text.contains(r#"tool = "flatten""#), "{text}");
        assert!(text.contains("level_m = 42.5"), "{text}");
        assert!(
            text.contains(r#"points = "100.5,200.25 300,400""#),
            "{text}"
        );
        let q = Project::load(dir.path()).unwrap();
        assert!(q.load_warnings.is_empty(), "{:?}", q.load_warnings);
        assert_eq!(q.graph, p.graph);
        for (id, (ty, name, v)) in ids.iter().zip(&lists) {
            assert_eq!(&q.graph.nodes[id].params[*name], v, "{ty}");
        }
        let mut q = q;
        q.save(dir.path()).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("graph.toml")).unwrap(),
            text,
            "saving again is byte-identical"
        );
        // A stroke with a tool this Tír does not know is left out and counted.
        let mut raw: toml::Table = text.parse().unwrap();
        for n in raw["nodes"].as_array_mut().unwrap() {
            if n["id"].as_integer().unwrap() as u64 == ids[0].0 {
                let list = n["params"]["strokes"]["sculpt"].as_array_mut().unwrap();
                list[0]["tool"] = "twist".into();
            }
        }
        let text = toml::to_string(&raw).unwrap();
        std::fs::write(dir.path().join("graph.toml"), &text).unwrap();
        let r = Project::load(dir.path()).unwrap();
        let w = &r.load_warnings;
        assert_eq!(w.len(), 1, "{w:?}");
        assert!(w[0].contains("1 sculpt stroke(s)"), "{w:?}");
        let list = r.graph.nodes[&ids[0]].params[SCULPT_PARAM]
            .sculpt()
            .unwrap();
        assert_eq!(list.len(), 1, "the readable stroke is kept");
        assert_eq!(list.0[0].tool, SculptTool::Push);
    }

    #[test]
    fn a_hand_edited_path_with_bad_numbers_does_not_stop_the_graph_loading() {
        let text = r#"
next_id = 2

[[nodes]]
id = 1
type = "path"

[nodes.params]
profile = "Canyon"

[[nodes.params.paths.path]]
name = "Ridge"
points = "10,20,300,400 30,40"

[[nodes.params.paths.path]]
name = "Broken"
points = "1;2"

[[nodes.params.paths.path]]
points = [[5, 5], [50, 60, 200]]
"#;
        let g = graph_from_toml(text).unwrap();
        let list = g.nodes[&NodeId(1)].params[tir_core::PATHS_PARAM]
            .paths()
            .unwrap()
            .clone();
        assert_eq!(list.len(), 2, "the unreadable path is left out");
        assert_eq!(list.0[0].name, "Ridge");
        assert_eq!(list.0[0].points.len(), 2);
        assert_eq!(
            list.0[0].points[1].width_m,
            tir_core::paths::DEFAULT_WIDTH_M
        );
        assert_eq!(list.0[1].name, "Path");
        assert_eq!(list.0[1].points[1].width_m, 200.0);
        // The unknown profile is kept as written; the node's schema reads it as the default.
        assert_eq!(
            g.nodes[&NodeId(1)].params["profile"],
            ParamValue::Enum("Canyon".into())
        );
    }

    #[test]
    fn a_hand_edited_stroke_with_missing_or_bad_numbers_does_not_stop_the_graph_loading() {
        let text = r#"
next_id = 2

[[nodes]]
id = 1
type = "paint_mask"

[nodes.params]
radius_m = 150.0

[[nodes.params.strokes]]
points = "10,20 30,40"

[[nodes.params.strokes]]
mode = "erase"
points = "1;2"

[[nodes.params.strokes]]
mode = "smooth"
radius_m = 80.0
points = "5,5"
"#;
        let g = graph_from_toml(text).unwrap();
        let list = g.nodes[&NodeId(1)].params["strokes"]
            .strokes()
            .unwrap()
            .clone();
        assert_eq!(list.len(), 2, "the unreadable stroke is left out");
        assert_eq!(list.0[0].radius_m, tir_core::strokes::DEFAULT_RADIUS_M);
        assert_eq!(list.0[0].strength, 1.0);
        assert_eq!(list.0[1].radius_m, 80.0);
        // The brush setting a graph from before the brush moved out still has is ignored.
        assert!(g.nodes[&NodeId(1)].params.contains_key("radius_m"));
    }

    #[test]
    fn unreadable_brushes_are_left_out_and_removed_nodes_lose_theirs_on_save() {
        use tir_core::Falloff;
        let mut p = sample();
        let text = format!(
            "{}\n[brushes.1]\nradius_m = 300.0\nfalloff = \"wobbly\"\n\n[brushes.2]\nradius_m = \"big\"\n\n[brushes.3]\nstrength = true\n",
            p.project_toml().unwrap()
        );
        let meta: ProjectMeta = toml::from_str(&text).expect("the project still opens");
        assert_eq!(meta.brushes.len(), 1, "{:?}", meta.brushes);
        let b = meta.brushes["1"];
        assert_eq!(b.radius_m, 300.0);
        assert_eq!(
            b.falloff,
            Falloff::default(),
            "an unknown edge reads as the default"
        );
        // Saving keeps the brushes of nodes in the graph and drops the rest.
        p.meta.brushes = meta.brushes;
        p.meta.brushes.insert("99".into(), Default::default());
        p.meta
            .brushes
            .insert("not a node".into(), Default::default());
        let undo = p.history.undo_depth();
        let dir = tempfile::tempdir().unwrap();
        p.save(dir.path()).unwrap();
        assert_eq!(p.meta.brushes.keys().collect::<Vec<_>>(), ["1"]);
        assert_eq!(p.history.undo_depth(), undo, "undo is untouched");
        let back = Project::load(dir.path()).unwrap();
        assert_eq!(back.meta.brushes, p.meta.brushes);
        assert!(back.load_warnings.is_empty());
        // Opened from disk, each brush left out is a load warning, and the original file is
        // kept beside the project when the repair is saved.
        std::fs::write(dir.path().join("project.toml"), &text).unwrap();
        let mut q = Project::load(dir.path()).unwrap();
        let w = &q.load_warnings;
        assert_eq!(w.len(), 2, "{w:?}");
        assert!(w.iter().any(|w| w.contains("brush for node 2")), "{w:?}");
        assert!(w.iter().any(|w| w.contains("brush for node 3")), "{w:?}");
        q.save(dir.path()).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("project.toml.damaged")).unwrap(),
            text
        );
        assert!(Project::load(dir.path()).unwrap().load_warnings.is_empty());
    }

    #[test]
    fn size_in_unreal_is_saved_only_when_not_real_size() {
        let mut p = sample();
        let real = p.project_toml().unwrap();
        assert!(!real.contains("scale"), "{real}");
        p.meta.ue.scale = 0.25;
        let small = p.project_toml().unwrap();
        assert!(small.contains("scale = 0.25"), "{small}");
        let mut back: ProjectMeta = toml::from_str(&small).unwrap();
        migrate(&mut back).unwrap();
        assert_eq!(back.ue.scale, 0.25);
        // A project.toml written before the setting existed is real size.
        let mut old: ProjectMeta = toml::from_str(&real).unwrap();
        migrate(&mut old).unwrap();
        assert_eq!(old.ue.scale, 1.0);
        // Hand-edited nonsense is brought into range, never refused.
        for (bad, want) in [(f32::NAN, 1.0), (0.0, MIN_UE_SCALE), (1e9, MAX_UE_SCALE)] {
            let mut m = p.meta.clone();
            m.ue.scale = bad;
            migrate(&mut m).unwrap();
            assert_eq!(m.ue.scale, want, "{bad}");
        }
    }

    #[test]
    fn road_meshes_are_off_by_default_and_saved_only_when_on() {
        let mut p = sample();
        let off = p.project_toml().unwrap();
        assert!(!off.contains("road_meshes"), "{off}");
        assert!(!toml::from_str::<ProjectMeta>(&off).unwrap().ue.road_meshes);
        p.meta.ue.road_meshes = true;
        let on = p.project_toml().unwrap();
        assert!(on.contains("road_meshes = true"), "{on}");
        assert!(toml::from_str::<ProjectMeta>(&on).unwrap().ue.road_meshes);
    }

    #[test]
    fn a_chosen_section_is_saved_and_an_unset_one_is_not_written() {
        let mut p = sample();
        let plain = p.promoted_toml().unwrap();
        assert!(!plain.contains("section"), "{plain}");
        p.promoted[0].section = Some(Section::Erosion);
        let s = p.promoted_toml().unwrap();
        assert!(s.contains("section = \"erosion\""), "{s}");
        assert_eq!(promoted_from_toml(&s).unwrap(), p.promoted);
        assert_eq!(
            promoted_from_toml(&plain).unwrap()[0].node,
            NodeId(1),
            "files without sections still load"
        );
    }

    #[test]
    fn history_keeps_the_lines_before_the_first_bad_one_and_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = sample();
        p.save(dir.path()).unwrap();
        assert!(p.load_warnings.is_empty());
        let good = std::fs::read_to_string(dir.path().join("history.jsonl")).unwrap();
        let n = p.history.log.len();
        assert!(n >= 2);
        // A torn last line: everything before it is kept.
        let torn = format!("{good}{{\"half\": \n");
        std::fs::write(dir.path().join("history.jsonl"), &torn).unwrap();
        let q = Project::load(dir.path()).unwrap();
        assert_eq!(q.history.log.len(), n);
        assert_eq!(q.load_warnings.len(), 1, "{:?}", q.load_warnings);
        assert!(q.load_warnings[0].contains("history.jsonl"));
        // A hole in the middle: the log stops there, as a replay of a log with a hole would
        // build a different graph.
        let mut lines: Vec<&str> = good.lines().collect();
        lines.insert(1, "{not json");
        std::fs::write(dir.path().join("history.jsonl"), lines.join("\n")).unwrap();
        let mut q = Project::load(dir.path()).unwrap();
        assert_eq!(q.history.log.len(), 1);
        assert!(
            q.load_warnings[0].contains("line 2"),
            "{:?}",
            q.load_warnings
        );
        assert!(History::replay(&q.history.log, None).is_ok());
        // Saving keeps the damaged original beside the project, once.
        q.save(dir.path()).unwrap();
        let kept = std::fs::read_to_string(dir.path().join("history.jsonl.damaged")).unwrap();
        assert!(kept.contains("{not json"));
        let healthy = Project::load(dir.path()).unwrap();
        assert!(healthy.load_warnings.is_empty());
        assert_eq!(healthy.history.log.len(), 1);
    }

    #[test]
    fn history_time_keeps_rising_across_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = sample();
        // An earlier session ran for an hour.
        for (i, e) in p.history.log.iter_mut().enumerate() {
            e.t = 3600.0 + i as f64;
        }
        let before = p.history.log.len();
        let last_t = p.history.log.last().unwrap().t;
        p.save(dir.path()).unwrap();
        let mut q = Project::load(dir.path()).unwrap();
        for _ in 0..2 {
            // Two saves: entries are offset once, not once per save.
            let n = q.graph.next_id;
            let node = Node {
                id: NodeId(n),
                type_id: "fractal_noise".into(),
                params: Params::new(),
                pos: [0.0, 0.0],
                bypass: false,
                note: String::new(),
                locked: false,
                frozen: false,
            };
            q.graph.next_id = n + 1;
            q.history
                .apply(&mut q.graph, Action::AddNode { node })
                .unwrap();
            // Timed on from the loaded log in memory already, not only once saved.
            assert!(q.history.log.last().unwrap().t >= last_t);
            q.save(dir.path()).unwrap();
        }
        let r = Project::load(dir.path()).unwrap();
        assert_eq!(r.history.log.len(), before + 2);
        assert!(
            r.history.log.windows(2).all(|w| w[0].t <= w[1].t),
            "{:?}",
            r.history.log.iter().map(|e| e.t).collect::<Vec<_>>()
        );
        assert!(r.history.log[before].t >= last_t);
        assert!(r.history.log[before + 1].t < last_t + 60.0);
    }

    #[test]
    fn an_unreadable_history_file_is_kept_and_reported() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = sample();
        p.save(dir.path()).unwrap();
        // A folder where the file should be: reading fails with something other than NotFound.
        std::fs::remove_file(dir.path().join("history.jsonl")).unwrap();
        std::fs::create_dir(dir.path().join("history.jsonl")).unwrap();
        let mut q = Project::load(dir.path()).unwrap();
        assert!(q.history.log.is_empty());
        assert!(q.load_warnings[0].contains("history.jsonl"));
        q.save(dir.path()).unwrap();
        assert!(dir.path().join("history.jsonl").is_dir());
    }

    #[test]
    fn a_broken_promoted_file_does_not_stop_the_project_or_get_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = sample();
        p.promoted.push(Promoted {
            node: NodeId(1),
            param: "height".into(),
            label: "Height".into(),
            min: 0.0,
            max: 1000.0,
            unit: Unit::Metres,
            help: String::new(),
            section: None,
        });
        p.save(dir.path()).unwrap();
        std::fs::write(dir.path().join("promoted.toml"), "sliders = [ {{{ nope").unwrap();
        let mut q = Project::load(dir.path()).unwrap();
        assert!(q.promoted.is_empty());
        let err = q.promoted_error.clone().unwrap();
        assert!(err.contains("promoted.toml"), "{err}");
        assert!(q.load_warnings.iter().any(|w| w.contains("sliders")));
        q.save(dir.path()).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("promoted.toml")).unwrap(),
            "sliders = [ {{{ nope"
        );
        // Adding sliders again replaces the broken file and clears the error.
        q.promoted = p.promoted.clone();
        q.save(dir.path()).unwrap();
        assert!(q.promoted_error.is_none());
        let r = Project::load(dir.path()).unwrap();
        assert_eq!(r.promoted, p.promoted);
        assert!(r.promoted_error.is_none() && r.load_warnings.is_empty());
        // A missing file is simply no sliders, with no error.
        std::fs::remove_file(dir.path().join("promoted.toml")).unwrap();
        let s = Project::load(dir.path()).unwrap();
        assert!(s.promoted.is_empty() && s.promoted_error.is_none());
    }

    #[test]
    fn a_failed_save_leaves_the_old_files_whole_and_no_temporaries() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = sample();
        p.save(dir.path()).unwrap();
        let before = std::fs::read_to_string(dir.path().join("graph.toml")).unwrap();
        let project_before = std::fs::read_to_string(dir.path().join("project.toml")).unwrap();
        // The student adds a node, but the disk refuses the history file.
        std::fs::remove_file(dir.path().join("history.jsonl")).unwrap();
        std::fs::create_dir(dir.path().join("history.jsonl")).unwrap();
        std::fs::create_dir(dir.path().join("history.jsonl").join("x")).unwrap();
        p.meta.name = "Renamed".into();
        let n = p.graph.alloc_id();
        p.history
            .apply(
                &mut p.graph,
                Action::AddNode {
                    node: Node {
                        id: n,
                        type_id: "terrace".into(),
                        params: Params::new(),
                        pos: [0.0, 0.0],
                        bypass: false,
                        note: String::new(),
                        locked: false,
                        frozen: false,
                    },
                },
            )
            .unwrap();
        // history_unreadable is false here (it is a fresh in-memory project), so the write is
        // attempted and fails.
        assert!(p.save(dir.path()).is_err());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("project.toml")).unwrap(),
            project_before
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("graph.toml")).unwrap(),
            before
        );
        let stray: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".tmp"))
            .collect();
        assert!(stray.is_empty(), "{stray:?}");
    }

    #[test]
    fn a_damaged_graph_opens_with_warnings_and_keeps_its_original() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = sample();
        p.save(dir.path()).unwrap();
        let g = std::fs::read_to_string(dir.path().join("graph.toml")).unwrap();
        // A wire to a node that is not there, and node 2 written twice.
        let node2 = g
            .split("[[nodes]]")
            .nth(2)
            .unwrap()
            .split("[[wires]]")
            .next();
        let g = g.replacen(
            "[[wires]]",
            &format!(
                "[[nodes]]{}[[wires]]\nfrom = {{ node = 99, pin = 0 }}\nto = {{ node = 2, pin = 0 }}\n\n[[wires]]",
                node2.unwrap()
            ),
            1,
        );
        std::fs::write(dir.path().join("graph.toml"), &g).unwrap();
        let mut q = Project::load(dir.path()).unwrap();
        assert_eq!(q.load_warnings.len(), 2, "{:?}", q.load_warnings);
        assert!(
            q.load_warnings
                .iter()
                .any(|w| w.contains("node 2 appears") && w.contains("first copy"))
        );
        assert!(q.load_warnings.iter().any(|w| w.contains("node 99")));
        // The repair is not saved over the only copy of the damaged file.
        q.save(dir.path()).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("graph.toml.damaged")).unwrap(),
            g
        );
        let r = Project::load(dir.path()).unwrap();
        assert!(r.load_warnings.is_empty());
        // A healthy project has no warnings and no .damaged files.
        let healthy = tempfile::tempdir().unwrap();
        sample().save(healthy.path()).unwrap();
        assert!(
            Project::load(healthy.path())
                .unwrap()
                .load_warnings
                .is_empty()
        );
        assert!(!healthy.path().join("graph.toml.damaged").exists());
        // The text parser reports the same repairs.
        let (_, w) = graph_from_toml_with_warnings(&g).unwrap();
        assert_eq!(w.len(), 2);
    }

    #[test]
    fn graph_toml_is_human_readable() {
        let p = sample();
        let s = p.graph_toml().unwrap();
        assert!(s.contains("[[nodes]]"), "{s}");
        assert!(s.contains("type = \"fractal_noise\""), "{s}");
        assert!(s.contains("height = 800.0"), "{s}");
        assert!(s.contains("[[wires]]"), "{s}");
        assert!(s.contains("bypass = true"), "{s}");
    }

    #[test]
    fn dangling_wires_are_dropped_on_load() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = sample();
        p.save(dir.path()).unwrap();
        let g = std::fs::read_to_string(dir.path().join("graph.toml")).unwrap();
        let g = g.replacen(
            "[[wires]]",
            "[[wires]]\nfrom = { node = 99, pin = 0 }\nto = { node = 2, pin = 0 }\n\n[[wires]]",
            1,
        );
        std::fs::write(dir.path().join("graph.toml"), g).unwrap();
        let q = Project::load(dir.path()).unwrap();
        assert!(
            q.graph
                .wires
                .iter()
                .all(|w| q.graph.nodes.contains_key(&w.from.node))
        );
        assert_eq!(q.graph.wires.len(), 1);
    }

    #[test]
    fn wires_that_do_not_fit_the_node_schemas_are_dropped_with_a_warning() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = sample();
        p.save(dir.path()).unwrap();
        let g = std::fs::read_to_string(dir.path().join("graph.toml")).unwrap();
        // From an output Fractal Noise does not have, and into an input Terrace does not have.
        let g = g.replacen(
            "[[wires]]",
            "[[wires]]\nfrom = { node = 1, pin = 7 }\nto = { node = 2, pin = 0 }\n\n\
             [[wires]]\nfrom = { node = 1, pin = 0 }\nto = { node = 2, pin = 9 }\n\n[[wires]]",
            1,
        );
        std::fs::write(dir.path().join("graph.toml"), &g).unwrap();
        let mut q = Project::load(dir.path()).unwrap();
        assert_eq!(q.load_warnings.len(), 2, "{:?}", q.load_warnings);
        assert!(q.load_warnings.iter().any(|w| w.contains("no output 8")));
        assert!(q.load_warnings.iter().any(|w| w.contains("no input 10")));
        assert_eq!(q.graph.wires, p.graph.wires, "the good wire is kept");
        q.save(dir.path()).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("graph.toml.damaged")).unwrap(),
            g
        );
    }

    #[test]
    fn unreadable_strokes_and_paths_are_counted_in_the_warnings() {
        use tir_core::{Falloff, Path, PathList, PathPoint, Stroke, StrokeList, StrokeMode};
        let dir = tempfile::tempdir().unwrap();
        let mut p = sample();
        let stroke = Stroke {
            mode: StrokeMode::default(),
            radius_m: 50.0,
            strength: 1.0,
            hardness: 0.2,
            falloff: Falloff::default(),
            points: vec![[10.0, 20.0]],
            breaks: vec![],
        };
        let path = Path {
            name: "Road".into(),
            points: vec![PathPoint::new([0.0, 0.0], 30.0, 2.0)],
        };
        let paint = p.graph.add_node(
            "paint_mask",
            Params::from([(
                "strokes".into(),
                ParamValue::Strokes(StrokeList::new(vec![stroke.clone(), stroke])),
            )]),
            [0.0; 2],
        );
        let road = p.graph.add_node(
            "path",
            Params::from([("paths".into(), ParamValue::Paths(PathList::new(vec![path])))]),
            [0.0; 2],
        );
        p.save(dir.path()).unwrap();
        assert!(Project::load(dir.path()).unwrap().load_warnings.is_empty());
        // Damage one stroke and add a path that is not one.
        let mut raw: toml::Table = std::fs::read_to_string(dir.path().join("graph.toml"))
            .unwrap()
            .parse()
            .unwrap();
        for n in raw["nodes"].as_array_mut().unwrap() {
            let id = n["id"].as_integer().unwrap() as u64;
            let params = &mut n["params"];
            if id == paint.0 {
                params["strokes"].as_array_mut().unwrap()[1] = "smudge".into();
            } else if id == road.0 {
                let list = params["paths"]["path"].as_array_mut().unwrap();
                list.push(toml::Value::Integer(5));
            }
        }
        let text = toml::to_string(&raw).unwrap();
        std::fs::write(dir.path().join("graph.toml"), &text).unwrap();
        let q = Project::load(dir.path()).unwrap();
        let w = &q.load_warnings;
        assert_eq!(w.len(), 2, "{w:?}");
        assert!(w.iter().any(|w| w.contains("1 painted stroke(s)")), "{w:?}");
        assert!(w.iter().any(|w| w.contains("1 drawn path(s)")), "{w:?}");
        let strokes = q.graph.nodes[&paint].params["strokes"].strokes().unwrap();
        assert_eq!(strokes.len(), 1, "the readable stroke is kept");
        assert_eq!(graph_from_toml_with_warnings(&text).unwrap().1.len(), 2);
    }

    #[test]
    fn based_on_round_trips_and_is_absent_when_unset() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = sample();
        assert!(!p.project_toml().unwrap().contains("based_on"));
        p.meta.based_on = Some(BasedOn {
            kind: "scene".into(),
            slug: "river-gorge".into(),
            version: "0.1.0".into(),
            hash: "0123456789abcdef".into(),
        });
        p.save(dir.path()).unwrap();
        let text = std::fs::read_to_string(dir.path().join("project.toml")).unwrap();
        assert!(text.contains("[based_on]"), "{text}");
        let q = Project::load(dir.path()).unwrap();
        assert_eq!(q.meta.based_on, p.meta.based_on);
    }

    #[test]
    fn groups_round_trip_through_graph_toml_and_history() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = sample();
        assert!(!p.graph_toml().unwrap().contains("group"));
        let (a, b) = (NodeId(1), NodeId(2));
        let mut grp = Group::new(p.graph.next_group_id(), "Hills", [a, b]);
        grp.exit = Some(PinRef { node: b, pin: 0 });
        p.history
            .apply(&mut p.graph, Action::CreateGroup { group: grp.clone() })
            .unwrap();
        let mut renamed = grp.clone();
        renamed.name = "Terraced hills".into();
        renamed.collapsed = true;
        p.history
            .apply(
                &mut p.graph,
                Action::SetGroup {
                    old: grp.clone(),
                    new: renamed.clone(),
                },
            )
            .unwrap();
        let removed = Action::remove_node(&p.graph, b).unwrap();
        p.history.apply(&mut p.graph, removed).unwrap();
        p.history.undo(&mut p.graph).unwrap();
        p.save(dir.path()).unwrap();
        let text = std::fs::read_to_string(dir.path().join("graph.toml")).unwrap();
        assert!(text.contains("[[group]]"), "{text}");
        let q = Project::load(dir.path()).unwrap();
        assert_eq!(q.graph, p.graph);
        assert_eq!(q.history.log, p.history.log);
        assert_eq!(History::replay(&q.history.log, None).unwrap(), q.graph);
        // Ungrouping writes the file without groups again.
        let un = Action::DeleteGroup {
            group: q.graph.groups.values().next().unwrap().clone(),
        };
        let mut q = q;
        q.history.apply(&mut q.graph, un).unwrap();
        assert_eq!(q.graph_toml().unwrap(), sample().graph_toml().unwrap());
    }

    #[test]
    fn materials_round_trip_and_are_absent_until_used() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = sample();
        p.save(dir.path()).unwrap();
        assert!(!dir.path().join("materials.toml").exists());
        assert!(!dir.path().join("materials").exists());
        let mut m = Materials::starter();
        m.layers[2].mask = tir_core::LayerMask::Node {
            node: NodeId(2),
            pin: 1,
        };
        m.layers[1].blend = tir_core::Blend::Height;
        m.layers[0].tint = [0.9, 1.0, 0.8];
        p.materials = Some(m.clone());
        p.save(dir.path()).unwrap();
        let text = std::fs::read_to_string(dir.path().join("materials.toml")).unwrap();
        assert!(
            text.contains("[[layer]]") && text.contains("tiling_m = 4.0"),
            "{text}"
        );
        assert!(text.contains("blend = \"height\""), "{text}");
        // The starter textures were copied in on first use.
        for (_, _, path) in tir_core::material::STARTER_TEXTURES {
            assert!(dir.path().join(path).is_file(), "{path}");
        }
        let q = Project::load(dir.path()).unwrap();
        assert_eq!(q.materials, Some(m));
        // Saving again gives the same text.
        let mut q = q;
        q.save(dir.path()).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("materials.toml")).unwrap(),
            text
        );
        // The plan's hand-written form reads too.
        let hand = r#"
[[layer]]
name = "Grass"
mask = { surface = ["Grass", "Soil", "Riverbed", "Sand"] }
albedo = "materials/grass_albedo.jpg"
tiling_m = 4.0
tint = [1.0, 1.0, 1.0]
roughness_scale = 1.0
blend = "weight"
sharpness = 0.5

[[layer]]
name = "Cliffs"
mask = { node = 12, pin = 0 }
"#;
        let h = materials_from_toml(hand).unwrap().unwrap();
        assert_eq!(h.layers.len(), 2);
        assert_eq!(
            h.layers[1].mask,
            tir_core::LayerMask::Node {
                node: NodeId(12),
                pin: 0
            }
        );
        assert_eq!(h.layers[1].tiling_m, 4.0);
        assert_eq!(materials_from_toml("").unwrap(), None);
        // Removing the material removes the file.
        q.materials = None;
        q.save(dir.path()).unwrap();
        assert!(!dir.path().join("materials.toml").exists());
        assert_eq!(Project::load(dir.path()).unwrap().materials, None);
    }

    #[test]
    fn height_and_roughness_channel_are_read_checked_and_left_out_when_unset() {
        use tir_core::RoughnessChannel;
        let plain = materials_to_toml(&Materials::starter()).unwrap();
        assert!(!plain.contains("height") && !plain.contains("roughness_channel"));
        let text = "[[layer]]
name = \"Rock\"
height = \"materials/h.png\"
                    roughness_channel = \"g\"
                    [[layer]]
name = \"Bad\"
height = \"../outside.png\"
";
        let m = materials_from_toml(text).unwrap().unwrap();
        assert_eq!(m.layers[0].height.as_deref(), Some("materials/h.png"));
        assert_eq!(m.layers[0].roughness_channel, RoughnessChannel::G);
        // A height file outside the project folder is dropped, like any other texture.
        assert_eq!(m.layers[1].height, None);
        assert_eq!(m.layers[1].roughness_channel, RoughnessChannel::R);
        let back = materials_from_toml(&materials_to_toml(&m).unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(back, m);
        // Any channel but r or g is an error the panel reports, not a silent default.
        assert!(
            materials_from_toml(
                "[[layer]]
name = \"A\"
roughness_channel = \"b\"
"
            )
            .is_err()
        );
    }

    #[test]
    fn a_broken_material_file_does_not_stop_the_project_or_get_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = sample();
        p.save(dir.path()).unwrap();
        let mat = dir.path().join("materials.toml");
        let broken = "[[layer]]\nname = \"Grass\"\ntiling_m = \"four\"\n";
        std::fs::write(&mat, broken).unwrap();
        let mut q = Project::load(dir.path()).unwrap();
        assert_eq!(q.graph_toml().unwrap(), p.graph_toml().unwrap());
        assert_eq!(q.materials, None);
        assert!(
            q.materials_error
                .as_deref()
                .unwrap()
                .contains("materials.toml"),
            "{:?}",
            q.materials_error
        );
        // Saving keeps the file as it was.
        q.save(dir.path()).unwrap();
        assert_eq!(std::fs::read_to_string(&mat).unwrap(), broken);
        // A new material replaces it.
        q.materials = Some(Materials::starter());
        q.save(dir.path()).unwrap();
        assert!(q.materials_error.is_none());
        let r = Project::load(dir.path()).unwrap();
        assert_eq!(r.materials, Some(Materials::starter()));
    }

    #[test]
    fn an_old_height_into_mask_wire_gets_a_normalize_and_cooks_as_it_did() {
        use std::sync::Arc;
        use tir_core::{CancelToken, CookTarget, Engine, Value};
        let reg = tir_nodes::registry();
        let mut p = Project::new("Old masks");
        let g = &mut p.graph;
        let noise = g.add_node(
            "fractal_noise",
            reg.schema("fractal_noise").unwrap().default_params(),
            [0.0, 0.0],
        );
        let plateau = g.add_node(
            "plateau",
            reg.schema("plateau").unwrap().default_params(),
            [400.0, 0.0],
        );
        let pin = |node, pin| PinRef { node, pin };
        g.connect(pin(noise, 0), pin(plateau, 0)).unwrap();
        g.output = Some(plateau);
        let dir = tempfile::tempdir().unwrap();
        p.save(dir.path()).unwrap();
        // Saved by a Tír before format 2.
        let meta = dir.path().join("project.toml");
        let s = std::fs::read_to_string(&meta)
            .unwrap()
            .replace(&format!("format = {FORMAT_VERSION}"), "format = 1");
        std::fs::write(&meta, s).unwrap();

        let q = Project::load(dir.path()).unwrap();
        assert_eq!(
            q.load_warnings,
            vec![
                "Inserted Normalize between Fractal Noise and Plateau’s mask so the mask means what it did when the project was saved."
                    .to_string()
            ]
        );
        let norm = q
            .graph
            .nodes
            .values()
            .find(|n| n.type_id == "normalize")
            .unwrap()
            .id;
        assert_eq!(
            q.graph.input_wire(pin(norm, 0)).unwrap().from,
            pin(noise, 0)
        );
        assert_eq!(
            q.graph.input_wire(pin(plateau, 0)).unwrap().from,
            pin(norm, tir_core::height_mask::NORMALIZE_MASK_OUT)
        );

        // The plateau cooks byte for byte as it did when the wire scaled the height to 0..1
        // over its own range.
        let engine = Engine::new(Arc::new(tir_nodes::registry()));
        let t = CookTarget::square(65, Extent::square(4000.0));
        let cook = |g: &Graph, id| engine.cook(g, id, &t, &CancelToken::new(), None).unwrap().0;
        let land = cook(&q.graph, noise)[0].field().unwrap().clone();
        let old_mask = Value::Mask(Arc::new(land.normalised()));
        let cancel = CancelToken::new();
        let ctx = tir_core::CookCtx {
            w: t.w,
            h: t.h,
            extent: t.extent,
            cancel: &cancel,
            backend: None,
            project_dir: None,
        };
        let schema = reg.schema("plateau").unwrap();
        let old = reg
            .get("plateau")
            .unwrap()
            .cook(
                &ctx,
                &[Some(old_mask)],
                &schema.normalise_params(&q.graph.nodes[&plateau].params),
            )
            .unwrap();
        let new = cook(&q.graph, plateau);
        assert_eq!(old.len(), new.len());
        for (a, b) in old.iter().zip(&new) {
            assert_eq!(a.field().unwrap().data, b.field().unwrap().data);
        }
        // Saved again, it is a current project: nothing more is inserted.
        let mut q = q;
        q.save(dir.path()).unwrap();
        let r = Project::load(dir.path()).unwrap();
        assert!(r.load_warnings.is_empty(), "{:?}", r.load_warnings);
        assert_eq!(r.graph.nodes.len(), 3);
    }

    #[test]
    fn newer_format_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = sample();
        p.save(dir.path()).unwrap();
        let s = std::fs::read_to_string(dir.path().join("project.toml"))
            .unwrap()
            .replace(&format!("format = {FORMAT_VERSION}"), "format = 99");
        std::fs::write(dir.path().join("project.toml"), s).unwrap();
        assert!(Project::load(dir.path()).is_err());
    }

    #[test]
    fn outliner_show_and_lock_are_saved_only_when_set() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = sample();
        let mut grp = Group::new(p.graph.next_group_id(), "Hills", [NodeId(1)]);
        p.graph.create_group(grp.clone()).unwrap();
        let plain = p.graph_toml().unwrap();
        assert!(
            !plain.contains("hidden") && !plain.contains("locked"),
            "{plain}"
        );
        // The same text reads back to the same graph: old files load unchanged.
        assert_eq!(graph_from_toml(&plain).unwrap(), p.graph);
        grp.hidden = true;
        grp.locked = true;
        p.graph.groups.insert(grp.id, grp);
        p.graph.node_mut(NodeId(2)).unwrap().locked = true;
        p.save(dir.path()).unwrap();
        let text = std::fs::read_to_string(dir.path().join("graph.toml")).unwrap();
        assert!(
            text.contains("hidden = true") && text.contains("locked = true"),
            "{text}"
        );
        assert_eq!(Project::load(dir.path()).unwrap().graph, p.graph);
    }

    #[test]
    fn a_frozen_node_is_saved_only_when_frozen_and_reads_back() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = sample();
        let plain = p.graph_toml().unwrap();
        assert!(!plain.contains("frozen"), "{plain}");
        // A file from before Freeze reads back with every node unfrozen.
        let old = graph_from_toml(&plain).unwrap();
        assert!(old.nodes.values().all(|n| !n.frozen));
        p.history
            .apply(
                &mut p.graph,
                Action::SetFrozen {
                    node: NodeId(2),
                    old: false,
                    new: true,
                },
            )
            .unwrap();
        p.save(dir.path()).unwrap();
        let text = std::fs::read_to_string(dir.path().join("graph.toml")).unwrap();
        assert_eq!(text.matches("frozen = true").count(), 1, "{text}");
        let q = Project::load(dir.path()).unwrap();
        assert_eq!(q.graph, p.graph);
        assert!(q.graph.nodes[&NodeId(2)].frozen);
        assert_eq!(History::replay(&q.history.log, None).unwrap(), q.graph);
    }
}

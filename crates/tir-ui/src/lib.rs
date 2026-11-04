//! Tír desktop shell: Simple view ⇄ node graph, viewport, Learn layer, Replay, Build.

mod actions;
mod assistant;
mod canvas;
mod cook;
mod details;
mod file_pick;
mod groups_ui;
mod learn;
mod masks_ui;
mod materials_ui;
mod menus;
mod paint_ui;
mod palette;
mod panels;
mod param_row;
mod path_ui;
mod picker;
mod platform;
mod presets;
mod recent;
mod sliders;
#[cfg(test)]
mod soak;
mod theme;
mod tool_ui;
pub mod unreal;
mod viewport;

use cook::{CookRequest, CookWorker};
use egui_snarl::Snarl;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use tir_core::{Action, CookTarget, Engine, Graph, NodeId, ParamValue, Registry, Value};
use tir_project::Project;

pub fn run() -> anyhow::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1440.0, 900.0])
            .with_title("Tír"),
        renderer: eframe::Renderer::Wgpu,
        wgpu_options: gpu_options(),
        ..Default::default()
    };
    eframe::run_native(
        "Tír",
        options,
        Box::new(|cc| TirApp::new(cc).map(|a| Box::new(a) as Box<dyn eframe::App>)),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}

/// The cook engine shares the window's GPU device, so it needs the adapter's full limits, as
/// the CLI asks for: wgpu's defaults allow 8 storage buffers per stage and the erosion kernels
/// bind up to 11, which left erosion empty in the app while `tir build` was fine.
fn gpu_options() -> egui_wgpu::WgpuConfiguration {
    egui_wgpu::WgpuConfiguration {
        wgpu_setup: egui_wgpu::WgpuSetup::CreateNew(egui_wgpu::WgpuSetupCreateNew {
            device_descriptor: Arc::new(|adapter| wgpu::DeviceDescriptor {
                label: Some("tir device"),
                required_limits: adapter.limits(),
                ..Default::default()
            }),
            ..egui_wgpu::WgpuSetupCreateNew::without_display_handle()
        }),
        ..Default::default()
    }
}

/// Learning mode shows the Simple view, lessons, Replay and the beginner palette; Standard mode
/// hides the teaching layer and opens straight into the node graph; Advanced mode is Standard
/// plus the tools for editing the project's structure (such as editing promoted sliders).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Learning,
    Standard,
    Advanced,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::Learning, Mode::Standard, Mode::Advanced];

    pub fn label(self) -> &'static str {
        match self {
            Mode::Learning => "Learning",
            Mode::Standard => "Standard",
            Mode::Advanced => "Advanced",
        }
    }

    /// The Advanced-only tools are shown. Everything Standard shows, Advanced shows too, so
    /// "at least Standard" is `mode != Mode::Learning`.
    pub fn advanced(self) -> bool {
        self == Mode::Advanced
    }

    fn key(self) -> &'static str {
        match self {
            Mode::Learning => "learning",
            Mode::Standard => "standard",
            Mode::Advanced => "advanced",
        }
    }

    fn from_key(key: &str) -> Mode {
        Mode::ALL
            .into_iter()
            .find(|m| m.key() == key)
            .unwrap_or(Mode::Learning)
    }
}

/// The app's own folder, ~/Documents/Tir: the settings file, the Recipes, Scenes and Advanced
/// lessons it writes out, and My Presets.
#[cfg(not(test))]
pub(crate) fn tir_home() -> PathBuf {
    tir_core::folders::tir_dir()
        .unwrap_or_else(|| std::env::temp_dir().join("Documents").join("Tir"))
}

/// In tests, a folder of this test run's own in the system's temporary folder, so no test
/// ever reads or rewrites the owner's settings, recent list, Recipes, Scenes or presets.
#[cfg(test)]
pub(crate) fn tir_home() -> PathBuf {
    std::env::temp_dir()
        .join(format!("tir-ui-tests-{}", std::process::id()))
        .join("Tir")
}

/// Per-user settings, kept outside any project (~/Documents/Tir/settings.toml).
pub(crate) fn settings_path() -> PathBuf {
    tir_home().join("settings.toml")
}

/// Read the settings file as a TOML table; a missing or malformed file reads as empty.
fn read_settings(path: &std::path::Path) -> toml::Table {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| s.parse::<toml::Table>().ok())
        .unwrap_or_default()
}

fn mode_from(table: &toml::Table) -> Mode {
    Mode::from_key(table.get("mode").and_then(|v| v.as_str()).unwrap_or(""))
}

pub fn load_mode() -> Mode {
    if let Ok(v) = std::env::var("TIR_MODE") {
        return Mode::from_key(&v);
    }
    mode_from(&read_settings(&settings_path()))
}

pub fn save_mode(mode: Mode) {
    save_setting("mode", &format!("\"{}\"", mode.key()));
}

/// Set one top-level key (`value` is a TOML literal such as `"standard"` in quotes, `true` or
/// `1024`), keeping every other key and table. A file that cannot be parsed is copied to
/// `settings.toml.bak` before it is replaced, so nothing is lost.
pub(crate) fn save_setting(key: &str, value: &str) {
    save_setting_at(&settings_path(), key, value);
}

fn save_setting_at(p: &std::path::Path, key: &str, value: &str) {
    let Ok(parsed) = format!("v = {value}").parse::<toml::Table>() else {
        return;
    };
    let Some(new_value) = parsed.get("v").cloned() else {
        return;
    };
    if let Some(dir) = p.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let mut table = match std::fs::read_to_string(p) {
        Ok(s) => match s.parse::<toml::Table>() {
            Ok(t) => {
                // Rewriting drops comments, so keep the first original too.
                backup(p, false);
                t
            }
            Err(_) => {
                backup(p, true);
                toml::Table::new()
            }
        },
        Err(_) => toml::Table::new(),
    };
    table.insert(key.to_string(), new_value);
    if let Ok(text) = toml::to_string(&table) {
        let _ = std::fs::write(p, text);
    }
}

fn backup(p: &std::path::Path, overwrite: bool) {
    let mut name = p.as_os_str().to_owned();
    name.push(".bak");
    let bak = PathBuf::from(name);
    if overwrite || !bak.exists() {
        let _ = std::fs::copy(p, bak);
    }
}

/// The preview resolution saved in the settings file (default 1024, the size this Mac cooks a
/// Recipe at in a couple of seconds; a 256² pass shows first).
pub fn load_preview_res() -> u32 {
    preview_res_from(&read_settings(&settings_path()))
}

/// The sizes the Preview resolution menu offers.
pub const PREVIEW_RESOLUTIONS: [u32; 5] = [256, 512, 1024, 2048, 4096];

/// The one-off size of the "Preview at 8K" button.
pub const BIG_PREVIEW_RES: u32 = 8192;

fn preview_res_from(table: &toml::Table) -> u32 {
    table
        .get("preview_res")
        .and_then(|v| v.as_integer())
        .and_then(|v| u32::try_from(v).ok())
        .filter(|r| PREVIEW_RESOLUTIONS.contains(r))
        .unwrap_or(1024)
}

/// A one-off high-resolution look at the current graph ("Preview at 8K"), shown until the
/// graph next changes. The saved preview size is not touched.
#[derive(Clone, Copy)]
struct BigPreview {
    res: u32,
    /// The `cook_rev` it was asked for; any other revision means the graph changed.
    rev: u64,
}

fn textured_preview_from(table: &toml::Table) -> bool {
    table
        .get("textured_preview")
        .and_then(|v| v.as_bool())
        .unwrap_or(true)
}

/// View ▸ Textured preview was switched. With a material, the cook worker is asked again so it
/// decodes the textures (on) or stops (off). That has its own revision, not `cook_rev`: the
/// terrain did not change, so nothing is pushed to Unreal.
pub(crate) fn textured_preview_changed(core: &Core, textured_rev: &mut u64) {
    if core.project.materials.is_some() {
        *textured_rev += 1;
    }
}

/// View ▸ Textured preview, saved in the settings file (default on).
pub fn load_textured_preview() -> bool {
    textured_preview_from(&read_settings(&settings_path()))
}

/// The settings-file key of View ▸ Settings on nodes.
pub(crate) const SETTINGS_ON_NODES: &str = "settings_on_nodes";

fn settings_on_nodes_from(table: &toml::Table) -> bool {
    table
        .get(SETTINGS_ON_NODES)
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

/// View ▸ Settings on nodes: each canvas node shows its key settings (default off: the
/// details panel is the one place to edit; a saved choice is kept).
pub fn load_settings_on_nodes() -> bool {
    settings_on_nodes_from(&read_settings(&settings_path()))
}

/// Everything the canvas viewer and panels mutate. Kept separate from GPU state so the snarl
/// viewer can borrow it mutably while the widget runs.
pub struct Core {
    pub project: Project,
    pub registry: Arc<Registry>,
    pub selected: Option<NodeId>,
    /// The palette's Select tool was chosen while this Paint Mask or Path was selected: its
    /// brush or path editor is put away until another tool is chosen or another node selected.
    pub(crate) tool_put_away: Option<NodeId>,
    pub solo: Option<NodeId>,
    /// A node a lesson points at ("Show me the node"); stays until something replaces it.
    pub highlight: Option<NodeId>,
    /// The node under the pointer in the sliders panel this frame; shown before `highlight`.
    pub hovered: Option<NodeId>,
    pub thumbs: HashMap<NodeId, egui::TextureHandle>,
    pub pending: Vec<Action>,
    /// Bumps on every structural change (nodes/wires); the canvas rebuilds its snarl.
    pub structure_rev: u64,
    /// Bumps on any change that needs a recook.
    pub cook_rev: u64,
    pub status: String,
    pub beginner_palette: bool,
    pub mode: Mode,
    pub search: String,
    pub replay: Option<ReplayState>,
    /// Bumps when a project is loaded, so the canvas view state starts fresh.
    pub load_count: u64,
    /// Bumps on every change to the project (edits, undo, redo, a remembered view); compared
    /// with `saved_edits` to tell whether there is anything unsaved.
    edits: u64,
    saved_edits: u64,
    /// Bumps on every change to the project and never goes back (unlike `edits`, which a
    /// cancelled step winds back), for caches keyed on the project's state.
    pub(crate) revision: u64,
    /// `edits` as it was before the newest undo step began, while that step can still merge.
    step_start: Option<u64>,
    /// Freezes and unfreezes made by edits, undo and redo since the engine last synced its
    /// holds, in order (see [`tir_core::Engine::sync_frozen_after`]).
    pub(crate) hold_events: Vec<tir_core::HoldEvent>,
}

pub struct ReplayState {
    pub pos: usize,
    pub playing: bool,
    pub speed: f32,
    pub last_tick: f64,
    pub graph: Graph,
}

/// True when undoing or redoing `a` needs the canvas rebuilt: it adds or removes nodes or
/// wires, or moves a node or a group (the canvas keeps its own positions).
fn rebuilds_canvas_on_undo(a: &Action) -> bool {
    match a {
        Action::MoveNode { .. } => true,
        Action::SetGroup { old, new } if old.pos != new.pos => true,
        Action::Group { actions, .. } => actions.iter().any(rebuilds_canvas_on_undo),
        a => !edits_in_place(a),
    }
}

/// Where Replay's ◀ and ▶| (and playing) go from `pos`: one step, then on past cosmetic entries
/// (moves, notes, slider edits), so every stop shows the graph change. Cosmetic entries are
/// still applied by [`tir_core::History::replay`], so node positions stay right. What counts as
/// cosmetic is [`cosmetic`], the same test the cook uses.
pub(crate) fn replay_step(
    log: &[tir_core::LogEntry],
    graph: &Graph,
    registry: &Registry,
    pos: usize,
    forward: bool,
) -> usize {
    let cosmetic = |p: usize| {
        p > 0
            && log
                .get(p - 1)
                .is_some_and(|e| cosmetic(&e.action, graph, registry))
    };
    let mut p = pos.min(log.len());
    if forward {
        p = (p + 1).min(log.len());
        while p < log.len() && cosmetic(p) {
            p += 1;
        }
    } else {
        p = p.saturating_sub(1);
        while cosmetic(p) {
            p -= 1;
        }
    }
    p
}

/// Nothing to recook: a cosmetic edit, or a setting that never changes what its node makes
/// (a Paint Mask's layer name or colour, a path's name). The cook, undo and Replay all ask this.
pub(crate) fn cosmetic(a: &Action, graph: &Graph, registry: &Registry) -> bool {
    a.is_cosmetic()
        || match a {
            // Renaming a path changes nothing the Path makes.
            Action::SetParam {
                name,
                old: Some(ParamValue::Paths(o)),
                new: ParamValue::Paths(n),
                ..
            } if name == tir_core::PATHS_PARAM => o.same_geometry(n),
            Action::SetParam { node, name, .. } => graph
                .nodes
                .get(node)
                .and_then(|n| registry.schema(&n.type_id))
                .and_then(|s| s.param_schema(name))
                .is_some_and(|p| p.display_only),
            Action::Group { actions, .. } => {
                !actions.is_empty() && actions.iter().all(|a| cosmetic(a, graph, registry))
            }
            _ => false,
        }
}

/// True when an action only edits nodes in place (no nodes or wires added or removed).
fn edits_in_place(a: &Action) -> bool {
    match a {
        Action::SetParam { .. }
        | Action::MoveNode { .. }
        | Action::SetNote { .. }
        | Action::SetLocked { .. }
        | Action::SetFrozen { .. }
        | Action::SetPromoted { .. }
        | Action::SetMaterials { .. }
        | Action::AddStroke { .. }
        | Action::RemoveStroke { .. } => true,
        // Moving a group: the canvas has already moved it.
        Action::SetGroup { old, new } => {
            let mut moved = old.clone();
            moved.pos = new.pos;
            moved == *new
        }
        Action::Group { actions, .. } => actions.iter().all(edits_in_place),
        _ => false,
    }
}

/// The size of the quick terrain cooks while a brush stroke is painted.
const LIVE_RES: u32 = 256;

/// Label of the Edit menu item and of its undo step.
pub const NEW_SEEDS: &str = "New seeds for everything";

/// Why an edit to something locked did nothing (Advanced, where the Outliner is).
pub const LOCKED: &str =
    "That is locked. Unlock it in the Outliner (View > Outliner) to change it.";
/// The same outside Advanced, where the Outliner is not shown.
pub const LOCKED_ELSEWHERE: &str =
    "Locked in Advanced mode: switch to Advanced (View > Mode) and unlock it in the Outliner.";

/// How to unfreeze a node, in every mode (a frozen node always shows its Freeze flag).
macro_rules! unfreeze_how {
    () => {
        "Unfreeze it with the \u{2744} button on the node or right-click \u{25b8} Unfreeze."
    };
}
/// How to unfreeze a node, for messages that name it.
pub const UNFREEZE_HOW: &str = unfreeze_how!();
/// Why an edit to a frozen node's settings, strokes or bypass did nothing.
pub const FROZEN: &str = concat!("That node is frozen. ", unfreeze_how!());

/// Why an edit to something locked did nothing, for `mode`.
pub fn locked_message(mode: Mode) -> &'static str {
    if mode.advanced() {
        LOCKED
    } else {
        LOCKED_ELSEWHERE
    }
}

/// One undoable step that gives every Seed parameter in `graph` a new value in 1..=9999 (the
/// range of a promoted seed slider), different from its current one. `salt` picks the values.
/// Locked and frozen nodes keep their seeds; the other values are how many of each were
/// skipped.
pub fn new_seeds_action(
    graph: &Graph,
    registry: &Registry,
    salt: u64,
) -> (Option<Action>, usize, usize) {
    use tir_core::{ParamKind, ParamValue};
    let mut actions = vec![];
    let (mut locked, mut frozen) = (0, 0);
    for (id, node) in &graph.nodes {
        let Some(schema) = registry.schema(&node.type_id) else {
            continue;
        };
        let seeded = schema
            .params
            .iter()
            .any(|p| matches!(p.kind, ParamKind::Seed { .. }));
        if seeded && graph.is_locked(*id) {
            locked += 1;
            continue;
        }
        if seeded && node.frozen {
            frozen += 1;
            continue;
        }
        for p in &schema.params {
            if !matches!(p.kind, ParamKind::Seed { .. }) {
                continue;
            }
            let old = node
                .params
                .get(&p.name)
                .cloned()
                .unwrap_or_else(|| p.default_value());
            let h = tir_core::hash::fnv64(format!("{salt}/{}/{}", id.0, p.name).as_bytes());
            let mut new = (h % 9999) as i32 + 1;
            if old == ParamValue::Int(new) {
                new = new % 9999 + 1;
            }
            actions.push(Action::SetParam {
                node: *id,
                name: p.name.clone(),
                old: Some(old),
                new: ParamValue::Int(new),
            });
        }
    }
    let action = (!actions.is_empty()).then(|| Action::Group {
        label: NEW_SEEDS.into(),
        actions,
    });
    (action, locked, frozen)
}

impl Core {
    pub fn new(project: Project, registry: Arc<Registry>, mode: Mode) -> Core {
        Core {
            project,
            registry,
            selected: None,
            tool_put_away: None,
            solo: None,
            highlight: None,
            hovered: None,
            thumbs: HashMap::new(),
            pending: vec![],
            structure_rev: 1,
            cook_rev: 1,
            status: String::new(),
            beginner_palette: mode == Mode::Learning,
            mode,
            search: String::new(),
            replay: None,
            load_count: 0,
            edits: 0,
            saved_edits: 0,
            revision: 0,
            step_start: None,
            hold_events: vec![],
        }
    }

    /// The open project has changes that are not saved: edits since it was loaded or last
    /// saved, including in an untitled copy.
    pub fn is_dirty(&self) -> bool {
        self.edits != self.saved_edits
    }

    /// Something outside the history (such as the remembered light and camera) changed.
    pub fn mark_changed(&mut self) {
        self.edits += 1;
        self.revision += 1;
        // A step cancelled after this must not wind back over this change.
        self.step_start = None;
    }

    /// The project was just saved where it lives.
    pub fn mark_saved(&mut self) {
        self.saved_edits = self.edits;
    }

    /// Apply one edit as one undo step. An edit to a locked node or group is refused with a
    /// status message, and the canvas is rebuilt so anything dragged goes back.
    pub fn apply(&mut self, action: Action) {
        if action.edits_locked(&self.project.graph) {
            self.status = locked_message(self.mode).into();
            self.structure_rev += 1;
            return;
        }
        if action.edits_frozen(&self.project.graph) {
            self.status = FROZEN.into();
            return;
        }
        let structural = !edits_in_place(&action);
        let cosmetic = self.cosmetic(&action);
        let p = &mut self.project;
        let depth = p.history.undo_depth();
        match p.history.apply_in(
            &mut p.graph,
            &mut p.promoted,
            &mut p.materials,
            action.clone(),
            "",
        ) {
            Ok(()) => {
                self.hold_events.push(tir_core::HoldEvent::RedoCleared);
                let edit = tir_core::HoldStep::Edit;
                tir_core::HoldEvent::of(&action, edit, &p.graph, &mut self.hold_events);
                self.revision += 1;
                if p.history.undo_depth() > depth {
                    self.step_start = Some(self.edits);
                }
                // A step that cancelled out (hide then show) leaves the project as it was
                // when that step began, saved or not.
                match (p.history.last_cancelled(), self.step_start) {
                    (true, Some(start)) => self.edits = start,
                    _ => self.edits += 1,
                }
                if structural {
                    self.structure_rev += 1;
                }
                if !cosmetic {
                    self.cook_rev += 1;
                }
            }
            Err(e) => self.status = format!("{e}"),
        }
    }

    pub fn undo(&mut self) {
        self.step_start = None;
        let p = &mut self.project;
        if let Ok(true) = p
            .history
            .undo_in(&mut p.graph, &mut p.promoted, &mut p.materials)
        {
            self.after_undo_or_redo(tir_core::HoldStep::Undo);
        }
    }

    /// Rebuild and recook only for what the step just undone or redone (the last log entry)
    /// changed: a slider edit does neither, a parameter change only recooks.
    fn after_undo_or_redo(&mut self, step: tir_core::HoldStep) {
        self.revision += 1;
        self.edits += 1;
        let Some(a) = self.project.history.log.last().map(|e| &e.action) else {
            return;
        };
        tir_core::HoldEvent::of(a, step, &self.project.graph, &mut self.hold_events);
        let (rebuild, recook) = (rebuilds_canvas_on_undo(a), !self.cosmetic(a));
        if rebuild {
            self.structure_rev += 1;
        }
        if recook {
            self.cook_rev += 1;
        }
    }

    /// See [`cosmetic`].
    fn cosmetic(&self, a: &Action) -> bool {
        cosmetic(a, &self.project.graph, &self.registry)
    }

    pub fn undo_last_is_disconnect(&self) -> bool {
        self.project.history.undo_label().as_deref() == Some("Disconnect")
    }

    pub fn redo(&mut self) {
        self.step_start = None;
        let p = &mut self.project;
        if let Ok(true) = p
            .history
            .redo_in(&mut p.graph, &mut p.promoted, &mut p.materials)
        {
            self.after_undo_or_redo(tir_core::HoldStep::Redo);
        }
    }

    /// Edit > New seeds for everything: one undo step, then the usual background cook.
    pub fn new_seeds_for_everything(&mut self) {
        let salt = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        let (action, locked, frozen) = new_seeds_action(&self.project.graph, &self.registry, salt);
        let nodes =
            |n: usize, what: &str| format!("{n} {what} node{}", if n == 1 { "" } else { "s" });
        match action {
            Some(a) => {
                self.apply(a);
                let skipped: Vec<String> = [(locked, "locked"), (frozen, "frozen")]
                    .into_iter()
                    .filter(|(n, _)| *n > 0)
                    .map(|(n, what)| nodes(n, what))
                    .collect();
                if !skipped.is_empty() {
                    self.status =
                        format!("New seeds for everything except {}.", skipped.join(" and "));
                }
            }
            None if locked > 0 => self.status = locked_message(self.mode).into(),
            None if frozen > 0 => self.status = FROZEN.into(),
            None => self.status = "Nothing in this project uses a random pattern yet.".into(),
        }
    }

    /// Replace the promoted sliders as one undo step; nothing happens when they are unchanged.
    pub fn set_promoted(&mut self, new: Vec<tir_core::Promoted>) {
        if new == self.project.promoted {
            return;
        }
        self.apply(Action::SetPromoted {
            old: self.project.promoted.clone(),
            new,
        });
    }

    /// Replace the landscape material as its own undo step; nothing happens when it is
    /// unchanged.
    pub fn set_materials(&mut self, new: Option<tir_core::Materials>) {
        self.edit_materials(new, false);
    }

    /// Replace the landscape material. With `continues_drag` (the pointer is still down on the
    /// same slider) it merges into the previous step when that changed the same setting.
    pub fn edit_materials(&mut self, new: Option<tir_core::Materials>, continues_drag: bool) {
        if new == self.project.materials {
            return;
        }
        if !continues_drag {
            self.project.history.seal();
        }
        self.apply(Action::SetMaterials {
            old: self.project.materials.clone(),
            new,
        });
    }

    pub fn set_param(&mut self, node: NodeId, name: &str, value: tir_core::ParamValue) {
        let old = self.project.graph.nodes.get(&node).and_then(|n| {
            n.params.get(name).cloned().or_else(|| {
                self.registry
                    .schema(&n.type_id)
                    .and_then(|s| s.param_schema(name))
                    .map(|p| p.default_value())
            })
        });
        if old.as_ref() == Some(&value) {
            return;
        }
        self.apply(Action::SetParam {
            node,
            name: name.into(),
            old,
            new: value,
        });
    }

    /// [`Self::set_param`] as its own undo step: it never merges into an edit of the same
    /// parameter just before it (Clear after a path point's width was dragged).
    pub fn set_param_alone(&mut self, node: NodeId, name: &str, value: tir_core::ParamValue) {
        self.project.history.seal();
        self.set_param(node, name, value);
    }

    pub fn add_node(&mut self, type_id: &str, pos: [f32; 2]) -> Option<NodeId> {
        let schema = self.registry.schema(type_id)?;
        let id = self.project.graph.alloc_id();
        let node = tir_core::Node {
            id,
            type_id: type_id.into(),
            params: schema.default_params(),
            pos,
            bypass: false,
            note: String::new(),
            locked: false,
            frozen: false,
        };
        self.apply(Action::AddNode { node });
        self.selected = Some(id);
        Some(id)
    }

    /// Remove node `id` as one step, with a Change Mask that only fed it as a mask (from "Cut
    /// out another group").
    pub fn remove_node(&mut self, id: NodeId) {
        let mut scratch = self.project.graph.clone();
        let mut steps = match tir_core::groups::removal_steps(&mut scratch, &[id]) {
            Ok(s) => s,
            Err(e) => {
                self.status = e;
                return;
            }
        };
        let remove = match steps.len() {
            0 => None,
            1 => steps.pop(),
            _ => Some(Action::Group {
                label: steps[0].describe(),
                actions: steps,
            }),
        };
        if let Some(remove) = remove {
            let before = self.revision;
            self.apply(remove);
            if self.revision == before {
                return;
            }
            if self.selected == Some(id) {
                self.selected = None;
            }
            if self.solo == Some(id) {
                self.solo = None;
            }
        }
    }

    /// The graph being shown: the replayed one while Replay is active.
    pub fn graph(&self) -> &Graph {
        match &self.replay {
            Some(r) => &r.graph,
            None => &self.project.graph,
        }
    }

    pub fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
        self.beginner_palette = mode == Mode::Learning;
        save_mode(mode);
    }

    pub fn load_project(&mut self, p: Project) {
        self.project = p;
        self.selected = None;
        self.tool_put_away = None;
        self.solo = None;
        self.highlight = None;
        self.hovered = None;
        self.saved_edits = self.edits;
        self.step_start = None;
        self.hold_events.clear();
        self.thumbs.clear();
        self.replay = None;
        self.load_count += 1;
        self.structure_rev += 1;
        self.cook_rev += 1;
        if let Some(e) = &self.project.materials_error {
            self.status = format!(
                "The landscape material could not be read, so it is off ({e}). \
                 materials.toml is left as it is: fix it and reopen the project."
            );
        }
    }
}

/// Something that replaces the open project; asked about first when it has unsaved changes.
#[derive(Clone, Debug)]
pub(crate) enum Replace {
    Empty,
    Recipe(String),
    Scene(String),
    /// A shipped Advanced lesson (`lessons/advanced/`).
    Lesson(String),
    Start(presets::Source),
    Path(PathBuf),
    /// File ▸ Open…: the folder is chosen after the question.
    Browse,
}

pub struct TirApp {
    pub core: Core,
    engine: Arc<Engine>,
    worker: CookWorker,
    snarl: Snarl<groups_ui::Item>,
    /// Group level shown on the canvas, group selection and last frame's layout.
    canvas: groups_ui::CanvasView,
    cooked_rev: u64,
    last_cook_ms: f64,
    last_nodes_cooked: usize,
    result: Option<Vec<Value>>,
    colour_result: Option<Arc<tir_core::ColourField>>,
    water_result: Option<Arc<tir_core::Field>>,
    /// The material's textured look from the last cook, when the project has a material.
    material_look: Option<cook::MaterialLook>,
    /// The mask the Mask view shows (a selected mask node's, a group's, or a brush's), and what
    /// it was cooked for.
    mask_view: masks_ui::MaskView,
    /// The selected mask node's or group's overlay last frame, to notice when one is chosen.
    last_chosen_overlay: Option<masks_ui::MaskOverlay>,
    /// The Material panel, with the material layer it shows in the Mask view.
    materials: materials_ui::MaterialsState,
    /// View ▸ Outliner (Advanced).
    show_outliner: bool,
    /// View ▸ Settings on nodes: key settings drawn on each canvas node.
    settings_on_nodes: bool,
    viewport: viewport::ViewportWidget,
    show_graph: bool,
    reveal_started: Option<f64>,
    learn: learn::LearnState,
    build: panels::BuildDialog,
    /// The right panel: its Details and sliders tabs, sections open per node type, the
    /// search and what was copied.
    inspector: details::Details,
    gpu_name: String,
    preview_res: u32,
    /// A one-off bigger preview in progress or on show; see [`BigPreview`].
    big_preview: Option<BigPreview>,
    /// When the cook the status bar is waiting for was asked for.
    cook_started: Option<std::time::Instant>,
    /// The view currently shows the quick low-resolution pass; the full one is still cooking.
    cook_partial: bool,
    pub assistant: assistant::AssistantState,
    pub unreal: unreal::UnrealState,
    picker: picker::PickerState,
    /// Untitled copies ("Start from this") and Save as My Preset.
    presets: presets::PresetState,
    /// Recently opened or saved project folders, newest first.
    recent: Vec<PathBuf>,
    /// The project load (`Core::load_count`) the engine's holds belong to.
    held_load: u64,
    /// Waiting on "Discard unsaved changes?" before replacing the open project.
    confirm_replace: Option<Replace>,
    /// The Paint Mask brush.
    paint: paint_ui::PaintState,
    /// The Path editor.
    paths: path_ui::PathState,
    /// The viewport's tool palette.
    palette: palette::PaletteState,
    /// Cook again at full size although nothing changed: a stroke's or a dragged point's quick
    /// low-resolution look is showing and the edit was cancelled.
    force_cook: bool,
}

impl TirApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let rs = cc.wgpu_render_state.as_ref().ok_or(
            "Tír needs a graphics card that supports Metal/wgpu, but none was found. \
             Update macOS or try another Mac.",
        )?;
        Ok(Self::with_render_state(rs))
    }

    /// The app on `rs`'s device (eframe's, or a test's own).
    fn with_render_state(rs: &egui_wgpu::RenderState) -> Self {
        let registry = tir_nodes::shared_registry();
        let gpu = tir_hal::GpuBackend::from_device(
            rs.device.clone(),
            rs.queue.clone(),
            rs.adapter.get_info().name,
        );
        let gpu_name = gpu.adapter_name.clone();
        let engine = Arc::new(Engine::new(registry.clone()).with_backend(Some(Arc::new(gpu))));
        let worker = CookWorker::spawn(engine.clone());
        let viewport = viewport::ViewportWidget::new(rs);
        let mut core = Core::new(Project::new("Untitled"), registry, Mode::Learning);
        core.set_mode(load_mode());
        // Reopen the last project that is still on disk. TIR_RECIPE=<slug> overrides (scripted
        // runs), and the Alpine Range Recipe is the fallback so the app never starts empty.
        let mut recent = recent::load_recent();
        recent.retain(|d| d.join("project.toml").is_file());
        let scripted = std::env::var("TIR_RECIPE").ok();
        let last = match &scripted {
            None => recent::first_existing(&recent).and_then(|d| Project::load(d).ok()),
            Some(_) => None,
        };
        match last {
            Some(p) => core.load_project(p),
            None => {
                let slug = scripted.unwrap_or_else(|| "alpine-range".into());
                if let Ok(p) = open_recipe(&slug) {
                    core.load_project(p);
                }
            }
        }
        let standard = core.mode != Mode::Learning;
        let mut app = TirApp {
            core,
            engine,
            worker,
            snarl: Snarl::new(),
            canvas: groups_ui::CanvasView::default(),
            cooked_rev: 0,
            last_cook_ms: 0.0,
            last_nodes_cooked: 0,
            result: None,
            colour_result: None,
            water_result: None,
            material_look: None,
            mask_view: masks_ui::MaskView::default(),
            last_chosen_overlay: None,
            materials: materials_ui::MaterialsState::default(),
            show_outliner: false,
            settings_on_nodes: load_settings_on_nodes(),
            viewport,
            show_graph: standard,
            reveal_started: None,
            learn: learn::LearnState::default(),
            build: panels::BuildDialog::default(),
            inspector: details::Details::load(),
            gpu_name,
            preview_res: load_preview_res(),
            big_preview: None,
            cook_started: None,
            cook_partial: false,
            assistant: assistant::AssistantState::new(),
            unreal: unreal::UnrealState::default(),
            picker: picker::PickerState::new(),
            presets: presets::PresetState::default(),
            recent,
            held_load: 0,
            confirm_replace: None,
            paint: paint_ui::PaintState::default(),
            paths: path_ui::PathState::default(),
            palette: palette::PaletteState::default(),
            force_cook: false,
        };
        app.learn.reload(&app.core.project);
        app.apply_project_view();
        // Unattended smoke tests: TIR_START=graph|replay|lessons opens that view at launch.
        match std::env::var("TIR_START").as_deref() {
            Ok("graph") => app.show_graph = true,
            Ok("replay") => {
                app.show_graph = true;
                app.core.replay = Some(ReplayState {
                    pos: 4,
                    playing: false,
                    speed: 1.0,
                    last_tick: 0.0,
                    graph: Graph::new(),
                });
            }
            Ok("lessons") => {
                app.show_graph = true;
                app.learn.visible = true;
            }
            _ => {}
        }
        app
    }

    /// The size cooks are asked for: the one-off big preview while it is on, else the saved one.
    fn cook_res(&self) -> u32 {
        self.big_preview.map_or(self.preview_res, |b| b.res)
    }

    /// "Preview at 8K": cook the current graph once at [`BIG_PREVIEW_RES`] and show it until the
    /// graph next changes. Refuses, in words, when this computer cannot hold it.
    fn start_big_preview(&mut self) {
        let graph = self.core.graph();
        if let Err(msg) = tir_cli::check_build_memory(graph, &self.engine, BIG_PREVIEW_RES, false) {
            self.core.status = format!("Not enough memory for an 8K preview. {msg}");
            return;
        }
        self.big_preview = Some(BigPreview {
            res: BIG_PREVIEW_RES,
            rev: self.core.cook_rev,
        });
        self.force_cook = true;
        self.core.status = "Cooking an 8K preview. Change anything to stop it.".into();
    }

    /// Stop the 8K preview, or drop it, and go back to the normal preview size.
    fn end_big_preview(&mut self) {
        if self.big_preview.take().is_some() {
            self.force_cook = true;
        }
    }

    fn request_cook(&mut self) {
        self.send_cook(self.core.graph().clone(), false);
    }

    /// Cook the terrain at low resolution with the brush stroke painted so far, or the path
    /// point where it is dragged to: the view keeps up while the edit is made, and the full
    /// cook follows when it is added.
    fn request_live_cook(&mut self) {
        let live = self
            .paint
            .live_graph(&self.core)
            .or_else(|| self.paths.live_graph(&self.core));
        if let Some(g) = live {
            self.big_preview = None;
            self.send_cook(g, true);
        }
    }

    /// Bring the engine's holds in line with the project: none from a project replaced since
    /// the last sync, then the freezes, unfreezes, undos and redos since, in order.
    fn sync_holds(&mut self) {
        if self.held_load != self.core.load_count {
            self.engine.clear_holds();
            self.held_load = self.core.load_count;
        }
        let events = std::mem::take(&mut self.core.hold_events);
        self.engine
            .sync_frozen_after(&self.core.project.graph, &events);
    }

    fn send_cook(&mut self, graph: Graph, live: bool) {
        self.sync_holds();
        let reg = self.core.registry.clone();
        let wired: Vec<NodeId> = graph.cookable_in_order(|n, pin| {
            reg.schema(&n.type_id)
                .and_then(|s| s.inputs.get(pin as usize))
                .is_some_and(|p| !p.optional)
        });
        let preferred = self
            .core
            .solo
            .filter(|n| graph.nodes.contains_key(n))
            .or_else(|| graph.result_node());
        // Fall back to the last fully wired height-producing node when the preferred one cannot cook.
        let fallback = wired.iter().rev().copied().find(|id| {
            reg.schema(&graph.nodes[id].type_id)
                .and_then(|s| s.outputs.first())
                .is_some_and(|o| {
                    matches!(
                        o.kind,
                        tir_core::DataKind::Height | tir_core::DataKind::Mask
                    )
                })
        });
        let Some(node) = preferred.filter(|n| wired.contains(n)).or(fallback) else {
            if !live {
                self.result = None;
            }
            return;
        };
        let thumbs: Vec<NodeId> = graph
            .nodes
            .keys()
            .copied()
            .filter(|id| {
                self.core
                    .registry
                    .schema(&graph.nodes[id].type_id)
                    .is_some_and(|s| !s.outputs.is_empty())
            })
            .collect();
        let thumbs = if live { vec![] } else { thumbs };
        let colour_node = graph.topo_order().into_iter().rev().find(|id| {
            self.core
                .registry
                .schema(&graph.nodes[id].type_id)
                .is_some_and(|s| {
                    s.outputs
                        .first()
                        .is_some_and(|o| o.kind == tir_core::DataKind::Colour)
                })
        });
        let water_node = graph.topo_order().into_iter().rev().find_map(|id| {
            self.core
                .registry
                .schema(&graph.nodes[&id].type_id)
                .and_then(|s| s.outputs.iter().position(|o| o.name == "water"))
                .map(|pin| (id, pin))
        });
        let res = self.cook_res();
        if !live {
            self.cook_started = Some(std::time::Instant::now());
        }
        self.worker.request(CookRequest {
            rev: self.core.cook_rev,
            graph,
            node,
            target: CookTarget::square(
                if live { LIVE_RES.min(res) } else { res },
                self.core.project.meta.extent,
            ),
            // An untitled copy reads its assets from the staging folder until it is saved.
            project_dir: self
                .core
                .project
                .dir
                .clone()
                .or_else(|| self.presets.staging_dir(self.core.load_count)),
            thumbs,
            thumb_res: 64,
            colour_node,
            water_node,
            // The 8K look goes straight to its one pass: the bar then counts a single run.
            coarse_res: (res > 256 && !live && self.big_preview.is_none()).then_some(256),
            mask_overlay: self.mask_view.overlay.clone().filter(|_| !live),
            overlay_rev: self.mask_view.rev,
            material: self
                .core
                .project
                .materials
                .clone()
                .map(|materials| cook::MaterialRequest {
                    materials,
                    show: self.materials.shown_request().filter(|_| !live),
                    textured: self.viewport.settings.textured,
                }),
            live,
        });
    }

    /// Node `n`'s Paint Mask as cooked for the Mask view at the preview size, when that cook
    /// is complete and current.
    fn cooked_paint_mask(&self, n: NodeId) -> Option<Arc<tir_core::Field>> {
        let current = self.cooked_rev == self.core.cook_rev
            && !self.cook_partial
            && self.mask_view.cooked == self.mask_view.rev
            && self
                .mask_view
                .overlay
                .as_ref()
                .is_some_and(|o| o.source.node == n && o.source.pin == 0);
        self.mask_view.mask.clone().filter(|_| current)
    }

    fn sync_snarl(&mut self) {
        canvas::sync_snarl(self);
    }

    /// One frame of the Paint Mask brush on the viewport's response: paint, draw the cursor
    /// and the brush's toolbar, and ask for the quick cook while a stroke is drawn.
    fn brush_frame(
        &mut self,
        ui: &mut egui::Ui,
        node: NodeId,
        resp: &egui::Response,
        cooked: Option<Arc<tir_core::Field>>,
    ) {
        let view = paint_ui::BrushView {
            surface: self.viewport.surface(),
            camera: &self.viewport.camera,
            rect: resp.rect,
            res: self.cook_res(),
            extent: self.core.project.meta.extent,
            cooked,
            now: ui.input(|i| i.time),
        };
        let out = self.paint.input(&mut self.core, node, resp, &view);
        let alt = ui.input(|i| i.modifiers.alt);
        if let Some(centre) = self.paint.hover.filter(|_| !alt) {
            let brush = paint_ui::brush_of(&self.core, node, self.paint.tool);
            let colour = paint_ui::overlay_colour(&self.core.project.graph, node);
            paint_ui::draw_cursor(&ui.painter_at(resp.rect), &view, centre, &brush, colour);
        }
        drop(view);
        let (reload, live) =
            paint_ui::note_outcome(&out, &mut self.viewport.mask_patch, &mut self.force_cook);
        if reload {
            self.viewport.reload_mask();
        }
        if live {
            self.request_live_cook();
        }
        if self.paint.painting() || out.ended {
            ui.ctx().request_repaint();
        }
        paint_ui::toolbar_overlay(ui, &mut self.paint, &mut self.core, node, resp.rect);
    }

    /// One frame of the Path editor on the viewport's response: edit, draw the paths and the
    /// editor's toolbar, and ask for the quick cook while a point is dragged.
    fn path_frame(&mut self, ui: &mut egui::Ui, node: NodeId, resp: &egui::Response) {
        let out = {
            let view = path_ui::PathView {
                surface: self.viewport.surface(),
                camera: &self.viewport.camera,
                rect: resp.rect,
                extent: self.core.project.meta.extent,
                now: ui.input(|i| i.time),
            };
            let out = self.paths.input(&mut self.core, node, resp, &view);
            let shown = self.paths.shown(&self.core, node);
            let colour = path_ui::overlay_colour(&self.core.project.graph, node);
            path_ui::draw(
                &ui.painter_at(resp.rect),
                &view,
                &shown,
                &self.paths,
                colour,
            );
            out
        };
        if out.full_cook {
            self.force_cook = true;
        }
        if out.live_cook {
            self.request_live_cook();
        }
        if self.paths.dragging() || out.ended {
            ui.ctx().request_repaint();
        }
        path_ui::toolbar_overlay(ui, &mut self.paths, &mut self.core, node, resp.rect);
    }

    /// Show the selected mask node's mask, whatever overlay is chosen, or in the Mask view the
    /// selected group's mask: when that changes (another node or group, or its mask settings),
    /// ask the cook worker for it with the next cook. This is not a terrain change, so
    /// `cook_rev` stays as it is, and the UI never waits for the mask.
    ///
    /// The Mask view shows one thing: whichever was chosen last of a material layer ("Show on
    /// terrain" in the Material panel) and a mask node's or group's mask (selecting it, or
    /// changing its mask). Choosing a mask unticks the material layer; ticking a material layer
    /// hides the mask until another node, group or mask is chosen.
    fn follow_mask_overlay(&mut self) {
        // The selected Paint Mask while its brush is active, or Path while it is edited.
        let tool = paint_ui::brush_node(&self.core)
            .map(|n| (n, 0))
            .or_else(|| path_ui::path_node(&self.core).map(|n| (n, path_ui::MASK_PIN)));
        if let Some((n, pin)) = tool {
            let want = masks_ui::MaskOverlay {
                source: tir_core::PinRef { node: n, pin },
                invert: false,
                strength: 1.0,
                soften_m: 0.0,
            };
            self.viewport.show_mask = false;
            if self.mask_view.follow(Some(want)) {
                self.viewport.dirty = true;
            }
            return;
        }
        let (g, reg) = (self.core.graph(), &self.core.registry);
        let node = masks_ui::node_mask_overlay(g, reg, self.core.selected);
        let group = self
            .canvas
            .selected_group
            .filter(|_| node.is_none())
            .and_then(|id| masks_ui::overlay_for(g, reg, id));
        let chosen = node.clone().or(group.clone());
        let newly_chosen = chosen.is_some() && chosen != self.last_chosen_overlay;
        self.last_chosen_overlay = chosen;
        if newly_chosen && self.materials.shown_layer().is_some() {
            self.materials.show(None);
        }
        let material = self.materials.shown_layer().is_some();
        let mask_view = self.viewport.settings.overlay == tir_viewport::Overlay::Mask;
        let show_node = node.is_some() && !material;
        let want = if show_node {
            node
        } else {
            group.filter(|_| mask_view && !material)
        };
        if self.viewport.show_mask != show_node {
            self.viewport.show_mask = show_node;
            self.viewport.dirty = true;
        }
        if self.mask_view.follow(want) {
            self.viewport.dirty = true;
        }
    }

    fn poll_cook(&mut self, ctx: &egui::Context) {
        if let Some(resp) = self.worker.poll() {
            if !tool_ui::take_cook_result(
                &mut self.paint,
                &mut self.paths,
                resp.rev,
                self.cooked_rev,
                resp.live,
            ) {
                return;
            }
            self.cooked_rev = resp.rev;
            if !resp.partial {
                self.cook_started = None;
            }
            self.last_cook_ms = resp.millis;
            self.last_nodes_cooked = resp.stats.cooked;
            self.cook_partial = resp.partial;
            self.mask_view
                .accept(resp.overlay_rev, &resp.overlay, resp.mask, resp.partial);
            self.materials
                .accept(resp.material_show, resp.material_mask, resp.partial);
            match resp.result {
                Ok(v) => {
                    self.colour_result = match resp.colour {
                        Some(Value::Colour(c)) => Some(c),
                        _ => None,
                    };
                    self.water_result = resp.water.as_ref().and_then(|v| v.field().cloned());
                    self.material_look = resp.material_look;
                    self.result = Some(v);
                    self.viewport.dirty = true;
                    self.core.status.clear();
                }
                Err(e) => self.core.status = format!("Cook error: {e}"),
            }
            for (id, v) in resp.thumbs {
                let img = canvas::thumbnail_image(&v);
                match self.core.thumbs.get_mut(&id) {
                    Some(t) => t.set(img, egui::TextureOptions::LINEAR),
                    None => {
                        let t = ctx.load_texture(
                            format!("thumb-{}", id.0),
                            img,
                            egui::TextureOptions::LINEAR,
                        );
                        self.core.thumbs.insert(id, t);
                    }
                }
            }
            ctx.request_repaint();
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        use egui::{Key, Modifiers};
        if self.core.replay.is_none() {
            groups_ui::shortcuts(self, ctx);
        }
        let (redo, undo, save, del) = ctx.input_mut(|i| {
            // Redo first: matching ⌘Z ignores an extra Shift, so it would take ⇧⌘Z too.
            (
                i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z),
                i.consume_key(Modifiers::COMMAND, Key::Z),
                i.consume_key(Modifiers::COMMAND, Key::S),
                i.consume_key(Modifiers::NONE, Key::Delete)
                    || i.consume_key(Modifiers::NONE, Key::Backspace),
            )
        });
        if self.core.replay.is_some() {
            return;
        }
        if undo {
            self.core.undo();
        }
        if redo {
            self.core.redo();
        }
        if save {
            self.save(false);
        }
        if del
            && !ctx.egui_wants_keyboard_input()
            && !groups_ui::ask_delete_group(self)
            && let Some(id) = self.core.selected
        {
            self.core.remove_node(id);
        }
    }

    /// Save (asking for a folder when untitled or `save_as`). True when it was saved.
    fn save(&mut self, save_as: bool) -> bool {
        let dir = if save_as || self.core.project.dir.is_none() {
            rfd::FileDialog::new()
                .set_title("Save project folder (name it something.tir)")
                .save_file()
        } else {
            self.core.project.dir.clone()
        };
        if let Some(mut d) = dir {
            if d.extension().is_none_or(|e| e != "tir") {
                d.set_extension("tir");
            }
            let old = self.core.project.dir.clone();
            match self.core.project.save(&d) {
                Ok(()) => {
                    self.core.mark_saved();
                    self.core.status = format!("Saved {}", d.display());
                    if let Err(e) = presets::carry_files(old.as_deref(), &d) {
                        self.core.status =
                            format!("Saved, but the textures and assets were not copied: {e}");
                    }
                    self.finish_staged_save(&d);
                    self.recent = recent::remember(&d);
                    return true;
                }
                Err(e) => self.core.status = format!("Save failed: {e}"),
            }
        }
        false
    }

    /// Replace the open project with `r`, first asking "Discard unsaved changes?" when the
    /// open one has any.
    pub(crate) fn replace_project(&mut self, r: Replace) {
        if self.core.is_dirty() {
            self.confirm_replace = Some(r);
        } else {
            self.do_replace(r);
        }
    }

    fn do_replace(&mut self, r: Replace) {
        match r {
            Replace::Empty => self.new_project(),
            Replace::Recipe(_) | Replace::Scene(_) | Replace::Lesson(_) => self.open_shipped_ui(&r),
            Replace::Start(source) => self.start_from_ui(source),
            Replace::Path(d) => self.open_path(&d),
            Replace::Browse => self.open(),
        }
    }

    /// "Discard unsaved changes to <name>?" with Save, Discard and Cancel.
    fn confirm_replace_modal(&mut self, ctx: &egui::Context) {
        let Some(r) = self.confirm_replace.clone() else {
            return;
        };
        let name = self.core.project.meta.name.clone();
        let (mut save, mut discard, mut cancel) = (false, false, false);
        let modal = egui::Modal::new(egui::Id::new("discard-changes")).show(ctx, |ui| {
            ui.set_width(380.0);
            ui.heading(format!("Discard unsaved changes to {name}?"));
            ui.label(if self.core.project.dir.is_none() {
                "This copy has not been saved yet. Save it first to keep your changes."
            } else {
                "Your changes since the last save will be lost unless you save them first."
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                save = ui.button("Save").clicked();
                discard = ui.button("Discard").clicked();
                cancel = ui.button("Cancel").clicked();
            });
        });
        if modal.should_close() {
            cancel = true;
        }
        if save {
            // A cancelled folder dialog or a failed save keeps the question open.
            if self.save(false) {
                self.confirm_replace = None;
                self.do_replace(r);
            }
        } else if discard {
            self.confirm_replace = None;
            self.do_replace(r);
        } else if cancel {
            self.confirm_replace = None;
        }
    }

    fn open(&mut self) {
        if let Some(d) = rfd::FileDialog::new()
            .set_title("Open a .tir project folder")
            .pick_folder()
        {
            self.open_path(&d);
        }
    }

    /// Open a project folder as it is on disk (nothing is rebuilt) and remember it.
    fn open_path(&mut self, d: &std::path::Path) {
        match Project::load(d) {
            Ok(p) => {
                self.core.load_project(p);
                self.learn.reload(&self.core.project);
                self.show_graph = true;
                self.apply_project_view();
                self.recent = recent::remember(d);
            }
            Err(e) => {
                self.core.status = format!("Open failed: {e}");
                if !d.join("project.toml").is_file() {
                    self.core.status = format!("{} is no longer there", d.display());
                    self.recent = recent::forget(d);
                }
            }
        }
    }

    /// Remember the project that was just opened from the picker or a menu.
    fn remember_open_project(&mut self) {
        if let Some(d) = self.core.project.dir.clone() {
            self.recent = recent::remember(&d);
        }
    }

    /// Min and max of the last cooked output, for the assistant's prompt.
    pub(crate) fn height_range(&self) -> Option<(f32, f32)> {
        self.result
            .as_ref()
            .and_then(|v| v.first())
            .and_then(|v| v.field())
            .map(|f| f.min_max())
    }

    /// Replace the open project with an empty one.
    fn new_project(&mut self) {
        self.core.load_project(Project::new("Untitled"));
        self.learn.reload(&self.core.project);
        self.show_graph = true;
    }

    /// Open a shipped Recipe, Scene or Advanced lesson (written to ~/Documents/Tir first, see
    /// [`open_shipped`]). A Recipe in Learning mode starts on the guided view; everything else
    /// shows its graph.
    fn open_shipped_ui(&mut self, r: &Replace) {
        let Some((kind, opened)) = open_shipped(r) else {
            return;
        };
        match opened {
            Ok(p) => {
                load_shipped(&mut self.core, &mut self.learn, p);
                self.show_graph =
                    !matches!(r, Replace::Recipe(_)) || self.core.mode != Mode::Learning;
                self.reveal_started = None;
                self.apply_project_view();
                self.remember_open_project();
            }
            Err(e) => self.core.status = format!("{kind} failed: {e}"),
        }
    }

    /// Reset the camera for the project's extent, then apply its saved light and camera
    /// (`[view]` in project.toml) where given.
    fn apply_project_view(&mut self) {
        let meta = self.core.project.meta.clone();
        self.viewport.reset_camera(meta.extent.size_m[0]);
        let v = &meta.view;
        let s = &mut self.viewport.settings;
        if let Some(a) = v.sun_altitude {
            s.sun_altitude_deg = a;
        }
        if let Some(a) = v.sun_azimuth {
            s.sun_azimuth_deg = a;
        }
        if let Some(h) = v.haze {
            s.fog = tir_viewport::ViewSettings::default().fog * h;
        }
        let cam = &mut self.viewport.camera;
        if let Some(y) = v.yaw {
            cam.yaw = y.to_radians();
        }
        if let Some(p) = v.pitch {
            cam.pitch = p.to_radians();
        }
        if let Some(d) = v.distance {
            cam.distance = meta.extent.size_m[0] * d;
        }
        self.viewport.dirty = true;
    }

    /// Store the current light and camera in the project so it opens the same way next time.
    pub(crate) fn remember_view(&mut self) {
        let s = &self.viewport.settings;
        let cam = &self.viewport.camera;
        let size = self.core.project.meta.extent.size_m[0].max(1.0);
        self.core.project.meta.view = tir_project::ViewMeta {
            sun_altitude: Some(s.sun_altitude_deg),
            sun_azimuth: Some(s.sun_azimuth_deg),
            haze: Some(s.fog / tir_viewport::ViewSettings::default().fog),
            yaw: Some(cam.yaw.to_degrees()),
            pitch: Some(cam.pitch.to_degrees()),
            distance: Some(cam.distance / size),
        };
        self.core.mark_changed();
        self.core.status = "Light and camera saved with the project (save to keep them)".into();
    }

    fn step_replay(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        let log = self.core.project.history.log.clone();
        if let Some(r) = &mut self.core.replay {
            if r.playing && now - r.last_tick > 0.9 / r.speed as f64 {
                r.last_tick = now;
                if r.pos < log.len() {
                    r.pos = replay_step(
                        &log,
                        &self.core.project.graph,
                        &self.core.registry,
                        r.pos,
                        true,
                    );
                } else {
                    r.playing = false;
                }
            }
            let g = tir_core::History::replay(&log, Some(r.pos)).unwrap_or_default();
            if g != r.graph {
                r.graph = g;
                self.core.structure_rev += 1;
                self.core.cook_rev += 1;
            }
            if r.playing {
                ctx.request_repaint_after(std::time::Duration::from_millis(50));
            }
        }
    }
}

impl eframe::App for TirApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.handle_shortcuts(&ctx);
        palette::begin_frame(&ctx, &mut self.core, &mut self.paint, &mut self.palette);
        self.step_replay(&ctx);
        self.poll_cook(&ctx);
        unreal::tick(self, &ctx);
        assistant::poll(self, &ctx);
        self.sync_snarl();

        panels::menu_bar(self, ui);
        panels::status_bar(self, ui);
        assistant::panel(self, ui);

        if self.core.mode != Mode::Learning {
            self.show_graph = true;
        }
        if self.show_graph {
            masks_ui::outliner(self, ui);
            panels::right_panel(self, ui);
            egui::Panel::bottom("canvas")
                .resizable(true)
                .default_size(400.0)
                .show(ui, |ui| {
                    canvas::show(self, ui);
                });
        } else {
            panels::simple_panel(self, ui);
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                let height = self
                    .result
                    .as_ref()
                    .and_then(|v| v.first())
                    .and_then(|v| v.field().cloned());
                // The selected Paint Mask's brush: its ring is drawn in the layer colour. The selected
                // Path's editor: its paths are drawn in the path colour.
                let brush = paint_ui::brush_node(&self.core);
                let path = path_ui::path_node(&self.core);
                if tool_ui::stop_unselected(
                    &mut self.paint,
                    &mut self.paths,
                    brush.is_some(),
                    path.is_some(),
                ) {
                    self.force_cook = true;
                }
                let painting = brush.is_some() || path.is_some();
                if self.viewport.painting != painting {
                    self.viewport.painting = painting;
                    self.viewport.dirty = true;
                }
                let extent = self.core.project.meta.extent;
                let cooked = brush.and_then(|n| self.cooked_paint_mask(n));
                if let Some(n) = brush {
                    self.paint
                        .sync(&self.core, n, self.cook_res(), extent, cooked.clone());
                }
                // A material layer shown on the terrain, else the selected group's mask when it
                // has one, else the result's own.
                let mask = match &self.mask_view.overlay {
                    _ if brush.is_some() || path.is_some() => self.mask_view.mask.clone(),
                    _ if self.materials.shown_layer().is_some() => self.materials.mask.clone(),
                    Some(_) => self.mask_view.mask.clone(),
                    None => self
                        .result
                        .as_ref()
                        .and_then(|v| v.iter().find(|x| matches!(x, Value::Mask(_))))
                        .and_then(|v| v.field().cloned()),
                };
                let colour = self.colour_result.clone();
                let water = self.water_result.clone();
                let look = self.material_look.clone();
                // The stroke being painted (or the committed mask) is shown by reference, so
                // the brush can keep writing into it in place.
                let painted = brush.and_then(|n| self.paint.shown(n));
                let resp = self.viewport.show(
                    ui,
                    height.as_deref(),
                    colour.as_deref(),
                    painted.or(mask.as_deref()),
                    water.as_deref(),
                    look.as_ref(),
                );
                match (brush, path) {
                    (Some(n), _) => self.brush_frame(ui, n, &resp, cooked),
                    (None, Some(n)) => self.path_frame(ui, n, &resp),
                    (None, None) => {
                        paint_ui::standard_hint(ui, &self.core, resp.rect);
                        path_ui::standard_hint(ui, &self.core, resp.rect);
                    }
                }
                palette::show(
                    ui,
                    resp.rect,
                    &mut self.core,
                    &mut self.paint,
                    &mut self.palette,
                );
            });
        panels::build_window(self, &ctx);
        unreal::window(self, &ctx);
        materials_ui::window(self, &ctx);
        picker::show(self, &ctx);
        presets::show(self, &ctx);
        self.confirm_replace_modal(&ctx);

        // Apply actions queued by the canvas viewer, then sync.
        let pending = std::mem::take(&mut self.core.pending);
        for a in pending {
            self.core.apply(a);
        }
        self.sync_snarl();
        self.follow_mask_overlay();
        // Any change to the graph ends the 8K look; the normal preview comes back.
        if self
            .big_preview
            .is_some_and(|b| b.rev != self.core.cook_rev)
        {
            self.big_preview = None;
        }
        let stale = self.cooked_rev != self.core.cook_rev
            || self.force_cook
            || self.mask_view.needs_cook()
            || self.materials.needs_cook()
            || self.viewport.textured_requested != self.viewport.textured_rev;
        if stale && !self.core.graph().nodes.is_empty() {
            // Only one request per rev: remember the revs we asked for.
            if self.viewport.requested_rev != self.core.cook_rev
                || self.mask_view.requested != self.mask_view.rev
                || self.materials.requested != self.materials.view_rev
                || self.viewport.textured_requested != self.viewport.textured_rev
                || self.force_cook
            {
                self.force_cook = false;
                self.viewport.textured_requested = self.viewport.textured_rev;
                self.viewport.requested_rev = self.core.cook_rev;
                self.mask_view.requested = self.mask_view.rev;
                self.materials.requested = self.materials.view_rev;
                self.request_cook();
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(30));
        }
    }
}

/// Write a Scene into ~/Documents/Tir/Scenes/<slug>.tir and load it.
/// Rebuild a shipped Recipe or Scene into `dir`. A copy the student has changed (its graph or
/// project settings differ from a fresh build) is kept beside it as "<slug> (your edits N).tir"
/// instead of being deleted. Returns where the edits were kept, if anywhere.
pub fn refresh_shipped(
    dir: &std::path::Path,
    build: impl FnOnce(&std::path::Path) -> anyhow::Result<()>,
) -> anyhow::Result<Option<PathBuf>> {
    use anyhow::Context as _;
    let parent = dir.parent().context("project folder has no parent")?;
    std::fs::create_dir_all(parent)?;
    let name = dir
        .file_name()
        .context("project folder has no name")?
        .to_string_lossy();
    let stem = name.trim_end_matches(".tir").to_string();
    let fresh = parent.join(format!(".{stem}.fresh"));
    if fresh.exists() {
        std::fs::remove_dir_all(&fresh)?;
    }
    build(&fresh)?;
    let mut kept = None;
    if dir.exists() {
        let same = |f: &str| std::fs::read(dir.join(f)).ok() == std::fs::read(fresh.join(f)).ok();
        if same("graph.toml") && same("project.toml") {
            std::fs::remove_dir_all(dir)?;
        } else {
            let to = (1..)
                .map(|n| parent.join(format!("{stem} (your edits {n}).tir")))
                .find(|p| !p.exists())
                .expect("a free name");
            std::fs::rename(dir, &to)?;
            kept = Some(to);
        }
    }
    std::fs::rename(&fresh, dir)?;
    Ok(kept)
}

pub fn open_scene(slug: &str) -> anyhow::Result<Project> {
    let dir = tir_home().join("Scenes").join(format!("{slug}.tir"));
    if let Some(kept) = refresh_shipped(&dir, |d| tir_learn::build_scene(slug, d).map(|_| ()))? {
        // The student's changed copy stays reachable from File > Open Recent and the picker.
        recent::remember(&kept);
    }
    Project::load(&dir)
}

/// Write out and load what `r` opens when it is a shipped Recipe, Scene or Advanced lesson,
/// with the word for it in a failure message; `None` for every other replacement.
pub(crate) fn open_shipped(r: &Replace) -> Option<(&'static str, anyhow::Result<Project>)> {
    match r {
        Replace::Recipe(slug) => Some(("Recipe", open_recipe(slug))),
        Replace::Scene(slug) => Some(("Scene", open_scene(slug))),
        Replace::Lesson(slug) => Some(("Lesson", open_advanced_lesson(slug))),
        _ => None,
    }
}

/// Make `p` the open project and load its lessons for the lessons panel.
fn load_shipped(core: &mut Core, learn: &mut learn::LearnState, p: Project) {
    core.load_project(p);
    learn.reload(&core.project);
}

/// Write an Advanced lesson into ~/Documents/Tir/Lessons/<slug>.tir and load it. The shipped
/// files are compiled in and never written; the student's changed copy is kept as for Scenes.
pub fn open_advanced_lesson(slug: &str) -> anyhow::Result<Project> {
    let dir = tir_home().join("Lessons").join(format!("{slug}.tir"));
    if let Some(kept) = refresh_shipped(&dir, |d| {
        tir_learn::build_advanced_lesson(slug, d).map(|_| ())
    })? {
        recent::remember(&kept);
    }
    Project::load(&dir)
}

/// Write a Recipe into ~/Documents/Tir/Recipes/<slug>.tir and load it.
pub fn open_recipe(slug: &str) -> anyhow::Result<Project> {
    let dir = tir_home().join("Recipes").join(format!("{slug}.tir"));
    if let Some(kept) = refresh_shipped(&dir, |d| tir_learn::build_recipe(slug, d).map(|_| ()))? {
        // The student's changed copy stays reachable from File > Open Recent and the picker.
        recent::remember(&kept);
    }
    Project::load(&dir)
}

#[cfg(test)]
mod seed_tests {
    use super::*;

    #[test]
    fn new_seeds_change_every_seed_and_undo_in_one_step() {
        use tir_core::{ParamKind, ParamValue};
        let reg = tir_nodes::shared_registry();
        let dir = tempfile::tempdir().unwrap();
        let mut core = Core::new(
            tir_learn::build_scene("alpine-massif", dir.path()).unwrap(),
            reg.clone(),
            Mode::Learning,
        );
        let seeds = |g: &Graph| -> Vec<ParamValue> {
            g.nodes
                .values()
                .flat_map(|n| {
                    let s = reg.schema(&n.type_id).unwrap();
                    s.params
                        .iter()
                        .filter(|p| matches!(p.kind, ParamKind::Seed { .. }))
                        .map(|p| n.params.get(&p.name).cloned().unwrap_or(p.default_value()))
                        .collect::<Vec<_>>()
                })
                .collect()
        };
        let before_graph = core.project.graph.clone();
        let before = seeds(&before_graph);
        assert!(
            before.len() >= 4,
            "the scene has noise, erosion, rivers and colour seeds"
        );
        let (structure, cook) = (core.structure_rev, core.cook_rev);
        core.new_seeds_for_everything();
        let after = seeds(&core.project.graph);
        assert!(
            before.iter().zip(&after).all(|(a, b)| a != b),
            "every seed changes"
        );
        assert!(after.iter().all(|v| matches!(v, ParamValue::Int(1..=9999))));
        assert_eq!(core.structure_rev, structure, "no structural change");
        assert_eq!(core.cook_rev, cook + 1, "one recook");
        assert_eq!(
            core.project.history.undo_label().as_deref(),
            Some(NEW_SEEDS)
        );
        core.undo();
        // Undo writes an unset seed back as its default value, which cooks the same.
        assert_eq!(
            tir_learn::normalised_graph(&core.project.graph, &reg),
            tir_learn::normalised_graph(&before_graph, &reg),
            "one undo puts every seed back"
        );
        // Only seeds change.
        core.redo();
        for (id, n) in &core.project.graph.nodes {
            let b = &before_graph.nodes[id];
            for (k, v) in &n.params {
                let seed = matches!(
                    reg.schema(&n.type_id)
                        .unwrap()
                        .param_schema(k)
                        .unwrap()
                        .kind,
                    ParamKind::Seed { .. }
                );
                assert!(seed || b.params.get(k) == Some(v), "{k} changed");
            }
        }
    }

    #[test]
    fn new_seeds_skip_frozen_nodes_and_say_how_many() {
        use tir_core::ParamKind;
        let reg = tir_nodes::shared_registry();
        let dir = tempfile::tempdir().unwrap();
        let mut core = Core::new(
            tir_learn::build_scene("alpine-massif", dir.path()).unwrap(),
            reg.clone(),
            Mode::Standard,
        );
        let seeded: Vec<NodeId> = core
            .project
            .graph
            .nodes
            .values()
            .filter(|n| {
                reg.schema(&n.type_id)
                    .unwrap()
                    .params
                    .iter()
                    .any(|p| matches!(p.kind, ParamKind::Seed { .. }) && p.name == "seed")
            })
            .map(|n| n.id)
            .collect();
        assert!(seeded.len() >= 2);
        let (frozen, other) = (seeded[0], seeded[1]);
        core.project.graph.node_mut(frozen).unwrap().frozen = true;
        let seed = |c: &Core, n: NodeId| {
            let node = &c.project.graph.nodes[&n];
            let p = reg.schema(&node.type_id).unwrap();
            node.params
                .get("seed")
                .cloned()
                .unwrap_or_else(|| p.param_schema("seed").unwrap().default_value())
        };
        let (kept, moved) = (seed(&core, frozen), seed(&core, other));
        core.new_seeds_for_everything();
        assert_eq!(seed(&core, frozen), kept, "the frozen node keeps its seed");
        assert_ne!(seed(&core, other), moved, "the rest get new ones");
        assert!(
            core.status.contains("except 1 frozen node"),
            "{}",
            core.status
        );
    }

    #[test]
    fn slider_edits_are_undoable_and_saved_in_the_history() {
        use tir_core::Section;
        let reg = tir_nodes::shared_registry();
        let dir = tempfile::tempdir().unwrap();
        let mut core = Core::new(
            tir_learn::build_scene("river-gorge", dir.path()).unwrap(),
            reg.clone(),
            Mode::Advanced,
        );
        let graph = core.project.graph.clone();
        let start = core.project.promoted.clone();
        assert!(start.len() >= 3);
        let mut states = vec![start.clone()];
        let edit = |core: &mut Core,
                    states: &mut Vec<Vec<tir_core::Promoted>>,
                    f: &dyn Fn(&mut Vec<tir_core::Promoted>)| {
            let mut v = core.project.promoted.clone();
            f(&mut v);
            core.set_promoted(v.clone());
            assert_eq!(core.project.promoted, v);
            states.push(v);
        };
        let (structure, cook) = (core.structure_rev, core.cook_rev);
        edit(&mut core, &mut states, &|v| {
            v[1].label = "Canyon depth".into();
            v[1].min = 500.0;
            v[1].max = 800.0;
        });
        edit(&mut core, &mut states, &|v| {
            v[2].section = Some(Section::Water)
        });
        edit(&mut core, &mut states, &|v| v.swap(1, 2));
        edit(&mut core, &mut states, &|v| {
            v.pop();
        });
        // Nothing changed is no step.
        core.set_promoted(core.project.promoted.clone());
        assert_eq!(
            core.project.history.undo_label().as_deref(),
            Some("Remove slider")
        );
        assert_eq!(
            (core.structure_rev, core.cook_rev),
            (structure, cook),
            "slider edits neither rebuild the canvas nor recook"
        );
        for want in states.iter().rev().skip(1) {
            core.undo();
            assert_eq!(&core.project.promoted, want);
        }
        for want in states.iter().skip(1) {
            core.redo();
            assert_eq!(&core.project.promoted, want);
        }
        assert_eq!(core.project.graph, graph);
        // The edits are saved in history.jsonl and in promoted.toml, and load back.
        let save = tempfile::tempdir().unwrap();
        core.project.save(save.path()).unwrap();
        let back = Project::load(save.path()).unwrap();
        assert_eq!(back.promoted, *states.last().unwrap());
        assert_eq!(back.history.log, core.project.history.log);
        let ops = std::fs::read_to_string(save.path().join("history.jsonl")).unwrap();
        assert_eq!(ops.matches(r#""op":"set_promoted""#).count(), 12);
        let toml = std::fs::read_to_string(save.path().join("promoted.toml")).unwrap();
        assert_eq!(toml.matches("section = ").count(), 1, "{toml}");
    }
}

#[cfg(test)]
mod dirty_tests {
    use super::*;
    use tir_core::ParamValue;

    fn gorge(dir: &std::path::Path) -> Core {
        Core::new(
            tir_learn::build_scene("river-gorge", dir).unwrap(),
            tir_nodes::shared_registry(),
            Mode::Advanced,
        )
    }

    #[test]
    fn changes_since_the_last_save_or_load_are_unsaved() {
        let dir = tempfile::tempdir().unwrap();
        let mut core = gorge(dir.path());
        assert!(!core.is_dirty(), "just opened");
        let p = core.project.promoted[1].clone();
        core.set_param(p.node, &p.param, ParamValue::Float(p.min));
        assert!(core.is_dirty());
        core.mark_saved();
        assert!(!core.is_dirty());
        // A slider drag after a save coalesces into the same history entry, but is unsaved.
        let len = core.project.history.log.len();
        core.set_param(p.node, &p.param, ParamValue::Float(p.max));
        assert_eq!(core.project.history.log.len(), len, "coalesced");
        assert!(core.is_dirty());
        core.mark_saved();
        core.undo();
        assert!(core.is_dirty(), "undo is a change too");
        core.mark_saved();
        core.set_promoted(vec![]);
        assert!(core.is_dirty(), "slider edits are saved with the project");
        core.mark_saved();
        core.mark_changed();
        assert!(core.is_dirty(), "remembered light and camera");
        // Setting a value it already has is no change.
        core.mark_saved();
        let same = core.project.graph.nodes[&p.node].params[&p.param].clone();
        core.set_param(p.node, &p.param, same);
        assert!(!core.is_dirty());
        // Loading another project starts clean, and an untitled copy with edits is unsaved.
        core.load_project(Project::new("Untitled"));
        assert!(!core.is_dirty());
        core.add_node("fractal_noise", [0.0, 0.0]).unwrap();
        assert!(core.is_dirty());
    }

    #[test]
    fn undo_and_redo_recook_and_rebuild_only_for_what_changed() {
        let dir = tempfile::tempdir().unwrap();
        let mut core = gorge(dir.path());
        let revs = |c: &Core| (c.structure_rev, c.cook_rev);
        // A slider edit (Advanced): neither.
        let mut v = core.project.promoted.clone();
        v[1].max -= 1.0;
        core.set_promoted(v);
        let before = revs(&core);
        core.undo();
        assert_eq!(revs(&core), before, "undoing a slider edit does not recook");
        core.redo();
        assert_eq!(revs(&core), before, "nor does redoing it");
        // A parameter change: recook, no canvas rebuild.
        let p = core.project.promoted[1].clone();
        core.set_param(p.node, &p.param, ParamValue::Float(p.min));
        let (s, c) = revs(&core);
        core.undo();
        assert_eq!(revs(&core), (s, c + 1));
        // A move: the canvas is rebuilt to put the node back, nothing recooks.
        let node = core.project.graph.nodes[&p.node].clone();
        core.apply(Action::MoveNode {
            node: p.node,
            old: node.pos,
            new: [node.pos[0] + 50.0, node.pos[1]],
        });
        let (s, c) = revs(&core);
        core.undo();
        assert_eq!(revs(&core), (s + 1, c));
        assert_eq!(core.project.graph.nodes[&p.node].pos, node.pos);
        // Removing a node: both.
        let (s, c) = revs(&core);
        core.remove_node(p.node);
        core.undo();
        assert_eq!(revs(&core), (s + 2, c + 2));
    }

    #[test]
    fn replay_steps_over_cosmetic_entries() {
        use tir_core::{History, LogEntry};
        let dir = tempfile::tempdir().unwrap();
        let mut core = gorge(dir.path());
        core.project.history = History::new();
        let id = core.add_node("fractal_noise", [0.0, 0.0]).unwrap();
        core.apply(Action::MoveNode {
            node: id,
            old: [0.0, 0.0],
            new: [10.0, 0.0],
        });
        core.set_promoted(vec![]);
        core.set_param(id, "height", ParamValue::Float(300.0));
        core.apply(Action::SetNote {
            node: id,
            old: String::new(),
            new: "hi".into(),
        });
        // A Paint Mask's layer colour never changes the terrain: Replay steps over it too.
        let paint = core.add_node("paint_mask", [0.0, 300.0]).unwrap();
        core.set_param(paint, "colour", ParamValue::Enum("Blue".into()));
        core.set_param(id, "height", ParamValue::Float(400.0));
        let log: Vec<LogEntry> = core.project.history.log.clone();
        let (graph, reg) = (&core.project.graph, &core.registry);
        let flags: Vec<bool> = log
            .iter()
            .map(|e| cosmetic(&e.action, graph, reg))
            .collect();
        assert_eq!(flags, [false, true, true, false, true, false, true, false]);
        let step = |p, forward| replay_step(&log, graph, reg, p, forward);
        // Forward: 0 → 1 (add), then past the move and slider edit to 4 (set), then on.
        assert_eq!(step(0, true), 1);
        assert_eq!(step(1, true), 4);
        assert_eq!(step(4, true), 6);
        assert_eq!(step(6, true), 8, "past the colour");
        assert_eq!(step(8, true), 8);
        // Back: past the colour and the note, then past the cosmetic entries to 1, then 0.
        assert_eq!(step(8, false), 6, "past the colour");
        assert_eq!(step(6, false), 4, "past the note");
        assert_eq!(step(4, false), 1);
        assert_eq!(step(1, false), 0);
        assert_eq!(step(0, false), 0);
        // The move is still applied when replaying past it.
        let g = History::replay(&log, Some(4)).unwrap();
        assert_eq!(g.nodes[&id].pos, [10.0, 0.0]);
    }
}

#[cfg(test)]
mod refresh_tests {
    use super::{Project, refresh_shipped};

    /// The tests that open Advanced lessons share this run's Documents/Tir/Lessons folder.
    static LESSONS: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn a_changed_shipped_copy_is_kept_and_an_untouched_one_is_replaced() {
        let root = std::env::temp_dir().join(format!("tir-refresh-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("rolling-hills.tir");
        let build = |d: &std::path::Path| tir_learn::build_recipe("rolling-hills", d).map(|_| ());
        assert_eq!(refresh_shipped(&dir, build).unwrap(), None);
        // Opening it again without changes keeps nothing extra.
        assert_eq!(refresh_shipped(&dir, build).unwrap(), None);
        // A student's edit survives the next open.
        let g = dir.join("graph.toml");
        let edited = std::fs::read_to_string(&g).unwrap() + "\n# edited\n";
        std::fs::write(&g, &edited).unwrap();
        let kept = refresh_shipped(&dir, build).unwrap().expect("edits kept");
        assert!(kept.ends_with("rolling-hills (your edits 1).tir"));
        assert_eq!(
            std::fs::read_to_string(kept.join("graph.toml")).unwrap(),
            edited
        );
        assert_ne!(std::fs::read_to_string(&g).unwrap(), edited);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// Every file under the shipped `lessons/advanced/` folder with its bytes.
    fn shipped_lessons() -> Vec<(std::path::PathBuf, Vec<u8>)> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../lessons/advanced");
        let mut out = vec![];
        let mut stack = vec![root];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    stack.push(p);
                } else {
                    out.push((p.clone(), std::fs::read(&p).unwrap()));
                }
            }
        }
        out.sort();
        out
    }

    #[test]
    fn an_advanced_lesson_opens_as_a_copy_in_lessons_and_saves_never_reach_the_shipped_files() {
        let _one_at_a_time = LESSONS.lock().unwrap_or_else(|e| e.into_inner());
        let before = shipped_lessons();
        assert!(before.len() >= 6, "both lessons are in the repository");
        for l in tir_learn::all_advanced_lessons() {
            let mut p = super::open_advanced_lesson(l.slug).unwrap();
            let dir = super::tir_home()
                .join("Lessons")
                .join(format!("{}.tir", l.slug));
            assert_eq!(p.dir.as_deref(), Some(dir.as_path()), "{}", l.slug);
            assert_eq!(p.meta.name, l.name);
            let lessons = tir_learn::load_lessons(&p).unwrap();
            assert!(lessons.len() == 1 && lessons[0].1.advanced, "{}", l.slug);
            // The student changes it and saves: the save goes to the copy.
            p.meta.description.push_str(" (changed)");
            p.save(&dir).unwrap();
            assert_eq!(
                shipped_lessons(),
                before,
                "{}: shipped files changed",
                l.slug
            );
            // Opening it again gives a fresh copy and keeps the changed one beside it.
            let again = super::open_advanced_lesson(l.slug).unwrap();
            assert_eq!(again.meta.description, l.description);
            let kept = dir
                .parent()
                .unwrap()
                .join(format!("{} (your edits 1).tir", l.slug));
            assert!(
                Project::load(&kept)
                    .unwrap()
                    .meta
                    .description
                    .ends_with("(changed)"),
                "{}",
                l.slug
            );
        }
        assert_eq!(shipped_lessons(), before);
        std::fs::remove_dir_all(super::tir_home().join("Lessons")).unwrap();
    }

    /// Choosing an Advanced lesson opens that lesson (not a Scene or Recipe of the same name),
    /// and its lessons panel shows in the modes whose picker offers it.
    #[test]
    fn replacing_with_a_lesson_opens_it_with_its_panel() {
        use super::{Core, Mode, Replace, learn, load_shipped, open_shipped};
        let _one_at_a_time = LESSONS.lock().unwrap_or_else(|e| e.into_inner());
        let reg = tir_nodes::shared_registry();
        for l in tir_learn::all_advanced_lessons() {
            for (mode, panel) in [
                (Mode::Learning, true),
                (Mode::Standard, false),
                (Mode::Advanced, true),
            ] {
                let (kind, opened) = open_shipped(&Replace::Lesson(l.slug.into())).unwrap();
                assert_eq!(kind, "Lesson");
                let p = opened.unwrap();
                assert!(
                    p.dir
                        .as_ref()
                        .unwrap()
                        .ends_with(format!("Lessons/{}.tir", l.slug)),
                    "{:?}",
                    p.dir
                );
                let mut core = Core::new(Project::new("Untitled"), reg.clone(), mode);
                let mut state = learn::LearnState::default();
                load_shipped(&mut core, &mut state, p);
                assert_eq!(core.project.meta.name, l.name);
                assert!(state.lessons.len() == 1 && state.lessons[0].1.advanced);
                assert_eq!(
                    learn::show_panel(mode, &state),
                    panel,
                    "{}: {mode:?}",
                    l.slug
                );
            }
        }
        assert!(open_shipped(&Replace::Empty).is_none());
        std::fs::remove_dir_all(super::tir_home().join("Lessons")).unwrap();
    }
}

#[cfg(test)]
mod settings_tests {
    use super::*;

    const SAMPLE: &str = "recent = [\"/a/one.tir\", \"/b/two.tir\"]\nmode = \"learning\"\n\n[assistant]\nmode = \"local\"\nmodel = \"llama\"\n";

    #[test]
    fn the_saved_preview_size_allows_4k_and_nothing_bigger() {
        let size = |v: &str| preview_res_from(&format!("preview_res = {v}").parse().unwrap());
        assert_eq!(size("4096"), 4096);
        assert_eq!(size("2048"), 2048);
        assert_eq!(size("8192"), 1024);
        assert_eq!(size("300"), 1024);
        assert_eq!(preview_res_from(&toml::Table::new()), 1024);
    }

    #[test]
    fn save_keeps_other_keys_tables_and_recent() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("settings.toml");
        std::fs::write(&p, SAMPLE).unwrap();
        save_setting_at(&p, "mode", "\"standard\"");
        save_setting_at(&p, "preview_res", "512");
        let t = read_settings(&p);
        assert_eq!(mode_from(&t), Mode::Standard);
        assert_eq!(t["preview_res"].as_integer(), Some(512));
        assert_eq!(t["recent"].as_array().unwrap().len(), 2);
        assert_eq!(t["assistant"]["mode"].as_str(), Some("local"));
        assert_eq!(t["assistant"]["model"].as_str(), Some("llama"));
        assert_eq!(
            std::fs::read_to_string(dir.path().join("settings.toml.bak")).unwrap(),
            SAMPLE
        );
    }

    #[test]
    fn every_mode_round_trips_through_the_settings_file() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("settings.toml");
        std::fs::write(&p, SAMPLE).unwrap();
        for m in Mode::ALL {
            save_setting_at(&p, "mode", &format!("\"{}\"", m.key()));
            assert_eq!(mode_from(&read_settings(&p)), m);
        }
        assert!(
            std::fs::read_to_string(&p)
                .unwrap()
                .contains("mode = \"advanced\"")
        );
        assert_eq!(
            Mode::from_key("expert"),
            Mode::Learning,
            "unknown falls back"
        );
        assert!(Mode::Advanced.advanced());
        assert!(!Mode::Standard.advanced() && !Mode::Learning.advanced());
    }

    #[test]
    fn malformed_file_falls_back_and_is_backed_up() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("settings.toml");
        std::fs::write(&p, "mode = [oops\n").unwrap();
        assert_eq!(mode_from(&read_settings(&p)), Mode::Learning);
        save_setting_at(&p, "mode", "\"standard\"");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("settings.toml.bak")).unwrap(),
            "mode = [oops\n"
        );
        assert_eq!(mode_from(&read_settings(&p)), Mode::Standard);
    }

    #[test]
    fn toggling_the_textured_preview_recooks_only_a_material_and_never_the_terrain() {
        let mut core = Core::new(
            Project::new("T"),
            tir_nodes::shared_registry(),
            Mode::Standard,
        );
        let cook_rev = core.cook_rev;
        let mut rev = 0;
        textured_preview_changed(&core, &mut rev);
        assert_eq!(rev, 0, "no material, nothing to cook");
        core.project.materials = Some(tir_core::Materials::starter());
        textured_preview_changed(&core, &mut rev);
        textured_preview_changed(&core, &mut rev);
        assert_eq!(rev, 2);
        // The Unreal auto-push follows cook_rev, which a view setting must not move.
        assert_eq!(core.cook_rev, cook_rev);
    }

    #[test]
    fn settings_on_nodes_defaults_off_and_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("settings.toml");
        std::fs::write(&p, SAMPLE).unwrap();
        assert!(!settings_on_nodes_from(&read_settings(&p)), "missing key");
        for on in [false, true, false] {
            save_setting_at(&p, SETTINGS_ON_NODES, &on.to_string());
            assert_eq!(settings_on_nodes_from(&read_settings(&p)), on);
        }
        assert_eq!(
            mode_from(&read_settings(&p)),
            mode_from(&SAMPLE.parse().unwrap())
        );
    }

    #[test]
    fn textured_preview_defaults_on_and_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("settings.toml");
        std::fs::write(&p, SAMPLE).unwrap();
        assert!(textured_preview_from(&read_settings(&p)), "missing key");
        for on in [false, true, false] {
            save_setting_at(&p, "textured_preview", &on.to_string());
            assert_eq!(textured_preview_from(&read_settings(&p)), on);
        }
        assert_eq!(
            mode_from(&read_settings(&p)),
            mode_from(&SAMPLE.parse().unwrap())
        );
    }

    #[test]
    fn tests_never_touch_the_owners_documents_folder() {
        let real = tir_core::folders::tir_dir().unwrap();
        for p in [tir_home(), settings_path(), crate::presets::presets_root()] {
            assert!(!p.starts_with(&real), "{} is the owner's", p.display());
            assert!(p.starts_with(std::env::temp_dir()), "{}", p.display());
        }
        // Changing the mode writes the test run's own settings, never the owner's.
        let before = std::fs::read(real.join("settings.toml")).ok();
        let mut core = Core::new(
            Project::new("t"),
            tir_nodes::shared_registry(),
            Mode::Learning,
        );
        core.set_mode(Mode::Advanced);
        assert_eq!(std::fs::read(real.join("settings.toml")).ok(), before);
        assert!(settings_path().is_file());
    }

    #[test]
    fn missing_file_is_created() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("sub/settings.toml");
        save_setting_at(&p, "show_scene_picker", "false");
        assert_eq!(
            read_settings(&p)["show_scene_picker"].as_bool(),
            Some(false)
        );
    }
}

#[cfg(test)]
pub(crate) mod glyph_tests {
    /// True when `c` draws as itself in egui's default proportional font, not as the empty-box
    /// replacement. `Fonts::has_glyph` cannot tell: it reports false for any character that
    /// happens to live in the same font as the box (the emoji font), so this compares the
    /// glyph egui actually lays out with the one it lays out for a character no font has.
    pub(crate) fn drawable(ctx: &egui::Context, c: char) -> bool {
        let font = egui::FontId::proportional(14.0);
        let uv = |s: char| {
            ctx.fonts_mut(|f| {
                let g = f.layout_no_wrap(s.to_string(), font.clone(), egui::Color32::WHITE);
                g.rows[0].row.glyphs[0].uv_rect
            })
        };
        uv(c) != uv('\u{10FFFD}')
    }

    #[test]
    fn the_glyph_check_tells_drawn_characters_from_the_box() {
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(egui::RawInput::default(), |_| {});
        out.textures_delta.clear();
        for c in ['a', '—', '“', '😀'] {
            assert!(drawable(&ctx, c), "{c:?}");
        }
        assert!(!drawable(&ctx, '\u{E8FF}'));
    }

    /// Every non-ASCII character inside a string or char literal in `src`, with its line.
    fn literal_chars(src: &str) -> Vec<(char, usize)> {
        let mut out = vec![];
        for (n, line) in src.lines().enumerate() {
            if line.trim_start().starts_with("//") {
                continue;
            }
            let mut in_str = false;
            let mut escaped = false;
            let mut chars = line.chars().peekable();
            while let Some(c) = chars.next() {
                if in_str {
                    if escaped {
                        escaped = false;
                    } else if c == '\\' {
                        escaped = true;
                    } else if c == '"' {
                        in_str = false;
                    } else if !c.is_ascii() {
                        out.push((c, n + 1));
                    }
                } else if c == '"' {
                    in_str = true;
                } else if c == '\'' {
                    // A char literal such as '▸' (lifetimes have no closing quote here).
                    let rest: String = chars.clone().take(3).collect();
                    let mut it = rest.chars();
                    if let (Some(ch), Some('\'')) = (it.next(), it.next())
                        && !ch.is_ascii()
                    {
                        out.push((ch, n + 1));
                    }
                } else if c == '/' && chars.peek() == Some(&'/') {
                    break;
                }
            }
        }
        out
    }

    /// Text the app draws must be in egui's default fonts, or it shows as an empty box.
    #[test]
    fn every_character_in_the_ui_strings_is_in_the_default_fonts() {
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(egui::RawInput::default(), |_| {});
        out.textures_delta.clear();
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut missing = vec![];
        let mut files: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|x| x == "rs"))
            .collect();
        files.sort();
        assert!(files.len() > 10, "found the sources");
        for path in files {
            let src = std::fs::read_to_string(&path).unwrap();
            for (c, line) in literal_chars(&src) {
                if !drawable(&ctx, c) {
                    let file = path.file_name().unwrap().to_string_lossy().into_owned();
                    missing.push(format!("{file}:{line} {c:?} U+{:04X}", c as u32));
                }
            }
        }
        assert!(
            missing.is_empty(),
            "not in the fonts:\n{}",
            missing.join("\n")
        );
    }

    #[test]
    fn the_scan_finds_literal_characters_and_skips_comments() {
        // Escapes, so this file itself has no such characters for the scan to find.
        let src =
            "// \u{201C}x\u{201D}\nlet a = \"a \u{25B8} b\"; // \u{270E}\nlet c = '\u{25C9}';\n";
        let found: Vec<char> = literal_chars(src).into_iter().map(|(c, _)| c).collect();
        assert_eq!(found, vec!['\u{25B8}', '\u{25C9}']);
    }
}

/// The whole app on a headless wgpu device of its own, for tests of its wiring (the picker,
/// replacing the project). `None` when there is no adapter (CI containers); on the Mac it must
/// be `Some`. It uses this test run's own Tír folder ([`tir_home`]).
#[cfg(test)]
pub(crate) fn test_app() -> Option<TirApp> {
    test_render_state().map(|rs| TirApp::with_render_state(&rs))
}

/// A headless wgpu device with the adapter's full limits and an egui renderer on it, as eframe
/// makes for the window. `None` when there is no adapter.
#[cfg(test)]
pub(crate) fn test_render_state() -> Option<egui_wgpu::RenderState> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        ..Default::default()
    }))
    .ok()?;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("tir-ui test"),
        required_limits: adapter.limits(),
        ..Default::default()
    }))
    .ok()?;
    let target_format = wgpu::TextureFormat::Bgra8Unorm;
    let renderer = egui_wgpu::Renderer::new(&device, target_format, Default::default());
    Some(egui_wgpu::RenderState {
        available_adapters: vec![adapter.clone()],
        adapter,
        instance,
        device,
        queue,
        target_format,
        renderer: Arc::new(egui::mutex::RwLock::new(renderer)),
        surface_config: egui_wgpu::SurfaceConfig {
            present_mode: wgpu::PresentMode::AutoVsync,
            desired_maximum_frame_latency: None,
        },
    })
}

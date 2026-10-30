//! Tír desktop shell: Simple view ⇄ node graph, viewport, Learn layer, Replay, Build.

mod assistant;
mod canvas;
mod cook;
mod learn;
mod panels;
mod picker;
mod presets;
mod recent;
mod sliders;
pub mod unreal;
mod viewport;

use cook::{CookRequest, CookWorker};
use egui_snarl::Snarl;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use tir_core::{Action, CookTarget, Engine, Graph, NodeId, Registry, Value};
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

/// Per-user settings, kept outside any project (~/Documents/Tir/settings.toml).
pub(crate) fn settings_path() -> PathBuf {
    let home = std::env::var("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir());
    home.join("Documents").join("Tir").join("settings.toml")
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
    read_settings(&settings_path())
        .get("preview_res")
        .and_then(|v| v.as_integer())
        .and_then(|v| u32::try_from(v).ok())
        .filter(|r| [256, 512, 1024, 2048].contains(r))
        .unwrap_or(1024)
}

/// Everything the canvas viewer and panels mutate. Kept separate from GPU state so the snarl
/// viewer can borrow it mutably while the widget runs.
pub struct Core {
    pub project: Project,
    pub registry: Arc<Registry>,
    pub selected: Option<NodeId>,
    pub solo: Option<NodeId>,
    pub highlight: Option<NodeId>,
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
}

pub struct ReplayState {
    pub pos: usize,
    pub playing: bool,
    pub speed: f32,
    pub last_tick: f64,
    pub graph: Graph,
}

/// True when an action only edits nodes in place (no nodes or wires added or removed).
fn edits_in_place(a: &Action) -> bool {
    match a {
        Action::SetParam { .. }
        | Action::MoveNode { .. }
        | Action::SetNote { .. }
        | Action::SetPromoted { .. } => true,
        Action::Group { actions, .. } => actions.iter().all(edits_in_place),
        _ => false,
    }
}

/// Label of the Edit menu item and of its undo step.
pub const NEW_SEEDS: &str = "New seeds for everything";

/// One undoable step that gives every Seed parameter in `graph` a new value in 1..=9999 (the
/// range of a promoted seed slider), different from its current one. `salt` picks the values.
pub fn new_seeds_action(graph: &Graph, registry: &Registry, salt: u64) -> Option<Action> {
    use tir_core::{ParamKind, ParamValue};
    let mut actions = vec![];
    for (id, node) in &graph.nodes {
        let Some(schema) = registry.schema(&node.type_id) else {
            continue;
        };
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
    (!actions.is_empty()).then(|| Action::Group {
        label: NEW_SEEDS.into(),
        actions,
    })
}

impl Core {
    pub fn apply(&mut self, action: Action) {
        let structural = !edits_in_place(&action);
        let cosmetic = action.is_cosmetic();
        let p = &mut self.project;
        match p
            .history
            .apply_in(&mut p.graph, &mut p.promoted, action, "")
        {
            Ok(()) => {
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
        let p = &mut self.project;
        if let Ok(true) = p.history.undo_in(&mut p.graph, &mut p.promoted) {
            self.structure_rev += 1;
            self.cook_rev += 1;
        }
    }

    pub fn undo_last_is_disconnect(&self) -> bool {
        self.project.history.undo_label().as_deref() == Some("Disconnect")
    }

    pub fn redo(&mut self) {
        let p = &mut self.project;
        if let Ok(true) = p.history.redo_in(&mut p.graph, &mut p.promoted) {
            self.structure_rev += 1;
            self.cook_rev += 1;
        }
    }

    /// Edit > New seeds for everything: one undo step, then the usual background cook.
    pub fn new_seeds_for_everything(&mut self) {
        let salt = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        match new_seeds_action(&self.project.graph, &self.registry, salt) {
            Some(a) => self.apply(a),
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
        };
        self.apply(Action::AddNode { node });
        self.selected = Some(id);
        Some(id)
    }

    pub fn remove_node(&mut self, id: NodeId) {
        if let Some(node) = self.project.graph.nodes.get(&id).cloned() {
            let wires: Vec<_> = self
                .project
                .graph
                .wires
                .iter()
                .filter(|w| w.from.node == id || w.to.node == id)
                .copied()
                .collect();
            let was_output = self.project.graph.output == Some(id);
            self.apply(Action::RemoveNode {
                node,
                wires,
                was_output,
            });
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
        self.solo = None;
        self.thumbs.clear();
        self.replay = None;
        self.load_count += 1;
        self.structure_rev += 1;
        self.cook_rev += 1;
    }
}

pub struct TirApp {
    pub core: Core,
    engine: Arc<Engine>,
    worker: CookWorker,
    snarl: Snarl<NodeId>,
    snarl_rev: u64,
    cooked_rev: u64,
    last_cook_ms: f64,
    last_nodes_cooked: usize,
    result: Option<Vec<Value>>,
    colour_result: Option<Arc<tir_core::ColourField>>,
    water_result: Option<Arc<tir_core::Field>>,
    viewport: viewport::ViewportWidget,
    show_graph: bool,
    reveal_started: Option<f64>,
    learn: learn::LearnState,
    build: panels::BuildDialog,
    gpu_name: String,
    preview_res: u32,
    /// The view currently shows the quick low-resolution pass; the full one is still cooking.
    cook_partial: bool,
    pub assistant: assistant::AssistantState,
    pub unreal: unreal::UnrealState,
    picker: picker::PickerState,
    /// Untitled copies ("Start from this") and Save as My Preset.
    presets: presets::PresetState,
    /// Recently opened or saved project folders, newest first.
    recent: Vec<PathBuf>,
}

impl TirApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        let rs = cc.wgpu_render_state.as_ref().ok_or(
            "Tír needs a graphics card that supports Metal/wgpu, but none was found. \
             Update macOS or try another Mac.",
        )?;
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
        let mut core = Core {
            project: Project::new("Untitled"),
            registry,
            selected: None,
            solo: None,
            highlight: None,
            thumbs: HashMap::new(),
            pending: vec![],
            structure_rev: 1,
            cook_rev: 1,
            status: String::new(),
            beginner_palette: true,
            mode: Mode::Learning,
            search: String::new(),
            replay: None,
            load_count: 0,
        };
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
            snarl_rev: 0,
            cooked_rev: 0,
            last_cook_ms: 0.0,
            last_nodes_cooked: 0,
            result: None,
            colour_result: None,
            water_result: None,
            viewport,
            show_graph: standard,
            reveal_started: None,
            learn: learn::LearnState::default(),
            build: panels::BuildDialog::default(),
            gpu_name,
            preview_res: load_preview_res(),
            cook_partial: false,
            assistant: assistant::AssistantState::new(),
            unreal: unreal::UnrealState::default(),
            picker: picker::PickerState::new(),
            presets: presets::PresetState::default(),
            recent,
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
        Ok(app)
    }

    fn request_cook(&mut self) {
        let graph = self.core.graph().clone();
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
                .is_some_and(|o| o.kind != tir_core::DataKind::Colour)
        });
        let Some(node) = preferred.filter(|n| wired.contains(n)).or(fallback) else {
            self.result = None;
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
        self.worker.request(CookRequest {
            rev: self.core.cook_rev,
            graph,
            node,
            target: CookTarget::square(self.preview_res, self.core.project.meta.extent),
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
            coarse_res: (self.preview_res > 256).then_some(256),
        });
    }

    fn sync_snarl(&mut self) {
        if self.snarl_rev == self.core.structure_rev {
            return;
        }
        self.snarl = canvas::build_snarl(self.core.graph());
        self.snarl_rev = self.core.structure_rev;
    }

    fn poll_cook(&mut self, ctx: &egui::Context) {
        if let Some(resp) = self.worker.poll() {
            if resp.rev < self.cooked_rev {
                return;
            }
            self.cooked_rev = resp.rev;
            self.last_cook_ms = resp.millis;
            self.last_nodes_cooked = resp.stats.cooked;
            self.cook_partial = resp.partial;
            match resp.result {
                Ok(v) => {
                    self.colour_result = match resp.colour {
                        Some(Value::Colour(c)) => Some(c),
                        _ => None,
                    };
                    self.water_result = resp.water.as_ref().and_then(|v| v.field().cloned());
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
        let (undo, redo, save, del) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::COMMAND, Key::Z),
                i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z),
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
            && let Some(id) = self.core.selected
        {
            self.core.remove_node(id);
        }
    }

    fn save(&mut self, save_as: bool) {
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
            match self.core.project.save(&d) {
                Ok(()) => {
                    self.core.status = format!("Saved {}", d.display());
                    self.finish_staged_save(&d);
                    self.recent = recent::remember(&d);
                }
                Err(e) => self.core.status = format!("Save failed: {e}"),
            }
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

    fn open_recipe_ui(&mut self, slug: &str) {
        match open_recipe(slug) {
            Ok(p) => {
                self.core.load_project(p);
                self.learn.reload(&self.core.project);
                self.show_graph = self.core.mode != Mode::Learning;
                self.reveal_started = None;
                self.apply_project_view();
                self.remember_open_project();
            }
            Err(e) => self.core.status = format!("Recipe failed: {e}"),
        }
    }

    /// Open one of the shipped Scenes (written to ~/Documents/Tir/Scenes/<slug>.tir first).
    fn open_scene_ui(&mut self, slug: &str) {
        match open_scene(slug) {
            Ok(p) => {
                self.core.load_project(p);
                self.learn.reload(&self.core.project);
                self.show_graph = true;
                self.reveal_started = None;
                self.apply_project_view();
                self.remember_open_project();
            }
            Err(e) => self.core.status = format!("Scene failed: {e}"),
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
        self.core.status = "Light and camera saved with the project (save to keep them)".into();
    }

    fn step_replay(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        let log = self.core.project.history.log.clone();
        if let Some(r) = &mut self.core.replay {
            if r.playing && now - r.last_tick > 0.9 / r.speed as f64 {
                r.last_tick = now;
                if r.pos < log.len() {
                    r.pos += 1;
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
                let mask = self
                    .result
                    .as_ref()
                    .and_then(|v| v.iter().find(|x| matches!(x, Value::Mask(_))))
                    .and_then(|v| v.field().cloned());
                let colour = self.colour_result.clone();
                let water = self.water_result.clone();
                self.viewport.show(
                    ui,
                    height.as_deref(),
                    colour.as_deref(),
                    mask.as_deref(),
                    water.as_deref(),
                );
            });
        panels::build_window(self, &ctx);
        unreal::window(self, &ctx);
        picker::show(self, &ctx);
        presets::show(self, &ctx);

        // Apply actions queued by the canvas viewer, then sync.
        let pending = std::mem::take(&mut self.core.pending);
        for a in pending {
            self.core.apply(a);
        }
        self.sync_snarl();
        if self.cooked_rev != self.core.cook_rev && !self.core.graph().nodes.is_empty() {
            // Only one request per rev: remember the rev we asked for.
            if self.viewport.requested_rev != self.core.cook_rev {
                self.viewport.requested_rev = self.core.cook_rev;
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
    let home = std::env::var("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir());
    let dir = home
        .join("Documents")
        .join("Tir")
        .join("Scenes")
        .join(format!("{slug}.tir"));
    if let Some(kept) = refresh_shipped(&dir, |d| tir_learn::build_scene(slug, d).map(|_| ()))? {
        // The student's changed copy stays reachable from File > Open Recent and the picker.
        recent::remember(&kept);
    }
    Project::load(&dir)
}

/// Write a Recipe into ~/Documents/Tir/Recipes/<slug>.tir and load it.
pub fn open_recipe(slug: &str) -> anyhow::Result<Project> {
    let home = std::env::var("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir());
    let dir = home
        .join("Documents")
        .join("Tir")
        .join("Recipes")
        .join(format!("{slug}.tir"));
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
        let mut core = Core {
            project: tir_learn::build_scene("alpine-massif", dir.path()).unwrap(),
            registry: reg.clone(),
            selected: None,
            solo: None,
            highlight: None,
            thumbs: HashMap::new(),
            pending: vec![],
            structure_rev: 1,
            cook_rev: 1,
            status: String::new(),
            beginner_palette: true,
            mode: Mode::Learning,
            search: String::new(),
            replay: None,
            load_count: 0,
        };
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
    fn slider_edits_are_undoable_and_saved_in_the_history() {
        use tir_core::Section;
        let reg = tir_nodes::shared_registry();
        let dir = tempfile::tempdir().unwrap();
        let mut core = Core {
            project: tir_learn::build_scene("river-gorge", dir.path()).unwrap(),
            registry: reg.clone(),
            selected: None,
            solo: None,
            highlight: None,
            thumbs: HashMap::new(),
            pending: vec![],
            structure_rev: 1,
            cook_rev: 1,
            status: String::new(),
            beginner_palette: false,
            mode: Mode::Advanced,
            search: String::new(),
            replay: None,
            load_count: 0,
        };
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
mod refresh_tests {
    use super::refresh_shipped;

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
}

#[cfg(test)]
mod settings_tests {
    use super::*;

    const SAMPLE: &str = "recent = [\"/a/one.tir\", \"/b/two.tir\"]\nmode = \"learning\"\n\n[assistant]\nmode = \"local\"\nmodel = \"llama\"\n";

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

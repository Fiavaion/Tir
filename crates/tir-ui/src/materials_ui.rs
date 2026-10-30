//! The Material panel: the landscape material sent to Unreal, one row per layer (up to 8),
//! each with where it shows (its mask) and what it looks like (a texture set). Every change is
//! one undo step. Texture files are chosen and copied into the project's `materials/` folder on
//! a worker thread, and texture colours are read on one too, so the window never waits.

use crate::{Mode, TirApp};
use egui::{Context, Ui};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use tir_core::material::{MAX_LAYERS, SURFACE_LAYERS, plain_name, starter_texture};
use tir_core::{Blend, DataKind, Graph, LayerMask, MaterialLayer, Materials, Registry};

/// One of a layer's three texture slots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Albedo,
    Normal,
    Roughness,
}

impl Slot {
    const ALL: [Slot; 3] = [Slot::Albedo, Slot::Normal, Slot::Roughness];

    fn key(self) -> &'static str {
        match self {
            Slot::Albedo => "albedo",
            Slot::Normal => "normal",
            Slot::Roughness => "roughness",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Slot::Albedo => "Colour",
            Slot::Normal => "Bumps (normal map)",
            Slot::Roughness => "Roughness",
        }
    }

    fn help(self) -> &'static str {
        match self {
            Slot::Albedo => "The colour picture of the ground.",
            Slot::Normal => {
                "A normal map gives the ground small bumps that catch the light. Unreal expects \
                 the DirectX style (sometimes labelled DX)."
            }
            Slot::Roughness => "White is rough and matt, black is smooth and shiny.",
        }
    }

    pub fn of(self, l: &mut MaterialLayer) -> &mut Option<String> {
        match self {
            Slot::Albedo => &mut l.albedo,
            Slot::Normal => &mut l.normal,
            Slot::Roughness => &mut l.roughness,
        }
    }
}

/// The starter sets a slot can pick from.
const STARTER_SETS: [&str; 3] = ["Grass", "Rock", "Snow"];

/// Image types Unreal's side imports.
const TEXTURE_TYPES: [&str; 4] = ["png", "jpg", "jpeg", "tga"];

type PickResult = Result<(usize, Slot, String), String>;
/// A texture file: the project folder it is read from and its path there.
type TextureKey = (Option<PathBuf>, String);

pub struct MaterialsState {
    pub open: bool,
    /// The layer whose weight the viewport's Mask view shows.
    show: Option<usize>,
    /// Bumps when `show` changes. Like the group Mask view's, it is separate from
    /// `Core::cook_rev`: showing a layer is not a terrain change (the Unreal auto-push follows
    /// `cook_rev`).
    pub view_rev: u64,
    /// The view revision a cook was last asked for, and the last one whose weight arrived.
    pub requested: u64,
    cooked: u64,
    /// The shown layer's weight, as cooked for it.
    pub mask: Option<std::sync::Arc<tir_core::Field>>,
    pick: Option<Receiver<PickResult>>,
    /// Mean colours (linear) of texture files, by project folder and path.
    swatches: HashMap<TextureKey, [f32; 3]>,
    swatch_pending: HashSet<TextureKey>,
    swatch_tx: Sender<(TextureKey, [f32; 3])>,
    swatch_rx: Receiver<(TextureKey, [f32; 3])>,
    message: String,
}

impl Default for MaterialsState {
    fn default() -> Self {
        let (swatch_tx, swatch_rx) = channel();
        MaterialsState {
            open: false,
            show: None,
            view_rev: 0,
            requested: 0,
            cooked: 0,
            mask: None,
            pick: None,
            swatches: HashMap::new(),
            swatch_pending: HashSet::new(),
            swatch_tx,
            swatch_rx,
            message: String::new(),
        }
    }
}

impl MaterialsState {
    /// The layer shown on the terrain (closing the panel stops showing it).
    pub fn shown_layer(&self) -> Option<usize> {
        self.show
    }

    /// What a cook request asks for: the shown layer and the view revision.
    pub fn shown_request(&self) -> Option<(usize, u64)> {
        self.show.map(|i| (i, self.view_rev))
    }

    /// True while a layer is shown and no complete weight has been cooked for it yet.
    pub fn needs_cook(&self) -> bool {
        self.show.is_some() && self.cooked != self.view_rev
    }

    /// Show layer `i` (or none). True when that changed what is shown.
    pub fn show(&mut self, i: Option<usize>) -> bool {
        if self.show == i {
            return false;
        }
        self.show = i;
        self.mask = None;
        self.view_rev += 1;
        true
    }

    /// Take the weight a cook sent, if it was cooked for the layer and view revision shown
    /// now; a weight for another layer, or for a group's mask request, is dropped.
    pub fn accept(
        &mut self,
        for_show: Option<(usize, u64)>,
        mask: Option<std::sync::Arc<tir_core::Field>>,
        partial: bool,
    ) {
        let Some((layer, rev)) = for_show else {
            return;
        };
        if self.show != Some(layer) || rev != self.view_rev {
            return;
        }
        self.mask = mask;
        if !partial {
            self.cooked = rev;
        }
    }

    /// A layer's swatch colour (linear, tint applied), asking a worker for it the first time.
    fn swatch(&mut self, dir: &Option<PathBuf>, l: &MaterialLayer) -> [f32; 3] {
        let base = match &l.albedo {
            None => tir_cli::materials::NO_ALBEDO,
            Some(p) => {
                let key = (dir.clone(), p.clone());
                match self.swatches.get(&key) {
                    Some(c) => *c,
                    None => {
                        if self.swatch_pending.insert(key.clone()) {
                            let tx = self.swatch_tx.clone();
                            std::thread::spawn(move || {
                                let c = tir_cli::materials::read_texture(key.0.as_deref(), &key.1)
                                    .ok()
                                    .and_then(|b| tir_cli::materials::mean_albedo(&b))
                                    .unwrap_or(tir_cli::materials::NO_ALBEDO);
                                let _ = tx.send((key, c));
                            });
                        }
                        tir_cli::materials::NO_ALBEDO
                    }
                }
            }
        };
        [0, 1, 2].map(|k| base[k] * l.tint[k])
    }
}

/// "Surface: Grass + Soil", "Mask: Height Select (node 4)" or "Nowhere (fills the gaps)".
pub fn mask_label(g: &Graph, reg: &Registry, m: &LayerMask) -> String {
    match m {
        LayerMask::Surface { surface } if surface.is_empty() => "Nowhere of its own".into(),
        LayerMask::Surface { surface } => format!("Surface: {}", surface.join(" + ")),
        LayerMask::Node { node, pin } => match g.nodes.get(node) {
            Some(n) => {
                let schema = reg.schema(&n.type_id);
                let label = schema.map_or(n.type_id.clone(), |s| s.label.clone());
                let pin_name = schema
                    .and_then(|s| s.outputs.get(*pin as usize))
                    .filter(|_| schema.is_some_and(|s| s.outputs.len() > 1))
                    .map(|p| format!(" · {}", p.name))
                    .unwrap_or_default();
                format!("Mask: {label} (node {}){pin_name}", node.0)
            }
            None => format!("Mask: node {} is gone", node.0),
        },
    }
}

/// Every mask output in the graph, as (label, mask).
pub fn graph_masks(g: &Graph, reg: &Registry) -> Vec<(String, LayerMask)> {
    let mut v = vec![];
    for (id, n) in &g.nodes {
        let Some(s) = reg.schema(&n.type_id) else {
            continue;
        };
        for (pin, o) in s.outputs.iter().enumerate() {
            if o.kind == DataKind::Mask {
                let m = LayerMask::Node {
                    node: *id,
                    pin: pin as u16,
                };
                v.push((mask_label(g, reg, &m), m));
            }
        }
    }
    v
}

/// A new layer's name: "Layer N", free among `m`'s names.
pub fn new_layer_name(m: &Materials) -> String {
    (m.layers.len() + 1..)
        .map(|i| format!("Layer {i}"))
        .find(|n| !m.layers.iter().any(|l| l.name.eq_ignore_ascii_case(n)))
        .expect("a free name")
}

/// Copy `from` into `<dir>/materials/` under a plain name (an existing file with other
/// content gets a numbered name) and return the project-relative path.
pub fn copy_texture(dir: &Path, from: &Path) -> Result<String, String> {
    let ext = from
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .filter(|e| TEXTURE_TYPES.contains(&e.as_str()))
        .ok_or("Choose a PNG, JPG or TGA picture.")?;
    let bytes = std::fs::read(from).map_err(|e| format!("Could not read the file: {e}"))?;
    let stem: String = from
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .take(48)
        .collect();
    let stem = if stem.trim_matches('-').is_empty() {
        "texture".to_string()
    } else {
        stem
    };
    let folder = dir.join("materials");
    std::fs::create_dir_all(&folder)
        .map_err(|e| format!("Could not make {}: {e}", folder.display()))?;
    for n in 1.. {
        let name = if n == 1 {
            format!("{stem}.{ext}")
        } else {
            format!("{stem}-{n}.{ext}")
        };
        let to = folder.join(&name);
        match std::fs::read(&to) {
            Ok(existing) if existing == bytes => return Ok(format!("materials/{name}")),
            Ok(_) => continue,
            Err(_) => {
                std::fs::write(&to, &bytes).map_err(|e| format!("Could not copy the file: {e}"))?;
                return Ok(format!("materials/{name}"));
            }
        }
    }
    unreachable!()
}

/// Ask for a texture file and copy it into the project, all on a worker thread.
fn start_pick(app: &mut TirApp, layer: usize, slot: Slot) {
    let Some(dir) = app
        .core
        .project
        .dir
        .clone()
        .or_else(|| app.presets.staging_dir(app.core.load_count))
    else {
        app.materials.message =
            "Save the project first: chosen textures are copied into its folder.".into();
        return;
    };
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let picked = pollster::block_on(
            rfd::AsyncFileDialog::new()
                .set_title("Choose a texture")
                .add_filter("Pictures", &TEXTURE_TYPES)
                .pick_file(),
        );
        if let Some(f) = picked {
            let _ = tx.send(copy_texture(&dir, f.path()).map(|p| (layer, slot, p)));
        }
    });
    app.materials.pick = Some(rx);
    app.materials.message.clear();
}

/// Finish a texture pick and collect texture colours read on the workers.
fn poll(app: &mut TirApp, ctx: &Context) {
    while let Ok((key, c)) = app.materials.swatch_rx.try_recv() {
        app.materials.swatch_pending.remove(&key);
        app.materials.swatches.insert(key, c);
        ctx.request_repaint();
    }
    let Some(rx) = &app.materials.pick else {
        return;
    };
    match rx.try_recv() {
        Ok(Ok((layer, slot, path))) => {
            app.materials.pick = None;
            if let Some(mut m) = app.core.project.materials.clone()
                && let Some(l) = m.layers.get_mut(layer)
            {
                *slot.of(l) = Some(path);
                app.core.set_materials(Some(m));
            }
        }
        Ok(Err(e)) => {
            app.materials.pick = None;
            app.materials.message = e;
        }
        Err(std::sync::mpsc::TryRecvError::Disconnected) => app.materials.pick = None,
        Err(std::sync::mpsc::TryRecvError::Empty) => {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
    }
}

/// Show (or stop showing) layer `i`'s weight in the viewport's Mask view. Showing a layer
/// takes the Mask view over from a group's mask (whichever was chosen last wins).
fn set_shown(app: &mut TirApp, i: Option<usize>) {
    if !app.materials.show(i) {
        return;
    }
    let mask = tir_viewport::Overlay::Mask;
    if i.is_some() {
        app.viewport.settings.overlay = mask;
    } else if app.viewport.settings.overlay == mask {
        app.viewport.settings.overlay = tir_viewport::Overlay::None;
    }
    app.viewport.dirty = true;
}

fn colour32(c: [f32; 3]) -> egui::Color32 {
    let s = c.map(|v| (tir_cli::materials::linear_to_srgb(v) * 255.0).round() as u8);
    egui::Color32::from_rgb(s[0], s[1], s[2])
}

fn file_label(p: &Option<String>) -> String {
    match p {
        None => "none".into(),
        Some(p) => {
            if let Some((set, _, _)) = tir_core::material::STARTER_TEXTURES
                .iter()
                .find(|(_, _, sp)| sp == p)
            {
                format!("starter {}", set.to_lowercase())
            } else {
                Path::new(p)
                    .file_name()
                    .map_or(p.clone(), |f| f.to_string_lossy().into_owned())
            }
        }
    }
}

pub fn window(app: &mut TirApp, ctx: &Context) {
    poll(app, ctx);
    if !app.materials.open {
        if app.materials.show.is_some() {
            set_shown(app, None);
        }
        return;
    }
    let mut open = true;
    egui::Window::new("Material")
        .open(&mut open)
        .default_width(560.0)
        .vscroll(true)
        .show(ctx, |ui| body(app, ui));
    app.materials.open = open;
}

fn body(app: &mut TirApp, ui: &mut Ui) {
    let mode = app.core.mode;
    let standard = mode != Mode::Learning;
    let Some(mut m) = app.core.project.materials.clone() else {
        ui.label(
            "A landscape material gives the terrain real textures in Unreal: grass on the \
             flats, rock on steep ground and snow up high, each its own paint layer.",
        );
        ui.label("Without one, Unreal gets Tír's surface colours as plain colour layers.");
        if ui
            .button("Use a material (grass, rock, snow)")
            .on_hover_text("Start from the free starter textures; change anything afterwards")
            .clicked()
        {
            app.core.set_materials(Some(Materials::starter()));
        }
        return;
    };
    ui.label(
        "Each layer shows where its mask says, sharing the ground where masks overlap; the \
         first layer fills wherever no mask reaches. The preview shows each layer's average \
         colour.",
    );
    if !app.materials.message.is_empty() {
        ui.colored_label(
            egui::Color32::from_rgb(220, 160, 60),
            &app.materials.message,
        );
    }
    if app.materials.pick.is_some() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Waiting for a texture file…");
        });
    }
    let dir = app
        .core
        .project
        .dir
        .clone()
        .or_else(|| app.presets.staging_dir(app.core.load_count));
    let masks = if mode.advanced() {
        graph_masks(&app.core.project.graph, &app.core.registry)
    } else {
        vec![]
    };
    let n = m.layers.len();
    let mut remove = None;
    let mut swap = None;
    let mut pick = None;
    let mut show = app.materials.show;
    for i in 0..n {
        let swatch = app.materials.swatch(&dir, &m.layers[i]);
        let mask_text = mask_label(
            &app.core.project.graph,
            &app.core.registry,
            &m.layers[i].mask,
        );
        let l = &mut m.layers[i];
        ui.separator();
        ui.push_id(i, |ui| {
            ui.horizontal(|ui| {
                let (r, p) = ui.allocate_painter(egui::vec2(20.0, 20.0), egui::Sense::hover());
                p.rect_filled(r.rect, 3.0, colour32(swatch));
                if standard {
                    let mut name = l.name.clone();
                    if ui
                        .add(egui::TextEdit::singleline(&mut name).desired_width(140.0))
                        .on_hover_text("The paint layer's name in Unreal")
                        .changed()
                    {
                        l.name = plain_name(&name);
                    }
                } else {
                    ui.strong(&l.name);
                }
                let mut shown = show == Some(i);
                if ui
                    .checkbox(&mut shown, "Show on terrain")
                    .on_hover_text("Show where this layer is, white for fully this layer")
                    .changed()
                {
                    show = shown.then_some(i);
                }
                if standard {
                    if crate::panels::small_button(ui, i > 0, "↑", &format!("Move {} up", l.name))
                        .clicked()
                    {
                        swap = Some((i - 1, i));
                    }
                    if crate::panels::small_button(
                        ui,
                        i + 1 < n,
                        "↓",
                        &format!("Move {} down", l.name),
                    )
                    .clicked()
                    {
                        swap = Some((i, i + 1));
                    }
                    if crate::panels::small_button(ui, n > 1, "✕", &format!("Remove {}", l.name))
                        .on_hover_text("Remove this layer")
                        .clicked()
                    {
                        remove = Some(i);
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label("Where");
                if standard {
                    egui::ComboBox::from_id_salt("mask")
                        .selected_text(&mask_text)
                        .width(320.0)
                        .show_ui(ui, |ui| {
                            ui.label("Parts of the surface model:");
                            let mut names = match &l.mask {
                                LayerMask::Surface { surface } => surface.clone(),
                                LayerMask::Node { .. } => vec![],
                            };
                            let mut changed = false;
                            for s in SURFACE_LAYERS {
                                let mut on = names.iter().any(|x| x == s);
                                if ui.checkbox(&mut on, s).changed() {
                                    changed = true;
                                    if on {
                                        names.push(s.into());
                                    } else {
                                        names.retain(|x| x != s);
                                    }
                                }
                            }
                            if changed {
                                names.sort_by_key(|x| SURFACE_LAYERS.iter().position(|s| s == x));
                                l.mask = LayerMask::Surface { surface: names };
                            }
                            if !masks.is_empty() {
                                ui.separator();
                                ui.label("Or a mask from the graph:");
                                for (label, gm) in &masks {
                                    if ui.selectable_label(l.mask == *gm, label).clicked() {
                                        l.mask = gm.clone();
                                    }
                                }
                            }
                        });
                } else {
                    ui.label(&mask_text);
                }
            });
            for slot in Slot::ALL {
                ui.horizontal(|ui| {
                    ui.label(slot.label()).on_hover_text(slot.help());
                    ui.label(egui::RichText::new(file_label(slot.of(l))).weak());
                    let starter_ok = standard || i < 3;
                    ui.add_enabled_ui(starter_ok, |ui| {
                        ui.menu_button("Starter…", |ui| {
                            for set in STARTER_SETS {
                                if ui.button(set).clicked() {
                                    *slot.of(l) =
                                        starter_texture(set, slot.key()).map(String::from);
                                    ui.close();
                                }
                            }
                            if ui.button("None").clicked() {
                                *slot.of(l) = None;
                                ui.close();
                            }
                        })
                        .response
                        .on_hover_text("Pick one of the free starter textures");
                    });
                    if standard
                        && ui
                            .add_enabled(
                                app.materials.pick.is_none(),
                                egui::Button::new("Choose file…"),
                            )
                            .on_hover_text("Copy a picture into this project's materials folder")
                            .clicked()
                    {
                        pick = Some((i, slot));
                    }
                });
            }
            if standard {
                ui.horizontal(|ui| {
                    ui.label("Tiling").on_hover_text(
                        "How many metres one copy of the texture covers before it repeats",
                    );
                    ui.add(
                        egui::DragValue::new(&mut l.tiling_m)
                            .range(0.01..=10_000.0)
                            .speed(0.05)
                            .suffix(" m"),
                    );
                    ui.label("Tint")
                        .on_hover_text("Multiplies the texture's colour");
                    ui.color_edit_button_rgb(&mut l.tint);
                    ui.label("Roughness")
                        .on_hover_text("Scales the roughness texture: lower is shinier");
                    ui.add(egui::Slider::new(&mut l.roughness_scale, 0.0..=2.0));
                });
                ui.horizontal(|ui| {
                    ui.label("Blend").on_hover_text(
                        "Weight: a smooth cross-fade. Height: the bumps of the texture poke \
                         through its neighbours, like rocks through grass.",
                    );
                    ui.radio_value(&mut l.blend, Blend::Weight, "Weight");
                    ui.radio_value(&mut l.blend, Blend::Height, "Height");
                    if l.blend == Blend::Height {
                        ui.label("Sharpness")
                            .on_hover_text("0 is a soft edge, 1 a crisp one");
                        ui.add(egui::Slider::new(&mut l.sharpness, 0.0..=1.0));
                    }
                });
            }
        });
    }
    ui.separator();
    let mut stop = false;
    if standard {
        ui.horizontal(|ui| {
            if ui
                .add_enabled(n < MAX_LAYERS, egui::Button::new("Add layer"))
                .on_hover_text("Up to 8 layers")
                .clicked()
            {
                let name = new_layer_name(&m);
                m.layers.push(MaterialLayer::new(&name));
            }
            if ui
                .button("Reset to starter material")
                .on_hover_text("Grass, rock and snow with the starter textures")
                .clicked()
            {
                m = Materials::starter();
            }
            if ui
                .button("Stop using a material")
                .on_hover_text("Unreal gets Tír's surface colours instead (undo brings it back)")
                .clicked()
            {
                stop = true;
            }
        });
    }
    ui.small("Starter textures: Poly Haven (polyhaven.com), CC0.");
    if stop {
        set_shown(app, None);
        app.core.set_materials(None);
        return;
    }
    if let Some((a, b)) = swap {
        m.layers.swap(a, b);
        show = show.map(|s| {
            if s == a {
                b
            } else if s == b {
                a
            } else {
                s
            }
        });
    }
    if let Some(i) = remove {
        m.layers.remove(i);
        show = show
            .filter(|s| *s != i)
            .map(|s| if s > i { s - 1 } else { s });
    }
    show = show.filter(|s| *s < m.layers.len());
    if app.core.project.materials.is_some() {
        app.core.set_materials(m.sanitised());
    }
    set_shown(app, show);
    if let Some((i, slot)) = pick {
        start_pick(app, i, slot);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Core;
    use tir_project::Project;

    #[test]
    fn material_edits_are_undoable_and_recook() {
        let mut core = Core::new(
            Project::new("t"),
            tir_nodes::shared_registry(),
            Mode::Standard,
        );
        let rev = core.cook_rev;
        core.set_materials(Some(Materials::starter()));
        assert!(core.cook_rev > rev, "the preview changes");
        let structure = core.structure_rev;
        for t in [5.0, 6.0, 7.0] {
            let mut m = core.project.materials.clone().unwrap();
            m.layers[2].tiling_m = t;
            core.set_materials(Some(m));
        }
        assert_eq!(core.structure_rev, structure, "the canvas is left alone");
        assert_eq!(
            core.project.history.undo_label().as_deref(),
            Some("Edit material")
        );
        core.undo();
        assert_eq!(core.project.materials, Some(Materials::starter()));
        core.undo();
        assert_eq!(core.project.materials, None);
        assert!(core.is_dirty());
        core.redo();
        core.redo();
        assert_eq!(core.project.materials.unwrap().layers[2].tiling_m, 7.0);
    }

    #[test]
    fn the_cook_worker_paints_the_preview_with_the_material() {
        let reg = tir_nodes::shared_registry();
        let mut g = Graph::new();
        let n = g.add_node(
            "mountain",
            reg.schema("mountain").unwrap().default_params(),
            [0.0, 0.0],
        );
        let engine = std::sync::Arc::new(tir_core::Engine::new(reg));
        let worker = crate::cook::CookWorker::spawn(engine.clone());
        let target = tir_core::CookTarget::square(24, tir_core::Extent::square(2000.0));
        let materials = Materials::starter();
        worker.request(crate::cook::CookRequest {
            rev: 1,
            graph: g.clone(),
            node: n,
            target,
            project_dir: None,
            thumbs: vec![],
            thumb_res: 16,
            colour_node: None,
            water_node: None,
            coarse_res: None,
            mask_overlay: None,
            overlay_rev: 0,
            material: Some(crate::cook::MaterialRequest {
                materials: materials.clone(),
                show: Some((1, 3)),
            }),
        });
        let t0 = std::time::Instant::now();
        let resp = loop {
            if let Some(r) = worker.poll() {
                break r;
            }
            assert!(t0.elapsed().as_secs() < 60, "no cook");
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        let h = resp.result.unwrap()[0].field().unwrap().clone();
        let want = tir_cli::materials::preview(
            &g,
            &engine,
            &materials,
            None,
            &h,
            &target,
            &tir_core::CancelToken::new(),
            None,
        )
        .unwrap();
        match resp.colour {
            Some(tir_core::Value::Colour(c)) => assert_eq!(c.data, want.colour.data),
            _ => panic!("no material colour"),
        }
        assert_eq!(resp.material_mask.unwrap().data, want.weights[1].data);
        assert_eq!(resp.material_show, Some((1, 3)));
    }

    fn wait(worker: &crate::cook::CookWorker) -> crate::cook::CookResponse {
        let t0 = std::time::Instant::now();
        loop {
            if let Some(r) = worker.poll() {
                return r;
            }
            assert!(t0.elapsed().as_secs() < 60, "no cook");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[test]
    fn material_layer_and_group_mask_cooks_land_in_their_own_views() {
        use crate::masks_ui::{MaskOverlay, MaskView};
        let reg = tir_nodes::shared_registry();
        let mut g = Graph::new();
        let n = g.add_node(
            "mountain",
            reg.schema("mountain").unwrap().default_params(),
            [0.0, 0.0],
        );
        let sel = g.add_node(
            "height_select",
            reg.schema("height_select").unwrap().default_params(),
            [0.0, 0.0],
        );
        g.connect(
            tir_core::PinRef { node: n, pin: 0 },
            tir_core::PinRef { node: sel, pin: 0 },
        )
        .unwrap();
        let overlay = MaskOverlay {
            source: tir_core::PinRef { node: sel, pin: 0 },
            invert: true,
            strength: 1.0,
            soften_m: 0.0,
        };
        let engine = std::sync::Arc::new(tir_core::Engine::new(reg));
        let worker = crate::cook::CookWorker::spawn(engine);
        let target = tir_core::CookTarget::square(24, tir_core::Extent::square(2000.0));
        let request =
            |rev, overlay: Option<MaskOverlay>, overlay_rev, show| crate::cook::CookRequest {
                rev,
                graph: g.clone(),
                node: n,
                target,
                project_dir: None,
                thumbs: vec![],
                thumb_res: 16,
                colour_node: None,
                water_node: None,
                coarse_res: None,
                mask_overlay: overlay,
                overlay_rev,
                material: Some(crate::cook::MaterialRequest {
                    materials: Materials::starter(),
                    show,
                }),
            };
        // The material layer is shown (view revision 1) and a group's mask is wanted too
        // (overlay revision 1): one cook answers both, each into its own view.
        let (mut mv, mut ms) = (MaskView::default(), MaterialsState::default());
        mv.follow(Some(overlay.clone()));
        ms.show(Some(0));
        worker.request(request(
            1,
            Some(overlay.clone()),
            mv.rev,
            ms.shown_request(),
        ));
        let both = wait(&worker);
        mv.accept(
            both.overlay_rev,
            &both.overlay,
            both.mask.clone(),
            both.partial,
        );
        ms.accept(both.material_show, both.material_mask.clone(), both.partial);
        let group = mv.mask.clone().expect("the group's mask");
        let layer = ms.mask.clone().expect("the layer's weight");
        assert_ne!(group.data, layer.data);
        assert!(!mv.needs_cook() && !ms.needs_cook());
        // Showing another layer: an answer still in flight for the old layer is dropped,
        // and a group-only answer never touches the material view.
        ms.show(Some(2));
        assert!(ms.needs_cook() && ms.mask.is_none());
        ms.accept(both.material_show, both.material_mask.clone(), false);
        assert!(ms.mask.is_none(), "a weight for the old layer is dropped");
        worker.request(request(2, Some(overlay.clone()), mv.rev, None));
        let group_only = wait(&worker);
        ms.accept(
            group_only.material_show,
            group_only.material_mask.clone(),
            false,
        );
        mv.accept(
            group_only.overlay_rev,
            &group_only.overlay,
            group_only.mask,
            false,
        );
        assert!(ms.mask.is_none() && ms.needs_cook());
        assert_eq!(mv.mask.as_ref().unwrap().data, group.data);
        // And a material-only answer leaves the group's mask alone.
        worker.request(request(3, None, 0, ms.shown_request()));
        let layer_only = wait(&worker);
        mv.accept(
            layer_only.overlay_rev,
            &layer_only.overlay,
            layer_only.mask,
            false,
        );
        ms.accept(layer_only.material_show, layer_only.material_mask, false);
        assert_eq!(mv.mask.as_ref().unwrap().data, group.data);
        assert!(ms.mask.is_some() && !ms.needs_cook());
        assert_ne!(
            ms.mask.as_ref().unwrap().data,
            layer.data,
            "the snow layer, not grass"
        );
    }

    #[test]
    fn labels_names_and_copies() {
        let reg = tir_nodes::shared_registry();
        let mut g = Graph::new();
        let n = g.add_node(
            "height_select",
            reg.schema("height_select").unwrap().default_params(),
            [0.0, 0.0],
        );
        let masks = graph_masks(&g, &reg);
        assert_eq!(masks.len(), 1);
        assert_eq!(masks[0].0, format!("Mask: Height Select (node {})", n.0));
        assert_eq!(
            mask_label(&g, &reg, &Materials::starter().layers[1].mask),
            "Surface: Rock + Scree"
        );
        let mut m = Materials::starter();
        assert_eq!(new_layer_name(&m), "Layer 4");
        m.layers.push(MaterialLayer::new("Layer 4"));
        assert_eq!(new_layer_name(&m), "Layer 5");
        assert_eq!(file_label(&m.layers[0].albedo), "starter grass");

        let proj = tempfile::tempdir().unwrap();
        let src = tempfile::tempdir().unwrap();
        let a = src.path().join("My Mud (2).PNG");
        std::fs::write(&a, b"mud").unwrap();
        assert_eq!(
            copy_texture(proj.path(), &a).unwrap(),
            "materials/My-Mud--2-.png"
        );
        // The same file again is the same path; other content gets a new name.
        assert_eq!(
            copy_texture(proj.path(), &a).unwrap(),
            "materials/My-Mud--2-.png"
        );
        std::fs::write(&a, b"other mud").unwrap();
        assert_eq!(
            copy_texture(proj.path(), &a).unwrap(),
            "materials/My-Mud--2--2.png"
        );
        let bad = src.path().join("x.tif");
        std::fs::write(&bad, b"x").unwrap();
        assert!(copy_texture(proj.path(), &bad).is_err());
    }
}

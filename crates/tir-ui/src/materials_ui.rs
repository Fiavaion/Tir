//! The Material panel: the landscape material sent to Unreal, one row per layer (up to 8),
//! each with where it shows (its mask) and what it looks like (a texture set). Every change is
//! one undo step. Texture files are chosen and copied into the project's `materials/` folder on
//! a worker thread, and texture colours are read on one too, so the window never waits.

use crate::{Core, Mode, TirApp};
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

/// A finished texture pick: the layer it is for (by name, which is unique, so a reorder or
/// removal while the file dialog was open cannot put it on another layer), the slot and the
/// copied file's project path.
type PickResult = Result<(String, Slot, String), String>;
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
    /// The layer whose name is being typed and the text so far; it becomes the layer's name
    /// on Enter or when the field loses focus, so a half-typed name is never sent.
    naming: Option<(usize, String)>,
    /// The typed name had characters Unreal does not take.
    name_hint: bool,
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
            naming: None,
            name_hint: false,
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
                                let c = tir_cli::materials::texture_mean(key.0.as_deref(), &key.1)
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

/// A new layer's name: "Layer_N", free among `m`'s names.
pub fn new_layer_name(m: &Materials) -> String {
    (m.layers.len() + 1..)
        .map(|i| format!("Layer_{i}"))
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

/// Ask for a texture file for layer `layer` and copy it into the project, all on a worker
/// thread.
fn start_pick(app: &mut TirApp, layer: String, slot: Slot) {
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

/// Put a picked texture on the layer it was chosen for, wherever that layer is now. A pick
/// for a layer that was renamed or removed meanwhile is dropped with a message.
fn land_pick(core: &mut Core, st: &mut MaterialsState, layer: &str, slot: Slot, path: String) {
    let mut m = core.project.materials.clone();
    match m
        .as_mut()
        .and_then(|m| m.layers.iter_mut().find(|l| l.name == layer))
    {
        Some(l) => {
            *slot.of(l) = Some(path);
            core.set_materials(m);
        }
        None => {
            st.message = format!(
                "The layer {layer} was renamed or removed while the file was being chosen; \
                 choose the file again."
            );
        }
    }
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
            land_pick(&mut app.core, &mut app.materials, &layer, slot, path);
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

/// What a frame of the panel asks of the app beyond the material itself.
#[derive(Debug, Default, PartialEq)]
struct PanelOut {
    /// The layer to show on the terrain.
    show: Option<usize>,
    /// A texture file to ask for: the layer's name and the slot.
    pick: Option<(String, Slot)>,
}

/// The layer to show: what the panel asked for, as long as the panel was drawn this frame and
/// the material has that layer. Closing or collapsing the panel, or undoing the material away,
/// stops showing it.
fn shown_after(materials: &Option<Materials>, out: Option<&PanelOut>) -> Option<usize> {
    out?.show
        .filter(|i| materials.as_ref().is_some_and(|m| *i < m.layers.len()))
}

pub fn window(app: &mut TirApp, ctx: &Context) {
    poll(app, ctx);
    let mut out = None;
    if app.materials.open {
        let dir = app
            .core
            .project
            .dir
            .clone()
            .or_else(|| app.presets.staging_dir(app.core.load_count));
        let mut open = true;
        let drawn = egui::Window::new("Material")
            .open(&mut open)
            .default_width(560.0)
            .vscroll(true)
            .show(ctx, |ui| panel(&mut app.core, &mut app.materials, &dir, ui));
        app.materials.open = open;
        out = drawn.and_then(|r| r.inner).filter(|_| open);
    }
    let show = shown_after(&app.core.project.materials, out.as_ref());
    set_shown(app, show);
    if let Some((layer, slot)) = out.and_then(|o| o.pick) {
        start_pick(app, layer, slot);
    }
}

/// True when two colours differ by more than float noise (the colour button turns a colour
/// into hue, saturation and value and back, which can move it by a rounding error).
fn colour_moved(a: [f32; 3], b: [f32; 3]) -> bool {
    a.iter().zip(&b).any(|(x, y)| (x - y).abs() > 1e-4)
}

/// One frame of the Material panel. The material is only replaced when a widget reports a
/// change, so drawing it never adds an undo step. `dir` is where texture files are read from.
fn panel(core: &mut Core, st: &mut MaterialsState, dir: &Option<PathBuf>, ui: &mut Ui) -> PanelOut {
    let mode = core.mode;
    let standard = mode != Mode::Learning;
    let Some(mut m) = core.project.materials.clone() else {
        st.naming = None;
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
            core.set_materials(Some(Materials::starter()));
        }
        return PanelOut::default();
    };
    ui.label(
        "Each layer shows where its mask says, sharing the ground where masks overlap; the \
         first layer fills wherever no mask reaches. The preview shows each layer's average \
         colour.",
    );
    if !st.message.is_empty() {
        ui.colored_label(egui::Color32::from_rgb(220, 160, 60), &st.message);
    }
    if st.pick.is_some() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Waiting for a texture file…");
        });
    }
    let masks = if mode.advanced() {
        graph_masks(&core.project.graph, &core.registry)
    } else {
        vec![]
    };
    // A drag continues while the pointer stays down after the frame it was pressed.
    let dragging = ui.input(|i| i.pointer.primary_down() && !i.pointer.primary_pressed());
    // Some(continues_drag) once a widget reports a change this frame.
    let mut edit: Option<bool> = None;
    let n = m.layers.len();
    let mut remove = None;
    let mut swap = None;
    let mut pick = None;
    let mut show = st.show;
    for i in 0..n {
        let swatch = st.swatch(dir, &m.layers[i]);
        let mask_text = mask_label(&core.project.graph, &core.registry, &m.layers[i].mask);
        let l = &mut m.layers[i];
        ui.separator();
        ui.push_id(i, |ui| {
            ui.horizontal(|ui| {
                let (r, p) = ui.allocate_painter(egui::vec2(20.0, 20.0), egui::Sense::hover());
                p.rect_filled(r.rect, 3.0, colour32(swatch));
                if standard {
                    let id = ui.make_persistent_id("name");
                    let typing = ui.memory(|mem| mem.has_focus(id));
                    let mut text = match &st.naming {
                        Some((j, s)) if *j == i && typing => s.clone(),
                        _ => l.name.clone(),
                    };
                    let r = ui
                        .add(
                            egui::TextEdit::singleline(&mut text)
                                .id(id)
                                .desired_width(140.0),
                        )
                        .on_hover_text(
                            "The paint layer's name in Unreal: letters, digits and _ \
                             (press Enter to use it)",
                        );
                    if r.changed() {
                        let typed = tir_core::material::typed_name(&text);
                        st.name_hint = typed != text;
                        st.naming = Some((i, typed));
                    }
                    if r.lost_focus() {
                        if let Some((j, s)) = st.naming.take()
                            && j == i
                        {
                            let name = plain_name(&s);
                            if !name.is_empty() && name != l.name {
                                l.name = name;
                                edit = Some(false);
                            }
                        }
                        st.name_hint = false;
                    } else if !typing && st.naming.as_ref().is_some_and(|(j, _)| *j == i) {
                        st.naming = None;
                        st.name_hint = false;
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
                    if crate::panels::small_button(ui, i > 0, "⬆", &format!("Move {} up", l.name))
                        .clicked()
                    {
                        swap = Some((i - 1, i));
                    }
                    if crate::panels::small_button(
                        ui,
                        i + 1 < n,
                        "⬇",
                        &format!("Move {} down", l.name),
                    )
                    .clicked()
                    {
                        swap = Some((i, i + 1));
                    }
                    if crate::panels::small_button(ui, n > 1, "×", &format!("Remove {}", l.name))
                        .on_hover_text("Remove this layer")
                        .clicked()
                    {
                        remove = Some(i);
                    }
                }
            });
            if st.name_hint && st.naming.as_ref().is_some_and(|(j, _)| *j == i) {
                ui.small("Unreal takes letters, digits and _ only: spaces and - become _.");
            }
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
                                edit = Some(false);
                            }
                            if !masks.is_empty() {
                                ui.separator();
                                ui.label("Or a mask from the graph:");
                                for (label, gm) in &masks {
                                    if ui.selectable_label(l.mask == *gm, label).clicked()
                                        && l.mask != *gm
                                    {
                                        l.mask = gm.clone();
                                        edit = Some(false);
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
                                    edit = Some(false);
                                    ui.close();
                                }
                            }
                            if ui.button("None").clicked() {
                                *slot.of(l) = None;
                                edit = Some(false);
                                ui.close();
                            }
                        })
                        .response
                        .on_hover_text("Pick one of the free starter textures");
                    });
                    if standard
                        && ui
                            .add_enabled(st.pick.is_none(), egui::Button::new("Choose file…"))
                            .on_hover_text("Copy a picture into this project's materials folder")
                            .clicked()
                    {
                        pick = Some((l.name.clone(), slot));
                    }
                });
            }
            if standard {
                ui.horizontal(|ui| {
                    ui.label("Tiling").on_hover_text(
                        "How many metres one copy of the texture covers before it repeats",
                    );
                    if ui
                        .add(
                            egui::DragValue::new(&mut l.tiling_m)
                                .range(tir_core::material::MIN_TILING_M..=10_000.0)
                                .speed(0.05)
                                .suffix(" m"),
                        )
                        .changed()
                    {
                        edit = Some(dragging);
                    }
                    ui.label("Tint")
                        .on_hover_text("Multiplies the texture's colour");
                    let mut tint = l.tint;
                    if ui.color_edit_button_rgb(&mut tint).changed() && colour_moved(l.tint, tint) {
                        l.tint = tint;
                        edit = Some(dragging);
                    }
                    ui.label("Roughness")
                        .on_hover_text("Scales the roughness texture: lower is shinier");
                    if ui
                        .add(egui::Slider::new(&mut l.roughness_scale, 0.0..=2.0))
                        .changed()
                    {
                        edit = Some(dragging);
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Blend").on_hover_text(
                        "Weight: a smooth cross-fade. Height: the bumps of the texture poke \
                         through its neighbours, like rocks through grass.",
                    );
                    let weight = ui.radio_value(&mut l.blend, Blend::Weight, "Weight");
                    let height = ui.radio_value(&mut l.blend, Blend::Height, "Height");
                    if weight.changed() || height.changed() {
                        edit = Some(false);
                    }
                    if l.blend == Blend::Height {
                        ui.label("Sharpness")
                            .on_hover_text("0 is a soft edge, 1 a crisp one");
                        if ui
                            .add(egui::Slider::new(&mut l.sharpness, 0.0..=1.0))
                            .changed()
                        {
                            edit = Some(dragging);
                        }
                    }
                });
                let mut wrap = l.triplanar();
                if ui
                    .checkbox(&mut wrap, "Wrap round cliffs")
                    .on_hover_text(
                        "In Unreal, project the texture from the sides as well as from above, \
                         so steep walls show no stretched streaks. On by default for rock.",
                    )
                    .changed()
                {
                    l.triplanar = Some(wrap);
                    edit = Some(false);
                }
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
                edit = Some(false);
            }
            if ui
                .button("Reset to starter material")
                .on_hover_text("Grass, rock and snow with the starter textures")
                .clicked()
            {
                m = Materials::starter();
                edit = Some(false);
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
        st.naming = None;
        core.set_materials(None);
        return PanelOut::default();
    }
    if let Some((a, b)) = swap {
        m.layers.swap(a, b);
        edit = Some(false);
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
        edit = Some(false);
        show = show
            .filter(|s| *s != i)
            .map(|s| if s > i { s - 1 } else { s });
    }
    if let Some(continues_drag) = edit {
        core.edit_materials(m.sanitised(), continues_drag);
    }
    PanelOut { show, pick }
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
        // One drag: the first edit starts the step, the rest continue it.
        for t in [5.0, 6.0, 7.0] {
            let mut m = core.project.materials.clone().unwrap();
            m.layers[2].tiling_m = t;
            core.edit_materials(Some(m), t > 5.0);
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

    fn standard_core(materials: Option<Materials>) -> Core {
        let mut p = Project::new("t");
        p.materials = materials;
        let mut core = Core::new(
            Project::new("t"),
            tir_nodes::shared_registry(),
            Mode::Standard,
        );
        core.load_project(p);
        core
    }

    /// One frame of the panel, headless.
    fn frame(
        ctx: &egui::Context,
        core: &mut Core,
        st: &mut MaterialsState,
        events: Vec<egui::Event>,
    ) -> PanelOut {
        let mut out = PanelOut::default();
        let input = egui::RawInput {
            events,
            ..Default::default()
        };
        let mut full = ctx.run_ui(input, |ui| out = panel(core, st, &None, ui));
        full.textures_delta.clear();
        out
    }

    fn key(key: egui::Key) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    /// A tint the colour button cannot round-trip through hue, saturation and value exactly.
    fn drifting_tint() -> [f32; 3] {
        use egui::ecolor::{Hsva, Rgba};
        (1..10_000)
            .map(|k| {
                let x = k as f32 / 10_007.0;
                [x, (x * 7.0).fract(), (x * 13.0).fract()]
            })
            .find(|c| {
                let rgba = Rgba::from_rgb(c[0], c[1], c[2]);
                Rgba::from(Hsva::from(rgba)) != rgba
            })
            .expect("a colour that drifts")
    }

    #[test]
    fn drawing_the_panel_adds_no_undo_steps() {
        let mut m = Materials::starter();
        m.layers[0].tint = drifting_tint();
        m.layers[1].blend = Blend::Height;
        let mut core = standard_core(Some(m.clone()));
        let mut st = MaterialsState::default();
        let ctx = egui::Context::default();
        let steps = core.project.history.log.len();
        for _ in 0..10 {
            frame(&ctx, &mut core, &mut st, vec![]);
        }
        assert_eq!(core.project.history.log.len(), steps, "drawing made edits");
        assert!(!core.is_dirty());
        assert_eq!(core.project.materials.as_ref(), Some(&m));
        // A tint change is one step; drawing after its undo keeps the redo.
        let mut tinted = m.clone();
        tinted.layers[0].tint = [0.5, 0.25, 0.125];
        core.set_materials(Some(tinted.clone()));
        frame(&ctx, &mut core, &mut st, vec![]);
        core.undo();
        for _ in 0..10 {
            frame(&ctx, &mut core, &mut st, vec![]);
        }
        assert!(core.project.history.can_redo(), "drawing cleared the redo");
        assert_eq!(core.project.materials.as_ref(), Some(&m));
        core.redo();
        assert_eq!(core.project.materials.as_ref(), Some(&tinted));
        core.undo();
        assert!(
            !core.project.history.can_undo(),
            "nothing else was recorded"
        );
    }

    #[test]
    fn a_broken_material_file_is_reported_when_the_project_opens() {
        let mut p = Project::new("t");
        p.materials_error = Some("materials.toml: expected a number".into());
        let mut core = standard_core(None);
        core.load_project(p);
        let n = &core
            .notices
            .get(crate::core_state::LOAD_NOTICE)
            .unwrap()
            .text;
        assert!(
            n.contains("could not be read") && n.contains("expected a number"),
            "{n}"
        );
    }

    #[test]
    fn the_colour_button_ignores_float_noise() {
        let t = drifting_tint();
        let rgba = egui::Rgba::from_rgb(t[0], t[1], t[2]);
        let back = egui::Rgba::from(egui::ecolor::Hsva::from(rgba));
        assert!(!colour_moved(t, [back[0], back[1], back[2]]));
        assert!(colour_moved(t, [t[0] + 0.01, t[1], t[2]]));
    }

    #[test]
    fn the_shown_layer_clears_without_a_material_or_a_drawn_panel() {
        let mut core = standard_core(Some(Materials::starter()));
        let mut st = MaterialsState::default();
        let ctx = egui::Context::default();
        st.show(Some(1));
        let out = frame(&ctx, &mut core, &mut st, vec![]);
        assert_eq!(shown_after(&core.project.materials, Some(&out)), Some(1));
        // The panel closed or collapsed: nothing shown.
        assert_eq!(shown_after(&core.project.materials, None), None);
        // Undo takes the material away.
        core.set_materials(None);
        let out = frame(&ctx, &mut core, &mut st, vec![]);
        assert_eq!(shown_after(&core.project.materials, Some(&out)), None);
        // A layer that is no longer there.
        let one = Some(Materials {
            layers: vec![MaterialLayer::new("A")],
        });
        let stale = PanelOut {
            show: Some(2),
            pick: None,
        };
        assert_eq!(shown_after(&one, Some(&stale)), None);
    }

    #[test]
    fn a_picked_texture_lands_on_its_layer_wherever_it_moved() {
        let mut core = standard_core(Some(Materials::starter()));
        let mut st = MaterialsState::default();
        // The file dialog was open for Grass (layer 0) while the layers were reordered.
        let mut m = core.project.materials.clone().unwrap();
        m.layers.swap(0, 1);
        core.set_materials(Some(m));
        land_pick(
            &mut core,
            &mut st,
            "Grass",
            Slot::Albedo,
            "materials/moss.png".into(),
        );
        let m = core.project.materials.clone().unwrap();
        assert_eq!(m.layers[1].name, "Grass");
        assert_eq!(m.layers[1].albedo.as_deref(), Some("materials/moss.png"));
        assert_ne!(m.layers[0].albedo.as_deref(), Some("materials/moss.png"));
        // A layer removed meanwhile: nothing changes, and the student is told.
        let steps = core.project.history.log.len();
        land_pick(
            &mut core,
            &mut st,
            "Mud",
            Slot::Albedo,
            "materials/x.png".into(),
        );
        assert_eq!(core.project.history.log.len(), steps);
        assert!(st.message.contains("Mud"), "{}", st.message);
    }

    #[test]
    fn a_layer_name_is_used_only_when_typing_ends() {
        let mut core = standard_core(Some(Materials::starter()));
        let mut st = MaterialsState::default();
        let ctx = egui::Context::default();
        frame(&ctx, &mut core, &mut st, vec![]);
        // Tab focuses the first layer's name.
        frame(&ctx, &mut core, &mut st, vec![key(egui::Key::Tab)]);
        frame(&ctx, &mut core, &mut st, vec![]);
        let (steps, cook) = (core.project.history.log.len(), core.cook_rev);
        frame(
            &ctx,
            &mut core,
            &mut st,
            vec![egui::Event::Text("Mud bank!".into())],
        );
        frame(&ctx, &mut core, &mut st, vec![]);
        assert!(
            st.naming
                .as_ref()
                .is_some_and(|(i, s)| *i == 0 && s.ends_with("Mud_bank")),
            "{:?}",
            st.naming
        );
        assert!(st.name_hint, "the student is told why ! went");
        assert_eq!(
            (core.project.history.log.len(), core.cook_rev),
            (steps, cook),
            "a half-typed name is not sent"
        );
        frame(&ctx, &mut core, &mut st, vec![key(egui::Key::Enter)]);
        frame(&ctx, &mut core, &mut st, vec![]);
        let name = core.project.materials.as_ref().unwrap().layers[0]
            .name
            .clone();
        assert!(name.ends_with("Mud_bank"), "{name}");
        assert_eq!(core.project.history.log.len(), steps + 1);
        assert!(st.naming.is_none() && !st.name_hint);
    }

    /// Every name Tír makes passes `tir_import.py`'s check: run its `parse_material` (plain
    /// python3, no editor) on a material built by Add layer up to 8, a duplicate and a name with
    /// spaces typed in, and on the golden sample. Needs python3 (see `tir_ue::testing`).
    #[test]
    fn generated_layer_names_pass_unreals_check() {
        let mut m = Materials {
            layers: vec![MaterialLayer::new("Grass")],
        };
        while m.layers.len() < MAX_LAYERS {
            let name = new_layer_name(&m);
            m.layers.push(MaterialLayer::new(&name));
        }
        m.layers[1].name = plain_name("Grass");
        m.layers[2].name = plain_name("Wet mud-bank!");
        m.layers[3].name = plain_name("  ");
        m.layers[4].tiling_m = 0.0;
        let m = m.sanitised().unwrap();
        let names: Vec<&str> = m.layers.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names[1..4], ["Grass_2", "Wet_mud_bank", "Layer_4"]);
        let d = tempfile::tempdir().unwrap();
        tir_ue::write_python_fallback(d.path()).unwrap();
        let (spec, warnings) = tir_cli::materials::export(&m, None, d.path()).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        let spec_path = d.path().join("spec.json");
        std::fs::write(&spec_path, serde_json::to_string(&spec).unwrap()).unwrap();
        let sample = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../docs/spikes/ue-headless/material_sidecar_sample.json"
        );
        let script = r#"
import json, os, sys
d = sys.argv[1]
sys.path.insert(0, d)
import tir_import as t
mine = json.load(open(sys.argv[2]))
got = t.parse_material(mine, d)
assert [l["name"] for l in got["layers"]] == [l["name"] for l in mine["layers"]]
side = json.load(open(sys.argv[3]))
gold = side["ue"]["material"]
for l in gold["layers"]:
    for role in ("albedo", "normal", "roughness"):
        if l.get(role):
            open(os.path.join(d, l[role]), "wb").write(b"x")
t.parse_material(gold, d)
assert all(t.layer_name_ok(l["name"]) for l in side["ue"]["layers"])
print("ok")
"#;
        let args = [
            d.path().as_os_str(),
            spec_path.as_os_str(),
            std::ffi::OsStr::new(sample),
        ];
        if let Some(out) = tir_ue::testing::run_python(script, &args) {
            assert_eq!(out.trim(), "ok");
        }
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
                textured: true,
            }),
            live: false,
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
            true,
        )
        .unwrap();
        // The textured look and its weights come back for the viewport, starter textures and
        // all, with the weights the mean colours were blended by.
        let (look, packed) = resp.material_look.expect("no material look");
        assert_eq!(look.layers.len(), 3);
        assert!(
            look.layers
                .iter()
                .all(|l| l.albedo.is_some() && l.normal.is_some())
        );
        assert_eq!(look.layers[1].tiling_m, materials.layers[1].tiling_m);
        assert_eq!(*packed, *want.packed);
        assert!(std::sync::Arc::ptr_eq(
            look.layers[0].albedo.as_ref().unwrap(),
            want.look.layers[0].albedo.as_ref().unwrap()
        ));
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
                    textured: true,
                }),
                live: false,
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
        assert_eq!(new_layer_name(&m), "Layer_4");
        m.layers.push(MaterialLayer::new("Layer_4"));
        assert_eq!(new_layer_name(&m), "Layer_5");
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

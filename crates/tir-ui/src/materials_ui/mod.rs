//! The Material panel: the landscape material sent to Unreal, one row per layer (up to 8),
//! each with where it shows (its mask) and what it looks like (a texture set). Every change is
//! one undo step. Texture files are chosen and copied into the project's `materials/` folder on
//! a worker thread, and texture colours are read on one too, so the window never waits.

mod panel;
#[cfg(test)]
mod tests;

use crate::jobs::{Job, Poll};
use crate::{Core, TirApp};
use egui::Context;
use panel::panel;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use tir_core::{DataKind, Graph, LayerMask, MaterialLayer, Materials, Registry};

/// One of a layer's three texture slots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Albedo,
    Normal,
    Roughness,
    Height,
}

impl Slot {
    const ALL: [Slot; 4] = [Slot::Albedo, Slot::Normal, Slot::Roughness, Slot::Height];

    fn key(self) -> &'static str {
        match self {
            Slot::Albedo => "albedo",
            Slot::Normal => "normal",
            Slot::Roughness => "roughness",
            Slot::Height => "height",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Slot::Albedo => "Colour",
            Slot::Normal => "Bumps (normal map)",
            Slot::Roughness => "Roughness",
            Slot::Height => "Height",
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
            Slot::Height => {
                "A grey picture of the ground's bumps, white high and black low. Where layers meet with the Height blend, the high bits of one poke through the others."
            }
        }
    }

    pub fn of(self, l: &mut MaterialLayer) -> &mut Option<String> {
        match self {
            Slot::Albedo => &mut l.albedo,
            Slot::Normal => &mut l.normal,
            Slot::Roughness => &mut l.roughness,
            Slot::Height => &mut l.height,
        }
    }
}

/// The material the panel edits: the project's own, else Tír's starter layers (what a push
/// sends when there is no `materials.toml`). `None` when the file could not be read, so the
/// panel offers to replace it instead.
pub fn editable(core: &Core) -> Option<Materials> {
    match (&core.project.materials, &core.project.materials_error) {
        (Some(m), _) => Some(m.clone()),
        (None, None) => Some(Materials::starter()),
        (None, Some(_)) => None,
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
    pick: Option<Job<Option<PickResult>>>,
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
    let mut i = m.layers.len() + 1;
    loop {
        let name = format!("Layer_{i}");
        if !m.layers.iter().any(|l| l.name.eq_ignore_ascii_case(&name)) {
            return name;
        }
        i += 1;
    }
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
    let mut n = 1u32;
    loop {
        let name = if n == 1 {
            format!("{stem}.{ext}")
        } else {
            format!("{stem}-{n}.{ext}")
        };
        let to = folder.join(&name);
        match std::fs::read(&to) {
            Ok(existing) if existing == bytes => return Ok(format!("materials/{name}")),
            Ok(_) => n += 1,
            Err(_) => {
                std::fs::write(&to, &bytes).map_err(|e| format!("Could not copy the file: {e}"))?;
                return Ok(format!("materials/{name}"));
            }
        }
    }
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
    #[cfg(feature = "film")]
    let film = crate::film::dialog(
        crate::film::Kind::OpenFile,
        "Choose a texture",
        vec![(
            "Pictures".into(),
            TEXTURE_TYPES.iter().map(|t| t.to_string()).collect(),
        )],
    );
    app.materials.pick = Some(Job::spawn("tir-texture-pick", move |_| {
        #[cfg(feature = "film")]
        if let Some(a) = film {
            let picked = a.one()?;
            return Some(copy_texture(&dir, &picked).map(|p| (layer, slot, p)));
        }
        let picked = pollster::block_on(
            rfd::AsyncFileDialog::new()
                .set_title("Choose a texture")
                .add_filter("Pictures", &TEXTURE_TYPES)
                .pick_file(),
        )?;
        Some(copy_texture(&dir, picked.path()).map(|p| (layer, slot, p)))
    }));
    app.materials.message.clear();
}

/// Put a picked texture on the layer it was chosen for, wherever that layer is now. A pick
/// for a layer that was renamed or removed meanwhile is dropped with a message.
fn land_pick(core: &mut Core, st: &mut MaterialsState, layer: &str, slot: Slot, path: String) {
    let mut m = editable(core);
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
    let Some(job) = &app.materials.pick else {
        return;
    };
    match job.poll() {
        Poll::Done(Some(Ok((layer, slot, path)))) => {
            app.materials.pick = None;
            land_pick(&mut app.core, &mut app.materials, &layer, slot, path);
        }
        Poll::Done(Some(Err(e))) => {
            app.materials.pick = None;
            app.materials.message = e;
        }
        // The dialog was closed without a file.
        Poll::Done(None) => app.materials.pick = None,
        Poll::Stopped(why) => {
            app.materials.pick = None;
            app.materials.message = format!("Choosing the texture failed: {why}");
        }
        Poll::Pending => ctx.request_repaint_after(std::time::Duration::from_millis(200)),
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

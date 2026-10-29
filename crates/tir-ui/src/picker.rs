//! The scene picker: a grid of every shipped Recipe and Scene with a thumbnail, shown at
//! start-up (unless turned off) and from File ▸ Browse scenes….
//!
//! Thumbnails are pre-rendered JPEGs in `scenes/thumbs/`, made by `scripts/scene-thumbs.sh`
//! and compiled in, so the picker works the same from `cargo run` and the packaged app.
//! They are decoded on a background thread the first time the picker opens.

use crate::TirApp;
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, channel};

macro_rules! thumbs {
    ($($key:literal),* $(,)?) => {
        /// (thumbnail key, JPEG bytes). Scenes use their slug; Recipes use `recipe-<slug>`.
        const THUMBS: &[(&str, &[u8])] = &[$(
            ($key, include_bytes!(concat!("../../../scenes/thumbs/", $key, ".jpg"))),
        )*];
    };
}

thumbs! {
    "alpine-massif", "glacial-trough", "dolomite-towers", "icecap-nunataks", "mountain-lakes",
    "scottish-glen", "appalachian-folds", "caldera", "shield-volcano-coast", "crater-field",
    "meteor-crater", "erg-sand-sea", "seif-corridors", "star-dune-field", "monument-buttes",
    "wadi-canyon", "hoodoo-badlands", "salt-flat-ranges", "chalk-sea-cliffs", "river-delta",
    "estuary-marsh", "atoll-lagoon", "coastal-dunes", "river-gorge", "rolling-farmland",
    "karst-towers", "table-mountain", "terraced-hills", "rainforest-hills", "tundra-lakes",
    "recipe-rolling-hills", "recipe-desert-mesas", "recipe-volcanic-island",
    "recipe-alpine-range", "recipe-river-valley", "recipe-archipelago", "recipe-sand-sea",
    "recipe-highland-moor", "recipe-canyonlands", "recipe-badlands", "recipe-fjord-coast",
}

fn recipe_key(slug: &str) -> String {
    format!("recipe-{slug}")
}

const CARD_W: f32 = 208.0;
const IMAGE_H: f32 = 130.0;
const CARD_H: f32 = IMAGE_H + 64.0;

/// What a card opens.
#[derive(Clone, Copy)]
enum Choice {
    Recipe(&'static str),
    Scene(&'static str),
    Recent(usize),
    Empty,
}

pub struct PickerState {
    pub open: bool,
    pub show_at_startup: bool,
    textures: HashMap<String, egui::TextureHandle>,
    decoding: Option<Receiver<(String, egui::ColorImage)>>,
    started: bool,
}

impl PickerState {
    pub fn new() -> Self {
        let show_at_startup = load_show_at_startup();
        // Unattended runs (TIR_START / TIR_RECIPE) go straight to what they asked for.
        let scripted =
            std::env::var_os("TIR_START").is_some() || std::env::var_os("TIR_RECIPE").is_some();
        PickerState {
            open: show_at_startup && !scripted,
            show_at_startup,
            textures: HashMap::new(),
            decoding: None,
            started: false,
        }
    }

    /// Start decoding every thumbnail on a worker thread (once).
    fn start_decoding(&mut self, ctx: &egui::Context) {
        if self.started {
            return;
        }
        self.started = true;
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            for (key, bytes) in THUMBS {
                if let Some(img) = decode(bytes)
                    && tx.send((key.to_string(), img)).is_err()
                {
                    return;
                }
            }
            ctx.request_repaint();
        });
        self.decoding = Some(rx);
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.decoding else { return };
        loop {
            match rx.try_recv() {
                Ok((key, img)) => {
                    let tex =
                        ctx.load_texture(format!("scene-thumb-{key}"), img, Default::default());
                    self.textures.insert(key, tex);
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(30));
                    break;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.decoding = None;
                    break;
                }
            }
        }
    }
}

fn decode(bytes: &[u8]) -> Option<egui::ColorImage> {
    let img = image::load_from_memory_with_format(bytes, image::ImageFormat::Jpeg)
        .ok()?
        .to_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    Some(egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw()))
}

fn load_show_at_startup() -> bool {
    std::fs::read_to_string(crate::settings_path())
        .ok()
        .and_then(|s| {
            s.lines().find_map(|l| {
                l.trim()
                    .strip_prefix("show_scene_picker =")
                    .map(|v| v.trim() != "false")
            })
        })
        .unwrap_or(true)
}

/// Draw the picker when it is open.
pub fn show(app: &mut TirApp, ctx: &egui::Context) {
    if !app.picker.open {
        return;
    }
    app.picker.start_decoding(ctx);
    app.picker.poll(ctx);

    let screen = ctx.content_rect();
    let width = (screen.width() - 64.0).clamp(240.0, 1000.0);
    let list_h = (screen.height() - 220.0).max(160.0);
    let current = app.core.project.meta.name.clone();
    let mut choice = None;
    let mut close = false;

    let modal = egui::Modal::new(egui::Id::new("scene-picker")).show(ctx, |ui| {
        ui.set_width(width);
        ui.horizontal(|ui| {
            ui.heading("Choose a landscape to start from");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Close").on_hover_text("Close (Esc)").clicked() {
                    close = true;
                }
            });
        });
        ui.label(
            "Recipes are built step by step and come with lessons. Scenes are finished \
             landscapes to explore and change.",
        );
        ui.add_space(4.0);
        egui::ScrollArea::vertical()
            .max_height(list_h)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                if !app.recent.is_empty() {
                    section(ui, "Recent");
                    ui.horizontal_wrapped(|ui| {
                        for (i, d) in app.recent.iter().enumerate() {
                            let tex = crate::recent::thumb_key(d)
                                .and_then(|k| app.picker.textures.get(&k));
                            let name = crate::recent::display_name(d);
                            let folder = crate::recent::display_folder(d);
                            if card(ui, tex, &name, &folder).clicked() {
                                choice = Some(Choice::Recent(i));
                            }
                        }
                    });
                }
                section(ui, "Recipes");
                ui.horizontal_wrapped(|ui| {
                    for r in tir_learn::all_recipes() {
                        let tex = app.picker.textures.get(&recipe_key(r.slug));
                        if card(ui, tex, r.name, r.description).clicked() {
                            choice = Some(Choice::Recipe(r.slug));
                        }
                    }
                });
                let scenes = tir_learn::all_scenes();
                let mut groups: Vec<&str> = scenes.iter().map(|s| s.group).collect();
                groups.dedup();
                for g in groups {
                    section(ui, &format!("Scenes: {g}"));
                    ui.horizontal_wrapped(|ui| {
                        for s in scenes.iter().filter(|s| s.group == g) {
                            let tex = app.picker.textures.get(s.slug);
                            if card(ui, tex, s.name, s.description).clicked() {
                                choice = Some(Choice::Scene(s.slug));
                            }
                        }
                    });
                }
            });
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            if ui
                .button(format!("Continue with {current}"))
                .on_hover_text("Keep the landscape that is open now")
                .clicked()
            {
                close = true;
            }
            if ui
                .button("Start empty")
                .on_hover_text("A new project with no nodes")
                .clicked()
            {
                choice = Some(Choice::Empty);
            }
            let mut show = app.picker.show_at_startup;
            if ui.checkbox(&mut show, "Show at startup").changed() {
                app.picker.show_at_startup = show;
                crate::save_setting("show_scene_picker", if show { "true" } else { "false" });
            }
        });
    });

    if modal.should_close() {
        close = true;
    }
    if let Some(c) = choice {
        match c {
            Choice::Recipe(slug) => app.open_recipe_ui(slug),
            Choice::Scene(slug) => app.open_scene_ui(slug),
            Choice::Recent(i) => {
                if let Some(d) = app.recent.get(i).cloned() {
                    app.open_path(&d);
                }
            }
            Choice::Empty => app.new_project(),
        }
        close = true;
    }
    if close {
        app.picker.open = false;
    }
}

fn section(ui: &mut egui::Ui, title: &str) {
    ui.add_space(6.0);
    ui.label(egui::RichText::new(title).strong().size(15.0));
    ui.add_space(2.0);
}

/// One clickable card: thumbnail, name and a two-line description (full text on hover).
fn card(
    ui: &mut egui::Ui,
    tex: Option<&egui::TextureHandle>,
    name: &str,
    description: &str,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(CARD_W, CARD_H), egui::Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name));
    if ui.is_rect_visible(rect) {
        let visuals = ui.style().interact(&resp);
        let painter = ui.painter();
        let fill = if resp.hovered() || resp.has_focus() {
            ui.visuals().widgets.hovered.weak_bg_fill
        } else {
            ui.visuals().faint_bg_color
        };
        painter.rect_filled(rect, 6.0, fill);
        if resp.hovered() || resp.has_focus() {
            painter.rect_stroke(
                rect,
                6.0,
                ui.visuals().selection.stroke,
                egui::StrokeKind::Inside,
            );
        }
        let img_rect = egui::Rect::from_min_size(rect.min, egui::vec2(CARD_W, IMAGE_H));
        match tex {
            Some(t) => {
                egui::Image::new(t)
                    .corner_radius(egui::CornerRadius {
                        nw: 6,
                        ne: 6,
                        sw: 0,
                        se: 0,
                    })
                    .paint_at(ui, img_rect);
            }
            None => {
                painter.rect_filled(img_rect, 6.0, ui.visuals().extreme_bg_color);
            }
        }
        let text_w = CARD_W - 16.0;
        let name_pos = egui::pos2(rect.left() + 8.0, img_rect.bottom() + 6.0);
        let name_galley = painter.layout(
            name.to_string(),
            egui::FontId::proportional(14.0),
            visuals.text_color(),
            text_w,
        );
        let desc_pos = name_pos + egui::vec2(0.0, name_galley.size().y + 2.0);
        painter.galley(name_pos, name_galley, visuals.text_color());
        let mut job = egui::text::LayoutJob::simple(
            description.to_string(),
            egui::FontId::proportional(11.5),
            ui.visuals().weak_text_color(),
            text_w,
        );
        job.wrap.max_rows = 2;
        job.wrap.break_anywhere = false;
        let desc = ui.fonts_mut(|f| f.layout_job(job));
        painter.galley(desc_pos, desc, ui.visuals().weak_text_color());
    }
    resp.on_hover_text(description)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_scene_and_recipe_has_a_thumbnail() {
        let keys: Vec<&str> = THUMBS.iter().map(|(k, _)| *k).collect();
        for s in tir_learn::all_scenes() {
            assert!(keys.contains(&s.slug), "no thumbnail for scene {}", s.slug);
        }
        for r in tir_learn::all_recipes() {
            let k = recipe_key(r.slug);
            assert!(
                keys.contains(&k.as_str()),
                "no thumbnail for recipe {}",
                r.slug
            );
        }
        let expected = tir_learn::all_scenes().len() + tir_learn::all_recipes().len();
        assert_eq!(keys.len(), expected, "thumbnail for something not shipped");
    }

    #[test]
    fn thumbnails_decode_at_picker_size() {
        for (key, bytes) in THUMBS {
            let img = decode(bytes).unwrap_or_else(|| panic!("{key} does not decode"));
            assert_eq!(img.size, [480, 300], "{key} is not 480x300");
        }
    }
}

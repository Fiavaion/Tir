//! The scene picker: a grid of every shipped Recipe, Scene and Advanced lesson with a
//! thumbnail, shown at start-up (unless turned off) and from File ▸ Browse scenes…. Every Recipe and Scene card makes
//! an untitled copy of your own (search and chips narrow the list).
//!
//! Thumbnails are pre-rendered JPEGs in `scenes/thumbs/`, made by `scripts/scene-thumbs.sh`
//! and compiled in, so the picker works the same from `cargo run` and the packaged app.
//! They are decoded on a background thread the first time the picker opens.

use crate::jobs::{Job, Poll};
use crate::platform::{BIN_NAME, FILE_MANAGER};
use crate::{Replace, TirApp};
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, channel};

macro_rules! thumbs {
    ($($key:literal),* $(,)?) => {
        /// (thumbnail key, JPEG bytes). Scenes use their slug; Recipes use `recipe-<slug>`;
        /// Advanced lessons use `lesson-<slug>`.
        const THUMBS: &[(&str, &[u8])] = &[$(
            ($key, include_bytes!(concat!("../../../scenes/thumbs/", $key, ".jpg"))),
        )*];
    };
}

thumbs! {
    "alpine-massif", "glacial-trough", "dolomite-towers", "icecap-nunataks", "mountain-lakes",
    "scottish-glen", "appalachian-folds", "guided-range", "caldera", "shield-volcano-coast",
    "crater-field", "meteor-crater", "erg-sand-sea", "seif-corridors", "star-dune-field", "monument-buttes",
    "wadi-canyon", "hoodoo-badlands", "salt-flat-ranges", "chalk-sea-cliffs", "river-delta",
    "estuary-marsh", "atoll-lagoon", "coastal-dunes", "river-gorge", "drawn-river", "rolling-farmland",
    "karst-towers", "table-mountain", "terraced-hills", "rainforest-hills", "tundra-lakes",
    "recipe-rolling-hills", "recipe-desert-mesas", "recipe-volcanic-island",
    "recipe-alpine-range", "recipe-river-valley", "recipe-archipelago", "recipe-sand-sea",
    "recipe-highland-moor", "recipe-canyonlands", "recipe-badlands", "recipe-fjord-coast",
    "lesson-mask-a-group", "lesson-draw-a-range",
}

fn recipe_key(slug: &str) -> String {
    format!("recipe-{slug}")
}

fn lesson_key(slug: &str) -> String {
    format!("lesson-{slug}")
}

const CARD_W: f32 = 208.0;
const IMAGE_H: f32 = 130.0;
/// Space between cards, and room kept in the picker for the scroll bar.
const CARD_GAP: f32 = 8.0;
const EXTRA_W: f32 = 24.0;
const CARD_H: f32 = IMAGE_H + 64.0;

/// What a card opens.
#[derive(Clone, Copy)]
enum Choice {
    Lesson(&'static str),
    StartRecipe(&'static str),
    StartScene(&'static str),
    Preset(usize),
    StartPreset(usize),
    DeletePreset(usize),
    Recent(usize),
    Empty,
}

/// What was pressed on a card with actions.
#[derive(Clone, Copy, PartialEq)]
enum CardAction {
    Open,
    Start,
    Delete,
}

type Decoded = Receiver<(String, egui::ColorImage)>;

/// What the search box and the chips leave showing.
#[derive(Clone, Copy)]
struct Filter<'a> {
    query: &'a str,
    tag: &'a str,
}

impl Filter<'_> {
    #[cfg(test)]
    const ALL: Filter<'static> = Filter { query: "", tag: "" };

    /// Whether a card in `section` with these words on it is shown: it is in the chosen chip's
    /// section, and every word typed is found in its words (in any order).
    fn shows(&self, section: &str, fields: &[&str]) -> bool {
        if !self.tag.is_empty() && self.tag != section {
            return false;
        }
        let hay = fields.join(" ").to_lowercase();
        self.query
            .to_lowercase()
            .split_whitespace()
            .all(|w| hay.contains(w))
    }
}

const PRESETS_CHIP: &str = "My Presets";
const RECIPES_CHIP: &str = "Recipes";
const LESSONS_CHIP: &str = "Advanced lessons";

/// The chips under the search box: every section of the picker that is on offer.
fn chips(has_presets: bool, lessons: bool) -> Vec<String> {
    let mut out = vec![];
    if has_presets {
        out.push(PRESETS_CHIP.to_string());
    }
    out.push(RECIPES_CHIP.to_string());
    let scenes = tir_learn::all_scenes();
    for s in &scenes {
        if !out.iter().any(|g| g == s.group) {
            out.push(s.group.to_string());
        }
    }
    if lessons {
        out.push(LESSONS_CHIP.to_string());
    }
    out
}

pub struct PickerState {
    pub open: bool,
    pub show_at_startup: bool,
    /// The search box, and the chip chosen under it (empty: all).
    query: String,
    tag: String,
    /// The search box takes the keyboard on the frame the picker opens.
    focus_search: bool,
    textures: HashMap<String, egui::TextureHandle>,
    decoding: Option<Decoded>,
    started: bool,
    /// My Presets folders, rescanned on a worker each time the picker opens.
    presets: Vec<std::path::PathBuf>,
    /// The scan of My Presets under way on a worker.
    preset_scan: Option<Job<Vec<std::path::PathBuf>>>,
    preset_decoding: Option<Decoded>,
    was_open: bool,
    confirm_delete: Option<std::path::PathBuf>,
    /// A preset being moved to the Trash off the UI thread: its folder and the result.
    trashing: Option<(std::path::PathBuf, Job<Result<(), String>>)>,
}

impl PickerState {
    /// What the search box holds.
    #[cfg(test)]
    pub(crate) fn query(&self) -> &str {
        &self.query
    }

    pub fn new() -> Self {
        let show_at_startup = load_show_at_startup();
        // Unattended runs (TIR_START / TIR_RECIPE) go straight to what they asked for.
        let scripted = crate::dev::overrides().scripted();
        PickerState {
            open: show_at_startup && !scripted,
            show_at_startup,
            query: String::new(),
            tag: String::new(),
            focus_search: false,
            textures: HashMap::new(),
            decoding: None,
            started: false,
            presets: vec![],
            preset_scan: None,
            preset_decoding: None,
            was_open: false,
            confirm_delete: None,
            trashing: None,
        }
    }

    /// List My Presets again on a worker; their pictures are decoded once the list is in.
    fn rescan_presets(&mut self, ctx: &egui::Context) {
        self.textures.retain(|k, _| !k.starts_with(PRESET_PREFIX));
        self.preset_decoding = None;
        let ctx = ctx.clone();
        self.preset_scan = Some(Job::spawn("tir-preset-scan", move |_| {
            let dirs = crate::presets::scan_presets(&crate::presets::presets_root());
            ctx.request_repaint();
            dirs
        }));
    }

    /// Decode the pictures of the My Presets in `dirs` on a worker thread.
    fn decode_presets(&mut self, dirs: Vec<std::path::PathBuf>, ctx: &egui::Context) {
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            for d in dirs {
                let img = std::fs::read(d.join(crate::presets::THUMB_FILE))
                    .ok()
                    .and_then(|b| decode(&b));
                if let Some(img) = img
                    && tx.send((preset_thumb_key(&d), img)).is_err()
                {
                    return;
                }
            }
            ctx.request_repaint();
        });
        self.preset_decoding = Some(rx);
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
        if let Some(job) = &self.preset_scan {
            match job.poll() {
                Poll::Done(list) => {
                    self.preset_scan = None;
                    self.presets = list.clone();
                    self.decode_presets(list, ctx);
                }
                Poll::Pending => ctx.request_repaint_after(std::time::Duration::from_millis(50)),
                Poll::Stopped(_) => self.preset_scan = None,
            }
        }
        if drain(&mut self.decoding, &mut self.textures, ctx) {
            self.decoding = None;
        }
        if drain(&mut self.preset_decoding, &mut self.textures, ctx) {
            self.preset_decoding = None;
        }
    }
}

const PRESET_PREFIX: &str = "preset:";

/// Picker texture key of a My Presets folder.
pub fn preset_thumb_key(dir: &std::path::Path) -> String {
    format!("{PRESET_PREFIX}{}", dir.display())
}

/// Turn decoded thumbnails into textures. True when the worker has finished.
fn drain(
    rx: &mut Option<Decoded>,
    textures: &mut HashMap<String, egui::TextureHandle>,
    ctx: &egui::Context,
) -> bool {
    let Some(rx) = rx else { return false };
    loop {
        match rx.try_recv() {
            Ok((key, img)) => {
                let tex = ctx.load_texture(format!("scene-thumb-{key}"), img, Default::default());
                textures.insert(key, tex);
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(30));
                return false;
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => return true,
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
    crate::read_settings(&crate::settings_path())
        .get(crate::settings::keys::SHOW_SCENE_PICKER)
        .and_then(|v| v.as_bool())
        .unwrap_or(true)
}

/// Draw the picker when it is open.
pub fn show(app: &mut TirApp, ctx: &egui::Context) {
    if !app.picker.open {
        app.picker.was_open = false;
        return;
    }
    if !app.picker.was_open {
        app.picker.was_open = true;
        app.picker.focus_search = true;
        app.picker.rescan_presets(ctx);
    }
    app.picker.start_decoding(ctx);
    app.picker.poll(ctx);

    let screen = ctx.content_rect();
    let width = modal_width(screen.width());
    let list_h = (screen.height() - 220.0).max(160.0);
    let current = app.core.project.meta.name.clone();
    let mode = app.core.mode;
    let lessons = lessons_offered(mode);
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
        ui.label(if lessons {
            "Recipes are built step by step and come with lessons. Scenes are finished \
             landscapes to explore and change. Advanced lessons, at the end, teach the \
             Advanced mode tools. \"Make my copy\" gives you an untitled copy to change and \
             save under your own name; the original stays as it is."
        } else {
            "Recipes are built step by step and come with lessons. Scenes are finished \
             landscapes to explore and change. \"Make my copy\" gives you an untitled copy \
             to change and save under your own name; the original stays as it is."
        });
        ui.add_space(4.0);
        let search = ui.add(
            egui::TextEdit::singleline(&mut app.picker.query)
                .hint_text("Search landscapes")
                .desired_width(280.0),
        );
        search.widget_info(|| {
            egui::WidgetInfo::text_edit(true, "", app.picker.query.as_str(), "Search landscapes")
        });
        if std::mem::take(&mut app.picker.focus_search) {
            search.request_focus();
        }
        ui.horizontal_wrapped(|ui| {
            let all = app.picker.tag.is_empty();
            if chip(ui, "All", all, "Show every landscape") && !all {
                app.picker.tag.clear();
            }
            for c in chips(!app.picker.presets.is_empty(), lessons) {
                let on = app.picker.tag == c;
                if chip(ui, &c, on, &format!("Show only {c}")) {
                    app.picker.tag = if on { String::new() } else { c };
                }
            }
        });
        ui.add_space(4.0);
        let filter = Filter {
            query: &app.picker.query,
            tag: &app.picker.tag,
        };
        let mut shown = 0usize;
        egui::ScrollArea::vertical()
            .max_height(list_h)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                let presets: Vec<_> = app
                    .picker
                    .presets
                    .iter()
                    .enumerate()
                    .filter(|(_, d)| {
                        filter.shows(PRESETS_CHIP, &[&crate::recent::display_name(d), "preset"])
                    })
                    .collect();
                if !presets.is_empty() {
                    shown += presets.len();
                    section(ui, PRESETS_CHIP);
                    card_row(ui, presets, |ui, (i, d)| {
                        let tex = app.picker.textures.get(&preset_thumb_key(d));
                        let name = crate::recent::display_name(d);
                        match action_card(ui, tex, &name, "Saved in My Presets", false, true) {
                            Some(CardAction::Open) => choice = Some(Choice::Preset(i)),
                            Some(CardAction::Start) => choice = Some(Choice::StartPreset(i)),
                            Some(CardAction::Delete) => choice = Some(Choice::DeletePreset(i)),
                            None => {}
                        }
                    });
                }
                let recent: Vec<_> = app
                    .recent
                    .iter()
                    .enumerate()
                    .filter(|(_, d)| {
                        filter.tag.is_empty()
                            && filter.shows("", &[&crate::recent::display_name(d), "recent"])
                    })
                    .collect();
                if !recent.is_empty() {
                    shown += recent.len();
                    section(ui, "Recent");
                    card_row(ui, recent, |ui, (i, d)| {
                        let tex =
                            crate::recent::thumb_key(d).and_then(|k| app.picker.textures.get(&k));
                        let name = crate::recent::display_name(d);
                        let folder = crate::recent::display_folder(d);
                        if card(ui, tex, &name, &folder, &format!("Open {name}")).clicked() {
                            choice = Some(Choice::Recent(i));
                        }
                    });
                }
                let recipes: Vec<_> = tir_learn::all_recipes()
                    .into_iter()
                    .filter(|r| filter.shows(RECIPES_CHIP, &[r.name, r.description, r.grade]))
                    .collect();
                if !recipes.is_empty() {
                    shown += recipes.len();
                    section(ui, RECIPES_CHIP);
                    card_row(ui, recipes, |ui, r| {
                        let tex = app.picker.textures.get(&recipe_key(r.slug));
                        if let Some(CardAction::Start | CardAction::Open) =
                            action_card(ui, tex, r.name, r.description, true, false)
                        {
                            choice = Some(Choice::StartRecipe(r.slug));
                        }
                    });
                }
                let scenes = tir_learn::all_scenes();
                let mut groups: Vec<&str> = scenes.iter().map(|s| s.group).collect();
                groups.dedup();
                for g in groups {
                    let in_group: Vec<_> = scenes
                        .iter()
                        .filter(|s| s.group == g)
                        .filter(|s| filter.shows(g, &[s.name, s.description, s.group]))
                        .collect();
                    if in_group.is_empty() {
                        continue;
                    }
                    shown += in_group.len();
                    section(ui, &format!("Scenes: {g}"));
                    card_row(ui, in_group, |ui, s| {
                        let tex = app.picker.textures.get(s.slug);
                        if let Some(CardAction::Start | CardAction::Open) =
                            action_card(ui, tex, s.name, s.description, true, false)
                        {
                            choice = Some(Choice::StartScene(s.slug));
                        }
                    });
                }
                let (drawn, picked) = lesson_section(ui, &app.picker.textures, mode, &filter);
                shown += drawn;
                if let Some(c) = picked {
                    choice = Some(c);
                }
                if shown == 0 {
                    ui.add_space(8.0);
                    ui.label("No landscape matches. Clear the search, or choose All.");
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
                crate::save_setting(
                    crate::settings::keys::SHOW_SCENE_PICKER,
                    if show { "true" } else { "false" },
                );
            }
        });
    });

    if modal.should_close() && app.picker.confirm_delete.is_none() {
        close = true;
    }
    confirm_delete(app, ctx);
    if let Some(c) = choice {
        let preset = match c {
            Choice::Preset(i) | Choice::StartPreset(i) | Choice::DeletePreset(i) => {
                app.picker.presets.get(i).cloned()
            }
            _ => None,
        };
        close = true;
        // Everything but Delete replaces the open project, asking first about unsaved changes.
        let replace = match c {
            Choice::DeletePreset(_) => {
                app.picker.confirm_delete = preset;
                close = false;
                None
            }
            c => replace_for(c, preset, &app.recent),
        };
        if let Some(r) = replace {
            app.replace_project(r);
        }
    }
    if close {
        app.picker.open = false;
    }
}

/// What a card replaces the open project with (`preset` is the My Presets folder a preset card
/// stands for). Deleting a preset replaces nothing.
fn replace_for(
    c: Choice,
    preset: Option<std::path::PathBuf>,
    recent: &[std::path::PathBuf],
) -> Option<Replace> {
    use crate::presets::Source;
    match c {
        Choice::Lesson(slug) => Some(Replace::Lesson(slug.into())),
        Choice::StartRecipe(slug) => Some(Replace::Start(Source::Recipe(slug.into()))),
        Choice::StartScene(slug) => Some(Replace::Start(Source::Scene(slug.into()))),
        Choice::Preset(_) => preset.map(Replace::Path),
        Choice::StartPreset(_) => preset.map(|d| Replace::Start(Source::Preset(d))),
        Choice::DeletePreset(_) => None,
        Choice::Recent(i) => recent.get(i).cloned().map(Replace::Path),
        Choice::Empty => Some(Replace::Empty),
    }
}

/// Whether the picker offers the Advanced lessons: in Learning and Advanced mode, the modes
/// whose lessons panel shows an Advanced lesson (`learn::lessons_shown`; Standard shows no
/// lessons).
fn lessons_offered(mode: crate::Mode) -> bool {
    mode != crate::Mode::Standard
}

/// The "Advanced lessons" section when it is offered: (cards drawn, the card clicked).
fn lesson_section(
    ui: &mut egui::Ui,
    textures: &HashMap<String, egui::TextureHandle>,
    mode: crate::Mode,
    filter: &Filter,
) -> (usize, Option<Choice>) {
    if !lessons_offered(mode) {
        return (0, None);
    }
    let lessons: Vec<_> = tir_learn::all_advanced_lessons()
        .into_iter()
        .filter(|l| filter.shows(LESSONS_CHIP, &[l.name, l.description, "lesson"]))
        .collect();
    if lessons.is_empty() {
        return (0, None);
    }
    section(ui, LESSONS_CHIP);
    let (mut drawn, mut choice) = (0, None);
    card_row(ui, lessons, |ui, l| {
        let tex = textures.get(&lesson_key(l.slug));
        let access = format!("Open Advanced lesson {}", l.name);
        drawn += 1;
        if card(ui, tex, l.name, l.description, &access).clicked() {
            choice = Some(Choice::Lesson(l.slug));
        }
    });
    (drawn, choice)
}

/// Collect the result of a move to the Trash started by `confirm_delete`.
fn finish_trashing(app: &mut TirApp, ctx: &egui::Context) {
    let Some((dir, job)) = app.picker.trashing.take() else {
        return;
    };
    let name = crate::recent::display_name(&dir);
    match job.poll() {
        Poll::Done(Ok(())) => {
            app.recent = crate::recent::forget(&dir);
            if app.core.project.dir.as_deref() == Some(dir.as_path()) {
                // The open project was that preset: the next Save asks where to put it.
                app.core.project.dir = None;
                app.core.mark_changed();
            }
            app.core.status = format!("Moved {name} to the {BIN_NAME}");
            app.picker.rescan_presets(ctx);
        }
        Poll::Done(Err(e)) => {
            app.core.status = e;
            app.picker.rescan_presets(ctx);
        }
        Poll::Pending => {
            app.picker.trashing = Some((dir, job));
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
        Poll::Stopped(why) => {
            app.core.status = format!("Could not move the preset to the {BIN_NAME}: {why}");
        }
    }
}

/// "Move this preset to the Trash?" on top of the picker. The folder is moved only after the
/// student confirms, and only when it is a preset folder directly inside
/// Documents/Tir/Presets. The move runs off the UI thread and never falls back to deleting.
fn confirm_delete(app: &mut TirApp, ctx: &egui::Context) {
    finish_trashing(app, ctx);
    let Some(dir) = app.picker.confirm_delete.clone() else {
        return;
    };
    let name = crate::recent::display_name(&dir);
    let mut delete = false;
    let mut keep = false;
    let modal = egui::Modal::new(egui::Id::new("delete-preset")).show(ctx, |ui| {
        ui.set_width(340.0);
        ui.heading(format!("Move \u{201c}{name}\u{201d} to the {BIN_NAME}?"));
        ui.label(format!(
            "You can put it back from the {BIN_NAME} in {FILE_MANAGER}."
        ));
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if ui.button("Keep it").clicked() {
                keep = true;
            }
            if ui.button(format!("Move to {BIN_NAME}")).clicked() {
                delete = true;
            }
        });
    });
    if modal.should_close() {
        keep = true;
    }
    if delete && app.picker.trashing.is_none() {
        let target = dir.clone();
        let job = Job::spawn("tir-trash-preset", move |_| {
            crate::presets::delete_preset(&crate::presets::presets_root(), &target)
                .map_err(|e| e.to_string())
        });
        app.picker.trashing = Some((dir, job));
        app.core.status = format!("Moving {name} to the {BIN_NAME}…");
        ctx.request_repaint();
    }
    if delete || keep {
        app.picker.confirm_delete = None;
    }
}

/// Width of the picker: as many whole cards per row as fit on screen with a margin, plus room
/// for the scroll bar and the window frame. Never wider than the screen.
fn modal_width(screen_w: f32) -> f32 {
    let avail = (screen_w - 64.0).max(CARD_W + EXTRA_W);
    let step = CARD_W + CARD_GAP;
    let cols = ((avail - EXTRA_W + CARD_GAP) / step).floor().max(1.0);
    cols * step - CARD_GAP + EXTRA_W
}

/// Lay cards out in rows of as many whole cards as fit in the available width, then wrap.
/// `horizontal_wrapped` cannot do this: it only wraps between plain widgets, and a card is a
/// nested layout, so every card stayed on one line and stretched the picker far off screen.
fn card_row<T>(
    ui: &mut egui::Ui,
    items: impl IntoIterator<Item = T>,
    mut add: impl FnMut(&mut egui::Ui, T),
) {
    let cols = (((ui.available_width() + CARD_GAP) / (CARD_W + CARD_GAP)).floor() as usize).max(1);
    let mut items = items.into_iter().peekable();
    while items.peek().is_some() {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = CARD_GAP;
            for item in items.by_ref().take(cols) {
                add(ui, item);
            }
        });
    }
}

/// One chip under the search box; true when it was pressed.
fn chip(ui: &mut egui::Ui, label: &str, on: bool, access: &str) -> bool {
    let r = ui.add(egui::Button::selectable(on, label));
    r.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, on, access)
    });
    r.clicked()
}

fn section(ui: &mut egui::Ui, title: &str) {
    ui.add_space(6.0);
    ui.label(egui::RichText::new(title).strong().size(15.0));
    ui.add_space(2.0);
}

/// A card with a row of small buttons under it: "Make my copy" and, for My Presets,
/// "Delete…". Clicking the card itself makes a copy when `copy_on_click`, else opens it (a
/// My Preset is the student's own).
fn action_card(
    ui: &mut egui::Ui,
    tex: Option<&egui::TextureHandle>,
    name: &str,
    description: &str,
    copy_on_click: bool,
    deletable: bool,
) -> Option<CardAction> {
    let mut out = None;
    ui.vertical(|ui| {
        ui.set_width(CARD_W);
        let access = if copy_on_click {
            format!("Make my copy of {name}")
        } else {
            format!("Open {name}")
        };
        if card(ui, tex, name, description, &access).clicked() {
            out = Some(if copy_on_click {
                CardAction::Start
            } else {
                CardAction::Open
            });
        }
        ui.horizontal(|ui| {
            if crate::panels::small_button(
                ui,
                true,
                "Make my copy",
                &format!("Make my copy of {name}"),
            )
            .on_hover_text(format!("{name}: {}", crate::presets::START_HELP))
            .clicked()
            {
                out = Some(CardAction::Start);
            }
            if deletable
                && crate::panels::small_button(
                    ui,
                    true,
                    "Delete…",
                    &format!("Delete preset {name}"),
                )
                .on_hover_text(format!("Remove {name} from My Presets"))
                .clicked()
            {
                out = Some(CardAction::Delete);
            }
        });
    });
    out
}

/// One clickable card: thumbnail, name and a two-line description (full text on hover).
/// `access` is what a screen reader says it does, such as "Open River Gorge".
fn card(
    ui: &mut egui::Ui,
    tex: Option<&egui::TextureHandle>,
    name: &str,
    description: &str,
    access: &str,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(CARD_W, CARD_H), egui::Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, access));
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

    /// Run the picker's layout (modal, scroll area, card rows) on a screen `screen_w` points
    /// wide and return the screen, the modal's rect and every card's rect.
    fn layout_at(screen_w: f32, copy_on_click: bool) -> (egui::Rect, egui::Rect, Vec<egui::Rect>) {
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(screen_w, 1210.0));
        let mut modal_rect = egui::Rect::NOTHING;
        let mut cards = vec![];
        for _ in 0..4 {
            cards.clear();
            let input = egui::RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                let ctx = ui.ctx().clone();
                let width = modal_width(ctx.content_rect().width());
                let m = egui::Modal::new(egui::Id::new("scene-picker")).show(&ctx, |ui| {
                    ui.set_width(width);
                    ui.horizontal(|ui| {
                        ui.heading("Choose a landscape to make a new copy of");
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let _ = ui.button("Close");
                        });
                    });
                    egui::ScrollArea::vertical()
                        .max_height(600.0)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            for n in [3usize, 9, 14] {
                                card_row(ui, 0..n, |ui, i| {
                                    let r = ui.scope(|ui| {
                                        action_card(ui, None, "Name", "Desc", copy_on_click, i == 0)
                                    });
                                    cards.push(r.response.rect);
                                });
                            }
                        });
                });
                modal_rect = m.response.rect;
            });
            out.textures_delta.clear();
        }
        (screen, modal_rect, cards)
    }

    #[test]
    fn the_picker_fits_the_screen_and_wraps_its_cards() {
        for copy_on_click in [false, true] {
            for w in [900.0, 1682.0, 2560.0] {
                let (screen, modal, cards) = layout_at(w, copy_on_click);
                let at = format!("width {w}, copy_on_click {copy_on_click}");
                assert!(
                    modal.left() >= 0.0 && modal.right() <= screen.right(),
                    "{at}: modal {modal:?}"
                );
                let mut xs: Vec<f32> = cards.iter().map(|c| c.left().round()).collect();
                xs.sort_by(f32::total_cmp);
                xs.dedup();
                for c in &cards {
                    assert!(
                        c.left() >= modal.left(),
                        "{at}: card {c:?} left of modal {modal:?}"
                    );
                    assert!(
                        c.right() <= modal.right(),
                        "{at}: card {c:?} past modal {modal:?}"
                    );
                }
                assert_eq!(
                    xs.len(),
                    ((modal.width() - EXTRA_W) / (CARD_W + CARD_GAP)).round() as usize,
                    "{at}: columns {xs:?}"
                );
            }
        }
    }

    #[test]
    fn every_scene_recipe_and_advanced_lesson_has_a_thumbnail() {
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
        for l in tir_learn::all_advanced_lessons() {
            let k = lesson_key(l.slug);
            assert!(
                keys.contains(&k.as_str()),
                "no thumbnail for lesson {}",
                l.slug
            );
        }
        let expected = tir_learn::all_scenes().len()
            + tir_learn::all_recipes().len()
            + tir_learn::all_advanced_lessons().len();
        assert_eq!(keys.len(), expected, "thumbnail for something not shipped");
    }

    /// Draw the lesson section in `mode` for a few frames, clicking the first card when
    /// `click`; returns the cards drawn and the card clicked.
    fn lessons_at(mode: crate::Mode, click: bool) -> (usize, Option<Choice>) {
        let ctx = egui::Context::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1400.0, 900.0));
        let textures = HashMap::new();
        // The first card sits under the section title at the top left.
        let at = egui::pos2(60.0, 80.0);
        let press = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        let frames = [
            vec![],
            vec![egui::Event::PointerMoved(at)],
            vec![press(true)],
            vec![press(false)],
        ];
        let (mut drawn, mut clicked) = (0, None);
        for events in frames {
            let input = egui::RawInput {
                screen_rect: Some(screen),
                events: if click { events } else { vec![] },
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                let (n, c) = lesson_section(ui, &textures, mode, &Filter::ALL);
                drawn = n;
                clicked = clicked.or(c);
            });
            out.textures_delta.clear();
        }
        (drawn, clicked)
    }

    #[test]
    fn advanced_lessons_are_offered_in_learning_and_advanced_mode_only() {
        use crate::Mode;
        let n = tir_learn::all_advanced_lessons().len();
        assert_eq!(n, 2);
        for (mode, shown) in [
            (Mode::Learning, true),
            (Mode::Standard, false),
            (Mode::Advanced, true),
        ] {
            assert_eq!(lessons_at(mode, false).0, if shown { n } else { 0 });
            // Offered exactly where the opened lesson shows its panel.
            for l in tir_learn::all_advanced_lessons() {
                let lesson = tir_learn::Lesson::from_toml(l.lesson_toml).unwrap();
                let lessons = [(l.lesson_file.to_string(), lesson)];
                assert_eq!(
                    crate::learn::lessons_shown(mode, &lessons),
                    shown,
                    "{mode:?}"
                );
            }
        }
    }

    #[test]
    fn a_lesson_card_opens_that_lesson() {
        let first = tir_learn::all_advanced_lessons()[0].slug;
        for mode in [crate::Mode::Learning, crate::Mode::Advanced] {
            let (_, clicked) = lessons_at(mode, true);
            assert!(
                matches!(clicked, Some(Choice::Lesson(s)) if s == first),
                "{mode:?}: the first card is {first}"
            );
        }
        assert!(lessons_at(crate::Mode::Standard, true).1.is_none());
        assert!(matches!(
            replace_for(Choice::Lesson(first), None, &[]),
            Some(Replace::Lesson(s)) if s == first
        ));
    }

    /// The app for the wiring tests below, in `mode`, with a clean untitled project open, and
    /// a guard that runs them one at a time: they write the same Recipes and Scenes into this
    /// test run's Tír folder, and the app reopens whatever the last one remembered.
    fn app_in(mode: crate::Mode) -> Option<(std::sync::MutexGuard<'static, ()>, TirApp)> {
        static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let guard = crate::test_support::one_at_a_time(&ONE_AT_A_TIME, "picker::tests::app_in");
        let Some(mut app) = crate::test_app() else {
            eprintln!("no wgpu adapter: skipping the app wiring test");
            return None;
        };
        app.core.load_project(tir_project::Project::new("Untitled"));
        app.core.set_mode(mode);
        assert!(!app.core.is_dirty(), "a clean project to replace");
        Some((guard, app))
    }

    /// Run the open picker for a frame with `events`; returns every named widget and its
    /// rectangle, as a screen reader gets them.
    fn picker_frame(
        app: &mut TirApp,
        ctx: &egui::Context,
        events: Vec<egui::Event>,
    ) -> Vec<(String, egui::Rect)> {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1400.0, 2400.0),
            )),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| show(app, &ui.ctx().clone()));
        out.textures_delta.clear();
        out.platform_output
            .accesskit_update
            .map(|u| {
                u.nodes
                    .iter()
                    .filter_map(|(_, n)| {
                        let b = n.bounds()?;
                        let r = egui::Rect::from_min_max(
                            egui::pos2(b.x0 as f32, b.y0 as f32),
                            egui::pos2(b.x1 as f32, b.y1 as f32),
                        );
                        Some((n.label()?.to_string(), r))
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn choosing_a_card_in_the_picker_makes_my_copy_of_it() {
        let Some((_one, mut app)) = app_in(crate::Mode::Learning) else {
            return;
        };
        app.picker.open = true;
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        // Let the modal settle (it grows over its first frames), then take the first Scene
        // card that shows above the buttons under the list (the rest are scrolled out of view).
        let footer = |w: &[(String, egui::Rect)]| {
            w.iter()
                .find(|(n, _)| n.starts_with("Continue with"))
                .map(|(_, r)| *r)
        };
        let mut widgets = picker_frame(&mut app, &ctx, vec![]);
        for _ in 0..60 {
            let next = picker_frame(&mut app, &ctx, vec![]);
            let settled = footer(&next).is_some() && footer(&next) == footer(&widgets);
            widgets = next;
            if settled {
                break;
            }
        }
        let list_bottom = footer(&widgets).expect("the picker's buttons").top() - 8.0;
        let (scene, card) = tir_learn::all_scenes()
            .into_iter()
            .find_map(|s| {
                let access = format!("Make my copy of {}", s.name);
                widgets
                    .iter()
                    .find(|(n, r)| *n == access && r.bottom() < list_bottom)
                    .map(|(_, r)| (s, *r))
            })
            .expect("a Scene card in view");
        assert!(app.core.project.meta.based_on.is_none());
        let at = card.center();
        let press = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        for events in [
            vec![egui::Event::PointerMoved(at)],
            vec![press(true)],
            vec![press(false)],
        ] {
            picker_frame(&mut app, &ctx, events);
        }
        // The project is read on a worker; take its answer.
        app.finish_io();
        assert!(!app.picker.open, "the picker closes");
        let based_on = app.core.project.meta.based_on.as_ref();
        assert_eq!(
            based_on.map(|b| (b.kind.as_str(), b.slug.as_str())),
            Some(("scene", scene.slug)),
            "an untitled copy of the card's Scene ({})",
            app.core.status
        );
        assert!(app.core.project.dir.is_none(), "untitled until it is saved");
    }

    #[test]
    fn the_search_words_and_chips_pick_the_cards_shown() {
        let all = Filter::ALL;
        let f = |query, tag| Filter { query, tag };
        let fields = ["Alpine Massif", "Jagged peaks over a glacier.", "Mountains"];
        assert!(all.shows("Mountains", &fields));
        assert!(
            f("glacier peaks", "").shows("Mountains", &fields),
            "any order"
        );
        assert!(f("ALPINE", "").shows("Mountains", &fields), "any case");
        assert!(
            !f("glacier desert", "").shows("Mountains", &fields),
            "every word"
        );
        assert!(f("", "Mountains").shows("Mountains", &fields));
        assert!(
            !f("", "Desert").shows("Mountains", &fields),
            "the chip's section only"
        );
        let c = chips(true, true);
        assert_eq!(c.first().map(String::as_str), Some(PRESETS_CHIP));
        assert_eq!(c.last().map(String::as_str), Some(LESSONS_CHIP));
        assert!(c.iter().any(|g| g == "Mountains"));
        assert!(
            !chips(false, false)
                .iter()
                .any(|g| g == PRESETS_CHIP || g == LESSONS_CHIP)
        );
    }

    #[test]
    fn typing_in_the_picker_search_narrows_the_cards_and_a_chip_limits_them_to_a_section() {
        let Some((_one, mut app)) = app_in(crate::Mode::Standard) else {
            return;
        };
        app.picker.open = true;
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let scene = &tir_learn::all_scenes()[0];
        let access = format!("Make my copy of {}", scene.name);
        let named = |w: &[(String, egui::Rect)], n: &str| w.iter().any(|(l, _)| l == n);
        let mut widgets = vec![];
        for _ in 0..8 {
            widgets = picker_frame(&mut app, &ctx, vec![]);
        }
        assert!(named(&widgets, &access), "all cards at first");
        // A search no card matches leaves none, and says so.
        app.picker.query = "zzzz-nothing".into();
        for _ in 0..3 {
            widgets = picker_frame(&mut app, &ctx, vec![]);
        }
        assert!(!named(&widgets, &access));
        // The scene's own name finds it again; so does the chip of its group.
        app.picker.query = scene.name.to_lowercase();
        for _ in 0..3 {
            widgets = picker_frame(&mut app, &ctx, vec![]);
        }
        assert!(named(&widgets, &access));
        let other = tir_learn::all_scenes()
            .into_iter()
            .find(|s| s.group != scene.group)
            .unwrap();
        app.picker.query.clear();
        app.picker.tag = other.group.to_string();
        for _ in 0..3 {
            widgets = picker_frame(&mut app, &ctx, vec![]);
        }
        assert!(!named(&widgets, &access), "another group's chip hides it");
        assert!(named(&widgets, &format!("Make my copy of {}", other.name)));
    }

    #[test]
    fn replacing_the_project_opens_shipped_recipes_and_scenes() {
        // (Lessons share this path; refresh_tests open them under their own lock, since they
        // clear the Lessons folder.)
        let Some((_one, mut app)) = app_in(crate::Mode::Learning) else {
            return;
        };
        let scene = &tir_learn::all_scenes()[1];
        app.replace_project(Replace::Scene(scene.slug.into()));
        app.finish_io();
        assert_eq!(
            app.core.project.meta.name, scene.name,
            "{}",
            app.core.status
        );
        let recipe = &tir_learn::all_recipes()[1];
        app.replace_project(Replace::Recipe(recipe.slug.into()));
        app.finish_io();
        assert_eq!(
            app.core.project.meta.name, recipe.name,
            "{}",
            app.core.status
        );
    }

    #[test]
    fn a_recipe_opens_on_the_guided_view_in_learning_mode_only() {
        use crate::Mode;
        let Some((_one, mut app)) = app_in(Mode::Learning) else {
            return;
        };
        let recipe = tir_learn::all_recipes()[1].slug;
        let scene = tir_learn::all_scenes()[0].slug;
        // Each case starts from the other view, so a change that is not made shows.
        for (mode, r, graph) in [
            (Mode::Learning, Replace::Recipe(recipe.into()), false),
            (Mode::Standard, Replace::Recipe(recipe.into()), true),
            (Mode::Advanced, Replace::Recipe(recipe.into()), true),
            (Mode::Learning, Replace::Scene(scene.into()), true),
        ] {
            app.core.set_mode(mode);
            app.show_graph = !graph;
            app.replace_project(r);
            app.finish_io();
            assert_eq!(app.show_graph, graph, "{mode:?}");
        }
    }

    #[test]
    fn thumbnails_decode_at_picker_size() {
        for (key, bytes) in THUMBS {
            let img = decode(bytes).unwrap_or_else(|| panic!("{key} does not decode"));
            assert_eq!(img.size, [480, 300], "{key} is not 480x300");
        }
    }
}

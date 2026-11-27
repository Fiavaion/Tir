//! The Assistant panel: ask in plain language, see the proposed edits, apply them as one
//! undoable step. The model runs on a background thread; the UI never waits on it. When
//! looking is on, the same thread renders the result and a vision model judges it; the panel
//! shows that picture and the verdict.

use crate::jobs::{Job, Poll};
use crate::{Mode, TirApp};
use egui::Ui;
use tir_ai::look::{Look, Outcome};
use tir_ai::secrets::SecretStore;
use tir_ai::{AiSettings, ChatMessage, Plan, ProviderKind, Reply};
use tir_core::Action;

pub struct AssistantState {
    pub open: bool,
    pub settings: AiSettings,
    pub input: String,
    pub history: Vec<ChatMessage>,
    pub pending: Option<(Reply, Plan)>,
    /// The picture the assistant judged for the pending plan, with its verdict.
    look: Option<(Look, egui::TextureHandle)>,
    notes: Vec<String>,
    pub busy: bool,
    pub error: String,
    pub models: Vec<String>,
    pub show_settings: bool,
    key_status: String,
    /// The Claude key as last loaded or saved: Esc in the key box puts this back.
    saved_key: String,
    /// The answer to "Test connection" being fetched off the UI thread.
    test_rx: Option<Job<String>>,
    test_result: String,
    rx: Option<Job<anyhow::Result<Outcome>>>,
    /// The model list being fetched from Ollama off the UI thread.
    models_rx: Option<Job<anyhow::Result<Vec<String>>>>,
}

impl AssistantState {
    pub fn new() -> Self {
        #[cfg(not(test))]
        let settings = AiSettings::load(&crate::settings_path());
        // Tests never read the owner's stored key.
        #[cfg(test)]
        let settings = AiSettings::load_with(&crate::settings_path(), &tests::NoKey);
        let saved_key = settings.claude_api_key.clone();
        AssistantState {
            open: crate::dev::overrides().assistant,
            settings,
            input: String::new(),
            history: vec![],
            pending: None,
            look: None,
            notes: vec![],
            busy: false,
            error: String::new(),
            models: vec![],
            show_settings: false,
            key_status: String::new(),
            saved_key,
            test_rx: None,
            test_result: String::new(),
            rx: None,
            models_rx: None,
        }
    }

    /// Write the `[assistant]` table through the app's one settings file writer; a failure
    /// shows in the panel.
    fn save_settings(&mut self) {
        let r = toml::Value::try_from(&self.settings)
            .map_err(|e| e.to_string())
            .and_then(|v| {
                crate::settings::set_value_at(
                    &crate::settings_path(),
                    crate::settings::keys::ASSISTANT,
                    v,
                )
            });
        if let Err(e) = r {
            self.error = format!("The assistant settings could not be saved: {e}");
        }
    }

    /// Ask Ollama for its models on a background thread; `poll` picks up the answer.
    fn refresh_models(&mut self) {
        if self.models_rx.is_some() {
            return;
        }
        let url = self.settings.ollama_url.clone();
        self.models_rx = Some(Job::spawn("tir-ollama-models", move |_| {
            tir_ai::ollama_models(&url)
        }));
    }

    /// Say hello to Spark's `chat` model on a background thread; `poll` picks up the line.
    fn test_spark(&mut self) {
        if self.test_rx.is_some() {
            return;
        }
        let client = self.settings.spark_client();
        self.test_rx = Some(Job::spawn("tir-spark-test", move |_| match client {
            Some(c) => tir_ai::spark::connection_line(&c.test_connection("chat")),
            None => format!(
                "Spark is not set up on this computer. {}",
                tir_ai::spark::env_hint()
            ),
        }));
        self.test_result = "Testing…".into();
    }

    fn take_models(&mut self) {
        let res = match self.models_rx.as_ref().map(Job::poll) {
            None | Some(Poll::Pending) => return,
            Some(Poll::Done(r)) => r,
            Some(Poll::Stopped(e)) => Err(anyhow::anyhow!("asking Ollama for its models: {e}")),
        };
        self.models_rx = None;
        match res {
            Ok(m) => {
                if self.settings.ollama_model.is_empty() || !m.contains(&self.settings.ollama_model)
                {
                    self.settings.ollama_model = m.first().cloned().unwrap_or_default();
                }
                self.models = m;
                self.error.clear();
            }
            Err(e) => self.error = format!("{e:#}"),
        }
    }
}

impl Default for AssistantState {
    fn default() -> Self {
        Self::new()
    }
}

fn decode_png(bytes: &[u8]) -> Option<egui::ColorImage> {
    let img = image::load_from_memory_with_format(bytes, image::ImageFormat::Png)
        .ok()?
        .to_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    Some(egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw()))
}

pub fn poll(app: &mut TirApp, ctx: &egui::Context) {
    app.assistant.take_models();
    match app.assistant.test_rx.as_ref().map(Job::poll) {
        None | Some(Poll::Pending) => {}
        Some(Poll::Done(line)) => {
            app.assistant.test_rx = None;
            app.assistant.test_result = line;
        }
        Some(Poll::Stopped(e)) => {
            app.assistant.test_rx = None;
            app.assistant.test_result = format!("The test did not finish: {e}.");
        }
    }
    if app.assistant.models_rx.is_some()
        || app.assistant.test_rx.is_some()
        || app.assistant.rx.is_some()
    {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
    let got = match app.assistant.rx.as_ref().map(Job::poll) {
        None | Some(Poll::Pending) => None,
        Some(Poll::Done(r)) => Some(r),
        Some(Poll::Stopped(e)) => Some(Err(anyhow::anyhow!("the assistant {e}"))),
    };
    if let Some(res) = got {
        app.assistant.rx = None;
        app.assistant.busy = false;
        match res {
            Ok(out) => {
                app.assistant
                    .history
                    .push(ChatMessage::assistant(serde_json_reply(&out.reply)));
                app.assistant.look = out.look.and_then(|l| {
                    let img = decode_png(&l.png)?;
                    let tex = ctx.load_texture("assistant-look", img, Default::default());
                    Some((l, tex))
                });
                // Only the notes a student can act on; the retrieval line is for the CLI log.
                app.assistant.notes = out
                    .notes
                    .into_iter()
                    .filter(|n| !n.starts_with("examples by"))
                    .collect();
                app.assistant.pending = Some((out.reply, out.plan));
            }
            Err(e) => app.assistant.error = format!("{e:#}"),
        }
        ctx.request_repaint();
    }
}

fn serde_json_reply(r: &Reply) -> String {
    // The model sees its own earlier JSON back, so the conversation stays in one format.
    serde_json::to_string(r).unwrap_or_default()
}

fn send(app: &mut TirApp, ctx: &egui::Context) {
    let q = app.assistant.input.trim().to_string();
    if q.is_empty() || app.assistant.busy {
        return;
    }
    app.assistant.input.clear();
    app.assistant.error.clear();
    app.assistant.pending = None;
    app.assistant.look = None;
    app.assistant.notes.clear();
    app.assistant.history.push(ChatMessage::user(q));
    // Keep the conversation short: the graph is re-sent in the system prompt each turn.
    let n = app.assistant.history.len();
    if n > 8 {
        app.assistant.history.drain(0..n - 8);
    }
    let settings = app.assistant.settings.clone();
    let registry = app.core.registry.clone();
    let graph = app.core.graph().clone();
    let meta = app.core.project.meta.clone();
    let dir = app.core.project.dir.clone();
    let teaching = app.core.mode == Mode::Learning;
    let range = app.height_range();
    let history = app.assistant.history.clone();
    let ctx2 = ctx.clone();
    // Looking needs a picture; with the graphics device stopped it answers without one.
    let engine = if settings.look {
        crate::picture_engine(app)
    } else {
        None
    };
    app.assistant.busy = true;
    app.assistant.rx = Some(Job::spawn("tir-assistant", move |_| {
        let job = tir_ai::Job {
            registry: &registry,
            graph: &graph,
            extent_m: meta.extent.size_m[0],
            height_range: range,
            teaching,
        };
        // The look renders on this worker, never the UI thread, on the app's own GPU device:
        // a second device made beside the window's is not safe on every driver (on NVIDIA
        // with Vulkan, devices made at the same time hung and crashed the process).
        let r = if let Some(engine) = &engine {
            let opts = tir_cli::snapshot::SnapshotOptions::assistant();
            let render = |g: &tir_core::Graph| {
                tir_cli::snapshot::render_png(engine, g, &meta, dir.as_deref(), &opts)
            };
            tir_ai::ask(&settings, &job, &history, Some(&render))
        } else {
            tir_ai::ask(&settings, &job, &history, None)
        };
        ctx2.request_repaint();
        r
    }));
}

/// "Stop waiting": the answer being worked on is dropped when it comes (the model cannot be
/// interrupted), and a new question can be asked at once.
fn stop_waiting(app: &mut TirApp) {
    if app.assistant.rx.take().is_some() {
        app.assistant.busy = false;
        app.assistant.error = "Stopped waiting for that answer.".into();
    }
}

pub fn panel(app: &mut TirApp, ui: &mut Ui) {
    if !app.assistant.open {
        return;
    }
    let ctx = ui.ctx().clone();
    let (min, max) = crate::panels::limits(ctx.content_rect().height(), 120.0, 0.3);
    egui::Panel::bottom("assistant")
        .resizable(true)
        .default_size(260.0)
        .min_size(min)
        .max_size(max)
        .show(ui, |ui| {
            header(app, ui);
            if app.assistant.show_settings {
                settings_ui(app, ui);
                ui.separator();
            }
            egui::ScrollArea::vertical()
                .max_height(ui.available_height() - 70.0)
                .stick_to_bottom(true)
                .show(ui, |ui| transcript(app, ui));
            input_row(app, ui, &ctx);
        });
}

/// The provider and model, Settings, "look at the result", Clear and close.
fn header(app: &mut TirApp, ui: &mut Ui) {
    ui.horizontal(|ui| {
        ui.heading("Assistant");
        let name = match app.assistant.settings.provider {
            ProviderKind::Local => format!(
                "local · {}",
                if app.assistant.settings.ollama_model.is_empty() {
                    "no model"
                } else {
                    &app.assistant.settings.ollama_model
                }
            ),
            ProviderKind::Claude => {
                format!("Claude API · {}", app.assistant.settings.claude_model)
            }
            ProviderKind::Spark => format!(
                "Spark · {}",
                app.assistant.settings.spark_model(tir_ai::SparkRole::Plan)
            ),
        };
        ui.label(egui::RichText::new(name).weak());
        if ui.small_button("Settings").clicked() {
            app.assistant.show_settings = !app.assistant.show_settings;
            if app.assistant.show_settings && app.assistant.models.is_empty() {
                app.assistant.refresh_models();
            }
        }
        if ui
            .checkbox(
                &mut app.assistant.settings.look,
                "Let the assistant look at the result",
            )
            .on_hover_text(
                "After planning, render the terrain and let a model that can see check it matches your request; one correction if not.",
            )
            .changed()
        {
            app.assistant.save_settings();
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.small_button("×").on_hover_text("Close").clicked() {
                app.assistant.open = false;
            }
            if ui.small_button("Clear").clicked() {
                app.assistant.history.clear();
                app.assistant.pending = None;
                app.assistant.look = None;
                app.assistant.notes.clear();
                app.assistant.error.clear();
            }
        });
    });
}

/// The conversation: the student's lines, the model's "say", the judged picture and the
/// proposed changes with Apply and Discard.
fn transcript(app: &mut TirApp, ui: &mut Ui) {
    for m in &app.assistant.history {
        if m.role == "user" {
            ui.label(egui::RichText::new(format!("You: {}", m.content)).strong());
        } else {
            let say = tir_ai::parse_reply(&m.content)
                .map(|r| r.say)
                .unwrap_or_else(|_| m.content.clone());
            ui.label(format!("Assistant: {say}"));
        }
    }
    if app.assistant.busy {
        let mut stop = false;
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(if app.assistant.settings.look {
                "thinking, then looking at the result…"
            } else {
                "thinking…"
            });
            stop = ui
                .small_button("Stop waiting")
                .on_hover_text("Drop this answer and ask something else")
                .clicked();
        });
        if stop {
            stop_waiting(app);
        }
    }
    if !app.assistant.error.is_empty() {
        ui.colored_label(egui::Color32::from_rgb(220, 90, 70), &app.assistant.error);
    }
    for n in &app.assistant.notes {
        ui.label(egui::RichText::new(n).weak());
    }
    if let Some((l, tex)) = &app.assistant.look {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.add(
                egui::Image::new(tex)
                    .fit_to_exact_size(egui::vec2(288.0, 180.0))
                    .alt_text("The picture the assistant judged"),
            );
            let colour = if l.verdict.matches {
                egui::Color32::from_rgb(110, 180, 110)
            } else {
                egui::Color32::from_rgb(200, 150, 60)
            };
            ui.vertical(|ui| {
                ui.colored_label(colour, tir_ai::look::verdict_line(l));
                ui.label(
                    egui::RichText::new(format!(
                        "Judged by {}. The picture shows the result with the proposed changes.",
                        l.model
                    ))
                    .weak(),
                );
            });
        });
    }
    let mut apply = false;
    let mut discard = false;
    if let Some((_, plan)) = &app.assistant.pending {
        if plan.actions.is_empty() {
            ui.label(egui::RichText::new("No changes proposed.").weak());
        } else {
            ui.add_space(4.0);
            ui.label(egui::RichText::new("Proposed changes").strong());
            for a in &plan.actions {
                ui.label(format!("  • {}", tir_ai::describe(a)));
            }
            for w in &plan.warnings {
                ui.colored_label(egui::Color32::from_rgb(200, 150, 60), format!("  ! {w}"));
            }
            ui.horizontal(|ui| {
                apply = ui.button("Apply").clicked();
                discard = ui.button("Discard").clicked();
            });
        }
    }
    if apply && let Some((_, plan)) = app.assistant.pending.take() {
        apply_plan(&mut app.core, plan.actions);
    }
    if discard {
        app.assistant.pending = None;
        app.assistant.look = None;
    }
}

/// The question box and Ask.
fn input_row(app: &mut TirApp, ui: &mut Ui, ctx: &egui::Context) {
    ui.horizontal(|ui| {
        let hint = match app.core.mode {
            Mode::Learning => "Ask what a node does, or say what you want to change…",
            Mode::Standard | Mode::Advanced => "Describe the change…",
        };
        let edit = egui::TextEdit::singleline(&mut app.assistant.input)
            .hint_text(hint)
            .desired_width(ui.available_width() - 70.0);
        let r = ui.add_enabled(!app.assistant.busy, edit);
        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if ui
            .add_enabled(!app.assistant.busy, egui::Button::new("Ask"))
            .clicked()
            || enter
        {
            send(app, ctx);
        }
    });
}

fn settings_ui(app: &mut TirApp, ui: &mut Ui) {
    let s = &mut app.assistant.settings;
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label("Run the model");
        changed |= ui
            .radio_value(
                &mut s.provider,
                ProviderKind::Spark,
                "on the college server (Spark)",
            )
            .changed();
        changed |= ui
            .radio_value(
                &mut s.provider,
                ProviderKind::Local,
                "on this computer (Ollama)",
            )
            .changed();
        changed |= ui
            .radio_value(
                &mut s.provider,
                ProviderKind::Claude,
                "in the cloud (Claude API)",
            )
            .changed();
    });
    changed |= match app.assistant.settings.provider {
        ProviderKind::Local => local_settings(app, ui),
        ProviderKind::Spark => spark_settings(app, ui),
        ProviderKind::Claude => claude_settings(app, ui),
    };
    if changed {
        app.assistant.save_settings();
    }
}

/// Ollama on this computer: its address and model. True when a setting changed.
fn local_settings(app: &mut TirApp, ui: &mut Ui) -> bool {
    let s = &mut app.assistant.settings;
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label("Ollama URL");
        changed |= ui.text_edit_singleline(&mut s.ollama_url).changed();
        ui.label("Model");
        egui::ComboBox::from_id_salt("ollama_model")
            .selected_text(if s.ollama_model.is_empty() {
                "choose…"
            } else {
                &s.ollama_model
            })
            .show_ui(ui, |ui| {
                for m in &app.assistant.models {
                    changed |= ui
                        .selectable_value(&mut s.ollama_model, m.clone(), m)
                        .changed();
                }
            });
    });
    if let Err(e) = tir_ai::check_local_url(&s.ollama_url) {
        ui.colored_label(egui::Color32::from_rgb(220, 90, 70), format!("{e:#}"));
    }
    ui.label(
        egui::RichText::new("Nothing leaves this computer. Needs the Ollama app running with a model pulled. To look at results it needs a model that can see (qwen3.6, gemma4, qwen2.5vl, llava).")
            .weak(),
    );
    if ui.small_button("Refresh models").clicked() {
        app.assistant.refresh_models();
    }
    changed
}

/// The college's Spark server: a model per feature and Test connection. True when a setting
/// changed.
fn spark_settings(app: &mut TirApp, ui: &mut Ui) -> bool {
    let s = &mut app.assistant.settings;
    let mut changed = false;
    let configured = tir_ai::spark::SparkConfig::present();
    const CHAT: &[&str] = &[
        "chat",
        "chat-think",
        "agent",
        "code",
        "chat-balanced",
        "chat-open",
        "code-lightning",
    ];
    changed |= spark_model_row(
        ui,
        "Planning and building",
        &mut s.spark_plan_model,
        CHAT,
        "chat",
    );
    changed |= spark_model_row(
        ui,
        "Quick answers and tutor",
        &mut s.spark_quick_model,
        CHAT,
        "chat",
    );
    changed |= spark_model_row(
        ui,
        "Judging the picture",
        &mut s.spark_look_model,
        tir_ai::spark::IMAGE_MODELS,
        "chat",
    );
    ui.horizontal(|ui| {
        ui.label("Retrieval models");
        changed |= ui
            .add(
                egui::TextEdit::singleline(&mut s.spark_embed_model)
                    .hint_text("embed")
                    .desired_width(90.0),
            )
            .changed();
        changed |= ui
            .add(
                egui::TextEdit::singleline(&mut s.spark_rerank_model)
                    .hint_text("rerank")
                    .desired_width(90.0),
            )
            .changed();
        ui.label("Requests at once");
        changed |= ui
            .add(egui::DragValue::new(&mut s.spark_max_parallel).range(1..=16))
            .changed();
    });
    ui.horizontal(|ui| {
        let busy = app.assistant.test_rx.is_some();
        if ui
            .add_enabled(!busy, egui::Button::new("Test connection"))
            .clicked()
        {
            app.assistant.test_spark();
        }
        ui.label(&app.assistant.test_result);
    });
    let note = if configured {
        "The request, the node list, the current graph and, when looking is on, small pictures of the terrain go to the college's Spark server over Tailscale. Nothing falls back to another provider.".to_string()
    } else {
        format!(
            "Spark is not set up on this computer. {}",
            tir_ai::spark::env_hint()
        )
    };
    ui.label(egui::RichText::new(note).weak());
    changed
}

/// The Claude API: model and key. True when a setting changed.
fn claude_settings(app: &mut TirApp, ui: &mut Ui) -> bool {
    let s = &mut app.assistant.settings;
    let mut changed = false;
    let mut save_key = false;
    ui.horizontal(|ui| {
        ui.label("Model");
        changed |= ui.text_edit_singleline(&mut s.claude_model).changed();
        ui.label("API key");
        let r = ui.add(egui::TextEdit::singleline(&mut s.claude_api_key).password(true));
        // Esc drops focus too (egui does that first): it puts the saved key back, so a key
        // typed and then cancelled is never used.
        let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
        if esc && (r.has_focus() || r.lost_focus()) {
            s.claude_api_key = app.assistant.saved_key.clone();
        } else {
            // Leaving the box saves a key that differs from the saved one, nothing else.
            save_key |= r.lost_focus() && s.claude_api_key != app.assistant.saved_key;
        }
        save_key |= ui.small_button("Save key").clicked();
    });
    ui.label(
        egui::RichText::new(format!(
            "Your request, the node list, the current graph and, when looking is on, small \
             pictures of the terrain are sent to Anthropic. {}",
            crate::platform::KEY_STORE_NOTE
        ))
        .weak(),
    )
    .on_hover_text(crate::platform::KEY_STORE_DETAIL);
    if !app.assistant.key_status.is_empty() {
        ui.label(egui::RichText::new(&app.assistant.key_status).weak());
    }
    if save_key {
        let key = app.assistant.settings.claude_api_key.clone();
        app.assistant.key_status = match key_store().set(&key) {
            Ok(()) => {
                app.assistant.saved_key = key.clone();
                if key.trim().is_empty() {
                    "Key removed from this computer.".into()
                } else {
                    "Key saved securely on this computer.".into()
                }
            }
            Err(e) => format!("Could not save the key: {e:#}"),
        };
    }
    changed
}

/// Where the Claude key is kept: the system's store, never in tests (they must not touch the
/// owner's key).
#[cfg(not(test))]
fn key_store() -> &'static dyn SecretStore {
    &tir_ai::secrets::Keychain
}

#[cfg(test)]
fn key_store() -> &'static dyn SecretStore {
    &tests::NoKey
}

/// One Spark feature's model: a drop-down of the allowed names; empty means the default.
fn spark_model_row(
    ui: &mut Ui,
    label: &str,
    value: &mut String,
    options: &[&str],
    default: &str,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(label);
        egui::ComboBox::from_id_salt(label)
            .selected_text(if value.is_empty() {
                format!("{default} (default)")
            } else {
                value.clone()
            })
            .show_ui(ui, |ui| {
                changed |= ui
                    .selectable_value(value, String::new(), format!("{default} (default)"))
                    .changed();
                for m in options {
                    changed |= ui.selectable_value(value, (*m).to_string(), *m).changed();
                }
            });
    });
    changed
}

/// Apply the assistant's plan, each action its own undo step. A plan that would change
/// anything locked or frozen is applied not at all, and the status says why.
pub(crate) fn apply_plan(core: &mut crate::Core, actions: Vec<Action>) {
    if tir_core::plan_edits_locked(&core.project.graph, &actions) {
        core.status = crate::locked_message(core.mode).into();
        return;
    }
    if let Some(n) = tir_core::plan_edits_frozen(&core.project.graph, &actions) {
        core.status = format!(
            "Assistant changes not applied: they change {}, which is frozen. {}",
            crate::palette::node_name(core, n),
            crate::UNFREEZE_HOW
        );
        return;
    }
    for a in actions {
        core.apply(a);
    }
    core.status = format!(
        "Assistant changes applied ({}Z undoes them one by one).",
        crate::platform::CMD
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::{Graph, NodeId, ParamValue, Params};

    /// A key store with no key, so no test reads the owner's.
    pub(super) struct NoKey;

    impl SecretStore for NoKey {
        fn get(&self) -> anyhow::Result<Option<String>> {
            Ok(None)
        }
        fn set(&self, _: &str) -> anyhow::Result<()> {
            Ok(())
        }
        fn delete(&self) -> anyhow::Result<()> {
            Ok(())
        }
    }

    fn core(mode: Mode) -> (crate::Core, NodeId, NodeId) {
        let mut g = Graph::new();
        let a = g.add_node("fractal_noise", Params::new(), [0.0; 2]);
        let b = g.add_node("fractal_noise", Params::new(), [0.0; 2]);
        g.node_mut(b).unwrap().locked = true;
        let mut p = tir_project::Project::new("t");
        p.graph = g;
        (
            crate::Core::new(p, tir_nodes::shared_registry(), mode),
            a,
            b,
        )
    }

    fn set(node: NodeId) -> Action {
        Action::SetParam {
            node,
            name: "height".into(),
            old: None,
            new: ParamValue::Float(300.0),
        }
    }

    #[test]
    fn a_plan_touching_a_locked_node_applies_nothing_and_says_why() {
        for (mode, msg) in [
            (Mode::Advanced, crate::LOCKED),
            (Mode::Standard, crate::LOCKED_ELSEWHERE),
        ] {
            let (mut core, a, b) = core(mode);
            let before = core.project.graph.clone();
            apply_plan(&mut core, vec![set(a), set(b)]);
            assert_eq!(core.project.graph, before, "nothing applied");
            assert!(!core.project.history.can_undo());
            assert_eq!(core.status, msg);
            // A plan that leaves locked nodes alone goes through.
            apply_plan(&mut core, vec![set(a)]);
            assert!(core.graph().nodes[&a].params.contains_key("height"));
            assert!(core.status.starts_with("Assistant changes applied"));
        }
    }

    #[test]
    fn a_plan_touching_a_frozen_node_applies_nothing_and_names_it() {
        let (mut core, a, b) = core(Mode::Standard);
        core.project.graph.node_mut(b).unwrap().locked = false;
        core.project.graph.node_mut(b).unwrap().frozen = true;
        let before = core.project.graph.clone();
        apply_plan(&mut core, vec![set(a), set(b)]);
        assert_eq!(core.project.graph, before, "nothing applied");
        assert!(!core.project.history.can_undo());
        assert!(
            core.status.contains(&crate::palette::node_name(&core, b))
                && core.status.contains("frozen"),
            "{}",
            core.status
        );
        // A plan that unfreezes it first may change it.
        let unfreeze = Action::SetFrozen {
            node: b,
            old: true,
            new: false,
        };
        apply_plan(&mut core, vec![unfreeze, set(b)]);
        assert!(core.graph().nodes[&b].params.contains_key("height"));
        assert!(core.status.starts_with("Assistant changes applied"));
    }

    /// Reviewer's probe: a key typed into the API key box and then cancelled with Esc stayed
    /// in the box and was used for requests this session. Esc puts the saved key back.
    #[test]
    fn esc_in_the_key_box_puts_the_saved_key_back() {
        let _one = crate::test_support::one_app_at_a_time();
        let Some(mut app) = crate::test_app() else {
            eprintln!("no wgpu adapter: skipping the key box test");
            return;
        };
        let saved = app.assistant.settings.claude_api_key.clone();
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let frame = |app: &mut TirApp, events: Vec<egui::Event>| {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    claude_settings(app, ui);
                },
            );
            out.textures_delta.clear();
            out.platform_output
                .accesskit_update
                .map(|u| {
                    u.nodes
                        .iter()
                        .filter(|(_, n)| {
                            n.role() == egui::accesskit::Role::PasswordInput
                                || n.role() == egui::accesskit::Role::TextInput
                        })
                        .filter_map(|(_, n)| n.bounds())
                        .map(|b| {
                            egui::pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32)
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        };
        let mut boxes = vec![];
        for _ in 0..3 {
            let b = frame(&mut app, vec![]);
            if !b.is_empty() {
                boxes = b;
            }
        }
        // The key box is the right-hand one of the two on its row.
        let at = *boxes
            .iter()
            .max_by(|a, b| a.x.total_cmp(&b.x))
            .expect("the key box");
        let press = |down| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed: down,
            modifiers: Default::default(),
        };
        let esc = egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        };
        frame(&mut app, vec![egui::Event::PointerMoved(at), press(true)]);
        frame(&mut app, vec![press(false)]);
        frame(&mut app, vec![egui::Event::Text("sk-typed".into())]);
        assert!(
            app.assistant.settings.claude_api_key.ends_with("sk-typed"),
            "typed"
        );
        frame(&mut app, vec![esc]);
        frame(&mut app, vec![]);
        assert_eq!(
            app.assistant.settings.claude_api_key, saved,
            "Esc puts it back"
        );
        assert!(app.assistant.key_status.is_empty(), "nothing was saved");
    }
}

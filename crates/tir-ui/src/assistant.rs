//! The Assistant panel: ask in plain language, see the proposed edits, apply them as one
//! undoable step. The model runs on a background thread; the UI never waits on it. When
//! looking is on, the same thread renders the result and a vision model judges it; the panel
//! shows that picture and the verdict.

use crate::{Mode, TirApp};
use egui::Ui;
use std::sync::mpsc::{Receiver, channel};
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
    /// The answer to "Test connection" being fetched off the UI thread.
    test_rx: Option<Receiver<String>>,
    test_result: String,
    rx: Option<Receiver<anyhow::Result<Outcome>>>,
    /// The model list being fetched from Ollama off the UI thread.
    models_rx: Option<Receiver<anyhow::Result<Vec<String>>>>,
}

impl AssistantState {
    pub fn new() -> Self {
        let settings = AiSettings::load(&crate::settings_path());
        AssistantState {
            open: std::env::var("TIR_ASSISTANT").is_ok(),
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
            test_rx: None,
            test_result: String::new(),
            rx: None,
            models_rx: None,
        }
    }

    fn save_settings(&self) {
        if let Err(e) = self.settings.save(&crate::settings_path()) {
            eprintln!("assistant settings: {e}");
        }
    }

    /// Ask Ollama for its models on a background thread; `poll` picks up the answer.
    fn refresh_models(&mut self) {
        if self.models_rx.is_some() {
            return;
        }
        let (tx, rx) = channel();
        let url = self.settings.ollama_url.clone();
        std::thread::spawn(move || {
            let _ = tx.send(tir_ai::ollama_models(&url));
        });
        self.models_rx = Some(rx);
    }

    /// Say hello to Spark's `chat` model on a background thread; `poll` picks up the line.
    fn test_spark(&mut self) {
        if self.test_rx.is_some() {
            return;
        }
        let (tx, rx) = channel();
        let client = self.settings.spark_client();
        std::thread::spawn(move || {
            let line = match client {
                Some(c) => tir_ai::spark::connection_line(&c.test_connection("chat")),
                None => format!(
                    "Spark is not set up on this computer. {}",
                    tir_ai::spark::env_hint()
                ),
            };
            let _ = tx.send(line);
        });
        self.test_rx = Some(rx);
        self.test_result = "Testing…".into();
    }

    fn take_models(&mut self) {
        let Some(res) = self.models_rx.as_ref().and_then(|rx| rx.try_recv().ok()) else {
            return;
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
    if let Some(line) = app
        .assistant
        .test_rx
        .as_ref()
        .and_then(|rx| rx.try_recv().ok())
    {
        app.assistant.test_rx = None;
        app.assistant.test_result = line;
    }
    if app.assistant.models_rx.is_some() || app.assistant.test_rx.is_some() {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
    let got = app.assistant.rx.as_ref().and_then(|rx| rx.try_recv().ok());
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
    let (tx, rx) = channel();
    let ctx2 = ctx.clone();
    app.assistant.rx = Some(rx);
    app.assistant.busy = true;
    std::thread::Builder::new()
        .name("tir-assistant".into())
        .spawn(move || {
            let job = tir_ai::Job {
                registry: &registry,
                graph: &graph,
                extent_m: meta.extent.size_m[0],
                height_range: range,
                teaching,
            };
            // The look renders with its own GPU device on this thread, never the UI's.
            let r = if settings.look {
                let engine = tir_cli::make_engine(false);
                let opts = tir_cli::snapshot::SnapshotOptions::assistant();
                let render = |g: &tir_core::Graph| {
                    tir_cli::snapshot::render_png(&engine, g, &meta, dir.as_deref(), &opts)
                };
                tir_ai::ask(&settings, &job, &history, Some(&render))
            } else {
                tir_ai::ask(&settings, &job, &history, None)
            };
            let _ = tx.send(r);
            ctx2.request_repaint();
        })
        .expect("assistant thread");
}

pub fn panel(app: &mut TirApp, ui: &mut Ui) {
    if !app.assistant.open {
        return;
    }
    let ctx = ui.ctx().clone();
    egui::Panel::bottom("assistant")
        .resizable(true)
        .default_size(260.0)
        .show(ui, |ui| {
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
                    if ui.small_button("×").clicked() {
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
            if app.assistant.show_settings {
                settings_ui(app, ui);
                ui.separator();
            }
            // Transcript: user lines and the model's "say".
            egui::ScrollArea::vertical()
                .max_height(ui.available_height() - 70.0)
                .stick_to_bottom(true)
                .show(ui, |ui| {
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
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(if app.assistant.settings.look {
                                "thinking, then looking at the result…"
                            } else {
                                "thinking…"
                            });
                        });
                    }
                    if !app.assistant.error.is_empty() {
                        ui.colored_label(
                            egui::Color32::from_rgb(220, 90, 70),
                            &app.assistant.error,
                        );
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
                                ui.colored_label(
                                    egui::Color32::from_rgb(200, 150, 60),
                                    format!("  ! {w}"),
                                );
                            }
                            ui.horizontal(|ui| {
                                if ui.button("Apply").clicked() {
                                    apply = true;
                                }
                                if ui.button("Discard").clicked() {
                                    discard = true;
                                }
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
                });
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
                    send(app, &ctx);
                }
            });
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
            .radio_value(&mut s.provider, ProviderKind::Local, "on this Mac (Ollama)")
            .changed();
        changed |= ui
            .radio_value(
                &mut s.provider,
                ProviderKind::Claude,
                "in the cloud (Claude API)",
            )
            .changed();
    });
    match s.provider {
        ProviderKind::Local => {
            ui.horizontal(|ui| {
                ui.label("Ollama URL");
                changed |= ui.text_edit_singleline(&mut s.ollama_url).changed();
                ui.label("Model");
                let models = app.assistant.models.clone();
                egui::ComboBox::from_id_salt("ollama_model")
                    .selected_text(if s.ollama_model.is_empty() {
                        "choose…"
                    } else {
                        &s.ollama_model
                    })
                    .show_ui(ui, |ui| {
                        for m in &models {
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
            if changed {
                app.assistant.save_settings();
            }
        }
        ProviderKind::Spark => {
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
            if changed {
                app.assistant.save_settings();
            }
        }
        ProviderKind::Claude => {
            let mut save_key = false;
            ui.horizontal(|ui| {
                ui.label("Model");
                changed |= ui.text_edit_singleline(&mut s.claude_model).changed();
                ui.label("API key");
                let r = ui.add(egui::TextEdit::singleline(&mut s.claude_api_key).password(true));
                save_key |= r.lost_focus();
                save_key |= ui.small_button("Save key").clicked();
            });
            ui.label(
                egui::RichText::new(
                    "Your request, the node list, the current graph and, when looking is on, small pictures of the terrain are sent to Anthropic. The key is kept in your macOS Keychain (item \"Tir Claude API key\"), not in the settings file.",
                )
                .weak(),
            );
            if !app.assistant.key_status.is_empty() {
                ui.label(egui::RichText::new(&app.assistant.key_status).weak());
            }
            if save_key {
                app.assistant.key_status =
                    match tir_ai::secrets::Keychain.set(&app.assistant.settings.claude_api_key) {
                        Ok(()) if app.assistant.settings.claude_api_key.trim().is_empty() => {
                            "Key removed from the Keychain.".into()
                        }
                        Ok(()) => "Key saved in the Keychain.".into(),
                        Err(e) => format!("Could not save the key: {e:#}"),
                    };
            }
            if changed {
                app.assistant.save_settings();
            }
        }
    }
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

    fn core(mode: Mode) -> (crate::Core, NodeId, NodeId) {
        let mut g = Graph::new();
        let a = g.add_node("t", Params::new(), [0.0; 2]);
        let b = g.add_node("t", Params::new(), [0.0; 2]);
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
            name: "v".into(),
            old: None,
            new: ParamValue::Float(1.0),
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
            assert!(core.graph().nodes[&a].params.contains_key("v"));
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
            core.status.contains(&format!("t {}", b.0)) && core.status.contains("frozen"),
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
        assert!(core.graph().nodes[&b].params.contains_key("v"));
        assert!(core.status.starts_with("Assistant changes applied"));
    }
}

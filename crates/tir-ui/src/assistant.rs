//! The Assistant panel: ask in plain language, see the proposed edits, apply them as one
//! undoable step. The model runs on a background thread; the UI never waits on it.

use crate::{Mode, TirApp};
use egui::Ui;
use std::sync::mpsc::{Receiver, channel};
use tir_ai::{AiSettings, ChatMessage, Plan, ProviderKind, Reply};
use tir_core::Action;

pub struct AssistantState {
    pub open: bool,
    pub settings: AiSettings,
    pub input: String,
    pub history: Vec<ChatMessage>,
    pub pending: Option<(Reply, Plan)>,
    pub busy: bool,
    pub error: String,
    pub models: Vec<String>,
    pub show_settings: bool,
    rx: Option<Receiver<anyhow::Result<(Reply, Plan)>>>,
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
            busy: false,
            error: String::new(),
            models: vec![],
            show_settings: false,
            rx: None,
        }
    }

    fn save_settings(&self) {
        if let Err(e) = self.settings.save(&crate::settings_path()) {
            eprintln!("assistant settings: {e}");
        }
    }

    fn refresh_models(&mut self) {
        match tir_ai::ollama_models(&self.settings.ollama_url) {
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

pub fn poll(app: &mut TirApp, ctx: &egui::Context) {
    let got = app.assistant.rx.as_ref().and_then(|rx| rx.try_recv().ok());
    if let Some(res) = got {
        app.assistant.rx = None;
        app.assistant.busy = false;
        match res {
            Ok((reply, plan)) => {
                app.assistant.history.push(ChatMessage {
                    role: "assistant".into(),
                    content: serde_json_reply(&reply),
                });
                app.assistant.pending = Some((reply, plan));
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
    app.assistant.history.push(ChatMessage {
        role: "user".into(),
        content: q,
    });
    // Keep the conversation short: the graph is re-sent in the system prompt each turn.
    let n = app.assistant.history.len();
    if n > 8 {
        app.assistant.history.drain(0..n - 8);
    }
    let settings = app.assistant.settings.clone();
    let registry = app.core.registry.clone();
    let graph = app.core.graph().clone();
    let extent = app.core.project.meta.extent.size_m[0];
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
            let r = tir_ai::ask(
                &settings, &registry, &graph, extent, range, teaching, &history,
            );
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
        .default_size(220.0)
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
                };
                ui.label(egui::RichText::new(name).weak());
                if ui.small_button("Settings").clicked() {
                    app.assistant.show_settings = !app.assistant.show_settings;
                    if app.assistant.show_settings && app.assistant.models.is_empty() {
                        app.assistant.refresh_models();
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("✕").clicked() {
                        app.assistant.open = false;
                    }
                    if ui.small_button("Clear").clicked() {
                        app.assistant.history.clear();
                        app.assistant.pending = None;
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
                            ui.label("thinking…");
                        });
                    }
                    if !app.assistant.error.is_empty() {
                        ui.colored_label(
                            egui::Color32::from_rgb(220, 90, 70),
                            &app.assistant.error,
                        );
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
                        let actions: Vec<Action> = plan.actions;
                        for a in actions {
                            app.core.apply(a);
                        }
                        app.core.status =
                            "Assistant changes applied (⌘Z undoes them one by one).".into();
                    }
                    if discard {
                        app.assistant.pending = None;
                    }
                });
            ui.horizontal(|ui| {
                let hint = match app.core.mode {
                    Mode::Learning => "Ask what a node does, or say what you want to change…",
                    Mode::Standard => "Describe the change…",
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
            ui.label(
                egui::RichText::new("Nothing leaves this computer. Needs the Ollama app running with a model pulled.")
                    .weak(),
            );
            if ui.small_button("Refresh models").clicked() {
                app.assistant.refresh_models();
            }
            if changed {
                app.assistant.save_settings();
            }
        }
        ProviderKind::Claude => {
            ui.horizontal(|ui| {
                ui.label("Model");
                changed |= ui.text_edit_singleline(&mut s.claude_model).changed();
                ui.label("API key");
                changed |= ui
                    .add(egui::TextEdit::singleline(&mut s.claude_api_key).password(true))
                    .changed();
            });
            ui.label(
                egui::RichText::new(
                    "Your request, the node list and the current graph (not the terrain data) are sent to Anthropic. The key is stored in ~/Documents/Tir/settings.toml.",
                )
                .weak(),
            );
            if changed {
                app.assistant.save_settings();
            }
        }
    }
}

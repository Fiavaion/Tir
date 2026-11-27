//! The right-click menus of the node canvas: a node's menu and the empty canvas's. Each entry
//! is a [`Command`] run by [`crate::actions::run`], the same one the details panel and the
//! node flags use. Entries follow the mode the way the node's flags do.

use crate::Core;
use crate::actions::{self, Clipboard, Command};
use egui::Ui;
use tir_core::NodeId;

/// One menu entry: chosen sets `out` and closes the menu. A disabled entry says why.
fn entry(ui: &mut Ui, out: &mut Option<Command>, on: bool, text: &str, why: &str, cmd: Command) {
    if ui
        .add_enabled(on, egui::Button::new(text))
        .on_disabled_hover_text(why)
        .clicked()
    {
        *out = Some(cmd);
        ui.close();
    }
}

/// An entry with a check mark when its state is on (never colour alone).
fn toggle(
    ui: &mut Ui,
    out: &mut Option<Command>,
    on: bool,
    enabled: bool,
    text: &str,
    cmd: Command,
) {
    let shown = if on {
        format!("✔ {text}")
    } else {
        text.to_string()
    };
    entry(
        ui,
        out,
        enabled,
        &shown,
        "Exit Replay to change the project",
        cmd,
    );
}

/// "Play here": walk this node's result at eye level from the map centre.
fn play_here_entry(ui: &mut Ui, node: NodeId) -> Option<Command> {
    let mut out = None;
    if ui
        .button("Play here")
        .on_hover_text("Walk this node's result at eye level from the map centre (Esc comes back)")
        .clicked()
    {
        out = Some(Command::PlayHere(node));
        ui.close();
    }
    out
}

/// Node `id`'s menu. Entries that need the full canvas (masking a node) apply themselves;
/// everything else comes back as the command chosen.
pub(crate) fn node_menu(
    ui: &mut Ui,
    core: &mut Core,
    clip: &Clipboard,
    id: NodeId,
) -> Option<Command> {
    let g = core.graph();
    let node = g.nodes.get(&id)?;
    let schema = core.registry.schema(&node.type_id);
    let editing = core.replay.is_none();
    let (bypass, frozen) = (node.bypass, node.frozen);
    let output = g.result_node() == Some(id);
    let changed = schema.map_or(0, |s| actions::changed_count(node, s));
    let fits = clip.settings_fit(&node.type_id);
    let mask_view = crate::masks_ui::node_mask_overlay(g, &core.registry, Some(id)).is_some();
    let paint_mask = node.type_id == tir_nodes::paint::PAINT_MASK;
    let paints_over = actions::mask_output(g, &core.registry, id).is_some();
    let mode = core.mode;
    let solo = core.solo == Some(id);
    let mut out = None;
    let o = &mut out;
    let replay = "Exit Replay to change the project";
    ui.set_min_width(200.0);
    entry(ui, o, true, "Open settings", "", Command::OpenSettings(id));
    entry(ui, o, editing, "Rename…", replay, Command::Rename(id));
    ui.separator();
    toggle(
        ui,
        o,
        solo,
        true,
        "View in viewport",
        Command::ToggleView(id),
    );
    if actions::offers_output(mode) {
        let why = if output {
            "This is the output already"
        } else {
            replay
        };
        entry(
            ui,
            o,
            editing && !output,
            "Set as output",
            why,
            Command::SetOutput(id),
        );
    }
    toggle(ui, o, bypass, editing, "Bypass", Command::ToggleBypass(id));
    if actions::offers_freeze(mode, frozen) {
        let text = if frozen { "Unfreeze" } else { "Freeze" };
        entry(ui, o, editing, text, replay, Command::ToggleFreeze(id));
    }
    if mode.advanced() && editing {
        crate::masks_ui::node_menu_item(core, id, ui);
    }
    if mask_view {
        entry(ui, o, true, "Show mask", "", Command::ShowMask(id));
    }
    if paint_mask {
        entry(ui, o, editing, "Paint this…", replay, Command::Paint(id));
    } else if paints_over {
        entry(
            ui,
            o,
            editing,
            "Paint over this…",
            replay,
            Command::PaintOver(id),
        );
    }
    if let Some(c) = play_here_entry(ui, id) {
        *o = Some(c);
    }
    ui.separator();
    entry(ui, o, editing, "Duplicate", replay, Command::Duplicate(id));
    entry(ui, o, true, "Copy node", "", Command::CopyNodes(vec![id]));
    entry(ui, o, true, "Copy settings", "", Command::CopySettings(id));
    let why = if editing {
        "Copy the settings of a node of this kind first"
    } else {
        replay
    };
    entry(
        ui,
        o,
        editing && fits,
        "Paste settings",
        why,
        Command::PasteSettings(id),
    );
    let why = if changed == 0 {
        "Nothing is changed"
    } else {
        replay
    };
    entry(
        ui,
        o,
        editing && changed > 0,
        "Reset node",
        why,
        Command::ResetNode(id),
    );
    ui.separator();
    entry(ui, o, true, "Help", "", Command::Help(id));
    entry(ui, o, editing, "Remove", replay, Command::Remove(id));
    out
}

/// The search of the empty canvas's menu takes keyboard focus on the frame the menu opens, and
/// never again while it is open (so Tab and other boxes keep theirs).
fn focus_once(ui: &Ui, r: &egui::Response) {
    let key = egui::Id::new("canvas-menu-shown");
    let frame = ui.ctx().cumulative_frame_nr();
    let last = ui.data(|d| d.get_temp::<u64>(key));
    if last.is_none_or(|f| f + 1 < frame) {
        r.request_focus();
    }
    ui.data_mut(|d| d.insert_temp(key, frame));
}

/// What the empty canvas's menu asked for: a command, or a node type to add.
pub(crate) enum CanvasPick {
    Command(Command),
    Add(String),
}

/// The empty canvas's menu at canvas point `pos`: add a node (search), paste, group, frame,
/// undo and redo. `group_tools` adds the Advanced group entries.
pub(crate) fn canvas_menu(
    ui: &mut Ui,
    core: &mut Core,
    clip: &Clipboard,
    pos: egui::Pos2,
    group_tools: bool,
) -> Option<CanvasPick> {
    let editing = core.replay.is_none();
    let mut pick = None;
    ui.set_min_width(260.0);
    ui.label("Add a node");
    // Up and Down move the highlighted hit and Enter adds it, while the search has the keyboard.
    let (search_id, sel_id) = (
        egui::Id::new("canvas-menu-search"),
        egui::Id::new("canvas-menu-selected"),
    );
    let (down, up, enter) = if ui.memory(|m| m.has_focus(search_id)) {
        ui.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                i.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
            )
        })
    } else {
        (false, false, false)
    };
    let r = ui.add(
        egui::TextEdit::singleline(&mut core.search)
            .id(search_id)
            .hint_text("Search nodes"),
    );
    r.widget_info(|| egui::WidgetInfo::text_edit(true, "", core.search.as_str(), "Search nodes"));
    focus_once(ui, &r);
    let mut sel = if r.changed() {
        0
    } else {
        ui.data(|d| d.get_temp::<usize>(sel_id)).unwrap_or(0)
    };
    ui.checkbox(&mut core.beginner_palette, "Beginner palette (★)")
        .on_hover_text("Show only the starred nodes. Off in Standard mode by default.");
    let registry = core.registry.clone();
    let hits = registry.search(&core.search, core.beginner_palette);
    ui.label(
        egui::RichText::new(format!("{} nodes", hits.len()))
            .weak()
            .small(),
    );
    let last = hits.len().saturating_sub(1);
    let moved = (down || up) && !hits.is_empty();
    if down {
        sel += 1;
    }
    if up {
        sel = sel.saturating_sub(1);
    }
    sel = sel.min(last);
    ui.data_mut(|d| d.insert_temp(sel_id, sel));
    if enter && let Some(s) = hits.get(sel) {
        pick = Some(CanvasPick::Add(s.type_id.clone()));
        ui.close();
    }
    egui::ScrollArea::vertical()
        .max_height(320.0)
        .show(ui, |ui| {
            for (i, s) in hits.iter().enumerate() {
                let r = ui
                    .add(egui::Button::selectable(i == sel, &s.label))
                    .on_hover_text(&s.help);
                if moved && i == sel {
                    r.scroll_to_me(None);
                }
                if r.clicked() {
                    pick = Some(CanvasPick::Add(s.type_id.clone()));
                    ui.close();
                }
            }
        });
    ui.separator();
    let mut cmd = None;
    let c = &mut cmd;
    let replay = "Exit Replay to change the project";
    let paste_why = if editing { "Copy a node first" } else { replay };
    let can_paste = editing && clip.nodes.is_some();
    let paste = match clip.nodes.as_ref().map(|n| n.nodes.len()) {
        Some(n) if n > 1 => format!("Paste {n} nodes"),
        _ => "Paste node".to_string(),
    };
    entry(
        ui,
        c,
        can_paste,
        &paste,
        paste_why,
        Command::PasteNodes(pos),
    );
    if group_tools {
        entry(
            ui,
            c,
            editing,
            "Group selected nodes",
            replay,
            Command::GroupSelected,
        );
    }
    entry(ui, c, editing, "Auto-arrange", replay, Command::AutoArrange);
    entry(ui, c, true, "Frame all", "", Command::FrameAll);
    entry(ui, c, true, "Frame selected", "", Command::FrameSelected);
    ui.separator();
    let undo = core.project.history.can_undo();
    let redo = core.project.history.can_redo();
    let why = |can: bool| if can { replay } else { "Nothing to do" };
    entry(ui, c, editing && undo, "Undo", why(undo), Command::Undo);
    entry(ui, c, editing && redo, "Redo", why(redo), Command::Redo);
    pick.or(cmd.map(CanvasPick::Command))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(k: egui::Key) -> egui::Event {
        egui::Event::Key {
            key: k,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        }
    }

    /// One frame of the empty canvas's menu with `events`; what it picked.
    fn frame(ctx: &egui::Context, core: &mut Core, events: Vec<egui::Event>) -> Option<CanvasPick> {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 900.0),
            )),
            events,
            ..Default::default()
        };
        let mut picked = None;
        let clip = Clipboard::default();
        let mut out = ctx.run_ui(input, |ui| {
            picked = canvas_menu(ui, core, &clip, egui::Pos2::ZERO, false);
        });
        out.textures_delta.clear();
        picked
    }

    fn added(p: Option<CanvasPick>) -> Option<String> {
        match p {
            Some(CanvasPick::Add(t)) => Some(t),
            _ => None,
        }
    }

    #[test]
    fn enter_adds_the_top_hit_and_the_arrows_move_to_another() {
        let ctx = egui::Context::default();
        let mut c = Core::new(
            tir_project::Project::new("Menu"),
            tir_nodes::shared_registry(),
            crate::Mode::Standard,
        );
        c.search = "noise".into();
        let hits: Vec<String> = c
            .registry
            .search("noise", c.beginner_palette)
            .iter()
            .map(|s| s.type_id.clone())
            .collect();
        assert!(hits.len() >= 2, "{hits:?}");
        // The search takes the keyboard when the menu opens; nothing is picked by that.
        assert!(frame(&ctx, &mut c, vec![]).is_none());
        assert!(frame(&ctx, &mut c, vec![]).is_none());
        let picked = added(frame(&ctx, &mut c, vec![key(egui::Key::Enter)]));
        assert_eq!(
            picked.as_deref(),
            Some(hits[0].as_str()),
            "Enter adds the top hit"
        );
        // Down twice, up once: the second hit.
        for k in [
            egui::Key::ArrowDown,
            egui::Key::ArrowDown,
            egui::Key::ArrowUp,
        ] {
            assert!(frame(&ctx, &mut c, vec![key(k)]).is_none());
        }
        let picked = added(frame(&ctx, &mut c, vec![key(egui::Key::Enter)]));
        assert_eq!(picked.as_deref(), Some(hits[1].as_str()));
    }
}

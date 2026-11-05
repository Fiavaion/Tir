//! Group commands (make, ungroup, delete, shortcuts) and the breadcrumb.

use super::*;

/// Tell the student why a group or mask command was refused: one wording for every path.
pub(crate) fn report(core: &mut Core, err: &str) {
    core.status = sentence(err);
}

pub(super) fn sentence(e: &str) -> String {
    let mut c = e.chars();
    let mut s = match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    };
    if !s.ends_with('.') {
        s.push('.');
    }
    s
}

pub(crate) fn ungroup(core: &mut Core, id: GroupId) {
    match tir_core::groups::ungroup(&core.project.graph, id) {
        Ok(a) => core.pending.push(a),
        Err(e) => core.status = sentence(&e),
    }
}

/// ⌘G and Edit > Group: group the selected nodes under a default name.
pub(crate) fn group_selection(app: &mut TirApp) {
    if !app.core.mode.advanced() || app.core.replay.is_some() {
        return;
    }
    let mut ids: Vec<NodeId> = app.canvas.selection.clone();
    if let Some(n) = app.core.selected
        && !ids.contains(&n)
    {
        ids.push(n);
    }
    if ids.is_empty() {
        app.core.status = format!(
            "Select nodes first (shift-click them, or shift-drag around them), then press {}G.",
            crate::platform::CMD
        );
        return;
    }
    let g = &app.core.project.graph;
    let name = next_group_name(g);
    let id = g.next_group_id();
    match tir_core::groups::group_nodes(g, &app.core.registry, &name, &ids) {
        Ok(a) => {
            app.core.apply(a);
            app.canvas.selected_group = Some(id);
            app.core.status = format!("Grouped {} nodes as {name}.", ids.len());
        }
        Err(e) => app.core.status = sentence(&e),
    }
}

/// ⇧⌘G and Edit > Ungroup: the selected group, or the group of the selected node.
pub(crate) fn ungroup_selection(app: &mut TirApp) {
    if !app.core.mode.advanced() || app.core.replay.is_some() {
        return;
    }
    let target = app.canvas.selected_group.or_else(|| {
        app.core
            .selected
            .and_then(|n| app.core.project.graph.group_of(n))
    });
    match target {
        Some(id) => {
            ungroup(&mut app.core, id);
            app.canvas.selected_group = None;
        }
        None => app.core.status = "Select a group first.".into(),
    }
}

/// ⌘G and ⇧⌘G (Advanced). Shift+⌘G is read first so ⌘G does not take it.
pub(crate) fn shortcuts(app: &mut TirApp, ctx: &egui::Context) {
    use egui::{Key, Modifiers};
    if !app.core.mode.advanced() || ctx.egui_wants_keyboard_input() {
        return;
    }
    let (ungroup, group) = ctx.input_mut(|i| {
        let u = i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::G);
        (u, !u && i.consume_key(Modifiers::COMMAND, Key::G))
    });
    if ungroup {
        ungroup_selection(app);
    }
    if group {
        group_selection(app);
    }
}

/// Delete with a group selected: ask first. True when a group was selected (the key is
/// handled), so the node delete does not run too.
pub(crate) fn ask_delete_group(app: &mut TirApp) -> bool {
    let Some(id) = app.canvas.selected_group else {
        return false;
    };
    if app.core.mode.advanced() {
        app.canvas.confirm_delete = Some(id);
    } else {
        app.core.status = GROUPS_NEED_ADVANCED.into();
    }
    true
}

/// The "Delete the group and its N nodes?" question.
pub(crate) fn delete_dialog(app: &mut TirApp, ctx: &egui::Context) {
    let Some(id) = app.canvas.confirm_delete else {
        return;
    };
    let g = &app.core.project.graph;
    let Some(grp) = g.groups.get(&id) else {
        app.canvas.confirm_delete = None;
        return;
    };
    let n = g.group_nodes(id).len();
    let name = display_name(grp).to_string();
    let mut choice = None;
    let modal = egui::Modal::new(egui::Id::new("delete-group")).show(ctx, |ui| {
        ui.heading(format!("Delete the group and its {n} nodes?"));
        ui.label(format!(
            "“{name}” and every node inside it are removed. Undo ({}Z) brings them back.",
            crate::platform::CMD
        ));
        ui.horizontal(|ui| {
            if ui.button("Delete group and nodes").clicked() {
                choice = Some(true);
            }
            if ui
                .button("Ungroup only")
                .on_hover_text("Keep the nodes and remove just the group")
                .clicked()
            {
                choice = Some(false);
            }
            if ui.button("Cancel").clicked() {
                choice = None;
                app.canvas.confirm_delete = None;
            }
        });
    });
    if modal.should_close() {
        app.canvas.confirm_delete = None;
    }
    match choice {
        Some(true) => {
            match delete_group_and_nodes(&app.core.project.graph, id) {
                Ok(a) => {
                    let gone = app.core.project.graph.group_nodes(id);
                    app.core.apply(a);
                    if app.core.selected.is_some_and(|s| gone.contains(&s)) {
                        app.core.selected = None;
                    }
                    if app.core.solo.is_some_and(|s| gone.contains(&s)) {
                        app.core.solo = None;
                    }
                }
                Err(e) => app.core.status = sentence(&e),
            }
            app.canvas.confirm_delete = None;
            app.canvas.selected_group = None;
        }
        Some(false) => {
            ungroup(&mut app.core, id);
            app.canvas.confirm_delete = None;
            app.canvas.selected_group = None;
        }
        None => {}
    }
}

/// "Graph › River Gorge › Banks": click a level to go back up to it.
pub(crate) fn breadcrumb_bar(app: &mut TirApp, ui: &mut Ui) {
    if app.canvas.view.is_none() {
        return;
    }
    let crumbs = breadcrumb(app.core.graph(), app.canvas.view);
    let mut go = None;
    ui.horizontal(|ui| {
        let last = crumbs.len() - 1;
        for (i, (level, name)) in crumbs.iter().enumerate() {
            if i > 0 {
                ui.label("›");
            }
            if i == last {
                ui.label(egui::RichText::new(name).strong());
            } else if ui
                .link(name)
                .on_hover_text(if level.is_none() {
                    "Back to the whole graph"
                } else {
                    "Back up to this group"
                })
                .clicked()
            {
                go = Some(*level);
            }
        }
        ui.label(
            egui::RichText::new("  Showing only the nodes inside this group.")
                .weak()
                .small(),
        );
    });
    if let Some(level) = go {
        app.canvas.enter(app.core.graph(), level);
    }
}

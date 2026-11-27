//! The Outliner: rows, toggles, and selecting and framing from them.

use super::*;

/// One row of the Outliner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    Group(GroupId),
    Node(NodeId),
    /// Path `path` of a Path node, under the node.
    Path {
        node: NodeId,
        path: usize,
    },
    /// A Paint Mask's painted layer, under the node.
    Layer(NodeId),
}

/// The rows under node `n`, one level in: a Path's named paths, a Paint Mask's layer.
pub(super) fn node_children(g: &Graph, n: NodeId) -> Vec<Row> {
    match g.nodes.get(&n).map(|x| x.type_id.as_str()) {
        Some(PATH) => (0..crate::path_ui::paths_of(g, n).len())
            .map(|path| Row::Path { node: n, path })
            .collect(),
        Some(PAINT_MASK) => vec![Row::Layer(n)],
        _ => vec![],
    }
}

/// A path's row: its name and how many points it has.
pub(crate) fn path_row_label(g: &Graph, n: NodeId, path: usize) -> Option<String> {
    let list = crate::path_ui::paths_of(g, n);
    let p = list.0.get(path)?;
    let k = p.points.len();
    Some(format!(
        "{} ({k} point{})",
        p.name,
        if k == 1 { "" } else { "s" }
    ))
}

/// A painted layer's row: its name, its colour and how many strokes it has.
pub(crate) fn layer_row_label(g: &Graph, n: NodeId) -> Option<String> {
    let node = g.nodes.get(&n)?;
    let name = node
        .params
        .get("name")
        .map_or("", ParamValue::as_str)
        .trim();
    let colour = node
        .params
        .get("colour")
        .map_or(tir_nodes::paint::PAINT_COLOURS[0].0, ParamValue::as_str);
    let k = crate::paint_ui::strokes_of(g, n).len();
    Some(format!(
        "{}, {}, {k} stroke{}",
        if name.is_empty() {
            "Unnamed layer"
        } else {
            name
        },
        colour.to_lowercase(),
        if k == 1 { "" } else { "s" }
    ))
}

/// Click on a path's row: select its Path node (looking inside its group on the canvas when
/// needed) and make that path the one the editor adds points to. Click on a layer's row:
/// select its Paint Mask, ready to paint. Either brings back a tool the palette's Select put
/// away. True when a quick cook was owed for a drag that this stopped.
pub(crate) fn select_row(
    core: &mut Core,
    cv: &mut CanvasView,
    paths: &mut crate::path_ui::PathState,
    row: Row,
) -> bool {
    match row {
        Row::Path { node, path } => {
            select_node_and_frame(core, cv, node);
            core.tool_put_away = None;
            paths.choose(core, node, path)
        }
        Row::Layer(n) => {
            select_node_and_frame(core, cv, n);
            core.tool_put_away = None;
            false
        }
        Row::Node(n) => {
            select_node_and_frame(core, cv, n);
            false
        }
        Row::Group(id) => {
            select_and_frame(core, cv, id);
            false
        }
    }
}

/// The Outliner's rows as (depth, row): each group followed by the groups inside it and then
/// its own nodes; the nodes in no group come last. A Path's paths and a Paint Mask's layer
/// follow their node, one level in.
pub fn outliner_rows(g: &Graph) -> Vec<(usize, Row)> {
    fn visit(
        g: &Graph,
        parent: Option<GroupId>,
        depth: usize,
        seen: &mut BTreeSet<GroupId>,
        out: &mut Vec<(usize, Row)>,
    ) {
        for (id, grp) in &g.groups {
            if grp.parent == parent && seen.insert(*id) {
                out.push((depth, Row::Group(*id)));
                visit(g, Some(*id), depth + 1, seen, out);
            }
        }
        let members: Vec<NodeId> = match parent {
            Some(p) => g.groups[&p].members.iter().copied().collect(),
            None => g
                .nodes
                .keys()
                .copied()
                .filter(|n| g.group_of(*n).is_none())
                .collect(),
        };
        for n in members.into_iter().filter(|n| g.nodes.contains_key(n)) {
            out.push((depth, Row::Node(n)));
            out.extend(node_children(g, n).into_iter().map(|r| (depth + 1, r)));
        }
    }
    let mut out = vec![];
    let mut seen = BTreeSet::new();
    visit(g, None, 0, &mut seen, &mut out);
    out
}

/// The Outliner's eye on a group: hide it (its nodes cook as if bypassed) or show it again.
/// One undo step.
pub fn show_group_action(g: &Graph, id: GroupId, show: bool) -> Option<Action> {
    let old = g.groups.get(&id)?;
    (old.hidden == show).then(|| {
        let mut new = old.clone();
        new.hidden = !show;
        Action::SetGroup {
            old: old.clone(),
            new,
        }
    })
}

/// The Outliner's lock on a group. One undo step.
pub fn lock_group_action(g: &Graph, id: GroupId, lock: bool) -> Option<Action> {
    let old = g.groups.get(&id)?;
    (old.locked != lock).then(|| {
        let mut new = old.clone();
        new.locked = lock;
        Action::SetGroup {
            old: old.clone(),
            new,
        }
    })
}

/// The Outliner's lock on a node. One undo step.
pub fn lock_node_action(g: &Graph, n: NodeId, lock: bool) -> Option<Action> {
    let old = g.nodes.get(&n)?.locked;
    (old != lock).then_some(Action::SetLocked {
        node: n,
        old,
        new: lock,
    })
}

/// The node the viewport shows while group `id` is soloed: its result's node.
pub fn solo_node_of(g: &Graph, id: GroupId) -> Option<NodeId> {
    g.groups.get(&id)?.exit.map(|p| p.node)
}

/// Solo `node` in the viewport, or stop when it is soloed already (view state, not saved).
impl Core {
    pub(crate) fn toggle_solo(&mut self, node: NodeId) {
        self.solo = if self.solo == Some(node) {
            None
        } else {
            Some(node)
        };
        self.cook_rev += 1;
    }
}

/// The Outliner's solo on a group: the viewport shows only the group's result.
pub(crate) fn solo_group(core: &mut Core, id: GroupId) {
    match solo_node_of(core.graph(), id) {
        Some(n) => core.toggle_solo(n),
        None => {
            core.status = "This group has no result to show yet. Right-click it and choose \
                           Set result…"
                .into()
        }
    }
}

/// Select group `id` and bring it into view on the canvas, going up a level when it is not
/// shown at the current one.
pub(crate) fn select_and_frame(core: &mut Core, cv: &mut CanvasView, id: GroupId) {
    let g = core.graph();
    let Some(grp) = g.groups.get(&id) else {
        return;
    };
    if groups_ui::group_rep(g, cv.view, id) == Rep::Hidden {
        cv.enter(g, grp.parent);
    }
    let size = crate::groups_ui::NODE_GUESS;
    let at = |p: [f32; 2]| egui::Rect::from_min_size(egui::pos2(p[0], p[1]), size);
    let r = match groups_ui::group_rep(g, cv.view, id) {
        Rep::Collapsed(c) => g.groups.get(&c).map(|x| at(x.pos)),
        _ => cv.frames.get(&id).copied().or_else(|| {
            let r = g
                .group_nodes(id)
                .iter()
                .filter_map(|n| g.nodes.get(n))
                .map(|n| at(n.pos))
                .fold(egui::Rect::NOTHING, |a, b| a.union(b));
            r.is_positive().then_some(r)
        }),
    };
    if let Some(r) = r.or_else(|| cv.rects.get(&Item::Group(id)).copied()) {
        cv.look_at = Some(r);
    }
    cv.selected_group = Some(id);
    core.selected = None;
}

/// Select node `n` and bring it into view, looking inside its group when it is not shown as
/// a node at the current level.
pub(crate) fn select_node_and_frame(core: &mut Core, cv: &mut CanvasView, n: NodeId) {
    let g = core.graph();
    let Some(node) = g.nodes.get(&n) else {
        return;
    };
    if groups_ui::node_rep(g, cv.view, n) != Rep::Node(n) {
        cv.enter(g, g.group_of(n));
    }
    cv.look_at = Some(egui::Rect::from_min_size(
        egui::pos2(node.pos[0], node.pos[1]),
        crate::groups_ui::NODE_GUESS,
    ));
    cv.selected_group = None;
    core.selected = Some(n);
}

/// The Outliner (Advanced, View ▸ Outliner): every group and node as a tree. A group shows
/// its colour, name, collapse toggle, mask and a switch that bypasses all its nodes; every
/// group and node row has show, solo and lock toggles. Under a Path are its named paths, and
/// under a Paint Mask its painted layer; clicking one selects it, ready to edit.
pub(crate) fn outliner(app: &mut TirApp, ui: &mut Ui) {
    if !app.core.mode.advanced() {
        // Left in another mode, it is not waiting open when Advanced comes back.
        app.show_outliner = false;
        return;
    }
    if !app.show_outliner {
        return;
    }
    let (min, max) = crate::panels::side_limits(ui, 160.0, 0.18);
    egui::Panel::left("outliner")
        .resizable(true)
        .default_size(240.0)
        .min_size(min)
        .max_size(max)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.heading("Outliner");
                if crate::panels::small_button(ui, true, "×", "Close the Outliner")
                    .on_hover_text("Close the Outliner (View > Outliner opens it again)")
                    .clicked()
                {
                    app.show_outliner = false;
                }
            });
            // The tree changes only when the project does (an edit, undo or a new project).
            let key = (app.core.load_count, app.core.revision);
            let rows = match &app.canvas.outliner_cache {
                Some((k, rows)) if *k == key => rows.clone(),
                _ => {
                    let rows = outliner_rows(app.core.graph());
                    app.canvas.outliner_cache = Some((key, rows.clone()));
                    rows
                }
            };
            if app.core.graph().groups.is_empty() {
                ui.label(
                    egui::RichText::new(format!(
                        "No groups yet. Select nodes on the canvas and press {}G to group them.",
                        crate::platform::CMD
                    ))
                    .weak(),
                );
            }
            egui::ScrollArea::vertical().show(ui, |ui| {
                for (depth, row) in rows {
                    match row {
                        Row::Group(id) => outliner_row(app, ui, depth, id),
                        Row::Node(n) => outliner_node_row(app, ui, depth, n),
                        Row::Path { .. } | Row::Layer(_) => outliner_child_row(app, ui, depth, row),
                    }
                }
            });
        });
}

/// The Outliner's toggle labels: short words, since its default fonts have no eye or lock
/// symbol.
pub(super) const OUTLINER_SHOW: &str = "Show";
pub(super) const OUTLINER_SOLO: &str = "Solo";
pub(super) const OUTLINER_LOCK: &str = "Lock";
/// Every label the Outliner draws as a button symbol, to check against the fonts.
#[cfg(test)]
pub(super) const OUTLINER_SYMBOLS: [&str; 8] = [
    OUTLINER_SHOW,
    OUTLINER_SOLO,
    OUTLINER_LOCK,
    groups_ui::EXPAND,
    groups_ui::COLLAPSE,
    "×",
    "Mask",
    "Bypass",
];

/// The width one small button saying `text` takes in a row, with the gap before it.
fn button_width(ui: &Ui, text: &str) -> f32 {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let w = ui
        .painter()
        .layout_no_wrap(text.to_string(), font, egui::Color32::WHITE)
        .size()
        .x;
    w + 2.0 * ui.spacing().button_padding.x + ui.spacing().item_spacing.x
}

/// The width the Show, Solo and Lock toggles take at the end of a row.
pub(super) fn toggles_width(ui: &Ui) -> f32 {
    [OUTLINER_SHOW, OUTLINER_SOLO, OUTLINER_LOCK]
        .iter()
        .map(|t| button_width(ui, t))
        .sum()
}

/// A row's name, to click: cut short with "…" when the panel is too narrow for it and the
/// `reserve` points of buttons that follow it, so those are never pushed out of the panel.
/// The whole name is in the tooltip, before `help`.
pub(super) fn row_name(
    ui: &mut Ui,
    selected: bool,
    name: &str,
    reserve: f32,
    help: &str,
) -> egui::Response {
    let width = (ui.available_width() - reserve).max(40.0);
    ui.scope(|ui| {
        ui.set_max_width(width);
        ui.add(egui::Button::selectable(selected, name).truncate())
    })
    .inner
    .on_hover_text(format!("{name}. {help}"))
}

/// A small on/off button in an Outliner row, read out as a checkbox called `name`.
pub(super) fn toggle(
    ui: &mut Ui,
    enabled: bool,
    on: bool,
    symbol: &str,
    name: &str,
) -> egui::Response {
    let r = ui.add_enabled(enabled, egui::Button::selectable(on, symbol).small());
    let name = name.to_string();
    r.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, enabled, on, &name));
    r
}

/// The show, solo and lock toggles of a row. `shown` and `locked` are the row's state, `soloed`
/// whether the viewport shows only it. Returns which toggle was clicked.
pub(super) fn row_toggles(
    ui: &mut Ui,
    read_only: bool,
    name: &str,
    shown: bool,
    soloed: bool,
    locked: bool,
) -> Option<RowToggle> {
    let mut hit = None;
    let r = toggle(
        ui,
        !read_only,
        shown,
        OUTLINER_SHOW,
        &format!("Show {name}"),
    )
    .on_hover_text(if shown {
        "Shown. Click to hide it: it is left out of the terrain, as if bypassed."
    } else {
        "Hidden: left out of the terrain, as if bypassed. Click to show it again."
    });
    if r.clicked() {
        hit = Some(RowToggle::Show);
    }
    let r =
        toggle(ui, true, soloed, OUTLINER_SOLO, &format!("Solo {name}")).on_hover_text(if soloed {
            "The viewport shows only this. Click to show the whole terrain again."
        } else {
            "Show only this in the viewport"
        });
    if r.clicked() {
        hit = Some(RowToggle::Solo);
    }
    let r = toggle(
        ui,
        !read_only,
        locked,
        OUTLINER_LOCK,
        &format!("Lock {name}"),
    )
    .on_hover_text(if locked {
        "Locked: its settings, wires and place cannot be changed. Click to unlock."
    } else {
        "Lock it, so its settings, wires and place cannot be changed by accident"
    });
    if r.clicked() {
        hit = Some(RowToggle::Lock);
    }
    hit
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RowToggle {
    Show,
    Solo,
    Lock,
}

pub(super) fn outliner_node_row(app: &mut TirApp, ui: &mut Ui, depth: usize, n: NodeId) {
    let g = app.core.graph();
    let Some(node) = g.nodes.get(&n).cloned() else {
        return;
    };
    let name = format!("{} {}", node_label(&app.core, n), n.0);
    let read_only = app.core.replay.is_some();
    ui.horizontal(|ui| {
        ui.add_space(depth as f32 * 14.0 + 16.0);
        let reserve = toggles_width(ui);
        let r = row_name(
            ui,
            app.core.selected == Some(n),
            &name,
            reserve,
            "Click to select this node and show it on the canvas",
        );
        if r.clicked() {
            select_node_and_frame(&mut app.core, &mut app.canvas, n);
        }
        let soloed = app.core.solo == Some(n);
        match row_toggles(ui, read_only, &name, !node.bypass, soloed, node.locked) {
            Some(RowToggle::Show) => app.core.pending.push(Action::SetBypass {
                node: n,
                old: node.bypass,
                new: !node.bypass,
            }),
            Some(RowToggle::Solo) => app.core.toggle_solo(n),
            Some(RowToggle::Lock) => {
                if let Some(a) = lock_node_action(app.core.graph(), n, !node.locked) {
                    app.core.pending.push(a);
                }
            }
            None => {}
        }
    });
}

/// A path's or a painted layer's row, under its node: its colour, its name and what it holds.
/// It has no toggles of its own: its node's Show, Solo and Lock apply to it, and are noted on
/// the row when they leave it hidden or locked. Clicking it selects it, ready to edit (a locked
/// node's tools then say it is locked).
pub(super) fn outliner_child_row(app: &mut TirApp, ui: &mut Ui, depth: usize, row: Row) {
    let g = app.core.graph();
    let (n, label, colour, chosen, help) = match row {
        Row::Path { node, path } => (
            node,
            path_row_label(g, node, path),
            crate::path_ui::overlay_colour(g, node),
            app.core.selected == Some(node) && app.paths.active_for(node) == Some(path),
            "Click to select this path, ready to add or move its points with the Path tool",
        ),
        Row::Layer(node) => (
            node,
            layer_row_label(g, node),
            crate::paint_ui::overlay_colour(g, node),
            app.core.selected == Some(node),
            "Click to select this painted layer, ready to paint with the brush",
        ),
        Row::Group(_) | Row::Node(_) => return,
    };
    let Some(label) = label else {
        return;
    };
    let hidden = g.is_bypassed(n);
    let locked = g.is_locked(n);
    ui.horizontal(|ui| {
        ui.add_space(depth as f32 * 14.0 + 16.0);
        let (rect, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
        ui.painter()
            .rect_filled(rect, 2.0, crate::tool_ui::colour32(colour));
        let text = egui::RichText::new(&label);
        let r = ui.selectable_label(chosen, if hidden { text.weak() } else { text });
        let state = match (hidden, locked) {
            (true, true) => ", hidden and locked",
            (true, false) => ", hidden",
            (false, true) => ", locked",
            (false, false) => "",
        };
        let name = format!("{label}{state}");
        r.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, chosen, &name)
        });
        let r = r.on_hover_text(if locked {
            "Its node is locked: click to select it and look, and unlock the node to change it"
        } else {
            help
        });
        if r.clicked() && select_row(&mut app.core, &mut app.canvas, &mut app.paths, row) {
            app.force_cook = true;
        }
        for (on, word) in [(hidden, "hidden"), (locked, "locked")] {
            if on {
                ui.label(egui::RichText::new(word).small().weak());
            }
        }
    });
}

pub(super) fn outliner_row(app: &mut TirApp, ui: &mut Ui, depth: usize, id: GroupId) {
    let g = app.core.graph();
    let Some(grp) = g.groups.get(&id).cloned() else {
        return;
    };
    let name = group_name(g, id);
    let masked = masking_node(g, id).is_some();
    let bypassed = all_bypassed(g, id);
    let read_only = app.core.replay.is_some();
    ui.horizontal(|ui| {
        ui.add_space(depth as f32 * 14.0);
        let (rect, swatch) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
        ui.painter()
            .rect_filled(rect, 2.0, groups_ui::group_colour(&grp));
        swatch.on_hover_text("This group's frame colour");
        let (sym, verb) = if grp.collapsed {
            (groups_ui::EXPAND, "Expand")
        } else {
            (groups_ui::COLLAPSE, "Collapse")
        };
        if crate::panels::small_button(ui, !read_only, sym, &format!("{verb} {name}"))
            .on_hover_text(format!("{verb} this group on the canvas"))
            .clicked()
        {
            groups_ui::set_collapsed(&mut app.core, &app.canvas, id, !grp.collapsed);
        }
        let reserve = toggles_width(ui)
            + if masked {
                button_width(ui, "Mask")
            } else {
                0.0
            };
        let r = row_name(
            ui,
            app.canvas.selected_group == Some(id),
            &name,
            reserve,
            "Click to select it and show it on the canvas; double-click to look inside",
        );
        if r.double_clicked() {
            app.canvas.enter(app.core.graph(), Some(id));
        } else if r.clicked() {
            select_and_frame(&mut app.core, &mut app.canvas, id);
        }
        if masked
            && crate::panels::small_button(ui, true, "Mask", &format!("Show the mask of {name}"))
                .on_hover_text(
                    "This group is masked. Click to select it and see its mask on the terrain.",
                )
                .clicked()
        {
            select_and_frame(&mut app.core, &mut app.canvas, id);
            app.viewport.settings.overlay = tir_viewport::Overlay::Mask;
            app.viewport.dirty = true;
        }
        let r = ui.add_enabled(
            !read_only,
            egui::Button::selectable(bypassed, "Bypass").small(),
        );
        let label = format!("Bypass every node in {name}");
        r.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::Checkbox, !read_only, bypassed, &label)
        });
        let r = r.on_hover_text(if bypassed {
            "Every node in this group is bypassed. Click to turn them back on."
        } else {
            "Bypass every node in this group, to compare the land with and without it"
        });
        if r.clicked()
            && let Some(a) = bypass_all_action(&app.core.project.graph, id)
        {
            app.core.pending.push(a);
        }
        let g = app.core.graph();
        let soloed = app.core.solo.is_some() && app.core.solo == solo_node_of(g, id);
        match row_toggles(ui, read_only, &name, !grp.hidden, soloed, grp.locked) {
            Some(RowToggle::Show) => {
                if let Some(a) = show_group_action(g, id, grp.hidden) {
                    app.core.pending.push(a);
                }
            }
            Some(RowToggle::Solo) => solo_group(&mut app.core, id),
            Some(RowToggle::Lock) => {
                if let Some(a) = lock_group_action(g, id, !grp.locked) {
                    app.core.pending.push(a);
                }
            }
            None => {}
        }
    });
}

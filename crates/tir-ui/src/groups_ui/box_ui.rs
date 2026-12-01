//! A group on the canvas: its header, collapsed body with sliders, and right-click menu.

use super::*;

/// Give a symbol-only button a spoken name.
pub(super) fn named(r: egui::Response, name: &str) -> egui::Response {
    let name = name.to_string();
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, name.clone()));
    r
}

/// The schema of input `p` (what it accepts, whether it takes a Mask only).
pub(crate) fn input_schema(core: &Core, p: PinRef) -> Option<tir_core::PinSchema> {
    core.graph()
        .nodes
        .get(&p.node)
        .and_then(|n| core.registry.schema(&n.type_id))
        .and_then(|s| s.inputs.get(p.pin as usize))
        .cloned()
}

/// Name and kind of a pin on a node.
pub(crate) fn pin_info(core: &Core, p: PinRef, input: bool) -> (String, DataKind) {
    core.graph()
        .nodes
        .get(&p.node)
        .and_then(|n| core.registry.schema(&n.type_id))
        .and_then(|s| {
            if input { &s.inputs } else { &s.outputs }
                .get(p.pin as usize)
                .map(|x| (x.name.clone(), x.kind))
        })
        .unwrap_or(("?".into(), DataKind::Height))
}

/// Label and tooltip of a collapsed group's derived pin.
pub(crate) fn derived_pin_label(
    core: &Core,
    grp: &Group,
    p: PinRef,
    input: bool,
) -> (String, String) {
    let (pin, _) = pin_info(core, p, input);
    let node = node_label(core, p.node);
    if input && grp.entry == Some(p) {
        (
            "▶ Land in".into(),
            format!("Where the land underneath enters this group ({node} › {pin})."),
        )
    } else if input && crate::masks_ui::mask_pin(core.graph(), grp.id) == Some(p) {
        (
            "Mask".into(),
            "Where this group applies: white keeps its result, black keeps the land \
             underneath. Wire any mask here; a height also works: a Normalize goes in to scale it to 0–1."
                .into(),
        )
    } else if !input && grp.exit == Some(p) {
        (
            "Result ▶".into(),
            format!("This group's result ({node} › {pin})."),
        )
    } else {
        (
            format!("{node} › {pin}"),
            format!("Wired to {node} › {pin} inside this group."),
        )
    }
}

pub(super) fn set_group(core: &mut Core, new: Group) {
    if let Some(old) = core.project.graph.groups.get(&new.id).cloned()
        && old != new
    {
        core.pending.push(Action::SetGroup { old, new });
    }
}

pub(crate) fn set_collapsed(core: &mut Core, cv: &CanvasView, id: GroupId, collapsed: bool) {
    let Some(mut new) = core.project.graph.groups.get(&id).cloned() else {
        return;
    };
    new.collapsed = collapsed;
    if collapsed && let Some(f) = cv.frames.get(&id) {
        new.pos = [f.min.x, f.min.y];
    }
    set_group(core, new);
}

pub(super) fn commit_rename(core: &mut Core, id: GroupId, name: &str) {
    let name = name.trim();
    if name.is_empty() {
        core.status = "A group needs a name; it keeps its old one.".into();
        return;
    }
    if let Some(mut new) = core.project.graph.groups.get(&id).cloned() {
        new.name = name.into();
        set_group(core, new);
    }
}

/// The title bar of a collapsed box (`boxed`) or an expanded frame: collapse toggle, name
/// (double-click to look inside; Rename is in the right-click menu) and Open.
pub(crate) fn group_header(
    core: &mut Core,
    cv: &mut CanvasView,
    id: GroupId,
    boxed: bool,
    read_only: bool,
    ui: &mut Ui,
) {
    let Some(grp) = core.graph().groups.get(&id).cloned() else {
        return;
    };
    let mode = core.mode;
    #[cfg(feature = "film")]
    let item = if boxed {
        Item::Group(id)
    } else {
        Item::Header(id)
    };
    if !read_only {
        let (sym, name) = if boxed {
            (EXPAND, "Expand group")
        } else {
            (COLLAPSE, "Collapse group")
        };
        let r = named(ui.small_button(sym), name).on_hover_text(name);
        #[cfg(feature = "film")]
        crate::film::mark_part(ui, item, crate::film::Part::Collapse, r.rect);
        if r.clicked() {
            set_collapsed(core, cv, id, !boxed);
        }
    }
    let editing = mode.advanced() && !read_only;
    match cv.renaming.as_mut() {
        Some((rid, buf)) if *rid == id && editing => {
            let r = ui.add(
                egui::TextEdit::singleline(buf)
                    .desired_width(140.0)
                    .hint_text("Group name"),
            );
            r.request_focus();
            let (enter, escape) = ui.input(|i| {
                (
                    i.key_pressed(egui::Key::Enter),
                    i.key_pressed(egui::Key::Escape),
                )
            });
            if escape {
                cv.renaming = None;
            } else if enter || r.lost_focus() {
                let name = buf.clone();
                cv.renaming = None;
                commit_rename(core, id, &name);
            }
        }
        _ => {
            let r = ui
                .add(
                    egui::Label::new(egui::RichText::new(display_name(&grp)).strong())
                        .sense(egui::Sense::click()),
                )
                .on_hover_text(if editing {
                    "A group of nodes. Double-click to look inside; right-click to rename it \
                     and more."
                } else {
                    "A group of nodes. Double-click to look inside; right-click for more."
                });
            if r.clicked() {
                cv.selected_group = Some(id);
                core.selected = None;
            }
            if r.double_clicked() {
                cv.enter(core.graph(), Some(id));
            }
            // The name takes the right-click too, so it opens the group's menu itself.
            r.context_menu(|ui| group_menu(core, cv, id, read_only, ui));
        }
    }
    if grp.hidden {
        ui.label(egui::RichText::new("hidden").weak())
            .on_hover_text("Hidden in the Outliner: this group's nodes cook as if bypassed.");
    }
    if grp.locked {
        ui.label(egui::RichText::new("locked").weak())
            .on_hover_text("Locked in the Outliner: its nodes cannot be changed.");
    }
    let r = ui
        .small_button("Open")
        .on_hover_text("Look inside this group: show only its nodes");
    if r.clicked() {
        cv.enter(core.graph(), Some(id));
    }
    #[cfg(feature = "film")]
    crate::film::mark_part(ui, item, crate::film::Part::Title, ui.min_rect());
}

/// The body of a collapsed box: its result's thumbnail, size, and the promoted sliders whose
/// node is inside it.
pub(crate) fn group_body(core: &mut Core, cv: &mut CanvasView, id: GroupId, ui: &mut Ui) {
    let g = core.graph();
    let Some(grp) = g.groups.get(&id) else {
        return;
    };
    let members = g.group_nodes(id);
    let count = members.len();
    let thumb = grp.exit.and_then(|p| core.thumbs.get(&p.node)).cloned();
    let mut open = false;
    if let Some(t) = thumb {
        let r = ui
            .add(
                egui::Image::new(&t)
                    .fit_to_exact_size(egui::vec2(96.0, 96.0))
                    .sense(egui::Sense::click()),
            )
            .on_hover_text("This group's result. Double-click to look inside.");
        open |= r.double_clicked();
    }
    let r = ui
        .add(
            egui::Label::new(
                egui::RichText::new(if count == 1 {
                    "1 node".to_string()
                } else {
                    format!("{count} nodes")
                })
                .weak(),
            )
            .sense(egui::Sense::click()),
        )
        .on_hover_text("Double-click to look inside.");
    open |= r.double_clicked();
    if open {
        cv.enter(core.graph(), Some(id));
    }
    let promoted: Vec<tir_core::Promoted> = core
        .project
        .promoted
        .iter()
        .filter(|p| members.contains(&p.node))
        .cloned()
        .collect();
    if core.replay.is_some() {
        return;
    }
    for p in promoted {
        group_slider(core, &p, ui);
    }
}

/// One promoted slider on a collapsed box.
pub(super) fn group_slider(core: &mut Core, p: &tir_core::Promoted, ui: &mut Ui) {
    let registry = core.registry.clone();
    let Some(node) = core.project.graph.nodes.get(&p.node) else {
        return;
    };
    let Some(ps) = registry
        .schema(&node.type_id)
        .and_then(|s| s.param_schema(&p.param))
    else {
        return;
    };
    let mut v = ps.clamp(
        node.params
            .get(&p.param)
            .cloned()
            .unwrap_or_else(|| ps.default_value()),
    );
    let locked = core.project.graph.is_locked(p.node);
    ui.label(&p.label)
        .on_hover_text(if p.help.is_empty() { &ps.help } else { &p.help });
    let width = ui.available_width();
    let result = crate::sliders::unless_locked(ui, locked, core.mode, |ui| {
        crate::sliders::slider_widget(ui, ps, p, &mut v, width)
    });
    crate::sliders::commit_slider(core, p.node, ps, v, result);
}

/// Right-click menu of a group (box or frame title).
pub(crate) fn group_menu(
    core: &mut Core,
    cv: &mut CanvasView,
    id: GroupId,
    read_only: bool,
    ui: &mut Ui,
) {
    let Some(grp) = core.graph().groups.get(&id).cloned() else {
        return;
    };
    cv.selected_group = Some(id);
    if ui
        .button("Open group")
        .on_hover_text("Look inside this group: show only its nodes")
        .clicked()
    {
        cv.enter(core.graph(), Some(id));
        ui.close();
    }
    if !read_only {
        let label = if grp.collapsed { "Expand" } else { "Collapse" };
        if ui.button(label).clicked() {
            set_collapsed(core, cv, id, !grp.collapsed);
            ui.close();
        }
    }
    if !core.mode.advanced() || read_only {
        if !read_only {
            ui.label(egui::RichText::new(GROUPS_NEED_ADVANCED).weak());
        }
        return;
    }
    if ui
        .button("Rename")
        .on_hover_text("Type a new name in the group's title bar")
        .clicked()
    {
        cv.renaming = Some((id, grp.name.clone()));
        ui.close();
    }
    ui.menu_button("Colour", |ui| {
        for (name, rgb) in COLOURS {
            let c = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
            let mark = if grp.colour == rgb { "✔ " } else { "" };
            let r = ui.button(egui::RichText::new(format!("{mark}{name}")).color(c));
            if r.clicked() {
                let mut new = grp.clone();
                new.colour = rgb;
                set_group(core, new);
                ui.close();
            }
        }
    });
    ui.menu_button("Set entry…", |ui| {
        entry_menu(core, &grp, ui);
    })
    .response
    .on_hover_text(
        "Choose the input inside the group where the land underneath comes in. \
         Then wire your land into the group's ▶ Land in pin.",
    );
    crate::masks_ui::group_menu_items(core, cv, id, ui);
    ui.separator();
    if ui
        .add(egui::Button::new("Ungroup").shortcut_text(crate::shortcuts::keys::UNGROUP.text()))
        .on_hover_text("Remove the group; its nodes stay where they are")
        .clicked()
    {
        ungroup(core, id);
        ui.close();
    }
    if ui.button("Delete group and its nodes…").clicked() {
        cv.confirm_delete = Some(id);
        ui.close();
    }
}

/// Every land (Height) input on a node inside the group, to choose the entry from.
pub(super) fn entry_menu(core: &mut Core, grp: &Group, ui: &mut Ui) {
    let g = core.graph();
    let inside = g.group_nodes(grp.id);
    let mut choices: Vec<(PinRef, String)> = vec![];
    for &n in &inside {
        let Some(schema) = g
            .nodes
            .get(&n)
            .and_then(|node| core.registry.schema(&node.type_id))
        else {
            continue;
        };
        for (i, pin) in schema.inputs.iter().enumerate() {
            if pin.kind == DataKind::Height {
                choices.push((
                    PinRef {
                        node: n,
                        pin: i as u16,
                    },
                    format!("{} › {}", schema.label, pin.name),
                ));
            }
        }
    }
    if choices.is_empty() {
        ui.label("No node inside takes land in.");
        return;
    }
    for (pin, label) in choices {
        let mark = if grp.entry == Some(pin) { "✔ " } else { "" };
        if ui
            .button(format!("{mark}{label}"))
            .on_hover_text(
                "A wire from inside the group into this input is removed; a wire from \
                 outside is kept.",
            )
            .clicked()
        {
            let g = core.graph();
            let land = g
                .input_wire(pin)
                .map(|w| w.from)
                .filter(|from| !inside.contains(&from.node));
            match tir_core::groups::set_group_entry(g, grp.id, pin, land) {
                Ok(a) => core.pending.push(a),
                Err(e) => core.status = e,
            }
            ui.close();
        }
    }
}

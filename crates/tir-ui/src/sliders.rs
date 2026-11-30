//! Promoted sliders sorted into sections (FR-G7 / FR-L2) and the
//! Advanced-mode slider editor. Hovering a slider or a node's settings highlights the node on
//! the canvas; every change is an undoable action.

use crate::TirApp;
use egui::Ui;
use tir_core::{
    Graph, NodeId, NodeSchema, ParamKind, ParamSchema, ParamValue, Promoted, Registry, Section,
};

/// The section each slider is listed under, in list order.
pub(crate) fn sections_of(
    promoted: &[Promoted],
    graph: &Graph,
    registry: &Registry,
) -> Vec<Section> {
    promoted
        .iter()
        .map(|p| p.resolved_section(graph, registry))
        .collect()
}

/// The sliders with slider `i` swapped with its neighbour above (`up`) or below in the same
/// section; `None` at the end of its section.
pub(crate) fn moved(
    promoted: &[Promoted],
    sections: &[Section],
    i: usize,
    up: bool,
) -> Option<Vec<Promoted>> {
    let s = *sections.get(i)?;
    let j = if up {
        (0..i).rev().find(|&j| sections[j] == s)?
    } else {
        (i + 1..sections.len()).find(|&j| sections[j] == s)?
    };
    let mut v = promoted.to_vec();
    v.swap(i, j);
    Some(v)
}

/// A new slider for `ps` on `node`, over the parameter's whole range.
pub(crate) fn new_slider(node: NodeId, schema: &NodeSchema, ps: &ParamSchema) -> Promoted {
    let (min, max) = match ps.kind {
        ParamKind::Float { min, max, .. } => (min, max),
        ParamKind::Int { min, max, .. } => (min as f32, max as f32),
        ParamKind::Seed { .. } => (1.0, 9999.0),
        _ => (0.0, 1.0),
    };
    Promoted {
        node,
        param: ps.name.clone(),
        label: format!("{} {}", schema.label, ps.label),
        min,
        max,
        unit: ps.unit,
        help: ps.help.clone(),
        section: None,
    }
}

/// What the sliders panel says when it has none. Learning has no ⬆ button on a setting, so it
/// says where one can be made instead.
fn no_sliders_text(mode: crate::Mode) -> &'static str {
    if mode == crate::Mode::Learning {
        "No sliders yet. Switch to Standard mode (View > Mode) to make your own from any \
         setting with its ⬆ button."
    } else {
        "No sliders yet. Promote a parameter from the node panel with the ⬆ button."
    }
}

/// The promoted sliders: Pattern on top, then the Shape, Erosion, Water and Surface sections
/// (empty ones hidden). Returns the node under the pointer, for the canvas highlight.
pub(crate) fn promoted_sliders(app: &mut TirApp, ui: &mut Ui) -> Option<NodeId> {
    let promoted = app.core.project.promoted.clone();
    if promoted.is_empty() {
        ui.label(no_sliders_text(app.core.mode));
        return None;
    }
    let sections = sections_of(&promoted, &app.core.project.graph, &app.core.registry);
    let mut highlight = None;
    for s in Section::ALL {
        let rows: Vec<usize> = (0..promoted.len()).filter(|&i| sections[i] == s).collect();
        if rows.is_empty() {
            continue;
        }
        let mut show = |ui: &mut Ui| {
            for &i in &rows {
                slider_row(app, ui, &promoted, &sections, i, &mut highlight);
            }
        };
        if s == Section::Pattern {
            show(ui);
        } else {
            egui::CollapsingHeader::new(s.label())
                .id_salt(("slider-section", s))
                .default_open(true)
                .show(ui, show);
        }
    }
    highlight
}

fn slider_row(
    app: &mut TirApp,
    ui: &mut Ui,
    promoted: &[Promoted],
    sections: &[Section],
    i: usize,
    highlight: &mut Option<NodeId>,
) {
    let p = &promoted[i];
    // The registry is shared, so holding it lets the schema be borrowed while `app` changes.
    let registry = app.core.registry.clone();
    let Some(node) = app.core.project.graph.nodes.get(&p.node) else {
        return;
    };
    let Some(ps) = registry
        .schema(&node.type_id)
        .and_then(|s| s.param_schema(&p.param))
    else {
        return;
    };
    // Through the schema, so a whole number saved for a float parameter (`height = 1700`, as
    // Scene graphs write it) still gets its slider.
    let mut v = ps.clamp(
        node.params
            .get(&p.param)
            .cloned()
            .unwrap_or_else(|| ps.default_value()),
    );
    let help = if p.help.is_empty() {
        ps.help.as_str()
    } else {
        p.help.as_str()
    };
    let locked = app.core.project.graph.is_locked(p.node);
    let mode = app.core.mode;
    let edit_button = mode.advanced() && app.core.replay.is_none();
    ui.label(&p.label);
    let mut result = (false, false);
    ui.horizontal(|ui| {
        let tool_w = if edit_button {
            28.0 + ui.spacing().item_spacing.x
        } else {
            0.0
        };
        let width = ui.available_width() - tool_w;
        result = unless_locked(ui, locked, mode, |ui| {
            slider_widget(ui, ps, p, &mut v, width)
        });
        if edit_button {
            let r = crate::panels::small_button(ui, true, "✏", &format!("Edit slider {}", p.label))
                .on_hover_text("Edit this slider: its name, range, section and place in the list");
            slider_editor(
                app,
                &r,
                "row",
                ps.kind.clone(),
                p.clone(),
                Some((promoted, sections, i)),
            );
        }
    });
    // Learning is where the help line is read, so it is body size there; the other modes keep
    // it small to fit more sliders.
    let help = egui::RichText::new(help).weak();
    let r = ui.label(if mode == crate::Mode::Learning {
        help
    } else {
        help.small()
    });
    if r.hovered() || ui.rect_contains_pointer(r.rect.expand2(egui::vec2(0.0, 24.0))) {
        *highlight = Some(p.node);
    }
    commit_slider(&mut app.core, p.node, ps, v, result);
}

/// A value a slider reported becomes an undo step, and a finished drag, typed value or click
/// ends the step, so two separate drags of one slider are two undo steps (one path for the
/// Simple view, the Project tab and the sliders on a collapsed box).
pub(crate) fn commit_slider(
    core: &mut crate::Core,
    node: NodeId,
    ps: &ParamSchema,
    v: ParamValue,
    (changed, ended): (bool, bool),
) {
    if changed {
        crate::details::commit_param(core, node, ps, v);
    }
    if ended {
        core.project.history.seal();
    }
}

/// Draw `add` greyed out, with a tooltip saying why, when its node is `locked`: so dragging
/// a locked slider changes nothing and asks for nothing. Reports `add`'s (changed, ended).
pub(crate) fn unless_locked(
    ui: &mut Ui,
    locked: bool,
    mode: crate::Mode,
    add: impl FnOnce(&mut Ui) -> (bool, bool),
) -> (bool, bool) {
    let r = ui.add_enabled_ui(!locked, add);
    if locked {
        r.response
            .on_disabled_hover_text(crate::locked_message(mode));
    }
    if locked { (false, false) } else { r.inner }
}

/// The setting's schema with the promoted slider's own range, when that range is usable.
fn with_range(ps: &ParamSchema, p: &Promoted) -> ParamSchema {
    let mut ps = ps.clone();
    match &mut ps.kind {
        ParamKind::Float { min, max, .. } if p.min < p.max => (*min, *max) = (p.min, p.max),
        ParamKind::Int { min, max, .. } if p.min < p.max => {
            (*min, *max) = (p.min as i32, p.max as i32)
        }
        _ => {}
    }
    ps
}

/// The widget for one promoted slider, the node panel's own control with the slider's range:
/// typed units, Shift-fine drag, a seed button. Returns (changed, the edit is finished).
pub(crate) fn slider_widget(
    ui: &mut Ui,
    ps: &ParamSchema,
    p: &Promoted,
    v: &mut ParamValue,
    width: f32,
) -> (bool, bool) {
    let id = egui::Id::new(("slider", p.node, &p.param));
    let mut ranged = with_range(ps, p);
    // A screen reader (and anything finding the control by name) hears the slider's own label,
    // "Hill height", not the setting's "Height": the control is named after `label`.
    ranged.label.clone_from(&p.label);
    let before = v.clone();
    let changed = crate::param_row::param_control(ui, id, &ranged, v, true, width);
    let ended = crate::param_row::edit_ended(ui, id);
    if !changed {
        // A value outside a narrowed range is drawn at the end but left as it is until moved.
        *v = before;
    }
    (changed, ended)
}

/// The draft a slider editor works on while it is open.
#[derive(Clone)]
struct Draft {
    slider: Promoted,
    /// The list the draft was opened against; a change underneath (undo) restarts the draft.
    against: Vec<Promoted>,
}

/// The Advanced slider editor, a popover under `button`: name, range, section, and for an
/// existing slider its place in the list and removal. `existing` is the slider list, the
/// sections and the slider's index; `None` edits a slider that is not promoted yet.
pub(crate) fn slider_editor(
    app: &mut TirApp,
    button: &egui::Response,
    place: &str,
    kind: ParamKind,
    init: Promoted,
    existing: Option<(&[Promoted], &[Section], usize)>,
) {
    let id = egui::Id::new(("slider-editor", place, init.node, init.param.clone()));
    let ctx = button.ctx.clone();
    if !button.clicked() && !egui::Popup::is_id_open(&ctx, id) {
        return;
    }
    let current = app.core.project.promoted.clone();
    if button.clicked() {
        ctx.data_mut(|d| {
            d.insert_temp(
                id,
                Draft {
                    slider: init.clone(),
                    against: current.clone(),
                },
            )
        });
    }
    // The section it is listed under when none is chosen.
    let derived = Promoted {
        section: None,
        ..init.clone()
    }
    .resolved_section(&app.core.project.graph, &app.core.registry);
    egui::Popup::from_toggle_button_response(button)
        .id(id)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_min_width(260.0);
            let mut draft = ui
                .data(|d| d.get_temp::<Draft>(id))
                .filter(|d| d.against == current)
                .unwrap_or(Draft {
                    slider: init.clone(),
                    against: current.clone(),
                });
            ui.label(
                egui::RichText::new(if existing.is_some() {
                    "Edit slider"
                } else {
                    "New slider"
                })
                .strong(),
            );
            ui.horizontal(|ui| {
                ui.label("Name");
                ui.text_edit_singleline(&mut draft.slider.label)
                    .on_hover_text("What the slider is called in the sliders panel");
            });
            let ranged = match kind {
                ParamKind::Float { min, max, .. } => Some((min, max)),
                ParamKind::Int { min, max, .. } => Some((min as f32, max as f32)),
                _ => None,
            };
            if let Some((lo, hi)) = ranged {
                let suffix = draft.slider.unit.suffix();
                ui.horizontal(|ui| {
                    ui.label("Lowest");
                    ui.add(
                        egui::DragValue::new(&mut draft.slider.min)
                            .range(lo..=hi)
                            .suffix(suffix),
                    )
                    .on_hover_text("The value at the slider's left end");
                    ui.label("Highest");
                    ui.add(
                        egui::DragValue::new(&mut draft.slider.max)
                            .range(lo..=hi)
                            .suffix(suffix),
                    )
                    .on_hover_text("The value at the slider's right end");
                });
                if ui
                    .small_button("Whole range")
                    .on_hover_text("Let the slider reach everything this setting allows")
                    .clicked()
                {
                    draft.slider.min = lo;
                    draft.slider.max = hi;
                }
            }
            ui.label("Section");
            ui.horizontal_wrapped(|ui| {
                if ui
                    .selectable_label(
                        draft.slider.section.is_none(),
                        format!("Automatic ({})", derived.label()),
                    )
                    .on_hover_text("Listed where the node it changes belongs")
                    .clicked()
                {
                    draft.slider.section = None;
                }
                for s in Section::ALL {
                    if ui
                        .selectable_label(draft.slider.section == Some(s), s.label())
                        .clicked()
                    {
                        draft.slider.section = Some(s);
                    }
                }
            });
            let valid = !draft.slider.label.trim().is_empty()
                && (ranged.is_none() || draft.slider.min < draft.slider.max);
            if !valid {
                ui.colored_label(
                    crate::theme::ERROR,
                    "Give the slider a name, and make Lowest smaller than Highest.",
                );
            }
            ui.separator();
            let mut close = false;
            match existing {
                Some((list, sections, i)) => {
                    ui.horizontal(|ui| {
                        let up = moved(list, sections, i, true);
                        let down = moved(list, sections, i, false);
                        if ui
                            .add_enabled(up.is_some(), egui::Button::new("Move up"))
                            .on_hover_text("One place up in its section")
                            .clicked()
                            && let Some(v) = up
                        {
                            app.core.set_promoted(v);
                            close = true;
                        }
                        if ui
                            .add_enabled(down.is_some(), egui::Button::new("Move down"))
                            .on_hover_text("One place down in its section")
                            .clicked()
                            && let Some(v) = down
                        {
                            app.core.set_promoted(v);
                            close = true;
                        }
                        if ui
                            .button("Remove slider")
                            .on_hover_text(
                                "Take it out of the sliders panel; the setting keeps its value",
                            )
                            .clicked()
                        {
                            let mut v = list.to_vec();
                            v.remove(i);
                            app.core.set_promoted(v);
                            close = true;
                        }
                    });
                    ui.horizontal(|ui| {
                        if ui.add_enabled(valid, egui::Button::new("Apply")).clicked() {
                            let mut v = list.to_vec();
                            v[i] = tidy(draft.slider.clone());
                            app.core.set_promoted(v);
                            close = true;
                        }
                        if ui.button("Cancel").clicked() {
                            close = true;
                        }
                    });
                }
                None => {
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(valid, egui::Button::new("Add slider"))
                            .clicked()
                        {
                            let mut v = current.clone();
                            v.push(tidy(draft.slider.clone()));
                            app.core.set_promoted(v);
                            close = true;
                        }
                        if ui.button("Cancel").clicked() {
                            close = true;
                        }
                    });
                }
            }
            if close {
                ui.data_mut(|d| d.remove::<Draft>(id));
                egui::Popup::close_id(ui.ctx(), id);
            } else {
                ui.data_mut(|d| d.insert_temp(id, draft));
            }
        });
}

/// Trim the name before it is saved.
fn tidy(mut p: Promoted) -> Promoted {
    p.label = p.label.trim().to_string();
    p
}

#[cfg(test)]
mod tests {
    use super::*;
    use tir_core::Unit;

    fn slider(param: &str) -> Promoted {
        Promoted {
            node: NodeId(1),
            param: param.into(),
            label: param.into(),
            min: 0.0,
            max: 1.0,
            unit: Unit::None,
            help: String::new(),
            section: None,
        }
    }

    fn ps_of(kind: ParamKind) -> ParamSchema {
        ParamSchema {
            name: "amount".into(),
            label: "Amount".into(),
            help: String::new(),
            unit: Unit::None,
            kind,
            display_only: false,
            key: false,
            advanced: false,
            group: None,
            slider: None,
            when: None,
        }
    }

    /// Draw `slider_widget` for `v` in a headless frame; returns (changed, value afterwards).
    fn draw(ps: &ParamSchema, p: &Promoted, mut v: ParamValue) -> (bool, ParamValue) {
        let ctx = egui::Context::default();
        let mut changed = false;
        for _ in 0..3 {
            let mut out = ctx.run_ui(Default::default(), |ui| {
                changed |= slider_widget(ui, ps, p, &mut v, 240.0).0;
            });
            out.textures_delta.clear();
        }
        (changed, v)
    }

    #[test]
    fn a_locked_slider_is_greyed_out_and_cannot_change() {
        let p = Promoted {
            min: 0.0,
            max: 1.0,
            ..slider("amount")
        };
        let kind = ParamKind::Float {
            min: 0.0,
            max: 1.0,
            default: 0.5,
            log: false,
        };
        // Press near the slider's left end and let go; (changed, value afterwards).
        let press = |locked: bool| {
            let ctx = egui::Context::default();
            let mut v = ParamValue::Float(0.5);
            let mut changed = false;
            let mut rect = egui::Rect::NOTHING;
            let mut events = vec![];
            for i in 0..6 {
                let input = egui::RawInput {
                    time: Some(i as f64 * 0.1),
                    events: std::mem::take(&mut events),
                    ..Default::default()
                };
                let mut out = ctx.run_ui(input, |ui| {
                    let r = ui.horizontal(|ui| {
                        changed |= unless_locked(ui, locked, crate::Mode::Advanced, |ui| {
                            slider_widget(ui, &ps_of(kind.clone()), &p, &mut v, 240.0)
                        })
                        .0;
                    });
                    rect = r.response.rect;
                });
                out.textures_delta.clear();
                let at = rect.left_center() + egui::vec2(4.0, 0.0);
                events = match i {
                    0 => vec![egui::Event::PointerMoved(at)],
                    1 | 2 => vec![egui::Event::PointerButton {
                        pos: at,
                        button: egui::PointerButton::Primary,
                        pressed: i == 1,
                        modifiers: Default::default(),
                    }],
                    _ => vec![],
                };
            }
            (changed, v)
        };
        let (changed, v) = press(false);
        assert!(
            changed && v != ParamValue::Float(0.5),
            "unlocked, the press moves it"
        );
        assert_eq!(
            press(true),
            (false, ParamValue::Float(0.5)),
            "locked: nothing"
        );
    }

    #[test]
    fn hovering_a_locked_slider_says_why() {
        let p = slider("amount");
        let kind = ParamKind::Bool { default: false };
        let ctx = egui::Context::default();
        let mut v = ParamValue::Bool(false);
        let mut rect = egui::Rect::NOTHING;
        let mut text = String::new();
        for i in 0..20 {
            let events = if i == 1 {
                vec![egui::Event::PointerMoved(rect.center())]
            } else {
                vec![]
            };
            let input = egui::RawInput {
                time: Some(i as f64 * 0.1),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                let r = ui.scope(|ui| {
                    unless_locked(ui, true, crate::Mode::Standard, |ui| {
                        slider_widget(ui, &ps_of(kind.clone()), &p, &mut v, 240.0)
                    });
                });
                rect = r.response.rect;
            });
            out.textures_delta.clear();
            text = out
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n");
        }
        assert!(text.contains(crate::LOCKED_ELSEWHERE), "{text}");
    }

    #[test]
    fn a_slider_and_its_number_box_are_named_after_the_slider() {
        let ps = ps_of(ParamKind::Float {
            min: 0.0,
            max: 1.0,
            default: 0.5,
            log: false,
        });
        let mut p = slider("amount");
        p.label = "Hill height".into();
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut v = ParamValue::Float(0.5);
        let mut out = ctx.run_ui(Default::default(), |ui| {
            slider_widget(ui, &ps, &p, &mut v, 240.0);
        });
        out.textures_delta.clear();
        let update = out.platform_output.accesskit_update.expect("a tree");
        let named = |role| {
            update
                .nodes
                .iter()
                .filter(|(_, n)| n.role() == role)
                .map(|(_, n)| n.label().map(str::to_owned))
                .collect::<Vec<_>>()
        };
        use egui::accesskit::Role;
        assert_eq!(named(Role::Slider), vec![Some("Hill height".into())]);
        assert_eq!(named(Role::SpinButton), vec![Some("Hill height".into())]);
    }

    #[test]
    fn a_value_outside_a_narrowed_range_survives_drawing() {
        let reg = tir_nodes::shared_registry();
        let ps = reg
            .schema("erosion")
            .unwrap()
            .param_schema("age")
            .unwrap()
            .clone();
        let mut p = slider("age");
        (p.min, p.max) = (1000.0, 2000.0);
        for v in [5000.0, 10.0] {
            let (changed, after) = draw(&ps, &p, ParamValue::Float(v));
            assert!(!changed, "{v}: drawing alone must not change it");
            assert_eq!(after, ParamValue::Float(v));
        }
        let int = ParamKind::Int {
            min: 0,
            max: 100,
            default: 5,
        };
        (p.min, p.max) = (10.0, 20.0);
        let (changed, after) = draw(&ps_of(int), &p, ParamValue::Int(50));
        assert!(!changed);
        assert_eq!(after, ParamValue::Int(50));
    }

    #[test]
    fn two_drags_of_one_slider_are_two_undo_steps() {
        let reg = tir_nodes::shared_registry();
        let ps = reg
            .schema("erosion")
            .unwrap()
            .param_schema("age")
            .unwrap()
            .clone();
        let mut project = tir_project::Project::new("t");
        let node = project.graph.add_node(
            "erosion",
            reg.schema("erosion").unwrap().default_params(),
            [0.0, 0.0],
        );
        let mut core = crate::Core::new(
            tir_project::Project::new("t"),
            reg.clone(),
            crate::Mode::Standard,
        );
        core.load_project(project);
        let start = core.project.history.undo_depth();
        // Two drags: values arrive while dragging, the release reports the edit finished.
        for drag in [[1000.0, 1100.0], [2000.0, 2100.0]] {
            for (k, v) in drag.iter().enumerate() {
                commit_slider(&mut core, node, &ps, ParamValue::Float(*v), (true, k == 1));
            }
        }
        assert_eq!(core.project.history.undo_depth(), start + 2);
        core.undo();
        assert_eq!(
            core.project.graph.nodes[&node].params["age"],
            ParamValue::Float(1100.0),
            "undo goes back one drag, not both"
        );
    }

    #[test]
    fn the_empty_sliders_panel_never_points_at_a_button_the_mode_hides() {
        use crate::Mode;
        // Learning has no ⬆ on a setting: it is told where to get one.
        assert!(no_sliders_text(Mode::Learning).contains("Standard mode"));
        for m in [Mode::Standard, Mode::Advanced] {
            assert!(no_sliders_text(m).contains("⬆ button"), "{m:?}");
            assert!(!no_sliders_text(m).contains("Switch to"), "{m:?}");
        }
    }

    #[test]
    fn moving_stays_within_the_section() {
        use Section::*;
        let list: Vec<Promoted> = ["seed", "a", "b", "c", "d"].map(slider).to_vec();
        let sections = [Pattern, Shape, Erosion, Shape, Erosion];
        let names = |v: Vec<Promoted>| v.into_iter().map(|p| p.param).collect::<Vec<_>>();
        // "c" (Shape) moves up past "b" (Erosion) to swap with "a".
        assert_eq!(
            names(moved(&list, &sections, 3, true).unwrap()),
            ["seed", "c", "b", "a", "d"]
        );
        assert_eq!(
            names(moved(&list, &sections, 2, false).unwrap()),
            ["seed", "a", "d", "c", "b"]
        );
        assert!(moved(&list, &sections, 1, true).is_none(), "top of Shape");
        assert!(
            moved(&list, &sections, 4, false).is_none(),
            "end of Erosion"
        );
        assert!(moved(&list, &sections, 0, true).is_none());
    }

    #[test]
    fn a_new_slider_spans_the_parameter_range_and_derives_its_section() {
        let reg = tir_nodes::shared_registry();
        let schema = reg.schema("erosion").unwrap().clone();
        let ps = schema.param_schema("age").unwrap().clone();
        let p = new_slider(NodeId(7), &schema, &ps);
        let ParamKind::Float { min, max, .. } = ps.kind else {
            panic!("age is a float");
        };
        assert_eq!((p.min, p.max, p.unit), (min, max, ps.unit));
        assert_eq!(p.section, None);
        assert!(p.label.starts_with(&schema.label));
    }
}

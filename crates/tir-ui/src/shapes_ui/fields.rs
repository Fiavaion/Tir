//! The selected shape's settings in the details panel, under the Shapes node's list: sliders
//! and choices drawn with the panel's own controls, each change one undo step.

use super::*;
use crate::TirApp;
use egui::{Id, RichText, Ui};
use tir_core::shapes::MAX_EDGE_M;
use tir_core::{ParamSchema, Unit};

/// The fields of `s` the panel shows, as settings: kind, mode, where it is east and north
/// (within the map `extent`), width, length, height, turn, edge, the kind's form (when it has
/// one), foot level (when the mode stands on it), irregularity and seed.
pub(crate) fn shape_fields(s: &Shape, extent: tir_core::Extent) -> Vec<(ParamSchema, ParamValue)> {
    let kinds: Vec<&str> = ShapeKind::ALL.iter().map(|k| k.label()).collect();
    let modes: Vec<&str> = ShapeMode::ALL.iter().map(|m| m.label()).collect();
    let m = |name: &str, label: &str, help: &str, lo: f32, hi: f32| {
        ParamSchema::float(name, label, help, Unit::Metres, lo, hi, lo.max(0.0))
    };
    // Where the centre is: anywhere on the map.
    let at = |name: &str, label: &str, help: &str, axis: usize| {
        let lo = extent.origin_m[axis];
        let hi = lo + extent.size_m[axis];
        ParamSchema::float(name, label, help, Unit::Metres, lo, hi, 0.5 * (lo + hi))
    };
    let mut out = vec![
        (
            ParamSchema::enumeration("kind", "Kind", "What the shape is.", &kinds, 0),
            ParamValue::Enum(s.kind.label().into()),
        ),
        (
            ParamSchema::enumeration(
                "mode",
                "Meets the ground",
                "How the shape meets the ground under it: added to it, raising it, lowering it or flattening it to the shape.",
                &modes,
                0,
            ),
            ParamValue::Enum(s.mode.label().into()),
        ),
        (
            at(
                "east_m",
                "East",
                "Where the shape's centre is from west to east on the map.",
                0,
            ),
            ParamValue::Float(s.pos[0]),
        ),
        (
            at(
                "north_m",
                "North",
                "Where the shape's centre is from south to north on the map.",
                1,
            ),
            ParamValue::Float(s.pos[1]),
        ),
        (
            m(
                "width_m",
                "Width",
                "How wide the shape is, across its length.",
                MIN_SIZE_M,
                MAX_SIZE_M,
            )
            .log(),
            ParamValue::Float(s.width_m),
        ),
        (
            m(
                "length_m",
                "Length",
                "How long the shape is, along the way it points.",
                MIN_SIZE_M,
                MAX_SIZE_M,
            )
            .log(),
            ParamValue::Float(s.length_m),
        ),
        (
            m(
                "height_m",
                "Height",
                "How high the shape rises; below zero it digs in.",
                MIN_HEIGHT_M,
                MAX_HEIGHT_M,
            ),
            ParamValue::Float(s.height_m),
        ),
        (
            ParamSchema::float(
                "turn_deg",
                "Turn",
                "Which way the shape's length points: 0° is north, turning clockwise.",
                Unit::Degrees,
                0.0,
                360.0,
                0.0,
            ),
            ParamValue::Float(s.turn_deg),
        ),
        (
            m(
                "edge_m",
                "Soft edge",
                "How gently the shape's edge blends into the ground.",
                0.0,
                MAX_EDGE_M,
            ),
            ParamValue::Float(s.edge_m),
        ),
    ];
    if let Some(label) = s.kind.form_label() {
        out.push((
            ParamSchema::float(
                "form",
                label,
                "Changes the shape's form, in the way its name says.",
                Unit::Ratio,
                0.0,
                1.0,
                0.0,
            ),
            ParamValue::Float(s.form),
        ));
    }
    if s.mode.uses_foot() {
        out.push((
            m(
                "foot_m",
                "Foot level",
                "The height the shape stands on; it follows the ground when the shape is moved.",
                MIN_FOOT_M,
                MAX_FOOT_M,
            )
            .slider(-5_000.0, 9_000.0),
            ParamValue::Float(s.foot_m),
        ));
    }
    out.push((
        ParamSchema::float(
            "irregularity",
            "Irregularity",
            "How far the outline wanders and the surface roughens, so the shape looks less made.",
            Unit::Ratio,
            0.0,
            1.0,
            0.0,
        ),
        ParamValue::Float(s.irregularity),
    ));
    out.push((
        ParamSchema::seed_with(
            "seed",
            "Changes the shape's irregular pattern without changing its character.",
            1,
        ),
        ParamValue::Int(s.seed as i32),
    ));
    out
}

/// `s` with field `name` (one of [`shape_fields`]) set to `v`.
pub(crate) fn with_field(s: &Shape, name: &str, v: &ParamValue) -> Shape {
    let mut out = *s;
    let f = v.as_f32();
    match (name, v) {
        ("kind", ParamValue::Enum(t)) => {
            if let Some(k) = ShapeKind::ALL.into_iter().find(|k| k.label() == t) {
                out.kind = k;
            }
        }
        ("mode", ParamValue::Enum(t)) => {
            if let Some(m) = ShapeMode::ALL.into_iter().find(|m| m.label() == t) {
                out.mode = m;
            }
        }
        ("seed", ParamValue::Int(i)) => out.seed = *i as u32,
        ("east_m", _) => out.pos[0] = f,
        ("north_m", _) => out.pos[1] = f,
        ("width_m", _) => out.width_m = f,
        ("length_m", _) => out.length_m = f,
        ("height_m", _) => out.height_m = f,
        ("turn_deg", _) => out.turn_deg = f,
        ("edge_m", _) => out.edge_m = f,
        ("form", _) => out.form = f,
        ("foot_m", _) => out.foot_m = f,
        ("irregularity", _) => out.irregularity = f,
        _ => {}
    }
    out
}

/// The shape the panel shows for `node`: the one selected in the viewport, else the only one.
pub(crate) fn shown_shape(state: &ShapeState, core: &Core, node: NodeId) -> Option<usize> {
    state
        .selected_of(core, node)
        .or_else(|| (shapes_of(&core.project.graph, node).len() == 1).then_some(0))
}

/// Under the Shapes list in the details panel: which shape, and its settings. `read_only`
/// greys them (Replay, a locked or frozen node).
pub(crate) fn details_rows(app: &mut TirApp, ui: &mut Ui, node: NodeId, read_only: bool) {
    add_button(app, ui, node, read_only);
    let list = shapes_of(&app.core.project.graph, node);
    if list.is_empty() {
        return;
    }
    let Some(i) = shown_shape(&app.shapes, &app.core, node) else {
        ui.label(
            RichText::new("Click a shape in the viewport, or choose one here, to change it.")
                .weak(),
        );
        shape_picker(app, ui, node, &list, None);
        return;
    };
    shape_picker(app, ui, node, &list, Some(i));
    let Some(s) = list.0.get(i).copied() else {
        return;
    };
    let name_w = (ui.available_width() * 0.36).clamp(72.0, 150.0);
    let mut new = None;
    let mut ended = false;
    for (ps, mut v) in shape_fields(&s, app.core.project.meta.extent) {
        let id = Id::new(("shape-field", node, i, ps.name.as_str()));
        ui.horizontal(|ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(name_w, ui.spacing().interact_size.y),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.set_min_width(name_w);
                    ui.add(egui::Label::new(&ps.label).truncate())
                        .on_hover_text(&ps.help);
                },
            );
            let width = ui.available_width();
            if crate::param_row::param_control(ui, id, &ps, &mut v, !read_only, width) {
                new = Some(with_field(&s, &ps.name, &v));
            }
        });
        ended |= crate::param_row::edit_ended(ui, id);
    }
    if let Some(n) = new {
        edit(
            &mut app.core,
            node,
            with_shape_set(&list, i, n),
            app.shapes.number_drag,
        );
        app.shapes.number_drag = true;
    }
    // A typed value, a released drag or a click is finished: the next edit is its own step.
    if ended {
        app.core.project.history.seal();
        app.shapes.number_drag = false;
    }
}

/// "Add shape": a shape of the toolbar's kind at the map's centre, standing on the cooked
/// ground there (0 m before anything is cooked), as one undo step, selected. The way to add
/// one without a pointer.
fn add_button(app: &mut TirApp, ui: &mut Ui, node: NodeId, read_only: bool) {
    let kind = app.shapes.kind;
    let clicked = ui
        .add_enabled(!read_only, egui::Button::new("Add shape"))
        .on_hover_text(format!(
            "Add a {} at the centre of the map. Clicking the terrain in the viewport adds one where you click.",
            kind.id()
        ))
        .clicked();
    if !clicked {
        return;
    }
    let extent = app.core.project.meta.extent;
    let centre = [
        extent.origin_m[0] + 0.5 * extent.size_m[0],
        extent.origin_m[1] + 0.5 * extent.size_m[1],
    ];
    let foot = app
        .result
        .as_ref()
        .and_then(|v| v.first())
        .and_then(|v| v.field())
        .map_or(0.0, |f| ground_at(f, centre));
    let list = shapes_of(&app.core.project.graph, node);
    let (new, i) = with_shape_added(&list, kind, centre, foot, new_shape_size(extent));
    // A slider's step still open is finished first.
    app.core.project.history.seal();
    app.shapes.number_drag = false;
    if commit(&mut app.core, node, "Add shape", new) {
        app.shapes.select(&app.core, node, i);
    }
}

/// Which of the node's shapes the panel shows.
fn shape_picker(app: &mut TirApp, ui: &mut Ui, node: NodeId, list: &ShapeList, i: Option<usize>) {
    let name = |j: usize| {
        list.0
            .get(j)
            .map_or(String::new(), |s| format!("{} {}", s.kind.label(), j + 1))
    };
    let mut chosen = None;
    ui.horizontal(|ui| {
        ui.label(RichText::new("Shape").strong());
        egui::ComboBox::from_id_salt(("shape-picker", node))
            .selected_text(i.map_or("None".into(), name))
            .show_ui(ui, |ui| {
                for j in 0..list.len() {
                    if ui.selectable_label(i == Some(j), name(j)).clicked() {
                        chosen = Some(j);
                    }
                }
            })
            .response
            .on_hover_text("The shape whose settings are shown below.");
    });
    if let Some(j) = chosen {
        app.shapes.select(&app.core, node, j);
    }
}

//! What each frame reply carries besides the platform's reports (contract section 7): the
//! accessibility nodes, the texts drawn and the app's own facts (`state`), and the camera
//! requests `project` and `unproject`. Every rect is `[x0, y0, x1, y1]` and every point
//! `[x, y]`, in physical pixels.
//!
//! The canvas is drawn on egui-snarl's own layer, panned and zoomed; its accessibility bounds
//! leave that transform out (T-006), so the canvas's parts are marked where Tír draws them
//! ([`mark_part`], [`mark_title`], [`mark_pin`], called from `canvas.rs` and the group
//! header), already moved onto the screen by their layer's transform.

use super::{RUNNING, lock};
use crate::TirApp;
use crate::groups_ui::Item;
use crate::ui_shots::Shots;
use egui::{Pos2, Rect, Ui};
use serde_json::{Value, json};
use std::sync::Mutex;
use std::sync::atomic::Ordering;
use tir_core::DataKind;
use tir_viewport::glam::Vec3;

/// A part of a canvas node or group box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    Title,
    Thumbnail,
    View,
    Bypass,
    Output,
    Freeze,
    Lock,
    /// A group's collapse or expand button.
    Collapse,
}

impl Part {
    fn key(self) -> &'static str {
        match self {
            Part::Title => "title",
            Part::Thumbnail => "thumbnail",
            Part::View => "view",
            Part::Bypass => "bypass",
            Part::Output => "output",
            Part::Freeze => "freeze",
            Part::Lock => "lock",
            Part::Collapse => "collapse",
        }
    }
}

/// What the canvas drew this frame, in screen points.
enum Mark {
    Part(Item, Part, Rect),
    /// A node's title as drawn.
    Title(Item, String),
    /// A pin: its row (the pin is centred on it vertically), name and kind.
    Pin {
        item: Item,
        input: bool,
        index: usize,
        name: String,
        kind: DataKind,
        row: Rect,
    },
}

static MARKS: Mutex<Vec<Mark>> = Mutex::new(Vec::new());

fn on_screen(ui: &Ui, r: Rect) -> Rect {
    ui.ctx()
        .layer_transform_to_global(ui.layer_id())
        .map_or(r, |t| t * r)
}

fn mark(m: impl FnOnce() -> Mark) {
    if RUNNING.load(Ordering::SeqCst) {
        lock(&MARKS).push(m());
    }
}

/// `part` of canvas item `item` was drawn at `rect` in `ui`.
pub(crate) fn mark_part(ui: &Ui, item: Item, part: Part, rect: Rect) {
    mark(|| Mark::Part(item, part, on_screen(ui, rect)));
}

/// Node `item`'s title was drawn as `text` at `rect` in `ui`.
pub(crate) fn mark_title(ui: &Ui, item: Item, rect: Rect, text: String) {
    mark(|| Mark::Part(item, Part::Title, on_screen(ui, rect)));
    mark(|| Mark::Title(item, text));
}

/// Pin `index` of `item` (an input or an output) is drawn on the row `ui` lays out.
pub(crate) fn mark_pin(ui: &Ui, item: Item, input: bool, index: usize, name: &str, kind: DataKind) {
    mark(|| Mark::Pin {
        item,
        input,
        index,
        name: name.to_string(),
        kind,
        row: on_screen(ui, ui.max_rect()),
    });
}

/// Forget the last frame's marks (before each frame of the take).
pub(super) fn clear() {
    lock(&MARKS).clear();
}

fn px(p: Pos2, ppp: f32) -> Value {
    json!([p.x * ppp, p.y * ppp])
}

fn rect_px(r: Rect, ppp: f32) -> Value {
    json!([r.min.x * ppp, r.min.y * ppp, r.max.x * ppp, r.max.y * ppp])
}

/// Where the viewport was drawn last frame, in points.
fn viewport_rect(shots: &Shots) -> Option<Rect> {
    shots
        .ctx
        .data(|d| d.get_temp::<Rect>(egui::Id::new(crate::viewport_panel::VIEWPORT_RECT)))
}

/// The frame's `a11y`: every accessibility node.
pub(super) fn a11y(shots: &Shots) -> Value {
    let nodes: Vec<Value> = shots
        .a11y_nodes()
        .into_iter()
        .map(|a| {
            let n = a.node;
            let toggled = n.toggled().map(|t| match t {
                egui::accesskit::Toggled::True => json!(true),
                egui::accesskit::Toggled::False => json!(false),
                egui::accesskit::Toggled::Mixed => json!("mixed"),
            });
            json!({
                "id": a.id.0,
                "role": format!("{:?}", n.role()),
                "name": n.label(),
                // Its text value, else its number (a slider's).
                "value": n
                    .value()
                    .map(|v| json!(v))
                    .or_else(|| n.numeric_value().map(|v| json!(v)))
                    .unwrap_or(Value::Null),
                "toggled": toggled,
                "disabled": n.is_disabled(),
                // A node egui gives no finite bounds (none should) has none here.
                "rect": a
                    .rect
                    .filter(|b| [b.x0, b.y0, b.x1, b.y1].iter().all(|v| v.is_finite()))
                    .map(|b| json!([b.x0, b.y0, b.x1, b.y1])),
                "window": a.window,
            })
        })
        .collect();
    Value::Array(nodes)
}

/// The frame's `texts`: every text drawn.
pub(super) fn texts(shots: &Shots) -> Value {
    let ppp = shots.ppp;
    let screen = Rect::from_min_size(Pos2::ZERO, shots.size);
    let texts: Vec<Value> = shots
        .texts()
        .into_iter()
        .map(|(t, r, c)| {
            json!({
                "text": t,
                "rect": rect_px(r, ppp),
                // Clipped to the screen at most (a clip may be unbounded).
                "clip": rect_px(c.intersect(screen), ppp),
                "cut": crate::ui_shots::cut(r, c),
            })
        })
        .collect();
    Value::Array(texts)
}

/// The Modify step's check as last worked out: (revision, lesson, step, passes).
pub(super) type CheckCache = Option<(u64, usize, usize, bool)>;

/// The frame's `state`: the app's own facts the driver aims by.
pub(super) fn state(shots: &Shots, check: &mut CheckCache) -> Value {
    let app = &shots.app;
    let core = &app.core;
    let ppp = shots.ppp;
    let windows: Vec<&str> = shots
        .a11y_nodes()
        .into_iter()
        .filter(|a| a.parent.is_some() && a.node.role() == egui::accesskit::Role::Window)
        .filter_map(|a| a.window)
        .collect();
    let panels: Vec<&str> = [
        (app.assistant.open, "assistant"),
        (app.show_graph && app.show_outliner, "outliner"),
        (app.learn.visible, "lesson"),
        (app.build.open, "build"),
        (app.unreal.open, "unreal"),
        (app.materials.open, "material"),
        (app.show_keys, "keys"),
    ]
    .into_iter()
    .filter_map(|(on, name)| on.then_some(name))
    .collect();
    let e = core.project.meta.extent;
    json!({
        "mode": format!("{:?}", core.mode),
        "project": {"name": core.project.meta.name, "unsaved": core.is_dirty()},
        "view": if app.show_graph { "graph" } else { "simple" },
        "panels": panels,
        "windows": windows,
        "picker": app.picker.open,
        "cook": {
            "busy": app.io.is_some() || app.cooked_rev != core.cook_rev || app.cook_partial,
            "refining": app.cook_partial,
        },
        "status": core.status,
        "canvas": if app.show_graph { canvas(shots) } else { Value::Null },
        "extent": {"origin_m": e.origin_m, "size_m": e.size_m},
        "viewport": viewport(shots),
        "editing": editing(app, viewport_rect(shots), ppp),
        "lesson": lesson(app, check),
        "replay": core.replay.as_ref().map(|r| json!({"playing": r.playing, "step": r.pos})),
    })
}

/// `state.canvas`: the canvas's rect, its nodes with their parts and pins, its group boxes
/// and the path at the top when inside a group.
fn canvas(shots: &Shots) -> Value {
    let app = &shots.app;
    let (core, cv, ppp) = (&app.core, &app.canvas, shots.ppp);
    let Some((canvas_rect, offset, scale)) = cv.shown_at else {
        return Value::Null;
    };
    let marks = lock(&MARKS);
    // A graph rect (as the canvas keeps them) on the screen.
    let screen = |r: Rect| {
        let p = |q: Pos2| (q.to_vec2() * scale + offset).to_pos2();
        Rect::from_min_max(p(r.min), p(r.max))
    };
    let part = |item: Item, part: Part| {
        marks.iter().find_map(|m| match m {
            Mark::Part(i, p, r) if *i == item && *p == part => Some(*r),
            _ => None,
        })
    };
    let circles = shots.circles();
    let g = core.graph();
    let mut items: Vec<Item> = cv.sids.keys().copied().collect();
    items.sort();
    let mut nodes = vec![];
    let mut groups = vec![];
    for item in items {
        match item {
            Item::Node(id) => {
                let (Some(n), Some(r)) = (g.nodes.get(&id), cv.rects.get(&item)) else {
                    continue;
                };
                let r = screen(*r);
                let title = marks.iter().find_map(|m| match m {
                    Mark::Title(i, t) if *i == item => Some(t.clone()),
                    _ => None,
                });
                let mut parts = serde_json::Map::new();
                for p in [
                    Part::Title,
                    Part::Thumbnail,
                    Part::View,
                    Part::Bypass,
                    Part::Output,
                    Part::Freeze,
                    Part::Lock,
                ] {
                    if let Some(pr) = part(item, p) {
                        parts.insert(p.key().into(), rect_px(pr, ppp));
                    }
                }
                let pins: Vec<Value> = marks
                    .iter()
                    .filter_map(|m| match m {
                        Mark::Pin {
                            item: i,
                            input,
                            index,
                            name,
                            kind,
                            row,
                        } if *i == item => Some(json!({
                            "index": index,
                            "name": name,
                            "kind": format!("{kind:?}"),
                            "side": if *input { "input" } else { "output" },
                            "centre": px(pin_centre(&circles, r, *row, *input), ppp),
                        })),
                        _ => None,
                    })
                    .collect();
                nodes.push(json!({
                    "id": id.0,
                    "type": n.type_id,
                    "title": title,
                    "rect": rect_px(r, ppp),
                    "flags": {
                        "view": core.solo == Some(id),
                        "bypass": n.bypass,
                        "output": g.result_node() == Some(id),
                        "freeze": n.frozen,
                        "lock": g.is_locked(id),
                    },
                    "selected": core.selected == Some(id) || cv.selection.contains(&id),
                    "pins": pins,
                    "parts": parts,
                }));
            }
            Item::Group(gid) | Item::Header(gid) => {
                let Some(grp) = g.groups.get(&gid) else {
                    continue;
                };
                let collapsed = matches!(item, Item::Group(_));
                let rect = if collapsed {
                    cv.rects.get(&item).copied()
                } else {
                    cv.frames.get(&gid).copied()
                };
                groups.push(json!({
                    "name": grp.name,
                    "rect": rect.map(|r| rect_px(screen(r), ppp)),
                    "collapsed": collapsed,
                    "title": part(item, Part::Title).map(|r| rect_px(r, ppp)),
                    "collapse": part(item, Part::Collapse).map(|r| rect_px(r, ppp)),
                }));
            }
        }
    }
    let path: Value = if cv.view.is_some() {
        crate::groups_ui::breadcrumb(g, cv.view)
            .into_iter()
            .map(|(_, name)| Value::String(name))
            .collect()
    } else {
        Value::Null
    };
    json!({
        "rect": rect_px(canvas_rect, ppp),
        "path": path,
        "nodes": nodes,
        "groups": groups,
    })
}

/// A pin's centre: the circle drawn on its row nearest the node's edge on its side (snarl
/// draws the pin there), else that edge at the row's middle.
fn pin_centre(circles: &[(Pos2, f32)], node: Rect, row: Rect, input: bool) -> Pos2 {
    let edge = if input { node.left() } else { node.right() };
    circles
        .iter()
        .map(|(c, _)| *c)
        .filter(|c| c.y >= row.top() && c.y <= row.bottom() && (c.x - edge).abs() < 24.0)
        .min_by(|a, b| (a.x - edge).abs().total_cmp(&(b.x - edge).abs()))
        .unwrap_or(Pos2::new(edge, row.center().y))
}

/// `state.viewport`: its rect, 3D or 2D, the shading, the active tool and Play.
fn viewport(shots: &Shots) -> Value {
    let app = &shots.app;
    let Some(rect) = viewport_rect(shots) else {
        return Value::Null;
    };
    use tir_viewport::Overlay;
    let shading = match app.viewport.settings.overlay {
        Overlay::None => "Colour",
        Overlay::Hillshade => "Shade",
        Overlay::Slope => "Slope",
        Overlay::Mask => "Mask",
    };
    let tool = crate::palette::shown(&app.core)
        .then(|| crate::palette::active_tool(&app.core, &app.paint, &app.sculpt).label());
    json!({
        "rect": rect_px(rect, shots.ppp),
        "camera": if app.viewport.camera.two_d { "2D" } else { "3D" },
        "shading": shading,
        "tool": tool,
        "play": app.playing(),
    })
}

/// `state.editing`: the selected Path's points, the selected Shapes node's shapes and the
/// selected shape's handles, and the Paint Mask or Sculpt brush.
fn editing(app: &TirApp, rect: Option<Rect>, ppp: f32) -> Value {
    let core = &app.core;
    let (mut points, mut shapes, mut handles, mut brush) = (vec![], vec![], vec![], Value::Null);
    if let Some(rect) = rect {
        let view = crate::path_ui::PathView {
            surface: app.viewport.surface(),
            camera: &app.viewport.camera,
            rect,
            extent: core.project.meta.extent,
            now: app.now,
        };
        let at = |w: [f32; 2]| view.screen(w).map(|p| px(p, ppp));
        if let Some(n) = crate::path_ui::path_node(core) {
            for p in app.paths.shown(core, n).iter() {
                for (i, pt) in p.points.iter().enumerate() {
                    points.push(json!({
                        "path": p.name,
                        "index": i,
                        "ground": pt.pos,
                        "pixel": at(pt.pos),
                    }));
                }
            }
        }
        if let Some(n) = crate::shapes_ui::shapes_node(core) {
            let selected = app.shapes.selected_of(core, n);
            for (i, s) in app.shapes.shown(core, n).0.iter().enumerate() {
                shapes.push(json!({
                    "index": i,
                    "pixel": at(s.pos),
                    "selected": selected == Some(i),
                }));
                if selected == Some(i)
                    && let Some((c, grips)) = crate::shapes_ui::handles(s, &view)
                {
                    handles.push(json!({"kind": "Body", "pixel": px(c, ppp)}));
                    for (g, p) in grips {
                        handles.push(json!({"kind": format!("{g:?}"), "pixel": px(p, ppp)}));
                    }
                }
            }
        }
        let radius = if crate::sculpt_ui::sculpt_node(core).is_some() {
            Some((app.sculpt.brush.radius_m, app.sculpt.hover))
        } else {
            crate::paint_ui::brush_node(core).map(|n| {
                let r = crate::paint_ui::brush_of(core, n, app.paint.tool).radius_m;
                (r, app.paint.hover)
            })
        };
        if let Some((r, hover)) = radius {
            // Measured where the ring is drawn: under the pointer, else mid-view.
            let centre = hover.or_else(|| app.viewport.pick(rect.center(), rect));
            let radius_px = centre.zip(view.surface.as_ref()).and_then(|(c, s)| {
                let edge = Vec3::new(c.x + r, s.height_at(c.x + r, c.z), c.z);
                let a = crate::tool_ui::screen_point(view.camera, rect, c)?;
                let b = crate::tool_ui::screen_point(view.camera, rect, edge)?;
                Some(a.distance(b) * ppp)
            });
            brush = json!({"radius_m": r, "radius_px": radius_px});
        }
    }
    json!({"points": points, "shapes": shapes, "handles": handles, "brush": brush})
}

/// `state.lesson`: the open lesson's file, step (from 1, as the panel says) and kind, and
/// whether a Modify step's check passes (`null` for the other kinds).
fn lesson(app: &TirApp, check: &mut CheckCache) -> Value {
    let l = &app.learn;
    let Some((file, lesson)) = l.lessons.get(l.lesson).filter(|_| l.visible) else {
        return Value::Null;
    };
    let Some(last) = lesson.steps.len().checked_sub(1) else {
        return Value::Null;
    };
    let i = l.step.min(last);
    let step = &lesson.steps[i];
    let passes = (step.kind == tir_learn::StepKind::Modify).then(|| {
        let key = (app.core.revision, l.lesson, i);
        match *check {
            Some((rev, a, b, ok)) if (rev, a, b) == key => ok,
            _ => {
                let ok = step.check.as_ref().is_some_and(|c| {
                    c.passes(&tir_learn::normalised_graph(
                        &app.core.project.graph,
                        &app.core.registry,
                    ))
                });
                *check = Some((key.0, key.1, key.2, ok));
                ok
            }
        }
    });
    json!({
        "file": file,
        "step": i + 1,
        "kind": format!("{:?}", step.kind),
        "passes": passes,
    })
}

/// A request's list of points, each two numbers.
fn points(v: &Value, what: &str) -> Result<Vec<[f32; 2]>, String> {
    let bad = || format!("{what} is a list of points, each two numbers");
    v.as_array()
        .ok_or_else(bad)?
        .iter()
        .map(|p| match p.as_array().map(Vec::as_slice) {
            Some([a, b]) => Ok([
                a.as_f64().ok_or_else(bad)? as f32,
                b.as_f64().ok_or_else(bad)? as f32,
            ]),
            _ => Err(bad()),
        })
        .collect()
}

/// `{"project": [[east_m, north_m], ...]}`: each ground point to the pixel it is drawn at in
/// the last frame, through the viewport camera; `null` for a point out of the viewport.
pub(super) fn project(shots: &Shots, body: &Value) -> Result<Value, String> {
    let pts = points(body, "project")?;
    let app = &shots.app;
    let view = viewport_rect(shots);
    let surface = app.viewport.surface();
    let out: Vec<Value> = pts
        .into_iter()
        .map(|w| {
            let (Some(rect), Some(s)) = (view, surface.as_ref()) else {
                return Value::Null;
            };
            let origin = s.field.extent.origin_m;
            crate::tool_ui::screen_of_world(s, &app.viewport.camera, rect, origin, w)
                .filter(|p| rect.contains(*p))
                .map_or(Value::Null, |p| px(p, shots.ppp))
        })
        .collect();
    Ok(json!({"project": out}))
}

/// `{"unproject": [[x, y], ...]}`: each pixel to the ground point under it (metres east,
/// north and height), on the terrain as now cooked; `null` off the terrain.
pub(super) fn unproject(shots: &Shots, body: &Value) -> Result<Value, String> {
    let pts = points(body, "unproject")?;
    let app = &shots.app;
    let view = viewport_rect(shots);
    let surface = app.viewport.surface();
    let out: Vec<Value> = pts
        .into_iter()
        .map(|[x, y]| {
            let (Some(rect), Some(s)) = (view, surface.as_ref()) else {
                return Value::Null;
            };
            let pos = Pos2::new(x / shots.ppp, y / shots.ppp);
            if !rect.contains(pos) {
                return Value::Null;
            }
            app.viewport.pick(pos, rect).map_or(Value::Null, |p| {
                let [e, n] = s.world_xz(p);
                json!([e, n, p.y / s.exaggeration.max(1e-6)])
            })
        })
        .collect();
    Ok(json!({"unproject": out}))
}

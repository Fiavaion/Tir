//! Every screen the how-to videos show, at the filming size (2560×1440 pixels at 1.5 pixels
//! per point), each with every text drawn and the accessibility tree, for checking cut-off
//! text and how controls are named before a shot list is written (fix request T-002).
//!
//! `TIR_TUTS_SCREENS=<folder> cargo test -p tir-ui tuts_screens -- --ignored --nocapture`
//! writes `<name>.png`, `<name>.texts.json` and `<name>.a11y.json` per screen into `<folder>`.
//! Without the variable it does nothing. Every rect in the JSON is in the PNG's pixels.

use crate::groups_ui::Item;
use crate::project_io::Replace;
use crate::ui_shots::Shots;
use crate::{Mode, ReplayState};
use egui::accesskit;
use egui::{Event, Key, Modifiers, PointerButton, Pos2, Rect, pos2, vec2};
use serde_json::{Value as Json, json};
use std::path::{Path, PathBuf};
use tir_core::NodeId;

/// The filming size: a 2560×1440 display at 150 %.
const PX: egui::Vec2 = egui::Vec2::new(2560.0, 1440.0);
const PPP: f32 = 1.5;

/// A filming window on its own fresh Tír folder, dark theme, accessibility on.
fn window(dir: &Path) -> Option<Shots> {
    let s = Shots::scaled(PX, PPP, Some(dir.to_path_buf()))?;
    s.ctx.set_theme(egui::Theme::Dark);
    s.ctx.enable_accesskit();
    Some(s)
}

/// `n` frames a little apart, for the viewport and thumbnails drawn on workers.
fn wait(s: &mut Shots, n: usize) {
    for _ in 0..n {
        s.frames(1);
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
}

/// The texts of the last frame that can be seen (inside their clip), matching `pred`, in
/// points.
fn texts_where(s: &Shots, pred: impl Fn(&str) -> bool) -> Vec<Rect> {
    let screen = Rect::from_min_size(Pos2::ZERO, s.size);
    s.texts()
        .into_iter()
        .filter(|(t, r, c)| {
            pred(t) && c.intersects(*r) && screen.contains(c.intersect(*r).center())
        })
        .map(|(_, r, c)| r.intersect(c))
        .collect()
}

fn find_text(s: &Shots, text: &str) -> Option<Rect> {
    texts_where(s, |t| t == text).into_iter().next()
}

fn hover(s: &mut Shots, p: Pos2) {
    s.frame(vec![Event::PointerMoved(p)]);
}

/// The pointer out of the way, in the bottom-left corner.
fn park(s: &mut Shots) {
    let p = pos2(10.0, s.size.y - 10.0);
    hover(s, p);
}

/// Click the text `text` where it is drawn; false (and a line in the log) when it is not.
fn click_text(s: &mut Shots, text: &str) -> bool {
    match find_text(s, text) {
        Some(r) => {
            s.click(r.center());
            true
        }
        None => {
            eprintln!("tuts screens: no \"{text}\" on screen to click");
            false
        }
    }
}

/// Hover the text `text` for long enough that its submenu or tooltip opens.
fn hover_text(s: &mut Shots, text: &str, frames: usize) -> bool {
    match find_text(s, text) {
        Some(r) => {
            hover(s, r.center());
            s.frames(frames);
            true
        }
        None => {
            eprintln!("tuts screens: no \"{text}\" on screen to hover");
            false
        }
    }
}

/// Scroll the wheel at `at` until a text matching `pred` is wholly in view, at most 60 notches.
fn reveal(s: &mut Shots, at: Pos2, pred: impl Fn(&str) -> bool + Copy) -> bool {
    hover(s, at);
    for _ in 0..60 {
        let whole = s
            .texts()
            .into_iter()
            .any(|(t, r, c)| pred(&t) && c.contains_rect(r) && r.max.y < s.size.y - 40.0);
        if whole {
            return true;
        }
        s.frame(vec![Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, -80.0),
            phase: egui::TouchPhase::Move,
            modifiers: Modifiers::NONE,
        }]);
        s.frames(4);
    }
    eprintln!("tuts screens: could not scroll the wanted text into view");
    false
}

/// The widget egui names `label` with `role` (accesskit role name), in points.
fn a11y_rect(s: &Shots, label: &str, role: &str) -> Option<Rect> {
    let u = s.a11y.as_ref()?;
    u.nodes.iter().find_map(|(_, n)| {
        let b = n.bounds()?;
        (n.label() == Some(label) && format!("{:?}", n.role()) == role).then(|| {
            Rect::from_min_max(
                pos2(b.x0 as f32, b.y0 as f32),
                pos2(b.x1 as f32, b.y1 as f32),
            )
        })
    })
}

/// Where the viewport was drawn last frame, in points.
fn viewport_rect(s: &Shots) -> Rect {
    s.ctx
        .data(|d| d.get_temp::<Rect>(egui::Id::new(crate::viewport_panel::VIEWPORT_RECT)))
        .unwrap_or_else(|| Rect::from_min_size(pos2(0.0, 40.0), s.size * 0.5))
}

/// A canvas item's rect on screen, in points.
fn item_rect(s: &Shots, item: Item) -> Option<Rect> {
    let (_, offset, scale) = s.app.canvas.shown_at?;
    let r = *s.app.canvas.rects.get(&item)?;
    let p = |q: Pos2| (q.to_vec2() * scale + offset).to_pos2();
    Some(Rect::from_min_max(p(r.min), p(r.max)))
}

/// A point on the canvas away from every node and group.
fn empty_canvas_point(s: &Shots) -> Option<Pos2> {
    let (canvas, ..) = s.app.canvas.shown_at?;
    let taken: Vec<Rect> = s
        .app
        .canvas
        .rects
        .keys()
        .filter_map(|i| item_rect(s, *i))
        .map(|r| r.expand(24.0))
        .collect();
    let inner = canvas.shrink(40.0);
    (0..12)
        .flat_map(|j| (0..16).map(move |i| (i, j)))
        .map(|(i, j)| {
            pos2(
                inner.min.x + inner.width() * i as f32 / 15.0,
                inner.max.y - inner.height() * j as f32 / 11.0,
            )
        })
        .find(|p| !taken.iter().any(|r| r.contains(*p)))
}

/// Where a title ending in `title` is drawn on the canvas, in points.
fn canvas_title(s: &Shots, title: &str) -> Option<Rect> {
    let (canvas, ..) = s.app.canvas.shown_at?;
    texts_where(s, |t| t == title || t.ends_with(&format!(" {title}")))
        .into_iter()
        .find(|r| canvas.contains(r.center()))
}

/// Right-click node `id` on the canvas (its title) until its menu shows ("Open settings").
fn node_menu(s: &mut Shots, id: NodeId) -> bool {
    let title = s
        .app
        .core
        .project
        .graph
        .nodes
        .get(&id)
        .map(|n| crate::actions::node_title(n, s.app.core.registry.schema(&n.type_id)));
    let mut at: Vec<Pos2> = title
        .and_then(|t| canvas_title(s, &t))
        .map(|r| r.center())
        .into_iter()
        .collect();
    if let Some(r) = item_rect(s, Item::Node(id)) {
        at.extend([pos2(r.center().x, r.min.y + 10.0), r.center()]);
    }
    for p in at {
        s.click_with(p, PointerButton::Secondary);
        s.frames(10);
        if find_text(s, "Open settings").is_some() {
            return true;
        }
        s.key(Key::Escape, Modifiers::NONE);
        s.frames(3);
    }
    eprintln!("tuts screens: node {}'s menu did not open", id.0);
    false
}

/// The first node of type `type_id` (or whose type contains it).
fn node_of(s: &Shots, type_id: &str) -> Option<NodeId> {
    let g = &s.app.core.project.graph;
    g.nodes
        .values()
        .find(|n| n.type_id == type_id)
        .or_else(|| g.nodes.values().find(|n| n.type_id.contains(type_id)))
        .map(|n| n.id)
}

/// Open a shipped project without the "unsaved changes?" question in the way.
fn open(s: &mut Shots, r: Replace) {
    s.app.core.mark_saved();
    s.app.confirm = None;
    s.open(r);
    wait(s, 40);
}

fn rect_px(r: Rect, ppp: f32) -> Json {
    json!([r.min.x * ppp, r.min.y * ppp, r.max.x * ppp, r.max.y * ppp])
}

/// Every text drawn: `{text, rect, clip, cut, visible}` in pixels. `cut`: the text reaches
/// past the rect it is clipped to; `visible`: some of it is inside that rect.
fn texts_json(s: &Shots) -> (Json, usize) {
    const EPS: f32 = 0.5;
    let mut cut_count = 0;
    let items: Vec<Json> = s
        .texts()
        .into_iter()
        .filter(|(t, ..)| !t.trim().is_empty())
        .map(|(t, r, c)| {
            let cut = r.min.x < c.min.x - EPS
                || r.min.y < c.min.y - EPS
                || r.max.x > c.max.x + EPS
                || r.max.y > c.max.y + EPS;
            let visible = c.intersects(r);
            if cut && visible {
                cut_count += 1;
            }
            json!({
                "text": t,
                "rect": rect_px(r, s.ppp),
                "clip": rect_px(c, s.ppp),
                "cut": cut,
                "visible": visible,
            })
        })
        .collect();
    (Json::Array(items), cut_count)
}

/// The accessibility tree, root first and each node before its children, with bounds in
/// pixels (every transform from the root down applied: egui's root scales points to pixels).
fn a11y_json(s: &Shots) -> Json {
    let Some(u) = &s.a11y else {
        return json!({ "nodes": [] });
    };
    let by_id: std::collections::HashMap<accesskit::NodeId, &accesskit::Node> =
        u.nodes.iter().map(|(id, n)| (*id, n)).collect();
    let root = u.tree.as_ref().map(|t| t.root);
    let mut out = vec![];
    let mut seen = std::collections::HashSet::new();
    let mut stack: Vec<(
        accesskit::NodeId,
        Option<accesskit::NodeId>,
        accesskit::Affine,
    )> = root
        .into_iter()
        .map(|r| (r, None, accesskit::Affine::IDENTITY))
        .collect();
    let node_json = |id: accesskit::NodeId,
                     parent: Option<accesskit::NodeId>,
                     n: &accesskit::Node,
                     t: accesskit::Affine| {
        let bounds = n.bounds().map(|b| {
            let b = t.transform_rect_bbox(b);
            json!([b.x0, b.y0, b.x1, b.y1])
        });
        json!({
            "id": id.0,
            "parent": parent.map(|p| p.0),
            "role": format!("{:?}", n.role()),
            "label": n.label(),
            "value": n.value(),
            "toggled": n.toggled().map(|t| format!("{t:?}").to_lowercase()),
            "selected": n.is_selected(),
            "disabled": n.is_disabled(),
            "bounds": bounds,
        })
    };
    while let Some((id, parent, above)) = stack.pop() {
        let Some(n) = by_id.get(&id) else { continue };
        if !seen.insert(id) {
            continue;
        }
        let t = match n.transform() {
            Some(own) => above * *own,
            None => above,
        };
        out.push(node_json(id, parent, n, t));
        for c in n.children().iter().rev() {
            stack.push((*c, Some(id), t));
        }
    }
    // Anything not under the root (there should be nothing), with the root's scale.
    let scale = accesskit::Affine::scale(f64::from(s.ppp));
    for (id, n) in &u.nodes {
        if !seen.contains(id) {
            out.push(node_json(*id, None, n, scale));
        }
    }
    json!({
        "pixels_per_point": s.ppp,
        "size_px": [s.size.x * s.ppp, s.size.y * s.ppp],
        "focus": u.focus.0,
        "nodes": out,
    })
}

/// Write `<name>.png`, `<name>.texts.json` and `<name>.a11y.json` for the last frame.
fn capture(s: &mut Shots, dir: &Path, name: &str, cuts: &mut Vec<(String, usize)>) {
    s.shot(name);
    let (texts, cut) = texts_json(s);
    let write = |ext: &str, v: &Json| {
        let p = dir.join(format!("{name}.{ext}.json"));
        std::fs::write(&p, serde_json::to_string_pretty(v).expect("json")).expect("written");
    };
    write("texts", &texts);
    write("a11y", &a11y_json(s));
    cuts.push((name.to_string(), cut));
}

#[test]
#[ignore = "writes the tutorial screens; needs TIR_TUTS_SCREENS=<folder>"]
fn tuts_screens() {
    let Some(dir) = std::env::var_os("TIR_TUTS_SCREENS").map(PathBuf::from) else {
        eprintln!("TIR_TUTS_SCREENS is not set: no screens taken");
        return;
    };
    let _one = crate::test_support::one_app_at_a_time();
    let mut cuts = vec![];
    if !learning(&dir, &mut cuts) {
        eprintln!("no wgpu adapter: no screens taken");
        return;
    }
    standard(&dir, &mut cuts);
    advanced(&dir, &mut cuts);
    eprintln!("tuts screens: cut texts per screen");
    for (name, n) in &cuts {
        eprintln!("  {name}: {n}");
    }
}

/// The Learning screens (L01–L22). False when there is no adapter.
fn learning(dir: &Path, cuts: &mut Vec<(String, usize)>) -> bool {
    let Some(mut s) = window(dir) else {
        return false;
    };
    let mut cap = |s: &mut Shots, name: &str| capture(s, dir, name, cuts);
    s.app.core.set_mode(Mode::Learning);
    s.settle(120);
    // First launch: the Recipe it opens on with the picker over it.
    s.app.picker.open = true;
    s.settle(30);
    wait(&mut s, 40);
    cap(&mut s, "L01-picker-first-launch");
    let middle = (s.size * 0.5).to_pos2();
    reveal(&mut s, middle, |t| t.starts_with("Scenes: "));
    // Bring the first Scenes group up to the top of the list.
    for _ in 0..6 {
        let top = texts_where(&s, |t| t.starts_with("Scenes: "))
            .first()
            .map(|r| r.min.y);
        if top.is_none_or(|y| y < 330.0) {
            break;
        }
        s.frame(vec![Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, -80.0),
            phase: egui::TouchPhase::Move,
            modifiers: Modifiers::NONE,
        }]);
        s.frames(4);
    }
    wait(&mut s, 20);
    cap(&mut s, "L02-picker-scenes");
    s.type_text("river");
    s.frames(10);
    if s.app.picker.query() != "river" {
        eprintln!(
            "tuts screens: the picker search holds {:?}, not \"river\"",
            s.app.picker.query()
        );
    }
    wait(&mut s, 10);
    cap(&mut s, "L03-picker-search");
    s.app.picker.open = false;
    park(&mut s);
    s.frames(3);

    open(&mut s, Replace::Recipe("rolling-hills".into()));
    s.app.show_graph = false;
    wait(&mut s, 30);
    cap(&mut s, "L04-simple-rolling-hills");
    // The Hill height slider under the pointer, long enough for any tooltip.
    let slider = a11y_rect(&s, "Hill height", "Slider")
        .or_else(|| find_text(&s, "Hill height").map(|r| r.translate(vec2(60.0, 22.0))));
    match slider {
        Some(r) => {
            hover(&mut s, r.center());
            s.frames(50);
        }
        None => eprintln!("tuts screens: no Hill height slider"),
    }
    cap(&mut s, "L05-simple-slider-hover");
    park(&mut s);
    s.app.show_graph = true;
    s.settle(10);
    wait(&mut s, 40);
    cap(&mut s, "L06-how-is-this-made");
    // Replay half-way through the Recipe's history.
    let len = s.app.core.project.history.log.len();
    s.app.core.replay = Some(ReplayState {
        pos: len / 2,
        playing: false,
        speed: 1.0,
        last_tick: 0.0,
        graph: tir_core::Graph::new(),
    });
    s.settle(60);
    wait(&mut s, 20);
    cap(&mut s, "L07-replay");
    s.app.core.exit_replay();
    s.settle(60);

    // The lessons: predict, answered, modify with a hint, wire with a match.
    let panel = pos2(s.size.x - 150.0, s.size.y * 0.6);
    lesson(&mut s, 0);
    let first = s
        .app
        .learn
        .lessons
        .first()
        .and_then(|(_, l)| l.steps.first())
        .and_then(|st| st.options.first().cloned());
    reveal(&mut s, panel, |t| t == "Commit and see what happens");
    s.frames(5);
    cap(&mut s, "L08-lesson-predict");
    if let Some(o) = first {
        click_text(&mut s, &o);
    }
    click_text(&mut s, "Commit and see what happens");
    s.settle(60);
    wait(&mut s, 20);
    reveal(&mut s, panel, |t| {
        t == "Undo the change" || t.starts_with("✔") || t.starts_with("✖")
    });
    cap(&mut s, "L09-lesson-predict-answered");
    click_text(&mut s, "Undo the change");
    s.settle(60);
    lesson(&mut s, 1);
    reveal(&mut s, panel, |t| t.starts_with("Hint ("));
    if let Some(r) = texts_where(&s, |t| t.starts_with("Hint (")).first() {
        s.click(r.center());
    }
    s.frames(5);
    reveal(&mut s, panel, |t| t.starts_with("Hint (") || t == "Next ▶");
    cap(&mut s, "L10-lesson-modify");
    lesson(&mut s, 2);
    reveal(&mut s, panel, |t| t == "Start");
    click_text(&mut s, "Start");
    s.settle(60);
    wait(&mut s, 30);
    reveal(&mut s, panel, |t| t.starts_with("Match with the original"));
    cap(&mut s, "L11-lesson-wire");
    click_text(&mut s, "Give up: restore the wires");
    s.settle(60);

    // The menus.
    for (menu, name) in [
        ("File", "L12-menu-file"),
        ("Edit", "L13-menu-edit"),
        ("View", "L14-menu-view"),
        ("Learn", "L15-menu-learn"),
        ("Help", "L16-menu-help"),
    ] {
        click_text(&mut s, menu);
        s.frames(20);
        cap(&mut s, name);
        s.key(Key::Escape, Modifiers::NONE);
        s.frames(5);
    }
    // The mode switch has no menu: its tooltip, hovered.
    match texts_where(&s, |t| t == "Learning")
        .into_iter()
        .find(|r| r.max.y < 40.0)
    {
        Some(r) => {
            hover(&mut s, r.center());
            s.frames(50);
        }
        None => eprintln!("tuts screens: no Learning switch in the menu bar"),
    }
    cap(&mut s, "L17-mode-button");
    park(&mut s);
    // The viewport: 2D with the readout, then Slope and Shade.
    click_text(&mut s, "2D");
    wait(&mut s, 30);
    let v = viewport_rect(&s);
    hover(&mut s, v.center() + vec2(40.0, 30.0));
    // The readout is a tooltip at the pointer: it waits for the pointer to rest.
    s.frames(50);
    cap(&mut s, "L18-viewport-2d-hover");
    park(&mut s);
    click_text(&mut s, "3D");
    click_text(&mut s, "Slope");
    wait(&mut s, 30);
    cap(&mut s, "L19-viewport-slope");
    click_text(&mut s, "Shade");
    wait(&mut s, 30);
    cap(&mut s, "L20-viewport-shade");
    click_text(&mut s, "Colour");
    s.app.show_keys = true;
    s.frames(10);
    cap(&mut s, "L21-keys-and-mouse");
    s.app.show_keys = false;
    s.frames(3);
    open(&mut s, Replace::Scene("caldera".into()));
    s.app.show_graph = false;
    wait(&mut s, 30);
    cap(&mut s, "L22-scene-caldera-simple");
    true
}

/// Show lesson `i` at its first step, with nothing answered or started.
fn lesson(s: &mut Shots, i: usize) {
    let l = &mut s.app.learn;
    l.lesson = i;
    l.step = 0;
    l.answer = None;
    l.committed = false;
    l.hint_level = 0;
    l.wire_started = false;
    l.wire_reference = None;
    l.change = None;
    l.visible = true;
    l.dismissed = false;
    s.frames(5);
}

/// The Standard screens (S01–S12).
fn standard(dir: &Path, cuts: &mut Vec<(String, usize)>) {
    let Some(mut s) = window(dir) else { return };
    let mut cap = |s: &mut Shots, name: &str| capture(s, dir, name, cuts);
    s.app.core.set_mode(Mode::Standard);
    s.app.picker.open = false;
    s.settle(120);
    open(&mut s, Replace::Scene("caldera".into()));
    cap(&mut s, "S01-standard-caldera");
    let erosion = node_of(&s, "landscape_erosion").or_else(|| node_of(&s, "erosion"));
    s.app.core.selected = erosion;
    s.frames(10);
    wait(&mut s, 10);
    cap(&mut s, "S02-standard-erosion-selected");
    // The add-node menu, Beginner palette on and "rain" searched, then everything.
    match empty_canvas_point(&s) {
        Some(p) => {
            s.app.core.beginner_palette = true;
            s.click_with(p, PointerButton::Secondary);
            s.frames(5);
            s.type_text("rain");
            s.frames(10);
            cap(&mut s, "S03-canvas-add-node-rain");
            s.app.core.beginner_palette = false;
            s.app.core.search.clear();
            s.frames(10);
            cap(&mut s, "S04-canvas-add-node-all");
            s.key(Key::Escape, Modifiers::NONE);
            s.frames(5);
            s.app.core.search.clear();
        }
        None => eprintln!("tuts screens: no empty place on the canvas"),
    }
    if let Some(id) = erosion {
        node_menu(&mut s, id);
        cap(&mut s, "S05-node-context-menu");
        s.key(Key::Escape, Modifiers::NONE);
        s.frames(5);
        crate::actions::run(&mut s.app, crate::actions::Command::ToggleFreeze(id));
        s.app.core.selected = Some(id);
        s.settle(60);
        wait(&mut s, 10);
        cap(&mut s, "S06-node-frozen");
    }
    let v = viewport_rect(&s);
    s.click_with(v.center(), PointerButton::Secondary);
    s.frames(10);
    cap(&mut s, "S07-viewport-context-menu");
    s.key(Key::Escape, Modifiers::NONE);
    s.frames(5);
    // Play: F5 walks the terrain at eye level, Esc comes back.
    s.key(Key::F5, Modifiers::NONE);
    wait(&mut s, 60);
    if !s.app.playing() {
        eprintln!("tuts screens: F5 did not start Play");
    }
    cap(&mut s, "S08-play-mode");
    s.key(Key::Escape, Modifiers::NONE);
    wait(&mut s, 10);
    s.app.build.open = true;
    s.frames(10);
    cap(&mut s, "S09-build-export");
    s.app.build.open = false;
    s.app.unreal.open = true;
    s.frames(10);
    cap(&mut s, "S10-unreal-window");
    s.app.unreal.open = false;
    s.app.materials.open = true;
    s.frames(20);
    cap(&mut s, "S11-material-window");
    s.app.materials.open = false;
    // Opened only: nothing typed or sent, Settings not opened (that asks Ollama for models).
    s.app.assistant.open = true;
    s.frames(10);
    cap(&mut s, "S12-assistant-panel");
    s.app.assistant.open = false;
    s.frames(3);
}

/// The Advanced screens (A01–A12).
fn advanced(dir: &Path, cuts: &mut Vec<(String, usize)>) {
    let Some(mut s) = window(dir) else { return };
    let mut cap = |s: &mut Shots, name: &str| capture(s, dir, name, cuts);
    s.app.core.set_mode(Mode::Advanced);
    s.app.picker.open = false;
    s.settle(120);
    open(&mut s, Replace::Lesson("mask-a-group".into()));
    s.app.show_outliner = true;
    s.frames(20);
    cap(&mut s, "A01-advanced-outliner");
    let group = s.app.core.project.graph.groups.keys().next().copied();
    if let Some(gid) = group {
        s.app.canvas.enter(&s.app.core.project.graph, Some(gid));
        wait(&mut s, 20);
        cap(&mut s, "A02-group-open");
        s.app.canvas.enter(&s.app.core.project.graph, None);
        wait(&mut s, 10);
        crate::groups_ui::set_collapsed(&mut s.app.core, &s.app.canvas, gid, true);
        s.settle(30);
        wait(&mut s, 10);
        cap(&mut s, "A03-group-collapsed");
        crate::groups_ui::set_collapsed(&mut s.app.core, &s.app.canvas, gid, false);
        s.settle(30);
        // The group's mask settings in the right panel.
        s.app.core.selected = None;
        s.app.canvas.selected_group = Some(gid);
        s.frames(10);
        cap(&mut s, "A05-group-mask-settings");
        // Its mask taken away, so its menu offers "Mask this group…".
        crate::masks_ui::remove_mask_cmd(&mut s.app.core, gid);
        // The removal is applied at the end of the next frame.
        s.settle(30);
        // Collapsed: the expanded frame's title bar sits under the canvas's top edge, the
        // box's is wholly on the canvas, and both open the same group menu.
        crate::groups_ui::set_collapsed(&mut s.app.core, &s.app.canvas, gid, true);
        s.settle(30);
        crate::actions::run(&mut s.app, crate::actions::Command::FrameAll);
        wait(&mut s, 10);
        let name = s.app.core.project.graph.groups[&gid].name.clone();
        // The group's title bar: the topmost "Erosion" on the canvas (its node is called that
        // too, inside the frame below).
        let canvas = s.app.canvas.shown_at.map(|(c, ..)| c);
        let header = texts_where(&s, |t| t == name)
            .into_iter()
            .filter(|r| canvas.is_some_and(|c| c.contains(r.center())))
            .min_by(|a, b| a.min.y.total_cmp(&b.min.y))
            .or_else(|| {
                item_rect(&s, Item::Header(gid)).or_else(|| item_rect(&s, Item::Group(gid)))
            });
        let mut at: Vec<Pos2> = vec![];
        if let Some(r) = header {
            at.extend([r.right_center() + vec2(40.0, 0.0), r.center()]);
        }
        if let Some(b) = item_rect(&s, Item::Group(gid)) {
            at.extend([b.right_bottom() - vec2(12.0, 12.0), b.center()]);
        }
        let mut opened = false;
        for p in at {
            s.click_with(p, PointerButton::Secondary);
            s.frames(10);
            if find_text(&s, "Open group").is_some() {
                opened = true;
                break;
            }
            s.key(Key::Escape, Modifiers::NONE);
            s.frames(3);
        }
        if opened {
            hover_text(&mut s, "Mask this group…", 20);
        } else {
            eprintln!("tuts screens: the group's menu did not open");
        }
        cap(&mut s, "A04-group-mask-menu");
        s.key(Key::Escape, Modifiers::NONE);
        s.frames(5);
    } else {
        eprintln!("tuts screens: the Mask a group lesson has no group");
    }
    s.app.show_outliner = false;
    // Paint: a Paint Mask selected, the brush ring on the ground.
    let pm = s
        .app
        .core
        .add_node(tir_nodes::paint::PAINT_MASK, [820.0, 320.0]);
    s.app.core.selected = pm;
    s.settle(60);
    wait(&mut s, 20);
    let v = viewport_rect(&s);
    hover(&mut s, v.center() + vec2(30.0, 40.0));
    s.frames(5);
    cap(&mut s, "A06-paint-mask");
    park(&mut s);
    // Path: the Guided Range's path with its points.
    open(&mut s, Replace::Scene("guided-range".into()));
    if let Some(p) = node_of(&s, tir_nodes::path::PATH) {
        s.app.core.selected = Some(p);
        s.app.paths.choose(&s.app.core, p, 0);
    }
    wait(&mut s, 30);
    cap(&mut s, "A07-path-tool");
    // Shapes: Start from Shapes with its sphere selected.
    open(&mut s, Replace::Recipe("start-shapes".into()));
    if let Some(n) = node_of(&s, tir_nodes::shapes_node::SHAPES) {
        s.app.core.selected = Some(n);
        s.app.shapes.select(&s.app.core, n, 0);
    }
    s.settle(60);
    wait(&mut s, 60);
    cap(&mut s, "A08-shapes-editor");
    // Sculpt: as the sculpt_editor picture.
    let sculpt = sculpt_project(&mut s);
    let v = viewport_rect(&s);
    hover(&mut s, v.center());
    s.frames(3);
    cap(&mut s, "A09-sculpt-editor");
    park(&mut s);
    if let Some(id) = sculpt {
        node_menu(&mut s, id);
        if find_text(&s, crate::bake::BAKE).is_none() {
            eprintln!("tuts screens: no Bake to image in the node menu");
        }
        cap(&mut s, "A10-bake-menu");
        s.key(Key::Escape, Modifiers::NONE);
        s.frames(5);
    }
    // The canvas menu's Scenes… submenu.
    match empty_canvas_point(&s) {
        Some(p) => {
            s.click_with(p, PointerButton::Secondary);
            s.frames(5);
            hover_text(&mut s, "Scenes…", 20);
        }
        None => eprintln!("tuts screens: no empty place on the canvas"),
    }
    cap(&mut s, "A12-canvas-scenes-submenu");
    s.key(Key::Escape, Modifiers::NONE);
    s.frames(5);
    s.app.core.search.clear();
    // The picker in Advanced, with a preset in My Presets (in this test's own Tír folder).
    let preset = crate::presets::presets_root().join("My Ridge.tir");
    if let Err(e) = s.app.core.project.save(&preset) {
        eprintln!("tuts screens: the preset could not be saved: {e:#}");
    }
    s.app.picker.open = true;
    s.settle(30);
    wait(&mut s, 40);
    cap(&mut s, "A11-picker-advanced");
}

/// An empty project with a Sculpt node over a plane, a ridge raised and a hollow dug, the
/// Sculpt node selected: the `sculpt_editor` picture's setup. The Sculpt node.
fn sculpt_project(s: &mut Shots) -> Option<NodeId> {
    use tir_core::{Action, ParamValue, SCULPT_PARAM, SculptList, SculptStroke, SculptTool};
    open(s, Replace::Empty);
    let core = &mut s.app.core;
    let e = core.project.meta.extent;
    let at = |u: f32, v: f32| {
        [
            e.origin_m[0] + e.size_m[0] * u,
            e.origin_m[1] + e.size_m[1] * v,
        ]
    };
    let plane = core.add_node("plane", [0.0, 0.0])?;
    let node = core.add_node(tir_nodes::sculpt::SCULPT, [250.0, 0.0])?;
    core.apply(Action::Connect {
        wire: tir_core::Wire {
            from: tir_core::PinRef {
                node: plane,
                pin: 0,
            },
            to: tir_core::PinRef { node, pin: 0 },
        },
    });
    let radius = e.size_m[0] * 0.06;
    let ridge = SculptStroke {
        radius_m: radius,
        amount_m: e.size_m[0] * 0.03,
        points: (0..=8)
            .map(|i| at(0.25 + 0.05 * i as f32, 0.4 + 0.04 * (i as f32 * 0.8).sin()))
            .collect(),
        ..SculptStroke::new(SculptTool::Raise)
    };
    let hollow = SculptStroke {
        radius_m: radius * 1.4,
        amount_m: e.size_m[0] * 0.015,
        points: vec![at(0.62, 0.62)],
        ..SculptStroke::new(SculptTool::Lower)
    };
    let old = core
        .project
        .graph
        .nodes
        .get(&node)
        .and_then(|n| n.params.get(SCULPT_PARAM))
        .cloned();
    core.apply(Action::SetParam {
        node,
        name: SCULPT_PARAM.into(),
        old,
        new: ParamValue::Sculpt(SculptList::new(vec![ridge, hollow])),
    });
    core.selected = Some(node);
    s.app.sculpt.brush.radius_m = radius * 2.5;
    s.settle(120);
    wait(s, 120);
    Some(node)
}

//! Node canvas on egui-snarl. The project graph is the source of truth; the snarl is rebuilt
//! from it whenever the structure (or the group level shown) changes, and edits made on the
//! canvas are queued as actions. Groups are drawn as frames or collapsed boxes (groups_ui).

use crate::groups_ui::{self, CanvasView, GroupOp, Item, Rep};
use crate::{Core, TirApp};
use egui::{Color32, Ui};
use egui_snarl::ui::{PinInfo, SnarlStyle, SnarlViewer, SnarlWidget};
use egui_snarl::{InPin, InPinId, NodeId as SId, OutPin, OutPinId, Snarl};
use std::collections::{BTreeSet, HashMap};
use tir_core::{Action, DataKind, Graph, GroupId, NodeId, PinRef, Value, Wire};

pub fn kind_colour(k: DataKind) -> Color32 {
    // Colour-blind-safe (Okabe–Ito): blue, grey, orange.
    match k {
        DataKind::Height => Color32::from_rgb(0, 114, 178),
        DataKind::Mask => Color32::from_rgb(150, 150, 150),
        DataKind::Colour => Color32::from_rgb(230, 159, 0),
    }
}

/// Build the snarl for the level `view` shows (`None` = the whole graph): nodes at this level,
/// a box for each collapsed group, a title bar for each expanded one, and the wires between
/// them. Wires into or out of a collapsed group attach to its derived pins. `force` shows
/// every group collapsed (Learning mode).
pub fn build_snarl(
    g: &Graph,
    view: Option<GroupId>,
    force: bool,
) -> (
    Snarl<Item>,
    HashMap<Item, SId>,
    HashMap<GroupId, groups_ui::DerivedPins>,
) {
    let mut s = Snarl::new();
    let mut map: HashMap<Item, SId> = HashMap::new();
    for (id, n) in &g.nodes {
        if groups_ui::node_rep(g, view, force, *id) == Rep::Node(*id) {
            let item = Item::Node(*id);
            map.insert(item, s.insert_node(egui::pos2(n.pos[0], n.pos[1]), item));
        }
    }
    let mut pins = HashMap::new();
    for (id, grp) in &g.groups {
        let item = match groups_ui::group_rep(g, view, force, *id) {
            Rep::Collapsed(c) if c == *id => {
                pins.insert(*id, groups_ui::derived_pins(g, *id));
                Item::Group(*id)
            }
            Rep::Expanded(_) => Item::Header(*id),
            _ => continue,
        };
        map.insert(
            item,
            s.insert_node(egui::pos2(grp.pos[0], grp.pos[1]), item),
        );
    }
    let end = |p: PinRef, input: bool| -> Option<(Item, usize)> {
        match groups_ui::node_rep(g, view, force, p.node) {
            Rep::Node(n) => Some((Item::Node(n), p.pin as usize)),
            Rep::Collapsed(c) => {
                let dp = pins.get(&c)?;
                let list = if input { &dp.inputs } else { &dp.outputs };
                list.iter()
                    .position(|q| *q == p)
                    .map(|i| (Item::Group(c), i))
            }
            _ => None,
        }
    };
    for w in &g.wires {
        let (Some((a, ap)), Some((b, bp))) = (end(w.from, false), end(w.to, true)) else {
            continue;
        };
        if a == b {
            continue;
        }
        if let (Some(a), Some(b)) = (map.get(&a), map.get(&b)) {
            s.connect(
                OutPinId {
                    node: *a,
                    output: ap,
                },
                InPinId {
                    node: *b,
                    input: bp,
                },
            );
        }
    }
    (s, map, pins)
}

/// Rebuild the snarl when the graph's structure, the level shown or the mode's collapsing
/// changed.
pub fn sync_snarl(app: &mut TirApp) {
    app.canvas.validate(app.core.graph());
    let force = app.core.mode == crate::Mode::Learning;
    let key = (app.core.structure_rev, app.canvas.view, force);
    if app.canvas.built == Some(key) {
        return;
    }
    let (snarl, sids, pins) = build_snarl(app.core.graph(), app.canvas.view, force);
    app.snarl = snarl;
    app.canvas.sids = sids;
    app.canvas.pins = pins;
    app.canvas
        .rects
        .retain(|item, _| app.canvas.sids.contains_key(item));
    app.canvas.built = Some(key);
}

/// Hillshade for Height, grey for Mask, RGB for Colour (FR-G2).
pub fn thumbnail_image(v: &Value) -> egui::ColorImage {
    match v {
        Value::Height(f) => {
            let hs = tir_nodes::colour::hillshade_field(f, 315.0, 45.0);
            let (lo, hi) = f.min_max();
            let range = (hi - lo).max(1e-6);
            let px: Vec<Color32> = hs
                .data
                .iter()
                .zip(&f.data)
                .map(|(s, h)| {
                    let t = (h - lo) / range;
                    let base = [0.35 + 0.4 * t, 0.45 + 0.3 * t, 0.3 + 0.5 * t];
                    Color32::from_rgb(
                        (base[0] * s * 255.0) as u8,
                        (base[1] * s * 255.0) as u8,
                        (base[2] * s * 255.0) as u8,
                    )
                })
                .collect();
            egui::ColorImage::new([f.w as usize, f.h as usize], px)
        }
        Value::Mask(f) => {
            let g: Vec<u8> = f
                .data
                .iter()
                .map(|v| (v.clamp(0.0, 1.0) * 255.0) as u8)
                .collect();
            egui::ColorImage::from_gray([f.w as usize, f.h as usize], &g)
        }
        Value::Colour(c) => {
            let rgb: Vec<u8> = c
                .data
                .iter()
                .flat_map(|p| {
                    p[..3]
                        .iter()
                        .map(|v| (v.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0) as u8)
                })
                .collect();
            egui::ColorImage::from_rgb([c.w as usize, c.h as usize], &rgb)
        }
    }
}

struct Viewer<'a> {
    core: &'a mut Core,
    cv: &'a mut CanvasView,
    read_only: bool,
    /// Where the canvas is on screen, to frame a group after looking inside it.
    canvas_rect: egui::Rect,
}

impl Viewer<'_> {
    fn schema(&self, id: NodeId) -> Option<&tir_core::NodeSchema> {
        let g = self.core.graph();
        g.nodes
            .get(&id)
            .and_then(|n| self.core.registry.schema(&n.type_id))
    }

    fn force_collapsed(&self) -> bool {
        self.core.mode == crate::Mode::Learning
    }

    /// The real pin behind a canvas input pin (a collapsed box's pins are its members' pins).
    fn in_ref(&self, item: Item, i: usize) -> Option<PinRef> {
        match item {
            Item::Node(node) => Some(PinRef {
                node,
                pin: i as u16,
            }),
            Item::Group(c) => self.cv.pins.get(&c)?.inputs.get(i).copied(),
            Item::Header(_) => None,
        }
    }

    fn out_ref(&self, item: Item, i: usize) -> Option<PinRef> {
        match item {
            Item::Node(node) => Some(PinRef {
                node,
                pin: i as u16,
            }),
            Item::Group(c) => self.cv.pins.get(&c)?.outputs.get(i).copied(),
            Item::Header(_) => None,
        }
    }

    /// True when node `n` is not shown at this level (outside the group being looked inside).
    fn outside(&self, n: NodeId) -> bool {
        groups_ui::node_rep(self.core.graph(), self.cv.view, self.force_collapsed(), n)
            == Rep::Hidden
    }

    /// "▶" / "▶ result" marks for a node pin that is a group's entry or exit, and the wire
    /// stubs to nodes outside the group being looked inside.
    fn node_pin_label(&self, p: PinRef, input: bool) -> (String, Option<String>) {
        let g = self.core.graph();
        let (name, _) = groups_ui::pin_info(self.core, p, input);
        for grp in g.groups.values() {
            if input && grp.entry == Some(p) {
                return (
                    format!("▶ {name}"),
                    Some(format!("Where the land enters the group “{}”.", grp.name)),
                );
            }
            if !input && grp.exit == Some(p) {
                return (
                    format!("{name} ▶"),
                    Some(format!("The result of the group “{}”.", grp.name)),
                );
            }
        }
        if self.cv.view.is_some() {
            if input
                && let Some(w) = g.input_wire(p)
                && self.outside(w.from.node)
            {
                return (
                    format!("← {name}"),
                    Some("Wired from outside this group.".into()),
                );
            }
            if !input
                && g.outputs_of(p.node)
                    .any(|w| w.from.pin == p.pin && self.outside(w.to.node))
            {
                return (
                    format!("{name} →"),
                    Some("Wired to nodes outside this group.".into()),
                );
            }
        }
        (name, None)
    }

    fn pin(&mut self, item: Item, i: usize, input: bool, ui: &mut Ui) -> PinInfo {
        let p = if input {
            self.in_ref(item, i)
        } else {
            self.out_ref(item, i)
        };
        let Some(p) = p else {
            ui.label("?");
            return PinInfo::circle();
        };
        let (_, kind) = groups_ui::pin_info(self.core, p, input);
        let (label, help) = match item {
            Item::Group(c) => match self.core.graph().groups.get(&c) {
                Some(grp) => {
                    let (l, h) = groups_ui::derived_pin_label(self.core, grp, p, input);
                    (l, Some(h))
                }
                None => ("?".into(), None),
            },
            _ => self.node_pin_label(p, input),
        };
        let r = ui.label(label);
        if let Some(h) = help {
            r.on_hover_text(h);
        }
        let c = kind_colour(kind);
        PinInfo::circle().with_fill(c).with_wire_color(c)
    }
}

impl SnarlViewer<Item> for Viewer<'_> {
    fn title(&mut self, item: &Item) -> String {
        match *item {
            Item::Node(n) => self
                .schema(n)
                .map(|s| s.label.clone())
                .unwrap_or_else(|| "?".into()),
            Item::Group(c) | Item::Header(c) => self
                .core
                .graph()
                .groups
                .get(&c)
                .map(|g| g.name.clone())
                .unwrap_or_default(),
        }
    }

    fn inputs(&mut self, item: &Item) -> usize {
        match *item {
            Item::Node(n) => self.schema(n).map(|s| s.inputs.len()).unwrap_or(0),
            Item::Group(c) => self.cv.pins.get(&c).map_or(0, |p| p.inputs.len()),
            Item::Header(_) => 0,
        }
    }

    fn outputs(&mut self, item: &Item) -> usize {
        match *item {
            Item::Node(n) => self.schema(n).map(|s| s.outputs.len()).unwrap_or(0),
            Item::Group(c) => self.cv.pins.get(&c).map_or(0, |p| p.outputs.len()),
            Item::Header(_) => 0,
        }
    }

    fn show_header(
        &mut self,
        node: SId,
        _inputs: &[InPin],
        _outputs: &[OutPin],
        ui: &mut Ui,
        snarl: &mut Snarl<Item>,
    ) {
        let id = match snarl[node] {
            Item::Node(id) => id,
            Item::Group(c) => {
                groups_ui::group_header(self.core, self.cv, c, true, self.read_only, ui);
                return;
            }
            Item::Header(c) => {
                groups_ui::group_header(self.core, self.cv, c, false, self.read_only, ui);
                return;
            }
        };
        let title = self.title(&Item::Node(id));
        let bypass = self.core.graph().nodes.get(&id).is_some_and(|n| n.bypass);
        let beginner = self.schema(id).is_some_and(|s| s.beginner);
        let text = format!(
            "{}{}{}",
            if beginner { "★ " } else { "" },
            title,
            if bypass { "  (bypassed)" } else { "" }
        );
        let r = ui
            .add(egui::Label::new(egui::RichText::new(text).strong()).sense(egui::Sense::click()));
        if r.clicked() {
            self.core.selected = Some(id);
            self.cv.selected_group = None;
        }
        if self.core.solo == Some(id) {
            ui.colored_label(Color32::from_rgb(230, 159, 0), "◉");
        }
    }

    fn has_body(&mut self, item: &Item) -> bool {
        match item {
            Item::Node(n) => self.core.thumbs.contains_key(n),
            Item::Group(_) => true,
            Item::Header(_) => false,
        }
    }

    fn show_body(
        &mut self,
        node: SId,
        _inputs: &[InPin],
        _outputs: &[OutPin],
        ui: &mut Ui,
        snarl: &mut Snarl<Item>,
    ) {
        let id = match snarl[node] {
            Item::Node(id) => id,
            Item::Group(c) => {
                groups_ui::group_body(self.core, self.cv, c, ui);
                return;
            }
            Item::Header(_) => return,
        };
        if let Some(t) = self.core.thumbs.get(&id) {
            let r = ui.add(
                egui::Image::new(t)
                    .fit_to_exact_size(egui::vec2(96.0, 96.0))
                    .sense(egui::Sense::click()),
            );
            let r = r.on_hover_text(
                "Click: show this node in the viewport (solo). Click again to show the output.",
            );
            if r.clicked() {
                self.core.solo = if self.core.solo == Some(id) {
                    None
                } else {
                    Some(id)
                };
                self.core.cook_rev += 1;
            }
        }
    }

    #[allow(refining_impl_trait)]
    fn show_input(&mut self, pin: &InPin, ui: &mut Ui, snarl: &mut Snarl<Item>) -> PinInfo {
        self.pin(snarl[pin.id.node], pin.id.input, true, ui)
    }

    #[allow(refining_impl_trait)]
    fn show_output(&mut self, pin: &OutPin, ui: &mut Ui, snarl: &mut Snarl<Item>) -> PinInfo {
        self.pin(snarl[pin.id.node], pin.id.output, false, ui)
    }

    fn connect(&mut self, from: &OutPin, to: &InPin, snarl: &mut Snarl<Item>) {
        if self.read_only {
            return;
        }
        let (Some(from), Some(to)) = (
            self.out_ref(snarl[from.id.node], from.id.output),
            self.in_ref(snarl[to.id.node], to.id.input),
        ) else {
            return;
        };
        let (_, out_kind) = groups_ui::pin_info(self.core, from, false);
        let (_, in_kind) = groups_ui::pin_info(self.core, to, true);
        if !in_kind.accepts(out_kind) {
            self.core.status = "Those pins carry different kinds of data. Only Height → Mask converts automatically.".into();
            return;
        }
        if let Some(existing) = self.core.graph().input_wire(to) {
            self.core
                .pending
                .push(Action::Disconnect { wire: existing });
        }
        self.core.pending.push(Action::Connect {
            wire: Wire { from, to },
        });
    }

    fn disconnect(&mut self, from: &OutPin, to: &InPin, snarl: &mut Snarl<Item>) {
        if self.read_only {
            return;
        }
        if let (Some(from), Some(to)) = (
            self.out_ref(snarl[from.id.node], from.id.output),
            self.in_ref(snarl[to.id.node], to.id.input),
        ) {
            self.core.pending.push(Action::Disconnect {
                wire: Wire { from, to },
            });
        }
    }

    fn drop_inputs(&mut self, pin: &InPin, snarl: &mut Snarl<Item>) {
        if self.read_only {
            return;
        }
        if let Some(to) = self.in_ref(snarl[pin.id.node], pin.id.input)
            && let Some(w) = self.core.graph().input_wire(to)
        {
            self.core.pending.push(Action::Disconnect { wire: w });
        }
    }

    fn drop_outputs(&mut self, pin: &OutPin, snarl: &mut Snarl<Item>) {
        if self.read_only {
            return;
        }
        let item = snarl[pin.id.node];
        let Some(from) = self.out_ref(item, pin.id.output) else {
            return;
        };
        let g = self.core.graph();
        // On a collapsed box only the wires leaving the group are its pin's wires.
        let inside = match item {
            Item::Group(c) => g.group_nodes(c),
            _ => BTreeSet::new(),
        };
        let ws: Vec<Wire> = g
            .outputs_of(from.node)
            .filter(|w| w.from == from && !inside.contains(&w.to.node))
            .copied()
            .collect();
        for w in ws {
            self.core.pending.push(Action::Disconnect { wire: w });
        }
    }

    fn has_graph_menu(&mut self, _pos: egui::Pos2, _snarl: &mut Snarl<Item>) -> bool {
        !self.read_only
    }

    fn show_graph_menu(&mut self, pos: egui::Pos2, ui: &mut Ui, _snarl: &mut Snarl<Item>) {
        ui.set_min_width(260.0);
        ui.label("Add a node");
        let r = ui.text_edit_singleline(&mut self.core.search);
        r.request_focus();
        ui.checkbox(&mut self.core.beginner_palette, "Beginner palette (★)")
            .on_hover_text("Show only the starred nodes. Off in Standard mode by default.");
        let hits: Vec<(String, String, String)> = self
            .core
            .registry
            .search(&self.core.search, self.core.beginner_palette)
            .into_iter()
            .take(14)
            .map(|s| (s.type_id.clone(), s.label.clone(), s.help.clone()))
            .collect();
        egui::ScrollArea::vertical()
            .max_height(320.0)
            .show(ui, |ui| {
                for (type_id, label, help) in hits {
                    if ui.button(&label).on_hover_text(help).clicked() {
                        groups_ui::add_node_in_view(self.core, self.cv.view, &type_id, pos);
                        self.core.search.clear();
                        ui.close();
                    }
                }
            });
        if groups_ui::allowed(self.core.mode, GroupOp::Edit) {
            ui.separator();
            groups_ui::insert_menu(self.core, self.cv, pos, ui);
        }
    }

    fn has_node_menu(&mut self, item: &Item) -> bool {
        match item {
            Item::Node(_) => !self.read_only,
            Item::Group(_) | Item::Header(_) => true,
        }
    }

    fn show_node_menu(
        &mut self,
        node: SId,
        _inputs: &[InPin],
        _outputs: &[OutPin],
        ui: &mut Ui,
        snarl: &mut Snarl<Item>,
    ) {
        let id = match snarl[node] {
            Item::Node(id) => id,
            Item::Group(c) | Item::Header(c) => {
                groups_ui::group_menu(self.core, self.cv, c, self.read_only, ui);
                return;
            }
        };
        let bypass = self.core.graph().nodes.get(&id).is_some_and(|n| n.bypass);
        if ui
            .button(if self.core.solo == Some(id) {
                "Stop solo"
            } else {
                "Solo in viewport"
            })
            .clicked()
        {
            self.core.solo = if self.core.solo == Some(id) {
                None
            } else {
                Some(id)
            };
            self.core.cook_rev += 1;
            ui.close();
        }
        if ui
            .button(if bypass { "Un-bypass" } else { "Bypass" })
            .clicked()
        {
            self.core.pending.push(Action::SetBypass {
                node: id,
                old: bypass,
                new: !bypass,
            });
            ui.close();
        }
        if ui.button("Set as output").clicked() {
            let old = self.core.graph().output;
            self.core
                .pending
                .push(Action::SetOutput { old, new: Some(id) });
            ui.close();
        }
        if ui.button("Show me (help)").clicked() {
            self.core.selected = Some(id);
            self.core.status = self
                .schema(id)
                .map(|s| format!("{}: {}", s.label, s.help))
                .unwrap_or_default();
            ui.close();
        }
        if ui.button("Remove").clicked() {
            self.core.remove_node(id);
            ui.close();
        }
    }

    fn node_frame(
        &mut self,
        default: egui::Frame,
        node: SId,
        _inputs: &[InPin],
        _outputs: &[OutPin],
        snarl: &Snarl<Item>,
    ) -> egui::Frame {
        let highlight = egui::Stroke::new(3.0, Color32::from_rgb(230, 159, 0));
        let selected = egui::Stroke::new(2.0, Color32::from_rgb(86, 180, 233));
        match snarl[node] {
            Item::Node(id) => {
                if self.core.hovered.or(self.core.highlight) == Some(id) {
                    default.stroke(highlight)
                } else if self.core.selected == Some(id) {
                    default.stroke(selected)
                } else {
                    default
                }
            }
            Item::Group(c) | Item::Header(c) => {
                let g = self.core.graph();
                let Some(grp) = g.groups.get(&c) else {
                    return default;
                };
                let colour = groups_ui::group_colour(grp);
                if self.core.hovered.or(self.core.highlight).is_some_and(|h| {
                    matches!(snarl[node], Item::Group(_)) && g.group_nodes(c).contains(&h)
                }) {
                    default.stroke(highlight)
                } else if self.cv.selected_group == Some(c) {
                    default.stroke(selected)
                } else {
                    default.stroke(egui::Stroke::new(2.0, colour))
                }
            }
        }
    }

    fn final_node_rect(
        &mut self,
        node: SId,
        rect: egui::Rect,
        _ui: &mut Ui,
        snarl: &mut Snarl<Item>,
    ) {
        self.cv.rects.insert(snarl[node], rect);
    }

    fn draw_background(
        &mut self,
        background: Option<&egui_snarl::ui::BackgroundPattern>,
        viewport: &egui::Rect,
        snarl_style: &SnarlStyle,
        style: &egui::Style,
        painter: &egui::Painter,
        _snarl: &Snarl<Item>,
    ) {
        if let Some(b) = background {
            b.draw(viewport, snarl_style, style, painter);
        }
        let g = self.core.graph();
        for (id, rect) in &self.cv.frames {
            let Some(grp) = g.groups.get(id) else {
                continue;
            };
            let c = groups_ui::group_colour(grp);
            let stroke = if self.cv.selected_group == Some(*id) {
                egui::Stroke::new(2.5, Color32::from_rgb(86, 180, 233))
            } else {
                egui::Stroke::new(1.5, c)
            };
            painter.rect(
                *rect,
                8.0,
                Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), 36),
                stroke,
                egui::StrokeKind::Inside,
            );
        }
    }

    fn current_transform(
        &mut self,
        to_global: &mut egui::emath::TSTransform,
        _snarl: &mut Snarl<Item>,
    ) {
        if let Some(r) = self.cv.look_at.take() {
            let ui = self.canvas_rect;
            let scaling = (ui.width() / r.width().max(1.0))
                .min(ui.height() / r.height().max(1.0))
                .clamp(0.3, 1.0)
                * 0.9;
            *to_global = egui::emath::TSTransform::new(
                ui.center().to_vec2() - r.center().to_vec2() * scaling,
                scaling,
            );
        }
    }
}

/// Place each expanded group's title bar at the top of its frame (frames come from last
/// frame's layout), unless one is being dragged.
fn layout_frames(app: &mut TirApp) {
    let g = app.core.graph();
    let force = app.core.mode == crate::Mode::Learning;
    let exclude = if app.core.mode.advanced() {
        app.canvas.dragging.clone()
    } else {
        BTreeSet::new()
    };
    app.canvas.frames =
        groups_ui::frame_rects(g, app.canvas.view, force, &app.canvas.rects, &exclude);
    if app.canvas.header_drag.is_some() {
        return;
    }
    for (item, sid) in &app.canvas.sids {
        if let Item::Header(gid) = item
            && let Some(grp) = g.groups.get(gid)
            && let Some(info) = app.snarl.get_node_info_mut(*sid)
        {
            info.pos = groups_ui::header_pos(app.canvas.frames.get(gid), grp.pos);
        }
    }
}

pub fn show(app: &mut TirApp, ui: &mut Ui) {
    if app.core.mode == crate::Mode::Learning {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Graph").strong());
            ui.label("Right-click the canvas to add a node. Drag from a pin to wire. Click a thumbnail to solo it.");
        });
    }
    groups_ui::breadcrumb_bar(app, ui);
    let read_only = app.core.replay.is_some();
    layout_frames(app);
    let before: HashMap<SId, egui::Pos2> = app
        .snarl
        .nodes_pos_ids()
        .map(|(sid, pos, _)| (sid, pos))
        .collect();
    let canvas_rect = ui.available_rect_before_wrap();
    let mut viewer = Viewer {
        core: &mut app.core,
        cv: &mut app.canvas,
        read_only,
        canvas_rect,
    };
    SnarlWidget::new()
        .id_salt("tir-canvas")
        .style(SnarlStyle::new())
        .show(&mut app.snarl, &mut viewer, ui);
    let selected = SnarlWidget::new()
        .id_salt("tir-canvas")
        .get_selected_nodes(ui);
    app.canvas.selection = selected
        .iter()
        .filter_map(|sid| match app.snarl.get_node(*sid) {
            Some(Item::Node(n)) => Some(*n),
            _ => None,
        })
        .collect();
    if !read_only {
        sync_moves(app, ui, &before);
    }
    groups_ui::delete_dialog(app, ui.ctx());
}

/// Move everything inside expanded group `gid` on the canvas by `d` (its title bar was
/// dragged); the graph is updated once, when the drag ends.
fn shift_group_items(app: &mut TirApp, gid: GroupId, d: egui::Vec2) {
    let g = app.core.graph();
    let nodes = g.group_nodes(gid);
    for (item, sid) in &app.canvas.sids {
        let inside = match *item {
            Item::Node(n) => nodes.contains(&n),
            Item::Group(c) => g.group_within(c, gid),
            Item::Header(c) => c != gid && g.group_within(c, gid),
        };
        if inside && let Some(info) = app.snarl.get_node_info_mut(*sid) {
            info.pos += d;
        }
    }
}

/// One undo step for moving a whole expanded group by `d`.
fn group_move(g: &Graph, gid: GroupId, d: egui::Vec2) -> Option<Action> {
    let mut actions: Vec<Action> = g
        .group_nodes(gid)
        .into_iter()
        .filter_map(|n| {
            let old = g.nodes.get(&n)?.pos;
            Some(Action::MoveNode {
                node: n,
                old,
                new: [old[0] + d.x, old[1] + d.y],
            })
        })
        .collect();
    actions.extend(
        g.groups
            .values()
            .filter(|c| g.group_within(c.id, gid))
            .map(|c| {
                let mut new = c.clone();
                new.pos = [c.pos[0] + d.x, c.pos[1] + d.y];
                Action::SetGroup {
                    old: c.clone(),
                    new,
                }
            }),
    );
    (!actions.is_empty()).then(|| Action::Group {
        label: "Move group".into(),
        actions,
    })
}

/// Sync what was dragged on the canvas back to the graph: node moves (coalesced per drag),
/// collapsed boxes, whole groups by their title bar, and (Advanced) membership on release.
fn sync_moves(app: &mut TirApp, ui: &Ui, before: &HashMap<SId, egui::Pos2>) {
    let primary_down = ui.input(|i| i.pointer.primary_down());
    let mut header_moves = vec![];
    for (sid, pos, item) in app.snarl.nodes_pos_ids() {
        if let Item::Header(gid) = item
            && let Some(b) = before.get(&sid)
            && (pos - *b).length() > 0.0
        {
            header_moves.push((*gid, pos - *b));
        }
    }
    for (gid, d) in header_moves {
        shift_group_items(app, gid, d);
        app.canvas.header_drag = match app.canvas.header_drag {
            Some((g0, total)) if g0 == gid => Some((gid, total + d)),
            _ => Some((gid, d)),
        };
    }
    let g = &app.core.project.graph;
    let (skip_nodes, skip_group) = match app.canvas.header_drag {
        Some((gid, _)) => (g.group_nodes(gid), Some(gid)),
        None => (BTreeSet::new(), None),
    };
    let mut moves = vec![];
    for (_, pos, item) in app.snarl.nodes_pos_ids() {
        match *item {
            Item::Node(id) => {
                if skip_nodes.contains(&id) {
                    continue;
                }
                if let Some(n) = g.nodes.get(&id)
                    && (n.pos[0] - pos.x).abs() + (n.pos[1] - pos.y).abs() > 0.5
                {
                    moves.push(Action::MoveNode {
                        node: id,
                        old: n.pos,
                        new: [pos.x, pos.y],
                    });
                    if primary_down {
                        app.canvas.dragging.insert(id);
                    }
                }
            }
            Item::Group(c) => {
                if skip_group.is_some_and(|s| g.group_within(c, s)) {
                    continue;
                }
                if let Some(grp) = g.groups.get(&c)
                    && (grp.pos[0] - pos.x).abs() + (grp.pos[1] - pos.y).abs() > 0.5
                {
                    let mut new = grp.clone();
                    new.pos = [pos.x, pos.y];
                    moves.push(Action::SetGroup {
                        old: grp.clone(),
                        new,
                    });
                }
            }
            Item::Header(_) => {}
        }
    }
    for m in moves {
        app.core.apply(m);
    }
    if primary_down {
        return;
    }
    if let Some((gid, d)) = app.canvas.header_drag.take()
        && let Some(a) = group_move(&app.core.project.graph, gid, d)
    {
        app.core.apply(a);
    }
    let dragged = std::mem::take(&mut app.canvas.dragging);
    if dragged.is_empty() || !groups_ui::allowed(app.core.mode, GroupOp::Edit) {
        return;
    }
    let g = &app.core.project.graph;
    let moved: Vec<(NodeId, egui::Pos2)> = dragged
        .iter()
        .filter_map(|n| {
            let centre = app.canvas.rects.get(&Item::Node(*n)).map(|r| r.center());
            centre
                .or_else(|| g.nodes.get(n).map(|x| egui::pos2(x.pos[0], x.pos[1])))
                .map(|c| (*n, c))
        })
        .collect();
    let frames = groups_ui::frame_rects(g, app.canvas.view, false, &app.canvas.rects, &dragged);
    if let Some(a) = groups_ui::membership_change(g, app.canvas.view, &moved, &frames) {
        app.core.apply(a);
    }
}

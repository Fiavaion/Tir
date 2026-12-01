//! Node canvas on egui-snarl. The project graph is the source of truth; the snarl is rebuilt
//! from it whenever the structure (or the group level shown) changes, and edits made on the
//! canvas are queued as actions. Groups are drawn as frames or collapsed boxes (groups_ui).

use crate::actions::{self, Clipboard, Command};
use crate::groups_ui::{self, CanvasView, Item, Rep};
use crate::menus::{self, CanvasPick};
use crate::{Core, TirApp};
use egui::{Color32, Ui};
use egui_snarl::ui::{PinInfo, SnarlStyle, SnarlViewer, SnarlWidget};
use egui_snarl::{InPin, InPinId, NodeId as SId, OutPin, OutPinId, Snarl};
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use tir_core::{Action, DataKind, Graph, GroupId, NodeId, PinRef, Registry, Value, Wire};

pub fn kind_colour(k: DataKind) -> Color32 {
    // Colour-blind-safe (Okabe–Ito): blue, grey, orange, reddish purple.
    match k {
        DataKind::Height => Color32::from_rgb(0, 114, 178),
        DataKind::Mask => Color32::from_rgb(150, 150, 150),
        DataKind::Colour => Color32::from_rgb(230, 159, 0),
        DataKind::Direction => Color32::from_rgb(204, 121, 167),
    }
}

/// Bring the snarl in line with the level `view` shows (`None` = the whole graph): nodes at
/// this level, a box for each collapsed group, a title bar for each expanded one, and the
/// wires between them. Wires into or out of a collapsed group attach to its derived pins.
///
/// Items still shown keep their snarl id, so the canvas selection stays on the same items, and
/// take their position from the graph. New items are added before gone ones are removed, so no
/// new item takes over the id of a removed (perhaps selected) one.
pub fn update_snarl(
    snarl: &mut Snarl<Item>,
    g: &Graph,
    view: Option<GroupId>,
) -> (HashMap<Item, SId>, HashMap<GroupId, groups_ui::DerivedPins>) {
    let mut want: Vec<(Item, egui::Pos2)> = vec![];
    for (id, n) in &g.nodes {
        if groups_ui::node_rep(g, view, *id) == Rep::Node(*id) {
            want.push((Item::Node(*id), egui::pos2(n.pos[0], n.pos[1])));
        }
    }
    let mut pins = HashMap::new();
    for (id, grp) in &g.groups {
        let item = match groups_ui::group_rep(g, view, *id) {
            Rep::Collapsed(c) if c == *id => {
                pins.insert(*id, groups_ui::derived_pins(g, *id));
                Item::Group(*id)
            }
            Rep::Expanded(_) => Item::Header(*id),
            _ => continue,
        };
        want.push((item, egui::pos2(grp.pos[0], grp.pos[1])));
    }
    let have: HashMap<Item, SId> = snarl.node_ids().map(|(sid, item)| (*item, sid)).collect();
    let mut map: HashMap<Item, SId> = HashMap::new();
    for (item, pos) in want {
        let sid = match have.get(&item) {
            Some(&sid) => {
                if let Some(info) = snarl.get_node_info_mut(sid) {
                    info.pos = pos;
                }
                sid
            }
            None => snarl.insert_node(pos, item),
        };
        map.insert(item, sid);
    }
    for (item, sid) in have {
        if !map.contains_key(&item) {
            snarl.remove_node(sid);
        }
    }
    let old_wires: Vec<(OutPinId, InPinId)> = snarl.wires().collect();
    for (from, to) in old_wires {
        snarl.disconnect(from, to);
    }
    let end = |p: PinRef, input: bool| -> Option<(Item, usize)> {
        match groups_ui::node_rep(g, view, p.node) {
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
            snarl.connect(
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
    (map, pins)
}

/// Bring the snarl up to date when the graph's structure or the level shown changed.
pub fn sync_snarl(app: &mut TirApp) {
    sync_canvas(&mut app.core, &mut app.snarl, &mut app.canvas);
}

pub(crate) fn sync_canvas(core: &mut Core, snarl: &mut Snarl<Item>, cv: &mut CanvasView) {
    if cv.loaded != core.load_count {
        cv.reset(core.load_count);
        // Another project: bring its graph into view. The canvas keeps its own pan and zoom,
        // which would otherwise still look where the last project was.
        cv.enter(core.graph(), None);
    }
    cv.validate(core.graph());
    // A node selected anywhere (the canvas, a panel, a lesson) replaces a selected group.
    if core.selected != cv.seen_selected {
        if core.selected.is_some() {
            cv.selected_group = None;
        }
        cv.seen_selected = core.selected;
    }
    let key = (core.structure_rev, cv.view);
    if cv.built == Some(key) {
        return;
    }
    let (sids, pins) = update_snarl(snarl, core.graph(), cv.view);
    cv.sids = sids;
    cv.pins = pins;
    let sids = &cv.sids;
    cv.rects.retain(|item, _| sids.contains_key(item));
    cv.built = Some(key);
    // A node not shown as a node at this level cannot stay selected (Delete would remove it
    // unseen), nor soloed when it is outside the level altogether.
    let rep = |core: &Core, n: NodeId| groups_ui::node_rep(core.graph(), cv.view, n);
    if let Some(n) = core.selected
        && rep(core, n) != Rep::Node(n)
    {
        core.selected = None;
        cv.seen_selected = None;
    }
    if let Some(n) = core.solo
        && rep(core, n) == Rep::Hidden
    {
        core.solo = None;
        core.cook_rev += 1;
    }
}

/// Hillshade for Height, grey for Mask, RGB for Colour (FR-G2); for Direction, the hue says
/// which way the land runs and the brightness how strongly.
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
        Value::Direction(d) => {
            let rgb: Vec<u8> = d
                .data
                .iter()
                .flat_map(|v| tir_nodes::direction::preview_rgb(*v))
                .collect();
            egui::ColorImage::from_rgb([d.w as usize, d.h as usize], &rgb)
        }
    }
}

/// Why a wire from an output of kind `from` into an input of kind `to` is refused.
/// `mask_only`: the input takes a Mask and nothing else (Rivers' Guide).
pub(crate) fn refusal(from: DataKind, to: DataKind, mask_only: bool) -> &'static str {
    if from == DataKind::Direction || to == DataKind::Direction {
        "A Direction says which way the land runs: it goes only into a Direction input (on the noise nodes, Warp and Mountain)."
    } else if mask_only {
        "This input takes a Mask only, such as a Path's Mask or a painted mask. A height here would send the river along the highest land."
    } else {
        "Those pins carry different kinds of data. Only Height ➡ Mask works, through a Normalize put in between."
    }
}

/// The step that wires `from` into `to`, replacing the wire already in `to`: one undo step,
/// checked on a copy of the graph, so a refused wire (one that makes a loop) leaves the old
/// wire in place. A Height into a Mask input goes through a new Normalize, in the same step
/// (`tir_core::height_mask`); the second value is then that note for the status line.
pub(crate) fn wire_action(
    g: &Graph,
    registry: &tir_core::Registry,
    from: PinRef,
    to: PinRef,
) -> Result<(Action, Option<String>), String> {
    let existing = g.input_wire(to);
    let mut free = g.clone();
    if let Some(w) = existing {
        free.wires.remove(&w);
    }
    let (steps, inserted) = tir_core::height_mask::connect_steps(&free, registry, from, to)?;
    let mut actions: Vec<Action> = existing
        .map(|wire| Action::Disconnect { wire })
        .into_iter()
        .collect();
    actions.extend(steps);
    let action = if actions.len() == 1 {
        actions.remove(0)
    } else {
        Action::Group {
            label: "Connect".into(),
            actions,
        }
    };
    action.apply(&mut g.clone()).map_err(|e| e.to_string())?;
    let note = inserted.then(|| {
        tir_core::height_mask::inserted_note(
            &tir_core::height_mask::node_name(g, registry, from.node),
            &tir_core::height_mask::node_name(g, registry, to.node),
        )
    });
    Ok((action, note))
}

/// Flag glyphs on a node's header: View, Bypass, Output, Freeze, and the lock badge.
const VIEW_GLYPH: &str = "👁";
const BYPASS_GLYPH: &str = "⏭";
const OUTPUT_GLYPH: &str = "🏁";
const FREEZE_GLYPH: &str = "❄";
const LOCK_GLYPH: &str = "🔒";
const WARN_GLYPH: &str = "⚠";
/// The Freeze flag's and menu item's tooltip.
const FREEZE_TIP: &str = "Freeze: keep this node's result as it is now, whatever changes upstream. The result is saved with the project.";

/// Width of the key settings on a node's body.
const BODY_WIDTH: f32 = 180.0;

/// One flag on a node's header: a small square toggle, filled when on and outlined when off
/// (its state is never colour alone). A screen reader hears `name` and on or off.
fn flag(
    ui: &mut Ui,
    on: bool,
    enabled: bool,
    glyph: &str,
    name: &str,
    tip: &str,
) -> egui::Response {
    let size = egui::vec2(18.0, 18.0);
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, r) = ui.allocate_exact_size(size, sense);
    r.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, enabled, on, name));
    if ui.is_rect_visible(rect) {
        let v = ui.visuals();
        let (fill, stroke, text) = if on {
            (
                v.selection.bg_fill,
                egui::Stroke::new(1.5, v.selection.stroke.color),
                v.strong_text_color(),
            )
        } else {
            (
                Color32::TRANSPARENT,
                egui::Stroke::new(1.0, v.weak_text_color()),
                v.weak_text_color(),
            )
        };
        let stroke = if r.hovered() && enabled {
            egui::Stroke::new(stroke.width + 0.5, v.strong_text_color())
        } else {
            stroke
        };
        ui.painter()
            .rect(rect, 3.0, fill, stroke, egui::StrokeKind::Inside);
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            glyph,
            egui::FontId::proportional(11.0),
            text,
        );
    }
    r.on_hover_text(format!("{tip} ({})", if on { "on" } else { "off" }))
}

/// A badge on a node's header that shows a state it cannot change from there.
fn badge(ui: &mut Ui, glyph: &str, name: &str, tip: &str) -> egui::Response {
    let r = ui.add(egui::Label::new(glyph).sense(egui::Sense::hover()));
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, name));
    r.on_hover_text(tip)
}

struct Viewer<'a> {
    core: &'a mut Core,
    cv: &'a mut CanvasView,
    /// What was copied, for the menus' Paste entries.
    clip: &'a Clipboard,
    /// The node types, shared with `core` (schemas borrowed from here copy nothing).
    registry: Arc<Registry>,
    read_only: bool,
    /// Where the canvas is on screen, to frame a group after looking inside it.
    canvas_rect: egui::Rect,
    /// View ▸ Settings on nodes.
    settings_on_nodes: bool,
    /// Commands chosen on the canvas this frame, run once the canvas is drawn.
    commands: Vec<Command>,
    /// The node "Bake to image" was chosen for this frame, started once the canvas is drawn.
    bake: Option<NodeId>,
    /// A bake is running, so the menu entry is off.
    baking: bool,
    /// Where the first output pin's row of the node being drawn ends (see `pin`).
    out_edge: f32,
}

impl Viewer<'_> {
    fn schema(&self, id: NodeId) -> Option<&tir_core::NodeSchema> {
        let g = self.core.graph();
        g.nodes
            .get(&id)
            .and_then(|n| self.registry.schema(&n.type_id))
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

    /// True when `p`, shown on canvas item `item`, is a collapsed group's Mask pin.
    fn is_group_mask_pin(&self, item: Item, p: PinRef) -> bool {
        matches!(item, Item::Group(c) if crate::masks_ui::mask_pin(self.core.graph(), c) == Some(p))
    }

    /// True (and says why in the status bar) when `p` on `item` is a group's Mask pin and
    /// this mode may not change masks: wiring into it or unwiring it are both refused.
    fn mask_pin_locked(&mut self, item: Item, p: PinRef) -> bool {
        let locked = self.is_group_mask_pin(item, p) && !self.core.mode.advanced();
        if locked {
            self.core.status = crate::masks_ui::NEEDS_ADVANCED.into();
        }
        locked
    }

    /// Whether `n` shows key settings on its body (none with View ▸ Settings on nodes off).
    fn has_body_settings(&self, n: NodeId) -> bool {
        self.settings_on_nodes
            && self
                .schema(n)
                .is_some_and(|s| s.key_params().next().is_some())
    }

    /// The flag strip at the start of node `id`'s header. Learning shows View and Bypass, and
    /// Freeze only on a frozen node, so it can be unfrozen there.
    fn flags(&mut self, id: NodeId, title: &str, ui: &mut Ui) {
        let g = self.core.graph();
        let Some(n) = g.nodes.get(&id) else {
            return;
        };
        let (bypass, frozen) = (n.bypass, n.frozen);
        let output = g.result_node() == Some(id);
        let view = self.core.solo == Some(id);
        let enabled = !self.read_only;
        let tip_view = "View: show only this node in the viewport for now. Not saved.";
        let r = flag(
            ui,
            view,
            enabled,
            VIEW_GLYPH,
            &format!("View {title}"),
            tip_view,
        );
        #[cfg(feature = "film")]
        crate::film::mark_part(ui, Item::Node(id), crate::film::Part::View, r.rect);
        if r.clicked() {
            self.commands.push(Command::ToggleView(id));
        }
        let tip = "Bypass: pass the input straight through, as if this node were not there";
        let r = flag(
            ui,
            bypass,
            enabled,
            BYPASS_GLYPH,
            &format!("Bypass {title}"),
            tip,
        );
        #[cfg(feature = "film")]
        crate::film::mark_part(ui, Item::Node(id), crate::film::Part::Bypass, r.rect);
        if r.clicked() {
            self.commands.push(Command::ToggleBypass(id));
        }
        let mode = self.core.mode;
        let tip = "Output: the project's result, saved with it and built and exported";
        // Shown on (as the result) with no saved output, a click saves it as the output.
        if actions::offers_output(mode) {
            let r = flag(
                ui,
                output,
                enabled,
                OUTPUT_GLYPH,
                &format!("Output {title}"),
                tip,
            );
            #[cfg(feature = "film")]
            crate::film::mark_part(ui, Item::Node(id), crate::film::Part::Output, r.rect);
            if r.clicked() {
                self.commands.push(Command::SetOutput(id));
            }
        }
        if !actions::offers_freeze(mode, frozen) {
            return;
        }
        let r = flag(
            ui,
            frozen,
            enabled,
            FREEZE_GLYPH,
            &format!("Freeze {title}"),
            FREEZE_TIP,
        );
        #[cfg(feature = "film")]
        crate::film::mark_part(ui, Item::Node(id), crate::film::Part::Freeze, r.rect);
        if r.clicked() {
            self.commands.push(Command::ToggleFreeze(id));
        }
    }

    /// Node `id`'s key settings under its thumbnail, edited as in the node panel (one undo
    /// step per drag). Locked or frozen nodes show them greyed out.
    fn key_settings(&mut self, id: NodeId, ui: &mut Ui) {
        let registry = self.registry.clone();
        let g = self.core.graph();
        let Some(node) = g.nodes.get(&id) else {
            return;
        };
        let Some(schema) = registry.schema(&node.type_id) else {
            return;
        };
        let locked = g.is_locked(id);
        let enabled = !self.read_only && !locked && !node.frozen;
        let values: Vec<tir_core::ParamValue> = schema
            .key_params()
            .map(|ps| actions::value_of(node, ps))
            .collect();
        let why = if node.frozen {
            Some(crate::FROZEN)
        } else if locked {
            Some(crate::locked_message(self.core.mode))
        } else {
            None
        };
        ui.spacing_mut().item_spacing.y = 2.0;
        for (ps, mut v) in schema.key_params().zip(values) {
            let label = ui.label(egui::RichText::new(&ps.label).small());
            label.on_hover_text(why.unwrap_or(&ps.help));
            let control_id = egui::Id::new(("node-setting", id, &ps.name));
            let changed = ui
                .horizontal(|ui| {
                    crate::param_row::param_control(ui, control_id, ps, &mut v, enabled, BODY_WIDTH)
                })
                .inner;
            if let Some(why) = crate::param_row::refusal(ui, control_id) {
                ui.label(egui::RichText::new(why).small().color(crate::theme::NOTICE));
            }
            if changed && enabled {
                crate::details::commit_param(self.core, id, ps, v);
            }
            // A typed value, a released drag or a click is finished: the next edit is its own
            // step, as in the details panel.
            if crate::param_row::edit_ended(ui, control_id) {
                self.core.project.history.seal();
            }
            if crate::param_row::browse_requested(ui, control_id) {
                self.commands.push(Command::BrowseFile {
                    node: id,
                    param: ps.name.clone(),
                });
            }
        }
    }

    /// True when node `n` is not shown at this level (outside the group being looked inside).
    fn outside(&self, n: NodeId) -> bool {
        groups_ui::node_rep(self.core.graph(), self.cv.view, n) == Rep::Hidden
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
                    format!("⬅ {name}"),
                    Some("Wired from outside this group.".into()),
                );
            }
            if !input
                && g.outputs_of(p.node)
                    .any(|w| w.from.pin == p.pin && self.outside(w.to.node))
            {
                return (
                    format!("{name} ➡"),
                    Some("Wired to nodes outside this group.".into()),
                );
            }
        }
        let tip = (input && name == tir_core::EFFECT_MASK_PIN)
            .then(|| tir_core::EFFECT_MASK_HELP.to_string());
        (name, tip)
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
        let (_name, kind) = groups_ui::pin_info(self.core, p, input);
        #[cfg(feature = "film")]
        crate::film::mark_pin(ui, item, input, i, &_name, kind);
        // A group's Mask pin sits apart from its other inputs.
        let mask_pin = input && self.is_group_mask_pin(item, p);
        if mask_pin {
            ui.add_space(10.0);
        }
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
        let text = if mask_pin {
            egui::RichText::new(label).strong()
        } else {
            egui::RichText::new(label)
        };
        // egui-snarl means to keep a pin's width clear for an output's circle, but in the row's
        // right-to-left layout the room it reserves lands right of the row: the label runs on
        // under the circle ("heigh●"), and that rect widens the column, so each row starts
        // further right than the one above. So every output label is drawn where the first
        // row's would be, a pin's width (snarl's default size) further left.
        let r = if input {
            ui.label(text)
        } else {
            if i == 0 {
                self.out_edge = ui.max_rect().right();
            }
            let drift = ui.max_rect().right() - self.out_edge;
            let pin = ui.spacing().interact_size.y * 0.6;
            let mut room = ui.max_rect();
            // The cursor, not the row's rect: snarl has already moved it past its reserve.
            room.max.x = ui.cursor().right() - drift - pin;
            let b = egui::UiBuilder::new().max_rect(room).layout(*ui.layout());
            ui.scope_builder(b, |ui| ui.label(text)).inner
        };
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
            Item::Node(n) => match self.core.graph().nodes.get(&n) {
                Some(node) => actions::node_title(node, self.schema(n)),
                None => "?".into(),
            },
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
        ui.spacing_mut().item_spacing.x = 2.0;
        self.flags(id, &title, ui);
        ui.add_space(4.0);
        let g = self.core.graph();
        let (bypass, frozen) = g
            .nodes
            .get(&id)
            .map_or((false, false), |n| (n.bypass, n.frozen));
        let hidden = !bypass && g.is_bypassed(id);
        let locked = g.is_locked(id);
        let output = g.result_node() == Some(id);
        let beginner = self.schema(id).is_some_and(|s| s.beginner);
        // The flags show bypass, output and freeze; a hidden group has no flag here.
        let text = format!(
            "{}{}{}",
            if beginner { "★ " } else { "" },
            title,
            if hidden { "  (hidden)" } else { "" },
        );
        // A screen reader hears every state the flags and badges show.
        let states = [
            (bypass, "bypassed"),
            (hidden, "hidden"),
            (locked, "locked"),
            (frozen, "frozen"),
            (self.core.node_warnings.contains_key(&id), "has a warning"),
            (output, "the output"),
            (self.core.solo == Some(id), "in the viewport"),
        ];
        let spoken: String = std::iter::once(title.clone())
            .chain(states.iter().filter(|s| s.0).map(|s| s.1.to_string()))
            .collect::<Vec<_>>()
            .join(", ");
        #[cfg(feature = "film")]
        let drawn = text.clone();
        let r = ui
            .add(egui::Label::new(egui::RichText::new(text).strong()).sense(egui::Sense::click()));
        #[cfg(feature = "film")]
        crate::film::mark_title(ui, Item::Node(id), r.rect, drawn);
        r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &spoken));
        if r.clicked() {
            self.commands.push(Command::OpenSettings(id));
        }
        // The title takes clicks, so it opens the node's menu itself.
        if !self.read_only {
            r.context_menu(|ui| self.show_node_menu(node, &[], &[], ui, snarl));
        }
        if locked {
            let tip = format!(
                "Locked: its settings, wiring and place cannot be changed. {}",
                crate::locked_message(self.core.mode)
            );
            let _r = badge(ui, LOCK_GLYPH, "Locked", &tip);
            #[cfg(feature = "film")]
            crate::film::mark_part(ui, Item::Node(id), crate::film::Part::Lock, _r.rect);
        }
        if let Some(w) = self.core.node_warnings.get(&id) {
            badge(ui, WARN_GLYPH, "Warning", &w.join(" "));
        }
    }

    fn has_body(&mut self, item: &Item) -> bool {
        match item {
            Item::Node(n) => self.core.thumbs.contains_key(n) || self.has_body_settings(*n),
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
        let settings = self.has_body_settings(id);
        let frozen = self.core.graph().nodes.get(&id).is_some_and(|n| n.frozen);
        ui.vertical(|ui| {
            if let Some(t) = self.core.thumbs.get(&id) {
                let r = ui.add(
                    egui::Image::new(t)
                        .fit_to_exact_size(egui::vec2(96.0, 96.0))
                        .sense(egui::Sense::click()),
                );
                #[cfg(feature = "film")]
                crate::film::mark_part(ui, Item::Node(id), crate::film::Part::Thumbnail, r.rect);
                if frozen {
                    // A frost veil and a snowflake in the corner: this picture is held.
                    let p = ui.painter();
                    p.rect_filled(r.rect, 0.0, Color32::from_white_alpha(40));
                    let at = r.rect.right_top() + egui::vec2(-10.0, 10.0);
                    p.circle_filled(at, 9.0, Color32::from_black_alpha(160));
                    p.text(
                        at,
                        egui::Align2::CENTER_CENTER,
                        FREEZE_GLYPH,
                        egui::FontId::proportional(12.0),
                        Color32::WHITE,
                    );
                }
                let r = r.on_hover_text(if frozen {
                    "Frozen: this result is held. Click: show this node in the viewport (View)."
                } else {
                    "Click: show this node in the viewport (View). Click again to show the output."
                });
                if r.clicked() {
                    self.commands.push(Command::ToggleView(id));
                }
            }
            if settings {
                self.key_settings(id, ui);
            }
        });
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
        let to_item = snarl[to.id.node];
        let (Some(from), Some(to)) = (
            self.out_ref(snarl[from.id.node], from.id.output),
            self.in_ref(to_item, to.id.input),
        ) else {
            return;
        };
        let (_, out_kind) = groups_ui::pin_info(self.core, from, false);
        let (_, in_kind) = groups_ui::pin_info(self.core, to, true);
        let pin = groups_ui::input_schema(self.core, to);
        if !pin
            .as_ref()
            .map_or(in_kind.accepts(out_kind), |p| p.accepts(out_kind))
        {
            let mask_only = pin.is_some_and(|p| p.mask_only);
            self.core.status = refusal(out_kind, in_kind, mask_only).into();
            return;
        }
        if self.mask_pin_locked(to_item, to) {
            return;
        }
        match wire_action(self.core.graph(), &self.core.registry, from, to) {
            Ok((a, note)) => {
                self.core.pending.push(a);
                if let Some(note) = note {
                    self.core.status = note;
                }
            }
            Err(e) => self.core.status = e,
        }
    }

    fn disconnect(&mut self, from: &OutPin, to: &InPin, snarl: &mut Snarl<Item>) {
        if self.read_only {
            return;
        }
        let to_item = snarl[to.id.node];
        if let (Some(from), Some(to)) = (
            self.out_ref(snarl[from.id.node], from.id.output),
            self.in_ref(to_item, to.id.input),
        ) && !self.mask_pin_locked(to_item, to)
        {
            self.core.pending.push(Action::Disconnect {
                wire: Wire { from, to },
            });
        }
    }

    fn drop_inputs(&mut self, pin: &InPin, snarl: &mut Snarl<Item>) {
        if self.read_only {
            return;
        }
        let item = snarl[pin.id.node];
        if let Some(to) = self.in_ref(item, pin.id.input)
            && !self.mask_pin_locked(item, to)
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
        // A group's Mask pin is a wire into its masking node; outside Advanced it stays.
        let g = self.core.graph();
        let locked = !self.core.mode.advanced();
        let mask_pins: BTreeSet<PinRef> = if locked {
            g.groups
                .keys()
                .filter_map(|&c| crate::masks_ui::mask_pin(g, c))
                .collect()
        } else {
            BTreeSet::new()
        };
        let mut kept = false;
        for w in ws {
            if mask_pins.contains(&w.to) {
                kept = true;
                continue;
            }
            self.core.pending.push(Action::Disconnect { wire: w });
        }
        if kept {
            self.core.status = crate::masks_ui::NEEDS_ADVANCED.into();
        }
    }

    fn has_graph_menu(&mut self, _pos: egui::Pos2, _snarl: &mut Snarl<Item>) -> bool {
        !self.read_only
    }

    fn show_graph_menu(&mut self, pos: egui::Pos2, ui: &mut Ui, _snarl: &mut Snarl<Item>) {
        // egui-snarl hands over the menu's top-left corner, which is above the right-click when
        // the menu opens upward: place things where the canvas was right-clicked instead.
        let pos = self.right_clicked_at(ui).unwrap_or(pos);
        let group_tools = self.core.mode.advanced();
        match menus::canvas_menu(ui, self.core, self.clip, pos, group_tools) {
            Some(CanvasPick::Add(type_id)) => {
                groups_ui::add_node_in_view(self.core, self.cv.view, &type_id, pos);
                self.core.search.clear();
            }
            Some(CanvasPick::Command(c)) => self.commands.push(c),
            None => {}
        }
        if group_tools {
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
        if let Some(c) = menus::node_menu(ui, self.core, self.clip, id) {
            self.commands.push(c);
        }
        if crate::bake::offered(self.core, id) {
            let why = if self.core.replay.is_some() {
                Some("Exit Replay to change the project".to_string())
            } else if self.baking {
                Some("A bake is running".to_string())
            } else {
                crate::bake::refusal(self.core.graph(), &self.registry, id)
            };
            ui.separator();
            if ui
                .add_enabled(why.is_none(), egui::Button::new(crate::bake::BAKE))
                .on_hover_text(crate::bake::HELP)
                .on_disabled_hover_text(why.unwrap_or_default())
                .clicked()
            {
                self.bake = Some(id);
                ui.close();
            }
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
        ui: &mut Ui,
        snarl: &mut Snarl<Item>,
    ) {
        let item = snarl[node];
        self.cv.rects.insert(item, rect);
        // A click anywhere on a node (not a drag) selects it and shows its settings.
        if let Item::Node(id) = item
            && clicked_inside(ui, rect)
        {
            self.commands.push(Command::OpenSettings(id));
        }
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
        self.cv.shown_at = Some((self.canvas_rect, to_global.translation, to_global.scaling));
    }
}

impl Viewer<'_> {
    /// Where the canvas was right-clicked to open the menu drawn in `ui`, in canvas points:
    /// egui keeps the pointer's position from the click under the menu's id.
    fn right_clicked_at(&self, ui: &Ui) -> Option<egui::Pos2> {
        let at = egui::Popup::position_of_id(ui.ctx(), ui.layer_id().id)?;
        let (_, offset, scale) = self.cv.shown_at?;
        Some(egui::emath::TSTransform::new(offset, scale).inverse() * at)
    }
}

/// Place each expanded group's title bar at the top of its frame (frames come from last
/// frame's layout), unless one is being dragged.
fn layout_frames(core: &Core, snarl: &mut Snarl<Item>, cv: &mut CanvasView) {
    let g = core.graph();
    let exclude = if core.mode.advanced() {
        cv.dragging.clone()
    } else {
        BTreeSet::new()
    };
    cv.frames = groups_ui::frame_rects(g, cv.view, &cv.rects, &exclude);
    if cv.header_drag.is_some() {
        return;
    }
    for (item, sid) in &cv.sids {
        if let Item::Header(gid) = item
            && let Some(grp) = g.groups.get(gid)
            && let Some(info) = snarl.get_node_info_mut(*sid)
        {
            info.pos = groups_ui::header_pos(cv.frames.get(gid), grp.pos);
        }
    }
}

pub fn show(app: &mut TirApp, ui: &mut Ui) {
    if app.core.mode == crate::Mode::Learning {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Graph").strong());
            ui.label("Right-click the canvas to add a node. Drag from a pin to wire. Click a thumbnail to view it.");
        });
    }
    groups_ui::breadcrumb_bar(app, ui);
    let read_only = app.core.replay.is_some();
    layout_frames(&app.core, &mut app.snarl, &mut app.canvas);
    let before: HashMap<SId, egui::Pos2> = app
        .snarl
        .nodes_pos_ids()
        .map(|(sid, pos, _)| (sid, pos))
        .collect();
    let canvas_rect = ui.available_rect_before_wrap();
    let registry = app.core.registry.clone();
    let baking = app.bake.is_some();
    let mut viewer = Viewer {
        core: &mut app.core,
        cv: &mut app.canvas,
        clip: &app.inspector.clip,
        registry,
        read_only,
        canvas_rect,
        settings_on_nodes: app.settings_on_nodes,
        commands: vec![],
        bake: None,
        baking,
        out_edge: 0.0,
    };
    SnarlWidget::new()
        .id_salt("tir-canvas")
        .style(SnarlStyle::new())
        .show(&mut app.snarl, &mut viewer, ui);
    let mut commands = viewer.commands;
    let bake = viewer.bake;
    commands.dedup();
    for c in commands {
        actions::run(app, c);
    }
    if let Some(id) = bake {
        crate::bake::start(app, id);
    }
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
        let primary_down = ui.input(|i| i.pointer.primary_down());
        sync_moves(
            &mut app.core,
            &mut app.snarl,
            &mut app.canvas,
            primary_down,
            &before,
        );
    }
    groups_ui::delete_dialog(app, ui.ctx());
    crate::details::rename_modal(app, ui.ctx());
}

/// True when a click (not a drag) landed inside `rect`, a node's rectangle in `ui`'s own
/// (zoomed and panned) coordinates, on the part of the canvas on screen and with nothing
/// drawn over it there.
fn clicked_inside(ui: &Ui, rect: egui::Rect) -> bool {
    let Some(pos) = ui.input(|i| {
        i.pointer
            .primary_clicked()
            .then(|| i.pointer.interact_pos())
            .flatten()
    }) else {
        return false;
    };
    let ctx = ui.ctx();
    // The canvas is a sublayer of its panel's layer: anything in front of it (a menu, a
    // window) is on a layer of another order.
    if ctx.layer_id_at(pos).map(|l| l.order) != Some(ui.layer_id().order) {
        return false;
    }
    let local = ctx
        .layer_transform_to_global(ui.layer_id())
        .map_or(pos, |t| t.inverse() * pos);
    ui.clip_rect().contains(local) && rect.contains(local)
}

/// Move everything inside expanded group `gid` on the canvas by `d` (its title bar was
/// dragged); the graph is updated once, when the drag ends.
fn shift_group_items(
    g: &Graph,
    snarl: &mut Snarl<Item>,
    cv: &CanvasView,
    gid: GroupId,
    d: egui::Vec2,
) {
    let nodes = g.group_nodes(gid);
    for (item, sid) in &cv.sids {
        let inside = match *item {
            Item::Node(n) => nodes.contains(&n),
            Item::Group(c) => g.group_within(c, gid),
            Item::Header(c) => c != gid && g.group_within(c, gid),
        };
        if inside && let Some(info) = snarl.get_node_info_mut(*sid) {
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

/// Sync what was dragged on the canvas back to the graph when the button is released: the
/// nodes and collapsed boxes moved, with any change of group membership (Advanced), as one
/// undo step, and a whole group moved by its title bar as another. Only items that moved on
/// the canvas this frame (compared with `before`) count as dragged, so an undo or redo that
/// leaves the snarl out of step with the graph is never turned into a new edit.
pub(crate) fn sync_moves(
    core: &mut Core,
    snarl: &mut Snarl<Item>,
    cv: &mut CanvasView,
    primary_down: bool,
    before: &HashMap<SId, egui::Pos2>,
) {
    let mut header_moves = vec![];
    for (sid, pos, item) in snarl.nodes_pos_ids() {
        if let Item::Header(gid) = item
            && let Some(b) = before.get(&sid)
            && (pos - *b).length() > 0.0
        {
            header_moves.push((*gid, pos - *b));
        }
    }
    for (gid, d) in header_moves {
        shift_group_items(&core.project.graph, snarl, cv, gid, d);
        cv.header_drag = match cv.header_drag {
            Some((g0, total)) if g0 == gid => Some((gid, total + d)),
            _ => Some((gid, d)),
        };
    }
    let g = &core.project.graph;
    let (skip_nodes, skip_group) = match cv.header_drag {
        Some((gid, _)) => (g.group_nodes(gid), Some(gid)),
        None => (BTreeSet::new(), None),
    };
    let starting = cv.dragging.is_empty() && cv.dragged_boxes.is_empty();
    for (sid, pos, item) in snarl.nodes_pos_ids() {
        if before.get(&sid).is_none_or(|b| *b == pos) {
            continue;
        }
        match *item {
            Item::Node(id) if !skip_nodes.contains(&id) => {
                cv.dragging.insert(id);
            }
            Item::Group(c) if !skip_group.is_some_and(|s| g.group_within(c, s)) => {
                cv.dragged_boxes.insert(c);
            }
            _ => {}
        }
    }
    if starting && (!cv.dragging.is_empty() || !cv.dragged_boxes.is_empty()) {
        // This frame's frames were laid out before anything moved.
        cv.drag_frames = Some(cv.frames.clone());
    }
    if primary_down {
        return;
    }
    if let Some((gid, d)) = cv.header_drag.take()
        && let Some(a) = group_move(&core.project.graph, gid, d)
    {
        core.apply(a);
    }
    let nodes = std::mem::take(&mut cv.dragging);
    let boxes = std::mem::take(&mut cv.dragged_boxes);
    let frames = cv.drag_frames.take();
    let (action, note) = drag_action(core, snarl, cv, &nodes, &boxes, frames);
    if let Some(a) = action {
        core.apply(a);
    }
    if let Some(note) = note {
        core.status = note;
    }
}

/// The one undo step for a finished drag of `nodes` and `boxes`, and a status note.
fn drag_action(
    core: &Core,
    snarl: &Snarl<Item>,
    cv: &CanvasView,
    nodes: &BTreeSet<NodeId>,
    boxes: &BTreeSet<GroupId>,
    frames: Option<std::collections::BTreeMap<GroupId, egui::Rect>>,
) -> (Option<Action>, Option<String>) {
    let g = &core.project.graph;
    let pos_of = |item: Item| {
        let info = snarl.get_node_info(*cv.sids.get(&item)?)?;
        Some(info.pos)
    };
    let far = |a: [f32; 2], b: egui::Pos2| (a[0] - b.x).abs() + (a[1] - b.y).abs() > 0.5;
    let mut actions = vec![];
    for n in nodes {
        if let (Some(node), Some(pos)) = (g.nodes.get(n), pos_of(Item::Node(*n)))
            && far(node.pos, pos)
        {
            actions.push(Action::MoveNode {
                node: *n,
                old: node.pos,
                new: [pos.x, pos.y],
            });
        }
    }
    for c in boxes {
        if let (Some(grp), Some(pos)) = (g.groups.get(c), pos_of(Item::Group(*c)))
            && far(grp.pos, pos)
        {
            let mut new = grp.clone();
            new.pos = [pos.x, pos.y];
            actions.push(Action::SetGroup {
                old: grp.clone(),
                new,
            });
        }
    }
    let mut label = "Move".to_string();
    let mut note = None;
    if core.mode.advanced() && !nodes.is_empty() {
        let mut moved_graph = g.clone();
        for a in &actions {
            let _ = a.apply(&mut moved_graph);
        }
        let moved: Vec<(NodeId, egui::Rect)> = nodes
            .iter()
            .filter_map(|n| {
                let at = moved_graph.nodes.get(n)?.pos;
                let r = cv.rects.get(&Item::Node(*n)).copied().unwrap_or_else(|| {
                    egui::Rect::from_min_size(egui::pos2(at[0], at[1]), egui::Vec2::ZERO)
                });
                Some((*n, r))
            })
            .collect();
        let frames = frames.unwrap_or_else(|| cv.frames.clone());
        let m = groups_ui::membership_change(&moved_graph, cv.view, &moved, &frames);
        note = m.note;
        if let Some(a) = m.action {
            label = a.describe();
            match a {
                Action::Group { actions: inner, .. } => actions.extend(inner),
                a => actions.push(a),
            }
        }
    }
    let action = match actions.len() {
        0 => None,
        1 => actions.pop(),
        _ => Some(Action::Group { label, actions }),
    };
    (action, note)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Mode;
    use tir_core::Params;
    use tir_project::Project;

    fn pin(node: NodeId, pin: u16) -> PinRef {
        PinRef { node, pin }
    }

    /// Fix request T-004: output pin labels were cut by the node's right edge ("heigh",
    /// "hardn"). At the filming size no pin label of the graph's nodes may reach past the
    /// rect it is clipped to.
    #[test]
    fn no_pin_label_on_the_canvas_is_cut_off() {
        use crate::project_io::Replace;
        let _one = crate::test_support::one_app_at_a_time();
        let px = egui::vec2(2560.0, 1440.0);
        let Some(mut s) = crate::ui_shots::Shots::scaled(px, 1.5, None) else {
            return;
        };
        s.app.core.set_mode(Mode::Standard);
        s.app.picker.open = false;
        s.settle(120);
        for scene in ["caldera", "guided-range"] {
            s.app.core.mark_saved();
            s.app.confirm = None;
            s.open(Replace::Scene(scene.into()));
            s.settle(120);
            s.frames(20);
            let reg = tir_nodes::registry();
            let mut pins = std::collections::HashSet::new();
            for n in s.app.core.project.graph.nodes.values() {
                if let Some(sc) = reg.schema(&n.type_id) {
                    pins.extend(sc.inputs.iter().chain(&sc.outputs).map(|p| p.name.clone()));
                }
            }
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, s.size);
            let cut: Vec<String> = s
                .texts()
                .into_iter()
                .filter(|(t, r, c)| {
                    pins.contains(t)
                        && c.intersects(*r)
                        && screen.contains(c.intersect(*r).center())
                        && (r.max.x > c.max.x + 0.5 || r.min.x < c.min.x - 0.5)
                })
                .map(|(t, r, c)| format!("{t} {r:?} in {c:?}"))
                .collect();
            assert!(cut.is_empty(), "{scene}: cut pin labels: {cut:#?}");
            // Nor may a pin's circle be drawn over a label ("heigh●").
            let circles = s.circles();
            assert!(
                !circles.is_empty(),
                "{scene}: the pins are drawn as circles"
            );
            let covered: Vec<String> = s
                .texts()
                .into_iter()
                .filter(|(t, r, c)| {
                    pins.contains(t)
                        && c.intersects(*r)
                        && screen.contains(c.intersect(*r).center())
                })
                .filter(|(_, r, _)| {
                    circles
                        .iter()
                        .any(|&(p, rad)| rad < 15.0 && r.distance_to_pos(p) < rad - 0.5)
                })
                .map(|(t, r, _)| {
                    let near: Vec<_> = circles
                        .iter()
                        .filter(|&&(p, rad)| rad < 15.0 && r.distance_to_pos(p) < rad - 0.5)
                        .collect();
                    format!("{t} {r:?} {near:?}")
                })
                .collect();
            assert!(
                covered.is_empty(),
                "{scene}: pin circles over labels: {covered:#?}"
            );
        }
    }

    #[test]
    fn a_direction_pin_has_its_own_colour_and_its_own_refusal() {
        use DataKind::*;
        let colours = [Height, Mask, Colour, Direction].map(kind_colour);
        for (i, a) in colours.iter().enumerate() {
            assert!(colours[i + 1..].iter().all(|b| b != a), "{colours:?}");
        }
        for k in [Height, Mask, Colour] {
            assert!(!k.accepts(Direction) && !Direction.accepts(k));
            assert!(refusal(Direction, k, false).contains("Direction input"));
            assert!(refusal(k, Direction, false).contains("Direction input"));
        }
        assert!(refusal(Colour, Height, false).contains("Only Height"));
        // Rivers' Guide takes only a Mask: a Height gets its own reason, a Direction its usual one.
        assert!(refusal(Height, Mask, true).contains("takes a Mask only"));
        assert!(refusal(Colour, Mask, true).contains("takes a Mask only"));
        assert!(refusal(Direction, Mask, true).contains("Direction input"));
        // What the canvas checks: the pin's own rule, so the Guide refuses a Height.
        let guide = tir_nodes::registry().schema("rivers").unwrap().inputs[1].clone();
        assert!(guide.accepts(Mask) && !guide.accepts(Height) && !guide.accepts(Colour));
        // Its preview: hue for the way it runs, dark where it has no strength.
        let mut d = tir_core::DirectionField::new(2, 1, tir_core::Extent::square(10.0));
        d.data[1] = [0.0, 1.0, 1.0];
        let img = thumbnail_image(&Value::Direction(std::sync::Arc::new(d)));
        assert_eq!(img.size, [2, 1]);
        assert_eq!(img.pixels[0], Color32::from_rgb(0, 0, 0));
        assert_ne!(img.pixels[1], Color32::from_rgb(0, 0, 0));
    }

    /// a → b → c → d and a lone e: Banks = {b, c} (entry b:0, exit c:0) expanded, and
    /// Hill = {e} collapsed.
    fn setup() -> (Core, [NodeId; 5], GroupId, GroupId) {
        let mut g = Graph::new();
        let ids = [
            [0.0, 0.0],
            [200.0, 0.0],
            [400.0, 0.0],
            [600.0, 0.0],
            [0.0, 400.0],
        ]
        .map(|p| g.add_node("t", Params::new(), p));
        for w in ids[..4].windows(2) {
            g.connect(pin(w[0], 0), pin(w[1], 0)).unwrap();
        }
        let banks = g.next_group_id();
        tir_core::groups::group_nodes(&g, &tir_nodes::registry(), "Banks", &ids[1..3])
            .unwrap()
            .apply(&mut g)
            .unwrap();
        let hill = g.next_group_id();
        tir_core::groups::group_nodes(&g, &tir_nodes::registry(), "Hill", &ids[4..])
            .unwrap()
            .apply(&mut g)
            .unwrap();
        let h = g.groups.get_mut(&hill).unwrap();
        h.collapsed = true;
        h.pos = [0.0, 400.0];
        let mut p = Project::new("t");
        p.graph = g;
        let core = Core::new(p, tir_nodes::shared_registry(), Mode::Advanced);
        (core, ids, banks, hill)
    }

    /// The canvas without a window: the snarl and its view state.
    #[derive(Default)]
    struct Canvas {
        snarl: Snarl<Item>,
        cv: CanvasView,
    }

    impl Canvas {
        /// One frame of the app's update, with an optional drag of one item by `d` while the
        /// button is `down`.
        fn frame(&mut self, core: &mut Core, drag: Option<(Item, egui::Vec2)>, down: bool) {
            sync_canvas(core, &mut self.snarl, &mut self.cv);
            layout_frames(core, &mut self.snarl, &mut self.cv);
            let before: HashMap<SId, egui::Pos2> = self
                .snarl
                .nodes_pos_ids()
                .map(|(sid, pos, _)| (sid, pos))
                .collect();
            if let Some((item, d)) = drag {
                let sid = self.cv.sids[&item];
                self.snarl.get_node_info_mut(sid).unwrap().pos += d;
            }
            // What final_node_rect records while the widget draws.
            for (_, pos, item) in self.snarl.nodes_pos_ids() {
                self.cv.rects.insert(
                    *item,
                    egui::Rect::from_min_size(pos, egui::vec2(100.0, 80.0)),
                );
            }
            sync_moves(core, &mut self.snarl, &mut self.cv, down, &before);
            for a in std::mem::take(&mut core.pending) {
                core.apply(a);
            }
            sync_canvas(core, &mut self.snarl, &mut self.cv);
        }

        /// Press, drag `item` by `d`, release.
        fn drag(&mut self, core: &mut Core, item: Item, d: egui::Vec2) {
            self.frame(core, Some((item, d)), true);
            self.frame(core, None, false);
        }
    }

    #[test]
    fn undo_gets_past_a_box_move_to_a_group_delete() {
        let (mut core, [_, b, c, _, _], banks, hill) = setup();
        let mut cv = Canvas::default();
        cv.frame(&mut core, None, false);
        let del = groups_ui::delete_group_and_nodes(&core.project.graph, banks).unwrap();
        core.apply(del);
        cv.frame(&mut core, None, false);
        cv.drag(&mut core, Item::Group(hill), egui::vec2(50.0, 0.0));
        assert_eq!(core.project.graph.groups[&hill].pos, [50.0, 400.0]);
        core.undo();
        cv.frame(&mut core, None, false);
        assert_eq!(core.project.graph.groups[&hill].pos, [0.0, 400.0]);
        assert!(
            core.project.history.can_redo(),
            "nothing re-applied the move"
        );
        core.undo();
        cv.frame(&mut core, None, false);
        assert!(core.project.graph.nodes.contains_key(&b));
        assert!(core.project.graph.nodes.contains_key(&c));
        assert!(core.project.graph.groups.contains_key(&banks));
        core.redo();
        cv.frame(&mut core, None, false);
        core.redo();
        cv.frame(&mut core, None, false);
        assert!(!core.project.graph.nodes.contains_key(&b));
        assert_eq!(core.project.graph.groups[&hill].pos, [50.0, 400.0]);
    }

    #[test]
    fn nudging_the_result_node_keeps_it_in_its_group() {
        let (mut core, [_, _, c, _, _], banks, _) = setup();
        let mut cv = Canvas::default();
        cv.frame(&mut core, None, false);
        cv.frame(&mut core, None, false);
        cv.drag(&mut core, Item::Node(c), egui::vec2(10.0, 0.0));
        let g = &core.project.graph;
        assert_eq!(g.nodes[&c].pos, [410.0, 0.0]);
        assert_eq!(g.group_of(c), Some(banks));
        assert_eq!(g.groups[&banks].exit, Some(pin(c, 0)));
    }

    #[test]
    fn dragging_a_node_into_a_frame_is_one_undo_step() {
        let (mut core, [a, ..], banks, _) = setup();
        let mut cv = Canvas::default();
        cv.frame(&mut core, None, false);
        cv.frame(&mut core, None, false);
        let before = core.project.graph.clone();
        // a's centre lands between b and c, inside the Banks frame.
        cv.frame(
            &mut core,
            Some((Item::Node(a), egui::vec2(150.0, 0.0))),
            true,
        );
        cv.frame(
            &mut core,
            Some((Item::Node(a), egui::vec2(100.0, 0.0))),
            true,
        );
        cv.frame(&mut core, None, false);
        assert_eq!(core.project.graph.group_of(a), Some(banks));
        assert_eq!(core.project.graph.nodes[&a].pos, [250.0, 0.0]);
        core.undo();
        assert_eq!(
            core.project.graph, before,
            "move and membership undo together"
        );
    }

    #[test]
    fn a_selected_node_that_is_no_longer_shown_is_deselected() {
        let (mut core, [a, b, ..], banks, _) = setup();
        let mut cv = Canvas::default();
        cv.frame(&mut core, None, false);
        core.selected = Some(b);
        let old = core.project.graph.groups[&banks].clone();
        let mut new = old.clone();
        new.collapsed = true;
        core.apply(Action::SetGroup { old, new });
        cv.frame(&mut core, None, false);
        assert_eq!(core.selected, None, "b is inside a collapsed box");
        // Looking inside Banks hides a: its selection and solo go.
        core.selected = Some(a);
        core.solo = Some(a);
        cv.frame(&mut core, None, false);
        cv.cv.enter(core.graph(), Some(banks));
        cv.frame(&mut core, None, false);
        assert_eq!(core.selected, None);
        assert_eq!(core.solo, None);
    }

    #[test]
    fn canvas_ids_follow_their_items_across_rebuilds() {
        let (mut core, [a, b, c, d, _], banks, _) = setup();
        let mut cv = Canvas::default();
        cv.frame(&mut core, None, false);
        let old = cv.cv.sids.clone();
        let gone = [
            old[&Item::Node(b)],
            old[&Item::Node(c)],
            old[&Item::Header(banks)],
        ];
        let old_group = core.project.graph.groups[&banks].clone();
        let mut new = old_group.clone();
        new.collapsed = true;
        core.apply(Action::SetGroup {
            old: old_group,
            new,
        });
        cv.frame(&mut core, None, false);
        let now = &cv.cv.sids;
        assert_eq!(now[&Item::Node(a)], old[&Item::Node(a)]);
        assert_eq!(now[&Item::Node(d)], old[&Item::Node(d)]);
        // The new box does not take over an id that a removed (maybe selected) item had.
        assert!(!gone.contains(&now[&Item::Group(banks)]));
        for (item, sid) in now {
            assert_eq!(cv.snarl.get_node(*sid), Some(item));
        }
    }

    #[test]
    fn loading_a_project_starts_the_canvas_fresh() {
        let (mut core, _, banks, _) = setup();
        let mut cv = Canvas::default();
        cv.frame(&mut core, None, false);
        cv.cv.enter(core.graph(), Some(banks));
        cv.cv.selected_group = Some(banks);
        cv.frame(&mut core, None, false);
        // Another project with a group of the same id.
        let (other, ..) = setup();
        core.load_project(other.project);
        cv.frame(&mut core, None, false);
        assert_eq!(cv.cv.view, None);
        assert_eq!(cv.cv.selected_group, None);
    }

    #[test]
    fn selecting_a_node_elsewhere_deselects_the_group() {
        let (mut core, [a, ..], banks, _) = setup();
        let mut cv = Canvas::default();
        cv.frame(&mut core, None, false);
        cv.cv.selected_group = Some(banks);
        core.selected = None;
        cv.frame(&mut core, None, false);
        assert_eq!(
            cv.cv.selected_group,
            Some(banks),
            "clicking a group keeps it"
        );
        core.selected = Some(a);
        cv.frame(&mut core, None, false);
        assert_eq!(cv.cv.selected_group, None);
    }

    #[test]
    fn rewiring_an_input_is_one_step_and_a_refused_wire_keeps_the_old_one() {
        let (mut core, [a, b, c, d, _], ..) = setup();
        let before = core.project.graph.clone();
        // d → b would close a loop b → c → d → b: refused, and a → b stays.
        let reg = core.registry.clone();
        assert!(wire_action(&core.project.graph, &reg, pin(d, 0), pin(b, 0)).is_err());
        // a → c replaces b → c in one undo step.
        let (act, note) = wire_action(&core.project.graph, &reg, pin(a, 0), pin(c, 0)).unwrap();
        assert!(note.is_none());
        core.apply(act);
        let g = &core.project.graph;
        assert_eq!(g.input_wire(pin(c, 0)).map(|w| w.from), Some(pin(a, 0)));
        core.undo();
        assert_eq!(core.project.graph, before);
    }

    #[test]
    fn a_height_wired_into_a_mask_input_gets_a_normalize_in_one_step() {
        let mut core = Core::new(
            tir_project::Project::new("t"),
            tir_nodes::shared_registry(),
            Mode::Standard,
        );
        let noise = core.add_node("fractal_noise", [0.0, 0.0]).unwrap();
        let plateau = core.add_node("plateau", [400.0, 0.0]).unwrap();
        let blend = core.add_node("blend", [400.0, 300.0]).unwrap();
        let before = core.project.graph.clone();
        let reg = core.registry.clone();
        let norm = NodeId(core.project.graph.next_id);
        let (act, note) =
            wire_action(&core.project.graph, &reg, pin(noise, 0), pin(plateau, 0)).unwrap();
        assert_eq!(
            note.as_deref(),
            Some(
                "Inserted Normalize between Fractal Noise and Plateau: a height used as a mask is scaled to 0–1, lowest land black and highest white."
            )
        );
        core.apply(act);
        let g = &core.project.graph;
        assert_eq!(g.nodes[&norm].type_id, "normalize");
        assert_eq!(g.nodes[&norm].pos, [200.0, 80.0]);
        assert_eq!(
            g.input_wire(pin(norm, 0)).map(|w| w.from),
            Some(pin(noise, 0))
        );
        assert_eq!(
            g.input_wire(pin(plateau, 0)).map(|w| w.from),
            Some(pin(norm, tir_core::height_mask::NORMALIZE_MASK_OUT))
        );
        core.undo();
        let mut now = core.project.graph.clone();
        now.next_id = before.next_id;
        assert_eq!(now, before, "one undo step takes it all back");
        // A Height into a Height input is a plain wire; a Mask into a Mask input too.
        let (act, note) =
            wire_action(&core.project.graph, &reg, pin(noise, 0), pin(blend, 0)).unwrap();
        assert!(note.is_none() && matches!(act, Action::Connect { .. }));
    }

    #[test]
    fn moving_a_group_by_its_title_is_one_step_without_a_recook() {
        let (mut core, [_, b, c, _, _], banks, _) = setup();
        let mut cv = Canvas::default();
        cv.frame(&mut core, None, false);
        cv.frame(&mut core, None, false);
        let rev = core.cook_rev;
        let len = core.project.history.log.len();
        cv.drag(&mut core, Item::Header(banks), egui::vec2(0.0, 30.0));
        let g = &core.project.graph;
        assert_eq!(g.nodes[&b].pos, [200.0, 30.0]);
        assert_eq!(g.nodes[&c].pos, [400.0, 30.0]);
        assert_eq!(core.project.history.log.len(), len + 1);
        assert_eq!(core.cook_rev, rev, "a move does not recook");
    }

    #[test]
    fn learning_mode_shows_groups_as_they_are_and_edits_inside_them() {
        let (mut core, [_, b, c, _, _], banks, hill) = setup();
        core.mode = Mode::Learning;
        let mut cv = Canvas::default();
        cv.frame(&mut core, None, false);
        // Banks is expanded, so its nodes show as nodes; Hill stays a collapsed box.
        assert!(cv.cv.sids.contains_key(&Item::Header(banks)));
        assert!(cv.cv.sids.contains_key(&Item::Node(b)));
        assert!(cv.cv.sids.contains_key(&Item::Group(hill)));
        // Looking inside, collapsing and editing a node in the group all work.
        cv.cv.enter(core.graph(), Some(banks));
        cv.frame(&mut core, None, false);
        assert!(cv.cv.sids.contains_key(&Item::Node(c)));
        // (A note: the test nodes have no schema, so their settings are refused as unknown.)
        core.apply(tir_core::Action::SetNote {
            node: c,
            old: String::new(),
            new: "edited".into(),
        });
        assert_eq!(core.graph().nodes[&c].note, "edited");
        cv.cv.enter(core.graph(), None);
        groups_ui::set_collapsed(&mut core, &cv.cv, banks, true);
        cv.frame(&mut core, None, false);
        assert!(core.graph().groups[&banks].collapsed);
        assert!(cv.cv.sids.contains_key(&Item::Group(banks)));
    }

    #[test]
    fn a_locked_node_cannot_be_moved_or_changed_and_says_why() {
        let (mut core, [a, b, ..], banks, _) = setup();
        let mut cv = Canvas::default();
        cv.frame(&mut core, None, false);
        cv.frame(&mut core, None, false);
        let old = core.project.graph.groups[&banks].clone();
        let mut new = old.clone();
        new.locked = true;
        core.apply(Action::SetGroup { old, new });
        let before = core.project.graph.clone();
        let steps = core.project.history.log.len();
        cv.drag(&mut core, Item::Node(b), egui::vec2(40.0, 0.0));
        assert_eq!(core.project.graph, before, "the move was refused");
        assert_eq!(core.status, crate::LOCKED);
        let sid = cv.cv.sids[&Item::Node(b)];
        assert_eq!(
            cv.snarl.get_node_info(sid).unwrap().pos,
            egui::pos2(200.0, 0.0),
            "back where it was"
        );
        core.set_param(b, "v", tir_core::ParamValue::Float(3.0));
        core.remove_node(b);
        assert_eq!(core.project.graph, before);
        assert_eq!(core.project.history.log.len(), steps);
        // Nodes outside it still move.
        core.status.clear();
        cv.drag(&mut core, Item::Node(a), egui::vec2(10.0, 0.0));
        assert_eq!(core.graph().nodes[&a].pos, [10.0, 0.0]);
        // Undo takes the lock off again.
        core.undo();
        core.undo();
        assert!(!core.graph().is_locked(b));
    }

    use crate::panels::tests::{Seen, app, click_with, find, frame_with, has, type_text};

    /// Where the canvas's own layer is kept for the test (`ctx` data).
    const LAYER: &str = "test-canvas-layer";

    /// One frame of the app's canvas, as `update` runs it: sync, draw, apply what was queued.
    fn draw(app: &mut TirApp, ui: &mut Ui) {
        // The snarl draws on a layer of its own, panned and zoomed to frame the graph.
        let layer = egui::LayerId::new(
            ui.layer_id().order,
            ui.id().with(egui::Id::new("tir-canvas")),
        );
        ui.ctx()
            .data_mut(|d| d.insert_temp(egui::Id::new(LAYER), layer));
        sync_snarl(app);
        show(app, ui);
        for a in std::mem::take(&mut app.core.pending) {
            app.core.apply(a);
        }
    }

    /// Two frames of the canvas; every named widget, placed where it is on screen.
    fn canvas(app: &mut TirApp, ctx: &egui::Context) -> Vec<Seen> {
        frame_with(draw, app, ctx, vec![]);
        let mut seen = frame_with(draw, app, ctx, vec![]);
        let layer: egui::LayerId = ctx.data(|d| d.get_temp(egui::Id::new(LAYER))).unwrap();
        if let Some(t) = ctx.layer_transform_to_global(layer) {
            for s in &mut seen {
                s.rect = t * s.rect;
            }
        }
        seen
    }

    fn click_flag(app: &mut TirApp, ctx: &egui::Context, name: &str) {
        let seen = canvas(app, ctx);
        click_with(draw, app, ctx, find(&seen, name, "CheckBox"));
    }

    fn flag_on(seen: &[Seen], name: &str) -> Option<bool> {
        seen.iter()
            .find(|s| s.name == name && s.role == "CheckBox")
            .and_then(|s| s.on)
    }

    fn label(app: &TirApp, type_id: &str) -> String {
        app.core.registry.schema(type_id).unwrap().label.clone()
    }

    #[test]
    fn each_flag_toggles_through_its_action_and_undoes() {
        let Some((_one, mut app)) = app() else {
            return;
        };
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let m = app.core.add_node("mountain", [0.0, 0.0]).unwrap();
        app.core.add_node("terrace", [400.0, 0.0]).unwrap();
        let (mt, tt) = (label(&app, "mountain"), label(&app, "terrace"));
        let node = |app: &TirApp| app.core.project.graph.nodes[&m].clone();
        // View: shows the node in the viewport for now; not an edit.
        let steps = app.core.project.history.log.len();
        click_flag(&mut app, &ctx, &format!("View {mt}"));
        assert_eq!(app.core.solo, Some(m));
        assert_eq!(
            flag_on(&canvas(&mut app, &ctx), &format!("View {mt}")),
            Some(true)
        );
        click_flag(&mut app, &ctx, &format!("View {mt}"));
        assert_eq!(app.core.solo, None);
        assert_eq!(
            app.core.project.history.log.len(),
            steps,
            "View is not saved"
        );
        // Bypass.
        click_flag(&mut app, &ctx, &format!("Bypass {mt}"));
        assert!(node(&app).bypass);
        app.core.undo();
        assert!(!node(&app).bypass);
        // Output: exactly one node shows it on.
        let seen = canvas(&mut app, &ctx);
        assert_eq!(flag_on(&seen, &format!("Output {mt}")), Some(false));
        assert_eq!(flag_on(&seen, &format!("Output {tt}")), Some(true));
        click_flag(&mut app, &ctx, &format!("Output {mt}"));
        assert_eq!(app.core.project.graph.output, Some(m));
        let seen = canvas(&mut app, &ctx);
        assert_eq!(flag_on(&seen, &format!("Output {mt}")), Some(true));
        assert_eq!(flag_on(&seen, &format!("Output {tt}")), Some(false));
        app.core.undo();
        assert_eq!(app.core.project.graph.output, None);
        // Freeze: held by the engine at the next cook; settings and bypass are refused.
        click_flag(&mut app, &ctx, &format!("Freeze {mt}"));
        assert!(node(&app).frozen);
        app.request_cook();
        assert!(app.engine.is_held(m));
        let before = node(&app);
        app.core
            .set_param(m, "height", tir_core::ParamValue::Float(10.0));
        assert_eq!(app.core.status, crate::FROZEN);
        click_flag(&mut app, &ctx, &format!("Bypass {mt}"));
        assert_eq!(node(&app), before, "unfreeze to edit");
        app.core.undo();
        assert!(!node(&app).frozen);
        app.request_cook();
        assert!(!app.engine.is_held(m));
    }

    /// Freeze or unfreeze `node` as one step.
    fn set_frozen(app: &mut TirApp, node: NodeId, new: bool) {
        app.core.apply(Action::SetFrozen {
            node,
            old: !new,
            new,
        });
    }

    /// Node `node`'s key and a hash of its bytes at a small size, after the app's own sync
    /// of the holds.
    fn cooked(app: &mut TirApp, node: NodeId) -> (u64, u64) {
        app.request_cook();
        let t = tir_core::CookTarget::square(32, app.core.project.meta.extent);
        let key = app.engine.keys(app.core.graph(), node, &t, None)[&node];
        let (v, _) = app
            .engine
            .cook(
                app.core.graph(),
                node,
                &t,
                &tir_core::CancelToken::new(),
                None,
            )
            .unwrap();
        let bytes: Vec<u8> = v[0]
            .field()
            .unwrap()
            .data
            .iter()
            .flat_map(|x| x.to_le_bytes())
            .collect();
        (key, tir_core::hash::fnv64(&bytes))
    }

    #[test]
    fn a_new_project_holds_nothing_over_from_the_last_one() {
        let Some((_one, mut app)) = app() else {
            return;
        };
        let freeze_mountain = |app: &mut TirApp, height: f32| {
            let m = app.core.add_node("mountain", [0.0, 0.0]).unwrap();
            app.core
                .set_param(m, "height", tir_core::ParamValue::Float(height));
            set_frozen(app, m, true);
            m
        };
        let m = freeze_mountain(&mut app, 500.0);
        let (old, _) = cooked(&mut app, m);
        app.core.load_project(Project::new("Untitled"));
        let m2 = freeze_mountain(&mut app, 2500.0);
        assert_eq!(m2, m, "the same id in the new project");
        let (new, _) = cooked(&mut app, m2);
        // What a fresh engine makes of the new project.
        let fresh = tir_core::Engine::new(app.core.registry.clone())
            .with_backend(app.engine.backend.clone());
        fresh.sync_frozen(app.core.graph());
        let t = tir_core::CookTarget::square(32, app.core.project.meta.extent);
        assert_ne!(new, old, "not the last project's Mountain");
        assert_eq!(new, fresh.keys(app.core.graph(), m2, &t, None)[&m2]);
    }

    #[test]
    fn undoing_an_unfreeze_gives_back_the_frozen_result() {
        let Some((_one, mut app)) = app() else {
            return;
        };
        let m = app.core.add_node("mountain", [0.0, 0.0]).unwrap();
        let t = app.core.add_node("terrace", [400.0, 0.0]).unwrap();
        app.core.apply(Action::Connect {
            wire: tir_core::Wire {
                from: pin(m, 0),
                to: pin(t, 0),
            },
        });
        set_frozen(&mut app, t, true);
        let held = cooked(&mut app, t);
        app.core
            .set_param(m, "height", tir_core::ParamValue::Float(3000.0));
        assert_eq!(cooked(&mut app, t), held, "frozen");
        set_frozen(&mut app, t, false);
        let live = cooked(&mut app, t);
        assert_ne!(live.0, held.0, "unfrozen, it reads the raised Mountain");
        app.core.undo();
        assert!(app.core.graph().nodes[&t].frozen);
        assert_eq!(cooked(&mut app, t), held, "undo gives back what it held");
        for _ in 0..2 {
            app.core.redo();
            assert_eq!(cooked(&mut app, t).0, live.0);
            app.core.undo();
            assert_eq!(cooked(&mut app, t), held);
        }
        // Undo the raise and the freeze, then redo both: the freeze holds the same again.
        app.core.undo();
        app.core.undo();
        assert!(!app.core.graph().nodes[&t].frozen);
        cooked(&mut app, t);
        app.core.redo();
        app.core.redo();
        assert_eq!(
            cooked(&mut app, t),
            held,
            "a redone freeze holds what it held"
        );
        // A frozen node deleted and brought back by undo keeps its result too.
        app.core.remove_node(t);
        cooked(&mut app, m);
        app.core.undo();
        assert_eq!(cooked(&mut app, t), held, "undo of a delete");
        // A fresh freeze after an edit holds the land as it is now.
        set_frozen(&mut app, t, false);
        app.core
            .set_param(m, "height", tir_core::ParamValue::Float(1200.0));
        set_frozen(&mut app, t, true);
        let now = cooked(&mut app, t);
        assert_ne!(now.0, held.0);
        set_frozen(&mut app, t, false);
        cooked(&mut app, t);
        app.core.undo();
        assert_eq!(cooked(&mut app, t), now, "the newest freeze, not the first");
    }

    #[test]
    fn a_frozen_result_is_saved_and_comes_back_when_the_project_reopens() {
        let Some((_one, mut app)) = app() else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("frozen.tir");
        // Small preview and build sizes keep the save's cooks quick.
        app.preview_res = 64;
        app.core.project.meta.build_res = 48;
        let m = app.core.add_node("mountain", [0.0, 0.0]).unwrap();
        let t = app.core.add_node("terrace", [400.0, 0.0]).unwrap();
        app.core.apply(Action::Connect {
            wire: tir_core::Wire {
                from: pin(m, 0),
                to: pin(t, 0),
            },
        });
        set_frozen(&mut app, t, true);
        let held = cooked(&mut app, t);
        app.core
            .set_param(m, "height", tir_core::ParamValue::Float(3000.0));
        app.start_save(dir.clone(), crate::project_io::Then::Nothing);
        app.finish_io();
        let file = dir.join("frozen").join(format!("{}.bin", t.0));
        assert!(file.is_file());
        let saved = tir_project::Project::load(&dir).unwrap();
        let sizes: Vec<u32> = saved.frozen[&t].iter().map(|r| r.target.w).collect();
        for s in [32, 64, 48] {
            assert!(sizes.contains(&s), "{sizes:?}");
        }

        // Reopened, the frozen node gives what it held, not the raised Mountain.
        let before = app.core.load_count;
        app.replace_project(crate::project_io::Replace::Path(dir.clone()));
        app.finish_io();
        assert_ne!(app.core.load_count, before, "reopened");
        assert_eq!(cooked(&mut app, t).1, held.1);
        set_frozen(&mut app, t, false);
        assert_ne!(
            cooked(&mut app, t).1,
            held.1,
            "unfrozen, it reads the raised Mountain"
        );
        app.core.undo();
        assert_eq!(
            cooked(&mut app, t).1,
            held.1,
            "undo gives the saved result back"
        );

        // Unfrozen and saved, the file goes.
        set_frozen(&mut app, t, false);
        app.save(false);
        app.finish_io();
        assert!(!file.exists());
    }

    #[test]
    fn dragging_a_slider_on_a_node_moves_the_value_not_the_node() {
        let Some((_one, mut app)) = app() else {
            return;
        };
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        app.settings_on_nodes = true;
        let id = app.core.add_node("mountain", [0.0, 0.0]).unwrap();
        let height = |app: &TirApp| app.core.graph().nodes[&id].params["height"].as_f32();
        let before = height(&app);
        let seen = canvas(&mut app, &ctx);
        let at = find(&seen, "Height", "Slider").center() - egui::vec2(10.0, 0.0);
        let to = at + egui::vec2(30.0, 0.0);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        for events in [
            vec![egui::Event::PointerMoved(at)],
            vec![button(at, true)],
            vec![egui::Event::PointerMoved(at + egui::vec2(15.0, 0.0))],
            vec![egui::Event::PointerMoved(to)],
            vec![button(to, false)],
            vec![],
        ] {
            frame_with(draw, &mut app, &ctx, events);
        }
        assert!(height(&app) > before, "{} after {before}", height(&app));
        assert_eq!(
            app.core.graph().nodes[&id].pos,
            [0.0, 0.0],
            "the node stays"
        );
    }

    #[test]
    fn the_shown_output_flag_saves_that_node_as_the_output() {
        let Some((_one, mut app)) = app() else {
            return;
        };
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let m = app.core.add_node("mountain", [0.0, 0.0]).unwrap();
        let mt = label(&app, "mountain");
        assert_eq!(app.core.graph().output, None);
        assert_eq!(
            flag_on(&canvas(&mut app, &ctx), &format!("Output {mt}")),
            Some(true),
            "shown as the result without being saved as the output"
        );
        click_flag(&mut app, &ctx, &format!("Output {mt}"));
        assert_eq!(app.core.graph().output, Some(m), "now saved");
        // Clicking the saved output again changes nothing.
        let steps = app.core.project.history.log.len();
        click_flag(&mut app, &ctx, &format!("Output {mt}"));
        assert_eq!(app.core.project.history.log.len(), steps);
    }

    /// Right-click the centre of `rect` and draw the menu that opens.
    fn right_click(app: &mut TirApp, ctx: &egui::Context, rect: egui::Rect) -> Vec<Seen> {
        let at = rect.center();
        let press = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: Default::default(),
        };
        for events in [
            vec![egui::Event::PointerMoved(at)],
            vec![press(true)],
            vec![press(false)],
        ] {
            frame_with(draw, app, ctx, events);
        }
        frame_with(draw, app, ctx, vec![]);
        frame_with(draw, app, ctx, vec![])
    }

    #[test]
    fn the_node_menu_freezes_like_the_flag_in_each_mode() {
        let Some((_one, mut app)) = app() else {
            return;
        };
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let m = app.core.add_node("mountain", [0.0, 0.0]).unwrap();
        let mt = label(&app, "mountain");
        let frozen = |app: &TirApp| app.core.graph().nodes[&m].frozen;
        for mode in [crate::Mode::Standard, crate::Mode::Advanced] {
            app.core.set_mode(mode);
            for (item, after) in [("Freeze", true), ("Unfreeze", false)] {
                let menu = node_menu_of(&mut app, &ctx, &mt);
                click_with(draw, &mut app, &ctx, find(&menu, item, "Button"));
                assert_eq!(frozen(&app), after, "{item} in {mode:?}");
            }
        }
        // Learning offers Freeze only to unfreeze, and no Output, as its flags do.
        app.core.set_mode(crate::Mode::Learning);
        let menu = node_menu_of(&mut app, &ctx, &mt);
        assert!(!has(&menu, "Freeze") && !has(&menu, "Set as output"));
        set_frozen(&mut app, m, true);
        let menu = node_menu_of(&mut app, &ctx, &mt);
        click_with(draw, &mut app, &ctx, find(&menu, "Unfreeze", "Button"));
        assert!(!frozen(&app));
    }

    /// Right-click the canvas title of the node called `title`; the menu that opens.
    fn node_menu_of(app: &mut TirApp, ctx: &egui::Context, title: &str) -> Vec<Seen> {
        let seen = canvas(app, ctx);
        let t = seen
            .iter()
            .find(|s| {
                s.role == "Label" && (s.name == title || s.name.starts_with(&format!("{title},")))
            })
            .unwrap_or_else(|| panic!("no title {title}"));
        right_click(app, ctx, t.rect)
    }

    #[test]
    fn the_node_menu_duplicates_copies_pastes_resets_and_renames_in_one_step_each() {
        let Some((_one, mut app)) = app() else {
            return;
        };
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let a = app.core.add_node("mountain", [0.0, 0.0]).unwrap();
        // Close enough to the first that both titles are on the test screen.
        let b = app.core.add_node("mountain", [220.0, 0.0]).unwrap();
        app.core.apply(Action::SetNote {
            node: b,
            old: String::new(),
            new: "Second".into(),
        });
        let height = |app: &TirApp, n| app.core.graph().nodes[&n].params["height"].as_f32();
        let start = height(&app, a);
        app.core
            .set_param_alone(a, "height", tir_core::ParamValue::Float(4321.0));
        app.core.project.history.seal();
        let mt = label(&app, "mountain");
        // Duplicate.
        let count = app.core.graph().nodes.len();
        let menu = node_menu_of(&mut app, &ctx, &mt);
        click_with(draw, &mut app, &ctx, find(&menu, "Duplicate", "Button"));
        assert_eq!(app.core.graph().nodes.len(), count + 1);
        app.core.undo();
        assert_eq!(app.core.graph().nodes.len(), count);
        // Copy settings from the first, paste onto the second.
        let menu = node_menu_of(&mut app, &ctx, &mt);
        click_with(draw, &mut app, &ctx, find(&menu, "Copy settings", "Button"));
        let menu = node_menu_of(&mut app, &ctx, "Second");
        click_with(
            draw,
            &mut app,
            &ctx,
            find(&menu, "Paste settings", "Button"),
        );
        assert_eq!(height(&app, b), 4321.0);
        app.core.undo();
        assert_eq!(height(&app, b), start, "Paste settings is one step");
        // Reset node.
        let menu = node_menu_of(&mut app, &ctx, &mt);
        click_with(draw, &mut app, &ctx, find(&menu, "Reset node", "Button"));
        assert_eq!(height(&app, a), start);
        app.core.undo();
        assert_eq!(height(&app, a), 4321.0, "Reset node is one step");
        // Rename: the box takes the keyboard; Enter gives the name.
        let menu = node_menu_of(&mut app, &ctx, &mt);
        click_with(draw, &mut app, &ctx, find(&menu, "Rename…", "Button"));
        frame_with(draw, &mut app, &ctx, vec![]);
        type_text(draw, &mut app, &ctx, "North ridge");
        assert_eq!(app.core.graph().nodes[&a].note, "North ridge");
        assert!(app.inspector.rename.is_none(), "the box closes");
        let seen = canvas(&mut app, &ctx);
        assert!(
            seen.iter().any(|s| s.name.starts_with("North ridge")),
            "titled by its name"
        );
        app.core.undo();
        assert_eq!(app.core.graph().nodes[&a].note, "", "Rename is one step");
    }

    #[test]
    fn the_empty_canvas_menu_pastes_a_copied_node_and_offers_frame_and_undo() {
        let Some((_one, mut app)) = app() else {
            return;
        };
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let a = app.core.add_node("mountain", [0.0, 0.0]).unwrap();
        crate::actions::run(&mut app, crate::actions::Command::CopyNodes(vec![a]));
        let seen = canvas(&mut app, &ctx);
        let t = seen
            .iter()
            .find(|s| s.role == "Label" && s.name.starts_with("Mountain"))
            .unwrap();
        // Well below the node, on the empty canvas.
        let empty = t.rect.translate(egui::vec2(0.0, 300.0));
        let menu = right_click(&mut app, &ctx, empty);
        for item in [
            "Auto-arrange",
            "Frame all",
            "Frame selected",
            "Undo",
            "Redo",
        ] {
            assert!(has(&menu, item), "{item}");
        }
        let count = app.core.graph().nodes.len();
        click_with(draw, &mut app, &ctx, find(&menu, "Paste node", "Button"));
        assert_eq!(app.core.graph().nodes.len(), count + 1);
        app.core.undo();
        assert_eq!(app.core.graph().nodes.len(), count, "Paste is one step");
    }

    #[test]
    fn learning_shows_a_frozen_nodes_flag_so_it_can_be_unfrozen() {
        let Some((_one, mut app)) = app() else {
            return;
        };
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let m = app.core.add_node("mountain", [0.0, 0.0]).unwrap();
        let mt = label(&app, "mountain");
        set_frozen(&mut app, m, true);
        app.core.set_mode(crate::Mode::Learning);
        let seen = canvas(&mut app, &ctx);
        assert_eq!(flag_on(&seen, &format!("Freeze {mt}")), Some(true));
        click_flag(&mut app, &ctx, &format!("Freeze {mt}"));
        assert!(!app.core.graph().nodes[&m].frozen);
        assert!(
            !has(&canvas(&mut app, &ctx), &format!("Freeze {mt}")),
            "hidden again once unfrozen"
        );
        assert!(crate::FROZEN.contains("right-click"));
    }

    #[test]
    fn learning_shows_view_and_bypass_flags_only() {
        let Some((_one, mut app)) = app() else {
            return;
        };
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        app.core.add_node("mountain", [0.0, 0.0]).unwrap();
        let mt = label(&app, "mountain");
        let names = |f: &str| format!("{f} {mt}");
        let seen = canvas(&mut app, &ctx);
        for f in ["View", "Bypass", "Output", "Freeze"] {
            assert!(has(&seen, &names(f)), "Standard shows {f}");
        }
        app.core.set_mode(crate::Mode::Learning);
        let seen = canvas(&mut app, &ctx);
        assert!(has(&seen, &names("View")) && has(&seen, &names("Bypass")));
        assert!(!has(&seen, &names("Output")) && !has(&seen, &names("Freeze")));
        // The header's spoken name carries the states the flags show.
        app.core.apply(Action::SetBypass {
            node: app.core.selected.unwrap(),
            old: false,
            new: true,
        });
        let seen = canvas(&mut app, &ctx);
        assert!(has(&seen, &format!("{mt}, bypassed, the output")));
    }

    #[test]
    fn a_key_setting_on_a_node_commits_one_step_that_undoes() {
        let Some((_one, mut app)) = app() else {
            return;
        };
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        app.settings_on_nodes = true;
        let id = app.core.add_node("mountain", [0.0, 0.0]).unwrap();
        let height = |app: &TirApp| app.core.graph().nodes[&id].params["height"].as_f32();
        let before = height(&app);
        let steps = app.core.project.history.log.len();
        let seen = canvas(&mut app, &ctx);
        click_with(draw, &mut app, &ctx, find(&seen, "Height", "SpinButton"));
        type_text(draw, &mut app, &ctx, "1.2 km");
        assert_eq!(height(&app), 1200.0);
        assert_eq!(app.core.project.history.log.len(), steps + 1);
        assert!(matches!(
            app.core.project.history.log.last().map(|e| &e.action),
            Some(Action::SetParam { .. })
        ));
        assert_eq!(app.core.graph().nodes[&id].pos, [0.0, 0.0], "no drag");
        // A second typed value is its own step: the first one ended its edit.
        let seen = canvas(&mut app, &ctx);
        click_with(draw, &mut app, &ctx, find(&seen, "Height", "SpinButton"));
        type_text(draw, &mut app, &ctx, "1.3 km");
        assert_eq!(height(&app), 1300.0);
        assert_eq!(app.core.project.history.log.len(), steps + 2);
        app.core.undo();
        assert_eq!(height(&app), 1200.0);
        app.core.undo();
        assert_eq!(height(&app), before);
        // View > Settings on nodes off: the node has no body left to show.
        app.settings_on_nodes = false;
        let seen = canvas(&mut app, &ctx);
        assert!(!has(&seen, "Height"));
    }

    #[test]
    fn only_advanced_can_unwire_a_groups_mask_pin() {
        let (mut core, [a, ..], banks, _) = setup();
        let mask =
            tir_core::groups::mask_group(core.graph(), &core.registry, banks, Some(pin(a, 0)))
                .unwrap();
        core.apply(mask);
        let mut g = core.project.graph.clone();
        g.groups.get_mut(&banks).unwrap().collapsed = true;
        core.project.graph = g;
        core.structure_rev += 1;
        let to = crate::masks_ui::mask_pin(core.graph(), banks).unwrap();
        let wired = core.graph().input_wire(to).unwrap();
        for mode in [Mode::Standard, Mode::Learning, Mode::Advanced] {
            core.mode = mode;
            let mut c = Canvas::default();
            c.frame(&mut core, None, false);
            let sid = c.cv.sids[&Item::Group(banks)];
            let input = c.cv.pins[&banks]
                .inputs
                .iter()
                .position(|p| *p == to)
                .unwrap();
            let in_pin = c.snarl.in_pin(egui_snarl::InPinId { node: sid, input });
            let out_pin = c.snarl.out_pin(egui_snarl::OutPinId {
                node: c.cv.sids[&Item::Node(a)],
                output: 0,
            });
            let clip = Clipboard::default();
            let registry = core.registry.clone();
            let mut viewer = Viewer {
                core: &mut core,
                cv: &mut c.cv,
                clip: &clip,
                registry,
                commands: vec![],
                bake: None,
                baking: false,
                out_edge: 0.0,
                read_only: false,
                canvas_rect: egui::Rect::NOTHING,
                settings_on_nodes: true,
            };
            viewer.drop_inputs(&in_pin, &mut c.snarl);
            viewer.disconnect(&out_pin, &in_pin, &mut c.snarl);
            // Clearing every wire from the mask's source keeps the Mask pin's wire too.
            viewer.drop_outputs(&out_pin, &mut c.snarl);
            let pending: Vec<Action> = std::mem::take(&mut core.pending)
                .into_iter()
                .filter(|act| !matches!(act, Action::Disconnect { wire } if *wire != wired))
                .collect();
            if mode == Mode::Advanced {
                assert_eq!(
                    pending.first(),
                    Some(&Action::Disconnect { wire: wired }),
                    "Advanced unwires it"
                );
            } else {
                assert!(pending.is_empty(), "{mode:?} kept the mask wire");
                assert_eq!(core.status, crate::masks_ui::NEEDS_ADVANCED);
            }
        }
    }
}

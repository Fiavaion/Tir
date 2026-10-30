//! Node canvas on egui-snarl. The project graph is the source of truth; the snarl is rebuilt
//! from it whenever the structure changes, and edits made on the canvas are queued as actions.

use crate::{Core, TirApp};
use egui::{Color32, Ui};
use egui_snarl::ui::{PinInfo, SnarlStyle, SnarlViewer, SnarlWidget};
use egui_snarl::{InPin, InPinId, NodeId as SId, OutPin, OutPinId, Snarl};
use std::collections::HashMap;
use tir_core::{Action, DataKind, Graph, NodeId, PinRef, Value, Wire};

pub fn kind_colour(k: DataKind) -> Color32 {
    // Colour-blind-safe (Okabe–Ito): blue, grey, orange.
    match k {
        DataKind::Height => Color32::from_rgb(0, 114, 178),
        DataKind::Mask => Color32::from_rgb(150, 150, 150),
        DataKind::Colour => Color32::from_rgb(230, 159, 0),
    }
}

pub fn build_snarl(g: &Graph) -> Snarl<NodeId> {
    let mut s = Snarl::new();
    let mut map: HashMap<NodeId, SId> = HashMap::new();
    for (id, n) in &g.nodes {
        let sid = s.insert_node(egui::pos2(n.pos[0], n.pos[1]), *id);
        map.insert(*id, sid);
    }
    for w in &g.wires {
        if let (Some(a), Some(b)) = (map.get(&w.from.node), map.get(&w.to.node)) {
            s.connect(
                OutPinId {
                    node: *a,
                    output: w.from.pin as usize,
                },
                InPinId {
                    node: *b,
                    input: w.to.pin as usize,
                },
            );
        }
    }
    s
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
    read_only: bool,
}

impl Viewer<'_> {
    fn schema(&self, id: NodeId) -> Option<&tir_core::NodeSchema> {
        let g = self.core.graph();
        g.nodes
            .get(&id)
            .and_then(|n| self.core.registry.schema(&n.type_id))
    }
}

impl SnarlViewer<NodeId> for Viewer<'_> {
    fn title(&mut self, node: &NodeId) -> String {
        self.schema(*node)
            .map(|s| s.label.clone())
            .unwrap_or_else(|| "?".into())
    }

    fn inputs(&mut self, node: &NodeId) -> usize {
        self.schema(*node).map(|s| s.inputs.len()).unwrap_or(0)
    }

    fn outputs(&mut self, node: &NodeId) -> usize {
        self.schema(*node).map(|s| s.outputs.len()).unwrap_or(0)
    }

    fn show_header(
        &mut self,
        node: SId,
        _inputs: &[InPin],
        _outputs: &[OutPin],
        ui: &mut Ui,
        snarl: &mut Snarl<NodeId>,
    ) {
        let id = snarl[node];
        let title = self.title(&id);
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
        }
        if self.core.solo == Some(id) {
            ui.colored_label(Color32::from_rgb(230, 159, 0), "◉");
        }
    }

    fn has_body(&mut self, node: &NodeId) -> bool {
        self.core.thumbs.contains_key(node)
    }

    fn show_body(
        &mut self,
        node: SId,
        _inputs: &[InPin],
        _outputs: &[OutPin],
        ui: &mut Ui,
        snarl: &mut Snarl<NodeId>,
    ) {
        let id = snarl[node];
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
    fn show_input(&mut self, pin: &InPin, ui: &mut Ui, snarl: &mut Snarl<NodeId>) -> PinInfo {
        let id = snarl[pin.id.node];
        let (name, kind) = self
            .schema(id)
            .and_then(|s| s.inputs.get(pin.id.input))
            .map(|p| (p.name.clone(), p.kind))
            .unwrap_or(("?".into(), DataKind::Height));
        ui.label(name);
        let c = kind_colour(kind);
        PinInfo::circle().with_fill(c).with_wire_color(c)
    }

    #[allow(refining_impl_trait)]
    fn show_output(&mut self, pin: &OutPin, ui: &mut Ui, snarl: &mut Snarl<NodeId>) -> PinInfo {
        let id = snarl[pin.id.node];
        let (name, kind) = self
            .schema(id)
            .and_then(|s| s.outputs.get(pin.id.output))
            .map(|p| (p.name.clone(), p.kind))
            .unwrap_or(("?".into(), DataKind::Height));
        ui.label(name);
        let c = kind_colour(kind);
        PinInfo::circle().with_fill(c).with_wire_color(c)
    }

    fn connect(&mut self, from: &OutPin, to: &InPin, snarl: &mut Snarl<NodeId>) {
        if self.read_only {
            return;
        }
        let (a, b) = (snarl[from.id.node], snarl[to.id.node]);
        let ok = {
            let g = self.core.graph();
            let out_kind = self
                .core
                .registry
                .schema(&g.nodes[&a].type_id)
                .and_then(|s| s.outputs.get(from.id.output))
                .map(|p| p.kind);
            let in_kind = self
                .core
                .registry
                .schema(&g.nodes[&b].type_id)
                .and_then(|s| s.inputs.get(to.id.input))
                .map(|p| p.kind);
            matches!((out_kind, in_kind), (Some(o), Some(i)) if i.accepts(o))
        };
        if !ok {
            self.core.status = "Those pins carry different kinds of data. Only Height → Mask converts automatically.".into();
            return;
        }
        let to_ref = PinRef {
            node: b,
            pin: to.id.input as u16,
        };
        if let Some(existing) = self.core.graph().input_wire(to_ref) {
            self.core
                .pending
                .push(Action::Disconnect { wire: existing });
        }
        self.core.pending.push(Action::Connect {
            wire: Wire {
                from: PinRef {
                    node: a,
                    pin: from.id.output as u16,
                },
                to: to_ref,
            },
        });
    }

    fn disconnect(&mut self, from: &OutPin, to: &InPin, snarl: &mut Snarl<NodeId>) {
        if self.read_only {
            return;
        }
        let (a, b) = (snarl[from.id.node], snarl[to.id.node]);
        self.core.pending.push(Action::Disconnect {
            wire: Wire {
                from: PinRef {
                    node: a,
                    pin: from.id.output as u16,
                },
                to: PinRef {
                    node: b,
                    pin: to.id.input as u16,
                },
            },
        });
    }

    fn drop_inputs(&mut self, pin: &InPin, snarl: &mut Snarl<NodeId>) {
        if self.read_only {
            return;
        }
        let b = snarl[pin.id.node];
        if let Some(w) = self.core.graph().input_wire(PinRef {
            node: b,
            pin: pin.id.input as u16,
        }) {
            self.core.pending.push(Action::Disconnect { wire: w });
        }
    }

    fn drop_outputs(&mut self, pin: &OutPin, snarl: &mut Snarl<NodeId>) {
        if self.read_only {
            return;
        }
        let a = snarl[pin.id.node];
        let ws: Vec<Wire> = self
            .core
            .graph()
            .outputs_of(a)
            .filter(|w| w.from.pin as usize == pin.id.output)
            .copied()
            .collect();
        for w in ws {
            self.core.pending.push(Action::Disconnect { wire: w });
        }
    }

    fn has_graph_menu(&mut self, _pos: egui::Pos2, _snarl: &mut Snarl<NodeId>) -> bool {
        !self.read_only
    }

    fn show_graph_menu(&mut self, pos: egui::Pos2, ui: &mut Ui, _snarl: &mut Snarl<NodeId>) {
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
                        self.core.add_node(&type_id, [pos.x, pos.y]);
                        self.core.search.clear();
                        ui.close();
                    }
                }
            });
    }

    fn has_node_menu(&mut self, _node: &NodeId) -> bool {
        !self.read_only
    }

    fn show_node_menu(
        &mut self,
        node: SId,
        _inputs: &[InPin],
        _outputs: &[OutPin],
        ui: &mut Ui,
        snarl: &mut Snarl<NodeId>,
    ) {
        let id = snarl[node];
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
        snarl: &Snarl<NodeId>,
    ) -> egui::Frame {
        let id = snarl[node];
        if self.core.hovered.or(self.core.highlight) == Some(id) {
            default.stroke(egui::Stroke::new(3.0, Color32::from_rgb(230, 159, 0)))
        } else if self.core.selected == Some(id) {
            default.stroke(egui::Stroke::new(2.0, Color32::from_rgb(86, 180, 233)))
        } else {
            default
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
    let read_only = app.core.replay.is_some();
    let mut viewer = Viewer {
        core: &mut app.core,
        read_only,
    };
    let style = SnarlStyle::new();
    SnarlWidget::new()
        .id_salt("tir-canvas")
        .style(style)
        .show(&mut app.snarl, &mut viewer, ui);
    // Sync node positions back to the graph (coalesced into one MoveNode per drag).
    if !read_only {
        let mut moves = vec![];
        for (_, pos, id) in app.snarl.nodes_pos_ids() {
            if let Some(n) = app.core.project.graph.nodes.get(id)
                && (n.pos[0] - pos.x).abs() + (n.pos[1] - pos.y).abs() > 0.5
            {
                moves.push(Action::MoveNode {
                    node: *id,
                    old: n.pos,
                    new: [pos.x, pos.y],
                });
            }
        }
        for m in moves {
            app.core.apply(m);
        }
    }
}

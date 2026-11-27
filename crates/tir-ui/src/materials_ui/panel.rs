//! One frame of the Material panel: the empty state, one row per layer, and the footer.

use super::{
    MaterialsState, PanelOut, STARTER_SETS, Slot, colour32, file_label, graph_masks, mask_label,
    new_layer_name,
};
use crate::{Core, Mode};
use egui::Ui;
use std::path::PathBuf;
use tir_core::material::{MAX_LAYERS, SURFACE_LAYERS, plain_name, starter_texture};
use tir_core::{Blend, LayerMask, MaterialLayer, Materials, RoughnessChannel};

/// True when two colours differ by more than float noise (the colour button turns a colour
/// into hue, saturation and value and back, which can move it by a rounding error).
pub(super) fn colour_moved(a: [f32; 3], b: [f32; 3]) -> bool {
    a.iter().zip(&b).any(|(x, y)| (x - y).abs() > 1e-4)
}

/// What the rows of one frame ask for, collected so the material is replaced once.
struct Edits {
    /// Some(continues_drag) once a widget reports a change.
    edit: Option<bool>,
    remove: Option<usize>,
    swap: Option<(usize, usize)>,
    pick: Option<(String, Slot)>,
    show: Option<usize>,
}

/// What a row needs from the panel around it.
struct RowCx<'a> {
    standard: bool,
    advanced: bool,
    /// A drag continues while the pointer stays down after the frame it was pressed.
    dragging: bool,
    layers: usize,
    /// The layers are Tír's defaults: no `materials.toml` yet, the first edit writes one.
    defaults: bool,
    swatch: [f32; 3],
    mask_text: String,
    masks: &'a [(String, LayerMask)],
}

/// A line under a control that is limited in this mode, saying where to get the rest.
fn more_in(ui: &mut Ui, mode: Mode, what: &str) {
    let target = match mode {
        Mode::Learning => "Standard",
        Mode::Standard => "Advanced",
        Mode::Advanced => return,
    };
    ui.label(
        egui::RichText::new(format!("{what} in {target} mode (View > Mode)."))
            .weak()
            .small(),
    );
}

/// One frame of the Material panel. The material is only replaced when a widget reports a
/// change, so drawing it never adds an undo step. `dir` is where texture files are read from.
pub(super) fn panel(
    core: &mut Core,
    st: &mut MaterialsState,
    dir: &Option<PathBuf>,
    ui: &mut Ui,
) -> PanelOut {
    let mode = core.mode;
    let standard = mode != Mode::Learning;
    let Some(mut m) = super::editable(core) else {
        st.naming = None;
        empty_state(core, ui);
        return PanelOut::default();
    };
    let defaults = core.project.materials.is_none();
    if defaults {
        ui.label(
            egui::RichText::new(
                "These are Tír's default materials: Unreal gets them with every Send. Change anything to make them yours; Tír then keeps them in this project.",
            )
            .strong(),
        );
    }
    ui.label(
        "Each layer shows where its mask says, sharing the ground where masks overlap; the \
         first layer fills wherever no mask reaches. The preview shows each layer's average \
         colour.",
    );
    if !standard {
        more_in(
            ui,
            mode,
            "Names, files, tiling, blending and more layers are",
        );
    }
    if !st.message.is_empty() {
        ui.colored_label(crate::theme::NOTICE, &st.message);
    }
    if st.pick.is_some() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Waiting for a texture file…");
            if ui
                .small_button("Cancel")
                .on_hover_text("Forget this choice; a file picked after this is not used")
                .clicked()
            {
                st.pick = None;
            }
        });
    }
    let masks = if mode.advanced() {
        graph_masks(&core.project.graph, &core.registry)
    } else {
        vec![]
    };
    let dragging = ui.input(|i| i.pointer.primary_down() && !i.pointer.primary_pressed());
    let n = m.layers.len();
    let mut e = Edits {
        edit: None,
        remove: None,
        swap: None,
        pick: None,
        show: st.show,
    };
    for (i, layer) in m.layers.iter_mut().enumerate() {
        let cx = RowCx {
            standard,
            advanced: mode.advanced(),
            dragging,
            layers: n,
            defaults,
            swatch: st.swatch(dir, layer),
            mask_text: mask_label(&core.project.graph, &core.registry, &layer.mask),
            masks: &masks,
        };
        ui.separator();
        ui.push_id(i, |ui| layer_row(ui, st, layer, i, &cx, &mut e));
    }
    ui.separator();
    let stop = footer(ui, &mut m, standard && !defaults, &mut e);
    if stop {
        st.naming = None;
        core.set_materials(None);
        return PanelOut::default();
    }
    if let Some((a, b)) = e.swap {
        m.layers.swap(a, b);
        e.edit = Some(false);
        e.show = e.show.map(|s| {
            if s == a {
                b
            } else if s == b {
                a
            } else {
                s
            }
        });
    }
    if let Some(i) = e.remove {
        m.layers.remove(i);
        e.edit = Some(false);
        e.show = e
            .show
            .filter(|s| *s != i)
            .map(|s| if s > i { s - 1 } else { s });
    }
    if let Some(continues_drag) = e.edit {
        core.edit_materials(m.sanitised(), continues_drag);
    }
    PanelOut {
        show: e.show,
        pick: e.pick,
    }
}

/// No material yet: what one is, and the button that starts from the free textures.
fn empty_state(core: &mut Core, ui: &mut Ui) {
    ui.label(
        "A landscape material gives the terrain real textures in Unreal: grass on the \
         flats, rock on steep ground and snow up high, each its own paint layer.",
    );
    ui.label("Without one, Unreal gets Tír's surface colours as plain colour layers.");
    if ui
        .button("Use a material (grass, rock, snow)")
        .on_hover_text("Start from the free starter textures; change anything afterwards")
        .clicked()
    {
        core.set_materials(Some(Materials::starter()));
    }
}

/// One layer: name and tools, where it shows, its three texture slots, then (Standard and
/// up) tiling, tint, roughness and blending.
fn layer_row(
    ui: &mut Ui,
    st: &mut MaterialsState,
    l: &mut MaterialLayer,
    i: usize,
    cx: &RowCx,
    e: &mut Edits,
) {
    header_line(ui, st, l, i, cx, e);
    if st.name_hint && st.naming.as_ref().is_some_and(|(j, _)| *j == i) {
        ui.small("Unreal takes letters, digits and _ only: spaces and - become _.");
    }
    where_line(ui, l, cx, e);
    for slot in Slot::ALL {
        // A height map is for Standard and up (it is always a chosen file, never a starter).
        if slot != Slot::Height || cx.standard {
            slot_line(ui, st, l, i, slot, cx, e);
        }
    }
    if cx.standard {
        look_lines(ui, l, cx, e);
    }
}

/// The swatch, the name (typed in Standard and up), "Show on terrain" and move/remove.
fn header_line(
    ui: &mut Ui,
    st: &mut MaterialsState,
    l: &mut MaterialLayer,
    i: usize,
    cx: &RowCx,
    e: &mut Edits,
) {
    let n = cx.layers;
    ui.horizontal(|ui| {
        let (r, p) = ui.allocate_painter(egui::vec2(20.0, 20.0), egui::Sense::hover());
        p.rect_filled(r.rect, 3.0, colour32(cx.swatch));
        if cx.standard {
            let id = ui.make_persistent_id("name");
            let typing = ui.memory(|mem| mem.has_focus(id));
            let mut text = match &st.naming {
                Some((j, s)) if *j == i && typing => s.clone(),
                _ => l.name.clone(),
            };
            let r = ui
                .add(
                    egui::TextEdit::singleline(&mut text)
                        .id(id)
                        .desired_width(140.0),
                )
                .on_hover_text(
                    "The paint layer's name in Unreal: letters, digits and _ \
                     (press Enter to use it)",
                );
            if r.changed() {
                let typed = tir_core::material::typed_name(&text);
                st.name_hint = typed != text;
                st.naming = Some((i, typed));
            }
            if r.lost_focus() {
                // Esc ends the edit with focus already gone (egui drops it first): cancel.
                let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
                if let Some((j, s)) = st.naming.take()
                    && j == i
                    && !esc
                {
                    let name = plain_name(&s);
                    if !name.is_empty() && name != l.name {
                        l.name = name;
                        e.edit = Some(false);
                    }
                }
                st.name_hint = false;
            } else if !typing && st.naming.as_ref().is_some_and(|(j, _)| *j == i) {
                st.naming = None;
                st.name_hint = false;
            }
        } else {
            ui.strong(&l.name);
        }
        let mut shown = e.show == Some(i);
        if ui
            .add_enabled(
                !cx.defaults,
                egui::Checkbox::new(&mut shown, "Show on terrain"),
            )
            .on_hover_text("Show where this layer is, white for fully this layer")
            .on_disabled_hover_text("Change something first: the default materials are not shown")
            .changed()
        {
            e.show = shown.then_some(i);
        }
        if cx.standard {
            if crate::panels::small_button(ui, i > 0, "⬆", &format!("Move {} up", l.name)).clicked()
            {
                e.swap = Some((i - 1, i));
            }
            if crate::panels::small_button(ui, i + 1 < n, "⬇", &format!("Move {} down", l.name))
                .clicked()
            {
                e.swap = Some((i, i + 1));
            }
            if crate::panels::small_button(ui, n > 1, "×", &format!("Remove {}", l.name))
                .on_hover_text("Remove this layer")
                .clicked()
            {
                e.remove = Some(i);
            }
        }
    });
}

/// Where the layer shows: its mask, chosen from the surface model (and, in Advanced, from the
/// graph's masks).
fn where_line(ui: &mut Ui, l: &mut MaterialLayer, cx: &RowCx, e: &mut Edits) {
    ui.horizontal(|ui| {
        ui.label("Where");
        if !cx.standard {
            ui.label(&cx.mask_text);
            return;
        }
        egui::ComboBox::from_id_salt("mask")
            .selected_text(&cx.mask_text)
            .width(320.0)
            .show_ui(ui, |ui| {
                ui.label("Parts of the surface model:");
                let mut names = match &l.mask {
                    LayerMask::Surface { surface } => surface.clone(),
                    LayerMask::Node { .. } => vec![],
                };
                let mut changed = false;
                for s in SURFACE_LAYERS {
                    let mut on = names.iter().any(|x| x == s);
                    if ui.checkbox(&mut on, s).changed() {
                        changed = true;
                        if on {
                            names.push(s.into());
                        } else {
                            names.retain(|x| x != s);
                        }
                    }
                }
                if changed {
                    names.sort_by_key(|x| SURFACE_LAYERS.iter().position(|s| s == x));
                    l.mask = LayerMask::Surface { surface: names };
                    e.edit = Some(false);
                }
                if !cx.masks.is_empty() {
                    ui.separator();
                    ui.label("Or a mask from the graph:");
                    for (label, gm) in cx.masks {
                        if ui.selectable_label(l.mask == *gm, label).clicked() && l.mask != *gm {
                            l.mask = gm.clone();
                            e.edit = Some(false);
                        }
                    }
                } else if !cx.advanced {
                    more_in(ui, Mode::Standard, "Masks from the graph are");
                }
            });
    });
}

/// One texture slot: its file, the starter sets and "Choose file…".
fn slot_line(
    ui: &mut Ui,
    st: &MaterialsState,
    l: &mut MaterialLayer,
    i: usize,
    slot: Slot,
    cx: &RowCx,
    e: &mut Edits,
) {
    ui.horizontal(|ui| {
        ui.label(slot.label()).on_hover_text(slot.help());
        ui.label(egui::RichText::new(file_label(slot.of(l))).weak());
        if slot == Slot::Roughness && cx.standard {
            let mut orm = l.roughness_channel == RoughnessChannel::G;
            if ui
                .checkbox(&mut orm, "ORM map (roughness in green)")
                .on_hover_text(
                    "Tick this when the picture packs occlusion, roughness and metal into its red, green and blue: Unreal then reads roughness from the green.",
                )
                .changed()
            {
                l.roughness_channel = if orm {
                    RoughnessChannel::G
                } else {
                    RoughnessChannel::R
                };
                e.edit = Some(false);
            }
        }
        if slot == Slot::Height {
            if l.height.is_some() && ui.small_button("Clear").clicked() {
                l.height = None;
                e.edit = Some(false);
            }
        } else {
            starter_menu(ui, l, i, slot, cx, e);
        }
        if cx.standard
            && ui
                .add_enabled(st.pick.is_none(), egui::Button::new("Choose file…"))
                .on_hover_text("Copy a picture into this project's materials folder")
                .clicked()
        {
            e.pick = Some((l.name.clone(), slot));
        }
    });
}

/// The "Starter…" menu of a slot: the free starter sets, or none.
fn starter_menu(
    ui: &mut Ui,
    l: &mut MaterialLayer,
    i: usize,
    slot: Slot,
    cx: &RowCx,
    e: &mut Edits,
) {
    {
        // Learning offers the starter sets for the first three layers only.
        let starter_ok = cx.standard || i < 3;
        ui.add_enabled_ui(starter_ok, |ui| {
            ui.menu_button("Starter…", |ui| {
                for set in STARTER_SETS {
                    if ui.button(set).clicked() {
                        *slot.of(l) = starter_texture(set, slot.key()).map(String::from);
                        e.edit = Some(false);
                        ui.close();
                    }
                }
                if ui.button("None").clicked() {
                    *slot.of(l) = None;
                    e.edit = Some(false);
                    ui.close();
                }
            })
            .response
            .on_hover_text("Pick one of the free starter textures");
        })
        .response
        .on_disabled_hover_text(
            "Learning mode offers the starter textures for the first three layers. Switch to \
             Standard mode (View > Mode) for every layer.",
        );
    }
}

/// Tiling, tint, roughness and blending (Standard and up).
fn look_lines(ui: &mut Ui, l: &mut MaterialLayer, cx: &RowCx, e: &mut Edits) {
    ui.horizontal(|ui| {
        ui.label("Tiling")
            .on_hover_text("How many metres one copy of the texture covers before it repeats");
        if ui
            .add(
                egui::DragValue::new(&mut l.tiling_m)
                    .range(tir_core::material::MIN_TILING_M..=10_000.0)
                    .speed(0.05)
                    .suffix(" m"),
            )
            .changed()
        {
            e.edit = Some(cx.dragging);
        }
        ui.label("Tint")
            .on_hover_text("Multiplies the texture's colour");
        let mut tint = l.tint;
        if ui.color_edit_button_rgb(&mut tint).changed() && colour_moved(l.tint, tint) {
            l.tint = tint;
            e.edit = Some(cx.dragging);
        }
        ui.label("Roughness")
            .on_hover_text("Scales the roughness texture: lower is shinier");
        if ui
            .add(egui::Slider::new(&mut l.roughness_scale, 0.0..=2.0))
            .changed()
        {
            e.edit = Some(cx.dragging);
        }
    });
    ui.horizontal(|ui| {
        ui.label("Blend").on_hover_text(
            "Weight: a smooth cross-fade. Height: the bumps of the texture poke through its \
             neighbours, like rocks through grass.",
        );
        let weight = ui.radio_value(&mut l.blend, Blend::Weight, "Weight");
        let height = ui.radio_value(&mut l.blend, Blend::Height, "Height");
        if weight.changed() || height.changed() {
            e.edit = Some(false);
        }
        if l.blend == Blend::Height {
            ui.label("Sharpness")
                .on_hover_text("0 is a soft edge, 1 a crisp one");
            if ui
                .add(egui::Slider::new(&mut l.sharpness, 0.0..=1.0))
                .changed()
            {
                e.edit = Some(cx.dragging);
            }
        }
    });
    let mut wrap = l.triplanar();
    if ui
        .checkbox(&mut wrap, "Wrap round cliffs")
        .on_hover_text(
            "In Unreal, project the texture from the sides as well as from above, so steep \
             walls show no stretched streaks. On by default for rock.",
        )
        .changed()
    {
        l.triplanar = Some(wrap);
        e.edit = Some(false);
    }
}

/// Add a layer, reset to the starter material, stop using a material (Standard and up), and
/// the credit for the starter textures. True when "Back to Tír's defaults" was pressed.
fn footer(ui: &mut Ui, m: &mut Materials, standard: bool, e: &mut Edits) -> bool {
    let mut stop = false;
    if standard {
        ui.horizontal(|ui| {
            if ui
                .add_enabled(m.layers.len() < MAX_LAYERS, egui::Button::new("Add layer"))
                .on_hover_text(format!("Up to {MAX_LAYERS} layers"))
                .clicked()
            {
                let name = new_layer_name(m);
                m.layers.push(MaterialLayer::new(&name));
                e.edit = Some(false);
            }
            if ui
                .button("Reset to starter material")
                .on_hover_text("Grass, rock and snow with the starter textures")
                .clicked()
            {
                *m = Materials::starter();
                e.edit = Some(false);
            }
            if ui
                .button("Back to Tír's defaults")
                .on_hover_text(
                    "Delete this project's materials.toml: Unreal gets Tír's default grass, rock and snow again (undo brings it back)",
                )
                .clicked()
            {
                stop = true;
            }
        });
    }
    ui.small("Starter textures: Poly Haven (polyhaven.com), CC0.");
    stop
}

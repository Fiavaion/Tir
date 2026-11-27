//! Tests of this module.

use super::panel::colour_moved;
use super::*;
use crate::{Core, Mode};
use tir_core::Blend;
use tir_core::material::{MAX_LAYERS, plain_name};
use tir_project::Project;

#[test]
fn material_edits_are_undoable_and_recook() {
    let mut core = Core::new(
        Project::new("t"),
        tir_nodes::shared_registry(),
        Mode::Standard,
    );
    let rev = core.cook_rev;
    core.set_materials(Some(Materials::starter()));
    assert!(core.cook_rev > rev, "the preview changes");
    let structure = core.structure_rev;
    // One drag: the first edit starts the step, the rest continue it.
    for t in [5.0, 6.0, 7.0] {
        let mut m = core.project.materials.clone().unwrap();
        m.layers[2].tiling_m = t;
        core.edit_materials(Some(m), t > 5.0);
    }
    assert_eq!(core.structure_rev, structure, "the canvas is left alone");
    assert_eq!(
        core.project.history.undo_label().as_deref(),
        Some("Edit material")
    );
    core.undo();
    assert_eq!(core.project.materials, Some(Materials::starter()));
    core.undo();
    assert_eq!(core.project.materials, None);
    assert!(core.is_dirty());
    core.redo();
    core.redo();
    assert_eq!(core.project.materials.unwrap().layers[2].tiling_m, 7.0);
}

fn standard_core(materials: Option<Materials>) -> Core {
    let mut p = Project::new("t");
    p.materials = materials;
    let mut core = Core::new(
        Project::new("t"),
        tir_nodes::shared_registry(),
        Mode::Standard,
    );
    core.load_project(p);
    core
}

/// One frame of the panel, headless.
fn frame(
    ctx: &egui::Context,
    core: &mut Core,
    st: &mut MaterialsState,
    events: Vec<egui::Event>,
) -> PanelOut {
    let mut out = PanelOut::default();
    let input = egui::RawInput {
        events,
        ..Default::default()
    };
    let mut full = ctx.run_ui(input, |ui| out = panel(core, st, &None, ui));
    full.textures_delta.clear();
    out
}

fn key(key: egui::Key) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

/// A tint the colour button cannot round-trip through hue, saturation and value exactly.
fn drifting_tint() -> [f32; 3] {
    use egui::ecolor::{Hsva, Rgba};
    (1..10_000)
        .map(|k| {
            let x = k as f32 / 10_007.0;
            [x, (x * 7.0).fract(), (x * 13.0).fract()]
        })
        .find(|c| {
            let rgba = Rgba::from_rgb(c[0], c[1], c[2]);
            Rgba::from(Hsva::from(rgba)) != rgba
        })
        .expect("a colour that drifts")
}

#[test]
fn drawing_the_panel_adds_no_undo_steps() {
    let mut m = Materials::starter();
    m.layers[0].tint = drifting_tint();
    m.layers[1].blend = Blend::Height;
    let mut core = standard_core(Some(m.clone()));
    let mut st = MaterialsState::default();
    let ctx = egui::Context::default();
    let steps = core.project.history.log.len();
    for _ in 0..10 {
        frame(&ctx, &mut core, &mut st, vec![]);
    }
    assert_eq!(core.project.history.log.len(), steps, "drawing made edits");
    assert!(!core.is_dirty());
    assert_eq!(core.project.materials.as_ref(), Some(&m));
    // A tint change is one step; drawing after its undo keeps the redo.
    let mut tinted = m.clone();
    tinted.layers[0].tint = [0.5, 0.25, 0.125];
    core.set_materials(Some(tinted.clone()));
    frame(&ctx, &mut core, &mut st, vec![]);
    core.undo();
    for _ in 0..10 {
        frame(&ctx, &mut core, &mut st, vec![]);
    }
    assert!(core.project.history.can_redo(), "drawing cleared the redo");
    assert_eq!(core.project.materials.as_ref(), Some(&m));
    core.redo();
    assert_eq!(core.project.materials.as_ref(), Some(&tinted));
    core.undo();
    assert!(
        !core.project.history.can_undo(),
        "nothing else was recorded"
    );
}

#[test]
fn a_broken_material_file_is_reported_when_the_project_opens() {
    let mut p = Project::new("t");
    p.materials_error = Some("materials.toml: expected a number".into());
    let mut core = standard_core(None);
    core.load_project(p);
    let n = &core
        .notices
        .get(crate::core_state::LOAD_NOTICE)
        .unwrap()
        .text;
    assert!(
        n.contains("could not be read") && n.contains("expected a number"),
        "{n}"
    );
}

#[test]
fn the_colour_button_ignores_float_noise() {
    let t = drifting_tint();
    let rgba = egui::Rgba::from_rgb(t[0], t[1], t[2]);
    let back = egui::Rgba::from(egui::ecolor::Hsva::from(rgba));
    assert!(!colour_moved(t, [back[0], back[1], back[2]]));
    assert!(colour_moved(t, [t[0] + 0.01, t[1], t[2]]));
}

#[test]
fn the_shown_layer_clears_without_a_material_or_a_drawn_panel() {
    let mut core = standard_core(Some(Materials::starter()));
    let mut st = MaterialsState::default();
    let ctx = egui::Context::default();
    st.show(Some(1));
    let out = frame(&ctx, &mut core, &mut st, vec![]);
    assert_eq!(shown_after(&core.project.materials, Some(&out)), Some(1));
    // The panel closed or collapsed: nothing shown.
    assert_eq!(shown_after(&core.project.materials, None), None);
    // Undo takes the material away.
    core.set_materials(None);
    let out = frame(&ctx, &mut core, &mut st, vec![]);
    assert_eq!(shown_after(&core.project.materials, Some(&out)), None);
    // A layer that is no longer there.
    let one = Some(Materials {
        layers: vec![MaterialLayer::new("A")],
    });
    let stale = PanelOut {
        show: Some(2),
        pick: None,
    };
    assert_eq!(shown_after(&one, Some(&stale)), None);
}

#[test]
fn a_picked_texture_lands_on_its_layer_wherever_it_moved() {
    let mut core = standard_core(Some(Materials::starter()));
    let mut st = MaterialsState::default();
    // The file dialog was open for Grass (layer 0) while the layers were reordered.
    let mut m = core.project.materials.clone().unwrap();
    m.layers.swap(0, 1);
    core.set_materials(Some(m));
    land_pick(
        &mut core,
        &mut st,
        "Grass",
        Slot::Albedo,
        "materials/moss.png".into(),
    );
    let m = core.project.materials.clone().unwrap();
    assert_eq!(m.layers[1].name, "Grass");
    assert_eq!(m.layers[1].albedo.as_deref(), Some("materials/moss.png"));
    assert_ne!(m.layers[0].albedo.as_deref(), Some("materials/moss.png"));
    // A layer removed meanwhile: nothing changes, and the student is told.
    let steps = core.project.history.log.len();
    land_pick(
        &mut core,
        &mut st,
        "Mud",
        Slot::Albedo,
        "materials/x.png".into(),
    );
    assert_eq!(core.project.history.log.len(), steps);
    assert!(st.message.contains("Mud"), "{}", st.message);
}

#[test]
fn a_layer_name_is_used_only_when_typing_ends() {
    let mut core = standard_core(Some(Materials::starter()));
    let mut st = MaterialsState::default();
    let ctx = egui::Context::default();
    frame(&ctx, &mut core, &mut st, vec![]);
    // Tab focuses the first layer's name.
    frame(&ctx, &mut core, &mut st, vec![key(egui::Key::Tab)]);
    frame(&ctx, &mut core, &mut st, vec![]);
    let (steps, cook) = (core.project.history.log.len(), core.cook_rev);
    frame(
        &ctx,
        &mut core,
        &mut st,
        vec![egui::Event::Text("Mud bank!".into())],
    );
    frame(&ctx, &mut core, &mut st, vec![]);
    assert!(
        st.naming
            .as_ref()
            .is_some_and(|(i, s)| *i == 0 && s.ends_with("Mud_bank")),
        "{:?}",
        st.naming
    );
    assert!(st.name_hint, "the student is told why ! went");
    assert_eq!(
        (core.project.history.log.len(), core.cook_rev),
        (steps, cook),
        "a half-typed name is not sent"
    );
    frame(&ctx, &mut core, &mut st, vec![key(egui::Key::Enter)]);
    frame(&ctx, &mut core, &mut st, vec![]);
    let name = core.project.materials.as_ref().unwrap().layers[0]
        .name
        .clone();
    assert!(name.ends_with("Mud_bank"), "{name}");
    assert_eq!(core.project.history.log.len(), steps + 1);
    assert!(st.naming.is_none() && !st.name_hint);
}

/// Every name Tír makes passes `tir_import.py`'s check: run its `parse_material` (plain
/// python3, no editor) on a material built by Add layer up to 8, a duplicate and a name with
/// spaces typed in, and on the golden sample. Needs python3 (see `tir_ue::testing`).
#[test]
fn generated_layer_names_pass_unreals_check() {
    let mut m = Materials {
        layers: vec![MaterialLayer::new("Grass")],
    };
    while m.layers.len() < MAX_LAYERS {
        let name = new_layer_name(&m);
        m.layers.push(MaterialLayer::new(&name));
    }
    m.layers[1].name = plain_name("Grass");
    m.layers[2].name = plain_name("Wet mud-bank!");
    m.layers[3].name = plain_name("  ");
    m.layers[4].tiling_m = 0.0;
    let m = m.sanitised().unwrap();
    let names: Vec<&str> = m.layers.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(names[1..4], ["Grass_2", "Wet_mud_bank", "Layer_4"]);
    let d = tempfile::tempdir().unwrap();
    tir_ue::write_python_fallback(d.path()).unwrap();
    let (spec, warnings) = tir_cli::materials::export(&m, None, d.path()).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    let spec_path = d.path().join("spec.json");
    std::fs::write(&spec_path, serde_json::to_string(&spec).unwrap()).unwrap();
    let sample = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/spikes/ue-headless/material_sidecar_sample.json"
    );
    let script = r#"
import json, os, sys
d = sys.argv[1]
sys.path.insert(0, d)
import tir_import as t
mine = json.load(open(sys.argv[2]))
got = t.parse_material(mine, d)
assert [l["name"] for l in got["layers"]] == [l["name"] for l in mine["layers"]]
side = json.load(open(sys.argv[3]))
gold = side["ue"]["material"]
for l in gold["layers"]:
    for role in ("albedo", "normal", "roughness"):
        if l.get(role):
            open(os.path.join(d, l[role]), "wb").write(b"x")
t.parse_material(gold, d)
assert all(t.layer_name_ok(l["name"]) for l in side["ue"]["layers"])
print("ok")
"#;
    let args = [
        d.path().as_os_str(),
        spec_path.as_os_str(),
        std::ffi::OsStr::new(sample),
    ];
    if let Some(out) = tir_ue::testing::run_python(script, &args) {
        assert_eq!(out.trim(), "ok");
    }
}

#[test]
fn the_cook_worker_paints_the_preview_with_the_material() {
    let reg = tir_nodes::shared_registry();
    let mut g = Graph::new();
    let n = g.add_node(
        "mountain",
        reg.schema("mountain").unwrap().default_params(),
        [0.0, 0.0],
    );
    let engine = std::sync::Arc::new(tir_core::Engine::new(reg));
    let worker = crate::cook::CookWorker::spawn(engine.clone());
    let target = tir_core::CookTarget::square(24, tir_core::Extent::square(2000.0));
    let materials = Materials::starter();
    worker.request(crate::cook::CookRequest {
        rev: 1,
        graph: g.clone(),
        node: n,
        target,
        project_dir: None,
        thumbs: vec![],
        thumb_res: 16,
        colour_node: None,
        water_node: None,
        coarse_res: None,
        mask_overlay: None,
        overlay_rev: 0,
        material: Some(crate::cook::MaterialRequest {
            materials: materials.clone(),
            show: Some((1, 3)),
            textured: true,
        }),
        live: false,
    });
    let t0 = std::time::Instant::now();
    let resp = loop {
        if let Some(r) = worker.poll() {
            break r;
        }
        assert!(t0.elapsed().as_secs() < 60, "no cook");
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    let h = resp.result.unwrap()[0].field().unwrap().clone();
    let want = tir_cli::materials::preview(
        &g,
        &engine,
        &materials,
        None,
        &h,
        &target,
        &tir_core::CancelToken::new(),
        None,
        true,
    )
    .unwrap();
    // The textured look and its weights come back for the viewport, starter textures and
    // all, with the weights the mean colours were blended by.
    let (look, packed) = resp.material_look.expect("no material look");
    assert_eq!(look.layers.len(), 3);
    assert!(
        look.layers
            .iter()
            .all(|l| l.albedo.is_some() && l.normal.is_some())
    );
    assert_eq!(look.layers[1].tiling_m, materials.layers[1].tiling_m);
    assert_eq!(*packed, *want.packed);
    assert!(std::sync::Arc::ptr_eq(
        look.layers[0].albedo.as_ref().unwrap(),
        want.look.layers[0].albedo.as_ref().unwrap()
    ));
    match resp.colour {
        Some(tir_core::Value::Colour(c)) => assert_eq!(c.data, want.colour.data),
        _ => panic!("no material colour"),
    }
    assert_eq!(resp.material_mask.unwrap().data, want.weights[1].data);
    assert_eq!(resp.material_show, Some((1, 3)));
}

fn wait(worker: &crate::cook::CookWorker) -> crate::cook::CookResponse {
    let t0 = std::time::Instant::now();
    loop {
        if let Some(r) = worker.poll() {
            return r;
        }
        assert!(t0.elapsed().as_secs() < 60, "no cook");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[test]
fn material_layer_and_group_mask_cooks_land_in_their_own_views() {
    use crate::masks_ui::{MaskOverlay, MaskView};
    let reg = tir_nodes::shared_registry();
    let mut g = Graph::new();
    let n = g.add_node(
        "mountain",
        reg.schema("mountain").unwrap().default_params(),
        [0.0, 0.0],
    );
    let sel = g.add_node(
        "height_select",
        reg.schema("height_select").unwrap().default_params(),
        [0.0, 0.0],
    );
    g.connect(
        tir_core::PinRef { node: n, pin: 0 },
        tir_core::PinRef { node: sel, pin: 0 },
    )
    .unwrap();
    let overlay = MaskOverlay {
        source: tir_core::PinRef { node: sel, pin: 0 },
        invert: true,
        strength: 1.0,
        soften_m: 0.0,
    };
    let engine = std::sync::Arc::new(tir_core::Engine::new(reg));
    let worker = crate::cook::CookWorker::spawn(engine);
    let target = tir_core::CookTarget::square(24, tir_core::Extent::square(2000.0));
    let request = |rev, overlay: Option<MaskOverlay>, overlay_rev, show| crate::cook::CookRequest {
        rev,
        graph: g.clone(),
        node: n,
        target,
        project_dir: None,
        thumbs: vec![],
        thumb_res: 16,
        colour_node: None,
        water_node: None,
        coarse_res: None,
        mask_overlay: overlay,
        overlay_rev,
        material: Some(crate::cook::MaterialRequest {
            materials: Materials::starter(),
            show,
            textured: true,
        }),
        live: false,
    };
    // The material layer is shown (view revision 1) and a group's mask is wanted too
    // (overlay revision 1): one cook answers both, each into its own view.
    let (mut mv, mut ms) = (MaskView::default(), MaterialsState::default());
    mv.follow(Some(overlay.clone()));
    ms.show(Some(0));
    worker.request(request(
        1,
        Some(overlay.clone()),
        mv.rev,
        ms.shown_request(),
    ));
    let both = wait(&worker);
    mv.accept(
        both.overlay_rev,
        &both.overlay,
        both.mask.clone(),
        both.partial,
    );
    ms.accept(both.material_show, both.material_mask.clone(), both.partial);
    let group = mv.mask.clone().expect("the group's mask");
    let layer = ms.mask.clone().expect("the layer's weight");
    assert_ne!(group.data, layer.data);
    assert!(!mv.needs_cook() && !ms.needs_cook());
    // Showing another layer: an answer still in flight for the old layer is dropped,
    // and a group-only answer never touches the material view.
    ms.show(Some(2));
    assert!(ms.needs_cook() && ms.mask.is_none());
    ms.accept(both.material_show, both.material_mask.clone(), false);
    assert!(ms.mask.is_none(), "a weight for the old layer is dropped");
    worker.request(request(2, Some(overlay.clone()), mv.rev, None));
    let group_only = wait(&worker);
    ms.accept(
        group_only.material_show,
        group_only.material_mask.clone(),
        false,
    );
    mv.accept(
        group_only.overlay_rev,
        &group_only.overlay,
        group_only.mask,
        false,
    );
    assert!(ms.mask.is_none() && ms.needs_cook());
    assert_eq!(mv.mask.as_ref().unwrap().data, group.data);
    // And a material-only answer leaves the group's mask alone.
    worker.request(request(3, None, 0, ms.shown_request()));
    let layer_only = wait(&worker);
    mv.accept(
        layer_only.overlay_rev,
        &layer_only.overlay,
        layer_only.mask,
        false,
    );
    ms.accept(layer_only.material_show, layer_only.material_mask, false);
    assert_eq!(mv.mask.as_ref().unwrap().data, group.data);
    assert!(ms.mask.is_some() && !ms.needs_cook());
    assert_ne!(
        ms.mask.as_ref().unwrap().data,
        layer.data,
        "the snow layer, not grass"
    );
}

#[test]
fn labels_names_and_copies() {
    let reg = tir_nodes::shared_registry();
    let mut g = Graph::new();
    let n = g.add_node(
        "height_select",
        reg.schema("height_select").unwrap().default_params(),
        [0.0, 0.0],
    );
    let masks = graph_masks(&g, &reg);
    assert_eq!(masks.len(), 1);
    assert_eq!(masks[0].0, format!("Mask: Height Select (node {})", n.0));
    assert_eq!(
        mask_label(&g, &reg, &Materials::starter().layers[1].mask),
        "Surface: Rock + Scree"
    );
    let mut m = Materials::starter();
    assert_eq!(new_layer_name(&m), "Layer_4");
    m.layers.push(MaterialLayer::new("Layer_4"));
    assert_eq!(new_layer_name(&m), "Layer_5");
    assert_eq!(file_label(&m.layers[0].albedo), "starter grass");

    let proj = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let a = src.path().join("My Mud (2).PNG");
    std::fs::write(&a, b"mud").unwrap();
    assert_eq!(
        copy_texture(proj.path(), &a).unwrap(),
        "materials/My-Mud--2-.png"
    );
    // The same file again is the same path; other content gets a new name.
    assert_eq!(
        copy_texture(proj.path(), &a).unwrap(),
        "materials/My-Mud--2-.png"
    );
    std::fs::write(&a, b"other mud").unwrap();
    assert_eq!(
        copy_texture(proj.path(), &a).unwrap(),
        "materials/My-Mud--2--2.png"
    );
    let bad = src.path().join("x.tif");
    std::fs::write(&bad, b"x").unwrap();
    assert!(copy_texture(proj.path(), &bad).is_err());
}

/// All the text drawn in headless frames of the panel.
fn panel_text(core: &mut Core) -> String {
    let ctx = egui::Context::default();
    let mut st = MaterialsState::default();
    let mut text = String::new();
    for _ in 0..2 {
        let mut out = ctx.run_ui(Default::default(), |ui| {
            panel(core, &mut st, &None, ui);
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
    text
}

fn core_in(mode: Mode) -> Core {
    let mut core = Core::new(Project::new("t"), tir_nodes::shared_registry(), mode);
    core.set_materials(Some(Materials::starter()));
    core
}

#[test]
fn a_limited_mode_says_where_the_rest_of_the_controls_are() {
    let learning = panel_text(&mut core_in(Mode::Learning));
    assert!(learning.contains("in Standard mode"), "{learning}");
    let advanced = panel_text(&mut core_in(Mode::Advanced));
    assert!(!advanced.contains("in Standard mode"), "{advanced}");
}

#[test]
fn layer_names_that_collide_get_the_next_free_number() {
    let mut m = Materials::starter();
    let n = m.layers.len();
    m.layers
        .push(MaterialLayer::new(&format!("Layer_{}", n + 1)));
    assert_eq!(new_layer_name(&m), format!("Layer_{}", n + 2));
}

#[test]
fn without_a_materials_file_the_panel_shows_tirs_defaults_and_the_first_edit_writes_one() {
    let dir = tempfile::tempdir().unwrap();
    let mut core = standard_core(None);
    core.project.dir = Some(dir.path().to_path_buf());
    let text = panel_text(&mut core);
    assert!(text.contains("default materials"), "{text}");
    assert!(
        ["Grass", "Rock", "Snow"].iter().all(|n| text.contains(n)),
        "{text}"
    );
    assert!(text.contains("ORM map (roughness in green)"), "{text}");
    assert!(text.contains("Height"), "{text}");
    // Drawing changed nothing.
    assert!(core.project.materials.is_none());
    assert!(!core.project.history.can_undo());
    // The first edit (a picked file for a default layer) makes the material the project's.
    let mut st = MaterialsState::default();
    land_pick(
        &mut core,
        &mut st,
        "Rock",
        Slot::Height,
        "materials/rock-height.png".into(),
    );
    let m = core.project.materials.clone().unwrap();
    assert_eq!(m.layers.len(), 3);
    assert_eq!(
        m.layers[1].height.as_deref(),
        Some("materials/rock-height.png")
    );
    assert_eq!(m.layers[1].albedo, Materials::starter().layers[1].albedo);
    core.project.save(dir.path()).unwrap();
    assert!(dir.path().join("materials.toml").exists());
    assert!(
        dir.path()
            .join("materials/starter-grass-albedo.jpg")
            .exists()
    );
}

#[test]
fn a_broken_materials_file_keeps_the_empty_state_not_the_defaults() {
    let mut core = standard_core(None);
    core.project.materials_error = Some("materials.toml: expected a number".into());
    assert!(editable(&core).is_none());
    let text = panel_text(&mut core);
    assert!(text.contains("Use a material"), "{text}");
    assert!(!text.contains("default materials"), "{text}");
}

//! Inserting a Scene, Recipe or preset as a group, and adding nodes inside a group.

use super::*;

pub(super) fn scene_list() -> &'static [(&'static str, &'static str, &'static str)] {
    static LIST: std::sync::OnceLock<Vec<(&str, &str, &str)>> = std::sync::OnceLock::new();
    LIST.get_or_init(|| {
        tir_learn::all_scenes()
            .into_iter()
            .map(|s| (s.slug, s.name, s.group))
            .collect()
    })
}

/// Where an insert comes from.
pub(super) enum Source {
    Scene(&'static str),
    Recipe(&'static str, &'static str),
    Preset(PathBuf),
}

/// The "Scenes…" submenu of the add-node menu (Advanced): copy a Scene, Recipe or one of My
/// Presets into this graph as one collapsed group at `pos`.
pub(crate) fn insert_menu(core: &mut Core, cv: &mut CanvasView, pos: Pos2, ui: &mut Ui) {
    let mut pick = None;
    ui.menu_button("Scenes…", |ui| {
        ui.label(
            egui::RichText::new(
                "Add a whole landscape as one group. Its colour and export nodes are left out.",
            )
            .weak()
            .small(),
        );
        egui::ScrollArea::vertical()
            .max_height(360.0)
            .show(ui, |ui| {
                let mut last_group = "";
                for &(slug, name, group) in scene_list() {
                    if group != last_group {
                        ui.label(egui::RichText::new(group).strong());
                        last_group = group;
                    }
                    if ui.button(name).clicked() {
                        pick = Some(Source::Scene(slug));
                    }
                }
                ui.separator();
                ui.label(egui::RichText::new("Recipes").strong());
                for r in tir_learn::all_recipes() {
                    if ui.button(r.name).on_hover_text(r.description).clicked() {
                        pick = Some(Source::Recipe(r.slug, r.name));
                    }
                }
                let presets = cv.presets.refresh(ui.ctx()).to_vec();
                if !presets.is_empty() {
                    ui.separator();
                    ui.label(egui::RichText::new("My Presets").strong());
                    for dir in presets {
                        let name = dir
                            .file_stem()
                            .map(|s| s.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        if ui.button(&name).clicked() {
                            pick = Some(Source::Preset(dir));
                        }
                    }
                }
            });
    });
    let Some(src) = pick else {
        return;
    };
    let g = &core.project.graph;
    let p = [pos.x, pos.y];
    let sinks = &tir_core::groups::SCENE_SINKS;
    let made = match src {
        Source::Scene(slug) => tir_learn::insert_scene_as_group(g, slug, p),
        Source::Recipe(slug, name) => tir_learn::insert_recipe_as_group(g, slug, name, p),
        Source::Preset(dir) => {
            let name = dir
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            // Loaded as a project, so a preset saved by an older Tír is migrated as it is
            // when opened (a Height into a Mask input gets its Normalize).
            tir_project::Project::load(&dir)
                .map_err(|e| format!("{e:#}"))
                .and_then(|src| tir_core::groups::insert_as_group(g, &src.graph, sinks, &name, p))
        }
    };
    let id = g.next_group_id();
    match made.and_then(|a| place_in_view(g, a, cv.view)) {
        Ok(a) => {
            core.pending.push(a);
            cv.selected_group = Some(id);
            core.status = "Added as a collapsed group. Right-click it and choose Set entry… \
                           to feed it your land."
                .into();
        }
        Err(e) => core.status = sentence(&e),
    }
    ui.close();
}

/// Add a node; inside a group it joins that group, in the same undo step.
pub(crate) fn add_node_in_view(core: &mut Core, view: Option<GroupId>, type_id: &str, pos: Pos2) {
    if view.is_none() {
        core.add_node(type_id, [pos.x, pos.y]);
        return;
    }
    let Some(schema) = core.registry.schema(type_id) else {
        return;
    };
    let id = NodeId(core.project.graph.next_id);
    let add = Action::AddNode {
        node: tir_core::Node {
            id,
            type_id: type_id.into(),
            params: schema.default_params(),
            pos: [pos.x, pos.y],
            bypass: false,
            note: String::new(),
            locked: false,
            frozen: false,
        },
    };
    match place_in_view(&core.project.graph, add, view) {
        Ok(a) => {
            core.apply(a);
            core.selected = Some(id);
        }
        Err(e) => core.status = sentence(&e),
    }
}

//! The details panel: every setting of the selected node, docked on the right in every mode
//! and filled the moment a node is selected. A header (name, help, family and id, and the
//! node's flags), a search box, "Changed (n)" with Reset node, then the schema's folding
//! sections ([`tir_core::NodeSchema::sections`]), remembered open or closed per node type.
//! Learning shows only the key settings (and any a lesson step asks for) with their help.

use crate::actions::{self, Clipboard, Command};
use crate::jobs::{Job, Poll};
use crate::notices::Level;
use crate::panels::small_button;
use crate::{Mode, TirApp};
use egui::{Id, RichText, Ui};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use tir_core::schema::{Fidelity, SECTION_MAIN};
use tir_core::{GroupId, NodeId, NodeSchema, ParamKind, ParamSchema, ParamValue};

/// The right panel's tabs: the selected node's settings, and the project's sliders (the
/// Recipe's in Learning).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tab {
    Details,
    Sliders,
}

/// The name of the sliders tab in `mode`.
pub(crate) fn sliders_tab_name(mode: Mode) -> &'static str {
    match mode {
        Mode::Learning => "Recipe",
        Mode::Standard | Mode::Advanced => "Project",
    }
}

/// The Rename box for a node, while it is open.
pub(crate) struct Rename {
    pub node: NodeId,
    pub text: String,
    /// The text box takes keyboard focus on its first frame only.
    focus: bool,
}

impl Rename {
    pub(crate) fn new(node: NodeId, text: String) -> Self {
        Rename {
            node,
            text,
            focus: true,
        }
    }
}

/// A file being chosen for a setting, then brought into the project, on worker threads.
struct Browse {
    /// The project load it began in (`Core::load_count`): its answer belongs to that project.
    load: u64,
    node: Target,
    param: String,
    stage: Stage,
}

/// The node a file is brought in for.
enum Target {
    /// A node already in the graph: the file is set as its own undo step.
    Node(NodeId),
    /// A node added once the file is in (a dropped picture): adding it with the file already
    /// set is one undo step, and nothing is added when the copy fails.
    New { type_id: String, pos: [f32; 2] },
}

enum Stage {
    Choosing {
        job: Job<Option<PathBuf>>,
        dir: PathBuf,
        extensions: Vec<String>,
    },
    Copying(Job<Result<String, String>>),
}

/// Shows the file chooser for a setting: its title and the extensions it offers.
pub(crate) type Picker = Arc<dyn Fn(&str, &[String]) -> Job<Option<PathBuf>> + Send + Sync>;

/// The right panel's state: its tab, the sections open per node type, the search, what was
/// copied, and the Rename box and file chooser in progress.
pub(crate) struct Details {
    /// The tab chosen; `None` until one is, so each mode starts on its own first tab.
    tab: Option<Tab>,
    /// The node and group selected last frame: choosing another one turns to Details.
    seen: (Option<NodeId>, Option<GroupId>),
    /// Per node type, sections the student opened or closed (`"*"`: every section open).
    open: BTreeMap<String, BTreeMap<String, bool>>,
    pub search: String,
    /// Ctrl+F or "/" was pressed: the search box takes focus on the next frame it is drawn.
    focus_search: bool,
    pub clip: Clipboard,
    pub rename: Option<Rename>,
    /// Shows the file chooser (the system's; tests give their own).
    pub picker: Picker,
    browse: Option<Browse>,
}

/// The settings-file key holding [`Details::open`].
const SECTIONS_KEY: &str = crate::settings::keys::DETAILS_SECTIONS;
/// The old key: node types whose single "More settings" fold was open.
const MORE_KEY: &str = crate::settings::keys::MORE_SETTINGS;
/// In [`Details::open`], every section of the type open (migrated from `more_settings`).
const ALL: &str = "*";

/// The sections remembered in the settings `table`, and whether they came from the old
/// `more_settings` list (a type that had More settings open has every section open).
fn open_from(table: &toml::Table) -> (BTreeMap<String, BTreeMap<String, bool>>, bool) {
    if let Some(t) = table.get(SECTIONS_KEY).and_then(|v| v.as_table()) {
        let open = t
            .iter()
            .filter_map(|(ty, v)| {
                let secs = v
                    .as_table()?
                    .iter()
                    .filter_map(|(s, b)| Some((s.clone(), b.as_bool()?)))
                    .collect();
                Some((ty.clone(), secs))
            })
            .collect();
        return (open, false);
    }
    let Some(list) = table.get(MORE_KEY).and_then(|v| v.as_array()) else {
        return (BTreeMap::new(), false);
    };
    let open = list
        .iter()
        .filter_map(|v| v.as_str())
        .map(|ty| (ty.to_string(), BTreeMap::from([(ALL.to_string(), true)])))
        .collect();
    (open, true)
}

/// [`Details::open`] as a TOML value for the settings file.
fn open_to_toml(open: &BTreeMap<String, BTreeMap<String, bool>>) -> toml::Value {
    let table: toml::Table = open
        .iter()
        .map(|(ty, secs)| {
            let secs: toml::Table = secs
                .iter()
                .map(|(s, b)| (s.clone(), toml::Value::Boolean(*b)))
                .collect();
            (ty.clone(), toml::Value::Table(secs))
        })
        .collect();
    toml::Value::Table(table)
}

impl Details {
    /// The sections as last left (migrating the old `more_settings`), on each mode's first tab.
    pub(crate) fn load() -> Self {
        let (open, migrated) = open_from(&crate::read_settings(&crate::settings_path()));
        let d = Details {
            tab: None,
            seen: (None, None),
            open,
            search: String::new(),
            focus_search: false,
            clip: Clipboard::default(),
            rename: None,
            picker: Arc::new(crate::jobs::pick_file),
            browse: None,
        };
        if migrated {
            d.save_open();
        }
        d
    }

    fn save_open(&self) {
        crate::settings::set_value(SECTIONS_KEY, open_to_toml(&self.open));
    }

    /// The tab shown in `mode`: the one chosen, else Details (the Recipe in Learning).
    pub(crate) fn tab(&self, mode: Mode) -> Tab {
        self.tab.unwrap_or(match mode {
            Mode::Learning => Tab::Sliders,
            Mode::Standard | Mode::Advanced => Tab::Details,
        })
    }

    pub(crate) fn set_tab(&mut self, tab: Tab) {
        self.tab = Some(tab);
    }

    /// Show the Details tab (Open settings, a click on a node).
    pub(crate) fn show_details(&mut self) {
        self.tab = Some(Tab::Details);
    }

    /// Turn to Details when a node or group is newly selected (on the canvas, from a menu, the
    /// palette or the Project tab's node list).
    pub(crate) fn follow_selection(&mut self, node: Option<NodeId>, group: Option<GroupId>) {
        let now = (node, group);
        if now != self.seen && (node.is_some() || group.is_some()) {
            self.show_details();
        }
        self.seen = now;
    }

    /// Whether section `title` of `type_id` is open: as the student left it, else open unless
    /// the schema folds it.
    pub(crate) fn section_open(&self, type_id: &str, title: &str, folded: bool) -> bool {
        let kept = self.open.get(type_id);
        kept.and_then(|s| s.get(title).or_else(|| s.get(ALL)))
            .copied()
            .unwrap_or(!folded)
    }

    /// Open or close section `title` for every node of `type_id`, and remember it.
    pub(crate) fn set_section_open(&mut self, type_id: &str, title: &str, open: bool) {
        self.open
            .entry(type_id.to_string())
            .or_default()
            .insert(title.to_string(), open);
        self.save_open();
    }
}

/// Width of a setting's name at the start of its row, in a panel of the default width.
const LABEL_WIDTH: f32 = 110.0;

/// The name column of a row `row` wide: [`LABEL_WIDTH`] in a panel of the default width, and
/// three tenths of a wider one, up to room for the longest names.
fn label_width(row: f32) -> f32 {
    (row * 0.3).clamp(LABEL_WIDTH, 190.0)
}
/// Width of each small button at a row's end.
const TOOL: f32 = 24.0;
/// The search box's widget id.
fn search_id() -> Id {
    Id::new("details-search")
}

/// What is shown of the selected node this frame, read once so the graph is not borrowed
/// while the rows edit it.
struct Shown {
    id: NodeId,
    title: String,
    bypass: bool,
    frozen: bool,
    locked: bool,
    output: bool,
    solo: bool,
    changed: usize,
}

/// The Details tab.
pub(crate) fn details_tab(app: &mut TirApp, ui: &mut Ui) {
    let learning = app.core.mode == Mode::Learning;
    if learning
        && ui
            .link("⬅ Back to the recipe sliders")
            .on_hover_text("The Recipe tab: the sliders this landscape was made with")
            .clicked()
    {
        app.inspector.set_tab(Tab::Sliders);
    }
    let hint = "Select a node on the canvas to see its settings here.";
    let Some(id) = app.core.selected else {
        if app.canvas.selected_group.is_none() {
            ui.label(hint);
        }
        crate::masks_ui::mask_settings(app, ui);
        return;
    };
    // The registry is shared: borrowing a schema from this handle copies nothing.
    let registry = app.core.registry.clone();
    let g = app.core.graph();
    let Some(node) = g.nodes.get(&id) else {
        ui.label(hint);
        return;
    };
    let Some(schema) = registry.schema(&node.type_id) else {
        ui.label(format!("Unknown node type “{}”.", node.type_id));
        return;
    };
    let shown = Shown {
        id,
        title: actions::node_title(node, Some(schema)),
        bypass: node.bypass,
        frozen: node.frozen,
        locked: g.is_locked(id),
        output: g.result_node() == Some(id),
        solo: app.core.solo == Some(id),
        changed: actions::changed_count(node, schema),
    };
    header(app, ui, &shown, schema);
    let read_only = app.core.replay.is_some() || shown.locked || shown.frozen;
    ui.horizontal(|ui| {
        ui.label(format!("Changed ({})", shown.changed))
            .on_hover_text("Settings that differ from their defaults, marked • in the list");
        if ui
            .add_enabled(
                shown.changed > 0 && !read_only,
                egui::Button::new("Reset node").min_size(egui::vec2(0.0, TOOL)),
            )
            .on_hover_text("Every setting of this node back to its default, as one undo step")
            .on_disabled_hover_text(if shown.changed == 0 {
                "Nothing is changed"
            } else {
                "This node cannot be changed now"
            })
            .clicked()
        {
            actions::run(app, Command::ResetNode(id));
        }
    });
    if learning {
        learning_rows(app, ui, id, schema, read_only);
        return;
    }
    search_box(app, ui);
    sections(app, ui, id, schema, read_only);
}

/// The node's name, help, family and id, and its flags as toggles (the canvas's own).
fn header(app: &mut TirApp, ui: &mut Ui, s: &Shown, schema: &NodeSchema) {
    let learning = app.core.mode == Mode::Learning;
    ui.horizontal_wrapped(|ui| {
        ui.heading(&s.title);
        if s.title != schema.label {
            ui.label(RichText::new(format!("({})", schema.label)).weak());
        }
        if schema.fidelity == Fidelity::Approximate {
            ui.label(
                RichText::new("≈ preview")
                    .small()
                    .color(crate::theme::NOTICE),
            )
            .on_hover_text("This node's preview differs in detail from a full-resolution build.");
        }
    });
    let help = RichText::new(&schema.help).italics();
    ui.label(if learning { help.size(15.0) } else { help });
    ui.label(
        RichText::new(format!("{} · node {}", schema.family, s.id.0))
            .weak()
            .small(),
    );
    let editing = app.core.replay.is_none();
    let mut cmd = None;
    ui.horizontal_wrapped(|ui| {
        let view_tip = "View: show only this node in the viewport for now. Not saved.";
        if flag_toggle(ui, s.solo, true, "View", "View", view_tip) {
            cmd = Some(Command::ToggleView(s.id));
        }
        let tip = "Bypass: pass the input straight through, as if this node were not there";
        if flag_toggle(ui, s.bypass, editing, "Bypass", "Bypass", tip) {
            cmd = Some(Command::ToggleBypass(s.id));
        }
        if actions::offers_output(app.core.mode) {
            let text = if s.output { "Output" } else { "Set as output" };
            let tip = "Output: the project's result, saved with it and built and exported";
            if flag_toggle(ui, s.output, editing && !s.output, text, "Output", tip) {
                cmd = Some(Command::SetOutput(s.id));
            }
        }
        if actions::offers_freeze(app.core.mode, s.frozen) {
            let text = if s.frozen { "Unfreeze" } else { "Freeze" };
            let tip = "Freeze: keep this node's result as it is now, whatever changes upstream. The result is saved with the project.";
            if flag_toggle(ui, s.frozen, editing, text, "Freeze", tip) {
                cmd = Some(Command::ToggleFreeze(s.id));
            }
        }
    });
    if let Some(c) = cmd {
        actions::run(app, c);
    }
    if let Some(w) = app.core.node_warnings.get(&s.id) {
        ui.label(RichText::new(format!("⚠ {}", w.join(" "))).color(crate::theme::NOTICE));
    }
    if s.locked {
        ui.label(RichText::new(crate::locked_message(app.core.mode)).weak());
    }
    if s.frozen {
        ui.label(RichText::new(crate::FROZEN).weak());
    }
    // Painting starts here in every mode (it switches to Advanced, where the brush is).
    let paint = match schema.type_id.as_str() {
        tir_nodes::paint::PAINT_MASK => Some((
            "Paint",
            "Paint, erase and smooth this mask on the terrain in the viewport (Esc stops).",
            Command::Paint(s.id),
            !s.locked && !s.frozen,
        )),
        "image_in" => Some((
            "Paint over",
            "Add a Paint Mask on top of this picture's mask and paint on it in the viewport.",
            Command::PaintOver(s.id),
            true,
        )),
        _ => None,
    };
    if let Some((text, tip, cmd, can)) = paint
        && ui
            .add_enabled(
                editing && can,
                egui::Button::new(text).min_size(egui::vec2(TOOL, TOOL)),
            )
            .on_hover_text(tip)
            .clicked()
    {
        actions::run(app, cmd);
    }
    crate::bake::details_button(app, ui, s.id);
    // Outside Advanced the viewport itself says where the path tools are.
    if app.core.mode.advanced() {
        let what = match schema.type_id.as_str() {
            tir_nodes::path::PATH => {
                Some("Click points on the terrain in the viewport to draw its paths.")
            }
            tir_nodes::shapes_node::SHAPES => {
                Some("Click the terrain in the viewport to add shapes.")
            }
            tir_nodes::sculpt::SCULPT => Some("Paint on the terrain in the viewport to sculpt."),
            _ => None,
        };
        if let Some(w) = what {
            ui.label(RichText::new(w).weak());
        }
    }
}

/// One of the header's flags: a toggle button whose state is a check mark and its spoken
/// on/off, never colour alone. True when clicked.
fn flag_toggle(ui: &mut Ui, on: bool, enabled: bool, text: &str, name: &str, tip: &str) -> bool {
    let shown = if on {
        format!("✔ {text}")
    } else {
        text.to_string()
    };
    let r = ui
        .add_enabled(
            enabled,
            egui::Button::selectable(on, shown).min_size(egui::vec2(TOOL, TOOL)),
        )
        .on_hover_text(tip);
    r.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, enabled, on, name));
    r.clicked()
}

/// The search box: Ctrl+F or "/" (with no text box in use) focuses it once, Esc clears it.
fn search_box(app: &mut TirApp, ui: &mut Ui) {
    let ctx = ui.ctx().clone();
    if !ctx.egui_wants_keyboard_input() {
        let asked = ctx.input_mut(|i| {
            let slash = i.consume_key(egui::Modifiers::NONE, egui::Key::Slash);
            if slash {
                // The "/" typed with it must not land in the box it focuses.
                i.events
                    .retain(|e| !matches!(e, egui::Event::Text(t) if t == "/"));
            }
            crate::shortcuts::keys::FIND.pressed(i) || slash
        });
        app.inspector.focus_search |= asked;
    }
    ui.horizontal(|ui| {
        let w = ui.available_width() - TOOL - ui.spacing().item_spacing.x;
        let r = ui.add(
            egui::TextEdit::singleline(&mut app.inspector.search)
                .id(search_id())
                .hint_text(format!(
                    "Search settings ({} or /)",
                    crate::shortcuts::keys::FIND.text()
                ))
                .desired_width(w.max(80.0)),
        );
        r.widget_info(|| {
            egui::WidgetInfo::text_edit(true, "", app.inspector.search.as_str(), "Search settings")
        });
        if std::mem::take(&mut app.inspector.focus_search) {
            r.request_focus();
        }
        let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
        if r.lost_focus() && esc {
            app.inspector.search.clear();
        }
        if !app.inspector.search.is_empty()
            && small_button(ui, true, "×", "Clear the search")
                .on_hover_text("Show every setting again")
                .clicked()
        {
            app.inspector.search.clear();
        }
    });
}

/// Whether setting `ps` of `schema` matches the search `q` (lower case, not empty): by its
/// label or help, or by the node's own name and synonyms (then every setting matches).
pub(crate) fn matches(schema: &NodeSchema, ps: &ParamSchema, q: &str) -> bool {
    let has = |s: &str| s.to_lowercase().contains(q);
    has(&ps.label) || has(&ps.help) || has(&schema.label) || schema.synonyms.iter().any(|s| has(s))
}

/// The schema's sections, filtered by the search; a section with a match opens while searching.
fn sections(app: &mut TirApp, ui: &mut Ui, id: NodeId, schema: &NodeSchema, read_only: bool) {
    let q = app.inspector.search.trim().to_lowercase();
    let searching = !q.is_empty();
    let mut any = false;
    for sec in schema.sections() {
        let rows: Vec<&ParamSchema> = sec
            .params
            .iter()
            .copied()
            .filter(|ps| !searching || matches(schema, ps, &q))
            .collect();
        if rows.is_empty() {
            continue;
        }
        any = true;
        if sec.title == SECTION_MAIN {
            ui.add_space(4.0);
            ui.label(RichText::new(SECTION_MAIN).strong());
            for ps in rows {
                row(app, ui, id, schema, ps, read_only, false);
            }
            continue;
        }
        let type_id = schema.type_id.as_str();
        let open = searching || app.inspector.section_open(type_id, sec.title, sec.folded);
        let r = egui::CollapsingHeader::new(RichText::new(sec.title).strong())
            .id_salt((type_id, sec.title))
            .open(Some(open))
            .show(ui, |ui| {
                for ps in rows {
                    row(app, ui, id, schema, ps, read_only, false);
                }
            });
        if r.header_response.clicked() && !searching {
            app.inspector.set_section_open(type_id, sec.title, !open);
        }
    }
    if searching && !any {
        ui.label(format!(
            "No setting matches “{}”.",
            app.inspector.search.trim()
        ));
    }
}

/// Learning: the key settings (all but the advanced ones on a node with none marked) and any
/// setting a lesson step asks for, each with its help written out.
fn learning_rows(app: &mut TirApp, ui: &mut Ui, id: NodeId, schema: &NodeSchema, read_only: bool) {
    let mut rows: Vec<&ParamSchema> = schema.key_params().collect();
    if rows.is_empty() {
        rows = schema.params.iter().filter(|p| !p.advanced).collect();
    }
    if let Some((n, p)) = crate::learn::step_target(app.core.mode, &app.learn)
        && n == id
        && !rows.iter().any(|ps| ps.name == p)
        && let Some(ps) = schema.param_schema(&p)
    {
        rows.push(ps);
    }
    for ps in rows {
        row(app, ui, id, schema, ps, read_only, true);
    }
}

/// Why `ps` is dimmed: the setting its condition names, and the value it waits for.
fn condition_reason(schema: &NodeSchema, ps: &ParamSchema) -> String {
    let Some(c) = &ps.when else {
        return String::new();
    };
    let label = schema
        .param_schema(&c.param)
        .map_or(c.param.as_str(), |p| p.label.as_str());
    let value = match &c.equals {
        ParamValue::Bool(true) => "On".to_string(),
        ParamValue::Bool(false) => "Off".to_string(),
        v => v.describe(),
    };
    format!("Applies only when {label} is {value}.")
}

/// What a row's right-click menu asked for.
enum RowAct {
    Set(ParamValue),
    Copy,
    Promote,
    Help,
}

/// One setting of a node on one line, as in the details panel; the group mask settings in
/// [`crate::masks_ui`] draw theirs with it too.
pub(crate) fn param_row(
    app: &mut TirApp,
    ui: &mut Ui,
    node: &tir_core::Node,
    schema: &NodeSchema,
    ps: &ParamSchema,
    read_only: bool,
) {
    row(app, ui, node.id, schema, ps, read_only, false);
}

/// One setting of node `id`: its name (bold with "•" when changed), its control with value
/// and unit, ℹ for its help, ↺ to reset (only when changed) and, outside Learning, the slider
/// button. Dimmed, with the reason, when its condition is not met. Right-click for Reset, Copy
/// value, Paste value, Halve, Double, the slider and Help. `big_help` (Learning) writes the
/// help out under the row.
fn row(
    app: &mut TirApp,
    ui: &mut Ui,
    id: NodeId,
    schema: &NodeSchema,
    ps: &ParamSchema,
    read_only: bool,
    big_help: bool,
) {
    let Some(node) = app.core.graph().nodes.get(&id) else {
        return;
    };
    let mut v = actions::value_of(node, ps);
    let applies = schema.is_enabled(ps, &node.params);
    let resettable = !actions::is_drawn(ps);
    let changed_mark = resettable && v != ps.default_value();
    let editable = !read_only && applies;
    let reason = (!applies).then(|| condition_reason(schema, ps));
    // Learning keeps a lesson's sliders as they are: no promoting or removing.
    let promotable = app.core.mode != Mode::Learning && resettable;
    let promoted = app
        .core
        .project
        .promoted
        .iter()
        .any(|p| p.node == id && p.param == ps.name);
    let paste = actions::pasted(ps, &app.inspector.clip);
    let row_id = Id::new(("param-row", id, &ps.name));
    let control_id = Id::new(("param", id, &ps.name));
    let help_id = row_id.with("help");
    let mut help_open = ui.data(|d| d.get_temp::<bool>(help_id)).unwrap_or(false);
    let row_h = ui.spacing().interact_size.y.max(TOOL);
    // Behind the row, for its right-click menu: the controls on top keep their own clicks.
    let menu_rect =
        egui::Rect::from_min_size(ui.cursor().min, egui::vec2(ui.available_width(), row_h));
    let menu = ui.interact(menu_rect, row_id.with("menu"), egui::Sense::click());
    let mut changed = false;
    let mut ended = false;
    let mut act = None;
    let mut label = None;
    ui.horizontal(|ui| {
        ui.set_min_height(row_h);
        let text = if changed_mark {
            format!("• {}", ps.label)
        } else {
            ps.label.clone()
        };
        let mut text = RichText::new(text);
        if changed_mark {
            text = text.strong();
        }
        if !applies {
            text = text.weak();
        }
        let tip = match &reason {
            Some(r) => format!("{}\n{r}", ps.help),
            None => ps.help.clone(),
        };
        // Names start at the left edge, one under another (a name centred in its column made a
        // ragged list), and the column widens with the panel so fewer names are cut short.
        let name_w = label_width(ui.available_width());
        label = Some(
            ui.allocate_ui_with_layout(
                egui::vec2(name_w, row_h),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.set_min_width(name_w);
                    ui.add(
                        egui::Label::new(text)
                            .truncate()
                            .sense(egui::Sense::click()),
                    )
                },
            )
            .inner
            .on_hover_text(tip),
        );
        let tool_w = TOOL + ui.spacing().item_spacing.x;
        let tools = if promotable { 3.0 } else { 2.0 };
        let width = ui.available_width() - tool_w * tools;
        let control = ui.scope(|ui| {
            crate::param_row::param_control(ui, control_id, ps, &mut v, editable, width)
        });
        changed = control.inner;
        if let Some(r) = &reason {
            control.response.on_hover_text(r);
        }
        // The tools sit at the right edge, whatever width the control took.
        ui.add_space((ui.max_rect().right() - ui.cursor().min.x - tool_w * tools).max(0.0));
        if small_button(ui, true, "ℹ", &format!("Help for {}", ps.label))
            .on_hover_text(&ps.help)
            .clicked()
        {
            help_open = !help_open;
        }
        // Reset is shown only on a changed setting, and then always; its place is kept so
        // the rows stay lined up.
        if changed_mark {
            let name = format!("Reset {} to default", ps.label);
            if small_button(ui, !read_only, "↺", &name)
                .on_hover_text("Reset to default")
                .clicked()
            {
                act = Some(RowAct::Set(ps.default_value()));
            }
        } else {
            ui.allocate_exact_size(egui::vec2(TOOL, TOOL), egui::Sense::hover());
        }
        if promotable {
            promote_button(app, ui, id, schema, ps, read_only);
        }
    });
    // The name takes a right-click as well as the space around the controls.
    let menu = match label {
        Some(l) => menu.union(l),
        None => menu,
    };
    menu.context_menu(|ui| {
        let a = row_menu(
            ui,
            ps,
            &v,
            changed_mark,
            editable,
            promotable,
            promoted,
            &paste,
        );
        if a.is_some() {
            act = a;
            ui.close();
        }
    });
    if let Some(why) = crate::param_row::refusal(ui, control_id) {
        ui.label(RichText::new(why).small().color(crate::theme::NOTICE));
    }
    if help_open || big_help {
        let help = RichText::new(&ps.help);
        ui.label(if big_help { help } else { help.weak().small() });
    }
    ui.data_mut(|d| d.insert_temp(help_id, help_open));
    ended |= crate::param_row::edit_ended(ui, control_id);
    if changed && editable {
        commit_param(&mut app.core, id, ps, v.clone());
    }
    // A typed value, a released drag or a click is finished: the next edit is its own step.
    if ended {
        app.core.project.history.seal();
    }
    // Under the Shapes list: the selected shape's own settings.
    if matches!(ps.kind, ParamKind::Shapes) {
        crate::shapes_ui::details_rows(app, ui, id, !editable);
    }
    if crate::param_row::browse_requested(ui, control_id) {
        actions::run(
            app,
            Command::BrowseFile {
                node: id,
                param: ps.name.clone(),
            },
        );
    }
    match act {
        Some(RowAct::Set(new)) if !read_only => {
            actions::set_value_alone(&mut app.core, id, ps, new);
        }
        Some(RowAct::Copy) => {
            ui.ctx().copy_text(v.describe());
            app.inspector.clip.value = Some((std::mem::discriminant(&ps.kind), v));
        }
        Some(RowAct::Promote) => promote_from_menu(app, ui, id, schema, ps),
        Some(RowAct::Help) => {
            ui.data_mut(|d| d.insert_temp(help_id, !help_open));
        }
        _ => {}
    }
}

/// A row's right-click menu; what was chosen.
#[allow(clippy::too_many_arguments)]
fn row_menu(
    ui: &mut Ui,
    ps: &ParamSchema,
    v: &ParamValue,
    changed: bool,
    editable: bool,
    promotable: bool,
    promoted: bool,
    paste: &Option<ParamValue>,
) -> Option<RowAct> {
    let resettable = !actions::is_drawn(ps);
    let mut act = None;
    let mut item = |ui: &mut Ui, on: bool, text: &str, why: &str, a: RowAct| {
        if ui
            .add_enabled(on, egui::Button::new(text))
            .on_disabled_hover_text(why)
            .clicked()
        {
            act = Some(a);
        }
    };
    let locked = "This setting cannot be changed now";
    if resettable {
        let why = if changed {
            locked
        } else {
            "It is at its default"
        };
        item(
            ui,
            editable && changed,
            "Reset to default",
            why,
            RowAct::Set(ps.default_value()),
        );
        item(ui, true, "Copy value", "", RowAct::Copy);
        let why = if paste.is_some() {
            locked
        } else {
            "Copy a value of the same kind of setting first"
        };
        let p = paste.clone().unwrap_or_else(|| ps.default_value());
        item(
            ui,
            editable && paste.is_some(),
            "Paste value",
            why,
            RowAct::Set(p),
        );
    }
    if let (Some(half), Some(double)) =
        (actions::scaled(ps, v, false), actions::scaled(ps, v, true))
    {
        ui.separator();
        item(ui, editable, "Halve", locked, RowAct::Set(half));
        item(ui, editable, "Double", locked, RowAct::Set(double));
    }
    ui.separator();
    if promotable {
        let text = if promoted {
            "Edit slider…"
        } else {
            "Make a slider"
        };
        item(ui, editable, text, locked, RowAct::Promote);
    }
    item(ui, true, "Help", "", RowAct::Help);
    act
}

/// The slider button of a row: ⬆ makes a slider for the setting, ★ edits or removes it (with
/// the slider editor in Advanced). The slider list is copied only while its editor is in use.
fn promote_button(
    app: &mut TirApp,
    ui: &mut Ui,
    id: NodeId,
    schema: &NodeSchema,
    ps: &ParamSchema,
    read_only: bool,
) {
    let advanced = app.core.mode.advanced();
    let promoted_at = app
        .core
        .project
        .promoted
        .iter()
        .position(|p| p.node == id && p.param == ps.name);
    let (symbol, help, name) = match (promoted_at.is_some(), advanced) {
        (true, true) => ("★", "Edit or remove this setting's slider", "Edit slider"),
        (true, false) => ("★", "Remove from the sliders", "Remove slider"),
        (false, true) => ("⬆", "Make a slider for this setting", "Make a slider for"),
        (false, false) => ("⬆", "Promote to the sliders", "Promote to the sliders:"),
    };
    let promote =
        small_button(ui, !read_only, symbol, &format!("{name} {}", ps.label)).on_hover_text(help);
    if !advanced {
        if promote.clicked() {
            toggle_promoted(app, id, schema, ps);
        }
        return;
    }
    if !promote.clicked() && !egui::Popup::is_id_open(ui.ctx(), editor_id(id, ps)) {
        return;
    }
    let list = app.core.project.promoted.clone();
    let sections = crate::sliders::sections_of(&list, &app.core.project.graph, &app.core.registry);
    let (init, existing) = match promoted_at {
        Some(i) => (list[i].clone(), Some((&list[..], &sections[..], i))),
        None => (crate::sliders::new_slider(id, schema, ps), None),
    };
    crate::sliders::slider_editor(app, &promote, "param", ps.kind.clone(), init, existing);
}

/// The id of the Advanced slider editor of `ps` on node `id` (as `sliders::slider_editor`
/// makes it for the details panel).
fn editor_id(id: NodeId, ps: &ParamSchema) -> Id {
    Id::new(("slider-editor", "param", id, ps.name.clone()))
}

/// Promote `ps` to the sliders, or take its slider away, as one undo step.
fn toggle_promoted(app: &mut TirApp, id: NodeId, schema: &NodeSchema, ps: &ParamSchema) {
    let mut list = app.core.project.promoted.clone();
    match list.iter().position(|p| p.node == id && p.param == ps.name) {
        Some(i) => {
            list.remove(i);
        }
        None => list.push(crate::sliders::new_slider(id, schema, ps)),
    }
    app.core.set_promoted(list);
}

/// The row menu's slider entry: the editor in Advanced, else promote or remove at once.
fn promote_from_menu(app: &mut TirApp, ui: &Ui, id: NodeId, schema: &NodeSchema, ps: &ParamSchema) {
    if app.core.mode.advanced() {
        egui::Popup::open_id(ui.ctx(), editor_id(id, ps));
    } else {
        toggle_promoted(app, id, schema, ps);
    }
}

/// A value the details panel changed becomes an undo step. Clearing painted strokes, drawn
/// paths, shapes or sculpt strokes is its own step, never merged into a toolbar edit before
/// it; every other change merges with the drag it is part of.
pub(crate) fn commit_param(core: &mut crate::Core, id: NodeId, ps: &ParamSchema, v: ParamValue) {
    // A setting that refills others (a Foliage Layer's Kind) changes them all in one step; a
    // drag of one merges its frames into that step until the edit is sealed, as any drag does.
    if let Some(step) = change_with_follow_ups(core, id, ps, &v) {
        core.apply_follow_up(step, (id, ps.name.clone()));
    } else if actions::is_drawn(ps) {
        core.set_param_alone(id, &ps.name, v);
    } else {
        core.set_param(id, &ps.name, v);
    }
}

/// Setting `ps` of node `id` to `v` together with every setting the node's change hook
/// ([`NodeSchema::params_after_change`]) then sets differently, as one undo step; `None` when
/// the node has no hook for `ps`.
fn change_with_follow_ups(
    core: &crate::Core,
    id: NodeId,
    ps: &ParamSchema,
    v: &ParamValue,
) -> Option<tir_core::Action> {
    let node = core.graph().nodes.get(&id)?;
    let schema = core.registry.schema(&node.type_id)?;
    let mut params = node.params.clone();
    params.insert(ps.name.clone(), v.clone());
    let after = schema.params_after_change(&ps.name, &params)?;
    let set = |name: &str, new: &ParamValue| tir_core::Action::SetParam {
        node: id,
        name: name.to_string(),
        old: node.params.get(name).cloned(),
        new: new.clone(),
    };
    let mut actions: Vec<tir_core::Action> = after
        .iter()
        .filter(|(k, new)| **k != ps.name && node.params.get(*k) != Some(*new))
        .map(|(k, new)| set(k, new))
        .collect();
    actions.insert(0, set(&ps.name, v));
    Some(tir_core::Action::Group {
        label: format!("Set {}", ps.label),
        actions,
    })
}

/// Open the file chooser for file setting `param` of `node` on a worker thread; the answer
/// lands in a later frame through [`poll_browse`].
pub(crate) fn start_browse(app: &mut TirApp, node: NodeId, param: &str) {
    if app.inspector.browse.is_some() {
        app.core.status = "A file chooser is already open.".into();
        return;
    }
    let ps = app
        .core
        .graph()
        .nodes
        .get(&node)
        .and_then(|n| app.core.registry.schema(&n.type_id))
        .and_then(|s| s.param_schema(param));
    let Some(ParamSchema {
        label,
        kind: ParamKind::File { extensions, .. },
        ..
    }) = ps
    else {
        return;
    };
    let Some(dir) = project_dir(app) else {
        app.core.status = "Save the project first: a chosen file is copied into its folder.".into();
        return;
    };
    let job = (app.inspector.picker)(&format!("Choose {label}"), extensions);
    app.core.notices.clear(BROWSE_NOTICE);
    app.inspector.browse = Some(Browse {
        load: app.core.load_count,
        node: Target::Node(node),
        param: param.to_string(),
        stage: Stage::Choosing {
            job,
            dir,
            extensions: extensions.clone(),
        },
    });
}

/// Bring file `picked` (dropped on the window) in for file setting `param` of a new
/// `type_id` node at canvas point `pos`: the file is copied into the project on a worker, then
/// [`poll_browse`] adds the node with it set, as one undo step. False, with the reason in the
/// status line, when it cannot start.
pub(crate) fn start_copy_new(
    app: &mut TirApp,
    type_id: &str,
    pos: [f32; 2],
    param: &str,
    picked: PathBuf,
) -> bool {
    if app.inspector.browse.is_some() {
        app.core.status =
            "A file is still being brought in: drop this one again in a moment.".into();
        return false;
    }
    let extensions = match app
        .core
        .registry
        .schema(type_id)
        .and_then(|s| s.param_schema(param))
    {
        Some(ParamSchema {
            kind: ParamKind::File { extensions, .. },
            ..
        }) => extensions.clone(),
        _ => return false,
    };
    let Some(dir) = project_dir(app) else {
        app.core.status = "Save the project first: a chosen file is copied into its folder.".into();
        return false;
    };
    app.core.notices.clear(BROWSE_NOTICE);
    app.inspector.browse = Some(Browse {
        load: app.core.load_count,
        node: Target::New {
            type_id: type_id.to_string(),
            pos,
        },
        param: param.to_string(),
        stage: Stage::Copying(Job::spawn("tir-copy-file", move |_| {
            files::project_relative(&dir, &picked, &extensions)
        })),
    });
    true
}

/// Add a `type_id` node at `pos` with file setting `param` set to `rel`, as one undo step, and
/// select it. Refused in Replay (the copy may finish after Replay began).
fn add_with_file(app: &mut TirApp, type_id: &str, pos: [f32; 2], param: &str, rel: String) {
    if app.core.replay.is_some() {
        app.core.status = "Replay is showing; exit it and drop the picture again.".into();
        return;
    }
    let Some(schema) = app.core.registry.schema(type_id).cloned() else {
        return;
    };
    let g = app.core.graph();
    let id = NodeId(g.next_id);
    let mut params = schema.default_params();
    params.insert(param.to_string(), ParamValue::Text(rel.clone()));
    let node = tir_core::Node {
        id,
        type_id: type_id.to_string(),
        params,
        pos,
        bypass: false,
        note: String::new(),
        locked: false,
        frozen: false,
    };
    // Into an empty graph the new node is the only end, so it shows; over a lone start node
    // nothing can be wired into, so it takes over as the output instead.
    let was_empty = g.nodes.is_empty();
    let replaces_start = g.nodes.len() == 1
        && g.wires.is_empty()
        && g.result_node().is_some_and(|r| {
            g.nodes
                .get(&r)
                .and_then(|n| app.core.registry.schema(&n.type_id))
                .is_some_and(|s| s.inputs.is_empty())
        });
    let mut steps = vec![tir_core::Action::AddNode { node }];
    if replaces_start {
        steps.push(tir_core::Action::SetOutput {
            old: g.output,
            new: Some(id),
        });
    }
    let add = tir_core::Action::Group {
        label: format!("Add {}", schema.label),
        actions: steps,
    };
    let in_use = was_empty || replaces_start;
    match crate::groups_ui::place_in_view(g, add, app.canvas.view) {
        Ok(a) => {
            actions::apply_alone(&mut app.core, a);
            if app.core.graph().nodes.contains_key(&id) {
                app.core.selected = Some(id);
                app.canvas.selected_group = None;
                app.core.status = if in_use {
                    format!(
                        "Added {} for {rel}. It is the output, so it shows in the viewport.",
                        schema.label
                    )
                } else {
                    format!(
                        "Added {} for {rel}. Wire its Height or Mask into the graph.",
                        schema.label
                    )
                };
            }
        }
        Err(e) => app.core.status = e,
    }
}

/// The folder a chosen or dropped file is copied into: the project's, or the staging folder
/// of a project not saved yet.
pub(crate) fn project_dir(app: &TirApp) -> Option<PathBuf> {
    app.core
        .project
        .dir
        .clone()
        .or_else(|| app.presets.staging_dir(app.core.load_count))
}

/// The notice a file that could not be brought in leaves.
const BROWSE_NOTICE: &str = "details-file";

/// Bring in a file chosen since the last frame (copied into the project on a worker first), as
/// its own undo step. Called every frame.
pub(crate) fn poll_browse(app: &mut TirApp, ctx: &egui::Context) {
    let Some(b) = &mut app.inspector.browse else {
        return;
    };
    // Another project was opened since: the file was for the old one, so nothing is set or added.
    if b.load != app.core.load_count {
        app.inspector.browse = None;
        return;
    }
    let answer = match &b.stage {
        Stage::Choosing {
            job,
            dir,
            extensions,
        } => match job.poll() {
            Poll::Pending => None,
            Poll::Done(None) => Some(Ok(None)),
            Poll::Done(Some(picked)) => {
                let (dir, extensions) = (dir.clone(), extensions.clone());
                b.stage = Stage::Copying(Job::spawn("tir-copy-file", move |_| {
                    files::project_relative(&dir, &picked, &extensions)
                }));
                None
            }
            Poll::Stopped(e) => Some(Err(format!("The file chooser stopped: {e}"))),
        },
        Stage::Copying(job) => match job.poll() {
            Poll::Pending => None,
            Poll::Done(r) => Some(r.map(Some)),
            Poll::Stopped(e) => Some(Err(format!("The file could not be copied: {e}"))),
        },
    };
    let Some(answer) = answer else {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
        return;
    };
    let Some(b) = app.inspector.browse.take() else {
        return;
    };
    match answer {
        Ok(Some(rel)) => match b.node {
            Target::Node(node) => {
                let ps = app
                    .core
                    .graph()
                    .nodes
                    .get(&node)
                    .and_then(|n| app.core.registry.schema(&n.type_id))
                    .and_then(|s| s.param_schema(&b.param))
                    .cloned();
                match ps {
                    Some(ps) => {
                        actions::set_value_alone(&mut app.core, node, &ps, ParamValue::Text(rel))
                    }
                    None => app.core.status = "The node the file was for is gone.".into(),
                }
            }
            Target::New { type_id, pos } => add_with_file(app, &type_id, pos, &b.param, rel),
        },
        Ok(None) => {}
        Err(e) => app.core.notices.set(BROWSE_NOTICE, Level::Error, e),
    }
}

/// The Rename box, while it is open: Enter or Rename gives the node its name (an empty name
/// goes back to its kind's), Esc or Cancel leaves it.
pub(crate) fn rename_modal(app: &mut TirApp, ctx: &egui::Context) {
    let Some(r) = &mut app.inspector.rename else {
        return;
    };
    let mut done = None;
    let shown = egui::Modal::new(Id::new("rename-node")).show(ctx, |ui| {
        ui.set_width(320.0);
        ui.heading("Rename node");
        ui.label("Leave it empty to use the kind of node's own name.");
        let t = ui.add(
            egui::TextEdit::singleline(&mut r.text)
                .char_limit(actions::MAX_NAME_CHARS)
                .desired_width(f32::INFINITY),
        );
        t.widget_info(|| egui::WidgetInfo::text_edit(true, "", r.text.as_str(), "New name"));
        if std::mem::take(&mut r.focus) {
            t.request_focus();
        }
        if t.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            done = Some(true);
        }
        ui.horizontal(|ui| {
            if ui.button("Rename").clicked() {
                done = Some(true);
            }
            if ui.button("Cancel").clicked() {
                done = Some(false);
            }
        });
    });
    if shown.should_close() && done.is_none() {
        done = Some(false);
    }
    let Some(commit) = done else {
        return;
    };
    let Some(r) = app.inspector.rename.take() else {
        return;
    };
    if commit && let Some(a) = actions::rename_action(app.core.graph(), r.node, &r.text) {
        actions::apply_alone(&mut app.core, a);
    }
}

pub(crate) mod files;
#[cfg(test)]
mod tests;

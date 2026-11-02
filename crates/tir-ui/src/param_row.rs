//! The control for one node setting, drawn from its schema: a slider with its value and unit
//! (click the value to type an exact number such as "1.5 km"; Shift drags finely), an on/off
//! switch, side-by-side buttons for up to four choices, or a drop-down for more. It knows
//! nothing about the app, so the node panel's rows and a node on the canvas can both draw it.

use egui::{Id, Ui, WidgetInfo, WidgetType};
use tir_core::{ParamKind, ParamSchema, ParamValue, Unit};

/// Choices up to this many are side-by-side buttons; more are a drop-down.
pub(crate) const SEGMENTED_MAX: usize = 4;

/// Width of the typed value next to a slider.
const VALUE_WIDTH: f32 = 70.0;

/// Shift held while dragging moves the slider this many times more slowly.
const FINE: f32 = 0.1;

/// Draw the control for `ps` editing `v`, `width` points wide; `id` keeps controls of the same
/// setting on different nodes apart. A screen reader calls it by the setting's label. True when
/// the student changed the value (always within the schema's range). [`edit_ended`] then says
/// whether that edit is finished (a typed value, a released drag, a click), so the caller can
/// make it its own undo step.
pub(crate) fn param_control(
    ui: &mut Ui,
    id: Id,
    ps: &ParamSchema,
    v: &mut ParamValue,
    enabled: bool,
    width: f32,
) -> bool {
    let (changed, ended) = control(ui, id, ps, v, enabled, width);
    if ended {
        ui.data_mut(|d| d.insert_temp(id.with("ended"), true));
    }
    changed
}

/// Whether the edit of the control drawn with `id` this frame is finished: a typed value was
/// committed, a drag was let go, or a switch, choice or button was clicked. Asking clears it.
pub(crate) fn edit_ended(ui: &Ui, id: Id) -> bool {
    ui.data_mut(|d| d.remove_temp::<bool>(id.with("ended")))
        .unwrap_or(false)
}

/// A Shift drag in progress on a slider: where it started (0..1 along the slider) and how far
/// the pointer has moved since, in points.
#[derive(Clone, Copy, Default)]
struct FineDrag {
    start: f32,
    moved: f32,
}

/// Shift held while dragging slider `s` moves it [`FINE`] times as fast as the pointer, from
/// where it was (`old`, 0..1) when the Shift drag began. The position to use this frame, 0..1,
/// also on the frame the drag is let go (when the slider itself jumps to the pointer); `None`
/// leaves the slider's own value.
fn fine_drag(ui: &Ui, id: Id, s: &egui::Response, old: f32) -> Option<f32> {
    let key = id.with("fine");
    let state = ui.data(|d| d.get_temp::<FineDrag>(key));
    let at = |st: FineDrag| (st.start + FINE * st.moved / s.rect.width().max(1.0)).clamp(0.0, 1.0);
    if s.dragged() && ui.input(|i| i.modifiers.shift_only()) {
        let mut st = state.unwrap_or(FineDrag {
            start: old,
            moved: 0.0,
        });
        st.moved += s.drag_delta().x;
        ui.data_mut(|d| d.insert_temp(key, st));
        return Some(at(st));
    }
    if state.is_some() {
        ui.data_mut(|d| d.remove_temp::<FineDrag>(key));
    }
    if s.drag_stopped() {
        state.map(at)
    } else {
        None
    }
}

/// [`param_control`]'s work: (changed, the edit is finished).
fn control(
    ui: &mut Ui,
    id: Id,
    ps: &ParamSchema,
    v: &mut ParamValue,
    enabled: bool,
    width: f32,
) -> (bool, bool) {
    let name = ps.label.as_str();
    match (&ps.kind, v) {
        (ParamKind::Float { min, max, log, .. }, ParamValue::Float(f)) => {
            let log = *log && *min > 0.0;
            let slider_w = (width - VALUE_WIDTH - ui.spacing().item_spacing.x).max(40.0);
            let old = *f;
            ui.spacing_mut().slider_width = slider_w;
            let s = ui.add_enabled(
                enabled,
                egui::Slider::new(f, *min..=*max)
                    .show_value(false)
                    .clamping(egui::SliderClamping::Always)
                    .logarithmic(log),
            );
            s.widget_info(|| WidgetInfo::slider(enabled, *f as f64, name));
            let mut changed = s.changed();
            if let Some(t) = fine_drag(ui, id, &s, to_t(old, *min, *max, log)) {
                *f = from_t(t, *min, *max, log);
                changed = *f != old;
            }
            let span = max - min;
            let speed = if log {
                (f.abs().max(*min) * 0.01) as f64
            } else {
                (span / 400.0) as f64
            };
            let unit = ps.unit;
            let d = ui.add_enabled(
                enabled,
                egui::DragValue::new(f)
                    .range(*min..=*max)
                    .speed(speed)
                    .max_decimals(decimals(span, unit))
                    .suffix(unit.suffix())
                    .custom_parser(move |t| parse_with_unit(t, unit))
                    .update_while_editing(false),
            );
            d.widget_info(|| value_info(enabled, *f as f64, name));
            changed |= d.changed();
            *f = f.clamp(*min, *max);
            (changed, ended(changed, &[&s, &d]))
        }
        (ParamKind::Int { min, max, .. }, ParamValue::Int(i)) => {
            let slider_w = (width - VALUE_WIDTH - ui.spacing().item_spacing.x).max(40.0);
            let old = *i;
            ui.spacing_mut().slider_width = slider_w;
            let s = ui.add_enabled(
                enabled,
                egui::Slider::new(i, *min..=*max)
                    .show_value(false)
                    .clamping(egui::SliderClamping::Always),
            );
            s.widget_info(|| WidgetInfo::slider(enabled, *i as f64, name));
            let mut changed = s.changed();
            let span = (*max - *min) as f32;
            if let Some(t) = fine_drag(ui, id, &s, (old - *min) as f32 / span.max(1.0)) {
                *i = *min + (t * span).round() as i32;
                changed = *i != old;
            }
            let unit = ps.unit;
            let d = ui.add_enabled(
                enabled,
                egui::DragValue::new(i)
                    .range(*min..=*max)
                    .speed(((*max - *min) as f64 / 400.0).max(0.05))
                    .suffix(unit.suffix())
                    .custom_parser(move |t| parse_with_unit(t, unit))
                    .update_while_editing(false),
            );
            d.widget_info(|| value_info(enabled, *i as f64, name));
            changed |= d.changed();
            *i = (*i).clamp(*min, *max);
            (changed, ended(changed, &[&s, &d]))
        }
        (ParamKind::Seed { .. }, ParamValue::Int(i)) => {
            let d = ui.add_enabled(enabled, egui::DragValue::new(i));
            d.widget_info(|| value_info(enabled, *i as f64, name));
            let mut changed = d.changed();
            let b = ui
                .add_enabled(enabled, egui::Button::new("New seed"))
                .on_hover_text("Another random pattern with the same character");
            if b.clicked() {
                *i = (*i).wrapping_mul(1103515245).wrapping_add(12345) & 0x7fff_ffff;
                changed = true;
            }
            (changed, ended(changed, &[&d]))
        }
        (ParamKind::Bool { .. }, ParamValue::Bool(b)) => {
            let changed = switch(ui, enabled, b, name).changed();
            (changed, changed)
        }
        (ParamKind::Enum { options, .. }, ParamValue::Enum(s)) => {
            let changed = choice(ui, id, enabled, options, s, name, width);
            (changed, changed)
        }
        (ParamKind::Text { .. }, ParamValue::Text(t)) => {
            let file = ps.name == "path";
            let w = if file { width - 32.0 } else { width };
            let r = ui.add_enabled(
                enabled,
                egui::TextEdit::singleline(t).desired_width(w.max(40.0)),
            );
            r.widget_info(|| WidgetInfo::text_edit(enabled, "", t.as_str(), name));
            let mut changed = r.changed();
            // Typing is one step, finished when the text box is left.
            let mut ended = r.lost_focus();
            if file
                && crate::panels::small_button(ui, enabled, "…", "Choose a file")
                    .on_hover_text("Choose a file")
                    .clicked()
                && let Some(f) = rfd::FileDialog::new()
                    .add_filter("Images", &["png", "jpg", "jpeg", "tif", "tiff"])
                    .pick_file()
            {
                *t = f.display().to_string();
                changed = true;
                ended = true;
            }
            (changed, ended)
        }
        (ParamKind::Strokes, v @ ParamValue::Strokes(_)) => {
            let empty = v.strokes().is_none_or(|l| l.is_empty());
            ui.label(v.describe());
            // Clearing every stroke is one undo step.
            let changed = clear(ui, enabled && !empty, "Take away every stroke", v, ps);
            (changed, changed)
        }
        (ParamKind::Paths, v @ ParamValue::Paths(_)) => {
            let empty = v.paths().is_none_or(|l| l.is_empty());
            ui.label(v.describe());
            // Clearing every path is one undo step.
            let changed = clear(ui, enabled && !empty, "Delete every path", v, ps);
            (changed, changed)
        }
        _ => (false, false),
    }
}

/// A slider or typed value's edit is finished when a drag on any of `parts` is let go, or when
/// it changed without a drag (a typed value committed, an arrow key).
fn ended(changed: bool, parts: &[&egui::Response]) -> bool {
    parts.iter().any(|r| r.drag_stopped()) || (changed && !parts.iter().any(|r| r.dragged()))
}

fn clear(ui: &mut Ui, enabled: bool, help: &str, v: &mut ParamValue, ps: &ParamSchema) -> bool {
    if enabled
        && ui
            .add(egui::Button::new("Clear").small())
            .on_hover_text(help)
            .clicked()
    {
        *v = ps.default_value();
        return true;
    }
    false
}

/// A typed value's accessible description: its number and the setting's name.
fn value_info(enabled: bool, value: f64, name: &str) -> WidgetInfo {
    WidgetInfo {
        label: Some(name.to_string()),
        ..WidgetInfo::drag_value(enabled, value)
    }
}

/// Decimal places shown for a value over `span` in `unit`: whole metres and years over wide
/// ranges, finer for small ones.
fn decimals(span: f32, unit: Unit) -> usize {
    match unit {
        Unit::Ratio => 2,
        _ if span >= 1000.0 => 0,
        _ if span >= 10.0 => 1,
        _ => 2,
    }
}

/// Where `v` sits along a slider from `min` to `max` (0..1), on a log scale when `log`.
fn to_t(v: f32, min: f32, max: f32, log: bool) -> f32 {
    if log {
        (v.max(min).ln() - min.ln()) / (max.ln() - min.ln())
    } else {
        (v - min) / (max - min).max(f32::EPSILON)
    }
}

fn from_t(t: f32, min: f32, max: f32, log: bool) -> f32 {
    if log {
        (min.ln() + t * (max.ln() - min.ln())).exp().clamp(min, max)
    } else {
        min + t * (max - min)
    }
}

/// Read a typed value in the setting's unit: "1500", "1500 m", "1.5 km", "35°", "35 deg",
/// "2000 years", "2 kyr", "50 %", and "50%" for a 0..1 strength (0.5). A comma before one or
/// two digits is a decimal point ("1,5 km"); otherwise commas separate thousands ("1,500 m").
/// `None` for anything else, so the value stays as it was.
pub(crate) fn parse_with_unit(text: &str, unit: Unit) -> Option<f64> {
    let t = decimal_comma(&text.trim().to_lowercase().replace('_', ""));
    let split = t
        .find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+')))
        .unwrap_or(t.len());
    let (number, rest) = t.split_at(split);
    let number: f64 = number.trim().parse().ok()?;
    let factor = match (unit, rest.trim()) {
        (_, "") => 1.0,
        (Unit::Metres, "m" | "metre" | "metres" | "meter" | "meters") => 1.0,
        (Unit::Metres, "km") => 1000.0,
        (Unit::Degrees, "°" | "deg" | "degree" | "degrees") => 1.0,
        (Unit::Years, "y" | "yr" | "yrs" | "year" | "years") => 1.0,
        (Unit::Years, "k" | "kyr" | "ka" | "thousand years") => 1000.0,
        (Unit::Years, "myr" | "ma" | "million years") => 1e6,
        (Unit::Percent, "%") => 1.0,
        (Unit::Ratio, "%") => 0.01,
        _ => return None,
    };
    let v = number * factor;
    v.is_finite().then_some(v)
}

/// `t` with its commas read: a single comma followed by one or two digits, with no dot in the
/// number, becomes a decimal point; every other comma is a thousands separator and goes.
fn decimal_comma(t: &str) -> String {
    if let Some(i) = t.find(',')
        && !t.contains('.')
        && t.matches(',').count() == 1
        && (1..=2).contains(&t[i + 1..].chars().take_while(char::is_ascii_digit).count())
    {
        return t.replacen(',', ".", 1);
    }
    t.replace(',', "")
}

/// An on/off switch with "On" or "Off" written beside it, so its state is never colour alone.
/// Space or Enter toggles it when it has keyboard focus.
pub(crate) fn switch(ui: &mut Ui, enabled: bool, on: &mut bool, name: &str) -> egui::Response {
    let h = ui.spacing().interact_size.y;
    let size = egui::vec2(h * 1.8, h);
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, mut r) = ui.allocate_exact_size(size, sense);
    if r.clicked() {
        *on = !*on;
        r.mark_changed();
    }
    r.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, enabled, *on, name));
    if ui.is_rect_visible(rect) {
        let t = ui.ctx().animate_bool_responsive(r.id, *on);
        let visuals = ui.style().interact_selectable(&r, *on);
        let track = rect.shrink2(egui::vec2(0.0, h * 0.15));
        let radius = 0.5 * track.height();
        let fill = if enabled {
            visuals.bg_fill
        } else {
            ui.visuals().widgets.noninteractive.bg_fill
        };
        ui.painter().rect(
            track,
            radius,
            fill,
            visuals.bg_stroke,
            egui::StrokeKind::Inside,
        );
        let x = egui::lerp((track.left() + radius)..=(track.right() - radius), t);
        ui.painter().circle(
            egui::pos2(x, track.center().y),
            0.75 * radius,
            visuals.fg_stroke.color,
            visuals.fg_stroke,
        );
    }
    ui.add_enabled(enabled, egui::Label::new(if *on { "On" } else { "Off" }));
    r
}

/// A side-by-side choice's text: the chosen one has a check mark, so it is never colour alone.
fn segment_text(option: &str, chosen: bool) -> String {
    if chosen {
        format!("✔ {option}")
    } else {
        option.to_string()
    }
}

/// One of `options`: side-by-side buttons for up to [`SEGMENTED_MAX`], else a drop-down.
fn choice(
    ui: &mut Ui,
    id: Id,
    enabled: bool,
    options: &[String],
    s: &mut String,
    name: &str,
    width: f32,
) -> bool {
    let mut changed = false;
    if options.len() <= SEGMENTED_MAX {
        ui.add_enabled_ui(enabled, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for o in options {
                let r = ui.selectable_value(s, o.clone(), segment_text(o, *s == *o));
                r.widget_info(|| {
                    WidgetInfo::selected(WidgetType::Button, enabled, *s == *o, o.as_str())
                });
                changed |= r.changed();
            }
        });
    } else {
        let r = ui.add_enabled_ui(enabled, |ui| {
            egui::ComboBox::from_id_salt(id)
                .selected_text(s.clone())
                .width(width.max(80.0))
                .show_ui(ui, |ui| {
                    for o in options {
                        changed |= ui.selectable_value(s, o.clone(), o).changed();
                    }
                })
                .response
        });
        r.inner
            .widget_info(|| WidgetInfo::labeled(WidgetType::ComboBox, enabled, name));
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_values_read_their_units() {
        assert_eq!(parse_with_unit("1500", Unit::Metres), Some(1500.0));
        assert_eq!(parse_with_unit(" 1500 m ", Unit::Metres), Some(1500.0));
        assert_eq!(parse_with_unit("1.5 km", Unit::Metres), Some(1500.0));
        assert_eq!(parse_with_unit("1,500m", Unit::Metres), Some(1500.0));
        assert_eq!(parse_with_unit("35°", Unit::Degrees), Some(35.0));
        assert_eq!(parse_with_unit("35 deg", Unit::Degrees), Some(35.0));
        assert_eq!(parse_with_unit("2 kyr", Unit::Years), Some(2000.0));
        assert_eq!(parse_with_unit("800 yr", Unit::Years), Some(800.0));
        assert_eq!(parse_with_unit("-20 m", Unit::Metres), Some(-20.0));
        assert_eq!(parse_with_unit("0.4", Unit::Ratio), Some(0.4));
        // A unit that does not belong to the setting, or no number, changes nothing.
        assert_eq!(parse_with_unit("3 km", Unit::Degrees), None);
        assert_eq!(parse_with_unit("tall", Unit::Metres), None);
    }

    #[test]
    fn a_comma_before_one_or_two_digits_is_a_decimal_point() {
        assert_eq!(parse_with_unit("1,5", Unit::Metres), Some(1.5));
        assert_eq!(parse_with_unit("1,5 km", Unit::Metres), Some(1500.0));
        assert_eq!(parse_with_unit("0,25", Unit::Ratio), Some(0.25));
        // Three digits after it, or several commas, or a dot as well: thousands.
        assert_eq!(parse_with_unit("1,500", Unit::Metres), Some(1500.0));
        assert_eq!(parse_with_unit("1,500 m", Unit::Metres), Some(1500.0));
        assert_eq!(
            parse_with_unit("1,250,000 yr", Unit::Years),
            Some(1_250_000.0)
        );
        assert_eq!(parse_with_unit("1,500.5", Unit::Metres), Some(1500.5));
    }

    #[test]
    fn a_percentage_on_a_strength_is_a_fraction() {
        assert_eq!(parse_with_unit("50%", Unit::Ratio), Some(0.5));
        assert_eq!(parse_with_unit("5 %", Unit::Ratio), Some(0.05));
        // A setting already in percent keeps the number.
        assert_eq!(parse_with_unit("50%", Unit::Percent), Some(50.0));
    }

    /// One headless frame of `param_control` for `ps` editing `v`, Shift held when `shift`.
    /// Returns whether it changed, whether the edit ended, and the slider's rect.
    fn drag_frame(
        ctx: &egui::Context,
        ps: &ParamSchema,
        v: &mut ParamValue,
        events: Vec<egui::Event>,
        shift: bool,
    ) -> (bool, bool, Option<egui::Rect>) {
        let held = egui::Event::ModifiersChanged(if shift {
            egui::Modifiers::SHIFT
        } else {
            egui::Modifiers::NONE
        });
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(600.0, 200.0),
            )),
            events: std::iter::once(held).chain(events).collect(),
            ..Default::default()
        };
        let (mut changed, mut ended) = (false, false);
        let mut out = ctx.run_ui(input, |ui| {
            changed = param_control(ui, Id::new("t"), ps, v, true, 300.0);
            ended = edit_ended(ui, Id::new("t"));
        });
        out.textures_delta.clear();
        let slider = out.platform_output.accesskit_update.and_then(|u| {
            u.nodes.iter().find_map(|(_, n)| {
                let b = n.bounds()?;
                (n.role() == egui::accesskit::Role::Slider).then(|| {
                    egui::Rect::from_min_max(
                        egui::pos2(b.x0 as f32, b.y0 as f32),
                        egui::pos2(b.x1 as f32, b.y1 as f32),
                    )
                })
            })
        });
        (changed, ended, slider)
    }

    /// Drag the slider of `ps` from its middle `dx` points to the right in small steps with
    /// Shift held, then let go. Returns the value just before letting go, after it, the
    /// slider's width and whether the edit ended only on the frame it was let go.
    fn shift_drag(ps: &ParamSchema, v: &mut ParamValue, dx: f32) -> (f32, f32, f32, bool) {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        drag_frame(&ctx, ps, v, vec![], true);
        let rect = drag_frame(&ctx, ps, v, vec![], true).2.expect("a slider");
        let at = rect.center();
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::SHIFT,
        };
        drag_frame(&ctx, ps, v, vec![egui::Event::PointerMoved(at)], true);
        let mut ended_early = drag_frame(&ctx, ps, v, vec![button(at, true)], true).1;
        let steps = 40;
        let mut pos = at;
        for _ in 0..steps {
            pos.x += dx / steps as f32;
            ended_early |= drag_frame(&ctx, ps, v, vec![egui::Event::PointerMoved(pos)], true).1;
        }
        let held = v.as_f32();
        let (_, ended, _) = drag_frame(&ctx, ps, v, vec![button(pos, false)], true);
        drag_frame(&ctx, ps, v, vec![], true);
        (held, v.as_f32(), rect.width(), ended && !ended_early)
    }

    #[test]
    fn shift_drags_a_tenth_as_fast_and_holds_when_let_go() {
        let ps = ParamSchema::float("h", "Height", "", Unit::Metres, 0.0, 1000.0, 500.0);
        let mut v = ps.default_value();
        let (held, after, width, ended) = shift_drag(&ps, &mut v, 100.0);
        let expected = 500.0 + FINE * 100.0 / width * 1000.0;
        assert!((held - expected).abs() < 1.0, "{held} vs {expected}");
        assert_eq!(after, held, "letting go keeps the fine value");
        assert!(ended, "the drag is one edit, finished when let go");
    }

    #[test]
    fn shift_drags_whole_number_sliders_too() {
        let ps = ParamSchema::int("n", "Count", "", 0, 100, 50);
        let mut v = ps.default_value();
        let (held, after, width, _) = shift_drag(&ps, &mut v, 200.0);
        let expected = 50.0 + (FINE * 200.0 / width * 100.0).round();
        assert!(held > 50.0, "small steps add up: {held}");
        assert_eq!(held, expected);
        assert_eq!(after, held);
    }

    #[test]
    fn side_by_side_choices_mark_the_chosen_one_without_colour() {
        let ps = ParamSchema::enumeration("p", "Profile", "", &["Ridge", "Valley"], 0);
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut v = ps.default_value();
        let mut texts = vec![];
        let mut toggled = vec![];
        for _ in 0..2 {
            let mut out = ctx.run_ui(Default::default(), |ui| {
                param_control(ui, Id::new("t"), &ps, &mut v, true, 300.0);
            });
            out.textures_delta.clear();
            texts = out
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                    _ => None,
                })
                .collect();
            toggled = out
                .platform_output
                .accesskit_update
                .map(|u| {
                    u.nodes
                        .iter()
                        .filter(|(_, n)| n.role() == egui::accesskit::Role::Button)
                        .map(|(_, n)| format!("{:?} {:?}", n.label(), n.toggled()))
                        .collect()
                })
                .unwrap_or_default();
        }
        assert!(texts.iter().any(|t| t == "✔ Ridge"), "{texts:?}");
        assert!(texts.iter().any(|t| t == "Valley"), "{texts:?}");
        assert!(
            toggled.contains(&"Some(\"Ridge\") Some(True)".into()),
            "{toggled:?}"
        );
        assert!(
            toggled.contains(&"Some(\"Valley\") Some(False)".into()),
            "{toggled:?}"
        );
    }

    #[test]
    fn fine_drag_maps_back_along_log_and_linear_sliders() {
        for log in [false, true] {
            for v in [1.0f32, 37.0, 1500.0, 100000.0] {
                let t = to_t(v, 1.0, 100000.0, log);
                let back = from_t(t, 1.0, 100000.0, log);
                assert!((back - v).abs() / v < 1e-3, "{log} {v} {back}");
            }
        }
    }

    /// Draw `param_control` for `ps` in a headless frame; returns what a screen reader gets for
    /// each widget: its name, its value and whether it is switched on.
    fn names(ps: &ParamSchema) -> Vec<String> {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut v = ps.default_value();
        let mut found = vec![];
        for _ in 0..2 {
            let mut out = ctx.run_ui(Default::default(), |ui| {
                param_control(ui, Id::new("t"), ps, &mut v, true, 300.0);
            });
            out.textures_delta.clear();
            found = out
                .platform_output
                .accesskit_update
                .map(|u| {
                    u.nodes
                        .iter()
                        .filter(|(_, n)| n.label().is_some() || n.value().is_some())
                        .map(|(_, n)| format!("{:?} {:?} {:?}", n.label(), n.value(), n.toggled()))
                        .collect()
                })
                .unwrap_or_default();
        }
        found
    }

    #[test]
    fn a_bool_is_a_switch_labelled_with_its_name_and_state_in_words() {
        let names = names(&ParamSchema::boolean("on", "Mirror", "", false));
        assert!(
            names
                .iter()
                .any(|n| n.starts_with("Some(\"Mirror\")") && n.ends_with("Some(False)")),
            "{names:?}"
        );
        assert!(names.iter().any(|n| n.contains("\"Off\"")), "{names:?}");
    }

    #[test]
    fn sliders_and_values_carry_the_setting_name() {
        let ps = ParamSchema::float("h", "Height", "", Unit::Metres, 0.0, 9000.0, 800.0);
        let names = names(&ps);
        assert!(
            names
                .iter()
                .filter(|n| n.starts_with("Some(\"Height\")"))
                .count()
                >= 2,
            "slider and value: {names:?}"
        );
    }
}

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
/// the student changed the value (always within the schema's range).
pub(crate) fn param_control(
    ui: &mut Ui,
    id: Id,
    ps: &ParamSchema,
    v: &mut ParamValue,
    enabled: bool,
    width: f32,
) -> bool {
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
            if s.dragged() && ui.input(|i| i.modifiers.shift_only()) {
                let t = to_t(old, *min, *max, log) + FINE * s.drag_delta().x / s.rect.width();
                *f = from_t(t.clamp(0.0, 1.0), *min, *max, log);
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
            changed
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
            if s.dragged() && ui.input(|x| x.modifiers.shift_only()) {
                let span = (*max - *min) as f32;
                let t =
                    (old - *min) as f32 / span.max(1.0) + FINE * s.drag_delta().x / s.rect.width();
                *i = *min + (t.clamp(0.0, 1.0) * span).round() as i32;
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
            changed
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
            changed
        }
        (ParamKind::Bool { .. }, ParamValue::Bool(b)) => switch(ui, enabled, b, name).changed(),
        (ParamKind::Enum { options, .. }, ParamValue::Enum(s)) => {
            choice(ui, id, enabled, options, s, name, width)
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
            }
            changed
        }
        (ParamKind::Strokes, v @ ParamValue::Strokes(_)) => {
            let empty = v.strokes().is_none_or(|l| l.is_empty());
            ui.label(v.describe());
            // Clearing every stroke is one undo step.
            clear(ui, enabled && !empty, "Take away every stroke", v, ps)
        }
        (ParamKind::Paths, v @ ParamValue::Paths(_)) => {
            let empty = v.paths().is_none_or(|l| l.is_empty());
            ui.label(v.describe());
            // Clearing every path is one undo step.
            clear(ui, enabled && !empty, "Delete every path", v, ps)
        }
        _ => false,
    }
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
/// "2000 years", "2 kyr", "50 %". Thousands separators are ignored. `None` for anything else, so
/// the value stays as it was.
pub(crate) fn parse_with_unit(text: &str, unit: Unit) -> Option<f64> {
    let t = text.trim().to_lowercase().replace([',', '_'], "");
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
        _ => return None,
    };
    let v = number * factor;
    v.is_finite().then_some(v)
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
                let r = ui.selectable_value(s, o.clone(), o.as_str());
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

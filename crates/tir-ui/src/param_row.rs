//! The control for one node setting, drawn from its schema: a slider with its value and unit
//! (click the value to type an exact number such as "1.5 km"; Shift drags finely), an on/off
//! switch, side-by-side buttons for up to four choices, a drop-down for more, a text box that
//! commits on Enter, or a file path with Browse. It knows nothing about the app, so the details
//! panel's rows and a node on the canvas can both draw it; a Browse click is handed back with
//! [`browse_requested`] for the caller to open the chooser off the UI thread.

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
            // The slider spans the useful range; a typed value may go to the hard limits.
            let (lo, hi) = ps.slider_range().unwrap_or((*min, *max));
            let log = *log && lo > 0.0;
            let slider_w = (width - VALUE_WIDTH - ui.spacing().item_spacing.x).max(40.0);
            let old = *f;
            ui.spacing_mut().slider_width = slider_w;
            let s = ui.add_enabled(
                enabled,
                egui::Slider::new(f, lo..=hi)
                    .show_value(false)
                    .clamping(egui::SliderClamping::Edits)
                    .logarithmic(log),
            );
            s.widget_info(|| WidgetInfo::slider(enabled, *f as f64, name));
            let mut changed = s.changed();
            if let Some(t) = fine_drag(ui, id, &s, to_t(old, lo, hi, log)) {
                *f = from_t(t, lo, hi, log);
                changed = *f != old;
            }
            let span = max - min;
            let speed = if log {
                (f.abs().max(lo) * 0.01) as f64
            } else {
                ((hi - lo) / 400.0) as f64
            };
            let unit = ps.unit;
            let mut dv = egui::DragValue::new(f)
                .range(*min..=*max)
                // A value already outside the range (a narrowed slider) is left until edited.
                .clamp_existing_to_range(false)
                .speed(speed)
                .max_decimals(decimals(span, unit))
                .custom_parser(typed_value(ui.ctx().clone(), id, unit))
                .update_while_editing(false);
            // Long ages are written short with their own unit, so they fit the box; every
            // other value is the number and its unit. (A suffix adds to the last one given.)
            dv = match unit {
                Unit::Years => dv.custom_formatter(|v, _| years_text(v)),
                _ => dv.suffix(unit.suffix()),
            };
            let d = drag_value(ui, enabled, dv);
            d.widget_info(|| value_info(enabled, *f as f64, name));
            changed |= d.changed();
            *f = f.clamp(*min, *max);
            (changed, ended(changed, &[&s, &d]))
        }
        (ParamKind::Int { min, max, .. }, ParamValue::Int(i)) => {
            let (lo, hi) = ps
                .slider_range()
                .map_or((*min, *max), |(a, b)| (a.round() as i32, b.round() as i32));
            let slider_w = (width - VALUE_WIDTH - ui.spacing().item_spacing.x).max(40.0);
            let old = *i;
            ui.spacing_mut().slider_width = slider_w;
            let s = ui.add_enabled(
                enabled,
                egui::Slider::new(i, lo..=hi)
                    .show_value(false)
                    .clamping(egui::SliderClamping::Edits),
            );
            s.widget_info(|| WidgetInfo::slider(enabled, *i as f64, name));
            let mut changed = s.changed();
            let span = (hi - lo) as f32;
            if let Some(t) = fine_drag(ui, id, &s, (old - lo) as f32 / span.max(1.0)) {
                *i = lo + (t * span).round() as i32;
                changed = *i != old;
            }
            let unit = ps.unit;
            let d = drag_value(
                ui,
                enabled,
                egui::DragValue::new(i)
                    .range(*min..=*max)
                    // A value already outside the range (a narrowed slider) is left until edited.
                    .clamp_existing_to_range(false)
                    .speed(((hi - lo) as f64 / 400.0).max(0.05))
                    .suffix(unit.suffix())
                    .custom_parser(typed_value(ui.ctx().clone(), id, unit))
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
                *i = tir_core::next_seed(*i);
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
            let changed = text_box(ui, id, enabled, t, name, width);
            (changed, changed)
        }
        (ParamKind::File { extensions, .. }, ParamValue::Text(t)) => {
            let browse_w = 72.0 + ui.spacing().item_spacing.x;
            let changed = text_box(ui, id, enabled, t, name, width - browse_w);
            let what = if extensions.is_empty() {
                "a file".to_string()
            } else {
                let list: Vec<String> = extensions.iter().map(|e| e.to_uppercase()).collect();
                format!("a {} file", list.join(" or "))
            };
            let b = ui
                .add_enabled(
                    enabled,
                    egui::Button::new("Browse…").min_size(egui::vec2(72.0, 24.0)),
                )
                .on_hover_text(format!(
                    "Choose {what}; one from outside the project is copied into it"
                ));
            b.widget_info(|| {
                WidgetInfo::labeled(WidgetType::Button, enabled, format!("Browse for {name}"))
            });
            if b.clicked() {
                ui.data_mut(|d| d.insert_temp(id.with("browse"), true));
            }
            (changed, changed)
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
        (ParamKind::Shapes, v @ ParamValue::Shapes(_)) => {
            let empty = v.shapes().is_none_or(|l| l.is_empty());
            ui.label(v.describe());
            // Clearing every shape is one undo step.
            let changed = clear(ui, enabled && !empty, "Delete every shape", v, ps);
            (changed, changed)
        }
        (ParamKind::Sculpt, v @ ParamValue::Sculpt(_)) => {
            let empty = v.sculpt().is_none_or(|l| l.is_empty());
            ui.label(v.describe());
            // Clearing every sculpt stroke is one undo step.
            let changed = clear(
                ui,
                enabled && !empty,
                "Take away every sculpt stroke",
                v,
                ps,
            );
            (changed, changed)
        }
        (_, v) => {
            // A saved value of the wrong kind: say so instead of leaving a blank row.
            ui.label(egui::RichText::new(format!("Unreadable value: {}", v.describe())).weak())
                .on_hover_text("This saved value does not fit the setting; reset it to fix it.");
            (false, false)
        }
    }
}

/// The typed value next to a slider, exactly [`VALUE_WIDTH`] wide whatever it says, so the
/// slider's share of the row (`width - VALUE_WIDTH`) is the whole of what is left and the row
/// never grows past the width it was given.
fn drag_value(ui: &mut Ui, enabled: bool, dv: egui::DragValue<'_>) -> egui::Response {
    let size = egui::vec2(VALUE_WIDTH, ui.spacing().interact_size.y);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    // A child of its own, clipped to the box: a long number is cut, it does not widen the row.
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(
        egui::Layout::centered_and_justified(egui::Direction::LeftToRight),
    ));
    child.set_clip_rect(rect.intersect(ui.clip_rect()));
    child.add_enabled(enabled, dv)
}

/// Whether the Browse button of the file setting drawn with `id` was clicked. Asking clears it.
pub(crate) fn browse_requested(ui: &Ui, id: Id) -> bool {
    ui.data_mut(|d| d.remove_temp::<bool>(id.with("browse")))
        .unwrap_or(false)
}

/// A one-line text box that edits a copy while it has focus and commits it on Enter or when it
/// is left, so a half-typed value is never cooked; Esc puts the old text back. True when `t`
/// changed.
fn text_box(ui: &mut Ui, id: Id, enabled: bool, t: &mut String, name: &str, width: f32) -> bool {
    let key = id.with("draft");
    let mut draft = ui
        .data(|d| d.get_temp::<String>(key))
        .unwrap_or_else(|| t.clone());
    let r = ui.add_enabled(
        enabled,
        egui::TextEdit::singleline(&mut draft)
            .id(id.with("text"))
            .desired_width(width.max(40.0)),
    );
    r.widget_info(|| WidgetInfo::text_edit(enabled, "", draft.as_str(), name));
    if r.has_focus() {
        ui.data_mut(|d| d.insert_temp(key, draft));
        return false;
    }
    ui.data_mut(|d| d.remove_temp::<String>(key));
    let cancelled = ui.input(|i| i.key_pressed(egui::Key::Escape));
    if r.lost_focus() && !cancelled && draft != *t {
        *t = draft;
        return true;
    }
    false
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

/// A time in years as the value box writes it: "850 yr", "25 kyr", "1.25 Myr". Four figures
/// are kept, which is what fits the box; [`parse_with_reason`] reads every form back.
pub(crate) fn years_text(v: f64) -> String {
    let (x, unit) = match v.abs() {
        a if a >= 1e6 => (v / 1e6, "Myr"),
        a if a >= 1e4 => (v / 1e3, "kyr"),
        _ => (v, "yr"),
    };
    let whole_digits = x.abs().max(1.0).log10().floor() as i32 + 1;
    let decimals = (4 - whole_digits).clamp(0, 3) as usize;
    let text = format!("{x:.decimals$}");
    let text = match text.contains('.') {
        true => text.trim_end_matches('0').trim_end_matches('.'),
        false => text.as_str(),
    };
    format!("{text} {unit}")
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
/// "2000 years", "2 kyr", "50 %", and "50%" for a 0..1 strength (0.5); rates and times convert
/// across their own units ("1000 mm/yr" for a setting in m/yr, "36 km/h" for m/s, "2 min" for
/// seconds). A comma before one or two digits is a decimal point ("1,5 km"); otherwise commas
/// separate thousands ("1,500 m"). Anything else is refused with the reason in words, and the
/// value stays as it was.
pub(crate) fn parse_with_reason(text: &str, unit: Unit) -> Result<f64, String> {
    let t = decimal_comma(&text.trim().to_lowercase().replace('_', ""));
    let split = t
        .find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+')))
        .unwrap_or(t.len());
    let (number, rest) = t.split_at(split);
    let Ok(number) = number.trim().parse::<f64>() else {
        return Err(format!("“{}” is not a number.", text.trim()));
    };
    let rest = rest.trim();
    let Some(factor) = unit_factor(unit, rest) else {
        let name = unit.suffix().trim();
        return Err(format!(
            "“{rest}” is not a unit this setting takes. {}",
            if name.is_empty() {
                "It is a plain number.".to_string()
            } else {
                format!("It is in {name}; you can type {}.", accepted_units(unit))
            }
        ));
    };
    let v = number * factor;
    if v.is_finite() {
        Ok(v)
    } else {
        Err(format!("“{}” is too large.", text.trim()))
    }
}

/// What to multiply a number written with `word` by, to have it in `unit`.
fn unit_factor(unit: Unit, word: &str) -> Option<f64> {
    if word.is_empty() {
        return Some(1.0);
    }
    // Rates read "<length>/<time>": spaces around the slash do not matter.
    let compact: String = word.split_whitespace().collect();
    let metres = |w: &str| match w {
        "m" | "metre" | "metres" | "meter" | "meters" => Some(1.0),
        "km" => Some(1000.0),
        "cm" => Some(0.01),
        "mm" => Some(0.001),
        _ => None,
    };
    let seconds = |w: &str| match w {
        "s" | "sec" | "secs" | "second" | "seconds" => Some(1.0),
        "ms" => Some(0.001),
        "min" | "mins" | "minute" | "minutes" => Some(60.0),
        "h" | "hr" | "hrs" | "hour" | "hours" => Some(3600.0),
        _ => None,
    };
    let years = |w: &str| match w {
        "y" | "yr" | "yrs" | "year" | "years" | "a" => Some(1.0),
        _ => None,
    };
    let rate = |per: &dyn Fn(&str) -> Option<f64>| {
        let (len, time) = compact.split_once('/')?;
        Some(metres(len)? / per(time)?)
    };
    match unit {
        Unit::Metres => metres(word),
        Unit::Degrees => matches!(word, "°" | "deg" | "degree" | "degrees").then_some(1.0),
        Unit::Years => match word {
            "k" | "kyr" | "ka" | "thousand years" => Some(1000.0),
            "myr" | "ma" | "million years" => Some(1e6),
            "y" | "yr" | "yrs" | "year" | "years" => Some(1.0),
            _ => None,
        },
        Unit::Percent => (word == "%").then_some(1.0),
        Unit::Ratio => (word == "%").then_some(0.01),
        Unit::MetresPerYear => rate(&years),
        Unit::MillimetresPerYear => rate(&years).map(|m| m * 1000.0),
        Unit::MetresPerSecond => rate(&seconds),
        Unit::Seconds => seconds(word),
        Unit::None | Unit::Count => None,
    }
}

/// The units a setting in `unit` takes, for the message that refuses another.
fn accepted_units(unit: Unit) -> &'static str {
    match unit {
        Unit::Metres => "m, km, cm or mm",
        Unit::Degrees => "° or deg",
        Unit::Years => "yr, kyr or Myr",
        Unit::Percent | Unit::Ratio => "%",
        Unit::MetresPerYear | Unit::MillimetresPerYear => "mm/yr, cm/yr or m/yr",
        Unit::MetresPerSecond => "m/s, cm/s, mm/s or km/h",
        Unit::Seconds => "s, ms, min or h",
        Unit::None | Unit::Count => "",
    }
}

/// The parser for a typed value: the number in `unit`, or `None` with the reason kept for
/// [`refusal`] (and forgotten again by the next value that is accepted).
fn typed_value(ctx: egui::Context, id: Id, unit: Unit) -> impl Fn(&str) -> Option<f64> {
    move |text| match parse_with_reason(text, unit) {
        Ok(v) => {
            ctx.data_mut(|d| d.remove_temp::<String>(id.with("refused")));
            Some(v)
        }
        Err(why) => {
            ctx.data_mut(|d| d.insert_temp(id.with("refused"), why));
            None
        }
    }
}

/// Why the last value typed into the control drawn with `id` was refused, until a value is
/// accepted.
pub(crate) fn refusal(ui: &Ui, id: Id) -> Option<String> {
    ui.data(|d| d.get_temp::<String>(id.with("refused")))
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
    fn long_ages_are_written_short_and_read_back() {
        for (v, text) in [
            (850.0, "850 yr"),
            (9999.0, "9999 yr"),
            (25_000.0, "25 kyr"),
            (25_500.0, "25.5 kyr"),
            (1_000_000.0, "1 Myr"),
            (1_250_000.0, "1.25 Myr"),
            (10_000_000.0, "10 Myr"),
            (0.0, "0 yr"),
        ] {
            assert_eq!(years_text(v), text);
            assert_eq!(parse_with_unit(text, Unit::Years), Some(v), "{text}");
        }
        // Any other age keeps four figures and never grows past the box.
        for v in [1_234_567.0, 123_456.0, 98_765_432.0, 12_345.0] {
            let text = years_text(v);
            assert!(text.len() <= 9, "{text}");
            let back = parse_with_unit(&text, Unit::Years).unwrap();
            assert!((back - v).abs() / v < 0.0006, "{text}");
        }
    }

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

    fn parse_with_unit(text: &str, unit: Unit) -> Option<f64> {
        parse_with_reason(text, unit).ok()
    }

    fn close(a: Option<f64>, b: f64) -> bool {
        a.is_some_and(|a| (a - b).abs() <= 1e-9 * b.abs().max(1.0))
    }

    #[test]
    fn metres_take_length_units() {
        assert!(close(parse_with_unit("250 cm", Unit::Metres), 2.5));
        assert!(close(parse_with_unit("1500 mm", Unit::Metres), 1.5));
        assert!(close(parse_with_unit("2 km", Unit::Metres), 2000.0));
    }

    #[test]
    fn a_rise_rate_takes_length_per_year() {
        let u = Unit::MetresPerYear;
        assert!(close(parse_with_unit("2 m/yr", u), 2.0));
        assert!(close(parse_with_unit("1000 mm/yr", u), 1.0));
        assert!(close(parse_with_unit("50 cm / year", u), 0.5));
        assert!(close(parse_with_unit("3 m/y", u), 3.0));
        assert!(close(parse_with_unit("0.5", u), 0.5));
    }

    #[test]
    fn rain_takes_length_per_year() {
        let u = Unit::MillimetresPerYear;
        assert!(close(parse_with_unit("1000 mm/yr", u), 1000.0));
        assert!(close(parse_with_unit("2 m/yr", u), 2000.0));
        assert!(close(parse_with_unit("30 cm/yr", u), 300.0));
    }

    #[test]
    fn a_speed_takes_length_per_time() {
        let u = Unit::MetresPerSecond;
        assert!(close(parse_with_unit("3 m/s", u), 3.0));
        assert!(close(parse_with_unit("36 km/h", u), 10.0));
        assert!(close(parse_with_unit("50 cm/s", u), 0.5));
        assert!(close(parse_with_unit("120 m/min", u), 2.0));
    }

    #[test]
    fn a_duration_takes_time_units() {
        let u = Unit::Seconds;
        assert!(close(parse_with_unit("40 s", u), 40.0));
        assert!(close(parse_with_unit("40 sec", u), 40.0));
        assert!(close(parse_with_unit("500 ms", u), 0.5));
        assert!(close(parse_with_unit("2 min", u), 120.0));
        assert!(close(parse_with_unit("1.5 h", u), 5400.0));
    }

    #[test]
    fn degrees_and_years_keep_their_units() {
        assert!(close(parse_with_unit("35°", Unit::Degrees), 35.0));
        assert!(close(parse_with_unit("1.5 kyr", Unit::Years), 1500.0));
        assert!(close(parse_with_unit("2 Myr", Unit::Years), 2e6));
    }

    #[test]
    fn a_unit_of_the_wrong_kind_is_refused_with_a_reason() {
        for (text, unit) in [
            ("3 m/s", Unit::MetresPerYear),
            ("3 km", Unit::MetresPerYear),
            ("1000 mm/yr", Unit::MetresPerSecond),
            ("40 m", Unit::Seconds),
            ("40 s", Unit::Metres),
            ("2 s", Unit::Degrees),
            ("35°", Unit::MillimetresPerYear),
            ("5 yr", Unit::Seconds),
            ("3 m/s", Unit::Count),
            ("3 m", Unit::None),
            ("2 m/foo", Unit::MetresPerYear),
        ] {
            assert_eq!(parse_with_unit(text, unit), None, "{text} for {unit:?}");
            let why = parse_with_reason(text, unit).unwrap_err();
            assert!(why.contains("is not a unit this setting takes"), "{why}");
        }
        let why = parse_with_reason("3 m/s", Unit::MetresPerYear).unwrap_err();
        assert!(why.contains("It is in m/yr"), "{why}");
        assert!(
            parse_with_reason("tall", Unit::Metres)
                .unwrap_err()
                .contains("not a number")
        );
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

    #[test]
    fn a_typed_value_beyond_the_slider_span_is_kept() {
        // The slider spans 0..100; 500 was typed (the hard range goes to 1000).
        let ps = ParamSchema::float("h", "Height", "", Unit::Metres, 0.0, 1000.0, 50.0)
            .slider(0.0, 100.0);
        let mut v = ParamValue::Float(500.0);
        let ctx = egui::Context::default();
        for _ in 0..3 {
            let (changed, _, _) = drag_frame(&ctx, &ps, &mut v, vec![], false);
            assert!(!changed);
        }
        assert_eq!(
            v,
            ParamValue::Float(500.0),
            "drawing the slider does not pull it in"
        );
    }

    /// A row never uses more than the width it is given, whatever the setting is, so no
    /// panel needs a sideways scrollbar and none is stretched by its content.
    #[test]
    fn a_row_never_uses_more_than_the_width_it_is_given() {
        use tir_core::Unit;
        let strs = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let cases: Vec<(ParamKind, ParamValue, Unit)> = vec![
            (
                ParamKind::Float {
                    min: 0.0,
                    max: 100_000.0,
                    default: 1500.0,
                    log: false,
                },
                ParamValue::Float(87_654.3),
                Unit::MetresPerYear,
            ),
            (
                ParamKind::Float {
                    min: -9_999.0,
                    max: 9_999.0,
                    default: 0.0,
                    log: true,
                },
                ParamValue::Float(-1234.5678),
                Unit::MillimetresPerYear,
            ),
            (
                ParamKind::Float {
                    min: 0.0,
                    max: 360.0,
                    default: 90.0,
                    log: false,
                },
                ParamValue::Float(359.99),
                Unit::Degrees,
            ),
            (
                ParamKind::Int {
                    min: -1_000_000,
                    max: 1_000_000,
                    default: 0,
                },
                ParamValue::Int(-999_999),
                Unit::None,
            ),
            (
                ParamKind::Seed { default: 1 },
                ParamValue::Int(2_000_000_000),
                Unit::None,
            ),
            (
                ParamKind::Bool { default: true },
                ParamValue::Bool(true),
                Unit::None,
            ),
            (
                ParamKind::Enum {
                    options: strs(&["Soft", "Hard", "Both"]),
                    default: 0,
                },
                ParamValue::Enum("Soft".into()),
                Unit::None,
            ),
            (
                ParamKind::Enum {
                    options: strs(&[
                        "One",
                        "Two",
                        "Three",
                        "Four",
                        "Five",
                        "A rather long choice",
                    ]),
                    default: 5,
                },
                ParamValue::Enum("A rather long choice".into()),
                Unit::None,
            ),
            (
                ParamKind::Text {
                    default: String::new(),
                },
                ParamValue::Text("a long note ".repeat(20)),
                Unit::None,
            ),
            (
                ParamKind::File {
                    default: String::new(),
                    extensions: strs(&["png", "tif"]),
                },
                ParamValue::Text("textures/some/long/folder/name/of/a/file.png".into()),
                Unit::None,
            ),
        ];
        let ctx = egui::Context::default();
        for (kind, mut v, unit) in cases {
            let ps = ParamSchema {
                name: "x".into(),
                label: "X".into(),
                help: String::new(),
                unit,
                kind,
                display_only: false,
                key: false,
                advanced: false,
                group: None,
                slider: None,
                when: None,
            };
            for width in [260.0f32, 300.0, 380.0, 520.0] {
                let mut used = 0.0;
                for _ in 0..3 {
                    let input = egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(900.0, 600.0),
                        )),
                        ..Default::default()
                    };
                    let mut out = ctx.run_ui(input, |ui| {
                        let r = ui.horizontal(|ui| {
                            param_control(ui, Id::new("row"), &ps, &mut v, true, width);
                        });
                        used = r.response.rect.width();
                    });
                    out.textures_delta.clear();
                }
                assert!(
                    used <= width + 0.5,
                    "{:?} at {width}: the row used {used}",
                    ps.kind
                );
            }
        }
    }
}

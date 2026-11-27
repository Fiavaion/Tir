//! The palette's keys, read at the start of every frame.

use super::*;

/// reads the keyboard or asks which tool is active: its keys, then [`follow`].
pub(crate) fn begin_frame(
    ctx: &egui::Context,
    core: &mut Core,
    paint: &mut PaintState,
    sculpt: &mut SculptState,
    state: &mut PaletteState,
) {
    shortcuts(ctx, core, paint, sculpt, state);
    follow(core, state);
}

/// The palette's keys: a tool's letter with no modifier held, or `[` and `]` with ⌥ or Shift
/// allowed (some keyboards need one to type a bracket), never with ⌘ or Ctrl. Not while a text
/// box has the keyboard (a focused button or slider leaves the keys working). The tool keys are
/// Advanced mode only, outside Replay, and only those of tools in the strip ([`Tool::offered`]:
/// H for Shapes and R, L, M, F, U for the sculpt tools only with their node selected). While a
/// Paint Mask's brush is in use (any mode), B, E, S, `[` and `]` still work; every other key
/// is left for others.
pub(crate) fn shortcuts(
    ctx: &egui::Context,
    core: &mut Core,
    paint: &mut PaintState,
    sculpt: &mut SculptState,
    state: &mut PaletteState,
) {
    let all = shown(core);
    if !(all || paint_ui::brush_node(core).is_some()) || ctx.text_edit_focused() {
        return;
    }
    let offered: Vec<Tool> = Tool::ALL
        .into_iter()
        .filter(|t| t.offered(core) && (all || t.stroke_mode().is_some()))
        .collect();
    let (tool, steps) = ctx.input_mut(|i| {
        let m = i.modifiers;
        if m.command || m.ctrl || m.mac_cmd {
            return (None, 0);
        }
        let tool = if m.alt || m.shift {
            None
        } else {
            offered
                .into_iter()
                .find(|t| i.consume_key(Modifiers::NONE, t.key()))
        };
        // A bracket arrives as its key, or on some keyboards only as the text it types.
        let mut steps = 0i32;
        let mut keyed = false;
        i.events.retain(|e| match e {
            egui::Event::Key {
                key, pressed: true, ..
            } if *key == BIGGER || *key == SMALLER => {
                steps += if *key == BIGGER { 1 } else { -1 };
                keyed = true;
                false
            }
            _ => true,
        });
        if !keyed {
            i.events.retain(|e| match e {
                egui::Event::Text(t) if t == "]" || t == "[" => {
                    steps += if t == "]" { 1 } else { -1 };
                    false
                }
                _ => true,
            });
        }
        (tool, steps)
    });
    if let Some(t) = tool {
        choose(core, paint, sculpt, state, t);
    }
    for _ in 0..steps.unsigned_abs() {
        step_radius(core, sculpt, steps > 0);
    }
}

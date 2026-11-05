//! The palette's keys, read at the start of every frame.

use super::*;

/// reads the keyboard or asks which tool is active: its keys, then [`follow`].
pub(crate) fn begin_frame(
    ctx: &egui::Context,
    core: &mut Core,
    paint: &mut PaintState,
    state: &mut PaletteState,
) {
    shortcuts(ctx, core, paint, state);
    follow(core, state);
}

/// The palette's keys: a tool's letter with no modifier held, or `[` and `]` with ⌥ or Shift
/// allowed (some keyboards need one to type a bracket), never with ⌘ or Ctrl. Not while a text
/// box has the keyboard (a focused button or slider leaves the keys working). Advanced mode
/// only, outside Replay; the keys are left for others otherwise.
pub(crate) fn shortcuts(
    ctx: &egui::Context,
    core: &mut Core,
    paint: &mut PaintState,
    state: &mut PaletteState,
) {
    if !shown(core) || ctx.text_edit_focused() {
        return;
    }
    let (tool, steps) = ctx.input_mut(|i| {
        let m = i.modifiers;
        if m.command || m.ctrl || m.mac_cmd {
            return (None, 0);
        }
        let tool = if m.alt || m.shift {
            None
        } else {
            Tool::ALL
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
        choose(core, paint, state, t);
    }
    for _ in 0..steps.unsigned_abs() {
        step_radius(core, steps > 0);
    }
}

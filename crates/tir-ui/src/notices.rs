//! Messages that must not be missed, kept apart from the status line.
//!
//! `Core::status` is the transient line: it says what just happened and clears itself after
//! [`STATUS_SECONDS`]. A [`Notice`] stays on its own strip above the status bar until it is
//! dismissed or its cause is gone (a cook error clears when a cook succeeds, a failed push
//! when a push succeeds). Each notice has a key, so the same problem is said once, not stacked.

use egui::{Color32, RichText, Ui};

/// How long the status line keeps a message nobody replaced.
pub(crate) const STATUS_SECONDS: f64 = 12.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Level {
    Warning,
    Error,
}

impl Level {
    /// The word read before the message, so the level is never told by colour alone.
    fn word(self) -> &'static str {
        match self {
            Level::Warning => "Warning",
            Level::Error => "Problem",
        }
    }

    fn colour(self, dark: bool) -> Color32 {
        match (self, dark) {
            (Level::Warning, true) => Color32::from_rgb(230, 170, 60),
            (Level::Warning, false) => Color32::from_rgb(160, 100, 0),
            (Level::Error, true) => Color32::from_rgb(240, 110, 90),
            (Level::Error, false) => Color32::from_rgb(180, 40, 30),
        }
    }
}

/// Something a notice offers to do, handled by the app after the strip is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    /// Send the landscape to Unreal again.
    RetryPush,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Notice {
    pub key: &'static str,
    pub level: Level,
    pub text: String,
    pub action: Option<(&'static str, Action)>,
}

/// The notices on show, oldest first.
#[derive(Default, Debug)]
pub struct Notices {
    list: Vec<Notice>,
}

impl Notices {
    /// Show `text` under `key`, replacing what that key said before.
    pub(crate) fn set(&mut self, key: &'static str, level: Level, text: impl Into<String>) {
        self.put(Notice {
            key,
            level,
            text: text.into(),
            action: None,
        });
    }

    /// [`Self::set`] with a button that does `action`.
    pub(crate) fn set_with(
        &mut self,
        key: &'static str,
        level: Level,
        text: impl Into<String>,
        label: &'static str,
        action: Action,
    ) {
        self.put(Notice {
            key,
            level,
            text: text.into(),
            action: Some((label, action)),
        });
    }

    fn put(&mut self, n: Notice) {
        match self.list.iter_mut().find(|o| o.key == n.key) {
            Some(o) => *o = n,
            None => self.list.push(n),
        }
    }

    pub(crate) fn clear(&mut self, key: &str) {
        self.list.retain(|n| n.key != key);
    }

    #[cfg(test)]
    pub(crate) fn get(&self, key: &str) -> Option<&Notice> {
        self.list.iter().find(|n| n.key == key)
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = &Notice> {
        self.list.iter()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.list.is_empty()
    }
}

/// The strip of notices above the status bar; returns the action a button asked for.
pub(crate) fn strip(notices: &mut Notices, ui: &mut Ui) -> Option<Action> {
    if notices.is_empty() {
        return None;
    }
    let mut asked = None;
    let mut dismiss = None;
    egui::Panel::bottom("notices").show(ui, |ui| {
        let dark = ui.visuals().dark_mode;
        for n in notices.iter() {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!("{}:", n.level.word()))
                        .strong()
                        .color(n.level.colour(dark)),
                );
                ui.label(&n.text);
                if let Some((label, a)) = n.action
                    && ui.small_button(label).clicked()
                {
                    asked = Some(a);
                }
                if ui
                    .small_button("Dismiss")
                    .on_hover_text("Hide this message")
                    .clicked()
                {
                    dismiss = Some(n.key);
                }
            });
        }
    });
    if let Some(k) = dismiss {
        notices.clear(k);
    }
    asked
}

/// The status line's clock: clears `status` once it has said the same thing for
/// [`STATUS_SECONDS`]. Returns how long until it next needs a look, if a message is on show.
#[derive(Default)]
pub(crate) struct StatusClock {
    shown: String,
    since: f64,
}

impl StatusClock {
    pub(crate) fn tick(&mut self, status: &mut String, now: f64) -> Option<f64> {
        if *status != self.shown {
            self.shown = status.clone();
            self.since = now;
        }
        if status.is_empty() {
            return None;
        }
        let left = self.since + STATUS_SECONDS - now;
        if left <= 0.0 {
            status.clear();
            self.shown.clear();
            None
        } else {
            Some(left)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_notice_per_key_and_dismiss_removes_it() {
        let mut n = Notices::default();
        n.set("cook", Level::Error, "a");
        n.set("save", Level::Warning, "b");
        n.set("cook", Level::Error, "c");
        let texts: Vec<_> = n.iter().map(|x| x.text.as_str()).collect();
        assert_eq!(texts, ["c", "b"]);
        n.clear("cook");
        assert!(n.get("cook").is_none() && n.get("save").is_some());
    }

    #[test]
    fn the_status_line_clears_itself_and_a_new_message_starts_the_clock_again() {
        let mut c = StatusClock::default();
        let mut s = String::from("Saved");
        assert!(c.tick(&mut s, 0.0).is_some());
        assert!(c.tick(&mut s, STATUS_SECONDS - 1.0).is_some());
        s = "Opened".into();
        c.tick(&mut s, STATUS_SECONDS - 0.5);
        assert!(
            c.tick(&mut s, STATUS_SECONDS + 1.0).is_some(),
            "new message"
        );
        assert_eq!(c.tick(&mut s, 2.0 * STATUS_SECONDS), None);
        assert!(s.is_empty());
    }

    #[test]
    fn the_strip_reads_the_level_and_offers_its_buttons() {
        let mut n = Notices::default();
        n.set_with(
            "unreal",
            Level::Error,
            "Sending to Unreal failed",
            "Try again",
            Action::RetryPush,
        );
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            strip(&mut n, ui);
        });
        out.textures_delta.clear();
        let names: Vec<String> = out
            .platform_output
            .accesskit_update
            .map(|u| {
                u.nodes
                    .iter()
                    .filter_map(|(_, x)| Some(x.label().or(x.value())?.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        for want in [
            "Problem:",
            "Sending to Unreal failed",
            "Try again",
            "Dismiss",
        ] {
            assert!(names.iter().any(|x| x == want), "{want}: {names:?}");
        }
    }
}

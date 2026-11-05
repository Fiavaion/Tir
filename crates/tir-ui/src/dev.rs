//! Environment variables for scripted and unattended runs, read in one place. They are listed
//! in docs/build/ENV.md; none of them is needed to use the app.

use std::sync::OnceLock;

/// What the environment asks the app to do differently at start-up.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Overrides {
    /// `TIR_MODE=learning|standard|advanced`: start in that mode, whatever was saved.
    pub mode: Option<String>,
    /// `TIR_RECIPE=<slug>`: open that Recipe instead of the last project.
    pub recipe: Option<String>,
    /// `TIR_START=graph|replay|lessons`: open that view at launch (smoke tests).
    pub start: Option<Start>,
    /// `TIR_ASSISTANT` set (to anything): open the Assistant panel at launch.
    pub assistant: bool,
}

/// The view `TIR_START` opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Start {
    Graph,
    Replay,
    Lessons,
}

impl Overrides {
    /// The overrides from `var` (the process environment in the app).
    pub(crate) fn from(var: impl Fn(&str) -> Option<String>) -> Overrides {
        Overrides {
            mode: var("TIR_MODE"),
            recipe: var("TIR_RECIPE"),
            start: match var("TIR_START").as_deref() {
                Some("graph") => Some(Start::Graph),
                Some("replay") => Some(Start::Replay),
                Some("lessons") => Some(Start::Lessons),
                _ => None,
            },
            assistant: var("TIR_ASSISTANT").is_some(),
        }
    }
}

/// The process's overrides, read once.
pub(crate) fn overrides() -> &'static Overrides {
    static O: OnceLock<Overrides> = OnceLock::new();
    O.get_or_init(|| Overrides::from(|k| std::env::var(k).ok()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_variable_is_read_and_unknown_views_are_ignored() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                pairs
                    .iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| v.to_string())
            }
        };
        assert_eq!(Overrides::from(env(&[])), Overrides::default());
        let o = Overrides::from(env(&[
            ("TIR_MODE", "advanced"),
            ("TIR_RECIPE", "rolling-hills"),
            ("TIR_START", "replay"),
            ("TIR_ASSISTANT", ""),
        ]));
        assert_eq!(o.mode.as_deref(), Some("advanced"));
        assert_eq!(o.recipe.as_deref(), Some("rolling-hills"));
        assert_eq!(o.start, Some(Start::Replay));
        assert!(o.assistant);
        assert_eq!(
            Overrides::from(env(&[("TIR_START", "everything")])).start,
            None
        );
    }

    /// Every variable read here is listed for the reader.
    #[test]
    fn the_variables_are_documented() {
        let doc = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/build/ENV.md"),
        )
        .unwrap();
        for v in [
            "TIR_MODE",
            "TIR_RECIPE",
            "TIR_START",
            "TIR_ASSISTANT",
            "TIR_HOME",
        ] {
            assert!(doc.contains(v), "{v} is not in docs/build/ENV.md");
        }
    }
}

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

impl Overrides {
    /// An unattended run that asked for a view or a Recipe: the start-up picker stays shut.
    pub(crate) fn scripted(&self) -> bool {
        self.start.is_some() || self.recipe.is_some()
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
        assert!(o.scripted());
        assert!(!Overrides::from(env(&[("TIR_MODE", "advanced")])).scripted());
        assert!(Overrides::from(env(&[("TIR_RECIPE", "x")])).scripted());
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
            "TIR_UI_SHOTS",
        ] {
            assert!(doc.contains(v), "{v} is not in docs/build/ENV.md");
        }
    }

    /// Only this file reads the app's TIR_ variables (the soak's own length and the interface
    /// pictures' folder aside: both belong to a test, not to the app).
    #[test]
    fn no_other_file_reads_the_variables() {
        let mut stack = vec![std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
        let mut found = vec![];
        while let Some(d) = stack.pop() {
            for e in std::fs::read_dir(&d).unwrap() {
                let p = e.unwrap().path();
                if p.is_dir() {
                    stack.push(p);
                    continue;
                }
                let name = p.file_name().unwrap().to_string_lossy().into_owned();
                if ["dev.rs", "soak.rs", "ui_shots.rs", "tuts_screens.rs"].contains(&name.as_str())
                    || p.extension().is_none_or(|x| x != "rs")
                {
                    continue;
                }
                let src = std::fs::read_to_string(&p).unwrap();
                for (n, line) in src.lines().enumerate() {
                    if line.contains("env::var") && line.contains("\"TIR_") {
                        found.push(format!("{name}:{}", n + 1));
                    }
                }
            }
        }
        assert!(found.is_empty(), "read through dev::overrides(): {found:?}");
    }
}

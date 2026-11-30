//! The Tír assistant: turns plain-language requests into graph edits.
//!
//! The model never touches the graph directly. It answers with a short reply plus a list of
//! edits in JSON; `plan` turns those into ordinary `Action`s that go through the same undo
//! stack as a mouse click. Three providers, chosen in the settings and never swapped for one
//! another automatically: Spark (the college's own inference server, the default when it is
//! configured), a local model through Ollama (nothing leaves the machine), and the Claude API
//! (testing and benchmarking only; needs a key; see PLAN.md amendment A6).

pub mod bench;
pub mod look;
#[cfg(feature = "film")]
pub mod offline;
mod plan;
mod prompt;
mod providers;
pub mod repair;
mod reply;
mod request;
pub mod retrieve;
pub mod secrets;
mod settings;
pub mod spark;

pub use plan::*;
pub use prompt::*;
pub use providers::*;
pub use reply::*;
pub use request::*;
pub use settings::*;

#[cfg(test)]
mod tests;

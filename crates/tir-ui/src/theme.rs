//! Named status colours (colour-blind safe Okabe-Ito picks), so a message looks the same on every
//! panel instead of repeating RGB literals.

use egui::Color32;

/// Something worked or is satisfied.
pub(crate) const SUCCESS: Color32 = Color32::from_rgb(0, 158, 115);
/// Something went the other way than hoped, or needs care.
pub(crate) const WARNING: Color32 = Color32::from_rgb(213, 94, 0);
/// A softer notice (a refusal, a note about a limit).
pub(crate) const NOTICE: Color32 = Color32::from_rgb(220, 160, 60);
/// An error the student must fix.
pub(crate) const ERROR: Color32 = Color32::from_rgb(220, 90, 70);

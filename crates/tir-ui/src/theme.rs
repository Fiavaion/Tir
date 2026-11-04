//! Named colours for messages and badges, so the same meaning is the same colour everywhere.
//! Colour is never the only sign: every use also says it in words or with a symbol.

use egui::Color32;

/// A warning the student can act on (lint notes, a size that is not Unreal-valid).
pub(crate) const WARNING: Color32 = Color32::from_rgb(200, 150, 60);
/// Something failed (a build, a memory check).
pub(crate) const ERROR: Color32 = Color32::from_rgb(220, 90, 70);
/// A finished job that went well.
pub(crate) const SUCCESS: Color32 = Color32::from_rgb(0, 158, 115);
/// The "≈ preview" badge on a node whose preview differs from its build (Okabe–Ito orange).
pub(crate) const APPROXIMATE: Color32 = Color32::from_rgb(230, 159, 0);

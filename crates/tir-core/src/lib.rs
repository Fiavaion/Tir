//! Tír core: graph model, node schemas, cook engine, undo/redo and the construction log.
//!
//! Design rules (PRD §5): nodes are resolution-independent functions of world space;
//! parameters are in world units; cooks are pull-based and cancellable; the same graph,
//! inputs and backend give byte-identical output.

pub mod action;
pub mod cook;
pub mod field;
pub mod folders;
pub mod graph;
pub mod groups;
pub mod hash;
pub mod height_mask;
pub mod lint;
pub mod material;
pub mod migrate;
pub mod node;
pub mod paths;
pub mod promoted;
pub mod schema;
pub mod sculpt;
pub mod shapes;
pub mod strokes;
pub mod validate;

pub use action::{Action, FollowUpOf, History, LogEntry, plan_edits_frozen, plan_edits_locked};
pub use cook::{CookTarget, Engine, EngineStats, FrozenResult, HoldEvent, HoldStep};
pub use field::{ColourField, Cover, DataKind, DirectionField, Extent, Field, Value, axis};
pub use graph::{Graph, Group, GroupId, Node, NodeId, PinRef, Wire};
pub use material::{Blend, LayerMask, MaterialLayer, Materials, RoughnessChannel};
pub use node::{CancelToken, CookCtx, CookError, NodeImpl, Registry};
pub use paths::{CurveSample, PATHS_PARAM, Path, PathList, PathPoint, Wander};
pub use promoted::{Promoted, Section};
pub use schema::{
    EFFECT_MASK_HELP, EFFECT_MASK_PIN, NodeSchema, OnChange, ParamKind, ParamSchema, ParamValue,
    Params, PinSchema, SliderRename, Unit, next_seed,
};
pub use sculpt::{SCULPT_PARAM, SculptList, SculptStroke, SculptTool};
pub use shapes::{SHAPES_PARAM, Shape, ShapeKind, ShapeList, ShapeMode};
pub use strokes::{BrushSettings, Falloff, Stroke, StrokeList, StrokeMode};
pub use validate::{Invalid, wire_problem};

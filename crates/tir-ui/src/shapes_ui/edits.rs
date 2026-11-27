//! Pure edits of a shape list (add, change, remove), the ground a shape stands on, and
//! committing an edit as an undo step.

use super::*;

/// How wide and long a new shape is on a map of `extent`: 2000 m, or a quarter of the map's
/// shorter side when that is smaller.
pub(crate) fn new_shape_size(extent: tir_core::Extent) -> f32 {
    let map = extent.size_m[0].min(extent.size_m[1]);
    tir_core::shapes::DEFAULT_SIZE_M
        .min(map * NEW_SHARE_OF_MAP)
        .clamp(MIN_SIZE_M, MAX_SIZE_M)
}

/// `list` with a new shape of `kind` centred on `pos`, `size` metres across and along,
/// standing on `foot_m`, with a seed of its own. Returns where it went (the end).
pub(crate) fn with_shape_added(
    list: &ShapeList,
    kind: ShapeKind,
    pos: [f32; 2],
    foot_m: f32,
    size: f32,
) -> (ShapeList, usize) {
    let mut s = Shape::default_at(
        kind,
        pos,
        foot_m.clamp(MIN_FOOT_M, MAX_FOOT_M),
        list.fresh_seed(),
    );
    s.width_m = size;
    s.length_m = size;
    let mut v = (*list.0).clone();
    v.push(s);
    let i = v.len() - 1;
    (ShapeList::new(v), i)
}

/// `list` with shape `i` replaced by `s` (every number kept in range; a shape with a number
/// that is not finite changes nothing).
pub(crate) fn with_shape_set(list: &ShapeList, i: usize, s: Shape) -> ShapeList {
    let mut v = (*list.0).clone();
    if let Some(slot) = v.get_mut(i)
        && let Some(s) = s.sanitised()
    {
        *slot = s;
    }
    ShapeList::new(v)
}

/// `list` without shape `i`.
pub(crate) fn with_shape_removed(list: &ShapeList, i: usize) -> ShapeList {
    let mut v = (*list.0).clone();
    if i < v.len() {
        v.remove(i);
    }
    ShapeList::new(v)
}

/// The cooked ground height at world point `w`, metres.
pub(crate) fn ground_at(field: &Field, w: [f32; 2]) -> f32 {
    field.sample_world(w[0], w[1])
}

/// A shape's footprint grown by this much to sample the ground just outside it, clear of the
/// soft edge's noise.
const AROUND: f32 = 1.2;

/// Where a Raise, Lower or Flatten shape's foot goes when it is moved from `start` to `moved`
/// over `field` (the terrain as it was when the move began, `start` laid on it).
///
/// The ground under a shape is not seen once the shape stands on it, so it is read round the
/// footprint instead: each point just outside `moved` is compared with the same point round
/// `start`, leaving out those that fall on `start` itself, and the foot follows the mean
/// change. On an even slope that is exactly the slope's change between the two centres, and a
/// shape put back where it was keeps its foot.
pub(crate) fn foot_after_move(field: &Field, start: &Shape, moved: &Shape) -> f32 {
    let grow = |s: &Shape| Shape {
        width_m: s.width_m * AROUND,
        length_m: s.length_m * AROUND,
        ..*s
    };
    let (from, to) = (grow(start), grow(moved));
    let mut sum = 0.0f64;
    let mut n = 0u32;
    for (a, b) in from.outline(48).into_iter().zip(to.outline(48)) {
        // A point on `start` reads the shape, not the ground.
        if from.edge_distance_m(from.local(b)) < 0.0 {
            continue;
        }
        sum += f64::from(ground_at(field, b) - ground_at(field, a));
        n += 1;
    }
    let delta = if n == 0 {
        0.0
    } else {
        (sum / f64::from(n)) as f32
    };
    (start.foot_m + delta).clamp(MIN_FOOT_M, MAX_FOOT_M)
}

/// Replace node `id`'s shapes as one undo step called `label`. Nothing happens (no step,
/// nothing unsaved) when they are unchanged; a locked node refuses with the locked message.
/// True when the edit was made.
pub(crate) fn commit(core: &mut Core, id: NodeId, label: &str, new: ShapeList) -> bool {
    let old = shapes_of(&core.project.graph, id);
    if old == new {
        return false;
    }
    let before = core.revision;
    core.apply(Action::Group {
        label: label.into(),
        actions: vec![Action::SetParam {
            node: id,
            name: SHAPES_PARAM.into(),
            old: Some(ParamValue::Shapes(old)),
            new: ParamValue::Shapes(new),
        }],
    });
    core.revision != before
}

/// Replace node `id`'s shapes from a slider or a number. With `continues_drag` (the same
/// control is still being dragged) it merges into the step the drag began, so one drag is one
/// step, and a drag back to where it began leaves none.
pub(crate) fn edit(core: &mut Core, id: NodeId, new: ShapeList, continues_drag: bool) -> bool {
    let old = shapes_of(&core.project.graph, id);
    if old == new {
        return false;
    }
    if !continues_drag {
        core.project.history.seal();
    }
    let before = core.revision;
    core.apply(Action::SetParam {
        node: id,
        name: SHAPES_PARAM.into(),
        old: Some(ParamValue::Shapes(old)),
        new: ParamValue::Shapes(new),
    });
    core.revision != before
}

/// The compass bearing of world direction (`dx`, `dy`), degrees in 0..360: 0 = north,
/// clockwise.
pub(crate) fn bearing(dx: f32, dy: f32) -> f32 {
    let t = dx.atan2(dy).to_degrees().rem_euclid(360.0);
    if t >= 360.0 { 0.0 } else { t }
}

/// `s` with its length (`Grip::Length`) or width (`Grip::Width`) stretched so its handle,
/// first under world point `from`, is under `to`; the centre stays put.
pub(crate) fn resized(s: &Shape, grip: Grip, from: [f32; 2], to: [f32; 2]) -> Shape {
    let (a, b) = (s.local(from), s.local(to));
    let mut out = *s;
    match grip {
        Grip::Length => {
            out.length_m =
                (s.length_m + 2.0 * (b[0].abs() - a[0].abs())).clamp(MIN_SIZE_M, MAX_SIZE_M)
        }
        Grip::Width => {
            out.width_m =
                (s.width_m + 2.0 * (b[1].abs() - a[1].abs())).clamp(MIN_SIZE_M, MAX_SIZE_M)
        }
        _ => {}
    }
    out
}

/// `s` turned by how far world point `to` has swung round its centre from `from`.
pub(crate) fn turned(s: &Shape, from: [f32; 2], to: [f32; 2]) -> Shape {
    if from == to {
        return *s;
    }
    let c = s.pos;
    let b0 = bearing(from[0] - c[0], from[1] - c[1]);
    let b1 = bearing(to[0] - c[0], to[1] - c[1]);
    let mut out = *s;
    // To the tenth of a degree, so a saved turn reads cleanly.
    out.turn_deg = ((s.turn_deg + b1 - b0).rem_euclid(360.0) * 10.0).round() / 10.0;
    if out.turn_deg >= 360.0 {
        out.turn_deg = 0.0;
    }
    out
}

/// `s` with its height `dh` metres more, in range, to the metre.
pub(crate) fn raised(s: &Shape, dh: f32) -> Shape {
    if dh == 0.0 {
        return *s;
    }
    Shape {
        height_m: (s.height_m + dh).round().clamp(MIN_HEIGHT_M, MAX_HEIGHT_M),
        ..*s
    }
}

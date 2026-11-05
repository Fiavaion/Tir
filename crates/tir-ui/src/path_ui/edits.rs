//! Pure edits of a path list (add, move, remove, rename) and committing one as an undo step.

use super::*;

/// `list` with a point at world `pos` in path `path` (a new path when there is none): at
/// index `insert` when given, else at the end. A new point takes the width and height of
/// `like` (a point of the same path) or of its neighbour, else the defaults. Returns where the
/// point went.
pub(crate) fn with_point_added(
    list: &PathList,
    path: usize,
    like: Option<At>,
    insert: Option<usize>,
    pos: [f32; 2],
) -> (PathList, At) {
    let mut v = (*list.0).clone();
    if v.is_empty() {
        v.push(Path::named(&list.fresh_name()));
    }
    let path = path.min(v.len() - 1);
    let pts = &mut v[path].points;
    let at = insert.unwrap_or(pts.len()).min(pts.len());
    let model = like
        .filter(|l| l.0 == path)
        .and_then(|l| pts.get(l.1))
        .or_else(|| pts.get(at.saturating_sub(1)))
        .or_else(|| pts.get(at))
        .copied();
    let (w, h) = model.map_or((DEFAULT_WIDTH_M, DEFAULT_HEIGHT_M), |p| {
        (p.width_m, p.height_m)
    });
    pts.insert(at, PathPoint::new(pos, w, h));
    (PathList::new(v), (path, at))
}

/// `list` with point `at` moved to `pos`.
pub(crate) fn with_point_moved(list: &PathList, at: At, pos: [f32; 2]) -> PathList {
    let mut v = (*list.0).clone();
    if let Some(p) = v.get_mut(at.0).and_then(|p| p.points.get_mut(at.1)) {
        p.pos = pos;
    }
    PathList::new(v)
}

/// `list` without point `at`.
pub(crate) fn with_point_removed(list: &PathList, at: At) -> PathList {
    let mut v = (*list.0).clone();
    if let Some(p) = v.get_mut(at.0)
        && at.1 < p.points.len()
    {
        p.points.remove(at.1);
    }
    PathList::new(v)
}

/// `list` with point `at` given width `w` and height `h` (metres, kept in range).
pub(crate) fn with_point_set(list: &PathList, at: At, w: f32, h: f32) -> PathList {
    let mut v = (*list.0).clone();
    if let Some(p) = v.get_mut(at.0).and_then(|p| p.points.get_mut(at.1)) {
        p.width_m = w.clamp(MIN_WIDTH_M, MAX_WIDTH_M);
        p.height_m = h.clamp(0.0, MAX_HEIGHT_M);
    }
    PathList::new(v)
}

/// `list` with a new empty path at the end; returns its index.
pub(crate) fn with_path_added(list: &PathList) -> (PathList, usize) {
    let mut v = (*list.0).clone();
    v.push(Path::named(&list.fresh_name()));
    let i = v.len() - 1;
    (PathList::new(v), i)
}

/// `list` with path `i` called `name` (trimmed; a blank name changes nothing).
pub(crate) fn with_path_renamed(list: &PathList, i: usize, name: &str) -> PathList {
    let mut v = (*list.0).clone();
    let name = name.trim();
    if let Some(p) = v.get_mut(i)
        && !name.is_empty()
    {
        p.name = name.chars().take(tir_core::paths::MAX_NAME_CHARS).collect();
    }
    PathList::new(v)
}

/// `list` without path `i`.
pub(crate) fn with_path_removed(list: &PathList, i: usize) -> PathList {
    let mut v = (*list.0).clone();
    if i < v.len() {
        v.remove(i);
    }
    PathList::new(v)
}

/// Replace node `id`'s paths as one undo step called `label`. Nothing happens (no step,
/// nothing unsaved) when they are unchanged; a locked node refuses with the locked message.
/// True when the edit was made.
pub(crate) fn commit(core: &mut Core, id: NodeId, label: &str, new: PathList) -> bool {
    let old = paths_of(&core.project.graph, id);
    if old == new {
        return false;
    }
    let before = core.revision;
    core.apply(Action::Group {
        label: label.into(),
        actions: vec![Action::SetParam {
            node: id,
            name: PATHS_PARAM.into(),
            old: Some(ParamValue::Paths(old)),
            new: ParamValue::Paths(new),
        }],
    });
    core.revision != before
}

/// Replace node `id`'s paths from a toolbar number. With `continues_drag` (the pointer is still
/// down on the same number) it merges into the step the drag began, so one drag is one step,
/// and a drag back to where it began leaves none.
pub(crate) fn edit(core: &mut Core, id: NodeId, new: PathList, continues_drag: bool) -> bool {
    let old = paths_of(&core.project.graph, id);
    if old == new {
        return false;
    }
    if !continues_drag {
        core.project.history.seal();
    }
    let before = core.revision;
    core.apply(Action::SetParam {
        node: id,
        name: PATHS_PARAM.into(),
        old: Some(ParamValue::Paths(old)),
        new: ParamValue::Paths(new),
    });
    core.revision != before
}

//! Canvas state that is not part of the project.

use super::*;
use crate::jobs::{Job, Poll};

/// The Outliner's rows as (depth, row).
pub(crate) type OutlinerRows = Vec<(usize, crate::masks_ui::Row)>;

/// How old the My Presets list may get while a menu showing it stays open.
const PRESETS_MAX_AGE: std::time::Duration = std::time::Duration::from_secs(3);

/// The My Presets folders, listed by a worker so a menu never waits on the disk.
#[derive(Default)]
pub(crate) struct PresetScan {
    list: Vec<PathBuf>,
    pending: Option<Job<Vec<PathBuf>>>,
    asked: Option<std::time::Instant>,
}

impl PresetScan {
    /// The list as last scanned; asks a worker for a fresh one when it is older than a few
    /// seconds, and takes a finished scan.
    pub(crate) fn refresh(&mut self, ctx: &egui::Context) -> &[PathBuf] {
        if let Some(job) = &self.pending {
            match job.poll() {
                Poll::Done(list) => {
                    self.list = list;
                    self.pending = None;
                }
                Poll::Pending => ctx.request_repaint_after(std::time::Duration::from_millis(50)),
                // A scan that died leaves the list as it was; the next ask tries again.
                Poll::Stopped(_) => self.pending = None,
            }
        }
        if self.pending.is_none()
            && self
                .asked
                .is_none_or(|t| crate::clock::since(t) > PRESETS_MAX_AGE)
        {
            let ctx = ctx.clone();
            self.pending = Some(Job::spawn("tir-preset-scan", move |_| {
                let list = crate::presets::scan_presets(&crate::presets::presets_root());
                ctx.request_repaint();
                list
            }));
            self.asked = Some(crate::clock::now());
        }
        &self.list
    }
}

/// Canvas state that is not part of the project: which level is shown, what is selected or
/// being renamed, and last frame's layout.
#[derive(Default)]
pub struct CanvasView {
    /// The group being looked inside; `None` shows the whole graph.
    pub view: Option<GroupId>,
    pub selected_group: Option<GroupId>,
    /// Nodes selected on the canvas (shift-click or shift-drag), for ⌘G.
    pub selection: Vec<NodeId>,
    pub renaming: Option<(GroupId, String)>,
    pub confirm_delete: Option<GroupId>,
    /// Built with the snarl: each collapsed group's pins and the snarl id of every item.
    pub pins: HashMap<GroupId, DerivedPins>,
    pub sids: HashMap<Item, egui_snarl::NodeId>,
    /// Last frame's rect of every item, in graph coordinates.
    pub rects: HashMap<Item, Rect>,
    pub frames: BTreeMap<GroupId, Rect>,
    /// Nodes moved during the current drag (moves and membership are applied on release).
    pub dragging: BTreeSet<NodeId>,
    /// Collapsed boxes moved during the current drag.
    pub dragged_boxes: BTreeSet<GroupId>,
    /// The frames as they were when the current drag began, to judge membership against.
    pub drag_frames: Option<BTreeMap<GroupId, Rect>>,
    /// An expanded group being moved by its title bar, and how far so far.
    pub header_drag: Option<(GroupId, Vec2)>,
    /// What the snarl was built for: structure revision and level.
    pub built: Option<(u64, Option<GroupId>)>,
    /// Graph-space rect to bring into view on the next frame.
    pub look_at: Option<Rect>,
    /// Where the canvas was drawn last frame and how graph coordinates map onto the screen
    /// there (`screen = offset + graph * scale`), as (rect, offset, scale).
    pub shown_at: Option<(Rect, Vec2, f32)>,
    /// The project this view belongs to (`Core::load_count`).
    pub loaded: u64,
    /// The selected node as last seen, to notice a node being selected elsewhere.
    pub seen_selected: Option<NodeId>,
    /// My Presets for the Scenes… menu, scanned on a worker.
    pub(super) presets: PresetScan,
    /// The Outliner's rows and the (project, edit) they were built for.
    pub outliner_cache: Option<((u64, u64), OutlinerRows)>,
    /// "Cut out another group…" choices and the (project, edit, group) they were made for.
    pub cut_out_cache: Option<((u64, u64, GroupId), crate::masks_ui::CutOutChoices)>,
}

/// The room a node is given before it has been drawn once: as wide as the widest node and as
/// tall as most, so a graph framed from its saved positions is not cut off at the right.
pub(crate) const NODE_GUESS: Vec2 = Vec2::new(260.0, 200.0);

impl CanvasView {
    /// Show only what is inside `view` (or the whole graph) and frame it.
    pub fn enter(&mut self, g: &Graph, view: Option<GroupId>) {
        self.view = view;
        self.selected_group = None;
        self.renaming = None;
        self.dragging.clear();
        self.dragged_boxes.clear();
        self.drag_frames = None;
        self.header_drag = None;
        let nodes: Vec<NodeId> = match view {
            Some(v) => g.group_nodes(v).into_iter().collect(),
            None => g.nodes.keys().copied().collect(),
        };
        let r = nodes
            .iter()
            .filter_map(|n| g.nodes.get(n))
            .map(|n| Rect::from_min_size(Pos2::new(n.pos[0], n.pos[1]), NODE_GUESS))
            .fold(Rect::NOTHING, |a, b| a.union(b));
        self.look_at = r.is_positive().then_some(r);
    }

    /// Start fresh for the project loaded as `load_count`.
    pub fn reset(&mut self, load_count: u64) {
        *self = CanvasView {
            loaded: load_count,
            presets: std::mem::take(&mut self.presets),
            ..CanvasView::default()
        };
    }

    /// Forget a level, selection or rename that no longer exists (after undo, or a new project).
    pub fn validate(&mut self, g: &Graph) {
        if self.view.is_some_and(|v| !g.groups.contains_key(&v)) {
            self.view = None;
        }
        if self
            .selected_group
            .is_some_and(|v| !g.groups.contains_key(&v))
        {
            self.selected_group = None;
        }
        if self
            .renaming
            .as_ref()
            .is_some_and(|(v, _)| !g.groups.contains_key(v))
        {
            self.renaming = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_presets_list_is_scanned_on_a_worker_and_taken_when_it_is_done() {
        let ctx = egui::Context::default();
        let mut scan = PresetScan::default();
        // The first ask returns at once with what is known (nothing) and starts the worker.
        assert!(scan.refresh(&ctx).is_empty());
        assert!(scan.pending.is_some() || scan.asked.is_some());
        let started = std::time::Instant::now();
        while scan.pending.is_some() && started.elapsed().as_secs() < 10 {
            std::thread::sleep(std::time::Duration::from_millis(20));
            scan.refresh(&ctx);
        }
        assert!(scan.pending.is_none(), "the scan finished");
        // Asked again at once: still the same list, no second worker yet.
        scan.refresh(&ctx);
        assert!(scan.pending.is_none(), "not stale yet, so no new scan");
    }
}

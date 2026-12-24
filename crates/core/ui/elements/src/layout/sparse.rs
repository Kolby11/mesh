//! Producer-directed projection of geometry and exact retained child extents.

use super::*;
use crate::bounds_index::{Bounds, ChildBoundsIndex};
use std::collections::BTreeMap;

pub(super) struct LayoutProjection {
    raw: LayoutRect,
    cumulative: (f32, f32),
    final_layout: LayoutRect,
    padding: Edges,
    path: Vec<usize>,
    children: ChildExtents,
    pub(super) hidden: bool,
    pub(super) hidden_ancestor: bool,
    /// Hidden from paint by its own or an ancestor's `hidden` attribute,
    /// though still laid out. Such a node has no on-screen rect to animate.
    concealed: bool,
}

/// The extents of a node's children, as its ancestors see them and as its own
/// `fit` size does. The two differ only when [`fit_extents_of_child`] drops an
/// axis, so the second index exists only once a child needs it.
struct ChildExtents {
    all: ChildBoundsIndex,
    fit: Option<ChildBoundsIndex>,
}

impl ChildExtents {
    fn new(children: Vec<ExtentPair>) -> Self {
        let fit = children
            .iter()
            .any(|(all, fit)| all != fit)
            .then(|| ChildBoundsIndex::new(children.iter().map(|(_, fit)| *fit).collect()));
        Self {
            all: ChildBoundsIndex::new(children.into_iter().map(|(all, _)| all).collect()),
            fit,
        }
    }

    fn set(&mut self, index: usize, (all, fit): ExtentPair) {
        if self.fit.is_none() && all != fit {
            self.fit = Some(self.all.clone());
        }
        self.all.set(index, all);
        if let Some(index_fit) = &mut self.fit {
            index_fit.set(index, fit);
        }
    }

    /// The right and bottom unions for ancestors and for the node's `fit` size.
    fn unions(&self) -> ((f32, f32), (f32, f32)) {
        let right_bottom = |index: &ChildBoundsIndex| {
            index
                .bounds()
                .map_or((f32::NEG_INFINITY, f32::NEG_INFINITY), |bounds| {
                    (bounds.2, bounds.3)
                })
        };
        let all = right_bottom(&self.all);
        (all, self.fit.as_ref().map_or(all, right_bottom))
    }
}

type ExtentPair = (Option<Bounds>, Option<Bounds>);

#[derive(Default)]
struct Branches {
    children: BTreeMap<usize, Branches>,
}
impl Branches {
    fn insert(&mut self, path: &[usize]) {
        let mut branch = self;
        for &index in path {
            branch = branch.children.entry(index).or_default();
        }
    }
}

pub(super) fn write_full_layout(
    root: &mut WidgetNode,
    state: &mut PerSurfaceLayoutState,
    width: f32,
    height: f32,
) {
    let previous_len = state.projection.len();
    let mut changed = HashSet::new();
    let mut complete = true;
    state.reverse_nodes.clear();
    write(
        root,
        state,
        None,
        0.0,
        0.0,
        (0.0, 0.0),
        false,
        false,
        width,
        height,
        &mut changed,
        &mut complete,
        &mut Vec::new(),
    );
    if !complete || previous_len != state.node_map.len() {
        state
            .projection
            .retain(|id, _| state.node_map.contains_key(id));
    }
    state.changed_nodes = (complete && previous_len == state.node_map.len()).then_some(changed);
}

pub(super) fn write_sparse_layout(
    root: &mut WidgetNode,
    state: &mut PerSurfaceLayoutState,
    dirty: &[WidgetNode],
    width: f32,
    height: f32,
) -> Option<HashSet<NodeId>> {
    let mut branches = Branches::default();
    let changed_ids = state
        .tree
        .changes
        .iter()
        .filter(|(_, before, after)| before != after)
        .map(|(id, _, _)| state.reverse_nodes.get(id).copied())
        .collect::<Option<Vec<_>>>();
    let Some(changed_ids) = changed_ids else {
        write_full_layout(root, state, width, height);
        return state.changed_nodes.take();
    };
    // A dense change set gains nothing from building a branch index. The full
    // traversal also rebuilds child unions in linear order instead of point
    // updating most leaves of each retained index.
    if changed_ids.len().saturating_mul(2) > state.node_map.len() {
        write_full_layout(root, state, width, height);
        return state.changed_nodes.take();
    }
    for id in changed_ids
        .into_iter()
        .chain(dirty.iter().map(|node| node.id))
    {
        let Some(old) = state.projection.get(&id) else {
            write_full_layout(root, state, width, height);
            return state.changed_nodes.take();
        };
        branches.insert(&old.path);
    }
    let mut changed = HashSet::new();
    let mut complete = true;
    write(
        root,
        state,
        Some(&branches),
        0.0,
        0.0,
        (0.0, 0.0),
        false,
        false,
        width,
        height,
        &mut changed,
        &mut complete,
        &mut Vec::new(),
    );
    complete.then_some(changed)
}

#[allow(clippy::too_many_arguments)]
fn write(
    node: &mut WidgetNode,
    state: &mut PerSurfaceLayoutState,
    branches: Option<&Branches>,
    parent_x: f32,
    parent_y: f32,
    parent_cumulative: (f32, f32),
    hidden_ancestor: bool,
    concealed_ancestor: bool,
    width: f32,
    height: f32,
    changed: &mut HashSet<NodeId>,
    complete: &mut bool,
    path: &mut Vec<usize>,
) -> (f32, f32) {
    crate::frame_work::visit(crate::frame_work::Pass::LayoutWrite);
    let mut old = state.projection.remove(&node.id);
    let hidden = hidden_ancestor
        || node.computed_style.display == Display::None
        || node.is_render_target()
        || node.is_closed_container();
    let (raw, cumulative) = if hidden {
        (LayoutRect::default(), parent_cumulative)
    } else {
        projected_taffy_rect(
            node,
            &state.tree,
            &state.node_map,
            parent_x,
            parent_y,
            parent_cumulative,
            width,
            height,
        )
    };
    // A promoted popup is hidden from its parent's paint but shown in its
    // own surface.
    let concealed = concealed_ancestor
        || (node.attributes.flag(crate::Prop::Hidden)
            && !node.is_promoted_popover()
            && !node.is_promoted_window());
    let propagate = old.as_ref().is_none_or(|old| {
        old.raw.x != raw.x
            || old.raw.y != raw.y
            || old.cumulative != cumulative
            || old.hidden != hidden
            || old.padding != node.computed_style.padding
            || old.hidden_ancestor != hidden_ancestor
            || old.concealed != concealed
    });
    let mut recorded_path = old
        .as_mut()
        .map(|old| std::mem::take(&mut old.path))
        .unwrap_or_default();
    recorded_path.clear();
    recorded_path.extend_from_slice(path);
    let previous = old.as_ref().map(|old| old.final_layout);
    let was_hidden = old.as_ref().is_some_and(|old| old.hidden || old.concealed);
    if previous.is_none() {
        *complete = false;
    }
    let rebuild_children = branches.is_none()
        || old
            .as_ref()
            .is_none_or(|old| old.children.all.len() != node.children.len());
    let mut children = if rebuild_children {
        ChildExtents::new(Vec::new())
    } else {
        old.expect("retained projection").children
    };
    node.layout = raw;
    let child_count = node.children.len();
    let mut update_child = |index: usize, branch: Option<&Branches>| {
        let child = &mut node.children[index];
        let fixed = child.computed_style.position == Position::Fixed;
        let (x, y) = if fixed { (0.0, 0.0) } else { (raw.x, raw.y) };
        path.push(index);
        let extents = write(
            child, state, branch, x, y, cumulative, hidden, concealed, width, height,
            changed, complete, path,
        );
        path.pop();
        if child.is_promoted_popover() || child.is_render_target() || fixed {
            return (None, None);
        }
        let fit = super::lowering::fit_extents_of_child(child, extents);
        (
            Some((0.0, 0.0, extents.0, extents.1)),
            Some((0.0, 0.0, fit.0, fit.1)),
        )
    };
    if rebuild_children {
        let mut bounds = Vec::with_capacity(child_count);
        for index in 0..child_count {
            bounds.push(update_child(index, None));
        }
        children = ChildExtents::new(bounds);
    } else if propagate {
        let empty = Branches::default();
        for index in 0..children.all.len() {
            let branch = branches
                .and_then(|branch| branch.children.get(&index))
                .unwrap_or(&empty);
            children.set(index, update_child(index, Some(branch)));
        }
    } else if let Some(branches) = branches {
        for (&index, branch) in &branches.children {
            children.set(index, update_child(index, Some(branch)));
        }
    }
    let (all_children, fit_children) = children.unions();
    let own = (raw.x + raw.width, raw.y + raw.height);
    let extents = (own.0.max(all_children.0), own.1.max(all_children.1));
    crate::frame_work::visit(crate::frame_work::Pass::LayoutFit);
    crate::frame_work::visit(crate::frame_work::Pass::LayoutExtents);
    if !hidden {
        if matches!(node.computed_style.width, Dimension::Fit) {
            node.layout.width = (own.0.max(fit_children.0) - raw.x).max(0.0);
        }
        if matches!(node.computed_style.height, Dimension::Fit) {
            node.layout.height = (own.1.max(fit_children.1) - raw.y).max(0.0);
        }
    }
    let extents = super::lowering::clip_layout_extents(node, extents);
    if let Some(previous) = previous
        && node.layout != previous
    {
        changed.insert(node.id);
        if !hidden && !concealed && !was_hidden {
            state.layout_changes.push(LayoutChange {
                id: node.id,
                before: previous,
                after: node.layout,
            });
        }
    }
    if let Some(id) = state.node_map.get(&node.id) {
        state.reverse_nodes.insert(*id, node.id);
    }
    state.projection.insert(
        node.id,
        LayoutProjection {
            raw,
            cumulative,
            final_layout: node.layout,
            hidden,
            hidden_ancestor,
            concealed,
            padding: node.computed_style.padding,
            path: recorded_path,
            children,
        },
    );
    extents
}

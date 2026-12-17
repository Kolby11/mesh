use super::*;
use mesh_core_elements::{NodeId, Prop};

#[derive(Debug, Clone)]
struct FocusTraversalTarget {
    key: String,
    tabindex: Option<i32>,
    left: f32,
    top: f32,
    bottom: f32,
    discovery_index: usize,
    /// The nearest enclosing `tabs` group of a `tab` target.
    tab_group: Option<NodeId>,
    selected: bool,
}

pub fn find_focusable_at(node: &WidgetNode, x: f32, y: f32) -> Option<String> {
    find_focusable_at_with_transform(
        node,
        x,
        y,
        root_transform(0.0, 0.0),
        &AffineClipStack::default(),
        true,
    )
}

pub fn collect_focus_traversal(node: &WidgetNode) -> Vec<String> {
    collect_focus_traversal_from(node, None)
}

/// Tab order as seen from the focused `current` element. Each `tabs` group is
/// one stop, as in the WAI-ARIA tabs pattern: the focused tab when focus is
/// inside the group, otherwise its selected tab, otherwise its first tab.
pub fn collect_focus_traversal_from(node: &WidgetNode, current: Option<&str>) -> Vec<String> {
    let mut targets = Vec::new();
    collect_focus_traversal_with_transform(
        node,
        root_transform(0.0, 0.0),
        &AffineClipStack::default(),
        NodeEligibility::ROOT,
        None,
        &mut targets,
    );

    order_focus_targets(&mut targets);
    let scope = crate::active_modal_scope(node);
    targets.retain(|target| scope.is_none_or(|scope| crate::scope_contains(scope, &target.key)));
    collapse_tab_groups(&mut targets, current);
    targets.into_iter().map(|target| target.key).collect()
}

fn collapse_tab_groups(targets: &mut Vec<FocusTraversalTarget>, current: Option<&str>) {
    let rank = |target: &FocusTraversalTarget| {
        if current == Some(target.key.as_str()) {
            0
        } else if target.selected {
            1
        } else {
            2
        }
    };
    let mut stops: Vec<(NodeId, usize)> = Vec::new();
    for (index, target) in targets.iter().enumerate() {
        let Some(group) = target.tab_group else {
            continue;
        };
        match stops.iter_mut().find(|(id, _)| *id == group) {
            Some((_, stop)) if rank(target) < rank(&targets[*stop]) => *stop = index,
            Some(_) => {}
            None => stops.push((group, index)),
        }
    }
    if stops.is_empty() {
        return;
    }
    let mut index = 0;
    targets.retain(|target| {
        let keep = target
            .tab_group
            .is_none_or(|group| stops.contains(&(group, index)));
        index += 1;
        keep
    });
}

/// The enabled tabs of the `tabs` group that owns `key`, in tree order, with
/// the position of `key` among them. Tabs inside a nested group belong to it.
pub fn tab_group_items(tree: &WidgetNode, key: &str) -> Option<(Vec<String>, usize)> {
    fn path_to<'a>(node: &'a WidgetNode, key: &str, path: &mut Vec<&'a WidgetNode>) -> bool {
        path.push(node);
        if node.mesh_key() == Some(key)
            || node.children.iter().any(|child| path_to(child, key, path))
        {
            return true;
        }
        path.pop();
        false
    }
    let mut path = Vec::new();
    if !path_to(tree, key, &mut path) {
        return None;
    }
    let group = path
        .iter()
        .rev()
        .skip(1)
        .find(|node| crate::node_is_source(node, &["tabs"]))?;
    fn collect(node: &WidgetNode, tabs: &mut Vec<String>) {
        for child in &node.children {
            if !node_allows(child, InteractionTarget::Focus) {
                continue;
            }
            if crate::node_is_source(child, &["tab"]) {
                if let Some(key) = child.mesh_key() {
                    tabs.push(key.to_owned());
                }
            } else if !crate::node_is_source(child, &["tabs"]) {
                collect(child, tabs);
            }
        }
    }
    let mut tabs = Vec::new();
    collect(group, &mut tabs);
    let index = tabs.iter().position(|candidate| candidate == key)?;
    Some((tabs, index))
}

pub fn next_focus_target(
    node: &WidgetNode,
    current: Option<&str>,
    backward: bool,
) -> Option<String> {
    let traversal = collect_focus_traversal_from(node, current);
    if traversal.is_empty() {
        return None;
    }

    let current_index =
        current.and_then(|key| traversal.iter().position(|candidate| candidate == key));
    let next_index = match (current_index, backward) {
        (Some(index), false) => (index + 1) % traversal.len(),
        (Some(index), true) => {
            if index == 0 {
                traversal.len() - 1
            } else {
                index - 1
            }
        }
        (None, false) => 0,
        (None, true) => traversal.len() - 1,
    };

    traversal.get(next_index).cloned()
}

fn find_focusable_at_with_transform(
    node: &WidgetNode,
    x: f32,
    y: f32,
    parent_transform: AffineTransform,
    clips: &AffineClipStack,
    inherited_pointer: bool,
) -> Option<String> {
    if !node_allows(node, InteractionTarget::Focus) {
        return None;
    }
    let world = node_world_transform(parent_transform, node);
    if !clips.contains(x, y) {
        return None;
    }
    let inside_self = node_contains_with_transform(node, world, x, y);
    if !inside_self && node_clips_children(node) {
        return None;
    }

    let pointer = crate::hit_test::receives_pointer(node, inherited_pointer);
    let child_transform = child_world_transform(world, node);
    let child_clips = push_node_clip(clips, node, world);

    for child in mesh_core_elements::children_in_paint_order(node).rev() {
        if let Some(found) =
            find_focusable_at_with_transform(child, x, y, child_transform, &child_clips, pointer)
        {
            return Some(found);
        }
    }

    if inside_self && pointer && node_is_pointer_focusable(node) {
        return node.mesh_key().map(str::to_owned);
    }

    None
}

fn collect_focus_traversal_with_transform(
    node: &WidgetNode,
    parent_transform: AffineTransform,
    clips: &AffineClipStack,
    parent_policy: NodeEligibility,
    tab_group: Option<NodeId>,
    targets: &mut Vec<FocusTraversalTarget>,
) {
    let policy = parent_policy.child(node);
    if !policy.allows(InteractionTarget::Focus) {
        return;
    }

    let world = node_world_transform(parent_transform, node);
    let rect = node_rect_with_transform(node, world);
    if node_has_layout_geometry(node) && world.inverse().is_none() {
        return;
    }
    let visible_rect = if clips.is_empty() {
        Some(rect)
    } else if node_has_layout_geometry(node) && !clips.intersects_rect(world, node_local_rect(node))
    {
        None
    } else {
        clips
            .bounds()
            .and_then(|clip| intersect_bounds(rect, content_bounds_from_rect(clip)))
    };
    if visible_rect.is_none() && node_clips_children(node) {
        return;
    }

    if let Some((left, top, _right, bottom)) = visible_rect
        && node_is_tabbable(node)
        && let Some(key) = node.mesh_key()
    {
        targets.push(FocusTraversalTarget {
            key: key.to_owned(),
            tabindex: parse_tabindex(node),
            left,
            top,
            bottom,
            discovery_index: targets.len(),
            tab_group: tab_group.filter(|_| crate::node_is_source(node, &["tab"])),
            selected: node.accessibility.state.selected,
        });
    }

    let child_transform = child_world_transform(world, node);
    // Content scrolled out of a scroll container's viewport stays reachable:
    // focusing it scrolls it into view. Clips inside the content still apply.
    let child_clips = if node_scrolls_contents(node) {
        AffineClipStack::default()
    } else {
        push_node_clip(clips, node, world)
    };
    let child_group = if crate::node_is_source(node, &["tabs"]) {
        Some(node.id)
    } else {
        tab_group
    };

    for child in &node.children {
        collect_focus_traversal_with_transform(
            child,
            child_transform,
            &child_clips,
            policy,
            child_group,
            targets,
        );
    }
}

fn content_bounds_from_rect(rect: mesh_core_elements::LayoutRect) -> ContentBounds {
    (rect.x, rect.y, rect.x + rect.width, rect.y + rect.height)
}

/// Order targets for Tab traversal: positive `tabindex` first by value, then
/// everything else in reading order. Reading order bands targets into rows,
/// then orders each row left to right. A target shares the row of the row's
/// first target only when each one's vertical centre lies within the other's
/// extent, so a full-height control such as an edge handle forms its own row
/// instead of pulling every control beside it into one left-to-right band.
/// Banding is a single pass over a total order, so the result does not depend
/// on the sort algorithm the way a pairwise overlap test would.
fn order_focus_targets(targets: &mut [FocusTraversalTarget]) {
    targets.sort_by(|left, right| {
        compare_f32(left.top, right.top)
            .then_with(|| compare_f32(left.left, right.left))
            .then_with(|| left.discovery_index.cmp(&right.discovery_index))
    });
    let centre = |target: &FocusTraversalTarget| (target.top + target.bottom) * 0.5;
    let contains =
        |target: &FocusTraversalTarget, y: f32| target.top <= y && y <= target.bottom;
    let mut row_start = 0;
    while row_start < targets.len() {
        let first = &targets[row_start];
        let mut row_end = row_start + 1;
        while row_end < targets.len()
            && contains(first, centre(&targets[row_end]))
            && contains(&targets[row_end], centre(first))
        {
            row_end += 1;
        }
        targets[row_start..row_end].sort_by(|left, right| {
            compare_f32(left.left, right.left)
                .then_with(|| compare_f32(left.top, right.top))
                .then_with(|| left.discovery_index.cmp(&right.discovery_index))
        });
        row_start = row_end;
    }
    // Discovery indices are the contiguous push order 0..len.
    let mut reading_rank = vec![0; targets.len()];
    for (rank, target) in targets.iter().enumerate() {
        reading_rank[target.discovery_index] = rank;
    }
    targets.sort_by_key(|target| {
        let tabindex = target.tabindex.unwrap_or(0);
        (
            tabindex <= 0,
            tabindex.max(0),
            reading_rank[target.discovery_index],
        )
    });
}

fn compare_f32(left: f32, right: f32) -> std::cmp::Ordering {
    left.partial_cmp(&right)
        .unwrap_or(std::cmp::Ordering::Equal)
}

fn parse_tabindex(node: &WidgetNode) -> Option<i32> {
    node.attributes
        .get(Prop::Tabindex)
        .and_then(|value| value.parse::<i32>().ok())
}

pub(crate) fn node_is_pointer_focusable(node: &WidgetNode) -> bool {
    node_allows(node, InteractionTarget::Focus)
        && (node_is_native_focusable(node) || parse_tabindex(node).is_some())
}

fn node_is_tabbable(node: &WidgetNode) -> bool {
    if !node_allows(node, InteractionTarget::Focus) {
        return false;
    }

    match parse_tabindex(node) {
        Some(value) => value >= 0,
        None => node_is_native_focusable(node),
    }
}

fn node_is_native_focusable(node: &WidgetNode) -> bool {
    matches!(node.tag.as_str(), "input" | "button" | "slider")
        || crate::node_is_source(
            node,
            &[
                "select",
                "option",
                "switch",
                "checkbox",
                "radio",
                "segmented-control",
                "menu",
                "menu-item",
                "command-item",
                "preference-row",
                "tab",
                "list-item",
            ],
        )
}

fn node_scrolls_contents(node: &WidgetNode) -> bool {
    node.computed_style.overflow_x.is_scrollable() || node.computed_style.overflow_y.is_scrollable()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn laid_out(key: &str, tag: &str, y: f32, height: f32) -> WidgetNode {
        let mut node = WidgetNode::new(tag);
        node.set_mesh_key(key);
        node.layout.width = 100.0;
        node.layout.y = y;
        node.layout.height = height;
        node
    }

    /// `root` holds a 100px viewport whose content puts `b` and `c` below it,
    /// and an `overflow: hidden` box whose clipped child stays unreachable.
    fn scrolled_tree(overflow: mesh_core_elements::style::Overflow) -> WidgetNode {
        let mut viewport = laid_out("root/0", "column", 0.0, 100.0);
        viewport.computed_style.overflow_y = overflow;
        viewport.scroll_metrics.get_or_insert_default().max_y = 500.0;
        for (index, y) in [10.0, 300.0, 550.0].into_iter().enumerate() {
            viewport
                .children
                .push(laid_out(&format!("root/0/{index}"), "button", y, 30.0));
        }
        let mut root = laid_out("root", "column", 0.0, 400.0);
        root.children.push(viewport);
        root
    }

    #[test]
    fn tab_reaches_controls_scrolled_out_of_view_in_both_directions() {
        use mesh_core_elements::style::Overflow;

        let tree = scrolled_tree(Overflow::Auto);
        let keys = collect_focus_traversal(&tree);
        assert_eq!(keys, ["root/0/0", "root/0/1", "root/0/2"]);
        assert_eq!(
            next_focus_target(&tree, Some("root/0/0"), false).as_deref(),
            Some("root/0/1")
        );
        assert_eq!(
            next_focus_target(&tree, Some("root/0/0"), true).as_deref(),
            Some("root/0/2")
        );

        let hidden = scrolled_tree(Overflow::Hidden);
        assert_eq!(collect_focus_traversal(&hidden), ["root/0/0"]);
    }

    #[test]
    fn tab_reaches_visible_overflow_inside_an_ancestor_clip() {
        use mesh_core_elements::style::Overflow;

        let mut root = laid_out("root", "column", 0.0, 100.0);
        root.computed_style.overflow_y = Overflow::Hidden;
        let mut parent = laid_out("root/0", "column", 150.0, 50.0);
        parent
            .children
            .push(laid_out("root/0/0", "button", 20.0, 30.0));
        root.children.push(parent);

        assert_eq!(
            find_focusable_at(&root, 10.0, 30.0).as_deref(),
            Some("root/0/0")
        );
        assert_eq!(collect_focus_traversal(&root), ["root/0/0"]);

        root.children[0].computed_style.overflow_y = Overflow::Hidden;
        assert_eq!(find_focusable_at(&root, 10.0, 30.0), None);
        assert!(collect_focus_traversal(&root).is_empty());
    }

    fn target(key: &str, left: f32, top: f32, bottom: f32, index: usize) -> FocusTraversalTarget {
        FocusTraversalTarget {
            key: key.into(),
            tabindex: None,
            left,
            top,
            bottom,
            discovery_index: index,
            tab_group: None,
            selected: false,
        }
    }

    /// A overlaps B and B overlaps C, but A and C do not overlap and C sits
    /// above A: a pairwise row test orders A<B, B<C and C<A. B and C start on
    /// one line but share no centre line, so C is a row of its own.
    #[test]
    fn mixed_height_controls_get_one_order_whatever_the_input_order() {
        let shapes = [
            ("a", 0.0, 10.0, 20.0),
            ("b", 5.0, 0.0, 40.0),
            ("c", 10.0, 0.0, 5.0),
        ];
        let permutations = [
            [0, 1, 2],
            [0, 2, 1],
            [1, 0, 2],
            [1, 2, 0],
            [2, 0, 1],
            [2, 1, 0],
        ];
        for permutation in permutations {
            let mut targets = permutation
                .iter()
                .enumerate()
                .map(|(index, &shape)| {
                    let (key, left, top, bottom) = shapes[shape];
                    target(key, left, top, bottom, index)
                })
                .collect::<Vec<_>>();
            order_focus_targets(&mut targets);
            let keys = targets
                .iter()
                .map(|target| target.key.as_str())
                .collect::<Vec<_>>();
            assert_eq!(keys, ["b", "c", "a"], "input order {permutation:?}");
        }
    }

    fn ordered_keys(mut targets: Vec<FocusTraversalTarget>) -> Vec<String> {
        order_focus_targets(&mut targets);
        targets.into_iter().map(|target| target.key).collect()
    }

    /// A full-height handle at a panel's left edge must not band the whole
    /// panel into one row ordered by x, which put a bottom button first.
    #[test]
    fn full_height_edge_control_does_not_flatten_the_rows_beside_it() {
        let keys = ordered_keys(vec![
            target("sleep", 20.0, 1010.0, 1060.0, 0),
            target("handle", 0.0, 10.0, 1070.0, 1),
            target("settings", 300.0, 60.0, 100.0, 2),
            target("wifi", 60.0, 150.0, 210.0, 3),
            target("bluetooth", 180.0, 150.0, 210.0, 4),
        ]);
        assert_eq!(keys, ["handle", "settings", "wifi", "bluetooth", "sleep"]);
    }

    #[test]
    fn controls_of_different_heights_centred_on_one_line_share_a_row() {
        let keys = ordered_keys(vec![
            target("icon", 200.0, 10.0, 30.0, 0),
            target("tall", 100.0, 0.0, 40.0, 1),
            target("label", 0.0, 12.0, 28.0, 2),
        ]);
        assert_eq!(keys, ["label", "tall", "icon"]);
    }

    #[test]
    fn positive_tabindex_comes_first_in_tabindex_order() {
        let mut targets = vec![
            target("plain", 0.0, 0.0, 10.0, 0),
            target("second", 50.0, 0.0, 10.0, 1),
            target("first", 90.0, 0.0, 10.0, 2),
        ];
        targets[1].tabindex = Some(2);
        targets[2].tabindex = Some(1);
        order_focus_targets(&mut targets);
        let keys = targets
            .iter()
            .map(|target| target.key.as_str())
            .collect::<Vec<_>>();
        assert_eq!(keys, ["first", "second", "plain"]);
    }
}

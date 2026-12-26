use super::*;
use mesh_core_elements::{AccessibilityRole, NodeId, Prop};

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

enum FocusEntryPayload {
    Single(FocusTraversalTarget),
    Group(Vec<FocusTraversalTarget>),
}

struct FocusEntry {
    left: f32,
    top: f32,
    bottom: f32,
    discovery_index: usize,
    payload: FocusEntryPayload,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RegionKind {
    None,
    Tabs,
    Container,
}

trait ReadingOrderBox {
    fn left(&self) -> f32;
    fn top(&self) -> f32;
    fn bottom(&self) -> f32;
    fn discovery_index(&self) -> usize;
}

impl ReadingOrderBox for FocusTraversalTarget {
    fn left(&self) -> f32 {
        self.left
    }

    fn top(&self) -> f32 {
        self.top
    }

    fn bottom(&self) -> f32 {
        self.bottom
    }

    fn discovery_index(&self) -> usize {
        self.discovery_index
    }
}

impl ReadingOrderBox for FocusEntry {
    fn left(&self) -> f32 {
        self.left
    }

    fn top(&self) -> f32 {
        self.top
    }

    fn bottom(&self) -> f32 {
        self.bottom
    }

    fn discovery_index(&self) -> usize {
        self.discovery_index
    }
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

/// Tab order as seen from the focused `current` element. Independent container
/// regions (`tabs`, `scroll`, and landmark roles) are ordered as atomic units
/// against their siblings by their container bounding boxes, and each `tabs`
/// group collapses to one stop (focused > selected > first) anchored at the
/// `tabs` container's own bounding box before sibling ordering.
pub fn collect_focus_traversal_from(node: &WidgetNode, current: Option<&str>) -> Vec<String> {
    let modal_scope = crate::active_modal_scope(node).map(|scope| scope as *const WidgetNode);
    let mut entries = Vec::new();
    collect_focus_entries_with_transform(
        node,
        root_transform(0.0, 0.0),
        &AffineClipStack::default(),
        NodeEligibility::ROOT,
        None,
        modal_scope,
        modal_scope.is_none(),
        current,
        &mut entries,
    );

    let mut targets = flatten_entries(entries);
    targets.sort_by_key(|target| {
        let tabindex = target.tabindex.unwrap_or(0);
        (tabindex <= 0, tabindex.max(0))
    });
    targets.into_iter().map(|target| target.key).collect()
}

fn collapse_tab_group(
    targets: &mut Vec<FocusTraversalTarget>,
    group: NodeId,
    current: Option<&str>,
) {
    let rank = |target: &FocusTraversalTarget| {
        if current == Some(target.key.as_str()) {
            0
        } else if target.selected {
            1
        } else {
            2
        }
    };
    let mut stop: Option<usize> = None;
    for (index, target) in targets.iter().enumerate() {
        if target.tab_group != Some(group) {
            continue;
        }
        match stop {
            Some(best) if rank(target) < rank(&targets[best]) => stop = Some(index),
            Some(_) => {}
            None => stop = Some(index),
        }
    }
    let Some(stop) = stop else {
        return;
    };
    let mut index = 0;
    targets.retain(|target| {
        let keep = target.tab_group != Some(group) || index == stop;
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
            if !node_admits(child, InteractionTarget::Focus) {
                continue;
            }
            if crate::node_is_source(child, &["tab"]) {
                if let Some(key) = child.mesh_key()
                    && node_allows(child, InteractionTarget::Focus)
                {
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
    if !node_admits(node, InteractionTarget::Focus) {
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

#[allow(clippy::too_many_arguments)]
fn collect_focus_entries_with_transform(
    node: &WidgetNode,
    parent_transform: AffineTransform,
    clips: &AffineClipStack,
    parent_policy: NodeEligibility,
    tab_group: Option<NodeId>,
    modal_scope: Option<*const WidgetNode>,
    in_scope: bool,
    current: Option<&str>,
    entries: &mut Vec<FocusEntry>,
) {
    let policy = parent_policy.child(node);
    if !policy.admits(InteractionTarget::Focus) {
        return;
    }

    let in_scope = in_scope || modal_scope.is_some_and(|scope| std::ptr::eq(node, scope));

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

    let self_target = if in_scope
        && let Some((left, top, _right, bottom)) = visible_rect
        && node_is_tabbable(node)
        && let Some(key) = node.mesh_key()
    {
        Some(FocusTraversalTarget {
            key: key.to_owned(),
            tabindex: parse_tabindex(node),
            left,
            top,
            bottom,
            discovery_index: 0,
            tab_group: tab_group.filter(|_| crate::node_is_source(node, &["tab"])),
            selected: node.accessibility.state.selected,
        })
    } else {
        None
    };

    let child_transform = child_world_transform(world, node);
    // Content scrolled out of a scroll container's viewport stays reachable:
    // focusing it scrolls it into view. Clips inside the content still apply.
    let child_clips = if node_scrolls_contents(node) {
        AffineClipStack::default()
    } else {
        push_node_clip(clips, node, world)
    };
    let region_kind = node_region_kind(node);
    let child_group = if region_kind == RegionKind::Tabs {
        Some(node.id)
    } else {
        tab_group
    };

    if region_kind == RegionKind::None {
        if let Some(mut target) = self_target {
            let discovery_index = entries.len();
            target.discovery_index = discovery_index;
            entries.push(FocusEntry {
                left: target.left,
                top: target.top,
                bottom: target.bottom,
                discovery_index,
                payload: FocusEntryPayload::Single(target),
            });
        }
        for child in &node.children {
            collect_focus_entries_with_transform(
                child,
                child_transform,
                &child_clips,
                policy,
                child_group,
                modal_scope,
                in_scope,
                current,
                entries,
            );
        }
        return;
    }

    let mut child_entries = Vec::new();
    for child in &node.children {
        collect_focus_entries_with_transform(
            child,
            child_transform,
            &child_clips,
            policy,
            child_group,
            modal_scope,
            in_scope,
            current,
            &mut child_entries,
        );
    }

    let mut region_targets =
        Vec::with_capacity(child_entries.len() + usize::from(self_target.is_some()));
    if let Some(target) = self_target {
        region_targets.push(target);
    }
    region_targets.extend(flatten_entries(child_entries));

    if region_kind == RegionKind::Tabs {
        collapse_tab_group(&mut region_targets, node.id, current);
    }

    if region_targets.is_empty() {
        return;
    }

    let (left, top, bottom) = visible_rect
        .filter(|_| node_has_layout_geometry(node))
        .map(|(left, top, _right, bottom)| (left, top, bottom))
        .or_else(|| union_target_bounds(&region_targets))
        .unwrap_or((rect.0, rect.1, rect.3));

    let discovery_index = entries.len();
    let payload = if region_targets.len() == 1 {
        let mut only = region_targets.pop().expect("len checked above");
        only.left = left;
        only.top = top;
        only.bottom = bottom;
        only.discovery_index = discovery_index;
        FocusEntryPayload::Single(only)
    } else {
        FocusEntryPayload::Group(region_targets)
    };
    entries.push(FocusEntry {
        left,
        top,
        bottom,
        discovery_index,
        payload,
    });
}

fn flatten_entries(mut entries: Vec<FocusEntry>) -> Vec<FocusTraversalTarget> {
    order_in_reading_order(&mut entries);
    let mut out = Vec::with_capacity(entries.len());
    for entry in entries {
        match entry.payload {
            FocusEntryPayload::Single(target) => out.push(target),
            FocusEntryPayload::Group(targets) => out.extend(targets),
        }
    }
    out
}

fn union_target_bounds(targets: &[FocusTraversalTarget]) -> Option<(f32, f32, f32)> {
    let first = targets.first()?;
    let (mut left, mut top, mut bottom) = (first.left, first.top, first.bottom);
    for target in &targets[1..] {
        left = left.min(target.left);
        top = top.min(target.top);
        bottom = bottom.max(target.bottom);
    }
    Some((left, top, bottom))
}

fn content_bounds_from_rect(rect: mesh_core_elements::LayoutRect) -> ContentBounds {
    (rect.x, rect.y, rect.x + rect.width, rect.y + rect.height)
}

/// Band items into visual rows top to bottom, ordering each row left to right.
/// An item shares the row of the row's first item only when each one's vertical
/// centre lies within the other's extent, so a full-height control such as an
/// edge handle forms its own row instead of pulling every control beside it
/// into one left-to-right band. Banding is a single pass over a total order, so
/// the result does not depend on the sort algorithm the way a pairwise overlap
/// test would.
fn order_in_reading_order<T: ReadingOrderBox>(items: &mut [T]) {
    items.sort_by(|left, right| {
        compare_f32(left.top(), right.top())
            .then_with(|| compare_f32(left.left(), right.left()))
            .then_with(|| left.discovery_index().cmp(&right.discovery_index()))
    });
    let centre = |item: &T| (item.top() + item.bottom()) * 0.5;
    let contains = |item: &T, y: f32| item.top() <= y && y <= item.bottom();
    let mut row_start = 0;
    while row_start < items.len() {
        let first_top = items[row_start].top();
        let first_bottom = items[row_start].bottom();
        let first_centre = (first_top + first_bottom) * 0.5;
        let mut row_end = row_start + 1;
        while row_end < items.len()
            && first_top <= centre(&items[row_end])
            && centre(&items[row_end]) <= first_bottom
            && contains(&items[row_end], first_centre)
        {
            row_end += 1;
        }
        items[row_start..row_end].sort_by(|left, right| {
            compare_f32(left.left(), right.left())
                .then_with(|| compare_f32(left.top(), right.top()))
                .then_with(|| left.discovery_index().cmp(&right.discovery_index()))
        });
        row_start = row_end;
    }
}

/// Order targets for Tab traversal: positive `tabindex` first by value, then
/// everything else in reading order.
#[cfg(test)]
fn order_focus_targets(targets: &mut [FocusTraversalTarget]) {
    order_in_reading_order(targets);
    targets.sort_by_key(|target| {
        let tabindex = target.tabindex.unwrap_or(0);
        (tabindex <= 0, tabindex.max(0))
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
        // The combobox input that owns the list points at its options.
        None => node_is_native_focusable(node) && !has_option_role(node),
    }
}

fn has_option_role(node: &WidgetNode) -> bool {
    node.attributes
        .get(Prop::Role)
        .or_else(|| node.attributes.get(Prop::AriaRole))
        .is_some_and(|role| AccessibilityRole::from_name(role) == AccessibilityRole::Option)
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

fn node_region_kind(node: &WidgetNode) -> RegionKind {
    if crate::node_is_source(node, &["tabs"]) {
        RegionKind::Tabs
    } else if node_is_scroll_region(node) || node_is_landmark_region(node) {
        RegionKind::Container
    } else {
        RegionKind::None
    }
}

fn node_is_scroll_region(node: &WidgetNode) -> bool {
    node.tag == "scroll"
        || crate::node_is_source(node, &["scroll", "scroll-view", "scroll-area"])
        || node_scrolls_contents(node)
}

fn node_is_landmark_region(node: &WidgetNode) -> bool {
    // Plain layout containers default to `AccessibilityRole::Region`, so only
    // an explicit `role` attribute opts a container into landmark grouping.
    if let Some(role) = node.attributes.get(Prop::Role)
        && matches!(
            role.trim().to_ascii_lowercase().as_str(),
            "navigation" | "main" | "region" | "complementary"
        )
    {
        return true;
    }
    matches!(
        &node.accessibility.role,
        mesh_core_elements::AccessibilityRole::Custom(role)
            if matches!(
                role.trim().to_ascii_lowercase().as_str(),
                "navigation" | "main" | "complementary"
            )
    )
}

pub(crate) fn node_scrolls_contents(node: &WidgetNode) -> bool {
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

    fn box_node(key: &str, tag: &str, x: f32, y: f32, width: f32, height: f32) -> WidgetNode {
        let mut node = WidgetNode::new(tag);
        node.set_mesh_key(key);
        node.layout.x = x;
        node.layout.y = y;
        node.layout.width = width;
        node.layout.height = height;
        node
    }

    fn tab_node(key: &str, y: f32, selected: bool) -> WidgetNode {
        let mut node = box_node(key, "box", 0.0, y, 180.0, 36.0);
        node.attributes
            .insert(Prop::DataMeshElement, "tab".into());
        node.accessibility.state.selected = selected;
        node
    }

    fn vertical_tabs_with_workspace(selected_index: usize, scrollable_workspace: bool) -> WidgetNode {
        let mut root = box_node("root", "column", 0.0, 0.0, 900.0, 640.0);

        let mut toolbar = box_node("toolbar", "row", 0.0, 0.0, 900.0, 44.0);
        toolbar
            .children
            .push(box_node("search", "input", 16.0, 6.0, 220.0, 32.0));
        toolbar
            .children
            .push(box_node("close", "button", 840.0, 6.0, 40.0, 32.0));
        root.children.push(toolbar);

        let mut body = box_node("body", "row", 0.0, 50.0, 900.0, 590.0);

        let mut tabs = box_node("sidebar-tabs", "box", 0.0, 50.0, 200.0, 590.0);
        tabs.attributes
            .insert(Prop::DataMeshElement, "tabs".into());
        for i in 0..8 {
            tabs.children.push(tab_node(
                &format!("tab-{i}"),
                50.0 + i as f32 * 56.0,
                i == selected_index,
            ));
        }
        body.children.push(tabs);

        let mut workspace = box_node(
            "workspace",
            if scrollable_workspace { "scroll" } else { "column" },
            220.0,
            50.0,
            680.0,
            590.0,
        );
        if scrollable_workspace {
            workspace.computed_style.overflow_y = mesh_core_elements::style::Overflow::Auto;
            workspace.scroll_metrics.get_or_insert_default().max_y = 400.0;
        }
        for (i, y) in [62.0, 170.0, 310.0, 470.0].into_iter().enumerate() {
            workspace.children.push(box_node(
                &format!("row-{i}"),
                "button",
                236.0,
                y,
                200.0,
                36.0,
            ));
        }
        body.children.push(workspace);
        root.children.push(body);
        root
    }

    #[test]
    fn vertical_tabs_sidebar_stays_before_workspace_regardless_of_selected_tab() {
        for scrollable_workspace in [true, false] {
            for selected in [0, 3, 7] {
                let tree = vertical_tabs_with_workspace(selected, scrollable_workspace);
                let expected_tab = format!("tab-{selected}");
                let traversal = collect_focus_traversal(&tree);
                assert_eq!(
                    traversal,
                    vec![
                        "search".to_string(),
                        "close".to_string(),
                        expected_tab.clone(),
                        "row-0".to_string(),
                        "row-1".to_string(),
                        "row-2".to_string(),
                        "row-3".to_string(),
                    ],
                    "selected={selected}, scrollable_workspace={scrollable_workspace}"
                );
                assert_eq!(
                    next_focus_target(&tree, Some(&expected_tab), false).as_deref(),
                    Some("row-0")
                );
                assert_eq!(
                    next_focus_target(&tree, Some("row-0"), true).as_deref(),
                    Some(expected_tab.as_str())
                );
            }
        }
    }

    #[test]
    fn side_by_side_scroll_columns_traverse_each_column_completely_before_next() {
        let mut root = box_node("root", "row", 0.0, 0.0, 600.0, 400.0);

        let mut left = box_node("left-scroll", "scroll", 0.0, 0.0, 280.0, 400.0);
        left.computed_style.overflow_y = mesh_core_elements::style::Overflow::Auto;
        left.children
            .push(box_node("left-0", "button", 10.0, 10.0, 200.0, 32.0));
        left.children
            .push(box_node("left-1", "button", 10.0, 120.0, 200.0, 32.0));
        left.children
            .push(box_node("left-2", "button", 10.0, 260.0, 200.0, 32.0));

        let mut right = box_node("right-scroll", "scroll", 300.0, 0.0, 280.0, 400.0);
        right.computed_style.overflow_y = mesh_core_elements::style::Overflow::Auto;
        right
            .children
            .push(box_node("right-0", "button", 10.0, 10.0, 200.0, 32.0));
        right
            .children
            .push(box_node("right-1", "button", 10.0, 120.0, 200.0, 32.0));
        right
            .children
            .push(box_node("right-2", "button", 10.0, 260.0, 200.0, 32.0));

        // Add right before left in DOM order to verify visual left-to-right ordering.
        root.children.push(right);
        root.children.push(left);

        assert_eq!(
            collect_focus_traversal(&root),
            ["left-0", "left-1", "left-2", "right-0", "right-1", "right-2"]
        );
    }

    #[test]
    fn landmark_regions_group_siblings_while_plain_columns_stay_flat() {
        let mut grouped = box_node("root", "row", 0.0, 0.0, 600.0, 400.0);
        let mut nav = box_node("nav", "column", 0.0, 0.0, 200.0, 400.0);
        nav.attributes.insert(Prop::Role, "navigation".into());
        nav.children
            .push(box_node("nav-0", "button", 0.0, 10.0, 160.0, 32.0));
        nav.children
            .push(box_node("nav-1", "button", 0.0, 100.0, 160.0, 32.0));

        let mut main = box_node("main", "column", 220.0, 0.0, 380.0, 400.0);
        main.attributes.insert(Prop::Role, "main".into());
        main.children
            .push(box_node("main-0", "button", 0.0, 10.0, 160.0, 32.0));
        main.children
            .push(box_node("main-1", "button", 0.0, 100.0, 160.0, 32.0));

        grouped.children.push(nav);
        grouped.children.push(main);
        assert_eq!(
            collect_focus_traversal(&grouped),
            ["nav-0", "nav-1", "main-0", "main-1"]
        );

        // Without explicit landmark roles, plain columns keep flat row banding.
        let mut flat = box_node("root", "row", 0.0, 0.0, 600.0, 400.0);
        let mut col_a = box_node("col-a", "column", 0.0, 0.0, 200.0, 400.0);
        col_a
            .children
            .push(box_node("a-0", "button", 0.0, 10.0, 160.0, 32.0));
        col_a
            .children
            .push(box_node("a-1", "button", 0.0, 100.0, 160.0, 32.0));
        let mut col_b = box_node("col-b", "column", 220.0, 0.0, 380.0, 400.0);
        col_b
            .children
            .push(box_node("b-0", "button", 0.0, 10.0, 160.0, 32.0));
        col_b
            .children
            .push(box_node("b-1", "button", 0.0, 100.0, 160.0, 32.0));
        flat.children.push(col_a);
        flat.children.push(col_b);
        assert_eq!(collect_focus_traversal(&flat), ["a-0", "b-0", "a-1", "b-1"]);
    }

    #[test]
    fn global_positive_tabindex_still_precedes_grouped_regions() {
        let mut root = box_node("root", "row", 0.0, 0.0, 600.0, 400.0);
        let mut left = box_node("left", "scroll", 0.0, 0.0, 280.0, 400.0);
        left.children
            .push(box_node("l0", "button", 0.0, 10.0, 100.0, 30.0));
        let mut l1 = box_node("l1", "button", 0.0, 80.0, 100.0, 30.0);
        l1.attributes.insert(Prop::Tabindex, "2".into());
        left.children.push(l1);

        let mut right = box_node("right", "scroll", 300.0, 0.0, 280.0, 400.0);
        let mut r0 = box_node("r0", "button", 0.0, 10.0, 100.0, 30.0);
        r0.attributes.insert(Prop::Tabindex, "1".into());
        right.children.push(r0);
        right
            .children
            .push(box_node("r1", "button", 0.0, 80.0, 100.0, 30.0));

        root.children.push(left);
        root.children.push(right);

        assert_eq!(collect_focus_traversal(&root), ["r0", "l1", "l0", "r1"]);
    }
}

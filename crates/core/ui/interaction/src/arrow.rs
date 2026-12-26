use super::*;
use crate::focus::node_scrolls_contents;
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArrowDirection {
    Up,
    Down,
    Left,
    Right,
}

impl ArrowDirection {
    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "ArrowUp" => Some(Self::Up),
            "ArrowDown" => Some(Self::Down),
            "ArrowLeft" => Some(Self::Left),
            "ArrowRight" => Some(Self::Right),
            _ => None,
        }
    }

    /// The unit step of the direction in scroll-offset space.
    pub fn unit(self) -> (f32, f32) {
        match self {
            Self::Up => (0.0, -1.0),
            Self::Down => (0.0, 1.0),
            Self::Left => (-1.0, 0.0),
            Self::Right => (1.0, 0.0),
        }
    }
}

/// The scroll containers around `key` inside `root`, innermost first.
pub fn scroll_containers_around<'a>(root: &'a WidgetNode, key: &str) -> Vec<&'a WidgetNode> {
    fn visit<'a>(node: &'a WidgetNode, key: &str, found: &mut Vec<&'a WidgetNode>) -> bool {
        if node.mesh_key() == Some(key) {
            return true;
        }
        if !node.children.iter().any(|child| visit(child, key, found)) {
            return false;
        }
        if node_scrolls_contents(node) {
            found.push(node);
        }
        true
    }
    let mut found = Vec::new();
    visit(root, key, &mut found);
    found
}

/// The control in `container` that an arrow key moves to from `focused`: the
/// nearest one in that direction, preferring the same column (or, for left and
/// right, requiring the same row). `None` when there is none within one
/// viewport, so a longer stretch of plain content is scrolled, not skipped.
pub fn arrow_focus_target(
    container: &WidgetNode,
    focused: &str,
    direction: ArrowDirection,
) -> Option<String> {
    let mut boxes = HashMap::new();
    collect_boxes(container, root_transform(0.0, 0.0), true, &mut boxes);
    let from = *boxes.get(focused)?;
    let vertical = matches!(direction, ArrowDirection::Up | ArrowDirection::Down);
    let sign = direction.unit().0 + direction.unit().1;
    // (main start, main end, cross start, cross end)
    let axes = |(left, top, right, bottom): ContentBounds| {
        if vertical {
            (top, bottom, left, right)
        } else {
            (left, right, top, bottom)
        }
    };
    let viewport = if vertical {
        container.layout.height
    } else {
        container.layout.width
    };
    let from = axes(from);
    let center = |start: f32, end: f32| (start + end) / 2.0;

    collect_focus_traversal_from(container, Some(focused))
        .into_iter()
        .filter(|key| key != focused)
        .filter_map(|key| {
            let to = axes(*boxes.get(key.as_str())?);
            // A control beside the focused one is not above or below it.
            let gap = if sign > 0.0 {
                center(to.0, to.1) - from.1
            } else {
                from.0 - center(to.0, to.1)
            };
            let overlaps = to.2 < from.3 && from.2 < to.3;
            if gap < 0.0 || gap > viewport || (!vertical && !overlaps) {
                return None;
            }
            let drift = if overlaps {
                0.0
            } else {
                (center(to.2, to.3) - center(from.2, from.3)).abs()
            };
            Some((gap + drift, key))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, key)| key)
}

fn collect_boxes<'a>(
    node: &'a WidgetNode,
    parent: AffineTransform,
    is_root: bool,
    boxes: &mut HashMap<&'a str, ContentBounds>,
) {
    if !is_root && node.is_promoted_popover() {
        return;
    }
    let world = node_world_transform(parent, node);
    if let Some(key) = node.mesh_key() {
        boxes.insert(key, node_rect_with_transform(node, world));
    }
    let child_parent = child_world_transform(world, node);
    for child in &node.children {
        collect_boxes(child, child_parent, false, boxes);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesh_core_elements::style::Overflow;

    fn laid_out(key: &str, tag: &str, rect: (f32, f32, f32, f32)) -> WidgetNode {
        let mut node = WidgetNode::new(tag);
        node.set_mesh_key(key);
        node.layout.x = rect.0;
        node.layout.y = rect.1;
        node.layout.width = rect.2;
        node.layout.height = rect.3;
        node
    }

    /// Rows of an "open" and a small "close" button, 50px apart, then a
    /// button far below the viewport.
    fn list() -> WidgetNode {
        let mut list = laid_out("list", "scroll", (0.0, 0.0, 200.0, 100.0));
        list.computed_style.overflow_y = Overflow::Auto;
        for row in 0..3 {
            let y = row as f32 * 50.0;
            list.children
                .push(laid_out(&format!("open{row}"), "button", (0.0, y, 150.0, 40.0)));
            list.children.push(laid_out(
                &format!("close{row}"),
                "button",
                (170.0, y + 5.0, 20.0, 20.0),
            ));
        }
        list.children
            .push(laid_out("far", "button", (0.0, 600.0, 150.0, 40.0)));
        list
    }

    fn target(from: &str, key: &str) -> Option<String> {
        arrow_focus_target(&list(), from, ArrowDirection::from_key(key).unwrap())
    }

    #[test]
    fn up_and_down_keep_the_column() {
        assert_eq!(target("open0", "ArrowDown").as_deref(), Some("open1"));
        assert_eq!(target("close0", "ArrowDown").as_deref(), Some("close1"));
        assert_eq!(target("close2", "ArrowUp").as_deref(), Some("close1"));
        assert_eq!(target("open0", "ArrowUp"), None);
    }

    #[test]
    fn left_and_right_stay_in_the_row() {
        assert_eq!(target("open1", "ArrowRight").as_deref(), Some("close1"));
        assert_eq!(target("close1", "ArrowLeft").as_deref(), Some("open1"));
        assert_eq!(target("close1", "ArrowRight"), None);
    }

    #[test]
    fn a_control_beyond_one_viewport_is_not_jumped_to() {
        assert_eq!(target("open2", "ArrowDown"), None);
    }

    #[test]
    fn containers_are_found_innermost_first() {
        let mut outer = laid_out("outer", "scroll", (0.0, 0.0, 300.0, 300.0));
        outer.computed_style.overflow_y = Overflow::Auto;
        outer.children.push(list());
        let keys = |key| {
            scroll_containers_around(&outer, key)
                .iter()
                .filter_map(|node| node.mesh_key())
                .collect::<Vec<_>>()
        };
        assert_eq!(keys("open1"), ["list", "outer"]);
        assert!(keys("outer").is_empty());
    }
}

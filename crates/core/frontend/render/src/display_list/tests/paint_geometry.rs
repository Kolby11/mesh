use super::super::*;
use super::common::*;
use crate::RenderObjectDirtySummary;
use mesh_core_elements::{LayoutRect, NodeId, WidgetNode};

fn rect(x: f32, y: f32, width: f32, height: f32) -> LayoutRect {
    LayoutRect {
        x,
        y,
        width,
        height,
    }
}

fn node_command(list: &RetainedDisplayList, id: NodeId) -> &DisplayPaintCommand {
    list.paint_commands()
        .iter()
        .find(|command| command.node.id == id && command.kind == DisplayPaintCommandKind::Node)
        .expect("node command")
}

fn tree(paint_geometry: Option<LayoutRect>) -> WidgetNode {
    let mut root = node(1, "box", 0.0, 0.0, 200.0, 120.0);
    root.computed_style.background_color = mesh_core_elements::style::Color::TRANSPARENT;
    let mut card = node(2, "box", 10.0, 10.0, 40.0, 20.0);
    card.paint_geometry = paint_geometry;
    let mut label = node(3, "text", 12.0, 12.0, 30.0, 16.0);
    label.paint_geometry = paint_geometry.map(|painted| rect(painted.x + 2.0, painted.y + 2.0, 60.0, 30.0));
    card.children.push(label);
    root.children.push(card);
    root
}

fn covers(rects: &[DamageRect], target: LayoutRect) -> bool {
    let (left, top) = (target.x as u32, target.y as u32);
    let (right, bottom) = (
        (target.x + target.width) as u32,
        (target.y + target.height) as u32,
    );
    (top..bottom).all(|y| {
        (left..right).all(|x| {
            rects.iter().any(|rect| {
                x >= rect.x && x < rect.x + rect.width && y >= rect.y && y < rect.y + rect.height
            })
        })
    })
}

#[test]
fn painted_geometry_override_paints_at_its_rect() {
    let painted = rect(50.0, 30.0, 80.0, 40.0);
    let mut list = RetainedDisplayList::default();
    list.update(&tree(Some(painted)), 200, 120, true, true);

    let card = node_command(&list, 2);
    assert_eq!(card.node.layout, painted);
    assert_eq!(card.node.local_layout.width, 80.0);
    assert_eq!(card.node.content_size, Some((40.0, 20.0)));

    // Content keeps its final size at the painted origin.
    let label = node_command(&list, 3);
    assert_eq!((label.node.layout.x, label.node.layout.y), (52.0, 32.0));
    assert_eq!((label.node.paint_width(), label.node.paint_height()), (30.0, 16.0));
}

#[test]
fn painted_geometry_without_override_matches_layout() {
    let mut list = RetainedDisplayList::default();
    list.update(&tree(None), 200, 120, true, true);
    let card = node_command(&list, 2);
    assert_eq!(card.node.layout, rect(10.0, 10.0, 40.0, 20.0));
    assert_eq!(card.node.content_size, None);
}

#[test]
fn painted_geometry_damage_covers_old_and_new_rects() {
    let mut list = RetainedDisplayList::default();
    list.update(&tree(None), 200, 120, true, true);
    let painted = rect(50.0, 30.0, 80.0, 40.0);
    list.update_with_dirty_nodes(
        &tree(Some(painted)),
        RenderObjectDirtySummary {
            geometry: 2,
            ..Default::default()
        },
        &std::collections::HashSet::from([2, 3]),
        200,
        120,
        false,
        true,
    );
    let damage = list.damage_rects().to_vec();
    assert!(covers(&damage, rect(10.0, 10.0, 40.0, 20.0)), "{damage:?}");
    assert!(covers(&damage, painted), "{damage:?}");

    // Landing back on the final layout damages the painted rect it leaves.
    list.update_with_dirty_nodes(
        &tree(None),
        RenderObjectDirtySummary {
            geometry: 2,
            ..Default::default()
        },
        &std::collections::HashSet::from([2, 3]),
        200,
        120,
        false,
        true,
    );
    let damage = list.damage_rects().to_vec();
    assert!(covers(&damage, painted), "{damage:?}");
    assert!(covers(&damage, rect(10.0, 10.0, 40.0, 20.0)), "{damage:?}");
}

use super::super::paint_node::*;
use super::super::*;
use super::common::*;
use crate::RenderObjectDirtySummary;
use mesh_core_elements::Prop;
use mesh_core_elements::style::{
    BackgroundPaint, Color, Overflow, StyleImageSource, StyleLinearGradient,
};
use mesh_core_elements::{
    BoxShadow, VisualFilter, WidgetNode, child_transform, node_transform, root_transform,
};

#[test]
fn display_list_reuses_unchanged_entries() {
    let root = node(1, "box", 0.0, 0.0, 100.0, 40.0);
    let mut list = RetainedDisplayList::default();

    let first = list.update(&root, 100, 40, false, false);
    assert_eq!(first.entries_rebuilt, 1);
    assert_eq!(first.entries_reused, 0);
    assert_eq!(first.damage_area, 4_000);

    let second = list.update(&root, 100, 40, false, false);
    assert_eq!(second.entries_rebuilt, 0);
    assert_eq!(second.entries_reused, 1);
    assert_eq!(second.damage_area, 0);
    assert_eq!(second.skipped_paint_pixels, 0);
}

#[test]
fn resource_revision_forces_retained_present_damage_without_tree_changes() {
    let _resources = crate::resource_state_test_lock();
    let root = node(1, "box", 0.0, 0.0, 100.0, 40.0);
    let mut list = RetainedDisplayList::default();

    list.update_for_retained_generation(
        &root,
        1,
        RenderObjectDirtySummary {
            inserted: 1,
            ..Default::default()
        },
        &std::collections::HashSet::from([root.id]),
        100,
        40,
        false,
        true,
    );
    let stable = list.update_for_retained_generation(
        &root,
        1,
        RenderObjectDirtySummary::default(),
        &std::collections::HashSet::new(),
        100,
        40,
        false,
        true,
    );
    assert_eq!(stable.damage_area, 0);

    // Invalidate only this list so unrelated parallel tests keep their resource revision.
    list.resource_revision = list.resource_revision.saturating_sub(1);
    let refreshed = list.update_for_retained_generation(
        &root,
        1,
        RenderObjectDirtySummary::default(),
        &std::collections::HashSet::new(),
        100,
        40,
        false,
        true,
    );

    assert!(refreshed.full_surface_damage);
    assert_eq!(refreshed.damage_area, 4_000);
    assert!(refreshed.retained_generation > stable.retained_generation);
}

#[test]
fn display_list_effect_rebuilds_when_background_paint_changes() {
    let mut root = node(1, "box", 0.0, 0.0, 100.0, 40.0);
    let mut list = RetainedDisplayList::default();

    list.update(&root, 100, 40, false, false);
    root.computed_style.background_paint = BackgroundPaint::Image(StyleImageSource {
        path: "assets/first.png".to_string(),
    });
    let image_metrics = list.update(&root, 100, 40, false, false);
    assert_eq!(image_metrics.entries_rebuilt, 1);
    assert_eq!(image_metrics.entries_reused, 0);

    root.computed_style.background_paint = BackgroundPaint::LinearGradient(StyleLinearGradient {
        from: Color::from_hex("#112233").unwrap(),
        to: Color::from_hex("#445566").unwrap(),
    });
    let gradient_metrics = list.update(&root, 100, 40, false, false);
    assert_eq!(gradient_metrics.entries_rebuilt, 1);
    assert_eq!(gradient_metrics.entries_reused, 0);
}

#[test]
fn display_list_retains_cumulative_transform_and_ancestor_clip() {
    let mut root = node(1, "box", 0.0, 0.0, 100.0, 80.0);
    root.computed_style.overflow_x = mesh_core_elements::style::Overflow::Hidden;
    root.computed_style.overflow_y = mesh_core_elements::style::Overflow::Hidden;
    root.computed_style.transform.rotation = std::f32::consts::FRAC_PI_4;
    let child = node(2, "box", 30.0, 20.0, 20.0, 10.0);
    root.children.push(child);

    let mut list = RetainedDisplayList::default();
    list.update(&root, 160, 140, false, true);

    let child_command = list
        .paint_commands()
        .iter()
        .find(|command| command.node.id == 2 && command.kind == DisplayPaintCommandKind::Node)
        .expect("rotated child should have a retained paint command");
    let root_world = node_transform(root_transform(0.0, 0.0), &root);
    let child_parent = child_transform(root_world, &root, 0.0, 0.0);
    let expected_child = node_transform(child_parent, &root.children[0]);

    assert_eq!(child_command.node.transform, expected_child);
    assert_eq!(child_command.node.local_layout.width, 20.0);
    assert_eq!(child_command.node.local_layout.height, 10.0);
    assert_eq!(child_command.node.ancestor_clips.len(), 1);
    assert_eq!(child_command.node.ancestor_clips[0].transform, root_world);
}

#[test]
fn display_list_paints_scaled_descendants_through_the_affine_matrix() {
    // A hover `scale(1.05)` on a button must scale its text with the canvas
    // matrix. Painting into the scaled axis-aligned box snapped the text to
    // whole pixels at its unscaled size, so it jumped up and down mid-animation.
    let mut root = node(1, "box", 0.0, 0.0, 100.0, 40.0);
    root.computed_style.transform.scale_x = 1.05;
    root.computed_style.transform.scale_y = 1.05;
    root.children.push(node(2, "text", 10.0, 5.0, 40.0, 13.0));
    let mut translated = node(3, "box", 0.0, 50.0, 100.0, 40.0);
    translated.computed_style.transform.translate_y = 2.5;
    let mut container = node(0, "box", 0.0, 0.0, 200.0, 100.0);
    container.children.push(root);
    container.children.push(translated);

    let mut list = RetainedDisplayList::default();
    list.update(&container, 200, 100, false, true);
    let paint_node = |id| {
        &list
            .paint_commands()
            .iter()
            .find(|command| command.node.id == id && command.kind == DisplayPaintCommandKind::Node)
            .expect("retained paint command")
            .node
    };

    let text = paint_node(2);
    assert!(text.requires_affine_paint());
    assert_eq!(text.paint_width(), 40.0);
    assert_eq!(text.paint_height(), 13.0);
    assert!(!paint_node(3).requires_affine_paint());
}

#[test]
fn display_list_paints_nodes_clear_of_rounded_clip_corners_without_the_affine_path() {
    let mut card = node(1, "box", 0.0, 0.0, 200.0, 200.0);
    card.computed_style.overflow_x = mesh_core_elements::style::Overflow::Hidden;
    card.computed_style.overflow_y = mesh_core_elements::style::Overflow::Hidden;
    card.computed_style.border_radius = mesh_core_elements::style::Corners::all(20.0);
    card.children.push(node(2, "box", 60.0, 60.0, 80.0, 80.0));
    card.children.push(node(3, "box", 0.0, 0.0, 80.0, 80.0));

    let mut list = RetainedDisplayList::default();
    list.update(&card, 200, 200, false, true);
    let paint_node = |id| {
        &list
            .paint_commands()
            .iter()
            .find(|command| command.node.id == id && command.kind == DisplayPaintCommandKind::Node)
            .expect("retained paint command")
            .node
    };

    assert!(!paint_node(2).requires_affine_paint());
    assert!(paint_node(3).requires_affine_paint());
}

#[test]
fn display_list_rebuilds_descendant_geometry_after_ancestor_transform_changes() {
    let mut root = node(1, "box", 0.0, 0.0, 100.0, 80.0);
    root.computed_style.transform.rotation = std::f32::consts::FRAC_PI_4;
    root.children.push(node(2, "box", 30.0, 20.0, 20.0, 10.0));

    let mut list = RetainedDisplayList::default();
    list.update(&root, 160, 140, false, true);
    let before = list
        .paint_commands()
        .iter()
        .find(|command| command.node.id == 2 && command.kind == DisplayPaintCommandKind::Node)
        .expect("initial child command")
        .node
        .transform;

    root.computed_style.transform.rotation = -std::f32::consts::FRAC_PI_4;
    let metrics = list.update_with_dirty_nodes(
        &root,
        RenderObjectDirtySummary {
            transform: 1,
            ..Default::default()
        },
        &std::collections::HashSet::from([root.id]),
        160,
        140,
        false,
        true,
    );
    let after = list
        .paint_commands()
        .iter()
        .find(|command| command.node.id == 2 && command.kind == DisplayPaintCommandKind::Node)
        .expect("updated child command")
        .node
        .transform;

    assert_ne!(before, after);
    assert_eq!(metrics.subtree_segments_reused, 0);
}

#[test]
fn display_list_damages_old_and_new_bounds() {
    let mut root = node(1, "box", 0.0, 0.0, 20.0, 20.0);
    let mut list = RetainedDisplayList::default();
    list.update(&root, 100, 100, false, true);

    root.layout.x = 30.0;
    root.layout.y = 0.0;
    let metrics = list.update(&root, 100, 100, false, true);

    assert_eq!(metrics.entries_rebuilt, 1);
    assert_eq!(metrics.damage_area, 1_000);
    assert_eq!(metrics.skipped_paint_pixels, 9_000);
}

#[test]
fn display_list_preserves_disjoint_changed_entry_damage_rects() {
    let mut root = node(1, "row", 0.0, 0.0, 200.0, 40.0);
    root.children.push(node(2, "box", 0.0, 0.0, 20.0, 20.0));
    root.children.push(node(3, "box", 160.0, 0.0, 20.0, 20.0));
    let mut list = RetainedDisplayList::default();
    list.update(&root, 200, 40, false, true);

    root.children[0].computed_style.background_color.r = 40;
    root.children[1].computed_style.background_color.r = 50;
    let metrics = list.update(&root, 200, 40, false, true);

    assert_eq!(metrics.entries_rebuilt, 2);
    assert_eq!(list.damage_rects().len(), 2);
    assert!(list.damage_rects().contains(&DamageRect {
        x: 0,
        y: 0,
        width: 20,
        height: 20,
    }));
    assert!(list.damage_rects().contains(&DamageRect {
        x: 160,
        y: 0,
        width: 20,
        height: 20,
    }));
}

#[test]
fn display_list_selects_blurred_background_outside_layout_bounds() {
    let mut root = node(1, "box", 20.0, 20.0, 20.0, 20.0);
    root.computed_style.filter = VisualFilter::blur(4.0);

    let mut list = RetainedDisplayList::default();
    list.update(&root, 80, 80, false, true);
    let selected = list.select_paint_commands(
        Some(DamageRect {
            x: 10,
            y: 24,
            width: 2,
            height: 2,
        }),
        DisplayListRepaintPolicy::MinimalDamage,
    );

    assert!(
        selected.iter().any(|command| command.node.id == 1),
        "blurred visual bounds should participate in sparse repaint selection"
    );
}

#[test]
fn display_list_effect_visual_clip_includes_shadow_and_filter_overflow() {
    let mut root = node(1, "box", 20.0, 20.0, 20.0, 20.0);
    root.computed_style.filter = VisualFilter::blur(4.0);
    root.computed_style.box_shadow = BoxShadow {
        offset_x: 10.0,
        offset_y: 0.0,
        blur_radius: 4.0,
        spread_radius: 0.0,
        color: Color::from_hex("#00000080").unwrap(),
        inset: false,
    };

    let mut list = RetainedDisplayList::default();
    list.update(&root, 90, 90, false, true);
    let selected = list.select_paint_commands(
        Some(DamageRect {
            x: 50,
            y: 24,
            width: 2,
            height: 2,
        }),
        DisplayListRepaintPolicy::MinimalDamage,
    );

    assert!(selected.iter().any(|command| command.node.id == 1));
}

#[test]
fn display_list_effect_visual_clip_includes_image_bounds() {
    let mut root = node(1, "box", 20.0, 20.0, 20.0, 20.0);
    root.computed_style.background_paint = BackgroundPaint::Image(StyleImageSource {
        path: "assets/panel.png".to_string(),
    });
    let paint_node = build_paint_node(&root, 0.0, 0.0);
    let visual = visual_clip_for(&paint_node);

    assert_eq!(visual.x, 20);
    assert_eq!(visual.y, 20);
    assert_eq!(visual.width, 20);
    assert_eq!(visual.height, 20);
}

#[test]
fn display_list_effect_visual_clip_includes_gradient_bounds() {
    let mut root = node(1, "box", 20.0, 20.0, 20.0, 20.0);
    root.computed_style.background_paint = BackgroundPaint::LinearGradient(StyleLinearGradient {
        from: Color::from_hex("#112233").unwrap(),
        to: Color::from_hex("#445566").unwrap(),
    });
    let paint_node = build_paint_node(&root, 0.0, 0.0);
    let visual = visual_clip_for(&paint_node);

    assert_eq!(visual.x, 20);
    assert_eq!(visual.y, 20);
    assert_eq!(visual.width, 20);
    assert_eq!(visual.height, 20);
}

#[test]
fn display_list_selects_box_shadow_outside_layout_bounds() {
    let mut root = node(1, "box", 20.0, 20.0, 20.0, 20.0);
    root.computed_style.box_shadow = BoxShadow {
        offset_x: 10.0,
        offset_y: 0.0,
        blur_radius: 0.0,
        spread_radius: 0.0,
        color: Color::from_hex("#00000080").unwrap(),
        inset: false,
    };

    let mut list = RetainedDisplayList::default();
    list.update(&root, 80, 80, false, true);
    let selected = list.select_paint_commands(
        Some(DamageRect {
            x: 44,
            y: 24,
            width: 2,
            height: 2,
        }),
        DisplayListRepaintPolicy::MinimalDamage,
    );

    assert!(
        selected.iter().any(|command| command.node.id == 1),
        "box-shadow visual bounds should participate in sparse repaint selection"
    );
}

#[test]
fn display_list_orders_commands_by_z_index_before_replay() {
    let mut root = node(1, "stack", 0.0, 0.0, 100.0, 100.0);
    let mut top = node(2, "box", 0.0, 0.0, 40.0, 40.0);
    top.computed_style.z_index = 10;
    let mut bottom = node(3, "box", 0.0, 0.0, 40.0, 40.0);
    bottom.computed_style.z_index = -1;
    root.children.push(top);
    root.children.push(bottom);

    let mut list = RetainedDisplayList::default();
    list.update(&root, 100, 100, false, false);
    let node_order: Vec<_> = list
        .paint_commands()
        .iter()
        .filter(|command| command.kind == DisplayPaintCommandKind::Node)
        .map(|command| command.node.id)
        .collect();

    assert_eq!(node_order, vec![1, 3, 2]);
}

#[test]
fn display_list_keeps_equal_z_order_stable_and_generates_on_reorder() {
    let mut root = node(1, "stack", 0.0, 0.0, 100.0, 100.0);
    let mut first = node(2, "box", 0.0, 0.0, 40.0, 40.0);
    first.computed_style.z_index = 1;
    let mut lower = node(3, "box", 0.0, 0.0, 40.0, 40.0);
    lower.computed_style.z_index = 0;
    let mut second = node(4, "box", 0.0, 0.0, 40.0, 40.0);
    second.computed_style.z_index = 1;
    root.children.extend([first, lower, second]);

    let mut list = RetainedDisplayList::default();
    list.update(&root, 100, 100, false, false);
    let initial_generation = list.generation();
    let initial_order: Vec<_> = list
        .paint_commands()
        .iter()
        .filter(|command| command.kind == DisplayPaintCommandKind::Node)
        .map(|command| command.node.id)
        .collect();
    assert_eq!(initial_order, vec![1, 3, 2, 4]);

    root.children.swap(0, 2);
    let metrics = list.update_with_dirty_nodes(
        &root,
        RenderObjectDirtySummary {
            reordered: 1,
            ..Default::default()
        },
        &HashSet::from([1]),
        100,
        100,
        false,
        false,
    );
    let reordered: Vec<_> = list
        .paint_commands()
        .iter()
        .filter(|command| command.kind == DisplayPaintCommandKind::Node)
        .map(|command| command.node.id)
        .collect();

    assert_eq!(reordered, vec![1, 3, 4, 2]);
    assert!(list.generation() > initial_generation);
    assert_eq!(metrics.retained_generation, list.generation());
}

#[test]
fn display_list_preclip_uses_visual_bounds_for_effect_overflow() {
    let mut root = node(1, "box", 0.0, 0.0, 40.0, 40.0);
    root.computed_style.overflow_x = Overflow::Hidden;
    root.computed_style.overflow_y = Overflow::Hidden;
    let mut child = node(2, "box", 48.0, 0.0, 10.0, 10.0);
    child.computed_style.box_shadow = BoxShadow {
        offset_x: -15.0,
        offset_y: 0.0,
        blur_radius: 0.0,
        spread_radius: 0.0,
        color: Color::from_hex("#00000080").unwrap(),
        inset: false,
    };
    root.children.push(child);

    let mut list = RetainedDisplayList::default();
    let metrics = list.update(&root, 100, 100, false, false);

    assert!(
        list.paint_commands()
            .iter()
            .any(|command| command.node.id == 2 && command.kind == DisplayPaintCommandKind::Node),
        "effect overflow intersecting a parent clip must not be preclipped by layout bounds"
    );
    assert_eq!(metrics.preclipped_descendants, 0);
    assert_eq!(metrics.effect_overflow_count, 1);
}

#[test]
fn display_list_profiles_changed_paint_layout_effect_overflow_and_fallbacks() {
    let mut root = node(1, "box", 20.0, 20.0, 20.0, 20.0);
    let mut list = RetainedDisplayList::default();
    list.update(&root, 100, 100, false, true);

    root.computed_style.box_shadow = BoxShadow {
        offset_x: 10.0,
        offset_y: 0.0,
        blur_radius: 2.0,
        spread_radius: 0.0,
        color: Color::from_hex("#00000080").unwrap(),
        inset: false,
    };
    let metrics = list.update_with_dirty_nodes(
        &root,
        RenderObjectDirtySummary {
            material: 1,
            geometry: 1,
            ..Default::default()
        },
        &HashSet::from([1]),
        100,
        100,
        false,
        true,
    );

    assert_eq!(metrics.changed_paint_count, 1);
    assert_eq!(metrics.changed_layout_count, 1);
    assert_eq!(metrics.effect_overflow_count, 1);

    let fallback_metrics = list.update_with_dirty_nodes(
        &root,
        RenderObjectDirtySummary {
            geometry: 1,
            ..Default::default()
        },
        &HashSet::new(),
        100,
        100,
        false,
        true,
    );
    assert_eq!(fallback_metrics.full_fallback_count, 1);
    assert_eq!(fallback_metrics.fallback_promotion_count, 1);
}

#[test]
fn display_list_records_removed_entry_damage() {
    let mut root = node(1, "box", 0.0, 0.0, 80.0, 20.0);
    root.children.push(node(2, "text", 10.0, 0.0, 20.0, 10.0));
    let mut list = RetainedDisplayList::default();
    list.update(&root, 100, 100, false, false);

    root.children.clear();
    let metrics = list.update(&root, 100, 100, false, false);

    assert_eq!(metrics.entries_removed, 2);
    assert_eq!(metrics.damage_area, 200);
}

#[test]
fn display_list_clips_damage_to_surface() {
    let mut root = node(1, "box", 80.0, 80.0, 40.0, 40.0);
    let mut list = RetainedDisplayList::default();
    list.update(&root, 100, 100, false, false);

    root.layout.x = 90.0;
    let metrics = list.update(&root, 100, 100, false, false);

    assert_eq!(metrics.damage_area, 400);
}

#[test]
fn display_list_can_force_full_surface_damage() {
    let root = node(1, "box", 10.0, 10.0, 10.0, 10.0);
    let mut list = RetainedDisplayList::default();
    let metrics = list.update(&root, 100, 50, true, false);

    assert!(metrics.full_surface_damage);
    assert_eq!(metrics.damage_area, 5_000);
}

#[test]
#[cfg(debug_assertions)]
fn resource_reload_preserves_widget_caller_lineage() {
    if crate::isolate_resource_state_test(
        "display_list::tests::entries::resource_reload_preserves_widget_caller_lineage",
    ) {
        return;
    }
    let _resources = crate::resource_state_test_lock();
    let root = node(1, "box", 0.0, 0.0, 100.0, 40.0);
    let mut list = RetainedDisplayList::default();
    list.update_at_for_retained_generation(&root, 95, 0.0, 0.0, 100, 40, false, true);
    mesh_core_resources::advance_resource_revision();
    assert!(list.caller_lineage_is_valid(&root, 95));
    let metrics = list.update_at_for_retained_generation(&root, 95, 0.0, 0.0, 100, 40, false, true);
    assert!(metrics.full_surface_damage);
    assert!(metrics.entries_rebuilt > 0);
}

#[test]
fn display_list_validates_caller_lineage_for_retained_generation() {
    let _resources = crate::resource_state_test_lock();
    let mut root = node(1, "box", 0.0, 0.0, 100.0, 40.0);
    root.computed_style.overflow_y = Overflow::Scroll;
    let mut list = RetainedDisplayList::default();

    let first = list.update_for_retained_generation(
        &root,
        1,
        RenderObjectDirtySummary {
            inserted: 1,
            ..Default::default()
        },
        &HashSet::from([1]),
        100,
        40,
        false,
        true,
    );
    assert_eq!(first.entries_rebuilt, 1);
    assert_eq!(list.paint_commands().len(), 2);

    let mut child = node(2, "text", 10.0, 0.0, 20.0, 10.0);
    child.computed_style.overflow_y = Overflow::Scroll;
    root.children.push(child);
    let skipped = list.update_for_retained_generation(
        &root,
        1,
        RenderObjectDirtySummary {
            inserted: 1,
            ..Default::default()
        },
        &HashSet::from([1]),
        100,
        40,
        true,
        true,
    );
    if cfg!(debug_assertions) {
        assert_eq!(skipped.entries_rebuilt, 2);
        assert_eq!(skipped.entries_reused, 1);
        assert_eq!(skipped.damage_area, 4_000);
        assert!(skipped.full_surface_damage);
        assert_eq!(list.paint_commands().len(), 4);
    } else {
        assert_eq!(skipped.entries_rebuilt, 0);
        assert_eq!(skipped.entries_reused, 1);
        assert_eq!(skipped.damage_area, 4_000);
        assert!(skipped.full_surface_damage);
        assert_eq!(
            list.paint_commands().len(),
            2,
            "paint command cache should be reused while retained generation is unchanged"
        );
    }

    let rebuilt = list.update_for_retained_generation(
        &root,
        2,
        RenderObjectDirtySummary {
            inserted: 1,
            ..Default::default()
        },
        &HashSet::from([1]),
        100,
        40,
        false,
        true,
    );
    assert_eq!(rebuilt.retained_generation, list.generation());
    assert_eq!(list.paint_commands().len(), 4);
}

#[test]
fn sparse_entry_patch_matches_full_collection_for_text_updates() {
    let mut root = node(1, "row", 0.0, 0.0, 120.0, 40.0);
    let mut unchanged = node(2, "text", 0.0, 0.0, 50.0, 20.0);
    unchanged
        .attributes
        .insert(Prop::Content, "unchanged".into());
    let mut changed = node(3, "text", 50.0, 0.0, 50.0, 20.0);
    changed.attributes.insert(Prop::Content, "before".into());
    root.children.extend([unchanged, changed]);

    let mut full = RetainedDisplayList::default();
    let mut sparse = RetainedDisplayList::default();
    full.update(&root, 120, 40, false, true);
    sparse.update_with_dirty_nodes(
        &root,
        RenderObjectDirtySummary {
            inserted: 3,
            ..Default::default()
        },
        &HashSet::from([1, 2, 3]),
        120,
        40,
        false,
        true,
    );

    root.children[1]
        .attributes
        .insert(Prop::Content, "after".into());
    let full_metrics = full.update(&root, 120, 40, false, true);
    let sparse_metrics = sparse.update_with_dirty_nodes(
        &root,
        RenderObjectDirtySummary {
            text: 1,
            ..Default::default()
        },
        &HashSet::from([3]),
        120,
        40,
        false,
        true,
    );

    assert_eq!(sparse.entries, full.entries);
    assert_eq!(sparse.damage_rects(), full.damage_rects());
    assert_eq!(sparse_metrics.entries_rebuilt, full_metrics.entries_rebuilt);
    assert_eq!(sparse_metrics.damage_area, full_metrics.damage_area);
}

#[test]
fn sparse_sibling_moves_refresh_backdrop_dependencies() {
    let mut root = node(1, "box", 0.0, 0.0, 128.0, 40.0);
    root.computed_style.background_color = Color::TRANSPARENT;
    let sibling = node(2, "box", 0.0, 0.0, 8.0, 8.0);
    let mut pane = node(3, "box", 80.0, 0.0, 24.0, 24.0);
    pane.computed_style.backdrop_filter.blur_radius = 4.0;
    root.children.extend([sibling, pane]);
    let mut retained = RetainedDisplayList::default();
    retained.update(&root, 128, 40, false, true);
    assert!(retained.backdrop_filter_regions().is_empty());
    for x in [80.0, 0.0] {
        root.children[0].layout.x = x;
        retained.update_with_dirty_nodes(
            &root,
            RenderObjectDirtySummary {
                geometry: 1,
                ..Default::default()
            },
            &HashSet::from([2]),
            128,
            40,
            false,
            true,
        );
        let mut fresh = RetainedDisplayList::default();
        fresh.update(&root, 128, 40, false, true);
        assert_eq!(
            fresh.backdrop_filter_regions().len(),
            usize::from(x == 80.0)
        );
        assert_eq!(
            retained.backdrop_filter_regions(),
            fresh.backdrop_filter_regions()
        );
        if x == 0.0 {
            assert!(
                retained
                    .damage_rects()
                    .iter()
                    .any(|rect| rect.intersects(DamageRect {
                        x: 90,
                        y: 10,
                        width: 1,
                        height: 1,
                    })),
                "repaint the old blur halo after its input leaves"
            );
        }
    }
}

#[test]
fn text_only_updates_preserve_cached_blur_metadata() {
    let mut root = display_entry_benchmark_tree(8, 12);
    root.children[3].children[6]
        .computed_style
        .backdrop_filter
        .blur_radius = 8.0;
    let changed_id = root.children[5].children[4].id;
    let dirty_ids = HashSet::from([changed_id]);
    let mut retained = RetainedDisplayList::default();
    retained.update(&root, 144, 64, false, true);
    let expected_backdrop = retained.backdrop_filter_regions().to_vec();
    let expected_compositor = retained.blur_regions().to_vec();

    root.children[5].children[4]
        .attributes
        .insert(Prop::Content, "changed".into());
    retained.update_with_dirty_nodes(
        &root,
        RenderObjectDirtySummary {
            text: 1,
            ..Default::default()
        },
        &dirty_ids,
        144,
        64,
        false,
        true,
    );

    assert_eq!(retained.backdrop_filter_regions(), expected_backdrop);
    assert_eq!(retained.blur_regions(), expected_compositor);
}

#[test]
fn text_update_with_visibility_change_recomputes_blur_metadata() {
    let mut root = display_entry_benchmark_tree(8, 12);
    let blur_id = root.children[3].children[6].id;
    root.children[3].children[6]
        .computed_style
        .backdrop_filter
        .blur_radius = 8.0;
    let text_id = root.children[5].children[4].id;
    let dirty_ids = HashSet::from([blur_id, text_id]);
    let mut retained = RetainedDisplayList::default();
    retained.update(&root, 144, 64, false, true);
    assert!(!retained.blur_regions().is_empty());

    root.children[3].children[6]
        .attributes
        .insert(Prop::Hidden, "true".into());
    root.children[5].children[4]
        .attributes
        .insert(Prop::Content, "changed".into());
    retained.update_with_dirty_nodes(
        &root,
        RenderObjectDirtySummary {
            text: 1,
            ..Default::default()
        },
        &dirty_ids,
        144,
        64,
        false,
        true,
    );

    assert!(retained.blur_regions().is_empty());
}

#[test]
fn blur_metadata_reuse_rejects_every_sensitive_dirty_category() {
    assert!(dirty_summary_preserves_blur_metadata(
        RenderObjectDirtySummary {
            text: 1,
            accessibility: 1,
            ..Default::default()
        }
    ));
    for dirty in [
        RenderObjectDirtySummary {
            inserted: 1,
            ..Default::default()
        },
        RenderObjectDirtySummary {
            removed: 1,
            ..Default::default()
        },
        RenderObjectDirtySummary {
            reordered: 1,
            ..Default::default()
        },
        RenderObjectDirtySummary {
            transform: 1,
            ..Default::default()
        },
        RenderObjectDirtySummary {
            clip: 1,
            ..Default::default()
        },
        RenderObjectDirtySummary {
            opacity: 1,
            ..Default::default()
        },
        RenderObjectDirtySummary {
            scroll: 1,
            ..Default::default()
        },
        RenderObjectDirtySummary {
            geometry: 1,
            ..Default::default()
        },
        RenderObjectDirtySummary {
            material: 1,
            ..Default::default()
        },
        RenderObjectDirtySummary {
            primitive: 1,
            ..Default::default()
        },
    ] {
        assert!(!dirty_summary_preserves_blur_metadata(dirty));
    }
}

#[test]
fn broad_motion_preserves_material_runs_and_refreshes_the_next_sparse_viewport() {
    let mut root = display_entry_benchmark_tree(10, 4);
    root.children[3].computed_style.overflow_y = Overflow::Hidden;
    root.children[3].scroll_metrics = Some(mesh_core_elements::WidgetScrollMetrics {
        max_y: 30.0,
        ..Default::default()
    });
    let mut list = RetainedDisplayList::default();
    list.update(&root, 100, 120, false, true);
    let mut dirty = HashSet::new();
    for row in &mut root.children {
        row.layout.y += 12.0;
        dirty.insert(row.id);
        for child in &mut row.children {
            child.layout.y += 12.0;
            dirty.insert(child.id);
        }
    }
    let summary = RenderObjectDirtySummary {
        geometry: dirty.len(),
        clip: dirty.len(),
        ..Default::default()
    };
    list.update_with_dirty_nodes(&root, summary, &dirty, 100, 120, false, true);
    assert_eq!(list.batch_index.rebuilds, 1);
    let mut fresh = RetainedDisplayList::default();
    fresh.update(&root, 100, 120, false, true);
    assert_eq!(list.entries, fresh.entries);
    let below = HashSet::from([root.children[3].children[2].id]);
    let mut next = HashMap::new();
    assert!(
        list.batch_index
            .collect_dirty_entries(&root, &below, &mut next)
    );
    assert!(!next.is_empty());
    for (key, entry) in next {
        assert_eq!(fresh.entries.get(&key), Some(&entry));
    }

    root.children[1].computed_style.background_color.r += 1;
    list.update_with_dirty_nodes(&root, summary, &dirty, 100, 120, false, true);
    assert_eq!(list.batch_index.rebuilds, 2);
    root.children.swap(0, 1);
    list.update_with_dirty_nodes(&root, summary, &dirty, 100, 120, false, true);
    assert_eq!(list.batch_index.rebuilds, 3);
    assert_eq!(
        list.batch_index.node_path(root.children[0].id),
        Some(&[0][..])
    );
}

/// Batch metrics are a property of the whole ordered primitive stream, so the
/// retained segment-tree index has to agree with a straight scan of that stream
/// on every frame — including the sparse frames where the index is patched
/// rather than rebuilt and most nodes are never visited.
#[test]
fn patched_batch_index_matches_a_full_ordered_scan() {
    fn scanned_metrics(root: &WidgetNode) -> DisplayListMetrics {
        let mut ordered = Vec::new();
        let mut discard = HashMap::new();
        collect_display_entries(root, 0.0, 0.0, Some(&mut ordered), None, &mut discard);
        compute_batch_metrics(&ordered)
    }

    let mut root = node(1, "column", 0.0, 0.0, 200.0, 200.0);
    for index in 0..12u64 {
        let mut child = node(index + 2, "box", 0.0, index as f32 * 16.0, 40.0, 16.0);
        // Alternating materials so the stream contains real runs and real
        // material-change barriers rather than one uniform batch.
        child.computed_style.background_color.r = (index % 3) as u8 * 40;
        root.children.push(child);
    }
    let mut text = node(100, "text", 0.0, 192.0, 60.0, 16.0);
    text.attributes.insert(Prop::Content, "label".into());
    root.children.push(text);

    let mut list = RetainedDisplayList::default();
    let initial = list.update(&root, 200, 220, false, true);
    assert_eq!(initial.batch_count, scanned_metrics(&root).batch_count);

    // Repaint-only changes to a few nodes: exactly the shape that takes the
    // sparse patch path.
    for (generation, dirty_id) in [(1u64, 4u64), (2, 5), (3, 4), (4, 9)] {
        let child = root
            .children
            .iter_mut()
            .find(|child| child.id == dirty_id)
            .expect("dirty child exists");
        child.computed_style.background_color.r =
            child.computed_style.background_color.r.wrapping_add(40);

        let metrics = list.update_for_retained_generation(
            &root,
            generation,
            RenderObjectDirtySummary {
                material: 1,
                ..Default::default()
            },
            &HashSet::from([dirty_id]),
            200,
            220,
            false,
            true,
        );

        let expected = scanned_metrics(&root);
        assert_eq!(
            (
                metrics.batch_count,
                metrics.batched_primitives,
                metrics.barrier_count,
                metrics.barriers,
            ),
            (
                expected.batch_count,
                expected.batched_primitives,
                expected.barrier_count,
                expected.barriers,
            ),
            "patched batch metrics diverged from the ordered scan after node {dirty_id} changed"
        );
    }
}

/// The ordered walk visits every node and every primitive slot to rebuild the
/// batch stream, whatever the dirty set looks like. The retained index descends
/// to the dirty nodes by their recorded paths and repairs `O(log n)` summaries.
#[test]
#[ignore = "release-only sparse batch-metrics microbenchmark"]
fn sparse_batch_metrics_beat_the_ordered_walk() {
    let tree = display_entry_benchmark_tree(120, 20);
    let dirty: HashSet<NodeId> = HashSet::from([3, 4, 5, 6]);
    let iterations = 2_000;

    let mut entries = HashMap::new();
    collect_display_entries(&tree, 0.0, 0.0, None, None, &mut entries);
    let mut index = super::super::batch_index::BatchIndex::default();
    index.rebuild(&tree, 0.0, 0.0, &entries);

    let walk_start = std::time::Instant::now();
    let mut walked = DisplayListMetrics::default();
    for _ in 0..iterations {
        let mut ordered = Vec::new();
        let mut next = HashMap::new();
        collect_display_entries(&tree, 0.0, 0.0, Some(&mut ordered), Some(&dirty), &mut next);
        walked = compute_batch_metrics(&ordered);
        std::hint::black_box(next.len());
    }
    let walk_elapsed = walk_start.elapsed();

    let index_start = std::time::Instant::now();
    let mut patched = DisplayListMetrics::default();
    for _ in 0..iterations {
        let mut next = HashMap::new();
        assert!(index.collect_dirty_entries(&tree, &dirty, &mut next));
        assert!(index.patch(&dirty, &entries));
        patched = index.metrics();
        std::hint::black_box(next.len());
    }
    let index_elapsed = index_start.elapsed();

    assert_eq!(walked.batch_count, patched.batch_count);
    assert_eq!(walked.batched_primitives, patched.batched_primitives);
    assert_eq!(walked.barrier_count, patched.barrier_count);
    println!(
        "batch metrics for {} dirty nodes of {}, {iterations} iterations: ordered walk {:?}, \
         retained index {:?}, ratio {:.1}x",
        dirty.len(),
        entries.len(),
        walk_elapsed,
        index_elapsed,
        walk_elapsed.as_secs_f64() / index_elapsed.as_secs_f64(),
    );
    assert!(
        index_elapsed * 4 < walk_elapsed,
        "patching a handful of nodes must beat the whole ordered walk by a wide margin"
    );
}

#[test]
fn exported_visual_damage_uses_ancestor_transform_and_scroll() {
    let mut root = node(1, "box", 0.0, 0.0, 200.0, 200.0);
    root.computed_style.transform.translate_x = 30.0;
    let mut scroller = node(2, "scroll", 10.0, 10.0, 80.0, 60.0);
    scroller.computed_style.overflow_y = Overflow::Scroll;
    scroller.scroll_metrics = Some(mesh_core_elements::WidgetScrollMetrics {
        y: 20.0,
        max_y: 100.0,
        content_height: 160.0,
        ..Default::default()
    });
    scroller
        .children
        .push(node(3, "box", 15.0, 40.0, 20.0, 10.0));
    root.children.push(scroller);
    let mut objects = crate::RenderObjectTree::default();
    objects.update(&root);
    let mut list = RetainedDisplayList::default();
    list.update(&root, 300, 300, false, true);
    let surface = DamageRect {
        x: 0,
        y: 0,
        width: 300,
        height: 300,
    };
    assert_eq!(
        list.visual_damage_rects(surface)[&3],
        DamageRect {
            x: 45,
            y: 20,
            width: 20,
            height: 10
        }
    );
    root.children[0].scroll_metrics.as_mut().unwrap().y = 25.0;
    let dirty = objects.update(&root);
    list.update_with_dirty_nodes(
        &root,
        dirty,
        objects.dirty_node_ids(),
        300,
        300,
        false,
        true,
    );
    assert_eq!(
        list.visual_damage_rects(surface)[&3],
        DamageRect {
            x: 45,
            y: 15,
            width: 20,
            height: 10
        }
    );
}

#[test]
fn css_profile_later_shadow_participates_in_damage_selection() {
    let mut root = node(1, "box", 20.0, 20.0, 20.0, 20.0);
    root.computed_style.additional_box_shadows = vec![BoxShadow {
        offset_x: 20.0,
        color: Color::BLACK,
        ..BoxShadow::NONE
    }];
    let mut list = RetainedDisplayList::default();
    list.update(&root, 80, 80, false, true);
    let selected = list.select_paint_commands(
        Some(DamageRect {
            x: 54,
            y: 24,
            width: 2,
            height: 2,
        }),
        DisplayListRepaintPolicy::MinimalDamage,
    );
    assert!(selected.iter().any(|command| command.node.id == 1));
}

/// A promoted popup's display list can miss a retained-tree generation while
/// its parent paints. The tree's dirty set covers only its latest generation,
/// so the next update must not patch from it: a text edit made in the
/// skipped generation still produces damage.
#[test]
fn skipped_retained_generations_do_not_trust_the_latest_dirty_set() {
    let _resources = crate::resource_state_test_lock();
    let tree = |content: &str| {
        let mut root = node(1, "box", 0.0, 0.0, 100.0, 40.0);
        let mut text = node(2, "text", 0.0, 0.0, 40.0, 10.0);
        text.attributes.insert(Prop::Content, content.into());
        root.children.push(text);
        root.children.push(node(3, "box", 60.0, 0.0, 10.0, 10.0));
        root
    };
    let mut list = RetainedDisplayList::default();
    list.update_for_retained_generation(
        &tree("a"),
        1,
        RenderObjectDirtySummary {
            inserted: 3,
            ..Default::default()
        },
        &HashSet::from([1, 2, 3]),
        100,
        40,
        false,
        true,
    );

    // Generation 2 edited the text; this list only sees generation 3, whose
    // dirty set names the unrelated box alone.
    let mut next = tree("ab");
    next.children[1].computed_style.background_color = Color {
        r: 200,
        g: 0,
        b: 0,
        a: 255,
    };
    list.update_for_retained_generation(
        &next,
        3,
        RenderObjectDirtySummary {
            material: 1,
            ..Default::default()
        },
        &HashSet::from([3]),
        100,
        40,
        false,
        true,
    );

    let text_rect = DamageRect {
        x: 0,
        y: 0,
        width: 40,
        height: 10,
    };
    assert!(
        list.damage_rects()
            .iter()
            .any(|rect| rect.intersects(text_rect)),
        "{:?}",
        list.damage_rects()
    );
}

/// A transform change re-collects only the subtrees it moves, and must leave
/// the same entries, batches and damage as collecting the whole tree.
#[test]
fn moving_subtrees_matches_a_full_collection() {
    fn at(root: &mut WidgetNode, row: usize, cell: Option<usize>) -> &mut WidgetNode {
        let row = &mut root.children[row];
        match cell {
            Some(cell) => &mut row.children[cell],
            None => row,
        }
    }
    let mut root = display_entry_benchmark_tree(12, 6);
    root.children[3].children[1].computed_style.position =
        mesh_core_elements::style::Position::Fixed;
    let (width, height) = (root.layout.width as u32, root.layout.height as u32);
    let mut list = RetainedDisplayList::default();
    list.update(&root, width, height, false, true);

    // (row, cell, translate, scale, rotation); two targets in one frame share a
    // parent chain in the fourth step.
    let steps: &[&[(usize, Option<usize>, f32, f32, f32)]] = &[
        &[(2, Some(1), 6.0, 1.0, 0.0)],
        &[(2, Some(1), 6.0, 0.9, 0.2)],
        &[(3, None, -4.0, 1.1, 0.0)],
        &[(3, None, 2.0, 1.0, 0.0), (3, Some(2), 3.0, 0.8, 0.0)],
        &[(2, Some(1), 0.0, 1.0, 0.0), (5, Some(0), 9.0, 1.0, 0.1)],
    ];
    for (step, targets) in steps.iter().enumerate() {
        let previous = root.clone();
        let mut dirty = std::collections::HashSet::new();
        for &(row, cell, translate, scale, rotation) in *targets {
            let node = at(&mut root, row, cell);
            let transform = &mut node.computed_style.transform;
            transform.translate_x = translate;
            transform.scale_x = scale;
            transform.rotation = rotation;
            dirty.insert(node.id);
        }
        let metrics = list.update_with_dirty_nodes(
            &root,
            RenderObjectDirtySummary {
                transform: dirty.len(),
                ..Default::default()
            },
            &dirty,
            width,
            height,
            false,
            true,
        );
        assert!(
            metrics.entries_rebuilt < 40,
            "step {step}: only moved subtrees change entries"
        );

        let mut full = RetainedDisplayList::default();
        full.update(&previous, width, height, false, true);
        let expected = full.update(&root, width, height, false, true);
        assert_eq!(list.entries, full.entries, "step {step}");
        assert_eq!(metrics.damage_area, expected.damage_area, "step {step}");
        assert_eq!(metrics.batch_count, expected.batch_count, "step {step}");
        assert_eq!(
            metrics.batched_primitives, expected.batched_primitives,
            "step {step}"
        );
        // A paint-only frame afterwards reads the recorded spaces.
        let mut next = std::collections::HashMap::new();
        let below = std::collections::HashSet::from([root.children[3].children[2].id]);
        assert!(list.batch_index.collect_dirty_entries(&root, &below, &mut next));
        assert!(!next.is_empty());
        for (key, entry) in next {
            assert_eq!(full.entries.get(&key), Some(&entry), "step {step}");
        }
    }
}

/// Clipped text somewhere on a surface must not send every animated transform
/// through a rebuild. Only a container that retains the moved content, or
/// starts to, needs one.
#[test]
fn scroll_containers_only_stop_moves_they_retain() {
    fn overflow(node: &mut WidgetNode) {
        node.computed_style.overflow_y = mesh_core_elements::style::Overflow::Hidden;
        node.scroll_metrics = Some(mesh_core_elements::WidgetScrollMetrics {
            max_y: 30.0,
            ..Default::default()
        });
    }
    let mut root = display_entry_benchmark_tree(12, 6);
    overflow(&mut root.children[5]);
    // Rotated content keeps this one from retaining anything.
    overflow(&mut root.children[7]);
    root.children[7].children[0].computed_style.transform.rotation = 0.2;
    root.children[7].children[1].computed_style.transform.rotation = 0.2;
    let (width, height) = (root.layout.width as u32, root.layout.height as u32);
    let mut recorded = RetainedDisplayList::default();
    recorded.update(&root, width, height, false, true);
    let retains = |list: &RetainedDisplayList, node: &WidgetNode| {
        list.batch_index.retains_content(node.id)
    };
    assert!(retains(&recorded, &root.children[5]));
    assert!(!retains(&recorded, &root.children[7]));

    // (row, cell, rotation, whether the index can follow the move)
    for (row, cell, rotation, follows) in [
        (2, Some(1), 0.3, true),
        (5, Some(1), 0.0, false),
        (5, None, 0.0, false),
        (7, Some(0), 0.4, true),
        (7, Some(0), 0.0, false),
        (7, None, 0.0, true),
    ] {
        let mut moved = root.clone();
        let node = match cell {
            Some(cell) => &mut moved.children[row].children[cell],
            None => &mut moved.children[row],
        };
        node.computed_style.transform.translate_x = 3.0;
        if cell.is_some() {
            node.computed_style.transform.rotation = rotation;
        }
        let dirty = std::collections::HashSet::from([node.id]);
        let mut list = RetainedDisplayList::default();
        list.update(&root, width, height, false, true);
        assert_eq!(
            list.batch_index.move_subtrees(&moved, &dirty, 100).is_some(),
            follows,
            "row {row}, cell {cell:?}, rotation {rotation}"
        );

        let mut list = RetainedDisplayList::default();
        list.update(&root, width, height, false, true);
        let metrics = list.update_with_dirty_nodes(
            &moved,
            RenderObjectDirtySummary {
                transform: 1,
                ..Default::default()
            },
            &dirty,
            width,
            height,
            false,
            true,
        );
        let mut full = RetainedDisplayList::default();
        full.update(&root, width, height, false, true);
        let expected = full.update(&moved, width, height, false, true);
        assert_eq!(list.entries, full.entries, "row {row}, cell {cell:?}");
        // Entries of retained content are anchored to its viewport, so a move
        // inside it changes none; the patch damages the viewport instead.
        let damage = if row == 5 { 72 * 8 } else { expected.damage_area };
        assert_eq!(metrics.damage_area, damage, "row {row}, cell {cell:?}");
        assert_eq!(metrics.batch_count, expected.batch_count);
        for row in &moved.children {
            assert_eq!(retains(&list, row), retains(&full, row));
        }
    }
}

/// Content of a promoted popup is hidden on its parent surface. Its changes
/// add no entries there and must not rebuild the parent's index.
#[test]
fn changes_below_a_hidden_node_stay_sparse() {
    let mut root = display_entry_benchmark_tree(12, 6);
    root.children[4].attributes.insert(Prop::Hidden, "true".to_string());
    let (width, height) = (root.layout.width as u32, root.layout.height as u32);
    let mut list = RetainedDisplayList::default();
    list.update(&root, width, height, false, true);
    let before = list.entries.clone();

    let below = std::collections::HashSet::from([root.children[4].children[1].id]);
    let mut next = std::collections::HashMap::new();
    assert!(list.batch_index.collect_dirty_entries(&root, &below, &mut next));
    assert!(next.is_empty());

    root.children[4].children[1].computed_style.transform.translate_x = 5.0;
    let metrics = list.update_with_dirty_nodes(
        &root,
        RenderObjectDirtySummary {
            transform: 1,
            ..Default::default()
        },
        &below,
        width,
        height,
        false,
        true,
    );
    assert_eq!(metrics.damage_area, 0);
    assert_eq!(list.entries, before);

    // Shown again without the row itself being reported: recorded and live
    // visibility disagree, so the caller has to collect the tree.
    root.children[4].attributes.insert(Prop::Hidden, "false".to_string());
    assert!(!list.batch_index.collect_dirty_entries(&root, &below, &mut next));
}

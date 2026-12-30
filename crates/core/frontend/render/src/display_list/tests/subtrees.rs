use super::super::*;
use super::common::*;
use crate::RenderObjectDirtySummary;
use mesh_core_elements::Prop;
use mesh_core_elements::style::{Color, Overflow};
use mesh_core_elements::{NodeId, WidgetNode};

#[test]
fn scroll_scope_reuses_offscreen_content_commands_and_entries() {
    let mut root = node(1, "scroll-area", 4.0, 6.0, 120.0, 80.0);
    root.computed_style.overflow_y = Overflow::Hidden;
    root.scroll_metrics = Some(mesh_core_elements::WidgetScrollMetrics {
        max_y: 720.0,
        content_width: 120.0,
        content_height: 800.0,
        ..Default::default()
    });
    for index in 0..40 {
        root.children.push(node(
            2 + index,
            "text",
            8.0,
            8.0 + index as f32 * 20.0,
            80.0,
            18.0,
        ));
    }
    let mut objects = crate::RenderObjectTree::default();
    objects.update(&root);
    let mut list = RetainedDisplayList::default();
    list.update(&root, 160, 100, true, true);
    let retained = Arc::clone(&list.subtrees[&30].commands);
    let entries = list.entries.clone();
    let original_plan = list.frame_paint_plan().clone();
    let generation = list.generation();
    assert!(list.paint_commands().iter().any(|cmd| cmd.node.id == 30));
    for offset in [20.0, 300.5, 12.25, 0.0] {
        root.scroll_metrics.as_mut().unwrap().y = offset;
        let dirty = objects.update(&root);
        assert_eq!(dirty.scroll, 1);
        assert_eq!(dirty.geometry, 0);
        let work = mesh_core_elements::frame_work::Scope::new(true);
        let metrics = list.update_with_dirty_nodes(
            &root,
            dirty,
            objects.dirty_node_ids(),
            160,
            100,
            false,
            true,
        );
        assert_eq!(work.snapshot()["display_build"], 1);
        drop(work);
        assert!(Arc::ptr_eq(&retained, &list.subtrees[&30].commands));
        assert_eq!(list.entries, entries);
        assert_eq!(metrics.entries_rebuilt, 0);
        assert_eq!(metrics.subtree_commands_rebuilt, 3); // owner + push/pop
        assert!(metrics.damage_area > 0);
        assert_eq!(metrics.full_fallback_count, 0);
        assert_eq!(
            list.frame_paint_plan().scroll_scopes()[0].translation,
            mesh_core_elements::AffineTransform::translation(0.0, -offset)
        );
        assert!(
            list.frame_paint_plan()
                .transforms()
                .iter()
                .filter(|transform| transform.node_id != root.id)
                .all(|transform| transform.scroll_scope == Some(root.id))
        );
    }
    assert!(list.generation() > generation);
    assert_eq!(
        original_plan.scroll_scopes()[0].translation,
        mesh_core_elements::AffineTransform::translation(0.0, 0.0)
    );
}

#[test]
fn a_scrolled_owner_is_not_damaged_by_a_later_sibling_change() {
    let mut root = node(1, "box", 0.0, 0.0, 200.0, 100.0);
    let mut area = node(2, "scroll-area", 0.0, 0.0, 100.0, 100.0);
    area.computed_style.overflow_y = Overflow::Auto;
    area.scroll_metrics = Some(mesh_core_elements::WidgetScrollMetrics {
        max_y: 300.0,
        content_width: 100.0,
        content_height: 400.0,
        ..Default::default()
    });
    area.children.push(node(3, "box", 0.0, 0.0, 80.0, 400.0));
    root.children.push(area);
    root.children.push(node(4, "box", 120.0, 20.0, 40.0, 40.0));

    let mut objects = crate::RenderObjectTree::default();
    objects.update(&root);
    let mut list = RetainedDisplayList::default();
    list.update(&root, 200, 100, true, true);

    root.children[0].scroll_metrics.as_mut().unwrap().y = 60.0;
    let dirty = objects.update(&root);
    assert_eq!(dirty.scroll, 1);
    list.update_with_dirty_nodes(&root, dirty, objects.dirty_node_ids(), 200, 100, false, true);
    let mut fresh = RetainedDisplayList::default();
    fresh.update(&root, 200, 100, true, true);
    assert_eq!(list.entries, fresh.entries);

    root.children[1].computed_style.background_color = Color::WHITE;
    let dirty = objects.update(&root);
    let metrics = list.update_with_dirty_nodes(
        &root,
        dirty,
        objects.dirty_node_ids(),
        200,
        100,
        false,
        true,
    );
    assert!(metrics.damage_area > 0);
    assert!(
        metrics.damage_rect.x >= 100,
        "only the sibling changed: {:?}",
        metrics.damage_rect
    );
}

#[test]
fn a_row_moved_into_a_scroll_viewport_is_replayed() {
    let _resources = crate::resource_state_test_lock();
    let mut root = node(1, "scroll-area", 4.0, 6.0, 120.0, 80.0);
    root.computed_style.overflow_y = Overflow::Hidden;
    root.scroll_metrics = Some(mesh_core_elements::WidgetScrollMetrics {
        max_y: 720.0,
        content_width: 120.0,
        content_height: 800.0,
        ..Default::default()
    });
    for index in 0..40 {
        let mut row = node(2 + index, "box", 8.0, 8.0 + index as f32 * 20.0, 40.0, 18.0);
        row.computed_style.background_color.r = 100 + index as u8;
        root.children.push(row);
    }
    let mut objects = crate::RenderObjectTree::default();
    objects.update(&root);
    let mut list = RetainedDisplayList::default();
    list.update(&root, 160, 100, false, true);
    let engine = crate::FrontendRenderEngine::new();
    let mut partial = crate::PixelBuffer::new(160, 100);
    let repaint = |list: &RetainedDisplayList, buffer: &mut crate::PixelBuffer| {
        for rect in list.damage_rects().to_vec() {
            let selected = list
                .select_paint_commands_for_rects(&[rect], DisplayListRepaintPolicy::MinimalDamage);
            buffer.clear_rect(rect.x, rect.y, rect.width, rect.height, Color::TRANSPARENT);
            engine.render_selected_display_list_for_module(
                &selected,
                buffer,
                1.0,
                Some((rect.x, rect.y, rect.width, rect.height)),
                None,
                None,
            );
        }
    };
    repaint(&list, &mut partial);

    let mut update = |root: &WidgetNode, list: &mut RetainedDisplayList, patched: bool| {
        let dirty = objects.update(root);
        let work = mesh_core_elements::frame_work::Scope::new(true);
        list.update_with_dirty_nodes(root, dirty, objects.dirty_node_ids(), 160, 100, false, true);
        if patched {
            assert_eq!(work.snapshot()["display_build"], 1, "the frame must be patched");
        }
    };
    for (row, scroll) in [(30, None), (35, Some(300.0))] {
        if let Some(scroll) = scroll {
            root.scroll_metrics.as_mut().unwrap().y = scroll;
            update(&root, &mut list, false);
            repaint(&list, &mut partial);
        }
        let item = &mut root.children[row];
        item.layout.x = 60.0;
        item.layout.y = 28.0 + scroll.unwrap_or(0.0);
        update(&root, &mut list, true);
        repaint(&list, &mut partial);

        let mut fresh = crate::PixelBuffer::new(160, 100);
        engine.render_tree(&root, &mut fresh, 1.0);
        assert!(partial.data() == fresh.data(), "row {row}, scroll {scroll:?}");
    }
}

#[test]
fn full_surface_replay_skips_content_outside_the_scrolled_viewport() {
    let mut root = node(1, "scroll-area", 4.0, 6.0, 120.0, 80.0);
    root.computed_style.overflow_y = Overflow::Hidden;
    root.scroll_metrics = Some(mesh_core_elements::WidgetScrollMetrics {
        max_y: 720.0,
        content_width: 120.0,
        content_height: 800.0,
        ..Default::default()
    });
    for index in 0..40 {
        let mut row = node(
            2 + index,
            "text",
            8.0,
            8.0 + index as f32 * 20.0,
            80.0,
            18.0,
        );
        if index % 3 == 0 {
            row.computed_style.opacity = 0.6;
        }
        root.children.push(row);
    }
    let mut list = RetainedDisplayList::default();
    list.update(&root, 160, 100, true, true);
    let mut objects = crate::RenderObjectTree::default();
    objects.update(&root);
    for offset in [0.0_f32, 300.5, 720.0, 5.0] {
        root.scroll_metrics.as_mut().unwrap().y = offset;
        let dirty = objects.update(&root);
        list.update_with_dirty_nodes(
            &root,
            dirty,
            objects.dirty_node_ids(),
            160,
            100,
            false,
            true,
        );
        let selected = list.select_paint_commands(
            Some(DamageRect {
                x: 0,
                y: 0,
                width: 160,
                height: 100,
            }),
            DisplayListRepaintPolicy::FullSurface,
        );
        let kinds: Vec<_> = selected
            .iter_with_kinds()
            .map(|(c, k)| (c.node.id, k))
            .collect();
        assert!(
            kinds.len() < 20,
            "{} of {} commands replayed at {offset}",
            kinds.len(),
            list.paint_commands().len()
        );
        for kind in [
            DisplayPaintCommandKind::PushScrollContent,
            DisplayPaintCommandKind::PopScrollContent,
        ] {
            assert!(
                kinds.iter().any(|(_, k)| *k == kind),
                "{kind:?} at {offset}"
            );
        }
        let mut depth = 0;
        for &(_, kind) in &kinds {
            match kind {
                DisplayPaintCommandKind::PushCompositingLayer => depth += 1,
                DisplayPaintCommandKind::PopCompositingLayer => depth -= 1,
                _ => {}
            }
            assert!(depth >= 0, "compositing replay at {offset}");
        }
        assert_eq!(depth, 0, "compositing replay at {offset}");
        for index in 0..40_u64 {
            let top = 8.0 + index as f32 * 20.0 - offset;
            let visible = top + 18.0 > 6.0 && top < 86.0;
            let id = (2 + index) as NodeId;
            if visible {
                assert!(
                    kinds.iter().any(|(node, _)| *node == id),
                    "row {index} is on screen at {offset}"
                );
            }
        }
    }
}

#[test]
fn sparse_entry_patch_matches_full_collection_for_material_updates() {
    let mut root = node(1, "row", 0.0, 0.0, 120.0, 40.0);
    let unchanged = node(2, "box", 0.0, 0.0, 50.0, 20.0);
    let changed = node(3, "box", 50.0, 0.0, 50.0, 20.0);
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

    root.children[1].computed_style.background_color = Color {
        r: 220,
        g: 40,
        b: 30,
        a: 255,
    };
    let full_metrics = full.update(&root, 120, 40, false, true);
    let sparse_metrics = sparse.update_with_dirty_nodes(
        &root,
        RenderObjectDirtySummary {
            material: 1,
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
    assert_eq!(
        command_debugs(sparse.paint_commands(), &[1, 2, 3]),
        command_debugs(full.paint_commands(), &[1, 2, 3])
    );
}

#[test]
fn display_list_reuses_unrelated_subtrees_for_transform_updates() {
    let mut root = node(1, "row", 0.0, 0.0, 120.0, 40.0);
    let mut left = node(2, "box", 0.0, 0.0, 40.0, 40.0);
    left.children.push(node(3, "text", 4.0, 4.0, 20.0, 12.0));
    let mut right = node(4, "box", 60.0, 0.0, 40.0, 40.0);
    right.children.push(node(5, "text", 4.0, 4.0, 20.0, 12.0));
    root.children.push(left);
    root.children.push(right);

    let mut list = RetainedDisplayList::default();
    list.update(&root, 120, 40, false, true);
    let before = list.paint_commands().to_vec();

    root.children[0].computed_style.transform.translate_x = 12.0;
    let metrics = list.update_with_dirty_nodes(
        &root,
        RenderObjectDirtySummary {
            transform: 1,
            ..Default::default()
        },
        &HashSet::from([2]),
        120,
        40,
        false,
        true,
    );
    let after = list.paint_commands().to_vec();

    let right_before = command_debugs(&before, &[4, 5]);
    let right_after = command_debugs(&after, &[4, 5]);
    assert_eq!(right_before, right_after);
    assert!(metrics.subtree_segments_reused > 0);
    assert!(metrics.subtree_segments_rebuilt > 0);
    assert_eq!(metrics.full_fallback_count, 0);
}

#[test]
fn alternating_changes_after_subtree_reuse_match_fresh_display_list() {
    let mut root = node(1, "row", 0.0, 0.0, 160.0, 60.0);
    for (parent, first, x) in [(2, 3, 0.0), (5, 6, 80.0)] {
        let mut panel = node(parent, "box", x, 0.0, 70.0, 60.0);
        panel
            .children
            .push(node(first, "box", 0.0, 0.0, 30.0, 30.0));
        panel
            .children
            .push(node(first + 1, "box", 35.0, 0.0, 30.0, 30.0));
        root.children.push(panel);
    }
    let mut retained = RetainedDisplayList::default();
    retained.update(&root, 160, 60, false, true);
    for branch in [0, 1, 0, 1] {
        let parent = &mut root.children[branch];
        parent.computed_style.transform.translate_x += 1.0;
        let dirty_id = parent.id;
        retained.update_with_dirty_nodes(
            &root,
            RenderObjectDirtySummary {
                transform: 1,
                ..Default::default()
            },
            &HashSet::from([dirty_id]),
            160,
            60,
            false,
            true,
        );
        let mut fresh = RetainedDisplayList::default();
        fresh.update(&root, 160, 60, false, true);
        assert_eq!(
            command_debugs(retained.paint_commands(), &[1, 2, 3, 4, 5, 6, 7]),
            command_debugs(fresh.paint_commands(), &[1, 2, 3, 4, 5, 6, 7]),
            "branch {branch}"
        );
    }
}

#[test]
fn subtree_generation_ignores_unrelated_surface_paint_changes() {
    let mut root = node(1, "row", 0.0, 0.0, 120.0, 40.0);
    let mut sibling = node(2, "box", 0.0, 0.0, 40.0, 40.0);
    sibling.children.push(node(3, "text", 4.0, 4.0, 20.0, 12.0));
    let mut popup = node(4, "popover", 60.0, 0.0, 40.0, 40.0);
    popup.children.push(node(5, "text", 4.0, 4.0, 20.0, 12.0));
    root.children.push(sibling);
    root.children.push(popup);

    let mut list = RetainedDisplayList::default();
    list.update(&root, 120, 40, false, true);
    let initial_root = list.generation();
    let initial_popup = list.subtree_generation(4).expect("popup subtree");

    root.children[0].computed_style.background_color.r = 99;
    list.update_with_dirty_nodes(
        &root,
        RenderObjectDirtySummary {
            material: 1,
            ..Default::default()
        },
        &HashSet::from([2]),
        120,
        40,
        false,
        true,
    );

    assert!(list.generation() > initial_root);
    assert_eq!(list.subtree_generation(4), Some(initial_popup));

    root.children[1].children[0]
        .computed_style
        .background_color
        .g = 77;
    list.update_with_dirty_nodes(
        &root,
        RenderObjectDirtySummary {
            material: 1,
            ..Default::default()
        },
        &HashSet::from([5]),
        120,
        40,
        false,
        true,
    );

    assert!(list.subtree_generation(4).expect("popup subtree") > initial_popup);
    assert_eq!(list.subtree_generation(999), None);
}

#[test]
fn target_local_display_list_matches_transient_child_popup_pixels() {
    let popup = child_popup_benchmark_tree(4, 6);
    let offset_x = -popup.layout.x + 7.0;
    let offset_y = -popup.layout.y + 5.0;
    let mut transient = crate::PixelBuffer::new(214, 132);
    let mut retained = crate::PixelBuffer::new(214, 132);

    crate::paint_frontend_tree_at_for_module(
        &popup,
        &mut transient,
        1.0,
        offset_x,
        offset_y,
        None,
        None,
    );
    let mut display_list = RetainedDisplayList::default();
    display_list.update_at(&popup, offset_x, offset_y, 214, 132, false, false);
    crate::paint_display_list_for_module_with_profiling_metrics(
        display_list.paint_commands(),
        &mut retained,
        1.0,
        None,
        None,
        None,
        None,
    );

    assert_eq!(retained.data(), transient.data());
}

#[test]
fn dirty_ancestor_collection_preserves_ancestors_for_sparse_dirty_nodes() {
    let mut root = node(1, "row", 0.0, 0.0, 120.0, 40.0);
    let mut left = node(2, "box", 0.0, 0.0, 40.0, 40.0);
    left.children.push(node(3, "text", 4.0, 4.0, 20.0, 12.0));
    let mut right = node(4, "box", 60.0, 0.0, 40.0, 40.0);
    right.children.push(node(5, "text", 4.0, 4.0, 20.0, 12.0));
    root.children.push(left);
    root.children.push(right);

    let ancestors = collect_dirty_ancestor_ids(&root, &HashSet::from([3]));

    assert_eq!(ancestors, HashSet::from([1, 2]));
}

#[test]
fn display_list_unchanged_tree_skips_flat_command_rebuild() {
    let root = display_entry_benchmark_tree(8, 8);
    let mut list = RetainedDisplayList::default();
    let first = list.update(&root, 800, 400, false, true);
    let initial_commands = format!("{:?}", list.paint_commands());

    let second = list.update(&root, 800, 400, false, true);

    assert!(first.subtree_commands_rebuilt > 0);
    assert_eq!(second.entries_rebuilt, 0);
    assert_eq!(second.entries_reused, first.entries_total);
    assert_eq!(second.subtree_segments_rebuilt, 0);
    assert_eq!(second.subtree_commands_rebuilt, 0);
    assert_eq!(second.damage_area, 0);
    assert_eq!(format!("{:?}", list.paint_commands()), initial_commands);
}

#[test]
fn display_list_reuses_unrelated_subtrees_for_scroll_updates() {
    let mut root = node(1, "row", 0.0, 0.0, 120.0, 40.0);
    let mut left = node(2, "box", 0.0, 0.0, 40.0, 40.0);
    left.computed_style.overflow_x = Overflow::Hidden;
    left.scroll_metrics.get_or_insert_default().x = 0.0;
    left.children.push(node(3, "text", 30.0, 4.0, 20.0, 12.0));
    let mut right = node(4, "box", 60.0, 0.0, 40.0, 40.0);
    right.children.push(node(5, "text", 4.0, 4.0, 20.0, 12.0));
    root.children.push(left);
    root.children.push(right);

    let mut list = RetainedDisplayList::default();
    list.update(&root, 120, 40, false, true);
    let before = list.paint_commands().to_vec();

    root.children[0].scroll_metrics.get_or_insert_default().x = 18.0;
    let metrics = list.update_with_dirty_nodes(
        &root,
        RenderObjectDirtySummary {
            geometry: 1,
            ..Default::default()
        },
        &HashSet::from([2]),
        120,
        40,
        false,
        true,
    );
    let after = list.paint_commands().to_vec();

    let right_before = command_debugs(&before, &[4, 5]);
    let right_after = command_debugs(&after, &[4, 5]);
    assert_eq!(right_before, right_after);
    assert!(metrics.subtree_segments_reused > 0);
    assert!(metrics.subtree_commands_rebuilt > 0);
}

#[test]
fn display_list_reuses_clean_descendants_for_paint_only_dirty_parent() {
    let mut root = node(1, "row", 0.0, 0.0, 160.0, 40.0);
    let mut panel = node(2, "box", 0.0, 0.0, 120.0, 40.0);
    panel.children.push(node(3, "text", 4.0, 4.0, 20.0, 12.0));
    panel.children.push(node(4, "text", 30.0, 4.0, 20.0, 12.0));
    root.children.push(panel);

    let mut list = RetainedDisplayList::default();
    list.update(&root, 160, 40, false, true);
    let before = list.paint_commands().to_vec();

    root.children[0].computed_style.background_color = Color::from_hex("#336699").unwrap();
    let metrics = list.update_with_dirty_nodes(
        &root,
        RenderObjectDirtySummary {
            material: 1,
            ..Default::default()
        },
        &HashSet::from([2]),
        160,
        40,
        false,
        true,
    );
    let after = list.paint_commands().to_vec();

    assert_eq!(
        command_debugs(&before, &[3, 4]),
        command_debugs(&after, &[3, 4])
    );
    assert!(
        metrics.subtree_segments_reused >= 2,
        "paint-only dirty parent should reuse clean child subtrees: {metrics:?}"
    );
    assert_eq!(
        metrics.subtree_commands_rebuilt, 1,
        "only the dirty parent should replace its command"
    );
}

#[test]
fn hiding_a_node_removes_its_commands_from_a_retained_list() {
    let mut root = node(1, "row", 0.0, 0.0, 160.0, 40.0);
    let mut panel = node(2, "box", 0.0, 0.0, 120.0, 40.0);
    panel.children.push(node(3, "text", 4.0, 4.0, 20.0, 12.0));
    root.children.push(panel);
    root.children.push(node(4, "box", 130.0, 0.0, 20.0, 40.0));
    let mut objects = crate::RenderObjectTree::default();
    let mut list = RetainedDisplayList::default();
    let mut step = |root: &WidgetNode| {
        let summary = objects.update(root);
        list.update_with_dirty_nodes(
            root,
            summary,
            objects.dirty_node_ids(),
            160,
            40,
            false,
            true,
        );
        list.paint_commands()
            .iter()
            .map(|command| command.node.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(step(&root), [1, 2, 3, 4]);
    root.children[0].attributes.insert(Prop::Hidden, "true".into());
    root.children[1].computed_style.background_color = Color::from_hex("#336699").unwrap();
    assert_eq!(step(&root), [1, 4]);
}

#[test]
fn display_list_rebuilds_descendants_only_when_a_moved_parent_defines_their_space() {
    for scaled in [false, true] {
        let mut root = node(1, "row", 0.0, 0.0, 160.0, 40.0);
        let mut panel = node(2, "box", 0.0, 0.0, 120.0, 40.0);
        if scaled {
            panel.computed_style.transform.scale_x = 1.5;
        }
        panel.children.push(node(3, "text", 4.0, 4.0, 20.0, 12.0));
        panel.children.push(node(4, "text", 30.0, 4.0, 20.0, 12.0));
        root.children.push(panel);

        let mut list = RetainedDisplayList::default();
        list.update(&root, 160, 40, false, true);

        root.children[0].layout.x = 8.0;
        root.children[0].layout.width = 112.0;
        let metrics = list.update_with_dirty_nodes(
            &root,
            RenderObjectDirtySummary {
                geometry: 1,
                ..Default::default()
            },
            &HashSet::from([2]),
            160,
            40,
            false,
            true,
        );

        // Absolute layout keeps unscaled children in their parent's parent
        // space; a scale pivots on the parent's box and moves them.
        assert_eq!(
            metrics.subtree_commands_rebuilt,
            if scaled { 4 } else { 1 },
            "scaled: {scaled}"
        );
        let mut full = RetainedDisplayList::default();
        full.update(&root, 160, 40, false, true);
        assert_eq!(
            format!("{:?}", list.paint_commands()),
            format!("{:?}", full.paint_commands()),
            "scaled: {scaled}"
        );
        assert_eq!(list.command_spans, full.command_spans, "scaled: {scaled}");
    }
}

#[test]
fn display_list_reuses_unrelated_subtrees_for_local_reorder_updates() {
    let mut root = node(1, "row", 0.0, 0.0, 160.0, 40.0);
    let mut left = node(2, "row", 0.0, 0.0, 80.0, 40.0);
    let mut left_first = node(3, "box", 0.0, 0.0, 20.0, 20.0);
    left_first.computed_style.z_index = 0;
    let mut left_second = node(4, "box", 20.0, 0.0, 20.0, 20.0);
    left_second.computed_style.z_index = 1;
    left.children.push(left_first);
    left.children.push(left_second);
    let mut right = node(5, "box", 100.0, 0.0, 40.0, 40.0);
    right.children.push(node(6, "text", 4.0, 4.0, 20.0, 12.0));
    root.children.push(left);
    root.children.push(right);

    let mut list = RetainedDisplayList::default();
    list.update(&root, 160, 40, false, true);
    let before = list.paint_commands().to_vec();

    root.children[0].children.swap(0, 1);
    let metrics = list.update_with_dirty_nodes(
        &root,
        RenderObjectDirtySummary {
            reordered: 1,
            ..Default::default()
        },
        &HashSet::from([2]),
        160,
        40,
        false,
        true,
    );
    let after = list.paint_commands().to_vec();

    let right_before = command_debugs(&before, &[5, 6]);
    let right_after = command_debugs(&after, &[5, 6]);
    assert_eq!(right_before, right_after);
    assert!(metrics.subtree_segments_reused > 0);
    assert_eq!(metrics.full_fallback_count, 0);
}

/// The early-exit pre-clip must answer exactly what the full union walk did:
/// preclip only when the union of every visible node's visual bounds exists
/// and misses the clip.
#[test]
fn early_exit_preclip_matches_the_full_subtree_union() {
    use super::super::build::{should_preclip_child_subtree, subtree_bounds_at};

    let clip = DisplayListClip {
        x: 0,
        y: 40,
        width: 100,
        height: 20,
    };
    let reference = |child: &WidgetNode| {
        subtree_bounds_at(child, 0.0, 0.0).is_some_and(|bounds| !bounds.intersects_clip(clip))
    };

    // Layout is in surface coordinates. Entirely below the clip, with
    // descendants.
    let mut below = node(10, "column", 0.0, 80.0, 100.0, 20.0);
    below.children.push(node(11, "box", 0.0, 85.0, 50.0, 10.0));
    // Own box inside the clip.
    let inside = node(20, "box", 0.0, 45.0, 100.0, 10.0);
    // An empty own box whose descendants straddle the band: neither paints in
    // it, but their union does, so the walk must not prune it.
    let mut straddle = node(30, "column", 0.0, 0.0, 0.0, 0.0);
    straddle
        .children
        .push(node(31, "box", 0.0, 10.0, 50.0, 10.0));
    straddle
        .children
        .push(node(32, "box", 0.0, 80.0, 50.0, 10.0));
    // Own box above the clip, a deep descendant inside it.
    let mut deep = node(40, "column", 0.0, 0.0, 100.0, 10.0);
    let mut middle = node(41, "column", 0.0, 0.0, 100.0, 10.0);
    middle.children.push(node(42, "box", 0.0, 45.0, 10.0, 10.0));
    deep.children.push(middle);
    // A shadow reaching into the clip from outside.
    let mut shadowed = node(50, "box", 0.0, 20.0, 100.0, 10.0);
    shadowed.computed_style.box_shadow.blur_radius = 6.0;
    shadowed.computed_style.box_shadow.color = Color {
        r: 0,
        g: 0,
        b: 0,
        a: 128,
    };
    // Nothing visible at all.
    let empty = node(60, "box", 0.0, 0.0, 0.0, 0.0);

    for (child, expected) in [
        (&below, true),
        (&inside, false),
        (&straddle, false),
        (&deep, false),
        (&shadowed, false),
        (&empty, false),
    ] {
        assert_eq!(
            reference(child),
            expected,
            "reference for node {}",
            child.id
        );
        assert_eq!(
            should_preclip_child_subtree(child, 0.0, 0.0, clip),
            expected,
            "early-exit pre-clip for node {}",
            child.id
        );
    }
}

// cargo test -p mesh-core-render --release -- label_resize_scroll_viewport_damage_profile --ignored --nocapture
#[test]
#[ignore = "release-only scroll-viewport damage profile"]
fn label_resize_scroll_viewport_damage_profile() {
    // A settings-shaped surface: sidebar, page, and preview scroll areas,
    // plus a status label outside all three whose width changes every frame.
    fn scroll_area(id: NodeId, x: f32, width: f32) -> WidgetNode {
        let mut area = node(id, "scroll-area", x, 0.0, width, 440.0);
        area.computed_style.overflow_y = Overflow::Hidden;
        area.scroll_metrics = Some(mesh_core_elements::WidgetScrollMetrics {
            max_y: 1160.0,
            content_width: width,
            content_height: 1600.0,
            ..Default::default()
        });
        for index in 0..80 {
            area.children.push(node(
                id * 1000 + index,
                "text",
                8.0,
                8.0 + index as f32 * 20.0,
                width - 16.0,
                18.0,
            ));
        }
        area
    }
    let mut root = node(1, "row", 0.0, 0.0, 960.0, 480.0);
    root.children.push(scroll_area(2, 0.0, 240.0));
    root.children.push(scroll_area(3, 240.0, 480.0));
    root.children.push(scroll_area(4, 720.0, 240.0));
    let mut label = node(5, "text", 8.0, 448.0, 120.0, 24.0);
    label.attributes.insert(Prop::Content, "status".into());
    root.children.push(label);

    let mut objects = crate::RenderObjectTree::default();
    objects.update(&root);
    let mut list = RetainedDisplayList::default();
    list.update(&root, 960, 480, true, true);
    let frames = 200u64;
    let mut damaged = 0u64;
    let started = std::time::Instant::now();
    for frame in 0..frames {
        root.children[3].layout.width = 121.0 + (frame % 40) as f32;
        let dirty = objects.update(&root);
        assert!(dirty.geometry > 0);
        list.update_with_dirty_nodes(
            &root,
            dirty,
            objects.dirty_node_ids(),
            960,
            480,
            false,
            true,
        );
        damaged += list
            .damage_rects()
            .iter()
            .map(|rect| rect.area())
            .sum::<u64>();
    }
    let elapsed = started.elapsed();
    let per_frame = damaged as f64 / frames as f64;
    eprintln!(
        "{frames} label-resize frames: {per_frame:.0} damaged px/frame ({:.1}% of 960x480); update {elapsed:?}",
        per_frame / (960.0 * 480.0) * 100.0
    );
    let percent = per_frame / (960.0 * 480.0) * 100.0;
    println!("MESH_PERF metric=label_resize_viewport_damage_percent value={percent:.6}");
    assert!(
        percent < 2.0,
        "a label resize must not damage unrelated scroll viewports"
    );
}

#[test]
fn scroll_shift_plans_only_scopes_over_a_uniform_backdrop() {
    fn scene(beneath: Option<mesh_core_elements::style::BackgroundPaint>) -> WidgetNode {
        let mut root = node(1, "box", 0.0, 0.0, 200.0, 160.0);
        if let Some(paint) = beneath {
            root.computed_style.background_paint = paint;
        }
        let mut area = node(2, "scroll-area", 20.0, 20.0, 120.0, 100.0);
        area.computed_style.background_color = Color::TRANSPARENT;
        area.computed_style.overflow_y = Overflow::Hidden;
        area.scroll_metrics = Some(mesh_core_elements::WidgetScrollMetrics {
            max_y: 300.0,
            content_width: 120.0,
            content_height: 400.0,
            ..Default::default()
        });
        for index in 0..20 {
            area.children.push(node(
                10 + index,
                "box",
                24.0,
                24.0 + index as f32 * 20.0,
                100.0,
                16.0,
            ));
        }
        root.children.push(area);
        root
    }
    let scroll = |root: &mut WidgetNode,
                  list: &mut RetainedDisplayList,
                  objects: &mut crate::RenderObjectTree,
                  y: f32| {
        root.children[0].scroll_metrics.as_mut().unwrap().y = y;
        let dirty = objects.update(root);
        list.update_with_dirty_nodes(root, dirty, objects.dirty_node_ids(), 200, 160, false, true);
    };

    let mut root = scene(None);
    let mut objects = crate::RenderObjectTree::default();
    objects.update(&root);
    let mut list = RetainedDisplayList::default();
    list.update(&root, 200, 160, true, true);
    // Without a painted base no shift is planned.
    scroll(&mut root, &mut list, &mut objects, 4.0);
    assert!(list.scroll_shifts().is_empty());
    list.mark_painted();
    scroll(&mut root, &mut list, &mut objects, 12.0);
    let shifts = list.scroll_shifts();
    assert_eq!(shifts.len(), 1);
    assert_eq!(shifts[0].owner, 2);
    assert_eq!(shifts[0].scroll_delta, (0.0, 8.0));
    assert_eq!(
        shifts[0].viewport,
        DamageRect {
            x: 20,
            y: 20,
            width: 120,
            height: 100
        }
    );
    // A vertical move replays horizontal edge bands only.
    assert!(shifts[0].anchored.iter().all(|band| band.width == 120));

    let mut constant = scene(Some(mesh_core_elements::style::BackgroundPaint::LinearGradient(
        mesh_core_elements::style::StyleLinearGradient { from: Color::WHITE, to: Color::WHITE },
    )));
    constant.children[0].children[0].computed_style.opacity = 0.6;
    let mut objects = crate::RenderObjectTree::default();
    objects.update(&constant);
    let mut list = RetainedDisplayList::default();
    list.update(&constant, 200, 160, true, true);
    list.mark_painted();
    scroll(&mut constant, &mut list, &mut objects, 8.0);
    assert_eq!(list.scroll_shifts().len(), 1);

    // A gradient beneath varies across the viewport.
    let mut root = scene(Some(mesh_core_elements::style::BackgroundPaint::LinearGradient(
        mesh_core_elements::style::StyleLinearGradient { from: Color::WHITE, to: Color::TRANSPARENT },
    )));
    let mut objects = crate::RenderObjectTree::default();
    objects.update(&root);
    let mut list = RetainedDisplayList::default();
    list.update(&root, 200, 160, true, true);
    list.mark_painted();
    scroll(&mut root, &mut list, &mut objects, 8.0);
    assert!(list.scroll_shifts().is_empty());

    let mut root = scene(None);
    root.computed_style.backdrop_filter.grain = 0.1;
    let mut objects = crate::RenderObjectTree::default();
    objects.update(&root);
    let mut list = RetainedDisplayList::default();
    list.update(&root, 200, 160, true, true);
    list.mark_painted();
    scroll(&mut root, &mut list, &mut objects, 8.0);
    assert!(list.scroll_shifts().is_empty());
}

#[test]
fn display_ancestors_visit_only_retained_paths() {
    let mut visits = Vec::new();
    for count in [16, 1024] {
        let mut root = node(1, "row", 0.0, 0.0, 120.0, 40.0);
        for index in 0..count {
            root.children
                .push(node(10 + index, "box", 0.0, 0.0, 1.0, 1.0));
        }
        let mut branch = node(2, "box", 0.0, 0.0, 20.0, 20.0);
        branch.children.push(node(3, "box", 0.0, 0.0, 10.0, 10.0));
        root.children.push(branch);
        let mut index = super::super::batch_index::BatchIndex::default();
        index.collect_entries(&root, 0.0, 0.0, None, &mut EntryMap::default());
        let dirty = HashSet::from([3]);
        let expected = collect_dirty_ancestor_ids(&root, &dirty);
        let scope = mesh_core_elements::frame_work::Scope::new(true);
        let mut actual = HashSet::new();
        assert!(index.collect_dirty_ancestors(&root, &dirty, &mut actual));
        assert_eq!(actual, expected);
        visits.push(scope.snapshot()["display_ancestors"]);
        drop(scope);
        root.children.swap(0, count as usize);
        assert!(!index.collect_dirty_ancestors(&root, &dirty, &mut actual));
    }
    assert_eq!(visits, vec![3, 3]);
}

#[test]
fn subtree_visual_bounds_clip_scrolled_content_and_preserve_outer_shadow() {
    let mut root = node(1, "popover", 0.0, 0.0, 100.0, 100.0);
    root.computed_style.box_shadow = mesh_core_elements::BoxShadow {
        offset_y: 8.0,
        blur_radius: 12.0,
        color: Color::from_hex("#00000080").unwrap(),
        ..Default::default()
    };
    let expected = widget_visual_bounds(&root).unwrap();
    let mut viewport = node(2, "scroll-area", 10.0, 10.0, 80.0, 60.0);
    viewport.computed_style.overflow_y = Overflow::Auto;
    viewport.scroll_metrics = Some(mesh_core_elements::WidgetScrollMetrics {
        max_y: 940.0,
        content_width: 80.0,
        content_height: 1000.0,
        ..Default::default()
    });
    let mut content = node(3, "column", 10.0, 10.0, 80.0, 1000.0);
    let mut tile = node(4, "button", 10.0, 10.0, 80.0, 40.0);
    tile.computed_style.transform.scale_x = 1.04;
    tile.computed_style.transform.scale_y = 1.04;
    content.children.push(tile);
    viewport.children.push(content);
    root.children.push(viewport);
    for offset in [0.0, 28.5, 400.0, 940.0, 0.0] {
        root.children[0].scroll_metrics.as_mut().unwrap().y = offset;
        assert_eq!(
            widget_subtree_visual_bounds(&root),
            Some(expected),
            "offset={offset}"
        );
    }
}

#[test]
fn subtree_visual_bounds_keep_fixed_descendants_outside_scroll_clip() {
    let mut root = node(1, "popover", 0.0, 0.0, 100.0, 100.0);
    root.computed_style.transform.translate_x = 50.0;
    let mut viewport = node(2, "scroll-area", 10.0, 10.0, 80.0, 60.0);
    viewport.computed_style.overflow_y = Overflow::Hidden;
    viewport.scroll_metrics.get_or_insert_default().y = 500.0;
    let mut content = node(3, "column", 10.0, 10.0, 80.0, 1000.0);
    let mut fixed = node(4, "box", 300.0, 400.0, 10.0, 10.0);
    fixed.computed_style.position = mesh_core_elements::style::Position::Fixed;
    content.children.push(fixed);
    viewport.children.push(content);
    root.children.push(viewport);
    let bounds = widget_subtree_visual_bounds(&root).unwrap();
    assert_eq!(bounds.x, 50.0);
    assert_eq!(bounds.y, 0.0);
    assert_eq!(bounds.x + bounds.width, 310.0);
    assert_eq!(bounds.y + bounds.height, 410.0);
}

#[test]
fn fixed_descendants_paint_and_repaint_outside_clipped_owners() {
    use mesh_core_elements::style::Position;

    let mut viewport = node(2, "scroll-area", 10.0, 5.0, 20.0, 20.0);
    viewport.computed_style.overflow_y = Overflow::Hidden;
    viewport.computed_style.transform.translate_x = -100.0;
    viewport.scroll_metrics = Some(mesh_core_elements::WidgetScrollMetrics {
        y: 20.0,
        max_y: 40.0,
        ..Default::default()
    });
    let mut owner = node(3, "box", 10.0, 5.0, 5.0, 5.0);
    owner.computed_style.transform.scale_x = 2.0;
    let mut fixed = node(4, "box", 30.0, 15.0, 10.0, 10.0);
    fixed.computed_style.position = Position::Fixed;
    fixed.computed_style.transform.translate_x = 2.0;
    fixed.computed_style.background_color = Color::from_hex("#e94528").unwrap();
    owner.children.push(fixed.clone());
    viewport.children.push(owner);

    let mut root = node(1, "box", 0.0, 0.0, 80.0, 50.0);
    root.children.push(viewport);
    let mut reference = root.clone();
    reference.children = vec![fixed].into();

    let rect = DamageRect {
        x: 32,
        y: 15,
        width: 10,
        height: 10,
    };
    let engine = crate::FrontendRenderEngine::new();
    let render_reference = |root: &WidgetNode| {
        let mut fresh = RetainedDisplayList::default();
        fresh.update_at(root, 7.0, 8.0, 80, 50, false, true);
        let mut pixels = crate::PixelBuffer::new(80, 50);
        engine.render_display_list_for_module(
            fresh.paint_commands(),
            &mut pixels,
            1.0,
            None,
            None,
            None,
        );
        pixels
    };
    let mut list = RetainedDisplayList::default();
    let mut pixels = crate::PixelBuffer::new(80, 50);
    list.update_at_for_retained_generation(&root, 1, 7.0, 8.0, 80, 50, false, true);
    engine.render_display_list_for_module(
        list.paint_commands(),
        &mut pixels,
        1.0,
        None,
        None,
        None,
    );
    assert_eq!(list.painted_subtree_bounds(2), Some(rect));
    assert_eq!(list.painted_subtree_bounds(3), Some(rect));
    assert_eq!(pixels.data(), render_reference(&reference).data());
    list.mark_painted();

    root.children[0].children[0].children[0]
        .computed_style
        .background_color = Color::WHITE;
    reference.children[0].computed_style.background_color = Color::WHITE;
    list.update_at_for_retained_generation_with_dirty_nodes(
        &root,
        2,
        RenderObjectDirtySummary {
            material: 1,
            ..Default::default()
        },
        &HashSet::from([4]),
        7.0,
        8.0,
        80,
        50,
        false,
        true,
    );
    assert_eq!(list.damage_rects(), &[rect]);
    let selected =
        list.select_paint_commands_for_rects(&[rect], DisplayListRepaintPolicy::MinimalDamage);
    pixels.clear_rect(rect.x, rect.y, rect.width, rect.height, Color::TRANSPARENT);
    engine.render_selected_display_list_for_module(
        &selected,
        &mut pixels,
        1.0,
        Some((rect.x, rect.y, rect.width, rect.height)),
        None,
        None,
    );
    assert_eq!(pixels.data(), render_reference(&reference).data());
}

#[test]
fn fixed_descendant_keeps_effects_of_clipped_owners() {
    use mesh_core_elements::style::Position;

    let mut fixed = node(4, "box", 30.0, 15.0, 10.0, 10.0);
    fixed.computed_style.position = Position::Fixed;
    fixed.computed_style.background_color = Color::WHITE;
    let mut owner = node(3, "box", 90.0, 0.0, 10.0, 10.0);
    owner.computed_style.opacity = 0.5;
    owner.computed_style.filter.blur_radius = 2.0;
    owner.computed_style.background_color = Color::TRANSPARENT;
    owner.children.push(fixed);
    let mut scroller = node(2, "scroll-area", 90.0, 0.0, 20.0, 20.0);
    scroller.computed_style.overflow_y = Overflow::Hidden;
    scroller.scroll_metrics = Some(mesh_core_elements::WidgetScrollMetrics {
        y: 10.0,
        max_y: 40.0,
        ..Default::default()
    });
    scroller.children.push(owner.clone());
    let mut clipped = node(1, "box", 0.0, 0.0, 80.0, 50.0);
    clipped.computed_style.background_color = Color::TRANSPARENT;
    let mut reference = clipped.clone();
    clipped.children.push(scroller);
    owner.layout.x = 30.0;
    owner.layout.y = 15.0;
    reference.children.push(owner);

    let render = |root: &WidgetNode| {
        let mut list = RetainedDisplayList::default();
        list.update(root, 80, 50, false, true);
        assert!(
            list.paint_commands()
                .iter()
                .all(|command| { command.kind != DisplayPaintCommandKind::PushScrollContent })
        );
        let selected = list.select_paint_commands_for_rects(
            &[DamageRect {
                x: 25,
                y: 10,
                width: 20,
                height: 20,
            }],
            DisplayListRepaintPolicy::MinimalDamage,
        );
        let mut pixels = crate::PixelBuffer::new(80, 50);
        crate::FrontendRenderEngine::new().render_selected_display_list_for_module(
            &selected,
            &mut pixels,
            1.0,
            None,
            None,
            None,
        );
        pixels
    };
    let expected = render(&reference);
    assert!(expected.data().iter().any(|&byte| byte != 0));
    assert_eq!(render(&clipped).data(), expected.data());
}

#[test]
fn text_command_patches_skip_siblings_and_preserve_effect_coverage() {
    for count in [16, 1024] {
        for effect in ["plain", "clip", "opacity", "filter"] {
            let mut root = node(1, "column", 0.0, 0.0, 200.0, 100.0);
            match effect {
                "clip" => {
                    root.computed_style.overflow_y = Overflow::Hidden;
                    root.computed_style.border_radius = mesh_core_elements::Corners::all(8.0);
                }
                "opacity" => root.computed_style.opacity = 0.5,
                "filter" => root.computed_style.filter.blur_radius = 3.0,
                _ => {}
            }
            let mut branch = node(2, "column", 0.0, 0.0, 200.0, 100.0);
            for index in 0..count {
                let mut text = node(3 + index, "text", 4.0, 4.0, 40.0, 20.0);
                text.attributes.insert(Prop::Content, "20%".into());
                branch.children.push(text);
            }
            root.children.push(branch);
            let mut objects = crate::RenderObjectTree::default();
            objects.update(&root);
            let mut list = RetainedDisplayList::default();
            list.update(&root, 200, 100, false, true);
            let original = list.paint_commands_snapshot();
            let original_debug = format!("{original:?}");
            for turn in 0..4 {
                let index = if turn % 2 == 0 { 0 } else { count as usize - 1 };
                root.children[0].children[index]
                    .attributes
                    .insert(Prop::Content, format!("{}%", 21 + turn));
                if turn == 2 {
                    root.children[0].children[count as usize - 1]
                        .attributes
                        .insert(Prop::Content, "second".into());
                }
                let dirty = objects.update(&root);
                let work = mesh_core_elements::frame_work::Scope::new(true);
                list.update_with_dirty_nodes(
                    &root,
                    dirty,
                    objects.dirty_node_ids(),
                    200,
                    100,
                    false,
                    true,
                );
                assert_eq!(
                    work.snapshot()["display_build"],
                    if turn == 2 { 2 } else { 1 },
                    "{effect}, {count}"
                );
                drop(work);
                let mut full = RetainedDisplayList::default();
                full.update(&root, 200, 100, false, true);
                assert_eq!(
                    format!("{:?}", list.paint_commands()),
                    format!("{:?}", full.paint_commands()),
                    "{effect}, {count}"
                );
                assert_eq!(list.command_spans, full.command_spans);
                assert_eq!(list.layer_scopes, full.layer_scopes);
                assert_eq!(list.filter_layer_regions, full.filter_layer_regions);
                assert_eq!(format!("{original:?}"), original_debug);
            }
            // Rebuilding an ancestor must retain the previously patched leaves.
            root.children[0].computed_style.background_color.r = 200;
            let dirty = objects.update(&root);
            list.update_with_dirty_nodes(
                &root,
                dirty,
                objects.dirty_node_ids(),
                200,
                100,
                false,
                true,
            );
            let mut full = RetainedDisplayList::default();
            full.update(&root, 200, 100, false, true);
            assert_eq!(
                format!("{:?}", list.paint_commands()),
                format!("{:?}", full.paint_commands())
            );
        }
    }
}

/// Geometry-changing patches replace the changed commands and update ancestor
/// coverage without rebuilding siblings, and match a full build exactly.
#[test]
fn geometry_command_patches_skip_siblings_and_match_full_build() {
    let _resources = crate::resource_state_test_lock();
    let mut by_count = Vec::new();
    for count in [16, 1024] {
        for effect in [
            "plain",
            "clip",
            "opacity",
            "filter",
            "scale",
            "scroll",
            "scrollbar",
            "unretained-scrollbar",
        ] {
            let mut root = node(1, "column", 0.0, 0.0, 200.0, 100.0);
            match effect {
                "clip" => root.computed_style.overflow_y = Overflow::Hidden,
                "opacity" => root.computed_style.opacity = 0.5,
                "filter" => root.computed_style.filter.blur_radius = 2.0,
                "scale" => {
                    root.computed_style.transform.scale_x = 0.9;
                    root.computed_style.transform.scale_y = 0.95;
                }
                "unretained-scrollbar" => {
                    root.computed_style.overflow_y = Overflow::Scroll;
                    root.computed_style.transform.scale_x = 0.95;
                    root.computed_style.transform.scale_y = 0.95;
                }
                "scroll" | "scrollbar" => {
                    root.computed_style.overflow_y = if effect == "scroll" {
                        Overflow::Hidden
                    } else {
                        Overflow::Scroll
                    };
                    root.scroll_metrics = Some(mesh_core_elements::WidgetScrollMetrics {
                        y: 5.5,
                        max_y: 30.0,
                        content_width: 200.0,
                        content_height: 130.0,
                        ..Default::default()
                    });
                }
                _ => {}
            }
            let mut branch = node(2, "column", 0.0, 0.0, 200.0, 100.0);
            if matches!(effect, "opacity" | "filter") {
                root.layout.width = 12.0;
                root.layout.height = 12.0;
                branch.layout.width = 10.0;
                branch.layout.height = 10.0;
            }
            for index in 0..count {
                let y = (index % 25) as f32 * 4.0;
                branch
                    .children
                    .push(node(3 + index, "box", 0.0, y, 10.0, 2.0));
            }
            root.children.push(branch);
            let mut objects = crate::RenderObjectTree::default();
            objects.update(&root);
            let mut list = RetainedDisplayList::default();
            list.update(&root, 200, 100, false, true);
            let original_plan = list.frame_paint_plan().clone();
            let original_spans: Vec<_> = original_plan.replay.spans.iter().collect();
            let engine = crate::FrontendRenderEngine::new();
            let mut partial = crate::PixelBuffer::new(200, 100);
            engine.render_tree(&root, &mut partial, 1.0);
            let mut visits = Vec::new();
            for turn in 0..18 {
                let middle = [count as usize / 2, 0, count as usize - 1][turn / 6];
                let item = &mut root.children[0].children[middle];
                match turn % 3 {
                    0 => item.layout.width = 40.0,
                    1 => item.layout.width = 10.0,
                    _ => {
                        item.layout.height = 3.0 - item.layout.height + 2.0;
                        item.layout.x = if turn % 2 == 0 { 60.0 } else { 120.0 };
                    }
                }
                if matches!(effect, "opacity" | "filter") {
                    root.layout.width = if turn % 2 == 0 { 12.0 } else { 18.0 };
                }
                if matches!(effect, "scroll" | "scrollbar") {
                    let metrics = root.scroll_metrics.as_mut().unwrap();
                    metrics.max_y = 30.0 + turn as f32;
                    metrics.content_height = 130.0 + turn as f32;
                }
                let dirty = objects.update(&root);
                let work = mesh_core_elements::frame_work::Scope::new(true);
                let metrics = list.update_with_dirty_nodes(
                    &root,
                    dirty,
                    objects.dirty_node_ids(),
                    200,
                    100,
                    false,
                    true,
                );
                let counts = work.snapshot();
                drop(work);
                let mut full = RetainedDisplayList::default();
                full.update(&root, 200, 100, false, true);
                assert_eq!(
                    format!("{:?}", list.paint_commands()),
                    format!("{:?}", full.paint_commands()),
                    "{effect}, {count}, {turn}"
                );
                assert_eq!(
                    list.command_spans, full.command_spans,
                    "{effect}, {count}, {turn}"
                );
                assert_eq!(list.layer_scopes, full.layer_scopes);
                assert_eq!(list.filter_layer_regions, full.filter_layer_regions);
                assert_eq!(
                    list.frame_paint_plan().replay.spans,
                    full.frame_paint_plan().replay.spans
                );
                assert_eq!(
                    list.frame_paint_plan().effects.filter_layer_regions,
                    full.frame_paint_plan().effects.filter_layer_regions
                );
                for id in [1, 2, 3 + middle as u64] {
                    let (patched, rebuilt) = (
                        list.subtrees[&id].command_span.unwrap(),
                        full.subtrees[&id].command_span.unwrap(),
                    );
                    assert_eq!(
                        patched.bounds, rebuilt.bounds,
                        "{effect}, {count}, {turn}, {id}"
                    );
                    assert_eq!(patched.local_bounds, rebuilt.local_bounds);
                    assert_eq!(
                        list.subtrees[&id].child_coverage.bounds(),
                        full.subtrees[&id].child_coverage.bounds()
                    );
                }
                assert!(metrics.damage_rect.width > 0, "{effect}, {count}, {turn}");
                assert_eq!(list.entries, full.entries, "{effect}, {count}, {turn}");
                assert_eq!(
                    counts["display_build"],
                    if matches!(effect, "scroll" | "scrollbar" | "opacity" | "filter") && turn > 0 {
                        2
                    } else {
                        1
                    },
                    "{effect}, {count}, {turn}: {counts:?}"
                );
                assert_eq!(counts["display_entries"], 0, "{count}, {turn}: {counts:?}");
                assert!(
                    counts["display_span_copy"] <= 64,
                    "{effect}, {count}, {turn}: {counts:?}"
                );
                assert!(
                    counts["display_span_lookup"] <= 128,
                    "{effect}, {count}, {turn}: {counts:?}"
                );
                assert!(Arc::ptr_eq(
                    &list.frame_paint_plan().replay.spans,
                    &list.command_spans
                ));
                assert_eq!(
                    original_plan.replay.spans.iter().collect::<Vec<_>>(),
                    original_spans
                );
                assert!(
                    list.command_spans
                        .iter()
                        .zip(list.command_spans.iter().skip(1))
                        .all(|(a, b)| a.start < b.start)
                );
                assert_eq!(
                    counts["display_ancestors"], 3,
                    "{effect}, {count}, {turn}: {counts:?}"
                );
                assert!(
                    counts["bounds_index"] <= count.next_power_of_two().ilog2() as u64 + 2,
                    "{effect}, {count}, {turn}: {counts:?}"
                );
                if effect == "plain" && turn < 6 {
                    visits.push((turn, counts["display_ancestors"]));
                }
                let mut damage = list.damage_rects().to_vec();
                list.expand_damage_for_blur_regions(&mut damage);
                let selected = list.select_paint_commands_for_rects(
                    &damage,
                    DisplayListRepaintPolicy::MinimalDamage,
                );
                for rect in damage {
                    partial.clear_rect(rect.x, rect.y, rect.width, rect.height, Color::TRANSPARENT);
                    engine.render_selected_display_list_for_module(
                        &selected,
                        &mut partial,
                        1.0,
                        Some((rect.x, rect.y, rect.width, rect.height)),
                        None,
                        None,
                    );
                }
                let mut fresh = crate::PixelBuffer::new(200, 100);
                engine.render_tree(&root, &mut fresh, 1.0);
                assert!(
                    partial.data() == fresh.data(),
                    "partial {effect}, {count}, {turn}"
                );
                let render = |commands: &[DisplayPaintCommand]| {
                    let mut pixels = crate::PixelBuffer::new(200, 100);
                    crate::paint_display_list_for_module_with_profiling_metrics(
                        commands,
                        &mut pixels,
                        1.0,
                        None,
                        None,
                        None,
                        None,
                    );
                    pixels
                };
                assert_eq!(
                    render(list.paint_commands()).data(),
                    render(full.paint_commands()).data(),
                    "{effect}, {count}, {turn}"
                );
            }
            if effect == "plain" {
                by_count.push(visits);
            }
        }
    }
    assert_eq!(by_count[0], by_count[1]);
}

#[test]
#[ignore = "release-only scoped display patch profile"]
fn scoped_display_patch_profile() {
    display_patch_profile(false, false);
}

#[test]
#[ignore = "release-only shrinking display coverage profile"]
fn shrinking_display_coverage_profile() {
    display_patch_profile(true, false);
}

#[test]
#[ignore = "release-only retained display span profile"]
fn retained_display_span_profile() {
    display_patch_profile(true, true);
}

fn display_patch_profile(shrinking: bool, spans: bool) {
    use std::time::Instant;
    for effect in [
        "plain",
        "clip",
        "scale",
        "opacity",
        "filter",
        "scroll",
        "scrollbar",
        "unretained-scrollbar",
    ] {
        if spans && !matches!(effect, "plain" | "scrollbar" | "unretained-scrollbar") {
            continue;
        }
        if effect == "unretained-scrollbar" && !spans {
            continue;
        }
        if effect == "plain" && !shrinking {
            continue;
        }
        for count in [16, 1024] {
            for round in 0..3 {
                for conservative in if round % 2 == 0 {
                    [true, false]
                } else {
                    [false, true]
                } {
                    let mut root = node(1, "column", 0.0, 0.0, 320.0, 1100.0);
                    match effect {
                        "plain" => {}
                        "clip" => root.computed_style.overflow_y = Overflow::Hidden,
                        "scale" => {
                            root.computed_style.transform.scale_x = 0.95;
                            root.computed_style.transform.scale_y = 0.95;
                        }
                        "opacity" => root.computed_style.opacity = 0.7,
                        "filter" => root.computed_style.filter.blur_radius = 2.0,
                        _ => {
                            if effect == "unretained-scrollbar" {
                                root.computed_style.transform.scale_x = 0.95;
                                root.computed_style.transform.scale_y = 0.95;
                            }
                            root.computed_style.overflow_y = if effect == "scroll" {
                                Overflow::Hidden
                            } else {
                                Overflow::Scroll
                            };
                            root.scroll_metrics = Some(mesh_core_elements::WidgetScrollMetrics {
                                y: 5.5,
                                max_y: 100.0,
                                content_width: 320.0,
                                content_height: 1200.0,
                                ..Default::default()
                            });
                        }
                    }
                    for index in 0..count {
                        root.children
                            .push(node(2 + index, "box", 0.0, index as f32, 80.0, 1.0));
                    }
                    let mut objects = crate::RenderObjectTree::default();
                    objects.update(&root);
                    let mut list = RetainedDisplayList::default();
                    list.update(&root, 320, 1100, false, true);
                    let mut samples = Vec::new();
                    let mut visits = None;
                    for turn in 0..103 {
                        root.children[count as usize / 2].layout.width = if shrinking {
                            if turn % 2 == 0 { 160.0 } else { 120.0 }
                        } else if turn % 2 == 0 {
                            20.0
                        } else {
                            40.0
                        };
                        let mut dirty = objects.update(&root);
                        // A material change deliberately selects the conservative
                        // rebuild path; the live tree and dirty IDs are identical.
                        if conservative {
                            dirty.material = 1;
                        }
                        let scope = mesh_core_elements::frame_work::Scope::new(turn == 3);
                        let start = Instant::now();
                        list.update_with_dirty_nodes(
                            &root,
                            dirty,
                            objects.dirty_node_ids(),
                            320,
                            1100,
                            false,
                            true,
                        );
                        let elapsed = start.elapsed().as_secs_f64() * 1000.0;
                        if turn == 3 {
                            visits = Some(scope.snapshot());
                        }
                        drop(scope);
                        if turn >= 3 {
                            samples.push(elapsed);
                        }
                    }
                    samples.sort_unstable_by(f64::total_cmp);
                    let profile = if spans {
                        "span_profile"
                    } else if shrinking {
                        "shrink_profile"
                    } else {
                        "scope_profile"
                    };
                    eprintln!(
                        "{profile} effect={effect} count={count} round={round} conservative={conservative} mean_ms={:.6} p50_ms={:.6} p90_ms={:.6} visits={:?}",
                        samples.iter().sum::<f64>() / samples.len() as f64,
                        samples[samples.len() / 2],
                        samples[samples.len() * 9 / 10],
                        visits.unwrap()
                    );
                }
            }
        }
    }
}

#[test]
fn sparse_fill_opacity_transitions_match_a_fresh_list() {
    let mut root = node(1, "box", 0.0, 0.0, 120.0, 40.0);
    let mut cell = node(2, "box", 4.0, 4.0, 40.0, 32.0);
    cell.computed_style.background_color = Color::from_hex("#c38440d0").unwrap();
    cell.computed_style.opacity = 0.6;
    root.children.push(cell);
    let mut objects = crate::RenderObjectTree::default();
    objects.update(&root);
    let mut retained = RetainedDisplayList::default();
    retained.update(&root, 120, 40, true, true);
    for step in 0..10 {
        let cell = &mut root.children[0];
        match step {
            0 => cell.computed_style.opacity = 0.3,
            1 => cell.children.push(node(3, "box", 1.0, 1.0, 16.0, 12.0)),
            2 => cell.children.clear(),
            3 => {
                cell.computed_style.border_width = mesh_core_elements::style::Edges::all(2.0);
                cell.computed_style.border_color = Color::from_hex("#ff7080").unwrap().into();
            }
            4 => cell.computed_style.opacity = 1.0,
            5 => cell.computed_style.border_color = Color::TRANSPARENT.into(),
            6 => cell.computed_style.opacity = 0.625,
            7 => {
                cell.computed_style.background_color = Color::TRANSPARENT;
                cell.computed_style.background_paint =
                    mesh_core_elements::style::BackgroundPaint::Image(
                        mesh_core_elements::style::StyleImageSource {
                            path: "tile.png".into(),
                        },
                    );
            }
            8 => cell.computed_style.background_color = Color::WHITE,
            _ => cell.computed_style.background_color = Color::TRANSPARENT,
        }
        let dirty = objects.update(&root);
        retained.update_with_dirty_nodes(
            &root,
            dirty,
            objects.dirty_node_ids(),
            120,
            40,
            false,
            true,
        );
        let mut fresh = RetainedDisplayList::default();
        fresh.update(&root, 120, 40, true, true);
        let commands = |list: &RetainedDisplayList| {
            list.paint_commands()
                .iter()
                .map(|cmd| {
                    (
                        cmd.kind,
                        cmd.node.id,
                        cmd.node.style.opacity,
                        cmd.node.style.background_color,
                        cmd.node.style.background_image_alpha,
                    )
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(commands(&retained), commands(&fresh), "step={step}");
        let group = retained
            .paint_commands()
            .iter()
            .any(|cmd| cmd.kind == DisplayPaintCommandKind::PushCompositingLayer);
        assert_eq!(group, matches!(step, 1 | 3 | 8), "step={step}");
    }
}

fn branch_index_fixture(branches: usize, leaves: usize) -> WidgetNode {
    let mut root = node(1, "box", 0.0, 0.0, 640.0, 640.0);
    for b in 0..branches {
        let mut branch = node((2 + b) as _, "box", 0.0, (b * 12) as f32, 640.0, 12.0);
        for l in 0..leaves {
            branch.children.push(node(
                (2 + branches + b * leaves + l) as _,
                "box",
                (l * 10) as f32,
                0.0,
                8.0,
                8.0,
            ));
        }
        root.children.push(branch);
    }
    root
}

#[test]
fn dirty_rebuild_keeps_clean_descendant_generations_and_retires_removed_nodes() {
    let mut root = branch_index_fixture(3, 5);
    let mut list = RetainedDisplayList::default();
    list.update(&root, 640, 640, true, true);
    let mut objects = crate::RenderObjectTree::default();
    objects.update(&root);
    let stable = root.children[1].children[2].id;
    let original = Arc::clone(&list.subtrees[&stable]);
    let stable_bounds = list.painted_subtree_bounds(stable).unwrap();
    let doomed = root.children[2].children[0].id;
    for step in 0..7 {
        match step {
            0 => root.children[0].children[2].computed_style.opacity = 0.75,
            1 => {
                root.children[2].computed_style.visibility =
                    mesh_core_elements::style::Visibility::Hidden
            }
            2 => {
                root.children[2].computed_style.visibility =
                    mesh_core_elements::style::Visibility::Visible
            }
            3 | 4 => {
                let dx = if step == 3 { 800.0 } else { -800.0 };
                root.children[2].layout.x += dx;
                for child in &mut root.children[2].children {
                    child.layout.x += dx;
                }
            }
            5 => {
                root.children[2].children.remove(0);
            }
            _ => {
                root.children.remove(2);
            }
        }
        let dirty = objects.update(&root);
        list.update_with_dirty_nodes(
            &root,
            dirty,
            objects.dirty_node_ids(),
            640,
            640,
            false,
            true,
        );
        let mut fresh = RetainedDisplayList::default();
        fresh.update(&root, 640, 640, true, true);
        let keys =
            |list: &RetainedDisplayList| list.subtrees.keys().copied().collect::<HashSet<_>>();
        assert_eq!(keys(&list), keys(&fresh), "step={step}");
        assert_eq!(list.painted_subtree_bounds(stable), Some(stable_bounds));
        if step == 0 {
            assert_eq!(list.subtree_generation(stable), Some(original.generation));
            assert!(Arc::ptr_eq(&original, &list.subtrees[&stable]));
        }
        if matches!(step, 1 | 3 | 5 | 6) {
            assert_eq!(list.subtree_generation(doomed), None, "step={step}");
        }
    }
}

#[test]
#[ignore = "release alternating dirty branch workload"]
fn alternating_dirty_branch_update_cost() {
    let mut root = branch_index_fixture(32, 48);
    let mut list = RetainedDisplayList::default();
    list.update(&root, 640, 640, true, true);
    let mut run = |frames| {
        let start = std::time::Instant::now();
        let mut rebuilt = 0;
        for i in 0..frames {
            let leaf = &mut root.children[i % 32].children[24];
            leaf.computed_style.opacity = if leaf.computed_style.opacity == 1.0 {
                0.5
            } else {
                1.0
            };
            let ids = HashSet::from([leaf.id]);
            let metrics = list.update_with_dirty_nodes(
                &root,
                RenderObjectDirtySummary {
                    opacity: 1,
                    ..Default::default()
                },
                &ids,
                640,
                640,
                false,
                true,
            );
            rebuilt += metrics.subtree_segments_rebuilt;
        }
        (start.elapsed(), rebuilt)
    };
    run(32);
    for _ in 0..3 {
        let (elapsed, rebuilt) = run(64);
        eprintln!("alternating 32x48 leaves 64 updates {elapsed:?} rebuilt={rebuilt}");
    }
}

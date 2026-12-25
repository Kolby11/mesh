use super::*;
use mesh_core_component::style::StyleValue;
use mesh_core_elements::Prop;

#[test]
fn attribute_fingerprint_uses_node_id_instead_of_runtime_key_string() {
    let mut node = WidgetNode::new("box");
    node.id = stable_runtime_node_id("root/0");
    node.set_mesh_key("root/0");
    node.attributes.insert(Prop::Class, "card".into());
    let original = attributes_fingerprint(&node);

    node.set_mesh_key("different/debug/path");
    assert_eq!(attributes_fingerprint(&node), original);

    node.attributes.insert(Prop::Class, "card active".into());
    assert_ne!(attributes_fingerprint(&node), original);
}

#[test]
fn style_fingerprint_tracks_custom_variables_in_stable_key_order() {
    let variables = |entries: &[(&str, StyleValue)]| {
        entries
            .iter()
            .map(|(name, value)| ((*name).to_owned(), value.clone()))
            .collect::<mesh_core_elements::style::StyleVariables>()
            .into()
    };
    let mut first = ComputedStyle::default();
    first.custom_properties = variables(&[
        ("--z-index", StyleValue::Literal("2".into())),
        ("--accent", StyleValue::Var("--brand".into())),
    ]);

    let mut second = ComputedStyle::default();
    second.custom_properties = variables(&[
        ("--accent", StyleValue::Var("--brand".into())),
        ("--z-index", StyleValue::Literal("2".into())),
    ]);

    assert_eq!(style_fingerprint(&first), style_fingerprint(&second));

    second.custom_properties = variables(&[
        ("--accent", StyleValue::Literal("#fff".into())),
        ("--z-index", StyleValue::Literal("2".into())),
    ]);
    assert_ne!(style_fingerprint(&first), style_fingerprint(&second));
}

#[test]
fn attribute_fingerprint_tracks_module_identity_for_style_diagnostics() {
    let mut node = WidgetNode::new("box");
    node.set_module_id("@test/first");
    let first = attributes_fingerprint(&node);
    node.set_module_id("@test/second");
    assert_ne!(attributes_fingerprint(&node), first);
}

#[test]
fn attribute_fingerprint_ignores_scroll_annotations_tracked_by_layout_fingerprint() {
    let mut node = WidgetNode::new("scroll-area");
    node.set_mesh_key("root/0");
    node.attributes.insert(Prop::Class, "scroller".into());
    let original_attributes = attributes_fingerprint(&node);
    let original_layout = layout_fingerprint(&node);

    node.scroll_metrics.get_or_insert_default().y = 12.5;
    node.scroll_metrics.get_or_insert_default().max_y = 40.0;
    node.scroll_metrics.get_or_insert_default().content_height = 120.0;

    assert_eq!(attributes_fingerprint(&node), original_attributes);
    assert_ne!(layout_fingerprint(&node), original_layout);

    node.attributes
        .insert(Prop::Class, "scroller active".into());
    assert_ne!(attributes_fingerprint(&node), original_attributes);
}

#[test]
fn attribute_fingerprint_tracks_typed_handler_arg_changes() {
    let mut node = WidgetNode::new("button");
    node.event_handler_calls.insert(
        "click".into(),
        mesh_core_elements::EventHandlerCall {
            handler: "select".into(),
            args: vec![serde_json::json!({
                "id": "alpha",
                "meta": { "index": 1, "enabled": true },
                "tags": ["a", "b"]
            })],
        },
    );
    let original = attributes_fingerprint(&node);

    node.event_handler_calls
        .get_mut("click")
        .expect("call")
        .args[0]["meta"]["index"] = serde_json::json!(2);

    assert_ne!(attributes_fingerprint(&node), original);
}

#[test]
fn retained_snapshot_keeps_common_child_lists_inline() {
    let mut node = WidgetNode::new("row");
    node.children = (0..8)
        .map(|index| {
            let mut child = WidgetNode::new("box");
            child.id = index + 1;
            child
        })
        .collect();

    let snapshot = retained_snapshot(&node);
    assert_eq!(snapshot.child_ids.len(), 8);
    assert!(!snapshot.child_ids.spilled());

    node.children.push(WidgetNode::new("box"));
    assert!(retained_snapshot(&node).child_ids.spilled());
}

#[test]
fn geometry_only_snapshot_reuses_non_layout_fingerprints() {
    let mut node = WidgetNode::new("box");
    node.attributes.insert(Prop::Class, "before".into());
    let previous = retained_snapshot(&node);

    node.layout.x = 24.0;
    node.computed_style.opacity = 0.5;
    node.attributes.insert(Prop::Class, "after".into());
    node.state.set(NodeState::HOVERED, true);

    let geometry_only =
        retained_snapshot_with_render(&node, previous.render.clone(), Some(&previous));
    let (geometry_flags, changed_state_bits) = previous.diff_flags(&geometry_only);
    assert_eq!(geometry_flags, RetainedNodeDirtyFlags::LAYOUT);
    assert_eq!(changed_state_bits, 0);

    let full = retained_snapshot_with_render(&node, previous.render.clone(), None);
    let (full_flags, changed_state_bits) = previous.diff_flags(&full);
    assert!(full_flags.contains(RetainedNodeDirtyFlags::LAYOUT));
    assert!(full_flags.contains(RetainedNodeDirtyFlags::STYLE));
    assert!(full_flags.contains(RetainedNodeDirtyFlags::ATTRIBUTES));
    assert!(full_flags.contains(RetainedNodeDirtyFlags::STATE));
    assert_ne!(changed_state_bits, 0);
}

#[test]
fn painted_box_moves_are_told_apart_from_final_layout_and_scroll_changes() {
    let mut node = WidgetNode::new("box");
    node.layout.width = 100.0;
    node.layout.height = 4.0;
    let settled = layout_fingerprint(&node);

    node.paint_geometry = Some(mesh_core_elements::LayoutRect {
        x: 0.0,
        y: 0.0,
        width: 60.0,
        height: 4.0,
    });
    let animating = layout_fingerprint(&node);
    assert!(only_painted_box_differs(&settled, &animating));
    assert!(!only_painted_box_differs(&animating, &animating));

    node.layout.x = 8.0;
    let retargeted = layout_fingerprint(&node);
    assert!(!only_painted_box_differs(&animating, &retargeted));
}

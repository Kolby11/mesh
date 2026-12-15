use super::super::paint_node::*;
use super::super::*;
use super::common::*;
use crate::{RenderObjectDirtySummary, RenderObjectFingerprint};
use mesh_core_elements::style::{Color, FontStyle};
use mesh_core_elements::{ControlPart, NodeState, Prop, WidgetNode};
use std::sync::Arc;

/// An indicator part as the style resolver leaves it for a host.
fn indicator(id: u64, part: ControlPart, checked: bool) -> WidgetNode {
    let mut indicator = node(id, "box", 0.0, 0.0, 18.0, 18.0);
    indicator.set_control_part(part);
    indicator.state.set(NodeState::CHECKED, checked);
    indicator
}

#[test]
fn checkbox_and_radio_indicators_emit_checkmark_content_only_when_checked() {
    assert_eq!(
        build_paint_content(&indicator(1, ControlPart::CheckboxIndicator, true)),
        DisplayPaintContent::Checkmark(DisplayCheckmarkPaint {
            kind: CheckmarkKind::Check,
        })
    );
    assert_eq!(
        build_paint_content(&indicator(2, ControlPart::RadioIndicator, true)),
        DisplayPaintContent::Checkmark(DisplayCheckmarkPaint {
            kind: CheckmarkKind::Dot,
        })
    );

    // Unchecked indicators and the hosts themselves paint no mark.
    assert_eq!(
        build_paint_content(&indicator(3, ControlPart::CheckboxIndicator, false)),
        DisplayPaintContent::None
    );
    let mut host = node(4, "checkbox", 0.0, 0.0, 18.0, 18.0);
    host.attributes.insert(Prop::Checked, "true".into());
    assert_eq!(build_paint_content(&host), DisplayPaintContent::None);

    let mut falsey = node(4, "checkbox", 0.0, 0.0, 18.0, 18.0);
    falsey.attributes.insert(Prop::Checked, "false".into());
    assert_eq!(build_paint_content(&falsey), DisplayPaintContent::None);
}

#[test]
fn primitive_signature_ignores_irrelevant_payload_attrs_for_generic_nodes() {
    let mut base = node(1, "box", 0.0, 0.0, 20.0, 20.0);
    let original = primitive_signature(&base, DisplayPrimitiveSlot::Generic);

    base.attributes.insert(Prop::Content, "ignored".into());
    base.attributes.insert(Prop::Text, "ignored".into());
    base.attributes.insert(Prop::Value, "ignored".into());
    base.attributes.insert(Prop::Src, "ignored.png".into());

    assert_eq!(
        primitive_signature(&base, DisplayPrimitiveSlot::Generic),
        original
    );
}

#[test]
fn primitive_signature_tracks_relevant_paint_payload_attrs() {
    let mut text = node(1, "text", 0.0, 0.0, 20.0, 20.0);
    let original_text = primitive_signature(&text, DisplayPrimitiveSlot::Generic);
    text.attributes.insert(Prop::Content, "changed".into());
    assert_ne!(
        primitive_signature(&text, DisplayPrimitiveSlot::Generic),
        original_text
    );

    let mut checkbox = indicator(2, ControlPart::CheckboxIndicator, false);
    let original_checkbox = primitive_signature(&checkbox, DisplayPrimitiveSlot::Generic);
    checkbox.state.set(NodeState::CHECKED, true);
    assert_ne!(
        primitive_signature(&checkbox, DisplayPrimitiveSlot::Generic),
        original_checkbox
    );
}

#[test]
fn retained_dirty_contract_matches_shared_paint_signature_inputs() {
    let mut checkbox = indicator(1, ControlPart::CheckboxIndicator, false);
    let checkbox_before = RenderObjectFingerprint::for_node(&checkbox, None);
    let checkbox_signature = primitive_signature(&checkbox, DisplayPrimitiveSlot::Generic);
    checkbox.state.set(NodeState::CHECKED, true);
    let checkbox_after = RenderObjectFingerprint::for_node(&checkbox, Some(&checkbox_before));
    let mut dirty = RenderObjectDirtySummary::default();
    assert!(dirty.add_fingerprint_diff(&checkbox_before, &checkbox_after));
    assert_eq!(dirty.primitive, 1);
    assert_ne!(
        primitive_signature(&checkbox, DisplayPrimitiveSlot::Generic),
        checkbox_signature
    );

    let mut text = node(2, "text", 0.0, 0.0, 20.0, 20.0);
    text.attributes.insert(Prop::Content, "before".into());
    let text_before = RenderObjectFingerprint::for_node(&text, None);
    let text_signature = primitive_signature(&text, DisplayPrimitiveSlot::Text);
    text.attributes.insert(Prop::Text, "after".into());
    text.computed_style.letter_spacing = 1.5;
    let text_after = RenderObjectFingerprint::for_node(&text, Some(&text_before));
    let mut dirty = RenderObjectDirtySummary::default();
    assert!(dirty.add_fingerprint_diff(&text_before, &text_after));
    assert_eq!(dirty.text, 1);
    assert_ne!(
        primitive_signature(&text, DisplayPrimitiveSlot::Text),
        text_signature
    );

    let mut icon = node(3, "icon", 0.0, 0.0, 20.0, 20.0);
    let icon_before = RenderObjectFingerprint::for_node(&icon, None);
    let icon_signature = primitive_signature(&icon, DisplayPrimitiveSlot::Icon);
    icon.computed_style.icon_fill = Some(1.0);
    let icon_after = RenderObjectFingerprint::for_node(&icon, Some(&icon_before));
    let mut dirty = RenderObjectDirtySummary::default();
    assert!(dirty.add_fingerprint_diff(&icon_before, &icon_after));
    assert_eq!(dirty.primitive, 1);
    assert_ne!(
        primitive_signature(&icon, DisplayPrimitiveSlot::Icon),
        icon_signature
    );
}

#[test]
fn shape_geometry_changes_dirty_retained_paint_and_display_signatures() {
    for (kind, prop, before, after) in [
        ("sector", Prop::Start, "0", "30"),
        ("sector", Prop::End, "90", "180"),
        ("sector", Prop::Inner, "0.2", "0.7"),
        ("arc", Prop::End, "90", "180"),
        ("polygon", Prop::Points, "0,0 100,0 50,100", "0,0 100,0 0,100"),
        ("polyline", Prop::Points, "0,0 100,0", "0,0 0,100"),
        ("sector", Prop::Type, "sector", "arc"),
    ] {
        let mut shape = node(1, "shape", 0.0, 0.0, 100.0, 100.0);
        shape.attributes.insert(Prop::Type, kind.into());
        shape.attributes.insert(prop, before.into());
        let old = RenderObjectFingerprint::for_node(&shape, None);
        let signature = primitive_signature(&shape, DisplayPrimitiveSlot::Generic);
        let mut list = RetainedDisplayList::default();
        list.update(&shape, 100, 100, false, true);

        shape.attributes.insert(prop, after.into());
        let new = RenderObjectFingerprint::for_node(&shape, Some(&old));
        let mut dirty = RenderObjectDirtySummary::default();
        assert!(dirty.add_fingerprint_diff(&old, &new), "{kind} {prop:?}");
        assert_eq!(dirty.primitive, 1, "{kind} {prop:?}");
        assert_ne!(primitive_signature(&shape, DisplayPrimitiveSlot::Generic), signature);
        list.update(&shape, 100, 100, false, false);
        assert!(!list.damage_rects().is_empty(), "{kind} {prop:?}");
    }
}

#[test]
fn resource_revision_invalidates_retained_font_paint_signatures() {
    if crate::isolate_resource_state_test(
        "display_list::tests::signatures::resource_revision_invalidates_retained_font_paint_signatures",
    ) {
        return;
    }
    let text = node(4, "text", 0.0, 0.0, 20.0, 20.0);
    let _resources = crate::resource_state_test_lock();
    let before = primitive_signature(&text, DisplayPrimitiveSlot::Text);
    mesh_core_resources::advance_resource_revision();
    let after = primitive_signature(&text, DisplayPrimitiveSlot::Text);
    assert_ne!(before, after);
}

#[test]
fn batch_signature_uses_only_slot_material() {
    let mut background = node(1, "box", 0.0, 0.0, 20.0, 20.0);
    let original_background = batch_signature(&background, DisplayPrimitiveSlot::Background);

    background.computed_style.color = Color::from_hex("#ff00ff").unwrap();
    background.computed_style.font_size = 48.0;
    background.computed_style.border_color = Color::from_hex("#00ffff").unwrap().into();
    assert_eq!(
        batch_signature(&background, DisplayPrimitiveSlot::Background),
        original_background
    );

    background.computed_style.background_color = Color::from_hex("#123456").unwrap();
    assert_ne!(
        batch_signature(&background, DisplayPrimitiveSlot::Background),
        original_background
    );
}

#[test]
fn batch_signature_tracks_generic_content_material() {
    let mut checkbox = indicator(1, ControlPart::CheckboxIndicator, true);
    checkbox.computed_style.background_color.a = 0;
    let original = batch_signature(&checkbox, DisplayPrimitiveSlot::Generic);

    checkbox.computed_style.font_size = 42.0;
    assert_eq!(
        batch_signature(&checkbox, DisplayPrimitiveSlot::Generic),
        original
    );

    checkbox.computed_style.color = Color::from_hex("#336699").unwrap();
    assert_ne!(
        batch_signature(&checkbox, DisplayPrimitiveSlot::Generic),
        original
    );
}

#[test]
fn batch_signature_separates_text_font_styles() {
    let mut text = node(1, "text", 0.0, 0.0, 20.0, 20.0);
    text.computed_style.background_color.a = 0;
    let normal = batch_signature(&text, DisplayPrimitiveSlot::Text);

    text.computed_style.font_style = FontStyle::Italic;
    assert_ne!(batch_signature(&text, DisplayPrimitiveSlot::Text), normal);
}

#[test]
fn display_entries_skip_batch_signature_for_barriers() {
    let mut text = node(1, "text", 0.0, 0.0, 20.0, 20.0);
    text.computed_style.background_color.a = 0;
    text.attributes.insert(Prop::Content, "barrier".into());
    let mut out = Vec::new();
    let mut next = HashMap::new();

    collect_display_entries(&text, 0.0, 0.0, Some(&mut out), None, &mut next);

    assert_eq!(out.len(), 1);
    assert_eq!(out[0].barrier, Some(DisplayBatchBarrier::Text));
    assert_eq!(out[0].batch_signature, 0);
}

#[test]
fn display_entry_collection_can_patch_only_selected_nodes() {
    let mut root = node(1, "row", 0.0, 0.0, 100.0, 20.0);
    let mut first = node(2, "text", 0.0, 0.0, 40.0, 20.0);
    first.attributes.insert(Prop::Content, "first".into());
    let mut second = node(3, "text", 40.0, 0.0, 40.0, 20.0);
    second.attributes.insert(Prop::Content, "second".into());
    root.children.extend([first, second]);

    let mut full = HashMap::new();
    collect_display_entries(&root, 0.0, 0.0, None, None, &mut full);
    let mut selected = HashMap::new();
    collect_display_entries(
        &root,
        0.0,
        0.0,
        None,
        Some(&HashSet::from([3])),
        &mut selected,
    );

    assert!(!selected.is_empty());
    assert!(selected.keys().all(|key| key.node_id == 3));
    assert_eq!(
        selected.get(&DisplayListKey {
            node_id: 3,
            slot: DisplayPrimitiveSlot::Text,
        }),
        full.get(&DisplayListKey {
            node_id: 3,
            slot: DisplayPrimitiveSlot::Text,
        })
    );
}

#[test]
fn retained_fingerprints_match_fresh_display_entries_and_reject_stale_resources() {
    let mut tree = node(1, "column", 0.0, 0.0, 120.0, 80.0);
    let mut text = node(2, "text", 0.0, 0.0, 120.0, 40.0);
    text.attributes
        .insert(Prop::Content, "shared paint inputs".into());
    tree.children.push(text);
    tree.children
        .push(node(3, "checkbox", 0.0, 40.0, 20.0, 20.0));
    let mut fingerprints: HashMap<_, _> = std::iter::once(&tree)
        .chain(tree.children.iter())
        .map(|node| (node.id, RenderObjectFingerprint::for_node(node, None)))
        .collect();
    for stale in [false, true] {
        if stale {
            for fingerprint in fingerprints.values_mut() {
                fingerprint.paint.resource_revision = u64::MAX;
                fingerprint.paint.material = 123;
            }
        }
        let mut expected = HashMap::new();
        collect_display_entries(&tree, 0.0, 0.0, None, None, &mut expected);
        let mut actual = HashMap::new();
        collect_display_entries_with_fingerprints(
            &tree,
            0.0,
            0.0,
            None,
            None,
            &mut actual,
            Some(&|id| fingerprints.get(&id)),
        );
        assert_eq!(actual, expected, "stale resources: {stale}");
        let mut index = batch_index::BatchIndex::default();
        index.rebuild(&tree, 0.0, 0.0, &expected);
        actual.clear();
        assert!(index.collect_dirty_entries_with_fingerprints(
            &tree,
            &HashSet::from([2]),
            &mut actual,
            Some(&|id| fingerprints.get(&id))
        ));
        assert!(
            actual
                .iter()
                .all(|(key, entry)| expected.get(key) == Some(entry))
        );
    }
}

#[test]
#[ignore = "release-only shared retained/display fingerprint benchmark"]
fn shared_retained_display_fingerprint_benchmark() {
    let mut tree = node(1, "column", 0.0, 0.0, 240.0, 20480.0);
    for index in 0..1024 {
        let mut text = node(index + 2, "text", 0.0, index as f32 * 20.0, 240.0, 20.0);
        text.attributes
            .insert(Prop::Content, format!("Label {index}"));
        tree.children.push(text);
    }
    let fingerprints: HashMap<_, _> = std::iter::once(&tree)
        .chain(tree.children.iter())
        .map(|node| (node.id, RenderObjectFingerprint::for_node(node, None)))
        .collect();
    let mut entries = HashMap::new();
    let start = std::time::Instant::now();
    for _ in 0..100 {
        entries.clear();
        collect_display_entries(&tree, 0.0, 0.0, None, None, &mut entries);
        std::hint::black_box(&entries);
    }
    let fresh = start.elapsed();
    let start = std::time::Instant::now();
    for _ in 0..100 {
        entries.clear();
        collect_display_entries_with_fingerprints(
            &tree,
            0.0,
            0.0,
            None,
            None,
            &mut entries,
            Some(&|id| fingerprints.get(&id)),
        );
        std::hint::black_box(&entries);
    }
    let shared = start.elapsed();
    eprintln!("display entries: 1025 nodes, 100 collections: fresh {fresh:?}, shared {shared:?}");
}

#[test]
fn text_shadow_changes_dirty_text_paint_and_damage_its_whole_extent() {
    let shadow = mesh_core_elements::TextShadow {
        offset_x: 60.0,
        offset_y: 50.0,
        blur_radius: 4.0,
        color: Color::BLACK,
        follows_color: false,
    };
    let mut root = node(1, "box", 0.0, 0.0, 200.0, 200.0);
    root.computed_style.background_color = Color::TRANSPARENT;
    let mut text = node(2, "text", 20.0, 20.0, 40.0, 20.0);
    text.computed_style.background_color = Color::TRANSPARENT;
    text.attributes.insert(Prop::Content, "Hi".into());
    root.children.push(text);
    let mut list = RetainedDisplayList::default();
    list.update(&root, 200, 200, false, true);

    let before = RenderObjectFingerprint::for_node(&root.children[0], None);
    let signature = primitive_signature(&root.children[0], DisplayPrimitiveSlot::Text);
    root.children[0].computed_style.text_shadows = Arc::from([shadow]);
    let after = RenderObjectFingerprint::for_node(&root.children[0], Some(&before));
    let mut dirty = RenderObjectDirtySummary::default();
    assert!(dirty.add_fingerprint_diff(&before, &after));
    assert_eq!(dirty.text, 1);
    assert_ne!(primitive_signature(&root.children[0], DisplayPrimitiveSlot::Text), signature);

    let covers = |list: &RetainedDisplayList, x: u32, y: u32| {
        list.damage_rects().iter().any(|rect| {
            (rect.x..rect.x + rect.width).contains(&x) && (rect.y..rect.y + rect.height).contains(&y)
        })
    };
    // The shadow of the box's bottom-right corner, blurred a few pixels past it.
    let (shadow_x, shadow_y) = (20 + 40 + 60 + 4, 20 + 20 + 50 + 4);
    list.update(&root, 200, 200, false, false);
    assert!(covers(&list, shadow_x, shadow_y), "{:?}", list.damage_rects());

    root.children[0].computed_style.text_shadows = mesh_core_elements::TextShadow::empty_list();
    list.update(&root, 200, 200, false, false);
    assert!(covers(&list, shadow_x, shadow_y), "removing the shadow repaints where it was");

    root.children[0].tag = "box".into();
    root.children[0].computed_style.text_shadows = Arc::from([shadow]);
    let boxed = build_paint_node(&root.children[0], 0.0, 0.0);
    assert!(boxed.style.text_shadows.is_empty(), "only text paints text shadows");
}

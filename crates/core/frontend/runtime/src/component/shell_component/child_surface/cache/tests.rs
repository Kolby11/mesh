use super::*;
use mesh_core_elements::style::{BoxShadow, Color, Overflow, Position};

fn keyed(tag: &str, key: &str, (x, y, width, height): (f32, f32, f32, f32)) -> WidgetNode {
    let mut node = WidgetNode::new(tag);
    node.set_mesh_key(key);
    node.layout = LayoutRect {
        x,
        y,
        width,
        height,
    };
    node
}

fn shadow(blur_radius: f32) -> BoxShadow {
    BoxShadow {
        offset_x: 0.0,
        offset_y: 4.0,
        blur_radius,
        spread_radius: 1.0,
        color: Color {
            r: 0,
            g: 0,
            b: 0,
            a: 160,
        },
        inset: false,
    }
}

/// A trigger and an open popover whose rows sit in a clipping viewport,
/// as the launcher's results do. Rows carry shadows the viewport clips.
fn launcher(rows: usize) -> WidgetNode {
    let mut root = keyed("row", "root", (0.0, 0.0, 400.0, 40.0));
    let mut trigger = keyed("button", "root/trigger", (20.0, 0.0, 20.0, 20.0));
    trigger.attributes.insert(Prop::Ref, "trigger".into());
    root.children.push(trigger);
    let mut popup = keyed("popover", "root/popup", (20.0, 60.0, 300.0, 400.0));
    popup.attributes.insert(Prop::Open, "true".into());
    popup.attributes.insert(Prop::AnchorRef, "trigger".into());
    let mut search = keyed("input", "root/popup/search", (30.0, 70.0, 280.0, 30.0));
    search.computed_style.box_shadow = shadow(6.0);
    popup.children.push(search);
    let mut viewport = keyed("box", "root/popup/results", (30.0, 110.0, 280.0, 340.0));
    viewport.computed_style.overflow_y = Overflow::Hidden;
    for index in 0..rows {
        let y = 110.0 + index as f32 * 40.0;
        let mut row = keyed("button", &format!("root/popup/results/{index}"), (30.0, y, 280.0, 36.0));
        row.computed_style.box_shadow = shadow(12.0);
        row.attributes.insert(Prop::Ref, format!("row{index}"));
        row.children.push(keyed(
            "text",
            &format!("root/popup/results/{index}/label"),
            (40.0, y + 4.0, 200.0, 20.0),
        ));
        viewport.children.push(row);
    }
    popup.children.push(viewport);
    root.children.push(popup);
    root
}

fn assert_matches_full_walk(cache: &ChildSurfaceCache, root: &WidgetNode, stage: &str) {
    let (mut requests, mut diagnostics) = (Vec::new(), Vec::new());
    collect_child_surface_requests_with_diagnostics(root, root, &mut requests, &mut diagnostics);
    assert_eq!(cache.requests(), requests, "{stage}");
    assert_eq!(cache.diagnostics(), diagnostics, "{stage}");
}

fn row_label(root: &mut WidgetNode, row: usize) -> &mut WidgetNode {
    &mut root.children[1].children[1].children[row].children[0]
}

#[test]
fn popover_padding_skips_rows_inside_a_covered_clip() {
    let mut visits = Vec::new();
    for rows in [16, 1024] {
        let root = launcher(rows);
        let snapshot = FrameSnapshot::complete(&root, 1, None).unwrap();
        let mut cache = ChildSurfaceCache::default();
        cache.update(&root, Some(&snapshot), &HashSet::new(), true, 1, &|_| None);
        assert_matches_full_walk(&cache, &root, "rebuild");
        assert_ne!(cache.requests()[0].content_padding, (0, 0, 0, 0));

        let mut root = root;
        let label = row_label(&mut root, 3);
        label.layout.width += 10.0;
        let changed = label.id;
        let next = FrameSnapshot::complete(&root, 2, Some(&snapshot)).unwrap();
        let scope = mesh_core_elements::frame_work::Scope::new(true);
        cache.update(&root, Some(&next), &HashSet::from([changed]), false, 2, &|_| None);
        visits.push(scope.snapshot()["child_surface_requests"]);
        drop(scope);
        assert_matches_full_walk(&cache, &root, "row patch");
    }
    assert_eq!(visits[0], visits[1]);
}

#[test]
fn popover_padding_keeps_fixed_descendants_of_clipped_rows() {
    let mut root = launcher(32);
    let label = row_label(&mut root, 20);
    label.computed_style.position = Position::Fixed;
    label.layout.y = 900.0;
    label.computed_style.box_shadow = shadow(20.0);
    let snapshot = FrameSnapshot::complete(&root, 1, None).unwrap();
    let mut cache = ChildSurfaceCache::default();
    cache.update(&root, Some(&snapshot), &HashSet::new(), true, 1, &|_| None);
    assert_matches_full_walk(&cache, &root, "fixed at rebuild");
    let escaped = cache.requests()[0].content_padding;

    // A row that becomes fixed without a structural change still escapes.
    let label = row_label(&mut root, 20);
    label.computed_style.position = Position::Static;
    let unfixed = label.id;
    let next = FrameSnapshot::complete(&root, 2, Some(&snapshot)).unwrap();
    cache.update(&root, Some(&next), &HashSet::from([unfixed]), false, 2, &|_| None);
    assert_matches_full_walk(&cache, &root, "unfixed");
    assert_ne!(cache.requests()[0].content_padding, escaped);

    let label = row_label(&mut root, 20);
    label.computed_style.position = Position::Fixed;
    let refixed = label.id;
    let last = FrameSnapshot::complete(&root, 3, Some(&next)).unwrap();
    cache.update(&root, Some(&last), &HashSet::from([refixed]), false, 3, &|_| None);
    assert_matches_full_walk(&cache, &root, "refixed");
    assert_eq!(cache.requests()[0].content_padding, escaped);
}

#[test]
fn popover_padding_follows_descendant_shadows_outside_the_clip() {
    let mut root = launcher(64);
    let snapshot = FrameSnapshot::complete(&root, 1, None).unwrap();
    let mut cache = ChildSurfaceCache::default();
    cache.update(&root, Some(&snapshot), &HashSet::new(), true, 1, &|_| None);
    let before = cache.requests()[0].content_padding;
    let search = &mut root.children[1].children[0];
    search.computed_style.box_shadow = shadow(30.0);
    let changed = search.id;
    let next = FrameSnapshot::complete(&root, 2, Some(&snapshot)).unwrap();
    cache.update(&root, Some(&next), &HashSet::from([changed]), false, 2, &|_| None);
    assert_matches_full_walk(&cache, &root, "search shadow");
    assert_ne!(cache.requests()[0].content_padding, before);
}

#[test]
fn popover_triggers_follow_reference_changes_without_indexing_every_name() {
    let mut root = launcher(8);
    let mut snapshot = FrameSnapshot::complete(&root, 1, None).unwrap();
    let mut cache = ChildSurfaceCache::default();
    cache.update(&root, Some(&snapshot), &HashSet::new(), true, 1, &|_| None);
    assert_matches_full_walk(&cache, &root, "initial");
    assert_eq!(cache.references.len(), 1);
    let stages: [(&str, fn(&mut WidgetNode) -> NodeId); 5] = [
        ("unrelated rename", |root| {
            let row = &mut root.children[1].children[1].children[5];
            row.attributes.insert(Prop::Ref, "renamed".into());
            row.id
        }),
        ("trigger renamed", |root| {
            let trigger = &mut root.children[0];
            trigger.attributes.insert(Prop::Ref, "other".into());
            trigger.id
        }),
        ("later node takes the reference", |root| {
            let search = &mut root.children[1].children[0];
            search.attributes.insert(Prop::Ref, "trigger".into());
            search.id
        }),
        ("earlier node takes the reference", |root| {
            let trigger = &mut root.children[0];
            trigger.attributes.insert(Prop::Ref, "trigger".into());
            trigger.id
        }),
        ("popover anchors elsewhere", |root| {
            let popup = &mut root.children[1];
            popup.attributes.insert(Prop::AnchorRef, "row2".into());
            popup.id
        }),
    ];
    for (revision, (stage, change)) in (2..).zip(stages) {
        let changed = change(&mut root);
        snapshot = FrameSnapshot::complete(&root, revision, Some(&snapshot)).unwrap();
        cache.update(&root, Some(&snapshot), &HashSet::from([changed]), false, revision, &|_| None);
        assert_matches_full_walk(&cache, &root, stage);
    }
    assert_eq!(cache.requests()[0].popover_trigger.as_ref().unwrap().reference, "row2");
}

#[test]
fn dirty_siblings_share_their_ancestor_walk() {
    let mut root = keyed("row", "root", (0.0, 0.0, 400.0, 40.0));
    let mut group = keyed("row", "group", (0.0, 0.0, 400.0, 40.0));
    let mut dirty = HashSet::from([root.id, group.id]);
    for index in 0..10 {
        let tile = keyed("button", &format!("tile{index}"), (0.0, 0.0, 40.0, 40.0));
        dirty.insert(tile.id);
        group.children.push(tile);
    }
    root.children.push(group);
    let frame = FrameSnapshot::complete(&root, 1, None).unwrap();
    let mut cache = ChildSurfaceCache::default();
    cache.update(&root, Some(&frame), &HashSet::new(), true, 1, &|_| None);
    let scope = mesh_core_elements::frame_work::Scope::new(true);
    cache.update(&root, Some(&frame), &dirty, false, 2, &|_| None);
    assert_eq!(scope.snapshot()["child_surface_requests"], 12);
    drop(scope);
    assert_matches_full_walk(&cache, &root, "shared ancestors");
}

#[test]
fn batched_dirty_paths_include_subtree_and_anchor_changes() {
    let mut root = launcher(12);
    let frame = FrameSnapshot::complete(&root, 1, None).unwrap();
    let mut cache = ChildSurfaceCache::default();
    cache.update(&root, Some(&frame), &HashSet::new(), true, 1, &|_| None);
    root.children[0].layout.x += 8.0;
    let mut dirty = HashSet::from([root.children[0].id]);
    for row in 0..12 {
        let label = row_label(&mut root, row);
        label.layout.width += 5.0;
        dirty.insert(label.id);
    }
    let next = FrameSnapshot::complete(&root, 2, Some(&frame)).unwrap();
    cache.update(&root, Some(&next), &dirty, false, 2, &|_| None);
    assert_matches_full_walk(&cache, &root, "batch");
}

#[test]
fn closed_popup_ignores_outer_geometry_until_it_reopens() {
    let mut root = launcher(4);
    root.children[1].attributes.insert(Prop::Open, "false".into());
    let label = row_label(&mut root, 1);
    label.computed_style.position = Position::Absolute;
    let snapshot = FrameSnapshot::complete(&root, 1, None).unwrap();
    let mut cache = ChildSurfaceCache::default();
    cache.update(&root, Some(&snapshot), &HashSet::new(), true, 1, &|_| None);
    assert_matches_full_walk(&cache, &root, "closed");
    root.layout.width += 20.0;
    root.children[0].layout.x += 8.0;
    let dirty = HashSet::from([root.id, root.children[0].id]);
    let scope = mesh_core_elements::frame_work::Scope::new(true);
    cache.update(&root, Some(&snapshot), &dirty, false, 2, &|_| None);
    assert_eq!(scope.snapshot()["child_surface_requests"], 2);
    drop(scope);
    root.children[1].attributes.insert(Prop::Open, "true".into());
    let next = FrameSnapshot::complete(&root, 3, Some(&snapshot)).unwrap();
    let dirty = HashSet::from([root.children[1].id]);
    cache.update(&root, Some(&next), &dirty, false, 3, &|_| None);
    assert_matches_full_walk(&cache, &root, "reopened");
    assert_eq!(cache.requests().len(), 1);
}

/// A desktop widget dragged past the surface's edge: an absolutely placed
/// card whose absolutely placed controls escape with it. The card's copy
/// paints the controls, so they get no copies of their own; once the card is
/// back inside, the controls that still escape are copied again.
#[test]
fn escaping_descendants_of_a_copied_overflow_node_are_not_copied_again() {
    let mut root = keyed("column", "root", (0.0, 0.0, 400.0, 300.0));
    let mut card = keyed("box", "root/card", (250.0, 200.0, 200.0, 150.0));
    card.computed_style.position = Position::Absolute;
    let mut chrome = keyed("box", "root/card/chrome", (250.0, 200.0, 200.0, 150.0));
    chrome.computed_style.position = Position::Absolute;
    let mut pill = keyed("box", "root/card/chrome/pill", (260.0, 310.0, 120.0, 30.0));
    pill.computed_style.position = Position::Absolute;
    chrome.children.push(pill);
    card.children.push(chrome);
    root.children.push(card);
    let mut aside = keyed("box", "root/aside", (380.0, 10.0, 60.0, 20.0));
    aside.computed_style.position = Position::Absolute;
    root.children.push(aside);

    let snapshot = FrameSnapshot::complete(&root, 1, None).unwrap();
    let mut cache = ChildSurfaceCache::default();
    cache.update(&root, Some(&snapshot), &HashSet::new(), true, 1, &|_| None);
    assert_matches_full_walk(&cache, &root, "card escapes");
    let keys: Vec<_> = cache.requests().iter().map(|request| request.node_key.as_str()).collect();
    assert_eq!(keys, ["root/card", "root/aside"]);

    // The card moves back inside; only its pill still hangs over the edge.
    let card = &mut root.children[0];
    card.layout = LayoutRect { x: 100.0, y: 20.0, width: 200.0, height: 150.0 };
    card.children[0].layout = card.layout;
    card.children[0].children[0].layout = LayoutRect { x: 110.0, y: 290.0, width: 120.0, height: 30.0 };
    let dirty = HashSet::from([card.id, card.children[0].id, card.children[0].children[0].id]);
    let next = FrameSnapshot::complete(&root, 2, Some(&snapshot)).unwrap();
    cache.update(&root, Some(&next), &dirty, false, 2, &|_| None);
    assert_matches_full_walk(&cache, &root, "card inside");
    let keys: Vec<_> = cache.requests().iter().map(|request| request.node_key.as_str()).collect();
    assert_eq!(keys, ["root/card/chrome/pill", "root/aside"]);
}

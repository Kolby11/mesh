use super::super::*;
use super::common::parse_fixture_style;
use crate::Prop;
use crate::tree::{NodeState, WidgetNode};
use mesh_core_theme::{ContextSetId, ContextWrites};
use crate::style::Display;

const FIXTURE: &str = r#"<style>
.clock { flex-direction: row; gap: 4px; }
@context (orientation: vertical) { .clock { flex-direction: column; } }
@context (form: glyph) and (density: compact) { .clock { gap: 0px; } }
@container (min-width: 200px) { @context (glyphs: label) { .clock { padding: 6px; } } }
</style>"#;

fn writes(json: serde_json::Value) -> mesh_core_theme::ContextWritesId {
    let (writes, errors) = ContextWrites::from_json(&json);
    assert!(errors.is_empty(), "{errors:?}");
    writes.intern()
}

fn classed(tag: &str, class: &str) -> WidgetNode {
    let mut node = WidgetNode::new(tag);
    node.attributes.insert(Prop::Class, class.into());
    node
}

/// surface > [ box.clock, box.region > box.clock ]
fn tree() -> WidgetNode {
    let mut root = WidgetNode::new("surface");
    root.children.push(classed("box", "clock"));
    let mut region = classed("box", "region");
    region.children.push(classed("box", "clock"));
    root.children.push(region);
    root
}

fn wide() -> StyleContext {
    StyleContext {
        container_width: 400.0,
        container_height: 100.0,
    }
}

fn restyle(root: &mut WidgetNode, theme: &mesh_core_theme::Theme, index: &mut Option<StyleRuleIndex>) {
    let rules = parse_fixture_style(FIXTURE);
    StyleResolver::new(theme)
        .with_finalized_memo_styles(true)
        .restyle_subtree_children_cached(root, &rules, wide(), index);
}

#[test]
fn context_rules_match_only_where_the_inherited_set_satisfies_them() {
    let theme = mesh_core_theme::default_theme();
    let mut root = tree();
    root.children[1].set_context_writes(writes(serde_json::json!({
        "orientation": "vertical", "form": "glyph", "density": "compact"
    })));
    restyle(&mut root, &theme, &mut None);

    let outside = &root.children[0].computed_style;
    assert_eq!(outside.direction, FlexDirection::Row);
    assert_eq!(outside.gap, 4.0);
    assert_eq!(outside.context, ContextSetId::DEFAULT);

    let region = &root.children[1];
    let inside = &region.children[0].computed_style;
    assert_eq!(inside.direction, FlexDirection::Column);
    assert_eq!(inside.gap, 0.0);
    assert_eq!(inside.context, region.computed_style.context);
    assert_ne!(inside.context, ContextSetId::DEFAULT);
    assert_eq!(inside.padding.left, 0.0);
}

#[test]
fn a_root_context_change_restyles_descendants_through_inheritance() {
    let theme = mesh_core_theme::default_theme();
    let mut root = tree();
    let mut index = None;
    root.seed_root_context(writes(serde_json::json!({ "edge": "top" })));
    restyle(&mut root, &theme, &mut index);
    assert_eq!(root.children[0].computed_style.direction, FlexDirection::Row);
    assert_eq!(root.children[1].children[0].computed_style.padding.left, 0.0);

    root.seed_root_context(writes(serde_json::json!({
        "edge": "left", "orientation": "vertical", "glyphs": ["ascii", "label"]
    })));
    restyle(&mut root, &theme, &mut index);
    for clock in [&root.children[0], &root.children[1].children[0]] {
        assert_eq!(clock.computed_style.direction, FlexDirection::Column);
        assert_eq!(clock.computed_style.padding.left, 6.0);
        assert_eq!(clock.computed_style.context, root.computed_style.context);
    }

    // The same set again is the same id: every style is reused as is.
    let before = root.clone();
    root.seed_root_context(writes(serde_json::json!({
        "glyphs": ["ascii", "label"], "orientation": "vertical", "edge": "left"
    })));
    restyle(&mut root, &theme, &mut index);
    assert_eq!(root.children[0].computed_style, before.children[0].computed_style);
}

#[test]
fn compile_time_resolution_agrees_with_the_retained_restyle() {
    let theme = mesh_core_theme::default_theme();
    let rules = parse_fixture_style(FIXTURE);
    let index = StyleRuleIndex::new(&rules);
    let root_writes = writes(serde_json::json!({
        "orientation": "vertical", "form": "glyph", "density": "compact", "glyphs": "label"
    }));
    let mut root = tree();
    root.seed_root_context(root_writes);
    restyle(&mut root, &theme, &mut None);
    let retained = &root.children[0].computed_style;

    let resolver = StyleResolver::new(&theme);
    let built = resolver.resolve_node_style_for_module_indexed_with_parent_style(
        &rules,
        &index,
        "box",
        &["clock".to_string()],
        None,
        wide(),
        NodeState::default(),
        None,
        Some(&root.computed_style),
    );
    assert_eq!(built.direction, retained.direction);
    assert_eq!(built.gap, retained.gap);
    assert_eq!(built.padding, retained.padding);
    assert_eq!(built.context, retained.context);

    // A node built without a parent takes the surface root's ambient set.
    let _ambient = AmbientContextGuard::enter(root.computed_style.context);
    let orphan = resolver.resolve_node_style_for_module_indexed_with_parent_style(
        &rules,
        &index,
        "box",
        &["clock".to_string()],
        None,
        wide(),
        NodeState::default(),
        None,
        None,
    );
    assert_eq!(orphan.direction, FlexDirection::Column);
    assert_eq!(orphan.context, retained.context);
}

#[test]
fn a_node_whose_writes_change_restyles_only_its_subtree() {
    let theme = mesh_core_theme::default_theme();
    let mut root = tree();
    let mut index = None;
    restyle(&mut root, &theme, &mut index);
    assert_eq!(root.children[1].children[0].computed_style.direction, FlexDirection::Row);

    let scope = crate::frame_work::Scope::new(true);
    root.children[1].set_context_writes(writes(serde_json::json!({ "orientation": "vertical" })));
    restyle(&mut root, &theme, &mut index);
    assert_eq!(root.children[0].computed_style.direction, FlexDirection::Row);
    assert_eq!(root.children[1].children[0].computed_style.direction, FlexDirection::Column);
    // The region and its clock re-resolve; the sibling clock is reused.
    assert_eq!(scope.snapshot()["style_resolve"], 2);
}

#[test]
fn priority_hides_content_above_the_context_budget() {
    let theme = mesh_core_theme::default_theme();
    let mut root = WidgetNode::new("surface");
    for tier in ["essential", "useful", "detail"] {
        let mut node = classed("text", tier);
        node.attributes.insert(Prop::Priority, tier.into());
        root.children.push(node);
    }
    root.children.push(classed("text", "untagged"));
    let shown = |root: &WidgetNode| {
        root.children
            .iter()
            .map(|node| node.computed_style.display != Display::None)
            .collect::<Vec<_>>()
    };
    let mut index = None;

    // regular × regular gives the `useful` budget.
    restyle(&mut root, &theme, &mut index);
    assert_eq!(shown(&root), [true, true, false, true]);

    root.seed_root_context(writes(serde_json::json!({ "form": "glyph" })));
    restyle(&mut root, &theme, &mut index);
    assert_eq!(shown(&root), [true, false, false, true]);

    root.seed_root_context(writes(serde_json::json!({ "content": "detail" })));
    restyle(&mut root, &theme, &mut index);
    assert_eq!(shown(&root), [true, true, true, true]);
}

#[test]
fn theme_token_layers_reach_a_subtree_whose_set_differs_from_the_root() {
    let pack = mesh_core_theme::parse_theme_css(
        "pack",
        "Pack",
        ":root { --spacing-md: 12px; } @context (density: compact) { :root { --spacing-md: 6px; } }",
    )
    .unwrap();
    let mut theme = mesh_core_theme::Theme::compose_layers(
        &mesh_core_theme::default_theme(),
        &pack,
        "@me/pack:pack",
        "dark",
        Vec::new(),
        &Default::default(),
    )
    .unwrap();
    theme.set_root_context(&ContextWrites::default());
    let rules = parse_fixture_style("<style>.clock { gap: var(--spacing-md); }</style>");
    let mut root = tree();
    root.children[1].set_context_writes(writes(serde_json::json!({ "density": "compact" })));
    StyleResolver::new(&theme)
        .with_finalized_memo_styles(true)
        .restyle_subtree_children_cached(&mut root, &rules, wide(), &mut None);
    assert_eq!(root.children[0].computed_style.gap, 12.0);
    assert_eq!(root.children[1].children[0].computed_style.gap, 6.0);

    // Folded at the root, the same layer needs no per-node definition.
    theme.set_root_context(&{
        let (writes, _) = ContextWrites::from_json(&serde_json::json!({ "density": "compact" }));
        writes
    });
    let mut root = tree();
    root.seed_root_context(theme.root_context());
    StyleResolver::new(&theme)
        .with_finalized_memo_styles(true)
        .restyle_subtree_children_cached(&mut root, &rules, wide(), &mut None);
    assert_eq!(root.children[0].computed_style.gap, 6.0);
    assert!(root.children[0].computed_style.custom_properties.is_empty());
}

#[test]
fn text_transform_and_font_features_inherit_and_change_the_shaped_text() {
    let theme = mesh_core_theme::default_theme();
    let rules = parse_fixture_style(
        r#"<style>
        .label { text-transform: uppercase; font-feature-settings: "tnum", "liga" 0; }
        .plain { text-transform: none; }
        </style>"#,
    );
    let mut root = WidgetNode::new("surface");
    let mut label = classed("row", "label");
    label.children.push(WidgetNode::new("text"));
    let mut attributed = WidgetNode::new("text");
    attributed.attributes.insert(Prop::FontFeatures, "zero".into());
    label.children.push(attributed);
    label.children.push(classed("text", "plain"));
    root.children.push(label);
    StyleResolver::new(&theme).restyle_subtree_children_cached(&mut root, &rules, wide(), &mut None);

    let [inherited, attributed, plain] = &root.children[0].children[..] else {
        panic!("three text nodes");
    };
    assert_eq!(inherited.shaped_text("Wi-Fi off"), "WI-FI OFF");
    assert_eq!(inherited.shaping_features(), "tnum,liga=0");
    assert_eq!(attributed.shaping_features(), "zero");
    assert_eq!(plain.shaped_text("Wi-Fi off"), "Wi-Fi off");
    assert_eq!(plain.shaping_features(), "tnum,liga=0");
    assert_eq!(
        crate::style::TextTransform::Capitalize.apply("it's about 5 o'clock"),
        "It's About 5 O'clock"
    );
}

#[test]
fn equal_custom_property_maps_share_storage_while_alive() {
    let map = |value: &str| {
        std::collections::HashMap::from_iter([(
            "--accent".to_owned(),
            mesh_core_component::style::StyleValue::Literal(value.to_owned()),
        )])
    };
    let first = crate::style::CustomProperties::new(map("red"));
    let second = crate::style::CustomProperties::new(map("red"));
    let other = crate::style::CustomProperties::new(map("blue"));
    assert!(first.ptr_eq(&second));
    assert!(first != other);
    // Values built on another thread are equal without sharing storage.
    let remote = std::thread::spawn(move || {
        crate::style::CustomProperties::new(std::collections::HashMap::from_iter([(
            "--accent".to_owned(),
            mesh_core_component::style::StyleValue::Literal("red".to_owned()),
        )]))
    })
    .join()
    .unwrap();
    assert!(!first.ptr_eq(&remote));
    assert_eq!(first, remote);
}

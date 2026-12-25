use super::super::index::*;
use super::super::state::*;
use super::super::*;
use super::common::*;
use crate::Prop;
use crate::tree::{NodeState, WidgetNode};
use mesh_core_component::style::{Declaration, Selector, StyleRule, StyleValue};
use mesh_core_theme::{Theme, TokenValue};
use std::collections::HashMap;

#[test]
fn icon_axes_use_the_final_custom_property_cascade() {
    let mut theme = mesh_core_theme::default_theme();
    theme
        .tokens_mut()
        .insert("icon.optical-size".into(), TokenValue::Number(24.0));
    let resolver = StyleResolver::new(&theme);
    let mut parent = WidgetNode::new("box");
    parent.attributes.insert(Prop::Style, "--icon-grade: -25".into());
    let mut icon = WidgetNode::new("icon");
    icon.attributes.insert(
        Prop::Style,
        "--icon-fill: var(--fill); --fill: 0.75; --icon-weight: 600; --icon-optical-size: NaN".into(),
    );
    parent.children.push(icon);
    parent.children.push(WidgetNode::new("icon"));

    let rules = [];
    let index = StyleRuleIndex::new(&rules);
    resolver.restyle_subtree_with_index(&mut parent, &rules, &index, StyleContext::default(), None);

    let style = &parent.children[0].computed_style;
    assert_eq!(style.icon_fill, Some(0.75));
    assert_eq!(style.icon_weight, Some(600.0));
    assert_eq!(style.icon_grade, Some(-25.0));
    assert_eq!(style.icon_optical_size, None);
    let defaulted = &parent.children[1].computed_style;
    assert_eq!(defaulted.icon_fill, None);
    assert_eq!(defaulted.icon_grade, Some(-25.0));
    assert_eq!(defaulted.icon_optical_size, Some(24.0));
}

#[test]
fn cached_theme_token_value_matches_theme_lookup() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);

    match resolver.cached_theme_token_value("--color-primary") {
        CachedThemeTokenValue::String(value) => assert_eq!(
            Some(value.as_ref()),
            theme.token("color.primary").and_then(|value| match value {
                TokenValue::String(value) => Some(value.as_str()),
                TokenValue::Number(_) | TokenValue::Bool(_) => None,
            })
        ),
        CachedThemeTokenValue::Number(_)
        | CachedThemeTokenValue::Bool(_)
        | CachedThemeTokenValue::Error(_)
        | CachedThemeTokenValue::Missing => panic!("expected string color token"),
    }
    assert!(
        resolver
            .cached_theme_token_value("--definitely-missing")
            .is_missing()
    );
}

#[test]
fn cached_inline_styles_preserve_values_and_parse_diagnostics() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let rules = Vec::new();
    let index = StyleRuleIndex::new(&rules);
    let classes = Vec::new();

    for (source, expected_left) in [
        ("left: 12px; top: 8px;", 12.0),
        ("left: 42px; top: 8px;", 42.0),
        ("left: 12px; top: 8px;", 12.0),
    ] {
        let style = resolver.resolve_node_style_for_module_indexed_with_inline_style(
            &rules,
            &index,
            "box",
            &classes,
            None,
            Some(source),
            StyleContext::default(),
            NodeState::default(),
            Some("@test/inline-style-cache"),
        );
        assert_eq!(style.inset_left, Some(expected_left));
    }

    let mut invalid = crate::tree::WidgetNode::new("box");
    invalid.attributes.insert(Prop::Style, "left: {;".into());
    let (_, first_diagnostics) = resolver.resolve_node_style_with_diagnostics_for_node_indexed(
        &rules,
        &index,
        &mut invalid,
        StyleContext::default(),
    );
    let (_, cached_diagnostics) = resolver.resolve_node_style_with_diagnostics_for_node_indexed(
        &rules,
        &index,
        &mut invalid,
        StyleContext::default(),
    );
    assert!(!first_diagnostics.is_empty());
    assert_eq!(cached_diagnostics, first_diagnostics);
}

#[test]
fn state_to_rules_multiple_rules_for_same_bit() {
    let rules = vec![rule_with_state("hover"), rule_with_state("hover")];
    let index = StyleRuleIndex::new(&rules);

    let result = index.rules_for_state_bit(STATE_HOVERED);
    assert_eq!(result.len(), 2);
    assert!(result.contains(&0));
    assert!(result.contains(&1));
}

#[test]
fn custom_properties_inherit_through_initial_style_resolution() {
    let theme = mesh_core_theme::default_theme();
    let rules = vec![
        StyleRule {
            selector: Selector::Class("parent".into()),
            declarations: vec![Declaration {
                property: "--accent".into(),
                value: StyleValue::Literal("#123456".into()),
            }],
            container_query: None,
            context: None,
        },
        StyleRule {
            selector: Selector::Tag("text".into()),
            declarations: vec![Declaration {
                property: "color".into(),
                value: StyleValue::Var("--accent".into()),
            }],
            container_query: None,
            context: None,
        },
    ];
    let index = StyleRuleIndex::new(&rules);
    let resolver = StyleResolver::new(&theme);
    let parent_classes = vec!["parent".to_string()];
    let parent = resolver.resolve_node_style_for_module_indexed_with_parent_style(
        &rules,
        &index,
        "box",
        &parent_classes,
        None,
        StyleContext::default(),
        NodeState::default(),
        None,
        None,
    );
    let child = resolver.resolve_node_style_for_module_indexed_with_parent_style(
        &rules,
        &index,
        "text",
        &[],
        None,
        StyleContext::default(),
        NodeState::default(),
        None,
        Some(&parent),
    );

    assert_eq!(
        child.custom_properties.get("--accent"),
        Some(&StyleValue::Literal("#123456".into()))
    );
    assert_eq!(child.color, Color::from_css("#123456").unwrap());

    let mut node = WidgetNode::new("text");
    node.computed_style = child;
    let (diagnostic_style, diagnostics) = resolver
        .resolve_node_style_with_diagnostics_for_node_indexed(
            &rules,
            &index,
            &mut node,
            StyleContext::default(),
        );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert_eq!(diagnostic_style.color, node.computed_style.color);
    assert_eq!(
        diagnostic_style.custom_properties,
        node.computed_style.custom_properties
    );
}

#[test]
fn typed_theme_values_are_shared_across_resolvers_and_detach_after_mutation() {
    let mut theme = Theme::new("typed-values", "Typed values");
    theme.tokens_mut().extend([
        ("color.primary".into(), TokenValue::String("#123456".into())),
        ("spacing.base".into(), TokenValue::String("12px".into())),
    ]);
    let first = StyleResolver::new(&theme);
    let CachedThemeTokenValue::String(first_value) =
        first.cached_theme_token_value("--color-primary")
    else {
        panic!("expected string");
    };
    let second = StyleResolver::new(&theme);
    let CachedThemeTokenValue::String(second_value) =
        second.cached_theme_token_value("--color-primary")
    else {
        panic!("expected string");
    };
    assert_eq!(first_value.as_ptr(), second_value.as_ptr());
    assert_eq!(
        second_value.color,
        crate::style::parse::ColorValue::Color(Color::from_css("#123456").unwrap())
    );
    assert_eq!(
        second.resolve_number_with_variables(
            &StyleValue::Var("--spacing-base".into()),
            &HashMap::default()
        ),
        12.0
    );
    drop(first);
    drop(second);
    theme
        .tokens_mut()
        .insert("color.primary".into(), TokenValue::String("#abcdef".into()));
    let next = StyleResolver::new(&theme);
    assert_eq!(
        next.resolve_color_with_variables(
            &StyleValue::Var("--color-primary".into()),
            &HashMap::default()
        ),
        Color::from_css("#abcdef").unwrap()
    );
    let variables = HashMap::from_iter([
        (
            "--color-primary".into(),
            StyleValue::Literal("#fedcba".into()),
        ),
        ("--spacing-base".into(), StyleValue::Literal("24px".into())),
    ]);
    assert_eq!(
        next.resolve_color_with_variables(&StyleValue::Var("--color-primary".into()), &variables),
        Color::from_css("#fedcba").unwrap()
    );
    assert_eq!(
        next.resolve_number_with_variables(&StyleValue::Var("--spacing-base".into()), &variables),
        24.0
    );
}

#[test]
fn shared_typed_theme_value_cache_is_bounded() {
    let theme = Theme::new("bounded-values", "Bounded values");
    let resolver = StyleResolver::new(&theme);
    for index in 0..MAX_SHARED_THEME_VALUES + 100 {
        assert!(
            resolver
                .cached_theme_token_value(&format!("--missing-{index}"))
                .is_missing()
        );
    }
    SHARED_THEME_VALUE_CACHE.with(|cache| {
        assert_eq!(
            cache.borrow_mut().get(&theme.revision()).unwrap().len(),
            MAX_SHARED_THEME_VALUES
        );
    });
    for index in 0..MAX_SHARED_THEME_REVISIONS + 5 {
        let theme = Theme::new(format!("revision-{index}"), "Revision");
        StyleResolver::new(&theme).cached_theme_token_value("--absent");
    }
    SHARED_THEME_VALUE_CACHE
        .with(|cache| assert_eq!(cache.borrow().len(), MAX_SHARED_THEME_REVISIONS));
    assert!(
        StyleResolver::new(&theme)
            .cached_theme_token_value("--absent")
            .is_missing()
    );
}

#[test]
fn user_part_cascade_respects_module_and_explicit_exposure() {
    let mut theme = Theme::new("parts", "Parts");
    theme.set_user_stylesheet("@mesh/bar::part(glyph) { --size: 23px; width: var(--size); opacity: .3; } @mesh/bar::part(glyph) { opacity: .6; } @mesh/bar::part(glyph):hover { width: 42px; }").unwrap();
    let rules = vec![StyleRule {
        selector: Selector::Tag("icon".into()),
        declarations: vec![Declaration {
            property: "opacity".into(),
            value: StyleValue::Literal(".8".into()),
        }],
        container_query: None,
        context: None,
    }];
    let index = StyleRuleIndex::new(&rules);
    let resolver = StyleResolver::new(&theme);
    for (module, part, hover, expected) in [
        ("@mesh/bar", Some("decoration glyph"), false, Some(23.0)),
        ("@mesh/bar", Some("glyph"), true, Some(42.0)),
        ("@other/bar", Some("glyph"), false, None),
        ("@mesh/bar", None, false, None),
        ("@mesh/bar", Some("glyph-extra"), false, None),
    ] {
        let mut node = WidgetNode::new("icon");
        node.set_module_id(module);
        node.attributes.insert(Prop::Style, "opacity: .9".into());
        if let Some(part) = part {
            node.attributes.insert(Prop::Part, part.into());
        }
        node.state.set(NodeState::HOVERED, hover);
        let (style, diagnostics) = resolver.resolve_node_style_with_diagnostics_for_node_indexed(
            &rules,
            &index,
            &mut node,
            StyleContext::default(),
        );
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        assert_eq!(
            style.width,
            expected
                .map(crate::style::Dimension::Px)
                .unwrap_or(crate::style::Dimension::Auto)
        );
        assert_eq!(style.opacity, if expected.is_some() { 0.6 } else { 0.9 });
    }
}

#[test]
fn user_part_memo_tracks_hover_exposure_and_replaced_stylesheets() {
    let mut theme = Theme::new("parts", "Parts");
    theme
        .set_user_stylesheet(
            "@mesh/bar::part(glyph) { opacity: .6; } @mesh/bar::part(glyph):hover { opacity: .2; }",
        )
        .unwrap();
    let rules = vec![];
    let index = StyleRuleIndex::new(&rules);
    let mut node = WidgetNode::new("icon");
    node.set_module_id("@mesh/bar");
    node.attributes.insert(Prop::Part, "glyph".into());
    let resolver = StyleResolver::new(&theme)
        .with_incremental_matching()
        .with_finalized_memo_styles(true);
    resolver.restyle_subtree_with_index(&mut node, &rules, &index, StyleContext::default(), None);
    assert_eq!(node.computed_style.opacity, 0.6);
    let cached = node.finalized_style.clone().unwrap();
    node.state.set(NodeState::HOVERED, true);
    assert!(!cached.same_matching_rules(
        &mut node,
        &rules,
        &index,
        StyleContext::default(),
        &resolver
    ));
    node.finalized_style_valid = false;
    resolver.restyle_subtree_with_index(&mut node, &rules, &index, StyleContext::default(), None);
    assert_eq!(node.computed_style.opacity, 0.2);
    node.attributes.remove(Prop::Part);
    assert!(!node.finalized_style.as_ref().unwrap().matches_node(&node));
    node.finalized_style_valid = false;
    resolver.restyle_subtree_with_index(&mut node, &rules, &index, StyleContext::default(), None);
    assert_eq!(node.computed_style.opacity, 1.0);
    drop(resolver);
    node.attributes.insert(Prop::Part, "glyph".into());
    let revision = theme.revision();
    assert!(
        theme
            .set_user_stylesheet(".private { opacity: .1; }")
            .is_err()
    );
    assert_eq!(theme.revision(), revision);
    theme
        .set_user_stylesheet("@mesh/bar::part(glyph) { opacity: .8; }")
        .unwrap();
    StyleResolver::new(&theme)
        .with_finalized_memo_styles(true)
        .restyle_subtree_with_index(&mut node, &rules, &index, StyleContext::default(), None);
    assert_eq!(node.computed_style.opacity, 0.8);
}

#[test]
fn paint_time_parts_resolve_host_states_without_adding_layout_children() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let component = mesh_core_component::parse_component(r#"
        <template><box /></template>
        <style>
        scroll::track { background: #123456; border-radius: 1px; }
        scroll:hover::thumb { background: #abcdef; }
        input::placeholder { color: #112233; }
        input::caret { color: #445566; width: 3px; }
        input::selection { background: #778899; }
        </style>
    "#).unwrap();
    let rules = component.style.unwrap().rules;
    let mut cache = None;
    let mut scroll = WidgetNode::new("scroll");
    scroll.state.insert(NodeState::HOVERED);
    resolver.restyle_subtree_cached(&mut scroll, &rules, StyleContext::default(), &mut cache);
    assert!(scroll.children.is_empty());
    assert_eq!(scroll.computed_style.paint_parts["track"].background_color, crate::style::Color::from_hex("#123456").unwrap());
    assert_eq!(scroll.computed_style.paint_parts["thumb"].background_color, crate::style::Color::from_hex("#abcdef").unwrap());
    let mut input = WidgetNode::new("input");
    resolver.restyle_subtree_cached(&mut input, &rules, StyleContext::default(), &mut cache);
    assert!(input.children.is_empty());
    assert_eq!(input.computed_style.paint_parts["caret"].width, crate::Dimension::Px(3.0));
    assert_eq!(input.computed_style.paint_parts["placeholder"].color, crate::style::Color::from_hex("#112233").unwrap());
    assert_eq!(input.computed_style.paint_parts["selection"].background_color, crate::style::Color::from_hex("#778899").unwrap());
}

#[test]
fn input_part_defaults_keep_the_built_in_look_and_placeholder_takes_font_style_and_opacity() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let mut cache = None;
    let mut plain = WidgetNode::new("input");
    resolver.restyle_subtree_cached(&mut plain, &[], StyleContext::default(), &mut cache);
    let host = plain.computed_style.color;
    let scaled = |factor: f32| (f32::from(host.r) * factor).round() as u8;
    let parts = &plain.computed_style.paint_parts;
    assert_eq!(parts["placeholder"].color.r, scaled(0.6));
    assert_eq!(parts["placeholder"].color.a, host.a);
    assert_eq!(parts["selection"].background_color.r, scaled(0.3));
    assert_eq!(parts["selection"].background_color.a, host.a);
    assert_eq!(parts["caret"].color, host);
    assert_eq!(parts["caret"].width, crate::Dimension::Px(2.0));

    let component = mesh_core_component::parse_component(
        "<template><box /></template><style>input::placeholder { font-style: italic; opacity: 0.5; }</style>",
    )
    .unwrap();
    let rules = component.style.unwrap().rules;
    let mut styled = WidgetNode::new("input");
    resolver.restyle_subtree_cached(&mut styled, &rules, StyleContext::default(), &mut cache);
    let placeholder = &styled.computed_style.paint_parts["placeholder"];
    assert_eq!(placeholder.font_style, crate::style::FontStyle::Italic);
    assert!((placeholder.opacity - 0.5).abs() < f32::EPSILON);
}

use super::super::*;
use crate::tree::NodeState;
use mesh_core_component::style::{Selector, StyleRule, StyleValue};

#[test]
fn padding_inline_and_block_tokens_resolve_to_computed_edges() {
    use mesh_core_component::parser::parse_component;

    let source = r#"
<template><box /></template>
<style>
.panel {
padding-inline: var(--spacing-lg);
padding-block: var(--spacing-sm);
}
</style>
"#;
    let file = parse_component(source).unwrap();
    let rules = file.style.unwrap().rules;

    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);

    let style = resolver.resolve_node_style(
        &rules,
        "div",
        &["panel".to_owned()],
        None,
        StyleContext::default(),
        NodeState::default(),
    );

    // spacing.lg = 24, spacing.sm = 8
    assert_eq!(style.padding.left, 24.0, "padding-inline left");
    assert_eq!(style.padding.right, 24.0, "padding-inline right");
    assert_eq!(style.padding.top, 8.0, "padding-block top");
    assert_eq!(style.padding.bottom, 8.0, "padding-block bottom");
}

#[test]
fn padding_shorthand_and_overrides_resolve_correctly() {
    use mesh_core_component::parser::parse_component;

    let source = r#"
<template><box /></template>
<style>
.card {
padding: 16px;
padding-top: 4px;
}
</style>
"#;
    let file = parse_component(source).unwrap();
    let rules = file.style.unwrap().rules;

    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);

    let style = resolver.resolve_node_style(
        &rules,
        "div",
        &["card".to_owned()],
        None,
        StyleContext::default(),
        NodeState::default(),
    );

    assert_eq!(style.padding.top, 4.0, "padding-top override");
    assert_eq!(style.padding.right, 16.0, "shorthand right");
    assert_eq!(style.padding.bottom, 16.0, "shorthand bottom");
    assert_eq!(style.padding.left, 16.0, "shorthand left");
}

#[test]
fn padding_margin_four_value_shorthands_expand_to_edges() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let rules = vec![StyleRule {
        selector: Selector::Class("card".to_string()),
        declarations: vec![
            mesh_core_component::style::Declaration {
                property: "padding".to_string(),
                value: StyleValue::Literal("1px 2px 3px 4px".to_string()),
            },
            mesh_core_component::style::Declaration {
                property: "margin".to_string(),
                value: StyleValue::Literal("5px 6px 7px 8px".to_string()),
            },
        ],
        container_query: None,
        context: None,
    }];

    let style = resolver.resolve_node_style(
        &rules,
        "box",
        &["card".to_string()],
        None,
        StyleContext::default(),
        NodeState::default(),
    );

    assert_eq!(style.padding.top, 1.0);
    assert_eq!(style.padding.right, 2.0);
    assert_eq!(style.padding.bottom, 3.0);
    assert_eq!(style.padding.left, 4.0);
    assert_eq!(style.margin.top, 5.0);
    assert_eq!(style.margin.right, 6.0);
    assert_eq!(style.margin.bottom, 7.0);
    assert_eq!(style.margin.left, 8.0);
}

#[test]
fn border_shorthand_sets_width_and_color() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let rules = vec![StyleRule {
        selector: Selector::Tag("box".to_string()),
        declarations: vec![mesh_core_component::style::Declaration {
            property: "border".to_string(),
            value: StyleValue::Literal("2px solid #ffffff".to_string()),
        }],
        container_query: None,
        context: None,
    }];

    let style = resolver.resolve_node_style(
        &rules,
        "box",
        &[],
        None,
        StyleContext::default(),
        NodeState::default(),
    );

    assert_eq!(style.border_width, Edges::all(2.0));
    assert_eq!(style.border_color, BorderColors::all(Color::WHITE));
}

#[test]
fn border_side_shorthands_set_only_their_side() {
    use mesh_core_component::parser::parse_component;

    let source = r#"
<template><box /></template>
<style>
.underline { border-bottom: 2px solid #ff0000; }
.rail { border-left: 3px solid #ff0000; border-top: 1px solid #ff0000; border-left: none; }
.clash { border-top: 1px solid #ff0000; border-bottom: 1px solid #0000ff; }
</style>
"#;
    let rules = parse_component(source).unwrap().style.unwrap().rules;
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let resolve = |class: &str| {
        resolver.resolve_node_style(
            &rules,
            "box",
            &[class.to_owned()],
            None,
            StyleContext::default(),
            NodeState::default(),
        )
    };

    let underline = resolve("underline");
    assert_eq!(
        underline.border_width,
        Edges {
            top: 0.0,
            right: 0.0,
            bottom: 2.0,
            left: 0.0
        }
    );
    let red = Color::from_css("#ff0000").unwrap();
    assert_eq!(
        underline.border_color,
        BorderColors {
            bottom: red,
            ..BorderColors::all(Color::TRANSPARENT)
        }
    );
    assert_eq!(underline.border_color.uniform(&underline.border_width), Some(red));

    let rail = resolve("rail");
    assert_eq!(
        rail.border_width,
        Edges {
            top: 1.0,
            right: 0.0,
            bottom: 0.0,
            left: 0.0
        },
        "a later `none` clears only its own side"
    );

    let clash = resolve("clash");
    assert_eq!(clash.border_color.top, red);
    assert_eq!(clash.border_color.bottom, Color::from_css("#0000ff").unwrap());
    assert_eq!(clash.border_color.uniform(&clash.border_width), None);
    let mut style = ComputedStyle::default();
    assert!(
        resolver
            .apply_declarations_with_diagnostics(
                &mut style,
                &rules[2].declarations,
                Some(".clash"),
            )
            .is_empty()
    );
}

#[test]
fn border_colors_resolve_per_side() {
    use mesh_core_component::parser::parse_component;

    let source = r#"
<template><box /></template>
<style>
.one { border-color: #010101; }
.two { border-color: #010101 #020202; }
.three { border-color: #010101 #020202 #030303; }
.four { border-color: #010101 rgb(2, 2, 2) #030303 #040404; }
.longhand { --edge: #040404; border: 1px solid #010101; border-right-color: #020202; border-left-color: var(--edge); }
.reset { border-top-color: #020202; border-color: #010101; }
.shorthand-reset { border-bottom: 2px solid #020202; border: 1px solid #010101; }
.hidden-side { border: 1px solid #010101; border-top: 0px solid #020202; }
</style>
"#;
    let rules = parse_component(source).unwrap().style.unwrap().rules;
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let resolve = |class: &str| {
        resolver.resolve_node_style(
            &rules,
            "box",
            &[class.to_owned()],
            None,
            StyleContext::default(),
            NodeState::default(),
        )
    };
    let gray = |value: u8| Color {
        r: value,
        g: value,
        b: value,
        a: 255,
    };
    let colors = |top, right, bottom, left| BorderColors {
        top: gray(top),
        right: gray(right),
        bottom: gray(bottom),
        left: gray(left),
    };

    assert_eq!(resolve("one").border_color, colors(1, 1, 1, 1));
    assert_eq!(resolve("two").border_color, colors(1, 2, 1, 2));
    assert_eq!(resolve("three").border_color, colors(1, 2, 3, 2));
    assert_eq!(resolve("four").border_color, colors(1, 2, 3, 4));
    assert_eq!(resolve("longhand").border_color, colors(1, 2, 1, 4));
    assert_eq!(resolve("reset").border_color, colors(1, 1, 1, 1));

    let shorthand_reset = resolve("shorthand-reset");
    assert_eq!(shorthand_reset.border_color, colors(1, 1, 1, 1));
    assert_eq!(shorthand_reset.border_width, Edges::all(1.0));

    let hidden_side = resolve("hidden-side");
    assert_eq!(hidden_side.border_color, colors(2, 1, 1, 1));
    assert_eq!(
        hidden_side.border_color.uniform(&hidden_side.border_width),
        Some(gray(1)),
        "a zero-width side does not make the border non-uniform"
    );
    assert!(BorderColors::all(Color::TRANSPARENT).uniform(&Edges::all(1.0)).is_none());
    assert!(!colors(1, 2, 3, 4).paints(&Edges::zero()));
}

#[test]
fn overflow_two_value_shorthand_sets_axes() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let rules = vec![StyleRule {
        selector: Selector::Tag("box".to_string()),
        declarations: vec![mesh_core_component::style::Declaration {
            property: "overflow".to_string(),
            value: StyleValue::Literal("hidden auto".to_string()),
        }],
        container_query: None,
        context: None,
    }];

    let style = resolver.resolve_node_style(
        &rules,
        "box",
        &[],
        None,
        StyleContext::default(),
        NodeState::default(),
    );

    assert_eq!(style.overflow_x, Overflow::Hidden);
    assert_eq!(style.overflow_y, Overflow::Auto);
}

#[test]
fn flex_triple_shorthand_sets_grow_shrink_basis() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let rules = vec![StyleRule {
        selector: Selector::Tag("box".to_string()),
        declarations: vec![mesh_core_component::style::Declaration {
            property: "flex".to_string(),
            value: StyleValue::Literal("1 0 12px".to_string()),
        }],
        container_query: None,
        context: None,
    }];

    let style = resolver.resolve_node_style(
        &rules,
        "box",
        &[],
        None,
        StyleContext::default(),
        NodeState::default(),
    );

    assert_eq!(style.flex_grow, 1.0);
    assert_eq!(style.flex_shrink, 0.0);
    assert!(matches!(style.flex_basis, Dimension::Px(px) if px == 12.0));
}

#[test]
fn font_shorthand_sets_text_fields() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let rules = vec![StyleRule {
        selector: Selector::Tag("text".to_string()),
        declarations: vec![mesh_core_component::style::Declaration {
            property: "font".to_string(),
            value: StyleValue::Literal("italic 600 16px/1.4 Inter".to_string()),
        }],
        container_query: None,
        context: None,
    }];

    let style = resolver.resolve_node_style(
        &rules,
        "text",
        &[],
        None,
        StyleContext::default(),
        NodeState::default(),
    );

    assert_eq!(style.font_style, FontStyle::Italic);
    assert_eq!(style.font_weight, 600);
    assert_eq!(style.font_size, 16.0);
    assert_eq!(style.line_height, 1.4);
    assert_eq!(&*style.font_family, "Inter");
}

#[test]
fn css_variable_resolves_local_literal_value() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let rules = vec![StyleRule {
        selector: Selector::Class("panel".to_string()),
        declarations: vec![
            mesh_core_component::style::Declaration {
                property: "--surface".to_string(),
                value: StyleValue::Literal("#ffffff".to_string()),
            },
            mesh_core_component::style::Declaration {
                property: "background".to_string(),
                value: StyleValue::Var("--surface".to_string()),
            },
        ],
        container_query: None,
        context: None,
    }];

    let style = resolver.resolve_node_style(
        &rules,
        "box",
        &["panel".to_string()],
        None,
        StyleContext::default(),
        NodeState::default(),
    );

    assert_eq!(style.background_color, Color::WHITE);
}

#[test]
fn css_variable_resolves_theme_variable_before_computed_style() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let rules = vec![StyleRule {
        selector: Selector::Class("panel".to_string()),
        declarations: vec![
            mesh_core_component::style::Declaration {
                property: "--surface".to_string(),
                value: StyleValue::Var("--color-primary".to_string()),
            },
            mesh_core_component::style::Declaration {
                property: "background".to_string(),
                value: StyleValue::Var("--surface".to_string()),
            },
        ],
        container_query: None,
        context: None,
    }];

    let style = resolver.resolve_node_style(
        &rules,
        "box",
        &["panel".to_string()],
        None,
        StyleContext::default(),
        NodeState::default(),
    );

    assert_eq!(style.background_color, Color::from_hex("#E0AF68").unwrap());
}

#[test]
fn css_variable_local_value_wins_over_theme_variable() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let rules = vec![StyleRule {
        selector: Selector::Class("panel".to_string()),
        declarations: vec![
            mesh_core_component::style::Declaration {
                property: "--color-primary".to_string(),
                value: StyleValue::Literal("#ffffff".to_string()),
            },
            mesh_core_component::style::Declaration {
                property: "background".to_string(),
                value: StyleValue::Var("--color-primary".to_string()),
            },
        ],
        container_query: None,
        context: None,
    }];

    let style = resolver.resolve_node_style(
        &rules,
        "box",
        &["panel".to_string()],
        None,
        StyleContext::default(),
        NodeState::default(),
    );

    assert_eq!(style.background_color, Color::WHITE);
}

#[test]
fn missing_css_variable_produces_style_diagnostic() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let rules = vec![StyleRule {
        selector: Selector::Class("panel".to_string()),
        declarations: vec![mesh_core_component::style::Declaration {
            property: "background".to_string(),
            value: StyleValue::Var("--missing".to_string()),
        }],
        container_query: None,
        context: None,
    }];

    let (_style, diagnostics) = resolver.resolve_node_style_with_diagnostics(
        &rules,
        "box",
        &["panel".to_string()],
        None,
        StyleContext::default(),
        NodeState::default(),
    );

    assert_eq!(diagnostics.len(), 1);
    assert!(diagnostics[0].message.contains("--missing"));
}

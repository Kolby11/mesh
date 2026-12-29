use super::super::*;
use super::common::*;
use crate::tree::NodeState;
use mesh_core_component::style::{Declaration, Selector, StyleRule, StyleValue};

fn resolve_cycle_rules(declarations: Vec<Declaration>) -> (ComputedStyle, Vec<StyleDiagnostic>) {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    resolver.resolve_node_style_with_diagnostics(
        &[StyleRule {
            selector: Selector::Class("cycle".to_string()),
            declarations,
            container_query: None,
            context: None,
        }],
        "box",
        &["cycle".to_string()],
        None,
        StyleContext::default(),
        NodeState::default(),
    )
}

#[test]
fn direct_custom_property_cycle_is_diagnostic_instead_of_recursing() {
    let (style, diagnostics) = resolve_cycle_rules(vec![
        Declaration {
            property: "color".to_string(),
            value: StyleValue::Literal("#00ff00".to_string()),
        },
        Declaration {
            property: "--a".to_string(),
            value: StyleValue::Var("--a".to_string()),
        },
        Declaration {
            property: "color".to_string(),
            value: StyleValue::Var("--a".to_string()),
        },
    ]);

    assert_eq!(style.color, Color::from_hex("#00ff00").unwrap());
    assert_eq!(diagnostics.len(), 1);
    assert!(
        diagnostics[0]
            .message
            .contains("cyclic CSS custom-property")
    );
    assert!(diagnostics[0].message.contains("--a -> --a"));
}

#[test]
fn indirect_custom_property_cycle_reports_the_dependency_path() {
    let (_style, diagnostics) = resolve_cycle_rules(vec![
        Declaration {
            property: "--a".to_string(),
            value: StyleValue::Var("--b".to_string()),
        },
        Declaration {
            property: "--b".to_string(),
            value: StyleValue::Var("--a".to_string()),
        },
        Declaration {
            property: "font-size".to_string(),
            value: StyleValue::Var("--a".to_string()),
        },
    ]);

    assert_eq!(diagnostics.len(), 1);
    assert!(diagnostics[0].message.contains("--a -> --b -> --a"));
}

#[test]
fn custom_property_cycle_uses_var_fallback_and_remains_diagnostic() {
    let (style, diagnostics) = resolve_cycle_rules(vec![
        Declaration {
            property: "--a".to_string(),
            value: StyleValue::Var("--b".to_string()),
        },
        Declaration {
            property: "--b".to_string(),
            value: StyleValue::Var("--a".to_string()),
        },
        Declaration {
            property: "color".to_string(),
            value: StyleValue::Var("--a, var(--cycle-fallback, #ff0000)".to_string()),
        },
    ]);

    assert_eq!(style.color, Color::from_hex("#ff0000").unwrap());
    assert_eq!(diagnostics.len(), 1);
    assert!(
        diagnostics[0]
            .message
            .contains("cyclic CSS custom-property")
    );
}

fn var_declaration(property: &str, value: &str) -> Declaration {
    Declaration {
        property: property.to_string(),
        value: StyleValue::Var(value.to_string()),
    }
}

#[test]
fn long_acyclic_reference_chains_stop_at_the_depth_limit_and_use_the_fallback() {
    let chain = |length: usize, end: &str| {
        let mut declarations = (0..length)
            .map(|index| var_declaration(&format!("--v{index}"), &format!("--v{}", index + 1)))
            .collect::<Vec<_>>();
        declarations.push(Declaration {
            property: format!("--v{length}"),
            value: StyleValue::Literal(end.to_string()),
        });
        declarations.push(var_declaration("font-size", "--v0, 9px"));
        declarations
    };

    let (style, _) = resolve_cycle_rules(chain(16, "21px"));
    assert_eq!(style.font_size, 21.0);

    let (style, _) = resolve_cycle_rules(chain(4 * 64, "21px"));
    assert_eq!(style.font_size, 9.0);
}

#[test]
fn exponentially_branching_references_stop_at_the_work_limit() {
    let mut declarations = (0..40)
        .map(|index| Declaration {
            property: format!("--d{index}"),
            value: StyleValue::Literal(format!("var(--d{next}) var(--d{next})", next = index + 1)),
        })
        .collect::<Vec<_>>();
    declarations.push(Declaration {
        property: "--d40".to_string(),
        value: StyleValue::Literal("x".to_string()),
    });
    declarations.push(var_declaration("font-family", "--d0, Fallback Sans"));

    let started = std::time::Instant::now();
    let (style, diagnostics) = resolve_cycle_rules(declarations);
    assert_eq!(&*style.font_family, "Fallback Sans", "{diagnostics:?}");
    assert!(started.elapsed() < std::time::Duration::from_secs(5));
}

#[test]
fn style_diagnostics_unsupported_property_produces_style_diagnostic() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let rules = vec![StyleRule {
        selector: Selector::Class("panel".to_string()),
        declarations: vec![mesh_core_component::style::Declaration {
            property: "grid-template-columns".to_string(),
            value: StyleValue::Literal("1fr 1fr".to_string()),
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
    assert_eq!(diagnostics[0].property, "grid-template-columns");
    assert_eq!(diagnostics[0].selector.as_deref(), Some(".panel"));
    assert!(
        diagnostics[0]
            .message
            .contains("unsupported CSS property 'grid-template-columns'")
    );
}

#[test]
fn style_diagnostics_transform_origin_is_accepted_and_lowered() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let rules = vec![StyleRule {
        selector: Selector::Class("panel".to_string()),
        declarations: vec![Declaration {
            property: "transform-origin".to_string(),
            value: StyleValue::Literal("center".to_string()),
        }],
        container_query: None,
        context: None,
    }];

    let (style, diagnostics) = resolve_class(&resolver, &rules, "panel");

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert_eq!(
        style.transform_origin.x,
        TransformOriginValue::Percent(50.0)
    );
    assert_eq!(
        style.transform_origin.y,
        TransformOriginValue::Percent(50.0)
    );
}

#[test]
fn style_diagnostics_browser_layout_properties_are_unsupported() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let rules = vec![StyleRule {
        selector: Selector::Class("panel".to_string()),
        declarations: vec![
            Declaration {
                property: "container-type".to_string(),
                value: StyleValue::Literal("inline-size".to_string()),
            },
            Declaration {
                property: "text-wrap".to_string(),
                value: StyleValue::Literal("nowrap".to_string()),
            },
        ],
        container_query: None,
        context: None,
    }];

    let (_style, diagnostics) = resolve_class(&resolver, &rules, "panel");
    let properties: std::collections::BTreeSet<_> = diagnostics
        .iter()
        .map(|diagnostic| diagnostic.property.as_str())
        .collect();

    assert_eq!(properties.len(), 2);
    assert!(properties.contains("container-type"));
    assert!(properties.contains("text-wrap"));
    for diagnostic in diagnostics {
        assert!(diagnostic.message.contains("unsupported"));
        assert!(diagnostic.message.contains(&diagnostic.property));
    }
}

#[test]
fn style_diagnostics_border_style_is_diagnostic_only() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let rules = vec![StyleRule {
        selector: Selector::Class("panel".to_string()),
        declarations: vec![Declaration {
            property: "border-style".to_string(),
            value: StyleValue::Literal("solid".to_string()),
        }],
        container_query: None,
        context: None,
    }];

    let (_style, diagnostics) = resolve_class(&resolver, &rules, "panel");

    assert_eq!(diagnostics.len(), 1);
    assert_eq!(diagnostics[0].property, "border-style");
    assert!(diagnostics[0].message.contains("diagnostic-only"));
    assert!(diagnostics[0].message.contains("not lowered"));
}

#[test]
fn style_diagnostics_shipped_navigation_fixture_expected_properties_are_exact() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let mut rules = parse_fixture_style(include_str!(
        "../../../../../../../modules/frontend/navigation-bar/src/main.mesh"
    ));
    rules.extend(parse_fixture_style(include_str!(
        "../../../../../../../modules/frontend/volume-widget/src/main.mesh"
    )));

    let (_nav_style, nav_diagnostics) = resolve_class(&resolver, &rules, "nav-shell");
    let (_status_style, status_diagnostics) = resolve_class(&resolver, &rules, "status-primary");
    let (_button_style, button_diagnostics) = resolve_class(&resolver, &rules, "nav-button");
    let properties: std::collections::BTreeSet<_> = nav_diagnostics
        .iter()
        .chain(status_diagnostics.iter())
        .chain(button_diagnostics.iter())
        .map(|diagnostic| diagnostic.property.as_str())
        .collect();

    assert_eq!(
        properties,
        std::collections::BTreeSet::from(["border-style", "container-type", "text-wrap"])
    );
}

#[test]
fn style_diagnostics_sibling_selectors_out_of_scope_documented() {
    let rules = parse_fixture_style(include_str!(
        "../../../../../../../modules/frontend/volume-widget/src/main.mesh"
    ));
    let docs = include_str!("../../../../../../../docs/css-coverage.md");

    assert!(
        !rules.iter().any(|rule| {
            selector_has_class(&rule.selector, "nav-button")
                && selector_has_class(&rule.selector, "nav-button-glyph")
        }),
        "a descendant selector must not lower to a compound of both classes"
    );
    for selector in [".a + .b", "row ~ text"] {
        assert!(
            mesh_core_theme::css::parse_selector(selector).is_err(),
            "{selector} has a sibling combinator and must be rejected"
        );
    }
    for selector in [".nav-button:hover .nav-button-glyph", ".a > .b", "row text"] {
        assert!(
            matches!(
                mesh_core_theme::css::parse_selector(selector),
                Ok(Selector::Complex(..))
            ),
            "{selector}"
        );
    }
    assert!(mesh_core_theme::css::parse_selector(" .a.b:hover ").is_ok());
    assert!(docs.contains("Sibling"));
    assert!(docs.contains("out-of-scope"));
}

#[test]
fn animation_variable_duration_resolves_from_theme() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let rules = vec![StyleRule {
        selector: Selector::Class("panel".to_string()),
        declarations: vec![mesh_core_component::style::Declaration {
            property: "animation-duration".to_string(),
            value: StyleValue::Var("--animation-duration-fast".to_string()),
        }],
        container_query: None,
        context: None,
    }];

    let (style, diagnostics) = resolver.resolve_node_style_with_diagnostics(
        &rules,
        "box",
        &["panel".to_string()],
        None,
        StyleContext::default(),
        NodeState::default(),
    );

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert_eq!(style.animations[0].duration_ms, 90);
}

#[test]
fn transition_hyphenated_animation_curve_resolves_from_theme() {
    let mut theme = mesh_core_theme::Theme::new("animation-test", "Animation test");
    theme.tokens_mut().extend([
        (
            "animation.duration.short".into(),
            mesh_core_theme::TokenValue::Number(150.0),
        ),
        (
            "animation.curves.bezier.emphasized-decelerate".into(),
            mesh_core_theme::TokenValue::String("cubic-bezier(0.05, 0.7, 0.1, 1)".into()),
        ),
    ]);
    let resolver = StyleResolver::new(&theme);
    let rules = vec![StyleRule {
        selector: Selector::Class("panel".to_string()),
        declarations: vec![Declaration {
            property: "transition".to_string(),
            value: StyleValue::Literal(
                "opacity var(--animation-duration-short) var(--animation-curves-bezier-emphasized-decelerate)"
                    .into(),
            ),
        }],
        container_query: None,
        context: None,
    }];

    let (style, diagnostics) = resolver.resolve_node_style_with_diagnostics(
        &rules,
        "box",
        &["panel".to_string()],
        None,
        StyleContext::default(),
        NodeState::default(),
    );

    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert_eq!(style.transitions[0].duration_ms, 150);
    assert_eq!(
        style.transitions[0].easing,
        TransitionEasing::CubicBezier(0.05, 0.7, 0.1, 1.0)
    );
}

#[test]
fn invalid_animation_variable_produces_diagnostic_and_skips_declaration() {
    let theme = mesh_core_theme::default_theme();
    let resolver = StyleResolver::new(&theme);
    let rules = vec![StyleRule {
        selector: Selector::Class("panel".to_string()),
        declarations: vec![mesh_core_component::style::Declaration {
            property: "animation-duration".to_string(),
            value: StyleValue::Var("--animation-duration-fastest".to_string()),
        }],
        container_query: None,
        context: None,
    }];

    let (style, diagnostics) = resolver.resolve_node_style_with_diagnostics(
        &rules,
        "box",
        &["panel".to_string()],
        None,
        StyleContext::default(),
        NodeState::default(),
    );

    assert_eq!(style.animations[0].duration_ms, 0);
    assert_eq!(diagnostics.len(), 1);
    assert!(
        diagnostics[0]
            .message
            .contains("animation.duration.fastest")
    );
}

#[test]
fn restyle_collects_each_animation_error_once_and_nothing_else() {
    let theme = mesh_core_theme::parse_theme_css(
        "broken-default",
        "Broken default",
        "slider { animation-delay: var(--animation-duration-default-gone); }",
    )
    .unwrap();
    let parsed = mesh_core_component::parse_component_shared(
        "<template><box /></template><style>\
         .direct { transition: opacity var(--animation-duration-gone); }\
         .carrier { --speed: var(--animation-duration-carried); }\
         .reader { transition-duration: var(--speed); }\
         .color { color: var(--color-gone); }</style>",
    )
    .unwrap();
    let rules = &parsed.style.as_ref().unwrap().rules;
    let node = |tag: &str, class: &str| {
        let mut node = crate::tree::WidgetNode::new(tag);
        node.attributes.insert(crate::Prop::Class, class.into());
        node
    };
    let mut root = node("box", "");
    root.children.push(node("box", "direct"));
    root.children.push(node("box", "direct color"));
    let mut carrier = node("box", "carrier");
    carrier.children.push(node("box", "reader"));
    root.children.push(carrier);
    root.children.push(node("slider", ""));

    let context = StyleContext::default();
    // The second resolver answers the theme default from the shared cache.
    for _ in 0..2 {
        let resolver = StyleResolver::new(&theme).with_animation_diagnostics(true);
        resolver.restyle_subtree_cached(&mut root, rules, context, &mut None);
        let messages = resolver.take_animation_diagnostics();
        let named = |token: &str| messages.iter().filter(|message| message.contains(token)).count();
        assert_eq!(named("animation.duration.gone"), 1, "{messages:?}");
        assert_eq!(named("animation.duration.carried"), 1, "{messages:?}");
        assert_eq!(named("animation.duration.default-gone"), 1, "{messages:?}");
        assert_eq!(messages.len(), 3, "{messages:?}");
        assert!(resolver.take_animation_diagnostics().is_empty());
    }

    let resolver = StyleResolver::new(&theme);
    resolver.restyle_subtree_cached(&mut root, rules, context, &mut None);
    assert!(resolver.take_animation_diagnostics().is_empty());
}

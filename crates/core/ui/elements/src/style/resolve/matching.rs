use super::attrs::*;
use super::cache::*;
use super::index::*;
use crate::pseudo_state::PseudoState;
use crate::style::*;
use mesh_core_component::style::{Selector, StyleRule, StyleValue};

pub(super) fn is_strict_animation_property(property: &str) -> bool {
    matches!(
        property,
        "transition"
            | "transition-duration"
            | "transition-delay"
            | "transition-timing-function"
            | "animation"
            | "animation-duration"
            | "animation-delay"
            | "animation-timing-function"
    )
}

pub(super) fn contains_deprecated_token_reference(value: &StyleValue) -> bool {
    match value {
        StyleValue::Literal(value) => value.contains("token("),
        StyleValue::Var(_) | StyleValue::Prop(_) => false,
    }
}

pub(super) fn classify_theme_style_value(value: &str) -> StyleValue {
    let value = value.trim();
    if let Some(name) = mesh_core_theme::css::variable_reference(value) {
        StyleValue::Var(name)
    } else {
        StyleValue::Literal(value.to_string())
    }
}

/// Whether `selector` matches the node `attrs` describe. A `host::part`
/// selector matches only that part of a matching host, and every other
/// selector matches only ordinary nodes. A combinator selector needs its
/// rule index's ancestry table and never matches here.
pub fn selector_matches_attrs(selector: &Selector, attrs: &StyleNodeAttrs) -> bool {
    !matches!(selector, Selector::Complex(..)) && subject_matches_attrs(selector, attrs)
}

/// [`selector_matches_attrs`] for the subject compound alone: a combinator
/// selector's ancestor side is checked against the node's ancestry by the
/// rule index.
pub(super) fn subject_matches_attrs(selector: &Selector, attrs: &StyleNodeAttrs) -> bool {
    match selector.subject() {
        Selector::PseudoElement(host, part) => {
            attrs.pseudo_element == Some(part.as_str()) && host_selector_matches(host, attrs)
        }
        subject => attrs.pseudo_element.is_none() && host_selector_matches(subject, attrs),
    }
}

/// Whether `selector` matches the host element itself, or for a `host::part`
/// selector, whether its host half does. Host-side dependency checks use
/// this: a part rule's outcome changes exactly when its host half's does.
pub(super) fn selector_matches_host(selector: &Selector, attrs: &StyleNodeAttrs) -> bool {
    match selector.subject() {
        Selector::PseudoElement(host, _) => host_selector_matches(host, attrs),
        subject => host_selector_matches(subject, attrs),
    }
}

/// Whether one compound matches the node itself.
pub(super) fn host_selector_matches(selector: &Selector, attrs: &StyleNodeAttrs) -> bool {
    match selector {
        Selector::Universal => true,
        Selector::Tag(t) => t == attrs.tag,
        Selector::Class(c) => attrs.has_class(c),
        Selector::Id(i) => attrs.id() == Some(i.as_str()),
        Selector::State(t, pseudo) => {
            let tag_matches = t == "*" || t == attrs.tag;
            let state_matches =
                PseudoState::from_name(pseudo).is_some_and(|state| state.value(attrs.state));
            tag_matches && state_matches
        }
        Selector::Compound(parts) => parts.iter().all(|s| host_selector_matches(s, attrs)),
        Selector::Module(module) => match attrs.module_scope {
            Some(scope) => scope == module,
            None => attrs.module_id == Some(module.as_str()),
        },
        // A part cannot host another part, and a compound holds no
        // combinator.
        Selector::PseudoElement(..) | Selector::Complex(..) => false,
    }
}

/// Whether `rule`'s subject, container query and context condition match.
/// A combinator rule also needs [`StyleRuleIndex::ancestry_satisfies`].
pub(super) fn rule_matches_attrs(
    rule: &StyleRule,
    attrs: &StyleNodeAttrs,
    context: StyleContext,
) -> bool {
    subject_matches_attrs(&rule.selector, attrs)
        && rule
            .container_query
            .is_none_or(|query| query.matches(context.container_width, context.container_height))
        && rule
            .context
            .as_ref()
            .is_none_or(|condition| condition.matches(attrs.context))
}

/// [`rule_matches_attrs`] for a host's own dependencies: a `host::part`
/// rule counts when its host half matches.
pub(super) fn rule_matches_host(
    rule: &StyleRule,
    attrs: &StyleNodeAttrs,
    context: StyleContext,
) -> bool {
    selector_matches_host(&rule.selector, attrs)
        && rule
            .container_query
            .is_none_or(|query| query.matches(context.container_width, context.container_height))
        && rule
            .context
            .as_ref()
            .is_none_or(|condition| condition.matches(attrs.context))
}

pub(super) fn inherit_retained_text_style(
    style: &mut ComputedStyle,
    parent: &ParentInheritedStyle,
) {
    let explicit = style.explicit_properties;
    let mut inherited = StylePropertyMask::default();
    if !explicit.color || style.current_color.color {
        style.color = parent.color;
        inherited.color = true;
    }
    if !explicit.font_family {
        style.font_family = parent.font_family.clone();
        inherited.font_family = true;
    }
    if !explicit.font_size {
        style.font_size = parent.font_size;
        inherited.font_size = true;
    }
    if !explicit.font_weight {
        style.font_weight = parent.font_weight;
        inherited.font_weight = true;
    }
    if !explicit.line_height {
        style.line_height = parent.line_height;
        inherited.line_height = true;
    }
    if !explicit.font_style {
        style.font_style = parent.font_style;
        inherited.font_style = true;
    }
    if !explicit.letter_spacing {
        style.letter_spacing = parent.letter_spacing;
        inherited.letter_spacing = true;
    }
    if !explicit.text_align {
        style.text_align = parent.text_align;
        inherited.text_align = true;
    }
    if !explicit.text_direction {
        style.text_direction = parent.text_direction;
        inherited.text_direction = true;
    }
    if !explicit.text_shadow {
        style.text_shadows = parent.text_shadows.clone();
        inherited.text_shadow = true;
    }
    if !explicit.text_transform {
        style.text_transform = parent.text_transform;
        inherited.text_transform = true;
    }
    if !explicit.font_feature_settings {
        style.font_feature_settings = parent.font_feature_settings.clone();
        inherited.font_feature_settings = true;
    }
    if !explicit.font_size_adjust {
        style.font_size_adjust = parent.font_size_adjust;
        inherited.font_size_adjust = true;
    }
    style.inherited_properties = inherited;
    style.resolve_font_lengths();
    style.resolve_current_color();
}

pub(super) fn selector_index_key(selector: &Selector) -> Option<SelectorIndexKey<'_>> {
    match selector {
        Selector::Complex(_, _, subject) => selector_index_key(subject),
        Selector::PseudoElement(_, part) => Some(SelectorIndexKey::PseudoElement(part)),
        Selector::Tag(tag) => Some(SelectorIndexKey::Tag(tag)),
        Selector::Class(class) => Some(SelectorIndexKey::Class(class)),
        Selector::Id(id) => Some(SelectorIndexKey::Id(id)),
        Selector::State(_, state) => Some(SelectorIndexKey::State(state)),
        Selector::Compound(parts) => {
            let mut best = None;
            for part in parts {
                match part {
                    Selector::Id(id) => return Some(SelectorIndexKey::Id(id)),
                    Selector::Class(class) => best = Some(SelectorIndexKey::Class(class)),
                    Selector::Tag(tag) if best.is_none() => best = Some(SelectorIndexKey::Tag(tag)),
                    Selector::State(_, state) if best.is_none() => {
                        best = Some(SelectorIndexKey::State(state));
                    }
                    Selector::Universal | Selector::Module(_) => {}
                    Selector::Tag(_) | Selector::State(_, _) => {}
                    Selector::Compound(_) | Selector::PseudoElement(..) | Selector::Complex(..) => {
                        return None;
                    }
                }
            }
            best
        }
        Selector::Universal | Selector::Module(_) => None,
    }
}

use super::super::*;
use super::common::parse_fixture_style;
use crate::Prop;
use crate::tree::{NodeState, WidgetNode};
use crate::{FramePhaseStamps, FrameSnapshot};
use std::collections::HashSet;

fn node(tag: &str, class: &str, id: u64) -> WidgetNode {
    let mut node = WidgetNode::new(tag);
    node.id = id;
    if !class.is_empty() {
        node.attributes.insert(Prop::Class, class.into());
    }
    node
}

fn rgb(hex: &str) -> Color {
    Color::from_hex(hex).unwrap()
}

/// surface(1) > row.card(2) > [ text.label(3), box.wrap(4) > [ text.label(5),
/// box.direct(6) ], box.direct(7) ], and a sibling text.label(8) outside it.
fn tree() -> WidgetNode {
    let mut root = node("surface", "", 1);
    let mut card = node("row", "card", 2);
    card.children.push(node("text", "label", 3));
    let mut wrap = node("box", "wrap", 4);
    wrap.children.push(node("text", "label", 5));
    wrap.children.push(node("box", "direct", 6));
    card.children.push(wrap);
    card.children.push(node("box", "direct", 7));
    root.children.push(card);
    root.children.push(node("text", "label", 8));
    root
}

fn find(root: &WidgetNode, id: u64) -> &WidgetNode {
    if root.id == id {
        return root;
    }
    root.children
        .iter()
        .find_map(|child| {
            let found = find(child, id);
            (found.id == id).then_some(found)
        })
        .unwrap_or(root)
}

fn find_mut(root: &mut WidgetNode, id: u64) -> &mut WidgetNode {
    fn path(node: &WidgetNode, id: u64, out: &mut Vec<usize>) -> bool {
        if node.id == id {
            return true;
        }
        for (index, child) in node.children.iter().enumerate() {
            out.push(index);
            if path(child, id, out) {
                return true;
            }
            out.pop();
        }
        false
    }
    let mut steps = Vec::new();
    assert!(path(root, id, &mut steps), "node {id}");
    let mut node = root;
    for step in steps {
        node = &mut node.children[step];
    }
    node
}

const FIXTURE: &str = r#"<style>
.label { color: #000000; }
.direct { width: 1px; }
.card .label { color: #ff0000; }
.card > .direct { width: 10px; }
.card .wrap > .label { font-size: 20px; }
.card:hover .label { color: #00ff00; }
</style>"#;

#[test]
fn descendant_and_child_combinators_match_through_inherited_ancestry() {
    let theme = mesh_core_theme::default_theme();
    let rules = parse_fixture_style(FIXTURE);
    let mut root = tree();
    StyleResolver::new(&theme).restyle_subtree_children_cached(
        &mut root,
        &rules,
        StyleContext::default(),
        &mut None,
    );

    assert_eq!(find(&root, 3).computed_style.color, rgb("#ff0000"));
    assert_eq!(find(&root, 5).computed_style.color, rgb("#ff0000"));
    assert_eq!(find(&root, 8).computed_style.color, rgb("#000000"));
    let default_size = find(&root, 3).computed_style.font_size;
    assert_ne!(default_size, 20.0);
    assert_eq!(find(&root, 5).computed_style.font_size, 20.0);
    assert_eq!(find(&root, 7).computed_style.width, Dimension::Px(10.0));
    assert_eq!(
        find(&root, 6).computed_style.width,
        Dimension::Px(1.0),
        "`>` needs the parent, not any ancestor"
    );
}

#[test]
fn rule_sets_without_combinators_keep_the_default_ancestry() {
    let theme = mesh_core_theme::default_theme();
    let rules = parse_fixture_style("<style>.label { color: #ff0000; }</style>");
    let mut root = tree();
    StyleResolver::new(&theme).restyle_subtree_children_cached(
        &mut root,
        &rules,
        StyleContext::default(),
        &mut None,
    );
    fn visit(node: &WidgetNode) {
        assert_eq!(node.computed_style.ancestry, SelectorAncestry::default());
        assert_eq!(node.computed_style.child_ancestry, SelectorAncestry::default());
        node.children.iter().for_each(visit);
    }
    root.children.iter().for_each(visit);
}

#[test]
fn an_ancestor_hover_restyles_descendants_through_the_retained_path() {
    let theme = mesh_core_theme::default_theme();
    let rules = parse_fixture_style(FIXTURE);
    let mut root = tree();
    let mut index = None;
    let resolver = StyleResolver::new(&theme).with_incremental_matching();
    resolver.restyle_subtree_children_cached(&mut root, &rules, StyleContext::default(), &mut index);
    let snapshot = FrameSnapshot::capture(&root, 1, FramePhaseStamps::complete(1), None).unwrap();

    find_mut(&mut root, 2).state.set(NodeState::HOVERED, true);
    let mut restyled = HashSet::new();
    let mut layout_changed = false;
    assert!(resolver.restyle_targets_by_path(
        &mut root,
        &rules,
        StyleContext::default(),
        &mut index,
        &snapshot,
        &HashSet::from([2]),
        &HashSet::new(),
        true,
        &mut restyled,
        &mut layout_changed,
    ));
    assert_eq!(find(&root, 3).computed_style.color, rgb("#00ff00"));
    assert_eq!(find(&root, 5).computed_style.color, rgb("#00ff00"));
    assert_eq!(find(&root, 8).computed_style.color, rgb("#000000"));
    assert!(restyled.contains(&3) && restyled.contains(&5));
    assert!(!restyled.contains(&8), "the sibling outside the card stays");
    assert!(!layout_changed, "a colour change moves nothing");

    find_mut(&mut root, 2).state.set(NodeState::HOVERED, false);
    restyled.clear();
    assert!(resolver.restyle_targets_by_path(
        &mut root,
        &rules,
        StyleContext::default(),
        &mut index,
        &snapshot,
        &HashSet::from([2]),
        &HashSet::new(),
        true,
        &mut restyled,
        &mut layout_changed,
    ));
    assert_eq!(find(&root, 3).computed_style.color, rgb("#ff0000"));
    assert_eq!(find(&root, 5).computed_style.color, rgb("#ff0000"));
}

#[test]
fn an_ancestor_class_change_is_never_treated_as_preserving_matches() {
    // No rule selects `.card` on its own, so only the combinator dependency
    // tells the targeted restyle that the card must be re-resolved.
    let theme = mesh_core_theme::default_theme();
    let rules = parse_fixture_style("<style>.card .label { color: #ff0000; }</style>");
    let mut root = tree();
    let mut index = None;
    let resolver = StyleResolver::new(&theme).with_incremental_matching();
    resolver.restyle_subtree_children_cached(&mut root, &rules, StyleContext::default(), &mut index);
    assert_eq!(find(&root, 5).computed_style.color, rgb("#ff0000"));

    find_mut(&mut root, 2).attributes.insert(Prop::Class, "plain".into());
    resolver.restyle_subtree_children_for_ids_cached(
        &mut root,
        &rules,
        StyleContext::default(),
        &mut index,
        &HashSet::from([2]),
        None,
    );
    assert_ne!(find(&root, 3).computed_style.color, rgb("#ff0000"));
    assert_ne!(find(&root, 5).computed_style.color, rgb("#ff0000"));
}

#[test]
fn finalized_memo_styles_reresolve_under_a_changed_ancestor() {
    let theme = mesh_core_theme::default_theme();
    let rules = parse_fixture_style(FIXTURE);
    let mut root = tree();
    let mut index = None;
    let restyle = |root: &mut WidgetNode, index: &mut Option<StyleRuleIndex>| {
        StyleResolver::new(&theme)
            .with_finalized_memo_styles(true)
            .with_incremental_matching()
            .restyle_subtree_children_cached(root, &rules, StyleContext::default(), index);
    };
    restyle(&mut root, &mut index);
    restyle(&mut root, &mut index);
    assert_eq!(find(&root, 5).computed_style.color, rgb("#ff0000"));

    // A rebuild produces a fresh card around the memoized, finalized wrap
    // subtree: only what the wrap's ancestors match moved.
    let rebuild_card = |root: &mut WidgetNode, class: &str| {
        let old = std::mem::replace(&mut root.children[0], node("row", class, 2));
        root.children[0].children = old.children;
    };
    rebuild_card(&mut root, "plain");
    assert!(find(&root, 4).finalized_style_valid);
    restyle(&mut root, &mut index);
    assert_eq!(find(&root, 5).computed_style.color, rgb("#000000"));
    assert_ne!(find(&root, 5).computed_style.font_size, 20.0);

    rebuild_card(&mut root, "card");
    restyle(&mut root, &mut index);
    assert_eq!(find(&root, 5).computed_style.color, rgb("#ff0000"));
    assert_eq!(find(&root, 5).computed_style.font_size, 20.0);
}

#[test]
fn synthetic_instance_wrappers_are_transparent_to_combinators() {
    let theme = mesh_core_theme::default_theme();
    let rules = parse_fixture_style(
        "<style>.item { width: 1px; } .list > .item { width: 10px; }</style>",
    );
    let mut root = node("surface", "", 1);
    let mut list = node("column", "list", 2);
    let mut wrapper = node("surface", "", 3);
    wrapper.children.push(node("box", "item", 4));
    list.children.push(wrapper);
    root.children.push(list);
    StyleResolver::new(&theme).restyle_subtree_children_cached(
        &mut root,
        &rules,
        StyleContext::default(),
        &mut None,
    );
    assert_eq!(find(&root, 4).computed_style.width, Dimension::Px(10.0));
}

#[test]
fn ancestry_from_another_rule_index_reads_as_no_matches() {
    let theme = mesh_core_theme::default_theme();
    let rules = parse_fixture_style(FIXTURE);
    let mut root = tree();
    StyleResolver::new(&theme).restyle_subtree_children_cached(
        &mut root,
        &rules,
        StyleContext::default(),
        &mut None,
    );
    // A node restyled alone through another index (another revision) must
    // not read the bits the first index numbered.
    let other = StyleRuleIndex::new(&rules);
    let label = find_mut(&mut root, 3);
    assert_ne!(label.computed_style.ancestry, SelectorAncestry::default());
    let (style, _) = StyleResolver::new(&theme).resolve_node_style_with_diagnostics_for_node_indexed(
        &rules,
        &other,
        label,
        StyleContext::default(),
    );
    assert_eq!(style.color, rgb("#000000"));
    assert_eq!(style.ancestry.revision, other.revision());
}

#[test]
fn every_compound_stays_on_the_declaring_modules_nodes() {
    use mesh_core_component::style::{Combinator, ModuleScope, Selector};
    let theme = mesh_core_theme::default_theme();
    let host = ModuleScope::intern("@test/host");
    let guest = ModuleScope::intern("@test/guest");
    let scoped = |name: &str| {
        Selector::Compound(vec![Selector::Module(host.clone()), Selector::Class(name.into())])
    };
    let rules = vec![mesh_core_component::style::StyleRule {
        selector: Selector::Complex(
            Box::new(scoped("card")),
            Combinator::Descendant,
            Box::new(scoped("label")),
        ),
        declarations: vec![mesh_core_component::style::Declaration {
            property: "color".into(),
            value: mesh_core_component::style::StyleValue::Literal("#ff0000".into()),
        }],
        container_query: None,
        context: None,
    }];
    // host .card > guest box > host .label (slot content): matches.
    // guest .card > host .label: the guest's `.card` is not the host's.
    let mut root = node("surface", "", 1);
    let mut card = node("row", "card", 2);
    card.set_module_scope(host.clone());
    let mut between = node("box", "", 3);
    between.set_module_scope(guest.clone());
    let mut slotted = node("text", "label", 4);
    slotted.set_module_scope(host.clone());
    between.children.push(slotted);
    card.children.push(between);
    root.children.push(card);
    let mut foreign = node("row", "card", 5);
    foreign.set_module_scope(guest.clone());
    let mut label = node("text", "label", 6);
    label.set_module_scope(host.clone());
    foreign.children.push(label);
    root.children.push(foreign);

    StyleResolver::new(&theme).restyle_subtree_children_cached(
        &mut root,
        &rules,
        StyleContext::default(),
        &mut None,
    );
    assert_eq!(find(&root, 4).computed_style.color, rgb("#ff0000"));
    assert_ne!(find(&root, 6).computed_style.color, rgb("#ff0000"));
}

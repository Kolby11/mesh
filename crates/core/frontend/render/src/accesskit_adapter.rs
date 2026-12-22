//! AccessKit retained-node runtime update adapter.
//!
//! Feature-gated per Phase 50. This builds real `accesskit::TreeUpdate`
//! values from retained MESH `WidgetNode` trees while platform publication
//! remains deferred.

#![cfg(feature = "renderer-accesskit")]

use accesskit::{
    Action, Node, NodeId as AccessKitNodeId, Orientation, Rect, Role, Toggled, Tree, TreeId, TreeUpdate,
};
use mesh_core_elements::{
    AccessibilityOrientation, AccessibilityRole, AccessibilityTree, AccessibilityTreeNode, NodeId, WidgetNode,
};

pub fn build_accesskit_runtime_update(root: &WidgetNode) -> TreeUpdate {
    let snapshot = AccessibilityTree::publish(root);
    let root_id = snapshot
        .nodes
        .first()
        .map(|node| accesskit_node_id(node.id))
        .unwrap_or_else(|| accesskit_node_id(root.id));
    let focus = snapshot
        .nodes
        .iter()
        .find(|node| node.info.focused)
        .map(|node| accesskit_node_id(node.id))
        .unwrap_or(root_id);
    let nodes = snapshot.nodes.iter().map(accesskit_node).collect();

    TreeUpdate {
        nodes,
        tree: Some(Tree::new(root_id)),
        tree_id: TreeId::ROOT,
        focus,
    }
}

fn accesskit_node(node: &AccessibilityTreeNode) -> (AccessKitNodeId, Node) {
    let mut accesskit_node = Node::new(role_for(&node.info.role));

    if let Some(label) = node.info.label.clone() {
        accesskit_node.set_label(label);
    }
    if let Some(description) = node.info.description.clone() {
        accesskit_node.set_description(description);
    }
    if let Some(value) = node.info.state.value.clone() {
        accesskit_node.set_value(value);
    }
    if let Some(size) = node.info.set_size {
        accesskit_node.set_size_of_set(size as usize);
    }
    if let Some(position) = node.info.position_in_set {
        accesskit_node.set_position_in_set(position as usize);
    }
    if let Some(orientation) = node.info.orientation {
        accesskit_node.set_orientation(match orientation {
            AccessibilityOrientation::Horizontal => Orientation::Horizontal,
            AccessibilityOrientation::Vertical => Orientation::Vertical,
        });
    }
    if let Some(level) = node.info.level {
        accesskit_node.set_level(usize::from(level));
    }
    if node.info.focusable {
        accesskit_node.add_action(Action::Focus);
    }
    if node.info.state.disabled {
        accesskit_node.set_disabled();
    }
    if node.info.state.selected {
        accesskit_node.set_selected(true);
    }
    if let Some(checked) = node.info.state.checked {
        accesskit_node.set_toggled(if checked {
            Toggled::True
        } else {
            Toggled::False
        });
        accesskit_node.add_action(Action::Click);
    }
    if let Some(expanded) = node.info.state.expanded {
        accesskit_node.set_expanded(expanded);
    }
    if let Some(min) = node.info.state.value_min {
        accesskit_node.set_min_numeric_value(min as f64);
    }
    if let Some(max) = node.info.state.value_max {
        accesskit_node.set_max_numeric_value(max as f64);
    }
    if let Some(value) = node
        .info
        .state
        .value
        .as_ref()
        .and_then(|value| value.parse::<f64>().ok())
    {
        accesskit_node.set_numeric_value(value);
    }
    if matches!(
        node.info.role,
        AccessibilityRole::Button
            | AccessibilityRole::Switch
            | AccessibilityRole::Checkbox
            | AccessibilityRole::Option
    ) {
        accesskit_node.add_action(Action::Click);
    }
    if matches!(
        node.info.role,
        AccessibilityRole::Slider
            | AccessibilityRole::TextInput
            | AccessibilityRole::Combobox
    ) {
        accesskit_node.add_action(Action::SetValue);
    }

    accesskit_node.set_bounds(Rect {
        x0: node.bounds.x as f64,
        y0: node.bounds.y as f64,
        x1: (node.bounds.x + node.bounds.width) as f64,
        y1: (node.bounds.y + node.bounds.height) as f64,
    });
    if !node.children.is_empty() {
        let children: Vec<AccessKitNodeId> = node
            .children
            .iter()
            .map(|child| accesskit_node_id(*child))
            .collect();
        accesskit_node.set_children(children);
    }
    let related_ids = |ids: &[NodeId]| {
        ids.iter()
            .copied()
            .map(accesskit_node_id)
            .collect::<Vec<_>>()
    };
    if !node.relationships.controls.is_empty() {
        accesskit_node.set_controls(related_ids(&node.relationships.controls));
    }
    if !node.relationships.described_by.is_empty() {
        accesskit_node.set_described_by(related_ids(&node.relationships.described_by));
    }
    if !node.relationships.labelled_by.is_empty() {
        accesskit_node.set_labelled_by(related_ids(&node.relationships.labelled_by));
    }
    if !node.relationships.owns.is_empty() {
        accesskit_node.set_owns(related_ids(&node.relationships.owns));
    }
    if !node.relationships.details.is_empty() {
        accesskit_node.set_details(related_ids(&node.relationships.details));
    }
    if let Some(error_message) = node.relationships.error_message.first() {
        accesskit_node.set_error_message(accesskit_node_id(*error_message));
    }
    if let Some(option) = node.relationships.active_descendant {
        accesskit_node.set_active_descendant(accesskit_node_id(option));
    }
    if let Some(popover_trigger) = node.relationships.popover_trigger {
        accesskit_node.set_popup_for(accesskit_node_id(popover_trigger));
    }

    (accesskit_node_id(node.id), accesskit_node)
}

fn accesskit_node_id(node_id: NodeId) -> AccessKitNodeId {
    AccessKitNodeId(node_id)
}

fn role_for(role: &AccessibilityRole) -> Role {
    match role {
        AccessibilityRole::Button => Role::Button,
        AccessibilityRole::Slider => Role::Slider,
        AccessibilityRole::Label => Role::Label,
        AccessibilityRole::TextInput => Role::TextInput,
        AccessibilityRole::Checkbox => Role::CheckBox,
        AccessibilityRole::Switch => Role::Switch,
        AccessibilityRole::Region => Role::Region,
        AccessibilityRole::List => Role::List,
        AccessibilityRole::ListItem => Role::ListItem,
        AccessibilityRole::Image => Role::Image,
        AccessibilityRole::Toolbar => Role::Toolbar,
        AccessibilityRole::Menu => Role::Menu,
        AccessibilityRole::MenuItem => Role::MenuItem,
        AccessibilityRole::Dialog => Role::Dialog,
        AccessibilityRole::Alert => Role::Alert,
        AccessibilityRole::Status => Role::Status,
        AccessibilityRole::ProgressBar => Role::ProgressIndicator,
        AccessibilityRole::Tab => Role::Tab,
        AccessibilityRole::TabList => Role::TabList,
        AccessibilityRole::TabPanel => Role::TabPanel,
        AccessibilityRole::Separator => Role::Splitter,
        AccessibilityRole::Heading => Role::Heading,
        AccessibilityRole::Combobox => Role::EditableComboBox,
        AccessibilityRole::Listbox => Role::ListBox,
        AccessibilityRole::Option => Role::ListBoxOption,
        AccessibilityRole::Custom(_) => Role::GenericContainer,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesh_core_elements::style::Dimension;
    use mesh_core_elements::{LayoutRect, NodeState, Prop, WidgetNode};

    fn node(tag: &str, id: NodeId) -> WidgetNode {
        let mut node = WidgetNode::new(tag);
        node.id = id;
        node.layout = LayoutRect {
            x: id as f32,
            y: 2.0,
            width: 30.0,
            height: 12.0,
        };
        node.computed_style.width = Dimension::Px(30.0);
        node.computed_style.height = Dimension::Px(12.0);
        node
    }

    #[test]
    fn an_open_popup_is_published_below_its_wrapper_and_a_closed_one_is_not() {
        for open in [true, false] {
            let mut trigger = node("button", 71);
            trigger.accessibility.role = AccessibilityRole::Button;
            trigger.attributes.insert(Prop::Ref, "trigger".into());
            let mut item = node("button", 74);
            item.attributes.insert(Prop::Role, "menu-item".into());
            item.attributes.insert(Prop::AriaLabel, "Mute".into());
            item.state.set(NodeState::FOCUSED, true);
            let mut popover = node("box", 73);
            popover
                .attributes
                .insert(Prop::DataMeshElement, "popover".into());
            popover.attributes.insert(Prop::Role, "menu".into());
            popover.attributes.insert(Prop::AnchorRef, "trigger".into());
            popover.attributes.insert(Prop::Open, open.to_string());
            popover.set_placed_popup(Some(mesh_core_elements::PlacedPopup {
                position: (10, 40),
                displacement: (0, 0),
            }));
            popover.children.push(item);
            let mut wrapper = node("box", 72);
            wrapper.mark_promoted_popover();
            wrapper.attributes.insert(Prop::Hidden, "true".into());
            wrapper.children.push(popover);
            let mut root = node("box", 70);
            root.children.push(trigger);
            root.children.push(wrapper);

            let update = build_accesskit_runtime_update(&root);
            let find = |id| {
                update
                    .nodes
                    .iter()
                    .find(|(node_id, _)| *node_id == AccessKitNodeId(id))
                    .map(|(_, node)| node)
            };
            assert_eq!(find(71).unwrap().is_expanded(), Some(open));
            if !open {
                assert_eq!(update.nodes.len(), 2);
                assert_eq!(update.focus, AccessKitNodeId(70));
                continue;
            }
            assert_eq!(update.nodes.len(), 5);
            assert_eq!(update.focus, AccessKitNodeId(74));
            let menu = find(73).unwrap();
            assert_eq!(menu.role(), Role::Menu);
            assert_eq!(menu.popup_for(), Some(AccessKitNodeId(71)));
            assert_eq!(menu.children(), &[AccessKitNodeId(74)]);
            let item = find(74).unwrap();
            assert_eq!(item.role(), Role::MenuItem);
            assert_eq!(item.label(), Some("Mute"));
            // One pixel right of the popover's box, as laid out.
            assert_eq!(
                item.bounds().map(|bounds| (bounds.x0, bounds.y0)),
                Some((11.0, 40.0))
            );
        }
    }

    #[test]
    fn accesskit_update_uses_retained_node_ids_and_children() {
        let mut root = node("box", 10);
        root.accessibility.role = AccessibilityRole::Region;
        let mut button = node("button", 11);
        button.accessibility.role = AccessibilityRole::Button;
        button.accessibility.label = Some("Open audio controls".to_string());
        button.accessibility.focusable = true;
        root.children.push(button);

        let update = build_accesskit_runtime_update(&root);

        assert_eq!(
            update.tree.as_ref().expect("tree").root,
            AccessKitNodeId(10)
        );
        assert_eq!(update.focus, AccessKitNodeId(10));
        assert_eq!(update.nodes.len(), 2);
        let root_node = update
            .nodes
            .iter()
            .find(|(id, _)| *id == AccessKitNodeId(10))
            .map(|(_, node)| node)
            .expect("root");
        assert_eq!(root_node.children(), &[AccessKitNodeId(11)]);
        let button_node = update
            .nodes
            .iter()
            .find(|(id, _)| *id == AccessKitNodeId(11))
            .map(|(_, node)| node)
            .expect("button");
        assert_eq!(button_node.role(), Role::Button);
        assert_eq!(button_node.label(), Some("Open audio controls"));
        assert!(button_node.supports_action(Action::Focus));
        assert!(button_node.supports_action(Action::Click));
    }

    #[test]
    fn accesskit_update_publishes_tab_list_orientation_and_positions() {
        let mut root = node("box", 30);
        let mut tabs = node("tabs", 31);
        tabs.attributes
            .insert(Prop::AriaOrientation, "vertical".into());
        for id in 32..34 {
            tabs.children.push(node("tab", id));
        }
        root.children.push(tabs);

        let update = build_accesskit_runtime_update(&root);
        let find = |id| {
            update
                .nodes
                .iter()
                .find(|(node_id, _)| *node_id == AccessKitNodeId(id))
                .map(|(_, node)| node)
                .expect("node")
        };
        assert_eq!(find(31).role(), Role::TabList);
        assert_eq!(find(31).orientation(), Some(Orientation::Vertical));
        assert_eq!(find(33).role(), Role::Tab);
        assert_eq!(find(33).position_in_set(), Some(2));
        assert_eq!(find(33).size_of_set(), Some(2));
    }

    #[test]
    fn accesskit_update_points_a_combobox_at_its_active_option() {
        let mut root = node("box", 40);
        let mut field = node("input", 41);
        field.attributes.insert(Prop::Role, "combobox".into());
        field.attributes.insert(Prop::AriaControls, "results".into());
        field.state.set(NodeState::FOCUSED, true);
        let mut list = node("list", 42);
        list.attributes.insert(Prop::Role, "listbox".into());
        list.attributes.insert(Prop::Id, "results".into());
        for id in 43..45 {
            let mut option = node("list-item", id);
            option.attributes.insert(Prop::Role, "option".into());
            option.state.set(NodeState::FOCUS_VISIBLE, id == 44);
            list.children.push(option);
        }
        root.children.push(field);
        root.children.push(list);

        let update = build_accesskit_runtime_update(&root);
        let find = |id| {
            update
                .nodes
                .iter()
                .find(|(node_id, _)| *node_id == AccessKitNodeId(id))
                .map(|(_, node)| node)
                .expect("node")
        };
        assert_eq!(update.focus, AccessKitNodeId(41));
        assert_eq!(find(41).role(), Role::EditableComboBox);
        assert_eq!(find(41).controls(), &[AccessKitNodeId(42)]);
        assert_eq!(find(41).active_descendant(), Some(AccessKitNodeId(44)));
        assert_eq!(find(42).role(), Role::ListBox);
        assert_eq!(find(44).role(), Role::ListBoxOption);
        assert_eq!(find(44).position_in_set(), Some(2));

        root.children[0].state.set(NodeState::FOCUSED, false);
        let update = build_accesskit_runtime_update(&root);
        let field = &update.nodes.iter().find(|(id, _)| id.0 == 41).unwrap().1;
        assert_eq!(field.active_descendant(), None);
    }

    #[test]
    fn accesskit_update_preserves_control_state_and_focus() {
        let mut root = node("box", 1);
        let mut slider = node("slider", 2);
        slider.accessibility.role = AccessibilityRole::Slider;
        slider.accessibility.focusable = true;
        // The compatibility projection may lag; the live state owns focus.
        slider.accessibility.focused = false;
        slider.state.set(NodeState::FOCUSED, true);
        slider.accessibility.state.value = Some("42".to_string());
        slider.accessibility.state.value_min = Some(0.0);
        slider.accessibility.state.value_max = Some(100.0);
        root.children.push(slider);

        let update = build_accesskit_runtime_update(&root);
        assert_eq!(update.focus, AccessKitNodeId(2));
        let slider_node = update
            .nodes
            .iter()
            .find(|(id, _)| *id == AccessKitNodeId(2))
            .map(|(_, node)| node)
            .expect("slider");
        assert_eq!(slider_node.role(), Role::Slider);
        assert_eq!(slider_node.value(), Some("42"));
        assert_eq!(slider_node.numeric_value(), Some(42.0));
        assert_eq!(slider_node.min_numeric_value(), Some(0.0));
        assert_eq!(slider_node.max_numeric_value(), Some(100.0));
        assert!(slider_node.supports_action(Action::SetValue));
    }

    #[test]
    fn accesskit_update_publishes_normalized_names_and_visibility() {
        let mut root = node("box", 20);
        let mut button = node("button", 21);
        button.accessibility.role = AccessibilityRole::Button;
        button.accessibility.focusable = true;
        button.state.set(NodeState::FOCUSED, true);

        let mut hidden = node("text", 22);
        hidden
            .attributes
            .insert(Prop::Content, "Hidden name".into());
        hidden.attributes.insert(Prop::AriaHidden, "true".into());
        let mut visible = node("text", 23);
        visible
            .attributes
            .insert(Prop::Content, "Visible name".into());
        button.children.push(hidden);
        button.children.push(visible);
        root.children.push(button);

        let update = build_accesskit_runtime_update(&root);

        assert_eq!(update.focus, AccessKitNodeId(21));
        assert_eq!(update.nodes.len(), 3);
        let button_node = update
            .nodes
            .iter()
            .find(|(id, _)| *id == AccessKitNodeId(21))
            .map(|(_, node)| node)
            .expect("button");
        assert_eq!(button_node.label(), Some("Visible name"));
        assert_eq!(button_node.children(), &[AccessKitNodeId(23)]);
        assert!(
            !update
                .nodes
                .iter()
                .any(|(id, _)| *id == AccessKitNodeId(22))
        );
    }

    #[test]
    fn accesskit_update_publishes_heading_role_and_level() {
        let mut root = node("box", 40);
        let mut heading = node("text", 41);
        heading.attributes.insert(Prop::Role, "heading".into());
        heading.attributes.insert(Prop::AriaLevel, "2".into());
        heading
            .attributes
            .insert(Prop::Content, "Display Settings".into());
        let mut unlevelled = node("text", 42);
        unlevelled.attributes.insert(Prop::Role, "heading".into());
        unlevelled
            .attributes
            .insert(Prop::Content, "Section".into());
        root.children.push(heading);
        root.children.push(unlevelled);

        let update = build_accesskit_runtime_update(&root);
        let find = |id| {
            update
                .nodes
                .iter()
                .find(|(node_id, _)| *node_id == AccessKitNodeId(id))
                .map(|(_, node)| node)
                .expect("node")
        };

        assert_eq!(find(41).role(), Role::Heading);
        assert_eq!(find(41).level(), Some(2));
        assert_eq!(find(41).label(), Some("Display Settings"));
        assert_eq!(find(42).role(), Role::Heading);
        assert_eq!(find(42).level(), None);
    }
}

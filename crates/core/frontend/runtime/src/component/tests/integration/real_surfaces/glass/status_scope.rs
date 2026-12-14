use super::*;

fn node_with_class<'a>(node: &'a WidgetNode, class: &str) -> Option<&'a WidgetNode> {
    if node
        .attributes
        .get(Prop::Class)
        .is_some_and(|value| value.split_whitespace().any(|token| token == class))
    {
        return Some(node);
    }
    node.children.iter().find_map(|child| node_with_class(child, class))
}

/// `@mesh/profile-menu` also styles a `.status` (`max-width: 240px`). Its
/// rules must stay on its own nodes: on the bar they capped the status row,
/// so a battery pushed the control-center button past the surface edge.
#[test]
fn imported_module_styles_do_not_reach_the_bar_status_row() {
    const WIDTH: u32 = 1920;
    let mut component = host("glass-bar");
    update(
        &mut component,
        "mesh.power",
        serde_json::json!({"available":true,"level":87.0,"charging":false,"energy_full_watt_hours":50.0}),
    );
    paint(&mut component, WIDTH, 58);
    paint(&mut component, WIDTH, 58);
    let tree = component.last_tree.as_ref().unwrap();
    let status = node_with_class(tree, "status").unwrap();
    assert_eq!(status.module_id(), Some("@mesh/glass-bar"));
    let battery = node_with_class(status, "status-battery").unwrap();
    assert!(battery.layout.width > 0.0, "battery pill is shown");
    let trigger = node_with_class(status, "control-trigger").unwrap();
    let right = trigger.layout.x + trigger.layout.width;
    assert!(right <= WIDTH as f32, "control button ends at {right}");
    let children_right = status
        .children
        .iter()
        .map(|child| child.layout.x + child.layout.width)
        .fold(0.0_f32, f32::max);
    assert!(
        children_right <= status.layout.x + status.layout.width + 0.5,
        "status row {:?} is narrower than its pills (to {children_right})",
        status.layout
    );
}
